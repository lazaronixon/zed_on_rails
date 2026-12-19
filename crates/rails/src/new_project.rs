use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use fs::Fs;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, PathPromptOptions,
    Render, Task, TaskExt as _, WeakEntity, Window,
};
use settings::{DefaultOpenBehavior, Settings as _};
use task::{HideStrategy, RevealStrategy, RevealTarget, SaveStrategy, SpawnInTerminal, TaskId};
use ui::{
    Checkbox, KeyBinding, Modal, ModalFooter, ModalHeader, Section, SwitchField, ToggleButtonGroup,
    ToggleButtonGroupStyle, ToggleButtonSimple, prelude::*,
};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, OpenMode, Workspace, WorkspaceSettings};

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

    fn flag_value(self) -> &'static str {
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
    ActionMailbox,
    ActionText,
    ActiveStorage,
    ActionCable,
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

    pub const FRAMEWORKS: [Self; 8] = [
        Self::Test,
        Self::SystemTest,
        Self::Solid,
        Self::ActionMailbox,
        Self::ActionText,
        Self::ActiveStorage,
        Self::ActionCable,
        Self::Jbuilder,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Git => "Skip Git",
            Self::Docker => "Skip Dockerfile",
            Self::Kamal => "Skip Kamal",
            Self::Thruster => "Skip Thruster",
            Self::Ci => "Skip CI",
            Self::Rubocop => "Skip RuboCop",
            Self::Brakeman => "Skip Brakeman",
            Self::Bundle => "Skip bundle install",
            Self::Test => "Skip tests",
            Self::SystemTest => "Skip system tests",
            Self::Solid => "Skip Solid Cache/Queue/Cable",
            Self::ActionMailbox => "Skip Action Mailbox",
            Self::ActionText => "Skip Action Text",
            Self::ActiveStorage => "Skip Active Storage",
            Self::ActionCable => "Skip Action Cable",
            Self::Jbuilder => "Skip Jbuilder",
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
            Self::ActionMailbox => "--skip-action-mailbox",
            Self::ActionText => "--skip-action-text",
            Self::ActiveStorage => "--skip-active-storage",
            Self::ActionCable => "--skip-action-cable",
            Self::Jbuilder => "--skip-jbuilder",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RailsNewOptions {
    pub database: Database,
    pub javascript: JavaScriptBundler,
    pub css: CssFramework,
    pub api_only: bool,
    pub skipped: BTreeSet<SkipOption>,
}

impl RailsNewOptions {
    /// Arguments to pass to the `rails` executable, unquoted.
    ///
    /// Defaults are left out so that the generated command also works with
    /// older Rails versions that do not know about newer flags.
    pub fn arguments(&self, app_name: &str, extra_arguments: &[String]) -> Vec<String> {
        let mut arguments = vec!["new".to_string(), app_name.to_string()];

        if self.database != Database::default() {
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

        arguments.extend(self.skipped.iter().map(|option| option.flag().to_string()));
        arguments.extend(extra_arguments.iter().cloned());
        arguments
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
        return Err("Enter a name for the application.");
    };
    if !first_character.is_ascii_alphabetic() {
        return Err("The application name must start with a letter.");
    }
    if !name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return Err("Use only letters, numbers, underscores and dashes.");
    }
    if RESERVED_APP_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
        return Err("This name is reserved by Rails.");
    }
    Ok(())
}

fn parse_location(text: &str, home_directory: &Path) -> Result<PathBuf, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Choose where to create the project.");
    }
    let path = if text == "~" {
        home_directory.to_path_buf()
    } else if let Some(relative) = text.strip_prefix("~/") {
        home_directory.join(relative)
    } else {
        PathBuf::from(text)
    };
    if !path.is_absolute() {
        return Err("The location must be an absolute path.");
    }
    Ok(path)
}

fn parse_extra_arguments(text: &str) -> Result<Vec<String>, &'static str> {
    shlex::split(text).ok_or("The additional arguments have unbalanced quotes.")
}

fn quote_arguments(arguments: &[String]) -> Result<Vec<String>> {
    arguments
        .iter()
        .map(|argument| {
            shlex::try_quote(argument)
                .map(|quoted| quoted.into_owned())
                .map_err(|error| anyhow!("cannot quote argument {argument:?}: {error}"))
        })
        .collect()
}

