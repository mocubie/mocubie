//! Persistent diagnostics for an individual desktop or CLI run.
use super::{Writer, host, sanitize};
use crate::{Store, array, object, state::output_paths};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::LazyLock,
};

#[derive(Default)]
struct Item {
    // Terminal updates frequently contain only the id and status.
    label: Option<String>,
    source: Option<String>,
    recorded: Option<(&'static str, String)>,
}

pub(crate) struct RunLog<'a> {
    id: &'a str,
    writer: Writer,
    app: &'a Value,
    secrets: &'a [String],
    items: HashMap<String, Item>,
    outputs: HashSet<String>,
}

// Field ids often use camelCase (apiKey, accessToken). Mask conventional
// credentials and request content even if the manifest omitted "secret".
fn sensitive(key: &str) -> bool {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)password|passwd|secret|token|(?:api|private|access)[-_ ]?key
                |credential|authorization|cookie|prompt|instructions|request[-_ ]?body
                |^(?:auth|key|messages|headers)$",
        )
        .unwrap()
    });
    PRIVATE.is_match(key)
}

impl<'a> RunLog<'a> {
    pub(crate) fn start(
        store: &Store,
        id: &'a str,
        app_id: &str,
        gpu: bool,
        app: &'a Value,
        params: &Value,
        secrets: &'a [String],
    ) -> Self {
        let log = Self {
            id,
            writer: Writer::start(store, "runs", id),
            app,
            secrets,
            items: HashMap::new(),
            outputs: HashSet::new(),
        };
        let submitted = format!("submitted app={app_id} gpu={gpu}");
        host("info", format!("run={id} {submitted}"));
        if log.writer.enabled("info") {
            let name = log.text(app["name"].as_str().unwrap_or(app_id));
            log.writer.line("info", format!("{submitted} name={name}"));
            log.parameters(params);
        }
        log
    }

    // Sanitize values before adding field names so JSON and credentials are
    // caught in isolation and a private value does not erase its neighbors.
    fn text(&self, text: &str) -> String {
        if self
            .secrets
            .iter()
            .any(|s| !s.is_empty() && text.contains(s))
        {
            return "[redacted]".into();
        }
        sanitize(text)
    }

    fn scalar(&self, value: &Value) -> String {
        match value {
            Value::String(s) if s.len() <= 4096 && !s.contains(['\n', '\r']) => self.text(s),
            Value::Number(_) | Value::Bool(_) | Value::Null => value.to_string(),
            _ => "[omitted]".into(),
        }
    }

    fn parameters(&self, params: &Value) {
        // Only resolved, declared parameters. No raw request, inputs, settings,
        // environment, provider context or retry tokens.
        for (key, field) in object(&self.app["params"]) {
            let Some(value) = params.get(key) else {
                continue;
            };
            if field["secret"] == true || field["remember"] == false || sensitive(key) {
                self.writer
                    .line("info", format!("param [redacted] ({key})"));
                continue;
            }
            let shown = if field["control"] == "multiline" || field["type"] == "json" {
                "[omitted]".into()
            } else if let Some(values) = value.as_array() {
                if values.len() > 32 {
                    format!("[{} values]", values.len())
                } else {
                    let parts: Vec<_> = values.iter().map(|v| self.scalar(v)).collect();
                    format!("[{}]", parts.join(", "))
                }
            } else {
                self.scalar(value)
            };
            let mut line = format!("param {key}={shown}");
            if let Some(label) = field["label"]
                .as_str()
                .filter(|s| !s.eq_ignore_ascii_case(key))
            {
                line.push_str(&format!(" ({})", self.text(label)));
            }
            self.writer.line("info", line);
        }
    }

