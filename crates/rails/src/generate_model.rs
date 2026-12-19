use std::path::PathBuf;

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, WeakEntity,
    Window,
};
use ui::{
    Checkbox, ContextMenu, DropdownMenu, DropdownStyle, IconButton, KeyBinding, Modal, ModalFooter,
    ModalHeader, Section, Tooltip, prelude::*,
};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    class_file_path, class_name_segments, command_preview, is_method_name, parse_actions,
    parse_extra_arguments, run_generator, validate_class_name,
};

const DEFAULT_PARENT_CLASS: &str = "ApplicationRecord";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttributeType {
    #[default]
    String,
    Text,
    Integer,
    Bigint,
    Float,
    Decimal,
    Boolean,
    Date,
    Datetime,
    Time,
    Binary,
    Json,
    Jsonb,
    Uuid,
    References,
    RichText,
    Attachment,
    Attachments,
    Digest,
    Token,
}

impl AttributeType {
    pub const ALL: [Self; 20] = [
        Self::String,
        Self::Text,
        Self::Integer,
        Self::Bigint,
        Self::Float,
        Self::Decimal,
        Self::Boolean,
        Self::Date,
        Self::Datetime,
        Self::Time,
        Self::Binary,
        Self::Json,
        Self::Jsonb,
        Self::Uuid,
        Self::References,
        Self::RichText,
        Self::Attachment,
        Self::Attachments,
        Self::Digest,
        Self::Token,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Text => "text",
            Self::Integer => "integer",
            Self::Bigint => "bigint",
            Self::Float => "float",
            Self::Decimal => "decimal",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::Datetime => "datetime",
            Self::Time => "time",
            Self::Binary => "binary",
            Self::Json => "json",
            Self::Jsonb => "jsonb",
            Self::Uuid => "uuid",
            Self::References => "references",
            Self::RichText => "rich_text",
            Self::Attachment => "attachment",
            Self::Attachments => "attachments",
            Self::Digest => "digest",
            Self::Token => "token",
        }
    }

    /// These types don't create a column on the model's own table, so Rails
    /// cannot put an index on them.
    pub fn supports_index(self) -> bool {
        !matches!(
            self,
            Self::RichText | Self::Attachment | Self::Attachments | Self::Digest
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelIndex {
    #[default]
    None,
    Index,
    Unique,
}

impl ModelIndex {
    pub const ALL: [Self; 3] = [Self::None, Self::Index, Self::Unique];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No index",
            Self::Index => "Index",
            Self::Unique => "Unique",
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Index => ":index",
            Self::Unique => ":uniq",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelAttribute {
    pub name: String,
    pub kind: AttributeType,
    pub index: ModelIndex,
}

impl ModelAttribute {
    /// The `name:type[:index]` form the model generator expects.
    pub fn argument(&self) -> String {
        format!("{}:{}{}", self.name, self.kind.name(), self.index.suffix())
    }
}

/// The generators that build a model from attributes. `resource` is `model`
/// plus a controller, a resource route and a helper; `scaffold` also fills
/// the controller with the CRUD actions and adds their views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelGenerator {
    Model,
    Resource,
    Scaffold,
}

impl ModelGenerator {
    pub fn name(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Resource => "resource",
            Self::Scaffold => "scaffold",
        }
    }

    fn headline(self) -> &'static str {
        match self {
            Self::Model => "Generate Model",
            Self::Resource => "Generate Resource",
            Self::Scaffold => "Generate Scaffold",
        }
    }

    fn creates_controller(self) -> bool {
        matches!(self, Self::Resource | Self::Scaffold)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelGeneratorOptions {
    pub skip_migration: bool,
    pub skip_timestamps: bool,
    pub skip_fixture: bool,
    pub skip_tests: bool,
    pub uuid_primary_key: bool,
    /// Resource and scaffold only.
    pub skip_resource_route: bool,
    /// Resource and scaffold only.
    pub skip_helper: bool,
    /// Scaffold only.
    pub skip_jbuilder: bool,
    pub pretend: bool,
    pub force: bool,
}

impl ModelGeneratorOptions {
    /// Arguments for `bin/rails`, unquoted. `actions` only apply to resources.
    pub fn arguments(
        &self,
        generator: ModelGenerator,
        name: &str,
        attributes: &[ModelAttribute],
        actions: &[String],
        parent: Option<&str>,
        extra_arguments: &[String],
    ) -> Vec<String> {
        let creates_controller = generator.creates_controller();
        let mut arguments = vec![
            "generate".to_string(),
            generator.name().to_string(),
            name.to_string(),
        ];
        arguments.extend(attributes.iter().map(ModelAttribute::argument));
        if let Some(parent) = parent {
            arguments.push(format!("--parent={parent}"));
        }
        let flags = [
            (self.skip_migration, "--no-migration"),
            (self.skip_timestamps, "--no-timestamps"),
            (self.skip_fixture, "--no-fixture"),
            (self.skip_tests, "--no-test-framework"),
            (self.uuid_primary_key, "--primary-key-type=uuid"),
            (
                creates_controller && self.skip_resource_route,
                "--no-resource-route",
            ),
            (creates_controller && self.skip_helper, "--no-helper"),
            (
                generator == ModelGenerator::Scaffold && self.skip_jbuilder,
                "--no-jbuilder",
            ),
            (self.pretend, "--pretend"),
            (self.force, "--force"),
        ];
        arguments.extend(
            flags
                .into_iter()
                .filter(|(enabled, _)| *enabled)
                .map(|(_, flag)| flag.to_string()),
        );
        // `--actions` takes every following word until the next switch, so it
        // goes after the attributes and before any user-supplied arguments.
        if generator == ModelGenerator::Resource && !actions.is_empty() {
            arguments.push("--actions".to_string());
            arguments.extend(actions.iter().cloned());
        }
        arguments.extend(extra_arguments.iter().cloned());
        arguments
    }
}

/// The project-relative path of the model that `rails generate model` creates.
pub fn model_file_path(name: &str) -> PathBuf {
    class_file_path("app/models", name, ".rb")
}

fn parse_model_name(text: &str) -> Result<String, &'static str> {
    let name = text.trim();
    validate_class_name(name)?;
    Ok(name.to_string())
}

/// Rails singularizes plural model names on its own; warning up front avoids
/// a surprise class name. This is a heuristic, not Rails' inflector.
fn looks_plural(name: &str) -> bool {
    let Some(last) = class_name_segments(name)
        .last()
        .map(|last| last.to_ascii_lowercase())
    else {
        return false;
    };
    last.ends_with('s')
        && !["ss", "us", "is"]
            .iter()
            .any(|ending| last.ends_with(ending))
}

fn parse_parent(text: &str) -> Result<Option<String>, &'static str> {
    let parent = text.trim();
    if parent.is_empty() || parent == DEFAULT_PARENT_CLASS {
        return Ok(None);
    }
    validate_class_name(parent).map_err(|_| "The parent class must be a valid Ruby class name.")?;
    Ok(Some(parent.to_string()))
}

