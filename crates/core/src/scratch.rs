//! A run can outlive its history setting. Keep an independent lease outside
//! the app's scratch directory, including while resolving options or waiting.
use crate::{
    Scratch, Store,
    state::Lease,
    storage::{inspect_regular, receipts},
};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    fs::{self, File, TryLockError},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(crate) struct RunScratch {
    pub(crate) directory: PathBuf,
    identity: Value,
    receipt: PathBuf,
    lease: Option<Lease>,
}

fn remove(directory: &Path, receipt: &Path, identity: &Value) -> Result<()> {
    if !fs::symlink_metadata(directory).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        ensure!(
            inspect_regular(directory)?.is_dir() && *identity == receipts::identity(directory)?,
            "Scratch directory changed"
        );
        fs::remove_dir_all(directory)?;
    }
    fs::remove_file(receipt)?;
    Ok(())
}

impl Drop for RunScratch {
    fn drop(&mut self) {
        // Keep the locked receipt until cleanup finishes. If a file is busy
        // the next recovery pass can retry without touching a replacement.
        if self.lease.is_some()
            && let Err(err) = remove(&self.directory, &self.receipt, &self.identity)
        {
            crate::diagnostics::host("warning", format!("Temporary files still in use: {err}"));
        }
    }
}

impl Store {
    fn scratch_journal(&self) -> PathBuf {
        self.anchor().join(".scratch")
    }

    pub(crate) fn run_scratch(&self) -> Result<RunScratch> {
        self.recover_scratch();
        let journal = self.scratch_journal();
        fs::create_dir_all(&journal)?;
        ensure!(
            inspect_regular(&journal)?.is_dir(),
            "Invalid scratch journal"
        );
        let directory = Scratch::new(&self.temp)?;
        let identity = receipts::identity(&directory.0)?;
        let receipt = journal.join(directory.0.file_name().unwrap());
        let mut file = File::create_new(&receipt)?;
        file.try_lock()?;
        let result = (|| -> Result<()> {
            file.write_all(&serde_json::to_vec(&identity)?)?;
            file.sync_data()?;
            Ok(())
        })();
        if let Err(err) = result {
            let _ = fs::remove_file(&receipt);
            return Err(err);
        }
        let run = RunScratch {
            lease: Some(Lease(file)),
            receipt,
            identity,
            directory: directory.0.clone(),
        };
        directory.commit();
        Ok(run)
    }

    pub(crate) fn recover_scratch(&self) {
        let journal = self.scratch_journal();
        if !inspect_regular(&journal).is_ok_and(|m| m.is_dir()) {
            return;
        }
        let Ok(entries) = fs::read_dir(journal) else {
            return;
        };
        for entry in entries.flatten() {
            if let Err(err) = self.reclaim_scratch(&entry.path()) {
                crate::diagnostics::host(
                    "warning",
                    format!("Cannot reclaim interrupted scratch: {err}"),
                );
            }
        }
    }

    fn reclaim_scratch(&self, receipt: &Path) -> Result<()> {
        let Some(name) = receipt.file_name().and_then(|n| n.to_str()) else {
            return Ok(());
        };
        if !uuid::Uuid::parse_str(name).is_ok_and(|v| v.to_string() == name)
            || !inspect_regular(receipt)?.is_file()
            || fs::metadata(receipt)?.len() == 0
        {
            return Ok(());
        }
        let file = File::options().read(true).write(true).open(receipt)?;
        match file.try_lock() {
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(TryLockError::Error(e)) => return Err(e.into()),
            Ok(()) => {}
        }
        let directory = self.temp.join(name);
        let saved: Value = serde_json::from_reader((&file).take(256 * 1024))?;
        // A different library location can use the same configuration anchor.
        if saved[0] != serde_json::json!(dunce::canonicalize(&self.temp)?.join(name)) {
            return Ok(());
        }
        ensure!(
            inspect_regular(&self.temp)?.is_dir(),
            "Invalid scratch location"
        );
        remove(&directory, receipt, &saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_requires_a_dead_owner_and_the_original_directory() -> Result<()> {
        let root = Scratch::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))?;
        let store = Store::new(&root.0)?;
        store.set_preference("history", Value::Bool(false))?;
        let active = store.run_scratch()?;
        let mut abandoned = store.run_scratch()?;
        let replaced = store.run_scratch()?;
        let old = abandoned.directory.clone();
        let substitute = replaced.directory.clone();
        drop(abandoned.lease.take());
        fs::rename(&substitute, root.0.join("moved"))?;
        fs::create_dir(&substitute)?;
        fs::write(substitute.join("keep"), "user data")?;
        drop(replaced);
        let unrelated = store.temp.join(crate::uid());
        fs::create_dir(&unrelated)?;
        store.recover_interrupted()?;
        assert!(!old.exists());
        assert!(active.directory.is_dir() && unrelated.is_dir());
        assert!(substitute.join("keep").is_file());
        drop(active);
        assert_eq!(fs::read_dir(store.scratch_journal())?.count(), 1);
        Ok(())
    }
}
