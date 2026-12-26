//! A visual editor of `config/puma.rb`: the server's settings, one row per
//! statement, such as `threads` or `port`, with what it's given and the
//! condition it's set under. A statement is changed in a dialog that changes
//! only its own code, so the file's comments stay as they are.

use std::{ops::Range, rc::Rc};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, MouseButton, MouseDownEvent, Pixels, Render, ScrollHandle,
    Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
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

use crate::config_editor::{continues_line, open_brackets, strip_comment};
use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};
use crate::project_facts::Source;

actions!(
    puma_editor,
    [
        /// Opens the dialog that edits the selected setting.
        EditPumaSetting,
        /// Deletes the selected setting.
        DeletePumaSetting,
        /// Shows the code, with the cursor on the selected setting.
        ShowPumaSettingInCode,
    ]
);

const PUMA_GUIDE: &str = "https://puma.io/puma/Puma/DSL.html";
/// Setting, Value and Condition.
const COLUMN_COUNT: usize = 3;
/// The widths of the columns before Condition, which takes the rest of the row.
const COLUMN_WIDTHS: [Pixels; COLUMN_COUNT - 1] = [px(220.), px(320.)];

/// A setting of Puma's configuration, with an example of what it takes.
struct Directive {
    name: &'static str,
    example: &'static str,
    description: &'static str,
}

const fn directive(
    name: &'static str,
    example: &'static str,
    description: &'static str,
) -> Directive {
    Directive {
        name,
        example,
        description,
    }
}

const DIRECTIVES: &[Directive] = &[
    directive(
        "threads",
        "3, 3",
        "The fewest and most threads each process serves requests on.",
    ),
    directive(
        "workers",
        "ENV.fetch(\"WEB_CONCURRENCY\", 2)",
        "How many processes serve requests, each with its threads.",
    ),
    directive(
        "port",
        "ENV.fetch(\"PORT\", 3000)",
        "The port it listens on.",
    ),
    directive(
        "bind",
        "\"tcp://0.0.0.0:3000\"",
        "An address it listens on, such as a Unix socket.",
    ),
    directive(
        "environment",
        "ENV.fetch(\"RAILS_ENV\", \"development\")",
        "The environment the app runs in.",
    ),
    directive(
        "pidfile",
        "ENV[\"PIDFILE\"]",
        "Where it writes its process ID.",
    ),
    directive(
        "plugin",
        ":tmp_restart",
        "A plugin it loads, such as :tmp_restart or :solid_queue.",
    ),
    directive(
        "preload_app!",
        "",
        "Loads the app before the workers start, so they share its memory.",
    ),
    directive(
        "worker_timeout",
        "60",
        "How long, in seconds, a worker can go silent before it's restarted.",
    ),
    directive(
        "worker_boot_timeout",
        "60",
        "How long, in seconds, a worker has to start.",
    ),
    directive(
        "worker_shutdown_timeout",
        "30",
        "How long, in seconds, a worker has to finish its requests when it stops.",
    ),
    directive(
        "persistent_timeout",
        "20",
        "How long, in seconds, it keeps an idle connection open.",
    ),
    directive(
        "first_data_timeout",
        "30",
        "How long, in seconds, it waits for a request's first data.",
    ),
    directive(
        "max_fast_inline",
        "10",
        "How many requests in a row it serves on a connection before others.",
    ),
    directive(
        "queue_requests",
        "false",
        "Whether it reads a whole request before handing it to a thread.",
    ),
    directive(
        "stdout_redirect",
        "\"log/puma.out\", \"log/puma.err\", true",
        "The files it writes its output and errors to, and whether it appends.",
    ),
    directive(
        "state_path",
        "\"tmp/pids/puma.state\"",
        "Where it writes its state, which pumactl reads.",
    ),
    directive(
        "activate_control_app",
        "\"unix://tmp/pumactl.sock\"",
        "Serves the control app, which pumactl talks to, at an address.",
    ),
    directive(
        "fork_worker",
        "",
        "Forks the workers from the first one rather than the main process.",
    ),
    directive(
        "silence_single_worker_warning",
        "",
        "Leaves out the warning about running a single worker.",
    ),
    directive("log_requests", "true", "Whether it logs each request."),
    directive("quiet", "", "Leaves out the log of each request."),
];