fn validate_attribute_name(name: &str) -> Result<(), &'static str> {
    if is_method_name(name) {
        Ok(())
    } else {
        Err("Attribute names must be lowercase, like title or published_at.")
    }
}

/// Builds the attribute list from the rows in the wizard, ignoring rows
/// whose name was left empty.
fn collect_attributes(
    rows: impl IntoIterator<Item = (String, AttributeType, ModelIndex)>,
) -> Result<Vec<ModelAttribute>, &'static str> {
    let mut attributes: Vec<ModelAttribute> = Vec::new();
    for (name, kind, index) in rows {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        validate_attribute_name(name)?;
        if attributes.iter().any(|attribute| attribute.name == name) {
            return Err("Each attribute name can only be used once.");
        }
        let index = if kind.supports_index() {
            index
        } else {
            ModelIndex::None
        };
        attributes.push(ModelAttribute {
            name: name.to_string(),
            kind,
            index,
        });
    }
    Ok(attributes)
}

struct ModelRequest {
    name: String,
    parent: Option<String>,
    actions: Vec<String>,
    attributes: Vec<ModelAttribute>,
}

struct AttributeRow {
    id: usize,
    name_input: Entity<InputField>,
    kind: AttributeType,
    index: ModelIndex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WizardStep {
    Model,
    Attributes,
    Options,
}

impl WizardStep {
    const COUNT: usize = 3;

    fn number(self) -> usize {
        match self {
            Self::Model => 1,
            Self::Attributes => 2,
            Self::Options => 3,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Model => "Model",
            Self::Attributes => "Attributes",
            Self::Options => "Options and review",
        }
    }

