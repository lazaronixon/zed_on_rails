//! A read-only view of the schemas Active Record dumps in `db`, such as
//! `db/schema.rb` and `db/queue_schema.rb`: their tables, with columns,
//! indexes and foreign keys. The schema changes through migrations, so the
//! view only shows it.

use anyhow::Result;
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Font, FontWeight,
    Pixels, Render, ScrollHandle, Subscription, Task, WeakEntity, Window, actions, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{WithScrollbar as _, prelude::*};
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

actions!(
    schema_editor,
    [
        /// Shows the code, with the cursor on the selected table.
        ShowTableInCode,
    ]
);

const NAME_COLUMN_WIDTH: Pixels = px(220.);
const TYPE_COLUMN_WIDTH: Pixels = px(110.);
const NULL_COLUMN_WIDTH: Pixels = px(80.);
const DEFAULT_COLUMN_WIDTH: Pixels = px(160.);

// The file

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Schema {
    pub(crate) version: Option<String>,
    pub(crate) extensions: Vec<String>,
    /// Postgres enum types, with their values.
    pub(crate) enums: Vec<(String, Vec<String>)>,
    pub(crate) tables: Vec<Table>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Table {
    pub(crate) name: String,
    /// Its `create_table` options but `force:`, such as `id: false`.
    pub(crate) options: Vec<String>,
    pub(crate) columns: Vec<Column>,
    pub(crate) indexes: Vec<Index>,
    pub(crate) foreign_keys: Vec<ForeignKey>,
    /// Where its `create_table` starts.
    pub(crate) start: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Column {
    pub(crate) name: String,
    pub(crate) column_type: String,
    pub(crate) null: bool,
    pub(crate) default: Option<String>,
    /// Its other options, such as `limit: 255`.
    pub(crate) options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Index {
    pub(crate) columns: Vec<String>,
    pub(crate) unique: bool,
    /// Its other options, such as `name:` and `where:`.
    pub(crate) options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForeignKey {
    pub(crate) to_table: String,
    /// Its options, such as `column: "job_id"` and `on_delete: :cascade`.
    pub(crate) options: Vec<String>,
}

/// The parts of `arguments` between the commas outside strings and
/// brackets.
fn split_options(arguments: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut quote = None;
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in arguments.char_indices() {
        match quote {
            Some(close) if character == close => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(arguments[start..index].trim().to_string());
                    start = index + 1;
                }
                _ => {}
            },
        }
    }
    let last = arguments[start..].trim();
    if !last.is_empty() {
        parts.push(last.to_string());
    }
    parts
}

/// What the string literal `code` holds, when it's one.
fn unquote(code: &str) -> Option<String> {
    let code = code.trim();
    code.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            code.strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .map(str::to_string)
}

/// The strings in the array literal `code`, or the one string it is.
fn string_list(code: &str) -> Vec<String> {
    let code = code.trim();
    match code
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        Some(inner) => split_options(inner)
            .iter()
            .filter_map(|item| unquote(item))
            .collect(),
        None => unquote(code).into_iter().collect(),
    }
}

/// The value of `key:` among `options`, and the options without it.
fn take_option(options: Vec<String>, key: &str) -> (Option<String>, Vec<String>) {
    let prefix = format!("{key}:");
    let mut value = None;
    let rest = options
        .into_iter()
        .filter(|option| match option.strip_prefix(&prefix) {
            Some(found) if value.is_none() => {
                value = Some(found.trim().to_string());
                false
            }
            _ => true,
        })
        .collect();
    (value, rest)
}

pub(crate) fn parse_schema(text: &str) -> Schema {
    let mut schema = Schema::default();
    let mut current: Option<Table> = None;
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(table) = current.as_mut() {
            if line == "end" {
                if let Some(table) = current.take() {
                    schema.tables.push(table);
                }
                continue;
            }
            let Some(rest) = line.strip_prefix("t.") else {
                continue;
            };
            let (method, arguments) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let arguments = split_options(arguments);
            let Some((first, options)) = arguments.split_first() else {
                continue;
            };
            if method == "index" {
                let (unique, options) = take_option(options.to_vec(), "unique");
                table.indexes.push(Index {
                    columns: string_list(first),
                    unique: unique.as_deref() == Some("true"),
                    options,
                });
            } else if let Some(name) = unquote(first) {
                let (null, options) = take_option(options.to_vec(), "null");
                let (default, options) = take_option(options, "default");
                table.columns.push(Column {
                    name,
                    column_type: method.to_string(),
                    null: null.as_deref() != Some("false"),
                    default,
                    options,
                });
            }
            continue;
        }
        let (method, arguments) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match method {
            "create_table" => {
                let arguments = arguments.trim_end();
                let arguments = arguments
                    .strip_suffix("|t|")
                    .and_then(|rest| rest.trim_end().strip_suffix("do"))
                    .unwrap_or(arguments);
                let arguments = split_options(arguments);
                let Some((first, options)) = arguments.split_first() else {
                    continue;
                };
                let (_, options) = take_option(options.to_vec(), "force");
                current = Some(Table {
                    name: unquote(first).unwrap_or_default(),
                    options,
                    start: line_start + (raw_line.len() - raw_line.trim_start().len()),
                    ..Table::default()
                });
            }
            "add_index" => {
                let arguments = split_options(arguments);
                if let [table, columns, options @ ..] = arguments.as_slice()
                    && let Some(table) = unquote(table)
                {
                    let (unique, options) = take_option(options.to_vec(), "unique");
                    let index = Index {
                        columns: string_list(columns),
                        unique: unique.as_deref() == Some("true"),
                        options,
                    };
                    if let Some(found) = schema.tables.iter_mut().find(|found| found.name == table)
                    {
                        found.indexes.push(index);
                    }
                }
            }
            "add_foreign_key" => {
                let arguments = split_options(arguments);
                if let [from, to, options @ ..] = arguments.as_slice()
                    && let (Some(from), Some(to_table)) = (unquote(from), unquote(to))
                    && let Some(table) = schema.tables.iter_mut().find(|table| table.name == from)
                {
                    table.foreign_keys.push(ForeignKey {
                        to_table,
                        options: options.to_vec(),
                    });
                }
            }
            "enable_extension" => schema.extensions.extend(unquote(arguments)),
            "create_enum" => {
                let arguments = split_options(arguments);
                if let [name, values, ..] = arguments.as_slice()
                    && let Some(name) = unquote(name)
                {
                    schema.enums.push((name, string_list(values)));
                }
            }
            _ => {
                if let Some(start) = line.find("version:") {
                    let version = line[start + "version:".len()..]
                        .trim()
                        .trim_end_matches(|character| character == ')' || character == ' ')
                        .trim_end_matches(" do")
                        .trim_end_matches(')');
                    schema.version = Some(version.to_string());
                }
            }
        }
    }
    schema
}

