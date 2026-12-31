use super::*;
use component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use std::collections::VecDeque;

pub(super) mod archive;
mod links;
pub(super) mod preparation;
mod retry;
mod table;
use links::{ClickAction, MenuFocus, PathLink};

fn program_guidance(error: &Value, manifest: &Value) -> Option<(String, Option<String>)> {
    if error["code"] != "missing_program" {
        return None;
    }
    let details = &error["details"];
    let program = details["program"].as_str()?;
    manifest["programs"].get(program)?;
    let fields = &manifest["settings"]["fields"];
    if let Some(id) = details["setting"].as_str()
        && let Some(field) = fields.get(id)
    {
        let message =
            t("Cannot find {program}. Check “{field}” in package settings, save and retry.")
                .replace("{program}", program)
                .replace("{field}", field["label"].as_str().unwrap_or(id));
        return Some((message, Some(id.to_owned())));
    }
    Some((
        t("Cannot find {program}. Check that it is on PATH, then retry.")
            .replace("{program}", program),
        None,
    ))
}

// Show enough context to correlate a failure with its local log. Arbitrary
// error details can include inputs or service data, so only read known fields.
fn failure_details(result: &Value) -> String {
    let error = &result["error"];
    let mut lines = vec![text(&error["message"])];
    for (name, value) in [
        ("Error code", &error["code"]),
        ("Field", &error["field"]),
        ("Run ID", &result["runId"]),
    ] {
        if let Some(value) = value.as_str().filter(|s| !s.is_empty()) {
            lines.push(format!("{}  {value}", t(name)));
        }
    }
    lines.join("\n")
}

pub struct Console {
    pub(super) query: Entity<InputState>,
    level: &'static str,
    follow: bool,
    scroll: UniformListScrollHandle,
    error: Option<String>,
}
impl Console {
    pub fn new<V: 'static>(w: &mut Window, cx: &mut Context<V>) -> Self {
        let query = cx.new(|cx| InputState::new(w, cx).placeholder(t("Search logs")));
        refresh_on_edit(&query, cx);
        Self {
            query,
            level: "",
            follow: true,
            scroll: UniformListScrollHandle::new(),
            error: None,
        }
    }
}

struct LogLine {
    level: String,
    message: String,
    timestamp: Option<Box<str>>,
    local_time: Option<Box<str>>,
    // Fold archived text once on the reader thread, not on every keypress.
    search_key: Option<Box<str>>,
}

impl LogLine {
    fn text(&self) -> String {
        match &self.timestamp {
            Some(ts) => format!("{ts} [{}] {}", self.level, self.message),
            None => format!("[{}] {}", self.level, self.message),
        }
    }
}

// Virtual lists retain a snapshot of the indices used for the frame. The
// unfiltered case needs neither a scan nor an allocation, even during a run.
#[derive(Clone)]
enum Visible {
    All(usize),
    SomeRows(Arc<[usize]>),
}
impl Visible {
    fn len(&self) -> usize {
        match self {
            Self::All(n) => *n,
            Self::SomeRows(rows) => rows.len(),
        }
    }
    fn row(&self, index: usize) -> usize {
        match self {
            Self::All(_) => index,
            Self::SomeRows(rows) => rows[index],
        }
    }
}
#[derive(Default)]
struct RowFilter(std::cell::RefCell<Option<(String, String, Visible)>>);
impl RowFilter {
    fn reset(&mut self) {
        self.0.get_mut().take();
    }
    fn select(
        &self,
        count: usize,
        filter: &str,
        term: &str,
        predicate: impl Fn(usize) -> bool,
    ) -> Visible {
        if filter.is_empty() && term.is_empty() {
            return Visible::All(count);
        }
        if let Some((f, q, rows)) = self.0.borrow().as_ref()
            && f == filter
            && q == term
        {
            return rows.clone();
        }
        let rows = Visible::SomeRows((0..count).filter(|&i| predicate(i)).collect());
        self.0
            .replace(Some((filter.into(), term.into(), rows.clone())));
        rows
    }
}

#[derive(Default)]
struct Logs {
    visible: RowFilter,
    rows: VecDeque<LogLine>,
    bytes: usize,
    omitted: usize,
    truncated: bool,
    errors: usize,
}

impl Logs {
    fn push(&mut self, level: &str, message: &str) {
        self.push_record(None, level, message);
    }

    // This is only a view cache. Limit both long lines and many short records.
    fn push_record(&mut self, stamp: Option<(&str, &str)>, level: &str, message: &str) {
        self.visible.reset();
        const MAX_BYTES: usize = 8 * 1024 * 1024;
        if level == "error" {
            self.errors += 1
        }
        for line in message
            .lines()
            .chain((stamp.is_some() && message.is_empty()).then_some(""))
        {
            let message = line[..line.floor_char_boundary(MAX_BYTES)].to_string();
            self.bytes += message.len();
            self.rows.push_back(LogLine {
                level: level.to_string(),
                search_key: stamp.map(|(ts, local)| {
                    format!("{ts} {local} {message}")
                        .to_lowercase()
                        .into_boxed_str()
                }),
                message,
                timestamp: stamp.map(|(ts, _)| ts.into()),
                local_time: stamp.map(|(_, local)| local.into()),
            });
            while self.rows.len() > 10_000 || self.bytes > MAX_BYTES {
                if let Some(old) = self.rows.pop_front() {
                    self.bytes -= old.message.len();
                    self.omitted += 1;
                }
            }
        }
    }
    fn matching(&self, level: &str, term: &str) -> Visible {
        self.visible.select(self.rows.len(), level, term, |ix| {
            let line = &self.rows[ix];
            (level.is_empty() || level == line.level)
                && (term.is_empty()
                    || match &line.search_key {
                        Some(key) => key.contains(term),
                        None => line.message.to_lowercase().contains(term),
                    })
        })
    }
    fn filtered_text(&self, level: &str, search: &str) -> String {
        let visible = self.matching(level, search);
        (0..visible.len())
            .map(|i| self.rows[visible.row(i)].text())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// Both views use the same virtual list, filters, clipboard and export logic.
// The history viewer has no live stream to follow or display buffer to clear.
trait ConsoleHost: 'static {
    const LIVE: bool;
    fn logs(&self) -> &Logs;
    fn console_parts(&mut self) -> (&mut Console, &mut Logs);

    fn controls(&mut self) -> &mut Console {
        self.console_parts().0
    }

    fn selected_text(&mut self, cx: &App) -> String {
        let (controls, logs) = self.console_parts();
        let search = controls.query.read(cx).value().to_lowercase();
        logs.filtered_text(controls.level, &search)
    }
}

impl ConsoleHost for Form {
    const LIVE: bool = true;

    fn logs(&self) -> &Logs {
        &self.result.logs
    }

