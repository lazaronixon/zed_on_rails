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
    combo_box::{combo_box, select_box},
    project_facts::{ProjectFacts, Source},
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValidationKind {
    #[default]
    Presence,
    Absence,
    Uniqueness,
    Length,
    Numericality,
    Format,
    Inclusion,
    Exclusion,
    Comparison,
    Acceptance,
    Confirmation,
    Associated,
    CustomMethod,
}

impl ValidationKind {
    const ALL: [Self; 13] = [
        Self::Presence,
        Self::Absence,
        Self::Uniqueness,
        Self::Length,
        Self::Numericality,
        Self::Format,
        Self::Inclusion,
        Self::Exclusion,
        Self::Comparison,
        Self::Acceptance,
        Self::Confirmation,
        Self::Associated,
        Self::CustomMethod,
    ];

    /// Uniqueness and associated records are checked through Active Record.
    fn is_active_model(self) -> bool {
        !matches!(self, Self::Uniqueness | Self::Associated)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Presence => "Presence",
            Self::Absence => "Absence",
            Self::Uniqueness => "Uniqueness",
            Self::Length => "Length",
            Self::Numericality => "Numericality",
            Self::Format => "Format",
            Self::Inclusion => "Inclusion",
            Self::Exclusion => "Exclusion",
            Self::Comparison => "Comparison",
            Self::Acceptance => "Acceptance",
            Self::Confirmation => "Confirmation",
            Self::Associated => "Associated records",
            Self::CustomMethod => "Custom method",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Presence => "The attributes must not be blank.",
            Self::Absence => "The attributes must be blank.",
            Self::Uniqueness => "No other record may have the same value.",
            Self::Length => "The value's length must be within limits.",
            Self::Numericality => "The value must be a number within limits.",
            Self::Format => "The value must match a regular expression.",
            Self::Inclusion => "The value must be one of a list.",
            Self::Exclusion => "The value must not be one of a list.",
            Self::Comparison => "The value must compare to another one.",
            Self::Acceptance => "A checkbox, such as terms of service, must be ticked.",
            Self::Confirmation => "The value must match its _confirmation field.",
            Self::Associated => "The associated records must be valid too.",
            Self::CustomMethod => "A method of your own that adds errors.",
        }
    }

    /// The Rails API page that documents this validation and its options.
    fn documentation_page(self) -> &'static str {
        match self {
            Self::Presence => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_presence_of"
            }
            Self::Absence => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_absence_of"
            }
            Self::Uniqueness => {
                "classes/ActiveRecord/Validations/ClassMethods.html#method-i-validates_uniqueness_of"
            }
            Self::Length => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_length_of"
            }
            Self::Numericality => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_numericality_of"
            }
            Self::Format => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_format_of"
            }
            Self::Inclusion => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_inclusion_of"
            }
            Self::Exclusion => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_exclusion_of"
            }
            Self::Comparison => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_comparison_of"
            }
            Self::Acceptance => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_acceptance_of"
            }
            Self::Confirmation => {
                "classes/ActiveModel/Validations/HelperMethods.html#method-i-validates_confirmation_of"
            }
            Self::Associated => {
                "classes/ActiveRecord/Validations/ClassMethods.html#method-i-validates_associated"
            }
            Self::CustomMethod => {
                "classes/ActiveModel/Validations/ClassMethods.html#method-i-validate"
            }
        }
    }

    /// The key the validator takes in `validates`, such as `presence`.
    fn key(self) -> Option<&'static str> {
        match self {
            Self::Presence => Some("presence"),
            Self::Absence => Some("absence"),
            Self::Uniqueness => Some("uniqueness"),
            Self::Length => Some("length"),
            Self::Numericality => Some("numericality"),
            Self::Format => Some("format"),
            Self::Inclusion => Some("inclusion"),
            Self::Exclusion => Some("exclusion"),
            Self::Comparison => Some("comparison"),
            Self::Acceptance => Some("acceptance"),
            Self::Confirmation => Some("confirmation"),
            Self::Associated | Self::CustomMethod => None,
        }
    }
}

