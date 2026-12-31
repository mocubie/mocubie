use crate::{Store, object};
use serde_json::Value;
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};

/// Progress stays independent of the optional, bounded desktop log.
/// A new retry gets a fresh handle.
#[derive(Clone, Debug, Default)]
pub struct Preparation {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    log: Option<SyncSender<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Checking,
    Python,
    Dependencies,
    Downloading,
    Installing,
    Verifying,
}

impl Store {
    /// Attach a handle to a short-lived clone, never to the shared library.
    pub fn with_preparation(mut self, task: Preparation) -> Self {
        self.preparation = Some(task);
        self
    }
}

impl Preparation {
    pub fn with_log() -> (Self, Receiver<String>) {
        let (tx, rx) = mpsc::sync_channel(1024);
        let task = Self {
            log: Some(tx),
            ..Self::default()
        };
        task.log("Checking environment");
        (task, rx)
    }

    // Never block pipe draining or cancellation on a slow desktop.
    pub(super) fn log(&self, message: &str) {
        if let Some(tx) = &self.log {
            let _ = tx.try_send(installer_line(message));
        }
    }

    pub fn new(cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel,
            ..Self::default()
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn finish_log(&self, error: Option<&anyhow::Error>) {
        let Some(tx) = &self.log else { return };
        if self.cancelled() {
            self.log("Environment preparation cancelled");
        } else if let Some(err) = error {
            for line in format!("{err:#}").lines() {
                let _ = tx.try_send(format!("error: {}", installer_line(line)));
            }
            self.log("Environment preparation failed");
        } else {
            self.log("Environment ready");
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn progress(&self) -> Progress {
        self.progress.lock().unwrap().clone()
    }

    pub(super) fn update(&self, phase: Phase, detail: &str) {
        let name = match phase {
            Phase::Checking => "checking",
            Phase::Python => "python",
            Phase::Dependencies => "dependencies",
            Phase::Downloading => "downloading",
            Phase::Installing => "installing",
            Phase::Verifying => "verifying",
        };
        crate::diagnostics::operation_phase(name, Some(detail));
        if detail.is_empty() && phase != Phase::Checking {
            self.log(match phase {
                Phase::Python => "Preparing Python",
                Phase::Dependencies => "Resolving dependencies",
                Phase::Verifying => "Verifying environment",
                _ => name,
            });
        }
        *self.progress.lock().unwrap() = Progress {
            phase,
            detail: detail.into(),
        };
    }

    pub(super) fn observe(&self, raw: &str) {
        self.log(raw);
        // uv writes one line per wheel in non-interactive mode. npm's normal
        // output has no progress meter, so count completed fetches only.
        let mut words = raw.split_whitespace();
        let phase = match words.next() {
            Some("Downloading") => Phase::Downloading,
            Some("Installing" | "Building" | "Downloaded" | "Prepared" | "Installed") => {
                Phase::Installing
            }
            Some("npm") if raw.starts_with("npm http fetch ") => {
                let mut state = self.progress.lock().unwrap();
                let n = if state.phase == Phase::Downloading {
                    state.detail.parse::<usize>().unwrap_or_default()
                } else {
                    0
                };
                *state = Progress {
                    phase: Phase::Downloading,
                    detail: (n + 1).to_string(),
                };
                return;
            }
            _ => return,
        };
        let Some(name) = words.next() else { return };
        if name.len() > 128
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return;
        }
        let size = words.take(2).collect::<Vec<_>>().join(" ");
        if size.starts_with('(')
            && size.ends_with("B)")
            && size.len() < 22
            && size
                .bytes()
                .all(|c| c.is_ascii_digit() || b"(). KMGiB".contains(&c))
        {
            self.update(phase, &format!("{name} {size}"));
        } else if !name.bytes().all(|c| c.is_ascii_digit()) {
            self.update(phase, name);
        } else {
            self.update(phase, "");
        }
    }
}

// Keep npm response codes and timings without registry URLs or credentials.
fn installer_line(raw: &str) -> String {
    use regex::Regex;
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S*://\S+").unwrap());
    static AUTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:_auth(?:token)?|_password|[a-z0-9_]+_(?:key|token|password|secret))\s*[:=]",
        )
        .unwrap()
    });
    let line = ANSI.replace_all(raw, "");
    if AUTH.is_match(&line) {
        return "[redacted]".to_owned();
    }
    crate::diagnostics::sanitize(&URL.replace_all(line.trim(), "[URL]"))
}

/// Approximate cold-cache download for the selected groups. Never advertise a
/// partial sum if a package author has not estimated all requested groups.
pub fn download_estimate(
    manifest: &Value,
    selected: &[String],
    include_required: bool,
) -> Option<u64> {
    let mut total = 0_u64;
    let mut found = false;
    for (id, group) in object(&manifest["dependencies"]) {
        if selected.contains(id) || (include_required && group["optional"] != true) {
            total = total.checked_add(group["estimatedDownloadBytes"].as_u64()?)?;
            found = true;
        }
    }
    found.then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_complete_estimates_are_shown() {
        let m = json!({"dependencies":{
            "base":{"estimatedDownloadBytes":15},
            "gpu":{"optional":true,"estimatedDownloadBytes":40},
            "extra":{"optional":true}
        }});
        assert_eq!(download_estimate(&m, &[], true), Some(15));
        assert_eq!(
            download_estimate(&m, &["base".into(), "gpu".into()], true),
            Some(55)
        );
        assert_eq!(download_estimate(&m, &["gpu".into()], false), Some(40));
        assert_eq!(download_estimate(&m, &["extra".into()], true), None);
        assert_eq!(download_estimate(&m, &[], false), None);
    }

    #[test]
    fn live_log_is_isolated_and_redacts_registry_credentials() {
        let (task, logs) = Preparation::with_log();
        let (other, other_logs) = Preparation::with_log();
        task.observe("Downloading numpy (12 MiB)");
        task.observe(
            "npm http fetch GET 200 https://user:secret@registry.example/name?token=hidden 45ms",
        );
        task.observe("Authorization: Bearer hidden");
        task.observe("//example.org/:_authToken=hidden");
        task.observe("API_TOKEN=hidden");
        let output = logs.try_iter().collect::<Vec<_>>().join("\n");
        assert!(output.contains("Downloading numpy (12 MiB)"));
        assert!(output.contains("200 [URL] 45ms"));
        assert!(!output.contains("secret") && !output.contains("hidden"));
        assert_eq!(other_logs.try_iter().count(), 1);
        other.cancel();
        assert!(!task.cancelled());
    }

    #[test]
    fn preparation_errors_are_searchable_and_redacted() {
        let (task, logs) = Preparation::with_log();
        task.finish_log(Some(&anyhow::anyhow!(
            "Missing executable\nAPI_TOKEN=hidden"
        )));
        let output = logs.try_iter().collect::<Vec<_>>();
        assert!(
            output
                .iter()
                .any(|line| line == "error: Missing executable")
        );
        assert!(output.iter().any(|line| line == "error: [redacted]"));
        assert_eq!(output.last().unwrap(), "Environment preparation failed");
    }

    #[test]
    fn reports_downloads_without_index_urls_or_secrets() {
        let task = Preparation::default();
        task.observe("Downloading torch (2.1 GiB)");
        assert_eq!(task.progress().detail, "torch (2.1 GiB)");
        task.observe("Downloading https://user:secret@example.org/file");
        assert_eq!(task.progress().detail, "torch (2.1 GiB)");
        task.observe("npm http fetch GET 200 https://private.registry/token");
        assert_eq!(task.progress().detail, "1");
        task.cancel();
        assert!(task.clone().cancelled());
    }
}
