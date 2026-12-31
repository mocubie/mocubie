//! Process isolation and structured data for Mocubie app and helper invocations.
mod batch;
pub use batch::is_finder_metadata;
mod endpoint;
mod installer;
pub use installer::run_installer;
mod state;
mod transport;
mod tree;

use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use state::State;
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use transport::{Completion, invoke};

pub struct Invocation<'a> {
    pub interpreter: &'a Path,
    pub entry: &'a Path,
    pub ctx: &'a Value,
    pub cancel: &'a AtomicBool,
    /// Optional library-scoped signal owned by the admission ticket.
    pub cancel_request: Option<&'a Path>,
    pub secrets: &'a [String],
    /// Per-invocation overrides for the language host, outside the serialized context.
    pub environment: &'a [(String, String)],
    pub node_modules: Option<&'a Path>,
    /// Set only by a development copy that explicitly selected local dependencies.
    pub local_dependencies: bool,
}

impl Invocation<'_> {
    // Poll cross-process cancellation at most every 100 ms, even in a large
    // directory. The in-process signal remains immediate.
    fn cancelled(&self, next: &mut Instant) -> bool {
        if let Some(marker) = self.cancel_request
            && Instant::now() >= *next
        {
            *next = Instant::now() + Duration::from_millis(100);
            if marker.is_file() {
                self.cancel.store(true, Ordering::Release);
            }
        }
        self.cancel.load(Ordering::Acquire)
    }
}

fn timeout_error() -> Value {
    json!({"code":"timeout","message":"Application exceeded its time limit"})
}

fn censored(text: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .filter(|s| !s.is_empty())
        .fold(text.to_owned(), |s, secret| s.replace(secret, "[redacted]"))
}

fn redact(event: &mut Value, secrets: &[String]) {
    if secrets.is_empty() {
        return;
    }
    let begin = event["type"] == "begin";
    let Some(envelope) = event.as_object_mut() else {
        return;
    };
    for (key, payload) in envelope {
        // Envelope keys and enum values are validated separately. Nested user
        // data may use the same field names for arbitrary sensitive strings.
        if begin && key == "value" {
            // Host-generated identifiers and status must survive even a one-character secret.
            for field in ["source", "label"] {
                if let Some(value) = payload.get_mut(field) {
                    redact_payload(value, secrets);
                }
            }
        } else if !matches!(key.as_str(), "type" | "level" | "key" | "status") {
            redact_payload(payload, secrets);
        }
    }
}

fn redact_payload(value: &mut Value, secrets: &[String]) {
    match value {
        Value::String(text) => *text = censored(text, secrets),
        Value::Array(entries) => entries
            .iter_mut()
            .for_each(|entry| redact_payload(entry, secrets)),
        Value::Object(map) => {
            for (key, mut entry) in std::mem::take(map) {
                redact_payload(&mut entry, secrets);
                let key = if secrets.contains(&key) {
                    "[redacted]".into()
                } else {
                    key
                };
                map.insert(key, entry);
            }
        }
        _ => {}
    }
}

/// Execute a provider or validator without registering a run or publishing outputs.
pub fn auxiliary(call: Invocation<'_>) -> Result<Value> {
    let result = invoke(&call, true, None, None, &mut |event| {
        ensure!(
            event["type"] == "log",
            "A helper cannot emit application events"
        );
        Ok(None)
    })
    .map_err(|error| anyhow::anyhow!("{}", censored(&format!("{error:#}"), call.secrets)))?;
    match result {
        Completion::Return(data) => Ok(data),
        Completion::Failure(error) => {
            bail!("{}", error["message"].as_str().unwrap_or("Helper failed"))
        }
        Completion::Skipped(_) => bail!("A helper cannot skip"),
        Completion::Cancelled => bail!("Helper cancelled"),
    }
}

