//! A visual editor of a `.gitignore`, a `.dockerignore` or a
//! `.gitattributes`: its patterns, and the attributes a `.gitattributes`
//! gives each, under the comment that describes each block of them, added,
//! edited and deleted in dialogs that change only their own line.

use std::{ops::Range, rc::Rc};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};
use crate::project_facts::Source;

actions!(
    gitignore_editor,
    [
        /// Opens the dialog that edits the selected pattern.
        EditPattern,
        /// Deletes the selected pattern.
        DeletePattern,
        /// Shows the code, with the cursor on the selected pattern.
        ShowPatternInCode,
    ]
);

const PATTERN_WIDTH: Pixels = px(320.);
const EFFECT_WIDTH: Pixels = px(120.);
const ATTRIBUTES_WIDTH: Pixels = px(260.);

// The file

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IgnoreFile {
    Git,
    Docker,
    /// A `.gitattributes`, whose patterns each set attributes rather than
    /// ignore what they match.
    GitAttributes,
}

/// Attributes `.gitattributes` lines commonly set, which its dialog
/// suggests.
const COMMON_ATTRIBUTES: &[&str] = &[
    "linguist-generated",
    "linguist-vendored",
    "linguist-documentation",
    "binary",
    "text",
    "-text",
    "eol=lf",
    "eol=crlf",
    "-diff",
    "diff=rails_credentials",
    "merge=union",
    "export-ignore",
    "filter=lfs",
    "diff=lfs",
    "merge=lfs",
];

impl IgnoreFile {
    fn file_name(self) -> &'static str {
        match self {
            IgnoreFile::Git => ".gitignore",
            IgnoreFile::Docker => ".dockerignore",
            IgnoreFile::GitAttributes => ".gitattributes",
        }
    }

    fn guide(self) -> &'static str {
        match self {
            IgnoreFile::Git => "https://git-scm.com/docs/gitignore#_pattern_format",
            IgnoreFile::Docker => {
                "https://docs.docker.com/build/concepts/context/#dockerignore-files"
            }
            IgnoreFile::GitAttributes => "https://git-scm.com/docs/gitattributes",
        }
    }

    fn description(self) -> &'static str {
        match self {
            IgnoreFile::Git => "The files Git doesn't track, unless a pattern below keeps them.",
            IgnoreFile::Docker => {
                "The files Docker leaves out of the build context, unless a pattern below keeps them."
            }
            IgnoreFile::GitAttributes => {
                "The attributes Git gives the files a pattern matches, such as how it diffs them."
            }
        }
    }

    fn effect_title(self) -> &'static str {
        match self {
            IgnoreFile::GitAttributes => "Attributes",
            IgnoreFile::Git | IgnoreFile::Docker => "Effect",
        }
    }

    fn pattern_description(self) -> &'static str {
        match self {
            IgnoreFile::Git | IgnoreFile::GitAttributes => {
                "The files it matches, such as *.log. A slash at the start or in the middle matches from this folder, and one at the end only folders."
            }
            IgnoreFile::Docker => {
                "The files it matches, from the build context's root, such as /log/*. Start it with **/ to match in any folder."
            }
        }
    }

    /// What the switch of a pattern starting with `!` says. A
    /// `.gitattributes` has none: its patterns set attributes.
    fn keep_title(self) -> &'static str {
        match self {
            IgnoreFile::Git | IgnoreFile::GitAttributes => "Keep in Git",
            IgnoreFile::Docker => "Keep in the build",
        }
    }

    fn keep_description(self) -> &'static str {
        match self {
            IgnoreFile::Git | IgnoreFile::GitAttributes => {
                "Has Git track what it matches again, though a pattern above ignores it, such as /tmp/.keep."
            }
            IgnoreFile::Docker => {
                "Has Docker send what it matches again, though a pattern above leaves it out, such as /log/.keep."
            }
        }
    }

    fn add_tooltip(self) -> &'static str {
        match self {
            IgnoreFile::Git => "Adds a pattern of files Git doesn't track, such as *.log.",
            IgnoreFile::Docker => {
                "Adds a pattern of files Docker leaves out of the build, such as /tmp/*."
            }
            IgnoreFile::GitAttributes => {
                "Gives the files a pattern matches attributes, such as linguist-generated."
            }
        }
    }

    fn ignored_label(self) -> &'static str {
        match self {
            IgnoreFile::Git | IgnoreFile::GitAttributes => "Ignored",
            IgnoreFile::Docker => "Left out",
        }
    }
}

