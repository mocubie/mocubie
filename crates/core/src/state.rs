mod presets;
mod recovery;

use crate::{array, manifest, object, secret, string, uid};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug)]
pub struct Package {
    /// Current display view. Protocol values and IDs are language independent.
    pub manifest: Value,
    pub language: crate::PackageLanguage,
    pub root: PathBuf,
    pub development: bool,
}

impl Package {
    pub fn id(&self) -> &str {
        self.manifest["id"].as_str().expect("validated package")
    }
    pub(crate) fn development_key(id: &str, root: &Path) -> String {
        format!(
            "dev-{id}-{:x}",
            Sha256::digest(root.as_os_str().as_encoded_bytes())
        )
    }

    pub(crate) fn development_id(key: &str) -> Option<&str> {
        let (id, hash) = key.strip_prefix("dev-")?.rsplit_once('-')?;
        crate::local_id(id).ok()?;
        (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
    }

    /// Library-local identity. A development copy is distinguished by a digest
    /// of its canonical source path, even if another copy has the same ID.
    pub fn key(&self) -> String {
        if self.development {
            Self::development_key(self.id(), &self.root)
        } else {
            self.id().to_owned()
        }
    }

    pub fn entry(&self, id: &str) -> Result<&Value> {
        let entry = if let Some(id) = id.strip_prefix("command:") {
            &self.manifest["settings"]["commands"][id]
        } else {
            &self.manifest["apps"][id]
        };
        ensure!(entry.is_object(), "Unknown entry {id}");
        Ok(entry)
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    pub(crate) preparation: Option<crate::Preparation>,
    pub(crate) anchor: PathBuf,
    pub(crate) default_root: PathBuf,
    pub(crate) locator: Value,
    pub root: PathBuf,
    pub packages: PathBuf,
    pub data: PathBuf,
    pub temp: PathBuf,
    pub uv_cache: PathBuf,
    pub npm_cache: PathBuf,
}

pub(crate) fn read(path: &Path) -> Result<Value> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("Invalid JSON in {}", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.into()),
    }
}

/// Publish only complete files. Readers see the old or the new state.
pub(crate) fn write(path: &Path, value: &Value) -> Result<()> {
    let parent = path.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".{}.tmp", uid()));
    let mut file = File::create_new(&staging)?;
    let result = (|| -> Result<()> {
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&staging, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(staging);
    }
    result
}

pub(crate) fn lock(dir: &Path, name: &str) -> Result<File> {
    fs::create_dir_all(dir)?;
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!(".{name}.lock")))?)
}

