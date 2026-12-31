//! Result tables keep a view index over the original output. Row keys reference
//! stable source positions until the app replaces the output with a new array.
use super::*;
use component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use std::{cell::RefCell, cmp::Ordering as Order};

#[derive(Default)]
pub(super) struct Tables(RefCell<HashMap<String, View>>);

impl Tables {
    pub(super) fn replaced(&mut self, id: &str) {
        if let Some(view) = self.0.get_mut().get_mut(id) {
            view.replaced = true;
        }
    }

    pub(super) fn finalize(&mut self, old: &Value, new: &Value) {
        for (id, view) in self.0.get_mut() {
            // The final result usually repeats the streamed output.
            view.replaced |= old[id] != new[id];
        }
    }
}

impl Results {
    pub(crate) fn focus_table_search(&self, w: &mut Window, cx: &mut Context<Form>) -> bool {
        let visible = self.item_detail.is_some()
            || self.rows.is_empty()
            || self
                .show_outputs
                .unwrap_or(self.rows.len() == 1 && self.final_value["status"] == "success");
        if !visible {
            return false;
        }
        let tables = self.tables.0.borrow();
        let mut views = entries(self.displayed_outputs())
            .filter_map(|(id, rows)| tables.get(id).filter(|_| !array(rows).is_empty()));
        let Some(first) = views.next() else {
            return false;
        };
        let current = views
            .find(|view| {
                view.table.focus_handle(cx).is_focused(w)
                    || view.query.focus_handle(cx).is_focused(w)
            })
            .unwrap_or(first);
        current.query.update(cx, |i, cx| i.focus(w, cx));
        true
    }

    pub(super) fn table(
        &self,
        id: &str,
        spec: &Value,
        w: &mut Window,
        cx: &mut Context<Form>,
    ) -> Div {
        let rows = array(&self.displayed_outputs()[id]);
        let block = v_flex().gap_2().min_h_0().min_w_0();
        if rows.is_empty() {
            return block.child(note(t("No results"), cx));
        }
        if spec["type"] == "table" && entries(&spec["columns"]).next().is_some() {
            let mut tables = self.tables.0.borrow_mut();
            let view = tables
                .entry(id.to_owned())
                .or_insert_with(|| View::new(id, spec, rows, w, cx));
            view.sync(rows, spec, w, cx);
            return block.child(view.render(rows.len(), w, cx));
        }
        let owner = cx.entity();
        let key = id.to_owned();
        let spec = spec.clone();
        block.child(
            uniform_list(format!("result-{id}"), rows.len(), move |range, w, cx| {
                let result = &owner.read(cx).result;
                let data = &result.displayed_outputs()[&key];
                range
                    .map(|i| {
                        h_flex()
                            .w_full()
                            .px_1()
                            .h(px(34.))
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(result.output_row(format!("{key}-{i}"), &data[i], &spec, w, cx))
                    })
                    .collect()
            })
            .w_full()
            .h(px((rows.len().min(9) * 34) as f32)),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Ascending,
    Descending,
}

/// Null and missing cells stay at the bottom. Compare integer types without
/// reducing 64-bit counts and file offsets to floating point.
fn compare(a: &Value, b: &Value, direction: Direction) -> Order {
    if a.is_null() || b.is_null() {
        return a.is_null().cmp(&b.is_null());
    }
    let order = match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let integer = |n: &serde_json::Number| {
                n.as_i64()
                    .map(i128::from)
                    .or_else(|| n.as_u64().map(i128::from))
            };
            let xf = x.as_f64().unwrap();
            let yf = y.as_f64().unwrap();
            xf.partial_cmp(&yf).unwrap().then_with(|| {
                integer(x)
                    .unwrap_or(xf as i128)
                    .cmp(&integer(y).unwrap_or(yf as i128))
            })
        }
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        // A JSON column can mix types. Keep comparisons transitive, including
        // e.g. 2, 10 and the string "11".
        _ => {
            let rank = |v: &Value| match v {
                Value::Bool(_) => 0,
                Value::Number(_) => 1,
                Value::String(_) => 2,
                Value::Array(_) => 3,
                Value::Object(_) => 4,
                Value::Null => 5,
            };
            rank(a).cmp(&rank(b)).then_with(|| text(a).cmp(&text(b)))
        }
    };
    match direction {
        Direction::Ascending => order,
        Direction::Descending => order.reverse(),
    }
}

#[derive(Default)]
struct Index {
    processed: usize,
    search: String,
    sort: Option<(usize, Direction)>,
    visible: Vec<usize>,
    cache: SearchCache,
}

// Build lazily on the first search. Never retain an unbounded copy of a
// result. Beyond the budget, search directly in the remaining source rows.
#[derive(Default)]
struct SearchCache {
    rows: Vec<Box<str>>,
    bytes: usize,
}

