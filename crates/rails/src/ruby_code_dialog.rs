use std::sync::Arc;

use editor::{Editor, EditorEvent};
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Task, Window,
};
use language::LanguageRegistry;
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use util::ResultExt as _;
use workspace::ModalView;

/// The Ruby of a view's `<% %>` or `<%= %>` tag, edited on several lines, as
/// the Object Inspector's Ruby property opens it from its … button.
pub(crate) struct RubyCodeDialog {
    title: SharedString,
    editor: Entity<Editor>,
    original: String,
    on_save: Box<dyn Fn(String, &mut Window, &mut App)>,
    _load_language: Task<()>,
    _subscription: Subscription,
}

impl RubyCodeDialog {
    pub(crate) fn new(
        title: impl Into<SharedString>,
        code: &str,
        languages: Arc<LanguageRegistry>,
        on_save: impl Fn(String, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::multi_line(window, cx);
            editor.set_text(code, window, cx);
            editor
        });
        let buffer = editor.read(cx).buffer().read(cx).as_singleton();
        let language = languages.language_for_name("Ruby");
        let load_language = cx.spawn(async move |_, cx| {
            let Some(language) = language.await.log_err() else {
                return;
            };
            if let Some(buffer) = buffer {
                buffer.update(cx, |buffer, cx| buffer.set_language(Some(language), cx));
            }
        });
        let subscription = cx.subscribe(&editor, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                cx.notify();
            }
        });
        Self {
            title: title.into(),
            editor,
            original: code.to_string(),
            on_save: Box::new(on_save),
            _load_language: load_language,
            _subscription: subscription,
        }
    }

    fn code(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.code(cx);
        cx.emit(DismissEvent);
        (self.on_save)(code, window, cx);
    }
}

impl EventEmitter<DismissEvent> for RubyCodeDialog {}

impl ModalView for RubyCodeDialog {}

impl Focusable for RubyCodeDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for RubyCodeDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.code(cx);
        let unchanged = code == self.original;
        let empty = code.trim().is_empty();
        v_flex()
            .key_context("RailsRubyCodeDialog")
            // Escape reaches here once the editor has nothing of its own to
            // cancel, such as a completion menu.
            .on_action(cx.listener(|_, _: &editor::actions::Cancel, _, cx| {
                cx.emit(DismissEvent);
            }))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .elevation_3(cx)
            .w(rems(44.))
            .child(
                Modal::new("rails-ruby-code", None)
                    .header(
                        ModalHeader::new()
                            .headline(self.title.clone())
                            .description("The Ruby the tag runs.")
                            .show_dismiss_button(true),
                    )
                    .child(
                        div()
                            .mx_3()
                            .h(rems(20.))
                            .border_1()
                            .border_color(cx.theme().colors().border)
                            .rounded_sm()
                            .overflow_hidden()
                            .child(self.editor.clone()),
                    )
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(empty.then(|| {
                                Label::new("Enter the Ruby code.")
                                    .size(LabelSize::Small)
                                    .color(Color::Error)
                            }))
                            .end_slot(
                                Button::new("save", "Save")
                                    .style(ButtonStyle::Subtle)
                                    .disabled(unchanged || empty)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.save(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}
