//! A relocation is published by replacing storage.json. Keep an independent
//! receipt in the stable anchor so a process exit cannot turn a partial copy
//! into an installation, or mark the active side as a cleanup candidate.
use super::{checkpoint, comparable, development::FOLDERS, migration::inspect, overlap, purge};
use crate::{Store, array, local_id, state, string};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use walkdir::WalkDir;

const RECEIPTS: &str = ".migrations";

fn uuid(value: &str) -> Result<&str> {
    ensure!(
        uuid::Uuid::parse_str(value)?.to_string() == value,
        "Invalid migration identifier"
    );
    Ok(value)
}

// Detect directory replacement as well as redirected parents. A directory's
// modification time changes during a copy, so it cannot be used here.
pub(crate) fn identity(path: &Path) -> Result<Value> {
    let meta = inspect(path)?;
    #[cfg(windows)]
    let key = {
        use std::os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        };
        use windows_sys::Win32::Storage::FileSystem::*;
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut identity = FILE_ID_INFO::default();
        // SAFETY: FileIdInfo takes FILE_ID_INFO with its byte length. The
        // file handle and output buffer live for the entire synchronous call.
        let available = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut identity).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        ensure!(
            available != 0,
            "Cannot verify file identity at {}",
            path.display()
        );
        format!(
            "{}-{}-{}",
            identity.VolumeSerialNumber,
            u128::from_le_bytes(identity.FileId.Identifier),
            meta.creation_time()
        )
    };
    #[cfg(unix)]
    let key = {
        use std::os::unix::fs::MetadataExt;
        format!("{}-{}", meta.dev(), meta.ino())
    };
    Ok(json!([dunce::canonicalize(path)?, key]))
}

pub(super) struct Receipt {
    path: PathBuf,
    record: Value,
    created: Vec<PathBuf>,
}

impl Receipt {
    pub fn new(source: &Store, target: &Store) -> Result<Self> {
        let id = uuid(string(&target.locator["revision"])?)?;
        Ok(Self {
            path: source.anchor.join(RECEIPTS).join(format!("{id}.pending")),
            record: json!({"version":1,"id":id,"previous":source.locator["revision"],
                           "source":source.storage_config(),"target":target.storage_config(),"items":[]}),
            created: Vec::new(),
        })
    }

