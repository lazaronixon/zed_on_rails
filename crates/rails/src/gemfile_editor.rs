//! A visual editor of a Gemfile: its gems, by the group they are in, with the
//! version each requires, the one Gemfile.lock installed and the comment that
//! describes it. Gems are added, edited with their options, moved between
//! groups and deleted in dialogs that change only their own lines. A gem
//! commented out shows muted, to be enabled in place.
//!
//! The Gemfile is read line by line rather than through Ruby LSP, as Bundler
//! itself edits it, because the Gemfile is what gets fixed when the gems,
//! Ruby LSP among them, aren't installed yet.

use std::{collections::HashMap, ops::Range, path::PathBuf, rc::Rc};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, DragMoveEvent, Entity, EntityId,
    EventEmitter, FocusHandle, Focusable, Font, FontWeight, KeyContext, MouseButton,
    MouseDownEvent, Pixels, Render, ScrollHandle, Subscription, Task, WeakEntity, Window, actions,
    anchored, deferred,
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

use crate::{
    options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionValues, OptionsSpec},
    project_facts::Source,
};

actions!(
    gemfile_editor,
    [
        /// Opens the dialog that edits the selected gem.
        EditGem,
        /// Enables the selected gem when it's commented out, and opens the
        /// dialog that edits it otherwise.
        ConfirmGem,
        /// Uncomments the selected gem.
        EnableGem,
        /// Moves the selected gem above the one before it in its group.
        MoveGemUp,
        /// Moves the selected gem below the one after it in its group.
        MoveGemDown,
        /// Deletes the selected gem.
        DeleteGem,
        /// Shows the code, with the cursor on the selected gem.
        ShowGemInCode,
    ]
);

const BUNDLER_GUIDE: &str = "https://bundler.io/guides/gemfile.html";
const ALL_ENVIRONMENTS: &str = "All environments";
/// The groups offered for a gem besides those the Gemfile has.
const STANDARD_GROUPS: &[&[&str]] = &[
    &["development", "test"],
    &["development"],
    &["test"],
    &["production"],
];
const REQUIRE_ON_BOOT: &str = "On boot";
const REQUIRE_NOT_ON_BOOT: &str = "Not on boot";
const REQUIRE_OTHER_FILE: &str = "Another file";
const SOURCE_RUBYGEMS: &str = "RubyGems";
const SOURCE_GITHUB: &str = "GitHub";
const SOURCE_GIT: &str = "Git repository";
const SOURCE_PATH: &str = "Folder on this computer";
const SOURCE_SERVER: &str = "Another gem server";
/// The option each source other than RubyGems writes.
const SOURCE_KEYS: &[(&str, &str)] = &[
    (SOURCE_GITHUB, "github"),
    (SOURCE_GIT, "git"),
    (SOURCE_PATH, "path"),
    (SOURCE_SERVER, "source"),
];
const REFERENCE_DEFAULT: &str = "Default branch";
/// The option each Git reference other than the default branch writes.
const REFERENCE_KEYS: &[(&str, &str)] = &[("Branch", "branch"), ("Tag", "tag"), ("Commit", "ref")];
/// The platforms Bundler names that a Rails app usually limits gems to.
const PLATFORMS: &[&str] = &["mri", "ruby", "jruby", "truffleruby", "windows"];
const INDENT: &str = "  ";
/// Gem, Version, Installed and Description.
const COLUMN_COUNT: usize = 4;
/// The widths of Gem, Version and Installed; Description takes the rest of
/// the row.
const COLUMN_WIDTHS: [Pixels; COLUMN_COUNT - 1] = [px(200.), px(120.), px(120.)];

// The file

/// A `key: value` option of a gem, its value as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GemOption {
    pub(crate) key: String,
    pub(crate) value: String,
}

/// A `gem` statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GemEntry {
    pub(crate) name: String,
    /// Its version requirements, such as `~> 8.1.4`.
    pub(crate) requirements: Vec<String>,
    pub(crate) options: Vec<GemOption>,
    /// The comment right above it, or after it on its line, which describes
    /// it in the Gemfiles Rails writes.
    pub(crate) description: Option<String>,
    /// The statement, without a comment after it.
    statement: Range<usize>,
    /// Its lines and those of its comment above, newlines included.
    lines: Range<usize>,
    /// The block it is in, by index in [`Gemfile::blocks`].
    pub(crate) block: Option<usize>,
    /// Where the `# ` before it is, for a gem commented out, as Rails'
    /// Gemfile has gems worth knowing about.
    comment_marker: Option<Range<usize>>,
}

impl GemEntry {
    pub(crate) fn is_commented(&self) -> bool {
        self.comment_marker.is_some()
    }
}

/// A block gems go in, such as `group :development, :test do`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GemBlock {
    /// The method that opens it, such as `group` or `platforms`.
    pub(crate) keyword: String,
    /// Its arguments as written, such as `:development, :test`.
    pub(crate) arguments: String,
    /// The start of the line it closes on, where gems added to it go.
    end_line: usize,
    /// The indentation of the lines inside it.
    inner_indent: String,
}

impl GemBlock {
    /// The groups of a `group` block, such as `development` and `test`.
    fn groups(&self) -> Option<Vec<String>> {
        (self.keyword == "group").then(|| symbol_names(&self.arguments))
    }

    fn label(&self) -> String {
        match self.groups() {
            Some(groups) => groups.join(", "),
            None => format!("{} {}", self.keyword, self.arguments.trim()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Gemfile {
    pub(crate) gems: Vec<GemEntry>,
    pub(crate) blocks: Vec<GemBlock>,
}

impl Gemfile {
    fn section_label(&self, block: Option<usize>) -> String {
        block
            .and_then(|block| self.blocks.get(block))
            .map_or_else(|| ALL_ENVIRONMENTS.to_string(), GemBlock::label)
    }
}

fn symbol_names(arguments: &str) -> Vec<String> {
    split_arguments(arguments)
        .iter()
        .filter_map(|argument| {
            let argument = argument.trim();
            argument
                .strip_prefix(':')
                .map(str::to_string)
                .or_else(|| ruby_string(argument))
        })
        .collect()
}

/// The text of a plain Ruby string literal, or `None` for anything else.
fn ruby_string(argument: &str) -> Option<String> {
    let quote = argument
        .chars()
        .next()
        .filter(|c| *c == '"' || *c == '\'')?;
    let inner = argument.strip_prefix(quote)?.strip_suffix(quote)?;
    if inner.contains(quote) || (quote == '"' && inner.contains("#{")) {
        return None;
    }
    Some(inner.to_string())
}

/// `text` without a comment after it, minding strings.
fn strip_comment(text: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '#' => return &text[..index],
            None => {}
        }
    }
    text
}

/// The arguments of a call, split at the commas between them.
fn split_arguments(text: &str) -> Vec<&str> {
    let mut arguments = Vec::new();
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0;
    for (index, character) in text.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    arguments.push(&text[start..index]);
                    start = index + 1;
                }
                _ => {}
            },
        }
    }
    if !text[start..].trim().is_empty() {
        arguments.push(&text[start..]);
    }
    arguments
}

/// The name, requirements and options of `gem` called with `arguments`.
fn gem_arguments(arguments: &str) -> Option<(String, Vec<String>, Vec<GemOption>)> {
    let mut strings = Vec::new();
    let mut options = Vec::new();
    for argument in split_arguments(arguments) {
        let argument = argument.trim();
        if let Some(string) = ruby_string(argument) {
            if !options.is_empty() {
                return None;
            }
            strings.push(string);
        } else if let Some((key, value)) = option_parts(argument) {
            options.push(GemOption {
                key: key.to_string(),
                value: value.to_string(),
            });
        } else {
            return None;
        }
    }
    let mut strings = strings.into_iter();
    let name = strings.next()?;
    Some((name, strings.collect(), options))
}

/// The key and value of `key: value` or `:key => value`.
fn option_parts(argument: &str) -> Option<(&str, &str)> {
    let is_key = |key: &str| {
        !key.is_empty()
            && key
                .chars()
                .all(|character| character.is_alphanumeric() || character == '_')
    };
    if let Some(rest) = argument.strip_prefix(':')
        && let Some((key, value)) = rest.split_once("=>")
        && is_key(key.trim())
    {
        return Some((key.trim(), value.trim()));
    }
    let (key, value) = argument.split_once(':')?;
    (is_key(key) && value.starts_with(char::is_whitespace)).then(|| (key, value.trim()))
}

/// The name, requirements and options of the `gem` call `code`, or `None`
/// for other code.
fn gem_call(code: &str) -> Option<(String, Vec<String>, Vec<GemOption>)> {
    let arguments = code.strip_prefix("gem ").or_else(|| {
        code.strip_prefix("gem(")
            .and_then(|arguments| arguments.strip_suffix(')'))
    })?;
    gem_arguments(arguments)
}

/// Whether a statement opens a block that an `end` closes.
fn opens_block(statement: &str) -> bool {
    let first_word = statement
        .split(|character: char| !character.is_alphanumeric() && character != '_')
        .next()
        .unwrap_or_default();
    if matches!(
        first_word,
        "if" | "unless" | "case" | "begin" | "while" | "until" | "def" | "class" | "module"
    ) {
        return true;
    }
    let trimmed = statement.trim_end();
    let without_parameters = match trimmed.strip_suffix('|') {
        Some(before) => before
            .rsplit_once('|')
            .map_or(trimmed, |(before, _)| before.trim_end()),
        None => trimmed,
    };
    without_parameters == "do"
        || without_parameters.ends_with(" do")
        || without_parameters.ends_with(")do")
}

