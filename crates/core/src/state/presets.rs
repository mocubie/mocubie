use super::{Package, Store, update};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};

type Presets = Map<String, Value>;

// '$' cannot occur in a manifest field ID. Keep the paths alongside the
// parameters so moving, renaming and removing a preset stay atomic.
const INPUT_PATHS: &str = "$inputs";

fn position(presets: &Presets, name: &str) -> Result<usize> {
    presets
        .keys()
        .position(|key| key == name)
        .context("Preset does not exist")
}

impl Store {
    // The persisted map's insertion order is the menu order. Resolve names
    // and positions under the state lock, never from a window's snapshot.
    fn edit_presets(
        &self,
        pkg: &Package,
        id: &str,
        edit: impl FnOnce(&Value, &mut Presets) -> Result<()>,
    ) -> Result<()> {
        let _storage = self.storage_lock(false)?;
        let _lease = self.current_lease(pkg)?;
        let app = pkg.entry(id)?;
        update(&self.state(pkg), |state| {
            let presets = &mut state["apps"][id]["presets"];
            if presets.is_null() {
                *presets = json!({});
            }
            edit(app, presets.as_object_mut().context("Invalid preset list")?)
        })
    }

    pub fn rename_preset(&self, pkg: &Package, id: &str, old: &str, new: &str) -> Result<()> {
        ensure!(!new.trim().is_empty(), "A preset needs a name");
        self.edit_presets(pkg, id, |_, presets| {
            ensure!(
                !presets.contains_key(new),
                "A preset with that name already exists"
            );
            let index = position(presets, old)?;
            let values = presets.shift_remove(old).context("Preset does not exist")?;
            presets.shift_insert(index, new.to_owned(), values);
            Ok(())
        })
    }

    pub fn move_preset(&self, pkg: &Package, id: &str, name: &str, up: bool) -> Result<()> {
        self.edit_presets(pkg, id, |_, presets| {
            let index = position(presets, name)?;
            let target = if up {
                index.saturating_sub(1)
            } else {
                (index + 1).min(presets.len() - 1)
            };
            if target != index {
                let (key, values) = presets
                    .shift_remove_entry(name)
                    .context("Preset does not exist")?;
                presets.shift_insert(target, key, values);
            }
            Ok(())
        })
    }

    pub fn add_preset(&self, pkg: &Package, id: &str, name: &str, params: &Value) -> Result<()> {
        self.write_preset(pkg, id, name, params, None, false)
    }

    pub fn save_preset(&self, pkg: &Package, id: &str, name: &str, params: &Value) -> Result<()> {
        self.write_preset(pkg, id, name, params, None, true)
    }

    /// Passing the current inputs (even an empty map) opts into saving
    /// paths from both form sections. Omitting them saves only non-path parameters.
    pub fn write_preset(
        &self,
        pkg: &Package,
        id: &str,
        name: &str,
        params: &Value,
        inputs: Option<&Value>,
        replace: bool,
    ) -> Result<()> {
        ensure!(!name.trim().is_empty(), "A preset needs a name");
        self.edit_presets(pkg, id, |app, presets| {
            if replace && params.is_null() {
                presets.shift_remove(name);
            } else {
                ensure!(params.is_object(), "Expected parameter object");
                ensure!(
                    replace || !presets.contains_key(name),
                    "A preset with that name already exists"
                );
                let values = match inputs {
                    Some(inputs) => Self::preset_with_paths(app, params, inputs),
                    None => Self::rememberable(app, params),
                };
                presets.insert(name.to_owned(), values);
            }
            Ok(())
        })
    }

    pub fn can_save_path(field: &Value) -> bool {
        field["secret"] != true
            && field["remember"] != false
            && crate::manifest::is_path_field(field)
    }

    fn preset_with_paths(app: &Value, params: &Value, inputs: &Value) -> Value {
        let path = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
        let mut values = Self::rememberable(app, params);
        for (section, fields) in [("inputs", inputs), ("params", params)] {
            for (id, value) in crate::object(fields) {
                let field = &app[section][id];
                if !Self::can_save_path(field) {
                    continue;
                }
                let valid = if field["multiple"] == true {
                    value
                        .as_array()
                        .is_some_and(|items| !items.is_empty() && items.iter().all(path))
                } else {
                    path(value)
                };
                if valid {
                    if section == "inputs" {
                        values[INPUT_PATHS][id] = value.clone();
                    } else {
                        values[id] = value.clone();
                    }
                }
            }
        }
        values
    }

    pub(super) fn project_preset(app: &Value, values: &Value) -> Value {
        Self::preset_with_paths(app, values, &values[INPUT_PATHS])
    }

    /// Expand an app_state preset into the two form sections.
    pub fn preset_fields(mut values: Value) -> Value {
        let inputs = values
            .as_object_mut()
            .and_then(|fields| fields.shift_remove(INPUT_PATHS))
            .unwrap_or_else(|| json!({}));
        json!({"inputs":inputs, "params":values})
    }

