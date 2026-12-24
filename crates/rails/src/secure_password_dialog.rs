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
    settings_layout::{self, ScrollingContent},
    validation_dialog::is_identifier,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurePasswordOptions {
    /// `password` when empty.
    pub attribute: String,
    pub validations: bool,
    pub reset_token: bool,
    /// A Ruby duration, such as `1.hour`; Rails' 15 minutes when empty.
    pub expires_in: String,
}

impl Default for SecurePasswordOptions {
    fn default() -> Self {
        Self {
            attribute: String::new(),
            validations: true,
            reset_token: true,
            expires_in: String::new(),
        }
    }
}

impl SecurePasswordOptions {
    /// The Ruby code for this password, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let mut arguments = Vec::new();
        let attribute = self.attribute.trim().trim_start_matches(':');
        if !attribute.is_empty() && attribute != "password" {
            if !is_identifier(attribute) || attribute.ends_with(['?', '!']) {
                return Err("The attribute must be a Ruby identifier.");
            }
            arguments.push(format!(":{attribute}"));
        }
        if !self.validations {
            arguments.push("validations: false".to_string());
        }
        let expires_in = self.expires_in.trim();
        if !self.reset_token {
            arguments.push("reset_token: false".to_string());
        } else if !expires_in.is_empty() {
            arguments.push(format!("reset_token: {{ expires_in: {expires_in} }}"));
        }
        if arguments.is_empty() {
            Ok("has_secure_password".to_string())
        } else {
            Ok(format!("has_secure_password {}", arguments.join(", ")))
        }
    }
}

pub(crate) struct SecurePasswordDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    attribute_input: Entity<InputField>,
    expires_in_input: Entity<InputField>,
    validations: bool,
    reset_token: bool,
    error: Option<SharedString>,
}

impl SecurePasswordDialog {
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
        let defaults = SecurePasswordOptions::default();
        Self {
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            attribute_input: cx.new(|cx| InputField::new(window, cx, "password").tab_index(0)),
            expires_in_input: cx.new(|cx| InputField::new(window, cx, "15.minutes").tab_index(0)),
            validations: defaults.validations,
            reset_token: defaults.reset_token,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> SecurePasswordOptions {
        SecurePasswordOptions {
            attribute: self.attribute_input.read(cx).text(cx),
            validations: self.validations,
            reset_token: self.reset_token,
            expires_in: self.expires_in_input.read(cx).text(cx),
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

    fn render_password_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![
            settings_layout::row(
                "Attribute",
                Some("Leave empty for password. Its hash is kept in password_digest.".into()),
                settings_layout::text_input(&self.attribute_input),
            ),
            settings_layout::row(
                "Validations",
                Some(
                    "Require it on create, limit it to 72 bytes and check its confirmation.".into(),
                ),
                settings_layout::switch(
                    "validations",
                    self.validations,
                    cx.weak_entity(),
                    |this, value| this.validations = value,
                ),
            ),
            settings_layout::row(
                "Reset token",
                Some("Add password_reset_token and find_by_password_reset_token.".into()),
                settings_layout::switch(
                    "reset-token",
                    self.reset_token,
                    cx.weak_entity(),
                    |this, value| this.reset_token = value,
                ),
            ),
        ];
        if self.reset_token {
            rows.push(settings_layout::row(
                "Expires in",
                Some("How long a reset token works. Leave empty for 15 minutes.".into()),
                settings_layout::text_input(&self.expires_in_input),
            ));
        }
        settings_layout::group("Secure Password", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for SecurePasswordDialog {}

impl ModalView for SecurePasswordDialog {}

impl Focusable for SecurePasswordDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.attribute_input.read(cx).focus_handle(cx)
    }
}

impl Render for SecurePasswordDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_password_section(cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsSecurePasswordDialog")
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
                Modal::new("rails-secure-password", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Secure Password")
                            .description("Adds Active Model has_secure_password at the cursor.")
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
                                            "classes/ActiveModel/SecurePassword/ClassMethods.html#method-i-has_secure_password",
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

    #[test]
    fn test_secure_password_code() {
        assert_eq!(
            SecurePasswordOptions::default().code(),
            Ok("has_secure_password".to_string())
        );
        assert_eq!(
            SecurePasswordOptions {
                attribute: ":password".to_string(),
                expires_in: " 1.hour ".to_string(),
                ..Default::default()
            }
            .code(),
            Ok("has_secure_password reset_token: { expires_in: 1.hour }".to_string())
        );
        assert_eq!(
            SecurePasswordOptions {
                attribute: "recovery_password".to_string(),
                validations: false,
                reset_token: false,
                expires_in: "1.hour".to_string(),
            }
            .code(),
            Ok(
                "has_secure_password :recovery_password, validations: false, reset_token: false"
                    .to_string()
            )
        );
    }

    #[test]
    fn test_secure_password_errors() {
        assert_eq!(
            SecurePasswordOptions {
                attribute: "pin code".to_string(),
                ..Default::default()
            }
            .code(),
            Err("The attribute must be a Ruby identifier.")
        );
    }
}
