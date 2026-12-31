//! Keep the source snapshot intact and ask the host for exactly the failed item keys.
use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Retry {
    submitted: Option<Value>,
    pub draft: Option<Value>,
    pub unavailable: Option<&'static str>,
}

const UNSUPPORTED: &str =
    "This app cannot isolate failed items. Copy the failure report to review them.";
const AMBIGUOUS: &str =
    "Some items share a source or retry key. Retrying could repeat completed work.";
const UNMAPPED: &str = "Some failed items cannot be matched to the original inputs. Copy the failure report to review them.";

impl Results {
    pub(crate) fn remember_batch(&mut self, app: &Value, request: &Value) {
        if manifest::batch_input(app).is_none() {
            return;
        }
        let mut snapshot = json!({"inputs":request["inputs"],"params":request["params"]});
        if let Some(keys) = request.get("retryItems") {
            snapshot["retryItems"] = keys.clone();
        }
        self.retry.submitted = Some(snapshot);
    }

    pub(super) fn item_reason<'a>(&'a self, row: &'a Value) -> Option<&'a str> {
        row["message"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                (row["status"] == "failed").then(|| {
                    self.final_value["error"]["message"]
                        .as_str()
                        .filter(|v| !v.trim().is_empty())
                        .unwrap_or_else(|| t("No reason was reported."))
                })
            })
    }

    pub(crate) fn failed_report(&self) -> String {
        self.rows
            .iter()
            .filter(|row| row["status"] == "failed")
            .map(|row| {
                let value = |key: &str| row[key].as_str().filter(|v| !v.is_empty());
                let source = value("source").or_else(|| value("id")).unwrap_or_default();
                let mut label = source.to_owned();
                if let Some(detail) = value("label")
                    && detail != source
                    && Path::new(source).file_name().and_then(|s| s.to_str()) != Some(detail)
                {
                    label.push_str(" · ");
                    label.push_str(detail);
                }
                let reason = self.item_reason(row).unwrap_or_default();
                // One clipboard line per item, including a distinct track label.
                let cell = |v: &str| v.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ");
                format!("{}\t{}", cell(&label), cell(reason))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Retry {
    pub fn finish(&mut self, rows: &[Value], authoritative: bool) {
        let submitted = self.submitted.take();
        if !rows.iter().any(|row| row["status"] == "failed") {
            return;
        }
        if !authoritative
            || rows
                .iter()
                .any(|row| matches!(row["status"].as_str(), Some("pending" | "running")))
        {
            self.unavailable = Some(
                "This run has incomplete item results. Review the failure report before running again.",
            );
            return;
        }
        let result = submitted
            .ok_or(UNSUPPORTED)
            .and_then(|request| failed_items(request, rows));
        match result {
            Ok(request) => self.draft = Some(request),
            Err(reason) => self.unavailable = Some(reason),
        }
    }
}

type Draft = std::result::Result<Value, &'static str>;

fn failed_items(mut request: Value, rows: &[Value]) -> Draft {
    // A retry of a retry must be a subset of the most recent selection.
    let previous = request.get("retryItems").map(|items| {
        array(items)
            .iter()
            .filter_map(Value::as_str)
            .collect::<HashSet<_>>()
    });
    let mut keys = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let Some(key) = row["retryKey"]
            .as_str()
            .filter(|key| !key.trim().is_empty())
        else {
            if row["status"] == "failed" {
                return Err(UNMAPPED);
            }
            continue;
        };
        if !seen.insert(key) {
            return Err(AMBIGUOUS);
        }
        if row["status"] == "failed" {
            if previous.as_ref().is_some_and(|keys| !keys.contains(key)) {
                return Err(UNMAPPED);
            }
            keys.push(key);
        }
    }
    if keys.is_empty() {
        return Err(UNMAPPED);
    }
    request["retryItems"] = json!(keys);
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::{Results, array, failed_items, json};

    #[test]
    fn retry_keeps_every_source_and_only_the_failed_keys() {
        let request = json!({"inputs":{"files":["b","c","a"], "mask":"overlay"},"params":{"quality":0},"settings":{"key":"private"}});
        let app = json!({"batch":{"input":"inputs.files"}});
        let items = json!([
            {"id":"1","source":"a","status":"failed","retryKey":"one","message":"missing"},
            {"id":"2","source":"c","status":"success","retryKey":"two","artifacts":["done"]},
            {"id":"3","source":"b","status":"failed","retryKey":"three"}
        ]);
        let mut result = Results::default();
        result.remember_batch(&app, &request);
        result.accept(json!({"type":"result","value":{"status":"partial","items":items}}));
        assert_eq!(
            result.retry.draft,
            Some(
                json!({"inputs":request["inputs"],"params":{"quality":0},"retryItems":["one","three"]})
            )
        );
        assert!(result.failed_report().starts_with("a\tmissing\nb\t"));
    }

    #[test]
    fn ordinary_item_reports_cannot_launch_a_partial_run() {
        let mut result = Results::default();
        result.remember_batch(
            &json!({"inputs":{"images":{"type":"file","multiple":true}}}),
            &json!({"inputs":{"images":["a","b"]}}),
        );
        result.accept(json!({"type":"result","value":{"status":"partial","items":[
            {"id":"1","source":"a","status":"failed","retryKey":"one"}
        ]}}));
        assert!(result.retry.draft.is_none());
    }

    #[test]
    fn retry_keeps_directory_parameters_and_selects_only_failed_files() {
        let mut result = Results::default();
        let app = json!({"batch":{"input":"inputs.dir"}});
        let request =
            json!({"inputs":{"dir":"folder"},"params":{"recursive":true},"retryItems":["1","2"]});
        result.remember_batch(&app, &request);
        result.accept(json!({"type":"result","value":{"status":"partial","items":[
            {"source":"one","retryKey":"1","status":"success"},
            {"source":"two","retryKey":"2","status":"failed","message":"bad\nstream"},
            {"source":"three","retryKey":"3","status":"skipped"}
        ]}}));
        assert_eq!(result.failed_report(), "two\tbad stream");
        assert_eq!(
            result.retry.draft,
            Some(json!({"inputs":{"dir":"folder"},"params":{"recursive":true},"retryItems":["2"]}))
        );
    }

    #[test]
    fn retry_never_broadens_a_previous_selection() {
        let rows = json!([{"status":"failed","retryKey":"new"}]);
        assert!(failed_items(json!({"retryItems":["original"]}), array(&rows)).is_err());
    }

    #[test]
    fn interrupted_run_keeps_report_but_cannot_retry_provisional_rows() {
        let mut result = Results::default();
        result.remember_batch(&json!({"batch":{"input":"inputs.dir"}}), &json!({}));
        result
            .accept(json!({"type":"item","value":{"id":"file","status":"failed","retryKey":"k"}}));
        result.accept(
            json!({"type":"result","value":{"status":"failed","error":{"message":"Worker lost"}}}),
        );
        assert_eq!(result.failed_report(), "file\tWorker lost");
        assert!(result.retry.draft.is_none());
        assert!(result.retry.unavailable.is_some());
    }

    #[test]
    fn reject_duplicate_or_missing_retry_keys() {
        for rows in [
            json!([{"status":"failed"}]),
            json!([{"status":"failed","retryKey":"a"},{"status":"success","retryKey":"a"}]),
            json!([{"status":"failed","retryKey":"a"},{"status":"failed"}]),
            json!([{"status":"skipped","retryKey":"a"}]),
        ] {
            assert!(failed_items(json!({}), array(&rows)).is_err());
        }
    }
}
