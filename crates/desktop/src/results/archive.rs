//! A read-only snapshot. Reading and parsing the capped tail never blocks the UI.
use super::*;

pub(crate) fn open(store: Store, run_id: String, name: &str, w: &mut Window, cx: &mut App) {
    let title = format!("{} · {name}", t("Run log"));
    let view = cx.new(|cx: &mut Context<Archive>| {
        let mut controls = Console::new(w, cx);
        controls.follow = false;
        cx.spawn(async move |weak, cx| {
            let result =
                smol::unblock(move || store.read_run_log(&run_id).map(|body| parse(&body))).await;
            let _ = weak.update(cx, |s, cx| {
                s.loading = false;
                match result {
                    Ok(logs) => s.logs = logs,
                    Err(e) => s.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        Archive {
            controls,
            logs: Logs::default(),
            loading: true,
            error: None,
        }
    });
    let width = (w.bounds().size.width - px(48.)).min(px(940.));
    let height = (w.bounds().size.height - px(200.)).min(px(640.));
    drop(dialog::prompt(&title, "").choose(
        w,
        cx,
        t("Close"),
        move |dialog, footer, _: &dialog::Reply<()>, _| {
            dialog
                .w(width)
                .child(div().w_full().min_w_0().h(height).child(view.clone()))
                .footer(footer)
        },
    ));
}

struct Archive {
    controls: Console,
    logs: Logs,
    loading: bool,
    error: Option<String>,
}

impl ConsoleHost for Archive {
    const LIVE: bool = false;

    fn logs(&self) -> &Logs {
        &self.logs
    }

    fn console_parts(&mut self) -> (&mut Console, &mut Logs) {
        (&mut self.controls, &mut self.logs)
    }
}

impl Render for Archive {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().size_full().items_center().justify_center().gap_2();
        if self.loading {
            return body.child(component::spinner::Spinner::new());
        }
        if let Some(error) = &self.error {
            return body
                .child(icon(Glyph::ScrollText).size(px(28.)).text_color(cx.theme().muted_foreground))
                .child(ui::one_line("read-run-log", t("Run log unavailable").into(), error.clone(), cx))
                .child(note(t("Logging may have been off, or this file may have expired or been cleared."), cx).text_center());
        }
        if self.logs.rows.is_empty() {
            return body.child(note(t("No log entries for this run."), cx));
        }
        self.logs.console(&self.controls, w, cx)
    }
}

fn parse(body: &str) -> Logs {
    let zone = jiff::tz::TimeZone::system();
    let mut logs = Logs::default();
    let mut lines = body.lines().peekable();
    if lines.next_if_eq(&"... [truncated]").is_some() {
        logs.truncated = true;
    }
    for line in lines {
        if let Some((stamp, record)) = line.split_once(" [")
            && stamp.ends_with('Z')
            && stamp.contains('T')
            && stamp.len() <= 32
            && let Some((level, message)) = record.split_once("] ")
            && matches!(level, "debug" | "info" | "warning" | "error")
        {
            let local = stamp
                .parse::<jiff::Timestamp>()
                .map(|ts| {
                    ts.to_zoned_datetime(zone.clone())
                        .strftime("%H:%M:%S%.3f")
                        .to_string()
                })
                .unwrap_or_else(|_| stamp.to_owned());
            logs.push_record(Some((stamp, &local)), level, message);
        } else {
            // Keep malformed records visible.
            logs.push("info", line);
        }
    }
    logs
}

#[cfg(test)]
mod tests {
    use super::{Store, parse, save_log};
    use std::fs;

    #[test]
    fn history_reads_rotated_segments_and_export_survives_log_cleanup() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("mocubie-archive-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root)?;
        let store = Store::new(&root)?;
        let runs = store.log_dir().join("runs");
        let day = runs.join("2026-12-28");
        fs::create_dir_all(&day)?;
        let id = uuid::Uuid::new_v4().to_string();
        let first = "2026-12-28T09:59:59.123Z [warning] Retry";
        let last = "2026-12-28T10:00:00.000Z [error] Retry exhausted";
        fs::write(day.join(format!("{id}.1.log")), format!("{first}\n"))?;
        fs::write(day.join(format!("{id}.log")), format!("{last}\n"))?;
        let logs = parse(&store.read_run_log(&id)?);
        assert_eq!(logs.filtered_text("", "retry"), format!("{first}\n{last}"));
        assert_eq!(logs.filtered_text("warning", "t09:59"), first);
        let export = root.join("selected.log");
        save_log(&export, &logs.filtered_text("error", "retry"))?;
        assert_eq!(store.clear_logs()?.files, 0);
        assert!(store.read_run_log(&id).is_err());
        assert_eq!(fs::read_to_string(&export)?, last);
        fs::remove_file(export)?;
        for path in [day, runs, store.log_dir(), root] {
            if path.exists() {
                fs::remove_dir(path)?;
            }
        }
        Ok(())
    }

    #[test]
    fn archive_preserves_utc_timestamps_and_filters_only_on_the_record_level() {
        let line = "2026-12-28T10:00:00.123Z [warning] Retry [error] later";
        let logs = parse(&format!(
            "truncated\r\n{line}\r\n2026-12-28T10:00:00.456Z [error] Bad path\n"
        ));
        assert_eq!(logs.rows.len(), 3);
        assert_eq!(logs.rows[0].message, "truncated");
        assert_eq!(logs.rows[1].text(), line);
        let local = logs.rows[1].local_time.as_deref().unwrap();
        assert!(local.ends_with(".123") && local.len() == 12, "{local}");
        assert_eq!(logs.matching("warning", local).len(), 1);
        assert_eq!(logs.matching("warning", "retry").row(0), 1);
        assert_eq!(logs.matching("error", "retry").len(), 0);
        assert_eq!(logs.matching("error", "10:00").row(0), 2);
    }

    #[test]
    fn archive_caps_the_view_even_for_unexpected_input() {
        let logs = parse(&"2026-12-28T10:00:00.000Z [debug] Empty\n".repeat(10_002));
        assert_eq!(logs.rows.len(), 10_000);
        assert_eq!(logs.omitted, 2);
        let tail = parse(&format!("... [truncated]\n{}", "one line\n".repeat(10_000)));
        assert!(tail.truncated);
        assert_eq!(tail.omitted, 0);
        assert_eq!(tail.rows.len(), 10_000);
        assert_eq!(parse("").rows.len(), 0);
    }
}
