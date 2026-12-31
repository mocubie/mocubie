use super::*;
use mocubie_core::{DevelopmentFolder, Usage};

#[derive(Default)]
pub(super) struct Storage {
    advanced: bool,
    show_closed: bool,
    closed: Vec<DevelopmentFolder>,
    show_migrations: bool,
    migrations: Vec<Value>,
    reviewing: Option<String>,
    scanning: bool,
    available: [bool; PATHS.len()],
    links: Option<bool>,
    usage: Option<Usage>,
    error: Option<String>,
    notice: Option<&'static str>,
    changes: Value,
    plan: Option<Value>,
    action: Option<&'static str>,
    cancel: Option<Arc<AtomicBool>>,
}

const PATHS: [(&str, &str); 6] = [
    ("root", "Storage root"),
    ("packages", "Packages"),
    ("data", "Data"),
    ("uvCache", "uv cache"),
    ("npmCache", "npm cache"),
    ("temp", "Temporary files"),
];

fn label(key: &str) -> &str {
    PATHS
        .iter()
        .find(|p| p.0 == key)
        .map(|p| t(p.1))
        .unwrap_or(key)
}
use crate::ui::bytes;

impl Storage {
    pub(super) fn scanning(&self) -> bool {
        self.scanning
    }
    pub(super) fn status(&self) -> Option<(String, bool)> {
        if let Some(error) = &self.error {
            return Some((error.clone(), true));
        }
        self.notice.map(|msg| (t(msg).to_owned(), false))
    }
}

