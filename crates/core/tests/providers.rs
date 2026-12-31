use anyhow::Result;
use mocubie_core::Store;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

struct Sandbox(PathBuf);

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn failed_item_keys_are_scoped_to_the_retry_run() -> Result<()> {
    let base = Sandbox(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(uuid::Uuid::new_v4().to_string()),
    );
    let source = base.0.join("source");
    fs::create_dir_all(&source)?;
    let host = Store::new(base.0.join("library"))?;
    fs::write(
        source.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.retry
version: "1.0.0"
name: Retry example
runtime: { type: nodejs, version: ">=22.15.0" }
apps:
  process:
    name: Process
    entry: app.mjs
    batch: {input: inputs.source}
    inputs:
      source: {type: file, required: true, extensions: [txt]}
    summary:
      size: {label: Size, format: bytes}
"#,
    )?;
    fs::write(
        source.join("app.mjs"),
        r#"
export function main(ctx) {
    if ("retryItems" in ctx) throw new Error("Private retry state leaked");
    if (typeof ctx.inputs.source !== "string") throw new Error("Expected one source");
    if (ctx.batch?.total > 1 && ctx.batch.stem === "b") {
        ctx.fail({code:"bad_input",message:"Invalid file"});
    }
    ctx.summary({size: 1536});
}
"#,
    )?;
    let pkg = host.dev(&source)?;
    let run = |request| {
        host.run(
            &pkg,
            "process",
            &request,
            Some("test-session"),
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        )
    };
    fs::write(source.join("a.txt"), "a")?;
    fs::write(source.join("b.txt"), "b")?;
    let a = source.join("a.txt");
    let single = run(json!({"inputs":{"source":[a]}}));
    assert_eq!(single["status"], "success", "{single}");
    assert!(single.get("items").is_none());
    for paths in [json!([a, source]), json!([]), json!([a, a])] {
        let bad = run(json!({"inputs":{"source":paths}}));
        assert_eq!(bad["status"], "failed", "{bad}");
        assert!(bad.get("items").is_none());
    }
    let first = run(json!({"inputs":{"source":source}}));
    assert_eq!(first["status"], "partial", "{first}");
    assert!(first["items"][1]["retryKey"].is_string());
    let retry_request =
        json!({"inputs":{"source":[source]},"retryItems":[first["items"][1]["retryKey"]]});
    let retry = run(retry_request.clone());
    assert_eq!(retry["status"], "success", "{retry}");
    assert_eq!(retry["summary"]["size"], 1536);
    assert_eq!(retry["summary"]["total"], 1);
    assert_eq!(retry["items"][0]["label"], "b.txt");
    assert_eq!(
        run(json!({"inputs":{"source":source}}))["summary"]["total"],
        2
    );
    fs::rename(source.join("b.txt"), source.join("c.txt"))?;
    let stale = run(retry_request);
    assert_eq!(stale["status"], "failed", "{stale}");
    assert!(stale.get("items").is_none());
    Ok(())
}

#[test]
fn live_derive_uses_only_declared_dependencies_and_run_revalidates() -> Result<()> {
    let base = Sandbox(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(uuid::Uuid::new_v4().to_string()),
    );
    let source = base.0.join("source");
    fs::create_dir_all(&source)?;
    let host = Store::new(base.0.join("library"))?;
    fs::write(
        source.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.duration
version: "1.0.0"
name: Dynamic limits
runtime: { type: nodejs, version: ">=22" }
apps:
  trim:
    name: Trim
    entry: trim.mjs
    inputs:
      duration: { type: integer, required: true }
    params:
      other: { type: integer }
      end:
        type: integer
        min: 1
        max: 90
        derive: { provider: end.mjs, dependsOn: [inputs.duration] }
    outputs:
      result: { type: integer }
"#,
    )?;
    fs::write(
        source.join("trim.mjs"),
        "export function main(ctx){return {result:ctx.params.end}}",
    )?;
    fs::write(
        source.join("end.mjs"),
        r#"
export function main(ctx) {
    if (Object.keys(ctx.params).length !== 0) throw new Error("Undeclared dependency");
    return {default:ctx.inputs.duration,max:ctx.inputs.duration};
}
"#,
    )?;
    let pkg = host.dev(&source)?;
    let draft = json!({"inputs":{"duration":25},"params":{"other":"editing"}});
    let result = host.derive(&pkg, "trim", "end", &draft)?;
    assert_eq!(result, json!({"default":25,"max":25}));
    assert!(
        host.derive(&pkg, "trim", "end", &json!({"inputs":{"duration":91}}))
            .is_err()
    );
    let run = |request| {
        host.run(
            &pkg,
            "trim",
            &request,
            None,
            false,
            &AtomicBool::new(false),
            &mut |_| {},
        )
    };
    let valid = run(json!({"inputs":{"duration":25}}));
    assert_eq!(valid["outputs"]["result"], 25, "{valid}");
    let invalid = run(json!({"inputs":{"duration":25},"params":{"end":30}}));
    assert_eq!(invalid["error"]["code"], "invalid_request");
    assert!(invalid["runId"].is_null());
    Ok(())
}
