use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result};
use editor::Editor;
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
    association_dialog::AssociationDialog,
    attachment_dialog::AttachmentDialog,
    attribute_dialog::AttributeDialog,
    broadcast_dialog::BroadcastDialog,
    callback_dialog::CallbackDialog,
    composed_of_dialog::ComposedOfDialog,
    controller_generator_dialog::ControllerGeneratorDialog,
    delegated_type_dialog::DelegatedTypeDialog,
    destroy_dialog::DestroyDialog,
    encryption_dialog::EncryptionDialog,
    enum_dialog::EnumDialog,
    generator_form::{GeneratorForm, parse_generator_help},
    kamal::kamal_target,
    migration_generator_dialog::MigrationGeneratorDialog,
    model_callbacks_dialog::ModelCallbacksDialog,
    model_generator_dialog::{ModelGenerator, ModelGeneratorDialog},
    nested_attributes_dialog::NestedAttributesDialog,
    normalization_dialog::NormalizationDialog,
    rich_text_dialog::RichTextDialog,
    run_bundle_command, run_interactive_command, run_kamal_command, run_rails_command,
    scope_dialog::ScopeDialog,
    secure_password_dialog::SecurePasswordDialog,
    secure_token_dialog::SecureTokenDialog,
    serialize_dialog::SerializeDialog,
    store_dialog::StoreDialog,
    token_for_dialog::TokenForDialog,
    validation_dialog::ValidationDialog,
    with_rails_project_root,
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
    /// Runs `bundle` with these arguments.
    BundleCommand(Vec<String>),
    /// Runs `bin/kamal` with these arguments.
    KamalCommand(Vec<String>),
    /// Asks for a command to run in this accessory's container.
    OpenKamalAccessoryExec(String),
    /// Runs `bin/rails` with these arguments in a terminal the user works in,
    /// a new one or the one the server uses.
    RailsInteractive {
        arguments: Vec<String>,
        new_terminal: bool,
    },
    /// Asks for the text this Rails command takes.
    OpenRailsInput(RailsInput),
    /// Lists the database tasks, to run in this environment.
    OpenDatabaseTasks(String),
    /// Opens the dialog that removes what this generator made.
    OpenDestroyDialog(String),
    /// Opens this address in the browser.
    OpenUrl(String),
    /// Typed text that can't run; its detail says why.
    Unavailable,
    /// Opens this gem's installed source in a new window.
    OpenGem(String),
    /// Opens the form for this generator, built from its `--help`.
    OpenGeneratorForm(String),
    /// Opens a dialog on the workspace.
    OpenDialog(fn(&mut Workspace, &mut Window, &mut Context<Workspace>)),
}

