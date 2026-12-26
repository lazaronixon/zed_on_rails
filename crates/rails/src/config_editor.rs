//! A visual editor of `config/application.rb` and the files in
//! `config/environments`: the `config.…` settings in their configuration
//! block, by the framework they configure, with the comment above each as
//! its description. A setting commented out is a comment like any other.
//! Settings are edited, added and deleted in dialogs that change only their
//! own lines.

use std::{ops::Range, rc::Rc};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, KeyContext, MouseButton, MouseDownEvent, Pixels,
    Render, ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};

actions!(
    config_editor,
    [
        /// Opens the dialog that edits the selected setting.
        EditSetting,
        /// Deletes the selected setting.
        DeleteSetting,
        /// Shows the code, with the cursor on the selected setting.
        ShowSettingInCode,
    ]
);

const CONFIGURING_GUIDE: &str = "https://guides.rubyonrails.org/configuring.html";
const GENERAL: &str = "General";
/// Setting, Value and Description.
const COLUMN_COUNT: usize = 3;
/// The widths of Setting and Value; Description takes the rest of the row.
const COLUMN_WIDTHS: [Pixels; COLUMN_COUNT - 1] = [px(300.), px(280.)];
/// The values offered for settings that take one of a few, by the setting's
/// name after `config.`.
const VALUE_CHOICES: &[(&str, &[&str])] = &[
    (
        "cache_store",
        &[
            ":memory_store",
            ":null_store",
            ":file_store",
            ":mem_cache_store",
            ":redis_cache_store",
            ":solid_cache_store",
        ],
    ),
    (
        "log_level",
        &[":debug", ":info", ":warn", ":error", ":fatal", ":unknown"],
    ),
    (
        "active_support.deprecation",
        &[":log", ":stderr", ":raise", ":notify", ":silence"],
    ),
    (
        "active_record.migration_error",
        &[":page_load", ":app_start", "false"],
    ),
    (
        "action_dispatch.show_exceptions",
        &[":all", ":rescuable", ":none"],
    ),
    (
        "action_mailer.delivery_method",
        &[":smtp", ":sendmail", ":file", ":test"],
    ),
    (
        "active_job.queue_adapter",
        &[":async", ":inline", ":solid_queue", ":sidekiq", ":test"],
    ),
];

// The file

