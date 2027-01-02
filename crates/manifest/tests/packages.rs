use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use mocubie_manifest::{load, matches, options, validate_draft, validate_value};
use serde_json::json;

const PACKAGE: &str = r#"
manifest: 1
hostApi: "^0.1.0"
id: io.mocubie.testing
version: "1.0.0"
name: Test
runtime: { type: python, version: ">=3.10 <4" }
apps:
  convert: { source: apps/convert.yaml }
"#;

struct Package(PathBuf);

impl Package {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "mocubie-schema-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let dir = Self(root);
        dir.file("manifest.yaml", PACKAGE);
        dir.file("apps/convert.yaml", "name: Convert\nentry: run.py\n");
        dir.file(
            "run.py",
            "raise RuntimeError('validation must not execute scripts')",
        );
        dir
    }

    fn file(&self, name: &str, contents: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn app(&self, contents: &str) {
        self.file(
            "apps/convert.yaml",
            &format!("name: Convert\nentry: run.py\n{contents}\n"),
        );
    }

    fn reject(&self, expected: &str) {
        let message = format!("{:#}", load(&self.0).unwrap_err());
        assert!(
            message.contains(expected),
            "expected {expected}, got {message}"
        );
    }
}
impl Drop for Package {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn click_action_applies_to_path_outputs_and_output_columns() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}\ndefinitions: {{ source: {{ type: file, clickAction: open }} }}"),
    );
    dir.app(
        r#"
outputs:
  file: { ref: source }
  folder: { type: directory, clickAction: reveal }
  paths: { type: [file, directory], multiple: true, clickAction: open }
  reports: { ref: source, multiple: true, clickAction: reveal }
  matches:
    type: table
    columns:
      original: { ref: source }
      copy: { ref: source, clickAction: reveal }
      folder: { type: directory, clickAction: open }
      location: { type: [file, directory], clickAction: reveal }
      report: { type: file }
"#,
    );
    let manifest = load(&dir.0).unwrap();
    let outputs = &manifest["apps"]["convert"]["outputs"];
    assert_eq!(outputs["file"]["clickAction"], "open");
    assert_eq!(outputs["folder"]["clickAction"], "reveal");
    assert_eq!(outputs["paths"]["clickAction"], "open");
    assert_eq!(outputs["reports"]["clickAction"], "reveal");
    let columns = &outputs["matches"]["columns"];
    assert_eq!(columns["original"]["clickAction"], "open");
    assert_eq!(columns["copy"]["type"], "file");
    assert_eq!(columns["copy"]["clickAction"], "reveal");
    assert_eq!(columns["folder"]["clickAction"], "open");
    assert_eq!(columns["location"]["type"], json!(["file", "directory"]));

    for declaration in [
        "inputs: { source: { type: file, clickAction: reveal } }",
        "params: { source: { ref: source } }",
        "outputs: { source: { type: file, clickAction: preview } }",
        "outputs: { source: { type: string, clickAction: open } }",
        "outputs: { source: { ref: source, type: url } }",
        "inputs: { matches: { type: table, columns: { location: { ref: source } } } }",
        "outputs: { obj: { type: object, properties: { location: { ref: source } } } }",
        "outputs: { list: { type: array, items: { type: file, clickAction: open } } }",
    ] {
        dir.app(declaration);
        dir.reject("apps/convert.yaml");
    }
    for column in [
        "type: path",
        "type: string, clickAction: open",
        "type: file, clickAction: preview",
        "type: directory, multiple: true, clickAction: reveal",
        "ref: source, multiple: true",
        "ref: source, type: number",
    ] {
        dir.app(&format!(
            "outputs:\n  matches:\n    type: table\n    columns:\n      item: {{ {column} }}"
        ));
        dir.reject("apps/convert.yaml");
    }
}

