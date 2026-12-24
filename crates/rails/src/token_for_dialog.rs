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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TokenForOptions {
    pub purpose: String,
    /// A Ruby duration, such as `1.day`; the token never expires when empty.
    pub expires_in: String,
    /// Ruby code whose value, when it changes, makes the token stop working.
    pub invalidated_by: String,
}

impl TokenForOptions {
    /// The Ruby code for this token, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let purpose = self.purpose.trim().trim_start_matches(':');
        if purpose.is_empty() {
            return Err("Enter the purpose of the token.");
        }
        if !is_identifier(purpose) || purpose.ends_with(['?', '!']) {
            return Err("The purpose must be a Ruby identifier.");
        }
        let mut code = format!("generates_token_for :{purpose}");
        let expires_in = self.expires_in.trim();
        if !expires_in.is_empty() {
            code.push_str(&format!(", expires_in: {expires_in}"));
        }
        let invalidated_by = self.invalidated_by.trim();
        // `{ … }` after `expires_in: 1.day` would be passed to `day`, so the block uses `do`.
        if !invalidated_by.is_empty() {
            code.push_str(&format!(" do\n  {invalidated_by}\nend"));
        }
        Ok(code)
    }
}

pub(crate) struct TokenForDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    purpose_input: Entity<InputField>,
    expires_in_input: Entity<InputField>,
    invalidated_by_input: Entity<InputField>,
    error: Option<SharedString>,
}

impl TokenForDialog {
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
            purpose_input: cx
                .new(|cx| InputField::new(window, cx, "email_confirmation").tab_index(0)),
            expires_in_input: cx.new(|cx| InputField::new(window, cx, "1.day").tab_index(0)),
            invalidated_by_input: cx.new(|cx| InputField::new(window, cx, "email").tab_index(0)),
            error: None,
        }
    }

    fn options(&self, cx: &App) -> TokenForOptions {
        TokenForOptions {
            purpose: self.purpose_input.read(cx).text(cx),
            expires_in: self.expires_in_input.read(cx).text(cx),
            invalidated_by: self.invalidated_by_input.read(cx).text(cx),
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

    fn render_token_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Purpose",
                Some(
                    "Named when generating and finding the token, as in find_by_token_for.".into(),
                ),
                settings_layout::text_input(&self.purpose_input),
            ),
            settings_layout::row(
                "Expires in",
                Some("Optional. Without it the token never expires.".into()),
                settings_layout::text_input(&self.expires_in_input),
            ),
            settings_layout::row(
                "Invalidated by",
                Some("Optional Ruby code. The token stops working when its value changes.".into()),
                settings_layout::text_input(&self.invalidated_by_input),
            ),
        ];
        settings_layout::group("Token", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for TokenForDialog {}

impl ModalView for TokenForDialog {}

impl Focusable for TokenForDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.purpose_input.read(cx).focus_handle(cx)
    }
}

impl Render for TokenForDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_token_section(cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsTokenForDialog")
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
                Modal::new("rails-token-for", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Token For")
                            .description("Adds an Active Record generates_token_for at the cursor.")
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
                                            "classes/ActiveRecord/TokenFor/ClassMethods.html#method-i-generates_token_for",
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

    fn token(purpose: &str, expires_in: &str, invalidated_by: &str) -> TokenForOptions {
        TokenForOptions {
            purpose: purpose.to_string(),
            expires_in: expires_in.to_string(),
            invalidated_by: invalidated_by.to_string(),
        }
    }

    #[test]
    fn test_token_for_code() {
        assert_eq!(
            token("email_confirmation", "", "").code(),
            Ok("generates_token_for :email_confirmation".to_string())
        );
        assert_eq!(
            token(
                ":password_reset",
                " 15.minutes ",
                " password_salt&.last 10 "
            )
            .code(),
            Ok(
                "generates_token_for :password_reset, expires_in: 15.minutes do\n  \
                password_salt&.last 10\nend"
                    .to_string()
            )
        );
    }

    #[test]
    fn test_token_for_errors() {
        assert_eq!(
            token(" ", "1.day", "").code(),
            Err("Enter the purpose of the token.")
        );
        assert_eq!(
            token("reset password", "", "").code(),
            Err("The purpose must be a Ruby identifier.")
        );
    }
}
