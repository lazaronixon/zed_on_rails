use std::rc::Rc;

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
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

/// Where Bundler gets the gem from. Bundler takes only one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GemSource {
    #[default]
    RubyGems,
    Git,
    GitHub,
    LocalPath,
}

impl GemSource {
    const ALL: [Self; 4] = [Self::RubyGems, Self::Git, Self::GitHub, Self::LocalPath];

    fn label(self) -> &'static str {
        match self {
            Self::RubyGems => "RubyGems",
            Self::Git => "Git",
            Self::GitHub => "GitHub",
            Self::LocalPath => "Local path",
        }
    }

    fn flag(self) -> Option<&'static str> {
        match self {
            Self::RubyGems => None,
            Self::Git => Some("--git"),
            Self::GitHub => Some("--github"),
            Self::LocalPath => Some("--path"),
        }
    }

    fn has_branch(self) -> bool {
        matches!(self, Self::Git | Self::GitHub)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleAddOptions {
    pub gem: String,
    pub version: String,
    pub group: GemGroup,
    pub source: GemSource,
    /// The repository or folder, for every source but RubyGems.
    pub location: String,
    /// Only used by the git and GitHub sources.
    pub branch: String,
    /// Whether Bundler requires the gem when the app boots.
    pub require_at_boot: bool,
    /// The file to require instead of the gem's name, when it requires it.
    pub require_file: String,
    pub skip_install: bool,
}

impl Default for BundleAddOptions {
    fn default() -> Self {
        Self {
            gem: String::new(),
            version: String::new(),
            group: GemGroup::default(),
            source: GemSource::default(),
            location: String::new(),
            branch: String::new(),
            require_at_boot: true,
            require_file: String::new(),
            skip_install: false,
        }
    }
}

impl BundleAddOptions {
    /// What is missing before the gem can be added, if anything.
    pub fn missing(&self) -> Option<&'static str> {
        if self.gem.trim().is_empty() {
            return Some("Enter the gem's name.");
        }
        if self.location.trim().is_empty() {
            return match self.source {
                GemSource::RubyGems => None,
                GemSource::Git => Some("Enter the repository's URL."),
                GemSource::GitHub => Some("Enter the repository, such as rails/rails."),
                GemSource::LocalPath => Some("Enter the gem's folder."),
            };
        }
        None
    }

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
        if let Some(flag) = self.source.flag() {
            push_value(flag, &self.location);
        }
        if self.source.has_branch() {
            push_value("--branch", &self.branch);
        }
        if self.require_at_boot {
            push_value("--require", &self.require_file);
        } else {
            push_value("--require", "false");
        }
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
    path_input: Entity<InputField>,
    branch_input: Entity<InputField>,
    require_file_input: Entity<InputField>,
    group: GemGroup,
    source: GemSource,
    require_at_boot: bool,
    skip_install: bool,
    /// Whether the footer says why it can't run yet: once a field has
    /// changed or Enter was pressed.
    show_error: bool,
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
        let path_input = input("../my_gem");
        let branch_input = input("main");
        let require_file_input = input("pundit/rails");
        let subscriptions = settings_layout::on_edit(
            [
                &gem_input,
                &version_input,
                &git_input,
                &github_input,
                &path_input,
                &branch_input,
                &require_file_input,
            ],
            |this: &mut Self| this.show_error = true,
            window,
            cx,
        );
        let defaults = BundleAddOptions::default();
        Self {
            workspace,
            gem_input,
            version_input,
            git_input,
            github_input,
            path_input,
            branch_input,
            require_file_input,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            group: defaults.group,
            source: defaults.source,
            require_at_boot: defaults.require_at_boot,
            skip_install: defaults.skip_install,
            show_error: false,
            _subscriptions: subscriptions,
        }
    }

    fn location_input(&self) -> Option<&Entity<InputField>> {
        match self.source {
            GemSource::RubyGems => None,
            GemSource::Git => Some(&self.git_input),
            GemSource::GitHub => Some(&self.github_input),
            GemSource::LocalPath => Some(&self.path_input),
        }
    }

    fn options(&self, cx: &App) -> BundleAddOptions {
        BundleAddOptions {
            gem: self.gem_input.read(cx).text(cx),
            version: self.version_input.read(cx).text(cx),
            group: self.group,
            source: self.source,
            location: self
                .location_input()
                .map(|input| input.read(cx).text(cx))
                .unwrap_or_default(),
            branch: self.branch_input.read(cx).text(cx),
            require_at_boot: self.require_at_boot,
            require_file: self.require_file_input.read(cx).text(cx),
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
        match options.missing() {
            Some(missing) => Err(missing),
            None => Ok(options.arguments()),
        }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = match self.command(cx) {
            Ok(arguments) => arguments,
            Err(_) => {
                self.show_error = true;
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
                settings_layout::text_input(&self.gem_input),
            ),
            settings_layout::row(
                "Version",
                Some("A version requirement. Leave empty for the latest.".into()),
                settings_layout::text_input(&self.version_input),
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

    fn render_source_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let source_entries = GemSource::ALL
            .into_iter()
            .map(|source| {
                let this = this.clone();
                DropdownEntry {
                    label: source.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.source = source;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![settings_layout::row(
            "Source",
            Some("Where Bundler gets the gem from.".into()),
            settings_layout::dropdown(
                "bundle-add-source",
                self.source.label(),
                source_entries,
                window,
                cx,
            ),
        )];
        let location = match self.source {
            GemSource::RubyGems => None,
            GemSource::Git => Some(("Repository", "The git repository's URL.")),
            GemSource::GitHub => Some(("Repository", "The GitHub repository, as owner/name.")),
            GemSource::LocalPath => Some(("Folder", "The folder the gem is in.")),
        };
        if let (Some((title, description)), Some(input)) = (location, self.location_input()) {
            rows.push(settings_layout::row(
                title,
                Some(description.into()),
                settings_layout::text_input(input),
            ));
        }
        if self.source.has_branch() {
            rows.push(settings_layout::row(
                "Branch",
                Some("Leave empty for the repository's default branch.".into()),
                settings_layout::text_input(&self.branch_input),
            ));
        }
        settings_layout::group("Source", rows, cx)
    }

    fn render_options_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let mut rows = vec![settings_layout::row(
            "Require at boot",
            Some(
                "Load the gem when the app starts. Turn off for a gem the app requires itself, \
                 or one only its commands use."
                    .into(),
            ),
            settings_layout::switch(
                "bundle-add-require",
                self.require_at_boot,
                this.clone(),
                |this: &mut Self, value| this.require_at_boot = value,
            ),
        )];
        if self.require_at_boot {
            rows.push(settings_layout::row(
                "File to require",
                Some("Leave empty for the gem's name.".into()),
                settings_layout::text_input(&self.require_file_input),
            ));
        }
        rows.push(settings_layout::row(
            "Skip install",
            Some("Only change the Gemfile, without running bundle install.".into()),
            settings_layout::switch(
                "skip-install",
                self.skip_install,
                this,
                |this: &mut Self, value| this.skip_install = value,
            ),
        ));
        settings_layout::group("Options", rows, cx)
    }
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
        let error = command.as_ref().err().copied().filter(|_| self.show_error);
        let mut items = self.render_gem_section(window, cx);
        items.extend(self.render_source_section(window, cx));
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
                this.content
                    .move_focus(&this.focus_handle, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                this.content
                    .move_focus(&this.focus_handle, false, window, cx);
            }))
            .elevation_3(cx)
            .w(settings_layout::dialog_width())
            .max_h(rems(44.))
            .child(
                Modal::new("rails-bundle-add", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Add Gem")
                            .description(
                                "Adds a gem to the Gemfile and installs it, with bundle add.",
                            )
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(error.map(settings_layout::error_label))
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
        assert_eq!(options.missing(), None);
        assert_eq!(options.arguments(), ["add", "pundit"]);

        let options = BundleAddOptions {
            gem: "rspec-rails".to_string(),
            version: "~> 7.0".to_string(),
            group: GemGroup::DevelopmentAndTest,
            source: GemSource::GitHub,
            location: "rspec/rspec-rails".to_string(),
            branch: "main".to_string(),
            require_at_boot: false,
            require_file: "ignored".to_string(),
            skip_install: true,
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

        let options = BundleAddOptions {
            gem: "billing".to_string(),
            source: GemSource::LocalPath,
            location: "../billing".to_string(),
            branch: "ignored".to_string(),
            require_file: "billing/engine".to_string(),
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "add",
                "billing",
                "--path",
                "../billing",
                "--require",
                "billing/engine",
            ]
        );

        let options = BundleAddOptions {
            gem: "billing".to_string(),
            source: GemSource::Git,
            ..Default::default()
        };
        assert_eq!(options.missing(), Some("Enter the repository's URL."));
    }
}
