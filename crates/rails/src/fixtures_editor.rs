//! A visual editor of test fixtures, such as `test/fixtures/customers.yml`:
//! a table with a row per fixture and a column per attribute, taken from the
//! table in `db/schema.rb`, each cell edited where it is.

use std::{ops::Range, path::PathBuf, rc::Rc};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, Font, KeyContext, MouseButton, MouseDownEvent, Pixels, Render, ScrollHandle,
    Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{ContextMenu, ScrollAxes, Scrollbars, Tooltip, WithScrollbar as _, prelude::*};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::database_editor::{YamlEntry, deletion_range, parse_yaml, yaml_scalar};
use crate::options_dialog::{self, DialogCommand, OptionField, OptionsSpec};
use crate::schema_editor::{Table, parse_schema};
use crate::yaml_file_editor::{RowValue, append_to_file, lookup, set_key};

actions!(
    fixtures_editor,
    [
        /// Starts typing in the selected cell.
        EditCell,
        /// Selects the cell to the right.
        SelectNextCell,
        /// Selects the cell to the left.
        SelectPreviousCell,
        /// Deletes the selected fixture.
        DeleteFixture,
        /// Shows the code, with the cursor on the selected fixture.
        ShowFixtureInCode,
    ]
);

const FIXTURES_GUIDE: &str = "https://api.rubyonrails.org/classes/ActiveRecord/FixtureSet.html";
const LABEL_COLUMN_WIDTH: Pixels = px(160.);
const VALUE_COLUMN_WIDTH: Pixels = px(170.);

/// The columns fixtures leave to Active Record.
const AUTOMATIC_COLUMNS: &[&str] = &["id", "created_at", "updated_at"];

// The file

/// Where a fixture file is: the app's root and the table it fills, as
/// `admin_users` for `test/fixtures/admin/users.yml`.
fn fixture_location(path: &str) -> Option<(&str, String)> {
    let name = path.strip_suffix(".yml")?;
    for folder in ["test/fixtures/", "spec/fixtures/"] {
        let (root, table) = if let Some(table) = name.strip_prefix(folder) {
            ("", table)
        } else if let Some(start) = name.find(&format!("/{folder}")) {
            (&path[..start], &name[start + folder.len() + 1..])
        } else {
            continue;
        };
        // `files/` holds files tests attach, not fixtures.
        if table.is_empty() || table.starts_with("files/") {
            return None;
        }
        return Some((root, table.replace('/', "_")));
    }
    None
}

/// The attributes the table shows: the schema's columns, with a reference's
/// name, as `customer`, in place of its `customer_id` and `customer_type`,
/// then any the fixtures set that the schema lacks.
fn fixture_columns(table: Option<&Table>, entries: &[YamlEntry]) -> Vec<String> {
    // What `DEFAULTS` sets counts, as the fixtures that merge it in show it.
    let used = entries
        .iter()
        .filter(|entry| entry.key != "_fixture")
        .flat_map(|entry| entry.children.iter().map(|child| child.key.clone()))
        .filter(|key| key != "<<")
        .collect::<Vec<_>>();
    let mut columns: Vec<String> = Vec::new();
    if let Some(table) = table {
        let names = table
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>();
        for name in &names {
            if AUTOMATIC_COLUMNS.contains(name) {
                continue;
            }
            let column = match name.strip_suffix("_id") {
                // Fixtures name what they reference by its label.
                Some(reference) if !used.iter().any(|key| key == name) => reference.to_string(),
                _ => match name.strip_suffix("_type") {
                    Some(reference)
                        if names.contains(&format!("{reference}_id").as_str())
                            && !used.iter().any(|key| key == name) =>
                    {
                        continue;
                    }
                    _ => name.to_string(),
                },
            };
            if !columns.contains(&column) {
                columns.push(column);
            }
        }
    }
    for key in used {
        if !columns.contains(&key) {
            columns.push(key);
        }
    }
    columns
}

/// The top-level keys that aren't fixtures: `_fixture` configures the file,
/// and Rails skips `DEFAULTS`, which fixtures merge in with `<<: *DEFAULTS`.
const NOT_FIXTURES: &[&str] = &["_fixture", "DEFAULTS"];

