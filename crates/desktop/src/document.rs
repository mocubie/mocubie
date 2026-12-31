//! Read-only text for diagnostics, logs and table cells.
use super::*;
use component::input::{Editor, EditorState};

const TEXT_LIMIT: usize = 1024 * 1024;

pub(super) fn open(title: String, mut text: String, cx: &mut App) {
    let caption = format!("{title} — Mocubie");
    let clipped = text.len() > TEXT_LIMIT;
    if clipped {
        text.truncate(text.floor_char_boundary(TEXT_LIMIT));
    }
    sizing::DOCUMENT
        .open(&caption, cx, move |w, cx| {
            cx.new(|cx| {
                let editor = editor(text, w, cx);
                editor.update(cx, |state, cx| state.focus(w, cx));
                Document {
                    title,
                    editor,
                    clipped,
                }
            })
        })
        .detach_and_log_err(cx);
}

struct Document {
    title: String,
    editor: Entity<EditorState>,
    clipped: bool,
}

impl Render for Document {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = h_flex()
            .gap_2()
            .min_w_0()
            .child(icon(Glyph::FileText).text_color(cx.theme().muted_foreground))
            .child(
                heading(self.title.clone())
                    .text_size(ui::BODY_SIZE)
                    .truncate(),
            );
        let tools = text_tools(&self.editor)
            .w_full()
            .min_w_0()
            .h(px(44.))
            .flex_shrink_0()
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(self.clipped, |v| {
                v.child(
                    note(t("Showing the first 1 MiB"), cx)
                        .ml_2()
                        .text_color(cx.theme().warning),
                )
            });
        let body = v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .p_3()
            .child(
                Editor::new(&self.editor)
                    .readonly(true)
                    .appearance(false)
                    .h(relative(1.))
                    .text_size(px(14.)),
            );
        shell(cx).child(title_bar(cx).child(title)).child(
            panel(cx)
                .flex_1()
                .overflow_hidden()
                .mx_3()
                .mb_3()
                .child(tools)
                .child(body),
        )
    }
}

fn editor(text: String, w: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let wrap = text.lines().all(|line| line.len() <= 16 * 1024);
    cx.new(|cx| {
        EditorState::new(w, cx)
            .language("plaintext")
            .line_number(true)
            .soft_wrap(wrap)
            .searchable(true)
            .default_value(text)
    })
}

fn text_tools(editor: &Entity<EditorState>) -> Div {
    let search = editor.clone();
    let copy = editor.clone();
    h_flex()
        .gap_2()
        .child(
            Button::new("find")
                .ghost()
                .icon(icon(Glyph::Search))
                .tooltip(key_hint("F"))
                .on_click(move |_, w, cx| {
                    search.update(cx, |state, cx| {
                        state.focus(w, cx);
                        state.open_search(false, cx);
                    })
                }),
        )
        .child(
            component::clipboard::Clipboard::new("copy-text")
                .with_size(component::Size::Medium)
                .tooltip(t("Copy text"))
                .value_fn(move |_, cx| copy.read(cx).value().to_string().into()),
        )
}
