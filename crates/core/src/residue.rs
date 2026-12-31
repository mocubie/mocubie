//! A UUID by itself is never proof of ownership. Only consider work that
//! Mocubie journaled under the package root before writing or retiring it.
use crate::{
    Scratch, Store, local_id, state,
    storage::{
        inspect_regular,
        receipts::{self, Tree},
    },
    string,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    ops::Deref,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

const JOURNAL: &str = ".transactions";

#[cfg(test)]
mod tests;

struct Claim {
    file: PathBuf,
    directory: PathBuf,
}

impl Claim {
    fn new(store: &Store, path: &Path, kind: &str) -> Result<Self> {
        let parent = store.packages.join(JOURNAL);
        fs::create_dir_all(&parent)?;
        ensure!(
            inspect_regular(&parent)?.is_dir(),
            "Invalid transaction directory"
        );
        let parts = path
            .strip_prefix(&store.packages)?
            .iter()
            .map(|part| part.to_str().context("Invalid transaction path"))
            .collect::<Result<Vec<_>>>()?;
        let leaf = parts.last().context("Invalid transaction path")?;
        canonical_uuid(leaf)?;
        let file = parent.join(format!("{leaf}.json"));
        // File IDs are unavailable on some volumes. These installations may
        // still proceed, but their leftovers cannot be automatically removed.
        let identity = receipts::identity(path).unwrap_or_default();
        let record = json!({"kind":kind,"parts":parts,"owner":store.anchor(),"identity":identity});
        if kind.starts_with("retired-") && file.try_exists()? {
            // A crash between publication and removing the old claim leaves
            // an active slot with a valid claim. Permit a new transaction.
            ensure!(
                inspect_regular(&file)?.is_file(),
                "Invalid previous receipt"
            );
            let previous = state::read(&file)?;
            ensure!(
                previous["parts"] == record["parts"]
                    && previous["owner"] == record["owner"]
                    && previous["identity"] == identity,
                "Conflicting installation receipt"
            );
            state::write(&file, &record)?;
        } else {
            let mut stream = File::create_new(&file)?;
            stream.write_all(&serde_json::to_vec(&record)?)?;
            stream.sync_all()?;
        }
        Ok(Self {
            file,
            directory: path.into(),
        })
    }
    fn finish(mut self) {
        self.directory.clear();
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.directory.as_os_str().is_empty()
            || fs::symlink_metadata(&self.directory)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            let _ = fs::remove_file(&self.file);
        }
    }
}

/// Field order matters: remove scratch contents before deciding whether the
/// journal can be discarded. No journal is needed for previews or migrations.
pub(crate) struct Work {
    scratch: Scratch,
    claim: Option<Claim>,
}

impl Deref for Work {
    type Target = Scratch;
    fn deref(&self) -> &Self::Target {
        &self.scratch
    }
}

impl Work {
    pub(crate) fn new(parent: &Path, track: Option<(&Store, &str)>) -> Result<Self> {
        let scratch = Scratch::new(parent)?;
        let claim = track
            .map(|(store, kind)| Claim::new(store, &scratch.0, kind))
            .transpose()?;
        Ok(Self { scratch, claim })
    }

    pub(crate) fn commit(self) {
        self.scratch.commit();
        if let Some(claim) = self.claim {
            claim.finish();
        }
    }
}

/// Keep the retirement claim only after a successful pointer switch and
/// until the old directory is actually gone, including failed Windows retries.
pub(crate) fn replacing<T>(
    store: &Store,
    old: &Path,
    kind: &str,
    publish: impl FnOnce() -> Result<T>,
    retire: impl FnOnce(&Path),
) -> Result<T> {
    let claim = Claim::new(store, old, kind)?;
    let result = publish();
    if result.is_ok() {
        retire(old);
    } else {
        claim.finish();
    }
    result
}

fn canonical_uuid(value: &str) -> Result<()> {
    ensure!(
        uuid::Uuid::parse_str(value)?.to_string() == value,
        "Noncanonical transaction ID"
    );
    Ok(())
}

