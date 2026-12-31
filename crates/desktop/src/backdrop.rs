//! GPUI maps Blurred to acrylic on Windows and NSVisualEffectView on macOS.
use super::*;

#[cfg(windows)]
pub(super) const KEY: &str = "acrylic";
#[cfg(target_os = "macos")]
pub(super) const KEY: &str = "backgroundMaterial";

#[derive(Default, Debug, Clone, Copy, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Material {
    #[default]
    Opaque,
    Frosted,
    #[cfg(target_os = "macos")]
    LiquidGlass,
}

#[cfg(windows)]
impl Material {
    pub fn read(preferences: &Value) -> Self {
        if preferences[KEY] == true {
            Self::Frosted
        } else {
            Self::Opaque
        }
    }
}

#[cfg(target_os = "macos")]
impl Material {
    pub fn read(preferences: &Value) -> Self {
        Self::from_preferences(preferences, glass::supported())
    }

    fn from_preferences(preferences: &Value, glass_available: bool) -> Self {
        match serde_json::from_value(preferences[KEY].clone()).unwrap_or_default() {
            Self::LiquidGlass if !glass_available => Self::Frosted,
            material => material,
        }
    }

    pub fn choices() -> &'static [Self] {
        if glass::supported() {
            &[Self::Opaque, Self::Frosted, Self::LiquidGlass]
        } else {
            &[Self::Opaque, Self::Frosted]
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Opaque => t("Opaque"),
            Self::Frosted => t("Frosted glass"),
            Self::LiquidGlass => t("Liquid Glass"),
        }
    }
}

pub(super) fn current(cx: &App) -> Material {
    let selected = cx.global::<Desktop>().appearance.material;
    #[cfg(target_os = "macos")]
    if selected != Material::Opaque && glass::reduce_transparency() {
        return Material::Opaque;
    }
    selected
}

pub(super) fn tint(cx: &App) -> Hsla {
    #[cfg(windows)]
    let opacity = if cx.theme().is_dark() { 0.76 } else { 0.73 };
    #[cfg(target_os = "macos")]
    let opacity = if cx.theme().is_dark() { 0.68 } else { 0.64 };
    surface(cx).opacity(opacity)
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
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        })
    }
}

impl base::RootPlugin for Backdrop {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(material) = self.change(current(cx) != Material::Opaque) {
            window.set_background_appearance(material);
        }
    }

    fn style(&self, root: &mut Stateful<Div>, _: &mut Window, cx: &mut App) {
        if self.applied {
            root.style().background = Some(tint(cx).into());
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
    use super::{Backdrop, Material, WindowBackgroundAppearance};
    use serde_json::json;

    #[cfg(windows)]
    #[test]
    fn acrylic_requires_an_explicit_opt_in() {
        for prefs in [
            json!({}),
            json!({"dark":true}),
            json!({"acrylic":"true"}),
            json!({"acrylic":false}),
        ] {
            assert_eq!(Material::read(&prefs), Material::Opaque);
        }
        assert_eq!(Material::read(&json!({"acrylic":true})), Material::Frosted);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_materials_round_trip_and_fall_back_on_older_systems() {
        for prefs in [
            json!({}),
            json!({"acrylic": true}),
            json!({"backgroundMaterial":"unknown"}),
        ] {
            assert_eq!(Material::from_preferences(&prefs, true), Material::Opaque);
        }
        for choice in [Material::Opaque, Material::Frosted, Material::LiquidGlass] {
            let prefs = json!({"backgroundMaterial": choice});
            assert_eq!(Material::from_preferences(&prefs, true), choice);
            let fallback = if choice == Material::LiquidGlass {
                Material::Frosted
            } else {
                choice
            };
            assert_eq!(Material::from_preferences(&prefs, false), fallback);
        }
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
