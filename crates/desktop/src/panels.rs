use super::*;
use component::menu::DropdownMenu;
use mocubie_core::ExternalRun;
use schedule::{Counts, Limits, Phase};

enum ActiveTask<'a> {
    Desktop(Entity<Form>),
    Cli(&'a ExternalRun),
}

// Leave room for the run log and the optional reopen action.
const HISTORY_ACTIONS: Pixels = px(68.);

fn artifact_column() -> Div {
    h_flex().w(px(64.)).flex_shrink_0().justify_center()
}

fn history_duration(ms: u64) -> String {
    match ms / 1_000 {
        0 => format!("{ms} ms"),
        secs @ 1..60 => format!("{secs} s"),
        secs @ 60..3_600 => format!("{:02}:{:02}", secs / 60, secs % 60),
        secs => results::duration(secs),
    }
}

pub struct Tasks {
    focus: FocusHandle,
    caption: &'static str,
    store: Store,
    history: bool,
    records: Vec<Value>,
    names: names::TaskNames,
    lookup: Option<Task<()>>,
    loading: bool,
    error: Option<String>,
}

// The running form already notifies its own window. Only the active list
// displays progress. The history tab and library badge need count changes.
pub(super) fn task_changed(cx: &mut App, count_changed: bool) {
    let desktop = cx.global::<Desktop>();
    let tasks = desktop.tasks.as_ref().and_then(|(_, weak)| weak.upgrade());
    let library = desktop.library.as_ref().and_then(WeakEntity::upgrade);
    if let Some(view) = tasks
        && (count_changed || !view.read(cx).history)
    {
        cx.notify(view.entity_id());
    }
    if count_changed && let Some(view) = library {
        cx.notify(view.entity_id());
    }
}

fn task_action(id: impl Into<ElementId>, glyph: Glyph, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .size(px(32.))
        .icon(icon(glyph))
        .accessibility_label(label)
        .tooltip(label)
}

