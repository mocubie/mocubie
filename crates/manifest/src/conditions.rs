use std::{collections::HashSet, fs::FileType, path::Path};

use anyhow::{Result, ensure};
use serde_json::Value;

use crate::{elements, entries};

/// Match a validated condition against a snapshot containing inputs, params and settings.
pub fn matches(condition: &Value, snapshot: &Value) -> bool {
    matches_with(condition, snapshot, &mut |path| {
        std::fs::metadata(path).ok().map(|m| m.file_type())
    })
}

/// Use the caller's view of the filesystem, e.g. cached metadata in a live form.
pub fn matches_with(
    condition: &Value,
    snapshot: &Value,
    file_type: &mut dyn FnMut(&str) -> Option<FileType>,
) -> bool {
    if condition.is_null() {
        return true;
    }
    if let Some(clauses) = condition["all"].as_array() {
        return clauses
            .iter()
            .all(|clause| matches_with(clause, snapshot, file_type));
    }
    if let Some(clauses) = condition["any"].as_array() {
        return clauses
            .iter()
            .any(|clause| matches_with(clause, snapshot, file_type));
    }
    if let Some(clause) = condition.get("not") {
        return !matches_with(clause, snapshot, file_type);
    }
    let Some((group, id)) = condition["field"].as_str().and_then(|s| s.split_once('.')) else {
        return false;
    };
    let Some((op, expected)) = entries(condition).find(|(key, _)| *key != "field") else {
        return false;
    };
    let actual = snapshot[group].get(id);
    let missing_or_null = actual.is_none_or(Value::is_null);
    let value = actual.unwrap_or(&Value::Null);
    // A batch picker submits a list even for one file or one directory.
    // Only path predicates inspect that singleton as a scalar.
    let path_value = match value.as_array().map(Vec::as_slice) {
        Some([only]) => only,
        _ => value,
    };
    match op.as_str() {
        "exists" => expected == actual.is_some(),
        "isNull" => expected == missing_or_null,
        "empty" => {
            expected
                == (missing_or_null || value == "" || value.as_array().is_some_and(Vec::is_empty))
        }
        _ if actual.is_none() => false,
        "equals" => value == expected,
        "notEquals" => value != expected,
        "in" => elements(expected).any(|v| v == value),
        "contains" => elements(value).any(|v| v == expected),
        "containsAny" => elements(expected).any(|v| elements(value).any(|a| a == v)),
        "anyExtension" => elements(value).filter_map(Value::as_str).any(|file| {
            Path::new(file)
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| {
                    elements(expected)
                        .filter_map(Value::as_str)
                        .any(|candidate| ext.eq_ignore_ascii_case(candidate))
                })
        }),
        "containsAll" => value
            .as_array()
            .is_some_and(|list| elements(expected).all(|v| list.contains(v))),
        "kind" if path_value.as_array().is_some_and(|v| v.len() > 1) => expected == "batch",
        "kind" => {
            path_value
                .as_str()
                .and_then(file_type)
                .is_some_and(|kind| match expected.as_str() {
                    Some("file") => kind.is_file(),
                    Some("directory" | "batch") => kind.is_dir(),
                    _ => false,
                })
        }
        "extension" => path_value
            .as_str()
            .filter(|path| file_type(path).is_some_and(|kind| kind.is_file()))
            .map(Path::new)
            .and_then(|path| path.extension()?.to_str())
            .zip(expected.as_str())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)),
        op => value
            .as_f64()
            .zip(expected.as_f64())
            .is_some_and(|(a, b)| match op {
                "gt" => a > b,
                "gte" => a >= b,
                "lt" => a < b,
                "lte" => a <= b,
                _ => false,
            }),
    }
}

pub(crate) fn condition_refs<'a>(clause: &'a Value, references: &mut Vec<&'a str>) {
    if let Some(field) = clause["field"].as_str() {
        references.push(field);
    }
    for child in elements(&clause["all"])
        .chain(elements(&clause["any"]))
        .chain(clause.get("not"))
    {
        condition_refs(child, references);
    }
}

pub(crate) fn dependencies(field: &Value) -> Vec<&str> {
    let mut references = Vec::new();
    condition_refs(&field["when"], &mut references);
    for source in ["options", "derive"] {
        if field[source].get("provider").is_some() {
            references.extend(elements(&field[source]["dependsOn"]).filter_map(Value::as_str));
        }
    }
    references
}

/// Order input and parameter resolution while leaving the presentation order intact.
/// Package settings are resolved before entry fields.
pub fn order(entry: &Value) -> Result<Vec<String>> {
    let mut pending: Vec<_> = ["inputs", "params"]
        .into_iter()
        .flat_map(|group| {
            entries(&entry[group])
                .map(move |(id, field)| (format!("{group}.{id}"), dependencies(field)))
        })
        .collect();
    let mut resolved = HashSet::new();
    let mut order = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let before = pending.len();
        pending.retain(|(key, deps)| {
            if deps
                .iter()
                .all(|d| d.starts_with("settings.") || resolved.contains(*d))
            {
                resolved.insert(key.clone());
                order.push(key.clone());
                false
            } else {
                true
            }
        });
        ensure!(
            pending.len() < before,
            "cyclic or unknown field dependency at {}",
            pending[0].0
        );
    }
    Ok(order)
}

