use super::*;
#[cfg(not(target_os = "macos"))]
use component::menu::DropdownMenu;
use component::{
    checkbox::Checkbox,
    dialog::{DialogEntrance, DialogFooter},
    menu::{PopupMenu, PopupMenuItem},
};

impl Form {
    pub(super) fn preset_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.entity();
        let label = t("Parameter presets");
        let trigger = ui::header_button("preset-menu", cx)
            .icon(icon(Glyph::FilePen))
            .accessibility_label(label)
            .tooltip(label);
        let build = move |menu: PopupMenu, w: &mut Window, cx: &mut Context<PopupMenu>| {
            let form = owner.read(cx);
            let mut menu = menu
                .accessibility_label(t("Parameter presets"))
                .min_w(px(196.))
                .max_w(px(328.))
                .scrollable(true)
                .item(
                    PopupMenuItem::new(t("Reset parameters"))
                        .icon(Glyph::RotateCcw)
                        .on_click(w.listener_for(&owner, |s, _, w, cx| s.apply_preset("", w, cx))),
                );
            for (name, _) in entries(&form.presets) {
                let name = name.clone();
                menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                    w.listener_for(&owner, move |s, _, w, cx| s.apply_preset(&name, w, cx)),
                ));
            }
            menu.separator()
                .item(
                    PopupMenuItem::new(t("Add preset"))
                        .icon(Glyph::Plus)
                        .on_click(w.listener_for(&owner, |s, _, w, cx| {
                            w.focus(&s.focus, cx);
                            let has_paths = entries(&s.entry()["inputs"])
                                .chain(entries(&s.entry()["params"]))
                                .any(|(_, field)| Store::can_save_path(field));
                            add_dialog(cx.entity(), has_paths, w, cx)
                        })),
                )
                .item(
                    PopupMenuItem::new(t("Manage presets"))
                        .icon(Glyph::ListOrdered)
                        .on_click(w.listener_for(&owner, |s, _, w, cx| {
                            w.focus(&s.focus, cx);
                            manage_dialog(cx.entity(), w, cx)
                        })),
                )
        };
        #[cfg(not(target_os = "macos"))]
        let menu = trigger.dropdown_menu_with_anchor(Anchor::TopRight, build);
        // A controlled popover lets the native menu open the same dropdown as
        // the toolbar. Keep its keyboard selection across progress updates.
        #[cfg(target_os = "macos")]
        let menu = component::popover::Popover::new("preset-popover")
            .appearance(false)
            .overlay_closable(false)
            .trigger(trigger)
            .anchor(Anchor::TopRight)
            .open(self.presets_open)
            .content(move |_, w, cx| {
                let popover = cx.weak_entity();
                let state = w.use_state(cx, |w, cx| {
                    let menu = PopupMenu::build(w, cx, &build);
                    w.subscribe(&menu, cx, move |_, _: &DismissEvent, w, cx| {
                        _ = popover.update(cx, |s, cx| s.dismiss(w, cx));
                    })
                    .detach();
                    // Controlled popovers move focus after layout.
                    cx.defer_in(w, |menu: &mut Entity<PopupMenu>, w, cx| {
                        menu.focus_handle(cx).focus(w, cx)
                    });
                    menu
                });
                state.read(cx).clone()
            });
        menu.on_open_change(cx.listener(|s, open, _, cx| {
            s.presets_open = *open;
            cx.notify();
        }))
    }

    fn apply_preset(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        let values = if name.is_empty() {
            Value::Null
        } else if let Some(preset) = self.presets.get(name) {
            Store::preset_fields(preset.clone())
        } else {
            dialog::details(w, cx, t("Preset does not exist"));
            return;
        };
        // Named presets leave unsaved paths alone. Reset still resets all parameters.
        self.validation = None;
        for field in &mut self.fields {
            let value = values[field.section].get(&field.id);
            let reset = field.section == "params"
                && (name.is_empty() || !manifest::is_path_field(&field.spec));
            if reset || value.is_some() {
                *field = Field::new(field.section, &field.id, &field.spec, value, w, cx);
            }
        }
        self.message = None;
        self.reveal = [None; 2];
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn refresh_presets(&mut self) -> anyhow::Result<()> {
        self.activation = None;
        self.presets = self.store.app_state(&self.pkg, &self.id)?["presets"].take();
        Ok(())
    }

    fn finish_edit(
        &mut self,
        result: anyhow::Result<()>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Re-read the ordered map on conflicts too. Another window may have
        // edited the same app while this dialog was open.
        let refresh = self.refresh_presets();
        cx.notify();
        w.refresh();
        if let Err(error) = result.and(refresh) {
            dialog::details(w, cx, t(&error.to_string()));
            return false;
        }
        true
    }

    fn add_preset(
        &mut self,
        name: &str,
        save_paths: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if name.is_empty() || self.paths.pending() {
            return false;
        }
        let mut request = self.request(cx);
        let params = request["params"].take();
        let inputs = save_paths.then(|| request["inputs"].take());
        if self.presets.get(name).is_none() {
            let result =
                self.store
                    .write_preset(&self.pkg, &self.id, name, &params, inputs.as_ref(), false);
            return self.finish_edit(result, w, cx);
        }
        let answer = dialog::prompt(t("Replace this preset?"), name).confirm(
            w,
            cx,
            t("Replace"),
            dialog::Danger,
        );
        let name = name.to_owned();
        cx.spawn_in(w, async move |weak, cx| {
            if answer.await {
                let _ = weak.update_in(cx, |s, w, cx| {
                    let result =
                        s.store
                            .write_preset(&s.pkg, &s.id, &name, &params, inputs.as_ref(), true);
                    if s.finish_edit(result, w, cx) {
                        w.close_dialog(cx);
                    }
                });
            }
        })
        .detach();
        false
    }
}

