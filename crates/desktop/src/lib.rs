//! GPUI desktop shell. All package operations go through the same Core as the CLI.
use gpui_kit::{
    assets::IconName as Glyph,
    component::{
        self, ActiveTheme, Disableable, Icon, IndexPath, Sizable, Theme, ThemeMode, TitleBar,
        WindowExt,
        button::{Button, ButtonVariants},
        combobox::{Combobox, ComboboxEvent, ComboboxState},
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        scroll::ScrollableElement,
        searchable_list::{SearchableListItem, SearchableVec},
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use mocubie_core::{Package, Store};
use mocubie_manifest as manifest;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(any(windows, target_os = "macos"))]
mod backdrop;
mod dialog;
mod document;
mod form;
#[cfg(target_os = "macos")]
mod glass;
mod help;
mod instance;
mod library;
#[cfg(target_os = "macos")]
mod macos;
mod panels;
mod results;
mod schedule;
mod sizing;
mod ui;
use ui::{
    action_button, apply_palette, badge, depth, emphasis, input_field, motion, section, surface,
    tab, tint, title_bar,
};

use form::Form;
use instance::IntentKind;
use library::Library;
use panels::Tasks;

type Target = (Package, String, Value);

/// Synthetic result for the isolated GPUI test host. No app code runs.
#[cfg(feature = "gui-test")]
pub static GUI_TEST_RESULT: std::sync::OnceLock<Value> = std::sync::OnceLock::new();

/// The isolated driver can inspect the installed menus through GPUI.
#[cfg(all(feature = "gui-test", target_os = "macos"))]
pub static GUI_TEST_MENUS: std::sync::OnceLock<fn(&mut App)> = std::sync::OnceLock::new();

/// The native glass case needs an OS that can present the requested effect.
#[cfg(all(feature = "gui-test", target_os = "macos"))]
pub fn gui_test_glass_available() -> bool {
    glass::supported() && !glass::reduce_transparency()
}

#[derive(Default)]
struct Desktop {
    locale: String,
    completion_notices: bool,
    appearance: ui::Appearance,
    recovered: usize,
    library: Option<WeakEntity<Library>>,
    library_window: Option<AnyWindowHandle>,
    opening: bool,
    maintenance: bool,
    #[cfg(target_os = "macos")]
    cli_pending: bool,
    sessions: Vec<WeakEntity<Form>>,
    external: Option<Vec<mocubie_core::ExternalRun>>,
    open_tasks: Option<smol::channel::Sender<Store>>,
    tasks: Option<(AnyWindowHandle, WeakEntity<Tasks>)>,
    // None identifies the embedded manual. Package keys remain independent.
    guides: HashMap<Option<String>, help::WindowSlot>,
    quitting: bool,
}

impl Global for Desktop {}

fn running(cx: &App) -> Vec<Entity<Form>> {
    cx.global::<Desktop>()
        .sessions
        .iter()
        .filter_map(WeakEntity::upgrade)
        .filter(|s| s.read(cx).busy())
        .collect()
}

fn library_busy(cx: &App) -> bool {
    let desktop = cx.global::<Desktop>();
    #[cfg(target_os = "macos")]
    if desktop.cli_pending {
        return true;
    }
    desktop
        .library
        .as_ref()
        .and_then(WeakEntity::upgrade)
        .is_some_and(|library| library.read(cx).busy())
        || desktop
            .sessions
            .iter()
            .filter_map(WeakEntity::upgrade)
            .any(|view| view.read(cx).installing.is_some())
}

fn can_close_library(w: &mut Window, cx: &mut App) -> bool {
    !w.has_active_dialog(cx) && !library_busy(cx) && !cx.global::<Desktop>().maintenance
}

fn quit_if_idle(cx: &mut App) {
    if !cx.global::<Desktop>().maintenance
        && !cx.global::<Desktop>().opening
        && !library_busy(cx)
        && (cx.global::<Desktop>().quitting || cx.windows().is_empty())
        && running(cx).is_empty()
    {
        cx.quit();
    }
}

fn request_quit(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) || cx.global::<Desktop>().maintenance || library_busy(cx) {
        return;
    }
    let active = running(cx);
    let drafts: Vec<_> = cx
        .global::<Desktop>()
        .sessions
        .iter()
        .filter_map(WeakEntity::upgrade)
        .filter(|v| v.read(cx).settings_dirty(cx))
        .map(|v| v.read(cx).title.clone())
        .collect();
    if active.is_empty() && drafts.is_empty() {
        cx.quit();
        return;
    }
    if cx.global::<Desktop>().quitting {
        return;
    }
    let dirty = !drafts.is_empty();
    let details = active
        .iter()
        .map(|f| f.read(cx).title.clone())
        .chain(drafts)
        .collect::<Vec<_>>()
        .join("\n");
    let choice = dialog::prompt(
        t(match (dirty, active.is_empty()) {
            (true, true) => "Discard unsaved settings and quit?",
            (true, false) => "Stop tasks, discard settings and quit?",
            _ => "Stop active tasks and quit?",
        }),
        &details,
    )
    .confirm(
        window,
        cx,
        t(if active.is_empty() {
            "Discard and quit"
        } else {
            "Stop and quit"
        }),
        dialog::Danger,
    );
    cx.spawn(async move |cx| {
        if choice.await {
            cx.update(|cx| {
                if cx.global::<Desktop>().maintenance || library_busy(cx) {
                    return;
                }
                cx.global_mut::<Desktop>().quitting = true;
                for view in running(cx) {
                    if let Some(cancel) = &view.read(cx).cancel {
                        cancel.store(true, Ordering::Release)
                    }
                }
                cx.refresh_windows();
                quit_if_idle(cx);
            });
        }
    })
    .detach();
}

