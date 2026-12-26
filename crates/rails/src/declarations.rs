//! The class-level declarations of Ruby, Rails and the gems a new Rails app
//! ships with that Insert Code… writes through the options dialog, beyond
//! those with a dialog of their own.

use std::rc::Rc;

use gpui::{Context, Window};
use workspace::Workspace;

use crate::{
    options_dialog::{self, DialogCommand, ListColumn, OptionField, OptionValues, OptionsSpec},
    project_facts::Source,
    validation_dialog::{condition_option, is_identifier, method_option, ruby_string, words},
};

type Code = Result<String, &'static str>;

/// The kind of class or file a declaration can go in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Model,
    Controller,
    Mailer,
    Job,
    Channel,
    Mailbox,
    /// A class that inherits from none of the Rails base classes.
    Plain,
    Routes,
    Stimulus,
    /// `config/importmap.rb`, which pins the app's JavaScript.
    Importmap,
    /// A file in `config/` other than the routes, which holds settings rather
    /// than declarations.
    Config,
}

const CLASSES: &[Place] = &[
    Place::Model,
    Place::Controller,
    Place::Mailer,
    Place::Job,
    Place::Channel,
    Place::Mailbox,
    Place::Plain,
];

/// The classes that include ActiveSupport::Rescuable.
const RESCUABLE: &[Place] = &[
    Place::Controller,
    Place::Mailer,
    Place::Job,
    Place::Channel,
    Place::Mailbox,
];

/// Folders whose files have no class to ask Ruby LSP about: concerns are
/// modules, and the rest aren't Ruby classes at all. Earlier entries win.
const FOLDERS: &[(&str, Place)] = &[
    ("config/routes/", Place::Routes),
    ("config/", Place::Config),
    ("app/javascript/controllers/", Place::Stimulus),
    ("app/models/concerns/", Place::Model),
    ("app/controllers/concerns/", Place::Controller),
];

/// The kind of the file at `path`, relative to its project, when its
/// location alone tells it; `None` for a file whose class decides.
pub(crate) fn place_of(path: &str) -> Option<Place> {
    let path = path_in_app(path);
    if path == "config/routes.rb" {
        return Some(Place::Routes);
    }
    if path == "config/importmap.rb" {
        return Some(Place::Importmap);
    }
    FOLDERS
        .iter()
        .find(|(folder, _)| path.starts_with(folder))
        .map(|(_, place)| *place)
}

/// `path` from the root of the Rails app it is in, which can be a folder of
/// the project, as in `blog/app/models/post.rb`. The app's root is the folder
/// that holds the first of its top-level folders, so a folder such as
/// `app/models/config/` isn't taken for the app's `config/`.
fn path_in_app(path: &str) -> &str {
    const APP_FOLDERS: &[&str] = &["app", "config", "db", "lib", "test", "spec", "vendor"];
    let mut start = 0;
    for segment in path.split('/') {
        if APP_FOLDERS.contains(&segment) {
            return &path[start..];
        }
        start += segment.len() + 1;
    }
    path
}

/// The Rails base classes, by their fully qualified names, and the kind of
/// class that inherits from each.
const BASE_CLASSES: &[(&str, Place)] = &[
    ("ActiveRecord::Base", Place::Model),
    ("ActionController::Metal", Place::Controller),
    ("ActionMailer::Base", Place::Mailer),
    ("ActiveJob::Base", Place::Job),
    ("ActionCable::Channel::Base", Place::Channel),
    ("ActionCable::Connection::Base", Place::Channel),
    ("ActionMailbox::Base", Place::Mailbox),
];

pub(crate) fn is_base_class(name: &str) -> bool {
    BASE_CLASSES
        .iter()
        .any(|(base_class, _)| *base_class == name)
}

/// The kind of a class with the given ancestors.
pub(crate) fn place_of_ancestors(ancestors: &[String]) -> Place {
    ancestors
        .iter()
        .find_map(|ancestor| {
            BASE_CLASSES
                .iter()
                .find(|(base_class, _)| ancestor == base_class)
                .map(|(_, place)| *place)
        })
        .unwrap_or(Place::Plain)
}

/// The framework each Insert Code… label starts with, and the files its
/// entries fit in. Insert Code lists them in this order, so the ones that
/// fit any class come last, after those made for the file.
const FRAMEWORKS: &[(&str, &[Place])] = &[
    ("Active Record ", &[Place::Model]),
    ("Active Model ", &[Place::Model, Place::Plain]),
    ("Active Storage ", &[Place::Model]),
    ("Action Text ", &[Place::Model]),
    ("Turbo ", &[Place::Model]),
    ("Action Controller ", &[Place::Controller]),
    ("Importmap ", &[Place::Importmap]),
    ("Action Mailer ", &[Place::Mailer]),
    ("Active Job ", &[Place::Job]),
    ("Solid Queue ", &[Place::Job]),
    ("Action Cable ", &[Place::Channel]),
    ("Action Mailbox ", &[Place::Mailbox]),
    ("Routes ", &[Place::Routes]),
    ("Stimulus ", &[Place::Stimulus]),
    ("Active Support ", CLASSES),
    ("Ruby ", CLASSES),
];

/// The Insert Code… label `label` split into its framework's position in
/// [`FRAMEWORKS`], the framework, and the rest of the name.
pub(crate) fn framework(label: &str) -> (usize, &str, &str) {
    FRAMEWORKS
        .iter()
        .enumerate()
        .find_map(|(position, (prefix, _))| {
            let name = label.strip_prefix(prefix)?;
            Some((position, prefix.trim_end(), name))
        })
        .unwrap_or((FRAMEWORKS.len(), "", label))
}

/// The kinds of file the Insert Code… entry labeled `label` fits in.
pub(crate) fn places(label: &str) -> &'static [Place] {
    match label {
        "Active Support Rescue From" => RESCUABLE,
        "Active Support Current Attributes" => &[Place::Plain],
        "Importmap Stale When Importmap Changes" => &[Place::Controller],
        "Action Controller Layout" | "Action Controller Helper" => {
            &[Place::Controller, Place::Mailer]
        }
        _ => FRAMEWORKS
            .iter()
            .find(|(prefix, _)| label.starts_with(prefix))
            .map_or(CLASSES, |(_, places)| places),
    }
}

/// The Ruby or JavaScript the Insert Code… entry labeled `label` writes,
/// shown beside it so it can be found by the method's name.
pub(crate) fn methods(label: &str) -> &'static str {
    match label {
        "Active Record Validation" => {
            "validates · validate · validates_associated · validates_with · validates_each"
        }
        "Active Record Callback" => {
            "before_validation · after_validation · before_save · around_save · after_save · \
             before_create · around_create · after_create · before_update · around_update · \
             after_update · before_destroy · around_destroy · after_destroy · after_commit · \
             after_create_commit · after_update_commit · after_save_commit · \
             after_destroy_commit · after_rollback · after_initialize · after_find · after_touch"
        }
        "Active Record Association" => "belongs_to · has_many · has_one · has_and_belongs_to_many",
        "Active Record Scope" => "scope · default_scope",
        "Active Record Enum" => "enum",
        "Active Record Secure Token" => "has_secure_token",
        "Active Record Encryption" => "encrypts",
        "Active Record Nested Attributes" => "accepts_nested_attributes_for",
        "Active Record Token For" => "generates_token_for",
        "Active Record Serialize" => "serialize",
        "Active Record Store" => "store · store_accessor",
        "Active Record Delegated Type" => "delegated_type",
        "Active Record Composed Of" => "composed_of",
        "Active Model Attribute" => "attribute",
        "Active Model Define Model Callbacks" => "define_model_callbacks",
        "Active Model Validation" => "validates · validate · validates_with · validates_each",
        "Active Model Secure Password" => "has_secure_password",
        "Active Model Normalization" => "normalizes",
        "Active Storage Attachment" => "has_one_attached · has_many_attached",
        "Action Text Rich Text" => "has_rich_text",
        "Turbo Broadcast" => "broadcasts · broadcasts_to · broadcasts_refreshes",
        "Ruby Attribute Accessors" => "attr_accessor · attr_reader · attr_writer",
        "Ruby Include Module" => "include · extend · prepend",
        "Ruby Alias Method" => "alias_method",
        "Ruby Visibility" => {
            "private · protected · public · module_function · private_class_method · \
             public_class_method · private_constant"
        }
        "Active Support Delegate" => "delegate",
        "Active Support Delegate Missing To" => "delegate_missing_to",
        "Active Support Class Attribute" => "class_attribute",
        "Active Support Module Attribute" => {
            "mattr_accessor · mattr_reader · mattr_writer · cattr_accessor · cattr_reader · \
             cattr_writer · thread_mattr_accessor · thread_cattr_accessor"
        }
        "Active Support Concern" => "extend ActiveSupport::Concern · included · class_methods",
        "Active Support Define Callbacks" => "define_callbacks · set_callback · skip_callback",
        "Active Support Rescue From" => "rescue_from",
        "Active Support Current Attributes" => "attribute · before_reset · resets",
        "Active Support Deprecate" => "deprecate",
        "Active Support With Options" => "with_options",
        "Active Record Table Name" => "self.table_name",
        "Active Record Primary Key" => "self.primary_key",
        "Active Record Ignored Columns" => "self.ignored_columns",
        "Active Record Abstract Class" => "self.abstract_class · connects_to",
        "Active Record Inheritance Column" => "self.inheritance_column",
        "Active Record Implicit Order Column" => "self.implicit_order_column",
        "Active Record Locking Column" => "self.locking_column",
        "Active Record Strict Loading by Default" => "self.strict_loading_by_default",
        "Active Record Readonly Attributes" => "attr_readonly",
        "Active Record Alias Attribute" => "alias_attribute",
        "Active Record Filter Attributes" => "self.filter_attributes",
        "Active Model Module" => {
            "include ActiveModel::Model · API · Attributes · AttributeAssignment · Conversion · \
             Dirty · Serializers::JSON · Validations"
        }
        "Active Model Attribute Methods" => {
            "attribute_method_prefix · attribute_method_suffix · attribute_method_affix · \
             define_attribute_methods"
        }
        "Action Controller Callback" => {
            "before_action · after_action · around_action · prepend_before_action · \
             prepend_after_action · prepend_around_action · skip_before_action · \
             skip_after_action · skip_around_action"
        }
        "Action Controller Allow Unauthenticated Access" => "allow_unauthenticated_access",
        "Action Controller Forgery Protection" => "protect_from_forgery · skip_forgery_protection",
        "Action Controller Helper Method" => "helper_method",
        "Action Controller Helper" => "helper · clear_helpers",
        "Action Controller Layout" => "layout",
        "Action Controller HTTP Basic Authentication" => "http_basic_authenticate_with",
        "Action Controller Rate Limit" => "rate_limit",
        "Action Controller Allow Browser" => "allow_browser",
        "Action Controller Wrap Parameters" => "wrap_parameters",
        "Action Controller Flash Types" => "add_flash_types",
        "Action Controller Default Form Builder" => "default_form_builder",
        "Action Controller Content Security Policy" => "content_security_policy",
        "Action Controller Permissions Policy" => "permissions_policy",
        "Action Controller ETag" => "etag",
        "Importmap Stale When Importmap Changes" => "stale_when_importmap_changes",
        "Importmap Pin" => "pin",
        "Importmap Pin All From" => "pin_all_from",
        "Action Mailer Default" => "default",
        "Action Mailer Callback" => {
            "before_action · after_action · around_action · before_deliver · after_deliver · \
             around_deliver"
        }
        "Active Job Queue" => "queue_as · queue_with_priority",
        "Active Job Retry On" => "retry_on",
        "Active Job Discard On" => "discard_on",
        "Active Job Callback" => {
            "before_enqueue · after_enqueue · around_enqueue · before_perform · after_perform · \
             around_perform · after_discard"
        }
        "Solid Queue Limits Concurrency" => "limits_concurrency",
        "Action Cable Identified By" => "identified_by",
        "Action Cable Callback" => {
            "before_subscribe · after_subscribe · before_unsubscribe · after_unsubscribe · \
             before_command · after_command · around_command"
        }
        "Action Cable Periodically" => "periodically",
        "Action Mailbox Routing" => "routing",
        "Action Mailbox Callback" => "before_processing · after_processing · around_processing",
        "Routes Resources" => "resources · resource",
        "Routes Namespace" => "namespace",
        "Routes Scope" => "scope",
        "Routes Root" => "root",
        "Routes Route" => "get · post · patch · put · delete · match",
        "Routes Redirect" => "redirect",
        "Routes Mount" => "mount",
        "Routes Concern" => "concern",
        "Routes Direct" => "direct",
        "Routes Resolve" => "resolve",
        "Routes Draw" => "draw",
        "Routes Constraints" => "constraints",
        "Routes Defaults" => "defaults",
        "Stimulus Targets" => "static targets",
        "Stimulus Values" => "static values",
        "Stimulus Classes" => "static classes",
        "Stimulus Outlets" => "static outlets",
        "Stimulus Lifecycle Callbacks" => "initialize · connect · disconnect",
        "Stimulus Target Callbacks" => "targetConnected · targetDisconnected",
        "Stimulus Value Changed Callback" => "valueChanged",
        "Stimulus Outlet Callbacks" => "outletConnected · outletDisconnected",
        "Stimulus Action" => "data-action",
        "Stimulus Loading Callbacks" => "static shouldLoad · static afterLoad",
        _ => "",
    }
}

/// The Insert Code entries used most in each kind of file, most used first,
/// by their names without the framework; Insert Code lists them before the
/// rest.
const COMMON: &[(Place, &[&str])] = &[
    (
        Place::Model,
        &[
            "Association",
            "Validation",
            "Callback",
            "Scope",
            "Enum",
            "Attachment",
            "Rich Text",
            "Normalization",
            "Secure Password",
            "Delegate",
            "Broadcast",
            "Encryption",
            "Store",
            "Serialize",
        ],
    ),
    (
        Place::Controller,
        &[
            "Callback",
            "Rescue From",
            "Allow Unauthenticated Access",
            "Rate Limit",
            "Allow Browser",
            "Layout",
            "Helper Method",
        ],
    ),
    (Place::Mailer, &["Default", "Callback", "Layout", "Helper"]),
    (
        Place::Job,
        &[
            "Queue",
            "Retry On",
            "Discard On",
            "Limits Concurrency",
            "Callback",
        ],
    ),
    (
        Place::Channel,
        &["Callback", "Periodically", "Identified By"],
    ),
    (Place::Mailbox, &["Routing", "Callback"]),
    (
        Place::Routes,
        &[
            "Resources",
            "Root",
            "Route",
            "Namespace",
            "Scope",
            "Mount",
            "Redirect",
            "Concern",
        ],
    ),
    (
        Place::Stimulus,
        &[
            "Targets",
            "Values",
            "Lifecycle Callbacks",
            "Action",
            "Classes",
            "Outlets",
        ],
    ),
    (Place::Importmap, &["Pin", "Pin All From"]),
    (
        Place::Plain,
        &[
            "Attribute Accessors",
            "Include Module",
            "Delegate",
            "Visibility",
            "Attribute",
            "Validation",
        ],
    ),
];

/// Where the Insert Code entry labeled `label` comes in the entries used
/// most in a file of kind `place`; after all of them when it isn't one.
pub(crate) fn common_rank(place: Place, label: &str) -> usize {
    let (_, framework_name, name) = framework(label);
    let common = COMMON
        .iter()
        .find(|(common_place, _)| *common_place == place)
        .map_or(&[][..], |(_, names)| *names);
    // In a model, Active Model's validations come after Active Record's.
    if place == Place::Model && framework_name == "Active Model" && name == "Validation" {
        return common.len();
    }
    common
        .iter()
        .position(|common_name| *common_name == name)
        .unwrap_or(common.len())
}

pub(crate) struct Declaration {
    pub(crate) label: &'static str,
    title: &'static str,
    description: &'static str,
    documentation: &'static str,
    fields: fn() -> Vec<OptionField>,
    build: fn(&OptionValues) -> Code,
}

impl Declaration {
    pub(crate) fn open(
        &'static self,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        options_dialog::open_insert(workspace, self.spec(), self.documentation_url(), window, cx);
    }

    /// Opens the dialog, which hands its code to `insert` instead of writing
    /// it at the cursor.
    pub(crate) fn open_with(
        &'static self,
        workspace: &mut Workspace,
        insert: options_dialog::InsertHandler,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        options_dialog::open_insert_with(
            workspace,
            self.spec(),
            self.documentation_url(),
            insert,
            window,
            cx,
        );
    }

    fn spec(&self) -> OptionsSpec {
        let build = self.build;
        OptionsSpec {
            id: "rails-declaration",
            title: self.title.into(),
            description: self.description.into(),
            run_label: "Insert",
            fields: (self.fields)(),
            build: Rc::new(move |values| build(values).map(DialogCommand::Insert)),
        }
    }

    fn documentation_url(&self) -> String {
        if self.documentation.starts_with("https://") {
            self.documentation.to_string()
        } else {
            format!("https://api.rubyonrails.org/{}", self.documentation)
        }
    }
}

/// The Insert Code… entries that go in a routes file, with their names
/// without the framework, such as `Resources`.
pub(crate) fn route_declarations() -> impl Iterator<Item = (&'static str, &'static Declaration)> {
    DECLARATIONS.iter().filter_map(|declaration| {
        let (_, framework, name) = framework(declaration.label);
        (framework == "Routes").then_some((name, declaration))
    })
}

fn choices(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn call(method: &str, arguments: Vec<String>) -> String {
    if arguments.is_empty() {
        method.to_string()
    } else {
        format!("{method} {}", arguments.join(", "))
    }
}

/// The names typed in `text`, each a Ruby method or attribute name.
fn names<'text>(text: &'text str, error: &'static str) -> Result<Vec<&'text str>, &'static str> {
    let names = words(text);
    if names.is_empty() || !names.iter().all(|name| is_identifier(name)) {
        return Err(error);
    }
    Ok(names)
}