#[test]
fn table_columns_reject_multiple_even_without_a_click_action() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}\ndefinitions: {{ files: {{ type: file, multiple: true }} }}"),
    );
    for column in [
        "type: file, multiple: true",
        "type: string, multiple: true",
        "type: [file, directory], multiple: true",
        "ref: files",
    ] {
        dir.app(&format!(
            "outputs:\n  matches:\n    type: table\n    columns:\n      item: {{ {column} }}"
        ));
        dir.reject("columns/item/multiple");
    }
    dir.app("inputs: { rows: { type: table, columns: { item: { ref: files } } } }");
    dir.reject("columns/item/multiple");
    dir.app(
        "outputs: { rows: { type: table, columns: { item: { ref: files, multiple: false } } } }",
    );
    load(&dir.0).unwrap();
}

#[test]
fn help_resolves_apps_commands_fields_and_whole_ref_overrides() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!(
            r#"{PACKAGE}
defaultLocale: en
docs:
  - {{id: guide, path: en.md, title: Guide}}
  - {{id: guide, path: fr.md, title: Guide, locale: fr}}
  - {{id: setup, path: setup.md, title: Setup}}
  - {{path: extra.md, title: Extra}}
definitions: {{source: definitions.yaml}}
settings: {{source: settings.yaml}}
"#
        ),
    );
    dir.file(
        "definitions.yaml",
        "model: {type: string, help: {doc: setup, anchor: model}}",
    );
    dir.file(
        "settings.yaml",
        r#"
fields:
  token: {type: string, secret: true, help: {doc: guide, anchor: api}}
commands:
  prepare:
    name: Prepare
    entry: run.py
    inputs: {selected: {ref: model}}
    params: {value: {type: string, help: {doc: setup}}}
"#,
    );
    dir.app(
        r#"
help: {doc: guide, anchor: convert}
inputs: {source: {ref: model, help: {doc: guide}}}
params:
  model: {ref: model}
  crf: {type: integer, help: {doc: guide, anchor: convert-crf}}
  saveTo: {type: file, mode: save, help: {doc: guide}}
"#,
    );
    dir.file(
        "en.md",
        "# Convert {#convert}\n## Quality {#convert-crf}\n## API {#api}",
    );
    dir.file(
        "fr.md",
        "# Convertir {#convert}\n## API {#api}\n~~~\n## Example {#convert-crf}\n~~~",
    );
    dir.file("setup.md", "# Models {#model}");
    dir.file("extra.md", "# Extra");
    let (manifest, warnings) = mocubie_manifest::load_with_warnings(&dir.0).unwrap();
    assert_eq!(warnings.len(), 1);
    for s in [
        "apps.convert.params.crf.help.anchor",
        "fr.md",
        "convert-crf",
    ] {
        assert!(warnings[0].contains(s), "{warnings:?}");
    }
    let app = &manifest["apps"]["convert"];
    assert_eq!(app["inputs"]["source"]["help"], json!({"doc":"guide"}));
    assert_eq!(app["params"]["model"]["help"]["anchor"], "model");
    assert_eq!(
        manifest["settings"]["commands"]["prepare"]["inputs"]["selected"]["help"]["doc"],
        "setup"
    );
    let localized = mocubie_manifest::load_localized(&dir.0, "fr-CA").unwrap();
    assert_eq!(localized.manifest["docs"][0]["path"], "fr.md");
    assert_eq!(localized.manifest["docs"].as_array().unwrap().len(), 3);
    dir.file(
        "fr.md",
        "# Title {#convert}\n## Quality {#convert-crf}\n## API {#api}",
    );
    assert!(
        mocubie_manifest::load_with_warnings(&dir.0)
            .unwrap()
            .1
            .is_empty()
    );
    dir.file("extra.md", "## First {#conflict}\n\n# Second {#conflict}");
    for s in ["extra.md", "conflict", "line 1", "line 3"] {
        dir.reject(s);
    }
}

