//! Building blocks that give the Rails dialogs the look of the settings screen.

use std::rc::Rc;

use gpui::{AnyElement, App, Window};
use ui::{
    ContextMenu, Divider, DividerColor, DropdownMenu, DropdownStyle, IconPosition, prelude::*,
};

/// A small muted heading over a faint divider.
pub(crate) fn section_header(title: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap_1p5()
        .pt_2()
        .child(
            Label::new(title)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .buffer_font(cx),
        )
        .child(Divider::horizontal().color(DividerColor::BorderFaded))
}

/// A row with a title, an optional muted description below it, and a control on the right.
pub(crate) fn row(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    control: impl IntoElement,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .py_2()
        .gap_4()
        .justify_between()
        .child(
            v_flex()
                .min_w_0()
                .flex_1()
                .child(Label::new(title))
                .when_some(description, |this, description| {
                    this.child(
                        Label::new(description)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// A heading followed by rows, with faint dividers between them.
pub(crate) fn group(
    title: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    let row_count = rows.len();
    v_flex()
        .w_full()
        .child(section_header(title, cx))
        .children(rows.into_iter().enumerate().map(move |(index, row)| {
            v_flex()
                .w_full()
                .child(row)
                .when(index + 1 < row_count, |this| {
                    this.child(Divider::horizontal().color(DividerColor::BorderFaded))
                })
        }))
}

/// One entry of a [`dropdown`].
pub(crate) struct DropdownEntry {
    pub label: SharedString,
    pub on_select: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// An outlined dropdown like the settings screen's, with a check next to the selected entry.
pub(crate) fn dropdown(
    id: &str,
    selected_label: impl Into<SharedString>,
    entries: Vec<DropdownEntry>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let selected_label = selected_label.into();
    // Keyed by the selection so the menu is rebuilt with the new check mark after a change.
    let menu_key = SharedString::from(format!("{id}-menu-{selected_label}"));
    let menu = window.use_keyed_state(menu_key, cx, {
        let selected_label = selected_label.clone();
        move |window, cx| {
            ContextMenu::new(window, cx, move |mut menu, _, _| {
                for entry in &entries {
                    let on_select = entry.on_select.clone();
                    menu = menu.toggleable_entry(
                        entry.label.clone(),
                        entry.label == selected_label,
                        IconPosition::End,
                        None,
                        move |window, cx| on_select(window, cx),
                    );
                }
                menu
            })
        }
    });
    DropdownMenu::new(SharedString::from(id.to_string()), selected_label, menu)
        .trigger_size(ButtonSize::Medium)
        .style(DropdownStyle::Outlined)
        .attach(gpui::Anchor::BottomRight)
        .into_any_element()
}
