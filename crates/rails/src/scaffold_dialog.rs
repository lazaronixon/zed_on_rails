//! The view designer's scaffold component: a dialog that writes a model's
//! form, list or details as Rails' scaffold writes them.

use std::{path::PathBuf, rc::Rc};

use gpui::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, Render, Task, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use util::ResultExt as _;
use workspace::ModalView;

use crate::{
    erb_editor::{COLUMNS_WITHOUT_FIELDS, error_messages, field_method},
    locale_editor::humanize,
    project_facts::{ProjectFacts, Source, pluralize, underscore},
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// What the dialog writes, each as a part of Rails' scaffold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Template {
    /// The form of `_form.html.erb`.
    Form,
    /// The records of `index.html.erb`, each with its details and a link to
    /// it.
    List,
    /// One record's details, as the model's partial shows them.
    Details,
}

impl Template {
    const ALL: [Template; 3] = [Template::Form, Template::List, Template::Details];

    fn label(self) -> &'static str {
        match self {
            Template::Form => "Form",
            Template::List => "List",
            Template::Details => "Details",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Template::Form => "A form_with with a field for each column, as in _form.html.erb.",
            Template::List => {
                "Each record, through the model's partial when it has one, and a link to it, as in index.html.erb."
            }
            Template::Details => "One record's columns, as its partial shows them.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScaffoldOptions {
    pub(crate) template: Template,
    /// The model's class.
    pub(crate) model: String,
    /// The columns to show, each with its type.
    pub(crate) columns: Vec<(String, String)>,
    /// Whether the view is a partial, whose record is a local variable
    /// rather than an instance variable.
    pub(crate) partial: bool,
    /// Whether the model has its own partial, as `customers/_customer`,
    /// which a list renders for each record.
    pub(crate) model_partial: bool,
    pub(crate) rails_major_version: Option<u32>,
}

impl ScaffoldOptions {
    /// Whether the markup shows the columns itself, rather than rendering
    /// the model's partial.
    pub(crate) fn shows_columns(&self) -> bool {
        !(self.template == Template::List && self.model_partial)
    }

    /// The markup, or what's missing to write it.
    pub(crate) fn code(&self) -> Result<String, &'static str> {
        if self.model.is_empty() {
            return Err("Pick a model.");
        }
        if self.shows_columns() && self.columns.is_empty() {
            return Err("Pick at least one column.");
        }
        let singular = underscore(self.model.rsplit("::").next().unwrap_or(&self.model));
        let plural = pluralize(&singular);
        let record = if self.partial {
            singular.clone()
        } else {
            format!("@{singular}")
        };
        Ok(match self.template {
            Template::Form => {
                let mut parts = vec![indent(&error_messages(&record))];
                parts.extend(self.columns.iter().map(|(column, kind)| {
                    format!(
                        "  <div>\n    <%= form.label :{column}, style: \"display: block\" %>\n    <%= form.{} :{column} %>\n  </div>",
                        field_method(kind, self.rails_major_version)
                    )
                }));
                parts.push("  <div>\n    <%= form.submit %>\n  </div>".to_string());
                format!(
                    "<%= form_with(model: {record}) do |form| %>\n{}\n<% end %>",
                    parts.join("\n\n")
                )
            }
            Template::List => {
                let words = singular.replace('_', " ");
                let record = if self.model_partial {
                    format!("    <%= render {singular} %>")
                } else {
                    indent(&indent(&details(&singular, &self.columns)))
                };
                format!(
                    "<div id=\"{plural}\">\n  <% @{plural}.each do |{singular}| %>\n{record}\n    <p>\n      <%= link_to \"Show this {words}\", {singular} %>\n    </p>\n  <% end %>\n</div>"
                )
            }
            Template::Details => details(&record, &self.columns),
        })
    }
}

