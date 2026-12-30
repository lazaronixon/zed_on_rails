//! The components the user adds to the view designer's palette, in the
//! manner of Delphi's component templates: where they're kept, how their code
//! follows the view they're added to, and the dialog that adds or edits one.

use std::{path::PathBuf, sync::Arc};

use editor::{Editor, EditorEvent};
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Window,
};
use language::Language;
use ui::{Modal, ModalFooter, ModalHeader, Switch, ToggleState, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::ModalView;

use crate::{
    combo_box::combo_box,
    project_facts::{camelize, pluralize},
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// Where an app's palette is kept, under the app, so it can be committed and
/// shared with the team.
pub(crate) const APP_PALETTE_FILE: &str = ".zed/rails_components.json";

/// The category a component goes in when none is given.
pub(crate) const DEFAULT_CATEGORY: &str = "My Components";

/// The palette of every app, in Zed's config folder.
pub(crate) fn user_palette_path() -> PathBuf {
    paths::config_dir().join("rails_components.json")
}

/// Which palette a component is kept in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PaletteScope {
    #[default]
    App,
    User,
}

impl PaletteScope {
    const ALL: [PaletteScope; 2] = [PaletteScope::App, PaletteScope::User];

    fn label(self) -> &'static str {
        match self {
            PaletteScope::App => "This App",
            PaletteScope::User => "All Apps",
        }
    }
}

/// The icons a component can be shown with: its key in the palette's file,
/// its name in the dialog, and the icon.
pub(crate) const PALETTE_ICONS: &[(&str, &str, IconName)] = &[
    ("star", "Star", IconName::Star),
    ("box", "Box", IconName::Box),
    ("text", "Text", IconName::Font),
    ("heading", "Heading", IconName::FontSize),
    ("link", "Link", IconName::Link),
    ("button", "Button", IconName::SquareDot),
    ("form", "Form", IconName::Notepad),
    ("field", "Field", IconName::CursorIBeam),
    ("check", "Check Box", IconName::Check),
    ("list", "List", IconName::ListTree),
    ("table", "Table", IconName::Table),
    ("image", "Image", IconName::Image),
    ("media", "Media", IconName::PlayOutlined),
    ("navigation", "Navigation", IconName::Menu),
    ("search", "Search", IconName::MagnifyingGlass),
    ("code", "Code", IconName::Code),
    ("partial", "Partial", IconName::FileCode),
    ("turbo", "Turbo", IconName::Rerun),
    ("mail", "Mail", IconName::Envelope),
    ("time", "Time", IconName::Clock),
    ("lock", "Lock", IconName::Lock),
    ("sparkle", "Sparkle", IconName::Sparkle),
];

/// The icon of the key `key`, or the star of a key the list doesn't have.
pub(crate) fn palette_icon(key: &str) -> IconName {
    PALETTE_ICONS
        .iter()
        .find(|(icon_key, _, _)| *icon_key == key)
        .map_or(IconName::Star, |(_, _, icon)| *icon)
}

fn icon_label(key: &str) -> &'static str {
    PALETTE_ICONS
        .iter()
        .find(|(icon_key, _, _)| *icon_key == key)
        .map_or("Star", |(_, label, _)| label)
}

/// A piece of a view the user added to the palette, to add again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PaletteItem {
    pub(crate) name: String,
    /// The palette heading it's listed under: one of the palette's own
    /// sections, or one of the user's.
    pub(crate) category: String,
    /// A key of [`PALETTE_ICONS`].
    pub(crate) icon: String,
    pub(crate) description: String,
    /// The code it adds, with the placeholders [`expand`] fills in.
    pub(crate) code: String,
    /// Which file it's kept in, which isn't written in the file.
    pub(crate) scope: PaletteScope,
}

