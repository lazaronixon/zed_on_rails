use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, Switch, ToggleState, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    command_preview, run_rails_command,
    settings_layout::{self, ScrollingContent},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoutesOptions {
    pub controller: String,
    pub search: String,
    pub expanded: bool,
    pub unused: bool,
}

impl RoutesOptions {
    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec!["routes".to_string()];
        let controller = self.controller.trim();
        if !controller.is_empty() {
            arguments.extend(["-c".to_string(), controller.to_string()]);
        }
        let search = self.search.trim();
        if !search.is_empty() {
            arguments.extend(["-g".to_string(), search.to_string()]);
        }
        if self.expanded {
            arguments.push("--expanded".to_string());
        }
        if self.unused {
            arguments.push("--unused".to_string());
        }
        arguments
    }
}

pub(crate) struct RoutesDialog {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    controller_input: Entity<InputField>,
    search_input: Entity<InputField>,
    expanded: bool,
    unused: bool,
    _subscriptions: Vec<Subscription>,
}

impl RoutesDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let controller_input = cx.new(|cx| InputField::new(window, cx, "admin/users").tab_index(0));
        let search_input = cx.new(|cx| InputField::new(window, cx, "users#edit").tab_index(0));
        let subscriptions =
            settings_layout::redraw_on_edit([&controller_input, &search_input], window, cx);
        Self {
            _subscriptions: subscriptions,
            workspace,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            controller_input,
            search_input,
            expanded: false,
            unused: false,
        }
    }

    fn options(&self, cx: &App) -> RoutesOptions {
        RoutesOptions {
            controller: self.controller_input.read(cx).text(cx),
            search: self.search_input.read(cx).text(cx),
            expanded: self.expanded,
            unused: self.unused,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = self.options(cx).arguments();
        cx.emit(DismissEvent);
        self.workspace
            .update(cx, |workspace, cx| {
                run_rails_command(workspace, arguments, window, cx)
            })
            .log_err();
    }

    fn render_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let input = |input: &Entity<InputField>| div().w(rems(20.)).child(input.clone());
        let rows = vec![
            settings_layout::row(
                "Controller",
                Some("Only the routes this controller handles.".into()),
                input(&self.controller_input),
            ),
            settings_layout::row(
                "Search",
                Some("Routes whose name, path or controller#action match.".into()),
                input(&self.search_input),
            ),
            settings_layout::row(
                "Expanded",
                Some("Show one block per route instead of a table.".into()),
                Switch::new("expanded", self.expanded.into())
                    .tab_index(0isize)
                    .on_click(move |state, _, cx| {
                        let expanded = *state == ToggleState::Selected;
                        this.update(cx, |this, cx| {
                            this.expanded = expanded;
                            cx.notify();
                        })
                        .log_err();
                    }),
            ),
            settings_layout::row(
                "Unused",
                Some("Only the routes that point to no controller action.".into()),
                settings_layout::switch("unused", self.unused, cx.weak_entity(), |this, unused| {
                    this.unused = unused
                }),
            ),
        ];
        settings_layout::group("Filters", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for RoutesDialog {}

impl ModalView for RoutesDialog {}

impl Focusable for RoutesDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.controller_input.read(cx).focus_handle(cx)
    }
}

impl Render for RoutesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.render_section(cx);
        let items = settings_layout::with_command_preview(
            items,
            Ok::<_, SharedString>(command_preview("bin/rails", &self.options(cx).arguments())),
            cx,
        );
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsRoutesDialog")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                window.focus_next(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.focus_handle.focus(window, cx);
                    window.focus_next(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                window.focus_prev(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.content.end_focus_handle().focus(window, cx);
                    window.focus_prev(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .elevation_3(cx)
            .w(rems(40.))
            .max_h(rems(44.))
            .child(
                Modal::new("rails-routes", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Routes")
                            .description("Leave the filters empty to list every route.")
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new().end_slot(
                            Button::new("run", "Run")
                                .style(ButtonStyle::Subtle)
                                .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_arguments() {
        assert_eq!(RoutesOptions::default().arguments(), ["routes"]);
        let options = RoutesOptions {
            controller: " admin/users ".to_string(),
            search: "edit".to_string(),
            expanded: true,
            unused: true,
        };
        assert_eq!(
            options.arguments(),
            [
                "routes",
                "-c",
                "admin/users",
                "-g",
                "edit",
                "--expanded",
                "--unused"
            ]
        );
    }
}
