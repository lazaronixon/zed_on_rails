//! A tab that edits a routes file, such as `config/routes.rb`, as a tree of
//! its routes with the URLs they answer, where routes are added and edited in
//! dialogs, moved and deleted. The tree comes from the syntax tree Ruby LSP
//! parses with Prism, so it follows Ruby exactly rather than guessing from
//! the file's lines, and every change is an edit of the file.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Entity, EntityId, EventEmitter,
    FocusHandle, Focusable, Font, KeyContext, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred,
};
use visual_editor::VisualEditorProvider;

actions!(
    routes_editor,
    [
        /// Opens the dialog that edits the selected route.
        EditRoute,
        /// Opens the dialog that adds a route inside the selected one, or
        /// after it.
        AddRoute,
        /// Moves the selected route above the one before it.
        MoveRouteUp,
        /// Moves the selected route below the one after it.
        MoveRouteDown,
        /// Deletes the selected route.
        DeleteRoute,
        /// Shows the code, with the cursor on the selected route.
        ShowRouteInCode,
    ]
);
use language::{Buffer, BufferEvent, HighlightedText, Point};
use lsp::LanguageServer;
use project::{Project, lsp_store::OpenLspBufferHandle};
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::{
    declarations,
    options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionValues, OptionsSpec},
    project_facts::Source,
    validation_dialog::ruby_string,
};

const SYNTAX_TREE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to wait for typing to pause before asking Ruby LSP again.
const REFRESH_DEBOUNCE: Duration = Duration::from_millis(150);
const SERVER_RETRY_DELAY: Duration = Duration::from_secs(2);
/// How many times to look for Ruby LSP, which takes a while to start in a
/// large project, before saying it isn't running.
const SERVER_RETRIES: usize = 60;
/// How long to wait for Ruby LSP to receive an edit it answered too early for.
const STALE_RETRY_DELAY: Duration = Duration::from_millis(300);
const STALE_RETRIES: usize = 10;
const INDENT: &str = "  ";

/// Ruby LSP's request for the Prism syntax tree of a document, as text.
struct ShowSyntaxTree;

impl lsp::request::Request for ShowSyntaxTree {
    type Params = serde_json::Value;
    type Result = Option<serde_json::Value>;
    const METHOD: &'static str = "rubyLsp/textDocument/showSyntaxTree";
}

// The syntax tree

/// A node of the syntax tree Ruby LSP prints, such as a `CallNode`.
#[derive(Debug, Default)]
struct SyntaxNode {
    kind: String,
    range: Option<Range<usize>>,
    fields: Vec<SyntaxField>,
}

/// A field of a syntax node, such as `name: :resources`, with the nodes it
/// holds, such as a call's `block:`.
#[derive(Debug, Default)]
struct SyntaxField {
    name: String,
    value: String,
    children: Vec<SyntaxNode>,
}

impl SyntaxNode {
    fn field(&self, name: &str) -> Option<&SyntaxField> {
        self.fields.iter().find(|field| field.name == name)
    }

    fn child(&self, name: &str) -> Option<&SyntaxNode> {
        self.field(name)?.children.first()
    }

    fn children(&self, name: &str) -> &[SyntaxNode] {
        self.field(name)
            .map_or(&[], |field| field.children.as_slice())
    }

    /// The statements of a `StatementsNode`.
    fn statements(&self) -> &[SyntaxNode] {
        if self.kind != "StatementsNode" {
            return &[];
        }
        self.children("body")
    }

    /// The name of a `CallNode`, such as `resources`.
    fn call_name(&self) -> Option<&str> {
        if self.kind != "CallNode" {
            return None;
        }
        self.field("name")?.value.strip_prefix(':')
    }

    /// The bytes of a location field, such as a call's `message_loc`.
    fn location(&self, name: &str, line_starts: &[usize]) -> Option<Range<usize>> {
        let location = self.field(name)?.value.split(" = ").next()?;
        parse_location(location, line_starts)
    }
}

/// Byte offsets of the start of each line of `text`.
fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(index, _)| index + 1))
        .collect()
}

/// The byte range a Prism location such as `(3,2)-(3,58)` covers in the text
/// whose lines start at `line_starts`. Prism counts lines from 1 and columns
/// in bytes.
fn parse_location(location: &str, line_starts: &[usize]) -> Option<Range<usize>> {
    let (start, end) = location.split_once('-')?;
    let offset = |position: &str| -> Option<usize> {
        let position = position.trim().strip_prefix('(')?.strip_suffix(')')?;
        let (line, column) = position.split_once(',')?;
        let line = line.trim().parse::<usize>().ok()?;
        let column = column.trim().parse::<usize>().ok()?;
        Some(line_starts.get(line.checked_sub(1)?)? + column)
    };
    Some(offset(start)?..offset(end)?)
}

/// Reads the tree that Prism's pretty printer writes, as Ruby LSP returns it,
/// such as:
///
/// ```text
/// @ ProgramNode (location: (1,0)-(16,3))
/// ├── locals: []
/// └── statements:
///     @ StatementsNode (location: (1,0)-(16,3))
///     └── body: (length: 1)
///         └── @ CallNode (location: (1,0)-(16,3))
/// ```
///
/// A field sits four columns right of its node's `@`. The node a field holds
/// sits in the field's column, and the nodes of a list four columns right of
/// it, so the open node a line belongs to is the innermost one at least four
/// columns left of it.
///
/// Returns `None` when a location's text, which Prism prints after it as in
/// `message_loc: (2,2)-(2,11) = "resources"`, isn't what `text` holds there:
/// the tree is then of an older version of the text.
fn parse_syntax_tree(ast: &str, text: &str, line_starts: &[usize]) -> Option<SyntaxNode> {
    // Each open node, with the column of its `@`.
    let mut stack: Vec<(usize, SyntaxNode)> = Vec::new();
    let mut root = None;

    fn close_until(
        stack: &mut Vec<(usize, SyntaxNode)>,
        root: &mut Option<SyntaxNode>,
        keep: impl Fn(usize) -> bool,
    ) {
        while let Some((column, _)) = stack.last() {
            if keep(*column) {
                break;
            }
            let Some((_, node)) = stack.pop() else {
                break;
            };
            match stack
                .last_mut()
                .and_then(|(_, parent)| parent.fields.last_mut())
            {
                Some(field) => field.children.push(node),
                None => *root = Some(node),
            }
        }
    }

    for line in ast.lines() {
        let mut column = 0;
        let mut content = "";
        for (index, character) in line.char_indices() {
            if matches!(character, '│' | '├' | '└' | '─' | ' ') {
                column += 1;
            } else {
                content = &line[index..];
                break;
            }
        }
        if content.is_empty() {
            continue;
        }
        close_until(&mut stack, &mut root, |open| open + 4 <= column);
        if let Some(node) = content.strip_prefix("@ ") {
            let kind = node
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string();
            let range = node
                .split_once("(location: ")
                .and_then(|(_, location)| location.strip_suffix(')'))
                .and_then(|location| parse_location(location, line_starts));
            stack.push((
                column,
                SyntaxNode {
                    kind,
                    range,
                    fields: Vec::new(),
                },
            ));
        } else {
            let (name, value) = match content.split_once(':') {
                Some((name, value)) => (name, value.trim()),
                None => (content, ""),
            };
            if let Some((location, source)) = value.split_once(" = ")
                && let Some(range) = parse_location(location, line_starts)
                && let Some(source) = ruby_string_literal(source)
                && text.get(range) != Some(source.as_str())
            {
                return None;
            }
            if let Some((_, node)) = stack.last_mut() {
                node.fields.push(SyntaxField {
                    name: name.to_string(),
                    value: value.to_string(),
                    children: Vec::new(),
                });
            }
        }
    }
    close_until(&mut stack, &mut root, |_| false);
    root
}

/// The string a double-quoted Ruby literal, as `String#inspect` writes it,
/// stands for, or `None` when it uses an escape this doesn't read.
fn ruby_string_literal(literal: &str) -> Option<String> {
    let inner = literal.strip_prefix('"')?.strip_suffix('"')?;
    let mut result = String::with_capacity(inner.len());
    let mut characters = inner.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            result.push(character);
            continue;
        }
        match characters.next()? {
            'n' => result.push('\n'),
            't' => result.push('\t'),
            'r' => result.push('\r'),
            'e' => result.push('\u{1b}'),
            escaped @ ('"' | '\\' | '#') => result.push(escaped),
            _ => return None,
        }
    }
    Some(result)
}

// The routes

/// How a value of a route's arguments is written, which decides how the
/// inspector shows it and writes it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueKind {
    /// `:posts`, shown as `posts`.
    Symbol,
    /// `"posts#index"`, shown as `posts#index`.
    String,
    /// `true` or `false`.
    Boolean,
    /// `%i[index show]` or `[:index, :show]`, shown as `index, show`.
    SymbolList,
    /// Several symbols as arguments of their own, as in `resources :posts,
    /// :comments`, shown as `posts, comments`.
    Symbols,
    /// Any other Ruby, shown and written as it is.
    Ruby,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ArgumentValue {
    range: Range<usize>,
    kind: ValueKind,
}

/// A `key: value` option of a route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteOption {
    key: String,
    /// The whole `key: value`.
    range: Range<usize>,
    value: ArgumentValue,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RouteArguments {
    /// Where an added option goes: the end of the last argument, or of the
    /// method's name when there is none.
    end: usize,
    has_arguments: bool,
    positional: Vec<ArgumentValue>,
    /// The two sides of `"path" => "controller#action"` or `App => "/path"`.
    rocket: Option<(ArgumentValue, ArgumentValue)>,
    options: Vec<RouteOption>,
}

/// One statement of a routes file, such as `resources :posts`, with the
/// statements of its block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteEntry {
    /// The method it calls, such as `resources`, or the keyword it starts
    /// with, such as `if`.
    pub(crate) keyword: String,
    keyword_range: Range<usize>,
    /// The statement's text up to its block, on one line.
    pub(crate) header: String,
    /// Where the statement's text up to its block is, which an edit of the
    /// route replaces.
    header_range: Range<usize>,
    /// The whole statement, its block included.
    pub(crate) range: Range<usize>,
    arguments: RouteArguments,
    /// Where routes added inside its block go: the start of the line its
    /// block closes on. `None` without a block, or with one on a single line.
    pub(crate) block_end_line: Option<usize>,
    pub(crate) children: Vec<RouteEntry>,
}

impl RouteEntry {
    fn has_block(&self) -> bool {
        self.block_end_line.is_some()
    }

    /// Whether it is the `else` or `elsif` of the entry it is in, which can
    /// only change with it.
    fn is_branch(&self) -> bool {
        is_branch(&self.keyword)
    }
}

fn is_branch(keyword: &str) -> bool {
    matches!(keyword, "else" | "elsif")
}

/// A routes file as Ruby LSP last parsed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoutesFile {
    /// The `routes.draw` block's closing line, where routes added at the top
    /// level go, and the indentation of that block. `None` in a file drawn
    /// into the routes with `draw(:name)`, which has no block of its own.
    pub(crate) draw_block: Option<(usize, String)>,
    pub(crate) entries: Vec<RouteEntry>,
    /// The URLs of each entry, by its path in the tree.
    urls: HashMap<Vec<usize>, EntryUrls>,
}

/// The routes in `text`, from the syntax tree Ruby LSP printed for it, or
/// `None` when the tree doesn't fit the text, because Ruby LSP parsed an
/// older version of it.
pub(crate) fn routes_from_syntax_tree(ast: &str, text: &str) -> Option<RoutesFile> {
    let starts = line_starts(text);
    let program = parse_syntax_tree(ast, text, &starts)?;
    if program.kind != "ProgramNode" || program.range.as_ref()?.end > text.len() {
        return None;
    }
    let statements = program.child("statements")?.statements();
    let draw = statements.iter().find(|statement| {
        statement.call_name() == Some("draw") && statement.child("block").is_some()
    });
    let (body, draw_block) = match draw {
        Some(draw) => {
            let block = draw.child("block").filter(|block| closes(block, text))?;
            let body = block
                .child("body")
                .map_or(&[][..], |body| body.statements());
            let end_line = block_end_line(block, text, &starts)?;
            let indent = format!(
                "{}{INDENT}",
                indentation(text, &starts, draw.range.as_ref()?.start)
            );
            (body, Some((end_line, indent)))
        }
        None => (statements, None),
    };
    let entries = body
        .iter()
        .map(|statement| route_entry(statement, text, &starts))
        .collect::<Option<Vec<_>>>()?;
    let mut urls = HashMap::default();
    collect_urls(&entries, &[], &UrlScope::default(), text, &mut urls);
    Some(RoutesFile {
        draw_block,
        entries,
        urls,
    })
}

