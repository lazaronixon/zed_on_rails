//! What the inspector lists for a property that names something else in the
//! app: a route for a link's path, a column for a field, a partial for a
//! `render`, a Stimulus controller, the field a label is for.

use super::{Node, NodeKind, identifier_end, smart_tags::form_parts};
use crate::project_facts::{singularize, underscore};

/// The route helpers `config/routes.rb`'s `source` defines, each written as
/// a link takes it: with the records a member route needs, as
/// `edit_customer_path(customer)`.
pub(crate) fn route_helpers(source: &str) -> Vec<String> {
    struct Scope {
        /// What the routes in the block are named after, as `customer_`.
        prefix: String,
        /// The records the routes in the block take, as `customer`.
        records: Vec<String>,
    }
    let mut scopes = vec![Scope {
        prefix: String::new(),
        records: Vec::new(),
    }];
    let mut helpers = Vec::new();
    let mut push = |name: String, records: &[String]| {
        let helper = if records.is_empty() {
            format!("{name}_path")
        } else {
            format!("{name}_path({})", records.join(", "))
        };
        if !helpers.contains(&helper) {
            helpers.push(helper);
        }
    };
    for line in source.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let (prefix, records) = scopes
            .last()
            .map(|scope| (scope.prefix.clone(), scope.records.clone()))
            .unwrap_or_default();
        let opens_block = line.ends_with(" do") || line.contains(" do |");
        let mut inner = None;
        if let Some(rest) = line.strip_prefix("resources ") {
            if let Some(name) = symbol(rest) {
                let singular = singularize(&name);
                let mut member = records.clone();
                member.push(singular.clone());
                if !excluded(rest, "index") || !excluded(rest, "create") {
                    push(format!("{prefix}{name}"), &records);
                }
                if !excluded(rest, "new") {
                    push(format!("new_{prefix}{singular}"), &records);
                }
                if !excluded(rest, "show") || !excluded(rest, "update") {
                    push(format!("{prefix}{singular}"), &member);
                }
                if !excluded(rest, "edit") {
                    push(format!("edit_{prefix}{singular}"), &member);
                }
                inner = Some(Scope {
                    prefix: format!("{prefix}{singular}_"),
                    records: member,
                });
            }
        } else if let Some(rest) = line.strip_prefix("resource ") {
            if let Some(name) = symbol(rest) {
                push(format!("{prefix}{name}"), &records);
                if !excluded(rest, "new") {
                    push(format!("new_{prefix}{name}"), &records);
                }
                if !excluded(rest, "edit") {
                    push(format!("edit_{prefix}{name}"), &records);
                }
                inner = Some(Scope {
                    prefix: format!("{prefix}{name}_"),
                    records: records.clone(),
                });
            }
        } else if let Some(rest) = line.strip_prefix("namespace ") {
            if let Some(name) = symbol(rest) {
                inner = Some(Scope {
                    prefix: format!("{prefix}{name}_"),
                    records: records.clone(),
                });
            }
        } else if line.starts_with("root ") || line == "root" {
            push(format!("{prefix}root"), &records);
        } else if let Some(name) = named_route(line) {
            push(format!("{prefix}{name}"), &records);
        } else if let Some(name) = path_route(line) {
            push(format!("{prefix}{name}"), &records);
        }
        if opens_block {
            scopes.push(inner.unwrap_or(Scope { prefix, records }));
        } else if line == "end" && scopes.len() > 1 {
            scopes.pop();
        }
    }
    helpers
}

/// The name of a symbol or string that starts `text`, as `customers` for
/// `:customers, only: …`.
fn symbol(text: &str) -> Option<String> {
    let text = text.trim_start();
    let name = text
        .strip_prefix(':')
        .or_else(|| text.strip_prefix('"'))
        .or_else(|| text.strip_prefix('\''))?;
    let end = identifier_end(name, 0)?;
    Some(name[..end].to_string())
}

/// Whether a `resources` line's `only:` or `except:` leaves `action` out.
fn excluded(rest: &str, action: &str) -> bool {
    let has = |list: &str| list.contains(&format!(":{action}")) || list.contains(action);
    if let Some((_, only)) = rest.split_once("only:") {
        return !has(only);
    }
    if let Some((_, except)) = rest.split_once("except:") {
        return has(except);
    }
    false
}

/// The name an `as:` gives a route.
fn named_route(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("as:")?;
    symbol(rest)
}