    fn previous(self) -> Option<Self> {
        match self {
            Self::Model => None,
            Self::Attributes => Some(Self::Model),
            Self::Options => Some(Self::Attributes),
        }
    }
}

pub(crate) struct GenerateModelWizard {
    generator: ModelGenerator,
    workspace: WeakEntity<Workspace>,
    project_root: PathBuf,
    focus_handle: FocusHandle,
    step: WizardStep,
    name_input: Entity<InputField>,
    parent_input: Entity<InputField>,
    actions_input: Entity<InputField>,
    attribute_rows: Vec<AttributeRow>,
    next_row_id: usize,
    extra_arguments_input: Entity<InputField>,
    options: ModelGeneratorOptions,
    error: Option<SharedString>,
}

impl GenerateModelWizard {
    pub(crate) fn new_model(
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(ModelGenerator::Model, workspace, project_root, window, cx)
    }

    pub(crate) fn new_resource(
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(
            ModelGenerator::Resource,
            workspace,
            project_root,
            window,
            cx,
        )
    }

    pub(crate) fn new_scaffold(
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(
            ModelGenerator::Scaffold,
            workspace,
            project_root,
            window,
            cx,
        )
    }

    fn new(
        generator: ModelGenerator,
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name_label = match generator {
            ModelGenerator::Model => "Model name",
            ModelGenerator::Resource => "Resource name",
            ModelGenerator::Scaffold => "Scaffold name",
        };
        let name_input = cx.new(|cx| InputField::new(window, cx, "Article").label(name_label));
        let parent_input =
            cx.new(|cx| InputField::new(window, cx, DEFAULT_PARENT_CLASS).label("Parent class"));
        let actions_input = cx.new(|cx| {
            InputField::new(window, cx, "index show").label("Controller actions (optional)")
        });
        let extra_arguments_input = cx.new(|cx| {
            InputField::new(window, cx, "--database=animals").label("Additional arguments")
        });

        let mut wizard = Self {
            generator,
            workspace,
            project_root,
            focus_handle: cx.focus_handle(),
            step: WizardStep::Model,
            name_input,
            parent_input,
            actions_input,
            attribute_rows: Vec::new(),
            next_row_id: 0,
            extra_arguments_input,
            options: ModelGeneratorOptions::default(),
            error: None,
        };
        wizard.push_row(window, cx);
        wizard
    }

    fn push_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> FocusHandle {
        let name_input = cx.new(|cx| InputField::new(window, cx, "title"));
        let focus_handle = name_input.read(cx).focus_handle(cx);
        self.attribute_rows.push(AttributeRow {
            id: self.next_row_id,
            name_input,
            kind: AttributeType::default(),
            index: ModelIndex::default(),
        });
        self.next_row_id += 1;
        focus_handle
    }

    fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus_handle = self.push_row(window, cx);
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    fn remove_row(&mut self, row_id: usize, cx: &mut Context<Self>) {
        self.attribute_rows.retain(|row| row.id != row_id);
        cx.notify();
    }

    fn update_row(
        &mut self,
        row_id: usize,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut AttributeRow),
    ) {
        if let Some(row) = self.attribute_rows.iter_mut().find(|row| row.id == row_id) {
            f(row);
            cx.notify();
        }
    }