/// The gems and blocks of a Gemfile's `text`.
pub(crate) fn parse_gemfile(text: &str) -> Gemfile {
    let mut gemfile = Gemfile::default();
    // Blocks open, each with its index in `gemfile.blocks` for those gems go in.
    let mut open_blocks: Vec<Option<usize>> = Vec::new();
    let mut comment: Option<(usize, Vec<String>)> = None;
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(first_line) = lines.next() {
        let line_start = offset;
        offset += first_line.len();
        let trimmed = first_line.trim();
        if trimmed.is_empty() {
            comment = None;
            continue;
        }
        if let Some(comment_text) = trimmed.strip_prefix('#') {
            let commented_code = comment_text.trim_start();
            let indent_length = first_line.len() - first_line.trim_start().len();
            if let Some((name, requirements, options)) =
                gem_call(strip_comment(commented_code).trim_end())
            {
                let marker_start = line_start + indent_length;
                let statement_start = marker_start + trimmed.len() - commented_code.len();
                let statement_end = line_start + first_line.trim_end().len();
                let description = comment
                    .take()
                    .filter(|(_, lines)| !lines.iter().all(String::is_empty))
                    .map(|(start, lines)| (start, lines.join(" ")));
                gemfile.gems.push(GemEntry {
                    name,
                    requirements,
                    options,
                    lines: description.as_ref().map_or(line_start, |(start, _)| *start)..offset,
                    description: description.map(|(_, text)| text),
                    statement: statement_start
                        ..statement_end_without_comment(text, statement_start, statement_end),
                    block: open_blocks.iter().rev().find_map(|block| *block),
                    comment_marker: Some(marker_start..statement_start),
                });
                continue;
            }
            let comment = comment.get_or_insert_with(|| (line_start, Vec::new()));
            comment.1.push(comment_text.trim().to_string());
            continue;
        }
        // A statement goes on over the lines after one that ends in a comma,
        // a backslash or an opening bracket.
        let mut statement_end = line_start + first_line.trim_end().len();
        let mut code = strip_comment(first_line).trim_end().to_string();
        let trailing_comment = first_line
            .trim_end()
            .get(strip_comment(first_line).len()..)
            .and_then(|comment| comment.strip_prefix('#'))
            .map(|comment| comment.trim().to_string());
        while code.ends_with([',', '\\', '(', '[', '{'])
            && let Some(next_line) = lines.next()
        {
            let next_start = offset;
            offset += next_line.len();
            statement_end = next_start + next_line.trim_end().len();
            code = format!(
                "{} {}",
                code.trim_end_matches('\\'),
                strip_comment(next_line).trim()
            );
        }
        let indent_length = first_line.len() - first_line.trim_start().len();
        let statement_start = line_start + indent_length;
        let code = code.trim();
        let description = comment
            .take()
            .filter(|(_, lines)| !lines.iter().all(String::is_empty))
            .map(|(start, lines)| (start, lines.join(" ")));
        if code == "end" {
            if let Some(Some(block)) = open_blocks.pop()
                && let Some(block) = gemfile.blocks.get_mut(block)
            {
                block.end_line = line_start;
            }
            continue;
        }
        if let Some((name, requirements, options)) = gem_call(code) {
            let lines_start = description.as_ref().map_or(line_start, |(start, _)| *start);
            gemfile.gems.push(GemEntry {
                name,
                requirements,
                options,
                description: description.map(|(_, text)| text).or(trailing_comment),
                statement: statement_start
                    ..statement_end_without_comment(text, statement_start, statement_end),
                lines: lines_start..offset,
                block: open_blocks.iter().rev().find_map(|block| *block),
                comment_marker: None,
            });
            continue;
        }
        if opens_block(code) {
            let keyword = code
                .split(|character: char| !character.is_alphanumeric() && character != '_')
                .next()
                .unwrap_or_default();
            let block = matches!(
                keyword,
                "group"
                    | "platforms"
                    | "platform"
                    | "source"
                    | "git"
                    | "path"
                    | "github"
                    | "install_if"
            )
            .then(|| {
                let arguments = code
                    .strip_prefix(keyword)
                    .unwrap_or_default()
                    .trim()
                    .trim_end_matches("do")
                    .trim()
                    .trim_start_matches('(')
                    .trim_end_matches(')')
                    .to_string();
                gemfile.blocks.push(GemBlock {
                    keyword: keyword.to_string(),
                    arguments,
                    end_line: text.len(),
                    inner_indent: format!("{}{INDENT}", &first_line[..indent_length]),
                });
                gemfile.blocks.len() - 1
            });
            open_blocks.push(block);
        }
    }
    gemfile
}

/// Where a statement ends without a comment after it on its last line.
fn statement_end_without_comment(text: &str, start: usize, end: usize) -> usize {
    let statement = &text[start..end];
    let last_line_start = statement.rfind('\n').map_or(0, |index| index + 1);
    let last_line = &statement[last_line_start..];
    start + last_line_start + strip_comment(last_line).trim_end().len()
}

/// The versions Gemfile.lock installed, by gem name.
pub(crate) fn locked_versions(lockfile: &str) -> HashMap<String, String> {
    let mut versions = HashMap::default();
    for line in lockfile.lines() {
        let Some(spec) = line.strip_prefix("    ") else {
            continue;
        };
        if spec.starts_with(' ') {
            continue;
        }
        if let Some((name, version)) = spec.split_once(" (")
            && let Some(version) = version.strip_suffix(')')
        {
            versions.insert(name.to_string(), version.to_string());
        }
    }
    versions
}

// Edits

fn gem_code(name: &str, requirements: &[String], options: &[GemOption]) -> String {
    let mut code = format!("gem \"{name}\"");
    for requirement in requirements {
        code.push_str(&format!(", \"{requirement}\""));
    }
    for option in options {
        code.push_str(&format!(", {}: {}", option.key, option.value));
    }
    code
}

/// The edit that makes `gem` read `code`, described by `description`: only
/// its statement changes while the description stays the same, so a comment
/// over several lines or after the statement stays as written; a new one
/// goes on the line above, as the Gemfiles Rails writes have it. A gem
/// commented out comes out of its comment.
fn gem_edit(text: &str, gem: &GemEntry, code: &str, description: &str) -> (Range<usize>, String) {
    let description = description.trim();
    let code_start = gem
        .comment_marker
        .as_ref()
        .map_or(gem.statement.start, |marker| marker.start);
    if description == gem.description.as_deref().unwrap_or_default() {
        return (code_start..gem.statement.end, code.to_string());
    }
    let line_start = text
        .get(..code_start)
        .and_then(|before| before.rfind('\n'))
        .map_or(0, |index| index + 1);
    let indent = text.get(line_start..code_start).unwrap_or_default();
    let line_end = text
        .get(gem.statement.end..)
        .and_then(|rest| rest.find('\n'))
        .map_or(text.len(), |index| gem.statement.end + index);
    (
        gem.lines.start..line_end,
        format!("{}{indent}{code}", comment_line(description, indent)),
    )
}

fn description_field() -> OptionField {
    OptionField::text(
        "description",
        "Description",
        "What the gem is for, written as a comment above the gem. Leave empty for none.",
        "Use Active Storage variants",
    )
}

/// The code of a gem as its dialog previews it: its comment and statement,
/// in a `group` block for a section other than all environments.
fn section_code(label: &str, description: &str, code: &str) -> String {
    let gem = format!("{}{code}", comment_line(description, ""));
    if label == ALL_ENVIRONMENTS {
        return gem;
    }
    let groups = label
        .split(", ")
        .map(|group| format!(":{group}"))
        .collect::<Vec<_>>()
        .join(", ");
    let indented = gem
        .lines()
        .map(|line| format!("{INDENT}{line}\n"))
        .collect::<String>();
    format!("group {groups} do\n{indented}end")
}

/// The gem in `code`, as `section_code` writes it, and the section it is in.
fn parse_section_code(code: &str) -> Option<(GemEntry, String)> {
    let gemfile = parse_gemfile(code);
    let gem = gemfile.gems.first()?.clone();
    let label = gemfile.section_label(gem.block);
    Some((gem, label))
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

fn requirements_from(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|requirement| !requirement.is_empty())
        .map(str::to_string)
        .collect()
}

/// The `require:` option a choice of the dialog's Require field writes.
fn require_option(choice: &str, path: &str) -> Option<GemOption> {
    let value = match choice {
        REQUIRE_NOT_ON_BOOT => "false".to_string(),
        REQUIRE_OTHER_FILE if !path.trim().is_empty() => format!("\"{}\"", path.trim()),
        _ => return None,
    };
    Some(GemOption {
        key: "require".to_string(),
        value,
    })
}

