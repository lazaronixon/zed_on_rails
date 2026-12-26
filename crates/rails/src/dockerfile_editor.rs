//! A visual editor of the app's `Dockerfile`: its instructions, by the build
//! stage they're in, each changed, moved or added by changing only its own
//! lines, so the file's comments stay as they are.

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

actions!(
    dockerfile_editor,
    [
        /// Opens the dialog that edits the selected instruction.
        EditInstruction,
        /// Deletes the selected instruction.
        DeleteInstruction,
        /// Moves the selected instruction up.
        MoveInstructionUp,
        /// Moves the selected instruction down.
        MoveInstructionDown,
        /// Shows the code, with the cursor on the selected instruction.
        ShowInstructionInCode,
    ]
);

const DOCKERFILE_GUIDE: &str = "https://docs.docker.com/reference/dockerfile/";
const INSTRUCTION_COLUMN_WIDTH: Pixels = px(140.);
/// The indent of the lines an instruction goes on over.
const CONTINUATION_INDENT: &str = "    ";

/// The instructions of a Dockerfile, with an example of their arguments.
const INSTRUCTIONS: &[(&str, &str, &str)] = &[
    (
        "FROM",
        "docker.io/library/ruby:3.4-slim AS base",
        "Starts a build stage from an image.",
    ),
    (
        "RUN",
        "apt-get update -qq && apt-get install -y curl",
        "Runs a command while building the image.",
    ),
    (
        "COPY",
        "Gemfile Gemfile.lock ./",
        "Copies files into the image.",
    ),
    (
        "ADD",
        "https://example.com/file.tar.gz /tmp/",
        "Copies files, URLs or archives into the image.",
    ),
    (
        "ENV",
        "RAILS_ENV=\"production\"",
        "Sets environment variables.",
    ),
    (
        "ARG",
        "RUBY_VERSION=3.4",
        "Declares a variable the build takes.",
    ),
    (
        "WORKDIR",
        "/rails",
        "Sets the folder the instructions after it run in.",
    ),
    (
        "USER",
        "1000:1000",
        "Sets the user the instructions after it run as.",
    ),
    ("EXPOSE", "80", "Documents the port the app listens on."),
    (
        "ENTRYPOINT",
        "[\"/rails/bin/docker-entrypoint\"]",
        "Sets the command the container runs.",
    ),
    (
        "CMD",
        "[\"./bin/thrust\", \"./bin/rails\", \"server\"]",
        "Sets the default command, or the entrypoint's default arguments.",
    ),
    (
        "LABEL",
        "org.opencontainers.image.source=\"https://github.com/me/app\"",
        "Adds metadata to the image.",
    ),
    (
        "VOLUME",
        "/rails/storage",
        "Declares a folder that holds data outside the image.",
    ),
    (
        "HEALTHCHECK",
        "CMD curl -f http://localhost/up || exit 1",
        "Sets how Docker checks the container is healthy.",
    ),
    (
        "STOPSIGNAL",
        "SIGTERM",
        "Sets the signal that stops the container.",
    ),
    (
        "SHELL",
        "[\"/bin/bash\", \"-c\"]",
        "Sets the shell commands run in.",
    ),
    (
        "ONBUILD",
        "RUN bundle install",
        "Adds an instruction that runs when another image builds from this one.",
    ),
];

static INSTRUCTION_NAMES: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
    INSTRUCTIONS
        .iter()
        .map(|(name, _, _)| name.to_string())
        .collect()
});

fn instruction_info(name: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    INSTRUCTIONS
        .iter()
        .find(|(known, _, _)| known.eq_ignore_ascii_case(name))
}

// The file

