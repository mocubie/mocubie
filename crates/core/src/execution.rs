use crate::{
    Package, Scratch, Store, array, manifest, object,
    runtime::{self, Environment},
    string, uid,
};
use anyhow::{Context, Result, bail, ensure};
use mocubie_runner::{self as runner, Invocation};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub fn failure(app_id: &str, code: &str, message: &str) -> Value {
    json!({"status":"failed","appId":app_id,"runId":null,"durationMs":0,"outputs":{},"summary":{},
        "error":{"code":code,"message":message}})
}

pub fn exit_code(result: &Value) -> u8 {
    match result["status"].as_str() {
        Some("success" | "skipped") => 0,
        Some("partial") => 4,
        Some("cancelled") => 130,
        _ if result["runId"].is_null() => match result["error"]["code"].as_str() {
            Some("invalid_request" | "invalid_field") => 2,
            Some("unavailable" | "missing_dependency" | "missing_program") => 3,
            _ => 1,
        },
        _ => 1,
    }
}

/// Preserve field identity in CLI and desktop diagnostics even when a saved
/// preset no longer passes the current manifest or dynamic constraints.
#[derive(Debug)]
struct FieldPath(String);

impl std::fmt::Display for FieldPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn path_value(field: &Value, value: &mut Value) -> Result<()> {
    if !manifest::is_path_field(field) {
        return Ok(());
    }
    if let Some(items) = value.as_array_mut() {
        for item in items {
            path_value(field, item)?;
        }
    } else if let Some(text) = value.as_str() {
        ensure!(!text.trim().is_empty(), "Path cannot be empty");
        let mut path = std::path::absolute(text)?;
        if field["mode"] == "save"
            && field["type"] == "file"
            && path.extension().is_none()
            && let Some(ext) = field["extensions"][0]
                .as_str()
                .or_else(|| field["filters"][0]["extensions"][0].as_str())
        {
            path.set_extension(ext);
        }
        *value = json!(path);
    }
    Ok(())
}

