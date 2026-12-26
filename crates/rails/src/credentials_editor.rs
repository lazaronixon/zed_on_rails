//! A visual editor of an app's encrypted credentials, `config/credentials.yml.enc`
//! and `config/credentials/<environment>.yml.enc`. The buffer holds ciphertext,
//! so the view decrypts the file with ActiveSupport, in Ruby, without booting
//! the app, and writes each change by encrypting the edited YAML the same way.

use std::{
    io::Write as _,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use anyhow::{Context as _, Result};
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use tempfile::NamedTempFile;
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::command_picker::project_command_output;
use crate::database_editor::{
    YamlEntry, deletion_range, display_value, entry_at, entry_header_end, parse_yaml, yaml_scalar,
};
use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};
use crate::yaml_file_editor::{append_to_file, set_key};

actions!(
    credentials_editor,
    [
        /// Opens the dialog that edits the selected credential.
        EditCredential,
        /// Deletes the selected credential.
        DeleteCredential,
    ]
);

const INDENT: usize = 2;
const NAME_COLUMN_WIDTH: Pixels = px(260.);
const MASK: &str = "••••••••";
/// The heading of the credentials that aren't in a section.
const GENERAL: &str = "General";
const GUIDE: &str = "https://guides.rubyonrails.org/security.html#custom-credentials";
const ENV_KEY: &str = "RAILS_MASTER_KEY";

/// Decrypts the file `ARGV[0]` with the key in `ARGV[1]`, or in
/// `RAILS_MASTER_KEY`, and prints it. With `ARGV[2]`, a JSON file of the
/// plaintext it expects and the plaintext to write, it first deletes that file,
/// then encrypts the new plaintext into the file, unless the file changed.
/// Errors it knows are told by a word on the last line of its output, as their
/// classes differ between Rails versions.
const SCRIPT: &str = r#"require "active_support"
require "active_support/encrypted_file"
require "json"

content_path, key_path, change_path = ARGV
file = ActiveSupport::EncryptedFile.new(
  content_path: content_path,
  key_path: key_path,
  env_key: "RAILS_MASTER_KEY",
  raise_if_missing_key: true
)
begin
  if change_path
    change = begin
      JSON.parse(File.read(change_path))
    ensure
      File.delete(change_path) if File.exist?(change_path)
    end
    if file.read.b != change.fetch("expected").b
      warn "changed"
      exit 1
    end
    file.write(change.fetch("contents"))
  end
  print file.read
rescue => error
  warn(
    case error.class.name
    when "ActiveSupport::EncryptedFile::MissingKeyError" then "missing-key"
    when "ActiveSupport::EncryptedFile::MissingContentError" then "missing-content"
    when "ActiveSupport::MessageEncryptor::InvalidMessage",
      "ActiveSupport::EncryptedFile::InvalidKeyLengthError" then "wrong-key"
    else error.message
    end
  )
  exit 1
end
"#;

// The files

/// Where a credentials file and its key are, relative to the app's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CredentialsPaths {
    content: String,
    key: String,
}

impl CredentialsPaths {
    fn file_name(&self) -> &str {
        self.content
            .rsplit_once('/')
            .map_or(self.content.as_str(), |(_, name)| name)
    }
}

/// The paths of the credentials file at `path`, relative to its worktree, or
/// `None` for any other file.
pub(crate) fn credentials_paths(path: &str) -> Option<CredentialsPaths> {
    let in_config =
        |folder: &str, path: &str| path == folder || path.ends_with(&format!("/{folder}"));
    if in_config("config/credentials.yml.enc", path) {
        return Some(CredentialsPaths {
            content: "config/credentials.yml.enc".to_string(),
            key: "config/master.key".to_string(),
        });
    }
    let (folder, file_name) = path.rsplit_once('/')?;
    let environment = file_name
        .strip_suffix(".yml.enc")
        .filter(|environment| !environment.is_empty())?;
    in_config("config/credentials", folder).then(|| CredentialsPaths {
        content: format!("config/credentials/{environment}.yml.enc"),
        key: format!("config/credentials/{environment}.key"),
    })
}

/// The folder of the app whose credentials file is at `content_path`.
fn app_root(content_path: &Path, paths: &CredentialsPaths) -> Option<PathBuf> {
    let depth = paths.content.split('/').count();
    content_path.ancestors().nth(depth).map(Path::to_path_buf)
}

