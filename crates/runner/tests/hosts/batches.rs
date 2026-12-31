use super::*;

fn app() -> Value {
    json!({"batch":{"input":"inputs.src","outputDir":"params.dir"},
        "inputs":{"src":{"type":"file","extensions":["idx","sub","sup"]}},
        "outputs":{"files":{"type":"file","multiple":true},"count":{"type":"integer"}},
        "timeoutSeconds":10})
}

fn check_lifecycle(mut fixture: Fixture) {
    let root = fixture.base.join("字幕");
    let nested = root.join("child");
    let dir = root.join("converted");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&dir).unwrap();
    for file in [
        "clip2.IDX",
        "clip2.sub",
        "clip10.sup",
        "omit.sup",
        "._clip10.sup",
        "clip.md",
    ] {
        fs::write(root.join(file), file).unwrap();
    }
    fs::write(nested.join("clip1.sup"), "a").unwrap();
    fs::write(dir.join("clip0.sup"), "b").unwrap();
    fixture.ctx["inputs"]["src"] = json!(root);
    fixture.ctx["params"] = json!({"dir":root,"recursive":true,"fileFilter":"*clip*"});
    let (result, events) = fixture.execute(app());
    assert_eq!(result["status"], "success", "{result} {events:?}");
    assert_eq!(result["outputs"], json!({}));
    assert_eq!(result["summary"]["total"], 3);
    assert_eq!(result["summary"]["written"], 6);
    let rows = &result["items"];
    assert_eq!(rows[0]["label"], "clip10.sup");
    assert_eq!(rows[1]["label"], "clip2.IDX");
    assert_eq!(
        rows[2]["label"],
        Path::new("child").join("clip1.sup").to_str().unwrap()
    );
    for index in 0..3 {
        let row = &rows[index];
        assert_eq!(row["outputs"]["count"], index + 1);
        assert_eq!(row["outputs"]["files"], row["artifacts"]);
        assert_eq!(row["artifacts"].as_array().unwrap().len(), 2);
    }
    assert_eq!(rows[1]["artifacts"][0], json!(dir.join("clip2.srt")));
    assert_eq!(
        rows[2]["artifacts"][1],
        json!(dir.join("child").join("clip1.ass"))
    );
    assert!(events.iter().any(|e| e["message"] == "closed 3"));
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "progress" && e["value"] == 1.5 && e["total"] == 3)
    );
    assert!(
        events
            .iter()
            .all(|e| e["type"] != "output" && e["type"] != "append")
    );
}

#[test]
fn python_batch_lifecycle() {
    let Some(python) = env::var_os("MOCUBIE_TEST_PYTHON") else {
        return;
    };
    check_lifecycle(Fixture::new(
        python.into(),
        "batch.py",
        r#"
from pathlib import Path

def setup(ctx):
    assert 'src' not in ctx.inputs and ctx.batch.total == 4
    assert ctx.batch.root == ctx.params['dir']
    ctx.batch.select(f for f in reversed(ctx.batch.files) if not f.endswith('.sub'))
    return []

def main(ctx):
    assert ctx.inputs['text'] == 'one' and ctx.batch.index == len(ctx.state)
    ctx.inputs['text'] = 'changed'
    assert ctx.batch.total == 3 and Path(ctx.inputs['src']).is_file()
    ctx.state.append(ctx.inputs['src'])
    ctx.progress({'message':'half','value':1,'total':2})
    folder = Path(ctx.params['dir'])
    folder.mkdir(exist_ok=True,parents=True)
    for ext in ['.srt','.ass']:
        file = folder / (ctx.batch.stem + ext)
        file.touch()
        ctx.append('files',[str(file)])
    ctx.summary({'written':2})
    return {'count':len(ctx.state)}

def teardown(ctx):
    ctx.log('closed ' + str(len(ctx.state)))
"#,
    ));
}

