//! Building blocks that give the Rails dialogs the look of the settings screen.

use std::rc::Rc;

use gpui::{AnyElement, App, Entity, FocusHandle, ScrollHandle, WeakEntity, Window};
use ui::{
    ContextMenu, Divider, DividerColor, DropdownMenu, DropdownStyle, IconPosition, Switch,
    ToggleState, prelude::*,
};
use ui_input::InputField;
use util::ResultExt as _;

/// A dialog's scrolling content. Each item is a direct child of the `Modal`'s
/// scroll area and tracks focus, so the item that holds focus can be scrolled
/// into view after Tab, the way Settings does.
pub(crate) struct ScrollingContent {
    scroll_handle: ScrollHandle,
    focus_handles: Vec<FocusHandle>,
    end_focus_handle: FocusHandle,
}

impl ScrollingContent {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            scroll_handle: ScrollHandle::new(),
            focus_handles: Vec::new(),
            end_focus_handle: cx.focus_handle(),
        }
    }

    pub(crate) fn scroll_handle(&self) -> ScrollHandle {
        self.scroll_handle.clone()
    }

    /// Tracked after the last item, so that `focus_prev` from it reaches the
    /// content's last tab stop.
    pub(crate) fn end_focus_handle(&self) -> &FocusHandle {
        &self.end_focus_handle
    }

    /// The items to give the `Modal`, padded like a `Section`.
    pub(crate) fn render(&mut self, items: Vec<AnyElement>, cx: &mut App) -> Vec<AnyElement> {
        while self.focus_handles.len() < items.len() {
            self.focus_handles.push(cx.focus_handle());
        }
        let last_index = items.len().saturating_sub(1);
        items
            .into_iter()
            .zip(&self.focus_handles)
            .enumerate()
            .map(|(index, (item, focus_handle))| {
                div()
                    .track_focus(focus_handle)
                    .w_full()
                    .px(DynamicSpacing::Base06.rems(cx) + DynamicSpacing::Base06.rems(cx))
                    .when(index == last_index, |this| this.pb_2())
                    .child(item)
                    .when(index == last_index, |this| {
                        this.child(div().track_focus(&self.end_focus_handle))
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// Scrolls the item that holds focus into view.
    pub(crate) fn reveal_focused(&self, window: &Window, cx: &App) {
        if let Some(index) = self
            .focus_handles
            .iter()
            .position(|focus_handle| focus_handle.contains_focused(window, cx))
        {
            self.scroll_handle.scroll_to_item(index);
        }
    }
}

/// The Rails API documentation, for the page at `page` such as
/// `classes/ActiveRecord/Enum.html`.
pub(crate) fn api_documentation_url(page: &str) -> String {
    format!("https://api.rubyonrails.org/{page}")
}

/// A footer button that opens `url` in the browser.
pub(crate) fn documentation_button(url: String) -> Button {
    Button::new("documentation", "Documentation")
        .style(ButtonStyle::Subtle)
        .on_click(move |_, _, cx| cx.open_url(&url))
}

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
        // With the gap between the modal's items, this spaces rows as `py_2` would.
        .py_1()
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

/// A heading followed by rows, with faint dividers between them, as separate
/// items of a [`ScrollingContent`].
pub(crate) fn group(
    title: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    cx: &App,
) -> Vec<AnyElement> {
    let row_count = rows.len();
    let mut items = vec![section_header(title, cx).into_any_element()];
    items.extend(rows.into_iter().enumerate().map(|(index, row)| {
        v_flex()
            .w_full()
            .child(row)
            .when(index + 1 < row_count, |this| {
                this.child(Divider::horizontal().color(DividerColor::BorderFaded))
            })
            .into_any_element()
    }));
    items
}

/// A text input at the width the dialogs' rows give their controls.
pub(crate) fn text_input(input: &Entity<InputField>) -> impl IntoElement {
    div().w(rems(20.)).child(input.clone())
}

/// A switch that stores its new value in `this` with `set`.
pub(crate) fn switch<T: 'static>(
    id: impl Into<ElementId>,
    value: bool,
    this: WeakEntity<T>,
    set: fn(&mut T, bool),
) -> Switch {
    Switch::new(id, value.into())
        .tab_index(0isize)
        .on_click(move |state, _, cx| {
            let value = *state == ToggleState::Selected;
            this.update(cx, |this, cx| {
                set(this, value);
                cx.notify();
            })
            .log_err();
        })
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
        .tab_index(0)
        .into_any_element()
}
