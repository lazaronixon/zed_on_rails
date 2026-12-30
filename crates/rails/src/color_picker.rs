//! The color picker of the view designer's inspector: a saturation and
//! brightness square, hue and opacity bars, the colors the page's
//! stylesheets name, Tailwind's color palette, and a field to type any
//! CSS color in.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, DismissEvent, DispatchPhase, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas, hsla,
    linear_color_stop, linear_gradient,
};
use ui::{Tooltip, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;

use crate::css;

/// The shades of each of Tailwind's colors, lightest first.
const TAILWIND_SHADES: [&str; 11] = [
    "50", "100", "200", "300", "400", "500", "600", "700", "800", "900", "950",
];

/// Tailwind CSS 3's default color palette, each color's shades in the order
/// of [`TAILWIND_SHADES`].
const TAILWIND_COLORS: &[(&str, [&str; 11])] = &[
    (
        "slate",
        [
            "#f8fafc", "#f1f5f9", "#e2e8f0", "#cbd5e1", "#94a3b8", "#64748b", "#475569", "#334155",
            "#1e293b", "#0f172a", "#020617",
        ],
    ),
    (
        "gray",
        [
            "#f9fafb", "#f3f4f6", "#e5e7eb", "#d1d5db", "#9ca3af", "#6b7280", "#4b5563", "#374151",
            "#1f2937", "#111827", "#030712",
        ],
    ),
    (
        "zinc",
        [
            "#fafafa", "#f4f4f5", "#e4e4e7", "#d4d4d8", "#a1a1aa", "#71717a", "#52525b", "#3f3f46",
            "#27272a", "#18181b", "#09090b",
        ],
    ),
    (
        "neutral",
        [
            "#fafafa", "#f5f5f5", "#e5e5e5", "#d4d4d4", "#a3a3a3", "#737373", "#525252", "#404040",
            "#262626", "#171717", "#0a0a0a",
        ],
    ),
    (
        "stone",
        [
            "#fafaf9", "#f5f5f4", "#e7e5e4", "#d6d3d1", "#a8a29e", "#78716c", "#57534e", "#44403c",
            "#292524", "#1c1917", "#0c0a09",
        ],
    ),
    (
        "red",
        [
            "#fef2f2", "#fee2e2", "#fecaca", "#fca5a5", "#f87171", "#ef4444", "#dc2626", "#b91c1c",
            "#991b1b", "#7f1d1d", "#450a0a",
        ],
    ),
    (
        "orange",
        [
            "#fff7ed", "#ffedd5", "#fed7aa", "#fdba74", "#fb923c", "#f97316", "#ea580c", "#c2410c",
            "#9a3412", "#7c2d12", "#431407",
        ],
    ),
    (
        "amber",
        [
            "#fffbeb", "#fef3c7", "#fde68a", "#fcd34d", "#fbbf24", "#f59e0b", "#d97706", "#b45309",
            "#92400e", "#78350f", "#451a03",
        ],
    ),
    (
        "yellow",
        [
            "#fefce8", "#fef9c3", "#fef08a", "#fde047", "#facc15", "#eab308", "#ca8a04", "#a16207",
            "#854d0e", "#713f12", "#422006",
        ],
    ),
    (
        "lime",
        [
            "#f7fee7", "#ecfccb", "#d9f99d", "#bef264", "#a3e635", "#84cc16", "#65a30d", "#4d7c0f",
            "#3f6212", "#365314", "#1a2e05",
        ],
    ),
    (
        "green",
        [
            "#f0fdf4", "#dcfce7", "#bbf7d0", "#86efac", "#4ade80", "#22c55e", "#16a34a", "#15803d",
            "#166534", "#14532d", "#052e16",
        ],
    ),
    (
        "emerald",
        [
            "#ecfdf5", "#d1fae5", "#a7f3d0", "#6ee7b7", "#34d399", "#10b981", "#059669", "#047857",
            "#065f46", "#064e3b", "#022c22",
        ],
    ),
    (
        "teal",
        [
            "#f0fdfa", "#ccfbf1", "#99f6e4", "#5eead4", "#2dd4bf", "#14b8a6", "#0d9488", "#0f766e",
            "#115e59", "#134e4a", "#042f2e",
        ],
    ),
    (
        "cyan",
        [
            "#ecfeff", "#cffafe", "#a5f3fc", "#67e8f9", "#22d3ee", "#06b6d4", "#0891b2", "#0e7490",
            "#155e75", "#164e63", "#083344",
        ],
    ),
    (
        "sky",
        [
            "#f0f9ff", "#e0f2fe", "#bae6fd", "#7dd3fc", "#38bdf8", "#0ea5e9", "#0284c7", "#0369a1",
            "#075985", "#0c4a6e", "#082f49",
        ],
    ),
    (
        "blue",
        [
            "#eff6ff", "#dbeafe", "#bfdbfe", "#93c5fd", "#60a5fa", "#3b82f6", "#2563eb", "#1d4ed8",
            "#1e40af", "#1e3a8a", "#172554",
        ],
    ),
    (
        "indigo",
        [
            "#eef2ff", "#e0e7ff", "#c7d2fe", "#a5b4fc", "#818cf8", "#6366f1", "#4f46e5", "#4338ca",
            "#3730a3", "#312e81", "#1e1b4b",
        ],
    ),
    (
        "violet",
        [
            "#f5f3ff", "#ede9fe", "#ddd6fe", "#c4b5fd", "#a78bfa", "#8b5cf6", "#7c3aed", "#6d28d9",
            "#5b21b6", "#4c1d95", "#2e1065",
        ],
    ),
    (
        "purple",
        [
            "#faf5ff", "#f3e8ff", "#e9d5ff", "#d8b4fe", "#c084fc", "#a855f7", "#9333ea", "#7e22ce",
            "#6b21a8", "#581c87", "#3b0764",
        ],
    ),
    (
        "fuchsia",
        [
            "#fdf4ff", "#fae8ff", "#f5d0fe", "#f0abfc", "#e879f9", "#d946ef", "#c026d3", "#a21caf",
            "#86198f", "#701a75", "#4a044e",
        ],
    ),
    (
        "pink",
        [
            "#fdf2f8", "#fce7f3", "#fbcfe8", "#f9a8d4", "#f472b6", "#ec4899", "#db2777", "#be185d",
            "#9d174d", "#831843", "#500724",
        ],
    ),
    (
        "rose",
        [
            "#fff1f2", "#ffe4e6", "#fecdd3", "#fda4af", "#fb7185", "#f43f5e", "#e11d48", "#be123c",
            "#9f1239", "#881337", "#4c0519",
        ],
    ),
];

/// Tailwind's colors outside the palette's shades.
const TAILWIND_BASE_COLORS: &[(&str, &str)] = &[
    ("black", "#000000"),
    ("white", "#ffffff"),
    ("transparent", "transparent"),
];

const SWATCH_SIZE: Pixels = px(18.);
/// The palette's swatches are smaller, so a color's eleven shades fit a row.
const SHADE_SIZE: Pixels = px(16.);
const MARKER_SIZE: Pixels = px(12.);

/// The part of the picker being dragged in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dragging {
    Square,
    Hue,
    Opacity,
}

