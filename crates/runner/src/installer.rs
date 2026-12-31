//! Stream installer diagnostics without retaining an unbounded transcript.
use crate::tree::Tree;
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    process::Command,
    sync::mpsc::{self, SyncSender},
    thread,
    time::Duration,
};

fn drain(mut pipe: impl Read, tx: SyncSender<String>) {
    let mut buffer = [0; 4096];
    let mut line = Vec::new();
    loop {
        let n = match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for &byte in &buffer[..n] {
            if matches!(byte, b'\r' | b'\n') {
                if !line.is_empty()
                    && tx
                        .send(String::from_utf8_lossy(&line).into_owned())
                        .is_err()
                {
                    return;
                }
                line.clear();
            } else if line.len() < 4096 {
                line.push(byte);
            }
        }
    }
    if !line.is_empty() {
        let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
    }
}

/// Each installer owns its process tree. Drain both pipes concurrently and
/// poll even when a child is silent or has already closed both streams.
pub fn run_installer(
    command: &mut Command,
    cancelled: impl Fn() -> bool,
    mut on_line: impl FnMut(&str),
) -> Result<()> {
    ensure!(!cancelled(), "Preparation cancelled");
    let mut tree = Tree::spawn(command).context("Cannot start dependency installer")?;
    drop(tree.child.stdin.take());
    let (tx, rx) = mpsc::sync_channel(64);
    let stdout = tree.child.stdout.take().unwrap();
    let stderr = tree.child.stderr.take().unwrap();
    let second = tx.clone();
    thread::spawn(move || drain(stdout, tx));
    thread::spawn(move || drain(stderr, second));
    let mut tail = std::collections::VecDeque::new();
    let tick = Duration::from_millis(40);
    let mut status = None;
    loop {
        ensure!(!cancelled(), "Preparation cancelled");
        if status.is_none()
            && let Some(exit) = tree.child.try_wait()?
        {
            tree.stop();
            status = Some(exit);
        }
        match rx.recv_timeout(tick) {
            Ok(line) => {
                on_line(&line);
                if tail.len() == 12 {
                    tail.pop_front();
                }
                // Index and proxy URLs may carry credentials.
                let safe = line
                    .split_whitespace()
                    .map(|word| if word.contains("://") { "[URL]" } else { word })
                    .collect::<Vec<_>>()
                    .join(" ");
                tail.push_back(safe);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(exit) = status {
                    ensure!(
                        exit.success(),
                        "Installer failed ({exit}): {}",
                        tail.make_contiguous().join("\n")
                    );
                    return Ok(());
                }
                thread::sleep(tick);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_progress_while_the_child_is_still_running_and_stops_on_request() {
        let mut process = Command::new(std::env::current_exe().unwrap());
        process
            .args(["--exact", "installer::tests::silent_child", "--nocapture"])
            .env("MOCUBIE_TEST_INSTALLER", "1");
        let start = std::time::Instant::now();
        let observed = std::cell::Cell::new(false);
        let err = run_installer(
            &mut process,
            || observed.get() || start.elapsed() > Duration::from_secs(5),
            |line| {
                if line == "Downloading sample" {
                    observed.set(true);
                }
            },
        )
        .unwrap_err();
        assert!(observed.get(), "{err}");
        assert!(err.to_string().contains("cancelled"));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn silent_child() {
        if std::env::var_os("MOCUBIE_TEST_INSTALLER").is_some() {
            eprintln!("Downloading sample");
            std::thread::sleep(Duration::from_secs(10));
        }
    }

    #[test]
    fn handles_line_endings_partial_lines_and_oversized_diagnostics() {
        let (tx, rx) = mpsc::sync_channel(10);
        let data = format!("Downloading x\rDownloading y\r\n{}\nend", "x".repeat(10000));
        drain(data.as_bytes(), tx);
        let lines: Vec<_> = rx.iter().collect();
        assert_eq!(
            lines,
            ["Downloading x", "Downloading y", &"x".repeat(4096), "end"]
        );
    }
}
