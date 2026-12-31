//! Shared GPUI Kit runner. Only the test host opens a window.
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    fixture: Option<String>,
    app: Option<String>,
    #[serde(default)]
    sample_package: bool,
    #[serde(default)]
    sample_history: bool,
    #[serde(default)]
    sample_inputs: bool,
    #[cfg(target_os = "macos")]
    #[serde(default)]
    sample_reload: bool,
    #[cfg(target_os = "macos")]
    #[serde(default)]
    requires_liquid_glass: bool,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Step {
    Command(String),
    Target {
        target_window: usize,
    },
    Find {
        find: String,
        count: usize,
        value: Option<String>,
        label_pattern: Option<String>,
    },
}

struct Driver<'a> {
    directory: &'a Path,
    input: ChildStdin,
    replies: Receiver<std::io::Result<String>>,
    log: File,
    verbose: bool,
}

impl Driver<'_> {
    fn send(&mut self, command: &str) -> Result<Value> {
        ensure!(
            !command.trim().is_empty() && !command.contains(['\r', '\n']),
            "Expected one GPUI command"
        );
        if self.verbose {
            println!("{command}");
        }
        writeln!(self.input, "{command}")?;
        let line = self
            .replies
            .recv_timeout(Duration::from_secs(30))
            .with_context(|| format!("No GPUI reply to '{command}'"))??;
        let reply: Value = serde_json::from_str(&line)?;
        writeln!(self.log, "{}", json!({"command":command, "reply":reply}))?;
        ensure!(
            reply["ok"] == true,
            "'{command}' failed: {}",
            reply["error"]
        );
        if command.starts_with("screenshot ") {
            let path = self
                .directory
                .join(reply["path"].as_str().context("Missing screenshot path")?);
            ensure!(
                path.metadata()?.len() > 0
                    && ["width", "height"]
                        .iter()
                        .all(|key| reply[key].as_u64().unwrap_or(0) > 0),
                "Empty GPUI frame {}",
                path.display()
            );
        }
        Ok(reply)
    }

    fn step(&mut self, step: &Step) -> Result<()> {
        let (command, count, value, pattern) = match step {
            Step::Target { target_window } => {
                ensure!(*target_window > 0, "Window numbers start at 1");
                for _ in 0..30 {
                    let reply = self.send("windows")?;
                    if let Some(id) = reply["windows"]
                        .get(target_window - 1)
                        .and_then(|w| w.get("id"))
                    {
                        let id = id
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| id.to_string());
                        self.send(&format!("target {id}"))?;
                        return Ok(());
                    }
                    self.send("wait 100")?;
                }
                bail!("No GPUI window {target_window}");
            }
            Step::Find {
                find,
                count,
                value,
                label_pattern,
            } => (
                format!("find {find}"),
                *count,
                value.as_deref(),
                label_pattern.as_deref(),
            ),
            Step::Command(text) => (text.clone(), 1, None, None),
        };
        let reply = self.send(&command)?;
        if command.starts_with("find ") {
            let matches: Vec<_> = reply["elements"]
                .as_array()
                .context("Missing elements")?
                .iter()
                .filter(|item| item["visible"] == true)
                .collect();
            ensure!(
                matches.len() == count,
                "'{command}' expected {count} visible matches, got {}",
                matches.len()
            );
            if let Some(value) = value {
                ensure!(
                    count == 1 && matches[0]["value"] == value,
                    "'{command}' expected value '{value}'"
                );
            }
            if let Some(pattern) = pattern {
                let regex = Regex::new(pattern)?;
                ensure!(
                    count == 1
                        && matches[0]["label"]
                            .as_str()
                            .is_some_and(|s| regex.is_match(s)),
                    "'{command}' expected label matching '{pattern}'"
                );
            }
        }
        Ok(())
    }
}

