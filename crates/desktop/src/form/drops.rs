use super::*;
use std::collections::HashSet;

const DROP_GROUP: &str = "path-drop";

fn input_target(section: &str, spec: &Value) -> bool {
    section == "inputs" && manifest::is_path_field(spec) && spec["mode"] != "save"
}

/// The whole field accepts the drop, but only the editor gets an outline.
/// The extra group gives GPUI a non-occluding hitbox for group_drag_over.
pub(super) fn outline(multiple: bool, cx: &App) -> Div {
    let frame = || div().absolute().inset_0().rounded(ui::CONTROL_RADIUS);
    let indicator = |invalid: bool, color: Hsla| {
        frame()
            .group("path-drop-outline")
            .can_drop(move |value, _, _| {
                value.downcast_ref::<ExternalPaths>().is_some_and(|paths| {
                    let count = paths.paths().len();
                    let too_many = !multiple && count > 1;
                    count > 0 && too_many == invalid
                })
            })
            .group_drag_over::<ExternalPaths>(DROP_GROUP, |s| {
                s.border(px(1.5)).border_dashed().border_color(color)
            })
    };
    frame()
        .when(!multiple, |d| {
            // Cover the solid focus border in the gaps between the dashes.
            d.child(
                frame()
                    .group("path-drop-edge")
                    .group_drag_over::<ExternalPaths>(DROP_GROUP, |s| {
                        s.border_1().border_color(cx.theme().background)
                    }),
            )
            .child(indicator(true, cx.theme().danger))
        })
        .child(indicator(false, cx.theme().ring))
}

fn path_key(path: &str) -> PathBuf {
    #[cfg(windows)]
    let path = path.replace('/', "\\").to_lowercase();
    PathBuf::from(path)
}

// A batch has either a single root or an ordered list of files. Switching
// between them replaces the selection; consecutive file picks still append.
fn batch_paths(
    spec: Value,
    current: Option<&Value>,
    paths: Vec<PathBuf>,
) -> anyhow::Result<Vec<String>> {
    let folder = paths.iter().any(|path| path.is_dir());
    anyhow::ensure!(
        !folder || paths.len() == 1,
        "Choose one folder or a list of files."
    );
    let existing = current.filter(|value| {
        !folder
            && !value[0]
                .as_str()
                .is_some_and(|path| Path::new(path).is_dir())
    });
    checked_paths(spec, existing, paths)
}

/// Check a batch without changing the current selection. Existing paths can
/// be relative or temporarily unavailable, so only probe the incoming files.
fn checked_paths(
    mut spec: Value,
    current: Option<&Value>,
    paths: Vec<PathBuf>,
) -> anyhow::Result<Vec<String>> {
    anyhow::ensure!(!paths.is_empty(), "expected a nonempty path");
    let multiple = spec["multiple"] == true;
    anyhow::ensure!(multiple || paths.len() == 1, "above maxItems (1)");
    let mut incoming = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        let path = path
            .into_os_string()
            .into_string()
            .map_err(|_| anyhow::anyhow!("path is missing or has the wrong type"))?;
        if seen.insert(path_key(&path)) {
            incoming.push(path);
        }
    }
    if !multiple {
        manifest::validate_value(&spec, &json!(incoming[0]), false)?;
        return Ok(incoming);
    }
    // Users can satisfy the minimum over several drops.
    if let Some(object) = spec.as_object_mut() {
        object.remove("minItems");
    }
    manifest::validate_value(&spec, &json!(incoming), false)?;
    seen.clear();
    let mut items = Vec::new();
    for path in current
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if seen.insert(path_key(path)) {
            items.push(path.to_owned());
        }
    }
    items.extend(
        incoming
            .into_iter()
            .filter(|path| seen.insert(path_key(path))),
    );
    if let Some(max) = spec["maxItems"].as_u64() {
        anyhow::ensure!(items.len() as u64 <= max, "above maxItems ({max})");
    }
    Ok(items)
}

