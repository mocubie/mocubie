use anyhow::{Context, Result};
use mocubie_core::{Package, Store, pack};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use uuid::Uuid;

const ID: &str = "org.example.upgrade";

struct Fixture {
    root: PathBuf,
    store: Store,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(Uuid::new_v4().to_string());
        fs::create_dir_all(&root)?;
        let root = dunce::canonicalize(root)?;
        Ok(Self {
            store: Store::new(root.join("library"))?,
            root,
        })
    }

    fn zip(&self, id: &str, version: &str, range: &str, message: &str) -> Result<PathBuf> {
        let source = self.root.join(Uuid::new_v4().to_string());
        fs::create_dir(&source)?;
        fs::write(
            source.join("manifest.yaml"),
            format!(
                r#"
manifest: 1
hostApi: "^0.1.0"
id: {id}
name: Upgrade
version: "{version}"
runtime: {{type: nodejs, version: "{range}"}}
settings:
  fields:
    theme: {{type: string}}
apps:
  run:
    name: Run
    entry: main.mjs
    params:
      label: {{type: string}}
    outputs:
      result: {{type: string}}
"#
            ),
        )?;
        fs::write(
            source.join("main.mjs"),
            format!("export function main(){{return {{result:'{message}'}}}}"),
        )?;
        Ok(PathBuf::from(
            pack(&source, &self.root)?["path"].as_str().unwrap(),
        ))
    }

    fn release(&self, version: &str) -> Result<PathBuf> {
        self.zip(ID, version, ">=18", version)
    }

    fn registration(&self) -> Result<Value> {
        let path = self.store.packages.join(ID).join("current.json");
        let record: Value = serde_json::from_slice(&fs::read(path)?)?;
        assert!(record.get("source").is_none());
        assert!(!record.to_string().contains(".zip"));
        Ok(record)
    }

    fn run(&self, pkg: &Package) -> Value {
        self.store.run(
            pkg,
            "run",
            &json!({}),
            None,
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn repair_requires_the_recorded_archive_and_rechecks_it_before_activation() -> Result<()> {
    let f = Fixture::new()?;
    let store = &f.store;
    let original = f.release("1.0.0")?;
    let old = store.install(&original)?;
    let dates = store.package_dates(&old)?;
    assert!(dates.added.is_some() && dates.updated.is_none());
    let old_bytes = fs::read(&original)?;
    fs::write(old.root.join("main.mjs"), "changed")?;
    let plan = store.preview_repair(ID, &original)?;
    assert_eq!(f.registration()?["sha256"], plan["sha256"]);
    let token = plan["token"].as_str().unwrap();
    for wrong in [
        f.release("2.0.0")?,
        f.zip("org.other.app", "1.0.0", ">=18", "test")?,
        f.zip(ID, "1.0.0", ">=18", "repacked")?,
    ] {
        assert!(store.preview_repair(ID, &wrong).is_err());
        assert!(store.repair_checked(ID, &wrong, token).is_err());
    }
    assert_eq!(store.get(ID)?.root, old.root);
    let original = f.root.join("renamed-repair.zip");
    fs::write(&original, old_bytes)?;
    let fixed = store.repair_checked(ID, &original, token)?;
    assert_eq!(store.package_dates(&fixed)?, dates);
    assert_eq!(f.registration()?["sha256"], plan["sha256"]);
    assert_eq!(f.run(&fixed)["outputs"]["result"], "1.0.0");
    assert!(store.repair_checked(ID, &original, token).is_err());
    let plan = store.preview_repair(ID, &original)?;
    fs::write(fixed.root.parent().unwrap().join("runtime.json"), "{")?;
    assert!(
        store
            .repair_checked(ID, &original, plan["token"].as_str().unwrap())
            .is_err()
    );
    let plan = store.preview_repair(ID, &original)?;
    assert_eq!(plan["restoresGroupSelection"], false);
    let recovered = store.repair_checked(ID, &original, plan["token"].as_str().unwrap())?;
    assert_eq!(f.run(&recovered)["outputs"]["result"], "1.0.0");
    assert_eq!(store.preview_package_cleanup()?["count"], 0);
    Ok(())
}

#[test]
fn upgrading_an_older_registration_does_not_invent_an_import_date() -> Result<()> {
    let f = Fixture::new()?;
    let pkg = f.store.install(&f.release("1.0.0")?)?;
    let mut registration = f.registration()?;
    registration.as_object_mut().unwrap().remove("addedAt");
    fs::write(
        f.store.packages.join(ID).join("current.json"),
        serde_json::to_vec(&registration)?,
    )?;
    assert_eq!(f.store.package_dates(&pkg)?, Default::default());
    let upgraded = f.store.upgrade(&f.release("1.1.0")?)?;
    let dates = f.store.package_dates(&upgraded)?;
    assert!(dates.added.is_none());
    assert!(dates.updated.is_some());
    Ok(())
}

#[test]
fn upgrade_preserves_data_history_and_settings_and_rejects_stale_handles() -> Result<()> {
    let f = Fixture::new()?;
    let store = &f.store;
    let old = store.install(&f.release("1.9.0")?)?;
    let added = store.package_dates(&old)?.added;
    store.save_settings(&old, &json!({"theme":"dark"}))?;
    store.save_preset(&old, "run", "daily", &json!({"label":"saved"}))?;
    assert_eq!(f.run(&old)["outputs"]["result"], "1.9.0");
    let pending = f.release("1.10.0")?;
    let model = store.data.join(ID).join("weights");
    fs::write(&model, b"preserved")?;
    assert!(store.install(&pending).is_err());
    let other = Store::new(&store.root)?;
    let preview = other.preview_upgrade(&pending)?;
    assert_eq!(preview["from"], "1.9.0");
    assert_eq!(preview["to"], "1.10.0");
    assert_eq!(preview["id"], ID);
    assert_eq!(preview["sha256"], store.inspect_checked(&pending)?.1);
    let next = other.upgrade_checked(&pending, preview["token"].as_str().unwrap())?;
    let dates = other.package_dates(&next)?;
    assert_eq!(dates.added, added);
    assert!(dates.updated.is_some());
    assert!(store.package_dates(&old).is_err());
    let verification = store.verify_package(&next)?;
    assert_eq!(verification["valid"], true);
    assert_eq!(verification["sha256"], preview["sha256"]);
    assert!(store.verify_package(&old).is_err());
    assert_eq!(f.registration()?["sha256"], preview["sha256"]);
    assert_ne!(old.root, next.root);
    assert_eq!(next.root, store.get(ID)?.root);
    assert!(store.uninstall_checked(&old).is_err());
    assert!(store.purge_checked(&old).is_err());
    assert_eq!(fs::read(model)?, b"preserved");
    assert!(
        store
            .save_settings(&old, &json!({"theme":"stale"}))
            .is_err()
    );
    assert!(
        store
            .save_preset(&old, "run", "daily", &Value::Null)
            .is_err()
    );
    assert!(store.rename_preset(&old, "run", "daily", "old").is_err());
    assert_eq!(store.settings(&next)?["theme"], "dark");
    assert_eq!(store.preset(&next, "run", Some("daily"))?["label"], "saved");
    assert!(f.run(&old)["runId"].is_null());
    assert_eq!(f.run(&next)["outputs"]["result"], "1.10.0");
    let history = store.history()?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[0]["version"], "1.10.0");
    assert_eq!(history[1]["version"], "1.9.0");
    store.purge_checked(&next)?;
    assert!(store.list()?.is_empty());
    Ok(())
}

#[test]
fn no_install_on_upgrade_no_downgrade_and_no_replacement_on_failure() -> Result<()> {
    let f = Fixture::new()?;
    let store = &f.store;
    let original = f.release("2.0.0")?;
    assert!(store.upgrade(&original).is_err());
    let pkg = store.install(&original)?;
    let record = store.binding(&pkg)?;
    let registration = f.registration()?;
    for invalid in [
        original,
        f.release("1.9.0")?,
        f.release("2.0.0+build")?,
        f.zip("org.example.other", "3.0.0", ">=18", "other")?,
    ] {
        assert!(store.preview_upgrade(&invalid).is_err());
        assert!(store.upgrade(&invalid).is_err());
    }
    let incompatible = f.zip(ID, "3.0.0", ">=999", "never")?;
    assert!(store.upgrade(&incompatible).is_err());
    let active = store.get(ID)?;
    assert_eq!(active.root, pkg.root);
    assert_eq!(f.registration()?, registration);
    assert_eq!(record, store.binding(&active)?);
    assert_eq!(f.run(&active)["outputs"]["result"], "2.0.0");
    assert_eq!(fs::read_dir(store.packages.join(".staging"))?.count(), 0);
    assert_eq!(fs::read_dir(store.packages.join(ID))?.count(), 2);
    Ok(())
}

#[test]
fn confirmation_detects_repacked_code_and_reinstalled_slot() -> Result<()> {
    let f = Fixture::new()?;
    let store = &f.store;
    let path = f.release("1.0.0")?;
    let (first, hash) = store.inspect_checked(&path)?;
    let repack = f.zip(ID, "1.0.0", ">=18", "modified")?;
    assert_eq!(repack, path);
    let (second, new_hash) = store.inspect_checked(&path)?;
    assert_eq!(first, second);
    assert_ne!(hash, new_hash);
    assert!(store.install_checked(&path, &[], &hash).is_err());
    assert!(store.install_groups(&path, &["absent".into()]).is_err());
    assert!(store.list()?.is_empty());
    store.install_checked(&path, &[], &new_hash)?;
    let pending = f.release("2.0.0")?;
    let preview = store.preview_upgrade(&pending)?;
    f.zip(ID, "2.0.0", ">=18", "repacked")?;
    assert!(
        store
            .upgrade_checked(&pending, preview["token"].as_str().unwrap())
            .is_err()
    );
    let preview = store.preview_upgrade(&pending)?;
    store.uninstall(ID)?;
    let old = store.install(&path)?;
    assert!(
        store
            .upgrade_checked(&pending, preview["token"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(f.run(&old)["outputs"]["result"], "modified");
    let active = store.upgrade(&pending)?;
    assert_eq!(f.run(&active)["outputs"]["result"], "repacked");
    Ok(())
}

#[test]
fn upgrade_during_a_real_run_is_rejected_until_the_lease_is_released() -> Result<()> {
    let f = Fixture::new()?;
    let store = &f.store;
    let pkg = store.install(&f.release("1.0.0")?)?;
    let pending = f.release("1.1.0")?;
    let peer = Store::new(&store.root)?;
    let mut busy = false;
    let result = store.run(
        &pkg,
        "run",
        &json!({}),
        None,
        false,
        &AtomicBool::new(false),
        &mut |event| {
            if event["type"] == "started" {
                busy = peer
                    .upgrade(&pending)
                    .unwrap_err()
                    .to_string()
                    .contains("active");
                // A second, shared lease from a settings window must remain usable.
                peer.save_preset(&pkg, "run", "during", &json!({"label":"running"}))
                    .unwrap();
            }
        },
    );
    assert!(busy);
    assert_eq!(result["outputs"]["result"], "1.0.0");
    let active = peer.upgrade(&pending)?;
    assert_eq!(
        store.preset(&active, "run", Some("during"))?["label"],
        "running"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_locked_file_left_after_upgrade_is_recoverable_without_touching_the_active_slot() -> Result<()>
{
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new()?;
    let store = &f.store;
    let old = store.install(&f.release("1.0.0")?)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(old.root.join("main.mjs"))?;
    let active = store.upgrade(&f.release("1.1.0")?)?;
    assert!(old.root.is_dir());
    drop(lock);
    let review = store.preview_package_cleanup()?;
    assert_eq!(review["count"], 1, "{review}");
    assert_eq!(review["items"][0]["kind"], "retired-package");
    let result = store.clean_packages_checked(review["token"].as_str().unwrap())?;
    assert_eq!(result["removed"], 1);
    assert!(!old.root.parent().unwrap().exists());
    assert_eq!(store.get(ID)?.root, active.root);
    assert_eq!(f.run(&active)["outputs"]["result"], "1.1.0");
    Ok(())
}

#[cfg(windows)]
#[test]
fn failed_atomic_publication_preserves_the_old_environment() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new()?;
    let pkg = f.store.install(&f.release("1.0.0")?)?;
    let pending = f.release("1.1.0")?;
    let record = f.store.packages.join(ID).join("current.json");
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&record)?;
    assert!(f.store.upgrade(&pending).is_err());
    drop(locked);
    assert_eq!(f.store.get(ID)?.root, pkg.root);
    assert_eq!(f.run(&pkg)["outputs"]["result"], "1.0.0");
    assert_eq!(fs::read_dir(f.store.packages.join(ID))?.count(), 2);
    Ok(())
}

#[test]
#[ignore = "Requires MOCUBIE_TEST_UV with a managed CPython 3.12"]
fn optional_python_groups_survive_an_upgrade_and_trigger_a_new_review_if_changed() -> Result<()> {
    let f = Fixture::new()?;
    let store = &f.store;
    let uv = std::env::var_os("MOCUBIE_TEST_UV").context("Set MOCUBIE_TEST_UV")?;
    store.set_preference("uvPath", json!(PathBuf::from(uv)))?;
    let source = f.root.join("python");
    fs::create_dir(&source)?;
    let archive = |version: &str, extra: &str| -> Result<PathBuf> {
        fs::write(
            source.join("manifest.yaml"),
            format!(
                r#"
manifest: 1
hostApi: "^0.1.0"
id: {ID}
name: Upgrade
version: "{version}"
runtime: {{ type: python, version: ">=3.12 <3.13" }}
dependencies:
  keep: {{ optional: true, file: keep.txt }}
  {extra}: {{ optional: true, file: extra.txt }}
apps:
  run:
    name: Run
    entry: main.py
    outputs:
      result: {{ type: string }}
"#
            ),
        )?;
        fs::write(
            source.join("main.py"),
            "def main(ctx): return {'result':ctx.packageVersion}",
        )?;
        fs::write(source.join("keep.txt"), "# Optional group\n")?;
        fs::write(source.join("extra.txt"), "# Extra group\n")?;
        Ok(PathBuf::from(
            pack(&source, &f.root)?["path"].as_str().unwrap(),
        ))
    };
    let old = store.install_groups(&archive("1.0.0", "gone")?, &["keep".into()])?;
    let next = archive("2.0.0", "added")?;
    let initial = store.preview_upgrade(&next)?;
    assert_eq!(initial["groups"], json!(["keep"]));
    store.prepare_group(&old, "gone")?;
    assert!(
        store
            .upgrade_checked(&next, initial["token"].as_str().unwrap())
            .is_err()
    );
    let preview = store.preview_upgrade(&next)?;
    assert_eq!(preview["removedGroups"], json!(["gone"]));
    let previous = store.binding(&old)?;
    let pkg = store.upgrade_checked(&next, preview["token"].as_str().unwrap())?;
    let binding = store.binding(&pkg)?;
    assert_eq!(binding["groups"], json!(["keep"]));
    assert_ne!(binding["interpreter"], previous["interpreter"]);
    assert_eq!(f.run(&pkg)["outputs"]["result"], "2.0.0");
    Ok(())
}
