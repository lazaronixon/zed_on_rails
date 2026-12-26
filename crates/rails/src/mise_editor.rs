//! A visual editor of a mise config, such as `mise.toml`: the tools it
//! installs, the environment variables it sets and the tasks it runs, each a
//! row changed in a dialog. Edits go through `toml_edit`, which keeps the
//! file's comments and layout, and only the lines that change are replaced.

use std::rc::Rc;

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use serde_json::{Map, Value as JsonValue};
use toml_edit::{DocumentMut, Item, Table, Value};
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item as WorkspaceItem, ItemEvent, SaveOptions},
};

use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};
use crate::project_facts::Source;
use crate::yaml_file_editor::minimal_edit;

actions!(
    mise_editor,
    [
        /// Opens the dialog that edits the selected row.
        EditRow,
        /// Deletes the selected row.
        DeleteRow,
        /// Shows the code, with the cursor on the selected row.
        ShowRowInCode,
    ]
);

const GUIDE: &str = "https://mise.jdx.dev/configuration.html";
const NAME_WIDTH: Pixels = px(220.);
const VALUE_WIDTH: Pixels = px(360.);
/// Tools the Add Tool dialog suggests: those a Rails app commonly needs.
const COMMON_TOOLS: &[&str] = &[
    "ruby", "node", "bun", "yarn", "pnpm", "python", "go", "rust", "java", "postgres", "redis",
    "sqlite", "usage",
];

// The file

/// Whether `path` is a mise config file.
pub(crate) fn is_mise_config(path: &str) -> bool {
    let is = |relative: &str| path == relative || path.ends_with(&format!("/{relative}"));
    let file_name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        file_name,
        "mise.toml" | ".mise.toml" | "mise.local.toml" | ".mise.local.toml"
    ) || is(".config/mise.toml")
        || is(".config/mise/config.toml")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Tools,
    Env,
    Tasks,
}

impl Section {
    const ALL: [Section; 3] = [Section::Tools, Section::Env, Section::Tasks];

    fn key(self) -> &'static str {
        match self {
            Section::Tools => "tools",
            Section::Env => "env",
            Section::Tasks => "tasks",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Section::Tools => "Tools",
            Section::Env => "Environment",
            Section::Tasks => "Tasks",
        }
    }

    fn note(self) -> &'static str {
        match self {
            Section::Tools => "mise install installs them, and they're used in this folder.",
            Section::Env => "Set in this folder's shells and in the tasks.",
            Section::Tasks => "mise run runs one by its name.",
        }
    }

    fn columns(self) -> [&'static str; 3] {
        match self {
            Section::Tools => ["Tool", "Version", ""],
            Section::Env => ["Variable", "Value", ""],
            Section::Tasks => ["Task", "Runs", "Description"],
        }
    }

    fn add_label(self) -> &'static str {
        match self {
            Section::Tools => "Add Tool",
            Section::Env => "Add Variable",
            Section::Tasks => "Add Task",
        }
    }

    fn empty_message(self) -> &'static str {
        match self {
            Section::Tools => "No tools yet. Use Add Tool to add one.",
            Section::Env => "No variables yet. Use Add Variable to add one.",
            Section::Tasks => "No tasks yet. Use Add Task to add one.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    section: Section,
    name: String,
    value: String,
    description: String,
    /// Whether its dialog can change it: a value written other than as a
    /// string or number, such as a list of versions, is changed in the code.
    editable: bool,
}

/// `value` as the row shows it: a string without its quotes, and anything
/// else as written.
fn shown_value(value: &Value) -> String {
    match value {
        Value::String(string) => string.value().to_string(),
        Value::Array(array) => array.iter().map(shown_value).collect::<Vec<_>>().join(", "),
        other => {
            let mut other = other.clone();
            other.decor_mut().clear();
            other.to_string()
        }
    }
}

fn is_simple(value: &Value) -> bool {
    matches!(
        value,
        Value::String(_) | Value::Integer(_) | Value::Float(_) | Value::Boolean(_)
    )
}

