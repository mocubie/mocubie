use super::*;
use component::InteractiveElementExt as _;
use results::Results;

mod autocomplete;
mod conditions;
mod configuration;
mod dependencies;
mod development;
mod drops;
mod file_label;
#[cfg(target_os = "macos")]
mod mac_menu;
mod path_dialog;
mod path_menu;
mod presets;
mod scroll;
use autocomplete::Autocomplete;
use configuration::Configuration;
const SETTINGS: &str = ":settings";

fn window_role(app: &str) -> sizing::Role {
    if app == SETTINGS {
        sizing::PACKAGE_SETTINGS
    } else {
        sizing::APP
    }
}

// Section and declaration text determine identity. Display labels may
// collide or change while the user is editing a form.
fn in_declaration_order<K: Eq, T>(items: impl IntoIterator<Item = (K, T)>) -> Vec<Vec<T>> {
    let mut groups: Vec<(K, Vec<T>)> = Vec::new();
    for (key, item) in items {
        if let Some((_, members)) = groups.iter_mut().find(|(name, _)| *name == key) {
            members.push(item);
        } else {
            groups.push((key, vec![item]));
        }
    }
    groups.into_iter().map(|(_, members)| members).collect()
}

fn window_title(pkg: &Package, app: &str) -> String {
    if app == SETTINGS {
        return format!(
            "{} · {}",
            display_text(&pkg.manifest["name"]),
            t("Package settings")
        );
    }
    pkg.entry(app)
        .map(|entry| display_text(&entry["name"]))
        .unwrap_or_else(|_| app.into())
}

fn has_app_help(manifest: &Value, app: &str) -> bool {
    manifest["apps"].get(app).is_some() && !array(&manifest["docs"]).is_empty()
}

pub fn open(store: Store, pkg: Package, app: String, request: Value, fresh: bool, cx: &mut App) {
    if app == SETTINGS && !has_settings(&pkg.manifest) {
        return;
    }
    // A button can open another window while its own Form is mutably borrowed.
    // Wait until the event returns before scanning all sessions for a match.
    cx.defer(move |cx| display(store, pkg, app, request, fresh, cx).detach_and_log_err(cx));
}

pub(super) fn display(
    store: Store,
    pkg: Package,
    app: String,
    request: Value,
    fresh: bool,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    if cx.global::<Desktop>().maintenance {
        return Task::ready(Err(anyhow::anyhow!("Storage maintenance in progress")));
    }
    if !fresh || app == SETTINGS {
        let handle = cx
            .global::<Desktop>()
            .sessions
            .iter()
            .rev()
            .filter_map(WeakEntity::upgrade)
            .find_map(|s| {
                let form = s.read(cx);
                (form.pkg.root == pkg.root
                    && form.pkg.id() == pkg.id()
                    && form.pkg.development == pkg.development
                    && form.id == app
                    && form.retry_request.is_none()
                    && (!pkg.development
                        || app == SETTINGS
                        || form.pkg.original() == pkg.original()))
                .then(|| form.window.map(|window| (window, s.clone())))
                .flatten()
            });
        if let Some((handle, existing)) = handle
            && handle
                .update(cx, |_, w, cx| {
                    w.activate_window();
                    if app == SETTINGS
                        && let Some(id) = request["focusSetting"].as_str()
                    {
                        existing.update(cx, |form, cx| form.reveal_setting(id, w, cx));
                    }
                })
                .is_ok()
        {
            return Task::ready(Ok(()));
        }
    }
    let title = window_title(&pkg, &app);
    let opening = window_role(&app).open(&format!("{title} — Mocubie"), cx, move |w, cx| {
        let form = cx.new(|cx| Form::new(store, pkg, app, title, request, w, cx));
        cx.global_mut::<Desktop>().sessions.push(form.downgrade());
        attach(&form, w, cx);
        form
    });
    cx.spawn(async move |_| opening.await.map(|_| ()))
}

pub fn restore(form: Entity<Form>, cx: &mut App) {
    if cx.global::<Desktop>().maintenance {
        return;
    }
    if let Some(handle) = form.read(cx).window
        && handle.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        return;
    }
    let role = window_role(&form.read(cx).id);
    let title = format!("{} — Mocubie", form.read(cx).title);
    role.open(&title, cx, move |w, cx| {
        attach(&form, w, cx);
        cx.refresh_windows();
        form
    })
    .detach_and_log_err(cx);
}

fn notify_finished(form: &Entity<Form>, cx: &mut App) {
    use component::notification::Notification;
    let desktop = cx.global::<Desktop>();
    if desktop.quitting || !desktop.completion_notices {
        return;
    }
    let owner = form.read(cx);
    let result = &owner.result.final_value;
    if result["runId"].is_null() {
        return;
    }
    let Some(window) = cx
        .active_window()
        .or(desktop.library_window)
        .or_else(|| desktop.tasks.as_ref().map(|(handle, _)| *handle))
        .or(owner.window)
    else {
        return;
    };
    if owner.window == Some(window) && owner.started.elapsed() < Duration::from_secs(2) {
        return;
    }
    let message = schedule::final_status(result);
    let notification = match result["status"].as_str() {
        Some("success") => Notification::success(message),
        Some("skipped") => Notification::info(message),
        Some("partial") => Notification::warning(message),
        Some("failed") => Notification::error(message),
        _ => return,
    };
    let store = owner.store.clone();
    let weak = form.downgrade();
    let toast = notification
        .title(owner.title.clone())
        .id1::<Form>(owner.session_id.clone())
        .on_click(move |_, _, cx| {
            let weak = weak.clone();
            let store = store.clone();
            cx.defer(move |cx| {
                if let Some(open) = weak.upgrade() {
                    restore(open, cx);
                } else {
                    panels::tasks(store, true, cx);
                }
            });
        });
    let _ = window.update(cx, |_, w, cx| w.push_notification(toast, cx));
}

fn attach(form: &Entity<Form>, w: &mut Window, cx: &mut App) {
    form.update(cx, |s, cx| {
        s.browse_task = None;
        s.presets_open = false;
        s.window = Some(w.window_handle());
        // A pending provider's reply was addressed to the closed window.
        // Let the restored view query its dependencies again.
        for f in &mut s.fields {
            for provider in [&mut f.provider, &mut f.derive].into_iter().flatten() {
                if provider.loading {
                    provider.refresh = true;
                }
            }
        }
        cx.observe_window_activation(w, |s, w, cx| {
            if !w.is_window_active() {
                return;
            }
            let current = cx.weak_entity();
            let sessions = &mut cx.global_mut::<Desktop>().sessions;
            sessions.retain(|other| other != &current && other.upgrade().is_some());
            sessions.push(current);
            if s.id != SETTINGS {
                s.refresh_on_activation(cx);
            }
            cx.notify();
        })
        .detach();
        w.focus(&s.focus, cx);
    });
    let weak = form.downgrade();
    w.on_window_should_close(cx, move |window, cx| should_close(&weak, window, cx));
}

// Linux uses a client-side titlebar. Its close button skips the native
// should-close callback, so both entry points consult the same prompt.
pub(super) fn should_close(weak: &WeakEntity<Form>, window: &mut Window, cx: &mut App) -> bool {
    let Some(view) = weak.upgrade() else {
        return true;
    };
    if view.read(cx).close_pending
        || view.read(cx).browse_task.is_some()
        || window.has_active_dialog(cx)
    {
        return false;
    }
    if let Some(task) = &view.read(cx).installing {
        task.cancel();
        cx.notify(view.entity_id());
        return false;
    }
    if view.read(cx).settings_dirty(cx) {
        configuration::confirm_close(view, window, cx);
        return false;
    }
    let Some(cancel) = view.read(cx).cancel.clone() else {
        return true;
    };
    let queued = view.read(cx).result.schedule.waiting();
    view.update(cx, |s, _| s.close_pending = true);
    let dialog = dialog::prompt(
        t(if queued {
            "This task is still queued"
        } else {
            "This task is still running"
        }),
        &view.read(cx).title,
    )
    .ask(
        window,
        cx,
        t("Keep window open"),
        &[
            (
                t(if queued {
                    "Wait in background"
                } else {
                    "Continue in background"
                }),
                dialog::Primary,
            ),
            (
                t(if queued { "Cancel task" } else { "Stop task" }),
                dialog::Danger,
            ),
        ],
    );
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let choice = dialog.await;
        let current = view.update(cx, |s, _| {
            s.close_pending = false;
            // Do not close a replacement run if the original task finished
            // while the prompt was open.
            s.cancel
                .as_ref()
                .is_none_or(|run| Arc::ptr_eq(run, &cancel))
        });
        if current && let Some(choice @ (0 | 1)) = choice {
            if choice == 1 {
                cancel.store(true, Ordering::Release)
            }
            let _ = handle.update(cx, |_, w, _| w.remove_window());
        }
    })
    .detach();
    false
}

#[derive(Clone)]
struct Choice {
    source_index: IndexPath,
    label: String,
    value: Value,
}
impl SearchableListItem for Choice {
    type Value = Value;
    fn title(&self) -> SharedString {
        self.label.clone().into()
    }
    fn value(&self) -> &Value {
        &self.value
    }
}
type Choices = SearchableVec<Choice>;
type Picker = Entity<ComboboxState<Choices>>;

enum Control {
    Toggle(bool),
    Edit(Entity<InputState>),
    Multi(Entity<TextareaState>),
    Pick(Picker),
    Autocomplete(Autocomplete),
    Files(Vec<String>),
}

struct Field {
    id: String,
    section: &'static str,
    spec: Value,
    control: Control,
    files_scroll: UniformListScrollHandle,
    provider: Option<Provider>,
    derive: Option<Provider>,
    derived: Value,
    choices: Vec<Value>,
    issue: Option<(Option<Value>, String)>,
    // A control can drop retired choices or coerce a saved value after an
    // upgrade. Require an explicit edit or reset before accepting its fallback.
    stale: Option<Option<Value>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormLayout {
    Split,
    Sidebar,
}

impl FormLayout {
    fn from_entry(entry: &Value) -> Self {
        if entry["formLayout"] == "sidebar" {
            Self::Sidebar
        } else {
            Self::Split
        }
    }

    fn in_workspace(self, field: &Field) -> bool {
        self == Self::Split && field.is_input_or_destination()
    }
}

#[derive(Default)]
struct Provider {
    generation: u64,
    refresh: bool,
    initial: Value,
    query: Option<Value>,
    previous: Option<(Value, Value)>,
    error: Option<String>,
    loading: bool,
    count: usize,
    touched: bool,
}

impl Provider {
    // A single-choice auto-picker has nothing to display while probing.
    // An actual error must stay visible so the user can inspect it and retry.
    fn hide_single_choice(&self) -> bool {
        self.error.is_none() && (self.query.is_none() || self.loading || self.count == 1)
    }

