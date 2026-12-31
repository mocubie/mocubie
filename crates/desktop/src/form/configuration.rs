//! Settings are a single draft per package. Only changed values are written.
use super::*;

#[derive(Default)]
pub(super) struct Configuration {
    original: Vec<Option<Value>>,
    pub(super) secrets: Vec<String>,
    pub(super) show_commands: bool,
}

impl Configuration {
    pub fn has_secret(&self, id: &str) -> bool {
        self.secrets.iter().any(|key| key == id)
    }

    pub(super) fn changed(&self, index: usize, field: &Field, cx: &App) -> bool {
        let current = field.value(cx);
        if field.spec["secret"] == true {
            current.is_some_and(|v| v != "")
        } else {
            self.original.get(index) != Some(&current)
        }
    }
}

fn matches_search(query: &str, id: &str, spec: &Value, original: &Value) -> bool {
    if query.is_empty() {
        return true;
    }
    let mut terms = vec![id.to_owned()];
    for key in ["label", "name", "description", "group"] {
        terms.push(text(&spec[key]));
        terms.push(text(&original[key]));
    }
    let text = terms.join(" ").to_lowercase();
    query.split_whitespace().all(|term| text.contains(term))
}

fn command_groups<'a>(
    original: &Value,
    translated: &'a Value,
    query: &str,
) -> Vec<Vec<&'a String>> {
    in_declaration_order(
        entries(translated)
            .filter(|&(id, command)| matches_search(query, id, command, &original[id]))
            .map(|(id, _)| (original[id]["group"].as_str(), id)),
    )
}

// None is an undeclared section. Some(0) has no matches for this search.
fn command_tab(selected: bool, fields: Option<usize>, commands: Option<usize>) -> bool {
    match (fields, commands) {
        (None, Some(_)) | (Some(0), Some(1..)) => true,
        (_, None) | (Some(1..), Some(0)) => false,
        _ => selected,
    }
}

fn linked_settings(command: &Value, fields: &Value) -> Vec<String> {
    array(&command["usesSettings"])
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|id| {
            fields
                .get(id)
                .map(|f| f["label"].as_str().unwrap_or(id).to_owned())
        })
        .collect()
}

fn group_block(name: String, card: Div, cx: &App) -> Div {
    v_flex()
        .gap_2()
        .flex_shrink_0()
        .child(
            heading(name)
                .text_size(px(14.))
                .text_color(cx.theme().muted_foreground),
        )
        .child(card)
}

pub(super) fn confirm_close(view: Entity<Form>, w: &mut Window, cx: &mut App) {
    view.update(cx, |s, _| s.close_pending = true);
    let handle = w.window_handle();
    let choice = dialog::prompt(t("Save changes before closing?"), &view.read(cx).title).ask(
        w,
        cx,
        t("Cancel"),
        &[
            (t("Save"), dialog::Primary),
            (t("Discard changes"), dialog::Danger),
        ],
    );
    cx.spawn(async move |cx| {
        let answer = choice.await;
        let _ = handle.update(cx, |_, w, cx| {
            let close = view.update(cx, |s, cx| {
                s.close_pending = false;
                match answer {
                    Some(0) => {
                        s.submit(false, w, cx);
                        !s.settings_dirty(cx)
                    }
                    Some(1) => true,
                    _ => false,
                }
            });
            if close {
                w.remove_window();
            }
        });
    })
    .detach();
}

impl Form {
    pub(crate) fn open_setting(&self, target: &str, cx: &mut App) {
        open(
            self.store.clone(),
            self.pkg.clone(),
            SETTINGS.into(),
            json!({"focusSetting":target}),
            true,
            cx,
        );
    }

