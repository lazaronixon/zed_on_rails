mod generate_authentication;
mod generate_controller;
mod generate_model;
mod new_project;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use anyhow::{Result, anyhow};
use gpui::{App, Context, Task, TaskExt as _, WeakEntity, Window};
use task::{HideStrategy, RevealStrategy, RevealTarget, SaveStrategy, SpawnInTerminal, TaskId};
use util::ResultExt as _;
use workspace::{ModalView, OpenOptions, Workspace};

pub use generate_authentication::{
    AUTHENTICATION_CONCERN_PATH, AuthenticationGeneratorOptions, locked_rails_version,
};
pub use generate_controller::{ControllerGeneratorOptions, controller_file_path};
pub use generate_model::{
    AttributeType, ModelAttribute, ModelGenerator, ModelGeneratorOptions, ModelIndex,
    model_file_path,
};
pub use new_project::{CssFramework, Database, JavaScriptBundler, RailsNewOptions, SkipOption};

pub fn init(cx: &mut App) {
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
            });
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
    with_rails_project_root(
        workspace,
        window,
        cx,
        |workspace, project_root, window, cx| {
            let arguments = ["server".to_string()];
            let server = match spawn_command(
                workspace,
                "bin/rails",
                &arguments,
                project_root,
                "rails server".to_string(),
                false,
                window,
                cx,
            ) {
                Ok(server) => server,
                Err(error) => {
                    workspace.show_error(format!("{error:#}"), cx);
                    return;
                }
            };
            // Stopping the server with Ctrl-C exits with a failure status, so
            // only a failure to start it at all is worth reporting.
            cx.spawn(async move |_, _| {
                if let Some(Err(error)) = server.await {
                    log::error!("Failed to run `rails server`: {error:#}");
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

    Ok(async move {
        match spawn_task.await {
            Some(Ok(status)) if status.success() => Ok(()),
            Some(Ok(status)) => Err(anyhow!("`{label}` failed ({status}).")),
            Some(Err(error)) => Err(error.context(format!("Failed to run `{label}`"))),
            None => Err(anyhow!(
                "`{label}` did not finish. Check the terminal for details."
            )),
        }
    })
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
