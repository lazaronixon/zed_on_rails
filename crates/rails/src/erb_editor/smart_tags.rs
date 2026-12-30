//! Smart tags: the menu of common tasks a node selected in the designer
//! offers, as the controls of Web Forms' designer did. A task either edits
//! the view, or changes or opens another file of the app.

use std::{path::Path, sync::Arc};

use fs::Fs;

use super::*;
use crate::project_facts::{files, underscore};

/// The identifiers of the Stimulus controllers in `directory`, as
/// `data-controller` names them: `admin--users` for
/// `admin/users_controller.js`.
pub(super) async fn stimulus_controllers(fs: &Arc<dyn Fs>, directory: &Path) -> Vec<String> {
    let mut names = files(fs, directory)
        .await
        .into_iter()
        .filter_map(|(_, relative)| {
            let name = relative
                .strip_suffix("_controller.js")
                .or_else(|| relative.strip_suffix("_controller.ts"))?;
            Some(name.replace('/', "--").replace('_', "-"))
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

/// The images in `directory`, by their paths in it.
pub(super) async fn images(fs: &Arc<dyn Fs>, directory: &Path) -> Vec<String> {
    const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "svg", "webp", "avif", "ico"];
    let mut images = files(fs, directory)
        .await
        .into_iter()
        .map(|(_, relative)| relative)
        .filter(|relative| {
            relative.rsplit_once('.').is_some_and(|(_, extension)| {
                EXTENSIONS.contains(&extension.to_lowercase().as_str())
            })
        })
        .collect::<Vec<_>>();
    images.sort();
    images
}

/// What an entry of a smart tag does.
#[derive(Clone, Debug)]
pub(super) enum SmartTask {
    /// Opens the controller action the node goes to.
    GoToAction,
    /// Opens the partial at this path under `app/views`, without its
    /// extension, writing an empty one when it's missing.
    OpenPartial(String),
    Edit(ViewEdit),
    /// Moves the node starting here into a new partial, rendered in its
    /// place.
    ExtractPartial(usize),
    /// Moves the text of the node starting here into `config/locales/en.yml`,
    /// translated in its place.
    MoveTextToLocale(usize),
    /// Adds `fields` to what the controller at `controller`, under the app,
    /// permits for `model`.
    PermitFields {
        controller: String,
        model: String,
        fields: Vec<String>,
    },
    /// Opens `config/routes.rb` at the route of this name.
    GoToRoute(String),
    /// Opens the model `model` and the dialog for a validation of
    /// `attribute`.
    AddValidation {
        model: String,
        attribute: String,
    },
}

#[derive(Clone, Debug)]
pub(super) enum SmartEntry {
    Task(SharedString, SmartTask),
    Submenu(SharedString, Vec<(SharedString, SmartTask)>),
}

/// The menu of a node's smart tag.
#[derive(Clone, Debug, Default)]
pub(super) struct SmartTag {
    pub(super) entries: Vec<SmartEntry>,
}

impl SmartTag {
    fn task(&mut self, label: impl Into<SharedString>, task: SmartTask) {
        self.entries.push(SmartEntry::Task(label.into(), task));
    }

    fn edit(&mut self, label: impl Into<SharedString>, edit: Option<ViewEdit>) {
        if let Some(edit) = edit {
            self.task(label, SmartTask::Edit(edit));
        }
    }

    fn submenu(&mut self, label: impl Into<SharedString>, items: Vec<(SharedString, SmartTask)>) {
        if !items.is_empty() {
            self.entries.push(SmartEntry::Submenu(label.into(), items));
        }
    }
}

/// What a smart tag reads from the app when it opens.
#[derive(Clone, Debug, Default)]
pub(super) struct SmartTagFacts {
    /// The columns of the model of the form the node is or is in, each with
    /// its type.
    pub(super) columns: Vec<(String, String)>,
    pub(super) rails_major_version: Option<u32>,
    /// Whether the partial a `render` shows exists.
    pub(super) partial_exists: bool,
    /// The code of the partial a `render` shows, when it exists.
    pub(super) partial_source: Option<String>,
    /// The code of the controller of the view's folder, for a form.
    pub(super) controller_source: Option<String>,
    /// The identifiers of the app's Stimulus controllers, for an element.
    pub(super) stimulus_controllers: Vec<String>,
    /// The files in `app/assets/images`, for an image.
    pub(super) images: Vec<String>,
}

/// Which of [`SmartTagFacts`] the node's smart tag needs read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SmartTagReads {
    /// The class of the model whose columns are read.
    pub(super) model: Option<String>,
    /// The partial a `render` shows, as [`partial_path`] gives it.
    pub(super) partial: Option<String>,
    /// The controller of the view's folder, under the app.
    pub(super) controller: Option<String>,
    pub(super) stimulus_controllers: bool,
    pub(super) images: bool,
}

/// What the smart tag of the node at the end of `ancestors` reads.
pub(super) fn smart_tag_reads(ancestors: &[&Node], view_path: Option<&str>) -> SmartTagReads {
    let Some(node) = ancestors.last() else {
        return SmartTagReads::default();
    };
    let call = node.helper();
    let form = ancestors.iter().rev().find_map(|node| form_parts(node));
    SmartTagReads {
        model: form
            .and_then(|(_, model)| model)
            .map(|model| model_class(&model)),
        partial: call
            .as_ref()
            .zip(view_path)
            .and_then(|(call, view_path)| partial_path(call, view_path)),
        controller: form_parts(node).and(view_path).and_then(controller_of_view),
        stimulus_controllers: node.tag().is_some(),
        images: call.is_some_and(|call| call.name == "image_tag"),
    }
}

/// The columns a form doesn't offer a field for, as Rails' scaffold leaves
/// them out.
pub(crate) const COLUMNS_WITHOUT_FIELDS: &[&str] = &["id", "created_at", "updated_at"];

/// The form builder's variable of a `form_with` or `form_for` block, and the
/// variable of its model when it names one, as `@post` or `post`.
pub(super) fn form_parts(node: &Node) -> Option<(String, Option<String>)> {
    let NodeKind::Block { .. } = node.kind else {
        return None;
    };
    let call = node.helper()?;
    let model = match call.name.as_str() {
        "form_with" => call.keyword("model").map(|argument| argument.value.clone()),
        "form_for" => call.positional_code(0).map(str::to_string),
        _ => return None,
    };
    let model = model.filter(|model| {
        let name = model.trim_start_matches('@');
        identifier_end(name, 0) == Some(name.len())
    });
    Some((call.block_variable?, model))
}

/// The class of the model a variable such as `@line_item` holds.
fn model_class(variable: &str) -> String {
    camelize(&singularize(variable.trim_start_matches('@')))
}

/// The file of the model `class`, under the app.
pub(super) fn model_file(class: &str) -> String {
    let path = class.split("::").map(underscore).collect::<Vec<_>>();
    format!("app/models/{}.rb", path.join("/"))
}

/// The folder of the view at `view_path` under `app/views`, such as
/// `admin/customers`.
fn view_folder(view_path: &str) -> Option<&str> {
    let (_, in_views) = view_path.split_once("app/views/")?;
    Some(in_views.rsplit_once('/')?.0)
}

/// The controller of the view at `view_path`, under the app.
fn controller_of_view(view_path: &str) -> Option<String> {
    Some(format!(
        "app/controllers/{}_controller.rb",
        view_folder(view_path)?
    ))
}

/// The partial a `render` call shows, as its path under `app/views` without
/// its extension, such as `posts/_form`, for a call in the view at
/// `view_path`.
pub(super) fn partial_path(call: &HelperCall, view_path: &str) -> Option<String> {
    if call.name != "render" || call.receiver.is_some() {
        return None;
    }
    let folder = view_folder(view_path)?;
    if let Some(name) = named_partial(call) {
        return Some(match name.rsplit_once('/') {
            Some((directory, file)) => format!("{directory}/_{file}"),
            None => format!("{folder}/_{name}"),
        });
    }
    // `render @posts` shows `posts/_post` for each.
    let object = call.positional_code(0)?.trim_start_matches('@');
    if identifier_end(object, 0) != Some(object.len()) {
        return None;
    }
    let singular = singularize(object);
    Some(format!("{}/_{singular}", pluralize(&singular)))
}

/// The partial a `render` call names, as `"form"` or `partial: "form"` do.
fn named_partial(call: &HelperCall) -> Option<String> {
    call.string(0).or_else(|| {
        call.keyword("partial")
            .and_then(|argument| unquote(&argument.value))
    })
}

pub(super) fn partial_file(app_root: &std::path::Path, partial: &str) -> PathBuf {
    app_root
        .join("app/views")
        .join(format!("{partial}.html.erb"))
}

/// The form builder's method for a column of the type `kind`, as the
/// scaffold of the app's Rails version picks it: Rails 8 renamed
/// `text_area` and `check_box`, and an app whose version isn't known is
/// taken to be current.
pub(crate) fn field_method(kind: &str, rails_major_version: Option<u32>) -> &'static str {
    let renamed = renamed_fields(rails_major_version);
    match kind {
        "integer" => "number_field",
        "time" => "time_field",
        "datetime" | "timestamp" => "datetime_field",
        "date" => "date_field",
        "text" if renamed => "textarea",
        "text" => "text_area",
        "boolean" if renamed => "checkbox",
        "boolean" => "check_box",
        _ => "text_field",
    }
}

