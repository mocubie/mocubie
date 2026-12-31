//! Batch discovery and destination planning are shared by both language hosts.
//! Scripts choose indices into this snapshot, never arbitrary replacement paths.
use anyhow::{Context, Result, ensure};
use globset::{GlobBuilder, GlobSetBuilder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub(crate) struct Batch {
    input: String,
    output: Option<(String, PathBuf)>,
    root: Option<PathBuf>,
    files: Vec<PathBuf>,
    retry: Option<HashSet<String>>,
}

/// Automatic folder scans and package archives omit Finder's metadata.
/// Explicit file selections still pass through the usual input checks.
pub fn is_finder_metadata(name: &str) -> bool {
    name.eq_ignore_ascii_case(".DS_Store")
        || name.eq_ignore_ascii_case("__MACOSX")
        || name.starts_with("._")
}

fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

// Compare digit runs by length and value without parsing unbounded integers.
fn natural(path: &Path) -> Vec<(usize, String)> {
    let lower = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    lower
        .as_bytes()
        .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
        .map(|chunk| {
            let s = std::str::from_utf8(chunk).unwrap();
            if chunk[0].is_ascii_digit() {
                let digits = s.trim_start_matches('0');
                (digits.len() + 1, digits.to_owned())
            } else {
                (0, s.to_owned())
            }
        })
        .collect()
}

// Resolve existing ancestors of a save directory, including a missing leaf.
fn destination(path: &Path) -> Result<PathBuf> {
    let mut suffix = Vec::new();
    let mut base = path;
    while !base.try_exists()? {
        ensure!(base.symlink_metadata().is_err(), "Invalid output link");
        suffix.push(base.file_name().context("Invalid output directory")?);
        base = base.parent().context("Invalid output parent")?;
    }
    ensure!(base.is_dir(), "Expected output directory");
    let mut output = dunce::canonicalize(base)?;
    output.extend(suffix.into_iter().rev());
    Ok(output)
}

impl Batch {
    pub fn scan(
        ctx: &Value,
        app: &Value,
        mut interrupted: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        let Some(input) = mocubie_manifest::batch_input(app) else {
            return Ok(None);
        };
        let submitted = &ctx["inputs"][input];
        let root = match submitted.as_str() {
            Some(path) if Path::new(path).is_dir() => Some(dunce::canonicalize(path)?),
            Some(_) => {
                ensure!(
                    ctx.get("retryItems").is_none(),
                    "Retry requires batch input"
                );
                return Ok(None);
            }
            None => None,
        };
        let params = &ctx["params"];
        let mut output = None;
        if let Some(id) = app["batch"]["outputDir"]
            .as_str()
            .and_then(|s| s.strip_prefix("params."))
            && let Some(path) = params[id].as_str()
        {
            let mut dir = destination(Path::new(path))?;
            if Some(&dir) == root.as_ref() {
                dir.push("converted");
                ensure!(destination(&dir)? == dir, "Invalid nested output directory");
            }
            output = Some((id.to_owned(), dir));
        }
        let extensions: Vec<_> = mocubie_manifest::extensions(&app["inputs"][input]).collect();
        let mut patterns = GlobSetBuilder::new();
        for pattern in params["fileFilter"]
            .as_str()
            .unwrap_or_default()
            .split(|c: char| c.is_whitespace() || ",;，；".contains(c))
            .filter(|s| !s.is_empty())
        {
            patterns.add(GlobBuilder::new(pattern).case_insensitive(true).build()?);
        }
        let patterns = patterns.build()?;
        let accepts = |path: &Path| {
            (extensions.is_empty()
                || path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e))))
                && (patterns.is_empty()
                    || patterns.is_match(Path::new(path.file_name().unwrap_or_default())))
        };
        let mut files = Vec::new();
        if let Some(root) = &root {
            let mut todo = vec![root.clone()];
            while let Some(dir) = todo.pop() {
                for entry in fs::read_dir(dir)? {
                    ensure!(!interrupted(), "Batch scan interrupted");
                    let entry = entry?;
                    if entry.file_name().to_str().is_some_and(is_finder_metadata) {
                        continue;
                    }
                    let attr = entry.metadata()?;
                    if linked(&attr) {
                        continue;
                    }
                    let path = entry.path();
                    if attr.is_dir()
                        && params["recursive"] == true
                        && !output.as_ref().is_some_and(|(_, d)| *d == path)
                    {
                        todo.push(path);
                    } else if attr.is_file() && accepts(&path) {
                        files.push(path);
                    }
                }
            }
            files.sort_by_cached_key(|p| (natural(p), p.clone()));
        } else {
            let mut seen = HashSet::new();
            for value in submitted.as_array().context("Expected a file selection")? {
                ensure!(!interrupted(), "Batch scan interrupted");
                let path = dunce::canonicalize(value.as_str().context("Expected file")?)?;
                ensure!(path.is_file(), "Expected file");
                if accepts(&path) && seen.insert(path.clone()) {
                    files.push(path);
                }
            }
        }
        ensure!(!files.is_empty(), "No matching files");
        ensure!(
            files.iter().all(|file| file.to_str().is_some()),
            "Invalid input file name"
        );
        let retry = ctx["retryItems"].as_array().map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
        Ok(Some(Self {
            input: input.into(),
            output,
            root,
            files,
            retry,
        }))
    }

    pub fn request(&self) -> Value {
        json!({"files":self.files,"root":self.root,"input":self.input,
            "outputDir":self.output.as_ref().map(|(key,_)|key)})
    }

    pub fn plan(&self, selection: &Value, mut interrupted: impl FnMut() -> bool) -> Result<Value> {
        let mut checked = HashSet::new();
        let mut seen = HashSet::new();
        let mut counts = HashMap::new();
        let mut tasks = Vec::new();
        for index in selection.as_array().context("Invalid batch selection")? {
            ensure!(!interrupted(), "Batch planning interrupted");
            let index = index.as_u64().context("Invalid batch index")? as usize;
            let source = self.files.get(index).context("Unknown batch file")?;
            ensure!(seen.insert(index), "Duplicate batch selection");
            let relative = if let Some(root) = &self.root {
                source.strip_prefix(root)?
            } else {
                Path::new(source.file_name().context("Invalid source")?)
            };
            let parent = relative.parent().unwrap_or(Path::new(""));
            let dir = match &self.output {
                Some((_, root)) => {
                    let dir = root.join(parent);
                    ensure!(
                        !checked.insert(parent)
                            || (dir.to_str().is_some() && destination(&dir)? == dir),
                        "Output subfolder resolves outside the planned path"
                    );
                    Some(dir)
                }
                None => None,
            };
            let target = dir
                .as_deref()
                .or_else(|| source.parent())
                .context("Invalid output parent")?;
            let stem = source
                .file_stem()
                .context("Invalid source")?
                .to_str()
                .context("Invalid file name")?
                .trim_end_matches([' ', '.']);
            let stem = if stem.is_empty() { "file" } else { stem };
            let key = (target.to_string_lossy().to_lowercase(), stem.to_lowercase());
            *counts.entry(key.clone()).or_insert(0) += 1;
            tasks.push((index, source, relative, dir, stem, key));
        }
        let mut remaining = self.retry.clone();
        let mut reserved = HashSet::new();
        let mut items = Vec::new();
        for (index, source, relative, dir, stem, key) in tasks {
            ensure!(!interrupted(), "Batch planning interrupted");
            let base = if counts[&key] > 1 {
                source.file_name().unwrap().to_string_lossy().into_owned()
            } else {
                stem.to_owned()
            };
            let mut name = base.clone();
            let mut n = 0;
            while !reserved.insert((key.0.clone(), name.to_lowercase())) {
                n += 1;
                name = format!("{base} ({n})");
            }
            // Plan names before applying a retry. Never silently redirect a retry
            // when a collision has appeared or disappeared since the first run.
            let retry_key = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&(source, &dir, &name))?)
            );
            if remaining
                .as_mut()
                .is_some_and(|keys| !keys.remove(&retry_key))
            {
                continue;
            }
            items.push(json!({"index":index,"relativePath":relative,"stem":name,"outputDir":dir,"retryKey":retry_key}));
        }
        ensure!(
            remaining.is_none_or(|keys| keys.is_empty() && !items.is_empty()),
            "Stale retry selection"
        );
        Ok(json!({"items":items}))
    }
}
