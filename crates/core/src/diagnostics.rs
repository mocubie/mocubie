//! Disk logging is independent of the interactive console and run history.
//! Only explicitly selected event fields cross this boundary.
mod files;
mod host;
mod run;
#[cfg(test)]
mod tests;
mod writer;
pub use host::{host, init, shutdown};
pub(crate) use run::RunLog;
use writer::Writer;
pub(crate) use writer::sanitize;

use crate::{Store, state, uid};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, path::Path, time::Instant};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    pub level: String,
    pub host_days: u32,
    pub run_days: u32,
    pub operation_days: u32,
    pub max_mib: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogUsage {
    pub files: usize,
    pub bytes: u64,
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            level: "info".into(),
            host_days: 14,
            run_days: 30,
            operation_days: 14,
            max_mib: 256,
        }
    }
}

fn rank(level: &str) -> u8 {
    match level {
        "debug" => 0,
        "info" => 1,
        "warning" => 2,
        "error" => 3,
        "off" => 4,
        _ => 5,
    }
}

impl LogSettings {
    fn validate(&self) -> Result<()> {
        ensure!(rank(&self.level) <= 4, "Invalid log level");
        ensure!(
            [self.host_days, self.run_days, self.operation_days]
                .into_iter()
                .all(|n| (1..=365).contains(&n)),
            "Invalid log retention"
        );
        ensure!((16..=4096).contains(&self.max_mib), "Invalid log capacity");
        Ok(())
    }

    fn read(anchor: &Path) -> Self {
        let path = anchor.join("logging.json");
        if matches!(path.try_exists(), Ok(false)) {
            return Self::default();
        }
        state::read(&path)
            .ok()
            .and_then(|v| serde_json::from_value::<Self>(v).ok())
            .filter(|settings| settings.validate().is_ok())
            .unwrap_or_else(|| Self {
                level: "off".into(),
                ..Self::default()
            })
    }
}

thread_local! {
    static OPERATION: RefCell<Option<Writer>> = const { RefCell::new(None) };
}

struct OperationGuard;
impl Drop for OperationGuard {
    fn drop(&mut self) {
        OPERATION.take();
    }
}

pub(crate) fn operation_phase(phase: &'static str, detail: Option<&str>) {
    OPERATION.with_borrow(|writer| {
        if let Some(writer) = writer {
            let detail = detail
                .filter(|s| {
                    s.len() <= 150
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._- ()".contains(&b))
                })
                .unwrap_or("");
            writer.line("info", format!("{phase} {detail}"));
        }
    });
}

pub fn host_error(context: &'static str, error: &anyhow::Error) {
    host("error", format!("{context} reason={}", error_kind(error)));
}

fn error_kind(error: &anyhow::Error) -> String {
    if let Some(io) = error.downcast_ref::<std::io::Error>() {
        return format!("{:?} (os={:?})", io.kind(), io.raw_os_error());
    }
    if error.is::<serde_json::Error>() {
        return "invalid JSON".into();
    }
    if error.is::<zip::result::ZipError>() {
        return "invalid ZIP".into();
    }
    let reason = format!("{error:#}").to_ascii_lowercase();
    for (key, class) in [
        (
            "persist temporary file",
            "installer temporary file or path length",
        ),
        ("cancel", "cancelled"),
        ("offline", "offline"),
        ("network", "network"),
        ("timeout", "timeout"),
        ("space", "insufficient space"),
        ("in use", "in use"),
        ("busy", "busy"),
        ("lock", "locked"),
        ("version", "version constraint"),
        ("integrity", "integrity"),
        ("signature", "signature"),
        ("manifest", "manifest"),
        ("dependency", "dependency"),
        ("npm", "npm"),
        ("uv ", "uv"),
        ("python", "python"),
        ("node", "node"),
        ("installer failed", "installer failure"),
        ("invalid", "invalid data"),
    ] {
        if reason.contains(key) {
            return class.into();
        }
    }
    "operation rejected".into()
}

impl Store {
    pub fn log_settings(&self) -> LogSettings {
        LogSettings::read(&self.anchor)
    }

    pub fn set_log_settings(&self, settings: &LogSettings) -> Result<()> {
        settings.validate()?;
        state::update(&self.anchor.join("logging.json"), |v| {
            *v = serde_json::to_value(settings)?;
            Ok(())
        })?;
        host::reload(&self.log_dir(), settings);
        files::sweep(&self.log_dir(), Some(settings), false)?;
        Ok(())
    }

    pub(crate) fn operation<T>(
        &self,
        kind: &'static str,
        package_id: Option<&str>,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let pkg = package_id
            .filter(|s| crate::local_id(s).is_ok())
            .unwrap_or("-");
        if OPERATION.with_borrow(Option::is_some) {
            operation_phase(kind, Some(pkg));
            return action();
        }
        let id = uid();
        let writer = Writer::start(self, "operations", &id);
        writer.line("info", format!("begin {kind} package={pkg}"));
        OPERATION.set(Some(writer));
        let _guard = OperationGuard;
        let start = Instant::now();
        host("info", format!("operation={id} begin {kind} package={pkg}"));
        let outcome = action();
        let (level, status) = match &outcome {
            Ok(_) => ("info", "success".to_owned()),
            Err(e) => ("error", format!("failed reason={}", error_kind(e))),
        };
        let msg = format!(
            "end {kind} {status} elapsed_ms={}",
            start.elapsed().as_millis()
        );
        OPERATION.with_borrow(|current| {
            if let Some(writer) = current {
                writer.terminal(level, &msg);
            }
        });
        host(level, format!("operation={id} {msg}"));
        outcome
    }
}