    /// A language change invalidates labels but not the input dependency key.
    /// Keep existing options until replacement labels arrive, so dependent
    /// pickers never observe a transient empty selection.
    fn begin_query(&mut self, key: &Value) -> Option<bool> {
        let same_inputs = self.query.as_ref() == Some(key);
        let forced = std::mem::take(&mut self.refresh);
        if same_inputs && !forced {
            return None;
        }
        Some(same_inputs)
    }
}

fn picker_items(options: &[Value], spec: &Value, val: &Value) -> (Vec<Choice>, Vec<IndexPath>) {
    let items: Vec<_> = options
        .iter()
        .enumerate()
        .map(|(index, o)| Choice {
            source_index: IndexPath::new(index),
            label: display_text(&o["label"]),
            value: o["value"].clone(),
        })
        .collect();
    let values = if spec["multiple"] == true {
        array(val)
    } else {
        std::slice::from_ref(val)
    };
    let mut indices: Vec<_> = values
        .iter()
        .filter_map(|v| items.iter().position(|i| i.value == *v).map(IndexPath::new))
        .collect();
    if indices.is_empty() && !items.is_empty() && spec["options"]["autoSelect"] == "first" {
        indices.push(IndexPath::new(0));
    }
    (items, indices)
}

fn picker_trigger(
    trigger: &component::combobox::ComboboxTriggerContext<Choices>,
    multiple: bool,
    clearable: bool,
    picker: &WeakEntity<ComboboxState<Choices>>,
    cx: &App,
) -> Div {
    let selected = trigger.selection();
    let caption = if selected.is_empty() {
        trigger
            .placeholder()
            .map(ToString::to_string)
            .unwrap_or_default()
    } else {
        let labels = selected
            .iter()
            .map(|(_, item)| item.label.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if multiple && labels.chars().count() > 25 {
            format!("{} {}", t("Selected"), selected.len())
        } else {
            labels
        }
    };
    h_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(selected.is_empty(), |d| {
                    d.text_color(cx.theme().muted_foreground)
                })
                .child(caption),
        )
        .when(clearable && !selected.is_empty(), |row| {
            let picker = picker.clone();
            row.child(
                Button::new("clear-choice")
                    .text()
                    .xsmall()
                    .tab_stop(false)
                    .disabled(trigger.is_disabled())
                    .icon(icon(Glyph::X))
                    .accessibility_label(t("Clear"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = picker.update(cx, |state, cx| state.clear_selection(cx));
                    }),
            )
        })
        .child(ui::dropdown_arrow(trigger.is_open(), cx).with_size(trigger.size()))
}

fn path_selection_text(spec: &Value, items: &[String], batch: bool) -> String {
    if let [path] = items {
        return path.clone();
    }
    let (prompt, unit) = match spec["type"].as_str() {
        Some("file") => ("Choose files", "files"),
        Some("directory") => ("Choose folders", "folders"),
        _ if batch => ("Choose files or a folder", "items"),
        _ => ("Choose files or folders", "items"),
    };
    if items.is_empty() {
        return spec["placeholder"]
            .as_str()
            .filter(|hint| !hint.trim().is_empty())
            .unwrap_or_else(|| t(prompt))
            .to_owned();
    }
    format!("{} {} {}", t("Selected"), items.len(), t(unit))
}

fn locate_button(ix: usize, path: PathBuf) -> Button {
    Button::new(("locate", ix))
        .size(px(27.))
        .disabled(path.as_os_str().is_empty())
        .ghost()
        .icon(icon(Glyph::ExternalLink))
        .tooltip(t("Show in folder"))
        .on_click(move |_, _, cx| {
            if let Ok(path) = std::path::absolute(&path) {
                cx.reveal_path(&path)
            }
        })
}

fn picker_searchable(spec: &Value, count: usize) -> bool {
    spec["searchable"]
        .as_bool()
        .unwrap_or(count > 6 || spec["multiple"] == true)
}

fn picker(
    options: Vec<Value>,
    spec: &Value,
    val: &Value,
    w: &mut Window,
    cx: &mut Context<Form>,
) -> Picker {
    let (items, indices) = picker_items(&options, spec, val);
    let multiple = spec["multiple"] == true;
    let search = picker_searchable(spec, items.len());
    let choices = Choices::from(items);
    let pick = cx.new(|cx| {
        // Selecting in the constructor also paints a keyboard cursor on the
        // first checked row. Seed just the check marks instead.
        let mut state = ComboboxState::new(choices.clone(), vec![], w, cx)
            .multiple(multiple)
            .searchable(search);
        state.set_selected_indices(indices, w, cx);
        state
    });
    cx.subscribe_in(&pick, w, move |_, pick, event, w, cx| {
        let reset_cursor = match event {
            ComboboxEvent::Confirm(_) => true,
            ComboboxEvent::Change(_) => {
                multiple && !w.last_input_was_keyboard() && pick.read(cx).query(cx).is_empty()
            }
        };
        if reset_cursor {
            pick.update(cx, |state, cx| {
                // Kit keeps the last clicked row as the cursor. Rebind the
                // list in one update. Keep source positions for all checks,
                // including those outside the current search results.
                let checked = state
                    .selection()
                    .iter()
                    .map(|(_, item)| item.source_index)
                    .collect::<Vec<_>>();
                if !state.query(cx).is_empty() {
                    state.set_query("", w, cx);
                }
                state.set_items(Choices::from(vec![]), w, cx);
                state.set_items(choices.clone(), w, cx);
                state.set_selected_indices(checked, w, cx);
            });
        }
        cx.notify();
    })
    .detach();
    pick
}

impl Field {
    fn new(
        section: &'static str,
        id: &str,
        spec: &Value,
        initial: Option<&Value>,
        w: &mut Window,
        cx: &mut Context<Form>,
    ) -> Self {
        let value = initial.unwrap_or(&spec["default"]);
        let hint = display_text(&spec["placeholder"]);
        let provider = spec["options"]["provider"].as_str().map(|_| Provider {
            initial: value.clone(),
            ..Provider::default()
        });
        let mut choices = Vec::new();
        let control = if spec["options"].is_object() || spec["options"].is_array() {
            let options = manifest::options(spec).unwrap_or_default();
            choices = options.iter().map(|o| o["value"].clone()).collect();
            if spec["control"] == "autocomplete" {
                Control::Autocomplete(Autocomplete::new(spec, value, options, w, cx))
            } else {
                Control::Pick(picker(options, spec, value, w, cx))
            }
        } else if spec["type"] == "boolean" && spec["multiple"] != true {
            Control::Toggle(value == true)
        } else if manifest::is_path_field(spec) && spec["multiple"] == true {
            Control::Files(array(value).iter().map(text).collect())
        } else if spec["control"] == "multiline"
            || spec["control"] == "json"
            || spec["multiple"] == true
            || matches!(
                spec["type"].as_str(),
                Some("json" | "object" | "array" | "table")
            )
        {
            let initial = if spec["type"] == "string" && spec["multiple"] != true {
                text(value)
            } else if value.is_null() {
                String::new()
            } else {
                serde_json::to_string_pretty(value).unwrap_or_default()
            };
            let input = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .rows(4)
                    .placeholder(hint)
                    .default_value(initial)
            });
            refresh_on_edit(&input, cx);
            Control::Multi(input)
        } else {
            let secret = spec["secret"] == true;
            let hint = if secret {
                t("Enter a secret").to_string()
            } else {
                hint
            };
            let input = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(hint)
                    .masked(secret)
                    .default_value(text(value))
            });
            refresh_on_edit(&input, cx);
            Control::Edit(input)
        };
        let mut field = Self {
            id: id.to_owned(),
            section,
            spec: spec.clone(),
            control,
            files_scroll: UniformListScrollHandle::new(),
            provider,
            derive: None,
            derived: Value::Null,
            choices,
            issue: None,
            stale: None,
        };
        if field.provider.is_none()
            && section == "params"
            && let Some(old) = initial
        {
            let displayed = field.value(cx);
            if !old.is_null()
                && displayed.as_ref() != Some(old)
                && manifest::validate_draft(spec, old).is_err()
            {
                field.stale = Some(displayed.clone());
            }
            field.issue = field.validate(displayed.as_ref()).map(|e| (displayed, e));
        }
        if spec["derive"].is_object() {
            field.derive = Some(Provider {
                initial: field.value(cx).unwrap_or_default(),
                touched: initial.is_some(),
                ..Provider::default()
            });
        }
        field
    }
    fn visible(&self, when: bool) -> bool {
        when && self.derived["visible"] != false
    }
    fn current_issue(&self, cx: &App) -> Option<&str> {
        let (invalid, issue) = self.issue.as_ref()?;
        (self.value(cx) == *invalid).then_some(issue)
    }

    fn validate(&self, value: Option<&Value>) -> Option<String> {
        if self.spec["secret"] == true {
            return None;
        }
        if self
            .stale
            .as_ref()
            .is_some_and(|saved| saved.as_ref() == value)
        {
            return Some(
                t("The saved value is no longer valid. Choose a value or reset this field.").into(),
            );
        }
        let Some(v) = value else {
            return (self.section != "settings"
                && self.spec["required"] == true
                && self.spec.get("default").is_none()
                && self.provider.is_none()
                && self.derive.is_none())
            .then(|| t("A value is required").into());
        };
        if self.spec["control"] == "autocomplete"
            && self.spec["allowCustom"] != true
            && self
                .provider
                .as_ref()
                .is_some_and(|p| !p.loading && p.error.is_none() && p.query.is_some())
            && !self.choices.contains(v)
        {
            return Some(t("value is not an available option").into());
        }
        let (spec, value) = self.validation_input(v);
        let result = if self.section == "settings" {
            manifest::validate_value(&spec, &value, false)
        } else {
            manifest::validate_draft(&spec, &value)
        };
        result.err().map(|e| validation_message(&e))
    }

    fn validation_input(&self, v: &Value) -> (Value, Value) {
        let mut spec = self.spec.clone();
        for k in ["min", "max"] {
            if let Some(val) = self.derived.get(k) {
                spec[k] = val.clone()
            }
        }
        let mut value = v.clone();
        if manifest::is_path_field(&spec) && self.section != "settings" {
            let paths = match &mut value {
                Value::Array(paths) => paths.as_mut_slice(),
                single => std::slice::from_mut(single),
            };
            for item in paths {
                if let Some(path) = item.as_str()
                    && !path.trim().is_empty()
                    && let Ok(absolute) = std::path::absolute(path)
                {
                    *item = json!(absolute);
                }
            }
        }
        if spec["mode"] == "save"
            && spec["type"] == "file"
            && let Some(path) = value.as_str()
            && Path::new(path).extension().is_none()
            && let Some(ext) = spec["extensions"][0]
                .as_str()
                .or_else(|| spec["filters"][0]["extensions"][0].as_str())
        {
            value = json!(Path::new(path).with_extension(ext));
        }
        (spec, value)
    }
    fn is_input_or_destination(&self) -> bool {
        self.section == "inputs" || (self.section == "params" && self.spec["mode"] == "save")
    }
    fn value(&self, cx: &App) -> Option<Value> {
        let spec = &self.spec;
        match &self.control {
            Control::Toggle(v) => Some(json!(v)),
            Control::Files(paths) => {
                if paths.is_empty() {
                    None
                } else {
                    Some(json!(paths))
                }
            }
            Control::Pick(p) => {
                let sel = p.read(cx).selected_values();
                if spec["multiple"] == true {
                    if sel.is_empty() && spec.get("default").is_none() && spec["required"] != true {
                        None
                    } else {
                        Some(json!(sel))
                    }
                } else {
                    sel.into_iter().next()
                }
            }
            Control::Edit(i) => parse_input(spec, i.read(cx).value().as_ref()),
            Control::Autocomplete(editor) => {
                parse_input(spec, editor.input.read(cx).value().as_ref())
            }
            Control::Multi(i) => parse_input(spec, i.read(cx).value().as_ref()),
        }
    }
    fn put_paths(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Form>) {
        let mut paths = paths.into_iter().map(|p| p.display().to_string());
        match &mut self.control {
            Control::Files(items) => {
                for p in paths {
                    if !items.contains(&p) {
                        items.push(p)
                    }
                }
            }
            Control::Edit(input) => {
                if let Some(p) = paths.next() {
                    input.update(cx, |i, cx| i.set_value(p, w, cx))
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

fn validation_message(error: &anyhow::Error) -> String {
    let detail = error.root_cause().to_string();
    let mut message = t(&detail).to_string();
    for (name, label) in [
        ("below min", "Minimum"),
        ("above max", "Maximum"),
        ("below minItems", "Minimum selections"),
        ("above maxItems", "Maximum selections"),
        ("below minLength", "Minimum characters"),
        ("above maxLength", "Maximum characters"),
    ] {
        if let Some(value) = detail
            .strip_prefix(name)
            .and_then(|s| s.strip_prefix(" ("))
            .and_then(|s| s.strip_suffix(')'))
        {
            message = format!("{} {value}", t(label));
            break;
        }
    }
    for context in error
        .chain()
        .take_while(|entry| entry.to_string() != detail)
    {
        let prefix = context.to_string();
        if let Some(index) = prefix
            .strip_prefix("item ")
            .and_then(|s| s.parse::<usize>().ok())
        {
            message = format!("{} {} · {message}", t("Item"), index + 1);
        } else {
            message = format!("{prefix} · {message}");
        }
    }
    message
}

fn parse_input(spec: &Value, raw: &str) -> Option<Value> {
    if raw.is_empty() && (spec["required"] != true || spec["type"] != "string") {
        return None;
    }
    if spec["multiple"] == true
        || matches!(
            spec["type"].as_str(),
            Some("integer" | "number" | "object" | "array" | "json" | "table")
        )
    {
        Some(serde_json::from_str(raw).unwrap_or_else(|_| json!(raw)))
    } else {
        Some(json!(raw))
    }
}

enum FormNotice {
    Info(&'static str),
    Error(String),
}

// Reveal only a clipped field, never shift an already visible control to
// the viewport origin. Coordinates include the current scroll offset.
fn reveal_offset(
    view: Bounds<Pixels>,
    field: Bounds<Pixels>,
    offset: Pixels,
    max: Pixels,
) -> Pixels {
    let delta = if field.top() < view.top() {
        view.top() - field.top()
    } else if field.bottom() > view.bottom() {
        (view.bottom() - field.bottom()).max(view.top() - field.top())
    } else {
        return offset;
    };
    (offset + delta).clamp(-max, px(0.))
}

struct ResizeConsole;

impl Render for ResizeConsole {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

const DEFAULT_CONSOLE_HEIGHT: f32 = 184.;
const MAX_CONSOLE_FRACTION: f32 = 0.8;
const MIN_CONSOLE_HEIGHT: f32 = 104.;

pub struct Form {
    pub(super) store: Store,
    pub pkg: Package,
    id: String,
    pub title: String,
    requested_language: String,
    language_error: Option<String>,
    title_changed: bool,
    session_id: String,
    generation: u64,
    pub window: Option<AnyWindowHandle>,
    focus: FocusHandle,
    fields: Vec<Field>,
    paths: conditions::PathCache,
    split: Entity<component::ResizableState>,
    config: Configuration,
    param_scroll: ScrollHandle,
    input_scroll: ScrollHandle,
    // First invalid field in each scroll area, ordered [sidebar, workspace].
    reveal: [Option<usize>; 2],
    inputs_collapsed: bool,
    // A retry preserves the full input list so setup and output naming see
    // the same candidates as the original run.
    retry_request: Option<Value>,
    browse_task: Option<Task<()>>,
    drop_task: Option<(u64, Task<()>)>,
    activation: Option<Task<()>>,
    validation: Option<(Value, Task<()>)>,
    settings: Value,
    presets: Value,
    pub filter_text: Entity<InputState>,
    presets_open: bool,
    advanced: bool,
    message: Option<FormNotice>,
    pub cancel: Option<Arc<AtomicBool>>,
    close_pending: bool,
    reloading: Option<mocubie_core::Preparation>,
    pub(super) installing: Option<mocubie_core::Preparation>,
    binding: Value,
    checking_environment: bool,
    pub started: Instant,
    pub result: Results,
    pub log_controls: results::Console,
    console: bool,
    console_height: Pixels,
    pub input_label: String,
}

fn shared_settings(store: &Store, pkg: &Package) -> Value {
    let mut settings = store.settings(pkg).unwrap_or_default();
    for (key, f) in entries(&pkg.manifest["settings"]["fields"]) {
        if settings.get(key).is_none()
            && let Some(v) = f.get("default")
        {
            settings[key] = v.clone()
        }
    }
    settings
}

impl Form {
    // Only replace presentation data. Retain raw editor text (including
    // incomplete numbers), dirty settings, focus and the running result.
    fn refresh_language(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let locale = cx.global::<Desktop>().locale.clone();
        self.requested_language = locale.clone();
        self.language_error = None;
        if self.pkg.locale() == locale {
            return;
        }
        let previous = self.pkg.clone();
        cx.spawn_in(w, async move |weak, cx| {
            let target = locale.clone();
            let result = smol::unblock(move || previous.translated(&target)).await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if cx.global::<Desktop>().locale != locale || s.pkg.locale() == locale {
                    return;
                }
                match result {
                    Ok(next) if next.root == s.pkg.root && next.original() == s.pkg.original() => {
                        s.set_language(next, w, cx);
                    }
                    Ok(_) => (),
                    Err(e) => s.language_error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_language(&mut self, pkg: Package, w: &mut Window, cx: &mut Context<Self>) {
        self.title = window_title(&pkg, &self.id);
        self.title_changed = true;
        self.pkg = pkg;
        for (input, key) in [
            (
                &self.filter_text,
                if self.id == SETTINGS {
                    "Search settings and commands"
                } else {
                    "Search items"
                },
            ),
            (&self.log_controls.query, "Search logs"),
        ] {
            input.update(cx, |i, cx| i.set_placeholder(t(key), w, cx));
        }
        for field in &mut self.fields {
            let spec = if self.id == SETTINGS {
                &self.pkg.manifest["settings"]["fields"][&field.id]
            } else {
                &self.pkg.entry(&self.id).expect("unchanged entry")[field.section][&field.id]
            };
            let hint = if spec["secret"] == true {
                t(if self.config.has_secret(&field.id) {
                    "Leave blank to keep the saved value"
                } else {
                    "Enter a secret"
                })
                .to_owned()
            } else {
                text(&spec["placeholder"])
            };
            field.spec = spec.clone();
            if let Some(provider) = &mut field.derive {
                provider.refresh = true;
            }
            match &field.control {
                Control::Edit(input) => input.update(cx, |i, cx| i.set_placeholder(hint, w, cx)),
                Control::Multi(input) => input.update(cx, |i, cx| i.set_placeholder(hint, w, cx)),
                Control::Autocomplete(editor) => {
                    editor.input.update(cx, |i, cx| {
                        i.set_placeholder(Autocomplete::hint(spec), w, cx)
                    });
                    if let Some(provider) = &mut field.provider {
                        provider.refresh = true;
                    } else {
                        editor.set_items(manifest::options(spec).unwrap_or_default(), w, cx);
                    }
                }
                Control::Pick(_) => {
                    if let Some(provider) = &mut field.provider {
                        provider.refresh = true;
                    } else {
                        let value = field.value(cx).unwrap_or_default();
                        let options = manifest::options(spec).unwrap_or_default();
                        field.control = Control::Pick(picker(options, spec, &value, w, cx));
                    }
                }
                _ => (),
            }
        }
    }

    fn field_groups(&self, indices: &[usize]) -> Vec<Vec<usize>> {
        let source = self.pkg.original();
        in_declaration_order(indices.iter().map(|&index| {
            let field = &self.fields[index];
            let section = if self.id == SETTINGS {
                &source["settings"]["fields"]
            } else if let Some(command) = self.id.strip_prefix("command:") {
                &source["settings"]["commands"][command][field.section]
            } else {
                &source["apps"][&self.id][field.section]
            };
            // Host-supplied batch controls have no declaration in the source.
            // Give them a separate group from ungrouped app parameters.
            let group = section.get(&field.id).map(|spec| spec["group"].as_str());
            ((field.section, group), index)
        }))
    }

    fn new(
        store: Store,
        pkg: Package,
        id: String,
        title: String,
        request: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = store.app_state(&pkg, &id).unwrap_or_default();
        let settings = shared_settings(&store, &pkg);
        let filter_text = cx.new(|cx| {
            InputState::new(w, cx).placeholder(t(if id == SETTINGS {
                "Search settings and commands"
            } else {
                "Search items"
            }))
        });
        cx.subscribe(&filter_text, |s, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                s.result.paused = true;
                if s.id == SETTINGS {
                    s.param_scroll.set_offset(point(px(0.), px(0.)));
                }
                cx.notify()
            }
        })
        .detach();
        let mut s = Self {
            store,
            requested_language: pkg.locale().into(),
            language_error: None,
            title_changed: false,
            pkg,
            id,
            title,
            session_id: uuid::Uuid::new_v4().to_string(),
            generation: 0,
            window: None,
            focus: cx.focus_handle(),
            fields: Vec::new(),
            paths: conditions::PathCache::default(),
            split: cx.new(|_| component::ResizableState::default()),
            config: Configuration::default(),
            param_scroll: ScrollHandle::new(),
            input_scroll: ScrollHandle::new(),
            reveal: [None; 2],
            inputs_collapsed: false,
            retry_request: request.get("retryItems").map(|_| request.clone()),
            browse_task: None,
            drop_task: None,
            activation: None,
            validation: None,
            settings,
            presets: state["presets"].clone(),
            filter_text,
            presets_open: false,
            advanced: false,
            message: None,
            cancel: None,
            close_pending: false,
            reloading: None,
            installing: None,
            binding: Value::Null,
            checking_environment: false,
            started: Instant::now(),
            result: Results::default(),
            log_controls: results::Console::new(w, cx),
            console: false,
            console_height: px(DEFAULT_CONSOLE_HEIGHT),
            input_label: String::new(),
        };
        let mut values = json!({"inputs":request["inputs"],"params":state["memory"]});
        if s.retry_request.is_some() {
            values["params"] = json!({});
        }
        for (key, val) in entries(&request["params"]) {
            values["params"][key] = val.clone()
        }
        s.load(&values, w, cx);
        #[cfg(feature = "gui-test")]
        if let Some(result) = GUI_TEST_RESULT.get()
            && s.retry_request.is_none()
        {
            if result["status"] == "running" {
                s.cancel = Some(Arc::new(AtomicBool::new(false)));
                s.started -= Duration::from_millis(result["durationMs"].as_u64().unwrap());
                s.result
                    .schedule
                    .observe(&json!({"state":"running"}), s.started);
                s.result.accept(result["progress"].clone());
            } else {
                let request = s.request(cx);
                if let Ok(app) = s.pkg.entry(&s.id) {
                    s.result.remember_batch(app, &request);
                }
                s.result.accept(json!({"type": "result", "value": result}));
            }
        }
        if s.id == SETTINGS
            && let Some(id) = request["focusSetting"].as_str()
        {
            s.reveal_setting(id, w, cx);
        }
        s
    }
    pub fn busy(&self) -> bool {
        self.cancel.is_some()
    }
    pub(super) fn entry(&self) -> &Value {
        self.pkg.entry(&self.id).unwrap_or(&Value::Null)
    }
    fn batch_input(&self, ix: usize) -> bool {
        let field = &self.fields[ix];
        field.section == "inputs" && manifest::batch_input(self.entry()) == Some(&field.id)
    }
    fn open_app_help(&self, cx: &mut App) {
        crate::help::open(&self.pkg, self.entry().get("help"), cx);
    }
    fn open_package_settings(&self, cx: &mut App) {
        open(
            self.store.clone(),
            self.pkg.clone(),
            SETTINGS.into(),
            json!({}),
            true,
            cx,
        )
    }
    fn is_app(&self) -> bool {
        self.id != SETTINGS && !self.id.starts_with("command:")
    }
    fn load(&mut self, request: &Value, w: &mut Window, cx: &mut Context<Self>) {
        self.validation = None;
        let mut fields = Vec::new();
        if self.id == SETTINGS {
            for (id, spec) in entries(&self.pkg.manifest["settings"]["fields"]) {
                fields.push(Field::new(
                    "settings",
                    id,
                    spec,
                    self.settings.get(id),
                    w,
                    cx,
                ))
            }
        } else {
            for section in ["inputs", "params"] {
                for (id, spec) in entries(&self.entry()[section]) {
                    let initial = request[section].get(id);
                    let singleton = initial
                        .filter(|v| {
                            v.is_string()
                                && section == "inputs"
                                && manifest::batch_input(self.entry()) == Some(id)
                        })
                        .map(|v| json!([v]));
                    fields.push(Field::new(
                        section,
                        id,
                        spec,
                        singleton.as_ref().or(initial),
                        w,
                        cx,
                    ))
                }
            }
        }
        self.reveal = [None; 2];
        self.browse_task = None;
        self.drop_task = None;
        self.paths.clear();
        self.inputs_collapsed = false;
        self.fields = fields;
        self.message = None;
        self.refresh_binding();
        if self.id == SETTINGS {
            self.capture_settings(cx);
            for f in &self.fields {
                if self.config.has_secret(&f.id)
                    && let Control::Edit(input) = &f.control
                {
                    input.update(cx, |i, cx| {
                        i.set_placeholder(t("Leave blank to keep the saved value"), w, cx)
                    });
                }
            }
        }
    }
    fn request(&self, cx: &App) -> Value {
        self.snapshot(cx).into_request()
    }
    fn reload_draft(&self, cx: &App) -> Value {
        // A draft also includes hidden fields and explicit blanks. Derivations
        // that the user hasn't overridden must run against the new manifest.
        let mut values = json!({"inputs": {}, "params": {}});
        for field in &self.fields {
            if field.section != "settings" && field.derive.as_ref().is_none_or(|d| d.touched) {
                values[field.section][&field.id] = field.value(cx).unwrap_or_default();
            }
        }
        values
    }
    fn retry_failed_queries(&mut self) {
        for field in &mut self.fields {
            for provider in [&mut field.provider, &mut field.derive]
                .into_iter()
                .flatten()
            {
                if provider.error.is_some() && !provider.loading {
                    provider.refresh = true;
                }
            }
        }
    }
    fn providers(&mut self, snap: &Value, when: &[bool], w: &mut Window, cx: &mut Context<Self>) {
        if cx.global::<Desktop>().maintenance || self.pkg.locale() != cx.global::<Desktop>().locale
        {
            return;
        }
        let entry = self.pkg.entry(&self.id).unwrap_or(&Value::Null);
        // A dependent picker cannot restore a preset until its parent has
        // produced a value. An empty startup snapshot is not a user edit.
        let pending = self
            .fields
            .iter()
            .filter(|f| {
                [&f.provider, &f.derive]
                    .into_iter()
                    .flatten()
                    .any(|p| p.query.is_none() || p.loading)
            })
            .map(|f| format!("{}.{}", f.section, f.id))
            .collect::<std::collections::HashSet<_>>();
        for (ix, field) in self.fields.iter_mut().enumerate() {
            if field.provider.is_none() && field.derive.is_none() {
                continue;
            }
            let value = field.value(cx);
            if let Some(d) = &mut field.derive
                && !d.touched
                && value.as_ref().unwrap_or(&Value::Null) != &d.initial
            {
                d.touched = true;
            }
            for kind in ["derive", "options"] {
                let derive = kind == "derive";
                let Some(provider) = (if derive {
                    &mut field.derive
                } else {
                    &mut field.provider
                }) else {
                    continue;
                };
                let deps = array(&field.spec[kind]["dependsOn"]);
                if provider.query.is_none()
                    && deps
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|id| pending.contains(id))
                {
                    continue;
                }
                let query: Vec<Value> = deps
                    .iter()
                    .filter_map(|k| k.as_str()?.split_once('.'))
                    .map(|(s, k)| snap[s][k].clone())
                    .collect();
                let visible = when[ix] && (derive || field.derived["visible"] != false);
                let key = json!([visible, query]);
                let Some(same_inputs) = provider.begin_query(&key) else {
                    continue;
                };
                let relabel = same_inputs && provider.count > 0;
                if !derive
                    && !matches!(field.control, Control::Autocomplete(_))
                    && !same_inputs
                    && let Some(old) = provider.query.as_ref()
                {
                    // Track IDs can repeat across unrelated files. Only restore a
                    // selection if the user returns to the same dependency values.
                    if provider.count != 0
                        && let Some(v) = &value
                    {
                        provider.previous = Some((old.clone(), v.clone()));
                    }
                    provider.initial = provider
                        .previous
                        .as_ref()
                        .filter(|(saved, _)| saved == &key)
                        .map(|(_, value)| value.clone())
                        .unwrap_or_default();
                }
                let first_query = provider.query.is_none();
                provider.query = Some(key.clone());
                self.generation += 1;
                provider.generation = self.generation;
                provider.error = None;
                if !relabel {
                    provider.count = 0;
                }
                provider.loading = false;
                let generation = provider.generation;
                if derive {
                    if !same_inputs {
                        field.derived = Value::Null;
                    }
                } else if !relabel {
                    field.stale = None;
                    field.issue = None;
                    field.choices.clear();
                    if let Control::Autocomplete(editor) = &field.control {
                        editor.set_items(Vec::new(), w, cx);
                    } else {
                        field.control =
                            Control::Pick(picker(Vec::new(), &field.spec, &Value::Null, w, cx));
                    }
                }
                if !visible
                    || deps
                        .iter()
                        .filter_map(|k| k.as_str()?.split_once('.'))
                        .any(|(s, k)| {
                            let dependency = if s == "settings" {
                                &self.pkg.manifest["settings"]["fields"][k]
                            } else {
                                &entry[s][k]
                            };
                            dependency["required"] == true && snap[s][k].is_null()
                        })
                {
                    if first_query {
                        // No provider reply will wake any waiting children.
                        cx.notify();
                    }
                    continue;
                }
                provider.loading = true;
                let (store, pkg, app, name) = (
                    self.store.clone(),
                    self.pkg.clone(),
                    self.id.clone(),
                    field.id.clone(),
                );
                let req = json!({"inputs":snap["inputs"],"params":snap["params"]});
                cx.spawn_in(w, async move |weak, cx| {
                    // Debounce typing and discard replies from older snapshots or reloaded packages.
                    smol::Timer::after(Duration::from_millis(180)).await;
                    if !weak
                        .update(cx, |s, cx| {
                            !cx.global::<Desktop>().maintenance
                                && s.fields
                                    .get(ix)
                                    .and_then(|f| {
                                        if derive {
                                            f.derive.as_ref()
                                        } else {
                                            f.provider.as_ref()
                                        }
                                    })
                                    .is_some_and(|p| p.generation == generation)
                        })
                        .unwrap_or(false)
                    {
                        return;
                    }
                    let result = smol::unblock(move || {
                        if derive {
                            store.derive(&pkg, &app, &name, &req)
                        } else {
                            store
                                .options(&pkg, &app, &name, &req, false)
                                .map(Value::Array)
                        }
                    })
                    .await;
                    let _ = weak.update_in(cx, |s, w, cx| {
                        let Some(f) = s.fields.get_mut(ix) else {
                            return;
                        };
                        let current = f.value(cx);
                        let dynamic_choices = f.provider.is_some();
                        let Some(p) = (if derive {
                            &mut f.derive
                        } else {
                            &mut f.provider
                        }) else {
                            return;
                        };
                        if p.generation != generation || p.query.as_ref() != Some(&key) {
                            return;
                        }
                        p.loading = false;
                        match result {
                            Ok(data) if derive => {
                                f.derived = data;
                                if !p.touched
                                    && current.as_ref().unwrap_or(&Value::Null) == &p.initial
                                    && !dynamic_choices
                                {
                                    let default =
                                        f.derived.get("default").or_else(|| f.spec.get("default"));
                                    let next =
                                        Field::new(f.section, &f.id, &f.spec, default, w, cx);
                                    p.initial = next.value(cx).unwrap_or_default();
                                    f.control = next.control;
                                } else if p.touched {
                                    f.issue = f.validate(current.as_ref()).map(|e| (current, e));
                                }
                            }
                            Ok(Value::Array(items)) => {
                                p.count = items.len();
                                f.choices = items.iter().map(|o| o["value"].clone()).collect();
                                if let Control::Autocomplete(editor) = &f.control {
                                    // An asynchronous reply must not replace an in-progress edit.
                                    if f.spec["options"]["autoSelect"] == "first"
                                        && editor.input.read(cx).value().is_empty()
                                        && let Some(first) = f.choices.first()
                                    {
                                        editor
                                            .input
                                            .update(cx, |i, cx| i.set_value(text(first), w, cx));
                                    }
                                    editor.set_items(items, w, cx);
                                    let displayed = f.value(cx);
                                    f.issue =
                                        f.validate(displayed.as_ref()).map(|e| (displayed, e));
                                    cx.notify();
                                    return;
                                }
                                let saved = if relabel {
                                    current.unwrap_or_default()
                                } else {
                                    p.initial.take()
                                };
                                f.control = Control::Pick(picker(items, &f.spec, &saved, w, cx));
                                let displayed = f.value(cx);
                                if f.section == "params"
                                    && !saved.is_null()
                                    && displayed.as_ref() != Some(&saved)
                                    && saved != json!([])
                                {
                                    f.stale = Some(displayed.clone());
                                    f.issue =
                                        f.validate(displayed.as_ref()).map(|e| (displayed, e));
                                }
                            }
                            Err(err) if err.is::<mocubie_core::PreparationNeeded>() => {
                                p.error = Some(
                                    t("Prepare dependencies in Manage or when you run this app.")
                                        .to_owned(),
                                );
                            }
                            Err(err) => p.error = Some(format!("{err:#}")),
                            _ => {}
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn browse(&mut self, ix: usize, dir: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.browse_task.is_some()
            || self.reloading.is_some()
            || self.close_pending
            || w.has_active_dialog(cx)
        {
            return;
        }
        let field = &self.fields[ix];
        let id = field.id.clone();
        let batch = self.batch_input(ix);
        let dialog = path_dialog::prompt(&field.spec, dir, batch, w, cx);
        self.browse_task = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = dialog.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.browse_task = None;
                match result {
                    Ok(Some(paths)) if batch && s.accepts_drop(ix, &id, w, cx) => {
                        s.queue_drop(ix, id, paths, w, cx);
                    }
                    Ok(Some(paths)) if !batch => {
                        if let Some(field) = s.fields.get_mut(ix).filter(|f| f.id == id) {
                            if let Some(path) = paths.first().and_then(|p| p.to_str()) {
                                s.paths.invalidate(path);
                            }
                            field.put_paths(paths, w, cx);
                        }
                    }
                    Err(e) => s.message = Some(FormNotice::Error(e.to_string())),
                    Ok(_) => {}
                }
                cx.notify();
            });
        }));
    }
    fn resolving(&self) -> bool {
        if self.installing.is_some()
            || self.checking_environment
            || self.browse_task.is_some()
            || self.drop_task.is_some()
            || self.activation.is_some()
            || self.validation.is_some()
            || self.paths.pending()
        {
            return true;
        }
        self.fields.iter().any(|f| {
            [&f.provider, &f.derive]
                .into_iter()
                .flatten()
                .any(|p| p.loading || p.refresh || p.query.is_none())
        })
    }
    pub(super) fn open_retry(&self, request: Value, cx: &mut App) {
        if !self.busy() && self.reloading.is_none() {
            open(
                self.store.clone(),
                self.pkg.clone(),
                self.id.clone(),
                request,
                true,
                cx,
            );
        }
    }

    fn retry_issue(&self, cx: &App) -> Option<&'static str> {
        let original = self.retry_request.as_ref()?;
        if !self.result.final_value["runId"].is_null() {
            return Some("This retry has finished. Start a new retry from the failed items.");
        }
        let visible = self.request(cx);
        if manifest::batch_input(self.entry()).is_none()
            || visible["inputs"] != original["inputs"]
            || visible["params"] != original["params"]
        {
            return Some(
                "Restore the original inputs and parameters to retry only the failed items.",
            );
        }
        None
    }

    fn submit(&mut self, prepare: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.id != SETTINGS && self.pkg.locale() != cx.global::<Desktop>().locale {
            return;
        }
        if self.reloading.is_some() {
            return;
        }
        if self.busy() || cx.global::<Desktop>().quitting || cx.global::<Desktop>().maintenance {
            return;
        }
        let snap = self.refresh_snapshot(cx);
        if self.resolving() || self.retry_issue(cx).is_some() {
            return;
        }
        let layout = FormLayout::from_entry(self.entry());
        let mut invalid = [None; 2];
        let mut checks = Vec::new();
        for (ix, f) in self.fields.iter_mut().enumerate() {
            f.issue = None;
            if self.id == SETTINGS && !self.config.changed(ix, f, cx) {
                continue;
            }
            if f.visible(snap.when[ix]) {
                let val = f.value(cx);
                if let Some(message) = f.validate(val.as_ref()) {
                    invalid[usize::from(layout.in_workspace(f))].get_or_insert(ix);
                    f.issue = Some((val, message));
                } else if self.id != SETTINGS
                    && manifest::is_path_field(&f.spec)
                    && let Some(value) = val
                {
                    checks.push((ix, f.validation_input(&value)));
                }
            }
        }
        if invalid.iter().any(Option::is_some) {
            self.show_invalid(invalid, w, cx);
            return;
        }
        if self.id == SETTINGS {
            self.save_config(w, cx);
            return;
        }
        if checks.is_empty() {
            self.start_run(prepare, snap.into_request(), w, cx);
            return;
        }
        // Recheck all paths, even cached or restored ones. A slow share must
        // neither block typing nor start a different draft when it responds.
        let task = cx.spawn_in(w, async move |weak, cx| {
            let errors = smol::unblock(move || {
                checks
                    .into_iter()
                    .filter_map(|(ix, (spec, value))| {
                        manifest::validate_value(&spec, &value, false)
                            .err()
                            .map(|e| (ix, e))
                    })
                    .collect::<Vec<_>>()
            })
            .await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some((original, _)) = s.validation.take() else {
                    return;
                };
                cx.notify();
                let current = s.refresh_snapshot(cx);
                if !s.can_continue(w, cx)
                    || s.resolving()
                    || current.values != original
                    || s.retry_issue(cx).is_some()
                {
                    return;
                }
                if errors.is_empty() {
                    s.start_run(prepare, current.into_request(), w, cx);
                } else {
                    let layout = FormLayout::from_entry(s.entry());
                    for (ix, error) in errors {
                        let f = &mut s.fields[ix];
                        invalid[usize::from(layout.in_workspace(f))].get_or_insert(ix);
                        f.issue = Some((f.value(cx), validation_message(&error)));
                    }
                    s.show_invalid(invalid, w, cx);
                }
            });
        });
        self.validation = Some((snap.values, task));
        cx.notify();
    }

    fn show_invalid(
        &mut self,
        invalid: [Option<usize>; 2],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.advanced |= self
            .fields
            .iter()
            .any(|f| f.issue.is_some() && f.spec["advanced"] == true);
        self.inputs_collapsed = false;
        self.console = false;
        if self.id == SETTINGS {
            self.config.show_commands = false;
            self.filter_text.update(cx, |i, cx| i.set_value("", w, cx));
        }
        self.reveal = invalid;
        self.message = None;
        cx.notify();
    }

    fn start_run(&mut self, prepare: bool, request: Value, w: &mut Window, cx: &mut Context<Self>) {
        let layout = FormLayout::from_entry(self.entry());
        self.inputs_collapsed = self.fields.iter().any(|f| layout.in_workspace(f));
        self.filter_text.update(cx, |i, cx| i.set_value("", w, cx));
        let request = self.retry_request.clone().unwrap_or(request);
        self.input_label = entries(&request["inputs"])
            .find_map(|(k, v)| {
                manifest::is_path_field(&self.entry()["inputs"][k]).then(|| {
                    if let Some(paths) = v.as_array() {
                        format!(
                            "{}{}",
                            paths.first().map(text).unwrap_or_default(),
                            if paths.len() > 1 {
                                format!("  +{}", paths.len() - 1)
                            } else {
                                String::new()
                            }
                        )
                    } else {
                        text(v)
                    }
                })
            })
            .unwrap_or_default();
        self.started = Instant::now();
        let mut result = Results::default();
        result.remember_batch(self.entry(), &request);
        self.result = result;
        self.message = None;
        let (store, pkg, id, session) = (
            self.store.clone(),
            self.pkg.clone(),
            self.id.clone(),
            self.session_id.clone(),
        );
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        let store = if prepare {
            let task = mocubie_core::Preparation::new(cancel.clone());
            self.result.preparation = Some(task.clone());
            store.with_preparation(task)
        } else {
            store
        };
        let (tx, rx) = smol::channel::bounded(512);
        smol::spawn(smol::unblock(move || {
            let result = store.run(
                &pkg,
                &id,
                &request,
                Some(&session),
                prepare,
                &cancel,
                &mut |ev| {
                    let _ = tx.send_blocking(ev);
                },
            );
            let _ = tx.send_blocking(json!({"type":"result","value":result}));
        }))
        .detach();
        // Hold the session until the terminal result, even when its window is closed.
        let keep = cx.entity();
        cx.spawn(async move |_, cx| {
            let mut refreshed = Instant::now();
            loop {
                let event = smol::future::race(async { rx.recv().await.ok() }, async {
                    smol::Timer::after(Duration::from_millis(350)).await;
                    Some(Value::Null)
                })
                .await;
                let disconnected = event.is_none();
                let mut batch = vec![event.unwrap_or_default()];
                batch.extend(std::iter::from_fn(|| rx.try_recv().ok()).take(511));
                let done = cx.update(|cx| {
                    let done = keep.update(cx, |s, cx| {
                        for e in batch {
                            s.result.accept(e)
                        }
                        if disconnected && s.result.final_value.is_null() {
                            s.result.accept(json!({"type":"result", "value":{
                                "status":"failed","error":{"message": t("Run ended unexpectedly")},
                                "outputs":{}, "summary":{}
                            }}));
                        }
                        if disconnected || !s.result.final_value.is_null() {
                            s.cancel = None;
                            if s.result.final_value["error"].is_object()
                                && s.result.final_value["runId"].is_null()
                            {
                                s.inputs_collapsed = false;
                            }
                            if prepare {
                                s.refresh_binding();
                                s.retry_failed_queries();
                            }
                        }
                        cx.notify();
                        !s.busy()
                    });
                    if done || refreshed.elapsed() >= Duration::from_millis(220) {
                        refreshed = Instant::now();
                        panels::task_changed(cx, done);
                    }
                    if done {
                        notify_finished(&keep, cx);
                        library::history_changed(cx);
                        quit_if_idle(cx)
                    }
                    done
                });
                if done {
                    break;
                }
                smol::Timer::after(Duration::from_millis(20)).await;
            }
        })
        .detach();
        cx.notify();
        panels::task_changed(cx, true);
    }
    fn cancel_task(&self, cx: &mut Context<Self>) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Release);
            panels::task_changed(cx, false);
            cx.notify();
        }
    }
    fn primary(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            self.cancel_task(cx);
        } else if self.id != SETTINGS && self.pkg.locale() != cx.global::<Desktop>().locale {
            if self.language_error.is_some() {
                self.refresh_language(w, cx);
                cx.notify();
            }
        } else {
            self.confirm_run(false, w, cx);
        }
    }
    fn confirm_run(&mut self, prepare: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.installing.is_some() || self.retry_issue(cx).is_some() {
            return;
        }
        if self.id != SETTINGS {
            let missing = self.refresh_snapshot(cx).missing;
            if self.paths.pending() {
                return;
            }
            if !missing.is_empty() {
                self.confirm_components(missing, w, cx);
                return;
            }
        }
        if self.pkg.development && self.id != SETTINGS {
            self.check_environment(prepare, w, cx);
        } else {
            self.confirm_entry(prepare, w, cx);
        }
    }
    fn confirm_entry(&mut self, prepare: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.entry()["confirm"] == true {
            let description = display_text(&self.entry()["description"]);
            let choice =
                dialog::prompt(&self.title, &description).confirm(w, cx, t("Run"), dialog::Primary);
            cx.spawn_in(w, async move |weak, cx| {
                if choice.await {
                    let _ = weak.update_in(cx, |s, w, cx| s.submit(prepare, w, cx));
                }
            })
            .detach()
        } else {
            self.submit(prepare, w, cx)
        }
    }
    fn action(&self, cx: &mut Context<Self>) -> Button {
        let mut btn = action_button("run").w_full();
        if let Some(cancel) = &self.cancel {
            let pending = cancel.load(Ordering::Relaxed);
            btn = btn
                .danger()
                .icon(icon(Glyph::Square))
                .disabled(pending)
                .label(t(if pending {
                    "Cancelling…"
                } else if self.result.schedule.waiting() {
                    "Leave queue"
                } else {
                    "Cancel"
                }));
        } else if self.id == SETTINGS {
            btn = btn
                .primary()
                .icon(icon(Glyph::Save))
                .disabled(!self.settings_dirty(cx))
                .tooltip(key_hint("S"))
                .label(t("Save settings"));
        } else if self.pkg.locale() != cx.global::<Desktop>().locale {
            return btn
                .primary()
                .icon(icon(Glyph::RefreshCw))
                .disabled(self.language_error.is_none() || self.reloading.is_some())
                .label(t(if self.language_error.is_some() {
                    "Retry language change"
                } else {
                    "Loading language…"
                }))
                .on_click(cx.listener(|s, _, w, cx| s.primary(w, cx)));
        } else {
            let run = display_text(&self.entry()["runLabel"]);
            let label = match self.result.final_value["status"].as_str() {
                Some("failed" | "cancelled") => t("Retry"),
                Some(_) => t("Run again"),
                None if run.is_empty() => t("Run"),
                None => &run,
            };
            btn = btn
                .primary()
                .icon(icon(Glyph::Play))
                .label(label.to_owned())
                .tooltip(format!("{label} · {}", key_hint("Enter")));
        }
        btn.when(
            !self.busy()
                && (self.reloading.is_some()
                    || self.resolving()
                    || self.retry_issue(cx).is_some()
                    || cx.global::<Desktop>().maintenance),
            |btn| btn.disabled(true),
        )
        .on_click(cx.listener(|s, _, w, cx| s.primary(w, cx)))
    }
}

impl Form {
    fn remove_secret(&self, ix: usize, w: &mut Window, cx: &mut Context<Self>) {
        let field = &self.fields[ix];
        let id = field.id.clone();
        let label = display_text(&field.spec["label"]);
        let answer = dialog::prompt(t("Delete saved secret?"), &label).confirm(
            w,
            cx,
            t("Delete"),
            dialog::Danger,
        );
        cx.spawn_in(w, async move |weak, cx| {
            if !answer.await {
                return;
            }
            let _ = weak.update_in(cx, |s, w, cx| {
                if cx.global::<Desktop>().maintenance {
                    return;
                }
                let Some(f) = s
                    .fields
                    .get(ix)
                    .filter(|f| f.id == id && f.spec["secret"] == true)
                else {
                    return;
                };
                s.message = Some(
                    match s.store.save_settings(&s.pkg, &json!({(id.clone()):null})) {
                        Ok(()) => {
                            if let Control::Edit(input) = &f.control {
                                input.update(cx, |i, cx| {
                                    i.set_value("", w, cx);
                                    i.set_placeholder(t("Enter a secret"), w, cx);
                                });
                            }
                            s.config.secrets.retain(|key| key != &id);
                            FormNotice::Info("Saved secret deleted")
                        }
                        Err(e) => FormNotice::Error(e.to_string()),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }
    fn feedback(&self) -> Option<(String, bool)> {
        if let Some(task) = &self.reloading {
            return Some((ui::preparation_label(task), false));
        }
        if let Some(error) = &self.language_error {
            return Some((error.clone(), true));
        }
        match self.message.as_ref()? {
            FormNotice::Info(key) => Some((t(key).to_owned(), false)),
            FormNotice::Error(error) => Some((error.clone(), true)),
        }
    }

    fn field_query_status(&self, ix: usize, cx: &mut Context<Self>) -> Div {
        let field = &self.fields[ix];
        let mut status = h_flex().flex_shrink_0().gap(px(2.)).h(px(21.));
        for (derive, source) in [(true, &field.derive), (false, &field.provider)] {
            let Some(p) = source else { continue };
            let mut slot = h_flex().size(px(21.)).justify_center();
            if p.loading {
                let message = t(if derive {
                    "Updating constraints…"
                } else {
                    "Loading options…"
                });
                slot = slot.child(
                    div()
                        .id(format!("loading-{ix}-{derive}"))
                        .child(component::spinner::Spinner::new().small())
                        .tooltip(move |w, cx| {
                            component::tooltip::Tooltip::new(message).build(w, cx)
                        }),
                );
            } else if let Some(error) = &p.error
                && !self.busy()
            {
                slot = slot.child(
                    Button::new(format!("retry-{ix}-{derive}"))
                        .ghost()
                        .size(px(21.))
                        .icon(
                            icon(Glyph::RefreshCw)
                                .size(px(14.))
                                .text_color(cx.theme().danger),
                        )
                        .tooltip(format!("{} · {error}", t("Retry")))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let f = &mut s.fields[ix];
                            if let Some(p) = if derive {
                                &mut f.derive
                            } else {
                                &mut f.provider
                            } {
                                p.refresh = true;
                                cx.notify();
                            }
                        })),
                );
            }
            status = status.child(slot);
        }
        status
    }

    fn field_help(&self, ix: usize, label: &str, cx: &mut Context<Self>) -> Option<Button> {
        let id = self.fields[ix].spec.get("help")?.get("doc")?;
        // A localized package can omit a document with no matching language.
        if !array(&self.pkg.manifest["docs"])
            .iter()
            .any(|doc| &doc["id"] == id)
        {
            return None;
        }
        let label = t("View help for {field}").replace("{field}", label);
        Some(
            Button::new(("field-help", ix))
                .ghost()
                .size(px(21.))
                .icon(
                    icon(Glyph::CircleQuestionMark)
                        .size(px(15.))
                        .text_color(cx.theme().muted_foreground),
                )
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(target) = s.fields.get(ix).and_then(|f| f.spec.get("help")) {
                        crate::help::open(&s.pkg, Some(target), cx);
                    }
                })),
        )
    }

    // Reserve the space next to the label so validation never reflows the field.
    fn field_issue(&self, ix: usize, cx: &mut Context<Self>) -> Div {
        let field = &self.fields[ix];
        let mut slot = h_flex().size(px(21.)).flex_shrink_0().justify_center();
        if let Some(issue) = field.current_issue(cx) {
            if field.stale.is_some() {
                slot = slot.child(
                    Button::new(("reset-value", ix))
                        .ghost()
                        .size(px(21.))
                        .icon(icon(Glyph::RefreshCw).text_color(cx.theme().danger))
                        .tooltip(format!("{} · {issue}", t("Reset field")))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let field = &s.fields[ix];
                            s.fields[ix] =
                                Field::new(field.section, &field.id, &field.spec, None, w, cx);
                            cx.notify();
                        })),
                );
            } else {
                let issue = issue.to_owned();
                slot = slot.child(
                    h_flex()
                        .id(("field-issue", ix))
                        .test_support()
                        .role(Role::Label)
                        .aria_label(issue.clone())
                        .size_full()
                        .justify_center()
                        .child(icon(Glyph::CircleAlert).text_color(cx.theme().danger))
                        .tooltip(move |w, cx| {
                            component::tooltip::Tooltip::new(issue.clone())
                                .max_w(px(420.))
                                .build(w, cx)
                        }),
                );
            }
        }
        slot
    }

    fn path_selection(
        &self,
        ix: usize,
        items: &[String],
        dragging: bool,
        cx: &Context<Self>,
    ) -> Div {
        use component::menu::DropdownMenu;

        let spec = &self.fields[ix].spec;
        let batch = self.batch_input(ix);
        let caption = path_selection_text(spec, items, batch);
        let trigger = ui::path_selection_button(("paths", ix), caption, items.len(), cx);
        let picker = if spec["type"].is_array() {
            trigger
                .dropdown_menu(path_menu::choices(ix, spec, batch, cx))
                .into_any_element()
        } else {
            let dir = spec["type"] == "directory";
            trigger
                .on_click(cx.listener(move |s, _, w, cx| s.browse(ix, dir, w, cx)))
                .into_any_element()
        };
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(ui::CONTROL_HEIGHT)
            .child(picker)
            // Keep the clear target outside the picker so a click never opens the dialog.
            .when(items.len() == 1, |v| {
                v.child(
                    h_flex()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(component::Size::Medium.input_px())
                        .occlude()
                        .child(
                            Button::new(("clear-paths", ix))
                                .text()
                                .xsmall()
                                .icon(Icon::new(Glyph::X))
                                .accessibility_label(t("Clear"))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Control::Files(paths) = &mut s.fields[ix].control {
                                        paths.clear();
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
            .when(dragging, |v| v.child(drops::outline(true, cx)))
    }

    fn input_files(&self, ix: usize, count: usize, cx: &Context<Self>) -> Div {
        const VISIBLE: usize = 4;
        // A batch folder is always selected alone and shown in the picker.
        let directory = match self.fields[ix].spec["type"].as_str() {
            Some(kind) => Some(kind == "directory"),
            None if self.batch_input(ix) => Some(false),
            None => None,
        };
        let owner = cx.entity();
        let scroll = &self.fields[ix].files_scroll;
        let row_height = ui::CONTROL_HEIGHT + px(4.);
        let list = uniform_list(("input-files", ix), count, move |range, w, cx| {
            range
                .filter_map(|i| {
                    let Control::Files(items) = &owner.read(cx).fields.get(ix)?.control else {
                        return None;
                    };
                    let path = items.get(i)?.clone();
                    let reveal = PathBuf::from(&path);
                    let label =
                        file_label::render(format!("file-name-{ix}-{i}"), &path, directory, w, cx);
                    let mut item = h_flex()
                        .h(ui::CONTROL_HEIGHT)
                        .w_full()
                        .min_w_0()
                        .px_2()
                        .rounded(px(8.))
                        .bg(surface(cx))
                        .gap_1()
                        .child(label)
                        .child(
                            Button::new(format!("locate-{ix}-{i}"))
                                .xsmall()
                                .ghost()
                                .icon(icon(Glyph::FolderOpen))
                                .tooltip(path)
                                .on_click(move |_, _, cx| {
                                    if reveal.is_absolute() {
                                        cx.reveal_path(&reveal)
                                    }
                                }),
                        );
                    for (step, g, hint) in [
                        (-1, Glyph::ArrowUp, "Move up"),
                        (1, Glyph::ArrowDown, "Move down"),
                        (0, Glyph::X, "Remove from list"),
                    ] {
                        item = item.child(
                            Button::new(format!("file-{ix}-{i}-{step}"))
                                .size(px(25.))
                                .ghost()
                                .icon(icon(g))
                                .tooltip(t(hint))
                                .disabled((step < 0 && i == 0) || (step > 0 && i + 1 == count))
                                .on_click(w.listener_for(&owner, move |s, _, _, cx| {
                                    if let Control::Files(paths) = &mut s.fields[ix].control
                                        && i < paths.len()
                                    {
                                        let other = i.saturating_add_signed(step);
                                        if step == 0 {
                                            paths.remove(i);
                                        } else if other < paths.len() {
                                            paths.swap(i, other)
                                        }
                                        cx.notify();
                                    }
                                })),
                        );
                    }
                    Some(div().h(row_height).w_full().child(item))
                })
                .collect()
        })
        .size_full()
        .track_scroll(scroll);
        div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .h(row_height * count.min(VISIBLE) as f32)
            .when(count > VISIBLE, |d| d.pr(scroll::GUTTER))
            .child(list)
            .when(count > VISIBLE, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(scroll::thumb(scroll).viewport_from_layout()),
                )
            })
    }

    fn sidebar_width(w: &Window) -> Pixels {
        (w.bounds().size.width * 0.32).clamp(px(224.), px(360.))
    }

    fn workspace_width(&self, w: &Window, cx: &App) -> Pixels {
        self.split
            .read(cx)
            .sizes()
            .get(1)
            .copied()
            .filter(|width| *width > px(0.))
            .unwrap_or_else(|| w.bounds().size.width - Self::sidebar_width(w))
    }

    fn field(&self, ix: usize, w: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let field = &self.fields[ix];
        let spec = &field.spec;
        let mut label = display_text(&spec["label"]);
        if label.is_empty() {
            label = field.id.clone()
        }
        if let Some(unit) = spec["unit"].as_str() {
            label = format!("{label} ({unit})")
        }
        let help = self.field_help(ix, &label, cx);
        let label = if spec["required"] == true {
            label.push_str(" *");
            let star = label.len() - 1..label.len();
            StyledText::new(label).with_highlights([(star, cx.theme().danger.into())])
        } else {
            StyledText::new(label)
        };
        let mut wrap = v_flex()
            .gap(px(5.))
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .when(self.reveal.contains(&Some(ix)), |v| {
                let scroll = if self.reveal[1] == Some(ix) {
                    self.input_scroll.clone()
                } else {
                    self.param_scroll.clone()
                };
                v.on_children_prepainted(move |children, w, _| {
                    let (Some(first), Some(last)) = (children.first(), children.last()) else {
                        return;
                    };
                    let rect = Bounds::from_corners(first.origin, last.bottom_right());
                    let offset = scroll.offset();
                    let y = reveal_offset(scroll.bounds(), rect, offset.y, scroll.max_offset().y);
                    if y != offset.y {
                        let scroll = scroll.clone();
                        w.on_next_frame(move |w, _| {
                            scroll.set_offset(point(offset.x, y));
                            w.refresh();
                        });
                    }
                })
            })
            .id(("field", ix));
        let is_setting = self.id == SETTINGS;
        let stored = self.config.has_secret(&field.id);
        let secret = spec["secret"] == true;
        let wide = is_setting && w.bounds().size.width >= px(760.);
        let desc = display_text(&spec["description"]);
        let title = h_flex()
            .min_w_0()
            .flex_wrap()
            .gap_1()
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .when(!is_setting, |d| d.text_size(px(13.)))
                            .child(label),
                    )
                    .children(help),
            )
            .when(is_setting && secret, |v| {
                v.child(if stored {
                    badge(t("Configured"), cx)
                } else {
                    badge(t("Not configured"), cx)
                        .bg(cx.theme().muted)
                        .text_color(cx.theme().muted_foreground)
                })
            });
        let mut caption = v_flex().gap_1().min_w_0().child(
            h_flex()
                .min_w_0()
                .gap_1()
                .child(title)
                .child(self.field_issue(ix, cx))
                .when(field.derive.is_some() || field.provider.is_some(), |row| {
                    row.child(self.field_query_status(ix, cx).ml_auto())
                }),
        );
        if is_setting && !desc.is_empty() {
            caption = caption.child(note(desc.clone(), cx));
        }
        let dragging =
            cx.has_active_drag() && field.is_input_or_destination() && !w.has_active_dialog(cx);
        let row = h_flex().w_full().gap(px(6.));
        let mut row = row.min_w_0();
        match &field.control {
            Control::Toggle(on) => {
                row = row
                    .justify_end()
                    .child(
                        Switch::new(("flag", ix))
                            .checked(*on)
                            .on_change(cx.listener(move |s, value: &bool, _, cx| {
                                s.fields[ix].control = Control::Toggle(*value);
                                cx.notify()
                            })),
                    );
            }
            Control::Edit(input) => {
                row = row.child(if !secret && manifest::is_path_field(spec) {
                    ui::path_input(("editor", ix), input, w, cx)
                        .flex_1()
                        .when(dragging, |d| d.relative().child(drops::outline(false, cx)))
                } else {
                    div()
                        .id(("editor", ix))
                        .min_w_0()
                        .flex_1()
                        .child(input_field(input, w, cx).cleanable(!secret))
                });
                if secret && is_setting && stored {
                    row = row.child(
                        Button::new(("delete-secret", ix))
                            .ghost()
                            .icon(icon(Glyph::Trash))
                            .tooltip(t("Delete saved secret"))
                            .on_click(cx.listener(move |s, _, w, cx| s.remove_secret(ix, w, cx))),
                    );
                }
                if manifest::is_path_field(spec) {
                    row = row.child(locate_button(
                        ix,
                        PathBuf::from(input.read(cx).value().as_ref()),
                    ));
                }
            }
            Control::Multi(input) => row = row.child(ui::text_area(input, w, cx).h(px(108.))),
            Control::Autocomplete(editor) => {
                row = row.child(
                    div()
                        .id(("editor", ix))
                        .min_w_0()
                        .flex_1()
                        .child(editor.render(w, cx)),
                );
            }
            Control::Pick(p) => {
                if let Some(provider) = &field.provider
                    && provider.count == 0
                    && let Some(error) = &provider.error
                {
                    return wrap.child(caption).child(ui::feedback(
                        ("options-error", ix),
                        error.clone(),
                        true,
                        cx,
                    ));
                }
                let mut placeholder = display_text(&spec["placeholder"]);
                if field
                    .provider
                    .as_ref()
                    .is_some_and(|p| !p.loading && p.error.is_none() && p.count == 0)
                {
                    placeholder = t("No available options").into();
                } else if placeholder.is_empty() {
                    placeholder = t("Select…").into()
                }
                let multiple = spec["multiple"] == true;
                let clearable =
                    !multiple && spec["required"] != true && spec.get("default").is_none();
                let picker = p.downgrade();
                let mut menu = Combobox::new(p)
                    .check_icon(ui::option_check(cx))
                    .h(px(35.))
                    .min_w_0()
                    .w_full()
                    // Kit keeps a gap before its empty trailing slot for custom triggers.
                    .pr(px(6.))
                    .placeholder(placeholder)
                    .search_placeholder(t("Search options"))
                    .highlight_matches(true)
                    .render_trigger(move |trigger, _, cx| {
                        picker_trigger(trigger, multiple, clearable, &picker, cx)
                    });
                if multiple {
                    let owner = cx.weak_entity();
                    menu = menu.footer(move |_, _| {
                        let mut controls = h_flex().w_full().justify_between().px_2().py_1();
                        for (all, title) in [(true, "Select all"), (false, "Clear")] {
                            let weak = owner.clone();
                            controls = controls.child(
                                Button::new(title).ghost().label(t(title)).on_click(
                                    move |_, w, cx| {
                                        let _ = weak.update(cx, |s, cx| {
                                            if let Some(field) = s.fields.get(ix)
                                                && let Control::Pick(target) = &field.control
                                            {
                                                let values = if all {
                                                    field.choices.as_slice()
                                                } else {
                                                    &[]
                                                };
                                                target.update(cx, |p, cx| {
                                                    p.set_selected_values(values, w, cx)
                                                });
                                                cx.notify();
                                            }
                                        });
                                    },
                                ),
                            );
                        }
                        controls
                    });
                }
                row = row.child(menu);
            }
            Control::Files(items) => {
                row = row.child(self.path_selection(ix, items, dragging, cx));
                if let [path] = items.as_slice() {
                    row = row.child(locate_button(ix, PathBuf::from(path)));
                }
            }
        }
        if manifest::is_path_field(spec) {
            if spec["type"].is_array() {
                row = row.child(path_menu::button(ix, spec, self.batch_input(ix), w, cx));
            } else {
                let dir = spec["type"] == "directory";
                let (glyph, label) = path_menu::option(spec, dir);
                row = row.child(
                    Button::new((if dir { "dir" } else { "file" }, ix))
                        .size(ui::CONTROL_HEIGHT)
                        .rounded(ui::CONTROL_RADIUS)
                        .icon(icon(glyph))
                        .accessibility_label(label)
                        .tooltip(label)
                        .on_click(cx.listener(move |s, _, w, cx| s.browse(ix, dir, w, cx))),
                );
            }
            wrap = self.drop_target(ix, wrap, cx);
        }
        if is_setting && !secret {
            let reset = field.value(cx) != field.spec.get("default").cloned();
            row = row.child(
                Button::new(("setting-reset", ix))
                    .ghost()
                    .size(px(29.))
                    .disabled(!reset)
                    .icon(icon(Glyph::RefreshCw).size(px(14.)))
                    .tooltip(t("Reset field"))
                    .on_click(cx.listener(move |s, _, w, cx| s.reset_setting(ix, w, cx))),
            );
        }
        if wide || matches!(field.control, Control::Toggle(_)) {
            wrap = wrap.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(if wide { 20. } else { 8. }))
                    .child(caption.flex_1())
                    .child(
                        div()
                            .min_w_0()
                            .when(wide, |d| d.w(relative(0.57)))
                            .when(!wide, |d| d.w(px(if is_setting { 78. } else { 40. })))
                            .child(row),
                    ),
            );
        } else {
            wrap = wrap.child(caption).child(row);
        }
        if !is_setting && !desc.is_empty() {
            wrap = wrap.child(note(desc, cx))
        }
        if let Control::Files(items) = &field.control
            && items.len() > 1
        {
            wrap = wrap.child(self.input_files(ix, items.len(), cx));
        }
        wrap
    }

    fn can_reload_manifest(&self, cx: &App) -> bool {
        self.pkg.development
            && self.reloading.is_none()
            && !self.busy()
            && self.installing.is_none()
            && !self.checking_environment
            && !self.settings_dirty(cx)
    }

    fn reload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_reload_manifest(cx) {
            return;
        }
        let task = mocubie_core::Preparation::default();
        let store = self.store.clone().with_preparation(task.clone());
        let root = self.pkg.root.clone();
        self.reloading = Some(task.clone());
        self.message = None;
        cx.notify();
        self.run_preparation(
            task.clone(),
            move || store.dev(&root),
            move |s, result, w, cx| {
                s.reloading = None;
                match result {
                    Ok(p) if p.id() == s.pkg.id() && p.root == s.pkg.root => {
                        crate::help::refresh(&p, cx);
                        // An app can disappear in the new manifest. Publish the
                        // rest of the package without reopening a closed copy.
                        if let Some(library) = cx.global::<Desktop>().library.clone() {
                            let _ = library.update(cx, |library, cx| library.reloaded(&p, cx));
                        }
                        if s.id != SETTINGS && p.entry(&s.id).is_err() {
                            s.message = Some(FormNotice::Info("Entry changed. Reopen the folder."));
                        } else if s.settings_dirty(cx) {
                            s.message =
                                Some(FormNotice::Info("Save or revert changes before reloading."));
                        } else {
                            let values = s.reload_draft(cx);
                            s.title = window_title(&p, &s.id);
                            s.title_changed = true;
                            s.requested_language = p.locale().into();
                            s.language_error = None;
                            s.settings = shared_settings(&s.store, &p);
                            s.pkg = p;
                            s.load(&values, w, cx);
                        }
                    }
                    Ok(_) => {
                        s.message = Some(FormNotice::Info("Entry changed. Reopen the folder."))
                    }
                    Err(_) if task.cancelled() => s.message = None,
                    Err(e) => s.message = Some(FormNotice::Error(format!("{e:#}"))),
                }
            },
            w,
            cx,
        );
    }

    // Environment updates do not create runs. Keep progress and cancellation
    // scoped to the originating window, including a development reload.
    fn run_preparation<R: Send + 'static>(
        &self,
        task: mocubie_core::Preparation,
        work: impl FnOnce() -> anyhow::Result<R> + Send + 'static,
        finish: impl FnOnce(&mut Self, anyhow::Result<R>, &mut Window, &mut Context<Self>) + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(w, async move |weak, cx| {
            let mut work = smol::spawn(smol::unblock(work));
            let mut last = None;
            let result = loop {
                if let Some(result) = smol::future::race(async { Some((&mut work).await) }, async {
                    smol::Timer::after(Duration::from_millis(150)).await;
                    None
                })
                .await
                {
                    break result;
                }
                let visible = weak.update(cx, |_, cx| {
                    let now = task.progress();
                    if last.as_ref() != Some(&now) {
                        last = Some(now);
                        cx.notify();
                    }
                });
                if visible.is_err() {
                    task.cancel();
                    return;
                }
            };
            let _ = weak.update_in(cx, |s, w, cx| {
                finish(s, result, w, cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn advanced_panel(&self, indices: &[usize], w: &mut Window, cx: &mut Context<Self>) -> Div {
        let amount = motion("advanced-section", self.advanced, w, cx);
        let content = self.advanced.then(|| {
            let mut body = v_flex()
                .min_w_0()
                .p_3()
                .gap_4()
                .opacity(0.35 + 0.65 * amount);
            for ids in self.field_groups(indices) {
                let name = display_text(&self.fields[ids[0]].spec["group"]);
                if !name.is_empty() {
                    body = body.child(heading(name).text_size(ui::BODY_SIZE));
                }
                for i in ids {
                    body = body.child(self.field(i, w, cx));
                }
            }
            body
        });
        ui::Disclosure::new(
            "advanced",
            Glyph::SlidersHorizontal,
            t(if self.id == SETTINGS {
                "Advanced settings"
            } else {
                "Advanced"
            }),
            "",
        )
        .summary(note(indices.len().to_string(), cx))
        .render(
            content,
            cx.listener(|s, _, _, cx| {
                s.advanced = !s.advanced;
                cx.notify()
            }),
            cx,
        )
    }

    fn toggle_console(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.console = !self.console;
        if !self.console {
            w.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn console_overlay(&self, amount: f32, w: &mut Window, cx: &mut Context<Self>) -> Div {
        // The drawer is positioned over both panes. Its height never
        // participates in the layout of the run action or the results.
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .h(self.console_height)
            .max_h(relative(MAX_CONSOLE_FRACTION))
            .bg(cx.theme().background)
            .shadow(vec![depth(-4., 12., 0.09 * amount)])
            .child(
                self.result
                    .console(&self.log_controls, w, cx)
                    .opacity(0.4 + 0.6 * amount),
            )
            .child(
                component::resize_handle("console-resize", Axis::Vertical)
                    .inside(component::resizable::HandleEdge::Leading)
                    .on_double_click(cx.listener(|s, _, _, cx| {
                        s.console_height = px(DEFAULT_CONSOLE_HEIGHT);
                        cx.notify();
                    }))
                    .on_drag(ResizeConsole, |_, _, _, cx| cx.new(|_| ResizeConsole)),
            )
    }
}

fn mac_title_inset(buttons: usize) -> Pixels {
    // Mirror the larger inset. Reserve the glass padding even while off so
    // changing materials won't shift or truncate an otherwise fitting title.
    let toolbar = px(34. * buttons as f32 - 2.); // 32pt buttons, 2pt gaps
    px(92.).max(px(12.) + toolbar + px(8.) + px(10.))
}

impl Render for Form {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.requested_language != cx.global::<Desktop>().locale {
            self.refresh_language(w, cx);
        }
        if std::mem::take(&mut self.title_changed) {
            w.set_window_title(&format!("{} — Mocubie", self.title));
        }
        let mut head = h_flex()
            .size_full()
            .min_w_0()
            .gap_2()
            .child(sized_icon(&self.pkg, self.entry(), &self.title, 20., cx))
            .child(
                heading(self.title.clone())
                    .text_size(ui::BODY_SIZE)
                    .truncate(),
            )
            .when(self.pkg.development, |v| {
                v.child(
                    ui::development_mark("dev-mark", cx.theme().foreground)
                        .occlude()
                        .test_support(),
                )
            });
        if self.id == SETTINGS && self.language_error.is_some() {
            head = head.child(
                ui::header_button("retry-language", cx)
                    .occlude()
                    .icon(icon(Glyph::RefreshCw))
                    .tooltip(t("Retry language change"))
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.refresh_language(w, cx);
                        cx.notify();
                    })),
            );
        }
        let show_help = has_app_help(&self.pkg.manifest, &self.id);
        let configurable = self.id != SETTINGS && has_settings(&self.pkg.manifest);
        let is_app = self.is_app();
        let buttons = [self.pkg.development, is_app, configurable, show_help]
            .into_iter()
            .filter(|enabled| *enabled)
            .count();
        let tools = (buttons > 0).then(|| {
            h_flex()
                .flex_shrink_0()
                .gap(px(2.))
                .when(self.pkg.development, |v| {
                    v.child(
                        ui::header_button("reload", cx)
                            .occlude()
                            .icon(icon(if self.reloading.is_some() {
                                Glyph::Square
                            } else {
                                Glyph::FolderSync
                            }))
                            .tooltip(t(if self.reloading.is_some() {
                                "Cancel"
                            } else if self.settings_dirty(cx) {
                                "Save or revert changes before reloading."
                            } else {
                                "Reload manifest"
                            }))
                            .disabled(self.reloading.as_ref().map_or_else(
                                || !self.can_reload_manifest(cx),
                                |task| {
                                    self.busy()
                                        || self.installing.is_some()
                                        || self.checking_environment
                                        || task.cancelled()
                                        || task.progress().phase
                                            == mocubie_core::PreparationPhase::Verifying
                                },
                            ))
                            .on_click(cx.listener(|s, _, w, cx| {
                                // Only the toolbar button changes into Cancel during a reload.
                                if let Some(task) = &s.reloading {
                                    task.cancel();
                                    cx.notify();
                                } else {
                                    s.reload(w, cx);
                                }
                            })),
                    )
                })
                .when(is_app, |v| {
                    // Keep the title-bar drag region behind the whole trigger.
                    // Occluding the button itself hides the popover's mouse handler.
                    v.child(div().occlude().child(self.preset_button(cx)))
                })
                .when(configurable, |v| {
                    v.child(
                        ui::header_button("settings", cx)
                            .occlude()
                            .icon(icon(Glyph::Settings))
                            .accessibility_label(t("Package settings"))
                            .tooltip(t("Package settings"))
                            .on_click(cx.listener(|s, _, _, cx| s.open_package_settings(cx))),
                    )
                })
                .when(show_help, |v| {
                    v.child(
                        ui::header_button("app-help", cx)
                            .occlude()
                            .icon(icon(Glyph::CircleQuestionMark))
                            .accessibility_label(t("User guide (F1)"))
                            .tooltip(t("User guide (F1)"))
                            .on_click(cx.listener(|s, _, _, cx| s.open_app_help(cx))),
                    )
                })
                .children(ui::caption_separator(cx))
        });
        #[cfg(target_os = "macos")]
        let tools = tools.map(|tools| ui::header_tools("form-tools", tools, w, cx));
        let weak = cx.weak_entity();
        let bar = title_bar(cx).on_close_window(move |_, w, cx| {
            if should_close(&weak, w, cx) {
                w.remove_window()
            }
        });
        let bar = if cfg!(target_os = "macos") && is_app {
            // Center on the window, outside the title bar's asymmetric native
            // padding. Leave the drag region and toolbar hit targets intact.
            let inset = mac_title_inset(buttons);
            div()
                .relative()
                .w_full()
                .flex_shrink_0()
                .child(bar.child(h_flex().size_full().justify_end().children(tools)))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(inset)
                        .right(inset)
                        .child(head.justify_center()),
                )
                .into_any_element()
        } else {
            bar.child(head.when_some(tools, |head, tools| head.child(div().flex_1()).child(tools)))
                .into_any_element()
        };
        let mut frame = shell(cx)
            .track_focus(&self.focus)
            .child(bar)
            .capture_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if s.presets_open || w.has_active_dialog(cx) {
                    return;
                }
                #[cfg(not(target_os = "macos"))]
                if show_help && e.keystroke.key == "f1" && !e.keystroke.modifiers.modified() {
                    if !e.is_held {
                        s.open_app_help(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if shortcut(&e.keystroke.modifiers) {
                    match e.keystroke.key.as_str() {
                        #[cfg(not(target_os = "macos"))]
                        "enter" if !s.busy() => s.primary(w, cx),
                        #[cfg(target_os = "macos")]
                        "enter" if s.id == SETTINGS && s.settings_dirty(cx) => s.primary(w, cx),
                        "s" if s.id == SETTINGS && s.settings_dirty(cx) => s.submit(false, w, cx),
                        "f" if s.id != SETTINGS && s.result.focus_table_search(w, cx) => (),
                        "f" if s.id == SETTINGS || s.result.show_items() => {
                            cx.notify();
                            s.filter_text.update(cx, |i, cx| i.focus(w, cx));
                        }
                        #[cfg(not(target_os = "macos"))]
                        "j" if s.id != SETTINGS => s.toggle_console(w, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }
            }));
        let snap = self.refresh_snapshot(cx);
        if self.id == SETTINGS {
            #[cfg(target_os = "macos")]
            let frame = self.menu_actions(frame, false, w, cx);
            let content = self.package_settings(&snap.when, w, cx);
            self.reveal = [None; 2];
            return frame.child(content);
        }
        let missing = snap.missing;
        let blocked = self.paths.pending() || !missing.is_empty() || self.installing.is_some();
        if blocked {
            // A conditional group may have become necessary while an earlier
            // query was in flight. Its reply no longer describes this draft.
            self.invalidate_providers(true);
        } else {
            self.providers(&snap.values, &snap.when, w, cx);
        }
        #[cfg(target_os = "macos")]
        {
            frame = self.menu_actions(frame, !missing.is_empty(), w, cx);
        }
        let layout = FormLayout::from_entry(self.entry());
        let narrow = w.bounds().size.width < px(710.);
        let gutter = px(if narrow { 10. } else { 14. });
        let mut parameters = Vec::new();
        let mut advanced = Vec::new();
        let input_amount = motion("inputs", !self.inputs_collapsed, w, cx);
        let console_amount = motion("console-open", self.console, w, cx);
        let reviewing = self.busy() || !self.result.final_value.is_null();
        let mut inputs = Vec::new();
        let mut top = v_flex()
            .opacity(0.3 + 0.7 * input_amount)
            .gap_3()
            .when(reviewing, |v| v.pl_3().py_3())
            .when(!reviewing, |v| v.pl(px(4.)).py(px(3.)));
        for (ix, f) in self.fields.iter().enumerate() {
            if !f.visible(snap.when[ix])
                || f.provider.as_ref().is_some_and(|p| {
                    blocked
                        || (f.spec["options"]["hideIfSingle"] == true
                            && p.hide_single_choice()
                            && f.current_issue(cx).is_none())
                })
            {
                continue;
            }
            if layout.in_workspace(f) {
                inputs.push(ix);
            } else if f.spec["advanced"] == true {
                advanced.push(ix);
            } else {
                parameters.push(ix);
            }
        }
        let has_inputs = !inputs.is_empty();
        let inputs_only = has_inputs && !reviewing && w.bounds().size.height < px(530.);
        if !self.inputs_collapsed || !reviewing {
            for ids in self.field_groups(&inputs) {
                let name = display_text(&self.fields[ids[0]].spec["group"]);
                if !name.is_empty() {
                    top = top.child(heading(name).text_size(ui::BODY_SIZE));
                }
                for i in ids {
                    top = top.child(self.field(i, w, cx));
                }
            }
        }
        let mut params = v_flex().gap(px(14.)).pl(gutter).pt_1().pb_3();
        if self.id.starts_with("command:") {
            params = params.child(self.command_context(cx));
        }
        for ids in self.field_groups(&parameters) {
            let name = text(&self.fields[ids[0]].spec["group"]);
            if !name.is_empty() {
                params = params.child(heading(name).text_size(ui::BODY_SIZE))
            }
            for i in ids {
                params = params.child(self.field(i, w, cx))
            }
        }
        if !advanced.is_empty() {
            params = params.child(self.advanced_panel(&advanced, w, cx));
        }
        self.reveal = [None; 2];
        let sidebar = v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(scroll::vertical("parameters", &self.param_scroll, params).flex_1())
            .child(
                div()
                    .ml(gutter)
                    .mr(scroll::GUTTER)
                    .pt_3()
                    .border_t_1()
                    // Match the solid window's border while letting acrylic show through.
                    .border_color(cx.theme().foreground.opacity(if cx.theme().is_dark() {
                        0.15
                    } else {
                        0.075
                    }))
                    .flex_shrink_0()
                    .child(self.component_footer(&missing, cx)),
            );
        let mut work = panel(cx).size_full().overflow_hidden().gap_3().p(gutter);
        if let Some(retry) = &self.retry_request {
            let count = array(&retry["retryItems"]).len();
            let issue = self.retry_issue(cx);
            let hint = t(issue.unwrap_or(if count == 1 {
                "Retry only the failed item with the original inputs and parameters."
            } else {
                "Retry only the {count} failed items with the original inputs and parameters."
            }))
            .replace("{count}", &count.to_string());
            work = work.child(
                h_flex()
                    .gap_2()
                    .flex_shrink_0()
                    .child(icon(Glyph::RefreshCw).size(px(16.)))
                    .child(note(hint, cx).flex_1().min_w_0()),
            );
        }
        if has_inputs {
            let fields = scroll::vertical("input-fields", &self.input_scroll, top)
                .when(reviewing, |v| {
                    v.max_h(((w.bounds().size.height - px(96.)) * 0.46 - px(36.)).max(px(110.)))
                })
                .when(!reviewing, |v| {
                    // Use the panel's existing right inset for the scrollbar.
                    v.mr(px(4.) - scroll::GUTTER)
                        .max_h(relative(if inputs_only { 1. } else { 0.65 }))
                });
            work = if reviewing {
                let description = if self.input_label.is_empty() {
                    t("Review the input and output fields").to_owned()
                } else {
                    self.input_label.clone()
                };
                work.child(
                    ui::Disclosure::new(
                        "toggle-inputs",
                        Glyph::FolderOpen,
                        t("Inputs and destination"),
                        description,
                    )
                    .render(
                        (!self.inputs_collapsed).then_some(fields),
                        cx.listener(|s, _, _, cx| {
                            s.inputs_collapsed = !s.inputs_collapsed;
                            cx.notify();
                        }),
                        cx,
                    ),
                )
            } else {
                work.child(fields)
            };
        }
        let final_value = &self.result.final_value;
        if !blocked && final_value["error"]["details"]["canPrepare"] == true {
            work = work.child(
                button(
                    "prepare",
                    Glyph::PackagePlus,
                    t("Prepare dependencies and retry"),
                )
                .on_click(cx.listener(|s, _, w, cx| s.confirm_run(true, w, cx))),
            );
        }
        let feedback = self.feedback();
        let status = if let Some(cancel) = &self.cancel {
            self.result
                .active_status(self.started, cancel.load(Ordering::Acquire))
        } else if self.validation.is_some() {
            t("Checking…").to_owned()
        } else {
            schedule::final_status(final_value)
        };
        if !inputs_only {
            let results = self.result.render(self, self.workspace_width(w, cx), w, cx);
            work = work.child(results.when(reviewing || !has_inputs, |d| d.border_t_0().pt_0()));
        }
        // The panel edge is the separator. Keep the draggable band and a
        // short grip in the gutter without adding another full-height line.
        let split = component::h_resizable("form-width")
            .with_state(&self.split)
            .with_handle_appearance(std::rc::Rc::new(|handle, _, cx| {
                let engaged = handle.state() != Default::default();
                Some(
                    v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(2.))
                                .h(px(if engaged { 42. } else { 24. }))
                                .rounded_full()
                                .bg(if engaged {
                                    cx.theme().muted_foreground
                                } else {
                                    cx.theme().border
                                }),
                        )
                        .into_any_element(),
                )
            }))
            .child(
                component::resizable_panel()
                    .size(Self::sidebar_width(w))
                    .size_range(px(224.)..px(560.))
                    .fixed()
                    .child(sidebar),
            )
            .child(
                component::resizable_panel()
                    .size_range(px(312.)..Pixels::MAX)
                    .child(div().size_full().pl_2().pr(gutter).child(work)),
            );
        let workspace = div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(split)
            .when(self.console, |v| {
                v.on_drag_move(
                    cx.listener(|s, drag: &DragMoveEvent<ResizeConsole>, _, cx| {
                        let height = drag.bounds.bottom() - drag.event.position.y;
                        let max = (drag.bounds.size.height * MAX_CONSOLE_FRACTION)
                            .max(px(MIN_CONSOLE_HEIGHT));
                        s.console_height = height.clamp(px(MIN_CONSOLE_HEIGHT), max);
                        cx.notify();
                    }),
                )
                .child(self.console_overlay(console_amount, w, cx))
            });
        frame = frame.child(workspace);
        frame.child(
            h_flex()
                .when(self.console, |v| {
                    v.border_t_1().border_color(cx.theme().border)
                })
                .px(gutter)
                .h(px(44.))
                .flex_shrink_0()
                .gap_2()
                .child(
                    Button::new("console")
                        .icon(icon(Glyph::SquareTerminal))
                        .ghost()
                        .when(self.console, |b| b.bg(ui::selected(cx)))
                        .tooltip(format!("{} · {}", t("Console"), key_hint("J")))
                        .on_click(cx.listener(|s, _, w, cx| s.toggle_console(w, cx))),
                )
                .when(self.result.errors() > 0, |v| {
                    v.child(
                        h_flex()
                            .gap_1()
                            .text_color(cx.theme().danger)
                            .child(icon(Glyph::CircleAlert))
                            .child(self.result.errors().to_string()),
                    )
                })
                .child(div().flex_1())
                .when_some(feedback.clone(), |v, (msg, error)| {
                    let v = v.child(ui::feedback("form-message", msg, error, cx));
                    if self.language_error.is_some() || self.reloading.is_some() {
                        return v;
                    }
                    v.child(
                        Button::new("dismiss-message")
                            .ghost()
                            .icon(icon(Glyph::X))
                            .tooltip(t("Dismiss"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.message = None;
                                cx.notify();
                            })),
                    )
                })
                .when(feedback.is_none() && (!blocked || reviewing), |v| {
                    let label = ui::one_line("form-status", status.clone(), status.clone(), cx)
                        .test_support()
                        .role(Role::Label)
                        .aria_label(status);
                    if reviewing {
                        v.child(label)
                    } else {
                        v.child(ui::ready_status(label, cx))
                    }
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Bounds, Control, Field, FormLayout, IndexPath, Package, SETTINGS, SearchableListItem,
        UniformListScrollHandle, has_app_help, manifest, picker_items, point, px, reveal_offset,
        size, window_title,
    };

    #[test]
    fn path_selection_shows_a_placeholder_one_path_or_a_count() {
        use super::path_selection_text;
        let files = json!({"type":"file","multiple":true,"placeholder":"Audio files"});
        let folders = json!({"type":"directory","multiple":true});
        let mixed = json!({"type":["file","directory"],"multiple":true});
        let paths = ["Audio/track.flac".to_owned(), "Audio/other.flac".to_owned()];
        let folder = ["Videos/Season 1".to_owned()];

        assert_eq!(path_selection_text(&files, &[], false), "Audio files");
        assert_eq!(path_selection_text(&folders, &[], false), "选择多个文件夹");
        assert_eq!(path_selection_text(&mixed, &[], false), "选择文件或文件夹");
        assert_eq!(
            path_selection_text(&mixed, &[], true),
            "选择文件或一个文件夹"
        );

        assert_eq!(path_selection_text(&files, &paths[..1], false), paths[0]);
        assert_eq!(path_selection_text(&folders, &folder, false), folder[0]);
        assert_eq!(path_selection_text(&mixed, &paths[..1], true), paths[0]);
        assert_eq!(path_selection_text(&mixed, &folder, true), folder[0]);

        assert_eq!(
            path_selection_text(&files, &paths, false),
            "已选择 2 个文件"
        );
        assert_eq!(
            path_selection_text(&folders, &paths, false),
            "已选择 2 个文件夹"
        );
        assert_eq!(path_selection_text(&mixed, &paths, true), "已选择 2 项");
    }

    #[test]
    fn single_choice_picker_waits_for_results_and_surfaces_failures() {
        let mut p = super::Provider::default();
        assert!(p.hide_single_choice());
        p.query = Some(json!([true, ["input"]]));
        p.loading = true;
        assert!(p.hide_single_choice());
        p.loading = false;
        p.error = Some("Bad input".into());
        assert!(!p.hide_single_choice());
        p.error = None;
        assert!(!p.hide_single_choice());
        p.count = 1;
        assert!(p.hide_single_choice());
        p.count = 2;
        assert!(!p.hide_single_choice());
    }

    #[test]
    fn mac_title_clears_both_controls_at_the_minimum_window_width() {
        let width = px(560.);
        for buttons in 1..=4 {
            let inset = super::mac_title_inset(buttons);
            let toolbar = px(12. + 32. * buttons as f32 + 2. * (buttons - 1) as f32 + 8.);
            assert!(inset >= px(80.) && inset >= toolbar + px(8.));
            // Even with the icon, both gaps and development mark, the title
            // still has space for a readable prefix and an ellipsis.
            assert!(width - inset * 2. - px(52.) >= px(180.));
        }
    }

    #[test]
    fn header_help_requires_documents_but_not_an_explicit_target() {
        let mut manifest = json!({
            "apps": {"convert": {}, "join": {"help": {"doc":"guide"}}},
            "settings": {"commands": {"download": {}}}
        });
        assert!(!has_app_help(&manifest, "convert"));
        manifest["docs"] = json!([{"path":"README.md"}]);
        assert!(has_app_help(&manifest, "convert"));
        manifest["docs"] = json!([{"id":"guide","path":"guide.md"},{"path":"intro.md"}]);
        assert!(has_app_help(&manifest, "join"));
        assert!(has_app_help(&manifest, "convert"));
        assert!(!has_app_help(&manifest, SETTINGS));
        assert!(!has_app_help(&manifest, "command:download"));
    }

    #[test]
    fn enum_selection_uses_typed_values_even_when_labels_or_ids_match() {
        let mut spec = json!({"type":"boolean","options":[
            {"id":"enable","value":true,"label":"Activate"},
            {"id":"disable","value":false}
        ]});
        let options = manifest::options(&spec).unwrap();
        let (items, indices) = picker_items(&options, &spec, &json!(false));
        assert_eq!(items[0].label, "Activate");
        assert_eq!(items[1].label, "false");
        assert_eq!(items[1].value(), &json!(false));
        assert_eq!(indices, [IndexPath::new(1)]);
        assert!(
            picker_items(&options, &spec, &json!("disable"))
                .1
                .is_empty()
        );

        spec["multiple"] = json!(true);
        spec["options"][1]["label"] = json!("Activate");
        let options = manifest::options(&spec).unwrap();
        let (items, indices) = picker_items(&options, &spec, &json!([false, true]));
        assert_eq!(items[0].value(), &json!(true));
        assert_eq!(indices, [IndexPath::new(1), IndexPath::new(0)]);
        // The first displayed search match can be the last source item.
        assert_eq!(items[1].source_index, IndexPath::new(1));
    }

    #[test]
    fn language_refresh_preserves_input_keys_across_chained_providers() {
        let key = json!([true, ["second"]]);
        let mut child = super::Provider {
            query: Some(key.clone()),
            count: 2,
            ..Default::default()
        };
        assert_eq!(child.begin_query(&key), None);
        child.refresh = true;
        assert_eq!(child.begin_query(&key), Some(true));
        assert_eq!(child.count, 2);
        assert_eq!(child.begin_query(&key), None);
        child.refresh = true;
        assert_eq!(child.begin_query(&json!([true, ["first"]])), Some(false));
        assert_eq!(child.begin_query(&json!([false, ["second"]])), Some(false));
    }

    #[test]
    fn titles_read_current_app_command_and_settings_names() {
        let mut pkg = Package {
            language: Default::default(),
            manifest: json!({"id":"org.test.subtitle","name":"Subtitles",
                "apps":{"extract":{"name":"Extract"}},
                "settings":{"commands":{"download":{"name":"Download"}}}}),
            root: "test".into(),
            development: true,
        };
        assert_eq!(window_title(&pkg, "extract"), "Extract");
        pkg.manifest["apps"]["extract"]["name"] = json!("Extract subtitles");
        assert_eq!(window_title(&pkg, "extract"), "Extract subtitles");
        assert_eq!(window_title(&pkg, "command:download"), "Download");
        assert!(window_title(&pkg, SETTINGS).starts_with("Subtitles"));
    }
    #[test]
    fn validation_only_scrolls_clipped_fields() {
        let rect = |y, h| Bounds::new(point(px(30.), px(y)), size(px(280.), px(h)));
        let view = rect(90., 200.);
        let y = |top, height| reveal_offset(view, rect(top, height), px(-40.), px(120.));
        assert_eq!(y(93., 85.), px(-40.));
        assert_eq!(y(195., 95.), px(-40.));
        assert_eq!(y(76., 80.), px(-26.));
        assert_eq!(y(230., 77.), px(-57.));
        assert_eq!(y(120., 360.), px(-70.));
        assert_eq!(y(380., 50.), px(-120.));
    }
    use serde_json::{Value, json};
    #[test]
    fn picker_search_overrides_preserve_automatic_defaults() {
        assert!(!super::picker_searchable(&json!({}), 6));
        assert!(super::picker_searchable(&json!({}), 7));
        assert!(super::picker_searchable(&json!({"multiple":true}), 2));
        assert!(super::picker_searchable(&json!({"searchable":true}), 2));
        assert!(!super::picker_searchable(
            &json!({"searchable":false,"multiple":true}),
            20
        ));
    }

    fn test_field(spec: Value) -> Field {
        Field {
            id: "field".into(),
            section: "params",
            spec,
            control: Control::Files(Vec::new()),
            files_scroll: UniformListScrollHandle::new(),
            provider: None,
            derive: None,
            derived: Value::Null,
            choices: Vec::new(),
            issue: None,
            stale: None,
        }
    }

    #[test]
    fn autocomplete_checks_the_latest_provider_values_before_submission() {
        let mut f = test_field(json!({
            "type": "string", "control": "autocomplete", "minLength": 2,
            "options": {"provider":"languages.py"}
        }));
        f.provider = Some(super::Provider {
            query: Some(json!([true, []])),
            ..Default::default()
        });
        f.choices = vec![json!("fr")];
        assert_eq!(f.validate(Some(&json!("fr"))), None);
        assert!(f.validate(Some(&json!("French"))).is_some());
        f.choices.clear();
        assert!(f.validate(Some(&json!("fr"))).is_some());
        f.spec["allowCustom"] = json!(true);
        assert_eq!(f.validate(Some(&json!("fr"))), None);
        assert!(f.validate(Some(&json!("f"))).is_some());
    }

    #[test]
    fn form_layout_is_split_unless_the_app_opts_into_sidebar() {
        assert_eq!(FormLayout::from_entry(&json!({})), FormLayout::Split);
        assert_eq!(
            FormLayout::from_entry(&json!({"formLayout":"split"})),
            FormLayout::Split
        );
        assert_eq!(
            FormLayout::from_entry(&json!({"formLayout":"sidebar"})),
            FormLayout::Sidebar
        );
    }

    #[test]
    fn only_split_layout_places_save_destinations_in_the_workspace() {
        for spec in [
            json!({"type":"file","mode":"save"}),
            json!({"type":"directory","mode":"save","required":true}),
        ] {
            let field = test_field(spec);
            assert!(FormLayout::Split.in_workspace(&field));
            assert!(!FormLayout::Sidebar.in_workspace(&field));
        }
        let mut setting = test_field(json!({"type":"directory","mode":"save"}));
        setting.section = "settings";
        for layout in [FormLayout::Split, FormLayout::Sidebar] {
            assert!(!layout.in_workspace(&setting));
            assert!(!layout.in_workspace(&test_field(json!({"type":"boolean"}))));
            assert!(!layout.in_workspace(&test_field(json!({"type":"file"}))));
        }
    }

    #[test]
    fn only_split_layout_places_inputs_in_the_workspace() {
        for spec in [
            json!({"type":"string"}),
            json!({"type":"directory","required":true}),
            json!({"type":"file"}),
            json!({"type":"directory","multiple":true}),
            json!({"type":["file","directory"]}),
            json!({"type":"directory","group":"Source"}),
        ] {
            let mut input = test_field(spec);
            input.section = "inputs";
            assert!(FormLayout::Split.in_workspace(&input));
            assert!(!FormLayout::Sidebar.in_workspace(&input));
        }
    }

    #[test]
    fn provider_bounds_recheck_edited_values_and_visibility() {
        let mut f = test_field(json!({"type":"integer","max":50,"required":true}));
        assert!(f.validate(None).is_some());
        assert!(f.validate(Some(&json!(25))).is_none());
        f.derived = json!({"max":24,"visible":false});
        assert!(f.validate(Some(&json!(25))).is_some());
        assert!(f.validate(Some(&json!(24))).is_none());
        assert!(!f.visible(true));
    }
    #[test]
    fn a_retired_option_cannot_silently_revert_to_a_default() {
        let mut f = test_field(json!({"type":"string","default":"one","options":[
            {"id":"first","value":"one"}, {"id":"second","value":"two"}
        ]}));
        f.stale = Some(None);
        assert!(f.validate(None).is_some());
        assert!(f.validate(Some(&json!("two"))).is_none());
        f.stale = None;
        assert!(f.validate(None).is_none());
    }
    #[test]
    fn save_paths_may_omit_default_extension() {
        let f = test_field(json!({"type":"file","mode":"save","extensions":["srt"]}));
        assert!(f.validate(Some(&json!("new_subtitles"))).is_none());
        assert!(f.validate(Some(&json!("new_subtitles.png"))).is_some());
    }
    #[test]
    fn optional_multiselect_accepts_absence_and_checks_bounds() {
        let f = test_field(
            json!({"type":"string","multiple":true,"minItems":2,"options":[
                {"id":"french","value":"fr"}, {"id":"german","value":"de"}
            ]}),
        );
        assert!(f.validate(None).is_none());
        assert!(f.validate(Some(&json!(["fr"]))).is_some());
        assert!(f.validate(Some(&json!(["fr", "de"]))).is_none());
    }
}