impl SearchCache {
    const LIMIT: usize = 8 * 1024 * 1024;

    fn matches(&mut self, source: usize, row: &Value, columns: &[Field], term: &str) -> bool {
        if let Some(s) = self.rows.get(source) {
            return s.contains(term);
        }
        let mut normalized = String::new();
        let occupied = self.bytes + std::mem::size_of::<Box<str>>();
        let mut cache = source == self.rows.len() && occupied < Self::LIMIT;
        let mut matched = false;
        for field in columns {
            let value = &row[&field.key];
            let lower = match value {
                Value::String(s) => s.to_lowercase(),
                _ => text(value).to_lowercase(),
            };
            matched |= lower.contains(term);
            if cache && occupied + normalized.len() + lower.len() < Self::LIMIT {
                normalized.push_str(&lower);
                normalized.push('\0');
            } else {
                cache = false;
                if matched {
                    break;
                }
            }
        }
        if cache {
            self.bytes = occupied + normalized.len();
            self.rows.push(normalized.into_boxed_str());
        }
        matched
    }
}

impl Index {
    fn next(&self, column: usize) -> Option<Direction> {
        match self.sort {
            Some((id, Direction::Ascending)) if id == column => Some(Direction::Descending),
            Some((id, Direction::Descending)) if id == column => None,
            _ => Some(Direction::Ascending),
        }
    }

    fn reset(&mut self) {
        self.visible.clear();
        self.processed = 0;
    }

    fn replace(&mut self) {
        self.reset();
        self.cache = SearchCache::default();
    }

    fn extend(&mut self, rows: &[Value], columns: &[Field]) {
        let old_len = self.visible.len();
        let search = &self.search;
        self.visible.extend(
            (self.processed..rows.len()).filter(|i| {
                search.is_empty() || self.cache.matches(*i, &rows[*i], columns, search)
            }),
        );
        self.processed = rows.len();
        if let Some((column, direction)) = self.sort
            && old_len != self.visible.len()
        {
            let name = &columns[column].key;
            // A stable sort preserves declaration order among equal values,
            // including ties spanning multiple append events.
            let by_value =
                |a: &usize, b: &usize| compare(&rows[*a][name], &rows[*b][name], direction);
            if old_len > 0 && self.visible.len() == old_len + 1 {
                let new = self.visible.pop().unwrap();
                let pos = self
                    .visible
                    .partition_point(|i| by_value(i, &new) != Order::Greater);
                self.visible.insert(pos, new);
            } else {
                self.visible.sort_by(by_value);
            }
        }
    }
}

struct Field {
    key: String,
    label: String,
    link: Option<ClickAction>,
    sizing: Sizing,
    preferred: Pixels,
    width: Pixels,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sizing {
    Flexible,
    Compact,
    Manual,
}

impl Field {
    fn resize(&mut self, width: Pixels) {
        self.sizing = Sizing::Manual;
        self.preferred = width;
        self.width = width;
    }
}

// Always start from preferred widths so growing then shrinking the pane
// restores the same columns. A narrow pane keeps horizontal scrolling.
fn fit_columns(fields: &mut [Field], available: Pixels) {
    let preferred: Pixels = fields.iter().map(|f| f.preferred).sum();
    let mut extra = (available - preferred).max(px(0.));
    let grow = if fields.iter().any(|f| f.sizing == Sizing::Flexible) {
        Sizing::Flexible
    } else {
        Sizing::Compact
    };
    let mut remaining = fields.iter().filter(|f| f.sizing == grow).count();
    for field in fields {
        field.width = field.preferred;
        if field.sizing == grow {
            let share = if remaining == 1 {
                extra
            } else {
                (extra / remaining as f32).floor()
            };
            field.width += share;
            extra -= share;
            remaining -= 1;
        }
    }
}

fn label<'a>(key: &'a str, field: &'a Value) -> std::borrow::Cow<'a, str> {
    let name = field["label"].as_str().unwrap_or(key);
    match field["unit"].as_str() {
        Some(unit) => format!("{name} ({unit})").into(),
        None => name.into(),
    }
}

fn headers_match(columns: &[Field], spec: &Value) -> bool {
    let mut fields = entries(&spec["columns"]);
    columns.iter().all(|col| {
        fields.next().is_some_and(|(key, spec)| {
            col.key == *key
                && col.label == label(key, spec)
                && col.link == ClickAction::for_column(spec)
        })
    }) && fields.next().is_none()
}

fn estimated_width(value: &str) -> f32 {
    value
        .chars()
        .take(28)
        .map(|c| if c.is_ascii() { 7.5 } else { 14. })
        .sum()
}

fn fields(spec: &Value, rows: &[Value]) -> Vec<Field> {
    entries(&spec["columns"])
        .map(|(key, field)| {
            let label = label(key, field).into_owned();
            let link = ClickAction::for_column(field);
            let width = if link.is_some() {
                210.
            } else if field["type"] == "string" {
                // Sample only on creation, so streaming rows never move a column.
                rows.iter()
                    .take(32)
                    .filter_map(|row| row[key].as_str())
                    .map(|s| estimated_width(s) + 24.)
                    .fold(92., f32::max)
                    .min(180.)
            } else {
                108.
            };
            let width = px((estimated_width(&label) + 44.).clamp(width, 300.));
            Field {
                key: key.clone(),
                label,
                link,
                sizing: if link.is_some()
                    || matches!(field["type"].as_str(), Some("string" | "url"))
                {
                    Sizing::Flexible
                } else {
                    Sizing::Compact
                },
                preferred: width,
                width,
            }
        })
        .collect()
}

struct Model {
    owner: WeakEntity<Form>,
    id: String,
    fields: Vec<Field>,
    available: Pixels,
    index: Index,
    menu_focus: MenuFocus,
}

type State = TableState<Model>;

impl Model {
    fn cell(&self, row: usize, col: usize, cx: &App) -> String {
        let Some(entity) = self.owner.upgrade() else {
            return String::new();
        };
        let Some(&source) = self.index.visible.get(row) else {
            return String::new();
        };
        text(&entity.read(cx).result.displayed_outputs()[&self.id][source][&self.fields[col].key])
    }

