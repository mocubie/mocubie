//! The GPUI driver targets a window, even when it isn't the system key window.
//! Inspect AppKit's installed menu objects, then use that GPUI window's
//! validation and dispatch paths. Never click or take over the system menu bar.
use gpui_kit::{App, OwnedMenuItem};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu};
use objc2_foundation::{MainThreadMarker, NSString};

fn check_bar(chinese: bool, window_title: &str) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let bar = app.mainMenu().unwrap();
    let titles = if chinese {
        ["文件", "编辑", "显示", "运行", "窗口", "帮助"]
    } else {
        ["File", "Edit", "View", "Run", "Window", "Help"]
    };
    let menus = titles.map(|title| {
        bar.itemWithTitle(&NSString::from_str(title))
            .unwrap_or_else(|| panic!("Missing {title} menu"))
            .submenu()
            .unwrap()
    });
    assert_eq!(app.windowsMenu().as_ref(), Some(&menus[4]));
    assert!(
        menus[4]
            .itemWithTitle(&NSString::from_str("Mocubie"))
            .is_some()
    );
    assert!(
        menus[4]
            .itemWithTitle(&NSString::from_str(window_title))
            .is_some()
    );
    assert_eq!(app.helpMenu().as_ref(), Some(&menus[5]));
    let services = if chinese { "服务" } else { "Services" };
    let first = bar.itemAtIndex(0).unwrap().submenu().unwrap();
    for title in if chinese {
        ["将“mocubie”命令安装到 PATH…", "从 PATH 移除“mocubie”命令…"]
    } else {
        ["Install “mocubie” in PATH…", "Remove “mocubie” from PATH…"]
    } {
        assert!(first.itemWithTitle(&NSString::from_str(title)).is_some());
    }
    let services = first
        .itemWithTitle(&NSString::from_str(services))
        .unwrap()
        .submenu()
        .unwrap();
    assert_eq!(app.servicesMenu().as_ref(), Some(&services));
    let shortcut = |menu: &NSMenu, en: &str, zh: &str, key: &str| {
        let name = if chinese { zh } else { en };
        let item = menu.itemWithTitle(&NSString::from_str(name)).unwrap();
        assert_eq!(item.keyEquivalent().to_string(), key, "{name}");
        assert_eq!(
            item.keyEquivalentModifierMask(),
            NSEventModifierFlags::Command,
            "{name}"
        );
    };
    shortcut(&menus[0], "Reload manifest", "重新加载清单", "r");
    shortcut(&menus[0], "Close Window", "关闭窗口", "w");
    shortcut(&menus[2], "Search apps", "搜索应用", "k");
    shortcut(&menus[2], "Toggle Console", "切换控制台", "j");
    shortcut(&menus[3], "Run", "运行", "\r");
    shortcut(&menus[4], "Task center", "任务中心", "y");
}

pub(super) fn install(cx: &mut App) {
    // GPUI Kit accepts named keys. Reserve synthetic names only in this
    // isolated host for menu items that have no keyboard shortcut.
    cx.intercept_keystrokes(|event, w, cx| {
        let Some((op, name)) = event.keystroke.key.split_once(':') else {
            return;
        };
        if !matches!(op, "bar" | "menu" | "enabled" | "disabled") {
            return;
        }
        cx.stop_propagation();
        if op == "bar" {
            check_bar(name == "zh", &w.window_title());
            return;
        }
        let action = cx
            .get_menus()
            .unwrap()
            .into_iter()
            .flat_map(|menu| menu.items)
            .find_map(|item| match item {
                OwnedMenuItem::Action { action, .. }
                    if action
                        .name()
                        .rsplit("::")
                        .next()?
                        .eq_ignore_ascii_case(name) =>
                {
                    Some(action)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing menu action {name}"));
        assert_eq!(
            w.is_action_available(action.as_ref(), cx),
            op != "disabled",
            "{name}"
        );
        if op == "menu" {
            w.dispatch_action(action, cx);
        }
    })
    .detach();
}