fn can_open(kind: IntentKind<'_>, cx: &App) -> bool {
    let desktop = cx.global::<Desktop>();
    !desktop.quitting
        && !desktop.maintenance
        && desktop
            .library
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .is_none_or(|view| {
                let s = view.read(cx);
                kind.allowed(s.busy(), s.changing_package.as_deref())
            })
}

fn show(store: Store, target: Option<Target>, cx: &mut App) -> Task<anyhow::Result<()>> {
    mocubie_core::diagnostics::host(
        "info",
        match &target {
            Some((_, app, _)) if app.is_empty() => "window develop",
            Some(_) => "window application",
            None => "window library",
        },
    );
    let desktop = cx.global::<Desktop>();
    let kind = match &target {
        None => IntentKind::Library,
        Some((_, app, _)) if app.is_empty() => IntentKind::Develop,
        Some((pkg, _, _)) => IntentKind::App(pkg.id()),
    };
    if !can_open(kind, cx) {
        return Task::ready(Err(anyhow::anyhow!("Desktop busy")));
    }
    let opening = match target {
        Some((pkg, app, request)) if !app.is_empty() => {
            let fresh = ["inputs", "params"].iter().any(|section| {
                request[*section]
                    .as_object()
                    .is_some_and(|fields| !fields.is_empty())
            });
            form::display(store, pkg, app, request, fresh, cx)
        }
        other => {
            let dev = other.map(|t| t.0);
            if let Some(window) = desktop.library_window
                && let Some(library) = desktop.library.as_ref().and_then(WeakEntity::upgrade)
                && window.update(cx, |_, w, _| w.activate_window()).is_ok()
            {
                if !library.read(cx).busy() {
                    library.update(cx, |s, cx| s.activate(store, dev, cx));
                }
                Task::ready(Ok(()))
            } else {
                // Keep Settings reachable when a configured drive is offline.
                let packages = store.library_packages();
                let opening = sizing::LIBRARY.open("Mocubie", cx, move |window, cx| {
                    let library = cx.new(|cx| Library::new(store, packages, dev, window, cx));
                    window.on_window_should_close(cx, can_close_library);
                    let desktop = cx.global_mut::<Desktop>();
                    desktop.library = Some(library.downgrade());
                    desktop.library_window = Some(window.window_handle());
                    library
                });
                cx.spawn(async move |_| opening.await.map(|_| ()))
            }
        }
    };
    cx.activate(true);
    opening
}