fn route_entry(node: &SyntaxNode, text: &str, starts: &[usize]) -> Option<RouteEntry> {
    let range = node.range.clone()?;
    let statement = text.get(range.clone())?;
    let statements = node
        .child("statements")
        .map_or(&[][..], |statements| statements.statements());
    // A statement with an `if` or `unless` after it, such as `mount Engine,
    // at: "/path" if Rails.env.development?`, is that statement, which only
    // takes the condition along when it is moved or deleted.
    if matches!(node.kind.as_str(), "IfNode" | "UnlessNode")
        && let [inner] = statements
        && inner
            .range
            .as_ref()
            .is_some_and(|inner| inner.start == range.start)
    {
        let mut entry = route_entry(inner, text, starts)?;
        let condition = one_line(text.get(entry.range.end..range.end)?);
        entry.header = format!("{} {condition}", entry.header);
        entry.range = range;
        return Some(entry);
    }
    // The `elsif` or `else` of an `if`, `unless` or `case`, which shows as a
    // block of its own inside it.
    let branch = node
        .child("subsequent")
        .or_else(|| node.child("consequent"))
        .or_else(|| node.child("else_clause"));
    let (keyword, block, body) = match node.call_name() {
        Some(name) => {
            let block = node
                .child("block")
                .filter(|block| block.kind == "BlockNode");
            let body = block
                .and_then(|block| block.child("body"))
                .map_or(&[][..], |body| body.statements());
            (name.to_string(), block, body)
        }
        None => {
            let keyword = statement
                .split(|character: char| !character.is_alphanumeric() && character != '_')
                .next()
                .unwrap_or_default()
                .to_string();
            (keyword, None, statements)
        }
    };
    // A call that doesn't start with its own name is a call on a receiver,
    // which Ruby LSP couldn't have printed for this text.
    if node.call_name().is_some()
        && node.child("receiver").is_none()
        && !statement.starts_with(&keyword)
    {
        return None;
    }
    if !ends_at_token_boundary(text, range.end) || block.is_some_and(|block| !closes(block, text)) {
        return None;
    }
    let keyword_range = node
        .location("message_loc", starts)
        .filter(|message| text.get(message.clone()) == Some(keyword.as_str()))
        .unwrap_or(range.start..range.start + keyword.len());
    let header_end = match (block, node.call_name()) {
        (Some(block), _) => block.range.as_ref()?.start,
        // `if`, `unless` and the like keep their body on the lines below the
        // first, so the first line is what they are.
        (None, None) => range.start + statement.find('\n').unwrap_or(statement.len()),
        (None, Some(_)) => range.end,
    };
    let header_range =
        range.start..range.start + text.get(range.start..header_end)?.trim_end().len();
    let block_end_line = match (block, branch) {
        (Some(block), _) => block_end_line(block, text, starts),
        // Routes added to an `if` with an `else` go before the `else`.
        (None, Some(branch)) => {
            let branch_start = branch.range.as_ref()?.start;
            let line = line_start(starts, branch_start);
            let only_whitespace_before = text
                .get(line..branch_start)
                .is_some_and(|before| before.trim().is_empty());
            (line > header_range.end && only_whitespace_before).then_some(line)
        }
        (None, None) if !body.is_empty() || is_branch(&keyword) => {
            let end_line = line_start(starts, range.end.saturating_sub(1));
            (end_line > header_range.end).then_some(end_line)
        }
        (None, None) => None,
    };
    let arguments = match node.call_name() {
        Some(_) => route_arguments(node, keyword_range.end, text)?,
        None => RouteArguments {
            end: keyword_range.end,
            ..RouteArguments::default()
        },
    };
    let children = body
        .iter()
        .chain(branch)
        .map(|statement| route_entry(statement, text, starts))
        .collect::<Option<Vec<_>>>()?;
    Some(RouteEntry {
        keyword,
        keyword_range,
        header: one_line(text.get(header_range.clone())?),
        header_range,
        range,
        arguments,
        block_end_line,
        children,
    })
}

fn route_arguments(call: &SyntaxNode, keyword_end: usize, text: &str) -> Option<RouteArguments> {
    let Some(arguments) = call
        .child("arguments")
        .filter(|arguments| arguments.kind == "ArgumentsNode")
    else {
        return Some(RouteArguments {
            end: keyword_end,
            ..RouteArguments::default()
        });
    };
    let mut result = RouteArguments {
        end: arguments.range.as_ref()?.end,
        has_arguments: true,
        ..RouteArguments::default()
    };
    for argument in arguments.children("arguments") {
        if !matches!(argument.kind.as_str(), "KeywordHashNode" | "HashNode") {
            result.positional.push(argument_value(argument, text)?);
            continue;
        }
        for element in argument.children("elements") {
            let (Some(key), Some(value)) = (element.child("key"), element.child("value")) else {
                continue;
            };
            let value = argument_value(value, text)?;
            let key_text = text.get(key.range.clone()?)?;
            if key.kind == "SymbolNode" {
                result.options.push(RouteOption {
                    key: key_text.trim_matches(':').trim_matches('"').to_string(),
                    range: element.range.clone()?,
                    value,
                });
            } else if result.rocket.is_none() {
                result.rocket = Some((argument_value(key, text)?, value));
            }
        }
    }
    Some(result)
}

fn argument_value(node: &SyntaxNode, text: &str) -> Option<ArgumentValue> {
    let range = node.range.clone()?;
    let source = text.get(range.clone())?;
    let kind = match node.kind.as_str() {
        "SymbolNode" if source.starts_with(':') => ValueKind::Symbol,
        "StringNode" if source.starts_with(['"', '\'']) => ValueKind::String,
        "TrueNode" | "FalseNode" => ValueKind::Boolean,
        "ArrayNode"
            if node
                .children("elements")
                .iter()
                .all(|element| element.kind == "SymbolNode") =>
        {
            ValueKind::SymbolList
        }
        _ => ValueKind::Ruby,
    };
    Some(ArgumentValue { range, kind })
}

/// Whether a statement Ruby LSP says ends at `end` does, rather than in the
/// middle of a word, as it would in a tree of an older version of the text.
fn ends_at_token_boundary(text: &str, end: usize) -> bool {
    text.get(end..).is_some_and(|rest| {
        rest.chars()
            .next()
            .is_none_or(|next| !next.is_alphanumeric() && next != '_')
    })
}

/// Whether a block's text ends with the `end` or `}` that closes it.
fn closes(block: &SyntaxNode, text: &str) -> bool {
    block
        .range
        .clone()
        .and_then(|range| text.get(range))
        .is_some_and(|block| block.ends_with("end") || block.ends_with('}'))
}

/// The start of the line a block's closing `end` or `}` is on, when it is
/// on a line of its own after the block's opening.
fn block_end_line(block: &SyntaxNode, text: &str, starts: &[usize]) -> Option<usize> {
    let range = block.range.clone()?;
    let closing = block
        .location("closing_loc", starts)
        .unwrap_or(range.end.saturating_sub(3)..range.end);
    let line = line_start(starts, closing.start);
    let only_whitespace_before = text
        .get(line..closing.start)
        .is_some_and(|before| before.trim().is_empty());
    (line > range.start && only_whitespace_before).then_some(line)
}

fn line_start(starts: &[usize], offset: usize) -> usize {
    let line = starts.partition_point(|start| *start <= offset);
    starts.get(line.saturating_sub(1)).copied().unwrap_or(0)
}

fn line_end(text: &str, offset: usize) -> usize {
    text.get(offset..)
        .and_then(|rest| rest.find('\n'))
        .map_or(text.len(), |index| offset + index)
}

/// The whitespace that starts the line `offset` is on.
fn indentation<'text>(text: &'text str, starts: &[usize], offset: usize) -> &'text str {
    let start = line_start(starts, offset);
    let line = &text[start..line_end(text, start)];
    &line[..line.len() - line.trim_start().len()]
}

/// A statement's text with its continuation lines joined by single spaces.
fn one_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn entry_at<'a>(entries: &'a [RouteEntry], path: &[usize]) -> Option<&'a RouteEntry> {
    let (first, rest) = path.split_first()?;
    let entry = entries.get(*first)?;
    if rest.is_empty() {
        Some(entry)
    } else {
        entry_at(&entry.children, rest)
    }
}

/// The path of the first entry that starts at or after `offset`, which is
/// where an added statement starts once the comments above it are passed.
fn path_of_entry_at(entries: &[RouteEntry], offset: usize) -> Option<Vec<usize>> {
    for (index, entry) in entries.iter().enumerate() {
        if entry.range.start >= offset {
            return Some(vec![index]);
        }
        if offset < entry.range.end {
            let mut path = path_of_entry_at(&entry.children, offset)?;
            path.insert(0, index);
            return Some(path);
        }
    }
    None
}

// URLs

/// A URL a route answers, as `bin/rails routes` lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteUrl {
    verb: String,
    path: String,
    /// The `controller#action` it goes to, when the file says.
    action: String,
    /// The URL helper Rails defines for it, such as `edit_post_path`, when
    /// it is named.
    helper: String,
}

/// The helper of a route named `name`.
fn helper(name: &str) -> String {
    if name.is_empty() {
        String::new()
    } else {
        format!("{name}_path")
    }
}

/// A route's name from its path, the way Rails names `get "about/team"`
/// `about_team`; a path with dynamic segments has none.
fn name_from_path(path: &str) -> Option<String> {
    let path = path.trim_matches('/');
    if path.is_empty() || path.contains([':', '*', '(']) {
        return None;
    }
    Some(
        path.chars()
            .map(|character| {
                if character.is_alphanumeric() {
                    character
                } else {
                    '_'
                }
            })
            .collect(),
    )
}

/// The URLs of an entry, and the one its row shows: the path of a
/// resource's index or of a namespace, for example.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EntryUrls {
    shown: Option<String>,
    urls: Vec<RouteUrl>,
}

/// Where the routes inside a block go.
#[derive(Clone, Debug, Default)]
struct UrlScope {
    prefix: String,
    /// The `controller/` a namespace puts its routes in.
    module: String,
    /// What the names of the routes inside start with, such as `admin_`.
    name_prefix: String,
    resource: Option<ResourceScope>,
    /// The `member`, `collection` or `new` block the routes are in.
    place: Option<Place>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Member,
    Collection,
    New,
}

impl Place {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "member" => Some(Place::Member),
            "collection" => Some(Place::Collection),
            "new" => Some(Place::New),
            _ => None,
        }
    }
}

/// The resource a block belongs to, for `member`, `collection` and `on:`,
/// with the paths and route names of each place.
#[derive(Clone, Debug)]
struct ResourceScope {
    collection: String,
    member: String,
    new: String,
    collection_name: String,
    member_name: String,
    new_name: String,
    controller: String,
}

impl ResourceScope {
    fn path(&self, place: Place) -> &str {
        match place {
            Place::Member => &self.member,
            Place::Collection => &self.collection,
            Place::New => &self.new,
        }
    }

    fn name(&self, place: Place) -> &str {
        match place {
            Place::Member => &self.member_name,
            Place::Collection => &self.collection_name,
            Place::New => &self.new_name,
        }
    }
}

/// `prefix` and `segment` joined into a URL path.
fn join_path(prefix: &str, segment: &str) -> String {
    let prefix = prefix.trim_end_matches('/');
    let segment = segment.trim_matches('/');
    match (prefix.is_empty(), segment.is_empty()) {
        (true, true) => "/".to_string(),
        (_, true) => prefix.to_string(),
        (true, false) => format!("/{segment}"),
        (false, false) => format!("{prefix}/{segment}"),
    }
}

/// A plural English word made singular the way Rails does for most words.
fn singular(word: &str) -> String {
    if let Some(stem) = word.strip_suffix("ies") {
        format!("{stem}y")
    } else if ["sses", "xes", "ches", "shes"]
        .iter()
        .any(|ending| word.ends_with(ending))
    {
        word[..word.len() - 2].to_string()
    } else {
        word.strip_suffix('s').unwrap_or(word).to_string()
    }
}

fn option_value(entry: &RouteEntry, key: &str, text: &str) -> Option<String> {
    entry
        .arguments
        .options
        .iter()
        .find(|option| option.key == key)
        .map(|option| display_value(&option.value, text))
}

/// The value of an option, or the list it holds.
fn option_names(entry: &RouteEntry, key: &str, text: &str) -> Option<Vec<String>> {
    option_value(entry, key, text).map(|value| names(&value))
}

fn collect_urls(
    entries: &[RouteEntry],
    parent: &[usize],
    scope: &UrlScope,
    text: &str,
    urls: &mut HashMap<Vec<usize>, EntryUrls>,
) {
    for (index, entry) in entries.iter().enumerate() {
        let mut path = parent.to_vec();
        path.push(index);
        let (entry_urls, inner) = entry_urls(entry, scope, text);
        urls.insert(path.clone(), entry_urls);
        collect_urls(&entry.children, &path, &inner, text, urls);
    }
}