    // Only record a destination after create_new/create_dir has succeeded,
    // and before copying content or launching dependency installers.
    pub fn record(
        &mut self,
        from: &Path,
        to: &Path,
        mut item: Value,
        cancel: &AtomicBool,
    ) -> Result<()> {
        let dir = self.path.parent().unwrap();
        fs::create_dir_all(dir)?;
        purge::owned(dir, dir.parent().unwrap())?;
        // Storage devices without stable file IDs remain valid migration
        // targets. Their copies cannot be offered for automatic removal.
        item["from"] = identity(from).unwrap_or_default();
        item["to"] = identity(to).unwrap_or_default();
        self.created.push(to.to_owned());
        self.record["items"].as_array_mut().unwrap().push(item);
        state::write(&self.path, &self.record)?;
        // A source environment may contain links. Keep such originals and
        // still allow migration to build a clean environment at the target.
        if let Ok(tree) = Tree::scan(from, cancel) {
            self.record["items"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap()["before"] = json!(tree.digest);
        }
        checkpoint(cancel)?;
        Ok(())
    }

    pub fn seal(&self) -> Result<()> {
        if !self.created.is_empty() {
            state::write(&self.path, &self.record)?;
        }
        Ok(())
    }

    pub fn installed(&mut self, slot: &Path, cancel: &AtomicBool) -> Result<()> {
        // Installer output is not a byte copy of the old environment. Only a
        // complete recorded tree is eligible to be removed after interruption.
        if let Ok(tree) = Tree::scan(slot, cancel) {
            self.record["items"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap()["after"] = json!(tree.digest);
            self.seal()?;
        }
        checkpoint(cancel)
    }

    pub fn commit(&mut self) {
        if !self.created.is_empty() {
            // If the rename fails, the published locator revision still
            // identifies this receipt as complete on the next launch.
            let _ = fs::rename(&self.path, self.path.with_extension("done"));
        }
    }

    pub fn remove_empty(&self) {
        if !self.created.is_empty()
            && self
                .created
                .iter()
                .all(|p| matches!(p.try_exists(), Ok(false)))
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(crate) struct Tree {
    pub(crate) digest: String,
    pub(crate) bytes: u64,
    paths: Vec<(PathBuf, bool)>,
}

impl Tree {
    pub(crate) fn scan(root: &Path, cancel: &AtomicBool) -> Result<Self> {
        let mut digest = Sha256::new();
        let mut paths = Vec::new();
        let mut bytes = 0u64;
        for entry in WalkDir::new(root)
            .follow_root_links(false)
            .sort_by_file_name()
        {
            checkpoint(cancel)?;
            let path = entry?.into_path();
            let meta = inspect(&path)?;
            digest.update(path.strip_prefix(root)?.as_os_str().as_encoded_bytes());
            digest.update([0, u8::from(meta.is_dir())]);
            digest.update(meta.len().to_le_bytes());
            digest.update(
                meta.modified()?
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
                    .to_le_bytes(),
            );
            if meta.is_file() {
                bytes = bytes
                    .checked_add(meta.len())
                    .context("Directory size overflow")?;
            }
            paths.push((path, meta.is_dir()));
        }
        Ok(Self {
            digest: format!("{:x}", digest.finalize()),
            bytes,
            paths,
        })
    }

    pub(crate) fn check_removal(&self) -> Result<()> {
        for (path, directory) in &self.paths {
            let current = inspect(path)?;
            ensure!(current.is_dir() == *directory, "File type changed");
            #[cfg(windows)]
            ensure!(
                *directory || !current.permissions().readonly(),
                "Cannot clean up a read-only copy at {}",
                path.display()
            );
        }
        Ok(())
    }

    // Delete only the names that were inspected. Any file created by
    // another program during cleanup keeps its containing directory.
    pub(crate) fn remove(&self) -> Result<()> {
        for (path, is_dir) in self.paths.iter().rev() {
            if *is_dir {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            }
            .with_context(|| {
                format!(
                    "Could not remove {}. Some copies may already have been removed",
                    path.display()
                )
            })?;
        }
        Ok(())
    }
}

// Compare verified data against the live copy. An interrupted write may
// contain only the first part of its source. Never follow a parent link.
fn equivalent(file: &Path, live: &Path, live_root: &Path, interrupted: bool) -> Result<bool> {
    for dir in live
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(live_root))
    {
        ensure!(inspect(dir)?.is_dir(), "Invalid counterpart");
    }
    let original = inspect(live)?;
    let n = inspect(file)?.len();
    if !original.is_file() || n > original.len() || !interrupted && n != original.len() {
        return Ok(false);
    }
    let mut left = File::open(file)?;
    let mut right = File::open(live)?;
    let mut a = vec![0; 128 * 1024];
    let mut b = vec![0; a.len()];
    loop {
        let count = left.read(&mut a)?;
        if count == 0 {
            return Ok(true);
        }
        right.read_exact(&mut b[..count])?;
        if a[..count] != b[..count] {
            return Ok(false);
        }
    }
}

struct Review {
    summary: Value,
    receipt: PathBuf,
    remaining: Value,
    trees: Vec<Tree>,
    _leases: Vec<state::Lease>,
}

// A formerly selected location may now be used as an independent library.
// Hold every existing package lease, even for data-only migrations. A busy
// package must block deletion of its data, history and preferences together.
fn reserve_inactive(active: &Store, inactive: &Store) -> Result<Vec<state::Lease>> {
    let mut leases = Vec::new();
    let mut reserve = |path: &Path| -> Result<()> {
        ensure!(inspect(path)?.is_file(), "Invalid library lease");
        let file = File::options().read(true).write(true).open(path)?;
        file.try_lock()
            .context("The previous location is busy. Finish active tasks and retry cleanup")?;
        leases.push(state::Lease(file));
        Ok(())
    };
    let lock = inactive.root.join(".storage.lock");
    if lock.try_exists()? && comparable(&inactive.root)? != comparable(active.anchor())? {
        reserve(&lock)?;
    }
    let package_locks = inactive.packages.join(".locks");
    if package_locks.try_exists()? {
        purge::owned(&package_locks, &inactive.packages)?;
        for entry in fs::read_dir(package_locks)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "lock") {
                reserve(&path)?;
            }
        }
    }
    Ok(leases)
}

pub(crate) fn reference_path(path: &Path) -> PathBuf {
    let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    #[cfg(windows)]
    let path = PathBuf::from(path.to_string_lossy().to_lowercase());
    path
}

fn protect_values(value: &Value, protected: &mut Vec<PathBuf>) {
    match value {
        Value::String(path) if Path::new(path).is_absolute() => {
            protected.push(reference_path(Path::new(path)));
        }
        Value::Object(values) => {
            for child in values.values() {
                protect_values(child, protected);
            }
        }
        Value::Array(values) => {
            for child in values {
                protect_values(child, protected);
            }
        }
        _ => {}
    }
}

pub(crate) fn protect_settings(store: &Store, protected: &mut Vec<PathBuf>) -> Result<()> {
    let preferences = store.preferences()?;
    for key in ["nodePath", "uvPath"] {
        protect_values(&preferences[key], protected);
    }
    let host = store.data.join(".mocubie");
    if !host.try_exists()? {
        return Ok(());
    }
    purge::owned(&host, &store.data)?;
    for entry in fs::read_dir(&host)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || local_id(&entry.file_name().to_string_lossy()).is_err() {
            continue;
        }
        purge::owned(&entry.path(), &host)?;
        let path = entry.path().join("state.json");
        if path.try_exists()? {
            ensure!(inspect(&path)?.is_file(), "Invalid package state");
            let saved = state::read(&path)?;
            // Credentials are sealed and never needed for cleanup.
            protect_values(&saved["settings"], protected);
            for (_, app) in crate::object(&saved["apps"]) {
                protect_values(&app["memory"], protected);
                protect_values(&app["presets"], protected);
            }
        }
    }
    Ok(())
}

