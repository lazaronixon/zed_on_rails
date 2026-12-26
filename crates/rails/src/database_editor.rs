//! A visual editor of `config/database.yml`: the connections it configures,
//! one row each, by the environment they are in, with the settings they set
//! and those they take from the settings they merge in with `<<: *name`. A
//! connection's settings are changed in a dialog that changes only their own
//! lines, so the file's comments, anchors and ERB stay as they are.

use std::{ops::Range, rc::Rc};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};

actions!(
    database_editor,
    [
        /// Opens the dialog that edits the selected connection.
        EditConnection,
        /// Opens the dialog that adds a database to an environment.
        AddDatabase,
        /// Deletes the selected connection.
        DeleteConnection,
        /// Shows the code, with the cursor on the selected connection.
        ShowConnectionInCode,
    ]
);

const INDENT: usize = 2;
const DATABASE_GUIDE: &str =
    "https://guides.rubyonrails.org/configuring.html#configuring-a-database";
const MULTIPLE_DATABASES_GUIDE: &str =
    "https://guides.rubyonrails.org/active_record_multiple_databases.html";
const NO_MERGE: &str = "None";
const ADAPTERS: &[&str] = &["sqlite3", "postgresql", "mysql2", "trilogy"];
/// The adapters that connect to a server, which the server settings are for.
const SERVER_ADAPTERS: &[&str] = &["postgresql", "mysql2", "trilogy"];
/// The adapter choice of a connection that has none.
const NO_ADAPTER: &str = "Not set";
/// The databases Rails names in an environment with several, and a choice
/// for one of another name.
const DATABASE_NAMES: &[&str] = &["primary", "primary_replica", "cache", "queue", "cable"];
const OTHER_DATABASE: &str = "Another name";
const UNREADABLE: &str =
    "database.yml holds YAML the visual editor can't show. Switch to Code to change it.";
/// The widths of the columns before Database, which takes the rest of the
/// row: Connection, Adapter, Host, Username and Max connections.
const CONNECTION_WIDTH: Pixels = px(150.);
const ADAPTER_WIDTH: Pixels = px(110.);
const HOST_WIDTH: Pixels = px(170.);
const USERNAME_WIDTH: Pixels = px(140.);
const MAX_CONNECTIONS_WIDTH: Pixels = px(320.);

/// A setting the connection dialog has a field for.
struct SettingField {
    key: &'static str,
    title: &'static str,
    description: &'static str,
    placeholder: &'static str,
    /// Whether only adapters that connect to a server read it.
    server: bool,
    /// Whether it takes a whole number, or ERB.
    number: bool,
}

const SETTING_FIELDS: &[SettingField] = &[
    SettingField {
        key: "database",
        title: "Database",
        description: "The database's name, or its file for SQLite.",
        placeholder: "storage/development.sqlite3",
        server: false,
        number: false,
    },
    SettingField {
        key: "url",
        title: "URL",
        description: "A URL with the connection's settings, such as <%= ENV[\"DATABASE_URL\"] %>. What it says wins over the settings here.",
        placeholder: "<%= ENV[\"DATABASE_URL\"] %>",
        server: false,
        number: false,
    },
    SettingField {
        key: "host",
        title: "Host",
        description: "The server it connects to.",
        placeholder: "localhost",
        server: true,
        number: false,
    },
    SettingField {
        key: "port",
        title: "Port",
        description: "The server's port. Leave empty for the adapter's own.",
        placeholder: "5432",
        server: true,
        number: true,
    },
    SettingField {
        key: "username",
        title: "Username",
        description: "The user it connects as.",
        placeholder: "app",
        server: true,
        number: false,
    },
    SettingField {
        key: "password",
        title: "Password",
        description: "Best read from the environment, such as <%= ENV[\"DATABASE_PASSWORD\"] %>.",
        placeholder: "<%= ENV[\"DATABASE_PASSWORD\"] %>",
        server: true,
        number: false,
    },
    SettingField {
        key: "max_connections",
        title: "Max connections",
        description: "The most connections it keeps open, one per thread.",
        placeholder: "5",
        server: false,
        number: true,
    },
    SettingField {
        key: "timeout",
        title: "Timeout",
        description: "How long, in milliseconds, it waits for the database.",
        placeholder: "5000",
        server: false,
        number: true,
    },
    SettingField {
        key: "encoding",
        title: "Encoding",
        description: "The character set of the connection.",
        placeholder: "unicode",
        server: true,
        number: false,
    },
];

/// The field for a database's own migrations, of a connection in an
/// environment with several.
const MIGRATIONS_FIELD: SettingField = SettingField {
    key: "migrations_paths",
    title: "Migrations path",
    description: "Where its migrations are, such as db/cache_migrate.",
    placeholder: "db/cache_migrate",
    server: false,
    number: false,
};

// The file

/// A `key: value` line of the file, with the lines of the keys nested under
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct YamlEntry {
    pub(crate) key: String,
    /// The anchor it is shared as, such as `default` in `default: &default`.
    pub(crate) anchor: Option<String>,
    /// The value after the key and anchor, as written; empty for a mapping.
    pub(crate) value: String,
    pub(crate) value_range: Range<usize>,
    /// Where its key starts.
    pub(crate) start: usize,
    /// Its lines and those of the keys nested under it, from the start of its
    /// first line to the end of its last one, newline included.
    pub(crate) lines: Range<usize>,
    /// Where the comment lines right above it start, which describe it and go
    /// with it when it's deleted.
    pub(crate) comment_start: usize,
    pub(crate) indent: usize,
    /// Whether its value goes on over lines of its own, such as a list,
    /// which the editor shows but doesn't change.
    pub(crate) multiline: bool,
    pub(crate) children: Vec<YamlEntry>,
}

impl YamlEntry {
    /// The name of the settings it merges in with `<<: *name`.
    pub(crate) fn merged(&self) -> Option<&str> {
        self.children
            .iter()
            .find(|child| child.key == "<<")
            .and_then(|merge| merge.value.strip_prefix('*'))
    }

    pub(crate) fn is_mapping(&self) -> bool {
        self.value.is_empty() && !self.children.is_empty()
    }

    /// The settings it sets itself: its keys with a value of their own.
    fn own_settings(&self) -> impl Iterator<Item = &YamlEntry> {
        self.children
            .iter()
            .filter(|child| child.key != "<<" && !child.is_mapping())
    }

    /// The databases in it, as in an environment with several of them.
    fn databases(&self) -> impl Iterator<Item = (usize, &YamlEntry)> {
        self.children
            .iter()
            .enumerate()
            .filter(|(_, child)| child.is_mapping())
    }
}

struct Line {
    indent: usize,
    key: String,
    anchor: Option<String>,
    value: String,
    value_range: Range<usize>,
    start: usize,
    lines: Range<usize>,
    comment_start: usize,
    multiline: bool,
}