fn renamed_fields(rails_major_version: Option<u32>) -> bool {
    rails_major_version.is_none_or(|version| version >= 8)
}

/// The form builder's fields a field can be changed to, with the names of
/// `rails_major_version`.
fn field_types(rails_major_version: Option<u32>) -> Vec<&'static str> {
    let renamed = renamed_fields(rails_major_version);
    vec![
        "text_field",
        if renamed { "textarea" } else { "text_area" },
        if renamed {
            "rich_textarea"
        } else {
            "rich_text_area"
        },
        "email_field",
        "password_field",
        "number_field",
        "telephone_field",
        "url_field",
        "search_field",
        "date_field",
        "datetime_field",
        "time_field",
        "color_field",
        "range_field",
        if renamed { "checkbox" } else { "check_box" },
        "file_field",
        "hidden_field",
    ]
}

/// The form builder's methods that write an input for one attribute.
const FIELD_METHODS: &[&str] = &[
    "text_field",
    "textarea",
    "text_area",
    "rich_textarea",
    "rich_text_area",
    "email_field",
    "password_field",
    "number_field",
    "telephone_field",
    "phone_field",
    "url_field",
    "search_field",
    "date_field",
    "datetime_field",
    "datetime_local_field",
    "time_field",
    "color_field",
    "range_field",
    "checkbox",
    "check_box",
    "file_field",
    "hidden_field",
    "select",
    "collection_select",
    "radio_button",
];

/// The fields that take what's typed, which a placeholder can describe.
const TYPED_FIELDS: &[&str] = &[
    "text_field",
    "textarea",
    "text_area",
    "email_field",
    "password_field",
    "number_field",
    "telephone_field",
    "phone_field",
    "url_field",
    "search_field",
];

/// Whether `source` names the attribute `name` as a symbol, as
/// `form.text_field :name` does.
fn names_attribute(source: &str, name: &str) -> bool {
    let symbol = format!(":{name}");
    source.match_indices(&symbol).any(|(index, _)| {
        source
            .get(index + symbol.len()..)
            .and_then(|rest| rest.chars().next())
            .is_none_or(|next| !is_identifier_character(next))
    })
}

fn is_identifier_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

/// The part of the form `form` that holds its submit button, which new
/// fields go before.
fn submit_child<'a>(text: &str, form: &'a Node, builder: &str) -> Option<&'a Node> {
    let submit = format!("{builder}.submit");
    form.children.iter().find(|child| {
        child.stands_alone()
            && text
                .get(child.range.clone())
                .is_some_and(|source| source.contains(&submit))
    })
}

/// The errors block of Rails' scaffold, for the model variable `model`.
pub(crate) fn error_messages(model: &str) -> String {
    let words = model.trim_start_matches('@').replace('_', " ");
    format!(
        "<% if {model}.errors.any? %>\n  <div style=\"color: red\">\n    <h2><%= pluralize({model}.errors.count, \"error\") %> prohibited this {words} from being saved:</h2>\n\n    <ul>\n      <% {model}.errors.each do |error| %>\n        <li><%= error.full_message %></li>\n      <% end %>\n    </ul>\n  </div>\n<% end %>"
    )
}

/// Whether the node at the end of `ancestors` has a smart tag: anything
/// but a block's clause, which can at least be moved into a partial.
pub(super) fn has_smart_tag(ancestors: &[&Node]) -> bool {
    ancestors.last().is_some_and(|node| node.stands_alone())
}

/// The smart tag of the node at `start`.
pub(super) fn smart_tag(
    text: &str,
    nodes: &[Node],
    start: usize,
    view_path: Option<&str>,
    facts: &SmartTagFacts,
) -> SmartTag {
    let mut tag = SmartTag::default();
    let ancestors = ancestry(nodes, start);
    let Some(node) = ancestors.last().copied() else {
        return tag;
    };
    if view_path
        .is_some_and(|path| controller_action::controller_action(&ancestors, path).is_some())
    {
        tag.task("Go to Controller Action", SmartTask::GoToAction);
    }
    if let Some((builder, model)) = form_parts(node) {
        form_tasks(&mut tag, text, node, &builder, model, view_path, facts);
    }
    if let Some(call) = node.helper() {
        if call.receiver.is_some() {
            let form = ancestors.iter().rev().find_map(|node| form_parts(node));
            field_tasks(&mut tag, node, &call, form, facts);
        } else if let NodeKind::Output(_) = node.kind {
            helper_tasks(&mut tag, text, &ancestors, &call, view_path, facts);
        }
    }
    if let Some((collection, variable)) = each_parts(node) {
        tag.edit(
            "Render as Collection",
            render_as_collection(node, &collection, &variable),
        );
    }
    if node.tag().as_deref() == Some("img") && node.attribute("alt").is_none() {
        let source = node
            .attribute("src")
            .and_then(|attribute| attribute.value.clone());
        tag.edit(
            "Add Alt Text",
            set_attribute(text, node, "alt", &alt_text(source.as_deref())).map(|edit| ViewEdit {
                edits: vec![edit],
                select: Some(node.range.start),
            }),
        );
    }
    general_tasks(&mut tag, text, &ancestors, view_path, facts);
    tag
}

fn form_tasks(
    tag: &mut SmartTag,
    text: &str,
    node: &Node,
    builder: &str,
    model: Option<String>,
    view_path: Option<&str>,
    facts: &SmartTagFacts,
) {
    let source = text.get(node.range.clone()).unwrap_or_default();
    let submit = submit_child(text, node, builder);
    let fields = facts
        .columns
        .iter()
        .filter(|(column, _)| {
            !COLUMNS_WITHOUT_FIELDS.contains(&column.as_str()) && !names_attribute(source, column)
        })
        .filter_map(|(column, kind)| {
            let snippet = format!(
                "<div>\n  <%= {builder}.label :{column}, style: \"display: block\" %>\n  <%= {builder}.{} :{column} %>\n</div>",
                field_method(kind, facts.rails_major_version)
            );
            let edit = match submit {
                Some(submit) => insert(text, Some(submit), Placement::Before, &snippet),
                None => insert(text, Some(node), Placement::Inside, &snippet),
            }?;
            Some((column.clone().into(), SmartTask::Edit(edit)))
        })
        .collect();
    tag.submenu("Add Field", fields);
    if let Some(model) = model.as_ref().filter(|_| !source.contains(".errors.any?")) {
        let snippet = error_messages(model);
        let edit = match node.children.iter().find(|child| child.stands_alone()) {
            Some(first) => insert(text, Some(first), Placement::Before, &snippet),
            None => insert(text, Some(node), Placement::Inside, &snippet),
        };
        tag.edit("Add Error Messages", edit);
    }
    if submit.is_none() {
        tag.edit(
            "Add Submit Button",
            insert(
                text,
                Some(node),
                Placement::Inside,
                &format!("<div>\n  <%= {builder}.submit %>\n</div>"),
            ),
        );
    }
    if let Some(model) = &model
        && let Some(controller) = view_path.and_then(controller_of_view)
        && let Some(controller_source) = &facts.controller_source
    {
        let model = model.trim_start_matches('@').to_string();
        if let Some((permitted, _)) = permitted_params(controller_source, &model) {
            let missing = form_fields(node, builder)
                .into_iter()
                .filter(|field| !permitted.contains(field))
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                tag.task(
                    format!("Permit {}", missing.join(", ")),
                    SmartTask::PermitFields {
                        controller,
                        model,
                        fields: missing,
                    },
                );
            }
        }
    }
    if let Some(call) = node.helper().filter(|call| call.name == "form_with") {
        let set_data = |value: &str| {
            set_argument(&call, &ArgumentSlot::Keyword("data".to_string()), value).map(|edit| {
                ViewEdit {
                    edits: vec![edit],
                    select: Some(node.range.start),
                }
            })
        };
        match call.keyword("data") {
            None => tag.edit("Turn Off Turbo", set_data("{ turbo: false }")),
            Some(data) if without_spaces(&data.value) == "{turbo:false}" => {
                tag.edit("Turn On Turbo", set_data(""))
            }
            Some(_) => {}
        }
    }
}

