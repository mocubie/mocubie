//! Composite AppKit glass behind GPUI controls on macOS 26 and later.
use super::*;
use objc2::{MainThreadMarker, available, runtime::AnyClass};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBox,
    NSBoxType, NSColor, NSGlassEffectView, NSTitlePosition, NSWorkspace,
};
use std::ptr::NonNull;

// AppKit draws the rim and shadow outside the glass frame. GPUI clips each
// native view to its own rectangle, so enlarge only that rectangle.
const GLASS_OUTSET: f32 = 4.;

pub(super) fn supported() -> bool {
    available!(macos = 26.0) && AnyClass::get(c"NSGlassEffectView").is_some()
}

pub(super) fn reduce_transparency() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

fn attach(radius: f64, w: &mut Window, cx: &mut App) -> Option<NativeView> {
    if !supported() {
        return None;
    }
    let mtm = MainThreadMarker::new()?;
    let glass = NSGlassEffectView::new(mtm);
    glass.setCornerRadius(radius);

    // GPUI cuts a rectangular opening through its Metal layer for each native
    // view. Fill the corners outside the capsule with the window's same tint.
    let backing = NSBox::new(mtm);
    backing.setBoxType(NSBoxType::Custom);
    backing.setTitlePosition(NSTitlePosition::NoTitle);
    backing.setBorderWidth(0.);
    let mut margins = backing.contentViewMargins();
    margins.width = GLASS_OUTSET.into();
    margins.height = GLASS_OUTSET.into();
    backing.setContentViewMargins(margins);
    let Rgba { r, g, b, a } = backdrop::tint(cx).into();
    backing.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
        r.into(),
        g.into(),
        b.into(),
        a.into(),
    ));
    // SAFETY: Both names are immutable AppKit constants available on macOS 26.
    let name = unsafe {
        if cx.theme().is_dark() {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    backing.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    backing.setContentView(Some(&glass));

    // SAFETY: This is a live, unattached NSView on the main thread. GPUI
    // retains it and owns its geometry, stacking and removal from this point.
    unsafe { NativeView::new(NonNull::from(&*backing).cast(), w, cx) }.ok()
}

fn capsule(id: &'static str, controls: Div, search: bool, w: &mut Window, cx: &mut App) -> Div {
    let height = if search { 32. } else { 40. };
    let key = (id, usize::from(cx.theme().is_dark()));
    let state = w.use_keyed_state(key, cx, |w, cx| attach(height / 2., w, cx));
    let Some(glass) = state.read(cx).clone() else {
        return controls;
    };
    // Cover the native hitbox after painting it. The controls occlude the
    // center, leaving only the extra margin to handle title bar gestures.
    let margin =
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, |event, w, _| {
                if w.default_prevented() {
                    return;
                }
                if event.click_count == 2 {
                    w.titlebar_double_click();
                } else {
                    w.start_window_move();
                }
            });
    let foreground = h_flex()
        .occlude()
        .h_full()
        .when(search, |row| row.w_full().min_w_0())
        .when(!search, |row| row.p(px(4.)))
        .child(controls);
    let capsule = div()
        .relative()
        .h(px(height as f32))
        .when(search, |row| row.w_full().min_w_0())
        .when(!search, |row| row.flex_shrink_0())
        .child(
            div()
                .id(id)
                .absolute()
                .inset(px(-GLASS_OUTSET))
                .child(glass)
                .child(margin)
                .test_support(),
        )
        .child(foreground);
    // GPUI screenshots omit the AppKit layer. Check the actual unclipped
    // opening against the controls at every window size in the GUI suite.
    #[cfg(feature = "gui-test")]
    let capsule = capsule.on_children_prepainted(move |bounds, w, _| {
        let visible = bounds[0].intersect(&w.content_mask().bounds);
        assert_eq!(visible, bounds[1].dilate(px(4.)), "{id} glass margin");
    });
    capsule
}

pub(super) fn toolbar(id: &'static str, controls: Div, w: &mut Window, cx: &mut App) -> Div {
    capsule(id, controls, false, w, cx)
}

pub(super) fn search(id: &'static str, content: Div, w: &mut Window, cx: &mut App) -> Div {
    capsule(id, content, true, w, cx)
}