/// The keys of a YAML file of nested mappings, such as `database.yml`, or
/// `None` for one that holds YAML this reading doesn't follow, such as a
/// mapping inside a list.
pub(crate) fn parse_yaml(text: &str) -> Option<Vec<YamlEntry>> {
    let mut lines: Vec<Line> = Vec::new();
    let mut comment_start = None;
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() {
            comment_start = None;
            continue;
        }
        if trimmed.starts_with('#') {
            comment_start.get_or_insert(line_start);
            continue;
        }
        if trimmed == "---" && lines.is_empty() {
            continue;
        }
        let key_line = key_line(trimmed, line_start + indent);
        match (key_line, lines.last_mut()) {
            (Some((key, anchor, value, value_range)), _) => lines.push(Line {
                indent,
                key,
                anchor,
                value,
                value_range,
                start: line_start + indent,
                lines: line_start..offset,
                comment_start: comment_start.take().unwrap_or(line_start),
                multiline: false,
            }),
            // A list item or the rest of a value under the key above it.
            (None, Some(previous)) if indent > previous.indent => {
                previous.lines.end = offset;
                previous.multiline = true;
                comment_start = None;
            }
            // The next item of a list of mappings, less indented than the
            // keys of the item before it, which belongs to the list's key.
            // YAML lets a list's dashes sit at its key's own indentation, as
            // Dependabot writes `updates:`.
            (None, Some(_)) if trimmed.starts_with('-') => {
                let Some(list) = lines.iter_mut().rev().find(|line| {
                    line.indent < indent || (line.indent == indent && line.value.is_empty())
                }) else {
                    return None;
                };
                list.lines.end = offset;
                list.multiline = true;
                comment_start = None;
            }
            (None, _) => return None,
        }
    }
    let mut lines = lines.into_iter().peekable();
    let entries = build_entries(&mut lines, None);
    // A key less indented than the first one belongs to no mapping.
    lines.peek().is_none().then_some(entries)
}

fn build_entries(
    lines: &mut std::iter::Peekable<std::vec::IntoIter<Line>>,
    parent_indent: Option<usize>,
) -> Vec<YamlEntry> {
    let mut entries = Vec::new();
    let mut level = None;
    while let Some(line) = lines.peek() {
        if parent_indent.is_some_and(|parent| line.indent <= parent) {
            break;
        }
        // A key less indented than its siblings but more than its parent
        // belongs to neither; it ends this mapping as YAML would reject it.
        if level.is_some_and(|level| line.indent < level) {
            break;
        }
        let Some(line) = lines.next() else {
            break;
        };
        level.get_or_insert(line.indent);
        let children = build_entries(lines, Some(line.indent));
        let end = children
            .last()
            .map_or(line.lines.end, |child: &YamlEntry| child.lines.end);
        entries.push(YamlEntry {
            key: line.key,
            anchor: line.anchor,
            value: line.value,
            value_range: line.value_range,
            start: line.start,
            lines: line.lines.start..end.max(line.lines.end),
            comment_start: line.comment_start,
            indent: line.indent,
            multiline: line.multiline,
            children,
        });
    }
    entries
}

/// The key, anchor and value of `key: &anchor value` at `start`, with where
/// the value is.
pub(crate) fn key_line(
    line: &str,
    start: usize,
) -> Option<(String, Option<String>, String, Range<usize>)> {
    if line.starts_with('-') {
        return None;
    }
    let (key, after_key) =
        if let Some(quote) = line.chars().next().filter(|c| *c == '"' || *c == '\'') {
            let close = line[1..].find(quote)? + 1;
            (line[1..close].to_string(), close + 1)
        } else {
            let colon = line
                .match_indices(':')
                .map(|(index, _)| index)
                .find(|index| line[index + 1..].is_empty() || line[index + 1..].starts_with(' '))?;
            (line[..colon].trim_end().to_string(), colon)
        };
    let rest = line.get(after_key..)?.strip_prefix(':')?;
    if key.is_empty() {
        return None;
    }
    let rest_start = after_key + 1;
    let without_comment = strip_comment(rest);
    let mut value_start = rest_start + (without_comment.len() - without_comment.trim_start().len());
    let mut value = without_comment.trim();
    let mut anchor = None;
    if let Some(after_ampersand) = value.strip_prefix('&') {
        let name_end = after_ampersand
            .find(char::is_whitespace)
            .unwrap_or(after_ampersand.len());
        anchor = Some(after_ampersand[..name_end].to_string());
        let after_anchor = &after_ampersand[name_end..];
        value_start += 1 + name_end + (after_anchor.len() - after_anchor.trim_start().len());
        value = after_anchor.trim();
    }
    let value_range = start + value_start..start + value_start + value.len();
    Some((key, anchor, value.to_string(), value_range))
}

/// `value` without a ` # comment` after it, minding quotes and ERB.
fn strip_comment(value: &str) -> &str {
    let mut quote = None;
    let mut in_erb = false;
    let mut previous = ' ';
    for (index, character) in value.char_indices() {
        match quote {
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if value[index..].starts_with("<%") => in_erb = true,
            None if in_erb && value[index..].starts_with("%>") => in_erb = false,
            None if !in_erb && (character == '"' || character == '\'') && previous == ' ' => {
                quote = Some(character)
            }
            None if !in_erb && character == '#' && previous.is_whitespace() => {
                return &value[..index];
            }
            None => {}
        }
        previous = character;
    }
    value
}

/// A value as it shows: without the quotes around it.
pub(crate) fn display_value(value: &str) -> String {
    let unquoted = |quote: char| {
        value
            .strip_prefix(quote)
            .and_then(|inner| inner.strip_suffix(quote))
    };
    if let Some(inner) = unquoted('"') {
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else if let Some(inner) = unquoted('\'') {
        inner.replace("''", "'")
    } else {
        value.to_string()
    }
}

/// `value` written as YAML: as typed when YAML reads it back the same, and
/// quoted otherwise, in the quotes of the value it `replaces`, if any.
pub(crate) fn yaml_scalar(value: &str, replaces: Option<&str>) -> String {
    let value = value.trim();
    let was_quoted = replaces.and_then(|replaced| {
        replaced
            .chars()
            .next()
            .filter(|first| (*first == '"' || *first == '\'') && replaced.len() > 1)
    });
    let plain_is_safe = !value.is_empty()
        && !value.starts_with([
            '!', '&', '*', '?', '|', '>', '\'', '"', '%', '@', '`', '#', ',', '[', ']', '{', '}',
            '-', ':',
        ])
        && !value.contains(": ")
        && !value.contains(" #")
        && !value.ends_with(':');
    // ERB runs before the YAML is read, so it stays as it is.
    if value.starts_with("<%") || (plain_is_safe && was_quoted.is_none()) {
        return value.to_string();
    }
    match was_quoted {
        Some('\'') => format!("'{}'", value.replace('\'', "''")),
        _ => format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

pub(crate) fn entry_at<'a>(entries: &'a [YamlEntry], path: &[usize]) -> Option<&'a YamlEntry> {
    let (first, rest) = path.split_first()?;
    let entry = entries.get(*first)?;
    if rest.is_empty() {
        Some(entry)
    } else {
        entry_at(&entry.children, rest)
    }
}

pub(crate) fn entry_with_anchor<'a>(
    entries: &'a [YamlEntry],
    anchor: &str,
) -> Option<&'a YamlEntry> {
    entries.iter().find_map(|entry| {
        if entry.anchor.as_deref() == Some(anchor) {
            Some(entry)
        } else {
            entry_with_anchor(&entry.children, anchor)
        }
    })
}