fn close_button(label: &'static str) -> Button {
    Button::new("dismiss")
        .label(t(label))
        .h(ui::CONTROL_HEIGHT)
        .px_4()
        .on_click(|_, w, cx| w.close_dialog(cx))
}

fn add_dialog(owner: Entity<Form>, has_paths: bool, w: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(w, cx));
    let save_paths = std::rc::Rc::new(std::cell::Cell::new(false));
    w.subscribe(&input, cx, |_, _: &InputEvent, w, _| w.refresh())
        .detach();
    w.open_dialog(cx, move |dialog, w, cx| {
        let disabled = input.read(cx).value().trim().is_empty() || owner.read(cx).paths.pending();
        let submit = {
            let owner = owner.clone();
            let input = input.clone();
            let save_paths = save_paths.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                let name = input.read(cx).value();
                owner.update(cx, |s, cx| {
                    s.add_preset(name.trim(), save_paths.get(), w, cx)
                })
            }
        };
        dialog
            .centered()
            .entrance(DialogEntrance::FadeSlide)
            .w(px(400.))
            .p_5()
            .close_button(false)
            .title(t("Add preset"))
            .child(
                v_flex()
                    .gap_2()
                    .child(note(t("Preset name"), cx))
                    .child(
                        input_field(&input, w, cx)
                            .aria_label(t("Preset name"))
                            .cleanable(true),
                    )
                    .when(has_paths, |v| {
                        let save_paths = save_paths.clone();
                        v.child(
                            Checkbox::new("save-io-paths")
                                .mt_1()
                                .label(t("Save input and output paths"))
                                .checked(save_paths.get())
                                .on_change(move |checked, w, _| {
                                    save_paths.set(*checked);
                                    w.refresh();
                                }),
                        )
                    }),
            )
            .on_ok(submit.clone())
            .footer(
                DialogFooter::new().child(close_button("Cancel")).child(
                    Button::new("save-preset")
                        .label(t("Save"))
                        .h(ui::CONTROL_HEIGHT)
                        .px_4()
                        .primary()
                        .disabled(disabled)
                        .on_click(move |ev, w, cx| {
                            if submit(ev, w, cx) {
                                w.close_dialog(cx);
                            }
                        }),
                ),
            )
    });
}

enum Edit {
    Rename(Entity<InputState>),
    Delete,
}

// Keep each edit in its own row, including the confirmation, so that the
// dialog and its scroll position stay stable when editing multiple presets.
struct PresetList {
    owner: Entity<Form>,
    focus: FocusHandle,
    edit: Option<(String, Edit)>,
}

fn manage_dialog(owner: Entity<Form>, w: &mut Window, cx: &mut App) {
    let list = cx.new(|cx| {
        cx.observe(&owner, |list: &mut PresetList, form, cx| {
            if let Some((name, _)) = &list.edit
                && form.read(cx).presets.get(name).is_none()
            {
                list.edit = None;
            }
            cx.notify();
        })
        .detach();
        PresetList {
            owner,
            focus: cx.focus_handle(),
            edit: None,
        }
    });
    w.open_dialog(cx, move |dialog, _, _| {
        let confirm = list.clone();
        let cancel = list.clone();
        dialog
            .centered()
            .entrance(DialogEntrance::FadeSlide)
            .w(px(480.))
            .p_5()
            .close_button(false)
            .title(t("Manage presets"))
            .child(list.clone())
            .on_ok(move |_, w, cx| {
                // Enter in the editor saves a rename. Only an explicit
                // activation of the red button can confirm a deletion.
                confirm.update(cx, |s, cx| s.rename(w, cx));
                false
            })
            .on_cancel(move |_, w, cx| {
                cancel.update(cx, |s, cx| {
                    if s.edit.is_none() {
                        return true;
                    }
                    s.cancel(w, cx);
                    false
                })
            })
            .footer(DialogFooter::new().child(close_button("Close")))
    });
}

