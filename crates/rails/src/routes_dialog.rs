use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, WeakEntity,
    Window,
};
use ui::{KeyBinding, Modal, ModalFooter, ModalHeader, Section, Switch, ToggleState, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{run_rails_command, settings_layout};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoutesOptions {
    pub controller: String,
    pub search: String,
    pub expanded: bool,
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
        arguments
    }
}

pub(crate) struct RoutesDialog {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    controller_input: Entity<InputField>,
    search_input: Entity<InputField>,
    expanded: bool,
}

impl RoutesDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let controller_input = cx.new(|cx| InputField::new(window, cx, "admin/users"));
        let search_input = cx.new(|cx| InputField::new(window, cx, "users#edit"));
        Self {
            workspace,
            focus_handle: cx.focus_handle(),
            controller_input,
            search_input,
            expanded: false,
        }
    }

    fn options(&self, cx: &App) -> RoutesOptions {
        RoutesOptions {
            controller: self.controller_input.read(cx).text(cx),
            search: self.search_input.read(cx).text(cx),
            expanded: self.expanded,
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

    fn render_section(&self, cx: &Context<Self>) -> Section {
        let this = cx.weak_entity();
        let input = |input: &Entity<InputField>| div().w(rems(14.)).child(input.clone());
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
                Switch::new("expanded", self.expanded.into()).on_click(move |state, _, cx| {
                    let expanded = *state == ToggleState::Selected;
                    this.update(cx, |this, cx| {
                        this.expanded = expanded;
                        cx.notify();
                    })
                    .log_err();
                }),
            ),
        ];

        Section::new().child(settings_layout::group("Filters", rows, cx))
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
        v_flex()
            .key_context("RailsRoutesDialog")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .elevation_3(cx)
            .w(rems(40.))
            .child(
                Modal::new("rails-routes", None)
                    .header(
                        ModalHeader::new()
                            .headline("Routes")
                            .description("Leave the filters empty to list every route.")
                            .show_dismiss_button(true),
                    )
                    .section(self.render_section(cx))
                    .footer(
                        ModalFooter::new().end_slot(
                            Button::new("run", "Run")
                                .style(ButtonStyle::Filled)
                                .key_binding(
                                    KeyBinding::for_action_in(
                                        &menu::Confirm,
                                        &self.focus_handle,
                                        cx,
                                    )
                                    .size(rems_from_px(12_f32)),
                                )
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
        };
        assert_eq!(
            options.arguments(),
            ["routes", "-c", "admin/users", "-g", "edit", "--expanded"]
        );
    }
}