    fn sort(&mut self, col: usize, cx: &App) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let rows = array(&owner.read(cx).result.displayed_outputs()[&self.id]);
        self.index.sort = self.index.next(col).map(|dir| (col, dir));
        self.index.reset();
        self.index.extend(rows, &self.fields);
    }
}

// The component owns widths during a drag. A stream update may refresh the
// table before the mouse is released, so capture changes here as well.
fn refresh(state: &mut State, top: bool, cx: &mut Context<State>) {
    for i in 0..state.delegate().fields.len() {
        if let Some(width) = state.col_width(i)
            && width != state.delegate().fields[i].width
        {
            state.delegate_mut().fields[i].resize(width);
        }
    }
    let model = state.delegate_mut();
    fit_columns(&mut model.fields, model.available);
    state.refresh(cx);
    if top && !state.delegate().index.visible.is_empty() {
        state.scroll_to_row(0, cx);
    }
    cx.notify();
}

impl TableDelegate for Model {
    fn columns_count(&self, _: &App) -> usize {
        self.fields.len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.index.visible.len()
    }
    fn row_key(&self, row: usize, _: &App) -> Option<component::SelectionKey> {
        self.index.visible.get(row).map(|i| (*i as u64).into())
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let field = &self.fields[col];
        Column::new(field.key.clone(), field.label.clone())
            .width(field.width)
            .min_width(px(74.))
            .max_width(field.width.max(px(1000.)))
    }

    // The default trailing spacer would add horizontal scrolling even
    // when the columns exactly fit the viewport.
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<State>,
    ) -> impl IntoElement {
        div().w_0()
    }

    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<State>,
    ) -> impl IntoElement {
        let field = &self.fields[col];
        let icon_name = match self.index.sort {
            Some((i, Direction::Ascending)) if i == col => Glyph::ChevronUp,
            Some((i, Direction::Descending)) if i == col => Glyph::ChevronDown,
            _ => Glyph::ArrowUpDown,
        };
        let action = t(match self.index.next(col) {
            Some(Direction::Ascending) => "Sort ascending",
            Some(Direction::Descending) => "Sort descending",
            None => "Restore original order",
        });
        let muted = cx.theme().muted_foreground;
        let hover = cx.theme().list_hover;
        h_flex()
            .id(("sort", col))
            .size_full()
            .gap_1()
            .cursor_pointer()
            .rounded_md()
            .hover(move |s| s.bg(hover))
            .child(
                ui::one_line(
                    ("column", col),
                    field.label.clone(),
                    format!("{} · {action}", field.label),
                    cx,
                )
                .min_w_0()
                .flex_1()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground),
            )
            .child(icon(icon_name).size(px(13.)).text_color(muted))
            .on_click(cx.listener(move |state, _, _, cx| {
                state.delegate_mut().sort(col, cx);
                refresh(state, true, cx);
            }))
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        Some(self.cell(row, col, cx).into())
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        w: &mut Window,
        cx: &mut Context<State>,
    ) -> impl IntoElement {
        let value = self.cell(row, col, cx);
        let field = &self.fields[col];
        let id = format!("cell-{row}-{col}");
        if let Some(action) = field.link
            && let Some(link) = PathLink::new(&value, action)
        {
            return link.render(id, &self.menu_focus, w, cx).into_any_element();
        }
        let label = field.label.clone();
        // A path in a text cell is still plain text. Keep its file name visible.
        let path = value.len() <= 4096 && Path::new(&value).is_absolute();
        let short = if path {
            &value[..]
        } else {
            &value[..value.floor_char_boundary(320)]
        };
        ui::one_line(
            id,
            short.to_owned(),
            format!("{short}\n{}", t("Double-click to view full text")),
            cx,
        )
        .when(path, |cell| cell.text_ellipsis_middle())
        .max_w_full()
        .text_size(px(14.))
        .text_color(cx.theme().foreground)
        .on_click(move |e, _, cx| {
            if e.click_count() == 2 && !value.is_empty() {
                document::open(label.clone(), value.clone(), cx);
            }
        })
        .into_any_element()
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<State>) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .child(note(t("No matching rows"), cx))
    }
}

