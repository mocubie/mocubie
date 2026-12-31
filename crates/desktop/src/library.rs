use super::*;
use component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use mocubie_core::UnavailablePackage;

mod catalog;
mod development;
mod environment;
mod header;
mod imports;
mod integrity;
mod manage;
mod packages;
mod status;
mod uninstall;
use manage::Activity;

pub(super) const SHOW_DEVELOPMENT_APPS: &str = "showDevelopmentApps";

#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
pub(super) enum LibraryPage {
    Home,
    Packages,
    Settings,
    About,
}

pub struct Library {
    review: Option<manage::Review>,
    preparation: Option<mocubie_core::Preparation>,
    environment_log: Option<status::EnvironmentLog>,
    failures: HashMap<String, (String, Option<manage::Retry>)>,
    revision: u64,
    pub(super) store: Store,
    packages: Vec<Package>,
    unavailable: Vec<UnavailablePackage>,
    environment: HashMap<PathBuf, environment::View>,
    pending: Vec<imports::Pending>,
    selected_pending: Option<String>,
    manager_filter: packages::Filter,
    packages_scroll: ScrollHandle,
    restoring: Vec<development::Restore>,
    pins: Vec<String>,
    hidden: Vec<String>,
    show_development_apps: bool,
    search: Entity<InputState>,
    focus: FocusHandle,
    manage: bool,
    selected: usize,
    preferences: Option<Entity<panels::Settings>>,
    in_settings: bool,
    category: String,
    package_filter: Option<String>,
    sort: catalog::Sort,
    recent: catalog::Recent,
    list: bool,
    cursor: Option<usize>,
    hovered: Option<String>,
    apps_scroll: ScrollHandle,
    error: Option<String>,
    activity: Activity,
    pub(super) changing_package: Option<String>,
}

#[derive(Clone)]
struct Tile {
    package: usize,
    app: String,
    title: String,
    origin: Option<String>,
    id: String,
    pinned: bool,
}

struct DragPin(String);

impl Render for DragPin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(cx).p_2().child(self.0.clone())
    }
}

fn same_package(a: &Package, b: &Package) -> bool {
    if a.development || b.development {
        a.root == b.root && a.development == b.development
    } else {
        a.id() == b.id()
    }
}

pub(super) fn history_changed(cx: &mut App) {
    if let Some(library) = cx.global::<Desktop>().library.clone() {
        let _ = library.update(cx, |s, cx| s.refresh_recent(cx));
    }
}

fn replace_development(packages: &mut [Package], updated: &Package) -> bool {
    if let Some(copy) = packages.iter_mut().find(|p| {
        p.development && updated.development && p.id() == updated.id() && p.root == updated.root
    }) {
        *copy = updated.clone();
        true
    } else {
        false
    }
}

fn category(id: &str) -> &str {
    match id {
        "document" => "documents",
        other => other,
    }
}
fn category_label(id: &str) -> &str {
    match id {
        "media" => t("Media"),
        "documents" => t("Documents"),
        "images" => t("Images"),
        "files" => t("Files"),
        other => other,
    }
}
fn row_of(index: usize, pins: usize, columns: usize) -> usize {
    if index < pins {
        1 + index / columns
    } else {
        1 + usize::from(pins > 0) + pins.div_ceil(columns) + (index - pins) / columns
    }
}

impl Library {
    pub(super) fn components_changed(&mut self, cx: &mut Context<Self>) {
        for view in self.environment.values_mut() {
            view.invalidate();
        }
        cx.notify();
    }

