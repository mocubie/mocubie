//! Apply native Windows acrylic and a single theme tint behind each window’s content.
use super::*;

pub(super) const KEY: &str = "acrylic";

pub(super) fn requested(preferences: &Value) -> bool {
    preferences[KEY].as_bool().unwrap_or(false)
}

pub(super) fn restore(preferences: &Value, cx: &mut App) {
    cx.global_mut::<Desktop>().acrylic = requested(preferences);
    cx.refresh_windows();
}

pub(super) fn init(cx: &mut App) {
    // Register after GPUI Kit so our window tint replaces its opaque root fill.
    base::Root::register_plugin(cx, |_, _| Backdrop::default());
}

#[derive(Default)]
struct Backdrop {
    applied: bool,
}

impl Backdrop {
    fn change(&mut self, enabled: bool) -> Option<WindowBackgroundAppearance> {
        if self.applied == enabled {
            return None;
        }
        self.applied = enabled;
        Some(if enabled {
            // GPUI's Windows backend maps Blurred to the native acrylic policy.
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        })
    }
}

impl base::RootPlugin for Backdrop {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(material) = self.change(cx.global::<Desktop>().acrylic) {
            window.set_background_appearance(material);
        }
    }

    fn style(&self, root: &mut Stateful<Div>, _: &mut Window, cx: &mut App) {
        if self.applied {
            let opacity = if cx.theme().is_dark() { 0.76 } else { 0.73 };
            root.style().background = Some(surface(cx).opacity(opacity).into());
        }
    }

    fn has_open_layers(&self, _: &App) -> bool {
        false
    }
}

impl Render for Backdrop {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[cfg(test)]
mod tests {
    use super::{Backdrop, WindowBackgroundAppearance, requested};
    use serde_json::json;

    #[test]
    fn acrylic_requires_an_explicit_opt_in() {
        for prefs in [
            json!({}),
            json!({"dark":true}),
            json!({"acrylic":"true"}),
            json!({"acrylic":false}),
        ] {
            assert!(!requested(&prefs));
        }
        assert!(requested(&json!({"acrylic":true})));
    }

    #[test]
    fn each_window_updates_only_on_material_changes() {
        let mut main = Backdrop::default();
        assert_eq!(main.change(false), None);
        assert_eq!(main.change(true), Some(WindowBackgroundAppearance::Blurred));
        let mut app = Backdrop::default();
        assert_eq!(app.change(true), Some(WindowBackgroundAppearance::Blurred));
        for window in [&mut main, &mut app] {
            assert_eq!(window.change(true), None);
            assert_eq!(
                window.change(false),
                Some(WindowBackgroundAppearance::Opaque)
            );
            assert_eq!(window.change(false), None);
        }
    }
}
