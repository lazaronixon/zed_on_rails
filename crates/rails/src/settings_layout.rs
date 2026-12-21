//! Building blocks that give the Rails dialogs the look of the settings screen.

use std::rc::Rc;

use gpui::{AnyElement, App, DismissEvent, Entity, EventEmitter, WeakEntity, Window};
use ui::{
    ContextMenu, Divider, DividerColor, DropdownMenu, DropdownStyle, IconPosition, Switch,
    ToggleState, prelude::*,
};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::Workspace;

use crate::run_rails_command;

/// The buttons at the end of a generator dialog's footer: Help, which closes
/// the dialog and shows the generator's `--help` in a terminal, then the
/// dialog's own Generate button.
pub(crate) fn generator_footer_buttons<T: EventEmitter<DismissEvent>>(
    generator: impl Into<String>,
    workspace: WeakEntity<Workspace>,
    generate_button: Button,
    cx: &mut Context<T>,
) -> impl IntoElement {
    let generator = generator.into();
    h_flex()
        .gap_1()
        .child(
            Button::new("generator-help", "Help")
                .style(ButtonStyle::Subtle)
                .on_click(cx.listener(move |_, _, window, cx| {
                    let arguments = vec![
                        "generate".to_string(),
                        generator.clone(),
                        "--help".to_string(),
                    ];
                    cx.emit(DismissEvent);
                    workspace
                        .update(cx, |workspace, cx| {
                            run_rails_command(workspace, arguments, window, cx)
                        })
                        .log_err();
                })),
        )
        .child(generate_button.style(ButtonStyle::Subtle))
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

/// A text input at the width the dialogs' rows give their controls.
pub(crate) fn text_input(input: &Entity<InputField>) -> impl IntoElement {
    div().w(rems(14.)).child(input.clone())
}

/// A switch that stores its new value in `this` with `set`.
pub(crate) fn switch<T: 'static>(
    id: impl Into<ElementId>,
    value: bool,
    this: WeakEntity<T>,
    set: fn(&mut T, bool),
) -> Switch {
    Switch::new(id, value.into()).on_click(move |state, _, cx| {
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
        .into_any_element()
}
