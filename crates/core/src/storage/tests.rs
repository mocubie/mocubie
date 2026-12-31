use super::*;
use crate::{Package, pack, string};
use std::fs;
#[cfg(windows)]
use std::fs::File;

#[cfg(unix)]
#[test]
fn storage_lease_ends_even_if_a_child_still_has_a_duplicate_descriptor() -> Result<()> {
    let (_root, store) = fixture()?;
    let lease = store.storage_lock(false)?;
    let _duplicate = lease.0.try_clone()?;
    assert!(store.storage_lock(true).is_err());
    drop(lease);
    store.storage_lock(true)?;
    Ok(())
}

#[test]
#[ignore = "Requires MOCUBIE_TEST_UV and a uv-managed CPython 3.12"]
fn python_migration_rebuilds_venv_and_restores_optional_groups() -> Result<()> {
    let (base, store) = fixture()?;
    let uv = std::env::var_os("MOCUBIE_TEST_UV").context("Set MOCUBIE_TEST_UV")?;
    store.set_preference("uvPath", json!(PathBuf::from(uv)))?;
    let source = base.0.join("source");
    fs::create_dir(&source)?;
    fs::write(
        source.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.python
version: "1.0.0"
name: Python test
runtime: { type: python, version: ">=3.12 <3.13" }
dependencies:
  extra: { optional: true, file: requirements-extra.txt }
apps:
  run:
    name: Run
    entry: main.py
    requires: [extra]
    outputs:
      path: { type: string }
"#,
    )?;
    fs::write(
        source.join("main.py"),
        "import sys\ndef main(ctx): return {'path':sys.executable}",
    )?;
    fs::write(
        source.join("requirements-extra.txt"),
        "# Optional test group\n",
    )?;
    let archive = pack(&source, &base.0)?;
    let pkg = store.install(Path::new(string(&archive["path"])?))?;
    store.prepare_group(&pkg, "extra")?;
    let original = store.binding(&pkg)?;
    let dev = store.dev(&source)?;
    let dev_python = store.binding(&dev)?["interpreter"].clone();
    assert_ne!(original["interpreter"], dev_python);
    assert!(
        Path::new(string(&dev_python)?).starts_with(store.packages.join(".dev").join(dev.key()))
    );
    store.remember_development(&dev)?;
    let next = store.migrate(
        &json!({"root":base.0.join("other")}),
        &AtomicBool::new(false),
    )?;
    let restored = next.get(pkg.id())?;
    let copy = next.active_development()?[0].restore()?;
    assert_eq!(copy.root, dev.root);
    assert!(next.binding(&copy)?["interpreter"].is_null());
    assert!(Path::new(string(&dev_python)?).is_file());
    let record = next.binding(&restored)?;
    assert_eq!(record["groups"], json!(["extra"]));
    assert_ne!(original["interpreter"], record["interpreter"]);
    assert!(Path::new(string(&original["interpreter"])?).is_file());
    let result = next.run(
        &restored,
        "run",
        &json!({}),
        None,
        false,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert_eq!(result["status"], "success", "{result}");
    assert!(Path::new(string(&result["outputs"]["path"])?).starts_with(&next.packages));
    Ok(())
}

fn fixture() -> Result<(Scratch, Store)> {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target");
    let base = Scratch::new(&parent)?;
    let store = Store::new(base.0.join("anchor"))?;
    Ok((base, store))
}

fn install(base: &Scratch, store: &Store) -> Result<Option<Package>> {
    if store.detected("node").is_err() {
        return Ok(None);
    }
    let archive = node_archive(base)?;
    let pkg = store.install(Path::new(string(&archive["path"])?))?;
    Ok(Some(pkg))
}

fn node_archive(base: &Scratch) -> Result<Value> {
    let path = base.0.join("source");
    fs::create_dir(&path)?;
    fs::write(
        path.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.test
name: Test
version: "1.0.0"
runtime: { type: nodejs, version: ">=18" }
apps:
  run:
    name: Run
    entry: index.mjs
    params:
      label: {type: string}
    outputs:
      result: {type: integer}
"#,
    )?;
    fs::write(
        path.join("index.mjs"),
        "export function main(){return {result: 42}}",
    )?;
    pack(&path, &base.0)
}

#[test]
fn purge_protects_recorded_outputs_and_open_or_closed_development_sources() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let data = store.task_data(pkg.id())?;
    let output = data.join("report.txt");
    fs::write(&output, "keep")?;
    let history = json!([{"appId":format!("{}/run",pkg.id()),"artifacts":[output]}]);
    state::write(&store.history_path(), &history)?;
    assert!(store.purge_checked(&pkg).is_err());
    assert_eq!(state::read(&store.history_path())?, history);
    assert_eq!(fs::read(&output)?, b"keep");
    assert_eq!(store.get(pkg.id())?.root, pkg.root);
    fs::rename(&output, base.0.join("report.txt"))?;
    let source = data.join("drafts");
    fs::rename(base.0.join("source"), &source)?;
    let dev = store.open_development(&source)?;
    store.add_development(&dev)?;
    assert!(store.purge_checked(&pkg).is_err());
    store.close_development(&dev.root, dev.id())?;
    assert!(store.purge_checked(&pkg).is_err());
    assert!(source.join("index.mjs").is_file());
    store.uninstall_checked(&pkg)?;
    assert!(source.join("index.mjs").is_file());
    Ok(())
}

#[test]
fn managed_outputs_survive_disabled_or_cleared_history_without_storing_paths() -> Result<()> {
    let (base, store) = fixture()?;
    if store.detected("node").is_err() {
        return Ok(());
    }
    node_archive(&base)?;
    let source = base.0.join("source");
    let manifest = source.join("manifest.yaml");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)?.replace(
            "result: {type: integer}",
            "result: {type: file}\n      rows: {type: table, columns: {link: {type: file}}}",
        ),
    )?;
    fs::write(
        source.join("index.mjs"),
        r#"
       import fs from 'node:fs';
       import path from 'node:path';
       export function main(ctx){
           const result=path.join(ctx.paths.data,'my-report.txt');
           fs.writeFileSync(result,'keep');
           const link=path.join(ctx.paths.data,'linked.txt');
           fs.writeFileSync(link,'keep');
           return {result,rows:[{link}]};
       }"#,
    )?;
    let dest = base.0.join("dist");
    fs::create_dir(&dest)?;
    let archive = pack(&source, &dest)?;
    for history in [false, true] {
        store.set_preference("history", json!(history))?;
        let pkg = store.install(Path::new(string(&archive["path"])?))?;
        let result = store.run(
            &pkg,
            "run",
            &json!({}),
            None,
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(result["status"], "success", "{result}");
        let output = Path::new(string(&result["outputs"]["result"])?);
        assert_eq!(store.history()?.len(), usize::from(history));
        store.clear_history()?;
        assert!(
            !fs::read_to_string(
                store
                    .data
                    .join(".mocubie")
                    .join(pkg.id())
                    .join("state.json")
            )?
            .contains("my-report")
        );
        assert!(store.purge_checked(&pkg).is_err());
        assert_eq!(fs::read(output)?, b"keep");
        fs::rename(output, base.0.join(format!("report-{history}")))?;
        assert!(store.purge_checked(&pkg).is_err());
        let linked = Path::new(string(&result["outputs"]["rows"][0]["link"])?);
        fs::rename(linked, base.0.join(format!("linked-{history}")))?;
        store.purge_checked(&pkg)?;
    }
    Ok(())
}