/// Lists the kinds of code Insert Code… can write; picking one opens its dialog.
pub(crate) fn toggle_insert_code_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if workspace.active_item_as::<Editor>(cx).is_none() {
        workspace.show_error("Open a file to insert code into.".to_string(), cx);
        return;
    }
    let choices = vec![
        CommandChoice {
            label: "Active Record Validations".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(ValidationDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Callbacks".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(CallbackDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Associations".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(AssociationDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Scope".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(ScopeDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Enum".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(EnumDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Secure Token".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(SecureTokenDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Encryption".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(EncryptionDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Nested Attributes".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(NestedAttributesDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Token For".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(TokenForDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Serialize".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(SerializeDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Store".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(StoreDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Delegated Type".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(DelegatedTypeDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Composed Of".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(ComposedOfDialog::toggle),
        },
        CommandChoice {
            label: "Active Model Attributes".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(AttributeDialog::toggle),
        },
        CommandChoice {
            label: "Active Model Callbacks".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(ModelCallbacksDialog::toggle),
        },
        CommandChoice {
            label: "Active Model Validations".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(ValidationDialog::toggle_active_model),
        },
        CommandChoice {
            label: "Active Model Secure Password".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(SecurePasswordDialog::toggle),
        },
        CommandChoice {
            label: "Active Model Normalization".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(NormalizationDialog::toggle),
        },
        CommandChoice {
            label: "Active Storage Attachment".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(AttachmentDialog::toggle),
        },
        CommandChoice {
            label: "Action Text Rich Text".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(RichTextDialog::toggle),
        },
        CommandChoice {
            label: "Turbo Broadcast".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(BroadcastDialog::toggle),
        },
    ];
    toggle_command_picker(workspace, "Insert Code…", choices, window, cx);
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

/// Lists the gems the Gemfile depends on, or takes typed gem names, and runs
/// `bundle update` with them.
pub(crate) fn toggle_bundle_update_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    toggle_bundle_gem_picker(
        workspace,
        "Pick a gem or type gem names to update… (bundle update)",
        "update",
        window,
        cx,
    );
}

/// Lists every gem in the bundle, dependencies included, and opens the
/// chosen one's source in a new window.
pub(crate) fn toggle_bundle_open_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    toggle_bundle_spec_picker(
        workspace,
        "Pick a gem to open its source… (bundle open)",
        "bundle open",
        |gem| ChoiceRun::OpenGem(gem.to_string()),
        window,
        cx,
    );
}

/// A picker over every gem in `Gemfile.lock`, dependencies included, that
/// also takes a typed gem name, and runs `run_for` with the chosen gem.
fn toggle_bundle_spec_picker(
    workspace: &mut Workspace,
    placeholder: &'static str,
    detail: &'static str,
    run_for: fn(&str) -> ChoiceRun,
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
                let gems = fs
                    .load(&project_root.join("Gemfile.lock"))
                    .await
                    .map(|lockfile| parse_lockfile_specs(&lockfile))
                    .unwrap_or_default();
                let choices = gems
                    .into_iter()
                    .map(|(gem, version)| CommandChoice {
                        run: run_for(&gem),
                        label: gem,
                        detail: version,
                    })
                    .collect();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                placeholder,
                                choices,
                                Some(Box::new(move |gem: &str| CommandChoice {
                                    label: gem.trim().to_string(),
                                    detail: detail.to_string(),
                                    run: run_for(gem.trim()),
                                })),
                                workspace_handle,
                                window,
                                cx,
                            )
                        });
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Finds where a gem is installed with `bundle info --path` and opens that
/// folder in a new window, the way `bundle open` would in `$EDITOR`.
fn open_gem(
    workspace: &mut Workspace,
    gem: String,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let output = project_output(
                workspace,
                PathBuf::from("bundle"),
                "bundle",
                project_root,
                vec!["info".to_string(), "--path".to_string(), gem.clone()],
                true,
                cx,
            );
            let app_state = workspace.app_state().clone();
            cx.spawn_in(window, async move |workspace, cx| {
                let result = async {
                    let output = output.await?;
                    let path = output
                        .lines()
                        .map(str::trim)
                        .rfind(|line| !line.is_empty())
                        .map(PathBuf::from)
                        .with_context(|| format!("Bundler didn't say where {gem} is installed."))?;
                    cx.update(|_, cx| {
                        workspace::open_paths(
                            &[path],
                            app_state,
                            workspace::OpenOptions {
                                open_mode: workspace::OpenMode::NewWindow,
                                add_dirs_to_sidebar: false,
                                ..Default::default()
                            },
                            cx,
                        )
                    })?
                    .await?;
                    anyhow::Ok(())
                }
                .await;
                if let Err(error) = result {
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

/// Every gem a `Gemfile.lock` resolves, with its version, sorted by name.
/// Specs are the lines indented four spaces under a source's `specs:`.
pub fn parse_lockfile_specs(lockfile: &str) -> Vec<(String, String)> {
    let mut specs = Vec::new();
    for line in lockfile.lines() {
        let Some(spec) = line.strip_prefix("    ") else {
            continue;
        };
        if spec.starts_with(' ') {
            continue;
        }
        let mut parts = spec.splitn(2, ' ');
        let Some(name) = parts.next() else {
            continue;
        };
        let version = parts
            .next()
            .unwrap_or_default()
            .trim_matches(|character| character == '(' || character == ')')
            .to_string();
        specs.push((name.to_string(), version));
    }
    specs.sort();
    specs.dedup_by(|a, b| a.0 == b.0);
    specs
}

/// Lists the gems the Gemfile depends on, or takes typed gem names, and
/// removes them from the Gemfile with `bundle remove`.
pub(crate) fn toggle_bundle_remove_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    toggle_bundle_gem_picker(
        workspace,
        "Pick a gem or type gem names to remove… (bundle remove)",
        "remove",
        window,
        cx,
    );
}

/// A picker over the Gemfile's gems that also takes typed gem names, and
/// runs `bundle <subcommand>` with the chosen ones.
fn toggle_bundle_gem_picker(
    workspace: &mut Workspace,
    placeholder: &'static str,
    subcommand: &'static str,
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
                let gems = fs
                    .load(&project_root.join("Gemfile.lock"))
                    .await
                    .map(|lockfile| parse_lockfile_dependencies(&lockfile))
                    .unwrap_or_default();
                let choices = gems
                    .into_iter()
                    .map(|gem| CommandChoice {
                        run: ChoiceRun::BundleCommand(bundle_arguments(subcommand, &gem)),
                        label: gem,
                        detail: format!("bundle {subcommand}"),
                    })
                    .collect();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                placeholder,
                                choices,
                                Some(Box::new(move |gems: &str| CommandChoice {
                                    label: gems.to_string(),
                                    detail: format!("bundle {subcommand}"),
                                    run: ChoiceRun::BundleCommand(bundle_arguments(
                                        subcommand, gems,
                                    )),
                                })),
                                workspace_handle,
                                window,
                                cx,
                            )
                        });
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Arguments for `bundle <subcommand>`, with the typed text split like a shell would.
pub fn bundle_arguments(subcommand: &str, text: &str) -> Vec<String> {
    let mut arguments = vec![subcommand.to_string()];
    match shlex::split(text) {
        Some(words) => arguments.extend(words),
        None => arguments.extend(text.split_whitespace().map(str::to_string)),
    }
    arguments
}

/// The gems listed under `DEPENDENCIES` in a `Gemfile.lock`, which are the
/// ones the Gemfile names, without their version requirements.
pub fn parse_lockfile_dependencies(lockfile: &str) -> Vec<String> {
    let mut gems = Vec::new();
    let mut in_dependencies = false;
    for line in lockfile.lines() {
        if !line.starts_with(' ') {
            in_dependencies = line.trim() == "DEPENDENCIES";
            continue;
        }
        if in_dependencies && let Some(name) = line.split_whitespace().next() {
            // A trailing `!` marks a gem that comes from a git or path source.
            gems.push(name.trim_end_matches('!').to_string());
        }
    }
    gems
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
    toggle_generator_picker(false, workspace, window, cx);
}

/// Lists the same generators as Generate…; picking one opens a dialog that
/// removes what it made, with `rails destroy`.
pub(crate) fn toggle_destroy_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    toggle_generator_picker(true, workspace, window, cx);
}

fn toggle_generator_picker(
    destroy: bool,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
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
                                run: if destroy {
                                    ChoiceRun::OpenDestroyDialog(generator.name.clone())
                                } else {
                                    ChoiceRun::OpenGeneratorForm(generator.name.clone())
                                },
                                label: generator.name,
                                detail: String::new(),
                            })
                            .collect();
                        let placeholder = if destroy { "Destroy…" } else { "Generate…" };
                        toggle_command_picker(workspace, placeholder, choices, window, cx);
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Opens the dialog made for a generator, or else a form built from what its
/// `--help` says it takes.
fn toggle_generator_form(
    workspace: &mut Workspace,
    generator: String,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace_handle = cx.weak_entity();
    match generator.as_str() {
        "controller" => {
            workspace.toggle_modal(window, cx, |window, cx| {
                ControllerGeneratorDialog::new(workspace_handle, window, cx)
            });
            return;
        }
        "migration" => {
            workspace.toggle_modal(window, cx, |window, cx| {
                MigrationGeneratorDialog::new(workspace_handle, window, cx)
            });
            return;
        }
        _ => {}
    }
    if let Some(model_generator) = ModelGenerator::from_name(&generator) {
        workspace.toggle_modal(window, cx, |window, cx| {
            ModelGeneratorDialog::new(model_generator, workspace_handle, window, cx)
        });
        return;
    }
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

/// The `kamal accessory` commands that take an accessory name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AccessoryCommand {
    Boot,
    Reboot,
    Restart,
    Start,
    Stop,
    Details,
    Logs,
    Exec,
    Remove,
}

impl AccessoryCommand {
    fn subcommand(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::Reboot => "reboot",
            Self::Restart => "restart",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Details => "details",
            Self::Logs => "logs",
            Self::Exec => "exec",
            Self::Remove => "remove",
        }
    }

    fn choice_run(self, name: &str) -> ChoiceRun {
        if self == Self::Exec {
            ChoiceRun::OpenKamalAccessoryExec(name.to_string())
        } else {
            ChoiceRun::KamalCommand(self.arguments(name))
        }
    }

    /// Whether Kamal takes `all` in place of a name for this command.
    fn accepts_all(self) -> bool {
        matches!(
            self,
            Self::Boot | Self::Reboot | Self::Details | Self::Remove
        )
    }

    fn arguments(self, name: &str) -> Vec<String> {
        let mut arguments = vec![
            "accessory".to_string(),
            self.subcommand().to_string(),
            name.to_string(),
        ];
        if self == Self::Logs {
            arguments.push("-f".to_string());
        }
        arguments
    }
}

/// The accessory names under `accessories:` in a Kamal `config/deploy.yml`.
fn parse_kamal_accessories(deploy_config: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_accessories = false;
    for line in deploy_config.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            in_accessories = line.trim_end() == "accessories:";
            continue;
        }
        if !in_accessories {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent != 2 {
            continue;
        }
        if let Some(name) = line.trim().strip_suffix(':') {
            names.push(name.to_string());
        }
    }
    names
}

