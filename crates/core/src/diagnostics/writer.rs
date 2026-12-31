use super::{LogSettings, files, rank};
use crate::Store;
use regex::Regex;
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) fn sanitize(raw: &str) -> String {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?ix-u)
                \b(?:authorization|proxy-authorization|bearer|api[-_\x20]?key|x-api-key
                    |(?:access|refresh|id|auth)[-_\x20]?token|token|password|passwd
                    |secret|client_secret|cookie|set-cookie|credentials?|request[-_\x20]?body
                    |prompt)\b["']?\s*(?:[=:]|\s)
                |\b(?:inputs|params|settings|messages)\b["']?\s*(?:[=:]|[\[{])
                |\b(?:https?|socks5)://
                |(?:sk|ghp)[-_][a-z0-9_-]{8,}
            "#,
        )
        .unwrap()
    });
    let raw = raw.trim_end();
    // Drop the whole line, including quoted/multi-word credentials, request
    // bodies, URL query strings and URL userinfo.
    if PRIVATE.is_match(raw)
        || raw.starts_with(['{', '[']) && serde_json::from_str::<serde_json::Value>(raw).is_ok()
    {
        return "[redacted]".into();
    }
    raw.replace(['\r', '\n', '\0'], " ")
}

struct Line {
    at: jiff::Timestamp,
    level: &'static str,
    text: String,
    sync: bool,
}

// A per-entry allowance also bounds the number of tiny messages and the
// channel's internal queue nodes. Idle streams allocate no large buffer.
const BUDGET: usize = 8 * 1024 * 1024;
const RESULT_RESERVE: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Priority {
    Ordinary,
    Result,
    Terminal,
}

// Use a deadline from the first unsynced line. Neither a quiet period nor a
// continuous stream of messages should postpone the one-second sync.
#[derive(Default)]
struct SyncBatch {
    deadline: Option<Instant>,
    count: usize,
}

impl SyncBatch {
    fn due(&mut self, now: Instant, immediate: bool) -> bool {
        let deadline = self.deadline.get_or_insert(now + Duration::from_secs(1));
        self.count += 1;
        immediate || self.count >= 100 || now >= *deadline
    }

    fn flush(&mut self, stream: &files::Stream) {
        if self.count != 0 {
            let _ = stream.sync();
            *self = Self::default();
        }
    }
}
impl Line {
    fn cost(&self) -> usize {
        self.text.capacity() + 128
    }
}

pub(super) struct Writer {
    minimum: u8,
    ordinary_limit: usize,
    send: Option<mpsc::Sender<Line>>,
    queued: Arc<AtomicUsize>,
    worker: Option<JoinHandle<()>>,
    skipped: Cell<usize>,
}

impl Writer {
    pub fn start(store: &Store, category: &'static str, id: &str) -> Self {
        Self::new(
            store.log_dir(),
            store.anchor.clone(),
            store.log_settings(),
            category,
            id.into(),
        )
    }

