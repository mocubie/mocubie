//! Cooperative admission for all app and command runs in a library. The
//! directory contains no request data. Ticket order is assigned under a short
//! cross-process lock. A separate OS lease lives until its host has exited.
use crate::{Store, state};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

// Register under the admission lock, before the first queue event can reach
// a form. A snapshot can then never mistake one of our own runs for a CLI run.
static LOCAL_TICKETS: Mutex<BTreeSet<uuid::Uuid>> = Mutex::new(BTreeSet::new());

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalRun {
    pub run_id: String,
    pub app_id: Option<String>,
    pub gpu: bool,
    /// One-based position among all waiters, or None once admitted.
    pub position: Option<usize>,
}

fn read_app_id(path: &Path) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 {
        return None;
    }
    let mut app = String::new();
    File::open(path)
        .ok()?
        .take(1025)
        .read_to_string(&mut app)
        .ok()?;
    let (pkg, entry) = app.split_once('/')?;
    crate::local_id(pkg).ok()?;
    let entry = entry.strip_prefix("command:").unwrap_or(entry);
    (app.len() <= 1024
        && !entry.is_empty()
        && entry
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some(app)
}

struct Limits {
    runs: usize,
    gpu: usize,
}

impl Limits {
    fn from_preferences(prefs: &Value) -> Self {
        let runs = prefs["maxConcurrentRuns"]
            .as_u64()
            .unwrap_or(3)
            .clamp(1, 16);
        let gpu = prefs["maxGpuRuns"]
            .as_u64()
            .unwrap_or(1)
            .clamp(1, runs.min(4));
        Self {
            runs: runs as usize,
            gpu: gpu as usize,
        }
    }

    fn load(store: &Store) -> Result<Self> {
        Ok(Self::from_preferences(&store.preferences()?))
    }
}

#[derive(Clone, Copy)]
struct Slot {
    id: uuid::Uuid,
    order: u64,
    gpu: bool,
    running: bool,
}

fn guard(dir: &Path) -> Result<File> {
    let file = state::lock(dir, "admission")?;
    file.lock()?;
    Ok(file)
}

// Ticket length changes from 0 (waiting) to 1 (running). Cancellation
// requests use a separate marker because the owner holds an exclusive lock.
// Try-locking via an independent open detects dead owners without PID reuse,
// wall clocks, network ports or a permanent worker process.
fn scan(dir: &Path, mine: Option<&Path>) -> Result<Vec<Slot>> {
    let mut slots = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let mut parts = name.split('.');
        let (Some(order), Some(id), Some(kind), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(id) = uuid::Uuid::parse_str(id) else {
            continue;
        };
        if order.len() != 20 || !matches!(kind, "cpu" | "gpu") {
            continue;
        }
        let Ok(order) = order.parse() else { continue };
        let path = entry.path();
        if !entry.file_type()?.is_file() {
            continue;
        }
        if Some(path.as_path()) != mine {
            let probe = OpenOptions::new().read(true).write(true).open(&path)?;
            match probe.try_lock() {
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(e)) => return Err(e.into()),
                Ok(()) => {
                    drop(probe);
                    fs::remove_file(path)?;
                    let _ = fs::remove_file(dir.join(format!("{id}.cancel")));
                    let _ = fs::remove_file(dir.join(format!("{id}.app")));
                    continue;
                }
            }
        }
        slots.push(Slot {
            id,
            order,
            gpu: kind == "gpu",
            running: entry.metadata()?.len() != 0,
        });
    }
    slots.sort_by_key(|slot| slot.order);
    Ok(slots)
}

