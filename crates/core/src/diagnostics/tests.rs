use super::*;
use crate::Scratch;
use serde_json::{Value, json};
use std::{
    fs,
    fs::File,
    time::{Duration, SystemTime},
};

fn fixture() -> Result<(Scratch, Store)> {
    let dir = Scratch::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))?;
    let store = Store::new(&dir.0)?;
    Ok((dir, store))
}

#[test]
fn scoped_logging_filters_sensitive_content_and_leaves_history_alone() -> Result<()> {
    let (_dir, store) = fixture()?;
    let run = uid();
    let mut log = RunLog::start(
        &store,
        &run,
        "org.example/a",
        false,
        &Value::Null,
        &Value::Null,
        &[],
    );
    for message in [
        "message\nsecond",
        "api_key: private",
        "Bearer private",
        "https://private",
        "settings saved",
        "request params = private",
        "request messages [{private}]",
        r#"{"inputs":"private"}"#,
    ] {
        log.event(&json!({"type":"log","level":"info","message":message}));
    }
    log.event(&json!({"type":"log","level":"debug","message":"private"}));
    log.event(&json!({"type":"details","value":{"text":"private"}}));
    let item = json!({"id":"1","label":"bad file","status":"failed","source":"private"});
    log.event(&json!({"type":"item","value":item}));
    log.finish(
        &json!({"status":"failed","durationMs":12,"queueMs":3,"items":[item],
        "error":{"code":"invalid","message":"failure"},"outputs":{"name":"private"}}),
    );
    let text = store.read_run_log(&run)?;
    assert!(text.contains("[info] message second"));
    assert!(text.contains("[info] settings saved"));
    assert!(text.contains("[error] item failed: bad file") && text.contains("invalid: failure"));
    assert_eq!(text.matches("item failed").count(), 1);
    assert!(!text.contains("private"), "{text}");
    store.clear_history()?;
    assert_eq!(store.read_run_log(&run)?, text);
    state::write(&store.history_path(), &json!([{"runId":run}]))?;
    assert_eq!(store.clear_logs()?.files, 0);
    assert_eq!(state::read(&store.history_path())?[0]["runId"], run);
    assert!(store.read_run_log(&run).is_err());
    assert!(store.read_run_log("../logging.json").is_err());
    Ok(())
}

#[test]
fn run_details_select_safe_parameters_and_distinct_declared_paths() -> Result<()> {
    let (_dir, store) = fixture()?;
    let id = uid();
    let app = json!({
        "name":"提取字幕",
        "params":{
            "languages":{"type":"string","multiple":true}, "recursive":{"type":"boolean"},
            "quality":{"type":"number"}, "pin":{"type":"string","secret":true},
            "serviceApiKey":{"type":"string"}, "transient":{"type":"string","remember":false},
            "note":{"type":"string","control":"multiline"}, "data":{"type":"json"},
            "mirror":{"type":"string"}, "url":{"type":"string"}
        },
        "outputs":{
            "files":{"type":"file","multiple":true},"folder":{"type":"directory"},
            "rows":{"type":"table","columns":{"file":{"type":"file"},"text":{"type":"string"}}},
            "raw":{"type":"string"}
        }
    });
    let params = json!({
        "languages":["en","zh"],"recursive":true,"quality":0.5,
        "pin":"private-1","serviceApiKey":"private-2","transient":"private-3",
        "note":"private-4","data":{"body":"private-5"},"other":"private-6",
        "mirror":"prefix-private-1","url":"https://private-7"
    });
    let secrets = ["private-1".to_string()];
    let log = RunLog::start(
        &store,
        &id,
        "org.example/extract",
        false,
        &app,
        &params,
        &secrets,
    );
    let source = store.root.join("video.mkv");
    let file = store.root.join("movie.srt");
    let extra = store.root.join("track.ass");
    log.finish(&json!({
        "status":"partial","durationMs":2721103,"queueMs":1,
        "items":[
            {"id":"1","status":"success","label":"Track 1","source":source,"artifacts":[file],"retryKey":"private-8"},
            {"id":"2","status":"failed","label":"Track 2","message":"Unreadable"},
            {"id":"3","status":"skipped","source":source,"message":"Already exists"}
        ],
        "summary":{"total":3,"succeeded":1,"failed":1,"skipped":1,"written":2,"debug":"private-9"},
        "outputs":{"files":[file],"folder":store.root,"raw":"private-10",
            "rows":[{"file":file,"text":"private-11"},{"file":extra}]}
    }));
    let text = store.read_run_log(&id)?;
    for expected in [
        "name=提取字幕",
        "param languages=[en, zh]",
        "param recursive=true",
        "param quality=0.5",
        "[redacted]",
        "item success: Track 1",
        "video.mkv",
        "[error] item failed: Track 2 · Unreadable",
        "item skipped:",
        "Already exists",
        "summary total=3 succeeded=1 failed=1 skipped=1 written=2",
        "partial duration_ms=2721103 wait_ms=1 elapsed=00:45:21.104",
    ] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    assert!(!text.contains("private-"), "{text}");
    assert_eq!(text.matches("movie.srt").count(), 1);
    assert_eq!(text.matches("track.ass").count(), 1);
    assert_eq!(text.matches("[info] output ").count(), 3);
    Ok(())
}

