use std::{path::PathBuf, rc::Rc};

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Task, WeakEntity, Window,
};
use ui::{IconButton, Modal, ModalFooter, ModalHeader, Tooltip, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    combo_box::{combo_box, select_box},
    command_preview,
    project_facts::{ProjectFacts, RESOURCE_ACTIONS, Source},
    run_rails_command,
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// The column types offered for a field, as `rails generate model` spells them.
const FIELD_TYPES: [(&str, &str); 22] = [
    ("string", "String"),
    ("text", "Text"),
    ("integer", "Integer"),
    ("bigint", "Big integer"),
    ("float", "Float"),
    ("decimal", "Decimal"),
    ("uuid", "UUID"),
    ("json", "JSON"),
    ("jsonb", "JSONB"),
    ("boolean", "Boolean"),
    ("date", "Date"),
    ("datetime", "Date and time"),
    ("time", "Time"),
    ("timestamp", "Timestamp"),
    ("binary", "Binary"),
    ("references", "Reference"),
    ("references{polymorphic}", "Polymorphic reference"),
    ("attachment", "Attachment"),
    ("attachments", "Attachments"),
    ("rich_text", "Rich text"),
    ("digest", "Password digest"),
    ("token", "Secure token"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldIndex {
    #[default]
    None,
    Index,
    Unique,
}

impl FieldIndex {
    const ALL: [Self; 3] = [Self::None, Self::Index, Self::Unique];

    fn label(self) -> &'static str {
        match self {
            Self::None => "No index",
            Self::Index => "Index",
            Self::Unique => "Unique",
        }
    }

    fn suffix(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Index => Some("index"),
            Self::Unique => Some("uniq"),
        }
    }
}

/// Attachments and rich text are kept in other tables, so they have no column
/// to make `null: false`.
fn has_column(field_type: &str) -> bool {
    !matches!(field_type, "attachment" | "attachments" | "rich_text")
}

/// The generator always makes a reference column `null: false`, so it gets
/// no null choice, and its index is written out, since otherwise whether it
/// gets one depends on the Indexes for references switch.
fn is_reference(field_type: &str) -> bool {
    field_type.starts_with("references")
}

fn is_valid_size(field_type: &str, size: &str) -> bool {
    let is_number = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    if field_type == "decimal" {
        size.replace(' ', "")
            .split_once(',')
            .is_some_and(|(precision, scale)| is_number(precision) && is_number(scale))
    } else {
        is_number(size)
    }
}

/// Whether a type takes a size in braces: a limit, such as `string{40}`, or
/// a precision and scale, such as `decimal{10,2}`.
fn takes_size(field_type: &str) -> bool {
    matches!(
        field_type,
        "string" | "text" | "binary" | "integer" | "decimal"
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelField {
    pub name: String,
    /// A type from the generator's list, such as `string` or `references`.
    pub field_type: String,
    /// The limit, or a decimal's precision and scale, such as `10,2`.
    pub size: String,
    pub index: FieldIndex,
    /// Writes `!`, which makes the column `null: false`.
    pub not_null: bool,
}

impl ModelField {
    /// The field as the generator takes it, such as `email:string!:uniq`.
    pub(crate) fn argument(&self) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty() {
            return None;
        }
        let mut argument = format!("{name}:{}", self.field_type);
        let size = self.size.trim().replace(' ', "");
        if !size.is_empty() && takes_size(&self.field_type) {
            argument.push_str(&format!("{{{size}}}"));
        }
        if self.not_null && has_column(&self.field_type) && !is_reference(&self.field_type) {
            argument.push('!');
        }
        let index = if has_column(&self.field_type) {
            self.index
        } else {
            FieldIndex::None
        };
        if let Some(suffix) = index.suffix() {
            argument.push(':');
            argument.push_str(suffix);
        }
        Some(argument)
    }
}

/// The generators that create a model from a list of fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelGenerator {
    /// A model with its migration.
    #[default]
    Model,
    /// A model plus a controller and a `resources` route.
    Resource,
    /// A resource whose controller has every RESTful action, with views.
    Scaffold,
    /// A scaffold's controller and views for a model that already exists.
    ScaffoldController,
}

impl ModelGenerator {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "model" => Some(Self::Model),
            "resource" => Some(Self::Resource),
            "scaffold" => Some(Self::Scaffold),
            "scaffold_controller" => Some(Self::ScaffoldController),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Resource => "resource",
            Self::Scaffold => "scaffold",
            Self::ScaffoldController => "scaffold_controller",
        }
    }

    fn has_model(self) -> bool {
        self != Self::ScaffoldController
    }

    fn has_controller(self) -> bool {
        self != Self::Model
    }

    /// Whether the controller gets every RESTful action, which brings the
    /// API-only and system test options.
    fn is_scaffold(self) -> bool {
        matches!(self, Self::Scaffold | Self::ScaffoldController)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelGeneratorOptions {
    pub generator: ModelGenerator,
    pub name: String,
    pub fields: Vec<ModelField>,
    /// Only used by generators that make a model, like the switches from
    /// `migration` to `fixture`.
    pub parent: String,
    /// The existing model a [`ModelGenerator::ScaffoldController`] is for,
    /// when it isn't the one its name implies.
    pub model_name: String,
    /// The controller's action names, separated by spaces or commas. Only
    /// used by [`ModelGenerator::Resource`].
    pub actions: String,
    /// Only used by scaffolds, like `system_tests`.
    pub api: bool,
    pub system_tests: bool,
    /// Only used by generators that make a controller, like `helper` and `views`.
    pub resource_route: bool,
    pub helper: bool,
    pub views: bool,
    pub migration: bool,
    pub timestamps: bool,
    pub indexes: bool,
    pub fixture: bool,
    pub tests: bool,
    pub pretend: bool,
    pub force: bool,
}

impl Default for ModelGeneratorOptions {
    fn default() -> Self {
        Self {
            generator: ModelGenerator::default(),
            name: String::new(),
            fields: Vec::new(),
            parent: String::new(),
            model_name: String::new(),
            actions: String::new(),
            api: false,
            system_tests: false,
            resource_route: true,
            helper: true,
            views: true,
            migration: true,
            timestamps: true,
            indexes: true,
            fixture: true,
            tests: true,
            pretend: false,
            force: false,
        }
    }
}

impl ModelGeneratorOptions {
    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec![
            "generate".to_string(),
            self.generator.name().to_string(),
            self.name.trim().to_string(),
        ];
        arguments.extend(self.fields.iter().filter_map(ModelField::argument));
        let has_model = self.generator.has_model();
        let parent = self.parent.trim();
        if has_model && !parent.is_empty() {
            arguments.push(format!("--parent={parent}"));
        }
        let model_name = self.model_name.trim();
        if self.generator == ModelGenerator::ScaffoldController && !model_name.is_empty() {
            arguments.push(format!("--model-name={model_name}"));
        }
        let has_controller = self.generator.has_controller();
        let is_scaffold = self.generator.is_scaffold();
        let has_views = !(is_scaffold && self.api);
        if self.generator == ModelGenerator::Resource {
            let actions: Vec<&str> = self
                .actions
                .split(|character: char| character.is_whitespace() || character == ',')
                .filter(|action| !action.is_empty())
                .collect();
            if !actions.is_empty() {
                arguments.push("--actions".to_string());
                arguments.extend(actions.into_iter().map(str::to_string));
                // Otherwise the controller also adds a `get` route per action,
                // which the `resources` route already covers.
                if self.resource_route {
                    arguments.push("--skip-routes".to_string());
                }
            }
        }
        let flags = [
            (is_scaffold && self.api, "--api"),
            (
                has_controller && !self.resource_route,
                "--no-resource-route",
            ),
            (has_controller && !self.helper, "--no-helper"),
            (
                has_controller && has_views && !self.views,
                "--no-template-engine",
            ),
            (
                is_scaffold && has_views && self.system_tests,
                "--system-tests=true",
            ),
            (has_model && !self.migration, "--no-migration"),
            (has_model && !self.timestamps, "--no-timestamps"),
            (has_model && !self.indexes, "--no-indexes"),
            (has_model && !self.fixture, "--no-fixture"),
            (!self.tests, "--no-test-framework"),
            (self.pretend, "--pretend"),
            (self.force, "--force"),
        ];
        arguments.extend(
            flags
                .into_iter()
                .filter(|(enabled, _)| *enabled)
                .map(|(_, flag)| flag.to_string()),
        );
        arguments
    }
}

