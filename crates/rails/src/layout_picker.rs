//! The picker of the view designer's inspector for the CSS properties that
//! place things, such as `justify-content`: each value drawn as a small
//! diagram of what it does, as design tools show them.

use std::rc::Rc;

use gpui::{DismissEvent, Div, EventEmitter, FocusHandle, Focusable, Hsla};
use ui::{Tooltip, prelude::*};

const TILE_WIDTH: Pixels = px(64.);
const DIAGRAM_WIDTH: Pixels = px(48.);
const DIAGRAM_HEIGHT: Pixels = px(30.);

/// Whether the picker draws the values of the CSS property `name`.
pub(crate) fn draws(name: &str) -> bool {
    matches!(
        name,
        "justify-content"
            | "align-content"
            | "align-items"
            | "align-self"
            | "justify-items"
            | "justify-self"
            | "place-items"
            | "flex-direction"
            | "flex-wrap"
            | "text-align"
    )
}

pub(crate) struct LayoutPicker {
    focus_handle: FocusHandle,
    property: String,
    options: &'static [&'static str],
    /// The value set, which is drawn as picked.
    current: String,
    on_pick: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

impl LayoutPicker {
    pub(crate) fn new(
        property: &str,
        options: &'static [&'static str],
        current: &str,
        on_pick: Rc<dyn Fn(String, &mut Window, &mut App)>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            property: property.to_string(),
            options,
            current: current.trim().to_string(),
            on_pick,
        }
    }

    fn pick(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        (self.on_pick)(value.to_string(), window, cx);
        cx.emit(DismissEvent);
    }

    fn tile(&self, index: usize, value: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let picked = self.current == value;
        v_flex()
            .id(("layout-picker-tile", index))
            .w(TILE_WIDTH)
            .p_1()
            .gap_0p5()
            .items_center()
            .rounded_sm()
            .border_1()
            .border_color(if picked {
                colors.border_focused
            } else {
                gpui::transparent_black()
            })
            .when(picked, |tile| tile.bg(colors.ghost_element_selected))
            .when(!picked, |tile| {
                tile.hover(|tile| tile.bg(colors.ghost_element_hover))
            })
            .cursor_pointer()
            .child(diagram(
                &self.property,
                value,
                colors.border,
                colors.text_accent,
            ))
            .child(
                Label::new(value)
                    .size(LabelSize::XSmall)
                    .color(if picked { Color::Default } else { Color::Muted })
                    .truncate(),
            )
            .tooltip(Tooltip::text(format!("{}: {value}", self.property)))
            .on_click(cx.listener(move |this, _, window, cx| this.pick(value, window, cx)))
            .into_any_element()
    }
}

impl Render for LayoutPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let tiles = self
            .options
            .iter()
            .enumerate()
            .map(|(index, value)| self.tile(index, value, cx))
            .collect::<Vec<_>>();
        v_flex()
            .key_context("LayoutPicker")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .w(TILE_WIDTH * 3. + px(24.))
            .p_2()
            .gap_1p5()
            .bg(colors.elevated_surface_background)
            .border_1()
            .border_color(colors.border)
            .rounded_md()
            .shadow_md()
            .child(
                Label::new(self.property.clone())
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .buffer_font(cx),
            )
            .child(h_flex().flex_wrap().gap_1().children(tiles))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
    }
}