    pub fn new(
        root: PathBuf,
        anchor: PathBuf,
        policy: LogSettings,
        category: &'static str,
        id: String,
    ) -> Self {
        let minimum = rank(&policy.level);
        let (send, receive) = mpsc::channel::<Line>();
        let queued = Arc::new(AtomicUsize::new(0));
        let pending = queued.clone();
        let worker = if minimum >= rank("off") {
            None
        } else {
            thread::Builder::new()
                .name("mocubie-log".into())
                .spawn(move || {
                    let host = category == "host";
                    let mut stream: Option<files::Stream> = None;
                    let mut batch = SyncBatch::default();
                    let mut written = 0;
                    if host {
                        files::maintain(&root, &anchor, false);
                    }
                    loop {
                        let item = if let Some(deadline) = batch.deadline {
                            match receive
                                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                            {
                                Ok(item) => item,
                                Err(mpsc::RecvTimeoutError::Timeout) => {
                                    batch.flush(stream.as_ref().unwrap());
                                    continue;
                                }
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        } else {
                            let Ok(item) = receive.recv() else { break };
                            item
                        };
                        pending.fetch_sub(item.cost(), Ordering::Relaxed);
                        let time = format!("{:.3}", item.at);
                        let day = &time[..10];
                        let line = format!("{time} [{}] {}\n", item.level, sanitize(&item.text));
                        let write = if host {
                            files::host(&root, day, &line)
                        } else {
                            if stream.is_none() {
                                stream = files::Stream::open(&root, category, &id, day).ok();
                            }
                            let Some(stream) = stream.as_mut() else { break };
                            stream.append(&line)
                        };
                        if write.is_err() {
                            // Host files reopen on every line. A transient
                            // failure must not disable logging until restart.
                            if host {
                                continue;
                            }
                            break;
                        }
                        written += line.len();
                        if category == "runs" && batch.due(Instant::now(), item.sync) {
                            batch.flush(stream.as_ref().unwrap());
                        }
                    }
                    if let Some(stream) = &stream {
                        batch.flush(stream);
                    }
                    drop(stream);
                    if written > 0 {
                        files::maintain(&root, &anchor, written >= 1024 * 1024);
                    }
                })
                .ok()
        };
        Self {
            minimum,
            ordinary_limit: if category == "runs" {
                BUDGET - RESULT_RESERVE
            } else {
                BUDGET
            },
            queued,
            send: worker.as_ref().map(|_| send),
            worker,
            skipped: Cell::default(),
        }
    }

    pub fn enabled(&self, level: &str) -> bool {
        self.send.is_some() && rank(level) >= self.minimum
    }

    pub fn line(&self, level: &str, message: impl AsRef<str>) {
        self.enqueue(level, message.as_ref(), Priority::Ordinary);
    }

    pub fn result(&self, level: &str, message: &str) -> bool {
        self.enqueue(level, message, Priority::Result)
    }

    pub fn terminal(&self, level: &str, message: &str) {
        self.enqueue(level, message, Priority::Terminal);
    }

    fn enqueue(&self, level: &str, raw: &str, priority: Priority) -> bool {
        let Some(tx) = &self.send else { return false };
        let Some(&level) = ["debug", "info", "warning", "error"].get(rank(level) as usize) else {
            return false;
        };
        if rank(level) < self.minimum {
            return false;
        }
        let text = if raw.len() > 65536 {
            "[oversized log entry omitted]".into()
        } else {
            raw.to_owned()
        };
        let item = Line {
            at: jiff::Timestamp::now(),
            level,
            text,
            sync: level == "error" || priority == Priority::Terminal,
        };
        // Reserve space for completed items and outputs. Only the bounded
        // final summary, error and status bypass the budget entirely.
        let cost = item.cost();
        let limit = match priority {
            Priority::Ordinary => self.ordinary_limit,
            Priority::Result => BUDGET,
            Priority::Terminal => usize::MAX,
        };
        if self.queued.load(Ordering::Relaxed) + cost > limit {
            self.skipped.set(self.skipped.get() + 1);
            return false;
        }
        self.queued.fetch_add(cost, Ordering::Relaxed);
        if tx.send(item).is_err() {
            self.queued.fetch_sub(cost, Ordering::Relaxed);
            return false;
        }
        true
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some(tx) = self.send.take() {
            if self.skipped.get() > 0 {
                let marker = Line {
                    at: jiff::Timestamp::now(),
                    level: "warning",
                    sync: true,
                    text: format!(
                        "{} entries omitted due to writer backlog",
                        self.skipped.get()
                    ),
                };
                self.queued.fetch_add(marker.cost(), Ordering::Relaxed);
                let _ = tx.send(marker);
            }
            drop(tx);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_is_due_at_one_second_or_one_hundred_lines_or_immediately() {
        let now = Instant::now();
        let mut batch = SyncBatch::default();
        for _ in 0..99 {
            assert!(!batch.due(now, false));
        }
        assert!(batch.due(now, false));
        let mut batch = SyncBatch::default();
        assert!(!batch.due(now, false));
        assert!(!batch.due(now + Duration::from_millis(850), false));
        assert!(batch.due(now + Duration::from_secs(1), false));
        assert!(SyncBatch::default().due(now, true));
    }

    #[test]
    fn ordinary_backlog_preserves_room_for_results_and_urgent_syncs() {
        let (send, receive) = mpsc::channel();
        let limit = BUDGET - RESULT_RESERVE;
        let writer = Writer {
            minimum: rank("info"),
            ordinary_limit: limit,
            send: Some(send),
            queued: Arc::new(AtomicUsize::new(limit)),
            worker: None,
            skipped: Cell::default(),
        };
        writer.line("info", "busy");
        assert!(receive.try_recv().is_err());
        assert!(writer.result("info", "item success"));
        assert!(!receive.try_recv().unwrap().sync);
        assert!(writer.result("error", "item failed"));
        assert!(receive.try_recv().unwrap().sync);
        writer.queued.store(BUDGET, Ordering::Relaxed);
        assert!(!writer.result("info", "full"));
        writer.terminal("warning", "cancelled");
        assert!(receive.try_recv().unwrap().sync);
    }
}
