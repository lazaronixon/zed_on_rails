//! A visual editor of the files that are a list of names, a row each, edited
//! in place: the `filter_parameters` of
//! `config/initializers/filter_parameter_logging.rb`, which Rails filters
//! from its logs, and the advisories `config/bundler-audit.yml` ignores.
//! Only the name's own code changes, so the files' comments stay as they are.

use std::ops::Range;

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, KeyContext, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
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

use crate::database_editor::{display_value, yaml_scalar};

actions!(
    list_editor,
    [
        /// Starts editing the selected name in its row.
        EditItem,
        /// Deletes the selected name from the list.
        DeleteItem,
        /// Shows the code, with the cursor on the selected name.
        ShowItemInCode,
    ]
);

const NAME_COLUMN_WIDTH: Pixels = px(320.);

// The files

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListFile {
    FilterParameters,
    BundlerAudit,
}

/// A name of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ListItem {
    /// Its code in the file.
    range: Range<usize>,
    name: String,
    /// Whether it's a name the row can change, rather than code.
    editable: bool,
    /// What the row says of it.
    note: String,
}

impl ListFile {
    fn path(self) -> &'static str {
        match self {
            ListFile::FilterParameters => "config/initializers/filter_parameter_logging.rb",
            ListFile::BundlerAudit => "config/bundler-audit.yml",
        }
    }

    fn file_name(self) -> &'static str {
        self.path().rsplit('/').next().unwrap_or(self.path())
    }

    fn summary(self) -> &'static str {
        match self {
            ListFile::FilterParameters => {
                "Rails filters from its logs every parameter whose name contains one of these."
            }
            ListFile::BundlerAudit => {
                "bin/bundler-audit doesn't report these advisories, which don't apply to the app."
            }
        }
    }

    fn titles(self) -> [&'static str; 2] {
        match self {
            ListFile::FilterParameters => ["Name", "Filters"],
            ListFile::BundlerAudit => ["Advisory", "Effect"],
        }
    }

    fn add_label(self) -> &'static str {
        match self {
            ListFile::FilterParameters => "Add Parameter",
            ListFile::BundlerAudit => "Add Advisory",
        }
    }

    fn add_tooltip(self) -> &'static str {
        match self {
            ListFile::FilterParameters => "Adds a name to filter from the logs, such as token.",
            ListFile::BundlerAudit => "Ignores an advisory, such as CVE-2024-12345.",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            ListFile::FilterParameters => "token",
            ListFile::BundlerAudit => "CVE-2024-12345",
        }
    }

    fn empty_message(self) -> &'static str {
        match self {
            ListFile::FilterParameters => {
                "No parameters filtered yet. Use Add Parameter to add one."
            }
            ListFile::BundlerAudit => "No advisories ignored yet. Use Add Advisory to add one.",
        }
    }

    fn unreadable_message(self) -> &'static str {
        match self {
            ListFile::FilterParameters => {
                "The file sets filter_parameters in a way the visual editor can't show. Switch to Code to change it."
            }
            ListFile::BundlerAudit => {
                "The file's ignore list is written in a way the visual editor can't show. Switch to Code to change it."
            }
        }
    }

    /// The names of the list, or `None` when the file has it in a form
    /// the editor can't change.
    fn items(self, text: &str) -> Option<Vec<ListItem>> {
        match self {
            ListFile::FilterParameters => match parse_filter_list(text) {
                Some(list) => Some(
                    list.parameters
                        .into_iter()
                        .map(|parameter| ListItem {
                            note: match parameter.kind {
                                ParameterKind::Symbol | ParameterKind::String => {
                                    format!("Names that contain {}", parameter.name)
                                }
                                ParameterKind::Regexp => "Names the pattern matches".to_string(),
                                ParameterKind::Code => {
                                    "Code. Switch to Code to change it.".to_string()
                                }
                            },
                            editable: parameter.kind != ParameterKind::Code,
                            range: parameter.range,
                            name: parameter.name,
                        })
                        .collect(),
                ),
                None if text.contains("filter_parameters") => None,
                None => Some(Vec::new()),
            },
            ListFile::BundlerAudit => Some(
                parse_ignore_list(text)?
                    .items
                    .into_iter()
                    .map(|item| ListItem {
                        range: item.value,
                        name: item.name,
                        editable: true,
                        note: "Not reported".to_string(),
                    })
                    .collect(),
            ),
        }
    }

    fn edit(self, text: &str, index: usize, name: &str) -> Option<(Range<usize>, String)> {
        match self {
            ListFile::FilterParameters => parameter_edit(&parse_filter_list(text)?, index, name),
            ListFile::BundlerAudit => {
                let item = parse_ignore_list(text)?.items.into_iter().nth(index)?;
                let old = text.get(item.value.clone())?;
                Some((item.value, yaml_scalar(name, Some(old))))
            }
        }
    }

    fn deletion(self, text: &str, index: usize) -> Option<Range<usize>> {
        match self {
            ListFile::FilterParameters => parameter_deletion(&parse_filter_list(text)?, index),
            ListFile::BundlerAudit => Some(parse_ignore_list(text)?.items.get(index)?.line.clone()),
        }
    }

    fn addition(self, text: &str, name: &str) -> Option<(Range<usize>, String)> {
        match self {
            ListFile::FilterParameters => {
                let list = parse_filter_list(text);
                if list.is_none() && text.contains("filter_parameters") {
                    return None;
                }
                Some(parameter_addition(text, list.as_ref(), name))
            }
            ListFile::BundlerAudit => Some(ignore_addition(text, &parse_ignore_list(text)?, name)),
        }
    }
}

