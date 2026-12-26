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
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::{condition_option, is_identifier, words},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallbackEvent {
    BeforeValidation,
    AfterValidation,
    #[default]
    BeforeSave,
    AroundSave,
    AfterSave,
    BeforeCreate,
    AroundCreate,
    AfterCreate,
    BeforeUpdate,
    AroundUpdate,
    AfterUpdate,
    BeforeDestroy,
    AroundDestroy,
    AfterDestroy,
    AfterCommit,
    AfterCreateCommit,
    AfterUpdateCommit,
    AfterSaveCommit,
    AfterDestroyCommit,
    AfterRollback,
    AfterInitialize,
    AfterFind,
    AfterTouch,
}

impl CallbackEvent {
    /// In the order Rails runs them: `after_save` comes after the create or
    /// update callbacks it wraps, and the commit callbacks after everything.
    const ALL: [Self; 23] = [
        Self::AfterFind,
        Self::AfterInitialize,
        Self::BeforeValidation,
        Self::AfterValidation,
        Self::BeforeSave,
        Self::AroundSave,
        Self::BeforeCreate,
        Self::AroundCreate,
        Self::AfterCreate,
        Self::BeforeUpdate,
        Self::AroundUpdate,
        Self::AfterUpdate,
        Self::AfterSave,
        Self::BeforeDestroy,
        Self::AroundDestroy,
        Self::AfterDestroy,
        Self::AfterTouch,
        Self::AfterCommit,
        Self::AfterCreateCommit,
        Self::AfterUpdateCommit,
        Self::AfterSaveCommit,
        Self::AfterDestroyCommit,
        Self::AfterRollback,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::BeforeValidation => "before_validation",
            Self::AfterValidation => "after_validation",
            Self::BeforeSave => "before_save",
            Self::AroundSave => "around_save",
            Self::AfterSave => "after_save",
            Self::BeforeCreate => "before_create",
            Self::AroundCreate => "around_create",
            Self::AfterCreate => "after_create",
            Self::BeforeUpdate => "before_update",
            Self::AroundUpdate => "around_update",
            Self::AfterUpdate => "after_update",
            Self::BeforeDestroy => "before_destroy",
            Self::AroundDestroy => "around_destroy",
            Self::AfterDestroy => "after_destroy",
            Self::AfterCommit => "after_commit",
            Self::AfterCreateCommit => "after_create_commit",
            Self::AfterUpdateCommit => "after_update_commit",
            Self::AfterSaveCommit => "after_save_commit",
            Self::AfterDestroyCommit => "after_destroy_commit",
            Self::AfterRollback => "after_rollback",
            Self::AfterInitialize => "after_initialize",
            Self::AfterFind => "after_find",
            Self::AfterTouch => "after_touch",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::BeforeValidation => "Runs before the record is validated.",
            Self::AfterValidation => "Runs after the record is validated.",
            Self::BeforeSave => "Runs before the record is created or updated.",
            Self::AroundSave => "Wraps creating or updating the record; the method must yield.",
            Self::AfterSave => "Runs after the record is created or updated.",
            Self::BeforeCreate => "Runs before a new record is inserted.",
            Self::AroundCreate => "Wraps inserting a new record; the method must yield.",
            Self::AfterCreate => "Runs after a new record is inserted.",
            Self::BeforeUpdate => "Runs before an existing record is updated.",
            Self::AroundUpdate => "Wraps updating an existing record; the method must yield.",
            Self::AfterUpdate => "Runs after an existing record is updated.",
            Self::BeforeDestroy => "Runs before the record is deleted.",
            Self::AroundDestroy => "Wraps deleting the record; the method must yield.",
            Self::AfterDestroy => "Runs after the record is deleted.",
            Self::AfterCommit => "Runs once the transaction that changed the record commits.",
            Self::AfterCreateCommit => "Runs once the transaction that created the record commits.",
            Self::AfterUpdateCommit => "Runs once the transaction that updated the record commits.",
            Self::AfterSaveCommit => {
                "Runs once the transaction that created or updated the record commits."
            }
            Self::AfterDestroyCommit => {
                "Runs once the transaction that deleted the record commits."
            }
            Self::AfterRollback => "Runs when the transaction that changed the record rolls back.",
            Self::AfterInitialize => "Runs whenever a record is built or loaded.",
            Self::AfterFind => "Runs whenever a record is loaded from the database.",
            Self::AfterTouch => "Runs after the record is touched.",
        }
    }

    /// The `on:` values Rails accepts for this callback.
    fn run_on_choices(self) -> &'static [RunOn] {
        match self {
            Self::BeforeValidation | Self::AfterValidation => &[RunOn::Create, RunOn::Update],
            Self::AfterCommit | Self::AfterRollback => {
                &[RunOn::Create, RunOn::Update, RunOn::Destroy]
            }
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOn {
    Create,
    Update,
    Destroy,
}

impl RunOn {
    fn label(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Destroy => "destroy",
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Create => ":create",
            Self::Update => ":update",
            Self::Destroy => ":destroy",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallbackOptions {
    pub event: CallbackEvent,
    /// The names of the methods the callback calls, separated by spaces.
    pub method_name: String,
    /// The `on:` values picked; none means the callback always runs.
    pub run_on: Vec<RunOn>,
    /// Method names or a lambda.
    pub if_condition: String,
    /// Method names or a lambda.
    pub unless_condition: String,
    /// Runs this callback before the ones declared earlier.
    pub prepend: bool,
}

impl CallbackOptions {
    /// The Ruby code for this callback, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let methods = words(&self.method_name);
        if methods.is_empty() {
            return Err("Enter the name of the method.");
        }
        if !methods.iter().all(|method| is_identifier(method)) {
            return Err("The method name must be a Ruby identifier.");
        }
        let methods = methods
            .iter()
            .map(|method| format!(":{method}"))
            .collect::<Vec<_>>();
        let mut declaration = format!("{} {}", self.event.name(), methods.join(", "));
        let run_on: Vec<&str> = self
            .event
            .run_on_choices()
            .iter()
            .filter(|run_on| self.run_on.contains(run_on))
            .map(|run_on| run_on.symbol())
            .collect();
        match run_on.as_slice() {
            [] => {}
            [single] => declaration.push_str(&format!(", on: {single}")),
            several => declaration.push_str(&format!(", on: [ {} ]", several.join(", "))),
        }
        for option in condition_option("if", &self.if_condition)?
            .into_iter()
            .chain(condition_option("unless", &self.unless_condition)?)
        {
            declaration.push_str(", ");
            declaration.push_str(&option);
        }
        if self.prepend {
            declaration.push_str(", prepend: true");
        }
        Ok(declaration)
    }
}

pub(crate) struct CallbackDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    event: CallbackEvent,
    method_name_input: Entity<InputField>,
    if_input: Entity<InputField>,
    unless_input: Entity<InputField>,
    run_on: Vec<RunOn>,
    prepend: bool,
    error: Option<SharedString>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
}

impl CallbackDialog {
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
        let defaults = CallbackOptions::default();
        let load_facts =
            ProjectFacts::load_into(&editor, cx, |this: &mut Self, facts| this.facts = facts);
        Self {
            facts: ProjectFacts::default(),
            _load_facts: load_facts,
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            event: defaults.event,
            method_name_input: cx
                .new(|cx| InputField::new(window, cx, "normalize_email").tab_index(0)),
            if_input: cx.new(|cx| InputField::new(window, cx, "email_changed?").tab_index(0)),
            unless_input: cx.new(|cx| InputField::new(window, cx, "imported?").tab_index(0)),
            run_on: defaults.run_on,
            prepend: defaults.prepend,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> CallbackOptions {
        CallbackOptions {
            event: self.event,
            method_name: self.method_name_input.read(cx).text(cx),
            run_on: self.run_on.clone(),
            if_condition: self.if_input.read(cx).text(cx),
            unless_condition: self.unless_input.read(cx).text(cx),
            prepend: self.prepend,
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
        let facts = self.facts.clone();
        self.editor
            .update(cx, |editor, cx| {
                crate::options_dialog::insert_declaration_with(
                    editor,
                    &code,
                    Some(&facts),
                    window,
                    cx,
                );
                window.focus(&editor.focus_handle(cx), cx);
            })
            .log_err();
    }

    fn set_run_on(&mut self, run_on: RunOn, selected: bool) {
        self.run_on.retain(|picked| *picked != run_on);
        if selected {
            self.run_on.push(run_on);
        }
    }

    fn render_callback_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let event_entries = CallbackEvent::ALL
            .into_iter()
            .map(|event| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: event.name().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.event = event;
                            this.run_on
                                .retain(|run_on| event.run_on_choices().contains(run_on));
                            this.error = None;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Event",
                Some(self.event.description().into()),
                settings_layout::dropdown(
                    "callback-event",
                    self.event.name(),
                    event_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Methods",
                Some(
                    "The methods the callback calls. Those the file lacks are added as private methods."
                        .into(),
                ),
                combo_box(
                    "callback-methods",
                    &self.method_name_input,
                    self.facts.items(Source::Methods),
                    true,
                    window,
                    cx,
                ),
            ),
        ];
        settings_layout::group("Callback", rows, cx)
    }

    fn render_options_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let run_on_choices = self.event.run_on_choices();
        if !run_on_choices.is_empty() {
            let picked = run_on_choices
                .iter()
                .filter(|run_on| self.run_on.contains(run_on))
                .map(|run_on| SharedString::from(run_on.label()))
                .collect::<Vec<_>>();
            let this = cx.weak_entity();
            rows.push(settings_layout::row(
                "On",
                Some("The changes it runs for. Pick none to run it always.".into()),
                settings_layout::multi_select(
                    "callback-on",
                    run_on_choices
                        .iter()
                        .map(|run_on| SharedString::from(run_on.label()))
                        .collect(),
                    &picked,
                    "Always",
                    Rc::new(move |label, _, cx| {
                        let Some(run_on) = run_on_choices
                            .iter()
                            .find(|run_on| run_on.label() == label.as_ref())
                        else {
                            return;
                        };
                        this.update(cx, |this, cx| {
                            let selected = !this.run_on.contains(run_on);
                            this.set_run_on(*run_on, selected);
                            cx.notify();
                        })
                        .log_err();
                    }),
                    window,
                    cx,
                ),
            ));
        }
        rows.push(settings_layout::row(
            "If",
            Some(
                "Methods, or a lambda such as -> { published? }. The callback only runs when they return true. Leave empty to always run."
                    .into(),
            ),
            combo_box(
                "callback-if",
                &self.if_input,
                self.facts.items(Source::Methods),
                true,
                window,
                cx,
            ),
        ));
        rows.push(settings_layout::row(
            "Unless",
            Some(
                "Methods, or a lambda. The callback is skipped when they return true. Leave empty to always run."
                    .into(),
            ),
            combo_box(
                "callback-unless",
                &self.unless_input,
                self.facts.items(Source::Methods),
                true,
                window,
                cx,
            ),
        ));
        rows.push(settings_layout::row(
            "Prepend",
            Some("Run it before the callbacks declared earlier for this event.".into()),
            settings_layout::switch("prepend", self.prepend, cx.weak_entity(), |this, value| {
                this.prepend = value
            }),
        ));
        settings_layout::group("Options", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for CallbackDialog {}

impl ModalView for CallbackDialog {}

impl Focusable for CallbackDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.method_name_input.read(cx).focus_handle(cx)
    }
}

impl Render for CallbackDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let mut items = self.render_callback_section(window, cx);
        items.extend(self.render_options_section(window, cx));
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsCallbackDialog")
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
                Modal::new("rails-callback", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Callback")
                            .description("Adds an Active Record callback at the cursor.")
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(error.map(|error| {
                                Label::new(error).size(LabelSize::Small).color(Color::Error)
                            }))
                            .end_slot(
                                h_flex()
                                    .gap_1()
                                    .child(settings_layout::documentation_button(
                                        settings_layout::api_documentation_url(
                                            "classes/ActiveRecord/Callbacks.html",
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

    fn callback(event: CallbackEvent, method_name: &str) -> CallbackOptions {
        CallbackOptions {
            event,
            method_name: method_name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_code() {
        assert_eq!(
            callback(CallbackEvent::BeforeSave, "normalize_email").code(),
            Ok("before_save :normalize_email".to_string())
        );
        assert_eq!(
            callback(CallbackEvent::AroundSave, "log_timing").code(),
            Ok("around_save :log_timing".to_string())
        );
        assert_eq!(
            CallbackOptions {
                run_on: vec![RunOn::Create],
                ..callback(CallbackEvent::BeforeValidation, "set_slug")
            }
            .code(),
            Ok("before_validation :set_slug, on: :create".to_string())
        );
        assert_eq!(
            CallbackOptions {
                run_on: vec![RunOn::Destroy],
                ..callback(CallbackEvent::AfterCommit, "purge_cache")
            }
            .code(),
            Ok("after_commit :purge_cache, on: :destroy".to_string())
        );
        assert_eq!(
            CallbackOptions {
                run_on: vec![RunOn::Update, RunOn::Create],
                prepend: true,
                ..callback(CallbackEvent::AfterCommit, "reindex")
            }
            .code(),
            Ok("after_commit :reindex, on: [ :create, :update ], prepend: true".to_string())
        );
    }

    #[test]
    fn test_conditions() {
        assert_eq!(
            CallbackOptions {
                if_condition: "email_changed?".to_string(),
                unless_condition: ":imported?".to_string(),
                ..callback(CallbackEvent::BeforeSave, "normalize_email")
            }
            .code(),
            Ok("before_save :normalize_email, if: :email_changed?, unless: :imported?".to_string())
        );
        assert_eq!(
            CallbackOptions {
                unless_condition: "Current.user.nil?".to_string(),
                ..callback(CallbackEvent::BeforeSave, "normalize_email")
            }
            .code(),
            Err("If and Unless take method names or a lambda.")
        );
    }

    #[test]
    fn test_several_methods() {
        assert_eq!(
            CallbackOptions {
                if_condition: "-> { email_changed? }".to_string(),
                ..callback(CallbackEvent::BeforeSave, "normalize_email strip_name")
            }
            .code(),
            Ok("before_save :normalize_email, :strip_name, if: -> { email_changed? }".to_string())
        );
    }

    #[test]
    fn test_run_on_ignored_where_rails_does_not_take_it() {
        assert_eq!(
            CallbackOptions {
                run_on: vec![RunOn::Create],
                ..callback(CallbackEvent::AfterSave, "notify")
            }
            .code(),
            Ok("after_save :notify".to_string())
        );
    }

    #[test]
    fn test_method_name_required() {
        assert_eq!(
            callback(CallbackEvent::AfterSave, " ").code(),
            Err("Enter the name of the method.")
        );
        assert_eq!(
            callback(CallbackEvent::AfterSave, "Notify").code(),
            Err("The method name must be a Ruby identifier.")
        );
    }
}