/// Picks an accessory from `config/deploy.yml`, or takes a typed name, and
/// runs `kamal accessory` `command` on it.
pub(crate) fn toggle_kamal_accessory_picker(
    workspace: &mut Workspace,
    command: AccessoryCommand,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let fs = workspace.app_state().fs.clone();
            let destination = kamal_target(&project_root, cx).destination;
            cx.spawn_in(window, async move |workspace, cx| {
                let mut config_files = vec![project_root.join("config/deploy.yml")];
                if !destination.is_empty() {
                    config_files
                        .push(project_root.join(format!("config/deploy.{destination}.yml")));
                }
                let mut accessories = Vec::new();
                for config_file in config_files {
                    if let Ok(deploy_config) = fs.load(&config_file).await {
                        for name in parse_kamal_accessories(&deploy_config) {
                            if !accessories.contains(&name) {
                                accessories.push(name);
                            }
                        }
                    }
                }
                let subcommand = command.subcommand();
                let detail = format!("kamal accessory {subcommand}");
                let mut choices = Vec::new();
                if command.accepts_all() && !accessories.is_empty() {
                    choices.push(CommandChoice {
                        label: "All accessories".to_string(),
                        detail: detail.clone(),
                        run: command.choice_run("all"),
                    });
                }
                choices.extend(accessories.into_iter().map(|name| CommandChoice {
                    run: command.choice_run(&name),
                    label: name,
                    detail: detail.clone(),
                }));
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                "Pick an accessory or type its name…",
                                choices,
                                Some(Box::new(move |name: &str| CommandChoice {
                                    label: name.to_string(),
                                    detail: detail.clone(),
                                    run: command.choice_run(name.trim()),
                                })),
                                workspace_handle,
                                window,
                                cx,
                            )
                        });
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Takes a command and runs it interactively in the app's container, or in
/// `accessory`'s, on the primary host, reusing the running container.
pub(crate) fn toggle_kamal_exec_picker(
    workspace: &mut Workspace,
    accessory: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let (placeholder, detail) = match &accessory {
        Some(accessory) => (
            "Type a command to run in the accessory…",
            format!("kamal accessory exec {accessory}"),
        ),
        None => (
            "Type a command to run in the app container…",
            "kamal app exec".to_string(),
        ),
    };
    let workspace_handle = cx.weak_entity();
    workspace.toggle_modal(window, cx, |window, cx| {
        CommandPicker::new(
            placeholder,
            Vec::new(),
            Some(Box::new(move |command: &str| {
                let mut arguments = match &accessory {
                    Some(accessory) => vec![
                        "accessory".to_string(),
                        "exec".to_string(),
                        accessory.clone(),
                    ],
                    None => vec!["app".to_string(), "exec".to_string()],
                };
                arguments.extend([
                    "--interactive".to_string(),
                    "--reuse".to_string(),
                    command.trim().to_string(),
                ]);
                CommandChoice {
                    label: command.to_string(),
                    detail: detail.clone(),
                    run: ChoiceRun::KamalCommand(arguments),
                }
            })),
            workspace_handle,
            window,
            cx,
        )
    });
}

/// The Rails commands that take typed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RailsInput {
    /// A key path for `rails credentials:fetch`, such as `aws.access_key_id`,
    /// in the default credentials or this environment's.
    CredentialsFetch(Option<String>),
    /// The port for `rails server`.
    ServerPort,
    /// A country code or UTC offset for `rails time:zones`.
    TimeZones,
    /// The path or URL of a template for `rails app:template`.
    AppTemplate,
    /// The path and options for `rails plugin new`.
    PluginNew,
    /// A template for `rails cache_digests:dependencies`, or with `nested`,
    /// `cache_digests:nested_dependencies`.
    CacheDigests { nested: bool },
    /// The address for `rails server --binding`.
    ServerBinding,
    /// Ruby code for `rails runner`, run in this environment.
    Runner(String),
    /// A test name or `/pattern/` for `rails test --name`.
    TestName,
    /// The seed for `rails test --seed`, to repeat a run's order.
    TestSeed,
    /// Paths and options for `rails test`.
    TestOptions,
    /// How many old versions of each asset `rails assets:clean` keeps.
    AssetsCleanKeep,
}

impl RailsInput {
    fn placeholder(&self) -> &'static str {
        match self {
            Self::CredentialsFetch(_) => "Type the key to fetch, as in aws.access_key_id…",
            Self::ServerPort => "Type the port, as in 3001…",
            Self::TimeZones => "Type a country code or UTC offset, as in US or -5…",
            Self::AppTemplate => "Type the path or URL of the template…",
            Self::PluginNew => {
                "Type a path inside the project and options, as in engines/billing --mountable…"
            }
            Self::CacheDigests { .. } => "Type the template, as in posts/show…",
            Self::ServerBinding => "Type the address to listen on, as in 0.0.0.0…",
            Self::Runner(_) => "Type Ruby code to run, as in puts User.count…",
            Self::TestName => "Type the test's name or a /pattern/…",
            Self::TestSeed => "Type the seed a run printed, as in 12345…",
            Self::TestOptions => "Type paths and options, as in test/models --fail-fast…",
            Self::AssetsCleanKeep => "Type how many old versions to keep, as in 2…",
        }
    }

    fn detail(&self) -> String {
        match self {
            Self::CredentialsFetch(None) => "rails credentials:fetch".to_string(),
            Self::CredentialsFetch(Some(environment)) => {
                format!("rails credentials:fetch --environment={environment}")
            }
            Self::ServerPort => "rails server --port".to_string(),
            Self::TimeZones => "rails time:zones".to_string(),
            Self::AppTemplate => "rails app:template".to_string(),
            Self::PluginNew => "rails plugin new".to_string(),
            Self::CacheDigests { nested: false } => "rails cache_digests:dependencies".to_string(),
            Self::CacheDigests { nested: true } => {
                "rails cache_digests:nested_dependencies".to_string()
            }
            Self::ServerBinding => "rails server --binding".to_string(),
            Self::Runner(environment) => format!("rails runner --environment={environment}"),
            Self::TestName => "rails test --name".to_string(),
            Self::TestSeed => "rails test --seed".to_string(),
            Self::TestOptions => "rails test".to_string(),
            Self::AssetsCleanKeep => "rails assets:clean".to_string(),
        }
    }

    fn arguments(&self, text: &str) -> Vec<String> {
        let text = text.trim();
        let split = || {
            shlex::split(text)
                .unwrap_or_else(|| text.split_whitespace().map(str::to_string).collect())
        };
        match self {
            Self::CredentialsFetch(environment) => {
                let mut arguments = vec!["credentials:fetch".to_string(), text.to_string()];
                if let Some(environment) = environment {
                    arguments.push(format!("--environment={environment}"));
                }
                arguments
            }
            Self::ServerPort => vec!["server".to_string(), format!("--port={text}")],
            Self::TimeZones => vec![format!("time:zones[{text}]")],
            Self::AppTemplate => vec!["app:template".to_string(), format!("LOCATION={text}")],
            Self::PluginNew => {
                let mut arguments = vec!["plugin".to_string(), "new".to_string()];
                arguments.extend(split());
                arguments
            }
            Self::CacheDigests { nested } => {
                let task = if *nested {
                    "cache_digests:nested_dependencies"
                } else {
                    "cache_digests:dependencies"
                };
                vec![task.to_string(), format!("TEMPLATE={text}")]
            }
            Self::ServerBinding => vec!["server".to_string(), format!("--binding={text}")],
            // The code is one argument, so `runner` gets it as typed.
            Self::Runner(environment) => vec![
                "runner".to_string(),
                format!("--environment={environment}"),
                text.to_string(),
            ],
            Self::TestName => vec!["test".to_string(), format!("--name={text}")],
            Self::TestSeed => vec!["test".to_string(), format!("--seed={text}")],
            Self::TestOptions => {
                let mut arguments = vec!["test".to_string()];
                arguments.extend(split());
                arguments
            }
            Self::AssetsCleanKeep => vec![format!("assets:clean[{text}]")],
        }
    }

    /// Why `text` can't run, if it can't.
    fn rejection(&self, text: &str) -> Option<&'static str> {
        match self {
            Self::PluginNew => {
                let path = self.arguments(text).into_iter().nth(2);
                match path {
                    Some(path) if is_path_inside_project(&path) => None,
                    _ => Some("Type a path inside the project first, as in engines/billing"),
                }
            }
            _ => None,
        }
    }

    fn choice_run(&self, text: &str) -> ChoiceRun {
        if self.rejection(text).is_some() {
            return ChoiceRun::Unavailable;
        }
        let arguments = self.arguments(text);
        match self {
            // The server runs in its own terminal tab, like Run Project.
            Self::ServerPort | Self::ServerBinding => ChoiceRun::RailsInteractive {
                arguments,
                new_terminal: false,
            },
            _ => ChoiceRun::RailsCommand(arguments),
        }
    }
}