#[test]
fn interrupted_purge_rolls_back_before_commit_and_finishes_after_commit() -> Result<()> {
    let (_base, store) = fixture()?;
    let data = store.task_data("org.example.test")?;
    let file = data.join("model");
    fs::write(&file, "keep")?;
    for committed in [false, true] {
        let mut plan = store.plan_retirement(std::slice::from_ref(&data))?;
        state::write(&store.purge_receipt(), &plan)?;
        let trash = data.with_file_name(format!(".purge-{}", string(&plan["entries"][0]["id"])?));
        fs::rename(&data, &trash)?;
        if committed {
            plan["committed"] = json!(true);
            state::write(&store.purge_receipt(), &plan)?;
        }
        let reopened = Store::new(store.anchor())?;
        reopened.list()?;
        assert_eq!(file.exists(), !committed);
        assert!(!trash.exists() && !store.purge_receipt().exists());
        reopened.list()?;
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn failed_purge_restores_registration_state_and_data_before_returning() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let file = store.task_data(pkg.id())?.join("model");
    fs::write(&file, "keep")?;
    let pins = json!([format!("{}/run", pkg.id())]);
    store.set_preference("pins", pins.clone())?;
    state::write(&store.history_path(), &json!([]))?;
    // The last rename fails after quarantining both the slot and preferences.
    let lock = File::options()
        .read(true)
        .share_mode(3)
        .open(store.history_path())?;
    assert!(store.purge_checked(&pkg).is_err());
    assert_eq!(store.get(pkg.id())?.root, pkg.root);
    assert_eq!(fs::read(&file)?, b"keep");
    assert_eq!(store.preferences()?["pins"], pins);
    assert!(!store.purge_receipt().exists());
    drop(lock);
    store.purge_checked(&pkg)?;
    assert!(!file.exists());
    Ok(())
}

#[test]
#[cfg(windows)]
fn post_commit_cleanup_retries_without_blocking_other_operations() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let (_base, store) = fixture()?;
    let data = store.task_data("org.example.test")?;
    fs::write(data.join("busy"), "file")?;
    let mut plan = store.plan_retirement(std::slice::from_ref(&data))?;
    let trash = data.with_file_name(format!(".purge-{}", string(&plan["entries"][0]["id"])?));
    fs::rename(&data, &trash)?;
    let lock = File::options()
        .read(true)
        .share_mode(3)
        .open(trash.join("busy"))?;
    plan["committed"] = json!(true);
    state::write(&store.purge_receipt(), &plan)?;
    let reopened = Store::new(store.anchor())?;
    assert!(reopened.list()?.is_empty());
    assert!(trash.exists() && store.purge_receipt().exists());
    drop(lock);
    reopened.preview_package_cleanup()?;
    assert!(!trash.exists() && !store.purge_receipt().exists());
    Ok(())
}

#[test]
#[cfg(windows)]
fn locked_uninstall_retains_only_a_reviewable_slot_and_allows_reinstall() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let (base, store) = fixture()?;
    if store.detected("node").is_err() {
        return Ok(());
    }
    let archive = node_archive(&base)?;
    let zip = Path::new(string(&archive["path"])?);
    let old = store.install(zip)?;
    let file = old.root.join("index.mjs");
    let lock = File::options().read(true).share_mode(3).open(&file)?;
    store.uninstall_checked(&old)?;
    assert!(file.exists() && store.list()?.is_empty());
    drop(lock);
    let reopened = Store::new(store.anchor())?;
    let live = reopened.install(zip)?;
    let plan = reopened.preview_package_cleanup()?;
    assert_eq!(plan["count"], 1, "{plan}");
    reopened.clean_packages_checked(string(&plan["token"])?)?;
    assert!(!file.exists());
    assert_eq!(reopened.get(live.id())?.root, live.root);
    Ok(())
}

#[test]
fn interrupted_legacy_uninstall_can_unregister_without_claiming_unknown_staging() -> Result<()> {
    let (base, store) = fixture()?;
    if store.detected("node").is_err() {
        return Ok(());
    }
    let archive = node_archive(&base)?;
    let zip = Path::new(string(&archive["path"])?);
    let pkg = store.install(zip)?;
    let moved = store.packages.join(".staging").join(uid());
    fs::rename(pkg.root.parent().unwrap(), &moved)?;
    let reopened = Store::new(store.anchor())?;
    let (_, broken) = reopened.library_packages()?;
    assert!(broken[0].can_uninstall());
    assert!(reopened.purge_unavailable(&broken[0]).is_err());
    reopened.uninstall_unavailable(&broken[0])?;
    let replacement = reopened.install(zip)?;
    assert!(replacement.root.is_dir() && moved.join("code/index.mjs").is_file());
    assert_eq!(reopened.preview_package_cleanup()?["count"], 0);
    Ok(())
}

#[test]
fn broken_import_is_isolated_for_display_but_stops_migration() -> Result<()> {
    let (base, store) = fixture()?;
    let archive = node_archive(&base)?;
    let (good, _) = store.import_checked(
        Path::new(string(&archive["path"])?),
        &[],
        string(&archive["sha256"])?,
    )?;
    let invalid = store.packages.join("org.example.bad/pending.json");
    fs::create_dir_all(invalid.parent().unwrap())?;
    fs::write(&invalid, "{")?;
    assert_eq!(store.imported_packages()?, std::slice::from_ref(&good));
    assert!(store.pending_imports().is_err());
    assert!(
        store
            .migrate(
                &json!({"root":base.0.join("other")}),
                &AtomicBool::new(false)
            )
            .is_err()
    );
    assert!(good.root().exists() && invalid.exists());
    fs::remove_file(invalid)?;
    assert_eq!(store.pending_imports()?, [good]);
    Ok(())
}

