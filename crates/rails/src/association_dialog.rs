use std::rc::Rc;

use editor::Editor;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Task,
    WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    combo_box::combo_box,
    project_facts::{self, ProjectFacts, Source},
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::{is_identifier, ruby_string},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssociationKind {
    #[default]
    BelongsTo,
    HasOne,
    HasMany,
    HasOneThrough,
    HasManyThrough,
    HasAndBelongsToMany,
}

impl AssociationKind {
    const ALL: [Self; 6] = [
        Self::BelongsTo,
        Self::HasOne,
        Self::HasMany,
        Self::HasOneThrough,
        Self::HasManyThrough,
        Self::HasAndBelongsToMany,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::BelongsTo => "belongs_to",
            Self::HasOne => "has_one",
            Self::HasMany => "has_many",
            Self::HasOneThrough => "has_one :through",
            Self::HasManyThrough => "has_many :through",
            Self::HasAndBelongsToMany => "has_and_belongs_to_many",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::BelongsTo => "This model holds the foreign key of one other record.",
            Self::HasOne => "One other record holds this model's foreign key.",
            Self::HasMany => "Many other records hold this model's foreign key.",
            Self::HasOneThrough => "One record reached through another association.",
            Self::HasManyThrough => "Many records reached through another association.",
            Self::HasAndBelongsToMany => "Many records linked through a join table with no model.",
        }
    }

    /// The method that declares this association.
    fn method(self) -> &'static str {
        match self {
            Self::BelongsTo => "belongs_to",
            Self::HasOne | Self::HasOneThrough => "has_one",
            Self::HasMany | Self::HasManyThrough => "has_many",
            Self::HasAndBelongsToMany => "has_and_belongs_to_many",
        }
    }

    fn name_placeholder(self) -> &'static str {
        match self {
            Self::BelongsTo => "author",
            Self::HasOne => "profile",
            Self::HasMany => "comments",
            Self::HasOneThrough => "account_history",
            Self::HasManyThrough => "patients",
            Self::HasAndBelongsToMany => "tags",
        }
    }

    fn is_singular(self) -> bool {
        matches!(self, Self::BelongsTo | Self::HasOne | Self::HasOneThrough)
    }

    fn is_through(self) -> bool {
        matches!(self, Self::HasOneThrough | Self::HasManyThrough)
    }

    /// `belongs_to`, `has_one` or `has_many` without `:through`.
    fn is_direct(self) -> bool {
        matches!(self, Self::BelongsTo | Self::HasOne | Self::HasMany)
    }

    /// `has_one` or `has_many` without `:through`.
    fn is_has_direct(self) -> bool {
        matches!(self, Self::HasOne | Self::HasMany)
    }

    fn is_collection(self) -> bool {
        matches!(
            self,
            Self::HasMany | Self::HasManyThrough | Self::HasAndBelongsToMany
        )
    }

    /// The `dependent:` values Rails accepts for this association.
    fn dependent_choices(self) -> &'static [Dependent] {
        match self {
            Self::BelongsTo => &[
                Dependent::Destroy,
                Dependent::Delete,
                Dependent::DestroyAsync,
            ],
            Self::HasOne => &[
                Dependent::Destroy,
                Dependent::Delete,
                Dependent::Nullify,
                Dependent::RestrictWithException,
                Dependent::RestrictWithError,
                Dependent::DestroyAsync,
            ],
            Self::HasMany => &[
                Dependent::Destroy,
                Dependent::DeleteAll,
                Dependent::Nullify,
                Dependent::RestrictWithException,
                Dependent::RestrictWithError,
                Dependent::DestroyAsync,
            ],
            Self::HasManyThrough => &[Dependent::Destroy, Dependent::DeleteAll, Dependent::Nullify],
            Self::HasOneThrough | Self::HasAndBelongsToMany => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dependent {
    #[default]
    None,
    Destroy,
    Delete,
    DeleteAll,
    Nullify,
    RestrictWithException,
    RestrictWithError,
    DestroyAsync,
}

impl Dependent {
    fn key(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Destroy => Some("destroy"),
            Self::Delete => Some("delete"),
            Self::DeleteAll => Some("delete_all"),
            Self::Nullify => Some("nullify"),
            Self::RestrictWithException => Some("restrict_with_exception"),
            Self::RestrictWithError => Some("restrict_with_error"),
            Self::DestroyAsync => Some("destroy_async"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::None => "Keep",
            Self::Destroy => "Destroy",
            Self::Delete => "Delete",
            Self::DeleteAll => "Delete all",
            Self::Nullify => "Nullify",
            Self::RestrictWithException => "Restrict with exception",
            Self::RestrictWithError => "Restrict with error",
            Self::DestroyAsync => "Destroy in a job",
        }
    }
}

/// An option that is on or off, or left to Rails' default, which differs
/// between association types.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Toggle {
    #[default]
    Default,
    On,
    Off,
}

