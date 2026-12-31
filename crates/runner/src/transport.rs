//! The host receives its context on stdin. A separate, authenticated local
//! stream keeps arbitrary binary stdout/stderr and inherited pipes out of the
//! event protocol. No credentials appear in command arguments or log files.

use crate::{Invocation, endpoint::Listener, redact, tree::Tree};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::Command,
    sync::{
        atomic::Ordering,
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

type Sender = SyncSender<Result<Value>>;

// Windows native libraries sometimes write UTF-16LE directly to a pipe
// otherwise carrying UTF-8. Decode before checking configured secrets.
fn diagnostic_text(line: &[u8]) -> String {
    let bytes = line.strip_suffix(b"\n").unwrap_or(line);
    let text = if bytes.contains(&0) {
        let bytes = bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes);
        let (pairs, rest) = bytes.as_chunks::<2>();
        if !rest.is_empty() || !pairs.iter().any(|pair| pair[1] == 0) {
            return "[binary diagnostic omitted]".into();
        }
        let units = pairs.iter().copied().map(u16::from_le_bytes);
        let Ok(text) = char::decode_utf16(units).collect::<Result<String, _>>() else {
            return "[binary diagnostic omitted]".into();
        };
        if text.contains('\0') {
            return "[binary diagnostic omitted]".into();
        }
        text
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    // Strip terminal control sequences in one pass.
    let mut rest = text.trim_end_matches('\r');
    let mut clean = String::with_capacity(rest.len());
    while let Some((head, tail)) = rest.split_once("\x1b[") {
        clean.push_str(head);
        let Some(end) = tail.find(|c: char| ('@'..='~').contains(&c)) else {
            return clean;
        };
        rest = &tail[end + 1..];
    }
    clean.push_str(rest);
    clean
}

fn diagnostics(stream: impl Read + Send + 'static, level: &'static str, tx: Sender) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        let mut wide_newline = false;
        loop {
            // Native tools may write binary data without line breaks. Do not
            // let a diagnostic stream consume unbounded memory or split secrets.
            const LIMIT: u64 = 64 * 1024;
            line.clear();
            let length = match reader.by_ref().take(LIMIT).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(length) => length,
            };
            let event = if length == LIMIT as usize && !line.ends_with(b"\n") {
                let _ = reader.skip_until(b'\n');
                json!({"type":"log","level":"warning","message":"Skipped diagnostic line over 64 KiB"})
            } else {
                let bytes = if wide_newline {
                    line.strip_prefix(&[0]).unwrap_or(&line)
                } else {
                    &line
                };
                if bytes.is_empty() {
                    continue;
                }
                wide_newline = bytes.contains(&0) && bytes.ends_with(b"\n");
                json!({"type":"log", "level":level, "message":diagnostic_text(bytes)})
            };
            if tx.send(Ok(event)).is_err() {
                break;
            }
        }
    });
}

fn receive(stream: impl Read, token: &str, tx: &Sender) -> Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.by_ref().take(64).read_line(&mut line)?;
    ensure!(line.trim_end() == token, "Invalid host handshake");
    let mut last = 0;
    for event in reader.lines() {
        let mut event: Value = serde_json::from_str(&event?)?;
        let seq = event
            .as_object_mut()
            .and_then(|map| map.remove("seq"))
            .and_then(|seq| seq.as_u64())
            .filter(|seq| *seq != 0)
            .context("Invalid host event sequence")?;
        if seq <= last {
            continue;
        }
        ensure!(seq == last + 1, "Missing host event");
        last = seq;
        if tx.send(Ok(event)).is_err() {
            break;
        }
    }
    Ok(())
}