/// What to tell about a failed run of `SCRIPT`, given as `command`.
fn failure_message(error: &anyhow::Error, command: &str, paths: &CredentialsPaths) -> String {
    let message = format!("{error:#}").replace(command, "bundle exec ruby");
    let Some(output) = message.strip_prefix("`bundle exec ruby` failed: ") else {
        return message;
    };
    let mut lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let first_line = lines.next().unwrap_or_default();
    let marker = lines.next_back().unwrap_or(first_line);
    if output.contains("Bundler::GemNotFound") {
        return "The app's gems aren't installed, so the credentials can't be decrypted. Run bundle install.".to_string();
    }
    let CredentialsPaths { content, key } = paths;
    match marker {
        "missing-key" => format!(
            "{key} is missing, so the credentials can't be read. Ask a teammate for it, or set {ENV_KEY}."
        ),
        "wrong-key" => format!(
            "The key in {key} or {ENV_KEY} isn't the one {content} was encrypted with. Ask a teammate for the right one."
        ),
        "missing-content" => format!("{content} isn't on disk yet."),
        "changed" => format!("{content} changed since it was decrypted. Try again."),
        // Ruby puts an error's message on its first line, before the trace.
        _ => format!("`bundle exec ruby` failed: {first_line}"),
    }
}

// Reading the credentials

/// A credential with a value, anywhere in the file.
#[derive(Clone)]
struct CredentialRow {
    /// Where it is among the file's keys.
    path: Vec<usize>,
    /// The top-level section it shows under, or `None` for one outside any.
    group: Option<usize>,
    /// Its keys below its section, joined by dots.
    name: String,
    /// All its keys, joined by dots, such as `aws.access_key_id`.
    full_name: String,
    value: String,
    /// Whether its value goes on over several lines, such as a list.
    multiline: bool,
}

fn credential_rows(entries: &[YamlEntry]) -> Vec<CredentialRow> {
    let mut general = Vec::new();
    let mut sections = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if entry.is_mapping() {
            add_rows(entry, vec![index], "", "", Some(index), &mut sections);
        } else {
            add_rows(entry, vec![index], "", "", None, &mut general);
        }
    }
    general.extend(sections);
    general
}

fn add_rows(
    entry: &YamlEntry,
    path: Vec<usize>,
    prefix: &str,
    full_prefix: &str,
    group: Option<usize>,
    rows: &mut Vec<CredentialRow>,
) {
    if entry.is_mapping() {
        // A section's own key is its heading, not part of its rows' names.
        let prefix = if path.len() == 1 {
            String::new()
        } else {
            format!("{prefix}{}.", entry.key)
        };
        let full_prefix = format!("{full_prefix}{}.", entry.key);
        for (index, child) in entry.children.iter().enumerate() {
            let mut child_path = path.clone();
            child_path.push(index);
            add_rows(child, child_path, &prefix, &full_prefix, group, rows);
        }
        return;
    }
    let multiline = goes_on(entry);
    rows.push(CredentialRow {
        path,
        group,
        name: format!("{prefix}{}", entry.key),
        full_name: format!("{full_prefix}{}", entry.key),
        value: if multiline {
            "…".to_string()
        } else {
            display_value(&entry.value)
        },
        multiline,
    });
}

/// Whether `entry`'s value goes on over the lines after its key, such as a
/// list or a block of text, some of whose lines may read as keys.
fn goes_on(entry: &YamlEntry) -> bool {
    entry.multiline || !entry.children.is_empty()
}

// Edits

fn applied(text: &str, (range, new_text): (Range<usize>, String)) -> Option<String> {
    let mut text = text.to_string();
    text.get(range.clone())?;
    text.replace_range(range, &new_text);
    Some(text)
}

/// Whether `name` is keys joined by dots, such as `aws.access_key_id`.
fn is_credential_name(name: &str) -> bool {
    name.split('.').all(|key| {
        !key.is_empty()
            && key
                .chars()
                .all(|character| character.is_alphanumeric() || matches!(character, '_' | '-'))
    })
}

