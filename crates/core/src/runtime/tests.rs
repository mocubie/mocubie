use super::*;

mod development;

#[test]
fn interpreter_architecture_is_checked_independently_of_the_version() {
    assert!(check_architecture(env::consts::ARCH).is_ok());
    assert!(check_architecture("unsupported").is_err());
    if cfg!(target_arch = "x86_64") {
        assert!(check_architecture("x64").is_ok());
        assert!(check_architecture("amd64").is_ok());
        assert!(check_architecture("ia32").is_err());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_python_matches_the_running_architecture() -> Result<()> {
    let Some(python) = env::var_os("MOCUBIE_TEST_PYTHON") else {
        return Ok(());
    };
    let runtime = json!({"type":"python","version":">=3.9"});
    version(Path::new(&python), &runtime)?;
    Ok(())
}

#[test]
#[ignore = "Requires local Node.js and npm with offline lifecycle scripts enabled"]
fn cancelling_an_active_npm_script_discards_only_the_candidate() -> Result<()> {
    use std::time::{Duration, Instant};
    let (_scratch, store, pkg) = fixture()?;
    let root = pkg.root;
    fs::write(
        root.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.cancel
name: Test
version: "1.0.0"
runtime: { type: nodejs, version: ">=22.15.0" }
apps:
  run: { name: Run, entry: main.mjs }
"#,
    )?;
    fs::write(root.join("main.mjs"), "export function main() {}")?;
    let pkg = store.dev(&root)?;
    let original = store.binding(&pkg)?;
    let base = store.environment_base(&pkg);
    let candidate = root.join("package.json");
    let script = r#"node -e "require('fs').writeFileSync('waiting','');setInterval(()=>{},1000)""#;
    fs::write(
        &candidate,
        json!({"name":"offline-test","version":"1.0.0","scripts":{"postinstall":script}})
            .to_string(),
    )?;
    let task = Preparation::default();
    let worker = store.clone().with_preparation(task.clone());
    let source = root.clone();
    let thread = std::thread::spawn(move || worker.dev(&source));
    let start = Instant::now();
    let mut ready = false;
    while !thread.is_finished() && start.elapsed() < Duration::from_secs(20) {
        if fs::read_dir(&base)?
            .flatten()
            .any(|entry| entry.path().join("waiting").is_file())
        {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    task.cancel();
    let err = thread.join().unwrap().unwrap_err();
    assert!(ready, "The lifecycle script never started: {err:#}");
    assert!(format!("{err:#}").contains("cancelled"), "{err:#}");
    assert_eq!(store.binding(&pkg)?, original);
    assert_eq!(fs::read_dir(&base)?.count(), 2);
    assert!(!root.join("node_modules").exists());
    fs::remove_file(candidate)?;
    store.environment(&pkg, &[], false)?;
    Ok(())
}

#[test]
fn node_requires_synchronous_module_hooks() {
    for version in [
        "v18.20.8",
        "v22.14.0",
        "v22.15.0-rc.1",
        "v23.4.0",
        "invalid",
    ] {
        assert!(check_node_version(version).is_err(), "{version}");
    }
    for version in ["v22.15.0", "v22.23.2", "v23.5.0", "v24.0.0"] {
        assert!(check_node_version(version).is_ok(), "{version}");
    }
}

const MANIFEST: &str = r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.backends
name: Backends
version: "1.0.0"
runtime: { type: python, version: ">=3.12 <3.13" }
dependencies:
  base: { file: base.txt }
  cpu: { file: cpu.txt, optional: true, exclusive: backend }
  cuda: { file: cuda.txt, optional: true, exclusive: backend, estimatedDownloadBytes: 325000 }
  other: { file: other.txt, optional: true }
apps:
  transcribe:
    name: Transcribe
    entry: main.py
    params:
      backend: { type: string, options: [{id: cpu, value: cpu}, {id: cuda, value: cuda}], default: cpu }
    requires:
      - { group: cpu, when: { field: params.backend, equals: cpu } }
      - { group: cuda, when: { field: params.backend, equals: cuda } }
  inspect: { name: Inspect, entry: main.py, requires: [other] }
settings:
  commands:
    test: { name: Test, entry: main.py, requires: [cpu] }
"#;

fn fixture() -> Result<(Scratch, Store, Package)> {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target");
    let scratch = Scratch::new(&target)?;
    let store = Store::new(scratch.0.join("library"))?;
    let root = scratch.0.join("package");
    fs::create_dir_all(&root)?;
    fs::write(root.join("manifest.yaml"), MANIFEST)?;
    fs::write(root.join("main.py"), "def main(ctx): return {}")?;
    for file in ["base", "cpu", "cuda", "other"] {
        fs::write(root.join(format!("{file}.txt")), "# Empty test group\n")?;
    }
    let root = dunce::canonicalize(root)?;
    let pkg = Package {
        language: Default::default(),
        manifest: manifest::load(&root)?,
        root,
        development: true,
    };
    Ok((scratch, store, pkg))
}

fn mock_binding(store: &Store, pkg: &Package) -> Result<Value> {
    let record =
        json!({"runtime":"python", "groups":["base","cpu","other"], "generation":crate::uid()});
    state::write(&store.environment_base(pkg).join("runtime.json"), &record)?;
    Ok(record)
}

#[test]
fn dependency_preview_tracks_conditions_and_the_active_environment() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    let binding = mock_binding(&store, &pkg)?;
    let app = pkg.entry("transcribe")?;
    let cpu = json!({"params":{"backend":"cpu"}});
    let gpu = json!({"params":{"backend":"cuda"}});
    assert!(crate::missing_groups(app, &cpu, &binding).is_empty());
    assert_eq!(crate::missing_groups(app, &gpu, &binding), ["cuda"]);
    assert!(crate::missing_groups(app, &gpu, &json!({"mode":"local"})).is_empty());
    let command = pkg.entry("command:test")?;
    assert_eq!(crate::missing_groups(command, &cpu, &Value::Null), ["cpu"]);
    assert!(crate::missing_groups(command, &cpu, &binding).is_empty());
    let mixed = json!({"requires":[
        "other", "cpu", "other",
        {"group":"cpu","when":{"field":"params.backend","equals":"cpu"}}
    ]});
    assert_eq!(
        crate::missing_groups(&mixed, &cpu, &Value::Null),
        ["other", "cpu"]
    );
    Ok(())
}

#[test]
fn group_preparation_rejects_cancelled_and_stale_development_requests() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    let old = mock_binding(&store, &pkg)?;
    let groups = ["cpu".to_owned(), "other".to_owned()];
    let task = Preparation::default();
    task.cancel();
    let worker = store.clone().with_preparation(task);
    let err = worker.prepare_groups(&pkg, &groups).unwrap_err();
    assert!(err.to_string().contains("cancelled"));
    fs::write(
        pkg.root.join("manifest.yaml"),
        MANIFEST.replace("name: Backends", "name: Updated"),
    )?;
    let err = store.prepare_groups(&pkg, &groups).unwrap_err();
    assert!(err.to_string().contains("Manifest changed"));
    assert_eq!(store.binding(&pkg)?, old);
    Ok(())
}

#[test]
fn incompatible_bound_node_needs_preparation_and_preserves_the_package_requirement() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    let Ok(node) = store.detected("node") else {
        return Ok(());
    };
    fs::write(
        pkg.root.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.node
name: Test
version: "1.0.0"
runtime: { type: nodejs, version: ">=999" }
apps:
  run: { name: Run, entry: main.mjs }
"#,
    )?;
    fs::write(pkg.root.join("main.mjs"), "export function main() {}")?;
    let pkg = Package::load_development(&pkg.root, "en")?;
    let plan = Plan::new(&pkg, &[], &Value::Null)?;
    let record =
        json!({"interpreter":node,"runtime":"nodejs","version":"999.0.0","hash":plan.hash});
    state::write(&store.environment_base(&pkg).join("runtime.json"), &record)?;
    let error = store
        .environment(&pkg, &[], false)
        .err()
        .context("Accepted an incompatible binding")?;
    assert!(error.is::<PreparationNeeded>());
    assert!(format!("{error:#}").contains("need >=999"));
    assert!(!store.can_prepare(&pkg));
    assert_eq!(store.binding(&pkg)?, record);
    Ok(())
}

#[test]
fn preview_identifies_affected_entries_and_keeps_unrelated_groups() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    let record = mock_binding(&store, &pkg)?;
    let plan = store.group_plan(&pkg, "cuda", true)?;
    assert_eq!(plan["adds"], json!(["cuda"]));
    assert_eq!(plan["estimatedDownloadBytes"], 325000);
    assert_eq!(plan["removes"], json!(["cpu"]));
    assert_eq!(plan["conflicts"], json!(["cpu"]));
    assert_eq!(plan["target"], json!(["base", "cuda", "other"]));
    assert_eq!(plan["affectedApps"], json!(["transcribe"]));
    assert_eq!(plan["affectedCommands"], json!(["test"]));
    let disable = store.group_plan(&pkg, "other", false)?;
    assert!(disable.get("estimatedDownloadBytes").is_none());
    assert_eq!(disable["target"], json!(["base", "cpu"]));
    assert_eq!(disable["conflicts"], json!([]));
    assert_eq!(disable["affectedApps"], json!(["inspect"]));
    assert!(store.group_plan(&pkg, "base", false).is_err());
    assert!(store.group_plan(&pkg, "missing", true).is_err());
    assert_eq!(record, store.binding(&pkg)?);
    Ok(())
}

