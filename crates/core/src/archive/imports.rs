//! Desktop imports use their final installation slot from the start. Only
//! current.json is runnable. Failed or cancelled preparation leaves pending.json.
use super::*;
use crate::integrity;

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedPackage {
    id: String,
    pub(crate) slot: PathBuf,
    pub(crate) record: Value,
}

impl ImportedPackage {
    pub fn dates(&self) -> PackageDates {
        PackageDates::read(&self.record)
    }

    pub fn manifest(&self) -> &Value {
        &self.record["display"]
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn root(&self) -> PathBuf {
        self.slot.join("code")
    }

    fn read(store: &Store, id: &str) -> Result<Self> {
        let base = store.packages.join(id);
        installed_directory(&store.packages)?;
        installed_directory(&base)?;
        let path = base.join("pending.json");
        ensure!(
            inspect_regular(&path)?.is_file() && !base.join("current.json").try_exists()?,
            "Invalid import record"
        );
        let record = state::read(&path)?;
        ensure!(record["display"]["id"] == id, "Import record mismatch");
        let slot = base.join(uuid::Uuid::parse_str(string(&record["slot"])?)?.to_string());
        installed_directory(&slot)?;
        Ok(Self {
            id: id.to_owned(),
            slot,
            record,
        })
    }

    fn check(&self, store: &Store) -> Result<()> {
        ensure!(
            Self::read(store, self.id())? == *self,
            "Import changed. Reopen the package"
        );
        Ok(())
    }

    fn read_package(&self, store: &Store) -> Result<Package> {
        let root = self.root();
        installed_directory(&root)?;
        let pkg = Package::read_installed(root, &store.locale()?)?;
        ensure!(
            pkg.id() == self.id() && pkg.manifest["version"] == self.record["version"],
            "Import record mismatch"
        );
        Ok(pkg)
    }
}

impl Store {
    /// Validate and unpack the reviewed ZIP. Do not run installers or expose apps.
    pub fn import_checked(
        &self,
        zip: &Path,
        groups: &[String],
        expected: &str,
    ) -> Result<(ImportedPackage, Package)> {
        let _storage = self.storage_lock(false)?;
        let staged = Staged::installation(self, zip)?;
        ensure!(
            staged.sha256 == expected,
            "ZIP changed. Review the package again"
        );
        let id = string(&staged.manifest["id"])?;
        let _lease = self.lease(id, true)?;
        self.check_initial(&staged, groups)?;
        let (slot, pkg) = staged.place(self)?;
        let baseline = integrity::index(&pkg, &staged.sha256, staged.files);
        let mut record = integrity::write_inventory(&slot.0, &baseline)?;
        let m = &pkg.manifest;
        let apps: Vec<_> = m["apps"]
            .as_object()
            .into_iter()
            .flat_map(|a| a.values())
            .map(|app| &app["name"])
            .collect();
        record["addedAt"] = json!(state::now());
        record["groups"] = json!(groups);
        record["display"] = json!({
            "id":id, "name":m["name"], "version":m["version"], "author":m["author"],
            "runtime":m["runtime"], "apps":apps
        });
        state::write(&self.packages.join(id).join("pending.json"), &record)?;
        let imported = ImportedPackage {
            id: id.to_owned(),
            slot: slot.0.clone(),
            record,
        };
        slot.commit();
        Ok((imported, pkg))
    }

    pub fn imported_packages(&self) -> Result<Vec<ImportedPackage>> {
        let _storage = self.storage_lock(false)?;
        self.scan_imports(|id, err| {
            crate::diagnostics::host("warning", format!("Skipping pending import {id}: {err:#}"));
            Ok(())
        })
    }

    // Migration must never silently omit an unreadable package.
    pub(crate) fn pending_imports(&self) -> Result<Vec<ImportedPackage>> {
        self.scan_imports(|_, err| Err(err))
    }

    fn scan_imports(
        &self,
        on_error: impl Fn(&str, anyhow::Error) -> Result<()>,
    ) -> Result<Vec<ImportedPackage>> {
        let mut records = Vec::new();
        if self.packages.try_exists()? {
            installed_directory(&self.packages)?;
            for item in fs::read_dir(&self.packages)? {
                let item = item?;
                let id = item.file_name().to_string_lossy().into_owned();
                if !item.file_type()?.is_dir() || local_id(&id).is_err() {
                    continue;
                }
                let pending = item.path().join("pending.json");
                let read = || -> Result<Option<ImportedPackage>> {
                    if !pending.try_exists()? {
                        return Ok(None);
                    }
                    let _lease = self.lease(&id, false)?;
                    pending
                        .try_exists()?
                        .then(|| ImportedPackage::read(self, &id))
                        .transpose()
                };
                match read() {
                    Ok(Some(import)) => records.push(import),
                    Ok(None) => (),
                    Err(err) => on_error(&id, err)?,
                }
            }
        }
        records.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(records)
    }

    /// Read localized app metadata, icons and guide references without
    /// preparing an environment or publishing a runnable registration.
    pub fn import_details(&self, imported: &ImportedPackage) -> Result<Package> {
        let _storage = self.storage_lock(false)?;
        let _lease = self.lease(imported.id(), false)?;
        imported.check(self)?;
        imported.read_package(self)
    }

    pub fn prepare_import(&self, imported: &ImportedPackage) -> Result<Package> {
        let id = imported.id();
        self.operation("install", Some(id), || {
            let _storage = self.storage_lock(false)?;
            let _lease = self.lease(id, true)?;
            imported.check(self)?;
            let record = &imported.record;
            let root = imported.root();
            let baseline = integrity::read(&imported.slot, id, record)?;
            integrity::require_valid(&root, &baseline, || self.verification_cancelled())?;
            let pkg = imported.read_package(self)?;
            crate::runtime::requirements_files(&pkg.root, pkg.original())?;
            crate::diagnostics::operation_phase("validated", Some(id));
            self.prepare_pending(&pkg, &record["groups"])?;
            integrity::require_valid(&pkg.root, &baseline, || self.verification_cancelled())?;
            imported.check(self)?;
            let base = self.packages.join(id);
            fs::rename(base.join("pending.json"), base.join("current.json"))?;
            Ok(pkg)
        })
    }

    pub fn discard_import(&self, imported: &ImportedPackage) -> Result<()> {
        let _storage = self.storage_lock(false)?;
        let _lease = self.lease(imported.id(), true)?;
        imported.check(self)?;
        self.remove_slot(
            &imported.slot,
            &self.packages.join(imported.id()).join("pending.json"),
        )
    }
}