struct View {
    table: Entity<State>,
    query: Entity<InputState>,
    locale: String,
    replaced: bool,
    export: Option<Result<(), String>>,
}

impl View {
    fn new(id: &str, spec: &Value, rows: &[Value], w: &mut Window, cx: &mut Context<Form>) -> Self {
        let query = cx.new(|cx| InputState::new(w, cx).placeholder(t("Search table")));
        refresh_on_edit(&query, cx);
        let delegate = Model {
            owner: cx.weak_entity(),
            id: id.into(),
            fields: fields(spec, rows),
            available: px(0.),
            index: Index::default(),
            menu_focus: MenuFocus::default(),
        };
        let table = cx.new(|cx| {
            State::new(delegate, w, cx)
                .multiple(true)
                .col_movable(false)
                .col_selectable(false)
                .loop_selection(false)
        });
        let selection = table.read(cx).selection_events().clone();
        cx.subscribe(&selection, |_, _, _, cx| cx.notify()).detach();
        cx.subscribe(&table, |_, table, event: &TableEvent, cx| {
            if matches!(event, TableEvent::ColumnWidthsChanged(_)) {
                table.update(cx, |state, cx| refresh(state, false, cx));
            }
        })
        .detach();
        Self {
            table,
            query,
            locale: cx.global::<Desktop>().locale.clone(),
            replaced: false,
            export: None,
        }
    }

    fn sync(&mut self, rows: &[Value], spec: &Value, w: &mut Window, cx: &mut Context<Form>) {
        let language_changed = self.locale != cx.global::<Desktop>().locale;
        if language_changed {
            self.locale = cx.global::<Desktop>().locale.clone();
            self.query.update(cx, |input, cx| {
                input.set_placeholder(t("Search table"), w, cx)
            });
        }
        let search = self.query.read(cx).value().trim().to_lowercase();
        let model = self.table.read(cx).delegate();
        // The language preference and the package's localized snapshot can
        // arrive on different frames when the library reloads asynchronously.
        let headers_changed = !headers_match(&model.fields, spec);
        let replaced = self.replaced || model.index.processed > rows.len();
        let reset = replaced || model.index.search != search;
        if !language_changed && !headers_changed && !reset && model.index.processed == rows.len() {
            return;
        }
        self.table.update(cx, |state, cx| {
            if replaced {
                state.clear_selection(cx);
                self.replaced = false;
            }
            let model = state.delegate_mut();
            if headers_changed {
                let mut updated = fields(spec, rows);
                for (new, old) in updated.iter_mut().zip(&model.fields) {
                    // Compare the component against the last rendered width,
                    // not the newly translated header's preferred width.
                    new.width = old.width;
                    if new.key == old.key && old.sizing == Sizing::Manual {
                        new.resize(old.width);
                    }
                }
                model.fields = updated;
            }
            if reset {
                if replaced {
                    model.index.replace();
                } else {
                    model.index.reset();
                }
                model.index.search = search;
            }
            model.index.extend(rows, &model.fields);
            refresh(state, reset, cx);
        });
    }

