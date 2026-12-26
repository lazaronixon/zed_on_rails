use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Result, bail};
use fs::Fs;
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    PathPromptOptions, Render, Subscription, Task, TaskExt as _, WeakEntity, Window,
};
use settings::{DefaultOpenBehavior, Settings as _};
use ui::{Modal, ModalFooter, ModalHeader, Switch, ToggleState, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, OpenMode, Workspace, WorkspaceSettings};

use crate::{
    command_preview, parse_extra_arguments, run_in_terminal,
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// Names that `rails new` refuses to generate an application for.
const RESERVED_APP_NAMES: &[&str] = &["application", "destroy", "plugin", "runner", "test"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Database {
    #[default]
    Sqlite3,
    Postgresql,
    Mysql,
    Trilogy,
}

impl Database {
    pub const ALL: [Self; 4] = [Self::Sqlite3, Self::Postgresql, Self::Mysql, Self::Trilogy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sqlite3 => "SQLite",
            Self::Postgresql => "PostgreSQL",
            Self::Mysql => "MySQL",
            Self::Trilogy => "Trilogy",
        }
    }

    pub(crate) fn flag_value(self) -> &'static str {
        match self {
            Self::Sqlite3 => "sqlite3",
            Self::Postgresql => "postgresql",
            Self::Mysql => "mysql",
            Self::Trilogy => "trilogy",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JavaScriptBundler {
    #[default]
    Importmap,
    Bun,
    Esbuild,
    Rollup,
    Webpack,
    None,
}

impl JavaScriptBundler {
    pub const ALL: [Self; 6] = [
        Self::Importmap,
        Self::Bun,
        Self::Esbuild,
        Self::Rollup,
        Self::Webpack,
        Self::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Importmap => "Importmap",
            Self::Bun => "Bun",
            Self::Esbuild => "esbuild",
            Self::Rollup => "Rollup",
            Self::Webpack => "Webpack",
            Self::None => "None",
        }
    }

    fn flag(self) -> Option<String> {
        match self {
            Self::Importmap => None,
            Self::None => Some("--skip-javascript".to_string()),
            Self::Bun => Some("--javascript=bun".to_string()),
            Self::Esbuild => Some("--javascript=esbuild".to_string()),
            Self::Rollup => Some("--javascript=rollup".to_string()),
            Self::Webpack => Some("--javascript=webpack".to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CssFramework {
    #[default]
    None,
    Tailwind,
    Bootstrap,
    Bulma,
    Postcss,
    Sass,
}

impl CssFramework {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Tailwind,
        Self::Bootstrap,
        Self::Bulma,
        Self::Postcss,
        Self::Sass,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Tailwind => "Tailwind",
            Self::Bootstrap => "Bootstrap",
            Self::Bulma => "Bulma",
            Self::Postcss => "PostCSS",
            Self::Sass => "Sass",
        }
    }

    fn flag_value(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Tailwind => Some("tailwind"),
            Self::Bootstrap => Some("bootstrap"),
            Self::Bulma => Some("bulma"),
            Self::Postcss => Some("postcss"),
            Self::Sass => Some("sass"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkipOption {
    Git,
    Docker,
    Kamal,
    Thruster,
    Ci,
    Rubocop,
    Brakeman,
    Bundle,
    Test,
    SystemTest,
    Solid,
    ActiveRecord,
    ActionMailer,
    ActionMailbox,
    ActionText,
    ActiveStorage,
    ActionCable,
    Hotwire,
    Jbuilder,
}

impl SkipOption {
    pub const TOOLING: [Self; 8] = [
        Self::Git,
        Self::Docker,
        Self::Kamal,
        Self::Thruster,
        Self::Ci,
        Self::Rubocop,
        Self::Brakeman,
        Self::Bundle,
    ];

    pub const FRAMEWORKS: [Self; 11] = [
        Self::Test,
        Self::SystemTest,
        Self::ActiveRecord,
        Self::Solid,
        Self::ActionMailer,
        Self::ActionMailbox,
        Self::ActionText,
        Self::ActiveStorage,
        Self::ActionCable,
        Self::Hotwire,
        Self::Jbuilder,
    ];

    /// The switch's title. The switch is on when the option is not skipped,
    /// so it reads as what the app includes.
    pub fn label(self) -> &'static str {
        match self {
            Self::Git => "Git repository",
            Self::Docker => "Dockerfile",
            Self::Kamal => "Kamal",
            Self::Thruster => "Thruster",
            Self::Ci => "CI workflow",
            Self::Rubocop => "RuboCop",
            Self::Brakeman => "Brakeman",
            Self::Bundle => "Install gems",
            Self::Test => "Tests",
            Self::SystemTest => "System tests",
            Self::ActiveRecord => "Active Record",
            Self::Solid => "Solid Cache, Queue and Cable",
            Self::ActionMailer => "Action Mailer",
            Self::ActionMailbox => "Action Mailbox",
            Self::ActionText => "Action Text",
            Self::ActiveStorage => "Active Storage",
            Self::ActionCable => "Action Cable",
            Self::Hotwire => "Hotwire",
            Self::Jbuilder => "Jbuilder",
        }
    }

    /// Whether the option means nothing in an app of these options, so its
    /// switch is hidden.
    fn is_moot(self, options: &RailsNewOptions) -> bool {
        match self {
            Self::Hotwire => options.api_only,
            Self::Solid | Self::ActionText | Self::ActiveStorage | Self::ActionMailbox => {
                options.skipped.contains(&Self::ActiveRecord)
            }
            Self::SystemTest => options.api_only || options.skipped.contains(&Self::Test),
            _ => false,
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Self::Git => "--skip-git",
            Self::Docker => "--skip-docker",
            Self::Kamal => "--skip-kamal",
            Self::Thruster => "--skip-thruster",
            Self::Ci => "--skip-ci",
            Self::Rubocop => "--skip-rubocop",
            Self::Brakeman => "--skip-brakeman",
            Self::Bundle => "--skip-bundle",
            Self::Test => "--skip-test",
            Self::SystemTest => "--skip-system-test",
            Self::Solid => "--skip-solid",
            Self::ActiveRecord => "--skip-active-record",
            Self::ActionMailer => "--skip-action-mailer",
            Self::ActionMailbox => "--skip-action-mailbox",
            Self::ActionText => "--skip-action-text",
            Self::ActiveStorage => "--skip-active-storage",
            Self::ActionCable => "--skip-action-cable",
            Self::Hotwire => "--skip-hotwire",
            Self::Jbuilder => "--skip-jbuilder",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RailsNewOptions {
    /// The version of Rails to create the app with, such as `8.0.2`, or
    /// empty for the newest installed.
    pub rails_version: String,
    pub database: Database,
    pub javascript: JavaScriptBundler,
    pub css: CssFramework,
    pub api_only: bool,
    pub devcontainer: bool,
    pub skipped: BTreeSet<SkipOption>,
}

impl RailsNewOptions {
    /// Arguments to pass to the `rails` executable, unquoted.
    ///
    /// Defaults are left out so that the generated command also works with
    /// older Rails versions that do not know about newer flags.
    pub fn arguments(&self, app_name: &str, extra_arguments: &[String]) -> Vec<String> {
        let mut arguments = Vec::new();
        let rails_version = self.rails_version.trim();
        if !rails_version.is_empty() {
            // RubyGems runs the given version of an executable when its first
            // argument is the version between underscores.
            arguments.push(format!("_{rails_version}_"));
        }
        arguments.extend(["new".to_string(), app_name.to_string()]);

        let skips_active_record = self.skipped.contains(&SkipOption::ActiveRecord);
        if self.database != Database::default() && !skips_active_record {
            arguments.push(format!("--database={}", self.database.flag_value()));
        }

        if self.api_only {
            arguments.push("--api".to_string());
        } else {
            arguments.extend(self.javascript.flag());
            if let Some(css) = self.css.flag_value() {
                arguments.push(format!("--css={css}"));
            }
        }
        if self.devcontainer {
            arguments.push("--devcontainer".to_string());
        }

        arguments.extend(
            self.skipped
                .iter()
                .filter(|option| !option.is_moot(self))
                .map(|option| option.flag().to_string()),
        );
        arguments.extend(extra_arguments.iter().cloned());
        arguments
    }

    /// Why the Rails version can't be used, if it can't.
    fn rails_version_error(&self) -> Option<&'static str> {
        let version = self.rails_version.trim();
        let is_version = version
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()));
        (!version.is_empty() && !is_version)
            .then_some("Rails version takes a version number, such as 8.0.2.")
    }

    fn set_skipped(&mut self, option: SkipOption, skipped: bool) {
        if skipped {
            self.skipped.insert(option);
        } else {
            self.skipped.remove(&option);
        }
    }
}

pub fn validate_app_name(name: &str) -> Result<(), &'static str> {
    let Some(first_character) = name.chars().next() else {
        return Err("Enter the app's name.");
    };
    if !first_character.is_ascii_alphabetic() {
        return Err("Name starts with a letter, such as blog.");
    }
    if !name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return Err("Name takes letters, numbers, underscores and dashes, such as my_app.");
    }
    if RESERVED_APP_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
        return Err("Rails keeps that name for itself. Pick another.");
    }
    Ok(())
}

fn parse_location(text: &str, home_directory: &Path) -> Result<PathBuf, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Pick where to create the project.");
    }
    let path = if text == "~" {
        home_directory.to_path_buf()
    } else if let Some(relative) = text.strip_prefix("~/") {
        home_directory.join(relative)
    } else {
        PathBuf::from(text)
    };
    if !path.is_absolute() {
        return Err("Location takes a full path, such as ~/Projects.");
    }
    Ok(path)
}

struct Destination {
    app_name: String,
    parent_directory: PathBuf,
}

impl Destination {
    fn project_path(&self) -> PathBuf {
        self.parent_directory.join(&self.app_name)
    }
}

async fn check_destination(fs: &dyn Fs, destination: &Destination) -> Result<()> {
    if !fs.is_dir(&destination.parent_directory).await {
        bail!(
            "{} is not an existing directory.",
            destination.parent_directory.display()
        );
    }
    let project_path = destination.project_path();
    if fs.metadata(&project_path).await?.is_some() {
        bail!("{} already exists.", project_path.display());
    }
    Ok(())
}

pub(crate) struct NewProjectDialog {
    workspace: WeakEntity<Workspace>,
    fs: Arc<dyn Fs>,
    focus_handle: FocusHandle,
    name_input: Entity<InputField>,
    location_input: Entity<InputField>,
    rails_version_input: Entity<InputField>,
    extra_arguments_input: Entity<InputField>,
    options: RailsNewOptions,
    /// Why creating the project failed, from checking the disk or starting
    /// `rails new`, until a field changes.
    error: Option<SharedString>,
    /// Whether the footer says why it can't create the project yet: once a
    /// field has changed or Enter was pressed.
    show_error: bool,
    pending_validation: Option<Task<()>>,
    content: ScrollingContent,
    _subscriptions: Vec<Subscription>,
}

impl NewProjectDialog {
    pub(crate) fn toggle(
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        if !workspace.project().read(cx).is_local() {
            workspace.show_error(
                "New projects can only be created in a local window.".to_string(),
                cx,
            );
            return;
        }
        let workspace_handle = workspace.weak_handle();
        let fs = workspace.app_state().fs.clone();
        workspace.toggle_modal(window, cx, |window, cx| {
            Self::new(workspace_handle, fs, window, cx)
        });
    }

    fn new(
        workspace: WeakEntity<Workspace>,
        fs: Arc<dyn Fs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name_input = cx.new(|cx| InputField::new(window, cx, "my_app").tab_index(0));
        let location_input = cx.new(|cx| {
            let input = InputField::new(window, cx, "~/Projects").tab_index(0);
            input.set_text(&util::paths::home_dir().to_string_lossy(), window, cx);
            input
        });
        let rails_version_input = cx.new(|cx| InputField::new(window, cx, "8.0.2").tab_index(0));
        let extra_arguments_input = cx.new(|cx| {
            InputField::new(window, cx, "--template=https://example.com/template.rb").tab_index(0)
        });
        let subscriptions = settings_layout::on_edit(
            [
                &name_input,
                &location_input,
                &rails_version_input,
                &extra_arguments_input,
            ],
            |this: &mut Self| {
                this.show_error = true;
                this.error = None;
            },
            window,
            cx,
        );

        Self {
            workspace,
            fs,
            focus_handle: cx.focus_handle(),
            name_input,
            location_input,
            rails_version_input,
            extra_arguments_input,
            options: RailsNewOptions::default(),
            error: None,
            show_error: false,
            pending_validation: None,
            content: ScrollingContent::new(cx),
            _subscriptions: subscriptions,
        }
    }

    fn options(&self, cx: &App) -> RailsNewOptions {
        RailsNewOptions {
            rails_version: self.rails_version_input.read(cx).text(cx),
            ..self.options.clone()
        }
    }

    /// The arguments for `rails`, or why the project can't be created yet.
    fn command(&self, cx: &App) -> Result<(Destination, Vec<String>), SharedString> {
        let destination = self.destination(cx).map_err(SharedString::from)?;
        let options = self.options(cx);
        if let Some(error) = options.rails_version_error() {
            return Err(error.into());
        }
        let extra_arguments = parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx))
            .map_err(SharedString::from)?;
        let arguments = options.arguments(&destination.app_name, &extra_arguments);
        Ok((destination, arguments))
    }

    fn destination(&self, cx: &App) -> Result<Destination, &'static str> {
        let app_name = self.name_input.read(cx).text(cx).trim().to_string();
        validate_app_name(&app_name)?;
        let parent_directory = parse_location(
            &self.location_input.read(cx).text(cx),
            util::paths::home_dir(),
        )?;
        Ok(Destination {
            app_name,
            parent_directory,
        })
    }

    fn set_error(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.create(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Checks the destination on disk before creating the project, because
    /// the dialog may stay open while the file system changes underneath it.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_validation.is_some() {
            return;
        }
        let (destination, arguments) = match self.command(cx) {
            Ok(command) => command,
            Err(_) => {
                self.show_error = true;
                cx.notify();
                return;
            }
        };

        let fs = self.fs.clone();
        let workspace = self.workspace.clone();
        self.pending_validation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = check_destination(fs.as_ref(), &destination).await;
            this.update_in(cx, |this, window, cx| {
                this.pending_validation = None;
                let result = result
                    .and_then(|()| run_rails_new(workspace, destination, arguments, window, cx));
                match result {
                    Ok(()) => cx.emit(DismissEvent),
                    Err(error) => this.set_error(error.to_string(), cx),
                }
            })
            .log_err();
        }));
        cx.notify();
    }

    fn browse_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Location".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(mut paths) = prompt
                .await
                .ok()
                .and_then(|result| result.log_err().flatten())
            else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.location_input.update(cx, |input, cx| {
                    input.set_text(&path.to_string_lossy(), window, cx);
                });
                this.error = None;
                cx.notify();
            })
            .log_err();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn render_choice_row<T, const COLS: usize>(
        &self,
        title: &'static str,
        description: &'static str,
        choices: [T; COLS],
        selected: T,
        label: fn(T) -> &'static str,
        apply: fn(&mut RailsNewOptions, T),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement
    where
        T: Copy + PartialEq + 'static,
    {
        let this = cx.weak_entity();
        let entries = choices
            .into_iter()
            .map(|choice| {
                let this = this.clone();
                DropdownEntry {
                    label: label(choice).into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            apply(&mut this.options, choice);
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let dropdown = settings_layout::dropdown(
            &format!("rails-new-{title}"),
            label(selected),
            entries,
            window,
            cx,
        );
        settings_layout::row(title, Some(description.into()), dropdown)
    }

    fn render_include_option(&self, option: SkipOption, cx: &Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        settings_layout::row(
            option.label(),
            None,
            Switch::new(
                option.flag(),
                (!self.options.skipped.contains(&option)).into(),
            )
            .tab_index(0isize)
            .on_click(move |state, _, cx| {
                let included = *state == ToggleState::Selected;
                this.update(cx, |this, cx| {
                    this.options.set_skipped(option, !included);
                    cx.notify();
                })
                .log_err();
            }),
        )
    }

    fn render_project_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let location_description = match self.destination(cx) {
            Ok(destination) => format!(
                "The project is created in {}.",
                destination.project_path().display()
            ),
            Err(_) => "The folder the project's folder is created in.".to_string(),
        };
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("The app's name, which also names its folder.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Location",
                Some(location_description.into()),
                h_flex()
                    .w(rems(20.))
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(self.location_input.clone()))
                    .child(
                        Button::new("browse-location", "Browse…")
                            .style(ButtonStyle::Subtle)
                            .tab_index(0isize)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.browse_location(window, cx)),
                            ),
                    ),
            ),
            settings_layout::row(
                "Rails version",
                Some("An installed version of Rails. Leave empty for the newest.".into()),
                settings_layout::text_input(&self.rails_version_input),
            ),
        ];
        settings_layout::group("Project", rows, cx)
    }

    fn render_stack_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let mut rows = vec![settings_layout::row(
            "API only",
            Some("A slimmed-down app for API backends, without views or assets.".into()),
            Switch::new("api-only", self.options.api_only.into())
                .tab_index(0isize)
                .on_click(move |state, _, cx| {
                    let api_only = *state == ToggleState::Selected;
                    this.update(cx, |this, cx| {
                        this.options.api_only = api_only;
                        cx.notify();
                    })
                    .log_err();
                }),
        )];
        if !self.options.skipped.contains(&SkipOption::ActiveRecord) {
            rows.push(self.render_choice_row(
                "Database",
                "The database the app is configured for.",
                Database::ALL,
                self.options.database,
                Database::label,
                |options, database| options.database = database,
                window,
                cx,
            ));
        }
        if !self.options.api_only {
            rows.push(self.render_choice_row(
                "JavaScript",
                "How JavaScript is bundled.",
                JavaScriptBundler::ALL,
                self.options.javascript,
                JavaScriptBundler::label,
                |options, javascript| options.javascript = javascript,
                window,
                cx,
            ));
            rows.push(self.render_choice_row(
                "CSS",
                "The CSS framework or processor.",
                CssFramework::ALL,
                self.options.css,
                CssFramework::label,
                |options, css| options.css = css,
                window,
                cx,
            ));
        }
        settings_layout::group("Stack", rows, cx)
    }

    fn render_options_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let include_rows = |options: &[SkipOption]| {
            options
                .iter()
                .filter(|option| !option.is_moot(&self.options))
                .map(|option| self.render_include_option(*option, cx))
                .collect::<Vec<_>>()
        };
        let mut tooling_rows = include_rows(&SkipOption::TOOLING);
        tooling_rows.push(settings_layout::row(
            "Dev container",
            Some("A container to develop the app in, in .devcontainer.".into()),
            settings_layout::switch(
                "devcontainer",
                self.options.devcontainer,
                cx.weak_entity(),
                |this: &mut Self, value| this.options.devcontainer = value,
            ),
        ));
        let mut items = settings_layout::group("Tooling", tooling_rows, cx);
        items.extend(settings_layout::group(
            "Frameworks",
            include_rows(&SkipOption::FRAMEWORKS),
            cx,
        ));
        items.extend(settings_layout::group(
            "Advanced",
            vec![settings_layout::row(
                "Additional arguments",
                Some(
                    "Other options for rails new, such as a template. Leave empty for none.".into(),
                ),
                settings_layout::text_input(&self.extra_arguments_input),
            )],
            cx,
        ));
        items
    }

    /// The footer shows any error, so it stays in view wherever the dialog is scrolled.
    fn render_footer(
        &self,
        can_create: bool,
        error: Option<SharedString>,
        cx: &Context<Self>,
    ) -> ModalFooter {
        ModalFooter::new()
            .start_slot::<Label>(error.map(settings_layout::error_label))
            .end_slot(
                Button::new("create", "Create")
                    .style(ButtonStyle::Subtle)
                    .disabled(!can_create || self.pending_validation.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
            )
    }
}

