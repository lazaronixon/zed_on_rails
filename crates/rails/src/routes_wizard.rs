use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, WeakEntity,
    Window,
};
use ui::{Checkbox, KeyBinding, Modal, ModalFooter, ModalHeader, Section, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::run_rails_command;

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

pub(crate) struct RoutesWizard {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    controller_input: Entity<InputField>,
    search_input: Entity<InputField>,
    expanded: bool,
}

impl RoutesWizard {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let controller_input =
            cx.new(|cx| InputField::new(window, cx, "admin/users").label("Controller (-c)"));
        let search_input = cx.new(|cx| {
            InputField::new(window, cx, "name, path or controller#action").label("Search (-g)")
        });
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

        Section::new()
            .child(
                Label::new("Leave the fields empty to list every route.")
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(self.controller_input.clone())
            .child(self.search_input.clone())
            .child(
                Checkbox::new("expanded", self.expanded.into())
                    .label("Expanded (one block per route)")
                    .label_size(LabelSize::Small)
                    .on_click(move |state, _, cx| {
                        this.update(cx, |this, cx| {
                            this.expanded = state.selected();
                            cx.notify();
                        })
                        .log_err();
                    }),
            )
    }
}

impl EventEmitter<DismissEvent> for RoutesWizard {}

impl ModalView for RoutesWizard {}

impl Focusable for RoutesWizard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.controller_input.read(cx).focus_handle(cx)
    }
}

impl Render for RoutesWizard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context("RailsRoutesWizard")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .elevation_3(cx)
            .w(rems(34.))
            .child(
                Modal::new("rails-routes", None)
                    .header(
                        ModalHeader::new()
                            .headline("Routes")
                            .description("rails routes")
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