#[test]
fn help_rejects_bad_metadata_and_unsupported_use_sites() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}docs: [{{id: guide, title: Guide, path: guide.md}}]\n"),
    );
    dir.file("guide.md", "# Title");
    for target in [
        "guide",
        "{}",
        "{doc: ' '}",
        "{doc: guide, extra: true}",
        "{doc: guide, anchor: ''}",
        "{doc: guide, anchor: '#intro'}",
        "{doc: guide, anchor: 12}",
        "{doc: guide, anchor: bad.id}",
        "{doc: guide, anchor: 9word}",
        "{doc: guide#intro}",
        "{doc: guide.md}",
        "{doc: 'https://example.org'}",
        "{doc: Guide}",
    ] {
        dir.app(&format!(
            "params: {{quality: {{type: string, help: {target}}}}}"
        ));
        dir.reject("apps/convert.yaml");
        dir.reject("quality");
    }
    dir.app("outputs: {file: {type: file, help: {doc: guide}}}");
    dir.reject("/outputs/file");
    dir.app("inputs: {sort: {type: string, options: [{id: asc, value: asc, help: {doc: guide}}]}}");
    dir.reject("options");
    dir.app(
        "inputs: {value: {type: object, properties: {nested: {type: string, help: {doc: guide}}}}}",
    );
    dir.reject("nested");
    dir.app("outputs: {file: {ref: model}}");
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}definitions: {{model: {{type: file, help: {{doc: guide}}}}}}"),
    );
    dir.reject("/outputs/file");
    dir.app("");
    dir.file("manifest.yaml", &format!("{PACKAGE}settings: {{commands: {{check: {{name: Check, entry: run.py, help: {{doc: guide}}}}}}}}"));
    dir.reject("/settings/commands/check");
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}definitions: {{unused: {{type: file, help: {{doc: missing}}}}}}"),
    );
    dir.reject("unknown document ID");
    dir.reject("/definitions/unused/help/doc");
}

#[test]
fn static_option_sources_and_inline_lists_obey_the_same_rules() {
    let dir = Package::new();
    for options in [
        "[first, second]",
        "{first: One}",
        "[{value: a, label: A}]",
        "[{id: first}]",
        "[{id: 1, value: a}]",
        "[{id: 1bad, value: a}]",
        "[{id: not-valid, value: a}]",
        "[{id: x, value: a, label: ' '}]",
        "[{id: x, value: a, label: 3}]",
        "[{id: x, value: a, extra: 0}]",
        "[{id: x, value: 1}]",
        "[{id: x, value: a}, {id: x, value: b}]",
        "[{id: x, value: a}, {id: y, value: a}]",
    ] {
        dir.app(&format!(
            "params:\n  opt: {{type: string, options: {options}}}"
        ));
        dir.reject("options");
        dir.app("params:\n  opt: {type: string, options: {source: rows.yaml}}");
        dir.file("rows.yaml", options);
        dir.reject("rows.yaml");
    }
    dir.app("params:\n  opt: {type: string, default: x, options: [{id: x, value: a}]}");
    dir.reject("invalid default");
    dir.app("params:\n  opt: {type: string, options: [{id: x, value: ''}, {id: X, value: '001'}]}");
    let view = mocubie_manifest::load_localized(&dir.0, "en").unwrap();
    let rows = options(&view.manifest["apps"]["convert"]["params"]["opt"]).unwrap();
    assert_eq!(
        rows,
        [
            json!({"id":"x","value":"","label":""}),
            json!({"id":"X","value":"001","label":"001"})
        ]
    );
}

#[test]
fn autocomplete_relaxes_only_membership_and_keeps_option_values_typed() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!(
            "{PACKAGE}
definitions:
  model: {{type: string, pattern: '^[a-z]+$', maxLength: 6, options: {{source: choices.json}}}}
settings:
  fields:
    engine: {{ref: model, control: autocomplete, allowCustom: true, default: custom}}
"
        ),
    );
    dir.file(
        "choices.json",
        r#"[{"id":"local","label":"Local model","value":"local"}]"#,
    );
    dir.app(
        r#"
inputs:
  strict: {ref: model, control: autocomplete}
params:
  custom: {ref: model, control: autocomplete, allowCustom: true}
  search: {ref: model, searchable: true}
  multi: {ref: model, multiple: true, searchable: false}
  empty: {type: string, control: autocomplete, options: [], allowCustom: true}
"#,
    );
    let view = load(&dir.0).unwrap();
    let app = &view["apps"]["convert"];
    let params = &app["params"];
    for field in [&app["inputs"]["strict"], &params["search"]] {
        assert!(validate_value(field, &json!("local"), false).is_ok());
        assert!(validate_value(field, &json!("other"), false).is_err());
    }
    assert!(validate_value(&params["multi"], &json!(["other"]), false).is_err());
    for field in [&params["custom"], &params["empty"]] {
        assert!(validate_draft(field, &json!("other")).is_ok());
        assert!(validate_value(field, &json!("other"), false).is_ok());
    }
    for value in [json!("123"), json!("toolong"), json!(42), json!(["local"])] {
        assert!(validate_value(&params["custom"], &value, false).is_err());
    }
    dir.file("choices.json", r#"[{"id":"broken","value":123}]"#);
    dir.reject("invalid option");
}