/// Takes typed text and runs the Rails command `input` builds from it.
pub(crate) fn toggle_rails_input_picker(
    workspace: &mut Workspace,
    input: RailsInput,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace_handle = cx.weak_entity();
    let placeholder = input.placeholder();
    workspace.toggle_modal(window, cx, |window, cx| {
        CommandPicker::new(
            placeholder,
            Vec::new(),
            Some(Box::new(move |text: &str| CommandChoice {
                label: text.to_string(),
                detail: input
                    .rejection(text)
                    .map(str::to_string)
                    .unwrap_or_else(|| input.detail()),
                run: input.choice_run(text),
            })),
            workspace_handle,
            window,
            cx,
        )
    });
}

/// Whether a relative path stays inside the folder it's relative to, without
/// being that folder itself.
fn is_path_inside_project(path: &str) -> bool {
    use std::path::Component;

    if path.starts_with('-') || path.starts_with('~') {
        return false;
    }
    let mut depth = 0usize;
    for component in Path::new(path).components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => match depth.checked_sub(1) {
                Some(parent_depth) => depth = parent_depth,
                None => return false,
            },
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    depth > 0
}

/// The Rails commands that run in a chosen environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnvironmentCommand {
    Console,
    Server,
    CredentialsEdit,
    CredentialsShow,
    CredentialsFetch,
    DatabaseConsole,
    Runner,
    DatabaseTasks,
}

impl EnvironmentCommand {
    fn choice_run(self, environment: &str) -> ChoiceRun {
        let option = format!("--environment={environment}");
        match self {
            // Each console opens in a new tab, so a session in use keeps going.
            Self::Console => ChoiceRun::RailsInteractive {
                arguments: vec!["console".to_string(), option],
                new_terminal: true,
            },
            Self::Server => ChoiceRun::RailsInteractive {
                arguments: vec!["server".to_string(), option],
                new_terminal: false,
            },
            Self::CredentialsEdit => ChoiceRun::RailsInteractive {
                arguments: vec!["credentials:edit".to_string(), option],
                new_terminal: true,
            },
            Self::CredentialsShow => {
                ChoiceRun::RailsCommand(vec!["credentials:show".to_string(), option])
            }
            Self::CredentialsFetch => ChoiceRun::OpenRailsInput(RailsInput::CredentialsFetch(
                Some(environment.to_string()),
            )),
            Self::DatabaseConsole => ChoiceRun::RailsInteractive {
                arguments: vec!["dbconsole".to_string(), option],
                new_terminal: true,
            },
            Self::Runner => ChoiceRun::OpenRailsInput(RailsInput::Runner(environment.to_string())),
            Self::DatabaseTasks => ChoiceRun::OpenDatabaseTasks(environment.to_string()),
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::Console => "rails console --environment",
            Self::Server => "rails server --environment",
            Self::CredentialsEdit => "rails credentials:edit --environment",
            Self::CredentialsShow => "rails credentials:show --environment",
            Self::CredentialsFetch => "rails credentials:fetch --environment",
            Self::DatabaseConsole => "rails dbconsole --environment",
            Self::Runner => "rails runner --environment",
            Self::DatabaseTasks => "rails db:… RAILS_ENV",
        }
    }
}

/// The environment named by a file in `config/environments/` or
/// `config/credentials/`, such as `production` for `production.rb` or
/// `production.yml.enc`.
fn environment_name(file_name: &str) -> Option<&str> {
    file_name
        .strip_suffix(".rb")
        .or_else(|| file_name.strip_suffix(".yml.enc"))
        .filter(|name| !name.is_empty())
}

/// Picks one of the app's environments, or takes a typed one, and runs
/// `command` in it.
pub(crate) fn toggle_environment_picker(
    workspace: &mut Workspace,
    command: EnvironmentCommand,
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
                let mut environments = Vec::new();
                for directory in ["config/environments", "config/credentials"] {
                    let Ok(mut entries) = fs.read_dir(&project_root.join(directory)).await else {
                        continue;
                    };
                    while let Some(entry) = entries.next().await {
                        if let Some(path) = entry.log_err()
                            && let Some(file_name) = path.file_name().and_then(|name| name.to_str())
                            && let Some(environment) = environment_name(file_name)
                        {
                            environments.push(environment.to_string());
                        }
                    }
                }
                environments.sort();
                environments.dedup();
                let choices = environments
                    .into_iter()
                    .map(|environment| CommandChoice {
                        run: command.choice_run(&environment),
                        label: environment,
                        detail: command.detail().to_string(),
                    })
                    .collect();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                "Pick an environment or type its name…",
                                choices,
                                Some(Box::new(move |environment: &str| CommandChoice {
                                    label: environment.to_string(),
                                    detail: command.detail().to_string(),
                                    run: command.choice_run(environment.trim()),
                                })),
                                workspace_handle,
                                window,
                                cx,
                            )
                        });
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// A task `rails --tasks` lists, with its description.
#[derive(Debug, PartialEq, Eq)]
struct RailsTask {
    name: String,
    description: String,
}

