//! Pending history entries have independent OS leases. Queue slots can be
//! released before history is committed, including when a waiter cancels.
use super::*;
use std::{fs::TryLockError, io::Read};

pub(crate) struct Pending {
    path: PathBuf,
    file: Option<Lease>,
}

fn guard(dir: &Path) -> Result<File> {
    let guard = lock(dir, "pending")?;
    guard.lock()?;
    Ok(guard)
}

impl Pending {
    // Append one line so interruption between writes preserves the identity.
    pub(crate) fn admitted(&mut self, wait: u64) -> Result<()> {
        let Lease(file) = self.file.as_mut().unwrap();
        writeln!(file, "{wait}")?;
        file.sync_data()?;
        Ok(())
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !std::thread::panicking()
            && let Ok(_guard) = guard(self.path.parent().unwrap())
        {
            drop(self.file.take());
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Store {
    fn pending_dir(&self) -> PathBuf {
        self.data.join(".mocubie/.pending")
    }

    pub(crate) fn pending(
        &self,
        pkg: &Package,
        id: &str,
        run: &str,
        gpu: bool,
    ) -> Result<Option<Pending>> {
        if self.preferences()?["history"] == false {
            return Ok(None);
        }
        let dir = self.pending_dir();
        let _guard = guard(&dir)?;
        let path = dir.join(format!("{run}.run"));
        let mut file = File::create_new(&path)?;
        file.try_lock()?;
        // Never persist the execution request, input paths, log or credentials.
        let mut identity = json!({"appId":format!("{}/{}",pkg.id(),id),
            "version":pkg.manifest["version"], "development":pkg.development,
            "gpu":gpu, "queuedAt":now()});
        if pkg.development {
            identity["developmentKey"] = json!(pkg.key());
        }
        writeln!(file, "{identity}")?;
        file.sync_data()?;
        Ok(Some(Pending {
            path,
            file: Some(Lease(file)),
        }))
    }

    /// Called on desktop startup and when reading history. Detection time is
    /// not an estimate of execution time. No request is replayed.
    pub fn recover_interrupted(&self) -> Result<usize> {
        let _storage = self.storage_lock(false)?;
        self.recover_runs()
    }

    pub(super) fn recover_runs(&self) -> Result<usize> {
        self.recover_scratch();
        self.scan_pending(true, false)
    }

    // Caller holds a storage lease. Serialize publishers and cleaners, never
    // wait for an active run, and commit before removing its pending marker.
    pub(crate) fn collect_pending(&self, record: bool) -> Result<usize> {
        self.scan_pending(record, true)
    }

    fn scan_pending(&self, record: bool, strict: bool) -> Result<usize> {
        let dir = self.pending_dir();
        if !dir.try_exists()? {
            return Ok(0);
        }
        let _guard = guard(&dir)?;
        let record = record && self.preferences()?["history"] != false;
        let mut paths = Vec::new();
        let mut recovered = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|v| v.to_str()) != Some("run") {
                continue;
            }
            let Some(run) = path
                .file_stem()
                .and_then(|v| v.to_str())
                .and_then(|v| uuid::Uuid::parse_str(v).ok())
            else {
                continue;
            };
            let mut inspect = || -> Result<()> {
                if !crate::storage::inspect_regular(&path)?.is_file() {
                    return Ok(());
                }
                let file = OpenOptions::new().read(true).write(true).open(&path)?;
                match file.try_lock() {
                    Err(TryLockError::WouldBlock) => return Ok(()),
                    Err(TryLockError::Error(e)) => return Err(e.into()),
                    Ok(()) => {}
                }
                if record && file.metadata()?.len() <= 8192 {
                    let mut bytes = vec![];
                    file.take(8193).read_to_end(&mut bytes)?;
                    if let Some(row) = interrupted(&bytes, run) {
                        recovered.push(row);
                    }
                }
                paths.push(path.clone());
                Ok(())
            };
            if let Err(err) = inspect() {
                if strict {
                    return Err(err);
                }
                crate::diagnostics::host("warning", format!("Cannot recover run {run}: {err}"));
            }
        }
        let mut interruptions = Vec::new();
        if !recovered.is_empty() {
            update(&self.history_path(), |value| {
                if *value == json!({}) {
                    *value = json!([]);
                }
                let history = value.as_array_mut().context("Invalid run history")?;
                history.retain(recent);
                for row in recovered {
                    // A process may have exited after saving the real result.
                    if !history.iter().any(|entry| entry["runId"] == row["runId"]) {
                        interruptions.push((
                            string(&row["runId"])?.to_owned(),
                            string(&row["phase"])?.to_owned(),
                        ));
                        history.insert(0, row);
                    }
                }
                Ok(())
            })?;
        }
        // Only a newly committed interrupted row gets a warning. Failure to
        // reopen its log must never prevent history recovery or cleanup.
        for (run, phase) in &interruptions {
            crate::diagnostics::host("warning", format!("recovered run={run} phase={phase}"));
            if let Err(err) = self.log_interruption(run, phase) {
                crate::diagnostics::host_error("Cannot append interruption to run log", &err);
            }
        }
        for path in paths {
            if let Err(err) = fs::remove_file(path) {
                if strict {
                    return Err(err.into());
                }
                crate::diagnostics::host("warning", format!("Cannot retire run marker: {err}"));
            }
        }
        Ok(interruptions.len())
    }
}

fn interrupted(bytes: &[u8], run: uuid::Uuid) -> Option<Value> {
    let mut lines = std::str::from_utf8(bytes).ok()?.lines();
    let entry: Value = serde_json::from_str(lines.next()?).ok()?;
    let queued = entry["queuedAt"].as_u64()?;
    let app = entry["appId"].as_str()?;
    let (pkg, id) = app.split_once('/')?;
    crate::local_id(pkg).ok()?;
    let id = id.strip_prefix("command:").unwrap_or(id);
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || now().saturating_sub(queued) >= 30 * 86400
    {
        return None;
    }
    let version = semver::Version::parse(entry["version"].as_str()?).ok()?;
    let wait = lines.next().and_then(|s| s.parse::<u64>().ok());
    let mut record = json!({"appId":app, "runId":run.to_string(), "version":version.to_string(),
        "development":entry["development"].as_bool()?, "gpu":entry["gpu"].as_bool()?,
        "status":"interrupted", "phase":if wait.is_some() { "running" } else { "waiting" },
        "queuedAt":queued,"endedAt":now(),"durationMs":null,"queueMs":wait,
        "summary":{},"artifacts":[]});
    if record["development"] == true
        && let Some(key) = entry["developmentKey"].as_str()
        && Package::development_id(key) == Some(pkg)
    {
        record["developmentKey"] = json!(key);
    }
    Some(record)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Scratch, uid};

