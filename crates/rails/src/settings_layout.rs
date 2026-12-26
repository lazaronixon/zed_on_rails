//! Building blocks that give the Rails dialogs the look of the settings screen.

use std::{cell::RefCell, rc::Rc};

use gpui::{AnyElement, App, Entity, FocusHandle, ScrollHandle, Subscription, WeakEntity, Window};
use ui::{
    ContextMenu, Divider, DividerColor, DropdownMenu, DropdownStyle, IconPosition, Switch,
    ToggleState, prelude::*,
};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;

/// Redraws the dialog as any of `inputs` is typed in, so its preview and its
/// Run button follow what's typed.
pub(crate) fn redraw_on_edit<'a, T: 'static>(
    inputs: impl IntoIterator<Item = &'a Entity<InputField>>,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Vec<Subscription> {
    inputs
        .into_iter()
        .map(|input| {
            let this = cx.weak_entity();
            let editor = input.read(cx).editor().clone();
            editor.subscribe(
                Box::new(move |event, _, cx| {
                    if event == ErasedEditorEvent::BufferEdited {
                        this.update(cx, |_, cx| cx.notify()).log_err();
                    }
                }),
                window,
                cx,
            )
        })
        .collect()
}

/// Like [`redraw_on_edit`], and also calls `on_edit`, such as to start
/// showing why the dialog can't run yet once the user has typed.
pub(crate) fn on_edit<'a, T: 'static>(
    inputs: impl IntoIterator<Item = &'a Entity<InputField>>,
    on_edit: fn(&mut T),
    window: &mut Window,
    cx: &mut Context<T>,
) -> Vec<Subscription> {
    inputs
        .into_iter()
        .map(|input| {
            let this = cx.weak_entity();
            let editor = input.read(cx).editor().clone();
            editor.subscribe(
                Box::new(move |event, _, cx| {
                    if event == ErasedEditorEvent::BufferEdited {
                        this.update(cx, |this, cx| {
                            on_edit(this);
                            cx.notify();
                        })
                        .log_err();
                    }
                }),
                window,
                cx,
            )
        })
        .collect()
}

/// The command the dialog will run, or why it can't run yet, as its last
/// group.
pub(crate) fn with_command_preview(
    items: Vec<AnyElement>,
    command: Result<String, impl Into<SharedString>>,
    cx: &App,
) -> Vec<AnyElement> {
    with_preview("Command", items, command, cx)
}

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

    /// Moves focus to the next tab stop of the dialog `container` tracks, or
    /// the previous one when `forward` is false, in the window's tab order,
    /// going round to the dialog's first (or last) one, and scrolls it into
    /// view.
    pub(crate) fn move_focus(
        &self,
        container: &FocusHandle,
        forward: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        // The window's tab order also holds the stops behind the dialog, so
        // focus moves on past them until it is back inside it.
        const MAX_TAB_STOPS: usize = 512;
        for _ in 0..MAX_TAB_STOPS {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
            if container.contains_focused(window, cx) {
                break;
            }
        }
        self.reveal_focused(window, cx);
    }
}

/// The width of every Rails dialog.
pub(crate) fn dialog_width() -> Rems {
    rems(44.)
}

/// The footer's message for why the dialog can't run yet.
pub(crate) fn error_label(error: impl Into<SharedString>) -> Label {
    Label::new(error).size(LabelSize::Small).color(Color::Error)
}

/// The Rails Guides page at `page`, such as `command_line.html#bin-rails-generate`.
pub(crate) fn guide_url(page: &str) -> String {
    format!("https://guides.rubyonrails.org/{page}")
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

/// `items` followed by a Preview section with the code a dialog would
/// insert, or why it can't yet.
pub(crate) fn with_code_preview(
    items: Vec<AnyElement>,
    code: Result<String, impl Into<SharedString>>,
    cx: &App,
) -> Vec<AnyElement> {
    with_preview("Preview", items, code, cx)
}

fn with_preview(
    title: &'static str,
    mut items: Vec<AnyElement>,
    code: Result<String, impl Into<SharedString>>,
    cx: &App,
) -> Vec<AnyElement> {
    let content = match code {
        Ok(code) => Label::new(code)
            .size(LabelSize::Small)
            .buffer_font(cx)
            .into_any_element(),
        Err(error) => Label::new(error)
            .size(LabelSize::Small)
            .color(Color::Muted)
            .into_any_element(),
    };
    items.extend(group(
        title,
        vec![
            div()
                .w_full()
                .my_1()
                .p_2()
                .rounded_sm()
                .bg(cx.theme().colors().editor_background)
                .border_1()
                .border_color(cx.theme().colors().border_variant)
                .child(content)
                .into_any_element(),
        ],
        cx,
    ));
    items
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

/// An outlined dropdown for picking any number of `items`, which stays open
/// while they're checked and unchecked. Its button shows the items picked,
/// or `empty_label` when there are none.
pub(crate) fn multi_select(
    id: &str,
    items: Vec<SharedString>,
    picked: &[SharedString],
    empty_label: &'static str,
    on_toggle: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    const SHOWN: usize = 3;
    let summary: SharedString = match picked.len() {
        0 => empty_label.into(),
        count if count <= SHOWN => picked.join(", ").into(),
        count => format!("{} +{}", picked[..SHOWN].join(", "), count - SHOWN).into(),
    };
    // Keyed by the items, not the picks, so the open menu survives each pick
    // and is only replaced when the items it offers change.
    let menu_key = SharedString::from(format!("{id}-menu-{}", items.join(",")));
    // The menu keeps its own copy of the picks: it's first built while the
    // dialog that owns them is rendering, when the dialog can't be read.
    let checked = Rc::new(RefCell::new(picked.to_vec()));
    let menu = window.use_keyed_state(menu_key, cx, move |window, cx| {
        ContextMenu::build_persistent(window, cx, move |mut menu, _, _| {
            for item in &items {
                let on_toggle = on_toggle.clone();
                let checked_items = checked.clone();
                let toggled_item = item.clone();
                menu = menu.toggleable_entry(
                    item.clone(),
                    checked.borrow().contains(item),
                    IconPosition::End,
                    None,
                    move |window, cx| {
                        {
                            let mut checked_items = checked_items.borrow_mut();
                            match checked_items.iter().position(|item| *item == toggled_item) {
                                Some(position) => {
                                    checked_items.remove(position);
                                }
                                None => checked_items.push(toggled_item.clone()),
                            }
                        }
                        on_toggle(toggled_item.clone(), window, cx)
                    },
                );
            }
            menu
        })
    });
    DropdownMenu::new(
        SharedString::from(id.to_string()),
        summary,
        menu.read(cx).clone(),
    )
    .trigger_size(ButtonSize::Medium)
    .style(DropdownStyle::Outlined)
    .attach(gpui::Anchor::BottomRight)
    .tab_index(0)
    .into_any_element()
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
