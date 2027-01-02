//! Language resources are data. None of these checks execute an app or provider.
use mocubie_manifest::{load, load_localized, load_with_resources, options};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const BASE: &str = r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.locales
version: "1.0.0"
name: Example
tags: [demo]
runtime: {type: python, version: ">=3.10"}
apps:
  run: {source: app.yaml}
"#;
const FILES: &str = r#"
defaultLocale: en
locales:
  en: en.yaml
  fr: base.yaml
  fr-CA: region.yaml
"#;
struct Package(PathBuf);

impl Package {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = Self(std::env::temp_dir().join(format!(
            "mocubie-locale-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&dir.0).unwrap();
        dir.write("manifest.yaml", format!("{BASE}{FILES}"));
        dir.write("app.yaml", "name: Inspect\nentry: app.py\n");
        dir.write("app.py", "raise Exception('must never run')");
        dir.write(
            "en.yaml",
            "messages: { read: 'Read {n} on {disk}', unchanged: 'A {{literal}}' }",
        );
        dir.write(
            "base.yaml",
            "name: Base\nmessages: { read: '{disk}: {n} items, count {n}' }",
        );
        dir.write("region.yaml", "apps: {run: {name: Regional}}");
        dir
    }

    fn write(&self, path: &str, contents: impl AsRef<str>) {
        fs::write(self.0.join(path), contents.as_ref()).unwrap();
    }

    fn reject(&self, needles: &[&str]) {
        let err = format!("{:#}", load(&self.0).unwrap_err());
        for key in needles {
            assert!(err.contains(key), "{err} should contain {key}");
        }
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn split_translations_match_inline_sections_and_track_all_files() {
    let dir = Package::new();
    dir.write(
        "manifest.yaml",
        format!(
            "{BASE}  other: {{name: Other, entry: app.py}}
{FILES}definitions: {{source: fields.yaml}}
settings:
  fields:
    path: {{type: file, label: Path}}
"
        ),
    );
    dir.write("fields.yaml", "source: {type: file, label: Source}");
    dir.write(
        "app.yaml",
        "name: Inspect\nentry: app.py\ninputs: {source: {ref: source}}",
    );
    dir.write(
        "base.yaml",
        r#"
definitions: {source: {label: Fichier}}
settings: {fields: {path: {label: Chemin}}}
apps:
  run: {name: Vérifier}
  other: {name: Autre}
"#,
    );
    let inline = load_localized(&dir.0, "fr").unwrap();
    fs::create_dir(dir.0.join("fr")).unwrap();
    dir.write(
        "base.yaml",
        r#"
definitions: {source: fr/fields.yaml}
settings: {source: fr/settings.yaml}
apps:
  run: {source: fr/run.json}
  other: {name: Autre}
"#,
    );
    dir.write("fr/fields.yaml", "source: {label: Fichier}");
    dir.write("fr/settings.yaml", "fields: {path: {label: Chemin}}");
    dir.write("fr/run.json", r#"{"name":"Vérifier"}"#);
    let (original, files, _) = load_with_resources(&dir.0).unwrap();
    for file in ["fr/fields.yaml", "fr/settings.yaml", "fr/run.json"] {
        assert!(files.contains(std::path::Path::new(file)));
    }
    let split = load_localized(&dir.0, "fr").unwrap();
    assert_eq!(original, inline.original);
    assert_eq!(split.manifest, inline.manifest);
    let regional = load_localized(&dir.0, "fr-CA").unwrap();
    let app = &regional.manifest["apps"]["run"];
    assert_eq!(app["name"], "Regional");
    assert_eq!(app["inputs"]["source"]["label"], "Fichier");
    assert_eq!(regional.manifest["apps"]["other"]["name"], "Autre");
    assert_eq!(
        regional.manifest["settings"]["fields"]["path"]["label"],
        "Chemin"
    );
}

#[test]
fn translation_sources_are_scoped_and_validated_like_inline_text() {
    let dir = Package::new();
    dir.write("region.yaml", "apps: {run: {source: missing.yaml}}");
    load_localized(&dir.0, "fr").unwrap();
    assert!(load_localized(&dir.0, "fr-CA").is_err());
    dir.reject(&["region.yaml", "/apps/run", "missing.yaml"]);
    dir.write("region.yaml", "apps: {run: {source: ../outside.yaml}}");
    dir.reject(&["region.yaml", "/apps/run", "package-relative"]);
    dir.write(
        "region.yaml",
        "apps: {run: {source: run.yaml, name: Mixed}}",
    );
    dir.reject(&["region.yaml", "/apps/run", "name"]);
    dir.write("region.yaml", "apps: {run: {source: run.yaml}}");
    for (body, key) in [
        ("source: more.yaml", "cannot forward"),
        ("entry: unsafe.py", "entry"),
        ("name: ' '", "name"),
        ("inputs: {newField: {label: Text}}", "inputs"),
        ("name: One\nname: Two", "invalid YAML"),
    ] {
        dir.write("run.yaml", body);
        dir.reject(&["region.yaml", "/apps/run", "run.yaml", key]);
    }
}

#[test]
fn message_files_share_one_namespace_and_fall_back_per_id() {
    let dir = Package::new();
    dir.write(
        "en.yaml",
        "messages: [{source: common.yaml}, {source: run.yaml}]",
    );
    dir.write("common.yaml", "source: Source\nunchanged: Done");
    dir.write("run.yaml", "read: 'Read {n} on {disk}'");
    dir.write("base.yaml", "messages: {source: Fichier}");
    dir.write("region.yaml", "messages: [{source: local.json}]");
    dir.write("local.json", r#"{"read":"{disk} : {n}"}"#);
    let (_, files, _) = load_with_resources(&dir.0).unwrap();
    for file in ["common.yaml", "run.yaml", "local.json"] {
        assert!(files.contains(std::path::Path::new(file)));
    }
    let view = load_localized(&dir.0, "fr-CA").unwrap();
    assert_eq!(
        view.messages,
        json!({"read":"{disk} : {n}", "source":"Fichier", "unchanged":"Done"})
    );
    assert!(view.manifest.get("messages").is_none());

    dir.write("run.yaml", "source: Duplicate");
    dir.reject(&["en.yaml", "run.yaml", "common.yaml", "duplicate", "source"]);
    dir.write("run.yaml", "read: 'Read {n} on {disk}'");
    for (body, key) in [
        (r#"{"read":"{disk}"}"#, "placeholder mismatch"),
        (r#"{"unknown":"New"}"#, "unknown message key"),
        (r#"{"bad-id":"New"}"#, "bad-id"),
        (r#"{"read":" "}"#, "read"),
        (r#"{"messages":{"read":"Nested"}}"#, "/messages/messages"),
        ("[]", "expected a message map"),
    ] {
        dir.write("local.json", body);
        dir.reject(&["region.yaml", "local.json", key]);
    }
    for invalid in ["[]", "[missing.yaml]", "[{source: run.yaml, extra: X}]"] {
        dir.write("region.yaml", format!("messages: {invalid}"));
        dir.reject(&["region.yaml", "/messages"]);
    }
}

#[test]
fn chinese_system_tags_preserve_exact_overrides_and_match_the_same_region() {
    let dir = Package::new();
    dir.write(
        "manifest.yaml",
        format!("{BASE}defaultLocale: en\nlocales: {{en: en.yaml, zh-CN: base.yaml, zh-Hans-CN: region.yaml}}\ndocs: [{{id: guide, title: Guide, path: guide.md, locale: zh-CN}}]"),
    );
    dir.write("guide.md", "# Guide");
    let view = load_localized(&dir.0, "ZH-Hans-cn").unwrap();
    assert_eq!(view.manifest["name"], "Base");
    assert_eq!(view.manifest["apps"]["run"]["name"], "Regional");
    assert_eq!(view.messages["read"], "{disk}: {n} items, count {n}");
    assert_eq!(view.manifest["docs"][0]["path"], "guide.md");
    for tag in ["zh-Hant-CN", "zh-Hant-TW", "zh-Hans-SG"] {
        let view = load_localized(&dir.0, tag).unwrap();
        assert_eq!(view.manifest["name"], "Example");
        assert!(view.manifest["docs"].as_array().unwrap().is_empty());
    }
}

#[test]
fn form_layout_is_an_app_only_choice_preserved_by_localization() {
    let dir = Package::new();
    let app = "name: Inspect\nentry: app.py\n";
    for layout in ["split", "sidebar"] {
        dir.write("app.yaml", format!("{app}formLayout: {layout}\n"));
        let view = load_localized(&dir.0, "fr-CA").unwrap();
        assert_eq!(view.manifest["apps"]["run"]["formLayout"], layout);
    }
    for invalid in ["compact", "true"] {
        dir.write("app.yaml", format!("{app}formLayout: {invalid}\n"));
        dir.reject(&["formLayout"]);
    }
    dir.write("app.yaml", app);
    dir.write(
        "manifest.yaml",
        format!("{BASE}settings:\n  commands:\n    check: {{name: Check, entry: app.py, formLayout: sidebar}}\n"),
    );
    dir.reject(&["formLayout"]);
}

#[test]
fn batch_requires_one_scalar_file_and_an_optional_save_directory() {
    let dir = Package::new();
    let app = "name: Inspect\nentry: app.py\ninputs:\n  src: {type: file, required: true}\n  other: {type: file, multiple: true, required: true}\nparams:\n  dest: {type: directory, mode: save}\n";
    for bad in [
        "true",
        "false",
        "{}",
        "{input: [inputs.src, inputs.other]}",
        "{input: inputs.other}",
        "{input: inputs.unknown}",
        "{input: inputs.src, outputDir: params.missing}",
    ] {
        dir.write("app.yaml", format!("{app}batch: {bad}"));
        dir.reject(&["batch"]);
    }
    dir.write("app.yaml", format!("{app}retryItems: true"));
    assert!(load(&dir.0).is_err());
    dir.write(
        "app.yaml",
        format!("{app}batch: {{input: inputs.src, outputDir: params.dest}}"),
    );
    let view = load_localized(&dir.0, "zh-CN").unwrap();
    assert_eq!(
        view.original["apps"]["run"]["inputs"]["src"]["type"],
        "file"
    );
    assert_eq!(
        view.manifest["apps"]["run"]["inputs"]["src"]["multiple"],
        true
    );
    assert_eq!(
        view.manifest["apps"]["run"]["params"]["recursive"]["default"],
        false
    );
    assert!(
        view.manifest["apps"]["run"]["params"]
            .get("skipExisting")
            .is_none()
    );

    let app = app.replace(
        "params:\n",
        "params:\n  skipExisting: {type: boolean, default: false, label: Keep files}\n",
    );
    dir.write("app.yaml", format!("{app}batch: {{input: inputs.src}}"));
    let view = load_localized(&dir.0, "zh-CN").unwrap();
    let option = &view.manifest["apps"]["run"]["params"]["skipExisting"];
    assert_eq!(option["label"], "Keep files");
    assert_eq!(option["default"], false);
    assert!(option.get("when").is_none());
}

#[test]
fn program_labels_follow_locale_fallback_without_changing_executable_settings() {
    let dir = Package::new();
    dir.write(
        "manifest.yaml",
        format!(
            "{BASE}{FILES}
settings:
  fields: {{path: {{type: file, label: Executable path}}}}
programs:
  tool-cli: {{setting: path, label: Compiler}}
  tool.info: {{siblingOf: tool-cli, optional: true, label: Details}}
  helper: {{}}
"
        ),
    );
    dir.write(
        "base.yaml",
        "programs: {tool-cli: {label: Compilateur}, tool.info: {label: Détails}}",
    );
    dir.write("region.yaml", "programs: {tool.info: {label: Infos}}");
    load(&dir.0).unwrap();
    let view = load_localized(&dir.0, "fr-CA").unwrap();
    let programs = &view.manifest["programs"];
    assert_eq!(
        programs["tool-cli"],
        json!({"setting":"path","label":"Compilateur"})
    );
    assert_eq!(
        programs["tool.info"],
        json!({"siblingOf":"tool-cli","optional":true,"label":"Infos"})
    );
    assert_eq!(programs["helper"], json!({}));
    assert_eq!(view.original["programs"]["tool.info"]["label"], "Details");
    assert_eq!(
        load_localized(&dir.0, "de").unwrap().manifest["programs"],
        view.original["programs"]
    );
    for invalid in [
        "missing: {label: Unknown}",
        "tool-cli: {label: ' '}",
        "tool-cli: Compiler",
        "tool-cli: {setting: path}",
        "tool.info: {optional: false}",
        "tool.info: {siblingOf: helper}",
    ] {
        dir.write("region.yaml", format!("programs: {{{invalid}}}"));
        dir.reject(&["region.yaml", "programs"]);
    }
    dir.write("region.yaml", "{}");
    for label in ["' '", "42", "null"] {
        dir.write(
            "manifest.yaml",
            format!("{BASE}programs: {{tool: {{label: {label}}}}}"),
        );
        dir.reject(&["programs", "label"]);
    }
}

#[test]
fn summary_translates_declared_text_only() {
    let dir = Package::new();
    let app = "name: Inspect\nentry: app.py\nsummary:\n";
    dir.write("app.yaml", format!("{app}  speed: {{label: Speed, unit: lines/s}}\n  size: {{label: Size, format: bytes, warnIfPositive: true}}"));
    dir.write(
        "base.yaml",
        "apps: {run: {summary: {speed: {label: Vitesse, unit: lignes/s}, size: {label: Taille}}}}",
    );
    let view = load_localized(&dir.0, "fr").unwrap();
    let metrics = &view.manifest["apps"]["run"]["summary"];
    assert_eq!(
        metrics["speed"],
        json!({"label":"Vitesse","unit":"lignes/s"})
    );
    assert_eq!(
        metrics["size"],
        json!({"label":"Taille","format":"bytes","warnIfPositive":true})
    );
    for invalid in [
        "size: {format: durationMs}",
        "size: {unit: B}",
        "unknown: {label: Other}",
        "size: {warnIfPositive: false}",
    ] {
        dir.write(
            "base.yaml",
            format!("apps: {{run: {{summary: {{{invalid}}}}}}}"),
        );
        dir.reject(&["base.yaml"]);
    }
    dir.write("base.yaml", "{}");
    for invalid in [
        "size: {label: Size, unit: B, format: bytes}",
        "size: {format: size}",
        "failed: {label: OK}",
        "size: {label: Size, format: other}",
    ] {
        dir.write("app.yaml", format!("{app}  {invalid}"));
        dir.reject(&["summary"]);
    }
}

#[test]
fn language_files_cannot_replace_help_targets() {
    let dir = Package::new();
    dir.write(
        "manifest.yaml",
        format!("{BASE}{FILES}docs: [{{id: guide, title: Guide, path: guide.md}}]"),
    );
    dir.write("guide.md", "# Title {#intro}");
    dir.write("app.yaml", "name: Inspect\nentry: app.py\nhelp: {doc: guide, anchor: intro}\nparams: {qc: {type: integer, help: {doc: guide}}}");
    for edits in [
        "apps: {run: {help: {doc: guide}}}",
        "apps: {run: {params: {qc: {help: {doc: guide, anchor: intro}}}}}",
        "docs: {guide: {title: Test, anchor: intro}}",
        "docs: {guide: {doc: other}}",
    ] {
        dir.write("base.yaml", edits);
        dir.reject(&["base.yaml"]);
    }
}

#[test]
fn matching_is_case_insensitive_and_sparse_at_every_level() {
    let dir = Package::new();
    dir.write("app.yaml", "name: Inspect\nentry: app.py\ntags: [one, two]");
    dir.write(
        "manifest.yaml",
        format!(
            "{BASE}{FILES}
dependencies:
  base: {{file: app.py, name: Helpers}}
settings:
  fields: {{token: {{type: string, secret: true, label: Token}}}}
  commands:
    setup: {{entry: app.py, name: Setup, group: Tools}}
    update: {{entry: app.py, name: Update, group: Tools}}
"
        ),
    );
    dir.write(
        "base.yaml",
        r#"
name: Base
tags: [tag1, tag2]
apps: {run: {name: Ignored, tags: [base]}}
dependencies: {base: {name: Tools}}
settings:
  fields: {token: {label: Key}}
  commands:
    setup: {group: Settings}
messages:
  read: '{disk}: {n} items, count {n}'
"#,
    );
    dir.write(
        "region.yaml",
        r#"
apps: {run: {name: Regional, tags: [a, b, c]}}
settings:
  commands:
    update: {group: Maintain}
"#,
    );
    let snapshot = load_localized(&dir.0, "FR-ca").unwrap();
    assert_eq!(snapshot.original, load(&dir.0).unwrap());
    let m = &snapshot.manifest;
    assert_eq!(m["name"], "Base");
    assert_eq!(m["tags"], json!(["tag1", "tag2"]));
    assert_eq!(
        m["settings"]["fields"]["token"],
        json!({"type":"string","secret":true,"label":"Key"})
    );
    assert_eq!(m["dependencies"]["base"]["name"], "Tools");
    assert_eq!(m["apps"]["run"]["name"], "Regional");
    assert_eq!(m["apps"]["run"]["tags"], json!(["a", "b", "c"]));
    assert_eq!(m["settings"]["commands"]["setup"]["group"], "Maintain");
    assert_eq!(m["settings"]["commands"]["update"]["group"], "Maintain");
    assert_eq!(
        snapshot.messages,
        json!({"read":"{disk}: {n} items, count {n}","unchanged":"A {{literal}}"})
    );
    assert!(m.get("messages").is_none());
    let base = load_localized(&dir.0, "fr-BE").unwrap();
    assert_eq!(base.manifest["apps"]["run"]["name"], "Ignored");
    assert_eq!(base.manifest["apps"]["run"]["tags"], json!(["base"]));
    let en = load_localized(&dir.0, "EN-us").unwrap();
    assert_eq!(en.manifest, en.original);
    assert_eq!(en.messages["read"], "Read {n} on {disk}");
    dir.write("base.yaml", "name: New");
    assert_eq!(snapshot.manifest["name"], "Base");
    assert_eq!(
        load_localized(&dir.0, "fr").unwrap().manifest["name"],
        "New"
    );
}

#[test]
fn option_ids_and_attribute_origins_survive_external_files_and_nested_refs() {
    let dir = Package::new();
    dir.write(
        "manifest.yaml",
        format!("{BASE}{FILES}definitions: {{source: definitions.yaml}}"),
    );
    dir.write(
        "definitions.yaml",
        r#"
  mode:
    type: string
    label: Mode
    options: {source: labels.yaml}
  row:
    type: array
    items:
      type: object
      properties:
        field: {type: string, placeholder: Initial}
"#,
    );
    dir.write(
        "labels.yaml",
        r#"[{id: alpha, value: "a/b", label: First}, {id: beta, value: "~"}]"#,
    );
    dir.write(
        "app.yaml",
        r#"
name: Convert
entry: app.py
params:
  local: {ref: mode, label: Mode, group: Select, default: "a/b"}
  inherited: {ref: mode, group: Select}
  other: {ref: mode, group: Other, options: [{id: beta, value: second}, {id: alpha, value: first}]}
  size: {type: integer, options: [{id: double, value: 2, label: Two}, {id: single, value: 1}, {id: triple, value: 3}], unit: MB}
  bool: {type: boolean, options: [{id: enabled, value: true}, {id: disabled, value: false}], default: false}
  values: {ref: row}
outputs:
  result:
    type: table
    columns:
      status: {ref: mode}
"#,
    );
    dir.write(
        "base.yaml",
        r#"
definitions:
  mode:
    label: Translate
    options: {alpha: One}
  row:
    items:
      properties:
        field: {placeholder: Enter}
apps:
  run:
    params:
      inherited: {group: Common}
      other: {group: Common, options: {alpha: Premier}}
      size: {unit: Mo, options: {single: One, double: Deux}}
      bool: {options: {disabled: "No"}}
"#,
    );
    dir.write(
        "region.yaml",
        r#"
definitions:
  mode:
    options: {beta: Regional}
apps:
  run:
    params:
      size: {options: {single: Specific}}
"#,
    );
    let view = load_localized(&dir.0, "fr-CA").unwrap();
    assert_eq!(load(&dir.0).unwrap(), view.original);
    let app = &view.manifest["apps"]["run"];
    let p = &app["params"];
    assert_eq!(p["local"]["label"], "Mode");
    assert_eq!(p["local"]["default"], "a/b");
    assert_eq!(p["inherited"]["label"], "Translate");
    assert_eq!(p["local"]["group"], "Common");
    assert_eq!(p["other"]["group"], "Common");
    assert_ne!(
        view.original["apps"]["run"]["params"]["other"]["group"],
        view.original["apps"]["run"]["params"]["local"]["group"]
    );
    assert_eq!(
        p["local"]["options"],
        json!([{"id":"alpha","value":"a/b","label":"One"},{"id":"beta","value":"~","label":"Regional"}])
    );
    assert!(
        view.original["definitions"]["mode"]["options"][1]
            .get("label")
            .is_none()
    );
    assert_eq!(
        app["outputs"]["result"]["columns"]["status"]["options"],
        p["local"]["options"]
    );
    assert_eq!(
        p["other"]["options"],
        json!([{"id":"beta","value":"second","label":"second"},{"id":"alpha","value":"first","label":"Premier"}])
    );
    assert_eq!(
        p["size"]["options"],
        json!([
            {"id":"double","value":2,"label":"Deux"},
            {"id":"single","value":1,"label":"Specific"},
            {"id":"triple","value":3,"label":"3"}
        ])
    );
    assert_eq!(p["size"]["unit"], "Mo");
    assert_eq!(
        p["bool"]["options"],
        json!([{"id":"enabled","value":true,"label":"true"},{"id":"disabled","value":false,"label":"No"}])
    );
    assert_eq!(p["bool"]["default"], false);
    assert_eq!(options(&p["bool"]).unwrap()[1]["value"], false);
    assert_eq!(
        p["values"]["items"]["properties"]["field"]["placeholder"],
        "Enter"
    );
    for bad in [
        "apps: {run: {params: {inherited: {label: Invalid}}}}",
        "apps: {run: {params: {local: {options: {beta: Invalid}}}}}",
        "apps: {run: {params: {values: {items: {properties: {field: {placeholder: Wrong}}}}}}}",
    ] {
        dir.write("region.yaml", bad);
        dir.reject(&["region.yaml", "inherited", "/definitions/"]);
    }
}

#[test]
fn filters_keep_order_extensions_and_names_without_ids() {
    let dir = Package::new();
    dir.write(
        "manifest.yaml",
        format!("{BASE}{FILES}definitions: {{source: definitions.yaml}}"),
    );
    dir.write(
        "definitions.yaml",
        r#"
  media:
    type: file
    filters:
      - {id: media, name: All, extensions: [mp3, mp4]}
      - {id: Audio, name: Audio, extensions: [mp3]}
      - {id: audio, name: Wave, extensions: [wav]}
      - {name: Other, extensions: [mov]}
      - {id: video, name: Video, extensions: [mp4]}
"#,
    );
    dir.write(
        "app.yaml",
        r#"
name: Inspect
entry: app.py
inputs:
  fromFile: {ref: media}
params:
  toFile:
    ref: media
    mode: save
    filters:
      - {id: video, name: Movie, extensions: [mkv, mp4]}
      - {id: audio, name: Music, extensions: [aac]}
"#,
    );
    dir.write(
        "base.yaml",
        r#"
definitions:
  media:
    filters:
      video: {name: Clip}
      Audio: {name: Sound}
      media: {name: Media}
apps:
  run:
    params:
      toFile:
        filters:
          video: {name: Film}
"#,
    );
    dir.write(
        "region.yaml",
        "definitions: {media: {filters: {video: {name: Cinema}}}}",
    );
    let localized = load_localized(&dir.0, "fr-CA").unwrap();
    assert_eq!(localized.original, load(&dir.0).unwrap());
    let original = &localized.original["definitions"]["media"]["filters"];
    let app = &localized.manifest["apps"]["run"];
    let displayed = &app["inputs"]["fromFile"]["filters"];
    assert_eq!(
        displayed,
        &localized.manifest["definitions"]["media"]["filters"]
    );
    assert_eq!(displayed.as_array().unwrap().len(), 5);
    for (ix, expected) in ["Media", "Sound", "Wave", "Other", "Cinema"]
        .iter()
        .enumerate()
    {
        assert_eq!(displayed[ix]["name"], *expected);
        assert_eq!(displayed[ix]["id"], original[ix]["id"]);
        assert_eq!(displayed[ix]["extensions"], original[ix]["extensions"]);
    }
    assert_eq!(
        app["params"]["toFile"]["filters"],
        json!([
            {"id":"video","name":"Film","extensions":["mkv","mp4"]},
            {"id":"audio","name":"Music","extensions":["aac"]}
        ])
    );
    dir.write(
        "region.yaml",
        "apps: {run: {inputs: {fromFile: {filters: {video: {name: Wrong}}}}}}",
    );
    dir.reject(&["region.yaml", "inherited", "/definitions/media/filters"]);
    for bad in [
        "{Video: {name: Invalid}}",
        "{Other: {name: Invalid}}",
        "{'0': {name: Invalid}}",
        "{media: {extensions: [mp3]}}",
        "{audio: {name: '  '}}",
        "{media: Translated}",
        "[{id: media, name: Invalid}]",
    ] {
        dir.write(
            "region.yaml",
            format!("definitions:\n  media:\n    filters: {bad}"),
        );
        dir.reject(&["region.yaml", "/definitions/media/filters"]);
    }
}

#[test]
fn json_option_sources_keep_ids_separate_from_values_and_yaml_key_types() {
    let dir = Package::new();
    dir.write(
        "app.yaml",
        r#"
name: Inspect
entry: app.py
params:
  options:
    type: string
    options: {source: options.json}
    default: smart
  filters:
    type: number
    options: [{id: fractional, value: 0.75}]
  payload:
    type: json
    default: {options: [{id: example, value: data}]}
"#,
    );
    dir.write(
        "options.json",
        r#"[
      {"id":"detectLanguage","value":"smart","label":"Detect"},
      {"id":"smart","value":"320"},
      {"id":"true","value":"literal"},
      {"id":"null","value":"none"},
      {"id":"original","value":"auto","label":"Automatic"}
    ]"#,
    );
    dir.write(
        "base.yaml",
        r#"
apps:
  run:
    params:
      options:
        options:
          smart: Best
          "true": Quoted
          "null": None
          detectLanguage: Analyze
"#,
    );
    dir.write(
        "manifest.yaml",
        format!("{BASE}{}", FILES.replace("region.yaml", "region.json")),
    );
    dir.write(
        "region.json",
        r#"{"apps":{"run":{"params":{"options":{"options":{"detectLanguage":"Regional"}}}}}}"#,
    );
    let localized = load_localized(&dir.0, "fr-CA").unwrap();
    assert_eq!(localized.original, load(&dir.0).unwrap());
    let fields = &localized.manifest["apps"]["run"]["params"];
    assert_eq!(fields["options"]["default"], "smart");
    assert_eq!(
        fields["options"]["options"],
        json!([
            {"id":"detectLanguage","value":"smart","label":"Regional"},
            {"id":"smart","value":"320","label":"Best"},
            {"id":"true","value":"literal","label":"Quoted"},
            {"id":"null","value":"none","label":"None"},
            {"id":"original","value":"auto","label":"Automatic"}
        ])
    );
    assert_eq!(fields["filters"]["options"][0]["label"], "0.75");
    assert_eq!(fields["filters"]["options"][0]["value"], 0.75);
    assert_eq!(
        fields["payload"]["default"],
        json!({"options":[{"id":"example","value":"data"}]})
    );
    let default = load_localized(&dir.0, "en").unwrap();
    assert_eq!(
        default.manifest["apps"]["run"]["params"]["options"]["options"][1]["label"],
        "320"
    );
    for bad in [
        "true: Unquoted",
        "null: Unquoted",
        "320: Number",
        "'320': Quoted",
        "0: Index",
        "smart: One, smart: Two",
    ] {
        dir.write(
            "base.yaml",
            format!("apps:\n  run:\n    params:\n      options:\n        options: {{{bad}}}"),
        );
        dir.reject(&["base.yaml"]);
    }
    dir.write("base.yaml", "{}");
    dir.write(
        "region.json",
        r#"{"apps":{"run":{"params":{"options":{"options":{"smart":"One","smart":"Two"}}}}}}"#,
    );
    dir.reject(&["region.json"]);
}

#[test]
fn document_body_selection_and_title_fallback_are_independent() {
    let dir = Package::new();
    for path in ["en.md", "fr.md", "regional.md", "extra.md"] {
        dir.write(path, "Title");
    }
    let docs = format!(
        "{BASE}{FILES}docs:
  - {{id: guide, title: Guide, path: en.md}}
  - {{title: Other, path: extra.md}}
  - {{id: guide, title: Guide, path: fr.md, locale: fr}}
  - {{id: guide, title: Guide, path: regional.md, locale: fr-CA}}
"
    );
    dir.write("manifest.yaml", &docs);
    dir.write("base.yaml", "docs: {guide: {title: Translated}}");
    for (lang, file, title) in [
        ("fr-CA", "regional.md", "Translated"),
        ("FR-be", "fr.md", "Translated"),
        ("de", "en.md", "Guide"),
    ] {
        let view = load_localized(&dir.0, lang).unwrap();
        assert_eq!(view.original["docs"].as_array().unwrap().len(), 4);
        let chosen = view.manifest["docs"].as_array().unwrap();
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[0]["title"], title);
        assert_eq!(chosen[0]["path"], file);
        assert_eq!(chosen[1]["title"], "Other");
        assert_eq!(chosen[1]["path"], "extra.md");
    }
    for bad in [
        "{Other: {title: Invalid}}",
        "{'0': {title: Invalid}}",
        "{guide: {path: extra.md}}",
        "[{id: guide, title: Invalid}]",
    ] {
        dir.write("region.yaml", format!("docs: {bad}"));
        dir.reject(&["region.yaml", "/docs"]);
    }
    dir.write("region.yaml", "{}");
    dir.write("manifest.yaml", docs.replace("locale: fr-CA", "locale: EN"));
    dir.reject(&["duplicate", "guide"]);
}

#[test]
fn missing_unused_resources_only_fail_full_validation() {
    let dir = Package::new();
    fs::remove_file(dir.0.join("region.yaml")).unwrap();
    load_localized(&dir.0, "FR").unwrap();
    load_localized(&dir.0, "de").unwrap();
    assert!(load_localized(&dir.0, "fr-CA").is_err());
    dir.reject(&["region.yaml"]);
    dir.write(
        "manifest.yaml",
        format!("{BASE}defaultLocale: fr-CA\nlocales: {{fr: absent.yaml}}"),
    );
    let original = load_localized(&dir.0, "fr-CA").unwrap();
    assert_eq!(original.messages, json!({}));
    assert_eq!(original.original, original.manifest);
}

#[test]
fn language_files_cannot_modify_execution_or_invent_labels() {
    let dir = Package::new();
    dir.write(
        "app.yaml",
        r#"
name: Inspect
entry: app.py
params:
  mode: {type: string, options: [{id: alpha, value: a, label: A}], group: Main}
  alt: {type: string, options: {provider: app.py}, group: Main}
  level: {type: integer, options: [{id: low, value: 1}, {id: high, value: 2}], default: 1}
"#,
    );
    for (bad, key) in [
        ("entry: ignored.py", "entry"),
        ("usesPrograms: [ffmpeg]", "usesPrograms"),
        ("usesSettings: [token]", "usesSettings"),
        ("requires: [other]", "requires"),
        ("params: {mode: {type: file}}", "type"),
        ("params: {mode: {options: {obsolete: X}}}", "obsolete"),
        ("params: {mode: {options: {a: X}}}", "unknown ID"),
        ("params: {mode: {options: {Alpha: X}}}", "unknown ID"),
        (
            "params: {mode: {options: [{value: a, label: X}]}}",
            "options",
        ),
        (
            "params: {mode: {options: [{id: alpha, label: X}]}}",
            "options",
        ),
        ("params: {mode: {options: {alpha: {label: X}}}}", "options"),
        ("params: {mode: {options: {alpha: ' '}}}", "options"),
        ("params: {mode: {options: {alpha: 1}}}", "options"),
        ("params: {mode: {label: Mode}}", "label"),
        (
            "params: {mode: {group: Alpha}, alt: {group: Beta}}",
            "conflicts",
        ),
        ("params: {alt: {options: {key: X}}}", "dynamic"),
        ("params: {level: {default: 2}}", "default"),
        ("params: {level: {options: {'1': Bad}}}", "options"),
        ("params: {removed: {label: X}}", "removed"),
        ("name: ' '", "name"),
        ("name: {en: Test}", "name"),
        ("when: {}", "when"),
    ] {
        dir.write("region.yaml", format!("apps:\n  run:\n    {bad}\n"));
        dir.reject(&["region.yaml", "/apps/run", key]);
    }
    for (bad, key) in [
        ("apps: {missing: {name: X}}", "missing"),
        ("apps: {run: {source: 42}}", "source"),
        ("programs: {probe: {setting: x}}", "programs"),
        ("name: X\nname: Y", "invalid YAML"),
        ("name: X\nid: BAD", "id"),
    ] {
        dir.write("region.yaml", bad);
        dir.reject(&["region.yaml", key]);
    }
}

#[test]
fn templates_are_plain_text_with_exact_sets_of_named_parameters() {
    let dir = Package::new();
    dir.write(
        "region.yaml",
        "messages: {read: '{{{n}}} {disk} {n}', unchanged: '{{x}}'}",
    );
    load(&dir.0).unwrap();
    for (bad, key) in [
        ("messages: {read: '{n} {file}'}", "disk"),
        ("messages: {read: '{n} {file}'}", "file"),
        ("messages: {missing: 'Other'}", "missing"),
        ("messages: {read: '{n}'}", "disk"),
        ("messages: {read: '{disk} {n:02}'}", "placeholder"),
        ("messages: {read: '{disk} {n.key}'}", "placeholder"),
        ("messages: {read: '{disk} {}'}", "placeholder"),
        ("messages: {read: '{disk} {1}'}", "placeholder"),
        ("messages: {read: '{disk} {n'}", "unclosed"),
        ("messages: {read: 'x}' }", "closing"),
        ("messages: {read: '  '}", "read"),
    ] {
        dir.write("region.yaml", bad);
        dir.reject(&["region.yaml", key]);
    }
    dir.write("en.yaml", "name: Example\nmessages: {}");
    dir.reject(&["en.yaml", "only messages"]);
    dir.write("en.yaml", "messages: {read: 'bad {'}");
    dir.reject(&["en.yaml", "read"]);
    dir.write(
        "manifest.yaml",
        format!("{BASE}defaultLocale: en\nlocales: {{fr: base.yaml}}"),
    );
    dir.reject(&["base.yaml", "default"]);
}

#[test]
fn invalid_tags_duplicates_and_traversal_are_rejected() {
    let dir = Package::new();
    for (bad, key) in [
        ("locales: {en: en.yaml}", "defaultLocale"),
        ("defaultLocale: en_US", "defaultLocale"),
        (
            "defaultLocale: fr-CA\nlocales: {de: base.yaml, DE: region.yaml}",
            "duplicate",
        ),
        (
            "defaultLocale: en\nlocales: {fr: ../base.yaml}",
            "package-relative",
        ),
        (
            "defaultLocale: en\nlocales: {fr: /tmp/injected.yaml}",
            "package-relative",
        ),
        ("defaultLocale: en\nlocales: {xx-a: base.yaml}", "xx-a"),
        (
            "docs: [{id: doc, title: X, path: app.py, locale: 'e'}]",
            "locale",
        ),
    ] {
        dir.write("manifest.yaml", format!("{BASE}{bad}"));
        dir.reject(&[key]);
    }
}

#[test]
fn display_strings_never_accept_inline_translations() {
    let dir = Package::new();
    dir.write(
        "manifest.yaml",
        BASE.replace("name: Example", "name: {en: Example, fr: Ancien}"),
    );
    dir.reject(&["name"]);
    assert!(load_localized(&dir.0, "fr").is_err());
    dir.write("manifest.yaml", BASE);
    dir.write("app.yaml", "name: Test\nentry: app.py\nparams:\n  input: {type: string, options: {source: options.yaml}}");
    dir.write(
        "options.yaml",
        "[{id: alpha, value: a, label: {en: Yes, fr: Oui}}]",
    );
    dir.reject(&["options.yaml", "label"]);
}

#[test]
fn localized_views_keep_the_original_manifest_for_every_locale() {
    let dir = Package::new();
    let raw = load(&dir.0).unwrap();
    for lang in raw["locales"].as_object().unwrap().keys() {
        let view = load_localized(&dir.0, lang).unwrap();
        assert_eq!(view.original, raw);
        assert_eq!(view.manifest["id"], raw["id"]);
        assert!(view.manifest["name"].is_string());
        assert!(view.messages.is_object());
    }
}