pub fn launch(store: Store, mut target: Option<Target>) -> anyhow::Result<()> {
    let Some(inbox) = instance::enter(&store, &mut target)? else {
        mocubie_core::diagnostics::host("info", "forwarded to existing desktop");
        return Ok(());
    };
    // Keep Settings reachable when a configured drive is offline.
    let preferences = store.preferences().unwrap_or_default();
    let recovered = store.recover_interrupted().unwrap_or_else(|e| {
        mocubie_core::diagnostics::host_error("recovery failed", &e);
        0
    });
    mocubie_core::diagnostics::host("info", format!("desktop startup interrupted={recovered}"));
    let failure = std::rc::Rc::new(std::cell::RefCell::new(None));
    let launch_error = failure.clone();
    let application = gpui_kit::application();
    #[cfg(target_os = "macos")]
    application.on_reopen(macos::reopen);
    application
        .with_assets(assets::AllAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            #[cfg(any(windows, target_os = "macos"))]
            backdrop::init(cx);
            sizing::restore(&store, &preferences, cx);
            cx.set_global(Desktop {
                completion_notices: preferences["completionNotices"] != false,
                appearance: ui::Appearance::read(&preferences),
                recovered,
                ..Desktop::default()
            });
            #[cfg(target_os = "macos")]
            macos::init(cx);
            set_language(&mocubie_core::requested_locale(&preferences), cx);
            #[cfg(all(feature = "gui-test", target_os = "macos"))]
            if let Some(install) = GUI_TEST_MENUS.get() {
                install(cx);
            }
            set_theme(cx.window_appearance(), cx);
            cx.on_app_quit(|cx| {
                sizing::flush(cx);
                mocubie_core::diagnostics::host("info", "desktop shutdown");
                mocubie_core::diagnostics::shutdown();
                async {}
            })
            .detach();
            cx.on_window_closed(|cx, id| {
                mocubie_core::diagnostics::host("debug", format!("window closed {id:?}"));
                sizing::flush(cx);
                help::closed(id, cx);
                let desktop = cx.global_mut::<Desktop>();
                if desktop.library_window.is_some_and(|w| w.window_id() == id) {
                    desktop.library_window = None;
                    desktop.library = None;
                }
                let sessions = cx.global::<Desktop>().sessions.clone();
                for s in sessions.iter().filter_map(WeakEntity::upgrade) {
                    if s.read(cx).window.is_some_and(|w| w.window_id() == id) {
                        s.update(cx, |s, _| s.window = None);
                    }
                }
                cx.global_mut::<Desktop>()
                    .sessions
                    .retain(|s| s.upgrade().is_some());
                let desktop = cx.global::<Desktop>();
                if !desktop.quitting
                    && cx.windows().is_empty()
                    && !desktop
                        .tasks
                        .as_ref()
                        .is_some_and(|(w, _)| w.window_id() == id)
                    && let Some(active) = running(cx).first()
                {
                    panels::tasks(active.read(cx).store.clone(), false, cx);
                }
                cx.refresh_windows();
                quit_if_idle(cx);
            })
            .detach();
            schedule::watch_queue(store.clone(), cx);
            let first = show(store, target, cx);
            cx.spawn(async move |cx| {
                // GPUI creates windows asynchronously. Wait for the first window
                // before serving a duplicate activation and only acknowledge a
                // forwarded request after the new window is available.
                if let Err(error) = first.await {
                    mocubie_core::diagnostics::host_error("cannot open first window", &error);
                    *launch_error.borrow_mut() = Some(error);
                    cx.update(|cx| cx.quit());
                    return;
                }
                while let Ok(pending) = inbox.recv().await {
                    let ack = pending.acknowledge.clone();
                    let deadline = pending.deadline;
                    if Instant::now() >= deadline || !cx.update(|cx| can_open(pending.kind(), cx)) {
                        let _ = ack.send(false);
                        continue;
                    }
                    cx.update(|cx| cx.global_mut::<Desktop>().opening = true);
                    let accepted = match smol::unblock(move || pending.resolve()).await {
                        Ok((store, target)) if Instant::now() < deadline => {
                            cx.update(|cx| show(store, target, cx)).await.is_ok()
                        }
                        _ => false,
                    };
                    let _ = ack.send(accepted);
                    cx.update(|cx| {
                        cx.global_mut::<Desktop>().opening = false;
                        quit_if_idle(cx);
                    });
                }
            })
            .detach();
        });
    failure.borrow_mut().take().map_or(Ok(()), Err)
}