fn without_spaces(code: &str) -> String {
    code.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// The attributes the form `form` has fields for, in order.
fn form_fields(form: &Node, builder: &str) -> Vec<String> {
    let mut fields = Vec::new();
    for node in descendants(form) {
        let Some(call) = node.helper() else {
            continue;
        };
        if call.receiver.as_deref() != Some(builder) || !FIELD_METHODS.contains(&call.name.as_str())
        {
            continue;
        }
        if let Some(field) = call
            .positional_code(0)
            .and_then(|symbol| symbol.strip_prefix(':'))
            .filter(|field| identifier_end(field, 0) == Some(field.len()))
            && !fields.iter().any(|other| other == field)
        {
            fields.push(field.to_string());
        }
    }
    fields
}

/// `node`'s descendants, in order.
fn descendants(node: &Node) -> Vec<&Node> {
    let mut found = Vec::new();
    let mut pending = node.children.iter().rev().collect::<Vec<_>>();
    while let Some(next) = pending.pop() {
        found.push(next);
        pending.extend(next.children.iter().rev());
    }
    found
}

/// The attributes the controller `source` permits for `model`, and where a
/// new one goes, in its `model_params` method: `params.expect(model: [ … ])`
/// as Rails 8 writes it, or `params.require(:model).permit(…)`.
fn permitted_params(source: &str, model: &str) -> Option<(Vec<String>, usize)> {
    let definition = source.find(&format!("def {model}_params"))?;
    let method_end = source[definition + 4..]
        .find("\n  def ")
        .or_else(|| source[definition + 4..].find("\n    def "))
        .map_or(source.len(), |index| definition + 4 + index);
    let body = &source[definition..method_end];
    let (open, close) = if let Some(index) = body.find(".permit(") {
        let open = definition + index + ".permit".len();
        (open, matching_parenthesis(source, open)?)
    } else {
        let key = format!("{model}: [");
        let index = body.find(&key)?;
        let open = definition + index + key.len() - 1;
        (open, matching_parenthesis(source, open)?)
    };
    let list = source.get(open + 1..close)?;
    let permitted = split_argument_ranges(list)
        .into_iter()
        .filter_map(|range| {
            let item = list.get(range)?.trim();
            let name = item
                .strip_prefix(':')
                .or_else(|| item.split_once(':').map(|(key, _)| key))
                .unwrap_or(item);
            let name = name.trim().trim_matches(['"', '\'']);
            (!name.is_empty()).then(|| name.to_string())
        })
        .collect();
    let insert_at = open + 1 + list.trim_end().len();
    Some((permitted, insert_at))
}

/// The edit of the controller `source` that permits `fields` for `model`.
pub(super) fn permit_edit(
    source: &str,
    model: &str,
    fields: &[String],
) -> Option<(Range<usize>, String)> {
    let (permitted, insert_at) = permitted_params(source, model)?;
    let missing = fields
        .iter()
        .filter(|field| !permitted.contains(field))
        .map(|field| format!(":{field}"))
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return None;
    }
    let separator = if permitted.is_empty() { "" } else { ", " };
    Some((
        insert_at..insert_at,
        format!("{separator}{}", missing.join(", ")),
    ))
}

fn field_tasks(
    tag: &mut SmartTag,
    node: &Node,
    call: &HelperCall,
    form: Option<(String, Option<String>)>,
    facts: &SmartTagFacts,
) {
    if !FIELD_METHODS.contains(&call.name.as_str())
        || form
            .as_ref()
            .is_some_and(|(builder, _)| call.receiver.as_deref() != Some(builder.as_str()))
    {
        return;
    }
    let attribute = call
        .positional_code(0)
        .and_then(|symbol| symbol.strip_prefix(':'))
        .map(str::to_string);
    let edit = |edits: Vec<(Range<usize>, String)>| ViewEdit {
        edits,
        select: Some(node.range.start),
    };
    let set = |key: &str, value: &str| {
        set_argument(call, &ArgumentSlot::Keyword(key.to_string()), value)
            .map(|change| edit(vec![change]))
    };
    let name_range = call.name_end - call.name.len()..call.name_end;
    let types = field_types(facts.rails_major_version)
        .into_iter()
        .filter(|kind| *kind != call.name)
        .map(|kind| {
            (
                SharedString::from(kind),
                SmartTask::Edit(edit(vec![(name_range.clone(), kind.to_string())])),
            )
        })
        .collect::<Vec<_>>();
    if field_types(facts.rails_major_version).contains(&call.name.as_str())
        || matches!(
            call.name.as_str(),
            "text_area" | "textarea" | "check_box" | "checkbox"
        )
    {
        tag.submenu("Change Field Type", types);
    }
    if let Some((_, Some(model))) = &form
        && let Some(attribute) = &attribute
    {
        tag.task(
            "Add Validation",
            SmartTask::AddValidation {
                model: model_class(model),
                attribute: attribute.clone(),
            },
        );
    }
    if call.name != "hidden_field" {
        match call.keyword("required") {
            None => tag.edit("Mark Required", set("required", "true")),
            Some(required) if required.value.trim() == "true" => {
                tag.edit("Mark Optional", set("required", ""))
            }
            Some(_) => {}
        }
    }
    if TYPED_FIELDS.contains(&call.name.as_str())
        && call.keyword("placeholder").is_none()
        && let Some(attribute) = &attribute
    {
        tag.edit(
            "Add Placeholder",
            set("placeholder", &ruby_string(&humanize(attribute))),
        );
    }
}

fn helper_tasks(
    tag: &mut SmartTag,
    text: &str,
    ancestors: &[&Node],
    call: &HelperCall,
    view_path: Option<&str>,
    facts: &SmartTagFacts,
) {
    let Some(node) = ancestors.last().copied() else {
        return;
    };
    let edit = |edits: Vec<(Range<usize>, String)>| ViewEdit {
        edits,
        select: Some(node.range.start),
    };
    let set = |key: &str, value: &str| {
        set_argument(call, &ArgumentSlot::Keyword(key.to_string()), value)
            .map(|change| edit(vec![change]))
    };
    match call.name.as_str() {
        "link_to" => {
            let new_tab = call
                .keyword("target")
                .is_some_and(|argument| unquote(&argument.value).as_deref() == Some("_blank"));
            if new_tab {
                tag.edit("Open in Same Tab", set("target", ""));
            } else {
                tag.edit("Open in New Tab", set("target", "\"_blank\""));
            }
            if call.keyword("data").is_none() && call.keyword("method").is_none() {
                tag.edit(
                    "Make It a Delete Link",
                    set("data", "{ turbo_method: :delete }"),
                );
                let name_range = call.name_end - call.name.len()..call.name_end;
                let mut edits = vec![(name_range, "button_to".to_string())];
                edits.extend(set_argument(
                    call,
                    &ArgumentSlot::Keyword("method".to_string()),
                    ":delete",
                ));
                tag.edit("Make It a Delete Button", Some(edit(edits)));
            }
            if let Some(route) = call.positional_code(1).and_then(route_name) {
                tag.task("Go to Route", SmartTask::GoToRoute(route));
            }
        }
        "button_to" => {
            if let Some(route) = call.positional_code(1).and_then(route_name) {
                tag.task("Go to Route", SmartTask::GoToRoute(route));
            }
        }
        "render" => {
            if let Some(partial) = view_path.and_then(|path| partial_path(call, path)) {
                let label = if facts.partial_exists {
                    "Open Partial"
                } else {
                    "Create Partial"
                };
                tag.task(label, SmartTask::OpenPartial(partial));
            }
            if let Some(partial_source) = &facts.partial_source
                && named_partial(call).is_some()
            {
                tag.edit(
                    "Inline Partial",
                    inline_partial(text, node, call, partial_source),
                );
                let in_partial = view_path.is_some_and(is_partial_view);
                tag.edit(
                    "Pass Locals",
                    pass_locals(ancestors, call, partial_source, in_partial),
                );
            }
            tag.edit("Render with a Loop", render_with_loop(text, node, call));
        }
        "image_tag" => {
            let current = call.string(0);
            let images = facts
                .images
                .iter()
                .filter(|image| current.as_deref() != Some(image.as_str()))
                .filter_map(|image| {
                    let change =
                        set_argument(call, &ArgumentSlot::Positional(0), &ruby_string(image))?;
                    Some((
                        SharedString::from(image.clone()),
                        SmartTask::Edit(edit(vec![change])),
                    ))
                })
                .collect();
            tag.submenu("Pick Image", images);
            if call.keyword("alt").is_none() {
                tag.edit(
                    "Add Alt Text",
                    set("alt", &ruby_string(&alt_text(current.as_deref()))),
                );
            }
        }
        _ => {}
    }
}

