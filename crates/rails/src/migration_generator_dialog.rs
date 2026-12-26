use std::{path::PathBuf, rc::Rc};

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Task, WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    combo_box::combo_box,
    command_preview,
    model_generator_dialog::{FieldList, ModelField},
    project_facts::{ProjectFacts, Source},
    run_rails_command,
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// What the migration does. Rails writes the migration's body from its name,
/// so each kind maps to a naming pattern the generator recognizes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MigrationKind {
    #[default]
    AddColumns,
    RemoveColumns,
    CreateTable,
    CreateJoinTable,
    /// An empty migration with a name of the user's choosing.
    Custom,
}

impl MigrationKind {
    const ALL: [Self; 5] = [
        Self::AddColumns,
        Self::RemoveColumns,
        Self::CreateTable,
        Self::CreateJoinTable,
        Self::Custom,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::AddColumns => "Add columns",
            Self::RemoveColumns => "Remove columns",
            Self::CreateTable => "Create table",
            Self::CreateJoinTable => "Create join table",
            Self::Custom => "Custom",
        }
    }

    fn has_fields(self) -> bool {
        matches!(
            self,
            Self::AddColumns | Self::RemoveColumns | Self::CreateTable
        )
    }

    fn fields_description(self) -> &'static str {
        match self {
            Self::RemoveColumns => {
                "The columns to remove. Keeping their types lets the migration be rolled back."
            }
            Self::CreateTable => "The table's columns. Fields left without a name are skipped.",
            _ => "The columns to add. Fields left without a name are skipped.",
        }
    }
}

/// Turns `UserAccounts` or `user accounts` into `user_accounts`, the form Rails
/// expects inside a migration name.
fn underscore(text: &str) -> String {
    let mut result = String::new();
    let mut previous_is_lowercase_or_digit = false;
    for character in text.trim().chars() {
        if character.is_whitespace() || character == '-' {
            if !result.ends_with('_') && !result.is_empty() {
                result.push('_');
            }
            previous_is_lowercase_or_digit = false;
            continue;
        }
        if character.is_uppercase() && previous_is_lowercase_or_digit {
            result.push('_');
        }
        previous_is_lowercase_or_digit = character.is_lowercase() || character.is_ascii_digit();
        result.extend(character.to_lowercase());
    }
    result
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationOptions {
    pub kind: MigrationKind,
    /// The migration's name, used only by [`MigrationKind::Custom`].
    pub name: String,
    pub table: String,
    /// The second table of a join table.
    pub other_table: String,
    pub fields: Vec<ModelField>,
    /// Only used by [`MigrationKind::CreateTable`].
    pub timestamps: bool,
    pub pretend: bool,
    pub force: bool,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            kind: MigrationKind::default(),
            name: String::new(),
            table: String::new(),
            other_table: String::new(),
            fields: Vec::new(),
            timestamps: true,
            pretend: false,
            force: false,
        }
    }
}

impl MigrationOptions {
    /// What is missing before the migration can be generated, if anything.
    pub fn missing(&self) -> Option<&'static str> {
        let has_fields = self
            .fields
            .iter()
            .any(|field| !field.name.trim().is_empty());
        match self.kind {
            MigrationKind::Custom if underscore(&self.name).is_empty() => {
                Some("Enter the migration's name.")
            }
            MigrationKind::Custom => None,
            MigrationKind::CreateTable if underscore(&self.table).is_empty() => {
                Some("Enter the table's name.")
            }
            _ if underscore(&self.table).is_empty() => Some("Pick the table."),
            MigrationKind::CreateJoinTable if underscore(&self.other_table).is_empty() => {
                Some("Pick the second table.")
            }
            MigrationKind::AddColumns if !has_fields => Some("Enter a column's name."),
            MigrationKind::RemoveColumns if !has_fields => Some("Pick a column to remove."),
            _ => None,
        }
    }

    /// The migration's name, such as `add_email_to_users`.
    pub fn migration_name(&self) -> String {
        let table = underscore(&self.table);
        let columns = || {
            let names: Vec<String> = self
                .fields
                .iter()
                .map(|field| underscore(&field.name))
                .filter(|name| !name.is_empty())
                .collect();
            if names.is_empty() {
                "columns".to_string()
            } else {
                names.join("_and_")
            }
        };
        match self.kind {
            MigrationKind::AddColumns => format!("add_{}_to_{table}", columns()),
            MigrationKind::RemoveColumns => format!("remove_{}_from_{table}", columns()),
            MigrationKind::CreateTable => format!("create_{table}"),
            MigrationKind::CreateJoinTable => format!(
                "create_join_table_{table}_{}",
                underscore(&self.other_table)
            ),
            MigrationKind::Custom => underscore(&self.name),
        }
    }

    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec![
            "generate".to_string(),
            "migration".to_string(),
            self.migration_name(),
        ];
        match self.kind {
            MigrationKind::CreateJoinTable => {
                arguments.push(underscore(&self.table));
                arguments.push(underscore(&self.other_table));
            }
            kind if kind.has_fields() => {
                arguments.extend(self.fields.iter().filter_map(ModelField::argument));
            }
            _ => {}
        }
        let flags = [
            (
                self.kind == MigrationKind::CreateTable && !self.timestamps,
                "--no-timestamps",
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
        arguments
    }
}