pub(crate) fn protect_references(store: &Store, protected: &mut Vec<PathBuf>) -> Result<()> {
    let settings = store.preferences()?;
    for (_, value) in crate::object(&settings[FOLDERS]) {
        if let Some(path) = value["path"].as_str() {
            protected.push(reference_path(Path::new(path)));
        }
    }
    for run in array(&state::read(&store.history_path())?) {
        for path in array(&run["artifacts"]).filter_map(Value::as_str) {
            protected.push(reference_path(Path::new(path)));
        }
    }
    Ok(())
}

impl Store {
    fn migration_receipt(&self, id: &str) -> Result<(PathBuf, Value, bool)> {
        let dir = self.anchor.join(RECEIPTS);
        purge::owned(&dir, &self.anchor)?;
        let done = dir.join(format!("{}.done", uuid(id)?));
        let path = if done.try_exists()? {
            done
        } else {
            done.with_extension("pending")
        };
        ensure!(inspect(&path)?.is_file(), "Invalid migration receipt");
        let record = state::read(&path)?;
        ensure!(
            record["version"] == 1 && record["id"] == id,
            "Invalid migration receipt"
        );
        let interrupted = path.extension().unwrap() == "pending" && self.locator["revision"] != id;
        Ok((path, record, interrupted))
    }