fn run_rails_new(
    workspace: WeakEntity<Workspace>,
    destination: Destination,
    arguments: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let command = run_in_terminal(
        &workspace,
        "rails",
        &arguments,
        destination.parent_directory.clone(),
        format!("rails new {}", destination.app_name),
        window,
        cx,
    )?;

    window
        .spawn(cx, async move |cx| {
            let result = command.await;
            workspace
                .update_in(cx, |workspace, window, cx| match result {
                    Ok(()) => {
                        let has_worktrees = workspace
                            .project()
                            .read(cx)
                            .visible_worktrees(cx)
                            .next()
                            .is_some();
                        let open_mode = if !has_worktrees {
                            OpenMode::Activate
                        } else {
                            match WorkspaceSettings::get_global(cx).default_open_behavior {
                                DefaultOpenBehavior::ExistingWindow => OpenMode::Activate,
                                DefaultOpenBehavior::NewWindow => OpenMode::NewWindow,
                            }
                        };
                        workspace
                            .open_workspace_for_paths(
                                open_mode,
                                vec![destination.project_path()],
                                window,
                                cx,
                            )
                            .detach_and_log_err(cx);
                    }
                    Err(error) => workspace.show_error(format!("{error:#}"), cx),
                })
                .log_err();
        })
        .detach();

    Ok(())
}