#[test]
fn invalid_autocomplete_and_search_settings_fail_on_load() {
    let dir = Package::new();
    for spec in [
        "type: string, control: autocomplete",
        "type: integer, options: [], control: autocomplete",
        "type: string, options: [], control: autocomplete, multiple: true",
        "type: string, options: [], control: autocomplete, default: other",
        "type: string, options: [], control: autocomplete, allowCustom: 1",
        "type: string, options: [], allowCustom: true",
        "type: string, control: autocomplete, allowCustom: true, options: {provider: run.py, hideIfSingle: true}",
        "type: string, searchable: true",
        "type: string, options: [], searchable: 'true'",
        "type: string, options: [], searchable: false, control: autocomplete",
        "type: string, options: [], searchable: true, control: radio",
        "type: array, items: {type: string, options: [], control: autocomplete}",
    ] {
        dir.app(&format!("params:\n  choice: {{{spec}}}"));
        dir.reject("apps/convert.yaml");
    }
    dir.app("outputs: {choice: {type: string, control: autocomplete, options: []}}");
    dir.reject("top-level form field");
    dir.app("");
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}settings:\n  fields:\n    x: {{type: string, options: {{provider: run.py}}, control: autocomplete}}"),
    );
    dir.reject("static options");
}

#[test]
fn filter_ids_are_optional_and_scoped_to_each_field() {
    let dir = Package::new();
    dir.app("inputs:\n  x: {type: file, filters: [{id: a, name: A, extensions: [png]}, {id: a, name: B, extensions: [jpg]}]}");
    dir.reject("duplicate filter id");
    dir.app("inputs:\n  x: {type: file, filters: [{id: '1', name: A, extensions: [png]}]}");
    dir.reject("filters");
    dir.app("inputs:\n  x: {type: file, filters: [{id: a, name: A, extensions: [png]}, {name: B, extensions: [png]}]}\n  y: {type: file, filters: [{id: a, name: A, extensions: [jpg]}]}");
    load(&dir.0).unwrap();
}

#[test]
fn gpu_slots_are_optional_on_apps_and_commands() {
    let dir = Package::new();
    let ordinary = load(&dir.0).unwrap();
    assert!(ordinary["apps"]["convert"].get("resources").is_none());
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}\nsettings: {{ source: settings.yaml }}"),
    );
    dir.file(
        "settings.yaml",
        r#"
fields:
  accelerate: { type: boolean }
commands:
  compute:
    name: Compute
    entry: run.py
    usesSettings: [accelerate]
    resources: { gpu: { field: settings.accelerate, equals: true } }
  download: { name: Download, entry: run.py }
  train: { name: Train, entry: run.py, resources: { gpu: true } }
"#,
    );
    dir.app(
        r#"
params:
  device: { type: string, default: auto, options: [{id: auto, value: auto}, {id: cpu, value: cpu}, {id: cuda, value: cuda}] }
resources: { gpu: { field: params.device, in: [auto, cuda] } }
"#,
    );
    let manifest = load(&dir.0).unwrap();
    let gpu = &manifest["apps"]["convert"]["resources"]["gpu"];
    for (device, expected) in [("auto", true), ("cuda", true), ("cpu", false)] {
        assert_eq!(matches(gpu, &json!({"params":{"device":device}})), expected);
    }
    assert!(!matches(gpu, &json!({"params":{}})));
    let commands = &manifest["settings"]["commands"];
    assert!(matches(
        &commands["compute"]["resources"]["gpu"],
        &json!({"settings":{"accelerate":true}})
    ));
    assert_eq!(commands["train"]["resources"]["gpu"], true);
    assert!(commands["download"].get("resources").is_none());
    dir.app("resources: { gpu: true }");
    assert_eq!(
        load(&dir.0).unwrap()["apps"]["convert"]["resources"]["gpu"],
        true
    );
}