    fn render(&self, total: usize, w: &mut Window, cx: &mut Context<Form>) -> impl IntoElement {
        let state = self.table.read(cx);
        let model = state.delegate();
        let count = model.index.visible.len();
        let selected = state.selected_row_count(cx);
        let id = model.id.clone();
        let label = format!("{count} / {total}");
        let selected_tip = format!("{}  ·  {selected}", t("Copy selected rows"));
        let copy_view = self.table.clone();
        let copy_selection = self.table.clone();
        let copy_keyboard = self.table.clone();
        let export = self.table.clone();
        let info = match &self.export {
            Some(Err(e)) => ui::feedback("table-error", e.clone(), true, cx),
            _ => ui::one_line("count", label.clone(), label, cx),
        };
        let done = matches!(self.export, Some(Ok(())));
        let toolbar = h_flex()
            .flex_shrink_0()
            .gap_1()
            .min_w_0()
            .child(
                div().flex_1().min_w_0().mr_1().child(
                    input_field(&self.query, w, cx)
                        .cleanable(true)
                        .prefix(icon(Glyph::Search)),
                ),
            )
            .child(info.max_w(relative(0.23)))
            .child(
                Button::new("copy-selected")
                    .ghost()
                    .size(px(30.))
                    .icon(icon(Glyph::Copy))
                    .tooltip(selected_tip)
                    .disabled(selected == 0)
                    .on_click(cx.listener(move |s, _, _, cx| copy(s, &copy_selection, true, cx))),
            )
            .child(
                Button::new("copy-visible")
                    .ghost()
                    .size(px(30.))
                    .icon(icon(Glyph::Table))
                    .tooltip(t("Copy visible table"))
                    .disabled(count == 0)
                    .on_click(cx.listener(move |s, _, _, cx| copy(s, &copy_view, false, cx))),
            )
            .child(
                Button::new("export-csv")
                    .ghost()
                    .size(px(30.))
                    .icon(icon(if done { Glyph::Check } else { Glyph::FileDown }))
                    .tooltip(t(if done {
                        "CSV exported"
                    } else {
                        "Export visible table as CSV"
                    }))
                    .disabled(count == 0)
                    .on_click(cx.listener(move |s, _, _, cx| export_csv(s, &export, cx))),
            );
        let height = px(34. + 32. * total.min(9) as f32 + 10.);
        let table = self.table.clone();
        v_flex()
            .id(format!("table-{id}"))
            .w_full()
            .min_w_0()
            .gap_2()
            .child(toolbar)
            .child(
                div()
                    .h(height)
                    .w_full()
                    .min_w_0()
                    .on_children_prepainted(move |children, w, cx| {
                        let Some(bounds) = children.first() else {
                            return;
                        };
                        // DataTable has a 1 px border on either side.
                        let available = (bounds.size.width - px(2.)).floor();
                        if available > px(0.) && table.read(cx).delegate().available != available {
                            let table = table.clone();
                            w.defer(cx, move |_, cx| {
                                table.update(cx, |state, cx| {
                                    state.delegate_mut().available = available;
                                    refresh(state, false, cx);
                                });
                            });
                        }
                    })
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        if shortcut(&e.keystroke.modifiers) && e.keystroke.key == "c" {
                            let selected = copy_keyboard.read(cx).selected_row_count(cx) > 0;
                            copy(s, &copy_keyboard, selected, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        DataTable::new(&self.table)
                            .accessibility_label(id)
                            .header_row_height(px(34.)),
                    ),
            )
    }
}

fn copy(form: &Form, state: &Entity<State>, selected: bool, cx: &mut App) {
    let state = state.read(cx);
    let selection = selected.then(|| state.selected_rows(cx));
    let output = snapshot(form, state.delegate(), selection.as_deref(), false);
    if !output.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(output));
    }
}

fn export_csv(form: &Form, table: &Entity<State>, cx: &mut Context<Form>) {
    let model = table.read(cx).delegate();
    let id = model.id.clone();
    let state = table.downgrade();
    let body = snapshot(form, model, None, true);
    let dialog = cx.prompt_for_new_path(
        &std::env::current_dir().unwrap_or_default(),
        Some(&format!("{id}.csv")),
    );
    cx.spawn(async move |weak, cx| {
        let result: anyhow::Result<bool> = async {
            let Some(mut file) = dialog.await?? else {
                return Ok(false);
            };
            if file.extension().is_none() {
                file.set_extension("csv");
            }
            smol::unblock(move || save_log(&file, &body)).await?;
            Ok(true)
        }
        .await;
        if matches!(result, Ok(false)) {
            return;
        }
        let ok = result.is_ok();
        let message = result.map(|_| ()).map_err(|err| {
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
            {
                t("The CSV file already exists. Choose another name.").to_owned()
            } else {
                err.to_string()
            }
        });
        let update =
            |form: &mut Form, cx: &mut Context<Form>, message: Option<Result<(), String>>| {
                if let Some(view) = form.result.tables.0.get_mut().get_mut(&id)
                    && view.table.downgrade() == state
                    && (message.is_some() || matches!(view.export, Some(Ok(()))))
                {
                    view.export = message;
                    cx.notify();
                }
            };
        let _ = weak.update(cx, |s, cx| update(s, cx, Some(message)));
        if ok {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = weak.update(cx, |s, cx| update(s, cx, None));
        }
    })
    .detach();
}

fn snapshot(form: &Form, model: &Model, selection: Option<&[usize]>, csv: bool) -> String {
    let rows = array(&form.result.displayed_outputs()[&model.id]);
    let columns = &model.fields;
    let indices = &model.index.visible;
    encode(rows, columns, indices, selection, csv)
}

