//! Keep the outline and the virtualized Markdown view in sync using source positions.
//! Titles alone are not unique; Markdown markup and Unicode also change rendered offsets.
use super::*;
use component::text::CaretAffinity;

pub(super) enum Jump {
    Reveal(usize),
    Align(usize, u8),
    Settle,
}

impl Viewer {
    pub(super) fn select(&mut self, section: Option<usize>, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        page.selected = section.or_else(|| page.manual.section_at(0));
        if let Some(index) = page.selected {
            self.sidebar.scroll_to_item(index);
        }
        page.jump = section.map(Jump::Reveal);
        if section.is_some() {
            page.missing = false;
        }
        self.sync_scroll(cx);
        cx.notify();
    }

    /// The first frame reveals a virtualized block, the next has its real bounds.
    /// Record the final offset after clamping so a short last chapter stays selected.
    pub(super) fn sync_scroll(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        let state = page.reader.read(cx).state.clone();
        let text = state.read(cx);
        if text.is_parsing() {
            return;
        }
        let list = text.list_state();
        let viewport = list.viewport_bounds();
        match page.jump.take() {
            Some(Jump::Reveal(index)) => {
                let source = page.manual.sections[index].source.clone();
                if let Some(range) = text.rendered_text().range_for_source(source) {
                    state.update(cx, |text, cx| {
                        let _ = text.reveal_range(range, cx);
                    });
                    page.jump = Some(Jump::Align(index, 3));
                    cx.notify();
                }
            }
            Some(Jump::Align(index, retries)) => {
                let start = page.manual.sections[index].source.start;
                if let Some(bounds) =
                    text.bounds_for_source_offset(start, CaretAffinity::Downstream)
                {
                    list.scroll_by(bounds.top() - viewport.top());
                    page.jump = Some(Jump::Settle);
                } else if retries > 0 {
                    page.jump = Some(Jump::Align(index, retries - 1));
                } else {
                    page.jump = Some(Jump::Settle);
                }
                cx.notify();
            }
            Some(Jump::Settle) => page.scroll = Some(list.logical_scroll_top()),
            None => {
                let offset = list.logical_scroll_top();
                if page.scroll.replace(offset) == Some(offset) {
                    return;
                }
                let probe = viewport.origin + point(px(4.), px(10.));
                if let Some(hit) = text.source_offset_for_point(probe) {
                    let selected = page.manual.section_at(hit.offset());
                    if page.selected != selected {
                        page.selected = selected;
                        if let Some(index) = selected {
                            self.sidebar.scroll_to_item(index);
                        }
                        cx.notify();
                    }
                }
            }
        }
    }
}
