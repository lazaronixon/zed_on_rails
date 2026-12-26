use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    pin::pin,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use db::kvp::KeyValueStore;
use editor::Editor;
use fs::Fs;
use futures::{StreamExt as _, future::Either};
use gpui::{
    App, Context, DismissEvent, Entity, EntityId, EventEmitter, FocusHandle, Focusable, Render,
    Task, WeakEntity, Window,
};
use language::{Buffer, ToOffset as _};
use lsp::LanguageServer;
use picker::{Picker, PickerDelegate};
use project::Project;
use ui::{ListItem, ListItemSpacing, prelude::*};
use util::ResultExt as _;
use workspace::{ModalView, Toast, Workspace, notifications::NotificationId};

use crate::{
    Database,
    association_dialog::AssociationDialog,
    attachment_dialog::AttachmentDialog,
    attribute_dialog::AttributeDialog,
    broadcast_dialog::BroadcastDialog,
    callback_dialog::CallbackDialog,
    composed_of_dialog::ComposedOfDialog,
    controller_generator_dialog::ControllerGeneratorDialog,
    declarations::{self, DECLARATIONS, Declaration},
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
    options_dialog,
    rich_text_dialog::RichTextDialog,
    run_bundle_command, run_kamal_command, run_mise_command, run_rails_command,
    run_rails_command_after_confirmation,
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
            Self::Up => "Pick a migration to run… (db:migrate:up)",
            Self::Down => "Pick a migration to revert… (db:migrate:down)",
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
    /// Runs `bin/rails` with these arguments once the user confirms, with
    /// this question and the detail under it, since it deletes data.
    ConfirmedRailsCommand {
        arguments: Vec<String>,
        message: String,
        detail: String,
    },
    /// Runs `bundle` with these arguments.
    BundleCommand(Vec<String>),
    /// Runs `bin/kamal` with these arguments.
    KamalCommand(Vec<String>),
    /// Runs `mise` with these arguments.
    MiseCommand(Vec<String>),
    /// Opens the dialog that runs a command in this accessory's container.
    OpenKamalAccessoryExec(String),
    /// Opens this address in the browser.
    OpenUrl(String),
    /// Opens this gem's installed source in a new window.
    OpenGem(String),
    /// Opens the form for this generator, built from its `--help`.
    OpenGeneratorForm(String),
    /// Opens a dialog on the workspace.
    OpenDialog(fn(&mut Workspace, &mut Window, &mut Context<Workspace>)),
    /// Opens the dialog that inserts this declaration.
    OpenDeclaration(&'static Declaration),
}

/// What the file of an editor tells Insert Code about it.
enum InsertCodeFile {
    /// Its location tells its kind.
    Place(declarations::Place),
    /// A Ruby file whose class tells its kind.
    Class,
    /// A file Insert Code has nothing for.
    Unmapped,
}

fn insert_code_file(editor: &Editor, cx: &App) -> (InsertCodeFile, Option<Entity<Buffer>>) {
    let Some(buffer) = editor.buffer().read(cx).as_singleton() else {
        return (InsertCodeFile::Unmapped, None);
    };
    let Some(file) = buffer.read(cx).file() else {
        return (InsertCodeFile::Unmapped, Some(buffer));
    };
    let path = file.path().as_unix_str();
    let is_ruby = path.ends_with(".rb");
    let file = match declarations::place_of(path) {
        Some(declarations::Place::Config) => InsertCodeFile::Unmapped,
        Some(declarations::Place::Stimulus) if path.ends_with(".js") || path.ends_with(".ts") => {
            InsertCodeFile::Place(declarations::Place::Stimulus)
        }
        Some(place) if is_ruby && place != declarations::Place::Stimulus => {
            InsertCodeFile::Place(place)
        }
        None if is_ruby => InsertCodeFile::Class,
        _ => InsertCodeFile::Unmapped,
    };
    (file, Some(buffer))
}

/// Whether a buffer, at a given version, has a class, so the outline isn't
/// rebuilt on every frame.
pub(crate) struct ClassCache {
    buffer: EntityId,
    version: clock::Global,
    non_text_state_update_count: usize,
    has_class: bool,
}

/// Whether Insert Code has choices for the editor's file: a file whose
/// location tells its kind, or a Ruby file with a class that Ruby LSP is
/// running for.
pub(crate) fn can_insert_code(
    editor: &Editor,
    class_cache: &RefCell<Option<ClassCache>>,
    cx: &mut App,
) -> bool {
    let (file, buffer) = insert_code_file(editor, cx);
    match file {
        InsertCodeFile::Place(_) => true,
        InsertCodeFile::Unmapped => false,
        InsertCodeFile::Class => {
            let (Some(buffer), Some(project)) = (buffer, editor.project().cloned()) else {
                return false;
            };
            buffer_has_class(&buffer, class_cache, cx)
                && ruby_lsp_server(&project, &buffer, cx).is_some()
        }
    }
}

fn buffer_has_class(
    buffer: &Entity<Buffer>,
    class_cache: &RefCell<Option<ClassCache>>,
    cx: &App,
) -> bool {
    let buffer_id = buffer.entity_id();
    let version = buffer.read(cx).version();
    let non_text_state_update_count = buffer.read(cx).non_text_state_update_count();
    let mut class_cache = class_cache.borrow_mut();
    if let Some(cache) = class_cache.as_ref()
        && cache.buffer == buffer_id
        && cache.version == version
        && cache.non_text_state_update_count == non_text_state_update_count
    {
        return cache.has_class;
    }
    let snapshot = buffer.read(cx).snapshot();
    let has_class = class_name_end(&snapshot, 0).is_some();
    *class_cache = Some(ClassCache {
        buffer: buffer_id,
        version,
        non_text_state_update_count,
        has_class,
    });
    has_class
}

pub(crate) fn ruby_lsp_server(
    project: &Entity<Project>,
    buffer: &Entity<Buffer>,
    cx: &mut App,
) -> Option<Arc<LanguageServer>> {
    let lsp_store = project.read(cx).lsp_store();
    lsp_store.update(cx, |lsp_store, cx| {
        buffer.update(cx, |buffer, cx| {
            lsp_store
                .running_language_servers_for_local_buffer(buffer, cx)
                .find(|(_, server)| server.name().0.as_ref() == "ruby-lsp")
                .map(|(_, server)| server.clone())
        })
    })
}

/// Lists the kinds of code Insert Code… can write in the open file; picking
/// one opens its dialog. Routes, Stimulus controllers and concerns are told by
/// where they sit; a class is told by its ancestors, as Ruby LSP reports
/// them.
pub(crate) fn toggle_insert_code_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(editor) = workspace.active_item_as::<Editor>(cx) else {
        workspace.show_error("Open a file to insert code into.".to_string(), cx);
        return;
    };
    match insert_code_file(editor.read(cx), cx).0 {
        InsertCodeFile::Place(place) => {
            open_insert_code_picker(workspace, place, window, cx);
            return;
        }
        InsertCodeFile::Unmapped => {
            workspace.show_error("Insert Code has nothing for this file.".to_string(), cx);
            return;
        }
        InsertCodeFile::Class => {}
    }
    struct WaitingForRubyLsp;
    let waiting = NotificationId::unique::<WaitingForRubyLsp>();
    cx.spawn_in(window, async move |workspace, cx| {
        let started = Instant::now();
        let mut ancestors = None;
        let mut first_attempt = true;
        // Ruby LSP answers nothing useful while it indexes, which takes a few
        // seconds after the project opens, so ask again until it does.
        while ancestors.is_none() && started.elapsed() < ANCESTORS_WAIT {
            if !std::mem::take(&mut first_attempt) {
                workspace.update(cx, |workspace, cx| {
                    workspace.show_toast(
                        Toast::new(waiting.clone(), "Waiting for Ruby LSP to finish indexing…"),
                        cx,
                    )
                })?;
                cx.background_executor().timer(ANCESTORS_RETRY_DELAY).await;
            }
            let request =
                workspace.update(cx, |workspace, cx| class_ancestors(workspace, &editor, cx))?;
            let timeout = cx.background_executor().timer(ANCESTORS_TIMEOUT);
            ancestors = match futures::future::select(pin!(request), pin!(timeout)).await {
                Either::Left((ancestors, _)) => ancestors.log_err().flatten(),
                Either::Right(_) => None,
            };
        }
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.dismiss_toast(&waiting, cx);
            match ancestors {
                Some(ancestors) => {
                    let place = declarations::place_of_ancestors(&ancestors);
                    open_insert_code_picker(workspace, place, window, cx);
                }
                // The Ruby and Active Support entries fit any class.
                None => {
                    workspace.show_toast(
                        Toast::new(
                            waiting.clone(),
                            "Ruby LSP didn't tell what this class is, so Insert Code lists \
                             only what fits any class.",
                        )
                        .autohide(),
                        cx,
                    );
                    open_insert_code_picker(workspace, declarations::Place::Plain, window, cx);
                }
            }
        })
    })
    .detach_and_log_err(cx);
}