    fn console_parts(&mut self) -> (&mut Console, &mut Logs) {
        (&mut self.log_controls, &mut self.result.logs)
    }
}

fn save_log(path: &Path, body: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut stream = std::fs::File::create_new(path)?;
    stream.write_all(body.as_bytes())
}

struct Detail {
    title: String,
    text: String,
    open: bool,
}

#[derive(Default)]
pub struct Results {
    retry: retry::Retry,
    pub(super) preparation: Option<mocubie_core::Preparation>,
    pub(super) schedule: schedule::Schedule,
    pub final_value: Value,
    progress_message: Option<String>,
    progress_bar: Option<ProgressBar>,
    outputs: Value,
    tables: table::Tables,
    menu_focus: MenuFocus,
    summary: Value,
    rows: Vec<Value>,
    visible: RowFilter,
    indices: HashMap<String, usize>,
    counts: HashMap<String, usize>,
    current: Option<usize>,
    item_detail: Option<usize>,
    filter: String,
    show_outputs: Option<bool>,
    pub paused: bool,
    logs: Logs,
    details: Vec<Detail>,
    detail_indices: HashMap<String, usize>,
    list: UniformListScrollHandle,
}

struct ProgressBar {
    value: f64,
    total: f64,
    percent_only: bool,
    start_value: f64,
    started: Instant,
    updated: Instant,
}

impl ProgressBar {
    fn remaining(&self, now: Instant) -> Option<u64> {
        let elapsed = self.updated.saturating_duration_since(self.started);
        let done = self.value - self.start_value;
        if done <= 0. || self.value >= self.total || elapsed < Duration::from_secs(1) {
            return None;
        }
        // Project from the last advance, then count down between reports.
        // A stalled bar must not show zero or keep extending its own estimate.
        let estimate = elapsed.as_secs_f64() * ((self.total - self.value) / done);
        let left = estimate - now.saturating_duration_since(self.updated).as_secs_f64();
        (left > 0. && left < u64::MAX as f64).then(|| left.ceil() as u64)
    }
}

// A count may include the fractional progress of an item (e.g. a large
// file). Preserve that fraction for the bar, never count the item early.
fn progress_label(value: f64, total: f64, percent_only: bool) -> String {
    let value = value.clamp(0., total);
    let percent = (value / total * 100.).round();
    let percent = if value < total {
        percent.min(99.)
    } else {
        100.
    };
    if percent_only {
        format!("{percent:.0}%")
    } else if total.fract() == 0. {
        format!("{:.0} / {total:.0}   {percent:.0}%", value.floor())
    } else if total >= 0.01 {
        format!("{value:.2} / {total:.2}   {percent:.0}%")
    } else {
        format!("{percent:.0}%")
    }
}

fn metric_value(spec: &Value, value: &Value) -> (String, String) {
    let number = value.as_u64();
    match (spec["format"].as_str(), number) {
        (Some("bytes"), Some(n)) => (ui::bytes(Some(n)), format!("{n} B")),
        (Some("durationMs"), Some(n)) if n >= 1000 => {
            (format!("{:.2} s", n as f64 / 1000.), format!("{n} ms"))
        }
        (Some("durationMs"), Some(n)) => (format!("{n} ms"), format!("{n} ms")),
        _ => {
            let shown = match spec["unit"].as_str() {
                Some(unit) if value.is_number() => format!("{value} {unit}"),
                _ => text(value),
            };
            (shown.clone(), shown)
        }
    }
}

fn summary_grid(summary: &Value, metrics: &Value, width: Pixels, cx: &App) -> Div {
    let columns = if width < px(480.) || entries(summary).count() == 1 {
        1
    } else {
        2
    };
    let mut grid = div()
        .grid()
        .grid_cols(columns)
        .gap_x_6()
        .gap_y_1()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .bg(surface(cx))
        .rounded(ui::CONTROL_RADIUS)
        .px_3()
        .py_2();
    for (i, (key, value)) in entries(summary).enumerate() {
        let spec = &metrics[key];
        let label = match key.as_str() {
            "total" | "succeeded" | "failed" | "skipped" => t(key),
            _ => spec["label"].as_str().unwrap_or(key),
        }
        .to_owned();
        let (shown, exact) = metric_value(spec, value);
        let tooltip = format!("{label}  {exact}");
        let warning = (key == "failed" || spec["warnIfPositive"] == true)
            && value.as_f64().is_some_and(|n| n > 0.);
        grid = grid.child(
            h_flex()
                .min_w_0()
                .h(px(26.))
                .gap_2()
                .child(ui::one_line(("metric", i), label, tooltip.clone(), cx).flex_1())
                .child(
                    ui::one_line(("value", i), shown, tooltip, cx)
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .max_w(relative(0.56))
                        .text_color(if warning {
                            cx.theme().danger
                        } else {
                            cx.theme().foreground
                        }),
                ),
        );
    }
    grid
}

pub fn duration(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

impl Results {
    fn focused_item(&self) -> Option<&Value> {
        self.rows.get(self.item_detail?)
    }

    fn displayed_outputs(&self) -> &Value {
        self.focused_item()
            .map_or(&self.outputs, |row| &row["outputs"])
    }

    fn focus_item(&mut self, index: Option<usize>) {
        if self.item_detail != index {
            // Tables with the same field ID in different rows use different
            // source indices, search data and selection state.
            self.tables = table::Tables::default();
            self.item_detail = index;
            self.paused = true;
        }
        self.show_outputs = Some(false);
    }

    fn item(&mut self, record: &Value) {
        self.visible.reset();
        let id = text(&record["id"]);
        let ix = *self.indices.entry(id).or_insert_with(|| {
            self.rows.push(json!({}));
            self.rows.len() - 1
        });
        let row = &mut self.rows[ix];
        if let Some(status) = row["status"].as_str()
            && let Some(count) = self.counts.get_mut(status)
        {
            *count -= 1
        }
        for key in ["message", "artifacts"] {
            row[key] = Value::Null;
        }
        for (key, val) in entries(record) {
            row[key] = val.clone()
        }
        let status = text(&row["status"]);
        *self.counts.entry(status.clone()).or_default() += 1;
        if status == "running" {
            self.current = Some(ix);
            if !self.paused && self.filter.is_empty() {
                self.list.scroll_to_item(ix, ScrollStrategy::Nearest)
            }
        }
    }
    fn observe_progress(&mut self, event: &Value, now: Instant) {
        let first = self.progress_message.is_none();
        self.progress_message = event["message"].as_str().map(str::to_owned);
        let (Some(value), Some(total)) = (
            event["value"].as_f64(),
            event["total"].as_f64().filter(|total| *total > 0.),
        ) else {
            self.progress_bar = None;
            return;
        };
        let percent_only = event["format"] == "percent";
        if let Some(bar) = &mut self.progress_bar
            && bar.percent_only == percent_only
            && bar.total == total
            && bar.value <= value
        {
            if bar.value < value {
                bar.value = value;
                bar.updated = now;
            }
            return;
        }
        // An app may first report an already completed unit. Only the first
        // bar can use admission as its origin. Later stages start afresh.
        let (start_value, started) = match self.schedule {
            schedule::Schedule::Running { admitted, .. } if first && value > 0. => (0., admitted),
            _ => (value, now),
        };
        self.progress_bar = Some(ProgressBar {
            value,
            total,
            percent_only,
            start_value,
            started,
            updated: now,
        });
    }

    pub(super) fn active_status(&self, submitted: Instant, cancelling: bool) -> String {
        let clock = self.schedule.clock(submitted);
        if cancelling {
            return format!("{}   {clock}", t("Cancelling…"));
        }
        let status = format!("{}   {clock}", self.schedule.label());
        if matches!(self.schedule, schedule::Schedule::Running { .. })
            && let Some(bar) = &self.progress_bar
            && let Some(seconds) = bar.remaining(Instant::now())
        {
            return format!("{status}  ·  {} {}", t("Est. remaining"), duration(seconds));
        }
        status
    }

    pub fn accept(&mut self, mut event: Value) {
        match event["type"].as_str() {
            Some("queue") if self.final_value.is_null() => {
                self.schedule.observe(&event, Instant::now());
            }
            Some("progress") => self.observe_progress(&event, Instant::now()),
            Some("log") => {
                self.logs.push(
                    event["level"].as_str().unwrap_or("info"),
                    event["message"].as_str().unwrap_or_default(),
                );
            }
            Some("summary") => {
                for (k, v) in entries(&event["value"]) {
                    self.summary[k] = v.clone()
                }
            }
            Some("output") => {
                let id = text(&event["key"]);
                self.tables.replaced(&id);
                self.outputs[id] = event["value"].take();
            }
            Some("append") => {
                let v = &mut self.outputs[text(&event["key"])];
                match (&mut *v, event["part"].take()) {
                    (Value::Array(list), Value::Array(mut parts)) => list.append(&mut parts),
                    (Value::String(s), Value::String(chunk)) => s.push_str(&chunk),
                    (_, part) => *v = part,
                }
            }
            Some("details") => {
                let item = &event["value"];
                let index = *self
                    .detail_indices
                    .entry(text(&item["id"]))
                    .or_insert_with(|| {
                        self.details.push(Detail {
                            title: text(&item["title"]),
                            text: String::new(),
                            open: false,
                        });
                        self.details.len() - 1
                    });
                self.details[index]
                    .text
                    .push_str(item["text"].as_str().unwrap_or_default());
            }
            Some("item") => self.item(&event["value"]),
            Some("result") => {
                let mut value = event["value"].take();
                if self.item_detail.is_none() {
                    self.tables.finalize(&self.outputs, &value["outputs"]);
                }
                self.outputs = value["outputs"].take();
                self.summary = value["summary"].take();
                let authoritative = value["items"].is_array();
                if let Value::Array(items) = value["items"].take() {
                    if let Some(selected) = self.focused_item() {
                        let index = items.iter().position(|row| row["id"] == selected["id"]);
                        if let Some(index) = index
                            && Some(index) == self.item_detail
                        {
                            self.tables
                                .finalize(&self.rows[index]["outputs"], &items[index]["outputs"]);
                        }
                        self.focus_item(index);
                    }
                    // The runner already merged item updates in submission
                    // order. Adopt its authoritative snapshot without cloning.
                    self.rows = items;
                    self.visible.reset();
                    self.indices.clear();
                    self.counts.clear();
                    for row in &self.rows {
                        *self.counts.entry(text(&row["status"])).or_default() += 1;
                    }
                }
                self.retry.finish(&self.rows, authoritative);
                if let Some(message) = value["error"]["message"].as_str()
                    && !message.is_empty()
                    && !self
                        .logs
                        .rows
                        .back()
                        .is_some_and(|line| line.level == "error" && line.message == message)
                {
                    self.logs.push("error", message);
                }
                self.final_value = value;
                self.current = None;
            }
            _ => {}
        }
    }
    pub fn show_items(&mut self) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        self.focus_item(None);
        true
    }

    pub fn errors(&self) -> usize {
        self.logs.errors
    }

    pub fn console(&self, state: &Console, w: &mut Window, cx: &mut Context<Form>) -> Div {
        self.logs.console(state, w, cx)
    }
}

impl Logs {
    fn console<V: ConsoleHost>(&self, state: &Console, w: &mut Window, cx: &mut Context<V>) -> Div {
        let filter = state.query.read(cx).value().to_lowercase();
        let rows = self.matching(state.level, &filter);
        let count = rows.len();
        let view = cx.weak_entity();
        let selected = state.level;
        let level = button(
            "level",
            Glyph::ListFilter,
            t(if selected.is_empty() {
                "All levels"
            } else {
                selected
            }),
        )
        .ghost()
        .dropdown_menu(move |mut menu, _, cx| {
            for level in ["", "debug", "info", "warning", "error"] {
                let owner = view.clone();
                let label = t(if level.is_empty() {
                    "All levels"
                } else {
                    level
                });
                menu = menu.item(ui::menu_option(label, selected == level, cx).on_click(
                    move |_, _, cx| {
                        let _ = owner.update(cx, |s, cx| {
                            s.controls().level = level;
                            s.controls().scroll.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });
        let toolbar = h_flex()
            .px_3()
            .gap_2()
            .pt_2()
            .pb_1()
            .flex_shrink_0()
            .child(level)
            .child(
                div().min_w_0().flex_1().child(
                    input_field(&state.query, w, cx)
                        .cleanable(true)
                        .prefix(icon(Glyph::Search)),
                ),
            )
            .child(if let Some(message) = &state.error {
                ui::feedback("log-error", message.clone(), true, cx).max_w(relative(0.29))
            } else {
                let label = format!("{count} / {}", self.rows.len());
                let omitted = self.omitted;
                let detail = if self.truncated {
                    t("Only the last 10,000 lines are shown.").to_owned()
                } else if omitted > 0 {
                    format!("{omitted} {}", t("earlier lines omitted"))
                } else {
                    label.clone()
                };
                ui::one_line("line-count", label, detail, cx)
                    .when(self.truncated || omitted > 0, |d| {
                        d.text_color(cx.theme().warning).child(" …")
                    })
            })
            .when(V::LIVE, |v| {
                v.child(
                    Button::new("follow-log")
                        .ghost()
                        .icon(icon(Glyph::ChevronsDown).text_color(if state.follow {
                            emphasis(cx)
                        } else {
                            cx.theme().muted_foreground
                        }))
                        .tooltip(t(if state.follow {
                            "Pause auto-scroll"
                        } else {
                            "Follow latest log"
                        }))
                        .on_click(cx.listener(|s, _, _, cx| {
                            let controls = s.controls();
                            controls.follow = !controls.follow;
                            cx.notify()
                        })),
                )
            })
            .child(
                Button::new("copy-log")
                    .ghost()
                    .icon(icon(Glyph::Copy))
                    .disabled(count == 0)
                    .tooltip(t("Copy visible logs"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(s.selected_text(cx)));
                    })),
            )
            .child(
                Button::new("export-log")
                    .ghost()
                    .icon(icon(Glyph::FileDown))
                    .disabled(count == 0)
                    .tooltip(t("Export visible logs"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        let body = s.selected_text(cx);
                        let dialog = cx.prompt_for_new_path(
                            &std::env::current_dir().unwrap_or_default(),
                            Some("mocubie.log"),
                        );
                        cx.spawn(async move |weak, cx| {
                            let result: anyhow::Result<()> = async {
                                if let Some(path) = dialog.await?? {
                                    smol::unblock(move || save_log(&path, &body)).await?;
                                }
                                Ok(())
                            }
                            .await;
                            let _ = weak.update(cx, |s, cx| {
                                s.controls().error = result.err().map(|e| e.to_string());
                                cx.notify()
                            });
                        })
                        .detach();
                    })),
            )
            .when(V::LIVE, |v| {
                v.child(
                    Button::new("clear-log")
                        .ghost()
                        .icon(icon(Glyph::Eraser))
                        .tooltip(t("Clear display"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            let (controls, logs) = s.console_parts();
                            *logs = Logs::default();
                            controls.error = None;
                            cx.notify()
                        })),
                )
            });
        let body = v_flex()
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .child(toolbar);
        if count == 0 {
            return body.child(note(t("No matching logs"), cx).px_4().py_2());
        }
        if state.follow {
            state
                .scroll
                .scroll_to_item(count - 1, ScrollStrategy::Bottom)
        }
        let session = cx.entity();
        let list = uniform_list("console-lines", count, move |range, _, cx| {
            let logs = session.read(cx).logs();
            range
                .filter_map(|n| {
                    let line = logs.rows.get(rows.row(n))?;
                    let color = match line.level.as_str() {
                        "warning" => cx.theme().warning,
                        "error" => cx.theme().danger,
                        "debug" => cx.theme().muted_foreground,
                        _ => emphasis(cx),
                    };
                    let message = &line.message[..line.message.floor_char_boundary(1024)];
                    let offset = logs.omitted + rows.row(n);
                    let owner = session.downgrade();
                    Some(
                        h_flex()
                            .id(("log", n))
                            .w_full()
                            .h(px(24.))
                            .gap_2()
                            .px_3()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .child(
                                div()
                                    .w(px(55.))
                                    .flex_shrink_0()
                                    .text_color(color)
                                    .child(t(&line.level).to_owned()),
                            )
                            .when_some(line.local_time.as_deref(), |v, ts| {
                                v.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(cx.theme().muted_foreground)
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .child(ts.to_owned()),
                                )
                            })
                            .child(
                                div()
                                    .truncate()
                                    .min_w_0()
                                    .flex_1()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(message.to_owned()),
                            )
                            .on_click(move |_, w, cx| {
                                if let Some(view) = owner.upgrade() {
                                    let logs = view.read(cx).logs();
                                    if let Some(line) = offset
                                        .checked_sub(logs.omitted)
                                        .and_then(|index| logs.rows.get(index))
                                    {
                                        let message = if V::LIVE {
                                            line.message.clone()
                                        } else {
                                            line.text()
                                        };
                                        if message.len() > 1024 {
                                            document::open(t("Details").to_owned(), message, cx);
                                        } else {
                                            dialog::details(w, cx, &message);
                                        }
                                    }
                                }
                            }),
                    )
                })
                .collect()
        })
        .w_full()
        .flex_1()
        .min_h_0()
        .track_scroll(&state.scroll)
        .on_scroll(cx.listener(|s, _, _, cx| {
            if s.controls().follow {
                s.controls().follow = false;
                cx.notify()
            }
        }));
        body.child(
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(component::scroll::Scrollbar::vertical(&state.scroll)),
        )
    }
}

impl Results {
    pub fn progress(&self, cx: &App) -> Div {
        let mut section = v_flex().gap_2().flex_shrink_0();
        let queue = self.schedule;
        if matches!(queue, schedule::Schedule::Preparing) {
            let label = self
                .preparation
                .as_ref()
                .map(ui::preparation_label)
                .unwrap_or_else(|| queue.label());
            return section.child(
                h_flex()
                    .gap_2()
                    .child(component::spinner::Spinner::new().small())
                    .child(ui::one_line("prep-status", label.clone(), label, cx).flex_1()),
            );
        }
        let gpu = queue.gpu_label();
        let wait = queue.wait_note();
        if queue.waiting() || gpu.is_some() || wait.is_some() {
            let mut line = h_flex().w_full().gap_2().flex_wrap();
            if queue.waiting() {
                line = line
                    .child(icon(Glyph::Clock).text_color(cx.theme().warning))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(queue.label()));
            }
            if let Some(label) = gpu {
                line = line.child(
                    note(label, cx)
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .bg(if queue.waiting() {
                            cx.theme().muted
                        } else {
                            tint(cx)
                        })
                        .text_color(if queue.waiting() {
                            cx.theme().foreground
                        } else {
                            emphasis(cx)
                        }),
                );
            }
            if let Some(message) = wait {
                line = line.child(note(message, cx));
            }
            section = section.child(line);
        }
        if queue.waiting() {
            return section;
        }
        let shown = self
            .progress_message
            .as_deref()
            .unwrap_or_else(|| t("Running"))
            .to_string();
        if let Some(bar) = &self.progress_bar {
            let (value, total) = (bar.value, bar.total);
            let ratio = (value / total).clamp(0., 1.) as f32;
            let label = progress_label(value, total, bar.percent_only);
            section = section
                .child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(
                            ui::one_line("progress-message", shown.clone(), shown, cx)
                                .text_size(px(14.))
                                .text_color(cx.theme().foreground)
                                .flex_1(),
                        )
                        .child(
                            div()
                                .id("progress-value")
                                .test_support()
                                .role(Role::Label)
                                .aria_label(label.clone())
                                .flex_shrink_0()
                                .child(label),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.))
                        .bg(cx.theme().muted)
                        .rounded_full()
                        .child(
                            div()
                                .w(relative(ratio))
                                .h_full()
                                .rounded_full()
                                .bg(emphasis(cx)),
                        ),
                );
        } else {
            section = section.child(
                h_flex()
                    .gap_2()
                    .child(component::spinner::Spinner::new().small())
                    .child(
                        ui::one_line("stage-message", shown.clone(), shown.clone(), cx)
                            .test_support()
                            .role(Role::Label)
                            .aria_label(shown)
                            .text_size(px(14.))
                            .text_color(cx.theme().foreground)
                            .flex_1(),
                    ),
            );
        }
        if !self.rows.is_empty() {
            let count = |k: &str| self.counts.get(k).copied().unwrap_or_default();
            let stats = format!(
                "{} {}   ·   {} {}   ·   {} {}   ·   {} {}   ·   {} {}",
                t("Found"),
                self.rows.len(),
                t("Processed"),
                count("success") + count("failed") + count("skipped"),
                t("success"),
                count("success"),
                t("failed"),
                count("failed"),
                t("skipped"),
                count("skipped")
            );
            section = section.child(note(stats, cx));
        }
        section
    }

    fn batch(
        &self,
        search: &Entity<InputState>,
        width: Pixels,
        w: &mut Window,
        cx: &mut Context<Form>,
    ) -> Div {
        let mut block = v_flex().min_h_0().min_w_0().flex_1();
        let term = search.read(cx).value().trim().to_lowercase();
        let rows = self
            .visible
            .select(self.rows.len(), &self.filter, &term, |ix| {
                let r = &self.rows[ix];
                (self.filter.is_empty() || r["status"] == self.filter)
                    && (term.is_empty()
                        || ["source", "label", "id", "message"].into_iter().any(|k| {
                            r[k].as_str()
                                .is_some_and(|v| v.to_lowercase().contains(&term))
                        }))
            });
        let weak = cx.weak_entity();
        let filter = if self.filter.is_empty() {
            t("All items")
        } else {
            t(&self.filter)
        };
        let label = format!("{} ({})", filter, rows.len());
        let selected = self.filter.clone();
        let menu = if width < px(500.) {
            Button::new("filter")
                .icon(icon(Glyph::ListFilter))
                .tooltip(label)
                .when(!self.filter.is_empty(), |b| b.bg(ui::selected(cx)))
        } else {
            button("filter", Glyph::ChevronDown, label)
        }
        .ghost()
        .dropdown_menu(move |mut menu, _, cx| {
            for status in [
                "",
                "success",
                "failed",
                "skipped",
                "pending",
                "running",
                "cancelled",
            ] {
                let weak = weak.clone();
                let label = t(if status.is_empty() {
                    "All items"
                } else {
                    status
                });
                menu = menu.item(ui::menu_option(label, selected == status, cx).on_click(
                    move |_, _, cx| {
                        let _ = weak.update(cx, |f, cx| {
                            f.result.filter = status.into();
                            f.result.paused = true;
                            cx.notify()
                        });
                    },
                ));
            }
            menu
        });
        block = block.child(
            h_flex()
                .pb_2()
                .flex_shrink_0()
                .gap_2()
                .child(menu)
                .child(
                    div().flex_1().min_w_0().child(
                        input_field(search, w, cx)
                            .cleanable(true)
                            .prefix(icon(Glyph::Search)),
                    ),
                )
                .when_some(self.current, |v, ix| {
                    v.child(
                        Button::new("locate")
                            .icon(icon(Glyph::Locate))
                            .tooltip(t("Current item"))
                            .ghost()
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.filter_text.update(cx, |i, cx| i.set_value("", w, cx));
                                s.result.paused = false;
                                s.result.filter.clear();
                                s.result.list.scroll_to_item(ix, ScrollStrategy::Center);
                                cx.notify();
                            })),
                    )
                })
                .when(!self.final_value.is_null() && self.counts.get("failed").copied().unwrap_or_default() > 0, |bar| {
                    bar.child(
                        Button::new("copy-failures").ghost().size(px(32.)).icon(icon(Glyph::Copy))
                            .tooltip(t("Copy failed items and reasons"))
                            .on_click(cx.listener(|s,_,w,cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(s.result.failed_report()));
                                w.push_notification(component::notification::Notification::success(t("Failures copied")),cx);
                            }))
                    ).when(self.retry.draft.is_some(),|bar| bar.child(
                        Button::new("retry-failed").ghost().icon(icon(Glyph::RefreshCw))
                            .when(width >= px(600.), |b| b.label(t("Retry failed items")))
                            .tooltip(t("Open a draft for the failed items with the original parameters"))
                            .on_click(cx.listener(|s,_,_,cx| {
                                if let Some(request)=s.result.retry.draft.clone() {
                                    s.open_retry(request,cx);
                                }
                            }))
                    )).when_some(self.retry.unavailable, |bar, reason| {
                        bar.child(
                            Button::new("retry-unavailable").ghost().icon(icon(Glyph::Info))
                                .tooltip(t(reason))
                                .on_click(move |_, w, cx| dialog::details(w, cx, t(reason)))
                        )
                    })
                }),
        );
        let entity = cx.entity();
        let list = uniform_list("batch", rows.len(), move |range, _, cx| {
            let narrow = width < px(540.);
            let form = entity.read(cx);
            let automated = manifest::batch_input(form.entry()).is_some();
            let result = &form.result;
            range
                .map(|index| {
                    let ix = rows.row(index);
                    let record = &result.rows[ix];
                    let status = text(&record["status"]);
                    let label = record["label"]
                        .as_str()
                        .or_else(|| Path::new(record["source"].as_str()?).file_name()?.to_str())
                        .unwrap_or_else(|| record["id"].as_str().unwrap_or_default())
                        .to_string();
                    let current = result.current == Some(ix);
                    let row = h_flex()
                        .w_full()
                        .gap_2()
                        .px_2()
                        .h(px(36.))
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .when(current, |d| d.bg(ui::selected(cx)))
                        .child(
                            ui::one_line(
                                ("batch-input", ix),
                                label.clone(),
                                record["source"]
                                    .as_str()
                                    .filter(|v| !v.is_empty())
                                    .unwrap_or(&label)
                                    .to_owned(),
                                cx,
                            )
                            .flex_1()
                            .text_ellipsis_middle()
                            .text_color(cx.theme().foreground)
                            .text_size(px(14.)),
                        )
                        .child(
                            note(t(&status).to_owned(), cx)
                                .w(px(78.))
                                .flex_shrink_0()
                                .when(status == "failed", |d| d.text_color(cx.theme().danger)),
                        );
                    let mut actions = h_flex()
                        .w(relative(0.35))
                        .flex_shrink_0()
                        .gap_1()
                        .overflow_hidden();
                    let files: Vec<PathBuf> = array(&record["artifacts"])
                        .iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .filter(|path| path.is_absolute())
                        .collect();
                    let reason = result.item_reason(record);
                    let has_outputs = automated && entries(&record["outputs"]).next().is_some();
                    if has_outputs {
                        let target = entity.clone();
                        actions = actions.child(
                            Button::new(("item-outputs", ix))
                                .size(px(26.))
                                .ghost()
                                .icon(icon(Glyph::Eye))
                                .accessibility_label(t("View item results"))
                                .tooltip(t("View item results"))
                                .on_click(move |_, _, cx| {
                                    target.update(cx, |form, cx| {
                                        form.result.focus_item(Some(ix));
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    if let Some(reason) = reason {
                        let reason = reason.to_string();
                        actions = actions.child(
                            Button::new(("reason", ix))
                                .xsmall()
                                .ghost()
                                .icon(icon(Glyph::Info))
                                .tooltip(reason.clone())
                                .on_click(move |_, w, cx| {
                                    dialog::details(w, cx, &reason);
                                }),
                        );
                    }
                    if files.is_empty() {
                        if let Some(reason) = reason {
                            actions = actions.child(
                                ui::one_line(
                                    ("batch-reason", ix),
                                    reason.to_string(),
                                    reason.to_string(),
                                    cx,
                                )
                                .flex_1(),
                            );
                        }
                    } else {
                        let inline = if width < px(380.) || (narrow && has_outputs) {
                            0
                        } else if narrow {
                            usize::from(reason.is_none())
                        } else if reason.is_some() || has_outputs {
                            1
                        } else {
                            2
                        };
                        for (j, path) in files.iter().take(inline).cloned().enumerate() {
                            let ext = path
                                .extension()
                                .and_then(|s| s.to_str())
                                .filter(|ext| ext.len() <= 5)
                                .map(str::to_uppercase)
                                .unwrap_or_else(|| t("Open").to_string());
                            actions = actions.child(
                                Button::new(format!("artifact-{ix}-{j}"))
                                    .ghost()
                                    .h(px(28.))
                                    .bg(surface(cx))
                                    .label(ext)
                                    .tooltip(path.display().to_string())
                                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
                            );
                        }
                        actions = actions.child(
                            Button::new(("artifact-menu", ix))
                                .ghost()
                                .icon(icon(Glyph::ChevronDown))
                                .accessibility_label(t("File actions"))
                                .tooltip(t("File actions"))
                                .when(!narrow && files.len() > inline, |button| {
                                    button.label(format!("+{}", files.len() - inline))
                                })
                                .dropdown_menu(move |mut menu, w, cx| {
                                    for file in &files {
                                        let path = file.clone();
                                        let label = file
                                            .file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy()
                                            .into_owned();
                                        menu = menu.submenu(label, w, cx, move |submenu, _, _| {
                                            let open = path.clone();
                                            let reveal = path.clone();
                                            let copy = path.display().to_string();
                                            submenu
                                                .item(PopupMenuItem::new(t("Open")).on_click(
                                                    move |_, _, cx| cx.open_with_system(&open),
                                                ))
                                                .item(
                                                    PopupMenuItem::new(t("Show in folder"))
                                                        .on_click(move |_, _, cx| {
                                                            cx.reveal_path(&reveal)
                                                        }),
                                                )
                                                .item(PopupMenuItem::new(t("Copy path")).on_click(
                                                    move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(copy.clone()),
                                                        )
                                                    },
                                                ))
                                        });
                                    }
                                    menu
                                }),
                        );
                    }
                    let source = record["source"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .map(str::to_owned);
                    let diagnostic = record["message"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .map(str::to_owned);
                    row.child(actions)
                        .id(("item-row", ix))
                        .context_menu(move |mut menu, _, _| {
                            if let Some(path) = source.clone() {
                                let file = PathBuf::from(&path);
                                menu = menu.item(PopupMenuItem::new(t("Copy path")).on_click(
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            path.clone(),
                                        ))
                                    },
                                ));
                                if file.is_absolute() {
                                    menu = menu.item(
                                        PopupMenuItem::new(t("Show in folder"))
                                            .on_click(move |_, _, cx| cx.reveal_path(&file)),
                                    );
                                }
                            }
                            if let Some(message) = diagnostic.clone() {
                                menu = menu.item(PopupMenuItem::new(t("Copy message")).on_click(
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            message.clone(),
                                        ))
                                    },
                                ));
                            }
                            menu
                        })
                })
                .collect()
        })
        .track_scroll(&self.list)
        .w_full()
        .flex_1()
        .min_h_0()
        .on_scroll(cx.listener(|s, _, _, _| s.result.paused = true));
        block
            .child(
                h_flex()
                    .text_size(ui::CAPTION_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .flex_shrink_0()
                    .gap_2()
                    .w_full()
                    .px_2()
                    .py_1()
                    .child(div().flex_1().min_w_0().child(t("Input")))
                    .child(div().w(px(78.)).flex_shrink_0().child(t("Status")))
                    .child(div().w(relative(0.35)).flex_shrink_0().child(t("Results"))),
            )
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(component::scroll::Scrollbar::vertical(&self.list)),
            )
    }
    pub fn render(
        &self,
        form: &Form,
        width: Pixels,
        w: &mut Window,
        cx: &mut Context<Form>,
    ) -> Div {
        let busy = form.busy();
        let specs = &form.entry()["outputs"];
        let manifest = &form.pkg.manifest;
        let mut area = v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .pt_3();
        if busy {
            area = area.child(self.progress(cx))
        }
        let details = &self.final_value["error"]["details"];
        if details["needsPreparation"] == true {
            let groups = array(&details["groups"])
                .iter()
                .filter_map(Value::as_str)
                .map(|id| {
                    let name = display_text(&manifest["dependencies"][id]["name"]);
                    if name.is_empty() { id.to_owned() } else { name }
                })
                .collect::<Vec<_>>();
            let mut hint = t("This app needs additional runtime components.").to_owned();
            if manifest["runtime"]["type"] == "nodejs" {
                hint.push_str(&format!("  Node.js ≥ {}", mocubie_core::NODE_MIN_VERSION));
            }
            area = area.child(
                ui::one_line(
                    "prepare-runtime",
                    hint,
                    text(&self.final_value["error"]["message"]),
                    cx,
                )
                .text_color(cx.theme().danger),
            );
            if !groups.is_empty() {
                area = area.child(note(groups.join(", "), cx));
            }
            if let Some(size) = details["estimatedDownloadBytes"].as_u64() {
                area = area.child(note(ui::download_label(size), cx));
            }
            if details["canPrepare"] != true {
                area = area.child(note(
                    t("Check your local programs in Settings → Environment."),
                    cx,
                ));
            }
        } else if let Some(msg) = self.final_value["error"]["message"].as_str() {
            let detail = failure_details(&self.final_value);
            let (message, setting) = program_guidance(&self.final_value["error"], manifest)
                .unwrap_or_else(|| (msg.to_owned(), None));
            area = area.child(
                h_flex()
                    .gap_2()
                    .min_h(px(32.))
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_h(px(88.))
                            .text_color(cx.theme().danger)
                            .child(message)
                            .overflow_y_scrollbar(),
                    )
                    .child(
                        Button::new("error-details")
                            .ghost()
                            .icon(icon(Glyph::Eye))
                            .tooltip(t("Failure details"))
                            .on_click(move |_, _, cx| {
                                document::open(t("Error").to_owned(), detail.clone(), cx)
                            }),
                    ),
            );
            if let Some(id) = setting {
                area = area.child(
                    h_flex().child(
                        button("fix-program", Glyph::Settings, t("Package settings"))
                            .on_click(cx.listener(move |s, _, _, cx| s.open_setting(&id, cx))),
                    ),
                );
            }
        }

        let output = entries(self.displayed_outputs()).next().is_some()
            || entries(&self.summary).next().is_some()
            || !self.details.is_empty();
        let have_rows = !self.rows.is_empty();
        if !busy && self.final_value["status"] == "skipped" {
            let reason = self.final_value["message"]
                .as_str()
                .filter(|message| !message.trim().is_empty());
            let standalone = !output && !have_rows;
            let notice = v_flex()
                .min_w_0()
                .min_h_0()
                .gap_2()
                .when(standalone, |v| {
                    v.flex_1()
                        .items_center()
                        .justify_center()
                        .child(
                            icon(Glyph::Info)
                                .size(px(40.))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(heading(t("Skipped")))
                })
                .when_some(reason, |v, reason| {
                    v.child(
                        ui::feedback("skip-message", reason.to_owned(), false, cx)
                            .test_support()
                            .role(Role::Label)
                            .aria_label(reason.to_owned())
                            .max_w_full()
                            .text_color(cx.theme().muted_foreground),
                    )
                });
            if standalone || reason.is_some() {
                area = area.child(notice);
            }
        }
        let item = self.focused_item();
        if let Some(row) = item {
            let label = row["label"]
                .as_str()
                .or_else(|| row["source"].as_str())
                .or_else(|| row["id"].as_str())
                .unwrap_or_default();
            area = area.child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .flex_shrink_0()
                    .child(
                        button("back-to-items", Glyph::ArrowLeft, t("Items"))
                            .ghost()
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.result.show_items();
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::one_line("item-name", label.to_owned(), text(&row["source"]), cx)
                            .flex_1()
                            .text_ellipsis_middle(),
                    ),
            );
        } else if have_rows {
            let results = output
                && self.show_outputs.unwrap_or(
                    !busy
                        && self.rows.len() == 1
                        && self.final_value["status"] == "success"
                        && entries(&self.outputs).next().is_some(),
                );
            if output {
                let bar = h_flex()
                    .gap_1()
                    .flex_shrink_0()
                    .rounded(px(10.))
                    .bg(surface(cx))
                    .p(px(3.))
                    .child(
                        tab(
                            "items-tab",
                            format!("{}  {}", t("Items"), self.rows.len()),
                            !results,
                            w,
                            cx,
                        )
                        .test_support()
                        .role(Role::Tab)
                        .aria_label(t("Items"))
                        .aria_selected(!results)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.result.show_outputs = Some(false);
                            cx.notify()
                        })),
                    )
                    .child(
                        tab("outputs-tab", t("Results"), results, w, cx)
                            .test_support()
                            .role(Role::Tab)
                            .aria_label(t("Results"))
                            .aria_selected(results)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.result.show_outputs = Some(true);
                                cx.notify()
                            })),
                    );
                area = area.child(bar);
            }
            if !results {
                return area.child(self.batch(&form.filter_text, width, w, cx));
            }
        }
        if !busy && !output && self.rows.is_empty() && self.final_value.is_null() {
            area = area.child(
                v_flex()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(
                        icon(Glyph::Inbox)
                            .size(px(32.))
                            .text_color(cx.theme().muted_foreground.opacity(0.65)),
                    )
                    .child(note(t("Results will appear here"), cx)),
            );
        } else if !busy && !output && self.final_value["status"] == "success" {
            area = area.child(
                v_flex()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .gap_2()
                    .child(
                        icon(Glyph::CircleCheck)
                            .size(px(40.))
                            .text_color(emphasis(cx)),
                    )
                    .child(heading(t("Completed successfully"))),
            );
        } else if output {
            let mut list = v_flex()
                .id("outputs")
                .min_h_0()
                .gap_2()
                .overflow_y_scroll()
                .flex_1()
                .pr_2()
                .pb_3();
            if item.is_none() && entries(&self.summary).next().is_some() {
                list = list.child(summary_grid(
                    &self.summary,
                    &form.entry()["summary"],
                    width,
                    cx,
                ));
            }
            for (index, (id, value)) in entries(self.displayed_outputs()).enumerate() {
                let spec = &specs[id];
                let label = display_text(&spec["label"]);
                let title = if label.is_empty() { id.clone() } else { label };
                let mut block = v_flex()
                    .min_w_0()
                    .gap_2()
                    .flex_shrink_0()
                    .pt_2()
                    .child(heading(title).text_size(ui::BODY_SIZE));
                if value.is_array() {
                    block = block.child(self.table(id, spec, w, cx));
                } else {
                    block = block.child(self.output_row(index.to_string(), value, spec, w, cx));
                }
                list = list.child(block);
            }
            for (index, detail) in self.details.iter().enumerate().filter(|_| item.is_none()) {
                let body = detail.open.then(|| {
                    h_flex()
                        .items_start()
                        .min_w_0()
                        .p_3()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(detail.text.replace("\r\n", "\n")),
                        )
                        .child(
                            Button::new(("copy-detail", index))
                                .ghost()
                                .icon(icon(Glyph::Copy))
                                .tooltip(t("Copy"))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(item) = s.result.details.get(index) {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            item.text.clone(),
                                        ));
                                    }
                                })),
                        )
                });
                list = list.child(
                    ui::Disclosure::new(
                        format!("detail-{index}"),
                        Glyph::ScrollText,
                        &detail.title,
                        "",
                    )
                    .render(
                        body,
                        cx.listener(move |s, _, _, cx| {
                            if let Some(item) = s.result.details.get_mut(index) {
                                item.open = !item.open;
                                cx.notify();
                            }
                        }),
                        cx,
                    ),
                );
            }
            area = area.child(list.overflow_y_scrollbar());
        }
        area
    }
}

