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
    combo_box::select_box,
    project_facts::{ProjectFacts, Source},
    settings_layout::{self, ScrollingContent},
    validation_dialog::{is_identifier, words},
};

/// Attribute names, checked to be distinct Ruby identifiers.
pub(crate) fn attribute_names(text: &str) -> Result<Vec<&str>, &'static str> {
    let names = words(text);
    if names.is_empty() {
        return Err("Enter the attributes.");
    }
    if !names
        .iter()
        .all(|name| is_identifier(name) && !name.ends_with(['?', '!']))
    {
        return Err("Each attribute must be a Ruby identifier.");
    }
    if names
        .iter()
        .enumerate()
        .any(|(index, name)| names[..index].contains(name))
    {
        return Err("Each attribute can only be listed once.");
    }
    Ok(names)
}

/// `:a, :b` for the names.
pub(crate) fn symbol_list(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!(":{name}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The lambda's parameter: the attribute's own name when there is one, as the
/// Rails guides write it.
fn parameter<'a>(names: &[&'a str]) -> &'a str {
    match names {
        [name] => name,
        _ => "value",
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NormalizationOptions {
    /// Attribute names, separated by spaces or commas.
    pub attributes: String,
    /// Ruby code that returns the normalized value.
    pub expression: String,
    pub apply_to_nil: bool,
}

impl NormalizationOptions {
    /// The Ruby code for this normalization, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let names = attribute_names(&self.attributes)?;
        let expression = self.expression.trim();
        if expression.is_empty() {
            return Err("Enter how to normalize the value.");
        }
        let mut code = format!(
            "normalizes {}, with: ->({}) {{ {expression} }}",
            symbol_list(&names),
            parameter(&names)
        );
        if self.apply_to_nil {
            code.push_str(", apply_to_nil: true");
        }
        Ok(code)
    }
}

pub(crate) struct NormalizationDialog {
    editor: WeakEntity<Editor>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    attributes_input: Entity<InputField>,
    expression_input: Entity<InputField>,
    apply_to_nil: bool,
    error: Option<SharedString>,
}

impl NormalizationDialog {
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
            attributes_input: cx.new(|cx| InputField::new(window, cx, "email").tab_index(0)),
            expression_input: cx
                .new(|cx| InputField::new(window, cx, "email.strip.downcase").tab_index(0)),
            apply_to_nil: false,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> NormalizationOptions {
        NormalizationOptions {
            attributes: self.attributes_input.read(cx).text(cx),
            expression: self.expression_input.read(cx).text(cx),
            apply_to_nil: self.apply_to_nil,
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

    fn render_normalization_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let attributes = self.attributes_input.read(cx).text(cx);
        let names = words(&attributes);
        let rows = vec![
            settings_layout::row(
                "Attributes",
                Some("Separated by spaces or commas.".into()),
                select_box(
                    "normalization-attributes",
                    &self.attributes_input,
                    self.facts.items(Source::TypedAttributes),
                    true,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Normalization",
                Some(
                    format!(
                        "Ruby code that returns the new value of {}.",
                        parameter(&names)
                    )
                    .into(),
                ),
                settings_layout::text_input(&self.expression_input),
            ),
            settings_layout::row(
                "Apply to nil",
                Some("Also normalize nil values.".into()),
                settings_layout::switch(
                    "apply-to-nil",
                    self.apply_to_nil,
                    cx.weak_entity(),
                    |this, value| this.apply_to_nil = value,
                ),
            ),
        ];
        settings_layout::group("Normalization", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for NormalizationDialog {}

impl ModalView for NormalizationDialog {}

impl Focusable for NormalizationDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.attributes_input.read(cx).focus_handle(cx)
    }
}

impl Render for NormalizationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_normalization_section(window, cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsNormalizationDialog")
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
                Modal::new("rails-normalization", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Normalization")
                            .description("Adds an Active Model normalizes at the cursor.")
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
                                            "classes/ActiveModel/Attributes/Normalization/ClassMethods.html#method-i-normalizes",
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

    fn normalization(attributes: &str, expression: &str) -> NormalizationOptions {
        NormalizationOptions {
            attributes: attributes.to_string(),
            expression: expression.to_string(),
            apply_to_nil: false,
        }
    }

    #[test]
    fn test_normalization_code() {
        assert_eq!(
            normalization("email", " email.strip.downcase ").code(),
            Ok("normalizes :email, with: ->(email) { email.strip.downcase }".to_string())
        );
        assert_eq!(
            NormalizationOptions {
                apply_to_nil: true,
                ..normalization("first_name, :last_name", "value.to_s.strip")
            }
            .code(),
            Ok(
                "normalizes :first_name, :last_name, with: ->(value) { value.to_s.strip }, \
                apply_to_nil: true"
                    .to_string()
            )
        );
    }

    #[test]
    fn test_normalization_errors() {
        assert_eq!(
            normalization("", "value.strip").code(),
            Err("Enter the attributes.")
        );
        assert_eq!(
            normalization("email?", "email").code(),
            Err("Each attribute must be a Ruby identifier.")
        );
        assert_eq!(
            normalization("email email", "email").code(),
            Err("Each attribute can only be listed once.")
        );
        assert_eq!(
            normalization("email", " ").code(),
            Err("Enter how to normalize the value.")
        );
    }
}