/// The text with the credential `name` added, set to `value`.
fn added_text(text: &str, name: &str, value: &str) -> Result<String, &'static str> {
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() {
        return Err("Enter the name.");
    }
    if !is_credential_name(name) {
        return Err("Name takes keys joined by dots, such as aws.access_key_id.");
    }
    if value.is_empty() {
        return Err("Enter the value.");
    }
    let entries = parse_yaml(text).ok_or("The file holds YAML the editor can't change.")?;
    let segments = name.split('.').collect::<Vec<_>>();
    let mut level = entries.as_slice();
    for (depth, segment) in segments.iter().enumerate() {
        let Some(found) = level.iter().find(|entry| entry.key == *segment) else {
            break;
        };
        if depth + 1 == segments.len() {
            return Err(if found.is_mapping() {
                "That name holds other credentials. Add one inside it instead."
            } else {
                "The file has that credential already. Edit it instead."
            });
        }
        if !found.is_mapping() {
            return Err(
                "A credential in that name has a value of its own, so it can't hold others.",
            );
        }
        level = &found.children;
    }
    let edit = match segments.split_first() {
        Some((first, rest)) if !rest.is_empty() => {
            match entries.iter().find(|entry| entry.key == *first) {
                Some(section) => set_key(text, section, &rest.join("."), value, None),
                None => {
                    let mut code = String::new();
                    for (depth, segment) in segments.iter().enumerate() {
                        let indent = " ".repeat(INDENT * depth);
                        if depth + 1 == segments.len() {
                            code.push_str(&format!(
                                "{indent}{segment}: {}\n",
                                yaml_scalar(value, None)
                            ));
                        } else {
                            code.push_str(&format!("{indent}{segment}:\n"));
                        }
                    }
                    Some(append_to_file(text, code))
                }
            }
        }
        _ => Some(append_to_file(
            text,
            format!("{name}: {}\n", yaml_scalar(value, None)),
        )),
    };
    edit.and_then(|edit| applied(text, edit))
        .ok_or("The file holds YAML the editor can't change.")
}

/// The text with the credential at `path` set to `value`, or `None` when
/// that changes nothing or the editor can't change it.
fn edited_text(text: &str, path: &[usize], value: &str) -> Option<String> {
    let value = value.trim();
    let entries = parse_yaml(text)?;
    let entry = entry_at(&entries, path)?;
    if goes_on(entry) || display_value(&entry.value) == value {
        return None;
    }
    let replaced = text
        .get(entry.value_range.clone())
        .filter(|replaced| !replaced.is_empty());
    let code = yaml_scalar(value, replaced);
    let edit = if entry.value_range.is_empty() {
        // A key with no value yet, as `key:`.
        let header_end = entry_header_end(text, entry);
        let colon_end = text
            .get(entry.start..header_end)
            .and_then(|line| line.find(':'))
            .map_or(header_end, |colon| entry.start + colon + 1);
        (colon_end..colon_end, format!(" {code}"))
    } else {
        (entry.value_range.clone(), code)
    };
    applied(text, edit)
}

/// The text without the credential at `path`.
fn deleted_text(text: &str, path: &[usize]) -> Option<String> {
    let entries = parse_yaml(text)?;
    // A section it's the only credential of goes with it, as an empty one
    // would be read as a null.
    let mut path = path;
    while let Some((_, parent_path)) = path.split_last()
        && entry_at(&entries, parent_path).is_some_and(|parent| parent.children.len() == 1)
    {
        path = parent_path;
    }
    let entry = entry_at(&entries, path)?;
    applied(text, (deletion_range(text, entry), String::new()))
}

/// A file of the plaintext `expected` and the plaintext `contents` that
/// replaces it, in the app's `tmp` folder at `directory`, for `SCRIPT` to read
/// and delete. Only its owner can read it, and it's deleted when dropped, in
/// case the script didn't run.
fn change_file(directory: &Path, expected: &str, contents: &str) -> Result<NamedTempFile> {
    std::fs::create_dir_all(directory)
        .with_context(|| format!("Couldn't create {}", directory.display()))?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".credentials-").suffix(".json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o600));
    }
    let mut file = builder
        .tempfile_in(directory)
        .with_context(|| format!("Couldn't create a file in {}", directory.display()))?;
    let json = serde_json::to_vec(&serde_json::json!({
        "expected": expected,
        "contents": contents,
    }))?;
    file.write_all(&json)?;
    file.flush()?;
    Ok(file)
}

// Opening the editor

pub(crate) struct CredentialsVisualEditor;

