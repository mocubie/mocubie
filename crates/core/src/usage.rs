//! Storage estimates and cleanup for Mocubie-owned dependency caches.

use crate::Store;
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    fs::{self, Metadata},
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Sum of file lengths, including each name for a hard-linked file.
    pub logical: u64,
    /// Estimated allocated bytes, deduplicated by volume and file ID.
    pub allocated: Option<u64>,
    /// Space available to the current user on the storage root's volume.
    pub available: Option<u64>,
    /// Estimated allocation released by removing the private caches.
    pub reclaimable: Option<u64>,
}

/// Free bytes for the current user on the requested volume, including quotas.
/// A new library may not exist yet, so use its closest existing ancestor.
pub fn available(path: &Path) -> Result<u64> {
    let absolute = std::path::absolute(path)?;
    let mut existing = absolute.as_path();
    while !existing.try_exists()? {
        existing = existing.parent().context("Storage volume unavailable")?;
    }
    let path = fs::canonicalize(existing)?;
    ensure!(path.is_dir(), "Expected a directory for the space check");
    platform::available(&path)
        .with_context(|| format!("Cannot query free space on {}", path.display()))
}

type FileId = (u64, u128);

pub(crate) fn single_link(path: &Path, meta: &Metadata) -> bool {
    platform::allocation(path, meta).is_some_and(|entry| entry.links == 1)
}

struct Allocation {
    id: FileId,
    bytes: u64,
    links: u64,
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        fs::OpenOptions,
        io,
        os::windows::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        ptr::null_mut,
    };
    use windows_sys::Win32::Storage::FileSystem::*;

    pub(super) fn available(path: &Path) -> Result<u64> {
        let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
        // UNC share paths need a trailing separator.
        if wide.last() != Some(&u16::from(b'\\')) {
            wide.push(u16::from(b'\\'));
        }
        wide.push(0);
        let mut bytes = 0;
        // SAFETY: The path is NUL-terminated and bytes is a valid output buffer.
        if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut bytes, null_mut(), null_mut()) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(bytes)
    }

    pub(super) fn redirected(meta: &Metadata) -> bool {
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    pub(super) fn allocation(path: &Path, meta: &Metadata) -> Option<Allocation> {
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let handle = file.as_raw_handle();
        let mut info = FILE_STANDARD_INFO::default();
        let mut identity = FILE_ID_INFO::default();
        // SAFETY: Each class is paired with its Win32 structure and buffer size.
        // The handle remains owned by file throughout all queries.
        unsafe {
            if GetFileInformationByHandleEx(
                handle,
                FileStandardInfo,
                (&raw mut info).cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            ) == 0
                || info.DeletePending
                || info.Directory
                || info.NumberOfLinks == 0
            {
                return None;
            }
            if GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&raw mut identity).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            ) == 0
            {
                return None;
            }
            let bytes = if meta.file_attributes()
                & (FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE)
                != 0
            {
                let mut compressed = FILE_COMPRESSION_INFO::default();
                if GetFileInformationByHandleEx(
                    handle,
                    FileCompressionInfo,
                    (&raw mut compressed).cast(),
                    size_of::<FILE_COMPRESSION_INFO>() as u32,
                ) == 0
                {
                    return None;
                }
                compressed.CompressedFileSize
            } else {
                info.AllocationSize
            };
            Some(Allocation {
                id: (
                    identity.VolumeSerialNumber,
                    u128::from_le_bytes(identity.FileId.Identifier),
                ),
                bytes: bytes.try_into().ok()?,
                links: info.NumberOfLinks.into(),
            })
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{
        ffi::CString,
        io,
        mem::MaybeUninit,
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
    };

    pub(super) fn available(path: &Path) -> Result<u64> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let mut result = MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: statvfs initializes result on success. The pathname remains valid.
        let stat = unsafe {
            if libc::statvfs(path.as_ptr(), result.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error().into());
            }
            result.assume_init()
        };
        // The two fields independently vary between u32 and u64 across Unix targets.
        #[allow(clippy::useless_conversion)]
        Ok(u64::from(stat.f_bavail).saturating_mul(u64::from(stat.f_frsize)))
    }

    pub(super) fn redirected(meta: &Metadata) -> bool {
        meta.is_symlink()
    }

    pub(super) fn allocation(_path: &Path, meta: &Metadata) -> Option<Allocation> {
        Some(Allocation {
            id: (meta.dev(), meta.ino().into()),
            bytes: meta.blocks().checked_mul(512)?,
            links: meta.nlink(),
        })
    }
}