/// The comparisons `numericality` and `comparison` both take, as their key and label.
const COMPARISONS: [(&str, &str); 6] = [
    ("greater_than", "Greater than"),
    ("greater_than_or_equal_to", "Greater than or equal to"),
    ("equal_to", "Equal to"),
    ("other_than", "Other than"),
    ("less_than", "Less than"),
    ("less_than_or_equal_to", "Less than or equal to"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunOn {
    #[default]
    Always,
    Create,
    Update,
}

impl RunOn {
    const ALL: [Self; 3] = [Self::Always, Self::Create, Self::Update];

    fn label(self) -> &'static str {
        match self {
            Self::Always => "Always",
            Self::Create => "On create",
            Self::Update => "On update",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationOptions {
    pub kind: ValidationKind,
    /// Attribute names, separated by spaces or commas.
    pub attributes: String,
    /// The attributes that scope a uniqueness check.
    pub scope: String,
    /// A query, such as `where(active: true)`, that limits a uniqueness check.
    pub conditions: String,
    /// Used by uniqueness and confirmation.
    pub case_sensitive: bool,
    pub minimum: String,
    pub maximum: String,
    pub exact_length: String,
    pub only_integer: bool,
    pub only_numeric: bool,
    pub odd: bool,
    pub even: bool,
    /// The values for [`COMPARISONS`], in the same order. Each is a number,
    /// an attribute name or a Ruby expression.
    pub comparisons: [String; 6],
    /// A regular expression or a constant holding one.
    pub pattern: String,
    /// Writes `without:`, so the value must not match the pattern.
    pub must_not_match: bool,
    pub multiline: bool,
    /// The allowed or forbidden values, separated by spaces or commas.
    pub values: String,
    /// The values acceptance treats as ticked, separated by spaces or commas.
    pub accepted_values: String,
    pub method_name: String,
    pub message: String,
    pub allow_nil: bool,
    pub allow_blank: bool,
    pub strict: bool,
    pub run_on: RunOn,
    /// A method name.
    pub if_condition: String,
    /// A method name.
    pub unless_condition: String,
}

impl Default for ValidationOptions {
    fn default() -> Self {
        Self {
            kind: ValidationKind::default(),
            attributes: String::new(),
            scope: String::new(),
            conditions: String::new(),
            case_sensitive: true,
            minimum: String::new(),
            maximum: String::new(),
            exact_length: String::new(),
            only_integer: false,
            only_numeric: false,
            odd: false,
            even: false,
            comparisons: Default::default(),
            pattern: String::new(),
            must_not_match: false,
            multiline: false,
            values: String::new(),
            accepted_values: String::new(),
            method_name: String::new(),
            message: String::new(),
            allow_nil: false,
            allow_blank: false,
            strict: false,
            run_on: RunOn::default(),
            if_condition: String::new(),
            unless_condition: String::new(),
        }
    }
}

pub(crate) fn words(text: &str) -> Vec<&str> {
    text.split(|character: char| character.is_whitespace() || character == ',')
        .map(|word| word.trim_start_matches(':'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// The `if:` or `unless:` option naming the method `condition`, or `None`
/// when it's empty.
pub(crate) fn condition_option(key: &str, condition: &str) -> Result<Option<String>, &'static str> {
    method_option(key, condition, "If and Unless take a method name.")
}

/// The `key: :method` option for the method named `text`, or `None` when
/// it's empty; `error` when it isn't a method name.
pub(crate) fn method_option(
    key: &str,
    text: &str,
    error: &'static str,
) -> Result<Option<String>, &'static str> {
    let name = text.trim().trim_start_matches(':');
    if name.is_empty() {
        return Ok(None);
    }
    if !is_identifier(name) {
        return Err(error);
    }
    Ok(Some(format!("{key}: :{name}")))
}

pub(crate) fn is_identifier(text: &str) -> bool {
    let name = text.strip_suffix(['?', '!']).unwrap_or(text);
    name.chars()
        .next()
        .is_some_and(|character| character.is_ascii_lowercase() || character == '_')
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn symbols(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!(":{name}"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn ruby_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

impl ValidationOptions {
    /// The Ruby code for this validation, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let attributes = words(&self.attributes);
        let message = self.message.trim();

        let mut common = Vec::new();
        if self.kind != ValidationKind::CustomMethod {
            if self.allow_nil {
                common.push("allow_nil: true".to_string());
            }
            if self.allow_blank {
                common.push("allow_blank: true".to_string());
            }
        }
        match self.run_on {
            RunOn::Always => {}
            RunOn::Create => common.push("on: :create".to_string()),
            RunOn::Update => common.push("on: :update".to_string()),
        }
        common.extend(condition_option("if", &self.if_condition)?);
        common.extend(condition_option("unless", &self.unless_condition)?);
        if self.strict && self.kind != ValidationKind::CustomMethod {
            common.push("strict: true".to_string());
        }

        if self.kind == ValidationKind::CustomMethod {
            let method_name = self.method_name.trim();
            if method_name.is_empty() {
                return Err("Enter the name of the method.");
            }
            if !is_identifier(method_name) {
                return Err("The method name must be a Ruby identifier.");
            }
            let attribute = attributes.first().copied().unwrap_or("base");
            let message = if message.is_empty() {
                "is invalid"
            } else {
                message
            };
            let mut declaration = format!("validate :{method_name}");
            for option in &common {
                declaration.push_str(", ");
                declaration.push_str(option);
            }
            return Ok(format!(
                "{declaration}\n\ndef {method_name}\n  errors.add(:{attribute}, {})\nend",
                ruby_string(message)
            ));
        }

        if attributes.is_empty() {
            return Err("Enter at least one attribute.");
        }

        if self.kind == ValidationKind::Associated {
            let mut parts = vec![symbols(&attributes)];
            if !message.is_empty() {
                parts.push(format!("message: {}", ruby_string(message)));
            }
            parts.extend(common);
            return Ok(format!("validates_associated {}", parts.join(", ")));
        }

        let mut settings: Vec<String> = Vec::new();
        match self.kind {
            ValidationKind::Uniqueness => {
                let scope = words(&self.scope);
                match scope.as_slice() {
                    [] => {}
                    [single] => settings.push(format!("scope: :{single}")),
                    several => settings.push(format!("scope: [ {} ]", symbols(several))),
                }
                let conditions = self.conditions.trim();
                if !conditions.is_empty() {
                    settings.push(format!("conditions: -> {{ {conditions} }}"));
                }
                if !self.case_sensitive {
                    settings.push("case_sensitive: false".to_string());
                }
            }
            ValidationKind::Confirmation => {
                if !self.case_sensitive {
                    settings.push("case_sensitive: false".to_string());
                }
            }
            ValidationKind::Length => {
                let minimum = self.minimum.trim();
                let maximum = self.maximum.trim();
                let exact_length = self.exact_length.trim();
                if !exact_length.is_empty() {
                    if !minimum.is_empty() || !maximum.is_empty() {
                        return Err("Enter an exact length, or a minimum and maximum, not both.");
                    }
                    settings.push(format!("is: {exact_length}"));
                } else {
                    match (minimum.is_empty(), maximum.is_empty()) {
                        (true, true) => {
                            return Err("Enter a minimum, a maximum or an exact length.");
                        }
                        (false, false) => settings.push(format!("in: {minimum}..{maximum}")),
                        (false, true) => settings.push(format!("minimum: {minimum}")),
                        (true, false) => settings.push(format!("maximum: {maximum}")),
                    }
                }
            }
            ValidationKind::Numericality => {
                if self.only_integer {
                    settings.push("only_integer: true".to_string());
                }
                if self.only_numeric {
                    settings.push("only_numeric: true".to_string());
                }
                settings.extend(self.comparison_settings());
                if self.odd && self.even {
                    return Err("A number can't be both odd and even.");
                }
                if self.odd {
                    settings.push("odd: true".to_string());
                }
                if self.even {
                    settings.push("even: true".to_string());
                }
            }
            ValidationKind::Comparison => {
                let comparisons = self.comparison_settings();
                if comparisons.is_empty() {
                    return Err("Enter at least one value to compare with.");
                }
                settings.extend(comparisons);
            }
            ValidationKind::Format => {
                let pattern = self.pattern.trim();
                if pattern.is_empty() {
                    return Err("Enter the pattern.");
                }
                let key = if self.must_not_match {
                    "without"
                } else {
                    "with"
                };
                settings.push(format!("{key}: {pattern}"));
                if self.multiline {
                    settings.push("multiline: true".to_string());
                }
            }
            ValidationKind::Inclusion | ValidationKind::Exclusion => {
                let values = words(&self.values);
                if values.is_empty() {
                    return Err("Enter at least one value.");
                }
                settings.push(format!("in: %w[{}]", values.join(" ")));
            }
            ValidationKind::Acceptance => {
                let accepted_values = words(&self.accepted_values);
                if !accepted_values.is_empty() {
                    settings.push(format!("accept: %w[{}]", accepted_values.join(" ")));
                }
            }
            ValidationKind::Presence
            | ValidationKind::Absence
            | ValidationKind::Associated
            | ValidationKind::CustomMethod => {}
        }
        // `message` belongs inside the validator's own options: `validates`
        // would read a top-level `message:` as a validator named Message.
        if !message.is_empty() {
            settings.push(format!("message: {}", ruby_string(message)));
        }

        let Some(key) = self.kind.key() else {
            return Err("This validation has no key.");
        };
        let validator = if settings.is_empty() {
            format!("{key}: true")
        } else {
            format!("{key}: {{ {} }}", settings.join(", "))
        };
        let mut parts = vec![symbols(&attributes), validator];
        parts.extend(common);
        Ok(format!("validates {}", parts.join(", ")))
    }

    /// The filled-in comparisons, with attribute names written as symbols.
    fn comparison_settings(&self) -> Vec<String> {
        COMPARISONS
            .iter()
            .zip(&self.comparisons)
            .filter_map(|((key, _), value)| {
                let value = value.trim();
                if value.is_empty() {
                    return None;
                }
                let name = value.trim_start_matches(':');
                let value = if is_identifier(name) {
                    format!(":{name}")
                } else {
                    value.to_string()
                };
                Some(format!("{key}: {value}"))
            })
            .collect()
    }
}

pub(crate) struct ValidationDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    /// Leaves out the validations that need Active Record.
    active_model: bool,
    kind: ValidationKind,
    attributes_input: Entity<InputField>,
    scope_input: Entity<InputField>,
    conditions_input: Entity<InputField>,
    minimum_input: Entity<InputField>,
    maximum_input: Entity<InputField>,
    exact_length_input: Entity<InputField>,
    comparison_inputs: [Entity<InputField>; 6],
    pattern_input: Entity<InputField>,
    values_input: Entity<InputField>,
    accepted_values_input: Entity<InputField>,
    method_name_input: Entity<InputField>,
    message_input: Entity<InputField>,
    if_input: Entity<InputField>,
    unless_input: Entity<InputField>,
    case_sensitive: bool,
    only_integer: bool,
    only_numeric: bool,
    odd: bool,
    even: bool,
    must_not_match: bool,
    multiline: bool,
    allow_nil: bool,
    allow_blank: bool,
    strict: bool,
    run_on: RunOn,
    error: Option<SharedString>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
}

impl ValidationDialog {
    /// Opens the dialog for an Active Record validation in the active editor,
    /// or reports that there is none.
    pub(crate) fn toggle(
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        Self::open(false, workspace, window, cx);
    }

    /// Opens the dialog for an Active Model validation in the active editor,
    /// or reports that there is none.
    pub(crate) fn toggle_active_model(
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        Self::open(true, workspace, window, cx);
    }

    fn open(
        active_model: bool,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(editor) = workspace.active_item_as::<Editor>(cx) else {
            workspace.show_error("Open a file to insert code into.".to_string(), cx);
            return;
        };
        let editor = editor.downgrade();
        workspace.toggle_modal(window, cx, |window, cx| {
            Self::new(editor, active_model, window, cx)
        });
    }

    fn new(
        editor: WeakEntity<Editor>,
        active_model: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let defaults = ValidationOptions::default();
        let input = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputField::new(window, cx, placeholder).tab_index(0))
        };
        let attributes_input = input("email", window, cx);
        let scope_input = input("account_id", window, cx);
        let conditions_input = input("where active: true", window, cx);
        let minimum_input = input("2", window, cx);
        let maximum_input = input("255", window, cx);
        let exact_length_input = input("6", window, cx);
        let comparison_inputs = [
            input("0", window, cx),
            input("start_date", window, cx),
            input("42", window, cx),
            input("0", window, cx),
            input("100", window, cx),
            input("Date.current", window, cx),
        ];
        let pattern_input = input("URI::MailTo::EMAIL_REGEXP", window, cx);
        let values_input = input("draft published archived", window, cx);
        let accepted_values_input = input("1 yes", window, cx);
        let method_name_input = input("check_something", window, cx);
        let message_input = input("can't be blank", window, cx);
        let if_input = input("published?", window, cx);
        let unless_input = input("admin?", window, cx);
        let load_facts =
            ProjectFacts::load_into(&editor, cx, |this: &mut Self, facts| this.facts = facts);
        Self {
            facts: ProjectFacts::default(),
            _load_facts: load_facts,
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            active_model,
            kind: defaults.kind,
            attributes_input,
            scope_input,
            conditions_input,
            minimum_input,
            maximum_input,
            exact_length_input,
            comparison_inputs,
            pattern_input,
            values_input,
            accepted_values_input,
            method_name_input,
            message_input,
            if_input,
            unless_input,
            case_sensitive: defaults.case_sensitive,
            only_integer: defaults.only_integer,
            only_numeric: defaults.only_numeric,
            odd: defaults.odd,
            even: defaults.even,
            must_not_match: defaults.must_not_match,
            multiline: defaults.multiline,
            allow_nil: defaults.allow_nil,
            allow_blank: defaults.allow_blank,
            strict: defaults.strict,
            run_on: defaults.run_on,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> ValidationOptions {
        let text = |input: &Entity<InputField>| input.read(cx).text(cx);
        ValidationOptions {
            kind: self.kind,
            attributes: text(&self.attributes_input),
            scope: text(&self.scope_input),
            conditions: text(&self.conditions_input),
            case_sensitive: self.case_sensitive,
            minimum: text(&self.minimum_input),
            maximum: text(&self.maximum_input),
            exact_length: text(&self.exact_length_input),
            only_integer: self.only_integer,
            only_numeric: self.only_numeric,
            odd: self.odd,
            even: self.even,
            comparisons: self.comparison_inputs.each_ref().map(text),
            pattern: text(&self.pattern_input),
            must_not_match: self.must_not_match,
            multiline: self.multiline,
            values: text(&self.values_input),
            accepted_values: text(&self.accepted_values_input),
            method_name: text(&self.method_name_input),
            message: text(&self.message_input),
            allow_nil: self.allow_nil,
            allow_blank: self.allow_blank,
            strict: self.strict,
            run_on: self.run_on,
            if_condition: text(&self.if_input),
            unless_condition: text(&self.unless_input),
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

    fn render_validation_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let kind_entries = ValidationKind::ALL
            .into_iter()
            .filter(|kind| !self.active_model || kind.is_active_model())
            .map(|kind| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: kind.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.kind = kind;
                            this.error = None;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![settings_layout::row(
            "Type",
            Some(self.kind.description().into()),
            settings_layout::dropdown(
                "validation-kind",
                self.kind.label(),
                kind_entries,
                window,
                cx,
            ),
        )];

        if self.kind == ValidationKind::CustomMethod {
            rows.push(settings_layout::row(
                "Method name",
                Some("Rails calls it on every validation.".into()),
                settings_layout::text_input(&self.method_name_input),
            ));
            rows.push(settings_layout::row(
                "Attribute",
                Some(if self.active_model {
                    "The attribute the error is added to. Leave empty for the whole object.".into()
                } else {
                    "The attribute the error is added to. Leave empty for the whole record.".into()
                }),
                combo_box(
                    "validation-attribute",
                    &self.attributes_input,
                    self.facts.items(Source::Attributes),
                    false,
                    window,
                    cx,
                ),
            ));
        } else {
            rows.push(settings_layout::row(
                "Attributes",
                Some("One or more, separated by spaces.".into()),
                combo_box(
                    "validation-attributes",
                    &self.attributes_input,
                    self.facts.items(Source::Attributes),
                    true,
                    window,
                    cx,
                ),
            ));
        }

        match self.kind {
            ValidationKind::Uniqueness => {
                rows.push(settings_layout::row(
                    "Scope",
                    Some("Only compare with records that share these attributes.".into()),
                    select_box(
                        "validation-scope",
                        &self.scope_input,
                        self.facts.items(Source::Columns),
                        true,
                        window,
                        cx,
                    ),
                ));
                rows.push(settings_layout::row(
                    "Conditions",
                    Some("A query that limits which records are compared.".into()),
                    settings_layout::text_input(&self.conditions_input),
                ));
                rows.push(self.case_sensitive_row(cx));
            }
            ValidationKind::Confirmation => rows.push(self.case_sensitive_row(cx)),
            ValidationKind::Length => {
                rows.push(settings_layout::row(
                    "Minimum",
                    Some("The fewest characters allowed.".into()),
                    settings_layout::text_input(&self.minimum_input),
                ));
                rows.push(settings_layout::row(
                    "Maximum",
                    Some("The most characters allowed.".into()),
                    settings_layout::text_input(&self.maximum_input),
                ));
                rows.push(settings_layout::row(
                    "Exact length",
                    Some("Instead of a minimum and maximum.".into()),
                    settings_layout::text_input(&self.exact_length_input),
                ));
            }
            ValidationKind::Numericality => {
                rows.push(settings_layout::row(
                    "Integers only",
                    Some("Reject decimals.".into()),
                    settings_layout::switch(
                        "only-integer",
                        self.only_integer,
                        cx.weak_entity(),
                        |this, value| this.only_integer = value,
                    ),
                ));
                rows.push(settings_layout::row(
                    "Numbers only",
                    Some(
                        "Reject strings, even ones that look like numbers. Rails 7.1 and later."
                            .into(),
                    ),
                    settings_layout::switch(
                        "only-numeric",
                        self.only_numeric,
                        cx.weak_entity(),
                        |this, value| this.only_numeric = value,
                    ),
                ));
                rows.extend(self.comparison_rows("A number, or another attribute."));
                rows.push(settings_layout::row(
                    "Odd",
                    None,
                    settings_layout::switch("odd", self.odd, cx.weak_entity(), |this, value| {
                        this.odd = value
                    }),
                ));
                rows.push(settings_layout::row(
                    "Even",
                    None,
                    settings_layout::switch("even", self.even, cx.weak_entity(), |this, value| {
                        this.even = value
                    }),
                ));
            }
            ValidationKind::Comparison => {
                rows.extend(
                    self.comparison_rows(
                        "Another attribute, or a Ruby value such as Date.current.",
                    ),
                );
            }
            ValidationKind::Format => {
                rows.push(settings_layout::row(
                    "Pattern",
                    Some("A regular expression, such as /\\A[a-z]+\\z/, or a constant.".into()),
                    settings_layout::text_input(&self.pattern_input),
                ));
                rows.push(settings_layout::row(
                    "Must not match",
                    Some("Reject values that match the pattern instead.".into()),
                    settings_layout::switch(
                        "must-not-match",
                        self.must_not_match,
                        cx.weak_entity(),
                        |this, value| this.must_not_match = value,
                    ),
                ));
                rows.push(settings_layout::row(
                    "Multiline",
                    Some("Allow ^ and $ in the pattern, which match at each line.".into()),
                    settings_layout::switch(
                        "multiline",
                        self.multiline,
                        cx.weak_entity(),
                        |this, value| this.multiline = value,
                    ),
                ));
            }
            ValidationKind::Inclusion | ValidationKind::Exclusion => {
                rows.push(settings_layout::row(
                    "Values",
                    Some("Separated by spaces.".into()),
                    settings_layout::text_input(&self.values_input),
                ))
            }
            ValidationKind::Acceptance => rows.push(settings_layout::row(
                "Accepted values",
                Some("Separated by spaces. Leave empty for Rails' default, \"1\" or true.".into()),
                settings_layout::text_input(&self.accepted_values_input),
            )),
            ValidationKind::Presence
            | ValidationKind::Absence
            | ValidationKind::Associated
            | ValidationKind::CustomMethod => {}
        }
        settings_layout::group("Validation", rows, cx)
    }

    fn case_sensitive_row(&self, cx: &mut Context<Self>) -> AnyElement {
        settings_layout::row(
            "Case sensitive",
            Some("Treat \"Ann\" and \"ann\" as different values.".into()),
            settings_layout::switch(
                "case-sensitive",
                self.case_sensitive,
                cx.weak_entity(),
                |this, value| this.case_sensitive = value,
            ),
        )
    }

    fn comparison_rows(&self, description: &'static str) -> Vec<AnyElement> {
        COMPARISONS
            .iter()
            .zip(&self.comparison_inputs)
            .map(|((_, label), input)| {
                settings_layout::row(
                    *label,
                    Some(description.into()),
                    settings_layout::text_input(input),
                )
            })
            .collect()
    }

    fn render_options_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let run_on_entries = RunOn::ALL
            .into_iter()
            .map(|run_on| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: run_on.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.run_on = run_on;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![settings_layout::row(
            "Message",
            Some("Leave empty for Rails' default message.".into()),
            settings_layout::text_input(&self.message_input),
        )];
        if self.kind != ValidationKind::CustomMethod {
            rows.push(settings_layout::row(
                "Allow nil",
                Some("Skip the check when the value is nil.".into()),
                settings_layout::switch(
                    "allow-nil",
                    self.allow_nil,
                    cx.weak_entity(),
                    |this, value| this.allow_nil = value,
                ),
            ));
            rows.push(settings_layout::row(
                "Allow blank",
                Some("Skip the check when the value is blank.".into()),
                settings_layout::switch(
                    "allow-blank",
                    self.allow_blank,
                    cx.weak_entity(),
                    |this, value| this.allow_blank = value,
                ),
            ));
        }
        rows.push(settings_layout::row(
            "Run",
            Some("When the check runs.".into()),
            settings_layout::dropdown("run-on", self.run_on.label(), run_on_entries, window, cx),
        ));
        rows.push(settings_layout::row(
            "If",
            Some("A method. The check only runs when it returns true.".into()),
            settings_layout::text_input(&self.if_input),
        ));
        rows.push(settings_layout::row(
            "Unless",
            Some("A method. The check is skipped when it returns true.".into()),
            settings_layout::text_input(&self.unless_input),
        ));
        if self.kind != ValidationKind::CustomMethod {
            rows.push(settings_layout::row(
                "Strict",
                Some(
                    "Raise ActiveModel::StrictValidationFailed instead of adding an error.".into(),
                ),
                settings_layout::switch("strict", self.strict, cx.weak_entity(), |this, value| {
                    this.strict = value
                }),
            ));
        }
        settings_layout::group("Options", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for ValidationDialog {}

impl ModalView for ValidationDialog {}

impl Focusable for ValidationDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.attributes_input.read(cx).focus_handle(cx)
    }
}

impl Render for ValidationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let mut items = self.render_validation_section(window, cx);
        items.extend(self.render_options_section(window, cx));
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsValidationDialog")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                window.focus_next(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.focus_handle.focus(window, cx);
                    window.focus_next(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                window.focus_prev(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.content.end_focus_handle().focus(window, cx);
                    window.focus_prev(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .elevation_3(cx)
            .w(rems(44.))
            .max_h(rems(44.))
            .child(
                Modal::new("rails-validation", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Validation")
                            .description(if self.active_model {
                                "Adds an Active Model validation at the cursor."
                            } else {
                                "Adds an Active Record validation at the cursor."
                            })
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(
                                error.map(|error| Label::new(error).color(Color::Error)),
                            )
                            .end_slot(
                                h_flex()
                                    .gap_1()
                                    .child(settings_layout::documentation_button(
                                        settings_layout::api_documentation_url(
                                            self.kind.documentation_page(),
                                        ),
                                    ))
                                    .child(
                                        Button::new("insert", "Insert")
                                            .style(ButtonStyle::Subtle)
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

    fn validation(kind: ValidationKind, attributes: &str) -> ValidationOptions {
        ValidationOptions {
            kind,
            attributes: attributes.to_string(),
            ..Default::default()
        }
    }

    fn comparisons(values: [&str; 6]) -> [String; 6] {
        values.map(str::to_string)
    }

    #[test]
    fn test_simple_validations() {
        assert_eq!(
            validation(ValidationKind::Presence, "name, :email").code(),
            Ok("validates :name, :email, presence: true".to_string())
        );
        assert_eq!(
            validation(ValidationKind::Presence, " ").code(),
            Err("Enter at least one attribute.")
        );
        assert_eq!(
            validation(ValidationKind::Associated, "line_items").code(),
            Ok("validates_associated :line_items".to_string())
        );
    }

    #[test]
    fn test_uniqueness_and_confirmation() {
        let options = ValidationOptions {
            scope: "account_id deleted_at".to_string(),
            conditions: "where(active: true)".to_string(),
            case_sensitive: false,
            message: "is \"taken\"".to_string(),
            ..validation(ValidationKind::Uniqueness, "email")
        };
        assert_eq!(
            options.code(),
            Ok(
                "validates :email, uniqueness: { scope: [ :account_id, :deleted_at ], \
                 conditions: -> { where(active: true) }, case_sensitive: false, \
                 message: \"is \\\"taken\\\"\" }"
                    .to_string()
            )
        );

        let options = ValidationOptions {
            case_sensitive: false,
            ..validation(ValidationKind::Confirmation, "email")
        };
        assert_eq!(
            options.code(),
            Ok("validates :email, confirmation: { case_sensitive: false }".to_string())
        );
    }

    #[test]
    fn test_length() {
        let options = ValidationOptions {
            minimum: "2".to_string(),
            maximum: "50".to_string(),
            ..validation(ValidationKind::Length, "name")
        };
        assert_eq!(
            options.code(),
            Ok("validates :name, length: { in: 2..50 }".to_string())
        );

        let options = ValidationOptions {
            exact_length: "6".to_string(),
            ..validation(ValidationKind::Length, "pin")
        };
        assert_eq!(
            options.code(),
            Ok("validates :pin, length: { is: 6 }".to_string())
        );

        let options = ValidationOptions {
            exact_length: "6".to_string(),
            minimum: "2".to_string(),
            ..validation(ValidationKind::Length, "pin")
        };
        assert_eq!(
            options.code(),
            Err("Enter an exact length, or a minimum and maximum, not both.")
        );
        assert_eq!(
            validation(ValidationKind::Length, "name").code(),
            Err("Enter a minimum, a maximum or an exact length.")
        );
    }

    #[test]
    fn test_numericality_and_comparison() {
        let options = ValidationOptions {
            only_integer: true,
            comparisons: comparisons(["", "0", "", "", "max_quantity", ""]),
            even: true,
            ..validation(ValidationKind::Numericality, "quantity")
        };
        assert_eq!(
            options.code(),
            Ok("validates :quantity, numericality: { only_integer: true, \
                 greater_than_or_equal_to: 0, less_than: :max_quantity, even: true }"
                .to_string())
        );

        let options = ValidationOptions {
            odd: true,
            even: true,
            ..validation(ValidationKind::Numericality, "quantity")
        };
        assert_eq!(options.code(), Err("A number can't be both odd and even."));

        let options = ValidationOptions {
            comparisons: comparisons(["start_date", "", "", "", "", "Date.current + 1.year"]),
            ..validation(ValidationKind::Comparison, "end_date")
        };
        assert_eq!(
            options.code(),
            Ok(
                "validates :end_date, comparison: { greater_than: :start_date, \
                 less_than_or_equal_to: Date.current + 1.year }"
                    .to_string()
            )
        );
        assert_eq!(
            validation(ValidationKind::Comparison, "end_date").code(),
            Err("Enter at least one value to compare with.")
        );
    }

    #[test]
    fn test_format_inclusion_acceptance() {
        let options = ValidationOptions {
            pattern: "/^admin$/".to_string(),
            must_not_match: true,
            multiline: true,
            ..validation(ValidationKind::Format, "username")
        };
        assert_eq!(
            options.code(),
            Ok("validates :username, format: { without: /^admin$/, multiline: true }".to_string())
        );

        let options = ValidationOptions {
            values: "draft, published".to_string(),
            ..validation(ValidationKind::Inclusion, "status")
        };
        assert_eq!(
            options.code(),
            Ok("validates :status, inclusion: { in: %w[draft published] }".to_string())
        );

        let options = ValidationOptions {
            accepted_values: "yes 1".to_string(),
            ..validation(ValidationKind::Acceptance, "terms")
        };
        assert_eq!(
            options.code(),
            Ok("validates :terms, acceptance: { accept: %w[yes 1] }".to_string())
        );
    }

    #[test]
    fn test_common_options() {
        let options = ValidationOptions {
            allow_nil: true,
            allow_blank: true,
            run_on: RunOn::Create,
            strict: true,
            ..validation(ValidationKind::Presence, "card_number")
        };
        assert_eq!(
            options.code(),
            Ok(
                "validates :card_number, presence: true, allow_nil: true, allow_blank: true, \
                 on: :create, strict: true"
                    .to_string()
            )
        );
    }

    #[test]
    fn test_conditions() {
        let options = ValidationOptions {
            if_condition: "paid_with_card?".to_string(),
            unless_condition: "draft?".to_string(),
            ..validation(ValidationKind::Presence, "card_number")
        };
        assert_eq!(
            options.code(),
            Ok(
                "validates :card_number, presence: true, if: :paid_with_card?, unless: :draft?"
                    .to_string()
            )
        );
        let options = ValidationOptions {
            unless_condition: "status == \"draft\"".to_string(),
            ..validation(ValidationKind::Presence, "card_number")
        };
        assert_eq!(options.code(), Err("If and Unless take a method name."));

        let options = ValidationOptions {
            method_name: "check_card".to_string(),
            if_condition: ":paid_with_card?".to_string(),
            ..validation(ValidationKind::CustomMethod, "")
        };
        assert_eq!(
            options.code(),
            Ok("validate :check_card, if: :paid_with_card?\n\n\
                def check_card\n  errors.add(:base, \"is invalid\")\nend"
                .to_string())
        );
    }

    #[test]
    fn test_custom_method() {
        let options = ValidationOptions {
            method_name: "expiration_date_cannot_be_in_the_past".to_string(),
            message: "can't be in the past".to_string(),
            run_on: RunOn::Update,
            strict: true,
            allow_nil: true,
            ..validation(ValidationKind::CustomMethod, "expiration_date")
        };
        assert_eq!(
            options.code(),
            Ok(
                "validate :expiration_date_cannot_be_in_the_past, on: :update\n\n\
                def expiration_date_cannot_be_in_the_past\n  \
                errors.add(:expiration_date, \"can't be in the past\")\nend"
                    .to_string()
            )
        );
        assert_eq!(
            validation(ValidationKind::CustomMethod, "").code(),
            Err("Enter the name of the method.")
        );
    }
}