#[test]
fn streamed_results_survive_without_finish_and_ignore_identical_updates() -> Result<()> {
    let (_dir, store) = fixture()?;
    let id = uid();
    let app = json!({"outputs":{
        "files":{"type":"file","multiple":true}, "folder":{"type":"directory"},
        "rows":{"type":"table","columns":{"file":{"type":"file"},"text":{"type":"string"}}},
        "body":{"type":"string"}
    }});
    let mut log = RunLog::start(&store, &id, "org.example/a", false, &app, &Value::Null, &[]);
    let file = store.root.join("movie.srt");
    let extra = store.root.join("captions.ass");
    for event in [
        json!({"type":"item","value":{"id":"1","status":"pending","source":"clip.mkv"}}),
        json!({"type":"item","value":{"id":"1","status":"running","label":"English","message":"transient"}}),
        json!({"type":"item","value":{"id":"1","status":"failed","message":"Bad codec"}}),
        json!({"type":"item","value":{"id":"1","status":"failed","message":"Bad codec"}}),
        json!({"type":"item","value":{"id":"1","status":"success","artifacts":[file]}}),
        json!({"type":"item","value":{"id":"1","status":"success"}}),
        json!({"type":"item","value":{"id":"2","status":"skipped","message":"Already exists"}}),
        json!({"type":"output","key":"folder","value":store.root}),
        json!({"type":"append","key":"body","part":"transient"}),
        json!({"type":"append","key":"files","part":[file]}),
        json!({"type":"append","key":"rows","part":[{"file":extra,"text":"transient"}]}),
    ] {
        log.event(&event);
    }
    drop(log); // Drain just the events without providing a terminal snapshot.
    let text = store.read_run_log(&id)?;
    assert_eq!(
        text.matches("item failed: English · clip.mkv · Bad codec")
            .count(),
        1
    );
    assert_eq!(
        text.matches("item correction failed -> success: English · clip.mkv")
            .count(),
        1
    );
    assert_eq!(text.matches("item skipped: 2 · Already exists").count(), 1);
    assert_eq!(text.matches("[info] output ").count(), 3);
    assert_eq!(text.matches("movie.srt").count(), 1);
    assert!(text.contains("captions.ass"));
    assert!(!text.contains("transient") && !text.contains("duration_ms"));
    Ok(())
}

#[test]
fn final_item_levels_and_progress_exclusion_apply_even_at_debug() -> Result<()> {
    let (_dir, store) = fixture()?;
    for level in ["debug", "warning", "error", "off"] {
        store.set_log_settings(&LogSettings {
            level: level.into(),
            ..Default::default()
        })?;
        let id = uid();
        let mut log = RunLog::start(
            &store,
            &id,
            "org.example/a",
            false,
            &Value::Null,
            &Value::Null,
            &[],
        );
        for event in [
            json!({"type":"progress","value":1,"total":3,"message":"transient"}),
            json!({"type":"progress","message":"transient"}),
            json!({"type":"append","part":"transient"}),
            json!({"type":"item","value":{"id":"b","status":"running","message":"transient"}}),
            json!({"type":"summary","value":{"transient":42}}),
        ] {
            log.event(&event);
        }
        log.finish(&json!({"status":"cancelled","durationMs":12,"queueMs":0,
            "items":[{"id":"a","status":"success"},{"id":"b","status":"failed","message":"broken"},
                     {"id":"c","status":"cancelled"}]}));
        if level == "off" {
            assert!(store.read_run_log(&id).is_err());
            continue;
        }
        let text = store.read_run_log(&id)?;
        assert!(!text.contains("transient"));
        assert!(text.contains("[error] item failed: b · broken"));
        assert_eq!(text.contains("item success"), level == "debug");
        assert_eq!(text.contains("[warning] item cancelled"), level != "error");
    }
    Ok(())
}