/// The kind of ignore file at `path`, in any folder.
pub(crate) fn ignore_file(path: &str) -> Option<IgnoreFile> {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    match file_name {
        ".gitignore" => Some(IgnoreFile::Git),
        ".dockerignore" => Some(IgnoreFile::Docker),
        ".gitattributes" => Some(IgnoreFile::GitAttributes),
        _ => None,
    }
}

/// A pattern line of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pattern {
    /// The line, without its line break.
    range: Range<usize>,
    /// The pattern without its `!`.
    pattern: String,
    /// Whether it starts with `!`, which has Git track what it matches again.
    keeps: bool,
    /// The attributes a `.gitattributes` line sets, as written.
    attributes: String,
    /// The comment right above its block, which shows as its heading.
    group: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Gitignore {
    /// The headings: the text of the comments above blocks of patterns.
    groups: Vec<String>,
    patterns: Vec<Pattern>,
}

/// The patterns of a file of `kind`. Only a `.gitattributes` line has
/// attributes after its pattern; in the other files a space belongs to the
/// pattern.
fn parse_patterns(text: &str, kind: IgnoreFile) -> Gitignore {
    let mut parsed = parse_gitignore(text);
    if kind == IgnoreFile::GitAttributes {
        for pattern in &mut parsed.patterns {
            let line = text
                .get(pattern.range.clone())
                .unwrap_or_default()
                .trim_end();
            let (name, attributes) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            pattern.pattern = name.to_string();
            pattern.keeps = false;
            pattern.attributes = attributes.trim().to_string();
        }
    }
    parsed
}

/// The patterns of a file, by the lines they're on, as every kind has them.
fn parse_gitignore(text: &str) -> Gitignore {
    let mut gitignore = Gitignore::default();
    let mut comment: Vec<String> = Vec::new();
    // Whether the last line was a pattern, so the next is in its block.
    let mut in_block = false;
    let mut group = None;
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            comment.clear();
            in_block = false;
            continue;
        }
        if let Some(text) = trimmed.strip_prefix('#') {
            if in_block {
                comment.clear();
                in_block = false;
            }
            comment.push(text.trim().to_string());
            continue;
        }
        if !in_block {
            let heading = comment
                .iter()
                .filter(|line| !line.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            group = (!heading.is_empty()).then(|| {
                gitignore.groups.push(heading);
                gitignore.groups.len() - 1
            });
            comment.clear();
            in_block = true;
        }
        let (keeps, pattern) = match line.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        gitignore.patterns.push(Pattern {
            range: line_start..line_start + line.len(),
            pattern: pattern.trim_end().to_string(),
            keeps,
            attributes: String::new(),
            group,
        });
    }
    gitignore
}

/// Where a pattern applies, in words.
fn applies_to(kind: IgnoreFile, pattern: &str) -> String {
    if kind == IgnoreFile::Docker {
        // Docker matches every pattern from the context's root, and a
        // trailing slash changes nothing.
        return if pattern.starts_with("**/") {
            "Anywhere".to_string()
        } else {
            "From the root".to_string()
        };
    }
    let anchored = pattern.trim_end_matches('/').contains('/');
    let folders_only = pattern.ends_with('/');
    match (anchored, folders_only) {
        (true, true) => "Folders, from this folder".to_string(),
        (true, false) => "From this folder".to_string(),
        (false, true) => "Folders, anywhere".to_string(),
        (false, false) => "Anywhere".to_string(),
    }
}

fn pattern_line(pattern: &str, keeps: bool) -> String {
    let pattern = pattern.trim();
    // A pattern that starts with `#` or `!` itself takes a backslash.
    let escaped = if pattern.starts_with(['#', '!']) {
        format!("\\{pattern}")
    } else {
        pattern.to_string()
    };
    if keeps {
        format!("!{escaped}")
    } else {
        escaped
    }
}

fn with_pattern_edited(text: &str, index: usize, line: &str) -> Option<(Range<usize>, String)> {
    let pattern = parse_gitignore(text).patterns.into_iter().nth(index)?;
    Some((pattern.range, line.to_string()))
}