/// How a setting gives its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    /// `config.name = value`
    Assign,
    /// `config.name << value`
    Append,
    /// `config.name(value)`, or `config.name value`, or `config.name`.
    Call { parentheses: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfigSetting {
    /// Its name after `config.`, such as `action_mailer.perform_caching`.
    pub(crate) path: String,
    operator: Operator,
    /// Its value as written, or its first line for one over several lines.
    pub(crate) value: String,
    value_range: Range<usize>,
    /// Where its name ends.
    path_end: usize,
    /// Where its code starts, after the indentation.
    code_start: usize,
    /// Whether it is inside a condition, such as an `if`, of the block.
    pub(crate) conditional: bool,
    /// Whether its value goes on over lines of its own.
    pub(crate) multiline: bool,
    /// The comment above it, its lines joined.
    pub(crate) description: Option<String>,
    /// Where the comment above it starts.
    description_start: Option<usize>,
    /// The start of its first line.
    line_start: usize,
    /// The end of its last line, newline included.
    line_end: usize,
    indent: String,
}

impl ConfigSetting {
    /// The framework it configures, such as `action_mailer`, or empty for
    /// the application itself.
    fn group(&self) -> &str {
        match self.path.split_once('.') {
            Some((group, _)) => group,
            None => "",
        }
    }

    /// Its name within its group.
    fn short_name(&self) -> &str {
        match self.path.split_once('.') {
            Some((_, name)) => name,
            None => &self.path,
        }
    }

    /// Whether it takes a value: all but a call without arguments, such as
    /// `config.generators.apply_rubocop_autocorrect_after_generate!`.
    fn takes_value(&self) -> bool {
        !(self.operator == Operator::Call { parentheses: false } && self.value.is_empty())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConfigFile {
    pub(crate) settings: Vec<ConfigSetting>,
    /// The start of the line of the block's `end`, where settings are added.
    block_end: usize,
    /// The indentation of the block's settings.
    body_indent: String,
}

/// The settings of the `Rails.application.configure do` block, or of the
/// `class Application < Rails::Application` body, in `text`, or `None`
/// without either.
pub(crate) fn parse_config(text: &str) -> Option<ConfigFile> {
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        lines.push((offset, line));
        offset += line.len();
    }
    let indent_of = |line: &str| line.len() - line.trim_start().len();
    let opener = lines.iter().position(|(_, line)| {
        let code = strip_comment(line);
        code.contains(".configure do") || code.contains("< Rails::Application")
    })?;
    let opener_indent = indent_of(lines.get(opener)?.1);
    let end = (opener + 1..lines.len()).find(|index| {
        lines
            .get(*index)
            .is_some_and(|(_, line)| indent_of(line) == opener_indent && line.trim() == "end")
    })?;
    let body_indent = " ".repeat(opener_indent + 2);
    let mut settings = Vec::new();
    let mut description: Option<(usize, Vec<String>)> = None;
    let mut index = opener + 1;
    while index < end {
        let Some(&(line_start, line)) = lines.get(index) else {
            break;
        };
        index += 1;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            description = None;
            continue;
        }
        let indent = indent_of(line);
        let code_start = line_start + indent;
        if let Some(after_hash) = trimmed.strip_prefix('#') {
            let commented_code = after_hash.strip_prefix(' ').unwrap_or(after_hash);
            // A setting commented out isn't one, nor are its lines part of the
            // description of the setting after it.
            if commented_code.starts_with("config.") {
                description = None;
                let mut open = open_brackets(strip_comment(commented_code));
                let mut continues = continues_line(strip_comment(commented_code));
                while (open > 0 || continues)
                    && index < end
                    && let Some(next_code) = lines
                        .get(index)
                        .and_then(|(_, next_line)| next_line.trim().strip_prefix('#'))
                {
                    open += open_brackets(strip_comment(next_code));
                    continues = continues_line(strip_comment(next_code));
                    index += 1;
                }
                continue;
            }
            description
                .get_or_insert_with(|| (line_start, Vec::new()))
                .1
                .push(after_hash.trim().to_string());
            continue;
        }
        if !trimmed.starts_with("config.") {
            description = None;
            continue;
        }
        let Some((path, operator, value, value_range, path_end)) =
            parse_statement(trimmed, code_start)
        else {
            description = None;
            continue;
        };
        let mut line_end = line_start + line.len();
        // A value goes on over the lines after one that opens a bracket or
        // a block, or ends in a comma or a backslash.
        let mut open = open_brackets(strip_comment(trimmed));
        let mut continues = continues_line(strip_comment(trimmed));
        let mut multiline = false;
        while (open > 0 || continues)
            && index < end
            && let Some(&(next_start, next_line)) = lines.get(index)
        {
            let next_code = next_line.trim();
            open += open_brackets(strip_comment(next_code));
            continues = continues_line(strip_comment(next_code));
            line_end = next_start + next_line.len();
            multiline = true;
            index += 1;
        }
        let (description, description_start) = match description.take() {
            Some((start, lines)) => {
                let joined = lines
                    .iter()
                    .filter(|line| !line.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
                ((!joined.is_empty()).then_some(joined), Some(start))
            }
            None => (None, None),
        };
        settings.push(ConfigSetting {
            path,
            operator,
            value,
            value_range,
            path_end,
            code_start,
            conditional: indent > opener_indent + 2,
            multiline,
            description,
            description_start,
            line_start,
            line_end,
            indent: line.get(..indent).unwrap_or_default().to_string(),
        });
    }
    Some(ConfigFile {
        settings,
        block_end: lines.get(end).map_or(text.len(), |(start, _)| *start),
        body_indent,
    })
}

/// The name, operator and value of the statement `code`, which starts at
/// `offset` in the file, with where its value is and where its name ends.
fn parse_statement(
    code: &str,
    offset: usize,
) -> Option<(String, Operator, String, Range<usize>, usize)> {
    let statement = strip_comment(code).trim_end();
    let rest = statement.strip_prefix("config.")?;
    let path_length = rest
        .find(|character: char| {
            !(character.is_alphanumeric() || matches!(character, '_' | '.' | '!' | '?'))
        })
        .unwrap_or(rest.len());
    let path = rest.get(..path_length)?;
    if path.is_empty() || path.starts_with('.') || path.ends_with('.') {
        return None;
    }
    let path_end = offset + "config.".len() + path_length;
    let after = rest.get(path_length..)?;
    let trimmed = after.trim_start();
    let gap = after.len() - trimmed.len();
    let value_at = |skip: usize| {
        let value = trimmed.get(skip..).unwrap_or_default();
        let value_trimmed = value.trim_start();
        let start = path_end + gap + skip + (value.len() - value_trimmed.len());
        (
            value_trimmed.to_string(),
            start..start + value_trimmed.len(),
        )
    };
    let (operator, value, value_range) = if after.starts_with('(') {
        let inner = after.strip_prefix('(').unwrap_or_default();
        let inner = inner.strip_suffix(')').unwrap_or(inner);
        let start = path_end + 1;
        (
            Operator::Call { parentheses: true },
            inner.to_string(),
            start..start + inner.len(),
        )
    } else if trimmed.starts_with("<<") {
        let (value, range) = value_at(2);
        (Operator::Append, value, range)
    } else if trimmed.starts_with('=') && !trimmed.starts_with("==") && !trimmed.starts_with("=~") {
        let (value, range) = value_at(1);
        (Operator::Assign, value, range)
    } else if trimmed.is_empty() {
        (
            Operator::Call { parentheses: false },
            String::new(),
            path_end..path_end,
        )
    } else if gap > 0 {
        let (value, range) = value_at(0);
        (Operator::Call { parentheses: false }, value, range)
    } else {
        return None;
    };
    Some((path.to_string(), operator, value, value_range, path_end))
}

/// `code` without a `# comment` after it, minding strings.
fn strip_comment(code: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    let mut previous = ' ';
    for (index, character) in code.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '#' && previous.is_whitespace() => {
                return code.get(..index).unwrap_or(code);
            }
            None => {}
        }
        previous = character;
    }
    code
}