fn parse_rows(document: &DocumentMut) -> Vec<Row> {
    let mut rows = Vec::new();
    for section in Section::ALL {
        let Some(table) = document.get(section.key()).and_then(Item::as_table_like) else {
            continue;
        };
        for (name, item) in table.iter() {
            let row = match section {
                Section::Tools => {
                    let version = item
                        .as_value()
                        .and_then(|value| match value {
                            Value::InlineTable(table) => table.get("version"),
                            other => Some(other),
                        })
                        .or_else(|| {
                            item.as_table_like()
                                .and_then(|table| table.get("version")?.as_value())
                        });
                    Row {
                        section,
                        name: name.to_string(),
                        value: version.map(shown_value).unwrap_or_default(),
                        description: String::new(),
                        editable: version.is_some_and(is_simple),
                    }
                }
                Section::Env => {
                    // `_` holds directives such as `_.file`, which load
                    // variables rather than set one.
                    let editable = name != "_" && item.as_value().is_some_and(is_simple);
                    Row {
                        section,
                        name: name.to_string(),
                        value: item.as_value().map(shown_value).unwrap_or_else(|| {
                            "Directives. Switch to Code to change them.".to_string()
                        }),
                        description: String::new(),
                        editable,
                    }
                }
                Section::Tasks => {
                    let table = item.as_table_like();
                    let run = match item.as_value() {
                        Some(value @ Value::String(_)) => Some(value),
                        _ => table.and_then(|table| table.get("run")?.as_value()),
                    };
                    let description = table
                        .and_then(|table| table.get("description")?.as_str())
                        .unwrap_or_default();
                    Row {
                        section,
                        name: name.to_string(),
                        value: run.map(shown_value).unwrap_or_default(),
                        description: description.to_string(),
                        editable: run.is_none_or(|run| run.is_str()),
                    }
                }
            };
            rows.push(row);
        }
    }
    rows
}

/// The table of `section`, made when the file has none. A new `[tasks]` is
/// implicit, so its tasks are written `[tasks.name]` without it.
fn section_table(document: &mut DocumentMut, section: Section) -> Option<&mut Item> {
    if document.get(section.key()).is_none() {
        let mut table = Table::new();
        table.set_implicit(section == Section::Tasks);
        document.insert(section.key(), Item::Table(table));
    }
    document.get_mut(section.key())
}

/// The text with the row `name` of `section` set from `values`, the
/// dialog's fields. A new row goes at the end of its section.
fn with_row_set(
    text: &str,
    section: Section,
    name: &str,
    values: &Map<String, JsonValue>,
) -> Option<String> {
    let field = |key: &str| {
        values
            .get(key)
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let mut document = text.parse::<DocumentMut>().ok()?;
    let table = section_table(&mut document, section)?.as_table_like_mut()?;
    match section {
        Section::Tools => {
            let version = field("value");
            match table.get_mut(name) {
                Some(Item::Value(Value::InlineTable(inline))) => {
                    inline.insert("version", version.into());
                }
                Some(Item::Table(tool)) => {
                    tool.insert("version", toml_edit::value(version));
                }
                Some(item) => set_keeping_decor(item, Value::from(version)),
                None => {
                    table.insert(name, toml_edit::value(version));
                }
            }
        }
        Section::Env => {
            let value = Value::from(field("value"));
            match table.get_mut(name) {
                Some(item) => set_keeping_decor(item, value),
                None => {
                    table.insert(name, Item::Value(value));
                }
            }
        }
        Section::Tasks => {
            let run = field("value");
            let description = field("description");
            match table.get_mut(name) {
                Some(Item::Table(task)) => set_task_keys(task, &run, &description),
                Some(Item::Value(Value::InlineTable(task))) => {
                    task.insert("run", run.into());
                    if description.is_empty() {
                        task.remove("description");
                    } else {
                        task.insert("description", description.into());
                    }
                }
                // A task written `name = "command"` stays so while it has no
                // description.
                Some(item) if description.is_empty() => set_keeping_decor(item, Value::from(run)),
                Some(item) => {
                    let mut task = Table::new();
                    set_task_keys(&mut task, &run, &description);
                    *item = Item::Table(task);
                }
                None => {
                    let mut task = Table::new();
                    set_task_keys(&mut task, &run, &description);
                    table.insert(name, Item::Table(task));
                }
            }
        }
    }
    Some(document.to_string())
}

fn set_task_keys(task: &mut Table, run: &str, description: &str) {
    task.insert("run", toml_edit::value(run));
    if description.is_empty() {
        task.remove("description");
    } else {
        task.insert("description", toml_edit::value(description));
    }
}

/// Sets `item` to `value`, keeping the spaces and comment around the old one.
fn set_keeping_decor(item: &mut Item, mut value: Value) {
    if let Some(old) = item.as_value() {
        *value.decor_mut() = old.decor().clone();
    }
    *item = Item::Value(value);
}

fn without_row(text: &str, section: Section, name: &str) -> Option<String> {
    let mut document = text.parse::<DocumentMut>().ok()?;
    document
        .get_mut(section.key())?
        .as_table_like_mut()?
        .remove(name)?;
    Some(document.to_string())
}

/// Where the row `name` of `section` is written: its `[tasks.name]` header,
/// or its `name = …` line under its section's header.
fn row_offset(text: &str, section: Section, name: &str) -> Option<usize> {
    let unquote = |key: &str| key.trim().trim_matches('"').trim_matches('\'').to_string();
    let mut table = String::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let trimmed = line.trim();
        if let Some(header) = trimmed
            .strip_prefix('[')
            .and_then(|rest| rest.split(']').next())
        {
            table = header.split('.').map(unquote).collect::<Vec<_>>().join(".");
            if table == format!("{}.{name}", section.key()) {
                return Some(line_start + line.len() - line.trim_start().len());
            }
            continue;
        }
        if table != section.key() {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=')
            && unquote(key) == name
        {
            return Some(line_start + line.len() - line.trim_start().len());
        }
    }
    None
}

// Opening the editor

pub(crate) struct MiseVisualEditor;

impl VisualEditorProvider for MiseVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_mise_config(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| MiseEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual.downcast::<MiseEditor>()?.read(cx).selected_point(cx)
    }
}