/// Like [`names`], but nothing typed gives no names.
fn optional_names<'text>(
    text: &'text str,
    error: &'static str,
) -> Result<Vec<&'text str>, &'static str> {
    if text.trim().is_empty() {
        Ok(Vec::new())
    } else {
        names(text, error)
    }
}

fn symbols(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| format!(":{name}")).collect()
}

/// One symbol, or the `%i[ ]` list Rails' generators write for several.
fn symbol_list(names: &[&str]) -> String {
    match names {
        [name] => format!(":{name}"),
        names => format!("%i[ {} ]", names.join(" ")),
    }
}

fn is_constant(text: &str) -> bool {
    let text = text.strip_prefix("::").unwrap_or(text);
    !text.is_empty()
        && text.split("::").all(|segment| {
            segment
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_uppercase())
                && segment
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
}

/// The class or module names typed in `text`.
fn constants<'text>(
    text: &'text str,
    error: &'static str,
) -> Result<Vec<&'text str>, &'static str> {
    let constants = text
        .split(|character: char| character.is_whitespace() || character == ',')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    if constants.is_empty() || !constants.iter().all(|constant| is_constant(constant)) {
        return Err(error);
    }
    Ok(constants)
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|character| character.is_ascii_digit())
}

/// A duration field's value, such as `5.minutes`.
fn is_duration(text: &str) -> bool {
    text.split_once('.').is_some_and(|(number, unit)| {
        is_number(number)
            && !unit.is_empty()
            && unit.chars().all(|character| character.is_ascii_lowercase())
    })
}

/// `{ ... }` around a Ruby expression, or the block Rails expects when the
/// expression is already a lambda.
fn lambda(expression: &str) -> String {
    if expression.starts_with("->") || expression.starts_with("lambda") {
        expression.to_string()
    } else {
        format!("-> {{ {expression} }}")
    }
}

fn only_except_fields() -> [OptionField; 2] {
    [
        OptionField::picks(
            "only",
            "Only",
            "Actions it applies to. Pick none for all.",
            Source::Actions,
            "All actions",
        ),
        OptionField::picks(
            "except",
            "Except",
            "Actions it skips.",
            Source::Actions,
            "None",
        ),
    ]
}

fn condition_fields() -> [OptionField; 2] {
    [
        OptionField::text(
            "if",
            "If",
            "Methods, or a lambda such as -> { published? }; it only applies when they return true. Leave empty to always apply.",
            "admin?",
        )
        .suggest(Source::Methods, true),
        OptionField::text(
            "unless",
            "Unless",
            "Methods, or a lambda such as -> { draft? }; it's skipped when they return true. Leave empty to always apply.",
            "",
        )
        .suggest(Source::Methods, true),
    ]
}

fn only_except(values: &OptionValues) -> Result<Vec<String>, &'static str> {
    let mut options = Vec::new();
    for key in ["only", "except"] {
        let actions = optional_names(values.text(key), "Actions must be method names.")?;
        if !actions.is_empty() {
            options.push(format!("{key}: {}", symbol_list(&actions)));
        }
    }
    Ok(options)
}

fn conditions(values: &OptionValues) -> Result<Vec<String>, &'static str> {
    let mut options = Vec::new();
    for key in ["if", "unless"] {
        options.extend(condition_option(key, values.text(key))?);
    }
    Ok(options)
}

fn kind_field(kinds: &[&str], description: &'static str) -> OptionField {
    OptionField::choice("kind", "Kind", description, choices(kinds))
}

fn methods_field(description: &'static str, placeholder: &'static str) -> OptionField {
    OptionField::text("methods", "Methods", description, placeholder).suggest(Source::Methods, true)
}

/// A callback declaration: a kind, the methods it calls, and the options
/// shared by Rails' callbacks.
fn callback_code(values: &OptionValues, with_actions: bool) -> Code {
    let methods = names(
        values.text("methods"),
        "Enter the methods the callback calls.",
    )?;
    let mut arguments = symbols(&methods);
    if with_actions {
        arguments.extend(only_except(values)?);
    }
    arguments.extend(conditions(values)?);
    Ok(call(values.choice("kind"), arguments))
}

/// A block with nothing in it yet, or with `line` inside.
fn block(opening: String, line: &str) -> String {
    if line.is_empty() {
        format!("{opening} do\nend")
    } else {
        format!("{opening} do\n  {line}\nend")
    }
}

// Ruby

fn attribute_accessors_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &["attr_accessor", "attr_reader", "attr_writer"],
            "A reader and a writer, only a reader, or only a writer.",
        ),
        OptionField::text("names", "Attributes", "The names to declare.", "name email"),
    ]
}

fn attribute_accessors_code(values: &OptionValues) -> Code {
    let names = names(values.text("names"), "Attributes must be Ruby identifiers.")?;
    Ok(call(values.choice("kind"), symbols(&names)))
}

fn module_inclusion_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &["include", "extend", "prepend"],
            "Instance methods, class methods, or methods that run before the class's own.",
        ),
        OptionField::text("modules", "Modules", "The modules to add.", "Comparable"),
    ]
}

fn module_inclusion_code(values: &OptionValues) -> Code {
    let modules = constants(values.text("modules"), "Modules must be constant names.")?;
    Ok(call(
        values.choice("kind"),
        modules.into_iter().map(str::to_string).collect(),
    ))
}

fn alias_fields() -> Vec<OptionField> {
    vec![
        OptionField::text("new", "New name", "The name to add.", "full_name"),
        OptionField::text("old", "Existing name", "The name it stands for.", "name"),
    ]
}

fn alias_code(method: &'static str) -> impl Fn(&OptionValues) -> Code {
    move |values| {
        let new = names(
            values.text("new"),
            "The new name must be a Ruby identifier.",
        )?;
        let old = names(
            values.text("old"),
            "The existing name must be a Ruby identifier.",
        )?;
        match (new.as_slice(), old.as_slice()) {
            ([new], [old]) => Ok(format!("{method} :{new}, :{old}")),
            _ => Err("Enter one name in each field."),
        }
    }
}

fn alias_method_code(values: &OptionValues) -> Code {
    alias_code("alias_method")(values)
}

fn visibility_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &[
                "private",
                "protected",
                "public",
                "module_function",
                "private_class_method",
                "public_class_method",
                "private_constant",
            ],
            "With no names, private, protected, public and module_function apply to the methods defined after it.",
        ),
        OptionField::text(
            "names",
            "Methods",
            "The methods it applies to. Leave empty to apply to the methods defined after it.",
            "",
        )
        .suggest(Source::Methods, true)
        .shown_when(
            "kind",
            &["private", "protected", "public", "module_function"],
        ),
        OptionField::text(
            "class_methods",
            "Class methods",
            "The class methods it applies to.",
            "build",
        )
        .shown_when("kind", &["private_class_method", "public_class_method"]),
        OptionField::text(
            "constants",
            "Constants",
            "The constants to make private.",
            "DEFAULTS",
        )
        .shown_when("kind", &["private_constant"]),
    ]
}

fn visibility_code(values: &OptionValues) -> Code {
    let kind = values.choice("kind");
    if kind == "private_constant" {
        let constants = constants(
            values.text("constants"),
            "Enter the constants to make private.",
        )?;
        return Ok(call(kind, symbols(&constants)));
    }
    if kind.ends_with("_class_method") {
        let names = names(values.text("class_methods"), "Enter the class methods.")?;
        return Ok(call(kind, symbols(&names)));
    }
    let names = optional_names(values.text("names"), "Names must be method names.")?;
    if names.is_empty() && kind.ends_with("_class_method") {
        return Err("Enter the class methods.");
    }
    Ok(call(kind, symbols(&names)))
}

// Active Support

fn delegate_fields() -> Vec<OptionField> {
    vec![
        // Not `methods`: these are the target's methods, so the dialog
        // mustn't offer this file's.
        OptionField::text(
            "delegated",
            "Methods",
            "The methods to forward.",
            "name email",
        ),
        OptionField::text(
            "to",
            "To",
            "The method, @instance_variable or constant that receives them.",
            "user",
        ),
        OptionField::choice(
            "prefix_kind",
            "Prefix",
            "What goes before the delegated methods' names.",
            choices(&["None", "Target's name", "Custom"]),
        ),
        OptionField::text(
            "prefix",
            "Custom prefix",
            "The methods are named prefix_method.",
            "author",
        )
        .shown_when("prefix_kind", &["Custom"]),
        OptionField::switch(
            "allow_nil",
            "Allow nil",
            "Return nil instead of raising when the target is nil.",
            false,
        ),
        OptionField::switch(
            "private",
            "Private",
            "Make the delegated methods private.",
            false,
        ),
    ]
}

fn delegation_target(text: &str) -> Result<String, &'static str> {
    let target = text.trim_start_matches(':');
    let name = target.strip_prefix('@').unwrap_or(target);
    if is_identifier(name) || is_constant(name) {
        Ok(format!(":{target}"))
    } else {
        Err("The target must be a method, an @instance_variable or a constant.")
    }
}

fn delegate_code(values: &OptionValues) -> Code {
    let methods = names(values.text("delegated"), "Enter the methods to delegate.")?;
    let mut arguments = symbols(&methods);
    arguments.push(format!("to: {}", delegation_target(values.text("to"))?));
    match values.choice("prefix_kind") {
        "Target's name" => arguments.push("prefix: true".to_string()),
        "Custom" => match values.text("prefix").trim_start_matches(':') {
            prefix if is_identifier(prefix) => arguments.push(format!("prefix: :{prefix}")),
            _ => return Err("The prefix must be a Ruby identifier, such as author."),
        },
        _ => {}
    }
    if values.switch("allow_nil") {
        arguments.push("allow_nil: true".to_string());
    }
    if values.switch("private") {
        arguments.push("private: true".to_string());
    }
    Ok(call("delegate", arguments))
}

fn delegate_missing_to_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "to",
            "To",
            "The method, @instance_variable or constant that receives every method this class lacks.",
            "user",
        ),
        OptionField::switch(
            "allow_nil",
            "Allow nil",
            "Return nil instead of raising when the target is nil.",
            false,
        ),
    ]
}

fn delegate_missing_to_code(values: &OptionValues) -> Code {
    let mut arguments = vec![delegation_target(values.text("to"))?];
    if values.switch("allow_nil") {
        arguments.push("allow_nil: true".to_string());
    }
    Ok(call("delegate_missing_to", arguments))
}

fn default_field() -> OptionField {
    OptionField::text(
        "default",
        "Default",
        "Ruby code for the starting value. Leave empty for nil.",
        "[]",
    )
}

fn class_attribute_fields() -> Vec<OptionField> {
    vec![
        OptionField::text("names", "Attributes", "The names to declare.", "settings"),
        default_field(),
        OptionField::switch(
            "instance_reader",
            "Instance reader",
            "Let instances read the value.",
            true,
        ),
        OptionField::switch(
            "instance_writer",
            "Instance writer",
            "Let instances set their own value.",
            true,
        ),
        OptionField::switch(
            "instance_predicate",
            "Predicate",
            "Add a name? method.",
            true,
        ),
    ]
}

fn class_attribute_code(values: &OptionValues) -> Code {
    let names = names(values.text("names"), "Attributes must be Ruby identifiers.")?;
    let mut arguments = symbols(&names);
    let default = values.text("default");
    if !default.is_empty() {
        arguments.push(format!("default: {default}"));
    }
    match (
        values.switch("instance_reader"),
        values.switch("instance_writer"),
    ) {
        (false, false) => arguments.push("instance_accessor: false".to_string()),
        (false, true) => arguments.push("instance_reader: false".to_string()),
        (true, false) => arguments.push("instance_writer: false".to_string()),
        (true, true) => {}
    }
    if !values.switch("instance_predicate") {
        arguments.push("instance_predicate: false".to_string());
    }
    Ok(call("class_attribute", arguments))
}

fn module_attribute_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &[
                "mattr_accessor",
                "mattr_reader",
                "mattr_writer",
                "cattr_accessor",
                "cattr_reader",
                "cattr_writer",
                "thread_mattr_accessor",
                "thread_cattr_accessor",
            ],
            "An attribute shared by the module or class and everything that inherits it; thread_ ones hold a value per thread.",
        ),
        OptionField::text("names", "Attributes", "The names to declare.", "logger"),
        default_field(),
        OptionField::switch(
            "instance",
            "Instance methods",
            "Let instances read or set the value too.",
            true,
        ),
    ]
}

fn module_attribute_code(values: &OptionValues) -> Code {
    let kind = values.choice("kind");
    let names = names(values.text("names"), "Attributes must be Ruby identifiers.")?;
    let mut arguments = symbols(&names);
    let default = values.text("default");
    if !default.is_empty() {
        arguments.push(format!("default: {default}"));
    }
    if !values.switch("instance") {
        let option = if kind.ends_with("_reader") {
            "instance_reader"
        } else if kind.ends_with("_writer") {
            "instance_writer"
        } else {
            "instance_accessor"
        };
        arguments.push(format!("{option}: false"));
    }
    Ok(call(kind, arguments))
}

fn concern_fields() -> Vec<OptionField> {
    vec![
        OptionField::switch(
            "included",
            "Included block",
            "Code that runs in the class that includes the concern.",
            true,
        ),
        OptionField::switch(
            "class_methods",
            "Class methods block",
            "Methods the including class gets as class methods.",
            true,
        ),
        OptionField::switch(
            "prepended",
            "Prepended block",
            "Code that runs in the class that prepends the concern.",
            false,
        ),
    ]
}

fn concern_code(values: &OptionValues) -> Code {
    let mut parts = vec!["extend ActiveSupport::Concern".to_string()];
    for key in ["included", "class_methods", "prepended"] {
        if values.switch(key) {
            parts.push(block(key.to_string(), ""));
        }
    }
    Ok(parts.join("\n\n"))
}

fn callbacks_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &["define_callbacks", "set_callback", "skip_callback"],
            "Define callback events, add a method to one, or remove one an ancestor added.",
        ),
        OptionField::text(
            "events",
            "Events",
            "The callback events. define_callbacks takes several.",
            "save",
        ),
        OptionField::choice(
            "timing",
            "Timing",
            "When the method runs.",
            choices(&["before", "after", "around"]),
        ),
        methods_field("The methods to run or skip.", "normalize_name"),
    ]
    .into_iter()
    .chain(condition_fields())
    .enumerate()
    // Everything after the events is for set_callback and skip_callback.
    .map(|(index, field)| {
        if index >= 2 {
            field.shown_when("kind", &["set_callback", "skip_callback"])
        } else {
            field
        }
    })
    .collect()
}

fn callbacks_code(values: &OptionValues) -> Code {
    let kind = values.choice("kind");
    let events = names(values.text("events"), "Enter the callback events.")?;
    if kind == "define_callbacks" {
        return Ok(call(kind, symbols(&events)));
    }
    let [event] = events.as_slice() else {
        return Err("Enter one callback event.");
    };
    let methods = names(values.text("methods"), "Enter the methods.")?;
    let mut arguments = vec![format!(":{event}"), format!(":{}", values.choice("timing"))];
    arguments.extend(symbols(&methods));
    arguments.extend(conditions(values)?);
    Ok(call(kind, arguments))
}

fn rescue_from_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "exceptions",
            "Exceptions",
            "The exception classes to handle.",
            "ActiveRecord::RecordNotFound",
        ),
        OptionField::text(
            "with",
            "Handler",
            "The method that handles them.",
            "not_found",
        )
        .suggest(Source::Methods, false),
    ]
}

fn rescue_from_code(values: &OptionValues) -> Code {
    let exceptions = constants(
        values.text("exceptions"),
        "Exceptions must be class names, such as ActiveRecord::RecordNotFound.",
    )?;
    let handler = names(values.text("with"), "The handler must be a method name.")?;
    let mut arguments = exceptions
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    arguments.push(format!("with: {}", symbols(&handler).join(", ")));
    Ok(call("rescue_from", arguments))
}

fn current_attributes_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &["attribute", "before_reset", "resets"],
            "Per-request attributes, or methods that run before or after they reset.",
        ),
        OptionField::text(
            "names",
            "Attributes",
            "The names to declare.",
            "user account",
        )
        .shown_when("kind", &["attribute"]),
        OptionField::text(
            "default",
            "Default",
            "Ruby code for the starting value. Leave empty for nil.",
            "",
        )
        .shown_when("kind", &["attribute"]),
        methods_field("The methods to run.", "reset_time_zone")
            .shown_when("kind", &["before_reset", "resets"]),
    ]
}

fn current_attributes_code(values: &OptionValues) -> Code {
    let kind = values.choice("kind");
    if kind != "attribute" {
        let methods = names(values.text("methods"), "Enter the methods to run.")?;
        return Ok(call(kind, symbols(&methods)));
    }
    let names = names(values.text("names"), "Attributes must be Ruby identifiers.")?;
    let mut arguments = symbols(&names);
    let default = values.text("default");
    if !default.is_empty() {
        arguments.push(format!("default: {default}"));
    }
    Ok(call(kind, arguments))
}

fn deprecate_fields() -> Vec<OptionField> {
    vec![
        methods_field("The methods to warn about.", "old_method"),
        OptionField::text(
            "deprecator",
            "Deprecator",
            "The ActiveSupport::Deprecation that warns.",
            "MyLibrary.deprecator",
        ),
    ]
}

fn deprecate_code(values: &OptionValues) -> Code {
    let methods = names(values.text("methods"), "Enter the methods to deprecate.")?;
    let deprecator = values.text("deprecator");
    if deprecator.is_empty() {
        return Err("Enter the deprecator.");
    }
    let mut arguments = symbols(&methods);
    arguments.push(format!("deprecator: {deprecator}"));
    Ok(call("deprecate", arguments))
}

fn with_options_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "options",
        "Options",
        "The options every declaration in the block gets.",
        "dependent: :destroy",
    )]
}

fn with_options_code(values: &OptionValues) -> Code {
    let options = values.text("options");
    if options.is_empty() {
        return Err("Enter the shared options.");
    }
    Ok(block(format!("with_options {options}"), ""))
}

// Active Record

