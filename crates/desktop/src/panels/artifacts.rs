//! Keep the history table compact. Large output lists are built on demand.
use super::*;
use std::{cell::RefCell, rc::Rc};

pub(super) fn count_button(
    index: usize,
    record: &Value,
    owner: &Entity<Tasks>,
    cx: &App,
) -> Option<Button> {
    let count = array(&record["artifacts"]).len();
    if count == 0 {
        return None;
    }

    let owner = owner.downgrade();
    let run = text(&record["runId"]);
    Some(
        Button::new(("artifact-count", index))
            .ghost()
            .h(px(32.))
            .min_w(px(36.))
            .px_2()
            .label(count.to_string())
            .text_color(emphasis(cx))
            .accessibility_label(format!("{} ({count})", t("Outputs")))
            .tooltip(t("View artifacts"))
            .on_click(move |_, w, cx| {
                let Some(tasks) = owner.upgrade() else { return };
                let Some(row) = tasks
                    .read(cx)
                    .records
                    .iter()
                    .find(|row| row["runId"] == run)
                else {
                    return;
                };
                let paths = array(&row["artifacts"])
                    .iter()
                    .filter_map(Value::as_str)
                    .map(PathBuf::from)
                    .collect();
                open(paths, w, cx);
            }),
    )
}

struct Output {
    path: PathBuf,
    available: Option<bool>,
}

// Check only rows requested by the virtual list. A new dialog gets a fresh cache.
#[derive(Default)]
struct Availability {
    paths: HashMap<PathBuf, Option<bool>>,
}

impl Availability {
    fn lookup(&mut self, path: &Path, queue: impl FnOnce(PathBuf)) -> Option<bool> {
        if !path.is_absolute() {
            return Some(false);
        }
        *self.paths.entry(path.into()).or_insert_with_key(|p| {
            queue(p.clone());
            None
        })
    }
}

impl Output {
    fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    fn actions(self, index: usize) -> Div {
        let open_path = self.path.clone();
        h_flex()
            .flex_shrink_0()
            .gap_1()
            .child(
                task_action(("open-output", index), Glyph::ExternalLink, t("Open"))
                    .disabled(self.available != Some(true))
                    .on_click(move |_, _, cx| cx.open_with_system(&open_path)),
            )
            .child(
                task_action(
                    ("reveal-output", index),
                    Glyph::FolderOpen,
                    t("Show in folder"),
                )
                .disabled(self.available != Some(true))
                .on_click(move |_, _, cx| cx.reveal_path(&self.path)),
            )
    }
}

fn open(paths: Arc<[PathBuf]>, w: &mut Window, cx: &mut App) {
    let cache = Rc::new(RefCell::new(Availability::default()));
    let weak = Rc::downgrade(&cache);
    let window = w.window_handle();
    let (tx, rx) = smol::channel::unbounded::<PathBuf>();
    // Bound the number of outstanding filesystem calls even when scrolling fast.
    for _ in 0..4 {
        let (weak, rx) = (weak.clone(), rx.clone());
        cx.spawn(async move |cx| {
            while let Ok(path) = rx.recv().await {
                if weak.strong_count() == 0 {
                    break;
                }
                let (exists, path) = smol::unblock(move || (path.exists(), path)).await;
                let Some(cache) = weak.upgrade() else { break };
                cache.borrow_mut().paths.insert(path, Some(exists));
                let _ = window.update(cx, |_, w, _| w.refresh());
            }
        })
        .detach();
    }
    let title = format!("{} ({})", t("Outputs"), paths.len());
    let width = (w.bounds().size.width - px(48.)).min(px(640.));
    let height = (w.bounds().size.height - px(212.)).min(px(58. * paths.len().min(8) as f32));
    drop(dialog::prompt(&title, "").choose(
        w,
        cx,
        t("Close"),
        move |dialog, footer, _: &dialog::Reply<()>, _| {
            let files = paths.clone();
            let (cache, tx) = (cache.clone(), tx.clone());
            let list = uniform_list("history-outputs", files.len(), move |range, _, cx| {
                range
                    .map(|index| {
                        let path = files[index].clone();
                        let available = cache.borrow_mut().lookup(&path, |p| {
                            let _ = tx.try_send(p);
                        });
                        let file = Output { path, available };
                        let full = file.path.display().to_string();
                        let name =
                            ui::one_line(("output-name", index), file.name(), full.clone(), cx)
                                .flex_1()
                                .text_size(px(14.))
                                .text_color(cx.theme().foreground)
                                .font_weight(FontWeight::MEDIUM)
                                .text_ellipsis_middle();
                        h_flex()
                            .h(px(58.))
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .px_1()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(h_flex().gap_2().child(name).when(
                                        file.available == Some(false),
                                        |v| {
                                            v.child(
                                                note(t("File unavailable"), cx)
                                                    .flex_shrink_0()
                                                    .text_color(cx.theme().warning),
                                            )
                                        },
                                    ))
                                    .child(ui::path_line(("output-location", index), full, cx)),
                            )
                            .child(file.actions(index))
                    })
                    .collect()
            })
            .w_full()
            .h(height);
            dialog.w(width).child(list).footer(footer)
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::{Availability, Path};

    #[test]
    fn repeated_rows_share_pending_and_completed_checks() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut cache = Availability::default();
        let mut queued = Vec::new();
        for _ in 0..50 {
            for path in [root.join("deleted-output.mp4"), root.to_owned()] {
                assert_eq!(cache.lookup(&path, |p| queued.push(p)), None);
            }
        }
        assert_eq!(queued.len(), 2);
        for path in queued {
            let available = Some(path.exists());
            cache.paths.insert(path.clone(), available);
            assert_eq!(cache.lookup(&path, |_| panic!()), available);
        }
        assert_eq!(
            cache.lookup(Path::new("relative.txt"), |_| panic!()),
            Some(false)
        );
    }
}
