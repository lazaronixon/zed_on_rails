mod command_picker;
mod generate_authentication;
mod generate_controller;
mod generate_model;
mod new_project;
mod routes_wizard;
mod test_tasks;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use anyhow::{Result, anyhow};
use gpui::{App, Context, PromptLevel, Task, TaskExt as _, WeakEntity, Window};
use task::{HideStrategy, RevealStrategy, RevealTarget, SaveStrategy, SpawnInTerminal, TaskId};
use util::ResultExt as _;
use workspace::{ModalView, OpenOptions, Workspace};

pub use command_picker::{Migration, MigrationDirection, parse_migration_file_name};
pub use generate_authentication::{
    AUTHENTICATION_CONCERN_PATH, AuthenticationGeneratorOptions, locked_rails_version,
};
pub use generate_controller::{ControllerGeneratorOptions, controller_file_path};
pub use generate_model::{
    AttributeType, ModelAttribute, ModelGenerator, ModelGeneratorOptions, ModelIndex,
    model_file_path,
};
pub use new_project::{CssFramework, Database, JavaScriptBundler, RailsNewOptions, SkipOption};
pub use routes_wizard::RoutesOptions;
use routes_wizard::RoutesWizard;

pub fn init(cx: &mut App) {
    test_tasks::init(cx);
    cx.observe_new(|workspace: &mut Workspace, _window, _cx| {
        workspace
            .register_action(
                |workspace, _: &zed_actions::rails::NewProject, window, cx| {
                    new_project::NewProjectWizard::toggle(workspace, window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::GenerateController, window, cx| {
                    toggle_generator_wizard(
                        workspace,
                        window,
                        cx,
                        generate_controller::GenerateControllerWizard::new,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::GenerateModel, window, cx| {
                    toggle_generator_wizard(
                        workspace,
                        window,
                        cx,
                        generate_model::GenerateModelWizard::new_model,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::GenerateResource, window, cx| {
                    toggle_generator_wizard(
                        workspace,
                        window,
                        cx,
                        generate_model::GenerateModelWizard::new_resource,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::GenerateScaffold, window, cx| {
                    toggle_generator_wizard(
                        workspace,
                        window,
                        cx,
                        generate_model::GenerateModelWizard::new_scaffold,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::GenerateAuthentication, window, cx| {
                    toggle_generator_wizard(
                        workspace,
                        window,
                        cx,
                        generate_authentication::GenerateAuthenticationWizard::new,
                    );
                },
            )
            .register_action(|workspace, _: &zed_actions::rails::Server, window, cx| {
                start_server(workspace, window, cx);
            })
            // Each console opens in a new tab, so running one again doesn't
            // end a session that is still in use.
            .register_action(|workspace, _: &zed_actions::rails::Console, window, cx| {
                run_interactive_command(workspace, "console", true, window, cx);
            })
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseConsole, window, cx| {
                    run_interactive_command(workspace, "dbconsole", true, window, cx);
                },
            )
            .register_action(|workspace, _: &zed_actions::rails::RunCode, window, cx| {
                command_picker::toggle_run_code_picker(workspace, window, cx);
            })
            .register_action(|workspace, _: &zed_actions::rails::RunScript, window, cx| {
                command_picker::toggle_run_script_picker(workspace, window, cx);
            })
            .register_action(|workspace, _: &zed_actions::rails::Boot, window, cx| {
                run_rails_command(workspace, vec!["boot".to_string()], window, cx);
            })
            .register_action(|workspace, _: &zed_actions::rails::Routes, window, cx| {
                toggle_generator_wizard(workspace, window, cx, |workspace, _, window, cx| {
                    RoutesWizard::new(workspace, window, cx)
                });
            })
            .register_action(|workspace, _: &zed_actions::rails::About, window, cx| {
                run_rails_command(workspace, vec!["about".to_string()], window, cx);
            })
            .register_action(
                |workspace, _: &zed_actions::rails::Initializers, window, cx| {
                    run_rails_command(workspace, vec!["initializers".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::Middleware, window, cx| {
                    run_rails_command(workspace, vec!["middleware".to_string()], window, cx);
                },
            )
            .register_action(|workspace, _: &zed_actions::rails::Stats, window, cx| {
                run_rails_command(workspace, vec!["stats".to_string()], window, cx);
            })
            .register_action(|workspace, _: &zed_actions::rails::TimeZones, window, cx| {
                run_rails_command(workspace, vec!["time:zones:all".to_string()], window, cx);
            })
            .register_action(
                |workspace, _: &zed_actions::rails::AssetsPrecompile, window, cx| {
                    run_rails_command(workspace, vec!["assets:precompile".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::AssetsClean, window, cx| {
                    run_rails_command(workspace, vec!["assets:clean".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::AssetsClobber, window, cx| {
                    run_rails_command(workspace, vec!["assets:clobber".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::AssetsReveal, window, cx| {
                    run_rails_command(workspace, vec!["assets:reveal".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::AssetsRevealFull, window, cx| {
                    run_rails_command(
                        workspace,
                        vec!["assets:reveal:full".to_string()],
                        window,
                        cx,
                    );
                },
            )
            .register_action(|workspace, _: &zed_actions::rails::Notes, window, cx| {
                run_rails_command(workspace, vec!["notes".to_string()], window, cx);
            })
            .register_action(
                |workspace, _: &zed_actions::rails::NotesByAnnotation, window, cx| {
                    command_picker::toggle_notes_picker(workspace, window, cx);
                },
            )
            .register_action(|workspace, _: &zed_actions::rails::TmpClear, window, cx| {
                run_rails_command(workspace, vec!["tmp:clear".to_string()], window, cx);
            })
            .register_action(
                |workspace, _: &zed_actions::rails::TmpCacheClear, window, cx| {
                    run_rails_command(workspace, vec!["tmp:cache:clear".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::TmpSocketsClear, window, cx| {
                    run_rails_command(workspace, vec!["tmp:sockets:clear".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::TmpScreenshotsClear, window, cx| {
                    run_rails_command(
                        workspace,
                        vec!["tmp:screenshots:clear".to_string()],
                        window,
                        cx,
                    );
                },
            )
            .register_action(|workspace, _: &zed_actions::rails::TmpCreate, window, cx| {
                run_rails_command(workspace, vec!["tmp:create".to_string()], window, cx);
            })
            .register_action(|workspace, _: &zed_actions::rails::Secret, window, cx| {
                run_rails_command(workspace, vec!["secret".to_string()], window, cx);
            })
            .register_action(
                |workspace, _: &zed_actions::rails::CredentialsEdit, window, cx| {
                    run_interactive_command(workspace, "credentials:edit", true, window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::CredentialsShow, window, cx| {
                    run_rails_command(workspace, vec!["credentials:show".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseCreate, window, cx| {
                    run_rails_command(workspace, vec!["db:create".to_string()], window, cx);
                },
            )
            .register_action(
                |_workspace, _: &zed_actions::rails::DatabaseDrop, window, cx| {
                    run_rails_command_after_confirmation(
                        vec!["db:drop".to_string()],
                        "Drop the database?",
                        "This runs `rails db:drop`, which deletes the development and test \
                         databases and all of their data.",
                        "Drop Database",
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseCreateAll, window, cx| {
                    run_rails_command(workspace, vec!["db:create:all".to_string()], window, cx);
                },
            )
            .register_action(
                |_workspace, _: &zed_actions::rails::DatabaseDropAll, window, cx| {
                    run_rails_command_after_confirmation(
                        vec!["db:drop:all".to_string()],
                        "Drop all databases?",
                        "This runs `rails db:drop:all`, which deletes every local database \
                         in config/database.yml and all of their data.",
                        "Drop All Databases",
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseMigrate, window, cx| {
                    run_rails_command(workspace, vec!["db:migrate".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseMigrateUp, window, cx| {
                    command_picker::toggle_migration_picker(
                        MigrationDirection::Up,
                        workspace,
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseMigrateDown, window, cx| {
                    command_picker::toggle_migration_picker(
                        MigrationDirection::Down,
                        workspace,
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseVersion, window, cx| {
                    run_rails_command(workspace, vec!["db:version".to_string()], window, cx);
                },
            )
            .register_action(
                |_workspace, _: &zed_actions::rails::DatabaseFixturesLoad, window, cx| {
                    run_rails_command_after_confirmation(
                        vec!["db:fixtures:load".to_string()],
                        "Load the fixtures?",
                        "This runs `rails db:fixtures:load`, which deletes the existing rows in \
                         every table that has a fixture file before loading the fixtures.",
                        "Load Fixtures",
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseSystemChange, window, cx| {
                    with_rails_project_root(workspace, window, cx, |workspace, _, window, cx| {
                        command_picker::toggle_database_system_picker(workspace, window, cx);
                    });
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseEncryptionInit, window, cx| {
                    run_rails_command(
                        workspace,
                        vec!["db:encryption:init".to_string()],
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseRollback, window, cx| {
                    run_rails_command(workspace, vec!["db:rollback".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseRollbackSteps, window, cx| {
                    command_picker::toggle_rollback_picker(workspace, window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::RunAllTests, window, cx| {
                    test_tasks::run_all_tests(workspace, window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseMigrateStatus, window, cx| {
                    run_rails_command(workspace, vec!["db:migrate:status".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseMigrateRedo, window, cx| {
                    run_rails_command(workspace, vec!["db:migrate:redo".to_string()], window, cx);
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseSchemaDump, window, cx| {
                    run_rails_command(workspace, vec!["db:schema:dump".to_string()], window, cx);
                },
            )
            .register_action(
                |_workspace, _: &zed_actions::rails::DatabaseSchemaLoad, window, cx| {
                    run_rails_command_after_confirmation(
                        vec!["db:schema:load".to_string()],
                        "Load the schema?",
                        "This runs `rails db:schema:load`, which recreates every table from \
                         db/schema.rb, so all existing data is lost.",
                        "Load Schema",
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |_workspace, _: &zed_actions::rails::DatabaseReset, window, cx| {
                    run_rails_command_after_confirmation(
                        vec!["db:reset".to_string()],
                        "Reset the database?",
                        "This runs `rails db:reset`, which drops the database and sets it up \
                         again from db/schema.rb and the seeds, so all existing data is lost.",
                        "Reset Database",
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |_workspace, _: &zed_actions::rails::DatabaseSeedReplant, window, cx| {
                    run_rails_command_after_confirmation(
                        vec!["db:seed:replant".to_string()],
                        "Replant the seeds?",
                        "This runs `rails db:seed:replant`, which empties every table in the \
                         database and then runs the seeds, so all existing data is lost.",
                        "Replant Seeds",
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |_workspace, _: &zed_actions::rails::DatabaseSetup, window, cx| {
                    run_rails_command_after_confirmation(
                        vec!["db:setup".to_string()],
                        "Set up the database?",
                        "This runs `rails db:setup`, which creates the database, loads \
                         db/schema.rb and runs the seeds. Loading the schema recreates every \
                         table, so data in an existing database is lost.",
                        "Set Up Database",
                        window,
                        cx,
                    );
                },
            )
            .register_action(
                |workspace, _: &zed_actions::rails::DatabaseSeed, window, cx| {
                    run_rails_command(workspace, vec!["db:seed".to_string()], window, cx);
                },
            );
    })
    .detach();
}

fn class_name_segments(name: &str) -> Vec<&str> {
    name.split("::")
        .flat_map(|segment| segment.split('/'))
        .collect()
}

fn validate_class_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("Enter a name.");
    }
    for segment in class_name_segments(name) {
        let Some(first_character) = segment.chars().next() else {
            return Err("Separate namespaces with :: or /, without empty parts.");
        };
        if !first_character.is_ascii_alphabetic() {
            return Err("Each part of the name must start with a letter.");
        }
        if !segment
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err("Use only letters, numbers and underscores, with :: or / for namespaces.");
        }
    }
    Ok(())
}

/// Checks a Ruby method-style name such as a controller action or an attribute.
fn is_method_name(name: &str) -> bool {
    let mut characters = name.chars();
    let starts_validly = characters
        .next()
        .is_some_and(|character| character.is_ascii_lowercase() || character == '_');
    starts_validly
        && characters.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
        })
}

fn parse_actions(text: &str) -> Result<Vec<String>, &'static str> {
    let mut actions: Vec<String> = Vec::new();
    for action in text
        .split(|character: char| character.is_whitespace() || character == ',')
        .filter(|action| !action.is_empty())
    {
        if !is_method_name(action) {
            return Err("Actions must be lowercase method names, like index or show_all.");
        }
        if !actions.iter().any(|existing| existing == action) {
            actions.push(action.to_string());
        }
    }
    Ok(actions)
}

fn underscore(word: &str) -> String {
    let characters: Vec<char> = word.chars().collect();
    let mut result = String::with_capacity(word.len() + 4);
    for (index, &character) in characters.iter().enumerate() {
        if character.is_ascii_uppercase() {
            let previous = index.checked_sub(1).and_then(|index| characters.get(index));
            let next = characters.get(index + 1);
            let starts_word = match previous {
                Some(previous) if previous.is_ascii_lowercase() || previous.is_ascii_digit() => {
                    true
                }
                // The last capital of an acronym starts a new word: "HTTPRequests" -> "http_requests".
                Some(previous) if previous.is_ascii_uppercase() => {
                    next.is_some_and(|next| next.is_ascii_lowercase())
                }
                _ => false,
            };
            if starts_word && !result.ends_with('_') {
                result.push('_');
            }
            result.push(character.to_ascii_lowercase());
        } else {
            result.push(character);
        }
    }
    result
}

/// Turns a class name like `Admin::UserProfile` into the relative file path
/// Rails uses for it, `admin/user_profile`, with `suffix` appended to the file name.
fn class_file_path(directory: &str, name: &str, suffix: &str) -> PathBuf {
    let segments: Vec<String> = class_name_segments(name)
        .into_iter()
        .map(underscore)
        .collect();
    let mut path = PathBuf::from(directory);
    if let Some((last, namespaces)) = segments.split_last() {
        path.extend(namespaces);
        path.push(format!("{last}{suffix}"));
    }
    path
}

/// Opens a generator wizard for the first open folder that is a Rails
/// application, or explains why it can't.
fn toggle_generator_wizard<V: ModalView>(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    build: impl FnOnce(WeakEntity<Workspace>, PathBuf, &mut Window, &mut Context<V>) -> V + 'static,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let workspace_handle = cx.weak_entity();
            workspace.toggle_modal(window, cx, |window, cx| {
                build(workspace_handle, project_root, window, cx)
            });
        },
    );
}

/// Starts `bin/rails server`. It always runs in the same terminal tab, so
/// running this again restarts the server rather than starting a second one
/// that would fail on the port the first one holds.
fn start_server(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    run_interactive_command(workspace, "server", false, window, cx);
}

/// Runs a `bin/rails` command the user works in until they quit it, such as
/// the server or a console, in a terminal tab.
fn run_interactive_command(
    workspace: &mut Workspace,
    subcommand: &'static str,
    use_new_terminal: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let arguments = [subcommand.to_string()];
            let command = match spawn_command(
                workspace,
                "bin/rails",
                &arguments,
                project_root,
                format!("rails {subcommand}"),
                use_new_terminal,
                window,
                cx,
            ) {
                Ok(command) => command,
                Err(error) => {
                    workspace.show_error(format!("{error:#}"), cx);
                    return;
                }
            };
            // Quitting with Ctrl-C or Ctrl-D can exit with a failure status, so
            // only a failure to start the command at all is worth reporting.
            cx.spawn(async move |_, _| {
                if let Some(Err(error)) = command.await {
                    log::error!("Failed to run `rails {subcommand}`: {error:#}");
                }
            })
            .detach();
        },
    );
}

/// Runs a `bin/rails` command that deletes data, once the user confirms,
/// since it can't be undone.
fn run_rails_command_after_confirmation(
    arguments: Vec<String>,
    message: &str,
    detail: &str,
    confirm_label: &str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let answer = window.prompt(
        PromptLevel::Warning,
        message,
        Some(detail),
        &[confirm_label, "Cancel"],
        cx,
    );
    cx.spawn_in(window, async move |workspace, cx| {
        if answer.await.log_err() != Some(0) {
            return;
        }
        workspace
            .update_in(cx, |workspace, window, cx| {
                run_rails_command(workspace, arguments, window, cx);
            })
            .log_err();
    })
    .detach();
}

/// Runs a one-off `bin/rails` command, such as `db:create`, in a new terminal
/// tab and reports a failure as an error.
fn run_rails_command(
    workspace: &mut Workspace,
    arguments: Vec<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let label = command_preview("rails", &arguments);
            let command = match spawn_command(
                workspace,
                "bin/rails",
                &arguments,
                project_root,
                label.clone(),
                true,
                window,
                cx,
            ) {
                Ok(command) => command,
                Err(error) => {
                    workspace.show_error(format!("{error:#}"), cx);
                    return;
                }
            };
            cx.spawn(async move |workspace, cx| {
                if let Err(error) = command_outcome(&label, command.await) {
                    workspace
                        .update(cx, |workspace, cx| {
                            workspace.show_error(format!("{error:#}"), cx)
                        })
                        .log_err();
                }
            })
            .detach();
        },
    );
}

/// Runs `then` with the first visible worktree that is a Rails app (has a
/// `bin/rails` file), or tells the user that no Rails project is open.
fn with_rails_project_root(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    then: impl FnOnce(&mut Workspace, PathBuf, &mut Window, &mut Context<Workspace>) + 'static,
) {
    if !workspace.project().read(cx).is_local() {
        workspace.show_error(
            "Rails commands can only run in a local project.".to_string(),
            cx,
        );
        return;
    }
    let roots: Vec<PathBuf> = workspace
        .project()
        .read(cx)
        .visible_worktrees(cx)
        .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
        .collect();
    let fs = workspace.app_state().fs.clone();

    cx.spawn_in(window, async move |workspace, cx| {
        let mut project_root = None;
        for root in roots {
            if let Ok(Some(metadata)) = fs.metadata(&root.join("bin/rails")).await
                && !metadata.is_dir
            {
                project_root = Some(root);
                break;
            }
        }
        workspace
            .update_in(cx, |workspace, window, cx| match project_root {
                Some(project_root) => then(workspace, project_root, window, cx),
                None => workspace.show_error(
                    "Open a Rails project (a folder with bin/rails) to run Rails commands."
                        .to_string(),
                    cx,
                ),
            })
            .log_err();
    })
    .detach();
}

/// Runs `bin/rails generate …` in the project's terminal and, once it
/// succeeds, opens `file_to_open` if the generator actually created it.
fn run_generator(
    workspace: WeakEntity<Workspace>,
    project_root: &Path,
    label: String,
    arguments: &[String],
    file_to_open: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let command = run_in_terminal(
        &workspace,
        "bin/rails",
        arguments,
        project_root.to_path_buf(),
        label,
        window,
        cx,
    )?;

    window
        .spawn(cx, async move |cx| {
            if let Err(error) = command.await {
                workspace
                    .update(cx, |workspace, cx| {
                        workspace.show_error(format!("{error:#}"), cx)
                    })
                    .log_err();
                return;
            }
            let Some(path) = file_to_open else {
                return;
            };
            let Some(fs) = workspace
                .read_with(cx, |workspace, _| workspace.app_state().fs.clone())
                .log_err()
            else {
                return;
            };
            // Rails can name the file differently than predicted (for example by
            // singularizing a model name), and opening a missing path would create it.
            if !matches!(fs.metadata(&path).await, Ok(Some(_))) {
                return;
            }
            workspace
                .update_in(cx, |workspace, window, cx| {
                    workspace
                        .open_abs_path(path, OpenOptions::default(), window, cx)
                        .detach_and_log_err(cx);
                })
                .log_err();
        })
        .detach();

    Ok(())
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

fn command_preview(program: &str, arguments: &[String]) -> String {
    let quoted = quote_arguments(arguments).unwrap_or_else(|_| arguments.to_vec());
    format!("{program} {}", quoted.join(" "))
}

/// Runs a Rails command in a new terminal tab, so its output stays visible,
/// and resolves once the command has exited successfully.
fn run_in_terminal(
    workspace: &WeakEntity<Workspace>,
    program: &str,
    arguments: &[String],
    cwd: PathBuf,
    label: String,
    window: &mut Window,
    cx: &mut App,
) -> Result<impl Future<Output = Result<()>> + 'static> {
    let spawn_task = workspace.update(cx, |workspace, cx| {
        spawn_command(
            workspace,
            program,
            arguments,
            cwd,
            label.clone(),
            true,
            window,
            cx,
        )
    })??;

    Ok(async move { command_outcome(&label, spawn_task.await) })
}

fn command_outcome(label: &str, outcome: Option<Result<ExitStatus>>) -> Result<()> {
    match outcome {
        Some(Ok(status)) if status.success() => Ok(()),
        Some(Ok(status)) => Err(anyhow!("`{label}` failed ({status}).")),
        Some(Err(error)) => Err(error.context(format!("Failed to run `{label}`"))),
        None => Err(anyhow!(
            "`{label}` did not finish. Check the terminal for details."
        )),
    }
}

/// Spawns `program` in a terminal tab. With `use_new_terminal` unset, running
/// the same command again replaces the tab it last ran in.
fn spawn_command(
    workspace: &mut Workspace,
    program: &str,
    arguments: &[String],
    cwd: PathBuf,
    label: String,
    use_new_terminal: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Result<Task<Option<Result<ExitStatus>>>> {
    let quoted_arguments = quote_arguments(arguments)?;
    let command_label = command_preview(program, arguments);
    let cwd = Some(cwd);
    let shell = workspace
        .project()
        .read(cx)
        .terminal_settings(&cwd, cx)
        .shell
        .clone();
    let spawn_in_terminal = SpawnInTerminal {
        id: TaskId(format!("rails: {command_label}")),
        full_label: command_label.clone(),
        label,
        command: Some(program.to_string()),
        args: quoted_arguments,
        command_label,
        cwd,
        env: Default::default(),
        use_new_terminal,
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
    Ok(workspace.spawn_in_terminal(spawn_in_terminal, window, cx))
}
