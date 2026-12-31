//! Public CLI and desktop-style Core runs must share admission, cancellation
//! and history. The disposable Node app only needs the standard library.
use mocubie_core::{Package, Store, pack};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ID: &str = "dev.example.scheduler";
const APP: &str = "dev.example.scheduler/probe";
const TIMEOUT: Duration = Duration::from_secs(12);
const POLL: Duration = Duration::from_millis(20);
const MANIFEST: &str = r#"
manifest: 1
id: dev.example.scheduler
name: Scheduling probe
version: "1.0.0"
hostApi: "^0.1.0"
runtime: { type: nodejs, version: ">=22" }
apps:
  probe:
    name: Probe
    entry: probe.mjs
    resources: { gpu: { field: params.device, in: [auto, cuda] } }
    inputs:
      label: { type: string, required: true }
    params:
      device: { type: string, required: true, options: [{id: cpu, value: cpu}, {id: auto, value: auto}, {id: cuda, value: cuda}] }
      hold: { type: boolean, default: false }
    outputs:
      device: { type: string }
"#;

const SCRIPT: &str = r#"
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
export async function main(ctx) {
    const base = join(ctx.paths.data, ctx.inputs.label);
    const parent = process.ppid;
    const deadline = Date.now() + 30000;
    writeFileSync(base + ".started", ctx.runId, { flag: "wx" });
    while (ctx.params.hold && !existsSync(base + ".release")) {
        if (ctx.cancelled || process.ppid !== parent || Date.now() >= deadline) {
            throw Error("Holder interrupted");
        }
        await delay(25);
    }
    return { device: ctx.params.device };
}
"#;

struct Sandbox {
    root: PathBuf,
    store: Store,
    package: Package,
}
impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "queue-test-{}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        fs::create_dir(&root).unwrap();
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("manifest.yaml"), MANIFEST).unwrap();
        fs::write(source.join("probe.mjs"), SCRIPT).unwrap();
        let store = Store::new(root.join("store")).unwrap();
        let archive = pack(&source, &root).unwrap();
        let package = store
            .install(Path::new(archive["path"].as_str().unwrap()))
            .unwrap();
        store.set_queue_limits(Some(2), Some(1)).unwrap();
        Self {
            root,
            store,
            package,
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.store.data.join(ID).join(name)
    }
    fn spawn(&self, args: &[&str]) -> Worker {
        let child = Command::new(env!("CARGO_BIN_EXE_mocubie"))
            .env("MOCUBIE_HOME", self.store.anchor())
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args(args)
            .arg("--json")
            .spawn()
            .unwrap();
        Worker(child)
    }
    fn cli(&self, args: &[&str]) -> Value {
        self.spawn(args).finish(0)
    }
    fn holder(&self) -> Worker {
        let mut process = self.spawn(&[
            "run", APP, "--label", "holder", "--device", "auto", "--hold",
        ]);
        let start = Instant::now();
        while !self.path("holder.started").exists() {
            if process.0.try_wait().unwrap().is_some() {
                panic!("holder exited before release: {:?}", process.finish(0));
            }
            assert!(start.elapsed() < TIMEOUT, "holder did not start");
            thread::sleep(POLL);
        }
        process
    }

    fn submit(&self, label: &str, device: &str) -> Run {
        let store = self.store.clone();
        let package = self.package.clone();
        let request = json!({"inputs":{"label":label},"params":{"device":device}});
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, events) = mpsc::channel();
        let handle = thread::spawn(move || {
            let result = store.run(
                &package,
                "probe",
                &request,
                Some("test-session"),
                false,
                &flag,
                &mut |event| {
                    if event["type"] == "queue" {
                        let _ = tx.send(event);
                    }
                },
            );
            let _ = tx.send(result);
        });
        Run {
            cancel,
            events,
            handle: Some(handle),
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Worker(Child);
impl Worker {
    fn finish(mut self, code: i32) -> Value {
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                break status;
            }
            assert!(start.elapsed() < TIMEOUT, "CLI worker timed out");
            thread::sleep(POLL);
        };
        let mut stdout = String::new();
        let mut stderr = String::new();
        self.0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        self.0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert_eq!(status.code(), Some(code), "{stdout}\n{stderr}");
        serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("invalid response {e}: {stdout}\n{stderr}"))
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