fn is_partial_view(view_path: &str) -> bool {
    view_path
        .rsplit('/')
        .next()
        .is_some_and(|name| name.starts_with('_'))
}

/// A description of the image at `source`, from its file's name.
fn alt_text(source: Option<&str>) -> String {
    source
        .and_then(|source| source.rsplit('/').next())
        .and_then(|file| file.split('.').next())
        .map(|stem| humanize(&stem.replace('-', "_")))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "Image".to_string())
}

/// The name of the route a link's `path` goes to, as `edit_customer` for
/// `edit_customer_path(customer)`, or `customer` for the record `@customer`.
pub(super) fn route_name(path: &str) -> Option<String> {
    let path = path.trim();
    let record = path.trim_start_matches('@');
    let end = identifier_end(record, 0)?;
    let name = &record[..end];
    if let Some(route) = name
        .strip_suffix("_path")
        .or_else(|| name.strip_suffix("_url"))
    {
        let rest = path[path.len() - record.len() + end..].trim();
        return (path.starts_with(|character: char| character != '@')
            && (rest.is_empty() || rest.starts_with('(')))
        .then(|| route.to_string());
    }
    (end == record.len()).then(|| name.to_string())
}

/// Where `config/routes.rb`'s `source` defines the route named `name`.
pub(super) fn route_offset(source: &str, name: &str) -> Option<usize> {
    let lines = source
        .split_inclusive('\n')
        .scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .filter(|(_, line)| !line.trim_start().starts_with('#'))
        .map(|(start, line)| {
            let indent = line.len() - line.trim_start().len();
            (start + indent, line.trim())
        })
        .collect::<Vec<_>>();
    let find = |matches: &dyn Fn(&str) -> bool| {
        lines
            .iter()
            .find(|(_, line)| matches(line))
            .map(|(start, _)| *start)
    };
    let named = [
        format!("as: :{name}"),
        format!("as: \"{name}\""),
        format!("as: '{name}'"),
    ];
    if let Some(found) = find(&|line| named.iter().any(|needle| has_word(line, needle))) {
        return Some(found);
    }
    if name == "root"
        && let Some(found) = find(&|line| line.starts_with("root "))
    {
        return Some(found);
    }
    let base = name
        .strip_prefix("new_")
        .or_else(|| name.strip_prefix("edit_"))
        .unwrap_or(name);
    let parts = base.split('_').collect::<Vec<_>>();
    for index in 0..parts.len() {
        let suffix = parts[index..].join("_");
        let forms = [
            suffix.clone(),
            pluralize(&singularize(&suffix)),
            singularize(&suffix),
        ];
        for form in &forms {
            let needles = [format!("resources :{form}"), format!("resource :{form}")];
            if let Some(found) = find(&|line| needles.iter().any(|needle| has_word(line, needle))) {
                return Some(found);
            }
        }
    }
    // `get "home/index"` is named `home_index`.
    find(&|line| {
        ["get ", "post ", "patch ", "put ", "delete "]
            .iter()
            .any(|verb| line.starts_with(verb))
            && line
                .split(['"', '\''])
                .nth(1)
                .is_some_and(|path| path.trim_matches('/').replace(['/', '-'], "_") == name)
    })
}

/// Whether `line` has `needle` not followed by more of an identifier.
fn has_word(line: &str, needle: &str) -> bool {
    line.match_indices(needle).any(|(index, _)| {
        line[index + needle.len()..]
            .chars()
            .next()
            .is_none_or(|next| !is_identifier_character(next))
    })
}

/// The collection and variable of a loop such as `@customers.each do
/// |customer|`.
fn each_parts(node: &Node) -> Option<(String, String)> {
    let NodeKind::Block { ruby, .. } = &node.kind else {
        return None;
    };
    let (collection, rest) = ruby.code.split_once(".each do |")?;
    let variable = rest.strip_suffix('|')?.trim();
    let name = collection.trim_start_matches('@');
    let plain = !name.is_empty()
        && name
            .split('.')
            .all(|part| identifier_end(part, 0) == Some(part.len()));
    (plain && identifier_end(variable, 0) == Some(variable.len()))
        .then(|| (collection.to_string(), variable.to_string()))
}

/// A loop rendering a partial for each record, as one `render` of the
/// collection.
fn render_as_collection(node: &Node, collection: &str, variable: &str) -> Option<ViewEdit> {
    let [child] = node
        .children
        .iter()
        .filter(|child| child.stands_alone())
        .collect::<Vec<_>>()[..]
    else {
        return None;
    };
    let NodeKind::Output(_) = child.kind else {
        return None;
    };
    let call = child.helper().filter(|call| call.name == "render")?;
    let code = if call.arguments.len() == 1 && call.positional_code(0) == Some(variable) {
        format!("render {collection}")
    } else {
        let partial = call.string(0)?;
        let [local] = call.arguments.get(1..)? else {
            return None;
        };
        if local.key.as_deref() != Some(variable) || local.value.trim() != variable {
            return None;
        }
        format!(
            "render partial: {}, collection: {collection}, as: :{variable}",
            ruby_string(&partial)
        )
    };
    Some(ViewEdit {
        edits: vec![(node.range.clone(), format!("<%= {code} %>"))],
        select: Some(node.range.start),
    })
}

/// `render @customers` as a loop rendering each, which other markup can
/// then go in.
fn render_with_loop(text: &str, node: &Node, call: &HelperCall) -> Option<ViewEdit> {
    let [argument] = &call.arguments[..] else {
        return None;
    };
    let collection = argument.value.trim();
    let name = collection.strip_prefix('@')?;
    if identifier_end(name, 0) != Some(name.len()) {
        return None;
    }
    let variable = singularize(name);
    if variable == name {
        return None;
    }
    let indent = indent_at(text, node.range.start);
    Some(ViewEdit {
        edits: vec![(
            node.range.clone(),
            format!(
                "<% {collection}.each do |{variable}| %>\n{indent}{INDENT}<%= render {variable} %>\n{indent}<% end %>"
            ),
        )],
        select: Some(node.range.start),
    })
}

/// The code of a partial put in place of the `render` that shows it, with
/// the locals it's given put in for their names.
fn inline_partial(
    text: &str,
    node: &Node,
    call: &HelperCall,
    partial_source: &str,
) -> Option<ViewEdit> {
    if ["collection", "object", "locals", "as"]
        .iter()
        .any(|key| call.keyword(key).is_some())
    {
        return None;
    }
    let mut code = partial_source.trim().to_string();
    for argument in &call.arguments {
        let Some(key) = argument.key.as_deref().filter(|key| *key != "partial") else {
            continue;
        };
        let value = argument.value.trim();
        if value != key {
            code = rename_in_ruby(&code, key, value);
        }
    }
    let indent = indent_at(text, node.range.start);
    Some(ViewEdit {
        edits: vec![(node.range.clone(), indent_lines(&code, indent))],
        select: Some(node.range.start),
    })
}

/// `code` with the variable `name` in its ERB tags replaced by `value`.
fn rename_in_ruby(code: &str, name: &str, value: &str) -> String {
    let mut result = String::new();
    let mut rest = code;
    while let Some(open) = rest.find("<%") {
        let Some(close) = rest[open..].find("%>").map(|index| open + index + 2) else {
            break;
        };
        result.push_str(&rest[..open]);
        result.push_str(&rename_variable(&rest[open..close], name, value));
        rest = &rest[close..];
    }
    result.push_str(rest);
    result
}