pub fn validate_request(app: &Value, request: &Value) -> Result<()> {
    ensure!(request.is_object(), "Request must be an object");
    for (section, values) in object(request) {
        if section == "retryItems" {
            ensure!(
                manifest::batch_input(app).is_some(),
                "This app does not support retryItems"
            );
            let keys = values.as_array().context("Expected a retryItems array")?;
            let mut seen = std::collections::HashSet::new();
            ensure!(
                !keys.is_empty()
                    && keys.iter().all(|key| {
                        key.as_str()
                            .is_some_and(|s| !s.trim().is_empty() && seen.insert(s))
                    }),
                "Expected distinct, nonempty retry keys"
            );
            continue;
        }
        ensure!(
            matches!(section.as_str(), "inputs" | "params") && values.is_object(),
            "Expected inputs and params objects only"
        );
        for (id, _) in object(values) {
            ensure!(
                app[section].get(id).is_some(),
                "Unknown field {section}.{id}"
            );
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Query<'a> {
    Run,
    Options(&'a str),
    Derive(&'a str),
}

fn active_groups(
    entry: &Value,
    mut matches: impl FnMut(&Value) -> bool,
) -> impl Iterator<Item = &Value> {
    array(&entry["requires"])
        .filter(move |req| matches(&req["when"]))
        .map(|req| req.get("group").unwrap_or(req))
}

fn uninstalled<'a>(groups: impl Iterator<Item = &'a str>, binding: &Value) -> Vec<String> {
    if binding["mode"] == "local" {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    groups
        .filter(|id| seen.insert(*id) && !array(&binding["groups"]).any(|g| g == *id))
        .map(str::to_owned)
        .collect()
}

/// Preview a validated app or command's requirements without running scripts.
/// The snapshot contains active inputs, params and settings including defaults.
pub fn missing_groups(entry: &Value, snapshot: &Value, binding: &Value) -> Vec<String> {
    missing_groups_with(entry, binding, |condition| {
        manifest::matches(condition, snapshot)
    })
}

/// Preview requirements with the same condition evaluator used by the form.
pub fn missing_groups_with(
    entry: &Value,
    binding: &Value,
    matches: impl FnMut(&Value) -> bool,
) -> Vec<String> {
    uninstalled(
        active_groups(entry, matches).filter_map(Value::as_str),
        binding,
    )
}

/// Identify conventional credentials without treating ordinary flags, paths
/// or public service URLs as secrets in every application result.
pub fn sensitive_environment_value(name: &str, value: &str) -> bool {
    fn credential_name(name: &str) -> bool {
        let name = name.to_ascii_uppercase();
        [
            "TOKEN",
            "SECRET",
            "PASSWORD",
            "PASSWD",
            "API_KEY",
            "APIKEY",
            "ACCESS_KEY",
            "PRIVATE_KEY",
            "AUTHORIZATION",
            "CREDENTIAL",
            "CREDENTIALS",
        ]
        .into_iter()
        .any(|suffix| {
            name.strip_suffix(suffix)
                .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('_'))
        })
    }

    if credential_name(name) {
        // A flag such as DISABLE_IMPLICIT_TOKEN=1 must not replace every
        // occurrence of "1" in the application's output.
        let flag = name.to_ascii_uppercase().split('_').any(|part| {
            matches!(
                part,
                "DISABLE" | "ENABLE" | "USE" | "REQUIRE" | "SKIP" | "HAS"
            )
        }) && matches!(
            value.to_ascii_lowercase().as_str(),
            "0" | "1" | "true" | "false" | "yes" | "no" | "on" | "off"
        );
        return !flag;
    }
    // A proxy can be written as user:password@host:port without a scheme.
    let authority = match value.split_once("://") {
        Some((_, rest)) => rest,
        None if name.to_ascii_uppercase().ends_with("_PROXY") => value,
        None => return false,
    };
    authority
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|host| host.contains('@'))
        || authority.split_once('?').is_some_and(|(_, query)| {
            query.split('&').any(|param| {
                param
                    .split_once('=')
                    .is_some_and(|(key, _)| credential_name(key) || key.eq_ignore_ascii_case("key"))
            })
        })
}

struct Task<'a> {
    id: &'a str,
    pkg: &'a Package,
    app: &'a Value,
    request: &'a Value,
    preset: Value,
    session: Option<&'a str>,
    secrets: Vec<String>,
    environment: Vec<(String, String)>,
    cancel: &'a AtomicBool,
    ctx: Value,
}

impl Task<'_> {
    fn invoke(&self, env: &Environment, ctx: &Value, script: &str) -> Result<Value> {
        let parent = Path::new(string(&ctx["paths"]["temp"])?);
        let scratch = Scratch::new(parent)
            .with_context(|| format!("Cannot create helper directory in {}", parent.display()))
            .map_err(|e| storage_failure(self.pkg, self.id, e))?;
        let mut ctx = ctx.clone();
        ctx["paths"]["temp"] = json!(scratch.0);
        runner::auxiliary(Invocation {
            interpreter: &env.interpreter,
            entry: &self.pkg.root.join(script),
            ctx: &ctx,
            cancel: self.cancel,
            cancel_request: None,
            secrets: &self.secrets,
            environment: &self.environment,
            node_modules: env.node_modules.as_deref(),
            local_dependencies: env.local_dependencies,
        })
    }

    fn provider(&self, env: &Environment, spec: &Value) -> Result<Value> {
        let mut ctx = self.ctx.clone();
        for section in ["settings", "inputs", "params"] {
            ctx[section] = json!({});
        }
        for dep in array(&spec["dependsOn"]) {
            let (section, id) = string(dep)?
                .split_once('.')
                .context("Invalid provider dependency")?;
            if let Some(value) = self.ctx[section].get(id) {
                ctx[section][id] = value.clone();
            } else {
                let source = if section == "settings" {
                    &self.pkg.manifest["settings"]["fields"][id]
                } else {
                    &self.app[section][id]
                };
                ensure!(source["required"] != true, "Provide {section}.{id} first");
            }
        }
        self.invoke(env, &ctx, string(&spec["provider"])?)
    }

    fn groups(&self) -> Result<Vec<String>> {
        active_groups(self.app, |condition| {
            manifest::matches(condition, &self.ctx)
        })
        .map(|id| string(id).map(str::to_owned))
        .collect()
    }

    fn resolve(&mut self, env: Option<&Environment>, target: Query<'_>) -> Result<Value> {
        self.ctx["inputs"] = json!({});
        self.ctx["params"] = json!({});
        let paths = match target {
            Query::Run => manifest::order(self.app)?,
            Query::Derive(id) | Query::Options(id) => manifest::query_order(self.app, id)?,
        };
        // Each resolve pass gets a fresh view, shared by all its conditions.
        let mut kinds = std::collections::HashMap::new();
        let mut file_type = |path: &str| {
            if let Some(kind) = kinds.get(path) {
                return *kind;
            }
            let kind = std::fs::metadata(path).ok().map(|m| m.file_type());
            kinds.insert(path.to_owned(), kind);
            kind
        };
        for path in paths {
            let (section, id) = path.split_once('.').unwrap();
            let mut field = self.app[section][id].clone();
            let supplied = self.request[section].get(id);
            let active = manifest::matches_with(&field["when"], &self.ctx, &mut file_type);
            if !active {
                if env.is_some() && self.session.is_none() && supplied.is_some() {
                    bail!("{path} is inactive");
                }
                continue;
            }
            let wanted = target == Query::Options(id);
            let dynamic = field["options"].get("provider").is_some();
            let select_first = field["options"]["autoSelect"] == "first";
            let provided = supplied.or_else(|| self.preset[section].get(id));
            if let Some(env) = env {
                if field["derive"].is_object() {
                    let derived = self.provider(env, &field["derive"])?;
                    ensure!(
                        derived.is_object()
                            && object(&derived).all(|(k, _)| matches!(
                                k.as_str(),
                                "visible" | "default" | "min" | "max"
                            )),
                        "Invalid derive result for {path}"
                    );
                    ensure!(
                        derived.get("visible").is_none_or(Value::is_boolean),
                        "Invalid visibility for {path}"
                    );
                    if let Some(default) = derived.get("default") {
                        field["default"] = default.clone();
                    }
                    for k in ["min", "max"] {
                        if let Some(bound) = derived.get(k) {
                            let next = bound.as_f64().context("Expected numeric bound")?;
                            if let Some(old) = field[k].as_f64() {
                                ensure!(
                                    if k == "min" { next >= old } else { next <= old },
                                    "Provider loosened {path}.{k}"
                                );
                            }
                            field[k] = bound.clone();
                        }
                    }
                    if let (Some(min), Some(max)) = (field["min"].as_f64(), field["max"].as_f64()) {
                        ensure!(min <= max, "Invalid range for {path}");
                    }
                    if let Some(default) = derived.get("default") {
                        manifest::validate_value(&field, default, false)
                            .with_context(|| FieldPath(path.clone()))?;
                    }
                    if target == Query::Derive(id) {
                        return Ok(derived);
                    }
                    if derived["visible"] == false {
                        ensure!(
                            supplied.is_none() || self.session.is_some(),
                            "{path} is inactive"
                        );
                        continue;
                    }
                }
                // Custom values don't depend on a suggestion service being available.
                // Still query explicit option requests and missing automatic defaults.
                let needs_first =
                    select_first && provided.is_none() && field.get("default").is_none();
                if dynamic && (wanted || field["allowCustom"] != true || needs_first) {
                    let choices = self.provider(env, &field["options"])?;
                    manifest::validate_provider_options(&field, &choices)
                        .with_context(|| FieldPath(path.clone()))?;
                    if wanted {
                        return Ok(choices);
                    }
                    // This local copy only constrains the submitted values.
                    field["options"] = choices;
                }
            }
            if wanted && env.is_some() {
                return manifest::options(&field).map(Value::Array);
            }
            let mut value = provided.or_else(|| field.get("default")).cloned();
            if value.is_none() && select_first && env.is_some() {
                value = field["options"].get(0).map(|c| c["value"].clone());
            }
            if let Some(mut value) = value {
                if section == "inputs" && manifest::batch_input(self.app) == Some(id) {
                    if let Some(paths) = value.as_array_mut() {
                        if paths.len() == 1 {
                            value = paths.pop().unwrap();
                        } else {
                            // Multiple selection accepts files only, never a mix of roots.
                            field["type"] = json!("file");
                        }
                    }
                    field["multiple"] = json!(value.is_array());
                }
                path_value(&field, &mut value).with_context(|| FieldPath(path.clone()))?;
                if field["secret"] == true
                    && let Some(text) = value.as_str().filter(|s| !s.is_empty())
                    && !self.secrets.iter().any(|s| s == text)
                {
                    self.secrets.push(text.to_owned());
                }
                if env.is_some() || (!dynamic && field.get("derive").is_none()) {
                    manifest::validate_value(&field, &value, false)
                        .with_context(|| FieldPath(path.clone()))?;
                }
                self.ctx[section][id] = value;
            } else if field["required"] == true
                && target == Query::Run
                && (env.is_some()
                    || (!dynamic && field.get("derive").is_none() && field.get("when").is_none()))
            {
                bail!("Missing required field {path}");
            }
        }
        ensure!(
            target == Query::Run || env.is_none(),
            "Field is inactive or unknown"
        );
        Ok(Value::Null)
    }
}