#[test]
fn no_switch_through_prepare_or_without_confirmation() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    let old = mock_binding(&store, &pkg)?;
    let err = store.prepare_group(&pkg, "cuda").unwrap_err();
    assert!(err.to_string().contains("mutually exclusive"));
    let err = store
        .prepare_groups(&pkg, &["other".into(), "cuda".into()])
        .unwrap_err();
    assert!(err.to_string().contains("mutually exclusive"));
    let plan = store.group_plan(&pkg, "cuda", true)?;
    let token = string(&plan["token"])?;
    let err = store
        .apply_group(&pkg, "cuda", true, token, false)
        .unwrap_err();
    assert!(err.to_string().contains("explicit confirmation"));
    let _active = store.lease(&pkg.key(), false)?;
    let err = store
        .apply_group(&pkg, "cuda", true, token, true)
        .unwrap_err();
    assert!(err.to_string().contains("Package is active"));
    assert_eq!(old, store.binding(&pkg)?);
    Ok(())
}

#[test]
fn confirmation_is_bound_to_action_files_and_generation() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    mock_binding(&store, &pkg)?;
    let plan = store.group_plan(&pkg, "cuda", true)?;
    let token = string(&plan["token"])?;
    let err = store
        .apply_group(&pkg, "cpu", false, token, true)
        .unwrap_err();
    assert!(err.to_string().contains("plan changed"));
    fs::write(pkg.root.join("cuda.txt"), "# New dependency set\n")?;
    let err = store
        .apply_group(&pkg, "cuda", true, token, true)
        .unwrap_err();
    assert!(err.to_string().contains("plan changed"));
    let next = store.group_plan(&pkg, "cuda", true)?;
    let current = mock_binding(&store, &pkg)?;
    let err = store
        .apply_group(&pkg, "cuda", true, string(&next["token"])?, true)
        .unwrap_err();
    assert!(err.to_string().contains("plan changed"));
    assert_eq!(current, store.binding(&pkg)?);
    Ok(())
}

