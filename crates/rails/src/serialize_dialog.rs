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
    validation_dialog::{is_identifier, words},
};

/// A constant such as `Hash` or `Billing::Address`.
pub(crate) fn is_class_name(text: &str) -> bool {
    text.split("::").all(|segment| {
        segment
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_uppercase())
            && segment
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Coder {
    #[default]
    Json,
    Yaml,
    Custom,
}

impl Coder {
    const ALL: [Self; 3] = [Self::Json, Self::Yaml, Self::Custom];

    fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Yaml => "YAML",
            Self::Custom => "Custom",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Json => "Store the value as JSON.",
            Self::Yaml => "Store the value as YAML, which can hold more Ruby types.",
            Self::Custom => "A class of your own with dump and load methods.",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SerializeOptions {
    pub attribute: String,
    pub coder: Coder,
    /// The class for a custom coder.
    pub coder_class: String,
    /// The class of the value, such as `Hash`; any class when empty.
    pub value_type: String,
    pub comparable: bool,
    /// Classes YAML may load, separated by spaces or commas.
    pub permitted_classes: String,
    /// A Ruby value, written as is.
    pub default: String,
}

impl SerializeOptions {
    /// The Ruby code for this serialized attribute, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let attribute = self.attribute.trim().trim_start_matches(':');
        if attribute.is_empty() {
            return Err("Enter the attribute.");
        }
        if !is_identifier(attribute) || attribute.ends_with(['?', '!']) {
            return Err("The attribute must be a Ruby identifier.");
        }
        let coder = match self.coder {
            Coder::Json => "JSON",
            Coder::Yaml => "YAML",
            Coder::Custom => {
                let coder_class = self.coder_class.trim();
                if coder_class.is_empty() {
                    return Err("Enter the coder class.");
                }
                if !is_class_name(coder_class) {
                    return Err("The coder must be a Ruby class.");
                }
                coder_class
            }
        };
        let mut code = format!("serialize :{attribute}, coder: {coder}");
        let value_type = self.value_type.trim();
        if !value_type.is_empty() {
            if !is_class_name(value_type) {
                return Err("The type must be a Ruby class, such as Hash.");
            }
            code.push_str(&format!(", type: {value_type}"));
        }
        if self.comparable {
            code.push_str(", comparable: true");
        }
        if self.coder == Coder::Yaml {
            let permitted_classes = words(&self.permitted_classes);
            if !permitted_classes.iter().all(|class| is_class_name(class)) {
                return Err("Each permitted class must be a Ruby class.");
            }
            if !permitted_classes.is_empty() {
                code.push_str(&format!(
                    ", yaml: {{ permitted_classes: [ {} ] }}",
                    permitted_classes.join(", ")
                ));
            }
        }
        let default = self.default.trim();
        if !default.is_empty() {
            code.push_str(&format!(", default: {default}"));
        }
        Ok(code)
    }
}

pub(crate) struct SerializeDialog {
    editor: WeakEntity<Editor>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    attribute_input: Entity<InputField>,
    coder_class_input: Entity<InputField>,
    type_input: Entity<InputField>,
    permitted_classes_input: Entity<InputField>,
    default_input: Entity<InputField>,
    coder: Coder,
    /// The index in [`VALUE_TYPES`] of the value's class.
    value_type: usize,
    /// The [`PERMITTED_CLASSES`] checked.
    permitted: Vec<&'static str>,
    comparable: bool,
    error: Option<SharedString>,
}

/// The classes the value can be; Custom names one in the type field.
const VALUE_TYPES: &[&str] = &["Any", "Hash", "Array", "Custom"];

/// Classes YAML commonly needs permission to load.
const PERMITTED_CLASSES: &[&str] = &[
    "Symbol",
    "Date",
    "Time",
    "BigDecimal",
    "ActiveSupport::TimeWithZone",
    "ActiveSupport::TimeZone",
    "ActiveSupport::HashWithIndifferentAccess",
];

impl SerializeDialog {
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
            attribute_input: input("preferences", window, cx),
            coder_class_input: input("AddressCoder", window, cx),
            type_input: input("Billing::Address", window, cx),
            permitted_classes_input: input("Money", window, cx),
            default_input: input("{}", window, cx),
            coder: Coder::default(),
            value_type: 0,
            permitted: Vec::new(),
            comparable: false,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> SerializeOptions {
        let value_type = match VALUE_TYPES.get(self.value_type).copied() {
            Some("Custom") => self.type_input.read(cx).text(cx),
            Some("Any") | None => String::new(),
            Some(class) => class.to_string(),
        };
        let mut permitted_classes = PERMITTED_CLASSES
            .iter()
            .filter(|class| self.permitted.contains(class))
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        let other_classes = self.permitted_classes_input.read(cx).text(cx);
        if !other_classes.trim().is_empty() {
            permitted_classes.push(' ');
            permitted_classes.push_str(other_classes.trim());
        }
        SerializeOptions {
            attribute: self.attribute_input.read(cx).text(cx),
            coder: self.coder,
            coder_class: self.coder_class_input.read(cx).text(cx),
            value_type,
            comparable: self.comparable,
            permitted_classes,
            default: self.default_input.read(cx).text(cx),
        }
    }

    fn toggle_permitted(&mut self, class: &'static str, cx: &mut Context<Self>) {
        match self
            .permitted
            .iter()
            .position(|permitted| *permitted == class)
        {
            Some(position) => {
                self.permitted.remove(position);
            }
            None => self.permitted.push(class),
        }
        cx.notify();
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

    fn render_serialize_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let coder_entries = Coder::ALL
            .into_iter()
            .map(|coder| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: coder.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.coder = coder;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![
            settings_layout::row(
                "Attribute",
                Some("A text column that holds the serialized value.".into()),
                select_box(
                    "serialize-attribute",
                    &self.attribute_input,
                    self.facts.items(Source::Columns),
                    false,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Coder",
                Some(self.coder.description().into()),
                settings_layout::dropdown("coder", self.coder.label(), coder_entries, window, cx),
            ),
        ];
        if self.coder == Coder::Custom {
            rows.push(settings_layout::row(
                "Coder class",
                Some("The class that dumps and loads the value.".into()),
                settings_layout::text_input(&self.coder_class_input),
            ));
        }
        let type_entries = VALUE_TYPES
            .iter()
            .enumerate()
            .map(|(index, value_type)| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: (*value_type).into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.value_type = index;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        rows.push(settings_layout::row(
            "Type",
            Some("The class of the value; a new one is used for empty records.".into()),
            settings_layout::dropdown(
                "value-type",
                VALUE_TYPES
                    .get(self.value_type)
                    .copied()
                    .unwrap_or_default(),
                type_entries,
                window,
                cx,
            ),
        ));
        if VALUE_TYPES.get(self.value_type) == Some(&"Custom") {
            rows.push(settings_layout::row(
                "Type class",
                Some("The class of the value.".into()),
                settings_layout::text_input(&self.type_input),
            ));
        }
        if self.coder == Coder::Yaml {
            let picked = PERMITTED_CLASSES
                .iter()
                .filter(|class| self.permitted.contains(class))
                .map(|class| SharedString::from(*class))
                .collect::<Vec<_>>();
            let this = cx.weak_entity();
            let on_toggle = Rc::new(move |class: SharedString, _: &mut Window, cx: &mut App| {
                let Some(class) = PERMITTED_CLASSES
                    .iter()
                    .find(|permitted| **permitted == class.as_ref())
                else {
                    return;
                };
                this.update(cx, |this, cx| this.toggle_permitted(class, cx))
                    .log_err();
            });
            rows.push(settings_layout::row(
                "Permitted classes",
                Some("Other classes YAML may load.".into()),
                settings_layout::multi_select(
                    "permitted-classes",
                    PERMITTED_CLASSES
                        .iter()
                        .map(|class| SharedString::from(*class))
                        .collect(),
                    &picked,
                    "None",
                    on_toggle,
                    window,
                    cx,
                ),
            ));
            rows.push(settings_layout::row(
                "Other classes",
                Some("Optional. Classes of your own, separated by spaces or commas.".into()),
                settings_layout::text_input(&self.permitted_classes_input),
            ));
        }
        rows.push(settings_layout::row(
            "Comparable",
            Some("Detect changes by comparing values instead of their serialized text.".into()),
            settings_layout::switch(
                "comparable",
                self.comparable,
                cx.weak_entity(),
                |this, value| this.comparable = value,
            ),
        ));
        rows.push(settings_layout::row(
            "Default",
            Some("Optional value for new records.".into()),
            settings_layout::text_input(&self.default_input),
        ));
        settings_layout::group("Serialize", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for SerializeDialog {}

impl ModalView for SerializeDialog {}

impl Focusable for SerializeDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.attribute_input.read(cx).focus_handle(cx)
    }
}

impl Render for SerializeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_serialize_section(window, cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsSerializeDialog")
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
                Modal::new("rails-serialize", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Serialize")
                            .description("Adds an Active Record serialize at the cursor.")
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
                                            "classes/ActiveRecord/AttributeMethods/Serialization/ClassMethods.html#method-i-serialize",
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

    fn serialize(attribute: &str) -> SerializeOptions {
        SerializeOptions {
            attribute: attribute.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_serialize_code() {
        assert_eq!(
            serialize("preferences").code(),
            Ok("serialize :preferences, coder: JSON".to_string())
        );
        assert_eq!(
            SerializeOptions {
                value_type: "Hash".to_string(),
                comparable: true,
                default: " {} ".to_string(),
                permitted_classes: "Date".to_string(),
                ..serialize("preferences")
            }
            .code(),
            Ok(
                "serialize :preferences, coder: JSON, type: Hash, comparable: true, default: {}"
                    .to_string()
            )
        );
        assert_eq!(
            SerializeOptions {
                coder: Coder::Yaml,
                permitted_classes: "Date, Time".to_string(),
                ..serialize("history")
            }
            .code(),
            Ok(
                "serialize :history, coder: YAML, yaml: { permitted_classes: [ Date, Time ] }"
                    .to_string()
            )
        );
        assert_eq!(
            SerializeOptions {
                coder: Coder::Custom,
                coder_class: "Billing::AddressCoder".to_string(),
                ..serialize("address")
            }
            .code(),
            Ok("serialize :address, coder: Billing::AddressCoder".to_string())
        );
    }

    #[test]
    fn test_serialize_errors() {
        assert_eq!(serialize(" ").code(), Err("Enter the attribute."));
        assert_eq!(
            SerializeOptions {
                coder: Coder::Custom,
                ..serialize("address")
            }
            .code(),
            Err("Enter the coder class.")
        );
        assert_eq!(
            SerializeOptions {
                value_type: "hash".to_string(),
                ..serialize("preferences")
            }
            .code(),
            Err("The type must be a Ruby class, such as Hash.")
        );
        assert_eq!(
            SerializeOptions {
                coder: Coder::Yaml,
                permitted_classes: "date".to_string(),
                ..serialize("history")
            }
            .code(),
            Err("Each permitted class must be a Ruby class.")
        );
    }
}
