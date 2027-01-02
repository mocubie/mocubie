//! Exercise the public CLI in isolated stores. The tests never touch the user's library.
use mocubie_core::{Store, pack};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::AtomicBool,
};

const ID: &str = "dev.example.notes";
const APP: &str = "dev.example.notes/inspect";
const MANIFEST: &str = r#"
manifest: 1
id: dev.example.notes
hostApi: "^0.1.0"
version: "1.0.0"
name: Local notes
runtime: { type: nodejs, version: ">=22" }
settings:
  fields:
    token: { type: string, secret: true }
    label: { type: string, default: local }
  commands:
    info:
      name: Environment
      entry: info.mjs
      outputs:
        name: { type: string }
definitions:
  flag: { type: boolean, default: false }
apps:
  inspect: { source: inspect.yaml }
"#;
const ENTRY: &str = r#"
name: Inspect
entry: app.mjs
validate: validate.mjs
usesSettings: [label, token]
inputs:
  text: { type: string, required: true, minLength: 1 }
params:
  enabled: { ref: flag }
  force: { ref: flag, remember: false }
  extra: { type: integer, min: 0, when: { field: params.enabled, equals: true } }
  choice:
    type: string
    options: { provider: options.mjs, dependsOn: [inputs.text], autoSelect: first }
  limit:
    type: integer
    min: 0
    derive: { provider: limit.mjs, dependsOn: [inputs.text] }
outputs:
  result: { type: string }
"#;
const SCRIPT: &str = r#"
export async function main(ctx) {
    console.log(ctx.settings.token || "diagnostic");
    ctx.progress({message:"Reading"});
    ctx.item({id:"one",status:"running",label:"First"});
    ctx.append("result","initial");
    ctx.item({id:"one",status:"success"});
    if (ctx.inputs.text === "partial") ctx.item({id:"another",status:"failed"});
    return {result: JSON.stringify([ctx.settings.label,ctx.params,ctx.sessionId])};
}
"#;
struct Library(PathBuf);
impl Library {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "local-test-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
        let src = path.join("source");
        fs::create_dir_all(src.join("node_modules")).unwrap();
        for (name, data) in [
            ("manifest.yaml", MANIFEST),
            ("inspect.yaml", ENTRY),
            ("app.mjs", SCRIPT),
            (
                "info.mjs",
                "export function main(c){return {name:c.commandId}}",
            ),
            (
                "validate.mjs",
                "export function main(c){return c.inputs.text==='bad' ? [{field:'inputs.text',code:'invalid',message:'Bad text'}] : []}",
            ),
            (
                "options.mjs",
                "export function main(c){if(c.runId||Object.keys(c.settings).length)throw Error('unrelated data');return [{value:'first',label:c.inputs.text}]}",
            ),
            (
                "limit.mjs",
                "export function main(c){return {max:c.inputs.text.length,default:c.inputs.text.length}}",
            ),
            ("node_modules/ignored", "unused"),
            (".env", "excluded"),
        ] {
            fs::write(src.join(name), data).unwrap();
        }
        Self(path)
    }

    fn source(&self) -> PathBuf {
        self.0.join("source")
    }
    fn store(&self) -> Store {
        Store::new(self.0.join("store")).unwrap()
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mocubie"));
        cmd.env("MOCUBIE_HOME", self.0.join("store"))
            .current_dir(&self.0)
            .args(args);
        cmd
    }
    fn invoke(&self, args: &[&str], code: i32) -> Output {
        let out = self.command(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "args {args:?}, got {out:?}");
        out
    }
    fn json(&self, args: &[&str], code: i32) -> Value {
        let out = self.invoke(args, code);
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn install(&self) -> PathBuf {
        let packed = self.json(&["pack", "source", "--json"], 0);
        assert_eq!(packed["sha256"].as_str().unwrap().len(), 64);
        let zip = packed["path"].as_str().unwrap();
        self.json(&["install", zip, "--json"], 0);
        PathBuf::from(zip)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn developer_commands_report_this_build_and_its_embedded_schemas() {
    let dir = Library::new();
    let info = dir.json(&["info", "--json"], 0);
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["hostApi"], mocubie_core::manifest::HOST_API_VERSION);
    assert_eq!(info["manifest"], 1);
    assert_eq!(info["desktop"], cfg!(feature = "desktop"));
    for feature in ["batch", "lifecycle", "skip", "autocomplete"] {
        assert!(
            info["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(feature))
        );
    }
    assert!(
        info["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("dry-run"))
    );

    let doctor = dir.json(&["doctor", "--json"], 0);
    assert_eq!(doctor["platform"], std::env::consts::OS);
    assert!(doctor["storage"].is_object());
    assert!(doctor["locale"].is_string());
    for runtime in ["uv", "node"] {
        let probe = &doctor[runtime];
        if probe["available"].as_bool().unwrap() {
            assert!(probe["path"].is_string() && probe["version"].is_string());
        } else {
            assert!(probe["error"].is_string());
        }
    }
    for name in [
        "manifest",
        "app",
        "definitions",
        "settings",
        "locale",
        "options",
    ] {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("schemas/v1")
            .join(format!("{name}.schema.json"));
        let schema: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(dir.json(&["schema", name], 0), schema);
        if name == "manifest" {
            assert_eq!(dir.json(&["schema"], 0), schema);
        }
    }
}

#[test]
fn init_creates_valid_describable_apps_and_preserves_existing_files() {
    let dir = Library::new();
    for (runtime, entry) in [("python", "main.py"), ("nodejs", "main.mjs")] {
        let init = ["init", runtime, "--id", ID, "--runtime", runtime, "--json"];
        let created = dir.json(&init, 0);
        let app = created["appId"].as_str().unwrap();
        assert_eq!(app, format!("{ID}/run"));
        assert_eq!(created["runtime"], runtime);
        let report = dir.json(&["validate", runtime, "--strict", "--json"], 0);
        assert_eq!(report["packageId"], ID);
        assert_eq!(report["valid"], true);
        assert_eq!(report["warnings"], json!([]));
        let desc = dir.json(&["describe", app, "--dev", runtime, "--json"], 0);
        assert_eq!(desc["appId"], app);
        assert_eq!(desc["development"], true);
        assert_eq!(desc["version"], report["version"]);
        assert_eq!(desc["app"]["entry"], entry);
        assert_eq!(desc["arguments"]["text"]["flag"], "--text");
        let script = dir.0.join(runtime).join(entry);
        assert!(!fs::read(&script).unwrap().is_empty());
        fs::write(&script, "local edits").unwrap();
        dir.invoke(&init, 2);
        assert_eq!(fs::read_to_string(script).unwrap(), "local edits");
    }
}

#[test]
fn developer_commands_reject_invalid_targets_and_flag_combinations() {
    let dir = Library::new();
    for args in [
        &["init", "new", "--id", "../notes", "--runtime", "python"][..],
        &["init", "new", "--id", ID, "--runtime", "unknown"],
        &["schema", "unknown"],
        &["history", "--limit", "0"],
        &["describe", "dev.example.other/inspect", "--dev", "source"],
        &["describe", APP, "--dev", "source", "--dev", "source"],
        &["describe", APP, "--dev", "source", "--dry-run"],
        &["run", APP, "--dev", "source", "--dry-run", "--prepare"],
        &["run", APP, "--dev", "source", "--dry-run", "--jsonl"],
        &[
            "options", APP, "choice", "--dev", "source", "--preset", "example",
        ],
    ] {
        dir.invoke(args, 2);
    }
    assert!(!dir.0.join("new").exists());
    assert_eq!(dir.json(&["history", "--json"], 0), json!([]));
}

#[test]
fn unavailable_package_does_not_hide_healthy_apps_and_repair_requires_a_review() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    let archive = dir.install();
    let original = store.get(ID).unwrap();
    let zip = archive.to_str().unwrap();
    store
        .save_settings(&original, &json!({"label":"preserved"}))
        .unwrap();
    store
        .save_preset(&original, "inspect", "preset", &json!({"enabled":true}))
        .unwrap();
    let data = store.data.join(ID);
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("model"), "keep").unwrap();
    fs::write(
        dir.source().join("manifest.yaml"),
        MANIFEST.replace(ID, "dev.example.healthy"),
    )
    .unwrap();
    dir.install();
    fs::remove_file(original.root.join("manifest.yaml")).unwrap();
    fs::write(original.root.join("notes"), "private").unwrap();
    let output = dir.invoke(&["list", "--json"], 0);
    let apps: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(apps.as_array().unwrap().len(), 1);
    assert_eq!(apps[0]["appId"], "dev.example.healthy/inspect");
    assert!(String::from_utf8_lossy(&output.stderr).contains(ID));
    assert!(store.list().is_err());
    dir.invoke(&["repair", ID, zip], 2);
    let preview = dir.json(&["repair", ID, zip, "--preview", "--json"], 0);
    let token = preview["token"].as_str().unwrap();
    assert_eq!(preview["id"], ID);
    assert_eq!(preview["previousSlotRetained"], true);
    assert_eq!(
        preview["groups"],
        store.binding(&original).unwrap()["groups"]
    );
    dir.invoke(&["repair", ID, zip, "--confirm", "wrong", "--json"], 3);
    assert!(store.get(ID).is_err());
    let repaired = dir.json(&["repair", ID, zip, "--confirm", token, "--json"], 0);
    assert_eq!(repaired["repaired"], true);
    let active = store.get(ID).unwrap();
    assert_ne!(active.root, original.root);
    assert_eq!(store.settings(&active).unwrap()["label"], "preserved");
    assert_eq!(
        store.preset(&active, "inspect", Some("preset")).unwrap()["enabled"],
        true
    );
    assert_eq!(fs::read_to_string(data.join("model")).unwrap(), "keep");
    assert_eq!(
        fs::read_to_string(original.root.join("notes")).unwrap(),
        "private"
    );
    assert_eq!(dir.json(&["verify", ID, "--json"], 0)["valid"], true);
    dir.invoke(&["repair", ID, zip, "--confirm", token], 3);
    dir.invoke(&["upgrade", zip], 3);
    let plan = dir.json(&["cleanup", "--preview", "--json"], 0);
    assert_eq!(plan["count"], 0);
    assert_eq!(plan["skipped"], 0);
    let result = dir.json(
        &[
            "cleanup",
            "--confirm",
            plan["token"].as_str().unwrap(),
            "--json",
        ],
        0,
    );
    assert_eq!(result["removed"], 0);
    assert!(original.root.exists());
}

#[test]
fn crash_logs_are_scoped_and_omit_the_panic_payload() {
    if std::env::var_os("MOCUBIE_PANIC_TEST_CHILD").is_some() {
        let _guard = mocubie_core::diagnostics::init();
        panic!("private-panic-payload");
    }
    let dir = Library::new();
    let store = dir.store();
    let crash = || {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "crash_logs_are_scoped_and_omit_the_panic_payload",
            ])
            .env("MOCUBIE_PANIC_TEST_CHILD", "1")
            .env("MOCUBIE_HOME", store.anchor())
            .output()
            .unwrap();
        assert!(!output.status.success());
    };
    crash();
    let path = fs::read_dir(store.log_dir().join("crashes"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("panic pid=") && text.contains("lifecycle.rs"));
    assert!(!text.contains("private-panic-payload"));
    assert_eq!(store.log_usage().unwrap().files, 1);
    let mut settings = store.log_settings();
    settings.level = "off".into();
    store.set_log_settings(&settings).unwrap();
    crash();
    assert_eq!(store.log_usage().unwrap().files, 1);
}

