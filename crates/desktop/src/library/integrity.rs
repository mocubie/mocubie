//! Show differences against the installation receipt without loading every
//! row into the window. Only distributed files are checked.
use super::*;

struct Report {
    files: u64,
    valid: bool,
    changes: Vec<(&'static str, String)>,
}

impl Report {
    fn read(value: &Value) -> Self {
        let mut changes = Vec::new();
        for (field, label) in [
            ("missing", "Missing file"),
            ("modified", "Modified"),
            ("added", "Added"),
            ("unreadable", "Unreadable"),
        ] {
            changes.extend(array(&value[field]).iter().map(|v| (label, text(v))));
        }
        Self {
            files: value["files"].as_u64().unwrap_or_default(),
            valid: value["valid"] == true && changes.is_empty(),
            changes,
        }
    }

    fn show(self, caption: &str, w: &mut Window, cx: &mut App) {
        let title = t(if self.valid {
            "Package files verified"
        } else {
            "Package integrity check failed"
        });
        let detail = if self.valid {
            t("All {count} files match the installation record.")
                .replace("{count}", &self.files.to_string())
        } else {
            t("Files to review · {count}").replace("{count}", &self.changes.len().to_string())
        };
        let changes = Arc::new(self.changes);
        let width = (w.bounds().size.width - px(48.)).min(px(596.));
        let height = (w.bounds().size.height - px(260.)).min(px(36. * changes.len().min(9) as f32));
        drop(
            dialog::prompt(title, &format!("{caption}\n{detail}")).choose(
                w,
                cx,
                t("Close"),
                move |dialog, footer, _: &dialog::Reply<()>, _| {
                    if changes.is_empty() {
                        return dialog.footer(footer);
                    }
                    let rows = changes.clone();
                    let list =
                        uniform_list("integrity-changes", rows.len(), move |range, _, cx| {
                            range
                                .map(|index| {
                                    let (label, path) = &rows[index];
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .h(px(36.))
                                        .gap_2()
                                        .border_b_1()
                                        .border_color(cx.theme().border)
                                        .child(
                                            note(t(label), cx)
                                                .w(px(96.))
                                                .flex_shrink_0()
                                                .text_color(cx.theme().warning),
                                        )
                                        .child(
                                            ui::path_line(("change", index), path.clone(), cx)
                                                .flex_1()
                                                .text_color(cx.theme().foreground),
                                        )
                                })
                                .collect()
                        })
                        .w_full()
                        .h(height);
                    let copy = changes.clone();
                    dialog.w(width).child(list).footer(footer.child(
                        button("copy-integrity", Glyph::Copy, t("Copy report")).on_click(
                            move |_, _, cx| {
                                let report = copy
                                    .iter()
                                    .map(|(label, path)| format!("{}\t{path}", t(label)))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                cx.write_to_clipboard(ClipboardItem::new_string(report));
                            },
                        ),
                    ))
                },
            ),
        );
    }
}

impl Library {
    // A missing or damaged manifest prevents opening the app. The receipt
    // remains usable without creating a runnable Package from those files.
    pub(super) fn unavailable_rows(&self, width: Pixels, cx: &mut Context<Self>) -> Vec<Div> {
        self.unavailable
            .iter()
            .enumerate()
            .map(|(index, pkg)| {
                let id = pkg.id().to_owned();
                let target = id.clone();
                let package = pkg.clone();
                let identity = h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(icon(Glyph::CircleAlert).text_color(cx.theme().warning))
                    .child(
                        ui::one_line(("invalid-package", index), id.clone(), id.clone(), cx)
                            .flex_1()
                            .text_color(cx.theme().foreground)
                            .text_ellipsis_middle(),
                    );
                let actions = h_flex()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .child(
                        packages::action(
                            ("repair-unavailable", index),
                            Glyph::RotateCcw,
                            t("Repair from original ZIP"),
                            cx,
                        )
                        .disabled(self.processing())
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.choose_archive(Some(target.clone()), w, cx)
                        })),
                    )
                    .child(
                        packages::action(
                            ("verify-unavailable", index),
                            Glyph::ShieldCheck,
                            t("Verify integrity"),
                            cx,
                        )
                        .disabled(self.processing())
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.verify_package(&id, None, w, cx)),
                        ),
                    )
                    .child(
                        packages::uninstall_button(("uninstall-unavailable", index), cx)
                            .disabled(self.processing() || !pkg.can_uninstall())
                            .when(!pkg.can_uninstall(), |button| {
                                button.tooltip(t("Cannot verify the installation record."))
                            })
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.remove_unavailable(package.clone(), w, cx)
                            })),
                    );
                let row = if width < px(270.) {
                    v_flex().gap_1().child(identity).child(actions.self_end())
                } else {
                    h_flex().gap_1().child(identity.flex_1()).child(actions)
                }
                .min_w_0()
                .flex_shrink_0()
                .p_2();
                v_flex()
                    .min_w_0()
                    .flex_shrink_0()
                    .child(row)
                    .children(self.package_status(pkg.id(), cx))
            })
            .collect()
    }

    pub(super) fn review_residue(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.review.is_some() {
            return;
        }
        self.activity = Activity::Waiting;
        cx.notify();
        let store = self.store.clone();
        cx.spawn_in(w, async move |weak, cx| {
            let result: anyhow::Result<()> = async {
                let query = store.clone();
                let plan = manage::check_with_progress(&weak, cx, Activity::CheckingResidue, move || {
                    query.preview_package_cleanup()
                }).await?;
                let count = plan["count"].as_u64().unwrap_or_default();
                let title = t("Review leftover package files");
                let detail = t("{count} folders · {size} logical size · {skipped} unverified items kept")
                    .replace("{count}", &count.to_string())
                    .replace("{size}", &ui::bytes(plan["bytes"].as_u64()))
                    .replace("{skipped}", &text(&plan["skipped"]));
                weak.update(cx, |s, cx| {
                    s.activity = Activity::Waiting;
                    cx.notify();
                })?;
                if count == 0 {
                    let close = cx.update(|w, cx| {
                        let prompt = dialog::prompt(title, &format!("{}\n{detail}", t("No leftover package files can be safely removed.")));
                        prompt.ask(w, cx, t("Close"), &[])
                    })?;
                    close.await;
                    return Ok(());
                }
                let answer = cx.update(|w, cx| {
                    let prompt = dialog::prompt(title, &format!("{}\n{detail}",
                        t("Delete verified leftovers from interrupted installations and replaced environments? Active packages and app data will be kept.")));
                    prompt.confirm(w, cx, t("Clean up"), dialog::Danger)
                })?;
                if answer.await {
                    weak.update(cx, |s, cx| {
                        s.revision += 1;
                        s.error = None;
                        cx.notify();
                    })?;
                    manage::check_with_progress(&weak, cx, Activity::CleaningResidue, move || {
                        store.clean_packages_checked(&text(&plan["token"]))
                    }).await?;
                }
                Ok(())
            }.await;
            let _ = weak.update(cx, |s, cx| {
                s.activity = Activity::Idle;
                if let Err(err) = result {
                    s.error = Some(format!("{err:#}"));
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn verify_package(
        &mut self,
        id: &str,
        pkg: Option<&Package>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || pkg.is_some_and(|p| p.development) {
            return;
        }
        let caption = pkg.map_or_else(
            || id.to_owned(),
            |package| {
                format!(
                    "{}  ·  {}",
                    display_text(&package.manifest["name"]),
                    text(&package.manifest["version"])
                )
            },
        );
        let id = id.to_owned();
        let pkg = pkg.cloned();
        self.activity = Activity::Waiting;
        self.changing_package = Some(id.clone());
        let task = mocubie_core::Preparation::default();
        self.preparation = Some(task.clone());
        let store = self.store.clone().with_preparation(task);
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let report = manage::check_with_progress(&weak, cx, Activity::Verifying, move || {
                match pkg {
                    Some(package) => store.verify_package(&package),
                    None => store.verify_installed(&id),
                }
                .map(|v| Report::read(&v))
            })
            .await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.activity = Activity::Idle;
                let owner = s.changing_package.take();
                if s.preparation.take().is_some_and(|task| task.cancelled()) {
                    cx.notify();
                    return;
                }
                match report {
                    Ok(report) => {
                        if let Some(key) = owner
                            && matches!(s.failures.get(&key), Some((_, None)))
                        {
                            s.failures.remove(&key);
                        }
                        report.show(&caption, w, cx);
                    }
                    Err(err) => {
                        if let Some(key) = owner {
                            s.failures.insert(key, (format!("{err:#}"), None));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::Report;
    use serde_json::json;

    #[test]
    fn verified_files_and_each_kind_of_change_use_the_same_report() {
        let ok = Report::read(&json!({"valid":true,"files":14}));
        assert!(ok.valid);
        assert_eq!(ok.files, 14);
        assert!(ok.changes.is_empty());
        let changed = Report::read(&json!({
            "valid":false, "files":12,
            "unreadable":["private"], "modified":["app.py"], "missing":["a", "b"],
            "added":["new/file"]
        }));
        assert!(!changed.valid);
        assert_eq!(
            changed.changes,
            [
                ("Missing file", "a".into()),
                ("Missing file", "b".into()),
                ("Modified", "app.py".into()),
                ("Added", "new/file".into()),
                ("Unreadable", "private".into()),
            ]
        );
    }
}
