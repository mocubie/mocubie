//! One editable string. Suggestions are local to the field and never replace
//! the editor when a provider replies or the display language changes.
use super::*;
use component::list::{ListDelegate, ListItem, ListState};

pub(super) struct Autocomplete {
    pub input: Entity<InputState>,
    list: Entity<ListState<Suggestions>>,
}

impl Autocomplete {
    pub fn new(
        spec: &Value,
        initial: &Value,
        items: Vec<Value>,
        w: &mut Window,
        cx: &mut Context<Form>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(Self::hint(spec))
                .default_value(text(initial))
        });
        refresh_on_edit(&input, cx);
        let list = cx.new(|cx| {
            ListState::new(
                Suggestions {
                    input: input.clone(),
                    items,
                    matches: Vec::new(),
                    selected: None,
                },
                w,
                cx,
            )
        });
        Self { input, list }
    }

    pub fn hint(spec: &Value) -> String {
        spec["placeholder"]
            .as_str()
            .unwrap_or_else(|| t("Type or press ↓ for suggestions"))
            .to_owned()
    }

    pub fn render(&self, w: &mut Window, cx: &mut App) -> Input {
        input_field(&self.input, w, cx)
            .cleanable(true)
            .list(&self.list)
    }

    pub fn set_items(&self, items: Vec<Value>, w: &mut Window, cx: &mut App) {
        let query = self.input.read(cx).value();
        self.list.update(cx, |list, cx| {
            list.set_selected_index(None, w, cx);
            let data = list.delegate_mut();
            data.matches = matching_rows(&items, query.trim());
            data.items = items;
            cx.notify();
        });
    }
}

struct Suggestions {
    input: Entity<InputState>,
    items: Vec<Value>,
    matches: Vec<usize>,
    selected: Option<IndexPath>,
}

fn matching_rows(items: &[Value], query: &str) -> Vec<usize> {
    let needle = query.to_lowercase();
    items
        .iter()
        .enumerate()
        .filter_map(|(row, item)| {
            (needle.is_empty()
                || ["label", "value"].iter().any(|key| {
                    item[*key]
                        .as_str()
                        .is_some_and(|s| s.to_lowercase().contains(&needle))
                }))
            .then_some(row)
        })
        .collect()
}

impl Suggestions {
    fn item(&self, ix: IndexPath) -> Option<&Value> {
        self.items.get(*self.matches.get(ix.row)?)
    }
}

impl ListDelegate for Suggestions {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.matches = matching_rows(&self.items, query);
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matches.len()
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        Some(display_text(&self.item(ix)?["label"]).into())
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let item = self.item(ix)?;
        let label = display_text(&item["label"]);
        let value = display_text(&item["value"]);
        let row = h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(item["label"] != item["value"], |row| {
                row.child(
                    div()
                        .max_w(relative(0.5))
                        .truncate()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(value),
                )
            });
        Some(ListItem::new(ix.row).child(row))
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }

    fn confirm(&mut self, _: bool, w: &mut Window, cx: &mut Context<ListState<Self>>) {
        if let Some(item) = self.selected.and_then(|ix| self.item(ix)) {
            self.input.update(cx, |input, cx| {
                input.replace_all(display_text(&item["value"]), w, cx);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::matching_rows;
    use serde_json::json;

    #[test]
    fn filters_labels_and_values_in_source_order() {
        let items = [
            json!({"label":"Français","value":"fr"}),
            json!({"label":"法语（加拿大）","value":"fr-CA"}),
            json!({"label":"中文","value":"zh-CN"}),
        ];
        assert_eq!(matching_rows(&items, ""), [0, 1, 2]);
        assert_eq!(matching_rows(&items, "FR"), [0, 1]);
        assert_eq!(matching_rows(&items, "ANÇ"), [0]);
        assert_eq!(matching_rows(&items, "加拿大"), [1]);
        assert_eq!(matching_rows(&items, "zh-cn"), [2]);
        assert!(matching_rows(&items, "unknown").is_empty());
    }
}
