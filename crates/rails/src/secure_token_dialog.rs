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

/// Rails refuses shorter tokens.
const MINIMUM_LENGTH: u32 = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GenerateOn {
    #[default]
    Default,
    Initialize,
    Create,
}

impl GenerateOn {
    const ALL: [Self; 3] = [Self::Default, Self::Initialize, Self::Create];

    fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Initialize => "Initialize",
            Self::Create => "Create",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Default => {
                "Follow config.active_record.generate_secure_token_on, which is initialize since Rails 7.1."
            }
            Self::Initialize => "Generate the token as soon as the record is built.",
            Self::Create => "Generate the token just before the record is first saved.",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecureTokenOptions {
    /// `token` when empty.
    pub attribute: String,
    /// The default of 24 when empty.
    pub length: String,
    pub generate_on: GenerateOn,
}

impl SecureTokenOptions {
    /// The Ruby code for this token, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let mut arguments = Vec::new();
        let attribute = self.attribute.trim().trim_start_matches(':');
        if !attribute.is_empty() && attribute != "token" {
            if !is_identifier(attribute) || attribute.ends_with(['?', '!']) {
                return Err("The attribute must be a Ruby identifier.");
            }
            arguments.push(format!(":{attribute}"));
        }
        let length = self.length.trim();
        if !length.is_empty() {
            match length.parse::<u32>() {
                Ok(length) if length >= MINIMUM_LENGTH => {
                    if length != MINIMUM_LENGTH {
                        arguments.push(format!("length: {length}"));
                    }
                }
                _ => return Err("The length must be a whole number of at least 24."),
            }
        }
        match self.generate_on {
            GenerateOn::Default => {}
            GenerateOn::Initialize => arguments.push("on: :initialize".to_string()),
            GenerateOn::Create => arguments.push("on: :create".to_string()),
        }
        if arguments.is_empty() {
            Ok("has_secure_token".to_string())
        } else {
            Ok(format!("has_secure_token {}", arguments.join(", ")))
        }
    }
}

pub(crate) struct SecureTokenDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    attribute_input: Entity<InputField>,
    length_input: Entity<InputField>,
    generate_on: GenerateOn,
    error: Option<SharedString>,
}

impl SecureTokenDialog {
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
            attribute_input: cx.new(|cx| InputField::new(window, cx, "token").tab_index(0)),
            length_input: cx.new(|cx| InputField::new(window, cx, "24").tab_index(0)),
            generate_on: GenerateOn::default(),
            error: None,
        }
    }

    fn options(&self, cx: &App) -> SecureTokenOptions {
        SecureTokenOptions {
            attribute: self.attribute_input.read(cx).text(cx),
            length: self.length_input.read(cx).text(cx),
            generate_on: self.generate_on,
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

    fn render_token_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let generate_on_entries = GenerateOn::ALL
            .into_iter()
            .map(|generate_on| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: generate_on.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.generate_on = generate_on;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Attribute",
                Some("Leave empty for token. Give its column a unique index.".into()),
                settings_layout::text_input(&self.attribute_input),
            ),
            settings_layout::row(
                "Length",
                Some("Leave empty for 24, the minimum.".into()),
                settings_layout::text_input(&self.length_input),
            ),
            settings_layout::row(
                "Generate on",
                Some(self.generate_on.description().into()),
                settings_layout::dropdown(
                    "generate-on",
                    self.generate_on.label(),
                    generate_on_entries,
                    window,
                    cx,
                ),
            ),
        ];
        settings_layout::group("Secure Token", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for SecureTokenDialog {}

impl ModalView for SecureTokenDialog {}

impl Focusable for SecureTokenDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.attribute_input.read(cx).focus_handle(cx)
    }
}

impl Render for SecureTokenDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_token_section(window, cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsSecureTokenDialog")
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
                Modal::new("rails-secure-token", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Secure Token")
                            .description("Adds an Active Record has_secure_token at the cursor.")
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
                                            "classes/ActiveRecord/SecureToken/ClassMethods.html#method-i-has_secure_token",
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

    fn token(attribute: &str, length: &str, generate_on: GenerateOn) -> SecureTokenOptions {
        SecureTokenOptions {
            attribute: attribute.to_string(),
            length: length.to_string(),
            generate_on,
        }
    }

    #[test]
    fn test_secure_token_code() {
        assert_eq!(
            token("", "", GenerateOn::Default).code(),
            Ok("has_secure_token".to_string())
        );
        assert_eq!(
            token(":token", "24", GenerateOn::Default).code(),
            Ok("has_secure_token".to_string())
        );
        assert_eq!(
            token("auth_token", " 36 ", GenerateOn::Create).code(),
            Ok("has_secure_token :auth_token, length: 36, on: :create".to_string())
        );
        assert_eq!(
            token("", "", GenerateOn::Initialize).code(),
            Ok("has_secure_token on: :initialize".to_string())
        );
    }

    #[test]
    fn test_secure_token_errors() {
        assert_eq!(
            token("api key", "", GenerateOn::Default).code(),
            Err("The attribute must be a Ruby identifier.")
        );
        assert_eq!(
            token("", "12", GenerateOn::Default).code(),
            Err("The length must be a whole number of at least 24.")
        );
        assert_eq!(
            token("", "long", GenerateOn::Default).code(),
            Err("The length must be a whole number of at least 24.")
        );
    }
}