fn column_field(placeholder: &'static str) -> OptionField {
    OptionField::text("column", "Column", "The column name.", placeholder)
        .suggest(Source::Columns, false)
}

fn column(values: &OptionValues) -> Result<&str, &'static str> {
    match names(
        values.text("column"),
        "The column must be a Ruby identifier.",
    )?
    .as_slice()
    {
        [column] => Ok(column),
        _ => Err("Enter one column."),
    }
}

fn table_name_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "table",
            "Table",
            "The table the model reads and writes.",
            "legacy_posts",
        )
        .suggest(Source::Tables, false),
    ]
}

fn table_name_code(values: &OptionValues) -> Code {
    let table = values.text("table");
    if table.is_empty() || table.contains(char::is_whitespace) {
        return Err("Enter the table name.");
    }
    Ok(format!("self.table_name = {}", ruby_string(table)))
}

fn primary_key_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "columns",
            "Columns",
            "The primary key column, or several for a composite key.",
            "uuid",
        )
        .suggest(Source::Columns, true),
    ]
}

fn primary_key_code(values: &OptionValues) -> Code {
    let columns = names(values.text("columns"), "Columns must be Ruby identifiers.")?;
    match columns.as_slice() {
        [column] => Ok(format!("self.primary_key = :{column}")),
        columns => Ok(format!(
            "self.primary_key = [{}]",
            symbols(columns).join(", ")
        )),
    }
}

fn columns_field(description: &'static str, placeholder: &'static str) -> OptionField {
    OptionField::text("columns", "Columns", description, placeholder)
}

fn ignored_columns_fields() -> Vec<OptionField> {
    vec![
        columns_field(
            "Columns the model ignores, such as ones about to be dropped.",
            "category",
        )
        .suggest(Source::Columns, true),
    ]
}

fn ignored_columns_code(values: &OptionValues) -> Code {
    let columns = names(values.text("columns"), "Columns must be Ruby identifiers.")?;
    let columns = columns
        .iter()
        .map(|column| ruby_string(column))
        .collect::<Vec<_>>();
    Ok(format!("self.ignored_columns += [{}]", columns.join(", ")))
}

fn abstract_class_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "writing",
            "Writing database",
            "The database in config/database.yml it writes to. Leave both empty for no connects_to.",
            "primary",
        )
        // connects_to only takes the names config/database.yml defines, the
        // same file this short list is read from.
        .dropdown(Source::Databases, false),
        OptionField::text(
            "reading",
            "Reading database",
            "The database it reads from, such as a replica.",
            "primary_replica",
        )
        .dropdown(Source::Databases, false),
    ]
}

fn abstract_class_code(values: &OptionValues) -> Code {
    let mut roles = Vec::new();
    for role in ["writing", "reading"] {
        let database = values.text(role).trim_start_matches(':');
        if database.is_empty() {
            continue;
        }
        if !is_identifier(database) {
            return Err("Databases must be names from config/database.yml.");
        }
        roles.push(format!("{role}: :{database}"));
    }
    if roles.is_empty() {
        return Ok("self.abstract_class = true".to_string());
    }
    Ok(format!(
        "self.abstract_class = true\n\nconnects_to database: {{ {} }}",
        roles.join(", ")
    ))
}

fn column_setting_code(setting: &'static str, as_string: bool) -> impl Fn(&OptionValues) -> Code {
    move |values| {
        let column = column(values)?;
        if as_string {
            Ok(format!("self.{setting} = {}", ruby_string(column)))
        } else {
            Ok(format!("self.{setting} = :{column}"))
        }
    }
}

fn inheritance_column_fields() -> Vec<OptionField> {
    vec![column_field("kind")]
}

fn inheritance_column_code(values: &OptionValues) -> Code {
    column_setting_code("inheritance_column", true)(values)
}

fn implicit_order_column_fields() -> Vec<OptionField> {
    vec![column_field("created_at")]
}

fn implicit_order_column_code(values: &OptionValues) -> Code {
    column_setting_code("implicit_order_column", true)(values)
}

fn locking_column_fields() -> Vec<OptionField> {
    vec![column_field("lock_version")]
}

fn locking_column_code(values: &OptionValues) -> Code {
    column_setting_code("locking_column", false)(values)
}

fn no_fields() -> Vec<OptionField> {
    Vec::new()
}

fn strict_loading_code(_: &OptionValues) -> Code {
    Ok("self.strict_loading_by_default = true".to_string())
}

fn readonly_attributes_fields() -> Vec<OptionField> {
    vec![
        columns_field(
            "Attributes that can be set when the record is created but never updated.",
            "slug",
        )
        .suggest(Source::Columns, true),
    ]
}

fn readonly_attributes_code(values: &OptionValues) -> Code {
    let columns = names(
        values.text("columns"),
        "Attributes must be Ruby identifiers.",
    )?;
    Ok(call("attr_readonly", symbols(&columns)))
}

fn alias_attribute_code(values: &OptionValues) -> Code {
    alias_code("alias_attribute")(values)
}

fn filter_attributes_fields() -> Vec<OptionField> {
    vec![
        columns_field(
            "Attributes shown as [FILTERED] when the record is inspected.",
            "ssn",
        )
        .suggest(Source::Attributes, true),
    ]
}

fn filter_attributes_code(values: &OptionValues) -> Code {
    let columns = names(
        values.text("columns"),
        "Attributes must be Ruby identifiers.",
    )?;
    Ok(format!(
        "self.filter_attributes += [{}]",
        symbols(&columns).join(", ")
    ))
}

// Active Model

fn active_model_module_fields() -> Vec<OptionField> {
    vec![OptionField::choice(
        "module",
        "Module",
        "What the class gets from Active Model.",
        choices(&[
            "include ActiveModel::Model",
            "include ActiveModel::API",
            "include ActiveModel::Attributes",
            "include ActiveModel::AttributeAssignment",
            "include ActiveModel::Conversion",
            "include ActiveModel::Dirty",
            "include ActiveModel::Serializers::JSON",
            "include ActiveModel::Validations",
            "include ActiveModel::Validations::Callbacks",
            "include ActiveModel::SecurePassword",
            "extend ActiveModel::Callbacks",
            "extend ActiveModel::Naming",
            "extend ActiveModel::Translation",
        ]),
    )]
}

fn active_model_module_code(values: &OptionValues) -> Code {
    Ok(values.choice("module").to_string())
}

fn attribute_methods_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &[
                "attribute_method_prefix",
                "attribute_method_suffix",
                "attribute_method_affix",
                "define_attribute_methods",
            ],
            "Name a pattern of methods for every attribute, or define them for some attributes.",
        ),
        OptionField::text(
            "prefix",
            "Prefix",
            "Goes before each attribute's name.",
            "reset_",
        )
        .shown_when(
            "kind",
            &["attribute_method_prefix", "attribute_method_affix"],
        ),
        OptionField::text(
            "suffix",
            "Suffix",
            "Goes after each attribute's name.",
            "_to_default!",
        )
        .shown_when(
            "kind",
            &["attribute_method_suffix", "attribute_method_affix"],
        ),
        OptionField::text(
            "attributes",
            "Attributes",
            "The attributes that get the methods.",
            "name",
        )
        .suggest(Source::Attributes, true)
        .shown_when("kind", &["define_attribute_methods"]),
    ]
}

fn attribute_methods_code(values: &OptionValues) -> Code {
    let kind = values.choice("kind");
    let prefix = values.text("prefix");
    let suffix = values.text("suffix");
    match kind {
        "attribute_method_prefix" if !prefix.is_empty() => {
            Ok(format!("{kind} {}", ruby_string(prefix)))
        }
        "attribute_method_suffix" if !suffix.is_empty() => {
            Ok(format!("{kind} {}", ruby_string(suffix)))
        }
        "attribute_method_affix" if !prefix.is_empty() && !suffix.is_empty() => Ok(format!(
            "{kind} prefix: {}, suffix: {}",
            ruby_string(prefix),
            ruby_string(suffix)
        )),
        "define_attribute_methods" => {
            let attributes = names(values.text("attributes"), "Enter the attributes.")?;
            Ok(call(kind, symbols(&attributes)))
        }
        _ => Err("Enter the prefix or suffix of the pattern."),
    }
}

// Action Controller

fn controller_callbacks_fields() -> Vec<OptionField> {
    let mut fields = vec![
        kind_field(
            &[
                "before_action",
                "after_action",
                "around_action",
                "prepend_before_action",
                "prepend_after_action",
                "prepend_around_action",
                "skip_before_action",
                "skip_after_action",
                "skip_around_action",
            ],
            "When the methods run around each action, or which inherited callback to skip.",
        ),
        methods_field("The methods to run or skip.", "set_post"),
    ];
    fields.extend(only_except_fields());
    fields.extend(condition_fields());
    fields.push(
        OptionField::switch(
            "raise",
            "Raise if missing",
            "Raise when no such callback was added.",
            true,
        )
        .shown_when(
            "kind",
            &[
                "skip_before_action",
                "skip_after_action",
                "skip_around_action",
            ],
        ),
    );
    fields
}

fn controller_callbacks_code(values: &OptionValues) -> Code {
    let mut code = callback_code(values, true)?;
    if values.choice("kind").starts_with("skip_") && !values.switch("raise") {
        code.push_str(", raise: false");
    }
    Ok(code)
}

fn forgery_protection_fields() -> Vec<OptionField> {
    let mut fields = vec![
        OptionField::choice(
            "strategy",
            "Strategy",
            "What happens to a request without a valid token, or skip the check.",
            choices(&[
                "exception",
                "null_session",
                "reset_session",
                "skip_forgery_protection",
            ]),
        ),
        OptionField::switch(
            "prepend",
            "Prepend",
            "Check the token before callbacks added earlier, such as authentication.",
            false,
        )
        .shown_when("strategy", &["exception", "null_session", "reset_session"]),
    ];
    fields.extend(only_except_fields());
    fields
}

fn forgery_protection_code(values: &OptionValues) -> Code {
    let strategy = values.choice("strategy");
    let mut arguments = Vec::new();
    let method = if strategy == "skip_forgery_protection" {
        strategy
    } else {
        arguments.push(format!("with: :{strategy}"));
        "protect_from_forgery"
    };
    if values.switch("prepend") && method == "protect_from_forgery" {
        arguments.push("prepend: true".to_string());
    }
    arguments.extend(only_except(values)?);
    Ok(call(method, arguments))
}

fn helper_method_fields() -> Vec<OptionField> {
    vec![methods_field(
        "Controller methods views can call.",
        "current_user",
    )]
}

fn allow_unauthenticated_access_fields() -> Vec<OptionField> {
    only_except_fields().into()
}

fn allow_unauthenticated_access_code(values: &OptionValues) -> Code {
    Ok(call("allow_unauthenticated_access", only_except(values)?))
}

fn helper_method_code(values: &OptionValues) -> Code {
    let methods = names(values.text("methods"), "Enter the methods.")?;
    Ok(call("helper_method", symbols(&methods)))
}

fn helper_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &["helper", "clear_helpers"],
            "Add helpers to the views, or drop every helper but this controller's own.",
        ),
        OptionField::choice(
            "which",
            "Which",
            "Every helper in app/helpers, or the ones you name.",
            choices(&["Named", "All"]),
        )
        .shown_when("kind", &["helper"]),
        OptionField::text(
            "helpers",
            "Helpers",
            "Modules, or helper names such as posts.",
            "posts",
        )
        .suggest(Source::Helpers, true)
        .shown_when("which", &["Named"]),
    ]
}

fn helper_code(values: &OptionValues) -> Code {
    if values.choice("kind") == "clear_helpers" {
        return Ok("clear_helpers".to_string());
    }
    if values.choice("which") == "All" {
        return Ok("helper :all".to_string());
    }
    let helpers = words(values.text("helpers"));
    if helpers.is_empty() {
        return Err("Enter the helpers.");
    }
    let mut arguments = Vec::new();
    for helper in helpers {
        if is_constant(helper) {
            arguments.push(helper.to_string());
        } else if is_identifier(helper) {
            arguments.push(format!(":{helper}"));
        } else if helper.split('/').all(is_identifier) {
            arguments.push(ruby_string(helper));
        } else {
            return Err("Helpers must be modules or helper names.");
        }
    }
    Ok(call("helper", arguments))
}

fn layout_fields() -> Vec<OptionField> {
    let mut fields = vec![
        OptionField::choice(
            "layout_kind",
            "Layout",
            "A layout by name, a method that picks one per request, or no layout.",
            choices(&["Layout", "Method", "No layout"]),
        ),
        OptionField::text("layout", "Name", "A layout in app/views/layouts.", "admin")
            .suggest(Source::Layouts, false)
            .shown_when("layout_kind", &["Layout"]),
        OptionField::text(
            "method",
            "Method",
            "A method that returns the layout's name.",
            "pick_layout",
        )
        .suggest(Source::Methods, false)
        .shown_when("layout_kind", &["Method"]),
    ];
    fields.extend(only_except_fields());
    fields
}

fn layout_code(values: &OptionValues) -> Code {
    let layout = match values.choice("layout_kind") {
        "No layout" => "false".to_string(),
        "Method" => match values.text("method").trim_start_matches(':') {
            method if is_identifier(method) => format!(":{method}"),
            _ => return Err("The method must be a Ruby identifier, such as pick_layout."),
        },
        _ => match values.text("layout") {
            "" => return Err("Enter the layout."),
            name => ruby_string(name),
        },
    };
    let mut arguments = vec![layout];
    arguments.extend(only_except(values)?);
    Ok(call("layout", arguments))
}

fn basic_authentication_fields() -> Vec<OptionField> {
    let mut fields = vec![
        OptionField::text(
            "name",
            "Name",
            "Ruby code for the user name.",
            "Rails.application.credentials.admin_name",
        ),
        OptionField::text(
            "password",
            "Password",
            "Ruby code for the password. Keep it in the credentials, not the code.",
            "Rails.application.credentials.admin_password",
        ),
        OptionField::text(
            "realm",
            "Realm",
            "The name the browser shows. Leave empty for Application.",
            "",
        ),
    ];
    fields.extend(only_except_fields());
    fields
}

fn basic_authentication_code(values: &OptionValues) -> Code {
    let name = values.text("name");
    let password = values.text("password");
    if name.is_empty() || password.is_empty() {
        return Err("Enter the name and the password.");
    }
    let mut arguments = vec![format!("name: {name}"), format!("password: {password}")];
    let realm = values.text("realm");
    if !realm.is_empty() {
        arguments.push(format!("realm: {}", ruby_string(realm)));
    }
    arguments.extend(only_except(values)?);
    Ok(call("http_basic_authenticate_with", arguments))
}

fn rate_limit_fields() -> Vec<OptionField> {
    let mut fields = vec![
        OptionField::text(
            "to",
            "Requests",
            "How many requests are allowed in the period.",
            "10",
        ),
        OptionField::duration(
            "within",
            "Period",
            "How long the requests are counted over.",
            "3.minutes",
        ),
        OptionField::text(
            "by",
            "By",
            "A method that returns whom requests are counted by. Leave empty for the IP address.",
            "rate_limit_key",
        )
        .suggest(Source::Methods, false),
        OptionField::text(
            "with",
            "When exceeded",
            "A method that responds once the limit is hit. Leave empty for 429 Too Many Requests.",
            "redirect_to_busy",
        )
        .suggest(Source::Methods, false),
        OptionField::text(
            "name",
            "Name",
            "Tells limits on the same actions apart. Leave empty for one limit.",
            "",
        ),
    ];
    fields.extend(only_except_fields());
    fields
}

fn rate_limit_code(values: &OptionValues) -> Code {
    let to = values.text("to");
    if !is_number(to) {
        return Err("Requests must be a whole number.");
    }
    let within = values.text("within");
    if !is_duration(within) {
        return Err("The period must be a whole number.");
    }
    let mut arguments = vec![format!("to: {to}"), format!("within: {within}")];
    for key in ["by", "with"] {
        arguments.extend(method_option(
            key,
            values.text(key),
            "By and When exceeded take a method name.",
        )?);
    }
    let name = values.text("name");
    if !name.is_empty() {
        arguments.push(format!("name: {}", ruby_string(name)));
    }
    arguments.extend(only_except(values)?);
    Ok(call("rate_limit", arguments))
}

fn allow_browser_fields() -> Vec<OptionField> {
    let mut fields = vec![
        OptionField::choice(
            "versions",
            "Versions",
            "Browsers that support modern web features, or the oldest version of each browser you choose.",
            choices(&["Modern", "Custom"]),
        ),
        OptionField::list(
            "browsers",
            "Browsers",
            "The oldest version allowed, or false to block the browser. Browsers left out are allowed.",
            "Add Browser",
            vec![
                ListColumn::Choice {
                    choices: choices(&["safari", "chrome", "firefox", "opera", "ie"]),
                },
                ListColumn::Text {
                    placeholder: "16.4",
                },
            ],
        )
        .shown_when("versions", &["Custom"]),
        OptionField::text(
            "block",
            "When blocked",
            "A method that responds to older browsers. Leave empty for the 406 page.",
            "handle_outdated_browser",
        )
        .suggest(Source::Methods, false),
    ];
    fields.extend(only_except_fields());
    fields
}

fn allow_browser_code(values: &OptionValues) -> Code {
    let versions = if values.choice("versions") == "Custom" {
        browser_versions(values.list("browsers"))?
    } else {
        ":modern".to_string()
    };
    let mut arguments = vec![format!("versions: {versions}")];
    arguments.extend(method_option(
        "block",
        values.text("block"),
        "When blocked takes a method name.",
    )?);
    arguments.extend(only_except(values)?);
    Ok(call("allow_browser", arguments))
}

fn browser_versions(rows: &[Vec<String>]) -> Result<String, &'static str> {
    let mut browsers = Vec::new();
    let mut entries = Vec::new();
    for row in rows {
        let [browser, version] = row.as_slice() else {
            continue;
        };
        if browsers.contains(&browser) {
            return Err("List each browser once.");
        }
        let version = version.trim();
        if version != "false" && version.parse::<f64>().is_err() {
            return Err("A version must be a number, such as 16.4, or false.");
        }
        browsers.push(browser);
        entries.push(format!("{browser}: {version}"));
    }
    if entries.is_empty() {
        return Err("Add at least one browser.");
    }
    Ok(format!("{{ {} }}", entries.join(", ")))
}