/// `ruby` with each use of the variable `name` replaced by `value`, leaving
/// methods, instance variables, symbols and hash keys of that name alone.
fn rename_variable(ruby: &str, name: &str, value: &str) -> String {
    let mut result = String::new();
    let mut last = 0;
    for (index, _) in ruby.match_indices(name) {
        if index < last {
            continue;
        }
        let before = ruby[..index].chars().next_back();
        let after = ruby[index + name.len()..].chars().next();
        let standalone = before.is_none_or(|before| {
            !is_identifier_character(before) && !matches!(before, '.' | '@' | ':')
        }) && after
            .is_none_or(|after| !is_identifier_character(after) && after != ':');
        if standalone {
            result.push_str(&ruby[last..index]);
            result.push_str(value);
            last = index + name.len();
        }
    }
    result.push_str(&ruby[last..]);
    result
}

/// The variables a partial's `source` uses without defining them, which its
/// `render` should pass as locals: names that methods are called on, names
/// passed as a call's last argument, and names output by themselves.
pub(super) fn partial_locals(source: &str) -> Vec<String> {
    const NOT_LOCALS: &[&str] = &[
        "params",
        "request",
        "response",
        "session",
        "flash",
        "notice",
        "alert",
        "cookies",
        "controller",
        "self",
        "current_user",
        "local_assigns",
        "yield",
        "nil",
        "true",
        "false",
        "end",
        "else",
        "elsif",
        "if",
        "unless",
        "do",
        "then",
        "and",
        "or",
        "not",
        "return",
        "begin",
        "rescue",
        "ensure",
        "when",
        "case",
    ];
    let Ok(nodes) = parse_view(source) else {
        return Vec::new();
    };
    let mut codes = Vec::new();
    let mut defined = Vec::new();
    let mut pending = nodes.iter().collect::<Vec<_>>();
    while let Some(node) = pending.pop() {
        if let Some(ruby) = node.ruby() {
            codes.push(ruby.code.clone());
            defined.extend(block_parameters(&ruby.code));
        }
        pending.extend(node.children.iter());
    }
    codes.reverse();
    let mut locals = Vec::new();
    for code in &codes {
        let mut used = Vec::new();
        if identifier_end(code, 0) == Some(code.len()) {
            used.push(code.as_str());
        }
        let characters = code.char_indices().collect::<Vec<_>>();
        for (position, (index, character)) in characters.iter().enumerate() {
            if !(character.is_ascii_lowercase() || *character == '_') {
                continue;
            }
            let previous = position
                .checked_sub(1)
                .and_then(|previous| characters.get(previous))
                .map(|(_, character)| *character);
            if previous.is_some_and(|previous| {
                is_identifier_character(previous)
                    || matches!(previous, '.' | '@' | ':' | '"' | '\'')
            }) {
                continue;
            }
            let Some(end) = identifier_end(code, *index) else {
                continue;
            };
            let name = &code[*index..end];
            let after = code[end..].trim_start();
            let before = code[..*index].trim_end();
            let receiver = code[end..].starts_with('.') && !code[end..].starts_with("..");
            // As in `form_with(model: post)` or `link_to "Show", post`, but
            // not a route helper such as `posts_path`.
            let last_argument = (after.is_empty() || after.starts_with([')', ',']))
                && (before.ends_with(['(', ',', ':'])
                    || before.ends_with(|character: char| is_identifier_character(character)))
                && !name.ends_with("_path")
                && !name.ends_with("_url");
            if receiver || last_argument {
                used.push(name);
            }
        }
        for name in used {
            if !NOT_LOCALS.contains(&name)
                && !defined.iter().any(|defined| defined == name)
                && !locals.iter().any(|local| local == name)
            {
                locals.push(name.to_string());
            }
        }
    }
    locals
}

/// The parameters of a block that `code` opens, as `form` for `form_with
/// … do |form|`.
fn block_parameters(code: &str) -> Vec<String> {
    let Some(rest) = code.strip_suffix('|') else {
        return Vec::new();
    };
    let Some(open) = rest.rfind('|') else {
        return Vec::new();
    };
    rest[open + 1..]
        .split(',')
        .map(|parameter| parameter.trim().trim_start_matches(['*', '&']))
        .filter(|parameter| identifier_end(parameter, 0) == Some(parameter.len()))
        .map(str::to_string)
        .collect()
}

/// The locals a `render` doesn't pass but its partial uses, added to it:
/// the variable of that name where the render is, a loop's or a partial's
/// own, or else the instance variable a controller would set.
fn pass_locals(
    ancestors: &[&Node],
    call: &HelperCall,
    partial_source: &str,
    in_partial: bool,
) -> Option<ViewEdit> {
    if call.keyword("locals").is_some() || call.keyword("collection").is_some() {
        return None;
    }
    let node = ancestors.last()?;
    let in_scope = ancestors
        .iter()
        .filter_map(|ancestor| ancestor.ruby())
        .flat_map(|ruby| block_parameters(&ruby.code))
        .collect::<Vec<_>>();
    let missing = partial_locals(partial_source)
        .into_iter()
        .filter(|local| call.keyword(local).is_none())
        .map(|local| {
            let value = if in_partial || in_scope.contains(&local) {
                local.clone()
            } else {
                format!("@{local}")
            };
            format!("{local}: {value}")
        })
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return None;
    }
    let at = call.append_at;
    let separator = if call.arguments.is_empty() && !call.parenthesized {
        " "
    } else if call.arguments.is_empty() {
        ""
    } else {
        ", "
    };
    Some(ViewEdit {
        edits: vec![(at..at, format!("{separator}{}", missing.join(", ")))],
        select: Some(node.range.start),
    })
}

fn general_tasks(
    tag: &mut SmartTag,
    text: &str,
    ancestors: &[&Node],
    view_path: Option<&str>,
    facts: &SmartTagFacts,
) {
    let Some(node) = ancestors.last().copied() else {
        return;
    };
    if !node.stands_alone() {
        return;
    }
    if let Some(current) = node.tag().filter(|tag| HEADINGS.contains(&tag.as_str())) {
        let levels = HEADINGS
            .iter()
            .filter(|level| **level != current)
            .filter_map(|level| {
                let edit = rename_element(text, node, level)?;
                Some((
                    SharedString::from(level.to_uppercase()),
                    SmartTask::Edit(edit),
                ))
            })
            .collect();
        tag.submenu("Change Heading Level", levels);
    }
    let holds_elements = node
        .children
        .iter()
        .any(|child| !matches!(child.kind, NodeKind::Text(_)));
    if holds_elements && view_path.is_some_and(|path| view_folder(path).is_some()) {
        tag.task(
            "Extract to Partial",
            SmartTask::ExtractPartial(node.range.start),
        );
    }
    tag.edit(
        "Wrap in Turbo Frame",
        Some(wrap(
            text,
            node,
            &format!("<%= turbo_frame_tag {} do %>", turbo_frame_id(ancestors)),
        )),
    );
    tag.edit("Wrap in If", Some(wrap(text, node, "<% if true %>")));
    if node.tag().is_some() {
        let attached = node
            .attribute("data-controller")
            .and_then(|attribute| attribute.value.clone())
            .unwrap_or_default();
        let controllers = facts
            .stimulus_controllers
            .iter()
            .filter(|controller| {
                !attached
                    .split_whitespace()
                    .any(|other| other == *controller)
            })
            .filter_map(|controller| {
                let value = if attached.trim().is_empty() {
                    controller.clone()
                } else {
                    format!("{} {controller}", attached.trim())
                };
                let edit = set_attribute(text, node, "data-controller", &value)?;
                Some((
                    SharedString::from(controller.clone()),
                    SmartTask::Edit(ViewEdit {
                        edits: vec![edit],
                        select: Some(node.range.start),
                    }),
                ))
            })
            .collect();
        tag.submenu("Attach Stimulus Controller", controllers);
    }
    if view_path.and_then(locale_scope).is_some() && locale_text(node).is_some() {
        tag.task(
            "Move Text to Locale",
            SmartTask::MoveTextToLocale(node.range.start),
        );
    }
}

