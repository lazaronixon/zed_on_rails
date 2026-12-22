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
    encryption_dialog::EncryptionDialog,
    enum_dialog::EnumDialog,
    generator_form::{GeneratorForm, parse_generator_help},
    migration_generator_dialog::MigrationGeneratorDialog,
    model_callbacks_dialog::ModelCallbacksDialog,
    model_generator_dialog::{ModelGenerator, ModelGeneratorDialog},
    nested_attributes_dialog::NestedAttributesDialog,
    normalization_dialog::NormalizationDialog,
    rich_text_dialog::RichTextDialog,
    run_bundle_command, run_rails_command,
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
                                detail: String::new(),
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