/// The URLs of `entry` in `scope`, and the scope of its block.
fn entry_urls(entry: &RouteEntry, scope: &UrlScope, text: &str) -> (EntryUrls, UrlScope) {
    let arguments = &entry.arguments;
    let first = arguments
        .positional
        .first()
        .map(|value| display_value(value, text));
    let mut inner = UrlScope {
        resource: None,
        place: None,
        ..scope.clone()
    };
    let mut result = EntryUrls::default();
    match entry.keyword.as_str() {
        "namespace" => {
            let name = first.unwrap_or_default();
            let segment = option_value(entry, "path", text).unwrap_or_else(|| name.clone());
            inner.prefix = join_path(&scope.prefix, &segment);
            let route_name = option_value(entry, "as", text).unwrap_or_else(|| name.clone());
            inner.name_prefix = format!("{}{route_name}_", scope.name_prefix);
            let module = option_value(entry, "module", text).unwrap_or(name);
            inner.module = format!("{}{module}/", scope.module);
            result.shown = Some(inner.prefix.clone());
        }
        "scope" => {
            if let Some(segment) = first.or_else(|| option_value(entry, "path", text)) {
                inner.prefix = join_path(&scope.prefix, &segment);
                result.shown = Some(inner.prefix.clone());
            }
            if let Some(module) = option_value(entry, "module", text) {
                inner.module = format!("{}{module}/", scope.module);
            }
            if let Some(route_name) = option_value(entry, "as", text) {
                inner.name_prefix = format!("{}{route_name}_", scope.name_prefix);
            }
            inner.resource = scope.resource.clone();
            inner.place = scope.place;
        }
        "resources" | "resource" => {
            let plural = entry.keyword == "resources";
            let names = arguments
                .positional
                .iter()
                .filter(|value| value.kind == ValueKind::Symbol)
                .map(|value| display_value(value, text))
                .collect::<Vec<_>>();
            let only = option_names(entry, "only", text);
            let except = option_names(entry, "except", text).unwrap_or_default();
            let param = option_value(entry, "param", text).unwrap_or_else(|| "id".to_string());
            for name in &names {
                let segment = option_value(entry, "path", text).unwrap_or_else(|| name.clone());
                let collection = join_path(&scope.prefix, &segment);
                let member = if plural {
                    join_path(&collection, &format!(":{param}"))
                } else {
                    collection.clone()
                };
                let controller_name =
                    option_value(entry, "controller", text).unwrap_or_else(|| {
                        if plural {
                            name.clone()
                        } else {
                            format!("{name}s")
                        }
                    });
                let controller = format!("{}{controller_name}", scope.module);
                let new = join_path(&collection, "new");
                let route_name = option_value(entry, "as", text).unwrap_or_else(|| name.clone());
                let one = if plural {
                    singular(&route_name)
                } else {
                    route_name.clone()
                };
                let collection_name = format!("{}{route_name}", scope.name_prefix);
                let member_name = format!("{}{one}", scope.name_prefix);
                let new_name = format!("new_{member_name}");
                let actions: &[(&str, &str, &str)] = &[
                    ("index", "GET", ""),
                    ("new", "GET", "new"),
                    ("create", "POST", ""),
                    ("show", "GET", "member"),
                    ("edit", "GET", "edit"),
                    ("update", "PATCH", "member"),
                    ("destroy", "DELETE", "member"),
                ];
                for (action, verb, place) in actions {
                    if (!plural && *action == "index")
                        || only
                            .as_ref()
                            .is_some_and(|only| !only.iter().any(|name| name == action))
                        || except.iter().any(|name| name == action)
                    {
                        continue;
                    }
                    let (url, route) = match *place {
                        "" => (collection.clone(), collection_name.clone()),
                        "new" => (new.clone(), new_name.clone()),
                        "edit" => (join_path(&member, "edit"), format!("edit_{member_name}")),
                        _ => (member.clone(), member_name.clone()),
                    };
                    result.urls.push(RouteUrl {
                        verb: verb.to_string(),
                        path: url,
                        action: format!("{controller}#{action}"),
                        helper: helper(&route),
                    });
                }
                if result.shown.is_none() {
                    result.shown = Some(collection.clone());
                    let nested = if plural {
                        join_path(&collection, &format!(":{}_{param}", singular(name)))
                    } else {
                        collection.clone()
                    };
                    inner.prefix = nested;
                    inner.name_prefix = format!("{member_name}_");
                    inner.resource = Some(ResourceScope {
                        collection,
                        member,
                        new,
                        collection_name,
                        member_name,
                        new_name,
                        controller,
                    });
                }
            }
        }
        "member" | "collection" | "new" => {
            if let (Some(resource), Some(place)) = (&scope.resource, Place::parse(&entry.keyword)) {
                inner.prefix = resource.path(place).to_string();
                result.shown = Some(inner.prefix.clone());
                inner.resource = Some(resource.clone());
                inner.place = Some(place);
            }
        }
        "get" | "post" | "patch" | "put" | "delete" | "match" => {
            let (segment, target) = match &arguments.rocket {
                Some((key, value)) => (
                    Some(display_value(key, text)),
                    Some(display_value(value, text)),
                ),
                None => (first, None),
            };
            let place = option_value(entry, "on", text)
                .and_then(|on| Place::parse(&on))
                .or(scope.place);
            let in_resource = place.zip(scope.resource.as_ref());
            let base = match in_resource {
                Some((place, resource)) => resource.path(place).to_string(),
                None => scope.prefix.clone(),
            };
            let segment = segment.unwrap_or_default();
            let url = join_path(&base, &segment);
            let own_name = option_value(entry, "as", text).or_else(|| name_from_path(&segment));
            let route_name = match (own_name, in_resource) {
                (Some(own), Some((place, resource))) => {
                    format!("{own}_{}", resource.name(place))
                }
                (Some(own), None) => format!("{}{own}", scope.name_prefix),
                (None, _) => String::new(),
            };
            let action = target
                .or_else(|| option_value(entry, "to", text))
                .or_else(|| {
                    let controller = option_value(entry, "controller", text).or_else(|| {
                        scope
                            .resource
                            .as_ref()
                            .map(|resource| resource.controller.clone())
                    })?;
                    let action = option_value(entry, "action", text).or_else(|| {
                        let is_symbol = arguments
                            .positional
                            .first()
                            .is_some_and(|value| value.kind == ValueKind::Symbol);
                        is_symbol.then(|| segment.clone())
                    })?;
                    Some(format!("{controller}#{action}"))
                })
                .map(|action| {
                    // A resource's controller already has its namespace.
                    let in_namespace = !scope.module.is_empty()
                        && action.contains('#')
                        && !action.starts_with(&scope.module);
                    if in_namespace {
                        format!("{}{action}", scope.module)
                    } else {
                        action
                    }
                })
                .unwrap_or_default();
            let verbs = if entry.keyword == "match" {
                option_names(entry, "via", text)
                    .unwrap_or_default()
                    .iter()
                    .map(|verb| verb.to_uppercase())
                    .collect::<Vec<_>>()
            } else {
                vec![entry.keyword.to_uppercase()]
            };
            let verbs = if verbs.is_empty() {
                vec!["ANY".to_string()]
            } else {
                verbs
            };
            for verb in verbs {
                result.urls.push(RouteUrl {
                    verb,
                    path: url.clone(),
                    action: action.clone(),
                    helper: helper(&route_name),
                });
            }
            result.shown = Some(url);
        }
        "root" => {
            let url = join_path(&scope.prefix, "");
            let action = first.or_else(|| option_value(entry, "to", text));
            let route_name = option_value(entry, "as", text).unwrap_or_else(|| "root".into());
            result.urls.push(RouteUrl {
                verb: "GET".to_string(),
                path: url.clone(),
                action: action.unwrap_or_default(),
                helper: helper(&format!("{}{route_name}", scope.name_prefix)),
            });
            result.shown = Some(url);
        }
        "mount" => {
            let (app, at) = match &arguments.rocket {
                Some((key, value)) => (
                    text[key.range.clone()].to_string(),
                    Some(display_value(value, text)),
                ),
                None => (first.unwrap_or_default(), option_value(entry, "at", text)),
            };
            let url = join_path(&scope.prefix, &at.unwrap_or_default());
            let route_name = option_value(entry, "as", text)
                .map(|own| format!("{}{own}", scope.name_prefix))
                .unwrap_or_default();
            result.urls.push(RouteUrl {
                verb: "ANY".to_string(),
                path: url.clone(),
                action: app,
                helper: helper(&route_name),
            });
            result.shown = Some(url);
        }
        "concern" | "direct" | "resolve" | "draw" | "concerns" => {}
        _ => {
            inner.resource = scope.resource.clone();
            inner.place = scope.place;
        }
    }
    (result, inner)
}

/// Why a resource answers no URLs, which Rails allows without a warning.
fn no_urls_reason(entry: &RouteEntry, text: &str) -> Option<&'static str> {
    match entry.keyword.as_str() {
        "resource"
            if option_names(entry, "only", text)
                .is_some_and(|only| only.iter().any(|action| action == "index")) =>
        {
            Some(
                "It answers no URLs: a singular resource has no index action. \
                 Use resources for one with an index.",
            )
        }
        "resource" | "resources" => {
            Some("It answers no URLs: its only: and except: leave out every action.")
        }
        _ => None,
    }
}

// Structural edits

/// The bytes an entry takes as whole lines: from the comments right above it
/// to the end of its last line, its line break included. An entry that
/// shares a line with other code takes only its own bytes.
fn entry_lines(text: &str, entry: &RouteEntry) -> Range<usize> {
    let starts = line_starts(text);
    let first_line = line_start(&starts, entry.range.start);
    let last_line_end = line_end(text, entry.range.end);
    let alone = text[first_line..entry.range.start].trim().is_empty()
        && text[entry.range.end..last_line_end].trim().is_empty();
    if !alone {
        return entry.range.clone();
    }
    let mut start = first_line;
    while start > 0 {
        let previous = line_start(&starts, start - 1);
        if !text[previous..start].trim_start().starts_with('#') {
            break;
        }
        start = previous;
    }
    let end = (last_line_end + 1).min(text.len());
    start..end
}

/// `code` with every non-empty line indented by `indent`.
fn indent_code(code: &str, indent: &str) -> String {
    code.trim_end_matches('\n')
        .lines()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{indent}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where a route dropped from the palette goes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum InsertTarget {
    /// At the end of the routes.
    End,
    /// At the end of the block of the entry at this path.
    Inside(Vec<usize>),
    /// Right after the entry at this path.
    After(Vec<usize>),
}

/// An edit of the text, and where the statement it adds starts afterwards.
struct Insertion {
    range: Range<usize>,
    text: String,
    statement_start: usize,
}

/// The edit that writes `code` where `target` says.
fn insert_edit(
    text: &str,
    routes: &RoutesFile,
    target: &InsertTarget,
    code: &str,
) -> Result<Insertion> {
    let starts = line_starts(text);
    let gone = || anyhow!("That route is gone.");
    let (range, indent, before) = match target {
        InsertTarget::After(path) => {
            let entry = entry_at(&routes.entries, path).ok_or_else(gone)?;
            let end = line_end(text, entry.range.end);
            (
                end..end,
                indentation(text, &starts, entry.range.start).to_string(),
                "\n",
            )
        }
        InsertTarget::Inside(path) => {
            let entry = entry_at(&routes.entries, path).ok_or_else(gone)?;
            let line = entry.block_end_line.ok_or_else(|| {
                anyhow!("Routes can only be added inside a block that spans lines.")
            })?;
            let indent = format!("{}{INDENT}", indentation(text, &starts, entry.range.start));
            (line..line, indent, "")
        }
        InsertTarget::End => match &routes.draw_block {
            Some((line, indent)) => (*line..*line, indent.clone(), ""),
            None => {
                let end = text.trim_end().len();
                let before = if end == 0 { "" } else { "\n" };
                (end..end, String::new(), before)
            }
        },
    };
    let after = if before.is_empty() { "\n" } else { "" };
    let statement_start = range.start + before.len() + indent.len();
    Ok(Insertion {
        range,
        text: format!("{before}{}{after}", indent_code(code, &indent)),
        statement_start,
    })
}

/// The edit that swaps the entry at `path` with the sibling `offset` places
/// away, moving their comments with them.
fn move_edit(
    text: &str,
    routes: &RoutesFile,
    path: &[usize],
    offset: isize,
) -> Option<(Range<usize>, String)> {
    let (index, parent) = path.split_last()?;
    let siblings = if parent.is_empty() {
        &routes.entries
    } else {
        &entry_at(&routes.entries, parent)?.children
    };
    let other = index.checked_add_signed(offset)?;
    let (first, second) = (
        siblings.get((*index).min(other))?,
        siblings.get((*index).max(other))?,
    );
    let first_lines = entry_lines(text, first);
    let second_lines = entry_lines(text, second);
    let whole_lines = first_lines != first.range || second_lines != second.range;
    let (first_lines, second_lines) = if whole_lines {
        // A statement that shares its line moves without the line, but the
        // other one's line break stays where it was.
        let trim = |range: Range<usize>, entry: &RouteEntry| {
            if range == entry.range {
                range
            } else {
                range.start..entry.range.end
            }
        };
        (trim(first_lines, first), trim(second_lines, second))
    } else {
        (first_lines, second_lines)
    };
    let mut first_text = text[first_lines.clone()].to_string();
    let mut second_text = text[second_lines.clone()].to_string();
    // The last entry of a file without a final line break has none to trade.
    if first_text.ends_with('\n') != second_text.ends_with('\n') {
        if first_text.ends_with('\n') {
            first_text.pop();
            second_text.push('\n');
        } else {
            second_text.pop();
            first_text.push('\n');
        }
    }
    let between = &text[first_lines.end..second_lines.start];
    Some((
        first_lines.start..second_lines.end,
        format!("{second_text}{between}{first_text}"),
    ))
}

/// The edits that move the entry at `from`, with the comments above it, to
/// `target`, and where it starts once they are made.
fn relocate_edit(
    text: &str,
    routes: &RoutesFile,
    from: &[usize],
    target: &InsertTarget,
) -> Result<(Vec<(Range<usize>, String)>, usize)> {
    let entry = entry_at(&routes.entries, from).ok_or_else(|| anyhow!("That route is gone."))?;
    let removal = entry_lines(text, entry);
    let code = if removal == entry.range {
        text[entry.range.clone()].to_string()
    } else {
        let indent = indentation(text, &line_starts(text), entry.range.start);
        text[removal.clone()]
            .lines()
            .map(|line| line.strip_prefix(indent).unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let insertion = insert_edit(text, routes, target, &code)?;
    if insertion.range.start > removal.start && insertion.range.start < removal.end {
        return Err(anyhow!("A route can't move inside itself."));
    }
    let statement_start = if insertion.range.start >= removal.end {
        insertion.statement_start - removal.len()
    } else {
        insertion.statement_start
    };
    let mut edits = vec![(removal, String::new()), (insertion.range, insertion.text)];
    edits.sort_by_key(|(range, _)| range.start);
    Ok((edits, statement_start))
}

// The tree
fn icon_for(keyword: &str) -> IconName {
    match keyword {
        "resources" | "resource" => IconName::ListTree,
        "namespace" | "scope" | "constraints" | "defaults" | "controller" | "member"
        | "collection" | "nested" | "shallow" => IconName::Folder,
        "get" | "post" | "patch" | "put" | "delete" | "match" | "root" => IconName::Link,
        "mount" => IconName::Server,
        "concern" | "concerns" => IconName::Split,
        "direct" | "resolve" | "draw" => IconName::Code,
        _ => IconName::Dash,
    }
}

// The inspector's properties

const VERBS: &[&str] = &["get", "post", "patch", "put", "delete", "match"];
const RESOURCES_ACTIONS: &[&str] = &[
    "index", "show", "new", "create", "edit", "update", "destroy",
];
const RESOURCE_ACTIONS: &[&str] = &["show", "new", "create", "edit", "update", "destroy"];
const HTTP_VERBS: &[&str] = &["get", "post", "patch", "put", "delete"];

/// What a property holds, which decides its editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PropertyKind {
    Symbol,
    String,
    Boolean,
    /// Symbols picked from a list.
    Picks(&'static [&'static str]),
    /// A symbol picked from a list.
    Choice(&'static [&'static str]),
    /// Symbols typed freely.
    SymbolList,
    Ruby,
}

impl PropertyKind {
    fn value_kind(self) -> ValueKind {
        match self {
            PropertyKind::Symbol | PropertyKind::Choice(_) => ValueKind::Symbol,
            PropertyKind::String => ValueKind::String,
            PropertyKind::Boolean => ValueKind::Boolean,
            PropertyKind::Picks(_) | PropertyKind::SymbolList => ValueKind::SymbolList,
            PropertyKind::Ruby => ValueKind::Ruby,
        }
    }
}

