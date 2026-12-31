use mocubie_runner::{Invocation, auxiliary, run};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

struct Fixture {
    base: PathBuf,
    ctx: Value,
    entry: PathBuf,
    modules: PathBuf,
    cancel: AtomicBool,
    secrets: Vec<String>,
    environment: Vec<(String, String)>,
    interpreter: PathBuf,
}

impl Fixture {
    fn new(interpreter: PathBuf, filename: &str, source: &str) -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("target")
            .join(format!("runner test {}", Uuid::new_v4()));
        let package = base.join("package");
        let temp = base.join("temp");
        let data = base.join("data");
        let modules = base.join("env/node_modules");
        for dir in [&package, &temp, &data, &modules] {
            fs::create_dir_all(dir).unwrap();
        }
        let entry = package.join(filename);
        fs::write(&entry, source).unwrap();
        let ctx = json!({
            "runId":"test-run","sessionId":null,"appId":"org.example.test/run",
            "inputs":{"text":"one"},"params":{},"settings":{"secret":"secret-value"},
            "paths":{"package":package,"temp":temp,"data":data}
        });
        Self {
            base,
            ctx,
            entry,
            modules,
            cancel: AtomicBool::new(false),
            secrets: vec!["secret-value".into()],
            environment: Vec::new(),
            interpreter,
        }
    }
    fn call(&self) -> Invocation<'_> {
        Invocation {
            interpreter: &self.interpreter,
            entry: &self.entry,
            ctx: &self.ctx,
            cancel: &self.cancel,
            cancel_request: None,
            secrets: &self.secrets,
            environment: &self.environment,
            node_modules: Some(&self.modules),
            local_dependencies: false,
        }
    }

    fn execute(&self, app: Value) -> (Value, Vec<Value>) {
        let mut events = vec![];
        let result = run(self.call(), &app, &mut |event| events.push(event));
        assert_eq!(events[0]["type"], "started");
        assert!(
            events
                .iter()
                .all(|e| e["runId"] == "test-run" && e.get("seq").is_none())
        );
        (result, events)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.base).unwrap();
    }
}

fn node() -> Option<PathBuf> {
    env::var_os("MOCUBIE_TEST_NODE")
        .map(PathBuf::from)
        .or_else(|| {
            env::split_paths(&env::var_os("PATH")?)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(if cfg!(windows) { "node.exe" } else { "node" }))
                .find(|p| p.is_file())
        })
}

#[test]
fn node_app_environment_is_scoped_to_one_invocation() {
    let Some(node) = node() else { return };
    check_environment(Fixture::new(
        node,
        "environment.mjs",
        r#"export function main(ctx) {
            if ("environment" in ctx) throw new Error("Unexpected context field");
            return {text: process.env.MOCUBIE_RUNNER_TEST_VALUE ?? ""};
        }"#,
    ));
}

#[test]
fn python_app_environment_is_scoped_to_one_invocation() {
    let Some(python) = env::var_os("MOCUBIE_TEST_PYTHON") else {
        return;
    };
    check_environment(Fixture::new(
        python.into(),
        "environment.py",
        r#"
import os
def main(ctx):
    assert not hasattr(ctx, "environment")
    return {"text": os.environ.get("MOCUBIE_RUNNER_TEST_VALUE", "")}
"#,
    ));
}

fn check_environment(mut fixture: Fixture) {
    const KEY: &str = "MOCUBIE_RUNNER_TEST_VALUE";
    const VALUE: &str = " café = $HOME %USERPROFILE% ";
    let inherited = env::var(KEY).unwrap_or_default();
    fixture.environment.push((KEY.into(), VALUE.into()));
    let (result, events) = fixture.execute(json!({"outputs":{"text":{"type":"string"}}}));
    assert_eq!(result["status"], "success", "{result} {events:?}");
    assert_eq!(result["outputs"]["text"], VALUE);

    fixture.ctx["runId"] = Value::Null;
    assert_eq!(auxiliary(fixture.call()).unwrap()["text"], VALUE);
    fixture.environment.clear();
    assert_eq!(auxiliary(fixture.call()).unwrap()["text"], inherited);
    assert_eq!(env::var(KEY).unwrap_or_default(), inherited);
}

