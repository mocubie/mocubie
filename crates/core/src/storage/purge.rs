//! Complete uninstall is explicit. Normal uninstall retains this package state.
use super::{
    DevelopmentFolder, comparable,
    development::{FOLDERS, folders},
    migration::inspect,
};
use crate::{Package, Store, UnavailablePackage, archive::Removal, local_id, state, string, uid};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub(super) const MARKER: &str = ".mocubie-owner";

pub(super) fn marker_value(key: &str) -> String {
    format!("Mocubie package data v1\n{key}\n")
}

pub(super) fn marked(path: &Path, key: &str) -> Result<bool> {
    let marker = path.join(MARKER);
    match fs::symlink_metadata(&marker) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    let expected = marker_value(key);
    let info = inspect(&marker)?;
    ensure!(
        info.is_file()
            && info.len() == expected.len() as u64
            && fs::read(&marker)? == expected.as_bytes(),
        "Invalid ownership marker at {}. Move the folder aside first",
        path.display()
    );
    Ok(true)
}

pub(super) fn owned(path: &Path, root: &Path) -> Result<()> {
    let real = comparable(path)?;
    let parent = comparable(root)?;
    ensure!(
        real.parent() == Some(parent.as_path()),
        "Refusing to remove a linked directory at {}",
        path.display()
    );
    let metadata = inspect(path)?;
    ensure!(metadata.is_dir(), "Expected a package-owned directory");
    Ok(())
}

fn remove_apps(prefs: &mut Value, field: &str, prefix: &str) {
    if let Some(ids) = prefs.get_mut(field).and_then(Value::as_array_mut) {
        ids.retain(|app| !app.as_str().is_some_and(|s| s.starts_with(prefix)));
    }
}

impl Store {
    pub(crate) fn check_removal_references(&self, targets: &[PathBuf]) -> Result<()> {
        let mut protected = Vec::new();
        super::receipts::protect_references(self, &mut protected)?;
        for target in targets {
            let physical = super::receipts::reference_path(target);
            for path in &protected {
                ensure!(
                    !path.starts_with(&physical) || !path.try_exists()?,
                    "Move the output or development source outside managed storage before removing it: {}",
                    path.display()
                );
            }
        }
        Ok(())
    }

    /// Mark only a directory created by Core. A matching package ID in a
    /// pre-existing folder does not establish ownership.
    pub(crate) fn task_data(&self, key: &str) -> Result<PathBuf> {
        let host = self.data.join(".mocubie");
        let metadata = host.join(key);
        fs::create_dir_all(&self.data)?;
        ensure!(inspect(&self.data)?.is_dir(), "Invalid storage location");
        fs::create_dir_all(&host)?;
        owned(&host, &self.data)?;
        fs::create_dir_all(&metadata)?;
        owned(&metadata, &host)?;
        let guard = state::lock(&metadata, "state")?;
        guard.lock()?;
        let path = self.data.join(key);
        match fs::create_dir(&path) {
            Ok(()) => {
                let mut marker = File::create_new(path.join(MARKER))?;
                marker.write_all(marker_value(key).as_bytes())?;
                marker.sync_all()?;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                owned(&path, &self.data)?;
                ensure!(
                    marked(&path, key)?,
                    "Cannot verify ownership of {}. Move it aside or select another data location",
                    path.display()
                );
            }
            Err(error) => return Err(error.into()),
        }
        Ok(path)
    }

    /// Remove one installed package and its own host records. User-selected
    /// paths, external caches and development identities are never traversed.
    pub fn purge(&self, id: &str) -> Result<()> {
        self.operation("purge", Some(id), || self.purge_local(Removal::ById(id)))
    }

    pub fn purge_checked(&self, pkg: &Package) -> Result<()> {
        ensure!(!pkg.development, "Cannot purge a development directory");
        self.operation("purge", Some(pkg.id()), || {
            self.purge_local(Removal::Installed(pkg))
        })
    }

    pub fn purge_unavailable(&self, pkg: &UnavailablePackage) -> Result<()> {
        self.operation("purge", Some(pkg.id()), || {
            self.purge_local(Removal::Unavailable(pkg))
        })
    }

    fn purge_local(&self, target: Removal<'_>) -> Result<()> {
        let id = target.id();
        local_id(id)?;
        let _storage = self.storage_lock(true)?;
        let _lease = self.lease(id, true)?;
        self.layout()?;
        let base = self.packages.join(id);
        owned(&base, &self.packages)?;
        let current = base.join("current.json");
        let (slot, registration) = self.removal_slot(target)?;
        owned(&slot, &base)?;
        if matches!(target, Removal::Unavailable(_)) {
            // Establish ownership from the host's inventory without opening
            // the incompatible or damaged manifest.
            crate::integrity::read(&slot, id, &registration)?;
        } else {
            self.get_registered(id)?;
        }
        let mut targets = vec![slot, current];
        targets.extend(self.data_targets(
            id,
            "Use normal uninstall to retain this folder, or move it aside before purging",
        )?);
        let prefs = self.root.join("preferences.json");
        let history = self.history_path();
        self.collect_pending(true)?;
        let previous = state::read(&prefs)?;
        let mut updated = previous.clone();
        let mut records = state::read(&history)?;
        let prefix = format!("{id}/");
        for key in ["pins", "hidden"] {
            remove_apps(&mut updated, key, &prefix);
        }
        if let Some(entries) = records.as_array_mut() {
            entries.retain(|entry| {
                entry["development"] == true
                    || !entry["appId"]
                        .as_str()
                        .is_some_and(|s| s.starts_with(&prefix))
            });
        }

        self.retire(targets, previous, updated, records)
    }