/// The argument a method takes first, such as the path of `get`.
fn positional_property(keyword: &str) -> Option<(&'static str, PropertyKind)> {
    Some(match keyword {
        "resources" | "resource" | "concerns" => ("names", PropertyKind::SymbolList),
        "namespace" | "concern" | "draw" => ("name", PropertyKind::Symbol),
        "scope" => ("path", PropertyKind::String),
        "get" | "post" | "patch" | "put" | "delete" | "match" => ("path", PropertyKind::String),
        "root" => ("to", PropertyKind::String),
        "mount" => ("app", PropertyKind::Ruby),
        "direct" | "resolve" => ("name", PropertyKind::Ruby),
        _ => return None,
    })
}

/// The options the inspector lists for a method, set or not.
fn option_properties(keyword: &str) -> &'static [(&'static str, PropertyKind)] {
    use PropertyKind::*;
    match keyword {
        "resources" => &[
            ("only", Picks(RESOURCES_ACTIONS)),
            ("except", Picks(RESOURCES_ACTIONS)),
            ("controller", String),
            ("path", String),
            ("as", Symbol),
            ("module", String),
            ("param", Symbol),
            ("shallow", Boolean),
            ("concerns", SymbolList),
            ("constraints", Ruby),
            ("defaults", Ruby),
        ],
        "resource" => &[
            ("only", Picks(RESOURCE_ACTIONS)),
            ("except", Picks(RESOURCE_ACTIONS)),
            ("controller", String),
            ("path", String),
            ("as", Symbol),
            ("module", String),
            ("concerns", SymbolList),
            ("constraints", Ruby),
            ("defaults", Ruby),
        ],
        "get" | "post" | "patch" | "put" | "delete" => &[
            ("to", String),
            ("as", Symbol),
            ("controller", String),
            ("action", Symbol),
            ("on", Choice(&["member", "collection", "new"])),
            ("constraints", Ruby),
            ("defaults", Ruby),
        ],
        "match" => &[
            ("to", String),
            ("via", Picks(HTTP_VERBS)),
            ("as", Symbol),
            ("controller", String),
            ("action", Symbol),
            ("on", Choice(&["member", "collection", "new"])),
            ("constraints", Ruby),
            ("defaults", Ruby),
        ],
        "root" => &[("as", Symbol)],
        "namespace" => &[
            ("path", String),
            ("module", String),
            ("as", Symbol),
            ("shallow_path", String),
            ("shallow_prefix", String),
        ],
        "scope" => &[
            ("module", String),
            ("as", Symbol),
            ("controller", String),
            ("constraints", Ruby),
            ("defaults", Ruby),
        ],
        "mount" => &[("at", String), ("as", Symbol), ("via", Picks(HTTP_VERBS))],
        _ => &[],
    }
}

/// The methods a route can switch to without changing what it takes.
fn method_choices(keyword: &str) -> &'static [&'static str] {
    match keyword {
        "get" | "post" | "patch" | "put" | "delete" | "match" => VERBS,
        "resources" | "resource" => &["resources", "resource"],
        "member" | "collection" => &["member", "collection"],
        _ => &[],
    }
}

/// Where a property's value is in the code.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PropertyTarget {
    /// The method's name.
    Method(Range<usize>),
    /// A value an edit replaces, which can't be removed.
    Value(Range<usize>),
    /// A `key: value` option, which an empty value removes.
    Option {
        option: Range<usize>,
        value: Range<usize>,
    },
    /// An option that isn't written yet.
    Missing,
    /// The first argument, which isn't written yet.
    MissingPositional,
}

/// A row of the inspector.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Property {
    name: &'static str,
    /// The option's own name, for an option the inspector doesn't know.
    other_name: Option<String>,
    kind: PropertyKind,
    /// How the value is written now, which an edit keeps.
    written_as: ValueKind,
    target: PropertyTarget,
    /// The value as the inspector shows it.
    display: String,
}

#[cfg(test)]
impl Property {
    fn label(&self) -> SharedString {
        match &self.other_name {
            Some(name) => name.clone().into(),
            None => self.name.into(),
        }
    }

    fn is_set(&self) -> bool {
        !matches!(
            self.target,
            PropertyTarget::Missing | PropertyTarget::MissingPositional
        )
    }
}

fn display_value(value: &ArgumentValue, text: &str) -> String {
    let source = &text[value.range.clone()];
    match value.kind {
        ValueKind::Symbol => source.trim_start_matches(':').trim_matches('"').to_string(),
        ValueKind::String => source
            .get(1..source.len().saturating_sub(1))
            .unwrap_or_default()
            .replace("\\\"", "\""),
        ValueKind::SymbolList => symbol_list_names(source).join(", "),
        ValueKind::Boolean | ValueKind::Symbols | ValueKind::Ruby => source.to_string(),
    }
}

fn symbol_list_names(source: &str) -> Vec<String> {
    let inner = match source.strip_prefix("%i") {
        Some(rest) => rest
            .get(1..rest.len().saturating_sub(1))
            .unwrap_or_default(),
        None => source.trim_start_matches('[').trim_end_matches(']'),
    };
    names(inner)
}

/// The names in typed text, separated by commas or spaces, without colons.
fn names(text: &str) -> Vec<String> {
    text.split(|character: char| character == ',' || character.is_whitespace())
        .map(|name| name.trim().trim_start_matches(':').to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

fn symbol(name: &str) -> String {
    let plain = name.strip_suffix(['?', '!']).unwrap_or(name);
    let is_plain = plain
        .chars()
        .next()
        .is_some_and(|character| character.is_alphabetic() || character == '_')
        && plain
            .chars()
            .all(|character| character.is_alphanumeric() || character == '_');
    if is_plain {
        format!(":{name}")
    } else {
        format!(":{}", ruby_string(name))
    }
}

/// The Ruby for `display` written as `kind`, keeping the style of the
/// value it replaces.
fn write_value(kind: ValueKind, display: &str, replaced: Option<&str>) -> String {
    match kind {
        ValueKind::Symbol => symbol(display),
        ValueKind::String => ruby_string(display),
        ValueKind::Boolean => display.to_string(),
        ValueKind::SymbolList => {
            let names = names(display);
            if replaced.is_some_and(|replaced| replaced.starts_with('[')) {
                let symbols = names.iter().map(|name| symbol(name)).collect::<Vec<_>>();
                format!("[{}]", symbols.join(", "))
            } else {
                format!("%i[{}]", names.join(" "))
            }
        }
        ValueKind::Symbols => names(display)
            .iter()
            .map(|name| symbol(name))
            .collect::<Vec<_>>()
            .join(", "),
        ValueKind::Ruby => display.to_string(),
    }
}

/// The inspector's rows for a route: its method, its first argument, the
/// options it knows, set or not, and any other option the route sets.
fn properties(entry: &RouteEntry, text: &str) -> Vec<Property> {
    let arguments = &entry.arguments;
    let mut rows = vec![Property {
        name: "method",
        other_name: None,
        kind: PropertyKind::Choice(method_choices(&entry.keyword)),
        written_as: ValueKind::Ruby,
        target: PropertyTarget::Method(entry.keyword_range.clone()),
        display: entry.keyword.clone(),
    }];
    let value_row = |name: &'static str, kind: PropertyKind, value: &ArgumentValue| Property {
        name,
        other_name: None,
        kind,
        written_as: value.kind,
        target: PropertyTarget::Value(value.range.clone()),
        display: display_value(value, text),
    };
    if let Some((key, value)) = &arguments.rocket {
        let (key_name, value_name) = if entry.keyword == "mount" {
            ("app", "at")
        } else {
            ("path", "to")
        };
        rows.push(value_row(key_name, PropertyKind::Ruby, key));
        rows.push(value_row(value_name, PropertyKind::String, value));
    }
    match (
        positional_property(&entry.keyword),
        arguments.positional.as_slice(),
    ) {
        (Some((name, kind)), []) if arguments.rocket.is_none() => {
            // `root to: "home#index"` and `scope path: "/admin"` set it as an
            // option instead.
            let option = arguments.options.iter().find(|option| option.key == name);
            rows.push(match option {
                Some(option) => Property {
                    name,
                    other_name: None,
                    kind: if option.value.kind == kind.value_kind() {
                        kind
                    } else {
                        PropertyKind::Ruby
                    },
                    written_as: option.value.kind,
                    target: PropertyTarget::Option {
                        option: option.range.clone(),
                        value: option.value.range.clone(),
                    },
                    display: display_value(&option.value, text),
                },
                None => Property {
                    name,
                    other_name: None,
                    kind,
                    written_as: kind.value_kind(),
                    target: PropertyTarget::MissingPositional,
                    display: String::new(),
                },
            });
        }
        (Some((name, PropertyKind::SymbolList)), values)
            if values.iter().all(|value| value.kind == ValueKind::Symbol) =>
        {
            if let (Some(first), Some(last)) = (values.first(), values.last()) {
                rows.push(Property {
                    name,
                    other_name: None,
                    kind: PropertyKind::SymbolList,
                    written_as: ValueKind::Symbols,
                    target: PropertyTarget::Value(first.range.start..last.range.end),
                    display: values
                        .iter()
                        .map(|value| display_value(value, text))
                        .collect::<Vec<_>>()
                        .join(", "),
                });
            }
        }
        (Some((name, kind)), [value]) => rows.push(value_row(name, kind, value)),
        (_, values) => {
            for (index, value) in values.iter().enumerate() {
                let mut row = value_row("argument", PropertyKind::Ruby, value);
                row.other_name = Some(format!("argument {}", index + 1));
                rows.push(row);
            }
        }
    }
    let known = option_properties(&entry.keyword);
    for (name, kind) in known {
        // `"path" => "controller#action"` already shows where it goes.
        if arguments.rocket.is_some() && rows.iter().any(|row| row.name == *name) {
            continue;
        }
        let option = arguments.options.iter().find(|option| option.key == *name);
        rows.push(match option {
            Some(option) => {
                // A value written some other way, such as a constant, is
                // edited as Ruby.
                let kind = if option.value.kind == kind.value_kind()
                    || (option.value.kind == ValueKind::Symbol && *kind == PropertyKind::String)
                {
                    *kind
                } else {
                    PropertyKind::Ruby
                };
                Property {
                    name,
                    other_name: None,
                    kind,
                    written_as: option.value.kind,
                    target: PropertyTarget::Option {
                        option: option.range.clone(),
                        value: option.value.range.clone(),
                    },
                    display: display_value(&option.value, text),
                }
            }
            None => Property {
                name,
                other_name: None,
                kind: *kind,
                written_as: kind.value_kind(),
                target: PropertyTarget::Missing,
                display: String::new(),
            },
        });
    }
    for option in &arguments.options {
        let shown = rows
            .iter()
            .any(|row| row.other_name.is_none() && row.name == option.key);
        if shown || known.iter().any(|(name, _)| *name == option.key) {
            continue;
        }
        rows.push(Property {
            name: "option",
            other_name: Some(option.key.clone()),
            kind: PropertyKind::Ruby,
            written_as: ValueKind::Ruby,
            target: PropertyTarget::Option {
                option: option.range.clone(),
                value: option.value.range.clone(),
            },
            display: text[option.value.range.clone()].to_string(),
        });
    }
    rows
}

/// The edit that sets `property` of `entry` to `value`, as typed in the
/// inspector; an empty value removes an option. `None` when nothing changes
/// or the value can't be written.
fn property_edit(
    text: &str,
    entry: &RouteEntry,
    property: &Property,
    value: &str,
) -> Option<(Range<usize>, String)> {
    let value = value.trim();
    if value == property.display {
        return None;
    }
    let written = |replaced: Option<&str>| write_value(property.written_as, value, replaced);
    // A switch turned off goes back to the default by leaving the option out.
    let removes = value.is_empty() || (property.kind == PropertyKind::Boolean && value == "false");
    match &property.target {
        PropertyTarget::Method(range) => {
            let is_method = !value.is_empty()
                && value
                    .chars()
                    .all(|character| character.is_alphanumeric() || character == '_');
            is_method.then(|| (range.clone(), value.to_string()))
        }
        PropertyTarget::Value(range) => {
            (!value.is_empty()).then(|| (range.clone(), written(text.get(range.clone()))))
        }
        PropertyTarget::Option { option, .. } if removes => {
            Some((option_removal(text, option.clone()), String::new()))
        }
        PropertyTarget::Option { value: range, .. } => {
            Some((range.clone(), written(text.get(range.clone()))))
        }
        PropertyTarget::Missing if removes => None,
        PropertyTarget::Missing => {
            let separator = if entry.arguments.has_arguments {
                ", "
            } else {
                " "
            };
            let end = entry.arguments.end;
            Some((
                end..end,
                format!("{separator}{}: {}", property.name, written(None)),
            ))
        }
        PropertyTarget::MissingPositional if value.is_empty() => None,
        PropertyTarget::MissingPositional => {
            let end = entry.keyword_range.end;
            let separator = if entry.arguments.has_arguments {
                ","
            } else {
                ""
            };
            Some((end..end, format!(" {}{separator}", written(None))))
        }
    }
}

/// The bytes to delete to remove the option at `option`, with the comma that
/// separates it from its neighbor.
fn option_removal(text: &str, option: Range<usize>) -> Range<usize> {
    let before = text[..option.start].trim_end();
    if before.ends_with(',') {
        return before.len() - 1..option.end;
    }
    let after = &text[option.end..];
    let after_trimmed = after.trim_start();
    if let Some(rest) = after_trimmed.strip_prefix(',') {
        let next = after.len() - rest.trim_start().len();
        return option.start..option.end + next;
    }
    // The only argument goes with the space after the method's name.
    before.len()..option.end
}

// Opening the editor

/// The visual editor of routes files, which they open in, in place of their
/// code.
pub(crate) struct RoutesVisualEditor;

impl VisualEditorProvider for RoutesVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_routes_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| RoutesEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<RoutesEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

/// Whether the file at `path`, relative to its project, is a routes file:
/// `config/routes.rb` or a file in `config/routes/`.
pub(crate) fn is_routes_path(path: &str) -> bool {
    path.ends_with(".rb") && declarations::place_of(path) == Some(declarations::Place::Routes)
}

// Editing a route

/// What a choice field shows for an option the route doesn't set.
const NOT_SET: &str = "Not set";

const ROUTING_GUIDE: &str = "https://guides.rubyonrails.org/routing.html";

/// The key of the Add Route dialog's choice of kind, which no route field
/// uses.
const ROUTE_KIND: &str = "route_kind";

const BRANCH_ERROR: &str =
    "An `else` or `elsif` belongs to its `if`. Move or delete the `if` instead.";

fn property_description(name: &str) -> &'static str {
    match name {
        "method" => "The kind of route this is.",
        "names" => "The resources it routes, separated by commas.",
        "name" => "Its name, which starts the URLs and helpers inside it.",
        "path" => "The URL it answers, or the segment it puts in the URL instead of its name.",
        "to" => "Where it goes, as controller#action.",
        "app" => "The Rack app or engine it mounts.",
        "at" => "Where the app is mounted.",
        "only" => "Only these actions get routes.",
        "except" => "Every action but these gets a route.",
        "controller" => "The controller it goes to, instead of the one its name says.",
        "action" => "The controller action it goes to.",
        "as" => "The name of its URL helpers.",
        "module" => "The controller folder of the routes, without changing their URLs.",
        "param" => "The name of the ID segment, such as slug.",
        "shallow" => "Nested routes leave out the parent's ID when they have their own.",
        "concerns" => "The concerns whose routes it takes.",
        "on" => "Puts the route on each record, on the collection, or on the new form.",
        "via" => "The HTTP verbs it answers.",
        "constraints" => "Ruby that limits which requests match.",
        "defaults" => "Ruby giving the parameters' default values.",
        "shallow_path" => "The path shallow routes inside start with.",
        "shallow_prefix" => "The name shallow route helpers inside start with.",
        _ => "",
    }
}

