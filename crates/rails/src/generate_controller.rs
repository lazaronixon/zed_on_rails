use std::path::PathBuf;

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, WeakEntity,
    Window,
};
use ui::{Checkbox, KeyBinding, Modal, ModalFooter, ModalHeader, Section, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    class_file_path, command_preview, parse_actions, parse_extra_arguments, run_generator,
    validate_class_name,
};

const DEFAULT_PARENT_CLASS: &str = "ApplicationController";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ControllerGeneratorOptions {
    pub skip_routes: bool,
    pub skip_helper: bool,
    pub skip_tests: bool,
    pub pretend: bool,
    pub force: bool,
}

impl ControllerGeneratorOptions {
    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(
        &self,
        name: &str,
        actions: &[String],
        parent: Option<&str>,
        extra_arguments: &[String],
    ) -> Vec<String> {
        let mut arguments = vec![
            "generate".to_string(),
            "controller".to_string(),
            name.to_string(),
        ];
        arguments.extend(actions.iter().cloned());
        if let Some(parent) = parent {
            arguments.push(format!("--parent={parent}"));
        }
        let flags = [
            (self.skip_routes, "--skip-routes"),
            (self.skip_helper, "--no-helper"),
            (self.skip_tests, "--no-test-framework"),
            (self.pretend, "--pretend"),
            (self.force, "--force"),
        ];
        arguments.extend(
            flags
                .into_iter()
                .filter(|(enabled, _)| *enabled)
                .map(|(_, flag)| flag.to_string()),
        );
        arguments.extend(extra_arguments.iter().cloned());
        arguments
    }
}

/// Rails removes a trailing "Controller" from the name itself, so we do the
/// same to predict the generated file and to keep the command tidy.
fn parse_controller_name(text: &str) -> Result<String, &'static str> {
    let name = text.trim();
    let name = name
        .strip_suffix("Controller")
        .or_else(|| name.strip_suffix("_controller"))
        .unwrap_or(name);
    validate_class_name(name)?;
    Ok(name.to_string())
}

fn parse_parent(text: &str) -> Result<Option<String>, &'static str> {
    let parent = text.trim();
    if parent.is_empty() || parent == DEFAULT_PARENT_CLASS {
        return Ok(None);
    }
    validate_class_name(parent).map_err(|_| "The parent class must be a valid Ruby class name.")?;
    Ok(Some(parent.to_string()))
}

/// The project-relative path of the controller that `rails generate controller` creates.
pub fn controller_file_path(name: &str) -> PathBuf {
    class_file_path("app/controllers", name, "_controller.rb")
}

struct ControllerRequest {
    name: String,
    actions: Vec<String>,
    parent: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WizardStep {
    Controller,
    Options,
}

impl WizardStep {
    const COUNT: usize = 2;

    fn number(self) -> usize {
        match self {
            Self::Controller => 1,
            Self::Options => 2,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Controller => "Controller and actions",
            Self::Options => "Options and review",
        }
    }
}

pub(crate) struct GenerateControllerWizard {
    workspace: WeakEntity<Workspace>,
    project_root: PathBuf,
    focus_handle: FocusHandle,
    step: WizardStep,
    name_input: Entity<InputField>,
    actions_input: Entity<InputField>,
    parent_input: Entity<InputField>,
    extra_arguments_input: Entity<InputField>,
    options: ControllerGeneratorOptions,
    error: Option<SharedString>,
}

impl GenerateControllerWizard {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name_input =
            cx.new(|cx| InputField::new(window, cx, "Admin::Users").label("Controller name"));
        let actions_input = cx.new(|cx| InputField::new(window, cx, "index show").label("Actions"));
        let parent_input =
            cx.new(|cx| InputField::new(window, cx, DEFAULT_PARENT_CLASS).label("Parent class"));
        let extra_arguments_input = cx.new(|cx| {
            InputField::new(window, cx, "--template-engine=haml").label("Additional arguments")
        });

        Self {
            workspace,
            project_root,
            focus_handle: cx.focus_handle(),
            step: WizardStep::Controller,
            name_input,
            actions_input,
            parent_input,
            extra_arguments_input,
            options: ControllerGeneratorOptions::default(),
            error: None,
        }
    }