#[test]
fn node_batch_lifecycle() {
    let Some(node) = node() else { return };
    check_lifecycle(Fixture::new(
        node,
        "batch.mjs",
        r#"
import {mkdir,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import assert from 'node:assert/strict';
export async function setup(ctx) {
    assert.equal(ctx.inputs.src,undefined);
    assert.equal(ctx.batch.files.length,4);
    ctx.batch.select(ctx.batch.files.filter(f=>!f.endsWith('.sub')).reverse());
    return new Set();
}
export async function main(ctx) {
    assert.equal(ctx.inputs.text,'one');
    ctx.inputs.text = 'changed';
    assert.equal(ctx.batch.index,ctx.state.size);
    assert.equal(ctx.batch.total,3);
    ctx.state.add(ctx.inputs.src);
    ctx.progress({message:'half',value:1,total:2});
    await mkdir(ctx.params.dir,{recursive:true});
    for (const ext of ['.srt','.ass']) {
        const path = join(ctx.params.dir,ctx.batch.stem+ext);
        await writeFile(path,'text');
        ctx.append('files',[path]);
    }
    ctx.summary({written:2});
    return {count:ctx.state.size};
}
export async function teardown(ctx) { ctx.log('closed '+ctx.state.size); }
"#,
    ));
}

fn selection(f: &mut Fixture) {
    let files: Vec<_> = ["test.sup", "test.idx", "test.sup.sub"]
        .iter()
        .map(|file| {
            let path = f.base.join(file);
            fs::write(&path, "").unwrap();
            path
        })
        .collect();
    f.ctx["inputs"]["src"] = json!(files);
    f.ctx["params"]["dir"] = json!(f.base.join("results"));
}

fn check_skips(mut f: Fixture) {
    selection(&mut f);
    let files = f.ctx["inputs"]["src"].clone();
    f.ctx["inputs"]["src"] = files[0].clone();
    let mut ordinary = app();
    ordinary.as_object_mut().unwrap().remove("batch");
    for spec in [ordinary, app()] {
        let (result, events) = f.execute(spec);
        assert_eq!(result["status"], "skipped", "{result}");
        assert_eq!(result["message"], "exists [redacted]");
        assert_eq!(result["outputs"], json!({}));
        assert_eq!(result["summary"], json!({"checked":1}));
        assert!(result.get("items").is_none() && result.get("error").is_none());
        assert_eq!(
            events.iter().filter(|e| e["message"] == "cleanup").count(),
            1
        );
    }
    f.ctx["params"]["quiet"] = json!(true);
    let (result, _) = f.execute(app());
    assert_eq!(result["status"], "skipped");
    assert!(result.get("message").is_none());

    // A failed cleanup supersedes a skip, without conflating either with an item.
    f.ctx["params"]["badCleanup"] = json!(true);
    let (result, _) = f.execute(app());
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["error"]["message"], "cleanup failed");
    f.ctx["params"] = json!({"onError":"stop"});
    f.ctx["inputs"]["src"] = files;
    let (result, _) = f.execute(app());
    assert_eq!(result["status"], "success", "{result}");
    assert_eq!(result["summary"]["skipped"], 3);
    assert_eq!(result["items"][1]["message"], "exists [redacted]");
    assert_eq!(result["summary"]["checked"], 3);

    f.ctx["runId"] = Value::Null;
    let error = auxiliary(f.call()).unwrap_err();
    assert!(error.to_string().contains("skip requires"), "{error}");
}

#[test]
fn node_skip_works_in_ordinary_single_and_batch_calls() {
    let Some(node) = node() else { return };
    check_skips(Fixture::new(
        node,
        "skip.mjs",
        r#"
export async function main(ctx) {
    if (!ctx.runId) ctx.skip();
    ctx.summary({checked:1});
    if (ctx.params.quiet) ctx.skip();
    try { ctx.skip("exists secret-value"); } catch {}
}
export async function teardown(ctx) {
    if (ctx.params.badCleanup) throw new Error("cleanup failed");
    ctx.log("cleanup");
}
"#,
    ));
}

#[test]
fn python_skip_works_in_ordinary_single_and_batch_calls() {
    let Some(python) = env::var_os("MOCUBIE_TEST_PYTHON") else {
        return;
    };
    check_skips(Fixture::new(
        python.into(),
        "skip.py",
        r#"
def main(ctx):
    if not ctx.runId:
        ctx.skip()
    ctx.summary({"checked":1})
    if ctx.params.get("quiet"):
        ctx.skip()
    ctx.skip("exists secret-value")

def teardown(ctx):
    if ctx.params.get("badCleanup"):
        raise RuntimeError("cleanup failed")
    ctx.log("cleanup")
"#,
    ));
}