impl PresetList {
    fn cancel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        w.focus(&self.focus, cx);
        cx.notify();
    }

    fn rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((old, Edit::Rename(input))) = &self.edit else {
            return;
        };
        let value = input.read(cx).value();
        let name = value.trim();
        if name.is_empty() || self.owner.read(cx).presets.get(name).is_some() {
            return;
        }
        if self.owner.update(cx, |s, cx| {
            let result = s.store.rename_preset(&s.pkg, &s.id, old, name);
            s.finish_edit(result, w, cx)
        }) {
            self.cancel(w, cx);
        }
    }

    fn delete(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((name, Edit::Delete)) = &self.edit else {
            return;
        };
        if self.owner.update(cx, |s, cx| {
            let result = s.store.save_preset(&s.pkg, &s.id, name, &Value::Null);
            s.finish_edit(result, w, cx)
        }) {
            self.cancel(w, cx);
        }
    }

    fn row(
        &self,
        index: usize,
        name: &str,
        count: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let edit = self.edit.as_ref().filter(|(key, _)| key == name);
        let mut row = h_flex()
            .min_w_0()
            .gap_1()
            .h(px(46.))
            .flex_shrink_0()
            .when(index > 0, |v| {
                v.border_t_1().border_color(cx.theme().border)
            });
        let title = ui::one_line(
            ("preset-label", index),
            name.to_owned(),
            name.to_owned(),
            cx,
        )
        .flex_1()
        .text_size(ui::BODY_SIZE)
        .text_color(cx.theme().foreground);
        if let Some((_, edit)) = edit {
            match edit {
                Edit::Rename(input) => {
                    let value = input.read(cx).value();
                    let value = value.trim();
                    let duplicate =
                        value != name && self.owner.read(cx).presets.get(value).is_some();
                    let mut editor = div().id(("edit-name", index)).flex_1().min_w_0();
                    if duplicate {
                        editor = editor.tooltip(|w, cx| {
                            component::tooltip::Tooltip::new(t(
                                "A preset with that name already exists",
                            ))
                            .build(w, cx)
                        });
                    }
                    row = row
                        .child(editor.child(input_field(input, w, cx).when(duplicate, |v| {
                            v.border_color(cx.theme().danger)
                                .suffix(icon(Glyph::CircleAlert).text_color(cx.theme().danger))
                        })))
                        .child(
                            row_button(index, Glyph::Check, "Save", name)
                                .disabled(value.is_empty() || name == value || duplicate)
                                .text_color(emphasis(cx))
                                .on_click(cx.listener(|s, _, w, cx| s.rename(w, cx))),
                        );
                }
                Edit::Delete => {
                    row = row
                        .child(title)
                        .child(note(t("Delete this preset?"), cx).mr_1())
                        .child(
                            Button::new(("delete-preset", index))
                                .danger()
                                .label(t("Delete"))
                                .h(px(30.))
                                .px_3()
                                .on_click(cx.listener(|s, _, w, cx| s.delete(w, cx))),
                        );
                }
            }
            return row.child(
                row_button(index, Glyph::X, "Cancel", name)
                    .on_click(cx.listener(|s, _, w, cx| s.cancel(w, cx))),
            );
        }

        row = row.child(title);
        for (up, glyph, label, disabled) in [
            (true, Glyph::ArrowUp, "Move up", index == 0),
            (false, Glyph::ArrowDown, "Move down", index + 1 == count),
        ] {
            let key = name.to_owned();
            row = row.child(
                row_button(index, glyph, label, name)
                    .disabled(disabled || self.edit.is_some())
                    .on_click(w.listener_for(&self.owner, move |s, _, w, cx| {
                        let result = s.store.move_preset(&s.pkg, &s.id, &key, up);
                        s.finish_edit(result, w, cx);
                    })),
            );
        }
        let rename = name.to_owned();
        let delete = name.to_owned();
        row.child(
            row_button(index, Glyph::Pencil, "Rename", name)
                .disabled(self.edit.is_some())
                .on_click(cx.listener(move |s, _, w, cx| {
                    let input = cx.new(|cx| InputState::new(w, cx).default_value(rename.clone()));
                    refresh_on_edit(&input, cx);
                    input.update(cx, |input, cx| {
                        input.select_all(w, cx);
                        input.focus(w, cx);
                    });
                    s.edit = Some((rename.clone(), Edit::Rename(input)));
                    cx.notify();
                })),
        )
        .child(
            row_button(index, Glyph::Trash, "Delete", name)
                .disabled(self.edit.is_some())
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.edit = Some((delete.clone(), Edit::Delete));
                    w.focus(&s.focus, cx);
                    cx.notify();
                })),
        )
    }
}

impl Render for PresetList {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names = entries(&self.owner.read(cx).presets)
            .map(|(n, _)| n.clone())
            .collect::<Vec<_>>();
        v_flex()
            .track_focus(&self.focus)
            .min_w_0()
            .flex_shrink_0()
            .when(names.is_empty(), |v| {
                v.child(note(t("No presets yet"), cx).py_4().text_center())
            })
            .children(
                names
                    .iter()
                    .enumerate()
                    .map(|(i, name)| self.row(i, name, names.len(), w, cx)),
            )
    }
}

fn row_button(index: usize, glyph: Glyph, label: &'static str, name: &str) -> Button {
    Button::new((label, index))
        .ghost()
        .size(px(30.))
        .icon(icon(glyph))
        .accessibility_label(format!("{} · {name}", t(label)))
        .tooltip(t(label))
}