/// The details of the record `record`, as the scaffold's partial shows them,
/// with a blank line after each column.
fn details(record: &str, columns: &[(String, String)]) -> String {
    let rows = columns
        .iter()
        .map(|(column, _)| {
            format!(
                "  <div>\n    <strong>{}:</strong>\n    <%= {record}.{column} %>\n  </div>\n\n",
                humanize(column)
            )
        })
        .collect::<String>();
    format!("<div id=\"<%= dom_id {record} %>\">\n{rows}</div>")
}

/// The partial `render record` shows for a record of the model `class`, as
/// `to_partial_path` names it: `shop/line_items/line_item` for
/// `Shop::LineItem`.
fn model_partial_name(class: &str) -> String {
    let mut segments = class.split("::").map(underscore).collect::<Vec<_>>();
    let singular = segments.pop().unwrap_or_default();
    segments.push(pluralize(&singular));
    segments.push(singular);
    segments.join("/")
}

/// `text` with each line that isn't blank indented by a step.
fn indent(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("  {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) struct ScaffoldDialog {
    focus_handle: FocusHandle,
    content: ScrollingContent,
    facts: Option<ProjectFacts>,
    template: Template,
    /// The model picked, or `None` for the view's own or the first.
    model: Option<String>,
    /// The model of the view's folder, picked until another is.
    view_model: Option<String>,
    /// The columns unchecked, which the markup leaves out.
    unchecked: Vec<String>,
    partial: bool,
    on_insert: Rc<dyn Fn(String, &mut Window, &mut App)>,
    _load_facts: Task<()>,
}

impl ScaffoldDialog {
    pub(crate) fn new(
        app_root: PathBuf,
        view_model: Option<String>,
        partial: bool,
        on_insert: Rc<dyn Fn(String, &mut Window, &mut App)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let load_facts = ProjectFacts::load_root_into(app_root, cx, |this: &mut Self, facts| {
            this.facts = Some(facts)
        });
        Self {
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(),
            facts: None,
            template: Template::Form,
            model: None,
            view_model,
            unchecked: Vec::new(),
            partial,
            on_insert,
            _load_facts: load_facts,
        }
    }

    /// The models that have a table.
    fn models(&self) -> Vec<String> {
        let Some(facts) = &self.facts else {
            return Vec::new();
        };
        facts
            .items(Source::Models)
            .into_iter()
            .filter(|model| !facts.typed_columns_of_model(model).is_empty())
            .collect()
    }

    fn picked_model(&self) -> Option<String> {
        let models = self.models();
        self.model
            .clone()
            .filter(|model| models.contains(model))
            .or_else(|| {
                self.view_model
                    .clone()
                    .filter(|model| models.contains(model))
            })
            .or_else(|| models.first().cloned())
    }

    /// The model's columns a scaffold shows, each with its type.
    fn columns(&self, model: &str) -> Vec<(String, String)> {
        self.facts
            .as_ref()
            .map(|facts| facts.typed_columns_of_model(model))
            .unwrap_or_default()
            .into_iter()
            .filter(|(column, _)| !COLUMNS_WITHOUT_FIELDS.contains(&column.as_str()))
            .collect()
    }

    fn options(&self) -> ScaffoldOptions {
        let model = self.picked_model().unwrap_or_default();
        let columns = self
            .columns(&model)
            .into_iter()
            .filter(|(column, _)| !self.unchecked.contains(column))
            .collect();
        let model_partial = self.facts.as_ref().is_some_and(|facts| {
            facts
                .items(Source::Partials)
                .contains(&model_partial_name(&model))
        });
        ScaffoldOptions {
            template: self.template,
            model_partial,
            rails_major_version: self
                .facts
                .as_ref()
                .and_then(|facts| facts.rails_major_version()),
            model,
            columns,
            partial: self.partial,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.insert(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(code) = self.options().code() else {
            return;
        };
        cx.emit(DismissEvent);
        (self.on_insert)(code, window, cx);
    }

    fn render_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let models = self.models();
        let model = self.picked_model();
        let model_control = match (&self.facts, &model) {
            (None, _) => Label::new("Reading the schema…")
                .color(Color::Muted)
                .into_any_element(),
            (Some(_), None) => Label::new("No model has a table in db/schema.rb")
                .color(Color::Muted)
                .into_any_element(),
            (Some(_), Some(model)) => settings_layout::dropdown(
                "scaffold-model",
                model.clone(),
                models
                    .into_iter()
                    .map(|model| {
                        let this = this.clone();
                        DropdownEntry {
                            label: model.clone().into(),
                            on_select: Rc::new(move |_, cx| {
                                let model = model.clone();
                                this.update(cx, |this, cx| {
                                    this.model = Some(model);
                                    this.unchecked.clear();
                                    cx.notify();
                                })
                                .log_err();
                            }),
                        }
                    })
                    .collect(),
                window,
                cx,
            ),
        };
        let template_control = settings_layout::dropdown(
            "scaffold-template",
            self.template.label(),
            Template::ALL
                .into_iter()
                .map(|template| {
                    let this = this.clone();
                    DropdownEntry {
                        label: template.label().into(),
                        on_select: Rc::new(move |_, cx| {
                            this.update(cx, |this, cx| {
                                this.template = template;
                                cx.notify();
                            })
                            .log_err();
                        }),
                    }
                })
                .collect(),
            window,
            cx,
        );
        let mut rows = vec![
            settings_layout::row(
                "Model",
                Some("The models with a table in db/schema.rb.".into()),
                model_control,
            ),
            settings_layout::row(
                "Template",
                Some(self.template.description().into()),
                template_control,
            ),
        ];
        if let Some(model) = &model
            && self.options().shows_columns()
        {
            let columns = self
                .columns(model)
                .into_iter()
                .map(|(column, _)| SharedString::from(column))
                .collect::<Vec<_>>();
            let picked = columns
                .iter()
                .filter(|column| !self.unchecked.iter().any(|unchecked| unchecked == *column))
                .cloned()
                .collect::<Vec<_>>();
            rows.push(settings_layout::row(
                "Columns",
                Some("Leaves out the id and the timestamps, as the scaffold does.".into()),
                settings_layout::multi_select(
                    &format!("scaffold-columns-{model}"),
                    columns,
                    &picked,
                    "None",
                    Rc::new(move |column, _, cx| {
                        this.update(cx, |this, cx| {
                            let column = column.to_string();
                            match this.unchecked.iter().position(|other| *other == column) {
                                Some(index) => {
                                    this.unchecked.remove(index);
                                }
                                None => this.unchecked.push(column),
                            }
                            cx.notify();
                        })
                        .log_err();
                    }),
                    window,
                    cx,
                ),
            ));
        }
        settings_layout::group("Scaffold", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for ScaffoldDialog {}

impl ModalView for ScaffoldDialog {}

impl Focusable for ScaffoldDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ScaffoldDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options().code();
        let invalid = code.is_err();
        let items = self.render_rows(window, cx);
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsScaffoldDialog")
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
                Modal::new("rails-scaffold", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Scaffold")
                            .description(
                                "Writes a model's form, list or details as Rails' scaffold does.",
                            )
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new().end_slot(
                            Button::new("insert", "Insert")
                                .style(ButtonStyle::Subtle)
                                .disabled(invalid)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.insert(window, cx)),
                                ),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(template: Template, partial: bool) -> ScaffoldOptions {
        ScaffoldOptions {
            template,
            model: "Customer".to_string(),
            columns: vec![
                ("name".to_string(), "string".to_string()),
                ("dob".to_string(), "date".to_string()),
            ],
            partial,
            model_partial: false,
            rails_major_version: Some(8),
        }
    }

    #[test]
    fn test_scaffold_form() {
        assert_eq!(
            options(Template::Form, true).code().as_deref(),
            Ok(
                "<%= form_with(model: customer) do |form| %>
  <% if customer.errors.any? %>
    <div style=\"color: red\">
      <h2><%= pluralize(customer.errors.count, \"error\") %> prohibited this customer from being saved:</h2>

      <ul>
        <% customer.errors.each do |error| %>
          <li><%= error.full_message %></li>
        <% end %>
      </ul>
    </div>
  <% end %>

  <div>
    <%= form.label :name, style: \"display: block\" %>
    <%= form.text_field :name %>
  </div>

  <div>
    <%= form.label :dob, style: \"display: block\" %>
    <%= form.date_field :dob %>
  </div>

  <div>
    <%= form.submit %>
  </div>
<% end %>"
            )
        );
        assert!(
            options(Template::Form, false)
                .code()
                .is_ok_and(|code| code.starts_with("<%= form_with(model: @customer) do |form| %>"))
        );
        let notes = |rails_major_version| {
            ScaffoldOptions {
                columns: vec![
                    ("notes".to_string(), "text".to_string()),
                    ("active".to_string(), "boolean".to_string()),
                    ("price".to_string(), "decimal".to_string()),
                ],
                rails_major_version,
                ..options(Template::Form, false)
            }
            .code()
            .unwrap_or_default()
        };
        let rails_8 = notes(Some(8));
        assert!(rails_8.contains("form.textarea :notes"));
        assert!(rails_8.contains("form.checkbox :active"));
        assert!(rails_8.contains("form.text_field :price"));
        let rails_7 = notes(Some(7));
        assert!(rails_7.contains("form.text_area :notes"));
        assert!(rails_7.contains("form.check_box :active"));
    }

    #[test]
    fn test_scaffold_list_and_details() {
        assert_eq!(
            options(Template::List, false).code().as_deref(),
            Ok("<div id=\"customers\">
  <% @customers.each do |customer| %>
    <div id=\"<%= dom_id customer %>\">
      <div>
        <strong>Name:</strong>
        <%= customer.name %>
      </div>

      <div>
        <strong>Dob:</strong>
        <%= customer.dob %>
      </div>

    </div>
    <p>
      <%= link_to \"Show this customer\", customer %>
    </p>
  <% end %>
</div>")
        );
        let with_partial = ScaffoldOptions {
            model_partial: true,
            columns: Vec::new(),
            ..options(Template::List, false)
        };
        assert_eq!(
            with_partial.code().as_deref(),
            Ok("<div id=\"customers\">
  <% @customers.each do |customer| %>
    <%= render customer %>
    <p>
      <%= link_to \"Show this customer\", customer %>
    </p>
  <% end %>
</div>")
        );
        assert_eq!(
            options(Template::Details, false).code().as_deref(),
            Ok("<div id=\"<%= dom_id @customer %>\">
  <div>
    <strong>Name:</strong>
    <%= @customer.name %>
  </div>

  <div>
    <strong>Dob:</strong>
    <%= @customer.dob %>
  </div>

</div>")
        );
        assert_eq!(model_partial_name("Customer"), "customers/customer");
        assert_eq!(
            model_partial_name("Shop::LineItem"),
            "shop/line_items/line_item"
        );
    }

    #[test]
    fn test_scaffold_names_and_errors() {
        let line_items = ScaffoldOptions {
            model: "Shop::LineItem".to_string(),
            ..options(Template::List, false)
        };
        assert!(line_items.code().is_ok_and(|code| {
            code.contains("<% @line_items.each do |line_item| %>")
                && code.contains("link_to \"Show this line item\", line_item")
        }));
        assert_eq!(
            ScaffoldOptions {
                model: String::new(),
                ..options(Template::Form, false)
            }
            .code(),
            Err("Pick a model.")
        );
        assert_eq!(
            ScaffoldOptions {
                columns: Vec::new(),
                ..options(Template::Form, false)
            }
            .code(),
            Err("Pick at least one column.")
        );
    }
}