#[derive(Clone, Debug, PartialEq, Eq)]
struct Instruction {
    /// As written, such as `RUN`.
    keyword: String,
    /// Its arguments on one line, without the backslashes that continue them.
    arguments: String,
    /// Its lines, newline included.
    lines: Range<usize>,
    /// Where the comment lines right above it start, which go with it when
    /// it moves or is deleted.
    comment_start: usize,
    multiline: bool,
    /// Whether comment lines are among its lines, which an edit would lose.
    inner_comments: bool,
    /// The build stage it's in, counted from 1; 0 before the first `FROM`.
    stage: usize,
}

impl Instruction {
    fn block(&self) -> Range<usize> {
        self.comment_start.min(self.lines.start)..self.lines.end
    }
}

fn parse_dockerfile(text: &str) -> Vec<Instruction> {
    let mut instructions: Vec<Instruction> = Vec::new();
    let mut comment_start = None;
    let mut continuing = false;
    let mut stage = 0;
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim();
        if continuing {
            let Some(instruction) = instructions.last_mut() else {
                continuing = false;
                continue;
            };
            instruction.lines.end = offset;
            if trimmed.starts_with('#') {
                instruction.inner_comments = true;
                continue;
            }
            if trimmed.is_empty() {
                continue;
            }
            let (part, continues) = continued(trimmed);
            if !part.is_empty() {
                instruction.arguments.push(' ');
                instruction.arguments.push_str(part);
            }
            continuing = continues;
            continue;
        }
        if trimmed.is_empty() {
            comment_start = None;
            continue;
        }
        if trimmed.starts_with('#') {
            comment_start.get_or_insert(line_start);
            continue;
        }
        let (keyword, rest) = trimmed
            .split_once(char::is_whitespace)
            .unwrap_or((trimmed, ""));
        if keyword.eq_ignore_ascii_case("FROM") {
            stage += 1;
        }
        let (part, continues) = continued(rest.trim());
        continuing = continues;
        instructions.push(Instruction {
            keyword: keyword.to_string(),
            arguments: part.to_string(),
            lines: line_start..offset,
            comment_start: comment_start.take().unwrap_or(line_start),
            multiline: continues,
            inner_comments: false,
            stage,
        });
    }
    instructions
}

/// `line` without the backslash that continues it, and whether it had one.
fn continued(line: &str) -> (&str, bool) {
    match line.strip_suffix('\\') {
        Some(part) => (part.trim_end(), true),
        None => (line, false),
    }
}

/// The name a stage shows as: its `AS` name, or its image.
fn stage_title(from_arguments: &str, stage: usize) -> String {
    let words = from_arguments.split_whitespace().collect::<Vec<_>>();
    let alias = words
        .iter()
        .position(|word| word.eq_ignore_ascii_case("AS"))
        .and_then(|position| words.get(position + 1));
    match (alias, words.iter().find(|word| !word.starts_with("--"))) {
        (Some(alias), _) => format!("Stage: {alias}"),
        (None, Some(image)) => format!("Stage {stage}: {image}"),
        (None, None) => format!("Stage {stage}"),
    }
}

/// The code of `keyword` with `arguments`, wrapped over lines like the
/// instruction it replaces when that one was: a `RUN` at each `&&`, and
/// others between their `KEY=value` pairs.
fn instruction_code(keyword: &str, arguments: &str, wrap: bool) -> String {
    let arguments = arguments.trim();
    if arguments.is_empty() {
        return format!("{keyword}\n");
    }
    if !wrap {
        return format!("{keyword} {arguments}\n");
    }
    let parts = if keyword.eq_ignore_ascii_case("RUN") {
        let commands = arguments.split(" && ").map(str::trim).collect::<Vec<_>>();
        commands.join(&format!(" && \\\n{CONTINUATION_INDENT}"))
    } else {
        words_outside_quotes(arguments).join(&format!(" \\\n{CONTINUATION_INDENT}"))
    };
    format!("{keyword} {parts}\n")
}