impl PaletteItem {
    pub(crate) fn new(name: String, code: String) -> Self {
        Self {
            name,
            category: DEFAULT_CATEGORY.to_string(),
            icon: PALETTE_ICONS[0].0.to_string(),
            description: String::new(),
            code,
            scope: PaletteScope::App,
        }
    }
}

/// The components of a palette's file: a list of objects with at least a
/// name and the code. What isn't one is left out, so one bad item doesn't
/// lose the rest.
pub(crate) fn parse_palette_items(text: &str, scope: PaletteScope) -> Vec<PaletteItem> {
    let Some(serde_json::Value::Array(values)) = serde_json::from_str(text).log_err() else {
        return Vec::new();
    };
    let text_of = |value: &serde_json::Value, key: &str| {
        value
            .get(key)
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    values
        .iter()
        .filter_map(|value| {
            Some(PaletteItem {
                name: text_of(value, "name")?,
                code: value.get("code")?.as_str()?.to_string(),
                category: text_of(value, "category")
                    .unwrap_or_else(|| DEFAULT_CATEGORY.to_string()),
                icon: text_of(value, "icon").unwrap_or_else(|| PALETTE_ICONS[0].0.to_string()),
                description: text_of(value, "description").unwrap_or_default(),
                scope,
            })
        })
        .collect()
}

/// The file of the components of `items` kept in `scope`.
pub(crate) fn write_palette_items(items: &[PaletteItem], scope: PaletteScope) -> String {
    let values = items
        .iter()
        .filter(|item| item.scope == scope)
        .map(|item| {
            let mut value = serde_json::json!({
                "name": item.name,
                "category": item.category,
                "icon": item.icon,
            });
            if !item.description.is_empty() {
                value["description"] = item.description.clone().into();
            }
            value["code"] = item.code.clone().into();
            value
        })
        .collect::<Vec<_>>();
    let mut text = serde_json::to_string_pretty(&values).unwrap_or_else(|_| "[]".to_string());
    text.push('\n');
    text
}

/// `label`, or with a number after it when a component has that name.
pub(crate) fn unique_name(label: &str, items: &[PaletteItem]) -> String {
    let taken = |name: &str| items.iter().any(|item| item.name == name);
    if !taken(label) {
        return label.to_string();
    }
    (2..)
        .map(|number| format!("{label} {number}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| label.to_string())
}

/// Where a component's code names the record of the view it's added to, in
/// its singular, its plural and its class, and the form builder of the form
/// it's added in.
const MODEL_TOKEN: &str = "{{model}}";
const MODELS_TOKEN: &str = "{{models}}";
const CLASS_TOKEN: &str = "{{Model}}";
const FORM_TOKEN: &str = "{{form}}";

/// What a component's placeholders are filled in with where it's added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    /// The record's name in the singular, such as `post`.
    pub(crate) model: String,
    /// The form builder's variable, when it goes in a form.
    pub(crate) form: Option<String>,
}

/// `code` with its placeholders filled in for `placement`.
pub(crate) fn expand(code: &str, placement: &Placement) -> String {
    specialize_model(code, &placement.model)
        .replace(FORM_TOKEN, placement.form.as_deref().unwrap_or("form"))
}

/// Whether `code` names the record it's added for through placeholders.
fn adapts_to_model(code: &str) -> bool {
    [MODEL_TOKEN, MODELS_TOKEN, CLASS_TOKEN]
        .iter()
        .any(|token| code.contains(token))
}

fn adapts_to_form(code: &str) -> bool {
    code.contains(FORM_TOKEN)
}

/// Whether `character` can be part of a word that `word` is a piece of, so
/// `post` isn't found in `poster` or `repost`. An underscore isn't, so it is
/// found in `edit_post_path`.
fn continues_word(character: Option<char>) -> bool {
    character.is_some_and(|character| character.is_ascii_alphanumeric())
}

/// `text` with every `word` that stands as a word replaced with
/// `replacement`, when the character after it is `next`, if there is one.
fn replace_word(text: &str, word: &str, replacement: &str, next: Option<char>) -> String {
    if word.is_empty() {
        return text.to_string();
    }
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    let mut before = None;
    while let Some(position) = rest.find(word) {
        let previous = rest[..position].chars().last().or(before);
        let after = rest[position + word.len()..].chars().next();
        let stands_alone = !continues_word(previous)
            && !continues_word(after)
            && next.is_none_or(|next| after == Some(next));
        result.push_str(&rest[..position]);
        result.push_str(if stands_alone { replacement } else { word });
        before = word.chars().last();
        rest = &rest[position + word.len()..];
    }
    result.push_str(rest);
    result
}

fn names_model(code: &str, model: &str) -> bool {
    generalize_model(code, model) != code
}

/// `code` with the record `model` written as placeholders, so it names the
/// record of the view it's added to.
fn generalize_model(code: &str, model: &str) -> String {
    let code = replace_word(code, &pluralize(model), MODELS_TOKEN, None);
    let code = replace_word(&code, &camelize(model), CLASS_TOKEN, None);
    replace_word(&code, model, MODEL_TOKEN, None)
}

/// `code` with the record's placeholders written as `model`, leaving the
/// form builder's.
fn specialize_model(code: &str, model: &str) -> String {
    code.replace(MODELS_TOKEN, &pluralize(model))
        .replace(CLASS_TOKEN, &camelize(model))
        .replace(MODEL_TOKEN, model)
}

fn names_form(code: &str, form: &str) -> bool {
    generalize_form(code, form) != code
}

/// `code` with the form builder `form` written as a placeholder where its
/// methods are called, so it calls the builder of the form it's added in.
fn generalize_form(code: &str, form: &str) -> String {
    replace_word(code, form, FORM_TOKEN, Some('.'))
}

/// The dialog that adds an element of a view to the palette, or edits a
/// component of the palette.
pub(crate) struct PaletteItemDialog {
    editing: bool,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    name_input: Entity<InputField>,
    category_input: Entity<InputField>,
    description_input: Entity<InputField>,
    code_editor: Entity<Editor>,
    icon: String,
    scope: PaletteScope,
    /// What the placeholders are filled in with where the element is now.
    placement: Placement,
    /// The categories the palette has, to pick from.
    categories: Vec<String>,
    /// The names of the palette's other components, by the file they're in.
    taken_names: Vec<(PaletteScope, String)>,
    show_error: bool,
    on_save: Box<dyn Fn(PaletteItem, &mut Window, &mut App)>,
    _subscriptions: Vec<Subscription>,
}

impl PaletteItemDialog {
    /// `item` is the component to edit, or the element's to add, with
    /// `editing` false. `others` are the palette's other components.
    pub(crate) fn new(
        item: PaletteItem,
        editing: bool,
        placement: Placement,
        categories: Vec<String>,
        others: &[PaletteItem],
        language: Option<Arc<Language>>,
        on_save: impl Fn(PaletteItem, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name_input = cx.new(|cx| InputField::new(window, cx, "Card").tab_index(0));
        name_input.update(cx, |input, cx| input.set_text(&item.name, window, cx));
        let category_input =
            cx.new(|cx| InputField::new(window, cx, DEFAULT_CATEGORY).tab_index(0));
        category_input.update(cx, |input, cx| input.set_text(&item.category, window, cx));
        let description_input = cx.new(|cx| {
            InputField::new(window, cx, "What it is, shown when it's hovered").tab_index(0)
        });
        description_input.update(cx, |input, cx| {
            input.set_text(&item.description, window, cx)
        });
        let code_editor = cx.new(|cx| {
            let mut editor = Editor::multi_line(window, cx);
            editor.set_text(item.code.as_str(), window, cx);
            editor
        });
        if let Some(language) = language
            && let Some(buffer) = code_editor.read(cx).buffer().read(cx).as_singleton()
        {
            buffer.update(cx, |buffer, cx| buffer.set_language(Some(language), cx));
        }
        let mut subscriptions = settings_layout::redraw_on_edit(
            [&name_input, &category_input, &description_input],
            window,
            cx,
        );
        subscriptions.push(cx.subscribe(&code_editor, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                cx.notify();
            }
        }));
        Self {
            editing,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(),
            name_input,
            category_input,
            description_input,
            code_editor,
            icon: item.icon,
            scope: item.scope,
            placement,
            categories,
            taken_names: others
                .iter()
                .map(|other| (other.scope, other.name.clone()))
                .collect(),
            show_error: false,
            on_save: Box::new(on_save),
            _subscriptions: subscriptions,
        }
    }

    fn code(&self, cx: &App) -> String {
        self.code_editor.read(cx).text(cx)
    }

    fn item(&self, cx: &App) -> Result<PaletteItem, &'static str> {
        let name = self.name_input.read(cx).text(cx).trim().to_string();
        if name.is_empty() {
            return Err("Enter the component's name.");
        }
        if self
            .taken_names
            .iter()
            .any(|(scope, taken)| *scope == self.scope && *taken == name)
        {
            return Err("The palette has a component of this name.");
        }
        let code = self.code(cx);
        if code.trim().is_empty() {
            return Err("Enter the component's code.");
        }
        let category = self.category_input.read(cx).text(cx).trim().to_string();
        Ok(PaletteItem {
            name,
            category: if category.is_empty() {
                DEFAULT_CATEGORY.to_string()
            } else {
                category
            },
            icon: self.icon.clone(),
            description: self.description_input.read(cx).text(cx).trim().to_string(),
            code: code.trim_end().to_string(),
            scope: self.scope,
        })
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.item(cx) {
            Ok(item) => {
                cx.emit(DismissEvent);
                (self.on_save)(item, window, cx);
            }
            Err(_) => {
                self.show_error = true;
                cx.notify();
            }
        }
    }

    fn set_code(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        self.code_editor
            .update(cx, |editor, cx| editor.set_text(code, window, cx));
        cx.notify();
    }

    /// Writes the record in the code as placeholders, or back as the record
    /// of the view the element is in.
    fn set_adapts_to_model(&mut self, adapts: bool, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.code(cx);
        let code = if adapts {
            generalize_model(&code, &self.placement.model)
        } else {
            specialize_model(&code, &self.placement.model)
        };
        self.set_code(code, window, cx);
    }

    fn set_adapts_to_form(&mut self, adapts: bool, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.code(cx);
        let form = self.placement.form.clone().unwrap_or_else(|| "form".into());
        let code = if adapts {
            generalize_form(&code, &form)
        } else {
            code.replace(FORM_TOKEN, &form)
        };
        self.set_code(code, window, cx);
    }

    fn switch_row(
        &self,
        id: &'static str,
        title: &'static str,
        description: String,
        on: bool,
        set: fn(&mut Self, bool, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        settings_layout::row(
            title,
            Some(description.into()),
            Switch::new(id, on.into())
                .tab_index(0isize)
                .on_click(move |state, window, cx| {
                    let on = *state == ToggleState::Selected;
                    this.update(cx, |this, cx| set(this, on, window, cx))
                        .log_err();
                }),
        )
    }

    fn render_component_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let icon_entries = PALETTE_ICONS
            .iter()
            .map(|(key, label, _)| {
                let this = cx.weak_entity();
                let key = key.to_string();
                DropdownEntry {
                    label: (*label).into(),
                    on_select: std::rc::Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.icon = key.clone();
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Name",
                Some("What the palette lists it as.".into()),
                settings_layout::text_input(&self.name_input),
            ),
            settings_layout::row(
                "Category",
                Some(
                    "The heading it's listed under: one of the palette's sections, or a new one."
                        .into(),
                ),
                combo_box(
                    "palette-item-category",
                    &self.category_input,
                    self.categories.clone(),
                    false,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Icon",
                None,
                h_flex()
                    .gap_2()
                    .child(
                        Icon::new(palette_icon(&self.icon))
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(settings_layout::dropdown(
                        "palette-item-icon",
                        icon_label(&self.icon),
                        icon_entries,
                        window,
                        cx,
                    )),
            ),
            settings_layout::row(
                "Description",
                Some("Shown with its code when it's hovered in the palette.".into()),
                settings_layout::text_input(&self.description_input),
            ),
        ];
        settings_layout::group("Component", rows, cx)
    }

    fn render_code_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let code = self.code(cx);
        let mut rows = vec![
            div()
                .w_full()
                .my_1()
                .h(rems(14.))
                .border_1()
                .border_color(cx.theme().colors().border)
                .rounded_sm()
                .overflow_hidden()
                .child(self.code_editor.clone())
                .into_any_element(),
        ];
        let model = &self.placement.model;
        let adapts_model = adapts_to_model(&code);
        if adapts_model || names_model(&code, model) {
            rows.push(self.switch_row(
                "palette-item-model",
                "Follow the view's record",
                format!(
                    "Writes {model}, {} and {} as the record of the view it's added to, as {{{{model}}}}, {{{{models}}}} and {{{{Model}}}}.",
                    pluralize(model),
                    camelize(model),
                ),
                adapts_model,
                Self::set_adapts_to_model,
                cx,
            ));
        }
        let form = self.placement.form.as_deref().unwrap_or("form");
        let adapts_form = adapts_to_form(&code);
        if adapts_form || (self.placement.form.is_some() && names_form(&code, form)) {
            rows.push(self.switch_row(
                "palette-item-form",
                "Follow the form",
                format!(
                    "Calls the form builder of the form it's added in, as {{{{form}}}}, instead of {form}."
                ),
                adapts_form,
                Self::set_adapts_to_form,
                cx,
            ));
        }
        settings_layout::group("Code", rows, cx)
    }

    fn render_saved_in_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let entries = PaletteScope::ALL
            .iter()
            .map(|scope| {
                let this = cx.weak_entity();
                let scope = *scope;
                DropdownEntry {
                    label: scope.label().into(),
                    on_select: std::rc::Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.scope = scope;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let description = match self.scope {
            PaletteScope::App => format!(
                "Kept in the app's {APP_PALETTE_FILE}, which can be committed to share it with the team."
            ),
            PaletteScope::User => {
                "Kept in Zed's config folder, in the palette of every app.".to_string()
            }
        };
        settings_layout::group(
            "Saved In",
            vec![settings_layout::row(
                "Palette",
                Some(description.into()),
                settings_layout::dropdown(
                    "palette-item-scope",
                    self.scope.label(),
                    entries,
                    window,
                    cx,
                ),
            )],
            cx,
        )
    }
}

impl EventEmitter<DismissEvent> for PaletteItemDialog {}

impl ModalView for PaletteItemDialog {}

impl Focusable for PaletteItemDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for PaletteItemDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let item = self.item(cx);
        let error = match &item {
            Err(error) if self.show_error => Some(*error),
            _ => None,
        };
        let mut items = self.render_component_section(window, cx);
        items.extend(self.render_code_section(cx));
        items.extend(self.render_saved_in_section(window, cx));
        let code = self.code(cx);
        if adapts_to_model(&code) || adapts_to_form(&code) {
            let example = Placement {
                model: "article".into(),
                form: Some("f".into()),
            };
            items = settings_layout::with_code_preview(
                items,
                Ok::<_, SharedString>(expand(&code, &example)),
                cx,
            );
        }
        let items = self.content.render(items, cx);
        let (headline, description, button) = if self.editing {
            (
                "Edit Palette Component",
                "Changes a component you added to the palette.",
                "Save",
            )
        } else {
            (
                "Add to Palette",
                "Keeps the element as a component of the palette, to add again by dragging or double-clicking it.",
                "Add",
            )
        };
        v_flex()
            .key_context("RailsPaletteItemDialog")
            .track_focus(&self.focus_handle)
            .tab_group()
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.save(window, cx)))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            // Escape reaches here from the code once it has nothing of its own
            // to cancel, such as a completion menu.
            .on_action(cx.listener(|_, _: &editor::actions::Cancel, _, cx| cx.emit(DismissEvent)))
            .elevation_3(cx)
            .w(settings_layout::dialog_width())
            .max_h(rems(44.))
            .child(
                Modal::new("rails-palette-item", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline(headline)
                            .description(description)
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(error.map(settings_layout::error_label))
                            .end_slot(
                                Button::new("save", button)
                                    .style(ButtonStyle::Subtle)
                                    .disabled(item.is_err() && self.show_error)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.save(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_palette_items_round_trip() {
        let items = vec![
            PaletteItem {
                category: "Cards".into(),
                icon: "box".into(),
                description: "A card".into(),
                ..PaletteItem::new("Card".into(), "<div class=\"card\"></div>".into())
            },
            PaletteItem {
                scope: PaletteScope::User,
                ..PaletteItem::new("Shared".into(), "<p></p>".into())
            },
        ];
        let app = parse_palette_items(
            &write_palette_items(&items, PaletteScope::App),
            PaletteScope::App,
        );
        assert_eq!(app, items[..1]);
        let user = parse_palette_items(
            &write_palette_items(&items, PaletteScope::User),
            PaletteScope::User,
        );
        assert_eq!(user, items[1..]);
        // The first palette's file had only a name and the code.
        assert_eq!(
            parse_palette_items(
                r#"[{"name": "a"}, {"name": "b", "code": "<b></b>"}]"#,
                PaletteScope::App
            ),
            [PaletteItem::new("b".into(), "<b></b>".into())]
        );
        assert!(parse_palette_items("not json", PaletteScope::App).is_empty());
    }

    #[test]
    fn test_unique_name() {
        let items = [
            PaletteItem::new("div".into(), String::new()),
            PaletteItem::new("div 2".into(), String::new()),
        ];
        assert_eq!(unique_name("p", &items), "p");
        assert_eq!(unique_name("div", &items), "div 3");
    }

    #[test]
    fn test_model_placeholders() {
        let code = "<%= link_to @line_item.name, edit_line_item_path(@line_item) %>\n<% @line_items.each do |line_item| %><%= LineItem.count %><% end %>\n<p>line_itemizer</p>";
        let generalized = generalize_model(code, "line_item");
        assert_eq!(
            generalized,
            "<%= link_to @{{model}}.name, edit_{{model}}_path(@{{model}}) %>\n<% @{{models}}.each do |{{model}}| %><%= {{Model}}.count %><% end %>\n<p>line_itemizer</p>"
        );
        assert!(adapts_to_model(&generalized));
        let placement = Placement {
            model: "post".into(),
            form: None,
        };
        assert_eq!(
            expand(&generalized, &placement),
            "<%= link_to @post.name, edit_post_path(@post) %>\n<% @posts.each do |post| %><%= Post.count %><% end %>\n<p>line_itemizer</p>"
        );
        assert!(!names_model("<p>Customers</p>", "post"));
    }

    #[test]
    fn test_form_placeholder() {
        let code = "<%= f.label :name %>\n<%= f.text_field :name, class: \"f\" %>";
        let generalized = generalize_form(code, "f");
        assert_eq!(
            generalized,
            "<%= {{form}}.label :name %>\n<%= {{form}}.text_field :name, class: \"f\" %>"
        );
        assert_eq!(
            expand(
                &generalized,
                &Placement {
                    model: "post".into(),
                    form: Some("form".into()),
                }
            ),
            "<%= form.label :name %>\n<%= form.text_field :name, class: \"f\" %>"
        );
    }
}
