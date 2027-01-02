//! Package resources are read relative to the same root as submanifests.
//! Only schema-approved display paths receive values from a language file.
mod display;
mod messages;
mod tags;

use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::{
    entries,
    loader::{Loader, Origins, location},
};
use display::Layout;

#[derive(Clone, Debug)]
pub struct Localized {
    /// Expanded declarations, independent of the host language.
    pub original: Value,
    /// Display strings, options, group labels and document selections.
    pub manifest: Value,
    /// A flat, complete snapshot for ctx.t(), never included in the manifest.
    pub messages: Value,
}

type Changes = HashMap<String, Value>;

/// Highest priority first. The default language never falls through to
/// a base-language translation.
fn chain(requested: Option<&str>, default: &str) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(requested) = requested.filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(default))
    {
        let exact = requested.to_ascii_lowercase();
        // macOS includes the script in Chinese system language tags. Match
        // the same region's conventional spelling without crossing scripts
        // or regions, and keep the full requested tag for ctx.locale.
        let regional = match exact.as_str() {
            "zh-hans-cn" => Some("zh-cn"),
            "zh-hans-sg" => Some("zh-sg"),
            "zh-hant-tw" => Some("zh-tw"),
            "zh-hant-hk" => Some("zh-hk"),
            "zh-hant-mo" => Some("zh-mo"),
            _ => None,
        };
        tags.push(exact);
        if let Some(tag) = regional {
            tags.push(tag.to_owned());
            if tag == default {
                return tags;
            }
        }
        if let Some((base, _)) = requested.split_once('-')
            && !base.eq_ignore_ascii_case(default)
        {
            tags.push(base.to_ascii_lowercase());
        }
    }
    tags.push(default.to_owned());
    tags
}

static SCHEMA: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let schema = serde_json::from_str(include_str!("../../../schemas/v1/locale.schema.json"))
        .expect("embedded locale schema must be valid JSON");
    jsonschema::validator_for(&schema).expect("embedded locale schema must compile")
});

fn validate_schema(content: &Value, origins: &Origins) -> Result<()> {
    if let Err(err) = SCHEMA.validate(content) {
        let mut pointer = err.instance_path.to_string();
        // propertyNames reports the whole map. Its keys may come from different files.
        if let jsonschema::error::ValidationErrorKind::PropertyNames { error } = &err.kind
            && let Some(key) = error.instance.as_str()
        {
            pointer.push('/');
            pointer.push_str(key);
        }
        bail!("{}: {}", location(origins, &pointer), err.masked());
    }
    Ok(())
}

fn read(loader: &Loader, name: &str, is_default: bool) -> Result<(Value, Origins)> {
    let mut content = loader.read(name)?;
    // Check source objects before expansion so siblings cannot be discarded.
    validate_schema(&content, &Origins::new())?;
    if is_default {
        ensure!(
            content.get("messages").is_some() && entries(&content).count() == 1,
            "default language file must contain only messages"
        );
    }
    let mut origins = loader.expand_sections(&mut content)?;
    if let Some(files) = content["messages"].as_array() {
        content["messages"] = messages::load_files(loader, files, &mut origins)?;
    }
    if !origins.is_empty() {
        validate_schema(&content, &origins)?;
    }
    Ok((content, origins))
}

pub(crate) fn resolve(
    loader: &Loader,
    original: Value,
    requested: Option<&str>,
) -> Result<Localized> {
    let default = original["defaultLocale"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    if !default.is_empty() {
        tags::validate(&default).context("defaultLocale")?;
    }
    let chain = chain(requested, &default);
    let mut files = HashMap::new();
    for (tag, file) in entries(&original["locales"]) {
        tags::validate(tag).with_context(|| format!("locales.{tag}"))?;
        let key = tag.to_ascii_lowercase();
        ensure!(
            files.insert(key, file.as_str().unwrap()).is_none(),
            "locales.{tag}: duplicate language tag"
        );
    }
    let mut manifest = original.clone();
    // A missing static label is displayable and translatable. Keep the
    // original declaration untouched for identity and reload checks.
    loader.populate_option_labels(&mut manifest);
    let mut messages = json!({});
    let mut templates = HashMap::new();
    if let Some(name) = files.get(&default) {
        let validate = || -> Result<_> {
            let (mut resource, origins) = read(loader, name, true)?;
            let messages = resource["messages"].take();
            let templates = messages::templates(&messages, &origins)?;
            Ok((messages, templates))
        };
        (messages, templates) = validate().with_context(|| name.to_string())?;
    }

    let layout = Layout::new(&original, &loader.inherited);
    // A full validation visits every language independently. The runtime
    // applies base-language replacements before the region-specific ones.
    let tags = if requested.is_some() {
        chain.iter().rev().collect::<Vec<_>>()
    } else {
        let mut keys = files.keys().collect::<Vec<_>>();
        keys.sort_unstable();
        keys
    };
    for tag in tags {
        let Some(name) = files.get(tag).filter(|_| tag != &default) else {
            continue;
        };
        let mut translate = || -> Result<()> {
            let (resource, origins) = read(loader, name, false)?;
            if let Some(translated) = resource.get("messages") {
                ensure!(
                    files.contains_key(&default),
                    "messages require a default language file"
                );
                messages::validate(translated, &templates, &origins)?;
                if requested.is_some() {
                    for (key, text) in entries(translated) {
                        messages[key] = text.clone();
                    }
                }
            }
            layout.translate(&resource, &origins, &mut manifest, requested.is_some())
        };
        translate().with_context(|| name.to_string())?;
    }
    documents(&mut manifest, &chain, &default)?;
    for entry in manifest["apps"].as_object_mut().unwrap().values_mut() {
        crate::batch::expand_form(entry, requested.unwrap_or_default());
    }
    Ok(Localized {
        original,
        manifest,
        messages,
    })
}

fn documents(manifest: &mut Value, chain: &[String], default: &str) -> Result<()> {
    let Some(docs) = manifest.get_mut("docs").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let mut seen = HashSet::new();
    let mut positions = HashMap::<String, usize>::new();
    let mut choices: Vec<Option<(usize, Value)>> = Vec::new();
    for (i, doc) in std::mem::take(docs).into_iter().enumerate() {
        let tag = doc["locale"].as_str();
        if let Some(tag) = tag {
            tags::validate(tag).with_context(|| format!("docs[{i}].locale"))?;
        }
        let tag = tag.unwrap_or(default).to_ascii_lowercase();
        let rank = chain.iter().position(|s| s == &tag);
        if let Some(id) = doc["id"].as_str() {
            ensure!(
                seen.insert((id.to_owned(), tag.clone())),
                "docs[{i}]: duplicate language {tag} for {id}"
            );
            let index = positions.entry(id.to_owned()).or_insert_with(|| {
                choices.push(None);
                choices.len() - 1
            });
            if let Some(rank) = rank
                && choices[*index]
                    .as_ref()
                    .is_none_or(|(best, _)| rank < *best)
            {
                choices[*index] = Some((rank, doc));
            }
        } else if let Some(rank) = rank {
            choices.push(Some((rank, doc)));
        }
    }
    docs.extend(choices.into_iter().flatten().map(|(_, doc)| doc));
    Ok(())
}
