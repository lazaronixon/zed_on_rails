//! Selects for a text field: a button that opens a list of the project's
//! names to pick from, filtered for long lists, and taking a value of one's
//! own where the names are only suggestions. The field's input keeps the
//! value, so the code reading it is the same as for a text field.

use std::sync::Arc;

use gpui::{AnyElement, App, DismissEvent, Entity, Focusable as _, Task, Window};
use picker::{Picker, PickerDelegate};
use ui::{ButtonLike, ContextMenu, ListItem, ListItemSpacing, PopoverMenu, prelude::*};
use ui_input::InputField;

/// A select with a filter, for lists that can be long, whose value is the
/// text of `input`: one of `items`, or several separated by spaces when
/// `multiple`.
pub(crate) fn select_box(
    id: &str,
    input: &Entity<InputField>,
    items: Vec<String>,
    multiple: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    filtered_select(id, input, items, multiple, false, window, cx)
}

/// A select with a filter like [`select_box`], whose first row takes what's
/// typed in the filter as a value of one's own, for fields where `items` are
/// only suggestions.
pub(crate) fn combo_box(
    id: &str,
    input: &Entity<InputField>,
    items: Vec<String>,
    multiple: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    filtered_select(id, input, items, multiple, true, window, cx)
}

fn filtered_select(
    id: &str,
    input: &Entity<InputField>,
    items: Vec<String>,
    multiple: bool,
    custom: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // Keyed by the items so the list is built again once they're read from
    // the project, which happens after the dialog first draws.
    let picker_key = SharedString::from(format!("{id}-picker-{custom}-{}", items.join(",")));
    let picker = window.use_keyed_state(picker_key, cx, {
        let input = input.clone();
        move |window, cx| {
            let delegate = SelectDelegate {
                input,
                items,
                multiple,
                custom,
                rows: Vec::new(),
                selected_index: 0,
            };
            Picker::uniform_list(delegate, window, cx)
                .initial_width(rems(20.))
                .max_height(rems(20.))
                .popover()
        }
    });
    div()
        .w(rems(20.))
        .child(
            PopoverMenu::new(SharedString::from(format!("{id}-popover")))
                .full_width(true)
                .menu(move |window, cx| {
                    picker.update(cx, |picker, cx| picker.refresh(window, cx));
                    Some(picker.clone())
                })
                .trigger(trigger(id, input, true, cx))
                .anchor(gpui::Anchor::TopLeft)
                // PopoverMenu applies the offset twice, and its default one
                // shifts the list left of the button.
                .offset(gpui::point(px(0.), px(2.))),
        )
        .into_any_element()
}

/// A dropdown, like the dialogs' other ones, for short lists, whose value is
/// the text of `input`: one of `items`, or several separated by spaces when
/// `multiple`.
pub(crate) fn plain_select(
    id: &str,
    input: &Entity<InputField>,
    items: Vec<String>,
    multiple: bool,
    cx: &mut App,
) -> AnyElement {
    let trigger = trigger(id, input, false, cx);
    let input = input.clone();
    PopoverMenu::new(SharedString::from(format!("{id}-popover")))
        .menu(move |window, cx| {
            let items = items.clone();
            let input = input.clone();
            let build = move |mut menu: ContextMenu, cx: &App| {
                let picked = values(&input, multiple, cx);
                if !picked.is_empty() {
                    let input = input.clone();
                    let label = if multiple { "Clear" } else { "None" };
                    menu = menu
                        .entry(label, None, move |window, cx| {
                            set_values(&input, &[], window, cx)
                        })
                        .separator();
                }
                let listed = listed_items(&items, &picked, multiple);
                if listed.is_empty() {
                    menu = menu.label("None found in this project.");
                }
                for item in listed {
                    let input = input.clone();
                    let toggled = picked.contains(&item);
                    menu = menu.toggleable_entry(
                        item.clone(),
                        toggled,
                        IconPosition::End,
                        None,
                        move |window, cx| pick(&input, &item, multiple, window, cx),
                    );
                }
                menu
            };
            // Several picks keep the menu open, built again after each one.
            Some(if multiple {
                ContextMenu::build_persistent(window, cx, move |menu, _, cx| build(menu, cx))
            } else {
                ContextMenu::build(window, cx, move |menu, _, cx| build(menu, cx))
            })
        })
        .trigger(trigger)
        .anchor(gpui::Anchor::TopRight)
        .attach(gpui::Anchor::BottomRight)
        .offset(gpui::point(px(0.), px(2.)))
        .into_any_element()
}

