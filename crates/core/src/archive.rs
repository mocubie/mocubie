use crate::{
    Package, Scratch, Store, local_id, manifest, residue::Work, state, storage::inspect_regular,
    string,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

mod imports;
mod packing;
pub use imports::ImportedPackage;

/// ZIP registration dates in Unix seconds. Older libraries may have neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PackageDates {
    pub added: Option<i64>,
    pub updated: Option<i64>,
}

impl PackageDates {
    fn read(record: &Value) -> Self {
        Self {
            added: record["addedAt"].as_i64(),
            updated: record["updatedAt"].as_i64(),
        }
    }
}

/// Keep the installation shown in the library bound to its registration,
/// even when the host cannot load its manifest.
#[derive(Clone, Debug)]
pub struct UnavailablePackage {
    id: String,
    registration: Option<(PathBuf, Value)>,
}

impl UnavailablePackage {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn can_uninstall(&self) -> bool {
        self.registration.is_some()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Removal<'a> {
    ById(&'a str),
    Installed(&'a Package),
    Unavailable(&'a UnavailablePackage),
}

impl Removal<'_> {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::ById(id) => id,
            Self::Installed(pkg) => pkg.id(),
            Self::Unavailable(pkg) => pkg.id(),
        }
    }
}

/// These entries are forbidden both in source payloads and in imported ZIPs.
fn excluded(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".git"
            | ".svn"
            | ".hg"
            | ".venv"
            | "venv"
            | "node_modules"
            | "__pycache__"
            | ".idea"
            | ".vscode"
            | ".mocubie"
            | ".cache"
            | ".pytest_cache"
            | ".ruff_cache"
            | ".mypy_cache"
            | ".npmrc"
            | ".pypirc"
            | ".env"
            | ".mocubieignore"
    ) || lower.starts_with(".env.")
        || lower.ends_with(".pyc")
        || lower.ends_with(".pyo")
}

fn portable(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name.contains(['\\', ':', '\0', '<', '>', '"', '|', '?', '*'])
        && !matches!(
            name.split('.')
                .next()
                .unwrap_or("")
                .to_ascii_uppercase()
                .as_str(),
            "CON"
                | "AUX"
                | "PRN"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}

/// Preview the uncompressed payload without creating a ZIP or running package code.
pub fn pack_preview(source: &Path, destination: &Path) -> Result<Value> {
    Ok(packing::Plan::new(source, destination)?.preview())
}

/// Pack only portable regular files. Revalidate the staged archive before publishing.
pub fn pack(source: &Path, destination: &Path) -> Result<Value> {
    let plan = packing::Plan::new(source, destination)?;
    let output = &plan.output;
    let scratch = Scratch::new(output.parent().unwrap())?;
    let staged = scratch.0.join(output.file_name().unwrap());
    plan.write(&staged)?;
    let unpacked = Scratch::new(&scratch.0)?;
    extract(&staged, &unpacked.0)?;
    let (manifest, warnings) =
        manifest::load_with_warnings(&unpacked.0).context("Packaged files failed validation")?;
    crate::runtime::requirements_files(&unpacked.0, &manifest)
        .context("Packaged dependencies failed validation")?;
    let mut digest = Sha256::new();
    let size = io::copy(&mut File::open(&staged)?, &mut digest)?;
    let hash = format!("{:x}", digest.finalize());
    fs::rename(staged, output)?;
    Ok(json!({"path":output,"size":size,"sha256":hash,"warnings":warnings}))
}

fn extract(zip: &Path, target: &Path) -> Result<Vec<Value>> {
    ensure!(
        zip.extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("zip"))
            && zip.is_file(),
        "Select a local ZIP file"
    );
    let mut archive = ZipArchive::new(File::open(zip)?)?;
    let mut remaining = 4_u64 * 1024 * 1024 * 1024;
    ensure!(archive.len() <= 100_000, "Too many archive entries");
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    let mut buffer = vec![0u8; 128 * 1024];
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let name = file.name().strip_suffix('/').unwrap_or(file.name());
        ensure!(
            file.enclosed_name().is_some()
                && !file.is_symlink()
                && name.split('/').all(|p| portable(p) && !excluded(p))
                && seen.insert(name.to_lowercase()),
            "Unsafe or duplicate ZIP entry {name}"
        );
        // Older archives may contain Finder sidecars. Validate their paths
        // like any other member, then skip them without extracting the data.
        if name.split('/').any(mocubie_runner::is_finder_metadata) {
            continue;
        }
        let path = target.join(name);
        if file.is_dir() {
            fs::create_dir_all(path)?;
            continue;
        }
        ensure!(file.size() <= remaining, "Expanded package exceeds 4 GiB");
        fs::create_dir_all(path.parent().unwrap())?;
        let mut output = File::create_new(path)?;
        let relative = name.to_owned();
        let size = file.size();
        let mut digest = Sha256::new();
        let mut stream = file.take(size + 1);
        let mut actual = 0;
        loop {
            let n = stream.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
            output.write_all(&buffer[..n])?;
            actual += n as u64;
        }
        ensure!(actual == size, "Invalid expanded size");
        files.push(json!({"path":relative,
            "size":size,"sha256":format!("{:x}",digest.finalize())}));
        remaining -= actual;
    }
    Ok(files)
}