fn run(file: &Path, mode: &str, output: &Path, size: &str, verbose: bool) -> Result<()> {
    let case: Case = serde_json::from_reader(File::open(file)?)?;
    ensure!(!case.steps.is_empty(), "Empty case");
    let name = format!("{}-{mode}", file.file_stem().unwrap().to_string_lossy());
    #[cfg(target_os = "macos")]
    if case.requires_liquid_glass && !mocubie_desktop::gui_test_glass_available() {
        println!("Skipped {name} (requires macOS 26+ with Reduce transparency off)");
        return Ok(());
    }
    let directory = output.join(&name);
    fs::create_dir(&directory)?;
    let log = File::create_new(directory.join("driver.jsonl"))?;
    let host =
        env::current_exe()?.with_file_name(format!("mocubie-gui-test{}", env::consts::EXE_SUFFIX));
    let mut cmd = Command::new(host);
    cmd.current_dir(&directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .env("MOCUBIE_HOME", directory.join("home"))
        .env("GPUI_KIT_DRIVER", "stdin")
        .env("GPUI_KIT_DRIVER_SIZE", size)
        .env("UV_OFFLINE", "1")
        .env("UV_PYTHON_DOWNLOADS", "never")
        .env("npm_config_offline", "true")
        .arg(mode.to_ascii_lowercase());
    for (enabled, flag) in [
        (case.sample_package, "--sample-package"),
        (case.sample_history, "--sample-history"),
        (case.sample_inputs, "--sample-inputs"),
        #[cfg(target_os = "macos")]
        (case.sample_reload, "--sample-reload"),
    ] {
        if enabled {
            cmd.arg(flag);
        }
    }
    if let Some(fixture) = case.fixture {
        cmd.arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures")
                .join(fixture),
        );
        cmd.args(case.app);
    }
    println!("Running {name}");
    let mut child = cmd.spawn()?;
    let output = child.stdout.take().unwrap();
    let (sender, replies) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut driver = Driver {
        directory: &directory,
        input: child.stdin.take().unwrap(),
        replies,
        log,
        verbose,
    };
    let result = case.steps.iter().try_for_each(|step| driver.step(step));
    if result.is_err() {
        let _ = driver.send("screenshot failure.png");
    }
    // EOF requests a clean GPUI shutdown, including after assertion failures.
    drop(driver);
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait()?.is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    if child.try_wait()?.is_none() {
        child.kill()?;
    }
    let status = child.wait()?;
    result?;
    ensure!(status.success(), "{name} exited with {status}");
    println!("Passed {name}");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        args.len() == 5,
        "Use scripts/Test-MocubieUI.sh or scripts/Test-MocubieUI.ps1"
    );
    let modes: &[_] = match args[1].to_ascii_lowercase().as_str() {
        "both" => &["Light", "Dark"],
        "light" => &["Light"],
        "dark" => &["Dark"],
        _ => bail!("Expected Light, Dark or Both"),
    };
    let width: usize = args[2].parse()?;
    let height: usize = args[3].parse()?;
    ensure!(
        (560..=4096).contains(&width) && (440..=4096).contains(&height),
        "Invalid window size"
    );
    let size = format!("{width}x{height}");
    let suite = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut cases = Vec::new();
    let shared = suite.join("cases");
    let platform = shared.join(env::consts::OS);
    for dir in [Some(shared), platform.is_dir().then_some(platform)]
        .into_iter()
        .flatten()
    {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && (args[0].eq_ignore_ascii_case("all")
                    || path
                        .file_stem()
                        .unwrap()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&args[0]))
            {
                cases.push(path);
            }
        }
    }
    ensure!(!cases.is_empty(), "No GUI case '{}'", args[0]);
    cases.sort();
    let id = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let output = suite
        .ancestors()
        .nth(2)
        .unwrap()
        .join(format!("target/gui-tests/run-{id}"));
    fs::create_dir(&output)?;
    println!("GUI artifacts in {}", output.display());
    for file in cases {
        for mode in modes {
            run(&file, mode, &output, &size, args[4] == "1")
                .with_context(|| file.display().to_string())?;
        }
    }
    Ok(())
}
