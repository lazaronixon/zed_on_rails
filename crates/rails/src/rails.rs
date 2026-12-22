mod association_dialog;
mod attachment_dialog;
mod attribute_dialog;
mod broadcast_dialog;
mod bundle_add_dialog;
mod callback_dialog;
mod command_picker;
mod composed_of_dialog;
mod controller_generator_dialog;
mod delegated_type_dialog;
mod encryption_dialog;
mod enum_dialog;
mod generator_form;
mod migration_generator_dialog;
mod model_callbacks_dialog;
mod model_generator_dialog;
mod nested_attributes_dialog;
mod new_project;
mod normalization_dialog;
mod rich_text_dialog;
mod routes_dialog;
mod scope_dialog;
mod secure_password_dialog;
mod secure_token_dialog;
mod serialize_dialog;
mod settings_layout;
mod store_dialog;
mod test_tasks;
mod token_for_dialog;
mod validation_dialog;

use std::future::Future;
use std::path::PathBuf;
use std::process::ExitStatus;

use anyhow::{Result, anyhow};
use gpui::{App, Context, PromptLevel, Task, WeakEntity, Window};
use task::{HideStrategy, RevealStrategy, RevealTarget, SaveStrategy, SpawnInTerminal, TaskId};
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use bundle_add_dialog::BundleAddDialog;
pub use bundle_add_dialog::{BundleAddOptions, GemGroup};
pub use command_picker::{Migration, MigrationDirection, parse_migration_file_name};
pub use new_project::{CssFramework, Database, JavaScriptBundler, RailsNewOptions, SkipOption};
use routes_dialog::RoutesDialog;
pub use routes_dialog::RoutesOptions;

