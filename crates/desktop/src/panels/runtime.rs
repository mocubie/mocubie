//! Show the configured tools separately from package-local bindings.
use super::*;

pub(super) const PROGRAMS: [(&str, &str, &str); 2] =
    [("uv", "uvPath", "uv"), ("node", "nodePath", "Node.js")];

struct Environment {
    id: String,
    name: Value,
    runtime: String,
    path: String,
}

pub(super) struct RuntimeInfo {
    programs: [Result<(PathBuf, String), String>; 2],
    packages: Result<Vec<Environment>, String>,
}

fn version_number(version: &str) -> &str {
    version
        .trim()
        .trim_start_matches("uv ")
        .trim_start_matches('v')
        .split_whitespace()
        .next()
        .unwrap_or_default()
}

fn runtime_label(binding: &Value) -> String {
    let name = match binding["runtime"].as_str() {
        Some("python") => "Python",
        Some("nodejs") => "Node.js",
        Some(other) => other,
        None => return String::new(),
    };
    let version = text(&binding["version"]);
    format!("{name} {}", version_number(&version))
        .trim_end()
        .to_owned()
}

impl RuntimeInfo {
    fn read(store: &Store) -> Self {
        let programs = PROGRAMS
            .map(|(program, _, _)| store.program_version(program).map_err(|e| format!("{e:#}")));
        let packages = store
            .library_packages()
            .map(|(packages, _)| {
                packages
                    .into_iter()
                    .map(|p| {
                        let (runtime, path) = match store.binding(&p) {
                            Ok(value) => (runtime_label(&value), text(&value["interpreter"])),
                            Err(e) => (String::new(), format!("{e:#}")),
                        };
                        Environment {
                            id: p.id().to_owned(),
                            name: p.manifest["name"].clone(),
                            runtime,
                            path,
                        }
                    })
                    .collect()
            })
            .map_err(|e| format!("{e:#}"));
        Self { programs, packages }
    }
}