    /// Never use a source path from preferences as a removal target. Discover
    /// the entry again under the storage lock in case it has been reopened.
    pub fn clean_development(&self, folder: &DevelopmentFolder) -> Result<()> {
        self.operation("clean-development", Some(&folder.id), || {
            self.clean_development_inner(folder)
        })
    }

    fn clean_development_inner(&self, folder: &DevelopmentFolder) -> Result<()> {
        let _storage = self.storage_lock(true)?;
        self.layout()?;
        let previous = self.preferences()?;
        ensure!(
            folders(&previous, false)?.contains(folder),
            "Development folder changed or is still open"
        );
        let key = &folder.key;
        let _lease = self.lease(key, true)?;
        ensure!(
            !self.packages.join(key).try_exists()?,
            "Conflicting package identity"
        );
        let base = self.packages.join(".dev");
        let env = base.join(key);
        let mut targets = self.data_targets(key, "Move it aside before cleaning up")?;
        if env.try_exists()? {
            owned(&base, &self.packages)?;
            owned(&env, &base)?;
            let runtime = env.join("runtime.json");
            ensure!(
                inspect(&runtime)?.is_file(),
                "Missing development runtime record"
            );
            let record = state::read(&runtime)?;
            let generation = uuid::Uuid::parse_str(string(&record["generation"])?)?.to_string();
            for entry in fs::read_dir(&env)? {
                let path = entry?.path();
                if path != runtime {
                    ensure!(
                        path == env.join(&generation),
                        "Unexpected file in development environment: {}",
                        path.display()
                    );
                    owned(&path, &env)?;
                }
            }
            targets.push(env);
        }
        // A user can explicitly point a development folder at a nested
        // directory. Protect all registered sources, even when disconnected.
        let mut updated = previous.clone();
        if let Some(list) = updated[FOLDERS].as_object_mut() {
            for entry in list.values() {
                let Some(path) = entry["path"].as_str() else {
                    continue;
                };
                let path = Path::new(path);
                let source = comparable(path).unwrap_or_else(|_| path.to_path_buf());
                for target in &targets {
                    ensure!(
                        !source.starts_with(comparable(target)?),
                        "Development source inside managed data"
                    );
                }
            }
            list.shift_remove(key);
        }
        remove_apps(&mut updated, "hidden", &format!("{key}/"));
        // Run history is not keyed by source directory. Keep it intact.
        self.retire(targets, previous, updated, Value::Null)
    }

    fn data_targets(&self, id: &str, hint: &str) -> Result<Vec<PathBuf>> {
        let host = self.data.join(".mocubie");
        if self.data.try_exists()? {
            ensure!(inspect(&self.data)?.is_dir(), "Invalid storage location");
        }
        if host.try_exists()? {
            owned(&host, &self.data)?;
        }
        let mut targets = vec![];
        for root in [&host, &self.data] {
            let path = root.join(id);
            if path.try_exists()? {
                owned(&path, root)?;
                if root == &self.data {
                    ensure!(
                        marked(&path, id)?,
                        "Cannot verify ownership of {}. {hint}",
                        path.display()
                    );
                    let saved = state::read(&host.join(id).join("state.json"))?;
                    let outputs = &saved["protectedOutputs"];
                    for entry in WalkDir::new(&path).follow_root_links(false) {
                        let item = entry?.into_path();
                        inspect(&item)?;
                        if !outputs.is_null() {
                            ensure!(
                                outputs.is_object()
                                    && outputs
                                        .get(state::output_key(item.strip_prefix(&path)?))
                                        .is_none(),
                                "Move the output outside managed storage before removing it: {}",
                                item.display()
                            );
                        }
                    }
                } else {
                    for entry in fs::read_dir(&path)? {
                        let entry = entry?;
                        ensure!(
                            matches!(
                                entry.file_name().to_str(),
                                Some("state.json" | ".state.lock")
                            ) && inspect(&entry.path())?.is_file(),
                            "Unexpected file in {}. {hint}",
                            path.display()
                        );
                    }
                }
                targets.push(path);
            }
        }
        Ok(targets)
    }