#[test]
fn saved_logs_span_cli_processes_without_capturing_the_request() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    fs::write(
        dir.source().join("inspect.yaml"),
        format!("{ENTRY}  file: {{ type: file }}\n"),
    )
    .unwrap();
    fs::write(
        dir.source().join("app.mjs"),
        r#"
import { writeFileSync } from "node:fs";
import { join } from "node:path";
export function main(ctx) {
    ctx.log("application ready");
    ctx.log("API_KEY=private-password");
    ctx.log("not persisted", "debug");
    console.log("stdout received");
    console.error("stderr received");
    const file = join(ctx.paths.data, "result.txt");
    writeFileSync(file, "private-file-body");
    ctx.progress({message:"private-progress", value:1, total:2});
    ctx.item({id:"1", status:"running", label:"First file"});
    ctx.item({id:"1", status:"failed", message:"First attempt failed"});
    ctx.item({id:"1", status:"success", artifacts:[file]});
    ctx.item({id:"1", status:"success", artifacts:[file]});
    ctx.item({id:"2", status:"skipped", label:"Second file", message:"Already exists"});
    ctx.summary({written: 1});
    return { file, result: "private-output" };
}
"#,
    )
    .unwrap();
    dir.install();
    let result = dir.json(&["run", APP, "--text", "private-input", "--json"], 0);
    let id = result["runId"].as_str().unwrap();
    let saved = store.read_run_log(id).unwrap();
    assert_eq!(
        dir.json(&["logs", id, "--json"], 0),
        json!({"runId":id, "text":saved})
    );
    assert_eq!(dir.invoke(&["logs", id], 0).stdout, saved.as_bytes());
    assert_eq!(
        dir.json(&["logs", "../logging.json", "--json"], 3)["error"]["code"],
        "unavailable"
    );
    for expected in [
        "name=Inspect",
        "param enabled=false",
        "param choice=first",
        "[info] application ready",
        "[info] stdout received",
        "[warning] stderr received",
        "[redacted]",
        "[error] item failed: First file · First attempt failed",
        "[info] item correction failed -> success: First file",
        "[info] item skipped: Second file · Already exists",
        "summary total=2 succeeded=1 skipped=1 failed=0 written=1",
        "success duration_ms=",
    ] {
        assert!(saved.contains(expected), "{saved}");
    }
    assert_eq!(saved.matches("result.txt").count(), 1);
    assert_eq!(saved.matches("[info] item ").count(), 2);
    assert_eq!(saved.matches("[error] item failed").count(), 1);
    assert!(!saved.contains("not persisted"));
    let logs = |kind: &str| {
        fs::read_dir(store.log_dir().join(kind))
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().ends_with(".log"))
            .map(|f| fs::read_to_string(f.path()).unwrap())
            .collect::<String>()
    };
    let host = logs("host");
    let ops = logs("operations");
    assert!(host.contains(id) && host.contains("queue running"));
    assert!(!host.contains("First file") && !host.contains("result.txt"));
    assert!(ops.contains("end install success"));
    assert!(!format!("{saved}{host}{ops}").contains("private-"));
    store.clear_history().unwrap();
    assert_eq!(store.read_run_log(id).unwrap(), saved);
    let mut settings = store.log_settings();
    settings.level = "off".into();
    store.set_log_settings(&settings).unwrap();
    let second = dir.json(&["run", APP, "--text", "other", "--json"], 0);
    assert!(
        store
            .read_run_log(second["runId"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(logs("host"), host);
    assert_eq!(store.clear_logs().unwrap().files, 0);
    assert_eq!(store.history().unwrap().len(), 1);
}

#[test]
fn help_diagnostics_cover_unselected_languages_and_packaged_files() {
    let dir = Library::new();
    let src = dir.source();
    fs::write(src.join("manifest.yaml"), format!("{MANIFEST}defaultLocale: en\ndocs:\n  - {{id: guide, title: Guide, path: en.md}}\n  - {{id: guide, title: Guide, path: fr.md, locale: fr}}")).unwrap();
    fs::write(
        src.join("inspect.yaml"),
        format!("{ENTRY}help: {{doc: guide, anchor: inspect}}"),
    )
    .unwrap();
    fs::write(src.join("en.md"), "# Inspect {#inspect}").unwrap();
    fs::write(src.join("fr.md"), "# Overview").unwrap();
    for cmd in [
        &["validate", "source", "--json"][..],
        &["pack", "source", "--preview", "--json"],
        &["pack", "source", "--json"],
    ] {
        let output = dir.json(cmd, 0);
        let warnings = output["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].as_str().unwrap().contains("fr.md"));
    }
    let strict = dir.json(&["validate", "source", "--strict", "--json"], 2);
    assert_eq!(strict["valid"], false);
    assert!(strict["warnings"][0].as_str().unwrap().contains("fr.md"));
    fs::write(src.join("fr.md"), "# One {#inspect}\n# Two {#inspect}").unwrap();
    for cmd in ["validate", "pack"] {
        dir.invoke(&[cmd, "source", "--json"], 2);
    }
}

#[cfg(windows)]
#[test]
fn verify_reports_a_locked_file_and_recovers_after_release() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Library::new();
    if dir.store().detected("node").is_err() {
        return;
    }
    dir.install();
    let pkg = dir.store().get(ID).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(pkg.root.join("app.mjs"))
        .unwrap();
    let report = dir.json(&["verify", ID, "--json"], 1);
    assert_eq!(report["unreadable"], json!(["app.mjs"]));
    assert_eq!(report["modified"], json!([]));
    assert_eq!(report["missing"], json!([]));
    drop(lock);
    assert_eq!(dir.json(&["verify", ID, "--json"], 0)["valid"], true);
}

#[test]
fn verify_checks_installed_files_independently_of_the_original_zip_or_manifest() {
    let dir = Library::new();
    let preview = dir.json(&["pack", "source", "--preview", "--json"], 0);
    assert!(!Path::new(preview["path"].as_str().unwrap()).exists());
    assert!(
        preview["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["path"] == ".env")
    );
    if dir.store().detected("node").is_err() {
        return;
    }
    let zip = dir.install();
    let pkg = dir.store().get(ID).unwrap();
    let baseline = pkg.root.parent().unwrap().join("integrity.json");
    let raw = fs::read(&baseline).unwrap();
    let inventory: Value = serde_json::from_slice(&raw).unwrap();
    let files = inventory["files"].as_array().unwrap();
    assert_eq!(files.len(), preview["included"].as_array().unwrap().len());
    assert!(
        files
            .iter()
            .all(|file| file["sha256"].as_str().unwrap().len() == 64 && file["size"].is_u64())
    );
    fs::remove_file(zip).unwrap();
    let report = dir.json(&["verify", ID, "--json"], 0);
    assert_eq!(report["valid"], true);
    assert_eq!(report["files"], files.len());
    assert_eq!(report["sha256"], inventory["archiveSha256"]);
    assert_eq!(dir.store().verify_package(&pkg).unwrap(), report);
    let stop = std::sync::Arc::new(AtomicBool::new(true));
    let cancelled = dir
        .store()
        .with_preparation(mocubie_core::Preparation::new(stop));
    assert!(
        cancelled
            .verify_package(&pkg)
            .unwrap_err()
            .to_string()
            .contains("cancelled")
    );
    let dev = dir.store().open_development(&dir.source()).unwrap();
    assert!(dir.store().verify_package(&dev).is_err());
    let other = pkg.root.join("app.mjs");
    let mut data = fs::read(&other).unwrap();
    data[0] ^= 1;
    fs::write(&other, data).unwrap();
    fs::remove_file(pkg.root.join("manifest.yaml")).unwrap();
    let (usable, broken) = dir.store().library_packages().unwrap();
    assert!(usable.is_empty());
    assert_eq!(broken.len(), 1);
    assert_eq!(broken[0].id(), ID);
    assert!(dir.store().list().is_err());
    fs::create_dir(pkg.root.join("extra")).unwrap();
    fs::write(pkg.root.join("extra/unknown.txt"), "extra").unwrap();
    let report = dir.json(&["verify", ID, "--json"], 1);
    assert_eq!(report["modified"], json!(["app.mjs"]));
    assert_eq!(report["missing"], json!(["manifest.yaml"]));
    assert_eq!(report["added"], json!(["extra/unknown.txt"]));
    assert_eq!(report["unreadable"], json!([]));
    fs::write(&baseline, b"{}").unwrap();
    assert!(dir.store().verify_package(&pkg).is_err());
    dir.json(&["verify", ID, "--json"], 3);
}

#[test]
fn rejected_before_running() {
    let dir = Library::new();
    assert_eq!(
        dir.json(&["validate", "source", "--json"], 0)["valid"],
        true
    );
    let error = dir.json(&["run", APP, "--jsonl"], 3);
    assert_eq!(error["value"]["runId"], Value::Null);
    assert_eq!(error["seq"], 1);
    assert_eq!(error["type"], "result");
    fs::write(
        dir.source().join("inspect.yaml"),
        "name: Missing\nentry: missing.mjs",
    )
    .unwrap();
    dir.json(&["pack", "source", "--json"], 2);
    assert!(!dir.0.join("dev.example.notes-1.0.0.zip").exists());
    fs::write(
        dir.source().join("inspect.yaml"),
        "name: Test\nentry: app.mjs\nparams:\n  mode: {type: string, options: [auto, manual]}",
    )
    .unwrap();
    for command in ["validate", "pack"] {
        dir.json(&[command, "source", "--json"], 2);
    }
    assert!(dir.store().dev(&dir.source()).is_err());
}

#[test]
fn storage_failure_is_distinct_from_invalid_input_and_recoverable() {
    let dir = Library::new();
    if dir.store().detected("node").is_err() {
        return;
    }
    dir.install();
    let temp = dir.store().temp;
    if temp.exists() {
        fs::remove_dir(&temp).unwrap();
    }
    fs::write(&temp, "occupied").unwrap();
    let args = ["run", APP, "--text", "ok", "--json"];
    let failure = dir.json(&args, 3);
    assert_eq!(failure["error"]["code"], "unavailable");
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains(temp.to_str().unwrap())
    );
    assert!(failure["runId"].is_null());
    fs::remove_file(&temp).unwrap();
    assert_eq!(
        dir.json(&["run", APP, "--text", "bad", "--json"], 2)["error"]["code"],
        "invalid_field"
    );
    assert_eq!(dir.json(&args, 0)["status"], "success");
}

#[test]
fn cli_single_skip_is_informational_and_preserves_the_history_status() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    fs::write(
        dir.source().join("app.mjs"),
        "export function main(ctx) { ctx.skip('Report already exists'); }",
    )
    .unwrap();
    dir.install();
    let args = ["run", APP, "--text", "hi", "--json"];
    let result = dir.json(&args, 0);
    assert_eq!(result["status"], "skipped");
    assert_eq!(result["message"], "Report already exists");
    assert_eq!(result["outputs"], json!({}));
    assert!(result.get("error").is_none());
    let log = store
        .read_run_log(result["runId"].as_str().unwrap())
        .unwrap();
    assert!(log.contains("[info] skip: Report already exists"), "{log}");
    assert!(log.contains("[info] skipped duration_ms="), "{log}");
    let history = store.history().unwrap();
    assert_eq!(history[0]["status"], "skipped");
    assert!(history[0].get("message").is_none());

    let out = dir.invoke(&["run", APP, "--text", "hi", "--jsonl"], 0);
    let stdout = String::from_utf8(out.stdout).unwrap();
    let last: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(last["type"], "result");
    assert_eq!(last["value"]["status"], "skipped");
    assert_eq!(last["value"]["message"], "Report already exists");
}

#[test]
fn cli_events_requests_and_exit_codes() {
    let dir = Library::new();
    if dir.store().detected("node").is_err() {
        return;
    }
    dir.install();
    let options = dir.json(&["options", APP, "choice", "--text", "Hi", "--json"], 0);
    assert_eq!(options, json!([{"label":"Hi","value":"first"}]));
    for extra in [
        &["--extra", "2"],
        &["--limit", "99"],
        &["--choice", "missing"],
    ] {
        let mut args = vec!["run", APP, "--text", "Hi", "--json"];
        args.extend(extra);
        assert!(dir.json(&args, 2)["runId"].is_null());
    }
    assert_eq!(
        dir.json(&["run", APP, "--text", "bad", "--json"], 2)["error"]["field"],
        "inputs.text"
    );
    let out = dir.invoke(&["run", APP, "--text", "partial", "--jsonl"], 4);
    assert!(String::from_utf8_lossy(&out.stderr).contains("diagnostic"));
    let events: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event["seq"], i + 1);
        assert_eq!(event["runId"], events[0]["runId"]);
        assert_ne!(event["type"], "log");
    }
    let result = &events.last().unwrap()["value"];
    assert_eq!(result["summary"]["total"], 2);
    assert_eq!(result["items"][0]["label"], "First");
    assert_eq!(result["status"], "partial");
    let mut child = dir
        .command(&["run", APP, "--request", "-", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"inputs":{"text":"abc"},"params":{"enabled":true,"extra":0}}"#)
        .unwrap();
    let snapshot: Value =
        serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap();
    let received: Value =
        serde_json::from_str(snapshot["outputs"]["result"].as_str().unwrap()).unwrap();
    assert_eq!(
        received,
        json!(["local",{"enabled":true,"force":false,"extra":0,"limit":3,"choice":"first"},null])
    );
    assert_eq!(dir.store().history().unwrap().len(), 2);
}

