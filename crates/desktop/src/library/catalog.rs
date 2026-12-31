//! Sorting uses retained runs only. No additional usage log is persisted.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Sort {
    #[default]
    Default,
    Name,
    Recent,
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Self::Default => t("Default order"),
            Self::Name => t("Sort by name"),
            Self::Recent => t("Recently used"),
        }
    }
}

#[derive(Default)]
pub(super) struct Recent {
    ranks: HashMap<String, usize>,
    fetch: Option<Task<()>>,
}

// Presentation preferences belong to one copy. Keep the public app ID for
// search, tooltips and launching, even when the package is a development copy.
pub(super) fn app_key(pkg: &Package, app: &str) -> String {
    format!("{}/{app}", pkg.key())
}

fn ranks(history: Vec<Value>) -> HashMap<String, usize> {
    let mut ranks = HashMap::new();
    for (index, row) in history.into_iter().enumerate() {
        let Some((package, app)) = row["appId"].as_str().and_then(|v| v.split_once('/')) else {
            continue;
        };
        if row["status"] == "interrupted" || app.starts_with("command:") {
            continue;
        }
        let key = match (row["development"].as_bool(), row.get("developmentKey")) {
            (Some(true), Some(Value::String(key))) if key.starts_with("dev-") => key.as_str(),
            (Some(false), None) => package,
            _ => continue,
        };
        ranks.entry(format!("{key}/{app}")).or_insert(index);
    }
    ranks
}

// Show the shortest distinguishing folder suffix for identically named
// development copies. Full paths are available on hover.
pub(super) fn suffix(pkg: &Package, packages: &[Package]) -> String {
    for path in pkg.root.ancestors().skip(1) {
        let Ok(tail) = pkg.root.strip_prefix(path) else {
            continue;
        };
        if !packages
            .iter()
            .any(|p| p.development && p.root != pkg.root && p.root.ends_with(tail))
        {
            return tail.display().to_string();
        }
    }
    // Two drives can contain exactly the same directory structure.
    pkg.root.display().to_string()
}

fn source(pkg: &Package, packages: &[Package]) -> String {
    if pkg.development {
        return suffix(pkg, packages);
    }
    let name = display_text(&pkg.manifest["name"]);
    if packages
        .iter()
        .any(|p| p.id() != pkg.id() && display_text(&p.manifest["name"]) == name)
    {
        format!("{name} · {}", pkg.id())
    } else {
        name
    }
}

fn package_options<'a>(
    packages: impl IntoIterator<Item = &'a Package>,
) -> Vec<(String, Option<&'a Package>)> {
    let mut options = packages
        .into_iter()
        .map(|pkg| (display_text(&pkg.manifest["name"]), Some(pkg)))
        .collect::<Vec<_>>();
    options.sort_by(|a, b| a.0.cmp(&b.0));
    options.insert(0, (t("All packages").into(), None));
    options
}

pub(super) fn identify(tiles: &mut [Tile], packages: &[Package]) {
    let mut counts = HashMap::new();
    for tile in tiles.iter() {
        *counts.entry(tile.title.clone()).or_insert(0) += 1;
    }
    for tile in tiles {
        if counts[&tile.title] == 1 {
            tile.origin = None;
            continue;
        }
        let pkg = &packages[tile.package];
        let mut label = source(pkg, packages);
        if !pkg.development {
            label = format!("{} · {label}", t("Installed"));
        }
        if entries(&pkg.manifest["apps"])
            .any(|(id, entry)| id != &tile.app && display_text(&entry["name"]) == tile.title)
        {
            label.push_str(" · ");
            label.push_str(&tile.app);
        }
        tile.origin = Some(label);
    }
}