/// The properties the edit dialog shows: those the editor knows, except a
/// method that can't change.
fn editable_properties(entry: &RouteEntry, text: &str) -> Vec<Property> {
    properties(entry, text)
        .into_iter()
        .filter(|property| {
            property.other_name.is_none()
                && !matches!(property.kind, PropertyKind::Choice(choices) if choices.is_empty())
        })
        .collect()
}

/// The title of the field of the property `name`, as the dialogs that add
/// routes title it.
fn property_title(name: &'static str) -> &'static str {
    match name {
        "method" => "Verb",
        "names" => "Resources",
        "name" => "Name",
        "path" => "Path",
        "to" => "To",
        "app" => "App",
        "at" => "At",
        "only" => "Only",
        "except" => "Except",
        "controller" => "Controller",
        "action" => "Action",
        "as" => "Helper name",
        "module" => "Module",
        "param" => "Parameter",
        "shallow" => "Shallow",
        "concerns" => "Concerns",
        "on" => "On",
        "via" => "Via",
        "constraints" => "Constraints",
        "defaults" => "Defaults",
        "shallow_path" => "Shallow path",
        "shallow_prefix" => "Shallow prefix",
        _ => name,
    }
}

fn edit_field(property: &Property) -> OptionField {
    let name = property.name;
    let description = property_description(name);
    let title = property_title(name);
    match property.kind {
        PropertyKind::Boolean => {
            OptionField::switch(name, title, description, property.display == "true")
        }
        PropertyKind::Choice(choices) => {
            let mut items = Vec::new();
            if name != "method" {
                items.push(NOT_SET.to_string());
            }
            items.extend(choices.iter().map(|choice| choice.to_string()));
            if !property.display.is_empty() && !items.contains(&property.display) {
                items.push(property.display.clone());
            }
            let initial = if property.display.is_empty() {
                NOT_SET.to_string()
            } else {
                property.display.clone()
            };
            OptionField::choice(name, title, description, items).initial(initial)
        }
        PropertyKind::Picks(choices) => {
            OptionField::picks(name, title, description, Source::Fixed(choices), NOT_SET)
                .initial(names(&property.display).join(" "))
        }
        _ => OptionField::text(name, title, description, "").initial(property.display.clone()),
    }
}

/// The value the dialog holds for `property`, as `property_edit` takes it.
fn dialog_value(property: &Property, values: &OptionValues) -> String {
    match property.kind {
        PropertyKind::Boolean => if values.switch(property.name) {
            "true"
        } else {
            "false"
        }
        .to_string(),
        PropertyKind::Choice(_) => match values.choice(property.name) {
            NOT_SET => String::new(),
            choice => choice.to_string(),
        },
        PropertyKind::Picks(_) | PropertyKind::SymbolList => {
            let picked = names(values.text(property.name));
            // The same names in another spelling leave the code as it is.
            if picked == names(&property.display) {
                property.display.clone()
            } else {
                picked.join(", ")
            }
        }
        _ => values.text(property.name).to_string(),
    }
}

/// The route's text up to its block, with the dialog's values written in.
fn edited_header(
    text: &str,
    entry: &RouteEntry,
    properties: &[Property],
    values: &OptionValues,
) -> String {
    let mut working = entry.clone();
    let mut edits = Vec::new();
    for property in properties {
        let value = dialog_value(property, values);
        if let Some(edit) = property_edit(text, &working, property, &value) {
            // What's added after this one follows an argument.
            if edit.0.is_empty() {
                working.arguments.has_arguments = true;
            }
            edits.push(edit);
        }
    }
    edits.sort_by_key(|(range, _)| range.start);
    let header = entry.header_range.clone();
    let mut result = String::new();
    let mut cursor = header.start;
    for (mut range, replacement) in edits {
        // Neighboring options each take the comma between them when they are
        // removed, so a removal can start inside the one before it.
        // The removal then takes the comma after it instead.
        if range.start < cursor && replacement.is_empty() {
            range.start = cursor.min(range.end);
            if let Some(rest) = text
                .get(range.end..header.end)
                .and_then(|after| after.trim_start().strip_prefix(','))
            {
                range.end = header.end - rest.trim_start().len();
            }
        }
        if range.start < cursor || range.end > header.end {
            continue;
        }
        result.push_str(&text[cursor..range.start]);
        result.push_str(&replacement);
        cursor = range.end;
    }
    result.push_str(&text[cursor..header.end]);
    result.trim_end().to_string()
}

/// The dialog that edits `entry`, whose preview is the route's new text.
fn edit_spec(entry: &RouteEntry, text: &str) -> Option<OptionsSpec> {
    let properties = editable_properties(entry, text);
    if properties.is_empty() {
        return None;
    }
    let fields = properties.iter().map(edit_field).collect();
    let title = format!("Edit {}", entry.keyword);
    let text = text.to_string();
    let entry = entry.clone();
    Some(OptionsSpec {
        id: "rails-edit-route",
        title: title.into(),
        description: "Change the route. A value left empty is taken out of the code.".into(),
        run_label: "Save",
        fields,
        build: Rc::new(move |values| {
            Ok(DialogCommand::Insert(edited_header(
                &text,
                &entry,
                &properties,
                values,
            )))
        }),
    })
}

/// The Add Route dialog: the kind of route, then the fields Insert Code
/// asks for that kind, which change with it.
fn add_route_spec() -> OptionsSpec {
    let kinds = declarations::route_declarations().collect::<Vec<_>>();
    let mut fields = vec![OptionField::choice(
        ROUTE_KIND,
        "Kind",
        "The kind of route, such as resources for a model's pages or get for one URL.",
        kinds.iter().map(|(name, _)| name.to_string()).collect(),
    )];
    for (name, declaration) in &kinds {
        let name = *name;
        fields.extend(
            declaration
                .fields()
                .into_iter()
                .map(|field| field.shown_within(ROUTE_KIND, move |kind| kind == name)),
        );
    }
    OptionsSpec {
        id: "rails-add-route",
        title: "Add Route".into(),
        description: "Adds a route inside the selected one when it has a block, after it otherwise, or at the end of the routes."
            .into(),
        run_label: "Add",
        fields,
        build: Rc::new(move |values| {
            let kind = values.choice(ROUTE_KIND);
            let (_, declaration) = kinds
                .iter()
                .find(|(name, _)| *name == kind)
                .ok_or("Pick the kind.")?;
            declaration.code(values).map(DialogCommand::Insert)
        }),
    }
}

/// The edit that writes `code` before the `end` that closes the routes, for
/// when Ruby LSP can't say where the routes are: the last line that is only
/// `end`, unindented, as `Rails.application.routes.draw do` closes.
fn fallback_insertion(text: &str, code: &str) -> Insertion {
    let mut offset = 0;
    let mut last_end = None;
    for line in text.split_inclusive('\n') {
        if line.trim_end() == "end" {
            last_end = Some(offset);
        }
        offset += line.len();
    }
    match last_end {
        Some(at) => Insertion {
            range: at..at,
            text: format!("{}\n", indent_code(code, INDENT)),
            statement_start: at + INDENT.len(),
        },
        None => {
            let end = text.trim_end().len();
            let before = if end == 0 { "" } else { "\n" };
            Insertion {
                range: end..end,
                text: format!("{before}{}", code.trim_end_matches('\n')),
                statement_start: end + before.len(),
            }
        }
    }
}

// The view

enum Status {
    Loading,
    WaitingForServer,
    Failed(SharedString),
    Ready,
}

/// A route dragged in the structure tree.
#[derive(Clone)]
struct DraggedRoute {
    editor: EntityId,
    path: Vec<usize>,
}

/// What shows under the pointer while dragging a route.
struct DragPreview {
    icon: IconName,
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_2()
            .py_1()
            .gap_1p5()
            .rounded_sm()
            .bg(cx.theme().colors().elevated_surface_background)
            .border_1()
            .border_color(cx.theme().colors().border)
            .child(Icon::new(self.icon).size(IconSize::Small))
            .child(Label::new(self.label.clone()).size(LabelSize::Small))
    }
}

pub(crate) struct RoutesEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// The routes as last parsed, with the buffer version they were parsed
    /// from, which edits require so they land where the tree says.
    routes: Option<(clock::Global, RoutesFile)>,
    status: Status,
    selected: Option<Vec<usize>>,
    /// Where a route added or moved starts, to select it once Ruby LSP has
    /// parsed it.
    added_at: Option<usize>,
    /// Filters the structure to the routes whose code, URLs, helpers or
    /// actions hold what's typed.
    search: Entity<InputField>,
    /// The menu of the route right-clicked, where it was clicked.
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    refresh_task: Task<()>,
    /// Keeps the file open in Ruby LSP while the tab is open.
    _lsp_buffer: OpenLspBufferHandle,
    _subscriptions: Vec<Subscription>,
}