/// Reads the tasks from what `rails --tasks` printed, such as
/// `bin/rails db:create   # Create the database`.
fn parse_rails_tasks(output: &str) -> Vec<RailsTask> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim().strip_prefix("bin/rails ")?;
            let (name, description) = line.split_once('#').unwrap_or((line, ""));
            let name = name.trim();
            (!name.is_empty()).then(|| RailsTask {
                name: name.to_string(),
                description: description.trim().to_string(),
            })
        })
        .collect()
}

/// Lists the database tasks, including those for each database of a
/// multi-database app, and runs the picked one, in `environment` if given.
pub(crate) fn toggle_database_tasks_picker(
    workspace: &mut Workspace,
    environment: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let output = rails_output(workspace, project_root, vec!["--tasks".to_string()], cx);
            cx.spawn_in(window, async move |workspace, cx| {
                let output = output.await;
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let tasks = match output {
                            Ok(output) => parse_rails_tasks(&output),
                            Err(error) => {
                                workspace.show_error(format!("{error:#}"), cx);
                                return;
                            }
                        };
                        let choices = tasks
                            .into_iter()
                            .filter(|task| task.name.starts_with("db:"))
                            .map(|task| {
                                // A task such as `assets:clean[count]` runs with
                                // its defaults when named without the brackets.
                                let command = task
                                    .name
                                    .split_once('[')
                                    .map_or(task.name.as_str(), |(command, _)| command)
                                    .to_string();
                                let mut arguments = vec![command];
                                if let Some(environment) = &environment {
                                    arguments.push(format!("RAILS_ENV={environment}"));
                                }
                                CommandChoice {
                                    label: task.name,
                                    detail: task.description,
                                    run: ChoiceRun::RailsCommand(arguments),
                                }
                            })
                            .collect();
                        let placeholder = if environment.is_some() {
                            "Run a database task in the picked environment…"
                        } else {
                            "Run a database task…"
                        };
                        toggle_command_picker(workspace, placeholder, choices, window, cx);
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Picks one of the files in `log/` and empties it with `rails log:clear`.
pub(crate) fn toggle_log_file_picker(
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
                let mut logs = Vec::new();
                if let Ok(mut entries) = fs.read_dir(&project_root.join("log")).await {
                    while let Some(entry) = entries.next().await {
                        if let Some(path) = entry.log_err()
                            && let Some(file_name) = path.file_name().and_then(|name| name.to_str())
                            && let Some(log) = file_name.strip_suffix(".log")
                        {
                            logs.push(log.to_string());
                        }
                    }
                }
                logs.sort();
                let choices = logs
                    .into_iter()
                    .map(|log| CommandChoice {
                        detail: format!("rails log:clear LOGS={log}"),
                        run: ChoiceRun::RailsCommand(vec![
                            "log:clear".to_string(),
                            format!("LOGS={log}"),
                        ]),
                        label: format!("{log}.log"),
                    })
                    .collect();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        toggle_command_picker(
                            workspace,
                            "Pick the log to clear…",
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

/// The test folders `rails test:NAME` runs, with their titles.
const TEST_FOLDERS: [(&str, &str); 11] = [
    ("models", "Models"),
    ("controllers", "Controllers"),
    ("integration", "Integration"),
    ("jobs", "Jobs"),
    ("mailers", "Mailers"),
    ("helpers", "Helpers"),
    ("channels", "Channels"),
    ("mailboxes", "Mailboxes"),
    ("generators", "Generators"),
    ("units", "Units: models, helpers and unit"),
    (
        "functionals",
        "Functionals: controllers, mailers and functional",
    ),
];

/// Picks a test folder and runs its tests with `rails test:NAME`.
pub(crate) fn toggle_test_folder_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let choices = TEST_FOLDERS
        .into_iter()
        .map(|(folder, title)| CommandChoice {
            label: title.to_string(),
            detail: format!("rails test:{folder}"),
            run: ChoiceRun::RailsCommand(vec![format!("test:{folder}")]),
        })
        .collect();
    toggle_command_picker(workspace, "Pick the tests to run…", choices, window, cx);
}

/// Whether `relative_path` is an encrypted file other than the credentials,
/// which have their own commands.
fn is_encrypted_file(relative_path: &str) -> bool {
    relative_path.ends_with(".enc")
        && relative_path != "config/credentials.yml.enc"
        && !relative_path.starts_with("config/credentials/")
}

/// Picks an encrypted file under `config/`, or takes a typed path, and opens it
/// with `rails encrypted:edit`, or prints it with `encrypted:show`.
pub(crate) fn toggle_encrypted_file_picker(
    workspace: &mut Workspace,
    edit: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let subcommand = if edit {
        "encrypted:edit"
    } else {
        "encrypted:show"
    };
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let fs = workspace.app_state().fs.clone();
            cx.spawn_in(window, async move |workspace, cx| {
                let mut files = Vec::new();
                let mut directories = vec![project_root.join("config")];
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
                        } else if let Ok(relative_path) = path.strip_prefix(&project_root)
                            && let Some(relative_path) = relative_path.to_str()
                            && is_encrypted_file(relative_path)
                        {
                            files.push(relative_path.to_string());
                        }
                    }
                }
                files.sort();
                let detail = format!("rails {subcommand}");
                let choices = files
                    .into_iter()
                    .map(|file| CommandChoice {
                        run: ChoiceRun::RailsCommand(vec![subcommand.to_string(), file.clone()]),
                        label: file,
                        detail: detail.clone(),
                    })
                    .collect();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                "Pick an encrypted file or type its path…",
                                choices,
                                Some(Box::new(move |file: &str| CommandChoice {
                                    label: file.to_string(),
                                    detail: detail.clone(),
                                    run: ChoiceRun::RailsCommand(vec![
                                        subcommand.to_string(),
                                        file.trim().to_string(),
                                    ]),
                                })),
                                workspace_handle,
                                window,
                                cx,
                            )
                        });
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// The Kamal commands that take typed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KamalInput {
    /// A command for `kamal server exec`, run on the servers themselves.
    ServerExec,
    /// The message for `kamal lock acquire`.
    LockMessage,
    /// The arguments for `kamal secrets fetch`.
    SecretsFetch,
    /// The arguments for `kamal secrets extract`.
    SecretsExtract,
}

impl KamalInput {
    fn placeholder(self) -> &'static str {
        match self {
            Self::ServerExec => "Type a command to run on the servers…",
            Self::LockMessage => "Type why the deploys are locked…",
            Self::SecretsFetch => {
                "Type the options and secrets, as in --adapter 1password --account me KEY…"
            }
            Self::SecretsExtract => "Type the secret's name and the fetched JSON…",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::ServerExec => "kamal server exec",
            Self::LockMessage => "kamal lock acquire",
            Self::SecretsFetch => "kamal secrets fetch",
            Self::SecretsExtract => "kamal secrets extract",
        }
    }

    fn arguments(self, text: &str) -> Vec<String> {
        let text = text.trim();
        let split = || {
            shlex::split(text)
                .unwrap_or_else(|| text.split_whitespace().map(str::to_string).collect())
        };
        let mut arguments: Vec<String> = match self {
            Self::ServerExec => vec!["server".into(), "exec".into(), text.into()],
            Self::LockMessage => {
                vec!["lock".into(), "acquire".into(), format!("--message={text}")]
            }
            Self::SecretsFetch => vec!["secrets".into(), "fetch".into()],
            Self::SecretsExtract => vec!["secrets".into(), "extract".into()],
        };
        if matches!(self, Self::SecretsFetch | Self::SecretsExtract) {
            arguments.extend(split());
        }
        arguments
    }
}

