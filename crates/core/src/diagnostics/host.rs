use super::{LogSettings, Writer, files};
use crate::Store;
use std::{
    backtrace::Backtrace,
    fmt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};

static ROOT: OnceLock<PathBuf> = OnceLock::new();
static HOST: Mutex<Option<Writer>> = Mutex::new(None);

/// Only explicit host events are allowed. Third-party HTTP or window traces
/// may include arbitrary data and must not be persisted.
struct Host;
#[derive(Default)]
struct Message(String);
impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Host {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target() == "mocubie"
    }
    fn event(&self, event: &Event<'_>) {
        let mut message = Message::default();
        event.record(&mut message);
        let level = match *event.metadata().level() {
            tracing::Level::ERROR => "error",
            tracing::Level::WARN => "warning",
            tracing::Level::INFO => "info",
            _ => "debug",
        };
        if let Ok(host) = HOST.lock()
            && let Some(writer) = host.as_ref()
        {
            writer.line(level, message.0);
        }
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

pub fn host(level: &str, message: impl fmt::Display) {
    match level {
        "error" => tracing::error!(target:"mocubie", "{message}"),
        "warning" => tracing::warn!(target:"mocubie", "{message}"),
        "debug" => tracing::debug!(target:"mocubie", "{message}"),
        _ => tracing::info!(target:"mocubie", "{message}"),
    }
}

pub(super) fn reload(root: &Path, settings: &LogSettings) {
    if ROOT.get().is_some_and(|r| r == root)
        && let Ok((anchor, _)) = Store::locations()
        && let Ok(mut writer) = HOST.lock()
    {
        *writer = Some(Writer::new(
            root.to_owned(),
            anchor,
            settings.clone(),
            "host",
            String::new(),
        ));
    }
}

pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        shutdown();
    }
}

pub fn shutdown() {
    if let Ok(mut writer) = HOST.lock() {
        writer.take();
    }
}

pub fn init() -> Guard {
    if let Ok((anchor, root)) = Store::locations() {
        let root = root.join("logs");
        if ROOT.set(root.clone()).is_ok() {
            reload(&root, &LogSettings::read(&anchor));
            let _ = tracing::subscriber::set_global_default(Host);
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if LogSettings::read(&anchor).level != "off" {
                    let at = format!("{:.3}", jiff::Timestamp::now());
                    let loc = info.location().map(|l| l.to_string()).unwrap_or_default();
                    // A panic payload can contain command arguments, tokens or the
                    // entire input. Capture only source location and stack frames.
                    let stack = Backtrace::force_capture().to_string();
                    let text = format!(
                        "{at} [error] panic pid={} at {loc}\n{stack}",
                        std::process::id()
                    );
                    let _ = files::crash(&root, &at, &text);
                }
                previous(info);
            }));
        }
    }
    Guard
}
