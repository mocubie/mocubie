//! Developer commands that share the host's validation and runtime probes.
use super::{Output, Store, manifest};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

pub fn info() -> Value {
    json!({
        "version":env!("CARGO_PKG_VERSION"), "hostApi": manifest::HOST_API_VERSION,
        "manifest":1, "desktop":cfg!(feature="desktop"),
        "capabilities":["dev","dry-run","strict","schema","init","doctor","logs","history","cancel","batch","lifecycle","skip","autocomplete"]
    })
}

pub fn doctor(store: &Store) -> Result<Value> {
    let probe = |name| match store.program_version(name) {
        Ok((path, version)) => json!({"available":true,"path":path,"version":version}),
        Err(e) => json!({"available":false,"error":format!("{e:#}")}),
    };
    Ok(
        json!({"uv":probe("uv"), "node":probe("node"), "locale":store.locale()?,
        "storage":store.storage_config(),"logDirectory":store.log_dir(),
        "platform":std::env::consts::OS,"arch":std::env::consts::ARCH}),
    )
}

pub fn schema(words: &[&String]) -> Result<Value> {
    ensure!(words.len() <= 1, "Expected at most one schema name");
    let raw = match words.first().map(|s| s.as_str()).unwrap_or("manifest") {
        "manifest" => include_str!("../schemas/v1/manifest.schema.json"),
        "app" => include_str!("../schemas/v1/app.schema.json"),
        "definitions" => include_str!("../schemas/v1/definitions.schema.json"),
        "locale" => include_str!("../schemas/v1/locale.schema.json"),
        "options" => include_str!("../schemas/v1/options.schema.json"),
        "settings" => include_str!("../schemas/v1/settings.schema.json"),
        _ => bail!("Expected manifest, app, definitions, locale, options or settings"),
    };
    Ok(serde_json::from_str(raw)?)
}

pub fn validate(words: &[&String], out: &Output) -> Result<u8> {
    let (dir, strict) = match words {
        [dir] => (dir, false),
        [dir, flag] if *flag == "--strict" => (dir, true),
        _ => bail!("Expected validate DIR [--strict]"),
    };
    let (manifest, warnings) = manifest::load_with_warnings(Path::new(dir))?;
    let valid = !strict || warnings.is_empty();
    let apps = manifest["apps"].as_object().unwrap().len();
    out.show(
        &json!({"valid":valid,"packageId":manifest["id"],"version":manifest["version"],
        "hostApi":manifest["hostApi"],"apps":apps,"warnings":warnings}),
    );
    Ok(if valid { 0 } else { 2 })
}

pub fn init(words: &[&String]) -> Result<Value> {
    let [dir, a, b, c, d] = words else {
        bail!("Expected init DIR --id PACKAGE --runtime python|nodejs")
    };
    let (id, runtime) = match (a.as_str(), c.as_str()) {
        ("--id", "--runtime") => (*b, *d),
        ("--runtime", "--id") => (*d, *b),
        _ => bail!("Specify --id and --runtime exactly once"),
    };
    ensure!(
        id.contains('.')
            && id
                .split('.')
                .all(|part| part.starts_with(|c: char| c.is_ascii_lowercase())
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')),
        "Expected a reverse-domain package ID"
    );
    let (range, entry, script) = match runtime.as_str() {
        "python" => (
            ">=3.10 <3.14",
            "main.py",
            "def main(ctx):\n    return {\"result\": ctx.inputs[\"text\"]}\n",
        ),
        "nodejs" => (
            ">=22.15.0",
            "main.mjs",
            "export function main(ctx) {\n    return { result: ctx.inputs.text };\n}\n",
        ),
        _ => bail!("Expected python or nodejs"),
    };
    let root = Path::new(dir);
    let api = manifest::HOST_API_VERSION;
    let spec = format!(
        r#"manifest: 1
hostApi: "^{api}"
id: "{id}"
name: Text tools
version: "0.1.0"
runtime: {{ type: {runtime}, version: "{range}" }}
apps:
  run:
    name: Echo text
    entry: {entry}
    inputs:
      text: {{ type: string, required: true, label: Text }}
    outputs:
      result: {{ type: string, label: Result }}
"#
    );
    fs::create_dir(root).context("Choose a new directory inside an existing folder")?;
    let mut created = Vec::new();
    let result = (|| -> Result<Value> {
        for (name, text) in [("manifest.yaml", spec.as_str()), (entry, script)] {
            let path = root.join(name);
            let mut file = fs::File::create_new(&path)?;
            created.push(path);
            file.write_all(text.as_bytes())?;
        }
        manifest::load(root)?;
        Ok(
            json!({"path":std::path::absolute(root)?,"packageId":id,"appId":format!("{id}/run"),"runtime":runtime}),
        )
    })();
    if result.is_err() {
        for path in created {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(root);
    }
    result
}