#[test]
fn node_messages_for_apps_commands_and_helpers() {
    let Some(node) = node() else { return };
    check_messages(
        node,
        "messages.mjs",
        r#"
        import assert from "node:assert/strict";
        export function main(ctx) {
            assert(!("messages" in ctx));
            if (ctx.inputs.badCall) return ctx.t("done", "never-echo-value");
            if (ctx.inputs.invalid) return ctx.t("done", {unexpected: "never-echo-value"});
            if (ctx.runId === null) {
                const props = Object.create({ ignored: 42 });
                Object.defineProperty(props, "constructor", { value: 3 });
                assert.equal(ctx.t("constructor", props), "3");
                assert.throws(() => ctx.t("constructor", Object.create(props)), /Missing argument/);
                const getter = { get value() { throw new Error("never-echo-value"); } };
                assert.throws(() => ctx.t("count", getter), /Unreadable argument.*count.*value/);
                assert.throws(() => ctx.t("done", null), /named arguments/);
                assert.throws(() => ctx.t("done", []), /named arguments/);
                assert.throws(() => ctx.t("toString"), /Unknown message/);
                return [{value: "id", label: ctx.t("done")}];
            }
            for (const value of [true, null, [], {}, undefined, NaN, -Infinity, 3n])
                assert.throws(() => ctx.t("count", {value}), /count.*value/);
            assert.throws(() => ctx.t("count"), /Missing argument.*count.*value/);
            assert.throws(() => ctx.t("Done"), /Unknown message/);
            for (const key of ["expression", "lone", "open"])
                assert.throws(() => ctx.t(key), /Invalid template/);
            ctx.progress({message: ctx.t("done")});
            return {text: ctx.locale + " " + ctx.t("line", {
                self: "{key} $&", key: -1e-7, n: 1e21, value: 2.5, zero: -0, int: 3.0,
            })};
        }
    "#,
    );
}

#[test]
fn python_messages_for_apps_commands_and_helpers() {
    let Some(python) = env::var_os("MOCUBIE_TEST_PYTHON") else {
        return;
    };
    check_messages(
        python.into(),
        "messages.py",
        r#"
def main(ctx):
    assert not hasattr(ctx, "messages")
    if ctx.inputs.get("badCall"):
        return ctx.t("done", "never-echo-value")
    if ctx.inputs.get("invalid"):
        return ctx.t("done", unexpected="never-echo-value")
    if ctx.runId is None:
        return [{"value": "id", "label": ctx.t("done")}]

    def reject(key, expected, **args):
        try:
            ctx.t(key, **args)
        except ValueError as e:
            assert all(word in str(e) for word in expected), str(e)
        else:
            raise AssertionError("Unexpected translation")

    for value in [True, None, [], {}, float("nan"), float("-inf")]:
        reject("count", ["count", "value"], value=value)
    reject("count", ["Missing argument", "count", "value"])
    reject("Done", ["Unknown message"])
    for key in ["expression", "lone", "open"]:
        reject(key, ["Invalid template"])
    ctx.progress({"message": ctx.t("done")})
    return {"text": ctx.locale + " " + ctx.t("line", self="{key} $&", key=-1e-7,
        n=1e21, value=2.5, zero=-0.0, int=3.0)}
"#,
    );
}

