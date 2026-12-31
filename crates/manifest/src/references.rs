use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::{
    conditions::{condition_refs, dependencies, order},
    elements, entries,
};

pub(crate) fn programs(manifest: &Value) -> Result<()> {
    let declarations = &manifest["programs"];
    for (id, program) in entries(declarations) {
        if let Some(setting) = program["setting"].as_str() {
            let field = &manifest["settings"]["fields"][setting];
            ensure!(
                field["type"] == "file" && field["multiple"] != true,
                "{id}.setting must reference a file setting: {setting}"
            );
        }
        let mut next = program;
        let mut seen = HashSet::new();
        while let Some(sibling) = next["siblingOf"].as_str() {
            ensure!(
                seen.insert(sibling),
                "circular siblingOf dependency involving {sibling}"
            );
            next = declarations
                .get(sibling)
                .with_context(|| format!("unknown sibling program {sibling}"))?;
        }
    }
    Ok(())
}

pub(crate) fn settings(fields: &Value) -> Result<()> {
    let mut resolved = HashSet::new();
    let mut pending = Vec::new();
    for (id, field) in entries(fields) {
        let mut required = Vec::new();
        for dep in dependencies(field) {
            let target = dep
                .strip_prefix("settings.")
                .and_then(|name| fields.get(name))
                .with_context(|| format!("{id}: unknown setting dependency {dep}"))?;
            ensure!(target["secret"] != true, "{id}: cannot depend on a secret");
            required.push(dep);
        }
        pending.push((format!("settings.{id}"), required));
    }
    while !pending.is_empty() {
        let before = pending.len();
        pending.retain(|(key, deps)| {
            if deps.iter().all(|d| resolved.contains(*d)) {
                resolved.insert(key.clone());
                false
            } else {
                true
            }
        });
        ensure!(
            pending.len() < before,
            "cyclic setting dependency at {}",
            pending[0].0
        );
    }
    Ok(())
}

fn check_reference(manifest: &Value, entry: &Value, reference: &str) -> Result<()> {
    let (section, id) = reference
        .split_once('.')
        .context("expected a scoped field reference")?;
    let field = match section {
        "inputs" | "params" => entry[section].get(id),
        "settings" if elements(&entry["usesSettings"]).any(|value| value == id) => {
            manifest["settings"]["fields"].get(id)
        }
        _ => None,
    }
    .with_context(|| format!("unknown or unavailable field {reference}"))?;
    ensure!(
        field["secret"] != true,
        "cannot refer to a secret: {reference}"
    );
    Ok(())
}

pub(crate) fn entry(manifest: &Value, entry: &Value) -> Result<()> {
    crate::batch::validate(entry)?;
    for (id, _) in entries(&entry["inputs"]) {
        ensure!(
            entry["params"].get(id).is_none(),
            "inputs and params both declare {id}"
        );
    }
    for (key, declared) in [
        ("usesSettings", &manifest["settings"]["fields"]),
        ("usesPrograms", &manifest["programs"]),
    ] {
        for id in elements(&entry[key]).filter_map(Value::as_str) {
            ensure!(declared.get(id).is_some(), "{key}: unknown ID {id}");
        }
    }

    // Scheduling and dependency selection must be decidable before running a helper.
    let mut dynamic = HashSet::new();
    for path in order(entry)? {
        let (section, id) = path.split_once('.').unwrap();
        let field = &entry[section][id];
        let mut requires_script =
            field["options"].get("provider").is_some() || field.get("derive").is_some();
        for reference in dependencies(field) {
            check_reference(manifest, entry, reference).with_context(|| path.clone())?;
            requires_script |= dynamic.contains(reference);
        }
        if requires_script {
            dynamic.insert(path);
        }
    }

    let static_condition = |condition: &Value, location: &str| -> Result<()> {
        let mut refs = Vec::new();
        condition_refs(condition, &mut refs);
        for reference in refs {
            check_reference(manifest, entry, reference).with_context(|| location.to_owned())?;
            ensure!(
                !dynamic.contains(reference),
                "{location}: {reference} depends on a provider"
            );
        }
        Ok(())
    };
    static_condition(&entry["resources"]["gpu"], "resources.gpu")?;

    let mut fixed: HashMap<_, _> = entries(&manifest["dependencies"])
        .filter(|(_, dep)| dep["optional"] != true)
        .filter_map(|(id, dep)| Some((dep["exclusive"].as_str()?, id.as_str())))
        .collect();
    for requirement in elements(&entry["requires"]) {
        let id = requirement
            .as_str()
            .or_else(|| requirement["group"].as_str())
            .unwrap();
        ensure!(
            manifest["dependencies"].get(id).is_some(),
            "requires: unknown dependency group {id}"
        );
        if let Some(key) = manifest["dependencies"][id]["exclusive"].as_str() {
            let unconditional = requirement.get("when").is_none();
            if unconditional && let Some(other) = fixed.insert(key, id) {
                ensure!(
                    other == id,
                    "requires: {other} and {id} are mutually exclusive"
                );
            }
        }
        static_condition(&requirement["when"], &format!("requires.{id}"))?;
    }
    Ok(())
}