/// `node` put in a block opened by `open`.
fn wrap(text: &str, node: &Node, open: &str) -> ViewEdit {
    let source = &text[node.range.clone()];
    let new_text = if starts_line(text, node.range.start) && ends_line(text, node.range.end) {
        let indent = indent_at(text, node.range.start);
        let body = indent_lines(&node_source(text, node), &format!("{indent}{INDENT}"));
        format!("{open}\n{indent}{INDENT}{body}\n{indent}<% end %>")
    } else {
        format!("{open}{source}<% end %>")
    };
    ViewEdit {
        edits: vec![(node.range.clone(), new_text)],
        select: Some(node.range.start),
    }
}

/// The id of a Turbo Frame put around a node: its record's in a loop, else
/// the element's own id.
fn turbo_frame_id(ancestors: &[&Node]) -> String {
    if let Some((_, variable)) = ancestors.iter().rev().find_map(|node| each_parts(node)) {
        return format!("dom_id({variable})");
    }
    ancestors
        .last()
        .and_then(|node| node.attribute("id"))
        .and_then(|attribute| attribute.value.clone())
        .filter(|id| !id.contains("<%"))
        .map_or_else(|| ruby_string("frame"), |id| ruby_string(&id))
}

/// The name of a partial made of `node`: its id or first class, else what
/// it is.
pub(super) fn partial_name_for(node: &Node) -> String {
    let named = node
        .attribute("id")
        .or_else(|| node.attribute("class"))
        .and_then(|attribute| attribute.value.clone())
        .filter(|value| !value.contains("<%"))
        .and_then(|value| value.split_whitespace().next().map(str::to_string))
        .or_else(|| node.tag())
        .or_else(|| node.helper().map(|call| call.name))
        .unwrap_or_default();
    let name = named
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    let name = name.trim_matches('_');
    if name.is_empty() || name.starts_with(|character: char| character.is_ascii_digit()) {
        "partial".to_string()
    } else {
        name.to_string()
    }
}

/// The partial's code and the edit that renders it in place of the node at
/// `start`, for a partial `name` in the view's folder, passing the loop
/// and block variables it uses.
pub(super) fn extract_partial(
    text: &str,
    nodes: &[Node],
    start: usize,
    name: &str,
) -> Option<(String, ViewEdit)> {
    let ancestors = ancestry(nodes, start);
    let (node, outer) = ancestors.split_last()?;
    if !node.stands_alone() {
        return None;
    }
    let source = node_source(text, node);
    let used = parse_view(&source)
        .ok()
        .map(|nodes| {
            let mut codes = Vec::new();
            let mut pending = nodes.iter().collect::<Vec<_>>();
            while let Some(node) = pending.pop() {
                if let Some(ruby) = node.ruby() {
                    codes.push(ruby.code.clone());
                }
                pending.extend(node.children.iter());
            }
            codes
        })
        .unwrap_or_default();
    let mut locals = Vec::new();
    for ancestor in outer {
        let Some(ruby) = ancestor.ruby() else {
            continue;
        };
        for variable in block_parameters(&ruby.code) {
            let is_used = used
                .iter()
                .any(|code| rename_variable(code, &variable, "\u{0}") != *code);
            if is_used && !locals.contains(&variable) {
                locals.push(variable);
            }
        }
    }
    let locals = locals
        .iter()
        .map(|local| format!(", {local}: {local}"))
        .collect::<String>();
    Some((
        format!("{source}\n"),
        ViewEdit {
            edits: vec![(
                node.range.clone(),
                format!("<%= render {}{locals} %>", ruby_string(name)),
            )],
            select: Some(node.range.start),
        },
    ))
}

/// The path of a partial `name` in the folder of the view at `view_path`,
/// under `app/views`, without its extension.
pub(super) fn partial_in_view_folder(view_path: &str, name: &str) -> Option<String> {
    Some(format!("{}/_{name}", view_folder(view_path)?))
}

/// The scope `t(".key")` looks a key up in, in the view at `view_path`:
/// `customers.index` for `customers/index.html.erb`, and `customers.form`
/// for the partial `customers/_form.html.erb`.
pub(super) fn locale_scope(view_path: &str) -> Option<String> {
    let (_, in_views) = view_path.split_once("app/views/")?;
    let (folder, file) = in_views.rsplit_once('/')?;
    let name = file.split('.').next()?.trim_start_matches('_');
    (!name.is_empty()).then(|| format!("{}.{name}", folder.replace('/', ".")))
}

/// The text `node` shows and where it is: a text node's, or that of an
/// element holding only text.
pub(super) fn locale_text(node: &Node) -> Option<(Range<usize>, String)> {
    let text_node = match &node.kind {
        NodeKind::Text(_) => node,
        NodeKind::Element { .. } => match node.children.as_slice() {
            [child] => child,
            _ => return None,
        },
        _ => return None,
    };
    let NodeKind::Text(value) = &text_node.kind else {
        return None;
    };
    value
        .chars()
        .any(char::is_alphabetic)
        .then(|| (text_node.range.clone(), value.clone()))
}