impl RoutesEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let lsp_buffer = project.update(cx, |project, cx| {
            project.register_buffer_with_language_servers(&buffer, cx)
        });
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            BufferEvent::Edited { .. } | BufferEvent::Reloaded => {
                this.refresh(true, cx);
            }
            BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                cx.emit(ItemEvent::UpdateTab);
            }
            _ => {}
        });
        let search = cx.new(|cx| InputField::new(window, cx, "Search routes, URLs, helpers…"));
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
            routes: None,
            status: Status::Loading,
            selected: None,
            added_at: None,
            search,
            refresh_task: Task::ready(()),
            _lsp_buffer: lsp_buffer,
            context_menu: None,
            _subscriptions: vec![subscription, search_subscription],
        };
        this.refresh(false, cx);
        this
    }

    fn ruby_lsp_server(&self, cx: &mut App) -> Option<Arc<LanguageServer>> {
        crate::command_picker::ruby_lsp_server(&self.project, &self.buffer, cx)
    }

    /// Asks Ruby LSP for the file's syntax tree again, once typing pauses
    /// when `debounce` is set, and keeps asking until Ruby LSP runs and
    /// answers for the file as it is.
    fn refresh(&mut self, debounce: bool, cx: &mut Context<Self>) {
        self.refresh_task = cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(REFRESH_DEBOUNCE).await;
            }
            let mut stale_answers = 0;
            let mut server_waits = 0;
            loop {
                let request = this.update(cx, |this, cx| {
                    let buffer = this.buffer.read(cx);
                    let Some(path) = buffer
                        .file()
                        .and_then(|file| file.as_local())
                        .map(|file| file.abs_path(cx))
                    else {
                        return Err("The Routes Editor reads routes files on this computer only.");
                    };
                    let Ok(uri) = lsp::Uri::from_file_path(&path) else {
                        return Err("The routes file's path can't be sent to Ruby LSP.");
                    };
                    let version = buffer.version();
                    let text = buffer.text();
                    let Some(server) = this.ruby_lsp_server(cx) else {
                        return Ok(None);
                    };
                    let answer = server.request::<ShowSyntaxTree>(
                        serde_json::json!({ "textDocument": { "uri": uri } }),
                        SYNTAX_TREE_TIMEOUT,
                    );
                    Ok(Some((version, text, answer)))
                });
                let Ok(request) = request else {
                    return;
                };
                let request = match request {
                    Ok(request) => request,
                    Err(error) => {
                        this.update(cx, |this, cx| {
                            this.status = Status::Failed(error.into());
                            cx.notify();
                        })
                        .log_err();
                        return;
                    }
                };
                let Some((version, text, answer)) = request else {
                    server_waits += 1;
                    let given_up = server_waits > SERVER_RETRIES;
                    let waiting = this.update(cx, |this, cx| {
                        this.status = if given_up {
                            Status::Failed(
                                "Ruby LSP isn't running for this file, and the routes are read \
                                 through it. Install the ruby-lsp gem with gem install ruby-lsp, \
                                 check that Ruby LSP is enabled for Ruby in the settings, then \
                                 use Try Again. Add Route still adds routes at the end."
                                    .into(),
                            )
                        } else {
                            Status::WaitingForServer
                        };
                        cx.notify();
                    });
                    if waiting.is_err() || given_up {
                        return;
                    }
                    cx.background_executor().timer(SERVER_RETRY_DELAY).await;
                    continue;
                };
                let answer = answer.await.into_response();
                let routes = match answer {
                    Ok(answer) => {
                        let ast = answer
                            .as_ref()
                            .and_then(|answer| answer.get("ast"))
                            .and_then(|ast| ast.as_str());
                        match ast {
                            Some(ast) => routes_from_syntax_tree(ast, &text).ok_or(None),
                            None => Err(Some(
                                "Ruby LSP has no syntax tree for this file.".to_string(),
                            )),
                        }
                    }
                    Err(error) => Err(Some(format!("Ruby LSP couldn't parse the file: {error:#}"))),
                };
                let done = this.update(cx, |this, cx| {
                    let done = match routes {
                        Ok(routes) => {
                            this.routes_parsed(version, routes);
                            true
                        }
                        Err(Some(error)) => {
                            this.status = Status::Failed(error.into());
                            true
                        }
                        // The tree is of an older version of the file, which
                        // Ruby LSP hadn't received the latest edit for yet.
                        Err(None) => {
                            stale_answers += 1;
                            if stale_answers > STALE_RETRIES {
                                this.status = Status::Failed(
                                    "Ruby LSP's syntax tree doesn't match the file.".into(),
                                );
                                true
                            } else {
                                false
                            }
                        }
                    };
                    cx.notify();
                    done
                });
                match done {
                    Ok(true) | Err(_) => return,
                    Ok(false) => cx.background_executor().timer(STALE_RETRY_DELAY).await,
                }
            }
        });
    }

    fn routes_parsed(&mut self, version: clock::Global, routes: RoutesFile) {
        if let Some(offset) = self.added_at.take() {
            match path_of_entry_at(&routes.entries, offset) {
                Some(path) => self.selected = Some(path),
                None => self.added_at = Some(offset),
            }
        }
        if let Some(path) = &self.selected
            && entry_at(&routes.entries, path).is_none()
        {
            self.selected = None;
        }
        self.routes = Some((version, routes));
        self.status = Status::Ready;
    }

    /// The routes, when they match the buffer as it is, so an edit made
    /// from them lands where they say.
    fn current_routes(&self, cx: &App) -> Option<(String, &RoutesFile)> {
        let (version, routes) = self.routes.as_ref()?;
        let buffer = self.buffer.read(cx);
        (buffer.version() == *version).then(|| (buffer.text(), routes))
    }

    fn apply_edit(&mut self, range: Range<usize>, text: String, cx: &mut Context<Self>) {
        self.buffer.update(cx, |buffer, cx| {
            buffer.edit([(range, text)], None, cx);
        });
    }

    fn show_error(&self, message: String, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn select(&mut self, path: Option<Vec<usize>>, cx: &mut Context<Self>) {
        self.selected = path;
        cx.notify();
    }

    /// Where a route added with the route at `path` selected goes: inside it
    /// when it has a block, after it otherwise, and at the end with none.
    fn target_for(&self, path: Option<&[usize]>) -> InsertTarget {
        let entry = path.and_then(|path| {
            let (_, routes) = self.routes.as_ref()?;
            Some((path, entry_at(&routes.entries, path)?))
        });
        match entry {
            Some((path, entry)) if entry.has_block() => InsertTarget::Inside(path.to_vec()),
            Some((path, _)) => InsertTarget::After(path.to_vec()),
            None => InsertTarget::End,
        }
    }

    /// Writes `code` where `target` says, or, with `target` `None` because
    /// Ruby LSP can't read the routes, at the end of the routes.
    fn insert_code(
        &mut self,
        version: &clock::Global,
        target: Option<&InsertTarget>,
        code: &str,
        cx: &mut Context<Self>,
    ) {
        if self.buffer.read(cx).version() != *version {
            self.show_error(
                "The routes changed while the dialog was open. Add the route again.".to_string(),
                cx,
            );
            return;
        }
        let text = self.buffer.read(cx).text();
        let insertion = match (target, self.current_routes(cx)) {
            (Some(target), Some((_, routes))) => insert_edit(&text, routes, target, code),
            _ => Ok(fallback_insertion(&text, code)),
        };
        match insertion {
            Ok(insertion) => {
                self.added_at = Some(insertion.statement_start);
                self.apply_edit(insertion.range, insertion.text, cx);
            }
            Err(error) => self.show_error(error.to_string(), cx),
        }
    }

    /// Opens the Add Route dialog, whose route goes where the selection says,
    /// or at the end of the routes while Ruby LSP can't read them.
    fn add_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Where it goes is read from the routes as they are now, and only
        // holds while the file stays as it is.
        let target = self
            .current_routes(cx)
            .is_some()
            .then(|| self.target_for(self.selected.as_deref()));
        if target.is_none() && matches!(self.status, Status::Loading) {
            self.show_error(
                "The routes are still being read. Try again in a moment.".to_string(),
                cx,
            );
            return;
        }
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        let insert: InsertHandler = Rc::new(move |code, _, cx| {
            this.update(cx, |this, cx| {
                this.insert_code(&version, target.as_ref(), &code, cx)
            })
            .log_err();
        });
        let workspace = self.workspace.clone();
        let spec = add_route_spec();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_insert_with(
                        workspace,
                        spec,
                        ROUTING_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    /// Opens the dialog that edits the selected route.
    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let Some((text, routes)) = self.current_routes(cx) else {
            self.show_error(
                "The routes are still being read. Try again in a moment.".to_string(),
                cx,
            );
            return;
        };
        let Some(entry) = entry_at(&routes.entries, &path).cloned() else {
            return;
        };
        let Some(spec) = edit_spec(&entry, &text) else {
            self.show_error(
                format!("`{}` has nothing the editor can change.", entry.keyword),
                cx,
            );
            return;
        };
        let version = self.buffer.read(cx).version();
        let header_range = entry.header_range;
        let this = cx.weak_entity();
        let insert: InsertHandler = Rc::new(move |header, _, cx| {
            this.update(cx, |this, cx| {
                if this.buffer.read(cx).version() != version {
                    this.show_error(
                        "The routes changed while the dialog was open. Edit the route again."
                            .to_string(),
                        cx,
                    );
                    return;
                }
                this.apply_edit(header_range.clone(), header, cx);
            })
            .log_err();
        });
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_insert_with(
                        workspace,
                        spec,
                        ROUTING_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn relocate(&mut self, from: &[usize], onto: &[usize], cx: &mut Context<Self>) {
        if onto.starts_with(from) {
            return;
        }
        let Some((text, routes)) = self.current_routes(cx) else {
            return;
        };
        if entry_at(&routes.entries, from).is_some_and(RouteEntry::is_branch) {
            self.show_error(BRANCH_ERROR.to_string(), cx);
            return;
        }
        let target = self.target_for(Some(onto));
        match relocate_edit(&text, routes, from, &target) {
            Ok((edits, statement_start)) => {
                self.added_at = Some(statement_start);
                self.buffer.update(cx, |buffer, cx| {
                    buffer.edit(edits, None, cx);
                });
            }
            Err(error) => self.show_error(error.to_string(), cx),
        }
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let Some((text, routes)) = self.current_routes(cx) else {
            return;
        };
        let Some(entry) = entry_at(&routes.entries, &path) else {
            return;
        };
        if entry.is_branch() {
            self.show_error(BRANCH_ERROR.to_string(), cx);
            return;
        }
        let range = entry_lines(&text, entry);
        self.apply_edit(range, String::new(), cx);
        self.selected = None;
    }

    fn move_selected(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        if !self.can_move(offset) {
            return;
        }
        let Some((text, routes)) = self.current_routes(cx) else {
            return;
        };
        let Some((range, replacement)) = move_edit(&text, routes, &path, offset) else {
            return;
        };
        let Some((last, parent)) = path.split_last() else {
            return;
        };
        let Some(index) = last.checked_add_signed(offset) else {
            return;
        };
        let mut moved = parent.to_vec();
        moved.push(index);
        self.apply_edit(range, replacement, cx);
        self.selected = Some(moved);
    }

    /// Where the selected route starts in the code, which the code shows
    /// when the tab switches to it.
    fn selected_point(&self, cx: &App) -> Option<Point> {
        let (version, routes) = self.routes.as_ref()?;
        let buffer = self.buffer.read(cx);
        // Offsets from a tree of another version may point anywhere.
        if buffer.version() != *version {
            return None;
        }
        let entry = entry_at(&routes.entries, self.selected.as_deref()?)?;
        let snapshot = buffer.snapshot();
        Some(snapshot.offset_to_point(entry.range.start.min(snapshot.len())))
    }

    /// The routes in the order they show, each with its path and depth.
    fn visible_entries(&self) -> Vec<(Vec<usize>, usize, &RouteEntry)> {
        fn walk<'a>(
            entries: &'a [RouteEntry],
            parent: &[usize],
            rows: &mut Vec<(Vec<usize>, usize, &'a RouteEntry)>,
        ) {
            for (index, entry) in entries.iter().enumerate() {
                let mut path = parent.to_vec();
                path.push(index);
                rows.push((path.clone(), parent.len(), entry));
                walk(&entry.children, &path, rows);
            }
        }
        let mut rows = Vec::new();
        if let Some((_, routes)) = &self.routes {
            walk(&routes.entries, &[], &mut rows);
        }
        rows
    }

    /// The routes that match the search, with the blocks they are in and the
    /// routes inside them.
    fn shown_entries(&self, cx: &App) -> Vec<(Vec<usize>, usize, &RouteEntry)> {
        let rows = self.visible_entries();
        let query = self.search.read(cx).text(cx).trim().to_lowercase();
        if query.is_empty() {
            return rows;
        }
        let holds = |text: &str| text.to_lowercase().contains(&query);
        let matches = rows
            .iter()
            .filter(|(path, _, entry)| {
                holds(&entry.header)
                    || self.urls_of(path).is_some_and(|urls| {
                        urls.shown.as_deref().is_some_and(holds)
                            || urls.urls.iter().any(|url| {
                                holds(&url.path) || holds(&url.helper) || holds(&url.action)
                            })
                    })
            })
            .map(|(path, _, _)| path.clone())
            .collect::<Vec<_>>();
        rows.into_iter()
            .filter(|(path, _, _)| {
                matches
                    .iter()
                    .any(|matched| matched.starts_with(path) || path.starts_with(matched))
            })
            .collect()
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let rows = self
            .shown_entries(cx)
            .into_iter()
            .map(|(path, _, _)| path)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|selected| rows.iter().position(|path| path == selected));
        let index = match current {
            Some(index) => index
                .saturating_add_signed(offset)
                .min(rows.len().saturating_sub(1)),
            None if offset < 0 => rows.len() - 1,
            None => 0,
        };
        let path = rows.get(index).cloned();
        self.select(path, cx);
        self.scroll_handle.scroll_to_item(index);
    }

    /// Whether the selected route can move `offset` places among its
    /// siblings.
    fn can_move(&self, offset: isize) -> bool {
        let Some(((last, parent), (_, routes))) = self
            .selected
            .as_ref()
            .and_then(|path| path.split_last())
            .zip(self.routes.as_ref())
        else {
            return false;
        };
        let siblings = if parent.is_empty() {
            &routes.entries[..]
        } else {
            entry_at(&routes.entries, parent).map_or(&[][..], |entry| &entry.children[..])
        };
        // An `else` stays at the end of its `if`.
        let movable = |index: usize| siblings.get(index).is_some_and(|entry| !entry.is_branch());
        movable(*last)
            && last
                .checked_add_signed(offset)
                .is_some_and(|index| movable(index))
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
                Button::new("add-route", "Add Route")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text(
                        "Adds a route, such as resources :posts, inside the selected one or after it.",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.add_route(window, cx))),
            )
    }

    /// What the list offers while Ruby LSP can't read the routes: the code,
    /// and another try.
    fn render_failure_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_2()
            .child(
                Button::new("routes-show-code", "Show in Code")
                    .on_click(cx.listener(|this, _, window, cx| this.show_in_code(window, cx))),
            )
            .child(
                Button::new("routes-try-again", "Try Again").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.status = Status::Loading;
                        this.refresh(false, cx);
                        cx.notify();
                    },
                )),
            )
    }

    /// Selects the route at `path` and opens its menu at `position`.
    fn deploy_context_menu(
        &mut self,
        path: Vec<usize>,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(path), cx);
        let (can_move_up, can_move_down) = (self.can_move(-1), self.can_move(1));
        let is_branch = self
            .selected
            .as_deref()
            .zip(self.routes.as_ref())
            .and_then(|(path, (_, routes))| entry_at(&routes.entries, path))
            .is_some_and(RouteEntry::is_branch);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action_disabled_when(is_branch, "Edit…", EditRoute.boxed_clone())
                .action("Add Route…", AddRoute.boxed_clone())
                .separator()
                .action_disabled_when(!can_move_up, "Move Up", MoveRouteUp.boxed_clone())
                .action_disabled_when(!can_move_down, "Move Down", MoveRouteDown.boxed_clone())
                .separator()
                .action("Show in Code", ShowRouteInCode.boxed_clone())
                .separator()
                .action_disabled_when(is_branch, "Delete", DeleteRoute.boxed_clone())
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

    /// Shows the code in place of this visual editor, with the cursor on the
    /// selected route.
    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn render_row(
        &self,
        path: Vec<usize>,
        depth: usize,
        entry: &RouteEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors();
        let selected = self.selected.as_ref() == Some(&path);
        let details = entry
            .header
            .strip_prefix(&entry.keyword)
            .unwrap_or(&entry.header)
            .trim()
            .to_string();
        let icon = icon_for(&entry.keyword);
        let keyword = SharedString::from(entry.keyword.clone());
        h_flex()
            .id(SharedString::from(format!("route-{path:?}")))
            // Its details hide overflowing text, which would let the list
            // shrink it and stop scrolling before the last routes.
            .flex_none()
            .w_full()
            .gap_1p5()
            .py_0p5()
            .pr_2()
            .pl(px(8. + depth as f32 * 16.))
            .when(selected, |row| row.bg(colors.element_selected))
            .when(!selected, |row| {
                row.hover(|style| style.bg(colors.ghost_element_hover))
            })
            // A route dropped on another goes inside it or right after it,
            // which the accent line under it shows.
            .border_b_2()
            .border_color(gpui::transparent_black())
            .drag_over::<DraggedRoute>(|style, _, _, cx| {
                style
                    .bg(cx.theme().colors().drop_target_background)
                    .border_color(cx.theme().colors().text_accent)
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
            .on_click(cx.listener({
                let path = path.clone();
                move |this, event: &ClickEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.select(Some(path.clone()), cx);
                    if event.click_count() >= 2 {
                        this.edit_selected(window, cx);
                    }
                }
            }))
            .on_drag(
                DraggedRoute {
                    editor: cx.entity_id(),
                    path: path.clone(),
                },
                move |_, _, _, cx| {
                    cx.new(|_| DragPreview {
                        icon,
                        label: keyword.clone(),
                    })
                },
            )
            .on_drop(cx.listener(move |this, dragged: &DraggedRoute, _, cx| {
                // Its path is one in the file of the tab it came from.
                if dragged.editor == cx.entity_id() {
                    this.relocate(&dragged.path, &path, cx);
                }
            }))
            .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
            .child(
                Label::new(entry.keyword.clone())
                    .size(LabelSize::Small)
                    .buffer_font(cx),
            )
            .child(
                div().min_w_0().flex_1().overflow_x_hidden().child(
                    Label::new(details)
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .buffer_font(cx)
                        .truncate(),
                ),
            )
            .into_any_element()
    }

    fn urls_of(&self, path: &[usize]) -> Option<&EntryUrls> {
        self.routes.as_ref()?.1.urls.get(path)
    }

    /// The URLs the selected route answers, in the columns of Rails' routes
    /// page.
    fn render_urls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let path = self.selected.as_deref()?;
        let urls = self.urls_of(path)?;
        if urls.urls.is_empty() {
            let entry = entry_at(&self.routes.as_ref()?.1.entries, path)?;
            let reason = no_urls_reason(entry, &self.buffer.read(cx).text())?;
            return Some(
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .border_t_1()
                    .border_color(cx.theme().colors().border)
                    .bg(cx.theme().colors().panel_background)
                    .child(
                        Label::new(reason)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .into_any_element(),
            );
        }
        let colors = cx.theme().colors();
        let (border, border_variant, background) = (
            colors.border,
            colors.border_variant,
            colors.panel_background,
        );
        let table_row =
            |helper: AnyElement, verb: AnyElement, path: AnyElement, action: AnyElement| {
                h_flex()
                    .gap_3()
                    .px_2()
                    .py_0p5()
                    .border_b_1()
                    .border_color(border_variant)
                    .child(div().flex_1().min_w_0().overflow_x_hidden().child(helper))
                    .child(div().w(px(90.)).flex_none().child(verb))
                    .child(div().flex_1().min_w_0().overflow_x_hidden().child(path))
                    .child(div().flex_1().min_w_0().overflow_x_hidden().child(action))
            };
        let heading = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        let cell = |text: String, color: Color, cx: &App| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(color)
                .buffer_font(cx)
                .truncate()
                .into_any_element()
        };
        Some(
            v_flex()
                .id("urls")
                .flex_none()
                .max_h(px(220.))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(border)
                .bg(background)
                .child(table_row(
                    heading("Helper"),
                    heading("HTTP Verb"),
                    heading("Path"),
                    heading("Controller#Action"),
                ))
                .children(urls.urls.iter().map(|url| {
                    table_row(
                        cell(url.helper.clone(), Color::Default, cx),
                        cell(url.verb.clone(), Color::Muted, cx),
                        cell(url.path.clone(), Color::Accent, cx),
                        cell(url.action.clone(), Color::Default, cx),
                    )
                }))
                .into_any_element(),
        )
    }
}