    fn fixture() -> Result<(Scratch, Store, Package)> {
        let scratch = Scratch::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))?;
        let store = Store::new(&scratch.0)?;
        let pkg = Package {
            language: Default::default(),
            root: scratch.0.clone(),
            development: true,
            manifest: json!({"id":"org.example.editor", "version":"2.3.0", "apps":{"edit":{}},
                "settings":{"fields":{"token":{"secret":true},"path":{}}}}),
        };
        Ok((scratch, store, pkg))
    }
    #[test]
    #[cfg(windows)]
    fn inaccessible_marker_does_not_hide_other_runs_or_get_lost() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let (_scratch, store, pkg) = fixture()?;
        let mut busy = store.pending(&pkg, "edit", &uid(), false)?.unwrap();
        let mut other = store.pending(&pkg, "edit", &uid(), false)?.unwrap();
        drop(busy.file.take());
        drop(other.file.take());
        let lock = File::options().read(true).share_mode(0).open(&busy.path)?;
        assert_eq!(store.history()?.len(), 1);
        assert!(busy.path.exists() && !other.path.exists());
        assert!(store.clear_history().is_err());
        drop(lock);
        assert_eq!(store.history()?.len(), 2);
        assert_eq!(store.recover_interrupted()?, 0);
        assert!(!busy.path.exists());
        Ok(())
    }

    #[test]
    fn live_and_interrupted_waiters_are_distinct() -> Result<()> {
        let (_scratch, store, pkg) = fixture()?;
        let run = uid();
        let mut lease = store.pending(&pkg, "edit", &run, true)?.unwrap();
        assert_eq!(store.recover_interrupted()?, 0);
        assert!(store.history()?.is_empty());
        // Simulate the OS closing the owner's handles without a terminal result.
        drop(lease.file.take());
        assert_eq!(store.recover_interrupted()?, 1);
        let history = store.history()?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["phase"], "waiting");
        assert_eq!(history[0]["runId"], run);
        assert_eq!(history[0]["development"], true);
        assert_eq!(history[0]["developmentKey"], pkg.key());
        assert!(history[0]["queueMs"].is_null());
        assert!(!lease.path.exists());
        Ok(())
    }
    #[test]
    fn recovery_appends_once_to_the_original_log_after_an_incomplete_line() -> Result<()> {
        let (_scratch, store, pkg) = fixture()?;
        let run = uid();
        let mut lease = store.pending(&pkg, "edit", &run, false)?.unwrap();
        let day = store.log_dir().join("runs/2025-12-31");
        fs::create_dir_all(&day)?;
        let log = day.join(format!("{run}.log"));
        fs::write(&log, "old entry\npartial")?;
        assert_eq!(store.recover_interrupted()?, 0);
        assert_eq!(fs::read_to_string(&log)?, "old entry\npartial");
        drop(lease.file.take());
        assert_eq!(store.recover_interrupted()?, 1);
        let saved = store.read_run_log(&run)?;
        assert!(saved.starts_with("old entry\npartial\n"));
        assert!(saved.ends_with("[warning] interrupted phase=waiting\n"));
        assert_eq!(store.history()?.len(), 1);
        assert_eq!(store.read_run_log(&run)?, saved);
        Ok(())
    }

    #[test]
    fn recovery_respects_log_policy_and_refuses_linked_files() -> Result<()> {
        let (_scratch, store, pkg) = fixture()?;
        let day = store.log_dir().join("runs/2025-12-31");
        for level in ["off", "error", "info"] {
            store.set_log_settings(&crate::diagnostics::LogSettings {
                level: level.into(),
                ..Default::default()
            })?;
            fs::create_dir_all(&day)?;
            let run = uid();
            let mut lease = store.pending(&pkg, "edit", &run, false)?.unwrap();
            let log = day.join(format!("{run}.log"));
            fs::write(&log, "unchanged\n")?;
            if level == "info" {
                fs::hard_link(&log, day.join("linked.txt"))?;
            }
            drop(lease.file.take());
            assert_eq!(store.recover_interrupted()?, 1);
            assert_eq!(fs::read_to_string(log)?, "unchanged\n");
        }
        Ok(())
    }

    #[test]
    fn interrupted_runs_keep_only_matching_development_keys() {
        let mut marker = json!({"appId":"org.test.video/edit", "version":"1.0.0",
            "development":true, "gpu":false, "queuedAt":now()});
        let run = uuid::Uuid::new_v4();
        for key in [
            Value::Null,
            json!("dev-org.test.video-not-a-digest"),
            json!(Package::development_key(
                "org.test.other",
                Path::new("other")
            )),
        ] {
            marker["developmentKey"] = key;
            let row = interrupted(marker.to_string().as_bytes(), run).unwrap();
            assert!(row.get("developmentKey").is_none());
            assert_eq!(row["appId"], marker["appId"]);
        }
    }

    #[test]
    fn final_result_wins_and_corrupt_markers_are_isolated() -> Result<()> {
        let (_scratch, store, pkg) = fixture()?;
        let run = uid();
        let mut lease = store.pending(&pkg, "edit", &run, false)?.unwrap();
        lease.admitted(22)?;
        store.record(&pkg, "edit", &json!({"runId":run, "status":"success"}), &[])?;
        drop(lease.file.take());
        fs::write(
            store.pending_dir().join(format!("{}.run", uid())),
            b"{broken",
        )?;
        assert_eq!(store.recover_interrupted()?, 0);
        let history = store.history()?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["status"], "success");
        assert_eq!(history[0]["developmentKey"], pkg.key());
        assert!(
            !history[0]["developmentKey"]
                .as_str()
                .unwrap()
                .contains(std::path::MAIN_SEPARATOR)
        );
        assert!(!lease.path.exists());
        Ok(())
    }
    #[test]
    fn clearing_or_disabling_history_does_not_resurrect_runs() -> Result<()> {
        let (_scratch, store, pkg) = fixture()?;
        let mut lease = store.pending(&pkg, "edit", &uid(), false)?.unwrap();
        drop(lease.file.take());
        store.clear_history()?;
        assert!(store.history()?.is_empty());
        let mut lease = store.pending(&pkg, "edit", &uid(), false)?.unwrap();
        drop(lease.file.take());
        store.set_preference("history", json!(false))?;
        assert!(store.pending(&pkg, "edit", &uid(), false)?.is_none());
        assert_eq!(store.recover_interrupted()?, 0);
        assert!(!lease.path.exists());
        store.set_preference("history", json!(true))?;
        assert!(store.history()?.is_empty());
        Ok(())
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn saved_credentials_can_be_reopened_replaced_and_removed() -> Result<()> {
        let (_scratch, store, mut pkg) = fixture()?;
        pkg.manifest["settings"]["fields"]["token"]["type"] = json!("string");
        pkg.manifest["apps"]["edit"]["usesSettings"] = json!(["token"]);
        for token in ["first-token", "replacement-token"] {
            store.save_settings(&pkg, &json!({"token":token}))?;
            let reopened = Store::new(store.anchor())?;
            assert!(!fs::read_to_string(store.state(&pkg))?.contains(token));
            assert_eq!(reopened.settings(&pkg)?, json!({}));
            let (values, secrets) = reopened.configured(&pkg, "edit")?;
            assert_eq!(values["token"], token);
            assert_eq!(secrets, [token]);
        }
        store.save_settings(&pkg, &json!({"token":null}))?;
        assert!(store.configured_secrets(&pkg)?.is_empty());
        assert_eq!(store.configured(&pkg, "edit")?.0, json!({}));
        Ok(())
    }

    #[test]
    fn presence_does_not_read_credentials_or_expose_removed_fields() -> Result<()> {
        let (_scratch, store, pkg) = fixture()?;
        write(
            &store.state(&pkg),
            &json!({"credentials":{"token":"invalid","path":"invalid","retired":"invalid"}}),
        )?;
        assert_eq!(store.configured_secrets(&pkg)?, vec!["token"]);
        assert_eq!(store.settings(&pkg)?, json!({}));
        Ok(())
    }
}
