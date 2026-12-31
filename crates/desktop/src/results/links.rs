//! File and folder links share the same actions in output rows and table cells.
use super::*;
use component::menu::PopupMenu;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClickAction {
    Open,
    Reveal,
}

impl ClickAction {
    fn for_output(spec: &Value) -> Option<Self> {
        if !is_path(spec) {
            None
        } else if spec["clickAction"] == "open" {
            Some(Self::Open)
        } else {
            Some(Self::Reveal)
        }
    }

    pub(super) fn for_column(spec: &Value) -> Option<Self> {
        Self::for_output(spec).filter(|_| spec["multiple"] != true)
    }
}

// A tooltip scheduled just before a right-click can otherwise cover the menu.
pub(super) type MenuFocus = Rc<RefCell<Option<FocusHandle>>>;

#[derive(Clone)]
pub(super) struct PathLink {
    path: Arc<Path>,
    action: ClickAction,
}

impl PathLink {
    pub(super) fn new(value: &str, action: ClickAction) -> Option<Self> {
        let path = Path::new(value);
        path.is_absolute().then(|| Self {
            path: path.into(),
            action,
        })
    }

    pub(super) fn for_output(value: &Value, spec: &Value) -> Option<Self> {
        Self::new(value.as_str()?, ClickAction::for_output(spec)?)
    }

    pub(super) fn activate(&self, action: ClickAction, cx: &mut App) {
        match action {
            ClickAction::Reveal if self.path.parent().is_some() => cx.reveal_path(&self.path),
            // A drive or share root has no parent in which to select it.
            ClickAction::Open | ClickAction::Reveal => cx.open_with_system(&self.path),
        }
    }

    fn menu(&self, mut menu: PopupMenu) -> PopupMenu {
        let reveal = if cfg!(windows) {
            t("Show in File Explorer")
        } else if cfg!(target_os = "macos") {
            t("Show in Finder")
        } else {
            t("Show in folder")
        };
        for (action, label, icon) in [
            (ClickAction::Open, t("Open"), Glyph::ExternalLink),
            (ClickAction::Reveal, reveal, Glyph::FolderOpen),
        ] {
            let link = self.clone();
            menu = menu.item(
                PopupMenuItem::new(label)
                    .icon(icon)
                    .on_click(move |_, _, cx| link.activate(action, cx)),
            );
        }
        let path = self.path.clone();
        menu.separator().item(
            PopupMenuItem::new(t("Copy full path"))
                .icon(Glyph::Copy)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()))
                }),
        )
    }

    pub(super) fn render(
        &self,
        id: String,
        menu_focus: &MenuFocus,
        w: &Window,
        cx: &App,
    ) -> impl IntoElement + Styled + use<> {
        let name = self
            .path
            .file_name()
            .unwrap_or_else(|| self.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let link_name = name.clone();
        let label = if menu_focus
            .borrow()
            .as_ref()
            .is_some_and(|f| f.is_focused(w))
        {
            note(name, cx).id("name").truncate()
        } else {
            ui::one_line("name", name, self.path.display().to_string(), cx)
        };
        // Capture the displayed target even if a stream or sort moves the row.
        let primary = self.clone();
        let target = self.clone();
        let focus = menu_focus.clone();
        div()
            .id(id)
            .test_support()
            .role(Role::Link)
            .aria_label(link_name)
            .min_w_0()
            .max_w_full()
            .cursor_pointer()
            .child(
                label
                    .max_w_full()
                    .text_ellipsis_middle()
                    .text_color(emphasis(cx))
                    .text_size(px(14.))
                    .hover(|s| s.underline()),
            )
            .on_click(move |e, _, cx| {
                if e.click_count() == 1 && !e.modifiers().shift && !shortcut(&e.modifiers()) {
                    primary.activate(primary.action, cx);
                }
            })
            .context_menu(move |menu, _, cx| {
                *focus.borrow_mut() = Some(menu.focus_handle(cx));
                target.menu(menu)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{ClickAction, PathLink};
    use serde_json::{Value, json};

    #[test]
    fn output_links_reveal_by_default_and_open_when_requested() {
        let file = std::env::current_exe().unwrap();
        let folder = file.parent().unwrap();
        for (kind, path) in [
            (json!("file"), file.as_path()),
            (json!("directory"), folder),
            (json!(["file", "directory"]), file.as_path()),
            (json!(["file", "directory"]), folder),
        ] {
            for multiple in [false, true] {
                let mut spec = json!({"type":kind,"multiple":multiple});
                let link = PathLink::for_output(&json!(path), &spec).unwrap();
                assert_eq!(link.action, ClickAction::Reveal);
                assert_eq!(link.path.as_ref(), path);
                spec["clickAction"] = json!("open");
                let opened = PathLink::for_output(&json!(path), &spec).unwrap();
                assert_eq!(opened.action, ClickAction::Open);
            }
        }
    }

    #[test]
    fn only_absolute_path_outputs_create_links_including_drive_roots() {
        let dir = std::env::current_dir().unwrap();
        let root = dir.ancestors().last().unwrap();
        let spec = json!({"type":"directory","clickAction":"reveal"});
        let link = PathLink::for_output(&json!(root), &spec).unwrap();
        assert_eq!(link.path.as_ref(), root);
        assert_eq!(link.action, ClickAction::Reveal);
        assert!(PathLink::for_output(&json!("relative"), &spec).is_none());
        assert!(PathLink::for_output(&Value::Null, &spec).is_none());
        assert!(PathLink::for_output(&json!(dir), &json!({"type":"string"})).is_none());
    }
}