/// A setting of a mapping: one it sets, or one it takes from the settings
/// it merges in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Setting {
    pub(crate) key: String,
    pub(crate) value: String,
    /// The anchor it comes from, for one the mapping doesn't set itself.
    pub(crate) from: Option<String>,
    multiline: bool,
}

/// The settings `entry` has, its own first and then those it merges in that
/// it doesn't set itself.
pub(crate) fn settings_of(entries: &[YamlEntry], entry: &YamlEntry) -> Vec<Setting> {
    let mut settings = entry
        .own_settings()
        .map(|setting| Setting {
            key: setting.key.clone(),
            value: setting.value.clone(),
            from: None,
            multiline: setting.multiline,
        })
        .collect::<Vec<_>>();
    let mut merged = entry.merged();
    let mut seen = Vec::new();
    while let Some(anchor) = merged {
        if seen.contains(&anchor) {
            break;
        }
        seen.push(anchor);
        let Some(source) = entry_with_anchor(entries, anchor) else {
            break;
        };
        for setting in source.own_settings() {
            if !settings.iter().any(|known| known.key == setting.key) {
                settings.push(Setting {
                    key: setting.key.clone(),
                    value: setting.value.clone(),
                    from: Some(anchor.to_string()),
                    multiline: setting.multiline,
                });
            }
        }
        merged = source.merged();
    }
    settings
}

pub(crate) fn anchors(entries: &[YamlEntry], found: &mut Vec<String>) {
    for entry in entries {
        if let Some(anchor) = &entry.anchor {
            found.push(anchor.clone());
        }
        anchors(&entry.children, found);
    }
}

// Edits

/// The edits that give the mapping `entry` the settings in `changes`, each
/// a key and the value it should have, or empty for none. A value it already
/// has, its own or merged in, is left as written; one it sets itself is
/// replaced, or deleted when emptied; any other is added after its last
/// setting. The edits are in file order and don't touch one another.
fn settings_edits(
    text: &str,
    entries: &[YamlEntry],
    entry: &YamlEntry,
    changes: &[(String, String)],
) -> Vec<(Range<usize>, String)> {
    let current = settings_of(entries, entry);
    let indent = " ".repeat(
        entry
            .children
            .first()
            .map_or(entry.indent + INDENT, |child| child.indent),
    );
    let mut edits = Vec::new();
    let mut added = String::new();
    for (key, value) in changes {
        let value = value.trim();
        let own = entry
            .children
            .iter()
            .find(|child| &child.key == key && !child.is_mapping());
        if own.is_some_and(|own| own.multiline) {
            continue;
        }
        if value.is_empty() {
            if let Some(own) = own {
                edits.push((deletion_range(text, own), String::new()));
            }
            continue;
        }
        let unchanged = current
            .iter()
            .find(|setting| &setting.key == key)
            .is_some_and(|setting| display_value(&setting.value) == value);
        if unchanged {
            continue;
        }
        match own {
            Some(own) => {
                let replaced = text
                    .get(own.value_range.clone())
                    .filter(|replaced| !replaced.is_empty());
                edits.push((own.value_range.clone(), yaml_scalar(value, replaced)));
            }
            None => added.push_str(&format!("{indent}{key}: {}\n", yaml_scalar(value, None))),
        }
    }
    if !added.is_empty() {
        // After the last setting, before any database nested in it.
        let after = entry
            .children
            .iter()
            .rev()
            .find(|child| !child.is_mapping())
            .map_or(entry_header_end(text, entry), |child| child.lines.end);
        if after > 0 && text.as_bytes().get(after - 1) != Some(&b'\n') {
            added.insert(0, '\n');
        }
        edits.push((after..after, added));
    }
    edits.sort_by_key(|(range, _)| range.start);
    // A buffer takes edits that touch as one, so they're joined here, where
    // what each puts in stays in order.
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

/// The end of the line `entry`'s key is on, newline included.
pub(crate) fn entry_header_end(text: &str, entry: &YamlEntry) -> usize {
    text.get(entry.start..)
        .and_then(|rest| rest.find('\n'))
        .map_or(text.len(), |index| entry.start + index + 1)
}

/// The lines of `entry` and the comment right above it, which a deletion
/// takes out.
pub(crate) fn deletion_range(text: &str, entry: &YamlEntry) -> Range<usize> {
    let start = entry.comment_start.min(entry.lines.start);
    let mut end = entry.lines.end;
    // A blank line on both sides would leave two in a row.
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

/// The text that adds the environment `name` at the end of `text`, merging
/// in `merged` and with `database` as its database, when given.
fn environment_code(text: &str, name: &str, merged: Option<&str>, database: &str) -> String {
    let indent = " ".repeat(INDENT);
    let mut code = String::new();
    if !text.is_empty() && !text.ends_with('\n') {
        code.push('\n');
    }
    if !text.trim().is_empty() {
        code.push('\n');
    }
    code.push_str(&format!("{name}:\n"));
    if let Some(merged) = merged {
        code.push_str(&format!("{indent}<<: *{merged}\n"));
    }
    if !database.trim().is_empty() {
        code.push_str(&format!(
            "{indent}database: {}\n",
            yaml_scalar(database, None)
        ));
    }
    if merged.is_none() && database.trim().is_empty() {
        code.push_str(&format!("{indent}adapter: sqlite3\n"));
    }
    code
}

/// The optional columns the table shows.
#[derive(Clone, Copy)]
struct ShownColumns {
    host: bool,
    username: bool,
}

/// A database added to an environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct NewDatabase {
    name: String,
    merged: Option<String>,
    database: String,
    migrations_paths: String,
    replica: bool,
}

impl NewDatabase {
    /// Its lines, its key at `indent`.
    fn code(&self, indent: usize) -> String {
        let key_indent = " ".repeat(indent);
        let setting_indent = " ".repeat(indent + INDENT);
        let mut code = format!("{key_indent}{}:\n", self.name);
        if let Some(merged) = &self.merged {
            code.push_str(&format!("{setting_indent}<<: *{merged}\n"));
        }
        for (key, value) in [
            ("database", self.database.as_str()),
            ("migrations_paths", self.migrations_paths.as_str()),
        ] {
            if !value.trim().is_empty() {
                code.push_str(&format!(
                    "{setting_indent}{key}: {}\n",
                    yaml_scalar(value, None)
                ));
            }
        }
        if self.replica {
            code.push_str(&format!("{setting_indent}replica: true\n"));
        }
        code
    }
}

/// The edit that adds `database` to the environment `environment`. An
/// environment with one database gets its settings moved under `primary:`,
/// as Rails writes an environment with several.
fn add_database_edit(
    text: &str,
    environment: &YamlEntry,
    database: &NewDatabase,
) -> Result<(Range<usize>, String), &'static str> {
    let nested = environment
        .databases()
        .map(|(_, entry)| entry)
        .collect::<Vec<_>>();
    if nested.iter().any(|entry| entry.key == database.name) {
        return Err("The environment has that database already. Edit it instead.");
    }
    let end = environment.lines.end;
    let line_break = if end > 0 && text.as_bytes().get(end - 1) != Some(&b'\n') {
        "\n"
    } else {
        ""
    };
    if let Some(first) = nested.first() {
        return Ok((
            end..end,
            format!("{line_break}{}", database.code(first.indent)),
        ));
    }
    let Some(first_setting) = environment.children.first() else {
        return Ok((
            end..end,
            format!("{line_break}{}", database.code(environment.indent + INDENT)),
        ));
    };
    if database.name == "primary" {
        return Err("The environment's settings are its primary database already.");
    }
    let child_indent = first_setting.indent;
    let body_start = entry_header_end(text, environment).min(end);
    let body = text.get(body_start..end).unwrap_or_default();
    let mut code = format!("{}primary:\n", " ".repeat(child_indent));
    for line in body.split_inclusive('\n') {
        if line.trim().is_empty() {
            code.push_str(line);
        } else {
            code.push_str(&" ".repeat(INDENT));
            code.push_str(line);
        }
    }
    code.push_str(line_break);
    code.push_str(&database.code(child_indent));
    Ok((body_start..end, code))
}

