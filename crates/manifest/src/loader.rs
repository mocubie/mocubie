use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    fs,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};

use crate::{Localized, compatible, entries, fields::check_field, locale, references};

const MANIFEST: &str = "manifest.yaml";
const SCHEMA: &str = include_str!("../../../schemas/v1/manifest.schema.json");

/// Lets the desktop summarize malformed metadata while CLI validation keeps the details.
#[derive(Debug)]
pub struct InvalidMetadata(String);

impl std::fmt::Display for InvalidMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidMetadata {}

static VALIDATOR: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let schema =
        serde_json::from_str(SCHEMA).expect("embedded Manifest v1 schema must be valid JSON");
    jsonschema::validator_for(&schema).expect("embedded Manifest v1 schema must compile")
});

/// Load a local package without starting an interpreter or executing package code.
/// Returned mappings retain declaration order. All external sections, field
/// references and static option sources are resolved relative to the package root.
pub fn load(root: &Path) -> Result<Value> {
    Ok(load_with_warnings(root)?.0)
}

/// Validate every language and collect nonfatal authoring diagnostics.
pub fn load_with_warnings(root: &Path) -> Result<(Value, Vec<String>)> {
    let (view, warnings) = read(root, None, None)?;
    Ok((view.original, warnings))
}

/// Also report the package-relative files used by full validation, including
/// resources whose paths disappear when submanifests and options are expanded.
pub fn load_with_resources(root: &Path) -> Result<(Value, BTreeSet<PathBuf>, Vec<String>)> {
    let files = RefCell::new(BTreeSet::new());
    let (manifest, warnings) = read(root, None, Some(&files))?;
    Ok((manifest.original, files.into_inner(), warnings))
}

/// Read just the requested fallback chain. Use load() for a full validation.
pub fn load_localized(root: &Path, locale: &str) -> Result<Localized> {
    Ok(read(root, Some(locale), None)?.0)
}

fn read(
    root: &Path,
    requested: Option<&str>,
    resources: Option<&RefCell<BTreeSet<PathBuf>>>,
) -> Result<(Localized, Vec<String>)> {
    let mut loader = Loader {
        root: fs::canonicalize(root).with_context(|| root.display().to_string())?,
        resources,
        origins: HashMap::new(),
        option_labels: Vec::new(),
        inherited: HashMap::new(),
        node: false,
    };
    let mut load = || -> Result<(Localized, Vec<String>)> {
        let mut manifest = loader.read(MANIFEST)?;
        loader.read_package(&mut manifest)?;
        let warnings = crate::help::check(&loader, &manifest, requested.is_none())?;
        Ok((locale::resolve(&loader, manifest, requested)?, warnings))
    };
    load().context(MANIFEST)
}

/// Each manifest or language resource has its own section origins.
pub(crate) type Origins = HashMap<String, String>;

pub(crate) fn location(origins: &Origins, pointer: &str) -> String {
    let mut prefix = pointer;
    while !prefix.is_empty() {
        if let Some(source) = origins.get(prefix) {
            return format!("{source} {pointer}");
        }
        prefix = prefix.rsplit_once('/').map_or("", |(path, _)| path);
    }
    pointer.to_owned()
}

pub(crate) struct Loader<'a> {
    root: PathBuf,
    resources: Option<&'a RefCell<BTreeSet<PathBuf>>>,
    origins: Origins,
    // Keep synthesized labels out of the original declarations.
    option_labels: Vec<String>,
    // Expanded attribute pointer -> declaration pointer, including nested fields.
    pub(crate) inherited: HashMap<String, String>,
    node: bool,
}