/// A gem's options as the dialog shows them. Each is `None` when the gem
/// writes it in a way the dialog can't show, such as `github: ENV["REPO"]`,
/// and then stays as written, in `kept` with the options it has no field for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct GemSettings {
    /// The Require choice and its file.
    require: Option<(&'static str, String)>,
    /// The Source choice and its repository, folder or server.
    source: Option<(&'static str, String)>,
    /// The Git reference choice and its branch, tag or commit.
    reference: Option<(&'static str, String)>,
    platforms: Option<Vec<String>>,
    kept: Vec<GemOption>,
}

fn gem_settings(options: &[GemOption]) -> GemSettings {
    let value_of = |key: &str| {
        options
            .iter()
            .find(|option| option.key == key)
            .map(|option| option.value.as_str())
    };
    let require = match value_of("require") {
        None => Some((REQUIRE_ON_BOOT, String::new())),
        Some("false") => Some((REQUIRE_NOT_ON_BOOT, String::new())),
        Some(value) => ruby_string(value).map(|path| (REQUIRE_OTHER_FILE, path)),
    };
    let sources = SOURCE_KEYS
        .iter()
        .filter_map(|(choice, key)| Some((*choice, value_of(key)?)))
        .collect::<Vec<_>>();
    let source = match sources.as_slice() {
        [] => Some((SOURCE_RUBYGEMS, String::new())),
        [(choice, value)] => ruby_string(value).map(|value| (*choice, value)),
        _ => None,
    };
    let references = REFERENCE_KEYS
        .iter()
        .filter_map(|(choice, key)| Some((*choice, value_of(key)?)))
        .collect::<Vec<_>>();
    let reference = match references.as_slice() {
        _ if source.is_none() => None,
        [] => Some((REFERENCE_DEFAULT, String::new())),
        [(choice, value)] => ruby_string(value).map(|value| (*choice, value)),
        _ => None,
    };
    let platforms = match (value_of("platforms"), value_of("platform")) {
        (None, None) => Some(Vec::new()),
        (Some(value), None) | (None, Some(value)) => platform_names(value),
        (Some(_), Some(_)) => None,
    };
    let managed = |key: &str| match key {
        "require" => require.is_some(),
        "platforms" | "platform" => platforms.is_some(),
        "branch" | "tag" | "ref" => reference.is_some(),
        _ if SOURCE_KEYS.iter().any(|(_, source_key)| *source_key == key) => source.is_some(),
        _ => false,
    };
    let kept = options
        .iter()
        .filter(|option| !managed(&option.key))
        .cloned()
        .collect();
    GemSettings {
        require,
        source,
        reference,
        platforms,
        kept,
    }
}

/// The platforms of `%i[ mri windows ]`, `[:mri, :windows]` or `:mri`, when
/// they are all ones the dialog offers.
fn platform_names(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    let names = if let Some(inner) = value
        .strip_prefix("%i[")
        .and_then(|inner| inner.strip_suffix(']'))
    {
        inner.split_whitespace().map(str::to_string).collect()
    } else if let Some(inner) = value
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
    {
        inner
            .split(',')
            .map(|name| name.trim().strip_prefix(':').map(str::to_string))
            .collect::<Option<Vec<_>>>()?
    } else {
        vec![value.strip_prefix(':')?.to_string()]
    };
    names
        .iter()
        .all(|name| PLATFORMS.contains(&name.as_str()))
        .then_some(names)
}

/// The dialog's fields for the options `settings` can show.
fn gem_option_fields(settings: &GemSettings) -> Vec<OptionField> {
    let mut fields = Vec::new();
    if let Some((choice, value)) = &settings.source {
        let source_field = |key: &'static str,
                            source: &'static str,
                            title: &'static str,
                            description: &'static str,
                            placeholder: &'static str| {
            OptionField::text(key, title, description, placeholder).initial(if *choice == source {
                value.clone()
            } else {
                String::new()
            })
        };
        fields.push(
            OptionField::choice(
                "source",
                "Source",
                "Where Bundler gets the gem.",
                [SOURCE_RUBYGEMS]
                    .iter()
                    .chain(SOURCE_KEYS.iter().map(|(choice, _)| choice))
                    .map(|choice| choice.to_string())
                    .collect(),
            )
            .initial(*choice),
        );
        fields.push(
            source_field(
                "github",
                SOURCE_GITHUB,
                "Repository",
                "The GitHub repository, as owner/name.",
                "rails/rails",
            )
            .shown_when("source", &[SOURCE_GITHUB]),
        );
        fields.push(
            source_field(
                "git",
                SOURCE_GIT,
                "Repository URL",
                "The Git repository's URL.",
                "https://github.com/rails/rails.git",
            )
            .shown_when("source", &[SOURCE_GIT]),
        );
        fields.push(
            source_field(
                "path",
                SOURCE_PATH,
                "Folder",
                "The gem's folder, relative to the Gemfile.",
                "../my_gem",
            )
            .shown_when("source", &[SOURCE_PATH]),
        );
        fields.push(
            source_field(
                "server",
                SOURCE_SERVER,
                "Server URL",
                "The gem server, such as a private one.",
                "https://gems.example.com",
            )
            .shown_when("source", &[SOURCE_SERVER]),
        );
    }
    if let Some((choice, value)) = &settings.reference {
        fields.push(
            OptionField::choice(
                "reference",
                "Version in Git",
                "The branch, tag or commit Bundler checks out.",
                [REFERENCE_DEFAULT]
                    .iter()
                    .chain(REFERENCE_KEYS.iter().map(|(choice, _)| choice))
                    .map(|choice| choice.to_string())
                    .collect(),
            )
            .initial(*choice)
            .shown_when("source", &[SOURCE_GITHUB, SOURCE_GIT]),
        );
        fields.push(
            OptionField::text(
                "reference_name",
                "Name",
                "The branch or tag's name, or the commit's SHA.",
                "main",
            )
            .initial(value.clone())
            .shown_when("reference", &["Branch", "Tag", "Commit"]),
        );
    }
    if let Some(platforms) = &settings.platforms {
        fields.push(
            OptionField::picks(
                "platforms",
                "Platforms",
                "The Rubies it installs on. All of them when none is picked.",
                Source::Fixed(PLATFORMS),
                "All platforms",
            )
            .initial(platforms.join(" ")),
        );
    }
    if let Some((choice, path)) = &settings.require {
        fields.push(
            OptionField::choice(
                "require",
                "Require",
                "Whether Rails loads the gem when it boots. Command-line tools are often not.",
                vec![
                    REQUIRE_ON_BOOT.to_string(),
                    REQUIRE_NOT_ON_BOOT.to_string(),
                    REQUIRE_OTHER_FILE.to_string(),
                ],
            )
            .initial(*choice),
        );
        fields.push(
            OptionField::text(
                "require_path",
                "File",
                "The file Rails requires in place of the gem's own, such as debug/prelude.",
                "debug/prelude",
            )
            .initial(path.clone())
            .shown_when("require", &[REQUIRE_OTHER_FILE]),
        );
    }
    fields
}

/// The options the dialog's `values` write, with those `settings` keeps as
/// written, in the order Rails' Gemfiles use: where from, then which
/// version in Git, the platforms, the rest and whether to require it.
fn gem_options(
    settings: &GemSettings,
    values: &OptionValues,
) -> Result<Vec<GemOption>, &'static str> {
    let mut options = Vec::new();
    let string_option = |key: &str, value: &str| GemOption {
        key: key.to_string(),
        value: format!("\"{}\"", value.trim().replace('"', "\\\"")),
    };
    if settings.source.is_some() {
        let choice = values.choice("source");
        if let Some((_, key)) = SOURCE_KEYS.iter().find(|(source, _)| *source == choice) {
            let field = if *key == "source" { "server" } else { key };
            let value = values.text(field).trim();
            if value.is_empty() {
                return Err("Enter where the gem comes from: its repository, folder or server.");
            }
            if *key == "github" && value.split('/').filter(|part| !part.is_empty()).count() != 2 {
                return Err("Repository takes owner/name, such as rails/rails.");
            }
            options.push(string_option(key, value));
        }
    }
    if settings.reference.is_some() {
        let choice = values.choice("reference");
        if let Some((_, key)) = REFERENCE_KEYS
            .iter()
            .find(|(reference, _)| *reference == choice)
        {
            let name = values.text("reference_name").trim();
            if name.is_empty() {
                return Err("Enter the branch, tag or commit to check out.");
            }
            options.push(string_option(key, name));
        }
    }
    if settings.platforms.is_some() {
        let platforms = values.text("platforms").trim();
        if !platforms.is_empty() {
            options.push(GemOption {
                key: "platforms".to_string(),
                value: format!("%i[ {platforms} ]"),
            });
        }
    }
    options.extend(settings.kept.iter().cloned());
    if settings.require.is_some() {
        let choice = values.choice("require");
        if choice == REQUIRE_OTHER_FILE && values.text("require_path").trim().is_empty() {
            return Err("Enter the file to require, such as debug/prelude.");
        }
        options.extend(require_option(choice, values.text("require_path")));
    }
    Ok(options)
}

