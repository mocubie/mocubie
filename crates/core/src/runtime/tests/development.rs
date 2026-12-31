use super::*;

#[cfg(windows)]
#[test]
fn cleanup_waits_for_transient_windows_file_handles() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let (base, _, _) = fixture()?;
    let path = base.0.join("retired");
    fs::create_dir(&path)?;
    let locked = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path.join("python.exe"))?;
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(40));
        drop(locked);
    });
    retire_generation(&path);
    release.join().unwrap();
    assert!(!path.exists());
    Ok(())
}

#[test]
fn recursive_dependencies_are_part_of_group_tokens_and_runtime_plans() -> Result<()> {
    let (base, store, pkg) = fixture()?;
    let rules = pkg.root.join("rules");
    fs::create_dir_all(&rules)?;
    fs::write(pkg.root.join("base.txt"), "-r rules/main.txt\n")?;
    fs::write(rules.join("main.txt"), "--constraint=limits.txt\n")?;
    fs::write(rules.join("limits.txt"), "test-package==1\n")?;
    let initial = Plan::new(&pkg, &[], &Value::Null)?;
    assert_eq!(initial.files, [pkg.root.join("base.txt")]);
    let preview = store.group_plan(&pkg, "cpu", true)?;
    let files = requirements_files(&pkg.root, &pkg.manifest)?;
    assert!(files.contains(Path::new("rules/main.txt")));
    assert!(files.contains(Path::new("rules/limits.txt")));
    assert!(files.contains(Path::new("cuda.txt")));
    fs::write(rules.join("limits.txt"), "test-package==2\n")?;
    assert_ne!(initial.hash, Plan::new(&pkg, &[], &Value::Null)?.hash);
    assert_ne!(
        preview["token"],
        store.group_plan(&pkg, "cpu", true)?["token"]
    );
    fs::write(rules.join("limits.txt"), "-r ../base.txt\n")?;
    assert_eq!(requirements_files(&pkg.root, &pkg.manifest)?.len(), 6);
    fs::write(base.0.join("outside.txt"), "external")?;
    fs::write(rules.join("limits.txt"), "-r ../../outside.txt\n")?;
    assert!(
        requirements_files(&pkg.root, &pkg.manifest)
            .unwrap_err()
            .to_string()
            .contains("outside the package")
    );
    Ok(())
}

#[test]
fn static_development_checks_never_launch_a_runtime() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    let pkg = store.open_development(&pkg.root)?;
    assert_eq!(store.development_environment(&pkg)?["status"], "missing");
    let plan = Plan::new(&pkg, &[], &Value::Null)?;
    let record =
        json!({"hash":plan.hash,"interpreter":pkg.root.join("base.txt"),"groups":plan.groups});
    state::write(&store.environment_base(&pkg).join("runtime.json"), &record)?;
    assert_eq!(store.development_environment(&pkg)?["status"], "ready");
    fs::write(pkg.root.join("main.py"), "new code")?;
    fs::write(pkg.root.join("other.txt"), "not enabled")?;
    assert_eq!(store.development_environment(&pkg)?["status"], "ready");
    fs::write(pkg.root.join("base.txt"), "enabled")?;
    assert_eq!(store.development_environment(&pkg)?["status"], "changed");
    fs::write(
        pkg.root.join("manifest.yaml"),
        MANIFEST.replace("1.0.0", "1.0.1"),
    )?;
    assert_eq!(store.development_environment(&pkg)?["status"], "reload");
    assert!(store.refresh_development(&pkg, false).is_err());
    let mut installed = pkg.clone();
    installed.development = false;
    assert!(store.development_environment(&installed).is_err());
    assert!(store.refresh_development(&installed, true).is_err());
    assert!(
        store
            .set_development_environment(&installed, true, None)
            .is_err()
    );
    assert_eq!(store.binding(&pkg)?, record);
    Ok(())
}

