//! Follow local requirements and constraint includes for the environment
//! fingerprint. uv remains responsible for parsing and installing packages.
use super::*;

fn include(line: &str) -> Option<&str> {
    let line = line.trim_start();
    for flag in [
        "--requirement",
        "--constraint",
        "--build-constraint",
        "-r",
        "-c",
    ] {
        let Some(rest) = line.strip_prefix(flag) else {
            continue;
        };
        if flag.starts_with("--") && !rest.starts_with([' ', '\t', '=']) {
            continue;
        }
        let raw = rest.trim_start().trim_start_matches('=').trim();
        let arg = if let Some(quote @ ('\'' | '"')) = raw.chars().next() {
            raw[1..].split_once(quote)?.0
        } else {
            let comment = raw
                .match_indices('#')
                .find(|(i, _)| raw[..*i].ends_with(char::is_whitespace));
            raw[..comment.map_or(raw.len(), |(i, _)| i)].trim_end()
        };
        // No network access or environment expansion during fingerprinting.
        return (!arg.is_empty() && !arg.contains("://") && !arg.contains("${")).then_some(arg);
    }
    None
}

fn includes(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut logical = String::new();
    let mut found = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        if let Some(part) = line.strip_suffix('\\') {
            logical.push_str(part);
            continue;
        }
        logical.push_str(line);
        if let Some(file) = include(&logical) {
            found.push(file.to_owned());
        }
        logical.clear();
    }
    found
}

/// Include optional groups too when checking what must survive packaging.
pub(crate) fn requirements_files(root: &Path, manifest: &Value) -> Result<BTreeSet<PathBuf>> {
    if manifest["runtime"]["type"] != "python" {
        return Ok(BTreeSet::new());
    }
    let mut files = Vec::new();
    if let Some(groups) = manifest.get("dependencies") {
        for (_, group) in object(groups) {
            files.push(root.join(string(&group["file"])?));
        }
    } else if root.join("requirements.txt").is_file() {
        files.push(root.join("requirements.txt"));
    }
    visit(root, &files, true, |_, _| {})
}

pub(super) fn fingerprint(
    root: &Path,
    files: &[PathBuf],
    python: bool,
    hash: &mut Sha256,
) -> Result<()> {
    visit(root, files, python, |path, bytes| {
        let name = path.as_os_str().as_encoded_bytes();
        hash.update(name);
        hash.update(Sha256::digest(bytes));
    })?;
    Ok(())
}

fn visit(
    root: &Path,
    files: &[PathBuf],
    python: bool,
    mut inspect: impl FnMut(&Path, &[u8]),
) -> Result<BTreeSet<PathBuf>> {
    // Only the top-level files become installer arguments. Flattening -c into
    // -r, for example, would turn constraints into requested installations.
    // A macOS library under /tmp or /var may have a /private ancestor.
    // Compare canonical paths on both sides of the containment check.
    let root = dunce::canonicalize(root)?;
    let mut pending: Vec<PathBuf> = files.iter().rev().cloned().collect();
    let mut seen = BTreeSet::new();
    while let Some(file) = pending.pop() {
        let path = dunce::canonicalize(&file)
            .with_context(|| format!("Cannot locate dependency file {}", file.display()))?;
        ensure!(
            path.starts_with(&root),
            "Dependency outside the package: {}",
            file.display()
        );
        if !seen.insert(path.strip_prefix(&root)?.to_owned()) {
            continue;
        }
        ensure!(path.is_file(), "Invalid dependency file {}", file.display());
        let bytes = fs::read(&path)
            .with_context(|| format!("Cannot read dependency file {}", file.display()))?;
        inspect(&path, &bytes);
        if python {
            let base = file.parent().context("Missing dependency parent")?;
            pending.extend(includes(&bytes).into_iter().rev().map(|p| base.join(p)));
        }
    }
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn dependency_files_follow_a_library_alias_but_cannot_escape_it() -> Result<()> {
        use std::os::unix::fs::symlink;
        let scratch = Scratch::new(&env::temp_dir())?;
        let root = scratch.0.join("library");
        fs::create_dir(&root)?;
        let alias = scratch.0.join("alias");
        symlink(&root, &alias)?;
        let runtime = json!({"runtime":{"type":"python"}});
        let requirements = PathBuf::from("requirements.txt");
        fs::write(root.join(&requirements), "# empty")?;
        assert_eq!(
            requirements_files(&alias, &runtime)?,
            BTreeSet::from([requirements])
        );
        let outside = scratch.0.join("outside.txt");
        fs::write(&outside, "# outside")?;
        symlink(outside, root.join("other.txt"))?;
        fs::write(root.join("requirements.txt"), "-r other.txt")?;
        assert!(requirements_files(&alias, &runtime).is_err());
        Ok(())
    }

    #[test]
    fn includes_preserve_spaces_and_ignore_comments() {
        assert_eq!(
            includes(b"\xef\xbb\xbf-rtest.txt\r\n# -r extra.txt\n --requirement=files/base.txt # notes\n-c 'more files.txt'\n--constraint \\\n  sub/limits.txt\n--constraint=more.txt\n--requirement-file=ignored\n-r https://example.org/remote.txt\n"),
            ["test.txt", "files/base.txt", "more files.txt", "sub/limits.txt", "more.txt"],
        );
    }
}