/// Preserve the typed cause for desktop callers and the same structured
/// repair information for CLI options and runs.
#[derive(Debug)]
pub struct EnvironmentFailure(pub Value);

fn storage_failure(pkg: &Package, id: &str, error: anyhow::Error) -> anyhow::Error {
    let result = failure(
        &format!("{}/{id}", pkg.id()),
        "unavailable",
        &format!("{error:#}"),
    );
    error.context(EnvironmentFailure(result))
}

impl std::fmt::Display for EnvironmentFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unavailable")
    }
}

/// Only expose declaration IDs as repair hints. An executable can inherit
/// its location from another program, whose own setting is the one to edit.
pub(crate) fn program_failure(
    pkg: &Package,
    entry: &str,
    name: &str,
    cause: anyhow::Error,
) -> anyhow::Error {
    let mut details = json!({"program": name});
    let programs = &pkg.manifest["programs"];
    let mut spec = &programs[name];
    // The manifest validator rejects cycles.
    while spec["setting"].is_null() {
        let Some(other) = spec["siblingOf"].as_str() else {
            break;
        };
        spec = &programs[other];
    }
    if let Some(key) = spec["setting"].as_str() {
        details["setting"] = json!(key);
    }
    let cause = cause.context(format!("Missing external program {name}"));
    let mut result = failure(
        &format!("{}/{entry}", pkg.id()),
        "missing_program",
        &format!("{cause:#}"),
    );
    result["error"]["details"] = details;
    cause.context(EnvironmentFailure(result))
}

