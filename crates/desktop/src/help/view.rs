use super::*;

impl Viewer {
    fn header(&self, width: Pixels, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let title = caption(&self.pkg);
        h_flex()
            .size_full()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .w(width)
                    .min_w_0()
                    .gap_2()
                    .pl_2()
                    .child(icon(Glyph::BookOpen).text_color(emphasis(cx)))
                    .child(
                        ui::one_line("guide-title", title.clone(), title, cx)
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().foreground),
                    ),
            )
            .when_some(self.page.as_ref(), |bar, page| {
                bar.child(
                    page.reader
                        .update(cx, |reader, cx| reader.guide_search(w, cx)),
                )
            })
    }

    fn sidebar(&self, width: Pixels, cx: &mut Context<Self>) -> Div {
        let mut top = h_flex().h(px(40.)).flex_shrink_0().gap_1().pr_2().min_w_0();
        if let Some(index) = self.current.filter(|_| self.docs.len() > 1) {
            let title = self.docs[index].title.clone();
            top = top
                .child(
                    ui::header_button("documents", cx)
                        .icon(icon(Glyph::ArrowLeft))
                        .tooltip(t("Back to documents"))
                        .accessibility_label(t("Back to documents"))
                        .on_click(cx.listener(|s, _, w, cx| s.navigate(None, w, cx))),
                )
                .child(
                    ui::one_line("document-title", title.clone(), title, cx)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(14.))
                        .text_color(cx.theme().foreground),
                );
        } else {
            top = top
                .pl_3()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(
                    if self.current.is_some() {
                        "Contents"
                    } else {
                        "Documents"
                    },
                )));
        }

        let mut rows = v_flex()
            .id("guide-sidebar")
            .track_scroll(&self.sidebar)
            .min_h_0()
            .flex_1()
            .w_full()
            .gap(px(2.))
            .pr_2()
            .overflow_y_scroll();
        if let Some(page) = &self.page {
            let sections = &page.manual.sections;
            let base = sections.iter().map(|s| s.level).min().unwrap_or(1);
            if sections.is_empty() {
                rows = rows.child(note(t("No headings"), cx).px_3());
            }
            for (index, section) in sections.iter().enumerate() {
                let selected = page.selected == Some(index);
                let depth = section.level - base;
                let row = Button::new(("topic", index))
                    .custom(ui::header_button_variant(cx))
                    .accessibility_label(section.title.clone())
                    .tooltip(section.title.clone())
                    .w_full()
                    .h(px(32.))
                    .flex_shrink_0()
                    .rounded(px(7.))
                    .pl(px(12. + 10. * f32::from(depth)))
                    .pr_2()
                    .when(selected, |v| v.bg(ui::selected(cx)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(13.))
                            .when(depth == 0 || selected, |s| {
                                s.font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(selected, |s| s.text_color(emphasis(cx)))
                            .child(section.title.clone()),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| s.select(Some(index), cx)));
                rows = rows.child(row);
            }
        } else if self.current.is_none() {
            for (index, doc) in self.docs.iter().enumerate() {
                let key = doc.key.clone();
                rows = rows.child(
                    Button::new(("document", index))
                        .custom(ui::header_button_variant(cx))
                        .w_full()
                        .h(px(36.))
                        .flex_shrink_0()
                        .accessibility_label(doc.title.clone())
                        .tooltip(doc.title.clone())
                        .icon(icon(Glyph::File))
                        .child(div().min_w_0().flex_1().truncate().child(doc.title.clone()))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.navigate(
                                Some(Target {
                                    key: key.clone(),
                                    anchor: None,
                                }),
                                w,
                                cx,
                            )
                        })),
                );
            }
        }
        v_flex()
            .w(width)
            .min_h_0()
            .flex_shrink_0()
            .gap_1()
            .child(top)
            .child(rows.vertical_scrollbar(&self.sidebar))
    }

    fn body(&self, cx: &mut Context<Self>) -> Div {
        let body = panel(cx).flex_1().overflow_hidden();
        if let Some(page) = &self.page {
            let weak = cx.weak_entity();
            return body
                .when(page.missing, |panel| {
                    panel.child(
                        h_flex()
                            .gap_2()
                            .px_5()
                            .py_3()
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(icon(Glyph::CircleAlert).text_color(cx.theme().warning))
                            .child(t("Section not found")),
                    )
                })
                .child(
                    div()
                        .min_h_0()
                        .min_w_0()
                        .flex_1()
                        .py_4()
                        .pl_5()
                        .pr_1()
                        .overflow_hidden()
                        .on_children_prepainted(move |_, w, _| {
                            let weak = weak.clone();
                            w.on_next_frame(move |_, cx| {
                                let _ = weak.update(cx, |s, cx| s.sync_scroll(cx));
                            });
                        })
                        .child(page.reader.clone()),
                );
        }

        let center = body.items_center().justify_center().gap_3().p_6();
        if self.loading.is_some() {
            center.child(component::spinner::Spinner::new())
        } else if let Some(error) = &self.error {
            center
                .child(
                    icon(Glyph::CircleAlert)
                        .size(px(24.))
                        .text_color(cx.theme().warning),
                )
                .child(heading(t("Document unavailable")))
                .when(error != t("Document unavailable"), |v| {
                    v.child(note(error.clone(), cx).max_w_full().line_clamp(3))
                })
                .child(
                    button("retry-guide", Glyph::RefreshCw, t("Retry"))
                        .on_click(cx.listener(|s, _, w, cx| s.navigate(s.location(), w, cx))),
                )
        } else {
            center
                .child(
                    icon(Glyph::BookOpen)
                        .size(px(32.))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(heading(name(&self.pkg)))
                .child(note(t("Choose a document from the sidebar"), cx))
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let mods = &event.keystroke.modifiers;
        let reader = &page.reader;
        let editing = reader.read(cx).editing_query(w, cx);
        match event.keystroke.key.as_str() {
            "f" if shortcut(mods) => reader.update(cx, |r, cx| r.find(true, w, cx)),
            "escape" if editing => reader.update(cx, |r, cx| r.find(false, w, cx)),
            "f3" | "enter" if editing || event.keystroke.key == "f3" => {
                reader.update(cx, |r, cx| r.step(mods.shift, cx))
            }
            _ => return,
        };
        cx.stop_propagation();
    }
}

impl Render for Viewer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.locale != cx.global::<Desktop>().locale {
            self.navigate(self.location(), w, cx);
        }
        let width = (w.bounds().size.width * 0.26).clamp(px(158.), px(268.));
        shell(cx)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key_down))
            .child(title_bar(cx).child(self.header(width, w, cx)))
            .child(
                h_flex()
                    .flex_1()
                    .items_stretch()
                    .min_h_0()
                    .min_w_0()
                    .mx_3()
                    .mb_3()
                    .child(self.sidebar(width, cx))
                    .child(self.body(cx)),
            )
    }
}
