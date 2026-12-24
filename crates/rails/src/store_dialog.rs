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
    enum_dialog::affix,
    project_facts::{ProjectFacts, Source},
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::{is_identifier, words},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnType {
    #[default]
    Text,
    Json,
}

impl ColumnType {
    const ALL: [Self; 2] = [Self::Text, Self::Json];

    fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Json => "JSON",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Text => "Use store, which serializes the keys into a text column.",
            Self::Json => "Use store_accessor on a JSON, JSONB or hstore column.",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreCoder {
    #[default]
    Yaml,
    Json,
}

impl StoreCoder {
    const ALL: [Self; 2] = [Self::Yaml, Self::Json];

    fn label(self) -> &'static str {
        match self {
            Self::Yaml => "YAML",
            Self::Json => "JSON",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreOptions {
    pub column_type: ColumnType,
    pub column: String,
    /// Accessor names, separated by spaces or commas.
    pub accessors: String,
    pub coder: StoreCoder,
    pub prefix: bool,
    /// Used instead of the column name when `prefix` is on.
    pub prefix_name: String,
    pub suffix: bool,
    /// Used instead of the column name when `suffix` is on.
    pub suffix_name: String,
}

impl StoreOptions {
    /// The Ruby code for this store, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let column = self.column.trim().trim_start_matches(':');
        if column.is_empty() {
            return Err("Enter the column.");
        }
        if !is_identifier(column) || column.ends_with(['?', '!']) {
            return Err("The column must be a Ruby identifier.");
        }
        let accessors = words(&self.accessors);
        if !accessors
            .iter()
            .all(|accessor| is_identifier(accessor) && !accessor.ends_with(['?', '!']))
        {
            return Err("Each accessor must be a Ruby identifier.");
        }
        if accessors
            .iter()
            .enumerate()
            .any(|(index, accessor)| accessors[..index].contains(accessor))
        {
            return Err("Each accessor can only be listed once.");
        }
        let symbols = accessors
            .iter()
            .map(|accessor| format!(":{accessor}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut code = match self.column_type {
            ColumnType::Text => {
                let mut code = format!("store :{column}");
                if !accessors.is_empty() {
                    code.push_str(&format!(", accessors: [ {symbols} ]"));
                }
                if self.coder == StoreCoder::Json {
                    code.push_str(", coder: JSON");
                }
                code
            }
            ColumnType::Json => {
                if accessors.is_empty() {
                    return Err("Enter the accessors.");
                }
                format!("store_accessor :{column}, {symbols}")
            }
        };
        if !accessors.is_empty() {
            if self.prefix {
                code.push_str(&format!(", prefix: {}", affix(&self.prefix_name)?));
            }
            if self.suffix {
                code.push_str(&format!(", suffix: {}", affix(&self.suffix_name)?));
            }
        }
        Ok(code)
    }
}

pub(crate) struct StoreDialog {
    editor: WeakEntity<Editor>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    column_input: Entity<InputField>,
    accessors_input: Entity<InputField>,
    prefix_input: Entity<InputField>,
    suffix_input: Entity<InputField>,
    column_type: ColumnType,
    coder: StoreCoder,
    prefix: bool,
    suffix: bool,
    error: Option<SharedString>,
}

impl StoreDialog {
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
            column_input: input("settings", window, cx),
            accessors_input: input("theme locale", window, cx),
            prefix_input: input("settings", window, cx),
            suffix_input: input("settings", window, cx),
            column_type: ColumnType::default(),
            coder: StoreCoder::default(),
            prefix: false,
            suffix: false,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> StoreOptions {
        StoreOptions {
            column_type: self.column_type,
            column: self.column_input.read(cx).text(cx),
            accessors: self.accessors_input.read(cx).text(cx),
            coder: self.coder,
            prefix: self.prefix,
            prefix_name: self.prefix_input.read(cx).text(cx),
            suffix: self.suffix,
            suffix_name: self.suffix_input.read(cx).text(cx),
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

    fn render_store_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let column_type_entries = ColumnType::ALL
            .into_iter()
            .map(|column_type| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: column_type.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.column_type = column_type;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let mut rows = vec![
            settings_layout::row(
                "Column type",
                Some(self.column_type.description().into()),
                settings_layout::dropdown(
                    "column-type",
                    self.column_type.label(),
                    column_type_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Column",
                Some("The column that holds the keys.".into()),
                select_box(
                    "store-column",
                    &self.column_input,
                    self.facts.items(Source::Columns),
                    false,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Accessors",
                Some(match self.column_type {
                    ColumnType::Text => {
                        "Optional. Keys read and written as attributes, separated by spaces or commas."
                            .into()
                    }
                    ColumnType::Json => {
                        "Keys read and written as attributes, separated by spaces or commas.".into()
                    }
                }),
                settings_layout::text_input(&self.accessors_input),
            ),
        ];
        if self.column_type == ColumnType::Text {
            let coder_entries = StoreCoder::ALL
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
            rows.push(settings_layout::row(
                "Coder",
                Some("How the keys are written into the column.".into()),
                settings_layout::dropdown(
                    "store-coder",
                    self.coder.label(),
                    coder_entries,
                    window,
                    cx,
                ),
            ));
        }
        settings_layout::group("Store", rows, cx)
    }

    fn render_accessors_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![settings_layout::row(
            "Prefix",
            Some("Start the accessor names with a prefix, as in settings_theme.".into()),
            settings_layout::switch("prefix", self.prefix, cx.weak_entity(), |this, value| {
                this.prefix = value
            }),
        )];
        if self.prefix {
            rows.push(settings_layout::row(
                "Prefix name",
                Some("Leave it empty to use the column name.".into()),
                settings_layout::text_input(&self.prefix_input),
            ));
        }
        rows.push(settings_layout::row(
            "Suffix",
            Some("End the accessor names with a suffix, as in theme_settings.".into()),
            settings_layout::switch("suffix", self.suffix, cx.weak_entity(), |this, value| {
                this.suffix = value
            }),
        ));
        if self.suffix {
            rows.push(settings_layout::row(
                "Suffix name",
                Some("Leave it empty to use the column name.".into()),
                settings_layout::text_input(&self.suffix_input),
            ));
        }
        settings_layout::group("Accessor Names", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for StoreDialog {}

impl ModalView for StoreDialog {}

impl Focusable for StoreDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.column_input.read(cx).focus_handle(cx)
    }
}

impl Render for StoreDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .filter(|_| self.options(cx).code().is_err());
        let mut items = self.render_store_section(window, cx);
        items.extend(self.render_accessors_section(cx));
        let items = settings_layout::with_code_preview(items, self.options(cx).code(), cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsStoreDialog")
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
                Modal::new("rails-store", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Store")
                            .description("Adds an Active Record store at the cursor.")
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
                                            match self.column_type {
                                                ColumnType::Text => {
                                                    "classes/ActiveRecord/Store/ClassMethods.html#method-i-store"
                                                }
                                                ColumnType::Json => {
                                                    "classes/ActiveRecord/Store/ClassMethods.html#method-i-store_accessor"
                                                }
                                            },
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

    fn store(column_type: ColumnType, column: &str, accessors: &str) -> StoreOptions {
        StoreOptions {
            column_type,
            column: column.to_string(),
            accessors: accessors.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_store_code() {
        assert_eq!(
            store(ColumnType::Text, "settings", "").code(),
            Ok("store :settings".to_string())
        );
        assert_eq!(
            StoreOptions {
                coder: StoreCoder::Json,
                prefix: true,
                ..store(ColumnType::Text, "settings", "theme, locale")
            }
            .code(),
            Ok(
                "store :settings, accessors: [ :theme, :locale ], coder: JSON, prefix: true"
                    .to_string()
            )
        );
        assert_eq!(
            StoreOptions {
                suffix: true,
                suffix_name: "config".to_string(),
                coder: StoreCoder::Json,
                ..store(ColumnType::Json, ":preferences", "theme locale")
            }
            .code(),
            Ok("store_accessor :preferences, :theme, :locale, suffix: :config".to_string())
        );
    }

    #[test]
    fn test_store_errors() {
        assert_eq!(
            store(ColumnType::Text, " ", "").code(),
            Err("Enter the column.")
        );
        assert_eq!(
            store(ColumnType::Json, "settings", "").code(),
            Err("Enter the accessors.")
        );
        assert_eq!(
            store(ColumnType::Text, "settings", "theme theme").code(),
            Err("Each accessor can only be listed once.")
        );
        assert_eq!(
            store(ColumnType::Text, "settings", "dark?").code(),
            Err("Each accessor must be a Ruby identifier.")
        );
    }
}
