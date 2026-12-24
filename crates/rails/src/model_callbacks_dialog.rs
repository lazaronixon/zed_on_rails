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
    validation_dialog::{is_identifier, words},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCallbacksOptions {
    /// Event names, separated by spaces or commas.
    pub events: String,
    pub before: bool,
    pub around: bool,
    pub after: bool,
}

impl Default for ModelCallbacksOptions {
    fn default() -> Self {
        Self {
            events: String::new(),
            before: true,
            around: true,
            after: true,
        }
    }
}

impl ModelCallbacksOptions {
    /// The Ruby code for these callbacks, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let events = words(&self.events);
        if events.is_empty() {
            return Err("Enter the events.");
        }
        if !events
            .iter()
            .all(|event| is_identifier(event) && !event.ends_with(['?', '!']))
        {
            return Err("Each event must be a Ruby identifier.");
        }
        if events
            .iter()
            .enumerate()
            .any(|(index, event)| events[..index].contains(event))
        {
            return Err("Each event can only be listed once.");
        }
        let kinds = [
            (self.before, ":before"),
            (self.around, ":around"),
            (self.after, ":after"),
        ]
        .into_iter()
        .filter_map(|(selected, kind)| selected.then_some(kind))
        .collect::<Vec<_>>();
        let events = events
            .iter()
            .map(|event| format!(":{event}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut code = format!("define_model_callbacks {events}");
        match kinds.as_slice() {
            [] => return Err("Turn on before, around or after."),
            [kind] => code.push_str(&format!(", only: {kind}")),
            [_, _] => code.push_str(&format!(", only: [ {} ]", kinds.join(", "))),
            _ => {}
        }
        Ok(code)
    }
}

pub(crate) struct ModelCallbacksDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    events_input: Entity<InputField>,
    before: bool,
    around: bool,
    after: bool,
    error: Option<SharedString>,
}

impl ModelCallbacksDialog {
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
        let defaults = ModelCallbacksOptions::default();
        Self {
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            events_input: cx.new(|cx| InputField::new(window, cx, "create update").tab_index(0)),
            before: defaults.before,
            around: defaults.around,
            after: defaults.after,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> ModelCallbacksOptions {
        ModelCallbacksOptions {
            events: self.events_input.read(cx).text(cx),
            before: self.before,
            around: self.around,
            after: self.after,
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

    fn render_callbacks_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Events",
                Some("Separated by spaces or commas.".into()),
                settings_layout::text_input(&self.events_input),
            ),
            settings_layout::row(
                "Before",
                Some("Define a before_ method for each event, as in before_create.".into()),
                settings_layout::switch("before", self.before, cx.weak_entity(), |this, value| {
                    this.before = value
                }),
            ),
            settings_layout::row(
                "Around",
                Some("Define an around_ method for each event, as in around_create.".into()),
                settings_layout::switch("around", self.around, cx.weak_entity(), |this, value| {
                    this.around = value
                }),
            ),
            settings_layout::row(
                "After",
                Some("Define an after_ method for each event, as in after_create.".into()),
                settings_layout::switch("after", self.after, cx.weak_entity(), |this, value| {
                    this.after = value
                }),
            ),
        ];
        settings_layout::group("Callbacks", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for ModelCallbacksDialog {}

impl ModalView for ModelCallbacksDialog {}

impl Focusable for ModelCallbacksDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.events_input.read(cx).focus_handle(cx)
    }
}

impl Render for ModelCallbacksDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_callbacks_section(cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsModelCallbacksDialog")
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
                Modal::new("rails-model-callbacks", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Model Callbacks")
                            .description("Adds Active Model define_model_callbacks at the cursor.")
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
                                            "classes/ActiveModel/Callbacks.html#method-i-define_model_callbacks",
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

    fn callbacks(events: &str) -> ModelCallbacksOptions {
        ModelCallbacksOptions {
            events: events.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_model_callbacks_code() {
        assert_eq!(
            callbacks("create, :update").code(),
            Ok("define_model_callbacks :create, :update".to_string())
        );
        assert_eq!(
            ModelCallbacksOptions {
                before: false,
                around: false,
                ..callbacks("initialize")
            }
            .code(),
            Ok("define_model_callbacks :initialize, only: :after".to_string())
        );
        assert_eq!(
            ModelCallbacksOptions {
                around: false,
                ..callbacks("create")
            }
            .code(),
            Ok("define_model_callbacks :create, only: [ :before, :after ]".to_string())
        );
    }

    #[test]
    fn test_model_callbacks_errors() {
        assert_eq!(callbacks(" ").code(), Err("Enter the events."));
        assert_eq!(
            callbacks("save!").code(),
            Err("Each event must be a Ruby identifier.")
        );
        assert_eq!(
            callbacks("create create").code(),
            Err("Each event can only be listed once.")
        );
        assert_eq!(
            ModelCallbacksOptions {
                before: false,
                around: false,
                after: false,
                ..callbacks("create")
            }
            .code(),
            Err("Turn on before, around or after.")
        );
    }
}