/// How many more brackets and blocks `code` opens than it closes.
fn open_brackets(code: &str) -> isize {
    let mut open = 0;
    let mut quote = None;
    let mut escaped = false;
    for character in code.chars() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(close) if character == close => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '(' | '[' | '{' => open += 1,
                ')' | ']' | '}' => open -= 1,
                _ => {}
            },
        }
    }
    let words = code.split_whitespace().collect::<Vec<_>>();
    let opens_block = words.last() == Some(&"do")
        || words
            .iter()
            .rposition(|word| *word == "do")
            .is_some_and(|position| {
                words
                    .get(position + 1)
                    .is_some_and(|word| word.starts_with('|'))
                    && code.trim_end().ends_with('|')
            });
    if opens_block {
        open += 1;
    }
    if words.first() == Some(&"end") {
        open -= 1;
    }
    open
}

/// Whether the statement goes on on the next line after `code`.
fn continues_line(code: &str) -> bool {
    let code = code.trim_end();
    code.ends_with(',') || code.ends_with('\\')
}

/// `description` as a comment line, newline included, or nothing for none.
fn comment_line(description: &str, indent: &str) -> String {
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if description.is_empty() {
        String::new()
    } else {
        format!("{indent}# {description}\n")
    }
}

// Edits

/// The edits that give `setting` `value`, when given, and describe it by
/// `description`. Only what changes is touched, so a description over
/// several lines stays as written while it's the same. The edits are in file
/// order and don't touch one another.
fn setting_edits(
    setting: &ConfigSetting,
    value: Option<&str>,
    description: &str,
) -> Vec<(Range<usize>, String)> {
    let mut edits = Vec::new();
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if description != setting.description.clone().unwrap_or_default() {
        let start = setting.description_start.unwrap_or(setting.line_start);
        edits.push((
            start..setting.line_start,
            comment_line(&description, &setting.indent),
        ));
    }
    if let Some(value) = value.map(str::trim)
        && value != setting.value
        && !setting.multiline
    {
        match setting.operator {
            Operator::Call { parentheses: false } => {
                let arguments = if value.is_empty() {
                    String::new()
                } else {
                    format!(" {value}")
                };
                edits.push((setting.path_end..setting.value_range.end, arguments));
            }
            _ => edits.push((setting.value_range.clone(), value.to_string())),
        }
    }
    in_file_order(edits)
}

/// `edits` sorted, with those that touch joined, as a buffer takes them.
fn in_file_order(mut edits: Vec<(Range<usize>, String)>) -> Vec<(Range<usize>, String)> {
    edits.sort_by_key(|(range, _)| range.start);
    let mut joined: Vec<(Range<usize>, String)> = Vec::new();
    for (range, new_text) in edits {
        match joined.last_mut() {
            Some((last, last_text)) if last.end >= range.start => {
                last.end = last.end.max(range.end);
                last_text.push_str(&new_text);
            }
            _ => joined.push((range, new_text)),
        }
    }
    joined
}

