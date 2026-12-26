use std::rc::Rc;

use editor::Editor;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Task,
    WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, Tooltip, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    combo_box::combo_box,
    project_facts::{ProjectFacts, Source},
    settings_layout::{self, DropdownEntry, ScrollingContent},
    validation_dialog::is_identifier,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Attachments {
    #[default]
    One,
    Many,
}

impl Attachments {
    const ALL: [Self; 2] = [Self::One, Self::Many];

    fn label(self) -> &'static str {
        match self {
            Self::One => "One",
            Self::Many => "Many",
        }
    }

    fn method(self) -> &'static str {
        match self {
            Self::One => "has_one_attached",
            Self::Many => "has_many_attached",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Purge {
    #[default]
    Later,
    Now,
    Keep,
}

impl Purge {
    const ALL: [Self; 3] = [Self::Later, Self::Now, Self::Keep];

    fn label(self) -> &'static str {
        match self {
            Self::Later => "Purge in a job",
            Self::Now => "Purge",
            Self::Keep => "Keep",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Later => "Delete the files in a background job when the record is destroyed.",
            Self::Now => "Delete the files right away when the record is destroyed.",
            Self::Keep => "Leave the files when the record is destroyed.",
        }
    }
}

/// `thumb:100x100` as a variant name and the size it is resized to fit.
fn parse_variant(text: &str) -> Option<(&str, u32, u32)> {
    let (name, size) = text.split_once(':')?;
    let (width, height) = size.split_once(['x', 'X'])?;
    let name = name.trim();
    if !is_identifier(name) || name.ends_with(['?', '!']) {
        return None;
    }
    Some((
        name,
        width.trim().parse().ok()?,
        height.trim().parse().ok()?,
    ))
}

/// A variant row as `name:WIDTHxHEIGHT`, or none when the row is empty, so
/// [`AttachmentOptions::code`] checks what a partly filled row lacks.
fn variant_text(name: &str, width: &str, height: &str) -> Option<String> {
    let (name, width, height) = (name.trim(), width.trim(), height.trim());
    if name.is_empty() && width.is_empty() && height.is_empty() {
        return None;
    }
    Some(format!("{name}:{width}x{height}"))
}

struct VariantRow {
    name: Entity<InputField>,
    width: Entity<InputField>,
    height: Entity<InputField>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachmentOptions {
    pub attachments: Attachments,
    pub name: String,
    pub purge: Purge,
    /// A service name from `config/storage.yml`; the app's service when empty.
    pub service: String,
    pub strict_loading: bool,
    /// Variants such as `thumb:100x100`, separated by spaces.
    pub variants: String,
    pub preprocessed: bool,
}

impl AttachmentOptions {
    /// The Ruby code for this attachment, or what is missing to write it.
    pub fn code(&self) -> Result<String, &'static str> {
        let name = self.name.trim().trim_start_matches(':');
        if name.is_empty() {
            return Err("Enter the name of the attachment.");
        }
        if !is_identifier(name) || name.ends_with(['?', '!']) {
            return Err("The name must be a Ruby identifier.");
        }
        let mut code = format!("{} :{name}", self.attachments.method());
        match self.purge {
            Purge::Later => {}
            Purge::Now => code.push_str(", dependent: :purge"),
            Purge::Keep => code.push_str(", dependent: false"),
        }
        let service = self.service.trim().trim_start_matches(':');
        if !service.is_empty() {
            if !is_identifier(service) || service.ends_with(['?', '!']) {
                return Err("The service must be a name from config/storage.yml.");
            }
            code.push_str(&format!(", service: :{service}"));
        }
        if self.strict_loading {
            code.push_str(", strict_loading: true");
        }
        let variants = self
            .variants
            .split(|character: char| character.is_whitespace() || character == ',')
            .filter(|variant| !variant.is_empty())
            .map(|variant| {
                parse_variant(variant)
                    .ok_or("Give each variant a name, and a width and height in whole pixels.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !variants.is_empty() {
            code.push_str(" do |attachable|");
            for (variant, width, height) in variants {
                code.push_str(&format!(
                    "\n  attachable.variant :{variant}, resize_to_limit: [ {width}, {height} ]"
                ));
                if self.preprocessed {
                    code.push_str(", preprocessed: true");
                }
            }
            code.push_str("\nend");
        }
        Ok(code)
    }
}

pub(crate) struct AttachmentDialog {
    editor: WeakEntity<Editor>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    service_input: Entity<InputField>,
    variants: Vec<VariantRow>,
    attachments: Attachments,
    purge: Purge,
    strict_loading: bool,
    preprocessed: bool,
    error: Option<SharedString>,
}

impl AttachmentDialog {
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
            name_input: input("avatar", window, cx),
            service_input: input("amazon", window, cx),
            variants: Vec::new(),
            attachments: Attachments::default(),
            purge: Purge::default(),
            strict_loading: false,
            preprocessed: false,
            error: None,
        }
    }