/// The button that shows a select's value and opens its list; it fills the
/// select's width when `fill`, and fits its value otherwise.
fn trigger(id: &str, input: &Entity<InputField>, fill: bool, cx: &App) -> ButtonLike {
    let value = input.read(cx).text(cx);
    let (label, color) = if value.trim().is_empty() {
        (input.read(cx).placeholder().clone(), Color::Placeholder)
    } else {
        (SharedString::from(value), Color::Default)
    };
    // The input isn't drawn, so the button takes its focus handle: a dialog
    // that focuses the field focuses the button.
    let focus_handle = input.read(cx).focus_handle(cx);
    ButtonLike::new(SharedString::from(format!("{id}-trigger")))
        .track_focus(&focus_handle)
        .style(ButtonStyle::Outlined)
        .size(ButtonSize::Medium)
        .when(fill, |button| button.full_width())
        .tab_index(0isize)
        .child(
            h_flex()
                .when(fill, |row| row.w_full())
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .overflow_x_hidden()
                        .text_ellipsis()
                        .child(Label::new(label).color(color)),
                )
                .child(
                    Icon::new(IconName::ChevronUpDown)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                ),
        )
}

/// The names a field holding several keeps, in the order typed.
fn names(text: &str) -> Vec<String> {
    text.split(|character: char| character.is_whitespace() || character == ',')
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn values(input: &Entity<InputField>, multiple: bool, cx: &App) -> Vec<String> {
    let text = input.read(cx).text(cx);
    if multiple {
        names(&text)
    } else {
        let text = text.trim();
        if text.is_empty() {
            Vec::new()
        } else {
            vec![text.to_string()]
        }
    }
}

fn set_values(input: &Entity<InputField>, values: &[String], window: &mut Window, cx: &mut App) {
    let editor = input.read(cx).editor().clone();
    editor.set_text(&values.join(" "), window, cx);
}

/// Sets `item` as the value, or adds or removes it when the field holds
/// several.
fn pick(input: &Entity<InputField>, item: &str, multiple: bool, window: &mut Window, cx: &mut App) {
    if !multiple {
        set_values(input, &[item.to_string()], window, cx);
        return;
    }
    let mut picked = values(input, true, cx);
    match picked.iter().position(|value| value == item) {
        Some(position) => {
            picked.remove(position);
        }
        None => picked.push(item.to_string()),
    }
    set_values(input, &picked, window, cx);
}

/// The items to list: a field holding several also lists the names it holds
/// that the project doesn't, such as ones from before a rename, so they can
/// be removed.
fn listed_items(items: &[String], picked: &[String], multiple: bool) -> Vec<String> {
    let mut listed = Vec::new();
    if multiple {
        listed.extend(
            picked
                .iter()
                .filter(|value| !items.contains(value))
                .cloned(),
        );
    }
    listed.extend(items.iter().cloned());
    listed
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// What's typed in the filter, taken as a value of one's own.
    Typed(String),
    Item(String),
    Clear,
}

struct SelectDelegate {
    input: Entity<InputField>,
    items: Vec<String>,
    multiple: bool,
    /// Whether it takes a value that isn't one of `items`.
    custom: bool,
    rows: Vec<Row>,
    selected_index: usize,
}

impl PickerDelegate for SelectDelegate {
    type ListItem = ListItem;

    fn name() -> &'static str {
        "Select"
    }

    fn match_count(&self) -> usize {
        self.rows.len()
    }

    fn selected_index(&self) -> usize {
        self.selected_index
    }

    fn set_selected_index(
        &mut self,
        index: usize,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) {
        self.selected_index = index;
    }

    fn placeholder_text(&self, _window: &mut Window, _cx: &mut App) -> Arc<str> {
        if self.custom {
            "Filter, or type a name".into()
        } else {
            "Filter".into()
        }
    }

    fn no_matches_text(&self, _window: &mut Window, _cx: &mut App) -> Option<SharedString> {
        if self.custom {
            Some("Type a name.".into())
        } else {
            Some("None found in this project.".into())
        }
    }

    fn update_matches(
        &mut self,
        query: String,
        _window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> Task<()> {
        let query = query.trim().to_string();
        let lowercase_query = query.to_lowercase();
        let picked = values(&self.input, self.multiple, cx);
        let matching = listed_items(&self.items, &picked, self.multiple)
            .into_iter()
            .filter(|item| item.to_lowercase().contains(&lowercase_query))
            .collect::<Vec<_>>();
        let mut rows = Vec::new();
        // A name of one's own is a single word, as the fields hold names.
        if self.custom
            && !query.is_empty()
            && !query.contains(char::is_whitespace)
            && !matching.contains(&query)
        {
            rows.push(Row::Typed(query));
        }
        if lowercase_query.is_empty() && !picked.is_empty() {
            rows.push(Row::Clear);
        }
        rows.extend(matching.into_iter().map(Row::Item));
        self.selected_index = if lowercase_query.is_empty() && !self.multiple {
            rows.iter()
                .position(|row| matches!(row, Row::Item(item) if picked.contains(item)))
                .unwrap_or(0)
        } else {
            0
        };
        self.rows = rows;
        Task::ready(())
    }

    fn confirm(&mut self, _secondary: bool, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(row) = self.rows.get(self.selected_index).cloned() else {
            return;
        };
        match row {
            Row::Typed(item) | Row::Item(item) => {
                pick(&self.input, &item, self.multiple, window, cx)
            }
            Row::Clear => set_values(&self.input, &[], window, cx),
        }
        if !self.multiple {
            cx.emit(DismissEvent);
            return;
        }
        // The list stays open for more picks, starting again from all items.
        cx.defer_in(window, |picker, window, cx| {
            picker.set_query("", window, cx);
            picker.refresh(window, cx);
        });
    }

    fn dismissed(&mut self, _window: &mut Window, _cx: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        index: usize,
        selected: bool,
        _window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> Option<Self::ListItem> {
        let row = self.rows.get(index)?;
        let (label, color, picked) = match row {
            Row::Typed(item) => {
                let verb = if self.multiple { "Add" } else { "Use" };
                (format!("{verb} “{item}”"), Color::Accent, false)
            }
            Row::Item(item) => (
                item.clone(),
                Color::Default,
                values(&self.input, self.multiple, cx).contains(item),
            ),
            Row::Clear if self.multiple => ("Clear".to_string(), Color::Muted, false),
            Row::Clear => ("None".to_string(), Color::Muted, false),
        };
        Some(
            ListItem::new(index)
                .inset(true)
                .spacing(ListItemSpacing::Dense)
                .toggle_state(selected)
                .child(Label::new(label).color(color))
                .when(picked, |item| {
                    item.end_slot(
                        Icon::new(IconName::Check)
                            .size(IconSize::Small)
                            .color(Color::Accent),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_names() {
        assert_eq!(names("email, name  role"), vec!["email", "name", "role"]);
        assert!(names("  ").is_empty());
    }

    #[test]
    fn test_listed_items() {
        let items = vec!["email".to_string(), "name".to_string()];
        let picked = vec!["legacy".to_string(), "email".to_string()];
        assert_eq!(
            listed_items(&items, &picked, true),
            vec!["legacy", "email", "name"]
        );
        assert_eq!(listed_items(&items, &picked, false), vec!["email", "name"]);
    }
}