fn installed_directory(path: &Path) -> Result<()> {
    let info = fs::symlink_metadata(path)?;
    ensure!(
        info.is_dir(),
        "Invalid installation directory at {}",
        path.display()
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            info.file_attributes() & 0x400 == 0,
            "Refusing an installation reparse point at {}",
            path.display()
        );
    }
    Ok(())
}

/// Work from a private copy. The digest used for confirmation identifies the
/// exact bytes that were unpacked, even if the original ZIP is replaced.
pub(crate) struct Staged {
    directory: Work,
    files: Vec<Value>,
    // Used only to prevent upgrades from deleting their own input ZIP.
    pub(crate) source: PathBuf,
    pub(crate) manifest: Value,
    pub(crate) sha256: String,
}

impl Staged {
    pub(crate) fn read(parent: &Path, zip: &Path) -> Result<Self> {
        Self::load(Work::new(parent, None)?, zip)
    }

    pub(crate) fn installation(store: &Store, zip: &Path) -> Result<Self> {
        let staging = store.packages.join(".staging");
        fs::create_dir_all(&staging)?;
        installed_directory(&store.packages)?;
        installed_directory(&staging)?;
        let directory = Work::new(&staging, Some((store, "archive")))?;
        Self::load(directory, zip)
    }

    fn load(directory: Work, zip: &Path) -> Result<Self> {
        let source = dunce::canonicalize(zip).context("Select a local ZIP file")?;
        ensure!(
            source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                && source.is_file(),
            "Select a local ZIP file"
        );
        let snapshot = directory.0.join("archive.zip");
        let mut input = File::open(&source)?;
        let mut output = File::create_new(&snapshot)?;
        let mut buffer = vec![0u8; 128 * 1024];
        let mut hash = Sha256::new();
        loop {
            let size = input.read(&mut buffer)?;
            if size == 0 {
                break;
            }
            hash.update(&buffer[..size]);
            output.write_all(&buffer[..size])?;
        }
        drop(output);
        let root = directory.0.join("code");
        fs::create_dir(&root)?;
        let files = extract(&snapshot, &root)?;
        fs::remove_file(snapshot)?;
        let manifest = manifest::load(&root)?;
        local_id(string(&manifest["id"])?)?;
        crate::runtime::requirements_files(&root, &manifest)?;
        Ok(Self {
            directory,
            files,
            source,
            manifest,
            sha256: format!("{:x}", hash.finalize()),
        })
    }

    fn place(&self, store: &Store) -> Result<(Work, Package)> {
        let base = store.packages.join(string(&self.manifest["id"])?);
        fs::create_dir_all(&base)?;
        installed_directory(&base)?;
        let slot = Work::new(&base, Some((store, "install")))?;
        let root = slot.0.join("code");
        fs::rename(self.directory.0.join("code"), &root)?;
        let pkg = Package::from_validated(root, false, &store.locale()?, &self.manifest)?;
        Ok((slot, pkg))
    }

