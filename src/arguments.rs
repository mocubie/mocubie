use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
};

const RESERVED: &[&str] = &[
    "input", "param", "json", "jsonl", "prepare", "request", "preset", "help", "dev", "dry-run",
];

/// Resolve the source before interpreting package-specific flags.
pub fn target(args: &[String]) -> Result<(Option<&str>, bool, Vec<String>)> {
    let mut source = None;
    let mut dry_run = false;
    let mut fields = Vec::new();
    let mut iter = args.iter();
    while let Some(word) = iter.next() {
        match word.as_str() {
            "--dev" => {
                ensure!(source.is_none(), "Provide --dev only once");
                let dir = iter
                    .next()
                    .filter(|s| !s.is_empty() && !s.starts_with("--"))
                    .context("Expected a development directory")?;
                source = Some(dir.as_str());
            }
            "--dry-run" => {
                ensure!(!dry_run, "Provide --dry-run only once");
                dry_run = true;
            }
            "--json" | "--jsonl" => {}
            "--preset" | "--request" | "--input" | "--param" => {
                fields.push(word.clone());
                fields.push(
                    iter.next()
                        .filter(|s| !s.starts_with("--"))
                        .with_context(|| format!("Expected a value after {word}"))?
                        .clone(),
                );
            }
            _ => fields.push(word.clone()),
        }
    }
    Ok((source, dry_run, fields))
}
#[derive(Clone, Debug)]
struct Flag {
    section: &'static str,
    id: String,
    negative: bool,
}

fn kebab(id: &str) -> String {
    let mut result = String::new();
    let mut prev = None;
    let mut chars = id.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '_' {
            result.push('-');
        } else {
            if ch.is_ascii_uppercase()
                && prev.is_some_and(|c: char| {
                    c.is_ascii_lowercase()
                        || c.is_ascii_digit()
                        || c.is_ascii_uppercase()
                            && chars.peek().is_some_and(char::is_ascii_lowercase)
                })
            {
                result.push('-');
            }
            result.push(ch.to_ascii_lowercase());
        }
        prev = Some(ch);
    }
    result
}

fn flags(app: &Value) -> HashMap<String, Flag> {
    let mut map = HashMap::new();
    let mut excluded = HashSet::new();
    for section in ["inputs", "params"] {
        for (id, spec) in app[section].as_object().into_iter().flatten() {
            let base = kebab(id);
            for negative in [false, true] {
                if negative && (spec["type"] != "boolean" || spec["multiple"] == true) {
                    continue;
                }
                let flag = if negative {
                    format!("no-{base}")
                } else {
                    base.clone()
                };
                if RESERVED.contains(&flag.as_str()) {
                    continue;
                }
                let field = Flag {
                    section,
                    id: id.clone(),
                    negative,
                };
                if map.insert(flag.clone(), field).is_some() {
                    excluded.insert(flag);
                }
            }
        }
    }
    map.retain(|name, _| !excluded.contains(name));
    map
}

pub fn describe(app: &Value) -> Value {
    let mut names = json!({});
    for (name, flag) in flags(app) {
        let kind = if flag.negative { "negative" } else { "flag" };
        names[&flag.id][kind] = json!(format!("--{name}"));
    }
    for section in ["inputs", "params"] {
        for id in app[section].as_object().into_iter().flat_map(|m| m.keys()) {
            let long = if section == "inputs" {
                "input"
            } else {
                "param"
            };
            names[id]["full"] = json!(format!("--{long} {id}=<JSON>"));
        }
    }
    json!({"app":app,"arguments":names})
}

fn parse_one(field: &Value, text: &str) -> Result<Value> {
    match field["type"].as_str() {
        Some("integer" | "number" | "boolean" | "json" | "object" | "array" | "table") => {
            Ok(serde_json::from_str(text).context("Expected typed JSON value")?)
        }
        _ => Ok(json!(text)),
    }
}

#[derive(Debug)]
pub struct Arguments {
    pub request: Value,
    pub preset: Option<String>,
    pub prepare: bool,
}