/// Whether `name` can be an environment's or a database's key: letters,
/// digits and underscores.
fn is_key_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_alphanumeric() || character == '_')
}

/// The environments of `entries` a database can be added to: those that
/// aren't only settings for others to merge in.
fn environments(entries: &[YamlEntry]) -> Vec<&YamlEntry> {
    entries
        .iter()
        .filter(|entry| entry.value.is_empty())
        .filter(|entry| !(entry.anchor.is_some() && entry.merged().is_none()))
        .collect()
}

// Opening the editor

pub(crate) struct DatabaseVisualEditor;

impl VisualEditorProvider for DatabaseVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_database_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| DatabaseEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<DatabaseEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

pub(crate) fn is_database_path(path: &str) -> bool {
    path == "config/database.yml" || path.ends_with("/config/database.yml")
}

// Connections

/// A connection the file configures: the shared settings others merge in,
/// an environment's, or one of the databases of an environment with several.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Connection {
    /// Where its mapping is among the file's keys.
    path: Vec<usize>,
    /// The environment it is in, or the shared settings it is.
    environment: String,
    name: String,
    /// Whether it is one of several databases of its environment.
    nested: bool,
    settings: Vec<Setting>,
}

impl Connection {
    fn setting(&self, key: &str) -> Option<&Setting> {
        self.settings.iter().find(|setting| setting.key == key)
    }

    /// The key it sets its connections limit with: `pool` in the files of
    /// Rails before 8.0 and `max_connections` after.
    fn max_connections_key(&self) -> &'static str {
        if self.setting("max_connections").is_none() && self.setting("pool").is_some() {
            "pool"
        } else {
            "max_connections"
        }
    }

    fn title(&self) -> String {
        if self.nested {
            format!("{} {}", self.environment, self.name)
        } else {
            self.environment.clone()
        }
    }
}

fn connections(entries: &[YamlEntry]) -> Vec<Connection> {
    let mut connections = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !entry.value.is_empty() {
            continue;
        }
        let databases = entry.databases().collect::<Vec<_>>();
        if databases.is_empty() {
            let shared = entry.anchor.is_some() && entry.merged().is_none();
            connections.push(Connection {
                path: vec![index],
                environment: entry.key.clone(),
                name: if shared { "shared" } else { "primary" }.to_string(),
                nested: false,
                settings: settings_of(entries, entry),
            });
        }
        for (database_index, database) in databases {
            connections.push(Connection {
                path: vec![index, database_index],
                environment: entry.key.clone(),
                name: database.key.clone(),
                nested: true,
                settings: settings_of(entries, database),
            });
        }
    }
    connections
}

/// What the heading of the environment `entry` notes about it.
pub(crate) fn environment_note(entry: &YamlEntry) -> Option<String> {
    match (&entry.anchor, entry.merged()) {
        (Some(_), None) => Some("Shared settings".to_string()),
        (_, Some(merged)) => Some(format!("Inherits {merged}")),
        (None, None) => None,
    }
}

/// Whether any key of `entries` merges in the settings shared as `anchor`.
pub(crate) fn is_merged(entries: &[YamlEntry], anchor: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.merged() == Some(anchor) || is_merged(&entry.children, anchor))
}

// The view

