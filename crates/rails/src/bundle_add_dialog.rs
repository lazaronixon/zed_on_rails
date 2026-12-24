use std::rc::Rc;

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, Switch, ToggleState, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    command_preview, run_bundle_command,
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// The Gemfile groups offered for a new gem.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GemGroup {
    #[default]
    All,
    Development,
    Test,
    DevelopmentAndTest,
    Production,
}

impl GemGroup {
    const ALL: [Self; 5] = [
        Self::All,
        Self::Development,
        Self::Test,
        Self::DevelopmentAndTest,
        Self::Production,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All environments",
            Self::Development => "Development",
            Self::Test => "Test",
            Self::DevelopmentAndTest => "Development and test",
            Self::Production => "Production",
        }
    }

    fn flag_value(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Development => Some("development"),
            Self::Test => Some("test"),
            Self::DevelopmentAndTest => Some("development, test"),
            Self::Production => Some("production"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundleAddOptions {
    pub gem: String,
    pub version: String,
    pub group: GemGroup,
    pub git: String,
    pub github: String,
    pub branch: String,
    pub path: String,
    pub require: String,
    pub skip_install: bool,
}

impl BundleAddOptions {
    /// Arguments for `bundle`, unquoted.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec!["add".to_string(), self.gem.trim().to_string()];
        let mut push_value = |flag: &str, value: &str| {
            let value = value.trim();
            if !value.is_empty() {
                arguments.extend([flag.to_string(), value.to_string()]);
            }
        };
        push_value("--version", &self.version);
        push_value("--group", self.group.flag_value().unwrap_or_default());
        push_value("--git", &self.git);
        push_value("--github", &self.github);
        push_value("--branch", &self.branch);
        push_value("--path", &self.path);
        push_value("--require", &self.require);
        if self.skip_install {
            arguments.push("--skip-install".to_string());
        }
        arguments
    }
}

pub(crate) struct BundleAddDialog {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    gem_input: Entity<InputField>,
    version_input: Entity<InputField>,
    git_input: Entity<InputField>,
    github_input: Entity<InputField>,
    branch_input: Entity<InputField>,
    path_input: Entity<InputField>,
    require_input: Entity<InputField>,
    group: GemGroup,
    skip_install: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl BundleAddDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input =
            |placeholder: &str| cx.new(|cx| InputField::new(window, cx, placeholder).tab_index(0));
        let gem_input = input("pundit");
        let version_input = input("~> 2.3");
        let git_input = input("https://github.com/owner/repo.git");
        let github_input = input("owner/repo");
        let branch_input = input("main");
        let path_input = input("../my_gem");
        let require_input = input("false");
        let subscriptions = settings_layout::redraw_on_edit(
            [
                &gem_input,
                &version_input,
                &git_input,
                &github_input,
                &branch_input,
                &path_input,
                &require_input,
            ],
            window,
            cx,
        );
        Self {
            workspace,
            gem_input,
            version_input,
            git_input,
            github_input,
            branch_input,
            path_input,
            require_input,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            group: GemGroup::default(),
            skip_install: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn options(&self, cx: &App) -> BundleAddOptions {
        BundleAddOptions {
            gem: self.gem_input.read(cx).text(cx),
            version: self.version_input.read(cx).text(cx),
            group: self.group,
            git: self.git_input.read(cx).text(cx),
            github: self.github_input.read(cx).text(cx),
            branch: self.branch_input.read(cx).text(cx),
            path: self.path_input.read(cx).text(cx),
            require: self.require_input.read(cx).text(cx),
            skip_install: self.skip_install,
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
        if options.gem.trim().is_empty() {
            return Err("Enter the name of the gem to add.");
        }
        Ok(options.arguments())
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = match self.command(cx) {
            Ok(arguments) => arguments,
            Err(error) => {
                self.error = Some(error.into());
                self.content.scroll_handle().set_offset(Default::default());
                window.focus(&self.gem_input.read(cx).focus_handle(cx), cx);
                cx.notify();
                return;
            }
        };
        cx.emit(DismissEvent);
        self.workspace
            .update(cx, |workspace, cx| {
                run_bundle_command(workspace, arguments, window, cx)
            })
            .log_err();
    }

    fn render_gem_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let group_entries = GemGroup::ALL
            .into_iter()
            .map(|group| {
                let this = this.clone();
                DropdownEntry {
                    label: group.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.group = group;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("The gem to add to the Gemfile.".into()),
                input(&self.gem_input),
            ),
            settings_layout::row(
                "Version",
                Some("A version requirement. Leave empty for the latest.".into()),
                input(&self.version_input),
            ),
            settings_layout::row(
                "Group",
                Some("The environments that load the gem.".into()),
                settings_layout::dropdown(
                    "bundle-add-group",
                    self.group.label(),
                    group_entries,
                    window,
                    cx,
                ),
            ),
        ];
        settings_layout::group("Gem", rows, cx)
    }

    fn render_source_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Git",
                Some("A git repository to install the gem from.".into()),
                input(&self.git_input),
            ),
            settings_layout::row(
                "GitHub",
                Some("A GitHub repository to install the gem from.".into()),
                input(&self.github_input),
            ),
            settings_layout::row(
                "Branch",
                Some("The branch of the git or GitHub repository.".into()),
                input(&self.branch_input),
            ),
            settings_layout::row(
                "Path",
                Some("A local folder to load the gem from.".into()),
                input(&self.path_input),
            ),
        ];
        settings_layout::group("Source", rows, cx)
    }

    fn render_options_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let rows = vec![
            settings_layout::row(
                "Require",
                Some("The file to require, or false to not require the gem.".into()),
                input(&self.require_input),
            ),
            settings_layout::row(
                "Skip install",
                Some("Only change the Gemfile, without running bundle install.".into()),
                Switch::new("skip-install", self.skip_install.into())
                    .tab_index(0isize)
                    .on_click(move |state, _, cx| {
                        let skip_install = *state == ToggleState::Selected;
                        this.update(cx, |this, cx| {
                            this.skip_install = skip_install;
                            cx.notify();
                        })
                        .log_err();
                    }),
            ),
        ];
        settings_layout::group("Options", rows, cx)
    }
}