fn pointer(path: &Path, key: &str) -> Result<String> {
    ensure!(inspect_regular(path)?.is_file(), "Missing active pointer");
    let record = state::read(path)?;
    let target = string(&record[key])?;
    canonical_uuid(target)?;
    ensure!(
        inspect_regular(&path.parent().unwrap().join(target))?.is_dir(),
        "Missing active directory"
    );
    Ok(target.to_owned())
}

struct Candidate {
    file: PathBuf,
    tree: Tree,
    summary: Value,
}

pub(crate) fn check_generation(path: &Path) -> Result<()> {
    ensure!(
        inspect_regular(path)?.is_dir(),
        "Invalid previous generation"
    );
    check_layout("environment", path)
}

fn check_layout(kind: &str, path: &Path) -> Result<()> {
    let slot = matches!(kind, "install" | "retired-package");
    let mut generations = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("Unexpected filename")?;
        let dir = inspect_regular(&entry.path())?.is_dir();
        let known = match kind {
            "archive" => (dir && name == "code") || (!dir && name == "archive.zip"),
            "python-stage" => dir && name == ".venv",
            _ if slot => match (name, dir) {
                ("code", true) | ("runtime.json" | "integrity.json", false) => true,
                (_, true) => {
                    canonical_uuid(name)?;
                    generations += 1;
                    ensure!(generations <= 1, "Unrelated environment");
                    check_layout("environment", &entry.path())?;
                    true
                }
                _ => false,
            },
            _ => matches!(
                (name, dir),
                (".venv" | "node_modules", true) | ("package.json" | "package-lock.json", false)
            ),
        };
        ensure!(known, "Unexpected content in a work directory");
    }
    Ok(())
}

impl Store {
    /// The caller holds an exclusive package lease and has verified this is
    /// the current slot. A crash just after activation may have left a pending
    /// receipt for it. Never let such a receipt claim the retained repair copy.
    pub(crate) fn retain_repair_copy(&self, id: &str, slot: &str) -> Result<()> {
        local_id(id)?;
        canonical_uuid(slot)?;
        let journal = self.packages.join(JOURNAL);
        let file = journal.join(format!("{slot}.json"));
        if !file.try_exists()? {
            return Ok(());
        }
        ensure!(
            inspect_regular(&journal)?.is_dir() && inspect_regular(&file)?.is_file(),
            "Invalid installation receipt"
        );
        let record = state::read(&file)?;
        if record["owner"] == json!(self.anchor())
            && record["parts"] == json!([id, slot])
            && matches!(record["kind"].as_str(), Some("install" | "retired-package"))
        {
            fs::remove_file(file)?;
        }
        Ok(())
    }