    pub(super) fn reveal_setting(&mut self, target: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.config.show_commands = false;
        self.filter_text.update(cx, |i, cx| i.set_value("", w, cx));
        let snap = self.snapshot(cx);
        let ix = self
            .fields
            .iter()
            .position(|f| f.id == target)
            .filter(|&ix| self.fields[ix].visible(snap.when[ix]));
        if let Some(i) = ix {
            self.advanced |= self.fields[i].spec["advanced"] == true;
            if let Control::Edit(input) = &self.fields[i].control {
                // The window initially focuses its shell. Wait until the target
                // field, including an expanded advanced section, is mounted.
                let input = input.downgrade();
                w.on_next_frame(move |w, cx| {
                    let _ = input.update(cx, |input, cx| input.focus(w, cx));
                });
            }
        }
        self.reveal = [ix, None];
        self.param_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(super) fn command_context(&self, cx: &App) -> Div {
        let command = self.entry();
        let description = display_text(&command["description"]);
        let names = linked_settings(command, &self.pkg.manifest["settings"]["fields"]);
        v_flex()
            .gap_2()
            .min_w_0()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .pb_3()
            .child(heading(t("Maintenance command")).text_size(ui::BODY_SIZE))
            .when(!description.is_empty(), |v| {
                v.child(note(description, cx).whitespace_normal())
            })
            .when(!names.is_empty(), |v| {
                v.child(note(t("Uses saved settings"), cx).font_weight(FontWeight::MEDIUM))
                    .child(note(names.join(" · "), cx).whitespace_normal())
            })
            .when(command["confirm"] == true, |v| {
                v.child(note(t("Confirmation required before running"), cx))
            })
    }

    fn command_row(&self, id: &str, first: bool, cx: &mut Context<Self>) -> Div {
        let cmd = &self.pkg.manifest["settings"]["commands"][id];
        let key = format!("command:{id}");
        let desc = display_text(&cmd["description"]);
        let title = display_text(&cmd["name"]);
        h_flex()
            .min_w_0()
            .gap_3()
            .py_3()
            .when(!first, |v| v.border_t_1().border_color(cx.theme().border))
            .child(icon(Glyph::Play).text_color(emphasis(cx)))
            .child(
                v_flex()
                    .gap_1()
                    .min_w_0()
                    .flex_1()
                    .child(heading(title).text_size(ui::BODY_SIZE))
                    .when(!desc.is_empty(), |v| {
                        v.child(note(desc, cx).whitespace_normal())
                    }),
            )
            .child(
                button(format!("command-{id}"), Glyph::ChevronRight, t("Open"))
                    .disabled(self.reloading.is_some() || cx.global::<Desktop>().maintenance)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        // Opening a draft must not save edits or invoke the command.
                        open(
                            s.store.clone(),
                            s.pkg.clone(),
                            key.clone(),
                            json!({}),
                            true,
                            cx,
                        )
                    })),
            )
    }

    pub(super) fn capture_settings(&mut self, cx: &App) {
        self.config.original = self
            .fields
            .iter()
            .map(|f| {
                if f.spec["secret"] == true {
                    None
                } else {
                    f.value(cx)
                }
            })
            .collect();
        match self.store.configured_secrets(&self.pkg) {
            Ok(keys) => self.config.secrets = keys,
            Err(e) => self.message = Some(FormNotice::Error(e.to_string())),
        }
    }
    pub(crate) fn settings_dirty(&self, cx: &App) -> bool {
        self.id == SETTINGS
            && self
                .fields
                .iter()
                .enumerate()
                .any(|(i, f)| self.config.changed(i, f, cx))
    }
    pub(super) fn reset_setting(&mut self, ix: usize, w: &mut Window, cx: &mut Context<Self>) {
        let f = &self.fields[ix];
        if f.spec["secret"] == true {
            return;
        }
        w.focus(&self.focus, cx);
        self.fields[ix] = Field::new("settings", &f.id, &f.spec, None, w, cx);
        self.message = None;
        cx.notify();
    }
    pub(super) fn save_config(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut changes = json!({});
        for (ix, f) in self.fields.iter().enumerate() {
            if self.config.changed(ix, f, cx) {
                changes[&f.id] = f.value(cx).unwrap_or_default();
            }
        }
        if !changes.as_object().unwrap().is_empty() {
            match self.store.save_settings(&self.pkg, &changes) {
                Ok(()) => {
                    w.focus(&self.focus, cx);
                    self.settings = shared_settings(&self.store, &self.pkg);
                    self.load(&Value::Null, w, cx);
                    if self.message.is_none() {
                        self.message = Some(FormNotice::Info("Settings saved"));
                    }
                }
                Err(e) => self.message = Some(FormNotice::Error(e.to_string())),
            }
        }
        cx.notify();
    }

    pub(super) fn package_settings(
        &self,
        when: &[bool],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let dirty = self.settings_dirty(cx);
        let query = self.filter_text.read(cx).value().trim().to_lowercase();
        let manifest = &self.pkg.manifest;
        let compact = w.bounds().size.width < px(710.);
        let pad = px(if compact { 14. } else { 24. });
        let mut fields = Vec::new();
        let mut advanced = Vec::new();
        for (ix, f) in self.fields.iter().enumerate() {
            if !f.visible(when[ix])
                || !matches_search(
                    &query,
                    &f.id,
                    &f.spec,
                    &self.pkg.original()["settings"]["fields"][&f.id],
                )
            {
                continue;
            }
            if f.spec["advanced"] == true && query.is_empty() {
                advanced.push(ix);
                continue;
            }
            fields.push(ix);
        }
        let commands = &manifest["settings"]["commands"];
        let groups = command_groups(
            &self.pkg.original()["settings"]["commands"],
            commands,
            &query,
        );
        let command_count = groups.iter().map(Vec::len).sum();
        let field_count = fields.len() + advanced.len();
        let has_commands = entries(commands).next().is_some();
        let has_fields = !self.fields.is_empty();
        let show_commands = command_tab(
            self.config.show_commands,
            has_fields.then_some(field_count),
            has_commands.then_some(command_count),
        );
        let tools = h_flex()
            .px(pad)
            .pt_2()
            .pb_3()
            .gap_3()
            .flex_shrink_0()
            .child(
                div().flex_1().min_w_0().child(
                    input_field(&self.filter_text, w, cx)
                        .prefix(icon(Glyph::Search))
                        .cleanable(true)
                        .suffix(note(key_hint("F"), cx)),
                ),
            )
            .when(has_fields, |v| {
                v.child(
                    button("undo-settings", Glyph::RefreshCw, t("Revert"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|s, _, w, cx| {
                            w.focus(&s.focus, cx);
                            s.settings = shared_settings(&s.store, &s.pkg);
                            s.load(&Value::Null, w, cx);
                            cx.notify();
                        })),
                )
            });
        let mut body = v_flex()
            .id("settings")
            .track_scroll(&self.param_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(pad)
            .py_3()
            .gap_4();
        if show_commands {
            if !groups.is_empty() {
                body = body.child(
                    note(
                        t(if dirty {
                            "Commands use saved settings. Save your changes first to use them."
                        } else {
                            "Open a command to review it. Choose Run in its window to start."
                        }),
                        cx,
                    )
                    .whitespace_normal(),
                );
            }
            for ids in groups {
                let name = commands[ids[0]]["group"]
                    .as_str()
                    .unwrap_or_else(|| t("General"))
                    .to_owned();
                let mut card = panel(cx).flex_shrink_0().px_4();
                for (i, id) in ids.into_iter().enumerate() {
                    card = card.child(self.command_row(id, i == 0, cx));
                }
                body = body.child(group_block(name, card, cx));
            }
        } else {
            for indices in self.field_groups(&fields) {
                let name = self.fields[indices[0]].spec["group"]
                    .as_str()
                    .unwrap_or_else(|| t("General"))
                    .to_owned();
                let mut card = panel(cx).flex_shrink_0().px_4();
                for (n, ix) in indices.into_iter().enumerate() {
                    card = card.child(
                        div()
                            .py(px(14.))
                            .flex_shrink_0()
                            .min_w_0()
                            .when(n > 0, |v| v.border_t_1().border_color(cx.theme().border))
                            .child(self.field(ix, w, cx)),
                    );
                }
                body = body.child(group_block(name, card, cx));
            }
            if !advanced.is_empty() {
                body = body.child(self.advanced_panel(&advanced, w, cx));
            }
        }
        if field_count == 0 && command_count == 0 {
            body = body.child(note(
                t(if query.is_empty() {
                    "This package has no shared settings."
                } else {
                    "No matching settings or commands"
                }),
                cx,
            ));
        }
        let mut content = v_flex().flex_1().min_h_0().child(tools);
        if has_fields && has_commands {
            let mut tabs = h_flex().gap_1().rounded(px(10.)).bg(surface(cx)).p(px(3.));
            for (commands, key, label, count) in [
                (false, "fields-tab", t("Settings"), field_count),
                (
                    true,
                    "commands-tab",
                    t("Maintenance commands"),
                    command_count,
                ),
            ] {
                tabs = tabs.child(
                    tab(
                        key,
                        format!("{label}  {count}"),
                        commands == show_commands,
                        w,
                        cx,
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.focus, cx);
                        s.config.show_commands = commands;
                        if count == 0 {
                            s.filter_text.update(cx, |i, cx| i.set_value("", w, cx));
                        }
                        s.param_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    })),
                );
            }
            content = content.child(h_flex().px(pad).flex_shrink_0().child(tabs));
        } else if has_commands {
            content = content.child(heading(t("Maintenance commands")).px(pad));
        }
        content = content.child(body.vertical_scrollbar(&self.param_scroll));
        let feedback = self.feedback().filter(|(_, error)| *error || !dirty);
        let error = feedback.as_ref().is_some_and(|(_, error)| *error);
        let status = if dirty {
            t("Unsaved changes")
        } else {
            &self.title
        };
        let footer = h_flex()
            .flex_shrink_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .px(pad)
            .py_3()
            .gap_3()
            .child(
                icon(if error {
                    Glyph::CircleAlert
                } else if dirty {
                    Glyph::Pencil
                } else {
                    Glyph::Settings
                })
                .text_color(if error {
                    cx.theme().danger
                } else {
                    emphasis(cx)
                }),
            )
            .child(match feedback {
                Some((message, error)) => {
                    ui::feedback("config-feedback", message, error, cx).flex_1()
                }
                None => {
                    ui::one_line("config-status", status.to_owned(), status.to_owned(), cx).flex_1()
                }
            })
            .when(has_fields, |v| {
                v.child(div().w(px(158.)).child(self.action(cx)))
            });
        content.when(has_fields || error, |v| v.child(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::{command_tab, linked_settings, matches_search};
    use serde_json::{Value, json};

    #[test]
    fn command_search_follows_the_matching_section_and_keeps_manual_selection() {
        assert!(command_tab(false, None, Some(5)));
        assert!(!command_tab(true, Some(4), None));
        assert!(command_tab(false, Some(0), Some(1)));
        assert!(!command_tab(true, Some(1), Some(0)));
        for selected in [false, true] {
            assert_eq!(command_tab(selected, Some(3), Some(5)), selected);
            assert_eq!(command_tab(selected, Some(0), Some(0)), selected);
        }
    }

    #[test]
    fn command_context_only_uses_referenced_labels_and_never_setting_values() {
        let fields = json!({
            "unrelated":{"label":"Elsewhere","required":true},
            "token":{"label":"Access token","secret":true},
            "host":{"default":"private"}
        });
        let cmd = json!({"usesSettings":["host","token"]});
        assert_eq!(linked_settings(&cmd, &fields), ["host", "Access token"]);
        assert!(linked_settings(&json!({}), &fields).is_empty());
    }

    #[test]
    fn command_groups_keep_identity_when_translated_names_collide() {
        let original = json!({"a":{"group":"A"}, "b":{"group":"B"}, "c":{"group":"A"}});
        let translated =
            json!({"a":{"group":"Shared"}, "b":{"group":"Shared"}, "c":{"group":"Shared"}});
        assert_eq!(
            super::command_groups(&original, &translated, "shared"),
            vec![vec!["a", "c"], vec!["b"]]
        );
    }

    #[test]
    fn search_combines_label_and_group_without_matching_values() {
        let field = json!({"group":"Language models","label":"API key","default":"private"});
        assert!(matches_search("models key", "token", &field, &Value::Null));
        assert!(!matches_search("private", "token", &field, &Value::Null));
    }
}