#[cfg(windows)]
#[test]
fn locked_import_registration_retries_without_leaking_environments() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let (base, store) = fixture()?;
    if store.detected("node").is_err() {
        return Ok(());
    }
    let archive = node_archive(&base)?;
    let (pending, _) = store.import_checked(
        Path::new(string(&archive["path"])?),
        &[],
        string(&archive["sha256"])?,
    )?;
    let lock = File::options()
        .read(true)
        .share_mode(3)
        .open(store.packages.join(pending.id()).join("pending.json"))?;
    let generation = || -> Result<PathBuf> {
        let record = state::read(&pending.slot.join("runtime.json"))?;
        Ok(pending.slot.join(string(&record["generation"])?))
    };
    assert!(store.prepare_import(&pending).is_err());
    let first = generation()?;
    assert!(first.is_dir());
    assert!(store.prepare_import(&pending).is_err());
    let second = generation()?;
    assert!(!first.exists() && second.is_dir());
    drop(lock);
    let reopened = Store::new(store.anchor())?;
    reopened.prepare_import(&pending)?;
    assert!(!second.exists() && generation()?.is_dir());
    assert_eq!(
        fs::read_dir(&pending.slot)?
            .flatten()
            .filter(|e| e.path().is_dir())
            .count(),
        2
    );
    assert_eq!(reopened.preview_package_cleanup()?["count"], 0);
    Ok(())
}

#[test]
fn imported_files_survive_cancel_restart_and_migration_without_the_zip() -> Result<()> {
    let (dir, store) = fixture()?;
    let archive = node_archive(&dir)?;
    let folder = dir.0.join("private-downloads");
    fs::create_dir(&folder)?;
    let path = folder.join("private-archive.zip");
    fs::rename(string(&archive["path"])?, &path)?;
    let zip = path.as_path();
    let digest = string(&archive["sha256"])?;
    assert!(store.import_checked(zip, &[], "changed").is_err());
    assert!(
        store
            .import_checked(zip, &["unknown".into()], digest)
            .is_err()
    );
    assert!(store.imported_packages()?.is_empty());
    let (imported, validated) = store.import_checked(zip, &[], digest)?;
    let pending = state::read(&store.packages.join(imported.id()).join("pending.json"))?;
    assert_eq!(pending["sha256"], digest);
    assert!(pending.get("source").is_none());
    for record in [
        &pending,
        &state::read(&imported.slot.join("integrity.json"))?,
    ] {
        let contents = record.to_string();
        assert!(!contents.contains("private-downloads"));
        assert!(!contents.contains("private-archive.zip"));
    }
    assert!(store.install(zip).is_err());
    fs::remove_file(zip)?;
    assert!(imported.root().join("index.mjs").is_file());
    let details = store.import_details(&imported)?;
    assert_eq!(details.manifest, validated.manifest);
    assert_eq!(details.root, validated.root);
    assert_eq!(details.manifest["apps"]["run"]["name"], "Run");
    assert_eq!(details.root, imported.root());
    assert!(store.current_lease(&details).is_err());
    assert!(!imported.slot.join("runtime.json").exists());
    assert!(store.get(imported.id()).is_err());
    assert_eq!(store.preview_package_cleanup()?["count"], 0);
    store.set_preference("nodePath", json!(dir.0.join("missing-node")))?;
    let failure = store
        .prepare_import(&imported)
        .err()
        .context("Expected preparation to fail without Node")?;
    assert!(
        format!("{failure:#}").contains("Configured node executable is missing"),
        "{failure:#}"
    );
    assert!(!imported.slot.join("runtime.json").exists());
    store.set_preference("nodePath", Value::Null)?;
    let task = crate::Preparation::default();
    task.cancel();
    assert!(
        store
            .clone()
            .with_preparation(task)
            .prepare_import(&imported)
            .is_err()
    );
    let reopened = Store::new(store.anchor())?;
    assert!(reopened.library_packages()?.0.is_empty());
    assert_eq!(
        reopened.imported_packages()?,
        std::slice::from_ref(&imported)
    );
    let entry = imported.root().join("index.mjs");
    let original = fs::read(&entry)?;
    fs::write(&entry, "changed")?;
    let error = reopened
        .prepare_import(&imported)
        .err()
        .context("Accepted modified import")?;
    assert!(format!("{error:#}").contains("index.mjs"));
    assert!(reopened.list()?.is_empty());
    fs::write(&entry, original)?;
    let next = reopened.migrate(&json!({"root":dir.0.join("new")}), &AtomicBool::new(false))?;
    let moved = next.imported_packages()?.pop().context("Missing import")?;
    assert!(moved.dates().added.is_some());
    assert_eq!(moved.dates(), imported.dates());
    assert_ne!(moved.root(), imported.root());
    assert!(next.discard_import(&imported).is_err());
    assert!(next.list()?.is_empty());
    if next.detected("node").is_ok() {
        let package = next.prepare_import(&moved)?;
        assert_eq!(next.package_dates(&package)?, moved.dates());
        let current = state::read(&next.packages.join(package.id()).join("current.json"))?;
        assert_eq!(current, pending);
        assert_eq!(package.root, moved.root());
        assert_eq!(next.library_packages()?.0.len(), 1);
        assert!(next.imported_packages()?.is_empty());
        assert_eq!(next.verify_package(&package)?["valid"], true);
        assert!(next.discard_import(&moved).is_err());
        assert!(next.prepare_import(&moved).is_err());
    }
    Ok(())
}

#[test]
fn discard_import_removes_only_the_selected_copy() -> Result<()> {
    let (dir, store) = fixture()?;
    let archive = node_archive(&dir)?;
    let zip = Path::new(string(&archive["path"])?);
    let digest = string(&archive["sha256"])?;
    let (first, _) = store.import_checked(zip, &[], digest)?;
    store.discard_import(&first)?;
    assert!(!first.root().exists() && zip.is_file());
    let (second, _) = store.import_checked(zip, &[], digest)?;
    assert!(store.discard_import(&first).is_err());
    assert!(second.root().exists());
    store.discard_import(&second)?;
    assert!(store.imported_packages()?.is_empty());
    Ok(())
}

#[test]
fn migration_requires_an_intact_package_and_preserves_the_original_inventory() -> Result<()> {
    let (dir, store) = fixture()?;
    let Some(pkg) = install(&dir, &store)? else {
        return Ok(());
    };
    let expected = store.verify_package(&pkg)?;
    let source = pkg.root.join("index.mjs");
    let content = fs::read(&source)?;
    fs::write(&source, "changed")?;
    let cancel = AtomicBool::new(false);
    let target = json!({"root":dir.0.join("next")});
    let error = store
        .migrate(&target, &cancel)
        .err()
        .context("Accepted changed code")?;
    assert!(format!("{error:#}").contains("index.mjs"), "{error:#}");
    assert_eq!(store.get(pkg.id())?.root, pkg.root);
    fs::write(&source, content)?;
    let next = store.migrate(&target, &cancel)?;
    assert_eq!(next.verify_installed(pkg.id())?, expected);
    assert!(next.verify_package(&pkg).is_err());
    Ok(())
}