/// A concurrent process launch can briefly duplicate a Unix file descriptor.
/// Unlock at the end of the lease instead of waiting for the last copy to close.
pub(crate) struct Lease(pub(crate) File);

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(crate) fn update(path: &Path, edit: impl FnOnce(&mut Value) -> Result<()>) -> Result<()> {
    let guard = lock(path.parent().unwrap(), "state")?;
    guard.lock()?;
    let mut state = read(path)?;
    edit(&mut state)?;
    write(path, &state)
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Store {
    /// Stable library identity across storage migrations.
    pub fn anchor(&self) -> &Path {
        &self.anchor
    }

    pub fn preferences(&self) -> Result<Value> {
        read(&self.root.join("preferences.json"))
    }

    pub fn set_preference(&self, key: &str, value: Value) -> Result<()> {
        let _storage = self.storage_lock(false)?;
        if key == "history" && value == false {
            self.collect_pending(false)?;
        }
        update(&self.root.join("preferences.json"), |prefs| {
            prefs[key] = value;
            Ok(())
        })
    }

    fn state(&self, pkg: &Package) -> PathBuf {
        self.data
            .join(".mocubie")
            .join(pkg.key())
            .join("state.json")
    }

    pub fn settings(&self, pkg: &Package) -> Result<Value> {
        let saved = read(&self.state(pkg))?;
        let mut result = json!({});
        for (id, field) in object(&pkg.manifest["settings"]["fields"]) {
            if field["secret"] != true
                && let Some(value) = saved["settings"].get(id)
            {
                result[id] = value.clone();
            }
        }
        Ok(result)
    }

    /// The settings UI can indicate presence without ever opening a credential.
    pub fn configured_secrets(&self, pkg: &Package) -> Result<Vec<String>> {
        let saved = read(&self.state(pkg))?;
        Ok(object(&pkg.manifest["settings"]["fields"])
            .filter(|(id, field)| field["secret"] == true && !saved["credentials"][*id].is_null())
            .map(|(id, _)| id.clone())
            .collect())
    }

    pub fn save_settings(&self, pkg: &Package, values: &Value) -> Result<()> {
        let _storage = self.storage_lock(false)?;
        let _lease = self.current_lease(pkg)?;
        ensure!(values.is_object(), "Expected settings object");
        update(&self.state(pkg), |state| {
            for (id, value) in object(values) {
                let field = pkg.manifest["settings"]["fields"]
                    .get(id)
                    .context("Unknown setting")?;
                for section in ["settings", "credentials"] {
                    if let Some(map) = state[section].as_object_mut() {
                        map.remove(id);
                    }
                }
                if value.is_null() {
                    continue;
                }
                manifest::validate_value(field, value, false)
                    .map_err(|_| anyhow::anyhow!("Invalid setting {id}"))?;
                if field["secret"] == true {
                    state["credentials"][id] = secret::seal(string(value)?)?;
                } else {
                    state["settings"][id] = value.clone();
                }
            }
            Ok(())
        })
    }

    pub(crate) fn configured(&self, pkg: &Package, entry: &str) -> Result<(Value, Vec<String>)> {
        let app = pkg.entry(entry)?;
        let saved = read(&self.state(pkg))?;
        let mut settings = json!({});
        let mut secrets = Vec::new();
        for id in array(&app["usesSettings"]) {
            let id = string(id)?;
            let field = &pkg.manifest["settings"]["fields"][id];
            let value = if field["secret"] == true {
                if let Some(sealed) = saved["credentials"].get(id) {
                    let raw = secret::open(sealed)?;
                    if !raw.is_empty() {
                        secrets.push(raw.clone());
                    }
                    Some(Value::String(raw))
                } else {
                    None
                }
            } else {
                saved["settings"]
                    .get(id)
                    .or_else(|| field.get("default"))
                    .cloned()
            };
            if let Some(value) = value {
                if manifest::validate_value(field, &value, false).is_err() {
                    let problem = anyhow::anyhow!("Invalid setting {id}");
                    if let Some(name) = array(&app["usesPrograms"])
                        .filter_map(Value::as_str)
                        .find(|name| pkg.manifest["programs"][*name]["setting"] == id)
                    {
                        return Err(crate::execution::program_failure(pkg, entry, name, problem));
                    }
                    return Err(problem);
                }
                settings[id] = value;
            } else {
                ensure!(field["required"] != true, "Missing setting {id}");
            }
        }
        Ok((settings, secrets))
    }

    pub const REMEMBER_PARAMETERS: &'static str = "rememberParameters";

    fn parameter_memory_enabled(&self) -> Result<bool> {
        Ok(self.preferences()?[Self::REMEMBER_PARAMETERS] != false)
    }

    pub fn app_state(&self, pkg: &Package, id: &str) -> Result<Value> {
        let mut state = read(&self.state(pkg))?["apps"][id].take();
        for key in ["memory", "presets"] {
            if !state[key].is_object() {
                state[key] = json!({});
            }
        }
        // Project saved state onto the current schema without editing the
        // original. The desktop and CLI must drop retired or transient fields.
        if let Ok(app) = pkg.entry(id) {
            state["memory"] = if self.parameter_memory_enabled()? {
                Self::rememberable(app, &state["memory"])
            } else {
                json!({})
            };
            if let Some(presets) = state["presets"].as_object_mut() {
                for values in presets.values_mut() {
                    *values = Self::project_preset(app, values);
                }
            }
        }
        Ok(state)
    }

    pub(crate) fn rememberable(app: &Value, params: &Value) -> Value {
        object(params)
            .filter(|(key, _)| {
                let field = &app["params"][key.as_str()];
                field.is_object()
                    && field["secret"] != true
                    && field["remember"] != false
                    && !manifest::is_path_field(field)
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    pub(crate) fn remember(&self, pkg: &Package, id: &str, params: &Value) -> Result<()> {
        if !self.parameter_memory_enabled()? {
            return Ok(());
        }
        update(&self.state(pkg), |state| {
            state["apps"][id]["memory"] = Self::rememberable(pkg.entry(id)?, params);
            Ok(())
        })
    }

    pub(crate) fn history_path(&self) -> PathBuf {
        self.data.join(".mocubie/history.json")
    }

    pub fn history(&self) -> Result<Vec<Value>> {
        let _storage = self.storage_lock(false)?;
        self.recover_runs()?;
        let Value::Array(mut entries) = read(&self.history_path())? else {
            return Ok(Vec::new());
        };
        entries.retain(recent);
        Ok(entries)
    }

    pub fn clear_history(&self) -> Result<()> {
        let _storage = self.storage_lock(false)?;
        self.collect_pending(false)?;
        update(&self.history_path(), |entries| {
            *entries = json!([]);
            Ok(())
        })
    }

    pub(crate) fn record(
        &self,
        pkg: &Package,
        id: &str,
        result: &Value,
        secrets: &[String],
    ) -> Result<()> {
        if result["runId"].is_null() {
            return Ok(());
        }
        let mut artifacts = Vec::new();
        let mut nested = Vec::new();
        for (key, field) in object(&pkg.entry(id)?["outputs"]) {
            for outputs in std::iter::once(&result["outputs"])
                .chain(array(&result["items"]).filter_map(|it| it.get("outputs")))
            {
                let value = &outputs[key];
                if field["type"] == "file" || field["type"] == "directory" {
                    output_paths(field, value, &mut artifacts);
                } else {
                    // Protect embedded links without expanding what history stores.
                    output_paths(field, value, &mut nested);
                }
            }
        }
        let files = artifacts.iter().copied().chain(nested).chain(
            array(&result["items"])
                .flat_map(|item| array(&item["artifacts"]).filter_map(Value::as_str)),
        );
        let data = crate::storage::receipts::reference_path(&self.data.join(pkg.key()));
        let mut keys = Vec::new();
        // Item artifacts often repeat the same paths as the top-level outputs.
        let mut seen = std::collections::HashSet::new();
        for file in files.filter(|file| seen.insert(*file)) {
            let path = crate::storage::receipts::reference_path(Path::new(file));
            if let Ok(relative) = path.strip_prefix(&data) {
                keys.push(output_key(relative));
            }
        }
        if !keys.is_empty() {
            update(&self.state(pkg), |state| {
                ensure!(state.is_object(), "Invalid package state");
                if state["protectedOutputs"].is_null() {
                    state["protectedOutputs"] = json!({});
                }
                let protected = state["protectedOutputs"]
                    .as_object_mut()
                    .context("Invalid output index")?;
                for key in keys {
                    protected.insert(key, json!(true));
                }
                Ok(())
            })?;
        }
        if self.preferences()?["history"] == false {
            return Ok(());
        }
        seen.clear();
        artifacts.retain(|path| seen.insert(*path) && !secrets.iter().any(|s| path.contains(s)));
        let mut counts = json!({});
        for key in ["total", "succeeded", "skipped", "failed"] {
            if let Some(n) = result["summary"][key].as_u64() {
                counts[key] = json!(n);
            }
        }
        let mut entry = json!({"appId":format!("{}/{}",pkg.id(),id),"version":pkg.manifest["version"],
            "runId":result["runId"],"endedAt":now(),"status":result["status"],
            "durationMs":result["durationMs"],"queueMs":result["queueMs"],"gpu":result["gpu"],"summary":counts,"artifacts":artifacts,
            "development":pkg.development});
        if pkg.development {
            entry["developmentKey"] = json!(pkg.key());
        }
        update(&self.history_path(), |history| {
            if !history.is_array() {
                *history = json!([]);
            }
            let entries = history.as_array_mut().unwrap();
            entries.retain(|old| recent(old) && old["runId"] != entry["runId"]);
            entries.insert(0, entry);
            Ok(())
        })
    }
}

fn recent(value: &Value) -> bool {
    value["endedAt"]
        .as_u64()
        .is_some_and(|time| now().saturating_sub(time) < 30 * 86400)
}

pub(crate) use mocubie_manifest::output_paths;

// Relative fingerprints survive storage migration and clearing history without
// retaining filenames, requests, or a record of which runs produced the files.
pub(crate) fn output_key(relative: &Path) -> String {
    #[cfg(windows)]
    let relative = PathBuf::from(relative.to_string_lossy().to_lowercase());
    format!(
        "{:x}",
        Sha256::digest(relative.as_os_str().as_encoded_bytes())
    )
}
