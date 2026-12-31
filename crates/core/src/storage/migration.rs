//! Copy owned files only. Environments are reconstructed at their final paths,
//! while source registrations and development directories remain untouched.
use super::{checkpoint, comparable, purge, receipts::Receipt};
use crate::{Package, Scratch, Store, integrity, local_id, state, usage};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use walkdir::WalkDir;

struct Installation {
    pkg: Package,
    runtime: Value,
    size: u64,
}

pub(super) struct Inventory {
    preferences: Option<PathBuf>,
    installations: Vec<Installation>,
    imports: Vec<(crate::ImportedPackage, u64)>,
    data: Vec<(PathBuf, u64)>,
    bytes: u64,
    move_packages: bool,
    move_data: bool,
    move_root: bool,
}

pub(crate) fn inspect(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "Refusing a reparse point at {}",
            path.display()
        );
    }
    ensure!(
        metadata.is_file() || metadata.is_dir(),
        "Refusing a link or special file at {}",
        path.display()
    );
    Ok(metadata)
}

fn walk(
    root: &Path,
    cancel: &AtomicBool,
    mut visit: impl FnMut(&Path, &fs::Metadata) -> Result<()>,
) -> Result<u64> {
    let mut total = 0u64;
    for item in WalkDir::new(root)
        .follow_links(false)
        .follow_root_links(false)
    {
        checkpoint(cancel)?;
        let item = item?;
        let path = item.path();
        let info = inspect(path)?;
        if info.is_file() {
            if root.file_name().is_some_and(|name| name == ".mocubie")
                && path.file_name().is_some_and(|name| name == ".state.lock")
            {
                continue;
            }
            total = total
                .checked_add(info.len())
                .context("Storage size overflow")?;
        }
        visit(path, &info)?;
    }
    Ok(total)
}

fn empty(path: &Path) -> Result<()> {
    ensure!(
        fs::read_dir(path)?.next().is_none(),
        "{} is not empty. Switch libraries instead of merging them",
        path.display()
    );
    Ok(())
}

fn space(path: &Path, needed: u64) -> Result<()> {
    ensure!(
        usage::available(path)? >= needed,
        "Insufficient space at {}",
        path.display()
    );
    Ok(())
}

#[test]
fn space_check_rejects_an_impossible_copy_without_allocating_it() {
    let volume = Path::new(env!("CARGO_MANIFEST_DIR"));
    space(volume, 0).unwrap();
    let error = space(volume, u64::MAX).unwrap_err();
    assert!(error.to_string().starts_with("Insufficient space at "));
}