impl Focusable for LayoutPicker {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for LayoutPicker {}

/// A small box showing what `value` of `property` does to three items.
fn diagram(property: &str, value: &str, border: Hsla, accent: Hsla) -> Div {
    let frame = div()
        .flex()
        .w(DIAGRAM_WIDTH)
        .h(DIAGRAM_HEIGHT)
        .p(px(3.))
        .rounded_sm()
        .border_1()
        .border_color(border);
    let item = |opacity: f32| div().flex_none().rounded_xs().bg(accent.opacity(opacity));
    match property {
        // Three items along a row, spread out along it.
        "justify-content" => {
            let stretched = value == "stretch";
            let items = (0..3).map(|_| {
                let item = item(0.8).h(px(12.));
                if stretched {
                    item.flex_1()
                } else {
                    item.w(px(7.))
                }
            });
            distribute(frame.flex_row().items_center().gap(px(2.)), value).children(items)
        }
        // Three lines of items stacked in a column, spread out down it.
        "align-content" => {
            let stretched = value == "stretch";
            let items = (0..3).map(|_| {
                let item = item(0.8).w_full();
                if stretched {
                    item.flex_1()
                } else {
                    item.h(px(4.))
                }
            });
            distribute(frame.flex_col().gap(px(2.)), value).children(items)
        }
        // Items of different heights in a row, lined up across it.
        "align-items" => {
            let items = [10., 18., 13.].map(|height| {
                let item = item(0.8).w(px(9.));
                if value == "stretch" {
                    item.h_full()
                } else {
                    item.h(px(height))
                }
            });
            align(frame.flex_row().justify_center().gap(px(3.)), value).children(items)
        }
        // The middle item lined up on its own; the others stay centered.
        "align-self" => {
            let middle = item(0.9).w(px(9.));
            let middle = match value {
                "stretch" | "auto" => middle.h_full(),
                "flex-start" | "start" | "baseline" => middle.h(px(10.)),
                "flex-end" | "end" => middle.h(px(10.)).mt_auto(),
                _ => middle.h(px(10.)).my_auto(),
            };
            frame
                .flex_row()
                .justify_center()
                .gap(px(3.))
                .child(item(0.35).w(px(9.)).h(px(10.)).my_auto())
                .child(middle)
                .child(item(0.35).w(px(9.)).h(px(10.)).my_auto())
        }
        // Items in a column of cells, each placed across its cell.
        "justify-items" | "justify-self" => {
            let items = (0..3).map(|index| {
                let item = item(if property == "justify-self" && index != 1 {
                    0.35
                } else {
                    0.8
                })
                .h(px(5.));
                if value == "stretch" || (property == "justify-self" && index != 1) {
                    item.w_full()
                } else {
                    item.w(px(16.))
                }
            });
            align(frame.flex_col().justify_center().gap(px(2.)), value).children(items)
        }
        // One item placed both ways in its cell.
        "place-items" => {
            let item = if value == "stretch" {
                item(0.8).size_full()
            } else {
                item(0.8).w(px(14.)).h(px(10.))
            };
            align(distribute(frame.flex_row(), value), value).child(item)
        }
        // Numbered by how dark they are, the first darkest.
        "flex-direction" => {
            let items = [0.9, 0.6, 0.3].map(|opacity| {
                if value.starts_with("column") {
                    item(opacity).w(px(20.)).h(px(5.))
                } else {
                    item(opacity).w(px(9.)).h(px(12.))
                }
            });
            let frame = frame.items_center().justify_center().gap(px(2.));
            match value {
                "row-reverse" => frame.flex_row_reverse(),
                "column" => frame.flex_col(),
                "column-reverse" => frame.flex_col_reverse(),
                _ => frame.flex_row(),
            }
            .children(items)
        }
        // Five items in a row too narrow for them.
        "flex-wrap" => {
            let items = (0..5).map(|index| {
                item(if index < 3 { 0.8 } else { 0.45 })
                    .w(px(10.))
                    .h(px(8.))
                    .flex_shrink(1.)
            });
            let frame = frame
                .flex_row()
                .content_start()
                .gap(px(2.))
                .overflow_hidden();
            match value {
                "wrap" => frame.flex_wrap(),
                "wrap-reverse" => frame.flex_wrap_reverse(),
                _ => frame.flex_nowrap(),
            }
            .children(items)
        }
        // Lines of text of different lengths.
        "text-align" => {
            let lines = [36., 26., 31.].map(|width| {
                let line = item(0.7).h(px(3.));
                if value == "justify" {
                    line.w_full()
                } else {
                    line.w(px(width))
                }
            });
            let frame = frame.flex_col().justify_center().gap(px(3.));
            match value {
                "center" => frame.items_center(),
                "right" | "end" => frame.items_end(),
                _ => frame.items_start(),
            }
            .children(lines)
        }
        _ => frame,
    }
}

/// `frame` spreading its items along its main axis as `value` says.
fn distribute(frame: Div, value: &str) -> Div {
    match value {
        "flex-end" | "end" | "right" => frame.justify_end(),
        "center" => frame.justify_center(),
        "space-between" => frame.justify_between(),
        "space-around" => frame.justify_around(),
        "space-evenly" => frame.justify_evenly(),
        _ => frame.justify_start(),
    }
}

/// `frame` lining its items up across its main axis as `value` says.
fn align(frame: Div, value: &str) -> Div {
    match value {
        "flex-end" | "end" => frame.items_end(),
        "center" => frame.items_center(),
        "baseline" => frame.items_baseline(),
        "stretch" => frame.items_stretch(),
        _ => frame.items_start(),
    }
}