/// The words of `text`, split at the spaces outside quotes.
fn words_outside_quotes(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut quote = None;
    let mut start = None;
    for (index, character) in text.char_indices() {
        match quote {
            Some(close) if character == close => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => {
                quote = Some(character);
                start.get_or_insert(index);
            }
            None if character.is_whitespace() => {
                if let Some(word_start) = start.take() {
                    words.push(&text[word_start..index]);
                }
            }
            None => {
                start.get_or_insert(index);
            }
        }
    }
    if let Some(word_start) = start {
        words.push(&text[word_start..]);
    }
    words
}

/// The lines of `instruction` and the comment right above it, which a
/// deletion takes out, with a blank line after them when one is before
/// them too.
fn deletion_range(text: &str, instruction: &Instruction) -> Range<usize> {
    let block = instruction.block();
    let mut end = block.end;
    let blank_before = block.start == 0
        || text
            .get(..block.start)
            .is_some_and(|before| before.ends_with("\n\n"));
    if blank_before && let Some(rest) = text.get(end..) {
        let next_line_end = rest.find('\n').map_or(rest.len(), |index| index + 1);
        if rest
            .get(..next_line_end)
            .is_some_and(|line| line.trim().is_empty())
        {
            end += next_line_end;
        }
    }
    block.start..end
}

/// The edit that swaps the instruction at `index` with the one after it,
/// keeping what's between them where it is.
fn swap_edit(
    text: &str,
    instructions: &[Instruction],
    index: usize,
) -> Option<(Range<usize>, String)> {
    let first = instructions.get(index)?.block();
    let second = instructions.get(index + 1)?.block();
    let between = text.get(first.end..second.start)?;
    let mut second_code = text.get(second.clone())?.to_string();
    if !second_code.ends_with('\n') {
        second_code.push('\n');
    }
    let first_code = text.get(first.clone())?;
    let first_code = if second.end == text.len() && !text.ends_with('\n') {
        first_code.trim_end_matches('\n')
    } else {
        first_code
    };
    Some((
        first.start..second.end,
        format!("{second_code}{between}{first_code}"),
    ))
}

/// The edit that adds `code` after the instruction at `after`, or at the
/// end of the file.
fn addition_edit(
    text: &str,
    instructions: &[Instruction],
    after: Option<usize>,
    code: &str,
) -> (Range<usize>, String) {
    let at = after
        .and_then(|index| instructions.get(index))
        .map_or(text.len(), |instruction| instruction.lines.end);
    let newline = if at > 0 && text.as_bytes().get(at - 1) != Some(&b'\n') {
        "\n"
    } else {
        ""
    };
    (at..at, format!("{newline}{code}"))
}

// Opening the editor

pub(crate) struct DockerfileVisualEditor;

impl VisualEditorProvider for DockerfileVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_dockerfile_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| DockerfileEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<DockerfileEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

/// Whether `path` is a Rails app's `Dockerfile`.
pub(crate) fn is_dockerfile_path(path: &str) -> bool {
    path == "Dockerfile" || path.ends_with("/Dockerfile")
}

// The view

