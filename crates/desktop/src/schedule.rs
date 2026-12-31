//! Mirror local queue events and observe runs owned by other processes.
use super::*;
use mocubie_core::ExternalRun;

pub(super) fn active_count(cx: &App) -> usize {
    running(cx).len() + cx.global::<Desktop>().external.as_ref().map_or(0, Vec::len)
}

// Both the toolbar and the macOS menu ask the queue reader for a fresh
// snapshot before choosing a tab. The library may have closed during a run.
pub(super) fn open_tasks(cx: &mut App) {
    let desktop = cx.global::<Desktop>();
    if desktop.maintenance || desktop.quitting {
        return;
    }
    let Some(open) = &desktop.open_tasks else {
        return;
    };
    let store = match desktop.library.as_ref().and_then(WeakEntity::upgrade) {
        Some(library) => library.read(cx).store.clone(),
        None => match Store::discover() {
            Ok(store) => store,
            Err(error) => {
                mocubie_core::diagnostics::host_error("cannot open task center", &error);
                return;
            }
        },
    };
    let _ = open.try_send(store);
}

// One reader for the library badge and the task center. The queue lives at
// the fixed library anchor even when the user moves package or data storage.
pub(super) fn watch_queue(store: Store, cx: &mut App) {
    let (open, requests) = smol::channel::bounded(1);
    cx.global_mut::<Desktop>().open_tasks = Some(open);
    cx.spawn(async move |cx| {
        let mut requested = None;
        loop {
            if requested.is_some()
                || cx.update(|cx| {
                    let desktop = cx.global::<Desktop>();
                    desktop.library.is_some()
                        || desktop
                            .tasks
                            .as_ref()
                            .is_some_and(|(_, v)| v.upgrade().is_some())
                })
            {
                let reader = store.clone();
                let runs = smol::unblock(move || reader.external_runs().ok()).await;
                cx.update(|cx| {
                    let desktop = cx.global_mut::<Desktop>();
                    if desktop.external != runs {
                        let count_changed =
                            desktop.external.as_ref().map(Vec::len) != runs.as_ref().map(Vec::len);
                        desktop.external = runs;
                        panels::task_changed(cx, count_changed);
                    }
                    if let Some(store) = requested.take() {
                        panels::tasks(store, active_count(cx) == 0, cx);
                    }
                });
            }
            requested = smol::future::race(async { requests.recv().await.ok() }, async {
                smol::Timer::after(Duration::from_secs(1)).await;
                None
            })
            .await;
        }
    })
    .detach();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Phase {
    Running,
    Preparing,
    Waiting(u64),
}

impl From<&ExternalRun> for Phase {
    fn from(run: &ExternalRun) -> Self {
        run.position
            .map_or(Self::Running, |n| Self::Waiting(n as u64))
    }
}

impl Phase {
    pub fn label(self) -> String {
        match self {
            Self::Preparing => t("Preparing…").into(),
            Self::Waiting(position) => format!("{} #{position}", t("Queued")),
            Self::Running => t("Running").into(),
        }
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub(super) enum Schedule {
    #[default]
    Preparing,
    Waiting {
        position: u64,
        gpu: bool,
        blocked_by_gpu: bool,
        observed: Instant,
        waited: Duration,
    },
    Running {
        gpu: bool,
        admitted: Instant,
        waited: Duration,
    },
}

impl Schedule {
    pub fn observe(&mut self, event: &Value, now: Instant) {
        if matches!(self, Self::Running { .. }) {
            return;
        }
        let gpu = event["gpu"] == true;
        let waited = Duration::from_millis(event["waitMs"].as_u64().unwrap_or(0));
        let position = event["position"].as_u64().unwrap_or(0);
        *self = match event["state"].as_str() {
            Some("waiting") if position > 0 => Self::Waiting {
                position,
                gpu,
                blocked_by_gpu: event["reason"] == "gpu",
                observed: now,
                waited,
            },
            Some("running") => Self::Running {
                gpu,
                admitted: now,
                // Joining the queue takes a few milliseconds even when
                // admitted immediately. Show a wait only after a wait event.
                waited: if self.waiting() {
                    waited
                } else {
                    Duration::ZERO
                },
            },
            _ => return,
        };
    }

    pub fn waiting(self) -> bool {
        matches!(self, Self::Waiting { .. })
    }
    pub fn phase(self) -> Phase {
        match self {
            Self::Running { .. } => Phase::Running,
            Self::Preparing => Phase::Preparing,
            Self::Waiting { position, .. } => Phase::Waiting(position),
        }
    }
    fn elapsed(self, submitted: Instant, now: Instant) -> Duration {
        match self {
            Self::Preparing => now.saturating_duration_since(submitted),
            Self::Waiting {
                observed, waited, ..
            } => waited.saturating_add(now.saturating_duration_since(observed)),
            Self::Running { admitted, .. } => now.saturating_duration_since(admitted),
        }
    }
    pub fn clock(self, submitted: Instant) -> String {
        results::duration(self.elapsed(submitted, Instant::now()).as_secs())
    }
    pub fn label(self) -> String {
        self.phase().label()
    }

    pub fn gpu_label(self) -> Option<&'static str> {
        match self {
            Self::Waiting { gpu: true, .. } => Some(t("GPU requested")),
            Self::Running { gpu: true, .. } => Some(t("GPU reserved")),
            _ => None,
        }
    }

    pub fn wait_note(self) -> Option<String> {
        match self {
            Self::Waiting { blocked_by_gpu, .. } => Some(
                t(if blocked_by_gpu {
                    "Waiting for an available GPU slot."
                } else {
                    "All task slots are in use."
                })
                .into(),
            ),
            Self::Running { waited, .. } if !waited.is_zero() => {
                Some(format!("{} {}", t("Queue time"), elapsed_text(waited)))
            }
            _ => None,
        }
    }
}

pub(super) fn elapsed_text(time: Duration) -> String {
    if time.as_secs() == 0 && !time.is_zero() {
        format!("{} ms", time.as_millis())
    } else {
        results::duration(time.as_secs())
    }
}

pub(super) fn final_status(value: &Value) -> String {
    let mut parts = vec![t(value["status"].as_str().unwrap_or("Ready")).to_owned()];
    if value["gpu"] == true {
        parts.push("GPU".into());
    }
    if let Some(ms) = value["durationMs"].as_u64().filter(|ms| *ms > 0) {
        parts.push(elapsed_text(Duration::from_millis(ms)));
    }
    if let Some(ms) = value["queueMs"].as_u64().filter(|ms| *ms > 0) {
        parts.push(format!(
            "{} {}",
            t("Queue time"),
            elapsed_text(Duration::from_millis(ms))
        ));
    }
    parts.join("  ·  ")
}

#[derive(Default)]
pub(super) struct Counts {
    pub running: usize,
    pub preparing: usize,
    pub waiting: usize,
}

impl Counts {
    pub fn collect(jobs: impl Iterator<Item = Phase>) -> Self {
        let mut counts = Self::default();
        for job in jobs {
            match job {
                Phase::Running => counts.running += 1,
                Phase::Waiting(_) => counts.waiting += 1,
                Phase::Preparing => counts.preparing += 1,
            }
        }
        counts
    }
    pub fn label(&self) -> String {
        let mut label = format!(
            "{} ({})   ·   {} ({})",
            t("Running"),
            self.running,
            t("Queued"),
            self.waiting
        );
        if self.preparing > 0 {
            label.push_str(&format!("   ·   {} ({})", t("Preparing"), self.preparing));
        }
        label
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Limits {
    pub total: u64,
    pub gpu: u64,
}
impl Limits {
    pub const TOTAL: &'static str = "maxConcurrentRuns";
    pub const GPU: &'static str = "maxGpuRuns";
    pub fn read(values: &Value) -> Self {
        let total = values[Self::TOTAL].as_u64().unwrap_or(3);
        let gpu = values[Self::GPU].as_u64().unwrap_or(1);
        Self::bounded(total, gpu)
    }
    pub fn bounded(total: u64, gpu: u64) -> Self {
        let total = total.clamp(1, 16);
        Self {
            total,
            gpu: gpu.clamp(1, total.min(4)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, Limits, Phase, Schedule, elapsed_text, final_status};
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn queue_changes_do_not_reset_the_wait_or_count_it_as_execution() {
        let mut state = Schedule::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        state.observe(
            &json!({"state":"waiting","position":3,"gpu":true,"reason":"capacity","waitMs":0}),
            at(5),
        );
        assert_eq!(state.phase(), Phase::Waiting(3));
        let first = state.wait_note();
        state.observe(
            &json!({"state":"waiting","position":1,"gpu":true,"reason":"gpu","waitMs":2000}),
            at(7),
        );
        assert_eq!(state.phase(), Phase::Waiting(1));
        assert_eq!(state.elapsed(start, at(9)), Duration::from_secs(4));
        assert_ne!(first, state.wait_note());
        let needs_gpu = state.gpu_label().unwrap();
        state.observe(
            &json!({"state":"running","position":0,"gpu":true,"waitMs":5000}),
            at(10),
        );
        assert_ne!(needs_gpu, state.gpu_label().unwrap());
        assert!(state.wait_note().unwrap().contains("00:00:05"));
        state.observe(&json!({"state":"waiting","position":1,"gpu":true}), at(11));
        assert_eq!(state.elapsed(start, at(12)), Duration::from_secs(2));
        assert!(!state.waiting());
    }
    #[test]
    fn immediate_admission_and_distinct_desktop_counts() {
        let now = Instant::now();
        let mut running = Schedule::default();
        running.observe(&json!({"state":"running","gpu":false,"waitMs":3}), now);
        assert!(running.wait_note().is_none());
        assert!(running.gpu_label().is_none());
        let mut queued = Schedule::default();
        queued.observe(&json!({"state":"waiting","position":2}), now);
        let counts = Counts::collect(
            [running, queued, Schedule::Preparing, queued]
                .into_iter()
                .map(Schedule::phase),
        );
        assert_eq!(
            (counts.running, counts.waiting, counts.preparing),
            (1, 2, 1)
        );
    }
    #[test]
    fn cli_and_desktop_use_one_queue_order_and_count() {
        let mut cli = mocubie_core::ExternalRun {
            run_id: "example".into(),
            app_id: None,
            gpu: false,
            position: Some(1),
        };
        let mut phases = [
            Phase::Waiting(2),
            Phase::from(&cli),
            Schedule::Preparing.phase(),
            Phase::Running,
        ];
        phases.sort();
        assert_eq!(
            phases,
            [
                Phase::Running,
                Phase::Preparing,
                Phase::Waiting(1),
                Phase::Waiting(2)
            ]
        );
        let counts = Counts::collect(phases.into_iter());
        assert_eq!(
            (counts.running, counts.waiting, counts.preparing),
            (1, 2, 1)
        );
        cli.position = None;
        assert_eq!(Phase::from(&cli), Phase::Running);
    }
    #[test]
    fn skipped_status_is_localized_without_disclosing_the_reason_in_notifications() {
        let status = final_status(&json!({"status":"skipped","message":"Private path"}));
        assert_eq!(status, "已跳过");
    }
    #[test]
    fn cancelled_wait_does_not_show_an_execution_duration() {
        let status =
            final_status(&json!({"status":"cancelled","queueMs":4100,"durationMs":0,"gpu":true}));
        assert!(status.contains("00:00:04"));
        assert!(!status.contains("00:00:00"));
        assert!(status.contains("GPU"));
        assert_eq!(elapsed_text(Duration::from_millis(5)), "5 ms");
    }
    #[test]
    fn gpu_capacity_is_bounded_by_both_limits() {
        assert_eq!(Limits::read(&json!({})), Limits { total: 3, gpu: 1 });
        assert_eq!(Limits::bounded(99, 99), Limits { total: 16, gpu: 4 });
        assert_eq!(Limits::bounded(0, 0), Limits { total: 1, gpu: 1 });
        assert_eq!(
            Limits::read(&json!({"maxConcurrentRuns":2,"maxGpuRuns":4})),
            Limits { total: 2, gpu: 2 }
        );
    }
}