impl Library {
    pub(super) fn refresh_recent(&mut self, cx: &mut Context<Self>) {
        if self.sort != Sort::Recent {
            self.recent = Recent::default();
            return;
        }
        let store = self.store.clone();
        // Replacing the handle cancels an obsolete result after a switch.
        self.recent.fetch = Some(cx.spawn(async move |weak, cx| {
            let result = smol::unblock(move || store.history().map(ranks)).await;
            let _ = weak.update(cx, |s, cx| {
                match result {
                    Ok(ranks) => s.recent.ranks = ranks,
                    Err(error) => s.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn order(&self, tiles: &mut [Tile]) {
        match self.sort {
            Sort::Default => {}
            Sort::Name => tiles.sort_by(|a, b| a.title.cmp(&b.title)),
            Sort::Recent => tiles.sort_by_cached_key(|tile| {
                let key = app_key(&self.packages[tile.package], &tile.app);
                self.recent.ranks.get(&key).copied().unwrap_or(usize::MAX)
            }),
        }
        // Always preserve the user's drag order for pinned apps.
        tiles.sort_by_key(|tile| {
            if tile.pinned {
                self.pins.iter().position(|id| *id == tile.id).unwrap()
            } else {
                usize::MAX
            }
        });
    }

    pub(super) fn sort_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.sort;
        let weak = cx.weak_entity();
        Button::new("sort")
            .ghost()
            .size(px(34.))
            .icon(icon(match selected {
                Sort::Default => Glyph::ArrowUpDown,
                Sort::Name => Glyph::ArrowDownAZ,
                Sort::Recent => Glyph::RotateCcwClock,
            }))
            .when(selected != Sort::Default, |v| {
                v.bg(tint(cx)).text_color(emphasis(cx))
            })
            .tooltip(format!("{} · {}", t("Sort apps"), selected.label()))
            .dropdown_menu(move |mut menu, _, cx| {
                for option in [Sort::Default, Sort::Name, Sort::Recent] {
                    let weak = weak.clone();
                    menu = menu.item(
                        ui::menu_option(option.label(), option == selected, cx).on_click(
                            move |_, _, cx| {
                                let _ = weak.update(cx, |s, cx| {
                                    s.sort = option;
                                    s.reset_selection();
                                    s.refresh_recent(cx);
                                    cx.notify();
                                });
                            },
                        ),
                    );
                }
                menu
            })
            .into_any_element()
    }

    pub(super) fn package_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.package_filter.clone();
        let tip = selected
            .as_ref()
            .and_then(|key| self.packages.iter().find(|p| p.key() == *key))
            .map(|p| display_text(&p.manifest["name"]))
            .unwrap_or_else(|| t("All packages").into());
        let weak = cx.weak_entity();
        Button::new("filter-package")
            .ghost()
            .size(px(34.))
            .icon(icon(Glyph::Boxes))
            .when(selected.is_some(), |v| {
                v.bg(tint(cx)).text_color(emphasis(cx))
            })
            .tooltip(format!("{} · {tip}", t("Filter by package")))
            .dropdown_menu(move |menu, _, cx| {
                let Some(view) = weak.upgrade() else {
                    return menu;
                };
                let mut menu = menu.scrollable(true).max_h(px(300.)).max_w(px(400.));
                let packages = view.read(cx).catalog_packages().map(|(_, pkg)| pkg);
                for (label, pkg) in package_options(packages) {
                    let owner = weak.clone();
                    let value = pkg.map(Package::key);
                    let item = ui::menu_option(label, value == selected, cx).when(
                        pkg.is_some_and(|p| p.development),
                        |item| {
                            item.icon(icon(Glyph::Hammer).text_color(cx.theme().muted_foreground))
                        },
                    );
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |s, cx| {
                            s.package_filter = value.clone();
                            s.reset_selection();
                            cx.notify();
                        });
                    }));
                }
                menu
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Package, Tile, app_key, identify, json, package_options, ranks, replace_development,
        source, suffix,
    };

    fn copy(path: &str) -> Package {
        Package {
            language: Default::default(),
            manifest: json!({"id":"org.test.video","name":"Video","apps":{"convert":{"name":"Convert"}}}),
            root: path.into(),
            development: true,
        }
    }

    #[test]
    fn package_filter_shows_only_names_and_keeps_same_named_copies_separate() {
        let mut installed = copy("installed/video");
        installed.development = false;
        installed.manifest["id"] = json!("org.other.video");
        let packages = [installed, copy("main/video"), copy("fork/video")];
        let options = package_options(&packages);
        assert_eq!(options.len(), 4);
        assert!(options[0].1.is_none());
        for ((name, pkg), expected) in options[1..].iter().zip(&packages) {
            assert_eq!(name, "Video");
            assert_eq!(pkg.unwrap().key(), expected.key());
        }
    }

    #[test]
    fn visibility_keys_separate_apps_and_development_copies() {
        let mut installed = copy("installed/video");
        installed.development = false;
        let first = copy("main/video");
        let second = copy("fork/video");
        let hidden = [app_key(&installed, "convert"), app_key(&first, "trim")];
        assert_eq!(hidden[0], "org.test.video/convert");
        assert!(hidden.contains(&app_key(&copy("main/video"), "trim")));
        assert!(!hidden.contains(&app_key(&second, "trim")));
        assert!(!hidden.contains(&app_key(&first, "convert")));
        assert!(!hidden.contains(&app_key(&installed, "trim")));
    }

    #[test]
    fn recent_runs_keep_the_newest_row_and_separate_development_copies() {
        let first = copy("main/video");
        let second = copy("fork/video");
        let app = "org.test.video/convert";
        let order = ranks(vec![
            json!({"appId":app,"development":true,"status":"interrupted"}),
            json!({"appId":app,"development":true,"developmentKey":first.key()}),
            json!({"appId":app,"development":false,"status":"interrupted"}),
            json!({"appId":app,"development":false}),
            json!({"appId":app,"development":false}),
        ]);
        assert_eq!(order[app], 3);
        assert_eq!(order[&format!("{}/convert", first.key())], 1);
        assert!(!order.contains_key(&format!("{}/convert", second.key())));
    }

    #[test]
    fn manifest_reload_only_refreshes_an_open_copy_of_the_same_package() {
        let mut installed = copy("main/video");
        installed.development = false;
        let mut packages = [copy("main/video"), copy("fork/video"), installed];
        let mut updated = copy("main/video");
        updated.manifest["apps"]["new"] = json!({"name":"New app"});
        assert!(replace_development(&mut packages, &updated));
        assert!(packages[0].entry("new").is_ok());
        assert!(packages[1].entry("new").is_err());
        assert!(packages[2].entry("new").is_err());
        assert!(!replace_development(&mut packages[1..], &updated));
        updated.manifest["id"] = json!("org.test.other");
        assert!(!replace_development(&mut packages, &updated));
    }

    #[test]
    fn sources_differentiate_same_folder_names_across_branches() {
        let mut installed = copy("installed/video");
        installed.development = false;
        let packages = [
            copy("branches/main/video"),
            copy("branches/fork/video"),
            installed,
        ];
        let labels = packages.each_ref().map(|pkg| source(pkg, &packages));
        assert!(labels[0].contains("main"));
        assert!(labels[1].contains("fork"));
        assert_eq!(labels[2], "Video");
        let mut tiles = [0, 1, 2].map(|package| Tile {
            package,
            id: "org.test.video/convert".into(),
            app: "convert".into(),
            title: "Convert".into(),
            pinned: false,
            origin: None,
        });
        identify(&mut tiles, &packages);
        assert_eq!(tiles[0].origin, Some(suffix(&packages[0], &packages)));
        assert_eq!(tiles[1].origin, Some(suffix(&packages[1], &packages)));
        assert!(tiles[2].origin.as_ref().unwrap().contains("Video"));

        // Filtering down to one copy no longer needs a subtitle.
        identify(&mut tiles[..1], &packages);
        assert!(tiles[0].origin.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn identical_folder_layouts_on_different_drives_are_distinct() {
        let packages = [copy("D:/src/video"), copy("E:/src/video")];
        assert_ne!(
            source(&packages[0], &packages),
            source(&packages[1], &packages)
        );
    }
}