/// The Bundler commands that take typed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BundleInput {
    /// A command for `bundle exec`, run with the bundle's gems.
    Exec,
    /// A setting's name and value for `bundle config set --local`.
    ConfigSet,
    /// A setting's name for `bundle config unset --local`.
    ConfigUnset,
    /// A platform for `bundle lock --add-platform`.
    LockAddPlatform,
    /// A platform for `bundle lock --remove-platform`.
    LockRemovePlatform,
    /// A plugin's name and options for `bundle plugin install`.
    PluginInstall,
    /// A plugin's name for `bundle plugin uninstall`.
    PluginUninstall,
}

impl BundleInput {
    fn placeholder(self) -> &'static str {
        match self {
            Self::Exec => "Type a command to run with the bundle, as in rubocop -a…",
            Self::ConfigSet => "Type the setting and its value, as in jobs 4…",
            Self::ConfigUnset => "Type the setting to remove, as in jobs…",
            Self::LockAddPlatform => "Type the platform to add, as in x86_64-linux…",
            Self::LockRemovePlatform => "Type the platform to remove, as in x86_64-linux…",
            Self::PluginInstall => "Type the plugin's name and options…",
            Self::PluginUninstall => "Type the plugin's name…",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::Exec => "bundle exec",
            Self::ConfigSet => "bundle config set --local",
            Self::ConfigUnset => "bundle config unset --local",
            Self::LockAddPlatform => "bundle lock --add-platform",
            Self::LockRemovePlatform => "bundle lock --remove-platform",
            Self::PluginInstall => "bundle plugin install",
            Self::PluginUninstall => "bundle plugin uninstall",
        }
    }

    fn arguments(self, text: &str) -> Vec<String> {
        let text = text.trim();
        let mut arguments: Vec<String> = match self {
            Self::Exec => vec!["exec".into()],
            Self::ConfigSet => vec!["config".into(), "set".into(), "--local".into()],
            Self::ConfigUnset => vec!["config".into(), "unset".into(), "--local".into()],
            Self::LockAddPlatform => vec!["lock".into(), "--add-platform".into()],
            Self::LockRemovePlatform => vec!["lock".into(), "--remove-platform".into()],
            Self::PluginInstall => vec!["plugin".into(), "install".into()],
            Self::PluginUninstall => vec!["plugin".into(), "uninstall".into()],
        };
        arguments.extend(
            shlex::split(text)
                .unwrap_or_else(|| text.split_whitespace().map(str::to_string).collect()),
        );
        arguments
    }
}

/// Takes typed text and runs the Bundler command `input` builds from it.
pub(crate) fn toggle_bundle_input_picker(
    workspace: &mut Workspace,
    input: BundleInput,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace_handle = cx.weak_entity();
    workspace.toggle_modal(window, cx, |window, cx| {
        CommandPicker::new(
            input.placeholder(),
            Vec::new(),
            Some(Box::new(move |text: &str| CommandChoice {
                label: text.to_string(),
                detail: input.detail().to_string(),
                run: ChoiceRun::BundleCommand(input.arguments(text)),
            })),
            workspace_handle,
            window,
            cx,
        )
    });
}

/// Picks a gem in the bundle and prints where it is installed.
pub(crate) fn toggle_bundle_show_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    toggle_bundle_spec_picker(
        workspace,
        "Pick a gem to show where it is installed… (bundle show)",
        "bundle show",
        |gem| ChoiceRun::BundleCommand(vec!["show".to_string(), gem.to_string()]),
        window,
        cx,
    );
}

/// Picks a gem in the bundle and prints its version, summary and links.
pub(crate) fn toggle_bundle_info_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    toggle_bundle_spec_picker(
        workspace,
        "Pick a gem to show its details… (bundle info)",
        "bundle info",
        |gem| ChoiceRun::BundleCommand(vec!["info".to_string(), gem.to_string()]),
        window,
        cx,
    );
}

/// Picks gems from the Gemfile, or takes typed names, and writes binstubs for
/// their executables to `bin/`.
pub(crate) fn toggle_bundle_binstubs_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    toggle_bundle_gem_picker(
        workspace,
        "Pick a gem or type gem names to write binstubs for… (bundle binstubs)",
        "binstubs",
        window,
        cx,
    );
}

/// The Bundler commands with a manual page on bundler.io.
const BUNDLE_COMMANDS: [&str; 28] = [
    "add", "binstubs", "cache", "check", "clean", "config", "doctor", "env", "exec", "fund", "gem",
    "info", "init", "install", "issue", "licenses", "list", "lock", "open", "outdated", "platform",
    "plugin", "pristine", "remove", "show", "update", "version", "help",
];

/// Picks a Bundler command and opens its manual on bundler.io.
pub(crate) fn toggle_bundle_help_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let choices = BUNDLE_COMMANDS
        .into_iter()
        .map(|command| {
            let url = format!("https://bundler.io/man/bundle-{command}.1.html");
            CommandChoice {
                label: format!("bundle {command}"),
                detail: url.clone(),
                run: ChoiceRun::OpenUrl(url),
            }
        })
        .collect();
    toggle_command_picker(
        workspace,
        "Pick a command to read its manual…",
        choices,
        window,
        cx,
    );
}

/// Takes typed text and runs the Kamal command `input` builds from it.
pub(crate) fn toggle_kamal_input_picker(
    workspace: &mut Workspace,
    input: KamalInput,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace_handle = cx.weak_entity();
    workspace.toggle_modal(window, cx, |window, cx| {
        CommandPicker::new(
            input.placeholder(),
            Vec::new(),
            Some(Box::new(move |text: &str| CommandChoice {
                label: text.to_string(),
                detail: input.detail().to_string(),
                run: ChoiceRun::KamalCommand(input.arguments(text)),
            })),
            workspace_handle,
            window,
            cx,
        )
    });
}

/// The sections `kamal docs` documents, with their titles.
const KAMAL_DOCS_SECTIONS: [(&str, &str); 13] = [
    ("accessory", "Accessories"),
    ("alias", "Aliases"),
    ("boot", "Booting"),
    ("builder", "Builder"),
    ("env", "Environment variables"),
    ("logging", "Logging"),
    ("output", "Output"),
    ("proxy", "Proxy"),
    ("registry", "Registry"),
    ("role", "Roles"),
    ("servers", "Servers"),
    ("ssh", "SSH"),
    ("sshkit", "SSHKit"),
];