#[test]
fn stopping_skipping_and_partial_failure_preserve_scoped_results() {
    let Some(node) = node() else { return };
    let mut f = Fixture::new(
        node,
        "app.cjs",
        r#"
exports.main = ctx => {
    if (ctx.batch.index === 0) return {count:1,files:[]};
    if (ctx.batch.index === 1) {
        ctx.output('count', 2);
        ctx.fail({code:'bad',message:'bad source'});
    }
    ctx.skip('existing');
};
exports.teardown = ctx => ctx.log('released');
"#,
    );
    selection(&mut f);
    for stop in [false, true] {
        f.ctx["params"]["onError"] = json!(if stop { "stop" } else { "continue" });
        let (r, events) = f.execute(app());
        assert_eq!(r["status"], "partial", "{r}");
        assert_eq!(
            r["summary"],
            json!({"total":3,"skipped":1,"failed":1,"succeeded":1})
        );
        assert_eq!(r["items"][1]["outputs"], json!({"count":2}));
        assert_eq!(r["items"][2]["message"].is_null(), stop);
        assert!(events.iter().any(|e| e["message"] == "released"));
    }
}

#[test]
fn selection_is_limited_to_discovered_files_and_never_widens() {
    let Some(node) = node() else { return };
    for (selection, expected) in [
        ("[]", "success"),
        ("[ctx.batch.files[0],ctx.batch.files[0]]", "failed"),
        ("['fake']", "failed"),
    ] {
        let mut f = Fixture::new(
            node.clone(),
            "app.mjs",
            &format!(
                r#"
export function setup(ctx) {{ctx.batch.select({selection})}}
export function main(ctx) {{throw Error('must not run')}}
"#
            ),
        );
        self::selection(&mut f);
        let (r, _) = f.execute(app());
        assert_eq!(r["status"], expected, "{r}");
        assert!(r.get("items").is_none(), "{r}");
        if expected == "success" {
            assert_eq!(
                r["summary"],
                json!({"total":0,"succeeded":0,"failed":0,"skipped":0})
            );
        }
    }
}

#[test]
fn python_singleton_and_abort_always_clean_up() {
    let Some(python) = env::var_os("MOCUBIE_TEST_PYTHON") else {
        return;
    };
    let mut f = Fixture::new(
        python.into(),
        "app.py",
        r#"
def setup(ctx):
    return object()
def main(ctx):
    if ctx.batch:
        ctx.abort({'code':'model','message':'failed to load'})
    assert ctx.batch is None and ctx.state is not None
    return {'count':1,'files':[]}
def teardown(ctx):
    ctx.log('closed')
"#,
    );
    selection(&mut f);
    let (r, events) = f.execute(app());
    assert_eq!(r["status"], "failed", "{r}");
    assert_eq!(r["error"]["code"], "model");
    assert_eq!(r["summary"]["total"], 1);
    assert!(events.iter().any(|e| e["message"] == "closed"));
    f.ctx["inputs"]["src"] = f.ctx["inputs"]["src"][0].clone();
    let (r, events) = f.execute(app());
    assert_eq!(r["outputs"]["count"], 1, "{r}");
    assert!(events.iter().any(|e| e["message"] == "closed"));
}

#[test]
fn invalid_outputs_obey_the_item_error_policy() {
    let Some(node) = node() else { return };
    let mut f = Fixture::new(
        node,
        "bad.mjs",
        r#"
export function main(ctx) {
    if (ctx.batch.index === 0) return {files:[]};
    if (ctx.batch.index === 1) ctx.append('files',['relative.txt']);
    return {count:2,files:[]};
}
export function teardown(ctx) {ctx.log("cleanup");}
"#,
    );
    selection(&mut f);
    for stop in [true, false] {
        f.ctx["params"]["onError"] = json!(if stop { "stop" } else { "continue" });
        let (result, events) = f.execute(app());
        assert_eq!(
            result["status"],
            if stop { "failed" } else { "partial" },
            "{result}"
        );
        assert_eq!(result["items"][0]["error"]["code"], "invalid_output");
        assert_eq!(
            result["items"][1]["status"],
            if stop { "skipped" } else { "failed" }
        );
        assert_eq!(
            result["items"][2]["status"],
            if stop { "skipped" } else { "success" }
        );
        assert!(events.iter().any(|e| e["message"] == "cleanup"));
        if stop {
            let last = events
                .iter()
                .rev()
                .find(|e| e["type"] == "progress")
                .unwrap();
            assert_eq!(last["value"], 1.0);
        }
    }
}