    fn request(&self, cx: &App) -> Result<ControllerRequest, &'static str> {
        Ok(ControllerRequest {
            name: parse_controller_name(&self.name_input.read(cx).text(cx))?,
            actions: parse_actions(&self.actions_input.read(cx).text(cx))?,
            parent: parse_parent(&self.parent_input.read(cx).text(cx))?,
        })
    }

    fn set_step(&mut self, step: WizardStep, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.error = None;
        let focus_handle = self.focus_handle(cx);
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    fn show_error(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.go_forward(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            WizardStep::Controller => match self.request(cx) {
                Ok(_) => self.set_step(WizardStep::Options, window, cx),
                Err(error) => self.show_error(error, cx),
            },
            WizardStep::Options => self.generate(window, cx),
        }
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = match self.request(cx) {
            Ok(request) => request,
            Err(error) => {
                self.set_step(WizardStep::Controller, window, cx);
                self.show_error(error, cx);
                return;
            }
        };
        let extra_arguments =
            match parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx)) {
                Ok(arguments) => arguments,
                Err(error) => {
                    self.show_error(error, cx);
                    return;
                }
            };
        let arguments = self.options.arguments(
            &request.name,
            &request.actions,
            request.parent.as_deref(),
            &extra_arguments,
        );

        let controller_path = (!self.options.pretend)
            .then(|| self.project_root.join(controller_file_path(&request.name)));
        match run_generator(
            self.workspace.clone(),
            &self.project_root,
            format!("rails generate controller {}", request.name),
            &arguments,
            controller_path,
            window,
            cx,
        ) {
            Ok(()) => cx.emit(DismissEvent),
            Err(error) => self.show_error(error.to_string(), cx),
        }
    }

    fn render_option(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        set: fn(&mut ControllerGeneratorOptions, bool),
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let this = cx.weak_entity();
        Checkbox::new(id, checked.into())
            .label(label)
            .label_size(LabelSize::Small)
            .on_click(move |state, _, cx| {
                this.update(cx, |this, cx| {
                    set(&mut this.options, state.selected());
                    cx.notify();
                })
                .log_err();
            })
    }

    fn render_controller_step(&self, cx: &Context<Self>) -> Section {
        let hint = match parse_controller_name(&self.name_input.read(cx).text(cx)) {
            Ok(name) => format!("Creates {}", controller_file_path(&name).display()),
            Err(_) => "Use :: or / for namespaces, like Admin::Users.".to_string(),
        };

        Section::new()
            .child(self.name_input.clone())
            .child(Label::new(hint).size(LabelSize::Small).color(Color::Muted))
            .child(self.actions_input.clone())
            .child(
                Label::new("Separate actions with spaces. Each gets a route and a view.")
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(self.parent_input.clone())
    }

    fn render_options_step(&self, cx: &Context<Self>) -> Section {
        let request = self.request(cx).ok();
        let name = request
            .as_ref()
            .map_or("Users", |request| request.name.as_str());
        let actions = request
            .as_ref()
            .map(|request| request.actions.as_slice())
            .unwrap_or_default();
        let parent = request
            .as_ref()
            .and_then(|request| request.parent.as_deref());
        let extra_arguments = parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx))
            .unwrap_or_default();
        let preview = command_preview(
            "bin/rails",
            &self
                .options
                .arguments(name, actions, parent, &extra_arguments),
        );
        let options = &self.options;

        Section::new()
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(self.render_option(
                                "skip-routes",
                                "Skip routes",
                                options.skip_routes,
                                |options, value| options.skip_routes = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "skip-helper",
                                "Skip helper",
                                options.skip_helper,
                                |options, value| options.skip_helper = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "skip-tests",
                                "Skip tests",
                                options.skip_tests,
                                |options, value| options.skip_tests = value,
                                cx,
                            )),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(self.render_option(
                                "pretend",
                                "Dry run (--pretend)",
                                options.pretend,
                                |options, value| options.pretend = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "force",
                                "Overwrite existing files",
                                options.force,
                                |options, value| options.force = value,
                                cx,
                            )),
                    ),
            )
            .child(self.extra_arguments_input.clone())
            .child(
                v_flex()
                    .gap_1()
                    .child(Label::new("Command").size(LabelSize::Small))
                    .child(
                        div()
                            .w_full()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().colors().border_variant)
                            .bg(cx.theme().colors().editor_background)
                            .child(Label::new(preview).buffer_font(cx).size(LabelSize::Small)),
                    ),
            )
    }

    fn render_footer(&self, cx: &Context<Self>) -> ModalFooter {
        let is_last_step = self.step == WizardStep::Options;
        let forward_label = if is_last_step { "Generate" } else { "Next" };

        ModalFooter::new()
            .start_slot::<Button>(is_last_step.then(|| {
                Button::new("back", "Back").on_click(cx.listener(|this, _, window, cx| {
                    this.set_step(WizardStep::Controller, window, cx)
                }))
            }))
            .end_slot(
                Button::new("forward", forward_label)
                    .style(ButtonStyle::Filled)
                    .key_binding(
                        KeyBinding::for_action_in(&menu::Confirm, &self.focus_handle, cx)
                            .size(rems_from_px(12_f32)),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.go_forward(window, cx))),
            )
    }
}