fn command_preview(arguments: &[String]) -> String {
    let quoted = quote_arguments(arguments).unwrap_or_else(|_| arguments.to_vec());
    format!("rails {}", quoted.join(" "))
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WizardStep {
    Project,
    Stack,
    Options,
}

impl WizardStep {
    const COUNT: usize = 3;

    fn number(self) -> usize {
        match self {
            Self::Project => 1,
            Self::Stack => 2,
            Self::Options => 3,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Project => "Name and location",
            Self::Stack => "Stack",
            Self::Options => "Options and review",
        }
    }

    fn previous(self) -> Option<Self> {
        match self {
            Self::Project => None,
            Self::Stack => Some(Self::Project),
            Self::Options => Some(Self::Stack),
        }
    }
}

pub(crate) struct NewProjectWizard {
    workspace: WeakEntity<Workspace>,
    fs: Arc<dyn Fs>,
    focus_handle: FocusHandle,
    step: WizardStep,
    name_input: Entity<InputField>,
    location_input: Entity<InputField>,
    extra_arguments_input: Entity<InputField>,
    options: RailsNewOptions,
    error: Option<SharedString>,
    pending_validation: Option<Task<()>>,
}

impl NewProjectWizard {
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
        let name_input =
            cx.new(|cx| InputField::new(window, cx, "my_app").label("Application name"));
        let location_input = cx.new(|cx| {
            let input = InputField::new(window, cx, "~/Projects").label("Location");
            input.set_text(&util::paths::home_dir().to_string_lossy(), window, cx);
            input
        });
        let extra_arguments_input = cx.new(|cx| {
            InputField::new(window, cx, "--template=https://example.com/template.rb")
                .label("Additional arguments")
        });

        Self {
            workspace,
            fs,
            focus_handle: cx.focus_handle(),
            step: WizardStep::Project,
            name_input,
            location_input,
            extra_arguments_input,
            options: RailsNewOptions::default(),
            error: None,
            pending_validation: None,
        }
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

    fn set_step(&mut self, step: WizardStep, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.error = None;
        let focus_handle = self.focus_handle(cx);
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.go_forward(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.step.previous() {
            self.set_step(previous, window, cx);
        }
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_validation.is_some() {
            return;
        }
        match self.step {
            WizardStep::Project => self.validate_then(window, cx, |this, _, window, cx| {
                this.set_step(WizardStep::Stack, window, cx)
            }),
            WizardStep::Stack => self.set_step(WizardStep::Options, window, cx),
            WizardStep::Options => self.create(window, cx),
        }
    }

    /// Checks the destination on disk before continuing, because the wizard
    /// may stay open while the file system changes underneath it.
    fn validate_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_valid: impl FnOnce(&mut Self, Destination, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let destination = match self.destination(cx) {
            Ok(destination) => destination,
            Err(error) => {
                if self.step != WizardStep::Project {
                    self.set_step(WizardStep::Project, window, cx);
                }
                self.set_error(error, cx);
                return;
            }
        };

        let fs = self.fs.clone();
        self.pending_validation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = check_destination(fs.as_ref(), &destination).await;
            this.update_in(cx, |this, window, cx| {
                this.pending_validation = None;
                match result {
                    Ok(()) => on_valid(this, destination, window, cx),
                    Err(error) => {
                        if this.step != WizardStep::Project {
                            this.set_step(WizardStep::Project, window, cx);
                        }
                        this.set_error(error.to_string(), cx);
                    }
                }
            })
            .log_err();
        }));
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let extra_arguments =
            match parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx)) {
                Ok(arguments) => arguments,
                Err(error) => {
                    self.set_error(error, cx);
                    return;
                }
            };

        let options = self.options.clone();
        let workspace = self.workspace.clone();
        self.validate_then(window, cx, move |this, destination, window, cx| {
            let arguments = options.arguments(&destination.app_name, &extra_arguments);
            match run_rails_new(workspace, destination, arguments, window, cx) {
                Ok(()) => cx.emit(DismissEvent),
                Err(error) => this.set_error(error.to_string(), cx),
            }
        });
    }

    fn browse_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Location".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(mut paths) = prompt.await.ok().and_then(|result| result.log_err().flatten())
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

    fn render_choice_group<T, const COLS: usize>(
        &self,
        group_name: &'static str,
        choices: [T; COLS],
        selected: T,
        label: fn(T) -> &'static str,
        apply: fn(&mut RailsNewOptions, T),
        cx: &Context<Self>,
    ) -> impl IntoElement
    where
        T: Copy + PartialEq + 'static,
    {
        let this = cx.weak_entity();
        let selected_index = choices
            .iter()
            .position(|choice| *choice == selected)
            .unwrap_or_default();
        let buttons = choices.map(|choice| {
            let this = this.clone();
            ToggleButtonSimple::new(label(choice), move |_, _, cx| {
                this.update(cx, |this, cx| {
                    apply(&mut this.options, choice);
                    cx.notify();
                })
                .log_err();
            })
            .selected(choice == selected)
        });

        v_flex()
            .gap_1()
            .child(Label::new(group_name).size(LabelSize::Small))
            .child(
                ToggleButtonGroup::single_row(group_name, buttons)
                    .style(ToggleButtonGroupStyle::Outlined)
                    .label_size(LabelSize::Small)
                    .selected_index(selected_index)
                    .full_width(),
            )
    }

    fn render_skip_option(&self, option: SkipOption, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        Checkbox::new(option.flag(), self.options.skipped.contains(&option).into())
            .label(option.label())
            .label_size(LabelSize::Small)
            .on_click(move |state, _, cx| {
                this.update(cx, |this, cx| {
                    this.options.set_skipped(option, state.selected());
                    cx.notify();
                })
                .log_err();
            })
    }

    fn render_project_step(&self, cx: &Context<Self>) -> Section {
        let destination_hint = match self.destination(cx) {
            Ok(destination) => format!(
                "The project will be created in {}",
                destination.project_path().display()
            ),
            Err(_) => "The project folder is named after the application.".to_string(),
        };

        Section::new()
            .child(self.name_input.clone())
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .items_end()
                    .child(div().flex_1().child(self.location_input.clone()))
                    .child(
                        Button::new("browse-location", "Browse…")
                            .style(ButtonStyle::Outlined)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_location(window, cx)
                            })),
                    ),
            )
            .child(
                Label::new(destination_hint)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
    }

    fn render_stack_step(&self, cx: &Context<Self>) -> Section {
        let this = cx.weak_entity();
        Section::new()
            .child(
                SwitchField::new(
                    "api-only",
                    Some("API only"),
                    Some("Generate a slimmed-down app for API backends, without views or assets.".into()),
                    self.options.api_only,
                    move |state, _, cx| {
                        this.update(cx, |this, cx| {
                            this.options.api_only = state.selected();
                            cx.notify();
                        })
                        .log_err();
                    },
                ),
            )
            .child(self.render_choice_group(
                "Database",
                Database::ALL,
                self.options.database,
                Database::label,
                |options, database| options.database = database,
                cx,
            ))
            .when(!self.options.api_only, |section| {
                section
                    .child(self.render_choice_group(
                        "JavaScript",
                        JavaScriptBundler::ALL,
                        self.options.javascript,
                        JavaScriptBundler::label,
                        |options, javascript| options.javascript = javascript,
                        cx,
                    ))
                    .child(self.render_choice_group(
                        "CSS",
                        CssFramework::ALL,
                        self.options.css,
                        CssFramework::label,
                        |options, css| options.css = css,
                        cx,
                    ))
            })
    }

    fn render_options_step(&self, cx: &Context<Self>) -> Section {
        let app_name = self.name_input.read(cx).text(cx);
        let app_name = app_name.trim();
        let app_name = if app_name.is_empty() {
            "my_app"
        } else {
            app_name
        };
        let extra_arguments = parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx))
            .unwrap_or_default();
        let preview = command_preview(&self.options.arguments(app_name, &extra_arguments));

        Section::new()
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_4()
                    .child(
                        v_flex().flex_1().gap_1().children(
                            SkipOption::TOOLING
                                .into_iter()
                                .map(|option| self.render_skip_option(option, cx)),
                        ),
                    )
                    .child(
                        v_flex().flex_1().gap_1().children(
                            SkipOption::FRAMEWORKS
                                .into_iter()
                                .map(|option| self.render_skip_option(option, cx)),
                        ),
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
                            .child(
                                Label::new(preview)
                                    .buffer_font(cx)
                                    .size(LabelSize::Small),
                            ),
                    ),
            )
    }

    fn render_footer(&self, cx: &Context<Self>) -> ModalFooter {
        let is_last_step = self.step == WizardStep::Options;
        let forward_label = if is_last_step { "Create" } else { "Next" };

        ModalFooter::new()
            .start_slot::<Button>(self.step.previous().map(|_| {
                Button::new("back", "Back").on_click(cx.listener(|this, _, window, cx| {
                    this.go_back(window, cx)
                }))
            }))
            .end_slot(
                Button::new("forward", forward_label)
                    .style(ButtonStyle::Filled)
                    .disabled(self.pending_validation.is_some())
                    .key_binding(
                        KeyBinding::for_action_in(&menu::Confirm, &self.focus_handle, cx)
                            .size(rems_from_px(12_f32)),
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
                    ),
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
    let quoted_arguments = quote_arguments(&arguments)?;
    let command_label = command_preview(&arguments);
    let spawn_task = workspace.update(cx, |workspace, cx| {
        let cwd = Some(destination.parent_directory.clone());
        let shell = workspace
            .project()
            .read(cx)
            .terminal_settings(&cwd, cx)
            .shell
            .clone();
        let spawn_in_terminal = SpawnInTerminal {
            id: TaskId(format!("rails-new-{}", destination.app_name)),
            full_label: command_label.clone(),
            label: format!("rails new {}", destination.app_name),
            command: Some("rails".to_string()),
            args: quoted_arguments,
            command_label,
            cwd,
            env: Default::default(),
            use_new_terminal: true,
            allow_concurrent_runs: true,
            reveal: RevealStrategy::Always,
            reveal_target: RevealTarget::Dock,
            hide: HideStrategy::Never,
            shell,
            show_summary: true,
            show_command: true,
            show_rerun: false,
            save: SaveStrategy::None,
        };
        workspace.spawn_in_terminal(spawn_in_terminal, window, cx)
    })?;

    window
        .spawn(cx, async move |cx| {
            let result = match spawn_task.await {
                Some(Ok(status)) if status.success() => Ok(()),
                Some(Ok(status)) => Err(anyhow!("`rails new` failed ({status}).")),
                Some(Err(error)) => Err(error.context("Failed to run `rails new`")),
                None => Err(anyhow!(
                    "`rails new` did not finish. Check the terminal for details."
                )),
            };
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

impl EventEmitter<DismissEvent> for NewProjectWizard {}

impl ModalView for NewProjectWizard {}

impl Focusable for NewProjectWizard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.step {
            WizardStep::Project => self.name_input.read(cx).focus_handle(cx),
            WizardStep::Stack | WizardStep::Options => self.focus_handle.clone(),
        }
    }
}

impl Render for NewProjectWizard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = match self.step {
            WizardStep::Project => self.render_project_step(cx),
            WizardStep::Stack => self.render_stack_step(cx),
            WizardStep::Options => self.render_options_step(cx),
        }
        .when_some(self.error.clone(), |section, error| {
            section.child(Label::new(error).size(LabelSize::Small).color(Color::Error))
        });

        v_flex()
            .key_context("RailsNewProjectWizard")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .elevation_3(cx)
            .w(rems(38.))
            .child(
                Modal::new("rails-new-project", None)
                    .header(
                        ModalHeader::new()
                            .headline("New Project")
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
    fn test_command_preview_quotes_arguments() {
        let arguments = vec![
            "new".to_string(),
            "blog".to_string(),
            "--template=my template.rb".to_string(),
        ];
        assert_eq!(
            command_preview(&arguments),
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
        assert_eq!(parse_location("/srv/apps", home).unwrap(), Path::new("/srv/apps"));
        assert!(parse_location("relative/path", home).is_err());
        assert!(parse_location("   ", home).is_err());
    }
}
