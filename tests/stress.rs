//! Offline, opt-in CLI probes. Run with Node.js 22.15+ on PATH using
//! cargo test --test stress -- --ignored --nocapture --test-threads=1
use anyhow::{Context, Result, ensure};
use mocubie_core::{Store, diagnostics::LogSettings, pack};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const APP: &str = "dev.example.pressure/probe";
const MANIFEST: &str = r#"
manifest: 1
id: dev.example.pressure
name: Batch probe
version: "1.0.0"
hostApi: "^0.1.0"
runtime: {type: nodejs, version: ">=22.15.0"}
apps:
  probe:
    name: Probe
    entry: probe.mjs
    timeoutSeconds: 30
    inputs:
      mode: {type: string, required: true}
    outputs:
      report: {type: string, required: false}
      files: {type: file, multiple: true, required: false}
"#;
const SCRIPT: &str = r#"
import { setTimeout as sleep } from 'node:timers/promises';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
export async function main(ctx) {
    const mode = ctx.inputs.mode;
    ctx.log("begin " + mode);
    if (mode === "flood") {
        ctx.log("Authorization: Bearer fixture-credential");
        ctx.log("omitted-fixture" + "x".repeat(70 * 1024));
        await new Promise(done =>
            process.stderr.write("binary-fixture" + "y".repeat(256 * 1024) + "\n", done));
        // Send enough data to cross the reader's line cap, but stay below one
        // 4 MiB segment so we can account for every line and every omission.
        const padding = "p".repeat(224);
        for (let i = 0; i < 12000; i++) ctx.log("row-" + i + " " + padding);
        for (let i = 0; i < 64; i++) ctx.append("report", "q".repeat(65536));
    } else {
        const parent = process.ppid;
        if (mode === "hold") {
            const file = join(ctx.paths.data, "early.txt");
            writeFileSync(file, "fixture data");
            ctx.append("files", [file]);
            ctx.output("files", [file]);
        }
        const count = mode === "probe" ? 1 : 10000;
        for (let i = 1; i <= count; i++) {
            const id = String(i);
            ctx.item({id, status: "running", label: "entry " + id});
            const failed = i % 500 === 0;
            const status = failed ? "failed" : i % 100 === 0 ? "skipped" : "success";
            ctx.item({id, status, message: failed ? "token=fixture-credential" : ""});
            if (failed && mode === "stop") break;
            if (mode === "hold" && i === 2000) {
                ctx.progress({message: "holding"});
                const deadline = Date.now() + 20000;
                while (Date.now() < deadline && process.ppid === parent) await sleep(25);
                throw Error("Owner left or timed out");
            }
        }
    }
    ctx.summary({nodePeakKiB: process.resourceUsage().maxRSS});
}
"#;

struct Sandbox {
    root: PathBuf,
    store: Store,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        if self.root.parent() == Some(target.as_path())
            && self
                .root
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("stress-"))
            && self
                .root
                .canonicalize()
                .ok()
                .zip(target.canonicalize().ok())
                .is_some_and(|(root, base)| root.parent() == Some(base.as_path()))
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

impl Sandbox {
    fn new(block_logs: bool) -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "stress-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name);
        fs::create_dir(&root)?;
        let store = Store::new(root.join("store"))?;
        let env = Self { root, store };
        if block_logs {
            fs::create_dir(env.store.anchor())?;
            fs::write(env.store.log_dir(), b"reserved")?;
        }
        let source = env.root.join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("manifest.yaml"), MANIFEST)?;
        fs::write(source.join("probe.mjs"), SCRIPT)?;
        let archive = pack(&source, &env.root)?;
        env.store
            .install(Path::new(archive["path"].as_str().unwrap()))?;
        Ok(env)
    }

    fn spawn(&self, mode: &str) -> Result<Worker> {
        let output = File::create(self.root.join("output"))?;
        let stderr = File::create(self.root.join("diagnostics"))?;
        let format = if mode == "hold" { "--jsonl" } else { "--json" };
        let child = Command::new(env!("CARGO_BIN_EXE_mocubie"))
            .env("MOCUBIE_HOME", self.store.anchor())
            .env("npm_config_offline", "true")
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(stderr)
            .args(["run", APP, "--mode", mode, format])
            .spawn()?;
        eprintln!("{mode} CLI pid={}", child.id());
        Ok(Worker(child))
    }

    fn run(&self, mode: &str, code: i32) -> Result<Value> {
        let started = Instant::now();
        let mut job = self.spawn(mode)?;
        let status = loop {
            if let Some(status) = job.0.try_wait()? {
                break status;
            }
            ensure!(
                started.elapsed() < Duration::from_secs(40),
                "{mode} timed out"
            );
            thread::sleep(Duration::from_millis(10));
        };
        let elapsed = started.elapsed();
        let stdout = fs::read(self.root.join("output"))?;
        let result: Value = serde_json::from_slice(&stdout).context("Expected JSON result")?;
        eprintln!(
            "{mode}: elapsed={elapsed:?} stdout={} B nodePeakKiB={}",
            stdout.len(),
            result["summary"]["nodePeakKiB"]
        );
        ensure!(
            status.code() == Some(code),
            "{mode} {status} {}",
            result["error"]
        );
        Ok(result)
    }
}

