//! Manager-only entries. Nothing here can be launched, pinned or searched
//! in the app library until the core has published a runnable Package.
use super::*;
use mocubie_core::ImportedPackage;

/// Only a registered development folder or a fully extracted import can be listed.
/// An import's files may become unreadable after registration.
enum Source {
    Development(Package),
    Import(ImportedPackage, Option<Package>),
}

pub(super) struct Pending {
    pub key: String,
    source: Source,
    pub duplicate: bool,
    pub collapsed: bool,
}

impl Pending {
    fn imported(record: ImportedPackage, details: Option<Package>) -> Self {
        Self {
            key: format!("pending:{}", uuid::Uuid::new_v4()),
            source: Source::Import(record, details),
            duplicate: false,
            collapsed: false,
        }
    }

    pub fn record(&self) -> Option<&ImportedPackage> {
        match &self.source {
            Source::Import(record, _) => Some(record),
            Source::Development(_) => None,
        }
    }

    pub fn package(&self) -> Option<&Package> {
        match &self.source {
            Source::Development(pkg) => Some(pkg),
            Source::Import(_, details) => details.as_ref(),
        }
    }

    pub fn package_mut(&mut self) -> Option<&mut Package> {
        match &mut self.source {
            Source::Development(pkg) => Some(pkg),
            Source::Import(_, details) => details.as_mut(),
        }
    }

    pub(super) fn development(&self) -> bool {
        matches!(self.source, Source::Development(_))
    }

    fn manifest(&self) -> &Value {
        match &self.source {
            Source::Development(pkg) | Source::Import(_, Some(pkg)) => &pkg.manifest,
            Source::Import(record, None) => record.manifest(),
        }
    }

    fn name(&self) -> String {
        display_text(&self.manifest()["name"])
    }
}

impl Library {
    pub(super) fn clear_pending_folder(&mut self, path: &Path) {
        self.pending.retain(|p| {
            if matches!(&p.source, Source::Development(pkg) if pkg.root == path) {
                self.failures.remove(&p.key);
                if self.selected_pending.as_ref() == Some(&p.key) {
                    self.selected_pending = None;
                }
                return false;
            }
            true
        });
    }

    /// Keep development copies separate from launchable packages until
    /// environment setup and the desktop registration have both succeeded.
    pub(super) fn add_pending_folder(&mut self, pkg: Package, select: bool) {
        self.clear_pending_folder(&pkg.root);
        self.restoring.retain(|r| r.folder.path != pkg.root);
        self.packages.retain(|p| !same_package(p, &pkg));
        let item = Pending {
            key: pkg.key(),
            source: Source::Development(pkg),
            duplicate: false,
            collapsed: false,
        };
        if select || (self.packages.is_empty() && self.selected_pending.is_none()) {
            self.selected_pending = Some(item.key.clone());
        }
        if select {
            self.manager_filter.include(true);
            self.pending.insert(0, item);
            self.packages_scroll.set_offset(point(px(0.), px(0.)));
            self.reset_selection();
        } else {
            self.pending.push(item);
        }
    }

    pub(super) fn restore_imports(&mut self) {
        match self.store.imported_packages() {
            Ok(records) => self.merge_imports(records),
            Err(err) => self.error = Some(format!("{err:#}")),
        }
    }

    pub(super) fn merge_imports(&mut self, records: Vec<ImportedPackage>) {
        self.pending
            .retain(|item| item.record().is_none_or(|r| records.contains(r)));
        for record in records {
            if !self.pending.iter().any(|p| p.record() == Some(&record)) {
                let details = self.store.import_details(&record).ok();
                self.pending.push(Pending::imported(record, details));
            }
        }
        if self.selected_import().is_none() {
            self.selected_pending = self
                .pending
                .first()
                .filter(|_| self.packages.is_empty())
                .map(|p| p.key.clone());
        }
    }

    pub(super) fn selected_import(&self) -> Option<&Pending> {
        let key = self.selected_pending.as_ref()?;
        self.pending.iter().find(|item| item.key == *key)
    }

    pub(super) fn add_import(&mut self, record: ImportedPackage, details: Package) -> String {
        self.manager_filter.include(false);
        let item = Pending::imported(record, Some(details));
        let key = item.key.clone();
        self.pending.insert(0, item);
        self.selected_pending = Some(key.clone());
        self.packages_scroll.set_offset(point(px(0.), px(0.)));
        key
    }

    fn remove_pending(&mut self, key: &str) {
        self.pending.retain(|item| item.key != key);
        self.failures.remove(key);
        if self.selected_pending.as_deref() == Some(key) {
            self.selected_pending = self.pending.first().map(|p| p.key.clone());
        }
    }