impl Inventory {
    pub fn read(source: &Store, target: &Store, cancel: &AtomicBool) -> Result<Self> {
        checkpoint(cancel)?;
        let before = source.layout()?;
        let after = target.layout()?;
        let move_root = before[0] != after[0];
        let move_packages = before[1] != after[1];
        let move_data = before[2] != after[2];
        let mut bytes = 0;
        let mut preferences = None;
        let mut installations = Vec::new();
        let mut imports = Vec::new();
        let mut data = Vec::new();

        if move_root {
            let prefs = source.root.join("preferences.json");
            if prefs.try_exists()? {
                ensure!(inspect(&prefs)?.is_file(), "Invalid preferences");
                source.preferences()?;
                bytes += fs::metadata(&prefs)?.len();
                preferences = Some(prefs);
            }
        }

        if move_packages {
            for record in source.pending_imports()? {
                let baseline = integrity::read(&record.slot, record.id(), &record.record)?;
                integrity::require_valid(&record.root(), &baseline, || {
                    cancel.load(std::sync::atomic::Ordering::Acquire)
                })?;
                let size = walk(&record.root(), cancel, |_, _| Ok(()))?
                    + inspect(&record.slot.join(integrity::NAME))?.len()
                    + inspect(&source.packages.join(record.id()).join("pending.json"))?.len();
                bytes += size;
                imports.push((record, size));
            }
            for pkg in source.registered()? {
                checkpoint(cancel)?;
                ensure!(
                    comparable(&pkg.root)?.starts_with(&before[1]),
                    "Package outside its installation directory"
                );
                let runtime = source.binding(&pkg)?;
                ensure!(
                    runtime.is_object() && runtime["groups"].is_array(),
                    "Missing runtime record for {}",
                    pkg.id()
                );
                let baseline = pkg.root.parent().unwrap().join(integrity::NAME);
                let metadata = inspect(&baseline)
                    .with_context(|| format!("Missing integrity record for {}", pkg.id()))?;
                ensure!(metadata.is_file(), "Invalid integrity record");
                let size = walk(&pkg.root, cancel, |_, _| Ok(()))? + metadata.len();
                bytes += size;
                installations.push(Installation { pkg, runtime, size });
            }
        }

        if move_data && source.data.try_exists()? {
            for entry in fs::read_dir(&source.data)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = entry.path();
                // The ownership marker survives a normal uninstall. Neither
                // an installation slot nor a matching data folder name is proof.
                let package = name != ".mocubie";
                if package && (local_id(&name).is_err() || !entry.file_type()?.is_dir()) {
                    continue;
                }
                if !inspect(&path)?.is_dir() || (package && !purge::marked(&path, &name)?) {
                    continue;
                }
                let size = walk(&path, cancel, |_, _| Ok(()))?;
                bytes += size;
                data.push((path, size));
            }
        }
        Ok(Self {
            preferences,
            installations,
            imports,
            data,
            bytes,
            move_packages,
            move_data,
            move_root,
        })
    }

    pub fn copy_bytes(&self) -> u64 {
        self.bytes
    }

    pub fn rebuild(&self) -> Vec<&str> {
        self.installations
            .iter()
            .map(|item| item.pkg.id())
            .collect()
    }

    pub fn restore(self, source: &Store, target: &Store, cancel: &AtomicBool) -> Result<Journal> {
        let mut journal = Journal {
            files: Vec::new(),
            directories: Vec::new(),
            slots: Vec::new(),
            receipt: Receipt::new(source, target)?,
        };
        if self.move_packages {
            empty(&target.packages)?;
            #[cfg(windows)]
            journal.directory(&target.packages.join(".staging"))?;
        }
        if self.move_data {
            empty(&target.data)?;
        }
        if self.move_root {
            let path = target.root.join("preferences.json");
            ensure!(
                !path.try_exists()?,
                "Destination already contains preferences. Use switch instead"
            );
            if let Some(from) = self.preferences {
                let file = journal.create(&path)?;
                journal
                    .receipt
                    .record(&from, &path, json!({"kind":"preferences"}), cancel)?;
                journal.copy_file(&from, &path, file, cancel)?;
            }
        }
        for (from, size) in self.data {
            checkpoint(cancel)?;
            space(&target.data, size)?;
            let dest = target.data.join(from.strip_prefix(&source.data)?);
            let key = from
                .file_name()
                .and_then(|name| name.to_str())
                .context("Invalid data directory")?;
            journal.directory(&dest)?;
            journal
                .receipt
                .record(&from, &dest, json!({"kind":"data","key":key}), cancel)?;
            journal.copy_tree(&from, &dest, cancel)?;
            ensure!(
                key == ".mocubie" || purge::marked(&dest, key)?,
                "Missing ownership marker for {key}"
            );
        }
        for (imported, size) in self.imports {
            checkpoint(cancel)?;
            space(&target.packages, size)?;
            let base = target.packages.join(imported.id());
            journal.directory(&base)?;
            let dest = target
                .packages
                .join(imported.slot.strip_prefix(&source.packages)?);
            journal.directory(&dest)?;
            let code = dest.join("code");
            journal.directory(&code)?;
            journal.copy_tree(&imported.root(), &code, cancel)?;
            for from in [
                imported.slot.join(integrity::NAME),
                source.packages.join(imported.id()).join("pending.json"),
            ] {
                let path = target.packages.join(from.strip_prefix(&source.packages)?);
                let file = journal.create(&path)?;
                journal.copy_file(&from, &path, file, cancel)?;
            }
        }
        for Installation { pkg, runtime, size } in self.installations {
            checkpoint(cancel)?;
            space(&target.packages, size)?;
            let base = target.packages.join(pkg.id());
            journal.directory(&base)?;
            let slot = Scratch::new(&base)?;
            let original = pkg.root.parent().context("Missing installation slot")?;
            journal.receipt.record(original, &slot.0, json!({
                "kind":"package","key":pkg.id(),"oldSlot":original.file_name().and_then(|s|s.to_str()),
                "newSlot":slot.0.file_name().and_then(|s|s.to_str()),"version":pkg.manifest["version"]
            }), cancel)?;
            let code = slot.0.join("code");
            journal.directory(&code)?;
            journal.copy_tree(&pkg.root, &code, cancel)?;
            let index = slot.0.join(integrity::NAME);
            let file = journal.create(&index)?;
            journal.copy_file(&original.join(integrity::NAME), &index, file, cancel)?;
            let mut registration =
                state::read(&source.packages.join(pkg.id()).join("current.json"))?;
            let baseline = integrity::read(&slot.0, pkg.id(), &registration)?;
            let cancelled = || cancel.load(std::sync::atomic::Ordering::Acquire);
            integrity::require_valid(&code, &baseline, cancelled)?;
            let restored = Package::read_installed(code, pkg.locale())?;
            ensure!(
                restored.original() == pkg.original() && restored.matches_source()?,
                "Manifest changed during migration"
            );
            target
                .rebuild(&restored, &runtime, cancel)
                .with_context(|| format!("Cannot restore the environment for {}", pkg.id()))?;
            integrity::require_valid(&restored.root, &baseline, cancelled)?;
            integrity::read(&slot.0, pkg.id(), &registration)?;
            journal.receipt.installed(&slot.0, cancel)?;
            checkpoint(cancel)?;
            registration["slot"] = json!(slot.0.file_name().unwrap().to_str());
            let mut file = journal.create(&base.join("current.json"))?;
            file.write_all(&serde_json::to_vec_pretty(&registration)?)?;
            file.sync_all()?;
            drop(file);
            ensure!(
                target.get_registered(pkg.id())?.root == restored.root,
                "Registration mismatch"
            );
            journal.slots.push(slot);
        }
        journal.receipt.seal()?;
        Ok(journal)
    }
}