#[test]
fn app_environment_is_shared_by_helpers_and_runs_without_changing_the_host() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    let src = dir.source();
    fs::write(
        src.join("options.mjs"),
        "export function main(){return [{value:'first',label:process.env.STUDIO_ENDPOINT}]}",
    )
    .unwrap();
    fs::write(
        src.join("app.mjs"),
        r#"
export function main(ctx) {
    if (JSON.stringify(ctx).includes("STUDIO_ENDPOINT")) throw Error("Environment leaked into ctx");
    return {result:process.env.STUDIO_ENDPOINT};
}
"#,
    )
    .unwrap();
    fs::write(
        src.join("info.mjs"),
        "export function main(){return {name:process.env.STUDIO_ENDPOINT}}",
    )
    .unwrap();
    dir.install();
    let package = store.get(ID).unwrap();
    let inherited = std::env::var_os("STUDIO_ENDPOINT");
    let endpoint = "https://models.example.invalid/?a=1&b=2";
    store
        .set_app_environment(&[("STUDIO_ENDPOINT".into(), endpoint.into())])
        .unwrap();

    let options = dir.json(&["options", APP, "choice", "--text", "Hi", "--json"], 0);
    assert_eq!(options[0]["label"], endpoint);
    let command = store.run(
        &package,
        "command:info",
        &json!({}),
        None,
        false,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert_eq!(command["outputs"]["name"], endpoint, "{command}");
    assert_eq!(std::env::var_os("STUDIO_ENDPOINT"), inherited);

    // Seed the CLI's process environment without mutating the parallel test runner.
    let run = || {
        let output = dir
            .command(&["run", APP, "--text", "Hi", "--json"])
            .env("STUDIO_ENDPOINT", "inherited")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["outputs"]["result"].clone()
    };
    assert_eq!(run(), endpoint);
    #[cfg(windows)]
    {
        store
            .set_app_environment(&[(
                "STUDIO_ENDPOINT".into(),
                "https://sample:demo@models.example.invalid".into(),
            )])
            .unwrap();
        assert_eq!(run(), "[redacted]");
    }
    store.set_app_environment(&[]).unwrap();
    assert_eq!(run(), "inherited");
    assert_eq!(std::env::var_os("STUDIO_ENDPOINT"), inherited);
}