struct Run {
    cancel: Arc<AtomicBool>,
    events: mpsc::Receiver<Value>,
    handle: Option<thread::JoinHandle<()>>,
}
impl Run {
    fn event(&self) -> Value {
        self.events
            .recv_timeout(TIMEOUT)
            .expect("Core event or result")
    }
    fn waiting(&self, reason: &str) -> Value {
        let event = self.event();
        assert_eq!(event["type"], "queue", "{event}");
        assert_eq!(event["state"], "waiting", "{event}");
        assert_eq!(event["reason"], reason);
        assert_eq!(event["position"], 1);
        assert_eq!(event["waitMs"], 0);
        event
    }
    fn admitted(self, queued: &Value) -> Value {
        let event = self.event();
        assert_eq!(event["state"], "running", "{event}");
        assert_eq!(event["position"], 0);
        assert_eq!(event["runId"], queued["runId"]);
        assert_eq!(event["gpu"], queued["gpu"]);
        let result = self.event();
        assert_eq!(result["status"], "success", "{result}");
        assert_eq!(result["runId"], queued["runId"]);
        assert_eq!(result["queueMs"], event["waitMs"]);
        assert!(result["queueMs"].as_u64().unwrap() > 0);
        result
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let start = Instant::now();
            while !handle.is_finished() && start.elapsed() < TIMEOUT {
                thread::sleep(POLL);
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

#[test]
fn invalid_cli_limits_do_not_partially_update_the_library() {
    let env = Sandbox::new();
    let before = env.store.queue_status().unwrap();
    for args in [
        &["queue", "--max-runs", "0"][..],
        &["queue", "--max-runs", "17"],
        &["queue", "--max-runs", "4", "--max-gpu", "0"],
        &["queue", "--max-gpu", "5"],
    ] {
        let error = env.spawn(args).finish(2);
        assert_eq!(error["error"]["code"], "invalid_request", "{error}");
        assert_eq!(env.store.queue_status().unwrap(), before);
    }
}

#[test]
fn cli_and_core_share_capacity_and_cancel_before_entry() {
    let env = Sandbox::new();
    let holder = env.holder();
    let gpu = env.submit("cancelled", "cuda");
    let queued = gpu.waiting("gpu");
    assert_eq!(queued["gpu"], true);
    let status = env.cli(&["queue"]);
    // The desktop keeps its own live form and only needs the CLI holder.
    let external = env.store.external_runs().unwrap();
    assert_eq!(external.len(), 1);
    assert_eq!(external[0].run_id, status["runs"][0]["runId"]);
    assert_eq!(external[0].app_id.as_deref(), Some(APP));
    assert!(external[0].gpu);
    assert_eq!(external[0].position, None);
    assert_eq!(
        status,
        json!({"maxConcurrentRuns":2,"maxGpuRuns":1,
        "running":1,"runningGpu":1,"waiting":1,"waitingGpu":1,
        "runs":[
            {"runId":fs::read_to_string(env.path("holder.started")).unwrap(),"state":"running","gpu":true},
            {"runId":queued["runId"],"state":"waiting","gpu":true}
        ]})
    );
    // A GPU-only block cannot consume the remaining general slot.
    let cpu = env.cli(&["run", APP, "--label", "bypass", "--device", "cpu"]);
    assert_eq!(cpu["gpu"], false);
    assert_eq!(cpu["queueMs"], 0);
    assert_eq!(cpu["outputs"]["device"], "cpu");
    assert!(!env.path("cancelled.started").exists());

    gpu.cancel.store(true, Ordering::Release);
    let cancelled = gpu.event();
    assert_eq!(cancelled["status"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["runId"], queued["runId"]);
    assert_eq!(cancelled["durationMs"], 0);
    assert!(cancelled["queueMs"].as_u64().unwrap() > 0);
    assert!(!env.path("cancelled.started").exists());
    let history = env.store.history().unwrap();
    let immediate = history.iter().find(|h| h["runId"] == cpu["runId"]).unwrap();
    assert_eq!(immediate["queueMs"], 0);
    let record = history
        .iter()
        .find(|h| h["runId"] == cancelled["runId"])
        .unwrap();
    assert_eq!(record["gpu"], true);
    for key in ["queueMs", "durationMs", "status"] {
        assert_eq!(record[key], cancelled[key]);
    }

    // Tightening limits does not interrupt running tasks. Increasing them
    // admits a waiter without resubmitting it or changing its run ID.
    assert_eq!(
        env.cli(&["queue", "--max-runs", "1"])["maxConcurrentRuns"],
        1
    );
    let cpu = env.submit("capacity", "cpu");
    let queued = cpu.waiting("capacity");
    assert_eq!(queued["gpu"], false);
    assert_eq!(env.store.queue_status().unwrap()["waitingGpu"], 0);
    assert!(!env.path("capacity.started").exists());
    env.cli(&["queue", "--max-runs", "2"]);
    assert_eq!(cpu.admitted(&queued)["gpu"], false);

    let gpu = env.submit("second", "cuda");
    let queued = gpu.waiting("gpu");
    env.cli(&["queue", "--max-gpu", "2"]);
    assert_eq!(gpu.admitted(&queued)["gpu"], true);
    env.store.set_queue_limits(None, Some(1)).unwrap();
    let status = env.store.queue_status().unwrap();
    assert_eq!(status["runningGpu"], 1);
    assert_eq!(status["waiting"], 0);
    assert_eq!(status["maxGpuRuns"], 1);
    fs::write(env.path("holder.release"), []).unwrap();
    let held = holder.finish(0);
    assert_eq!(held["gpu"], true);
    assert_eq!(held["outputs"]["device"], "auto");
    assert_eq!(env.cli(&["queue"])["running"], 0);
    assert!(!env.path("cancelled.started").exists());
}

#[test]
fn cli_cancels_other_processes_by_run_id_and_releases_gpu_capacity() {
    let env = Sandbox::new();
    let holder = env.holder();
    let waiting = env.spawn(&["run", APP, "--label", "waiting", "--device", "cuda"]);
    let start = Instant::now();
    let status = loop {
        let status = env.cli(&["queue"]);
        if status["waitingGpu"] == 1 {
            break status;
        }
        assert!(start.elapsed() < TIMEOUT, "CLI run never queued: {status}");
        thread::sleep(POLL);
    };
    let runs = status["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let active_id = runs[0]["runId"].as_str().unwrap();
    let waiting_id = runs[1]["runId"].as_str().unwrap();
    assert_ne!(active_id, waiting_id);
    assert_eq!(runs[0]["state"], "running");
    assert_eq!(runs[1]["state"], "waiting");
    let external = env.store.external_runs().unwrap();
    assert_eq!(external.len(), 2);
    assert_eq!(external[1].run_id, waiting_id);
    assert_eq!(external[1].position, Some(1));
    assert!(external[1].gpu);
    assert_eq!(
        active_id,
        fs::read_to_string(env.path("holder.started")).unwrap()
    );
    assert_eq!(env.cli(&["history"]), json!([]));

    let unknown = "00000000-0000-0000-0000-000000000000";
    let error = env.spawn(&["cancel", unknown]).finish(3);
    assert_eq!(error["error"]["code"], "unavailable", "{error}");
    assert_eq!(env.cli(&["queue"]), status);

    let cancel = |id: &str| {
        assert_eq!(
            env.cli(&["cancel", id]),
            json!({"runId":id,"requested":true})
        );
    };
    cancel(waiting_id);
    let cancelled = waiting.finish(130);
    assert_eq!(cancelled["runId"], waiting_id);
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["durationMs"], 0);
    assert!(!env.path("waiting.started").exists());
    assert_eq!(env.cli(&["queue"])["runs"], json!([runs[0]]));
    assert_eq!(
        env.cli(&["history", "--limit", "1"])[0]["runId"],
        waiting_id
    );

    // The next GPU job must be admitted by the cancellation alone.
    let next = env.submit("next", "cuda");
    let queued = next.waiting("gpu");
    cancel(active_id);
    let stopped = holder.finish(130);
    assert_eq!(stopped["runId"], active_id);
    assert_eq!(stopped["status"], "cancelled");
    let completed = next.admitted(&queued);
    let empty = env.cli(&["queue"]);
    assert!(env.store.external_runs().unwrap().is_empty());
    assert_eq!(empty["runs"], json!([]));
    for key in ["running", "runningGpu", "waiting", "waitingGpu"] {
        assert_eq!(empty[key], 0);
    }

    // A completed ID cannot be cancelled or create a second history entry.
    assert_eq!(
        env.spawn(&["cancel", active_id]).finish(3)["error"]["code"],
        "unavailable"
    );
    let history = env.cli(&["history"]);
    let records = history.as_array().unwrap();
    assert_eq!(records.len(), 3);
    for result in [cancelled, stopped, completed] {
        let row = records
            .iter()
            .find(|r| r["runId"] == result["runId"])
            .unwrap();
        assert_eq!(row["appId"], APP);
        for key in ["status", "gpu", "queueMs", "durationMs"] {
            assert_eq!(row[key], result[key]);
        }
    }
}

#[test]
fn abrupt_owner_exit_releases_gpu_to_waiting_core_run() {
    let env = Sandbox::new();
    let mut holder = env.holder();
    let job = env.submit("recovered", "auto");
    let queued = job.waiting("gpu");
    let run_id = fs::read_to_string(env.path("holder.started")).unwrap();
    // Both the active process and the live waiter own their markers.
    assert!(env.store.history().unwrap().is_empty());
    holder.0.kill().unwrap();
    assert!(!holder.0.wait().unwrap().success());
    assert_eq!(job.admitted(&queued)["outputs"]["device"], "auto");
    assert!(env.store.external_runs().unwrap().is_empty());
    assert!(
        !env.store
            .anchor()
            .join(format!(".queue/{run_id}.app"))
            .exists()
    );
    let history = env.store.history().unwrap();
    let row = history.iter().find(|row| row["runId"] == run_id).unwrap();
    assert_eq!(row["status"], "interrupted");
    let log = env.store.read_run_log(&run_id).unwrap();
    assert!(log.contains("queue running") && !log.contains("success duration_ms="));
    assert_eq!(
        log.matches("[warning] interrupted phase=running").count(),
        1
    );
    assert_eq!(row["phase"], "running");
    assert_eq!(row["appId"], APP);
    assert_eq!(row["gpu"], true);
    assert!(row["durationMs"].is_null());
    assert!(row["artifacts"].as_array().unwrap().is_empty());
    assert!(!row.to_string().contains("holder"));
    assert_eq!(env.store.history().unwrap().len(), 2);
    assert_eq!(env.store.recover_interrupted().unwrap(), 0);
    assert_eq!(env.store.read_run_log(&run_id).unwrap(), log);
    let status = env.cli(&["queue"]);
    for key in ["running", "runningGpu", "waiting", "waitingGpu"] {
        assert_eq!(status[key], 0);
    }
}