pub fn init(cx: &mut App) {
    test_tasks::init(cx);
    cx.observe_new(|workspace: &mut Workspace, _window, _cx| {
        register_kamal_actions(workspace);
        workspace
            .register_action(
                |workspace, _: &zed_actions::rails::NewProject, window, cx| {
                    new_project::NewProjectDialog::toggle(workspace, window, cx);
                },
            )
            .register_action(|workspace, _: &zed_actions::rails::Generate, window, cx| {
                command_picker::toggle_generate_picker(workspace, window, cx);
            })
            .register_action(|workspace, _: &zed_actions::rails::InsertCode, window, cx| {
                command_picker::toggle_insert_code_picker(workspace, window, cx);
            })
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
                toggle_dialog(workspace, window, cx, |workspace, _, window, cx| {
                    RoutesDialog::new(workspace, window, cx)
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
            .register_action(|workspace, _: &zed_actions::bundle::Install, window, cx| {
                run_bundle_command(workspace, vec!["install".to_string()], window, cx);
            })
            .register_action(|_, _: &zed_actions::bundle::Update, window, cx| {
                after_confirmation(
                    "Update all gems?",
                    "bundle update updates every gem to the newest version the Gemfile allows and rewrites Gemfile.lock.",
                    "Update",
                    window,
                    cx,
                    |workspace, window, cx| {
                        run_bundle_command(workspace, vec!["update".to_string()], window, cx)
                    },
                );
            })
            .register_action(|workspace, _: &zed_actions::bundle::UpdateGems, window, cx| {
                command_picker::toggle_bundle_update_picker(workspace, window, cx);
            })
            .register_action(|workspace, _: &zed_actions::bundle::Add, window, cx| {
                toggle_dialog(workspace, window, cx, |workspace, _, window, cx| {
                    BundleAddDialog::new(workspace, window, cx)
                });
            })
            .register_action(|workspace, _: &zed_actions::bundle::Open, window, cx| {
                command_picker::toggle_bundle_open_picker(workspace, window, cx);
            })
            .register_action(|workspace, _: &zed_actions::bundle::Remove, window, cx| {
                command_picker::toggle_bundle_remove_picker(workspace, window, cx);
            })
            .register_action(|workspace, _: &zed_actions::bundle::Outdated, window, cx| {
                run_bundle_command(workspace, vec!["outdated".to_string()], window, cx);
            })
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

/// Opens a dialog for the first open folder that is a Rails
/// application, or explains why it can't.
fn toggle_dialog<V: ModalView>(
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
    after_confirmation(
        message,
        detail,
        confirm_label,
        window,
        cx,
        move |workspace, window, cx| run_rails_command(workspace, arguments, window, cx),
    );
}

/// Asks the user to confirm with a warning prompt, then runs `then`.
fn after_confirmation(
    message: &str,
    detail: &str,
    confirm_label: &str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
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
            .update_in(cx, |workspace, window, cx| then(workspace, window, cx))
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
    run_project_command(workspace, "bin/rails", "rails", arguments, window, cx);
}

fn register_kamal_actions(workspace: &mut Workspace) {
    fn run(
        arguments: &'static [&'static str],
    ) -> impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) {
        move |workspace, window, cx| {
            run_kamal_command(workspace, arguments, window, cx);
        }
    }

    fn run_after_confirmation(
        arguments: &'static [&'static str],
        message: &'static str,
        detail: &'static str,
        confirm_label: &'static str,
    ) -> impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) {
        move |_, window, cx| {
            after_confirmation(
                message,
                detail,
                confirm_label,
                window,
                cx,
                |workspace, window, cx| run_kamal_command(workspace, arguments, window, cx),
            );
        }
    }

    macro_rules! register {
        ($action:ident, $handler:expr) => {{
            let handler = $handler;
            workspace.register_action(
                move |workspace, _: &zed_actions::kamal::$action, window, cx| {
                    handler(workspace, window, cx)
                },
            );
        }};
    }

    register!(
        Setup,
        run_after_confirmation(
            &["setup"],
            "Set up the servers?",
            "kamal setup installs Docker on the servers, boots the accessories and deploys the app.",
            "Set Up",
        )
    );
    register!(Deploy, run(&["deploy"]));
    register!(Redeploy, run(&["redeploy"]));
    register!(
        Console,
        run(&[
            "app",
            "exec",
            "--interactive",
            "--reuse",
            "bin/rails console"
        ])
    );
    register!(
        DatabaseConsole,
        run(&[
            "app",
            "exec",
            "--interactive",
            "--reuse",
            "bin/rails dbconsole --include-password",
        ])
    );
    register!(
        Shell,
        run(&["app", "exec", "--interactive", "--reuse", "bash"])
    );
    register!(Logs, run(&["app", "logs", "-f"]));
    register!(Details, run(&["details"]));
    register!(Containers, run(&["app", "containers"]));
    register!(Version, run(&["app", "version"]));
    register!(Audit, run(&["audit"]));
    register!(LockStatus, run(&["lock", "status"]));
    register!(
        Config,
        run_after_confirmation(
            &["config"],
            "Show the configuration?",
            "kamal config prints the combined configuration, secrets included, in the terminal.",
            "Show",
        )
    );
    register!(AppBoot, run(&["app", "boot"]));
    register!(AppStart, run(&["app", "start"]));
    register!(
        AppStop,
        run_after_confirmation(
            &["app", "stop"],
            "Stop the app?",
            "kamal app stop stops the app container on the servers, so the app stops serving requests.",
            "Stop",
        )
    );
    register!(
        Maintenance,
        run_after_confirmation(
            &["app", "maintenance"],
            "Put the app in maintenance mode?",
            "kamal app maintenance shows a maintenance page instead of the app until Live Mode is run.",
            "Maintenance Mode",
        )
    );
    register!(Live, run(&["app", "live"]));
    register!(
        LockRelease,
        run_after_confirmation(
            &["lock", "release"],
            "Release the deploy lock?",
            "Release it only when no deploy is running; another deploy could start while one is in progress.",
            "Release",
        )
    );
    register!(Prune, run(&["prune", "all"]));
    register!(RegistryLogin, run(&["registry", "login"]));
    register!(
        Remove,
        run_after_confirmation(
            &["remove"],
            "Remove the app from the servers?",
            "kamal remove removes the proxy, app, accessories and their data from the servers.",
            "Remove",
        )
    );
}

/// Runs a `kamal` command, such as `deploy`, with the Rails project's
/// `bin/kamal` in a new terminal tab.
fn run_kamal_command(
    workspace: &mut Workspace,
    arguments: &[&str],
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let arguments = arguments
        .iter()
        .map(|argument| argument.to_string())
        .collect();
    run_project_command(workspace, "bin/kamal", "kamal", arguments, window, cx);
}

/// Runs a `bundle` command, such as `install`, in the Rails project's
/// directory in a new terminal tab and reports a failure as an error.
fn run_bundle_command(
    workspace: &mut Workspace,
    arguments: Vec<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    run_project_command(workspace, "bundle", "bundle", arguments, window, cx);
}

/// Runs `program` in the Rails project's directory in a new terminal tab,
/// labelled with `display_name` and the arguments.
fn run_project_command(
    workspace: &mut Workspace,
    program: &'static str,
    display_name: &'static str,
    arguments: Vec<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let label = command_preview(display_name, &arguments);
            let command = match spawn_command(
                workspace,
                program,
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