#[test]
fn cli_language_and_development_messages_follow_their_own_snapshots() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    let root = dir.source();
    let write = |name: &str, body: &str| fs::write(root.join(name), body).unwrap();
    write(
        "manifest.yaml",
        &format!(
            "{MANIFEST}\ndefaultLocale: en\nlocales: {{en: en.yaml, fr: fr.yaml, fr-CA: ca.yaml, it: it.yaml}}\n"
        ),
    );
    write(
        "en.yaml",
        "messages: [{source: common.en.yaml}, {source: inspect.en.yaml}]",
    );
    write("common.en.yaml", "ok: Done");
    write("inspect.en.yaml", "report: 'Read {value}'");
    write(
        "fr.yaml",
        "name: Notes locales\napps: {inspect: {name: Examiner}}\nmessages: {report: 'Lire {value}'}",
    );
    fs::create_dir_all(root.join("locales/fr-CA")).unwrap();
    write(
        "ca.yaml",
        "apps: {inspect: {source: locales/fr-CA/inspect.yaml}}",
    );
    write("locales/fr-CA/inspect.yaml", "name: Analyser");
    write("it.yaml", "name: Note");
    write(
        "options.mjs",
        "export function main(c){return [{value:'first',label:c.t('report',{value:c.inputs.text})}]}",
    );
    write(
        "validate.mjs",
        "export function main(c){return c.inputs.text==='bad'?[{field:'inputs.text',code:'bad',message:c.t('report',{value:'bad'})}]:[]}",
    );
    write(
        "app.mjs",
        "export function main(c){return {result:[c.locale,c.t('report',{value:c.inputs.text}),c.t('ok'),c.params.choice].join('|')}}",
    );
    store.set_preference("locale", json!("fr-CA")).unwrap();
    dir.install();
    let package = store.get(ID).unwrap();
    assert!(package.root.join("it.yaml").is_file());
    assert!(package.root.join("locales/fr-CA/inspect.yaml").is_file());
    assert_eq!(package.original()["apps"]["inspect"]["name"], "Inspect");
    let list = dir.json(&["list", "--json"], 0);
    assert_eq!(list[0]["package"], "Notes locales");
    assert_eq!(list[0]["name"], "Analyser");
    assert_eq!(list[0]["appId"], APP);
    let describe = dir.json(&["describe", APP, "--json"], 0);
    assert_eq!(describe["app"]["name"], "Analyser");
    assert!(!describe.to_string().contains("messages"));
    let options = dir.json(&["options", APP, "choice", "--text", "1", "--json"], 0);
    assert_eq!(options, json!([{"label":"Lire 1","value":"first"}]));
    let error = dir.json(&["run", APP, "--text", "bad", "--json"], 2);
    assert_eq!(error["error"]["message"], "Lire bad");
    let run = || dir.json(&["run", APP, "--text", "Hi", "--json"], 0)["outputs"]["result"].clone();
    assert_eq!(run(), "fr-CA|Lire Hi|Done|first");
    let dev = store.dev(&root).unwrap();
    write("fr.yaml", "messages: {report: 'Updated {value}'}");
    let check = |pkg: &mocubie_core::Package| {
        store.run(
            pkg,
            "inspect",
            &json!({"inputs":{"text":"Hi"}}),
            None,
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        )["outputs"]["result"]
            .clone()
    };
    assert_eq!(check(&dev), "fr-CA|Lire Hi|Done|first");
    assert_eq!(
        check(&store.dev(&root).unwrap()),
        "fr-CA|Updated Hi|Done|first"
    );
    assert_eq!(run(), "fr-CA|Lire Hi|Done|first");
    store.set_preference("locale", json!("en")).unwrap();
    assert_eq!(run(), "en|Read Hi|Done|first");
    assert_eq!(dir.json(&["list", "--json"], 0)[0]["name"], "Inspect");
    write("it.yaml", "apps: {inspect: {entry: unsafe.mjs}}");
    assert!(store.dev(&root).is_err());
    dir.invoke(&["validate", "source", "--json"], 2);
    dir.invoke(&["pack", "source", "--json"], 2);
}

#[test]
fn named_presets_supply_missing_input_paths_and_respect_explicit_overrides() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    fs::write(
        dir.source().join("inspect.yaml"),
        r#"
name: Inspect
entry: app.mjs
inputs:
  source: { type: file, required: true }
outputs:
  result: { type: string }
"#,
    )
    .unwrap();
    fs::write(
        dir.source().join("app.mjs"),
        "export function main(ctx) { return {result:ctx.inputs.source} }",
    )
    .unwrap();
    dir.install();
    let pkg = store.get(ID).unwrap();
    store
        .write_preset(
            &pkg,
            "inspect",
            "saved",
            &json!({}),
            Some(&json!({"source":dir.source().join("app.mjs")})),
            false,
        )
        .unwrap();
    let result = dir.json(&["run", APP, "--preset", "saved", "--json"], 0);
    assert_eq!(
        result["outputs"]["result"],
        json!(dir.source().join("app.mjs"))
    );
    let other = dir.source().join("info.mjs");
    let result = dir.json(
        &[
            "run",
            APP,
            "--source",
            other.to_str().unwrap(),
            "--preset",
            "saved",
            "--json",
        ],
        0,
    );
    assert_eq!(result["outputs"]["result"], json!(other));
}

#[test]
fn static_ids_label_only_and_presets_are_revalidated_by_value() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    let write_source = |path: &str, data: &str| fs::write(dir.source().join(path), data).unwrap();
    let modes = r#"  rate:
    type: integer
    default: 320
    options: [{id: high, value: 320}, {id: normal, value: 192, label: Standard}]
  boost: {type: boolean, default: true, when: {field: params.rate, equals: 320}}
  flags: {type: boolean, multiple: true, options: [{id: yes, value: true}, {id: no, value: false}]}