    pub fn preset_request(&self, pkg: &Package, id: &str, name: Option<&str>) -> Result<Value> {
        let Some(name) = name else {
            return Ok(json!({"inputs":{}, "params":{}}));
        };
        let mut state = self.app_state(pkg, id)?;
        let values = state["presets"]
            .get_mut(name)
            .context("Preset does not exist")?;
        Ok(Self::preset_fields(values.take()))
    }

    pub fn preset(&self, pkg: &Package, id: &str, name: Option<&str>) -> Result<Value> {
        Ok(self.preset_request(pkg, id, name)?["params"].take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Scratch, state::read};
    use std::{path::Path, sync::Barrier, thread};

    fn fixture() -> Result<(Scratch, Store, Package)> {
        let root = Scratch::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))?;
        let store = Store::new(&root.0)?;
        let pkg = Package {
            language: Default::default(),
            root: root.0.clone(),
            development: true,
            manifest: json!({"id":"org.example.presets", "apps":{"edit":{"params":{
                "label":{}, "token":{"secret":true}, "once":{"remember":false}
            }}, "other":{}}}),
        };
        Ok((root, store, pkg))
    }

    fn names(store: &Store, pkg: &Package) -> Result<Vec<String>> {
        Ok(store.app_state(pkg, "edit")?["presets"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect())
    }

    #[test]
    fn parameter_memory_defaults_on_and_can_be_paused_without_affecting_presets() -> Result<()> {
        let (root, store, pkg) = fixture()?;
        let first = json!({"label":"first"});
        let next = json!({"label":"next"});
        store.remember(&pkg, "edit", &first)?;
        assert_eq!(store.app_state(&pkg, "edit")?["memory"], first);

        store.set_preference(Store::REMEMBER_PARAMETERS, json!(false))?;
        let reopened = Store::new(&root.0)?;
        assert_eq!(reopened.app_state(&pkg, "edit")?["memory"], json!({}));
        reopened.remember(&pkg, "edit", &next)?;
        reopened.add_preset(&pkg, "edit", "manual", &next)?;
        assert_eq!(store.preset(&pkg, "edit", Some("manual"))?, next);
        assert_eq!(store.app_state(&pkg, "edit")?["memory"], json!({}));

        reopened.set_preference(Store::REMEMBER_PARAMETERS, json!(true))?;
        assert_eq!(store.app_state(&pkg, "edit")?["memory"], first);
        store.remember(&pkg, "edit", &next)?;
        assert_eq!(reopened.app_state(&pkg, "edit")?["memory"], next);
        Ok(())
    }

    #[test]
    fn automatic_memory_excludes_new_and_previously_saved_paths() -> Result<()> {
        let (_root, store, mut pkg) = fixture()?;
        pkg.manifest["apps"]["edit"]["params"] = json!({
            "format":{"type":"string"},
            "destination":{"type":"directory","mode":"save"},
            "report":{"type":"file","mode":"save"},
            "paths":{"type":["file","directory"],"multiple":true}
        });
        let params =
            json!({"format":"pdf","destination":"out","report":"report.json","paths":["a","b"]});
        let path = store.state(&pkg);
        update(&path, |state| {
            state["apps"]["edit"]["memory"] = params.clone();
            Ok(())
        })?;
        let expected = json!({"format":"pdf"});
        assert_eq!(store.app_state(&pkg, "edit")?["memory"], expected);
        store.remember(&pkg, "edit", &params)?;
        assert_eq!(read(&path)?["apps"]["edit"]["memory"], expected);
        Ok(())
    }

    #[test]
    fn output_paths_can_be_saved_without_any_input_fields() -> Result<()> {
        let (_root, store, mut pkg) = fixture()?;
        pkg.manifest["apps"]["edit"]["params"]["report"] = json!({"type":"file","mode":"save"});
        let params = json!({"report":"report.txt","label":"Daily"});
        store.write_preset(&pkg, "edit", "report", &params, Some(&json!({})), false)?;
        assert_eq!(store.preset(&pkg, "edit", Some("report"))?, params);
        store.save_preset(&pkg, "edit", "report", &params)?;
        assert_eq!(
            store.preset(&pkg, "edit", Some("report"))?,
            json!({"label":"Daily"})
        );
        Ok(())
    }

    #[test]
    fn input_and_output_paths_are_opt_in_and_follow_the_named_preset() -> Result<()> {
        let (root, store, mut pkg) = fixture()?;
        pkg.manifest["apps"]["edit"]["inputs"] = json!({
            "file":{"type":"file"}, "dir":{"type":"directory"},
            "batch":{"type":["file","directory"],"multiple":true},
            "text":{"type":"string"}, "temporary":{"type":"file","remember":false},
            "empty":{"type":"file"}, "token":{"type":"string","secret":true}
        });
        let inputs = json!({
            "file":"notes.txt", "dir":"photos", "batch":["b.txt","folder","a.txt"],
            "text":"private", "temporary":"once.txt", "empty":"", "token":"secret",
            "retired":"old"
        });
        let fields = &mut pkg.manifest["apps"]["edit"]["params"];
        fields["destination"] = json!({"type":"directory","mode":"save"});
        fields["temporary"] = json!({"type":"file","mode":"save","remember":false});
        let params = json!({"label":"saved","once":true,"token":"secret",
            "destination":"output","temporary":"ignore.txt"});
        store.write_preset(&pkg, "edit", "paths", &params, Some(&inputs), false)?;
        store.add_preset(&pkg, "edit", "options", &params)?;
        store.move_preset(&pkg, "edit", "paths", false)?;
        store.rename_preset(&pkg, "edit", "paths", "renamed")?;
        let reopened = Store::new(&root.0)?;
        let saved = reopened.preset_request(&pkg, "edit", Some("renamed"))?;
        assert_eq!(
            saved["params"],
            json!({"label":"saved","destination":"output"})
        );
        assert_eq!(
            saved["inputs"],
            json!({
                "file":"notes.txt","dir":"photos","batch":["b.txt","folder","a.txt"]
            })
        );
        assert_eq!(
            reopened.preset_request(&pkg, "edit", Some("options"))?,
            json!({"inputs":{}, "params":{"label":"saved"}})
        );
        let state = read(&store.state(&pkg))?;
        assert!(state["apps"]["edit"]["memory"].is_null());
        assert_eq!(
            state["apps"]["edit"]["presets"]["renamed"][INPUT_PATHS],
            saved["inputs"]
        );
        // A manifest update can change types, remove fields or opt out of storage.
        pkg.manifest["apps"]["edit"]["inputs"] = json!({
            "file":{"type":"string"}, "batch":{"type":"file"}, "dir":{"type":"directory","remember":false}
        });
        assert_eq!(
            reopened.preset_request(&pkg, "edit", Some("renamed"))?["inputs"],
            json!({})
        );
        store.save_preset(&pkg, "edit", "renamed", &params)?;
        assert_eq!(
            read(&store.state(&pkg))?["apps"]["edit"]["presets"]["renamed"],
            json!({"label":"saved"})
        );
        Ok(())
    }

    #[test]
    fn preset_edits_keep_the_latest_order_and_parameter_values() -> Result<()> {
        let (root, store, pkg) = fixture()?;
        let peer = Store::new(&root.0)?;
        for name in ["z", "a", "m", "2"] {
            store.add_preset(&pkg, "edit", name, &json!({"label":name}))?;
        }
        assert_eq!(names(&peer, &pkg)?, ["z", "a", "m", "2"]);
        store.move_preset(&pkg, "edit", "z", true)?;
        store.move_preset(&pkg, "edit", "2", false)?;
        assert_eq!(names(&peer, &pkg)?, ["z", "a", "m", "2"]);
        store.move_preset(&pkg, "edit", "a", false)?;
        assert_eq!(names(&store, &pkg)?, ["z", "m", "a", "2"]);
        peer.move_preset(&pkg, "edit", "m", true)?;
        peer.rename_preset(&pkg, "edit", "z", "renamed")?;
        assert!(store.move_preset(&pkg, "edit", "z", false).is_err());
        assert!(store.rename_preset(&pkg, "edit", "m", "a").is_err());
        store.save_preset(&pkg, "edit", "a", &json!({"label":"changed"}))?;
        assert_eq!(names(&store, &pkg)?, ["m", "renamed", "a", "2"]);
        store.save_preset(&pkg, "edit", "m", &Value::Null)?;
        let reopened = Store::new(&root.0)?;
        assert_eq!(names(&reopened, &pkg)?, ["renamed", "a", "2"]);
        assert_eq!(
            reopened.preset(&pkg, "edit", Some("renamed"))?["label"],
            "z"
        );
        assert_eq!(
            reopened.preset(&pkg, "edit", Some("a"))?["label"],
            "changed"
        );
        Ok(())
    }

    #[test]
    fn adding_a_preset_checks_collisions_under_lock_and_filters_params() -> Result<()> {
        let (_root, store, pkg) = fixture()?;
        assert!(store.add_preset(&pkg, "edit", " ", &json!({})).is_err());
        assert!(store.add_preset(&pkg, "edit", "x", &Value::Null).is_err());
        let start = Barrier::new(2);
        let add = |label: &str| {
            start.wait();
            store.add_preset(
                &pkg,
                "edit",
                "x",
                &json!({
                    "label":label, "token":"secret", "once":true, "retired":42
                }),
            )
        };
        let (a, b) = thread::scope(|scope| {
            let a = scope.spawn(|| add("first"));
            let b = add("second");
            (a.join().unwrap(), b)
        });
        assert_ne!(a.is_ok(), b.is_ok());
        let (label, collision) = if a.is_ok() {
            ("first", b)
        } else {
            ("second", a)
        };
        assert_eq!(
            collision.unwrap_err().to_string(),
            "A preset with that name already exists"
        );
        let state = read(&store.state(&pkg))?;
        assert_eq!(
            state["apps"]["edit"]["presets"]["x"],
            json!({"label":label})
        );
        store.add_preset(&pkg, "other", "x", &json!({}))?;
        Ok(())
    }
}
