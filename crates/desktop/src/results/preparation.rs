//! The same searchable live console as app runs, scoped to a single
//! environment preparation. The installer never waits for the UI thread.
use super::*;
use std::sync::mpsc::{Receiver, TryRecvError};

#[derive(Default)]
pub(crate) struct PreparationConsole {
    controls: Option<Console>,
    logs: Logs,
}

impl PreparationConsole {
    pub(crate) fn new(lines: Receiver<String>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |weak, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(100)).await;
                let mut batch = Vec::new();
                let mut done = false;
                while batch.len() < 1024 {
                    match lines.try_recv() {
                        Ok(line) => batch.push(line),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            done = true;
                            break;
                        }
                    }
                }
                if !batch.is_empty()
                    && weak
                        .update(cx, |s, cx| {
                            for line in batch {
                                let lower = line.to_ascii_lowercase();
                                let level = if lower.contains("failed")
                                    || lower.contains("error:")
                                    || lower.starts_with("npm error")
                                {
                                    "error"
                                } else if lower.contains("warning") || lower.starts_with("npm warn")
                                {
                                    "warning"
                                } else {
                                    "info"
                                };
                                s.logs.push(level, &line);
                            }
                            cx.notify();
                        })
                        .is_err()
                {
                    break;
                }
                if done {
                    break;
                }
            }
        })
        .detach();
        Self::default()
    }
}

impl ConsoleHost for PreparationConsole {
    const LIVE: bool = true;

    fn logs(&self) -> &Logs {
        &self.logs
    }

    fn console_parts(&mut self) -> (&mut Console, &mut Logs) {
        (
            self.controls.as_mut().expect("console rendered"),
            &mut self.logs,
        )
    }
}

impl Render for PreparationConsole {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls = self.controls.get_or_insert_with(|| Console::new(w, cx));
        self.logs.console(controls, w, cx)
    }
}