impl VisualEditorProvider for CredentialsVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| credentials_paths(file.path().as_unix_str()).is_some())
    }

    fn build(
        &self,
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Box<dyn ItemHandle> {
        let workspace_handle = cx.weak_entity();
        let project = workspace.project().clone();
        Box::new(cx.new(|cx| CredentialsEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    /// The code is ciphertext, so there's no place in it to show.
    fn code_point(&self, _visual: &dyn ItemHandle, _cx: &App) -> Option<Point> {
        None
    }
}

// The view

enum Credentials {
    Loading,
    Ready {
        /// The decrypted YAML.
        text: String,
        /// Its keys, or `None` when it holds YAML the editor can't show.
        entries: Option<Vec<YamlEntry>>,
    },
    Unavailable(String),
}

/// Where the open file is, on this computer.
struct Location {
    paths: CredentialsPaths,
    app_root: PathBuf,
}

pub(crate) struct CredentialsEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    credentials: Credentials,
    rows: Vec<CredentialRow>,
    selected: Option<Vec<usize>>,
    show_values: bool,
    writing: bool,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    decrypt_task: Task<()>,
    write_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl CredentialsEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            // The file changed on disk, or was moved.
            BufferEvent::Reloaded | BufferEvent::FileHandleChanged => {
                this.decrypt(cx);
                cx.emit(ItemEvent::UpdateTab);
            }
            BufferEvent::DirtyChanged | BufferEvent::Saved => cx.emit(ItemEvent::UpdateTab),
            _ => {}
        });
        let mut this = Self {
            workspace,
            project,
            buffer,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            credentials: Credentials::Loading,
            rows: Vec::new(),
            selected: None,
            show_values: false,
            writing: false,
            context_menu: None,
            decrypt_task: Task::ready(()),
            write_task: Task::ready(()),
            _subscriptions: vec![subscription],
        };
        this.decrypt(cx);
        this
    }

    fn paths(&self, cx: &App) -> Option<CredentialsPaths> {
        credentials_paths(self.buffer.read(cx).file()?.path().as_unix_str())
    }

    fn file_name(&self, cx: &App) -> String {
        self.paths(cx)
            .map_or_else(String::new, |paths| paths.file_name().to_string())
    }

    fn location(&self, cx: &App) -> Option<Location> {
        let file = self.buffer.read(cx).file()?;
        let paths = credentials_paths(file.path().as_unix_str())?;
        let app_root = app_root(&file.as_local()?.abs_path(cx), &paths)?;
        Some(Location { paths, app_root })
    }

    /// Runs `SCRIPT` on the file, with `change_path` to write it first.
    fn run_script(
        &self,
        location: &Location,
        change_path: Option<&Path>,
        cx: &mut App,
    ) -> Task<Result<String, String>> {
        let mut arguments = vec![
            "exec".to_string(),
            "ruby".to_string(),
            "-e".to_string(),
            SCRIPT.to_string(),
            location.paths.content.clone(),
            location.paths.key.clone(),
        ];
        if let Some(change_path) = change_path {
            arguments.push(change_path.to_string_lossy().into_owned());
        }
        let command = format!("bundle {}", arguments.join(" "));
        let output = project_command_output(
            &self.project,
            PathBuf::from("bundle"),
            "bundle",
            location.app_root.clone(),
            arguments,
            true,
            cx,
        );
        let paths = location.paths.clone();
        cx.background_spawn(async move {
            output
                .await
                .map_err(|error| failure_message(&error, &command, &paths))
        })
    }

    /// Decrypts the file again, keeping what it showed until that's done.
    fn decrypt(&mut self, cx: &mut Context<Self>) {
        let Some(location) = self.location(cx) else {
            self.credentials =
                Credentials::Unavailable("The file isn't on this computer.".to_string());
            cx.notify();
            return;
        };
        let output = self.run_script(&location, None, cx);
        self.decrypt_task = cx.spawn(async move |this, cx| {
            let output = output.await;
            this.update(cx, |this, cx| match output {
                Ok(text) => this.set_text(text, cx),
                Err(message) => {
                    this.credentials = Credentials::Unavailable(message);
                    this.rows.clear();
                    this.selected = None;
                    cx.notify();
                }
            })
            .log_err();
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.credentials = Credentials::Loading;
        self.rows.clear();
        cx.notify();
        self.decrypt(cx);
    }

    fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        let entries = parse_yaml(&text);
        self.rows = entries.as_deref().map(credential_rows).unwrap_or_default();
        self.credentials = Credentials::Ready { text, entries };
        if self.selected_row().is_none() {
            self.selected = None;
        }
        cx.notify();
    }

    fn ready_text(&self) -> Option<&str> {
        match &self.credentials {
            Credentials::Ready { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Encrypts `contents` into the file, in place of `expected`, which it
    /// was decrypted as.
    fn write(&mut self, expected: String, contents: String, cx: &mut Context<Self>) {
        if expected == contents {
            return;
        }
        if self.writing {
            self.show_error("Wait for the last change to be saved.", cx);
            return;
        }
        let Some(location) = self.location(cx) else {
            self.show_error("The file isn't on this computer.", cx);
            return;
        };
        self.writing = true;
        // What it would show was decrypted before this change.
        self.decrypt_task = Task::ready(());
        cx.notify();
        let directory = location.app_root.join("tmp");
        self.write_task = cx.spawn(async move |this, cx| {
            let result = async {
                let change = cx
                    .background_spawn(async move { change_file(&directory, &expected, &contents) })
                    .await
                    .map_err(|error| format!("{error:#}"))?;
                let output = this
                    .update(cx, |this, cx| {
                        this.run_script(&location, Some(change.path()), cx)
                    })
                    .map_err(|error| format!("{error:#}"))?
                    .await;
                drop(change);
                output
            }
            .await;
            this.update(cx, |this, cx| {
                this.writing = false;
                match result {
                    Ok(text) => this.set_text(text, cx),
                    Err(message) => {
                        this.show_error(message, cx);
                        this.decrypt(cx);
                    }
                }
                cx.notify();
            })
            .log_err();
        });
    }

    fn selected_row(&self) -> Option<&CredentialRow> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().find(|row| &row.path == selected)
    }

    fn select(&mut self, path: Option<Vec<usize>>, cx: &mut Context<Self>) {
        self.selected = path;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|selected| self.rows.iter().position(|row| &row.path == selected));
        let next = match current {
            Some(current) => current
                .saturating_add_signed(offset)
                .min(self.rows.len().saturating_sub(1)),
            None if offset < 0 => self.rows.len() - 1,
            None => 0,
        };
        self.selected = self.rows.get(next).map(|row| row.path.clone());
        cx.notify();
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn open_dialog(
        &self,
        spec: OptionsSpec,
        insert: InsertHandler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_without_preview(
                        workspace,
                        spec,
                        GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    /// A handler that writes the text `change` makes of the decrypted text
    /// and what its dialog built, unless the decrypted text changed while the
    /// dialog was open.
    fn change_handler(
        &self,
        expected: String,
        change: impl Fn(&str, &str) -> Option<String> + 'static,
        cx: &mut Context<Self>,
    ) -> InsertHandler {
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                if this.ready_text() != Some(expected.as_str()) {
                    let file_name = this.file_name(cx);
                    this.show_error(
                        format!("{file_name} changed while the dialog was open. Try again."),
                        cx,
                    );
                    return;
                }
                if let Some(contents) = change(&expected, &built) {
                    this.write(expected.clone(), contents, cx);
                }
            })
            .log_err();
        })
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Credentials::Ready { text, entries } = &self.credentials else {
            return;
        };
        if entries.is_none() {
            self.show_error(self.unparsable_message(cx), cx);
            return;
        }
        let text = text.clone();
        let spec = OptionsSpec {
            id: "rails-credentials-add",
            title: "Add Credential".into(),
            description:
                "Adds a credential, such as aws.access_key_id, and encrypts the file again.".into(),
            run_label: "Add",
            fields: vec![
                OptionField::text(
                    "name",
                    "Name",
                    "Its keys joined by dots, such as aws.access_key_id.",
                    "aws.access_key_id",
                ),
                OptionField::text("value", "Value", "What it's set to.", ""),
            ],
            build: Rc::new({
                let text = text.clone();
                move |values| {
                    let name = values.text("name").trim();
                    let value = values.text("value").trim();
                    added_text(&text, name, value)?;
                    Ok(DialogCommand::Insert(format!("{name}\n{value}")))
                }
            }),
        };
        let insert = self.change_handler(
            text,
            |text, built| {
                let (name, value) = built.split_once('\n')?;
                added_text(text, name, value).ok()
            },
            cx,
        );
        self.open_dialog(spec, insert, window, cx);
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        let Some(text) = self.ready_text().map(str::to_string) else {
            return;
        };
        if row.multiline {
            self.show_error(
                format!(
                    "{} goes on over several lines. Change it with bin/rails credentials:edit.",
                    row.full_name
                ),
                cx,
            );
            return;
        }
        let spec = OptionsSpec {
            id: "rails-credentials-edit",
            title: format!("Edit {}", row.full_name).into(),
            description: "Encrypts the file again with the new value.".into(),
            run_label: "Save",
            fields: vec![
                OptionField::text("value", "Value", "What it's set to.", "").initial(row.value),
            ],
            build: Rc::new(|values| {
                let value = values.text("value").trim();
                if value.is_empty() {
                    return Err("Enter the value.");
                }
                Ok(DialogCommand::Insert(value.to_string()))
            }),
        };
        let path = row.path;
        let insert =
            self.change_handler(text, move |text, built| edited_text(text, &path, built), cx);
        self.open_dialog(spec, insert, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_row().map(|row| row.path.clone()) else {
            return;
        };
        let Some(text) = self.ready_text().map(str::to_string) else {
            return;
        };
        let Some(contents) = deleted_text(&text, &path) else {
            return;
        };
        self.selected = None;
        self.write(text, contents, cx);
    }

    fn unparsable_message(&self, cx: &App) -> String {
        format!(
            "{} holds YAML the visual editor can't show. Use bin/rails credentials:edit to change it.",
            self.file_name(cx)
        )
    }

    fn deploy_context_menu(
        &mut self,
        path: Vec<usize>,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(path), cx);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditCredential.boxed_clone())
                .separator()
                .action("Delete", DeleteCredential.boxed_clone())
        });
        window.focus(&menu.focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
                if this
                    .context_menu
                    .as_ref()
                    .is_some_and(|(menu, _, _)| menu.focus_handle(cx).contains_focused(window, cx))
                {
                    window.focus(&this.focus_handle, cx);
                }
                this.context_menu = None;
                cx.notify();
            });
        self.context_menu = Some((menu, position, subscription));
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = matches!(
            self.credentials,
            Credentials::Ready {
                entries: Some(_),
                ..
            }
        );
        let (show_label, show_icon, show_tooltip) = if self.show_values {
            ("Hide Values", IconName::EyeOff, "Masks the values again.")
        } else {
            ("Show Values", IconName::Eye, "Shows the decrypted values.")
        };
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(h_flex().when(self.writing, |this| {
                this.child(
                    Label::new("Encrypting…")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("toggle-values", show_label)
                            .start_icon(Icon::new(show_icon).size(IconSize::Small))
                            .tooltip(Tooltip::text(show_tooltip))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_values = !this.show_values;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("reload-credentials", "Reload")
                            .start_icon(Icon::new(IconName::RotateCw).size(IconSize::Small))
                            .disabled(self.writing)
                            .tooltip(Tooltip::text("Decrypts the file again."))
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        Button::new("add-credential", "Add Credential")
                            .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                            .disabled(!ready || self.writing)
                            .tooltip(Tooltip::text(
                                "Adds a credential, such as aws.access_key_id.",
                            ))
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
    }

    fn cells(name: AnyElement, value: AnyElement) -> Div {
        h_flex()
            .w_full()
            .child(
                div()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .w(NAME_COLUMN_WIDTH)
                    .flex_none()
                    .child(name),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .flex_1()
                    .child(value),
            )
    }

    fn render_header(&self) -> AnyElement {
        let heading = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        Self::cells(heading("Setting"), heading("Value"))
            .py_0p5()
            .into_any_element()
    }

    fn render_group(&self, title: String) -> AnyElement {
        h_flex()
            .flex_none()
            .px_2()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(title)
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_row(&self, row: &CredentialRow, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected.as_ref() == Some(&row.path);
        let value = if self.show_values {
            row.value.clone()
        } else {
            MASK.to_string()
        };
        let name = Label::new(row.name.clone())
            .size(LabelSize::Small)
            .color(Color::Accent)
            .buffer_font(cx)
            .truncate()
            .into_any_element();
        let value = Label::new(value)
            .size(LabelSize::Small)
            .buffer_font(cx)
            .truncate()
            .into_any_element();
        let path = row.path.clone();
        Self::cells(name, value)
            .id(SharedString::from(format!("credential-row-{:?}", row.path)))
            .flex_none()
            .py_0p5()
            .when(selected, |element| element.bg(colors.element_selected))
            .when(!selected, |element| {
                element.hover(|style| style.bg(colors.ghost_element_hover))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let path = path.clone();
                    move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.deploy_context_menu(path.clone(), event.position, window, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.select(Some(path.clone()), cx);
                if event.click_count() >= 2 {
                    this.edit_selected(window, cx);
                }
            }))
            .into_any_element()
    }

    /// The rows with the headings of the sections they're in.
    fn render_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Credentials::Ready {
            entries: Some(entries),
            ..
        } = &self.credentials
        else {
            return Vec::new();
        };
        let mut elements = Vec::new();
        let mut group = None;
        for (position, row) in self.rows.iter().enumerate() {
            if position == 0 || row.group != group {
                group = row.group;
                let title = match row.group {
                    Some(index) => entries
                        .get(index)
                        .map_or_else(String::new, |entry| entry.key.clone()),
                    None => GENERAL.to_string(),
                };
                elements.push(self.render_group(title));
            }
            elements.push(self.render_row(row, cx));
        }
        elements
    }
}

impl EventEmitter<ItemEvent> for CredentialsEditor {}

impl Focusable for CredentialsEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for CredentialsEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.file_name(cx).into()
    }

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        f(*event)
    }

    fn breadcrumb_location(&self, _cx: &App) -> ToolbarItemLocation {
        ToolbarItemLocation::PrimaryLeft
    }

    fn breadcrumbs(&self, cx: &App) -> Option<(Vec<HighlightedText>, Option<Font>)> {
        visual_editor::file_breadcrumbs(&self.buffer, &self.project, cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_dirty()
    }

    fn has_conflict(&self, cx: &App) -> bool {
        self.buffer.read(cx).has_conflict()
    }

    fn can_save(&self, _cx: &App) -> bool {
        true
    }

    fn save(
        &mut self,
        _options: SaveOptions,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let buffer = self.buffer.clone();
        project.update(cx, |project, cx| project.save_buffer(buffer, cx))
    }
}