impl Form {
    pub(super) fn drop_target(
        &self,
        ix: usize,
        wrap: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let field = &self.fields[ix];
        if !input_target(field.section, &field.spec) {
            // Save destinations share the input outline but keep their picker semantics.
            return wrap
                .when(field.is_input_or_destination(), |d| d.group(DROP_GROUP))
                .on_drop(cx.listener(move |s, paths: &ExternalPaths, w, cx| {
                    s.fields[ix].put_paths(paths.paths().to_vec(), w, cx)
                }));
        }
        if self.busy()
            || self.reloading.is_some()
            || self.close_pending
            || !matches!(field.control, Control::Files(_) | Control::Edit(_))
        {
            return wrap;
        }
        let id = field.id.clone();
        wrap.group(DROP_GROUP)
            .on_drop(cx.listener(move |s, paths: &ExternalPaths, w, cx| {
                if !paths.paths().is_empty() && s.accepts_drop(ix, &id, w, cx) {
                    s.queue_drop(ix, id.clone(), paths.paths().to_vec(), w, cx);
                }
            }))
    }

    pub(super) fn accepts_drop(&self, ix: usize, id: &str, w: &mut Window, cx: &mut App) -> bool {
        !self.busy()
            && self.reloading.is_none()
            && !self.close_pending
            && !w.has_active_dialog(cx)
            && (!self.inputs_collapsed || self.result.final_value.is_null())
            && self.fields.get(ix).is_some_and(|f| {
                f.id == id
                    && input_target(f.section, &f.spec)
                    && f.visible(self.snapshot(cx).when[ix])
            })
    }