pub(super) struct Journal {
    files: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    slots: Vec<Scratch>,
    receipt: Receipt,
}

impl Journal {
    fn directory(&mut self, path: &Path) -> Result<()> {
        fs::create_dir(path).with_context(|| format!("Cannot create {}", path.display()))?;
        self.directories.push(path.to_owned());
        Ok(())
    }

    fn create(&mut self, path: &Path) -> Result<File> {
        let file =
            File::create_new(path).with_context(|| format!("Cannot create {}", path.display()))?;
        self.files.push(path.to_owned());
        Ok(file)
    }

    fn copy_tree(&mut self, from: &Path, dest: &Path, cancel: &AtomicBool) -> Result<()> {
        walk(from, cancel, |path, info| {
            if path == from {
                return Ok(());
            }
            let target = dest.join(path.strip_prefix(from)?);
            if info.is_dir() {
                self.directory(&target)
            } else {
                let file = self.create(&target)?;
                self.copy_file(path, &target, file, cancel)
            }
        })?;
        Ok(())
    }

    fn copy_file(
        &mut self,
        from: &Path,
        to: &Path,
        mut output: File,
        cancel: &AtomicBool,
    ) -> Result<()> {
        let mut input = File::open(from)?;
        let before = input.metadata()?;
        let mut buffer = vec![0u8; 128 * 1024];
        let mut expected = Sha256::new();
        loop {
            checkpoint(cancel)?;
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            expected.update(&buffer[..n]);
            output.write_all(&buffer[..n])?;
        }
        output.sync_all()?;
        drop(output);
        let after = input.metadata()?;
        ensure!(
            before.len() == after.len() && before.modified()? == after.modified()?,
            "File changed while copying {}",
            from.display()
        );
        let mut actual = Sha256::new();
        let mut copy = File::open(to)?;
        loop {
            checkpoint(cancel)?;
            let n = copy.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            actual.update(&buffer[..n]);
        }
        ensure!(
            actual.finalize() == expected.finalize(),
            "Failed to verify {}",
            to.display()
        );
        Ok(())
    }

    pub fn commit(mut self) {
        self.files.clear();
        self.directories.clear();
        for slot in self.slots.drain(..) {
            slot.commit();
        }
        self.receipt.commit();
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        // Only remove files created exclusively by this operation. A directory
        // another process populated is left in place.
        for path in self.files.iter().rev() {
            let _ = fs::remove_file(path);
        }
        self.slots.clear();
        for path in self.directories.iter().rev() {
            let _ = fs::remove_dir(path);
        }
        self.receipt.remove_empty();
    }
}