/// The lines of `setting` and the comment above it, which a deletion takes
/// out, with a blank line after them when one is before them too.
fn deletion_range(text: &str, setting: &ConfigSetting) -> Range<usize> {
    let start = setting.description_start.unwrap_or(setting.line_start);
    let mut end = setting.line_end;
    let blank_before = text
        .get(..start)
        .is_some_and(|before| before.ends_with("\n\n"));
    if blank_before && let Some(rest) = text.get(end..) {
        let next_line_end = rest.find('\n').map_or(rest.len(), |index| index + 1);
        if rest
            .get(..next_line_end)
            .is_some_and(|line| line.trim().is_empty())
        {
            end += next_line_end;
        }
    }
    start..end
}

/// The edit that adds `config.{path} = {value}`, described by
/// `description`, at the end of the configuration block.
fn addition_edit(
    text: &str,
    config: &ConfigFile,
    path: &str,
    value: &str,
    description: &str,
) -> (Range<usize>, String) {
    let indent = &config.body_indent;
    let mut code = String::new();
    let before = text.get(..config.block_end).unwrap_or_default();
    if !before.ends_with("\n\n") && !before.trim_end().ends_with("do") {
        code.push('\n');
    }
    code.push_str(&comment_line(description, indent));
    code.push_str(&format!("{indent}config.{path} = {}\n", value.trim()));
    (config.block_end..config.block_end, code)
}

