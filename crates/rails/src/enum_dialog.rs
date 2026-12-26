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
    project_facts::{ProjectFacts, Source},
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::{is_identifier, ruby_string, words},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Storage {
    #[default]
    Integer,
    String,
}

impl Storage {
    const ALL: [Self; 2] = [Self::Integer, Self::String];

    fn label(self) -> &'static str {
        match self {
            Self::Integer => "Integer",
            Self::String => "String",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Integer => "An integer column; the values are numbered from 0 in this order.",
            Self::String => "A string column; each value is stored as its name.",
        }
    }

    /// How a column of `column_type`, as in `t.string`, stores the values.
    fn of_column(column_type: &str) -> Option<Self> {
        match column_type {
            "string" | "text" | "citext" => Some(Self::String),
            "integer" | "bigint" | "smallint" => Some(Self::Integer),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumOptions {
    pub name: String,
    /// Value names, separated by spaces or commas.
    pub values: String,
    pub storage: Storage,
    pub default: String,
    pub prefix: bool,
    /// Used instead of the attribute name when `prefix` is on.
    pub prefix_name: String,
    pub suffix: bool,
    /// Used instead of the attribute name when `suffix` is on.
    pub suffix_name: String,
    pub scopes: bool,
    pub instance_methods: bool,
    pub validate: bool,
    pub allow_nil: bool,
}

impl Default for EnumOptions {
    fn default() -> Self {
        Self {
            name: String::new(),
            values: String::new(),
            storage: Storage::default(),
            default: String::new(),
            prefix: false,
            prefix_name: String::new(),
            suffix: false,
            suffix_name: String::new(),
            scopes: true,
            instance_methods: true,
            validate: false,
            allow_nil: false,
        }
    }
}

/// A name Rails can turn into the `draft?` and `draft!` methods.
fn is_plain_identifier(text: &str) -> bool {
    is_identifier(text) && !text.ends_with(['?', '!'])
}

/// `true` for the attribute name, or the custom name as a symbol.
pub(crate) fn affix(name: &str) -> Result<String, &'static str> {
    let name = name.trim().trim_start_matches(':');
    if name.is_empty() {
        Ok("true".to_string())
    } else if is_plain_identifier(name) {
        Ok(format!(":{name}"))
    } else {
        Err("A prefix or suffix must be a Ruby identifier.")
    }
}

impl EnumOptions {
    /// The Ruby code for this enum, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let name = self.name.trim().trim_start_matches(':');
        if name.is_empty() {
            return Err("Enter the name of the attribute.");
        }
        if !is_plain_identifier(name) {
            return Err("The attribute name must be a Ruby identifier.");
        }
        let values = words(&self.values);
        if values.is_empty() {
            return Err("Enter the values.");
        }
        if !values.iter().all(|value| is_plain_identifier(value)) {
            return Err("Each value must be a Ruby identifier.");
        }
        if values
            .iter()
            .enumerate()
            .any(|(index, value)| values[..index].contains(value))
        {
            return Err("Each value can only be listed once.");
        }
        let mapping = values
            .iter()
            .enumerate()
            .map(|(index, value)| match self.storage {
                Storage::Integer => format!("{value}: {index}"),
                Storage::String => format!("{value}: {}", ruby_string(value)),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut code = format!("enum :{name}, {{ {mapping} }}");
        let mut option = |key: &str, value: String| {
            code.push_str(&format!(", {key}: {value}"));
        };
        let default = self.default.trim().trim_start_matches(':');
        if !default.is_empty() {
            if !values.contains(&default) {
                return Err("The default must be one of the values.");
            }
            option("default", format!(":{default}"));
        }
        if self.prefix {
            option("prefix", affix(&self.prefix_name)?);
        }
        if self.suffix {
            option("suffix", affix(&self.suffix_name)?);
        }
        if !self.scopes {
            option("scopes", "false".to_string());
        }
        if !self.instance_methods {
            option("instance_methods", "false".to_string());
        }
        if self.validate {
            if self.allow_nil {
                option("validate", "{ allow_nil: true }".to_string());
            } else {
                option("validate", "true".to_string());
            }
        }
        Ok(code)
    }
}

pub(crate) struct EnumDialog {
    editor: WeakEntity<Editor>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    values_input: Entity<InputField>,
    /// One of the values entered, or empty for none.
    default: String,
    prefix_input: Entity<InputField>,
    suffix_input: Entity<InputField>,
    storage: Storage,
    prefix: bool,
    suffix: bool,
    scopes: bool,
    instance_methods: bool,
    validate: bool,
    allow_nil: bool,
    error: Option<SharedString>,
}

impl EnumDialog {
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
        let defaults = EnumOptions::default();
        Self {
            facts: ProjectFacts::default(),
            _load_facts: ProjectFacts::load_into(&editor, cx, |this: &mut Self, facts| {
                this.facts = facts
            }),
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            name_input: cx.new(|cx| InputField::new(window, cx, "status").tab_index(0)),
            values_input: cx
                .new(|cx| InputField::new(window, cx, "draft published archived").tab_index(0)),
            default: defaults.default,
            prefix_input: cx.new(|cx| InputField::new(window, cx, "status").tab_index(0)),
            suffix_input: cx.new(|cx| InputField::new(window, cx, "status").tab_index(0)),
            storage: defaults.storage,
            prefix: defaults.prefix,
            suffix: defaults.suffix,
            scopes: defaults.scopes,
            instance_methods: defaults.instance_methods,
            validate: defaults.validate,
            allow_nil: defaults.allow_nil,
            error: None,
        }
    }

    /// How the column stores the values: what its type says when the schema
    /// has it, or what was picked.
    fn storage(&self, cx: &App) -> (Storage, Option<String>) {
        let name = self.name_input.read(cx).text(cx);
        match self.facts.column_type(name.trim()) {
            Some(column_type) => match Storage::of_column(column_type) {
                Some(storage) => (storage, Some(column_type.to_string())),
                None => (self.storage, None),
            },
            None => (self.storage, None),
        }
    }

    fn options(&self, cx: &App) -> EnumOptions {
        EnumOptions {
            name: self.name_input.read(cx).text(cx),
            values: self.values_input.read(cx).text(cx),
            storage: self.storage(cx).0,
            default: self.default.clone(),
            prefix: self.prefix,
            prefix_name: self.prefix_input.read(cx).text(cx),
            suffix: self.suffix,
            suffix_name: self.suffix_input.read(cx).text(cx),
            scopes: self.scopes,
            instance_methods: self.instance_methods,
            validate: self.validate,
            allow_nil: self.allow_nil,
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
        self.editor
            .update(cx, |editor, cx| {
                crate::options_dialog::insert_declaration(editor, &code, window, cx);
                window.focus(&editor.focus_handle(cx), cx);
            })
            .log_err();
    }

    fn render_enum_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let storage_entries = Storage::ALL
            .into_iter()
            .map(|storage| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: storage.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.storage = storage;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let values = words(&self.values_input.read(cx).text(cx))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let default_entries = std::iter::once(String::new())
            .chain(values)
            .map(|value| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: if value.is_empty() {
                        "None".into()
                    } else {
                        value.clone().into()
                    },
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.default = value.clone();
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let (storage, column_type) = self.storage(cx);
        let storage_row = match column_type {
            Some(column_type) => settings_layout::row(
                "Stored as",
                Some(
                    format!(
                        "Follows the {column_type} column. {}",
                        storage.description()
                    )
                    .into(),
                ),
                Label::new(storage.label()).color(Color::Muted),
            ),
            None => settings_layout::row(
                "Stored as",
                Some(storage.description().into()),
                settings_layout::dropdown(
                    "enum-storage",
                    storage.label(),
                    storage_entries,
                    window,
                    cx,
                ),
            ),
        };
        let rows = vec![
            settings_layout::row(
                "Attribute",
                Some("The column that holds the value.".into()),
                combo_box(
                    "enum-attribute",
                    &self.name_input,
                    self.facts.items(Source::Columns),
                    false,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Values",
                Some("The names of the values, in order.".into()),
                settings_layout::text_input(&self.values_input),
            ),
            storage_row,
            settings_layout::row(
                "Default",
                Some("The value new records start with.".into()),
                settings_layout::dropdown(
                    "enum-default",
                    if self.default.is_empty() {
                        "None"
                    } else {
                        self.default.as_str()
                    },
                    default_entries,
                    window,
                    cx,
                ),
            ),
        ];
        settings_layout::group("Enum", rows, cx)
    }

    fn render_options_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![settings_layout::row(
            "Prefix",
            Some("Start the generated method names with a prefix, as in status_draft?.".into()),
            settings_layout::switch("prefix", self.prefix, cx.weak_entity(), |this, value| {
                this.prefix = value
            }),
        )];
        if self.prefix {
            rows.push(settings_layout::row(
                "Prefix name",
                Some("Leave empty to use the attribute name.".into()),
                settings_layout::text_input(&self.prefix_input),
            ));
        }
        rows.push(settings_layout::row(
            "Suffix",
            Some("End the generated method names with a suffix, as in draft_status?.".into()),
            settings_layout::switch("suffix", self.suffix, cx.weak_entity(), |this, value| {
                this.suffix = value
            }),
        ));
        if self.suffix {
            rows.push(settings_layout::row(
                "Suffix name",
                Some("Leave empty to use the attribute name.".into()),
                settings_layout::text_input(&self.suffix_input),
            ));
        }
        rows.push(settings_layout::row(
            "Scopes",
            Some("Add a scope for each value, such as Post.draft and Post.not_draft.".into()),
            settings_layout::switch("scopes", self.scopes, cx.weak_entity(), |this, value| {
                this.scopes = value
            }),
        ));
        rows.push(settings_layout::row(
            "Instance methods",
            Some("Add draft? and draft! for each value.".into()),
            settings_layout::switch(
                "instance-methods",
                self.instance_methods,
                cx.weak_entity(),
                |this, value| this.instance_methods = value,
            ),
        ));
        rows.push(settings_layout::row(
            "Validate",
            Some("Make an unknown value a validation error instead of raising.".into()),
            settings_layout::switch(
                "validate",
                self.validate,
                cx.weak_entity(),
                |this, value| this.validate = value,
            ),
        ));
        if self.validate {
            rows.push(settings_layout::row(
                "Allow nil",
                Some("Let the validation pass when the value is nil.".into()),
                settings_layout::switch(
                    "allow-nil",
                    self.allow_nil,
                    cx.weak_entity(),
                    |this, value| this.allow_nil = value,
                ),
            ));
        }
        settings_layout::group("Options", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for EnumDialog {}

impl ModalView for EnumDialog {}

impl Focusable for EnumDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for EnumDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let mut items = self.render_enum_section(window, cx);
        items.extend(self.render_options_section(cx));
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsEnumDialog")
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
                Modal::new("rails-enum", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Enum")
                            .description("Adds an Active Record enum at the cursor.")
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(error.map(|error| {
                                Label::new(error).size(LabelSize::Small).color(Color::Error)
                            }))
                            .end_slot(
                                h_flex()
                                    .gap_1()
                                    .child(settings_layout::documentation_button(
                                        settings_layout::api_documentation_url(
                                            "classes/ActiveRecord/Enum.html",
                                        ),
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

    fn status(values: &str) -> EnumOptions {
        EnumOptions {
            name: "status".to_string(),
            values: values.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_values() {
        assert_eq!(
            status("draft, published archived").code(),
            Ok("enum :status, { draft: 0, published: 1, archived: 2 }".to_string())
        );
        assert_eq!(
            EnumOptions {
                storage: Storage::String,
                ..status("draft published")
            }
            .code(),
            Ok("enum :status, { draft: \"draft\", published: \"published\" }".to_string())
        );
    }

    #[test]
    fn test_options() {
        assert_eq!(
            EnumOptions {
                default: "draft".to_string(),
                prefix: true,
                suffix: true,
                suffix_name: "state".to_string(),
                scopes: false,
                instance_methods: false,
                validate: true,
                allow_nil: true,
                ..status("draft published")
            }
            .code(),
            Ok(
                "enum :status, { draft: 0, published: 1 }, default: :draft, prefix: true, \
                suffix: :state, scopes: false, instance_methods: false, \
                validate: { allow_nil: true }"
                    .to_string()
            )
        );
        assert_eq!(
            EnumOptions {
                validate: true,
                allow_nil: true,
                prefix_name: "ignored".to_string(),
                ..status("draft")
            }
            .code(),
            Ok("enum :status, { draft: 0 }, validate: { allow_nil: true }".to_string())
        );
    }

    #[test]
    fn test_storage_of_column() {
        assert_eq!(Storage::of_column("string"), Some(Storage::String));
        assert_eq!(Storage::of_column("bigint"), Some(Storage::Integer));
        assert_eq!(Storage::of_column("jsonb"), None);
    }

    #[test]
    fn test_errors() {
        assert_eq!(status("draft").code().map(|_| ()), Ok(()));
        assert_eq!(
            EnumOptions {
                name: " ".to_string(),
                ..status("draft")
            }
            .code(),
            Err("Enter the name of the attribute.")
        );
        assert_eq!(status("").code(), Err("Enter the values."));
        assert_eq!(
            status("draft published?").code(),
            Err("Each value must be a Ruby identifier.")
        );
        assert_eq!(
            status("draft draft").code(),
            Err("Each value can only be listed once.")
        );
        assert_eq!(
            EnumOptions {
                default: "archived".to_string(),
                ..status("draft published")
            }
            .code(),
            Err("The default must be one of the values.")
        );
        assert_eq!(
            EnumOptions {
                prefix: true,
                prefix_name: "Bad Name".to_string(),
                ..status("draft")
            }
            .code(),
            Err("A prefix or suffix must be a Ruby identifier.")
        );
    }
}