impl Settings {
    pub(super) fn scan_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage.scanning || self.storage.action.is_some() {
            return;
        }
        self.storage.scanning = true;
        self.storage.error = None;
        let host = self.store.clone();
        cx.spawn(async move |weak, cx| {
            let (links, usage, closed, migrations, available) = smol::unblock(move || {
                (
                    host.supports_hardlinks(),
                    host.usage(),
                    host.closed_development(),
                    host.migration_copies(),
                    [
                        &host.root,
                        &host.packages,
                        &host.data,
                        &host.uv_cache,
                        &host.npm_cache,
                        &host.temp,
                    ]
                    .map(|path| path.exists()),
                )
            })
            .await;
            let _ = weak.update(cx, |s, cx| {
                s.storage.scanning = false;
                s.storage.available = available;
                s.storage.links = links.as_ref().ok().copied();
                s.storage.error = links
                    .err()
                    .or_else(|| closed.as_ref().err().map(|e| anyhow::anyhow!("{e:#}")))
                    .or_else(|| migrations.as_ref().err().map(|e| anyhow::anyhow!("{e:#}")))
                    .or_else(|| usage.as_ref().err().map(|e| anyhow::anyhow!("{e:#}")))
                    .map(|e| format!("{e:#}"))
                    .or_else(|| s.storage.error.take());
                s.storage.closed = closed.unwrap_or_default();
                s.storage.migrations = migrations.unwrap_or_default();
                s.storage.usage = usage.ok();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn edit_path(&mut self, key: &str, path: Value, cx: &mut Context<Self>) {
        self.storage.error = None;
        self.storage.notice = None;
        self.storage.plan = None;
        self.storage.changes[key] = path;
        if self.storage.changes[key] == self.store.storage_config()[key] {
            self.storage
                .changes
                .as_object_mut()
                .unwrap()
                .shift_remove(key);
        }
        cx.notify();
    }
    fn browse_storage(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(path_picker(true, false));
        cx.spawn(async move |weak, cx| {
            let result = dialog.await;
            let _ = weak.update(cx, |s, cx| {
                if let Ok(Ok(Some(paths))) = result
                    && let Some(path) = paths.first()
                    && s.storage.action.is_none()
                {
                    s.edit_path(key, json!(path), cx);
                }
            });
        })
        .detach();
    }
    fn local_cache(&mut self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        self.storage.action = Some("Checking locations…");
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = smol::unblock(move || store.local_uv_cache()).await;
            let _ = weak.update(cx, |s, cx| {
                s.storage.action = None;
                match result {
                    Ok(path) => s.edit_path("uvCache", json!(path), cx),
                    Err(e) => s.storage.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn preview(&mut self, cx: &mut Context<Self>) {
        self.storage.action = Some("Checking locations…");
        self.storage.error = None;
        let store = self.store.clone();
        let changes = self.storage.changes.clone();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let plan = smol::unblock(move || store.storage_plan(&changes)).await;
            let _ = weak.update(cx, |s, cx| {
                s.storage.action = None;
                match plan {
                    Ok(p) => s.storage.plan = Some(p),
                    Err(e) => s.storage.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn confirm(&self, op: Operation, w: &mut Window, cx: &mut Context<Self>) {
        let (title, description) = match &op {
            Operation::MigrationCleanup(plan) => (
                "Clean up",
                if plan["interrupted"] == true {
                    "Delete the verified partial copies from this interrupted migration? The active library will be kept."
                } else {
                    "Confirm that your new library works before deleting these old copies. This removes the verified duplicate packages, environments, settings and data. The active library and caches will be kept."
                },
            ),
            Operation::Development(_) => (
                "Clean up",
                "Permanently delete this development copy’s managed environment, settings, credentials, presets and app data, including models stored there. Source files, local environments, installed packages, external folders, shared caches and run history are kept.",
            ),
            Operation::Clean => (
                "Clear cache",
                "Only unused private caches will be cleared. Installed environments, models and shared caches are kept.",
            ),
            Operation::Apply => (
                "Apply changes",
                "Use the new paths for future operations. Shared caches will not be moved or cleaned.",
            ),
            Operation::Switch => (
                "Use new location",
                "Read the library at the new location without copying packages or data. The previous library stays in place.",
            ),
            Operation::Migrate => (
                "Migrate existing data",
                "Copy and verify packages and data, then rebuild affected environments. Downloads may be required. The original files will be kept.",
            ),
        };
        let variant = if matches!(
            op,
            Operation::Clean | Operation::Development(_) | Operation::MigrationCleanup(_)
        ) {
            dialog::Danger
        } else {
            dialog::Primary
        };
        let heading = match &op {
            Operation::Development(folder) => t("Clean up development copy “{name}”?")
                .replace("{name}", &development_label(folder)),
            _ => t(title).to_owned(),
        };
        let mut detail = t(description).to_owned();
        if let Operation::MigrationCleanup(plan) = &op {
            detail.push_str("\n\n");
            detail.push_str(
                &t("{count} files · {size} logical size · {skipped} unverified groups kept")
                    .replace("{count}", &plan["files"].to_string())
                    .replace("{size}", &bytes(plan["bytes"].as_u64()))
                    .replace("{skipped}", &plan["skipped"].to_string()),
            );
            for path in array(&plan["locations"]).iter().filter_map(Value::as_str) {
                detail.push('\n');
                detail.push_str(path);
            }
        }
        let answer = dialog::prompt(&heading, &detail).confirm(w, cx, t(title), variant);
        cx.spawn_in(w, async move |weak, cx| {
            if answer.await {
                let _ = weak.update_in(cx, |s, w, cx| s.apply_storage(op, w, cx));
            }
        })
        .detach();
    }
    fn apply_storage(&mut self, op: Operation, w: &mut Window, cx: &mut Context<Self>) {
        let desktop = cx.global::<Desktop>();
        if desktop.maintenance
            || self.storage.scanning
            || self.storage.action.is_some()
            || self.storage.reviewing.is_some()
        {
            return;
        }
        if desktop
            .library
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .is_some_and(|v| v.read(cx).busy())
            || desktop
                .sessions
                .iter()
                .filter_map(WeakEntity::upgrade)
                .any(|v| {
                    let form = v.read(cx);
                    form.busy()
                        || form.installing.is_some()
                        || form.window.is_some()
                            && match &op {
                                Operation::Clean => false,
                                Operation::Development(folder) => {
                                    form.pkg.development
                                        && form.pkg.id() == folder.id
                                        && folder.path == form.pkg.root
                                }
                                _ => true,
                            }
                })
        {
            self.storage.error = Some(
                t(if matches!(op, Operation::Development(_)) {
                    "Finish active tasks and close this development copy’s windows first."
                } else {
                    "Finish active tasks and close app windows before changing storage."
                })
                .into(),
            );
            cx.notify();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.storage.cancel = matches!(op, Operation::Migrate).then(|| cancel.clone());
        let cleaning_development = matches!(op, Operation::Development(_));
        let cleaning_migration = matches!(op, Operation::MigrationCleanup(_));
        self.storage.action = Some(match &op {
            Operation::MigrationCleanup(_) => "Removing verified migration copies…",
            Operation::Development(_) => "Cleaning up development data…",
            Operation::Migrate => "Migrating data and rebuilding environments…",
            Operation::Apply => "Updating storage…",
            Operation::Switch => "Switching library…",
            Operation::Clean => "Clearing cache…",
        });
        self.storage.error = None;
        self.storage.notice = None;
        let store = self.store.clone();
        let changes = self.storage.changes.clone();
        if matches!(
            op,
            Operation::Switch | Operation::Apply | Operation::Migrate
        ) {
            sizing::flush(cx);
        }
        cx.global_mut::<Desktop>().maintenance = true;
        cx.refresh_windows();
        cx.spawn_in(w, async move |weak, cx| {
            let result = smol::unblock(move || match op {
                Operation::MigrationCleanup(plan) => store.clean_migration(&plan).map(|_| None),
                Operation::Development(folder) => store.clean_development(&folder).map(|_| None),
                Operation::Clean => store.clear_cache().map(|_| None),
                Operation::Switch | Operation::Apply => store.switch(&changes).map(Some),
                Operation::Migrate => store.migrate(&changes, &cancel).map(Some),
            })
            .await;
            let _ = cx.update(|_, cx| {
                cx.global_mut::<Desktop>().maintenance = false;
                cx.refresh_windows();
            });
            let _ = weak.update_in(cx, |s, w, cx| {
                s.storage.action = None;
                s.storage.cancel = None;
                match result {
                    Ok(next) => {
                        if let Some(next) = next {
                            s.store = next;
                            s.storage = Storage::default();
                            s.values = s.store.preferences().unwrap_or_default();
                            sizing::restore(&s.store, &s.values, cx);
                            cx.global_mut::<Desktop>().completion_notices =
                                s.values["completionNotices"] != false;
                            cx.global_mut::<Desktop>().appearance = ui::Appearance::read(&s.values);
                            s.limits = super::Limits::read(&s.values);
                            for (i, (_, key, _)) in runtime::PROGRAMS.iter().enumerate() {
                                s.paths[i].update(cx, |input, cx| {
                                    input.set_value(text(&s.values[*key]), w, cx)
                                });
                            }
                            s.apply_language(w, cx);
                            s.languages = languages(&[], &s.values);
                            #[cfg(windows)]
                            acrylic::restore(&s.values, cx);
                            set_theme(w.appearance(), cx);
                            if let Some(library) = cx
                                .global::<Desktop>()
                                .library
                                .as_ref()
                                .and_then(WeakEntity::upgrade)
                            {
                                library.update(cx, |v, cx| {
                                    v.reload_storage(s.store.clone(), &s.values, cx)
                                });
                            }
                            if let Some((_, tasks)) = cx.global::<Desktop>().tasks.clone()
                                && let Some(tasks) = tasks.upgrade()
                            {
                                tasks.update(cx, |v, cx| {
                                    v.store = s.store.clone();
                                    v.names = Default::default();
                                    v.records.clear();
                                    v.reload(cx);
                                    cx.notify()
                                });
                            }
                            s.storage.notice = Some("Storage updated");
                            s.info = None;
                            s.detect(cx);
                        } else if cleaning_development {
                            if let Some(library) = cx.global::<Desktop>().library.clone() {
                                let _ = library.update(cx, |v, cx| v.refresh_visibility(cx));
                            }
                            s.storage.notice =
                                Some("Managed environment and development data removed");
                        } else if cleaning_migration {
                            s.storage.notice = Some("Verified migration copies removed");
                        } else {
                            s.storage.notice = Some("Cache cleared");
                        }
                        s.scan_storage(cx);
                    }
                    Err(e) if cleaning_migration => {
                        s.scan_storage(cx);
                        s.storage.error = Some(format!("{e:#}"));
                    }
                    Err(e) => s.storage.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn storage_row(&self, index: usize, path: &Path, compact: bool, cx: &mut Context<Self>) -> Div {
        let (key, name) = PATHS[index];
        let path = path.to_owned();
        let change = self.storage.changes.get(key);
        let overridden = change
            .unwrap_or(&self.store.storage_config()[key])
            .is_string();
        let mut row = h_flex()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(t(name))
                    .font_weight(FontWeight::MEDIUM),
            )
            .when(index != 0 && overridden, |v| {
                v.child(
                    Button::new(("reset-dir", index))
                        .icon(icon(Glyph::RefreshCw))
                        .tooltip(t("Follow root"))
                        .when(!compact, |b| b.label(t("Follow root")))
                        .ghost()
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.edit_path(key, Value::Null, cx)),
                        ),
                )
            })
            .child(
                Button::new(("reveal-dir", index))
                    .h(px(32.))
                    .ghost()
                    .icon(icon(Glyph::FolderOpen))
                    .disabled(!self.storage.available[index])
                    .tooltip(t("Open"))
                    .on_click({
                        let dir = path.clone();
                        move |_, _, cx| cx.open_with_system(&dir)
                    }),
            );
        row = row.child(
            Button::new(("pick-dir", index))
                .h(px(32.))
                .when(!compact, |b| b.label(t("Change location")))
                .when(compact, |b| {
                    b.icon(icon(Glyph::FolderCog)).tooltip(t("Change location"))
                })
                .on_click(cx.listener(move |s, _, _, cx| s.browse_storage(key, cx))),
        );
        v_flex()
            .min_w_0()
            .gap_1()
            .child(row)
            .child(ui::path_line(
                ("storage-path", index),
                path.display().to_string(),
                cx,
            ))
            .when_some(change, |v, next| {
                v.child(
                    ui::path_line(
                        ("next-path", index),
                        format!("→ {}", next.as_str().unwrap_or(t("Follow root"))),
                        cx,
                    )
                    .text_color(emphasis(cx)),
                )
            })
            .when(key == "uvCache", |v| {
                v.child(
                    h_flex().child(
                        button("local-cache", Glyph::HardDrive, t("Use local uv cache"))
                            .ghost()
                            .on_click(cx.listener(|s, _, _, cx| s.local_cache(cx))),
                    ),
                )
            })
    }
    pub(super) fn storage_page(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let mut page = v_flex().min_w_0().gap_4().flex_shrink_0();
        let state = &self.storage;
        if let Some(action) = state.action {
            page = panel(cx)
                .p_4()
                .gap_3()
                .flex_shrink_0()
                .child(note(t(action), cx));
            if let Some(stop) = &state.cancel {
                let stop = stop.clone();
                let pending = stop.load(Ordering::Acquire);
                page = page.child(
                    h_flex().child(
                        button("cancel-migration", Glyph::Square, t("Cancel"))
                            .disabled(pending)
                            .on_click(move |_, _, cx| {
                                stop.store(true, Ordering::Release);
                                cx.refresh_windows();
                            }),
                    ),
                );
                if pending {
                    page = page.child(note(t("Cancelling after the current step…"), cx));
                }
            }
            return page;
        }
        if entries(&state.changes).next().is_some() {
            let mut review = panel(cx).flex_shrink_0().p_4().gap_3();
            let mut buttons = h_flex().gap_2().justify_end().flex_wrap().child(
                Button::new("revert")
                    .h(px(32.))
                    .label(t("Discard changes"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.storage.changes = Value::Null;
                        s.storage.plan = None;
                        s.storage.error = None;
                        cx.notify();
                    })),
            );
            if let Some(plan) = &state.plan {
                review = review.child(heading(t("Review storage changes")));
                for item in array(&plan["changes"]) {
                    let key = text(&item["key"]);
                    review = review.child(
                        v_flex()
                            .min_w_0()
                            .child(label(&key).to_owned())
                            .child(ui::path_line(
                                format!("from-{key}"),
                                text(&item["from"]),
                                cx,
                            ))
                            .child(
                                ui::path_line(
                                    format!("to-{key}"),
                                    format!("→ {}", text(&item["to"])),
                                    cx,
                                )
                                .text_color(emphasis(cx)),
                            ),
                    );
                }
                for k in array(&plan["overrides"]).iter().filter_map(Value::as_str) {
                    review = review.child(ui::path_line(
                        format!("override-{k}"),
                        format!(
                            "{} · {}  {}",
                            t("Override"),
                            label(k),
                            text(&plan["config"][k])
                        ),
                        cx,
                    ));
                }
                if !array(&plan["changes"])
                    .iter()
                    .any(|v| matches!(v["key"].as_str(), Some("root" | "packages" | "data")))
                {
                    review = review.child(note(t("Use the new paths for future operations. Shared caches will not be moved or cleaned."),cx));
                    buttons = buttons.child(
                        Button::new("apply")
                            .h(px(32.))
                            .primary()
                            .label(t("Apply changes"))
                            .disabled(state.scanning)
                            .on_click(
                                cx.listener(|s, _, w, cx| s.confirm(Operation::Apply, w, cx)),
                            ),
                    );
                } else {
                    let rebuild = array(&plan["rebuild"]).iter().map(text).collect::<Vec<_>>();
                    if let Some(error) = plan["migrationError"].as_str() {
                        review =
                            review.child(note(error.to_owned(), cx).text_color(cx.theme().danger));
                    } else {
                        review = review.child(note(
                            format!(
                                "{}  {}",
                                t("Estimated copy size"),
                                bytes(plan["copyBytes"].as_u64())
                            ),
                            cx,
                        ));
                    }
                    if !rebuild.is_empty() {
                        review = review.child(note(
                            format!(
                                "{}  {}",
                                t("Rebuild and possibly download dependencies"),
                                rebuild.join(", ")
                            ),
                            cx,
                        ));
                    }
                    buttons = buttons
                        .child(
                            Button::new("switch")
                                .h(px(32.))
                                .label(t("Use new location"))
                                .disabled(state.scanning)
                                .on_click(
                                    cx.listener(|s, _, w, cx| s.confirm(Operation::Switch, w, cx)),
                                ),
                        )
                        .child(
                            Button::new("migrate")
                                .h(px(32.))
                                .primary()
                                .label(t("Migrate existing data"))
                                .disabled(state.scanning || plan.get("migrationError").is_some())
                                .on_click(
                                    cx.listener(|s, _, w, cx| s.confirm(Operation::Migrate, w, cx)),
                                ),
                        );
                }
            } else {
                buttons = buttons.child(
                    Button::new("preview")
                        .h(px(32.))
                        .primary()
                        .label(t("Review storage changes"))
                        .disabled(state.scanning)
                        .on_click(cx.listener(|s, _, _, cx| s.preview(cx))),
                );
            }
            page = page.child(review.child(buttons));
        }
        let stats = state.usage.as_ref();
        let store = &self.store;
        let links = match state.links {
            Some(true) => "Hard links supported",
            Some(false) => "May copy files",
            None => "Unknown",
        };
        let root = self.storage_row(0, &store.root, compact, cx);
        let metric = |name: &'static str, value: Option<u64>, inline: bool| {
            let row = if inline {
                h_flex().justify_between()
            } else {
                v_flex().flex_1()
            };
            row.min_w_0().gap_1().child(note(t(name), cx)).child(
                heading(if state.scanning {
                    "…".to_owned()
                } else {
                    bytes(value)
                })
                .text_size(px(if compact { 14. } else { 16. })),
            )
        };
        let metrics = if compact { v_flex() } else { h_flex() }
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(metric(
                "Free space",
                stats.and_then(|s| s.available),
                compact,
            ))
            .child(metric("Logical size", stats.map(|s| s.logical), compact))
            .child(metric(
                "Estimated on disk",
                stats.and_then(|s| s.allocated),
                compact,
            ));
        let usage = h_flex().gap_3().child(metrics).child(
            Button::new("rescan")
                .size(px(32.))
                .ghost()
                .icon(icon(Glyph::RefreshCw))
                .disabled(state.scanning)
                .tooltip(t("Refresh"))
                .on_click(cx.listener(|s, _, _, cx| s.scan_storage(cx))),
        );
        let reuse = setting(Glyph::Link2, t("Python dependency reuse"), cx)
            .w_full()
            .id("dependency-reuse")
            .child(note(t(links), cx).when(state.links == Some(false), |v| {
                v.text_color(cx.theme().warning)
            }))
            .tooltip(|w, cx| {
                component::tooltip::Tooltip::new(t(
                    "New installations may reuse files. Existing copies will not change.",
                ))
                .max_w(px(340.))
                .build(w, cx)
            });
        let cleanup = h_flex()
            .gap_3()
            .child(metric(
                "Estimated reclaimable",
                stats.and_then(|s| s.reclaimable),
                false,
            ))
            .child(
                button("clean", Glyph::Trash, t("Clear cache"))
                    .disabled(state.scanning)
                    .on_click(cx.listener(|s, _, w, cx| s.confirm(Operation::Clean, w, cx))),
            );
        page = page
            .child(settings_group([root, usage], cx))
            .child(settings_group([h_flex().child(reuse), cleanup], cx));
        if !state.closed.is_empty() {
            page = page.child(self.closed_folders(cx));
        }
        if !state.migrations.is_empty() {
            page = page.child(self.migration_copies(cx));
        }
        let advanced = state.advanced.then(|| {
            let mut paths = v_flex().px_3().min_w_0();
            for (i, path) in [
                &store.packages,
                &store.data,
                &store.uv_cache,
                &store.npm_cache,
                &store.temp,
            ]
            .into_iter()
            .enumerate()
            {
                paths = paths.child(
                    div()
                        .min_w_0()
                        .py_3()
                        .when(i > 0, |v| v.border_t_1().border_color(cx.theme().border))
                        .child(self.storage_row(i + 1, path, compact, cx)),
                );
            }
            paths
        });
        page.child(
            ui::Disclosure::new(
                "advanced-storage",
                Glyph::FolderCog,
                t("Advanced settings"),
                t("Package, data, cache and temporary folders"),
            )
            .render(
                advanced,
                cx.listener(|s, _, _, cx| {
                    s.storage.advanced = !s.storage.advanced;
                    cx.notify()
                }),
                cx,
            ),
        )
    }
}
fn development_label(folder: &DevelopmentFolder) -> String {
    folder
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.id.clone())
}

impl Settings {
    fn review_migration(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.storage.reviewing.is_some() || self.storage.action.is_some() {
            return;
        }
        self.storage.error = None;
        self.storage.reviewing = Some(id.clone());
        let store = self.store.clone();
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let result = smol::unblock(move || store.migration_cleanup_plan(&id)).await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.storage.reviewing = None;
                match result {
                    Ok(plan) if plan["available"] == true => {
                        s.confirm(Operation::MigrationCleanup(plan), w, cx)
                    }
                    Ok(_) => dialog::details(
                        w,
                        cx,
                        t("No safe copies to remove. Files may have changed or be unavailable."),
                    ),
                    Err(err) => s.storage.error = Some(format!("{err:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn migration_copies(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.storage;
        let list = state.show_migrations.then(|| {
            let mut list = v_flex().px_3().min_w_0();
            for (i, copy) in state.migrations.iter().enumerate() {
                let id = text(&copy["id"]);
                let mut info = v_flex().flex_1().min_w_0().gap_1().child(
                    div().font_weight(FontWeight::MEDIUM).child(t(
                        if copy["interrupted"] == true {
                            "Interrupted migration"
                        } else {
                            "Previous library"
                        },
                    )),
                );
                for (j, path) in array(&copy["locations"]).iter().enumerate() {
                    info = info.child(ui::path_line(format!("migration-{i}-{j}"), text(path), cx));
                }
                let reviewing = state.reviewing.as_ref() == Some(&id);
                list =
                    list.child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .py_3()
                            .when(i > 0, |v| v.border_t_1().border_color(cx.theme().border))
                            .child(info)
                            .child(
                                button(
                                    ("review-migration", i),
                                    Glyph::Trash,
                                    t(if reviewing {
                                        "Checking…"
                                    } else {
                                        "Review cleanup"
                                    }),
                                )
                                .disabled(state.scanning || state.reviewing.is_some())
                                .on_click(cx.listener(
                                    move |s, _, w, cx| s.review_migration(id.clone(), w, cx),
                                )),
                            ),
                    );
            }
            list
        });
        ui::Disclosure::new(
            "migration-copies",
            Glyph::HardDrive,
            t("Migration copies"),
            t("Review old libraries and interrupted transfers before cleanup"),
        )
        .summary(badge(state.migrations.len().to_string(), cx))
        .render(
            list,
            cx.listener(|s, _, _, cx| {
                s.storage.show_migrations = !s.storage.show_migrations;
                cx.notify();
            }),
            cx,
        )
    }

    fn closed_folders(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.storage;
        let list = state.show_closed.then(|| {
            let mut list = v_flex().px_3().min_w_0();
            for (i, folder) in state.closed.iter().enumerate() {
                let subtitle = folder.path.display().to_string();
                let folder = folder.clone();
                let label = development_label(&folder);
                list = list.child(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .py_3()
                        .when(i > 0, |v| v.border_t_1().border_color(cx.theme().border))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    ui::one_line(("closed-name", i), label, folder.id.clone(), cx)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(cx.theme().foreground),
                                )
                                .child(ui::path_line(("closed-path", i), subtitle, cx)),
                        )
                        .child(
                            button(("clean-closed", i), Glyph::Trash, t("Clean up"))
                                .disabled(state.scanning)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.confirm(Operation::Development(folder.clone()), w, cx)
                                })),
                        ),
                );
            }
            list
        });
        ui::Disclosure::new(
            "closed-development",
            Glyph::FolderOpen,
            t("Closed development folders"),
            t("Remove managed dependencies and app data. Keep source files and local environments."),
        )
        .summary(badge(state.closed.len().to_string(), cx))
        .render(
            list,
            cx.listener(|s, _, _, cx| {
                s.storage.show_closed = !s.storage.show_closed;
                cx.notify();
            }),
            cx,
        )
    }
}

enum Operation {
    MigrationCleanup(Value),
    Development(DevelopmentFolder),
    Apply,
    Clean,
    Migrate,
    Switch,
}

#[cfg(test)]
mod tests {
    use super::bytes;
    #[test]
    fn space_distinguishes_zero_from_unknown() {
        assert_eq!(bytes(Some(0)), "0 B");
        assert_eq!(bytes(Some(1536)), "1.5 KiB");
        assert_ne!(bytes(None), bytes(Some(0)));
    }
}