/// Whether `path` names a setting: words joined by dots.
fn is_setting_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('.').all(|word| {
            word.chars()
                .next()
                .is_some_and(|first| first.is_ascii_lowercase() || first == '_')
                && word
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
}

/// The heading of the group `group`, such as Action Mailer.
fn group_title(group: &str) -> String {
    match group {
        "" => GENERAL.to_string(),
        "i18n" => "I18n".to_string(),
        _ => group
            .split('_')
            .map(|word| {
                let mut characters = word.chars();
                characters
                    .next()
                    .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

// Opening the editor

pub(crate) struct ConfigVisualEditor;

impl VisualEditorProvider for ConfigVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_config_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| ConfigEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<ConfigEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

/// Whether `path` is `config/application.rb` or a file of
/// `config/environments`.
pub(crate) fn is_config_path(path: &str) -> bool {
    let is_application =
        path == "config/application.rb" || path.ends_with("/config/application.rb");
    let is_environment = path.ends_with(".rb")
        && path.rsplit_once('/').is_some_and(|(folder, _)| {
            folder == "config/environments" || folder.ends_with("/config/environments")
        });
    is_application || is_environment
}

// The view

pub(crate) struct ConfigEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// The file's settings, or `None` when it has no configuration block.
    config: Option<ConfigFile>,
    /// The selected setting, by index in the file's settings.
    selected: Option<usize>,
    /// The setting just added, by name, to select once it's read.
    added: Option<String>,
    search: Entity<InputField>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl ConfigEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let buffer_subscription =
            cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
                BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(cx),
                BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                    cx.emit(ItemEvent::UpdateTab);
                }
                _ => {}
            });
        let search = cx.new(|cx| InputField::new(window, cx, "Search settings…"));
        let search_subscription = {
            let this = cx.weak_entity();
            let editor = search.read(cx).editor().clone();
            editor.subscribe(
                Box::new(move |event, _, cx| {
                    if event == ErasedEditorEvent::BufferEdited {
                        this.update(cx, |_, cx| cx.notify()).log_err();
                    }
                }),
                window,
                cx,
            )
        };
        let mut this = Self {
            workspace,
            project,
            buffer,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            config: None,
            selected: None,
            added: None,
            search,
            context_menu: None,
            _subscriptions: vec![buffer_subscription, search_subscription],
        };
        this.reparse(cx);
        this
    }

    fn settings(&self) -> &[ConfigSetting] {
        self.config
            .as_ref()
            .map_or(&[], |config| config.settings.as_slice())
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let selected_path = self.selected_setting().map(|setting| setting.path.clone());
        self.config = parse_config(&self.buffer.read(cx).text());
        let wanted = self.added.take().or(selected_path);
        self.selected = wanted.and_then(|path| {
            self.settings()
                .iter()
                .position(|setting| setting.path == path)
        });
        cx.notify();
    }

    /// The settings the search shows, by index, General first and then by
    /// group, each in file order.
    fn shown_settings(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).text(cx).to_lowercase();
        let query = query.trim();
        let settings = self.settings();
        let mut shown = (0..settings.len())
            .filter(|index| {
                settings.get(*index).is_some_and(|setting| {
                    query.is_empty()
                        || setting.path.to_lowercase().contains(query)
                        || setting.value.to_lowercase().contains(query)
                        || setting
                            .description
                            .as_ref()
                            .is_some_and(|description| description.to_lowercase().contains(query))
                })
            })
            .collect::<Vec<_>>();
        shown.sort_by_key(|index| {
            settings
                .get(*index)
                .map(|setting| {
                    let group = setting.group();
                    (!group.is_empty(), group_title(group), *index)
                })
                .unwrap_or_default()
        });
        shown
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.selected = index;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let shown = self.shown_settings(cx);
        if shown.is_empty() {
            return;
        }
        let current = self
            .selected
            .and_then(|selected| shown.iter().position(|index| *index == selected));
        let next = match current {
            Some(current) => current
                .saturating_add_signed(offset)
                .min(shown.len().saturating_sub(1)),
            None if offset < 0 => shown.len() - 1,
            None => 0,
        };
        self.selected = shown.get(next).copied();
        cx.notify();
    }

    fn selected_setting(&self) -> Option<&ConfigSetting> {
        self.settings().get(self.selected?)
    }

    fn file_name(&self, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .file()
            .and_then(|file| file.path().file_name().map(|name| name.to_string()))
            .unwrap_or_else(|| "config".to_string())
            .into()
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    /// A handler that applies the edits `edits` makes of the text with what
    /// its dialog built, unless the file changed while it was open. `edits`
    /// returns the edits and the name of the setting to select after them.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        edits: impl Fn(&str, &ConfigFile, &str) -> Option<(Vec<(Range<usize>, String)>, String)>
        + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                if this.buffer.read(cx).version() != version {
                    this.show_error("The file changed while the dialog was open. Try again.", cx);
                    return;
                }
                let text = this.buffer.read(cx).text();
                let Some(config) = parse_config(&text) else {
                    return;
                };
                if let Some((edits, selected)) = edits(&text, &config, &built) {
                    this.added = Some(selected);
                    if !edits.is_empty() {
                        this.buffer
                            .update(cx, |buffer, cx| buffer.edit(edits, None, cx));
                    }
                }
            })
            .log_err();
        })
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
                        CONFIGURING_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setting) = self.selected_setting().cloned() else {
            return;
        };
        let editable_value = setting.takes_value() && !setting.multiline;
        let mut fields = Vec::new();
        let choices = VALUE_CHOICES
            .iter()
            .find(|(path, _)| *path == setting.path)
            .map(|(_, choices)| choices.to_vec())
            .or_else(|| {
                matches!(setting.value.as_str(), "true" | "false").then(|| vec!["true", "false"])
            })
            .filter(|_| editable_value);
        let choice_value = choices.is_some();
        if editable_value {
            fields.push(match choices {
                Some(choices) => {
                    let mut choices = choices.into_iter().map(str::to_string).collect::<Vec<_>>();
                    if !choices.contains(&setting.value) {
                        choices.insert(0, setting.value.clone());
                    }
                    OptionField::choice("value", "Value", "The value it takes.", choices)
                        .initial(setting.value.clone())
                }
                None => OptionField::text(
                    "value",
                    "Value",
                    "Ruby, as it goes in the file, such as true, :local or \"example.com\".",
                    "",
                )
                .initial(setting.value.clone()),
            });
        }
        fields.push(
            OptionField::text(
                "description",
                "Description",
                "What it's for. It's written as a comment above the setting.",
                "",
            )
            .initial(setting.description.clone().unwrap_or_default()),
        );
        let needs_value =
            setting.operator == Operator::Assign || setting.operator == Operator::Append;
        let mut description = String::from(if setting.multiline {
            "Its value goes on over several lines; change it in the code."
        } else {
            "Ruby values are written as typed."
        });
        if setting.conditional {
            description.push_str(" It is set inside a condition, which stays as it is.");
        }
        let spec = OptionsSpec {
            id: "rails-config-setting",
            title: format!("Edit {}", setting.path).into(),
            description: description.into(),
            run_label: "Save",
            fields,
            build: Rc::new(move |values| {
                let value = if !editable_value {
                    String::new()
                } else if choice_value {
                    values.choice("value").to_string()
                } else {
                    values.text("value").trim().to_string()
                };
                if editable_value && needs_value && value.is_empty() {
                    return Err("Give it a value.");
                }
                Ok(DialogCommand::Insert(format!(
                    "{value}\n{}",
                    values.text("description")
                )))
            }),
        };
        let index = self.selected;
        let path = setting.path.clone();
        let insert = self.edit_handler(cx, move |_, config, built| {
            let setting = config.settings.get(index?)?;
            let (value, description) = built.split_once('\n')?;
            let value = editable_value.then_some(value);
            Some((setting_edits(setting, value, description), path.clone()))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn add_setting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = &self.config else {
            self.show_error(
                "This file has no configuration block the visual editor can show. Change it in the code.",
                cx,
            );
            return;
        };
        let existing = config
            .settings
            .iter()
            .map(|setting| setting.path.clone())
            .collect::<Vec<_>>();
        let spec = OptionsSpec {
            id: "rails-config-add-setting",
            title: "Add Setting".into(),
            description: "Adds `config.name = value` at the end of the file's configuration."
                .into(),
            run_label: "Add",
            fields: vec![
                OptionField::text(
                    "name",
                    "Setting",
                    "Its name after config., such as action_mailer.raise_delivery_errors.",
                    "time_zone",
                ),
                OptionField::text(
                    "value",
                    "Value",
                    "Ruby, as it goes in the file, such as true, :local or \"example.com\".",
                    "\"Central Time (US & Canada)\"",
                ),
                OptionField::text(
                    "description",
                    "Description",
                    "What it's for. It's written as a comment above the setting.",
                    "",
                ),
            ],
            build: Rc::new(move |values| {
                let name = values.text("name").trim();
                let name = name.strip_prefix("config.").unwrap_or(name);
                if !is_setting_path(name) {
                    return Err(
                        "Name the setting with words joined by dots, such as action_mailer.perform_caching.",
                    );
                }
                if existing.iter().any(|path| path == name) {
                    return Err("The file sets that already. Edit it instead.");
                }
                let value = values.text("value").trim();
                if value.is_empty() {
                    return Err("Give it a value.");
                }
                Ok(DialogCommand::Insert(format!(
                    "{name}\n{value}\n{}",
                    values.text("description")
                )))
            }),
        };
        let insert = self.edit_handler(cx, |text, config, built| {
            let mut parts = built.splitn(3, '\n');
            let name = parts.next()?;
            let value = parts.next()?;
            let description = parts.next().unwrap_or_default();
            Some((
                vec![addition_edit(text, config, name, value, description)],
                name.to_string(),
            ))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(setting) = self.selected_setting() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let range = deletion_range(&text, setting);
        self.selected = None;
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let setting = self.selected_setting()?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(setting.code_start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn deploy_context_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(index), cx);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditSetting.boxed_clone())
                .separator()
                .action("Show in Code", ShowSettingInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteSetting.boxed_clone())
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
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .child(
                Button::new("add-setting", "Add Setting")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text("Adds a setting to the file's configuration."))
                    .on_click(cx.listener(|this, _, window, cx| this.add_setting(window, cx))),
            )
    }

    /// A row of the columns: Setting and Value at fixed widths, and
    /// Description as wide as what's left.
    fn columns(cells: [AnyElement; COLUMN_COUNT]) -> Div {
        h_flex()
            .w_full()
            .children(cells.into_iter().enumerate().map(|(column, cell)| {
                let wrapper = div().min_w_0().overflow_x_hidden().px_2().child(cell);
                match COLUMN_WIDTHS.get(column) {
                    Some(width) => wrapper.w(*width).flex_none(),
                    None => wrapper.flex_1(),
                }
            }))
    }

    fn render_header(&self) -> AnyElement {
        let heading = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        Self::columns([heading("Setting"), heading("Value"), heading("Description")])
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

    fn render_setting(
        &self,
        index: usize,
        setting: &ConfigSetting,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let value = if setting.multiline {
            format!("{} …", setting.value)
        } else {
            setting.value.clone()
        };
        let mut description = setting.description.clone().unwrap_or_default();
        if setting.conditional {
            description = format!("In a condition. {description}");
        }
        Self::columns([
            Label::new(setting.short_name().to_string())
                .size(LabelSize::Small)
                .color(Color::Accent)
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
            Label::new(value)
                .size(LabelSize::Small)
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
            Label::new(description.trim().to_string())
                .size(LabelSize::Small)
                .color(Color::Muted)
                .truncate()
                .into_any_element(),
        ])
        .id(SharedString::from(format!("setting-{index}")))
        .flex_none()
        .py_0p5()
        .when(selected, |row| row.bg(colors.element_selected))
        .when(!selected, |row| {
            row.hover(|style| style.bg(colors.ghost_element_hover))
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.deploy_context_menu(index, event.position, window, cx);
            }),
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            window.focus(&this.focus_handle, cx);
            this.select(Some(index), cx);
            if event.click_count() >= 2 {
                this.edit_selected(window, cx);
            }
        }))
        .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for ConfigEditor {}