    fn candidate_residue(&self, file: PathBuf, protected: &[PathBuf]) -> Result<Candidate> {
        ensure!(inspect_regular(&file)?.is_file(), "Invalid receipt");
        let record = state::read(&file)?;
        ensure!(record["owner"] == json!(self.anchor()), "Different library");
        let parts = record["parts"]
            .as_array()
            .context("Missing path")?
            .iter()
            .map(string)
            .collect::<Result<Vec<_>>>()?;
        let kind = string(&record["kind"])?;
        let leaf = *parts.last().context("Missing directory")?;
        canonical_uuid(leaf)?;
        ensure!(
            file == self.packages.join(JOURNAL).join(format!("{leaf}.json")),
            "Receipt mismatch"
        );
        let package = match (kind, parts.as_slice()) {
            ("archive" | "python-stage", [".staging", _]) => None,
            ("install" | "retired-package", [id, _]) => {
                local_id(id)?;
                Some(*id)
            }
            ("environment" | "retired-environment", [".dev", key, _])
                if crate::Package::development_id(key).is_some() =>
            {
                Some(*key)
            }
            ("environment" | "retired-environment", [id, slot, _]) => {
                local_id(id)?;
                canonical_uuid(slot)?;
                Some(*id)
            }
            _ => bail!("Invalid receipt layout"),
        };
        let _lease = package.map(|id| self.lease(id, true)).transpose()?;
        let mut path = self.packages.clone();
        for component in &parts {
            path.push(component);
            ensure!(
                inspect_regular(&path)?.is_dir(),
                "Invalid transaction directory"
            );
        }
        ensure!(
            record["identity"] == receipts::identity(&path)?,
            "Work directory replaced"
        );
        let physical = receipts::reference_path(&path);
        ensure!(
            !protected
                .iter()
                .any(|saved| saved.starts_with(&physical) || physical.starts_with(saved)),
            "Work directory is still in use"
        );
        let parent = path.parent().unwrap();
        match parts.as_slice() {
            [".staging", _] => {}
            [_, _] => {
                let pending = parent.join("pending.json");
                if pending.try_exists()? {
                    ensure!(pointer(&pending, "slot")? != leaf, "Slot is imported");
                }
                let current = parent.join("current.json");
                match fs::symlink_metadata(&current) {
                    // Uninstall can leave a retired slot without a successor.
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    _ => ensure!(pointer(&current, "slot")? != leaf, "Slot is active"),
                }
            }
            [id, slot, _] => {
                if *id != ".dev" {
                    let base = self.packages.join(id);
                    let current = base.join("current.json");
                    let pending = base.join("pending.json");
                    let preparing = !current.try_exists()?;
                    let registration = if preparing { &pending } else { &current };
                    ensure!(pointer(registration, "slot")? == *slot, "Package changed");
                    if !preparing {
                        ensure!(
                            parent.join("runtime.json").try_exists()?,
                            "Missing active runtime"
                        );
                    }
                }
                let runtime = parent.join("runtime.json");
                match fs::symlink_metadata(&runtime) {
                    Err(err)
                        if kind == "environment" && err.kind() == std::io::ErrorKind::NotFound => {}
                    _ => ensure!(
                        pointer(&runtime, "generation")? != leaf,
                        "Environment is active"
                    ),
                }
            }
            _ => unreachable!(),
        }
        check_layout(kind, &path)?;
        let tree = Tree::scan(&path, &AtomicBool::new(false))?;
        tree.check_removal()?;
        let summary = json!({"kind":kind, "package":package, "directory":parts.join("/"),
            "bytes":tree.bytes, "fingerprint":tree.digest});
        Ok(Candidate {
            file,
            tree,
            summary,
        })
    }

    fn residue_plan(&self) -> Result<(Value, Vec<Candidate>)> {
        let parent = self.packages.join(JOURNAL);
        let mut items = Vec::new();
        let mut skipped = 0;
        if parent.try_exists()? {
            ensure!(
                inspect_regular(&self.packages)?.is_dir() && inspect_regular(&parent)?.is_dir(),
                "Invalid transaction directory"
            );
            let mut protected = Vec::new();
            receipts::protect_references(self, &mut protected)?;
            receipts::protect_settings(self, &mut protected)?;
            for entry in fs::read_dir(&parent)? {
                match self.candidate_residue(entry?.path(), &protected) {
                    Ok(item) => items.push(item),
                    Err(_) => skipped += 1,
                }
            }
        }
        items.sort_by(|a, b| a.file.cmp(&b.file));
        let summary = items.iter().map(|item| &item.summary).collect::<Vec<_>>();
        let bytes = items.iter().try_fold(0u64, |total, item| {
            total
                .checked_add(item.tree.bytes)
                .context("Cleanup size overflow")
        })?;
        let token = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([
                self.packages,
                summary,
                skipped
            ]))?)
        );
        Ok((
            json!({"items":summary,"count":items.len(),"skipped":skipped,"bytes":bytes,"token":token}),
            items,
        ))
    }

    pub fn preview_package_cleanup(&self) -> Result<Value> {
        let _guard = self.storage_lock(true)?;
        Ok(self.residue_plan()?.0)
    }

    pub fn clean_packages_checked(&self, token: &str) -> Result<Value> {
        self.operation("package-cleanup", None, || {
            let _guard = self.storage_lock(true)?;
            let (mut report, items) = self.residue_plan()?;
            ensure!(
                report["token"] == token,
                "Cleanup plan changed. Preview again"
            );
            for item in &items {
                item.tree.check_removal()?;
            }
            for item in items {
                item.tree.remove()?;
                fs::remove_file(item.file)?;
            }
            report["removed"] = report["count"].clone();
            Ok(report)
        })
    }
}
