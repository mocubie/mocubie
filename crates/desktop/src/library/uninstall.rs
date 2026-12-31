use super::*;
use component::radio::{Radio, RadioGroup};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Standard,
    Purge,
}

impl Mode {
    const CHOICES: [Self; 2] = [Self::Standard, Self::Purge];

    fn action(self) -> &'static str {
        match self {
            Self::Standard => t("Uninstall"),
            Self::Purge => t("Purge data"),
        }
    }

    fn option(self, selected: bool, cx: &App) -> Radio {
        let (label, description) = match self {
            Self::Standard => (
                t("Standard uninstall"),
                t(
                    "Remove the package and its environment. Keep settings, presets, models and app data.",
                ),
            ),
            Self::Purge => (
                t("Remove package and data"),
                t(
                    "Also permanently delete this package’s settings, credentials, presets, models, app data and run history.",
                ),
            ),
        };
        let destructive = self == Self::Purge && selected;
        let accent = if destructive {
            cx.theme().danger
        } else {
            cx.theme().ring
        };
        Radio::new(label)
            .accessibility_label(format!("{label}. {description}"))
            .w_full()
            .min_w_0()
            .p_3()
            .rounded(px(9.))
            .border_1()
            .border_color(if selected { accent } else { cx.theme().border })
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().list_hover))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .when(destructive, |v| v.text_color(accent))
                    .child(label),
            )
            .child(
                note(description, cx)
                    .whitespace_normal()
                    .line_height(relative(1.45)),
            )
    }
}

fn confirm(name: &str, w: &mut Window, cx: &mut App) -> impl Future<Output = Option<Mode>> + use<> {
    let title = t("Uninstall “{name}”?").replace("{name}", name);
    // Keep the selection local so reopening always defaults to retaining data.
    let selected = Rc::new(Cell::new(Mode::default()));
    dialog::prompt(&title, "").choose(w, cx, t("Cancel"), move |dialog, footer, reply, cx| {
        let mode = selected.get();
        let selection = selected.clone();
        let choices = RadioGroup::vertical("uninstall-mode")
            .flex_none()
            .gap_2()
            .selected_index(
                Mode::CHOICES
                    .iter()
                    .position(|candidate| *candidate == mode),
            )
            .children(Mode::CHOICES.map(|option| option.option(option == mode, cx)))
            .on_change(move |&index, w, _| {
                selection.set(Mode::CHOICES[index]);
                w.refresh();
            });
        let body = v_flex()
            .flex_shrink_0()
            .gap_3()
            .pt_1()
            .child(choices)
            .child(note(
                t("External folders and shared caches are kept. Move any outputs out of package storage before removing data."),
                cx,
            ));
        let confirm = reply
            .button(0, mode)
            .danger()
            .min_w(px(112.))
            .label(mode.action());
        dialog.w(px(540.)).child(body).footer(footer.child(confirm))
    })
}

impl Library {
    pub(super) fn remove(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let pkg = self.packages[i].clone();
        if pkg.development {
            self.revision += 1;
            match self.store.close_development(&pkg.root, pkg.id()) {
                Ok(()) => {
                    self.environment.remove(&pkg.root);
                    self.failures.remove(&pkg.key());
                    self.packages.remove(i);
                    self.selected = 0;
                    self.reset_selection();
                    self.error = None;
                }
                Err(error) => {
                    self.failures
                        .insert(pkg.key(), (format!("{error:#}"), None));
                }
            }
            cx.notify();
            return;
        }
        self.confirm_uninstall(
            pkg.id().to_owned(),
            display_text(&pkg.manifest["name"]),
            window,
            cx,
            move |mode, store| match mode {
                Mode::Standard => store.uninstall_checked(&pkg),
                Mode::Purge => store.purge_checked(&pkg),
            },
        );
    }

    pub(super) fn remove_unavailable(
        &mut self,
        pkg: UnavailablePackage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !pkg.can_uninstall() {
            return;
        }
        let id = pkg.id().to_owned();
        self.confirm_uninstall(id.clone(), id, window, cx, move |mode, store| match mode {
            Mode::Standard => store.uninstall_unavailable(&pkg),
            Mode::Purge => store.purge_unavailable(&pkg),
        });
    }

    fn confirm_uninstall(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl FnOnce(Mode, &Store) -> anyhow::Result<()> + Send + 'static,
    ) {
        if cx
            .global::<Desktop>()
            .sessions
            .iter()
            .filter_map(WeakEntity::upgrade)
            .any(|form| {
                let pkg = &form.read(cx).pkg;
                !pkg.development && pkg.id() == id
            })
        {
            self.failures.insert(
                id,
                (
                    t("Close this package’s windows and stop its tasks first.").into(),
                    None,
                ),
            );
            cx.notify();
            return;
        }
        let choice = confirm(&name, window, cx);
        let store = self.store.clone();
        self.changing_package = Some(id.clone());
        self.activity = Activity::Waiting;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let selected = choice.await;
            let result = if let Some(mode) = selected {
                if view
                    .update(cx, |s, cx| {
                        s.revision += 1;
                        s.failures.remove(&id);
                        s.error = None;
                        s.activity = match mode {
                            Mode::Standard => Activity::Uninstalling,
                            Mode::Purge => Activity::Purging,
                        };
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                smol::unblock(move || apply(mode, &store)).await
            } else {
                Ok(())
            };
            let _ = view.update(cx, |s, cx| {
                s.activity = Activity::Idle;
                s.changing_package = None;
                if let Err(err) = result {
                    s.failures.insert(id, (format!("{err:#}"), None));
                } else if let Some(mode) = selected {
                    s.unavailable.retain(|p| p.id() != id);
                    if let Some(index) = s
                        .packages
                        .iter()
                        .position(|p| !p.development && p.id() == id)
                    {
                        s.packages.remove(index);
                        s.selected = 0;
                        s.reset_selection();
                    }
                    if mode == Mode::Purge {
                        let prefix = format!("{id}/");
                        s.pins.retain(|v| !v.starts_with(&prefix));
                        s.hidden.retain(|v| !v.starts_with(&prefix));
                    }
                    s.error = None;
                }
                cx.notify();
            });
        })
        .detach();
    }
}