/// The fixtures of the file: its top-level mappings, with where each is
/// among them.
fn fixtures(entries: &[YamlEntry]) -> Vec<(usize, &YamlEntry)> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            !NOT_FIXTURES.contains(&entry.key.as_str())
                && (entry.value.is_empty() || entry.value == EMPTY_FIXTURE)
                && !entry.multiline
        })
        .collect()
}

const LABEL_FORMAT_MESSAGE: &str = "Label takes letters, digits and underscores, such as one.";

/// The value of a fixture with no attributes, which Rails reads as an empty
/// row, where a bare `label:` would be nil.
const EMPTY_FIXTURE: &str = "{}";

/// The edit that sets `key` of the fixture `entry` to `value`; a fixture
/// written as `label: {}` becomes a mapping.
fn set_attribute(
    text: &str,
    entry: &YamlEntry,
    key: &str,
    value: &str,
) -> Option<(Range<usize>, String)> {
    if entry.value != EMPTY_FIXTURE {
        return set_key(text, entry, key, value, None);
    }
    if value.is_empty() {
        return None;
    }
    let start = if text.get(..entry.value_range.start)?.ends_with(' ') {
        entry.value_range.start - 1
    } else {
        entry.value_range.start
    };
    Some((
        start..entry.value_range.end,
        format!("\n  {key}: {}", yaml_scalar(value, None)),
    ))
}

fn is_label(label: &str) -> bool {
    !label.is_empty()
        && label
            .chars()
            .all(|character| character.is_alphanumeric() || character == '_')
}

/// The edit that renames the fixture `entry` to `label`.
fn rename_edit(text: &str, entry: &YamlEntry, label: &str) -> Option<(Range<usize>, String)> {
    let end = entry.start + entry.key.len();
    (text.get(entry.start..end)? == entry.key).then(|| (entry.start..end, label.to_string()))
}

/// The code of a new fixture `label` with `values`, each an attribute and
/// what it's set to.
fn fixture_code(label: &str, values: &[(String, String)]) -> String {
    let mut attributes = String::new();
    for (key, value) in values {
        if !value.trim().is_empty() {
            attributes.push_str(&format!("  {key}: {}\n", yaml_scalar(value, None)));
        }
    }
    if attributes.is_empty() {
        format!("{label}: {EMPTY_FIXTURE}\n")
    } else {
        format!("{label}:\n{attributes}")
    }
}

// Opening the editor

pub(crate) struct FixturesVisualEditor;

