use super::*;
use std::collections::HashSet;

type AppNames = HashMap<String, String>;

#[derive(Default)]
pub(super) struct TaskNames {
    pub(super) installed: AppNames,
    development: HashMap<String, AppNames>,
}

fn index(names: &mut AppNames, pkg: &Package) {
    for (prefix, items) in [
        ("", &pkg.manifest["apps"]),
        ("command:", &pkg.manifest["settings"]["commands"]),
    ] {
        for (id, entry) in entries(items) {
            let name = display_text(&entry["name"]);
            if !name.trim().is_empty() {
                names.insert(format!("{}/{prefix}{id}", pkg.id()), name);
            }
        }
    }
}

impl TaskNames {
    pub(super) fn resolve(&self, record: &Value) -> Option<&str> {
        // A public app ID can be shared by an installation and several checkouts.
        let names = if record["development"] == true {
            self.development.get(record["developmentKey"].as_str()?)?
        } else {
            &self.installed
        };
        names.get(record["appId"].as_str()?).map(String::as_str)
    }
}

impl Tasks {
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let locale = cx.global::<Desktop>().locale.clone();
        let history = self.history;
        self.error = None;
        self.loading = history;
        // Replacing the task cancels delivery from older refreshes or stores.
        self.lookup = Some(cx.spawn(async move |weak, cx| {
            if history {
                let reader = store.clone();
                let records = smol::unblock(move || reader.history()).await;
                if weak
                    .update(cx, |s, cx| {
                        s.loading = false;
                        match records {
                            Ok(entries) => s.records = entries,
                            Err(e) => s.error = Some(e.to_string()),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let reader = store.clone();
            let installed = smol::unblock(move || {
                let mut names = HashMap::new();
                let (packages, _) = reader.library_packages().unwrap_or_default();
                for pkg in packages {
                    index(&mut names, &pkg);
                }
                names
            })
            .await;
            let Ok(keys) = weak.update(cx, |s, cx| {
                s.names.installed = installed;
                cx.notify();
                s.records
                    .iter()
                    .filter(|row| history && row["development"] == true)
                    .filter_map(|row| row["developmentKey"].as_str().map(str::to_owned))
                    .collect::<HashSet<_>>()
            }) else {
                return;
            };
            if keys.is_empty() {
                return;
            }
            let development = smol::unblock(move || {
                let mut names = HashMap::new();
                // Read only the registered manifests referenced by this history.
                // A closed copy can still have a valid registration and source.
                let active = store.active_development().unwrap_or_default();
                let closed = store.closed_development().unwrap_or_default();
                for folder in active.into_iter().chain(closed) {
                    if keys.contains(folder.key())
                        && let Ok(pkg) = folder.restore_for(&locale)
                    {
                        index(names.entry(folder.key().to_owned()).or_default(), &pkg);
                    }
                }
                names
            })
            .await;
            let _ = weak.update(cx, |s, cx| {
                s.names.development = development;
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{Package, TaskNames, index, json};

    #[test]
    fn history_names_are_scoped_to_the_original_copy_and_public_id() {
        let mut names = TaskNames::default();
        let mut pkg = Package {
            language: Default::default(),
            root: "installed".into(),
            development: false,
            manifest: json!({"id":"org.test.video","apps":{"edit":{"name":"Editor"}},
                "settings":{"commands":{"check":{"name":"Check"}}}}),
        };
        index(&mut names.installed, &pkg);
        let mut row = json!({"appId":"org.test.video/edit","development":false});
        assert_eq!(names.resolve(&row), Some("Editor"));
        row["development"] = json!(true);
        assert_eq!(names.resolve(&row), None);

        pkg.development = true;
        for name in ["First", "Second"] {
            pkg.root = name.into();
            pkg.manifest["apps"]["edit"]["name"] = json!(name);
            index(names.development.entry(pkg.key()).or_default(), &pkg);
        }
        row["developmentKey"] = json!(pkg.key());
        assert_eq!(names.resolve(&row), Some("Second"));
        pkg.root = "First".into();
        row["developmentKey"] = json!(pkg.key());
        assert_eq!(names.resolve(&row), Some("First"));
        row["appId"] = json!("org.test.other/edit");
        assert_eq!(names.resolve(&row), None);
        row["appId"] = json!("org.test.video/removed");
        assert_eq!(names.resolve(&row), None);
        row["appId"] = json!("org.test.video/command:check");
        assert_eq!(names.resolve(&row), Some("Check"));
        row["developmentKey"] = json!("missing");
        assert_eq!(names.resolve(&row), None);
    }
}