"#;
    let entry = ENTRY.replace("params:\n", &format!("params:\n{modes}"));
    let manifest = format!("{MANIFEST}\ndefaultLocale: en\nlocales: {{fr: fr.yaml}}\n");
    write_source("manifest.yaml", &manifest);
    write_source("inspect.yaml", &entry);
    write_source(
        "fr.yaml",
        "apps: {inspect: {params: {rate: {options: {high: Haute}}}}}",
    );
    store.set_preference("locale", json!("fr-CA")).unwrap();
    dir.install();
    let rates = dir.json(&["options", APP, "rate", "--json"], 0);
    assert_eq!(
        rates,
        json!([{"id":"high","value":320,"label":"Haute"},{"id":"normal","value":192,"label":"Standard"}])
    );
    assert_eq!(
        dir.json(&["describe", APP, "--json"], 0)["app"]["params"]["rate"]["options"],
        rates
    );
    let pkg = store.get(ID).unwrap();
    store
        .save_preset(
            &pkg,
            "inspect",
            "fast",
            &json!({"rate":320,"flags":[false,true]}),
        )
        .unwrap();
    let args = ["run", APP, "--text", "input", "--preset", "fast", "--json"];
    let result = dir.json(&args, 0);
    let actual: Value =
        serde_json::from_str(result["outputs"]["result"].as_str().unwrap()).unwrap();
    assert_eq!(actual[1]["rate"], 320);
    assert_eq!(actual[1]["boost"], true);
    assert_eq!(actual[1]["flags"], json!([false, true]));
    store.set_preference("locale", json!("en")).unwrap();
    assert_eq!(
        dir.json(&["options", APP, "rate", "--json"], 0)[0]["label"],
        "320"
    );
    // An unchanged option ID cannot silently remap a saved value.
    write_source(
        "manifest.yaml",
        &manifest.replace("version: \"1.0.0\"", "version: \"1.0.1\""),
    );
    write_source("inspect.yaml", &entry.replace("320", "480"));
    let next = dir.json(&["pack", "source", "--json"], 0);
    dir.json(&["upgrade", next["path"].as_str().unwrap(), "--json"], 0);
    assert_eq!(dir.json(&args, 2)["error"]["field"], "params.rate");
}

#[test]
fn autocomplete_queries_suggestions_and_validates_custom_and_saved_values() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    fs::write(
        dir.source().join("inspect.yaml"),
        r#"
name: Inspect
entry: app.mjs
inputs:
  text: {type: string, required: true}
params:
  model:
    type: string
    control: autocomplete
    allowCustom: true
    pattern: '^[a-z]+$'
    options: {provider: models.mjs, dependsOn: [inputs.text], autoSelect: first}
  strict:
    type: string
    control: autocomplete
    options: {provider: options.mjs, dependsOn: [inputs.text]}
outputs:
  result: {type: string}
"#,
    )
    .unwrap();
    fs::write(
        dir.source().join("models.mjs"),
        r#"export function main(ctx) {
    if (ctx.inputs.text === "offline") throw Error("No suggestions");
    return [{value: ctx.inputs.text, label: "Model"}];
}"#,
    )
    .unwrap();
    dir.install();
    let query = |text, code| dir.json(&["options", APP, "model", "--text", text, "--json"], code);
    assert_eq!(query("auto", 0), json!([{"value":"auto","label":"Model"}]));
    assert_eq!(query("offline", 2)["error"]["code"], "invalid_request");
    assert_eq!(query("123", 2)["error"]["code"], "invalid_request");
    let run = |text, flags: &[&str], code| {
        let mut args = vec!["run", APP, "--text", text, "--json"];
        args.extend(flags);
        let result = dir.json(&args, code);
        if code != 0 {
            return result["error"]["field"].clone();
        }
        let output: Value =
            serde_json::from_str(result["outputs"]["result"].as_str().unwrap()).unwrap();
        output[1]["model"].clone()
    };
    assert_eq!(run("auto", &[], 0), "auto");
    assert_eq!(run("offline", &["--model", "local"], 0), "local");
    assert_eq!(run("auto", &["--model", "123"], 2), "params.model");
    assert_eq!(run("auto", &["--strict", "other"], 2), "params.strict");
    store
        .save_preset(
            &store.get(ID).unwrap(),
            "inspect",
            "local",
            &json!({"model":"custom"}),
        )
        .unwrap();
    assert_eq!(run("offline", &["--preset", "local"], 0), "custom");
}

#[test]
fn localized_filters_and_option_ids_leave_cli_values_unchanged() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    fs::write(
        dir.source().join("manifest.yaml"),
        format!("{MANIFEST}defaultLocale: en\nlocales: {{fr: fr.yaml}}\n"),
    )
    .unwrap();
    fs::write(
        dir.source().join("inspect.yaml"),
        r#"
name: Inspect
entry: app.mjs
params:
  mode: {type: string, required: true, options: [{id: detectLanguage, value: smart}]}
  dest:
    type: file
    mode: save
    filters:
      - {id: texts, name: Text, extensions: [txt, md]}
      - {id: captions, name: Captions, extensions: [srt]}
outputs:
  result: {type: string}
"#,
    )
    .unwrap();
    fs::write(
        dir.source().join("fr.yaml"),
        r#"
apps:
  inspect:
    params:
      mode: {options: {detectLanguage: Automatique}}
      dest: {filters: {captions: {name: Sous-titres}, texts: {name: Texte}}}
"#,
    )
    .unwrap();
    store.set_preference("locale", json!("fr")).unwrap();
    dir.install();
    let spec = dir.json(&["describe", APP, "--json"], 0);
    assert_eq!(spec["app"]["params"]["dest"]["filters"][0]["name"], "Texte");
    for invalid in ["detectLanguage", "Automatique"] {
        let error = dir.json(&["run", APP, "--mode", invalid, "--json"], 2);
        assert_eq!(error["error"]["field"], "params.mode");
    }
    for (path, expected) in [("out", "out.txt"), ("out.SRT", "out.SRT")] {
        let out = dir.json(
            &["run", APP, "--mode", "smart", "--dest", path, "--json"],
            0,
        );
        let actual: Value =
            serde_json::from_str(out["outputs"]["result"].as_str().unwrap()).unwrap();
        assert_eq!(actual[1]["mode"], "smart");
        assert!(Path::new(actual[1]["dest"].as_str().unwrap()).ends_with(expected));
    }
}

#[test]
fn missing_programs_point_to_package_settings_before_running_or_querying() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    let manifest = MANIFEST
        .replace(
            "settings:",
            r#"programs:
  sampletool: {setting: binary}
  mocubieMissingProbe: {siblingOf: sampletool}
  mocubieOptionalTool: {optional: true}
settings:"#,
        )
        .replace("  fields:", "  fields:\n    binary: {type: file}");
    fs::write(dir.source().join("manifest.yaml"), manifest).unwrap();
    fs::write(dir.source().join("inspect.yaml"), ENTRY.replace(
        "usesSettings: [label, token]",
        "usesSettings: [binary]\nusesPrograms: [mocubieOptionalTool, sampletool, mocubieMissingProbe]",
    )).unwrap();
    dir.install();
    let pkg = store.get(ID).unwrap();
    let check = |program: &str| {
        for mut args in [vec!["run", APP], vec!["options", APP, "choice"]] {
            args.extend(["--text", "hello", "--json"]);
            let result = dir.json(&args, 3);
            assert!(result["runId"].is_null());
            assert_eq!(result["error"]["code"], "missing_program");
            assert_eq!(
                result["error"]["details"],
                json!({"program":program,"setting":"binary"})
            );
        }
    };
    check("sampletool");
    let configured = dir.0.join("example-local-executable");
    fs::write(&configured, "never execute this").unwrap();
    store
        .save_settings(&pkg, &json!({"binary":configured}))
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        check("sampletool");
        fs::set_permissions(&configured, fs::Permissions::from_mode(0o700)).unwrap();
    }
    check("mocubieMissingProbe");
    fs::remove_file(configured).unwrap();
    check("sampletool");
    assert!(store.history().unwrap().is_empty());
}

