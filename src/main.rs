#![cfg_attr(
    all(windows, feature = "desktop", not(test)),
    windows_subsystem = "windows"
)]

mod arguments;
mod developer;
mod management;

use anyhow::{Context, Result, bail, ensure};
use mocubie_core::{Package, Store, exit_code, failure, manifest, pack, pack_preview};
use serde_json::{Value, json};
use std::{
    env,
    path::Path,
    process::ExitCode,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

const HELP: &str = "Mocubie — local application library

  mocubie                              Open the library
  mocubie info                         Report versions and CLI capabilities
  mocubie doctor                       Probe runtimes and library configuration
  mocubie schema [NAME]                Print a JSON schema (default: manifest)
  mocubie init DIR --id PACKAGE --runtime python|nodejs
  mocubie dev DIR                      Load a development package
  mocubie dev DIR --status             Inspect the selected development environment
  mocubie dev DIR --managed | --local [--python EXE]
  mocubie dev DIR --update | --rebuild
  mocubie validate DIR [--strict]      Check a package, optionally reject warnings
  mocubie pack DIR [--preview]         Build a ZIP or list included and excluded paths
  mocubie verify PACKAGE               Check installed files against the ZIP inventory
  mocubie install ZIP [--group ID]...  Install with optional dependency groups
  mocubie upgrade ZIP [--preview | --confirm TOKEN]
  mocubie repair PACKAGE ZIP --preview | --confirm TOKEN
  mocubie cleanup --preview | --confirm TOKEN
  mocubie groups PACKAGE               List declared and installed groups
  mocubie groups PACKAGE enable|disable GROUP [--preview | --confirm TOKEN] [--switch]
  mocubie queue [--max-runs 1..16] [--max-gpu 1..4]
  mocubie cancel RUN_ID                Request cancellation of a queued or running job
  mocubie history [--limit N]          List recent runs, newest first
  mocubie logs RUN_ID                  Read a saved run log
  mocubie uninstall PACKAGE            Remove code and environment, retain data
  mocubie list                         List installed applications
  mocubie describe PACKAGE/APP         Inspect fields and argument spellings
  mocubie open PACKAGE/APP [FIELDS]    Open a window with prefilled values
  mocubie options PACKAGE/APP FIELD [FIELDS] [--prepare]
  mocubie run PACKAGE/APP [FIELDS] [--preset NAME] [--prepare | --dry-run] [--json | --jsonl]

Use --dev DIR with describe, open, options or run to target a development copy.
--dry-run checks dependencies, providers and validation without invoking the entry.
For upgrades and groups, use --preview and --confirm TOKEN to apply an exact plan.
Only --switch can replace an exclusive group.
Use --input id=<JSON>, --param id=<JSON>, or the short flags from describe.
Use --request FILE or --request - instead of individual fields to submit JSON.
--json selects machine-readable output. Only install packages you trust.";

static CANCEL: LazyLock<Arc<AtomicBool>> = LazyLock::new(Default::default);

fn preparing(store: Store) -> Store {
    let task = mocubie_core::Preparation::new(CANCEL.clone());
    install_interrupt_handler();
    store.with_preparation(task)
}

#[cfg(windows)]
fn install_interrupt_handler() {
    use windows_sys::Win32::System::Console::*;
    unsafe extern "system" fn handler(kind: u32) -> i32 {
        if kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT {
            CANCEL.store(true, Ordering::Release);
            1
        } else {
            0
        }
    }
    // SAFETY: the callback has process lifetime and only writes an atomic flag.
    unsafe {
        SetConsoleCtrlHandler(Some(handler), 1);
    }
}
#[cfg(unix)]
fn install_interrupt_handler() {
    extern "C" fn handler(_: i32) {
        CANCEL.store(true, Ordering::Release);
    }
    // SAFETY: no heap or I/O operations occur in the signal handler.
    unsafe {
        libc::signal(libc::SIGINT, handler as *const () as libc::sighandler_t);
    }
}

#[cfg(feature = "desktop")]
fn launch(store: Store, target: Option<(Package, String, Value)>) -> Result<()> {
    mocubie_desktop::launch(store, target)
}
#[cfg(not(feature = "desktop"))]
fn launch(_: Store, _: Option<(Package, String, Value)>) -> Result<()> {
    bail!("This build does not include the desktop feature")
}

struct Output {
    json: bool,
    lines: bool,
    seq: u64,
}

impl Output {
    fn event(&mut self, mut event: Value) {
        let kind = event["type"].as_str().unwrap_or("");
        if kind == "queue" && !self.lines && !self.json && event["state"] == "waiting" {
            let resource = if event["reason"] == "gpu" {
                "GPU"
            } else {
                "run"
            };
            eprintln!(
                "Waiting for a {resource} slot (position {})",
                event["position"]
            );
        } else if kind == "log" || (kind == "progress" && !self.lines && !self.json) {
            if let Some(message) = event["message"].as_str() {
                eprintln!("{message}");
            }
        } else if self.lines {
            self.seq += 1;
            event["seq"] = json!(self.seq);
            println!("{event}");
        }
    }

    fn show(&self, value: &Value) {
        if self.json {
            println!("{value}");
        } else {
            println!("{value:#}");
        }
    }

    fn finish(&mut self, result: Value) -> u8 {
        let code = exit_code(&result);
        if self.lines {
            self.event(json!({"type":"result","runId":result["runId"],"value":result}));
        } else if self.json {
            println!("{result}");
        } else {
            if let Some(message) = result["error"]["message"].as_str() {
                eprintln!("{message}");
            }
            if !result["runId"].is_null() || result["dryRun"] == true {
                self.show(&result);
            }
        }
        code
    }
}

fn execute(args: &[String], out: &mut Output) -> Result<u8> {
    let action = match args.first().map(String::as_str) {
        None => "desktop",
        Some(
            cmd @ ("run" | "options" | "open" | "describe" | "validate" | "pack" | "verify"
            | "queue" | "install" | "upgrade" | "groups" | "repair" | "cleanup"
            | "uninstall" | "dev" | "list" | "init" | "info" | "doctor" | "schema" | "logs"
            | "history" | "cancel"),
        ) => cmd,
        _ => "cli",
    };
    mocubie_core::diagnostics::host(
        "info",
        format!(
            "start {action} pid={} version={}",
            std::process::id(),
            env!("CARGO_PKG_VERSION")
        ),
    );
    let Some(cmd) = args.first() else {
        launch(Store::discover()?, None)?;
        return Ok(0);
    };
    ensure!(
        !out.lines || (cmd == "run" && !out.json),
        "Use --jsonl only with run and without --json"
    );
    let words: Vec<_> = args
        .iter()
        .skip(1)
        .filter(|a| *a != "--json" && *a != "--jsonl")
        .collect();
    // Authoring and inspection must work even with an offline library drive.
    match cmd.as_str() {
        "--help" | "-h" | "help" => println!("{HELP}"),
        "--version" | "-V" => println!("mocubie {}", env!("CARGO_PKG_VERSION")),
        "info" => {
            ensure!(words.is_empty(), "Unexpected argument for info");
            out.show(&developer::info());
        }
        "init" => out.show(&developer::init(&words)?),
        "schema" => out.show(&developer::schema(&words)?),
        "validate" => return developer::validate(&words, out),
        "pack" => {
            let destination = env::current_dir()?;
            let value = match words.as_slice() {
                [dir] => pack(Path::new(dir), &destination)?,
                [dir, flag] if *flag == "--preview" => pack_preview(Path::new(dir), &destination)?,
                _ => bail!("Expected pack DIR [--preview]"),
            };
            out.show(&value);
        }
        _ => return execute_library(args, &words, out),
    }
    Ok(0)
}

fn execute_library(args: &[String], words: &[&String], out: &mut Output) -> Result<u8> {
    let cmd = args[0].as_str();
    let single = || -> Result<&str> {
        ensure!(words.len() == 1, "Expected one argument for {cmd}");
        Ok(words[0])
    };
    let store = Store::discover()?;
    match cmd {
        "doctor" => {
            ensure!(words.is_empty(), "Unexpected argument for doctor");
            out.show(&developer::doctor(&store)?);
        }
        "logs" => {
            let id = single()?;
            let text = store.read_run_log(id).context("unavailable")?;
            if out.json {
                out.show(&json!({"runId":id,"text":text}))
            } else {
                print!("{text}")
            }
        }
        "history" => {
            let limit = match words {
                [] => usize::MAX,
                [flag, n] if *flag == "--limit" => {
                    n.parse::<usize>().context("Invalid history limit")?
                }
                _ => bail!("Expected history [--limit N]"),
            };
            ensure!(limit > 0, "Expected a positive history limit");
            let mut entries = store.history()?;
            entries.truncate(limit);
            out.show(&Value::Array(entries));
        }
        "cancel" => {
            let id = single()?;
            store.cancel_run(id).context("unavailable")?;
            out.show(&json!({"runId":id,"requested":true}));
        }
        "verify" => {
            let result = preparing(store)
                .verify_installed(single()?)
                .context("unavailable")?;
            out.show(&result);
            return Ok(u8::from(result["valid"] != true));
        }
        "queue" => {
            let (mut runs, mut gpu) = (None, None);
            for pair in words.chunks(2) {
                ensure!(pair.len() == 2, "Expected a queue limit");
                let n = pair[1]
                    .parse::<u64>()
                    .context("Expected a positive integer")?;
                match pair[0].as_str() {
                    "--max-runs" if runs.is_none() => runs = Some(n),
                    "--max-gpu" if gpu.is_none() => gpu = Some(n),
                    _ => bail!("Unexpected queue option {}", pair[0]),
                }
            }
            if runs.is_some() || gpu.is_some() {
                store.set_queue_limits(runs, gpu)?;
            }
            out.show(&store.queue_status().context("unavailable")?);
        }
        "install" | "upgrade" | "groups" | "repair" | "cleanup" => {
            management::execute(&preparing(store), cmd, words, out)?
        }
        "uninstall" => {
            let id = single()?;
            store.uninstall(id).context("unavailable")?;
            out.show(&json!({"packageId":id,"installed":false,"dataRetained":true}));
        }
        "dev" => management::development(store, words, out)?,
        "list" => {
            ensure!(words.is_empty(), "Unexpected argument for list");
            let mut apps = vec![];
            let (installed, unavailable) = store.library_packages()?;
            for package in unavailable {
                let id = package.id();
                eprintln!(
                    "Skipped unavailable package {id}. Try 'mocubie verify {id}', 'mocubie repair {id} ZIP --preview' or 'mocubie uninstall {id}' to remove it and keep its data."
                );
            }
            for pkg in installed {
                for (id, app) in pkg.manifest["apps"].as_object().unwrap() {
                    let app_id = format!("{}/{}", pkg.id(), id);
                    if !out.json {
                        let name = app["name"].as_str().unwrap_or(id);
                        println!("{app_id}\t{name}");
                    }
                    apps.push(json!({"appId":app_id,"name":app["name"],"version":pkg.manifest["version"],"package":pkg.manifest["name"]}));
                }
            }
            if out.json {
                out.show(&json!(apps));
            }
        }
        "describe" | "open" | "run" | "options" => {
            let full = args.get(1).context("Expected package-id/app-id")?;
            let (package, id) = full.split_once('/').context("Expected package-id/app-id")?;
            ensure!(!id.is_empty() && !id.contains([':', '/']), "Invalid app ID");
            let (source, dry_run, fields) = arguments::target(&args[2..])?;
            ensure!(
                !dry_run || (cmd == "run" && !out.lines),
                "Use --dry-run only with run and without --jsonl"
            );
            let pkg = if let Some(path) = source {
                let pkg = store.open_development(Path::new(path))?;
                ensure!(
                    pkg.id() == package,
                    "Development folder declares {}, expected {package}",
                    pkg.id()
                );
                pkg
            } else {
                store.get(package).context("unavailable")?
            };
            let app = pkg.entry(id).context("unavailable")?;
            if cmd == "describe" {
                ensure!(fields.is_empty(), "Unexpected argument for describe");
                let mut description = arguments::describe(app);
                description["appId"] = json!(full);
                description["version"] = pkg.manifest["version"].clone();
                description["development"] = json!(pkg.development);
                out.show(&description);
                return Ok(0);
            }
            if cmd == "options" {
                let field = fields.first().context("Expected a field ID")?;
                let parsed = arguments::parse(app, &fields[1..])?;
                ensure!(
                    parsed.request.get("retryItems").is_none(),
                    "retryItems requires run"
                );
                ensure!(parsed.preset.is_none(), "options does not accept --preset");
                let store = if parsed.prepare {
                    preparing(store)
                } else {
                    store
                };
                out.show(&json!(store.options(
                    &pkg,
                    id,
                    field,
                    &parsed.request,
                    parsed.prepare
                )?));
                return Ok(0);
            }
            let parsed = arguments::parse(app, &fields)?;
            if dry_run {
                ensure!(!parsed.prepare, "Cannot combine --dry-run and --prepare");
                install_interrupt_handler();
                return Ok(out.finish(store.check_run(
                    &pkg,
                    id,
                    &parsed.request,
                    parsed.preset.as_deref(),
                    &CANCEL,
                )));
            }
            if cmd == "open" {
                ensure!(
                    parsed.request.get("retryItems").is_none(),
                    "retryItems requires run"
                );
                ensure!(!parsed.prepare, "open does not accept --prepare");
                let mut request = parsed.request;
                let preset = store.preset_request(&pkg, id, parsed.preset.as_deref())?;
                for section in ["inputs", "params"] {
                    for (key, value) in preset[section].as_object().unwrap() {
                        if request[section].get(key).is_none() {
                            request[section][key] = value.clone();
                        }
                    }
                }
                launch(store, Some((pkg, id.to_owned(), request)))?;
            } else {
                let store = preparing(store);
                let result = store.run_with_preset(
                    &pkg,
                    id,
                    &parsed.request,
                    None,
                    parsed.preset.as_deref(),
                    parsed.prepare,
                    &CANCEL,
                    &mut |event| out.event(event),
                );
                return Ok(out.finish(result));
            }
        }
        _ => bail!("Unknown command {cmd}. See mocubie --help"),
    }
    Ok(0)
}

fn main() -> ExitCode {
    let _logging = mocubie_core::diagnostics::init();
    let args: Vec<String> = env::args().skip(1).collect();
    #[cfg(all(windows, feature = "desktop"))]
    if !args.is_empty() {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // Explorer must never allocate a console. For CLI requests, reuse the
        // caller's console if present, before registering the interrupt handler.
        // SAFETY: ATTACH_PARENT_PROCESS is a valid sentinel and takes no pointers.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    let mut out = Output {
        json: args.iter().any(|s| s == "--json"),
        lines: args.iter().any(|s| s == "--jsonl"),
        seq: 0,
    };
    let status = execute(&args, &mut out).unwrap_or_else(|err| {
        mocubie_core::diagnostics::host_error("request failed", &err);
        if CANCEL.load(Ordering::Acquire) {
            return out.finish(
                json!({"status":"cancelled","runId":null,"outputs":{},"summary":{},"durationMs":0}),
            );
        }
        if let Some(failure) = err.downcast_ref::<mocubie_core::EnvironmentFailure>() {
            return out.finish(failure.0.clone());
        }
        let code = if err.to_string() == "unavailable" {
            "unavailable"
        } else {
            "invalid_request"
        };
        if out.json {
            out.lines = false;
        }
        out.finish(failure(
            args.get(1).map(String::as_str).unwrap_or(""),
            code,
            &format!("{err:#}"),
        ))
    });
    mocubie_core::diagnostics::host(
        match status {
            0 => "info",
            4 | 130 => "warning",
            _ => "error",
        },
        format!("exit pid={} code={status}", std::process::id()),
    );
    ExitCode::from(status)
}
