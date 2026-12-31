//! Native, selectable Markdown with an offline-only rendering policy.
use super::*;
use component::text::{
    MarkdownExtensions, RangeHighlight, RenderedText, TextView, TextViewState, TextViewStyle,
};

pub(super) struct Reader {
    pub(super) state: Entity<TextViewState>,
    query: Entity<InputState>,
    hint: &'static str,
    searched: Option<RenderedText>,
    hits: Vec<usize>,
    width: usize,
    current: usize,
}

impl Reader {
    pub(super) fn new(text: &str, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| {
            TextViewState::markdown(text, cx)
                .selectable(true)
                .scrollable(true)
        });
        state.update(cx, |state, cx| state.set_hit_testable(true, cx));
        let hint = t("Find in document");
        let query = cx.new(|cx| InputState::new(w, cx).placeholder(hint));
        cx.subscribe(&query, |view, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                view.search(cx);
            }
        })
        .detach();
        // Long documents parse in the background. Only rerun a search when
        // the rendered text revision changes, never on highlight notifications.
        cx.observe(&state, |view, state, cx| {
            if view.searched.as_ref() != Some(&state.read(cx).rendered_text()) {
                view.search(cx);
            }
        })
        .detach();
        Self {
            state,
            query,
            hint,
            searched: None,
            hits: Vec::new(),
            width: 0,
            current: 0,
        }
    }

    pub(super) fn focus(&self, w: &mut Window, cx: &mut App) {
        let handle = self.state.read(cx).focus_handle().clone();
        w.focus(&handle, cx);
    }

    pub(super) fn find(&mut self, show: bool, w: &mut Window, cx: &mut Context<Self>) {
        if show {
            let selection = self.state.read(cx).selected_text();
            self.query.update(cx, |query, cx| {
                if !selection.trim().is_empty()
                    && selection.len() <= 256
                    && !selection.contains(['\n', '\r'])
                {
                    query.set_value(selection, w, cx);
                }
                query.select_all(w, cx);
                query.focus(w, cx);
            });
            self.search(cx);
        } else {
            self.query
                .update(cx, |input, cx| input.set_value("", w, cx));
            self.focus(w, cx);
            self.searched = None;
            self.hits.clear();
            self.highlight(cx);
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value();
        let text = self.state.read(cx).rendered_text();
        self.hits = matches_in(text.as_str(), &query);
        self.searched = Some(text);
        self.width = query.len();
        self.current = 0;
        self.highlight(cx);
    }

    pub(super) fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let len = self.hits.len();
        if len == 0 {
            return;
        }
        self.current = if back {
            self.current + len - 1
        } else {
            self.current + 1
        } % len;
        self.highlight(cx);
    }

    fn highlight(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let active = self.hits.get(self.current).map(|&i| i..i + self.width);
            let current_color = cx.theme().primary;
            let foreground = cx.theme().primary_foreground;
            let faint = current_color.opacity(0.15);
            // Bound the number of painted spans for very frequent terms.
            let visible = if self.hits.len() <= 512 {
                0..self.hits.len()
            } else {
                self.current..self.current + 1
            };
            let highlights = visible.map(|n| {
                let i = self.hits[n];
                if n == self.current {
                    RangeHighlight::new(i..i + self.width, current_color)
                        .with_foreground(foreground)
                } else {
                    RangeHighlight::new(i..i + self.width, faint)
                }
            });
            let _ = state.set_range_highlights(highlights, cx);
            if let Some(range) = active {
                let _ = state.reveal_range(range, cx);
            }
        });
        cx.notify();
    }

    /// Keep help search in the title bar so that finding text never shifts a chapter.
    pub(super) fn guide_search(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let total = self.hits.len();
        let index = if total == 0 { 0 } else { self.current + 1 };
        let empty = self.query.read(cx).value().is_empty();
        let search = ui::header_search(&self.query, w, cx)
            .min_h(px(32.))
            .rounded(px(8.))
            .prefix(icon(Glyph::Search).text_color(cx.theme().muted_foreground))
            .cleanable(true)
            .when(!empty || w.bounds().size.width > px(732.), |i| {
                i.suffix(
                    note(
                        if empty {
                            key_hint("F").to_owned()
                        } else {
                            format!("{index} / {total}")
                        },
                        cx,
                    )
                    .text_size(px(11.5))
                    .flex_shrink_0(),
                )
            });
        h_flex()
            .flex_1()
            .min_w_0()
            .max_w(px(440.))
            .gap_1()
            .child(
                div()
                    .id("guide-search")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .min_w_0()
                    .flex_1()
                    .rounded(px(8.))
                    .bg(cx.theme().foreground.opacity(if cx.theme().is_dark() {
                        0.08
                    } else {
                        0.05
                    }))
                    .child(search),
            )
            .children([true, false].map(|back| {
                let label = t(if back { "Previous match" } else { "Next match" });
                ui::header_button(if back { "prev" } else { "next" }, cx)
                    .occlude()
                    .icon(icon(if back {
                        Glyph::ChevronUp
                    } else {
                        Glyph::ChevronDown
                    }))
                    .accessibility_label(label)
                    .tooltip(label)
                    .disabled(total == 0)
                    .on_click(cx.listener(move |s, _, _, cx| s.step(back, cx)))
            }))
    }

    pub(super) fn editing_query(&self, w: &Window, cx: &App) -> bool {
        self.query.read(cx).focus_handle(cx).is_focused(w) && !self.query.read(cx).is_composing()
    }
}

impl Render for Reader {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = t("Find in document");
        if hint != self.hint {
            self.hint = hint;
            self.query
                .update(cx, |input, cx| input.set_placeholder(hint, w, cx));
        }
        let mut style = TextViewStyle::default();
        style.table.overflow.x = Some(Overflow::Scroll);
        let view = TextView::new(&self.state)
            .style(style)
            .selectable(true)
            .scrollable(true)
            .markdown_extensions(MarkdownExtensions::default().raw_html(false))
            // Suppress both default and custom URI actions. Even the intrinsic
            // size probe must resolve to the embedded icon, never document data.
            .link(|_, _| None)
            .on_link_click(|_, _, _, _| {})
            .image_source(|_| ImageSource::Resource(Resource::Embedded(Glyph::ImageOff.path())))
            .size_full()
            // Keep the overlay thumb in its own gutter, clear of the last character.
            .pr(px(15.))
            .text_size(px(15.));
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                let mods = &e.keystroke.modifiers;
                if s.query.read(cx).is_composing() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "f" if shortcut(mods) => s.find(true, w, cx),
                    "escape" => s.find(false, w, cx),
                    "enter" | "f3" => s.step(mods.shift, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(view),
            )
    }
}

fn matches_in(text: &str, query: &str) -> Vec<usize> {
    if query.is_empty() || query.len() > text.len() {
        return Vec::new();
    }
    // ASCII folding leaves every UTF-8 byte range valid in the rendered text.
    text.to_ascii_lowercase()
        .match_indices(&query.to_ascii_lowercase())
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::matches_in;

    #[test]
    fn match_offsets_refer_to_the_original_utf8() {
        let text = "Ångström · Café CAFé";
        let hits = matches_in(text, "café");
        assert_eq!(hits.len(), 2);
        assert_eq!(&text[hits[1]..hits[1] + "café".len()], "CAFé");
        assert!(matches_in(text, "").is_empty());
    }
}