#[test]
fn development_environment_commands_are_explicit_and_do_not_mix_modes() {
    let dir = Library::new();
    let env = |flag: &str, code| dir.json(&["dev", "source", flag, "--json"], code);
    let first = env("--status", 0);
    assert_eq!(first["mode"], "managed");
    assert_eq!(first["status"], "missing");
    assert!(dir.store().active_development().unwrap().is_empty());
    if dir.store().detected("node").is_err() {
        return;
    }
    assert_eq!(env("--local", 0)["mode"], "local");
    assert_eq!(env("--status", 0)["status"], "ready");
    env("--rebuild", 3);
    env("--update", 3);
    let modules = dir.source().join("node_modules");
    fs::rename(&modules, dir.source().join("saved")).unwrap();
    let missing = env("--status", 0);
    assert_eq!(missing["mode"], "local");
    assert_eq!(missing["status"], "missing");
    assert_eq!(env("--managed", 0)["mode"], "managed");
    assert_eq!(env("--rebuild", 0)["status"], "ready");
    assert_eq!(env("--update", 0)["status"], "ready");
    assert_eq!(
        fs::read_to_string(dir.source().join("saved/ignored")).unwrap(),
        "unused"
    );
    assert!(!modules.exists());
    assert!(dir.store().active_development().unwrap().is_empty());
}

#[test]
fn development_cli_checks_the_selected_copy_without_running_or_recording_it() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    dir.install();
    let src = dir.source();
    fs::write(
        src.join("inspect.yaml"),
        ENTRY.replace("name: Inspect", "name: Draft"),
    )
    .unwrap();
    fs::write(
        src.join("options.mjs"),
        "export function main(c){return [{value:'draft',label:c.inputs.text}]}",
    )
    .unwrap();
    fs::write(
        src.join("app.mjs"),
        r#"
import {writeFileSync} from 'node:fs';
export function main(c) {
    writeFileSync('entered', c.inputs.text);
    return { result: c.params.choice };
}
"#,
    )
    .unwrap();
    let dev = dir.json(&["describe", APP, "--dev", "source", "--json"], 0);
    assert_eq!(dev["app"]["name"], "Draft");
    let installed = dir.json(&["describe", APP, "--json"], 0);
    assert_eq!(installed["app"]["name"], "Inspect");
    assert_eq!(installed["development"], false);

    let check = [
        "run",
        APP,
        "--dev",
        "source",
        "--text",
        "abc",
        "--dry-run",
        "--json",
    ];
    let missing = dir.json(&check, 3);
    assert_eq!(missing["error"]["details"]["needsPreparation"], true);
    let options = dir.json(
        &[
            "options",
            APP,
            "choice",
            "--dev",
            "source",
            "--text",
            "abc",
            "--prepare",
            "--json",
        ],
        0,
    );
    assert_eq!(options, json!([{"value":"draft","label":"abc"}]));
    let checked = dir.json(&check, 0);
    assert_eq!(checked["status"], "success");
    assert_eq!(checked["dryRun"], true);
    assert_eq!(checked["development"], true);
    assert_eq!(checked.get("runId"), Some(&Value::Null));
    for fields in [&["--limit", "4"][..], &["--choice", "first"]] {
        let invalid = dir.json(&[&check[..], fields].concat(), 2);
        assert!(invalid["runId"].is_null());
    }
    let invalid = dir.json(
        &[
            "run",
            APP,
            "--dev",
            "source",
            "--dry-run",
            "--text",
            "bad",
            "--json",
        ],
        2,
    );
    assert_eq!(invalid["error"]["field"], "inputs.text");
    assert_eq!(invalid["error"]["message"], "Bad text");
    assert!(!src.join("entered").exists());
    assert_eq!(dir.json(&["history", "--json"], 0), json!([]));

    let draft = dir.json(
        &["run", APP, "--dev", "source", "--text", "abc", "--json"],
        0,
    );
    assert_eq!(draft["outputs"]["result"], "draft");
    assert_eq!(fs::read_to_string(src.join("entered")).unwrap(), "abc");
    let regular = dir.json(&["run", APP, "--text", "abc", "--json"], 0);
    let result: Value =
        serde_json::from_str(regular["outputs"]["result"].as_str().unwrap()).unwrap();
    assert_eq!(result[1]["choice"], "first");
    assert!(store.active_development().unwrap().is_empty());
    let history = dir.json(&["history", "--json"], 0);
    assert_eq!(history.as_array().unwrap().len(), 2);
    assert_eq!(history[0]["runId"], regular["runId"]);
    assert_eq!(history[0]["development"], false);
    assert_eq!(history[1]["runId"], draft["runId"]);
    assert_eq!(history[1]["development"], true);
    assert_eq!(
        dir.json(&["history", "--limit", "1", "--json"], 0),
        json!([history[0]])
    );
}

#[test]
fn dev_changes_do_not_replace_installed_apps() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    dir.install();
    let installed = store.get(ID).unwrap();
    assert!(!installed.root.join(".env").exists() && !installed.root.join("node_modules").exists());
    let dev = store.dev(&dir.source()).unwrap();
    let request = json!({"inputs":{"text":"private-input"},"params":{"enabled":true,"force":true}});
    store
        .save_settings(&installed, &json!({"label":"installed"}))
        .unwrap();
    store
        .save_settings(&dev, &json!({"label":"working"}))
        .unwrap();
    store
        .save_preset(&installed, "inspect", "active", &request["params"])
        .unwrap();
    let run = |pkg| {
        store.run(
            pkg,
            "inspect",
            &request,
            Some("s1"),
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        )
    };
    let first = run(&dev);
    assert!(
        first["outputs"]["result"]
            .as_str()
            .unwrap()
            .contains("working")
    );
    fs::write(
        dir.source().join("app.mjs"),
        "export function main(){return {result:'edited'}}",
    )
    .unwrap();
    let second = run(&dev);
    assert_eq!(second["outputs"]["result"], "edited");
    assert_ne!(first["runId"], second["runId"]);
    assert!(
        run(&installed)["outputs"]["result"]
            .as_str()
            .unwrap()
            .contains("installed")
    );
    assert_eq!(
        store.app_state(&dev, "inspect").unwrap()["presets"],
        json!({})
    );
    let state = store.app_state(&installed, "inspect").unwrap();
    assert_eq!(state["memory"]["enabled"], true);
    assert!(state["memory"].get("force").is_none());
    assert_eq!(state["presets"]["active"], json!({"enabled":true}));
    store
        .rename_preset(&installed, "inspect", "active", "selected")
        .unwrap();
    assert!(
        store
            .rename_preset(&installed, "inspect", "selected", "selected")
            .is_err()
    );
    store
        .rename_preset(&installed, "inspect", "selected", "active")
        .unwrap();
    let from_cli = dir.json(
        &[
            "run",
            APP,
            "--text",
            "test",
            "--preset",
            "active",
            "--no-enabled",
            "--json",
        ],
        0,
    );
    let got: Value = serde_json::from_str(from_cli["outputs"]["result"].as_str().unwrap()).unwrap();
    assert_eq!(got[1]["enabled"], false);
    assert_eq!(store.app_state(&installed, "inspect").unwrap(), state);
    let command = store.run(
        &dev,
        "command:info",
        &json!({}),
        None,
        false,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert_eq!(command["outputs"]["name"], "info");
    assert!(
        !json!(store.history().unwrap())
            .to_string()
            .contains("private-input")
    );
    store.clear_history().unwrap();
    store.set_preference("history", json!(false)).unwrap();
    run(&installed);
    assert!(store.history().unwrap().is_empty());
    store.uninstall(ID).unwrap();
    assert!(store.list().unwrap().is_empty());
    assert!(dev.root.exists());
    assert!(!installed.root.exists());
    let archive = pack(&dir.source(), &dir.0).unwrap();
    let fresh = store
        .install(Path::new(archive["path"].as_str().unwrap()))
        .unwrap();
    assert_eq!(store.settings(&fresh).unwrap()["label"], "installed");
    assert_eq!(
        store.app_state(&fresh, "inspect").unwrap()["presets"],
        state["presets"]
    );
}