pub fn tasks(store: Store, history: bool, cx: &mut App) {
    if history {
        cx.global_mut::<Desktop>().recovered = 0;
        task_changed(cx, true);
    }
    if let Some((h, weak)) = cx.global::<Desktop>().tasks.clone()
        && let Some(view) = weak.upgrade()
        && h.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        view.update(cx, |s, cx| {
            s.history = history;
            s.reload(cx);
            cx.notify()
        });
        return;
    }
    sizing::TASKS
        .open(t("Task center"), cx, move |w, cx| {
            let view = cx.new(|cx: &mut Context<Tasks>| {
                cx.observe_window_activation(w, |s, w, cx| {
                    if w.is_window_active() && s.history {
                        s.reload(cx);
                        cx.notify()
                    }
                })
                .detach();
                let focus = cx.focus_handle();
                w.focus(&focus, cx);
                let mut s = Tasks {
                    focus,
                    caption: t("Task center"),
                    store,
                    history,
                    records: vec![],
                    names: Default::default(),
                    lookup: None,
                    loading: false,
                    error: None,
                };
                s.reload(cx);
                s
            });
            cx.global_mut::<Desktop>().tasks = Some((w.window_handle(), view.downgrade()));
            view
        })
        .detach_and_log_err(cx)
}
impl Tasks {
    fn cli_row(&self, run: &ExternalRun, cx: &App) -> Stateful<Div> {
        let id = run.run_id.clone();
        let app = run.app_id.as_deref().unwrap_or(t("Command-line task"));
        let name = self.names.installed.get(app).map_or(app, String::as_str);
        let status = Phase::from(run).label();
        v_flex()
            .id(SharedString::from(id.clone()))
            .w_full()
            .flex_shrink_0()
            .gap_2()
            .p_4()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_3()
                    .child(icon(Glyph::SquareTerminal))
                    .child(
                        ui::one_line("cli-app", name.to_owned(), app.to_owned(), cx)
                            .flex_1()
                            .text_size(px(16.))
                            .text_color(cx.theme().foreground)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(badge("CLI", cx))
                    .child(
                        task_action("copy-id", Glyph::Copy, t("Copy run ID")).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()))
                            },
                        ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_shrink_0().child(status))
                    .when(run.gpu, |v| {
                        v.child(
                            note(
                                t(if run.position.is_some() {
                                    "GPU requested"
                                } else {
                                    "GPU reserved"
                                }),
                                cx,
                            )
                            .flex_shrink_0(),
                        )
                    })
                    .child(
                        ui::one_line("cli-id", run.run_id.clone(), run.run_id.clone(), cx).flex_1(),
                    ),
            )
    }

    fn row(&self, index: usize, compact: bool, owner: &Entity<Self>, cx: &App) -> Div {
        let record = &self.records[index];
        let id = text(&record["appId"]);
        let resolved = self.names.resolve(record);
        let name = resolved.unwrap_or(&id).to_owned();
        let development = record["development"] == true;
        let status = text(&record["status"]);
        let interrupted = status == "interrupted";
        let reopen = interrupted && !development && resolved.is_some();
        let color = match status.as_str() {
            "success" => emphasis(cx),
            "failed" => cx.theme().danger,
            "partial" | "interrupted" => cx.theme().warning,
            _ => cx.theme().muted_foreground,
        };
        let end = record["endedAt"]
            .as_i64()
            .and_then(|n| jiff::Timestamp::from_second(n).ok())
            .map(|ts| {
                ts.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        let elapsed = record["durationMs"]
            .as_u64()
            .map(history_duration)
            .unwrap_or_else(|| "—".to_owned());
        let end = if interrupted { "—".to_owned() } else { end };
        let queued = record["queueMs"].as_u64().filter(|ms| *ms > 0);
        let times = v_flex()
            .w(px(118.))
            .flex_shrink_0()
            .child(note(elapsed, cx))
            .when_some(queued, |v, ms| {
                let label = format!("{} {}", t("Queue time"), history_duration(ms));
                v.child(ui::one_line(("queued", index), label.clone(), label, cx))
            });
        let artifacts = artifacts::count_button(index, record, owner, cx);
        let run_id = text(&record["runId"]);
        let log_owner = owner.downgrade();
        let log_title = name.clone();
        let mut details = if name == id {
            id.clone()
        } else {
            format!("{name}\n{id}")
        };
        if compact && !interrupted && !end.is_empty() {
            details.push_str(&format!("\n{}  {end}", t("Ended")));
        }
        let mut title = v_flex().min_w_0().flex_1().child(
            h_flex()
                .gap_2()
                .when(development, |v| {
                    v.child(
                        ui::development_mark(
                            ("history-dev-mark", index),
                            cx.theme().muted_foreground,
                        )
                        .test_support(),
                    )
                })
                .child(
                    ui::one_line(("task-name", index), name.clone(), details, cx)
                        .test_support()
                        .role(Role::Label)
                        .aria_label(name)
                        .text_color(cx.theme().foreground)
                        .text_size(ui::BODY_SIZE)
                        .font_weight(FontWeight::MEDIUM),
                )
                .when(record["gpu"] == true, |v| {
                    v.child(note("GPU", cx).flex_shrink_0())
                }),
        );
        let owner = owner.downgrade();
        if interrupted {
            title = title.child(
                note(
                    t(if record["phase"] == "waiting" {
                        "Interrupted while waiting"
                    } else {
                        "Interrupted during execution"
                    }),
                    cx,
                )
                .truncate(),
            );
        }
        h_flex()
            .w_full()
            .px_4()
            .gap_3()
            .h(px(58.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(title)
            .child(artifact_column().children(artifacts))
            .child(
                div()
                    .id(("task-status", index))
                    .test_support()
                    .role(Role::Label)
                    .aria_label(t(&status).to_owned())
                    .w(px(80.))
                    .flex_shrink_0()
                    .text_color(color)
                    .child(t(&status).to_owned()),
            )
            .child(times)
            .when(!compact, |v| {
                v.child(note(end, cx).w(px(126.)).flex_shrink_0())
            })
            .child(
                h_flex()
                    .w(HISTORY_ACTIONS)
                    .flex_shrink_0()
                    .justify_end()
                    .gap_1()
                    .child(
                        task_action(("view-log", index), Glyph::ScrollText, t("View run log"))
                            .disabled(run_id.is_empty())
                            .on_click(move |_, w, cx| {
                                let Some(view) = log_owner.upgrade() else {
                                    return;
                                };
                                results::archive::open(
                                    view.read(cx).store.clone(),
                                    run_id.clone(),
                                    &log_title,
                                    w,
                                    cx,
                                );
                            }),
                    )
                    .when(reopen, |v| {
                        v.child(
                            task_action(("reopen", index), Glyph::RotateCcw, t("Reopen app"))
                                .on_click(move |_, _, cx| {
                                    let Some((pkg, app)) = id.split_once('/') else {
                                        return;
                                    };
                                    let _ = owner.update(cx, |tasks, cx| {
                                        match tasks.store.get(pkg).and_then(|p| {
                                            p.entry(app)?;
                                            Ok(p)
                                        }) {
                                            Ok(p) => form::open(
                                                tasks.store.clone(),
                                                p,
                                                app.into(),
                                                json!({}),
                                                true,
                                                cx,
                                            ),
                                            Err(e) => {
                                                tasks.error = Some(e.to_string());
                                                cx.notify();
                                            }
                                        }
                                    });
                                }),
                        )
                    }),
            )
    }
}
impl Render for Tasks {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let caption = t("Task center");
        if self.caption != caption {
            self.caption = caption;
            w.set_window_title(caption);
        }
        let active = schedule::active_count(cx);
        let unavailable = cx.global::<Desktop>().external.is_none();
        let scope = t(if unavailable {
            "Command-line tasks are temporarily unavailable."
        } else {
            "Command-line tasks are read-only. Use mocubie cancel RUN_ID to stop one."
        });
        let active_label = h_flex().gap_1().child(t("Active tasks")).child(
            div()
                .min_w(px(28.))
                .text_center()
                .child(format!("({active})")),
        );
        let tabs = h_flex()
            .id("task-tabs")
            .role(Role::TabList)
            .gap_1()
            .child(
                ui::header_tab("active", active_label, !self.history, w, cx)
                    .tooltip(move |w, cx| {
                        component::tooltip::Tooltip::new(scope)
                            .max_w(px(360.))
                            .build(w, cx)
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.history = false;
                        cx.notify()
                    }))
                    .test_support(),
            )
            .child(
                ui::header_tab("history", t("History"), self.history, w, cx)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.history = true;
                        cx.global_mut::<Desktop>().recovered = 0;
                        task_changed(cx, true);
                        s.reload(cx);
                        cx.notify()
                    }))
                    .test_support(),
            );
        #[cfg(target_os = "macos")]
        let tabs = ui::header_tools("task-tools", h_flex().child(tabs), w, cx);
        // Center the 260pt tab strip, keeping 200pt for the Mac traffic lights
        // and caption when the window is too narrow for symmetric insets.
        // Only the tabs intercept pointer events over the draggable title bar.
        let bar = div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .child(title_bar(cx).child(heading(caption)))
            .child(
                h_flex()
                    .absolute()
                    .inset_0()
                    .justify_center()
                    .when(cfg!(target_os = "macos"), |row| {
                        row.pl((px(660.) - w.bounds().size.width).max(px(0.)))
                    })
                    .child(tabs),
            );
        let empty = |glyph, message: &'static str, cx: &App| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    icon(glyph)
                        .size(px(32.))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(note(message, cx))
        };
        let mut body = panel(cx).flex_1().mx_2().mb_2().overflow_hidden();
        if self.history {
            body = body.child(
                h_flex()
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .child(if let Some(error) = &self.error {
                        ui::feedback("tasks-error", error.clone(), true, cx).into_any_element()
                    } else {
                        note(t("Last 30 days"), cx).into_any_element()
                    })
                    .child(div().flex_1())
                    .child(
                        task_action("refresh", Glyph::RefreshCw, t("Refresh")).on_click(
                            cx.listener(|s, _, _, cx| {
                                s.reload(cx);
                                cx.notify()
                            }),
                        ),
                    )
                    .child(
                        task_action("clear", Glyph::BrushCleaning, t("Clear history"))
                            .disabled(self.records.is_empty())
                            .on_click(cx.listener(|_, _, w, cx| {
                                let answer = dialog::prompt(
                                    t("Clear history?"),
                                    t("Your files and log files will be kept."),
                                )
                                .confirm(
                                    w,
                                    cx,
                                    t("Clear history"),
                                    dialog::Danger,
                                );
                                cx.spawn(async move |weak, cx| {
                                    if answer.await {
                                        let _ = weak.update(cx, |s, cx| {
                                            match s.store.clear_history() {
                                                Ok(()) => {
                                                    s.lookup = None;
                                                    s.loading = false;
                                                    s.records.clear();
                                                    library::history_changed(cx);
                                                }
                                                Err(e) => s.error = Some(e.to_string()),
                                            }
                                            cx.notify()
                                        });
                                    }
                                })
                                .detach()
                            })),
                    ),
            );

            if self.records.is_empty() {
                body = body.child(empty(
                    Glyph::RotateCcwClock,
                    t(if self.loading {
                        "Checking…"
                    } else {
                        "No completed runs"
                    }),
                    cx,
                ))
            } else {
                let entity = cx.entity();
                let compact = w.bounds().size.width < px(740.);
                body = body.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .gap_3()
                        .px_4()
                        .py_2()
                        .bg(surface(cx))
                        .border_y_1()
                        .border_color(cx.theme().border)
                        .child(note(t("App"), cx).flex_1().min_w_0())
                        .child(artifact_column().child(note(t("Artifacts"), cx)))
                        .child(note(t("Status"), cx).w(px(80.)).flex_shrink_0())
                        .child(note(t("Duration"), cx).w(px(118.)).flex_shrink_0())
                        .when(!compact, |v| {
                            v.child(note(t("Ended"), cx).w(px(126.)).flex_shrink_0())
                        })
                        .child(div().w(HISTORY_ACTIONS).flex_shrink_0()),
                );
                body = body.child(
                    uniform_list("records", self.records.len(), move |range, _, cx| {
                        range
                            .map(|i| entity.read(cx).row(i, compact, &entity, cx))
                            .collect()
                    })
                    .w_full()
                    .flex_1()
                    .min_h_0(),
                );
            }
        } else if active == 0 {
            let message = if unavailable {
                scope
            } else {
                t("No active tasks")
            };
            body = body.child(empty(Glyph::Activity, message, cx));
        } else {
            let mut local = running(cx);
            local.sort_by_key(|job| job.read(cx).started);
            let mut jobs = Vec::with_capacity(active);
            for job in local {
                jobs.push((
                    job.read(cx).result.schedule.phase(),
                    ActiveTask::Desktop(job),
                ));
            }
            for run in cx.global::<Desktop>().external.iter().flatten() {
                jobs.push((Phase::from(run), ActiveTask::Cli(run)));
            }
            jobs.sort_by_key(|(phase, _)| *phase);
            let counts = Counts::collect(jobs.iter().map(|(phase, _)| *phase));
            body = body.child(
                v_flex()
                    .flex_shrink_0()
                    .p_4()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(heading(counts.label()))
                    .child(note(scope, cx)),
            );
            let mut list = v_flex()
                .id("running")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            for (_, task) in jobs {
                let job = match task {
                    ActiveTask::Cli(run) => {
                        list = list.child(self.cli_row(run, cx));
                        continue;
                    }
                    ActiveTask::Desktop(job) => job,
                };
                let i = job.entity_id().as_u64() as usize;
                let s = job.read(cx);
                let view = job.clone();
                let cancel = s.cancel.clone().unwrap();
                let stopping = cancel.load(Ordering::Acquire);
                let background = s.window.is_none();
                let restore_label = t(if background {
                    "Open window"
                } else {
                    "Return to window"
                });
                let stop_label = t(if stopping {
                    "Cancelling…"
                } else if s.result.schedule.waiting() {
                    "Leave queue"
                } else {
                    "Cancel"
                });
                list = list.child(
                    v_flex()
                        .id(("job", i))
                        .w_full()
                        .flex_shrink_0()
                        .gap_2()
                        .p_4()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            h_flex()
                                .gap_3()
                                .child(app_icon(&s.pkg, s.entry(), &s.title, cx))
                                .child(
                                    ui::one_line(
                                        ("job-title", i),
                                        s.title.clone(),
                                        s.title.clone(),
                                        cx,
                                    )
                                    .flex_1()
                                    .text_size(px(16.))
                                    .text_color(cx.theme().foreground)
                                    .font_weight(FontWeight::SEMIBOLD),
                                )
                                .when(background, |v| v.child(note(t("Background"), cx)))
                                .child(note(s.result.schedule.clock(s.started), cx))
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .gap_1()
                                        .child(
                                            task_action(
                                                ("restore", i),
                                                Glyph::ExternalLink,
                                                restore_label,
                                            )
                                            .on_click(
                                                move |_, _, cx| form::restore(view.clone(), cx),
                                            ),
                                        )
                                        .child(
                                            task_action(("cancel", i), Glyph::Square, stop_label)
                                                .danger()
                                                .disabled(stopping)
                                                .on_click(move |_, _, cx| {
                                                    cancel.store(true, Ordering::Release);
                                                    cx.notify(job.entity_id());
                                                    task_changed(cx, false);
                                                }),
                                        ),
                                ),
                        )
                        .when(!s.input_label.is_empty(), |v| {
                            v.child(ui::path_line(("job-path", i), s.input_label.clone(), cx))
                        })
                        .child(s.result.progress(cx)),
                );
            }
            body = body.child(list.overflow_y_scrollbar());
        }
        shell(cx).track_focus(&self.focus).child(bar).child(body)
    }
}