#[test]
fn cancellation_does_not_start_more_files_and_runs_teardown() {
    let Some(node) = node() else { return };
    let mut f = Fixture::new(
        node,
        "cancel.mjs",
        r#"
import { writeFileSync } from "node:fs";
import { join } from "node:path";
export async function main(ctx) {
    if (ctx.batch.index === 1) {
        while (!ctx.cancelled) await new Promise(resolve=>setTimeout(resolve,5));
        return;
    }
    return {count:1,files:[]};
}
export function teardown(ctx) { writeFileSync(join(ctx.paths.data,"closed"),"ok"); }
"#,
    );
    selection(&mut f);
    let r = run(f.call(), &app(), &mut |event| {
        if event["type"] == "item" && event["value"]["id"] == "2" {
            f.cancel.store(true, Ordering::Release);
        }
    });
    assert_eq!(r["status"], "cancelled", "{r}");
    assert_eq!(r["items"].as_array().unwrap().len(), 2);
    assert_eq!(r["items"][0]["status"], "success");
    assert_eq!(r["items"][1]["status"], "cancelled");
    assert!(f.base.join("data/closed").is_file());
}

#[test]
fn table_sources_remain_in_outputs_without_becoming_artifacts() {
    let Some(node) = node() else { return };
    let mut f = Fixture::new(
        node,
        "tables.mjs",
        r#"
import {writeFileSync} from 'node:fs';
import {join} from 'node:path';
export function main(ctx) {
    const path = join(ctx.paths.data, ctx.batch.stem + '.txt');
    writeFileSync(path, 'done');
    return {files:[path], count:1, rows:[{source:ctx.inputs.src, file:path}]};
}
"#,
    );
    selection(&mut f);
    let mut spec = app();
    spec["outputs"]["rows"] = json!({
        "type":"table", "columns":{"source":{"type":"file"},"file":{"type":"file"}}
    });
    let (result, _) = f.execute(spec);
    assert_eq!(result["status"], "success", "{result}");
    for row in result["items"].as_array().unwrap() {
        assert_eq!(row["outputs"]["rows"][0]["source"], row["source"]);
        assert_eq!(row["artifacts"], row["outputs"]["files"]);
    }
}

#[test]
fn item_ids_and_retry_keys_survive_secret_redaction() {
    let Some(node) = node() else { return };
    let mut f = Fixture::new(
        node,
        "hide.mjs",
        r#"
export function main(ctx) { return {count:1, files:[]}; }
"#,
    );
    selection(&mut f);
    f.secrets = vec!["a".into(), "1".into(), "success".into()];
    let (r, _) = f.execute(app());
    assert_eq!(r["status"], "success", "{r}");
    let key = &r["items"][0]["retryKey"];
    assert_eq!(key.as_str().unwrap().len(), 64);
    assert_eq!(r["items"][0]["id"], "1");
    f.ctx["retryItems"] = json!([key]);
    let (retry, _) = f.execute(app());
    assert_eq!(retry["summary"]["total"], 1, "{retry}");
}

#[test]
#[ignore = "Requires local socket pairs for asyncio on Windows"]
fn async_python_abort_still_awaits_teardown() {
    let python = env::var_os("MOCUBIE_TEST_PYTHON").expect("Set MOCUBIE_TEST_PYTHON");
    let mut f = Fixture::new(
        python.into(),
        "cleanup.py",
        r#"
import asyncio
async def setup(ctx):
    return asyncio.get_running_loop()
async def main(ctx):
    assert ctx.state is asyncio.get_running_loop()
    ctx.abort({"code":"shared","message":"model failed"})
async def teardown(ctx):
    await asyncio.sleep(0)
    assert ctx.state is asyncio.get_running_loop()
    ctx.log("cleanup")
"#,
    );
    selection(&mut f);
    for batch in [true, false] {
        if !batch {
            f.ctx["inputs"]["src"] = f.ctx["inputs"]["src"][0].clone();
        }
        let (r, events) = f.execute(app());
        assert_eq!(r["error"]["code"], "shared", "{r}");
        assert!(
            events.iter().any(|e| e["message"] == "cleanup"),
            "{events:?}"
        );
    }
}
