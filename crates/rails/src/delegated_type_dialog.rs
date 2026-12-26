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
    combo_box::combo_box,
    project_facts::{ProjectFacts, Source},
    serialize_dialog::is_class_name,
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::{is_identifier, words},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dependent {
    #[default]
    Keep,
    Destroy,
    DestroyAsync,
    Delete,
}

impl Dependent {
    const ALL: [Self; 4] = [Self::Keep, Self::Destroy, Self::DestroyAsync, Self::Delete];

    fn label(self) -> &'static str {
        match self {
            Self::Keep => "Keep",
            Self::Destroy => "Destroy",
            Self::DestroyAsync => "Destroy in a job",
            Self::Delete => "Delete",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Keep => "Leave the delegated record when this one is destroyed.",
            Self::Destroy => "Destroy the delegated record too, running its callbacks.",
            Self::DestroyAsync => "Destroy the delegated record in a background job.",
            Self::Delete => "Delete the delegated record from the database, without callbacks.",
        }
    }

    fn value(self) -> Option<&'static str> {
        match self {
            Self::Keep => None,
            Self::Destroy => Some(":destroy"),
            Self::DestroyAsync => Some(":destroy_async"),
            Self::Delete => Some(":delete"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DelegatedTypeOptions {
    pub role: String,
    /// Class names, separated by spaces or commas.
    pub types: String,
    pub dependent: Dependent,
    pub touch: bool,
    pub optional: bool,
}

impl DelegatedTypeOptions {
    /// The Ruby code for this delegated type, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let role = self.role.trim().trim_start_matches(':');
        if role.is_empty() {
            return Err("Enter the role.");
        }
        if !is_identifier(role) || role.ends_with(['?', '!']) {
            return Err("The role must be a Ruby identifier.");
        }
        let types = words(&self.types);
        if types.is_empty() {
            return Err("Enter the types.");
        }
        if !types.iter().all(|class| is_class_name(class)) {
            return Err("Each type must be a class name, such as Message.");
        }
        let mut code = format!("delegated_type :{role}, types: %w[ {} ]", types.join(" "));
        if let Some(dependent) = self.dependent.value() {
            code.push_str(&format!(", dependent: {dependent}"));
        }
        if self.touch {
            code.push_str(", touch: true");
        }
        if self.optional {
            code.push_str(", optional: true");
        }
        Ok(code)
    }
}

pub(crate) struct DelegatedTypeDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    role_input: Entity<InputField>,
    types_input: Entity<InputField>,
    dependent: Dependent,
    touch: bool,
    optional: bool,
    error: Option<SharedString>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
}

impl DelegatedTypeDialog {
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
            role_input: cx.new(|cx| InputField::new(window, cx, "entryable").tab_index(0)),
            types_input: cx.new(|cx| InputField::new(window, cx, "Message Comment").tab_index(0)),
            dependent: Dependent::default(),
            touch: false,
            optional: false,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> DelegatedTypeOptions {
        DelegatedTypeOptions {
            role: self.role_input.read(cx).text(cx),
            types: self.types_input.read(cx).text(cx),
            dependent: self.dependent,
            touch: self.touch,
            optional: self.optional,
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

    fn render_delegated_type_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let dependent_entries = Dependent::ALL
            .into_iter()
            .map(|dependent| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: dependent.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.dependent = dependent;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Role",
                Some(
                    "Its _type and _id columns name the delegated record, as in entryable_type."
                        .into(),
                ),
                settings_layout::text_input(&self.role_input),
            ),
            settings_layout::row(
                "Types",
                Some("The classes it can delegate to.".into()),
                combo_box(
                    "delegated-types",
                    &self.types_input,
                    self.facts.items(Source::Models),
                    true,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Dependent",
                Some(self.dependent.description().into()),
                settings_layout::dropdown(
                    "delegated-dependent",
                    self.dependent.label(),
                    dependent_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Touch",
                Some("Update the delegated record's updated_at when this one is saved.".into()),
                settings_layout::switch("touch", self.touch, cx.weak_entity(), |this, value| {
                    this.touch = value
                }),
            ),
            settings_layout::row(
                "Optional",
                Some("Allow a record without a delegated record.".into()),
                settings_layout::switch(
                    "optional",
                    self.optional,
                    cx.weak_entity(),
                    |this, value| this.optional = value,
                ),
            ),
        ];
        settings_layout::group("Delegated type", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for DelegatedTypeDialog {}

impl ModalView for DelegatedTypeDialog {}

impl Focusable for DelegatedTypeDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.role_input.read(cx).focus_handle(cx)
    }
}

impl Render for DelegatedTypeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let items = self.render_delegated_type_section(window, cx);
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsDelegatedTypeDialog")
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
                Modal::new("rails-delegated-type", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Delegated Type")
                            .description("Adds an Active Record delegated_type at the cursor.")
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
                                            "classes/ActiveRecord/DelegatedType.html#method-i-delegated_type",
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

    fn delegated(role: &str, types: &str) -> DelegatedTypeOptions {
        DelegatedTypeOptions {
            role: role.to_string(),
            types: types.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_delegated_type_code() {
        assert_eq!(
            delegated("entryable", "Message, Comment").code(),
            Ok("delegated_type :entryable, types: %w[ Message Comment ]".to_string())
        );
        assert_eq!(
            DelegatedTypeOptions {
                dependent: Dependent::DestroyAsync,
                touch: true,
                optional: true,
                ..delegated(":entryable", "Billing::Invoice")
            }
            .code(),
            Ok("delegated_type :entryable, types: %w[ Billing::Invoice ], \
                dependent: :destroy_async, touch: true, optional: true"
                .to_string())
        );
    }

    #[test]
    fn test_delegated_type_errors() {
        assert_eq!(delegated(" ", "Message").code(), Err("Enter the role."));
        assert_eq!(delegated("entryable", "").code(), Err("Enter the types."));
        assert_eq!(
            delegated("entryable", "message").code(),
            Err("Each type must be a class name, such as Message.")
        );
    }
}
