//! AppKit delivers menu commands through GPUI's action dispatch. Closing a
//! window from the menu must run the same checks as its native close button.
use super::*;
use component::input;
use library::LibraryPage;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSMenu};
use objc2_foundation::NSString;

mod cli;

actions!(
    mocubie,
    [
        ShowAbout,
        ShowLibrary,
        ShowPackages,
        SearchApps,
        AddPackage,
        LoadDevelopment,
        ReloadManifest,
        ShowTasks,
        ToggleConsole,
        RunApp,
        CancelTask,
        ParameterPresets,
        PackageSettings,
        AppHelp,
        ShowSettings,
        InstallCommand,
        RemoveCommand,
        ShowGuide,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        CloseWindow,
        Quit
    ]
);

pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", ShowSettings, None),
        KeyBinding::new("cmd-1", ShowLibrary, None),
        KeyBinding::new("cmd-2", ShowPackages, None),
        KeyBinding::new("cmd-k", SearchApps, None),
        KeyBinding::new("cmd-r", ReloadManifest, None),
        KeyBinding::new("cmd-y", ShowTasks, None),
        KeyBinding::new("cmd-j", ToggleConsole, None),
        KeyBinding::new("cmd-enter", RunApp, None),
        KeyBinding::new("f1", AppHelp, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.on_action(|_: &Hide, cx| cx.hide())
        .on_action(|_: &HideOthers, cx| cx.hide_other_apps())
        .on_action(|_: &ShowAll, cx| cx.unhide_other_apps())
        .on_action(|_: &ShowGuide, cx| cx.defer(help::user_guide))
        .on_action(|_: &ShowAbout, cx| navigate(LibraryPage::About, cx))
        .on_action(|_: &ShowLibrary, cx| navigate(LibraryPage::Home, cx))
        .on_action(|_: &ShowPackages, cx| navigate(LibraryPage::Packages, cx))
        .on_action(|_: &ShowSettings, cx| navigate(LibraryPage::Settings, cx))
        // The application menu is still available when every window is minimized.
        .on_action(|_: &Quit, cx| {
            cx.defer(|cx| {
                if let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) {
                    let _ = window.update(cx, |_, w, cx| {
                        w.activate_window();
                        request_quit(w, cx);
                    });
                } else if running(cx).is_empty() {
                    quit_if_idle(cx);
                } else {
                    reopen(cx);
                }
            });
        });
}