#[cfg(windows)]
#[test]
fn protected_credentials_are_not_logged() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    dir.install();
    let pkg = store.get(ID).unwrap();
    let secret = "sensitive-test-token";
    store.save_settings(&pkg, &json!({"token":secret})).unwrap();
    store
        .save_settings(&pkg, &json!({"label":"update"}))
        .unwrap();
    let out = dir.invoke(&["run", APP, "--text", "sample", "--json"], 0);
    assert!(!String::from_utf8_lossy(&out.stdout).contains(secret));
    assert!(String::from_utf8_lossy(&out.stderr).contains("[redacted]"));
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let disk = store
        .read_run_log(result["runId"].as_str().unwrap())
        .unwrap();
    assert!(disk.contains("[redacted]") && !disk.contains(secret));
    assert!(store.settings(&pkg).unwrap().get("token").is_none());
    let data = store.data.join(".mocubie");
    for path in [data.join(ID).join("state.json"), data.join("history.json")] {
        assert!(!fs::read_to_string(path).unwrap().contains(secret));
    }
}

#[test]
fn concurrent_runs_pin_the_package_and_cancel_independently() {
    use std::sync::{atomic::Ordering, mpsc};
    use std::time::Duration;
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    fs::write(dir.source().join("inspect.yaml"),"name: Concurrent\nentry: app.mjs\nparams:\n  wait: {type: boolean, default: false}\noutputs:\n  result: {type: string}\n").unwrap();
    fs::write(
        dir.source().join("app.mjs"),
        r#"
        export async function main(ctx){
            ctx.progress({message:"active"});
            while (ctx.params.wait && !ctx.cancelled) await new Promise(r=>setTimeout(r,10));
            return {result:ctx.runId};
        }
    "#,
    )
    .unwrap();
    dir.install();
    let pkg = store.get(ID).unwrap();
    let cancel = AtomicBool::new(false);
    let (send, recv) = mpsc::channel();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            store.run(
                &pkg,
                "inspect",
                &json!({"params":{"wait":true}}),
                Some("one"),
                false,
                &cancel,
                &mut |e| {
                    if e["type"] == "progress" {
                        send.send(()).unwrap();
                    }
                },
            )
        });
        let ready = recv.recv_timeout(Duration::from_secs(10));
        let blocked = store.uninstall(ID);
        let second = dir.command(&["run", APP, "--json"]).output();
        cancel.store(true, Ordering::Release);
        let first = first.join().unwrap();
        ready.unwrap();
        assert!(blocked.is_err());
        let second: Value = serde_json::from_slice(&second.unwrap().stdout).unwrap();
        assert_eq!(first["status"], "cancelled");
        assert_eq!(second["status"], "success");
        assert_ne!(first["runId"], second["runId"]);
    });
    assert_eq!(store.history().unwrap().len(), 2);
    store.uninstall(ID).unwrap();
}

#[test]
fn checked_uninstall_retains_user_data_until_explicit_purge() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    let archive = pack(&dir.source(), &dir.0).unwrap();
    let zip = Path::new(archive["path"].as_str().unwrap());
    let installed = store.install(zip).unwrap();
    store.set_preference("pins", json!([APP])).unwrap();
    let preset = json!({"enabled": true});
    store
        .save_preset(&installed, "inspect", "draft", &preset)
        .unwrap();

    store.uninstall_checked(&installed).unwrap();
    assert!(store.list().unwrap().is_empty());
    let reinstalled = store.install(zip).unwrap();
    // A pending decision for an older installation must not affect its replacement.
    assert!(store.purge_checked(&installed).is_err());
    assert_eq!(store.preferences().unwrap()["pins"], json!([APP]));
    assert_eq!(
        store
            .preset(&reinstalled, "inspect", Some("draft"))
            .unwrap(),
        preset
    );

    store.purge_checked(&reinstalled).unwrap();
    assert!(store.list().unwrap().is_empty());
    assert_eq!(store.preferences().unwrap()["pins"], json!([]));
    let clean = store.install(zip).unwrap();
    assert!(store.preset(&clean, "inspect", Some("draft")).is_err());
}

#[test]
fn unavailable_packages_can_be_uninstalled_and_purged_without_the_original_zip() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    let archive = pack(&dir.source(), &dir.0).unwrap();
    let zip = Path::new(archive["path"].as_str().unwrap());
    let original = fs::read(zip).unwrap();
    let installed = store.install(zip).unwrap();
    let preset = json!({"enabled": true});
    store
        .save_preset(&installed, "inspect", "draft", &preset)
        .unwrap();
    store.set_preference("pins", json!([APP])).unwrap();

    fs::remove_file(zip).unwrap();
    fs::write(
        installed.root.join("manifest.yaml"),
        MANIFEST.replace("^0.1.0", "^99.0.0"),
    )
    .unwrap();
    let (usable, broken) = store.library_packages().unwrap();
    assert!(usable.is_empty());
    assert_eq!(broken.len(), 1);
    assert_eq!(broken[0].id(), ID);
    store.uninstall_unavailable(&broken[0]).unwrap();
    assert!(!installed.root.parent().unwrap().exists());
    assert!(store.list().unwrap().is_empty());

    fs::write(zip, original).unwrap();
    let replacement = store.install(zip).unwrap();
    fs::remove_file(zip).unwrap();
    fs::remove_file(replacement.root.join("manifest.yaml")).unwrap();
    // Even another unavailable installation of the same version has a new slot.
    assert!(store.uninstall_unavailable(&broken[0]).is_err());
    assert!(store.purge_unavailable(&broken[0]).is_err());
    assert_eq!(store.preferences().unwrap()["pins"], json!([APP]));
    assert_eq!(
        store.app_state(&replacement, "inspect").unwrap()["presets"]["draft"],
        preset
    );

    let (_, current) = store.library_packages().unwrap();
    assert_eq!(current.len(), 1);
    store.purge_unavailable(&current[0]).unwrap();
    assert!(!replacement.root.parent().unwrap().exists());
    assert!(store.list().unwrap().is_empty());
    assert_eq!(store.preferences().unwrap()["pins"], json!([]));
    assert_eq!(
        store.app_state(&replacement, "inspect").unwrap()["presets"],
        json!({})
    );
    assert_eq!(
        fs::read_to_string(dir.source().join("app.mjs")).unwrap(),
        SCRIPT
    );
}

#[test]
fn local_upgrade_preview_binds_archive_and_revalidates_presets() {
    let dir = Library::new();
    let store = dir.store();
    if store.detected("node").is_err() {
        return;
    }
    dir.install();
    let pkg = store.get(ID).unwrap();
    store
        .save_preset(&pkg, "inspect", "draft", &json!({"enabled":true,"extra":1}))
        .unwrap();
    assert_eq!(dir.json(&["groups", ID, "--json"], 0)["groups"], json!([]));
    fs::write(
        dir.source().join("manifest.yaml"),
        MANIFEST.replace("version: \"1.0.0\"", "version: \"1.1.0\""),
    )
    .unwrap();
    fs::write(
        dir.source().join("inspect.yaml"),
        ENTRY.replace("min: 0, when:", "min: 2, when:"),
    )
    .unwrap();
    let packed = dir.json(&["pack", "source", "--json"], 0);
    let path = packed["path"].as_str().unwrap();
    let stale = dir.json(&["upgrade", path, "--preview", "--json"], 0);
    assert_eq!(stale["from"], "1.0.0");
    assert_eq!(stale["to"], "1.1.0");
    fs::write(
        dir.source().join("app.mjs"),
        format!("{SCRIPT}\n// change\n"),
    )
    .unwrap();
    dir.json(&["pack", "source", "--json"], 0);
    dir.json(
        &[
            "upgrade",
            path,
            "--confirm",
            stale["token"].as_str().unwrap(),
            "--json",
        ],
        3,
    );
    assert_eq!(store.get(ID).unwrap().root, pkg.root);
    let current = dir.json(&["upgrade", path, "--preview", "--json"], 0);
    let report = dir.json(
        &[
            "upgrade",
            path,
            "--confirm",
            current["token"].as_str().unwrap(),
            "--json",
        ],
        0,
    );
    assert_eq!(report["version"], "1.1.0");
    dir.json(&["upgrade", path, "--json"], 3);
    let args = ["run", APP, "--text", "test", "--preset", "draft", "--json"];
    assert_eq!(dir.json(&args, 2)["error"]["field"], "params.extra");
    let mut fixed = args.to_vec();
    fixed.extend(["--extra", "2"]);
    assert_eq!(dir.json(&fixed, 0)["status"], "success");
    let new_pkg = store.get(ID).unwrap();
    assert_eq!(
        store.preset(&new_pkg, "inspect", Some("draft")).unwrap()["extra"],
        1
    );
}