fn list_file(path: &str) -> Option<ListFile> {
    [ListFile::FilterParameters, ListFile::BundlerAudit]
        .into_iter()
        .find(|file| path == file.path() || path.ends_with(&format!("/{}", file.path())))
}

/// A line break for code appended at the end of `text`, when it has none.
fn line_break_before_end(text: &str) -> &'static str {
    if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    }
}

// filter_parameter_logging.rb

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParameterKind {
    Symbol,
    String,
    Regexp,
    /// Code such as a lambda, which only the code changes.
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Parameter {
    /// Its code in the file.
    range: Range<usize>,
    /// What it shows as: a symbol or string without its punctuation.
    name: String,
    kind: ParameterKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FilterList {
    /// Between the list's brackets.
    inside: Range<usize>,
    parameters: Vec<Parameter>,
}

/// The `filter_parameters` list the file adds to or sets, if it has one.
fn parse_filter_list(text: &str) -> Option<FilterList> {
    let mut search_from = 0;
    let open = loop {
        let found = search_from + text.get(search_from..)?.find("filter_parameters")?;
        search_from = found + "filter_parameters".len();
        let line_start = text[..found].rfind('\n').map_or(0, |index| index + 1);
        if text[line_start..found].contains('#') {
            continue;
        }
        let rest = text[search_from..].trim_start();
        let Some(rest) = rest
            .strip_prefix("+=")
            .or_else(|| rest.strip_prefix("="))
            .map(str::trim_start)
        else {
            continue;
        };
        if rest.starts_with('[') {
            break text.len() - rest.len();
        }
    };
    let start = open + 1;
    let mut parameters = Vec::new();
    let mut depth = 0usize;
    let mut item_start: Option<usize> = None;
    let mut characters = text[start..].char_indices().peekable();
    let mut close = None;
    while let Some((relative, character)) = characters.next() {
        let offset = start + relative;
        match character {
            '#' => {
                // A comment runs to the end of its line.
                while characters.next_if(|(_, next)| *next != '\n').is_some() {}
                continue;
            }
            '"' | '\'' => {
                item_start.get_or_insert(offset);
                let mut escaped = false;
                for (_, next) in characters.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if next == '\\' {
                        escaped = true;
                    } else if next == character {
                        break;
                    }
                }
                continue;
            }
            '/' if item_start.is_none() => {
                item_start = Some(offset);
                let mut escaped = false;
                for (_, next) in characters.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if next == '\\' {
                        escaped = true;
                    } else if next == '/' {
                        break;
                    }
                }
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | '}' => depth = depth.saturating_sub(1),
            ']' if depth == 0 => {
                close = Some(offset);
                break;
            }
            ']' => depth -= 1,
            ',' if depth == 0 => {
                if let Some(item_start) = item_start.take() {
                    parameters.push(parameter(text, item_start..offset));
                }
                continue;
            }
            _ => {}
        }
        if !character.is_whitespace() {
            item_start.get_or_insert(offset);
        }
    }
    let close = close?;
    if let Some(item_start) = item_start {
        parameters.push(parameter(text, item_start..close));
    }
    Some(FilterList {
        inside: start..close,
        parameters,
    })
}

fn parameter(text: &str, range: Range<usize>) -> Parameter {
    let code = text[range.clone()].trim_end();
    let range = range.start..range.start + code.len();
    let unquoted = |quoted: &str| {
        let quote = quoted.chars().next()?;
        quoted
            .strip_prefix(quote)?
            .strip_suffix(quote)
            .map(str::to_string)
    };
    let (kind, name) = if let Some(symbol) = code.strip_prefix(':') {
        match unquoted(symbol) {
            Some(name) => (ParameterKind::Symbol, name),
            None => (ParameterKind::Symbol, symbol.to_string()),
        }
    } else if code.starts_with(['"', '\'']) {
        match unquoted(code) {
            Some(name) => (ParameterKind::String, name),
            None => (ParameterKind::Code, code.to_string()),
        }
    } else if code.starts_with('/') {
        (ParameterKind::Regexp, code.to_string())
    } else {
        (ParameterKind::Code, code.to_string())
    };
    Parameter { range, name, kind }
}

/// The code of a name typed in: a symbol when it can be one, else a string.
/// A name typed with its own punctuation, such as `/\Apin\z/`, stays as typed.
fn parameter_code(name: &str) -> String {
    let name = name.trim();
    if name.starts_with([':', '"', '\'', '/']) {
        return name.to_string();
    }
    let is_identifier = name
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    if is_identifier {
        format!(":{name}")
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn parameter_edit(list: &FilterList, index: usize, name: &str) -> Option<(Range<usize>, String)> {
    let parameter = list.parameters.get(index)?;
    Some((parameter.range.clone(), parameter_code(name)))
}

fn parameter_deletion(list: &FilterList, index: usize) -> Option<Range<usize>> {
    let parameter = list.parameters.get(index)?;
    if let Some(next) = list.parameters.get(index + 1) {
        return Some(parameter.range.start..next.range.start);
    }
    match index
        .checked_sub(1)
        .and_then(|previous| list.parameters.get(previous))
    {
        Some(previous) => Some(previous.range.end..parameter.range.end),
        None => Some(list.inside.clone()),
    }
}

/// The edit that adds `name` at the end of the list, or that adds the list
/// to the file when it has none.
fn parameter_addition(text: &str, list: Option<&FilterList>, name: &str) -> (Range<usize>, String) {
    let code = parameter_code(name);
    match list {
        Some(list) => match list.parameters.last() {
            Some(last) => (last.range.end..last.range.end, format!(", {code}")),
            None => (list.inside.clone(), code),
        },
        None => (
            text.len()..text.len(),
            format!(
                "{}Rails.application.config.filter_parameters += [\n  {code}\n]\n",
                line_break_before_end(text)
            ),
        ),
    }
}

// bundler-audit.yml

#[derive(Clone, Debug, PartialEq, Eq)]
struct IgnoredAdvisory {
    /// Its value after the dash.
    value: Range<usize>,
    /// Its whole line, line break included.
    line: Range<usize>,
    dash_indent: usize,
    name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct IgnoreList {
    /// The end of the `ignore:` line, line break included, when it has one.
    key_end: Option<usize>,
    items: Vec<IgnoredAdvisory>,
}

/// The `ignore:` list of a `bundler-audit.yml`, or `None` when it's written
/// other than one `- advisory` a line, such as `ignore: [A, B]`.
fn parse_ignore_list(text: &str) -> Option<IgnoreList> {
    let mut list = IgnoreList::default();
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if list.key_end.is_none() {
            if indent == 0
                && let Some(value) = trimmed.strip_prefix("ignore:")
            {
                let value = value.split(" #").next().unwrap_or_default().trim();
                if !value.is_empty() && value != "[]" {
                    return None;
                }
                list.key_end = Some(offset);
                if value == "[]" {
                    return None;
                }
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(rest) = trimmed
            .strip_prefix('-')
            .filter(|rest| rest.is_empty() || rest.starts_with(' '))
        else {
            break;
        };
        let value = rest.split(" #").next().unwrap_or_default().trim();
        let value_start = line_start + indent + 1 + (rest.len() - rest.trim_start().len());
        list.items.push(IgnoredAdvisory {
            value: value_start..value_start + value.len(),
            line: line_start..offset,
            dash_indent: indent,
            name: display_value(value),
        });
    }
    Some(list)
}

fn ignore_addition(text: &str, list: &IgnoreList, name: &str) -> (Range<usize>, String) {
    let value = yaml_scalar(name, None);
    match (list.items.last(), list.key_end) {
        (Some(last), _) => {
            let at = last.line.end;
            let line_break = if text[..at].ends_with('\n') { "" } else { "\n" };
            (
                at..at,
                format!("{line_break}{}- {value}\n", " ".repeat(last.dash_indent)),
            )
        }
        (None, Some(key_end)) => {
            let line_break = if text[..key_end].ends_with('\n') {
                ""
            } else {
                "\n"
            };
            (key_end..key_end, format!("{line_break}  - {value}\n"))
        }
        (None, None) => (
            text.len()..text.len(),
            format!("{}\nignore:\n  - {value}\n", line_break_before_end(text)),
        ),
    }
}

// Opening the editor

pub(crate) struct ListVisualEditor;

impl VisualEditorProvider for ListVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| list_file(file.path().as_unix_str()).is_some())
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
        let kind = buffer
            .read(cx)
            .file()
            .and_then(|file| list_file(file.path().as_unix_str()))
            .unwrap_or(ListFile::FilterParameters);
        Box::new(cx.new(|cx| ListEditor::new(workspace_handle, project, buffer, kind, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual.downcast::<ListEditor>()?.read(cx).selected_point(cx)
    }
}

// The view

struct InlineEdit {
    /// The name being changed, or `None` for one being added.
    index: Option<usize>,
    input: Entity<InputField>,
    _blur_subscription: Subscription,
}

pub(crate) struct ListEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    kind: ListFile,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// The names, or `None` when the file has its list in a form the editor
    /// can't show.
    items: Option<Vec<ListItem>>,
    selected: Option<usize>,
    editing: Option<InlineEdit>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl ListEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        kind: ListFile,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(cx),
            BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                cx.emit(ItemEvent::UpdateTab);
            }
            _ => {}
        });
        let mut this = Self {
            workspace,
            project,
            buffer,
            kind,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            items: None,
            selected: None,
            editing: None,
            context_menu: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn list(&self) -> &[ListItem] {
        self.items.as_deref().unwrap_or_default()
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.items = self.kind.items(&self.buffer.read(cx).text());
        if self
            .selected
            .is_some_and(|selected| selected >= self.list().len())
        {
            self.selected = None;
        }
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(last) = self.list().len().checked_sub(1) else {
            return;
        };
        self.selected = Some(match self.selected {
            Some(current) => current.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        });
        cx.notify();
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let item = self.list().get(self.selected?)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(item.range.start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn start_editing(
        &mut self,
        index: Option<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_editing(true, window, cx);
        let input = cx.new(|cx| InputField::new(window, cx, self.kind.placeholder()));
        let editor = input.read(cx).editor().clone();
        editor.set_text(text, window, cx);
        editor.select_all(window, cx);
        let blur_subscription = {
            let this = cx.weak_entity();
            editor.subscribe(
                Box::new(move |event, window, cx| {
                    if event == ErasedEditorEvent::Blurred {
                        this.update(cx, |this, cx| this.finish_editing(true, window, cx))
                            .log_err();
                    }
                }),
                window,
                cx,
            )
        };
        window.focus(&editor.focus_handle(cx), cx);
        self.editing = Some(InlineEdit {
            index,
            input,
            _blur_subscription: blur_subscription,
        });
        cx.notify();
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(item) = self.list().get(index).cloned() else {
            return;
        };
        if !item.editable {
            self.show_error(
                format!("{} is code. Switch to Code to change it.", item.name),
                cx,
            );
            return;
        }
        self.start_editing(Some(index), &item.name, window, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.items.is_none() {
            self.show_error(self.kind.unreadable_message(), cx);
            return;
        }
        self.selected = None;
        self.start_editing(None, "", window, cx);
    }

    /// Ends the inline edit, writing what was typed when `save`. An emptied
    /// name is left as it was: Delete takes a name out.
    fn finish_editing(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        if editing.input.focus_handle(cx).contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
        let name = editing.input.read(cx).text(cx).trim().to_string();
        if !save || name.is_empty() {
            return;
        }
        let current = editing
            .index
            .and_then(|index| self.list().get(index))
            .map(|item| item.name.clone());
        if current.as_deref() == Some(name.as_str()) {
            return;
        }
        if self.list().iter().any(|item| item.name == name) {
            self.show_error(format!("The list has {name} already."), cx);
            return;
        }
        let text = self.buffer.read(cx).text();
        let edit = match editing.index {
            Some(index) => self.kind.edit(&text, index, &name),
            None => self.kind.addition(&text, &name),
        };
        let Some(edit) = edit else {
            return;
        };
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
        self.selected = Some(editing.index.unwrap_or(self.list().len().saturating_sub(1)));
    }

    /// Escape: ends the inline edit without saving.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_editing(false, window, cx);
        } else {
            cx.propagate();
        }
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let text = self.buffer.read(cx).text();
        if let Some(range) = self.kind.deletion(&text, index) {
            self.buffer
                .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
        }
    }

    fn deploy_context_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_editing(true, window, cx);
        self.selected = Some(index);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditItem.boxed_clone())
                .separator()
                .action("Show in Code", ShowItemInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteItem.boxed_clone())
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

    fn cells(name: AnyElement, note: AnyElement) -> Div {
        h_flex()
            .w_full()
            .child(
                div()
                    .w(NAME_COLUMN_WIDTH)
                    .flex_none()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(note),
            )
    }

    fn muted(text: impl Into<SharedString>) -> AnyElement {
        Label::new(text)
            .size(LabelSize::Small)
            .color(Color::Muted)
            .truncate()
            .into_any_element()
    }

    fn render_input(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let colors = cx.theme().colors();
        let editing = self.editing.as_ref()?;
        Some(
            div()
                .mx_neg_1()
                .px_1()
                .rounded_sm()
                .bg(colors.editor_background)
                .border_1()
                .border_color(colors.border_focused)
                .text_sm()
                .child(editing.input.read(cx).editor().render(window, cx))
                .into_any_element(),
        )
    }

    fn render_row(
        &self,
        index: usize,
        item: &ListItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let editing = self
            .editing
            .as_ref()
            .is_some_and(|editing| editing.index == Some(index));
        let name = match self.render_input(window, cx).filter(|_| editing) {
            Some(input) => input,
            None => Label::new(item.name.clone())
                .size(LabelSize::Small)
                .color(Color::Accent)
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
        };
        Self::cells(name, Self::muted(item.note.clone()))
            .id(("list-item", index))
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
                // A click in the field being typed in places the cursor.
                if this
                    .editing
                    .as_ref()
                    .is_some_and(|editing| editing.index == Some(index))
                {
                    return;
                }
                window.focus(&this.focus_handle, cx);
                this.selected = Some(index);
                cx.notify();
                if event.click_count() >= 2 {
                    this.edit_selected(window, cx);
                }
            }))
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Self::muted(self.kind.summary())),
            )
            .child(
                Button::new("list-add", self.kind.add_label())
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .disabled(self.items.is_none())
                    .tooltip(Tooltip::text(self.kind.add_tooltip()))
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            )
    }
}

