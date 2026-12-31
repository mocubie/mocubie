use super::*;

fn library() -> Result<(Scratch, Store)> {
    let root = Scratch::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))?;
    let store = Store::new(dunce::canonicalize(&root.0)?)?;
    Ok((root, store))
}

fn interrupted(store: &Store, parent: &Path, kind: &str) -> Result<PathBuf> {
    let work = Work::new(parent, Some((store, kind)))?;
    let target = work.0.clone();
    // Simulate a process exit: retain both work and the pending receipt.
    work.scratch.commit();
    Ok(target)
}

#[test]
fn interruption_before_or_after_unregister_preserves_retry_and_cleanup() -> Result<()> {
    let (_root, store) = library()?;
    let id = "org.example.notes";
    let base = store.packages.join(id);
    for registration in ["current.json", "pending.json"] {
        let slot = interrupted(&store, &base, "retired-package")?;
        let record = base.join(registration);
        state::write(&record, &json!({"slot":slot.file_name().unwrap().to_str()}))?;
        let reopened = Store::new(store.anchor())?;
        assert_eq!(reopened.preview_package_cleanup()?["count"], 0);
        assert!(slot.is_dir());
        fs::remove_file(&record)?;
        let plan = reopened.preview_package_cleanup()?;
        assert_eq!(plan["count"], 1);
        reopened.clean_packages_checked(string(&plan["token"])?)?;
        assert!(!slot.exists());
    }
    Ok(())
}

#[test]
fn previews_and_rechecks_only_non_active_journaled_work() -> Result<()> {
    let (_root, store) = library()?;
    let staging = store.packages.join(".staging");
    let archive = interrupted(&store, &staging, "archive")?;
    fs::write(archive.join("archive.zip"), "zip")?;
    let staged_python = interrupted(&store, &staging, "python-stage")?;
    fs::create_dir(staged_python.join(".venv"))?;
    let base = store.packages.join("org.example.test");
    let slot = interrupted(&store, &base, "install")?;
    let active = interrupted(&store, &base, "install")?;
    let generation = interrupted(&store, &active, "environment")?;
    let old = interrupted(&store, &active, "retired-environment")?;
    fs::create_dir(old.join("node_modules"))?;
    fs::write(old.join("node_modules").join("test.js"), "data")?;
    let retired = interrupted(&store, &base, "retired-package")?;
    let unidentified = staging.join(crate::uid());
    fs::create_dir(&unidentified)?;
    fs::write(unidentified.join("archive.zip"), "unowned")?;
    state::write(
        &base.join("current.json"),
        &json!({"slot":active.file_name().unwrap().to_str()}),
    )?;
    state::write(
        &active.join("runtime.json"),
        &json!({"generation":generation.file_name().unwrap().to_str()}),
    )?;
    let plan = store.preview_package_cleanup()?;
    assert_eq!(plan["count"], 5, "{plan}");
    assert_eq!(plan["skipped"], 2);
    assert_eq!(plan["bytes"], 7);
    let token = string(&plan["token"])?;
    let guard = store.storage_lock(false)?;
    assert!(store.clean_packages_checked(token).is_err());
    drop(guard);
    let guard = store.lease("org.example.test", false)?;
    assert!(store.clean_packages_checked(token).is_err());
    drop(guard);
    fs::write(archive.join("archive.zip"), "different bytes")?;
    assert!(store.clean_packages_checked(token).is_err());
    assert!(slot.is_dir() && archive.is_dir() && retired.is_dir() && old.is_dir());
    let plan = store.preview_package_cleanup()?;
    let report = store.clean_packages_checked(string(&plan["token"])?)?;
    assert_eq!(report["removed"], 5);
    for removed in [&archive, &slot, &retired, &old, &staged_python] {
        assert!(!removed.exists());
    }
    for kept in [&unidentified, &active, &generation] {
        assert!(kept.is_dir());
    }
    assert_eq!(store.preview_package_cleanup()?["count"], 0);
    Ok(())
}

