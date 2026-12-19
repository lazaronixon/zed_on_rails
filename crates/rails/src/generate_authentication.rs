use std::path::{Path, PathBuf};

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Task,
    WeakEntity, Window,
};
use ui::{Checkbox, KeyBinding, Modal, ModalFooter, ModalHeader, Section, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{command_preview, parse_extra_arguments, run_generator};

/// The concern every generated controller includes; it is the entry point to
/// how the generated authentication works, so it is the file worth opening.
pub const AUTHENTICATION_CONCERN_PATH: &str = "app/controllers/concerns/authentication.rb";

/// The authentication generator was added in Rails 8.0.
const MINIMUM_RAILS_MAJOR_VERSION: u32 = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthenticationGeneratorOptions {
    pub api: bool,
    pub skip_tests: bool,
    pub pretend: bool,
    pub force: bool,
}

impl AuthenticationGeneratorOptions {
    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(&self, extra_arguments: &[String]) -> Vec<String> {
        let mut arguments = vec!["generate".to_string(), "authentication".to_string()];
        let flags = [
            (self.api, "--api"),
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

/// Reads the locked `rails` version, as `(major, minor)`, from a Gemfile.lock.
pub fn locked_rails_version(lockfile: &str) -> Option<(u32, u32)> {
    // Resolved gems are listed with exactly four spaces of indentation; deeper
    // lines are dependency constraints like `rails (>= 7.0)`.
    let version = lockfile.lines().find_map(|line| {
        line.strip_prefix("    rails (")
            .and_then(|rest| rest.strip_suffix(')'))
    })?;
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts
        .next()
        .and_then(|minor| minor.parse().ok())
        .unwrap_or(0);
    Some((major, minor))
}

pub(crate) struct GenerateAuthenticationWizard {
    workspace: WeakEntity<Workspace>,
    project_root: PathBuf,
    focus_handle: FocusHandle,
    extra_arguments_input: Entity<InputField>,
    options: AuthenticationGeneratorOptions,
    rails_version: Option<(u32, u32)>,
    error: Option<SharedString>,
    _load_rails_version: Task<()>,
}

impl GenerateAuthenticationWizard {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let extra_arguments_input =
            cx.new(|cx| InputField::new(window, cx, "--skip-bundle").label("Additional arguments"));
        let load_rails_version = Self::load_rails_version(&workspace, &project_root, cx);

        Self {
            workspace,
            project_root,
            focus_handle: cx.focus_handle(),
            extra_arguments_input,
            options: AuthenticationGeneratorOptions::default(),
            rails_version: None,
            error: None,
            _load_rails_version: load_rails_version,
        }
    }

    fn load_rails_version(
        workspace: &WeakEntity<Workspace>,
        project_root: &Path,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let Some(fs) = workspace
            .upgrade()
            .map(|workspace| workspace.read(cx).app_state().fs.clone())
        else {
            return Task::ready(());
        };
        let lockfile_path = project_root.join("Gemfile.lock");
        cx.spawn(async move |this, cx| {
            // A missing or unreadable lockfile just means no version warning.
            let Ok(lockfile) = fs.load(&lockfile_path).await else {
                return;
            };
            let rails_version = locked_rails_version(&lockfile);
            this.update(cx, |this, cx| {
                this.rails_version = rails_version;
                cx.notify();
            })
            .log_err();
        })
    }

    fn show_error(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.generate(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let extra_arguments =
            match parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx)) {
                Ok(arguments) => arguments,
                Err(error) => {
                    self.show_error(error, cx);
                    return;
                }
            };
        let arguments = self.options.arguments(&extra_arguments);
        let concern_path =
            (!self.options.pretend).then(|| self.project_root.join(AUTHENTICATION_CONCERN_PATH));

        match run_generator(
            self.workspace.clone(),
            &self.project_root,
            "rails generate authentication".to_string(),
            &arguments,
            concern_path,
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
        set: fn(&mut AuthenticationGeneratorOptions, bool),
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

    fn render_section(&self, cx: &Context<Self>) -> Section {
        let extra_arguments = parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx))
            .unwrap_or_default();
        let preview = command_preview("bin/rails", &self.options.arguments(&extra_arguments));
        let options = &self.options;
        let version_warning = self
            .rails_version
            .filter(|(major, _)| *major < MINIMUM_RAILS_MAJOR_VERSION)
            .map(|(major, minor)| {
                format!(
                    "This app uses Rails {major}.{minor}. The authentication generator needs Rails 8.0 or later."
                )
            });

        Section::new()
            .child(
                Label::new(
                    "Adds User, Session and Current models, sessions and passwords controllers, \
                     a password reset mailer, their views and migrations, and enables bcrypt.",
                )
                .size(LabelSize::Small)
                .color(Color::Muted),
            )
            .when_some(version_warning, |section, warning| {
                section.child(
                    Label::new(warning)
                        .size(LabelSize::Small)
                        .color(Color::Warning),
                )
            })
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
                                "api",
                                "API only (no views)",
                                options.api,
                                |options, value| options.api = value,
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
}

impl EventEmitter<DismissEvent> for GenerateAuthenticationWizard {}

impl ModalView for GenerateAuthenticationWizard {}

impl Focusable for GenerateAuthenticationWizard {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GenerateAuthenticationWizard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = self
            .render_section(cx)
            .when_some(self.error.clone(), |section, error| {
                section.child(Label::new(error).size(LabelSize::Small).color(Color::Error))
            });

        v_flex()
            .key_context("RailsGenerateAuthenticationWizard")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .elevation_3(cx)
            .w(rems(38.))
            .child(
                Modal::new("rails-generate-authentication", None)
                    .header(
                        ModalHeader::new()
                            .headline("Generate Authentication")
                            .description("Options and review")
                            .show_dismiss_button(true),
                    )
                    .section(section)
                    .footer(
                        ModalFooter::new().end_slot(
                            Button::new("generate", "Generate")
                                .style(ButtonStyle::Filled)
                                .key_binding(
                                    KeyBinding::for_action_in(
                                        &menu::Confirm,
                                        &self.focus_handle,
                                        cx,
                                    )
                                    .size(rems_from_px(12_f32)),
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.generate(window, cx)),
                                ),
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
        assert_eq!(
            AuthenticationGeneratorOptions::default().arguments(&[]),
            ["generate", "authentication"]
        );

        let options = AuthenticationGeneratorOptions {
            api: true,
            skip_tests: true,
            pretend: true,
            force: true,
        };
        assert_eq!(
            options.arguments(&["--skip-bundle".to_string()]),
            [
                "generate",
                "authentication",
                "--api",
                "--no-test-framework",
                "--pretend",
                "--force",
                "--skip-bundle",
            ]
        );
    }

    #[test]
    fn test_locked_rails_version() {
        let lockfile = "\
GEM
  remote: https://rubygems.org/
  specs:
    actioncable (8.0.2)
    importmap-rails (2.1.0)
      rails (>= 6.0.0)
    rails (8.0.2)
      actioncable (= 8.0.2)
    railties (8.0.2)
";
        assert_eq!(locked_rails_version(lockfile), Some((8, 0)));
        assert_eq!(
            locked_rails_version("  specs:\n    rails (7.1.3.4)\n"),
            Some((7, 1))
        );
        assert_eq!(
            locked_rails_version("  specs:\n    railties (8.0.0)\n"),
            None
        );
    }
}