/// The edit that adds `line` after the pattern `after`, or at the file's end.
fn pattern_addition(text: &str, after: Option<usize>, line: &str) -> (Range<usize>, String) {
    match after.and_then(|index| parse_gitignore(text).patterns.into_iter().nth(index)) {
        Some(pattern) => (pattern.range.end..pattern.range.end, format!("\n{line}")),
        None if text.is_empty() || text.ends_with('\n') => {
            (text.len()..text.len(), format!("{line}\n"))
        }
        None => (text.len()..text.len(), format!("\n{line}\n")),
    }
}

fn pattern_deletion(text: &str, index: usize) -> Option<Range<usize>> {
    let pattern = parse_gitignore(text).patterns.into_iter().nth(index)?;
    let end = if text[pattern.range.end..].starts_with("\r\n") {
        pattern.range.end + 2
    } else if text[pattern.range.end..].starts_with('\n') {
        pattern.range.end + 1
    } else {
        pattern.range.end
    };
    Some(pattern.range.start..end)
}

// Opening the editor

pub(crate) struct GitignoreVisualEditor;

impl VisualEditorProvider for GitignoreVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| ignore_file(file.path().as_unix_str()).is_some())
    }

    fn build(
        &self,
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Box<dyn ItemHandle> {
        let workspace_handle = cx.weak_entity();
        let project = workspace.project().clone();
        let kind = buffer
            .read(cx)
            .file()
            .and_then(|file| ignore_file(file.path().as_unix_str()))
            .unwrap_or(IgnoreFile::Git);
        Box::new(
            cx.new(|cx| GitignoreEditor::new(workspace_handle, project, buffer, kind, window, cx)),
        )
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<GitignoreEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

// The view

pub(crate) struct GitignoreEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    kind: IgnoreFile,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    gitignore: Gitignore,
    /// The selected pattern, by index.
    selected: Option<usize>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl GitignoreEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        kind: IgnoreFile,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(cx),
            BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                cx.emit(ItemEvent::UpdateTab);
            }
            _ => {}
        });
        let mut this = Self {
            workspace,
            project,
            buffer,
            kind,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            gitignore: Gitignore::default(),
            selected: None,
            context_menu: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.gitignore = parse_patterns(&self.buffer.read(cx).text(), self.kind);
        if self
            .selected
            .is_some_and(|selected| selected >= self.gitignore.patterns.len())
        {
            self.selected = None;
        }
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(last) = self.gitignore.patterns.len().checked_sub(1) else {
            return;
        };
        self.selected = Some(match self.selected {
            Some(current) => current.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        });
        cx.notify();
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let pattern = self.gitignore.patterns.get(self.selected?)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(pattern.range.start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    /// A handler that makes the edit `edit` builds from the pattern line its
    /// dialog built, unless the file changed while the dialog was open.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        edit: impl Fn(&str, &str) -> Option<(Range<usize>, String)> + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let file_name = self.kind.file_name();
        let this = cx.weak_entity();
        Rc::new(move |line, _, cx| {
            this.update(cx, |this, cx| {
                let buffer = this.buffer.read(cx);
                if buffer.version() != version {
                    this.show_error(
                        format!("{file_name} changed while the dialog was open. Try again."),
                        cx,
                    );
                    return;
                }
                if let Some(edit) = edit(&buffer.text(), &line) {
                    this.buffer
                        .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
                }
            })
            .log_err();
        })
    }

    fn open_pattern_dialog(
        &self,
        current: Option<&Pattern>,
        insert: InsertHandler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let attributes = self.kind == IgnoreFile::GitAttributes;
        let mut fields = vec![
            OptionField::text(
                "pattern",
                "Pattern",
                self.kind.pattern_description(),
                if attributes { "db/schema.rb" } else { "/tmp/*" },
            )
            .initial(
                current
                    .map(|pattern| pattern.pattern.clone())
                    .unwrap_or_default(),
            ),
        ];
        if attributes {
            fields.push(
                OptionField::text(
                    "attributes",
                    "Attributes",
                    "What Git sets for what it matches, separated by spaces, such as linguist-generated. A - before one unsets it.",
                    "linguist-generated",
                )
                .initial(
                    current
                        .map(|pattern| pattern.attributes.clone())
                        .unwrap_or_default(),
                )
                .suggest(Source::Fixed(COMMON_ATTRIBUTES), true),
            );
        } else {
            fields.push(OptionField::switch(
                "keep",
                self.kind.keep_title(),
                self.kind.keep_description(),
                current.is_some_and(|pattern| pattern.keeps),
            ));
        }
        let spec = OptionsSpec {
            id: "rails-gitignore-pattern",
            title: match current {
                Some(pattern) => format!("Edit {}", pattern.pattern).into(),
                None => "Add Pattern".into(),
            },
            description: self.kind.description().into(),
            run_label: if current.is_some() { "Save" } else { "Add" },
            fields,
            build: Rc::new(move |values| {
                let pattern = values.text("pattern").trim();
                if pattern.is_empty() {
                    return Err("Enter the pattern.");
                }
                if !attributes {
                    return Ok(DialogCommand::Insert(pattern_line(
                        pattern,
                        values.switch("keep"),
                    )));
                }
                if pattern.contains(char::is_whitespace) {
                    return Err("A pattern can't have spaces. Use [[:space:]] for one.");
                }
                let attributes = values
                    .text("attributes")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if attributes.is_empty() {
                    return Err("Enter the attributes.");
                }
                Ok(DialogCommand::Insert(format!(
                    "{} {attributes}",
                    pattern_line(pattern, false)
                )))
            }),
        };
        let workspace = self.workspace.clone();
        let guide = self.kind.guide().to_string();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_without_preview(workspace, spec, guide, insert, window, cx)
                })
                .log_err();
        });
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(pattern) = self.gitignore.patterns.get(index).cloned() else {
            return;
        };
        let insert =
            self.edit_handler(cx, move |text, line| with_pattern_edited(text, index, line));
        self.open_pattern_dialog(Some(&pattern), insert, window, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let after = self.selected;
        let insert = self.edit_handler(cx, move |text, line| {
            Some(pattern_addition(text, after, line))
        });
        self.open_pattern_dialog(None, insert, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let text = self.buffer.read(cx).text();
        if let Some(range) = pattern_deletion(&text, index) {
            self.buffer
                .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
        }
    }

    fn deploy_context_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(index);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditPattern.boxed_clone())
                .separator()
                .action("Show in Code", ShowPatternInCode.boxed_clone())
                .separator()
                .action("Delete", DeletePattern.boxed_clone())
        });
        window.focus(&menu.focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
                if this
                    .context_menu
                    .as_ref()
                    .is_some_and(|(menu, _, _)| menu.focus_handle(cx).contains_focused(window, cx))
                {
                    window.focus(&this.focus_handle, cx);
                }
                this.context_menu = None;
                cx.notify();
            });
        self.context_menu = Some((menu, position, subscription));
        cx.notify();
    }

    fn cells(&self, cells: [AnyElement; 3]) -> Div {
        let [pattern, effect, applies] = cells;
        let effect_width = if self.kind == IgnoreFile::GitAttributes {
            ATTRIBUTES_WIDTH
        } else {
            EFFECT_WIDTH
        };
        h_flex()
            .w_full()
            .child(Self::cell(Some(PATTERN_WIDTH), pattern))
            .child(Self::cell(Some(effect_width), effect))
            .child(Self::cell(None, applies))
    }

    fn cell(width: Option<Pixels>, child: AnyElement) -> Div {
        let cell = div().min_w_0().overflow_x_hidden().px_2().child(child);
        match width {
            Some(width) => cell.w(width).flex_none(),
            None => cell.flex_1(),
        }
    }

    fn muted(text: impl Into<SharedString>) -> AnyElement {
        Label::new(text)
            .size(LabelSize::Small)
            .color(Color::Muted)
            .truncate()
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .justify_end()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                Button::new("add-pattern", "Add Pattern")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text(self.kind.add_tooltip()))
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            )
    }

    fn render_group(heading: &str) -> AnyElement {
        div()
            .flex_none()
            .px_2()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(heading.to_string())
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_pattern(
        &self,
        index: usize,
        pattern: &Pattern,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        self.cells([
            Label::new(pattern.pattern.clone())
                .size(LabelSize::Small)
                .color(Color::Accent)
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
            if self.kind == IgnoreFile::GitAttributes {
                Label::new(pattern.attributes.clone())
                    .size(LabelSize::Small)
                    .buffer_font(cx)
                    .truncate()
                    .into_any_element()
            } else if pattern.keeps {
                Label::new("Kept")
                    .size(LabelSize::Small)
                    .color(Color::Success)
                    .into_any_element()
            } else {
                Self::muted(self.kind.ignored_label())
            },
            Self::muted(applies_to(self.kind, &pattern.pattern)),
        ])
        .id(("gitignore-pattern", index))
        .flex_none()
        .py_0p5()
        .when(selected, |row| row.bg(colors.element_selected))
        .when(!selected, |row| {
            row.hover(|style| style.bg(colors.ghost_element_hover))
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.deploy_context_menu(index, event.position, window, cx);
            }),
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            window.focus(&this.focus_handle, cx);
            this.selected = Some(index);
            cx.notify();
            if event.click_count() >= 2 {
                this.edit_selected(window, cx);
            }
        }))
        .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for GitignoreEditor {}