impl EventEmitter<DismissEvent> for NewProjectDialog {}

impl ModalView for NewProjectDialog {}

impl Focusable for NewProjectDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for NewProjectDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let command = self.command(cx);
        let can_create = command.is_ok();
        let error = self
            .error
            .clone()
            .or_else(|| command.as_ref().err().cloned().filter(|_| self.show_error));
        let mut items = self.render_project_section(cx);
        items.extend(self.render_stack_section(window, cx));
        items.extend(self.render_options_section(cx));
        let items = settings_layout::with_command_preview(
            items,
            command.map(|(_, arguments)| command_preview("rails", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsNewProjectDialog")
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
                Modal::new("rails-new-project", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("New Project")
                            .description("Creates a Rails app, with rails new.")
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(self.render_footer(can_create, error, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_preview;

    fn arguments(options: &RailsNewOptions) -> Vec<String> {
        options.arguments("blog", &[])
    }

    #[test]
    fn test_default_options_produce_minimal_command() {
        assert_eq!(arguments(&RailsNewOptions::default()), ["new", "blog"]);
    }

    #[test]
    fn test_stack_choices_become_flags() {
        let options = RailsNewOptions {
            database: Database::Postgresql,
            javascript: JavaScriptBundler::Esbuild,
            css: CssFramework::Tailwind,
            ..Default::default()
        };
        assert_eq!(
            arguments(&options),
            [
                "new",
                "blog",
                "--database=postgresql",
                "--javascript=esbuild",
                "--css=tailwind"
            ]
        );

        let options = RailsNewOptions {
            javascript: JavaScriptBundler::None,
            ..Default::default()
        };
        assert_eq!(arguments(&options), ["new", "blog", "--skip-javascript"]);
    }

    #[test]
    fn test_api_only_ignores_frontend_choices() {
        let options = RailsNewOptions {
            api_only: true,
            javascript: JavaScriptBundler::Bun,
            css: CssFramework::Bootstrap,
            ..Default::default()
        };
        assert_eq!(arguments(&options), ["new", "blog", "--api"]);
    }

    #[test]
    fn test_skips_and_extra_arguments_are_appended() {
        let mut options = RailsNewOptions::default();
        options.set_skipped(SkipOption::Test, true);
        options.set_skipped(SkipOption::Git, true);
        options.set_skipped(SkipOption::Docker, true);
        options.set_skipped(SkipOption::Docker, false);
        let extra = parse_extra_arguments("--template='my template.rb' -T").unwrap();
        assert_eq!(
            options.arguments("blog", &extra),
            [
                "new",
                "blog",
                "--skip-git",
                "--skip-test",
                "--template=my template.rb",
                "-T"
            ]
        );
    }

    #[test]
    fn test_version_devcontainer_and_moot_skips() {
        let mut options = RailsNewOptions {
            rails_version: " 8.0.2 ".to_string(),
            database: Database::Postgresql,
            api_only: true,
            devcontainer: true,
            ..Default::default()
        };
        options.set_skipped(SkipOption::ActiveRecord, true);
        options.set_skipped(SkipOption::ActionText, true);
        options.set_skipped(SkipOption::Hotwire, true);
        assert_eq!(options.rails_version_error(), None);
        assert_eq!(
            arguments(&options),
            [
                "_8.0.2_",
                "new",
                "blog",
                "--api",
                "--devcontainer",
                "--skip-active-record"
            ]
        );
        options.rails_version = "eight".to_string();
        assert_eq!(options.rails_version_error(), None);
        options.rails_version = "8..0".to_string();
        assert!(options.rails_version_error().is_some());
    }

    #[test]
    fn test_command_preview_quotes_arguments() {
        let arguments = vec![
            "new".to_string(),
            "blog".to_string(),
            "--template=my template.rb".to_string(),
        ];
        assert_eq!(
            command_preview("rails", &arguments),
            "rails new blog '--template=my template.rb'"
        );
    }

    #[test]
    fn test_parse_extra_arguments_rejects_unbalanced_quotes() {
        assert!(parse_extra_arguments("--template='oops").is_err());
        assert_eq!(parse_extra_arguments("").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn test_validate_app_name() {
        assert!(validate_app_name("blog").is_ok());
        assert!(validate_app_name("my_app-2").is_ok());
        assert!(validate_app_name("").is_err());
        assert!(validate_app_name("2fast").is_err());
        assert!(validate_app_name("my app").is_err());
        assert!(validate_app_name("../escape").is_err());
        assert!(validate_app_name("Test").is_err());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_parse_location() {
        let home = Path::new("/home/rubyist");
        assert_eq!(parse_location("~", home).unwrap(), home);
        assert_eq!(
            parse_location(" ~/code ", home).unwrap(),
            Path::new("/home/rubyist/code")
        );
        assert_eq!(
            parse_location("/srv/apps", home).unwrap(),
            Path::new("/srv/apps")
        );
        assert!(parse_location("relative/path", home).is_err());
        assert!(parse_location("   ", home).is_err());
    }
}
