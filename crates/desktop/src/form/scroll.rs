use super::*;
use component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarHandle};
use std::rc::Rc;

// Leave room for the entire hit target, even when the thumb fades out.
pub(super) const GUTTER: Pixels = px(14.);

#[track_caller]
pub(super) fn thumb(handle: &(impl ScrollbarHandle + Clone)) -> Scrollbar {
    Scrollbar::vertical(handle).styles(|styles| {
        styles
            .track(|s| s.width(px(10.)))
            .thumb(|s| s.width(px(3.)).inset(px(3.)).radius(px(2.)))
            .thumb_hover(|s| s.width(px(4.)))
            .thumb_active(|s| s.width(px(4.)))
    })
}

pub(super) fn vertical(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    content: Div,
) -> Stateful<Div> {
    // Keep padding on the content so the overlay never extends the scroll range.
    let area = v_flex()
        .id(id)
        .min_h_0()
        .min_w_0()
        .track_scroll(handle)
        .overflow_y_scroll()
        .child(content.flex_shrink_0().min_w_0().pr(GUTTER));
    Scrollbar::bind_scroll_parent(area, Rc::new(handle.clone()), ScrollbarAxis::Vertical)
        .child(thumb(handle))
}