static ZH: AtomicBool = AtomicBool::new(true);
static TRANSLATIONS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../locales/zh-CN.json")).expect("built-in translation file")
});

fn chinese_ui(locale: &str) -> bool {
    locale
        .split(['-', '_'])
        .next()
        .is_some_and(|tag| tag.eq_ignore_ascii_case("zh"))
}
fn set_language(locale: &str, cx: &mut App) {
    cx.global_mut::<Desktop>().locale = locale.to_owned();
    let chinese = chinese_ui(locale);
    ZH.store(chinese, Ordering::Relaxed);
    component::set_locale(if chinese { "zh-CN" } else { "en" });
    #[cfg(target_os = "macos")]
    macos::menus(cx);
}
fn t(key: &str) -> &str {
    if ZH.load(Ordering::Relaxed) {
        TRANSLATIONS[key].as_str().unwrap_or(key)
    } else {
        key
    }
}
fn display_text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}
fn set_theme(system: WindowAppearance, cx: &mut App) {
    let appearance = cx.global::<Desktop>().appearance;
    let mode = appearance.theme.resolve(system);
    Theme::change(mode, None, cx);
    apply_palette(Theme::global_mut(cx), mode.is_dark(), appearance);
    cx.refresh_windows();
}

fn sync_system_theme(window: &mut Window, cx: &mut App) {
    let system = window.appearance();
    let preference = cx.global::<Desktop>().appearance.theme;
    if preference.resolve(system) != cx.theme().mode {
        set_theme(system, cx);
    }
}

fn shell(cx: &App) -> Div {
    #[cfg(target_os = "macos")]
    let shell = macos::window_actions(v_flex(), cx);
    #[cfg(not(target_os = "macos"))]
    let shell = v_flex().capture_key_down(|event, w, cx| {
        if event.keystroke.key == "q" && shortcut(&event.keystroke.modifiers) {
            cx.stop_propagation();
            request_quit(w, cx);
        }
    });
    shell
        .size_full()
        .overflow_hidden()
        .bg(ui::window_surface(cx))
        .line_height(relative(1.45))
        .text_color(cx.theme().foreground)
        .text_size(ui::BODY_SIZE)
}
fn panel(cx: &App) -> Div {
    v_flex()
        .min_h_0()
        .min_w_0()
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(ui::PANEL_RADIUS)
}
fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .min_w_0()
        .text_size(ui::CAPTION_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(16.))
        .min_w_0()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}
fn icon(g: Glyph) -> Icon {
    Icon::new(g).size(px(16.))
}
fn button(id: impl Into<ElementId>, g: Glyph, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .icon(icon(g))
        .label(label)
        .h(ui::CONTROL_HEIGHT)
        .px(px(12.))
        .rounded(ui::CONTROL_RADIUS)
        .cursor_pointer()
        .active(|d| d.shadow_none())
}
fn brand_icon(side: f32) -> Icon {
    Icon::default()
        .data(include_bytes!("../assets/m.svg"))
        .text_color(rgb(0x10bb8a))
        .size(px(side))
}
fn brand() -> Div {
    h_flex()
        .items_center()
        .gap_2()
        .child(brand_icon(28.))
        .child(heading("Mocubie").text_size(px(17.)))
}
fn has_settings(manifest: &Value) -> bool {
    ["fields", "commands"]
        .iter()
        .any(|key| entries(&manifest["settings"][*key]).next().is_some())
}

