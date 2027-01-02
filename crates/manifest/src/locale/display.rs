//! Map the schema's presentation-only properties to their original declaration
//! sites. Translation files cannot add options or change submitted values.
use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::Changes;
use crate::{
    elements, entries,
    loader::{Origins, location},
};

pub(super) struct Layout<'a> {
    original: &'a Value,
    inherited: &'a HashMap<String, String>,
    uses: HashMap<&'a str, Vec<&'a str>>,
    groups: Vec<Vec<String>>,
}

impl<'a> Layout<'a> {
    pub(super) fn new(original: &'a Value, inherited: &'a HashMap<String, String>) -> Self {
        let mut uses = HashMap::<&str, Vec<&str>>::new();
        for (target, source) in inherited {
            uses.entry(source).or_default().push(target);
        }
        let mut groups = Vec::new();
        let settings = &original["settings"];
        group_members(&settings["fields"], "/settings/fields", &mut groups);
        group_members(&settings["commands"], "/settings/commands", &mut groups);
        for area in ["/settings/commands", "/apps"] {
            if let Some(entries_by_id) = original.pointer(area) {
                for (id, entry) in entries(entries_by_id) {
                    for key in ["inputs", "params", "outputs"] {
                        group_members(&entry[key], &format!("{area}/{id}/{key}"), &mut groups);
                    }
                }
            }
        }
        Self {
            original,
            inherited,
            uses,
            groups,
        }
    }

    pub(super) fn translate(
        &self,
        resource: &Value,
        origins: &Origins,
        out: &mut Value,
        render: bool,
    ) -> Result<()> {
        let mut changes = Changes::new();
        self.collect(self.original, resource, "", origins, &mut changes)?;
        self.propagate(&mut changes, origins)?;
        if render {
            replace(out, changes)?;
        }
        Ok(())
    }

    // The locale schema has already excluded non-display attributes. Resolve
    // each remaining path against the actual package, including external files.
    fn collect(
        &self,
        declaration: &Value,
        resource: &Value,
        prefix: &str,
        origins: &Origins,
        changes: &mut Changes,
    ) -> Result<()> {
        for (key, translated) in entries(resource) {
            if prefix.is_empty() && key == "messages" {
                continue;
            }
            let path = format!("{prefix}/{key}");
            let at = || location(origins, &path);
            let original = declaration
                .get(key)
                .with_context(|| format!("{}: no such declaration", at()))?;
            if let Some(source) = self.inherited.get(&path) {
                anyhow::bail!("{}: translate inherited attribute at {source}", at());
            }
            if path == "/docs" {
                for (id, translation) in entries(translated) {
                    let mut found = false;
                    for (i, _) in elements(original)
                        .enumerate()
                        .filter(|(_, doc)| doc["id"] == *id)
                    {
                        found = true;
                        if let Some(title) = translation.get("title") {
                            changes.insert(format!("/docs/{i}/title"), title.clone());
                        }
                    }
                    ensure!(found, "/docs/{id}: unknown document ID");
                }
            } else if matches!(key.as_str(), "options" | "filters")
                && (declaration["type"].is_string() || declaration["type"].is_array())
            {
                ensure!(
                    original.get("provider").is_none(),
                    "{}: dynamic options cannot be translated statically",
                    at()
                );
                // Section names may also be legal field IDs. Match only the
                // lists on actual fields, after source and ref expansion.
                let by_id = elements(original)
                    .enumerate()
                    .filter_map(|(i, record)| Some((record["id"].as_str()?, i)))
                    .collect::<HashMap<_, _>>();
                for (id, translation) in entries(translated) {
                    let row = by_id
                        .get(id.as_str())
                        .with_context(|| format!("{}/{id}: unknown ID", at()))?;
                    let (attribute, label) = if key == "filters" {
                        ("name", &translation["name"])
                    } else {
                        ("label", translation)
                    };
                    ensure!(
                        label.is_string(),
                        "{}/{id}: expected a display string",
                        at()
                    );
                    changes.insert(format!("{path}/{row}/{attribute}"), label.clone());
                }
            } else if translated.is_object() {
                self.collect(original, translated, &path, origins, changes)?;
            } else {
                // This covers a declared string or a complete replacement tag list.
                ensure!(
                    original.is_string() && translated.is_string()
                        || key == "tags" && original.is_array() && translated.is_array(),
                    "{}: invalid display value",
                    at()
                );
                changes.insert(path, translated.clone());
            }
        }
        Ok(())
    }

    fn propagate(&self, changes: &mut Changes, origins: &Origins) -> Result<()> {
        let mut inherited = Vec::new();
        for (path, text) in changes.iter() {
            let Some(definition) = path.strip_prefix("/definitions/") else {
                continue;
            };
            let mut segments = definition.splitn(3, '/');
            let (Some(id), Some(attribute)) = (segments.next(), segments.next()) else {
                continue;
            };
            let source = format!("/definitions/{id}/{attribute}");
            if let Some(destinations) = self.uses.get(source.as_str()) {
                for target in destinations {
                    inherited.push((format!("{target}{}", &path[source.len()..]), text.clone()));
                }
            }
        }
        changes.extend(inherited);
        // Check each language independently. A region-specific title may
        // replace a base-language title from a different member of the group.
        for members in &self.groups {
            let mut selected = None;
            for path in members {
                if let Some(name) = changes.get(path) {
                    if let Some((prev, value)) = selected {
                        ensure!(
                            value == name,
                            "{}: group title conflicts with {prev}",
                            location(origins, path)
                        );
                    } else {
                        selected = Some((path, name));
                    }
                }
            }
            if let Some((_, name)) = selected {
                let name = name.clone();
                for path in members {
                    changes.insert(path.clone(), name.clone());
                }
            }
        }
        Ok(())
    }
}

fn replace(manifest: &mut Value, changes: Changes) -> Result<()> {
    for (path, value) in changes {
        let slot = manifest
            .pointer_mut(&path)
            .with_context(|| format!("{path}: unknown display property"))?;
        *slot = value;
    }
    Ok(())
}

fn group_members(section: &Value, prefix: &str, groups: &mut Vec<Vec<String>>) {
    let mut members = HashMap::<(&str, bool), Vec<String>>::new();
    for (id, field) in entries(section) {
        let path = format!("{prefix}/{id}");
        if let Some(group) = field["group"].as_str() {
            let save = prefix.ends_with("/params") && field["mode"] == "save";
            members
                .entry((group, save))
                .or_default()
                .push(format!("{path}/group"));
        }
        let mut nested = field;
        let mut base = path;
        loop {
            for key in ["properties", "columns"] {
                if let Some(fields) = nested.get(key) {
                    group_members(fields, &format!("{base}/{key}"), groups);
                }
            }
            let Some(items) = nested.get("items") else {
                break;
            };
            nested = items;
            base.push_str("/items");
        }
    }
    groups.extend(members.into_values().filter(|members| members.len() > 1));
}