struct FileUsage {
    bytes: u64,
    links: u64,
    cached_entries: u64,
}

#[derive(Default)]
struct Scan {
    logical: u64,
    files: HashMap<FileId, FileUsage>,
    unknown_allocation: bool,
    unknown_reclaim: bool,
}

impl Scan {
    fn add(&mut self, path: &Path, meta: &Metadata, cached: bool) {
        self.logical = self.logical.saturating_add(meta.len());
        let Some(allocation) = platform::allocation(path, meta) else {
            self.unknown_allocation = true;
            self.unknown_reclaim |= cached;
            return;
        };
        let file = self.files.entry(allocation.id).or_insert(FileUsage {
            bytes: allocation.bytes,
            links: allocation.links,
            cached_entries: 0,
        });
        // A concurrent writer may change file data or links during the scan.
        if file.links != allocation.links || file.bytes != allocation.bytes {
            self.unknown_allocation = true;
            self.unknown_reclaim |= cached || file.cached_entries != 0;
        }
        file.cached_entries += u64::from(cached);
    }

    fn tree(&mut self, root: &Path, cleanable: Option<&Path>) -> Result<()> {
        if !root.try_exists()? {
            return Ok(());
        }
        let mut directories = vec![root.to_path_buf()];
        while let Some(dir) = directories.pop() {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                // A run may have completed and released its temporary directory.
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                let meta = match entry.metadata() {
                    Ok(meta) => meta,
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Err(e) => return Err(e.into()),
                };
                if platform::redirected(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    directories.push(path);
                } else if meta.is_file() {
                    self.add(
                        &path,
                        &meta,
                        cleanable.is_some_and(|base| path.starts_with(base)),
                    );
                }
            }
        }
        Ok(())
    }

    fn finish(self, root: &Path) -> Usage {
        let mut allocated = 0u64;
        let mut reclaimable = 0u64;
        for file in self.files.into_values() {
            allocated = allocated.saturating_add(file.bytes);
            // A link in an environment or an unscanned directory keeps the allocation alive.
            if file.cached_entries == file.links {
                reclaimable = reclaimable.saturating_add(file.bytes);
            }
        }
        Usage {
            logical: self.logical,
            allocated: (!self.unknown_allocation).then_some(allocated),
            available: available(root).ok(),
            reclaimable: (!self.unknown_reclaim).then_some(reclaimable),
        }
    }
}

/// Resolve only the default cache owned by this store. An explicit override,
/// including one that happens to point under the root, is treated as shared.
fn private_cache(store: &Store, name: &str) -> Result<Option<PathBuf>> {
    let (key, path, other) = match name {
        "uv" => ("uvCache", &store.uv_cache, &store.npm_cache),
        "npm" => ("npmCache", &store.npm_cache, &store.uv_cache),
        _ => unreachable!(),
    };
    let parent = store.root.join("cache");
    if !store.storage_config()[key].is_null() || *path != parent.join(name) {
        return Ok(None);
    }
    if !plain_directory(&parent)? || !plain_directory(path)? {
        return Ok(None);
    }
    let cache = fs::canonicalize(path)?;
    ensure!(
        cache == fs::canonicalize(&store.root)?.join("cache").join(name),
        "Cache path was redirected: {}",
        path.display()
    );
    for protected in [&store.packages, &store.data, &store.temp, other] {
        if protected.try_exists()? {
            let resolved = fs::canonicalize(protected)?;
            ensure!(
                !resolved.starts_with(&cache) && !cache.starts_with(&resolved),
                "Cache overlaps another storage directory: {}",
                protected.display()
            );
        }
    }
    Ok(Some(cache))
}

