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
    serialize_dialog::is_class_name,
    settings_layout::{self, ScrollingContent},
    validation_dialog::{is_identifier, ruby_string},
};

fn is_name(text: &str) -> bool {
    is_identifier(text) && !text.ends_with(['?', '!'])
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposedOfOptions {
    pub name: String,
    /// The value class, when it is not the camelized name.
    pub class_name: String,
    /// `column:attribute` pairs, separated by spaces or commas.
    pub mapping: String,
    pub allow_nil: bool,
    /// A class method that builds the value from the mapped columns.
    pub constructor: String,
    /// A class method that turns an assigned value into the value class.
    pub converter: String,
}

impl ComposedOfOptions {
    /// The Ruby code for this value object, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let name = self.name.trim().trim_start_matches(':');
        if name.is_empty() {
            return Err("Enter the name of the value object.");
        }
        if !is_name(name) {
            return Err("The name must be a Ruby identifier.");
        }
        let mut code = format!("composed_of :{name}");
        let class_name = self.class_name.trim();
        if !class_name.is_empty() {
            if !is_class_name(class_name) {
                return Err("The class must be a Ruby class, such as Money.");
            }
            code.push_str(&format!(", class_name: {}", ruby_string(class_name)));
        }
        let pairs = self
            .mapping
            .split(|character: char| character.is_whitespace() || character == ',')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                pair.split_once(':')
                    .map(|(column, attribute)| (column.trim(), attribute.trim()))
                    .filter(|(column, attribute)| is_name(column) && is_name(attribute))
                    .ok_or("Write each mapping as column:attribute.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        if pairs
            .iter()
            .enumerate()
            .any(|(index, (column, _))| pairs[..index].iter().any(|(other, _)| other == column))
        {
            return Err("Each column can only be mapped once.");
        }
        if !pairs.is_empty() {
            let pairs = pairs
                .iter()
                .map(|(column, attribute)| format!("{column}: :{attribute}"))
                .collect::<Vec<_>>()
                .join(", ");
            code.push_str(&format!(", mapping: {{ {pairs} }}"));
        }
        if self.allow_nil {
            code.push_str(", allow_nil: true");
        }
        for (option, method) in [
            ("constructor", &self.constructor),
            ("converter", &self.converter),
        ] {
            let method = method.trim().trim_start_matches(':');
            if method.is_empty() {
                continue;
            }
            if !is_identifier(method) {
                return Err("The constructor and converter must be method names.");
            }
            code.push_str(&format!(", {option}: :{method}"));
        }
        Ok(code)
    }
}

pub(crate) struct ComposedOfDialog {
    editor: WeakEntity<Editor>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    class_name_input: Entity<InputField>,
    mapping_input: Entity<InputField>,
    constructor_input: Entity<InputField>,
    converter_input: Entity<InputField>,
    allow_nil: bool,
    error: Option<SharedString>,
}

impl ComposedOfDialog {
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
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            name_input: input("address", window, cx),
            class_name_input: input("Address", window, cx),
            mapping_input: input("address_street:street address_city:city", window, cx),
            constructor_input: input("from_columns", window, cx),
            converter_input: input("parse", window, cx),
            allow_nil: false,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> ComposedOfOptions {
        ComposedOfOptions {
            name: self.name_input.read(cx).text(cx),
            class_name: self.class_name_input.read(cx).text(cx),
            mapping: self.mapping_input.read(cx).text(cx),
            allow_nil: self.allow_nil,
            constructor: self.constructor_input.read(cx).text(cx),
            converter: self.converter_input.read(cx).text(cx),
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

    fn render_value_object_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("Read and assigned on the record, as in customer.address.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Class",
                Some("The value class. Leave empty for the name in CamelCase.".into()),
                settings_layout::text_input(&self.class_name_input),
            ),
            settings_layout::row(
                "Mapping",
                Some(
                    "column:attribute pairs, in the order the class's constructor takes them. Leave empty to map the name to itself."
                        .into(),
                ),
                settings_layout::text_input(&self.mapping_input),
            ),
            settings_layout::row(
                "Allow nil",
                Some("Return nil instead of a value object when all the columns are nil.".into()),
                settings_layout::switch(
                    "allow-nil",
                    self.allow_nil,
                    cx.weak_entity(),
                    |this, value| this.allow_nil = value,
                ),
            ),
        ];
        settings_layout::group("Value object", rows, cx)
    }

    fn render_methods_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = vec![
            settings_layout::row(
                "Constructor",
                Some(
                    "A class method that builds the value from the columns. Leave empty to use new."
                        .into(),
                ),
                settings_layout::text_input(&self.constructor_input),
            ),
            settings_layout::row(
                "Converter",
                Some(
                    "A class method that turns other assigned values into the class. Leave empty to only accept the class."
                        .into(),
                ),
                settings_layout::text_input(&self.converter_input),
            ),
        ];
        settings_layout::group("Methods", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for ComposedOfDialog {}

impl ModalView for ComposedOfDialog {}

impl Focusable for ComposedOfDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for ComposedOfDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let mut items = self.render_value_object_section(cx);
        items.extend(self.render_methods_section(cx));
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsComposedOfDialog")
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
                Modal::new("rails-composed-of", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Composed Of")
                            .description("Adds an Active Record composed_of at the cursor.")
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
                                            "classes/ActiveRecord/Aggregations/ClassMethods.html#method-i-composed_of",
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

    fn composed_of(name: &str) -> ComposedOfOptions {
        ComposedOfOptions {
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_composed_of_code() {
        assert_eq!(
            composed_of("gps_location").code(),
            Ok("composed_of :gps_location".to_string())
        );
        assert_eq!(
            ComposedOfOptions {
                class_name: "Money".to_string(),
                mapping: "balance:amount, currency:currency".to_string(),
                allow_nil: true,
                constructor: "from_columns".to_string(),
                converter: ":parse".to_string(),
                ..composed_of(":balance")
            }
            .code(),
            Ok("composed_of :balance, class_name: \"Money\", \
                mapping: { balance: :amount, currency: :currency }, allow_nil: true, \
                constructor: :from_columns, converter: :parse"
                .to_string())
        );
    }

    #[test]
    fn test_composed_of_errors() {
        assert_eq!(
            composed_of(" ").code(),
            Err("Enter the name of the value object.")
        );
        assert_eq!(
            ComposedOfOptions {
                class_name: "money".to_string(),
                ..composed_of("balance")
            }
            .code(),
            Err("The class must be a Ruby class, such as Money.")
        );
        assert_eq!(
            ComposedOfOptions {
                mapping: "balance".to_string(),
                ..composed_of("balance")
            }
            .code(),
            Err("Write each mapping as column:attribute.")
        );
        assert_eq!(
            ComposedOfOptions {
                mapping: "balance:amount balance:cents".to_string(),
                ..composed_of("balance")
            }
            .code(),
            Err("Each column can only be mapped once.")
        );
    }
}