fn wrap_parameters_fields() -> Vec<OptionField> {
    vec![
        OptionField::choice(
            "mode",
            "Mode",
            "Change how parameters are wrapped, or stop wrapping them for this controller.",
            choices(&["Wrap", "Turn off"]),
        ),
        OptionField::text(
            "name",
            "Key",
            "The key the parameters are wrapped in. Leave empty for the model's name.",
            "person",
        )
        .shown_when("mode", &["Wrap"]),
        OptionField::text(
            "include",
            "Include",
            "Only these parameters. Leave empty for the model's attributes.",
            "",
        )
        .suggest(Source::Columns, true)
        .shown_when("mode", &["Wrap"]),
        OptionField::text("exclude", "Exclude", "Parameters to leave out.", "")
            .suggest(Source::Columns, true)
            .shown_when("mode", &["Wrap"]),
        OptionField::picks(
            "format",
            "Formats",
            "Request formats to wrap. Pick none for json.",
            Source::Fixed(&["json", "xml", "url_encoded_form", "multipart_form"]),
            "json",
        )
        .shown_when("mode", &["Wrap"]),
    ]
}

fn wrap_parameters_code(values: &OptionValues) -> Code {
    if values.choice("mode") == "Turn off" {
        return Ok("wrap_parameters false".to_string());
    }
    let mut arguments = Vec::new();
    let name = optional_names(values.text("name"), "The key must be a Ruby identifier.")?;
    match name.as_slice() {
        [] => {}
        [name] => arguments.push(format!(":{name}")),
        _ => return Err("Enter one key."),
    }
    for key in ["include", "exclude", "format"] {
        let parameters = optional_names(values.text(key), "Names must be Ruby identifiers.")?;
        if !parameters.is_empty() {
            arguments.push(format!("{key}: [{}]", symbols(&parameters).join(", ")));
        }
    }
    if arguments.is_empty() {
        return Err("Set the key, the parameters or the formats, or turn it off.");
    }
    Ok(call("wrap_parameters", arguments))
}

fn flash_types_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "types",
        "Types",
        "Flash keys to add alongside notice and alert, each with a view helper.",
        "warning success",
    )]
}

fn flash_types_code(values: &OptionValues) -> Code {
    let types = names(values.text("types"), "Types must be Ruby identifiers.")?;
    Ok(call("add_flash_types", symbols(&types)))
}

fn form_builder_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "builder",
        "Form builder",
        "The class form_with uses in this controller's views.",
        "AdminFormBuilder",
    )]
}

fn form_builder_code(values: &OptionValues) -> Code {
    let builder = values.text("builder");
    if !is_constant(builder) {
        return Err("The form builder must be a class name.");
    }
    Ok(format!("default_form_builder {builder}"))
}

pub(crate) const CONTENT_SECURITY_DIRECTIVES: &[&str] = &[
    "default_src",
    "script_src",
    "style_src",
    "img_src",
    "font_src",
    "connect_src",
    "media_src",
    "object_src",
    "frame_src",
    "frame_ancestors",
    "form_action",
    "base_uri",
    "worker_src",
    "manifest_src",
];

pub(crate) const CONTENT_SECURITY_SOURCES: &[&str] = &[
    "self",
    "https",
    "data",
    "blob",
    "none",
    "unsafe_inline",
    "unsafe_eval",
    "strict_dynamic",
];

const PERMISSIONS_FEATURES: &[&str] = &[
    "accelerometer",
    "autoplay",
    "camera",
    "display_capture",
    "encrypted_media",
    "fullscreen",
    "geolocation",
    "gyroscope",
    "magnetometer",
    "microphone",
    "midi",
    "payment",
    "picture_in_picture",
    "screen_wake_lock",
    "usb",
    "web_share",
];

fn policy_fields(directives: &[&str], sources: &'static [&'static str]) -> Vec<OptionField> {
    let mut fields = vec![
        OptionField::choice(
            "mode",
            "Mode",
            "Change the policy for these actions, or send no policy header for them.",
            choices(&["Set", "Turn off"]),
        ),
        OptionField::choice(
            "directive",
            "Directive",
            "What the policy sets.",
            choices(directives),
        )
        .shown_when("mode", &["Set"]),
        OptionField::picks(
            "sources",
            "Allow",
            "Where it's allowed from.",
            Source::Fixed(sources),
            "None",
        )
        .shown_when("mode", &["Set"]),
        OptionField::text(
            "hosts",
            "Other origins",
            "Other origins it's allowed from, such as https://cdn.example.com.",
            "https://cdn.example.com",
        )
        .shown_when("mode", &["Set"]),
    ];
    fields.extend(only_except_fields());
    fields
}

fn policy_code(method: &'static str, values: &OptionValues) -> Code {
    let filters = only_except(values)?;
    if values.choice("mode") == "Turn off" {
        let mut arguments = vec!["false".to_string()];
        arguments.extend(filters);
        return Ok(call(method, arguments));
    }
    let mut sources = values
        .text("sources")
        .split_whitespace()
        .map(|source| format!(":{source}"))
        .collect::<Vec<_>>();
    sources.extend(values.text("hosts").split_whitespace().map(ruby_string));
    if sources.is_empty() {
        return Err("Pick where it's allowed from, or enter an origin.");
    }
    let opening = if filters.is_empty() {
        method.to_string()
    } else {
        format!("{method}({})", filters.join(", "))
    };
    Ok(format!(
        "{opening} do |policy|\n  policy.{} {}\nend",
        values.choice("directive"),
        sources.join(", ")
    ))
}

fn content_security_policy_fields() -> Vec<OptionField> {
    policy_fields(CONTENT_SECURITY_DIRECTIVES, CONTENT_SECURITY_SOURCES)
}

fn content_security_policy_code(values: &OptionValues) -> Code {
    policy_code("content_security_policy", values)
}

fn permissions_policy_fields() -> Vec<OptionField> {
    policy_fields(PERMISSIONS_FEATURES, &["self", "none"])
}

fn permissions_policy_code(values: &OptionValues) -> Code {
    policy_code("permissions_policy", values)
}

fn etag_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "value",
        "Value",
        "Ruby code mixed into every ETag, such as what makes a page differ per user.",
        "current_user&.id",
    )]
}

fn etag_code(values: &OptionValues) -> Code {
    let value = values.text("value");
    if value.is_empty() {
        return Err("Enter the value.");
    }
    Ok(format!("etag {{ {value} }}"))
}

fn stale_when_importmap_changes_code(_: &OptionValues) -> Code {
    Ok("stale_when_importmap_changes".to_string())
}

pub(crate) fn pin_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "name",
            "Name",
            "The name the module is imported by.",
            "local-time",
        ),
        OptionField::text(
            "to",
            "To",
            "Its file in app/javascript or vendor/javascript, or its URL. The name with .js when empty.",
            "local-time.js",
        ),
        OptionField::switch(
            "preload",
            "Preload",
            "Whether pages fetch it up front. Rails does unless told not to.",
            true,
        ),
    ]
}

pub(crate) fn pin_code(values: &OptionValues) -> Code {
    let name = values.text("name");
    if name.is_empty() {
        return Err("Enter the module's name.");
    }
    let mut code = format!("pin {}", ruby_string(name));
    let to = values.text("to");
    if !to.is_empty() {
        code.push_str(&format!(", to: {}", ruby_string(to)));
    }
    if !values.switch("preload") {
        code.push_str(", preload: false");
    }
    Ok(code)
}

pub(crate) fn pin_all_from_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "folder",
            "Folder",
            "The folder whose modules it pins.",
            "app/javascript/controllers",
        ),
        OptionField::text(
            "under",
            "Under",
            "The name the modules are imported under, such as controllers/hello_controller.",
            "controllers",
        ),
        OptionField::switch(
            "preload",
            "Preload",
            "Whether pages fetch them up front. Rails does unless told not to.",
            true,
        ),
    ]
}

pub(crate) fn pin_all_from_code(values: &OptionValues) -> Code {
    let folder = values.text("folder");
    if folder.is_empty() {
        return Err("Enter the folder.");
    }
    let mut code = format!("pin_all_from {}", ruby_string(folder));
    let under = values.text("under");
    if !under.is_empty() {
        code.push_str(&format!(", under: {}", ruby_string(under)));
    }
    if !values.switch("preload") {
        code.push_str(", preload: false");
    }
    Ok(code)
}

// Action Mailer

fn mailer_default_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "from",
            "From",
            "The sender of every email.",
            "notifications@example.com",
        ),
        OptionField::text(
            "reply_to",
            "Reply to",
            "Where replies go. Leave empty for the sender.",
            "",
        ),
        OptionField::list(
            "headers",
            "Other headers",
            "Values every email gets unless the mailer sets its own. A value starting with -> is Ruby code run for each email.",
            "Add Header",
            vec![
                ListColumn::Choice {
                    choices: choices(&MAILER_HEADERS),
                },
                ListColumn::Text {
                    placeholder: "team@example.com",
                },
            ],
        ),
    ]
}

const MAILER_HEADERS: [&str; 6] = [
    "cc",
    "bcc",
    "subject",
    "content_type",
    "charset",
    "return_path",
];

fn mailer_default_code(values: &OptionValues) -> Code {
    let mut arguments = Vec::new();
    for key in ["from", "reply_to"] {
        let address = values.text(key);
        if !address.is_empty() {
            arguments.push(format!("{key}: {}", ruby_string(address)));
        }
    }
    let mut headers = Vec::new();
    for row in values.list("headers") {
        let [header, value] = row.as_slice() else {
            continue;
        };
        if headers.contains(&header) {
            return Err("List each header once.");
        }
        headers.push(header);
        let value = value.trim();
        if value.starts_with("->") {
            arguments.push(format!("{header}: {value}"));
        } else {
            arguments.push(format!("{header}: {}", ruby_string(value)));
        }
    }
    if arguments.is_empty() {
        return Err("Set at least one header.");
    }
    Ok(call("default", arguments))
}

fn mailer_callbacks_fields() -> Vec<OptionField> {
    let mut fields = vec![
        kind_field(
            &[
                "before_action",
                "after_action",
                "around_action",
                "before_deliver",
                "after_deliver",
                "around_deliver",
            ],
            "Around building each email, or around delivering it.",
        ),
        methods_field("The methods to run.", "set_recipient"),
    ];
    // Only the action callbacks take actions; the delivery ones run for
    // every email.
    fields.extend(only_except_fields().map(|field| {
        field.shown_when("kind", &["before_action", "after_action", "around_action"])
    }));
    fields.extend(condition_fields());
    fields
}

fn mailer_callbacks_code(values: &OptionValues) -> Code {
    callback_code(values, values.choice("kind").ends_with("_action"))
}

// Active Job

fn queue_fields() -> Vec<OptionField> {
    vec![
        kind_field(
            &["queue_as", "queue_with_priority"],
            "The queue the job goes to, or its priority.",
        ),
        OptionField::text(
            "queue",
            "Queue",
            "A queue name, or Ruby code that picks one.",
            "default",
        )
        .shown_when("kind", &["queue_as"]),
        OptionField::text(
            "priority",
            "Priority",
            "A number, or Ruby code that picks one.",
            "10",
        )
        .shown_when("kind", &["queue_with_priority"]),
    ]
}

fn queue_code(values: &OptionValues) -> Code {
    let kind = values.choice("kind");
    let value = if kind == "queue_as" {
        values.text("queue")
    } else {
        values.text("priority")
    }
    .trim_start_matches(':');
    if value.is_empty() {
        return Err(if kind == "queue_as" {
            "Enter the queue."
        } else {
            "Enter the priority."
        });
    }
    if kind == "queue_as" && is_identifier(value) {
        Ok(format!("{kind} :{value}"))
    } else if is_number(value) {
        Ok(format!("{kind} {value}"))
    } else {
        Ok(format!("{kind} {{ {value} }}"))
    }
}

fn exceptions_field() -> OptionField {
    OptionField::text(
        "exceptions",
        "Exceptions",
        "The exception classes to handle.",
        "Net::OpenTimeout",
    )
}

fn report_field() -> OptionField {
    OptionField::switch(
        "report",
        "Report",
        "Report the error to Rails.error.",
        false,
    )
}

fn exception_arguments(values: &OptionValues) -> Result<Vec<String>, &'static str> {
    let exceptions = constants(values.text("exceptions"), "Exceptions must be class names.")?;
    Ok(exceptions.into_iter().map(str::to_string).collect())
}

fn retry_on_fields() -> Vec<OptionField> {
    vec![
        exceptions_field(),
        OptionField::choice(
            "wait_kind",
            "Wait",
            "How long before each retry.",
            choices(&["3 seconds", "Polynomially longer", "Duration", "Lambda"]),
        ),
        OptionField::duration("wait_duration", "Duration", "The delay.", "5.seconds")
            .shown_when("wait_kind", &["Duration"]),
        OptionField::text(
            "wait",
            "Lambda",
            "Ruby code for a lambda that takes the attempt number.",
            "->(executions) { executions * 2 }",
        )
        .shown_when("wait_kind", &["Lambda"]),
        OptionField::choice(
            "attempts_kind",
            "Attempts",
            "How many times the job runs before the error is raised.",
            choices(&["5", "Custom", "Unlimited"]),
        ),
        OptionField::text(
            "attempts",
            "Custom attempts",
            "How many times the job runs.",
            "10",
        )
        .shown_when("attempts_kind", &["Custom"]),
        OptionField::text(
            "queue",
            "Queue",
            "The queue retries go to. Leave empty for the job's own.",
            "",
        ),
        OptionField::text(
            "priority",
            "Priority",
            "The priority of retries. Leave empty for the job's own.",
            "",
        ),
        report_field(),
    ]
}

fn retry_on_code(values: &OptionValues) -> Code {
    let mut arguments = exception_arguments(values)?;
    match values.choice("wait_kind") {
        "Polynomially longer" => arguments.push("wait: :polynomially_longer".to_string()),
        "Duration" => match values.text("wait_duration") {
            wait if is_duration(wait) => arguments.push(format!("wait: {wait}")),
            _ => return Err("The delay must be a whole number."),
        },
        "Lambda" => match values.text("wait") {
            "" => return Err("Enter the lambda."),
            wait => arguments.push(format!("wait: {}", lambda(wait))),
        },
        _ => {}
    }
    match values.choice("attempts_kind") {
        "Unlimited" => arguments.push("attempts: :unlimited".to_string()),
        "Custom" => match values.text("attempts") {
            attempts if is_number(attempts) => arguments.push(format!("attempts: {attempts}")),
            _ => return Err("Attempts must be a number."),
        },
        _ => {}
    }
    let queue = values.text("queue").trim_start_matches(':');
    if !queue.is_empty() {
        if !is_identifier(queue) {
            return Err("The queue must be a queue name.");
        }
        arguments.push(format!("queue: :{queue}"));
    }
    let priority = values.text("priority");
    if !priority.is_empty() {
        if !is_number(priority) {
            return Err("The priority must be a number.");
        }
        arguments.push(format!("priority: {priority}"));
    }
    if values.switch("report") {
        arguments.push("report: true".to_string());
    }
    Ok(call("retry_on", arguments))
}

fn discard_on_fields() -> Vec<OptionField> {
    vec![exceptions_field(), report_field()]
}

fn discard_on_code(values: &OptionValues) -> Code {
    let mut arguments = exception_arguments(values)?;
    if values.switch("report") {
        arguments.push("report: true".to_string());
    }
    Ok(call("discard_on", arguments))
}

fn job_callbacks_fields() -> Vec<OptionField> {
    let mut fields = vec![
        kind_field(
            &[
                "before_enqueue",
                "after_enqueue",
                "around_enqueue",
                "before_perform",
                "after_perform",
                "around_perform",
                "after_discard",
            ],
            "Around putting the job on its queue, around running it, or once it's discarded.",
        ),
        methods_field("The methods to run.", "log_start"),
    ];
    fields.extend(condition_fields());
    fields
}

fn job_callbacks_code(values: &OptionValues) -> Code {
    callback_code(values, false)
}

fn limits_concurrency_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "key",
            "Key",
            "Ruby code for a lambda that takes the job's arguments; jobs with the same key share the limit.",
            "->(contact) { contact.account }",
        ),
        OptionField::text(
            "to",
            "Limit",
            "How many such jobs may run at once. Leave empty for 1.",
            "1",
        ),
        OptionField::duration(
            "duration",
            "Duration",
            "How long the limit holds if a job never finishes. Leave empty for the default.",
            "5.minutes",
        ),
        OptionField::text(
            "group",
            "Group",
            "Lets jobs of different classes share the limit. Leave empty for this job's own.",
            "",
        ),
        OptionField::choice(
            "on_conflict",
            "On conflict",
            "Wait for a free slot, or drop the job.",
            choices(&["block", "discard"]),
        ),
    ]
}

fn limits_concurrency_code(values: &OptionValues) -> Code {
    let key = values.text("key");
    if key.is_empty() {
        return Err("Enter the key.");
    }
    let mut arguments = Vec::new();
    match values.text("to") {
        "" | "1" => {}
        to if is_number(to) => arguments.push(format!("to: {to}")),
        _ => return Err("The limit must be a whole number."),
    }
    arguments.push(format!("key: {key}"));
    let duration = values.text("duration");
    if !duration.is_empty() {
        if !is_duration(duration) {
            return Err("The duration must be a whole number.");
        }
        arguments.push(format!("duration: {duration}"));
    }
    let group = values.text("group");
    if !group.is_empty() {
        arguments.push(format!("group: {}", ruby_string(group)));
    }
    if values.choice("on_conflict") == "discard" {
        arguments.push("on_conflict: :discard".to_string());
    }
    Ok(call("limits_concurrency", arguments))
}

// Action Cable

fn identified_by_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "names",
        "Identifiers",
        "What identifies the connection.",
        "current_user",
    )]
}