fn plain_directory(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_dir() && !platform::redirected(&meta),
                "Expected a private cache directory without links: {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

impl Store {
    /// Estimate storage for managed locations only. Private cache entries with
    /// links outside the cleanup scope contribute no reclaimable bytes.
    pub fn usage(&self) -> Result<Usage> {
        let _guard = self.storage_lock(false)?;
        let mut scan = Scan::default();
        for path in [&self.packages, &self.data, &self.temp] {
            scan.tree(path, None)
                .with_context(|| format!("Cannot inspect {}", path.display()))?;
        }
        if let Some(uv) = private_cache(self, "uv")? {
            scan.tree(&uv, Some(&uv))?;
        }
        if let Some(npm) = private_cache(self, "npm")? {
            scan.tree(&npm, Some(&npm.join("_cacache")))?;
        }
        Ok(scan.finish(&self.root))
    }

    /// Clear only reconstructible cache data. The exclusive lock excludes
    /// installations, active runs, environment changes and storage migration.
    pub fn clear_cache(&self) -> Result<()> {
        self.operation("clear-cache", None, || self.clear_cache_inner())
    }

    fn clear_cache_inner(&self) -> Result<()> {
        let _guard = self.storage_lock(true)?;
        let uv = private_cache(self, "uv")?;
        let npm = private_cache(self, "npm")?.map(|root| root.join("_cacache"));
        let npm = match npm {
            Some(dir) if plain_directory(&dir)? => Some(dir),
            _ => None,
        };
        if let Some(dir) = uv
            && fs::read_dir(&dir)?.next().transpose()?.is_some()
        {
            let executable = self.detected("uv")?;
            let mut command = Command::new(executable);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x08000000);
            }
            let result = command
                .current_dir(&self.root)
                .env("UV_CACHE_DIR", &dir)
                .env_remove("UV_NO_CACHE")
                .env_remove("UV_CONFIG_FILE")
                .args(["--offline", "--no-config", "cache", "clean", "--cache-dir"])
                .arg(&dir)
                .output()
                .context("Cannot start uv to clear its private cache")?;
            ensure!(
                result.status.success(),
                "uv cache clean failed: {}",
                String::from_utf8_lossy(&result.stderr).trim()
            );
        }
        if let Some(dir) = npm {
            fs::remove_dir_all(dir).context("Cannot remove the npm content cache")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scratch;
    use serde_json::json;

    fn fixture() -> Result<(Scratch, Store)> {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let dir = Scratch::new(&base)?;
        let store = Store::new(dunce::canonicalize(&dir.0)?.join("home"))?;
        Ok((dir, store))
    }

    fn sample(path: &Path) -> Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, vec![0x5a; 65_536])?;
        Ok(())
    }

    #[test]
    fn counts_every_name_and_each_allocation_once() -> Result<()> {
        let (dir, store) = fixture()?;
        assert!(available(&store.root.join("new/path")).is_ok());
        let empty = store.usage()?;
        assert!(empty.available.is_some());
        let wheel = store.uv_cache.join("archive-v0/pkg/library.dll");
        sample(&wheel)?;
        let once = store.usage()?;
        let bytes = once.allocated.unwrap() - empty.allocated.unwrap();
        assert!(bytes > 0);
        assert_eq!(once.logical - empty.logical, 65_536);
        assert_eq!(once.reclaimable, Some(bytes));

        fs::hard_link(&wheel, store.uv_cache.join("other.dll"))?;
        let cached = store.usage()?;
        assert_eq!(cached.allocated, once.allocated);
        assert_eq!(cached.reclaimable, Some(bytes));
        let external = dir.0.join("outside.dll");
        fs::hard_link(&wheel, &external)?;
        assert_eq!(store.usage()?.reclaimable, Some(0));

        fs::create_dir_all(&store.packages)?;
        fs::hard_link(&wheel, store.packages.join("first.dll"))?;
        fs::hard_link(&wheel, store.packages.join("second.dll"))?;
        fs::remove_file(external)?;
        let linked = store.usage()?;
        assert_eq!(linked.logical - empty.logical, 4 * 65_536);
        assert_eq!(linked.allocated, once.allocated);
        assert_eq!(linked.reclaimable, Some(0));
        Ok(())
    }

    #[test]
    fn clean_only_private_npm_content_and_preserve_installed_files() -> Result<()> {
        let (_dir, store) = fixture()?;
        let cached = store.npm_cache.join("_cacache/content-v2/blob");
        sample(&cached)?;
        let bytes = store.usage()?.reclaimable.unwrap();
        assert!(bytes > 0);
        let installed = store.packages.join("node_modules/content");
        let log = store.npm_cache.join("_logs/diagnostic.log");
        let data = store.data.join("models/weights.bin");
        let temp = store.temp.join("run/work");
        for path in [&installed, &log, &data, &temp] {
            sample(path)?;
        }
        fs::hard_link(&installed, cached.with_file_name("linked"))?;
        assert_eq!(store.usage()?.reclaimable, Some(bytes));
        let active = store.storage_lock(false)?;
        assert!(store.clear_cache().is_err());
        assert!(cached.is_file());
        drop(active);
        store.clear_cache()?;
        assert!(!cached.exists());
        for path in [&installed, &log, &data, &temp] {
            assert_eq!(fs::metadata(path)?.len(), 65_536);
        }
        assert_eq!(store.usage()?.reclaimable, Some(0));
        store.clear_cache()?;
        Ok(())
    }

    #[test]
    fn shared_caches_are_excluded_from_estimates_and_cleanup() -> Result<()> {
        let (dir, mut store) = fixture()?;
        let before = store.usage()?;
        store.uv_cache = dir.0.join("shared/uv");
        store.npm_cache = dir.0.join("shared/npm");
        let uv = store.uv_cache.join("archive-v0/shared");
        let npm = store.npm_cache.join("_cacache/shared");
        sample(&uv)?;
        sample(&npm)?;
        assert_eq!(store.usage()?.logical, before.logical);
        assert_eq!(store.usage()?.reclaimable, Some(0));
        store.clear_cache()?;
        assert!(uv.is_file() && npm.is_file());
        Ok(())
    }

    #[test]
    fn explicit_cache_overrides_are_shared_even_under_the_storage_root() -> Result<()> {
        let (_dir, store) = fixture()?;
        let uv = store.uv_cache.join("archive-v0/user");
        let npm = store.npm_cache.join("_cacache/user");
        sample(&uv)?;
        sample(&npm)?;
        crate::state::write(
            &store.anchor.join("storage.json"),
            &json!({"uvCache":store.uv_cache, "npmCache":store.npm_cache}),
        )?;
        let shared = Store::new(&store.root)?;
        assert_eq!(shared.usage()?.reclaimable, Some(0));
        shared.clear_cache()?;
        assert!(uv.is_file() && npm.is_file());
        Ok(())
    }

    #[test]
    fn refuse_overlap_and_unavailable_uv_without_deleting_files() -> Result<()> {
        let (_dir, mut store) = fixture()?;
        let file = store.npm_cache.join("_cacache/data/model.bin");
        sample(&file)?;
        store.data = file.parent().unwrap().to_path_buf();
        assert!(store.clear_cache().is_err());
        assert!(file.exists());
        store.data = store.root.join("data");
        let uv = store.uv_cache.join("archive-v0/wheel");
        sample(&uv)?;
        store.set_preference("uvPath", json!(store.root.join("missing-uv")))?;
        assert!(store.clear_cache().is_err());
        assert!(uv.exists() && file.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_cache_links() -> Result<()> {
        let (dir, store) = fixture()?;
        let outside = dir.0.join("outside");
        let content = outside.join("_cacache/content");
        sample(&content)?;
        fs::create_dir_all(store.npm_cache.parent().unwrap())?;
        std::os::unix::fs::symlink(outside, &store.npm_cache)?;
        assert!(store.clear_cache().is_err());
        assert!(content.exists());
        Ok(())
    }

    #[test]
    #[ignore = "requires an explicitly selected local uv executable"]
    fn private_uv_cleanup_with_local_executable() -> Result<()> {
        let (dir, store) = fixture()?;
        let executable = std::env::var_os("MOCUBIE_TEST_UV").context("Set MOCUBIE_TEST_UV")?;
        store.set_preference("uvPath", json!(PathBuf::from(executable)))?;
        let cached = store.uv_cache.join("archive-v0/example/module.py");
        sample(&cached)?;
        fs::write(
            store.uv_cache.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )?;
        let installed = store.packages.join("module.py");
        fs::create_dir_all(&store.packages)?;
        fs::hard_link(&cached, &installed)?;
        let outside = dir.0.join("external/archive-v0/example/module.py");
        sample(&outside)?;
        store.clear_cache()?;
        assert!(!cached.exists());
        assert!(installed.is_file() && outside.is_file());
        Ok(())
    }
}