pub(crate) struct MigrationGeneratorDialog {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    kind: MigrationKind,
    name_input: Entity<InputField>,
    table_input: Entity<InputField>,
    other_table_input: Entity<InputField>,
    fields: Entity<FieldList>,
    timestamps: bool,
    pretend: bool,
    force: bool,
    /// Whether the footer says why it can't run yet: once a field has
    /// changed or Enter was pressed.
    show_error: bool,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl MigrationGeneratorDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load_facts =
            ProjectFacts::load_root_into(project_root, cx, |this: &mut Self, facts| {
                this.facts = facts
            });
        let defaults = MigrationOptions::default();
        let kind = defaults.kind;
        let name_input =
            cx.new(|cx| InputField::new(window, cx, "backfill_user_names").tab_index(0));
        let table_input = cx.new(|cx| InputField::new(window, cx, "users").tab_index(0));
        let other_table_input = cx.new(|cx| InputField::new(window, cx, "roles").tab_index(0));
        let fields = cx.new(|cx| FieldList::new(kind.fields_description(), window, cx));
        let mut subscriptions = settings_layout::on_edit(
            [&name_input, &table_input, &other_table_input],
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
            workspace,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            kind,
            name_input,
            table_input,
            other_table_input,
            fields,
            timestamps: defaults.timestamps,
            pretend: defaults.pretend,
            force: defaults.force,
            show_error: false,
        }
    }

    fn set_kind(&mut self, kind: MigrationKind, cx: &mut Context<Self>) {
        self.kind = kind;
        self.fields.update(cx, |fields, cx| {
            fields.set_description(kind.fields_description(), cx)
        });
        cx.notify();
    }

    /// The columns of the table the migration removes columns from, or
    /// `None` for any other kind.
    fn removable_columns(&self, cx: &App) -> Option<Vec<String>> {
        if self.kind != MigrationKind::RemoveColumns {
            return None;
        }
        let table = underscore(&self.table_input.read(cx).text(cx));
        // A controller's class names its table without singularizing it, so
        // this reads the table's columns as they are.
        Some(self.facts.columns_of_model(&format!("{table}Controller")))
    }

    fn options(&self, cx: &App) -> MigrationOptions {
        MigrationOptions {
            kind: self.kind,
            name: self.name_input.read(cx).text(cx),
            table: self.table_input.read(cx).text(cx),
            other_table: self.other_table_input.read(cx).text(cx),
            fields: self.fields.read(cx).fields(cx),
            timestamps: self.timestamps,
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

    fn command(&self, cx: &App) -> Result<Vec<String>, SharedString> {
        let options = self.options(cx);
        match options.missing() {
            Some(missing) => Err(missing.into()),
            None => Ok(options.arguments()),
        }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = match self.command(cx) {
            Ok(arguments) => arguments,
            Err(_) => {
                self.show_error = true;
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

    fn render_migration_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let kind_entries = MigrationKind::ALL
            .into_iter()
            .map(|kind| {
                let this = this.clone();
                DropdownEntry {
                    label: kind.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| this.set_kind(kind, cx))
                            .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![settings_layout::row(
            "Kind",
            Some("Rails writes the migration from its name.".into()),
            settings_layout::dropdown(
                "migration-kind",
                self.kind.label(),
                kind_entries,
                window,
                cx,
            ),
        )];
        match self.kind {
            MigrationKind::Custom => rows.push(settings_layout::row(
                "Name",
                Some("CamelCased or under_scored. The migration starts empty.".into()),
                settings_layout::text_input(&self.name_input),
            )),
            MigrationKind::CreateJoinTable => {
                rows.push(settings_layout::row(
                    "First table",
                    Some("For a has_and_belongs_to_many association.".into()),
                    combo_box(
                        "join-first-table",
                        &self.table_input,
                        self.facts.items(Source::Tables),
                        false,
                        window,
                        cx,
                    ),
                ));
                rows.push(settings_layout::row(
                    "Second table",
                    None,
                    combo_box(
                        "join-second-table",
                        &self.other_table_input,
                        self.facts.items(Source::Tables),
                        false,
                        window,
                        cx,
                    ),
                ));
            }
            MigrationKind::CreateTable => rows.push(settings_layout::row(
                "Table",
                Some("The new table's name, in the plural.".into()),
                settings_layout::text_input(&self.table_input),
            )),
            _ => rows.push(settings_layout::row(
                "Table",
                Some(
                    "A table in db/schema.rb, or type one a migration not yet run creates.".into(),
                ),
                combo_box(
                    "migration-table",
                    &self.table_input,
                    self.facts.items(Source::Tables),
                    false,
                    window,
                    cx,
                ),
            )),
        }
        if self.kind == MigrationKind::CreateTable {
            rows.push(settings_layout::row(
                "Timestamps",
                Some("Add created_at and updated_at columns.".into()),
                settings_layout::switch("timestamps", self.timestamps, this, |this, value| {
                    this.timestamps = value
                }),
            ));
        }
        settings_layout::group("Migration", rows, cx)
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

impl MigrationGeneratorDialog {
    /// Starts the dialog on a migration that changes `table`, as the schema
    /// view opens it for the table selected there.
    pub(crate) fn set_table(&mut self, table: &str, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.table_input.read(cx).editor().clone();
        editor.set_text(table, window, cx);
        cx.notify();
    }
}

impl EventEmitter<DismissEvent> for MigrationGeneratorDialog {}

impl ModalView for MigrationGeneratorDialog {}

impl Focusable for MigrationGeneratorDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table_input.read(cx).focus_handle(cx)
    }
}

impl Render for MigrationGeneratorDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let removable_columns = self.removable_columns(cx);
        self.fields.update(cx, |fields, cx| {
            fields.set_removing_columns(removable_columns, cx)
        });
        let command = self.command(cx);
        let can_run = command.is_ok();
        let error = command.as_ref().err().cloned().filter(|_| self.show_error);
        let mut items = self.render_migration_section(window, cx);
        if self.kind.has_fields() {
            items.push(self.fields.clone().into_any_element());
        }
        items.extend(self.render_run_section(cx));
        let items = settings_layout::with_command_preview(
            items,
            command.map(|arguments| command_preview("bin/rails", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsMigrationGeneratorDialog")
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
                Modal::new(
                    "rails-generate-migration",
                    Some(self.content.scroll_handle()),
                )
                .header(
                    ModalHeader::new()
                        .headline("Generate Migration")
                        .description(
                            "Creates a migration in db/migrate, with bin/rails generate migration.",
                        )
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
                                .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_generator_dialog::FieldIndex;

    fn field(name: &str, field_type: &str) -> ModelField {
        ModelField {
            name: name.to_string(),
            field_type: field_type.to_string(),
            index: FieldIndex::None,
            ..ModelField::default()
        }
    }

    #[test]
    fn test_underscore() {
        assert_eq!(underscore(" UserAccounts "), "user_accounts");
        assert_eq!(underscore("user accounts"), "user_accounts");
        assert_eq!(underscore("HTTPRequests"), "httprequests");
        assert_eq!(underscore("line_items"), "line_items");
    }

    #[test]
    fn test_arguments() {
        let options = MigrationOptions {
            kind: MigrationKind::AddColumns,
            table: "Users".to_string(),
            fields: vec![
                field("email", "string"),
                field("", "string"),
                field("age", "integer"),
            ],
            pretend: true,
            ..Default::default()
        };
        assert_eq!(options.missing(), None);
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "migration",
                "add_email_and_age_to_users",
                "email:string",
                "age:integer",
                "--pretend",
            ]
        );

        let options = MigrationOptions {
            kind: MigrationKind::RemoveColumns,
            table: "users".to_string(),
            fields: vec![field("email", "string")],
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "migration",
                "remove_email_from_users",
                "email:string"
            ]
        );

        let options = MigrationOptions {
            kind: MigrationKind::CreateTable,
            table: "products".to_string(),
            fields: vec![field("title", "string")],
            timestamps: false,
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "migration",
                "create_products",
                "title:string",
                "--no-timestamps",
            ]
        );

        let options = MigrationOptions {
            kind: MigrationKind::CreateJoinTable,
            table: "users".to_string(),
            other_table: "roles".to_string(),
            fields: vec![field("ignored", "string")],
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            [
                "generate",
                "migration",
                "create_join_table_users_roles",
                "users",
                "roles",
            ]
        );

        let options = MigrationOptions {
            kind: MigrationKind::Custom,
            name: "BackfillUserNames".to_string(),
            fields: vec![field("ignored", "string")],
            ..Default::default()
        };
        assert_eq!(
            options.arguments(),
            ["generate", "migration", "backfill_user_names"]
        );
    }

    #[test]
    fn test_missing() {
        let options = MigrationOptions {
            kind: MigrationKind::AddColumns,
            table: "users".to_string(),
            fields: vec![field(" ", "string")],
            ..Default::default()
        };
        assert_eq!(options.missing(), Some("Enter a column's name."));

        let options = MigrationOptions {
            kind: MigrationKind::RemoveColumns,
            table: "users".to_string(),
            ..Default::default()
        };
        assert_eq!(options.missing(), Some("Pick a column to remove."));

        let options = MigrationOptions {
            kind: MigrationKind::CreateJoinTable,
            table: "users".to_string(),
            ..Default::default()
        };
        assert_eq!(options.missing(), Some("Pick the second table."));

        let options = MigrationOptions {
            kind: MigrationKind::Custom,
            table: "users".to_string(),
            ..Default::default()
        };
        assert_eq!(options.missing(), Some("Enter the migration's name."));

        let options = MigrationOptions {
            kind: MigrationKind::CreateTable,
            ..Default::default()
        };
        assert_eq!(options.missing(), Some("Enter the table's name."));

        let options = MigrationOptions {
            kind: MigrationKind::AddColumns,
            ..Default::default()
        };
        assert_eq!(options.missing(), Some("Pick the table."));
    }
}