pub(crate) struct DatabaseEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// The file's keys, or `None` when it holds YAML the editor can't show.
    entries: Option<Vec<YamlEntry>>,
    /// Where the selected connection's mapping is among the file's keys.
    selected: Option<Vec<usize>>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl DatabaseEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            BufferEvent::Edited { .. } | BufferEvent::Reloaded => {
                this.reparse(cx);
            }
            BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                cx.emit(ItemEvent::UpdateTab);
            }
            _ => {}
        });
        let mut this = Self {
            workspace,
            project,
            buffer,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            entries: None,
            selected: None,
            context_menu: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.entries = parse_yaml(&self.buffer.read(cx).text());
        if self.selected_connection().is_none() {
            self.selected = None;
        }
        cx.notify();
    }

    fn connections(&self) -> Vec<Connection> {
        self.entries.as_deref().map(connections).unwrap_or_default()
    }

    fn select(&mut self, path: Option<Vec<usize>>, cx: &mut Context<Self>) {
        self.selected = path;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let connections = self.connections();
        if connections.is_empty() {
            return;
        }
        let current = self.selected.as_ref().and_then(|selected| {
            connections
                .iter()
                .position(|connection| &connection.path == selected)
        });
        let next = match current {
            Some(current) => current
                .saturating_add_signed(offset)
                .min(connections.len().saturating_sub(1)),
            None if offset < 0 => connections.len() - 1,
            None => 0,
        };
        self.selected = connections
            .get(next)
            .map(|connection| connection.path.clone());
        cx.notify();
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn selected_connection(&self) -> Option<Connection> {
        let selected = self.selected.as_ref()?;
        self.connections()
            .into_iter()
            .find(|connection| &connection.path == selected)
    }

    /// A handler that applies the edits `edits` makes of the text, in file
    /// order, unless the file changed while its dialog was open.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        edits: impl Fn(&str, &str) -> Option<Vec<(Range<usize>, String)>> + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        Rc::new(move |value, _, cx| {
            this.update(cx, |this, cx| {
                let buffer = this.buffer.read(cx);
                if buffer.version() != version {
                    this.show_error(
                        "database.yml changed while the dialog was open. Try again.",
                        cx,
                    );
                    return;
                }
                let text = buffer.text();
                if let Some(edits) = edits(&text, &value)
                    && !edits.is_empty()
                {
                    this.buffer.update(cx, |buffer, cx| {
                        buffer.edit(edits, None, cx);
                    });
                }
            })
            .log_err();
        })
    }

    fn open_dialog(
        &self,
        spec: OptionsSpec,
        insert: InsertHandler,
        guide: &'static str,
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
                        guide.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.selected_connection() else {
            return;
        };
        // The connection's own value of `key`, which its field holds.
        let own = |key: &str| {
            connection
                .setting(key)
                .filter(|setting| setting.from.is_none())
                .map(|setting| display_value(&setting.value))
                .unwrap_or_default()
        };
        // The value it takes from the settings it merges in, and where from.
        let inherited = |key: &str| {
            connection
                .setting(key)
                .and_then(|setting| Some((display_value(&setting.value), setting.from.clone()?)))
        };
        let adapter = own("adapter");
        let mut adapters = ADAPTERS
            .iter()
            .map(|adapter| adapter.to_string())
            .collect::<Vec<_>>();
        // An adapter of its own, such as postgis or one read from ERB, is
        // kept, and the server settings stay shown for it.
        let known_adapter = adapter.is_empty() || ADAPTERS.contains(&adapter.as_str());
        // With no adapter of its own, the first choice keeps the one it
        // inherits, if any.
        let inherited_adapter = inherited("adapter");
        let no_adapter = match &inherited_adapter {
            Some((value, from)) => format!("{value}, from {from}"),
            None => NO_ADAPTER.to_string(),
        };
        let inherits_server_adapter = inherited_adapter
            .as_ref()
            .is_some_and(|(value, _)| SERVER_ADAPTERS.contains(&value.as_str()));
        if adapter.is_empty() {
            adapters.insert(0, no_adapter.clone());
        } else if !known_adapter {
            adapters.insert(0, adapter.clone());
        }
        let mut fields = vec![
            OptionField::choice(
                "adapter",
                "Adapter",
                "The database it connects to.",
                adapters,
            )
            .initial(if adapter.is_empty() {
                no_adapter.clone()
            } else {
                adapter
            }),
        ];
        // Each field's key, and the key it sets in the file.
        let mut keys = vec![("adapter", "adapter")];
        let setting_fields = SETTING_FIELDS
            .iter()
            .chain(connection.nested.then_some(&MIGRATIONS_FIELD));
        for setting_field in setting_fields {
            let file_key = if setting_field.key == "max_connections" {
                connection.max_connections_key()
            } else {
                setting_field.key
            };
            // A value over several lines, such as a list, is changed in the
            // code.
            if connection
                .setting(file_key)
                .is_some_and(|setting| setting.multiline)
            {
                continue;
            }
            // A value it inherits shows as the placeholder, and stays
            // inherited while the field is left empty.
            let (placeholder, description) = match inherited(file_key) {
                Some((value, from)) => (
                    SharedString::from(value.clone()),
                    SharedString::from(format!(
                        "{} Leave empty to use {value}, from {from}.",
                        setting_field.description
                    )),
                ),
                None => (
                    SharedString::from(setting_field.placeholder),
                    SharedString::from(setting_field.description),
                ),
            };
            let mut field = OptionField::text(
                setting_field.key,
                setting_field.title,
                description,
                placeholder,
            )
            .initial(own(file_key));
            if setting_field.server && known_adapter {
                let no_adapter = no_adapter.clone();
                field = field.shown_if("adapter", move |choice| {
                    SERVER_ADAPTERS.contains(&choice)
                        || (choice == no_adapter && inherits_server_adapter)
                });
            }
            fields.push(field);
            keys.push((setting_field.key, file_key));
        }
        // A replica is one of several databases of its environment.
        if connection.nested {
            fields.push(OptionField::switch(
                "replica",
                "Replica",
                "A read-only copy of another database, which Rails doesn't migrate.",
                own("replica") == "true",
            ));
            keys.push(("replica", "replica"));
        }
        let numbers = SETTING_FIELDS
            .iter()
            .filter(|setting_field| setting_field.number)
            .map(|setting_field| setting_field.key)
            .collect::<Vec<_>>();
        let spec = OptionsSpec {
            id: "rails-database-connection",
            title: format!("Edit {}", connection.title()).into(),
            description: "ERB such as <%= ENV[\"DB_HOST\"] %> is kept as written.".into(),
            run_label: "Save",
            fields,
            build: Rc::new(move |values| {
                let mut changes = String::new();
                for (field_key, file_key) in &keys {
                    let value = match *field_key {
                        "adapter" => match values.choice("adapter") {
                            adapter if adapter == no_adapter => "",
                            adapter => adapter,
                        },
                        "replica" => {
                            if values.switch("replica") {
                                "true"
                            } else {
                                ""
                            }
                        }
                        _ => values.text(field_key).trim(),
                    };
                    let is_number = value.is_empty()
                        || value.starts_with("<%")
                        || value.chars().all(|character| character.is_ascii_digit());
                    if numbers.contains(field_key) && !is_number {
                        return Err(
                            "Port, Max connections and Timeout take a whole number, or ERB.",
                        );
                    }
                    changes.push_str(&format!("{file_key}={value}\n"));
                }
                Ok(DialogCommand::Insert(changes))
            }),
        };
        let path = connection.path.clone();
        let insert = self.edit_handler(cx, move |text, changes| {
            let changes = changes
                .lines()
                .filter_map(|line| line.split_once('='))
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect::<Vec<_>>();
            let entries = parse_yaml(text)?;
            let entry = entry_at(&entries, &path)?;
            Some(settings_edits(text, &entries, entry, &changes))
        });
        self.open_dialog(spec, insert, DATABASE_GUIDE, window, cx);
    }

    fn add_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entries) = &self.entries else {
            self.show_error(UNREADABLE, cx);
            return;
        };
        let names = entries
            .iter()
            .map(|entry| entry.key.clone())
            .collect::<Vec<_>>();
        let mut merge_choices = Vec::new();
        anchors(entries, &mut merge_choices);
        let default_merge = merge_choices.first().cloned();
        merge_choices.push(NO_MERGE.to_string());
        let mut merge_field = OptionField::choice(
            "merge",
            "Inherits",
            "The shared settings it starts from, such as the adapter.",
            merge_choices,
        );
        if let Some(default_merge) = default_merge {
            merge_field = merge_field.initial(default_merge);
        }
        let spec = OptionsSpec {
            id: "rails-database-add-environment",
            title: "Add Environment".into(),
            description: "An environment such as staging, with the database it uses.".into(),
            run_label: "Add",
            fields: vec![
                OptionField::text("name", "Name", "The environment's name.", "staging"),
                merge_field,
                OptionField::text(
                    "database",
                    "Database",
                    "The database's name, or its file for SQLite.",
                    "storage/staging.sqlite3",
                ),
            ],
            build: Rc::new(move |values| {
                let name = values.text("name").trim();
                if name.is_empty() {
                    return Err("Enter the name.");
                }
                if !is_key_name(name) {
                    return Err("Name takes letters, digits and underscores, such as staging.");
                }
                if names.iter().any(|existing| existing == name) {
                    return Err("The file has that environment already. Edit it instead.");
                }
                Ok(DialogCommand::Insert(format!(
                    "{name}\n{}\n{}",
                    values.choice("merge"),
                    values.text("database")
                )))
            }),
        };
        let insert = self.edit_handler(cx, |text, environment| {
            let mut parts = environment.splitn(3, '\n');
            let name = parts.next()?;
            let merged = parts.next().filter(|merged| *merged != NO_MERGE);
            let database = parts.next().unwrap_or_default();
            Some(vec![(
                text.len()..text.len(),
                environment_code(text, name, merged, database),
            )])
        });
        self.open_dialog(spec, insert, DATABASE_GUIDE, window, cx);
    }

    fn add_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entries) = &self.entries else {
            self.show_error(UNREADABLE, cx);
            return;
        };
        // Each environment, with the databases it has when it has several.
        let existing = environments(entries)
            .into_iter()
            .map(|entry| {
                let databases = entry
                    .databases()
                    .map(|(_, database)| database.key.clone())
                    .collect::<Vec<_>>();
                (entry.key.clone(), databases)
            })
            .collect::<Vec<_>>();
        let environments = existing
            .iter()
            .map(|(environment, _)| environment.clone())
            .collect::<Vec<_>>();
        if environments.is_empty() {
            self.show_error("Add an environment first, with Add Environment.", cx);
            return;
        }
        let selected_environment = self
            .selected_connection()
            .map(|connection| connection.environment)
            .filter(|environment| environments.contains(environment))
            .or_else(|| {
                environments
                    .iter()
                    .find(|environment| *environment == "production")
                    .cloned()
            })
            .or_else(|| environments.first().cloned())
            .unwrap_or_default();
        let mut merge_choices = Vec::new();
        anchors(entries, &mut merge_choices);
        let default_merge = merge_choices.first().cloned();
        merge_choices.push(NO_MERGE.to_string());
        let mut merge_field = OptionField::choice(
            "merge",
            "Inherits",
            "The shared settings it starts from, such as the adapter.",
            merge_choices,
        );
        if let Some(default_merge) = default_merge {
            merge_field = merge_field.initial(default_merge);
        }
        let mut names = DATABASE_NAMES
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>();
        names.push(OTHER_DATABASE.to_string());
        let spec = OptionsSpec {
            id: "rails-database-add-database",
            title: "Add Database".into(),
            description: "Adds a database to an environment, such as the cache or queue database Rails 8 uses in production.".into(),
            run_label: "Add",
            fields: vec![
                OptionField::choice(
                    "environment",
                    "Environment",
                    "The environment that uses it.",
                    environments,
                )
                .initial(selected_environment),
                OptionField::choice(
                    "name",
                    "Database",
                    "What it's for. A primary_replica is a read-only copy of the primary database.",
                    names,
                )
                .initial("cache"),
                OptionField::text(
                    "other_name",
                    "Name",
                    "The name the app connects to it by, such as analytics.",
                    "analytics",
                )
                .shown_when("name", &[OTHER_DATABASE]),
                OptionField::switch(
                    "replica",
                    "Replica",
                    "A read-only copy of another database, which Rails doesn't migrate.",
                    false,
                )
                .shown_when("name", &[OTHER_DATABASE]),
                merge_field,
                OptionField::text(
                    "database",
                    "Database name",
                    "The database's name, or its file for SQLite.",
                    "storage/production_cache.sqlite3",
                ),
                OptionField::text(
                    "migrations_paths",
                    "Migrations path",
                    "Where its migrations are. Leave empty for db/<name>_migrate.",
                    "db/cache_migrate",
                )
                .shown_if("name", |name| !matches!(name, "primary" | "primary_replica")),
            ],
            build: Rc::new(move |values| {
                let name = match values.choice("name") {
                    OTHER_DATABASE => values.text("other_name"),
                    name => name,
                };
                if name.is_empty() {
                    return Err("Enter the name.");
                }
                if !is_key_name(name) {
                    return Err("Name takes letters, digits and underscores, such as analytics.");
                }
                let environment = values.choice("environment");
                if let Some((_, databases)) = existing
                    .iter()
                    .find(|(existing_environment, _)| existing_environment == environment)
                {
                    if databases.iter().any(|database| database == name) {
                        return Err("The environment has that database already. Edit it instead.");
                    }
                    if databases.is_empty() && name == "primary" {
                        return Err("The environment's settings are its primary database already.");
                    }
                }
                if values.text("database").is_empty() {
                    return Err("Enter the database name.");
                }
                let replica = name == "primary_replica" || values.switch("replica");
                let migrations_paths = match values.text("migrations_paths") {
                    "" if name != "primary" && !replica => format!("db/{name}_migrate"),
                    path => path.to_string(),
                };
                Ok(DialogCommand::Insert(
                    [
                        values.choice("environment"),
                        name,
                        values.choice("merge"),
                        values.text("database"),
                        &migrations_paths,
                        if replica { "true" } else { "" },
                    ]
                    .join("\n"),
                ))
            }),
        };
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        let insert: InsertHandler = Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                if this.buffer.read(cx).version() != version {
                    this.show_error(
                        "database.yml changed while the dialog was open. Try again.",
                        cx,
                    );
                    return;
                }
                let text = this.buffer.read(cx).text();
                let parts = built.split('\n').collect::<Vec<_>>();
                let [
                    environment,
                    name,
                    merged,
                    database,
                    migrations_paths,
                    replica,
                ] = parts[..]
                else {
                    return;
                };
                let Some(entries) = parse_yaml(&text) else {
                    return;
                };
                let Some(entry) = entries.iter().find(|entry| entry.key == environment) else {
                    return;
                };
                let new_database = NewDatabase {
                    name: name.to_string(),
                    merged: (merged != NO_MERGE).then(|| merged.to_string()),
                    database: database.to_string(),
                    migrations_paths: migrations_paths.to_string(),
                    replica: replica == "true",
                };
                match add_database_edit(&text, entry, &new_database) {
                    Ok(edit) => this.buffer.update(cx, |buffer, cx| {
                        buffer.edit([edit], None, cx);
                    }),
                    Err(error) => this.show_error(error, cx),
                }
            })
            .log_err();
        });
        self.open_dialog(spec, insert, MULTIPLE_DATABASES_GUIDE, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let Some(entries) = &self.entries else {
            return;
        };
        let Some(entry) = entry_at(entries, &path) else {
            return;
        };
        if let Some(anchor) = &entry.anchor
            && is_merged(entries, anchor)
        {
            let message = format!(
                "Other connections take their settings from `{anchor}`. Delete those first, or change it in the code."
            );
            self.show_error(message, cx);
            return;
        }
        let text = self.buffer.read(cx).text();
        let range = deletion_range(&text, entry);
        self.selected = None;
        self.buffer.update(cx, |buffer, cx| {
            buffer.edit([(range, "")], None, cx);
        });
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let entry = entry_at(self.entries.as_ref()?, self.selected.as_ref()?)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(entry.start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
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
                .action("Edit…", EditConnection.boxed_clone())
                .action("Add Database…", AddDatabase.boxed_clone())
                .separator()
                .action("Show in Code", ShowConnectionInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteConnection.boxed_clone())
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
            .justify_end()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                Button::new("add-database", "Add Database")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text(
                        "Adds a database to an environment, such as a cache or queue database.",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.add_database(window, cx))),
            )
            .child(
                Button::new("add-environment", "Add Environment")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text("Adds an environment, such as staging."))
                    .on_click(cx.listener(|this, _, window, cx| this.add_environment(window, cx))),
            )
    }

    /// A row of the columns: all but Database at fixed widths, and Database
    /// as wide as what's left. Host and Username show only when some
    /// connection sets them, as SQLite ones don't.
    fn columns(
        columns: ShownColumns,
        [name, adapter, host, username, max_connections, database]: [AnyElement; 6],
    ) -> Div {
        let cell = |cell: AnyElement, width: Option<Pixels>| {
            let wrapper = div().min_w_0().overflow_x_hidden().px_2().child(cell);
            match width {
                Some(width) => wrapper.w(width).flex_none(),
                None => wrapper.flex_1(),
            }
        };
        h_flex()
            .w_full()
            .child(cell(name, Some(CONNECTION_WIDTH)))
            .child(cell(adapter, Some(ADAPTER_WIDTH)))
            .when(columns.host, |row| row.child(cell(host, Some(HOST_WIDTH))))
            .when(columns.username, |row| {
                row.child(cell(username, Some(USERNAME_WIDTH)))
            })
            .child(cell(max_connections, Some(MAX_CONNECTIONS_WIDTH)))
            .child(cell(database, None))
    }

    fn render_header(&self, columns: ShownColumns) -> AnyElement {
        let heading = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        Self::columns(
            columns,
            [
                heading("Connection"),
                heading("Adapter"),
                heading("Host"),
                heading("Username"),
                heading("Max connections"),
                heading("Database"),
            ],
        )
        .py_0p5()
        .into_any_element()
    }

    fn render_environment(&self, entry: &YamlEntry) -> AnyElement {
        h_flex()
            .flex_none()
            .gap_2()
            .px_2()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(entry.key.clone())
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .when_some(environment_note(entry), |row, note| {
                row.child(Label::new(note).size(LabelSize::Small).color(Color::Muted))
            })
            .into_any_element()
    }

    fn render_connection(
        &self,
        connection: &Connection,
        columns: ShownColumns,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected.as_ref() == Some(&connection.path);
        // A value it takes from the settings it merges in shows muted.
        let cell = |key: &str, cx: &App| {
            let (text, color) = match connection.setting(key) {
                Some(setting) if setting.multiline => ("…".to_string(), Color::Muted),
                Some(setting) if setting.from.is_some() => {
                    (display_value(&setting.value), Color::Muted)
                }
                Some(setting) => (display_value(&setting.value), Color::Default),
                None => (String::new(), Color::Muted),
            };
            Label::new(text)
                .size(LabelSize::Small)
                .color(color)
                .buffer_font(cx)
                .truncate()
                .into_any_element()
        };
        let name = Label::new(connection.name.clone())
            .size(LabelSize::Small)
            .color(Color::Accent)
            .buffer_font(cx)
            .truncate()
            .into_any_element();
        let path = connection.path.clone();
        // A connection given by a URL shows it in place of its database.
        let database =
            if connection.setting("database").is_none() && connection.setting("url").is_some() {
                cell("url", cx)
            } else {
                cell("database", cx)
            };
        Self::columns(
            columns,
            [
                name,
                cell("adapter", cx),
                cell("host", cx),
                cell("username", cx),
                cell(connection.max_connections_key(), cx),
                database,
            ],
        )
        .id(SharedString::from(format!(
            "connection-{:?}",
            connection.path
        )))
        .flex_none()
        .py_0p5()
        .when(selected, |row| row.bg(colors.element_selected))
        .when(!selected, |row| {
            row.hover(|style| style.bg(colors.ghost_element_hover))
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
}

impl EventEmitter<ItemEvent> for DatabaseEditor {}

impl Focusable for DatabaseEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for DatabaseEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        "database.yml".into()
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

impl Render for DatabaseEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let connections = self.connections();
        let columns = ShownColumns {
            host: connections
                .iter()
                .any(|connection| connection.setting("host").is_some()),
            username: connections
                .iter()
                .any(|connection| connection.setting("username").is_some()),
        };
        let message: Option<SharedString> = match &self.entries {
            None => Some(UNREADABLE.into()),
            Some(_) if connections.is_empty() => {
                Some("No environments yet. Use Add Environment to add one.".into())
            }
            Some(_) => None,
        };
        let mut rows = Vec::new();
        let mut environment = None;
        for connection in &connections {
            let Some(&index) = connection.path.first() else {
                continue;
            };
            if environment != Some(index) {
                environment = Some(index);
                if let Some(entry) = self.entries.as_ref().and_then(|entries| entries.get(index)) {
                    rows.push(self.render_environment(entry));
                }
            }
            rows.push(self.render_connection(connection, columns, cx));
        }
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsDatabaseEditor")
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
                cx.listener(|this, _: &EditConnection, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &AddDatabase, window, cx| this.add_database(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DeleteConnection, _, cx| this.delete_selected(cx)))
            .on_action(cx.listener(|this, _: &ShowConnectionInCode, window, cx| {
                this.show_in_code(window, cx)
            }))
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
            .child(self.render_toolbar(cx))
            .when(!connections.is_empty(), |this| {
                this.child(
                    div()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(self.render_header(columns)),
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
                            .id("database-connections")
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

    const RAILS_DATABASE: &str = r#"# SQLite. Versions 3.8.0 and up are supported.
#
default: &default
  adapter: sqlite3
  max_connections: <%= ENV.fetch("RAILS_MAX_THREADS") { 5 } %>
  timeout: 5000

development:
  <<: *default
  database: storage/development.sqlite3

# Warning: The database defined as "test" will be erased.
test:
  <<: *default
  database: storage/test.sqlite3

production:
  primary:
    <<: *default
    database: storage/production.sqlite3
  cache:
    <<: *default
    database: storage/production_cache.sqlite3
    migrations_paths: db/cache_migrate
"#;

    fn entries() -> Vec<YamlEntry> {
        parse_yaml(RAILS_DATABASE).expect("the file parses")
    }

    #[test]
    fn test_add_database() {
        let entries = entries();
        let queue = NewDatabase {
            name: "queue".to_string(),
            merged: Some("default".to_string()),
            database: "storage/production_queue.sqlite3".to_string(),
            migrations_paths: "db/queue_migrate".to_string(),
            replica: false,
        };
        let edited = apply(
            RAILS_DATABASE,
            vec![add_database_edit(RAILS_DATABASE, &entries[3], &queue).expect("adds")],
        );
        assert!(edited.ends_with(
            "    migrations_paths: db/cache_migrate\n  queue:\n    <<: *default\n    database: storage/production_queue.sqlite3\n    migrations_paths: db/queue_migrate\n"
        ));
        assert!(
            add_database_edit(
                RAILS_DATABASE,
                &entries[3],
                &NewDatabase {
                    name: "cache".to_string(),
                    ..queue
                }
            )
            .is_err()
        );

        // An environment with one database gets its settings moved under
        // primary.
        let replica = NewDatabase {
            name: "primary_replica".to_string(),
            merged: Some("default".to_string()),
            database: "storage/development.sqlite3".to_string(),
            migrations_paths: String::new(),
            replica: true,
        };
        let edited = apply(
            RAILS_DATABASE,
            vec![add_database_edit(RAILS_DATABASE, &entries[1], &replica).expect("adds")],
        );
        assert!(edited.contains(
            "development:\n  primary:\n    <<: *default\n    database: storage/development.sqlite3\n  primary_replica:\n    <<: *default\n    database: storage/development.sqlite3\n    replica: true\n\n# Warning"
        ));
        let edited_entries = parse_yaml(&edited).expect("the file parses");
        assert_eq!(
            edited_entries[1]
                .databases()
                .map(|(_, database)| database.key.as_str())
                .collect::<Vec<_>>(),
            ["primary", "primary_replica"]
        );
        assert!(
            environments(&entries)
                .iter()
                .all(|entry| entry.key != "default")
        );
    }

    #[test]
    fn test_parse_environments_and_databases() {
        let entries = entries();
        let names = entries
            .iter()
            .map(|entry| entry.key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["default", "development", "test", "production"]);
        assert_eq!(entries[0].anchor.as_deref(), Some("default"));
        assert_eq!(entries[1].merged(), Some("default"));
        let production = &entries[3];
        let databases = production
            .databases()
            .map(|(_, database)| database.key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(databases, ["primary", "cache"]);
        assert_eq!(
            entries[0].children[1].value,
            r#"<%= ENV.fetch("RAILS_MAX_THREADS") { 5 } %>"#
        );
        let timeout = &entries[0].children[2];
        assert_eq!(&RAILS_DATABASE[timeout.value_range.clone()], "5000");
    }

    #[test]
    fn test_settings_merge_in_anchor() {
        let entries = entries();
        let settings = settings_of(&entries, &entries[1]);
        let summary = settings
            .iter()
            .map(|setting| (setting.key.as_str(), setting.from.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                ("database", None),
                ("adapter", Some("default")),
                ("max_connections", Some("default")),
                ("timeout", Some("default")),
            ]
        );
    }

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

    fn changes(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn test_connections_one_row_each() {
        let entries = entries();
        let summary = connections(&entries)
            .into_iter()
            .map(|connection| (connection.environment, connection.name, connection.nested))
            .collect::<Vec<_>>();
        let expected = [
            ("default", "shared", false),
            ("development", "primary", false),
            ("test", "primary", false),
            ("production", "primary", true),
            ("production", "cache", true),
        ]
        .map(|(environment, name, nested)| (environment.to_string(), name.to_string(), nested));
        assert_eq!(summary, expected);
        let cache = &connections(&entries)[4];
        assert_eq!(cache.title(), "production cache");
        assert_eq!(
            cache
                .setting("adapter")
                .and_then(|setting| setting.from.as_deref()),
            Some("default")
        );
        assert_eq!(cache.max_connections_key(), "max_connections");
        let old = parse_yaml("development:\n  pool: 5\n").expect("parses");
        assert_eq!(connections(&old)[0].max_connections_key(), "pool");
    }

    #[test]
    fn test_settings_edits_change_only_what_changed() {
        let entries = entries();
        let development = &entries[1];
        // Values as they are, its own or merged in, make no edit.
        let unchanged = changes(&[
            ("adapter", "sqlite3"),
            ("database", "storage/development.sqlite3"),
            ("timeout", "5000"),
            ("host", ""),
        ]);
        assert!(settings_edits(RAILS_DATABASE, &entries, development, &unchanged).is_empty());
        // Its own value is replaced, and one merged in is set after its last
        // setting.
        let edited = apply(
            RAILS_DATABASE,
            settings_edits(
                RAILS_DATABASE,
                &entries,
                development,
                &changes(&[("database", "storage/dev.db"), ("timeout", "10000")]),
            ),
        );
        assert!(edited.contains(
            "development:\n  <<: *default\n  database: storage/dev.db\n  timeout: 10000\n\n# Warning"
        ));
        assert!(edited.contains("<%= ENV.fetch(\"RAILS_MAX_THREADS\") { 5 } %>"));
        // Emptied, its own value is deleted.
        let edited = apply(
            RAILS_DATABASE,
            settings_edits(
                RAILS_DATABASE,
                &entries,
                development,
                &changes(&[("database", "")]),
            ),
        );
        assert!(edited.contains("development:\n  <<: *default\n\n# Warning"));
    }

    #[test]
    fn test_settings_edits_of_a_nested_database() {
        let entries = entries();
        let cache = &entries[3].children[1];
        let edited = apply(
            RAILS_DATABASE,
            settings_edits(
                RAILS_DATABASE,
                &entries,
                cache,
                &changes(&[
                    ("adapter", "postgresql"),
                    ("database", "app_cache"),
                    ("host", "<%= ENV[\"DB_HOST\"] %>"),
                    ("migrations_paths", ""),
                ]),
            ),
        );
        assert!(edited.ends_with(
            "  cache:\n    <<: *default\n    database: app_cache\n    adapter: postgresql\n    host: <%= ENV[\"DB_HOST\"] %>\n"
        ));
        assert!(parse_yaml(&edited).is_some());
    }

    #[test]
    fn test_delete_takes_the_comment_above() {
        let entries = entries();
        let range = deletion_range(RAILS_DATABASE, &entries[2]);
        let mut edited = RAILS_DATABASE.to_string();
        edited.replace_range(range, "");
        assert!(!edited.contains("Warning"));
        assert!(!edited.contains("test:"));
        assert!(edited.contains("development.sqlite3\n\nproduction:"));
    }

    #[test]
    fn test_yaml_scalar() {
        assert_eq!(yaml_scalar("storage/a.sqlite3", None), "storage/a.sqlite3");
        assert_eq!(yaml_scalar("<%= ENV['X'] %>", None), "<%= ENV['X'] %>");
        assert_eq!(yaml_scalar("a: b", None), "\"a: b\"");
        assert_eq!(yaml_scalar("*not_alias", None), "\"*not_alias\"");
        assert_eq!(yaml_scalar("secret", Some("'old'")), "'secret'");
        assert_eq!(yaml_scalar("", None), "\"\"");
        assert_eq!(display_value("\"a \\\"b\\\"\""), "a \"b\"");
    }

    #[test]
    fn test_add_environment() {
        let code = environment_code(
            RAILS_DATABASE,
            "staging",
            Some("default"),
            "storage/staging.sqlite3",
        );
        assert_eq!(
            code,
            "\nstaging:\n  <<: *default\n  database: storage/staging.sqlite3\n"
        );
        let mut edited = RAILS_DATABASE.to_string();
        edited.push_str(&code);
        let entries = parse_yaml(&edited).expect("still parses");
        assert_eq!(
            entries.last().map(|entry| entry.key.as_str()),
            Some("staging")
        );
    }

    #[test]
    fn test_lists_are_shown_not_parsed() {
        let text = "development:\n  migrations_paths:\n    - db/a\n    - db/b\n  database: x\n";
        let entries = parse_yaml(text).expect("parses");
        let paths = &entries[0].children[0];
        assert!(paths.multiline);
        assert_eq!(entries[0].children[1].key, "database");
        assert!(parse_yaml("- a\n- b\n").is_none());
    }
}