    // Do not pull the user away from a different package or back from home
    // when a long-running setup finishes in the background.
    pub(super) fn complete_package(&mut self, key: &str, pkg: Package) {
        let selected = self.packages.get(self.selected).cloned();
        let pending = self.selected_pending.clone();
        let current = pending
            .clone()
            .or_else(|| selected.as_ref().map(Package::key));
        let manage = self.manage;
        let ready_key = pkg.key();
        if !self.select_package(pkg) {
            if let Some(error) = self.error.take() {
                self.failures.insert(key.to_owned(), (error, None));
            }
            return;
        }
        if let Some(log) = &mut self.environment_log
            && log.owner == key
        {
            log.owner = ready_key;
        }
        self.remove_pending(key);
        self.manage = manage;
        if current.as_deref() != Some(key) {
            self.selected_pending = pending;
            if let Some(previous) = selected {
                self.selected = self
                    .packages
                    .iter()
                    .position(|p| same_package(&previous, p))
                    .unwrap_or_default();
            }
        } else {
            self.scroll_to_selection();
        }
    }

    pub(super) fn prepare_pending(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.pending.iter().find(|p| p.key == key) else {
            return;
        };
        if let Source::Development(pkg) = &item.source {
            self.development_action(environment::Action::Configure(pkg.clone()), w, cx);
        } else {
            self.prepare_import(key, cx);
        }
    }