impl Loader<'_> {
    pub(crate) fn populate_option_labels(&self, manifest: &mut Value) {
        for pointer in &self.option_labels {
            if let Some(rows) = manifest.pointer_mut(pointer).and_then(Value::as_array_mut) {
                for item in rows {
                    crate::fields::fill_option_label(item);
                }
            }
        }
    }

    pub(crate) fn resource(&self, name: &str) -> Result<PathBuf> {
        // Check both slash conventions so packages validate consistently across platforms.
        let path = Path::new(name);
        ensure!(
            !name.contains(':')
                && !name.starts_with(['/', '\\'])
                && !name.split(['/', '\\']).any(|part| part == "..")
                && path
                    .components()
                    .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
            "expected a package-relative path: {name}"
        );
        let canonical = fs::canonicalize(self.root.join(path))
            .with_context(|| format!("cannot resolve {name}"))?;
        ensure!(
            canonical.starts_with(&self.root) && canonical.is_file(),
            "expected a file inside the package: {name}"
        );
        if let Some(files) = self.resources {
            files
                .borrow_mut()
                .insert(canonical.strip_prefix(&self.root)?.to_owned());
        }
        Ok(canonical)
    }

    fn script(&self, name: &str) -> Result<()> {
        let extension = Path::new(name).extension().and_then(|s| s.to_str());
        let valid = if self.node {
            matches!(extension, Some("js" | "mjs" | "cjs"))
        } else {
            extension == Some("py")
        };
        ensure!(valid, "unsupported script for this runtime: {name}");
        self.resource(name)?;
        Ok(())
    }

    pub(crate) fn read(&self, name: &str) -> Result<Value> {
        let path = self.resource(name)?;
        let source = fs::read_to_string(path).with_context(|| format!("cannot read {name}"))?;
        let source = source.trim_start_matches('\u{feff}');
        let options = serde_saphyr::options! {
            strict_booleans: true,
            no_schema: true,
            merge_keys: serde_saphyr::MergeKeyPolicy::AsOrdinary,
            reject_unsupported_tags: true,
            emit_comments: false,
            with_snippet: false,
        };
        if name.to_ascii_lowercase().ends_with(".json") {
            // Check JSON syntax as well. The YAML reader rejects duplicate mapping keys.
            serde_json::from_str::<Value>(source)
                .with_context(|| InvalidMetadata(format!("invalid JSON in {name}")))?;
        }
        serde_saphyr::from_str_with_options(source, options)
            .with_context(|| InvalidMetadata(format!("invalid YAML in {name}")))
    }

    /// Both schemas allow a source in just these positions. In particular,
    /// a field named `source` inside a section is still an ordinary field.
    pub(crate) fn expand_sections(&self, document: &mut Value) -> Result<Origins> {
        let mut origins = Origins::new();
        let mut expand = |value: &mut Value, pointer: String| -> Result<()> {
            let Some(source) = value["source"].as_str() else {
                return Ok(());
            };
            let loaded = self.read(source).with_context(|| pointer.clone())?;
            ensure!(
                !loaded["source"].is_string(),
                "{source}: {pointer} cannot forward to another source file"
            );
            origins.insert(pointer, source.to_owned());
            *value = loaded;
            Ok(())
        };
        for key in ["definitions", "settings"] {
            if let Some(value) = document.get_mut(key) {
                expand(value, format!("/{key}"))?;
            }
        }
        if let Some(apps) = document.get_mut("apps").and_then(Value::as_object_mut) {
            for (id, app) in apps {
                expand(app, format!("/apps/{id}"))?;
            }
        }
        Ok(origins)
    }

    pub(crate) fn location(&self, pointer: &str) -> String {
        location(&self.origins, pointer)
    }

    fn validate_schema(&self, manifest: &Value) -> Result<()> {
        if let Err(err) = VALIDATOR.validate(manifest) {
            bail!(InvalidMetadata(format!(
                "{}: {}",
                self.location(err.instance_path.as_str()),
                err.masked()
            )));
        }
        Ok(())
    }

    fn read_package(&mut self, manifest: &mut Value) -> Result<()> {
        self.validate_schema(manifest)?;
        ensure!(
            manifest["manifest"].as_u64() == Some(1),
            "unsupported manifest version"
        );
        ensure!(
            compatible(
                manifest["hostApi"].as_str().unwrap(),
                crate::HOST_API_VERSION
            )
            .with_context(|| InvalidMetadata("hostApi".into()))?,
            "hostApi does not support API {}",
            crate::HOST_API_VERSION
        );
        semver::Version::parse(manifest["version"].as_str().unwrap())
            .with_context(|| InvalidMetadata("version".into()))?;
        compatible(manifest["runtime"]["version"].as_str().unwrap(), "0.0.0")
            .with_context(|| InvalidMetadata("runtime.version".into()))?;
        self.node = manifest["runtime"]["type"] == "nodejs";
        if let Some(path) = manifest["icon"].as_str() {
            self.resource(path).context("icon")?;
        }
        self.dependency_files(manifest)?;
        self.origins = self.expand_sections(manifest)?;
        if !self.origins.is_empty() {
            self.validate_schema(manifest)?;
        }

        if let Some(definitions) = manifest.get_mut("definitions") {
            self.fields(
                definitions,
                &Value::Null,
                "/definitions",
                FieldUse::Definition,
            )?;
        }
        let defs = manifest["definitions"].clone();
        if let Some(settings) = manifest.get_mut("settings") {
            if let Some(fields) = settings.get_mut("fields") {
                self.fields(fields, &defs, "/settings/fields", FieldUse::Setting)?;
            }
            if let Some(commands) = settings.get_mut("commands") {
                self.expand_entries(commands, &defs, "/settings/commands")?;
            }
        }
        self.expand_entries(&mut manifest["apps"], &defs, "/apps")?;
        // Static option files are now inline and checked by the same schema.
        self.validate_schema(manifest)?;
        references::programs(manifest).context("programs")?;
        references::settings(&manifest["settings"]["fields"])
            .with_context(|| self.location("/settings/fields"))?;
        for (group, pointer) in [
            (&manifest["apps"], "/apps"),
            (&manifest["settings"]["commands"], "/settings/commands"),
        ] {
            for (id, entry) in entries(group) {
                references::entry(manifest, entry)
                    .with_context(|| self.location(&format!("{pointer}/{id}")))?;
            }
        }
        Ok(())
    }

    fn dependency_files(&self, manifest: &Value) -> Result<()> {
        let declared = &manifest["dependencies"];
        if self.node {
            ensure!(
                entries(declared).count() <= 1,
                "dependencies: Node.js v1 supports one npm manifest"
            );
        }
        let mut required = HashMap::new();
        for (id, dep) in entries(declared) {
            let path = dep["file"].as_str().unwrap();
            if self.node {
                ensure!(
                    path == "package.json"
                        && dep["optional"] != true
                        && dep.get("exclusive").is_none(),
                    "dependencies.{id}: expected a package-level package.json"
                );
            }
            if dep["optional"] != true
                && let Some(key) = dep["exclusive"].as_str()
                && let Some(other) = required.insert(key, id)
            {
                bail!("dependencies: required groups {other} and {id} are mutually exclusive");
            }
            self.resource(path)
                .with_context(|| format!("dependencies.{id}.file"))?;
        }
        let convention = if self.node {
            "package.json"
        } else {
            "requirements.txt"
        };
        if declared.is_null() && self.root.join(convention).symlink_metadata().is_ok() {
            self.resource(convention)?;
        }
        if self.node {
            for name in ["package-lock.json", "npm-shrinkwrap.json"] {
                if self.root.join(name).symlink_metadata().is_ok() {
                    self.resource(name)?;
                }
            }
        }
        Ok(())
    }

    fn expand_entries(&mut self, group: &mut Value, defs: &Value, pointer: &str) -> Result<()> {
        for (id, entry) in group.as_object_mut().unwrap() {
            let prefix = format!("{pointer}/{id}");
            for key in ["entry", "validate", "icon"] {
                if let Some(name) = entry[key].as_str() {
                    let result = if key == "icon" {
                        self.resource(name).map(drop)
                    } else {
                        self.script(name)
                    };
                    result.with_context(|| self.location(&format!("{prefix}/{key}")))?;
                }
            }
            for (key, role) in [
                ("inputs", FieldUse::Input),
                ("params", FieldUse::Param),
                ("outputs", FieldUse::Output),
            ] {
                if let Some(fields) = entry.get_mut(key) {
                    self.fields(fields, defs, &format!("{prefix}/{key}"), role)?;
                }
            }
            if let Some(timeout) = entry.get("timeoutSeconds") {
                ensure!(
                    timeout.is_u64(),
                    "{prefix}/timeoutSeconds: expected a nonnegative integer"
                );
            }
        }
        Ok(())
    }

    fn fields(
        &mut self,
        fields: &mut Value,
        defs: &Value,
        prefix: &str,
        role: FieldUse,
    ) -> Result<()> {
        for (name, field) in fields.as_object_mut().unwrap() {
            let pointer = format!("{prefix}/{name}");
            self.field(field, defs, &pointer, role)
                .with_context(|| self.location(&pointer))?;
        }
        Ok(())
    }

    fn field(
        &mut self,
        field: &mut Value,
        defs: &Value,
        pointer: &str,
        role: FieldUse,
    ) -> Result<()> {
        if let Some(id) = field["ref"].as_str() {
            ensure!(
                role != FieldUse::Definition,
                "definitions cannot refer to other definitions"
            );
            let mut merged: Map<_, _> = defs[id]
                .as_object()
                .with_context(|| format!("unknown definition {id}"))?
                .clone();
            for key in merged.keys().filter(|k| field.get(*k).is_none()) {
                self.inherited.insert(
                    format!("{pointer}/{key}"),
                    format!("/definitions/{id}/{key}"),
                );
            }
            let current = field.as_object_mut().unwrap();
            current.shift_remove("ref");
            merged.append(current);
            *current = merged;
        }
        if let Some(name) = field["options"]["source"].as_str() {
            let options = self.read(name)?;
            ensure!(options.is_array(), "{name}: expected a static option list");
            self.origins
                .insert(format!("{pointer}/options"), name.to_owned());
            field["options"] = options;
        }
        if field["options"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|item| item.get("label").is_none()))
        {
            self.option_labels.push(format!("{pointer}/options"));
        }
        for key in ["options", "derive"] {
            if let Some(path) = field[key]["provider"].as_str() {
                self.script(path)
                    .with_context(|| format!("{key}.provider"))?;
            }
        }
        if field["control"] == "autocomplete" || field.get("searchable").is_some() {
            ensure!(
                !matches!(role, FieldUse::Output | FieldUse::Nested),
                "autocomplete and searchable require a top-level form field"
            );
            ensure!(
                role != FieldUse::Setting || field["options"].get("provider").is_none(),
                "autocomplete and searchable require static options in package settings"
            );
        }
        let child_role = match role {
            FieldUse::Input | FieldUse::Param | FieldUse::Setting => FieldUse::Nested,
            _ => role,
        };
        for key in ["columns", "properties"] {
            if let Some(fields) = field.get_mut(key) {
                self.fields(fields, defs, &format!("{pointer}/{key}"), child_role)?;
            }
        }
        if let Some(item) = field.get_mut("items") {
            self.field(item, defs, &format!("{pointer}/items"), child_role)
                .context("items")?;
        }
        if !matches!(role, FieldUse::Output | FieldUse::Definition) {
            ensure!(
                field.get("clickAction").is_none(),
                "clickAction applies only to file and directory outputs and output table columns"
            );
        }
        ensure!(
            role != FieldUse::Output || field.get("mode").is_none(),
            "outputs cannot use save mode"
        );
        ensure!(
            role != FieldUse::Output || field["secret"] != true,
            "outputs cannot be secret"
        );
        let result = check_field(field);
        if let Some(file) = self.origins.get(&format!("{pointer}/options")) {
            return result.with_context(|| format!("options from {file}"));
        }
        result
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum FieldUse {
    Definition,
    Setting,
    Input,
    Param,
    Nested,
    Output,
}