fn identified_by_code(values: &OptionValues) -> Code {
    let names = names(
        values.text("names"),
        "Identifiers must be Ruby identifiers.",
    )?;
    Ok(call("identified_by", symbols(&names)))
}

fn cable_callbacks_fields() -> Vec<OptionField> {
    let mut fields = vec![
        kind_field(
            &[
                "before_subscribe",
                "after_subscribe",
                "before_unsubscribe",
                "after_unsubscribe",
                "before_command",
                "after_command",
                "around_command",
            ],
            "Channel subscription callbacks, or connection callbacks around each command.",
        ),
        methods_field("The methods to run.", "stream_updates"),
    ];
    fields.extend(condition_fields());
    fields
}

fn cable_callbacks_code(values: &OptionValues) -> Code {
    callback_code(values, false)
}

fn periodically_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "method",
            "Method",
            "The method to call while subscribed.",
            "transmit_progress",
        )
        .suggest(Source::Methods, false),
        OptionField::duration("every", "Every", "How often to call it.", "3.seconds"),
    ]
}

fn periodically_code(values: &OptionValues) -> Code {
    let method = names(
        values.text("method"),
        "The method must be a Ruby identifier.",
    )?;
    let every = values.text("every");
    if !is_duration(every) {
        return Err("The interval must be a whole number.");
    }
    Ok(format!(
        "periodically {}, every: {every}",
        symbols(&method).join(", ")
    ))
}

// Action Mailbox

fn mailbox_routing_fields() -> Vec<OptionField> {
    vec![
        OptionField::choice(
            "match",
            "Match",
            "Which emails go to the mailbox.",
            choices(&["Address", "Pattern", "All"]),
        ),
        OptionField::text(
            "address",
            "Address",
            "Emails sent to this address.",
            "replies@example.com",
        )
        .shown_when("match", &["Address"]),
        OptionField::text(
            "pattern",
            "Pattern",
            "A Ruby /regexp/ the recipients must match, or a lambda that takes the email.",
            "/^replies@/i",
        )
        .shown_when("match", &["Pattern"]),
        OptionField::text(
            "mailbox",
            "Mailbox",
            "The mailbox that processes the email.",
            "replies",
        )
        .suggest(Source::Mailboxes, false),
    ]
}

fn mailbox_routing_code(values: &OptionValues) -> Code {
    let mailbox = names(
        values.text("mailbox"),
        "The mailbox must be a name such as replies.",
    )?;
    let [mailbox] = mailbox.as_slice() else {
        return Err("Enter one mailbox.");
    };
    match values.choice("match") {
        "All" => Ok(format!("routing all: :{mailbox}")),
        "Pattern" => match values.text("pattern") {
            pattern if pattern.starts_with('/') || pattern.starts_with("->") => {
                Ok(format!("routing {pattern} => :{mailbox}"))
            }
            _ => Err("The pattern must be a /regexp/ or a lambda."),
        },
        _ => match values.text("address") {
            "" => Err("Enter the address."),
            address => Ok(format!("routing {} => :{mailbox}", ruby_string(address))),
        },
    }
}

fn mailbox_callbacks_fields() -> Vec<OptionField> {
    let mut fields = vec![
        kind_field(
            &["before_processing", "after_processing", "around_processing"],
            "When the methods run around processing each email.",
        ),
        methods_field("The methods to run.", "require_sender"),
    ];
    fields.extend(condition_fields());
    fields
}

fn mailbox_callbacks_code(values: &OptionValues) -> Code {
    callback_code(values, false)
}

// Routes

fn resources_fields() -> Vec<OptionField> {
    let mut fields = vec![
        kind_field(
            &["resources", "resource"],
            "Routes for a collection with ids, or for a single resource without ids.",
        ),
        OptionField::text("names", "Resources", "The resources to route to.", "posts")
            .suggest(Source::Tables, true),
    ];
    fields.extend(only_except_fields());
    fields.extend([
        OptionField::text(
            "controller",
            "Controller",
            "Leave empty for the controller named after the resource.",
            "",
        ),
        OptionField::text(
            "path",
            "Path",
            "The URL segment. Leave empty for the resource's name.",
            "",
        ),
        OptionField::text("concerns", "Concerns", "Route concerns to add.", ""),
        OptionField::switch(
            "shallow",
            "Shallow",
            "Leave the parent out of member routes of nested resources.",
            false,
        ),
        OptionField::switch(
            "nested",
            "Nested block",
            "Open a block for nested routes.",
            false,
        ),
    ]);
    fields
}

fn resources_code(values: &OptionValues) -> Code {
    let names = names(values.text("names"), "Resources must be Ruby identifiers.")?;
    let mut arguments = symbols(&names);
    arguments.extend(only_except(values)?);
    for key in ["controller", "path"] {
        let value = values.text(key);
        if !value.is_empty() {
            arguments.push(format!("{key}: {}", ruby_string(value)));
        }
    }
    let concerns = optional_names(
        values.text("concerns"),
        "Concerns must be Ruby identifiers.",
    )?;
    if !concerns.is_empty() {
        arguments.push(format!("concerns: {}", symbol_list(&concerns)));
    }
    if values.switch("shallow") {
        arguments.push("shallow: true".to_string());
    }
    let code = call(values.choice("kind"), arguments);
    if values.switch("nested") {
        Ok(block(code, ""))
    } else {
        Ok(code)
    }
}

fn namespace_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "name",
        "Namespace",
        "Sets the URL prefix, the controller module and the route name prefix.",
        "admin",
    )]
}

fn namespace_code(values: &OptionValues) -> Code {
    let name = names(
        values.text("name"),
        "The namespace must be a Ruby identifier.",
    )?;
    Ok(block(call("namespace", symbols(&name)), ""))
}

fn scope_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "path",
            "Path",
            "The URL prefix. Leave empty for none.",
            "/admin",
        ),
        OptionField::text(
            "module",
            "Module",
            "The controller module. Leave empty for none.",
            "admin",
        ),
        OptionField::text(
            "as",
            "Name prefix",
            "The route name prefix. Leave empty for none.",
            "admin",
        ),
    ]
}

fn scope_code(values: &OptionValues) -> Code {
    let mut arguments = Vec::new();
    let path = values.text("path");
    if !path.is_empty() {
        arguments.push(ruby_string(path));
    }
    for key in ["module", "as"] {
        let value = values.text(key);
        if !value.is_empty() {
            arguments.push(format!("{key}: {}", ruby_string(value)));
        }
    }
    if arguments.is_empty() {
        return Err("Set the path, the module or the name prefix.");
    }
    Ok(block(call("scope", arguments), ""))
}

fn root_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "to",
        "To",
        "The controller#action for /.",
        "posts#index",
    )]
}

fn endpoint(text: &str) -> Result<&str, &'static str> {
    match text.split_once('#') {
        Some((controller, action)) if !controller.is_empty() && is_identifier(action) => Ok(text),
        _ => Err("Enter controller#action, such as posts#index."),
    }
}

fn root_code(values: &OptionValues) -> Code {
    Ok(format!(
        "root {}",
        ruby_string(endpoint(values.text("to"))?)
    ))
}

fn route_fields() -> Vec<OptionField> {
    vec![
        OptionField::choice(
            "verb",
            "Verb",
            "The HTTP method, or match for several.",
            choices(&["get", "post", "patch", "put", "delete", "match"]),
        ),
        OptionField::text(
            "path",
            "Path",
            "The URL path, or an action name inside resources.",
            "photos/:id",
        ),
        OptionField::text(
            "to",
            "To",
            "The controller#action. Leave empty to infer it from the path.",
            "photos#show",
        ),
        OptionField::text(
            "as",
            "Name",
            "The route's name for its _path and _url helpers.",
            "photo",
        ),
        OptionField::choice(
            "on",
            "On",
            "Inside resources: a route for each record, or for the collection.",
            choices(&["None", "member", "collection"]),
        ),
    ]
    .into_iter()
    .chain(HTTP_METHODS.iter().map(|(method, title)| {
        OptionField::switch(
            method,
            title,
            "Match requests with this HTTP method.",
            matches!(*method, "get" | "post"),
        )
        .shown_when("verb", &["match"])
    }))
    .collect()
}

const HTTP_METHODS: [(&str, &str); 5] = [
    ("get", "GET"),
    ("post", "POST"),
    ("patch", "PATCH"),
    ("put", "PUT"),
    ("delete", "DELETE"),
];

fn route_code(values: &OptionValues) -> Code {
    let verb = values.choice("verb");
    let path = values.text("path");
    if path.is_empty() {
        return Err("Enter the path.");
    }
    let on = values.choice("on");
    let mut arguments = vec![if on != "None" && is_identifier(path) {
        format!(":{path}")
    } else {
        ruby_string(path)
    }];
    let to = values.text("to");
    if !to.is_empty() {
        arguments.push(format!("to: {}", ruby_string(endpoint(to)?)));
    }
    let name = optional_names(values.text("as"), "The name must be a Ruby identifier.")?;
    if let [name] = name.as_slice() {
        arguments.push(format!("as: :{name}"));
    }
    if on != "None" {
        arguments.push(format!("on: :{on}"));
    }
    if verb == "match" {
        let via = HTTP_METHODS
            .iter()
            .map(|(method, _)| *method)
            .filter(|method| values.switch(method))
            .collect::<Vec<_>>();
        if via.is_empty() {
            return Err("Turn on the HTTP methods match takes.");
        }
        arguments.push(format!("via: {}", symbol_list(&via)));
    }
    Ok(call(verb, arguments))
}

fn redirect_fields() -> Vec<OptionField> {
    vec![
        OptionField::text("path", "Path", "The old path.", "/stories"),
        OptionField::text(
            "target",
            "Target",
            "Where it redirects. Use %{name} for path segments.",
            "/articles",
        ),
        OptionField::choice(
            "status",
            "Status",
            "Permanent redirects are cached by browsers; 307 and 308 keep the request's method.",
            choices(&REDIRECT_STATUSES),
        ),
    ]
}

const REDIRECT_STATUSES: [&str; 5] = [
    "301 Moved Permanently",
    "302 Found",
    "303 See Other",
    "307 Temporary Redirect",
    "308 Permanent Redirect",
];

fn redirect_code(values: &OptionValues) -> Code {
    let path = values.text("path");
    let target = values.text("target");
    if path.is_empty() || target.is_empty() {
        return Err("Enter the path and the target.");
    }
    let mut redirect = vec![ruby_string(target)];
    // 301 is what redirect sends without a status.
    match values.choice("status").split_once(' ') {
        Some(("301", _)) | None => {}
        Some((code, _)) => redirect.push(format!("status: {code}")),
    }
    Ok(format!(
        "get {}, to: redirect({})",
        ruby_string(path),
        redirect.join(", ")
    ))
}

fn mount_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "app",
            "App",
            "The Rack app or engine.",
            "MissionControl::Jobs::Engine",
        ),
        OptionField::text("at", "Path", "Where it's mounted.", "/jobs"),
        OptionField::text(
            "as",
            "Name",
            "The name of its route helpers. Leave empty for the default.",
            "",
        ),
    ]
}

fn mount_code(values: &OptionValues) -> Code {
    let app = values.text("app");
    let at = values.text("at");
    if app.is_empty() || at.is_empty() {
        return Err("Enter the app and the path.");
    }
    let mut code = format!("mount {app} => {}", ruby_string(at));
    let name = optional_names(values.text("as"), "The name must be a Ruby identifier.")?;
    if let [name] = name.as_slice() {
        code.push_str(&format!(", as: :{name}"));
    }
    Ok(code)
}

fn concern_route_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "name",
            "Concern",
            "The name resources use in concerns:.",
            "commentable",
        ),
        OptionField::text(
            "routes",
            "Routes",
            "A route for the block. Leave empty for an empty block.",
            "resources :comments",
        ),
    ]
}

fn concern_route_code(values: &OptionValues) -> Code {
    let name = names(
        values.text("name"),
        "The concern must be a Ruby identifier.",
    )?;
    Ok(block(
        call("concern", symbols(&name)),
        values.text("routes"),
    ))
}

fn direct_fields() -> Vec<OptionField> {
    vec![
        OptionField::text("name", "Name", "The _url helper's name.", "homepage"),
        OptionField::text(
            "url",
            "URL",
            "Ruby code for the URL.",
            "\"https://rubyonrails.org\"",
        ),
    ]
}

fn direct_code(values: &OptionValues) -> Code {
    let name = names(values.text("name"), "The name must be a Ruby identifier.")?;
    let url = values.text("url");
    if url.is_empty() {
        return Err("Enter the URL.");
    }
    Ok(block(call("direct", symbols(&name)), url))
}

fn resolve_fields() -> Vec<OptionField> {
    vec![
        OptionField::text(
            "class",
            "Class",
            "The model polymorphic URLs are resolved for.",
            "Basket",
        ),
        OptionField::text(
            "route",
            "Route",
            "Ruby code for what to route to.",
            "route_for(:basket)",
        ),
    ]
}

fn resolve_code(values: &OptionValues) -> Code {
    let class = values.text("class");
    if !is_constant(class) {
        return Err("The class must be a class name.");
    }
    let route = values.text("route");
    if route.is_empty() {
        return Err("Enter the route.");
    }
    Ok(format!("resolve({}) {{ {route} }}", ruby_string(class)))
}

fn draw_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "name",
        "File",
        "Loads config/routes/<name>.rb.",
        "admin",
    )]
}

fn draw_code(values: &OptionValues) -> Code {
    let name = names(values.text("name"), "The file must be a Ruby identifier.")?;
    Ok(call("draw", symbols(&name)))
}

fn route_block_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "options",
        "Options",
        "Ruby options or an object with matches?(request).",
        "subdomain: \"api\"",
    )]
}

fn route_block_code(method: &'static str, values: &OptionValues) -> Code {
    let options = values.text("options");
    if options.is_empty() {
        return Err("Enter the options.");
    }
    Ok(block(format!("{method} {options}"), ""))
}

fn constraints_code(values: &OptionValues) -> Code {
    route_block_code("constraints", values)
}

fn defaults_code(values: &OptionValues) -> Code {
    route_block_code("defaults", values)
}

// Stimulus

/// A Stimulus target, value or class name, such as `output`.
fn is_javascript_name(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|character| character.is_ascii_lowercase())
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn javascript_names<'text>(
    text: &'text str,
    error: &'static str,
) -> Result<Vec<&'text str>, &'static str> {
    let names = text
        .split(|character: char| character.is_whitespace() || character == ',')
        .map(|name| name.trim_matches('"'))
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    if names.is_empty() || !names.iter().all(|name| is_javascript_name(name)) {
        return Err(error);
    }
    Ok(names)
}

fn javascript_name<'text>(
    text: &'text str,
    error: &'static str,
) -> Result<&'text str, &'static str> {
    match javascript_names(text, error)?.as_slice() {
        [name] => Ok(name),
        _ => Err(error),
    }
}

/// A controller identifier, such as `search-results`.
fn is_identifier_name(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|character| character.is_ascii_lowercase())
        && text.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '-'
                || character == '_'
        })
}

/// The property name Stimulus makes from a controller identifier, the way
/// its own `camelize` does.
fn camelize(identifier: &str) -> String {
    let mut name = String::new();
    let mut characters = identifier.chars().peekable();
    while let Some(character) = characters.next() {
        if matches!(character, '-' | '_')
            && let Some(next) = characters.peek()
            && (next.is_ascii_lowercase() || next.is_ascii_digit())
        {
            name.push(next.to_ascii_uppercase());
            characters.next();
        } else {
            name.push(character);
        }
    }
    name
}

fn string_list(names: &[&str]) -> String {
    let names = names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>();
    format!("[ {} ]", names.join(", "))
}

fn method(signature: String) -> String {
    format!("{signature} {{\n}}")
}

fn targets_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "names",
        "Targets",
        "The target names, each read with this.nameTarget.",
        "name output",
    )]
}

fn targets_code(values: &OptionValues) -> Code {
    let names = javascript_names(
        values.text("names"),
        "Targets must be names such as output.",
    )?;
    Ok(format!("static targets = {}", string_list(&names)))
}

const VALUE_TYPES: [&str; 5] = ["String", "Number", "Boolean", "Array", "Object"];

fn values_fields() -> Vec<OptionField> {
    vec![OptionField::list(
        "values",
        "Values",
        "Each is read in the controller as this.nameValue. The default is used when the attribute is missing; leave it empty for the type's own.",
        "Add Value",
        vec![
            ListColumn::Text {
                placeholder: "name",
            },
            ListColumn::Choice {
                choices: choices(&VALUE_TYPES),
            },
            ListColumn::Text {
                placeholder: "default",
            },
        ],
    )]
}

fn values_code(values: &OptionValues) -> Code {
    let entries = values
        .list("values")
        .iter()
        .map(|row| match row.as_slice() {
            [name, value_type, default] => value_entry(name, value_type, default),
            _ => Err("Each value needs a name, a type and a default."),
        })
        .collect::<Result<Vec<_>, _>>()?;
    match entries.as_slice() {
        [] => Err("Add at least one value."),
        [entry] => Ok(format!("static values = {{ {entry} }}")),
        entries => Ok(format!(
            "static values = {{\n  {}\n}}",
            entries.join(",\n  ")
        )),
    }
}

/// One entry of `static values`, such as `url: String`.
fn value_entry(name: &str, value_type: &str, default: &str) -> Code {
    let name = javascript_name(name, "Value names must be names such as url.")?;
    if !VALUE_TYPES.contains(&value_type) {
        return Err("Pick a type for each value.");
    }
    if default.is_empty() {
        return Ok(format!("{name}: {value_type}"));
    }
    let default = match value_type {
        "String" if default.starts_with(['"', '\'']) => default.to_string(),
        "String" => format!("\"{}\"", default.replace('\\', "\\\\").replace('"', "\\\"")),
        "Number" if default.parse::<f64>().is_ok() => default.to_string(),
        "Number" => return Err("The default must be a number, such as 5000."),
        "Boolean" if matches!(default, "true" | "false") => default.to_string(),
        "Boolean" => return Err("The default must be true or false."),
        "Array" if default.starts_with('[') && default.ends_with(']') => default.to_string(),
        "Array" => return Err("The default must be an array, such as [1, 2]."),
        "Object" if default.starts_with('{') && default.ends_with('}') => default.to_string(),
        _ => return Err("The default must be an object, such as { open: true }."),
    };
    Ok(format!(
        "{name}: {{ type: {value_type}, default: {default} }}"
    ))
}