    pub(crate) fn event(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("log") => self.writer.line(
                event["level"].as_str().unwrap_or("info"),
                event["message"].as_str().unwrap_or_default(),
            ),
            Some("queue") => {
                let msg = format!(
                    "queue {} position={} wait_ms={} {}",
                    event["state"].as_str().unwrap_or_default(),
                    event["position"],
                    event["waitMs"],
                    event["reason"].as_str().unwrap_or_default()
                );
                self.writer.line("info", &msg);
                host("info", format!("run={} {msg}", self.id));
            }
            Some("started") => self.writer.line("info", "started"),
            Some("item") if self.writer.enabled("error") => self.item(&event["value"], false),
            Some("output" | "append") if self.writer.enabled("info") => {
                if let Some(key) = event["key"].as_str() {
                    let value = if event["type"] == "append" {
                        &event["part"]
                    } else {
                        &event["value"]
                    };
                    self.paths(key, value);
                }
            }
            _ => {}
        }
    }

    fn output(&mut self, path: &str) {
        if !self.outputs.contains(path)
            && self
                .writer
                .result("info", &format!("output {}", self.text(path)))
        {
            self.outputs.insert(path.to_owned());
        }
    }

    fn paths(&mut self, key: &str, value: &Value) {
        let Some(field) = self.app["outputs"].get(key) else {
            return;
        };
        // Never serialize output bodies. Only collect declared file and
        // directory fields, including links in rows and nested objects.
        let mut paths = Vec::new();
        output_paths(field, value, &mut paths);
        for path in paths {
            self.output(path);
        }
    }

    fn item(&mut self, item: &Value, final_snapshot: bool) {
        self.item_status(item, final_snapshot);
        if self.writer.enabled("info") {
            for path in array(&item["artifacts"]).filter_map(Value::as_str) {
                self.output(path);
            }
        }
    }

    fn item_status(&mut self, item: &Value, final_snapshot: bool) {
        let Some(id) = item["id"].as_str() else {
            return;
        };
        let label = item["label"].as_str().map(|s| self.text(s));
        let source = item["source"].as_str().map(|s| {
            let path = Path::new(s);
            if path.has_root() || path.extension().is_some() {
                self.text(s)
            } else {
                String::new()
            }
        });
        let entry = self.items.entry(id.to_owned()).or_default();
        if let Some(label) = label {
            entry.label = Some(label);
        }
        if let Some(source) = source {
            entry.source = Some(source);
        }
        let (level, status) = match item["status"].as_str() {
            Some("failed") => ("error", "failed"),
            Some("cancelled") => ("warning", "cancelled"),
            Some("success") => ("info", "success"),
            Some("skipped") => ("info", "skipped"),
            // A failed invocation may leave pending or running entries.
            Some("pending" | "running") if final_snapshot => ("warning", "incomplete"),
            _ => return,
        };
        if !self.writer.enabled(level) {
            return;
        }
        let mut details = Vec::new();
        if let Some(label) = entry.label.as_deref().filter(|s| !s.is_empty()) {
            details.push(label.to_owned());
        }
        if let Some(source) = entry.source.as_deref().filter(|s| !s.is_empty())
            && entry.label.as_deref() != Some(source)
        {
            details.push(source.to_owned());
        }
        if details.is_empty() {
            details.push(self.text(id));
        }
        if let Some(message) = item["message"].as_str().filter(|s| !s.is_empty()) {
            details.push(self.text(message));
        }
        let details = details.join(" · ");
        let entry = self.items.get_mut(id).unwrap();
        let line = match &entry.recorded {
            Some((old, prior)) if *old == status && *prior == details => return,
            Some((old, _)) => format!("item correction {old} -> {status}: {details}"),
            None => format!("item {status}: {details}"),
        };
        // Leave a shed entry eligible for the final reconciliation pass.
        if self.writer.result(level, &line) {
            entry.recorded = Some((status, details));
        }
    }

    fn results(&mut self, result: &Value) {
        // Reconcile the runner's authoritative state, including cancellations
        // and files returned directly instead of streamed as events.
        for item in array(&result["items"]) {
            self.item(item, true);
        }
        if !self.writer.enabled("info") {
            return;
        }
        for (key, value) in object(&result["outputs"]) {
            self.paths(key, value);
        }
        let mut summary = String::new();
        for (key, value) in object(&result["summary"]) {
            if sensitive(key)
                || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || self
                    .secrets
                    .iter()
                    .any(|s| !s.is_empty() && key.contains(s))
            {
                continue;
            }
            if value.is_number() || value.is_boolean() || self.app["summary"].get(key).is_some() {
                summary.push_str(&format!(" {key}={}", self.scalar(value)));
            }
        }
        if !summary.is_empty() {
            self.writer.terminal("info", &format!("summary{summary}"));
        }
    }

    pub(crate) fn finish(mut self, result: &Value) {
        if self.writer.enabled("error") {
            self.results(result);
        }
        let status = result["status"].as_str().unwrap_or("failed");
        let level = match status {
            "success" | "skipped" => "info",
            "failed" => "error",
            _ => "warning",
        };
        let line = format!(
            "{status} duration_ms={} wait_ms={}",
            result["durationMs"], result["queueMs"]
        );
        if status == "skipped"
            && let Some(message) = result["message"].as_str()
        {
            self.writer
                .terminal("info", &format!("skip: {}", self.text(message)));
        }
        if let Some(message) = result["error"]["message"].as_str() {
            self.writer.terminal(
                "error",
                &format!(
                    "{}: {message}",
                    result["error"]["code"].as_str().unwrap_or("error")
                ),
            );
        }
        host(level, format!("run={} {line}", self.id));
        let elapsed = result["durationMs"]
            .as_u64()
            .unwrap_or_default()
            .saturating_add(result["queueMs"].as_u64().unwrap_or_default());
        self.writer.terminal(
            level,
            &format!(
                "{line} elapsed={:02}:{:02}:{:02}.{:03}",
                elapsed / 3_600_000,
                elapsed / 60_000 % 60,
                elapsed / 1000 % 60,
                elapsed % 1000
            ),
        );
    }
}