pub(crate) struct ColorPicker {
    focus_handle: FocusHandle,
    /// The color, as hue, saturation, brightness and opacity, each 0 to 1.
    hue: f32,
    saturation: f32,
    brightness: f32,
    opacity: f32,
    field: Entity<InputField>,
    /// The custom properties the page's stylesheets set to a color, which
    /// are written as `var(--name)`.
    page_colors: Vec<(String, Hsla)>,
    /// Writes the value picked, or takes the property out when it's empty.
    on_pick: Rc<dyn Fn(String, &mut Window, &mut App)>,
    square: Rc<Cell<Bounds<Pixels>>>,
    hue_bar: Rc<Cell<Bounds<Pixels>>>,
    opacity_bar: Rc<Cell<Bounds<Pixels>>>,
    dragging: Option<Dragging>,
}

impl ColorPicker {
    pub(crate) fn new(
        value: &str,
        color: Option<Hsla>,
        page_colors: Vec<(String, Hsla)>,
        on_pick: Rc<dyn Fn(String, &mut Window, &mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| InputField::new(window, cx, "#rrggbb, rgb(), a name…").compact());
        field.update(cx, |field, cx| field.set_text(value, window, cx));
        let mut picker = Self {
            focus_handle: cx.focus_handle(),
            hue: 0.,
            saturation: 0.,
            brightness: 0.,
            opacity: 1.,
            field,
            page_colors,
            on_pick,
            square: Rc::default(),
            hue_bar: Rc::default(),
            opacity_bar: Rc::default(),
            dragging: None,
        };
        if let Some(color) = color {
            picker.set_color(color);
        }
        picker
    }