fn classes_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "names",
        "Classes",
        "The logical class names, each read with this.nameClass.",
        "loading active",
    )]
}

fn classes_code(values: &OptionValues) -> Code {
    let names = javascript_names(
        values.text("names"),
        "Classes must be names such as loading.",
    )?;
    Ok(format!("static classes = {}", string_list(&names)))
}

fn outlets_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "identifiers",
        "Outlets",
        "Identifiers of other controllers.",
        "search-results",
    )]
}

fn outlets_code(values: &OptionValues) -> Code {
    let identifiers = values
        .text("identifiers")
        .split(|character: char| character.is_whitespace() || character == ',')
        .map(|identifier| identifier.trim_matches('"'))
        .filter(|identifier| !identifier.is_empty())
        .collect::<Vec<_>>();
    if identifiers.is_empty()
        || !identifiers
            .iter()
            .all(|identifier| is_identifier_name(identifier))
    {
        return Err("Outlets must be controller identifiers such as search-results.");
    }
    Ok(format!("static outlets = {}", string_list(&identifiers)))
}

fn lifecycle_fields() -> Vec<OptionField> {
    vec![
        OptionField::switch(
            "initialize",
            "initialize()",
            "Runs once, when the controller is first created.",
            false,
        ),
        OptionField::switch(
            "connect",
            "connect()",
            "Runs each time the controller's element enters the page.",
            true,
        ),
        OptionField::switch(
            "disconnect",
            "disconnect()",
            "Runs each time the element leaves the page.",
            false,
        ),
    ]
}

fn lifecycle_code(values: &OptionValues) -> Code {
    let methods = ["initialize", "connect", "disconnect"]
        .into_iter()
        .filter(|name| values.switch(name))
        .map(|name| method(format!("{name}()")))
        .collect::<Vec<_>>();
    if methods.is_empty() {
        return Err("Turn on at least one callback.");
    }
    Ok(methods.join("\n\n"))
}

fn connection_fields(
    name_key: &'static str,
    name_title: &'static str,
    name_description: &'static str,
    placeholder: &'static str,
) -> Vec<OptionField> {
    vec![
        OptionField::text(name_key, name_title, name_description, placeholder),
        OptionField::switch(
            "connected",
            "Connected",
            "Runs when one is added to the page.",
            true,
        ),
        OptionField::switch(
            "disconnected",
            "Disconnected",
            "Runs when one is removed from the page.",
            true,
        ),
    ]
}

fn connection_callbacks(values: &OptionValues, prefix: &str, parameters: &str) -> Code {
    let methods = [("connected", "Connected"), ("disconnected", "Disconnected")]
        .into_iter()
        .filter(|(key, _)| values.switch(key))
        .map(|(_, suffix)| method(format!("{prefix}{suffix}({parameters})")))
        .collect::<Vec<_>>();
    if methods.is_empty() {
        return Err("Turn on at least one callback.");
    }
    Ok(methods.join("\n\n"))
}

fn target_callbacks_fields() -> Vec<OptionField> {
    connection_fields("target", "Target", "A target in static targets.", "item")
}

fn target_callbacks_code(values: &OptionValues) -> Code {
    let target = javascript_name(
        values.text("target"),
        "Enter one target name, such as item.",
    )?;
    connection_callbacks(values, &format!("{target}Target"), "element")
}

fn value_changed_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "value",
        "Value",
        "A value in static values.",
        "url",
    )]
}

fn value_changed_code(values: &OptionValues) -> Code {
    let value = javascript_name(values.text("value"), "Enter one value name, such as url.")?;
    Ok(method(format!("{value}ValueChanged(value, previousValue)")))
}

fn outlet_callbacks_fields() -> Vec<OptionField> {
    connection_fields(
        "outlet",
        "Outlet",
        "An identifier in static outlets.",
        "search-results",
    )
}

fn outlet_callbacks_code(values: &OptionValues) -> Code {
    let outlet = values.text("outlet").trim_matches('"');
    if !is_identifier_name(outlet) {
        return Err("Enter one outlet identifier, such as search-results.");
    }
    let name = camelize(outlet);
    if name.contains(['-', '_']) {
        return Err(
            "Callbacks of namespaced outlets can't be named; use the outlet's identifier without --.",
        );
    }
    connection_callbacks(values, &format!("{name}Outlet"), "outlet, element")
}

fn action_fields() -> Vec<OptionField> {
    vec![OptionField::text(
        "name",
        "Method",
        "The method a data-action in the view calls, such as click->toggle#toggle.",
        "toggle",
    )]
}

fn action_code(values: &OptionValues) -> Code {
    let name = javascript_name(
        values.text("name"),
        "Enter one method name, such as toggle.",
    )?;
    Ok(method(format!("{name}(event)")))
}

fn loading_fields() -> Vec<OptionField> {
    vec![
        OptionField::switch(
            "should_load",
            "shouldLoad",
            "Decides whether the controller is registered at all.",
            true,
        ),
        OptionField::switch(
            "after_load",
            "afterLoad",
            "Runs once, right after the controller is registered.",
            false,
        ),
    ]
}

fn loading_code(values: &OptionValues) -> Code {
    let mut methods = Vec::new();
    if values.switch("should_load") {
        methods.push("static get shouldLoad() {\n  return true\n}".to_string());
    }
    if values.switch("after_load") {
        methods.push(method(
            "static afterLoad(identifier, application)".to_string(),
        ));
    }
    if methods.is_empty() {
        return Err("Turn on at least one.");
    }
    Ok(methods.join("\n\n"))
}