#[test]
fn only_verified_migration_copies_can_be_removed() -> Result<()> {
    let (dir, store) = fixture()?;
    let Some(pkg) = install(&dir, &store)? else {
        return Ok(());
    };
    store.set_preference("locale", json!("en"))?;
    let model = store.task_data(pkg.id())?.join("model");
    fs::write(&model, b"weights")?;
    let unknown = store.data.join("org.example.personal");
    fs::create_dir(&unknown)?;
    fs::write(unknown.join("user"), b"keep")?;
    let next = store.migrate(&json!({"root":dir.0.join("new")}), &AtomicBool::new(false))?;
    let active = Store::new(&store.root)?;
    assert_eq!(next.root, active.root);
    let copies = active.migration_copies()?;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["interrupted"], false);
    let id = string(&copies[0]["id"])?;
    let plan = active.migration_cleanup_plan(id)?;
    assert_eq!(plan["available"], true, "{plan}");
    let lease = active.storage_lock(false)?;
    assert!(active.clean_migration(&plan).is_err());
    drop(lease);
    let lease = store.lease(pkg.id(), false)?;
    assert!(active.migration_cleanup_plan(id).is_err());
    assert!(active.clean_migration(&plan).is_err());
    drop(lease);
    let mut invalid = plan.clone();
    invalid["id"] = json!("../outside");
    assert!(active.clean_migration(&invalid).is_err());
    assert!(pkg.root.is_dir());
    assert!(model.exists());
    active.clean_migration(&plan)?;
    assert!(active.migration_copies()?.is_empty());
    assert!(!pkg.root.exists());
    assert!(!model.exists());
    assert!(!store.root.join("preferences.json").exists());
    assert_eq!(fs::read(unknown.join("user"))?, b"keep");
    assert!(active.get(pkg.id())?.root.is_dir());
    assert_eq!(
        fs::read(active.data.join(pkg.id()).join("model"))?,
        b"weights"
    );
    assert_eq!(active.preferences()?["locale"], "en");
    assert!(dir.0.join("source/index.mjs").is_file());
    assert!(active.clean_migration(&plan).is_err());
    Ok(())
}

#[test]
fn migrating_preserves_edited_data_and_blocks_stale_cleanup_after_switch() -> Result<()> {
    let (dir, store) = fixture()?;
    let data = store.task_data("org.example.data")?;
    fs::write(data.join("original"), b"unchanged")?;
    let active = store.migrate(&json!({"data":dir.0.join("data")}), &AtomicBool::new(false))?;
    let copies = active.migration_copies()?;
    let id = string(&copies[0]["id"])?;
    let plan = active.migration_cleanup_plan(id)?;
    fs::write(data.join("later"), b"mine")?;
    assert!(active.clean_migration(&plan).is_err());
    assert_eq!(fs::read(data.join("later"))?, b"mine");
    let original = active.switch(&json!({"data":null}))?;
    assert!(original.migration_copies()?.is_empty());
    assert!(original.clean_migration(&plan).is_err());
    assert!(data.join("original").is_file());
    Ok(())
}

#[test]
fn interrupted_migration_offers_only_its_partial_copies_and_allows_retry() -> Result<()> {
    let (dir, store) = fixture()?;
    let id = "org.example.migration";
    let data = store.task_data(id)?;
    fs::write(data.join("bytes"), b"keep this model")?;
    let changes = json!({"data":dir.0.join("transfer")});
    let target = store.candidate(&changes)?;
    let cancel = AtomicBool::new(false);
    target.check_writable()?;
    let inventory = migration::Inventory::read(&store, &target, &cancel)?;
    let journal = inventory.restore(&store, &target, &cancel)?;
    // Simulate termination before publishing the locator. No destructors run.
    std::mem::forget(journal);
    fs::write(target.data.join(id).join("bytes"), b"keep")?;
    fs::write(target.data.join(id).join(purge::MARKER), b"Mocubie")?;
    let restarted = Store::new(store.anchor())?;
    assert_eq!(restarted.data, store.data);
    let copies = restarted.migration_copies()?;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["interrupted"], true);
    let plan = restarted.migration_cleanup_plan(string(&copies[0]["id"])?)?;
    assert_eq!(plan["available"], true, "{plan}");
    let extra = target.data.join(id).join("personal");
    fs::write(&extra, b"mine")?;
    assert!(restarted.clean_migration(&plan).is_err());
    assert_eq!(fs::read(&extra)?, b"mine");
    fs::remove_file(&extra)?;
    let next = restarted.migration_cleanup_plan(string(&copies[0]["id"])?)?;
    restarted.clean_migration(&next)?;
    assert_eq!(fs::read_dir(&target.data)?.count(), 0);
    assert!(restarted.migration_copies()?.is_empty());
    assert_eq!(fs::read(data.join("bytes"))?, b"keep this model");
    let finished = restarted.migrate(&changes, &cancel)?;
    assert_eq!(
        fs::read(finished.data.join(id).join("bytes"))?,
        b"keep this model"
    );
    Ok(())
}

#[test]
fn cleanup_blocks_another_anchor_using_the_old_location_even_for_data_only_moves() -> Result<()> {
    let (dir, anchor) = fixture()?;
    let first = anchor.switch(&json!({"root":dir.0.join("first")}))?;
    let old = first.task_data("org.example.one")?.join("model");
    fs::write(&old, b"keep")?;
    let active = first.migrate(
        &json!({"data":dir.0.join("other")}),
        &AtomicBool::new(false),
    )?;
    let peer = Store::new(&first.root)?;
    let id = string(&active.locator["revision"])?;
    let hold = peer.storage_lock(false)?;
    assert!(active.migration_cleanup_plan(id).is_err());
    drop(hold);
    let preview = active.migration_cleanup_plan(id)?;
    assert_eq!(preview["available"], true);
    let hold = peer.lease("org.example.one", false)?;
    assert!(active.migration_cleanup_plan(id).is_err());
    assert!(active.clean_migration(&preview).is_err());
    assert_eq!(fs::read(&old)?, b"keep");
    drop(hold);
    active.clean_migration(&preview)?;
    assert!(!old.exists());
    Ok(())
}

