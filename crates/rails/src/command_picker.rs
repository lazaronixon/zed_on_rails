use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result};
use fs::Fs;
use futures::StreamExt as _;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Task,
    WeakEntity, Window,
};
use picker::{Picker, PickerDelegate};
use ui::{ListItem, ListItemSpacing, prelude::*};
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    Database,
    generator_form::{GeneratorForm, parse_generator_help},
    run_rails_command, with_rails_project_root,
};

/// The migration tasks that take a `VERSION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationDirection {
    Up,
    Down,
}

impl MigrationDirection {
    fn task(self) -> &'static str {
        match self {
            Self::Up => "db:migrate:up",
            Self::Down => "db:migrate:down",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Up => "Choose a migration to run (db:migrate:up)…",
            Self::Down => "Choose a migration to revert (db:migrate:down)…",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Migration {
    pub version: String,
    pub name: String,
}

/// Parses a migration file name such as `20240101120000_create_users.rb`.
pub fn parse_migration_file_name(file_name: &str) -> Option<Migration> {
    let stem = file_name.strip_suffix(".rb")?;
    let (version, name) = stem.split_once('_')?;
    if version.is_empty() || !version.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    Some(Migration {
        version: version.to_string(),
        name: name.to_string(),
    })
}

/// One choice in a [`CommandPicker`].
struct CommandChoice {
    label: String,
    detail: String,
    run: ChoiceRun,
}

/// What picking a [`CommandChoice`] does.
enum ChoiceRun {
    /// Runs `bin/rails` with these arguments.
    RailsCommand(Vec<String>),
    /// Opens the form for this generator, built from its `--help`.
    OpenGeneratorForm(String),
}

/// Lists the project's migrations and runs `db:migrate:up` or `db:migrate:down`
/// with the `VERSION` of the one the user picks.
pub(crate) fn toggle_migration_picker(
    direction: MigrationDirection,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let fs = workspace.app_state().fs.clone();
            cx.spawn_in(window, async move |workspace, cx| {
                let migrations = read_migrations(fs.as_ref(), &project_root).await;
                let choices = migrations
                    .into_iter()
                    .map(|migration| CommandChoice {
                        run: ChoiceRun::RailsCommand(vec![
                            direction.task().to_string(),
                            format!("VERSION={}", migration.version),
                        ]),
                        label: migration.name,
                        detail: migration.version,
                    })
                    .collect::<Vec<_>>();

                workspace
                    .update_in(cx, |workspace, window, cx| {
                        if choices.is_empty() {
                            workspace.show_error(
                                "This project has no migrations in db/migrate.".to_string(),
                                cx,
                            );
                            return;
                        }
                        toggle_command_picker(
                            workspace,
                            direction.placeholder(),
                            choices,
                            window,
                            cx,
                        );
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Lists the migrations that have run, newest first, and runs `db:rollback`
/// with the `STEP` that reverts back through the one the user picks.
pub(crate) fn toggle_rollback_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let fs = workspace.app_state().fs.clone();
            cx.spawn_in(window, async move |workspace, cx| {
                let mut migrations = read_migrations(fs.as_ref(), &project_root).await;
                let schema_version = fs
                    .load(&project_root.join("db/schema.rb"))
                    .await
                    .ok()
                    .and_then(|contents| parse_schema_version(&contents));
                // Pending migrations are not counted by `STEP`, so leave them out.
                if let Some(schema_version) = schema_version {
                    migrations.retain(|migration| migration.version <= schema_version);
                }
                let choices = migrations
                    .into_iter()
                    .enumerate()
                    .map(|(index, migration)| {
                        let step = index + 1;
                        CommandChoice {
                            run: ChoiceRun::RailsCommand(vec![
                                "db:rollback".to_string(),
                                format!("STEP={step}"),
                            ]),
                            label: migration.name,
                            detail: format!("STEP={step}"),
                        }
                    })
                    .collect::<Vec<_>>();

                workspace
                    .update_in(cx, |workspace, window, cx| {
                        if choices.is_empty() {
                            workspace.show_error(
                                "This project has no migrations to roll back.".to_string(),
                                cx,
                            );
                            return;
                        }
                        toggle_command_picker(
                            workspace,
                            "Roll back through migration… (db:rollback STEP=n)",
                            choices,
                            window,
                            cx,
                        );
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Reads `db/migrate`, newest migration first.
async fn read_migrations(fs: &dyn Fs, project_root: &Path) -> Vec<Migration> {
    let mut migrations = Vec::new();
    if let Some(mut entries) = fs
        .read_dir(&project_root.join("db/migrate"))
        .await
        .log_err()
    {
        while let Some(entry) = entries.next().await {
            let Some(path) = entry.log_err() else {
                continue;
            };
            if let Some(migration) = path
                .file_name()
                .and_then(|file_name| file_name.to_str())
                .and_then(parse_migration_file_name)
            {
                migrations.push(migration);
            }
        }
    }
    // Versions are timestamps of equal length, so comparing them as strings orders them by time.
    migrations.sort_by(|left, right| right.version.cmp(&left.version));
    migrations
}

/// Reads the version from `ActiveRecord::Schema[8.1].define(version: 2024_01_01_120000)`.
pub fn parse_schema_version(schema: &str) -> Option<String> {
    let after_key = &schema[schema.find("define(version:")? + "define(version:".len()..];
    let version = after_key
        .trim_start()
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '_')
        .filter(|character| *character != '_')
        .collect::<String>();
    (!version.is_empty()).then_some(version)
}

/// Asks which database adapter to switch to and runs
/// `db:system:change --to=<adapter>`.
pub(crate) fn toggle_database_system_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let choices = Database::ALL
        .into_iter()
        .map(|database| CommandChoice {
            label: database.label().to_string(),
            detail: database.flag_value().to_string(),
            run: ChoiceRun::RailsCommand(vec![
                "db:system:change".to_string(),
                format!("--to={}", database.flag_value()),
            ]),
        })
        .collect();
    toggle_command_picker(
        workspace,
        "Change the database system to… (db:system:change)",
        choices,
        window,
        cx,
    );
}

/// Offers the annotations Rails looks for by default, or takes typed tags, and
/// runs `rails notes --annotations` with them.
pub(crate) fn toggle_notes_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(workspace, window, cx, |workspace, _, window, cx| {
        let choices = ["TODO", "FIXME", "OPTIMIZE"]
            .into_iter()
            .map(|annotation| CommandChoice {
                label: annotation.to_string(),
                detail: "rails notes --annotations".to_string(),
                run: ChoiceRun::RailsCommand(notes_arguments(annotation)),
            })
            .collect();
        let workspace_handle = cx.weak_entity();
        workspace.toggle_modal(window, cx, |window, cx| {
            CommandPicker::new(
                "Pick an annotation or type tags, such as HACK REVIEW… (rails notes)",
                choices,
                Some(Box::new(|tags: &str| CommandChoice {
                    label: tags.to_string(),
                    detail: "rails notes --annotations".to_string(),
                    run: ChoiceRun::RailsCommand(notes_arguments(tags)),
                })),
                workspace_handle,
                window,
                cx,
            )
        });
    });
}

/// Arguments for `rails notes --annotations` with space-separated tags.
pub fn notes_arguments(tags: &str) -> Vec<String> {
    let mut arguments = vec!["notes".to_string(), "--annotations".to_string()];
    arguments.extend(tags.split_whitespace().map(str::to_string));
    arguments
}

/// Asks for Ruby code and runs it with `rails runner`.
pub(crate) fn toggle_run_code_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(workspace, window, cx, |workspace, _, window, cx| {
        let workspace_handle = cx.weak_entity();
        workspace.toggle_modal(window, cx, |window, cx| {
            CommandPicker::new(
                "Type Ruby code to run… (rails runner)",
                Vec::new(),
                Some(Box::new(|code: &str| CommandChoice {
                    label: code.to_string(),
                    detail: "rails runner".to_string(),
                    run: ChoiceRun::RailsCommand(vec!["runner".to_string(), code.to_string()]),
                })),
                workspace_handle,
                window,
                cx,
            )
        });
    });
}

/// Lists the Ruby files in `script/` and runs `rails runner` with the one the
/// user picks.
pub(crate) fn toggle_run_script_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let fs = workspace.app_state().fs.clone();
            cx.spawn_in(window, async move |workspace, cx| {
                let mut scripts = Vec::new();
                let mut directories = vec![project_root.join("script")];
                while let Some(directory) = directories.pop() {
                    let Ok(mut entries) = fs.read_dir(&directory).await else {
                        continue;
                    };
                    while let Some(entry) = entries.next().await {
                        let Some(path) = entry.log_err() else {
                            continue;
                        };
                        if fs.is_dir(&path).await {
                            directories.push(path);
                        } else if path.extension().is_some_and(|extension| extension == "rb")
                            && let Ok(relative_path) = path.strip_prefix(&project_root)
                        {
                            scripts.push(relative_path.to_string_lossy().into_owned());
                        }
                    }
                }
                scripts.sort();
                let choices = scripts
                    .into_iter()
                    .map(|script| CommandChoice {
                        run: ChoiceRun::RailsCommand(vec!["runner".to_string(), script.clone()]),
                        label: script,
                        detail: "rails runner".to_string(),
                    })
                    .collect::<Vec<_>>();

                workspace
                    .update_in(cx, |workspace, window, cx| {
                        if choices.is_empty() {
                            workspace.show_error(
                                "This project has no Ruby scripts in script/.".to_string(),
                                cx,
                            );
                            return;
                        }
                        toggle_command_picker(
                            workspace,
                            "Choose a script to run… (rails runner)",
                            choices,
                            window,
                            cx,
                        );
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// One generator listed by `rails generate`.
#[derive(Debug, PartialEq)]
pub struct Generator {
    pub name: String,
    /// The heading it is listed under, such as `Rails` or `ActiveRecord`.
    pub group: String,
}

/// Reads the generators from the output of `rails generate`, which lists them
/// under unindented `Group:` headings after "Please choose a generator below.".
pub fn parse_generators(output: &str) -> Vec<Generator> {
    let mut generators = Vec::new();
    let mut group = None;
    let lines = output
        .lines()
        .skip_while(|line| !line.starts_with("Please choose a generator"))
        .skip(1);
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(char::is_whitespace) {
            group = line.strip_suffix(':').map(str::to_string);
        } else if let Some(group) = &group {
            generators.push(Generator {
                name: line.trim().to_string(),
                group: group.clone(),
            });
        }
    }
    generators
}

/// Lists the generators the project's `rails generate` reports. Picking one
/// opens a form built from its `--help`.
pub(crate) fn toggle_generate_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        |workspace, project_root, window, cx| {
            let output = rails_output(workspace, project_root, vec!["generate".to_string()], cx);
            cx.spawn_in(window, async move |workspace, cx| {
                let output = output.await;
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let generators = match output {
                            Ok(output) => parse_generators(&output),
                            Err(error) => {
                                workspace.show_error(format!("{error:#}"), cx);
                                return;
                            }
                        };
                        if generators.is_empty() {
                            workspace.show_error(
                                "`rails generate` listed no generators.".to_string(),
                                cx,
                            );
                            return;
                        }
                        let choices = generators
                            .into_iter()
                            .map(|generator| CommandChoice {
                                run: ChoiceRun::OpenGeneratorForm(generator.name.clone()),
                                label: generator.name,
                                detail: generator.group,
                            })
                            .collect();
                        toggle_command_picker(workspace, "Generate…", choices, window, cx);
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Opens a form for a generator, built from what its `--help` says it takes.
pub(crate) fn toggle_generator_form(
    workspace: &mut Workspace,
    generator: impl Into<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let generator = generator.into();
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let output = rails_output(
                workspace,
                project_root,
                vec![
                    "generate".to_string(),
                    generator.clone(),
                    "--help".to_string(),
                ],
                cx,
            );
            cx.spawn_in(window, async move |workspace, cx| {
                let output = output.await;
                workspace
                    .update_in(cx, |workspace, window, cx| match output {
                        Ok(output) => {
                            let help = parse_generator_help(&generator, &output);
                            let workspace_handle = cx.weak_entity();
                            workspace.toggle_modal(window, cx, |window, cx| {
                                GeneratorForm::new(workspace_handle, generator, help, window, cx)
                            });
                        }
                        Err(error) => workspace.show_error(format!("{error:#}"), cx),
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Runs `bin/rails` with `arguments` in the background, with the project's
/// shell environment, and returns what it printed.
fn rails_output(
    workspace: &Workspace,
    project_root: PathBuf,
    arguments: Vec<String>,
    cx: &mut App,
) -> Task<Result<String>> {
    let environment = workspace
        .project()
        .read(cx)
        .environment()
        .clone()
        .update(cx, |environment, cx| {
            environment.directory_environment(project_root.as_path().into(), cx)
        });
    cx.background_spawn(async move {
        let environment = environment.await.unwrap_or_default();
        let command = format!("rails {}", arguments.join(" "));
        let output = util::command::new_command(project_root.join("bin/rails"))
            .args(&arguments)
            .envs(environment)
            .current_dir(&project_root)
            .output()
            .await
            .with_context(|| format!("Failed to run `{command}`"))?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })
}

fn toggle_command_picker(
    workspace: &mut Workspace,
    placeholder: &'static str,
    choices: Vec<CommandChoice>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace_handle = cx.weak_entity();
    workspace.toggle_modal(window, cx, |window, cx| {
        CommandPicker::new(placeholder, choices, None, workspace_handle, window, cx)
    });
}

type TypedChoiceFor = Box<dyn Fn(&str) -> CommandChoice>;

struct CommandPicker {
    picker: Entity<Picker<CommandPickerDelegate>>,
}

impl CommandPicker {
    fn new(
        placeholder: impl Into<SharedString>,
        choices: Vec<CommandChoice>,
        typed_choice_for: Option<TypedChoiceFor>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = CommandPickerDelegate {
            command_picker: cx.weak_entity(),
            workspace,
            placeholder: placeholder.into(),
            matches: (0..choices.len()).collect(),
            choices,
            typed_choice_for,
            typed_choice: None,
            selected_index: 0,
        };
        let picker = cx.new(|cx| Picker::uniform_list(delegate, window, cx));
        Self { picker }
    }
}

impl Render for CommandPicker {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().w(rems(34.)).child(self.picker.clone())
    }
}

impl Focusable for CommandPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.picker.focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for CommandPicker {}

impl ModalView for CommandPicker {}

struct CommandPickerDelegate {
    command_picker: WeakEntity<CommandPicker>,
    workspace: WeakEntity<Workspace>,
    placeholder: SharedString,
    choices: Vec<CommandChoice>,
    /// Indices into `choices` that match the query.
    matches: Vec<usize>,
    /// Builds a choice from the typed query, listed after the matches.
    typed_choice_for: Option<TypedChoiceFor>,
    typed_choice: Option<CommandChoice>,
    selected_index: usize,
}

impl CommandPickerDelegate {
    fn choice_at(&self, index: usize) -> Option<&CommandChoice> {
        match self.matches.get(index) {
            Some(choice_index) => self.choices.get(*choice_index),
            None if index == self.matches.len() => self.typed_choice.as_ref(),
            None => None,
        }
    }
}

impl PickerDelegate for CommandPickerDelegate {
    type ListItem = ListItem;

    fn name() -> &'static str {
        "rails command picker"
    }

    fn placeholder_text(&self, _window: &mut Window, _cx: &mut App) -> Arc<str> {
        self.placeholder.as_ref().into()
    }

    fn no_matches_text(&self, _window: &mut Window, _cx: &mut App) -> Option<SharedString> {
        Some("Nothing matches.".into())
    }

    fn match_count(&self) -> usize {
        self.matches.len() + usize::from(self.typed_choice.is_some())
    }

    fn selected_index(&self) -> usize {
        self.selected_index
    }

    fn set_selected_index(
        &mut self,
        index: usize,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) {
        self.selected_index = index;
    }

    fn update_matches(
        &mut self,
        query: String,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) -> Task<()> {
        let typed = query.trim();
        let query = typed.to_lowercase();
        self.matches = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                choice.label.to_lowercase().contains(&query)
                    || choice.detail.to_lowercase().contains(&query)
            })
            .map(|(index, _)| index)
            .collect();
        self.typed_choice = self
            .typed_choice_for
            .as_ref()
            .filter(|_| !typed.is_empty())
            .map(|typed_choice_for| typed_choice_for(typed));
        self.selected_index = 0;
        Task::ready(())
    }

    fn confirm(&mut self, _secondary: bool, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(choice) = self.choice_at(self.selected_index) else {
            return;
        };
        match &choice.run {
            ChoiceRun::RailsCommand(arguments) => {
                let arguments = arguments.clone();
                self.dismissed(window, cx);
                self.workspace
                    .update(cx, |workspace, cx| {
                        run_rails_command(workspace, arguments, window, cx)
                    })
                    .log_err();
            }
            ChoiceRun::OpenGeneratorForm(generator) => {
                let generator = generator.clone();
                let workspace = self.workspace.clone();
                self.dismissed(window, cx);
                // Deferred so this picker is closed before the next one opens.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            toggle_generator_form(workspace, generator, window, cx)
                        })
                        .log_err();
                });
            }
        }
    }

    fn dismissed(&mut self, _window: &mut Window, cx: &mut Context<Picker<Self>>) {
        self.command_picker
            .update(cx, |_, cx| cx.emit(DismissEvent))
            .log_err();
    }

    fn render_match(
        &self,
        index: usize,
        selected: bool,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) -> Option<Self::ListItem> {
        let choice = self.choice_at(index)?;
        Some(
            ListItem::new(index)
                .inset(true)
                .spacing(ListItemSpacing::Sparse)
                .toggle_state(selected)
                .child(
                    h_flex()
                        .gap_2()
                        .child(Label::new(choice.label.clone()))
                        .child(
                            Label::new(choice.detail.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_migration_file_name() {
        assert_eq!(
            parse_migration_file_name("20240101120000_create_users.rb"),
            Some(Migration {
                version: "20240101120000".to_string(),
                name: "create_users".to_string(),
            })
        );
        assert_eq!(parse_migration_file_name("schema.rb"), None);
        assert_eq!(
            parse_migration_file_name("20240101120000_create_users.sql"),
            None
        );
        assert_eq!(parse_migration_file_name("_create_users.rb"), None);
        assert_eq!(parse_migration_file_name(".keep"), None);
    }

    #[test]
    fn test_parse_generators() {
        let help = "Usage:\n  bin/rails generate GENERATOR [args] [options]\n\nGeneral options:\n  -h, [--help]     # Print generator's options and usage\n\nPlease choose a generator below.\n\nRails:\n  controller\n  model\n\nActiveRecord:\n  active_record:multi_db\n";
        assert_eq!(
            parse_generators(help),
            [
                Generator {
                    name: "controller".to_string(),
                    group: "Rails".to_string(),
                },
                Generator {
                    name: "model".to_string(),
                    group: "Rails".to_string(),
                },
                Generator {
                    name: "active_record:multi_db".to_string(),
                    group: "ActiveRecord".to_string(),
                },
            ]
        );
        assert_eq!(parse_generators("Usage:\n  -h, [--help]\n"), []);
    }

    #[test]
    fn test_notes_arguments() {
        assert_eq!(
            notes_arguments(" HACK  REVIEW "),
            ["notes", "--annotations", "HACK", "REVIEW"]
        );
        assert_eq!(notes_arguments("TODO"), ["notes", "--annotations", "TODO"]);
    }

    #[test]
    fn test_parse_schema_version() {
        assert_eq!(
            parse_schema_version(
                "ActiveRecord::Schema[8.1].define(version: 2024_01_01_120000) do\nend\n"
            ),
            Some("20240101120000".to_string())
        );
        assert_eq!(
            parse_schema_version("ActiveRecord::Schema.define(version: 0) do\nend\n"),
            Some("0".to_string())
        );
        assert_eq!(parse_schema_version("# empty"), None);
    }
}