pub fn parse(app: &Value, args: &[String]) -> Result<Arguments> {
    let known = flags(app);
    let mut request = json!({"inputs":{},"params":{}});
    let mut preset = None;
    let mut prepare = false;
    let mut file = None;
    let mut fields = HashMap::new();
    let mut iter = args.iter().peekable();
    while let Some(token) = iter.next() {
        match token.as_str() {
            "--json" | "--jsonl" => continue,
            "--prepare" => {
                prepare = true;
                continue;
            }
            "--preset" => {
                ensure!(preset.is_none(), "Provide --preset only once");
                preset = Some(iter.next().context("Missing preset name")?.clone());
                continue;
            }
            "--request" => {
                ensure!(file.is_none(), "Provide --request only once");
                file = Some(iter.next().context("Missing request file")?);
                continue;
            }
            "--input" | "--param" => {
                let section = if token == "--input" {
                    "inputs"
                } else {
                    "params"
                };
                let (id, raw) = iter
                    .next()
                    .and_then(|pair| pair.split_once('='))
                    .context("Expected id=<JSON>")?;
                ensure!(
                    app[section].get(id).is_some(),
                    "Unknown field {section}.{id}"
                );
                ensure!(
                    fields.insert(id.to_owned(), true).is_none(),
                    "Duplicate field {id}"
                );
                request[section][id] =
                    serde_json::from_str(raw).with_context(|| format!("Invalid JSON for {id}"))?;
                continue;
            }
            _ => (),
        }
        let flag = token
            .strip_prefix("--")
            .and_then(|n| known.get(n))
            .with_context(|| format!("Unknown or ambiguous option {token}"))?;
        let Flag {
            section,
            id,
            negative,
        } = flag;
        let field = &app[section][id];
        let multiple = field["multiple"] == true;
        if let Some(long) = fields.insert(id.clone(), false) {
            ensure!(multiple && !long, "Duplicate or mixed syntax for {id}");
        }
        let dest = &mut request[section][id];
        if !multiple && field["type"] == "boolean" {
            *dest = Value::Bool(!negative);
        } else {
            ensure!(
                iter.peek().is_some_and(|x| !x.starts_with("--")),
                "Missing value for {token}"
            );
            if multiple {
                if dest.is_null() {
                    *dest = json!([]);
                }
                let list = dest.as_array_mut().unwrap();
                while iter.peek().is_some_and(|x| !x.starts_with("--")) {
                    list.push(parse_one(field, iter.next().unwrap())?);
                }
            } else {
                *dest = parse_one(field, iter.next().unwrap())?;
            }
        }
    }
    if let Some(path) = file {
        ensure!(
            fields.is_empty(),
            "Cannot mix --request with field arguments"
        );
        let raw = if path == "-" {
            let mut s = String::new();
            io::stdin().read_to_string(&mut s)?;
            s
        } else {
            fs::read_to_string(path)?
        };
        request = serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
        mocubie_core::validate_request(app, &request)?;
        for section in ["inputs", "params"] {
            if request.get(section).is_none() {
                request[section] = json!({});
            }
        }
    }
    Ok(Arguments {
        request,
        preset,
        prepare,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_json_and_shorthand_rules() {
        let app = json!({"inputs":{"inputFile":{"type":"file"}},"params":{
            "withSize":{"type":"boolean"},"noWithSize":{"type":"string"},
            "tracks":{"type":"string","multiple":true},"preset":{"type":"string"},"count":{"type":"integer"}}});
        let try_args = |line: &str| {
            parse(
                &app,
                &line
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            )
        };
        let args = try_args(
            "--tracks a,b c --tracks d --param withSize=false --input inputFile=\"x\" --count -2",
        )
        .unwrap();
        assert_eq!(
            args.request,
            json!({"inputs":{"inputFile":"x"},"params":{"tracks":["a,b","c","d"],"withSize":false,"count":-2}})
        );
        assert!(try_args("--no-with-size").is_err());
        assert!(try_args("--tracks a --param tracks=[]").is_err());
        assert!(try_args("--count 1 --count 2").is_err());
        assert!(try_args("--input count=1").is_err());
        assert_eq!(
            try_args("--param preset=\"fast\" --preset mode")
                .unwrap()
                .preset
                .as_deref(),
            Some("mode")
        );
    }
}
