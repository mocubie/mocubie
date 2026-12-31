//! Offline, opt-in storage migration probe for a trusted ZIP and cached wheels.
//! The two libraries are left under target for inspection.
use anyhow::{Context, Result, ensure};
use mocubie_core::Store;
use serde_json::json;
use std::{env, fs, path::Path, process::Command, sync::atomic::AtomicBool};

fn main() -> Result<()> {
    ensure!(
        env::var("UV_OFFLINE").as_deref() == Ok("1"),
        "Set UV_OFFLINE=1"
    );
    let mut args = env::args().skip(1);
    let zip = fs::canonicalize(args.next().context("Expected a trusted ZIP file")?)?;
    let cache = fs::canonicalize(args.next().context("Expected the local uv cache")?)?;
    let groups = args.collect::<Vec<_>>();
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target")
        .join(format!("migration-check-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&base)?;
    println!("Test library: {}", base.display());
    let anchor = base.join("source");
    fs::create_dir(&anchor)?;
    fs::write(
        anchor.join("storage.json"),
        serde_json::to_vec(&json!({"uvCache":cache}))?,
    )?;
    let store = Store::new(&anchor)?;
    let pkg = store.install_groups(&zip, &groups)?;
    let id = pkg.id();
    let before = store.binding(&pkg)?;
    ensure!(before["runtime"] == "python", "Expected a Python package");
    let changes = json!({"root":base.join("destination")});
    let plan = store.storage_plan(&changes)?;
    ensure!(
        plan["rebuild"] == json!([id]),
        "Cannot plan migration: {plan}"
    );
    let next = store.migrate(&changes, &AtomicBool::new(false))?;
    let copy = next.get(id)?;
    let after = next.binding(&copy)?;
    ensure!(
        after["groups"] == before["groups"],
        "Dependency groups changed"
    );
    ensure!(
        after["interpreter"] != before["interpreter"],
        "Interpreter was not rebound"
    );
    let interpreter = Path::new(
        after["interpreter"]
            .as_str()
            .context("Missing interpreter")?,
    );
    ensure!(
        interpreter.starts_with(&next.packages),
        "External interpreter"
    );
    ensure!(Command::new(interpreter).args(["-I","-B","-c",
        "import importlib.metadata,sys; assert sys.prefix != sys.base_prefix; print('Installed distributions:', len(list(importlib.metadata.distributions())))"])
        .status()?.success(), "Cannot run migrated interpreter");
    ensure!(
        next.verify_installed(id)?["valid"] == true,
        "Invalid migrated package"
    );
    ensure!(
        store.log_dir() == next.log_dir() && next.log_usage()?.files >= 2,
        "Missing operation logs"
    );
    ensure!(
        Store::new(&anchor)?.get(id)?.root == copy.root,
        "Migration did not survive reopening"
    );
    println!(
        "Verified {} and groups {} after reopening",
        id, after["groups"]
    );
    Ok(())
}
