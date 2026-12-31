//! Remember normal window sizes in logical pixels, independently of titles and files.
use super::*;

const KEY: &str = "windowSizes";
const MINIMUM: Size<Pixels> = size(px(560.), px(440.));

#[derive(Clone, Copy)]
pub(super) struct Role {
    key: &'static str,
    default: Size<Pixels>,
}

pub(super) const LIBRARY: Role = Role::new("library", 960., 784.);
pub(super) const APP: Role = Role::new("app", 930., 680.);
pub(super) const PACKAGE_SETTINGS: Role = Role::new("packageSettings", 930., 680.);
pub(super) const TASKS: Role = Role::new("tasks", 835., 615.);
pub(super) const DOCUMENT: Role = Role::new("document", 780., 610.);
pub(super) const HELP: Role = Role::new("help", 920., 666.);

struct Sizes {
    store: Store,
    values: HashMap<String, Size<Pixels>>,
    dirty: bool,
}

impl Global for Sizes {}

impl Sizes {
    fn new(store: &Store, preferences: &Value) -> Self {
        let values = preferences[KEY]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| {
                let size = serde_json::from_value(value.clone()).ok()?;
                valid(size).then(|| (key.clone(), size))
            })
            .collect();
        Self {
            store: store.clone(),
            values,
            dirty: false,
        }
    }

    fn initial(&self, role: Role, area: Option<Size<Pixels>>) -> Size<Pixels> {
        let saved = self.values.get(role.key).copied();
        let mut desired = saved.unwrap_or(role.default);
        if let Some(area) = area {
            // Keep the default margin on first open, but honor a larger user size if it fits.
            let margin = if saved.is_some() { px(0.) } else { px(32.) };
            desired.width = desired.width.min(area.width - margin);
            desired.height = desired.height.min(area.height - margin);
        }
        desired.max(&MINIMUM)
    }

    fn observe(&mut self, role: Role, last: &mut Size<Pixels>, bounds: WindowBounds) {
        // GPUI also reports moves. An older window moving must not overwrite a
        // more recent resize of another window of the same role.
        if let WindowBounds::Windowed(bounds) = bounds
            && bounds.size != *last
            && valid(bounds.size)
        {
            *last = bounds.size;
            self.values.insert(role.key.into(), bounds.size);
            self.dirty = true;
        }
    }

    fn flush(&mut self) {
        if self.dirty && self.store.set_preference(KEY, json!(self.values)).is_ok() {
            self.dirty = false;
        }
    }
}

fn valid(size: Size<Pixels>) -> bool {
    size.width >= MINIMUM.width
        && size.height >= MINIMUM.height
        && f32::from(size.width).is_finite()
        && f32::from(size.height).is_finite()
}

pub(super) fn restore(store: &Store, prefs: &Value, cx: &mut App) {
    cx.set_global(Sizes::new(store, prefs));
}

pub(super) fn flush(cx: &mut App) {
    cx.global_mut::<Sizes>().flush();
}

impl Role {
    const fn new(key: &'static str, width: f32, height: f32) -> Self {
        Self {
            key,
            default: size(px(width), px(height)),
        }
    }

    pub(super) fn open<V: Render>(
        self,
        title: &str,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Task<anyhow::Result<(AnyWindowHandle, Entity<V>)>> {
        let area = cx.primary_display().map(|d| d.visible_bounds().size);
        let initial = cx.global::<Sizes>().initial(self, area);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, initial, cx)),
            window_min_size: Some(MINIMUM),
            titlebar: Some(TitlebarOptions {
                title: Some(title.to_owned().into()),
                // The kit's default traffic lights assume its shorter, 34pt title bar.
                #[cfg(target_os = "macos")]
                traffic_light_position: Some(point(px(12.), (ui::HEADER_HEIGHT - px(14.)) / 2.)),
                ..TitleBar::title_bar_options()
            }),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            sync_system_theme(window, cx);
            window.observe_window_appearance(sync_system_theme).detach();
            let view = build(window, cx);
            let mut last = window.window_bounds().get_bounds().size;
            view.update(cx, |_, cx| {
                cx.observe_window_bounds(window, move |_, window, cx| {
                    cx.global_mut::<Sizes>()
                        .observe(self, &mut last, window.window_bounds());
                })
                .detach();
            });
            view
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{APP, LIBRARY, PACKAGE_SETTINGS, Sizes, TASKS};
    use gpui_kit::{Bounds, Pixels, Point, Size, WindowBounds, px, size};
    use mocubie_core::Store;
    use serde_json::json;

    fn store() -> Store {
        Store::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string())).unwrap()
    }

    fn normal(dimensions: Size<Pixels>) -> WindowBounds {
        WindowBounds::Windowed(Bounds::new(Point::default(), dimensions))
    }

    #[test]
    fn restores_logical_sizes_by_role_and_preserves_other_preferences() {
        let store = store();
        let mut sizes = Sizes::new(&store, &json!({}));
        let mut last = sizes.initial(LIBRARY, None);
        let resized = size(px(791.5), px(622.25));
        sizes.observe(LIBRARY, &mut last, normal(resized));
        assert_eq!(sizes.initial(LIBRARY, None), resized);
        assert_eq!(store.preferences().unwrap(), json!({}));
        store.set_preference("dark", json!(true)).unwrap();
        sizes.flush();
        let prefs = store.preferences().unwrap();
        assert_eq!(prefs["dark"], true);
        let restored = Sizes::new(&store, &prefs);
        assert_eq!(restored.initial(LIBRARY, None), resized);
        assert_eq!(restored.initial(APP, None), APP.default);
        std::fs::remove_dir_all(&store.root).unwrap();
    }

    #[test]
    fn ignores_moves_invalid_sizes_and_temporary_window_states() {
        let mut sizes = Sizes::new(&store(), &json!({}));
        let mut first = APP.default;
        let mut second = APP.default;
        let resized = size(px(1032.), px(650.));
        sizes.observe(APP, &mut first, normal(resized));
        sizes.observe(APP, &mut second, normal(APP.default));
        sizes.observe(APP, &mut first, normal(Size::default()));
        sizes.observe(APP, &mut first, normal(size(px(f32::INFINITY), px(640.))));
        let screen = normal(size(px(1920.), px(1080.))).get_bounds();
        sizes.observe(APP, &mut first, WindowBounds::Maximized(screen));
        sizes.observe(APP, &mut first, WindowBounds::Fullscreen(screen));
        assert_eq!(sizes.initial(APP, None), resized);
        assert_eq!(
            sizes.initial(PACKAGE_SETTINGS, None),
            PACKAGE_SETTINGS.default
        );
    }

    #[test]
    fn smaller_display_and_bad_preferences_do_not_destroy_valid_sizes() {
        let prefs = json!({"windowSizes": {
            "library": {"width": 1590, "height": 915},
            "tasks": {"width": "x"},
            "app": {"width": 200, "height": 120}
        }});
        let sizes = Sizes::new(&store(), &prefs);
        let area = size(px(1280.), px(800.));
        assert_eq!(sizes.initial(LIBRARY, Some(area)), area);
        assert_eq!(sizes.initial(LIBRARY, None), size(px(1590.), px(915.)));
        assert_eq!(sizes.initial(TASKS, None), TASKS.default);
        assert_eq!(sizes.initial(APP, None), APP.default);
        assert!(!sizes.dirty);
    }
}