impl Store {
    fn environment_failure(
        &self,
        pkg: &Package,
        id: &str,
        groups: &[String],
        error: &anyhow::Error,
    ) -> Value {
        let binding = self.binding(pkg).unwrap_or_default();
        let local = pkg.development && binding["mode"] == "local";
        let missing = uninstalled(groups.iter().map(String::as_str), &binding);
        let code = if missing.is_empty() {
            "unavailable"
        } else {
            "missing_dependency"
        };
        let mut result = failure(&format!("{}/{}", pkg.id(), id), code, &format!("{error:#}"));
        let can_prepare = !local
            && !error.to_string().contains("mutually exclusive")
            && !self
                .preparation
                .as_ref()
                .is_some_and(crate::Preparation::cancelled)
            && self.can_prepare(pkg);
        let mut details = json!({
            "groups":missing,
            "needsPreparation":!local && error.is::<runtime::PreparationNeeded>(),
            "canPrepare":can_prepare
        });
        if let Some(bytes) = crate::download_estimate(&pkg.manifest, &missing, false) {
            details["estimatedDownloadBytes"] = json!(bytes);
        }
        result["error"]["details"] = details;
        result
    }

    pub fn options(
        &self,
        pkg: &Package,
        id: &str,
        field: &str,
        request: &Value,
        prepare: bool,
    ) -> Result<Vec<Value>> {
        let app = pkg.entry(id)?;
        let spec = app["inputs"]
            .get(field)
            .or_else(|| app["params"].get(field))
            .context("Unknown field")?;
        validate_request(app, request)?;
        if spec["options"].get("provider").is_none() {
            return manifest::options(spec);
        }
        let Value::Array(options) = self.query(pkg, id, Query::Options(field), request, prepare)?
        else {
            bail!("Expected an option list")
        };
        Ok(options)
    }

