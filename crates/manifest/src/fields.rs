use std::{collections::HashSet, path::Path};

use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::{elements, entries};

/// File, directory or mixed file/directory selection, including multiple paths.
pub fn is_path_field(field: &Value) -> bool {
    field["type"] == "file" || field["type"] == "directory" || field["type"].is_array()
}

pub fn output_paths<'a>(field: &Value, value: &'a Value, paths: &mut Vec<&'a str>) {
    if value.is_null() {
        return;
    }
    if let Some(items) = value.as_array() {
        let element = if field["type"] == "array" {
            &field["items"]
        } else {
            field
        };
        for item in items {
            output_paths(element, item, paths);
        }
    } else if value.is_object() {
        let fields = if field["type"] == "table" {
            &field["columns"]
        } else {
            &field["properties"]
        };
        for (key, child) in entries(fields) {
            output_paths(child, &value[key], paths);
        }
    } else if field["type"] == "file" || field["type"] == "directory" || field["type"].is_array() {
        paths.extend(value.as_str());
    }
}

fn short_id(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    })
}

pub(crate) fn fill_option_label(item: &mut Value) {
    if item.get("label").is_none() {
        let text = match &item["value"] {
            Value::String(s) => s.clone(),
            Value::Number(n) if n.is_f64() => n.as_f64().unwrap().to_string(),
            v => v.to_string(),
        };
        item["label"] = Value::String(text);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceKind {
    Declaration,
    Display,
    Provider,
}

fn check_choices(items: &[Value], kind: ChoiceKind) -> Result<()> {
    let provider = kind == ChoiceKind::Provider;
    let mut ids = HashSet::new();
    let mut values = HashSet::new();
    for (i, item) in items.iter().enumerate() {
        let value = item
            .get("value")
            .with_context(|| format!("options[{i}]: missing value"))?;
        if provider {
            ensure!(
                item.get("label").is_some(),
                "options[{i}]: missing provider label"
            );
        } else {
            let id = short_id(&item["id"])
                .with_context(|| format!("options[{i}]: missing or invalid option id"))?;
            ensure!(ids.insert(id), "options[{i}]: duplicate option id {id}");
        }
        if let Some(label) = item.get("label") {
            ensure!(
                label.as_str().is_some_and(
                    |s| !s.trim().is_empty() || (kind == ChoiceKind::Display && label == value)
                ),
                "options[{i}]: expected a nonempty option label"
            );
        }
        ensure!(
            entries(item)
                .all(|(k, _)| matches!(k.as_str(), "value" | "label") || (!provider && k == "id")),
            "options[{i}]: unexpected option property"
        );
        ensure!(values.insert(value), "options[{i}]: duplicate option value");
    }
    Ok(())
}

/// Return display-ready static records in declaration order. Providers are
/// evaluated separately and never participate in static ID lookups.
pub fn options(field: &Value) -> Result<Vec<Value>> {
    let Some(options) = field.get("options") else {
        return Ok(Vec::new());
    };
    if options.get("provider").is_some() {
        return Ok(Vec::new());
    }
    let items = options
        .as_array()
        .context("expected a static option list")?;
    check_choices(items, ChoiceKind::Display)?;
    let mut records = items.clone();
    for item in &mut records {
        fill_option_label(item);
    }
    Ok(records)
}

/// Provider labels are already localized. Require exactly value and label.
pub fn validate_provider_options(field: &Value, choices: &Value) -> Result<()> {
    let rows = choices
        .as_array()
        .context("expected a list of provider options")?;
    check_choices(rows, ChoiceKind::Provider)?;
    for (i, item) in rows.iter().enumerate() {
        scalar(field, &item["value"], false, true)
            .with_context(|| format!("invalid provider option {i}"))?;
    }
    Ok(())
}

/// Validate a submitted field. The caller handles absence, default selection,
/// path normalization and existence of required top-level output keys.
pub fn validate_value(field: &Value, value: &Value, output: bool) -> Result<()> {
    validate(field, value, output, true)
}

/// Check an editable value without filesystem access. Always use
/// `validate_value` for the final check before accepting a submission.
pub fn validate_draft(field: &Value, value: &Value) -> Result<()> {
    validate(field, value, false, false)
}

fn bounds(field: &Value, actual: f64, min: &str, max: &str) -> Result<()> {
    if let Some(limit) = field[min].as_f64() {
        ensure!(actual >= limit, "below {min} ({limit})");
    }
    if let Some(limit) = field[max].as_f64() {
        ensure!(actual <= limit, "above {max} ({limit})");
    }
    Ok(())
}

fn validate(field: &Value, value: &Value, output: bool, check_paths: bool) -> Result<()> {
    if let Some(fixed) = field.get("const") {
        ensure!(value == fixed, "expected constant value");
    }
    if value.is_null() {
        ensure!(
            field["nullable"] == true || field["type"] == "json",
            "null is not allowed"
        );
        return Ok(());
    }
    let multiple = field["multiple"] == true;
    // The loader or validate_provider_options has already verified these records.
    let choices = field["options"].as_array();
    let validate_one = |value: &Value| {
        scalar(field, value, output, check_paths)?;
        if field["allowCustom"] != true
            && let Some(choices) = choices
        {
            ensure!(
                choices.iter().any(|choice| choice["value"] == *value),
                "value is not an available option"
            );
        }
        Ok::<_, anyhow::Error>(())
    };
    if multiple || field["type"] == "array" || field["type"] == "table" {
        let values = value.as_array().context("expected an array")?;
        bounds(field, values.len() as f64, "minItems", "maxItems")?;
        if field["uniqueItems"] == true || (multiple && field.get("options").is_some()) {
            let mut seen = HashSet::new();
            ensure!(values.iter().all(|v| seen.insert(v)), "duplicate item");
        }
    }
    if multiple {
        for (i, item) in elements(value).enumerate() {
            validate_one(item).with_context(|| format!("item {i}"))?;
        }
        Ok(())
    } else {
        validate_one(value)
    }
}

fn scalar(field: &Value, value: &Value, output: bool, check_paths: bool) -> Result<()> {
    match field["type"].as_str() {
        Some("string") => {
            let s = value.as_str().context("expected a string")?;
            bounds(field, s.chars().count() as f64, "minLength", "maxLength")?;
            if let Some(pattern) = field["pattern"].as_str() {
                ensure!(
                    Regex::new(pattern)?.is_match(s),
                    "string does not match pattern"
                );
            }
        }
        Some("integer" | "number") => {
            if field["type"] == "integer" {
                ensure!(value.is_i64() || value.is_u64(), "expected an integer");
            }
            let number = value
                .as_f64()
                .filter(|x| x.is_finite())
                .context("expected a finite number")?;
            bounds(field, number, "min", "max")?;
        }
        Some("boolean") => ensure!(value.is_boolean(), "expected a boolean"),
        Some("file" | "directory") | None
            if field["type"].is_string() || field["type"].is_array() =>
        {
            let text = value
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("expected a nonempty path")?;
            let path = Path::new(text);
            let mut is_file = false;
            if check_paths {
                ensure!(path.is_absolute(), "expected an absolute path");
                match path.metadata() {
                    Ok(info) => {
                        is_file = info.is_file();
                        ensure!(
                            (field["type"] != "directory" && is_file)
                                || (field["type"] != "file" && info.is_dir()),
                            "path is missing or has the wrong type"
                        );
                    }
                    Err(err) if !output && field["mode"] == "save" => {
                        if err.kind() != std::io::ErrorKind::NotFound {
                            return Err(err.into());
                        }
                    }
                    Err(_) => bail!("path is missing or has the wrong type"),
                }
            }
            if field["type"] == "file" || is_file {
                let extension = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if field.get("extensions").is_some() || field.get("filters").is_some() {
                    ensure!(
                        extensions(field).any(|s| s.eq_ignore_ascii_case(extension)),
                        "unsupported file extension"
                    );
                }
            }
        }
        Some("url") => {
            let url = value
                .as_str()
                .and_then(|s| Url::parse(s).ok())
                .context("invalid URL")?;
            ensure!(
                matches!(url.scheme(), "http" | "https") && url.host().is_some(),
                "expected an HTTP(S) URL"
            );
        }
        Some("object") => validate_record(field, value, false, output, check_paths)?,
        Some("table") => {
            ensure!(value.is_array(), "expected a table");
            for (i, row) in elements(value).enumerate() {
                validate_record(field, row, true, output, check_paths)
                    .with_context(|| format!("row {i}"))?;
            }
        }
        Some("array") => {
            ensure!(value.is_array(), "expected an array");
            if let Some(items) = field.get("items") {
                for (i, item) in elements(value).enumerate() {
                    validate(items, item, output, check_paths)
                        .with_context(|| format!("item {i}"))?;
                }
            }
        }
        Some("json") => {}
        _ => bail!("unsupported field type"),
    }
    Ok(())
}

fn validate_record(
    field: &Value,
    value: &Value,
    table: bool,
    output: bool,
    check_paths: bool,
) -> Result<()> {
    let map = value.as_object().context("expected an object")?;
    let children = &field[if table { "columns" } else { "properties" }];
    if table || field["additionalProperties"] == false {
        for name in map.keys() {
            ensure!(children.get(name).is_some(), "unexpected property {name}");
        }
    }
    for (key, sub) in entries(children) {
        if let Some(v) = map.get(key) {
            validate(sub, v, output, check_paths).with_context(|| key.clone())?;
        } else {
            ensure!(!sub["required"].as_bool().unwrap_or(table), "missing {key}");
        }
    }
    Ok(())
}

pub fn extensions(field: &Value) -> impl Iterator<Item = &str> {
    elements(&field["extensions"])
        .chain(elements(&field["filters"]).flat_map(|f| elements(&f["extensions"])))
        .filter_map(Value::as_str)
}

pub(crate) fn check_field(field: &Value) -> Result<()> {
    let kind = field["type"].as_str().unwrap_or_default();
    let multiple = field["multiple"] == true;
    let dynamic = field["options"].get("provider").is_some();
    let has = |keys: &[&str]| keys.iter().any(|key| field.get(*key).is_some());
    for (low, high) in [
        ("min", "max"),
        ("minItems", "maxItems"),
        ("minLength", "maxLength"),
    ] {
        if low != "min" {
            for key in [low, high] {
                ensure!(
                    field.get(key).is_none_or(Value::is_u64),
                    "{key} must be a nonnegative integer"
                );
            }
        }
        if let (Some(a), Some(b)) = (field[low].as_f64(), field[high].as_f64()) {
            ensure!(a <= b, "{low} exceeds {high}");
        }
    }
    ensure!(
        !has(&["min", "max", "unit"]) || matches!(kind, "number" | "integer"),
        "numeric constraints require a number"
    );
    ensure!(
        !has(&["minLength", "maxLength", "pattern"]) || kind == "string",
        "string constraints require a string"
    );
    ensure!(
        !has(&["minItems", "maxItems", "uniqueItems"])
            || multiple
            || matches!(kind, "array" | "table"),
        "array constraints require a list"
    );
    ensure!(
        !has(&["properties", "additionalProperties"]) || kind == "object",
        "properties require an object"
    );
    ensure!(
        !has(&["items"]) || kind == "array",
        "items require an array"
    );
    ensure!(
        has(&["columns"]) == (kind == "table"),
        "columns must be declared for tables only"
    );
    ensure!(
        !has(&["mode"]) || (matches!(kind, "file" | "directory") && !multiple),
        "save mode requires a single file or directory"
    );
    ensure!(
        !has(&["extensions", "filters"]) || kind == "file" || field["type"].is_array(),
        "extensions require a file"
    );
    ensure!(
        !(has(&["extensions"]) && has(&["filters"])),
        "use either extensions or filters"
    );
    let mut filter_ids = HashSet::new();
    for (i, group) in elements(&field["filters"]).enumerate() {
        if let Some(id) = group.get("id") {
            let id = short_id(id).with_context(|| format!("filters[{i}]: invalid filter id"))?;
            ensure!(
                filter_ids.insert(id),
                "filters[{i}]: duplicate filter id {id}"
            );
        }
    }
    for ext in extensions(field) {
        ensure!(
            !ext.starts_with('.') && !ext.contains(['/', '\\', '\0', ';', '*', '?']),
            "expected an extension without a leading dot, path, wildcard or separator"
        );
    }
    if field["secret"] == true {
        ensure!(kind == "string" && !multiple, "a secret must be a string");
        ensure!(
            !has(&["default", "const", "options", "derive"]),
            "cannot prefill a secret"
        );
    }
    if let Some(control) = field["control"].as_str() {
        let valid = match control {
            "multiline" => kind == "string" && !multiple,
            "tags" => {
                (kind == "string" && multiple
                    || kind == "array" && field["items"]["type"] == "string")
                    && !has(&["options"])
            }
            "radio" => !multiple && has(&["options"]),
            "autocomplete" => kind == "string" && !multiple && has(&["options"]),
            "json" => matches!(kind, "json" | "array" | "object" | "table"),
            _ => false,
        };
        ensure!(valid, "control {control} does not apply to this field");
    }
    ensure!(
        !has(&["searchable"]) || (has(&["options"]) && !has(&["control"])),
        "searchable requires options without a control override"
    );
    ensure!(
        !has(&["allowCustom"]) || field["control"] == "autocomplete",
        "allowCustom requires control: autocomplete"
    );
    ensure!(
        field["allowCustom"] != true || field["options"]["hideIfSingle"] != true,
        "hideIfSingle cannot hide a field that allows custom values"
    );
    if let Some(pattern) = field["pattern"].as_str() {
        Regex::new(pattern).context("invalid pattern")?;
    }
    if dynamic && multiple {
        ensure!(
            field["options"].get("autoSelect").is_none()
                && field["options"].get("hideIfSingle").is_none(),
            "automatic selection requires single choice"
        );
    }
    if let Some(items) = field["options"].as_array() {
        check_choices(items, ChoiceKind::Declaration)?;
        for (i, choice) in items.iter().enumerate() {
            scalar(field, &choice["value"], false, false)
                .with_context(|| format!("invalid option at options[{i}]"))?;
        }
    }
    for key in ["default", "const"] {
        if let Some(value) = field.get(key) {
            validate(field, value, false, false).with_context(|| format!("invalid {key}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn draft_defers_path_checks_but_submission_rechecks_type_and_extension() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let missing = json!(root.join("nonexistent-example.mkv"));
        let mut field = json!({"type":"file","extensions":["mkv"]});
        assert!(validate_draft(&field, &missing).is_ok());
        assert!(validate_draft(&field, &json!("wrong.txt")).is_err());
        assert!(validate_value(&field, &missing, false).is_err());
        field["mode"] = json!("save");
        assert!(validate_value(&field, &missing, false).is_ok());
        assert!(validate_value(&field, &missing, true).is_err());
        assert!(validate_value(&field, &json!(root), false).is_err());
        field["type"] = json!(["file", "directory"]);
        assert!(validate_value(&field, &json!(root), false).is_ok());
        assert!(validate_value(&field, &json!(root.join("Cargo.toml")), false).is_err());
    }

    #[test]
    fn ordered_options_and_typed_values() {
        let f = json!({"type":"integer","multiple":true,"options":[{"id":"two","label":"Second","value":2},{"id":"one","value":1}]});
        assert_eq!(options(&f).unwrap()[0]["value"], 2);
        assert!(validate_value(&f, &json!([1, 2]), false).is_ok());
        for invalid in [json!([1, 1]), json!(["1"]), json!(2), json!([3])] {
            assert!(validate_value(&f, &invalid, false).is_err());
        }
        let text = json!({"type":"string","maxLength":1});
        assert!(validate_value(&text, &json!("🦀"), false).is_ok());
    }

    #[test]
    fn provider_contract_is_distinct_from_static_options() {
        let field = json!({"type":"integer","multiple":true,"options":{"provider":"tracks.py"}});
        for invalid in [
            json!({"id":"one","value":1,"label":"One"}),
            json!([{"id":"one","value":1,"label":"One"}]),
            json!([{"value":1}]),
            json!([{"label":"One"}]),
            json!([{"value":1,"label":"  "}]),
            json!([{"value":"1","label":"One"}]),
            json!([{"value":1,"label":"One"},{"value":1,"label":"First"}]),
        ] {
            assert!(
                validate_provider_options(&field, &invalid).is_err(),
                "{invalid}"
            );
        }
        let choices = json!([{"value":1,"label":"Same"},{"value":2,"label":"Same"}]);
        validate_provider_options(&field, &choices).unwrap();
        validate_provider_options(&field, &json!([])).unwrap();
    }

    #[test]
    fn records_and_table_columns() {
        let table = json!({"type":"table","columns":{"count":{"type":"integer"},"note":{"type":"string","required":false}}});
        assert!(validate_value(&table, &json!([{"count":3}]), true).is_ok());
        assert!(validate_value(&table, &json!([{}]), true).is_err());
        let array = json!({"type":"array","items":{"type":"object","properties":{"n":{"type":"integer"}},"additionalProperties":false}});
        assert!(validate_value(&array, &json!([{"n":1},{}]), false).is_ok());
        assert!(validate_value(&array, &json!([{"n":true}]), false).is_err());
    }
}
