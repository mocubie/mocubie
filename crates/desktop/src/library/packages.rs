//! Package management keeps catalog actions in the sidebar and package actions
//! beside the selected package. Only the lists scroll.
use super::*;

mod details;

const ACTION_SIZE: Pixels = px(32.);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    All,
    Installed,
    Development,
}

impl Filter {
    pub(super) fn matches(self, development: bool) -> bool {
        match self {
            Self::All => true,
            Self::Installed => !development,
            Self::Development => development,
        }
    }

    // Explicit imports and folder loads should always reveal their target.
    pub(super) fn include(&mut self, development: bool) {
        if !self.matches(development) {
            *self = Self::All;
        }
    }
}

pub(super) fn open_development_folder(folder: &Path, cx: &App) -> Button {
    let folder = folder.to_owned();
    action(
        "open-development-folder",
        Glyph::FolderOpen,
        t("Open folder"),
        cx,
    )
    .on_click(move |_, _, cx| cx.open_with_system(&folder))
}

pub(super) fn action(
    id: impl Into<ElementId>,
    glyph: Glyph,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let label = label.into();
    Button::new(id)
        .custom(ui::header_button_variant(cx))
        .size(ACTION_SIZE)
        .rounded(px(7.))
        .icon(icon(glyph))
        .accessibility_label(label.clone())
        .tooltip(label)
}

pub(super) fn uninstall_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let danger = if cx.theme().is_dark() {
        cx.theme().danger
    } else {
        cx.theme().button_danger
    };
    action(id, Glyph::Trash, t("Uninstall"), cx).icon(icon(Glyph::Trash).text_color(danger))
}

fn group(title: &'static str, rows: Vec<Div>, cx: &App) -> Div {
    v_flex()
        .gap_2()
        .min_w_0()
        .flex_shrink_0()
        .child(
            h_flex()
                .gap_2()
                .pl_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(ui::section_count(rows.len(), cx)),
        )
        .child(
            panel(cx)
                .w_full()
                .flex_shrink_0()
                .overflow_hidden()
                .children(rows.into_iter().enumerate().map(|(index, row)| {
                    row.w_full().flex_shrink_0().min_w_0().when(index > 0, |r| {
                        r.border_t_1().border_color(cx.theme().border)
                    })
                })),
        )
}

fn package_row(glyph: Glyph, cx: &App) -> Div {
    h_flex().min_h(px(48.)).gap_3().pl_3().pr_2().child(
        h_flex().w(px(28.)).flex_shrink_0().justify_center().child(
            icon(glyph)
                .size(px(18.))
                .text_color(cx.theme().muted_foreground),
        ),
    )
}

fn program_labels(manifest: &Value) -> impl Iterator<Item = (&str, &str, bool)> {
    entries(&manifest["programs"]).map(|(id, spec)| {
        (
            id.as_str(),
            spec["label"].as_str().unwrap_or(id),
            spec["optional"] == true,
        )
    })
}

pub(super) fn runtime_name(manifest: &Value) -> &str {
    match manifest["runtime"]["type"].as_str() {
        Some("python") => "Python",
        Some("nodejs") => "Node.js",
        Some(other) => other,
        None => "",
    }
}

fn runtime_details<'a>(manifest: &'a Value, binding: &'a Value) -> (&'a str, &'a str) {
    let version = binding["version"]
        .as_str()
        .filter(|v| !v.is_empty())
        .or_else(|| manifest["runtime"]["version"].as_str())
        .unwrap_or_default();
    (runtime_name(manifest), version)
}

pub(super) fn runtime_icon(name: &str) -> Option<Arc<Image>> {
    static PYTHON: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_bytes!("../../assets/python.svg").to_vec(),
        ))
    });
    static NODE: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_bytes!("../../assets/nodejs.svg").to_vec(),
        ))
    });
    match name {
        "Python" => Some(PYTHON.clone()),
        "Node.js" => Some(NODE.clone()),
        _ => None,
    }
}