static DIRECTIVE_NAMES: std::sync::LazyLock<Vec<&'static str>> =
    std::sync::LazyLock::new(|| DIRECTIVES.iter().map(|directive| directive.name).collect());

fn known_directive(name: &str) -> Option<&'static Directive> {
    DIRECTIVES
        .iter()
        .find(|directive| directive.name == name.trim())
}

// The file

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatementKind {
    /// A call such as `port 3000`.
    Call,
    /// A variable the calls use, such as `threads_count = 3`.
    Assignment,
}

/// A statement at the top level of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Statement {
    kind: StatementKind,
    /// The method it calls, or the variable it sets.
    name: String,
    /// What follows the name: the call's arguments, or the assigned value.
    value: String,
    /// The `if` or `unless` after it, as written, such as `if ENV["PIDFILE"]`.
    condition: Option<String>,
    /// Its code, from its name to the end of its condition, without a
    /// comment after it.
    code: Range<usize>,
    /// Its lines, newline included.
    lines: Range<usize>,
    /// Where the comment lines right above it start, which go with it when
    /// it's deleted.
    comment_start: usize,
    /// Whether it goes on over several lines, which the editor shows but
    /// doesn't change.
    multiline: bool,
}

fn parse_puma(text: &str) -> Vec<Statement> {
    let mut statements = Vec::new();
    let mut comment_start = None;
    let mut depth: isize = 0;
    let mut continuing = false;
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        if depth > 0 || continuing {
            let code = strip_comment(trimmed);
            depth += open_brackets(code);
            continuing = continues_line(code);
            if let Some(statement) = statements.last_mut() {
                let statement: &mut Statement = statement;
                statement.lines.end = offset;
                statement.multiline = true;
            }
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
        let code = strip_comment(trimmed).trim_end();
        let code_start = line_start + (line.len() - trimmed.len());
        depth = open_brackets(code).max(0);
        continuing = continues_line(code);
        if let Some(statement) = parse_statement(code, code_start) {
            statements.push(Statement {
                lines: line_start..offset,
                comment_start: comment_start.take().unwrap_or(line_start),
                multiline: depth > 0 || continuing,
                ..statement
            });
        } else {
            comment_start = None;
        }
    }
    statements
}

/// The statement `code`, at `start`, without its lines.
fn parse_statement(code: &str, start: usize) -> Option<Statement> {
    let name_end = code
        .find(|character: char| !(character.is_alphanumeric() || character == '_'))
        .unwrap_or(code.len());
    let mut name_end = name_end;
    if code[name_end..].starts_with(['!', '?']) {
        name_end += 1;
    }
    let name = &code[..name_end];
    if name.is_empty() || !name.starts_with(|character: char| character.is_ascii_lowercase()) {
        return None;
    }
    let rest = &code[name_end..];
    let (kind, value_part) = match rest.trim_start().strip_prefix('=') {
        Some(after) if !after.starts_with(['=', '~']) => (StatementKind::Assignment, after),
        _ if rest.is_empty() || rest.starts_with([' ', '(']) => (StatementKind::Call, rest),
        _ => return None,
    };
    let (value, condition) = match modifier_start(value_part) {
        Some(index) => (&value_part[..index], Some(value_part[index..].trim())),
        None => (value_part, None),
    };
    let value = value.trim();
    // A block keyword such as `if` or `end` isn't a setting.
    if matches!(
        name,
        "if" | "unless" | "else" | "elsif" | "end" | "require" | "require_relative"
    ) {
        return None;
    }
    Some(Statement {
        kind,
        name: name.to_string(),
        value: value.to_string(),
        condition: condition.map(str::to_string),
        code: start..start + code.len(),
        lines: 0..0,
        comment_start: 0,
        multiline: false,
    })
}

/// Where the ` if ` or ` unless ` modifier of `code` starts, outside its
/// strings and brackets.
fn modifier_start(code: &str) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0;
    for (index, character) in code.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(close) if character == close => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                ' ' if depth == 0
                    && (code[index..].starts_with(" if ")
                        || code[index..].starts_with(" unless ")) =>
                {
                    return Some(index);
                }
                _ => {}
            },
        }
    }
    None
}