pub(crate) static DECLARATIONS: &[Declaration] = &[
    Declaration {
        label: "Ruby Attribute Accessors",
        title: "Insert Attribute Accessors",
        description: "Adds attr_accessor, attr_reader or attr_writer at the cursor.",
        documentation: "https://docs.ruby-lang.org/en/master/Module.html#method-i-attr_accessor",
        fields: attribute_accessors_fields,
        build: attribute_accessors_code,
    },
    Declaration {
        label: "Ruby Include Module",
        title: "Insert Include Module",
        description: "Adds include, extend or prepend at the cursor.",
        documentation: "https://docs.ruby-lang.org/en/master/Module.html#method-i-include",
        fields: module_inclusion_fields,
        build: module_inclusion_code,
    },
    Declaration {
        label: "Ruby Alias Method",
        title: "Insert Alias Method",
        description: "Adds alias_method at the cursor.",
        documentation: "https://docs.ruby-lang.org/en/master/Module.html#method-i-alias_method",
        fields: alias_fields,
        build: alias_method_code,
    },
    Declaration {
        label: "Ruby Visibility",
        title: "Insert Visibility",
        description: "Adds private, protected, public or a related declaration at the cursor.",
        documentation: "https://docs.ruby-lang.org/en/master/Module.html#method-i-private",
        fields: visibility_fields,
        build: visibility_code,
    },
    Declaration {
        label: "Active Support Delegate",
        title: "Insert Delegate",
        description: "Adds an Active Support delegate at the cursor.",
        documentation: "classes/Module.html#method-i-delegate",
        fields: delegate_fields,
        build: delegate_code,
    },
    Declaration {
        label: "Active Support Delegate Missing To",
        title: "Insert Delegate Missing To",
        description: "Adds an Active Support delegate_missing_to at the cursor.",
        documentation: "classes/Module.html#method-i-delegate_missing_to",
        fields: delegate_missing_to_fields,
        build: delegate_missing_to_code,
    },
    Declaration {
        label: "Active Support Class Attribute",
        title: "Insert Class Attribute",
        description: "Adds an Active Support class_attribute at the cursor.",
        documentation: "classes/Class.html#method-i-class_attribute",
        fields: class_attribute_fields,
        build: class_attribute_code,
    },
    Declaration {
        label: "Active Support Module Attribute",
        title: "Insert Module Attribute",
        description: "Adds an Active Support mattr_accessor or a related declaration at the cursor.",
        documentation: "classes/Module.html#method-i-mattr_accessor",
        fields: module_attribute_fields,
        build: module_attribute_code,
    },
    Declaration {
        label: "Active Support Concern",
        title: "Insert Concern",
        description: "Makes the module an Active Support concern, with the blocks you pick.",
        documentation: "classes/ActiveSupport/Concern.html",
        fields: concern_fields,
        build: concern_code,
    },
    Declaration {
        label: "Active Support Define Callbacks",
        title: "Insert Define Callbacks",
        description: "Adds Active Support define_callbacks, set_callback or skip_callback at the cursor.",
        documentation: "classes/ActiveSupport/Callbacks/ClassMethods.html",
        fields: callbacks_fields,
        build: callbacks_code,
    },
    Declaration {
        label: "Active Support Rescue From",
        title: "Insert Rescue From",
        description: "Adds rescue_from at the cursor, for controllers, jobs, mailers, channels and mailboxes.",
        documentation: "classes/ActiveSupport/Rescuable/ClassMethods.html#method-i-rescue_from",
        fields: rescue_from_fields,
        build: rescue_from_code,
    },
    Declaration {
        label: "Active Support Current Attributes",
        title: "Insert Current Attributes",
        description: "Adds an attribute or a reset callback to an ActiveSupport::CurrentAttributes class.",
        documentation: "classes/ActiveSupport/CurrentAttributes.html",
        fields: current_attributes_fields,
        build: current_attributes_code,
    },
    Declaration {
        label: "Active Support Deprecate",
        title: "Insert Deprecate",
        description: "Adds an Active Support deprecate at the cursor.",
        documentation: "classes/Module.html#method-i-deprecate",
        fields: deprecate_fields,
        build: deprecate_code,
    },
    Declaration {
        label: "Active Support With Options",
        title: "Insert With Options",
        description: "Adds a with_options block whose declarations share options.",
        documentation: "classes/Object.html#method-i-with_options",
        fields: with_options_fields,
        build: with_options_code,
    },
    Declaration {
        label: "Active Record Table Name",
        title: "Insert Table Name",
        description: "Sets the table an Active Record model uses.",
        documentation: "classes/ActiveRecord/ModelSchema.html",
        fields: table_name_fields,
        build: table_name_code,
    },
    Declaration {
        label: "Active Record Primary Key",
        title: "Insert Primary Key",
        description: "Sets an Active Record model's primary key, composite if you name several columns.",
        documentation: "classes/ActiveRecord/AttributeMethods/PrimaryKey/ClassMethods.html",
        fields: primary_key_fields,
        build: primary_key_code,
    },
    Declaration {
        label: "Active Record Ignored Columns",
        title: "Insert Ignored Columns",
        description: "Makes an Active Record model ignore columns.",
        documentation: "classes/ActiveRecord/ModelSchema.html",
        fields: ignored_columns_fields,
        build: ignored_columns_code,
    },
    Declaration {
        label: "Active Record Abstract Class",
        title: "Insert Abstract Class",
        description: "Makes an Active Record class abstract, connected to the databases you name.",
        documentation: "classes/ActiveRecord/ConnectionHandling.html#method-i-connects_to",
        fields: abstract_class_fields,
        build: abstract_class_code,
    },
    Declaration {
        label: "Active Record Inheritance Column",
        title: "Insert Inheritance Column",
        description: "Sets the column single table inheritance stores the class name in.",
        documentation: "classes/ActiveRecord/ModelSchema.html",
        fields: inheritance_column_fields,
        build: inheritance_column_code,
    },
    Declaration {
        label: "Active Record Implicit Order Column",
        title: "Insert Implicit Order Column",
        description: "Sets the column first, last and other unordered queries sort by.",
        documentation: "classes/ActiveRecord/ModelSchema.html",
        fields: implicit_order_column_fields,
        build: implicit_order_column_code,
    },
    Declaration {
        label: "Active Record Locking Column",
        title: "Insert Locking Column",
        description: "Sets the column optimistic locking counts versions in.",
        documentation: "classes/ActiveRecord/Locking/Optimistic.html",
        fields: locking_column_fields,
        build: locking_column_code,
    },
    Declaration {
        label: "Active Record Strict Loading by Default",
        title: "Insert Strict Loading by Default",
        description: "Makes the model's records raise when an association loads lazily.",
        documentation: "classes/ActiveRecord/Core.html",
        fields: no_fields,
        build: strict_loading_code,
    },
    Declaration {
        label: "Active Record Readonly Attributes",
        title: "Insert Readonly Attributes",
        description: "Adds an Active Record attr_readonly at the cursor.",
        documentation: "classes/ActiveRecord/ReadonlyAttributes/ClassMethods.html",
        fields: readonly_attributes_fields,
        build: readonly_attributes_code,
    },
    Declaration {
        label: "Active Record Alias Attribute",
        title: "Insert Alias Attribute",
        description: "Adds alias_attribute at the cursor.",
        documentation: "classes/ActiveModel/AttributeMethods/ClassMethods.html#method-i-alias_attribute",
        fields: alias_fields,
        build: alias_attribute_code,
    },
    Declaration {
        label: "Active Record Filter Attributes",
        title: "Insert Filter Attributes",
        description: "Hides attributes when an Active Record model's records are inspected.",
        documentation: "classes/ActiveRecord/Core/ClassMethods.html",
        fields: filter_attributes_fields,
        build: filter_attributes_code,
    },
    Declaration {
        label: "Active Model Module",
        title: "Insert Module",
        description: "Includes or extends an Active Model module.",
        documentation: "classes/ActiveModel.html",
        fields: active_model_module_fields,
        build: active_model_module_code,
    },
    Declaration {
        label: "Active Model Attribute Methods",
        title: "Insert Attribute Methods",
        description: "Adds an Active Model attribute method pattern, or defines the methods.",
        documentation: "classes/ActiveModel/AttributeMethods.html",
        fields: attribute_methods_fields,
        build: attribute_methods_code,
    },
    Declaration {
        label: "Action Controller Callback",
        title: "Insert Callback",
        description: "Adds before_action or a related callback at the cursor.",
        documentation: "classes/AbstractController/Callbacks/ClassMethods.html",
        fields: controller_callbacks_fields,
        build: controller_callbacks_code,
    },
    Declaration {
        label: "Action Controller Allow Unauthenticated Access",
        title: "Insert Allow Unauthenticated Access",
        description: "Lets visitors who haven't signed in reach the controller's actions, with the authentication Rails generates.",
        documentation: "https://guides.rubyonrails.org/security.html#authentication",
        fields: allow_unauthenticated_access_fields,
        build: allow_unauthenticated_access_code,
    },
    Declaration {
        label: "Action Controller Forgery Protection",
        title: "Insert Forgery Protection",
        description: "Adds protect_from_forgery or skip_forgery_protection at the cursor.",
        documentation: "classes/ActionController/RequestForgeryProtection/ClassMethods.html",
        fields: forgery_protection_fields,
        build: forgery_protection_code,
    },
    Declaration {
        label: "Action Controller Helper Method",
        title: "Insert Helper Method",
        description: "Lets views call controller methods.",
        documentation: "classes/AbstractController/Helpers/ClassMethods.html#method-i-helper_method",
        fields: helper_method_fields,
        build: helper_method_code,
    },
    Declaration {
        label: "Action Controller Helper",
        title: "Insert Helper",
        description: "Adds helper or clear_helpers at the cursor, in a controller or a mailer.",
        documentation: "classes/AbstractController/Helpers/ClassMethods.html#method-i-helper",
        fields: helper_fields,
        build: helper_code,
    },
    Declaration {
        label: "Action Controller Layout",
        title: "Insert Layout",
        description: "Sets the layout of a controller's or a mailer's views.",
        documentation: "classes/ActionView/Layouts/ClassMethods.html#method-i-layout",
        fields: layout_fields,
        build: layout_code,
    },
    Declaration {
        label: "Action Controller HTTP Basic Authentication",
        title: "Insert HTTP Basic Authentication",
        description: "Adds http_basic_authenticate_with at the cursor.",
        documentation: "classes/ActionController/HttpAuthentication/Basic/ControllerMethods/ClassMethods.html",
        fields: basic_authentication_fields,
        build: basic_authentication_code,
    },
    Declaration {
        label: "Action Controller Rate Limit",
        title: "Insert Rate Limit",
        description: "Adds rate_limit at the cursor.",
        documentation: "classes/ActionController/RateLimiting/ClassMethods.html",
        fields: rate_limit_fields,
        build: rate_limit_code,
    },
    Declaration {
        label: "Action Controller Allow Browser",
        title: "Insert Allow Browser",
        description: "Adds allow_browser at the cursor.",
        documentation: "classes/ActionController/AllowBrowser/ClassMethods.html",
        fields: allow_browser_fields,
        build: allow_browser_code,
    },
    Declaration {
        label: "Action Controller Wrap Parameters",
        title: "Insert Wrap Parameters",
        description: "Adds wrap_parameters at the cursor.",
        documentation: "classes/ActionController/ParamsWrapper.html",
        fields: wrap_parameters_fields,
        build: wrap_parameters_code,
    },
    Declaration {
        label: "Action Controller Flash Types",
        title: "Insert Flash Types",
        description: "Adds add_flash_types at the cursor.",
        documentation: "classes/ActionController/Flash/ClassMethods.html",
        fields: flash_types_fields,
        build: flash_types_code,
    },
    Declaration {
        label: "Action Controller Default Form Builder",
        title: "Insert Default Form Builder",
        description: "Adds default_form_builder at the cursor.",
        documentation: "classes/ActionController/FormBuilder/ClassMethods.html",
        fields: form_builder_fields,
        build: form_builder_code,
    },
    Declaration {
        label: "Action Controller Content Security Policy",
        title: "Insert Content Security Policy",
        description: "Changes or turns off the content security policy for a controller's actions.",
        documentation: "classes/ActionController/ContentSecurityPolicy/ClassMethods.html",
        fields: content_security_policy_fields,
        build: content_security_policy_code,
    },
    Declaration {
        label: "Action Controller Permissions Policy",
        title: "Insert Permissions Policy",
        description: "Changes or turns off the permissions policy for a controller's actions.",
        documentation: "classes/ActionController/PermissionsPolicy/ClassMethods.html",
        fields: permissions_policy_fields,
        build: permissions_policy_code,
    },
    Declaration {
        label: "Action Controller ETag",
        title: "Insert ETag",
        description: "Adds etag at the cursor.",
        documentation: "classes/ActionController/ConditionalGet/ClassMethods.html",
        fields: etag_fields,
        build: etag_code,
    },
    Declaration {
        label: "Importmap Stale When Importmap Changes",
        title: "Insert Stale When Importmap Changes",
        description: "Makes cached pages stale when the importmap changes.",
        documentation: "https://github.com/rails/importmap-rails",
        fields: no_fields,
        build: stale_when_importmap_changes_code,
    },
    Declaration {
        label: "Importmap Pin",
        title: "Insert Pin",
        description: "Pins a JavaScript module, which the app's JavaScript can then import by name.",
        documentation: "https://github.com/rails/importmap-rails",
        fields: pin_fields,
        build: pin_code,
    },
    Declaration {
        label: "Importmap Pin All From",
        title: "Insert Pin All From",
        description: "Pins every module in a folder, such as the Stimulus controllers.",
        documentation: "https://github.com/rails/importmap-rails",
        fields: pin_all_from_fields,
        build: pin_all_from_code,
    },
    Declaration {
        label: "Action Mailer Default",
        title: "Insert Default",
        description: "Adds default headers for a mailer's emails.",
        documentation: "classes/ActionMailer/Base.html",
        fields: mailer_default_fields,
        build: mailer_default_code,
    },
    Declaration {
        label: "Action Mailer Callback",
        title: "Insert Callback",
        description: "Adds a mailer action or delivery callback at the cursor.",
        documentation: "classes/ActionMailer/Callbacks/ClassMethods.html",
        fields: mailer_callbacks_fields,
        build: mailer_callbacks_code,
    },
    Declaration {
        label: "Active Job Queue",
        title: "Insert Queue",
        description: "Adds queue_as or queue_with_priority at the cursor.",
        documentation: "classes/ActiveJob/QueueName/ClassMethods.html",
        fields: queue_fields,
        build: queue_code,
    },
    Declaration {
        label: "Active Job Retry On",
        title: "Insert Retry On",
        description: "Adds retry_on at the cursor.",
        documentation: "classes/ActiveJob/Exceptions/ClassMethods.html#method-i-retry_on",
        fields: retry_on_fields,
        build: retry_on_code,
    },
    Declaration {
        label: "Active Job Discard On",
        title: "Insert Discard On",
        description: "Adds discard_on at the cursor.",
        documentation: "classes/ActiveJob/Exceptions/ClassMethods.html#method-i-discard_on",
        fields: discard_on_fields,
        build: discard_on_code,
    },
    Declaration {
        label: "Active Job Callback",
        title: "Insert Callback",
        description: "Adds an Active Job callback at the cursor.",
        documentation: "classes/ActiveJob/Callbacks/ClassMethods.html",
        fields: job_callbacks_fields,
        build: job_callbacks_code,
    },
    Declaration {
        label: "Solid Queue Limits Concurrency",
        title: "Insert Limits Concurrency",
        description: "Adds Solid Queue's limits_concurrency at the cursor.",
        documentation: "https://github.com/rails/solid_queue#concurrency-controls",
        fields: limits_concurrency_fields,
        build: limits_concurrency_code,
    },
    Declaration {
        label: "Action Cable Identified By",
        title: "Insert Identified By",
        description: "Adds identified_by to an Action Cable connection.",
        documentation: "classes/ActionCable/Connection/Identification/ClassMethods.html",
        fields: identified_by_fields,
        build: identified_by_code,
    },
    Declaration {
        label: "Action Cable Callback",
        title: "Insert Callback",
        description: "Adds an Action Cable channel or connection callback at the cursor.",
        documentation: "classes/ActionCable/Channel/Callbacks/ClassMethods.html",
        fields: cable_callbacks_fields,
        build: cable_callbacks_code,
    },
    Declaration {
        label: "Action Cable Periodically",
        title: "Insert Periodically",
        description: "Adds periodically to an Action Cable channel.",
        documentation: "classes/ActionCable/Channel/PeriodicTimers/ClassMethods.html",
        fields: periodically_fields,
        build: periodically_code,
    },
    Declaration {
        label: "Action Mailbox Routing",
        title: "Insert Routing",
        description: "Routes incoming emails to a mailbox.",
        documentation: "classes/ActionMailbox/Routing/ClassMethods.html",
        fields: mailbox_routing_fields,
        build: mailbox_routing_code,
    },
    Declaration {
        label: "Action Mailbox Callback",
        title: "Insert Callback",
        description: "Adds an Action Mailbox processing callback at the cursor.",
        documentation: "classes/ActionMailbox/Callbacks/ClassMethods.html",
        fields: mailbox_callbacks_fields,
        build: mailbox_callbacks_code,
    },
    Declaration {
        label: "Routes Resources",
        title: "Insert Resources",
        description: "Adds resources or resource to the routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Resources.html",
        fields: resources_fields,
        build: resources_code,
    },
    Declaration {
        label: "Routes Namespace",
        title: "Insert Namespace",
        description: "Adds a namespace block to the routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Scoping.html#method-i-namespace",
        fields: namespace_fields,
        build: namespace_code,
    },
    Declaration {
        label: "Routes Scope",
        title: "Insert Scope",
        description: "Adds a scope block to the routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Scoping.html#method-i-scope",
        fields: scope_fields,
        build: scope_code,
    },
    Declaration {
        label: "Routes Root",
        title: "Insert Root",
        description: "Sets the route for /.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Resources.html#method-i-root",
        fields: root_fields,
        build: root_code,
    },
    Declaration {
        label: "Routes Route",
        title: "Insert Route",
        description: "Adds a get, post, patch, put, delete or match route.",
        documentation: "classes/ActionDispatch/Routing/Mapper/HttpHelpers.html",
        fields: route_fields,
        build: route_code,
    },
    Declaration {
        label: "Routes Redirect",
        title: "Insert Redirect",
        description: "Adds a route that redirects to another path.",
        documentation: "classes/ActionDispatch/Routing/Redirection.html",
        fields: redirect_fields,
        build: redirect_code,
    },
    Declaration {
        label: "Routes Mount",
        title: "Insert Mount",
        description: "Mounts a Rack app or an engine in the routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Base.html#method-i-mount",
        fields: mount_fields,
        build: mount_code,
    },
    Declaration {
        label: "Routes Concern",
        title: "Insert Concern",
        description: "Adds a concern that resources can share.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Concerns.html",
        fields: concern_route_fields,
        build: concern_route_code,
    },
    Declaration {
        label: "Routes Direct",
        title: "Insert Direct",
        description: "Adds a custom URL helper to the routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/CustomUrls.html#method-i-direct",
        fields: direct_fields,
        build: direct_code,
    },
    Declaration {
        label: "Routes Resolve",
        title: "Insert Resolve",
        description: "Changes the route polymorphic URLs use for a model.",
        documentation: "classes/ActionDispatch/Routing/Mapper/CustomUrls.html#method-i-resolve",
        fields: resolve_fields,
        build: resolve_code,
    },
    Declaration {
        label: "Routes Draw",
        title: "Insert Draw",
        description: "Loads routes from a file in config/routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Resources.html#method-i-draw",
        fields: draw_fields,
        build: draw_code,
    },
    Declaration {
        label: "Routes Constraints",
        title: "Insert Constraints",
        description: "Adds a constraints block to the routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Scoping.html#method-i-constraints",
        fields: route_block_fields,
        build: constraints_code,
    },
    Declaration {
        label: "Routes Defaults",
        title: "Insert Defaults",
        description: "Adds a defaults block to the routes.",
        documentation: "classes/ActionDispatch/Routing/Mapper/Scoping.html#method-i-defaults",
        fields: route_block_fields,
        build: defaults_code,
    },
    Declaration {
        label: "Stimulus Targets",
        title: "Insert Targets",
        description: "Adds static targets. A controller has one; add names to an existing one instead.",
        documentation: "https://stimulus.hotwired.dev/reference/targets",
        fields: targets_fields,
        build: targets_code,
    },
    Declaration {
        label: "Stimulus Values",
        title: "Insert Values",
        description: "Adds static values. A controller has one; add values to an existing one instead.",
        documentation: "https://stimulus.hotwired.dev/reference/values",
        fields: values_fields,
        build: values_code,
    },
    Declaration {
        label: "Stimulus Classes",
        title: "Insert Classes",
        description: "Adds static classes. A controller has one; add names to an existing one instead.",
        documentation: "https://stimulus.hotwired.dev/reference/css-classes",
        fields: classes_fields,
        build: classes_code,
    },
    Declaration {
        label: "Stimulus Outlets",
        title: "Insert Outlets",
        description: "Adds static outlets. A controller has one; add identifiers to an existing one instead.",
        documentation: "https://stimulus.hotwired.dev/reference/outlets",
        fields: outlets_fields,
        build: outlets_code,
    },
    Declaration {
        label: "Stimulus Lifecycle Callbacks",
        title: "Insert Lifecycle Callbacks",
        description: "Adds initialize, connect or disconnect to the controller.",
        documentation: "https://stimulus.hotwired.dev/reference/lifecycle-callbacks",
        fields: lifecycle_fields,
        build: lifecycle_code,
    },
    Declaration {
        label: "Stimulus Target Callbacks",
        title: "Insert Target Callbacks",
        description: "Adds methods that run when a target is added or removed.",
        documentation: "https://stimulus.hotwired.dev/reference/targets#connected-and-disconnected-callbacks",
        fields: target_callbacks_fields,
        build: target_callbacks_code,
    },
    Declaration {
        label: "Stimulus Value Changed Callback",
        title: "Insert Value Changed Callback",
        description: "Adds a method that runs when a value changes.",
        documentation: "https://stimulus.hotwired.dev/reference/values#change-callbacks",
        fields: value_changed_fields,
        build: value_changed_code,
    },
    Declaration {
        label: "Stimulus Outlet Callbacks",
        title: "Insert Outlet Callbacks",
        description: "Adds methods that run when an outlet is added or removed.",
        documentation: "https://stimulus.hotwired.dev/reference/outlets#outlet-callbacks",
        fields: outlet_callbacks_fields,
        build: outlet_callbacks_code,
    },
    Declaration {
        label: "Stimulus Action",
        title: "Insert Action",
        description: "Adds a method for a data-action in the view to call.",
        documentation: "https://stimulus.hotwired.dev/reference/actions",
        fields: action_fields,
        build: action_code,
    },
    Declaration {
        label: "Stimulus Loading Callbacks",
        title: "Insert Loading Callbacks",
        description: "Adds static shouldLoad or afterLoad to the controller.",
        documentation: "https://stimulus.hotwired.dev/reference/controllers#registering-controllers-manually",
        fields: loading_fields,
        build: loading_code,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options_dialog::OptionValue;

    fn values(entries: &[(&'static str, OptionValue)]) -> OptionValues {
        OptionValues(entries.to_vec())
    }

    fn text(key: &'static str, text: &str) -> (&'static str, OptionValue) {
        (key, OptionValue::Text(text.to_string()))
    }

    fn choice(key: &'static str, choice: &str) -> (&'static str, OptionValue) {
        (key, OptionValue::Choice(choice.to_string()))
    }

    fn switch(key: &'static str, on: bool) -> (&'static str, OptionValue) {
        (key, OptionValue::Switch(on))
    }

    fn pairs(key: &'static str, rows: &[[&str; 2]]) -> (&'static str, OptionValue) {
        (
            key,
            OptionValue::List(
                rows.iter()
                    .map(|row| row.iter().map(|cell| cell.to_string()).collect())
                    .collect(),
            ),
        )
    }

    #[test]
    fn test_place_of() {
        assert_eq!(
            place_of("app/models/concerns/publishable.rb"),
            Some(Place::Model)
        );
        assert_eq!(
            place_of("blog/app/controllers/concerns/authentication.rb"),
            Some(Place::Controller)
        );
        assert_eq!(place_of("config/routes.rb"), Some(Place::Routes));
        assert_eq!(place_of("config/routes/admin.rb"), Some(Place::Routes));
        assert_eq!(place_of("config/importmap.rb"), Some(Place::Importmap));
        assert_eq!(places("Importmap Pin"), &[Place::Importmap]);
        assert_eq!(
            places("Importmap Stale When Importmap Changes"),
            &[Place::Controller]
        );
        assert_eq!(place_of("config/puma.rb"), Some(Place::Config));
        assert_eq!(
            place_of("config/initializers/inflections.rb"),
            Some(Place::Config)
        );
        assert_eq!(
            place_of("app/javascript/controllers/hello_controller.js"),
            Some(Place::Stimulus)
        );
        assert_eq!(place_of("app/models/post.rb"), None);
        assert_eq!(place_of("app/jobs/import_job.rb"), None);
        assert_eq!(place_of("lib/importer.rb"), None);
        assert_eq!(place_of("app/models/config/setting.rb"), None);
        assert_eq!(place_of("lib/config/loader.rb"), None);
        assert_eq!(place_of("blog/config/routes.rb"), Some(Place::Routes));
        assert_eq!(place_of("blog/config/puma.rb"), Some(Place::Config));
    }

    #[test]
    fn test_place_of_ancestors() {
        let ancestors = |names: &[&str]| {
            place_of_ancestors(
                &names
                    .iter()
                    .map(|name| name.to_string())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            ancestors(&["Post", "ApplicationRecord", "ActiveRecord::Base"]),
            Place::Model
        );
        assert_eq!(
            ancestors(&[
                "Admin::PostsController",
                "ApplicationController",
                "ActionController::Base",
                "ActionController::Metal",
            ]),
            Place::Controller
        );
        assert_eq!(
            ancestors(&["ImportJob", "ApplicationJob", "ActiveJob::Base"]),
            Place::Job
        );
        assert_eq!(
            ancestors(&[
                "ApplicationCable::Connection",
                "ActionCable::Connection::Base"
            ]),
            Place::Channel
        );
        assert_eq!(
            ancestors(&["Current", "ActiveSupport::CurrentAttributes"]),
            Place::Plain
        );
        assert_eq!(ancestors(&["PriceCalculator"]), Place::Plain);
    }

    #[test]
    fn test_framework() {
        let (record, record_framework, record_name) = framework("Active Record Association");
        assert_eq!(
            (record_framework, record_name),
            ("Active Record", "Association")
        );
        let (ruby, ruby_framework, ruby_name) = framework("Ruby Visibility");
        assert_eq!((ruby_framework, ruby_name), ("Ruby", "Visibility"));
        assert!(record < ruby, "Ruby entries come after the file's own");
        for declaration in DECLARATIONS {
            let (_, declaration_framework, _) = framework(declaration.label);
            assert!(
                !declaration_framework.is_empty(),
                "{} has no framework",
                declaration.label
            );
        }
    }

    #[test]
    fn test_methods() {
        for declaration in DECLARATIONS {
            assert!(
                !methods(declaration.label).is_empty(),
                "{} lists no methods",
                declaration.label
            );
        }
        assert!(methods("Active Record Callback").contains("before_destroy"));
        assert!(methods("Active Record Scope").contains("default_scope"));
    }

    #[test]
    fn test_common_rank() {
        assert_eq!(common_rank(Place::Model, "Active Record Association"), 0);
        assert!(
            common_rank(Place::Model, "Active Record Validation")
                < common_rank(Place::Model, "Active Record Enum")
        );
        assert!(
            common_rank(Place::Model, "Active Record Validation")
                < common_rank(Place::Model, "Active Model Validation")
        );
        assert!(
            common_rank(Place::Controller, "Action Controller Callback")
                < common_rank(Place::Controller, "Action Controller ETag")
        );
        assert_eq!(common_rank(Place::Routes, "Routes Resources"), 0);
        assert_eq!(
            common_rank(Place::Config, "Routes Resources"),
            common_rank(Place::Config, "Ruby Visibility")
        );
        // The names of the entries with a dialog of their own.
        let dedicated = [
            "Validation",
            "Callback",
            "Association",
            "Scope",
            "Enum",
            "Attachment",
            "Rich Text",
            "Normalization",
            "Secure Password",
            "Broadcast",
            "Encryption",
            "Store",
            "Serialize",
            "Attribute",
        ];
        for (_, names) in COMMON {
            for name in *names {
                assert!(
                    DECLARATIONS
                        .iter()
                        .any(|declaration| framework(declaration.label).2 == *name)
                        || dedicated.contains(name),
                    "{name} is no Insert Code entry"
                );
            }
        }
    }

    #[test]
    fn test_places() {
        assert_eq!(places("Active Record Validation"), &[Place::Model]);
        assert_eq!(places("Turbo Broadcast"), &[Place::Model]);
        assert_eq!(places("Active Job Retry On"), &[Place::Job]);
        assert_eq!(places("Routes Resources"), &[Place::Routes]);
        assert_eq!(
            places("Action Controller Layout"),
            &[Place::Controller, Place::Mailer]
        );
        assert!(!places("Active Support Rescue From").contains(&Place::Model));
        assert!(places("Ruby Visibility").contains(&Place::Mailbox));
        assert!(!places("Ruby Visibility").contains(&Place::Routes));
        assert!(!places("Ruby Visibility").contains(&Place::Stimulus));
        assert_eq!(
            places("Importmap Stale When Importmap Changes"),
            &[Place::Controller]
        );
        assert_eq!(places("Stimulus Targets"), &[Place::Stimulus]);
        assert!(places("Active Model Attribute").contains(&Place::Plain));
        assert!(!places("Active Record Scope").contains(&Place::Plain));
        assert_eq!(places("Active Support Current Attributes"), &[Place::Plain]);
        for declaration in DECLARATIONS {
            assert!(!places(declaration.label).contains(&Place::Config));
            assert!(!places(declaration.label).is_empty());
        }
    }

    #[test]
    fn test_stimulus_declarations() {
        assert_eq!(
            targets_code(&values(&[text("names", "name, output")])),
            Ok("static targets = [ \"name\", \"output\" ]".to_string())
        );
        assert_eq!(
            targets_code(&values(&[text("names", "Name")])),
            Err("Targets must be names such as output.")
        );
        let value_rows = |rows: &[[&str; 3]]| {
            values(&[(
                "values",
                OptionValue::List(
                    rows.iter()
                        .map(|row| row.iter().map(|cell| cell.to_string()).collect())
                        .collect(),
                ),
            )])
        };
        assert_eq!(
            values_code(&value_rows(&[["url", "String", ""]])),
            Ok("static values = { url: String }".to_string())
        );
        assert_eq!(
            values_code(&value_rows(&[
                ["url", "String", ""],
                ["refreshInterval", "Number", "5000"],
                ["label", "String", "Say \"hi\""],
            ])),
            Ok("static values = {\n  url: String,\n  refreshInterval: { type: Number, default: 5000 },\n  label: { type: String, default: \"Say \\\"hi\\\"\" }\n}".to_string())
        );
        assert_eq!(
            values_code(&value_rows(&[["open", "Boolean", "yes"]])),
            Err("The default must be true or false.")
        );
        assert_eq!(
            values_code(&value_rows(&[])),
            Err("Add at least one value.")
        );
        assert_eq!(
            outlets_code(&values(&[text("identifiers", "search-results")])),
            Ok("static outlets = [ \"search-results\" ]".to_string())
        );
        assert_eq!(
            lifecycle_code(&values(&[
                switch("initialize", false),
                switch("connect", true),
                switch("disconnect", true),
            ])),
            Ok("connect() {\n}\n\ndisconnect() {\n}".to_string())
        );
        assert_eq!(
            target_callbacks_code(&values(&[
                text("target", "item"),
                switch("connected", true),
                switch("disconnected", false),
            ])),
            Ok("itemTargetConnected(element) {\n}".to_string())
        );
        assert_eq!(
            value_changed_code(&values(&[text("value", "url")])),
            Ok("urlValueChanged(value, previousValue) {\n}".to_string())
        );
        assert_eq!(
            outlet_callbacks_code(&values(&[
                text("outlet", "search-results"),
                switch("connected", true),
                switch("disconnected", true),
            ])),
            Ok(
                "searchResultsOutletConnected(outlet, element) {\n}\n\nsearchResultsOutletDisconnected(outlet, element) {\n}"
                    .to_string()
            )
        );
        assert!(
            outlet_callbacks_code(&values(&[
                text("outlet", "admin--users"),
                switch("connected", true),
            ]))
            .is_err()
        );
        assert_eq!(
            action_code(&values(&[text("name", "toggle")])),
            Ok("toggle(event) {\n}".to_string())
        );
        assert_eq!(camelize("search-results"), "searchResults");
        assert_eq!(camelize("date_picker"), "datePicker");
    }

    #[test]
    fn test_labels_are_unique() {
        let mut labels = DECLARATIONS
            .iter()
            .map(|declaration| declaration.label)
            .collect::<Vec<_>>();
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), DECLARATIONS.len());
    }

    #[test]
    fn test_ruby_declarations() {
        assert_eq!(
            attribute_accessors_code(&values(&[
                choice("kind", "attr_reader"),
                text("names", "name, email")
            ])),
            Ok("attr_reader :name, :email".to_string())
        );
        assert_eq!(
            module_inclusion_code(&values(&[
                choice("kind", "include"),
                text("modules", "Comparable")
            ])),
            Ok("include Comparable".to_string())
        );
        assert_eq!(
            module_inclusion_code(&values(&[
                choice("kind", "include"),
                text("modules", "comparable")
            ])),
            Err("Modules must be constant names.")
        );
        assert_eq!(
            alias_method_code(&values(&[text("new", "full_name"), text("old", "name")])),
            Ok("alias_method :full_name, :name".to_string())
        );
        assert_eq!(
            visibility_code(&values(&[choice("kind", "private"), text("names", "")])),
            Ok("private".to_string())
        );
        assert_eq!(
            visibility_code(&values(&[
                choice("kind", "private_constant"),
                text("constants", "SECRET")
            ])),
            Ok("private_constant :SECRET".to_string())
        );
        assert_eq!(
            visibility_code(&values(&[
                choice("kind", "private_class_method"),
                text("class_methods", "build")
            ])),
            Ok("private_class_method :build".to_string())
        );
        assert_eq!(
            visibility_code(&values(&[choice("kind", "private_class_method")])),
            Err("Enter the class methods.")
        );
    }

    #[test]
    fn test_active_support_declarations() {
        assert_eq!(
            delegate_code(&values(&[
                text("delegated", "name email"),
                text("to", ":user"),
                choice("prefix_kind", "Target's name"),
                switch("allow_nil", true),
                switch("private", false),
            ])),
            Ok("delegate :name, :email, to: :user, prefix: true, allow_nil: true".to_string())
        );
        assert_eq!(
            delegate_code(&values(&[
                text("delegated", "name"),
                text("to", "user"),
                choice("prefix_kind", "Custom"),
                text("prefix", "author"),
            ])),
            Ok("delegate :name, to: :user, prefix: :author".to_string())
        );
        assert_eq!(
            delegate_code(&values(&[text("delegated", "name"), text("to", "")])),
            Err("The target must be a method, an @instance_variable or a constant.")
        );
        assert_eq!(
            class_attribute_code(&values(&[
                text("names", "settings"),
                text("default", "{}"),
                switch("instance_reader", true),
                switch("instance_writer", false),
                switch("instance_predicate", true),
            ])),
            Ok("class_attribute :settings, default: {}, instance_writer: false".to_string())
        );
        assert_eq!(
            module_attribute_code(&values(&[
                choice("kind", "mattr_reader"),
                text("names", "logger"),
                switch("instance", false),
            ])),
            Ok("mattr_reader :logger, instance_reader: false".to_string())
        );
        assert_eq!(
            concern_code(&values(&[
                switch("included", true),
                switch("class_methods", true),
                switch("prepended", false),
            ])),
            Ok(
                "extend ActiveSupport::Concern\n\nincluded do\nend\n\nclass_methods do\nend"
                    .to_string()
            )
        );
        assert_eq!(
            callbacks_code(&values(&[
                choice("kind", "set_callback"),
                text("events", "save"),
                choice("timing", "before"),
                text("methods", "normalize"),
            ])),
            Ok("set_callback :save, :before, :normalize".to_string())
        );
        assert_eq!(
            rescue_from_code(&values(&[
                text("exceptions", "ActiveRecord::RecordNotFound"),
                text("with", "not_found"),
            ])),
            Ok("rescue_from ActiveRecord::RecordNotFound, with: :not_found".to_string())
        );
        assert_eq!(
            current_attributes_code(&values(&[
                choice("kind", "attribute"),
                text("names", "user account"),
                text("default", ""),
            ])),
            Ok("attribute :user, :account".to_string())
        );
        assert_eq!(
            current_attributes_code(&values(&[
                choice("kind", "resets"),
                text("methods", "clear_time_zone"),
            ])),
            Ok("resets :clear_time_zone".to_string())
        );
    }

    #[test]
    fn test_active_record_declarations() {
        assert_eq!(
            table_name_code(&values(&[text("table", "legacy_posts")])),
            Ok("self.table_name = \"legacy_posts\"".to_string())
        );
        assert_eq!(
            primary_key_code(&values(&[text("columns", "shop_id id")])),
            Ok("self.primary_key = [:shop_id, :id]".to_string())
        );
        assert_eq!(
            ignored_columns_code(&values(&[text("columns", "category")])),
            Ok("self.ignored_columns += [\"category\"]".to_string())
        );
        assert_eq!(
            abstract_class_code(&values(&[text("writing", "primary"), text("reading", "")])),
            Ok(
                "self.abstract_class = true\n\nconnects_to database: { writing: :primary }"
                    .to_string()
            )
        );
        assert_eq!(
            locking_column_code(&values(&[text("column", "version")])),
            Ok("self.locking_column = :version".to_string())
        );
    }

    #[test]
    fn test_controller_declarations() {
        assert_eq!(
            controller_callbacks_code(&values(&[
                choice("kind", "before_action"),
                text("methods", "set_post"),
                text("only", "show edit update destroy"),
            ])),
            Ok("before_action :set_post, only: %i[ show edit update destroy ]".to_string())
        );
        assert_eq!(
            controller_callbacks_code(&values(&[
                choice("kind", "skip_before_action"),
                text("methods", "require_authentication"),
                text("only", "new"),
                switch("raise", false),
            ])),
            Ok("skip_before_action :require_authentication, only: :new, raise: false".to_string())
        );
        assert_eq!(
            forgery_protection_code(&values(&[
                choice("strategy", "exception"),
                switch("prepend", true),
            ])),
            Ok("protect_from_forgery with: :exception, prepend: true".to_string())
        );
        assert_eq!(
            layout_code(&values(&[
                choice("layout_kind", "Layout"),
                text("layout", "admin")
            ])),
            Ok("layout \"admin\"".to_string())
        );
        assert_eq!(
            layout_code(&values(&[
                choice("layout_kind", "No layout"),
                text("only", "show")
            ])),
            Ok("layout false, only: :show".to_string())
        );
        assert_eq!(
            layout_code(&values(&[
                choice("layout_kind", "Method"),
                text("method", "pick_layout")
            ])),
            Ok("layout :pick_layout".to_string())
        );
        assert_eq!(
            rate_limit_code(&values(&[
                text("to", "10"),
                text("within", "3.minutes"),
                text("with", "redirect_to_busy"),
                text("only", "create"),
            ])),
            Ok(
                "rate_limit to: 10, within: 3.minutes, with: :redirect_to_busy, only: :create"
                    .to_string()
            )
        );
        assert_eq!(
            allow_browser_code(&values(&[choice("versions", "Modern")])),
            Ok("allow_browser versions: :modern".to_string())
        );
        assert_eq!(
            allow_browser_code(&values(&[
                choice("versions", "Custom"),
                pairs("browsers", &[["safari", "16.4"], ["ie", "false"]]),
            ])),
            Ok("allow_browser versions: { safari: 16.4, ie: false }".to_string())
        );
        assert_eq!(
            allow_browser_code(&values(&[
                choice("versions", "Custom"),
                pairs("browsers", &[["safari", "new"]]),
            ])),
            Err("A version must be a number, such as 16.4, or false.")
        );
        assert_eq!(
            allow_browser_code(&values(&[
                choice("versions", "Custom"),
                pairs("browsers", &[["chrome", "120"], ["chrome", "121"]]),
            ])),
            Err("List each browser once.")
        );
        assert_eq!(
            content_security_policy_code(&values(&[
                choice("mode", "Set"),
                choice("directive", "script_src"),
                text("sources", "self https"),
                text("hosts", "https://cdn.example.com"),
            ])),
            Ok("content_security_policy do |policy|\n  policy.script_src :self, :https, \"https://cdn.example.com\"\nend".to_string())
        );
        assert_eq!(
            content_security_policy_code(&values(&[
                choice("mode", "Set"),
                choice("directive", "script_src"),
            ])),
            Err("Pick where it's allowed from, or enter an origin.")
        );
        assert_eq!(
            content_security_policy_code(&values(&[
                choice("mode", "Turn off"),
                text("only", "show"),
            ])),
            Ok("content_security_policy false, only: :show".to_string())
        );
        assert_eq!(
            wrap_parameters_code(&values(&[choice("mode", "Turn off")])),
            Ok("wrap_parameters false".to_string())
        );
        assert_eq!(
            allow_unauthenticated_access_code(&values(&[text("only", "index show")])),
            Ok("allow_unauthenticated_access only: %i[ index show ]".to_string())
        );
        assert_eq!(
            allow_unauthenticated_access_code(&values(&[])),
            Ok("allow_unauthenticated_access".to_string())
        );
        assert_eq!(
            helper_code(&values(&[choice("kind", "helper"), choice("which", "All")])),
            Ok("helper :all".to_string())
        );
        assert_eq!(
            helper_code(&values(&[
                choice("kind", "helper"),
                choice("which", "Named"),
                text("helpers", "posts Admin::FormsHelper"),
            ])),
            Ok("helper :posts, Admin::FormsHelper".to_string())
        );
    }

    #[test]
    fn test_job_mailer_and_cable_declarations() {
        assert_eq!(
            queue_code(&values(&[
                choice("kind", "queue_as"),
                text("queue", "mailers")
            ])),
            Ok("queue_as :mailers".to_string())
        );
        assert_eq!(
            queue_code(&values(&[
                choice("kind", "queue_with_priority"),
                text("priority", "10")
            ])),
            Ok("queue_with_priority 10".to_string())
        );
        assert_eq!(
            mailer_callbacks_code(&values(&[
                choice("kind", "before_deliver"),
                text("methods", "add_tracking"),
            ])),
            Ok("before_deliver :add_tracking".to_string())
        );
        assert_eq!(
            retry_on_code(&values(&[
                text("exceptions", "Net::OpenTimeout"),
                choice("wait_kind", "Polynomially longer"),
                choice("attempts_kind", "Custom"),
                text("attempts", "10"),
            ])),
            Ok("retry_on Net::OpenTimeout, wait: :polynomially_longer, attempts: 10".to_string())
        );
        assert_eq!(
            retry_on_code(&values(&[
                text("exceptions", "Net::OpenTimeout"),
                choice("wait_kind", "Duration"),
                text("wait_duration", "5.seconds"),
                choice("attempts_kind", "Unlimited"),
            ])),
            Ok("retry_on Net::OpenTimeout, wait: 5.seconds, attempts: :unlimited".to_string())
        );
        assert_eq!(
            limits_concurrency_code(&values(&[
                text("key", "->(contact) { contact.account }"),
                text("to", "2"),
                choice("on_conflict", "discard"),
            ])),
            Ok(
                "limits_concurrency to: 2, key: ->(contact) { contact.account }, on_conflict: :discard"
                    .to_string()
            )
        );
        assert_eq!(
            mailer_default_code(&values(&[text("from", "hi@example.com")])),
            Ok("default from: \"hi@example.com\"".to_string())
        );
        assert_eq!(
            mailer_default_code(&values(&[
                text("from", "hi@example.com"),
                pairs(
                    "headers",
                    &[
                        ["cc", "team@example.com"],
                        ["subject", "-> { default_i18n_subject }"]
                    ]
                ),
            ])),
            Ok(
                "default from: \"hi@example.com\", cc: \"team@example.com\", subject: -> { default_i18n_subject }"
                    .to_string()
            )
        );
        assert_eq!(
            periodically_code(&values(&[
                text("method", "transmit_progress"),
                text("every", "3.seconds"),
            ])),
            Ok("periodically :transmit_progress, every: 3.seconds".to_string())
        );
        assert_eq!(
            mailbox_routing_code(&values(&[
                choice("match", "Pattern"),
                text("pattern", "/^replies@/i"),
                text("mailbox", "replies"),
            ])),
            Ok("routing /^replies@/i => :replies".to_string())
        );
        assert_eq!(
            mailbox_routing_code(&values(&[
                choice("match", "Address"),
                text("address", "help@example.com"),
                text("mailbox", "support"),
            ])),
            Ok("routing \"help@example.com\" => :support".to_string())
        );
        assert_eq!(
            mailbox_routing_code(&values(&[choice("match", "All"), text("mailbox", "inbox")])),
            Ok("routing all: :inbox".to_string())
        );
    }

    #[test]
    fn test_route_declarations() {
        assert_eq!(
            resources_code(&values(&[
                choice("kind", "resources"),
                text("names", "posts"),
                text("only", "index show"),
                switch("nested", true),
            ])),
            Ok("resources :posts, only: %i[ index show ] do\nend".to_string())
        );
        assert_eq!(
            route_code(&values(&[
                choice("verb", "get"),
                text("path", "photos/:id"),
                text("to", "photos#show"),
                text("as", "photo"),
                choice("on", "None"),
            ])),
            Ok("get \"photos/:id\", to: \"photos#show\", as: :photo".to_string())
        );
        assert_eq!(
            route_code(&values(&[
                choice("verb", "post"),
                text("path", "publish"),
                choice("on", "member"),
            ])),
            Ok("post :publish, on: :member".to_string())
        );
        assert_eq!(
            root_code(&values(&[text("to", "posts")])),
            Err("Enter controller#action, such as posts#index.")
        );
        assert_eq!(
            redirect_code(&values(&[
                text("path", "/stories"),
                text("target", "/articles"),
            ])),
            Ok("get \"/stories\", to: redirect(\"/articles\")".to_string())
        );
        assert_eq!(
            redirect_code(&values(&[
                text("path", "/stories"),
                text("target", "/articles"),
                choice("status", "302 Found"),
            ])),
            Ok("get \"/stories\", to: redirect(\"/articles\", status: 302)".to_string())
        );
        assert_eq!(
            route_code(&values(&[
                choice("verb", "match"),
                text("path", "photos"),
                choice("on", "None"),
                switch("get", true),
                switch("post", true),
            ])),
            Ok("match \"photos\", via: %i[ get post ]".to_string())
        );
        assert_eq!(
            route_code(&values(&[
                choice("verb", "match"),
                text("path", "photos"),
                choice("on", "None"),
            ])),
            Err("Turn on the HTTP methods match takes.")
        );
        assert_eq!(
            mount_code(&values(&[
                text("app", "MissionControl::Jobs::Engine"),
                text("at", "/jobs"),
            ])),
            Ok("mount MissionControl::Jobs::Engine => \"/jobs\"".to_string())
        );
        assert_eq!(
            namespace_code(&values(&[text("name", "admin")])),
            Ok("namespace :admin do\nend".to_string())
        );
    }
}