mod artifacts;
mod logging;
mod names;
mod runtime;
mod storage;
mod variables;

#[derive(Clone)]
struct Language(String);

impl Language {
    fn title(&self) -> SharedString {
        match self.0.as_str() {
            "system" => t("Follow system"),
            "zh-CN" => TRANSLATIONS["Chinese"].as_str().unwrap_or("Chinese"),
            "en" => "English",
            tag => return format!("{tag} · {}", t("Package text only")).into(),
        }
        .into()
    }
}

fn languages(packages: &[Package], prefs: &Value) -> Vec<Language> {
    let mut choices = ["system", "en", "zh-CN"]
        .map(|v| Language(v.into()))
        .to_vec();
    let mut extra = packages
        .iter()
        .flat_map(|p| {
            entries(&p.manifest["locales"])
                .map(|(tag, _)| tag.as_str())
                .chain(p.manifest["defaultLocale"].as_str())
        })
        .chain(prefs["locale"].as_str())
        .collect::<Vec<_>>();
    extra.sort_unstable();
    for tag in extra {
        if !tag.is_empty() && !choices.iter().any(|v| v.0.eq_ignore_ascii_case(tag)) {
            choices.push(Language(tag.into()));
        }
    }
    choices
}

pub struct Settings {
    focus: FocusHandle,
    store: Store,
    tab: usize,
    values: Value,
    limits: Limits,
    paths: Vec<Entity<InputState>>,
    variables: variables::Variables,
    languages: Vec<Language>,
    language_open: bool,
    appearance_menu_open: Option<&'static str>,
    info: Option<runtime::RuntimeInfo>,
    environments_open: bool,
    detection: u64,
    storage: storage::Storage,
    logging: logging::Logging,
    feedback: Option<Result<(), String>>,
}
pub fn settings(
    store: Store,
    packages: &[Package],
    w: &mut Window,
    cx: &mut App,
) -> Entity<Settings> {
    cx.new(|cx: &mut Context<Settings>| {
        let values = store.preferences().unwrap_or_default();
        // The CLI can change limits while Settings is open. Keep an
        // unsaved local edit, but refresh an untouched control on return.
        cx.observe_window_activation(w, |s, w, cx| {
            if w.is_window_active()
                && !cx.global::<Desktop>().maintenance
                && s.limits == Limits::read(&s.values)
                && let Ok(prefs) = s.store.preferences()
            {
                s.limits = Limits::read(&prefs);
                for key in [Limits::TOTAL, Limits::GPU] {
                    s.values[key] = prefs[key].clone();
                }
                cx.notify();
            }
        })
        .detach();
        let languages = languages(packages, &values);
        let paths = runtime::PROGRAMS
            .iter()
            .map(|(_, k, _)| {
                let input = cx.new(|cx| {
                    InputState::new(w, cx)
                        .default_value(text(&values[*k]))
                        .placeholder(t("Auto detect"))
                });
                cx.subscribe(&input, |s, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        s.feedback = None;
                        cx.notify();
                    }
                })
                .detach();
                input
            })
            .collect();
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let mut s = Settings {
            focus,
            logging: logging::Logging::new(&store, w, cx),
            variables: variables::Variables::new(&store, w, cx),
            store,
            tab: 0,
            limits: Limits::read(&values),
            values,
            paths,
            languages,
            language_open: false,
            appearance_menu_open: None,
            info: None,
            environments_open: false,
            detection: 0,
            storage: storage::Storage::default(),
            feedback: None,
        };
        s.detect(cx);
        s
    })
}

