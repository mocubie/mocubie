//! Shared navigation for the library and package manager.
use super::*;

pub(super) fn title_bar_icon() -> Option<Icon> {
    (!cfg!(target_os = "macos")).then(|| brand_icon(20.))
}

fn tool(id: &'static str, glyph: Glyph, label: impl Into<SharedString>, cx: &App) -> Button {
    let label = label.into();
    ui::header_button(id, cx)
        .occlude()
        .icon(icon(glyph))
        .accessibility_label(label.clone())
        .tooltip(label)
}

// Keep the toolbar and search box stationary when task counts change.
fn counted_tool(button: Button, count: usize, color: Hsla) -> Div {
    div()
        .relative()
        .flex_shrink_0()
        .child(button)
        .when(count > 0, |v| {
            v.child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .right(px(-2.))
                    .min_w(px(14.))
                    .px(px(3.))
                    .rounded(px(7.))
                    .text_center()
                    .text_size(px(10.))
                    .line_height(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(color)
                    .text_color(if color.l > 0.6 { black() } else { white() })
                    .child(if count > 99 {
                        "99+".to_owned()
                    } else {
                        count.to_string()
                    }),
            )
        })
}

impl Library {
    pub(super) fn header(&self, w: &mut Window, cx: &mut Context<Self>) -> ui::WindowHeader {
        let reviewing = self.review.is_some();
        let home = !self.manage && !reviewing;
        let width = w.bounds().size.width;
        let mut bar = h_flex().size_full().min_w_0().gap_2();
        if home {
            bar = bar.children(title_bar_icon());
            if !self.has_catalog_apps() {
                bar = bar.child(div().flex_1());
            } else {
                let search = ui::header_search(&self.search, w, cx)
                    .prefix(icon(Glyph::Search).text_color(cx.theme().muted_foreground))
                    .cleanable(true)
                    .when(width > px(760.), |v| {
                        v.suffix(note(key_hint("K"), cx).text_size(px(11.5)))
                    })
                    .min_h(px(32.))
                    .px(px(11.));
                bar = bar.child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .px(px(if width >= px(720.) { 22. } else { 6. }))
                        .justify_center()
                        .child(
                            ui::search_box("search-box", search, w, cx)
                                .w_full()
                                .max_w(px(408.)),
                        ),
                );
            }
        } else {
            bar = bar
                .when(!reviewing, |v| {
                    v.child(
                        tool(
                            "back",
                            Glyph::ArrowLeft,
                            format!("{}  {}", t("Library"), key_hint("1")),
                            cx,
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.set_management(false, w, cx))),
                    )
                })
                .child(
                    heading(t(self
                        .review
                        .as_ref()
                        .map_or("Manage packages", |review| review.title())))
                    .flex_shrink_0(),
                )
                .child(div().flex_1());
        }
        if !reviewing {
            let tools = self.tools(home, cx);
            #[cfg(target_os = "macos")]
            let tools = ui::header_tools("library-tools", tools, w, cx);
            bar = bar.child(tools);
        }
        title_bar(cx)
            .on_close_window(|_, w, cx| {
                if can_close_library(w, cx) {
                    w.remove_window()
                }
            })
            .child(bar)
    }

    fn tools(&self, home: bool, cx: &mut Context<Self>) -> Div {
        let active = schedule::active_count(cx);
        let recovered = cx.global::<Desktop>().recovered;
        let warning = cx.theme().warning;
        let unavailable = if !self.unavailable.is_empty() {
            Some(t("Package unavailable"))
        } else if self.restoring.iter().any(|r| r.error.is_some()) {
            Some(t("Development folder unavailable"))
        } else {
            None
        };
        let mut history = format!(
            "{}  {}",
            t("History"),
            key_hint(&HISTORY_KEY.to_ascii_uppercase())
        );
        if active > 0 {
            history.push_str(&format!(" · {} ({active})", t("Active")));
        }
        if recovered > 0 {
            history.push_str(&format!(" · {} ({recovered})", t("Interrupted tasks")));
        }
        let mut manage = format!("{}  {}", t("Manage packages"), key_hint("2"));
        if let Some(problem) = unavailable {
            manage.push_str(&format!(" · {problem}"));
        }
        h_flex()
            .flex_shrink_0()
            .gap(px(2.))
            .when(home, |v| {
                v.child(
                    tool("manage", Glyph::FolderCog, manage, cx)
                        .when(unavailable.is_some(), |b| b.text_color(warning))
                        .on_click(cx.listener(|s, _, w, cx| s.set_management(true, w, cx))),
                )
            })
            .child(counted_tool(
                tool("history", Glyph::RotateCcwClock, history, cx)
                    .when(recovered > 0, |b| b.text_color(warning))
                    .on_click(|_, _, cx| schedule::open_tasks(cx)),
                active,
                cx.theme().primary,
            ))
            .child(
                tool(
                    "preferences",
                    Glyph::Settings,
                    format!("{}  {}", t("Settings"), key_hint(",")),
                    cx,
                )
                .disabled(self.processing())
                .on_click(cx.listener(|s, _, w, cx| s.open_settings(w, cx))),
            )
            .child(crate::help::guide_button(cx))
            .children(ui::caption_separator(cx))
    }
}