    pub(super) fn prepare_import(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(item) = self.pending.iter_mut().find(|p| p.key == key) else {
            return;
        };
        let Some(record) = item.record().cloned() else {
            return;
        };
        item.duplicate = false;
        let key = key.to_owned();
        self.changing_package = Some(key.clone());
        let store = self.begin_preparation(cx);
        cx.spawn(async move |weak, cx| {
            let result = smol::unblock(move || store.prepare_import(&record)).await;
            let _ = weak.update(cx, |s, cx| {
                match result {
                    Ok(pkg) => {
                        s.finish_preparation(None, None);
                        s.complete_package(&key, pkg);
                    }
                    Err(err) => s.finish_preparation(Some(err), None),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn discard_pending(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(item) = self.pending.iter().find(|p| p.key == key) else {
            return;
        };
        let record = match &item.source {
            Source::Import(record, _) => record.clone(),
            Source::Development(pkg) => {
                if let Err(err) = self.store.close_development(&pkg.root, pkg.id()) {
                    self.failures.insert(key.into(), (format!("{err:#}"), None));
                    cx.notify();
                    return;
                }
                self.environment.remove(&pkg.root);
                self.revision += 1;
                self.remove_pending(key);
                cx.notify();
                return;
            }
        };
        let confirm = dialog::prompt(
            &format!("{} · {}", t("Remove import"), item.name()),
            t("Remove the imported package files? The original ZIP and app data will be kept."),
        )
        .confirm(w, cx, t("Remove import"), dialog::Danger);
        self.activity = Activity::Waiting;
        let key = key.to_owned();
        let store = self.store.clone();
        cx.spawn(async move |weak, cx| {
            if !confirm.await {
                let _ = weak.update(cx, |s, cx| {
                    s.activity = Activity::Idle;
                    cx.notify();
                });
                return;
            }
            let _ = weak.update(cx, |s, cx| {
                s.revision += 1;
                s.changing_package = Some(key.clone());
                s.activity = Activity::Uninstalling;
                cx.notify();
            });
            let result = smol::unblock(move || store.discard_import(&record)).await;
            let _ = weak.update(cx, |s, cx| {
                if result.is_ok() {
                    s.remove_pending(&key);
                }
                s.finish_preparation(result.err(), None);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pending_rows(&self, cx: &mut Context<Self>) -> Vec<Button> {
        self.listed_pending()
            .map(|(i, item)| {
                let key = item.key.clone();
                let selected = self.selected_pending.as_ref() == Some(&key);
                let activity = self.package_activity(&key);
                let status = activity.unwrap_or_else(|| t("Environment missing"));
                let name = item.name();
                let mark = if let Some(pkg) = item.package() {
                    sized_icon(pkg, &Value::Null, &name, 30., cx)
                } else {
                    div()
                        .w(px(30.))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .child(
                            icon(Glyph::Package)
                                .size(px(23.))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .into_any_element()
                };
                Button::new(("pending-package", i))
                    .custom(ui::header_button_variant(cx))
                    .accessibility_label(if item.development() {
                        format!("{name} · {} · {status}", t("Development folder"))
                    } else {
                        format!("{name} · {status}")
                    })
                    .w_full()
                    .h(px(56.))
                    .px_2()
                    .rounded(px(8.))
                    .when(selected, |v| v.bg(ui::selected(cx)))
                    .child(mark)
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap(px(2.))
                            .child(
                                ui::one_line(("pending-name", i), name.clone(), name, cx)
                                    .text_size(ui::BODY_SIZE)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(cx.theme().foreground),
                            )
                            .child(
                                note(status, cx)
                                    .truncate()
                                    .text_color(if activity.is_some() {
                                        emphasis(cx)
                                    } else {
                                        cx.theme().warning
                                    }),
                            ),
                    )
                    .when(item.development(), |row| {
                        row.child(ui::development_mark(
                            ("pending-dev-mark", i),
                            cx.theme().muted_foreground,
                        ))
                    })
                    .when(activity.is_some(), |v| {
                        v.child(component::spinner::Spinner::new().small())
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.selected_pending = Some(key.clone());
                        cx.notify()
                    }))
            })
            .collect()
    }

    pub(super) fn preparation_panel(&self, item: &Pending, cx: &mut Context<Self>) -> Div {
        let key = item.key.clone();
        let activity = self.package_activity(&key);
        let label = activity.unwrap_or_else(|| t("Environment missing"));
        let body = (!item.collapsed).then(|| {
            let mut body = v_flex().min_w_0().gap_2().p_3();
            if item.duplicate {
                body = body.child(note(t("This package has already been imported. Remove the existing import before importing another ZIP with the same ID."), cx).whitespace_normal().text_color(cx.theme().warning));
            }
            if let Some(feedback) = self.package_status(&key, cx) {
                return body.child(feedback);
            }
            let target = key.clone();
            let hint = if item.development() {
                t("Choose a managed or local environment for this folder.")
            } else {
                t("Apps will appear in the library once the environment is ready.")
            };
            body.child(h_flex().min_w_0().gap_3()
                .child(note(hint, cx).flex_1().whitespace_normal())
                .child(button("prepare-import", Glyph::PackagePlus, t("Prepare environment"))
                    .primary().disabled(self.processing())
                    .on_click(cx.listener(move |s,_,w,cx|s.prepare_pending(&target,w,cx)))))
        });
        ui::Disclosure::new(
            "pending-environment",
            Glyph::SquareTerminal,
            t(if item.development() {
                "Development environment"
            } else {
                "Runtime"
            }),
            "",
        )
        .summary(note(label, cx).text_color(if activity.is_some() {
            emphasis(cx)
        } else {
            cx.theme().warning
        }))
        .render(
            body,
            cx.listener(move |s, _, _, cx| {
                if let Some(item) = s.pending.iter_mut().find(|item| item.key == key) {
                    item.collapsed = !item.collapsed;
                    cx.notify();
                }
            }),
            cx,
        )
    }

    // A damaged import can still be removed using its registration.
    pub(super) fn pending_panel(
        &self,
        item: &Pending,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = item.key.clone();
        let title = item.name();
        let m = item.manifest();
        let remove = key.clone();
        let header = h_flex()
            .gap_3()
            .min_w_0()
            .child(
                icon(Glyph::Package)
                    .size(px(34.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        ui::one_line("pending-title", title.clone(), title, cx)
                            .text_size(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().foreground),
                    )
                    .child(packages::metadata(m, &Value::Null, cx)),
            )
            .child(
                packages::action("remove-import", Glyph::Trash, t("Remove import"), cx)
                    .disabled(self.processing())
                    .on_click(cx.listener(move |s, _, w, cx| s.discard_pending(&remove, w, cx))),
            );
        let mut content = v_flex()
            .min_w_0()
            .w_full()
            .max_w(px(900.))
            .gap_4()
            .child(header)
            .child(self.preparation_panel(item, cx))
            .children(self.environment_log_panel(&key, cx));
        let apps = array(&m["apps"]);
        if !apps.is_empty() {
            content = content.child(heading(t("Included apps"))).child(
                panel(cx)
                    .p_3()
                    .gap_2()
                    .flex_shrink_0()
                    .children(apps.iter().enumerate().map(|(i, app)| {
                        let name = display_text(app);
                        ui::one_line(("imported-app", i), name.clone(), name, cx)
                            .text_size(ui::BODY_SIZE)
                            .text_color(cx.theme().foreground)
                    })),
            );
        }
        div().flex_1().min_h_0().child(
            v_flex()
                .id("pending-scroll")
                .size_full()
                .items_center()
                .p(if compact { px(13.) } else { px(22.) })
                .overflow_y_scroll()
                .child(content.flex_shrink_0())
                .overflow_y_scrollbar(),
        )
    }
}