#[derive(PartialEq, Debug)]
enum Decision {
    Admit,
    Wait(usize, &'static str),
}

// Reserve capacity for earlier eligible waiters even if they have not woken
// up yet. A waiter blocked on GPU alone never consumes an available CPU slot.
fn decide(slots: &[Slot], order: u64, limits: Limits) -> Result<Decision> {
    let mut busy = slots.iter().filter(|s| s.running).count();
    let mut gpu = slots.iter().filter(|s| s.running && s.gpu).count();
    for (index, slot) in slots.iter().filter(|s| !s.running).enumerate() {
        let blocked = slot.gpu && gpu >= limits.gpu;
        if slot.order == order {
            return Ok(if blocked {
                Decision::Wait(index + 1, "gpu")
            } else if busy >= limits.runs {
                Decision::Wait(index + 1, "capacity")
            } else {
                Decision::Admit
            });
        }
        if !blocked && busy < limits.runs {
            busy += 1;
            gpu += usize::from(slot.gpu);
        }
    }
    anyhow::bail!("Run ticket is no longer available")
}

pub(crate) struct Ticket {
    id: uuid::Uuid,
    pub(crate) cancellation: PathBuf,
    path: PathBuf,
    order: u64,
    file: Option<File>,
}

impl Ticket {
    fn join(dir: &Path, id: &str, gpu: bool, app: Option<&str>) -> Result<Self> {
        let id = uuid::Uuid::parse_str(id)?;
        let _guard = guard(dir)?;
        let order = scan(dir, None)?
            .last()
            .map_or(0, |s| s.order)
            .checked_add(1)
            .context("Queue counter exhausted")?;
        let kind = if gpu { "gpu" } else { "cpu" };
        let path = dir.join(format!("{order:020}.{id}.{kind}"));
        let file = File::create_new(&path)?;
        file.try_lock()?;
        // The locked ticket itself cannot be read on Windows. A display hint
        // is optional, contains only the public app ID and never gates admission.
        if let Some(app) = app
            && let Ok(mut hint) = File::create_new(dir.join(format!("{id}.app")))
        {
            let _ = hint.write_all(app.as_bytes());
        }
        LOCAL_TICKETS.lock().unwrap().insert(id);
        Ok(Self {
            id,
            cancellation: dir.join(format!("{id}.cancel")),
            path,
            order,
            file: Some(file),
        })
    }

    fn poll(&self, store: &Store) -> Result<Decision> {
        let dir = self.path.parent().unwrap();
        let _guard = guard(dir)?;
        let slots = scan(dir, Some(&self.path))?;
        let decision = decide(&slots, self.order, Limits::load(store)?)?;
        if decision == Decision::Admit {
            self.file.as_ref().unwrap().set_len(1)?;
        }
        Ok(decision)
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // If cleanup fails, the next scan reclaims the unlocked ticket.
        if let Ok(_guard) = guard(self.path.parent().unwrap()) {
            drop(self.file.take());
            let _ = fs::remove_file(self.cancellation.with_extension("app"));
            let _ = fs::remove_file(&self.path);
            let _ = fs::remove_file(&self.cancellation);
        }
        LOCAL_TICKETS.lock().unwrap().remove(&self.id);
    }
}

impl Store {
    /// Other processes sharing this anchor, in ticket order. No history,
    /// preferences or package storage are needed to observe live leases.
    pub fn external_runs(&self) -> Result<Vec<ExternalRun>> {
        let dir = self.anchor.join(".queue");
        if !dir.try_exists()? {
            return Ok(vec![]);
        }
        let admission = guard(&dir)?;
        let slots = scan(&dir, None)?;
        let local = LOCAL_TICKETS.lock().unwrap();
        let mut waiting = 0;
        let mut runs = vec![];
        for slot in slots {
            let position = (!slot.running).then(|| {
                waiting += 1;
                waiting
            });
            if local.contains(&slot.id) {
                continue;
            }
            runs.push(ExternalRun {
                run_id: slot.id.to_string(),
                app_id: None,
                gpu: slot.gpu,
                position,
            });
        }
        // Display hints may disappear after the snapshot. Never hold up
        // admission or cancellation while reading them.
        drop(local);
        drop(admission);
        for run in &mut runs {
            run.app_id = read_app_id(&dir.join(format!("{}.app", run.run_id)));
        }
        Ok(runs)
    }