    fn set_color(&mut self, color: Hsla) {
        let (saturation, brightness) = hsl_to_hsv(color.s, color.l);
        // A gray has no hue of its own: the bar keeps the one it had.
        if color.s > 0. {
            self.hue = color.h;
        }
        self.saturation = saturation;
        self.brightness = brightness;
        self.opacity = color.a;
    }

    fn color(&self) -> Hsla {
        let (saturation, lightness) = hsv_to_hsl(self.saturation, self.brightness);
        hsla(self.hue, saturation, lightness, self.opacity)
    }

    fn pick(&self, value: String, window: &mut Window, cx: &mut App) {
        (self.on_pick)(value, window, cx);
    }

    fn start_drag(
        &mut self,
        dragging: Dragging,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dragging = Some(dragging);
        self.drag_to(position, window, cx);
    }

    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dragging) = self.dragging else {
            return;
        };
        let bounds = match dragging {
            Dragging::Square => self.square.get(),
            Dragging::Hue => self.hue_bar.get(),
            Dragging::Opacity => self.opacity_bar.get(),
        };
        let fraction = |offset: Pixels, length: Pixels| {
            if length > px(0.) {
                (offset / length).clamp(0., 1.)
            } else {
                0.
            }
        };
        let x = fraction(position.x - bounds.left(), bounds.size.width);
        let y = fraction(position.y - bounds.top(), bounds.size.height);
        match dragging {
            Dragging::Square => {
                self.saturation = x;
                self.brightness = 1. - y;
            }
            // The last stop of the bar is red again, as its first is.
            Dragging::Hue => self.hue = x.min(0.9999),
            Dragging::Opacity => self.opacity = x,
        }
        let text = hex(self.color());
        self.field
            .update(cx, |field, cx| field.set_text(&text, window, cx));
        cx.notify();
    }

    fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dragging.take().is_some() {
            self.pick(hex(self.color()), window, cx);
            cx.notify();
        }
    }

    fn pick_swatch(
        &mut self,
        value: String,
        color: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_color(color);
        self.pick(value, window, cx);
        cx.emit(DismissEvent);
    }

    /// Writes what was typed in the field, when it's a color.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text(cx).trim().to_string();
        if text.is_empty() {
            self.pick(String::new(), window, cx);
            cx.emit(DismissEvent);
            return;
        }
        let Some(color) = css::parse_color(&text) else {
            return;
        };
        self.set_color(color);
        self.pick(text, window, cx);
        cx.emit(DismissEvent);
    }

    /// An element as large as its parent that keeps the parent's bounds in
    /// `bounds`, which a drag in it is measured against.
    fn measure(bounds: &Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
        let bounds = bounds.clone();
        canvas(move |measured, _, _| bounds.set(measured), |_, _, _, _| {})
            .absolute()
            .size_full()
    }

    fn render_square(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("color-picker-square")
            .relative()
            .w_full()
            .h(px(132.))
            .rounded_sm()
            .bg(linear_gradient(
                90.,
                linear_color_stop(gpui::white(), 0.),
                linear_color_stop(hsla(self.hue, 1., 0.5, 1.), 1.),
            ))
            .child(
                div()
                    .absolute()
                    .size_full()
                    .rounded_sm()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(gpui::transparent_black(), 0.),
                        linear_color_stop(gpui::black(), 1.),
                    )),
            )
            .child(Self::measure(&self.square))
            .child(
                div()
                    .absolute()
                    .left(relative(self.saturation))
                    .top(relative(1. - self.brightness))
                    .ml(-MARKER_SIZE / 2.)
                    .mt(-MARKER_SIZE / 2.)
                    .size(MARKER_SIZE)
                    .rounded_full()
                    .border_2()
                    .border_color(gpui::white())
                    .shadow_sm(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.start_drag(Dragging::Square, event.position, window, cx)
                }),
            )
    }

    /// A thin bar picked along, with its thumb at `fraction` of its width.
    fn bar(
        id: &'static str,
        background: impl IntoElement,
        bounds: &Rc<Cell<Bounds<Pixels>>>,
        fraction: f32,
        dragging: Dragging,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(10.))
            .child(background)
            .child(Self::measure(bounds))
            .child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .left(relative(fraction))
                    .ml(px(-3.))
                    .w(px(6.))
                    .h(px(14.))
                    .rounded_sm()
                    .border_2()
                    .border_color(gpui::white())
                    .shadow_sm(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.start_drag(dragging, event.position, window, cx)
                }),
            )
    }

    fn render_hue_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // A gradient has two stops, so the hues go around in six of them.
        let segments = (0..6).map(|segment| {
            let from = segment as f32 / 6.;
            let to = (segment + 1) as f32 / 6.;
            div().flex_1().h_full().bg(linear_gradient(
                90.,
                linear_color_stop(hsla(from, 1., 0.5, 1.), 0.),
                linear_color_stop(hsla(to % 1., 1., 0.5, 1.), 1.),
            ))
        });
        Self::bar(
            "color-picker-hue",
            h_flex()
                .size_full()
                .rounded_sm()
                .overflow_hidden()
                .children(segments),
            &self.hue_bar,
            self.hue,
            Dragging::Hue,
            cx,
        )
    }

    fn render_opacity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let color = self.color();
        let border = cx.theme().colors().border;
        Self::bar(
            "color-picker-opacity",
            div()
                .size_full()
                .rounded_sm()
                .border_1()
                .border_color(border)
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(Hsla { a: 0., ..color }, 0.),
                    linear_color_stop(Hsla { a: 1., ..color }, 1.),
                )),
            &self.opacity_bar,
            self.opacity,
            Dragging::Opacity,
            cx,
        )
    }

    fn swatch(
        &self,
        id: impl Into<ElementId>,
        color: Hsla,
        value: String,
        tooltip: String,
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id.into())
            .flex_none()
            .size(size)
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().colors().border)
            .bg(color)
            .cursor_pointer()
            .hover(|swatch| swatch.border_color(cx.theme().colors().border_focused))
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick_swatch(value.clone(), color, window, cx)
            }))
            .into_any_element()
    }

    fn section(title: &'static str) -> impl IntoElement {
        Label::new(title)
            .size(LabelSize::XSmall)
            .color(Color::Muted)
    }
}

