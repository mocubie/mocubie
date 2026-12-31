//! A stable, per-user locator selects one library. All mutations take a shared
//! lease on that locator, while relocation and cache maintenance need exclusivity.

mod development;
mod migration;
mod purge;
pub(crate) mod receipts;
pub use development::DevelopmentFolder;
pub(crate) use migration::inspect as inspect_regular;
#[cfg(test)]
mod tests;

use crate::{Scratch, Store, state, uid};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const KEYS: [&str; 6] = ["root", "packages", "data", "uvCache", "npmCache", "temp"];

pub(crate) fn checkpoint(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        "Storage migration cancelled"
    );
    Ok(())
}

fn resolve(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Storage paths must be absolute");
    let mut parent = path;
    while !parent.try_exists()? {
        ensure!(
            parent.file_name().is_some(),
            "Cannot access {}",
            path.display()
        );
        parent = parent.parent().context("Storage drive is unavailable")?;
    }
    ensure!(
        parent.is_dir(),
        "Expected a directory at {}",
        parent.display()
    );
    let mut resolved = dunce::canonicalize(parent)?;
    for name in path.strip_prefix(parent)?.components() {
        ensure!(
            matches!(name, std::path::Component::Normal(_)),
            "Invalid storage path"
        );
        resolved.push(name);
    }
    Ok(resolved)
}