/// The name Rails gives a route such as `get "home/index"`, from its path.
fn path_route(line: &str) -> Option<String> {
    let rest = ["get ", "post ", "patch ", "put ", "delete ", "match "]
        .iter()
        .find_map(|verb| line.strip_prefix(verb))?
        .trim_start();
    let quote = rest
        .chars()
        .next()
        .filter(|quote| matches!(quote, '"' | '\''))?;
    let path = rest.get(1..)?.split(quote).next()?;
    let path = path.trim_matches('/');
    if path.is_empty() || path.contains(':') || path.contains('*') || path.contains('(') {
        return None;
    }
    let name = path.replace(['/', '-', '.'], "_");
    // A path given to a controller with `to:` is named the same.
    Some(name)
}

/// The identifier Stimulus registers a controller under, as `admin--users`
/// for `admin/users_controller.js`, from the name the app's facts give it.
pub(crate) fn stimulus_identifier(name: &str) -> String {
    name.replace('/', "--").replace('_', "-")
}

/// The partial `partial` (`posts/form`) as a `render` in the view folder
/// `folder` names it: by its file name alone when it's in that folder.
pub(crate) fn partial_reference(partial: &str, folder: Option<&str>) -> String {
    match partial.rsplit_once('/') {
        Some((directory, name)) if Some(directory) == folder => name.to_string(),
        _ => partial.to_string(),
    }
}

/// The ids of the fields in `nodes`, which a label's `for` can name: those
/// written, and those Rails gives the fields of a form builder or of a
/// `_tag` helper.
pub(crate) fn field_ids(nodes: &[Node]) -> Vec<String> {
    let mut ids = Vec::new();
    collect_field_ids(nodes, None, &mut ids);
    ids
}

fn collect_field_ids(nodes: &[Node], form_model: Option<&str>, ids: &mut Vec<String>) {
    fn push(ids: &mut Vec<String>, id: String) {
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    for node in nodes {
        let mut model = form_model.map(str::to_string);
        if let Some(tag) = node.tag()
            && matches!(tag.as_str(), "input" | "select" | "textarea")
            && let Some(id) = node.attribute("id").and_then(|id| id.value.clone())
            && !id.contains("<%")
        {
            push(ids, id);
        }
        if let Some(call) = node.helper() {
            let name = call
                .positional_code(0)
                .map(|code| {
                    code.trim()
                        .trim_start_matches(':')
                        .trim_matches(['"', '\''])
                })
                .filter(|name| identifier_end(name, 0) == Some(name.len()))
                .map(str::to_string);
            let is_field = call.spec().is_some()
                && !matches!(call.name.as_str(), "label" | "submit" | "button")
                && matches!(node.kind, NodeKind::Output(_));
            match (&call.receiver, name) {
                (Some(_), Some(name)) if is_field => {
                    if let Some(model) = &form_model {
                        push(ids, format!("{model}_{name}"));
                    }
                }
                (None, Some(name)) if call.name.ends_with("_tag") && call.name != "label_tag" => {
                    push(ids, name);
                }
                _ => {}
            }
        }
        if let Some((_, Some(record))) = form_parts(node) {
            let record = record.trim_start_matches('@');
            let class = record.rsplit("::").next().unwrap_or(record);
            model = Some(underscore(class));
        }
        collect_field_ids(&node.children, model.as_deref(), ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::erb_editor::parse_view;

    #[test]
    fn test_route_helpers() {
        let source = r#"Rails.application.routes.draw do
  root "home#index"
  get "up" => "rails/health#show", as: :rails_health_check
  get "home/index"
  resources :customers do
    resource :mine
  end
  namespace :admin do
    resources :users, only: [:index, :show]
  end
end
"#;
        assert_eq!(
            route_helpers(source),
            [
                "root_path",
                "rails_health_check_path",
                "home_index_path",
                "customers_path",
                "new_customer_path",
                "customer_path(customer)",
                "edit_customer_path(customer)",
                "customer_mine_path(customer)",
                "new_customer_mine_path(customer)",
                "edit_customer_mine_path(customer)",
                "admin_users_path",
                "admin_user_path(user)",
            ]
        );
    }

    #[test]
    fn test_field_ids() {
        let view = r#"<%= form_with(model: customer) do |form| %>
  <%= form.label :name %>
  <%= form.text_field :name %>
  <%= form.submit %>
<% end %>
<input id="search">
<%= text_field_tag :query %>
"#;
        let Ok(nodes) = parse_view(view) else {
            panic!("the view should parse");
        };
        assert_eq!(field_ids(&nodes), ["customer_name", "search", "query"]);
    }

    #[test]
    fn test_names() {
        assert_eq!(stimulus_identifier("admin/user_list"), "admin--user-list");
        assert_eq!(
            partial_reference("customers/form", Some("customers")),
            "form"
        );
        assert_eq!(
            partial_reference("shared/header", Some("customers")),
            "shared/header"
        );
    }
}