fn go_back(w: &mut Window, cx: &mut App) {
    if let Some(library) = cx
        .global::<Desktop>()
        .library
        .as_ref()
        .and_then(WeakEntity::upgrade)
    {
        library.update(cx, |s, cx| s.leave_settings(w, cx));
    }
}

fn settings_group(rows: impl IntoIterator<Item = Div>, cx: &App) -> Div {
    panel(cx)
        .w_full()
        .flex_shrink_0()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            row.w_full()
                .min_w_0()
                .flex_shrink_0()
                .min_h(px(56.))
                .px_4()
                .py(px(10.))
                .when(index > 0, |v| {
                    v.border_t_1().border_color(cx.theme().border)
                })
        }))
}

fn setting(glyph: Glyph, label: &'static str, cx: &App) -> Div {
    h_flex()
        .gap_3()
        .child(icon(glyph).text_color(cx.theme().muted_foreground))
        .child(div().min_w_0().flex_1().child(label))
}

fn menu_button(
    id: &'static str,
    label: &'static str,
    title: SharedString,
    width: Pixels,
    open: bool,
    cx: &App,
) -> Button {
    Button::new(id)
        .accessibility_label(format!("{label} · {title}"))
        .h(ui::CONTROL_HEIGHT)
        .w(width)
        .bg(cx.theme().background)
        .border_color(cx.theme().input)
        .rounded(ui::CONTROL_RADIUS)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(ui::dropdown_arrow(open, cx)),
        )
}