impl EventEmitter<ItemEvent> for RoutesEditor {}

impl Focusable for RoutesEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for RoutesEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .file()
            .map(|file| file.file_name(cx).to_string())
            .unwrap_or_else(|| "routes.rb".to_string())
            .into()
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

impl Render for RoutesEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsRoutesEditor");
        // Keys such as Backspace act on the selected route only while the
        // search isn't being typed in.
        if !self.search.focus_handle(cx).contains_focused(window, cx) {
            key_context.add("not_editing");
        }
        let rows = self
            .shown_entries(cx)
            .into_iter()
            .map(|(path, depth, entry)| (path, depth, entry.clone()))
            .collect::<Vec<_>>();
        let searching = !self.search.read(cx).is_empty(cx);
        let message: Option<SharedString> = match &self.status {
            Status::Loading if self.routes.is_none() => Some("Reading the routes…".into()),
            Status::WaitingForServer => Some("Waiting for Ruby LSP to start for this file…".into()),
            Status::Failed(error) => Some(error.clone()),
            _ if rows.is_empty() && searching => Some("No routes match the search.".into()),
            _ if rows.is_empty() && self.routes.is_some() => {
                Some("No routes yet. Use Add Route to add one.".into())
            }
            _ => None,
        };
        let failed = matches!(self.status, Status::Failed(_));
        let rows = rows
            .into_iter()
            .map(|(path, depth, entry)| self.render_row(path, depth, &entry, cx))
            .collect::<Vec<_>>();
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
                cx.listener(|this, _: &EditRoute, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &AddRoute, window, cx| this.add_route(window, cx)))
            .on_action(cx.listener(|this, _: &MoveRouteUp, _, cx| this.move_selected(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveRouteDown, _, cx| this.move_selected(1, cx)))
            .on_action(cx.listener(|this, _: &DeleteRoute, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowRouteInCode, window, cx| this.show_in_code(window, cx)),
            )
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
            .child(self.render_toolbar(cx))
            // The scrollbar goes on a wrapper rather than on the list: on the
            // list it would scroll with the rows and count toward their height.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("structure")
                            .size_full()
                            .py_1()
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
                            })
                            .when(failed, |list| list.child(self.render_failure_actions(cx))),
                    )
                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
            )
            .children(self.render_urls(cx))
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

    const TEXT: &str = "Rails.application.routes.draw do
  resources :posts, only: %i[index show], shallow: true do
  end
  get \"up\" => \"rails/health#show\", as: :health
  namespace :admin
end
";

    /// What Ruby LSP prints for `TEXT`, without the fields the editor
    /// doesn't read.
    const AST: &str = r#"@ ProgramNode (location: (1,0)-(6,3))
└── statements:
    @ StatementsNode (location: (1,0)-(6,3))
    └── body: (length: 1)
        └── @ CallNode (location: (1,0)-(6,3))
            ├── receiver:
            │   @ CallNode (location: (1,0)-(1,24))
            │   ├── receiver:
            │   │   @ CallNode (location: (1,0)-(1,17))
            │   │   ├── receiver:
            │   │   │   @ ConstantReadNode (location: (1,0)-(1,5))
            │   │   │   └── name: :Rails
            │   │   ├── name: :application
            │   │   ├── message_loc: (1,6)-(1,17) = "application"
            │   │   ├── arguments: ∅
            │   │   └── block: ∅
            │   ├── name: :routes
            │   ├── message_loc: (1,18)-(1,24) = "routes"
            │   ├── arguments: ∅
            │   └── block: ∅
            ├── name: :draw
            ├── message_loc: (1,25)-(1,29) = "draw"
            ├── arguments: ∅
            └── block:
                @ BlockNode (location: (1,30)-(6,3))
                ├── body:
                │   @ StatementsNode (location: (2,2)-(5,18))
                │   └── body: (length: 3)
                │       ├── @ CallNode (location: (2,2)-(3,5))
                │       │   ├── receiver: ∅
                │       │   ├── name: :resources
                │       │   ├── message_loc: (2,2)-(2,11) = "resources"
                │       │   ├── arguments:
                │       │   │   @ ArgumentsNode (location: (2,12)-(2,55))
                │       │   │   └── arguments: (length: 2)
                │       │   │       ├── @ SymbolNode (location: (2,12)-(2,18))
                │       │   │       │   ├── opening_loc: (2,12)-(2,13) = ":"
                │       │   │       └── @ KeywordHashNode (location: (2,20)-(2,55))
                │       │   │           └── elements: (length: 2)
                │       │   │               ├── @ AssocNode (location: (2,20)-(2,40))
                │       │   │               │   ├── key:
                │       │   │               │   │   @ SymbolNode (location: (2,20)-(2,25))
                │       │   │               │   │   ├── closing_loc: (2,24)-(2,25) = ":"
                │       │   │               │   ├── value:
                │       │   │               │   │   @ ArrayNode (location: (2,26)-(2,40))
                │       │   │               │   │   ├── elements: (length: 2)
                │       │   │               │   │   │   ├── @ SymbolNode (location: (2,29)-(2,34))
                │       │   │               │   │   │   └── @ SymbolNode (location: (2,35)-(2,39))
                │       │   │               │   │   ├── opening_loc: (2,26)-(2,29) = "%i["
                │       │   │               │   │   └── closing_loc: (2,39)-(2,40) = "]"
                │       │   │               └── @ AssocNode (location: (2,42)-(2,55))
                │       │   │                   ├── key:
                │       │   │                   │   @ SymbolNode (location: (2,42)-(2,50))
                │       │   │                   │   ├── closing_loc: (2,49)-(2,50) = ":"
                │       │   │                   ├── value:
                │       │   │                   │   @ TrueNode (location: (2,51)-(2,55))
                │       │   └── block:
                │       │       @ BlockNode (location: (2,56)-(3,5))
                │       │       ├── body: ∅
                │       │       ├── opening_loc: (2,56)-(2,58) = "do"
                │       │       └── closing_loc: (3,2)-(3,5) = "end"
                │       ├── @ CallNode (location: (4,2)-(4,46))
                │       │   ├── receiver: ∅
                │       │   ├── name: :get
                │       │   ├── message_loc: (4,2)-(4,5) = "get"
                │       │   ├── arguments:
                │       │   │   @ ArgumentsNode (location: (4,6)-(4,46))
                │       │   │   └── arguments: (length: 1)
                │       │   │       └── @ KeywordHashNode (location: (4,6)-(4,46))
                │       │   │           └── elements: (length: 2)
                │       │   │               ├── @ AssocNode (location: (4,6)-(4,33))
                │       │   │               │   ├── key:
                │       │   │               │   │   @ StringNode (location: (4,6)-(4,10))
                │       │   │               │   │   ├── opening_loc: (4,6)-(4,7) = "\""
                │       │   │               │   │   ├── closing_loc: (4,9)-(4,10) = "\""
                │       │   │               │   ├── value:
                │       │   │               │   │   @ StringNode (location: (4,14)-(4,33))
                │       │   │               │   │   ├── opening_loc: (4,14)-(4,15) = "\""
                │       │   │               │   │   ├── closing_loc: (4,32)-(4,33) = "\""
                │       │   │               └── @ AssocNode (location: (4,35)-(4,46))
                │       │   │                   ├── key:
                │       │   │                   │   @ SymbolNode (location: (4,35)-(4,38))
                │       │   │                   │   ├── closing_loc: (4,37)-(4,38) = ":"
                │       │   │                   ├── value:
                │       │   │                   │   @ SymbolNode (location: (4,39)-(4,46))
                │       │   │                   │   ├── opening_loc: (4,39)-(4,40) = ":"
                │       │   └── block: ∅
                │       └── @ CallNode (location: (5,2)-(5,18))
                │           ├── receiver: ∅
                │           ├── name: :namespace
                │           ├── message_loc: (5,2)-(5,11) = "namespace"
                │           ├── arguments:
                │           │   @ ArgumentsNode (location: (5,12)-(5,18))
                │           │   └── arguments: (length: 1)
                │           │       └── @ SymbolNode (location: (5,12)-(5,18))
                │           │           ├── opening_loc: (5,12)-(5,13) = ":"
                │           └── block: ∅
                ├── opening_loc: (1,30)-(1,32) = "do"
                └── closing_loc: (6,0)-(6,3) = "end"