fn check_messages(interpreter: PathBuf, entry: &str, script: &str) {
    let mut fixture = Fixture::new(interpreter, entry, script);
    fixture.ctx["locale"] = json!("fr-CA");
    fixture.ctx["messages"] = json!({
        "done": "Terminé", "constructor": "{constructor}", "count": "{value}",
        "line": "{{{key}}} {self} {self} {n} {value} {zero} {int}",
        "expression": "{a.b}", "lone": "}", "open": "{oops",
    });
    let app = json!({"outputs":{"text":{"type":"string"}}});
    let (result, events) = fixture.execute(app.clone());
    assert_eq!(result["status"], "success", "{result} {events:?}");
    assert_eq!(
        result["outputs"]["text"],
        "fr-CA {-0.0000001} {key} $& {key} $& 1000000000000000000000 2.5 0 3"
    );
    assert_eq!(events[1]["message"], "Terminé");
    assert_eq!(events.len(), 2);

    fixture.ctx["appId"] = Value::Null;
    fixture.ctx["commandId"] = json!("test");
    fixture.ctx["messages"]["done"] = json!("Complete");
    let (result, events) = fixture.execute(app.clone());
    assert_eq!(result["status"], "success", "{result} {events:?}");
    assert_eq!(events[1]["message"], "Complete");

    fixture.ctx["inputs"]["badCall"] = json!(true);
    let (result, events) = fixture.execute(app.clone());
    assert_eq!(result["error"]["code"], "exception");
    assert!(!format!("{result} {events:?}").contains("never-echo-value"));
    fixture.ctx["inputs"]["badCall"] = json!(false);
    fixture.ctx["inputs"]["invalid"] = json!(true);
    let (result, events) = fixture.execute(app);
    assert_eq!(result["error"]["code"], "exception");
    assert_eq!(
        result["error"]["message"],
        "Unexpected argument for message done: unexpected"
    );
    assert!(!format!("{result} {events:?}").contains("never-echo-value"));

    fixture.ctx["runId"] = Value::Null;
    let error = auxiliary(fixture.call()).unwrap_err().to_string();
    assert_eq!(error, result["error"]["message"]);
    fixture.ctx["inputs"]["invalid"] = json!(false);
    assert_eq!(
        auxiliary(fixture.call()).unwrap(),
        json!([{"value":"id","label":"Complete"}])
    );
}

#[test]
fn large_batch_streams_updates_and_preserves_first_seen_order() {
    let Some(node) = node() else { return };
    let fixture = Fixture::new(
        node,
        "batch.mjs",
        r#"export function main(ctx) {
            for (let i = 0; i < 10000; i++)
                ctx.item({ id: String(i), status: "pending", label: "Row " + i });
            for (let i = 9999; i >= 0; i--)
                ctx.item({ id: String(i), status: i % 5 ? "success" : "skipped" });
        }"#,
    );
    let mut changes = 0;
    let result = run(fixture.call(), &json!({}), &mut |event| {
        if event["type"] == "item" {
            changes += 1;
        }
    });
    assert_eq!(result["status"], "success", "{}", result["error"]);
    assert_eq!(changes, 20000);
    assert_eq!(
        result["summary"],
        json!({"total":10000,"succeeded":8000,"failed":0,"skipped":2000})
    );
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 10000);
    for (i, item) in items.iter().enumerate() {
        assert_eq!(item["id"], i.to_string());
        assert_eq!(item["label"], format!("Row {i}"));
        assert_eq!(
            item["status"],
            if i % 5 == 0 { "skipped" } else { "success" }
        );
    }
}

#[test]
fn node_streams_items_and_merges_final_outputs() {
    let Some(node) = node() else { return };
    let fixture = Fixture::new(
        node,
        "app.mjs",
        r#"
        import version from 'example-package';
        export async function main(ctx) {
            console.log('{"type":"item","value":{"id":"ignore","status":"failed"}}');
            console.error(ctx.settings.secret);
            ctx.progress({message:'Scanning'});
            ctx.details({id:'detail', title:'Notes', text:'First\n'});
            ctx.item({id:'b',status:'pending',source:'photo.jpg'});
            ctx.item({id:'a',status:'failed'});
            ctx.item({id:'b',status:'running'});
            ctx.item({id:'c',status:'skipped'});
            ctx.item({id:'b',status:'success'});
            ctx.item({id:'b',status:'success'});
            ctx.append('rows',[{count:1}]);
            ctx.append('text','part');
            ctx.append('text','part');
            ctx.output('number',1);
            ctx.summary({custom:3});
            ctx.progress({message:'Finishing',value:1,total:1});
            return {number:version,rows:[{count:2}]};
        }
    "#,
    );
    let dep = fixture.modules.join("example-package");
    fs::create_dir(&dep).unwrap();
    fs::write(dep.join("index.js"), "module.exports = 4").unwrap();
    let (result, events) = fixture.execute(json!({
         "outputs":{"rows":{"type":"table","columns":{"count":{"type":"integer"}}},
            "text":{"type":"string"},"number":{"type":"integer"}}
    }));
    assert_eq!(result["status"], "partial", "{result} {events:?}");
    assert_eq!(
        result["summary"],
        json!({"total":3,"succeeded":1,"failed":1,"skipped":1,"custom":3})
    );
    assert_eq!(result["items"][0]["source"], "photo.jpg");
    assert_eq!(result["items"][1]["id"], "a");
    assert_eq!(
        result["outputs"],
        json!({"number":4,"rows":[{"count":2}],"text":"partpart"})
    );
    assert!(!format!("{events:?}").contains("secret-value"));
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "log" && e["message"] == "[redacted]")
    );
}

