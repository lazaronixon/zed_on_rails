use std::path::PathBuf;

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Task, WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    combo_box::combo_box,
    command_preview,
    project_facts::{ProjectFacts, RESOURCE_ACTIONS, Source},
    run_rails_command,
    settings_layout::{self, ScrollingContent},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerGeneratorOptions {
    pub name: String,
    /// Action names, separated by spaces or commas.
    pub actions: String,
    pub parent: String,
    pub routes: bool,
    pub helper: bool,
    pub views: bool,
    pub tests: bool,
    pub pretend: bool,
    pub force: bool,
}

impl Default for ControllerGeneratorOptions {
    fn default() -> Self {
        Self {
            name: String::new(),
            actions: String::new(),
            parent: String::new(),
            routes: true,
            helper: true,
            views: true,
            tests: true,
            pretend: false,
            force: false,
        }
    }
}

impl ControllerGeneratorOptions {
    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec![
            "generate".to_string(),
            "controller".to_string(),
            self.name.trim().to_string(),
        ];
        arguments.extend(
            self.actions
                .split(|character: char| character.is_whitespace() || character == ',')
                .filter(|action| !action.is_empty())
                .map(str::to_string),
        );
        let parent = self.parent.trim();
        if !parent.is_empty() {
            arguments.push(format!("--parent={parent}"));
        }
        let flags = [
            (!self.routes, "--skip-routes"),
            (!self.helper, "--no-helper"),
            (!self.views, "--no-template-engine"),
            (!self.tests, "--no-test-framework"),
            (self.pretend, "--pretend"),
            (self.force, "--force"),
        ];
        arguments.extend(
            flags
                .into_iter()
                .filter(|(enabled, _)| *enabled)
                .map(|(_, flag)| flag.to_string()),
        );
        arguments
    }
}