/// The code of a statement.
fn statement_code(kind: StatementKind, name: &str, value: &str, condition: &str) -> String {
    let mut code = match kind {
        StatementKind::Assignment => format!("{name} = {value}"),
        StatementKind::Call if value.is_empty() => name.to_string(),
        StatementKind::Call => format!("{name} {value}"),
    };
    if !condition.is_empty() {
        let condition = if condition.starts_with("if ") || condition.starts_with("unless ") {
            condition.to_string()
        } else {
            format!("if {condition}")
        };
        code.push(' ');
        code.push_str(&condition);
    }
    code
}

/// The lines of `statement` and the comment right above it, which a
/// deletion takes out.
fn deletion_range(text: &str, statement: &Statement) -> Range<usize> {
    let start = statement.comment_start.min(statement.lines.start);
    let mut end = statement.lines.end;
    let blank_before = start == 0
        || text
            .get(..start)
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
    start..end
}

/// The edit that adds `code` as a statement at the end of `text`, after a
/// blank line.
fn addition_edit(text: &str, code: &str) -> (Range<usize>, String) {
    let mut prefix = String::new();
    if !text.is_empty() && !text.ends_with('\n') {
        prefix.push('\n');
    }
    if !text.trim().is_empty() {
        prefix.push('\n');
    }
    (text.len()..text.len(), format!("{prefix}{code}\n"))
}

// Opening the editor

pub(crate) struct PumaVisualEditor;

impl VisualEditorProvider for PumaVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_puma_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| PumaEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual.downcast::<PumaEditor>()?.read(cx).selected_point(cx)
    }
}

pub(crate) fn is_puma_path(path: &str) -> bool {
    path == "config/puma.rb" || path.ends_with("/config/puma.rb")
}

// The view