    /// The caller holds the exclusive package lease. The old registration is
    /// untouched until the new code and environment have passed verification.
    pub(crate) fn publish(self, store: &Store, prior: Option<&Value>) -> Result<Package> {
        let (slot, pkg) = self.place(store)?;
        let base = store.packages.join(pkg.id());
        match prior {
            Some(prior) => store.prepare_upgrade(&pkg, prior)?,
            None => store.prepare_initial(&pkg)?,
        }
        ensure!(
            manifest::load(&pkg.root)? == *pkg.original(),
            "Package changed during environment preparation"
        );
        let baseline = crate::integrity::index(&pkg, &self.sha256, self.files);
        crate::integrity::require_valid(&pkg.root, &baseline, || store.verification_cancelled())?;
        let mut record = crate::integrity::write_inventory(&slot.0, &baseline)?;
        let current = base.join("current.json");
        // A repair replaces the slot with the same version. Preserve its dates,
        // including an unknown original date on older installations.
        if current.try_exists()? {
            let previous = state::read(&current)?;
            let dates = PackageDates::read(&previous);
            if let Some(added) = dates.added {
                record["addedAt"] = json!(added);
            }
            if previous["version"] != record["version"] {
                record["updatedAt"] = json!(state::now());
            } else if let Some(updated) = dates.updated {
                record["updatedAt"] = json!(updated);
            }
        } else {
            record["addedAt"] = json!(state::now());
        }
        state::write(&current, &record)?;
        slot.commit();
        Ok(pkg)
    }
}

impl Store {
    pub fn inspect(&self, zip: &Path) -> Result<Value> {
        Ok(self.inspect_checked(zip)?.0)
    }

    pub fn inspect_checked(&self, zip: &Path) -> Result<(Value, String)> {
        let _storage = self.storage_lock(false)?;
        let staged = Staged::read(&self.temp, zip)?;
        crate::runtime::compatible_platform(&staged.manifest)?;
        let display = manifest::load_localized(&staged.directory.0.join("code"), &self.locale()?)?;
        Ok((display.manifest, staged.sha256))
    }

    pub(crate) fn lease(&self, key: &str, exclusive: bool) -> Result<state::Lease> {
        let guard = state::lock(&self.packages.join(".locks"), key)?;
        if exclusive {
            guard
                .try_lock()
                .context("Package is active. Retry when its runs have finished")?;
        } else {
            guard.lock_shared()?;
        }
        Ok(state::Lease(guard))
    }

    pub fn install(&self, zip: &Path) -> Result<Package> {
        self.install_groups(zip, &[])
    }

    pub fn install_groups(&self, zip: &Path, groups: &[String]) -> Result<Package> {
        self.operation("install", None, || self.install_local(zip, groups, None))
    }

    pub fn install_checked(&self, zip: &Path, groups: &[String], sha256: &str) -> Result<Package> {
        self.operation("install", None, || {
            self.install_local(zip, groups, Some(sha256))
        })
    }

    fn install_local(
        &self,
        zip: &Path,
        groups: &[String],
        expected: Option<&str>,
    ) -> Result<Package> {
        let _storage = self.storage_lock(false)?;
        let staged = Staged::installation(self, zip)?;
        ensure!(
            expected.is_none_or(|hash| hash == staged.sha256),
            "ZIP changed. Review the package again"
        );
        let id = string(&staged.manifest["id"])?;
        crate::diagnostics::operation_phase("validated", Some(id));
        let _lease = self.lease(id, true)?;
        self.check_initial(&staged, groups)?;
        let prior = (!groups.is_empty()).then(|| json!({"groups":groups}));
        staged.publish(self, prior.as_ref())
    }