pub(super) fn menus(cx: &mut App) {
    let app =
        NSApplication::sharedApplication(MainThreadMarker::new().expect("AppKit main thread"));
    let services = take_services_menu(&app);
    cx.set_menus([
        Menu::new("Mocubie").items([
            MenuItem::action(t("About Mocubie"), ShowAbout),
            MenuItem::separator(),
            MenuItem::action(t("Settings…"), ShowSettings),
            MenuItem::separator(),
            MenuItem::action(t("Install “mocubie” in PATH…"), InstallCommand),
            MenuItem::action(t("Remove “mocubie” from PATH…"), RemoveCommand),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new(t("Services"))),
            MenuItem::separator(),
            MenuItem::action(t("Hide Mocubie"), Hide),
            MenuItem::action(t("Hide Others"), HideOthers),
            MenuItem::action(t("Show All"), ShowAll),
            MenuItem::separator(),
            MenuItem::action(t("Quit Mocubie"), Quit),
        ]),
        Menu::new(t("File")).items([
            MenuItem::action(t("Add package…"), AddPackage),
            MenuItem::action(t("Load development folder…"), LoadDevelopment),
            MenuItem::action(t("Reload manifest"), ReloadManifest),
            MenuItem::separator(),
            MenuItem::action(t("Close Window"), CloseWindow),
        ]),
        Menu::new(t("Edit")).items([
            MenuItem::os_action(t("Undo"), input::Undo, OsAction::Undo),
            MenuItem::os_action(t("Redo"), input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(t("Cut"), input::Cut, OsAction::Cut),
            MenuItem::os_action(t("Copy"), input::Copy, OsAction::Copy),
            MenuItem::os_action(t("Paste"), input::Paste, OsAction::Paste),
            MenuItem::os_action(t("Select all"), input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(t("View")).items([
            MenuItem::action(t("Library"), ShowLibrary),
            MenuItem::action(t("Manage packages"), ShowPackages),
            MenuItem::action(t("Search apps"), SearchApps),
            MenuItem::separator(),
            MenuItem::action(t("Toggle Console"), ToggleConsole),
        ]),
        Menu::new(t("Run")).items([
            MenuItem::action(t("Run"), RunApp),
            MenuItem::action(t("Cancel task"), CancelTask),
            MenuItem::separator(),
            MenuItem::action(t("Parameter presets"), ParameterPresets),
            MenuItem::action(t("Package settings"), PackageSettings),
        ]),
        Menu::new(t("Window")).items([
            MenuItem::action(t("Minimize"), Minimize),
            MenuItem::action(t("Zoom"), Zoom),
            MenuItem::separator(),
            MenuItem::action(t("Task center"), ShowTasks),
        ]),
        Menu::new(t("Help")).items([
            MenuItem::action(t("User guide"), ShowGuide),
            MenuItem::action(t("Current App Help"), AppHelp),
        ]),
    ]);
    connect_system_menus(&app, services);
}

fn submenu(menu: &NSMenu, name: &str) -> Option<Retained<NSMenu>> {
    menu.itemWithTitle(&NSString::from_str(t(name)))?.submenu()
}

// AppKit keeps the first Services menu. Move it to the translated bar
// instead of creating a second, empty menu on a language change.
fn take_services_menu(app: &NSApplication) -> Option<Retained<NSMenu>> {
    let services = app.servicesMenu()?;
    let old = app.mainMenu()?.itemAtIndex(0)?.submenu()?;
    let index = old.indexOfItemWithSubmenu(Some(&services));
    if index < 0 {
        return None;
    }
    old.itemAtIndex(index)?.setSubmenu(None);
    Some(services)
}

fn connect_system_menus(app: &NSApplication, services: Option<Retained<NSMenu>>) {
    let Some(main) = app.mainMenu() else { return };
    // GPUI recognizes only the English title "Window". Register the actual
    // submenus after each language change so AppKit owns the window list,
    // Help search and Services in either language.
    if let Some(windows) = submenu(&main, "Window")
        && app.windowsMenu().as_ref() != Some(&windows)
    {
        app.setWindowsMenu(Some(&windows));
    }
    if let Some(help) = submenu(&main, "Help") {
        app.setHelpMenu(Some(&help));
    }
    if let Some(item) = main
        .itemAtIndex(0)
        .and_then(|item| item.submenu())
        .and_then(|menu| menu.itemWithTitle(&NSString::from_str(t("Services"))))
    {
        if let Some(services) = services {
            item.setSubmenu(Some(&services));
        } else {
            app.setServicesMenu(item.submenu().as_deref());
        }
    }
    // GPUI 0.3 passes the literal "enter" to AppKit for this key.
    if let Some(run) =
        submenu(&main, "Run").and_then(|menu| menu.itemWithTitle(&NSString::from_str(t("Run"))))
    {
        run.setKeyEquivalent(&NSString::from_str("\r"));
    }
}

pub(super) fn window_actions(shell: Div, cx: &App) -> Div {
    shell
        .when(cli::available(cx), |shell| {
            shell
                .on_action(|_: &InstallCommand, w, cx| cli::request(cli::Change::Install, w, cx))
                .on_action(|_: &RemoveCommand, w, cx| cli::request(cli::Change::Remove, w, cx))
        })
        .on_action(|_: &Minimize, w, _| w.minimize_window())
        .on_action(|_: &Zoom, w, _| w.zoom_window())
        .on_action(|_: &ShowTasks, w, cx| {
            if !w.has_active_dialog(cx) {
                cx.defer(schedule::open_tasks);
            }
        })
        .on_action(|_: &CloseWindow, w, cx| {
            let desktop = cx.global::<Desktop>();
            let window = Some(w.window_handle());
            let can_close = if desktop.library_window == window {
                can_close_library(w, cx)
            } else if let Some(form) = desktop
                .sessions
                .iter()
                .find(|view| view.upgrade().is_some_and(|v| v.read(cx).window == window))
                .cloned()
            {
                form::should_close(&form, w, cx)
            } else {
                !w.has_active_dialog(cx)
            };
            if can_close {
                w.remove_window();
            }
        })
}

pub(super) fn reopen(cx: &mut App) {
    library(None, cx);
}

fn navigate(page: LibraryPage, cx: &mut App) {
    cx.defer(move |cx| library(Some(page), cx));
}

fn activate(window: AnyWindowHandle, page: Option<LibraryPage>, cx: &mut App) {
    let _ = window.update(cx, |_, w, cx| {
        w.activate_window();
        if let Some(page) = page
            && !w.has_active_dialog(cx)
            && let Some(view) = cx.global::<Desktop>().library.clone()
        {
            let _ = view.update(cx, |s, cx| s.show_page(page, w, cx));
        }
    });
}

fn library(page: Option<LibraryPage>, cx: &mut App) {
    let Some(desktop) = cx.try_global::<Desktop>() else {
        return;
    };
    if desktop.opening || desktop.maintenance || desktop.quitting {
        return;
    }
    if let Some(window) = desktop.library_window {
        activate(window, page, cx);
        return;
    }
    // The last library window may have closed during a task. Resolve its
    // current storage location before opening another one.
    let store = match Store::discover() {
        Ok(store) => store,
        Err(error) => {
            mocubie_core::diagnostics::host_error("cannot reopen library", &error);
            return;
        }
    };
    cx.global_mut::<Desktop>().opening = true;
    let opening = show(store, None, cx);
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| {
            cx.global_mut::<Desktop>().opening = false;
            if result.is_ok()
                && page.is_some()
                && let Some(window) = cx.global::<Desktop>().library_window
            {
                activate(window, page, cx);
            }
            quit_if_idle(cx);
        });
        result
    })
    .detach_and_log_err(cx);
}