pub(crate) struct PumaEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    statements: Vec<Statement>,
    /// The selected statement's index.
    selected: Option<usize>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl PumaEditor {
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
            statements: Vec::new(),
            selected: None,
            context_menu: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.statements = parse_puma(&self.buffer.read(cx).text());
        if self
            .selected
            .is_some_and(|selected| selected >= self.statements.len())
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
        if self.statements.is_empty() {
            return;
        }
        let last = self.statements.len() - 1;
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
                    this.show_error("puma.rb changed while the dialog was open. Try again.", cx);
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
                        PUMA_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(statement) = self
            .selected
            .and_then(|selected| self.statements.get(selected))
            .cloned()
        else {
            return;
        };
        if statement.multiline {
            self.show_error(
                format!(
                    "{} goes on over several lines. Change it in the code.",
                    statement.name
                ),
                cx,
            );
            return;
        }
        let (title, description, placeholder) = match statement.kind {
            StatementKind::Assignment => (
                "Value",
                "The Ruby it's set to.",
                "ENV.fetch(\"RAILS_MAX_THREADS\", 3)",
            ),
            StatementKind::Call => (
                "Value",
                known_directive(&statement.name).map_or("What it's given, as Ruby.", |directive| {
                    directive.description
                }),
                known_directive(&statement.name).map_or("", |directive| directive.example),
            ),
        };
        let spec = OptionsSpec {
            id: "rails-puma-setting",
            title: format!("Edit {}", statement.name).into(),
            description: "Values are Ruby, such as ENV.fetch(\"PORT\", 3000).".into(),
            run_label: "Save",
            fields: vec![
                OptionField::text("value", title, description, placeholder)
                    .initial(statement.value.clone()),
                OptionField::text(
                    "condition",
                    "Only if",
                    "Sets it only when this is true, such as ENV[\"PIDFILE\"]. Always when empty.",
                    "ENV[\"PIDFILE\"]",
                )
                .initial(
                    statement
                        .condition
                        .as_deref()
                        .map(|condition| condition.strip_prefix("if ").unwrap_or(condition))
                        .unwrap_or_default()
                        .to_string(),
                ),
            ],
            build: Rc::new(move |values| {
                Ok(DialogCommand::Insert(format!(
                    "{}\n{}",
                    values.text("value"),
                    values.text("condition")
                )))
            }),
        };
        let index = self.selected;
        let insert = self.edit_handler(cx, move |text, built| {
            let (value, condition) = built.split_once('\n').unwrap_or((built, ""));
            let statement = parse_puma(text).into_iter().nth(index?)?;
            let code = statement_code(statement.kind, &statement.name, value, condition);
            (text.get(statement.code.clone())? != code).then(|| (statement.code.clone(), code))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn add_setting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spec = OptionsSpec {
            id: "rails-puma-add-setting",
            title: "Add Setting".into(),
            description: "A setting of the server, such as workers.".into(),
            run_label: "Add",
            fields: vec![
                OptionField::text(
                    "name",
                    "Setting",
                    "What it sets, such as workers or preload_app!.",
                    "workers",
                )
                .suggest(Source::Fixed(&DIRECTIVE_NAMES), false),
                OptionField::text("value", "Value", "What it's given, as Ruby.", "")
                    .placeholder_from("name", |name| {
                        known_directive(name)
                            .map(|directive| directive.example.to_string())
                            .unwrap_or_default()
                    }),
                OptionField::text(
                    "condition",
                    "Only if",
                    "Sets it only when this is true, such as ENV[\"PIDFILE\"]. Always when empty.",
                    "ENV[\"PIDFILE\"]",
                ),
            ],
            build: Rc::new(|values| {
                let name = values.text("name");
                let is_name = !name.is_empty()
                    && name
                        .trim_end_matches(['!', '?'])
                        .chars()
                        .all(|character| character.is_alphanumeric() || character == '_')
                    && name.starts_with(|character: char| character.is_ascii_lowercase());
                if !is_name {
                    return Err("Name the setting with lowercase letters, digits and underscores.");
                }
                Ok(DialogCommand::Insert(statement_code(
                    StatementKind::Call,
                    name,
                    values.text("value"),
                    values.text("condition"),
                )))
            }),
        };
        let insert = self.edit_handler(cx, |text, code| Some(addition_edit(text, code)));
        self.open_dialog(spec, insert, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(statement) = self
            .selected
            .and_then(|selected| self.statements.get(selected))
        else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let range = deletion_range(&text, statement);
        self.selected = None;
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let statement = self.statements.get(self.selected?)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(statement.code.start.min(snapshot.len())))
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
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditPumaSetting.boxed_clone())
                .separator()
                .action("Show in Code", ShowPumaSettingInCode.boxed_clone())
                .separator()
                .action("Delete", DeletePumaSetting.boxed_clone())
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
                Button::new("add-puma-setting", "Add Setting")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text("Adds a setting, such as workers."))
                    .on_click(cx.listener(|this, _, window, cx| this.add_setting(window, cx))),
            )
    }

    fn columns(cells: [AnyElement; COLUMN_COUNT]) -> Div {
        h_flex()
            .w_full()
            .children(cells.into_iter().enumerate().map(|(column, cell)| {
                let wrapper = div().min_w_0().overflow_x_hidden().px_2().child(cell);
                match COLUMN_WIDTHS.get(column) {
                    Some(width) => wrapper.w(*width).flex_none(),
                    None => wrapper.flex_1(),
                }
            }))
    }

    fn render_header(&self) -> AnyElement {
        let heading = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        Self::columns([heading("Setting"), heading("Value"), heading("Only if")])
            .py_0p5()
            .into_any_element()
    }

    fn render_statement(
        &self,
        index: usize,
        statement: &Statement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let label = |text: String, color: Color, cx: &App| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(color)
                .buffer_font(cx)
                .truncate()
                .into_any_element()
        };
        let name = match statement.kind {
            StatementKind::Assignment => format!("{} =", statement.name),
            StatementKind::Call => statement.name.clone(),
        };
        let value = if statement.multiline {
            format!("{} …", statement.value)
        } else {
            statement.value.clone()
        };
        let condition = statement.condition.clone().unwrap_or_default();
        let name_color = match statement.kind {
            StatementKind::Assignment => Color::Muted,
            StatementKind::Call => Color::Accent,
        };
        let description = known_directive(&statement.name).map(|directive| directive.description);
        Self::columns([
            label(name, name_color, cx),
            label(value, Color::Default, cx),
            label(condition, Color::Muted, cx),
        ])
        .id(("puma-statement", index))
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

impl EventEmitter<ItemEvent> for PumaEditor {}

impl Focusable for PumaEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for PumaEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        "puma.rb".into()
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