    /// This inexpensive list only offers reviews. No input from the caller
    /// determines a removal path. The full inventory is checked on demand.
    pub fn migration_copies(&self) -> Result<Vec<Value>> {
        let _guard = self.storage_lock(false)?;
        let dir = self.anchor.join(RECEIPTS);
        if !dir.try_exists()? {
            return Ok(Vec::new());
        }
        purge::owned(&dir, &self.anchor)?;
        let mut copies = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if !matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("pending" | "done")
            ) {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .context("Invalid receipt name")?;
            let (_, record, interrupted) = self.migration_receipt(id)?;
            if interrupted && self.locator["revision"] != record["previous"] {
                continue;
            }
            let locations = copy_locations(&record, interrupted)?;
            if !locations.is_empty()
                && locations.iter().all(|p| {
                    ![&self.root, &self.data, &self.packages]
                        .into_iter()
                        .any(|current| current == p)
                })
            {
                copies.push(json!({"id":id,"interrupted":interrupted,"locations":locations}));
            }
        }
        Ok(copies)
    }

    pub fn migration_cleanup_plan(&self, id: &str) -> Result<Value> {
        let _guard = self.storage_lock(true)?;
        Ok(self.review_migration(id)?.summary)
    }

    pub fn clean_migration(&self, plan: &Value) -> Result<()> {
        self.operation("clean-migration", None, || self.clean_migration_inner(plan))
    }

    fn clean_migration_inner(&self, plan: &Value) -> Result<()> {
        let _guard = self.storage_lock(true)?;
        let review = self.review_migration(string(&plan["id"])?)?;
        ensure!(
            &review.summary == plan,
            "Migration files changed. Review cleanup again"
        );
        ensure!(!review.trees.is_empty(), "No verified copies to remove");
        // Refuse a changed tree before starting deletion. A new or replaced
        // reparse point must never turn into an ancestor of a removal target.
        for tree in &review.trees {
            tree.check_removal()?;
        }
        for tree in &review.trees {
            tree.remove()?;
        }
        if array(&review.remaining["items"]).next().is_none() {
            fs::remove_file(review.receipt)?;
        } else {
            state::write(&review.receipt, &review.remaining)?;
        }
        Ok(())
    }

    fn review_migration(&self, id: &str) -> Result<Review> {
        let (receipt, record, interrupted) = self.migration_receipt(id)?;
        if interrupted {
            ensure!(
                record["previous"] == self.locator["revision"],
                "Library changed since the interrupted migration"
            );
        }
        let config = &record[if interrupted { "target" } else { "source" }];
        let inactive = Self::from_config(
            self.anchor.clone(),
            self.default_root.clone(),
            config.clone(),
        )?;
        inactive.layout()?;
        let leases = reserve_inactive(self, &inactive)?;
        let mut protected = self.layout()?;
        let root = protected.remove(0);
        protected.push(comparable(&self.anchor.join(RECEIPTS))?);
        protected.push(reference_path(&self.root.join("preferences.json")));
        protect_settings(self, &mut protected)?;
        // A caller may have explicitly saved output inside a former managed
        // directory or registered a nested development folder. Protect both.
        let mut stores = vec![self];
        if !interrupted {
            stores.push(&inactive);
        }
        for store in stores {
            protect_references(store, &mut protected)?;
        }
        let mut review = Review {
            summary: Value::Null,
            receipt,
            remaining: record.clone(),
            trees: Vec::new(),
            _leases: leases,
        };
        review.remaining["items"] = json!([]);
        let mut verified = record.clone();
        verified["items"] = json!([]);
        for item in array(&record["items"]) {
            let result = self.review_copy(item, &inactive, interrupted);
            let Ok(tree) = result else {
                review.remaining["items"]
                    .as_array_mut()
                    .unwrap()
                    .push(item.clone());
                continue;
            };
            if let Some(tree) = tree {
                let path = &tree.paths[0].0;
                let physical = reference_path(path);
                ensure!(
                    !root.starts_with(&physical)
                        && !protected.iter().any(|active| overlap(active, &physical)),
                    "Migration copy is still in use: {}",
                    path.display()
                );
                verified["items"].as_array_mut().unwrap().push(item.clone());
                review.trees.push(tree);
            }
        }
        let mut digest = Sha256::new();
        digest.update(serde_json::to_vec(&record)?);
        let mut bytes = 0u64;
        let mut files = 0usize;
        for tree in &review.trees {
            digest.update(tree.paths[0].0.as_os_str().as_encoded_bytes());
            digest.update(tree.digest.as_bytes());
            bytes = bytes.saturating_add(tree.bytes);
            files += tree.paths.iter().filter(|(_, dir)| !*dir).count();
        }
        let token = format!("{:x}", digest.finalize());
        let skipped = array(&review.remaining["items"]).count();
        review.summary = json!({"id":id,"token":token,"locations":copy_locations(&verified,interrupted)?,
            "interrupted":interrupted,"files":files,"bytes":bytes,"skipped":skipped,
            "available":!review.trees.is_empty()});
        Ok(review)
    }

    fn review_copy(
        &self,
        item: &Value,
        inactive: &Store,
        interrupted: bool,
    ) -> Result<Option<Tree>> {
        let key = item["key"].as_str().unwrap_or_default();
        let kind = string(&item["kind"])?;
        let (candidate, live) = match kind {
            "preferences" => (
                inactive.root.join("preferences.json"),
                self.root.join("preferences.json"),
            ),
            "data" => {
                if key != ".mocubie" {
                    local_id(key)?;
                }
                (inactive.data.join(key), self.data.join(key))
            }
            "package" => {
                local_id(key)?;
                let slot = uuid(string(
                    &item[if interrupted { "newSlot" } else { "oldSlot" }],
                )?)?;
                let current = self.get_registered(key)?;
                ensure!(
                    current.manifest["version"] == item["version"],
                    "Installed package changed"
                );
                let base = inactive.packages.join(key);
                purge::owned(&base, &inactive.packages)?;
                (base.join(slot), current.root.parent().unwrap().to_owned())
            }
            _ => anyhow::bail!("Invalid migration entry"),
        };
        if !candidate.try_exists()? {
            return Ok(None);
        }
        ensure!(
            identity(&candidate)? == item[if interrupted { "to" } else { "from" }],
            "Copy replaced"
        );
        ensure!(
            identity(&live)? == item[if interrupted { "from" } else { "to" }],
            "Live copy replaced"
        );
        let cancel = AtomicBool::new(false);
        let mut tree = Tree::scan(&candidate, &cancel)?;
        if !interrupted {
            ensure!(item["before"] == tree.digest, "Original copy changed");
        }
        if kind == "package" {
            if interrupted && item["after"] != tree.digest {
                ensure!(
                    item["after"].is_null()
                        && tree.paths.iter().all(|(path, _)| *path == candidate
                            || path.starts_with(candidate.join("code"))
                            || *path == candidate.join(crate::integrity::NAME)),
                    "Unverified partial environment"
                );
            }
            let base = candidate.parent().unwrap();
            let registration = base.join("current.json");
            let registered = registration.try_exists()?;
            if !interrupted || registered {
                ensure!(
                    inspect(&registration)?.is_file()
                        && inactive.get_registered(key)?.root == candidate.join("code"),
                    "Registration changed"
                );
            }
            for entry in fs::read_dir(base)? {
                let path = entry?.path();
                ensure!(
                    path == candidate || path == registration,
                    "Unexpected installation file"
                );
            }
            check_slot(&tree, &candidate, &live, interrupted)?;
            // Keep the exact verified names. A second recursive walk might
            // pick up files added after the slot inventory was checked.
            if registered {
                let registration = Tree::scan(&registration, &cancel)?;
                tree.digest.push_str(&registration.digest);
                tree.bytes = tree.bytes.saturating_add(registration.bytes);
                tree.paths.extend(registration.paths);
            }
            tree.paths.insert(0, (base.to_owned(), true));
            return Ok(Some(tree));
        }
        if kind == "data" && key != ".mocubie" {
            ensure!(
                purge::marked(&live, key)? && (interrupted || purge::marked(&candidate, key)?),
                "Unverified data"
            );
        }
        for (path, dir) in &tree.paths {
            let rel = path.strip_prefix(&candidate)?;
            if key == ".mocubie"
                && !interrupted
                && host_entry(rel, *dir)?
                && inspect(path)?.len() == 0
            {
                continue;
            }
            if *dir {
                ensure!(inspect(&live.join(rel))?.is_dir(), "Unknown data folder");
                continue;
            }
            let other = if kind == "preferences" {
                live.clone()
            } else {
                live.join(rel)
            };
            ensure!(
                equivalent(path, &other, &live, interrupted)?,
                "Data has changed"
            );
        }
        Ok(Some(tree))
    }
}