pub(super) fn metadata(manifest: &Value, binding: &Value, cx: &App) -> Div {
    let mut package = text(&manifest["version"]);
    if let Some(author) = manifest["author"].as_str().filter(|s| !s.trim().is_empty()) {
        package.push_str("  ·  ");
        package.push_str(author);
    }
    let (name, version) = runtime_details(manifest, binding);
    let mut row = h_flex().gap(px(7.)).min_w_0().child(ui::one_line(
        "package-meta",
        package.clone(),
        package,
        cx,
    ));
    if !name.is_empty() {
        let full = format!("{name} {version}").trim_end().to_owned();
        let mut runtime = h_flex().id("package-runtime").gap(px(5.)).min_w_0();
        if let Some(mark) = runtime_icon(name) {
            runtime = runtime
                .child(img(mark).size(px(15.)).flex_shrink_0())
                .child(note(version.to_owned(), cx).truncate());
        } else {
            runtime = runtime.child(note(full.clone(), cx).truncate());
        }
        row = row.child(note("·", cx).flex_shrink_0()).child(
            runtime
                .tooltip(move |w, cx| component::tooltip::Tooltip::new(full.clone()).build(w, cx)),
        );
    }
    row
}

impl Library {
    fn listed_packages(&self) -> impl Iterator<Item = (usize, &Package)> {
        self.packages
            .iter()
            .enumerate()
            .filter(|(_, pkg)| self.manager_filter.matches(pkg.development))
    }

    pub(super) fn listed_pending(&self) -> impl Iterator<Item = (usize, &imports::Pending)> {
        self.pending
            .iter()
            .enumerate()
            .filter(|(_, item)| self.manager_filter.matches(item.development()))
    }

    fn selected_package(&self) -> Option<&Package> {
        self.packages
            .get(self.selected)
            .filter(|pkg| self.manager_filter.matches(pkg.development))
    }

    // Reconcile against the current rows, including asynchronous restores and removals.
    pub(super) fn sync_package_selection(&mut self) {
        let visible = if let Some(item) = self.selected_import() {
            self.manager_filter.matches(item.development())
        } else {
            self.selected_pending.is_none() && self.selected_package().is_some()
        };
        if visible {
            return;
        }
        let pending = self
            .listed_pending()
            .next()
            .map(|(_, item)| item.key.clone());
        self.selected_pending = pending;
        if self.selected_pending.is_none() {
            let first = self.listed_packages().next().map(|(index, _)| index);
            if let Some(index) = first {
                self.selected = index;
            }
        }
    }

    fn package_offset(&self) -> usize {
        self.listed_pending().count()
            + match self.manager_filter {
                Filter::All => self.restoring.len() + self.unavailable.len(),
                Filter::Installed => self.unavailable.len(),
                Filter::Development => self.restoring.len(),
            }
    }

    pub(super) fn scroll_to_selection(&self) {
        let row = if let Some(key) = &self.selected_pending {
            self.listed_pending().position(|(_, item)| item.key == *key)
        } else {
            self.listed_packages()
                .position(|(index, _)| index == self.selected)
                .map(|pos| self.package_offset() + pos)
        };
        if let Some(row) = row {
            self.packages_scroll.scroll_to_item(row);
        }
    }

