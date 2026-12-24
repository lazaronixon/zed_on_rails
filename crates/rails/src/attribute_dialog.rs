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

/// The types Active Model registers, as `attribute` takes them.
const ATTRIBUTE_TYPES: [(&str, &str); 11] = [
    ("string", "String"),
    ("immutable_string", "Immutable string"),
    ("integer", "Integer"),
    ("big_integer", "Big integer"),
    ("float", "Float"),
    ("decimal", "Decimal"),
    ("boolean", "Boolean"),
    ("date", "Date"),
    ("datetime", "Date and time"),
    ("time", "Time"),
    ("binary", "Binary"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeOptions {
    pub name: String,
    pub attribute_type: &'static str,
    /// A Ruby value, written as is.
    pub default: String,
}

impl Default for AttributeOptions {
    fn default() -> Self {
        Self {
            name: String::new(),
            attribute_type: ATTRIBUTE_TYPES[0].0,
            default: String::new(),
        }
    }
}

impl AttributeOptions {
    /// The Ruby code for this attribute, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let name = self.name.trim().trim_start_matches(':');
        if name.is_empty() {
            return Err("Enter the name of the attribute.");
        }
        if !is_identifier(name) || name.ends_with(['?', '!']) {
            return Err("The attribute name must be a Ruby identifier.");
        }
        let mut code = format!("attribute :{name}, :{}", self.attribute_type);
        let default = self.default.trim();
        if !default.is_empty() {
            code.push_str(&format!(", default: {default}"));
        }
        Ok(code)
    }
}

pub(crate) struct AttributeDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    default_input: Entity<InputField>,
    attribute_type: &'static str,
    error: Option<SharedString>,
}

impl AttributeDialog {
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
            name_input: cx.new(|cx| InputField::new(window, cx, "locale").tab_index(0)),
            default_input: cx.new(|cx| InputField::new(window, cx, "\"en\"").tab_index(0)),
            attribute_type: AttributeOptions::default().attribute_type,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> AttributeOptions {
        AttributeOptions {
            name: self.name_input.read(cx).text(cx),
            attribute_type: self.attribute_type,
            default: self.default_input.read(cx).text(cx),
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

    fn render_attribute_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let type_label = ATTRIBUTE_TYPES
            .iter()
            .find(|(attribute_type, _)| *attribute_type == self.attribute_type)
            .map_or(self.attribute_type, |(_, label)| label);
        let type_entries = ATTRIBUTE_TYPES
            .iter()
            .map(|&(attribute_type, label)| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: label.into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.attribute_type = attribute_type;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("Read and written on the object, as in user.locale.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Type",
                Some("Values are cast to this type when assigned.".into()),
                settings_layout::dropdown("attribute-type", type_label, type_entries, window, cx),
            ),
            settings_layout::row(
                "Default",
                Some("Optional value for new objects.".into()),
                settings_layout::text_input(&self.default_input),
            ),
        ];
        settings_layout::group("Attribute", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for AttributeDialog {}

impl ModalView for AttributeDialog {}

impl Focusable for AttributeDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for AttributeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_attribute_section(window, cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsAttributeDialog")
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
                Modal::new("rails-attribute", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Attribute")
                            .description("Adds an Active Model attribute at the cursor.")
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
                                            "classes/ActiveModel/Attributes/ClassMethods.html#method-i-attribute",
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

    fn attribute(name: &str, attribute_type: &'static str, default: &str) -> AttributeOptions {
        AttributeOptions {
            name: name.to_string(),
            attribute_type,
            default: default.to_string(),
        }
    }

    #[test]
    fn test_attribute_code() {
        assert_eq!(
            attribute("locale", "string", "").code(),
            Ok("attribute :locale, :string".to_string())
        );
        assert_eq!(
            attribute(":quantity", "integer", " 0 ").code(),
            Ok("attribute :quantity, :integer, default: 0".to_string())
        );
        assert_eq!(
            attribute("starts_at", "datetime", "-> { Time.current }").code(),
            Ok("attribute :starts_at, :datetime, default: -> { Time.current }".to_string())
        );
    }

    #[test]
    fn test_attribute_errors() {
        assert_eq!(
            attribute(" ", "string", "").code(),
            Err("Enter the name of the attribute.")
        );
        assert_eq!(
            attribute("active?", "boolean", "").code(),
            Err("The attribute name must be a Ruby identifier.")
        );
    }
}
