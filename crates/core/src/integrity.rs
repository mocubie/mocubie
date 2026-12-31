//! Keep the archive inventory outside the executable tree. Verification never
//! uses a path from the inventory to open a file or executes package code.
use crate::{Package, Store, local_id, storage::inspect_regular, string};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};
use walkdir::WalkDir;

pub(crate) const NAME: &str = "integrity.json";

pub(crate) fn index(pkg: &Package, archive: &str, mut files: Vec<Value>) -> Value {
    files.sort_unstable_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let mut value = json!({
        "version":1, "algorithm":"sha256", "packageId":pkg.id(),
        "packageVersion":pkg.manifest["version"], "archiveSha256":archive
    });
    value["files"] = Value::Array(files);
    value
}

/// Both pending imports and active installations identify the ZIP by its digest alone.
pub(crate) fn write_inventory(slot: &Path, baseline: &Value) -> Result<Value> {
    let bytes = serde_json::to_vec_pretty(baseline)?;
    let mut output = File::create_new(slot.join(NAME))?;
    output.write_all(&bytes)?;
    output.sync_all()?;
    Ok(json!({
        "slot": slot.file_name().unwrap().to_str(),
        "version": baseline["packageVersion"],
        "sha256": baseline["archiveSha256"],
        "integritySha256": format!("{:x}", Sha256::digest(&bytes))
    }))
}

pub(crate) fn read(slot: &Path, id: &str, record: &Value) -> Result<Value> {
    let path = slot.join(NAME);
    ensure!(
        inspect_regular(&path)
            .with_context(|| format!("Missing or inaccessible integrity record for {id}"))?
            .is_file(),
        "Invalid integrity record for {id}"
    );
    let bytes = fs::read(path)?;
    ensure!(
        record["integritySha256"] == format!("{:x}", Sha256::digest(&bytes)),
        "Integrity record changed for {id}"
    );
    let baseline: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        baseline["version"] == 1
            && baseline["algorithm"] == "sha256"
            && baseline["packageId"] == id
            && baseline["packageVersion"] == record["version"]
            && baseline["archiveSha256"] == record["sha256"]
            && record["sha256"].is_string(),
        "Integrity record does not match the registration for {id}"
    );
    Ok(baseline)
}

fn matches_file(
    path: &Path,
    expected: &Value,
    buffer: &mut [u8],
    cancelled: &impl Fn() -> bool,
) -> Result<bool> {
    let mut file = File::open(path)?;
    if expected["size"] != file.metadata()?.len() {
        return Ok(false);
    }
    let mut digest = Sha256::new();
    loop {
        ensure!(!cancelled(), "Verification cancelled");
        let size = file.read(buffer)?;
        if size == 0 {
            break;
        }
        digest.update(&buffer[..size]);
    }
    Ok(expected["sha256"] == format!("{:x}", digest.finalize()))
}

fn report(root: &Path, baseline: &Value, cancelled: impl Fn() -> bool) -> Result<Value> {
    ensure!(
        inspect_regular(root)?.is_dir(),
        "Invalid installation directory"
    );
    let files = baseline["files"]
        .as_array()
        .context("Missing file inventory")?;
    let mut remaining = BTreeMap::new();
    for file in files {
        let key = string(&file["path"])?;
        ensure!(
            remaining.insert(key, file).is_none(),
            "Duplicate file inventory entry"
        );
    }
    ensure!(
        remaining.contains_key("manifest.yaml"),
        "Invalid file inventory"
    );
    let mut modified = BTreeSet::new();
    let mut added = BTreeSet::new();
    let mut unreadable = BTreeSet::new();
    let mut buffer = vec![0; 128 * 1024];
    let mut walk = WalkDir::new(root)
        .follow_root_links(false)
        .min_depth(1)
        .into_iter();
    while let Some(entry) = walk.next() {
        ensure!(!cancelled(), "Verification cancelled");
        let path = match &entry {
            Ok(item) => item.path(),
            Err(error) => error.path().context("Unable to enumerate installation")?,
        };
        let relative = path.strip_prefix(root)?;
        let name = relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        // Neither an unreadable directory nor a junction should cause reads
        // below that directory or a cascade of spurious missing file reports.
        let info = inspect_regular(path);
        if entry.is_err() || info.is_err() || relative.to_str().is_none() {
            if entry.is_ok_and(|item| item.file_type().is_dir()) {
                walk.skip_current_dir();
            }
            unreadable.insert(name);
            continue;
        }
        if info?.is_dir() {
            continue;
        }
        if let Some(expected) = remaining.remove(name.as_str()) {
            match matches_file(path, expected, &mut buffer, &cancelled) {
                Ok(true) => (),
                Ok(false) => {
                    modified.insert(name);
                }
                Err(_) => {
                    unreadable.insert(name);
                }
            }
        } else {
            added.insert(name);
        }
    }
    ensure!(!cancelled(), "Verification cancelled");
    let missing: Vec<_> = remaining
        .into_keys()
        .filter(|name| {
            !unreadable.contains(*name)
                && !name
                    .match_indices('/')
                    .any(|(i, _)| unreadable.contains(&name[..i]))
        })
        .collect();
    let valid =
        missing.is_empty() && modified.is_empty() && added.is_empty() && unreadable.is_empty();
    Ok(json!({
        "packageId":baseline["packageId"], "version":baseline["packageVersion"],
        "sha256":baseline["archiveSha256"], "valid":valid, "files":files.len(),
        "missing":missing, "modified":modified, "added":added, "unreadable":unreadable
    }))
}

pub(crate) fn require_valid(
    root: &Path,
    baseline: &Value,
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    let result = report(root, baseline, cancelled)?;
    for kind in ["missing", "modified", "added", "unreadable"] {
        if let Some(path) = result[kind][0].as_str() {
            anyhow::bail!(
                "Package integrity check failed for {} ({kind}): {path}",
                string(&baseline["packageId"])?
            );
        }
    }
    Ok(())
}

impl Store {
    pub(crate) fn verification_cancelled(&self) -> bool {
        self.preparation
            .as_ref()
            .is_some_and(crate::Preparation::cancelled)
    }

    /// Verify the exact installation shown in a window. Reject a stale slot.
    pub fn verify_package(&self, pkg: &Package) -> Result<Value> {
        ensure!(
            !pkg.development,
            "Development folders have no installation inventory"
        );
        self.verify_registered(pkg.id(), Some(pkg))
    }

    /// The installed manifest may be missing or corrupt, so verification by
    /// ID reads the registration directly without loading the app.
    pub fn verify_installed(&self, id: &str) -> Result<Value> {
        self.verify_registered(id, None)
    }

    fn verify_registered(&self, id: &str, expected: Option<&Package>) -> Result<Value> {
        local_id(id)?;
        let _storage = self.storage_lock(false)?;
        let _lease = self.lease(id, false)?;
        let (slot, record) = self.installation_record(id)?;
        let root = slot.join("code");
        if let Some(pkg) = expected {
            ensure!(
                pkg.root == root && pkg.manifest["version"] == record["version"],
                "This package has changed. Reopen it from the current library"
            );
        }
        let baseline = read(&slot, id, &record)?;
        report(&root, &baseline, || self.verification_cancelled())
    }
}
