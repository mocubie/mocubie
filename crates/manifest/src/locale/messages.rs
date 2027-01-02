use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};

use crate::{
    entries,
    loader::{Loader, Origins, location},
};

type Parameters = BTreeSet<String>;

// A mapping always contains literal message IDs, including "source".
// Only a list denotes external files. All IDs share the same ctx.t namespace.
pub(super) fn load_files(loader: &Loader, files: &[Value], origins: &mut Origins) -> Result<Value> {
    let mut messages = Map::new();
    for (index, file) in files.iter().enumerate() {
        let path = file["source"].as_str().unwrap();
        let Value::Object(part) = loader
            .read(path)
            .with_context(|| format!("/messages/{index}"))?
        else {
            bail!("{path}: expected a message map");
        };
        for (key, text) in part {
            if let Some(previous) = origins.insert(format!("/messages/{key}"), path.to_owned()) {
                bail!("{path}: duplicate message ID {key} already declared in {previous}");
            }
            messages.insert(key, text);
        }
    }
    Ok(Value::Object(messages))
}

fn parameters(text: &str) -> Result<Parameters> {
    let mut names = Parameters::new();
    let mut rest = text;
    while let Some(i) = rest.find(['{', '}']) {
        rest = &rest[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            rest = &rest[2..];
        } else if let Some(open) = rest.strip_prefix('{') {
            let (name, tail) = open.split_once('}').context("unclosed placeholder")?;
            ensure!(
                name.starts_with(|c: char| c.is_ascii_alphabetic())
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
                "invalid placeholder name"
            );
            names.insert(name.to_owned());
            rest = tail;
        } else {
            bail!("unmatched closing brace")
        }
    }
    Ok(names)
}

pub(super) fn templates(
    messages: &Value,
    origins: &Origins,
) -> Result<HashMap<String, Parameters>> {
    entries(messages)
        .map(|(key, text)| {
            let names = parameters(text.as_str().unwrap())
                .with_context(|| location(origins, &format!("/messages/{key}")))?;
            Ok((key.clone(), names))
        })
        .collect()
}

pub(super) fn validate(
    messages: &Value,
    defaults: &HashMap<String, Parameters>,
    origins: &Origins,
) -> Result<()> {
    for (key, actual) in templates(messages, origins)? {
        let path = || location(origins, &format!("/messages/{key}"));
        let expected = defaults
            .get(&key)
            .with_context(|| format!("{}: unknown message key", path()))?;
        ensure!(
            actual == *expected,
            "{}: placeholder mismatch, missing {:?}, unexpected {:?}",
            path(),
            expected.difference(&actual).collect::<Vec<_>>(),
            actual.difference(expected).collect::<Vec<_>>()
        );
    }
    Ok(())
}