"#;

    fn routes() -> RoutesFile {
        routes_from_syntax_tree(AST, TEXT).expect("the tree fits the text")
    }

    fn apply(text: &str, edits: Vec<(Range<usize>, String)>) -> String {
        let mut text = text.to_string();
        for (range, replacement) in edits.into_iter().rev() {
            text.replace_range(range, &replacement);
        }
        text
    }

    fn set(path: &[usize], label: &str, value: &str) -> String {
        let routes = routes();
        let entry = entry_at(&routes.entries, path).expect("the route exists");
        let property = properties(entry, TEXT)
            .into_iter()
            .find(|property| property.label() == label)
            .expect("the property is listed");
        let edit = property_edit(TEXT, entry, &property, value).expect("the value changes");
        apply(TEXT, vec![edit])
    }

    fn line(text: &str, number: usize) -> &str {
        text.lines().nth(number - 1).unwrap_or_default()
    }

    #[test]
    fn test_routes_from_syntax_tree() {
        let routes = routes();
        let keywords = routes
            .entries
            .iter()
            .map(|entry| entry.keyword.as_str())
            .collect::<Vec<_>>();
        assert_eq!(keywords, ["resources", "get", "namespace"]);
        assert_eq!(
            routes.entries[0].header,
            "resources :posts, only: %i[index show], shallow: true"
        );
        assert!(routes.entries[0].has_block());
        assert!(!routes.entries[2].has_block());
        assert_eq!(
            routes
                .draw_block
                .as_ref()
                .map(|(_, indent)| indent.as_str()),
            Some("  ")
        );
    }

    #[test]
    fn test_stale_syntax_tree() {
        let renamed = TEXT.replace("resources :posts", "resource :posts");
        assert_eq!(routes_from_syntax_tree(AST, &renamed), None);
        let shorter = TEXT.replace("namespace :admin\n", "");
        assert_eq!(routes_from_syntax_tree(AST, &shorter), None);
        // Every statement still ends between words, but the strings moved.
        let spaced = TEXT.replace("get \"up\"", "get  \"up\"");
        assert_eq!(routes_from_syntax_tree(AST, &spaced), None);
    }

    const CONDITIONAL_TEXT: &str = include_str!("../test_data/conditional_routes.rb");
    const CONDITIONAL_AST: &str = include_str!("../test_data/conditional_routes.ast");

    /// The dialog's values for `properties` as they are, with `changes`.
    fn dialog_values(
        properties: &[Property],
        changes: &[(&'static str, OptionValue)],
    ) -> OptionValues {
        let mut values = properties
            .iter()
            .map(|property| {
                let value = match property.kind {
                    PropertyKind::Boolean => OptionValue::Switch(property.display == "true"),
                    PropertyKind::Choice(_) if property.display.is_empty() => {
                        OptionValue::Choice(NOT_SET.to_string())
                    }
                    PropertyKind::Choice(_) => OptionValue::Choice(property.display.clone()),
                    _ => OptionValue::Text(property.display.clone()),
                };
                (property.name, value)
            })
            .collect::<Vec<_>>();
        for (name, change) in changes {
            match values.iter_mut().find(|(key, _)| key == name) {
                Some((_, value)) => *value = change.clone(),
                None => values.push((name, change.clone())),
            }
        }
        OptionValues(values)
    }

    fn edited(entry: &RouteEntry, changes: &[(&'static str, OptionValue)]) -> String {
        let properties = editable_properties(entry, CONDITIONAL_TEXT);
        let values = dialog_values(&properties, changes);
        edited_header(CONDITIONAL_TEXT, entry, &properties, &values)
    }

    #[test]
    fn test_conditional_routes() {
        let routes = routes_from_syntax_tree(CONDITIONAL_AST, CONDITIONAL_TEXT)
            .expect("the tree fits the text");
        let keywords = routes
            .entries
            .iter()
            .map(|entry| entry.keyword.as_str())
            .collect::<Vec<_>>();
        assert_eq!(keywords, ["root", "mount", "if", "scope"]);

        let mount = &routes.entries[1];
        assert_eq!(
            mount.header,
            "mount Letter::Engine, at: \"/letters\" if Rails.env.development?"
        );
        assert!(CONDITIONAL_TEXT[mount.range.clone()].ends_with("development?"));
        assert_eq!(
            edited(mount, &[("at", OptionValue::Text("/mail".to_string()))]),
            "mount Letter::Engine, at: \"/mail\""
        );
        assert_eq!(
            routes
                .urls
                .get(&vec![1])
                .and_then(|urls| urls.shown.clone()),
            Some("/letters".to_string())
        );

        let condition = &routes.entries[2];
        let children = condition
            .children
            .iter()
            .map(|entry| entry.keyword.as_str())
            .collect::<Vec<_>>();
        assert_eq!(children, ["get", "else"]);
        assert!(condition.children[1].is_branch());
        assert_eq!(
            condition.children[1].children[0].header,
            "get \"b\", to: \"b#show\""
        );
        let insertion = insert_edit(
            CONDITIONAL_TEXT,
            &routes,
            &InsertTarget::Inside(vec![2]),
            "get \"c\"",
        )
        .expect("it can be added");
        let text = apply(CONDITIONAL_TEXT, vec![(insertion.range, insertion.text)]);
        assert_eq!(line(&text, 6), "    get \"c\"");
        assert_eq!(line(&text, 7), "  else");
    }

    #[test]
    fn test_edit_option_written_main_values() {
        let routes = routes_from_syntax_tree(CONDITIONAL_AST, CONDITIONAL_TEXT)
            .expect("the tree fits the text");
        let root = &routes.entries[0];
        let to = properties(root, CONDITIONAL_TEXT)
            .into_iter()
            .find(|property| property.name == "to")
            .expect("root shows where it goes");
        assert_eq!(to.display, "home#index");
        assert_eq!(
            edited(root, &[("to", OptionValue::Text("pages#home".to_string()))]),
            "root to: \"pages#home\""
        );

        let scope = &routes.entries[3];
        assert_eq!(
            edited(
                scope,
                &[
                    ("module", OptionValue::Text(String::new())),
                    ("as", OptionValue::Text(String::new())),
                ],
            ),
            "scope path: \"x\""
        );
        assert_eq!(
            edited(
                scope,
                &[
                    ("as", OptionValue::Text(String::new())),
                    ("path", OptionValue::Text(String::new())),
                ],
            ),
            "scope module: \"admin\""
        );
    }

    #[test]
    fn test_properties() {
        let routes = routes();
        let rows = properties(&routes.entries[0], TEXT);
        let shown = |label: &str| {
            rows.iter()
                .find(|row| row.label() == label)
                .map(|row| (row.display.clone(), row.is_set()))
        };
        assert_eq!(shown("method"), Some(("resources".to_string(), true)));
        assert_eq!(shown("names"), Some(("posts".to_string(), true)));
        assert_eq!(shown("only"), Some(("index, show".to_string(), true)));
        assert_eq!(shown("shallow"), Some(("true".to_string(), true)));
        assert_eq!(shown("except"), Some((String::new(), false)));

        let rows = properties(&routes.entries[1], TEXT);
        let labels = rows.iter().map(Property::label).collect::<Vec<_>>();
        assert_eq!(
            labels.iter().filter(|label| label.as_ref() == "to").count(),
            1,
            "{labels:?}"
        );
        let to = rows.iter().find(|row| row.label().as_ref() == "to");
        assert_eq!(
            to.map(|row| row.display.as_str()),
            Some("rails/health#show")
        );
        let name = rows.iter().find(|row| row.label().as_ref() == "as");
        assert_eq!(name.map(|row| row.display.as_str()), Some("health"));
    }

    #[test]
    fn test_property_edits() {
        assert_eq!(
            line(&set(&[0], "only", "index show new"), 2),
            "  resources :posts, only: %i[index show new], shallow: true do"
        );
        assert_eq!(
            line(&set(&[0], "shallow", "false"), 2),
            "  resources :posts, only: %i[index show] do"
        );
        assert_eq!(
            line(&set(&[0], "only", ""), 2),
            "  resources :posts, shallow: true do"
        );
        assert_eq!(
            line(&set(&[0], "path", "articles"), 2),
            "  resources :posts, only: %i[index show], shallow: true, path: \"articles\" do"
        );
        assert_eq!(
            line(&set(&[0], "names", "articles, comments"), 2),
            "  resources :articles, :comments, only: %i[index show], shallow: true do"
        );
        assert_eq!(
            line(&set(&[0], "method", "resource"), 2),
            "  resource :posts, only: %i[index show], shallow: true do"
        );
        assert_eq!(
            line(&set(&[1], "to", "health#show"), 4),
            "  get \"up\" => \"health#show\", as: :health"
        );
        assert_eq!(
            line(&set(&[2], "path", "control"), 5),
            "  namespace :admin, path: \"control\""
        );
        assert_eq!(line(&set(&[2], "name", "staff"), 5), "  namespace :staff");
    }

    #[test]
    fn test_edit_dialog() {
        let routes = routes();
        let resources = &routes.entries[0];
        let properties = editable_properties(resources, TEXT);
        let unchanged = OptionValues(vec![
            ("method", OptionValue::Choice("resources".to_string())),
            ("names", OptionValue::Text("posts".to_string())),
            ("only", OptionValue::Text("index show".to_string())),
            ("shallow", OptionValue::Switch(true)),
        ]);
        assert_eq!(
            edited_header(TEXT, resources, &properties, &unchanged),
            "resources :posts, only: %i[index show], shallow: true"
        );

        let changed = OptionValues(vec![
            ("method", OptionValue::Choice("resources".to_string())),
            ("names", OptionValue::Text("articles".to_string())),
            ("only", OptionValue::Text(String::new())),
            ("shallow", OptionValue::Switch(false)),
            ("path", OptionValue::Text("posts".to_string())),
            ("param", OptionValue::Text("slug".to_string())),
        ]);
        assert_eq!(
            edited_header(TEXT, resources, &properties, &changed),
            "resources :articles, path: \"posts\", param: :slug"
        );

        let namespace = &routes.entries[2];
        let properties = editable_properties(namespace, TEXT);
        let values = OptionValues(vec![
            ("name", OptionValue::Text("admin".to_string())),
            ("path", OptionValue::Text("staff".to_string())),
            ("as", OptionValue::Text("staff".to_string())),
        ]);
        assert_eq!(
            edited_header(TEXT, namespace, &properties, &values),
            "namespace :admin, path: \"staff\", as: :staff"
        );
        assert!(edit_spec(namespace, TEXT).is_some());
    }

    #[test]
    fn test_add_route() {
        let routes = routes();
        let insertion = insert_edit(TEXT, &routes, &InsertTarget::End, "resources :items")
            .expect("it can be added");
        let text = apply(TEXT, vec![(insertion.range, insertion.text)]);
        assert_eq!(line(&text, 6), "  resources :items");
        assert_eq!(line(&text, 7), "end");
        assert!(text[insertion.statement_start..].starts_with("resources :items"));

        let insertion = insert_edit(
            TEXT,
            &routes,
            &InsertTarget::Inside(vec![0]),
            "namespace :admin do\nend",
        )
        .expect("it can be added");
        let text = apply(TEXT, vec![(insertion.range, insertion.text)]);
        assert_eq!(line(&text, 3), "    namespace :admin do");
        assert_eq!(line(&text, 4), "    end");
        assert_eq!(line(&text, 5), "  end");

        // Without Ruby LSP, a route goes before the `end` of the routes.
        let insertion = fallback_insertion(TEXT, "namespace :api do\nend");
        let text = apply(TEXT, vec![(insertion.range, insertion.text)]);
        assert_eq!(line(&text, 6), "  namespace :api do");
        assert_eq!(line(&text, 7), "  end");
        assert_eq!(line(&text, 8), "end");
        assert!(text[insertion.statement_start..].starts_with("namespace :api"));
    }

    #[test]
    fn test_add_route_dialog() {
        let spec = add_route_spec();
        let kinds = declarations::route_declarations().count();
        assert!(kinds > 1);
        assert!(spec.fields.len() > kinds);
        assert_eq!(spec.title.as_ref(), "Add Route");
        assert_eq!(spec.run_label, "Add");
        assert_eq!(property_title("as"), "Helper name");
        assert_eq!(property_title("method"), "Verb");
    }

    #[test]
    fn test_relocate() {
        let routes = routes();
        let (edits, statement_start) =
            relocate_edit(TEXT, &routes, &[2], &InsertTarget::Inside(vec![0]))
                .expect("it can move");
        let text = apply(TEXT, edits);
        assert_eq!(
            text,
            "Rails.application.routes.draw do
  resources :posts, only: %i[index show], shallow: true do
    namespace :admin
  end
  get \"up\" => \"rails/health#show\", as: :health
end
"
        );
        assert!(text[statement_start..].starts_with("namespace :admin"));

        let (edits, _) =
            relocate_edit(TEXT, &routes, &[0], &InsertTarget::After(vec![2])).expect("it can move");
        let text = apply(TEXT, edits);
        assert_eq!(
            line(&text, 2),
            "  get \"up\" => \"rails/health#show\", as: :health"
        );
        assert_eq!(
            line(&text, 4),
            "  resources :posts, only: %i[index show], shallow: true do"
        );
        assert_eq!(line(&text, 5), "  end");
    }

    #[test]
    fn test_move_edit() {
        let routes = routes();
        let (range, replacement) = move_edit(TEXT, &routes, &[2], -1).expect("it can move");
        let text = apply(TEXT, vec![(range, replacement)]);
        assert_eq!(line(&text, 4), "  namespace :admin");
        assert_eq!(
            line(&text, 5),
            "  get \"up\" => \"rails/health#show\", as: :health"
        );
        assert_eq!(move_edit(TEXT, &routes, &[2], 1), None);
    }

    #[test]
    fn test_delete_takes_comments() {
        let text = TEXT.replace("  namespace", "  # Staff only\n  namespace");
        let starts = line_starts(&text);
        let start = text.find("namespace").unwrap_or_default();
        let entry = RouteEntry {
            keyword: "namespace".to_string(),
            keyword_range: start..start + 9,
            header: "namespace :admin".to_string(),
            header_range: start..start + "namespace :admin".len(),
            range: start..start + "namespace :admin".len(),
            arguments: RouteArguments::default(),
            block_end_line: None,
            children: Vec::new(),
        };
        let lines = entry_lines(&text, &entry);
        assert_eq!(lines.start, line_start(&starts, start - 3));
        assert_eq!(&text[lines], "  # Staff only\n  namespace :admin\n");
    }

    #[test]
    fn test_urls() {
        let routes = routes();
        let urls = |path: &[usize]| {
            routes
                .urls
                .get(path)
                .map(|urls| {
                    urls.urls
                        .iter()
                        .map(|url| format!("{} {} {}", url.verb, url.path, url.action))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        assert_eq!(
            urls(&[0]),
            ["GET /posts posts#index", "GET /posts/:id posts#show"]
        );
        assert_eq!(urls(&[1]), ["GET /up rails/health#show"]);
        assert_eq!(
            routes
                .urls
                .get(&vec![2])
                .and_then(|urls| urls.shown.clone()),
            Some("/admin".to_string())
        );

        let scope = UrlScope {
            prefix: "/admin".to_string(),
            module: "admin/".to_string(),
            name_prefix: "admin_".to_string(),
            resource: None,
            place: None,
        };
        let helpers = |path: &[usize]| {
            routes
                .urls
                .get(path)
                .map(|urls| {
                    urls.urls
                        .iter()
                        .map(|url| url.helper.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        assert_eq!(helpers(&[0]), ["posts_path", "post_path"]);
        assert_eq!(helpers(&[1]), ["health_path"]);

        let (in_admin, inner) = entry_urls(&routes.entries[0], &scope, TEXT);
        assert_eq!(
            in_admin
                .urls
                .iter()
                .map(|url| url.helper.as_str())
                .collect::<Vec<_>>(),
            ["admin_posts_path", "admin_post_path"]
        );
        assert_eq!(inner.name_prefix, "admin_post_");
        assert_eq!(inner.prefix, "/admin/posts/:post_id");
        assert_eq!(
            inner.resource.map(|resource| resource.controller),
            Some("admin/posts".to_string())
        );
        assert_eq!(singular("categories"), "category");
        assert_eq!(singular("addresses"), "address");
        assert_eq!(join_path("", ""), "/");
    }

    #[test]
    fn test_path_of_entry_at() {
        let routes = routes();
        let namespace_start = TEXT.find("namespace").unwrap_or_default();
        assert_eq!(
            path_of_entry_at(&routes.entries, namespace_start),
            Some(vec![2])
        );
        assert_eq!(
            path_of_entry_at(&routes.entries, namespace_start - 2),
            Some(vec![2])
        );
    }
}