pub(crate) struct ControllerGeneratorDialog {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    actions_input: Entity<InputField>,
    parent_input: Entity<InputField>,
    routes: bool,
    helper: bool,
    views: bool,
    tests: bool,
    pretend: bool,
    force: bool,
    error: Option<SharedString>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ControllerGeneratorDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load_facts =
            ProjectFacts::load_root_into(project_root, cx, |this: &mut Self, facts| {
                this.facts = facts
            });
        let mut input =
            |placeholder: &str| cx.new(|cx| InputField::new(window, cx, placeholder).tab_index(0));
        let name_input = input("admin/dashboard");
        let actions_input = input("index show");
        let parent_input = input("ApplicationController");
        let subscriptions = settings_layout::redraw_on_edit(
            [&name_input, &actions_input, &parent_input],
            window,
            cx,
        );
        let defaults = ControllerGeneratorOptions::default();
        Self {
            facts: ProjectFacts::default(),
            _load_facts: load_facts,
            _subscriptions: subscriptions,
            workspace,
            name_input,
            actions_input,
            parent_input,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            routes: defaults.routes,
            helper: defaults.helper,
            views: defaults.views,
            tests: defaults.tests,
            pretend: defaults.pretend,
            force: defaults.force,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> ControllerGeneratorOptions {
        ControllerGeneratorOptions {
            name: self.name_input.read(cx).text(cx),
            actions: self.actions_input.read(cx).text(cx),
            parent: self.parent_input.read(cx).text(cx),
            routes: self.routes,
            helper: self.helper,
            views: self.views,
            tests: self.tests,
            pretend: self.pretend,
            force: self.force,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn command(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let options = self.options(cx);
        if options.name.trim().is_empty() {
            return Err("Enter the name of the controller.");
        }
        Ok(options.arguments())
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = match self.command(cx) {
            Ok(arguments) => arguments,
            Err(error) => {
                self.error = Some(error.into());
                self.content.scroll_handle().set_offset(Default::default());
                window.focus(&self.name_input.read(cx).focus_handle(cx), cx);
                cx.notify();
                return;
            }
        };
        cx.emit(DismissEvent);
        self.workspace
            .update(cx, |workspace, cx| {
                run_rails_command(workspace, arguments, window, cx)
            })
            .log_err();
    }

    fn render_controller_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("CamelCased or under_scored. Use a path for a module.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Actions",
                Some("Each action gets a method, a view and a route. Type one of your own to add it.".into()),
                combo_box(
                    "controller-actions",
                    &self.actions_input,
                    RESOURCE_ACTIONS.iter().map(|action| action.to_string()).collect(),
                    true,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Parent class",
                Some("The class the controller inherits from. Leave empty for ApplicationController.".into()),
                combo_box(
                    "controller-parent",
                    &self.parent_input,
                    self.facts.items(Source::ControllerClasses),
                    false,
                    window,
                    cx,
                ),
            ),
        ];
        settings_layout::group("Controller", rows, cx)
    }

    fn render_generate_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let rows = vec![
            settings_layout::row(
                "Routes",
                Some("Add a route for each action to config/routes.rb.".into()),
                settings_layout::switch("routes", self.routes, this.clone(), |this, value| {
                    this.routes = value
                }),
            ),
            settings_layout::row(
                "Helper",
                Some("Create a helper module in app/helpers.".into()),
                settings_layout::switch("helper", self.helper, this.clone(), |this, value| {
                    this.helper = value
                }),
            ),
            settings_layout::row(
                "Views",
                Some("Create a view for each action in app/views.".into()),
                settings_layout::switch("views", self.views, this.clone(), |this, value| {
                    this.views = value
                }),
            ),
            settings_layout::row(
                "Tests",
                Some("Create a test for the controller.".into()),
                settings_layout::switch("tests", self.tests, this, |this, value| {
                    this.tests = value
                }),
            ),
        ];
        settings_layout::group("Generate", rows, cx)
    }

    fn render_run_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let rows = vec![
            settings_layout::row(
                "Preview only",
                Some("List the files it would create without changing anything.".into()),
                settings_layout::switch("pretend", self.pretend, this.clone(), |this, value| {
                    this.pretend = value
                }),
            ),
            settings_layout::row(
                "Overwrite existing files",
                Some("Replace files that already exist instead of asking.".into()),
                settings_layout::switch("force", self.force, this, |this, value| {
                    this.force = value
                }),
            ),
        ];
        settings_layout::group("Run", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for ControllerGeneratorDialog {}

impl ModalView for ControllerGeneratorDialog {}

impl Focusable for ControllerGeneratorDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for ControllerGeneratorDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let command = self.command(cx);
        let can_run = command.is_ok();
        let error = self.error.clone().filter(|_| !can_run);
        let mut items = self.render_controller_section(window, cx);
        items.extend(self.render_generate_section(cx));
        items.extend(self.render_run_section(cx));
        let items = settings_layout::with_command_preview(
            items,
            command.map(|arguments| command_preview("bin/rails", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsControllerGeneratorDialog")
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
                Modal::new(
                    "rails-generate-controller",
                    Some(self.content.scroll_handle()),
                )
                .header(
                    ModalHeader::new()
                        .headline("Generate Controller")
                        .description(
                            "Creates a controller, with views, routes, a helper and a test, \
                                 with rails generate controller.",
                        )
                        .show_dismiss_button(true),
                )
                .children(items)
                .footer(
                    ModalFooter::new()
                        .start_slot::<Label>(
                            error.map(|error| Label::new(error).color(Color::Error)),
                        )
                        .end_slot(
                            Button::new("generate", "Generate")
                                .style(ButtonStyle::Subtle)
                                .disabled(!can_run)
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
        let options = ControllerGeneratorOptions {
            name: " users ".to_string(),
            ..Default::default()
        };
        assert_eq!(options.arguments(), ["generate", "controller", "users"]);

        let options = ControllerGeneratorOptions {
            name: "admin/dashboard".to_string(),
            actions: "index, show  edit".to_string(),
            parent: "AdminController".to_string(),
            routes: false,
            helper: false,
            views: false,
            tests: false,
            pretend: true,
            force: true,
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "controller",
                "admin/dashboard",
                "index",
                "show",
                "edit",
                "--parent=AdminController",
                "--skip-routes",
                "--no-helper",
                "--no-template-engine",
                "--no-test-framework",
                "--pretend",
                "--force",
            ]
        );
    }
}