    /// Signal only a live ticket under this library's admission lock. The
    /// owning process handles child shutdown and records its final state.
    pub fn cancel_run(&self, run_id: &str) -> Result<()> {
        let id = uuid::Uuid::parse_str(run_id).context("Invalid run ID")?;
        let _storage = self.storage_lock(false)?;
        let dir = self.anchor.join(".queue");
        let _guard = guard(&dir)?;
        ensure!(
            scan(&dir, None)?.iter().any(|s| s.id == id),
            "No active run with this ID"
        );
        let marker = dir.join(format!("{id}.cancel"));
        match File::create_new(marker) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn queue_status(&self) -> Result<Value> {
        let _storage = self.storage_lock(false)?;
        let dir = self.anchor.join(".queue");
        let _guard = guard(&dir)?;
        let slots = scan(&dir, None)?;
        let limits = Limits::load(self)?;
        let count = |running: bool, gpu: bool| {
            slots
                .iter()
                .filter(|s| s.running == running && (!gpu || s.gpu))
                .count()
        };
        let runs: Vec<_> = slots
            .iter()
            .map(|s| {
                json!({"runId":s.id.to_string(),
            "state": if s.running {"running"} else {"waiting"}, "gpu":s.gpu})
            })
            .collect();
        Ok(
            json!({"maxConcurrentRuns":limits.runs,"maxGpuRuns":limits.gpu,"runs":runs,
            "running":count(true,false), "runningGpu":count(true,true),
            "waiting":count(false,false),"waitingGpu":count(false,true)}),
        )
    }

    pub fn set_queue_limits(&self, runs: Option<u64>, gpu: Option<u64>) -> Result<()> {
        ensure!(
            runs.is_none_or(|n| (1..=16).contains(&n)),
            "Expected 1 to 16 concurrent runs"
        );
        ensure!(
            gpu.is_none_or(|n| (1..=4).contains(&n)),
            "Expected 1 to 4 GPU runs"
        );
        let _storage = self.storage_lock(false)?;
        state::update(&self.root.join("preferences.json"), |prefs| {
            if let Some(n) = runs {
                prefs["maxConcurrentRuns"] = json!(n);
            }
            if let Some(n) = gpu {
                prefs["maxGpuRuns"] = json!(n);
            }
            // Reducing total capacity must not silently restore a higher GPU
            // limit later. The desktop applies the same bound when editing.
            prefs["maxGpuRuns"] = json!(Limits::from_preferences(prefs).gpu);
            Ok(())
        })
    }

    pub(crate) fn admit(
        &self,
        id: &str,
        gpu: bool,
        cli_app: Option<&str>,
        cancel: &AtomicBool,
        emit: &mut dyn FnMut(Value),
    ) -> Result<(Option<Ticket>, u64)> {
        let ticket = Ticket::join(&self.anchor.join(".queue"), id, gpu, cli_app)?;
        // Only a blocked admission counts as waiting. Keep the same start
        // when the queue position or blocking resource changes.
        let mut waiting_since = None;
        let elapsed = |since: Option<Instant>| since.map_or(0, |t| t.elapsed().as_millis() as u64);
        let mut previous = None;
        while !cancel.load(Ordering::Acquire) {
            if ticket.cancellation.is_file() {
                cancel.store(true, Ordering::Release);
                break;
            }
            let decision = ticket.poll(self)?;
            if cancel.load(Ordering::Acquire) {
                break;
            }
            if previous.as_ref() != Some(&decision) {
                let wait = elapsed(waiting_since);
                let (state, position, reason) = match decision {
                    Decision::Admit => ("running", 0, ""),
                    Decision::Wait(n, reason) => {
                        waiting_since.get_or_insert_with(Instant::now);
                        ("waiting", n, reason)
                    }
                };
                emit(json!({"type":"queue","runId":id,"state":state,"gpu":gpu,
                    "position":position,"reason":reason,"waitMs":wait}));
                if decision == Decision::Admit {
                    return Ok((Some(ticket), wait));
                }
                previous = Some(decision);
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok((None, elapsed(waiting_since)))
    }
}

#[cfg(test)]
mod tests;
