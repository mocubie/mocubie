//! An entry can need optional package components before any provider can run.
//! Installation is a separate user decision and never submits the draft.
use super::*;
use mocubie_core::{Preparation, PreparationPhase, download_estimate};

fn component_names(manifest: &Value, groups: &[String]) -> String {
    groups
        .iter()
        .map(|id| {
            manifest["dependencies"][id]["name"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(id)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Form {
    pub(super) fn invalidate_providers(&mut self, pending_only: bool) {
        for field in &mut self.fields {
            for p in [&mut field.provider, &mut field.derive]
                .into_iter()
                .flatten()
            {
                if p.loading || !pending_only {
                    self.generation += 1;
                    p.generation = self.generation;
                    p.loading = false;
                    p.refresh = true;
                }
            }
        }
    }

    pub(super) fn refresh_on_activation(&mut self, cx: &mut Context<Self>) {
        let (store, pkg, id) = (self.store.clone(), self.pkg.clone(), self.id.clone());
        let requires = !array(&self.entry()["requires"]).is_empty();
        // Replacing this task drops any pending reply from an earlier activation.
        self.activation = Some(cx.spawn(async move |weak, cx| {
            let (binding, settings, presets) = smol::unblock(move || {
                let binding = requires.then(|| store.binding(&pkg));
                let settings = shared_settings(&store, &pkg);
                let presets = store
                    .app_state(&pkg, &id)
                    .map(|mut state| state["presets"].take());
                (binding, settings, presets)
            })
            .await;
            let _ = weak.update(cx, |s, cx| {
                s.activation = None;
                if let Some(binding) = binding {
                    s.apply_binding(binding);
                }
                s.settings = settings;
                if let Ok(presets) = presets {
                    s.presets = presets;
                }
                s.retry_failed_queries();
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_binding(&mut self) {
        self.activation = None;
        if array(&self.entry()["requires"]).is_empty() {
            self.binding = Value::Null;
            return;
        }
        self.apply_binding(self.store.binding(&self.pkg));
    }

    fn apply_binding(&mut self, binding: anyhow::Result<Value>) {
        match binding {
            Ok(binding) if binding != self.binding => {
                self.binding = binding;
                // Keep the draft, but discard replies from the old interpreter.
                self.invalidate_providers(false);
            }
            Ok(_) => {}
            Err(err) => self.message = Some(FormNotice::Error(format!("{err:#}"))),
        }
    }

    pub(super) fn component_footer(&self, missing: &[String], cx: &mut Context<Self>) -> Div {
        let footer = v_flex().min_w_0().gap_2();
        if let Some(task) = &self.installing {
            let status = ui::preparation_label(task);
            return footer
                .child(ui::one_line("install-progress", status.clone(), status, cx))
                .child(
                    action_button("cancel-install")
                        .icon(icon(Glyph::Square))
                        .label(t("Cancel installation"))
                        .disabled(
                            task.cancelled()
                                || task.progress().phase == PreparationPhase::Verifying,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(task) = &s.installing {
                                task.cancel();
                                cx.notify();
                            }
                        })),
                );
        }
        if self.paths.pending()
            || missing.is_empty()
            || self.busy()
            || self.pkg.locale() != cx.global::<Desktop>().locale
        {
            return footer.child(self.action(cx));
        }

        let names = component_names(&self.pkg.manifest, missing);
        let label = format!("{} · {names}", t("Missing components"));
        let size = download_estimate(&self.pkg.manifest, missing, false);
        let mut install = action_button("install-components")
            .primary()
            .icon(icon(Glyph::Download))
            .label(t("Install components"))
            .disabled(
                self.reloading.is_some()
                    || self.checking_environment
                    || cx.global::<Desktop>().maintenance,
            )
            .on_click(cx.listener(|s, _, w, cx| s.primary(w, cx)));
        if let Some(bytes) = size {
            install = install.tooltip(ui::download_label(bytes));
        }
        footer
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(icon(Glyph::PackagePlus).text_color(cx.theme().muted_foreground))
                    .child(
                        ui::one_line("missing-components", label.clone(), label, cx)
                            .text_color(cx.theme().foreground),
                    ),
            )
            .child(install)
    }

    pub(super) fn confirm_components(
        &mut self,
        missing: Vec<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_continue(w, cx) || self.checking_environment {
            return;
        }
        let names = component_names(&self.pkg.manifest, &missing);
        let mut detail = t("{app} requires {components}.")
            .replace("{app}", &self.title)
            .replace("{components}", &names);
        if let Some(bytes) = download_estimate(&self.pkg.manifest, &missing, false) {
            detail.push('\n');
            detail.push_str(&ui::download_label(bytes));
        }
        detail.push('\n');
        detail.push_str(t("You can cancel installation. Your inputs will be kept and the app will wait for you to run it."));
        let answer = dialog::prompt(t("Install components"), &detail).confirm(
            w,
            cx,
            t("Install"),
            dialog::Primary,
        );
        cx.spawn_in(w, async move |weak, cx| {
            if !answer.await {
                return;
            }
            let _ = weak.update_in(cx, |s, w, cx| {
                if !s.can_continue(w, cx) || s.checking_environment {
                    return;
                }
                s.refresh_binding();
                if s.paths.pending() || s.snapshot(cx).missing != missing {
                    cx.notify();
                    return;
                }
                let pkg = s.pkg.clone();
                let task = Preparation::default();
                let store = s.store.clone().with_preparation(task.clone());
                s.installing = Some(task.clone());
                s.message = None;
                cx.notify();
                s.run_preparation(
                    task.clone(),
                    move || store.prepare_groups(&pkg, &missing),
                    move |s, result, _, cx| {
                        s.installing = None;
                        s.refresh_binding();
                        match result {
                            Ok(()) => {
                                let pkg = s.pkg.clone();
                                cx.defer(move |cx| {
                                    Self::environment_changed(&pkg, cx);
                                    if let Some(library) = cx.global::<Desktop>().library.clone() {
                                        let _ =
                                            library.update(cx, |v, cx| v.components_changed(cx));
                                    }
                                });
                            }
                            Err(_) if task.cancelled() => {}
                            Err(err) => s.message = Some(FormNotice::Error(format!("{err:#}"))),
                        }
                    },
                    w,
                    cx,
                );
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{component_names, json};

    #[test]
    fn component_notice_uses_display_names_with_an_id_fallback() {
        let m = json!({"dependencies":{"extra":{"name":"Extra tools"},"other":{}}});
        assert_eq!(
            component_names(&m, &["extra".into(), "other".into()]),
            "Extra tools, other"
        );
    }
}
