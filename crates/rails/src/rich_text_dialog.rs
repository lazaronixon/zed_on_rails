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
pub struct RichTextOptions {
    pub name: String,
    pub encrypted: bool,
    pub strict_loading: bool,
    pub store_if_blank: bool,
}

impl Default for RichTextOptions {
    fn default() -> Self {
        Self {
            name: String::new(),
            encrypted: false,
            strict_loading: false,
            store_if_blank: true,
        }
    }
}

impl RichTextOptions {
    /// The Ruby code for this rich text, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let name = self.name.trim().trim_start_matches(':');
        if name.is_empty() {
            return Err("Enter the name of the rich text.");
        }
        if !is_identifier(name) || name.ends_with(['?', '!']) {
            return Err("The name must be a Ruby identifier.");
        }
        let mut code = format!("has_rich_text :{name}");
        if self.encrypted {
            code.push_str(", encrypted: true");
        }
        if self.strict_loading {
            code.push_str(", strict_loading: true");
        }
        if !self.store_if_blank {
            code.push_str(", store_if_blank: false");
        }
        Ok(code)
    }
}

pub(crate) struct RichTextDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    encrypted: bool,
    strict_loading: bool,
    store_if_blank: bool,
    error: Option<SharedString>,
}

impl RichTextDialog {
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
        let defaults = RichTextOptions::default();
        Self {
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            name_input: cx.new(|cx| InputField::new(window, cx, "content").tab_index(0)),
            encrypted: defaults.encrypted,
            strict_loading: defaults.strict_loading,
            store_if_blank: defaults.store_if_blank,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> RichTextOptions {
        RichTextOptions {
            name: self.name_input.read(cx).text(cx),
            encrypted: self.encrypted,
            strict_loading: self.strict_loading,
            store_if_blank: self.store_if_blank,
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

    fn render_rich_text_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("Read and assigned on the record, as in post.content.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Encrypted",
                Some("Encrypt the text with Active Record encryption.".into()),
                settings_layout::switch(
                    "encrypted",
                    self.encrypted,
                    cx.weak_entity(),
                    |this, value| this.encrypted = value,
                ),
            ),
            settings_layout::row(
                "Strict loading",
                Some("Raise when the text is loaded lazily.".into()),
                settings_layout::switch(
                    "strict-loading",
                    self.strict_loading,
                    cx.weak_entity(),
                    |this, value| this.strict_loading = value,
                ),
            ),
            settings_layout::row(
                "Store if blank",
                Some("Save a rich text record even when the text is empty.".into()),
                settings_layout::switch(
                    "store-if-blank",
                    self.store_if_blank,
                    cx.weak_entity(),
                    |this, value| this.store_if_blank = value,
                ),
            ),
        ];
        settings_layout::group("Rich Text", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for RichTextDialog {}

impl ModalView for RichTextDialog {}

impl Focusable for RichTextDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for RichTextDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_rich_text_section(cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsRichTextDialog")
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
                Modal::new("rails-rich-text", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Rich Text")
                            .description("Adds an Action Text has_rich_text at the cursor.")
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
                                            "classes/ActionText/Attribute.html#method-i-has_rich_text",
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

    fn rich_text(name: &str) -> RichTextOptions {
        RichTextOptions {
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_rich_text_code() {
        assert_eq!(
            rich_text("content").code(),
            Ok("has_rich_text :content".to_string())
        );
        assert_eq!(
            RichTextOptions {
                encrypted: true,
                strict_loading: true,
                store_if_blank: false,
                ..rich_text(":body")
            }
            .code(),
            Ok(
                "has_rich_text :body, encrypted: true, strict_loading: true, store_if_blank: false"
                    .to_string()
            )
        );
    }

    #[test]
    fn test_rich_text_errors() {
        assert_eq!(
            rich_text(" ").code(),
            Err("Enter the name of the rich text.")
        );
        assert_eq!(
            rich_text("body?").code(),
            Err("The name must be a Ruby identifier.")
        );
    }
}