fn node_folder(store: &Store, root: &Path) -> Result<Package> {
    fs::write(
        root.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.node
name: Test
version: "1.0.0"
runtime: { type: nodejs, version: ">=22.15.0" }
apps:
  run:
    name: Run
    entry: main.mjs
    outputs:
      result: { type: string }
"#,
    )?;
    fs::write(
        root.join("main.mjs"),
        "import data from 'example'; export function main() { return {result:data}; }",
    )?;
    store.open_development(root)
}

#[test]
fn managed_cli_updates_are_cleanable_without_auto_opening_the_source() -> Result<()> {
    let (_base, store, pkg) = fixture()?;
    if store.detected("node").is_err() {
        return Ok(());
    }
    let dev = node_folder(&store, &pkg.root)?;
    store.refresh_development(&dev, false)?;
    assert!(store.active_development()?.is_empty());
    let closed = store.closed_development()?;
    assert_eq!(closed.len(), 1);
    store.clean_development(&closed[0])?;
    assert!(!store.environment_base(&dev).exists());
    assert!(dev.root.join("main.mjs").is_file());
    Ok(())
}

#[test]
fn node_local_mode_is_scoped_persistent_and_never_installs_or_cleans_source() -> Result<()> {
    let (base, store, pkg) = fixture()?;
    if store.detected("node").is_err() {
        return Ok(());
    }
    let dev = node_folder(&store, &pkg.root)?;
    assert!(store.set_development_environment(&dev, true, None).is_err());
    let sample = dev.root.join("node_modules/example");
    fs::create_dir_all(&sample)?;
    let entry = sample.join("index.js");
    fs::write(&entry, "module.exports = 'local'")?;
    // An invalid lockfile would fail if this attempted an npm install.
    fs::write(dev.root.join("package.json"), r#"{"name":"offline-test"}"#)?;
    fs::write(dev.root.join("package-lock.json"), "intentionally invalid")?;
    store.set_development_environment(&dev, true, None)?;
    assert!(store.active_development()?.is_empty());
    store.remember_development(&dev)?;
    let other = base.0.join("second");
    fs::create_dir(&other)?;
    let second = node_folder(&store, &other)?;
    assert_eq!(store.development_environment(&second)?["mode"], "managed");
    let reopened = Store::new(store.anchor())?;
    let loaded = reopened.dev(&dev.root)?;
    assert_eq!(reopened.binding(&loaded)?["mode"], "local");
    assert_eq!(
        reopened.development_environment(&loaded)?["status"],
        "ready"
    );
    let run = || {
        reopened.run(
            &dev,
            "run",
            &json!({}),
            None,
            true,
            &AtomicBool::new(false),
            &mut |_| {},
        )
    };
    let result = run();
    assert_eq!(result["outputs"]["result"], "local", "{result}");
    fs::write(&entry, "module.exports = 'edited'")?;
    assert_eq!(run()["outputs"]["result"], "edited");
    let moved = dev.root.join("temporarily-moved");
    fs::rename(dev.root.join("node_modules"), &moved)?;
    assert_eq!(reopened.development_environment(&dev)?["status"], "missing");
    let failure = run();
    assert_eq!(
        failure["error"]["details"]["canPrepare"], false,
        "{failure}"
    );
    assert!(!reopened.environment_base(&dev).exists());
    fs::rename(&moved, dev.root.join("node_modules"))?;
    let migrated = reopened.migrate(
        &json!({"root":base.0.join("another")}),
        &AtomicBool::new(false),
    )?;
    let restored = migrated.active_development()?[0].restore()?;
    assert_eq!(migrated.binding(&restored)?["mode"], "local");
    migrated.close_development(&dev.root, dev.id())?;
    migrated.clean_development(&migrated.closed_development()?[0])?;
    assert_eq!(fs::read_to_string(entry)?, "module.exports = 'edited'");
    assert_eq!(migrated.development_environment(&dev)?["mode"], "managed");
    Ok(())
}

#[test]
#[ignore = "Requires MOCUBIE_TEST_UV with local CPython 3.12 and MOCUBIE_TEST_PYTHON"]
fn python_switch_reuses_groups_checks_includes_and_rebuilds_on_request() -> Result<()> {
    let (_base, store, pkg) = fixture()?;
    let uv = PathBuf::from(env::var_os("MOCUBIE_TEST_UV").context("Missing uv")?);
    let python = PathBuf::from(env::var_os("MOCUBIE_TEST_PYTHON").context("Missing Python")?);
    store.set_preference("uvPath", json!(uv))?;
    fs::write(pkg.root.join("base.txt"), "-r nested.txt\n")?;
    fs::write(pkg.root.join("nested.txt"), "# empty\n")?;
    let pkg = store.dev(&pkg.root)?;
    store.prepare_group(&pkg, "cpu")?;
    let original = store.binding(&pkg)?;
    let managed = Path::new(string(&original["interpreter"])?);
    assert!(
        store
            .set_development_environment(&pkg, true, Some(managed))
            .is_err()
    );
    assert!(store.set_development_environment(&pkg, true, None).is_err());
    assert_eq!(store.binding(&pkg)?, original);
    store.set_development_environment(&pkg, true, Some(&python))?;
    assert!(!store.can_prepare(&pkg));
    assert!(store.prepare_group(&pkg, "cuda").is_err());
    assert!(store.group_plan(&pkg, "other", true).is_err());
    assert!(store.refresh_development(&pkg, true).is_err());
    let pinned = store.environment(&pkg, &["cuda".into()], true)?;
    assert_eq!(pinned.interpreter, python);
    assert!(
        store
            .set_development_environment(&pkg, false, None)
            .is_err()
    );
    drop(pinned);
    fs::write(pkg.root.join("nested.txt"), "-r missing-file.txt\n")?;
    assert!(
        store
            .set_development_environment(&pkg, false, None)
            .is_err()
    );
    assert_eq!(store.binding(&pkg)?["mode"], "local");
    fs::write(pkg.root.join("nested.txt"), "# empty\n")?;
    store.set_development_environment(&pkg, false, None)?;
    assert_eq!(store.binding(&pkg)?, original);
    store.refresh_development(&pkg, false)?;
    assert_eq!(store.binding(&pkg)?, original);
    fs::write(pkg.root.join("nested.txt"), "# updated\n")?;
    assert_eq!(store.development_environment(&pkg)?["status"], "changed");
    store.refresh_development(&pkg, false)?;
    let updated = store.binding(&pkg)?;
    assert_ne!(updated["generation"], original["generation"]);
    assert_eq!(updated["groups"], original["groups"]);
    store.refresh_development(&pkg, true)?;
    assert_ne!(store.binding(&pkg)?["generation"], updated["generation"]);
    invoke(
        command(&python)
            .args(["-I", "-B", "-m", "venv", "--without-pip"])
            .arg(pkg.root.join(".venv")),
    )?;
    store.set_development_environment(&pkg, true, None)?;
    store.remember_development(&pkg)?;
    let local = store.environment(&pkg, &[], false)?;
    assert!(local.interpreter.starts_with(pkg.root.join(".venv")));
    let path = local.interpreter.clone();
    drop(local);
    fs::write(
        pkg.root.join("main.py"),
        "import sys\nfrom pathlib import Path\ndef main(ctx):\n    assert Path(sys.prefix).samefile('.venv')\n    return {}\n",
    )?;
    let outcome = store.run(
        &pkg,
        "transcribe",
        &json!({}),
        None,
        false,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert_eq!(outcome["status"], "success", "{outcome}");
    store.close_development(&pkg.root, pkg.id())?;
    store.clean_development(&store.closed_development()?[0])?;
    assert!(path.exists());
    Ok(())
}