#[test]
fn changed_directory_unknown_contents_and_saved_references_are_protected() -> Result<()> {
    let (_root, store) = library()?;
    let staging = store.packages.join(".staging");
    let replaced = interrupted(&store, &staging, "archive")?;
    fs::rename(&replaced, staging.join("moved"))?;
    fs::create_dir(&replaced)?;
    let unknown = interrupted(&store, &staging, "archive")?;
    fs::write(unknown.join("notes.txt"), "keep")?;
    let protected = interrupted(&store, &staging, "archive")?;
    let output = protected.join("archive.zip");
    fs::write(&output, "keep")?;
    state::write(&store.history_path(), &json!([{"artifacts":[output]}]))?;
    let outside = store.data.join(crate::uid());
    fs::create_dir_all(&outside)?;
    fs::write(outside.join("archive.zip"), "keep")?;
    let item = outside.file_name().unwrap().to_str().unwrap();
    state::write(
        &store.packages.join(JOURNAL).join(format!("{item}.json")),
        &json!({"owner":store.anchor(),"kind":"archive","parts":["../data",item],
            "identity":receipts::identity(&outside)?}),
    )?;
    let plan = store.preview_package_cleanup()?;
    assert_eq!(plan["count"], 0, "{plan}");
    assert_eq!(plan["skipped"], 4);
    store.clean_packages_checked(string(&plan["token"])?)?;
    for keep in [&replaced, &unknown, &protected, &outside] {
        assert!(keep.is_dir());
    }
    Ok(())
}

#[test]
fn claims_are_removed_on_rollback_successful_activation_and_completed_retirement() -> Result<()> {
    let (_root, store) = library()?;
    let parent = store.packages.join("org.example.test");
    drop(Work::new(&parent, Some((&store, "install")))?);
    let active = Work::new(&parent, Some((&store, "install")))?;
    let path = active.0.clone();
    active.commit();
    let failed: Result<()> = replacing(
        &store,
        &path,
        "retired-package",
        || bail!("simulated failed activation"),
        |_| panic!("must not retire"),
    );
    assert!(failed.is_err());
    assert!(path.is_dir());
    let journal = store.packages.join(JOURNAL);
    assert_eq!(fs::read_dir(&journal)?.count(), 0);
    replacing(
        &store,
        &path,
        "retired-package",
        || Ok(()),
        |dir| fs::remove_dir(dir).unwrap(),
    )?;
    assert_eq!(fs::read_dir(journal)?.count(), 0);
    Ok(())
}

#[test]
fn a_repaired_copy_remains_protected_after_an_interrupted_activation() -> Result<()> {
    let (_root, store) = library()?;
    let id = "org.example.test";
    let parent = store.packages.join(id);
    let old = interrupted(&store, &parent, "install")?;
    let old_id = old.file_name().unwrap().to_str().unwrap();
    state::write(&parent.join("current.json"), &json!({"slot":old_id}))?;
    store.retain_repair_copy(id, old_id)?;
    let next = parent.join(crate::uid());
    fs::create_dir(&next)?;
    state::write(
        &parent.join("current.json"),
        &json!({"slot":next.file_name().unwrap().to_str()}),
    )?;
    assert_eq!(store.preview_package_cleanup()?["count"], 0);
    assert!(old.exists());
    Ok(())
}

#[test]
fn a_stale_active_receipt_cannot_block_the_next_replacement() -> Result<()> {
    let (_root, store) = library()?;
    let parent = store.packages.join("org.example.test");
    let active = interrupted(&store, &parent, "install")?;
    state::write(
        &parent.join("current.json"),
        &json!({"slot":active.file_name().unwrap().to_str()}),
    )?;
    assert_eq!(store.preview_package_cleanup()?["count"], 0);
    let next = parent.join(crate::uid());
    fs::create_dir(&next)?;
    replacing(
        &store,
        &active,
        "retired-package",
        || {
            state::write(
                &parent.join("current.json"),
                &json!({"slot":next.file_name().unwrap().to_str()}),
            )
        },
        |_| { /* simulate a failed removal */ },
    )?;
    assert_eq!(store.preview_package_cleanup()?["count"], 1);
    Ok(())
}
