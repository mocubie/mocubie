//! Validate host events before publishing them. The only source of batch
//! counters is the latest status of each distinct item.

#[path = "batch_events.rs"]
mod batch_events;
pub(crate) use batch_events::BatchEvents;

use anyhow::{Context, Result, bail, ensure};
use mocubie_manifest::validate_value;
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

type Object = Map<String, Value>;

#[derive(Default)]
pub(crate) struct State {
    outputs: Object,
    items: Object,
    summary: Object,
    unfinished_text: HashSet<String>,
}

fn required<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Expected nonempty {key}"))
}

fn persistent(value: &Value, temp: &Path) -> Result<()> {
    let path = Path::new(value.as_str().context("Expected an artifact path")?);
    ensure!(path.is_absolute(), "Artifact path must be absolute");
    let real = path.canonicalize().context("Artifact is unavailable")?;
    ensure!(
        !real.starts_with(temp),
        "Artifact is in the temporary directory"
    );
    Ok(())
}

fn check_paths(field: &Value, value: &Value, temp: &Path) -> Result<()> {
    if value.is_null() {
        return Ok(());
    }
    if field["multiple"] == true {
        let mut single = field.clone();
        single["multiple"] = Value::Bool(false);
        for item in value.as_array().context("Expected multiple values")? {
            check_paths(&single, item, temp)?;
        }
    } else {
        match field["type"].as_str() {
            Some("file" | "directory") | None if !field["type"].is_null() => {
                persistent(value, temp)?
            }
            Some("array") => {
                for item in value.as_array().context("Expected an array")? {
                    check_paths(&field["items"], item, temp)?;
                }
            }
            Some("object") => check_properties(&field["properties"], value, temp)?,
            Some("table") => {
                for row in value.as_array().context("Expected table rows")? {
                    check_properties(&field["columns"], row, temp)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_properties(properties: &Value, value: &Value, temp: &Path) -> Result<()> {
    for (key, field) in properties.as_object().into_iter().flatten() {
        if let Some(property) = value.get(key) {
            check_paths(field, property, temp)?;
        }
    }
    Ok(())
}

fn counter(status: &str) -> Option<&'static str> {
    match status {
        "success" => Some("succeeded"),
        "skipped" => Some("skipped"),
        "failed" => Some("failed"),
        _ => None,
    }
}

fn progress(data: &Value) -> Result<()> {
    required(data, "message")?;
    if data.get("value").is_some() || data.get("total").is_some() {
        let current = data["value"]
            .as_f64()
            .context("Missing numeric progress value")?;
        let total = data["total"]
            .as_f64()
            .context("Missing numeric progress total")?;
        ensure!(
            total > 0.0 && (0.0..=total).contains(&current),
            "Progress outside its range"
        );
    }
    Ok(())
}

impl State {
    fn init_counters(&mut self) {
        for key in ["total", "succeeded", "skipped", "failed"] {
            self.summary.insert(key.into(), json!(0));
        }
    }

    fn item(&mut self, data: &Value, temp: &Path) -> Result<()> {
        let id = required(data, "id")?;
        let status = required(data, "status")?;
        ensure!(
            matches!(
                status,
                "pending" | "running" | "success" | "skipped" | "failed"
            ),
            "Invalid item status"
        );
        for key in ["source", "label", "message"] {
            if let Some(value) = data.get(key) {
                ensure!(value.is_string(), "Invalid item {key}");
            }
        }
        if data.get("retryKey").is_some() {
            ensure!(
                !required(data, "retryKey")?.trim().is_empty(),
                "Invalid item retryKey"
            );
        }
        if let Some(paths) = data.get("artifacts") {
            for path in paths.as_array().context("Expected artifact list")? {
                persistent(path, temp)?;
            }
        }
        if self.items.is_empty() {
            self.init_counters();
        }
        let mut item = data.clone();
        if let Some(old) = self.items.get(id) {
            if let (Some(before), Some(after)) = (old.get("retryKey"), item.get("retryKey")) {
                ensure!(before == after, "An item's retry key cannot change");
            }
            if let Some(previous) = old["status"].as_str().and_then(counter) {
                ensure!(
                    counter(status).is_some(),
                    "A completed item cannot be reopened"
                );
                self.summary[previous] = json!(self.summary[previous].as_u64().unwrap() - 1);
            }
            for key in ["source", "label", "artifacts", "retryKey"] {
                if item.get(key).is_none() && old.get(key).is_some() {
                    item[key] = old[key].clone();
                }
            }
        }
        if let Some(key) = counter(status) {
            self.summary[key] = json!(self.summary[key].as_u64().unwrap() + 1);
        }
        self.items.insert(id.into(), item);
        self.summary["total"] = json!(self.items.len());
        Ok(())
    }

    fn record_summary(&mut self, value: &Value) -> Result<()> {
        let summary = value.as_object().context("Expected summary object")?;
        for (key, value) in summary {
            ensure!(
                !value.is_array() && !value.is_object(),
                "Summary values must be scalar"
            );
            ensure!(
                self.items.is_empty()
                    || !matches!(key.as_str(), "total" | "succeeded" | "skipped" | "failed"),
                "Batch counters belong to the host"
            );
        }
        self.summary.extend(summary.clone());
        Ok(())
    }

    fn replace(&mut self, fields: &Value, key: &str, value: Value, temp: &Path) -> Result<()> {
        let field = fields
            .get(key)
            .with_context(|| format!("Undeclared output {key}"))?;
        validate_value(field, &value, true).with_context(|| format!("Invalid output {key}"))?;
        check_paths(field, &value, temp)?;
        self.outputs.insert(key.into(), value);
        self.unfinished_text.remove(key);
        Ok(())
    }

    fn append(&mut self, fields: &Value, key: &str, part: &Value, temp: &Path) -> Result<()> {
        let field = fields
            .get(key)
            .with_context(|| format!("Undeclared output {key}"))?;
        if field["multiple"] == true || matches!(field["type"].as_str(), Some("array" | "table")) {
            // Only check this chunk here. Constraints on the combined length
            // and uniqueness are checked once when the app finishes.
            let mut chunk = field.clone();
            let schema = chunk.as_object_mut().unwrap();
            schema.remove("minItems");
            schema.remove("const");
            validate_value(&chunk, part, true)?;
            check_paths(field, part, temp)?;
            let parts = part.as_array().context("Expected array chunk")?;
            let rows = self
                .outputs
                .entry(key)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .context("Cannot append rows to a non-array")?;
            rows.extend_from_slice(parts);
        } else {
            ensure!(field["type"] == "string", "Cannot append to output {key}");
            let text = part.as_str().context("Expected a text fragment")?;
            let Value::String(buffer) = self.outputs.entry(key).or_insert_with(|| json!("")) else {
                bail!("Cannot append text to a non-string")
            };
            buffer.push_str(text);
            self.unfinished_text.insert(key.into());
        }
        Ok(())
    }

    pub fn apply(&mut self, app: &Value, event: &Value, temp: &Path) -> Result<()> {
        let data = &event["value"];
        match required(event, "type")? {
            "progress" => progress(event)?,
            "log" => {
                ensure!(event["message"].is_string(), "Expected a log message");
                ensure!(
                    matches!(
                        event["level"].as_str(),
                        Some("debug" | "info" | "warning" | "error")
                    ),
                    "Invalid log level"
                );
            }
            "details" => {
                required(data, "id")?;
                required(data, "title")?;
                ensure!(data["text"].is_string(), "Expected details text");
            }
            "item" => {
                ensure!(
                    !app["batch"].is_object(),
                    "Automatic batch items belong to the host"
                );
                ensure!(
                    data.get("outputs").is_none() && data.get("retryKey").is_none(),
                    "Only the host can attach outputs or retry keys to items"
                );
                self.item(data, temp)?;
            }
            "summary" => self.record_summary(data)?,
            "output" => self.replace(
                &app["outputs"],
                required(event, "key")?,
                event.get("value").context("Missing output")?.clone(),
                temp,
            )?,
            "append" => self.append(
                &app["outputs"],
                required(event, "key")?,
                &event["part"],
                temp,
            )?,
            other => bail!("Unknown event {other}"),
        }
        Ok(())
    }

    pub fn finish(&mut self, fields: &Value, returned: Value, temp: &Path) -> Result<()> {
        match returned {
            Value::Object(values) => {
                for (key, value) in values {
                    self.replace(fields, &key, value, temp)?;
                }
            }
            Value::Null => {}
            _ => bail!("Expected an output object"),
        }
        ensure!(
            self.items
                .values()
                .all(|item| item["status"].as_str().and_then(counter).is_some()),
            "Application returned with unfinished items"
        );
        if self.batch_status() != "failed" {
            for (key, field) in fields.as_object().into_iter().flatten() {
                if let Some(value) = self.outputs.get(key) {
                    validate_value(field, value, true)
                        .with_context(|| format!("Invalid output {key}"))?;
                    check_paths(field, value, temp)?;
                } else {
                    ensure!(field["required"] == false, "Missing required output {key}");
                }
            }
        }
        Ok(())
    }

    pub fn batch_status(&self) -> &'static str {
        if self.items.is_empty() || self.summary["failed"] == 0 {
            "success"
        } else if self.summary["succeeded"] == 0 {
            "failed"
        } else {
            "partial"
        }
    }

    pub fn finish_batch(&mut self, values: Value, temp: &Path) -> Result<()> {
        self.finish(&Value::Null, values, temp)?;
        if self.items.is_empty() {
            self.init_counters();
        }
        Ok(())
    }

    pub fn publish(mut self, result: &mut Value, fields: &Value, temp: &Path) {
        if result["status"] == "cancelled" {
            for item in self.items.values_mut() {
                if matches!(item["status"].as_str(), Some("pending" | "running")) {
                    item["status"] = json!("cancelled");
                }
            }
        }
        if matches!(
            result["status"].as_str(),
            Some("failed" | "cancelled" | "skipped")
        ) {
            self.outputs.retain(|key, value| {
                !self.unfinished_text.contains(key)
                    && validate_value(&fields[key], value, true).is_ok()
                    && check_paths(&fields[key], value, temp).is_ok()
            });
        }
        result["outputs"] = Value::Object(self.outputs);
        result["summary"] = Value::Object(self.summary);
        if !self.items.is_empty() {
            result["items"] = Value::Array(self.items.into_iter().map(|(_, v)| v).collect());
        }
    }
}

pub(crate) fn temp_path(ctx: &Value) -> Result<PathBuf> {
    Ok(Path::new(ctx["paths"]["temp"].as_str().context("Missing temp path")?).canonicalize()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_needs_either_both_numbers_or_neither() {
        assert!(progress(&json!({"message":"Reading"})).is_ok());
        assert!(progress(&json!({"message":"Reading","value":0,"total":3})).is_ok());
        for event in [
            json!({"message":"Reading","total":3}),
            json!({"message":"Reading","value":0,"total":0}),
            json!({"message":"Reading","value":4,"total":3}),
            json!({"message":"Reading","value":-1,"total":3}),
        ] {
            assert!(progress(&event).is_err());
        }
    }

    #[test]
    fn item_retry_key_is_stable_across_updates() {
        let mut state = State::default();
        let temp = Path::new("");
        state
            .item(&json!({"id":"a","status":"running","retryKey":"a:1"}), temp)
            .unwrap();
        assert!(
            state
                .item(&json!({"id":"a","status":"success","retryKey":"a:2"}), temp)
                .is_err()
        );
        assert!(
            state
                .item(&json!({"id":"b","status":"failed","retryKey":" "}), temp)
                .is_err()
        );
        state
            .item(&json!({"id":"a","status":"failed"}), temp)
            .unwrap();
        assert_eq!(state.items["a"]["retryKey"], "a:1");
    }

    #[test]
    fn batch_status_only_counts_the_latest_state() {
        let mut state = State::default();
        let temp = Path::new("");
        state
            .item(&json!({"id":"x","status":"pending"}), temp)
            .unwrap();
        assert!(state.finish(&Value::Null, Value::Null, temp).is_err());
        state
            .item(&json!({"id":"x","status":"skipped"}), temp)
            .unwrap();
        assert_eq!(state.batch_status(), "success");
        state
            .item(&json!({"id":"y","status":"failed"}), temp)
            .unwrap();
        assert_eq!(state.batch_status(), "failed");
        assert!(
            state
                .item(&json!({"id":"x","status":"running"}), temp)
                .is_err()
        );
        assert!(state.record_summary(&json!({"failed":0})).is_err());
        state
            .item(&json!({"id":"x","status":"success"}), temp)
            .unwrap();
        assert_eq!(state.batch_status(), "partial");
        assert_eq!(state.summary["total"], 2);
        assert_eq!(state.summary["skipped"], 0);
    }

    #[test]
    fn table_links_require_persistent_absolute_locations_in_streams_and_results() {
        let fields = json!({"matches":{"type":"table","columns":{
            "location":{"type":["file","directory"]}
        }}});
        let file = std::env::current_exe().unwrap().canonicalize().unwrap();
        let folder = file.parent().unwrap();
        let temp = folder.join("scratch");
        let rows = json!([{"location":file},{"location":folder}]);
        let mut state = State::default();
        state.append(&fields, "matches", &rows, &temp).unwrap();
        state.finish(&fields, Value::Null, &temp).unwrap();
        assert_eq!(state.outputs["matches"], rows);
        for invalid in [
            json!("relative.txt"),
            json!(folder.join("missing-file")),
            json!(42),
        ] {
            let row = json!([{"location":invalid}]);
            assert!(state.append(&fields, "matches", &row, &temp).is_err());
            assert!(state.replace(&fields, "matches", row, &temp).is_err());
        }
        assert!(state.append(&fields, "matches", &rows, folder).is_err());
        assert!(state.finish(&fields, Value::Null, folder).is_err());
    }

    #[test]
    fn click_action_does_not_change_file_and_directory_validation() {
        let file = std::env::current_exe().unwrap().canonicalize().unwrap();
        let folder = file.parent().unwrap();
        let temp = folder.join("scratch");
        for action in ["reveal", "open"] {
            let fields = json!({
                "files":{"type":"file","multiple":true,"clickAction":action},
                "folder":{"type":"directory","clickAction":action},
                "matches":{"type":"table","columns":{
                    "file":{"type":"file","clickAction":action},
                    "folder":{"type":"directory","clickAction":action}
                }}
            });
            let mut state = State::default();
            state
                .append(&fields, "files", &json!([file]), &temp)
                .unwrap();
            state
                .replace(&fields, "folder", json!(folder), &temp)
                .unwrap();
            assert!(
                state
                    .append(&fields, "files", &json!([folder]), &temp)
                    .is_err()
            );
            assert!(
                state
                    .replace(&fields, "folder", json!(file), &temp)
                    .is_err()
            );
            let rows = json!([{"file":file, "folder":folder}]);
            state.append(&fields, "matches", &rows, &temp).unwrap();
            for invalid in [
                json!([{"file":folder, "folder":folder}]),
                json!([{"file":file, "folder":file}]),
            ] {
                assert!(state.replace(&fields, "matches", invalid, &temp).is_err());
            }
        }
    }

    #[test]
    fn reject_unknown_or_incomplete_outputs_and_temporary_files() {
        let fields = json!({"count":{"type":"integer"},"report":{"type":"file","required":false}});
        let mut state = State::default();
        let file = std::env::current_exe().unwrap().canonicalize().unwrap();
        let temp = file.parent().unwrap();
        assert!(state.finish(&fields, json!({}), temp).is_err());
        assert!(state.finish(&fields, json!({"other":0}), temp).is_err());
        assert!(state.finish(&fields, json!({"count":"bad"}), temp).is_err());
        assert!(state.replace(&fields, "report", json!(file), temp).is_err());
        assert!(state.append(&fields, "count", &json!(1), temp).is_err());
        assert!(state.finish(&fields, json!({"count":0}), temp).is_ok());
    }
}