    pub(super) fn manage_package(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.packages.iter().position(|pkg| pkg.root == root) else {
            return;
        };
        self.manage = true;
        self.manager_filter = Filter::All;
        self.selected_pending = None;
        self.selected = index;
        self.scroll_to_selection();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn manage(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = window.bounds().size.width;
        let sidebar = (width * 0.28).clamp(px(185.), px(310.));
        let compact = width - sidebar < px(520.);
        let mut details = panel(cx)
            .flex_1()
            .overflow_hidden()
            .bg(cx.theme().background.blend(surface(cx).opacity(0.52)));
        let pending = self.selected_import();
        let package = match pending {
            Some(item) => item.package(),
            None => self.selected_package(),
        };
        if let Some(pkg) = package {
            let binding = if pending.is_some() {
                Value::Null
            } else {
                self.environment
                    .get(&pkg.root)
                    .and_then(environment::View::binding)
                    .cloned()
                    .unwrap_or_default()
            };
            let inset = if compact { px(13.) } else { px(22.) };
            let mut content = v_flex()
                .w_full()
                .max_w(px(900.))
                .flex_shrink_0()
                .min_w_0()
                .gap_5()
                .pb(inset);
            if let Some(item) = pending {
                content = content.child(self.preparation_panel(item, cx));
            } else if pkg.development {
                content = content.child(self.environment_panel(pkg, cx));
            } else if let Some(error) = self
                .environment
                .get(&pkg.root)
                .and_then(environment::View::error)
            {
                content = content.child(ui::feedback(
                    "environment-error",
                    error.to_owned(),
                    true,
                    cx,
                ));
            }
            let key = pkg.key();
            let owner = pending.map_or(key.as_str(), |p| p.key.as_str());
            content = content
                .children(self.environment_log_panel(owner, cx))
                .child(self.included_apps(pkg, pending.is_none(), cx));
            let groups = &pkg.manifest["dependencies"];
            if entries(groups).next().is_some()
                && (pending.is_some() || !pkg.development || binding["mode"] == "managed")
            {
                content = content.child(self.dependencies(pkg, &binding, compact, cx));
            }
            if entries(&pkg.manifest["programs"]).next().is_some() {
                content = content.child(self.external_programs(pkg, pending.is_none(), cx));
            }
            let scroll_key = key;
            let body = v_flex()
                .id(format!("package-scroll-{scroll_key}"))
                .size_full()
                .items_center()
                .overflow_y_scroll()
                .px(inset)
                .child(content);
            details = details
                .child(
                    v_flex()
                        .items_center()
                        .px(inset)
                        .py(if compact { px(13.) } else { px(20.) })
                        .flex_shrink_0()
                        .min_w_0()
                        .child(self.package_header(pkg, &binding, compact, cx))
                        .when(pending.is_none(), |v| {
                            v.children(self.package_status(&pkg.key(), cx).map(|v| v.mt_3()))
                        }),
                )
                .child(
                    div().flex_1().min_h_0().child(
                        body.overflow_y_scrollbar()
                            .id(format!("details-{scroll_key}")),
                    ),
                );
        } else if let Some(item) = pending {
            details = details.child(self.pending_panel(item, compact, cx));
        } else if self.manager_filter != Filter::Installed && !self.restoring.is_empty() {
            details = details.child(self.restore_notice(cx));
        } else {
            let development = self.manager_filter == Filter::Development;
            let unavailable = !development && !self.unavailable.is_empty();
            details = details
                .items_center()
                .justify_center()
                .gap_3()
                .p_5()
                .child(
                    icon(if unavailable {
                        Glyph::CircleAlert
                    } else if development {
                        Glyph::FolderCode
                    } else {
                        Glyph::Package
                    })
                    .size(px(36.))
                    .text_color(cx.theme().muted_foreground),
                )
                .child(heading(t(if unavailable {
                    "Package unavailable"
                } else if development {
                    "No development folders"
                } else {
                    "No installed packages"
                })))
                .when(unavailable, |v| {
                    v.child(note(
                        t("Use the buttons beside a package to repair, verify or uninstall it."),
                        cx,
                    ))
                })
                .when(!unavailable && !development, |v| {
                    v.child(self.add_package(cx).primary())
                })
                .when(development, |v| {
                    v.child(
                        button(
                            "load-empty",
                            Glyph::FolderCode,
                            t("Load development folder"),
                        )
                        .primary()
                        .disabled(self.processing())
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.development_action(environment::Action::Load, w, cx)
                        })),
                    )
                });
        }
        h_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .items_stretch()
            .mx_3()
            .mb_3()
            .gap_3()
            .child(self.package_list(sidebar, window, cx))
            .child(details)
    }

    fn package_list_header(&self, width: Pixels, cx: &mut Context<Self>) -> Div {
        let count = self.package_offset() + self.listed_packages().count();
        h_flex()
            .h(px(40.))
            .flex_shrink_0()
            .pl_2()
            .gap(px(2.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("Packages")),
            )
            .when(width >= px(205.), |v| {
                v.child(ui::section_count(count, cx).ml_1())
            })
            .child(div().flex_1())
            .when(self.checking_addition(), |v| {
                v.child(component::spinner::Spinner::new().small())
            })
            .child(
                action("add-zip", Glyph::PackagePlus, t("Add package"), cx)
                    .disabled(self.processing())
                    .on_click(cx.listener(|s, _, w, cx| s.choose_archive(None, w, cx))),
            )
            .child(
                action("load", Glyph::FolderCode, t("Load development folder"), cx)
                    .disabled(self.processing())
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.development_action(environment::Action::Load, w, cx)
                    })),
            )
            .child(
                action(
                    "review-residue",
                    Glyph::BrushCleaning,
                    t("Review leftover package files"),
                    cx,
                )
                .loading(self.activity == Activity::CheckingResidue)
                .disabled(self.processing())
                .on_click(cx.listener(|s, _, w, cx| s.review_residue(w, cx))),
            )
    }

    fn package_filters(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut filters = h_flex()
            .id("package-filters")
            .role(Role::TabList)
            .aria_label(t("Packages"))
            .w_full()
            .flex_shrink_0()
            .rounded(px(9.))
            .bg(cx.theme().muted)
            .p(px(2.));
        for (filter, id, label) in [
            (Filter::All, "packages-all", t("All")),
            (Filter::Installed, "packages-installed", t("Installed")),
            (
                Filter::Development,
                "packages-development",
                t("Development"),
            ),
        ] {
            let active = filter == self.manager_filter;
            filters = filters.child(
                tab(id, label, active, window, cx)
                    .test_support()
                    .role(Role::Tab)
                    .aria_label(label)
                    .aria_selected(active)
                    .flex_auto()
                    .px(px(2.))
                    .h(px(28.))
                    .rounded(px(7.))
                    .text_size(ui::CAPTION_SIZE)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.manager_filter != filter {
                            s.manager_filter = filter;
                            s.sync_package_selection();
                            s.packages_scroll.set_offset(point(px(0.), px(0.)));
                            s.scroll_to_selection();
                            cx.notify();
                        }
                    })),
            );
        }
        filters
    }

    fn package_list(&self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut left = v_flex()
            .id("packages")
            .size_full()
            .gap(px(3.))
            .overflow_y_scroll()
            .track_scroll(&self.packages_scroll)
            .children(self.pending_rows(cx))
            .when(self.manager_filter != Filter::Installed, |v| {
                v.children(self.restore_rows(cx))
            })
            .when(self.manager_filter != Filter::Development, |v| {
                v.children(self.unavailable_rows(width, cx))
            });
        for (i, p) in self.listed_packages() {
            let title = display_text(&p.manifest["name"]);
            let count = entries(&p.manifest["apps"]).count();
            let version = format!(
                "{}  ·  {} {}",
                text(&p.manifest["version"]),
                count,
                t(if count == 1 { "app" } else { "apps" })
            );
            let mut subtitle = note(version.clone(), cx).truncate().into_any_element();
            if p.development
                && self
                    .packages
                    .iter()
                    .any(|other| other.development && p.id() == other.id() && p.root != other.root)
            {
                subtitle = ui::one_line(
                    ("copy-source", i),
                    catalog::suffix(p, &self.packages),
                    format!("{version}\n{}", p.root.display()),
                    cx,
                )
                .text_ellipsis_middle()
                .into_any_element();
            }
            let key = p.key();
            let activity = self.package_activity(&key);
            if let Some(status) = activity.or_else(|| self.failure_status(&key)) {
                subtitle = note(status, cx)
                    .truncate()
                    .text_color(if activity.is_some() {
                        emphasis(cx)
                    } else {
                        cx.theme().danger
                    })
                    .into_any_element();
            }
            let active = self.selected_pending.is_none() && self.selected == i;
            let amount = motion(format!("package-{i}"), active, window, cx);
            let label = v_flex()
                .min_w_0()
                .flex_1()
                .gap(px(2.))
                .child(
                    ui::one_line(("package-name", i), title.clone(), title.clone(), cx)
                        .text_size(ui::BODY_SIZE)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground),
                )
                .child(subtitle);
            let row = Button::new(("pkg", i))
                .custom(ui::header_button_variant(cx))
                .accessibility_label(if p.development {
                    format!("{title} · {}", t("Development folder"))
                } else {
                    title.clone()
                })
                .w_full()
                .h(px(56.))
                .px_2()
                .rounded(px(8.))
                .when(active || amount > 0., |v| {
                    v.bg(ui::selected(cx).opacity(amount))
                })
                .child(sized_icon(p, &Value::Null, &title, 30., cx))
                .child(label)
                .when(p.development, |v| {
                    v.child(ui::development_mark(
                        ("dev-mark", i),
                        cx.theme().muted_foreground,
                    ))
                })
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.selected_pending = None;
                    s.selected = i;
                    cx.notify()
                }));
            left = left.child(row);
        }
        v_flex()
            .w(width)
            .min_h_0()
            .flex_shrink_0()
            .gap_1()
            .child(self.package_list_header(width, cx))
            .child(self.package_filters(window, cx).mb_1())
            .child(div().flex_1().min_h_0().child(left.overflow_y_scrollbar()))
    }

    fn settings_button(
        &self,
        id: impl Into<ElementId>,
        glyph: Glyph,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let i = self.selected;
        action(id, glyph, t("Package settings"), cx)
            .disabled(!enabled)
            .when(enabled, |b| {
                b.on_click(cx.listener(move |s, _, _, cx| s.start(i, ":settings", true, cx)))
            })
    }

    fn package_header(
        &self,
        pkg: &Package,
        binding: &Value,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let i = self.selected;
        let manifest = &pkg.manifest;
        let pending = self.selected_import();
        let title = display_text(&manifest["name"]);
        let version = binding["version"].as_str().map(str::to_owned);
        let mut tools = h_flex().gap(px(2.)).flex_shrink_0().child(
            action("package-details", Glyph::Info, t("Package details"), cx).on_click(cx.listener(
                move |s, _, w, cx| {
                    s.show_package_details(version.as_deref(), w, cx);
                },
            )),
        );
        let configurable = has_settings(manifest);
        let help = !array(&manifest["docs"]).is_empty();
        if configurable {
            tools = tools.child(self.settings_button(
                "settings",
                Glyph::Settings,
                pending.is_none(),
                cx,
            ));
        }
        if pkg.development {
            tools = tools.child(open_development_folder(&pkg.root, cx));
        }
        if help {
            let guide = pkg.clone();
            tools = tools.child(
                action("package-help", Glyph::BookOpen, t("User guide"), cx)
                    .on_click(cx.listener(move |_, _, _, cx| crate::help::open(&guide, None, cx))),
            );
        }
        if !pkg.development && pending.is_none() {
            let id = pkg.id().to_owned();
            tools = tools.child(
                action(
                    "repair-package",
                    Glyph::RotateCcw,
                    t("Repair from original ZIP"),
                    cx,
                )
                .disabled(self.processing())
                .on_click(
                    cx.listener(move |s, _, w, cx| s.choose_archive(Some(id.clone()), w, cx)),
                ),
            );
            tools = tools.child(
                action(
                    "verify-package",
                    Glyph::ShieldCheck,
                    t("Verify integrity"),
                    cx,
                )
                .disabled(self.processing())
                .on_click(cx.listener(move |s, _, w, cx| {
                    if let Some(pkg) = s.packages.get(i).cloned() {
                        s.verify_package(pkg.id(), Some(&pkg), w, cx)
                    }
                })),
            );
        }
        let remove = if pkg.development {
            let label = t("Close development folder");
            let detail = t(
                "Stop restoring this folder. Its managed environment and data can be removed in Settings → Storage.",
            );
            action("remove", Glyph::FolderX, label, cx).tooltip(format!("{label}\n{detail}"))
        } else if pending.is_some() {
            action("remove-import", Glyph::Trash, t("Remove import"), cx)
        } else {
            uninstall_button("remove", cx)
        };
        let pending_key = pending.map(|item| item.key.clone());
        tools = tools.child(ui::header_separator(cx).mx_1()).child(
            remove
                .disabled(self.processing())
                .on_click(cx.listener(move |s, _, w, cx| {
                    if let Some(key) = &pending_key {
                        s.discard_pending(key, w, cx);
                    } else {
                        s.remove(i, w, cx);
                    }
                })),
        );
        let id = pkg.id().to_owned();
        let hint = format!("{title}\n{id}\n{}", t("Click to copy package ID"));
        let name = ui::one_line("current-package", title.clone(), hint, cx)
            .cursor_pointer()
            .on_click(move |_, w, cx| details::copy_id(&id, w, cx))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(if compact { 18. } else { 20. }))
            .text_color(cx.theme().foreground);
        let metadata = metadata(manifest, binding, cx).when(pkg.development, |v| {
            v.child(note("·", cx).flex_shrink_0())
                .child(ui::development_mark(
                    "package-dev-mark",
                    cx.theme().muted_foreground,
                ))
        });
        let identity = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(name)
            .child(metadata);
        let mut row = h_flex()
            .gap(if compact { px(7.) } else { px(13.) })
            .min_w_0()
            .child(sized_icon(
                pkg,
                &Value::Null,
                &title,
                if compact { 32. } else { 44. },
                cx,
            ))
            .child(identity);
        let mut extra = v_flex()
            .min_w_0()
            .gap_1()
            .ml(px(if compact { 39. } else { 57. }));
        let description = display_text(&manifest["description"]);
        let show_description = !description.trim().is_empty();
        if show_description {
            extra = extra.child(
                note(description.clone(), cx)
                    .id("package-description")
                    .whitespace_normal()
                    .line_clamp(2)
                    .tooltip(move |w, cx| {
                        component::tooltip::Tooltip::new(description.clone())
                            .max_w(px(480.))
                            .build(w, cx)
                    }),
            );
        }
        if compact {
            extra = extra.child(tools.justify_end());
        } else {
            row = row.child(tools);
        }
        v_flex()
            .w_full()
            .min_w_0()
            .max_w(px(900.))
            .child(row)
            .when(compact || show_description, |v| v.gap_1().child(extra))
    }

    fn included_apps(&self, pkg: &Package, ready: bool, cx: &mut Context<Self>) -> Div {
        let i = self.selected;
        let apps = &pkg.manifest["apps"];
        let rows = entries(apps)
            .enumerate()
            .map(|(j, (id, app))| {
                let key = catalog::app_key(pkg, id);
                let hidden = ready && self.hidden.contains(&key);
                let id = id.clone();
                let title = display_text(&app["name"]);
                let desc = display_text(&app["description"]);
                let height = if desc.is_empty() { 46. } else { 56. };
                let mut label = v_flex().min_w_0().flex_1().gap(px(2.)).child(
                    ui::one_line(("app-name", j), title.clone(), title.clone(), cx)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(ui::BODY_SIZE)
                        .when(!hidden, |v| v.text_color(cx.theme().foreground)),
                );
                if !desc.is_empty() {
                    label = label.child(ui::one_line(("app-summary", j), desc.clone(), desc, cx));
                }
                let row = h_flex()
                    .min_h(px(height))
                    .pl_3()
                    .pr_2()
                    .gap_3()
                    .child(app_mark(pkg, app, &title, 28., hidden, cx))
                    .child(label.when(hidden, |v| v.opacity(0.8)));
                let (eye, hint) = if hidden {
                    (Glyph::EyeOff, t("Show in library"))
                } else {
                    (Glyph::Eye, t("Hide from library"))
                };
                let visibility = action(("visibility", j), eye, format!("{hint} · {title}"), cx)
                    .disabled(!ready)
                    .when(ready, |b| {
                        b.on_click(cx.listener(move |s, _, _, cx| s.toggle_hidden(&key, cx)))
                    });
                let launch = action(
                    ("open", j),
                    Glyph::ArrowUpRight,
                    format!("{} · {title}", t("Open")),
                    cx,
                )
                .disabled(!ready)
                .when(ready, |b| {
                    b.on_click(cx.listener(move |s, _, _, cx| s.start(i, &id, false, cx)))
                });
                row.child(
                    h_flex()
                        .gap(px(2.))
                        .flex_shrink_0()
                        .child(visibility)
                        .child(launch),
                )
            })
            .collect::<Vec<_>>();
        group(t("Included apps"), rows, cx)
    }

    fn dependencies(
        &self,
        pkg: &Package,
        binding: &Value,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let i = self.selected;
        let rows = entries(&pkg.manifest["dependencies"])
            .enumerate()
            .map(|(index, (id, spec))| {
                let name = spec["name"].as_str().unwrap_or(id).to_owned();
                let optional = spec["optional"] == true;
                let installed = array(&binding["groups"]).iter().any(|v| v == id);
                let kind = t(if optional { "Optional" } else { "Required" });
                let mut label = v_flex().min_w_0().flex_1().gap(px(2.)).child(
                    ui::one_line(
                        ("group-name", index),
                        name.clone(),
                        details::group_hint(&pkg.manifest, id, &name),
                        cx,
                    )
                    .text_size(ui::BODY_SIZE)
                    .text_color(cx.theme().foreground),
                );
                let mut row = package_row(Glyph::Package, cx);
                if compact {
                    label = label.child(note(kind, cx));
                }
                row = row
                    .child(label)
                    .when(!compact, |r| r.child(note(kind, cx).flex_shrink_0()));
                if installed {
                    row = row.child(
                        note(t("Installed"), cx)
                            .flex_shrink_0()
                            .text_color(emphasis(cx)),
                    );
                    if !optional {
                        return row.child(
                            h_flex()
                                .w(ACTION_SIZE)
                                .flex_shrink_0()
                                .justify_center()
                                .child(ui::status_check(cx)),
                        );
                    }
                }
                let command = t(if installed { "Disable" } else { "Install" });
                let title = format!("{command} · {name}");
                let mut tool = action(
                    ("prepare", index),
                    if installed {
                        Glyph::CircleMinus
                    } else {
                        Glyph::Download
                    },
                    title.clone(),
                    cx,
                );
                if !installed && let Some(size) = spec["estimatedDownloadBytes"].as_u64() {
                    tool = tool.tooltip(format!("{title}\n{}", ui::download_label(size)));
                }
                if self.selected_pending.is_some() {
                    return row.child(tool.disabled(true));
                }
                let key = id.clone();
                row.child(
                    tool.disabled(
                        self.processing()
                            || binding.is_null()
                            || (pkg.development && binding["status"] != "ready"),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if let Some(package) = s.packages.get(i).cloned() {
                            s.change_group(package, key.clone(), !installed, w, cx);
                        }
                    })),
                )
            })
            .collect::<Vec<_>>();
        group(t("Dependencies"), rows, cx)
    }

    fn external_programs(&self, pkg: &Package, ready: bool, cx: &mut Context<Self>) -> Div {
        let enabled = ready && has_settings(&pkg.manifest);
        let rows = program_labels(&pkg.manifest)
            .enumerate()
            .map(|(index, (id, name, optional))| {
                let hint = details::program_hint(&pkg.manifest, id, name);
                let name = name.to_owned();
                let label = ui::one_line(("program-name", index), name, hint, cx)
                    .min_w_0()
                    .flex_1()
                    .text_size(ui::BODY_SIZE)
                    .text_color(cx.theme().foreground);
                package_row(Glyph::SquareTerminal, cx)
                    .child(label)
                    .when(optional, |r| {
                        r.child(note(t("Optional"), cx).flex_shrink_0())
                    })
                    .child(self.settings_button(
                        ("program-settings", index),
                        Glyph::Pencil,
                        enabled,
                        cx,
                    ))
            })
            .collect();
        group(t("External programs"), rows, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{json, program_labels, runtime_details, runtime_icon};

    #[test]
    fn program_rows_use_declared_order_and_fall_back_to_ids_independently_of_settings() {
        let pkg = json!({
            "programs": {
                "tool": {"label": "Compiler"},
                "helper": {"setting": "path", "optional": true}
            },
            "settings": {"fields": {"path": {"label": "Executable path"}}}
        });
        assert_eq!(
            program_labels(&pkg).collect::<Vec<_>>(),
            [("tool", "Compiler", false), ("helper", "helper", true)]
        );
        assert_eq!(program_labels(&json!({})).count(), 0);
        assert_eq!(program_labels(&json!({"programs":{}})).count(), 0);
    }

    #[test]
    fn runtime_badges_prefer_the_bound_version_and_keep_a_text_fallback() {
        let pkg = json!({"runtime":{"type":"python","version":">=3.10 <4"}});
        let binding = json!({"version":"3.12.11"});
        assert_eq!(runtime_details(&pkg, &binding), ("Python", "3.12.11"));
        assert_eq!(runtime_details(&pkg, &json!({})), ("Python", ">=3.10 <4"));
        let node = json!({"runtime":{"type":"nodejs"}});
        assert_eq!(
            runtime_details(&node, &json!({"version":"22.15.0"})),
            ("Node.js", "22.15.0")
        );
        assert!(runtime_icon("Python").is_some());
        assert!(runtime_icon("Node.js").is_some());
        assert!(runtime_icon("other").is_none());
    }
}