// Opening the view

pub(crate) struct SchemaVisualEditor;

impl VisualEditorProvider for SchemaVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_schema_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| SchemaView::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual.downcast::<SchemaView>()?.read(cx).selected_point(cx)
    }
}

/// Whether `path` is a schema Active Record dumps: `db/schema.rb`, or one
/// of another database's, such as `db/queue_schema.rb`.
pub(crate) fn is_schema_path(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let in_db = path == format!("db/{file_name}") || path.ends_with(&format!("/db/{file_name}"));
    in_db && (file_name == "schema.rb" || file_name.ends_with("_schema.rb"))
}

// The view

pub(crate) struct SchemaView {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    schema: Schema,
    /// The selected table, by index.
    selected: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl SchemaView {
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
            schema: Schema::default(),
            selected: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.schema = parse_schema(&self.buffer.read(cx).text());
        if self
            .selected
            .is_some_and(|selected| selected >= self.schema.tables.len())
        {
            self.selected = None;
        }
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let count = self.schema.tables.len();
        if count == 0 {
            return;
        }
        self.selected = Some(match self.selected {
            Some(current) => current.saturating_add_signed(offset).min(count - 1),
            None if offset < 0 => count - 1,
            None => 0,
        });
        cx.notify();
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let table = self.schema.tables.get(self.selected?)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(table.start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn muted(text: impl Into<SharedString>) -> Label {
        Label::new(text).size(LabelSize::Small).color(Color::Muted)
    }

    fn cell(width: Option<Pixels>, child: impl IntoElement) -> Div {
        let cell = div().min_w_0().overflow_x_hidden().px_2().child(child);
        match width {
            Some(width) => cell.w(width).flex_none(),
            None => cell.flex_1(),
        }
    }

    fn render_summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut parts = vec![format!(
            "{} {}",
            self.schema.tables.len(),
            if self.schema.tables.len() == 1 {
                "table"
            } else {
                "tables"
            }
        )];
        if let Some(version) = &self.schema.version {
            parts.push(format!("version {version}"));
        }
        if !self.schema.extensions.is_empty() {
            parts.push(format!("extensions: {}", self.schema.extensions.join(", ")));
        }
        v_flex()
            .flex_none()
            .gap_0p5()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(Self::muted(parts.join(" · ")))
            .children(
                self.schema.enums.iter().map(|(name, values)| {
                    Self::muted(format!("enum {name}: {}", values.join(", ")))
                }),
            )
            .child(Self::muted(
                "Generated from the migrations. Change the schema with a migration.",
            ))
            .into_any_element()
    }

    fn render_table(&self, index: usize, table: &Table, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let heading = h_flex()
            .id(("schema-table", index))
            .flex_none()
            .w_full()
            .gap_2()
            .px_2()
            .py_1()
            .when(selected, |row| row.bg(colors.element_selected))
            .when(!selected, |row| {
                row.hover(|style| style.bg(colors.ghost_element_hover))
            })
            .child(
                Label::new(table.name.clone())
                    .color(Color::Accent)
                    .weight(FontWeight::SEMIBOLD)
                    .buffer_font(cx),
            )
            .when(!table.options.is_empty(), |row| {
                row.child(Self::muted(table.options.join(", ")))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.selected = Some(index);
                cx.notify();
                if event.click_count() >= 2 {
                    this.show_in_code(window, cx);
                }
            }));
        let column_header = h_flex()
            .w_full()
            .child(Self::cell(Some(NAME_COLUMN_WIDTH), Self::muted("Column")))
            .child(Self::cell(Some(TYPE_COLUMN_WIDTH), Self::muted("Type")))
            .child(Self::cell(Some(NULL_COLUMN_WIDTH), Self::muted("Null")))
            .child(Self::cell(
                Some(DEFAULT_COLUMN_WIDTH),
                Self::muted("Default"),
            ))
            .child(Self::cell(None, Self::muted("Options")));
        let columns = table.columns.iter().map(|column| {
            h_flex()
                .w_full()
                .py_0p5()
                .child(Self::cell(
                    Some(NAME_COLUMN_WIDTH),
                    Label::new(column.name.clone())
                        .size(LabelSize::Small)
                        .buffer_font(cx)
                        .truncate(),
                ))
                .child(Self::cell(
                    Some(TYPE_COLUMN_WIDTH),
                    Label::new(column.column_type.clone())
                        .size(LabelSize::Small)
                        .color(Color::Accent)
                        .buffer_font(cx),
                ))
                .child(Self::cell(
                    Some(NULL_COLUMN_WIDTH),
                    Self::muted(if column.null { "" } else { "not null" }),
                ))
                .child(Self::cell(
                    Some(DEFAULT_COLUMN_WIDTH),
                    Label::new(column.default.clone().unwrap_or_default())
                        .size(LabelSize::Small)
                        .buffer_font(cx)
                        .truncate(),
                ))
                .child(Self::cell(
                    None,
                    Self::muted(column.options.join(", ")).truncate(),
                ))
        });
        let indexes = table.indexes.iter().map(|index| {
            let mut text = format!("index on {}", index.columns.join(", "));
            if index.unique {
                text.push_str(", unique");
            }
            for option in &index.options {
                text.push_str(", ");
                text.push_str(option);
            }
            h_flex()
                .w_full()
                .py_0p5()
                .child(Self::cell(None, Self::muted(text).truncate()))
        });
        let foreign_keys = table.foreign_keys.iter().map(|foreign_key| {
            let mut text = format!("references {}", foreign_key.to_table);
            for option in &foreign_key.options {
                text.push_str(", ");
                text.push_str(option);
            }
            h_flex()
                .w_full()
                .py_0p5()
                .child(Self::cell(None, Self::muted(text).truncate()))
        });
        v_flex()
            .flex_none()
            .w_full()
            .pb_2()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(heading)
            .child(column_header)
            .children(columns)
            .children(indexes)
            .children(foreign_keys)
            .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for SchemaView {}

impl Focusable for SchemaView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for SchemaView {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .file()
            .and_then(|file| file.path().file_name().map(|name| name.to_string()))
            .unwrap_or_else(|| "Schema".to_string())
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

impl Render for SchemaView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let tables = self.schema.tables.clone();
        let rows = tables
            .iter()
            .enumerate()
            .map(|(index, table)| self.render_table(index, table, cx))
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsSchemaView")
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowTableInCode, window, cx| this.show_in_code(window, cx)),
            )
            .child(self.render_summary(cx))
            // The scrollbar goes on a wrapper rather than on the list: on the
            // list it would scroll with the rows and count toward their height.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("schema-tables")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when(tables.is_empty(), |list| {
                                list.child(
                                    div()
                                        .p_2()
                                        .child(Self::muted("The schema has no tables yet.")),
                                )
                            }),
                    )
                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = r#"ActiveRecord::Schema[8.1].define(version: 2026_12_23_153759) do
  enable_extension "plpgsql"
  create_enum "status", ["draft", "published"]

  create_table "customers", force: :cascade do |t|
    t.string "name", null: false
    t.integer "visits", default: 0, null: false
    t.decimal "balance", precision: 10, scale: 2
    t.datetime "created_at", null: false
    t.index [ "name", "visits" ], name: "index_customers_on_name_and_visits", unique: true
  end

  create_table "taggings", id: false, force: :cascade do |t|
    t.bigint "customer_id"
  end

  add_index "taggings", ["customer_id"], name: "index_taggings_on_customer_id"
  add_foreign_key "taggings", "customers", on_delete: :cascade