    fn options(&self, cx: &App) -> AttachmentOptions {
        AttachmentOptions {
            attachments: self.attachments,
            name: self.name_input.read(cx).text(cx),
            purge: self.purge,
            service: self.service_input.read(cx).text(cx),
            strict_loading: self.strict_loading,
            variants: self
                .variants
                .iter()
                .filter_map(|variant| {
                    variant_text(
                        &variant.name.read(cx).text(cx),
                        &variant.width.read(cx).text(cx),
                        &variant.height.read(cx).text(cx),
                    )
                })
                .collect::<Vec<_>>()
                .join(" "),
            preprocessed: self.preprocessed,
        }
    }

    fn add_variant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputField::new(window, cx, placeholder).tab_index(0))
        };
        let variant = VariantRow {
            name: input("thumb", window, cx),
            width: input("100", window, cx),
            height: input("100", window, cx),
        };
        window.focus(&variant.name.read(cx).focus_handle(cx), cx);
        self.variants.push(variant);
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

    fn render_attachment_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let attachments_entries = Attachments::ALL
            .into_iter()
            .map(|attachments| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: attachments.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.attachments = attachments;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let purge_entries = Purge::ALL
            .into_iter()
            .map(|purge| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: purge.label().into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.purge = purge;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Files",
                Some(format!("Uses {}.", self.attachments.method()).into()),
                settings_layout::dropdown(
                    "attachments",
                    self.attachments.label(),
                    attachments_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Name",
                Some("Read and assigned on the record, as in user.avatar.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Dependent",
                Some(self.purge.description().into()),
                settings_layout::dropdown("purge", self.purge.label(), purge_entries, window, cx),
            ),
            settings_layout::row(
                "Service",
                Some(
                    "A service from config/storage.yml. Leave empty for the app's service.".into(),
                ),
                combo_box(
                    "attachment-service",
                    &self.service_input,
                    self.facts.items(Source::StorageServices),
                    false,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Strict loading",
                Some("Raise when the attachment is loaded lazily.".into()),
                settings_layout::switch(
                    "strict-loading",
                    self.strict_loading,
                    cx.weak_entity(),
                    |this, value| this.strict_loading = value,
                ),
            ),
        ];
        settings_layout::group("Attachment", rows, cx)
    }

    fn render_variants_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = self
            .variants
            .iter()
            .enumerate()
            .map(|(index, variant)| {
                settings_layout::row(
                    format!("Variant {}", index + 1),
                    Some("Its name, and the width and height images are resized to fit.".into()),
                    h_flex()
                        .w(rems(20.))
                        .gap_1()
                        .child(div().flex_1().child(variant.name.clone()))
                        .child(div().w(rems(4.)).child(variant.width.clone()))
                        .child(Label::new("×").color(Color::Muted))
                        .child(div().w(rems(4.)).child(variant.height.clone()))
                        .child(
                            IconButton::new(("remove-variant", index), IconName::Close)
                                .icon_size(IconSize::Small)
                                .tooltip(Tooltip::text("Remove variant"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if index < this.variants.len() {
                                        this.variants.remove(index);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            .collect::<Vec<_>>();
        rows.push(settings_layout::row(
            "Add variant",
            Some("A resized version of images, such as a thumbnail.".into()),
            Button::new("add-variant", "Add variant")
                .style(ButtonStyle::Subtle)
                .on_click(cx.listener(|this, _, window, cx| this.add_variant(window, cx))),
        ));
        if !self.variants.is_empty() {
            rows.push(settings_layout::row(
                "Preprocessed",
                Some(
                    "Create the variants when the file is attached instead of on first view."
                        .into(),
                ),
                settings_layout::switch(
                    "preprocessed",
                    self.preprocessed,
                    cx.weak_entity(),
                    |this, value| this.preprocessed = value,
                ),
            ));
        }
        settings_layout::group("Variants", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for AttachmentDialog {}

impl ModalView for AttachmentDialog {}

impl Focusable for AttachmentDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for AttachmentDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = self.options(cx).code();
        let invalid = code.is_err();
        let error = self.error.clone().filter(|_| invalid);
        let mut items = self.render_attachment_section(window, cx);
        items.extend(self.render_variants_section(cx));
        let items = settings_layout::with_code_preview(items, code, cx);
        let items = self.content.render(items, cx);
        let documentation_page = match self.attachments {
            Attachments::One => {
                "classes/ActiveStorage/Attached/Model.html#method-i-has_one_attached"
            }
            Attachments::Many => {
                "classes/ActiveStorage/Attached/Model.html#method-i-has_many_attached"
            }
        };
        v_flex()
            .key_context("RailsAttachmentDialog")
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
                Modal::new("rails-attachment", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Insert Attachment")
                            .description("Adds an Active Storage attachment at the cursor.")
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
                                        settings_layout::api_documentation_url(documentation_page),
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

    fn attachment(attachments: Attachments, name: &str) -> AttachmentOptions {
        AttachmentOptions {
            attachments,
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_attachment_code() {
        assert_eq!(
            attachment(Attachments::One, "avatar").code(),
            Ok("has_one_attached :avatar".to_string())
        );
        assert_eq!(
            AttachmentOptions {
                purge: Purge::Keep,
                service: ":amazon".to_string(),
                strict_loading: true,
                ..attachment(Attachments::Many, "documents")
            }
            .code(),
            Ok(
                "has_many_attached :documents, dependent: false, service: :amazon, \
                strict_loading: true"
                    .to_string()
            )
        );
        assert_eq!(
            AttachmentOptions {
                purge: Purge::Now,
                variants: "thumb:100x100, medium:300X200".to_string(),
                preprocessed: true,
                ..attachment(Attachments::One, "avatar")
            }
            .code(),
            Ok(
                "has_one_attached :avatar, dependent: :purge do |attachable|\n  \
                attachable.variant :thumb, resize_to_limit: [ 100, 100 ], preprocessed: true\n  \
                attachable.variant :medium, resize_to_limit: [ 300, 200 ], preprocessed: true\n\
                end"
                .to_string()
            )
        );
    }

    #[test]
    fn test_attachment_errors() {
        assert_eq!(
            attachment(Attachments::One, " ").code(),
            Err("Enter the name of the attachment.")
        );
        assert_eq!(
            AttachmentOptions {
                service: "s3 bucket".to_string(),
                ..attachment(Attachments::One, "avatar")
            }
            .code(),
            Err("The service must be a name from config/storage.yml.")
        );
        assert_eq!(
            AttachmentOptions {
                variants: "thumb:100".to_string(),
                ..attachment(Attachments::One, "avatar")
            }
            .code(),
            Err("Give each variant a name, and a width and height in whole pixels.")
        );
    }

    #[test]
    fn test_variant_text() {
        assert_eq!(
            variant_text("thumb", "100", "80"),
            Some("thumb:100x80".to_string())
        );
        assert_eq!(variant_text(" ", "", ""), None);
        assert_eq!(variant_text("thumb", "", ""), Some("thumb:x".to_string()));
    }
}