#[test]
fn preparation_failure_keeps_the_previous_binding_and_discards_staging() -> Result<()> {
    let (scratch, store, pkg) = fixture()?;
    let old = mock_binding(&store, &pkg)?;
    store.set_preference("uvPath", json!(scratch.0.join("missing-uv")))?;
    let plan = store.group_plan(&pkg, "cuda", true)?;
    let error = store
        .apply_group(&pkg, "cuda", true, string(&plan["token"])?, true)
        .unwrap_err();
    assert!(error.to_string().contains("Configured uv executable"));
    assert_eq!(old, store.binding(&pkg)?);
    assert_eq!(fs::read_dir(store.environment_base(&pkg))?.count(), 1);
    Ok(())
}

// Two tiny local wheels model alternate builds of one distribution, as used
// by CPU and CUDA variants of PyTorch. Never fetch a backend during this test.
fn wheel(folder: &Path, variant: &str) -> Result<()> {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let version = format!("1.0+{variant}");
    let dist = format!("backend_probe-{version}.dist-info");
    let path = folder.join(format!("backend_probe-{version}-py3-none-any.whl"));
    let mut archive = ZipWriter::new(fs::File::create_new(path)?);
    for (name, text) in [
        (
            "backend_probe.py".into(),
            format!("backend = '{variant}'\n"),
        ),
        (
            format!("{dist}/METADATA"),
            format!("Metadata-Version: 2.1\nName: backend-probe\nVersion: {version}\n"),
        ),
        (
            format!("{dist}/WHEEL"),
            "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n".into(),
        ),
        (
            format!("{dist}/RECORD"),
            format!("backend_probe.py,,\n{dist}/WHEEL,,\n{dist}/METADATA,,\n{dist}/RECORD,,\n"),
        ),
    ] {
        archive.start_file(name, SimpleFileOptions::default())?;
        archive.write_all(text.as_bytes())?;
    }
    archive.finish()?;
    Ok(())
}