#[test]
fn reject_unknown_resources_and_invalid_gpu_conditions() {
    let dir = Package::new();
    for declaration in [
        "true",
        "{}",
        "{ cpu: true }",
        "{ gpu: true, memory: 1 }",
        "{ gpu: 1 }",
        "{ gpu: false }",
        "{ gpu: 'true' }",
        "{ gpu: { field: params.device, in: cuda } }",
        "{ gpu: { any: [] } }",
        "{ gpu: { field: outputs.device, equals: cuda } }",
    ] {
        dir.app(&format!("resources: {declaration}"));
        dir.reject("resources");
    }
}

#[test]
fn gpu_conditions_require_available_static_nonsecret_fields() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}\nsettings:\n  fields:\n    token: {{ type: string, secret: true }}"),
    );
    dir.app("resources: {gpu: {field: settings.token, exists: true}}");
    dir.reject("unavailable");
    dir.app("usesSettings: [token]\nresources: {gpu: {not: {field: settings.token, empty: true}}}");
    dir.reject("secret");
    dir.app("resources: {gpu: {any: [{field: inputs.unknown, exists: true}]}}");
    dir.reject("unknown or unavailable");
    dir.app(
        r#"
inputs:
  file: { type: file }
params:
  track: { type: string, options: {provider: run.py, dependsOn: [inputs.file]} }
  device: { type: string, when: {field: params.track, exists: true} }
resources: { gpu: { field: params.device, equals: cuda } }
"#,
    );
    dir.reject("resources.gpu");
    dir.reject("depends on a provider");
}

#[test]
fn mutually_exclusive_groups_must_not_be_required_together() {
    let dir = Package::new();
    dir.file("cpu.txt", "");
    dir.file("gpu.txt", "");
    let text = format!(
        "{PACKAGE}\ndependencies:\n  cpu: {{ file: cpu.txt, exclusive: backend }}\n  cuda: {{ file: gpu.txt, exclusive: backend }}\n"
    );
    dir.file("manifest.yaml", &text);
    dir.reject("mutually exclusive");
    dir.file(
        "manifest.yaml",
        &text.replace("exclusive:", "optional: true, exclusive:"),
    );
    dir.app("requires: [cpu, cuda]");
    dir.reject("mutually exclusive");
    dir.app(
        r#"
params:
  device: { type: string, default: cpu, options: [{id: cpu, value: cpu}, {id: cuda, value: cuda}] }
requires:
  - { group: cpu, when: { field: params.device, equals: cpu } }
  - { group: cuda, when: { field: params.device, equals: cuda } }
"#,
    );
    load(&dir.0).unwrap();
}

#[test]
fn external_files_field_expansion_and_order() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!(
            "{PACKAGE}\nsettings: {{ source: config.yaml }}\ndefinitions: {{ source: fields.yaml }}"
        ),
    );
    dir.file(
        "config.yaml",
        r#"
fields:
  token: { type: string, secret: true }
commands:
  setup:
    name: Setup
    entry: run.py
    params:
      language: { ref: lang }
"#,
    );
    dir.file(
        "fields.yaml",
        "lang: { type: string, options: { source: choices/values.json }, default: off }",
    );
    dir.file(
        "choices/values.json",
        r#"[{"id":"start","value":"on","label":"Enabled"},{"id":"stop","value":"off","label":"Disabled"}]"#,
    );
    dir.app(
        r#"
params:
  language: { ref: lang, options: [{id: off, value: off}, {id: on, value: on}] }
  shared: { ref: lang }
  enabled: { type: boolean, when: &enabled {field: params.language, equals: on} }
  count: { type: integer, when: *enabled }
"#,
    );
    let m = load(&dir.0).unwrap();
    let params = &m["apps"]["convert"]["params"];
    assert_eq!(
        params.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["language", "shared", "enabled", "count"]
    );
    assert_eq!(
        params["language"],
        json!({"type":"string","options":[{"id":"off","value":"off"},{"id":"on","value":"on"}],"default":"off"})
    );
    assert_eq!(params["enabled"]["when"], params["count"]["when"]);
    assert_eq!(
        m["settings"]["commands"]["setup"]["params"]["language"],
        params["shared"]
    );
    assert_eq!(
        options(&params["shared"]).unwrap()[0],
        json!({"id":"start","value":"on","label":"Enabled"})
    );
}