/// A field row in the dialog. `id` stays the same while rows are added and
/// removed, so each row keeps its own element ids.
struct FieldRow {
    id: usize,
    name_input: Entity<InputField>,
    size_input: Entity<InputField>,
    field_type: &'static str,
    index: FieldIndex,
    not_null: bool,
    _subscriptions: Vec<Subscription>,
}

/// The Fields section that the generator dialogs share: one row per column,
/// with its name, type and index.
pub(crate) struct FieldList {
    rows: Vec<FieldRow>,
    next_id: usize,
    description: SharedString,
    /// The table's columns when the fields name columns to remove, which
    /// takes only a name and a type.
    removing_columns: Option<Vec<String>>,
}

impl FieldList {
    pub(crate) fn new(
        description: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            rows: Vec::new(),
            next_id: 0,
            description: description.into(),
            removing_columns: None,
        };
        this.push(window, cx);
        this
    }

    pub(crate) fn set_description(
        &mut self,
        description: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.description = description.into();
        cx.notify();
    }

    /// Makes the fields name columns to remove, suggesting `columns`, or,
    /// with `None`, columns to add.
    pub(crate) fn set_removing_columns(
        &mut self,
        columns: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        if self.removing_columns != columns {
            self.removing_columns = columns;
            cx.notify();
        }
    }

    pub(crate) fn fields(&self, cx: &App) -> Vec<ModelField> {
        let removing = self.removing_columns.is_some();
        self.rows
            .iter()
            .map(|row| ModelField {
                name: row.name_input.read(cx).text(cx),
                field_type: row.field_type.to_string(),
                size: if removing {
                    String::new()
                } else {
                    row.size_input.read(cx).text(cx)
                },
                index: if removing {
                    FieldIndex::None
                } else {
                    row.index
                },
                not_null: row.not_null && !removing,
            })
            .collect()
    }

    fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputField> {
        let name_input = cx.new(|cx| InputField::new(window, cx, "Field name").tab_index(0));
        let size_input = cx.new(|cx| InputField::new(window, cx, "Size").tab_index(0));
        let subscriptions = settings_layout::redraw_on_edit([&name_input, &size_input], window, cx);
        self.rows.push(FieldRow {
            id: self.next_id,
            name_input: name_input.clone(),
            size_input,
            field_type: FIELD_TYPES[0].0,
            index: FieldIndex::default(),
            not_null: false,
            _subscriptions: subscriptions,
        });
        self.next_id += 1;
        name_input
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name_input = self.push(window, cx);
        window.focus(&name_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        self.rows.retain(|row| row.id != id);
        cx.notify();
    }

    fn update_row(&mut self, id: usize, update: impl FnOnce(&mut FieldRow)) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            update(row);
        }
    }

    fn render_row(
        &self,
        row: &FieldRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        let id = row.id;
        let type_label = FIELD_TYPES
            .iter()
            .find(|(field_type, _)| *field_type == row.field_type)
            .map_or(row.field_type, |(_, label)| label);
        let type_entries = FIELD_TYPES
            .iter()
            .map(|&(field_type, label)| {
                let this = this.clone();
                DropdownEntry {
                    label: label.into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.update_row(id, |row| {
                                row.field_type = field_type;
                                if is_reference(field_type) && row.index == FieldIndex::None {
                                    row.index = FieldIndex::Index;
                                }
                            });
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let reference = is_reference(row.field_type);
        let index_choices: &[FieldIndex] = if reference {
            &[FieldIndex::Index, FieldIndex::Unique]
        } else {
            &FieldIndex::ALL
        };
        let index_entries = index_choices
            .iter()
            .copied()
            .map(|index| {
                let this = this.clone();
                DropdownEntry {
                    label: index.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.update_row(id, |row| row.index = index);
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let null_label = |not_null: bool| if not_null { "Not null" } else { "Nullable" };
        let null_entries = [false, true]
            .into_iter()
            .map(|not_null| {
                let this = this.clone();
                DropdownEntry {
                    label: null_label(not_null).into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.update_row(id, |row| row.not_null = not_null);
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();

        let removing = self.removing_columns.is_some();
        let name_control = match &self.removing_columns {
            Some(columns) => combo_box(
                &format!("field-name-{id}"),
                &row.name_input,
                columns.clone(),
                false,
                window,
                cx,
            ),
            None => row.name_input.clone().into_any_element(),
        };

        h_flex()
            .w_full()
            .py_1()
            .gap_2()
            .child(div().flex_1().min_w_0().child(name_control))
            .child(settings_layout::dropdown(
                &format!("field-type-{id}"),
                type_label,
                type_entries,
                window,
                cx,
            ))
            .when(!removing && takes_size(row.field_type), |this| {
                this.child(div().w(rems(5.)).child(row.size_input.clone()))
            })
            .when(
                !removing && has_column(row.field_type) && !reference,
                |this| {
                    this.child(settings_layout::dropdown(
                        &format!("field-null-{id}"),
                        null_label(row.not_null),
                        null_entries,
                        window,
                        cx,
                    ))
                },
            )
            .when(!removing && has_column(row.field_type), |this| {
                this.child(settings_layout::dropdown(
                    &format!("field-index-{id}"),
                    row.index.label(),
                    index_entries,
                    window,
                    cx,
                ))
            })
            .child(
                IconButton::new(("remove-field", id), IconName::Trash)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Muted)
                    .tooltip(Tooltip::text("Remove"))
                    .tab_index(0isize)
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx))),
            )
            .into_any_element()
    }
}

impl Render for FieldList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .map(|row| self.render_row(row, window, cx))
            .collect();
        v_flex()
            .w_full()
            .child(settings_layout::section_header("Fields", cx))
            .child(
                Label::new(self.description.clone())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(v_flex().w_full().pt_1().children(rows))
            .child(
                h_flex().pt_1().child(
                    Button::new("add-field", "Add Field")
                        .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                        .style(ButtonStyle::Subtle)
                        .tab_index(0isize)
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                ),
            )
    }
}

pub(crate) struct ModelGeneratorDialog {
    generator: ModelGenerator,
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    parent_input: Entity<InputField>,
    model_name_input: Entity<InputField>,
    actions_input: Entity<InputField>,
    fields: Entity<FieldList>,
    api: bool,
    system_tests: bool,
    resource_route: bool,
    helper: bool,
    views: bool,
    migration: bool,
    timestamps: bool,
    indexes: bool,
    fixture: bool,
    tests: bool,
    pretend: bool,
    force: bool,
    /// Whether the footer says why it can't run yet: once a field has
    /// changed or Enter was pressed.
    show_error: bool,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ModelGeneratorDialog {
    pub(crate) fn new(
        generator: ModelGenerator,
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load_facts =
            ProjectFacts::load_root_into(project_root, cx, |this: &mut Self, facts| {
                this.facts = facts
            });
        let defaults = ModelGeneratorOptions::default();
        let name_input = cx.new(|cx| InputField::new(window, cx, "admin/account").tab_index(0));
        let parent_input =
            cx.new(|cx| InputField::new(window, cx, "ApplicationRecord").tab_index(0));
        let model_name_input = cx.new(|cx| InputField::new(window, cx, "Account").tab_index(0));
        let actions_input = cx.new(|cx| InputField::new(window, cx, "index show").tab_index(0));
        let fields = cx.new(|cx| {
            let description = if generator.has_model() {
                "The model's columns. Timestamps are added for you, and fields left \
                 without a name are skipped. Size is a limit, such as 40, or a decimal's \
                 precision and scale, such as 10,2."
            } else {
                "The model's attributes, shown in the views and used by the tests. \
                 Nothing is added to the database."
            };
            FieldList::new(description, window, cx)
        });
        let mut subscriptions = settings_layout::on_edit(
            [
                &name_input,
                &parent_input,
                &model_name_input,
                &actions_input,
            ],
            |this: &mut Self| this.show_error = true,
            window,
            cx,
        );
        subscriptions.push(cx.observe(&fields, |this, _, cx| {
            this.show_error = true;
            cx.notify()
        }));
        Self {
            facts: ProjectFacts::default(),
            _load_facts: load_facts,
            _subscriptions: subscriptions,
            generator,
            workspace,
            name_input,
            parent_input,
            model_name_input,
            actions_input,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            fields,
            api: defaults.api,
            system_tests: defaults.system_tests,
            resource_route: defaults.resource_route,
            helper: defaults.helper,
            views: defaults.views,
            migration: defaults.migration,
            timestamps: defaults.timestamps,
            indexes: defaults.indexes,
            fixture: defaults.fixture,
            tests: defaults.tests,
            pretend: defaults.pretend,
            force: defaults.force,
            show_error: false,
        }
    }

    fn options(&self, cx: &App) -> ModelGeneratorOptions {
        ModelGeneratorOptions {
            generator: self.generator,
            name: self.name_input.read(cx).text(cx),
            fields: self.fields.read(cx).fields(cx),
            parent: self.parent_input.read(cx).text(cx),
            model_name: self.model_name_input.read(cx).text(cx),
            actions: self.actions_input.read(cx).text(cx),
            api: self.api,
            system_tests: self.system_tests,
            resource_route: self.resource_route,
            helper: self.helper,
            views: self.views,
            migration: self.migration,
            timestamps: self.timestamps,
            indexes: self.indexes,
            fixture: self.fixture,
            tests: self.tests,
            pretend: self.pretend,
            force: self.force,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn command(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let options = self.options(cx);
        if options.name.trim().is_empty() {
            return Err(match self.generator {
                ModelGenerator::Model | ModelGenerator::ScaffoldController => {
                    "Enter the model's name."
                }
                ModelGenerator::Resource => "Enter the resource's name.",
                ModelGenerator::Scaffold => "Enter the scaffold's name.",
            });
        }
        let invalid_size = options.fields.iter().find(|field| {
            let size = field.size.trim();
            !field.name.trim().is_empty()
                && takes_size(&field.field_type)
                && !size.is_empty()
                && !is_valid_size(&field.field_type, size)
        });
        if let Some(field) = invalid_size {
            return Err(if field.field_type == "decimal" {
                "Size takes a precision and scale, such as 10,2."
            } else {
                "Size takes a whole number, such as 40."
            });
        }
        Ok(options.arguments())
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = match self.command(cx) {
            Ok(arguments) => arguments,
            Err(_) => {
                self.show_error = true;
                window.focus(&self.name_input.read(cx).focus_handle(cx), cx);
                cx.notify();
                return;
            }
        };
        cx.emit(DismissEvent);
        self.workspace
            .update(cx, |workspace, cx| {
                run_rails_command(workspace, arguments, window, cx)
            })
            .log_err();
    }

    fn render_model_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.generator == ModelGenerator::ScaffoldController {
            let rows = vec![
                settings_layout::row(
                    "Name",
                    Some(
                        "The model's name, singular. The controller takes its plural. Use a \
                         path for a module."
                            .into(),
                    ),
                    settings_layout::text_input(&self.name_input),
                ),
                settings_layout::row(
                    "Model class",
                    Some("The existing model, when the name doesn't match it.".into()),
                    select_box(
                        "scaffold-model-class",
                        &self.model_name_input,
                        self.facts.items(Source::Models),
                        false,
                        window,
                        cx,
                    ),
                ),
            ];
            return settings_layout::group("Model", rows, cx);
        }
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("Singular, CamelCased or under_scored. Use a path for a module.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Parent class",
                Some(
                    "Pick another model for single table inheritance, or type an abstract \
                     class. Leave empty for ApplicationRecord."
                        .into(),
                ),
                combo_box(
                    "model-parent",
                    &self.parent_input,
                    self.facts.items(Source::Models),
                    false,
                    window,
                    cx,
                ),
            ),
        ];
        settings_layout::group("Model", rows, cx)
    }

    fn render_controller_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let is_scaffold = self.generator.is_scaffold();
        let has_views = !(is_scaffold && self.api);
        let mut rows = Vec::new();
        if is_scaffold {
            rows.push(settings_layout::row(
                "API only",
                Some("A controller that renders JSON, with no views.".into()),
                settings_layout::switch("api", self.api, this.clone(), |this, value| {
                    this.api = value
                }),
            ));
        } else {
            rows.push(settings_layout::row(
                "Actions",
                Some(
                    "Leave empty for a controller without actions. Type one of your own to add it."
                        .into(),
                ),
                combo_box(
                    "resource-actions",
                    &self.actions_input,
                    RESOURCE_ACTIONS
                        .iter()
                        .map(|action| action.to_string())
                        .collect(),
                    true,
                    window,
                    cx,
                ),
            ));
        }
        rows.push(settings_layout::row(
            "Route",
            Some("Add resources for the model to config/routes.rb.".into()),
            settings_layout::switch(
                "resource-route",
                self.resource_route,
                this.clone(),
                |this, value| this.resource_route = value,
            ),
        ));
        rows.push(settings_layout::row(
            "Helper",
            Some("Create a helper module in app/helpers.".into()),
            settings_layout::switch("helper", self.helper, this.clone(), |this, value| {
                this.helper = value
            }),
        ));
        if has_views {
            rows.push(settings_layout::row(
                "Views",
                Some("Create a view for each action in app/views.".into()),
                settings_layout::switch("views", self.views, this.clone(), |this, value| {
                    this.views = value
                }),
            ));
        }
        if is_scaffold && has_views {
            rows.push(settings_layout::row(
                "System tests",
                Some("Create browser tests that click through the pages.".into()),
                settings_layout::switch("system-tests", self.system_tests, this, |this, value| {
                    this.system_tests = value
                }),
            ));
        }
        settings_layout::group("Controller", rows, cx)
    }

    fn render_generate_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let tests_row = settings_layout::row(
            "Tests",
            Some(match self.generator {
                ModelGenerator::Model => "Create a test for the model.".into(),
                ModelGenerator::Resource | ModelGenerator::Scaffold => {
                    "Create tests for the model and the controller.".into()
                }
                ModelGenerator::ScaffoldController => "Create a test for the controller.".into(),
            }),
            settings_layout::switch("tests", self.tests, this.clone(), |this, value| {
                this.tests = value
            }),
        );
        if !self.generator.has_model() {
            return settings_layout::group("Generate", vec![tests_row], cx);
        }
        let rows = vec![
            settings_layout::row(
                "Migration",
                Some("Create a migration that adds the table.".into()),
                settings_layout::switch(
                    "migration",
                    self.migration,
                    this.clone(),
                    |this, value| this.migration = value,
                ),
            ),
            settings_layout::row(
                "Timestamps",
                Some("Add created_at and updated_at columns.".into()),
                settings_layout::switch(
                    "timestamps",
                    self.timestamps,
                    this.clone(),
                    |this, value| this.timestamps = value,
                ),
            ),
            settings_layout::row(
                "Indexes for references",
                Some("Index every reference column.".into()),
                settings_layout::switch("indexes", self.indexes, this.clone(), |this, value| {
                    this.indexes = value
                }),
            ),
            settings_layout::row(
                "Fixture",
                Some("Create sample records for tests.".into()),
                settings_layout::switch("fixture", self.fixture, this, |this, value| {
                    this.fixture = value
                }),
            ),
            tests_row,
        ];
        settings_layout::group("Generate", rows, cx)
    }

    fn render_run_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let rows = vec![
            settings_layout::row(
                "Preview only",
                Some("List the files it would create without changing anything.".into()),
                settings_layout::switch("pretend", self.pretend, this.clone(), |this, value| {
                    this.pretend = value
                }),
            ),
            settings_layout::row(
                "Overwrite existing files",
                Some("Replace files that already exist instead of asking.".into()),
                settings_layout::switch("force", self.force, this, |this, value| {
                    this.force = value
                }),
            ),
        ];
        settings_layout::group("Run", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for ModelGeneratorDialog {}

impl ModalView for ModelGeneratorDialog {}

impl Focusable for ModelGeneratorDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for ModelGeneratorDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (headline, description) = match self.generator {
            ModelGenerator::Model => (
                "Generate Model",
                "Creates a model with its migration, fixture and test, with bin/rails generate \
                 model.",
            ),
            ModelGenerator::Resource => (
                "Generate Resource",
                "Creates a model with its migration, a controller and a resources route, with \
                 bin/rails generate resource.",
            ),
            ModelGenerator::Scaffold => (
                "Generate Scaffold",
                "Creates a model, a controller with every action, its views and routes, with \
                 bin/rails generate scaffold.",
            ),
            ModelGenerator::ScaffoldController => (
                "Generate Scaffold Controller",
                "Creates a controller with every action and its views for an existing model, \
                 with bin/rails generate scaffold_controller.",
            ),
        };
        let mut items = self.render_model_section(window, cx);
        items.push(self.fields.clone().into_any_element());
        if self.generator.has_controller() {
            items.extend(self.render_controller_section(window, cx));
        }
        items.extend(self.render_generate_section(cx));
        items.extend(self.render_run_section(cx));
        let command = self.command(cx);
        let can_run = command.is_ok();
        let error = command.as_ref().err().copied().filter(|_| self.show_error);
        let items = settings_layout::with_command_preview(
            items,
            command.map(|arguments| command_preview("bin/rails", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsModelGeneratorDialog")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                this.content
                    .move_focus(&this.focus_handle, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                this.content
                    .move_focus(&this.focus_handle, false, window, cx);
            }))
            .elevation_3(cx)
            .w(settings_layout::dialog_width())
            .max_h(rems(44.))
            .child(
                Modal::new("rails-generate-model", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline(headline)
                            .description(description)
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(error.map(settings_layout::error_label))
                            .end_slot(
                                Button::new("generate", "Generate")
                                    .style(ButtonStyle::Subtle)
                                    .disabled(!can_run)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.run(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, field_type: &str, index: FieldIndex) -> ModelField {
        ModelField {
            name: name.to_string(),
            field_type: field_type.to_string(),
            index,
            ..ModelField::default()
        }
    }

    #[test]
    fn test_field_sizes_and_references() {
        let sized = |field_type: &str, size: &str| ModelField {
            size: size.to_string(),
            ..field("amount", field_type, FieldIndex::None)
        };
        assert_eq!(
            sized("decimal", "10, 2").argument().as_deref(),
            Some("amount:decimal{10,2}")
        );
        assert_eq!(
            sized("string", "40").argument().as_deref(),
            Some("amount:string{40}")
        );
        assert_eq!(
            sized("boolean", "40").argument().as_deref(),
            Some("amount:boolean")
        );
        assert!(is_valid_size("decimal", "10,2"));
        assert!(!is_valid_size("decimal", "10"));
        assert!(!is_valid_size("integer", "big"));
        let reference = ModelField {
            not_null: true,
            ..field("user", "references", FieldIndex::Index)
        };
        assert_eq!(
            reference.argument().as_deref(),
            Some("user:references:index")
        );
        assert_eq!(
            field("avatar", "attachment", FieldIndex::Unique)
                .argument()
                .as_deref(),
            Some("avatar:attachment")
        );
    }

    #[test]
    fn test_not_null_fields() {
        let not_null = |name: &str, field_type: &str, index: FieldIndex| ModelField {
            not_null: true,
            ..field(name, field_type, index)
        };
        assert_eq!(
            not_null("email", "string", FieldIndex::Unique)
                .argument()
                .as_deref(),
            Some("email:string!:uniq")
        );
        assert_eq!(
            not_null("supplier", "references{polymorphic}", FieldIndex::Index)
                .argument()
                .as_deref(),
            Some("supplier:references{polymorphic}:index")
        );
        assert_eq!(
            not_null("avatar", "attachment", FieldIndex::None)
                .argument()
                .as_deref(),
            Some("avatar:attachment")
        );
    }

    #[test]
    fn test_arguments() {
        let options = ModelGeneratorOptions {
            name: " account ".to_string(),
            fields: vec![field("  ", "string", FieldIndex::None)],
            ..Default::default()
        };
        assert_eq!(options.arguments(), ["generate", "model", "account"]);

        let options = ModelGeneratorOptions {
            name: "product".to_string(),
            fields: vec![
                field("title", "string", FieldIndex::None),
                field("sku", "string", FieldIndex::Unique),
                field("supplier", "references{polymorphic}", FieldIndex::Index),
            ],
            parent: "Item".to_string(),
            // Controller options only apply to resources.
            actions: "index".to_string(),
            resource_route: false,
            helper: false,
            views: false,
            migration: false,
            timestamps: false,
            indexes: false,
            fixture: false,
            tests: false,
            pretend: true,
            force: true,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "model",
                "product",
                "title:string",
                "sku:string:uniq",
                "supplier:references{polymorphic}:index",
                "--parent=Item",
                "--no-migration",
                "--no-timestamps",
                "--no-indexes",
                "--no-fixture",
                "--no-test-framework",
                "--pretend",
                "--force",
            ]
        );
    }

    #[test]
    fn test_scaffold_arguments() {
        let options = ModelGeneratorOptions {
            generator: ModelGenerator::Scaffold,
            name: "product".to_string(),
            fields: vec![field("title", "string", FieldIndex::None)],
            // Scaffolds always get every action.
            actions: "index".to_string(),
            views: false,
            system_tests: true,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "scaffold",
                "product",
                "title:string",
                "--no-template-engine",
                "--system-tests=true",
            ]
        );

        // An API controller has no views, so their options are left out.
        let options = ModelGeneratorOptions {
            generator: ModelGenerator::Scaffold,
            name: "product".to_string(),
            api: true,
            views: false,
            system_tests: true,
            helper: false,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            ["generate", "scaffold", "product", "--api", "--no-helper"]
        );
    }

    #[test]
    fn test_scaffold_controller_arguments() {
        // Model options are left out: this generator doesn't make a model.
        let options = ModelGeneratorOptions {
            generator: ModelGenerator::ScaffoldController,
            name: "admin/product".to_string(),
            fields: vec![field("title", "string", FieldIndex::None)],
            parent: "Item".to_string(),
            model_name: " Product ".to_string(),
            api: true,
            resource_route: false,
            helper: false,
            migration: false,
            timestamps: false,
            indexes: false,
            fixture: false,
            tests: false,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "scaffold_controller",
                "admin/product",
                "title:string",
                "--model-name=Product",
                "--api",
                "--no-resource-route",
                "--no-helper",
                "--no-test-framework",
            ]
        );

        let options = ModelGeneratorOptions {
            generator: ModelGenerator::ScaffoldController,
            name: "product".to_string(),
            system_tests: true,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "scaffold_controller",
                "product",
                "--system-tests=true",
            ]
        );
    }

    #[test]
    fn test_resource_arguments() {
        let options = ModelGeneratorOptions {
            generator: ModelGenerator::Resource,
            name: "product".to_string(),
            fields: vec![field("title", "string", FieldIndex::None)],
            actions: "index, show".to_string(),
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "resource",
                "product",
                "title:string",
                "--actions",
                "index",
                "show",
                "--skip-routes",
            ]
        );

        let options = ModelGeneratorOptions {
            generator: ModelGenerator::Resource,
            name: "product".to_string(),
            actions: "index".to_string(),
            resource_route: false,
            helper: false,
            views: false,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "resource",
                "product",
                "--actions",
                "index",
                "--no-resource-route",
                "--no-helper",
                "--no-template-engine",
            ]
        );
    }
}