#[test]
fn node_resolves_import_and_require_in_the_managed_tree() {
    let Some(node) = node() else { return };
    let fixture = Fixture::new(
        node,
        "app.mjs",
        r#"
        import {createRequire} from 'node:module';
        import {basename} from 'path';
        import esm from '@test/dual';
        import cjs from './helper.cjs';
        import local from '#local';
        const require = createRequire(import.meta.url);
        export async function main() {
            if (!import.meta.resolve('@test/dual').endsWith('/@test/dual/esm.mjs'))
                throw Error('Resolved outside the managed dependency tree');
            return [esm, cjs, require('@test/dual'), (await import('@test/dual/part')).default,
                require('@test/dual/part'), local, basename('a/b')];
        }
        "#,
    );
    let source = fixture.entry.parent().unwrap();
    fs::write(
        source.join("package.json"),
        r##"{"imports":{"#local":"./local.mjs"}}"##,
    )
    .unwrap();
    fs::write(source.join("local.mjs"), "export default 1").unwrap();
    fs::write(
        source.join("helper.cjs"),
        "module.exports = require('@test/dual')",
    )
    .unwrap();
    let duplicate = source.join("node_modules/@test/dual");
    fs::create_dir_all(&duplicate).unwrap();
    fs::write(duplicate.join("index.js"), "module.exports = 'local'").unwrap();
    let dual = fixture.modules.join("@test/dual");
    fs::create_dir_all(dual.join("node_modules/nested")).unwrap();
    fs::create_dir_all(fixture.modules.join("nested")).unwrap();
    fs::write(
        dual.join("package.json"),
        r#"{"exports":{
            ".":{"import":"./esm.mjs","require":"./cjs.cjs"},
            "./part":{"import":"./part.mjs","require":"./part.cjs"}
        }}"#,
    )
    .unwrap();
    fs::write(
        dual.join("esm.mjs"),
        "import n from 'nested'; export default 'import-' + n",
    )
    .unwrap();
    fs::write(
        dual.join("cjs.cjs"),
        "module.exports = 'require-' + require('nested')",
    )
    .unwrap();
    fs::write(dual.join("part.mjs"), "export default 'part-import'").unwrap();
    fs::write(dual.join("part.cjs"), "module.exports = 'part-require'").unwrap();
    fs::write(
        dual.join("node_modules/nested/index.js"),
        "module.exports = 'inner'",
    )
    .unwrap();
    fs::write(
        fixture.modules.join("nested/index.js"),
        "module.exports = 'outer'",
    )
    .unwrap();
    assert_eq!(
        auxiliary(fixture.call()).unwrap(),
        json!([
            "import-inner",
            "require-inner",
            "require-inner",
            "part-import",
            "part-require",
            1,
            "b"
        ])
    );
    fs::write(source.join("local.mjs"), "export default 2").unwrap();
    assert_eq!(auxiliary(fixture.call()).unwrap()[5], 2);
}

