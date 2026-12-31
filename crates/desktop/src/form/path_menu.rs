//! File-or-folder pickers share the same choices on the field and browse buttons.
use super::*;
use component::{
    Selectable as _,
    menu::{PopupMenu, PopupMenuItem},
};

pub(super) fn option(spec: &Value, dir: bool) -> (Glyph, &'static str) {
    match (dir, spec["multiple"] == true) {
        (true, true) => (Glyph::FolderOpen, t("Choose folders")),
        (true, false) => (Glyph::FolderOpen, t("Choose folder")),
        (false, _) if spec["mode"] == "save" => (Glyph::File, t("Save as…")),
        (false, true) => (Glyph::File, t("Choose files")),
        (false, false) => (Glyph::File, t("Choose file")),
    }
}

pub(super) fn choices(
    ix: usize,
    spec: &Value,
    batch: bool,
    cx: &Context<Form>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + use<> {
    let owner = cx.entity();
    let options = [false, true].map(|dir| {
        let choice = if dir && batch {
            (Glyph::FolderOpen, t("Choose folder"))
        } else {
            option(spec, dir)
        };
        (dir, choice)
    });
    move |mut menu, w, _| {
        for (dir, (glyph, label)) in options {
            menu = menu.item(
                PopupMenuItem::new(label)
                    .icon(icon(glyph))
                    .on_click(w.listener_for(&owner, move |s, _, w, cx| s.browse(ix, dir, w, cx))),
            );
        }
        menu
    }
}

#[derive(Default)]
struct BrowseMenu {
    menu: Option<Entity<PopupMenu>>,
    closing: Option<Task<()>>,
    over_button: bool,
    over_menu: bool,
}

impl BrowseMenu {
    fn show(
        &mut self,
        build: impl FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu,
        activate: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.has_active_drag() || w.has_active_dialog(cx) {
            return;
        }
        self.closing = None;
        let menu = self.menu.get_or_insert_with(|| {
            let previous = w.focused(cx);
            let menu = PopupMenu::build(w, cx, |menu, w, cx| {
                build(menu, w, cx).when_some(previous, |menu, focus| menu.action_context(focus))
            });
            cx.subscribe_in(&menu, w, |s, _, _: &DismissEvent, w, cx| {
                // PopupMenu treats a press on its own trigger as an outside press.
                if s.over_button && !w.last_input_was_keyboard() {
                    return;
                }
                s.menu = None;
                s.over_menu = false;
                s.closing = None;
                cx.notify();
            })
            .detach();
            cx.notify();
            menu
        });
        // Hovering alone must leave the path editor's keyboard focus intact.
        if activate {
            menu.focus_handle(cx).focus(w, cx);
        }
    }

    fn update_hover(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.closing = None;
        let Some(menu) = &self.menu else { return };
        let focus = menu.focus_handle(cx);
        if self.over_button
            || self.over_menu
            || (w.last_input_was_keyboard() && focus.is_focused(w))
        {
            return;
        }
        // Leave time to cross the gap between the trigger and the menu.
        self.closing = Some(cx.spawn_in(w, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let _ = this.update_in(cx, |s, w, cx| {
                if focus.is_focused(w) {
                    w.dispatch_action(Box::new(base::actions::Cancel), cx);
                } else {
                    s.menu = None;
                    cx.notify();
                }
            });
        }));
    }
}

pub(super) fn button(
    ix: usize,
    spec: &Value,
    batch: bool,
    w: &mut Window,
    cx: &mut Context<Form>,
) -> base::Popup {
    let state = w.use_keyed_state(("browse-menu", ix), cx, |_, _| BrowseMenu::default());
    let menu = state.read(cx).menu.clone();
    let hover = choices(ix, spec, batch, cx);
    let activate = hover.clone();
    let trigger = Button::new(("browse", ix))
        .h(ui::CONTROL_HEIGHT)
        .w(px(56.))
        .px(px(7.))
        .rounded(ui::CONTROL_RADIUS)
        .icon(icon(Glyph::Ellipsis))
        .dropdown_caret(true)
        .accessibility_label(t(if batch {
            "Choose files or a folder"
        } else {
            "Choose files or folders"
        }))
        .aria_expanded(menu.is_some())
        .open(menu.is_some())
        .on_hover(w.listener_for(&state, move |s, inside, w, cx| {
            s.over_button = *inside;
            if *inside {
                s.show(&hover, false, w, cx);
            } else {
                s.update_hover(w, cx);
            }
        }))
        .on_click(w.listener_for(&state, move |s, _, w, cx| s.show(&activate, true, w, cx)));
    base::Popup::new(("browse-popup", ix), trigger)
        .anchor(Anchor::TopRight)
        .offset(px(4.))
        .when_some(menu, |popup, menu| {
            // PopupMenu occludes its parents. Track hover above it without blocking clicks.
            popup.content(
                div().relative().child(menu).child(
                    div()
                        .id("choices")
                        .absolute()
                        .inset_0()
                        .on_hover(w.listener_for(&state, |s, inside, w, cx| {
                            s.over_menu = *inside;
                            s.update_hover(w, cx);
                        })),
                ),
            )
        })
}