const ANCESTORS_TIMEOUT: Duration = Duration::from_millis(1500);
const ANCESTORS_RETRY_DELAY: Duration = Duration::from_millis(1000);
const ANCESTORS_WAIT: Duration = Duration::from_secs(20);

/// The fully qualified names of the class around the cursor and its
/// ancestors, from Ruby LSP; `None` when the file has no class or Ruby LSP
/// isn't running for it.
fn class_ancestors(
    workspace: &Workspace,
    editor: &Entity<Editor>,
    cx: &mut App,
) -> Task<Result<Option<Vec<String>>>> {
    let cursor = editor.read(cx).selections.newest_anchor().head();
    let multibuffer = editor.read(cx).buffer().clone();
    let Some((buffer, cursor)) = multibuffer.read(cx).text_anchor_for_position(cursor, cx) else {
        return Task::ready(Ok(None));
    };
    let snapshot = buffer.read(cx).snapshot();
    let Some(name_end) = class_name_end(&snapshot, cursor.to_offset(&snapshot)) else {
        return Task::ready(Ok(None));
    };
    let Some(path) = buffer
        .read(cx)
        .file()
        .and_then(|file| file.as_local())
        .map(|file| file.abs_path(cx))
    else {
        return Task::ready(Ok(None));
    };
    let Ok(uri) = lsp::Uri::from_file_path(&path) else {
        return Task::ready(Ok(None));
    };
    let Some(server) = ruby_lsp_server(workspace.project(), &buffer, cx) else {
        return Task::ready(Ok(None));
    };
    // Prism finds the constant the position falls in, so the position must
    // be inside the name rather than just past it.
    let position = snapshot.offset_to_point_utf16(name_end.saturating_sub(1));
    let position = lsp::Position::new(position.row, position.column);
    cx.background_spawn(async move {
        let items = server
            .request::<lsp::request::TypeHierarchyPrepare>(
                lsp::TypeHierarchyPrepareParams {
                    text_document_position_params: lsp::TextDocumentPositionParams {
                        text_document: lsp::TextDocumentIdentifier { uri },
                        position,
                    },
                    work_done_progress_params: Default::default(),
                },
                ANCESTORS_TIMEOUT,
            )
            .await
            .into_response()?
            .unwrap_or_default();
        let mut ancestors = Vec::new();
        let mut pending = VecDeque::from(items);
        while let Some(item) = pending.pop_front() {
            if ancestors.contains(&item.name) {
                continue;
            }
            ancestors.push(item.name.clone());
            if declarations::is_base_class(&item.name) {
                break;
            }
            let parents = server
                .request::<lsp::request::TypeHierarchySupertypes>(
                    lsp::TypeHierarchySupertypesParams {
                        item,
                        work_done_progress_params: Default::default(),
                        partial_result_params: Default::default(),
                    },
                    ANCESTORS_TIMEOUT,
                )
                .await
                .into_response()?
                .unwrap_or_default();
            // The Rails base classes are reached through superclasses alone;
            // following the mixins too would mean hundreds of requests.
            pending.extend(
                parents
                    .into_iter()
                    .filter(|parent| parent.kind == lsp::SymbolKind::CLASS),
            );
        }
        Ok((!ancestors.is_empty()).then_some(ancestors))
    })
}

/// Where the name ends of the innermost class around `cursor`, or of the
/// file's first class when the cursor is outside every class.
fn class_name_end(snapshot: &language::BufferSnapshot, cursor: usize) -> Option<usize> {
    let classes = snapshot
        .outline(None)
        .items
        .into_iter()
        .filter(|item| item.text.starts_with("class ") && !item.text.starts_with("class <<"))
        .collect::<Vec<_>>();
    let around_cursor = classes
        .iter()
        .filter(|item| {
            (item.range.start.to_offset(snapshot)..=item.range.end.to_offset(snapshot))
                .contains(&cursor)
        })
        .max_by_key(|item| item.depth);
    around_cursor
        .or(classes.first())
        .map(|item| item.selection_range.end.to_offset(snapshot))
}