#[test]
#[ignore = "Requires MOCUBIE_TEST_UV and uv-managed CPython 3.12"]
fn real_environment_switch_disable_and_failed_dependency_rebuild() -> Result<()> {
    let (_scratch, store, pkg) = fixture()?;
    let uv = env::var_os("MOCUBIE_TEST_UV").context("Set MOCUBIE_TEST_UV")?;
    store.set_preference("uvPath", json!(PathBuf::from(uv)))?;
    wheel(&pkg.root, "cpu")?;
    wheel(&pkg.root, "cu124")?;
    let folder = pkg
        .root
        .to_string_lossy()
        .replace('\\', "/")
        .replace(' ', "%20");
    fs::write(
        pkg.root.join("base.txt"),
        format!(
            "--no-index\n--find-links file:///{}\n",
            folder.trim_start_matches('/')
        ),
    )?;
    fs::write(pkg.root.join("cpu.txt"), "backend-probe==1.0+cpu\n")?;
    let pkg = store.dev(&pkg.root)?;
    store.prepare_groups(&pkg, &["cpu".into(), "other".into()])?;
    let old = store.binding(&pkg)?;
    assert_eq!(old["groups"], json!(["base", "cpu", "other"]));
    let apply = |id: &str, enable, confirm| {
        let plan = store.group_plan(&pkg, id, enable)?;
        store.apply_group(&pkg, id, enable, string(&plan["token"])?, confirm)
    };
    let probe = |required: &str| {
        let env = store.environment(&pkg, &[required.into()], false)?;
        invoke(command(&env.interpreter).args(["-c",
            "import importlib.util; print(__import__('backend_probe').backend if importlib.util.find_spec('backend_probe') else 'absent')"
        ]))
    };
    fs::write(pkg.root.join("cuda.txt"), "backend-probe==1.0+missing\n")?;
    assert!(apply("cuda", true, true).is_err());
    assert_eq!(store.binding(&pkg)?, old);
    assert_eq!(probe("cpu")?, "cpu");
    #[cfg(windows)]
    {
        // Exercise a real managed import in a deep development copy. The
        // alias must not leave a link in temp or remove the original wheel.
        fs::write(
            pkg.root.join("main.py"),
            r#"
def main(ctx):
    import backend_probe, os, sys
    site = os.path.join(sys.prefix, 'Lib', 'site-packages')
    loaded = os.path.dirname(backend_probe.__file__)
    assert backend_probe.backend == 'cpu', backend_probe.backend
    assert os.path.samefile(site, loaded), (site, loaded)
    if len(site) >= 190 and len(ctx.paths.temp) + 6 < len(site):
        assert len(loaded) < len(site), (site, loaded, ctx.paths.temp)
    return {}
"#,
        )?;
        let result = store.run(
            &pkg,
            "transcribe",
            &json!({}),
            None,
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(result["status"], "success", "{result}");
        assert_eq!(probe("cpu")?, "cpu");
        assert_eq!(fs::read_dir(&store.temp)?.count(), 0);
    }
    fs::write(pkg.root.join("cuda.txt"), "backend-probe==1.0+cu124\n")?;
    apply("cuda", true, true)?;
    let switched = store.binding(&pkg)?;
    assert_eq!(switched["groups"], json!(["base", "cuda", "other"]));
    assert_ne!(switched["generation"], old["generation"]);
    assert_eq!(switched["version"], old["version"]);
    assert!(!Path::new(string(&old["interpreter"])?).exists());
    assert_eq!(probe("cuda")?, "cu124");
    apply("cuda", false, false)?;
    assert_eq!(store.binding(&pkg)?["groups"], json!(["base", "other"]));
    assert_eq!(probe("other")?, "absent");
    Ok(())
}
