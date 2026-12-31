//! Live conditions must never wait for filesystem I/O on the window thread.
use super::*;
use std::{collections::HashSet, fs::FileType};

enum Lookup {
    Pending(u64),
    // A missing or inaccessible path is also a completed lookup.
    Ready(Option<FileType>),
}

#[derive(Default)]
pub(super) struct PathCache {
    entries: HashMap<String, Lookup>,
    generation: u64,
}

impl PathCache {
    fn matches(&self, condition: &Value, values: &Value, needed: &mut HashSet<String>) -> bool {
        let mut pending = false;
        let matched = manifest::matches_with(condition, values, &mut |path| {
            if !needed.contains(path) {
                needed.insert(path.to_owned());
            }
            match self.entries.get(path) {
                Some(Lookup::Ready(kind)) => *kind,
                _ => {
                    pending = true;
                    None
                }
            }
        });
        // In particular, don't enable a negated condition on an unknown path.
        matched && !pending
    }

    fn reconcile(&mut self, needed: HashSet<String>) -> Vec<(String, u64)> {
        self.entries.retain(|path, _| needed.contains(path));
        let mut queries = Vec::new();
        for path in needed {
            if !self.entries.contains_key(&path) {
                self.generation += 1;
                self.entries
                    .insert(path.clone(), Lookup::Pending(self.generation));
                queries.push((path, self.generation));
            }
        }
        queries
    }

    pub(super) fn pending(&self) -> bool {
        self.entries
            .values()
            .any(|v| matches!(v, Lookup::Pending(_)))
    }

    fn current(&self, path: &str, generation: u64) -> bool {
        matches!(self.entries.get(path), Some(Lookup::Pending(n)) if *n == generation)
    }

    fn finish(&mut self, path: String, generation: u64, kind: Option<FileType>) -> bool {
        if !self.current(&path, generation) {
            return false;
        }
        self.entries.insert(path, Lookup::Ready(kind));
        true
    }