impl Toggle {
    fn is_on(self, default: bool) -> bool {
        match self {
            Self::Default => default,
            Self::On => true,
            Self::Off => false,
        }
    }

    /// The toggle for a switch set to `on`, left to Rails when that is its
    /// default, so the code only names what differs.
    fn for_switch(on: bool, default: bool) -> Self {
        match (on == default, on) {
            (true, _) => Self::Default,
            (false, true) => Self::On,
            (false, false) => Self::Off,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssociationOptions {
    pub kind: AssociationKind,
    pub name: String,
    /// A query, such as `order(created_at: :desc)`, or a whole lambda.
    pub scope: String,
    pub class_name: String,
    pub foreign_key: String,
    pub foreign_type: String,
    pub primary_key: String,
    pub inverse_of: String,
    pub through: String,
    pub source: String,
    pub source_type: String,
    /// The polymorphic interface the other model declares.
    pub as_name: String,
    pub join_table: String,
    pub association_foreign_key: String,
    pub dependent: Dependent,
    /// `true` for the default column, a column name, or empty for none.
    pub counter_cache: String,
    /// A Ruby expression for the record to use when none is assigned.
    pub default: String,
    /// A module, or several separated by spaces or commas.
    pub extend: String,
    pub ensuring_owner_was: String,
    pub before_add: String,
    pub after_add: String,
    pub before_remove: String,
    pub after_remove: String,
    pub validate: Toggle,
    pub autosave: Toggle,
    pub optional: bool,
    pub required: bool,
    pub polymorphic: bool,
    pub touch: bool,
    pub strict_loading: bool,
    pub deprecated: bool,
    pub disable_joins: bool,
    pub index_errors: bool,
}

/// `:name` for a Ruby identifier, or a string for anything else.
fn symbol_or_string(text: &str) -> String {
    let name = text.trim_start_matches(':');
    if is_identifier(name) {
        format!(":{name}")
    } else {
        ruby_string(text)
    }
}

fn lambda(text: &str) -> String {
    if text.starts_with("->") || text.starts_with("lambda") || text.starts_with("proc") {
        text.to_string()
    } else {
        format!("-> {{ {text} }}")
    }
}

fn words(text: &str) -> Vec<&str> {
    text.split(|character: char| character.is_whitespace() || character == ',')
        .filter(|word| !word.is_empty())
        .collect()
}

impl AssociationOptions {
    /// The Ruby code for this association, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let kind = self.kind;
        let name = self.name.trim().trim_start_matches(':');
        if name.is_empty() {
            return Err("Enter the name of the association.");
        }
        if !is_identifier(name) {
            return Err("The name must be a Ruby identifier.");
        }
        if kind.is_through() && self.through.trim().is_empty() {
            return Err("Enter the association to go through.");
        }

        let mut parts = vec![format!("{} :{name}", kind.method())];
        let scope = self.scope.trim();
        if !scope.is_empty() {
            parts.push(lambda(scope));
        }

        let mut option = |key: &str, value: String| parts.push(format!("{key}: {value}"));
        let symbol = |text: &str| {
            Some(text.trim())
                .filter(|text| !text.is_empty())
                .map(symbol_or_string)
        };
        let string = |text: &str| {
            Some(text.trim())
                .filter(|text| !text.is_empty())
                .map(ruby_string)
        };
        let symbols = |text: &str| {
            let names = words(text);
            match names.as_slice() {
                [] => None,
                [single] => Some(symbol_or_string(single)),
                several => Some(format!(
                    "[ {} ]",
                    several
                        .iter()
                        .map(|name| symbol_or_string(name))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
        };
        let polymorphic_belongs_to = kind == AssociationKind::BelongsTo && self.polymorphic;

        if kind.is_through() {
            if let Some(value) = symbol(&self.through) {
                option("through", value);
            }
            if let Some(value) = symbol(&self.source) {
                option("source", value);
            }
            if let Some(value) = string(&self.source_type) {
                option("source_type", value);
            }
        }
        if polymorphic_belongs_to {
            option("polymorphic", "true".to_string());
        } else if let Some(value) = string(&self.class_name) {
            option("class_name", value);
        }
        if kind.is_has_direct()
            && let Some(value) = symbol(&self.as_name)
        {
            option("as", value);
        }
        if kind == AssociationKind::HasAndBelongsToMany
            && let Some(value) = string(&self.join_table)
        {
            option("join_table", value);
        }
        if !kind.is_through()
            && let Some(value) = symbols(&self.foreign_key)
        {
            option("foreign_key", value);
        }
        // Rails only takes `foreign_type:` on a has association alongside `as:`.
        let polymorphic_has = kind.is_has_direct() && !self.as_name.trim().is_empty();
        if (polymorphic_belongs_to || polymorphic_has)
            && let Some(value) = symbol(&self.foreign_type)
        {
            option("foreign_type", value);
        }
        if kind == AssociationKind::HasAndBelongsToMany
            && let Some(value) = symbol(&self.association_foreign_key)
        {
            option("association_foreign_key", value);
        }
        if kind.is_direct() {
            if let Some(value) = symbol(&self.primary_key) {
                option("primary_key", value);
            }
            if let Some(value) = symbol(&self.inverse_of) {
                option("inverse_of", value);
            }
        }
        if kind.dependent_choices().contains(&self.dependent)
            && let Some(dependent) = self.dependent.key()
        {
            option("dependent", format!(":{dependent}"));
        }
        if kind.is_direct()
            && self.dependent == Dependent::DestroyAsync
            && let Some(value) = symbol(&self.ensuring_owner_was)
        {
            option("ensuring_owner_was", value);
        }
        if kind == AssociationKind::BelongsTo {
            if self.optional {
                option("optional", "true".to_string());
            }
            let default = self.default.trim();
            if !default.is_empty() {
                option("default", lambda(default));
            }
        }
        if kind == AssociationKind::HasOne && self.required {
            option("required", "true".to_string());
        }
        if matches!(kind, AssociationKind::BelongsTo | AssociationKind::HasOne) && self.touch {
            option("touch", "true".to_string());
        }
        if matches!(kind, AssociationKind::BelongsTo | AssociationKind::HasMany) {
            match self.counter_cache.trim() {
                "" => {}
                "true" if kind == AssociationKind::BelongsTo => {
                    option("counter_cache", "true".to_string())
                }
                "true" => return Err("Enter the counter cache column's name."),
                column => option("counter_cache", symbol_or_string(column)),
            }
        }
        for (key, toggle) in [("validate", self.validate), ("autosave", self.autosave)] {
            match toggle {
                Toggle::Default => {}
                Toggle::On => option(key, "true".to_string()),
                Toggle::Off => option(key, "false".to_string()),
            }
        }
        if self.strict_loading {
            option("strict_loading", "true".to_string());
        }
        if self.deprecated {
            option("deprecated", "true".to_string());
        }
        if kind.is_through() && self.disable_joins {
            option("disable_joins", "true".to_string());
        }
        if matches!(
            kind,
            AssociationKind::HasMany | AssociationKind::HasManyThrough
        ) && self.index_errors
        {
            option("index_errors", "true".to_string());
        }
        if kind.is_collection() {
            let modules = words(&self.extend);
            match modules.as_slice() {
                [] => {}
                [single] => option("extend", single.to_string()),
                several => option("extend", format!("[ {} ]", several.join(", "))),
            }
            for (key, value) in [
                ("before_add", &self.before_add),
                ("after_add", &self.after_add),
                ("before_remove", &self.before_remove),
                ("after_remove", &self.after_remove),
            ] {
                if let Some(value) = symbols(value) {
                    option(key, value);
                }
            }
        }
        Ok(parts.join(", "))
    }
}

pub(crate) struct AssociationDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    kind: AssociationKind,
    name_input: Entity<InputField>,
    scope_input: Entity<InputField>,
    class_name_input: Entity<InputField>,
    foreign_key_input: Entity<InputField>,
    foreign_type_input: Entity<InputField>,
    primary_key_input: Entity<InputField>,
    inverse_of_input: Entity<InputField>,
    through_input: Entity<InputField>,
    source_input: Entity<InputField>,
    source_type_input: Entity<InputField>,
    as_input: Entity<InputField>,
    join_table_input: Entity<InputField>,
    association_foreign_key_input: Entity<InputField>,
    counter_cache_input: Entity<InputField>,
    default_input: Entity<InputField>,
    extend_input: Entity<InputField>,
    ensuring_owner_was_input: Entity<InputField>,
    before_add_input: Entity<InputField>,
    after_add_input: Entity<InputField>,
    before_remove_input: Entity<InputField>,
    after_remove_input: Entity<InputField>,
    dependent: Dependent,
    validate: Toggle,
    autosave: Toggle,
    optional: bool,
    required: bool,
    polymorphic: bool,
    touch: bool,
    strict_loading: bool,
    deprecated: bool,
    disable_joins: bool,
    index_errors: bool,
    error: Option<SharedString>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
}

impl AssociationDialog {
    /// Opens the dialog for the active editor, or reports that there is none.
    pub(crate) fn toggle(
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(editor) = workspace.active_item_as::<Editor>(cx) else {
            workspace.show_error("Open a file to insert code into.".to_string(), cx);
            return;
        };
        let editor = editor.downgrade();
        workspace.toggle_modal(window, cx, |window, cx| Self::new(editor, window, cx));
    }

    fn new(editor: WeakEntity<Editor>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let defaults = AssociationOptions::default();
        let input = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputField::new(window, cx, placeholder).tab_index(0))
        };
        let load_facts =
            ProjectFacts::load_into(&editor, cx, |this: &mut Self, facts| this.facts = facts);
        Self {
            facts: ProjectFacts::default(),
            _load_facts: load_facts,
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            kind: defaults.kind,
            name_input: input(defaults.kind.name_placeholder(), window, cx),
            scope_input: input("order created_at: :desc", window, cx),
            class_name_input: input("User", window, cx),
            foreign_key_input: input("author_id", window, cx),
            foreign_type_input: input("imageable_type", window, cx),
            primary_key_input: input("uuid", window, cx),
            inverse_of_input: input("posts", window, cx),
            through_input: input("appointments", window, cx),
            source_input: input("patient", window, cx),
            source_type_input: input("Patient", window, cx),
            as_input: input("imageable", window, cx),
            join_table_input: input("posts_tags", window, cx),
            association_foreign_key_input: input("tag_id", window, cx),
            counter_cache_input: input("true", window, cx),
            default_input: input("Current.user", window, cx),
            extend_input: input("FindRecentExtension", window, cx),
            ensuring_owner_was_input: input("deletable?", window, cx),
            before_add_input: input("check_limit", window, cx),
            after_add_input: input("log_added", window, cx),
            before_remove_input: input("check_removable", window, cx),
            after_remove_input: input("log_removed", window, cx),
            dependent: defaults.dependent,
            validate: defaults.validate,
            autosave: defaults.autosave,
            optional: defaults.optional,
            required: defaults.required,
            polymorphic: defaults.polymorphic,
            touch: defaults.touch,
            strict_loading: defaults.strict_loading,
            deprecated: defaults.deprecated,
            disable_joins: defaults.disable_joins,
            index_errors: defaults.index_errors,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> AssociationOptions {
        let text = |input: &Entity<InputField>| input.read(cx).text(cx);
        AssociationOptions {
            kind: self.kind,
            name: text(&self.name_input),
            scope: text(&self.scope_input),
            class_name: text(&self.class_name_input),
            foreign_key: text(&self.foreign_key_input),
            foreign_type: text(&self.foreign_type_input),
            primary_key: text(&self.primary_key_input),
            inverse_of: text(&self.inverse_of_input),
            through: text(&self.through_input),
            source: text(&self.source_input),
            source_type: text(&self.source_type_input),
            as_name: text(&self.as_input),
            join_table: text(&self.join_table_input),
            association_foreign_key: text(&self.association_foreign_key_input),
            counter_cache: text(&self.counter_cache_input),
            default: text(&self.default_input),
            extend: text(&self.extend_input),
            ensuring_owner_was: text(&self.ensuring_owner_was_input),
            before_add: text(&self.before_add_input),
            after_add: text(&self.after_add_input),
            before_remove: text(&self.before_remove_input),
            after_remove: text(&self.after_remove_input),
            dependent: self.dependent,
            validate: self.validate,
            autosave: self.autosave,
            optional: self.optional,
            required: self.required,
            polymorphic: self.polymorphic,
            touch: self.touch,
            strict_loading: self.strict_loading,
            deprecated: self.deprecated,
            disable_joins: self.disable_joins,
            index_errors: self.index_errors,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.insert(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = match self.options(cx).code() {
            Ok(code) => code,
            Err(missing) => {
                self.error = Some(missing.into());
                cx.notify();
                return;
            }
        };
        cx.emit(DismissEvent);
        let facts = self.facts.clone();
        self.editor
            .update(cx, |editor, cx| {
                crate::options_dialog::insert_declaration_with(
                    editor,
                    &code,
                    Some(&facts),
                    window,
                    cx,
                );
                window.focus(&editor.focus_handle(cx), cx);
            })
            .log_err();
    }

    fn set_kind(&mut self, kind: AssociationKind, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = kind;
        if !kind.dependent_choices().contains(&self.dependent) {
            self.dependent = Dependent::None;
        }
        self.name_input.update(cx, |input, cx| {
            input
                .editor()
                .set_placeholder_text(kind.name_placeholder(), window, cx)
        });
        self.error = None;
        cx.notify();
    }

    fn text_row(
        title: &'static str,
        description: &'static str,
        input: &Entity<InputField>,
    ) -> AnyElement {
        settings_layout::row(
            title,
            Some(description.into()),
            settings_layout::text_input(input),
        )
    }

    fn select_row(
        id: &'static str,
        title: &'static str,
        description: &'static str,
        input: &Entity<InputField>,
        items: Vec<String>,
        multiple: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        settings_layout::row(
            title,
            Some(description.into()),
            combo_box(
                &format!("association-{id}"),
                input,
                items,
                multiple,
                window,
                cx,
            ),
        )
    }

    /// Names the association could take: the `_id` columns of this model for
    /// `belongs_to`, and the tables otherwise.
    fn name_suggestions(&self) -> Vec<String> {
        if self.kind == AssociationKind::BelongsTo {
            return self
                .facts
                .columns()
                .iter()
                .filter_map(|column| column.strip_suffix("_id"))
                .map(str::to_string)
                .collect();
        }
        let tables = self.facts.items(Source::Tables);
        if self.kind.is_singular() {
            tables
                .iter()
                .map(|table| project_facts::singularize(table))
                .collect()
        } else {
            tables
        }
    }

    /// The model the association points at.
    fn target_class(&self, cx: &App) -> String {
        let class_name = self.class_name_input.read(cx).text(cx);
        let class_name = class_name.trim();
        if !class_name.is_empty() {
            return class_name.to_string();
        }
        let name = self.name_input.read(cx).text(cx);
        project_facts::class_for_association(name.trim(), !self.kind.is_singular())
    }

    /// The columns of the table that holds the foreign key: this model's for
    /// `belongs_to`, the other model's otherwise.
    fn foreign_key_columns(&self, cx: &App) -> Vec<String> {
        if self.kind == AssociationKind::BelongsTo {
            self.facts.columns().to_vec()
        } else {
            self.facts.columns_of_model(&self.target_class(cx))
        }
    }

    /// The columns of the table the foreign key points at.
    fn primary_key_columns(&self, cx: &App) -> Vec<String> {
        if self.kind == AssociationKind::BelongsTo {
            self.facts.columns_of_model(&self.target_class(cx))
        } else {
            self.facts.columns().to_vec()
        }
    }

    fn switch_row(
        id: &'static str,
        title: &'static str,
        description: &'static str,
        value: bool,
        set: fn(&mut Self, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        settings_layout::row(
            title,
            Some(description.into()),
            settings_layout::switch(id, value, cx.weak_entity(), set),
        )
    }

    fn render_association_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let kind = self.kind;
        let kind_entries = AssociationKind::ALL
            .into_iter()
            .map(|kind| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: kind.label().into(),
                    on_select: Rc::new(move |window, cx| {
                        this.update(cx, |this, cx| this.set_kind(kind, window, cx))
                            .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![
            settings_layout::row(
                "Type",
                Some(kind.description().into()),
                settings_layout::dropdown(
                    "association-kind",
                    kind.label(),
                    kind_entries,
                    window,
                    cx,
                ),
            ),
            Self::select_row(
                "name",
                "Name",
                if kind.is_singular() {
                    "Singular, such as author."
                } else {
                    "Plural, such as comments."
                },
                &self.name_input,
                self.name_suggestions(),
                false,
                window,
                cx,
            ),
            Self::text_row(
                "Scope",
                "A query that narrows the records, such as order(created_at: :desc).",
                &self.scope_input,
            ),
        ];
        if kind.is_through() {
            let through = self.through_input.read(cx).text(cx);
            let through_associations = self
                .facts
                .file_association_class(through.trim())
                .map(|class| self.facts.associations_of_model(&class))
                .unwrap_or_default();
            rows.push(Self::select_row(
                "through",
                "Through",
                "The association on this model to go through.",
                &self.through_input,
                self.facts.items(Source::FileAssociations),
                false,
                window,
                cx,
            ));
            rows.push(Self::select_row(
                "source",
                "Source",
                "The association on the through model. Leave empty when it has this name.",
                &self.source_input,
                through_associations,
                false,
                window,
                cx,
            ));
            rows.push(Self::select_row(
                "source-type",
                "Source type",
                "The class, when the source association is polymorphic.",
                &self.source_type_input,
                self.facts.items(Source::Models),
                false,
                window,
                cx,
            ));
        }
        if kind == AssociationKind::BelongsTo {
            rows.push(Self::switch_row(
                "polymorphic",
                "Polymorphic",
                "The record can be of any model, named in a _type column.",
                self.polymorphic,
                |this, value| this.polymorphic = value,
                cx,
            ));
            rows.push(Self::switch_row(
                "optional",
                "Optional",
                "Allow saving without the associated record.",
                self.optional,
                |this, value| this.optional = value,
                cx,
            ));
        }
        // `belongs_to` is required by default, and Rails deprecates `required:` on it.
        if kind == AssociationKind::HasOne {
            rows.push(Self::switch_row(
                "required",
                "Required",
                "Validate that the associated record is present.",
                self.required,
                |this, value| this.required = value,
                cx,
            ));
        }
        if kind.is_has_direct() {
            rows.push(Self::text_row(
                "As",
                "The polymorphic interface the other model belongs to.",
                &self.as_input,
            ));
        }
        let dependent_choices = kind.dependent_choices();
        if !dependent_choices.is_empty() {
            let dependent_entries = std::iter::once(Dependent::None)
                .chain(dependent_choices.iter().copied())
                .map(|dependent| {
                    let this = cx.weak_entity();
                    DropdownEntry {
                        label: dependent.label().into(),
                        on_select: Rc::new(move |_, cx| {
                            this.update(cx, |this, cx| {
                                this.dependent = dependent;
                                cx.notify();
                            })
                            .log_err();
                        }),
                    }
                })
                .collect();
            rows.push(settings_layout::row(
                "Dependent",
                Some("What happens to the associated records when this one is destroyed.".into()),
                settings_layout::dropdown(
                    "dependent",
                    self.dependent.label(),
                    dependent_entries,
                    window,
                    cx,
                ),
            ));
        }
        settings_layout::group("Association", rows, cx)
    }

    fn render_keys_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let kind = self.kind;
        let polymorphic_belongs_to = kind == AssociationKind::BelongsTo && self.polymorphic;
        let foreign_key_columns = self.foreign_key_columns(cx);
        let mut rows = Vec::new();
        if !polymorphic_belongs_to {
            rows.push(Self::select_row(
                "class-name",
                "Class name",
                "The model, when it can't be inferred from the name.",
                &self.class_name_input,
                self.facts.items(Source::Models),
                false,
                window,
                cx,
            ));
        }
        if kind == AssociationKind::HasAndBelongsToMany {
            rows.push(Self::select_row(
                "join-table",
                "Join table",
                "When it isn't the two table names in alphabetical order.",
                &self.join_table_input,
                self.facts.items(Source::Tables),
                false,
                window,
                cx,
            ));
        }
        if !kind.is_through() {
            rows.push(Self::select_row(
                "foreign-key",
                "Foreign key",
                "The column holding the key, when it isn't the default. Several for a composite key.",
                &self.foreign_key_input,
                foreign_key_columns.clone(),
                true,
                window,
                cx,
            ));
        }
        if polymorphic_belongs_to || kind.is_has_direct() {
            rows.push(Self::select_row(
                "foreign-type",
                "Foreign type",
                "The polymorphic _type column, when it isn't the default. Used with As.",
                &self.foreign_type_input,
                foreign_key_columns,
                false,
                window,
                cx,
            ));
        }
        if kind == AssociationKind::HasAndBelongsToMany {
            rows.push(Self::text_row(
                "Association foreign key",
                "The join table's column for the other model.",
                &self.association_foreign_key_input,
            ));
        }
        if kind.is_direct() {
            let target_class = self.target_class(cx);
            rows.push(Self::select_row(
                "primary-key",
                "Primary key",
                "The column the foreign key points at, when it isn't id.",
                &self.primary_key_input,
                self.primary_key_columns(cx),
                true,
                window,
                cx,
            ));
            rows.push(Self::select_row(
                "inverse-of",
                "Inverse of",
                "The association on the other model that points back here.",
                &self.inverse_of_input,
                self.facts.associations_of_model(&target_class),
                false,
                window,
                cx,
            ));
        }
        settings_layout::group("Keys", rows, cx)
    }

    fn render_options_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let kind = self.kind;
        let mut rows = Vec::new();
        if matches!(kind, AssociationKind::BelongsTo | AssociationKind::HasOne) {
            rows.push(Self::switch_row(
                "touch",
                "Touch",
                "Update the associated record's updated_at when this one changes.",
                self.touch,
                |this, value| this.touch = value,
                cx,
            ));
        }
        if kind == AssociationKind::BelongsTo {
            rows.push(Self::select_row(
                "counter-cache",
                "Counter cache",
                "Keep a count of these records on the other model: true for its _count column, or the column's name. Leave empty for none.",
                &self.counter_cache_input,
                std::iter::once("true".to_string())
                    .chain(
                        self.primary_key_columns(cx)
                            .into_iter()
                            .filter(|column| column.ends_with("_count")),
                    )
                    .collect(),
                false,
                window,
                cx,
            ));
        }
        if kind == AssociationKind::HasMany {
            rows.push(Self::select_row(
                "counter-cache",
                "Counter cache",
                "The count column on this model, when the other model's belongs_to keeps one under another name. Leave empty for the default.",
                &self.counter_cache_input,
                self.facts
                    .columns()
                    .iter()
                    .filter(|column| column.ends_with("_count"))
                    .cloned()
                    .collect(),
                false,
                window,
                cx,
            ));
        }
        if kind == AssociationKind::BelongsTo {
            rows.push(Self::text_row(
                "Default",
                "A Ruby expression for the record to use when none is assigned.",
                &self.default_input,
            ));
        }
        // Rails validates the new records of a collection by default, and
        // not those of a single association.
        rows.push(Self::switch_row(
            "validate",
            "Validate",
            "Validate the associated records when this one is saved.",
            self.validate.is_on(kind.is_collection()),
            |this, value| this.validate = Toggle::for_switch(value, this.kind.is_collection()),
            cx,
        ));
        rows.push(Self::switch_row(
            "autosave",
            "Autosave",
            "Save changes to loaded associated records too, not only new ones.",
            self.autosave.is_on(false),
            |this, value| this.autosave = Toggle::for_switch(value, false),
            cx,
        ));
        rows.push(Self::switch_row(
            "strict-loading",
            "Strict loading",
            "Raise when the records are loaded lazily.",
            self.strict_loading,
            |this, value| this.strict_loading = value,
            cx,
        ));
        rows.push(Self::switch_row(
            "deprecated",
            "Deprecated",
            "Report each use of the association. Rails 8.1 and later.",
            self.deprecated,
            |this, value| this.deprecated = value,
            cx,
        ));
        if kind.is_through() {
            rows.push(Self::switch_row(
                "disable-joins",
                "Disable joins",
                "Load with separate queries, for tables in different databases.",
                self.disable_joins,
                |this, value| this.disable_joins = value,
                cx,
            ));
        }
        if matches!(
            kind,
            AssociationKind::HasMany | AssociationKind::HasManyThrough
        ) {
            rows.push(Self::switch_row(
                "index-errors",
                "Index errors",
                "Name errors with the record's position, such as comments[0].body.",
                self.index_errors,
                |this, value| this.index_errors = value,
                cx,
            ));
        }
        if kind.is_direct() && self.dependent == Dependent::DestroyAsync {
            rows.push(Self::text_row(
                "Ensuring owner was",
                "A method the owner must pass before the job deletes the records.",
                &self.ensuring_owner_was_input,
            ));
        }
        if kind.is_collection() {
            rows.push(Self::text_row(
                "Extend",
                "Modules whose methods are added to the collection.",
                &self.extend_input,
            ));
        }
        settings_layout::group("Options", rows, cx)
    }

    fn render_collection_callbacks_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.kind.is_collection() {
            return Vec::new();
        }
        let callbacks = [
            (
                "before-add",
                "Before add",
                "Methods called before a record is added.",
                &self.before_add_input,
            ),
            (
                "after-add",
                "After add",
                "Methods called after a record is added.",
                &self.after_add_input,
            ),
            (
                "before-remove",
                "Before remove",
                "Methods called before a record is removed.",
                &self.before_remove_input,
            ),
            (
                "after-remove",
                "After remove",
                "Methods called after a record is removed.",
                &self.after_remove_input,
            ),
        ];
        let methods = self.facts.items(Source::Methods);
        let rows = callbacks
            .into_iter()
            .map(|(id, title, description, input)| {
                Self::select_row(
                    id,
                    title,
                    description,
                    input,
                    methods.clone(),
                    true,
                    window,
                    cx,
                )
            })
            .collect();
        settings_layout::group("Collection callbacks", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for AssociationDialog {}

impl ModalView for AssociationDialog {}

impl Focusable for AssociationDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for AssociationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let mut items = self.render_association_section(window, cx);
        items.extend(self.render_keys_section(window, cx));
        items.extend(self.render_options_section(window, cx));
        items.extend(self.render_collection_callbacks_section(window, cx));
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsAssociationDialog")
            .track_focus(&self.focus_handle)
            .tab_group()
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                window.focus_next(cx);
                this.content.reveal_focused(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                window.focus_prev(cx);
                this.content.reveal_focused(window, cx);
            }))
            .elevation_3(cx)
            .w(rems(44.))
            .max_h(rems(44.))
            .child(
                Modal::new("rails-association", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Association")
                            .description("Adds an Active Record association at the cursor.")
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(
                                error.map(|error| {
                                    Label::new(error)
                                        .size(LabelSize::Small)
                                        .color(Color::Error)
                                }),
                            )
                            .end_slot(
                                h_flex()
                                    .gap_1()
                                    .child(settings_layout::documentation_button(
                                        settings_layout::api_documentation_url(&format!(
                                            "classes/ActiveRecord/Associations/ClassMethods.html#method-i-{}",
                                            self.kind.method()
                                        )),
                                    ))
                                    .child(
                                        Button::new("insert", "Insert")
                                            .style(ButtonStyle::Subtle)
                                            .disabled(invalid)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.insert(window, cx)
                                            })),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn association(kind: AssociationKind, name: &str) -> AssociationOptions {
        AssociationOptions {
            kind,
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_belongs_to() {
        assert_eq!(
            association(AssociationKind::BelongsTo, "author").code(),
            Ok("belongs_to :author".to_string())
        );
        let options = AssociationOptions {
            class_name: "User".to_string(),
            foreign_key: "author_id".to_string(),
            inverse_of: "posts".to_string(),
            optional: true,
            touch: true,
            counter_cache: "posts_count".to_string(),
            default: "Current.user".to_string(),
            autosave: Toggle::Off,
            ..association(AssociationKind::BelongsTo, "author")
        };
        assert_eq!(
            options.code(),
            Ok(
                "belongs_to :author, class_name: \"User\", foreign_key: :author_id, \
                inverse_of: :posts, optional: true, default: -> { Current.user }, \
                touch: true, counter_cache: :posts_count, autosave: false"
                    .to_string()
            )
        );
        let options = AssociationOptions {
            polymorphic: true,
            class_name: "Ignored".to_string(),
            foreign_type: "kind".to_string(),
            counter_cache: "true".to_string(),
            ..association(AssociationKind::BelongsTo, "imageable")
        };
        assert_eq!(
            options.code(),
            Ok(
                "belongs_to :imageable, polymorphic: true, foreign_type: :kind, \
                 counter_cache: true"
                    .to_string()
            )
        );
        let options = AssociationOptions {
            required: true,
            deprecated: true,
            ..association(AssociationKind::BelongsTo, "author")
        };
        assert_eq!(
            options.code(),
            Ok("belongs_to :author, deprecated: true".to_string()),
            "Rails deprecates required: on belongs_to"
        );
    }

    #[test]
    fn test_has_many() {
        let options = AssociationOptions {
            scope: "order(created_at: :desc)".to_string(),
            as_name: "commentable".to_string(),
            dependent: Dependent::DestroyAsync,
            ensuring_owner_was: "deletable?".to_string(),
            foreign_key: "tenant_id, post_id".to_string(),
            validate: Toggle::Off,
            strict_loading: true,
            index_errors: true,
            extend: "FindRecent Pagination".to_string(),
            before_add: "check_limit".to_string(),
            after_remove: "log_removed, notify".to_string(),
            ..association(AssociationKind::HasMany, "comments")
        };
        assert_eq!(
            options.code(),
            Ok(
                "has_many :comments, -> { order(created_at: :desc) }, as: :commentable, \
                 foreign_key: [ :tenant_id, :post_id ], dependent: :destroy_async, \
                 ensuring_owner_was: :deletable?, validate: false, strict_loading: true, \
                 index_errors: true, extend: [ FindRecent, Pagination ], \
                 before_add: :check_limit, after_remove: [ :log_removed, :notify ]"
                    .to_string()
            )
        );
        let options = AssociationOptions {
            dependent: Dependent::Delete,
            touch: true,
            foreign_type: "kind".to_string(),
            ensuring_owner_was: "deletable?".to_string(),
            ..association(AssociationKind::HasMany, "comments")
        };
        assert_eq!(
            options.code(),
            Ok("has_many :comments".to_string()),
            "Rails rejects dependent: :delete and touch: on has_many, foreign_type: without as:, \
             and ensuring_owner_was: without dependent: :destroy_async"
        );
    }

    #[test]
    fn test_has_one() {
        let options = AssociationOptions {
            required: true,
            touch: true,
            autosave: Toggle::On,
            ..association(AssociationKind::HasOne, "profile")
        };
        assert_eq!(
            options.code(),
            Ok("has_one :profile, required: true, touch: true, autosave: true".to_string())
        );
    }

    #[test]
    fn test_through() {
        let options = AssociationOptions {
            through: "appointments".to_string(),
            source: "patient".to_string(),
            foreign_key: "ignored_id".to_string(),
            disable_joins: true,
            ..association(AssociationKind::HasManyThrough, "patients")
        };
        assert_eq!(
            options.code(),
            Ok(
                "has_many :patients, through: :appointments, source: :patient, \
                 disable_joins: true"
                    .to_string()
            )
        );
        assert_eq!(
            association(AssociationKind::HasOneThrough, "account_history").code(),
            Err("Enter the association to go through.")
        );
    }

    #[test]
    fn test_has_and_belongs_to_many() {
        let options = AssociationOptions {
            join_table: "posts_tags".to_string(),
            association_foreign_key: "tag_id".to_string(),
            inverse_of: "ignored".to_string(),
            after_add: "touch_post".to_string(),
            ..association(AssociationKind::HasAndBelongsToMany, "tags")
        };
        assert_eq!(
            options.code(),
            Ok(
                "has_and_belongs_to_many :tags, join_table: \"posts_tags\", \
                 association_foreign_key: :tag_id, after_add: :touch_post"
                    .to_string()
            )
        );
    }

    #[test]
    fn test_name_required() {
        assert_eq!(
            association(AssociationKind::HasMany, "").code(),
            Err("Enter the name of the association.")
        );
        assert_eq!(
            association(AssociationKind::HasMany, "Comments").code(),
            Err("The name must be a Ruby identifier.")
        );
    }

    #[test]
    fn test_counter_cache() {
        assert_eq!(
            AssociationOptions {
                counter_cache: "true".to_string(),
                ..association(AssociationKind::HasMany, "comments")
            }
            .code(),
            Err("Enter the counter cache column's name.")
        );
        assert_eq!(
            AssociationOptions {
                counter_cache: "approved_comments_count".to_string(),
                ..association(AssociationKind::HasMany, "comments")
            }
            .code(),
            Ok("has_many :comments, counter_cache: :approved_comments_count".to_string())
        );
    }

    #[test]
    fn test_toggle_for_switch() {
        assert_eq!(Toggle::for_switch(true, true), Toggle::Default);
        assert_eq!(Toggle::for_switch(false, true), Toggle::Off);
        assert_eq!(Toggle::for_switch(true, false), Toggle::On);
        assert_eq!(Toggle::for_switch(false, false), Toggle::Default);
        assert!(Toggle::Default.is_on(true));
        assert!(!Toggle::Off.is_on(true));
    }
}