#[test]
fn cleanup_never_claims_outputs_or_unmarked_data() -> Result<()> {
    let (dir, store) = fixture()?;
    let key = "org.example.unmarked";
    let personal = store.data.join(key);
    fs::create_dir_all(&personal)?;
    fs::create_dir_all(store.packages.join(key))?;
    fs::write(personal.join("personal"), b"keep")?;
    assert!(store.task_data(key).is_err());
    assert!(!personal.join(purge::MARKER).exists());
    let output = store.task_data("org.example.data")?.join("report.txt");
    fs::write(&output, b"keep")?;
    state::write(&store.history_path(), &json!([{"artifacts":[output]}]))?;
    let moved = store.migrate(&json!({"root":dir.0.join("new")}), &AtomicBool::new(false))?;
    let copies = moved.migration_copies()?;
    let id = string(&copies[0]["id"])?;
    assert!(moved.migration_cleanup_plan(id).is_err());
    assert_eq!(fs::read(&output)?, b"keep");
    assert!(!moved.data.join(key).exists());
    assert_eq!(fs::read(personal.join("personal"))?, b"keep");
    Ok(())
}

#[test]
fn migration_refuses_to_recreate_a_missing_ownership_marker() -> Result<()> {
    let (dir, store) = fixture()?;
    let data = store.task_data("org.example.data")?;
    fs::write(data.join("model"), b"preserve")?;
    let target = store.candidate(&json!({"data":dir.0.join("transfer")}))?;
    target.check_writable()?;
    let cancel = AtomicBool::new(false);
    let inventory = migration::Inventory::read(&store, &target, &cancel)?;
    fs::remove_file(data.join(purge::MARKER))?;
    assert!(inventory.restore(&store, &target, &cancel).is_err());
    assert_eq!(fs::read_dir(&target.data)?.count(), 0);
    assert!(!data.join(purge::MARKER).exists());
    assert_eq!(fs::read(data.join("model"))?, b"preserve");
    Ok(())
}

#[test]
fn migration_keeps_original_folders_still_referenced_by_settings() -> Result<()> {
    let (dir, store) = fixture()?;
    let model = store.task_data("org.example.ocr")?.join("models");
    fs::create_dir(&model)?;
    fs::write(model.join("weights"), b"keep")?;
    let state = store.data.join(".mocubie/org.example.ocr/state.json");
    state::write(&state, &json!({"settings":{"modelDir":model}}))?;
    let moved = store.migrate(
        &json!({"data":dir.0.join("target")}),
        &AtomicBool::new(false),
    )?;
    let id = string(&moved.locator["revision"])?;
    assert!(moved.migration_cleanup_plan(id).is_err());
    assert_eq!(fs::read(model.join("weights"))?, b"keep");
    Ok(())
}

#[test]
fn interrupted_transfer_keeps_edited_environments_and_their_receipt() -> Result<()> {
    let (dir, store) = fixture()?;
    let Some(pkg) = install(&dir, &store)? else {
        return Ok(());
    };
    store.set_preference("locale", json!("en"))?;
    let target = store.candidate(&json!({"root":dir.0.join("new")}))?;
    target.check_writable()?;
    let cancel = AtomicBool::new(false);
    let inventory = migration::Inventory::read(&store, &target, &cancel)?;
    std::mem::forget(inventory.restore(&store, &target, &cancel)?);
    let copied = target.get_registered(pkg.id())?;
    let binding = target.binding(&copied)?;
    let generation = copied
        .root
        .parent()
        .unwrap()
        .join(string(&binding["generation"])?);
    let note = generation.join(".venv/notes.txt");
    fs::create_dir(note.parent().unwrap())?;
    fs::write(&note, b"keep")?;
    let restarted = Store::new(&store.root)?;
    let id = string(&target.locator["revision"])?;
    let plan = restarted.migration_cleanup_plan(id)?;
    assert_eq!(plan["skipped"], 1, "{plan}");
    restarted.clean_migration(&plan)?;
    assert!(!target.root.join("preferences.json").exists());
    assert_eq!(fs::read(note)?, b"keep");
    assert_eq!(restarted.migration_copies()?.len(), 1);
    Ok(())
}

#[test]
fn published_locator_wins_if_receipt_rename_was_interrupted() -> Result<()> {
    let (dir, store) = fixture()?;
    store.set_preference("locale", json!("en"))?;
    let moved = store.migrate(&json!({"root":dir.0.join("new")}), &AtomicBool::new(false))?;
    let id = string(&moved.locator["revision"])?;
    let done = store
        .anchor()
        .join(".migrations")
        .join(format!("{id}.done"));
    fs::rename(&done, done.with_extension("pending"))?;
    let restarted = Store::new(&store.root)?;
    let copies = restarted.migration_copies()?;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["interrupted"], false);
    let plan = restarted.migration_cleanup_plan(id)?;
    restarted.clean_migration(&plan)?;
    assert_eq!(restarted.preferences()?["locale"], "en");
    assert!(restarted.migration_copies()?.is_empty());
    Ok(())
}

#[test]
fn independent_switch_roundtrip_and_advanced_override_reset() -> Result<()> {
    let (base, store) = fixture()?;
    store.set_preference("locale", json!("en"))?;
    let shared = base.0.join("shared");
    let override_only = store.switch(&json!({"uvCache":shared}))?;
    let other = base.0.join("other");
    let plan = override_only.storage_plan(&json!({"root":other}))?;
    assert_eq!(plan["overrides"], json!(["uvCache"]));
    assert_eq!(plan["config"]["uvCache"], json!(shared));
    assert!(!other.exists());
    let second = override_only.switch(&json!({"root":other}))?;
    assert!(second.preferences()?["locale"].is_null());
    assert_eq!(Store::new(&store.root)?.root, other);
    assert!(store.set_preference("locale", json!("de")).is_err());
    assert_eq!(second.uv_cache, shared);
    let previous = second.switch(&json!({"root":null,"uvCache":null}))?;
    assert_eq!(previous.root, store.root);
    assert_eq!(previous.uv_cache, store.root.join("cache/uv"));
    assert_eq!(previous.preferences()?["locale"], "en");
    Ok(())
}

#[test]
fn overlap_occupied_destination_and_cancellation_leave_source_active() -> Result<()> {
    let (base, store) = fixture()?;
    let dest = base.0.join("existing");
    fs::create_dir(&dest)?;
    fs::write(dest.join("unrelated"), b"mine")?;
    assert!(
        store
            .migrate(&json!({"data":dest}), &AtomicBool::new(false))
            .is_err()
    );
    assert_eq!(fs::read(dest.join("unrelated"))?, b"mine");
    assert!(
        store
            .switch(&json!({"data":store.packages.join("inside")}))
            .is_err()
    );
    assert!(store.switch(&json!({"root":"relative"})).is_err());
    assert!(
        store
            .migrate(
                &json!({"root":base.0.join("unused")}),
                &AtomicBool::new(true)
            )
            .is_err()
    );
    assert!(!base.0.join("unused").exists());
    let peer = Store::new(&store.root)?;
    let active = store.storage_lock(false)?;
    assert!(peer.switch(&json!({"root":dest})).is_err());
    assert!(
        peer.migrate(&json!({"root":dest}), &AtomicBool::new(false))
            .is_err()
    );
    drop(active);
    assert_eq!(Store::new(&store.root)?.root, store.root);
    Ok(())
}