    fn check_initial(&self, staged: &Staged, groups: &[String]) -> Result<()> {
        crate::runtime::compatible_platform(&staged.manifest)?;
        let id = string(&staged.manifest["id"])?;
        let base = self.packages.join(id);
        ensure!(
            !base.join("current.json").try_exists()?,
            "Package {id} is already installed"
        );
        ensure!(
            !base.join("pending.json").try_exists()?,
            "Package {id} is already imported. Prepare its environment in Manage packages"
        );
        for group in groups {
            ensure!(
                staged.manifest["dependencies"].get(group).is_some(),
                "Unknown dependency group {group}"
            );
        }
        Ok(())
    }

    /// Call under a package lease, including after any change in lock mode.
    /// An older open window may still know a retired slot's absolute path.
    pub(crate) fn ensure_current(&self, pkg: &Package) -> Result<()> {
        if pkg.development {
            return Ok(());
        }
        local_id(pkg.id())?;
        let base = self.packages.join(pkg.id());
        let record = state::read(&base.join("current.json"))?;
        ensure!(
            record["version"] == pkg.manifest["version"]
                && record["slot"]
                    .as_str()
                    .is_some_and(|slot| uuid::Uuid::parse_str(slot).is_ok()
                        && pkg.root == base.join(slot).join("code")),
            "This package has changed. Reopen it from the current library"
        );
        Ok(())
    }

    pub(crate) fn current_lease(&self, pkg: &Package) -> Result<state::Lease> {
        let lease = self.lease(&pkg.key(), false)?;
        self.ensure_current(pkg)?;
        Ok(lease)
    }

    pub fn dev(&self, path: &Path) -> Result<Package> {
        let _storage = self.storage_lock(false)?;
        let pkg = Package::load_development(path, &self.locale()?)?;
        self.environment(&pkg, &[], true)?;
        Ok(pkg)
    }

    pub fn get(&self, id: &str) -> Result<Package> {
        let _storage = self.storage_lock(false)?;
        local_id(id)?;
        let _lease = self.lease(id, false)?;
        self.get_registered(id)
    }

    /// Read the atomic registration snapshot only for the displayed slot.
    pub fn package_dates(&self, pkg: &Package) -> Result<PackageDates> {
        if pkg.development {
            return Ok(PackageDates::default());
        }
        let _storage = self.storage_lock(false)?;
        let (slot, record) = self.read_registration(pkg.id())?;
        ensure!(slot.join("code") == pkg.root, "Package has changed");
        Ok(PackageDates::read(&record))
    }

    /// Read only host-managed paths. Call under the package lease.
    pub(crate) fn installation_record(&self, id: &str) -> Result<(PathBuf, Value)> {
        let (path, record) = self.read_registration(id)?;
        installed_directory(&path)?;
        Ok((path, record))
    }

    fn read_registration(&self, id: &str) -> Result<(PathBuf, Value)> {
        local_id(id)?;
        installed_directory(&self.packages)?;
        let base = self.packages.join(id);
        installed_directory(&base)?;
        let current = base.join("current.json");
        ensure!(
            inspect_regular(&current)?.is_file(),
            "Invalid installation record"
        );
        let record = state::read(&current)?;
        let slot = record["slot"]
            .as_str()
            .context("Package is not installed")?;
        let path = base.join(uuid::Uuid::parse_str(slot)?.to_string());
        Ok((path, record))
    }