/// Run an app or settings command. The caller owns snapshot preparation, event
/// numbering, final serialization, history retention, and temporary storage.
pub fn run(call: Invocation<'_>, app: &Value, emit: &mut dyn FnMut(Value)) -> Value {
    let start = Instant::now();
    let mut state = State::default();
    let id = &call.ctx["runId"];
    let mut result = json!({"appId":call.ctx["appId"],"runId":id});
    if !call.ctx["commandId"].is_null() {
        result["commandId"] = call.ctx["commandId"].clone();
    }
    let deadline = app["timeoutSeconds"]
        .as_u64()
        .filter(|n| *n > 0)
        .and_then(|seconds| start.checked_add(Duration::from_secs(seconds)));
    emit(json!({"type":"started","runId":id}));
    let temp = state::temp_path(call.ctx);
    let fields = &app["outputs"];
    let mut skip_message = None;
    let outcome = temp
        .as_deref()
        .map_err(|error| anyhow::anyhow!("{error}"))
        .and_then(|temp| {
            let mut next_check = start;
            let expired = || deadline.is_some_and(|end| Instant::now() >= end);
            let scan = batch::Batch::scan(call.ctx, app, || {
                call.cancelled(&mut next_check) || expired()
            });
            if call.cancelled(&mut next_check) {
                return Ok(("cancelled", None));
            }
            if expired() {
                return Ok(("failed", Some(timeout_error())));
            }
            let batch = match scan {
                Ok(batch) => batch,
                Err(e) => {
                    let message = censored(&format!("{e:#}"), call.secrets);
                    return Ok((
                        "failed",
                        Some(json!({"code":"batch_scan","message":message})),
                    ));
                }
            };
            let mut items = state::BatchEvents::default();
            let publish = &mut |mut event: Value| {
                event["runId"] = id.clone();
                emit(event);
            };
            let completion = invoke(&call, false, batch.as_ref(), deadline, &mut |event| {
                if batch.is_some() {
                    items.apply(&mut state, app, event, temp, publish)
                } else {
                    ensure!(
                        event["type"] != "item" || call.ctx["commandId"].is_null(),
                        "A command cannot report items"
                    );
                    state.apply(app, &event, temp)?;
                    publish(event);
                    Ok(None)
                }
            });
            let completion = match completion {
                Ok(value) => value,
                Err(error) if batch.is_some() => Completion::Failure(json!({
                    "code":"protocol_error","message":censored(&format!("{error:#}"),call.secrets)
                })),
                Err(error) => return Err(error),
            };
            if batch.is_some() {
                items.interrupted(&mut state, fields, temp, &completion, publish)?;
            }
            match completion {
                Completion::Return(values) => {
                    if batch.is_some() {
                        state.finish_batch(values, temp)?;
                    } else {
                        state.finish(fields, values, temp)?;
                    }
                    match state.batch_status() {
                        "failed" => Ok((
                            "failed",
                            Some(json!({"code":"batch_failed","message":"No items succeeded"})),
                        )),
                        status => Ok((status, None)),
                    }
                }
                Completion::Skipped(message) => {
                    // Keep the item protocol intact, but waive required outputs.
                    state.finish(&Value::Null, Value::Null, temp)?;
                    ensure!(
                        state.batch_status() == "success",
                        "Cannot skip failed items"
                    );
                    skip_message = Some(message);
                    Ok(("skipped", None))
                }
                Completion::Failure(error) => Ok(("failed", Some(error))),
                Completion::Cancelled => Ok(("cancelled", None)),
            }
        });
    let (status, error) = if call.cancel.load(Ordering::Acquire) {
        ("cancelled", None)
    } else {
        outcome.unwrap_or_else(|error| {
            let message = censored(&format!("{error:#}"), call.secrets);
            (
                "failed",
                Some(json!({"code":"protocol_error","message":message})),
            )
        })
    };
    result["status"] = json!(status);
    if let Some(error) = error {
        result["error"] = error;
    } else if status == "skipped"
        && let Some(message) = skip_message.filter(|s| !s.is_empty())
    {
        result["message"] = json!(message);
    }
    state.publish(
        &mut result,
        fields,
        temp.as_deref().unwrap_or(Path::new("")),
    );
    result["durationMs"] = json!(start.elapsed().as_millis());
    result
}