    fn retire(
        &self,
        mut targets: Vec<PathBuf>,
        previous: Value,
        updated: Value,
        records: Value,
    ) -> Result<()> {
        let prefs = self.root.join("preferences.json");
        let history = self.history_path();
        self.check_removal_references(&targets)?;
        // Preserve old metadata by rename too. Only the digest of a proposed
        // replacement goes in the journal, never preferences or history.
        if previous != updated {
            targets.push(prefs.clone());
        }
        if records.is_array() {
            targets.push(history.clone());
        }
        let mut journal = self.plan_retirement(&targets)?;
        for entry in journal["entries"].as_array_mut().unwrap() {
            if entry["path"] == json!(prefs) {
                entry["replacement"] = digest(&updated)?;
            } else if entry["path"] == json!(history) {
                entry["replacement"] = digest(&records)?;
            }
        }
        let receipt = self.purge_receipt();
        state::write(&receipt, &journal)?;
        let result = (|| -> Result<()> {
            for (path, entry) in targets.iter().zip(crate::array(&journal["entries"])) {
                fs::rename(path, quarantine(path, entry)?)?;
            }
            if previous != updated {
                state::write(&prefs, &updated)?;
            }
            if records.is_array() {
                state::write(&history, &records)?;
            }
            journal["committed"] = json!(true);
            state::write(&receipt, &journal)
        })();
        self.recover_purge()?;
        result
    }

    pub(super) fn purge_receipt(&self) -> PathBuf {
        self.anchor.join(".purge.json")
    }

    pub(super) fn purge_committed(&self) -> Result<bool> {
        let receipt = self.purge_receipt();
        ensure!(inspect(&receipt)?.is_file(), "Invalid removal receipt");
        Ok(state::read(&receipt)?["committed"] == true)
    }

    pub(super) fn plan_retirement(&self, targets: &[PathBuf]) -> Result<Value> {
        ensure!(
            !self.purge_receipt().try_exists()?,
            "Previous cleanup is incomplete"
        );
        let entries = targets
            .iter()
            .map(|path| -> Result<Value> {
                let entry =
                    json!({"path":path,"id":uid(),"identity":super::receipts::identity(path)?});
                ensure!(
                    !quarantine(path, &entry)?.try_exists()?,
                    "Cleanup destination occupied"
                );
                Ok(entry)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"locator":self.locator,"committed":false,"entries":entries}))
    }

    // Always called under the exclusive storage lock. A journal cannot direct
    // replay outside the known layout or overwrite unrelated replacement data.
    pub(super) fn recover_purge(&self) -> Result<()> {
        let receipt = self.purge_receipt();
        ensure!(inspect(&receipt)?.is_file(), "Invalid removal receipt");
        let journal = state::read(&receipt)?;
        ensure!(
            journal["locator"] == self.locator,
            "Removal belongs to a different storage location"
        );
        let committed = journal["committed"]
            .as_bool()
            .context("Invalid removal state")?;
        let entries = journal["entries"]
            .as_array()
            .context("Missing removal entries")?;
        for entry in entries.iter().rev() {
            let path = Path::new(string(&entry["path"])?);
            let parent = path.parent().context("Invalid removal path")?;
            let leaf = path
                .file_name()
                .and_then(|v| v.to_str())
                .context("Invalid removal path")?;
            let metadata =
                path == self.history_path() || path == self.root.join("preferences.json");
            let slot = parent.parent() == Some(self.packages.as_path())
                && parent
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|id| local_id(id).is_ok())
                && (leaf == "current.json" || uuid::Uuid::parse_str(leaf).is_ok());
            let managed = (parent == self.data
                || parent == self.data.join(".mocubie")
                || parent == self.packages.join(".dev"))
                && local_id(leaf).is_ok();
            ensure!(metadata || slot || managed, "Unknown removal target");
            let trash = quarantine(path, entry)?;
            if fs::symlink_metadata(&trash).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
                continue;
            }
            let identity = super::receipts::identity(&trash)?;
            let original = dunce::canonicalize(parent)?.join(leaf);
            ensure!(
                entry["identity"] == json!([original, identity[1]]),
                "Quarantined item changed"
            );
            if committed {
                if inspect(&trash)?.is_dir() {
                    fs::remove_dir_all(&trash)?;
                } else {
                    fs::remove_file(&trash)?;
                }
            } else {
                if path.try_exists()? {
                    ensure!(
                        metadata
                            && inspect(path)?.is_file()
                            && entry["replacement"] == digest(&state::read(path)?)?,
                        "Cannot restore over changed file {}",
                        path.display()
                    );
                }
                fs::rename(&trash, path)
                    .with_context(|| format!("Cannot restore {}", path.display()))?;
            }
        }
        fs::remove_file(receipt)?;
        Ok(())
    }
}

fn digest(value: &Value) -> Result<Value> {
    Ok(json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value)?)
    )))
}

fn quarantine(path: &Path, entry: &Value) -> Result<PathBuf> {
    let id = uuid::Uuid::parse_str(string(&entry["id"])?)?;
    Ok(path.with_file_name(format!(".purge-{id}")))
}