    pub fn derive(&self, pkg: &Package, id: &str, field: &str, request: &Value) -> Result<Value> {
        self.query(pkg, id, Query::Derive(field), request, false)
    }

    fn query(
        &self,
        pkg: &Package,
        id: &str,
        target: Query<'_>,
        request: &Value,
        prepare: bool,
    ) -> Result<Value> {
        let _storage = self
            .storage_lock(false)
            .map_err(|e| storage_failure(pkg, id, e))?;
        let cancel = AtomicBool::new(false);
        let scratch = self.task_scratch(pkg, id)?;
        let mut task = self.task(pkg, id, request, None, &cancel, &scratch.directory)?;
        task.resolve(None, target)?;
        let groups = task.groups()?;
        let env = self.environment(pkg, &groups, prepare).map_err(|err| {
            let failure = self.environment_failure(pkg, id, &groups, &err);
            err.context(EnvironmentFailure(failure))
        })?;
        task.ctx["programs"] = runtime::programs(pkg, id, &task.ctx["settings"])?;
        task.resolve(Some(&env), target)
    }

    fn task_scratch(&self, pkg: &Package, id: &str) -> Result<crate::scratch::RunScratch> {
        self.run_scratch()
            .with_context(|| {
                format!(
                    "Cannot prepare temporary storage in {}",
                    self.temp.display()
                )
            })
            .map_err(|e| storage_failure(pkg, id, e))
    }