fn command(call: &Invocation<'_>, package: &Path) -> Command {
    let mut command = Command::new(call.interpreter);
    command
        .current_dir(package)
        .envs(call.environment.iter().map(|(name, value)| (name, value)));
    if call
        .entry
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("py"))
    {
        command.args([
            "-I",
            "-B",
            "-u",
            "-X",
            "utf8",
            "-c",
            include_str!("../hosts/python.py"),
        ]);
    } else {
        command.env_remove("NODE_PATH").env_remove("NODE_OPTIONS");
        command.args([
            "--no-global-search-paths",
            "--input-type=module",
            "--eval",
            include_str!("../hosts/node.mjs"),
        ]);
    }
    command
}

pub(crate) enum Completion {
    Return(Value),
    Skipped(String),
    Failure(Value),
    Cancelled,
}

pub(crate) fn invoke(
    call: &Invocation<'_>,
    helper: bool,
    batch: Option<&crate::batch::Batch>,
    deadline: Option<Instant>,
    handle: &mut dyn FnMut(Value) -> Result<Option<Value>>,
) -> Result<Completion> {
    let expired = || deadline.is_some_and(|end| Instant::now() >= end);
    if call.cancel.load(Ordering::Acquire) {
        return Ok(Completion::Cancelled);
    }
    let listener = Listener::new()?;
    let token = Uuid::new_v4().to_string();
    let package = Path::new(
        call.ctx["paths"]["package"]
            .as_str()
            .context("Missing package path")?,
    );
    let cancel = Path::new(
        call.ctx["paths"]["temp"]
            .as_str()
            .context("Missing temp path")?,
    )
    .join(format!("cancel-{}", Uuid::new_v4()));
    let mut ctx = call.ctx.clone();
    if let Some(values) = ctx.as_object_mut() {
        values.remove("retryItems");
    }
    let spec = batch.map(crate::batch::Batch::request);
    if let Some(input) = spec.as_ref().and_then(|s| s["input"].as_str()) {
        // Avoid cloning the entire explicit file list on every call to main.
        ctx["inputs"]
            .as_object_mut()
            .context("Missing inputs")?
            .remove(input);
    }
    let mut snapshot = serde_json::to_vec(&json!({
        "endpoint":listener.endpoint, "token":token,
        "helper":helper, "batch":spec,
        "cancel":cancel, "entry":call.entry, "ctx":ctx, "modules":call.node_modules,
        "localDependencies":call.local_dependencies,
    }))?;

    let mut tree =
        Tree::spawn(&mut command(call, package)).context("Cannot start language host")?;
    let (tx, rx) = mpsc::sync_channel(64);
    diagnostics(tree.child.stdout.take().unwrap(), "info", tx.clone());
    diagnostics(tree.child.stderr.take().unwrap(), "warning", tx.clone());
    let mut stdin = tree.child.stdin.take().unwrap();
    // The adapter reads one JSON line for the initial snapshot, then the
    // post-setup plan and (for stop-on-error) validation acknowledgements.
    // Keep potentially large writes off the cancellation loop.
    snapshot.push(b'\n');
    let (reply, response) = mpsc::channel::<Vec<u8>>();
    let reply = batch.map(|_| reply);
    let respond = |value: &Value| -> Result<()> {
        let mut bytes = serde_json::to_vec(value)?;
        bytes.push(b'\n');
        reply
            .as_ref()
            .context("Unexpected batch response")?
            .send(bytes)
            .context("Cannot deliver batch response")
    };
    let mut planned = false;
    let writer = tx.clone();
    thread::spawn(move || {
        if let Err(error) = stdin.write_all(&snapshot) {
            let _ = writer.send(Err(error.into()));
            return;
        }
        drop(writer);
        while let Ok(bytes) = response.recv() {
            if stdin.write_all(&bytes).is_err() {
                break;
            }
        }
    });

    let mut waiting = Some((listener, token, tx));
    let mut cancelling = None;
    let mut result = None;
    let mut exit = None;
    let mut drained = false;
    let mut next_check = Instant::now();
    loop {
        if call.cancelled(&mut next_check) {
            let since = cancelling.get_or_insert_with(|| {
                let _ = fs::File::create_new(&cancel);
                Instant::now()
            });
            if since.elapsed() >= Duration::from_millis(800) {
                return Ok(Completion::Cancelled);
            }
        } else if exit.is_none() && expired() {
            return Ok(Completion::Failure(crate::timeout_error()));
        }

        if exit.is_none() {
            exit = tree.child.try_wait()?;
            // Stop descendants that inherited a diagnostic pipe before draining it.
            if exit.is_some() {
                tree.stop();
            }
        }
        if let Some((listener, token, tx)) = waiting.take() {
            match listener.accept() {
                Ok(stream) => {
                    thread::spawn(move || {
                        if let Err(error) = receive(stream, &token, &tx) {
                            let _ = tx.send(Err(error));
                        }
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if exit.is_none() {
                        waiting = Some((listener, token, tx));
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        if drained {
            if let Some(exit) = exit {
                if cancelling.is_some() {
                    return Ok(Completion::Cancelled);
                }
                ensure!(exit.success(), "Application process exited with {exit}");
                return result.context("Language host exited without a result");
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        match rx.recv_timeout(Duration::from_millis(10)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => drained = true,
            Ok(event) => {
                let mut event = event?;
                if event["type"] == "selection" {
                    ensure!(!planned && result.is_none(), "Unexpected batch selection");
                    planned = true;
                    let batch = batch.context("Unexpected batch selection")?;
                    let interrupted = || call.cancelled(&mut next_check) || expired();
                    let plan = batch.plan(&event["indices"], interrupted).unwrap_or_else(|e| {
                        json!({"error":{"code":"invalid_selection","message":format!("{e:#}")}})
                    });
                    respond(&plan)?;
                    continue;
                }
                redact(&mut event, call.secrets);
                match event["type"].as_str() {
                    Some("log") => {
                        handle(event)?;
                    }
                    _ if result.is_some() => bail!("Event after terminal host message"),
                    Some("return") => result = Some(Completion::Return(event["value"].take())),
                    Some("skip") => {
                        ensure!(!helper && batch.is_none(), "Unexpected run-level skip");
                        let message = event["message"].as_str().context("Invalid skip message")?;
                        result = Some(Completion::Skipped(message.to_owned()));
                    }
                    Some("error") => {
                        let error = event["value"].take();
                        ensure!(
                            ["code", "message"]
                                .iter()
                                .all(|key| error[*key].as_str().is_some_and(|s| !s.is_empty())),
                            "Invalid application error"
                        );
                        result = Some(Completion::Failure(error));
                    }
                    _ => {
                        if let Some(reply) = handle(event)? {
                            respond(&reply)?;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_unicode_diagnostics_are_decoded_before_secret_redaction() {
        let (tx, rx) = mpsc::sync_channel(8);
        let bytes: Vec<_> = "\x1b[93mkey hidden\x1b[m\r\nsecond\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .chain(b"utf8\n".iter().copied())
            .collect();
        diagnostics(std::io::Cursor::new(bytes), "warning", tx);
        let mut messages = Vec::new();
        for event in rx {
            let mut event = event.unwrap();
            redact(&mut event, &["hidden".into()]);
            messages.push(event["message"].clone());
        }
        assert_eq!(
            messages,
            vec![json!("key [redacted]"), json!("second"), json!("utf8")]
        );
        assert_eq!(diagnostic_text(b"\0\0\0"), "[binary diagnostic omitted]");
    }

    #[test]
    fn replay_does_not_repeat_append_and_missing_events_fail() {
        let messages = b"test\n{\"seq\":1,\"type\":\"append\"}\n{\"seq\":1,\"type\":\"append\"}\n{\"seq\":3,\"type\":\"append\"}\n";
        let (tx, rx) = mpsc::sync_channel(8);
        assert!(receive(messages.as_slice(), "test", &tx).is_err());
        assert_eq!(rx.try_iter().count(), 1);
        assert!(receive(messages.as_slice(), "other", &tx).is_err());
    }
}