impl EventEmitter<DismissEvent> for GenerateControllerWizard {}

impl ModalView for GenerateControllerWizard {}

impl Focusable for GenerateControllerWizard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.step {
            WizardStep::Controller => self.name_input.read(cx).focus_handle(cx),
            WizardStep::Options => self.focus_handle.clone(),
        }
    }
}

impl Render for GenerateControllerWizard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = match self.step {
            WizardStep::Controller => self.render_controller_step(cx),
            WizardStep::Options => self.render_options_step(cx),
        }
        .when_some(self.error.clone(), |section, error| {
            section.child(Label::new(error).size(LabelSize::Small).color(Color::Error))
        });

        v_flex()
            .key_context("RailsGenerateControllerWizard")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .elevation_3(cx)
            .w(rems(38.))
            .child(
                Modal::new("rails-generate-controller", None)
                    .header(
                        ModalHeader::new()
                            .headline("Generate Controller")
                            .description(format!(
                                "Step {} of {}: {}",
                                self.step.number(),
                                WizardStep::COUNT,
                                self.step.title()
                            ))
                            .show_dismiss_button(true),
                    )
                    .section(section)
                    .footer(self.render_footer(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_controller_name_strips_suffix_and_validates() {
        assert_eq!(parse_controller_name(" Users ").unwrap(), "Users");
        assert_eq!(parse_controller_name("UsersController").unwrap(), "Users");
        assert_eq!(
            parse_controller_name("admin/users_controller").unwrap(),
            "admin/users"
        );
        assert_eq!(
            parse_controller_name("Admin::Users").unwrap(),
            "Admin::Users"
        );
        assert!(parse_controller_name("").is_err());
        assert!(parse_controller_name("Admin::").is_err());
        assert!(parse_controller_name("2fa").is_err());
        assert!(parse_controller_name("Users; rm -rf").is_err());
    }

    #[test]
    fn test_actions_are_split_deduplicated_and_validated() {
        assert_eq!(
            parse_actions("index, show  new index").unwrap(),
            ["index", "show", "new"]
        );
        assert_eq!(parse_actions("  ").unwrap(), Vec::<String>::new());
        assert!(parse_actions("Index").is_err());
        assert!(parse_actions("show!").is_err());
    }

    #[test]
    fn test_parent_defaults_to_none() {
        assert_eq!(parse_parent("").unwrap(), None);
        assert_eq!(parse_parent("ApplicationController").unwrap(), None);
        assert_eq!(
            parse_parent("Admin::BaseController").unwrap().as_deref(),
            Some("Admin::BaseController")
        );
        assert!(parse_parent("not a class").is_err());
    }

    #[test]
    fn test_controller_file_path() {
        assert_eq!(
            controller_file_path("Users"),
            Path::new("app/controllers/users_controller.rb")
        );
        assert_eq!(
            controller_file_path("Admin::UserProfiles"),
            Path::new("app/controllers/admin/user_profiles_controller.rb")
        );
        assert_eq!(
            controller_file_path("admin/user_profiles"),
            Path::new("app/controllers/admin/user_profiles_controller.rb")
        );
        assert_eq!(
            controller_file_path("HTTPRequests"),
            Path::new("app/controllers/http_requests_controller.rb")
        );
    }

    #[test]
    fn test_arguments() {
        let options = ControllerGeneratorOptions::default();
        assert_eq!(
            options.arguments("Users", &[], None, &[]),
            ["generate", "controller", "Users"]
        );

        let options = ControllerGeneratorOptions {
            skip_routes: true,
            skip_helper: true,
            skip_tests: true,
            pretend: true,
            force: true,
        };
        assert_eq!(
            options.arguments(
                "Admin::Users",
                &["index".to_string(), "show".to_string()],
                Some("Admin::BaseController"),
                &["--skip-collision-check".to_string()],
            ),
            [
                "generate",
                "controller",
                "Admin::Users",
                "index",
                "show",
                "--parent=Admin::BaseController",
                "--skip-routes",
                "--no-helper",
                "--no-test-framework",
                "--pretend",
                "--force",
                "--skip-collision-check",
            ]
        );
    }
}