/// Picks a section of Kamal's configuration reference and prints it with `kamal docs`.
pub(crate) fn toggle_kamal_docs_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let mut choices = vec![CommandChoice {
        label: "Overview".to_string(),
        detail: "kamal docs".to_string(),
        run: ChoiceRun::KamalCommand(vec!["docs".to_string()]),
    }];
    choices.extend(
        KAMAL_DOCS_SECTIONS
            .into_iter()
            .map(|(section, title)| CommandChoice {
                label: title.to_string(),
                detail: format!("kamal docs {section}"),
                run: ChoiceRun::KamalCommand(vec!["docs".to_string(), section.to_string()]),
            }),
    );
    toggle_command_picker(
        workspace,
        "Pick a section of the configuration reference…",
        choices,
        window,
        cx,
    );
}

/// Picks a recent commit, whose full SHA is the version Kamal tags images
/// with, or takes a typed version, and runs `kamal rollback` to it.
pub(crate) fn toggle_kamal_rollback_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let log = project_output(
                workspace,
                PathBuf::from("git"),
                "git",
                project_root,
                vec![
                    "log".to_string(),
                    "-20".to_string(),
                    "--format=%H%x09%s".to_string(),
                ],
                false,
                cx,
            );
            cx.spawn_in(window, async move |workspace, cx| {
                let choices = log
                    .await
                    .log_err()
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|line| line.split_once('\t'))
                    .map(|(version, subject)| CommandChoice {
                        label: subject.to_string(),
                        detail: version.get(..12).unwrap_or(version).to_string(),
                        run: ChoiceRun::KamalCommand(vec![
                            "rollback".to_string(),
                            version.to_string(),
                        ]),
                    })
                    .collect();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                "Pick a commit or type a version to roll back to…",
                                choices,
                                Some(Box::new(|version: &str| CommandChoice {
                                    label: version.to_string(),
                                    detail: "kamal rollback".to_string(),
                                    run: ChoiceRun::KamalCommand(vec![
                                        "rollback".to_string(),
                                        version.trim().to_string(),
                                    ]),
                                })),
                                workspace_handle,
                                window,
                                cx,
                            )
                        });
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
    let program = project_root.join("bin/rails");
    project_output(
        workspace,
        program,
        "rails",
        project_root,
        arguments,
        false,
        cx,
    )
}