    fn attributes(&self, cx: &App) -> Result<Vec<ModelAttribute>, &'static str> {
        collect_attributes(
            self.attribute_rows
                .iter()
                .map(|row| (row.name_input.read(cx).text(cx), row.kind, row.index)),
        )
    }

    /// The fields on the first step: name, parent class and, for resources, actions.
    fn model_fields(
        &self,
        cx: &App,
    ) -> Result<(String, Option<String>, Vec<String>), &'static str> {
        let name = parse_model_name(&self.name_input.read(cx).text(cx))?;
        let parent = parse_parent(&self.parent_input.read(cx).text(cx))?;
        let actions = match self.generator {
            ModelGenerator::Model | ModelGenerator::Scaffold => Vec::new(),
            ModelGenerator::Resource => parse_actions(&self.actions_input.read(cx).text(cx))?,
        };
        Ok((name, parent, actions))
    }

    fn request(&self, cx: &App) -> Result<ModelRequest, (WizardStep, &'static str)> {
        let (name, parent, actions) = self
            .model_fields(cx)
            .map_err(|error| (WizardStep::Model, error))?;
        let attributes = self
            .attributes(cx)
            .map_err(|error| (WizardStep::Attributes, error))?;
        Ok(ModelRequest {
            name,
            parent,
            actions,
            attributes,
        })
    }

    fn set_step(&mut self, step: WizardStep, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.error = None;
        let focus_handle = self.focus_handle(cx);
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    fn show_error(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.go_forward(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.step.previous() {
            self.set_step(previous, window, cx);
        }
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let validation = match self.step {
            WizardStep::Model => self.model_fields(cx).map(|_| ()),
            WizardStep::Attributes => self.attributes(cx).map(|_| ()),
            WizardStep::Options => {
                self.generate(window, cx);
                return;
            }
        };
        match (validation, self.step) {
            (Err(error), _) => self.show_error(error, cx),
            (Ok(()), WizardStep::Model) => self.set_step(WizardStep::Attributes, window, cx),
            (Ok(()), _) => self.set_step(WizardStep::Options, window, cx),
        }
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = match self.request(cx) {
            Ok(request) => request,
            Err((step, error)) => {
                self.set_step(step, window, cx);
                self.show_error(error, cx);
                return;
            }
        };
        let extra_arguments =
            match parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx)) {
                Ok(arguments) => arguments,
                Err(error) => {
                    self.show_error(error, cx);
                    return;
                }
            };
        let arguments = self.options.arguments(
            self.generator,
            &request.name,
            &request.attributes,
            &request.actions,
            request.parent.as_deref(),
            &extra_arguments,
        );
        // The resource controller's file name depends on Rails' pluralization,
        // so the model is the file we can reliably open for both generators.
        let model_path =
            (!self.options.pretend).then(|| self.project_root.join(model_file_path(&request.name)));

        match run_generator(
            self.workspace.clone(),
            &self.project_root,
            format!("rails generate {} {}", self.generator.name(), request.name),
            &arguments,
            model_path,
            window,
            cx,
        ) {
            Ok(()) => cx.emit(DismissEvent),
            Err(error) => self.show_error(error.to_string(), cx),
        }
    }

    fn render_option(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        set: fn(&mut ModelGeneratorOptions, bool),
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let this = cx.weak_entity();
        Checkbox::new(id, checked.into())
            .label(label)
            .label_size(LabelSize::Small)
            .on_click(move |state, _, cx| {
                this.update(cx, |this, cx| {
                    set(&mut this.options, state.selected());
                    cx.notify();
                })
                .log_err();
            })
    }

    fn render_model_step(&self, cx: &Context<Self>) -> Section {
        let name_text = self.name_input.read(cx).text(cx);
        let hint = match parse_model_name(&name_text) {
            Ok(name) if looks_plural(&name) => {
                "Model names are usually singular. Rails may rename it, so check the class it creates."
                    .to_string()
            }
            Ok(name) => match self.generator {
                ModelGenerator::Model => format!(
                    "Creates {} and a migration for its table.",
                    model_file_path(&name).display()
                ),
                ModelGenerator::Resource => format!(
                    "Creates {}, a migration, a controller and a resources route.",
                    model_file_path(&name).display()
                ),
                ModelGenerator::Scaffold => format!(
                    "Creates {}, a migration, a controller with all CRUD actions, views and a resources route.",
                    model_file_path(&name).display()
                ),
            },
            Err(_) => "Use a singular name, with :: or / for namespaces, like Blog::Post.".to_string(),
        };

        Section::new()
            .child(self.name_input.clone())
            .child(Label::new(hint).size(LabelSize::Small).color(Color::Muted))
            .child(self.parent_input.clone())
            .when(self.generator == ModelGenerator::Resource, |section| {
                section.child(self.actions_input.clone()).child(
                    Label::new(
                        "Empty methods added to the controller. Leave blank for an empty controller.",
                    )
                    .size(LabelSize::Small)
                    .color(Color::Muted),
                )
            })
    }

    fn render_attribute_row(
        &self,
        row: &AttributeRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let this = cx.weak_entity();
        let row_id = row.id;
        let current_kind = row.kind;
        let current_index = row.index;

        let type_menu = ContextMenu::build(window, cx, {
            let this = this.clone();
            move |mut menu, _window, _cx| {
                for kind in AttributeType::ALL {
                    let this = this.clone();
                    menu = menu.toggleable_entry(
                        kind.name(),
                        kind == current_kind,
                        IconPosition::Start,
                        None,
                        move |_window, cx| {
                            this.update(cx, |this, cx| {
                                this.update_row(row_id, cx, |row| {
                                    row.kind = kind;
                                    if !kind.supports_index() {
                                        row.index = ModelIndex::None;
                                    }
                                })
                            })
                            .log_err();
                        },
                    );
                }
                menu
            }
        });

        let index_menu = ContextMenu::build(window, cx, {
            move |mut menu, _window, _cx| {
                for index in ModelIndex::ALL {
                    let this = this.clone();
                    menu = menu.toggleable_entry(
                        index.label(),
                        index == current_index,
                        IconPosition::Start,
                        None,
                        move |_window, cx| {
                            this.update(cx, |this, cx| {
                                this.update_row(row_id, cx, |row| row.index = index)
                            })
                            .log_err();
                        },
                    );
                }
                menu
            }
        });

        h_flex()
            .w_full()
            .gap_1()
            .child(div().flex_1().child(row.name_input.clone()))
            .child(
                DropdownMenu::new(("attribute-type", row_id), current_kind.name(), type_menu)
                    .style(DropdownStyle::Outlined),
            )
            .child(
                DropdownMenu::new(
                    ("attribute-index", row_id),
                    current_index.label(),
                    index_menu,
                )
                .style(DropdownStyle::Outlined)
                .disabled(!current_kind.supports_index()),
            )
            .child(
                IconButton::new(("remove-attribute", row_id), IconName::Close)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Muted)
                    .tooltip(Tooltip::text("Remove attribute"))
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_row(row_id, cx))),
            )
    }

    fn render_attributes_step(&self, window: &mut Window, cx: &mut Context<Self>) -> Section {
        let rows = self
            .attribute_rows
            .iter()
            .map(|row| {
                self.render_attribute_row(row, window, cx)
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        Section::new()
            .child(
                Label::new(
                    "Leave this empty for a model without columns. Rows with no name are ignored.",
                )
                .size(LabelSize::Small)
                .color(Color::Muted),
            )
            .children(rows)
            .child(
                h_flex().child(
                    Button::new("add-attribute", "Add attribute")
                        .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                        .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx))),
                ),
            )
    }

    fn render_options_step(&self, cx: &Context<Self>) -> Section {
        let request = self.request(cx).ok();
        let name = request
            .as_ref()
            .map_or("Article", |request| request.name.as_str());
        let attributes = request
            .as_ref()
            .map(|request| request.attributes.as_slice())
            .unwrap_or_default();
        let actions = request
            .as_ref()
            .map(|request| request.actions.as_slice())
            .unwrap_or_default();
        let parent = request
            .as_ref()
            .and_then(|request| request.parent.as_deref());
        let extra_arguments = parse_extra_arguments(&self.extra_arguments_input.read(cx).text(cx))
            .unwrap_or_default();
        let preview = command_preview(
            "bin/rails",
            &self.options.arguments(
                self.generator,
                name,
                attributes,
                actions,
                parent,
                &extra_arguments,
            ),
        );
        let options = &self.options;
        let creates_controller = self.generator.creates_controller();
        let is_scaffold = self.generator == ModelGenerator::Scaffold;

        Section::new()
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(self.render_option(
                                "skip-migration",
                                "Skip migration",
                                options.skip_migration,
                                |options, value| options.skip_migration = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "skip-timestamps",
                                "Skip timestamps",
                                options.skip_timestamps,
                                |options, value| options.skip_timestamps = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "uuid-primary-key",
                                "UUID primary key",
                                options.uuid_primary_key,
                                |options, value| options.uuid_primary_key = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "skip-fixture",
                                "Skip fixture",
                                options.skip_fixture,
                                |options, value| options.skip_fixture = value,
                                cx,
                            )),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .when(creates_controller, |column| {
                                column
                                    .child(self.render_option(
                                        "skip-resource-route",
                                        "Skip resources route",
                                        options.skip_resource_route,
                                        |options, value| options.skip_resource_route = value,
                                        cx,
                                    ))
                                    .child(self.render_option(
                                        "skip-helper",
                                        "Skip helper",
                                        options.skip_helper,
                                        |options, value| options.skip_helper = value,
                                        cx,
                                    ))
                            })
                            .when(is_scaffold, |column| {
                                column.child(self.render_option(
                                    "skip-jbuilder",
                                    "Skip JSON views (jbuilder)",
                                    options.skip_jbuilder,
                                    |options, value| options.skip_jbuilder = value,
                                    cx,
                                ))
                            })
                            .child(self.render_option(
                                "skip-tests",
                                "Skip tests",
                                options.skip_tests,
                                |options, value| options.skip_tests = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "pretend",
                                "Dry run (--pretend)",
                                options.pretend,
                                |options, value| options.pretend = value,
                                cx,
                            ))
                            .child(self.render_option(
                                "force",
                                "Overwrite existing files",
                                options.force,
                                |options, value| options.force = value,
                                cx,
                            )),
                    ),
            )
            .child(self.extra_arguments_input.clone())
            .child(
                v_flex()
                    .gap_1()
                    .child(Label::new("Command").size(LabelSize::Small))
                    .child(
                        div()
                            .w_full()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().colors().border_variant)
                            .bg(cx.theme().colors().editor_background)
                            .child(Label::new(preview).buffer_font(cx).size(LabelSize::Small)),
                    ),
            )
    }

    fn render_footer(&self, cx: &Context<Self>) -> ModalFooter {
        let forward_label = if self.step == WizardStep::Options {
            "Generate"
        } else {
            "Next"
        };

        ModalFooter::new()
            .start_slot::<Button>(self.step.previous().map(|_| {
                Button::new("back", "Back")
                    .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx)))
            }))
            .end_slot(
                Button::new("forward", forward_label)
                    .style(ButtonStyle::Filled)
                    .key_binding(
                        KeyBinding::for_action_in(&menu::Confirm, &self.focus_handle, cx)
                            .size(rems_from_px(12_f32)),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.go_forward(window, cx))),
            )
    }
}

