use super::*;

/// Waiting reserves the operation while a picker or a decision is pending.
/// It must not display progress or dim the controls behind a modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Activity {
    Idle,
    Waiting,
    Inspecting,
    Importing,
    CheckingResidue,
    CleaningResidue,
    Verifying,
    Preparing,
    Uninstalling,
    Purging,
}

impl Activity {
    pub(super) fn status(self) -> Option<&'static str> {
        match self {
            // The cleanup preview has an in-place spinner on its toolbar button.
            Self::Idle | Self::Waiting | Self::CheckingResidue => None,
            Self::Inspecting => Some("Inspecting package…"),
            Self::Importing => Some("Importing package…"),
            Self::CleaningResidue => Some("Cleaning package files…"),
            Self::Verifying => Some("Verifying package files…"),
            Self::Preparing => Some("Preparing environment…"),
            Self::Uninstalling => Some("Uninstalling package…"),
            Self::Purging => Some("Removing package and data…"),
        }
    }
}

/// A fast check should go straight to the dialog. Dropping the timer when
/// the check finishes also prevents a late status change behind that dialog.
pub(super) async fn check_with_progress<T: Send + 'static>(
    view: &WeakEntity<Library>,
    cx: &mut AsyncWindowContext,
    activity: Activity,
    check: impl FnOnce() -> T + Send + 'static,
) -> T {
    smol::future::or(smol::unblock(check), async {
        smol::Timer::after(Duration::from_millis(200)).await;
        let _ = view.update(cx, |s, cx| {
            s.activity = activity;
            cx.notify();
        });
        std::future::pending().await
    })
    .await
}

#[derive(Clone)]
pub(super) struct Review {
    path: PathBuf,
    manifest: Value,
    sha256: String,
    replacement: Option<Value>,
    repair: bool,
    groups: Vec<String>,
    prepare_now: bool,
}

pub(super) fn prepare_toggle(
    checked: bool,
    change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let label = t("Prepare environment now");
    // Keep the same content height in both states, even when the hint wraps.
    v_flex()
        .min_w_0()
        .flex_shrink_0()
        .gap_1()
        .child(
            h_flex()
                .min_w_0()
                .gap_3()
                .justify_between()
                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                .child(
                    Switch::new("prepare-now")
                        .accessibility_label(label)
                        .checked(checked)
                        .on_change(change),
                ),
        )
        .child(
            note(
                t("Turn this off to add the package now and prepare its environment later."),
                cx,
            )
            .whitespace_normal(),
        )
}

impl Review {
    pub(super) fn title(&self) -> &'static str {
        if self.repair {
            "Repair package"
        } else {
            "Add package"
        }
    }

    fn load(store: &Store, path: PathBuf, repair: Option<&str>) -> anyhow::Result<Self> {
        let (manifest, sha256) = store.inspect_checked(&path)?;
        let id = text(&manifest["id"]);
        let replacement = if let Some(target) = repair {
            Some(store.preview_repair(target, &path)?)
        } else if store.packages.join(id).join("current.json").try_exists()? {
            Some(store.preview_upgrade(&path)?)
        } else {
            None
        };
        if let Some(plan) = &replacement {
            anyhow::ensure!(plan["sha256"] == sha256, "ZIP changed during inspection");
        }
        Ok(Self {
            path,
            manifest,
            sha256,
            replacement,
            repair: repair.is_some(),
            groups: vec![],
            prepare_now: true,
        })
    }

    fn selected(&self, id: &str) -> bool {
        match &self.replacement {
            Some(plan) => array(&plan["groups"]).iter().any(|g| g == id),
            None => {
                self.manifest["dependencies"][id]["optional"] != true
                    || self.groups.iter().any(|g| g == id)
            }
        }
    }

    fn toggle(&mut self, id: &str, on: bool) {
        let deps = &self.manifest["dependencies"];
        let exclusive = &deps[id]["exclusive"];
        self.groups.retain(|other| {
            other != id && (!on || exclusive.is_null() || deps[other]["exclusive"] != *exclusive)
        });
        if on {
            self.groups.push(id.into());
        }
    }

    fn replace(self, store: Store) -> anyhow::Result<Package> {
        let plan = self.replacement.expect("replacement review");
        let token = text(&plan["token"]);
        if self.repair {
            store.repair_checked(&text(&self.manifest["id"]), &self.path, &token)
        } else {
            store.upgrade_checked(&self.path, &token)
        }
    }
}