/// Runs `program` with `arguments` in the background, in the project's
/// directory and shell environment, and returns what it printed. With
/// `require_success`, an exit with an error fails with what it reported.
fn project_output(
    workspace: &Workspace,
    program: PathBuf,
    display_name: &'static str,
    project_root: PathBuf,
    arguments: Vec<String>,
    require_success: bool,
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
        let command = format!("{display_name} {}", arguments.join(" "));
        let output = util::command::new_command(program)
            .args(&arguments)
            .envs(environment)
            .current_dir(&project_root)
            .output()
            .await
            .with_context(|| format!("Failed to run `{command}`"))?;
        if require_success && !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let message = if stderr.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                stderr.trim().to_string()
            };
            anyhow::bail!("`{command}` failed: {message}");
        }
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

    /// In a picker that takes typed text, Tab fills it with the selected
    /// suggestion, so options can be added before running it.
    fn confirm_completion(
        &mut self,
        _query: String,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) -> Option<String> {
        self.typed_choice_for.as_ref()?;
        let choice_index = self.matches.get(self.selected_index)?;
        let choice = self.choices.get(*choice_index)?;
        Some(format!("{} ", choice.label))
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
            ChoiceRun::BundleCommand(arguments) => {
                let arguments = arguments.clone();
                self.dismissed(window, cx);
                self.workspace
                    .update(cx, |workspace, cx| {
                        run_bundle_command(workspace, arguments, window, cx)
                    })
                    .log_err();
            }
            ChoiceRun::KamalCommand(arguments) => {
                let arguments = arguments.clone();
                self.dismissed(window, cx);
                self.workspace
                    .update(cx, |workspace, cx| {
                        run_kamal_command(workspace, arguments, window, cx)
                    })
                    .log_err();
            }
            ChoiceRun::OpenKamalAccessoryExec(accessory) => {
                let accessory = accessory.clone();
                let workspace = self.workspace.clone();
                self.dismissed(window, cx);
                // Deferred so this picker is closed before the next one opens.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            toggle_kamal_exec_picker(workspace, Some(accessory), window, cx)
                        })
                        .log_err();
                });
            }
            ChoiceRun::RailsInteractive {
                arguments,
                new_terminal,
            } => {
                let arguments = arguments.clone();
                let new_terminal = *new_terminal;
                self.dismissed(window, cx);
                self.workspace
                    .update(cx, |workspace, cx| {
                        run_interactive_command(workspace, arguments, new_terminal, window, cx)
                    })
                    .log_err();
            }
            ChoiceRun::OpenDatabaseTasks(environment) => {
                let environment = environment.clone();
                let workspace = self.workspace.clone();
                self.dismissed(window, cx);
                // Deferred so this picker is closed before the next one opens.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            toggle_database_tasks_picker(workspace, Some(environment), window, cx)
                        })
                        .log_err();
                });
            }
            ChoiceRun::OpenRailsInput(input) => {
                let input = input.clone();
                let workspace = self.workspace.clone();
                self.dismissed(window, cx);
                // Deferred so this picker is closed before the next one opens.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            toggle_rails_input_picker(workspace, input, window, cx)
                        })
                        .log_err();
                });
            }
            ChoiceRun::OpenGem(gem) => {
                let gem = gem.clone();
                self.dismissed(window, cx);
                self.workspace
                    .update(cx, |workspace, cx| open_gem(workspace, gem, window, cx))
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
            ChoiceRun::Unavailable => {}
            ChoiceRun::OpenUrl(url) => {
                let url = url.clone();
                self.dismissed(window, cx);
                cx.open_url(&url);
            }
            ChoiceRun::OpenDestroyDialog(generator) => {
                let generator = generator.clone();
                let workspace = self.workspace.clone();
                self.dismissed(window, cx);
                // Deferred so this picker is closed before the next one opens.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            let workspace_handle = cx.weak_entity();
                            workspace.toggle_modal(window, cx, |window, cx| {
                                DestroyDialog::new(workspace_handle, generator, window, cx)
                            });
                        })
                        .log_err();
                });
            }
            ChoiceRun::OpenDialog(toggle_dialog) => {
                let toggle_dialog = *toggle_dialog;
                let workspace = self.workspace.clone();
                self.dismissed(window, cx);
                // Deferred so this picker is closed before the dialog opens.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| toggle_dialog(workspace, window, cx))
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
    fn test_parse_lockfile_specs() {
        let lockfile = "GIT
  remote: https://github.com/rails/solid_queue.git
  specs:
    solid_queue (1.2.0)
      activejob (>= 7.1)

GEM
  remote: https://rubygems.org/
  specs:
    puma (6.4.2)
      nio4r (~> 2.0)
    nio4r (2.7.3)
    nokogiri (1.16.7-arm64-darwin)
    nokogiri (1.16.7-x86_64-linux)

DEPENDENCIES
  puma (>= 5.0)
";
        assert_eq!(
            parse_lockfile_specs(lockfile),
            [
                ("nio4r".to_string(), "2.7.3".to_string()),
                ("nokogiri".to_string(), "1.16.7-arm64-darwin".to_string()),
                ("puma".to_string(), "6.4.2".to_string()),
                ("solid_queue".to_string(), "1.2.0".to_string()),
            ]
        );
    }

    #[test]
    fn test_rails_input_arguments() {
        assert_eq!(
            RailsInput::Runner("production".to_string()).arguments("puts User.count"),
            vec!["runner", "--environment=production", "puts User.count"]
        );
        assert_eq!(
            RailsInput::TestName.arguments("/login/"),
            vec!["test", "--name=/login/"]
        );
        assert_eq!(
            RailsInput::TestSeed.arguments("1234"),
            vec!["test", "--seed=1234"]
        );
        assert_eq!(
            RailsInput::TestOptions.arguments("test/models --fail-fast"),
            vec!["test", "test/models", "--fail-fast"]
        );
        assert_eq!(
            RailsInput::ServerBinding.arguments("0.0.0.0"),
            vec!["server", "--binding=0.0.0.0"]
        );
        assert_eq!(
            RailsInput::AssetsCleanKeep.arguments("2"),
            vec!["assets:clean[2]"]
        );
        assert_eq!(
            RailsInput::CredentialsFetch(None).arguments("aws.access_key_id"),
            vec!["credentials:fetch", "aws.access_key_id"]
        );
        assert_eq!(
            RailsInput::CredentialsFetch(Some("production".to_string())).arguments("aws.key"),
            vec!["credentials:fetch", "aws.key", "--environment=production"]
        );
        assert_eq!(
            RailsInput::ServerPort.arguments("3001"),
            vec!["server", "--port=3001"]
        );
        assert_eq!(
            RailsInput::TimeZones.arguments("US"),
            vec!["time:zones[US]"]
        );
        assert_eq!(
            RailsInput::AppTemplate.arguments("template.rb"),
            vec!["app:template", "LOCATION=template.rb"]
        );
        assert_eq!(
            RailsInput::PluginNew.arguments("engines/billing --mountable"),
            vec!["plugin", "new", "engines/billing", "--mountable"]
        );
        assert_eq!(
            RailsInput::PluginNew.rejection("engines/billing --mountable"),
            None
        );
        assert_eq!(
            RailsInput::PluginNew.rejection("./engines/../billing"),
            None
        );
        for outside in [
            "../billing",
            "/tmp/billing",
            "~/billing",
            "engines/../../billing",
            ".",
            "--mountable engines/billing",
        ] {
            assert!(
                RailsInput::PluginNew.rejection(outside).is_some(),
                "{outside} should be refused"
            );
            assert!(matches!(
                RailsInput::PluginNew.choice_run(outside),
                ChoiceRun::Unavailable
            ));
        }
        assert_eq!(
            RailsInput::CacheDigests { nested: true }.arguments("posts/show"),
            vec!["cache_digests:nested_dependencies", "TEMPLATE=posts/show"]
        );
        assert_eq!(environment_name("production.rb"), Some("production"));
        assert_eq!(environment_name("staging.yml.enc"), Some("staging"));
        assert_eq!(environment_name("production.key"), None);
        assert_eq!(
            parse_rails_tasks(
                "bin/rails assets:clean[count]  # Removes old files\nbin/rails db:migrate:queue # Migrate queue\nnoise\n"
            ),
            vec![
                RailsTask {
                    name: "assets:clean[count]".to_string(),
                    description: "Removes old files".to_string(),
                },
                RailsTask {
                    name: "db:migrate:queue".to_string(),
                    description: "Migrate queue".to_string(),
                },
            ]
        );
        assert!(is_encrypted_file("config/payments.yml.enc"));
        assert!(!is_encrypted_file("config/credentials.yml.enc"));
        assert!(!is_encrypted_file("config/credentials/production.yml.enc"));
        assert!(!is_encrypted_file("config/database.yml"));
    }

    #[test]
    fn test_bundle_input_arguments() {
        assert_eq!(
            BundleInput::Exec.arguments(" rubocop -a "),
            vec!["exec", "rubocop", "-a"]
        );
        assert_eq!(
            BundleInput::ConfigSet.arguments("jobs 4"),
            vec!["config", "set", "--local", "jobs", "4"]
        );
        assert_eq!(
            BundleInput::LockAddPlatform.arguments("x86_64-linux"),
            vec!["lock", "--add-platform", "x86_64-linux"]
        );
        assert_eq!(
            BundleInput::ConfigUnset.arguments("jobs"),
            vec!["config", "unset", "--local", "jobs"]
        );
        assert_eq!(
            BundleInput::PluginUninstall.arguments("bundler-graph"),
            vec!["plugin", "uninstall", "bundler-graph"]
        );
    }

    #[test]
    fn test_kamal_input_arguments() {
        assert_eq!(
            KamalInput::ServerExec.arguments(" df -h "),
            vec!["server", "exec", "df -h"]
        );
        assert_eq!(
            KamalInput::LockMessage.arguments("Database migration"),
            vec!["lock", "acquire", "--message=Database migration"]
        );
        assert_eq!(
            KamalInput::SecretsFetch.arguments("--adapter 1password --from \"My Vault\" KEY"),
            vec![
                "secrets",
                "fetch",
                "--adapter",
                "1password",
                "--from",
                "My Vault",
                "KEY"
            ]
        );
    }

    #[test]
    fn test_parse_kamal_accessories() {
        let deploy_config = "service: shop
image: shop

accessories:
  # A comment
  db:
    image: mysql:8.0
    env:
      clear:
        MYSQL_ROOT_HOST: '%'
  redis:
    image: valkey/valkey:8

# accessories:
#   search:
aliases:
  console: app exec --interactive --reuse \"bin/rails console\"
";
        assert_eq!(parse_kamal_accessories(deploy_config), vec!["db", "redis"]);
        assert!(parse_kamal_accessories("service: shop\n# accessories:\n#   db:\n").is_empty());
        assert_eq!(
            AccessoryCommand::Logs.arguments("db"),
            vec!["accessory", "logs", "db", "-f"]
        );
    }

    #[test]
    fn test_parse_lockfile_dependencies() {
        let lockfile = "GEM
  remote: https://rubygems.org/
  specs:
    puma (6.4.2)
      nio4r (~> 2.0)

PLATFORMS
  arm64-darwin

DEPENDENCIES
  debug
  puma (>= 5.0)
  rails (~> 8.1.0)
  solid_queue!

BUNDLED WITH
   2.5.22
";
        assert_eq!(
            parse_lockfile_dependencies(lockfile),
            ["debug", "puma", "rails", "solid_queue"]
        );
    }

    #[test]
    fn test_bundle_arguments() {
        assert_eq!(
            bundle_arguments("add", "rspec-rails --group 'development, test'"),
            ["add", "rspec-rails", "--group", "development, test"]
        );
        assert_eq!(
            bundle_arguments("update", " rails  puma "),
            ["update", "rails", "puma"]
        );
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