end
"#;

    #[test]
    fn test_parse_schema() {
        let schema = parse_schema(SCHEMA);
        assert_eq!(schema.version.as_deref(), Some("2026_12_23_153759"));
        assert_eq!(schema.extensions, vec!["plpgsql"]);
        assert_eq!(
            schema.enums,
            vec![(
                "status".to_string(),
                vec!["draft".to_string(), "published".to_string()]
            )]
        );
        let names = schema
            .tables
            .iter()
            .map(|table| table.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["customers", "taggings"]);

        let customers = &schema.tables[0];
        assert!(customers.options.is_empty());
        assert_eq!(
            customers.columns[1],
            Column {
                name: "visits".to_string(),
                column_type: "integer".to_string(),
                null: false,
                default: Some("0".to_string()),
                options: Vec::new(),
            }
        );
        assert_eq!(
            customers.columns[2].options,
            vec!["precision: 10", "scale: 2"]
        );
        assert!(customers.columns[2].null);
        assert_eq!(customers.indexes[0].columns, vec!["name", "visits"]);
        assert!(customers.indexes[0].unique);

        let taggings = &schema.tables[1];
        assert_eq!(taggings.options, vec!["id: false"]);
        assert_eq!(taggings.indexes[0].columns, vec!["customer_id"]);
        assert_eq!(taggings.foreign_keys[0].to_table, "customers");
        assert_eq!(
            taggings.foreign_keys[0].options,
            vec!["on_delete: :cascade"]
        );
        assert_eq!(&SCHEMA[taggings.start..taggings.start + 12], "create_table");
    }

    #[test]
    fn test_is_schema_path() {
        assert!(is_schema_path("db/schema.rb"));
        assert!(is_schema_path("db/queue_schema.rb"));
        assert!(is_schema_path("blog/db/cache_schema.rb"));
        assert!(!is_schema_path("db/seeds.rb"));
        assert!(!is_schema_path("app/models/schema.rb"));
    }
}