/// Only remove the known host layout. Empty lock files are intentionally
/// omitted from a migration and therefore need no duplicate.
fn host_entry(relative: &Path, directory: bool) -> Result<bool> {
    let mut parts = relative
        .iter()
        .map(|p| p.to_str().context("Unexpected host record"));
    let Some(first) = parts.next().transpose()? else {
        return Ok(false);
    };
    let second = parts.next().transpose()?;
    ensure!(parts.next().is_none(), "Unexpected host folder");
    if directory {
        ensure!(
            second.is_none() && (first == ".pending" || local_id(first).is_ok()),
            "Unexpected host folder"
        );
        return Ok(false);
    }
    match (first, second) {
        (".state.lock", None) | (".pending", Some(".pending.lock")) => Ok(true),
        ("history.json", None) => Ok(false),
        (".pending", Some(name)) => {
            uuid(
                name.strip_suffix(".run")
                    .context("Unexpected pending record")?,
            )?;
            Ok(false)
        }
        (key, Some(name @ ("state.json" | ".state.lock"))) => {
            local_id(key)?;
            Ok(name == ".state.lock")
        }
        _ => anyhow::bail!("Unknown host file"),
    }
}

fn check_slot(tree: &Tree, slot: &Path, live: &Path, interrupted: bool) -> Result<()> {
    let runtime = state::read(&slot.join("runtime.json"))?;
    let generation = runtime["generation"].as_str().map(uuid).transpose()?;
    ensure!(interrupted || generation.is_some(), "Unknown installation");
    for (path, dir) in &tree.paths {
        if path == slot {
            continue;
        }
        let rel = path.strip_prefix(slot)?;
        if rel.starts_with("code") || rel == Path::new(crate::integrity::NAME) {
            if *dir {
                ensure!(inspect(&live.join(rel))?.is_dir(), "Unknown package folder");
            } else {
                ensure!(
                    equivalent(path, &live.join(rel), live, interrupted)?,
                    "Package code changed"
                );
            }
        } else if rel != Path::new("runtime.json") {
            let mut parts = rel.iter();
            let id = uuid(
                parts
                    .next()
                    .and_then(|c| c.to_str())
                    .context("Unknown slot file")?,
            )?;
            ensure!(generation == Some(id), "Unrelated environment");
            let Some(name) = parts.next() else {
                ensure!(*dir, "Invalid environment");
                continue;
            };
            ensure!(
                matches!(name.to_str(), Some(".venv" | "node_modules"))
                    || (!*dir
                        && parts.next().is_none()
                        && matches!(name.to_str(), Some("package.json" | "package-lock.json"))),
                "Unexpected environment file"
            );
        }
    }
    Ok(())
}

fn copy_locations(record: &Value, interrupted: bool) -> Result<Vec<PathBuf>> {
    let config = &record[if interrupted { "target" } else { "source" }];
    let root = PathBuf::from(string(&config["root"])?);
    let mut paths = Vec::new();
    for item in array(&record["items"]) {
        let path = match string(&item["kind"])? {
            "preferences" => root.clone(),
            "data" => config["data"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("data")),
            "package" => config["packages"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("packages")),
            _ => anyhow::bail!("Invalid migration entry"),
        };
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}