impl Focusable for ConfigEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for ConfigEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.file_name(cx)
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

impl Render for ConfigEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsConfigEditor");
        // Keys such as Backspace act on the selected setting only while the
        // search isn't being typed in.
        if !self.search.focus_handle(cx).contains_focused(window, cx) {
            key_context.add("not_editing");
        }
        let shown = self.shown_settings(cx);
        let searching = !self.search.read(cx).is_empty(cx);
        let message: Option<SharedString> = if self.config.is_none() {
            Some("This file has no configuration block the visual editor can show. Switch to Code to change it.".into())
        } else if shown.is_empty() && searching {
            Some("No settings match the search.".into())
        } else if self.settings().is_empty() {
            Some("No settings yet. Use Add Setting to add one.".into())
        } else {
            None
        };
        let mut rows = Vec::new();
        let mut group = None;
        for index in shown {
            let Some(setting) = self.settings().get(index).cloned() else {
                continue;
            };
            let title = group_title(setting.group());
            if group.as_ref() != Some(&title) {
                group = Some(title.clone());
                rows.push(self.render_group(title));
            }
            rows.push(self.render_setting(index, &setting, cx));
        }
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context(key_context)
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
                cx.listener(|this, _: &EditSetting, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DeleteSetting, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowSettingInCode, window, cx| {
                    this.show_in_code(window, cx)
                }),
            )
            .child(self.render_toolbar(cx))
            .when(!self.settings().is_empty(), |this| {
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
                            .id("config-settings")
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

    const DEVELOPMENT: &str = r#"require "active_support/core_ext/integer/time"

Rails.application.configure do
  # Settings specified here will take precedence over those in config/application.rb.

  # Make code changes take effect immediately without server restart.
  config.enable_reloading = true

  # Enable/disable Action Controller caching. By default Action Controller caching is disabled.
  # Run rails dev:cache to toggle Action Controller caching.
  if Rails.root.join("tmp/caching-dev.txt").exist?
    config.action_controller.perform_caching = true
    config.public_file_server.headers = { "cache-control" => "public, max-age=#{2.days.to_i}" }
  else
    config.action_controller.perform_caching = false
  end

  # Change to :null_store to avoid any caching.
  config.cache_store = :memory_store

  # Set localhost to be used by links generated in mailer templates.
  config.action_mailer.default_url_options = { host: "localhost", port: 3000 }

  # Raises error for missing translations.
  # config.i18n.raise_on_missing_translations = true

  # Apply autocorrection by RuboCop to files generated by `bin/rails generate`.
  # config.generators.apply_rubocop_autocorrect_after_generate!

  config.logger   = ActiveSupport::TaggedLogging.logger(STDOUT)
  config.hosts = [
    "example.com",
  ]

  # config.hosts = [
  #   "example.com",     # Allow requests from example.com
  # ]
  # Force SSL.
  config.force_ssl = true
end
"#;

    const APPLICATION: &str = r#"require_relative "boot"

module TestingApp
  class Application < Rails::Application
    # Initialize configuration defaults for originally generated Rails version.
    config.load_defaults 8.1

    config.autoload_lib(ignore: %w[assets tasks])

    # Configuration for the application, engines, and railties goes here.
    #
    # config.time_zone = "Central Time (US & Canada)"
    # config.eager_load_paths << Rails.root.join("extras")
  end
end
"#;

    /// `text` with `edits` made, which must be in file order and not touch,
    /// as a buffer takes them.
    fn apply(text: &str, edits: Vec<(Range<usize>, String)>) -> String {
        for pair in edits.windows(2) {
            assert!(
                pair[0].0.end < pair[1].0.start,
                "edits out of order: {edits:?}"
            );
        }
        let mut edited = text.to_string();
        for (range, new_text) in edits.into_iter().rev() {
            edited.replace_range(range, &new_text);
        }
        edited
    }

    fn setting<'a>(config: &'a ConfigFile, path: &str) -> &'a ConfigSetting {
        config
            .settings
            .iter()
            .find(|setting| setting.path == path)
            .expect("the setting is there")
    }

    #[test]
    fn test_parse_environment() {
        let config = parse_config(DEVELOPMENT).expect("parses");
        let paths = config
            .settings
            .iter()
            .map(|setting| (setting.path.as_str(), setting.conditional))
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            [
                ("enable_reloading", false),
                ("action_controller.perform_caching", true),
                ("public_file_server.headers", true),
                ("action_controller.perform_caching", true),
                ("cache_store", false),
                ("action_mailer.default_url_options", false),
                ("logger", false),
                ("hosts", false),
                ("force_ssl", false),
            ]
        );
        // The lines of a value commented out aren't the next description.
        assert_eq!(
            setting(&config, "force_ssl").description.as_deref(),
            Some("Force SSL.")
        );
        let reloading = setting(&config, "enable_reloading");
        assert_eq!(reloading.value, "true");
        assert_eq!(
            reloading.description.as_deref(),
            Some("Make code changes take effect immediately without server restart.")
        );
        let headers = setting(&config, "public_file_server.headers");
        assert_eq!(
            headers.value,
            r#"{ "cache-control" => "public, max-age=#{2.days.to_i}" }"#
        );
        assert_eq!(&DEVELOPMENT[headers.value_range.clone()], headers.value);
        assert_eq!(
            setting(&config, "logger").value,
            "ActiveSupport::TaggedLogging.logger(STDOUT)"
        );
        assert!(setting(&config, "hosts").multiline);
        assert_eq!(setting(&config, "cache_store").group(), "");
        assert_eq!(group_title("action_mailer"), "Action Mailer");
        assert_eq!(group_title("i18n"), "I18n");
    }

    #[test]
    fn test_parse_application() {
        let config = parse_config(APPLICATION).expect("parses");
        let summary = config
            .settings
            .iter()
            .map(|setting| (setting.path.as_str(), setting.value.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                ("load_defaults", "8.1"),
                ("autoload_lib", "ignore: %w[assets tasks]"),
            ]
        );
        assert_eq!(
            setting(&config, "load_defaults").description.as_deref(),
            Some("Initialize configuration defaults for originally generated Rails version.")
        );
        assert_eq!(config.body_indent, "    ");
        assert!(parse_config("puts 1\n").is_none());
    }

    #[test]
    fn test_edit_value() {
        let config = parse_config(DEVELOPMENT).expect("parses");
        let cache = setting(&config, "cache_store");
        let description = cache.description.clone().unwrap_or_default();
        let edited = apply(
            DEVELOPMENT,
            setting_edits(cache, Some(":null_store"), &description),
        );
        assert!(edited.contains(
            "  # Change to :null_store to avoid any caching.\n  config.cache_store = :null_store\n"
        ));
        assert_eq!(
            apply(DEVELOPMENT, setting_edits(cache, None, &description)),
            DEVELOPMENT
        );
    }

    #[test]
    fn test_edit_description_and_calls() {
        let config = parse_config(DEVELOPMENT).expect("parses");
        let reloading = setting(&config, "enable_reloading");
        let edited = apply(
            DEVELOPMENT,
            setting_edits(reloading, Some("false"), "Reload code"),
        );
        assert!(edited.contains("  # Reload code\n  config.enable_reloading = false\n"));
        let application = parse_config(APPLICATION).expect("parses");
        let defaults = setting(&application, "load_defaults");
        let description = defaults.description.clone().unwrap_or_default();
        let edited = apply(
            APPLICATION,
            setting_edits(defaults, Some("8.0"), &description),
        );
        assert!(edited.contains("    config.load_defaults 8.0\n"));
        let autoload = setting(&application, "autoload_lib");
        let edited = apply(
            APPLICATION,
            setting_edits(autoload, Some("ignore: %w[assets]"), ""),
        );
        assert!(edited.contains("    config.autoload_lib(ignore: %w[assets])\n"));
    }

    #[test]
    fn test_add_and_delete() {
        let application = parse_config(APPLICATION).expect("parses");
        let edited = apply(
            APPLICATION,
            vec![addition_edit(
                APPLICATION,
                &application,
                "active_job.queue_adapter",
                ":solid_queue",
                "Run jobs in the database",
            )],
        );
        assert!(edited.ends_with(
            "extras\")\n\n    # Run jobs in the database\n    config.active_job.queue_adapter = :solid_queue\n  end\nend\n"
        ));
        let config = parse_config(DEVELOPMENT).expect("parses");
        let cache = setting(&config, "cache_store");
        let mut edited = DEVELOPMENT.to_string();
        edited.replace_range(deletion_range(DEVELOPMENT, cache), "");
        assert!(edited.contains("  end\n\n  # Set localhost"));
        assert!(is_setting_path("action_mailer.perform_caching"));
        assert!(!is_setting_path("Action.mailer"));
        assert!(is_config_path("config/environments/production.rb"));
        assert!(is_config_path("app/config/application.rb"));
        assert!(!is_config_path("config/initializers/cors.rb"));
    }
}