fn app_icon(pkg: &Package, app: &Value, title: &str, cx: &App) -> AnyElement {
    sized_icon(pkg, app, title, 34., cx)
}
fn sized_icon(pkg: &Package, app: &Value, title: &str, side: f32, cx: &App) -> AnyElement {
    app_mark(pkg, app, title, side, false, cx)
}
fn app_mark(
    pkg: &Package,
    app: &Value,
    title: &str,
    side: f32,
    muted: bool,
    cx: &App,
) -> AnyElement {
    if let Some(path) = app["icon"]
        .as_str()
        .or_else(|| pkg.manifest["icon"].as_str())
    {
        return img(pkg.root.join(path))
            .size(px(side))
            .grayscale(muted)
            .when(muted, |v| v.opacity(0.6))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }
    let colors = [0x1c9a7f, 0x437bd8, 0xad63ce, 0xce7844, 0x388792, 0xcb6475];
    let ix = title
        .bytes()
        .fold(0usize, |n, b| n.wrapping_add(b as usize))
        % colors.len();
    let color: Hsla = if muted {
        cx.theme().muted_foreground
    } else {
        rgb(colors[ix]).into()
    };
    h_flex()
        .flex_shrink_0()
        .size(px(side))
        .flex_shrink_0()
        .rounded_lg()
        .justify_center()
        .bg(color.opacity(0.18))
        .text_color(if muted {
            cx.theme().muted_foreground
        } else if cx.theme().is_dark() {
            cx.theme().foreground
        } else {
            color
        })
        .font_weight(FontWeight::BOLD)
        .text_size(px(19.))
        .child(title.chars().take(1).collect::<String>())
        .into_any_element()
}
fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => v.to_string(),
    }
}
fn path_picker(directories: bool, multiple: bool) -> PathPromptOptions {
    PathPromptOptions {
        files: !directories,
        directories,
        multiple,
        prompt: None,
    }
}

fn save_directory() -> PathBuf {
    let current = std::env::current_dir().unwrap_or_default();
    // Finder launches an app bundle from /, which is not a writable destination.
    #[cfg(target_os = "macos")]
    if current.parent().is_none() {
        return std::env::home_dir().unwrap_or(current);
    }
    current
}

fn shortcut(mods: &Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        mods.platform
    } else {
        mods.control
    }
}

// macOS reserves ⌘H for Hide.
const HISTORY_KEY: &str = if cfg!(target_os = "macos") { "y" } else { "h" };

fn back_key(key: &Keystroke) -> bool {
    key.key == "escape"
        || (key.modifiers.alt && key.key == "left")
        || (cfg!(target_os = "macos") && key.modifiers.platform && key.key == "[")
}

fn key_hint(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}
fn refresh_on_edit<T, V: 'static>(state: &Entity<T>, cx: &mut Context<V>)
where
    T: EventEmitter<InputEvent> + 'static,
{
    cx.subscribe(state, |_, _, ev: &InputEvent, cx| {
        if matches!(
            ev,
            InputEvent::Change | InputEvent::Focus | InputEvent::Blur
        ) {
            cx.notify()
        }
    })
    .detach();
}

#[cfg(test)]
mod settings_tests {
    use super::has_settings;
    use serde_json::json;

    #[test]
    fn package_controls_require_a_field_or_command() {
        assert!(!has_settings(&json!({})));
        assert!(!has_settings(
            &json!({"settings":{"fields":{}, "commands":{}}})
        ));
        assert!(has_settings(
            &json!({"settings":{"commands":{"download":{}}}})
        ));
        assert!(has_settings(&json!({"settings":{"fields":{"token":{}}}})));
    }
}
