//! The package describes one invocation. Only the resolved form accepts batches.
use anyhow::{Result, ensure};
use serde_json::{Value, json};

pub fn batch_input(app: &Value) -> Option<&str> {
    app["batch"]["input"].as_str()?.strip_prefix("inputs.")
}

pub(crate) fn validate(app: &Value) -> Result<()> {
    let Some(id) = batch_input(app) else {
        return Ok(());
    };
    let field = &app["inputs"][id];
    ensure!(
        field["type"] == "file"
            && field["required"] == true
            && field["multiple"] != true
            && field["nullable"] != true
            && ["mode", "when", "derive", "options", "const"]
                .iter()
                .all(|k| field.get(*k).is_none()),
        "batch.input must reference one unconditional required single file input"
    );
    if let Some(dest) = app["batch"]["outputDir"].as_str() {
        let field = &app["params"][&dest["params.".len()..]];
        ensure!(
            field["type"] == "directory" && field["mode"] == "save" && field["multiple"] != true,
            "batch.outputDir must reference a single save directory parameter"
        );
    }
    for name in ["fileFilter", "recursive", "onError"] {
        ensure!(
            app["inputs"].get(name).is_none() && app["params"].get(name).is_none(),
            "{name} is supplied by the host for batch apps"
        );
    }
    Ok(())
}

pub(crate) fn expand_form(app: &mut Value, locale: &str) {
    let Some(id) = batch_input(app).map(str::to_owned) else {
        return;
    };
    let field = &mut app["inputs"][&id];
    field["type"] = json!(["file", "directory"]);
    field["multiple"] = json!(true);
    field["minItems"] = json!(1);
    field["uniqueItems"] = json!(true);
    if let Some(default) = field.get_mut("default") {
        *default = json!([default.take()]);
    }
    let zh = locale.to_ascii_lowercase().starts_with("zh");
    let tr = |en: &'static str, cn: &'static str| if zh { cn } else { en };
    let when = json!({"field":app["batch"]["input"],"kind":"batch"});
    let fields = json!({
        "fileFilter": {"type":"string","label":tr("File name filter","文件名筛选"),
            "placeholder":tr("All supported files","所有支持的文件"),
            "description":tr("Separate wildcard patterns with spaces, commas or semicolons.","多个通配符用空格、逗号或分号分隔。")},
        "recursive": {"type":"boolean","label":tr("Include subfolders","包含子文件夹"),"default":false},
        "onError": {"type":"string","label":tr("On error","出错时"),"default":"continue","options":[
            {"id":"continue","value":"continue","label":tr("Continue processing","继续处理")},
            {"id":"stop","value":"stop","label":tr("Stop processing","停止处理")}
        ]}
    });
    for (id, field) in fields.as_object().unwrap() {
        let mut field = field.clone();
        field["group"] = json!(tr("Batch", "批量处理"));
        field["when"] = if id == "recursive" {
            json!({"field":app["batch"]["input"],"kind":"directory"})
        } else {
            when.clone()
        };
        app["params"][id] = field;
    }
}