fn comparable(path: &Path) -> Result<PathBuf> {
    let path = resolve(path)?;
    #[cfg(windows)]
    let path = PathBuf::from(path.to_string_lossy().to_lowercase());
    Ok(path)
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl Store {
    pub fn discover() -> Result<Self> {
        let (anchor, default) = Self::locations()?;
        Self::load_locator(anchor, default)
    }

    pub(crate) fn locations() -> Result<(PathBuf, PathBuf)> {
        if let Some(path) = env::var_os("MOCUBIE_HOME").filter(|p| !p.is_empty()) {
            let root = std::path::absolute(path)?;
            return Ok((root.clone(), root));
        }
        let anchor = dirs::config_dir()
            .context("Missing configuration directory")?
            .join("Mocubie");
        let default = dirs::data_local_dir()
            .context("Missing application data directory")?
            .join("Mocubie");
        Ok((anchor, default))
    }

    /// A self-contained configuration anchor for tests and portable installations.
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let path = std::path::absolute(root)?;
        Self::load_locator(path.clone(), path)
    }

    fn load_locator(anchor: PathBuf, default_root: PathBuf) -> Result<Self> {
        let config = state::read(&anchor.join("storage.json"))?;
        let store = Self::from_config(anchor, default_root, config)?;
        if store.purge_receipt().try_exists()? {
            let _guard = match store.lock_locator(true) {
                Ok(guard) => guard,
                Err(_) if store.purge_committed()? => return Ok(store),
                Err(err) => return Err(err),
            };
            if store.purge_receipt().try_exists()?
                && let Err(err) = store.recover_purge()
            {
                if !store.purge_committed()? {
                    return Err(err);
                }
                crate::diagnostics::host("warning", format!("Pending cleanup: {err:#}"));
            }
        }
        Ok(store)
    }

    fn from_config(anchor: PathBuf, default_root: PathBuf, config: Value) -> Result<Self> {
        ensure!(config.is_object(), "Invalid storage configuration");
        let path = |key: &str, default: PathBuf| -> Result<PathBuf> {
            match &config[key] {
                Value::Null => Ok(default),
                Value::String(value) if Path::new(value).is_absolute() => Ok(value.into()),
                _ => anyhow::bail!("Storage path {key} must be absolute"),
            }
        };
        let root = path("root", default_root.clone())?;
        Ok(Self {
            preparation: None,
            packages: path("packages", root.join("packages"))?,
            data: path("data", root.join("data"))?,
            uv_cache: path("uvCache", root.join("cache/uv"))?,
            npm_cache: path("npmCache", root.join("cache/npm"))?,
            temp: path("temp", root.join("temp"))?,
            root,
            anchor,
            default_root,
            locator: config,
        })
    }

    fn paths(&self) -> [&Path; 6] {
        [
            &self.root,
            &self.packages,
            &self.data,
            &self.uv_cache,
            &self.npm_cache,
            &self.temp,
        ]
    }

    fn layout(&self) -> Result<Vec<PathBuf>> {
        let paths = self
            .paths()
            .into_iter()
            .map(comparable)
            .collect::<Result<Vec<_>>>()?;
        let logs = comparable(&self.default_root)?.join("logs");
        for (i, dir) in paths.iter().enumerate().skip(1) {
            ensure!(!overlap(dir, &logs), "Cannot overlap diagnostic logs");
            ensure!(
                !paths[0].starts_with(dir),
                "{} cannot contain the storage root",
                KEYS[i]
            );
            for j in 1..i {
                ensure!(
                    !overlap(dir, &paths[j]),
                    "Storage directories overlap: {} and {}",
                    KEYS[i],
                    KEYS[j]
                );
            }
        }
        Ok(paths)
    }

    pub fn storage_config(&self) -> Value {
        let mut config = json!({"root": self.root});
        for key in &KEYS[1..] {
            if !self.locator[*key].is_null() {
                config[*key] = self.locator[*key].clone();
            }
        }
        config
    }

    fn coordinate(&self, exclusive: bool) -> Result<state::Lease> {
        // A process may have exited midway through a multi-directory purge.
        // Only post-commit trash can safely wait for a locked file to close.
        loop {
            let guard = self.lock_locator(exclusive)?;
            if !self.purge_receipt().try_exists()? {
                return Ok(guard);
            }
            if exclusive {
                self.recover_purge()?;
                return Ok(guard);
            }
            if self.purge_committed()? {
                return Ok(guard);
            }
            drop(guard);
            let _writer = self.lock_locator(true)?;
            if self.purge_receipt().try_exists()? {
                self.recover_purge()?;
            }
        }
    }

    fn lock_locator(&self, exclusive: bool) -> Result<state::Lease> {
        let guard = state::lock(&self.anchor, "storage")?;
        if exclusive {
            guard
                .try_lock()
                .context("Storage is busy. Finish active runs and installations first")?;
        } else {
            guard
                .try_lock_shared()
                .context("Storage maintenance in progress")?;
        }
        let guard = state::Lease(guard);
        ensure!(
            state::read(&self.anchor.join("storage.json"))? == self.locator,
            "Storage changed. Reopen the library to use its current location"
        );
        Ok(guard)
    }

    pub(crate) fn storage_lock(&self, exclusive: bool) -> Result<state::Lease> {
        let guard = self.coordinate(exclusive)?;
        if self.locator["revision"].is_string() {
            for path in [&self.root, &self.packages, &self.data] {
                ensure!(
                    path.is_dir(),
                    "Storage unavailable at {}. Reconnect it or switch locations",
                    path.display()
                );
            }
        }
        Ok(guard)
    }

    fn candidate(&self, changes: &Value) -> Result<Self> {
        let mut config = self.storage_config();
        for (key, value) in changes.as_object().context("Expected storage changes")? {
            ensure!(KEYS.contains(&key.as_str()), "Unknown storage key {key}");
            if value.is_null() {
                config.as_object_mut().unwrap().remove(key);
            } else {
                let path = value.as_str().context("Expected a storage path")?;
                config[key] = json!(resolve(Path::new(path))?);
            }
        }
        config["revision"] = json!(uid());
        let target = Self::from_config(self.anchor.clone(), self.default_root.clone(), config)?;
        let next = target.layout()?;
        // Check source aliases too. Equivalent locations are safe only when
        // their roles are unchanged. Offline roots can be switched away from.
        for (i, previous) in self.paths().into_iter().enumerate() {
            let Ok(old) = comparable(previous) else {
                continue;
            };
            for (j, destination) in next.iter().enumerate() {
                if i == j && old == *destination {
                    continue;
                }
                if i == 0 && j != 0 {
                    continue;
                }
                if j == 0 && i != 0 {
                    ensure!(
                        !destination.starts_with(&old),
                        "Destination root overlaps {}",
                        KEYS[i]
                    );
                    continue;
                }
                ensure!(
                    !overlap(&old, destination),
                    "Source {} overlaps destination {}",
                    KEYS[i],
                    KEYS[j]
                );
            }
        }
        Ok(target)
    }

    /// Omitted keys retain their configured values. Null removes an override.
    pub fn storage_plan(&self, changes: &Value) -> Result<Value> {
        let _guard = self.coordinate(false)?;
        let target = self.candidate(changes)?;
        let mut changed = Vec::new();
        for (index, (from, to)) in self.paths().into_iter().zip(target.paths()).enumerate() {
            let key = KEYS[index];
            if from != to
                || self.locator[key].is_null() != target.locator[key].is_null() && index != 0
            {
                changed.push(json!({"key":key, "from":from, "to":to}));
            }
        }
        let config = target.storage_config();
        let overrides = KEYS[1..]
            .iter()
            .filter(|key| !config[**key].is_null())
            .collect::<Vec<_>>();
        let mut plan = json!({"changes":changed,"config":config,"overrides":overrides,
                              "copyBytes":0, "rebuild":[]});
        match migration::Inventory::read(self, &target, &AtomicBool::new(false)) {
            Ok(inventory) => {
                plan["copyBytes"] = json!(inventory.copy_bytes());
                plan["rebuild"] = json!(inventory.rebuild());
            }
            Err(error) => plan["migrationError"] = json!(format!("{error:#}")),
        }
        Ok(plan)
    }

    fn activate(self) -> Result<Self> {
        state::write(&self.anchor.join("storage.json"), &self.locator)?;
        Ok(self)
    }

    fn check_writable(&self) -> Result<()> {
        for path in self.paths() {
            Scratch::new(path).with_context(|| format!("Cannot write to {}", path.display()))?;
        }
        // Validate again after creating absent directories and resolving links.
        self.layout()?;
        Ok(())
    }

    /// Select an existing or empty library without importing any previous data.
    pub fn switch(&self, changes: &Value) -> Result<Self> {
        self.operation("switch-storage", None, || self.switch_inner(changes))
    }

    fn switch_inner(&self, changes: &Value) -> Result<Self> {
        let _guard = self.coordinate(true)?;
        let target = self.candidate(changes)?;
        target.check_writable()?;
        target.registered()?;
        target.preferences()?;
        target.activate()
    }

    /// Publish only after all copies and new runtime bindings have been verified.
    pub fn migrate(&self, changes: &Value, cancel: &AtomicBool) -> Result<Self> {
        self.operation("migrate", None, || self.migrate_inner(changes, cancel))
    }

    fn migrate_inner(&self, changes: &Value, cancel: &AtomicBool) -> Result<Self> {
        let _guard = self.storage_lock(true)?;
        let target = self.candidate(changes)?;
        crate::diagnostics::operation_phase("inventory", None);
        let inventory = migration::Inventory::read(self, &target, cancel)?;
        target.check_writable()?;
        crate::diagnostics::operation_phase("copy and rebuild", None);
        let staged = inventory.restore(self, &target, cancel)?;
        checkpoint(cancel)?;
        crate::diagnostics::operation_phase("activate", None);
        let active = target.activate()?;
        staged.commit();
        Ok(active)
    }
}