    pub(super) fn reload_storage(&mut self, store: Store, prefs: &Value, cx: &mut Context<Self>) {
        self.review = None;
        self.failures.clear();
        self.environment.clear();
        self.environment_log = None;
        self.pending.clear();
        self.selected_pending = None;
        self.manager_filter = packages::Filter::All;
        self.revision += 1;
        self.store = store;
        self.pins = array(&prefs["pins"]).iter().map(text).collect();
        self.hidden = array(&prefs["hidden"]).iter().map(text).collect();
        self.show_development_apps = prefs[SHOW_DEVELOPMENT_APPS] == true;
        self.packages.clear();
        self.unavailable.clear();
        self.error = match self.store.library_packages() {
            Ok((installed, unavailable)) => {
                self.packages.extend(installed);
                self.unavailable = unavailable;
                None
            }
            Err(e) => Some(format!("{e:#}")),
        };
        self.selected = 0;
        self.restore_imports();
        self.cursor = None;
        self.category.clear();
        self.package_filter = None;
        self.recent = catalog::Recent::default();
        self.refresh_recent(cx);
        self.restore_development(cx);
        cx.notify();
    }
    pub fn new(
        store: Store,
        installed: anyhow::Result<(Vec<Package>, Vec<UnavailablePackage>)>,
        dev: Option<Package>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search apps")));
        cx.subscribe(&search, |s, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                s.reset_selection();
            }
            cx.notify();
        })
        .detach();
        let (packages, unavailable, error) = match installed {
            Ok((packages, unavailable)) => (packages, unavailable, None),
            Err(e) => (vec![], vec![], Some(format!("{e:#}"))),
        };
        let preferences = store.preferences().unwrap_or_default();
        let pins = array(&preferences["pins"]).iter().map(text).collect();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.observe_window_activation(window, |s: &mut Self, window, cx| {
            if window.is_window_active() {
                s.refresh(cx);
            }
        })
        .detach();
        let mut library = Self {
            review: None,
            preparation: None,
            environment_log: None,
            failures: HashMap::new(),
            revision: 0,
            store,
            packages,
            unavailable,
            environment: HashMap::new(),
            pending: Vec::new(),
            selected_pending: None,
            manager_filter: packages::Filter::All,
            packages_scroll: ScrollHandle::new(),
            restoring: Vec::new(),
            pins,
            hidden: array(&preferences["hidden"]).iter().map(text).collect(),
            show_development_apps: preferences[SHOW_DEVELOPMENT_APPS] == true,
            search,
            focus,
            manage: false,
            selected: 0,
            preferences: None,
            in_settings: false,
            category: String::new(),
            package_filter: None,
            sort: catalog::Sort::Default,
            recent: catalog::Recent::default(),
            list: false,
            cursor: None,
            hovered: None,
            apps_scroll: ScrollHandle::new(),
            error,
            activity: Activity::Idle,
            changing_package: None,
        };
        library.restore_imports();
        if let Some(pkg) = dev {
            library.select_package(pkg);
        }
        library.restore_development(cx);
        library
    }
    pub(super) fn busy(&self) -> bool {
        !matches!(self.activity, Activity::Idle)
    }

    fn processing(&self) -> bool {
        self.activity.status().is_some()
    }

    // A file picker reserves the current operation before progress is visible.
    fn can_navigate(&self, w: &mut Window, cx: &mut App) -> bool {
        let desktop = cx.global::<Desktop>();
        !desktop.maintenance
            && !desktop.quitting
            && !self.busy()
            && self.review.is_none()
            && !w.has_active_dialog(cx)
    }

    fn can_start_action(&self, w: &mut Window, cx: &mut App) -> bool {
        !self.in_settings && self.can_navigate(w, cx)
    }

    fn reset_selection(&mut self) {
        self.cursor = None;
        self.hovered = None;
        self.apps_scroll.set_offset(point(px(0.), px(0.)));
    }

    pub(super) fn set_show_development_apps(&mut self, show: bool, cx: &mut Context<Self>) {
        self.show_development_apps = show;
        self.reset_selection();
        cx.notify();
    }

    // Keep the original indices for launching apps and selecting their packages.
    fn catalog_packages(&self) -> impl Iterator<Item = (usize, &Package)> {
        self.packages
            .iter()
            .enumerate()
            .filter(|(_, pkg)| self.show_development_apps || !pkg.development)
    }

    fn visible_apps<'a>(
        &'a self,
        pkg: &'a Package,
    ) -> impl Iterator<Item = (&'a String, &'a Value)> {
        entries(&pkg.manifest["apps"]).filter(|(key, _)| {
            self.hidden.is_empty() || !self.hidden.contains(&catalog::app_key(pkg, key))
        })
    }

    fn has_catalog_apps(&self) -> bool {
        self.catalog_packages()
            .any(|(_, pkg)| self.visible_apps(pkg).next().is_some())
    }

    fn focus_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.manage = false;
        if self.has_catalog_apps() {
            self.search.update(cx, |input, cx| input.focus(w, cx));
        }
        cx.notify();
    }

    fn set_management(&mut self, manage: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.manage = manage;
        if self.in_settings {
            self.leave_settings(w, cx);
        } else {
            w.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn clear_filters(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.category.clear();
        self.package_filter = None;
        self.reset_selection();
        self.search.update(cx, |i, cx| i.set_value("", w, cx));
        cx.notify();
    }
    fn start(&self, package: usize, app: &str, fresh: bool, cx: &mut App) {
        if !self.packages[package].development
            && self.changing_package.as_deref() == Some(self.packages[package].id())
        {
            return;
        }
        form::open(
            self.store.clone(),
            self.packages[package].clone(),
            app.into(),
            json!({}),
            fresh,
            cx,
        );
    }
    fn open_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_start_action(w, cx) {
            return;
        }
        if let Some(view) = &self.preferences {
            view.update(cx, |s, cx| s.revisit(&self.packages, w, cx));
        } else {
            self.preferences = Some(panels::settings(self.store.clone(), &self.packages, w, cx));
        }
        self.in_settings = true;
        cx.notify();
    }

    pub(super) fn leave_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if cx.global::<Desktop>().maintenance {
            return;
        }
        self.in_settings = false;
        self.search.update(cx, |input, cx| {
            input.set_placeholder(t("Search apps"), w, cx)
        });
        w.focus(&self.focus, cx);
        self.refresh(cx);
        cx.notify();
    }

    pub(super) fn activate(&mut self, store: Store, dev: Option<Package>, cx: &mut Context<Self>) {
        if self.busy() || cx.global::<Desktop>().maintenance {
            return;
        }
        self.store = store;
        if let Some(pkg) = dev {
            self.in_settings = false;
            self.manager_filter.include(pkg.development);
            Form::environment_changed(&pkg, cx);
            self.select_package(pkg);
        }
        self.refresh(cx);
        cx.notify();
    }

    // A CLI operation may have changed an installation while the library was
    // in the background. Never replace drafts or apply an earlier snapshot.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy() || cx.global::<Desktop>().maintenance {
            return;
        }
        self.refresh_recent(cx);
        let store = self.store.clone();
        self.revision += 1;
        let revision = self.revision;
        cx.spawn(async move |weak, cx| {
            let (update, imports) =
                smol::unblock(move || (store.library_packages(), store.imported_packages())).await;
            let _ = weak.update(cx, |s, cx| {
                if s.busy() || revision != s.revision || cx.global::<Desktop>().maintenance {
                    return;
                }
                match update {
                    Ok((installed, unavailable)) => {
                        s.unavailable = unavailable;
                        let selected = s.packages.get(s.selected).cloned();
                        s.packages.retain(|p| p.development);
                        s.packages.extend(installed);
                        s.selected = selected
                            .and_then(|old| s.packages.iter().position(|p| same_package(&old, p)))
                            .unwrap_or_default();
                    }
                    Err(e) => s.error = Some(format!("{e:#}")),
                }
                match imports {
                    Ok(records) => s.merge_imports(records),
                    Err(e) => s.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn reloaded(&mut self, pkg: &Package, cx: &mut Context<Self>) {
        if replace_development(&mut self.packages, pkg) {
            if let Some(view) = self.environment.get_mut(&pkg.root) {
                view.invalidate();
            }
            self.reset_selection();
            cx.notify();
        }
    }

    pub(super) fn refresh_languages(&mut self, cx: &mut Context<Self>) {
        let locale = cx.global::<Desktop>().locale.clone();
        let pending = self
            .packages
            .iter()
            .chain(self.pending.iter().filter_map(imports::Pending::package))
            .filter(|p| p.locale() != locale)
            .cloned()
            .collect::<Vec<_>>();
        if pending.is_empty() {
            return;
        }
        cx.spawn(async move |weak, cx| {
            let target = locale.clone();
            let updates = smol::unblock(move || {
                pending
                    .into_iter()
                    .map(|pkg| (pkg.root.clone(), pkg.translated(&target)))
                    .collect::<Vec<_>>()
            })
            .await;
            let _ = weak.update(cx, |s, cx| {
                if cx.global::<Desktop>().locale != locale {
                    return;
                }
                for (root, result) in updates {
                    let Some(current) = s
                        .packages
                        .iter_mut()
                        .chain(
                            s.pending
                                .iter_mut()
                                .filter_map(imports::Pending::package_mut),
                        )
                        .find(|p| p.root == root && p.locale() != locale)
                    else {
                        continue;
                    };
                    match result {
                        Ok(next) if current.original() == next.original() => *current = next,
                        Ok(_) => (),
                        Err(e) => s.error = Some(format!("{e:#}")),
                    }
                }
                s.reset_selection();
                cx.notify();
            });
        })
        .detach();
    }

    fn select_package(&mut self, pkg: Package) -> bool {
        if pkg.development {
            if let Err(err) = self.store.remember_development(&pkg) {
                self.error = Some(format!("{err:#}"));
                return false;
            }
            self.clear_pending_folder(&pkg.root);
            self.restoring.retain(|r| r.folder.path != pkg.root);
            self.manage = true;
        } else {
            // A ZIP can be added from either view. Keep the current page.
            self.unavailable.retain(|p| p.id() != pkg.id());
        }
        self.revision += 1;
        self.packages.retain(|other| !same_package(&pkg, other));
        self.packages.insert(0, pkg);
        self.selected = 0;
        self.selected_pending = None;
        self.reset_selection();
        self.review = None;
        self.error = None;
        true
    }
    fn pin(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut pins = self.pins.clone();
        if let Some(i) = pins.iter().position(|x| x == id) {
            pins.remove(i);
        } else {
            pins.push(id.to_owned())
        }
        self.save_pins(pins, cx);
    }
    fn save_pins(&mut self, pins: Vec<String>, cx: &mut Context<Self>) {
        match self.store.set_preference("pins", json!(pins)) {
            Ok(()) => {
                self.pins = pins;
                self.cursor = None;
                self.hovered = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify();
    }
    pub(super) fn refresh_visibility(&mut self, cx: &mut Context<Self>) {
        match self.store.preferences() {
            Ok(prefs) => self.hidden = array(&prefs["hidden"]).iter().map(text).collect(),
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify();
    }
    fn toggle_hidden(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut hidden = self.hidden.clone();
        if let Some(i) = hidden.iter().position(|v| v == id) {
            hidden.remove(i);
        } else {
            hidden.push(id.to_string())
        }
        match self.store.set_preference("hidden", json!(hidden)) {
            Ok(()) => {
                self.hidden = hidden;
                self.reset_selection();
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify();
    }
    fn tiles(&self, cx: &App) -> Vec<Tile> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut items = Vec::new();
        for (idx, pkg) in self.catalog_packages() {
            let m = &pkg.manifest;
            if self
                .package_filter
                .as_ref()
                .is_some_and(|key| *key != pkg.key())
            {
                continue;
            }
            if !self.category.is_empty()
                && category(m["category"].as_str().unwrap_or_default()) != self.category
            {
                continue;
            }
            for (key, a) in self.visible_apps(pkg) {
                let id = format!("{}/{}", pkg.id(), key);
                let title = display_text(&a["name"]);
                let original = pkg.original();
                let source = &original["apps"][key];
                let keywords = format!(
                    "{title} {id} {} {} {} {} {} {} {}",
                    m["name"],
                    m["tags"],
                    a["tags"],
                    original["name"],
                    original["tags"],
                    source["name"],
                    source["tags"]
                );
                if !keywords.to_lowercase().contains(&query) {
                    continue;
                }
                let pinned = !pkg.development && self.pins.contains(&id);
                items.push(Tile {
                    package: idx,
                    app: key.clone(),
                    title,
                    origin: None,
                    id,
                    pinned,
                });
            }
        }
        catalog::identify(&mut items, &self.packages);
        self.order(&mut items);
        items
    }
    fn tile(
        &self,
        a: &Tile,
        index: usize,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let i = a.package;
        let p = &self.packages[i];
        let root = p.root.clone();
        let app = a.app.clone();
        let id = a.id.clone();
        let can_pin = !p.development;
        let hidden_id = catalog::app_key(p, &app);
        let configurable = has_settings(&p.manifest);
        let pinned = a.pinned;
        let entry = &p.manifest["apps"][&app];
        let description = entry["description"].as_str().unwrap_or_default().trim();
        let selected = self.cursor == Some(index);
        let key = format!("{i}-{}", a.id);
        let hot = self.hovered.as_ref() == Some(&key);
        let intensity = motion(format!("tile-{key}"), hot || selected, window, cx);
        let compact = window.bounds().size.height < px(585.);
        let side = if self.list || compact { 34. } else { 46. };
        let mark = sized_icon(p, entry, &a.title, side, cx);
        let muted = cx.theme().muted_foreground;
        let surface = cx.theme().background;
        let accent = emphasis(cx);
        let pressed = tint(cx);
        let border = cx.theme().border;
        let hover_border = border.opacity(intensity);
        let weak = cx.weak_entity();
        let pin = id.clone();
        let mut row = div()
            .id(("tile", index))
            .test_support()
            .role(Role::Button)
            .aria_label(a.title.clone())
            .relative()
            .cursor_pointer()
            .rounded(ui::PANEL_RADIUS)
            .flex()
            .flex_shrink_0()
            .min_w_0()
            .items_center()
            .gap(px(if self.list {
                14.
            } else if a.origin.is_some() {
                4.
            } else if compact {
                6.
            } else {
                10.
            }))
            .px(px(if self.list { 16. } else { 8. }))
            .w(px(width))
            .h(px(if self.list {
                68.
            } else if compact {
                86.
            } else {
                112.
            }))
            // Lift the icon and title without moving the hover or pin target.
            .when(!self.list, |v| {
                v.flex_col().justify_center().pb(px(4. * intensity))
            })
            .bg(if selected {
                pressed
            } else {
                surface.opacity(intensity)
            })
            .border_1()
            .border_color(if selected { accent } else { hover_border })
            .on_hover(cx.listener(move |s, hover: &bool, _, cx| {
                if *hover {
                    s.hovered = Some(key.clone());
                } else if s.hovered.as_ref() == Some(&key) {
                    s.hovered = None;
                }
                cx.notify()
            }))
            .active(move |v| v.bg(pressed).border_color(accent).shadow_none())
            .child(mark)
            .child(
                v_flex()
                    .min_w_0()
                    .max_w_full()
                    .gap(px(if self.list { 4. } else { 1. }))
                    .when(!self.list, |v| v.items_center())
                    .when(self.list, |v| v.flex_1().pr(px(32.)))
                    .child(
                        div()
                            .id(("app-title", index))
                            .tooltip({
                                let title = a.title.clone();
                                move |w, cx| {
                                    component::tooltip::Tooltip::new(title.clone()).build(w, cx)
                                }
                            })
                            .max_w_full()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if selected {
                                accent
                            } else {
                                cx.theme().foreground
                            })
                            .child(a.title.clone()),
                    )
                    .when_some(a.origin.clone(), |v, mut origin| {
                        let mut full = if p.development {
                            format!("{}\n{}", a.id, p.root.display())
                        } else {
                            a.id.clone()
                        };
                        if self.list && !description.is_empty() {
                            origin.push_str(&format!(" · {description}"));
                            full.push_str(&format!("\n{description}"));
                        }
                        v.child(
                            ui::one_line(("source", index), origin, full, cx)
                                .max_w_full()
                                .when(!self.list, |v| v.text_ellipsis_middle())
                                .text_size(px(12.)),
                        )
                    })
                    .when(
                        self.list && a.origin.is_none() && !description.is_empty(),
                        |v| {
                            v.child(ui::one_line(
                                ("description", index),
                                description.into(),
                                description.into(),
                                cx,
                            ))
                        },
                    ),
            );
        if hot {
            let corner = div()
                .id(("tile-corner", index))
                .absolute()
                .right(px(6.))
                .top(px(if self.list { 19. } else { 5. }))
                .size(px(28.))
                .opacity(intensity);
            let icon_size = component::Size::Medium;
            let corner = if can_pin {
                corner
                    // Keep the tile from starting a click or drag that clears its hover.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new(("quick-pin", index))
                            .ghost()
                            .with_size(icon_size)
                            .size_full()
                            .cursor_pointer()
                            .icon(
                                icon(if pinned { Glyph::PinOff } else { Glyph::Pin })
                                    .text_color(if pinned { accent } else { muted }),
                            )
                            .tooltip(t(if pinned { "Unpin" } else { "Pin" }))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                s.pin(&pin, cx);
                            })),
                    )
            } else {
                // The development mark leaves clicks to the app tile.
                corner
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Glyph::Hammer).with_size(icon_size).text_color(muted))
                    .tooltip(|w, cx| {
                        component::tooltip::Tooltip::new(t("Development folder")).build(w, cx)
                    })
            };
            row = row.child(corner);
        }
        if pinned {
            let target = id.clone();
            row = row
                .on_drag(a.clone(), |a, _, _, cx| {
                    cx.new(|_| DragPin(a.title.clone()))
                })
                .on_drop(cx.listener(move |s, tile: &Tile, _, cx| {
                    let mut pins = s.pins.clone();
                    if let (Some(from), Some(to)) = (
                        pins.iter().position(|v| v == &tile.id),
                        pins.iter().position(|v| v == &target),
                    ) {
                        let value = pins.remove(from);
                        pins.insert(to, value);
                        s.save_pins(pins, cx);
                    }
                }));
        }
        let launch = app.clone();
        row.on_click(
            cx.listener(move |s, e: &ClickEvent, _, cx| {
                s.start(i, &launch, e.modifiers().shift, cx)
            }),
        )
        .context_menu(move |menu, _, _| {
            let w = weak.clone();
            let launch_root = root.clone();
            let key = app.clone();
            let menu = menu.item(
                PopupMenuItem::new(t("New window")).on_click(move |_, _, cx| {
                    let _ = w.update(cx, |s, cx| {
                        if let Some(idx) = s.packages.iter().position(|p| p.root == launch_root) {
                            s.start(idx, &key, true, cx)
                        }
                    });
                }),
            );
            let w = weak.clone();
            let pin_id = id.clone();
            let menu = if can_pin {
                menu.item(
                    PopupMenuItem::new(t(if pinned { "Unpin" } else { "Pin" })).on_click(
                        move |_, _, cx| {
                            let _ = w.update(cx, |s, cx| s.pin(&pin_id, cx));
                        },
                    ),
                )
            } else {
                menu
            };
            let w = weak.clone();
            let hidden_id = hidden_id.clone();
            let menu = menu.item(PopupMenuItem::new(t("Hide app")).on_click(move |_, _, cx| {
                let _ = w.update(cx, |s, cx| s.toggle_hidden(&hidden_id, cx));
            }));
            let menu = menu.when(configurable, |menu| {
                let w = weak.clone();
                let settings_root = root.clone();
                menu.item(
                    PopupMenuItem::new(t("Package settings")).on_click(move |_, _, cx| {
                        let _ = w.update(cx, |s, cx| {
                            if let Some(idx) =
                                s.packages.iter().position(|p| p.root == settings_root)
                            {
                                s.start(idx, ":settings", true, cx)
                            }
                        });
                    }),
                )
            });
            let w = weak.clone();
            let target = root.clone();
            menu.item(
                PopupMenuItem::new(t("Manage package")).on_click(move |_, window, cx| {
                    let _ = w.update(cx, |s, cx| {
                        s.manage_package(&target, window, cx);
                    });
                }),
            )
        })
        .into_any_element()
    }
    fn catalog_tools(&self, cx: &mut Context<Self>) -> Div {
        use component::Selectable as _;

        let mut categories = vec![String::new()];
        for (_, pkg) in self.catalog_packages() {
            if let Some(cat) = pkg.manifest["category"].as_str().map(category)
                && !categories.iter().any(|c| c == cat)
            {
                categories.push(cat.into())
            }
        }
        let weak = cx.weak_entity();
        let active_category = self.category.clone();
        let filter = button(
            "filter",
            Glyph::ChevronDown,
            if self.category.is_empty() {
                t("All categories").to_owned()
            } else {
                category_label(&self.category).to_owned()
            },
        )
        .ghost()
        .dropdown_menu(move |mut menu, _, cx| {
            for c in &categories {
                let w = weak.clone();
                let v = c.clone();
                let label = if c.is_empty() {
                    t("All categories")
                } else {
                    category_label(c)
                };
                menu = menu.item(
                    ui::menu_option(label.to_owned(), c == &active_category, cx).on_click(
                        move |_, _, cx| {
                            let _ = w.update(cx, |s, cx| {
                                s.category = v.clone();
                                s.reset_selection();
                                cx.notify()
                            });
                        },
                    ),
                );
            }
            menu
        });
        h_flex()
            .gap_1()
            .child(filter)
            .child(self.package_menu(cx))
            .child(self.sort_menu(cx))
            .child(
                h_flex()
                    .ml_1()
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(cx.theme().muted)
                    .children([false, true].map(|list| {
                        let active = self.list == list;
                        let label = t(if list { "List view" } else { "Grid view" });
                        Button::new(if list { "list" } else { "grid" })
                            .custom(ui::header_button_variant(cx))
                            .selected(active)
                            .toggled(active)
                            .size(px(30.))
                            .rounded(ui::CONTROL_RADIUS)
                            .icon(icon(if list { Glyph::List } else { Glyph::LayoutGrid }))
                            .when(active, |d| {
                                d.bg(cx.theme().background)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .text_color(cx.theme().foreground)
                            })
                            .accessibility_label(label)
                            .tooltip(label)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if s.list == list {
                                    return;
                                }
                                s.list = list;
                                s.reset_selection();
                                cx.notify()
                            }))
                    })),
            )
    }

    fn browse(
        &self,
        tiles: &[Tile],
        width: f32,
        cols: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = tiles.iter().take_while(|a| a.pinned).count();
        let short = window.bounds().size.height < px(585.);
        let mut area = v_flex()
            .id("apps")
            .track_scroll(&self.apps_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(18.))
            .pt(px(if short { 10. } else { 16. }))
            .gap(px(if short { 8. } else { 12. }))
            .pb_5();

        if count > 0 {
            area = area.child(
                h_flex()
                    .flex_shrink_0()
                    .h(px(34.))
                    .justify_between()
                    .child(section(t("Pinned"), count, cx)),
            );
            for (row, chunk) in tiles[..count].chunks(cols).enumerate() {
                area = area.child(
                    h_flex().flex_shrink_0().gap(px(12.)).children(
                        chunk
                            .iter()
                            .enumerate()
                            .map(|(i, a)| self.tile(a, row * cols + i, width, window, cx))
                            .collect::<Vec<_>>(),
                    ),
                );
            }
        }
        let has_apps = self.has_catalog_apps();
        let filtered = has_apps
            && (!self.search.read(cx).value().trim().is_empty()
                || !self.category.is_empty()
                || self.package_filter.is_some());
        let label = if filtered {
            t("Search results")
        } else {
            t("All apps")
        };
        let mut catalog_heading = section(label, tiles.len() - count, cx);
        if window.bounds().size.width >= px(720.)
            && let Some(key) = &self.package_filter
            && let Some(pkg) = self.packages.iter().find(|p| p.key() == *key)
        {
            let name = display_text(&pkg.manifest["name"]);
            let tip = if pkg.development {
                pkg.root.display().to_string()
            } else {
                pkg.id().to_owned()
            };
            catalog_heading = catalog_heading.child(
                ui::one_line("selected-package", name, tip, cx)
                    .max_w(px(168.))
                    .text_color(emphasis(cx)),
            );
        }
        if has_apps {
            area = area.child(
                h_flex()
                    .flex_shrink_0()
                    .justify_between()
                    .when(count > 0 && !short, |v| v.mt_3())
                    .flex_wrap()
                    .gap_1()
                    .child(catalog_heading)
                    .child(self.catalog_tools(cx)),
            );
        }
        if self.packages.is_empty() && self.show_development_apps && !self.restoring.is_empty() {
            area = area.child(self.restore_notice(cx));
        } else if !has_apps && !self.unavailable.is_empty() {
            area = area.child(
                v_flex()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .gap_3()
                    .child(
                        icon(Glyph::CircleAlert)
                            .size(px(36.))
                            .text_color(cx.theme().warning),
                    )
                    .child(heading(t("Package unavailable")))
                    .child(note(
                        t("Open Manage packages to verify, repair or uninstall."),
                        cx,
                    ))
                    .child(
                        button("open-diagnostics", Glyph::FolderCog, t("Manage")).on_click(
                            cx.listener(|s, _, _, cx| {
                                s.manage = true;
                                cx.notify()
                            }),
                        ),
                    ),
            );
        } else if tiles.is_empty() {
            area = area.child(
                v_flex()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .gap_3()
                    .py_12()
                    .child(
                        icon(Glyph::LayoutGrid)
                            .size(px(44.))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(heading(t(if has_apps {
                        "No apps found"
                    } else {
                        "Add your first package"
                    })))
                    .when(!has_apps, |v| {
                        v.child(note(t("Choose a package ZIP or drop it here."), cx))
                            .child(self.add_package(cx).primary())
                    })
                    .when(has_apps, |v| {
                        v.child(
                            button("reset-search", Glyph::X, t("Clear filters"))
                                .on_click(cx.listener(|s, _, w, cx| s.clear_filters(w, cx))),
                        )
                    }),
            );
        } else {
            for (row, chunk) in tiles[count..].chunks(cols).enumerate() {
                area = area.child(
                    h_flex().flex_shrink_0().gap(px(12.)).children(
                        chunk
                            .iter()
                            .enumerate()
                            .map(|(i, a)| self.tile(a, count + row * cols + i, width, window, cx))
                            .collect::<Vec<_>>(),
                    ),
                );
            }
        }
        v_flex().flex_1().min_h_0().px(px(10.)).pb(px(10.)).child(
            panel(cx)
                .flex_1()
                .overflow_hidden()
                .bg(cx.theme().background.blend(surface(cx).opacity(0.42)))
                .when(!self.busy(), |panel| {
                    panel.drag_over::<ExternalPaths>(|style, paths, w, cx| {
                        if manage::single_zip(paths.paths()).is_some() && !w.has_active_dialog(cx) {
                            style.border_color(cx.theme().ring)
                        } else {
                            style
                        }
                    })
                })
                .child(area.vertical_scrollbar(&self.apps_scroll)),
        )
    }

    fn add_package(&self, cx: &mut Context<Self>) -> Button {
        button("install", Glyph::PackagePlus, t("Add package"))
            .disabled(self.processing())
            .on_click(cx.listener(|s, _, w, cx| s.choose_archive(None, w, cx)))
    }

    fn load_development(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.can_start_action(w, cx) {
            self.development_action(environment::Action::Load, w, cx);
        }
    }
}

