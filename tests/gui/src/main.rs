//! Launch the production desktop with GPUI Kit's debug-only stdin driver.
use anyhow::{Context, Result, ensure};
use mocubie_core::{Package, Store};
use serde_json::json;
use std::{env, fs, path::Path};

const SAMPLE_ID: &str = "org.example.gui-installed";

#[cfg(target_os = "macos")]
mod menus;

fn write_sample_package(code: &Path, app_name: &str) -> Result<()> {
    let manifest = json!({
        "manifest": 1, "hostApi": "^0.1.0", "id": SAMPLE_ID,
        "name": "Sample package", "version": "0.1.0",
        "runtime": {"type": "python", "version": ">=3.10"},
        "settings": {
            "fields": {"verbose": {"type": "boolean", "label": "Verbose"}},
            "commands": {"check": {
                "name": "Check setup", "entry": "sample.py", "confirm": true,
                "params": {"profile": {"type": "string", "label": "Profile"}}
            }}
        },
        "apps": {"sample": {"name": app_name, "entry": "sample.py"}}
    });
    fs::create_dir_all(code)?;
    fs::write(code.join("manifest.yaml"), manifest.to_string())?;
    fs::write(code.join("sample.py"), b"")?;
    Ok(())
}

// Give the library a second package so navigation must change the selection.
// This display-only installation has no runtime or dependencies.
fn seed_installed_package(store: &Store) -> Result<()> {
    let slot = "00000000-0000-4000-8000-000000000001";
    let base = store.packages.join(SAMPLE_ID);
    write_sample_package(&base.join(slot).join("code"), "Sample app")?;
    let record = json!({"slot": slot, "version": "0.1.0"});
    fs::write(base.join("current.json"), record.to_string())?;
    Ok(())
}

fn seed_history(store: &Store) -> Result<()> {
    let now = std::time::UNIX_EPOCH.elapsed()?.as_secs();
    let mut records = [141, 2_000, 62_000, 3_723_000].map(|ms| {
        json!({
            "appId": format!("{SAMPLE_ID}/sample"), "status": "success", "development": false,
            "runId": format!("sample-{ms}"), "endedAt": now, "durationMs": ms,
        })
    });
    let paths = ["report.txt", "summary.txt", "details.txt"].map(|name| store.root.join(name));
    for path in &paths {
        fs::write(path, "Sample output")?;
    }
    records[0]["status"] = json!("skipped");
    records[0]["artifacts"] = json!([]);
    for (i, name) in [(1, "Dev sample"), (2, "Other copy")] {
        let source = store.root.join(format!("source-{i}"));
        write_sample_package(&source, name)?;
        let package = store.open_development(&source)?;
        store.add_development(&package)?;
        if i == 2 {
            store.close_development(&package.root, package.id())?;
        }
        records[i]["development"] = json!(true);
        records[i]["developmentKey"] = json!(package.key());
    }
    // An older record with no source identity must not pick any of those names.
    records[3]["development"] = json!(true);
    records[0]["queueMs"] = json!(0);
    records[1]["queueMs"] = json!(1_000);
    records[1]["artifacts"] = json!([paths[0]]);
    records[2]["artifacts"] = json!(paths);
    let dir = store.data.join(".mocubie");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("history.json"), serde_json::to_vec(&records)?)?;
    Ok(())
}

fn bind_test_python(store: &Store, package: &Package, python: &Path) -> Result<()> {
    store.remember_development(package)?;
    let mut folders = store.preferences()?["developmentFolders"].take();
    folders[package.key()]["localEnvironment"] = json!({
        "mode": "local", "runtime": "python", "version": "3.12.0",
        "interpreter": python, "pythonPath": python, "groups": []
    });
    store.set_preference("developmentFolders", folders)?;
    ensure!(store.development_environment(package)?["status"] == "ready");
    Ok(())
}

#[cfg(target_os = "macos")]
fn reload_sample(store: &Store) -> Result<Package> {
    use std::os::unix::fs::PermissionsExt;

    let directory = store.root.join("reload-source");
    write_sample_package(&directory, "Sample app")?;
    let package = store.open_development(&directory)?;
    // Reload only needs the version probe, never an external Python installation.
    let python = store.root.join("fixture-python");
    fs::write(
        &python,
        format!("#!/bin/sh\necho 3.12.0 {}\n", env::consts::ARCH),
    )?;
    fs::set_permissions(&python, fs::Permissions::from_mode(0o700))?;
    bind_test_python(store, &package, &python)?;

    // Each window starts with the old snapshot and must reload separately.
    let path = directory.join("manifest.yaml");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let field = json!({"type":"boolean", "label":"New option"});
    manifest["settings"]["fields"]["extra"] = field.clone();
    manifest["apps"]["sample"]["params"] = json!({"extra":field});
    manifest["settings"]["commands"]["check"]["params"]["extra"] = field;
    fs::write(path, manifest.to_string())?;
    Ok(package)
}