#[derive(Clone)]
pub(super) enum Retry {
    Environment(environment::Action),
    Group(Package, String, bool),
    Replace(Review),
}

fn load_error_message(err: &anyhow::Error) -> String {
    if err.is::<manifest::InvalidMetadata>() {
        t("The package metadata is invalid.").into()
    } else {
        format!("{err:#}")
    }
}

pub(super) fn load_error(err: &anyhow::Error, w: &mut Window, cx: &mut App) {
    let prompt = dialog::prompt(t("Could not load package"), &load_error_message(err));
    drop(prompt.ask(w, cx, t("Close"), &[]));
}

pub(super) fn single_zip(paths: &[PathBuf]) -> Option<&Path> {
    let [path] = paths else { return None };
    path.extension()?
        .eq_ignore_ascii_case("zip")
        .then_some(path)
}

impl Library {
    pub(super) fn begin_preparation(&mut self, cx: &mut Context<Self>) -> Store {
        self.revision += 1;
        let (task, lines) = mocubie_core::Preparation::with_log();
        self.environment_log = self
            .changing_package
            .clone()
            .map(|key| status::EnvironmentLog::new(key, lines, cx));
        self.activity = Activity::Preparing;
        self.preparation = Some(task.clone());
        self.error = None;
        if let Some(key) = &self.changing_package {
            self.failures.remove(key);
        }
        let revision = self.revision;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let mut last = None;
            loop {
                smol::Timer::after(Duration::from_millis(125)).await;
                if !weak
                    .update(cx, |s, cx| {
                        let Some(task) = &s.preparation else {
                            return false;
                        };
                        if revision != s.revision || s.activity != Activity::Preparing {
                            return false;
                        }
                        let status = task.progress();
                        if last.as_ref() != Some(&status) {
                            last = Some(status);
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        self.store.clone().with_preparation(task)
    }

    pub(super) fn finish_preparation(
        &mut self,
        error: Option<anyhow::Error>,
        retry: Option<Retry>,
    ) {
        self.activity = Activity::Idle;
        let owner = self.changing_package.take();
        let cancelled = self.preparation.take().is_some_and(|task| {
            task.finish_log(error.as_ref());
            task.cancelled()
        });
        if let Some(err) = error {
            if cancelled {
                self.error = None;
                return;
            }
            let mut message = format!("{err:#}");
            if cfg!(windows) && (message.contains("os error 206") || message.contains("os error 3"))
            {
                message = format!(
                    "{}\n{message}",
                    t("Try a shorter package storage path in Settings → Storage.")
                );
            }
            if let Some(key) = owner {
                self.failures.insert(key, (message, retry));
            } else {
                self.error = Some(message);
            }
        }
    }

    pub(super) fn retry_install(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        // Keep the failure and its retry button until the user confirms.
        let Some((_, Some(retry))) = self.failures.get(key) else {
            return;
        };
        match retry.clone() {
            Retry::Environment(action) => self.development_action(action, w, cx),
            Retry::Group(pkg, id, enable) => self.change_group(pkg, id, enable, w, cx),
            Retry::Replace(review) => {
                self.error = None;
                self.review = Some(review);
                cx.notify();
            }
        }
    }

    pub(super) fn drop_paths(
        &mut self,
        files: &ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let desktop = cx.global::<Desktop>();
        if self.busy()
            || self.review.is_some()
            || desktop.maintenance
            || desktop.quitting
            || w.has_active_dialog(cx)
        {
            return;
        }
        if let Some(path) = single_zip(files.paths()) {
            w.focus(&self.focus, cx);
            self.inspect_zip(path.to_owned(), None, w, cx);
        }
    }

    pub(super) fn choose_archive(
        &mut self,
        repair: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || self.review.is_some() {
            return;
        }
        let dialog = cx.prompt_for_paths(path_picker(false, false));
        self.activity = Activity::Waiting;
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let result: anyhow::Result<Option<PathBuf>> =
                async { Ok(dialog.await??.and_then(|paths| paths.into_iter().next())) }.await;
            let _ = view.update_in(cx, |s, w, cx| {
                s.activity = Activity::Idle;
                match result {
                    Ok(Some(path)) => s.inspect_zip(path, repair, w, cx),
                    Ok(None) => {}
                    Err(err) => load_error(&err, w, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn inspect_zip(
        &mut self,
        path: PathBuf,
        repair: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        self.activity = Activity::Waiting;
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let result = check_with_progress(&view, cx, Activity::Inspecting, move || {
                Review::load(&store, path, repair.as_deref())
            })
            .await;
            let _ = view.update_in(cx, |s, w, cx| {
                s.activity = Activity::Idle;
                match result {
                    Ok(review) => {
                        s.error = None;
                        s.manage = true;
                        if let Some(index) = s.pending.iter().position(|p| {
                            p.record().is_some_and(|r| review.manifest["id"] == r.id())
                        }) {
                            let item = &mut s.pending[index];
                            item.duplicate = true;
                            item.collapsed = false;
                            s.selected_pending = Some(item.key.clone());
                            s.manager_filter.include(false);
                            s.scroll_to_selection();
                        } else {
                            s.review = Some(review);
                        }
                    }
                    Err(err) => load_error(&err, w, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn cancel_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.review = None;
        self.error = None;
        w.focus(&self.focus, cx);
        cx.notify();
    }

    fn install_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = &self.review else { return };
        if self.busy() {
            return;
        }
        if review.replacement.is_some()
            && cx
                .global::<Desktop>()
                .sessions
                .iter()
                .filter_map(WeakEntity::upgrade)
                .any(|form| {
                    let p = &form.read(cx).pkg;
                    !p.development && review.manifest["id"] == p.id()
                })
        {
            self.error = Some(t("Close this package’s windows and stop its tasks first.").into());
            cx.notify();
            return;
        }
        let review = self.review.take().unwrap();
        self.manage = true;
        self.error = None;
        let id = text(&review.manifest["id"]);
        if review.replacement.is_none() {
            let prepare_now = review.prepare_now;
            self.revision += 1;
            self.activity = Activity::Importing;
            let store = self.store.clone();
            cx.notify();
            cx.spawn_in(w, async move |weak, cx| {
                let result = smol::unblock(move || {
                    store.import_checked(&review.path, &review.groups, &review.sha256)
                })
                .await;
                let _ = weak.update_in(cx, |s, w, cx| {
                    s.activity = Activity::Idle;
                    match result {
                        Ok((record, details)) => {
                            let key = s.add_import(record, details);
                            if prepare_now {
                                s.prepare_import(&key, cx);
                            }
                        }
                        Err(err) => load_error(&err, w, cx),
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if let Some(i) = self
            .packages
            .iter()
            .position(|p| !p.development && p.id() == id)
        {
            self.manager_filter.include(false);
            self.selected = i;
            self.selected_pending = None;
        }
        self.changing_package = Some(id.clone());
        let store = self.begin_preparation(cx);
        cx.spawn(async move |weak, cx| {
            let candidate = review.clone();
            let result = smol::unblock(move || candidate.replace(store)).await;
            let _ = weak.update(cx, |s, cx| {
                match result {
                    Ok(pkg) => {
                        s.finish_preparation(None, None);
                        s.complete_package(&id, pkg);
                    }
                    Err(e) => s.finish_preparation(Some(e), Some(Retry::Replace(review))),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn review_panel(&self, review: &Review, cx: &mut Context<Self>) -> Div {
        let m = &review.manifest;
        let deps = &m["dependencies"];
        let action = t(if review.repair {
            "Repair"
        } else if review.replacement.is_some() {
            "Upgrade"
        } else {
            "Import"
        });
        let mut version = text(&m["version"]);
        if let Some(plan) = &review.replacement
            && !review.repair
        {
            version = format!("{} → {version}", text(&plan["from"]));
        }
        let apps = entries(&m["apps"])
            .map(|(_, a)| display_text(&a["name"]))
            .collect::<Vec<_>>()
            .join(", ");
        let mut body = v_flex()
            .id("review")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .child(heading(format!(
                "{action}  ·  {}   {version}",
                display_text(&m["name"])
            )))
            .child(note(text(&m["id"]), cx))
            .child(format!(
                "{}   {} {}",
                t("Runtime"),
                text(&m["runtime"]["type"]),
                text(&m["runtime"]["version"])
            ))
            .child(heading(t("Included apps")))
            .child(apps);
        if deps.is_object() {
            body = body.child(heading(t("Dependencies")));
        }
        for (i, (id, spec)) in entries(deps).enumerate() {
            let name = spec
                .get("name")
                .map(display_text)
                .unwrap_or_else(|| id.clone());
            let mut row = h_flex().gap_2().child(div().flex_1().child(name));
            if spec["optional"] != true {
                row = row.child(note(t("Required"), cx));
            } else if review.replacement.is_some() {
                row = row.child(note(
                    t(if review.selected(id) {
                        "Enabled"
                    } else {
                        "Optional"
                    }),
                    cx,
                ));
            } else {
                let key = id.clone();
                let conflict = spec["exclusive"].is_string()
                    && entries(deps)
                        .any(|(_, d)| d["optional"] != true && d["exclusive"] == spec["exclusive"]);
                if let Some(set) = spec["exclusive"].as_str() {
                    row = row.child(note(format!("{} · {set}", t("Exclusive")), cx));
                }
                row = row.child(
                    Switch::new(("select-group", i))
                        .checked(review.selected(id))
                        .disabled(conflict)
                        .on_change(cx.listener(move |s, on: &bool, _, cx| {
                            if let Some(review) = &mut s.review {
                                review.toggle(&key, *on);
                            }
                            cx.notify();
                        })),
                );
            }
            body = body.child(row);
        }
        let groups = entries(deps)
            .filter(|(key, _)| review.selected(key))
            .map(|(key, _)| key.to_owned())
            .collect::<Vec<_>>();
        if let Some(size) = mocubie_core::download_estimate(m, &groups, true) {
            body = body.child(note(ui::download_label(size), cx));
        }
        if let Some(plan) = &review.replacement {
            body = body.child(note(t("Settings, presets and data will be kept."), cx));
            if review.repair {
                body = body.child(note(t("The ZIP matches the original installation. The environment will be rebuilt and the old copy kept."), cx));
                if plan["restoresGroupSelection"] == false {
                    body = body.child(note(t("The previous dependency selection is unavailable. Only required groups will be installed."), cx).text_color(cx.theme().warning));
                }
            }
            if !array(&plan["removedGroups"]).is_empty() {
                body = body.child(div().text_color(cx.theme().danger).child(format!(
                    "{}   {}",
                    t("Groups to remove"),
                    names(&plan["removedGroups"])
                )));
            }
        }
        v_flex().p_4().flex_1().min_h_0().child(
            panel(cx)
                .flex_1()
                .p_5()
                .gap_4()
                .child(body)
                .when(review.replacement.is_none(), |v| {
                    v.child(prepare_toggle(
                        review.prepare_now,
                        cx.listener(|s, on: &bool, _, cx| {
                            if let Some(review) = &mut s.review {
                                review.prepare_now = *on;
                            }
                            cx.notify();
                        }),
                        cx,
                    ))
                })
                .children(self.general_status(cx))
                .child(div().child(t(
                    "Only install packages you trust. Scripts run with your account permissions.",
                )))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("cancel-review", Glyph::X, t("Cancel"))
                                .on_click(cx.listener(|s, _, w, cx| s.cancel_review(w, cx))),
                        )
                        .child(
                            button(
                                "confirm-install",
                                Glyph::PackagePlus,
                                if self.error.is_some() {
                                    t("Retry")
                                } else {
                                    action
                                },
                            )
                            .primary()
                            .on_click(cx.listener(|s, _, w, cx| s.install_review(w, cx))),
                        ),
                ),
        )
    }

    pub(super) fn change_group(
        &mut self,
        pkg: Package,
        group: String,
        enable: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        self.changing_package = Some(pkg.key());
        self.activity = Activity::Waiting;
        cx.notify();
        let store = self.store.clone();
        cx.spawn_in(w, async move |weak, cx| {
            let retry = Retry::Group(pkg.clone(), group.clone(), enable);
            let result: anyhow::Result<()> = async {
                let query = (store.clone(), pkg.clone(), group.clone());
                let plan =
                    smol::unblock(move || query.0.group_plan(&query.1, &query.2, enable)).await?;
                let action = t(if !array(&plan["conflicts"]).is_empty() {
                    "Switch groups"
                } else if enable {
                    "Install"
                } else {
                    "Disable"
                });
                let m = &pkg.manifest;
                let title = format!("{action}  ·  {}", named(&m["dependencies"], &group));
                let mut detail = vec![
                    t("The package environment will be rebuilt. Downloads may be required.")
                        .to_owned(),
                ];
                if let Some(size) = plan["estimatedDownloadBytes"].as_u64() {
                    detail.push(ui::download_label(size));
                }
                for (field, label) in [
                    ("adds", t("Groups to install")),
                    ("removes", t("Groups to remove")),
                    ("affectedApps", t("Affected apps")),
                    ("affectedCommands", t("Affected commands")),
                ] {
                    if !array(&plan[field]).is_empty() {
                        let section = match field {
                            "affectedApps" => &m["apps"],
                            "affectedCommands" => &m["settings"]["commands"],
                            _ => &m["dependencies"],
                        };
                        let list = array(&plan[field])
                            .iter()
                            .map(|id| named(section, &text(id)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        detail.push(format!("{label}   {list}"));
                    }
                }
                let answer = cx.update(|w, cx| {
                    let variant = if enable {
                        dialog::Primary
                    } else {
                        dialog::Danger
                    };
                    dialog::prompt(&title, &detail.join("\n")).confirm(w, cx, action, variant)
                })?;
                if !answer.await {
                    return Ok(());
                }
                let store = weak.update(cx, |s, cx| s.begin_preparation(cx))?;
                smol::unblock(move || {
                    store.apply_group(&pkg, &group, enable, &text(&plan["token"]), true)
                })
                .await
            }
            .await;
            let _ = weak.update(cx, |s, cx| {
                if result.is_ok()
                    && s.preparation.is_some()
                    && let Retry::Group(pkg, _, _) = &retry
                {
                    Form::environment_changed(pkg, cx);
                }
                s.finish_preparation(result.err(), Some(retry));
                cx.notify();
            });
        })
        .detach();
    }
}

fn names(value: &Value) -> String {
    array(value).iter().map(text).collect::<Vec<_>>().join(", ")
}

fn named(section: &Value, id: &str) -> String {
    let title = display_text(&section[id]["name"]);
    if title.is_empty() || title == id {
        id.into()
    } else {
        format!("{title} ({id})")
    }
}

#[cfg(test)]
mod tests {
    use super::{Activity, Review, load_error_message, single_zip, t};
    use mocubie_core::{Store, pack};
    use serde_json::json;
    use std::{fs, path::PathBuf};

    #[test]
    fn only_a_lone_zip_can_start_package_review() {
        assert!(single_zip(&["My Package.ZIP".into()]).is_some());
        assert!(single_zip(&[]).is_none());
        assert!(single_zip(&["movie.mp4".into()]).is_none());
        assert!(single_zip(&["pack.zip.bak".into()]).is_none());
        assert!(single_zip(&["a.zip".into(), "b.zip".into()]).is_none());
        assert!(single_zip(&["a.zip".into(), "b.png".into()]).is_none());
    }

    #[test]
    fn load_dialog_summarizes_metadata_but_preserves_file_errors() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root)?;
        let store = Store::new(root.join("library"))?;
        let missing = store.open_development(&root).unwrap_err();
        assert_eq!(load_error_message(&missing), format!("{missing:#}"));
        for data in ["name: [", "name: {en: Example}"] {
            fs::write(root.join("manifest.yaml"), data)?;
            let err = store.open_development(&root).unwrap_err();
            assert_eq!(
                load_error_message(&err),
                t("The package metadata is invalid.")
            );
            assert!(format!("{err:#}").starts_with("manifest.yaml: "));
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn dropping_a_package_reviews_the_verified_archive_without_installing() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let source = root.join("source");
        fs::create_dir_all(&source)?;
        fs::write(
            source.join("manifest.yaml"),
            r#"
manifest: 1
hostApi: "^0.1.0"
id: org.example.dropped
version: "1.0.0"
name: Example
runtime: {type: python, version: ">=3.10"}
apps:
  run: {name: Run, entry: main.py}
"#,
        )?;
        fs::write(source.join("main.py"), "raise RuntimeError()")?;
        let archive = pack(&source, &root)?;
        let files = [PathBuf::from(archive["path"].as_str().unwrap())];
        let path = single_zip(&files).unwrap();
        let store = Store::new(root.join("library"))?;
        let review = Review::load(&store, path.to_owned(), None)?;
        assert_eq!(review.manifest["id"], "org.example.dropped");
        assert_eq!(review.sha256, archive["sha256"]);
        assert!(review.prepare_now);
        assert!(review.replacement.is_none());
        assert!(Review::load(&store, path.to_owned(), Some("org.example.dropped")).is_err());
        fs::write(path, "not a ZIP")?;
        assert!(Review::load(&store, path.to_owned(), None).is_err());
        assert!(
            store
                .import_checked(path, &review.groups, &review.sha256)
                .is_err()
        );
        assert!(store.imported_packages()?.is_empty());
        assert!(store.list()?.is_empty());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn waiting_for_a_path_or_confirmation_never_claims_work_has_started() {
        assert_eq!(Activity::Idle.status(), None);
        assert_eq!(Activity::Waiting.status(), None);
        assert_eq!(Activity::CheckingResidue.status(), None);
        assert_eq!(Activity::Preparing.status(), Some("Preparing environment…"));
        for phase in [
            Activity::Inspecting,
            Activity::CleaningResidue,
            Activity::Verifying,
            Activity::Purging,
            Activity::Uninstalling,
        ] {
            assert!(phase.status().is_some());
            assert_ne!(phase.status(), Activity::Preparing.status());
        }
    }

    #[test]
    fn install_preselection_replaces_only_the_exclusive_choice() {
        let mut review = Review {
            manifest: json!({"dependencies":{
                "base":{}, "feature":{"optional":true}, "cpu":{"optional":true,"exclusive":"engine"}, "gpu":{"optional":true,"exclusive":"engine"}
            }}),
            path: PathBuf::new(),
            sha256: String::new(),
            replacement: None,
            repair: false,
            groups: vec![],
            prepare_now: true,
        };
        assert!(review.selected("base"));
        assert!(!review.selected("feature"));
        review.toggle("feature", true);
        review.toggle("cpu", true);
        review.toggle("gpu", true);
        assert!(!review.selected("cpu"));
        assert!(review.selected("gpu"));
        review.toggle("gpu", false);
        assert_eq!(review.groups, ["feature"]);
    }
}