#[test]
fn marked_data_survives_repeated_moves_without_an_installed_package() -> Result<()> {
    let (base, store) = fixture()?;
    let dev = Package::development_key("org.example.dev", &base.0.join("source"));
    let keys = ["org.example.uninstalled", dev.as_str()];
    for key in keys {
        fs::write(store.task_data(key)?.join("model"), b"retained")?;
    }
    let cancel = AtomicBool::new(false);
    let first = store.migrate(&json!({"root":base.0.join("first")}), &cancel)?;
    let second = first.migrate(&json!({"root":base.0.join("second")}), &cancel)?;
    for key in keys {
        assert!(purge::marked(&store.data.join(key), key)?);
        assert!(purge::marked(&first.data.join(key), key)?);
        assert_eq!(fs::read(second.task_data(key)?.join("model"))?, b"retained");
    }
    Ok(())
}

#[test]
fn data_only_and_full_relocation_preserve_records_but_recreate_environments() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let old = store.binding(&pkg)?;
    let data = store.task_data(pkg.id())?;
    fs::write(data.join("weights"), b"test")?;
    fs::write(store.data.join("unrelated"), b"mine")?;
    fs::create_dir(store.data.join("org.unrelated.photos"))?;
    store.save_preset(&pkg, "run", "initial", &json!({"label":"yes"}))?;
    store.set_preference("locale", json!("en"))?;
    let changes = json!({"data":base.0.join("large")});
    assert_eq!(store.storage_plan(&changes)?["rebuild"], json!([]));
    let next = store.migrate(&changes, &AtomicBool::new(false))?;
    assert_eq!(next.binding(&pkg)?, old);
    assert!(data.join("weights").is_file());
    assert!(!next.data.join("unrelated").exists());
    assert!(!next.data.join("org.unrelated.photos").exists());
    assert_eq!(fs::read(next.data.join(pkg.id()).join("weights"))?, b"test");
    let root = base.0.join("new");
    let plan = next.storage_plan(&json!({"root":root}))?;
    assert_eq!(plan["rebuild"], json!([pkg.id()]));
    assert!(plan["copyBytes"].as_u64().unwrap() > 0);
    let active = next.migrate(&json!({"root":root}), &AtomicBool::new(false))?;
    assert_eq!(active.data, next.data);
    let current = active.get(pkg.id())?;
    assert_ne!(old["generation"], active.binding(&current)?["generation"]);
    assert_eq!(
        active.preset(&current, "run", Some("initial"))?["label"],
        "yes"
    );
    assert_eq!(active.preferences()?["locale"], "en");
    assert!(pkg.root.is_dir());
    let result = active.run(
        &current,
        "run",
        &json!({}),
        None,
        false,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert_eq!(result["outputs"]["result"], 42, "{result}");
    Ok(())
}

#[test]
fn failed_dependency_restoration_rolls_back_new_files() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let root = base.0.join("destination");
    let data = store.task_data(pkg.id())?;
    fs::write(data.join("original"), b"keep")?;
    store.set_preference("nodePath", json!(base.0.join("missing-node")))?;
    let mut binding = store.binding(&pkg)?;
    binding["interpreter"] = json!(base.0.join("missing-node"));
    state::write(&pkg.root.parent().unwrap().join("runtime.json"), &binding)?;
    assert!(
        store
            .migrate(&json!({"root":root}), &AtomicBool::new(false))
            .is_err()
    );
    assert_eq!(store.get(pkg.id())?.root, pkg.root);
    assert_eq!(fs::read(data.join("original"))?, b"keep");
    assert!(!root.join("preferences.json").exists());
    assert_eq!(fs::read_dir(root.join("packages"))?.count(), 0);
    assert_eq!(fs::read_dir(root.join("data"))?.count(), 0);
    Ok(())
}

#[test]
fn custom_directory_named_like_a_package_is_not_claimed_or_purged() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let data = base.0.join("shared");
    let collision = data.join(pkg.id());
    fs::create_dir_all(&collision)?;
    fs::write(collision.join("original"), b"personal")?;
    let active = store.switch(&json!({"data":data}))?;
    active.save_preset(&pkg, "run", "mine", &json!({"label":"saved"}))?;
    assert!(active.task_data(pkg.id()).is_err());
    assert!(!collision.join(purge::MARKER).exists());
    let reason = active.purge(pkg.id()).unwrap_err().to_string();
    assert!(reason.contains("normal uninstall"), "{reason}");
    assert_eq!(active.get(pkg.id())?.root, pkg.root);
    let migrated = active.migrate(
        &json!({"data":base.0.join("new-data")}),
        &AtomicBool::new(false),
    )?;
    assert!(!migrated.data.join(pkg.id()).exists());
    assert_eq!(
        migrated.preset(&pkg, "run", Some("mine"))?["label"],
        "saved"
    );
    migrated.task_data(pkg.id())?;
    migrated.purge(pkg.id())?;
    assert_eq!(fs::read(collision.join("original"))?, b"personal");
    Ok(())
}

#[test]
fn purge_refuses_a_redirected_child_in_owned_data() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let outside = base.0.join("personal");
    fs::create_dir(&outside)?;
    fs::write(outside.join("file"), b"personal")?;
    let redirect = store.task_data(pkg.id())?.join("redirect");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &redirect)?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A junction works without Developer Mode or elevated privileges.
        let status = std::process::Command::new("powershell.exe")
            .creation_flags(0x08000000)
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "New-Item -ItemType Junction -Path $env:LINK -Target $env:DEST -ErrorAction Stop | Out-Null"])
            .env("LINK", &redirect)
            .env("DEST", &outside)
            .status()?;
        assert!(status.success());
    }
    assert!(store.purge(pkg.id()).is_err());
    assert_eq!(store.get(pkg.id())?.root, pkg.root);
    assert_eq!(fs::read(outside.join("file"))?, b"personal");
    Ok(())
}

