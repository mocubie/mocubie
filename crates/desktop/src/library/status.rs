//! Feedback belongs to the operation's package, even as selection changes.
use super::*;
use crate::results::preparation::PreparationConsole;

pub(super) struct EnvironmentLog {
    pub owner: String,
    open: bool,
    console: Entity<PreparationConsole>,
}

impl EnvironmentLog {
    pub(super) fn new(
        owner: String,
        lines: std::sync::mpsc::Receiver<String>,
        cx: &mut App,
    ) -> Self {
        Self {
            owner,
            open: false,
            console: cx.new(|cx| PreparationConsole::new(lines, cx)),
        }
    }
}

fn summary(message: &str) -> String {
    let lines = message.lines().map(str::trim).filter(|s| !s.is_empty());
    let reason = lines
        .clone()
        .find_map(|line| line.split_once(['×', '✖']).map(|(_, reason)| reason.trim()))
        .or_else(|| {
            lines
                .clone()
                .find(|line| line.starts_with("Caused by:") || line.starts_with("error:"))
        })
        .or_else(|| lines.into_iter().next())
        .unwrap_or_default();
    reason
        .trim_start_matches(['×', '✖', ' '])
        .chars()
        .take(180)
        .collect()
}

impl Library {
    pub(super) fn environment_log_panel(&self, key: &str, cx: &mut Context<Self>) -> Option<Div> {
        let log = self
            .environment_log
            .as_ref()
            .filter(|log| log.owner == key)?;
        let body = log.open.then(|| {
            div()
                .w_full()
                .min_w_0()
                .h(px(216.))
                .child(log.console.clone())
        });
        Some(
            ui::Disclosure::new(
                "environment-log",
                Glyph::ScrollText,
                t("Environment preparation log"),
                "",
            )
            .render(
                body,
                cx.listener(|s, _, _, cx| {
                    if let Some(log) = &mut s.environment_log {
                        log.open = !log.open;
                        cx.notify();
                    }
                }),
                cx,
            ),
        )
    }

    // A pending decision reserves its package without changing either the
    // sidebar subtitle or the contents of the environment panel.
    pub(super) fn package_activity(&self, key: &str) -> Option<&'static str> {
        if self.changing_package.as_deref() != Some(key) {
            return None;
        }
        self.activity.status().map(t)
    }

    pub(super) fn failure_status(&self, key: &str) -> Option<&'static str> {
        if self.failures.contains_key(key) {
            return Some(t(if self.pending.iter().any(|item| item.key == key) {
                "Environment preparation failed"
            } else {
                "Operation failed"
            }));
        }
        None
    }

    fn progress(&self, cx: &mut Context<Self>) -> Option<Div> {
        let message = self.activity.status()?;
        let label = self
            .preparation
            .as_ref()
            .filter(|task| self.activity != Activity::Verifying || task.cancelled())
            .map(ui::preparation_label)
            .unwrap_or_else(|| t(message).to_owned());
        Some(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(component::spinner::Spinner::new().small())
                .child(
                    ui::one_line("working", label.clone(), label, cx)
                        .flex_1()
                        .text_color(emphasis(cx)),
                )
                .when_some(self.preparation.as_ref(), |v, task| {
                    v.child(
                        button("cancel-install", Glyph::Square, t("Cancel"))
                            .disabled(
                                task.cancelled()
                                    || task.progress().phase
                                        == mocubie_core::PreparationPhase::Verifying,
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(task) = &s.preparation {
                                    task.cancel();
                                    cx.notify();
                                }
                            })),
                    )
                }),
        )
    }

    fn failure(
        &self,
        owner: Option<&str>,
        message: &str,
        retry: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let detail = message.to_string();
        let title = owner
            .and_then(|k| self.failure_status(k))
            .unwrap_or_else(|| t("Error"));
        let mut actions = h_flex()
            .gap_2()
            .flex_wrap()
            .min_w_0()
            .child(icon(Glyph::CircleAlert).text_color(cx.theme().danger))
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().danger)
                    .child(title),
            )
            .child(div().flex_1())
            .child(
                button("operation-details", Glyph::Info, t("Details")).on_click(move |_, _, cx| {
                    document::open(t("Details").into(), detail.clone(), cx)
                }),
            );
        let imported = owner.filter(|k| self.pending.iter().any(|p| p.key == *k));
        if let Some(key) = imported {
            let key = key.to_owned();
            actions = actions.child(
                button("retry-prepare", Glyph::RotateCcw, t("Retry"))
                    .primary()
                    .disabled(self.processing())
                    .on_click(cx.listener(move |s, _, w, cx| s.prepare_pending(&key, w, cx))),
            );
        } else if let Some(key) = owner.filter(|_| retry) {
            let key = key.to_owned();
            actions = actions.child(
                button("retry-install", Glyph::RotateCcw, t("Retry"))
                    .disabled(self.processing())
                    .on_click(cx.listener(move |s, _, w, cx| s.retry_install(&key, w, cx))),
            );
        }
        let owner = owner.map(str::to_owned);
        if imported.is_none() {
            actions = actions.child(
                packages::action("dismiss-error", Glyph::X, t("Dismiss"), cx).on_click(
                    cx.listener(move |s, _, _, cx| {
                        if let Some(key) = &owner {
                            s.failures.remove(key);
                        } else {
                            s.error = None;
                        }
                        cx.notify()
                    }),
                ),
            );
        }
        v_flex()
            .gap_1()
            .w_full()
            .min_w_0()
            .child(actions)
            .child(note(summary(message), cx).truncate())
    }

    pub(super) fn package_status(&self, key: &str, cx: &mut Context<Self>) -> Option<Div> {
        let status = if self.package_activity(key).is_some() {
            self.progress(cx)?
        } else {
            let (message, retry) = self.failures.get(key)?;
            self.failure(Some(key), message, retry.is_some(), cx)
        };
        Some(status.max_w(px(900.)).flex_shrink_0())
    }

    pub(super) fn checking_addition(&self) -> bool {
        self.changing_package.is_none()
            && matches!(self.activity, Activity::Inspecting | Activity::Importing)
    }

    pub(super) fn general_status(&self, cx: &mut Context<Self>) -> Option<Div> {
        let status =
            if self.processing() && self.changing_package.is_none() && !self.checking_addition() {
                self.progress(cx)?
            } else {
                self.failure(None, self.error.as_deref()?, false, cx)
            };
        Some(div().min_w_0().flex_shrink_0().px_4().pb_2().child(status))
    }
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn installer_logs_have_a_single_bounded_summary() {
        let log = "Installer failed (exit code: 1): Downloading numpy\n Downloading torch (2.3GiB)\n × Failed to download torch\nCaused by: timeout";
        assert_eq!(summary(log), "Failed to download torch");
        assert_eq!(
            summary("Installer failed: Downloading torch × Failed to download torch"),
            "Failed to download torch"
        );
        assert_eq!(summary(&"很长的日志".repeat(200)).chars().count(), 180);
    }
}
