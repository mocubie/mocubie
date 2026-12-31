//! Disk log preferences are independent of run history and the live console.
use super::*;
use mocubie_core::diagnostics::{LogSettings, LogUsage};

pub(super) const TAB: usize = 4;
const LEVELS: [&str; 5] = ["debug", "info", "warning", "error", "off"];

pub(super) struct Logging {
    saved: LogSettings,
    level: String,
    level_open: bool,
    fields: [Entity<InputState>; 4],
    usage: Option<LogUsage>,
    busy: bool,
    feedback: Option<Result<&'static str, String>>,
}

enum Action {
    Scan,
    Save(LogSettings),
    Clear,
}

impl Logging {
    pub(super) fn new(store: &Store, w: &mut Window, cx: &mut Context<Settings>) -> Self {
        let saved = store.log_settings();
        let values = [
            saved.host_days,
            saved.run_days,
            saved.operation_days,
            saved.max_mib,
        ];
        let fields = values.map(|value| {
            let input = cx.new(|cx| InputState::new(w, cx).default_value(value.to_string()));
            cx.subscribe(&input, |s, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    s.logging.feedback = None;
                    cx.notify();
                }
            })
            .detach();
            input
        });
        Self {
            level: saved.level.clone(),
            saved,
            level_open: false,
            fields,
            usage: None,
            busy: false,
            feedback: None,
        }
    }

    pub(super) fn status(&self) -> Option<(String, bool)> {
        self.feedback.as_ref().map(|message| match message {
            Ok(key) => (t(key).to_owned(), false),
            Err(error) => (error.clone(), true),
        })
    }

    fn level_selector(&self, cx: &mut Context<Settings>) -> impl IntoElement + use<> {
        let selected = self.level.clone();
        let label = t(&self.level).to_owned();
        let weak = cx.weak_entity();
        let width = px(144.);
        Button::new("log-level")
            .accessibility_label(format!("{} · {label}", t("Log level")))
            .disabled(self.busy)
            .h(ui::CONTROL_HEIGHT)
            .w(width)
            .bg(cx.theme().background)
            .border_color(cx.theme().input)
            .rounded(ui::CONTROL_RADIUS)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(ui::dropdown_arrow(self.level_open, cx)),
            )
            .dropdown_menu(move |mut menu, _, cx| {
                menu = menu.min_w(width);
                for level in LEVELS {
                    let weak = weak.clone();
                    menu = menu.item(ui::menu_option(t(level), selected == level, cx).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |s, cx| {
                                s.logging.level = level.into();
                                s.logging.feedback = None;
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
            .on_open_change(cx.listener(|s, open, _, cx| {
                s.logging.level_open = *open;
                cx.notify();
            }))
    }
}

fn number(value: &str, capacity: bool) -> Option<u32> {
    let n = value.trim().parse().ok()?;
    let range = if capacity { 16..=4096 } else { 1..=365 };
    range.contains(&n).then_some(n)
}

impl Settings {
    pub(super) fn scan_logs(&mut self, cx: &mut Context<Self>) {
        self.update_logs(Action::Scan, cx);
    }

    fn update_logs(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.logging.busy {
            return;
        }
        self.logging.busy = true;
        self.logging.feedback = None;
        cx.notify();
        let store = self.store.clone();
        cx.spawn(async move |weak, cx| {
            let (saved, notice, result) = smol::unblock(move || match action {
                Action::Scan => (None, None, store.log_usage()),
                Action::Clear => (None, Some("Unused logs cleared"), store.clear_logs()),
                Action::Save(settings) => match store.set_log_settings(&settings) {
                    Ok(()) => (Some(settings), Some("Settings saved"), store.log_usage()),
                    Err(e) => (None, None, Err(e)),
                },
            })
            .await;
            let _ = weak.update(cx, |s, cx| {
                let logs = &mut s.logging;
                logs.busy = false;
                if let Some(saved) = saved {
                    logs.saved = saved;
                }
                match result {
                    Ok(usage) => {
                        logs.usage = Some(usage);
                        logs.feedback = notice.map(Ok);
                    }
                    Err(e) => logs.feedback = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_clear_logs(&self, w: &mut Window, cx: &mut Context<Self>) {
        let answer = dialog::prompt(
            t("Clear log files?"),
            t("This permanently deletes saved logs. Files in use, run history and your outputs will be kept."),
        )
        .confirm(w, cx, t("Clear logs"), dialog::Danger);
        cx.spawn(async move |weak, cx| {
            if answer.await {
                let _ = weak.update(cx, |s, cx| s.update_logs(Action::Clear, cx));
            }
        })
        .detach();
    }

    fn open_log_folder(&self, cx: &mut Context<Self>) {
        let dir = self.store.log_dir();
        cx.spawn(async move |weak, cx| {
            let result = smol::unblock(move || std::fs::create_dir_all(&dir).map(|_| dir)).await;
            let _ = weak.update(cx, |s, cx| match result {
                Ok(path) => cx.open_with_system(&path),
                Err(e) => {
                    s.logging.feedback = Some(Err(e.to_string()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn logging_page(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let logs = &self.logging;
        let mut rows =
            vec![setting(Glyph::ListFilter, t("Log level"), cx).child(logs.level_selector(cx))];
        let mut values = [None; 4];
        for (i, (glyph, label)) in [
            (Glyph::Monitor, "Host and crash logs"),
            (Glyph::SquareTerminal, "Run logs"),
            (Glyph::Boxes, "Operation logs"),
            (Glyph::HardDrive, "Total size limit"),
        ]
        .into_iter()
        .enumerate()
        {
            let input = &logs.fields[i];
            let capacity = i == 3;
            values[i] = number(&input.read(cx).value(), capacity);
            let invalid = values[i].is_none();
            let range = if capacity {
                "16–4096 MiB"
            } else {
                t("1–365 days")
            };
            rows.push(
                setting(glyph, t(label), cx)
                    .child(note(range, cx).when(invalid, |v| v.text_color(cx.theme().danger)))
                    .child(
                        div().w(px(80.)).flex_shrink_0().child(
                            input_field(input, w, cx)
                                .aria_label(format!("{} · {range}", t(label)))
                                .disabled(logs.busy)
                                .when(invalid, |v| v.border_color(cx.theme().danger)),
                        ),
                    ),
            );
        }
        let draft = match values {
            [
                Some(host_days),
                Some(run_days),
                Some(operation_days),
                Some(max_mib),
            ] => Some(LogSettings {
                level: logs.level.clone(),
                host_days,
                run_days,
                operation_days,
                max_mib,
            }),
            _ => None,
        };
        let save = button("save-logs", Glyph::Save, t("Save settings"))
            .primary()
            .disabled(logs.busy || draft.as_ref().is_none_or(|value| value == &logs.saved))
            .on_click(cx.listener(move |s, _, _, cx| {
                if let Some(settings) = draft.clone() {
                    s.update_logs(Action::Save(settings), cx);
                }
            }));
        let usage = logs.usage.map_or_else(
            || "—".to_owned(),
            |value| {
                format!(
                    "{} · {} {}",
                    ui::bytes(Some(value.bytes)),
                    value.files,
                    t(if value.files == 1 { "file" } else { "files" })
                )
            },
        );
        let actions = h_flex()
            .gap_1()
            .flex_shrink_0()
            .child(
                task_action("refresh-logs", Glyph::RefreshCw, t("Refresh"))
                    .disabled(logs.busy)
                    .on_click(cx.listener(|s, _, _, cx| s.scan_logs(cx))),
            )
            .child(
                task_action("open-logs", Glyph::FolderOpen, t("Open log folder"))
                    .on_click(cx.listener(|s, _, _, cx| s.open_log_folder(cx))),
            )
            .child(
                task_action("clear-logs", Glyph::BrushCleaning, t("Clear logs"))
                    .disabled(logs.busy || logs.usage.is_some_and(|usage| usage.files == 0))
                    .on_click(cx.listener(|s, _, w, cx| s.confirm_clear_logs(w, cx))),
            );
        let usage_row = h_flex()
            .gap_3()
            .child(icon(Glyph::Archive).text_color(cx.theme().muted_foreground))
            .child(
                v_flex()
                    .gap_1()
                    .flex_1()
                    .min_w_0()
                    .child(t("Log files"))
                    .child(note(usage, cx)),
            )
            .when(logs.busy, |v| {
                v.child(component::spinner::Spinner::new().small())
            })
            .child(actions);
        v_flex()
            .min_w_0()
            .flex_shrink_0()
            .gap_4()
            .child(settings_group([usage_row], cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(heading(t("Logging and retention")).text_size(px(14.)))
                    .child(note(t("The level applies to saved logs immediately for the host and from the next run or operation. The live console is unaffected."), cx)),
            )
            .child(settings_group(rows, cx))
            .child(
                h_flex()
                    .gap_3()
                    .child(note(t("Saving removes expired logs and the oldest files over the limit. Files in use are kept."), cx).flex_1().min_w_0())
                    .child(save),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::number;

    #[test]
    fn log_retention_and_capacity_have_distinct_limits() {
        for (is_capacity, low, high) in [(false, 1, 365), (true, 16, 4096)] {
            assert_eq!(number(&low.to_string(), is_capacity), Some(low));
            assert_eq!(number(&high.to_string(), is_capacity), Some(high));
            assert_eq!(number(&(low - 1).to_string(), is_capacity), None);
            assert_eq!(number(&(high + 1).to_string(), is_capacity), None);
            for invalid in ["", "0", "1.5", "-1", "abc", "99999999999"] {
                assert_eq!(number(invalid, is_capacity), None);
            }
        }
    }
}