#[test]
fn node_never_falls_back_to_source_or_ancestor_dependencies() {
    let Some(node) = node() else { return };
    let mut fixture = Fixture::new(
        node,
        "app.cjs",
        r#"
        const assert = require('node:assert/strict');
        exports.main = async () => {
            assert.equal(process.env.NODE_PATH, undefined);
            assert.equal(process.env.NODE_OPTIONS, undefined);
            assert(process.execArgv.includes('--no-global-search-paths'));
            for (const name of ['local-only', 'ancestor-only', './node_modules/local-only/index.js']) {
                assert.throws(() => require(name), {code:'MODULE_NOT_FOUND'});
                await assert.rejects(import(name), {code:'ERR_MODULE_NOT_FOUND'});
            }
            assert.throws(() => require(require.resolve('local-only')), {code:'MODULE_NOT_FOUND'});
            return true;
        };
        "#,
    );
    fixture.environment = vec![
        (
            "NODE_PATH".into(),
            fixture.base.to_string_lossy().into_owned(),
        ),
        ("NODE_OPTIONS".into(), "--require=unavailable-module".into()),
    ];
    for dir in [
        fixture.base.join("package/node_modules/local-only"),
        fixture.base.join("node_modules/ancestor-only"),
    ] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("index.js"), "module.exports = 'unmanaged'").unwrap();
    }
    assert_eq!(auxiliary(fixture.call()).unwrap(), true);
    let mut without_dependencies = fixture.call();
    without_dependencies.node_modules = None;
    assert_eq!(auxiliary(without_dependencies).unwrap(), true);
}

#[test]
fn local_node_mode_uses_project_imports_and_explicit_links_but_not_ancestors() {
    let Some(node) = node() else { return };
    let fixture = Fixture::new(
        node,
        "app.mjs",
        r#"
        import assert from 'node:assert/strict';
        import {createRequire} from 'node:module';
        import direct from 'direct';
        import linked from '@test/link';
        const require = createRequire(import.meta.url);
        export async function main() {
            assert.equal(direct, 'project');
            assert.equal(require('direct'), 'project');
            assert.equal(linked, 'workspace');
            assert.equal(require('@test/link'), 'workspace');
            assert.throws(() => require('ancestor-only'), {code:'MODULE_NOT_FOUND'});
            await assert.rejects(import('ancestor-only'), {code:'ERR_MODULE_NOT_FOUND'});
            return true;
        }
    "#,
    );
    let modules = fixture.entry.parent().unwrap().join("node_modules");
    let workspace = fixture.base.join("workspace");
    for (dir, content) in [
        (modules.join("direct"), "project"),
        (fixture.modules.join("direct"), "managed"),
        (fixture.base.join("node_modules/ancestor-only"), "ancestor"),
        (workspace.clone(), "workspace"),
    ] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("index.js"),
            format!("module.exports = '{content}'"),
        )
        .unwrap();
    }
    fs::create_dir_all(modules.join("@test")).unwrap();
    let linked = std::process::Command::new(&fixture.interpreter)
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .args([
            "-e",
            "require('node:fs').symlinkSync(process.argv[1],process.argv[2],'junction')",
        ])
        .arg(&workspace)
        .arg(modules.join("@test/link"))
        .status()
        .unwrap();
    assert!(linked.success());
    let mut call = fixture.call();
    call.local_dependencies = true;
    call.node_modules = Some(&modules);
    assert_eq!(auxiliary(call).unwrap(), true);
    assert!(auxiliary(fixture.call()).is_err());
}

#[test]
fn helper_is_fresh_and_rejects_main_events() {
    let Some(node) = node() else { return };
    let mut fixture = Fixture::new(
        node,
        "options.cjs",
        "exports.main = ctx => [{value:ctx.inputs.text,label:'First'}]",
    );
    fixture.ctx["runId"] = Value::Null;
    assert_eq!(auxiliary(fixture.call()).unwrap()[0]["value"], "one");
    fs::write(&fixture.entry, "exports.main = () => []").unwrap();
    assert_eq!(auxiliary(fixture.call()).unwrap(), json!([]));
    fs::write(&fixture.entry, "exports.main = ctx => ctx.output('x',3)").unwrap();
    assert!(auxiliary(fixture.call()).is_err());
}