#[test]
#[ignore = "Requires MOCUBIE_TEST_UV and uv-managed CPython 3.12"]
fn cli_preselection_switch_and_disable() {
    let dir = Library::new();
    let src = dir.source();
    fs::write(
        src.join("manifest.yaml"),
        r#"
manifest: 1
id: dev.example.notes
hostApi: "^0.1.0"
version: "1.0.0"
name: Local notes
runtime: { type: python, version: ">=3.12 <3.13" }
dependencies:
  base: { file: base.txt }
  cpu: { file: cpu.txt, optional: true, exclusive: backend, estimatedDownloadBytes: 4096 }
  gpu: { file: gpu.txt, optional: true, exclusive: backend }
apps:
  inspect:
    name: Inspect
    entry: test.py
    requires: [cpu]
    params:
      choice:
        type: string
        options: { provider: test.py, dependsOn: [] }
"#,
    )
    .unwrap();
    for name in ["base.txt", "cpu.txt", "gpu.txt"] {
        fs::write(src.join(name), "# Offline test\n").unwrap();
    }
    fs::write(src.join("test.py"), "def main(ctx): return {}\n").unwrap();
    let uv = std::env::var("MOCUBIE_TEST_UV").unwrap();
    dir.store().set_preference("uvPath", json!(uv)).unwrap();
    let packed = dir.json(&["pack", "source", "--json"], 0);
    dir.json(
        &[
            "install",
            packed["path"].as_str().unwrap(),
            "--group",
            "cpu",
            "--json",
        ],
        0,
    );
    let plan = dir.json(&["groups", ID, "enable", "gpu", "--preview", "--json"], 0);
    assert_eq!(plan["applied"], false);
    assert_eq!(plan["removes"], json!(["cpu"]));
    assert_eq!(plan["affectedApps"], json!(["inspect"]));
    dir.json(&["groups", ID, "enable", "gpu", "--json"], 2);
    dir.json(
        &[
            "groups",
            ID,
            "enable",
            "gpu",
            "--switch",
            "--confirm",
            "stale",
            "--json",
        ],
        3,
    );
    let report = dir.json(
        &[
            "groups",
            ID,
            "enable",
            "gpu",
            "--switch",
            "--confirm",
            plan["token"].as_str().unwrap(),
            "--json",
        ],
        0,
    );
    assert_eq!(report["applied"], true);
    assert_eq!(report["target"], json!(["base", "gpu"]));
    assert_eq!(
        dir.json(&["run", APP, "--prepare", "--json"], 3)["error"]["details"]["canPrepare"],
        false
    );
    dir.json(&["groups", ID, "disable", "base", "--json"], 3);
    assert_eq!(
        dir.json(&["groups", ID, "disable", "gpu", "--json"], 0)["target"],
        json!(["base"])
    );
    let query = dir.json(&["options", APP, "choice", "--json"], 3);
    let run = dir.json(&["run", APP, "--json"], 3);
    assert_eq!(query["error"]["code"], "missing_dependency", "{query}");
    assert_eq!(query["error"]["details"], run["error"]["details"]);
    assert_eq!(query["error"]["details"]["groups"], json!(["cpu"]));
    assert_eq!(query["error"]["details"]["canPrepare"], true);
    assert_eq!(query["error"]["details"]["estimatedDownloadBytes"], 4096);
}

#[cfg(windows)]
#[test]
#[ignore = "Requires local Node.js and npm with offline lifecycle scripts enabled"]
fn interrupted_npm_upgrade_keeps_old_environment_and_retries() {
    use std::{
        io::Read,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::Child,
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };

    const TIMEOUT: Duration = Duration::from_secs(20);
    const POLL: Duration = Duration::from_millis(30);
    struct Worker(Child);
    impl Drop for Worker {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    let dir = Library::new();
    let store = dir.store();
    let marker = dir.0.join("postinstall.pid");
    let cli = |args: &[&str], pause: bool| {
        let mut command = dir.command(args);
        command
            .stdout(Stdio::piped())
            .env("npm_config_offline", "true")
            .env("npm_config_ignore_scripts", "false")
            .env_remove("MOCUBIE_POSTINSTALL_PID");
        if pause {
            command.env("MOCUBIE_POSTINSTALL_PID", &marker);
        }
        Worker(command.spawn().unwrap())
    };
    let success = |args: &[&str]| {
        let mut worker = cli(args, false);
        let start = Instant::now();
        let status = loop {
            if let Some(status) = worker.0.try_wait().unwrap() {
                break status;
            }
            assert!(start.elapsed() < TIMEOUT, "CLI timed out: {args:?}");
            thread::sleep(POLL);
        };
        let mut out = String::new();
        worker
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert!(status.success(), "{args:?} failed: {out}");
        serde_json::from_str::<Value>(&out).unwrap()
    };

    // Generate a real managed dependency in each candidate. Neither the
    // installation nor the retry needs a registry or an existing npm cache.
    let src = dir.source();
    fs::write(
        src.join("app.mjs"),
        "import version from 'runtime-probe'; export function main(){ return {result:version}; }",
    )
    .unwrap();
    let archive = |version: &str| {
        let script = r#"node -e "const fs=require('fs'),p=process.env.MOCUBIE_POSTINSTALL_PID;fs.mkdirSync('node_modules/runtime-probe',{recursive:true});fs.writeFileSync('node_modules/runtime-probe/index.js','module.exports='+JSON.stringify(process.env.npm_package_version));if(p){fs.writeFileSync(p+'.tmp',String(process.pid));fs.renameSync(p+'.tmp',p);setTimeout(()=>process.exit(91),30000)}""#;
        fs::write(
            src.join("manifest.yaml"),
            MANIFEST.replace("version: \"1.0.0\"", &format!("version: \"{version}\"")),
        )
        .unwrap();
        fs::write(
            src.join("package.json"),
            json!({
                "name":"offline-upgrade", "version":version, "scripts":{"postinstall":script}
            })
            .to_string(),
        )
        .unwrap();
        pack(&src, &dir.0).unwrap()["path"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let run = ["run", APP, "--text", "sample", "--json"];
    let original = archive("1.0.0");
    success(&["install", &original, "--json"]);
    let previous = store.get(ID).unwrap();
    let binding = store.binding(&previous).unwrap();
    let current = store.packages.join(ID).join("current.json");
    let registration = fs::read(&current).unwrap();
    assert_eq!(success(&run)["outputs"]["result"], "1.0.0");

    let newer = archive("1.1.0");
    let upgrade = ["upgrade", &newer, "--json"];
    let mut owner = cli(&upgrade, true);
    let start = Instant::now();
    while !marker.exists() {
        assert!(
            owner.0.try_wait().unwrap().is_none(),
            "Upgrade exited before postinstall"
        );
        assert!(start.elapsed() < TIMEOUT, "postinstall did not start");
        thread::sleep(POLL);
    }
    let pid = fs::read_to_string(&marker).unwrap().parse::<u32>().unwrap();
    // SAFETY: This is a wait-only handle to the installer script. Keep it
    // open before stopping the CLI so process ID reuse cannot affect the test.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!handle.is_null(), "{}", std::io::Error::last_os_error());
    // SAFETY: OpenProcess transferred ownership of the non-null handle.
    let script = unsafe { OwnedHandle::from_raw_handle(handle) };
    owner.0.kill().unwrap();
    assert!(!owner.0.wait().unwrap().success());
    // SAFETY: The owned handle remains open for the entire bounded wait.
    assert_eq!(
        unsafe { WaitForSingleObject(script.as_raw_handle(), 5000) },
        WAIT_OBJECT_0
    );

    assert_eq!(fs::read(current).unwrap(), registration);
    let retained = dir.store().get(ID).unwrap();
    assert_eq!(retained.root, previous.root);
    assert_eq!(store.binding(&retained).unwrap(), binding);
    assert_eq!(success(&run)["outputs"]["result"], "1.0.0");
    assert_eq!(success(&upgrade)["version"], "1.1.0");
    let installed = store.get(ID).unwrap();
    assert_ne!(
        store.binding(&installed).unwrap()["generation"],
        binding["generation"]
    );
    assert!(!previous.root.exists());
    assert_eq!(success(&run)["outputs"]["result"], "1.1.0");
}