    pub(super) fn invalidate(&mut self, path: &str) {
        self.entries.remove(path);
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

pub(super) struct Snapshot {
    pub values: Value,
    pub when: Vec<bool>,
    pub missing: Vec<String>,
}

impl Snapshot {
    pub(super) fn into_request(mut self) -> Value {
        self.values.as_object_mut().unwrap().remove("settings");
        self.values
    }
}

impl Form {
    pub(super) fn snapshot(&self, cx: &App) -> Snapshot {
        self.evaluate(cx, &mut HashSet::new())
    }

    fn evaluate(&self, cx: &App, paths: &mut HashSet<String>) -> Snapshot {
        let mut values = json!({"inputs":{},"params":{},"settings":self.settings});
        for f in &self.fields {
            if let Some(value) = f.value(cx) {
                values[f.section][&f.id] = value;
            }
        }
        let mut when = vec![false; self.fields.len()];
        // A condition can transitively hide other fields. Keep the last pass
        // for rendering and providers, including derives that can unhide a field.
        loop {
            let mut changed = false;
            for (ix, f) in self.fields.iter().enumerate() {
                when[ix] = self.paths.matches(&f.spec["when"], &values, paths);
                if !f.visible(when[ix])
                    && values[f.section]
                        .as_object_mut()
                        .is_some_and(|m| m.remove(&f.id).is_some())
                {
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let missing = if self.id == SETTINGS {
            Vec::new()
        } else {
            mocubie_core::missing_groups_with(self.entry(), &self.binding, |condition| {
                self.paths.matches(condition, &values, paths)
            })
        };
        Snapshot {
            values,
            when,
            missing,
        }
    }

    // A shortcut can submit an edit before the next render. Reconcile on both paths.
    pub(super) fn refresh_snapshot(&mut self, cx: &mut Context<Self>) -> Snapshot {
        let mut needed = HashSet::new();
        let snapshot = self.evaluate(cx, &mut needed);
        // An edit releases the Run button even if the old share is offline.
        if self
            .validation
            .as_ref()
            .is_some_and(|(draft, _)| *draft != snapshot.values)
        {
            self.validation = None;
        }
        for (path, generation) in self.paths.reconcile(needed) {
            cx.spawn(async move |weak, cx| {
                // Coalesce edits before contacting a potentially slow network share.
                smol::Timer::after(Duration::from_millis(120)).await;
                if !weak
                    .update(cx, |s, _| s.paths.current(&path, generation))
                    .unwrap_or(false)
                {
                    return;
                }
                let (path, kind) = smol::unblock(move || {
                    let kind = std::fs::metadata(&path).ok().map(|m| m.file_type());
                    (path, kind)
                })
                .await;
                let _ = weak.update(cx, |s, cx| {
                    if s.paths.finish(path, generation, kind) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::{FileType, HashSet, Path, PathCache, Value, json};

    fn file_type(name: &str) -> FileType {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(name)
            .metadata()
            .unwrap()
            .file_type()
    }

    #[test]
    fn redraws_share_one_lookup_across_fields_and_component_requirements() {
        let mut cache = PathCache::default();
        let values = json!({"inputs":{"source":"example.MKV"}});
        let single = json!({"field":"inputs.source","kind":"file"});
        let batch = json!({"field":"inputs.source","kind":"directory"});
        let entry = json!({"requires":[{"group":"video","when":{"all":[single,
            {"field":"inputs.source","extension":"mkv"}]}}]});
        // The subtitle form has one single-file field and seven batch fields.
        let render = |cache: &mut PathCache, ready| {
            let mut paths = HashSet::new();
            for _ in 0..2 {
                assert_eq!(cache.matches(&single, &values, &mut paths), ready);
                for _ in 0..7 {
                    assert!(!cache.matches(&batch, &values, &mut paths));
                }
            }
            let missing = mocubie_core::missing_groups_with(&entry, &Value::Null, |condition| {
                cache.matches(condition, &values, &mut paths)
            });
            assert_eq!(missing == ["video"], ready);
            cache.reconcile(paths)
        };
        let queries = render(&mut cache, false);
        assert_eq!(queries.len(), 1);
        let (path, generation) = queries.into_iter().next().unwrap();
        assert!(cache.pending());
        for _ in 0..100 {
            assert!(render(&mut cache, false).is_empty());
        }
        assert!(cache.finish(path, generation, Some(file_type("Cargo.toml"))));
        assert!(!cache.pending());
        for _ in 0..100 {
            assert!(render(&mut cache, true).is_empty());
        }
    }

    #[test]
    fn stale_replies_cannot_overwrite_a_reselected_path_or_a_reloaded_form() {
        let mut cache = PathCache::default();
        let select = |cache: &mut PathCache, path: &str| {
            cache
                .reconcile(HashSet::from([path.to_owned()]))
                .pop()
                .unwrap()
                .1
        };
        let first = select(&mut cache, "a");
        let second = select(&mut cache, "b");
        assert!(!cache.current("a", first));
        let third = select(&mut cache, "a");
        assert!(!cache.finish("a".into(), first, None));
        assert!(!cache.finish("b".into(), second, None));
        assert!(cache.current("a", third));
        cache.clear();
        let fourth = select(&mut cache, "a");
        assert!(!cache.finish("a".into(), third, None));
        assert!(cache.finish("a".into(), fourth, Some(file_type("src"))));
        assert!(cache.matches(
            &json!({"field":"params.folder","kind":"directory"}),
            &json!({"params":{"folder":"a"}}),
            &mut HashSet::new()
        ));
    }

    #[test]
    fn inaccessible_paths_do_not_poll_and_can_be_retried() {
        let mut cache = PathCache::default();
        let values = json!({"settings":{"path":"missing.txt"}});
        let clause = json!({"not":{"field":"settings.path","extension":"txt"}});
        let mut paths = HashSet::new();
        assert!(!cache.matches(&clause, &values, &mut paths));
        let (path, generation) = cache.reconcile(paths).pop().unwrap();
        assert!(cache.finish(path.clone(), generation, None));
        let mut paths = HashSet::new();
        assert!(cache.matches(&clause, &values, &mut paths));
        assert!(cache.reconcile(paths).is_empty());
        cache.invalidate(&path);
        assert_eq!(cache.reconcile(HashSet::from([path])).len(), 1);
        assert!(cache.reconcile(HashSet::new()).is_empty());
        assert!(!cache.pending());
    }
}