impl Settings {
    pub(super) fn detect(&mut self, cx: &mut Context<Self>) {
        self.detection += 1;
        let generation = self.detection;
        let store = self.store.clone();
        cx.spawn(async move |weak, cx| {
            let info = smol::unblock(move || RuntimeInfo::read(&store)).await;
            let _ = weak.update(cx, |s, cx| {
                if s.detection == generation {
                    s.info = Some(info);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_runtime(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.variables.save(&self.store, w, cx) {
            self.feedback = Some(Err(error));
            cx.notify();
            return;
        }
        for (i, (_, key, _)) in PROGRAMS.iter().enumerate() {
            let path = self.paths[i].read(cx).value().trim().to_owned();
            if !self.save(
                key,
                if path.is_empty() {
                    Value::Null
                } else {
                    json!(path)
                },
                cx,
            ) {
                return;
            }
        }
        if self.limits != Limits::read(&self.values) {
            if let Err(e) = self
                .store
                .set_queue_limits(Some(self.limits.total), Some(self.limits.gpu))
            {
                self.feedback = Some(Err(e.to_string()));
                cx.notify();
                return;
            }
            self.values[Limits::TOTAL] = json!(self.limits.total);
            self.values[Limits::GPU] = json!(self.limits.gpu);
        }
        self.info = None;
        self.detect(cx);
        cx.refresh_windows();
    }

    fn program(&self, i: usize, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let (program, key, title) = PROGRAMS[i];
        let edited =
            self.paths[i].read(cx).value().trim() != self.values[key].as_str().unwrap_or_default();
        let status = match self.info.as_ref().map(|info| &info.programs[i]) {
            _ if edited => note(t("Save to check"), cx).into_any_element(),
            None => note(t("Detecting…"), cx).into_any_element(),
            Some(Ok((path, version))) => {
                let tip = format!("{}\n{}", version.trim(), path.display());
                note(format!("v{}", version_number(version)), cx)
                    .id(("version", i))
                    .tooltip(move |w, cx| {
                        component::tooltip::Tooltip::new(tip.clone())
                            .max_w(px(480.))
                            .build(w, cx)
                    })
                    .into_any_element()
            }
            Some(Err(error)) => ui::one_line(
                ("program-error", i),
                if program == "node" {
                    format!(
                        "{} · ≥ {}",
                        t("Unavailable"),
                        mocubie_core::NODE_MIN_VERSION
                    )
                } else {
                    t("Not detected").into()
                },
                error.clone(),
                cx,
            )
            .text_color(cx.theme().danger)
            .into_any_element(),
        };
        v_flex()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .h(px(23.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(status),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(ui::path_input(("runtime-input", i), &self.paths[i], w, cx).flex_1())
                    .child(
                        button(("locate", i), Glyph::FolderOpen, t("Browse…")).on_click(
                            cx.listener(move |_, _, w, cx| {
                                let dialog = cx.prompt_for_paths(path_picker(false, false));
                                cx.spawn_in(w, async move |weak, cx| {
                                    if let Ok(Ok(Some(files))) = dialog.await
                                        && let Some(path) = files.first()
                                    {
                                        let _ = weak.update_in(cx, |s, w, cx| {
                                            s.paths[i].update(cx, |input, cx| {
                                                input.set_value(path.display().to_string(), w, cx)
                                            })
                                        });
                                    }
                                })
                                .detach();
                            }),
                        ),
                    ),
            )
    }

    fn environments(&self, cx: &mut Context<Self>) -> Div {
        let inactive = |label: &'static str| {
            settings_group(
                [h_flex()
                    .gap_3()
                    .child(icon(Glyph::Boxes).text_color(cx.theme().muted_foreground))
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_1()
                            .child(t("Package environments"))
                            .child(note(t(label), cx)),
                    )],
                cx,
            )
        };
        let packages = match self.info.as_ref().map(|info| &info.packages) {
            None => return inactive("Detecting…"),
            Some(Ok(packages)) if packages.is_empty() => return inactive("No installed packages"),
            Some(Ok(packages)) => packages,
            Some(Err(error)) => {
                return panel(cx)
                    .gap_1()
                    .p_3()
                    .child(t("Unable to read package environments"))
                    .child(ui::feedback("package-detection", error.clone(), true, cx));
            }
        };
        let mut runtimes = packages
            .iter()
            .map(|env| env.runtime.as_str())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        runtimes.sort_unstable();
        runtimes.dedup();
        let subtitle = if runtimes.is_empty() {
            t("Unknown").to_owned()
        } else {
            runtimes.join("  ·  ")
        };
        let body = self.environments_open.then(|| {
            let mut body = v_flex().min_w_0().px_3().py_1();
            for (i, env) in packages.iter().enumerate() {
                let name = display_text(&env.name);
                let name = if name.is_empty() {
                    env.id.clone()
                } else {
                    name
                };
                let tip = format!("{}\n{}", env.id, env.path);
                let missing = env.runtime.is_empty();
                let label = if missing {
                    t("Unknown").into()
                } else {
                    env.runtime.clone()
                };
                body = body.child(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .h(px(39.))
                        .when(i > 0, |d| d.border_t_1().border_color(cx.theme().border))
                        .child(
                            ui::one_line(("package-name", i), name, tip.clone(), cx)
                                .text_color(cx.theme().foreground)
                                .text_size(px(14.))
                                .flex_1(),
                        )
                        .child(
                            ui::one_line(("binding", i), label, tip, cx)
                                .when(missing, |v| v.text_color(cx.theme().warning)),
                        ),
                );
            }
            body
        });
        ui::Disclosure::new(
            "environments",
            Glyph::Boxes,
            t("Package environments"),
            subtitle,
        )
        .summary(badge(packages.len().to_string(), cx))
        .render(
            body,
            cx.listener(|s, _, _, cx| {
                s.environments_open = !s.environments_open;
                cx.notify()
            }),
            cx,
        )
    }

    pub(super) fn runtime_page(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let queue_note = t(
            "Desktop and command-line tasks share these limits. GPU tasks also count toward the total.",
        );
        let queue = settings_group(
            [self.limit_control(false, cx), self.limit_control(true, cx)],
            cx,
        );
        let tools = settings_group([self.program(0, w, cx), self.program(1, w, cx)], cx);
        let variables = self.variables.editor(w, cx);
        let group = |title: &'static str, description: &'static str, rows: Div| {
            v_flex()
                .min_w_0()
                .flex_shrink_0()
                .gap_2()
                .child(
                    v_flex()
                        .gap_1()
                        .child(heading(title).text_size(px(14.)))
                        .child(note(description, cx)),
                )
                .child(rows)
        };
        let save = button("save", Glyph::Save, t("Save settings"))
            .primary()
            .on_click(cx.listener(|s, _, w, cx| s.save_runtime(w, cx)));
        v_flex()
            .min_w_0()
            .flex_shrink_0()
            .gap_4()
            .child(group(t("Task queue"), queue_note, queue))
            .child(group(
                t("Local tools"),
                t("Python is installed and managed by uv."),
                tools,
            ))
            .child(variables)
            .child(h_flex().justify_end().child(save))
            .child(self.environments(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{runtime_label, version_number};
    use serde_json::{Value, json};
    #[test]
    fn tool_labels_keep_version_numbers_and_drop_build_metadata() {
        assert_eq!(
            version_number("uv 0.8.13 (ede75fe62 2025-08-21)\n"),
            "0.8.13"
        );
        assert_eq!(version_number("v22.23.2"), "22.23.2");
        assert_eq!(
            runtime_label(&json!({"runtime":"nodejs","version":"22.23.2"})),
            "Node.js 22.23.2"
        );
        assert_eq!(runtime_label(&Value::Null), "");
    }
}