    fn removal_record(&self, id: &str) -> Result<(PathBuf, Value)> {
        let (path, record) = self.read_registration(id)?;
        // Older uninstallers could move the slot before unregistering it.
        // Only a complete registration can be removed in that state.
        if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            semver::Version::parse(string(&record["version"])?)?;
            for key in ["sha256", "integritySha256"] {
                let digest = string(&record[key])?;
                ensure!(
                    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid installation digest"
                );
            }
        } else {
            installed_directory(&path)?;
        }
        Ok((path, record))
    }

    pub(crate) fn get_registered(&self, id: &str) -> Result<Package> {
        let (slot, record) = self.installation_record(id)?;
        let root = slot.join("code");
        installed_directory(&root)?;
        let pkg = Package::read_installed(root, &self.locale()?)?;
        ensure!(
            pkg.id() == id && pkg.manifest["version"] == record["version"],
            "Installation record mismatch for {id}"
        );
        Ok(pkg)
    }

    pub fn list(&self) -> Result<Vec<Package>> {
        let _storage = self.storage_lock(false)?;
        self.registered()
    }

    pub(crate) fn registered(&self) -> Result<Vec<Package>> {
        self.scan_registered(|_, error| Err(error))
    }

    /// Keep broken installations available for diagnostics without relaxing
    /// the all-or-nothing inventory used by storage operations.
    pub fn library_packages(&self) -> Result<(Vec<Package>, Vec<UnavailablePackage>)> {
        let _storage = self.storage_lock(false)?;
        let mut broken = Vec::new();
        let packages = self.scan_registered(|id, _| {
            broken.push(UnavailablePackage {
                registration: self.removal_record(&id).ok(),
                id,
            });
            Ok(())
        })?;
        broken.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Ok((packages, broken))
    }

    fn scan_registered(
        &self,
        mut on_error: impl FnMut(String, anyhow::Error) -> Result<()>,
    ) -> Result<Vec<Package>> {
        let mut list = vec![];
        if !self.packages.try_exists()? {
            return Ok(list);
        }
        for item in fs::read_dir(&self.packages)? {
            let item = item?;
            let id = item.file_name().to_string_lossy().to_string();
            if item.file_type()?.is_dir()
                && local_id(&id).is_ok()
                && item.path().join("current.json").is_file()
            {
                let _lease = self.lease(&id, false)?;
                match self.get_registered(&id) {
                    Ok(pkg) => list.push(pkg),
                    Err(error) => on_error(id, error)?,
                }
            }
        }
        list.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(list)
    }

    pub fn uninstall(&self, id: &str) -> Result<()> {
        self.uninstall_local(Removal::ById(id))
    }

    pub fn uninstall_checked(&self, pkg: &Package) -> Result<()> {
        ensure!(!pkg.development, "Cannot uninstall a development directory");
        self.uninstall_local(Removal::Installed(pkg))
    }

    pub fn uninstall_unavailable(&self, pkg: &UnavailablePackage) -> Result<()> {
        self.uninstall_local(Removal::Unavailable(pkg))
    }

    /// Recheck the exact installation after acquiring the exclusive lease.
    pub(crate) fn removal_slot(&self, target: Removal<'_>) -> Result<(PathBuf, Value)> {
        let current = self.removal_record(target.id())?;
        let matches = match target {
            Removal::ById(_) => true,
            Removal::Installed(pkg) => {
                pkg.root == current.0.join("code")
                    && pkg.manifest["version"] == current.1["version"]
            }
            Removal::Unavailable(pkg) => pkg.registration.as_ref() == Some(&current),
        };
        ensure!(
            matches,
            "This package has changed. Reopen it from the current library"
        );
        Ok(current)
    }

    fn uninstall_local(&self, target: Removal<'_>) -> Result<()> {
        let id = target.id();
        local_id(id)?;
        self.operation("uninstall", Some(id), || {
            let _storage = self.storage_lock(false)?;
            let _lease = self.lease(id, true)?;
            let (path, _) = self.removal_slot(target)?;
            let current = self.packages.join(id).join("current.json");
            if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
                // Never infer which unidentified .staging directory was moved.
                fs::remove_file(current)?;
                return Ok(());
            }
            self.remove_slot(&path, &current)
        })
    }

    fn remove_slot(&self, path: &Path, current: &Path) -> Result<()> {
        self.check_removal_references(&[path.to_owned()])?;
        // The registration is the commit point. A crash on either side leaves
        // either a usable installation or an identifiable, unreferenced slot.
        crate::residue::replacing(
            self,
            path,
            "retired-package",
            || Ok(fs::remove_file(current)?),
            |slot| {
                if let Err(err) = fs::remove_dir_all(slot) {
                    crate::diagnostics::host(
                        "warning",
                        format!("Uninstalled package needs cleanup: {err}"),
                    );
                }
            },
        )
    }
}
