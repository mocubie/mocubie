//! Desktop registrations belong to the library. CLI development requests
//! supply their own explicit directory independently of these registrations.
use super::Store;
use crate::{Package, local_id, manifest, state};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) const FOLDERS: &str = "developmentFolders";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevelopmentFolder {
    pub(super) key: String,
    pub id: String,
    pub path: PathBuf,
    pub ready: bool,
}

impl Package {
    pub(crate) fn load_development(path: &Path, locale: &str) -> Result<Self> {
        let root = dunce::canonicalize(path)?;
        let original = manifest::load(&root)?;
        Self::from_validated(root, true, locale, &original)
    }
}

impl DevelopmentFolder {
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Restore the Manifest only. Startup must not run installers, download
    /// runtimes or launch code from a previously selected directory.
    pub fn restore(&self) -> Result<Package> {
        self.restore_for(&crate::requested_locale(&Value::Null))
    }

    pub fn restore_for(&self, locale: &str) -> Result<Package> {
        let pkg = Package::load_development(&self.path, locale)?;
        ensure!(
            pkg.key() == self.key,
            "Development folder or package ID changed. Load the folder again"
        );
        Ok(pkg)
    }
}

pub(super) fn folders(prefs: &Value, open: bool) -> Result<Vec<DevelopmentFolder>> {
    let entries = &prefs[FOLDERS];
    if entries.is_null() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for (key, entry) in entries
        .as_object()
        .context("Invalid development folder list")?
    {
        if entry["open"] != open {
            continue;
        }
        let id = Package::development_id(key).context("Invalid development folder key")?;
        let path = PathBuf::from(
            entry["path"]
                .as_str()
                .context("Missing development folder path")?,
        );
        ensure!(
            path.is_absolute() && Package::development_key(id, &path) == *key,
            "Invalid development folder registration"
        );
        result.push(DevelopmentFolder {
            key: key.clone(),
            id: id.into(),
            path,
            ready: entry["environmentReady"] == true,
        });
    }
    Ok(result)
}

impl Store {
    /// Read a development manifest without invoking a runtime or an installer.
    pub fn open_development(&self, path: &Path) -> Result<Package> {
        let _storage = self.storage_lock(false)?;
        Package::load_development(path, &self.locale()?)
    }

    /// Local selections follow the source registration through library
    /// migration. They never become candidates for managed generation cleanup.
    pub(crate) fn local_binding(&self, pkg: &Package) -> Result<Option<Value>> {
        if !pkg.development {
            return Ok(None);
        }
        let prefs = self.preferences()?;
        let entry = &prefs[FOLDERS][pkg.key()];
        let Some(local) = entry.get("localEnvironment") else {
            return Ok(None);
        };
        ensure!(
            entry["path"] == json!(pkg.root) && local["mode"] == "local",
            "Invalid local environment selection"
        );
        Ok(Some(local.clone()))
    }

    /// The caller holds the package's exclusive lease. Selecting an environment
    /// before first load makes the copy available for explicit cleanup without
    /// registering it for automatic startup, including headless CLI changes.
    pub(crate) fn save_development_binding(
        &self,
        pkg: &Package,
        local: Option<Value>,
    ) -> Result<()> {
        let key = pkg.key();
        state::update(&self.root.join("preferences.json"), |prefs| {
            ensure!(
                prefs[FOLDERS].is_null() || prefs[FOLDERS].is_object(),
                "Invalid development folder list"
            );
            let entry = &mut prefs[FOLDERS][key];
            if entry.is_null() {
                *entry = json!({"path":pkg.root,"open":false,"environmentReady":false});
            }
            ensure!(entry["path"] == json!(pkg.root), "Development path changed");
            if let Some(local) = local {
                entry["localEnvironment"] = local;
            } else if let Some(entry) = entry.as_object_mut() {
                entry.shift_remove("localEnvironment");
            }
            Ok(())
        })
    }

    /// Register the source before asking for a runtime. Opening the same
    /// folder twice must not demote a desktop copy with a prepared environment.
    pub fn add_development(&self, pkg: &Package) -> Result<bool> {
        crate::runtime::compatible_platform(pkg.original())?;
        crate::runtime::requirements_files(&pkg.root, pkg.original())?;
        self.register_development(pkg, false)
    }

    /// Mark a prepared desktop environment or a prepared 'dev' command.
    pub fn remember_development(&self, pkg: &Package) -> Result<()> {
        self.register_development(pkg, true).map(|_| ())
    }

    fn register_development(&self, pkg: &Package, mut ready: bool) -> Result<bool> {
        ensure!(
            pkg.development && pkg.root.is_absolute(),
            "Expected a development folder"
        );
        local_id(pkg.id())?;
        let _storage = self.storage_lock(false)?;
        let path = pkg
            .root
            .to_str()
            .context("Invalid development folder path")?;
        state::update(&self.root.join("preferences.json"), |prefs| {
            if prefs[FOLDERS].is_null() {
                prefs[FOLDERS] = json!({});
            }
            let list = prefs[FOLDERS]
                .as_object_mut()
                .context("Invalid development folder list")?;
            let key = pkg.key();
            if let Some(entry) = list.get(&key) {
                ready |= entry["open"] == true && entry["environmentReady"] == true;
            }
            // A deliberate reload after changing the package ID supersedes
            // the previous registration, retaining the old identity's data.
            for entry in list.values_mut().filter(|v| v["path"] == path) {
                entry["open"] = json!(false);
            }
            let entry = list.entry(key).or_insert_with(|| json!({}));
            ensure!(entry.is_object(), "Invalid development registration");
            entry["path"] = json!(path);
            entry["open"] = json!(true);
            entry["environmentReady"] = json!(ready);
            Ok(())
        })?;
        Ok(ready)
    }

    pub fn close_development(&self, path: &Path, id: &str) -> Result<()> {
        let _storage = self.storage_lock(false)?;
        let key = Package::development_key(id, path);
        state::update(&self.root.join("preferences.json"), |prefs| {
            ensure!(
                prefs[FOLDERS][&key]["open"] == true,
                "Development folder is no longer open"
            );
            prefs[FOLDERS][&key]["open"] = json!(false);
            Ok(())
        })
    }

    pub fn active_development(&self) -> Result<Vec<DevelopmentFolder>> {
        let _storage = self.storage_lock(false)?;
        folders(&self.preferences()?, true)
    }

    pub fn closed_development(&self) -> Result<Vec<DevelopmentFolder>> {
        let _storage = self.storage_lock(false)?;
        let mut retained = folders(&self.preferences()?, false)?;
        retained.sort_by(|a, b| (&a.id, &a.path).cmp(&(&b.id, &b.path)));
        Ok(retained)
    }
}