impl EventEmitter<ItemEvent> for ListEditor {}

impl Focusable for ListEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for ListEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        self.kind.file_name().into()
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

impl Render for ListEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsListEditor");
        // Keys such as Backspace act on the selected name only while nothing
        // is being typed in.
        let typing = self
            .editing
            .as_ref()
            .is_some_and(|editing| editing.input.focus_handle(cx).contains_focused(window, cx));
        if !typing {
            key_context.add("not_editing");
        }
        let items = self.list().to_vec();
        let mut rows = items
            .iter()
            .enumerate()
            .map(|(index, item)| self.render_row(index, item, window, cx))
            .collect::<Vec<_>>();
        let adding = self
            .editing
            .as_ref()
            .is_some_and(|editing| editing.index.is_none());
        if adding && let Some(input) = self.render_input(window, cx) {
            rows.push(
                Self::cells(input, Self::muted("Press Enter to add it."))
                    .flex_none()
                    .py_0p5()
                    .into_any_element(),
            );
        }
        let message = if self.items.is_none() {
            Some(self.kind.unreadable_message())
        } else if rows.is_empty() {
            Some(self.kind.empty_message())
        } else {
            None
        };
        let [name_title, note_title] = self.kind.titles();
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context(key_context)
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                this.finish_editing(true, window, cx);
                this.select_offset(1, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                this.finish_editing(true, window, cx);
                this.select_offset(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| {
                if this.editing.is_some() {
                    this.finish_editing(true, window, cx);
                } else {
                    this.edit_selected(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| this.cancel(window, cx)))
            .on_action(
                cx.listener(|this, _: &editor::actions::Cancel, window, cx| {
                    this.cancel(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            .on_action(cx.listener(|this, _: &EditItem, window, cx| this.edit_selected(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteItem, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowItemInCode, window, cx| this.show_in_code(window, cx)),
            )
            .child(self.render_toolbar(cx))
            .when(message.is_none(), |this| {
                this.child(
                    Self::cells(Self::muted(name_title), Self::muted(note_title))
                        .py_0p5()
                        .border_b_1()
                        .border_color(colors.border_variant),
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
                            .id("list-items")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when_some(message, |list, message| {
                                list.child(div().p_2().child(Self::muted(message)))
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

    const FILTER_PARAMETERS: &str = "# Be sure to restart your server when you modify this file.

# Configure parameters to be partially matched (e.g. passw matches password) and filtered from the log file.
Rails.application.config.filter_parameters += [
  :passw, :email, \"credit_card.code\", /\\Apin\\z/, ->(key, value) { value.reverse! if key == \"secret\" }
]
";

    const BUNDLER_AUDIT: &str = "# Audit all gems listed in the Gemfile for known security problems by running bin/bundler-audit.
# CVEs that are not relevant to the application can be enumerated on the ignore list below.

ignore:
  - CVE-THAT-DOES-NOT-APPLY
  - GHSA-1234 # Only in development.
";

    fn applied(text: &str, (range, new_text): (Range<usize>, String)) -> String {
        let mut text = text.to_string();
        text.replace_range(range, &new_text);
        text
    }

    #[test]
    fn test_list_file() {
        assert_eq!(
            list_file("config/initializers/filter_parameter_logging.rb"),
            Some(ListFile::FilterParameters)
        );
        assert_eq!(
            list_file("app/config/bundler-audit.yml"),
            Some(ListFile::BundlerAudit)
        );
        assert_eq!(list_file("config/initializers/assets.rb"), None);
    }

    #[test]
    fn test_parse_filter_list() {
        let list = parse_filter_list(FILTER_PARAMETERS).expect("it parses");
        let parameters = list
            .parameters
            .iter()
            .map(|parameter| (parameter.name.as_str(), parameter.kind))
            .collect::<Vec<_>>();
        assert_eq!(
            parameters,
            vec![
                ("passw", ParameterKind::Symbol),
                ("email", ParameterKind::Symbol),
                ("credit_card.code", ParameterKind::String),
                ("/\\Apin\\z/", ParameterKind::Regexp),
                (
                    "->(key, value) { value.reverse! if key == \"secret\" }",
                    ParameterKind::Code
                ),
            ]
        );
        assert_eq!(parse_filter_list("# filter_parameters += [:a]\n"), None);
        assert_eq!(
            parse_filter_list("config.filter_parameters += []")
                .expect("it parses")
                .parameters,
            Vec::new()
        );
    }

    #[test]
    fn test_filter_parameter_edits() {
        let file = ListFile::FilterParameters;
        assert_eq!(parameter_code("token"), ":token");
        assert_eq!(parameter_code("credit_card.code"), "\"credit_card.code\"");
        assert_eq!(parameter_code("/\\Apin\\z/"), "/\\Apin\\z/");

        let text = FILTER_PARAMETERS;
        let edited = applied(text, file.edit(text, 1, "mail").expect("it edits"));
        assert!(edited.contains("[\n  :passw, :mail, \"credit_card.code\""));

        let deleted = applied(
            text,
            (file.deletion(text, 0).expect("it deletes"), String::new()),
        );
        assert!(deleted.contains("[\n  :email, \"credit_card.code\""));

        let deleted = applied(
            text,
            (file.deletion(text, 4).expect("it deletes"), String::new()),
        );
        assert!(deleted.contains(", /\\Apin\\z/\n]"));

        let added = applied(text, file.addition(text, "token").expect("it adds"));
        assert!(added.contains("key == \"secret\" }, :token\n]"));

        let empty = "Rails.application.config.filter_parameters += []\n";
        assert_eq!(
            applied(empty, file.addition(empty, "token").expect("it adds")),
            "Rails.application.config.filter_parameters += [:token]\n"
        );
        let none = "# Nothing yet.";
        assert_eq!(
            applied(none, file.addition(none, "token").expect("it adds")),
            "# Nothing yet.\nRails.application.config.filter_parameters += [\n  :token\n]\n"
        );

        let single = "config.filter_parameters += [ :token ]";
        assert_eq!(
            applied(
                single,
                (file.deletion(single, 0).expect("it deletes"), String::new())
            ),
            "config.filter_parameters += []"
        );
    }

    #[test]
    fn test_bundler_audit() {
        let file = ListFile::BundlerAudit;
        let text = BUNDLER_AUDIT;
        let names = file
            .items(text)
            .expect("it parses")
            .into_iter()
            .map(|item| item.name)
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["CVE-THAT-DOES-NOT-APPLY", "GHSA-1234"]);

        let edited = applied(text, file.edit(text, 1, "GHSA-5678").expect("it edits"));
        assert!(edited.ends_with("  - GHSA-5678 # Only in development.\n"));

        let deleted = applied(
            text,
            (file.deletion(text, 0).expect("it deletes"), String::new()),
        );
        assert!(deleted.ends_with("ignore:\n  - GHSA-1234 # Only in development.\n"));

        let added = applied(text, file.addition(text, "CVE-2024-1").expect("it adds"));
        assert!(added.ends_with("development.\n  - CVE-2024-1\n"));

        let empty = "ignore:\n";
        assert_eq!(
            applied(empty, file.addition(empty, "CVE-2024-1").expect("it adds")),
            "ignore:\n  - CVE-2024-1\n"
        );
        let none = "# Nothing ignored.\n";
        assert_eq!(
            applied(none, file.addition(none, "CVE-2024-1").expect("it adds")),
            "# Nothing ignored.\n\nignore:\n  - CVE-2024-1\n"
        );
        assert_eq!(file.items("ignore: [CVE-1, CVE-2]\n"), None);
    }
}