fn main() -> Result<()> {
    ensure!(
        cfg!(debug_assertions) && env::var("GPUI_KIT_DRIVER").as_deref() == Ok("stdin"),
        "Use scripts/Test-MocubieUI.sh or scripts/Test-MocubieUI.ps1 to run the debug driver"
    );
    let mut args = env::args().skip(1).peekable();
    let theme = args.next().context("Expected a theme")?;
    ensure!(matches!(theme.as_str(), "light" | "dark"), "Invalid theme");

    // Refuse to reuse a profile, even when invoked outside the test script.
    let home = env::var_os("MOCUBIE_HOME").context("Missing test home")?;
    fs::create_dir(&home).context("Expected a new MOCUBIE_HOME")?;
    let store = Store::new(home)?;
    store.set_preference("theme", json!(theme))?;
    store.set_preference("locale", json!("en"))?;
    if args.next_if(|arg| arg == "--sample-package").is_some() {
        seed_installed_package(&store)?;
    }
    if args.next_if(|arg| arg == "--sample-history").is_some() {
        seed_history(&store)?;
    }

    let sample_inputs = args.next_if(|arg| arg == "--sample-inputs").is_some();
    let target = match args.next() {
        None => None,
        #[cfg(target_os = "macos")]
        Some(flag) if flag == "--sample-reload" => {
            Some((reload_sample(&store)?, "sample".into(), json!({})))
        }
        Some(directory) => {
            let package = store.open_development(Path::new(&directory))?;
            let app = args.next();
            if app.is_none() || package.id() == "org.example.gui-conditions" {
                // Environment inspection and invalid-input preflight never execute it.
                let python = store.root.join("fixture-python");
                fs::write(&python, b"")?;
                bind_test_python(&store, &package, &python)?;
            }
            if let Some(app) = app {
                let mut request = json!({});
                if package.id() == "org.example.gui-batch" && app == "folder" && sample_inputs {
                    request["params"] = json!({"output":store.root,"skipExisting":true});
                    let result = json!({
                        "status":"skipped", "durationMs":141, "queueMs":0,
                        "message":"The report already exists.", "outputs":{}, "summary":{}
                    });
                    mocubie_desktop::GUI_TEST_RESULT.set(result).unwrap();
                } else if package.id() == "org.example.gui-batch" && app == "folder" {
                    let folder = store.root.join("documents");
                    fs::create_dir(&folder)?;
                    request["inputs"] = json!({"source":folder});
                } else if package.id() == "org.example.gui-batch" {
                    let one = store.root.join("one.txt");
                    let two = store.root.join("two.txt");
                    let report = store.root.join("report.txt");
                    fs::write(&one, "a a")?;
                    fs::write(&two, "")?;
                    fs::write(&report, "a 2")?;
                    request["inputs"] = json!({"source":[one,two]});
                    let result = json!({
                        "status":"partial", "durationMs": 4012, "queueMs":0,
                        "summary":{"total":2,"succeeded":1,"skipped":0,"failed":1},
                        "outputs":{},
                        "items":[
                            {"id":"1","source":one,"label":"one.txt","status":"success",
                             "retryKey":"a","artifacts":[report],
                             "outputs":{"report":report,"rows":[{"name":"a","count":2}]}},
                            {"id":"2","source":two,"label":"two.txt","status":"failed",
                             "retryKey":"b","message":"Empty document"}
                        ]
                    });
                    mocubie_desktop::GUI_TEST_RESULT.set(result).unwrap();
                } else if package.id() == "org.example.gui-results" && app != "report" {
                    let progress = match app.as_str() {
                        "download" => {
                            json!({"type":"progress","message":"Downloading PP-OCRv6 Medium… 36.5 / 73.1 MiB"})
                        }
                        "recognize" => {
                            json!({"type":"progress","message":"256 subtitle displays processed · episode.sup","value":0.42,"total":1,"format":"percent"})
                        }
                        _ => {
                            json!({"type":"progress", "message":"Processing documents", "value":3, "total":12})
                        }
                    };
                    let running = json!({
                        "status": "running", "durationMs": 30_000,
                        "progress": progress
                    });
                    mocubie_desktop::GUI_TEST_RESULT.set(running).unwrap();
                } else if package.id() == "org.example.gui-results" {
                    let path = store.root.join("report.txt");
                    fs::write(&path, "Sample report")?;
                    let result = json!({
                        "status": "success", "durationMs": 253_000, "queueMs": 0,
                        "outputs": {
                            "report": path, "list": [path],
                            "rows": [{"file":path, "note":"Sample report"}]
                        },
                        "items": [{"id":"1", "label":"Report", "status":"success", "artifacts":[path]}]
                    });
                    mocubie_desktop::GUI_TEST_RESULT.set(result).unwrap();
                }
                if package.id() == "org.example.gui-picker" && app == "icons" {
                    let subtitle = store.root.join("S01E01.eng.sup");
                    // A directory must keep its folder icon even with a media extension.
                    let folder = store.root.join("Extras.2026.mp4");
                    let video = store.root.join(
                        "S01E01.A.Long.Journey.Through.The.Mountains.2160p.HDR.Directors.Cut.mkv",
                    );
                    let image = store.root.join("poster.png");
                    fs::create_dir(&folder)?;
                    for file in [&subtitle, &video, &image] {
                        fs::write(file, b"")?;
                    }
                    request["inputs"] = json!({"sources":[subtitle, folder, video, image]});
                } else if sample_inputs {
                    let file = store.root.join("sample.txt");
                    let folder = store.root.join("photos");
                    fs::write(&file, "Sample input")?;
                    fs::create_dir(&folder)?;
                    request["inputs"] = if package.entry(&app)?["inputs"].get("source").is_some() {
                        json!({"source": file})
                    } else {
                        json!({"sources": [file, folder]})
                    };
                }
                Some((package, app, request))
            } else {
                None
            }
        }
    };
    #[cfg(target_os = "macos")]
    mocubie_desktop::GUI_TEST_MENUS.set(menus::install).unwrap();
    mocubie_desktop::launch(store, target)
}