impl Render for ColorPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let page_swatches = self
            .page_colors
            .iter()
            .enumerate()
            .map(|(index, (name, color))| {
                self.swatch(
                    ("color-picker-page", index),
                    *color,
                    format!("var({name})"),
                    name.clone(),
                    SWATCH_SIZE,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let base_swatches = TAILWIND_BASE_COLORS
            .iter()
            .enumerate()
            .filter_map(|(index, (name, value))| {
                let color = css::parse_color(value)?;
                Some(self.swatch(
                    ("color-picker-base", index),
                    color,
                    value.to_string(),
                    format!("{name}  {value}"),
                    SWATCH_SIZE,
                    cx,
                ))
            })
            .collect::<Vec<_>>();
        let mut shade_rows = Vec::new();
        for (color_index, (name, shades)) in TAILWIND_COLORS.iter().enumerate() {
            let swatches = shades
                .iter()
                .zip(TAILWIND_SHADES)
                .enumerate()
                .filter_map(|(shade_index, (value, shade))| {
                    let color = css::parse_color(value)?;
                    Some(self.swatch(
                        (
                            SharedString::from(format!("color-picker-{name}")),
                            shade_index,
                        ),
                        color,
                        value.to_string(),
                        format!("{name}-{shade}  {value}"),
                        SHADE_SIZE,
                        cx,
                    ))
                })
                .collect::<Vec<_>>();
            shade_rows.push(
                h_flex()
                    .id(("color-picker-row", color_index))
                    .gap_0p5()
                    .children(swatches),
            );
        }
        let picker = cx.weak_entity();
        let dragging = self.dragging.is_some();
        v_flex()
            .key_context("ColorPicker")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .w(px(236.))
            .p_2()
            .gap_2()
            .bg(colors.elevated_surface_background)
            .border_1()
            .border_color(colors.border)
            .rounded_md()
            .shadow_md()
            // A drag goes on when the pointer leaves the picker, as a
            // slider's does, until the button is let go.
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        if !dragging {
                            return;
                        }
                        window.on_mouse_event({
                            let picker = picker.clone();
                            move |event: &MouseMoveEvent, phase, window, cx| {
                                if phase == DispatchPhase::Bubble {
                                    picker
                                        .update(cx, |this, cx| {
                                            this.drag_to(event.position, window, cx)
                                        })
                                        .log_err();
                                }
                            }
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                picker
                                    .update(cx, |this, cx| this.end_drag(window, cx))
                                    .log_err();
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .child(self.render_square(cx))
            .child(self.render_hue_bar(cx))
            .child(self.render_opacity_bar(cx))
            .child(
                h_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_none()
                            .size(px(22.))
                            .rounded_sm()
                            .border_1()
                            .border_color(colors.border)
                            .bg(self.color()),
                    )
                    .child(div().flex_1().min_w_0().child(self.field.clone()))
                    .child(
                        IconButton::new("color-picker-clear", IconName::Close)
                            .icon_size(IconSize::XSmall)
                            .icon_color(Color::Muted)
                            .tooltip(Tooltip::text("Clear Color"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick(String::new(), window, cx);
                                cx.emit(DismissEvent);
                            })),
                    ),
            )
            .when(!page_swatches.is_empty(), |picker| {
                picker
                    .child(Self::section("Page Colors"))
                    .child(h_flex().flex_wrap().gap_1().children(page_swatches))
            })
            .child(Self::section("Tailwind Colors"))
            .child(h_flex().flex_wrap().gap_1().children(base_swatches))
            .child(
                v_flex()
                    .id("color-picker-tailwind")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(shade_rows),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.dragging.is_none() {
                    cx.emit(DismissEvent);
                }
            }))
    }
}

