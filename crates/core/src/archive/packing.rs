use super::{excluded, portable};
use crate::{manifest, string};
use anyhow::{Context, Result, ensure};
use ignore::{
    Match,
    gitignore::{Gitignore, GitignoreBuilder},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;
use zip::{ZipWriter, write::SimpleFileOptions};

#[cfg(test)]
mod tests;

const IGNORE_FILE: &str = ".mocubieignore";

fn rules(root: &Path) -> Result<Gitignore> {
    // Only read rules from this package. No parent, repository or global configuration.
    let mut builder = GitignoreBuilder::new(".");
    builder.case_insensitive(true)?.allow_unclosed_class(false);
    for pattern in ["dist/", "target/"] {
        builder.add_line(None, pattern)?;
    }
    let path = root.join(IGNORE_FILE);
    match fs::symlink_metadata(&path) {
        Ok(info) => {
            ensure!(
                info.is_file() && !is_link(&info),
                "{IGNORE_FILE} must be a regular file"
            );
            if let Some(error) = builder.add(&path) {
                return Err(error.into());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).context(IGNORE_FILE),
    }
    builder.build().context(IGNORE_FILE)
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

struct Entry {
    name: String,
    path: PathBuf,
    size: u64,
}

pub(super) struct Plan {
    pub output: PathBuf,
    files: Vec<Entry>,
    skipped: Vec<Value>,
    warnings: Vec<String>,
    size: u64,
}

impl Plan {
    pub fn new(source: &Path, destination: &Path) -> Result<Self> {
        let root = dunce::canonicalize(source)?;
        let (manifest, mut required, warnings) = manifest::load_with_resources(&root)?;
        required.extend(crate::runtime::requirements_files(&root, &manifest)?);
        let id = string(&manifest["id"])?;
        let version = string(&manifest["version"])?;
        let output = dunce::canonicalize(destination)?.join(format!("{id}-{version}.zip"));
        let prefix = format!("{id}-");
        let rules = rules(&root)?;
        let mut files = Vec::new();
        let mut skipped = Vec::new();
        let mut size = 0u64;
        let mut seen = HashSet::new();
        let mut walker = WalkDir::new(&root)
            .min_depth(1)
            .sort_by_file_name()
            .into_iter();
        while let Some(item) = walker.next() {
            let item = item?;
            let is_dir = item.file_type().is_dir();
            let relative = item.path().strip_prefix(&root)?;
            let name = relative
                .to_str()
                .context("Non-Unicode filename")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            let lower = name.to_ascii_lowercase();
            let filename = item.file_name().to_string_lossy();
            let reason = if excluded(&filename) || mocubie_runner::is_finder_metadata(&filename) {
                Some("System exclusion".to_owned())
            } else if item.path() == output
                || (!is_dir && lower.starts_with(&prefix) && lower.ends_with(".zip"))
            {
                Some("Package archive".to_owned())
            } else if let Match::Ignore(rule) = rules.matched_path_or_any_parents(relative, is_dir)
            {
                // An explicit child exception can restore a file in an ignored directory.
                if !is_dir || rules.num_whitelists() == 0 {
                    let source = if rule.from().is_some() {
                        IGNORE_FILE
                    } else {
                        "Default"
                    };
                    Some(format!("{source}: {}", rule.original()))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(reason) = reason {
                let path = if is_dir {
                    walker.skip_current_dir();
                    format!("{name}/")
                } else {
                    name
                };
                skipped.push(json!({"path":path, "reason":reason}));
                continue;
            }
            let info = item.metadata()?;
            ensure!(
                !is_link(&info) && (is_dir || info.is_file()),
                "Unsupported link or special file {name}"
            );
            if is_dir {
                continue;
            }
            ensure!(
                name.split('/').all(portable) && seen.insert(lower),
                "Unsafe or duplicate archive path {name}"
            );
            ensure!(files.len() < 100_000, "Too many archive entries");
            ensure!(
                info.len() <= 4_u64 * 1024 * 1024 * 1024 - size,
                "Expanded package exceeds 4 GiB"
            );
            size += info.len();
            required.remove(relative);
            files.push(Entry {
                name,
                path: item.into_path(),
                size: info.len(),
            });
        }
        if let Some(missing) = required.first() {
            anyhow::bail!(
                "Required package file '{}' is excluded. Check {IGNORE_FILE}, default and system exclusions",
                missing.display()
            );
        }
        Ok(Self {
            output,
            files,
            skipped,
            warnings,
            size,
        })
    }

    pub fn preview(self) -> Value {
        let included: Vec<_> = self
            .files
            .iter()
            .map(|f| json!({"path":f.name, "size":f.size}))
            .collect();
        json!({"path":self.output, "size":self.size, "included":included, "excluded":self.skipped, "warnings":self.warnings})
    }

    pub fn write(&self, staged: &Path) -> Result<()> {
        let mut zip = ZipWriter::new(File::create_new(staged)?);
        for file in &self.files {
            let info = fs::symlink_metadata(&file.path)?;
            ensure!(
                info.is_file() && !is_link(&info),
                "Unsupported link or special file {}",
                file.name
            );
            zip.start_file(&file.name, SimpleFileOptions::default())?;
            let written = io::copy(&mut File::open(&file.path)?, &mut zip)?;
            ensure!(
                written == file.size,
                "File changed during packing: {}",
                file.name
            );
        }
        zip.finish()?.sync_all()?;
        Ok(())
    }
}