#[cfg(target_os = "macos")]
impl Library {
    pub(super) fn show_page(&mut self, page: LibraryPage, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate(w, cx) {
            return;
        }
        match page {
            LibraryPage::Home => self.set_management(false, w, cx),
            LibraryPage::Packages => self.set_management(true, w, cx),
            LibraryPage::Settings => self.open_settings(w, cx),
            LibraryPage::About => {
                self.open_settings(w, cx);
                if let Some(settings) = &self.preferences {
                    settings.update(cx, |settings, cx| settings.show_about(w, cx));
                }
            }
        }
    }

    fn menu_actions(&self, frame: Div, w: &mut Window, cx: &mut Context<Self>) -> Div {
        // AppKit uses the current focus path to validate menu items. Check
        // again at dispatch in case a picker or dialog opened since paint.
        if !self.can_start_action(w, cx) {
            return frame;
        }
        frame
            .on_action(cx.listener(|s, _: &macos::AddPackage, w, cx| s.choose_archive(None, w, cx)))
            .on_action(
                cx.listener(|s, _: &macos::LoadDevelopment, w, cx| s.load_development(w, cx)),
            )
            .when(self.has_catalog_apps(), |frame| {
                frame.on_action(cx.listener(|s, _: &macos::SearchApps, w, cx| {
                    if s.can_start_action(w, cx) {
                        s.focus_search(w, cx);
                    }
                }))
            })
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.in_settings
            && let Some(settings) = &self.preferences
        {
            return div().size_full().child(settings.clone());
        }
        if cx.global::<Desktop>().maintenance {
            return shell(cx)
                .child(
                    title_bar(cx)
                        .on_close_window(|_, _, _| {})
                        .children(header::title_bar_icon()),
                )
                .child(note(t("Updating storage…"), cx).m_6());
        }
        let available = (f32::from(window.bounds().size.width) - 58.).max(240.);
        if self.manage && self.review.is_none() {
            self.sync_package_selection();
            self.refresh_environment_view(cx);
        }
        let cols = if self.list {
            1
        } else {
            let minimum = if ZH.load(Ordering::Relaxed) {
                144.
            } else {
                164.
            };
            ((available + 12.) / minimum).floor().max(1.) as usize
        };
        if self
            .package_filter
            .as_ref()
            .is_some_and(|key| !self.catalog_packages().any(|(_, pkg)| pkg.key() == *key))
        {
            self.package_filter = None;
            self.reset_selection();
        }
        if !self.category.is_empty()
            && !self.catalog_packages().any(|(_, p)| {
                category(p.manifest["category"].as_str().unwrap_or_default()) == self.category
            })
        {
            self.category.clear();
            self.reset_selection();
        }
        let tiles = self.tiles(cx);
        let total = tiles.len();
        let pins = tiles.iter().take_while(|t| t.pinned).count();
        let keys = tiles
            .iter()
            .map(|v| (v.package, v.app.clone()))
            .collect::<Vec<_>>();
        let frame = shell(cx)
            .track_focus(&self.focus)
            .on_drop(cx.listener(Self::drop_paths))
            .capture_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                let key = e.keystroke.key.as_str();
                if w.has_active_dialog(cx) || cx.global::<Desktop>().maintenance {
                    return;
                }
                let back = back_key(&e.keystroke);
                if key == "f1" {
                    crate::help::user_guide(cx);
                } else if s.review.is_some() {
                    if !back || s.busy() {
                        return;
                    }
                    s.cancel_review(w, cx);
                } else if s.manage && back {
                    s.manage = false;
                    w.focus(&s.focus, cx);
                } else if shortcut(&e.keystroke.modifiers) {
                    // On macOS the menu's key bindings dispatch these actions.
                    #[cfg(target_os = "macos")]
                    return;
                    #[cfg(not(target_os = "macos"))]
                    match key {
                        "k" => s.focus_search(w, cx),
                        "," if !s.busy() => s.open_settings(w, cx),
                        HISTORY_KEY => cx.defer(schedule::open_tasks),
                        "1" => s.manage = false,
                        "2" => {
                            s.manage = true;
                            w.focus(&s.focus, cx);
                        }
                        _ => return,
                    }
                } else if !s.manage && key == "escape" {
                    s.clear_filters(w, cx);
                } else if !s.manage && total > 0 {
                    let pos = s.cursor.unwrap_or(0).min(total - 1);
                    let step = if s.cursor.is_none() { 0 } else { cols };
                    match key {
                        "down" => s.cursor = Some((pos + step).min(total - 1)),
                        "up" => s.cursor = Some(pos.saturating_sub(step)),
                        "left" if s.cursor.is_some() => s.cursor = Some(pos.saturating_sub(1)),
                        "right" if s.cursor.is_some() => s.cursor = Some((pos + 1).min(total - 1)),
                        "enter" => {
                            s.start(keys[pos].0, &keys[pos].1, e.keystroke.modifiers.shift, cx)
                        }
                        _ => return,
                    }
                } else {
                    return;
                }
                if let Some(i) = s.cursor {
                    s.apps_scroll.scroll_to_item(row_of(i, pins, cols));
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(self.header(window, cx));
        #[cfg(target_os = "macos")]
        let frame = self.menu_actions(frame, window, cx);
        let body = if let Some(review) = &self.review {
            self.review_panel(review, cx)
        } else if self.manage {
            self.manage(window, cx)
        } else {
            self.browse(
                &tiles,
                (available + 12.) / cols as f32 - 12.,
                cols,
                window,
                cx,
            )
        };
        frame
            .when(self.review.is_none(), |frame| {
                frame.children(self.general_status(cx))
            })
            .child(body)
    }
}