#[test]
#[ignore = "10,000 batch items, abrupt owner exit and restart"]
fn interrupted_batch_releases_slot_and_stop_and_continue_preserve_counts() -> Result<()> {
    let env = Sandbox::new(false)?;
    env.store.set_queue_limits(Some(1), Some(1))?;
    let mut job = env.spawn("hold")?;
    // Wait for a host-observed progress event, not for a guessed runtime.
    let start = Instant::now();
    let path = env.root.join("output");
    loop {
        ensure!(job.0.try_wait()?.is_none(), "hold task exited early");
        if fs::read_to_string(&path)?.contains(r#""message":"holding""#) {
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "did not reach 2,000 items"
        );
        thread::sleep(Duration::from_millis(20));
    }
    job.0.kill()?;
    job.0.wait()?;
    assert!(fs::read_dir(&env.store.temp)?.next().is_some());
    let events = fs::read_to_string(path)?;
    assert_eq!(events.matches(r#""type":"item""#).count(), 4_000);
    assert_eq!(env.store.recover_interrupted()?, 1);
    assert!(fs::read_dir(&env.store.temp)?.next().is_none());
    assert_eq!(env.store.recover_interrupted()?, 0);
    let history = env.store.history()?;
    assert_eq!(history[0]["status"], "interrupted");
    let log = env
        .store
        .read_run_log(history[0]["runId"].as_str().unwrap())?;
    // A sudden exit may lose the tail of the asynchronous queue. Earlier
    // completions and output events must survive without a terminal result.
    assert_eq!(log.matches("early.txt").count(), 1);
    assert!(log.contains("item success: entry 1\n"));
    assert!(log.contains("item skipped: entry 100\n"));
    assert!(log.contains("item failed: entry 500 · [redacted]"));
    assert!(!log.contains("fixture-credential") && !log.contains("holding"));
    assert_eq!(
        log.matches("[warning] interrupted phase=running").count(),
        1
    );
    assert!(!log.contains("duration_ms="));
    assert_eq!(env.store.queue_status()?["running"], 0);
    for (mode, count) in [("stop", 500), ("continue", 10_000)] {
        let result = env.run(mode, 4)?;
        assert_eq!(result["status"], "partial");
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), count);
        assert_eq!(items[count - 1]["label"], format!("entry {count}"));
        assert_eq!(result["summary"]["total"], count);
        assert_eq!(result["summary"]["failed"], count / 500);
        assert_eq!(result["summary"]["skipped"], count / 100 - count / 500);
        assert_eq!(result["summary"]["succeeded"], count - count / 100);
        let saved = env.store.read_run_log(result["runId"].as_str().unwrap())?;
        assert!(!saved.contains("fixture-credential"));
        assert!(saved.contains("[redacted]") && saved.contains("partial duration_ms="));
    }
    let history = env.store.history()?;
    assert_eq!(history.len(), 3);
    assert_eq!(history[0]["summary"]["total"], 10_000);
    assert!(!json!(history).to_string().contains("fixture-credential"));
    Ok(())
}

#[test]
#[ignore = "diagnostic flood and large streamed result under a bounded quota"]
fn log_pressure_keeps_all_entries_within_budget_and_the_complete_result() -> Result<()> {
    let env = Sandbox::new(false)?;
    let settings = LogSettings {
        max_mib: 16,
        ..LogSettings::default()
    };
    env.store.set_log_settings(&settings)?;
    // Fill only an isolated 16 MiB policy quota, never the actual volume.
    let old = env.store.log_dir().join("operations");
    for i in 0..4 {
        let file = File::create_new(old.join(format!("00000000-0000-4000-8000-{i:012}.log")))?;
        file.set_len(4 * 1024 * 1024)?;
        file.set_modified(SystemTime::now() - Duration::from_secs(60))?;
    }
    let result = env.run("flood", 0)?;
    assert_eq!(
        result["outputs"]["report"].as_str().unwrap().len(),
        4 * 1024 * 1024
    );
    let id = result["runId"].as_str().unwrap();
    let saved = env.store.read_run_log(id)?;
    assert!(saved.contains("success duration_ms="));
    let raw = fs::read_dir(env.store.log_dir().join("runs"))?
        .flatten()
        .map(|entry| entry.path().join(format!("{id}.log")))
        .find(|path| path.is_file())
        .context("Missing saved run log")?;
    let body = fs::read_to_string(raw)?;
    let written = body.matches("[info] row-").count();
    eprintln!(
        "flood: written={written} bytes={} tail={}",
        body.len(),
        saved.lines().count()
    );
    // Even a reader stalled for the entire burst can retain these messages
    // in the 8 MiB queue. Only the view should truncate them.
    assert_eq!(written, 12_000);
    assert!(!body.contains("entries omitted due to writer backlog"));
    assert!(body.contains("[redacted]") && !body.contains("fixture-credential"));
    assert!(body.contains("oversized log entry omitted") && !body.contains("omitted-fixture"));
    assert!(
        body.contains("Skipped diagnostic line over 64 KiB") && !body.contains("binary-fixture")
    );
    assert_eq!(saved.lines().count(), 10_001);
    assert!(saved.starts_with("... [truncated]"));
    assert!(!saved.contains("[info] row-0 ") && saved.contains("[info] row-11999 "));
    env.store.set_log_settings(&settings)?;
    assert!(env.store.log_usage()?.bytes <= 16 * 1024 * 1024);
    assert_eq!(env.store.read_run_log(id)?, saved);
    Ok(())
}

#[test]
#[ignore = "CLI with an unwritable diagnostics path"]
fn unavailable_logs_do_not_prevent_execution_history_or_later_logging() -> Result<()> {
    let env = Sandbox::new(true)?;
    let result = env.run("probe", 0)?;
    assert_eq!(result["status"], "success");
    assert!(
        env.store
            .read_run_log(result["runId"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(fs::read(env.store.log_dir())?, b"reserved");
    assert_eq!(env.store.history()?[0]["runId"], result["runId"]);
    fs::remove_file(env.store.log_dir())?;
    let next = env.run("probe", 0)?;
    assert!(
        env.store
            .read_run_log(next["runId"].as_str().unwrap())?
            .contains("begin probe")
    );
    assert_eq!(env.store.history()?.len(), 2);
    Ok(())
}