    pub(super) fn queue_drop(
        &mut self,
        ix: usize,
        id: String,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // File metadata can require network I/O. Serialize drops in arrival
        // order, and discard pending work when Form::load replaces the fields.
        self.generation += 1;
        let generation = self.generation;
        let batch = self.batch_input(ix);
        let prior = self.drop_task.take();
        let task = cx.spawn_in(w, async move |weak, cx| {
            if let Some((_, task)) = prior {
                task.await;
            }
            let Ok((spec, before)) = weak.update_in(cx, |s, _, cx| {
                let field = &s.fields[ix];
                (field.spec.clone(), field.value(cx))
            }) else {
                return;
            };
            let (before, checked) = smol::unblock(move || {
                let checked = if batch {
                    batch_paths(spec, before.as_ref(), paths)
                } else {
                    checked_paths(spec, before.as_ref(), paths)
                };
                (before, checked)
            })
            .await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.drop_task.as_ref().is_some_and(|(n, _)| *n == generation) {
                    s.drop_task = None;
                    cx.notify();
                }
                if !s.accepts_drop(ix, &id, w, cx) || s.fields[ix].value(cx) != before {
                    return;
                }
                let field = &mut s.fields[ix];
                match checked {
                    Ok(paths) => {
                        if let [path] = paths.as_slice() {
                            s.paths.invalidate(path);
                        }
                        field.stale = None;
                        field.issue = None;
                        match &mut field.control {
                            Control::Files(items) => *items = paths,
                            Control::Edit(input) => input.update(cx, |i, cx| {
                                i.set_value(paths.into_iter().next().unwrap(), w, cx)
                            }),
                            _ => return,
                        }
                    }
                    Err(error) => field.issue = Some((before, validation_message(&error))),
                }
                cx.notify();
            });
        });
        self.drop_task = Some((generation, task));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{checked_paths, input_target};
    use serde_json::json;
    use std::path::Path;

    const ROOT: &str = env!("CARGO_MANIFEST_DIR");

    #[test]
    fn only_existing_input_path_fields_use_checked_drops() {
        let file = json!({"type":"file"});
        assert!(input_target("inputs", &file));
        assert!(input_target(
            "inputs",
            &json!({"type":["file", "directory"]})
        ));
        assert!(!input_target("params", &file));
        assert!(!input_target("settings", &file));
        assert!(!input_target(
            "inputs",
            &json!({"type":"file", "mode":"save"})
        ));
        assert!(!input_target("inputs", &json!({"type":"string"})));
    }

    #[test]
    fn single_drops_match_count_type_existence_and_filters() {
        let file = json!({"type":"file","filters":[{"extensions":["TOML"]}]});
        let root = Path::new(ROOT);
        let cargo = root.join("Cargo.toml");
        let source = root.join("src/form.rs");
        let previous = json!(source);
        let check = |paths| checked_paths(file.clone(), Some(&previous), paths);
        assert_eq!(
            check(vec![cargo.clone()]).unwrap(),
            [cargo.to_str().unwrap()]
        );
        assert!(check(vec![]).is_err());
        assert!(check(vec![cargo.clone(), cargo.clone()]).is_err());
        assert!(check(vec![source]).is_err());
        assert!(check(vec![root.into()]).is_err());
        assert!(check(vec![root.join("absent.toml")]).is_err());
        assert!(check(vec!["Cargo.toml".into()]).is_err());
        let directory = json!({"type":"directory"});
        assert!(checked_paths(directory.clone(), None, vec![root.into()]).is_ok());
        assert!(checked_paths(directory, None, vec![cargo]).is_err());
    }

    #[test]
    fn multiple_drops_keep_first_seen_order_and_reject_a_bad_batch() {
        let root = Path::new(ROOT);
        let first = root.join("src/form.rs");
        let second = root.join("src/lib.rs");
        let third = root.join("src/document.rs");
        let files =
            json!({"type":"file","multiple":true,"minItems":2,"maxItems":3,"extensions":["rs"]});
        let initial =
            checked_paths(files.clone(), None, vec![third.clone(), third.clone()]).unwrap();
        let previous = json!(initial);
        let check = |paths| checked_paths(files.clone(), Some(&previous), paths);
        let merged = check(vec![
            second.clone(),
            third.clone(),
            first.clone(),
            second.clone(),
        ])
        .unwrap();
        assert_eq!(json!(merged), json!([third, second, first]));
        assert!(check(vec![first.clone(), root.join("Cargo.toml")]).is_err());
        assert!(check(vec![first.clone(), second.clone(), root.join("src/ui.rs")]).is_err());
        let missing = root.join("src/nonexistent.rs");
        assert!(checked_paths(files, Some(&json!([missing])), vec![missing]).is_err());
        let mixed = json!({"type":["file","directory"],"multiple":true,"extensions":["rs"]});
        let selected = checked_paths(mixed, None, vec![first.clone(), root.into()]).unwrap();
        assert_eq!(json!(selected), json!([first, root]));
    }

    #[test]
    fn batch_sources_switch_between_a_root_and_a_file_list() {
        let root = Path::new(ROOT);
        let a = root.join("src/form.rs");
        let b = root.join("src/lib.rs");
        let spec = json!({"type":["file","directory"],"multiple":true,"extensions":["rs"]});
        let add = |before, paths| super::batch_paths(spec.clone(), Some(&before), paths);
        assert_eq!(
            json!(add(json!([a]), vec![b.clone()]).unwrap()),
            json!([a, b])
        );
        assert_eq!(
            json!(add(json!([a, b]), vec![root.into()]).unwrap()),
            json!([root])
        );
        assert_eq!(
            json!(add(json!([root]), vec![a.clone()]).unwrap()),
            json!([a])
        );
        assert!(add(json!([b]), vec![root.into(), a]).is_err());
        assert!(add(json!([]), vec![root.into(), root.join("src")]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn path_identity_ignores_windows_case_and_separators() {
        assert_eq!(
            super::path_key("C:/Video/A.MP4"),
            super::path_key(r"c:\video\a.mp4")
        );
    }
}