// The view

pub(crate) struct MiseEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// Whether the file holds TOML the editor can read.
    parsed: bool,
    rows: Vec<Row>,
    /// The selected row, by its section and name.
    selected: Option<(Section, String)>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl MiseEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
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
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            parsed: false,
            rows: Vec::new(),
            selected: None,
            context_menu: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn file_name(&self, cx: &App) -> String {
        self.buffer
            .read(cx)
            .file()
            .and_then(|file| file.path().file_name().map(|name| name.to_string()))
            .unwrap_or_else(|| "mise.toml".to_string())
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        match self.buffer.read(cx).text().parse::<DocumentMut>() {
            Ok(document) => {
                self.parsed = true;
                self.rows = parse_rows(&document);
            }
            Err(_) => {
                self.parsed = false;
                self.rows.clear();
            }
        }
        if self.selected_row().is_none() {
            self.selected = None;
        }
        cx.notify();
    }

    fn selected_row(&self) -> Option<&Row> {
        let (section, name) = self.selected.as_ref()?;
        self.rows
            .iter()
            .find(|row| row.section == *section && row.name == *name)
    }

    fn select(&mut self, row: Option<&Row>, cx: &mut Context<Self>) {
        self.selected = row.map(|row| (row.section, row.name.clone()));
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let current = self.selected_row().and_then(|selected| {
            self.rows
                .iter()
                .position(|row| row.section == selected.section && row.name == selected.name)
        });
        let next = match current {
            Some(current) => current.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        };
        let row = self.rows.get(next).cloned();
        self.select(row.as_ref(), cx);
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let row = self.selected_row()?;
        let snapshot = self.buffer.read(cx).snapshot();
        let offset = row_offset(&snapshot.text(), row.section, &row.name)?;
        Some(snapshot.offset_to_point(offset.min(snapshot.len())))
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

    /// A handler that changes the text with what its dialog built, unless
    /// the file changed while the dialog was open.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        change: impl Fn(&str, &Map<String, JsonValue>) -> Option<String> + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let file_name = self.file_name(cx);
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                let buffer = this.buffer.read(cx);
                if buffer.version() != version {
                    this.show_error(
                        format!("{file_name} changed while the dialog was open. Try again."),
                        cx,
                    );
                    return;
                }
                let Ok(JsonValue::Object(values)) = serde_json::from_str::<JsonValue>(&built)
                else {
                    return;
                };
                let text = buffer.text();
                if let Some(edit) =
                    change(&text, &values).and_then(|new_text| minimal_edit(&text, &new_text))
                {
                    this.buffer
                        .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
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
                        GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    /// The dialog's fields for a row of `section`: its name only when
    /// adding, as a row is renamed in the code.
    fn fields(section: Section, current: Option<&Row>) -> Vec<OptionField> {
        let mut fields = Vec::new();
        if current.is_none() {
            let name = match section {
                Section::Tools => OptionField::text(
                    "name",
                    "Tool",
                    "The tool mise installs, by its name in the mise registry, such as ruby.",
                    "ruby",
                )
                .suggest(Source::Fixed(COMMON_TOOLS), false),
                Section::Env => OptionField::text(
                    "name",
                    "Variable",
                    "The environment variable's name.",
                    "RAILS_ENV",
                ),
                Section::Tasks => {
                    OptionField::text("name", "Task", "The name mise run runs it by.", "test")
                }
            };
            fields.push(name);
        }
        let value = current.map(|row| row.value.clone()).unwrap_or_default();
        fields.push(match section {
            Section::Tools => OptionField::text(
                "value",
                "Version",
                "The version, a prefix such as 3.4 for its newest 3.4 release, or latest.",
                "latest",
            )
            .initial(if current.is_some() {
                value
            } else {
                "latest".to_string()
            }),
            Section::Env => {
                OptionField::text("value", "Value", "The value it's set to.", "development")
                    .initial(value)
            }
            Section::Tasks => {
                OptionField::text("value", "Command", "The command it runs.", "bin/rails test")
                    .initial(value)
            }
        });
        if section == Section::Tasks {
            fields.push(
                OptionField::text(
                    "description",
                    "Description",
                    "What mise tasks shows for it. Leave empty for none.",
                    "Runs the tests",
                )
                .initial(
                    current
                        .map(|row| row.description.clone())
                        .unwrap_or_default(),
                ),
            );
        }
        fields
    }

    fn build(
        section: Section,
        adding: bool,
        existing: &[String],
        values: &options_dialog::OptionValues,
    ) -> Result<DialogCommand, &'static str> {
        let name = values.text("name").trim();
        if adding {
            if name.is_empty() {
                return Err(match section {
                    Section::Tools => "Enter the tool.",
                    Section::Env => "Enter the variable.",
                    Section::Tasks => "Enter the task.",
                });
            }
            if name.contains(char::is_whitespace) {
                return Err("The name can't have spaces.");
            }
            if existing.iter().any(|existing| existing == name) {
                return Err("The file has that name already. Edit it instead.");
            }
        }
        if values.text("value").trim().is_empty() {
            return Err(match section {
                Section::Tools => "Enter the version.",
                Section::Env => "Enter the value.",
                Section::Tasks => "Enter the command.",
            });
        }
        let mut map = Map::new();
        for key in ["name", "value", "description"] {
            map.insert(key.to_string(), JsonValue::from(values.text(key)));
        }
        Ok(DialogCommand::Insert(JsonValue::Object(map).to_string()))
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if !row.editable {
            self.show_error(
                format!(
                    "{} is written in a way the visual editor can't change. Switch to Code to change it.",
                    row.name
                ),
                cx,
            );
            return;
        }
        let section = row.section;
        let spec = OptionsSpec {
            id: "rails-mise-row",
            title: format!("Edit {}", row.name).into(),
            description: section.note().into(),
            run_label: "Save",
            fields: Self::fields(section, Some(&row)),
            build: Rc::new(move |values| Self::build(section, false, &[], values)),
        };
        let name = row.name;
        let insert = self.edit_handler(cx, move |text, values| {
            with_row_set(text, section, &name, values)
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn add(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        let existing = self
            .rows
            .iter()
            .filter(|row| row.section == section)
            .map(|row| row.name.clone())
            .collect::<Vec<_>>();
        let spec = OptionsSpec {
            id: "rails-mise-row",
            title: section.add_label().into(),
            description: section.note().into(),
            run_label: "Add",
            fields: Self::fields(section, None),
            build: Rc::new(move |values| Self::build(section, true, &existing, values)),
        };
        let insert = self.edit_handler(cx, move |text, values| {
            let name = values.get("name")?.as_str()?.trim().to_string();
            with_row_set(text, section, &name, values)
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        if let Some(edit) = without_row(&text, row.section, &row.name)
            .and_then(|new_text| minimal_edit(&text, &new_text))
        {
            self.buffer
                .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
        }
    }

    fn deploy_context_menu(
        &mut self,
        row: Row,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(&row), cx);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditRow.boxed_clone())
                .separator()
                .action("Show in Code", ShowRowInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteRow.boxed_clone())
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

    fn cells(cells: [AnyElement; 3]) -> Div {
        let [name, value, description] = cells;
        h_flex()
            .w_full()
            .child(
                div()
                    .w(NAME_WIDTH)
                    .flex_none()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(name),
            )
            .child(
                div()
                    .w(VALUE_WIDTH)
                    .flex_none()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(value),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(description),
            )
    }

    fn muted(text: impl Into<SharedString>) -> AnyElement {
        Label::new(text)
            .size(LabelSize::Small)
            .color(Color::Muted)
            .truncate()
            .into_any_element()
    }

    fn render_section(&self, section: Section, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors().clone();
        let mut elements = vec![
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .pt_3()
                .pb_1()
                .child(
                    Label::new(section.title())
                        .size(LabelSize::Small)
                        .weight(FontWeight::SEMIBOLD),
                )
                .child(div().flex_1().min_w_0().child(Self::muted(section.note())))
                .child(
                    Button::new(
                        SharedString::from(format!("mise-add-{}", section.key())),
                        section.add_label(),
                    )
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .label_size(LabelSize::Small)
                    .disabled(!self.parsed)
                    .tooltip(Tooltip::text(match section {
                        Section::Tools => "Adds a tool, such as ruby or node, at a version.",
                        Section::Env => "Sets an environment variable in this folder.",
                        Section::Tasks => "Adds a task that runs a command.",
                    }))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.add(section, window, cx)),
                    ),
                )
                .into_any_element(),
        ];
        let rows = self
            .rows
            .iter()
            .filter(|row| row.section == section)
            .cloned()
            .collect::<Vec<_>>();
        if rows.is_empty() {
            elements.push(
                div()
                    .px_2()
                    .py_0p5()
                    .child(Self::muted(section.empty_message()))
                    .into_any_element(),
            );
            return elements;
        }
        let [name_title, value_title, description_title] = section.columns();
        elements.push(
            Self::cells([
                Self::muted(name_title),
                Self::muted(value_title),
                Self::muted(description_title),
            ])
            .flex_none()
            .py_0p5()
            .border_b_1()
            .border_color(colors.border_variant)
            .into_any_element(),
        );
        for row in rows {
            elements.push(self.render_row(row, cx));
        }
        elements
    }

    fn render_row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self
            .selected
            .as_ref()
            .is_some_and(|(section, name)| *section == row.section && *name == row.name);
        let value = Label::new(row.value.clone())
            .size(LabelSize::Small)
            .color(if row.editable {
                Color::Default
            } else {
                Color::Muted
            })
            .buffer_font(cx)
            .truncate()
            .into_any_element();
        Self::cells([
            Label::new(row.name.clone())
                .size(LabelSize::Small)
                .color(Color::Accent)
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
            value,
            Self::muted(row.description.clone()),
        ])
        .id(SharedString::from(format!(
            "mise-{}-{}",
            row.section.key(),
            row.name
        )))
        .flex_none()
        .py_0p5()
        .when(selected, |element| element.bg(colors.element_selected))
        .when(!selected, |element| {
            element.hover(|style| style.bg(colors.ghost_element_hover))
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener({
                let row = row.clone();
                move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.deploy_context_menu(row.clone(), event.position, window, cx);
                }
            }),
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            window.focus(&this.focus_handle, cx);
            this.select(Some(&row), cx);
            if event.click_count() >= 2 {
                this.edit_selected(window, cx);
            }
        }))
        .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for MiseEditor {}

impl Focusable for MiseEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkspaceItem for MiseEditor {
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

impl Render for MiseEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let content = if self.parsed {
            Section::ALL
                .into_iter()
                .flat_map(|section| self.render_section(section, cx))
                .collect::<Vec<_>>()
        } else {
            vec![
                div()
                    .p_2()
                    .child(Self::muted(format!(
                        "{} holds TOML the visual editor can't read. Switch to Code to change it.",
                        self.file_name(cx)
                    )))
                    .into_any_element(),
            ]
        };
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsMiseEditor")
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &menu::Confirm, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &EditRow, window, cx| this.edit_selected(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteRow, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowRowInCode, window, cx| this.show_in_code(window, cx)),
            )
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            // The scrollbar goes on a wrapper rather than on the list: on the
            // list it would scroll with the rows and count toward their height.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("mise-rows")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(content),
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

    const MISE: &str = r#"# The app's tools.
[tools]
ruby = "3.4.7" # The Gemfile's.
node = ["22", "20"]

[env]
RAILS_ENV = "development"
_.file = ".env"

[tasks.test]
run = "bin/rails test"
description = "Runs the tests"

[tasks]
lint = "bin/rubocop"
"#;

    fn values(pairs: &[(&str, &str)]) -> Map<String, JsonValue> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), JsonValue::from(*value)))
            .collect()
    }

    fn rows(text: &str) -> Vec<(Section, String, String, String, bool)> {
        parse_rows(&text.parse::<DocumentMut>().expect("it parses"))
            .into_iter()
            .map(|row| {
                (
                    row.section,
                    row.name,
                    row.value,
                    row.description,
                    row.editable,
                )
            })
            .collect()
    }

    #[test]
    fn test_is_mise_config() {
        assert!(is_mise_config("mise.toml"));
        assert!(is_mise_config("app/.mise.toml"));
        assert!(is_mise_config(".config/mise/config.toml"));
        assert!(!is_mise_config("Cargo.toml"));
    }

    #[test]
    fn test_parse_rows() {
        let text = "[tools]\nruby = \"3.4.7\"\nnode = [\"22\", \"20\"]\n\n[env]\nRAILS_ENV = \"development\"\n_.file = \".env\"\n\n[tasks.test]\nrun = \"bin/rails test\"\ndescription = \"Runs the tests\"\n";
        assert_eq!(
            rows(text),
            vec![
                (
                    Section::Tools,
                    "ruby".into(),
                    "3.4.7".into(),
                    "".into(),
                    true
                ),
                (
                    Section::Tools,
                    "node".into(),
                    "22, 20".into(),
                    "".into(),
                    false
                ),
                (
                    Section::Env,
                    "RAILS_ENV".into(),
                    "development".into(),
                    "".into(),
                    true
                ),
                (
                    Section::Env,
                    "_".into(),
                    "Directives. Switch to Code to change them.".into(),
                    "".into(),
                    false
                ),
                (
                    Section::Tasks,
                    "test".into(),
                    "bin/rails test".into(),
                    "Runs the tests".into(),
                    true
                ),
            ]
        );
        assert_eq!(row_offset(text, Section::Tools, "node"), text.find("node"));
        assert_eq!(
            row_offset(text, Section::Tasks, "test"),
            text.find("[tasks.test]")
        );
    }

    #[test]
    fn test_editing_rows() {
        let text = "# The app's tools.\n[tools]\nruby = \"3.4.7\" # The Gemfile's.\n\n[env]\nRAILS_ENV = \"development\"\n";
        let edited = with_row_set(text, Section::Tools, "ruby", &values(&[("value", "3.4.8")]))
            .expect("it edits");
        assert_eq!(
            edited,
            "# The app's tools.\n[tools]\nruby = \"3.4.8\" # The Gemfile's.\n\n[env]\nRAILS_ENV = \"development\"\n"
        );

        let added = with_row_set(text, Section::Tools, "node", &values(&[("value", "22")]))
            .expect("it adds");
        assert!(added.contains("ruby = \"3.4.7\" # The Gemfile's.\nnode = \"22\"\n"));

        let deleted = without_row(text, Section::Env, "RAILS_ENV").expect("it deletes");
        assert_eq!(
            deleted,
            "# The app's tools.\n[tools]\nruby = \"3.4.7\" # The Gemfile's.\n\n[env]\n"
        );

        let with_task = with_row_set(
            text,
            Section::Tasks,
            "test",
            &values(&[
                ("value", "bin/rails test"),
                ("description", "Runs the tests"),
            ]),
        )
        .expect("it adds");
        assert!(with_task.ends_with(
            "\n[tasks.test]\nrun = \"bin/rails test\"\ndescription = \"Runs the tests\"\n"
        ));
        assert!(!with_task.contains("[tasks]\n"));

        let empty = with_row_set("", Section::Tools, "ruby", &values(&[("value", "latest")]))
            .expect("it adds");
        assert_eq!(empty, "[tools]\nruby = \"latest\"\n");
    }

    #[test]
    fn test_task_shorthand() {
        let text = "[tasks]\nlint = \"bin/rubocop\"\n";
        let edited = with_row_set(
            text,
            Section::Tasks,
            "lint",
            &values(&[("value", "bin/rubocop -a")]),
        )
        .expect("it edits");
        assert_eq!(edited, "[tasks]\nlint = \"bin/rubocop -a\"\n");
        assert!(
            rows(MISE)
                .iter()
                .any(|row| row.1 == "lint" && row.2 == "bin/rubocop")
        );
    }
}