/// Where a gem goes in the section `label`: its edit adding `code` there.
fn insertion_edit(
    text: &str,
    gemfile: &Gemfile,
    label: &str,
    code: &str,
) -> (Range<usize>, String) {
    if label == ALL_ENVIRONMENTS {
        let after_last_gem = gemfile
            .gems
            .iter()
            .filter(|gem| gem.block.is_none())
            .map(|gem| gem.lines.end)
            .max();
        let before_first_block = gemfile
            .blocks
            .iter()
            .filter_map(|block| block_header_line(text, block))
            .min();
        let at = after_last_gem.or(before_first_block).unwrap_or(text.len());
        return (at..at, with_line_break(text, at, &format!("{code}\n")));
    }
    if let Some(block) = gemfile
        .blocks
        .iter()
        .find(|block| block.label() == label && block.keyword == "group")
    {
        let at = block.end_line;
        return (at..at, format!("{}{code}\n", block.inner_indent));
    }
    let groups = label
        .split(", ")
        .map(|group| format!(":{group}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut block = String::new();
    if !text.is_empty() && !text.ends_with('\n') {
        block.push('\n');
    }
    if !text.trim().is_empty() {
        block.push('\n');
    }
    block.push_str(&format!("group {groups} do\n{INDENT}{code}\nend\n"));
    (text.len()..text.len(), block)
}

/// The start of the line a block opens on.
fn block_header_line(text: &str, block: &GemBlock) -> Option<usize> {
    let before_end = text.get(..block.end_line)?;
    let header = format!("{} {}", block.keyword, block.arguments);
    let header_at = before_end
        .rfind(&header)
        .or_else(|| before_end.rfind(&block.keyword))?;
    Some(
        before_end[..header_at]
            .rfind('\n')
            .map_or(0, |index| index + 1),
    )
}

/// `code` put at `at`, after a line break when `at` isn't at a line's start.
fn with_line_break(text: &str, at: usize, code: &str) -> String {
    if at > 0 && text.as_bytes().get(at - 1) != Some(&b'\n') {
        format!("\n{code}")
    } else {
        code.to_string()
    }
}

/// The lines of `gem` and its comment, with the blank line after them when
/// one comes before them too, so no two are left in a row.
fn deletion_range(text: &str, gem: &GemEntry) -> Range<usize> {
    let Range { start, mut end } = gem.lines.clone();
    let blank_before = start == 0
        || text
            .get(..start)
            .is_some_and(|before| before.ends_with("\n\n"));
    if blank_before && let Some(rest) = text.get(end..) {
        let next_line_end = rest.find('\n').map_or(rest.len(), |index| index + 1);
        if rest[..next_line_end].trim().is_empty() {
            end += next_line_end;
        }
    }
    start..end
}

/// The edits that move `gem`, with its comment, to the section `label`.
fn move_edits(
    text: &str,
    gemfile: &Gemfile,
    gem: &GemEntry,
    label: &str,
) -> Vec<(Range<usize>, String)> {
    let removed = deletion_range(text, gem);
    // `insertion_edit` indents the first line; the others take the same
    // indentation as the section's lines.
    let indent = section_indent(gemfile, label);
    let code = text
        .get(gem.lines.clone())
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(&format!("\n{indent}"));
    let (insert_at, inserted) = insertion_edit(text, gemfile, label, &code);
    // Text put where the removed lines are, or right after them, takes their
    // place in one edit, since the two would touch.
    if removed.contains(&insert_at.start) || insert_at.start == removed.end {
        return vec![(removed, inserted)];
    }
    in_file_order(vec![(removed, String::new()), (insert_at, inserted)])
}

/// The edits that move `gem`, with its comment, right above `target`, or
/// right below it when `below`, in `target`'s section.
fn drop_edits(
    text: &str,
    gem: &GemEntry,
    target: &GemEntry,
    below: bool,
) -> Vec<(Range<usize>, String)> {
    if gem.lines == target.lines {
        return Vec::new();
    }
    let removed = deletion_range(text, gem);
    let target_line_start = text
        .get(..target.statement.start)
        .and_then(|before| before.rfind('\n'))
        .map_or(0, |index| index + 1);
    let indent = text
        .get(target_line_start..target.statement.start)
        .unwrap_or_default();
    let mut code = text
        .get(gem.lines.clone())
        .unwrap_or_default()
        .lines()
        .map(|line| format!("{indent}{}\n", line.trim()))
        .collect::<String>();
    let insert_at = if below {
        target.lines.end
    } else {
        target.lines.start
    };
    if below && !text[..insert_at].ends_with('\n') {
        code = format!("\n{}", code.trim_end_matches('\n'));
    }
    if removed.contains(&insert_at) || insert_at == removed.end {
        return vec![(removed, code)];
    }
    in_file_order(vec![(removed, String::new()), (insert_at..insert_at, code)])
}

/// `edits` sorted by where they start, as a buffer takes them: given out of
/// order, it merges an edit into the one before it in the list.
fn in_file_order(mut edits: Vec<(Range<usize>, String)>) -> Vec<(Range<usize>, String)> {
    edits.sort_by_key(|(range, _)| range.start);
    edits
}

/// The indentation of the lines of the section `label`.
fn section_indent(gemfile: &Gemfile, label: &str) -> String {
    if label == ALL_ENVIRONMENTS {
        return String::new();
    }
    gemfile
        .blocks
        .iter()
        .find(|block| block.label() == label && block.keyword == "group")
        .map_or_else(|| INDENT.to_string(), |block| block.inner_indent.clone())
}

/// The gem `offset` places from the gem at `index` in its section: the one
/// before it for -1, the one after it for 1.
fn neighbor(gemfile: &Gemfile, index: usize, offset: isize) -> Option<usize> {
    let block = gemfile.gems.get(index)?.block;
    let mut same_section = (0..gemfile.gems.len()).filter(|other| {
        gemfile
            .gems
            .get(*other)
            .is_some_and(|gem| gem.block == block)
    });
    if offset < 0 {
        same_section.take_while(|other| *other < index).last()
    } else {
        same_section.find(|other| *other > index)
    }
}

/// The edit that swaps the lines of `first` and `second`, which comes after
/// it, comments included, leaving what's between them in place.
fn swap_edit(text: &str, first: &GemEntry, second: &GemEntry) -> Option<(Range<usize>, String)> {
    let with_newline = |range: Range<usize>| {
        let lines = text.get(range)?;
        Some(if lines.ends_with('\n') {
            lines.to_string()
        } else {
            format!("{lines}\n")
        })
    };
    let first_lines = with_newline(first.lines.clone())?;
    let second_lines = with_newline(second.lines.clone())?;
    let between = text.get(first.lines.end..second.lines.start)?;
    let mut swapped = String::new();
    swapped.push_str(&second_lines);
    swapped.push_str(between);
    swapped.push_str(&first_lines);
    // The file's last line keeps having no newline when it had none.
    if !text[..second.lines.end].ends_with('\n') {
        swapped.pop();
    }
    Some((first.lines.start..second.lines.end, swapped))
}

/// What a dialog changes: its edits, the gem to select after them, and the
/// section to move that gem to afterwards, when it isn't there.
struct GemChange {
    edits: Vec<(Range<usize>, String)>,
    gem: String,
    move_to: Option<String>,
}

/// The change that adds the gem `name` as `code`, described by
/// `description`, to the section `label`: the line that has it commented
/// out comes out of its comment, keeping that comment when `description` is
/// empty, and a new one goes at the end of the section otherwise.
fn addition_change(
    text: &str,
    gemfile: &Gemfile,
    name: &str,
    label: &str,
    code: &str,
    description: &str,
) -> GemChange {
    if let Some(commented) = gemfile
        .gems
        .iter()
        .find(|gem| gem.name == name && gem.is_commented())
    {
        let description = if description.trim().is_empty() {
            commented.description.clone().unwrap_or_default()
        } else {
            description.to_string()
        };
        return GemChange {
            edits: vec![gem_edit(text, commented, code, &description)],
            gem: name.to_string(),
            move_to: Some(label.to_string()),
        };
    }
    // `insertion_edit` indents the first line, the comment; the gem's line
    // takes the same indentation.
    let code = format!("{}{code}", comment_line(description, ""))
        .replace('\n', &format!("\n{}", section_indent(gemfile, label)));
    GemChange {
        edits: vec![insertion_edit(text, gemfile, label, &code)],
        gem: name.to_string(),
        move_to: None,
    }
}

/// The labels of the sections a gem can go in: all environments, the groups
/// the Gemfile has, and the usual ones it doesn't.
fn section_choices(gemfile: &Gemfile) -> Vec<String> {
    let mut choices = vec![ALL_ENVIRONMENTS.to_string()];
    for block in &gemfile.blocks {
        if block.keyword == "group" && !choices.contains(&block.label()) {
            choices.push(block.label());
        }
    }
    for groups in STANDARD_GROUPS {
        let label = groups.join(", ");
        if !choices.contains(&label) {
            choices.push(label);
        }
    }
    choices
}

// Opening the editor

pub(crate) struct GemfileVisualEditor;

impl VisualEditorProvider for GemfileVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_gemfile_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| GemfileEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<GemfileEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

pub(crate) fn is_gemfile_path(path: &str) -> bool {
    path == "Gemfile" || path.ends_with("/Gemfile")
}

// The view

pub(crate) struct GemfileEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    gemfile: Gemfile,
    /// The versions Gemfile.lock installed, or `None` before it's read or
    /// without one.
    locked: Option<HashMap<String, String>>,
    /// The selected gem, by index in the Gemfile's gems.
    selected: Option<usize>,
    /// The gem just added, to select once it's read.
    added: Option<String>,
    /// While a gem is dragged over another: that gem, and whether the
    /// dragged one would go below it rather than above.
    drop_target: Option<(usize, bool)>,
    search: Entity<InputField>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    load_lockfile: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl GemfileEditor {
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
        // `bundle install` and `bundle update` rewrite the lockfile.
        let project_subscription = cx.subscribe(&project, |this, _, event: &project::Event, cx| {
            if let project::Event::WorktreeUpdatedEntries(_, entries) = event
                && entries
                    .iter()
                    .any(|(path, _, _)| path.file_name() == Some("Gemfile.lock"))
            {
                this.load_lockfile(cx);
            }
        });
        let search = cx.new(|cx| InputField::new(window, cx, "Search gems…"));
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
            gemfile: Gemfile::default(),
            locked: None,
            selected: None,
            added: None,
            drop_target: None,
            search,
            context_menu: None,
            load_lockfile: Task::ready(()),
            _subscriptions: vec![
                buffer_subscription,
                project_subscription,
                search_subscription,
            ],
        };
        this.reparse(cx);
        this.load_lockfile(cx);
        this
    }

    fn lockfile_path(&self, cx: &App) -> Option<PathBuf> {
        let file = self.buffer.read(cx).file()?.as_local()?;
        Some(file.abs_path(cx).parent()?.join("Gemfile.lock"))
    }

    fn load_lockfile(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.lockfile_path(cx) else {
            return;
        };
        let fs = self.project.read(cx).fs().clone();
        self.load_lockfile = cx.spawn(async move |this, cx| {
            // A project whose gems were never installed has no lockfile.
            let locked = fs.load(&path).await.ok().map(|text| locked_versions(&text));
            this.update(cx, |this, cx| {
                this.locked = locked;
                cx.notify();
            })
            .log_err();
        });
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let selected_name = self
            .selected
            .and_then(|index| self.gemfile.gems.get(index))
            .map(|gem| gem.name.clone());
        self.gemfile = parse_gemfile(&self.buffer.read(cx).text());
        let wanted = self.added.take().or(selected_name);
        self.selected =
            wanted.and_then(|name| self.gemfile.gems.iter().position(|gem| gem.name == name));
        cx.notify();
    }

    /// The gems the search shows, by index, in the order of their sections.
    fn shown_gems(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).text(cx).to_lowercase();
        let query = query.trim();
        let mut shown = (0..self.gemfile.gems.len())
            .filter(|index| {
                let Some(gem) = self.gemfile.gems.get(*index) else {
                    return false;
                };
                query.is_empty()
                    || gem.name.to_lowercase().contains(query)
                    || gem
                        .description
                        .as_ref()
                        .is_some_and(|description| description.to_lowercase().contains(query))
            })
            .collect::<Vec<_>>();
        // Gems outside any block first, then each block's in file order.
        shown.sort_by_key(|index| {
            self.gemfile.gems.get(*index).map_or((0, *index), |gem| {
                (gem.block.map_or(0, |block| block + 1), *index)
            })
        });
        shown
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.selected = index;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let shown = self.shown_gems(cx);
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

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn selected_gem(&self) -> Option<&GemEntry> {
        self.gemfile.gems.get(self.selected?)
    }

    /// A handler that applies the change `change` makes of the text with
    /// what its dialog built, unless the Gemfile changed while it was open.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        change: impl Fn(&str, &Gemfile, &str) -> Option<GemChange> + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                if this.buffer.read(cx).version() != version {
                    this.show_error(
                        "The Gemfile changed while the dialog was open. Try again.",
                        cx,
                    );
                    return;
                }
                let text = this.buffer.read(cx).text();
                let gemfile = parse_gemfile(&text);
                let Some(change) = change(&text, &gemfile, &built) else {
                    return;
                };
                this.added = Some(change.gem.clone());
                // The edit and the move are undone together.
                this.buffer.update(cx, |buffer, cx| {
                    buffer.start_transaction();
                    buffer.edit(change.edits, None, cx);
                    if let Some(label) = &change.move_to {
                        let text = buffer.text();
                        let gemfile = parse_gemfile(&text);
                        if let Some(gem) = gemfile
                            .gems
                            .iter()
                            .find(|gem| gem.name == change.gem && !gem.is_commented())
                            && gemfile.section_label(gem.block) != *label
                        {
                            buffer.edit(move_edits(&text, &gemfile, gem, label), None, cx);
                        }
                    }
                    buffer.end_transaction(cx);
                });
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
                    options_dialog::open_insert_with(
                        workspace,
                        spec,
                        BUNDLER_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gem) = self.selected_gem().cloned() else {
            return;
        };
        let settings = gem_settings(&gem.options);
        let current_section = self.gemfile.section_label(gem.block);
        let sections = section_choices(&self.gemfile);
        // A gem in a block other than a group, such as `platforms`, stays in
        // it.
        let movable = sections.contains(&current_section);
        let mut fields = vec![
            OptionField::text("name", "Gem", "The gem's name on RubyGems.", "")
                .initial(gem.name.clone()),
            OptionField::text(
                "version",
                "Version",
                "The versions it accepts, such as ~> 1.2 or >= 2.1, < 3. Leave empty for any version.",
                "Any version",
            )
            .initial(gem.requirements.join(", ")),
            description_field().initial(gem.description.clone().unwrap_or_default()),
        ];
        if movable {
            fields.push(
                OptionField::choice("group", "Group", "The environments that load it.", sections)
                    .initial(current_section),
            );
        }
        fields.extend(gem_option_fields(&settings));
        let mut description = String::from(
            "Options with no field here stay as they are. Run bundle install after saving.",
        );
        if gem.is_commented() {
            description.push_str(" It's commented out; saving enables it.");
        }
        let spec = OptionsSpec {
            id: "rails-gemfile-edit-gem",
            title: format!("Edit {}", gem.name).into(),
            description: description.into(),
            run_label: "Save",
            fields,
            build: Rc::new(move |values| {
                let name = values.text("name").trim();
                if name.is_empty() {
                    return Err("Enter the gem.");
                }
                if name.contains(['"', '\'', ' ']) {
                    return Err("Gem takes the name it's published as, such as image_processing.");
                }
                let code = gem_code(
                    name,
                    &requirements_from(values.text("version")),
                    &gem_options(&settings, values)?,
                );
                let label = if movable {
                    values.choice("group")
                } else {
                    ALL_ENVIRONMENTS
                };
                Ok(DialogCommand::Insert(section_code(
                    label,
                    values.text("description"),
                    &code,
                )))
            }),
        };
        let insert = self.edit_handler(cx, move |text, _, built| {
            let (edited, label) = parse_section_code(built)?;
            let code = built.get(edited.statement.clone())?;
            let description = edited.description.clone().unwrap_or_default();
            Some(GemChange {
                edits: vec![gem_edit(text, &gem, code, &description)],
                gem: edited.name,
                move_to: movable.then_some(label),
            })
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn add_gem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let section = self
            .selected_gem()
            .map(|gem| self.gemfile.section_label(gem.block))
            .filter(|label| section_choices(&self.gemfile).contains(label))
            .unwrap_or_else(|| ALL_ENVIRONMENTS.to_string());
        let existing = self
            .gemfile
            .gems
            .iter()
            .filter(|gem| !gem.is_commented())
            .map(|gem| gem.name.clone())
            .collect::<Vec<_>>();
        let mut fields = vec![
            OptionField::text(
                "name",
                "Gem",
                "The gem's name on RubyGems.",
                "image_processing",
            ),
            OptionField::text(
                "version",
                "Version",
                "The versions it accepts, such as ~> 1.2 or >= 2.1, < 3. Leave empty for any version.",
                "Any version",
            ),
            description_field(),
            OptionField::choice(
                "group",
                "Group",
                "The environments that load it.",
                section_choices(&self.gemfile),
            )
            .initial(section),
        ];
        let settings = gem_settings(&[]);
        fields.extend(gem_option_fields(&settings));
        let spec = OptionsSpec {
            id: "rails-gemfile-add-gem",
            title: "Add Gem".into(),
            description: "Adds the gem to the Gemfile, or enables the line that has it commented out. Run bundle install to install it.".into(),
            run_label: "Add",
            fields,
            build: Rc::new(move |values| {
                let name = values.text("name").trim();
                if name.is_empty() {
                    return Err("Enter the gem.");
                }
                if name.contains(['"', '\'', ' ']) {
                    return Err("Gem takes the name it's published as, such as image_processing.");
                }
                if existing.iter().any(|existing| existing == name) {
                    return Err("The Gemfile has that gem already. Edit it instead.");
                }
                let options = gem_options(&settings, values)?;
                Ok(DialogCommand::Insert(section_code(
                    values.choice("group"),
                    values.text("description"),
                    &gem_code(name, &requirements_from(values.text("version")), &options),
                )))
            }),
        };
        let insert = self.edit_handler(cx, move |text, gemfile, built| {
            let (added, label) = parse_section_code(built)?;
            let code = built.get(added.statement.clone())?;
            let description = added.description.clone().unwrap_or_default();
            Some(addition_change(
                text,
                gemfile,
                &added.name,
                &label,
                code,
                &description,
            ))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    /// Uncomments the selected gem.
    fn enable_selected(&mut self, cx: &mut Context<Self>) {
        let Some(gem) = self.selected_gem() else {
            return;
        };
        let Some(marker) = gem.comment_marker.clone() else {
            return;
        };
        self.added = Some(gem.name.clone());
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(marker, "")], None, cx));
    }

    /// Enter: enables the selected gem when it's commented out, and edits it
    /// otherwise.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_gem().is_some_and(GemEntry::is_commented) {
            self.enable_selected(cx);
        } else {
            self.edit_selected(window, cx);
        }
    }

    /// The gems the Gemfile has that Gemfile.lock doesn't, once it's read.
    fn missing_gems(&self) -> usize {
        let Some(locked) = &self.locked else {
            return 0;
        };
        self.gemfile
            .gems
            .iter()
            .filter(|gem| !gem.is_commented() && !locked.contains_key(&gem.name))
            .count()
    }

    fn move_selected(&mut self, label: &str, cx: &mut Context<Self>) {
        let Some(gem) = self.selected_gem().cloned() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let edits = move_edits(&text, &self.gemfile, &gem, label);
        self.added = Some(gem.name);
        self.buffer
            .update(cx, |buffer, cx| buffer.edit(edits, None, cx));
    }

    fn set_drop_target(&mut self, target: Option<(usize, bool)>, cx: &mut Context<Self>) {
        if self.drop_target != target {
            self.drop_target = target;
            cx.notify();
        }
    }

    /// Where a gem dragged from `from` over `to` would go: `None` where it
    /// already is, or else `to` and whether it goes below it.
    fn drop_position(&self, from: usize, to: usize, below: bool) -> Option<(usize, bool)> {
        let gem = self.gemfile.gems.get(from)?;
        let target = self.gemfile.gems.get(to)?;
        let stays = from == to
            || (gem.block == target.block
                && if below {
                    neighbor(&self.gemfile, from, -1) == Some(to)
                } else {
                    neighbor(&self.gemfile, from, 1) == Some(to)
                });
        (!stays).then_some((to, below))
    }

    fn drop_gem(&mut self, from: usize, to: usize, below: bool, cx: &mut Context<Self>) {
        self.drop_target = None;
        let (Some(gem), Some(target)) = (self.gemfile.gems.get(from), self.gemfile.gems.get(to))
        else {
            return;
        };
        if self.drop_position(from, to, below).is_none() {
            cx.notify();
            return;
        }
        let text = self.buffer.read(cx).text();
        let edits = drop_edits(&text, gem, target, below);
        if edits.is_empty() {
            return;
        }
        self.added = Some(gem.name.clone());
        self.buffer
            .update(cx, |buffer, cx| buffer.edit(edits, None, cx));
    }

    fn drop_in_section(&mut self, from: usize, label: &str, cx: &mut Context<Self>) {
        self.drop_target = None;
        let Some(gem) = self.gemfile.gems.get(from) else {
            return;
        };
        if self.gemfile.section_label(gem.block) == label {
            return;
        }
        let text = self.buffer.read(cx).text();
        let edits = move_edits(&text, &self.gemfile, gem, label);
        self.added = Some(gem.name.clone());
        self.buffer
            .update(cx, |buffer, cx| buffer.edit(edits, None, cx));
    }

    fn can_reorder(&self, offset: isize) -> bool {
        self.selected
            .and_then(|index| neighbor(&self.gemfile, index, offset))
            .is_some()
    }

    /// Swaps the selected gem with the one before it in its group for -1, or
    /// with the one after it for 1.
    fn reorder_selected(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(other) = neighbor(&self.gemfile, index, offset) else {
            return;
        };
        let (Some(gem), Some(other_gem)) =
            (self.gemfile.gems.get(index), self.gemfile.gems.get(other))
        else {
            return;
        };
        let (first, second) = if other < index {
            (other_gem, gem)
        } else {
            (gem, other_gem)
        };
        let text = self.buffer.read(cx).text();
        let Some(edit) = swap_edit(&text, first, second) else {
            return;
        };
        self.added = Some(gem.name.clone());
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(gem) = self.selected_gem() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let range = deletion_range(&text, gem);
        self.selected = None;
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let gem = self.selected_gem()?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(gem.statement.start.min(snapshot.len())))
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
        let Some(gem) = self.selected_gem() else {
            return;
        };
        let current = self.gemfile.section_label(gem.block);
        let sections = section_choices(&self.gemfile)
            .into_iter()
            .filter(|section| *section != current)
            .collect::<Vec<_>>();
        let (can_move_up, can_move_down) = (self.can_reorder(-1), self.can_reorder(1));
        let commented = gem.is_commented();
        let this = cx.weak_entity();
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .when(commented, |menu| {
                    menu.action("Enable", EnableGem.boxed_clone())
                })
                .action("Edit…", EditGem.boxed_clone())
                .separator()
                .action_disabled_when(!can_move_up, "Move Up", MoveGemUp.boxed_clone())
                .action_disabled_when(!can_move_down, "Move Down", MoveGemDown.boxed_clone())
                .submenu("Move to", move |mut menu, _, _| {
                    for section in &sections {
                        let this = this.clone();
                        let section = section.clone();
                        menu = menu.entry(section.clone(), None, move |_, cx| {
                            this.update(cx, |this, cx| this.move_selected(&section, cx))
                                .log_err();
                        });
                    }
                    menu
                })
                .separator()
                .action("Show in Code", ShowGemInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteGem.boxed_clone())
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
            .when(self.missing_gems() > 0, |toolbar| {
                toolbar.child(
                    Button::new("bundle-install", "Bundle Install")
                        .start_icon(Icon::new(IconName::Download).size(IconSize::Small))
                        .tooltip(Tooltip::text(
                            "Installs the gems Gemfile.lock doesn't have yet, with bundle install.",
                        ))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(zed_actions::bundle::Install.boxed_clone(), cx)
                        }),
                )
            })
            .child(
                Button::new("add-gem", "Add Gem")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text(
                        "Adds a gem, such as image_processing, to the selected gem's group.",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.add_gem(window, cx))),
            )
    }

    /// A row of the columns: Gem, Version and Installed at fixed
    /// widths, and Description as wide as what's left.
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
        Self::columns([
            heading("Gem"),
            heading("Version"),
            heading("Installed"),
            heading("Description"),
        ])
        .py_0p5()
        .into_any_element()
    }

    fn render_section(&self, label: String, cx: &mut Context<Self>) -> AnyElement {
        let section = label.clone();
        h_flex()
            .flex_none()
            .px_2()
            .pt_2()
            .pb_0p5()
            .drag_over::<DraggedGem>(|style, _, _, cx| {
                style.bg(cx.theme().colors().drop_target_background)
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedGem, _, cx| {
                // Its index is one in the file of the tab it came from.
                if dragged.editor == cx.entity_id() {
                    this.drop_in_section(dragged.index, &section, cx);
                }
            }))
            .child(
                Label::new(label)
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_gem(&self, index: usize, gem: &GemEntry, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let cell = |text: String, color: Color, cx: &App| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(color)
                .buffer_font(cx)
                .truncate()
                .into_any_element()
        };
        let version = if gem.requirements.is_empty() {
            cell("any".to_string(), Color::Muted, cx)
        } else if gem.is_commented() {
            cell(gem.requirements.join(", "), Color::Muted, cx)
        } else {
            cell(gem.requirements.join(", "), Color::Default, cx)
        };
        let commented = gem.is_commented();
        let installed = match (
            &self.locked,
            self.locked
                .as_ref()
                .and_then(|locked| locked.get(&gem.name)),
        ) {
            _ if commented => cell("commented out".to_string(), Color::Muted, cx),
            (_, Some(version)) => cell(version.clone(), Color::Default, cx),
            (Some(_), None) => cell("not installed".to_string(), Color::Warning, cx),
            (None, None) => cell(String::new(), Color::Muted, cx),
        };
        let description = Label::new(gem.description.clone().unwrap_or_default())
            .size(LabelSize::Small)
            .color(Color::Muted)
            .truncate()
            .into_any_element();
        Self::columns([
            cell(
                gem.name.clone(),
                if commented {
                    Color::Muted
                } else {
                    Color::Accent
                },
                cx,
            ),
            version,
            installed,
            description,
        ])
        .id(SharedString::from(format!("gem-{index}")))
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
        .relative()
        .on_drag(
            DraggedGem {
                editor: cx.entity_id(),
                index,
            },
            {
                let name = SharedString::from(gem.name.clone());
                move |_, _, _, cx| cx.new(|_| GemDragPreview { name: name.clone() })
            },
        )
        // Every row hears every move of the drag, so each sets the target
        // only while the pointer is over it.
        .on_drag_move(
            cx.listener(move |this, event: &DragMoveEvent<DraggedGem>, _, cx| {
                let dragged = event.drag(cx);
                // Its index is one in the file of the tab it came from.
                if dragged.editor != cx.entity_id() {
                    return;
                }
                let from = dragged.index;
                let position = event.event.position;
                if event.bounds.contains(&position) {
                    let below = position.y > event.bounds.center().y;
                    let target = this.drop_position(from, index, below);
                    this.set_drop_target(target, cx);
                } else if this.drop_target.is_some_and(|(target, _)| target == index) {
                    this.set_drop_target(None, cx);
                }
            }),
        )
        .on_drop(cx.listener(move |this, dragged: &DraggedGem, _, cx| {
            if dragged.editor == cx.entity_id()
                && let Some((target, below)) = this.drop_target
                && target == index
            {
                this.drop_gem(dragged.index, target, below, cx);
            } else {
                this.set_drop_target(None, cx);
            }
        }))
        .when_some(
            self.drop_target
                .filter(|(target, _)| *target == index)
                .map(|(_, below)| below),
            |row, below| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .bg(colors.text_accent)
                        .when(below, |line| line.bottom_0())
                        .when(!below, |line| line.top_0()),
                )
            },
        )
        .into_any_element()
    }
}

