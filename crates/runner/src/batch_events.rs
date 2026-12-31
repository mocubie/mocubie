//! Keep each main's streams and return object in a separate validation state.
//! Only finalized item events are visible outside the batch (never overwrite
//! a previous file's outputs by sending an unscoped output event).
use super::{State, progress, required};
use crate::transport::Completion;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Default)]
pub(crate) struct BatchEvents {
    current: Option<State>,
    row: Value,
    index: u64,
    total: u64,
    invalid_output: Option<String>,
    fraction: f64,
}

impl BatchEvents {
    fn progress(&self, fraction: f64, message: &Value) -> Value {
        json!({"type":"progress", "message":message,
            "value":self.index as f64 + fraction, "total":self.total})
    }

    pub fn apply(
        &mut self,
        run: &mut State,
        app: &Value,
        mut event: Value,
        temp: &Path,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Option<Value>> {
        match required(&event, "type")? {
            "begin" => {
                ensure!(self.current.is_none(), "Item already running");
                self.index = event["index"].as_u64().context("Expected batch index")?;
                self.total = event["total"].as_u64().context("Expected batch size")?;
                ensure!(self.index < self.total, "Invalid batch position");
                self.row = event["value"].take();
                run.item(&self.row, temp)?;
                self.current = Some(State::default());
                emit(json!({"type":"item","value":self.row}));
                self.fraction = 0.;
                if event["stopped"] != true {
                    emit(self.progress(0., &self.row["label"]));
                }
            }
            "done" => {
                let status = required(&event, "status")?;
                ensure!(
                    matches!(status, "success" | "failed" | "skipped"),
                    "Invalid completion"
                );
                let failed = self.finish(run, &app["outputs"], temp, &event, emit)?;
                if event["stopped"] != true {
                    emit(self.progress(1., &self.row["label"]));
                }
                if event["check"] == true {
                    return Ok(Some(json!({"failed":failed})));
                }
            }
            "item" => bail!("Automatic batch items belong to the host"),
            "output" | "append" => {
                let current = self
                    .current
                    .as_mut()
                    .context("Outputs require an active item")?;
                if let Err(error) = current.apply(app, &event, temp) {
                    self.invalid_output
                        .get_or_insert_with(|| format!("{error:#}"));
                }
            }
            "summary" if self.current.is_some() => {
                self.current.as_mut().unwrap().apply(app, &event, temp)?;
            }
            "progress" if self.current.is_some() => {
                progress(&event)?;
                let fraction =
                    event["value"].as_f64().unwrap_or(0.) / event["total"].as_f64().unwrap_or(1.);
                self.fraction = self.fraction.max(fraction);
                emit(self.progress(self.fraction, &event["message"]));
            }
            _ => {
                if event["type"] == "details" && self.current.is_some() {
                    let id = required(&event["value"], "id")?;
                    event["value"]["id"] = json!(format!("{}:{id}", self.index));
                }
                run.apply(app, &event, temp)?;
                emit(event);
            }
        }
        Ok(None)
    }

    pub fn interrupted(
        &mut self,
        run: &mut State,
        fields: &Value,
        temp: &Path,
        completion: &Completion,
        emit: &mut dyn FnMut(Value),
    ) -> Result<()> {
        if self.current.is_some() {
            let event = match completion {
                Completion::Cancelled => json!({"status":"running"}),
                Completion::Failure(error) => json!({"status":"failed","message":error["message"]}),
                Completion::Return(_) | Completion::Skipped(_) => bail!("Missing item completion"),
            };
            self.finish(run, fields, temp, &event, emit)?;
        }
        Ok(())
    }

    fn finish(
        &mut self,
        run: &mut State,
        fields: &Value,
        temp: &Path,
        event: &Value,
        emit: &mut dyn FnMut(Value),
    ) -> Result<bool> {
        let mut item = self.current.take().context("Item has not started")?;
        let mut row = self.row.clone();
        row["status"] = event["status"].clone();
        for key in ["message", "error"] {
            if let Some(v) = event.get(key) {
                row[key] = v.clone();
            }
        }
        if row["status"] == "success"
            && let Err(error) = item.finish(fields, event["value"].clone(), temp)
        {
            self.invalid_output
                .get_or_insert_with(|| format!("{error:#}"));
        }
        if let Some(message) = self.invalid_output.take()
            && row["status"] != "running"
        {
            row["status"] = json!("failed");
            row["message"] = json!(message);
            row["error"] = json!({"code":"invalid_output","message":message});
        }
        let failed = row["status"] == "failed";
        let mut result =
            json!({"status":if row["status"] == "success" {"success"} else {"failed"}});
        item.publish(&mut result, fields, temp);
        let mut paths = Vec::new();
        for (key, value) in result["outputs"].as_object().unwrap() {
            mocubie_manifest::output_paths(&fields[key], value, &mut paths);
        }
        let mut seen = std::collections::HashSet::new();
        // Output tables can refer back to the original input alongside generated files.
        paths.retain(|path| Some(*path) != row["source"].as_str() && seen.insert(*path));
        row["artifacts"] = json!(paths);
        row["outputs"] = result["outputs"].take();
        let summary = result["summary"].take();
        if !summary.as_object().unwrap().is_empty() {
            let mut totals = summary.clone();
            for (key, value) in totals.as_object_mut().unwrap() {
                if let Some(old) = run.summary.get(key) {
                    if let (Some(left), Some(right)) = (old.as_u64(), value.as_u64()) {
                        *value = json!(left.checked_add(right).context("Batch metric overflow")?);
                    } else if let (Some(left), Some(right)) = (old.as_f64(), value.as_f64()) {
                        ensure!((left + right).is_finite(), "Batch metric overflow");
                        *value = json!(left + right);
                    }
                }
            }
            row["summary"] = summary;
            run.record_summary(&totals)?;
            emit(json!({"type":"summary","value":totals}));
        }
        run.item(&row, temp)?;
        emit(json!({"type":"item","value":row}));
        Ok(failed)
    }
}