impl Render for PumaEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let statements = self.statements.clone();
        let rows = statements
            .iter()
            .enumerate()
            .map(|(index, statement)| self.render_statement(index, statement, cx))
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsPumaEditor")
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
                cx.listener(|this, _: &EditPumaSetting, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DeletePumaSetting, _, cx| this.delete_selected(cx)))
            .on_action(cx.listener(|this, _: &ShowPumaSettingInCode, window, cx| {
                this.show_in_code(window, cx)
            }))
            .child(self.render_toolbar(cx))
            .when(!statements.is_empty(), |this| {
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
                            .id("puma-statements")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when(statements.is_empty(), |list| {
                                list.child(
                                    div().p_2().child(
                                        Label::new("No settings yet. Use Add Setting to add one.")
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

    const RAILS_PUMA: &str = r#"# Puma starts a configurable number of processes.
#
threads_count = ENV.fetch("RAILS_MAX_THREADS", 3)
threads threads_count, threads_count

# Specifies the `port` that Puma will listen on to receive requests; default is 3000.
port ENV.fetch("PORT", 3000)

# Allow puma to be restarted by `bin/rails restart` command.
plugin :tmp_restart

# Run the Solid Queue supervisor inside of Puma for single-server deployments.
plugin :solid_queue if ENV["SOLID_QUEUE_IN_PUMA"]

# Specify the PID file. Defaults to tmp/pids/server.pid in development.
# In other environments, only set the PID file if requested.
pidfile ENV["PIDFILE"] if ENV["PIDFILE"]
"#;

    #[test]
    fn test_parse_puma() {
        let statements = parse_puma(RAILS_PUMA);
        let summary = statements
            .iter()
            .map(|statement| {
                (
                    statement.kind,
                    statement.name.as_str(),
                    statement.value.as_str(),
                    statement.condition.as_deref(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            vec![
                (
                    StatementKind::Assignment,
                    "threads_count",
                    "ENV.fetch(\"RAILS_MAX_THREADS\", 3)",
                    None
                ),
                (
                    StatementKind::Call,
                    "threads",
                    "threads_count, threads_count",
                    None
                ),
                (
                    StatementKind::Call,
                    "port",
                    "ENV.fetch(\"PORT\", 3000)",
                    None
                ),
                (StatementKind::Call, "plugin", ":tmp_restart", None),
                (
                    StatementKind::Call,
                    "plugin",
                    ":solid_queue",
                    Some("if ENV[\"SOLID_QUEUE_IN_PUMA\"]")
                ),
                (
                    StatementKind::Call,
                    "pidfile",
                    "ENV[\"PIDFILE\"]",
                    Some("if ENV[\"PIDFILE\"]")
                ),
            ]
        );
        assert!(statements.iter().all(|statement| !statement.multiline));
    }

    #[test]
    fn test_multiline_statements() {
        let text = "before_fork do\n  puts 1\nend\nworkers 2\nbind \"a\",\n  \"b\"\n";
        let statements = parse_puma(text);
        let names = statements
            .iter()
            .map(|statement| (statement.name.as_str(), statement.multiline))
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![("before_fork", true), ("workers", false), ("bind", true)]
        );
    }

    #[test]
    fn test_statement_code() {
        assert_eq!(
            statement_code(StatementKind::Call, "workers", "2", ""),
            "workers 2"
        );
        assert_eq!(
            statement_code(StatementKind::Call, "preload_app!", "", ""),
            "preload_app!"
        );
        assert_eq!(
            statement_code(StatementKind::Call, "pidfile", "\"x\"", "ENV[\"PIDFILE\"]"),
            "pidfile \"x\" if ENV[\"PIDFILE\"]"
        );
        assert_eq!(
            statement_code(StatementKind::Assignment, "count", "3", "unless ENV[\"X\"]"),
            "count = 3 unless ENV[\"X\"]"
        );
    }

    #[test]
    fn test_deletion_takes_the_comment() {
        let statements = parse_puma(RAILS_PUMA);
        let port = statements
            .iter()
            .find(|statement| statement.name == "port")
            .expect("port is set");
        let mut text = RAILS_PUMA.to_string();
        text.replace_range(deletion_range(RAILS_PUMA, port), "");
        assert!(!text.contains("port"));
        assert!(text.contains("threads threads_count, threads_count\n\n# Allow puma"));
    }
}
