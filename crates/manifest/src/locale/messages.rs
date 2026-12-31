use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::entries;

type Parameters = BTreeSet<String>;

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

pub(super) fn templates(messages: &Value) -> Result<HashMap<String, Parameters>> {
    entries(messages)
        .map(|(key, text)| {
            let names =
                parameters(text.as_str().unwrap()).with_context(|| format!("messages.{key}"))?;
            Ok((key.clone(), names))
        })
        .collect()
}

pub(super) fn validate(messages: &Value, defaults: &HashMap<String, Parameters>) -> Result<()> {
    for (key, actual) in templates(messages)? {
        let expected = defaults
            .get(&key)
            .with_context(|| format!("messages.{key}: unknown message key"))?;
        ensure!(
            actual == *expected,
            "messages.{key}: placeholder mismatch, missing {:?}, unexpected {:?}",
            expected.difference(&actual).collect::<Vec<_>>(),
            actual.difference(expected).collect::<Vec<_>>()
        );
    }
    Ok(())
}