#[test]
fn cancel_only_unfinished_rows_and_allow_cooperative_cleanup() {
    let Some(node) = node() else { return };
    let fixture = Fixture::new(
        node,
        "cancel.mjs",
        r#"
        import {writeFileSync} from 'node:fs';
        import {join} from 'node:path';
        export async function main(ctx) {
            ctx.item({id:'done',status:'success'});
            ctx.item({id:'next',status:'running'});
            while (!ctx.cancelled) await new Promise(r => setTimeout(r, 5));
            writeFileSync(join(ctx.paths.data,'stopped'), 'ok');
        }
    "#,
    );
    let result = run(fixture.call(), &json!({"timeoutSeconds":5}), &mut |event| {
        if event["value"]["id"] == "next" {
            fixture.cancel.store(true, Ordering::Release);
        }
    });
    assert_eq!(result["status"], "cancelled", "{result}");
    assert_eq!(result["items"][0]["status"], "success");
    assert_eq!(result["items"][1]["status"], "cancelled");
    assert!(fixture.base.join("data/stopped").is_file());
}

#[test]
fn explicit_failure_wins_and_does_not_publish_incomplete_text() {
    let Some(node) = node() else { return };
    let fixture = Fixture::new(
        node,
        "main.mjs",
        r#"
        export function main(ctx) {
            ctx.append("text","unfinished");
            ctx.fail({code:"blocked",message:ctx.settings.secret,field:"inputs.text"});
        }
    "#,
    );
    let (result, _) = fixture.execute(json!({"outputs":{"text":{"type":"string"}}}));
    assert_eq!(result["status"], "failed");
    assert_eq!(
        result["error"],
        json!({"code":"blocked","message":"[redacted]","field":"inputs.text"})
    );
    assert_eq!(result["outputs"], json!({}));
}

#[test]
fn unresponsive_script_is_terminated_on_timeout() {
    let Some(node) = node() else { return };
    let fixture = Fixture::new(node, "wait.mjs", "export function main() { for (;;) {} }");
    let (result, _) = fixture.execute(json!({"timeoutSeconds":1}));
    assert_eq!(result["status"], "failed");
    assert_eq!(result["error"]["code"], "timeout");
}

#[test]
fn python_reloads_local_module_without_bytecode() {
    let Some(interpreter) = env::var_os("MOCUBIE_TEST_PYTHON") else {
        return;
    };
    let fixture = Fixture::new(
        interpreter.into(),
        "test.py",
        r#"
from local import count
def main(ctx):
    print(ctx.settings["secret"])
    ctx.log("warning", "error")
    ctx.progress({"message": "Counting"})
    ctx.append("text", "hello")
    return {"count": count(ctx.inputs["text"])}
"#,
    );
    let module = fixture.base.join("package/local.py");
    let app =
        json!({"timeoutSeconds":5,"outputs":{"count":{"type":"integer"},"text":{"type":"string"}}});
    fs::write(&module, "count = len").unwrap();
    let (result, events) = fixture.execute(app.clone());
    assert_eq!(result["status"], "success", "{result} {events:?}");
    assert_eq!(result["outputs"], json!({"count":3,"text":"hello"}));
    assert!(!format!("{events:?}").contains("secret-value"));
    fs::write(&module, "def count(text): return 42").unwrap();
    assert_eq!(fixture.execute(app).0["outputs"]["count"], 42);
    assert!(!fixture.base.join("package/__pycache__").exists());
}

#[test]
#[ignore = "Needs MOCUBIE_TEST_PYTHON and local socket pairs for asyncio on Windows"]
fn async_python() {
    let interpreter = env::var_os("MOCUBIE_TEST_PYTHON").expect("Set MOCUBIE_TEST_PYTHON");
    let fixture = Fixture::new(
        interpreter.into(),
        "entry.py",
        "async def main(ctx): return {'ok': True}",
    );
    let (result, events) =
        fixture.execute(json!({"timeoutSeconds":5, "outputs":{"ok":{"type":"boolean"}}}));
    assert_eq!(result["outputs"]["ok"], true, "{result} {events:?}");
}

#[path = "hosts/batches.rs"]
mod batches;
