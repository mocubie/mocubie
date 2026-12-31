//! Drafts stay in the Environment panel until the user saves the entire list.
use super::*;
use mocubie_core::{sensitive_environment_value, validate_app_environment};

struct Row {
    name: Entity<InputState>,
    value: Entity<InputState>,
    sensitive: bool,
}

impl Row {
    fn new(name: String, value: String, w: &mut Window, cx: &mut Context<Settings>) -> Self {
        let sensitive = sensitive_environment_value(&name, &value);
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(t("Variable name"))
                .default_value(name)
        });
        let value = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(t("Value"))
                .masked(sensitive)
                .default_value(value)
        });
        for input in [&name, &value] {
            cx.subscribe_in(input, w, |s, field, event: &InputEvent, w, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                if let Some(row) = s
                    .variables
                    .rows
                    .iter_mut()
                    .find(|row| row.name == *field || row.value == *field)
                {
                    let (name, value) = row.entry(cx);
                    let sensitive = sensitive_environment_value(&name, &value);
                    if row.sensitive != sensitive {
                        row.sensitive = sensitive;
                        row.value
                            .update(cx, |input, cx| input.set_masked(sensitive, w, cx));
                    }
                }
                s.variables_changed(cx);
            })
            .detach();
        }
        Self {
            name,
            value,
            sensitive,
        }
    }

    fn entry(&self, cx: &App) -> (String, String) {
        (
            self.name.read(cx).value().trim().to_owned(),
            self.value.read(cx).value().to_string(),
        )
    }
}

#[derive(Default)]
pub(super) struct Variables {
    rows: Vec<Row>,
    dirty: bool,
    unreadable: bool,
    invalid: Option<Entity<InputState>>,
}

impl Settings {
    fn variables_changed(&mut self, cx: &mut Context<Self>) {
        self.variables.dirty = true;
        self.variables.invalid = None;
        self.feedback = None;
        cx.notify();
    }
}

impl Variables {
    pub(super) fn new(store: &Store, w: &mut Window, cx: &mut Context<Settings>) -> Self {
        match store.app_environment() {
            Ok(entries) => Self {
                rows: entries
                    .into_iter()
                    .map(|(k, v)| Row::new(k, v, w, cx))
                    .collect(),
                ..Self::default()
            },
            Err(_) => Self {
                unreadable: true,
                ..Self::default()
            },
        }
    }

    pub(super) fn save(
        &mut self,
        store: &Store,
        w: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let entries = self.rows.iter().map(|r| r.entry(cx)).collect::<Vec<_>>();
        if let Err((index, message)) = validate_app_environment(&entries) {
            let row = &self.rows[index];
            let field = if entries[index].1.contains(['\0', '\r', '\n']) {
                &row.value
            } else {
                &row.name
            };
            self.invalid = Some(field.clone());
            field.update(cx, |input, cx| input.focus(w, cx));
            return Err(t(message).to_owned());
        }
        store
            .set_app_environment(&entries)
            .map_err(|e| format!("{e:#}"))?;
        self.dirty = false;
        Ok(())
    }

    pub(super) fn editor(&self, w: &mut Window, cx: &mut Context<Settings>) -> Div {
        let action = if self.unreadable {
            task_action(
                "reset-variables",
                Glyph::RotateCcw,
                t("Reset variables and save to clear them"),
            )
            .on_click(cx.listener(|s, _, _, cx| {
                s.variables = Variables::default();
                s.variables_changed(cx);
            }))
        } else {
            task_action("add-variable", Glyph::Plus, t("Add variable")).on_click(cx.listener(
                |s, _, w, cx| {
                    let row = Row::new(String::new(), String::new(), w, cx);
                    row.name.update(cx, |input, cx| input.focus(w, cx));
                    s.variables.rows.push(row);
                    s.variables_changed(cx);
                },
            ))
        };
        let hint = if self.unreadable {
            t("Cannot read saved variables. Reset them to start over.")
        } else {
            t("All apps can read these values. Use package settings for private credentials.")
        };
        let header = h_flex()
            .gap_2()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(heading(t("App environment variables")).text_size(px(14.)))
                    .child(
                        note(hint, cx).when(self.unreadable, |v| v.text_color(cx.theme().danger)),
                    ),
            )
            .child(action);
        let mut rows = vec![header];
        // Keep the new field immediately below the add button even on short windows.
        for (i, row) in self.rows.iter().enumerate().rev() {
            let name = input_field(&row.name, w, cx)
                .aria_label(t("Variable name"))
                .when(self.invalid.as_ref() == Some(&row.name), |v| {
                    v.border_color(cx.theme().danger)
                });
            let value = input_field(&row.value, w, cx)
                .aria_label(t("Value"))
                .when(self.invalid.as_ref() == Some(&row.value), |v| {
                    v.border_color(cx.theme().danger)
                })
                .when(row.sensitive, |v| v.mask_toggle());
            rows.push(
                h_flex()
                    .gap_2()
                    .child(div().w(relative(0.36)).min_w_0().child(name))
                    .child(div().flex_1().min_w_0().child(value))
                    .child(
                        task_action(("remove-variable", i), Glyph::Trash, t("Remove variable"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.variables.rows.remove(i);
                                s.variables_changed(cx);
                            })),
                    ),
            );
        }
        settings_group(rows, cx)
    }
}
