//! Register a folder first. Only explicit preparation or reconfiguration
//! may prepare dependencies or select a local runtime.
use super::*;
use component::radio::{Radio, RadioGroup};
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
pub(super) enum Action {
    Load,
    Configure(Package),
    Refresh(Package, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Managed,
    Local,
    SavedPython,
    BrowsePython,
}

fn selected_mode(python: bool, binding: &Value) -> Mode {
    if binding["mode"] != "local" {
        Mode::Managed
    } else if python && binding["pythonPath"].is_string() {
        Mode::SavedPython
    } else {
        Mode::Local
    }
}

fn choices(python: bool, binding: &Value) -> (Vec<Mode>, Mode) {
    let mut modes = vec![Mode::Managed, Mode::Local];
    let custom = python && binding["pythonPath"].is_string();
    if custom {
        modes.push(Mode::SavedPython);
    }
    if python {
        modes.push(Mode::BrowsePython);
    }
    (modes, selected_mode(python, binding))
}

fn mode_labels(python: bool, binding: &Value) -> (&'static str, &'static str) {
    match selected_mode(python, binding) {
        Mode::Managed => ("Managed", "Managed by Mocubie"),
        Mode::Local if python => ("Local", "Local .venv"),
        Mode::Local => ("Local", "Local node_modules"),
        Mode::SavedPython | Mode::BrowsePython => ("Custom", "Custom Python interpreter"),
    }
}

fn mode_label(manifest: &Value, binding: &Value, cx: &App) -> Div {
    let (short, full) = mode_labels(manifest["runtime"]["type"] == "python", binding);
    let mut hint = t(full).to_owned();
    if let Some(path) = binding["nodeModules"].as_str().filter(|s| !s.is_empty()) {
        hint.push('\n');
        hint.push_str(path);
    }
    if binding["mode"] == "local" {
        hint.push('\n');
        hint.push_str(t(
            "Maintain local dependencies in your development environment.",
        ));
    }
    h_flex()
        .gap(px(7.))
        .flex_shrink_0()
        .child(note("·", cx))
        .child(ui::one_line(
            "environment-mode",
            t(short).to_owned(),
            hint,
            cx,
        ))
}

fn runtime_summary(manifest: &Value, binding: &Value, cx: &App) -> Div {
    let name = packages::runtime_name(manifest);
    let version = binding["version"].as_str().unwrap_or_default();
    let label = format!("{name} {version}").trim_end().to_owned();
    let path = binding["interpreter"].as_str().filter(|s| !s.is_empty());
    let hint = path.map_or_else(|| label.clone(), |path| format!("{label}\n{path}"));
    h_flex()
        .min_w_0()
        .max_w_full()
        .gap(px(7.))
        .when_some(packages::runtime_icon(name), |row, mark| {
            row.child(img(mark).size(px(17.)).flex_shrink_0())
        })
        .child(
            ui::one_line("environment-runtime", label, hint, cx).text_color(cx.theme().foreground),
        )
        .child(mode_label(manifest, binding, cx))
        .when_some(path, |row, path| {
            let path = path.to_owned();
            row.child(
                packages::action(
                    "copy-interpreter",
                    Glyph::Copy,
                    t("Copy interpreter path"),
                    cx,
                )
                .on_click(move |_, w, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                    w.push_notification(
                        component::notification::Notification::success(t(
                            "Interpreter path copied",
                        )),
                        cx,
                    );
                }),
            )
        })
}

