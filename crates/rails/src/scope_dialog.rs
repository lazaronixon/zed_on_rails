use std::rc::Rc;

use editor::Editor;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, WeakEntity,
    Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::is_identifier,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopeOptions {
    /// Write a `default_scope`, which has no name or arguments.
    pub default: bool,
    pub name: String,
    /// The lambda's parameters, such as `time`.
    pub arguments: String,
    /// The query, such as `where(published: true)`.
    pub body: String,
    /// `all_queries: true`, for a `default_scope`.
    pub all_queries: bool,
}

impl ScopeOptions {
    /// The Ruby code for this scope, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        if self.default {
            let body = self.body.trim();
            if body.is_empty() {
                return Err("Enter the query.");
            }
            let mut code = format!("default_scope -> {{ {body} }}");
            if self.all_queries {
                code.push_str(", all_queries: true");
            }
            return Ok(code);
        }
        let name = self.name.trim().trim_start_matches(':');
        if name.is_empty() {
            return Err("Enter the name of the scope.");
        }
        if !is_identifier(name) || name.ends_with(['?', '!']) {
            return Err("The scope name must be a Ruby identifier.");
        }
        let body = self.body.trim();
        if body.is_empty() {
            return Err("Enter the query.");
        }
        let arguments = self
            .arguments
            .trim()
            .trim_start_matches(['(', '|'])
            .trim_end_matches([')', '|'])
            .trim();
        let lambda = if arguments.is_empty() {
            "->".to_string()
        } else {
            format!("->({arguments})")
        };
        Ok(format!("scope :{name}, {lambda} {{ {body} }}"))
    }
}

pub(crate) struct ScopeDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    arguments_input: Entity<InputField>,
    body_input: Entity<InputField>,
    default: bool,
    all_queries: bool,
    error: Option<SharedString>,
}

impl ScopeDialog {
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
        Self {
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            name_input: cx.new(|cx| InputField::new(window, cx, "published_since").tab_index(0)),
            arguments_input: cx.new(|cx| InputField::new(window, cx, "time").tab_index(0)),
            body_input: cx
                .new(|cx| InputField::new(window, cx, Self::body_placeholder(false)).tab_index(0)),
            default: false,
            all_queries: false,
            error: None,
        }
    }

    fn body_placeholder(default: bool) -> &'static str {
        if default {
            "where removed_at: nil"
        } else {
            "where published: true, published_at: time.."
        }
    }

    fn set_default(&mut self, default: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.default = default;
        self.body_input.update(cx, |input, cx| {
            input
                .editor()
                .set_placeholder_text(Self::body_placeholder(default), window, cx)
        });
        self.error = None;
        cx.notify();
    }

    fn options(&self, cx: &App) -> ScopeOptions {
        ScopeOptions {
            default: self.default,
            name: self.name_input.read(cx).text(cx),
            arguments: self.arguments_input.read(cx).text(cx),
            body: self.body_input.read(cx).text(cx),
            all_queries: self.all_queries,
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

    fn render_scope_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let type_label = |default: bool| if default { "Default scope" } else { "Scope" };
        let type_entries = [false, true]
            .into_iter()
            .map(|default| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: type_label(default).into(),
                    on_select: Rc::new(move |window, cx| {
                        this.update(cx, |this, cx| this.set_default(default, window, cx))
                            .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![settings_layout::row(
            "Type",
            Some(if self.default {
                "A default_scope applies its query to every query on the model.".into()
            } else {
                "A named scope, called on the model.".into()
            }),
            settings_layout::dropdown(
                "scope-type",
                type_label(self.default),
                type_entries,
                window,
                cx,
            ),
        )];
        if self.default {
            rows.push(settings_layout::row(
                "Query",
                Some("Applied to every query on the model.".into()),
                settings_layout::text_input(&self.body_input),
            ));
            rows.push(settings_layout::row(
                "All queries",
                Some("Also apply it when a record is updated or deleted.".into()),
                settings_layout::switch(
                    "all-queries",
                    self.all_queries,
                    cx.weak_entity(),
                    |this, value| this.all_queries = value,
                ),
            ));
        } else {
            rows.push(settings_layout::row(
                "Name",
                Some("Called on the model, as in Post.published_since.".into()),
                settings_layout::text_input(&self.name_input),
            ));
            rows.push(settings_layout::row(
                "Arguments",
                Some("The scope's parameters, such as time. Leave empty for none.".into()),
                settings_layout::text_input(&self.arguments_input),
            ));
            rows.push(settings_layout::row(
                "Query",
                Some("The Active Record query the scope returns.".into()),
                settings_layout::text_input(&self.body_input),
            ));
        }
        settings_layout::group("Scope", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for ScopeDialog {}

impl ModalView for ScopeDialog {}

impl Focusable for ScopeDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.default {
            self.body_input.read(cx).focus_handle(cx)
        } else {
            self.name_input.read(cx).focus_handle(cx)
        }
    }
}

impl Render for ScopeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let (description, documentation_page) = if self.default {
            (
                "Adds an Active Record default_scope at the cursor.",
                "classes/ActiveRecord/Scoping/Default/ClassMethods.html#method-i-default_scope",
            )
        } else {
            (
                "Adds an Active Record scope at the cursor.",
                "classes/ActiveRecord/Scoping/Named/ClassMethods.html#method-i-scope",
            )
        };
        let items = self.render_scope_section(window, cx);
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsScopeDialog")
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
                Modal::new("rails-scope", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Scope")
                            .description(description)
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
                                        settings_layout::api_documentation_url(documentation_page),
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

    fn scope(name: &str, arguments: &str, body: &str) -> ScopeOptions {
        ScopeOptions {
            name: name.to_string(),
            arguments: arguments.to_string(),
            body: body.to_string(),
            ..ScopeOptions::default()
        }
    }

    fn default_scope(body: &str, all_queries: bool) -> ScopeOptions {
        ScopeOptions {
            default: true,
            body: body.to_string(),
            all_queries,
            ..ScopeOptions::default()
        }
    }

    #[test]
    fn test_default_scope_code() {
        assert_eq!(
            default_scope("where(removed_at: nil)", false).code(),
            Ok("default_scope -> { where(removed_at: nil) }".to_string())
        );
        assert_eq!(
            default_scope("where(blog_id: Current.blog_id)", true).code(),
            Ok(
                "default_scope -> { where(blog_id: Current.blog_id) }, all_queries: true"
                    .to_string()
            )
        );
        assert_eq!(default_scope(" ", false).code(), Err("Enter the query."));
    }

    #[test]
    fn test_code() {
        assert_eq!(
            scope("published", "", "where(published: true)").code(),
            Ok("scope :published, -> { where(published: true) }".to_string())
        );
        assert_eq!(
            scope(":since", "(time)", "where(created_at: time..)").code(),
            Ok("scope :since, ->(time) { where(created_at: time..) }".to_string())
        );
        assert_eq!(
            scope("between", "|from, to|", "where(created_at: from..to)").code(),
            Ok("scope :between, ->(from, to) { where(created_at: from..to) }".to_string())
        );
    }

    #[test]
    fn test_errors() {
        assert_eq!(
            scope("", "", "all").code(),
            Err("Enter the name of the scope.")
        );
        assert_eq!(
            scope("Published", "", "all").code(),
            Err("The scope name must be a Ruby identifier.")
        );
        assert_eq!(scope("published", "", " ").code(), Err("Enter the query."));
    }
}