impl EventEmitter<DismissEvent> for GenerateModelWizard {}

impl ModalView for GenerateModelWizard {}

impl Focusable for GenerateModelWizard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.step {
            WizardStep::Model => self.name_input.read(cx).focus_handle(cx),
            WizardStep::Attributes => self
                .attribute_rows
                .first()
                .map(|row| row.name_input.read(cx).focus_handle(cx))
                .unwrap_or_else(|| self.focus_handle.clone()),
            WizardStep::Options => self.focus_handle.clone(),
        }
    }
}

impl Render for GenerateModelWizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = match self.step {
            WizardStep::Model => self.render_model_step(cx),
            WizardStep::Attributes => self.render_attributes_step(window, cx),
            WizardStep::Options => self.render_options_step(cx),
        }
        .when_some(self.error.clone(), |section, error| {
            section.child(Label::new(error).size(LabelSize::Small).color(Color::Error))
        });

        v_flex()
            .key_context("RailsGenerateModelWizard")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .elevation_3(cx)
            .w(rems(42.))
            .child(
                Modal::new("rails-generate-model", None)
                    .header(
                        ModalHeader::new()
                            .headline(self.generator.headline())
                            .description(format!(
                                "Step {} of {}: {}",
                                self.step.number(),
                                WizardStep::COUNT,
                                self.step.title()
                            ))
                            .show_dismiss_button(true),
                    )
                    .section(section)
                    .footer(self.render_footer(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn row(
        name: &str,
        kind: AttributeType,
        index: ModelIndex,
    ) -> (String, AttributeType, ModelIndex) {
        (name.to_string(), kind, index)
    }

    #[test]
    fn test_collect_attributes() {
        let attributes = collect_attributes([
            row("title", AttributeType::String, ModelIndex::Unique),
            row("  ", AttributeType::Text, ModelIndex::Index),
            row("author", AttributeType::References, ModelIndex::Index),
            row("body", AttributeType::RichText, ModelIndex::Index),
        ])
        .unwrap();
        assert_eq!(
            attributes
                .iter()
                .map(ModelAttribute::argument)
                .collect::<Vec<_>>(),
            [
                "title:string:uniq",
                "author:references:index",
                "body:rich_text"
            ]
        );

        assert!(
            collect_attributes([
                row("title", AttributeType::String, ModelIndex::None),
                row("title", AttributeType::Text, ModelIndex::None),
            ])
            .is_err()
        );
        assert!(
            collect_attributes([row("Title", AttributeType::String, ModelIndex::None)]).is_err()
        );
        assert!(collect_attributes([row("a-b", AttributeType::String, ModelIndex::None)]).is_err());
    }

    #[test]
    fn test_model_name_and_parent() {
        assert_eq!(parse_model_name(" Article ").unwrap(), "Article");
        assert_eq!(parse_model_name("Blog::Post").unwrap(), "Blog::Post");
        assert!(parse_model_name("").is_err());
        assert!(parse_model_name("blog post").is_err());

        assert_eq!(parse_parent("").unwrap(), None);
        assert_eq!(parse_parent("ApplicationRecord").unwrap(), None);
        assert_eq!(
            parse_parent("AnimalsRecord").unwrap().as_deref(),
            Some("AnimalsRecord")
        );
    }

    #[test]
    fn test_looks_plural() {
        assert!(looks_plural("Articles"));
        assert!(looks_plural("Blog::Posts"));
        assert!(!looks_plural("Article"));
        assert!(!looks_plural("Address"));
        assert!(!looks_plural("Status"));
        assert!(!looks_plural("Analysis"));
    }

    #[test]
    fn test_model_file_path() {
        assert_eq!(
            model_file_path("Article"),
            Path::new("app/models/article.rb")
        );
        assert_eq!(
            model_file_path("Blog::PostComment"),
            Path::new("app/models/blog/post_comment.rb")
        );
    }

    #[test]
    fn test_arguments() {
        let attributes = vec![
            ModelAttribute {
                name: "title".to_string(),
                kind: AttributeType::String,
                index: ModelIndex::None,
            },
            ModelAttribute {
                name: "user".to_string(),
                kind: AttributeType::References,
                index: ModelIndex::Index,
            },
        ];
        assert_eq!(
            ModelGeneratorOptions::default().arguments(
                ModelGenerator::Model,
                "Article",
                &attributes,
                &[],
                None,
                &[]
            ),
            [
                "generate",
                "model",
                "Article",
                "title:string",
                "user:references:index"
            ]
        );

        let options = ModelGeneratorOptions {
            skip_migration: true,
            skip_timestamps: true,
            skip_fixture: true,
            skip_tests: true,
            uuid_primary_key: true,
            skip_resource_route: true,
            skip_helper: true,
            skip_jbuilder: true,
            pretend: true,
            force: true,
        };
        assert_eq!(
            options.arguments(
                ModelGenerator::Model,
                "Article",
                &[],
                &["index".to_string()],
                Some("AnimalsRecord"),
                &["--database=animals".to_string()]
            ),
            [
                "generate",
                "model",
                "Article",
                "--parent=AnimalsRecord",
                "--no-migration",
                "--no-timestamps",
                "--no-fixture",
                "--no-test-framework",
                "--primary-key-type=uuid",
                "--pretend",
                "--force",
                "--database=animals",
            ]
        );
    }

    #[test]
    fn test_scaffold_arguments() {
        let attributes = vec![ModelAttribute {
            name: "title".to_string(),
            kind: AttributeType::String,
            index: ModelIndex::None,
        }];
        let options = ModelGeneratorOptions {
            skip_resource_route: true,
            skip_helper: true,
            skip_jbuilder: true,
            ..Default::default()
        };
        // Scaffolds always get every CRUD action, so `--actions` is never passed.
        assert_eq!(
            options.arguments(
                ModelGenerator::Scaffold,
                "Article",
                &attributes,
                &["index".to_string()],
                None,
                &[]
            ),
            [
                "generate",
                "scaffold",
                "Article",
                "title:string",
                "--no-resource-route",
                "--no-helper",
                "--no-jbuilder",
            ]
        );
    }

    #[test]
    fn test_resource_arguments() {
        let attributes = vec![ModelAttribute {
            name: "title".to_string(),
            kind: AttributeType::String,
            index: ModelIndex::None,
        }];
        let options = ModelGeneratorOptions {
            skip_resource_route: true,
            skip_helper: true,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(
                ModelGenerator::Resource,
                "Article",
                &attributes,
                &["index".to_string(), "show".to_string()],
                None,
                &["--force-plural".to_string()]
            ),
            [
                "generate",
                "resource",
                "Article",
                "title:string",
                "--no-resource-route",
                "--no-helper",
                "--actions",
                "index",
                "show",
                "--force-plural",
            ]
        );

        assert_eq!(
            ModelGeneratorOptions::default().arguments(
                ModelGenerator::Resource,
                "Article",
                &[],
                &[],
                None,
                &[]
            ),
            ["generate", "resource", "Article"]
        );
    }
}