fn choose(
    pkg: &Package,
    binding: &Value,
    adding: bool,
    w: &mut Window,
    cx: &mut App,
) -> impl Future<Output = Option<(Mode, bool)>> + use<> {
    let python = pkg.manifest["runtime"]["type"] == "python";
    let (modes, initial) = choices(python, binding);
    let selected = Rc::new(Cell::new(initial));
    let prepare_now = Rc::new(Cell::new(true));
    let previous = text(&binding["pythonPath"]);
    let name = display_text(&pkg.manifest["name"]);
    let folder = pkg.root.display().to_string();
    dialog::prompt(t("Development environment"), "").choose(w, cx, t("Cancel"), move |dialog, footer, reply, cx| {
        let mode = selected.get();
        let prepare = prepare_now.get();
        let selection = selected.clone();
        let options = modes.clone();
        let radios = RadioGroup::vertical("development-modes")
            .flex_none()
            .gap_2()
            .disabled(!prepare)
            .when(!prepare, |v| v.opacity(0.6))
            .selected_index(modes.iter().position(|m| *m == mode))
            .children(modes.iter().map(|&option| {
                let (title, detail) = match option {
                    Mode::Managed => (t("Managed by Mocubie"), t("Prepare isolated dependencies and reuse them on the next run. Downloads may be required.")),
                    Mode::Local if python => (t("Local .venv"), t("Use the Python virtual environment in this source folder.")),
                    Mode::Local => (t("Local node_modules"), t("Use the Node.js dependencies installed in this source folder.")),
                    Mode::SavedPython => (t("Current Python interpreter"), previous.as_str()),
                    Mode::BrowsePython => (t("Choose Python interpreter…"), t("Select an existing Python executable with the required dependencies.")),
                };
                let active = prepare && mode == option;
                Radio::new(title)
                    .accessibility_label(format!("{title}. {detail}"))
                    .w_full().min_w_0().p_3().rounded(px(9.))
                    .border_1().border_color(if active { cx.theme().ring } else { cx.theme().border })
                    .when(prepare, |v| v.cursor_pointer().hover(|s| s.bg(cx.theme().list_hover)))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(if option == Mode::SavedPython {
                        ui::path_line("custom-interpreter", previous.clone(), cx).into_any_element()
                    } else {
                        note(detail.to_owned(), cx).whitespace_normal().into_any_element()
                    })
            }))
            .on_change(move |&index, w, _| {
                selection.set(options[index]);
                w.refresh();
            });
        let toggle = prepare_now.clone();
        let action = if !prepare { t("Add only") } else if mode == Mode::BrowsePython { t("Browse…") } else { t("Apply") };
        let confirm = reply.button(0, (mode, prepare)).primary().min_w(px(104.)).label(action);
        dialog.w(px(536.)).child(
            v_flex().min_w_0().gap_3()
                .child(v_flex().min_w_0().child(heading(name.clone())).child(ui::path_line("development-root", folder.clone(), cx)))
                .when(adding, |v| v.child(manage::prepare_toggle(prepare, move |on,w,_| {
                    toggle.set(*on);
                    w.refresh();
                }, cx)))
                .child(radios)
                .child(note(t("Mocubie never installs or removes dependencies in a local environment."), cx)
                    .whitespace_normal().when(!prepare, |v| v.opacity(0.6)))
        ).footer(footer.child(confirm))
    })
}

#[derive(Default)]
pub(super) struct View {
    revision: Option<u64>,
    snapshot: Option<Result<Value, String>>,
    collapsed: bool,
    request: uuid::Uuid,
}

impl View {
    pub(super) fn invalidate(&mut self) {
        self.revision = None;
        self.request = uuid::Uuid::new_v4();
    }

    pub(super) fn binding(&self) -> Option<&Value> {
        self.snapshot.as_ref()?.as_ref().ok()
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.snapshot.as_ref()?.as_ref().err().map(String::as_str)
    }

    fn inspect(&mut self, revision: u64, busy: bool, changing: bool) -> Option<uuid::Uuid> {
        // Only the folder being prepared is locked. Keep other snapshots,
        // and allow a first inspection even while another package is busy.
        if self.revision == Some(revision) || changing || (busy && self.revision.is_some()) {
            return None;
        }
        self.revision = Some(revision);
        self.request = uuid::Uuid::new_v4();
        Some(self.request)
    }

    fn accept(&mut self, request: uuid::Uuid, result: Result<Value, String>) {
        if self.request != request {
            return;
        }
        if self.snapshot.as_ref() != Some(&result)
            && !result.as_ref().is_ok_and(|v| v["status"] == "ready")
        {
            self.collapsed = false;
        }
        self.snapshot = Some(result);
    }
}