#[test]
fn malformed_files_and_protocol_versions() {
    let dir = Package::new();
    for (bad, expected) in [
        ("id: io.mocubie.duplicate", "invalid YAML"),
        ("unknown: false", "unknown"),
        (
            "settings: { source: missing.yaml, fields: {} }",
            "/settings",
        ),
        (
            "settings: { fields: { key: { type: string, secret: true, default: invalid } } }",
            "secret",
        ),
        ("definitions: { bad: { ref: other } }", "/definitions"),
    ] {
        dir.file("manifest.yaml", &format!("{PACKAGE}\n{bad}"));
        dir.reject(expected);
    }
    dir.file(
        "manifest.yaml",
        &PACKAGE.replace("manifest: 1", "manifest: 2"),
    );
    dir.reject("/manifest");
    dir.file("manifest.yaml", &PACKAGE.replace("^0.1.0", "^1.0.0"));
    dir.reject("hostApi");
    dir.file("manifest.yaml", &PACKAGE.replace("python", "bash"));
    dir.reject("/runtime/type");
}

#[test]
fn failures_refer_to_the_original_section() {
    let dir = Package::new();
    for (fields, expected) in [
        ("mystery: false", "mystery"),
        ("params: { x: { type: string, typo: 1 } }", "typo"),
        ("params: { x: { ref: unknown } }", "unknown definition"),
        (
            "params: { x: { type: number, min: 2, max: 1 } }",
            "min exceeds max",
        ),
        (
            "params: { x: { type: integer, default: false } }",
            "invalid default",
        ),
        (
            "params: { x: { type: integer, options: [{id: one, value: 3}, {id: two, value: 3}] } }",
            "duplicate option",
        ),
        (
            "params: { x: { type: boolean, options: [{id: one, value: 1}] } }",
            "invalid option",
        ),
        (
            "params: { x: { type: string, multiple: true, minItems: 2, default: [] } }",
            "minItems",
        ),
        ("params: { x: { type: integer, preview: text } }", "preview"),
        ("outputs: { x: { type: file, preview: image } }", "preview"),
        ("outputs: { x: { type: string, preview: text } }", "preview"),
        (
            "params: { x: { type: file, extensions: [txt], filters: [{name: Text, extensions: [md]}] } }",
            "filters",
        ),
        (
            "inputs: { x: {type: string} }\nparams: { x: {type: string} }",
            "both declare",
        ),
        (
            "params: { x: { type: boolean, when: { field: params.x, equals: false } } }",
            "cyclic",
        ),
        (
            "params: { x: { type: string, options: {provider: run.py, dependsOn: [inputs.missing]} } }",
            "dependency",
        ),
        ("requires: [missing]", "unknown dependency group"),
        ("usesPrograms: [missing]", "unknown ID"),
        ("usesSettings: [missing]", "unknown ID"),
    ] {
        dir.app(fields);
        dir.reject("apps/convert.yaml");
        dir.reject(expected);
    }
}

#[test]
fn links_sources_and_resources_are_checked_from_the_root() {
    let dir = Package::new();
    for (entry, reason) in [
        ("../run.py", "package-relative"),
        ("C:/invalid.py", "package-relative"),
        ("/invalid.py", "package-relative"),
        ("script.ps1", "unsupported script"),
        ("missing.py", "cannot resolve"),
    ] {
        dir.file(
            "apps/convert.yaml",
            &format!("name: Convert\nentry: {entry}"),
        );
        dir.reject(reason);
    }
    dir.file("apps/convert.yaml", "source: manifest.yaml");
    dir.reject("cannot forward");
    dir.app("params: { flags: { type: string, options: { source: data.yaml } } }");
    dir.file("data.yaml", "source: data.yaml");
    dir.reject("static option");
    dir.file("data.yaml", "- {value: abc}");
    dir.reject("apps/convert.yaml");
    dir.reject("data.yaml");
    dir.file("data.yaml", "- {value: abc, label: A}");
    dir.reject("option id");
    dir.file("data.yaml", "- {id: letter, value: abc, label: A}");
    assert!(load(&dir.0).is_ok());
    assert!(load(&dir.0.join("missing")).is_err());
}

