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
    normalization_dialog::{attribute_names, symbol_list},
    project_facts::{ProjectFacts, Source},
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Case {
    #[default]
    Keep,
    Downcase,
    IgnoreCase,
}

impl Case {
    const ALL: [Self; 3] = [Self::Keep, Self::Downcase, Self::IgnoreCase];

    fn label(self) -> &'static str {
        match self {
            Self::Keep => "Keep",
            Self::Downcase => "Downcase",
            Self::IgnoreCase => "Ignore case",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Keep => "Encrypt the value as it is.",
            Self::Downcase => {
                "Downcase it before encrypting, so queries ignore case. The case is lost."
            }
            Self::IgnoreCase => {
                "Queries ignore case, and the original is kept in an original_ column, as in original_email."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnencryptedData {
    #[default]
    Default,
    Allow,
    Raise,
}

impl UnencryptedData {
    const ALL: [Self; 3] = [Self::Default, Self::Allow, Self::Raise];

    fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Allow => "Allow",
            Self::Raise => "Raise",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Default => "Follow config.active_record.encryption.support_unencrypted_data.",
            Self::Allow => "Read values saved before encryption was added, as plain text.",
            Self::Raise => "Raise an error when a stored value isn't encrypted.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncryptionOptions {
    /// Attribute names, separated by spaces or commas.
    pub attributes: String,
    pub deterministic: bool,
    pub case: Case,
    pub compress: bool,
    pub unencrypted_data: UnencryptedData,
}

impl Default for EncryptionOptions {
    fn default() -> Self {
        Self {
            attributes: String::new(),
            deterministic: false,
            case: Case::default(),
            compress: true,
            unencrypted_data: UnencryptedData::default(),
        }
    }
}

impl EncryptionOptions {
    /// The Ruby code for this encryption, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let names = attribute_names(&self.attributes)?;
        let mut code = format!("encrypts {}", symbol_list(&names));
        if self.deterministic {
            code.push_str(", deterministic: true");
        }
        match self.case {
            Case::Keep => {}
            Case::Downcase => code.push_str(", downcase: true"),
            Case::IgnoreCase if !self.deterministic => {
                return Err("Ignore case needs deterministic encryption.");
            }
            Case::IgnoreCase => code.push_str(", ignore_case: true"),
        }
        if !self.compress {
            code.push_str(", compress: false");
        }
        match self.unencrypted_data {
            UnencryptedData::Default => {}
            UnencryptedData::Allow => code.push_str(", support_unencrypted_data: true"),
            UnencryptedData::Raise => code.push_str(", support_unencrypted_data: false"),
        }
        Ok(code)
    }
}

pub(crate) struct EncryptionDialog {
    editor: WeakEntity<Editor>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    attributes_input: Entity<InputField>,
    deterministic: bool,
    case: Case,
    compress: bool,
    unencrypted_data: UnencryptedData,
    error: Option<SharedString>,
}

impl EncryptionDialog {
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
        let defaults = EncryptionOptions::default();
        Self {
            facts: ProjectFacts::default(),
            _load_facts: ProjectFacts::load_into(&editor, cx, |this: &mut Self, facts| {
                this.facts = facts
            }),
            editor,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            attributes_input: cx.new(|cx| InputField::new(window, cx, "email").tab_index(0)),
            deterministic: defaults.deterministic,
            case: defaults.case,
            compress: defaults.compress,
            unencrypted_data: defaults.unencrypted_data,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> EncryptionOptions {
        EncryptionOptions {
            attributes: self.attributes_input.read(cx).text(cx),
            deterministic: self.deterministic,
            case: self.case,
            compress: self.compress,
            unencrypted_data: self.unencrypted_data,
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

    fn render_encryption_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let case_entries = Case::ALL
            .into_iter()
            .map(|case| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: case.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.case = case;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let unencrypted_data_entries = UnencryptedData::ALL
            .into_iter()
            .map(|unencrypted_data| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: unencrypted_data.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.unencrypted_data = unencrypted_data;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Attributes",
                Some("Separated by spaces or commas.".into()),
                select_box(
                    "encryption-attributes",
                    &self.attributes_input,
                    self.facts.items(Source::Columns),
                    true,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Deterministic",
                Some("The same value always encrypts the same way, so it can be queried.".into()),
                settings_layout::switch(
                    "deterministic",
                    self.deterministic,
                    cx.weak_entity(),
                    |this, value| this.deterministic = value,
                ),
            ),
            settings_layout::row(
                "Case",
                Some(self.case.description().into()),
                settings_layout::dropdown(
                    "encryption-case",
                    self.case.label(),
                    case_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Compress",
                Some("Compress long values before encrypting them.".into()),
                settings_layout::switch(
                    "compress",
                    self.compress,
                    cx.weak_entity(),
                    |this, value| this.compress = value,
                ),
            ),
            settings_layout::row(
                "Unencrypted data",
                Some(self.unencrypted_data.description().into()),
                settings_layout::dropdown(
                    "unencrypted-data",
                    self.unencrypted_data.label(),
                    unencrypted_data_entries,
                    window,
                    cx,
                ),
            ),
        ];
        settings_layout::group("Encryption", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for EncryptionDialog {}

impl ModalView for EncryptionDialog {}

impl Focusable for EncryptionDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.attributes_input.read(cx).focus_handle(cx)
    }
}

impl Render for EncryptionDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let items = self.render_encryption_section(window, cx);
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsEncryptionDialog")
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
                Modal::new("rails-encryption", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Encryption")
                            .description("Adds an Active Record encrypts at the cursor.")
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
                                            "classes/ActiveRecord/Encryption/EncryptableRecord.html#method-i-encrypts",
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

    fn encryption(attributes: &str) -> EncryptionOptions {
        EncryptionOptions {
            attributes: attributes.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_encryption_code() {
        assert_eq!(
            encryption("ssn, notes").code(),
            Ok("encrypts :ssn, :notes".to_string())
        );
        assert_eq!(
            EncryptionOptions {
                deterministic: true,
                case: Case::IgnoreCase,
                compress: false,
                unencrypted_data: UnencryptedData::Allow,
                ..encryption("email")
            }
            .code(),
            Ok(
                "encrypts :email, deterministic: true, ignore_case: true, compress: false, \
                support_unencrypted_data: true"
                    .to_string()
            )
        );
        assert_eq!(
            EncryptionOptions {
                case: Case::Downcase,
                unencrypted_data: UnencryptedData::Raise,
                ..encryption("email")
            }
            .code(),
            Ok("encrypts :email, downcase: true, support_unencrypted_data: false".to_string())
        );
    }

    #[test]
    fn test_encryption_errors() {
        assert_eq!(encryption(" ").code(), Err("Enter the attributes."));
        assert_eq!(
            EncryptionOptions {
                case: Case::IgnoreCase,
                ..encryption("email")
            }
            .code(),
            Err("Ignore case needs deterministic encryption.")
        );
    }
}