fn input(input: &Entity<InputField>) -> impl IntoElement {
    div().w(rems(20.)).child(input.clone())
}

impl EventEmitter<DismissEvent> for BundleAddDialog {}

impl ModalView for BundleAddDialog {}

impl Focusable for BundleAddDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.gem_input.read(cx).focus_handle(cx)
    }
}

impl Render for BundleAddDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let command = self.command(cx);
        let can_run = command.is_ok();
        let error = self.error.clone().filter(|_| !can_run);
        let mut items = self.render_gem_section(window, cx);
        items.extend(self.render_source_section(cx));
        items.extend(self.render_options_section(cx));
        let items = settings_layout::with_command_preview(
            items,
            command.map(|arguments| command_preview("bundle", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsBundleAddDialog")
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
                Modal::new("rails-bundle-add", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Add Gem")
                            .description(
                                "Adds a gem to the Gemfile and installs it with bundle add.",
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
                                Button::new("add", "Add")
                                    .style(ButtonStyle::Subtle)
                                    .disabled(!can_run)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.run(window, cx)),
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
        let options = BundleAddOptions {
            gem: " pundit ".to_string(),
            ..Default::default()
        };
        assert_eq!(options.arguments(), ["add", "pundit"]);

        let options = BundleAddOptions {
            gem: "rspec-rails".to_string(),
            version: "~> 7.0".to_string(),
            group: GemGroup::DevelopmentAndTest,
            github: "rspec/rspec-rails".to_string(),
            branch: "main".to_string(),
            require: "false".to_string(),
            skip_install: true,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "add",
                "rspec-rails",
                "--version",
                "~> 7.0",
                "--group",
                "development, test",
                "--github",
                "rspec/rspec-rails",
                "--branch",
                "main",
                "--require",
                "false",
                "--skip-install",
            ]
        );
    }
}