/// A key for the translation `text`, from its first words.
pub(super) fn locale_key(text: &str) -> String {
    let words = text
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(4)
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if words.is_empty() {
        "text".to_string()
    } else {
        words.join("_")
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{apply, find};
    use super::*;

    const VIEW_PATH: &str = "app/views/customers/_form.html.erb";

    fn tag_of(text: &str, predicate: &dyn Fn(&Node) -> bool, facts: &SmartTagFacts) -> SmartTag {
        let nodes = parse_view(text).unwrap_or_default();
        let start = find(&nodes, predicate).map(|node| node.range.start);
        start.map_or_else(SmartTag::default, |start| {
            smart_tag(text, &nodes, start, Some(VIEW_PATH), facts)
        })
    }

    fn labels(tag: &SmartTag) -> Vec<String> {
        tag.entries
            .iter()
            .map(|entry| match entry {
                SmartEntry::Task(label, _) | SmartEntry::Submenu(label, _) => label.to_string(),
            })
            .collect()
    }

    fn task<'a>(tag: &'a SmartTag, label: &str) -> Option<&'a SmartTask> {
        tag.entries.iter().find_map(|entry| match entry {
            SmartEntry::Task(task_label, task) if task_label == label => Some(task),
            _ => None,
        })
    }

    fn submenu<'a>(tag: &'a SmartTag, label: &str) -> Vec<(String, &'a SmartTask)> {
        tag.entries
            .iter()
            .find_map(|entry| match entry {
                SmartEntry::Submenu(submenu_label, items) if submenu_label == label => Some(
                    items
                        .iter()
                        .map(|(label, task)| (label.to_string(), task))
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn edit_of(text: &str, task: Option<&SmartTask>) -> Option<String> {
        match task? {
            SmartTask::Edit(edit) => Some(apply(text, edit)),
            _ => None,
        }
    }

    fn helper_named(name: &'static str) -> impl Fn(&Node) -> bool {
        move |node: &Node| node.helper().is_some_and(|call| call.name == name)
    }

    fn is_form(node: &Node) -> bool {
        form_parts(node).is_some()
    }

    fn columns(columns: &[(&str, &str)]) -> SmartTagFacts {
        SmartTagFacts {
            columns: columns
                .iter()
                .map(|(name, kind)| (name.to_string(), kind.to_string()))
                .collect(),
            ..SmartTagFacts::default()
        }
    }

    #[test]
    fn test_form_tasks() {
        // A form adds the fields of its model's columns it lacks, before
        // its submit button, and the errors block first.
        let form = "<%= form_with(model: customer) do |form| %>\n  <div>\n    <%= form.text_field :name %>\n  </div>\n\n  <div>\n    <%= form.submit %>\n  </div>\n<% end %>\n";
        let facts = columns(&[
            ("name", "string"),
            ("notes", "text"),
            ("active", "boolean"),
            ("created_at", "datetime"),
        ]);
        let tag = tag_of(form, &is_form, &facts);
        let fields = submenu(&tag, "Add Field");
        assert_eq!(
            fields
                .iter()
                .map(|(label, _)| label.as_str())
                .collect::<Vec<_>>(),
            ["notes", "active"]
        );
        assert_eq!(
            edit_of(form, fields.first().map(|(_, task)| *task)).as_deref(),
            Some(
                "<%= form_with(model: customer) do |form| %>\n  <div>\n    <%= form.text_field :name %>\n  </div>\n\n  <div>\n    <%= form.label :notes, style: \"display: block\" %>\n    <%= form.textarea :notes %>\n  </div>\n  <div>\n    <%= form.submit %>\n  </div>\n<% end %>\n"
            )
        );
        assert_eq!(field_method("text", Some(7)), "text_area");
        assert_eq!(field_method("boolean", Some(7)), "check_box");
        assert_eq!(field_method("boolean", Some(8)), "checkbox");
        assert_eq!(field_method("decimal", None), "text_field");
        let with_errors = edit_of(form, task(&tag, "Add Error Messages")).unwrap_or_default();
        assert!(with_errors.starts_with(
            "<%= form_with(model: customer) do |form| %>\n  <% if customer.errors.any? %>\n    <div style=\"color: red\">\n      <h2><%= pluralize(customer.errors.count, \"error\") %> prohibited this customer from being saved:</h2>"
        ));
        assert!(
            task(
                &tag_of(&with_errors, &is_form, &facts),
                "Add Error Messages"
            )
            .is_none()
        );

        // A form turns Turbo off, and back on.
        let no_turbo = edit_of(form, task(&tag, "Turn Off Turbo")).unwrap_or_default();
        assert!(
            no_turbo
                .starts_with("<%= form_with(model: customer, data: { turbo: false }) do |form| %>")
        );
        assert_eq!(
            edit_of(
                &no_turbo,
                task(&tag_of(&no_turbo, &is_form, &facts), "Turn On Turbo")
            )
            .as_deref(),
            Some(form)
        );

        // A form without a submit button gets one.
        let bare = "<%= form_with url: \"/search\" do |form| %>\n<% end %>\n";
        let tag = tag_of(bare, &is_form, &SmartTagFacts::default());
        assert!(submenu(&tag, "Add Field").is_empty());
        assert_eq!(
            edit_of(bare, task(&tag, "Add Submit Button")).as_deref(),
            Some(
                "<%= form_with url: \"/search\" do |form| %>\n  <div>\n    <%= form.submit %>\n  </div>\n<% end %>\n"
            )
        );
    }

    #[test]
    fn test_permit_missing_fields() {
        let controller = "class CustomersController < ApplicationController\n  private\n    def customer_params\n      params.expect(customer: [ :name, :address ])\n    end\nend\n";
        let form = "<%= form_with(model: customer) do |form| %>\n  <%= form.text_field :name %>\n  <%= form.date_field :dob %>\n  <%= form.label :notes %>\n<% end %>\n";
        let facts = SmartTagFacts {
            controller_source: Some(controller.to_string()),
            ..SmartTagFacts::default()
        };
        let tag = tag_of(form, &is_form, &facts);
        let Some(SmartTask::PermitFields {
            controller: path,
            model,
            fields,
        }) = task(&tag, "Permit dob")
        else {
            panic!("no Permit task in {:?}", labels(&tag));
        };
        assert_eq!(path, "app/controllers/customers_controller.rb");
        assert_eq!(model, "customer");
        assert_eq!(fields, &["dob".to_string()]);
        let permitted = |source: &str| {
            let mut result = source.to_string();
            if let Some((range, new_text)) = permit_edit(source, "customer", fields) {
                result.replace_range(range, &new_text);
            }
            result
        };
        assert!(
            permitted(controller).contains("params.expect(customer: [ :name, :address, :dob ])")
        );
        let older = "  def customer_params\n    params.require(:customer).permit(:name)\n  end\n";
        assert!(permitted(older).contains("permit(:name, :dob)"));
        let empty = "  def customer_params\n    params.require(:customer).permit()\n  end\n";
        assert!(permitted(empty).contains("permit(:dob)"));

        // Everything permitted, nothing to do.
        let all = controller.replace(":address", ":address, :dob");
        let facts = SmartTagFacts {
            controller_source: Some(all),
            ..SmartTagFacts::default()
        };
        assert!(
            labels(&tag_of(form, &is_form, &facts))
                .iter()
                .all(|label| !label.starts_with("Permit"))
        );
    }

    #[test]
    fn test_extract_partial_needs_children() {
        let view = "<div class=\"card\">\n  <h2>Title</h2>\n  <p>Body</p>\n</div>\n";
        let offers_extract = |tag: &str| {
            let tag = tag_of(
                view,
                &|node: &Node| node.tag().as_deref() == Some(tag),
                &SmartTagFacts::default(),
            );
            labels(&tag)
                .iter()
                .any(|label| label == "Extract to Partial")
        };
        assert!(offers_extract("div"));
        assert!(!offers_extract("h2"));
    }

    #[test]
    fn test_field_tasks() {
        let form = "<%= form_with(model: @customer) do |form| %>\n  <%= form.text_field :first_name %>\n<% end %>\n";
        let is_field = helper_named("text_field");
        let tag = tag_of(form, &is_field, &SmartTagFacts::default());
        assert_eq!(
            labels(&tag),
            [
                "Change Field Type",
                "Add Validation",
                "Mark Required",
                "Add Placeholder",
                "Wrap in Turbo Frame",
                "Wrap in If",
            ]
        );
        let types = submenu(&tag, "Change Field Type");
        let email = types
            .iter()
            .find(|(label, _)| label == "email_field")
            .map(|(_, task)| *task);
        assert!(
            edit_of(form, email)
                .is_some_and(|code| code.contains("<%= form.email_field :first_name %>"))
        );
        assert!(types.iter().all(|(label, _)| label != "text_field"));
        assert!(types.iter().any(|(label, _)| label == "textarea"));
        let rails_7 = SmartTagFacts {
            rails_major_version: Some(7),
            ..SmartTagFacts::default()
        };
        assert!(
            submenu(&tag_of(form, &is_field, &rails_7), "Change Field Type")
                .iter()
                .any(|(label, _)| label == "text_area")
        );
        let Some(SmartTask::AddValidation { model, attribute }) = task(&tag, "Add Validation")
        else {
            panic!("no Add Validation task");
        };
        assert_eq!(
            (model.as_str(), attribute.as_str()),
            ("Customer", "first_name")
        );
        assert_eq!(model_file("Shop::LineItem"), "app/models/shop/line_item.rb");

        let required = edit_of(form, task(&tag, "Mark Required")).unwrap_or_default();
        assert!(required.contains("<%= form.text_field :first_name, required: true %>"));
        assert_eq!(
            edit_of(
                &required,
                task(
                    &tag_of(&required, &is_field, &SmartTagFacts::default()),
                    "Mark Optional"
                )
            )
            .as_deref(),
            Some(form)
        );
        assert!(
            edit_of(form, task(&tag, "Add Placeholder")).is_some_and(|code| code
                .contains("<%= form.text_field :first_name, placeholder: \"First name\" %>"))
        );
    }

    #[test]
    fn test_link_tasks() {
        let is_link = helper_named("link_to");
        let link = "<%= link_to \"Docs\", \"https://guides.rubyonrails.org\" %>\n";
        let tag = tag_of(link, &is_link, &SmartTagFacts::default());
        let new_tab = edit_of(link, task(&tag, "Open in New Tab")).unwrap_or_default();
        assert_eq!(
            new_tab,
            "<%= link_to \"Docs\", \"https://guides.rubyonrails.org\", target: \"_blank\" %>\n"
        );
        assert_eq!(
            edit_of(
                &new_tab,
                task(
                    &tag_of(&new_tab, &is_link, &SmartTagFacts::default()),
                    "Open in Same Tab"
                )
            )
            .as_deref(),
            Some(link)
        );
        assert!(task(&tag, "Go to Route").is_none());

        let destroy = "<%= link_to \"Destroy\", customer %>\n";
        let tag = tag_of(destroy, &is_link, &SmartTagFacts::default());
        assert_eq!(
            edit_of(destroy, task(&tag, "Make It a Delete Link")).as_deref(),
            Some("<%= link_to \"Destroy\", customer, data: { turbo_method: :delete } %>\n")
        );
        assert_eq!(
            edit_of(destroy, task(&tag, "Make It a Delete Button")).as_deref(),
            Some("<%= button_to \"Destroy\", customer, method: :delete %>\n")
        );
        assert!(matches!(
            task(&tag, "Go to Route"),
            Some(SmartTask::GoToRoute(name)) if name == "customer"
        ));

        assert_eq!(
            route_name("edit_customer_path(@customer)").as_deref(),
            Some("edit_customer")
        );
        assert_eq!(route_name("customers_url").as_deref(), Some("customers"));
        assert_eq!(route_name("@customer").as_deref(), Some("customer"));
        assert_eq!(route_name("\"/about\""), None);
        assert_eq!(route_name("customer.website"), None);

        let routes = "Rails.application.routes.draw do\n  # resources :posts\n  root \"home#index\"\n  get \"up\" => \"rails/health#show\", as: :rails_health_check\n  get \"home/index\"\n  resources :customers do\n    resource :mine, only: :show\n  end\nend\n";
        let line_of = |name: &str| {
            route_offset(routes, name).map(|offset| {
                routes[offset..]
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
        };
        assert_eq!(line_of("root").as_deref(), Some("root \"home#index\""));
        assert_eq!(
            line_of("rails_health_check").as_deref(),
            Some("get \"up\" => \"rails/health#show\", as: :rails_health_check")
        );
        assert_eq!(line_of("home_index").as_deref(), Some("get \"home/index\""));
        assert_eq!(
            line_of("edit_customer").as_deref(),
            Some("resources :customers do")
        );
        assert_eq!(
            line_of("customer_mine").as_deref(),
            Some("resource :mine, only: :show")
        );
        assert_eq!(line_of("posts"), None);
    }

    #[test]
    fn test_render_tasks() {
        let is_render = helper_named("render");
        let partial = "<% if customer.errors.any? %>\n  <p><%= customer.name %></p>\n<% end %>\n<%= form.text_field :name %>\n";
        let facts = SmartTagFacts {
            partial_exists: true,
            partial_source: Some(partial.to_string()),
            ..SmartTagFacts::default()
        };
        assert_eq!(partial_locals(partial), ["customer", "form"]);
        assert_eq!(
            partial_locals(
                "<%= form_with(model: post) do |form| %>\n  <%= form.label :title %>\n<% end %>"
            ),
            ["post"]
        );

        let view = "<div>\n  <%= render \"form\", customer: @customer %>\n</div>\n";
        let tag = tag_of(view, &is_render, &facts);
        assert!(matches!(
            task(&tag, "Open Partial"),
            Some(SmartTask::OpenPartial(path)) if path == "customers/_form"
        ));
        assert_eq!(
            edit_of(view, task(&tag, "Inline Partial")).as_deref(),
            Some(
                "<div>\n  <% if @customer.errors.any? %>\n    <p><%= @customer.name %></p>\n  <% end %>\n  <%= form.text_field :name %>\n</div>\n"
            )
        );
        // The view is a partial, so `form` is passed as itself.
        assert_eq!(
            edit_of(view, task(&tag, "Pass Locals")).as_deref(),
            Some("<div>\n  <%= render \"form\", customer: @customer, form: form %>\n</div>\n")
        );

        let collection = "<%= render @customers %>\n";
        let tag = tag_of(collection, &is_render, &SmartTagFacts::default());
        let looped = edit_of(collection, task(&tag, "Render with a Loop")).unwrap_or_default();
        assert_eq!(
            looped,
            "<% @customers.each do |customer| %>\n  <%= render customer %>\n<% end %>\n"
        );
        let is_loop = |node: &Node| each_parts(node).is_some();
        assert_eq!(
            edit_of(
                &looped,
                task(
                    &tag_of(&looped, &is_loop, &SmartTagFacts::default()),
                    "Render as Collection"
                )
            )
            .as_deref(),
            Some(collection)
        );
        let named = "<% @customers.each do |customer| %>\n  <%= render \"card\", customer: customer %>\n<% end %>\n";
        assert_eq!(
            edit_of(
                named,
                task(
                    &tag_of(named, &is_loop, &SmartTagFacts::default()),
                    "Render as Collection"
                )
            )
            .as_deref(),
            Some("<%= render partial: \"card\", collection: @customers, as: :customer %>\n")
        );
        let busy =
            "<% @customers.each do |customer| %>\n  <%= render customer %>\n  <hr>\n<% end %>\n";
        assert!(
            task(
                &tag_of(busy, &is_loop, &SmartTagFacts::default()),
                "Render as Collection"
            )
            .is_none()
        );
    }

    #[test]
    fn test_image_tasks() {
        let image = "<%= image_tag \"logo.png\" %>\n";
        let facts = SmartTagFacts {
            images: vec!["logo.png".to_string(), "icons/team-photo.jpg".to_string()],
            ..SmartTagFacts::default()
        };
        let tag = tag_of(image, &helper_named("image_tag"), &facts);
        let images = submenu(&tag, "Pick Image");
        assert_eq!(images.len(), 1);
        assert_eq!(
            edit_of(image, images.first().map(|(_, task)| *task)).as_deref(),
            Some("<%= image_tag \"icons/team-photo.jpg\" %>\n")
        );
        assert_eq!(
            edit_of(image, task(&tag, "Add Alt Text")).as_deref(),
            Some("<%= image_tag \"logo.png\", alt: \"Logo\" %>\n")
        );
        let element = "<img src=\"/team-photo.jpg\">\n";
        let tag = tag_of(element, &|node| node.tag().is_some(), &facts);
        assert_eq!(
            edit_of(element, task(&tag, "Add Alt Text")).as_deref(),
            Some("<img src=\"/team-photo.jpg\" alt=\"Team photo\">\n")
        );
    }

    #[test]
    fn test_general_tasks() {
        let view = "<% @customers.each do |customer| %>\n  <div class=\"card big\">\n    <%= customer.name %>\n  </div>\n<% end %>\n";
        let is_card = |node: &Node| node.tag().as_deref() == Some("div");
        let facts = SmartTagFacts {
            stimulus_controllers: vec!["hello".to_string(), "admin--users".to_string()],
            ..SmartTagFacts::default()
        };
        let tag = tag_of(view, &is_card, &facts);
        assert_eq!(
            edit_of(view, task(&tag, "Wrap in Turbo Frame")).as_deref(),
            Some(
                "<% @customers.each do |customer| %>\n  <%= turbo_frame_tag dom_id(customer) do %>\n    <div class=\"card big\">\n      <%= customer.name %>\n    </div>\n  <% end %>\n<% end %>\n"
            )
        );
        assert!(
            edit_of(view, task(&tag, "Wrap in If"))
                .is_some_and(|code| code.contains("  <% if true %>\n    <div class=\"card big\">"))
        );
        let controllers = submenu(&tag, "Attach Stimulus Controller");
        let attached =
            edit_of(view, controllers.first().map(|(_, task)| *task)).unwrap_or_default();
        assert!(attached.contains("<div class=\"card big\" data-controller=\"hello\">"));
        let again = tag_of(&attached, &is_card, &facts);
        let controllers = submenu(&again, "Attach Stimulus Controller");
        assert_eq!(controllers.len(), 1);
        assert!(
            edit_of(&attached, controllers.first().map(|(_, task)| *task))
                .is_some_and(|code| code.contains("data-controller=\"hello admin--users\""))
        );

        // Extracting the card passes the loop's record it uses.
        let nodes = parse_view(view).unwrap_or_default();
        let start = find(&nodes, &is_card).map_or(0, |node| node.range.start);
        let card = find(&nodes, &is_card).expect("the card");
        assert_eq!(partial_name_for(card), "card");
        let (partial, edit) = extract_partial(view, &nodes, start, "card").expect("the extract");
        assert_eq!(
            partial,
            "<div class=\"card big\">\n  <%= customer.name %>\n</div>\n"
        );
        assert_eq!(
            apply(view, &edit),
            "<% @customers.each do |customer| %>\n  <%= render \"card\", customer: customer %>\n<% end %>\n"
        );
        assert_eq!(
            partial_in_view_folder(VIEW_PATH, "card").as_deref(),
            Some("customers/_card")
        );

        // Text goes into the locale file under the view's scope.
        let heading = "<h1>Listing all customers!</h1>\n";
        let is_heading = |node: &Node| node.tag().as_deref() == Some("h1");
        assert!(task(&tag_of(heading, &is_heading, &facts), "Move Text to Locale").is_some());
        let nodes = parse_view(heading).unwrap_or_default();
        let (range, value) = find(&nodes, &is_heading)
            .and_then(locale_text)
            .expect("the heading's text");
        assert_eq!(
            (&heading[range], value.as_str()),
            ("Listing all customers!", "Listing all customers!")
        );
        assert_eq!(locale_key(&value), "listing_all_customers");
        assert_eq!(locale_scope(VIEW_PATH).as_deref(), Some("customers.form"));
        assert_eq!(
            locale_scope("app/views/admin/users/index.html.erb").as_deref(),
            Some("admin.users.index")
        );
    }
}