/// A live field query must work while unrelated fields are still being edited.
/// Include transitive dependencies and the static selectors of runtime groups.
pub fn query_order(entry: &Value, target: &str) -> Result<Vec<String>> {
    let all = order(entry)?;
    let mut needed = HashSet::new();
    for requirement in elements(&entry["requires"]) {
        let mut selectors = Vec::new();
        condition_refs(&requirement["when"], &mut selectors);
        needed.extend(selectors);
    }
    let mut selected = Vec::new();
    for path in all.iter().rev() {
        let (section, id) = path.split_once('.').unwrap();
        if id == target || needed.contains(path.as_str()) {
            needed.extend(dependencies(&entry[section][id]));
            selected.push(path.clone());
        }
    }
    selected.reverse();
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nested_path_conditions_use_the_supplied_lookup_only_for_the_preview() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let source = root.join("Cargo.toml");
        let snapshot = json!({"inputs":{"source":source}});
        let condition = json!({"all":[
            {"not":{"field":"inputs.source","kind":"directory"}},
            {"any":[{"field":"inputs.source","extension":"TOML"},{"field":"inputs.source","kind":"file"}]}
        ]});
        // A stale or unavailable preview cannot change the result at execution time.
        let directory = root.metadata().unwrap().file_type();
        assert!(!matches_with(&condition, &snapshot, &mut |_| Some(
            directory
        )));
        assert!(!matches_with(&condition, &snapshot, &mut |_| None));
        assert!(matches(&condition, &snapshot));
        let extension = json!({"field":"inputs.source","extension":"toml"});
        assert!(!matches_with(&extension, &snapshot, &mut |_| Some(
            directory
        )));
    }

    #[test]
    fn live_query_excludes_unrelated_drafts() {
        let entry = json!({"inputs":{"file":{}}, "params":{
            "bad":{}, "mode":{}, "codec":{"options":{"provider":"codec.py","dependsOn":["inputs.file"]}},
            "duration":{"derive":{"provider":"duration.py","dependsOn":["params.codec"]}}
        },"requires":[{"group":"gpu","when":{"field":"params.mode","equals":"cuda"}}]});
        assert_eq!(
            query_order(&entry, "duration").unwrap(),
            [
                "inputs.file",
                "params.mode",
                "params.codec",
                "params.duration"
            ]
        );
    }

    #[test]
    fn missing_null_and_empty_are_distinct() {
        let snapshot = json!({"params":{"a":null, "b":false, "c":0, "d":[], "e":["a", "b"]}});
        for clause in [
            json!({"field":"params.a","exists":true}),
            json!({"field":"params.missing","isNull":true}),
            json!({"field":"params.b","empty":false}),
            json!({"field":"params.c","empty":false}),
            json!({"field":"params.d","empty":true}),
            json!({"field":"params.e","containsAll":["b","a"]}),
            json!({"all":[{"not":{"field":"params.missing","notEquals":true}},{"field":"params.c","gte":0}]}),
        ] {
            assert!(matches(&clause, &snapshot));
        }
        assert!(!matches(
            &json!({"field":"params.c","equals":"0"}),
            &snapshot
        ));
        assert!(!matches(
            &json!({"field":"params.e","equals":["b","a"]}),
            &snapshot
        ));
    }

    #[test]
    fn only_ocr_inputs_reserve_a_gpu_in_auto_mode() {
        let condition = json!({"all":[
            {"field":"params.device","in":["auto","cuda"]},
            {"field":"inputs.documents","anyExtension":["pdf","jpg","png"]}
        ]});
        for (files, device, expected) in [
            (json!(["one.docx", "two.xlsx"]), "auto", false),
            (json!(["one.DOCX", "two.PDF"]), "auto", true),
            (json!(["one.png"]), "cpu", false),
            (json!(["one.JPG"]), "cuda", true),
            (json!([]), "auto", false),
        ] {
            let request = json!({"inputs":{"documents":files},"params":{"device":device}});
            assert_eq!(matches(&condition, &request), expected, "{request}");
        }
    }

    #[test]
    fn providers_and_conditions_share_ordering() {
        let entry = json!({"params":{
            "z":{"options":{"provider":"a.py","dependsOn":["params.y"]}},
            "y":{"when":{"field":"params.x","equals":"aac"}},
            "x":{}
        }});
        assert_eq!(order(&entry).unwrap(), ["params.x", "params.y", "params.z"]);
    }
}