fn encode(
    rows: &[Value],
    columns: &[Field],
    visible: &[usize],
    selection: Option<&[usize]>,
    csv: bool,
) -> String {
    let sep = if csv { ',' } else { '\t' };
    let mut out = String::new();
    if csv {
        out.push('\u{feff}');
    }
    if selection.is_none() {
        for (i, column) in columns.iter().enumerate() {
            if i > 0 {
                out.push(sep);
            }
            write_cell(&mut out, &column.label, sep, true);
        }
    }
    let mut first = selection.is_some();
    let mut row = |source: usize| {
        let Some(values) = rows.get(source) else {
            return;
        };
        if !first {
            out.push_str("\r\n");
        }
        first = false;
        for (i, column) in columns.iter().enumerate() {
            if i > 0 {
                out.push(sep);
            }
            let cell = &values[&column.key];
            if let Some(s) = cell.as_str() {
                write_cell(&mut out, s, sep, true)
            } else {
                write_cell(&mut out, &text(cell), sep, false)
            }
        }
    };
    if let Some(indices) = selection {
        for i in indices {
            if let Some(source) = visible.get(*i) {
                row(*source);
            }
        }
    } else {
        for source in visible {
            row(*source);
        }
    }
    out
}

fn write_cell(out: &mut String, raw: &str, delimiter: char, guard: bool) {
    // Quote according to the delimiter. A CSV quote alone does not neutralize
    // formulas when the result is pasted into a spreadsheet.
    let quote = raw.contains([delimiter, '"', '\r', '\n']);
    if quote {
        out.push('"');
    }
    if guard
        && (raw.starts_with(['\t', '\r', '\n'])
            || raw
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .starts_with([
                    '=', '+', '-', '@', '\u{ff1d}', '\u{ff0b}', '\u{ff0d}', '\u{ff20}',
                ]))
    {
        out.push('\'');
    }
    if raw.contains('"') {
        out.push_str(&raw.replace('"', "\"\""));
    } else {
        out.push_str(raw);
    }
    if quote {
        out.push('"');
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClickAction, Direction, Field, Index, SearchCache, encode, fields, fit_columns,
        headers_match, px, save_log,
    };
    use serde_json::json;
    use std::time::Instant;

    fn columns() -> Vec<Field> {
        fields(
            &json!({"columns":{
                "name":{"type":"string","label":"File"},
                "bytes":{"type":"integer","label":"Size","unit":"B"}
            }}),
            &[],
        )
    }

    fn widths(cols: &[Field]) -> Vec<f32> {
        cols.iter().map(|f| f32::from(f.width)).collect()
    }

    #[test]
    fn duplicate_table_shares_spare_width_and_scrolls_in_a_narrow_pane() {
        let spec = json!({"columns":{
            "group":{"type":"integer","label":"组"},
            "size":{"type":"integer","label":"大小","unit":"B"},
            "file":{"type":"file","label":"文件"},
            "hash":{"type":"string","label":"摘要"}
        }});
        let mut cols = fields(&spec, &[json!({"hash":"a".repeat(64)})]);
        for available in [769., 1250., 400., 769.] {
            fit_columns(&mut cols, px(available));
            let extra = (available - 606.).max(0.);
            assert_eq!(
                widths(&cols),
                [
                    108.,
                    108.,
                    210. + (extra / 2.).floor(),
                    180. + (extra / 2.).ceil()
                ]
            );
        }
    }

    #[test]
    fn only_untouched_columns_absorb_space_after_a_drag() {
        let mut cols = fields(
            &json!({"columns":{
                "dir":{"type":"directory"},
                "location":{"type":["file","directory"]},
                "flag":{"type":"boolean"}
            }}),
            &[],
        );
        fit_columns(&mut cols, px(800.));
        assert_eq!(widths(&cols), [346., 346., 108.]);
        cols[0].resize(px(225.5));
        fit_columns(&mut cols, px(800.));
        assert_eq!(widths(&cols), [225.5, 466.5, 108.]);
        fit_columns(&mut cols, px(480.));
        assert_eq!(widths(&cols), [225.5, 210., 108.]);
        cols[1].resize(px(250.));
        fit_columns(&mut cols, px(800.));
        assert_eq!(widths(&cols), [225.5, 250., 324.5]);
        cols[2].resize(px(110.));
        fit_columns(&mut cols, px(900.));
        assert_eq!(widths(&cols), [225.5, 250., 110.]);
    }

    #[test]
    fn compact_only_and_single_column_tables_can_fill_the_pane() {
        let mut cols = fields(
            &json!({"columns":{
                "count":{"type":"integer"}, "ok":{"type":"boolean"}
            }}),
            &[],
        );
        fit_columns(&mut cols, px(601.));
        assert_eq!(widths(&cols), [300., 301.]);
        let mut cols = fields(&json!({"columns":{"url":{"type":"url"}}}), &[]);
        fit_columns(&mut cols, px(1450.));
        assert_eq!(widths(&cols), [1450.]);
    }

    #[test]
    fn single_file_and_directory_columns_default_to_reveal() {
        for kind in [
            json!("file"),
            json!("directory"),
            json!(["file", "directory"]),
        ] {
            let mut column = json!({"type":kind});
            assert_eq!(ClickAction::for_column(&column), Some(ClickAction::Reveal));
            column["clickAction"] = json!("reveal");
            assert_eq!(ClickAction::for_column(&column), Some(ClickAction::Reveal));
            column["clickAction"] = json!("open");
            assert_eq!(ClickAction::for_column(&column), Some(ClickAction::Open));
            assert_eq!(
                ClickAction::for_column(&json!({"type":kind,"multiple":true})),
                None
            );
        }
    }

    #[test]
    fn click_action_changes_the_link_without_changing_row_values() {
        let mut spec = json!({"columns":{
            "file":{"type":"file","label":"Name","clickAction":"open"},
            "location":{"type":"file","label":"Location"},
            "text":{"type":"string","label":"Text"}
        }});
        let path = std::env::current_exe().unwrap();
        let rows = [json!({"file":path, "location":path, "text":path})];
        let cols = fields(&spec, &rows);
        assert_eq!(cols[0].link, Some(ClickAction::Open));
        assert_eq!(cols[1].link, Some(ClickAction::Reveal));
        assert_eq!(cols[2].link, None);
        assert_eq!(cols[0].width, cols[1].width);
        assert_eq!(
            encode(&rows, &cols, &[0], Some(&[0]), false),
            vec![path.to_string_lossy(); 3].join("\t")
        );
        spec["columns"]["file"]["clickAction"] = json!("reveal");
        assert!(!headers_match(&cols, &spec));
    }

    #[test]
    fn short_text_columns_leave_room_for_long_values_and_respect_header_widths() {
        let spec = json!({"columns":{
            "id":{"type":"string","label":"ID"},
            "state":{"type":"string","label":"Current availability"},
            "description":{"type":"string","label":"Description"}
        }});
        let sample = json!({"id":"a", "state":"ok", "description":"a".repeat(1000)});
        let mut rows = vec![sample; 32];
        rows.push(json!({"id":"z".repeat(500)}));
        let cols = fields(&spec, &rows);
        assert!(cols[0].width < cols[2].width);
        assert!(cols[1].width > cols[0].width);
        assert_eq!(f32::from(cols[2].width), 180.);
    }

    #[test]
    fn localized_labels_and_units_follow_the_snapshot_while_data_keys_stay_fixed() {
        let localized = json!({"columns":{
            "name":{"type":"string","label":"Fichier"},
            "bytes":{"type":"integer","label":"Taille","unit":"octets"}
        }});
        assert!(!headers_match(&columns(), &localized));
        let cols = fields(&localized, &[]);
        assert!(headers_match(&cols, &localized));
        assert_eq!(
            encode(
                &[json!({"name":"a.txt","bytes":5})],
                &cols,
                &[0],
                None,
                false
            ),
            "Fichier\tTaille (octets)\r\na.txt\t5"
        );
        let wide = fields(
            &json!({"columns":{
                "long":{"type":"string","label":"\u{ff41}".repeat(100)},
                "path":{"type":"file","label":"Path"}
            }}),
            &[],
        );
        assert_eq!(f32::from(wide[0].width), 300.);
        assert!(f32::from(wide[1].width) >= 210.);
    }

    #[test]
    fn cache_resets_on_replacement_and_falls_back_to_live_search_when_full() {
        let cols = columns();
        let mut index = Index {
            search: "old".into(),
            ..Index::default()
        };
        index.extend(&[json!({"name":"Old"})], &cols);
        assert_eq!(index.visible, [0]);
        assert_eq!(index.cache.rows.len(), 1);
        index.replace();
        let rows = [json!({"name":"New"}), json!({"name":"Next"})];
        index.extend(&rows[..1], &cols);
        assert!(index.visible.is_empty());
        index.reset();
        index.search = "ne".into();
        index.cache.bytes = SearchCache::LIMIT;
        index.extend(&rows, &cols);
        assert_eq!(index.visible, [0, 1]);
        assert_eq!(index.cache.rows.len(), 1);
    }

    #[test]
    fn copying_a_single_column_retains_leading_empty_rows() {
        let rows = [json!({"name":""}), json!({"name":"Second"})];
        assert_eq!(
            encode(&rows, &columns()[..1], &[0, 1], Some(&[0, 1]), false),
            "\r\nSecond"
        );
    }

    #[test]
    fn sorting_keeps_ties_stable_through_appends_and_nulls_last() {
        let columns = columns();
        let rows = [
            json!({"bytes":10}),
            json!({"bytes":2}),
            json!({}),
            json!({"bytes":2}),
            json!({"bytes":9_007_199_254_740_993_u64}),
            json!({"bytes":9_007_199_254_740_992_u64}),
            json!({"bytes":-31}),
            json!({"bytes":1.5}),
        ];
        let mut index = Index::default();
        for (direction, order) in [
            (Some(Direction::Ascending), [6, 7, 1, 3, 0, 5, 4, 2]),
            (Some(Direction::Descending), [4, 5, 0, 1, 3, 7, 6, 2]),
            (None, [0, 1, 2, 3, 4, 5, 6, 7]),
        ] {
            assert_eq!(index.next(1), direction);
            index.sort = direction.map(|d| (1, d));
            index.reset();
            index.extend(&rows[..3], &columns);
            index.extend(&rows[..4], &columns);
            index.extend(&rows, &columns);
            assert_eq!(index.visible, order);
            assert_eq!(index.processed, 8);
        }
        assert_eq!(index.next(0), Some(Direction::Ascending));
    }

    #[test]
    fn search_and_copy_follow_current_order_and_ignore_hidden_and_unpublished_data() {
        let rows = [
            json!({"name":"TÉST-3","bytes":3}),
            json!({"name":"other","bytes":11,"hidden":"tést"}),
            json!({"name":"tést-2","bytes":2}),
            json!({"name":"tést-1","bytes":1}),
        ];
        let columns = columns();
        let mut index = Index {
            search: "tést".into(),
            sort: Some((1, Direction::Ascending)),
            ..Index::default()
        };
        index.extend(&rows[..2], &columns);
        index.extend(&rows, &columns);
        assert_eq!(index.visible, [3, 2, 0]);
        assert_eq!(
            encode(&rows, &columns, &index.visible, None, false),
            "File\tSize (B)\r\ntést-1\t1\r\ntést-2\t2\r\nTÉST-3\t3"
        );
        assert_eq!(
            encode(&rows, &columns, &index.visible, Some(&[0, 2]), false),
            "tést-1\t1\r\nTÉST-3\t3"
        );
        assert_eq!(
            encode(&rows, &columns, &index.visible, Some(&[]), false),
            ""
        );
        index.reset();
        index.search = "11".into();
        index.extend(&rows, &columns);
        assert_eq!(index.visible, [1]);
    }

    #[test]
    fn csv_escapes_formula_strings_headers_and_line_endings_and_never_overwrites() {
        let mut cols = columns();
        cols[0].label = "+Header".to_owned();
        let rows = [
            json!({"name":"@formula","bytes":-256}),
            json!({"name":"A,\"B\"\nLine","bytes":16}),
            json!({"name":" =1","bytes":0}),
            json!({"name":"\tCMD"}),
        ];
        let body = encode(&rows, &cols, &[0, 1, 2, 3], None, true);
        assert_eq!(
            body,
            "\u{feff}'+Header,Size (B)\r\n'@formula,-256\r\n\"A,\"\"B\"\"\nLine\",16\r\n' =1,0\r\n'\tCMD,"
        );
        let file = std::env::temp_dir().join(format!("mocubie-table-{}.csv", uuid::Uuid::new_v4()));
        save_log(&file, &body).unwrap();
        assert_eq!(
            save_log(&file, "other").unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), body);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn search_large_stream_by_visible_columns_without_reordering_source() {
        let rows=(0..10_000_u64).map(|i|json!({
            "name":format!("D:/Inputs/Billing-2026/{}-report-{i}.pdf",if i%10==0{"Final"}else{"Draft"}),
            "bytes":i
        })).collect::<Vec<_>>();
        let columns = columns();
        let mut index = Index {
            search: "final".into(),
            sort: Some((1, Direction::Descending)),
            ..Index::default()
        };
        let start = Instant::now();
        for end in (100..=rows.len()).step_by(100) {
            index.extend(&rows[..end], &columns);
        }
        let initial = start.elapsed();
        assert_eq!(index.visible.len(), 1000);
        assert_eq!(index.visible[0], 9990);
        assert_eq!(index.visible.last(), Some(&0));
        let start = Instant::now();
        for _ in 0..1000 {
            index.extend(&rows, &columns);
        }
        let cached = start.elapsed();
        index.reset();
        index.search = "report-99".into();
        let start = Instant::now();
        index.extend(&rows, &columns);
        eprintln!(
            "10k / 100 batches {initial:?}, 1k unchanged reads {cached:?}, new search {:?}",
            start.elapsed()
        );
        assert_eq!(index.visible.len(), 111);
        assert_eq!(index.visible[0], 9999);
        assert_eq!(rows[0]["bytes"], 0);
    }
}