impl Render for CredentialsEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let message: Option<SharedString> = match &self.credentials {
            Credentials::Loading => Some("Decrypting…".into()),
            Credentials::Unavailable(message) => Some(message.clone().into()),
            Credentials::Ready { entries: None, .. } => Some(self.unparsable_message(cx).into()),
            Credentials::Ready { .. } if self.rows.is_empty() => {
                Some("No credentials yet. Use Add Credential to add one.".into())
            }
            Credentials::Ready { .. } => None,
        };
        let rows = self.render_rows(cx);
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsCredentialsEditor")
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &menu::Confirm, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &EditCredential, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DeleteCredential, _, cx| this.delete_selected(cx)))
            .child(self.render_toolbar(cx))
            .when(!self.rows.is_empty(), |this| {
                this.child(
                    div()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(self.render_header()),
                )
            })
            // The scrollbar goes on a wrapper rather than on the list: on the
            // list it would scroll with the rows and count toward their height.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("credentials-rows")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when_some(message, |list, message| {
                                list.child(
                                    div().p_2().child(
                                        Label::new(message)
                                            .size(LabelSize::Small)
                                            .color(Color::Muted),
                                    ),
                                )
                            }),
                    )
                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
            )
            .children(self.context_menu.as_ref().map(|(menu, position, _)| {
                deferred(
                    anchored()
                        .position(*position)
                        .anchor(Anchor::TopLeft)
                        .child(menu.clone()),
                )
                .with_priority(1)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREDENTIALS_YML: &str = "# aws:
#   access_key_id: 123

secret_key_base: abc123

aws:
  # The deploy user's keys.
  access_key_id: AKIA
  secret_access_key: \"s3cr3t\"

stripe:
  live:
    publishable_key: pk_live
  private_key: |
    line one
    line two
";

    fn row_summary(text: &str) -> Vec<(Option<usize>, String, String, String)> {
        let entries = parse_yaml(text).expect("the YAML parses");
        credential_rows(&entries)
            .into_iter()
            .map(|row| (row.group, row.name, row.full_name, row.value))
            .collect()
    }

    fn summary(
        group: Option<usize>,
        name: &str,
        full_name: &str,
        value: &str,
    ) -> (Option<usize>, String, String, String) {
        (
            group,
            name.to_string(),
            full_name.to_string(),
            value.to_string(),
        )
    }

    #[test]
    fn test_credentials_paths() {
        assert_eq!(
            credentials_paths("config/credentials.yml.enc"),
            Some(CredentialsPaths {
                content: "config/credentials.yml.enc".to_string(),
                key: "config/master.key".to_string(),
            })
        );
        assert_eq!(
            credentials_paths("app/config/credentials/production.yml.enc"),
            Some(CredentialsPaths {
                content: "config/credentials/production.yml.enc".to_string(),
                key: "config/credentials/production.key".to_string(),
            })
        );
        assert_eq!(credentials_paths("config/credentials/.yml.enc"), None);
        assert_eq!(credentials_paths("config/credentials/a/b.yml.enc"), None);
        assert_eq!(credentials_paths("config/payments.yml.enc"), None);
        assert_eq!(credentials_paths("config/master.key"), None);
        assert_eq!(credentials_paths("myconfig/credentials.yml.enc"), None);
        let paths = credentials_paths("config/credentials/staging.yml.enc").expect("it matches");
        assert_eq!(paths.file_name(), "staging.yml.enc");
        assert_eq!(
            app_root(
                Path::new("/apps/shop/config/credentials/staging.yml.enc"),
                &paths
            ),
            Some(PathBuf::from("/apps/shop"))
        );
    }

    #[test]
    fn test_failure_messages() {
        let paths = credentials_paths("config/credentials.yml.enc").expect("it matches");
        let command = "bundle exec ruby -e script config/credentials.yml.enc config/master.key";
        let failure = |output: &str| {
            let error = anyhow::anyhow!("`{command}` failed: {output}");
            failure_message(&error, command, &paths)
        };
        assert_eq!(
            failure("warning: something\nmissing-key"),
            "config/master.key is missing, so the credentials can't be read. Ask a teammate for it, or set RAILS_MASTER_KEY."
        );
        assert!(failure("wrong-key").starts_with("The key in config/master.key"));
        assert_eq!(
            failure("-e:1:in 'read': boom (RuntimeError)\n\tfrom -e:1:in '<main>'"),
            "`bundle exec ruby` failed: -e:1:in 'read': boom (RuntimeError)"
        );
        assert!(
            failure("definition.rb:726: Could not find rails-8.1 (Bundler::GemNotFound)\n\tfrom x")
                .contains("Run bundle install.")
        );
    }

    #[test]
    fn test_rows() {
        assert_eq!(
            row_summary(CREDENTIALS_YML),
            vec![
                summary(None, "secret_key_base", "secret_key_base", "abc123"),
                summary(Some(1), "access_key_id", "aws.access_key_id", "AKIA"),
                summary(
                    Some(1),
                    "secret_access_key",
                    "aws.secret_access_key",
                    "s3cr3t"
                ),
                summary(
                    Some(2),
                    "live.publishable_key",
                    "stripe.live.publishable_key",
                    "pk_live"
                ),
                summary(Some(2), "private_key", "stripe.private_key", "…"),
            ]
        );
    }

    #[test]
    fn test_adding() {
        let added = added_text(CREDENTIALS_YML, "aws.region", "us-east-1").expect("it adds");
        assert!(added.contains("  secret_access_key: \"s3cr3t\"\n  region: us-east-1\n\nstripe:"));
        assert!(added.starts_with("# aws:\n#   access_key_id: 123\n"));

        let added = added_text(CREDENTIALS_YML, "github.app.token", "ghp: x").expect("it adds");
        assert!(added.ends_with("    line two\n\ngithub:\n  app:\n    token: \"ghp: x\"\n"));

        let added = added_text("", "secret_key_base", "abc").expect("it adds");
        assert_eq!(added, "secret_key_base: abc\n");

        assert_eq!(
            added_text(CREDENTIALS_YML, "aws.access_key_id", "x"),
            Err("The file has that credential already. Edit it instead.")
        );
        assert!(added_text(CREDENTIALS_YML, "aws", "x").is_err());
        assert!(added_text(CREDENTIALS_YML, "secret_key_base.nested", "x").is_err());
        assert_eq!(added_text(CREDENTIALS_YML, "", "x"), Err("Enter the name."));
        assert!(added_text(CREDENTIALS_YML, "aws..x", "x").is_err());
        assert_eq!(
            added_text(CREDENTIALS_YML, "aws.region", " "),
            Err("Enter the value.")
        );
    }

    #[test]
    fn test_editing() {
        let edited = edited_text(CREDENTIALS_YML, &[1, 1], "new'secret").expect("it edits");
        assert!(edited.contains("  secret_access_key: \"new'secret\"\n"));
        assert!(edited.contains("  # The deploy user's keys.\n  access_key_id: AKIA\n"));
        assert_eq!(edited_text(CREDENTIALS_YML, &[1, 0], "AKIA"), None);
        // A value over several lines is changed with credentials:edit.
        assert_eq!(edited_text(CREDENTIALS_YML, &[2, 1], "x"), None);
        assert_eq!(edited_text(CREDENTIALS_YML, &[2, 0], "x"), None);
        let edited = edited_text("token:\n", &[0], "abc").expect("it edits");
        assert_eq!(edited, "token: abc\n");
    }

    #[test]
    fn test_deleting() {
        let deleted = deleted_text(CREDENTIALS_YML, &[1, 0]).expect("it deletes");
        assert!(deleted.contains("aws:\n  secret_access_key: \"s3cr3t\"\n\nstripe:"));
        // The comment above it goes with it; the file's header stays.
        assert!(!deleted.contains("deploy user"));
        assert!(deleted.starts_with("# aws:\n"));

        // A section left empty goes too.
        let deleted = deleted_text(CREDENTIALS_YML, &[2, 0, 0]).expect("it deletes");
        assert!(deleted.contains("stripe:\n  private_key: |\n"));
        assert!(!deleted.contains("live"));
    }

    #[cfg(unix)]
    #[test]
    fn test_change_file_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir().expect("a temporary folder");
        let tmp = directory.path().join("tmp");
        let path = {
            let file = change_file(&tmp, "old", "new").expect("it writes");
            let mode = std::fs::metadata(file.path())
                .expect("it exists")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
            let json: serde_json::Value =
                serde_json::from_slice(&std::fs::read(file.path()).expect("it reads"))
                    .expect("it's JSON");
            assert_eq!(json["expected"], "old");
            assert_eq!(json["contents"], "new");
            file.path().to_path_buf()
        };
        assert!(!path.exists());
    }
}