impl VisualEditorProvider for FixturesVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| fixture_location(file.path().as_unix_str()).is_some())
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
        Box::new(cx.new(|cx| FixturesEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<FixturesEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

// The view

#[derive(Clone, Debug)]
struct FixtureRow {
    /// Where it is among the file's top-level keys.
    entry: usize,
    label: String,
    values: Vec<Option<RowValue>>,
}

/// The cell being typed in: a row, and its label (`None`) or a column.
struct CellEdit {
    row: usize,
    column: Option<usize>,
    input: Entity<InputField>,
    _blur_subscription: Subscription,
}

pub(crate) struct FixturesEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    horizontal_scroll_handle: ScrollHandle,
    /// The table the fixtures fill, from `db/schema.rb`, once read.
    table: Option<Table>,
    entries: Option<Vec<YamlEntry>>,
    columns: Vec<String>,
    rows: Vec<FixtureRow>,
    /// The selected row, and its label (`None`) or a column.
    selected: Option<(usize, Option<usize>)>,
    editing: Option<CellEdit>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    load_schema: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl FixturesEditor {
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
            horizontal_scroll_handle: ScrollHandle::new(),
            table: None,
            entries: None,
            columns: Vec::new(),
            rows: Vec::new(),
            selected: None,
            editing: None,
            context_menu: None,
            load_schema: Task::ready(()),
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this.load_schema(cx);
        this
    }

    fn table_name(&self, cx: &App) -> Option<String> {
        let file = self.buffer.read(cx).file()?;
        fixture_location(file.path().as_unix_str()).map(|(_, table)| table)
    }

    fn load_schema(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.buffer.read(cx).file().and_then(|file| file.as_local()) else {
            return;
        };
        let abs_path = file.abs_path(cx);
        let Some(abs_path) = abs_path.to_str() else {
            return;
        };
        let Some((root, table_name)) = fixture_location(abs_path) else {
            return;
        };
        let schema_path = PathBuf::from(root).join("db/schema.rb");
        let fs = self.project.read(cx).fs().clone();
        self.load_schema = cx.spawn(async move |this, cx| {
            // An app without a schema yet shows the attributes its fixtures set.
            let Ok(schema) = fs.load(&schema_path).await else {
                return;
            };
            let table = parse_schema(&schema)
                .tables
                .into_iter()
                .find(|table| table.name == table_name);
            this.update(cx, |this, cx| {
                this.table = table;
                this.reparse(cx);
            })
            .log_err();
        });
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.read(cx).text();
        self.entries = parse_yaml(&text);
        let entries = self.entries.as_deref().unwrap_or_default();
        self.columns = fixture_columns(self.table.as_ref(), entries);
        self.rows = fixtures(entries)
            .into_iter()
            .map(|(index, entry)| FixtureRow {
                entry: index,
                label: entry.key.clone(),
                values: self
                    .columns
                    .iter()
                    .map(|column| lookup(&text, entries, entry, column))
                    .collect(),
            })
            .collect();
        if self.selected.is_some_and(|(row, _)| row >= self.rows.len()) {
            self.selected = None;
        }
        cx.notify();
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn select_row_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let column = self.selected.and_then(|(_, column)| column);
        let row = match self.selected {
            Some((current, _)) => current.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        };
        self.selected = Some((row, column));
        cx.notify();
    }

    fn select_column_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some((row, column)) = self.selected else {
            return;
        };
        // The label is column 0 here, the attributes 1 and on.
        let position = column.map_or(0, |column| column + 1);
        let next = position
            .saturating_add_signed(offset)
            .min(self.columns.len());
        self.selected = Some((row, next.checked_sub(1)));
        cx.notify();
    }

    fn start_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row_index, column)) = self.selected else {
            return;
        };
        let Some(row) = self.rows.get(row_index) else {
            return;
        };
        let current = match column {
            None => row.label.clone(),
            Some(column) => {
                let value = row.values.get(column).cloned().flatten();
                if value.as_ref().is_some_and(|value| value.multiline) {
                    self.show_error(
                        "This value goes on over several lines. Change it in the code.",
                        cx,
                    );
                    return;
                }
                value.map(|value| value.text).unwrap_or_default()
            }
        };
        let input = cx.new(|cx| InputField::new(window, cx, ""));
        let editor = input.read(cx).editor().clone();
        editor.set_text(&current, window, cx);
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
        self.editing = Some(CellEdit {
            row: row_index,
            column,
            input,
            _blur_subscription: blur_subscription,
        });
        cx.notify();
    }

    /// Ends the cell's edit, writing what was typed when `save`. An emptied
    /// value is removed from the fixture.
    fn finish_editing(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        let typed = editing.input.read(cx).text(cx).trim().to_string();
        if editing.input.focus_handle(cx).contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
        if !save {
            return;
        }
        let Some(row) = self.rows.get(editing.row).cloned() else {
            return;
        };
        let Some(entry) = self
            .entries
            .as_ref()
            .and_then(|entries| entries.get(row.entry))
        else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let edit = match editing.column {
            None => {
                if typed == row.label {
                    return;
                }
                if !is_label(&typed) {
                    self.show_error(LABEL_FORMAT_MESSAGE, cx);
                    return;
                }
                if self.rows.iter().any(|other| other.label == typed) {
                    self.show_error(format!("The file has a fixture named {typed} already."), cx);
                    return;
                }
                rename_edit(&text, entry, &typed)
            }
            Some(column) => {
                let current = row.values.get(column).cloned().flatten();
                if current.as_ref().map_or("", |value| value.text.as_str()) == typed {
                    return;
                }
                let Some(key) = self.columns.get(column) else {
                    return;
                };
                set_attribute(&text, entry, key, &typed)
            }
        };
        if let Some(edit) = edit {
            self.buffer
                .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
        }
    }

    fn is_editing(&self, row: usize, column: Option<usize>) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|editing| editing.row == row && editing.column == column)
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self
            .selected
            .and_then(|(row, _)| self.rows.get(row))
            .and_then(|row| self.entries.as_ref()?.get(row.entry))
        else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let range = deletion_range(&text, entry);
        self.selected = None;
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
    }

    fn add_fixture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let table = self.table_name(cx).unwrap_or_default();
        let labels = self
            .rows
            .iter()
            .map(|row| row.label.clone())
            .collect::<Vec<_>>();
        let example_label = if labels.iter().any(|label| label == "one") {
            "two"
        } else {
            "one"
        };
        let usage = if table.is_empty() {
            "Its name in tests.".to_string()
        } else {
            format!("Its name in tests, as {table}(:{example_label}).")
        };
        // The attributes are typed in the table once it's added, which saves
        // a dialog with a field for every column.
        let spec = OptionsSpec {
            id: "rails-fixtures-add",
            title: "Add Fixture".into(),
            description: "Adds the fixture to the table, where its attributes are filled in."
                .into(),
            run_label: "Add",
            fields: vec![OptionField::text("label", "Label", usage, example_label)],
            build: Rc::new(move |values| {
                let label = values.text("label");
                if label.is_empty() {
                    return Err("Enter the label.");
                }
                if !is_label(label) {
                    return Err(LABEL_FORMAT_MESSAGE);
                }
                if labels.iter().any(|existing| existing == label) {
                    return Err("The file has that fixture already. Edit it instead.");
                }
                Ok(DialogCommand::Insert(label.to_string()))
            }),
        };
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        let insert: options_dialog::InsertHandler = Rc::new(move |label, window, cx| {
            this.update(cx, |this, cx| {
                if this.buffer.read(cx).version() != version {
                    this.show_error(
                        "The fixtures changed while the dialog was open. Try again.",
                        cx,
                    );
                    return;
                }
                let text = this.buffer.read(cx).text();
                let edit = append_to_file(&text, fixture_code(&label, &[]));
                this.buffer
                    .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
                this.reparse(cx);
                let Some(row) = this.rows.iter().position(|row| row.label == label) else {
                    return;
                };
                let column = (!this.columns.is_empty()).then_some(0);
                this.selected = Some((row, column));
                // The dialog gives focus back as it closes, so typing starts
                // once it has.
                let this = cx.weak_entity();
                window.defer(cx, move |window, cx| {
                    this.update(cx, |this, cx| this.start_editing(window, cx))
                        .log_err();
                });
            })
            .log_err();
        });
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_without_preview(
                        workspace,
                        spec,
                        FIXTURES_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let (row, _) = self.selected?;
        let entry = self.entries.as_ref()?.get(self.rows.get(row)?.entry)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(entry.start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn deploy_context_menu(
        &mut self,
        row: usize,
        column: Option<usize>,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some((row, column));
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit", EditCell.boxed_clone())
                .separator()
                .action("Show in Code", ShowFixtureInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteFixture.boxed_clone())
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
                Button::new("add-fixture", "Add Fixture")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .disabled(self.entries.is_none())
                    .tooltip(Tooltip::text(
                        "Adds a fixture, a row of the table for tests.",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.add_fixture(window, cx))),
            )
    }

    fn table_width(&self) -> Pixels {
        LABEL_COLUMN_WIDTH + VALUE_COLUMN_WIDTH * self.columns.len() as f32
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let heading = |text: String| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .truncate()
        };
        h_flex()
            .flex_none()
            .w(self.table_width())
            .py_0p5()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                div()
                    .w(LABEL_COLUMN_WIDTH)
                    .flex_none()
                    .px_2()
                    .child(heading("Label".to_string())),
            )
            .children(self.columns.iter().map(|column| {
                div()
                    .w(VALUE_COLUMN_WIDTH)
                    .flex_none()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(heading(column.clone()))
            }))
            .into_any_element()
    }

    fn render_cell(
        &self,
        row: usize,
        column: Option<usize>,
        text: String,
        color: Color,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected_cell = self.selected == Some((row, column));
        let input = self
            .editing
            .as_ref()
            .filter(|_| self.is_editing(row, column))
            .map(|editing| editing.input.read(cx).editor().render(window, cx));
        let cell_id = SharedString::from(format!(
            "fixture-cell-{row}-{}",
            column.map_or(0, |column| column + 1)
        ));
        let cell = div()
            .id(cell_id)
            .w(width)
            .flex_none()
            .min_w_0()
            .overflow_x_hidden();
        match input {
            Some(input) => cell
                .mx_1()
                .px_1()
                .rounded_sm()
                .bg(colors.editor_background)
                .border_1()
                .border_color(colors.border_focused)
                .text_sm()
                .child(input)
                .into_any_element(),
            None => cell
                .px_2()
                .when(selected_cell, |cell| {
                    cell.border_1().border_color(colors.border_focused)
                })
                .child(
                    Label::new(text)
                        .size(LabelSize::Small)
                        .color(color)
                        .buffer_font(cx)
                        .truncate(),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.deploy_context_menu(row, column, event.position, window, cx);
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.finish_editing(true, window, cx);
                    window.focus(&this.focus_handle, cx);
                    this.selected = Some((row, column));
                    cx.notify();
                    if event.click_count() >= 2 {
                        this.start_editing(window, cx);
                    }
                }))
                .into_any_element(),
        }
    }

    fn render_row(
        &self,
        index: usize,
        row: &FixtureRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected.is_some_and(|(selected, _)| selected == index);
        let mut cells = vec![self.render_cell(
            index,
            None,
            row.label.clone(),
            Color::Accent,
            LABEL_COLUMN_WIDTH,
            window,
            cx,
        )];
        for (column, value) in row.values.iter().enumerate() {
            // A value it takes from the fixture it merges in shows muted.
            let (text, color) = match value {
                Some(value) if value.inherited => (value.text.clone(), Color::Muted),
                Some(value) => (value.text.clone(), Color::Default),
                None => (String::new(), Color::Muted),
            };
            cells.push(self.render_cell(
                index,
                Some(column),
                text,
                color,
                VALUE_COLUMN_WIDTH,
                window,
                cx,
            ));
        }
        h_flex()
            .flex_none()
            .w(self.table_width())
            .py_0p5()
            .when(selected, |row| row.bg(colors.element_selected))
            .when(!selected, |row| {
                row.hover(|style| style.bg(colors.ghost_element_hover))
            })
            .children(cells)
            .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for FixturesEditor {}

impl Focusable for FixturesEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for FixturesEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .file()
            .and_then(|file| file.path().file_name().map(|name| name.to_string()))
            .unwrap_or_else(|| "Fixtures".to_string())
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

impl Render for FixturesEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsFixturesEditor");
        // Keys such as Backspace act on the selected fixture only while
        // nothing is being typed in.
        let typing = self
            .editing
            .as_ref()
            .is_some_and(|editing| editing.input.focus_handle(cx).contains_focused(window, cx));
        if !typing {
            key_context.add("not_editing");
        }
        let message: Option<SharedString> = if self.entries.is_none() {
            Some(
                "The file holds YAML or ERB the visual editor can't show. Switch to Code to change it."
                    .into(),
            )
        } else if self.rows.is_empty() {
            Some("No fixtures yet. Use Add Fixture to add one.".into())
        } else {
            None
        };
        let rows = self.rows.clone();
        let rendered = rows
            .iter()
            .enumerate()
            .map(|(index, row)| self.render_row(index, row, window, cx))
            .collect::<Vec<_>>();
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
                this.select_row_offset(1, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                this.finish_editing(true, window, cx);
                this.select_row_offset(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| {
                if this.editing.is_some() {
                    this.finish_editing(true, window, cx);
                } else {
                    this.start_editing(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| {
                if this.editing.is_some() {
                    this.finish_editing(false, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(
                cx.listener(|this, _: &SelectNextCell, _, cx| this.select_column_offset(1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectPreviousCell, _, cx| {
                    this.select_column_offset(-1, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &EditCell, window, cx| this.start_editing(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteFixture, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowFixtureInCode, window, cx| {
                    this.show_in_code(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            .child(self.render_toolbar(cx))
            // The table scrolls sideways as a whole, header included, and its
            // rows scroll up and down under the header, which stays. Each
            // scrollbar goes on a wrapper rather than on what it scrolls: there
            // it would scroll with the content.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("fixtures-sideways")
                            .size_full()
                            .overflow_x_scroll()
                            .track_scroll(&self.horizontal_scroll_handle)
                            .child(
                                v_flex()
                                    .h_full()
                                    .min_w_full()
                                    .w(self.table_width())
                                    .when(!self.rows.is_empty(), |table| {
                                        table.child(self.render_header(cx))
                                    })
                                    .child(
                                        v_flex()
                                            .id("fixtures")
                                            .flex_1()
                                            .min_h_0()
                                            .pb_2()
                                            .overflow_y_scroll()
                                            .track_scroll(&self.scroll_handle)
                                            .children(rendered)
                                            .when_some(message, |list, message| {
                                                list.child(
                                                    div().p_2().child(
                                                        Label::new(message)
                                                            .size(LabelSize::Small)
                                                            .color(Color::Muted),
                                                    ),
                                                )
                                            }),
                                    ),
                            )
                            .custom_scrollbars(
                                Scrollbars::new(ScrollAxes::Horizontal)
                                    .tracked_scroll_handle(&self.horizontal_scroll_handle),
                                window,
                                cx,
                            ),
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

    const FIXTURES: &str = r#"# Read about fixtures at https://api.rubyonrails.org/classes/ActiveRecord/FixtureSet.html

DEFAULTS: &DEFAULTS
  profession: Engineer

one:
  <<: *DEFAULTS
  name: Ana
  customer: two

two:
  name: Bo
  nickname: B
"#;

    #[test]
    fn test_fixture_location() {
        assert_eq!(
            fixture_location("test/fixtures/customers.yml"),
            Some(("", "customers".to_string()))
        );
        assert_eq!(
            fixture_location("blog/spec/fixtures/admin/users.yml"),
            Some(("blog", "admin_users".to_string()))
        );
        assert_eq!(fixture_location("test/fixtures/files/data.yml"), None);
        assert_eq!(fixture_location("config/database.yml"), None);
    }

    #[test]
    fn test_fixture_columns() {
        let schema = parse_schema(
            "create_table \"orders\", force: :cascade do |t|\n  t.string \"name\"\n  t.string \"profession\"\n  t.bigint \"customer_id\"\n  t.string \"owner_type\"\n  t.bigint \"owner_id\"\n  t.datetime \"created_at\", null: false\nend\n",
        );
        let entries = parse_yaml(FIXTURES).expect("it parses");
        assert_eq!(
            fixture_columns(schema.tables.first(), &entries),
            vec!["name", "profession", "customer", "owner", "nickname"]
        );
        assert_eq!(
            fixture_columns(None, &entries),
            vec!["profession", "name", "customer", "nickname"]
        );
    }

    #[test]
    fn test_fixture_values() {
        let entries = parse_yaml(FIXTURES).expect("it parses");
        let found = fixtures(&entries);
        let labels = found
            .iter()
            .map(|(_, entry)| entry.key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, vec!["one", "two"]);
        let one = found[0].1;
        let profession = lookup(FIXTURES, &entries, one, "profession").expect("it inherits");
        assert_eq!(profession.text, "Engineer");
        assert!(profession.inherited);

        let (range, label) = rename_edit(FIXTURES, found[1].1, "three").expect("it renames");
        let mut edited = FIXTURES.to_string();
        edited.replace_range(range, &label);
        assert!(edited.contains("\nthree:\n  name: Bo\n"));

        assert_eq!(
            fixture_code(
                "three",
                &[
                    ("name".to_string(), "Cy".to_string()),
                    ("nickname".to_string(), String::new())
                ]
            ),
            "three:\n  name: Cy\n"
        );
    }

    #[test]
    fn test_new_fixture_gets_its_first_attribute() {
        let text = format!("{FIXTURES}\n{}", fixture_code("three", &[]));
        assert!(text.ends_with("\nthree: {}\n"));
        let entries = parse_yaml(&text).expect("it parses");
        let found = fixtures(&entries);
        let three = found
            .iter()
            .find(|(_, entry)| entry.key == "three")
            .expect("the new fixture shows")
            .1;
        assert!(set_attribute(&text, three, "name", "").is_none());
        let (range, code) = set_attribute(&text, three, "name", "Cy").expect("it sets the name");
        let mut edited = text;
        edited.replace_range(range, &code);
        assert!(edited.ends_with("\nthree:\n  name: Cy\n"));
    }
}