impl Focusable for GitignoreEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for GitignoreEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        self.kind.file_name().into()
    }

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        f(*event)
    }

    fn breadcrumb_location(&self, _cx: &App) -> ToolbarItemLocation {
        ToolbarItemLocation::PrimaryLeft
    }

    fn breadcrumbs(&self, cx: &App) -> Option<(Vec<HighlightedText>, Option<Font>)> {
        visual_editor::file_breadcrumbs(&self.buffer, &self.project, cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_dirty()
    }

    fn has_conflict(&self, cx: &App) -> bool {
        self.buffer.read(cx).has_conflict()
    }

    fn can_save(&self, _cx: &App) -> bool {
        true
    }

    fn save(
        &mut self,
        _options: SaveOptions,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let buffer = self.buffer.clone();
        project.update(cx, |project, cx| project.save_buffer(buffer, cx))
    }
}

impl Render for GitignoreEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let patterns = self.gitignore.patterns.clone();
        let mut rows = Vec::new();
        let mut group = None;
        for (index, pattern) in patterns.iter().enumerate() {
            if pattern.group != group || index == 0 {
                group = pattern.group;
                if let Some(heading) = group.and_then(|group| self.gitignore.groups.get(group)) {
                    rows.push(Self::render_group(heading));
                } else if index > 0 {
                    rows.push(div().flex_none().h_2().into_any_element());
                }
            }
            rows.push(self.render_pattern(index, pattern, cx));
        }
        let empty = patterns.is_empty();
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsGitignoreEditor")
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &menu::Confirm, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &EditPattern, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DeletePattern, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowPatternInCode, window, cx| {
                    this.show_in_code(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            .child(self.render_toolbar(cx))
            .when(!empty, |this| {
                this.child(
                    self.cells([
                        Self::muted("Pattern"),
                        Self::muted(self.kind.effect_title()),
                        Self::muted("Applies to"),
                    ])
                    .py_0p5()
                    .border_b_1()
                    .border_color(colors.border_variant),
                )
            })
            // The scrollbar goes on a wrapper rather than on the list: on the
            // list it would scroll with the rows and count toward their height.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("gitignore-patterns")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when(empty, |list| {
                                list.child(div().p_2().child(Self::muted(
                                    "No patterns yet. Use Add Pattern to add one.",
                                )))
                            }),
                    )
                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
            )
            .children(self.context_menu.as_ref().map(|(menu, position, _)| {
                deferred(
                    anchored()
                        .position(*position)
                        .anchor(Anchor::TopLeft)
                        .child(menu.clone()),
                )
                .with_priority(1)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GITIGNORE: &str =
        "# See https://help.github.com/articles/ignoring-files for more about ignoring files.
#
# Temporary files generated by your text editor or operating system
# belong in git's global ignore instead:
# `$XDG_CONFIG_HOME/git/ignore` or `~/.config/git/ignore`

# Ignore bundler config.
/.bundle

# Ignore all logfiles and tempfiles.
/log/*
/tmp/*
!/log/.keep
!/tmp/.keep

/node_modules/
";

    fn applied(text: &str, (range, new_text): (Range<usize>, String)) -> String {
        let mut text = text.to_string();
        text.replace_range(range, &new_text);
        text
    }

    #[test]
    fn test_parse_gitignore() {
        let gitignore = parse_gitignore(GITIGNORE);
        assert_eq!(
            gitignore.groups,
            vec![
                "Ignore bundler config.",
                "Ignore all logfiles and tempfiles."
            ]
        );
        let patterns = gitignore
            .patterns
            .iter()
            .map(|pattern| (pattern.pattern.as_str(), pattern.keeps, pattern.group))
            .collect::<Vec<_>>();
        assert_eq!(
            patterns,
            vec![
                ("/.bundle", false, Some(0)),
                ("/log/*", false, Some(1)),
                ("/tmp/*", false, Some(1)),
                ("/log/.keep", true, Some(1)),
                ("/tmp/.keep", true, Some(1)),
                ("/node_modules/", false, None),
            ]
        );
        let git = IgnoreFile::Git;
        assert_eq!(
            applies_to(git, "/node_modules/"),
            "Folders, from this folder"
        );
        assert_eq!(applies_to(git, "*.log"), "Anywhere");
        assert_eq!(applies_to(git, "coverage/"), "Folders, anywhere");
        assert_eq!(applies_to(git, "config/master.key"), "From this folder");
        let docker = IgnoreFile::Docker;
        assert_eq!(applies_to(docker, "*.log"), "From the root");
        assert_eq!(applies_to(docker, "**/*.log"), "Anywhere");

        assert_eq!(ignore_file(".gitignore"), Some(IgnoreFile::Git));
        assert_eq!(ignore_file("vendor/.gitignore"), Some(IgnoreFile::Git));
        assert_eq!(ignore_file(".dockerignore"), Some(IgnoreFile::Docker));
        assert_eq!(ignore_file("app/.gitignore.bak"), None);
    }

    #[test]
    fn test_gitattributes() {
        let text =
            "# See https://git-scm.com/docs/gitattributes for more about git attribute files.

# Mark the database schema as having been generated.
db/schema.rb linguist-generated

# Mark any vendored files as having been vendored.
vendor/* linguist-vendored
config/credentials/*.yml.enc diff=rails_credentials
config/credentials.yml.enc diff=rails_credentials
";
        assert_eq!(
            ignore_file(".gitattributes"),
            Some(IgnoreFile::GitAttributes)
        );
        let parsed = parse_patterns(text, IgnoreFile::GitAttributes);
        let patterns = parsed
            .patterns
            .iter()
            .map(|pattern| {
                (
                    pattern.pattern.as_str(),
                    pattern.attributes.as_str(),
                    pattern.group,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            patterns,
            vec![
                ("db/schema.rb", "linguist-generated", Some(0)),
                ("vendor/*", "linguist-vendored", Some(1)),
                (
                    "config/credentials/*.yml.enc",
                    "diff=rails_credentials",
                    Some(1)
                ),
                (
                    "config/credentials.yml.enc",
                    "diff=rails_credentials",
                    Some(1)
                ),
            ]
        );
        let (range, line) =
            with_pattern_edited(text, 0, "db/*schema.rb linguist-generated").expect("it edits");
        let mut edited = text.to_string();
        edited.replace_range(range, &line);
        assert!(edited.contains("generated.\ndb/*schema.rb linguist-generated\n\n"));
    }

    #[test]
    fn test_pattern_edits() {
        assert_eq!(pattern_line("/tmp/.keep", true), "!/tmp/.keep");
        assert_eq!(pattern_line("#notes", false), "\\#notes");

        let edited = applied(
            GITIGNORE,
            with_pattern_edited(GITIGNORE, 0, "/.bundle/").expect("it edits"),
        );
        assert!(edited.contains("# Ignore bundler config.\n/.bundle/\n\n"));

        let added = applied(
            GITIGNORE,
            pattern_addition(GITIGNORE, Some(2), "/storage/*"),
        );
        assert!(added.contains("/tmp/*\n/storage/*\n!/log/.keep"));
        let added = applied(GITIGNORE, pattern_addition(GITIGNORE, None, "*.log"));
        assert!(added.ends_with("/node_modules/\n*.log\n"));
        assert_eq!(applied("a", pattern_addition("a", None, "b")), "a\nb\n");

        let range = pattern_deletion(GITIGNORE, 3).expect("it deletes");
        let deleted = applied(GITIGNORE, (range, String::new()));
        assert!(deleted.contains("/tmp/*\n!/tmp/.keep\n"));
    }
}