    fn task<'a>(
        &self,
        pkg: &'a Package,
        id: &'a str,
        request: &'a Value,
        session: Option<&'a str>,
        cancel: &'a AtomicBool,
        temp: &Path,
    ) -> Result<Task<'a>> {
        let app = pkg.entry(id)?;
        validate_request(app, request)?;
        let unavailable = |err| storage_failure(pkg, id, err);
        let _lease = self.current_lease(pkg).map_err(unavailable)?;
        let data = self
            .task_data(&pkg.key())
            .with_context(|| format!("Cannot prepare package data in {}", self.data.display()))
            .map_err(unavailable)?;
        let (settings, mut secrets) = self.configured(pkg, id).map_err(|err| {
            if err.is::<std::io::Error>() {
                unavailable(err)
            } else {
                err
            }
        })?;
        // Helpers and the eventual entry point must see the same overrides
        // even if settings are edited while this task waits for admission.
        let environment = self.app_environment()?;
        for (name, value) in &environment {
            if !value.is_empty()
                && sensitive_environment_value(name, value)
                && !secrets.contains(value)
            {
                secrets.push(value.clone());
            }
        }
        let command = id.strip_prefix("command:");
        let full = command.is_none().then(|| format!("{}/{}", pkg.id(), id));
        let ctx = json!({"apiVersion":manifest::HOST_API_VERSION,"packageId":pkg.id(),"packageVersion":pkg.manifest["version"],
            "appId":full,"commandId":command,"sessionId":session,"runId":null,"settings":settings,
            "locale":pkg.locale(),"messages":pkg.messages(),"programs":{},
            "paths":{"package":pkg.root,"data":data,"temp":temp}});
        Ok(Task {
            id,
            pkg,
            app,
            request,
            preset: json!({}),
            session,
            secrets,
            environment,
            cancel,
            ctx,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        pkg: &Package,
        id: &str,
        request: &Value,
        session: Option<&str>,
        prepare: bool,
        cancel: &AtomicBool,
        emit: &mut dyn FnMut(Value),
    ) -> Value {
        self.run_with_preset(pkg, id, request, session, None, prepare, cancel, emit)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_with_preset(
        &self,
        pkg: &Package,
        id: &str,
        request: &Value,
        session: Option<&str>,
        preset: Option<&str>,
        prepare: bool,
        cancel: &AtomicBool,
        emit: &mut dyn FnMut(Value),
    ) -> Value {
        self.execute_request(
            pkg,
            id,
            request,
            session,
            preset,
            prepare,
            cancel,
            Some(emit),
        )
    }

    /// Exercise the real provider and validator path without invoking the
    /// entry point, installing dependencies, queueing or recording history.
    pub fn check_run(
        &self,
        pkg: &Package,
        id: &str,
        request: &Value,
        preset: Option<&str>,
        cancel: &AtomicBool,
    ) -> Value {
        self.execute_request(pkg, id, request, None, preset, false, cancel, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_request(
        &self,
        pkg: &Package,
        id: &str,
        request: &Value,
        session: Option<&str>,
        preset: Option<&str>,
        prepare: bool,
        cancel: &AtomicBool,
        events: Option<&mut dyn FnMut(Value)>,
    ) -> Value {
        let full = format!("{}/{}", pkg.id(), id);
        let execute = || -> Result<Value> {
            let _storage = self
                .storage_lock(false)
                .context("Storage is unavailable")
                .map_err(|e| storage_failure(pkg, id, e))?;
            ensure!(!cancel.load(Ordering::Acquire), "Cancelled");
            let scratch = self.task_scratch(pkg, id)?;
            let mut task = self.task(pkg, id, request, session, cancel, &scratch.directory)?;
            task.preset = self.preset_request(pkg, id, preset)?;
            task.resolve(None, Query::Run)?;
            let groups = task.groups()?;
            let env = match self.environment_for_run(pkg, &groups, prepare, Some(cancel)) {
                Ok(env) => env,
                Err(e) if cancel.load(Ordering::Acquire) => return Err(e),
                Err(e) => return Ok(self.environment_failure(pkg, id, &groups, &e)),
            };
            task.ctx["programs"] = runtime::programs(pkg, id, &task.ctx["settings"])?;
            task.resolve(Some(&env), Query::Run)?;
            ensure!(
                groups == task.groups()?,
                "Dependency conditions changed during resolution"
            );
            if let Some(script) = task.app["validate"].as_str() {
                let errors = task.invoke(&env, &task.ctx, script)?;
                let errors = errors
                    .as_array()
                    .context("Validator must return a list of field errors")?;
                if let Some(first) = errors.first() {
                    let message = first["message"]
                        .as_str()
                        .context("Invalid validator error")?;
                    let mut result = failure(&full, "invalid_field", message);
                    result["error"]["field"] = first["field"].clone();
                    result["error"]["details"] = json!(errors);
                    return Ok(result);
                }
            }
            // Only the runner receives the selection. Helpers always see the form snapshot.
            if let Some(keys) = request.get("retryItems") {
                let input = manifest::batch_input(task.app).context("Missing batch input")?;
                let source = &task.ctx["inputs"][input];
                ensure!(
                    source.is_array() || source.as_str().is_some_and(|s| Path::new(s).is_dir()),
                    "Retry requires a batch"
                );
                task.ctx["retryItems"] = keys.clone();
            }
            let resource = &task.app["resources"]["gpu"];
            let gpu = resource == true
                || (resource.is_object() && manifest::matches(resource, &task.ctx));
            let Some(emit) = events else {
                return Ok(
                    json!({"appId":full,"status":"success","dryRun":true,"runId":null,
                    "groups":groups,"gpu":gpu,"development":pkg.development}),
                );
            };
            if session.is_some() && !id.starts_with("command:") {
                self.remember(pkg, id, &task.ctx["params"])?;
            }
            let run_id = uid();
            task.ctx["runId"] = json!(run_id);
            let mut log = crate::diagnostics::RunLog::start(
                self,
                &run_id,
                &full,
                gpu,
                task.app,
                &task.ctx["params"],
                &task.secrets,
            );
            let emit = &mut |event: Value| {
                log.event(&event);
                emit(event);
            };
            // Pin the resolved environment and snapshot during the wait.
            // No app entry point or execution timeout starts until admission.
            let mut pending = self.pending(pkg, id, &run_id, gpu).unwrap_or_else(|_| {
                emit(json!({"type":"log", "level":"warning", "message":"Cannot track interrupted runs"}));
                None
            });
            let cli_app = session.is_none().then_some(full.as_str());
            let (permit, wait) = match self.admit(&run_id, gpu, cli_app, cancel, emit) {
                Ok(admission) => admission,
                Err(e) => {
                    let result =
                        failure(&full, "unavailable", &format!("Queue unavailable: {e:#}"));
                    log.finish(&result);
                    return Ok(result);
                }
            };
            let call = Invocation {
                interpreter: &env.interpreter,
                entry: &pkg.root.join(string(&task.app["entry"])?),
                ctx: &task.ctx,
                cancel,
                cancel_request: permit.as_ref().map(|p| p.cancellation.as_path()),
                secrets: &task.secrets,
                environment: &task.environment,
                node_modules: env.node_modules.as_deref(),
                local_dependencies: env.local_dependencies,
            };
            let mut result = if permit.is_none() || cancel.load(Ordering::Acquire) {
                let mut cancelled = json!({"appId":task.ctx["appId"],"runId":run_id,
                    "status":"cancelled","durationMs":0,"outputs":{},"summary":{}});
                if let Some(command) = id.strip_prefix("command:") {
                    cancelled["commandId"] = json!(command);
                }
                cancelled
            } else {
                if let Some(marker) = pending.as_mut()
                    && marker.admitted(wait).is_err()
                {
                    emit(
                        json!({"type":"log", "level":"warning", "message":"Cannot update interrupted run status"}),
                    );
                }
                runner::run(call, task.app, emit)
            };
            drop(permit);
            result["queueMs"] = json!(wait);
            result["gpu"] = json!(gpu);
            if let Err(err) = self.record(pkg, id, &result, &task.secrets) {
                crate::diagnostics::host("warning", format!("run={run_id} cannot save history"));
                emit(
                    json!({"type":"log","level":"warning","message":format!("Cannot save history: {err}")}),
                );
            }
            log.finish(&result);
            Ok(result)
        };
        let result = execute().unwrap_or_else(|e| {
            if let Some(failure) = e.downcast_ref::<EnvironmentFailure>() {
                return failure.0.clone();
            }
            let mut result = failure(&full, "invalid_request", &format!("{e:#}"));
            if let Some(field) = e.downcast_ref::<FieldPath>() {
                result["error"]["field"] = json!(field.0);
            }
            result
        });
        if result["runId"].is_null() && result["status"] == "failed" {
            crate::diagnostics::host(
                "warning",
                format!("run not admitted code={}", result["error"]["code"]),
            );
        }
        if result["runId"].is_null() && cancel.load(Ordering::Acquire) {
            json!({"appId":full,"runId":null,"status":"cancelled","durationMs":0,"outputs":{},"summary":{}})
        } else {
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{json, sensitive_environment_value, validate_request};

    #[test]
    fn detect_environment_credentials_without_redacting_plain_overrides() {
        for (name, value) in [
            ("HF_TOKEN", "abcd"),
            ("HF_TOKEN", "1"),
            ("api_key", "abcd"),
            ("Service_PASSWORD", "abcd"),
            ("HTTP_PROXY", "http://user:pass@localhost:8000"),
            ("https_proxy", "user:pass@localhost:8000"),
            ("URL", "https://example.org/p?x=1&access_token=abcd"),
        ] {
            assert!(sensitive_environment_value(name, value), "{name}");
        }
        for (name, value) in [
            ("TOKENIZERS_PARALLELISM", "1"),
            ("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1"),
            ("LANG", "en"),
            ("HTTP_PROXY", "http://localhost:8000"),
            ("HF_ENDPOINT", "https://example.org/owner@name?branch=main"),
            ("HF_HOME", "cache"),
        ] {
            assert!(!sensitive_environment_value(name, value), "{name}");
        }
    }

    #[test]
    fn retry_requires_explicit_capability_and_distinct_nonempty_keys() {
        let app = json!({"batch":{"input":"inputs.source"}});
        let request = json!({"retryItems":["x:0","x:2"]});
        assert!(validate_request(&app, &request).is_ok());
        assert!(validate_request(&json!({"batch":true}), &request).is_err());
        for keys in [
            json!([]),
            json!(null),
            json!(["a", "a"]),
            json!([" "]),
            json!([1]),
        ] {
            assert!(validate_request(&app, &json!({"retryItems": keys})).is_err());
        }
    }
}