fn open_insert_code_picker(
    workspace: &mut Workspace,
    place: declarations::Place,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let mut choices = vec![
        CommandChoice {
            label: "Active Record Validation".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(ValidationDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Callback".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(CallbackDialog::toggle),
        },
        CommandChoice {
            label: "Active Record Association".to_string(),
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
            label: "Active Model Attribute".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(AttributeDialog::toggle),
        },
        CommandChoice {
            label: "Active Model Define Model Callbacks".to_string(),
            detail: String::new(),
            run: ChoiceRun::OpenDialog(ModelCallbacksDialog::toggle),
        },
        CommandChoice {
            label: "Active Model Validation".to_string(),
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
    choices.extend(DECLARATIONS.iter().map(|declaration| CommandChoice {
        label: declaration.label.to_string(),
        detail: String::new(),
        run: ChoiceRun::OpenDeclaration(declaration),
    }));
    choices.retain(|choice| declarations::places(&choice.label).contains(&place));
    if choices.is_empty() {
        workspace.show_error("Insert Code has nothing for this file.".to_string(), cx);
        return;
    }
    let recent = recent_insert_code(cx);
    let names = choices
        .iter()
        .map(|choice| declarations::framework(&choice.label).2.to_string())
        .collect::<Vec<_>>();
    let mut entries = choices
        .into_iter()
        .map(|choice| {
            let (framework_position, framework, name) = declarations::framework(&choice.label);
            let order = (
                recent
                    .iter()
                    .position(|label| *label == choice.label)
                    .unwrap_or(usize::MAX),
                declarations::common_rank(place, &choice.label),
                framework_position,
                name.to_string(),
            );
            // Entries of two frameworks can share a name, such as Active
            // Record's and Active Model's Validation in a model.
            let shared_name = names.iter().filter(|other| *other == name).count() > 1;
            let label = if shared_name {
                format!("{name} ({framework})")
            } else {
                name.to_string()
            };
            let shown = CommandChoice {
                label,
                detail: format!("{framework} · {}", declarations::methods(&choice.label)),
                run: choice.run,
            };
            (order, choice.label, shown)
        })
        .collect::<Vec<_>>();
    entries.sort_by(|first, second| first.0.cmp(&second.0));
    let (labels, choices): (Vec<String>, Vec<CommandChoice>) = entries
        .into_iter()
        .map(|(_, label, choice)| (label, choice))
        .unzip();
    let workspace_handle = cx.weak_entity();
    workspace.toggle_modal(window, cx, |window, cx| {
        let command_picker = CommandPicker::new(
            "Insert Code: search by name or method",
            choices,
            None,
            workspace_handle,
            window,
            cx,
        );
        command_picker.picker.update(cx, |picker, _| {
            picker.delegate.on_confirm = Some(Box::new(move |choice_index, cx| {
                if let Some(label) = labels.get(choice_index) {
                    remember_insert_code(label.clone(), cx);
                }
            }));
        });
        command_picker
    });
}

const RECENT_INSERT_CODE_KEY: &str = "rails_recent_insert_code";
const RECENT_INSERT_CODE_LIMIT: usize = 5;

/// The labels of the Insert Code entries picked last, most recent first.
fn recent_insert_code(cx: &App) -> Vec<String> {
    KeyValueStore::global(cx)
        .read_kvp(RECENT_INSERT_CODE_KEY)
        .log_err()
        .flatten()
        .and_then(|json| serde_json::from_str(&json).log_err())
        .unwrap_or_default()
}

fn remember_insert_code(label: String, cx: &mut App) {
    let mut recent = recent_insert_code(cx);
    recent.retain(|other| *other != label);
    recent.insert(0, label);
    recent.truncate(RECENT_INSERT_CODE_LIMIT);
    let Some(json) = serde_json::to_string(&recent).log_err() else {
        return;
    };
    let key_value_store = KeyValueStore::global(cx);
    cx.background_spawn(async move {
        key_value_store
            .write_kvp(RECENT_INSERT_CODE_KEY.to_string(), json)
            .await
    })
    .detach_and_log_err(cx);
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
            let status = migration_status(workspace, project_root.clone(), cx);
            cx.spawn_in(window, async move |workspace, cx| {
                let migrations = read_migrations(fs.as_ref(), &project_root).await;
                let status = status.await;
                // Up offers only the pending migrations and Down only the ones
                // that ran; every one when the status can't be read.
                let wants_applied = direction == MigrationDirection::Down;
                let choices = migrations
                    .into_iter()
                    .filter(|migration| {
                        status.as_ref().is_none_or(|status| {
                            status.get(&migration.version).copied().unwrap_or(false)
                                == wants_applied
                        })
                    })
                    .map(|migration| {
                        let arguments = vec![
                            direction.task().to_string(),
                            format!("VERSION={}", migration.version),
                        ];
                        let run = match direction {
                            MigrationDirection::Up => ChoiceRun::RailsCommand(arguments),
                            MigrationDirection::Down => ChoiceRun::ConfirmedRailsCommand {
                                arguments,
                                message: format!("Revert {}?", migration.name),
                                detail: "This runs `bin/rails db:migrate:down`, which undoes \
                                         the migration, so the columns or tables it added and \
                                         their data are lost."
                                    .to_string(),
                            },
                        };
                        CommandChoice {
                            run,
                            detail: migration_detail(&migration.version),
                            label: migration.name,
                        }
                    })
                    .collect::<Vec<_>>();

                workspace
                    .update_in(cx, |workspace, window, cx| {
                        if choices.is_empty() {
                            let message = match (status.is_some(), direction) {
                                (false, _) => "This project has no migrations in db/migrate.",
                                (true, MigrationDirection::Up) => "Every migration has run.",
                                (true, MigrationDirection::Down) => "No migration has run yet.",
                            };
                            workspace.show_error(message.to_string(), cx);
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
            let status = migration_status(workspace, project_root.clone(), cx);
            cx.spawn_in(window, async move |workspace, cx| {
                let mut migrations = read_migrations(fs.as_ref(), &project_root).await;
                // Pending migrations are not counted by `STEP`, so leave them
                // out: by their status, or else by the schema's version.
                if let Some(status) = status.await {
                    migrations.retain(|migration| {
                        status.get(&migration.version).copied().unwrap_or(false)
                    });
                } else if let Some(schema_version) = fs
                    .load(&project_root.join("db/schema.rb"))
                    .await
                    .ok()
                    .and_then(|contents| parse_schema_version(&contents))
                {
                    migrations.retain(|migration| migration.version <= schema_version);
                }
                let choices = migrations
                    .into_iter()
                    .enumerate()
                    .map(|(index, migration)| {
                        let step = index + 1;
                        CommandChoice {
                            run: ChoiceRun::ConfirmedRailsCommand {
                                arguments: vec!["db:rollback".to_string(), format!("STEP={step}")],
                                message: format!("Roll back through {}?", migration.name),
                                detail: format!(
                                    "This runs `bin/rails db:rollback STEP={step}`, which undoes \
                                     the last {step} migrations, so the columns or tables they \
                                     added and their data are lost."
                                ),
                            },
                            label: migration.name,
                            detail: format!(
                                "STEP={step} · {}",
                                migration_detail(&migration.version)
                            ),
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
                            "Pick the migration to roll back through… (db:rollback STEP=n)",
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

/// Whether each migration has run, by version, from `db:migrate:status`;
/// `None` when it can't tell, such as before the database exists.
fn migration_status(
    workspace: &Workspace,
    project_root: PathBuf,
    cx: &mut App,
) -> Task<Option<HashMap<String, bool>>> {
    let output = rails_output(
        workspace,
        project_root,
        vec!["db:migrate:status".to_string()],
        cx,
    );
    // A database that doesn't answer would hold the picker back with no
    // feedback, so after a while it opens with every migration instead.
    let timeout = cx.background_executor().timer(MIGRATION_STATUS_TIMEOUT);
    cx.background_spawn(async move {
        let output = match futures::future::select(pin!(output), timeout).await {
            Either::Left((output, _)) => output.log_err()?,
            Either::Right(_) => return None,
        };
        let status = parse_migration_status(&output);
        (!status.is_empty()).then_some(status)
    })
}

const MIGRATION_STATUS_TIMEOUT: Duration = Duration::from_secs(6);

/// The `up` or `down` of each version in `db:migrate:status` output.
fn parse_migration_status(output: &str) -> HashMap<String, bool> {
    output
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let applied = match words.next()? {
                "up" => true,
                "down" => false,
                _ => return None,
            };
            let version = words.next()?;
            version
                .chars()
                .all(|character| character.is_ascii_digit())
                .then(|| (version.to_string(), applied))
        })
        .collect()
}

/// When the migration was written, from its version, such as
/// `2024-01-02 10:30` for `20240102103000`; the version itself otherwise.
fn migration_detail(version: &str) -> String {
    let digit = |range: std::ops::Range<usize>| version.get(range).unwrap_or_default();
    if version.len() < 12 || !version.chars().all(|character| character.is_ascii_digit()) {
        return version.to_string();
    }
    format!(
        "{}-{}-{} {}:{}",
        digit(0..4),
        digit(4..6),
        digit(6..8),
        digit(8..10),
        digit(10..12)
    )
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
        "Pick the database system to change to… (db:system:change)",
        choices,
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
                let lockfile = fs
                    .load(&project_root.join("Gemfile.lock"))
                    .await
                    .unwrap_or_default();
                let named = parse_lockfile_dependencies(&lockfile);
                let mut gems = parse_lockfile_specs(&lockfile);
                // The gems the Gemfile names come before their dependencies.
                gems.sort_by_key(|(gem, _)| !named.contains(gem));
                let choices = gems
                    .into_iter()
                    .map(|(gem, version)| CommandChoice {
                        run: run_for(&gem),
                        detail: if named.contains(&gem) {
                            format!("{version} · in Gemfile")
                        } else {
                            version
                        },
                        label: gem,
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
                let lockfile = fs
                    .load(&project_root.join("Gemfile.lock"))
                    .await
                    .unwrap_or_default();
                let versions = parse_lockfile_specs(&lockfile)
                    .into_iter()
                    .collect::<HashMap<_, _>>();
                let choices = parse_lockfile_dependencies(&lockfile)
                    .into_iter()
                    .map(|gem| CommandChoice {
                        run: ChoiceRun::BundleCommand(bundle_arguments(subcommand, &gem)),
                        detail: match versions.get(&gem) {
                            Some(version) => format!("{version} · bundle {subcommand}"),
                            None => format!("bundle {subcommand}"),
                        },
                        label: gem,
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
                            "Pick a script to run… (rails runner)",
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
    with_generators(
        workspace,
        window,
        cx,
        |workspace, generators, _, window, cx| {
            let choices = generators
                .into_iter()
                .map(|generator| CommandChoice {
                    run: ChoiceRun::OpenGeneratorForm(generator.name.clone()),
                    label: generator.name,
                    detail: generator.group,
                })
                .collect();
            toggle_command_picker(
                workspace,
                "Pick a generator… (rails generate)",
                choices,
                window,
                cx,
            );
        },
    );
}

/// Opens the dialog that removes what a generator made, with `rails destroy`,
/// offering the same generators as Generate….
pub(crate) fn toggle_destroy_dialog(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_generators(
        workspace,
        window,
        cx,
        |workspace, generators, project_root, window, cx| {
            let workspace_handle = cx.weak_entity();
            let generators = generators
                .into_iter()
                .map(|generator| generator.name)
                .collect();
            workspace.toggle_modal(window, cx, |window, cx| {
                DestroyDialog::new(workspace_handle, generators, project_root, window, cx)
            });
        },
    );
}

/// Calls `open` with the generators the project's `rails generate` lists, or
/// reports why there are none.
fn with_generators(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    open: impl FnOnce(&mut Workspace, Vec<Generator>, PathBuf, &mut Window, &mut Context<Workspace>)
    + 'static,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let output = rails_output(
                workspace,
                project_root.clone(),
                vec!["generate".to_string()],
                cx,
            );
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
                        open(workspace, generators, project_root, window, cx);
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Opens the dialog made for a generator, or else a form built from what its
/// `--help` says it takes.
pub(crate) fn toggle_generator_form(
    workspace: &mut Workspace,
    generator: String,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let model_generator = ModelGenerator::from_name(&generator);
    if matches!(generator.as_str(), "controller" | "migration") || model_generator.is_some() {
        with_rails_project_root(
            workspace,
            window,
            cx,
            move |workspace, project_root, window, cx| {
                let workspace_handle = cx.weak_entity();
                match (generator.as_str(), model_generator) {
                    ("controller", _) => workspace.toggle_modal(window, cx, |window, cx| {
                        ControllerGeneratorDialog::new(workspace_handle, project_root, window, cx)
                    }),
                    ("migration", _) => workspace.toggle_modal(window, cx, |window, cx| {
                        MigrationGeneratorDialog::new(workspace_handle, project_root, window, cx)
                    }),
                    (_, Some(model_generator)) => {
                        workspace.toggle_modal(window, cx, |window, cx| {
                            ModelGeneratorDialog::new(
                                model_generator,
                                workspace_handle,
                                project_root,
                                window,
                                cx,
                            )
                        })
                    }
                    _ => {}
                }
            },
        );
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
                                "Pick an accessory or type its name… (kamal accessory)",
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

/// Arguments for `rails app:template` with the template at `location`.
fn app_template_arguments(location: &str) -> Vec<String> {
    vec![
        "app:template".to_string(),
        format!("LOCATION={}", location.trim()),
    ]
}

/// Whether a project file looks like an app template: a Ruby file named for
/// one, outside the app's own code.
fn is_app_template(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let is_app_code = ["app/", "test/", "spec/", "db/", "vendor/", "node_modules/"]
        .iter()
        .any(|folder| path.starts_with(folder));
    file_name.ends_with(".rb") && file_name.contains("template") && !is_app_code
}

/// Picks one of the project's app templates, or takes a typed path or URL,
/// and applies it with `rails app:template`.
pub(crate) fn toggle_app_template_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        |workspace, project_root, window, cx| {
            let choices = workspace
                .project()
                .read(cx)
                .visible_worktrees(cx)
                .filter(|worktree| worktree.read(cx).abs_path().as_ref() == project_root)
                .flat_map(|worktree| {
                    worktree
                        .read(cx)
                        .files(false, 0)
                        .map(|entry| entry.path.as_unix_str().to_string())
                        .filter(|path| is_app_template(path))
                        .collect::<Vec<_>>()
                })
                .map(|path| CommandChoice {
                    run: ChoiceRun::RailsCommand(app_template_arguments(&path)),
                    label: path,
                    detail: "rails app:template".to_string(),
                })
                .collect();
            let workspace_handle = cx.weak_entity();
            workspace.toggle_modal(window, cx, |window, cx| {
                CommandPicker::new(
                    "Pick a template, or type its path or URL… (rails app:template)",
                    choices,
                    Some(Box::new(|location: &str| CommandChoice {
                        label: location.to_string(),
                        detail: "rails app:template".to_string(),
                        run: ChoiceRun::RailsCommand(app_template_arguments(location)),
                    })),
                    workspace_handle,
                    window,
                    cx,
                )
            });
        },
    );
}

/// Whether a relative path stays inside the folder it's relative to, without
/// being that folder itself.
pub(crate) fn is_path_inside_project(path: &str) -> bool {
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
                            "Pick the log to clear… (rails log:clear)",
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
                                "Pick an encrypted file or type its path… (rails encrypted)",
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
}

impl KamalInput {
    fn placeholder(self) -> &'static str {
        match self {
            Self::ServerExec => "Type a command to run on the servers…",
            Self::LockMessage => "Type why the deploys are locked…",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::ServerExec => "kamal server exec",
            Self::LockMessage => "kamal lock acquire",
        }
    }

    fn arguments(self, text: &str) -> Vec<String> {
        let text = text.trim();
        match self {
            Self::ServerExec => vec!["server".into(), "exec".into(), text.into()],
            Self::LockMessage => {
                vec!["lock".into(), "acquire".into(), format!("--message={text}")]
            }
        }
    }
}

/// The Bundler commands that take typed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BundleInput {
    /// A plugin's name and options for `bundle plugin install`.
    PluginInstall,
}

impl BundleInput {
    fn placeholder(self) -> &'static str {
        match self {
            Self::PluginInstall => "Type the plugin's name and options…",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::PluginInstall => "bundle plugin install",
        }
    }

    fn arguments(self, text: &str) -> Vec<String> {
        let text = text.trim();
        let mut arguments: Vec<String> = match self {
            Self::PluginInstall => vec!["plugin".into(), "install".into()],
        };
        arguments.extend(split_command_line(text));
        arguments
    }
}

/// `text` split into words the way a shell would, or at spaces when its
/// quotes don't close.
fn split_command_line(text: &str) -> Vec<String> {
    shlex::split(text).unwrap_or_else(|| text.split_whitespace().map(str::to_string).collect())
}

/// Gems people run with `bundle exec`, by the gem and its executable.
const BUNDLE_EXECUTABLES: &[(&str, &str)] = &[
    ("rubocop", "rubocop"),
    ("standard", "standardrb"),
    ("brakeman", "brakeman"),
    ("bundler-audit", "bundle-audit"),
    ("rspec-core", "rspec"),
    ("rake", "rake"),
    ("erb_lint", "erb_lint"),
    ("haml_lint", "haml-lint"),
    ("slim_lint", "slim-lint"),
    ("rufo", "rufo"),
    ("reek", "reek"),
    ("rails_best_practices", "rails_best_practices"),
    ("database_consistency", "database_consistency"),
    ("i18n-tasks", "i18n-tasks"),
    ("annotaterb", "annotaterb"),
    ("annotate", "annotate"),
    ("sorbet", "srb"),
    ("steep", "steep"),
    ("yard", "yard"),
    ("foreman", "foreman"),
    ("sidekiq", "sidekiq"),
    ("good_job", "good_job"),
    ("debug", "rdbg"),
];

/// The executables of `BUNDLE_EXECUTABLES` whose gem is in the bundle, with
/// that gem.
fn bundle_executables(lockfile: &str) -> Vec<(&'static str, &'static str)> {
    let gems = parse_lockfile_specs(lockfile)
        .into_iter()
        .map(|(gem, _)| gem)
        .collect::<std::collections::HashSet<_>>();
    BUNDLE_EXECUTABLES
        .iter()
        .filter(|(gem, _)| gems.contains(*gem))
        .copied()
        .collect()
}

/// Picks a common executable from the bundle, or takes a typed command, and
/// runs it with `bundle exec`.
pub(crate) fn toggle_bundle_exec_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let arguments = |command: &str| {
        let mut arguments = vec!["exec".to_string()];
        arguments.extend(split_command_line(command.trim()));
        arguments
    };
    with_project_file(
        workspace,
        "Gemfile.lock",
        window,
        cx,
        move |lockfile| {
            bundle_executables(&lockfile)
                .into_iter()
                .map(|(gem, executable)| CommandChoice {
                    run: ChoiceRun::BundleCommand(arguments(executable)),
                    label: executable.to_string(),
                    detail: format!("bundle exec · {gem}"),
                })
                .collect()
        },
        "Pick a command, or type one with its options, as in rubocop -a… (bundle exec)",
        move |command| CommandChoice {
            label: command.to_string(),
            detail: "bundle exec".to_string(),
            run: ChoiceRun::BundleCommand(arguments(command)),
        },
    );
}

/// The plugins `bundle plugin list` prints: each name is followed by a line
/// of dashes, then its commands.
fn parse_plugin_list(output: &str) -> Vec<String> {
    let lines = output.lines().collect::<Vec<_>>();
    lines
        .windows(2)
        .filter(|pair| pair[1].trim() == "-----" && !pair[0].trim().is_empty())
        .map(|pair| pair[0].trim().to_string())
        .collect()
}

/// Picks an installed Bundler plugin, or takes a typed name, and removes it
/// with `bundle plugin uninstall`.
pub(crate) fn toggle_bundle_plugin_uninstall_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let arguments = |plugin: &str| {
        vec![
            "plugin".to_string(),
            "uninstall".to_string(),
            plugin.trim().to_string(),
        ]
    };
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
                vec!["plugin".to_string(), "list".to_string()],
                false,
                cx,
            );
            cx.spawn_in(window, async move |workspace, cx| {
                let choices = parse_plugin_list(&output.await.log_err().unwrap_or_default())
                    .into_iter()
                    .map(|plugin| CommandChoice {
                        run: ChoiceRun::BundleCommand(arguments(&plugin)),
                        label: plugin,
                        detail: "bundle plugin uninstall".to_string(),
                    })
                    .collect();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                "Pick a plugin, or type its name… (bundle plugin uninstall)",
                                choices,
                                Some(Box::new(move |plugin: &str| CommandChoice {
                                    label: plugin.to_string(),
                                    detail: "bundle plugin uninstall".to_string(),
                                    run: ChoiceRun::BundleCommand(arguments(plugin)),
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

/// Tools Rails apps commonly ask mise for.
const MISE_TOOLS: &[(&str, &str)] = &[
    ("ruby", "The Ruby the app runs on"),
    ("node", "For jsbundling-rails and cssbundling-rails"),
    ("bun", "For jsbundling-rails with Bun"),
    ("yarn", "For jsbundling-rails with Yarn"),
    ("pnpm", "For jsbundling-rails with pnpm"),
];

/// The mise commands that pick something, or take typed text, before they run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MisePick {
    /// A tool to add to the project's mise.toml with `mise use`.
    Use,
    /// One of the project's own tools to remove with `mise unuse`.
    Unuse,
    /// A tool, or `tool@version`, to install with `mise install`.
    Install,
    /// One of the project's tools to upgrade with `mise upgrade`.
    Upgrade,
    /// A task to run with `mise run`.
    RunTask,
    /// A task to run and rerun on changes with `mise watch`.
    WatchTask,
    /// A command to run with the project's tools, with `mise exec`.
    Exec,
    /// A tool whose available versions `mise ls-remote` lists.
    Versions,
    /// A tool whose newest version `mise latest` prints.
    Latest,
    /// A tool `mise tool` describes.
    ToolInfo,
    /// A tool whose installation folder `mise where` prints.
    Where,
    /// An executable whose path `mise which` prints.
    Which,
    /// An installed `tool@version` to remove with `mise uninstall`.
    Uninstall,
    /// Words to look for in mise's registry with `mise search`.
    Search,
    /// A `NAME=value` to put in mise.toml's env with `mise set`.
    SetVariable,
    /// One of the project's variables to remove with `mise unset`.
    UnsetVariable,
    /// A setting and value to set with `mise settings set`.
    SetSetting,
    /// A plugin to install with `mise plugins install`.
    PluginInstall,
    /// An installed plugin to remove with `mise plugins uninstall`.
    PluginUninstall,
}

impl MisePick {
    /// The `mise` command whose output lists the choices, if any.
    fn list_arguments(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Unuse => Some(&["ls", "--local", "--no-header"]),
            Self::Install
            | Self::Upgrade
            | Self::Versions
            | Self::Latest
            | Self::ToolInfo
            | Self::Where
            | Self::Which => Some(&["ls", "--current", "--no-header"]),
            Self::RunTask | Self::WatchTask => Some(&["tasks", "ls", "--no-header"]),
            Self::Uninstall => Some(&["ls", "--installed", "--no-header"]),
            Self::UnsetVariable => Some(&["set"]),
            Self::PluginUninstall => Some(&["plugins", "ls"]),
            Self::Use
            | Self::Exec
            | Self::Search
            | Self::SetVariable
            | Self::SetSetting
            | Self::PluginInstall => None,
        }
    }

    /// The choices, by label and description, from the output of
    /// `list_arguments`.
    fn choices(self, output: &str) -> Vec<(String, String)> {
        let first_words = || {
            parse_mise_tools(output)
                .into_iter()
                .map(|name| (name, String::new()))
                .collect()
        };
        match self {
            Self::Use => MISE_TOOLS
                .iter()
                .map(|(tool, description)| (tool.to_string(), description.to_string()))
                .collect(),
            Self::RunTask | Self::WatchTask => parse_mise_tasks(output),
            Self::Uninstall => parse_mise_installed(output)
                .into_iter()
                .map(|version| (version, String::new()))
                .collect(),
            Self::Unuse
            | Self::Install
            | Self::Upgrade
            | Self::Versions
            | Self::Latest
            | Self::ToolInfo
            | Self::Where
            | Self::Which
            | Self::UnsetVariable
            | Self::PluginUninstall => first_words(),
            Self::Exec
            | Self::Search
            | Self::SetVariable
            | Self::SetSetting
            | Self::PluginInstall => Vec::new(),
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Use => "Pick a tool, or type one with its version, as in ruby@3.4… (mise use)",
            Self::Unuse => "Pick a tool, or type its name… (mise unuse)",
            Self::Install => {
                "Pick a tool, or type one with its version, as in node@22… (mise install)"
            }
            Self::Upgrade => "Pick a tool, or type its name… (mise upgrade)",
            Self::RunTask => "Pick a task, or type one with its arguments… (mise run)",
            Self::WatchTask => "Pick a task to rerun when files change… (mise watch)",
            Self::Exec => {
                "Type a command to run with the project's tools, as in node --version… (mise exec)"
            }
            Self::Versions => "Pick a tool, or type its name… (mise ls-remote)",
            Self::Latest => {
                "Pick a tool, or type it with a version prefix, as in ruby@3… (mise latest)"
            }
            Self::ToolInfo => "Pick a tool, or type its name… (mise tool)",
            Self::Where => "Pick a tool, or type its name… (mise where)",
            Self::Which => "Pick a tool, or type an executable, as in bundle… (mise which)",
            Self::Uninstall => {
                "Pick an installed version, or type one, as in ruby@3.3… (mise uninstall)"
            }
            Self::Search => "Type what to look for, as in postgres… (mise search)",
            Self::SetVariable => {
                "Type a variable and its value, as in RAILS_ENV=development… (mise set)"
            }
            Self::UnsetVariable => "Pick a variable, or type its name… (mise unset)",
            Self::SetSetting => {
                "Type a setting and its value, as in experimental true… (mise settings set)"
            }
            Self::PluginInstall => {
                "Type a plugin's name, or its name and Git URL… (mise plugins install)"
            }
            Self::PluginUninstall => "Pick a plugin, or type its name… (mise plugins uninstall)",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::Use => "mise use",
            Self::Unuse => "mise unuse",
            Self::Install => "mise install",
            Self::Upgrade => "mise upgrade",
            Self::RunTask => "mise run",
            Self::WatchTask => "mise watch",
            Self::Exec => "mise exec",
            Self::Versions => "mise ls-remote",
            Self::Latest => "mise latest",
            Self::ToolInfo => "mise tool",
            Self::Where => "mise where",
            Self::Which => "mise which",
            Self::Uninstall => "mise uninstall",
            Self::Search => "mise search",
            Self::SetVariable => "mise set",
            Self::UnsetVariable => "mise unset",
            Self::SetSetting => "mise settings set",
            Self::PluginInstall => "mise plugins install",
            Self::PluginUninstall => "mise plugins uninstall",
        }
    }

    fn arguments(self, text: &str) -> Vec<String> {
        let command: &[&str] = match self {
            Self::Use => &["use"],
            Self::Unuse => &["unuse"],
            Self::Install => &["install"],
            Self::Upgrade => &["upgrade"],
            Self::RunTask => &["run"],
            Self::WatchTask => &["watch"],
            Self::Exec => &["exec", "--"],
            Self::Versions => &["ls-remote"],
            Self::Latest => &["latest"],
            Self::ToolInfo => &["tool"],
            Self::Where => &["where"],
            Self::Which => &["which"],
            Self::Uninstall => &["uninstall"],
            Self::Search => &["search"],
            Self::SetVariable => &["set"],
            Self::UnsetVariable => &["unset"],
            Self::SetSetting => &["settings", "set"],
            Self::PluginInstall => &["plugins", "install"],
            Self::PluginUninstall => &["plugins", "uninstall"],
        };
        let mut arguments = command
            .iter()
            .map(|argument| argument.to_string())
            .collect::<Vec<_>>();
        arguments.extend(split_command_line(text.trim()));
        arguments
    }
}

/// The installed versions `mise ls --installed --no-header` prints, as
/// `tool@version`.
fn parse_mise_installed(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some(format!("{}@{}", words.next()?, words.next()?))
        })
        .collect()
}

/// The first word of each line of a mise listing, such as the tools of
/// `mise ls --no-header` or the variables of `mise set`, without repeats.
fn parse_mise_tools(output: &str) -> Vec<String> {
    let mut tools = Vec::new();
    for line in output.lines() {
        if let Some(tool) = line.split_whitespace().next()
            && !tools.iter().any(|known| known == tool)
        {
            tools.push(tool.to_string());
        }
    }
    tools
}

/// The tasks `mise tasks ls --no-header` prints, with their descriptions.
fn parse_mise_tasks(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (name, description) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            (!name.is_empty()).then(|| (name.to_string(), description.trim().to_string()))
        })
        .collect()
}

/// Opens the picker for `pick`, listing what mise prints for it when it has
/// choices to offer, and takes typed text too.
pub(crate) fn toggle_mise_picker(
    workspace: &mut Workspace,
    pick: MisePick,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    fn open(
        workspace: &mut Workspace,
        pick: MisePick,
        output: &str,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let choices = pick
            .choices(output)
            .into_iter()
            .map(|(name, description)| CommandChoice {
                run: ChoiceRun::MiseCommand(pick.arguments(&name)),
                label: name,
                detail: if description.is_empty() {
                    pick.detail().to_string()
                } else {
                    format!("{} · {description}", pick.detail())
                },
            })
            .collect();
        let workspace_handle = cx.weak_entity();
        workspace.toggle_modal(window, cx, |window, cx| {
            CommandPicker::new(
                pick.placeholder(),
                choices,
                Some(Box::new(move |text: &str| CommandChoice {
                    label: text.to_string(),
                    detail: pick.detail().to_string(),
                    run: ChoiceRun::MiseCommand(pick.arguments(text)),
                })),
                workspace_handle,
                window,
                cx,
            )
        });
    }

    let Some(list_arguments) = pick.list_arguments() else {
        open(workspace, pick, "", window, cx);
        return;
    };
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let output = project_output(
                workspace,
                PathBuf::from("mise"),
                "mise",
                project_root,
                list_arguments
                    .iter()
                    .map(|argument| argument.to_string())
                    .collect(),
                false,
                cx,
            );
            cx.spawn_in(window, async move |workspace, cx| {
                let output = output.await.log_err().unwrap_or_default();
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        open(workspace, pick, &output, window, cx)
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// The settings a `.bundle/config` holds, by the name `bundle config` takes,
/// with their values.
fn parse_bundle_settings(config: &str) -> Vec<(String, String)> {
    config
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            let name = key.trim().strip_prefix("BUNDLE_")?;
            let value = value.trim().trim_matches(['"', '\'']).to_string();
            Some((name.to_lowercase().replace("__", "."), value))
        })
        .collect()
}

/// The platforms listed under `PLATFORMS` in a `Gemfile.lock`.
fn parse_lockfile_platforms(lockfile: &str) -> Vec<String> {
    let mut platforms = Vec::new();
    let mut in_platforms = false;
    for line in lockfile.lines() {
        if !line.starts_with(' ') {
            in_platforms = line.trim() == "PLATFORMS";
            continue;
        }
        if in_platforms && let Some(platform) = line.split_whitespace().next() {
            platforms.push(platform.to_string());
        }
    }
    platforms
}

/// Platforms apps commonly deploy to or develop on, offered to add to the lockfile.
const COMMON_PLATFORMS: &[&str] = &[
    "x86_64-linux",
    "aarch64-linux",
    "x86_64-linux-musl",
    "aarch64-linux-musl",
    "arm64-darwin",
    "x86_64-darwin",
    "ruby",
];

/// Picks one of this project's Bundler settings, or takes a typed name, and
/// removes it with `bundle config unset --local`.
pub(crate) fn toggle_bundle_config_unset_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let arguments = |setting: &str| {
        vec![
            "config".to_string(),
            "unset".to_string(),
            "--local".to_string(),
            setting.trim().to_string(),
        ]
    };
    with_project_file(
        workspace,
        ".bundle/config",
        window,
        cx,
        move |config| {
            parse_bundle_settings(&config)
                .into_iter()
                .map(|(setting, value)| CommandChoice {
                    run: ChoiceRun::BundleCommand(arguments(&setting)),
                    label: setting,
                    detail: value,
                })
                .collect()
        },
        "Pick a setting to remove, or type its name… (bundle config unset --local)",
        move |setting| CommandChoice {
            label: setting.to_string(),
            detail: "bundle config unset --local".to_string(),
            run: ChoiceRun::BundleCommand(arguments(setting)),
        },
    );
}

/// Picks a platform, or takes a typed one, and adds it to the lockfile with
/// `bundle lock --add-platform`, or removes one the lockfile has with
/// `--remove-platform`.
pub(crate) fn toggle_bundle_lock_platform_picker(
    workspace: &mut Workspace,
    add: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let flag = if add {
        "--add-platform"
    } else {
        "--remove-platform"
    };
    let arguments = move |platform: &str| {
        vec![
            "lock".to_string(),
            flag.to_string(),
            platform.trim().to_string(),
        ]
    };
    let placeholder = if add {
        "Pick a platform to add, or type one… (bundle lock --add-platform)"
    } else {
        "Pick a platform to remove… (bundle lock --remove-platform)"
    };
    with_project_file(
        workspace,
        "Gemfile.lock",
        window,
        cx,
        move |lockfile| {
            let listed = parse_lockfile_platforms(&lockfile);
            let platforms = if add {
                COMMON_PLATFORMS
                    .iter()
                    .map(|platform| platform.to_string())
                    .filter(|platform| !listed.contains(platform))
                    .collect()
            } else {
                listed
            };
            platforms
                .into_iter()
                .map(|platform| CommandChoice {
                    run: ChoiceRun::BundleCommand(arguments(&platform)),
                    label: platform,
                    detail: format!("bundle lock {flag}"),
                })
                .collect()
        },
        placeholder,
        move |platform| CommandChoice {
            label: platform.to_string(),
            detail: format!("bundle lock {flag}"),
            run: ChoiceRun::BundleCommand(arguments(platform)),
        },
    );
}

/// Reads `relative_path` in the project, empty when it's missing, and opens a
/// picker over the choices `choices` makes of it that also takes typed text.
fn with_project_file(
    workspace: &mut Workspace,
    relative_path: &'static str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    choices: impl FnOnce(String) -> Vec<CommandChoice> + 'static,
    placeholder: &'static str,
    typed: impl Fn(&str) -> CommandChoice + 'static,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        move |workspace, project_root, window, cx| {
            let fs = workspace.app_state().fs.clone();
            cx.spawn_in(window, async move |workspace, cx| {
                let text = fs
                    .load(&project_root.join(relative_path))
                    .await
                    .unwrap_or_default();
                let choices = choices(text);
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let workspace_handle = cx.weak_entity();
                        workspace.toggle_modal(window, cx, |window, cx| {
                            CommandPicker::new(
                                placeholder,
                                choices,
                                Some(Box::new(typed)),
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
        "Pick a command to read its manual… (bundle help)",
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
        "Pick a section of the configuration reference… (kamal docs)",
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
                    "--format=%H%x09%cr%x09%s".to_string(),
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
                    .filter_map(|line| {
                        let (version, rest) = line.split_once('\t')?;
                        let (committed, subject) = rest.split_once('\t')?;
                        Some((version, committed, subject))
                    })
                    .map(|(version, committed, subject)| CommandChoice {
                        label: subject.to_string(),
                        detail: format!("{} · {committed}", version.get(..12).unwrap_or(version)),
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
                                "Pick a commit or type a version to roll back to… (kamal rollback)",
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
    project_command_output(
        workspace.project(),
        program,
        display_name,
        project_root,
        arguments,
        require_success,
        cx,
    )
}

/// The output of `program` with `arguments`, run in `project_root` with the
/// environment the project's shell would give it, such as mise's Ruby.
pub(crate) fn project_command_output(
    project: &Entity<Project>,
    program: PathBuf,
    display_name: &'static str,
    project_root: PathBuf,
    arguments: Vec<String>,
    require_success: bool,
    cx: &mut App,
) -> Task<Result<String>> {
    let environment = project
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
            on_confirm: None,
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
    /// Told the index in `choices` of the choice picked, before it runs.
    on_confirm: Option<Box<dyn Fn(usize, &mut App)>>,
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
        // Choices whose label matches come before those only their detail
        // matches, so typing a name finds it before the entries that merely
        // mention it.
        let (label_matches, detail_matches): (Vec<_>, Vec<_>) = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                choice.label.to_lowercase().contains(&query)
                    || choice.detail.to_lowercase().contains(&query)
            })
            .partition(|(_, choice)| choice.label.to_lowercase().contains(&query));
        self.matches = label_matches
            .into_iter()
            .chain(detail_matches)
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
        if let (Some(on_confirm), Some(choice_index)) =
            (&self.on_confirm, self.matches.get(self.selected_index))
        {
            on_confirm(*choice_index, cx);
        }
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
            ChoiceRun::ConfirmedRailsCommand {
                arguments,
                message,
                detail,
            } => {
                let arguments = arguments.clone();
                let message = message.clone();
                let detail = detail.clone();
                self.dismissed(window, cx);
                self.workspace
                    .update(cx, |_, cx| {
                        run_rails_command_after_confirmation(
                            arguments, &message, &detail, "Revert", window, cx,
                        )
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
            ChoiceRun::MiseCommand(arguments) => {
                let arguments = arguments.clone();
                self.dismissed(window, cx);
                self.workspace
                    .update(cx, |workspace, cx| {
                        run_mise_command(workspace, arguments, window, cx)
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
                            options_dialog::toggle_kamal_exec(
                                workspace,
                                Some(accessory),
                                window,
                                cx,
                            )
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
            ChoiceRun::OpenUrl(url) => {
                let url = url.clone();
                self.dismissed(window, cx);
                cx.open_url(&url);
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
            ChoiceRun::OpenDeclaration(declaration) => {
                let declaration = *declaration;
                let workspace = self.workspace.clone();
                self.dismissed(window, cx);
                // Deferred so this picker is closed before the dialog opens.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| declaration.open(workspace, window, cx))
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
                        .min_w_0()
                        .child(Label::new(choice.label.clone()).flex_none())
                        .child(
                            Label::new(choice.detail.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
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
            app_template_arguments(" lib/templates/api_template.rb "),
            vec!["app:template", "LOCATION=lib/templates/api_template.rb"]
        );
        assert!(is_app_template("template.rb"));
        assert!(is_app_template("lib/templates/api_template.rb"));
        assert!(!is_app_template("app/models/template.rb"));
        assert!(!is_app_template(
            "lib/templates/erb/scaffold/index.html.erb"
        ));
        assert!(!is_app_template("lib/tasks/cleanup.rb"));
        assert!(is_path_inside_project("engines/billing"));
        assert!(is_path_inside_project("./engines/../billing"));
        for outside in [
            "../billing",
            "/tmp/billing",
            "~/billing",
            "engines/../../billing",
            ".",
            "--mountable",
        ] {
            assert!(
                !is_path_inside_project(outside),
                "{outside} should be refused"
            );
        }
        assert!(is_encrypted_file("config/payments.yml.enc"));
        assert!(!is_encrypted_file("config/credentials.yml.enc"));
        assert!(!is_encrypted_file("config/credentials/production.yml.enc"));
        assert!(!is_encrypted_file("config/database.yml"));
    }

    #[test]
    fn test_bundle_input_arguments() {
        assert_eq!(
            BundleInput::PluginInstall.arguments("bundler-graph --source https://example.com"),
            vec![
                "plugin",
                "install",
                "bundler-graph",
                "--source",
                "https://example.com"
            ]
        );
        let lockfile = "GEM\n  remote: https://rubygems.org/\n  specs:\n    rubocop (1.60.0)\n      parser (>= 3.3)\n    rspec-core (3.13.0)\n    rake (13.1.0)\n\nDEPENDENCIES\n  rubocop\n";
        assert_eq!(
            bundle_executables(lockfile),
            vec![
                ("rubocop", "rubocop"),
                ("rspec-core", "rspec"),
                ("rake", "rake")
            ]
        );
        assert_eq!(
            parse_plugin_list("bundler-graph\n-----\n  graph\n\nbundler-why\n-----\n  why\n\n"),
            vec!["bundler-graph", "bundler-why"]
        );
        assert!(parse_plugin_list("No plugins installed\n").is_empty());
    }

    #[test]
    fn test_parse_mise_output() {
        assert_eq!(
            parse_mise_tools(
                "ruby  3.4.13  ~/app/mise.toml  3.4\nnode  22.1.0  ~/app/mise.toml  22\nnode  20.0.0  ~/app/.nvmrc  20\n"
            ),
            vec!["ruby", "node"]
        );
        assert!(parse_mise_tools("").is_empty());
        assert_eq!(
            parse_mise_tasks("db:setup\nhello     Says hi\n\n"),
            vec![
                ("db:setup".to_string(), String::new()),
                ("hello".to_string(), "Says hi".to_string()),
            ]
        );
        assert_eq!(
            parse_mise_installed(
                "node  22.18.0\nruby  3.4.7  ~/.config/mise/config.toml  latest\n"
            ),
            vec!["node@22.18.0", "ruby@3.4.7"]
        );
        assert_eq!(
            MisePick::UnsetVariable
                .choices("RAILS_ENV  development ~/app/mise.toml\nFOO  bar baz ~/app/mise.toml\n"),
            vec![
                ("RAILS_ENV".to_string(), String::new()),
                ("FOO".to_string(), String::new()),
            ]
        );
        assert_eq!(
            MisePick::Exec.arguments("node --version"),
            vec!["exec", "--", "node", "--version"]
        );
        assert_eq!(
            MisePick::SetVariable.arguments("SECRET=\"a b\""),
            vec!["set", "SECRET=a b"]
        );
        assert_eq!(MisePick::Use.choices("").len(), MISE_TOOLS.len());
    }

    #[test]
    fn test_bundle_settings_and_platforms() {
        assert_eq!(
            parse_bundle_settings(
                "---\nBUNDLE_JOBS: \"4\"\nBUNDLE_WITHOUT: \"development:test\"\nBUNDLE_BUILD__PG: \"--with-pg-config=/opt/pg\"\n"
            ),
            vec![
                ("jobs".to_string(), "4".to_string()),
                ("without".to_string(), "development:test".to_string()),
                (
                    "build.pg".to_string(),
                    "--with-pg-config=/opt/pg".to_string()
                ),
            ]
        );
        let lockfile = "GEM\n  remote: https://rubygems.org/\n  specs:\n    rake (13.0)\n\nPLATFORMS\n  arm64-darwin-24\n  x86_64-linux\n\nDEPENDENCIES\n  rake\n";
        assert_eq!(
            parse_lockfile_platforms(lockfile),
            vec!["arm64-darwin-24", "x86_64-linux"]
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
    }

    #[test]
    fn test_migration_status() {
        let output = "\ndatabase: storage/development.sqlite3\n\n Status   Migration ID    Migration Name\n--------------------------------------------------\n   up     20240101120000  Create users\n  down    20240102103000  Add email to users\n";
        let status = parse_migration_status(output);
        assert_eq!(status.get("20240101120000"), Some(&true));
        assert_eq!(status.get("20240102103000"), Some(&false));
        assert_eq!(status.len(), 2);
        assert!(parse_migration_status("ActiveRecord::NoDatabaseError").is_empty());
        assert_eq!(migration_detail("20240102103000"), "2024-01-02 10:30");
        assert_eq!(migration_detail("1"), "1");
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