fn is_path(field: &Value) -> bool {
    field["type"] == "file" || field["type"] == "directory" || field["type"].is_array()
}

// Standalone values can use more of the result panel. List items share a
// fixed-height row, so never expand them. Copy always uses the full value.
fn output_excerpt(label: &str, spec: &Value) -> Vec<String> {
    let count = if spec["multiple"] != true
        && matches!(spec["type"].as_str(), Some("string" | "json" | "object"))
    {
        5
    } else {
        1
    };
    let mut lines = label.lines().peekable();
    let mut excerpt = Vec::new();
    for index in 0..count {
        let Some(line) = lines.next() else { break };
        let end = line.floor_char_boundary(240);
        let mut text = line[..end].to_owned();
        if end < line.len() || (index + 1 == count && lines.peek().is_some()) {
            text.push('…');
        }
        excerpt.push(text);
    }
    excerpt
}

impl Results {
    fn output_row(&self, index: String, value: &Value, spec: &Value, w: &Window, cx: &App) -> Div {
        let label = if value.is_object() {
            serde_json::to_string_pretty(value).unwrap_or_default()
        } else {
            text(value)
        };
        let mut row = h_flex().gap_1().min_w_0().w_full().min_h(px(34.));
        if let Some(link) = PathLink::for_output(value, spec) {
            row = row.child(
                link.render(format!("path-{index}"), &self.menu_focus, w, cx)
                    .flex_1(),
            );
            let open = link.clone();
            row = row
                .child(
                    Button::new(format!("open-{index}"))
                        .ghost()
                        .icon(icon(Glyph::ExternalLink))
                        .accessibility_label(t("Open"))
                        .tooltip(t("Open"))
                        .on_click(move |_, _, cx| open.activate(ClickAction::Open, cx)),
                )
                .child(
                    Button::new(format!("reveal-{index}"))
                        .ghost()
                        .icon(icon(Glyph::FolderOpen))
                        .accessibility_label(t("Show in folder"))
                        .tooltip(t("Show in folder"))
                        .on_click(move |_, _, cx| link.activate(ClickAction::Reveal, cx)),
                );
        } else {
            row = row.child(
                v_flex().min_w_0().flex_1().children(
                    output_excerpt(&label, spec)
                        .into_iter()
                        .map(|line| div().min_w_0().truncate().child(line)),
                ),
            );
        }
        if spec["type"] == "url" {
            let address = label.clone();
            row = row.child(
                Button::new(format!("link-{index}"))
                    .ghost()
                    .icon(icon(Glyph::ExternalLink))
                    .tooltip(t("Open"))
                    .on_click(move |_, _, cx| cx.open_url(&address)),
            );
        }
        row.child(
            component::clipboard::Clipboard::new(format!("copy-{index}"))
                .with_size(component::Size::Medium)
                .value(label)
                .tooltip(t("Copy")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Logs, Results, metric_value, program_guidance, progress_label, save_log};
    use std::time::{Duration, Instant};

    #[test]
    fn skipped_runs_accept_optional_messages_without_an_error_or_outputs() {
        for value in [
            json!({"status":"skipped"}),
            json!({"status":"skipped", "message":"Already exported", "outputs":{}}),
        ] {
            let mut result = Results::default();
            result.accept(json!({"type":"result", "value":value}));
            assert_eq!(result.final_value["message"], value["message"]);
            assert_eq!(result.errors(), 0);
            assert!(!result.show_items());
            assert!(result.retry.draft.is_none());
        }
    }

    #[test]
    fn focused_outputs_follow_the_item_across_the_final_snapshot() {
        let mut result = Results::default();
        let a = json!({"id":"a","status":"success","outputs":{"files":["a.txt"], "note":"first"}});
        let b = json!({"id":"b","status":"success","outputs":{"files":["b.txt","c.txt"], "note":"second"}});
        result.accept(json!({"type":"item","value":a}));
        result.accept(json!({"type":"item","value":b}));
        result.focus_item(Some(1));
        assert_eq!(result.displayed_outputs(), &b["outputs"]);
        result.accept(
            json!({"type":"result","value":{"status":"success","outputs":{},"items":[b,a]}}),
        );
        assert_eq!(result.displayed_outputs(), &b["outputs"]);
        assert!(result.show_items());
        assert_eq!(result.displayed_outputs(), &json!({}));
        result.focus_item(Some(1));
        assert_eq!(result.displayed_outputs(), &a["outputs"]);
    }

    #[test]
    fn standalone_values_show_multiple_lines_and_list_rows_stay_compact() {
        let mut spec = json!({"type":"string"});
        let source = "one\r\ntwo\nthree\nfour\nfive\nsix";
        assert_eq!(
            super::output_excerpt(source, &spec),
            ["one", "two", "three", "four", "five…"]
        );
        assert_eq!(super::output_excerpt("one\ntwo\n", &spec), ["one", "two"]);
        assert_eq!(
            super::output_excerpt("{\n  \"count\": 1\n}", &json!({"type":"json"})),
            ["{", "  \"count\": 1", "}"]
        );
        spec["multiple"] = json!(true);
        assert_eq!(super::output_excerpt(source, &spec), ["one…"]);
        let line = format!("{}é", "x".repeat(239));
        assert_eq!(
            super::output_excerpt(&line, &spec),
            [format!("{}…", "x".repeat(239))]
        );
    }

    #[test]
    fn failure_details_include_log_reference_without_copying_private_data() {
        let result = json!({"runId":"run-01","error":{
            "message":"Cannot read input","code":"input_error","field":"inputs.document",
            "details":{"payload":"private"}
        }});
        let shown = super::failure_details(&result);
        for part in [
            "run-01",
            "Cannot read input",
            "input_error",
            "inputs.document",
        ] {
            assert!(shown.contains(part));
        }
        assert!(!shown.contains("private"));
    }

    #[test]
    fn missing_program_links_use_the_declared_setting_even_for_siblings() {
        let pkg = json!({
            "programs":{"tool":{"setting":"toolPath"},"helper":{"siblingOf":"tool"}},
            "settings":{"fields":{"toolPath":{"type":"file","label":"Tool location"}}}
        });
        let mut error =
            json!({"code":"missing_program","details":{"program":"helper","setting":"toolPath"}});
        let (message, target) = program_guidance(&error, &pkg).unwrap();
        assert!(message.contains("helper") && message.contains("Tool location"));
        assert_eq!(target.as_deref(), Some("toolPath"));
        error["details"]["setting"] = json!("unknown");
        assert!(program_guidance(&error, &pkg).unwrap().1.is_none());
        error["details"]["setting"] = json!(null);
        assert!(program_guidance(&error, &pkg).unwrap().0.contains("PATH"));
        error["code"] = json!("missing_dependency");
        assert!(program_guidance(&error, &pkg).is_none());
    }

    #[test]
    fn progress_counts_only_complete_items_but_keeps_fraction_for_percent() {
        let count = |value, total| progress_label(value, total, false);
        assert_eq!(count(92.02905727034754, 106.), "92 / 106   87%");
        assert_eq!(count(5.95, 7.), "5 / 7   85%");
        assert_eq!(count(99.9, 100.), "99 / 100   99%");
        assert_eq!(count(100., 100.), "100 / 100   100%");
        assert_eq!(count(1.234567, 2.5), "1.23 / 2.50   49%");
    }

    #[test]
    fn download_status_does_not_contribute_to_recognition_progress_or_eta() {
        let mut results = Results::default();
        let now = Instant::now();
        results.observe_progress(&json!({"message":"Downloading 73.1 / 73.1 MiB"}), now);
        assert!(results.progress_bar.is_none());
        let mut report = |s, format, value, total| {
            let time = now + Duration::from_secs(s);
            results.observe_progress(
                &json!({"message":"Work","format":format,"value":value,"total":total}),
                time,
            );
            let bar = results.progress_bar.as_ref().unwrap();
            (
                progress_label(bar.value, bar.total, bar.percent_only),
                bar.remaining(time),
            )
        };
        assert_eq!(report(5, "percent", 0., 1.), ("0%".into(), None));
        assert_eq!(report(7, "percent", 0.5, 1.), ("50%".into(), Some(2)));
        assert_eq!(report(8, "percent", 0.999, 1.).0, "99%");
        assert_eq!(report(9, "other", 1., 1.), ("1 / 1   100%".into(), None));
    }

    #[test]
    fn remaining_time_excludes_queue_and_counts_down_between_advances() {
        let mut r = Results::default();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        r.schedule
            .observe(&json!({"state":"waiting","position":2}), start);
        r.schedule
            .observe(&json!({"state":"running","waitMs":60000}), at(60));
        let first = json!({"message":"Reading","value":0.5,"total":2});
        r.observe_progress(&first, at(70));
        let remaining = |r: &Results, s| r.progress_bar.as_ref()?.remaining(at(s));
        assert_eq!(remaining(&r, 70), Some(30));
        r.observe_progress(&first, at(75));
        assert_eq!(remaining(&r, 75), Some(25));
        assert_eq!(remaining(&r, 100), None);
        r.observe_progress(&json!({"message":"Next","value":1,"total":2}), at(102));
        assert_eq!(remaining(&r, 102), Some(42));
        r.observe_progress(&json!({"message":"Done","value":2,"total":2}), at(140));
        assert_eq!(remaining(&r, 140), None);
    }

    #[test]
    fn remaining_time_restarts_after_a_stage_change() {
        let mut r = Results::default();
        let start = Instant::now();
        r.schedule.observe(&json!({"state":"running"}), start);
        let mut report = |s, value, total| {
            let now = start + Duration::from_secs(s);
            r.observe_progress(&json!({"message":"Work","value":value,"total":total}), now);
            r.progress_bar.as_ref()?.remaining(now)
        };
        assert_eq!(report(10, 0, 8), None);
        assert_eq!(report(10, 1, 8), None);
        assert_eq!(report(14, 2, 8), Some(12));
        assert_eq!(report(16, 1, 8), None);
        assert_eq!(report(18, 2, 8), Some(12));
        assert_eq!(report(20, 3, 10), None);
        assert_eq!(report(25, 5, 10), Some(13));
        r.observe_progress(
            &json!({"message":"Saving"}),
            start + Duration::from_secs(26),
        );
        assert!(r.progress_bar.is_none());
    }

    #[test]
    fn detail_chunks_keep_newlines_order_and_expansion_independently() {
        let mut result = Results::default();
        for (id, title, body) in [("b", "First", "alpha\r"), ("a", "Next", "other")] {
            result.accept(json!({"type":"details","value":{"id":id,"title":title,"text":body}}));
        }
        assert!(!result.details[0].open);
        result.details[0].open = true;
        result
            .accept(json!({"type":"details","value":{"id":"b","title":"First","text":"\n\nbeta"}}));
        result.accept(json!({"type":"result","value":{"status":"success"}}));
        assert_eq!(result.details.len(), 2);
        assert_eq!(result.details[0].title, "First");
        assert_eq!(result.details[0].text, "alpha\r\n\nbeta");
        assert!(result.details[0].open);
        assert!(!result.details[1].open);
        assert_eq!(result.details[1].text, "other");
    }
    #[test]
    fn summary_uses_units_only_for_matching_metrics() {
        let size = json!({"format":"bytes"});
        let time = json!({"format":"durationMs"});
        let count = json!({"unit":"rows"});
        assert_eq!(
            metric_value(&size, &json!(1536)),
            ("1.5 KiB".into(), "1536 B".into())
        );
        assert_eq!(metric_value(&time, &json!(203)).0, "203 ms");
        assert_eq!(
            metric_value(&time, &json!(7360)),
            ("7.36 s".into(), "7360 ms".into())
        );
        assert_eq!(metric_value(&count, &json!(9642)).0, "9642 rows");
        assert_eq!(metric_value(&count, &json!("unknown")).0, "unknown");
        assert_eq!(metric_value(&json!(null), &json!(7360)).0, "7360");
    }
    use serde_json::json;

    #[test]
    fn multiline_logs_filter_by_severity_and_text_and_evict_old_lines() {
        let mut logs = Logs::default();
        for _ in 0..10000 {
            logs.push("info", "old")
        }
        logs.push("error", "Failed\r\nNext");
        let matches = logs.matching("error", "fail");
        assert_eq!((matches.len(), matches.row(0)), (1, 9998));
        assert_eq!(logs.matching("info", "fail").len(), 0);
        assert_eq!(logs.matching("", "next").row(0), 9999);
        assert_eq!(logs.omitted, 2);
        logs.push("info", "Next");
        let revised = logs.matching("", "next");
        assert_eq!(
            (revised.len(), revised.row(0), revised.row(1)),
            (2, 9998, 9999)
        );
        assert!(matches!(logs.matching("", ""), super::Visible::All(10000)));
        assert_eq!(logs.omitted, 3);
        assert_eq!(logs.errors, 1);
    }
    #[test]
    fn exporting_logs_cannot_overwrite_an_existing_file() {
        let path = std::env::temp_dir().join(format!("mocubie-{}.log", uuid::Uuid::new_v4()));
        save_log(&path, "first").unwrap();
        assert!(save_log(&path, "second").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn progressive_rows_are_replaced_by_the_terminal_snapshot() {
        let mut r = Results::default();
        r.accept(json!({"type":"append","key":"rows","part":[{"n":1}]}));
        r.accept(json!({"type":"append","key":"rows","part":[{"n":2}]}));
        assert_eq!(r.outputs["rows"], json!([{"n":1},{"n":2}]));
        r.accept(json!({"type":"result","value":{"status":"success","outputs":{"rows":[{"n":3}]},"summary":{}}}));
        assert_eq!(r.outputs["rows"], json!([{"n":3}]));
    }
    #[test]
    fn terminal_errors_also_reach_the_console_once() {
        for logged in [true, false] {
            let mut r = Results::default();
            if logged {
                r.accept(json!({"type":"log","level":"error","message":"Invalid field"}));
            }
            r.accept(json!({"type":"result","value":{"status":"failed","error":{"message":"Invalid field"}}}));
            assert_eq!(r.errors(), 1);
        }
    }

    #[test]
    fn items_update_in_place_and_progress_can_become_indeterminate() {
        let mut r = Results::default();
        assert!(!r.show_items());
        r.accept(json!({"type":"progress","message":"Count","value":1,"total":3}));
        r.accept(json!({"type":"progress","message":"Scan"}));
        assert!(r.progress_bar.is_none());
        for (id, status) in [
            ("a", "running"),
            ("b", "failed"),
            ("a", "success"),
            ("a", "success"),
        ] {
            r.accept(json!({"type":"item","value":{"id":id,"status":status}}));
        }
        assert!(r.show_items());
        assert_eq!(r.show_outputs, Some(false));
        assert_eq!(r.rows.len(), 2);
        assert_eq!(r.rows[0]["id"], "a");
        assert_eq!(r.counts["success"], 1);
        assert_eq!(r.counts["running"], 0);
    }
}