#[test]
fn malformed_and_ambiguous_yaml_is_never_executed() {
    let dir = Package::new();
    for data in [
        String::new(),
        "null".into(),
        "[]".into(),
        "{ unclosed".into(),
        format!("{PACKAGE}\n---\nextra: true"),
        format!("{PACKAGE}\nsettings: !include other.yaml"),
        format!("{PACKAGE}\nsettings: *missing"),
        format!("{PACKAGE}\nsettings: &self {{ fields: *self }}"),
        format!(
            "{PACKAGE}\nsettings: {{ fields: {{ value: {{ type: integer, default: .inf }} }} }}"
        ),
        format!("{PACKAGE}\nsettings: {{ fields: {{ x: {{ type: boolean, type: string }} }} }}"),
    ] {
        dir.file("manifest.yaml", &data);
        assert!(load(&dir.0).is_err(), "unexpectedly accepted {data}");
    }
    dir.file("manifest.yaml", PACKAGE);
    for contents in ["", "null", "[]", "name: x\nentry: run.py\nparams: {"] {
        dir.file("apps/convert.yaml", contents);
        dir.reject("apps/convert.yaml");
    }
    dir.app("params: { mode: {type: string, options: {source: options.json}} }");
    dir.file("options.json", r#"{"a":"one","a":"two"}"#);
    dir.reject("options.json");
}

#[test]
fn reject_unknown_keys_inside_nested_sections() {
    let dir = Package::new();
    for bad in [
        "platforms: [{os: windows, unsupported: true}]",
        "dependencies: {base: {file: run.py, unsupported: true}}",
        "programs: {probe: {unsupported: true}}",
        "docs: [{title: Test, path: run.py, unsupported: true}]",
        "settings: {commands: {setup: {name: Setup, entry: run.py, unsupported: true}}}",
        "definitions: {x: {type: integer, unsupported: true}}",
    ] {
        dir.file("manifest.yaml", &format!("{PACKAGE}\n{bad}"));
        dir.reject("unsupported");
    }
    dir.file("manifest.yaml", PACKAGE);
    for bad in [
        "params: { x: {type: string, options: {provider: run.py, typo: true}} }",
        "params: { x: {type: string, derive: {provider: run.py, typo: true}} }",
        "params: { x: {type: string, when: {field: inputs.x, typo: false}} }",
        "params: { x: {type: string}, y: {type: string, when: {field: params.x, not: {field: params.x, exists: false}}} }",
        "params: { x: {type: object, properties: {y: {type: string, typo: 1}}} }",
        "outputs: { x: {type: table, columns: {y: {type: integer, typo: 1}}} }",
        "inputs: { x: {type: file, filters: [{name: Text, extensions: [txt], typo: true}]}}",
        "params: { x: {type: array, items: {type: integer, typo: true}} }",
        "requires: [{group: core, typo: true}]",
        "confirm: true",
    ] {
        dir.app(bad);
        dir.reject("apps/convert.yaml");
    }
}

#[test]
fn unused_settings_secrets_and_program_cycles() {
    let dir = Package::new();
    dir.file(
        "manifest.yaml",
        &format!("{PACKAGE}\nsettings:\n  fields:\n    token: {{type: string, secret: true}}"),
    );
    dir.app("params: { x: {type: string, when: {field: settings.token, exists: true}} }");
    dir.reject("unavailable");
    dir.app("usesSettings: [token]\nparams: { x: {type: string, when: {field: settings.token, exists: true}} }");
    dir.reject("secret");
    dir.file(
        "manifest.yaml",
        &format!(
            "{PACKAGE}\nprograms: {{ probe: {{siblingOf: ffmpeg}}, ffmpeg: {{siblingOf: probe}} }}"
        ),
    );
    dir.reject("circular");
}