/// A gem dragged in the list.
#[derive(Clone)]
struct DraggedGem {
    editor: EntityId,
    index: usize,
}

/// What shows under the pointer while dragging a gem.
struct GemDragPreview {
    name: SharedString,
}

impl Render for GemDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(cx.theme().colors().elevated_surface_background)
            .border_1()
            .border_color(cx.theme().colors().border)
            .child(
                Label::new(self.name.clone())
                    .size(LabelSize::Small)
                    .buffer_font(cx),
            )
    }
}

impl EventEmitter<ItemEvent> for GemfileEditor {}

impl Focusable for GemfileEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for GemfileEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        "Gemfile".into()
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

impl Render for GemfileEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsGemfileEditor");
        // Keys such as Backspace act on the selected gem only while the
        // search isn't being typed in.
        if !self.search.focus_handle(cx).contains_focused(window, cx) {
            key_context.add("not_editing");
        }
        // A drag let go outside the list, or cancelled, drops nowhere.
        if !cx.has_active_drag() {
            self.drop_target = None;
        }
        let shown = self.shown_gems(cx);
        let searching = !self.search.read(cx).is_empty(cx);
        let message: Option<SharedString> = if shown.is_empty() && searching {
            Some("No gems match the search.".into())
        } else if self.gemfile.gems.is_empty() {
            Some("No gems yet. Use Add Gem to add one.".into())
        } else {
            None
        };
        let mut rows = Vec::new();
        let mut section = None;
        for index in shown {
            let Some(gem) = self.gemfile.gems.get(index).cloned() else {
                continue;
            };
            if section != Some(gem.block) {
                section = Some(gem.block);
                rows.push(self.render_section(self.gemfile.section_label(gem.block), cx));
            }
            rows.push(self.render_gem(index, &gem, cx));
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
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &ConfirmGem, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &EditGem, window, cx| this.edit_selected(window, cx)))
            .on_action(cx.listener(|this, _: &EnableGem, _, cx| this.enable_selected(cx)))
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| {
                    buffer.undo(cx);
                });
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| {
                    buffer.redo(cx);
                });
            }))
            .on_action(
                cx.listener(|this, _: &zed_actions::search::FocusSearch, window, cx| {
                    window.focus(&this.search.focus_handle(cx), cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &editor::actions::Cancel, window, cx| {
                    if this.search.focus_handle(cx).contains_focused(window, cx) {
                        this.search
                            .update(cx, |search, cx| search.set_text("", window, cx));
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    } else {
                        cx.propagate();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &MoveGemUp, _, cx| this.reorder_selected(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveGemDown, _, cx| this.reorder_selected(1, cx)))
            .on_action(cx.listener(|this, _: &DeleteGem, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowGemInCode, window, cx| this.show_in_code(window, cx)),
            )
            .child(self.render_toolbar(cx))
            .when(!self.gemfile.gems.is_empty(), |this| {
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
                            .id("gems")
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
    use crate::options_dialog::OptionValue;

    impl GemEntry {
        fn option(&self, key: &str) -> Option<&str> {
            self.options
                .iter()
                .find(|option| option.key == key)
                .map(|option| option.value.as_str())
        }
    }

    const RAILS_GEMFILE: &str = r#"source "https://rubygems.org"

# Bundle edge Rails instead: gem "rails", github: "rails/rails", branch: "main"
gem "rails", "~> 8.1.4"
# Use the Puma web server [https://github.com/puma/puma]
gem "puma", ">= 5.0"

# Use Active Model has_secure_password
# gem "bcrypt", "~> 3.1.7"

# Windows does not include zoneinfo files, so bundle the tzinfo-data gem
gem "tzinfo-data", platforms: %i[ windows jruby ]

# Reduces boot times through caching; required in config/boot.rb
gem "bootsnap", require: false

group :development, :test do
  # See https://guides.rubyonrails.org/debugging_rails_applications.html
  gem "debug", platforms: %i[ mri windows ], require: "debug/prelude"

  # Static analysis for security vulnerabilities
  gem "brakeman", require: false
end

group :test do
  gem "capybara"
end
"#;

    /// Applies `edits`, which must be in file order and apart, as a buffer
    /// merges them otherwise.
    fn apply(text: &str, edits: Vec<(Range<usize>, String)>) -> String {
        assert!(
            edits.windows(2).all(|pair| pair[0].0.end < pair[1].0.start),
            "edits out of file order or touching: {edits:?}"
        );
        let mut text = text.to_string();
        for (range, new_text) in edits.into_iter().rev() {
            text.replace_range(range, &new_text);
        }
        text
    }

    #[test]
    fn test_parse_gems_and_groups() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        let names = gemfile
            .gems
            .iter()
            .map(|gem| gem.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "rails",
                "puma",
                "bcrypt",
                "tzinfo-data",
                "bootsnap",
                "debug",
                "brakeman",
                "capybara"
            ]
        );
        let bcrypt = &gemfile.gems[2];
        assert!(bcrypt.is_commented());
        assert_eq!(bcrypt.requirements, ["~> 3.1.7"]);
        assert_eq!(
            bcrypt.description.as_deref(),
            Some("Use Active Model has_secure_password")
        );
        assert_eq!(
            &RAILS_GEMFILE[bcrypt.statement.clone()],
            "gem \"bcrypt\", \"~> 3.1.7\""
        );
        let gemfile = Gemfile {
            gems: gemfile
                .gems
                .into_iter()
                .filter(|gem| !gem.is_commented())
                .collect(),
            ..gemfile
        };
        let rails = &gemfile.gems[0];
        assert_eq!(rails.requirements, ["~> 8.1.4"]);
        assert_eq!(
            rails.description.as_deref(),
            Some(
                "Bundle edge Rails instead: gem \"rails\", github: \"rails/rails\", branch: \"main\""
            )
        );
        let debug = &gemfile.gems[4];
        assert_eq!(debug.option("platforms"), Some("%i[ mri windows ]"));
        assert_eq!(debug.option("require"), Some("\"debug/prelude\""));
        assert_eq!(gemfile.section_label(debug.block), "development, test");
        assert_eq!(gemfile.section_label(gemfile.gems[6].block), "test");
        assert_eq!(gemfile.section_label(rails.block), ALL_ENVIRONMENTS);
        assert_eq!(
            &RAILS_GEMFILE[gemfile.gems[3].statement.clone()],
            "gem \"bootsnap\", require: false"
        );
        let test_group = &gemfile.blocks[1];
        assert_eq!(&RAILS_GEMFILE[test_group.end_line..], "end\n");
    }

    #[test]
    fn test_multiline_gem_and_trailing_comment() {
        let text = "gem \"a\",\n  require: false\ngem \"b\" # The b gem\n";
        let gemfile = parse_gemfile(text);
        assert_eq!(gemfile.gems[0].option("require"), Some("false"));
        assert_eq!(gemfile.gems[1].description.as_deref(), Some("The b gem"));
        assert_eq!(&text[gemfile.gems[1].statement.clone()], "gem \"b\"");
        assert_eq!(
            &text[gemfile.gems[0].statement.clone()],
            "gem \"a\",\n  require: false"
        );
    }

    #[test]
    fn test_add_to_existing_group_and_new_group() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        let edit = insertion_edit(RAILS_GEMFILE, &gemfile, "test", "gem \"webmock\"");
        let edited = apply(RAILS_GEMFILE, vec![edit]);
        assert!(edited.ends_with("  gem \"capybara\"\n  gem \"webmock\"\nend\n"));

        let edit = insertion_edit(RAILS_GEMFILE, &gemfile, "production", "gem \"pg\"");
        let edited = apply(RAILS_GEMFILE, vec![edit]);
        assert!(edited.ends_with("end\n\ngroup :production do\n  gem \"pg\"\nend\n"));

        let edit = insertion_edit(RAILS_GEMFILE, &gemfile, ALL_ENVIRONMENTS, "gem \"pg\"");
        let edited = apply(RAILS_GEMFILE, vec![edit]);
        assert!(edited.contains("gem \"bootsnap\", require: false\ngem \"pg\"\n\ngroup"));
    }

    #[test]
    fn test_move_takes_the_comment_along() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        let brakeman = &gemfile.gems[6];
        let edited = apply(
            RAILS_GEMFILE,
            move_edits(RAILS_GEMFILE, &gemfile, brakeman, "test"),
        );
        assert!(edited.contains(
            "group :test do\n  gem \"capybara\"\n  # Static analysis for security vulnerabilities\n  gem \"brakeman\", require: false\nend\n"
        ));
        assert!(edited.contains("require: \"debug/prelude\"\n\nend\n"));
        assert_eq!(parse_gemfile(&edited).gems.len(), 8);
    }

    #[test]
    fn test_reorder_within_a_group() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        // brakeman's neighbour above is debug, in the same group; capybara,
        // after it in the file, is in another group.
        assert_eq!(neighbor(&gemfile, 6, -1), Some(5));
        assert_eq!(neighbor(&gemfile, 6, 1), None);
        assert_eq!(neighbor(&gemfile, 0, -1), None);
        let edit =
            swap_edit(RAILS_GEMFILE, &gemfile.gems[5], &gemfile.gems[6]).expect("a swap edit");
        let edited = apply(RAILS_GEMFILE, vec![edit]);
        assert!(edited.contains(
            "group :development, :test do\n  # Static analysis for security vulnerabilities\n  gem \"brakeman\", require: false\n\n  # See https://guides.rubyonrails.org/debugging_rails_applications.html\n  gem \"debug\""
        ));
        let names = parse_gemfile(&edited)
            .gems
            .into_iter()
            .map(|gem| gem.name)
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "rails",
                "puma",
                "bcrypt",
                "tzinfo-data",
                "bootsnap",
                "brakeman",
                "debug",
                "capybara"
            ]
        );
    }

    fn options_of(code: &str) -> Vec<GemOption> {
        parse_gemfile(code)
            .gems
            .into_iter()
            .next()
            .map(|gem| gem.options)
            .unwrap_or_default()
    }

    #[test]
    fn test_gem_settings_read_the_options_the_dialog_shows() {
        let settings = gem_settings(&options_of(
            "gem \"debug\", platforms: %i[ mri windows ], require: \"debug/prelude\"",
        ));
        assert_eq!(
            settings.platforms,
            Some(vec!["mri".to_string(), "windows".to_string()])
        );
        assert_eq!(
            settings.require,
            Some((REQUIRE_OTHER_FILE, "debug/prelude".to_string()))
        );
        assert_eq!(settings.source, Some((SOURCE_RUBYGEMS, String::new())));
        assert!(settings.kept.is_empty());

        let settings = gem_settings(&options_of(
            "gem \"rails\", github: \"rails/rails\", branch: \"main\", group: :test",
        ));
        assert_eq!(
            settings.source,
            Some((SOURCE_GITHUB, "rails/rails".to_string()))
        );
        assert_eq!(settings.reference, Some(("Branch", "main".to_string())));
        assert_eq!(settings.kept.len(), 1);

        // Written in a way the dialog can't show: kept as it is.
        let settings = gem_settings(&options_of(
            "gem \"tzinfo-data\", platforms: %i[ windows jruby x64_mingw ], github: ENV[\"REPO\"]",
        ));
        assert_eq!(settings.platforms, None);
        assert_eq!(settings.source, None);
        assert_eq!(settings.reference, None);
        assert_eq!(settings.kept.len(), 2);
    }

    #[test]
    fn test_gem_options_from_the_dialog() {
        let settings = gem_settings(&options_of("gem \"rails\", group: :test, require: false"));
        let values = OptionValues(vec![
            ("source", OptionValue::Choice(SOURCE_GITHUB.to_string())),
            ("github", OptionValue::Text("rails/rails".to_string())),
            ("reference", OptionValue::Choice("Tag".to_string())),
            ("reference_name", OptionValue::Text("v8.0.0".to_string())),
            ("platforms", OptionValue::Text("mri windows".to_string())),
            (
                "require",
                OptionValue::Choice(REQUIRE_NOT_ON_BOOT.to_string()),
            ),
        ]);
        let options = gem_options(&settings, &values).expect("options");
        assert_eq!(
            gem_code("rails", &[], &options),
            "gem \"rails\", github: \"rails/rails\", tag: \"v8.0.0\", platforms: %i[ mri windows ], group: :test, require: false"
        );

        let values = OptionValues(vec![
            ("source", OptionValue::Choice(SOURCE_GITHUB.to_string())),
            ("github", OptionValue::Text("rails".to_string())),
        ]);
        assert!(gem_options(&settings, &values).is_err());
    }

    #[test]
    fn test_edit_description() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        let debug = &gemfile.gems[5];
        let code = "gem \"debug\", require: false";
        // The same description: only the statement changes.
        let edited = apply(
            RAILS_GEMFILE,
            vec![gem_edit(
                RAILS_GEMFILE,
                debug,
                code,
                debug.description.as_deref().unwrap_or_default(),
            )],
        );
        assert!(edited.contains(
            "  # See https://guides.rubyonrails.org/debugging_rails_applications.html\n  gem \"debug\", require: false\n"
        ));
        // A new one replaces the comment above.
        let edited = apply(
            RAILS_GEMFILE,
            vec![gem_edit(RAILS_GEMFILE, debug, code, "Debugger")],
        );
        assert!(edited.contains("do\n  # Debugger\n  gem \"debug\", require: false\n"));
        // None takes the comment away.
        let edited = apply(
            RAILS_GEMFILE,
            vec![gem_edit(RAILS_GEMFILE, debug, code, "")],
        );
        assert!(edited.contains("do\n  gem \"debug\", require: false\n"));
        // One after the statement goes above it when changed.
        let text = "gem \"a\" # old\n";
        let gem = &parse_gemfile(text).gems[0];
        assert_eq!(
            apply(text, vec![gem_edit(text, gem, "gem \"a\"", "new")]),
            "# new\ngem \"a\"\n"
        );
    }

    #[test]
    fn test_drop_moves_a_gem_to_the_one_dropped_on() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        let names = |text: &str| {
            parse_gemfile(text)
                .gems
                .into_iter()
                .map(|gem| gem.name)
                .collect::<Vec<_>>()
        };
        // Dropped on the lower half of a gem below it: right under that gem.
        let edited = apply(
            RAILS_GEMFILE,
            drop_edits(RAILS_GEMFILE, &gemfile.gems[0], &gemfile.gems[1], true),
        );
        assert_eq!(names(&edited)[..2], ["puma", "rails"]);
        // Dropped on the upper half of a gem below it: right above that gem.
        let edited = apply(
            RAILS_GEMFILE,
            drop_edits(RAILS_GEMFILE, &gemfile.gems[0], &gemfile.gems[4], false),
        );
        assert_eq!(
            names(&edited)[..5],
            ["puma", "bcrypt", "tzinfo-data", "rails", "bootsnap"]
        );
        // Dropped on the lower half of a gem above it: right under that gem.
        let edited = apply(
            RAILS_GEMFILE,
            drop_edits(RAILS_GEMFILE, &gemfile.gems[4], &gemfile.gems[0], true),
        );
        assert_eq!(
            names(&edited)[..5],
            ["rails", "bootsnap", "puma", "bcrypt", "tzinfo-data"]
        );
        // Dropped in another group: indented as that group's gems, with its
        // comment.
        let edited = apply(
            RAILS_GEMFILE,
            drop_edits(RAILS_GEMFILE, &gemfile.gems[4], &gemfile.gems[5], false),
        );
        assert!(edited.contains(
            "group :development, :test do\n  # Reduces boot times through caching; required in config/boot.rb\n  gem \"bootsnap\", require: false\n"
        ));
        assert_eq!(
            parse_gemfile(&edited).gems[4].block,
            parse_gemfile(&edited).gems[5].block
        );
        assert!(drop_edits(RAILS_GEMFILE, &gemfile.gems[3], &gemfile.gems[3], false).is_empty());
    }

    #[test]
    fn test_swap_keeps_a_last_line_without_newline() {
        let text = "gem \"a\"\ngem \"b\"";
        let gemfile = parse_gemfile(text);
        let edit = swap_edit(text, &gemfile.gems[0], &gemfile.gems[1]).expect("a swap edit");
        assert_eq!(apply(text, vec![edit]), "gem \"b\"\ngem \"a\"");
    }

    #[test]
    fn test_delete_takes_the_comment_and_one_blank_line() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        let range = deletion_range(RAILS_GEMFILE, &gemfile.gems[3]);
        let edited = apply(RAILS_GEMFILE, vec![(range, String::new())]);
        assert!(!edited.contains("tzinfo"));
        assert!(edited.contains("# gem \"bcrypt\", \"~> 3.1.7\"\n\n# Reduces boot times"));
    }

    #[test]
    fn test_enable_and_add_commented_gems() {
        let gemfile = parse_gemfile(RAILS_GEMFILE);
        let bcrypt = &gemfile.gems[2];
        let marker = bcrypt.comment_marker.clone().expect("commented out");
        let edited = apply(RAILS_GEMFILE, vec![(marker, String::new())]);
        assert!(
            edited
                .contains("# Use Active Model has_secure_password\ngem \"bcrypt\", \"~> 3.1.7\"\n")
        );

        // Adding it enables its line, with its comment, and changes it.
        let change = addition_change(
            RAILS_GEMFILE,
            &gemfile,
            "bcrypt",
            ALL_ENVIRONMENTS,
            "gem \"bcrypt\", \"~> 3.2\"",
            "",
        );
        let edited = apply(RAILS_GEMFILE, change.edits);
        assert!(edited.contains(
            "# Use Active Model has_secure_password\ngem \"bcrypt\", \"~> 3.2\"\n\n# Windows"
        ));
        assert_eq!(edited.matches("bcrypt").count(), 1);
        assert_eq!(change.move_to.as_deref(), Some(ALL_ENVIRONMENTS));

        // Another gem goes at the end of its section.
        let change = addition_change(
            RAILS_GEMFILE,
            &gemfile,
            "webmock",
            "test",
            "gem \"webmock\"",
            "Stubs HTTP",
        );
        let edited = apply(RAILS_GEMFILE, change.edits);
        assert!(edited.ends_with("  gem \"capybara\"\n  # Stubs HTTP\n  gem \"webmock\"\nend\n"));
    }

    #[test]
    fn test_section_code() {
        let code = section_code("development, test", "Debugger", "gem \"debug\"");
        assert_eq!(
            code,
            "group :development, :test do\n  # Debugger\n  gem \"debug\"\nend"
        );
        let (gem, label) = parse_section_code(&code).expect("a gem");
        assert_eq!(gem.name, "debug");
        assert_eq!(gem.description.as_deref(), Some("Debugger"));
        assert_eq!(label, "development, test");
        let code = section_code(ALL_ENVIRONMENTS, "", "gem \"pg\"");
        assert_eq!(code, "gem \"pg\"");
        assert_eq!(
            parse_section_code(&code).map(|(_, label)| label),
            Some(ALL_ENVIRONMENTS.to_string())
        );
    }

    #[test]
    fn test_gem_code_and_require() {
        let options = vec![
            GemOption {
                key: "platforms".to_string(),
                value: "%i[ mri windows ]".to_string(),
            },
            require_option(REQUIRE_OTHER_FILE, "debug/prelude").expect("a require option"),
        ];
        assert_eq!(
            gem_code("debug", &requirements_from(">= 1.0, < 2"), &options),
            "gem \"debug\", \">= 1.0\", \"< 2\", platforms: %i[ mri windows ], require: \"debug/prelude\""
        );
        assert_eq!(require_option(REQUIRE_ON_BOOT, ""), None);
    }

    #[test]
    fn test_locked_versions() {
        let lockfile = "GEM\n  remote: https://rubygems.org/\n  specs:\n    actioncable (8.1.4.1)\n      actionpack (= 8.1.4.1)\n    nokogiri (1.18.9-arm64-darwin)\n\nPLATFORMS\n  arm64-darwin\n";
        let versions = locked_versions(lockfile);
        assert_eq!(
            versions.get("actioncable").map(String::as_str),
            Some("8.1.4.1")
        );
        assert_eq!(
            versions.get("nokogiri").map(String::as_str),
            Some("1.18.9-arm64-darwin")
        );
        assert!(!versions.contains_key("actionpack"));
    }
}