#[test]
fn unavailable_removal_checks_the_lease_registration_and_inventory() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let data = store.task_data(pkg.id())?.join("keep");
    fs::write(&data, b"mine")?;
    fs::remove_file(pkg.root.join("manifest.yaml"))?;
    let (_, broken) = store.library_packages()?;
    let target = &broken[0];
    assert!(target.can_uninstall());
    let lease = store.lease(pkg.id(), false)?;
    assert!(store.uninstall_unavailable(target).is_err());
    assert!(store.purge_unavailable(target).is_err());
    drop(lease);

    let current = store.packages.join(pkg.id()).join("current.json");
    let registration = fs::read(&current)?;
    fs::write(&current, br#"{"slot":"../other"}"#)?;
    let (_, invalid) = store.library_packages()?;
    assert!(!invalid[0].can_uninstall());
    assert!(store.uninstall_unavailable(target).is_err());
    assert!(store.purge_unavailable(target).is_err());
    fs::write(&current, registration)?;
    assert!(store.uninstall_unavailable(&invalid[0]).is_err());

    fs::write(
        pkg.root.parent().unwrap().join(crate::integrity::NAME),
        b"{}",
    )?;
    assert!(store.purge_unavailable(target).is_err());
    assert!(current.is_file() && pkg.root.is_dir());
    store.uninstall_unavailable(target)?;
    assert_eq!(fs::read(data)?, b"mine");
    Ok(())
}

#[test]
fn explicit_purge_keeps_development_artifacts_and_other_packages() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(pkg) = install(&base, &store)? else {
        return Ok(());
    };
    let dev = store.dev(&base.0.join("source"))?;
    for p in [&pkg, &dev] {
        store.save_preset(p, "run", "value", &json!({"label":"yes"}))?;
        let result = store.run(
            p,
            "run",
            &json!({}),
            None,
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(result["status"], "success");
    }
    let outside = base.0.join("artifact");
    fs::write(&outside, b"keep")?;
    fs::create_dir_all(store.data.join("org.example.other"))?;
    store.set_preference(
        "pins",
        json!(["org.example.test/run", "org.example.other/run"]),
    )?;
    store.purge(pkg.id())?;
    assert!(store.list()?.is_empty());
    assert_eq!(store.history()?.len(), 1);
    assert_eq!(store.history()?[0]["development"], true);
    assert_eq!(
        store.preferences()?["pins"],
        json!(["org.example.other/run"])
    );
    assert!(!store.data.join(pkg.id()).exists());
    assert!(store.data.join("org.example.other").exists());
    assert!(store.data.join(dev.key()).is_dir());
    assert!(dev.root.is_dir());
    assert_eq!(store.preset(&dev, "run", Some("value"))?["label"], "yes");
    assert_eq!(fs::read(outside)?, b"keep");
    Ok(())
}

#[test]
fn unsupported_platform_is_rejected_before_registration() -> Result<()> {
    let (dir, store) = fixture()?;
    node_archive(&dir)?;
    let source = dir.0.join("source");
    let manifest = source.join("manifest.yaml");
    let other = if cfg!(windows) { "linux" } else { "windows" };
    let contents = fs::read_to_string(&manifest)?;
    fs::write(
        &manifest,
        format!("{contents}\nplatforms: [{{os: {other}}}]\n"),
    )?;
    let pkg = store.open_development(&source)?;
    assert!(store.add_development(&pkg).is_err());
    let archive = pack(&source, &dir.0)?;
    let zip = Path::new(string(&archive["path"])?);
    assert!(store.inspect_checked(zip).is_err());
    assert!(
        store
            .import_checked(zip, &[], string(&archive["sha256"])?)
            .is_err()
    );
    assert!(store.active_development()?.is_empty());
    assert!(store.imported_packages()?.is_empty());
    Ok(())
}

#[test]
fn development_folder_registration_is_independent_of_preparation() -> Result<()> {
    let (dir, store) = fixture()?;
    node_archive(&dir)?;
    let source = dir.0.join("source");
    let pkg = store.open_development(&source)?;
    assert!(!store.add_development(&pkg)?);
    assert!(!store.add_development(&pkg)?);
    assert!(store.binding(&pkg)?["interpreter"].is_null());
    let reopened = Store::new(store.anchor())?;
    let active = reopened.active_development()?;
    assert_eq!(active.len(), 1);
    assert!(!active[0].ready);
    assert_eq!(active[0].restore()?.root, pkg.root);
    reopened.set_preference("nodePath", json!(dir.0.join("missing-node")))?;
    assert!(
        reopened
            .set_development_environment(&pkg, false, None)
            .is_err()
    );
    assert_eq!(reopened.active_development()?, active);
    let task = crate::Preparation::default();
    task.cancel();
    assert!(
        reopened
            .clone()
            .with_preparation(task)
            .set_development_environment(&pkg, false, None)
            .is_err()
    );
    assert_eq!(reopened.active_development()?, active);
    reopened.close_development(&pkg.root, pkg.id())?;
    assert!(reopened.active_development()?.is_empty());
    assert!(source.join("manifest.yaml").exists());
    assert!(!reopened.add_development(&pkg)?);
    reopened.set_preference("nodePath", Value::Null)?;
    if reopened.detected("node").is_ok() {
        reopened.set_development_environment(&pkg, false, None)?;
        reopened.remember_development(&pkg)?;
        assert!(reopened.add_development(&pkg)?);
        assert!(Store::new(store.anchor())?.active_development()?[0].ready);
    }
    Ok(())
}

#[test]
fn development_restore_tracks_the_folder_and_only_reads_manifests() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(installed) = install(&base, &store)? else {
        return Ok(());
    };
    let source = base.0.join("source");
    let dev = store.dev(&source)?;
    let binding = store.binding(&dev)?;
    store.remember_development(&dev)?;
    store.remember_development(&store.dev(&source.join("."))?)?;
    let reopened = Store::new(store.anchor())?;
    assert_eq!(reopened.list()?.len(), 1);
    assert_eq!(reopened.get(dev.id())?.root, installed.root);
    let active = reopened.active_development()?;
    assert_eq!(active.len(), 1);
    let entry = &active[0];
    assert_eq!(entry.path, dev.root);
    let manifest = source.join("manifest.yaml");
    let previous = fs::read_to_string(&manifest)?;
    fs::rename(&manifest, source.join("saved.yaml"))?;
    assert!(entry.restore().is_err());
    assert_eq!(reopened.active_development()?, active);
    fs::write(&manifest, previous.replace(dev.id(), "org.example.renamed"))?;
    assert!(entry.restore().is_err());
    fs::write(
        &manifest,
        previous.replace("version: \"1.0.0\"", "version: \"1.1.0\""),
    )?;
    fs::write(
        source.join("package.json"),
        "never install during restoration",
    )?;
    let restored = entry.restore()?;
    assert_eq!(restored.manifest["version"], "1.1.0");
    assert_eq!(reopened.binding(&restored)?, binding);
    let original = store.root.clone();
    let switched = store.switch(&json!({"root":base.0.join("elsewhere")}))?;
    assert!(switched.active_development()?.is_empty());
    let back = switched.switch(&json!({"root":original}))?;
    assert_eq!(back.active_development()?, active);
    fs::remove_file(&manifest)?;
    back.close_development(&dev.root, dev.id())?;
    assert!(Store::new(back.anchor())?.active_development()?.is_empty());
    assert_eq!(back.closed_development()?, active);
    Ok(())
}

