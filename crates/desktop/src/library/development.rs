use super::*;
use mocubie_core::DevelopmentFolder;

pub(super) struct Restore {
    pub folder: Arc<DevelopmentFolder>,
    pub error: Option<String>,
}

impl Library {
    pub(super) fn restore_development(&mut self, cx: &mut Context<Self>) {
        self.restoring.clear();
        match self.store.active_development() {
            Ok(folders) => {
                for folder in folders {
                    if !self
                        .packages
                        .iter()
                        .any(|p| p.development && p.root == folder.path)
                    {
                        self.restore_folder(Arc::new(folder), cx);
                    }
                }
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn restore_folder(&mut self, folder: Arc<DevelopmentFolder>, cx: &mut Context<Self>) {
        self.restoring.push(Restore {
            folder: folder.clone(),
            error: None,
        });
        let locale = cx.global::<Desktop>().locale.clone();
        cx.spawn(async move |weak, cx| {
            let source = folder.clone();
            let result = smol::unblock(move || source.restore_for(&locale)).await;
            let _ = weak.update(cx, |s, cx| {
                // A manual load, close or library switch supersedes this read.
                let Some(i) = s
                    .restoring
                    .iter()
                    .position(|item| Arc::ptr_eq(&item.folder, &folder))
                else {
                    return;
                };
                match result {
                    Ok(pkg) => {
                        s.restoring.remove(i);
                        if folder.ready {
                            s.packages.push(pkg);
                        } else {
                            s.add_pending_folder(pkg, false);
                        }
                        s.refresh_languages(cx);
                    }
                    Err(err) => s.restoring[i].error = Some(format!("{err:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn restore_notice(&self, cx: &mut Context<Self>) -> Div {
        let content = v_flex()
            .flex_1()
            .min_w_0()
            .p_4()
            .items_center()
            .justify_center()
            .gap_3();
        if self.restoring.iter().all(|r| r.error.is_none()) {
            return content
                .child(component::spinner::Spinner::new())
                .child(note(t("Restoring development folders…"), cx));
        }
        content
            .child(
                icon(Glyph::FolderOpen)
                    .size(px(36.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(heading(t("Development folder unavailable")))
            .child(
                note(
                    t("Check the source folder and manifest.yaml, then retry in Manage."),
                    cx,
                )
                .whitespace_normal(),
            )
            .when(!self.manage, |v| {
                v.child(
                    button("restore-management", Glyph::FolderCog, t("Manage")).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.manage = true;
                            cx.notify();
                        }),
                    ),
                )
            })
    }

    pub(super) fn restore_rows(&self, cx: &mut Context<Self>) -> Vec<Div> {
        self.restoring
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let path = item.folder.path.clone();
                let folder = item.folder.clone();
                let closing = folder.clone();
                let mut line = v_flex().flex_1().min_w_0().gap_1().child(
                    ui::one_line(
                        ("restore-path", i),
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        path.display().to_string(),
                        cx,
                    )
                    .text_color(cx.theme().foreground),
                );
                if let Some(error) = &item.error {
                    line = line.child(
                        ui::one_line(
                            ("restore-error", i),
                            t("Unavailable").into(),
                            error.clone(),
                            cx,
                        )
                        .text_color(cx.theme().warning),
                    );
                } else {
                    line = line.child(note(t("Restoring…"), cx).truncate());
                }
                h_flex()
                    .min_h(px(60.))
                    .min_w_0()
                    .flex_shrink_0()
                    .gap_1()
                    .p_2()
                    .child(line)
                    .when(item.error.is_some(), |v| {
                        v.child(
                            packages::action(("retry-folder", i), Glyph::RefreshCw, t("Retry"), cx)
                                .disabled(self.processing())
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if s.busy() {
                                        return;
                                    }
                                    if let Some(index) = s
                                        .restoring
                                        .iter()
                                        .position(|r| Arc::ptr_eq(&folder, &r.folder))
                                    {
                                        let item = s.restoring.remove(index);
                                        s.restore_folder(item.folder, cx);
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .when(item.error.is_none(), |v| {
                        v.child(component::spinner::Spinner::new().small())
                    })
                    .child(
                        packages::action(
                            ("forget-folder", i),
                            Glyph::FolderX,
                            t("Close development folder"),
                            cx,
                        )
                        .disabled(self.processing())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.busy()
                                || !s.restoring.iter().any(|r| Arc::ptr_eq(&r.folder, &closing))
                            {
                                return;
                            }
                            match s.store.close_development(&path, &closing.id) {
                                Ok(()) => {
                                    s.restoring.retain(|r| r.folder.path != path);
                                    s.error = None;
                                }
                                Err(err) => s.error = Some(format!("{err:#}")),
                            }
                            cx.notify();
                        })),
                    )
            })
            .collect()
    }
}