impl Settings {
    #[cfg(target_os = "macos")]
    pub(super) fn show_about(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus, cx);
        self.select_section(5, cx);
    }

    fn select_section(&mut self, index: usize, cx: &mut Context<Self>) {
        if cx.global::<Desktop>().maintenance {
            return;
        }
        self.tab = index;
        self.feedback = None;
        if index == 3 {
            self.scan_storage(cx);
        } else if index == logging::TAB {
            self.scan_logs(cx);
        }
        cx.notify();
    }

    fn update_appearance(&mut self, key: &str, value: Value, w: &Window, cx: &mut Context<Self>) {
        if self.save(key, value, cx) {
            cx.global_mut::<Desktop>().appearance = ui::Appearance::read(&self.values);
            set_theme(w.appearance(), cx);
        }
    }

    fn appearance_menu<T: Copy + PartialEq + serde::Serialize + 'static>(
        &self,
        (key, label): (&'static str, &'static str),
        current: T,
        choices: &'static [T],
        title: fn(T) -> &'static str,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<T> {
        let weak = cx.weak_entity();
        menu_button(
            key,
            t(label),
            title(current).into(),
            width,
            self.appearance_menu_open == Some(key),
            cx,
        )
        .dropdown_menu(move |mut menu, _, cx| {
            menu = menu.min_w(width);
            for &choice in choices {
                let weak = weak.clone();
                menu = menu.item(
                    ui::menu_option(title(choice), choice == current, cx).on_click(
                        move |_, w, cx| {
                            if choice != current {
                                let _ = weak.update(cx, |s, cx| {
                                    s.update_appearance(key, json!(choice), w, cx);
                                });
                            }
                        },
                    ),
                );
            }
            menu
        })
        .on_open_change(cx.listener(move |s, open, _, cx| {
            if *open {
                s.appearance_menu_open = Some(key);
            } else if s.appearance_menu_open == Some(key) {
                s.appearance_menu_open = None;
            }
            cx.notify();
        }))
    }

    fn accent_colors(&self, cx: &mut Context<Self>) -> Div {
        let current = cx.global::<Desktop>().appearance.accent;
        let dark = cx.theme().is_dark();
        let hover = cx.theme().list_hover;
        let mut choices = h_flex().flex_shrink_0().gap_1();
        for (i, accent) in ui::Accent::ALL.into_iter().enumerate() {
            let selected = accent == current;
            let swatch = h_flex()
                .size(px(24.))
                .rounded_full()
                .justify_center()
                .bg(accent.swatch(dark))
                .when(selected, |d| {
                    d.child(icon(Glyph::Check).text_color(white()))
                });
            choices = choices.child(
                h_flex()
                    .id(("accent", i))
                    .size(px(34.))
                    .rounded_full()
                    .justify_center()
                    .border_2()
                    .border_color(if selected {
                        cx.theme().ring
                    } else {
                        transparent_black()
                    })
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .tooltip(move |w, cx| {
                        component::tooltip::Tooltip::new(accent.title()).build(w, cx)
                    })
                    .child(swatch)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !selected {
                            s.update_appearance("accent", json!(accent.key()), w, cx);
                        }
                    })),
            );
        }
        setting(Glyph::Palette, t("Accent color"), cx).child(choices)
    }

    fn language_menu(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let languages = self.languages.clone();
        let locale = self.values["locale"].as_str().unwrap_or("system");
        let active = languages
            .iter()
            .position(|language| language.0.eq_ignore_ascii_case(locale))
            .unwrap_or(0);
        let title = languages[active].title();
        let weak = cx.weak_entity();
        menu_button(
            "locale",
            t("Language"),
            title,
            width,
            self.language_open,
            cx,
        )
        .dropdown_menu(move |menu, _, cx| {
            let mut menu = menu.min_w(width).scrollable(true).max_h(px(300.));
            for (index, language) in languages.iter().enumerate() {
                let weak = weak.clone();
                let locale = language.0.clone();
                menu = menu.item(
                    ui::menu_option(language.title(), active == index, cx).on_click(
                        move |_, w, cx| {
                            let _ = weak.update(cx, |s, cx| {
                                if index != active && s.save("locale", json!(locale), cx) {
                                    s.apply_language(w, cx);
                                    cx.refresh_windows();
                                }
                            });
                        },
                    ),
                );
            }
            menu
        })
        .on_open_change(cx.listener(|s, open, _, cx| {
            s.language_open = *open;
            cx.notify();
        }))
    }

    fn apply_language(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let locale = mocubie_core::requested_locale(&self.values);
        set_language(&locale, cx);
        self.detect(cx);
        cx.defer(|cx| {
            let desktop = cx.global::<Desktop>();
            let tasks = desktop.tasks.clone();
            if let Some(library) = desktop.library.clone() {
                let _ = library.update(cx, |s, cx| s.refresh_languages(cx));
            }
            if let Some((_, tasks)) = tasks {
                let _ = tasks.update(cx, |s, cx| {
                    s.reload(cx);
                    cx.notify();
                });
            }
        });
        for input in &self.paths {
            input.update(cx, |input, cx| {
                input.set_placeholder(t("Auto detect"), w, cx)
            });
        }
    }

    pub(super) fn revisit(&mut self, packages: &[Package], w: &mut Window, cx: &mut Context<Self>) {
        self.languages = languages(packages, &self.values);
        w.focus(&self.focus, cx);
        self.feedback = None;
        self.detect(cx);
        if self.tab == 3 && !self.storage.scanning() {
            self.scan_storage(cx);
        } else if self.tab == logging::TAB {
            self.scan_logs(cx);
        }
        cx.notify();
    }
    fn limit_control(&self, gpu: bool, cx: &mut Context<Self>) -> Div {
        let Limits {
            total,
            gpu: reserved,
        } = self.limits;
        let (label, n, max) = if gpu {
            (t("Concurrent GPU tasks"), reserved, total.min(4))
        } else {
            (t("Concurrent tasks"), total, 16)
        };
        let step = |increase: bool| {
            let next = if increase { n + 1 } else { n.saturating_sub(1) };
            Button::new(format!("limit-{gpu}-{increase}"))
                .size(px(30.))
                .icon(icon(if increase { Glyph::Plus } else { Glyph::Minus }))
                .tooltip(t(if increase { "Increase" } else { "Decrease" }))
                .disabled(next == 0 || next > max)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.limits = if gpu {
                        Limits::bounded(s.limits.total, next)
                    } else {
                        Limits::bounded(next, s.limits.gpu)
                    };
                    s.feedback = None;
                    cx.notify()
                }))
        };
        setting(if gpu { Glyph::Cpu } else { Glyph::Layers }, label, cx)
            .child(note(format!("1–{max}"), cx))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .child(step(false))
                    .child(
                        div()
                            .w(px(32.))
                            .text_center()
                            .font_weight(FontWeight::MEDIUM)
                            .child(n.to_string()),
                    )
                    .child(step(true)),
            )
    }

    fn save(&mut self, key: &str, v: Value, cx: &mut Context<Self>) -> bool {
        let ok = match self.store.set_preference(key, v.clone()) {
            Ok(()) => {
                self.values[key] = v;
                self.feedback = Some(Ok(()));
                true
            }
            Err(e) => {
                self.feedback = Some(Err(e.to_string()));
                false
            }
        };
        cx.notify();
        ok
    }
}
impl Render for Settings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = [
            "General",
            "Appearance",
            "Environment",
            "Storage",
            "Logs",
            "About",
        ];
        let compact = w.bounds().size.width < px(690.);
        let mut nav = v_flex()
            .id("settings-nav")
            .size_full()
            .overflow_y_scroll()
            .p_2()
            .gap(px(2.));
        for (index, glyph) in [
            Glyph::Settings2,
            Glyph::Palette,
            Glyph::SquareTerminal,
            Glyph::HardDrive,
            Glyph::ScrollText,
            Glyph::Info,
        ]
        .into_iter()
        .enumerate()
        {
            let hover = cx.theme().list_hover;
            let active = self.tab == index;
            let amount = motion(format!("settings-{index}"), active, w, cx);
            nav = nav.child(
                h_flex()
                    .id(("section", index))
                    .test_support()
                    .role(Role::Tab)
                    .aria_label(t(tabs[index]))
                    .aria_selected(active)
                    .flex_shrink_0()
                    .min_w_0()
                    .h(px(36.))
                    .px_3()
                    .gap_2()
                    .when(compact, |d| d.px_2().gap(px(6.)))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(!active, |v| v.hover(move |d| d.bg(hover)))
                    .bg(ui::selected(cx).opacity(amount))
                    .child(
                        icon(glyph).text_color(
                            cx.theme()
                                .muted_foreground
                                .blend(cx.theme().foreground.opacity(amount)),
                        ),
                    )
                    .child(div().min_w_0().truncate().child(t(tabs[index])))
                    .on_click(cx.listener(move |s, _, _, cx| s.select_section(index, cx))),
            );
        }
        let menu_width = px(if compact { 176. } else { 218. });
        #[cfg(target_os = "macos")]
        let menu_width = if self.tab == 1 && w.bounds().size.width < px(600.) {
            px(146.)
        } else {
            menu_width
        };
        let content = match self.tab {
            0 => settings_group(
                [
                    setting(Glyph::Languages, t("Language"), cx)
                        .child(self.language_menu(menu_width, cx)),
                    setting(Glyph::RotateCcwClock, t("Keep run history for 30 days"), cx).child(
                        Switch::new("history")
                            .accessibility_label(t("Keep run history for 30 days"))
                            .checked(self.values["history"] != false)
                            .on_change(cx.listener(|s, v: &bool, _, cx| {
                                s.save("history", json!(v), cx);
                            })),
                    ),
                    setting(
                        Glyph::SlidersHorizontal,
                        t("Remember parameters between runs"),
                        cx,
                    )
                    .child(
                        Switch::new("remember-parameters")
                            .accessibility_label(t("Remember parameters between runs"))
                            .checked(self.values[Store::REMEMBER_PARAMETERS] != false)
                            .on_change(cx.listener(|s, value: &bool, _, cx| {
                                s.save(Store::REMEMBER_PARAMETERS, json!(value), cx);
                            })),
                    ),
                    setting(Glyph::Bell, t("Task completion notifications"), cx).child(
                        Switch::new("completion-notices")
                            .accessibility_label(t("Task completion notifications"))
                            .checked(self.values["completionNotices"] != false)
                            .on_change(cx.listener(|s, value: &bool, _, cx| {
                                if s.save("completionNotices", json!(value), cx) {
                                    cx.global_mut::<Desktop>().completion_notices = *value;
                                }
                            })),
                    ),
                    setting(Glyph::Hammer, t("Show development apps in the library"), cx).child(
                        Switch::new("show-development-apps")
                            .accessibility_label(t("Show development apps in the library"))
                            .checked(self.values[library::SHOW_DEVELOPMENT_APPS] == true)
                            .on_change(cx.listener(|s, show: &bool, _, cx| {
                                if s.save(library::SHOW_DEVELOPMENT_APPS, json!(show), cx)
                                    && let Some(library) = cx.global::<Desktop>().library.clone()
                                {
                                    let _ = library
                                        .update(cx, |v, cx| v.set_show_development_apps(*show, cx));
                                }
                            })),
                    ),
                ],
                cx,
            ),
            1 => settings_group(
                [
                    setting(Glyph::SunMoon, t("Theme"), cx).child(self.appearance_menu(
                        ("theme", "Theme"),
                        cx.global::<Desktop>().appearance.theme,
                        &ui::ThemePreference::ALL,
                        ui::ThemePreference::title,
                        menu_width,
                        cx,
                    )),
                    #[cfg(target_os = "macos")]
                    setting(Glyph::Blend, t("Background material"), cx).child(
                        self.appearance_menu(
                            (backdrop::KEY, "Background material"),
                            cx.global::<Desktop>().appearance.material,
                            backdrop::Material::choices(),
                            backdrop::Material::title,
                            menu_width,
                            cx,
                        ),
                    ),
                    self.accent_colors(cx),
                    setting(Glyph::Sparkles, t("Reduce motion"), cx).child(
                        Switch::new("reduce-motion")
                            .accessibility_label(t("Reduce motion"))
                            .checked(cx.global::<Desktop>().appearance.reduce_motion)
                            .on_change(cx.listener(|s, value: &bool, w, cx| {
                                s.update_appearance("reduceMotion", json!(value), w, cx)
                            })),
                    ),
                    #[cfg(windows)]
                    setting(Glyph::Blend, t("Acrylic background"), cx).child(
                        Switch::new("acrylic")
                            .accessibility_label(t("Acrylic background"))
                            .checked(backdrop::current(cx) == backdrop::Material::Frosted)
                            .on_change(cx.listener(|s, v: &bool, w, cx| {
                                s.update_appearance(backdrop::KEY, json!(v), w, cx)
                            })),
                    ),
                ],
                cx,
            ),
            2 => self.runtime_page(w, cx),
            3 => self.storage_page(compact, cx),
            logging::TAB => self.logging_page(w, cx),
            _ => settings_group(
                [
                    h_flex()
                        .justify_between()
                        .child(brand())
                        .child(note(format!("v{}", env!("CARGO_PKG_VERSION")), cx)),
                    setting(Glyph::Code, "Host API", cx).child(
                        note(manifest::HOST_API_VERSION, cx)
                            .id("host-api")
                            .test_support(),
                    ),
                ],
                cx,
            ),
        };
        let body = v_flex()
            .id(("settings-page", self.tab))
            .size_full()
            .min_w_0()
            .items_center()
            .overflow_y_scroll()
            .p(if compact { px(16.) } else { px(30.) })
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(840.))
                    .min_w_0()
                    .flex_shrink_0()
                    .gap_4()
                    .child(heading(t(tabs[self.tab])).text_size(px(24.)))
                    .child(content),
            );
        let status = if self.tab == 3 {
            self.storage.status()
        } else if self.tab == logging::TAB {
            self.logging.status()
        } else {
            self.feedback.as_ref().map(|outcome| match outcome {
                Ok(()) => (t("Settings saved").into(), false),
                Err(message) => (message.clone(), true),
            })
        };
        let busy = cx.global::<Desktop>().maintenance;
        let header = h_flex()
            .size_full()
            .min_w_0()
            .gap_2()
            .child(
                ui::header_button("back", cx)
                    .occlude()
                    .icon(icon(Glyph::ArrowLeft))
                    .tooltip(t("Back"))
                    .disabled(busy)
                    .on_click(|_, w, cx| go_back(w, cx)),
            )
            .child(heading(t("Settings")).flex_shrink_0())
            .child(div().flex_1())
            .when_some(status, |v, (msg, error)| {
                v.child(
                    ui::feedback("preferences-status", msg, error, cx)
                        .occlude()
                        .mr_2(),
                )
            })
            .child({
                let help = crate::help::guide_button(cx);
                #[cfg(target_os = "macos")]
                let help = ui::header_tools("settings-tools", h_flex().child(help), w, cx);
                help
            })
            .children(ui::caption_separator(cx));
        shell(cx)
            .track_focus(&self.focus)
            .on_key_down(|e, w, cx| {
                if e.keystroke.key == "f1" && !w.has_active_dialog(cx) {
                    crate::help::user_guide(cx);
                    cx.stop_propagation();
                } else if back_key(&e.keystroke) {
                    go_back(w, cx);
                    cx.stop_propagation();
                }
            })
            .child(
                title_bar(cx)
                    .on_close_window(|_, w, cx| {
                        if !cx.global::<Desktop>().maintenance {
                            w.remove_window()
                        }
                    })
                    .child(header),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .mx_2()
                    .mb_2()
                    .bg(surface(cx))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(ui::PANEL_RADIUS)
                    .overflow_hidden()
                    .child(
                        div()
                            .w(relative(0.22))
                            .min_w(px(136.))
                            .max_w(px(208.))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(cx.theme().border)
                            .child(nav.overflow_y_scrollbar()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(body.overflow_y_scrollbar().id(("settings-tab", self.tab))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::history_duration;

    #[test]
    fn history_durations_omit_unused_clock_fields() {
        for (ms, expected) in [
            (0, "0 ms"),
            (5, "5 ms"),
            (141, "141 ms"),
            (999, "999 ms"),
            (1_000, "1 s"),
            (59_999, "59 s"),
            (60_000, "01:00"),
            (62_000, "01:02"),
            (3_599_999, "59:59"),
            (3_600_000, "01:00:00"),
            (3_723_000, "01:02:03"),
        ] {
            assert_eq!(history_duration(ms), expected, "{ms} ms");
        }
    }
}