pub(crate) struct DockerfileEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    instructions: Vec<Instruction>,
    selected: Option<usize>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl DockerfileEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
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
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            instructions: Vec::new(),
            selected: None,
            context_menu: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.instructions = parse_dockerfile(&self.buffer.read(cx).text());
        if self
            .selected
            .is_some_and(|selected| selected >= self.instructions.len())
        {
            self.selected = None;
        }
        cx.notify();
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.selected = index;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        if self.instructions.is_empty() {
            return;
        }
        let last = self.instructions.len() - 1;
        self.selected = Some(match self.selected {
            Some(current) => current.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        });
        cx.notify();
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    /// A handler that applies the edit `edit` makes of the text with what its
    /// dialog built, unless the file changed while the dialog was open.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        edit: impl Fn(&str, &str) -> Option<(Range<usize>, String)> + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                let buffer = this.buffer.read(cx);
                if buffer.version() != version {
                    this.show_error(
                        "The Dockerfile changed while the dialog was open. Try again.",
                        cx,
                    );
                    return;
                }
                let text = buffer.text();
                if let Some(edit) = edit(&text, &built) {
                    this.buffer
                        .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
                }
            })
            .log_err();
        })
    }

    fn open_dialog(
        &self,
        spec: OptionsSpec,
        insert: InsertHandler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_without_preview(
                        workspace,
                        spec,
                        DOCKERFILE_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(instruction) = self.instructions.get(index).cloned() else {
            return;
        };
        if instruction.inner_comments {
            self.show_error(
                format!(
                    "This {} has comments between its lines. Change it in the code.",
                    instruction.keyword
                ),
                cx,
            );
            return;
        }
        let info = instruction_info(&instruction.keyword);
        let description =
            if instruction.keyword.eq_ignore_ascii_case("RUN") && instruction.multiline {
                "Commands joined by && go on lines of their own when saved."
            } else {
                info.map_or("What it's given.", |(_, _, description)| description)
            };
        let spec = OptionsSpec {
            id: "rails-dockerfile-instruction",
            title: format!("Edit {}", instruction.keyword).into(),
            description: info
                .map_or(
                    "An instruction of the Dockerfile.",
                    |(_, _, description)| description,
                )
                .into(),
            run_label: "Save",
            fields: vec![
                OptionField::text(
                    "arguments",
                    "Arguments",
                    description,
                    info.map_or("", |(_, example, _)| example),
                )
                .initial(instruction.arguments.clone()),
            ],
            build: Rc::new(|values| {
                Ok(DialogCommand::Insert(values.text("arguments").to_string()))
            }),
        };
        let insert = self.edit_handler(cx, move |text, arguments| {
            let instruction = parse_dockerfile(text).into_iter().nth(index)?;
            let code = instruction_code(&instruction.keyword, arguments, instruction.multiline);
            (text.get(instruction.lines.clone())? != code)
                .then(|| (instruction.lines.clone(), code))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn add_instruction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spec = OptionsSpec {
            id: "rails-dockerfile-add",
            title: "Add Instruction".into(),
            description: "Goes after the selected instruction, or at the end.".into(),
            run_label: "Add",
            fields: vec![
                OptionField::choice(
                    "instruction",
                    "Instruction",
                    "What it does.",
                    INSTRUCTION_NAMES.clone(),
                )
                .initial("RUN"),
                OptionField::text("arguments", "Arguments", "What it's given.", "")
                    .placeholder_from("instruction", |name| {
                        instruction_info(name)
                            .map(|(_, example, _)| example.to_string())
                            .unwrap_or_default()
                    }),
            ],
            build: Rc::new(|values| {
                if values.text("arguments").is_empty() {
                    return Err("Enter the arguments.");
                }
                Ok(DialogCommand::Insert(instruction_code(
                    values.choice("instruction"),
                    values.text("arguments"),
                    false,
                )))
            }),
        };
        let after = self.selected;
        let insert = self.edit_handler(cx, move |text, code| {
            let instructions = parse_dockerfile(text);
            Some(addition_edit(text, &instructions, after, code))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn move_selected(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(target) = index.checked_add_signed(offset) else {
            return;
        };
        if target >= self.instructions.len() {
            return;
        }
        let text = self.buffer.read(cx).text();
        let Some(edit) = swap_edit(&text, &self.instructions, index.min(target)) else {
            return;
        };
        self.selected = Some(target);
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(instruction) = self
            .selected
            .and_then(|selected| self.instructions.get(selected))
        else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let range = deletion_range(&text, instruction);
        self.selected = None;
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let instruction = self.instructions.get(self.selected?)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(instruction.lines.start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn deploy_context_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(index), cx);
        let can_move_up = index > 0;
        let can_move_down = index + 1 < self.instructions.len();
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditInstruction.boxed_clone())
                .separator()
                .action_disabled_when(!can_move_up, "Move Up", MoveInstructionUp.boxed_clone())
                .action_disabled_when(
                    !can_move_down,
                    "Move Down",
                    MoveInstructionDown.boxed_clone(),
                )
                .separator()
                .action("Show in Code", ShowInstructionInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteInstruction.boxed_clone())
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

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .justify_end()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                Button::new("add-instruction", "Add Instruction")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text(
                        "Adds an instruction after the selected one, or at the end.",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.add_instruction(window, cx))),
            )
    }

    fn columns(keyword: AnyElement, arguments: AnyElement) -> Div {
        h_flex()
            .w_full()
            .child(
                div()
                    .w(INSTRUCTION_COLUMN_WIDTH)
                    .flex_none()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(keyword),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_hidden()
                    .px_2()
                    .child(arguments),
            )
    }

    fn render_header(&self) -> AnyElement {
        let heading = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        Self::columns(heading("Instruction"), heading("Arguments"))
            .py_0p5()
            .into_any_element()
    }

    fn render_stage(&self, title: String) -> AnyElement {
        h_flex()
            .flex_none()
            .px_2()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(title)
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_instruction(
        &self,
        index: usize,
        instruction: &Instruction,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let description =
            instruction_info(&instruction.keyword).map(|(_, _, description)| *description);
        Self::columns(
            Label::new(instruction.keyword.clone())
                .size(LabelSize::Small)
                .color(Color::Accent)
                .buffer_font(cx)
                .into_any_element(),
            Label::new(instruction.arguments.clone())
                .size(LabelSize::Small)
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
        )
        .id(("dockerfile-instruction", index))
        .flex_none()
        .py_0p5()
        .when_some(description, |row, description| {
            row.tooltip(Tooltip::text(description))
        })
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
            this.select(Some(index), cx);
            if event.click_count() >= 2 {
                this.edit_selected(window, cx);
            }
        }))
        .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for DockerfileEditor {}

impl Focusable for DockerfileEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for DockerfileEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        "Dockerfile".into()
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

impl Render for DockerfileEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let instructions = self.instructions.clone();
        let mut rows = Vec::new();
        let mut stage = None;
        for (index, instruction) in instructions.iter().enumerate() {
            if stage != Some(instruction.stage) {
                stage = Some(instruction.stage);
                let title = if instruction.stage == 0 {
                    "Before the first stage".to_string()
                } else {
                    stage_title(&instruction.arguments, instruction.stage)
                };
                rows.push(self.render_stage(title));
            }
            rows.push(self.render_instruction(index, instruction, cx));
        }
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsDockerfileEditor")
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
                cx.listener(|this, _: &EditInstruction, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DeleteInstruction, _, cx| this.delete_selected(cx)))
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            .on_action(cx.listener(|this, _: &MoveInstructionUp, _, cx| this.move_selected(-1, cx)))
            .on_action(
                cx.listener(|this, _: &MoveInstructionDown, _, cx| this.move_selected(1, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowInstructionInCode, window, cx| {
                this.show_in_code(window, cx)
            }))
            .child(self.render_toolbar(cx))
            .when(!instructions.is_empty(), |this| {
                this.child(
                    div()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(self.render_header()),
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
                            .id("dockerfile-instructions")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when(instructions.is_empty(), |list| {
                                list.child(
                                    div().p_2().child(
                                        Label::new(
                                            "No instructions yet. Use Add Instruction to add one.",
                                        )
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                    ),
                                )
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

    const DOCKERFILE: &str = r#"# syntax=docker/dockerfile:1

# Make sure RUBY_VERSION matches the Ruby version in .ruby-version
ARG RUBY_VERSION=3.4
FROM docker.io/library/ruby:$RUBY_VERSION-slim AS base

WORKDIR /rails

# Install base packages
RUN apt-get update -qq && \
    apt-get install -y curl && \
    rm -rf /var/lib/apt/lists

ENV RAILS_ENV="production" \
    BUNDLE_PATH="/usr/local/bundle"

FROM base AS build

RUN bundle install && \
    # -j 1 disables parallel compilation
    bundle exec bootsnap precompile -j 1 --gemfile

EXPOSE 80
CMD ["./bin/thrust", "./bin/rails", "server"]
"#;

    fn applied(text: &str, (range, new_text): (Range<usize>, String)) -> String {
        let mut text = text.to_string();
        text.replace_range(range, &new_text);
        text
    }

    #[test]
    fn test_parse_dockerfile() {
        let instructions = parse_dockerfile(DOCKERFILE);
        let summary = instructions
            .iter()
            .map(|instruction| {
                (
                    instruction.keyword.as_str(),
                    instruction.stage,
                    instruction.multiline,
                    instruction.inner_comments,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            vec![
                ("ARG", 0, false, false),
                ("FROM", 1, false, false),
                ("WORKDIR", 1, false, false),
                ("RUN", 1, true, false),
                ("ENV", 1, true, false),
                ("FROM", 2, false, false),
                ("RUN", 2, true, true),
                ("EXPOSE", 2, false, false),
                ("CMD", 2, false, false),
            ]
        );
        assert_eq!(
            instructions[3].arguments,
            "apt-get update -qq && apt-get install -y curl && rm -rf /var/lib/apt/lists"
        );
        assert_eq!(
            instructions[4].arguments,
            "RAILS_ENV=\"production\" BUNDLE_PATH=\"/usr/local/bundle\""
        );
        assert_eq!(stage_title(&instructions[1].arguments, 1), "Stage: base");
    }

    #[test]
    fn test_instruction_code() {
        assert_eq!(
            instruction_code("RUN", "a && b", true),
            "RUN a && \\\n    b\n"
        );
        assert_eq!(
            instruction_code("ENV", "A=\"1 2\" B=3", true),
            "ENV A=\"1 2\" \\\n    B=3\n"
        );
        assert_eq!(instruction_code("EXPOSE", "3000", false), "EXPOSE 3000\n");
    }

    #[test]
    fn test_editing_a_wrapped_run() {
        let instructions = parse_dockerfile(DOCKERFILE);
        let run = &instructions[3];
        let code = instruction_code("RUN", "apt-get update -qq && apt-get install -y git", true);
        let edited = applied(DOCKERFILE, (run.lines.clone(), code));
        assert!(edited.contains(
            "# Install base packages\nRUN apt-get update -qq && \\\n    apt-get install -y git\n\nENV"
        ));
    }

    #[test]
    fn test_moving_and_adding() {
        let instructions = parse_dockerfile(DOCKERFILE);
        let edited = applied(
            DOCKERFILE,
            swap_edit(DOCKERFILE, &instructions, 7).expect("they swap"),
        );
        assert!(
            edited.ends_with("CMD [\"./bin/thrust\", \"./bin/rails\", \"server\"]\nEXPOSE 80\n")
        );
        let edited = applied(
            DOCKERFILE,
            addition_edit(DOCKERFILE, &instructions, Some(2), "USER 1000:1000\n"),
        );
        assert!(edited.contains("WORKDIR /rails\nUSER 1000:1000\n"));
        let edited = applied(
            DOCKERFILE,
            addition_edit(DOCKERFILE, &instructions, None, "USER app\n"),
        );
        assert!(edited.ends_with("\"server\"]\nUSER app\n"));
    }

    #[test]
    fn test_deleting_takes_the_comment() {
        let instructions = parse_dockerfile(DOCKERFILE);
        let edited = applied(
            DOCKERFILE,
            (deletion_range(DOCKERFILE, &instructions[3]), String::new()),
        );
        assert!(!edited.contains("base packages"));
        assert!(edited.contains("WORKDIR /rails\n\nENV"));
    }
}
