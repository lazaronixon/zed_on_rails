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
    settings_layout::{self, ScrollingContent},
    validation_dialog::{is_identifier, method_option, words},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NestedAttributesOptions {
    /// Association names, separated by spaces or commas.
    pub associations: String,
    pub allow_destroy: bool,
    /// `all_blank`, or a method that takes the attributes.
    pub reject_if: String,
    pub limit: String,
    pub update_only: bool,
}

impl NestedAttributesOptions {
    /// The Ruby code for these nested attributes, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let associations = words(&self.associations);
        if associations.is_empty() {
            return Err("Enter the associations.");
        }
        if !associations
            .iter()
            .all(|association| is_identifier(association) && !association.ends_with(['?', '!']))
        {
            return Err("Each association must be a Ruby identifier.");
        }
        let mut code = format!(
            "accepts_nested_attributes_for {}",
            associations
                .iter()
                .map(|association| format!(":{association}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        if self.allow_destroy {
            code.push_str(", allow_destroy: true");
        }
        if let Some(option) = method_option(
            "reject_if",
            &self.reject_if,
            "Reject if takes all_blank or a method name.",
        )? {
            code.push_str(", ");
            code.push_str(&option);
        }
        let limit = self.limit.trim();
        if !limit.is_empty() {
            match limit.parse::<u32>() {
                Ok(limit) if limit > 0 => code.push_str(&format!(", limit: {limit}")),
                _ => return Err("The limit must be a whole number."),
            }
        }
        if self.update_only {
            code.push_str(", update_only: true");
        }
        Ok(code)
    }
}

pub(crate) struct NestedAttributesDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    associations_input: Entity<InputField>,
    reject_if_input: Entity<InputField>,
    limit_input: Entity<InputField>,
    allow_destroy: bool,
    update_only: bool,
    error: Option<SharedString>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
}

impl NestedAttributesDialog {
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
            facts: ProjectFacts::default(),
            _load_facts: ProjectFacts::load_into(&editor, cx, |this: &mut Self, facts| {
                this.facts = facts
            }),
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            associations_input: cx.new(|cx| InputField::new(window, cx, "comments").tab_index(0)),
            reject_if_input: cx.new(|cx| InputField::new(window, cx, "all_blank").tab_index(0)),
            limit_input: cx.new(|cx| InputField::new(window, cx, "10").tab_index(0)),
            allow_destroy: false,
            update_only: false,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> NestedAttributesOptions {
        NestedAttributesOptions {
            associations: self.associations_input.read(cx).text(cx),
            allow_destroy: self.allow_destroy,
            reject_if: self.reject_if_input.read(cx).text(cx),
            limit: self.limit_input.read(cx).text(cx),
            update_only: self.update_only,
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

    fn render_nested_attributes_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Associations",
                Some("The associations whose attributes the record accepts.".into()),
                combo_box(
                    "nested-associations",
                    &self.associations_input,
                    self.facts.items(Source::FileAssociations),
                    true,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Allow destroy",
                Some("Delete a record when its attributes include _destroy.".into()),
                settings_layout::switch(
                    "allow-destroy",
                    self.allow_destroy,
                    cx.weak_entity(),
                    |this, value| this.allow_destroy = value,
                ),
            ),
            settings_layout::row(
                "Reject if",
                Some(
                    "all_blank, or a method that takes the attributes and returns true to skip them. Leave empty to accept every record."
                        .into(),
                ),
                combo_box(
                    "nested-reject-if",
                    &self.reject_if_input,
                    std::iter::once("all_blank".to_string())
                        .chain(self.facts.items(Source::Methods))
                        .collect(),
                    false,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Limit",
                Some("The most records accepted at once. Leave empty for no limit.".into()),
                settings_layout::text_input(&self.limit_input),
            ),
            settings_layout::row(
                "Update only",
                Some("For a one-to-one association, update the existing record instead of replacing it.".into()),
                settings_layout::switch(
                    "update-only",
                    self.update_only,
                    cx.weak_entity(),
                    |this, value| this.update_only = value,
                ),
            ),
        ];
        settings_layout::group("Nested attributes", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for NestedAttributesDialog {}

impl ModalView for NestedAttributesDialog {}

impl Focusable for NestedAttributesDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.associations_input.read(cx).focus_handle(cx)
    }
}

impl Render for NestedAttributesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let items = self.render_nested_attributes_section(window, cx);
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsNestedAttributesDialog")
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
                Modal::new("rails-nested-attributes", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Nested Attributes")
                            .description(
                                "Adds an Active Record accepts_nested_attributes_for at the cursor.",
                            )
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
                                        settings_layout::api_documentation_url(
                                            "classes/ActiveRecord/NestedAttributes/ClassMethods.html#method-i-accepts_nested_attributes_for",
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

    fn nested(associations: &str) -> NestedAttributesOptions {
        NestedAttributesOptions {
            associations: associations.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_nested_attributes_code() {
        assert_eq!(
            nested("comments").code(),
            Ok("accepts_nested_attributes_for :comments".to_string())
        );
        assert_eq!(
            NestedAttributesOptions {
                allow_destroy: true,
                reject_if: ":all_blank".to_string(),
                limit: " 10 ".to_string(),
                ..nested("comments, tags")
            }
            .code(),
            Ok(
                "accepts_nested_attributes_for :comments, :tags, allow_destroy: true, \
                reject_if: :all_blank, limit: 10"
                    .to_string()
            )
        );
        assert_eq!(
            NestedAttributesOptions {
                reject_if: "blank_profile?".to_string(),
                update_only: true,
                ..nested("profile")
            }
            .code(),
            Ok(
                "accepts_nested_attributes_for :profile, reject_if: :blank_profile?, update_only: true"
                    .to_string()
            )
        );
        assert_eq!(
            NestedAttributesOptions {
                reject_if: "attributes[\"title\"].blank?".to_string(),
                ..nested("profile")
            }
            .code(),
            Err("Reject if takes all_blank or a method name.")
        );
    }

    #[test]
    fn test_nested_attributes_errors() {
        assert_eq!(nested(" ").code(), Err("Enter the associations."));
        assert_eq!(
            nested("comments?").code(),
            Err("Each association must be a Ruby identifier.")
        );
        assert_eq!(
            NestedAttributesOptions {
                limit: "ten".to_string(),
                ..nested("comments")
            }
            .code(),
            Err("The limit must be a whole number.")
        );
    }
}