impl Library {
    pub(super) fn refresh_environment_view(&mut self, cx: &mut Context<Self>) {
        let Some(pkg) = self.packages.get(self.selected).filter(|p| {
            self.selected_pending.is_none() && self.manager_filter.matches(p.development)
        }) else {
            return;
        };
        let root = pkg.root.clone();
        let view = self.environment.entry(root.clone()).or_default();
        let changing = self
            .changing_package
            .as_ref()
            .is_some_and(|key| key == &pkg.key());
        let Some(request) = view.inspect(self.revision, self.activity != Activity::Idle, changing)
        else {
            return;
        };
        let store = self.store.clone();
        let package = pkg.clone();
        cx.spawn(async move |weak, cx| {
            let result = smol::unblock(move || {
                if package.development {
                    store.development_environment(&package)
                } else {
                    store.binding(&package)
                }
                .map_err(|e| format!("{e:#}"))
            })
            .await;
            let _ = weak.update(cx, |s, cx| {
                if let Some(view) = s.environment.get_mut(&root) {
                    view.accept(request, result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn environment_panel(&self, pkg: &Package, cx: &mut Context<Self>) -> Div {
        let view = &self.environment[&pkg.root];
        let binding = view.binding().unwrap_or(&Value::Null);
        let local = binding["mode"] == "local";
        let state = binding["status"].as_str().unwrap_or_default();
        let status = t(match state {
            "ready" => "Ready",
            "changed" => "Dependencies changed",
            "reload" => "Manifest changed",
            "missing" => "Environment missing",
            _ if view.snapshot.is_none() => "Checking runtime…",
            _ => "Unavailable",
        });
        let has_mode = matches!(binding["mode"].as_str(), Some("managed" | "local"));
        let body = (!view.collapsed).then(|| {
            let mut body = v_flex().min_w_0().gap_2().px_3().py_2();
            if let Some(Err(error)) = &view.snapshot {
                body = body.child(ui::feedback("environment-error", error.clone(), true, cx));
            }
            let target = pkg.clone();
            let mut actions = h_flex().flex_shrink_0().ml_auto().gap_1().child(
                packages::action(
                    "environment-settings",
                    if state == "reload" {
                        Glyph::FileClock
                    } else {
                        Glyph::Settings2
                    },
                    t(if state == "reload" {
                        "Reload manifest"
                    } else {
                        "Change environment"
                    }),
                    cx,
                )
                .disabled(self.processing())
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.development_action(Action::Configure(target.clone()), w, cx)
                })),
            );
            if !local && matches!(state, "ready" | "changed" | "missing") {
                for (force, label, glyph) in [
                    (false, t("Update dependencies"), Glyph::PackagePlus),
                    (true, t("Rebuild environment"), Glyph::RotateCcw),
                ] {
                    let target = pkg.clone();
                    actions = actions.child(
                        packages::action(
                            ("environment-action", usize::from(force)),
                            glyph,
                            label,
                            cx,
                        )
                        .when(!force && state != "ready", |b| b.primary())
                        .disabled(self.processing())
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.development_action(Action::Refresh(target.clone(), force), w, cx)
                        })),
                    );
                }
            }
            actions = actions.child(
                packages::action("check-environment", Glyph::RefreshCw, t("Refresh"), cx)
                    .disabled(self.processing())
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(pkg) = s.packages.get(s.selected) {
                            s.environment
                                .entry(pkg.root.clone())
                                .or_default()
                                .invalidate();
                        }
                        cx.notify();
                    })),
            );
            body.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .flex_wrap()
                    .when(has_mode, |row| {
                        row.child(runtime_summary(&pkg.manifest, binding, cx))
                    })
                    .child(actions),
            )
        });
        let mut panel = ui::Disclosure::new(
            "dev-environment",
            Glyph::SquareTerminal,
            t("Development environment"),
            "",
        );
        if view.collapsed && has_mode {
            panel = panel.title_suffix(mode_label(&pkg.manifest, binding, cx));
        }
        panel
            .summary(if state == "ready" {
                ui::ready_status(note(status, cx).text_color(emphasis(cx)), cx)
            } else {
                note(status, cx).text_color(cx.theme().warning)
            })
            .render(
                body,
                cx.listener(|s, _, _, cx| {
                    if let Some(pkg) = s.packages.get(s.selected) {
                        let view = s.environment.entry(pkg.root.clone()).or_default();
                        view.collapsed = !view.collapsed;
                    }
                    cx.notify();
                }),
                cx,
            )
    }

    pub(super) fn development_action(
        &mut self,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        self.activity = Activity::Waiting;
        self.changing_package = match &action {
            Action::Refresh(pkg, _) | Action::Configure(pkg) => Some(pkg.key()),
            Action::Load => None,
        };
        let store = self.store.clone();
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let result: anyhow::Result<Option<Package>> = async {
                if let Action::Refresh(pkg, force) = &action {
                    let name = display_text(&pkg.manifest["name"]);
                    let label = t(if *force { "Rebuild environment" } else { "Update dependencies" });
                    let choice = cx.update(|w, cx| {
                        dialog::prompt(&format!("{label} · {name}"), t(if *force {
                            "The package environment will be rebuilt. Downloads may be required."
                        } else {
                            "Check dependency files and update the managed environment if needed. Downloads may be required."
                        })).confirm(w, cx, label, dialog::Primary)
                    })?;
                    if !choice.await { return Ok(None); }
                    let store = weak.update(cx, |s, cx| s.begin_preparation(cx))?;
                    let pkg = pkg.clone();
                    let force = *force;
                    return smol::unblock(move || {
                        store.refresh_development(&pkg, force)?;
                        Ok(Some(pkg))
                    }).await;
                }
                let adding = matches!(action, Action::Load);
                let path = match &action {
                    Action::Load => {
                        let picker = cx.update(|_, cx| cx.prompt_for_paths(path_picker(true, false)))?;
                        let Some(path) = picker.await??.and_then(|paths| paths.into_iter().next()) else {
                            return Ok(None);
                        };
                        path
                    }
                    // Keep the current status and controls while opening the chooser.
                    Action::Configure(pkg) => pkg.root.clone(),
                    Action::Refresh(..) => unreachable!(),
                };
                let source = store.clone();
                let pkg = if adding {
                    let (pkg, ready) = manage::check_with_progress(&weak, cx, Activity::Inspecting, move || -> anyhow::Result<_> {
                        let pkg = source.open_development(&path)?;
                        let ready = source.add_development(&pkg)?;
                        Ok((pkg, ready))
                    }).await?;
                    weak.update(cx, |s, cx| {
                        s.revision += 1;
                        s.error = None;
                        s.activity = Activity::Waiting;
                        s.manage = true;
                        if ready {
                            s.manager_filter.include(true);
                            s.select_package(pkg.clone());
                        } else {
                            s.add_pending_folder(pkg.clone(), true);
                            s.changing_package = Some(pkg.key());
                        }
                        cx.notify();
                    })?;
                    if ready { return Ok(None); }
                    pkg
                } else {
                    smol::unblock(move || source.open_development(&path)).await?
                };
                if let Action::Configure(previous) = &action {
                    anyhow::ensure!(pkg.id() == previous.id() && pkg.root == previous.root, "{}", t("Entry changed. Reopen the folder."));
                }
                let target = pkg.clone();
                let binding = smol::unblock(move || store.binding(&target)).await?;
                let choice = cx.update(|w, cx| choose(&pkg, &binding, adding, w, cx))?;
                let Some((mode, true)) = choice.await else { return Ok(None); };
                let python = match mode {
                    Mode::BrowsePython => {
                        let picker = cx.update(|_, cx| cx.prompt_for_paths(path_picker(false, false)))?;
                        let Some(path) = picker.await??.and_then(|paths| paths.into_iter().next()) else { return Ok(None); };
                        Some(path)
                    }
                    Mode::SavedPython => binding["pythonPath"].as_str().map(PathBuf::from),
                    _ => None,
                };
                let store = weak.update(cx, |s, cx| {
                    if let Some(current) = s.pending.iter_mut().find(|p| Some(&p.key) == s.changing_package.as_ref()).and_then(imports::Pending::package_mut) {
                        *current = pkg.clone();
                    }
                    s.begin_preparation(cx)
                })?;
                smol::unblock(move || {
                    store.set_development_environment(&pkg, mode != Mode::Managed, python.as_deref())?;
                    Ok(Some(pkg))
                }).await
            }.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let owner = s.changing_package.clone();
                match result {
                    Ok(package) => {
                        s.finish_preparation(None, None);
                        if let Some(package) = package {
                            Form::environment_changed(&package, cx);
                            if let Some(key) = &owner && s.pending.iter().any(|item| item.key == *key) {
                                s.complete_package(key, package);
                            } else {
                                s.reloaded(&package, cx);
                            }
                        }
                    }
                    Err(err) if owner.is_none() => {
                        s.activity = Activity::Idle;
                        manage::load_error(&err, w, cx);
                    }
                    Err(err) => s.finish_preparation(Some(err), Some(manage::Retry::Environment(action))),
                }
                cx.notify();
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, View, choices, mode_labels};
    use serde_json::{Value, json};

    #[test]
    fn short_environment_labels_preserve_the_selected_source_in_tooltips() {
        let path = "D:/Tools/.venv/Scripts/python.exe";
        let managed = json!({"mode":"managed", "interpreter":path});
        let local = json!({"mode":"local", "interpreter":path, "pythonPath":null});
        let custom = json!({"mode":"local", "interpreter":path, "pythonPath":path});
        assert_eq!(
            mode_labels(true, &managed),
            ("Managed", "Managed by Mocubie")
        );
        assert_eq!(mode_labels(true, &local), ("Local", "Local .venv"));
        assert_eq!(mode_labels(false, &local), ("Local", "Local node_modules"));
        assert_eq!(
            mode_labels(true, &custom),
            ("Custom", "Custom Python interpreter")
        );
    }

    #[test]
    fn selection_is_explicit_and_follows_the_runtime() {
        let python = json!({"mode":"local", "pythonPath":"/env/bin/python"});
        assert_eq!(
            choices(true, &python),
            (
                vec![
                    Mode::Managed,
                    Mode::Local,
                    Mode::SavedPython,
                    Mode::BrowsePython
                ],
                Mode::SavedPython
            )
        );
        assert_eq!(
            choices(false, &python),
            (vec![Mode::Managed, Mode::Local], Mode::Local)
        );
        assert_eq!(choices(true, &Value::Null).1, Mode::Managed);
        assert_eq!(choices(true, &json!({"mode":"local"})).1, Mode::Local);
    }
    #[test]
    fn preparing_one_package_preserves_cached_folders_and_allows_first_inspections() {
        let mut ready = View::default();
        let mut unseen = View::default();
        let request = ready.inspect(1, false, false).unwrap();
        ready.accept(request, Ok(json!({"status":"ready"})));
        assert!(ready.inspect(2, true, false).is_none());
        assert!(unseen.inspect(2, true, true).is_none());
        let request = unseen.inspect(2, true, false).unwrap();
        unseen.accept(request, Ok(json!({"status":"missing"})));
        assert_eq!(ready.binding().unwrap()["status"], "ready");
        assert_eq!(unseen.binding().unwrap()["status"], "missing");
        assert!(ready.inspect(2, false, false).is_some());
        assert_eq!(ready.binding().unwrap()["status"], "ready");
    }

    #[test]
    fn an_unchanged_environment_preserves_the_users_collapsed_panel() {
        let mut view = View::default();
        let missing = Ok(json!({"status":"missing", "mode":"managed"}));
        let request = view.inspect(1, false, false).unwrap();
        view.accept(request, missing.clone());
        view.collapsed = true;
        let request = view.inspect(2, false, false).unwrap();
        view.accept(request, missing);
        assert!(view.collapsed);
        let request = view.inspect(3, false, false).unwrap();
        view.accept(request, Err("unavailable".into()));
        assert!(!view.collapsed);
    }

    #[test]
    fn stale_inspections_cannot_replace_the_current_folder_or_hide_an_error() {
        let mut view = View {
            collapsed: true,
            ..View::default()
        };
        let stale = view.request;
        view.invalidate();
        view.accept(stale, Ok(json!({"status":"ready"})));
        assert!(view.snapshot.is_none());
        view.accept(view.request, Ok(json!({"status":"changed"})));
        assert!(!view.collapsed);
        assert_eq!(view.binding().unwrap()["status"], "changed");
    }
}