impl Focusable for ColorPicker {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for ColorPicker {}

/// A color as `#rrggbb`, or `#rrggbbaa` when it's see-through.
pub(crate) fn hex(color: Hsla) -> String {
    let rgba = color.to_rgb();
    let byte = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u8;
    let mut hex = format!(
        "#{:02x}{:02x}{:02x}",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b)
    );
    if rgba.a < 1. {
        hex.push_str(&format!("{:02x}", byte(rgba.a)));
    }
    hex
}

/// HSL's saturation and lightness as HSV's saturation and brightness.
fn hsl_to_hsv(saturation: f32, lightness: f32) -> (f32, f32) {
    let brightness = lightness + saturation * lightness.min(1. - lightness);
    let saturation = if brightness <= 0. {
        0.
    } else {
        2. * (1. - lightness / brightness)
    };
    (saturation, brightness)
}

/// HSV's saturation and brightness as HSL's saturation and lightness.
fn hsv_to_hsl(saturation: f32, brightness: f32) -> (f32, f32) {
    let lightness = brightness * (1. - saturation / 2.);
    let saturation = if lightness <= 0. || lightness >= 1. {
        0.
    } else {
        (brightness - lightness) / lightness.min(1. - lightness)
    };
    (saturation, lightness)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hex_and_conversions() {
        assert_eq!(hex(gpui::white()), "#ffffff");
        assert_eq!(hex(hsla(0., 1., 0.5, 1.)), "#ff0000");
        assert_eq!(hex(hsla(0., 0., 0., 0.5)), "#00000080");
        let (saturation, brightness) = hsl_to_hsv(1., 0.5);
        assert!((saturation - 1.).abs() < 1e-5 && (brightness - 1.).abs() < 1e-5);
        let (saturation, lightness) = hsv_to_hsl(saturation, brightness);
        assert!((saturation - 1.).abs() < 1e-5 && (lightness - 0.5).abs() < 1e-5);
    }
}