#[test]
fn settings_are_validated_and_levels_apply_to_operations() -> Result<()> {
    let (_dir, store) = fixture()?;
    let mut settings = store.log_settings();
    assert_eq!(settings, LogSettings::default());
    settings.host_days = 0;
    assert!(store.set_log_settings(&settings).is_err());
    settings.host_days = 30;
    settings.level = "off".into();
    store.set_log_settings(&settings)?;
    store.operation("test", None, || Ok(()))?;
    assert!(!store.log_dir().exists());
    settings.level = "error".into();
    store.set_log_settings(&settings)?;
    store.operation("test", None, || Ok(()))?;
    assert_eq!(store.log_usage()?.files, 0);
    let failed: Result<()> = store.operation("outer", None, || {
        store.operation("inner", None, || anyhow::bail!("secret input"))
    });
    assert!(failed.is_err());
    assert_eq!(store.log_usage()?.files, 1);
    let entry = fs::read_dir(store.log_dir().join("operations"))?
        .next()
        .unwrap()?;
    let text = fs::read_to_string(entry.path())?;
    assert!(text.contains("[error] end outer failed") && !text.contains("secret input"));
    assert_eq!(store.log_settings(), settings);
    Ok(())
}

#[test]
fn maintenance_respects_owners_links_names_and_age() -> Result<()> {
    let (_dir, store) = fixture()?;
    let root = store.log_dir();
    let date = "2026-12-20";
    let mut live = files::Stream::open(&root, "runs", &uid(), date)?;
    live.append("still running\n")?;
    let dir = root.join("runs").join(date);
    let unknown = dir.join("do-not-remove.log");
    fs::write(&unknown, "data")?;
    let linked_id = uid();
    fs::hard_link(&unknown, dir.join(format!("{linked_id}.log")))?;
    assert!(store.read_run_log(&linked_id).is_err());
    let old = dir.join(format!("{}.log", uid()));
    File::create_new(&old)?.set_modified(SystemTime::now() - Duration::from_secs(31 * 86400))?;
    files::crash(&root, "2026-12-20T12:00:00.000Z", "stack")?;
    assert_eq!(store.log_usage()?.files, 3);
    store.set_log_settings(&LogSettings::default())?;
    assert!(!old.exists());
    assert_eq!(store.clear_logs()?.files, 1);
    drop(live);
    assert_eq!(store.clear_logs()?.files, 0);
    assert_eq!(fs::read_to_string(unknown)?, "data");
    assert!(dir.join(format!("{linked_id}.log")).exists());
    Ok(())
}

#[test]
fn rotating_files_bound_disk_and_read_back_the_tail() -> Result<()> {
    let (_dir, store) = fixture()?;
    let root = store.log_dir();
    let id = uid();
    let mut writer = files::Stream::open(&root, "runs", &id, "2026-12-20")?;
    let chunk = "x".repeat(65535) + "\n";
    for _ in 0..133 {
        writer.append(&chunk)?;
    }
    writer.append(&"line\n".repeat(11000))?;
    writer.append("end\n")?;
    drop(writer);
    assert_eq!(store.log_usage()?.files, 2);
    assert!(store.log_usage()?.bytes <= 8 * 1024 * 1024);
    let text = store.read_run_log(&id)?;
    assert!(text.starts_with("... [truncated]") && text.ends_with("end\n"));
    assert_eq!(text.lines().count(), 10_001);
    let dir = root.join("operations");
    fs::create_dir(&dir)?;
    for _ in 0..5 {
        File::create_new(dir.join(format!("{}.log", uid())))?.set_len(4 * 1024 * 1024)?;
    }
    store.set_log_settings(&LogSettings {
        max_mib: 16,
        ..Default::default()
    })?;
    assert!(store.log_usage()?.bytes <= 16 * 1024 * 1024);
    Ok(())
}

#[test]
fn broken_log_directory_does_not_abort_the_action() -> Result<()> {
    let (_dir, store) = fixture()?;
    fs::write(store.log_dir(), "occupied")?;
    assert_eq!(store.operation("test", None, || Ok(42))?, 42);
    assert_eq!(fs::read_to_string(store.log_dir())?, "occupied");
    Ok(())
}