#[test]
fn cleanup_is_explicit_scoped_and_refuses_reopened_or_busy_copies() -> Result<()> {
    let (base, store) = fixture()?;
    let Some(installed) = install(&base, &store)? else {
        return Ok(());
    };
    let source = base.0.join("source");
    let other = base.0.join("other");
    fs::create_dir(&other)?;
    for name in ["manifest.yaml", "index.mjs"] {
        fs::copy(source.join(name), other.join(name))?;
    }
    let first = store.dev(&source)?;
    let second = store.dev(&other)?;
    for pkg in [&first, &second] {
        store.remember_development(pkg)?;
    }
    assert_eq!(store.active_development()?.len(), 2);
    assert!(store.closed_development()?.is_empty());
    for pkg in [&installed, &first, &second] {
        store.save_preset(pkg, "run", "saved", &json!({"label":"keep"}))?;
        fs::write(store.task_data(&pkg.key())?.join("file"), "data")?;
    }
    store.close_development(&first.root, first.id())?;
    let closed = store.closed_development()?.remove(0);
    assert_eq!(store.preset(&first, "run", Some("saved"))?["label"], "keep");
    store.remember_development(&first)?;
    assert!(store.clean_development(&closed).is_err());
    store.close_development(&first.root, first.id())?;
    let lease = store.lease(&first.key(), false)?;
    assert!(store.clean_development(&closed).is_err());
    drop(lease);
    let env = store.packages.join(".dev").join(first.key());
    let stale = env.join("unexpected");
    fs::write(&stale, "private")?;
    assert!(store.clean_development(&closed).is_err());
    assert!(stale.exists());
    fs::remove_file(stale)?;
    let target = store.data.join(first.key());
    let marker = target.join(purge::MARKER);
    fs::remove_file(&marker)?;
    assert!(store.clean_development(&closed).is_err());
    assert!(env.is_dir() && target.join("file").is_file());
    fs::write(&marker, purge::marker_value(&first.key()))?;
    store.clean_development(&closed)?;
    assert!(store.closed_development()?.is_empty());
    assert!(!env.exists() && !target.exists());
    assert!(!store.data.join(".mocubie").join(first.key()).exists());
    assert!(first.root.join("index.mjs").is_file());
    assert_eq!(store.active_development()?[0].restore()?.root, second.root);
    for pkg in [&installed, &second] {
        assert!(store.data.join(pkg.key()).join("file").is_file());
        assert_eq!(store.preset(pkg, "run", Some("saved"))?["label"], "keep");
        assert!(store.binding(pkg)?["generation"].is_string());
    }
    Ok(())
}

#[test]
fn development_cleanup_forgets_hidden_apps_only_for_the_removed_copy() -> Result<()> {
    let (base, store) = fixture()?;
    let id = "org.example.test";
    let path = base.0.join("source");
    let key = Package::development_key(id, &path);
    let other = Package::development_key(id, &base.0.join("other"));
    store.set_preference(
        "developmentFolders",
        json!({(&key): {"path": path, "open": true, "environmentReady": true}}),
    )?;
    let installed_app = format!("{id}/run");
    let other_app = format!("{other}/run");
    let hidden = json!([
        installed_app,
        format!("{key}/run"),
        other_app,
        format!("{key}/edit")
    ]);
    store.set_preference("hidden", hidden.clone())?;
    store.close_development(&path, id)?;
    assert_eq!(store.preferences()?["hidden"], hidden);
    store.clean_development(&store.closed_development()?[0])?;
    assert_eq!(
        store.preferences()?["hidden"],
        json!([installed_app, other_app])
    );
    Ok(())
}

#[test]
fn development_cleanup_requires_an_explicit_closed_registration() -> Result<()> {
    let (base, store) = fixture()?;
    let id = "org.example.test";
    let path = base.0.join("source");
    let key = Package::development_key(id, &path);
    let env = store.packages.join(".dev").join(&key);
    fs::create_dir_all(&env)?;
    let runtime = env.join("runtime.json");
    state::write(&runtime, &json!({"generation":uid()}))?;
    assert!(store.closed_development()?.is_empty());
    let folder = DevelopmentFolder {
        key: key.clone(),
        id: id.into(),
        path,
        ready: false,
    };
    assert!(store.clean_development(&folder).is_err());
    let prefs = store.root.join("preferences.json");
    for entry in [
        json!({"open":false}),
        json!({"open":false,"path":base.0.join("other")}),
    ] {
        state::write(&prefs, &json!({"developmentFolders":{(&key):entry}}))?;
        assert!(store.closed_development().is_err());
        assert!(store.clean_development(&folder).is_err());
    }
    assert!(runtime.is_file());
    Ok(())
}

#[test]
#[ignore = "Requires Node.js and npm"]
fn development_node_copies_share_an_interpreter_but_not_installed_modules() -> Result<()> {
    let (base, store) = fixture()?;
    let installed = install(&base, &store)?.context("Missing Node.js")?;
    let mut copies = Vec::new();
    for (name, value) in [("first", 10), ("second", 20)] {
        let root = base.0.join(name);
        fs::create_dir(&root)?;
        fs::copy(
            installed.root.join("manifest.yaml"),
            root.join("manifest.yaml"),
        )?;
        fs::write(
            root.join("package.json"),
            r#"{"name":"fixture","version":"1.0.0"}"#,
        )?;
        fs::write(
            root.join("index.mjs"),
            "import value from 'sample'; export function main() {return {result:value}}",
        )?;
        let dev = store.dev(&root)?;
        let runtime = store.binding(&dev)?;
        assert_eq!(
            runtime["interpreter"],
            store.binding(&installed)?["interpreter"]
        );
        let modules = PathBuf::from(string(&runtime["nodeModules"])?);
        assert!(modules.starts_with(store.packages.join(".dev").join(dev.key())));
        assert!(!root.join("node_modules").exists());
        assert!(!root.join("package-lock.json").exists());
        fs::create_dir_all(root.join("node_modules/sample"))?;
        fs::write(
            root.join("node_modules/sample/index.js"),
            "module.exports = -1",
        )?;
        fs::create_dir(modules.join("sample"))?;
        fs::write(
            modules.join("sample/index.js"),
            format!("module.exports = {value}"),
        )?;
        copies.push((dev, value));
    }
    for (pkg, value) in copies {
        let result = store.run(
            &pkg,
            "run",
            &json!({}),
            None,
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(result["outputs"]["result"], value, "{result}");
    }
    Ok(())
}
