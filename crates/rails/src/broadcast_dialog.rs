use std::rc::Rc;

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
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::{is_identifier, ruby_string},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Broadcast {
    #[default]
    Changes,
    Refreshes,
}

impl Broadcast {
    const ALL: [Self; 2] = [Self::Changes, Self::Refreshes];

    fn label(self) -> &'static str {
        match self {
            Self::Changes => "Changes",
            Self::Refreshes => "Page refreshes",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Changes => "Append, replace and remove the record's partial on the page.",
            Self::Refreshes => "Ask pages showing the stream to refresh themselves.",
        }
    }

    fn documentation_url(self) -> &'static str {
        match self {
            Self::Changes => {
                "https://www.rubydoc.info/gems/turbo-rails/Turbo/Broadcastable/ClassMethods#broadcasts-instance_method"
            }
            Self::Refreshes => {
                "https://www.rubydoc.info/gems/turbo-rails/Turbo/Broadcastable/ClassMethods#broadcasts_refreshes-instance_method"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InsertsBy {
    #[default]
    Append,
    Prepend,
}

impl InsertsBy {
    const ALL: [Self; 2] = [Self::Append, Self::Prepend];

    fn label(self) -> &'static str {
        match self {
            Self::Append => "Append",
            Self::Prepend => "Prepend",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BroadcastOptions {
    pub broadcast: Broadcast,
    /// The method that returns the stream, usually an association; the record's own
    /// stream when empty.
    pub stream: String,
    pub inserts_by: InsertsBy,
    /// The DOM id new records are inserted into; the model's plural name when empty.
    pub target: String,
    /// The partial rendered for the record; the model's own when empty.
    pub partial: String,
}

impl BroadcastOptions {
    /// The Ruby code for this broadcast, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let stream = self.stream.trim().trim_start_matches(':');
        if !stream.is_empty() && (!is_identifier(stream) || stream.ends_with(['?', '!'])) {
            return Err("The stream must be a method name, such as board.");
        }
        let mut arguments = Vec::new();
        if !stream.is_empty() {
            arguments.push(format!(":{stream}"));
        }
        let method = match (self.broadcast, stream.is_empty()) {
            (Broadcast::Refreshes, true) => "broadcasts_refreshes",
            (Broadcast::Refreshes, false) => "broadcasts_refreshes_to",
            (Broadcast::Changes, true) => "broadcasts",
            (Broadcast::Changes, false) => "broadcasts_to",
        };
        if self.broadcast == Broadcast::Changes {
            if self.inserts_by == InsertsBy::Prepend {
                arguments.push("inserts_by: :prepend".to_string());
            }
            let target = self.target.trim();
            if !target.is_empty() {
                arguments.push(format!("target: {}", ruby_string(target)));
            }
            let partial = self.partial.trim();
            if !partial.is_empty() {
                arguments.push(format!("partial: {}", ruby_string(partial)));
            }
        }
        if arguments.is_empty() {
            Ok(method.to_string())
        } else {
            Ok(format!("{method} {}", arguments.join(", ")))
        }
    }
}

pub(crate) struct BroadcastDialog {
    editor: WeakEntity<Editor>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    stream_input: Entity<InputField>,
    target_input: Entity<InputField>,
    partial_input: Entity<InputField>,
    broadcast: Broadcast,
    inserts_by: InsertsBy,
    error: Option<SharedString>,
}

impl BroadcastDialog {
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
        let input = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputField::new(window, cx, placeholder).tab_index(0))
        };
        Self {
            facts: ProjectFacts::default(),
            _load_facts: ProjectFacts::load_into(&editor, cx, |this: &mut Self, facts| {
                this.facts = facts
            }),
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            stream_input: input("board", window, cx),
            target_input: input("board_messages", window, cx),
            partial_input: input("messages/message", window, cx),
            broadcast: Broadcast::default(),
            inserts_by: InsertsBy::default(),
            error: None,
        }
    }

    fn options(&self, cx: &App) -> BroadcastOptions {
        BroadcastOptions {
            broadcast: self.broadcast,
            stream: self.stream_input.read(cx).text(cx),
            inserts_by: self.inserts_by,
            target: self.target_input.read(cx).text(cx),
            partial: self.partial_input.read(cx).text(cx),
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

    fn render_broadcast_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let broadcast_entries = Broadcast::ALL
            .into_iter()
            .map(|broadcast| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: broadcast.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.broadcast = broadcast;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![
            settings_layout::row(
                "Broadcast",
                Some(self.broadcast.description().into()),
                settings_layout::dropdown(
                    "broadcast",
                    self.broadcast.label(),
                    broadcast_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Stream",
                Some(
                    "Optional. The method that returns the stream, usually an association. \
                    Leave it empty to use the record's own stream."
                        .into(),
                ),
                settings_layout::text_input(&self.stream_input),
            ),
        ];
        if self.broadcast == Broadcast::Changes {
            let inserts_by_entries = InsertsBy::ALL
                .into_iter()
                .map(|inserts_by| {
                    let this = cx.weak_entity();
                    DropdownEntry {
                        label: inserts_by.label().into(),
                        on_select: Rc::new(move |_, cx| {
                            this.update(cx, |this, cx| {
                                this.inserts_by = inserts_by;
                                cx.notify();
                            })
                            .log_err();
                        }),
                    }
                })
                .collect();
            rows.push(settings_layout::row(
                "Inserts by",
                Some("Where new records are added in the target.".into()),
                settings_layout::dropdown(
                    "inserts-by",
                    self.inserts_by.label(),
                    inserts_by_entries,
                    window,
                    cx,
                ),
            ));
            rows.push(settings_layout::row(
                "Target",
                Some("Optional. The DOM id new records are added to; the model's plural name by default.".into()),
                settings_layout::text_input(&self.target_input),
            ));
            rows.push(settings_layout::row(
                "Partial",
                Some(
                    "Optional. The partial rendered for the record; the model's own by default."
                        .into(),
                ),
                select_box(
                    "broadcast-partial",
                    &self.partial_input,
                    self.facts.items(Source::Partials),
                    false,
                    window,
                    cx,
                ),
            ));
        }
        settings_layout::group("Broadcast", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for BroadcastDialog {}

impl ModalView for BroadcastDialog {}

impl Focusable for BroadcastDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.stream_input.read(cx).focus_handle(cx)
    }
}

impl Render for BroadcastDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_broadcast_section(window, cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsBroadcastDialog")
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
                Modal::new("rails-broadcast", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Broadcast")
                            .description("Adds a Turbo broadcast at the cursor.")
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
                                        self.broadcast.documentation_url().to_string(),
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

    fn broadcast(broadcast: Broadcast, stream: &str) -> BroadcastOptions {
        BroadcastOptions {
            broadcast,
            stream: stream.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_broadcast_code() {
        assert_eq!(
            broadcast(Broadcast::Changes, "board").code(),
            Ok("broadcasts_to :board".to_string())
        );
        assert_eq!(
            BroadcastOptions {
                inserts_by: InsertsBy::Prepend,
                target: " board_messages ".to_string(),
                partial: "messages/message".to_string(),
                ..broadcast(Broadcast::Changes, ":board")
            }
            .code(),
            Ok(
                "broadcasts_to :board, inserts_by: :prepend, target: \"board_messages\", \
                partial: \"messages/message\""
                    .to_string()
            )
        );
        assert_eq!(
            BroadcastOptions {
                inserts_by: InsertsBy::Prepend,
                target: "board_messages".to_string(),
                ..broadcast(Broadcast::Refreshes, "board")
            }
            .code(),
            Ok("broadcasts_refreshes_to :board".to_string())
        );
    }

    #[test]
    fn test_broadcast_without_stream_code() {
        assert_eq!(
            broadcast(Broadcast::Changes, " ").code(),
            Ok("broadcasts".to_string())
        );
        assert_eq!(
            BroadcastOptions {
                inserts_by: InsertsBy::Prepend,
                target: "messages".to_string(),
                ..broadcast(Broadcast::Changes, "")
            }
            .code(),
            Ok("broadcasts inserts_by: :prepend, target: \"messages\"".to_string())
        );
        assert_eq!(
            BroadcastOptions {
                partial: "messages/message".to_string(),
                ..broadcast(Broadcast::Refreshes, "")
            }
            .code(),
            Ok("broadcasts_refreshes".to_string())
        );
    }

    #[test]
    fn test_broadcast_errors() {
        assert_eq!(
            broadcast(Broadcast::Changes, "board.messages").code(),
            Err("The stream must be a method name, such as board.")
        );
    }
}
