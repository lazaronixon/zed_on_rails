//! Visual editors of a repository's GitHub files: its Actions workflows in
//! `.github/workflows`, as their jobs and the steps of each, and
//! `.github/dependabot.yml`, as the updates Dependabot keeps. Dialogs change
//! only the lines they must, so the files' comments stay as they are.

use std::{cmp::Reverse, ops::Range, rc::Rc};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use serde_json::{Map, Value};
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::database_editor::{
    YamlEntry, deletion_range, display_value, entry_header_end, parse_yaml, yaml_scalar,
};
use crate::options_dialog::{
    self, DialogCommand, InsertHandler, OptionField, OptionValues, OptionsSpec,
};
use crate::yaml_file_editor::minimal_edit;

actions!(
    github_editor,
    [
        /// Opens the dialog that edits the selected row.
        EditRow,
        /// Deletes the selected row.
        DeleteRow,
        /// Shows the code, with the cursor on the selected row.
        ShowRowInCode,
    ]
);

const WORKFLOW_GUIDE: &str =
    "https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax";
const DEPENDABOT_GUIDE: &str = "https://docs.github.com/en/code-security/dependabot/working-with-dependabot/dependabot-options-reference";

/// The choices of what a step runs.
const COMMAND: &str = "Command";
const ACTION: &str = "Action";
const STEP_KINDS: &[&str] = &[COMMAND, ACTION];

const ECOSYSTEMS: &[&str] = &[
    "bundler",
    "npm",
    "github-actions",
    "docker",
    "docker-compose",
    "devcontainers",
    "bun",
    "pip",
    "uv",
    "composer",
    "cargo",
    "gomod",
    "gradle",
    "maven",
    "nuget",
    "mix",
    "pub",
    "swift",
    "terraform",
    "elm",
    "gitsubmodule",
];
const INTERVALS: &[&str] = &[
    "daily",
    "weekly",
    "monthly",
    "quarterly",
    "semiannually",
    "yearly",
];

const STEP_WIDTHS: &[Pixels] = &[px(300.), px(420.)];
const UPDATE_WIDTHS: &[Pixels] = &[px(200.), px(200.), px(140.)];

// The files

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GithubFile {
    Workflow,
    Dependabot,
}

/// The kind of GitHub file at `path`, relative to its worktree.
pub(crate) fn github_file(path: &str) -> Option<GithubFile> {
    let is = |relative: &str| path == relative || path.ends_with(&format!("/{relative}"));
    if is(".github/dependabot.yml") || is(".github/dependabot.yaml") {
        return Some(GithubFile::Dependabot);
    }
    let (folder, file_name) = path.rsplit_once('/')?;
    let is_yaml = file_name.ends_with(".yml") || file_name.ends_with(".yaml");
    let in_workflows = folder == ".github/workflows" || folder.ends_with("/.github/workflows");
    (is_yaml && in_workflows).then_some(GithubFile::Workflow)
}

impl GithubFile {
    fn guide(self) -> &'static str {
        match self {
            GithubFile::Workflow => WORKFLOW_GUIDE,
            GithubFile::Dependabot => DEPENDABOT_GUIDE,
        }
    }

    fn add_label(self) -> &'static str {
        match self {
            GithubFile::Workflow => "Add Step",
            GithubFile::Dependabot => "Add Update",
        }
    }

    fn add_tooltip(self) -> &'static str {
        match self {
            GithubFile::Workflow => "Adds a step to a job, such as one that runs a command.",
            GithubFile::Dependabot => "Adds an update, such as one for the Gemfile's gems.",
        }
    }

    fn titles(self) -> &'static [&'static str] {
        match self {
            GithubFile::Workflow => &["Step", "Runs", "If"],
            GithubFile::Dependabot => &["Ecosystem", "Directory", "Interval", "Pull request limit"],
        }
    }

    fn widths(self) -> &'static [Pixels] {
        match self {
            GithubFile::Workflow => STEP_WIDTHS,
            GithubFile::Dependabot => UPDATE_WIDTHS,
        }
    }
}

// YAML

/// A `- key: value` item of a list, with its keys.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ListItem {
    /// From the start of its dash's line to the end of its last line that
    /// isn't blank or a comment.
    lines: Range<usize>,
    dash_indent: usize,
    key_indent: usize,
    entries: Vec<YamlEntry>,
}

fn shifted(mut entry: YamlEntry, by: usize) -> YamlEntry {
    entry.value_range = entry.value_range.start + by..entry.value_range.end + by;
    entry.start += by;
    entry.lines = entry.lines.start + by..entry.lines.end + by;
    entry.comment_start += by;
    entry.children = entry
        .children
        .into_iter()
        .map(|child| shifted(child, by))
        .collect();
    entry
}

/// The items of the list that is `list`'s value.
fn list_items(text: &str, list: &YamlEntry) -> Vec<ListItem> {
    let body_start = entry_header_end(text, list).min(list.lines.end);
    let Some(body) = text.get(body_start..list.lines.end) else {
        return Vec::new();
    };
    let mut items: Vec<ListItem> = Vec::new();
    let mut offset = body_start;
    for raw_line in body.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let dash_rest = trimmed
            .strip_prefix('-')
            .filter(|rest| rest.is_empty() || rest.starts_with(' '));
        let same_list = items
            .first()
            .is_none_or(|first| first.dash_indent == indent);
        match dash_rest {
            Some(rest) if same_list => items.push(ListItem {
                lines: line_start..offset,
                dash_indent: indent,
                key_indent: indent + 1 + (rest.len() - rest.trim_start().len()),
                entries: Vec::new(),
            }),
            _ => {
                if let Some(item) = items.last_mut() {
                    item.lines.end = offset;
                }
            }
        }
    }
    for item in &mut items {
        let Some(item_text) = text.get(item.lines.clone()) else {
            continue;
        };
        // With its dash a space, the item reads as a mapping at the same
        // offsets.
        let mut masked = item_text.to_string();
        masked.replace_range(item.dash_indent..item.dash_indent + 1, " ");
        if let Some(entries) = parse_yaml(&masked) {
            item.entries = entries
                .into_iter()
                .map(|entry| shifted(entry, item.lines.start))
                .collect();
            if let Some(first) = item.entries.first() {
                item.key_indent = first.indent;
            }
        }
    }
    items
}

/// The entry at `key`, with dots between nested keys.
fn find<'a>(entries: &'a [YamlEntry], key: &str) -> Option<&'a YamlEntry> {
    let mut segments = key.split('.');
    let first = segments.next()?;
    let mut found = entries.iter().find(|entry| entry.key == first)?;
    for segment in segments {
        found = found.children.iter().find(|child| child.key == segment)?;
    }
    Some(found)
}

/// The value at `key` when it fits on its line.
fn scalar(entries: &[YamlEntry], key: &str) -> Option<String> {
    find(entries, key)
        .filter(|entry| !entry.multiline && entry.children.is_empty())
        .map(|entry| display_value(&entry.value))
}

/// The items of `entry`'s value: a list written `[a, b]` or one `- a` per
/// line, or a single value.
fn items_of(text: &str, entry: &YamlEntry) -> Vec<String> {
    if entry.multiline && entry.children.is_empty() {
        let start = entry_header_end(text, entry).min(entry.lines.end);
        return text
            .get(start..entry.lines.end)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.trim().strip_prefix("- "))
            .map(|item| display_value(item.trim()))
            .collect();
    }
    let value = entry.value.trim();
    match value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        Some(inner) => inner
            .split(',')
            .map(|item| display_value(item.trim()))
            .filter(|item| !item.is_empty())
            .collect(),
        None if value.is_empty() => Vec::new(),
        None => vec![display_value(value)],
    }
}

/// `text` with `edits`, which don't overlap, made. Insertions at the same
/// place go in the order they're given.
fn apply_edits(text: &str, edits: Vec<(Range<usize>, String)>) -> String {
    let mut ordered = edits.into_iter().enumerate().collect::<Vec<_>>();
    ordered.sort_by_key(|(index, (range, _))| (Reverse(range.start), Reverse(*index)));
    let mut result = text.to_string();
    for (_, (range, new_text)) in ordered {
        if range.start <= range.end && range.end <= result.len() {
            result.replace_range(range, &new_text);
        }
    }
    result
}

/// Where the comment lines right above the line at `start`, at `indent`,
/// start: they describe what's below them and go with it.
fn comment_start(text: &str, start: usize, indent: usize) -> usize {
    let mut start = start;
    while start > 0 {
        let line_start = text[..start - 1].rfind('\n').map_or(0, |index| index + 1);
        let line = &text[line_start..start];
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') && line.len() - trimmed.len() == indent {
            start = line_start;
        } else {
            break;
        }
    }
    start
}

/// The text with `item`'s keys set to `values`, each a key with dots
/// between nested keys; an empty value removes its key.
fn with_item_values(text: &str, item: &ListItem, values: &[(&str, String)]) -> String {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut appended: Vec<String> = Vec::new();
    // The first key shares the dash's line, so removing it when no key
    // follows leaves the line to the first key added.
    let mut freed_first_line = None;
    let indent = " ".repeat(item.key_indent);
    for (key, value) in values {
        let value = value.trim();
        let last_segment = key.rsplit('.').next().unwrap_or(key);
        match find(&item.entries, key) {
            Some(entry) if value.is_empty() => {
                if entry.lines.start == item.lines.start {
                    match item.entries.iter().find(|other| other.start > entry.start) {
                        Some(next) => edits.push((entry.start..next.start, String::new())),
                        None => freed_first_line = Some(entry.start..entry.lines.end),
                    }
                } else {
                    edits.push((deletion_range(text, entry), String::new()));
                }
            }
            Some(entry) if entry.multiline || !entry.children.is_empty() => {
                edits.push((
                    entry.start..entry.lines.end,
                    format!("{last_segment}: {}\n", yaml_scalar(value, None)),
                ));
            }
            Some(entry) => {
                if display_value(&entry.value) != value {
                    edits.push((
                        entry.value_range.clone(),
                        yaml_scalar(value, Some(&entry.value)),
                    ));
                }
            }
            None if value.is_empty() => {}
            None => match key.split_once('.') {
                Some((parent_key, child_key)) => match find(&item.entries, parent_key) {
                    Some(parent) => {
                        let child_indent = parent
                            .children
                            .first()
                            .map_or(parent.indent + 2, |child| child.indent);
                        edits.push((
                            parent.lines.end..parent.lines.end,
                            format!(
                                "{}{child_key}: {}\n",
                                " ".repeat(child_indent),
                                yaml_scalar(value, None)
                            ),
                        ));
                    }
                    None => {
                        appended.push(format!("{parent_key}:\n"));
                        appended.push(format!("  {child_key}: {}\n", yaml_scalar(value, None)));
                    }
                },
                None => appended.push(format!("{key}: {}\n", yaml_scalar(value, None))),
            },
        }
    }
    if let Some(first_line) = freed_first_line {
        if appended.is_empty() {
            // An item can't lose its only key.
        } else {
            let first = appended.remove(0);
            // A nested key put on the dash's line keeps the indentation of
            // the ones after it.
            let nested = appended
                .first()
                .filter(|_| first.ends_with(":\n"))
                .is_some_and(|line| line.starts_with("  "));
            edits.push((first_line, first));
            if nested && let Some(child) = appended.first_mut() {
                *child = format!("{indent}{child}");
            }
            let rest = appended
                .iter()
                .enumerate()
                .map(|(index, line)| {
                    if nested && index == 0 {
                        line.clone()
                    } else {
                        format!("{indent}{line}")
                    }
                })
                .collect::<String>();
            appended.clear();
            if !rest.is_empty() {
                edits.push((item.lines.end..item.lines.end, rest));
            }
        }
    }
    if !appended.is_empty() {
        let mut code = appended
            .iter()
            .map(|line| format!("{indent}{line}"))
            .collect::<String>();
        if !text[..item.lines.end].ends_with('\n') {
            code.insert(0, '\n');
        }
        edits.push((item.lines.end..item.lines.end, code));
    }
    apply_edits(text, edits)
}

/// The code of a list item at `dash_indent` with `lines`, the first after
/// the dash.
fn item_code(dash_indent: usize, lines: &[String]) -> String {
    let indent = " ".repeat(dash_indent);
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let lead = if index == 0 { "- " } else { "  " };
            format!("{indent}{lead}{line}\n")
        })
        .collect()
}

/// The text with the item `code` put in the list `list` after its item
/// `after`, or at its end.
fn with_item_inserted(
    text: &str,
    list: &YamlEntry,
    items: &[ListItem],
    after: Option<usize>,
    code: &str,
) -> String {
    let point = match after.and_then(|index| items.get(index)).or(items.last()) {
        Some(item) => item.lines.end,
        None => list.lines.end,
    };
    // Items kept apart by blank lines get one before the new item too.
    let separated = items.len() > 1
        && items
            .first()
            .and_then(|item| text.get(item.lines.end..))
            .is_some_and(|rest| rest.starts_with('\n') || rest.starts_with("\r\n"));
    let mut insertion = String::new();
    if !text[..point].ends_with('\n') {
        insertion.push('\n');
    }
    if separated {
        insertion.push('\n');
    }
    insertion.push_str(code);
    apply_edits(text, vec![(point..point, insertion)])
}

/// The text without `item`, and the comment lines right above it.
fn without_item(text: &str, item: &ListItem) -> String {
    let start = comment_start(text, item.lines.start, item.dash_indent);
    let mut end = item.lines.end;
    // Items kept apart by blank lines keep one between those left.
    if text[..start].ends_with("\n\n") && text[end..].starts_with('\n') {
        end += 1;
    }
    apply_edits(text, vec![(start..end, String::new())])
}

// Workflows

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    name: String,
    entry: YamlEntry,
    runs_on: String,
    needs: Vec<String>,
    steps: Option<YamlEntry>,
    step_items: Vec<ListItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Workflow {
    name: Option<String>,
    /// The events that start it, such as `push (main)`.
    triggers: Vec<String>,
    jobs: Vec<Job>,
}

fn parse_workflow(text: &str, entries: &[YamlEntry]) -> Workflow {
    let child = |entry: &YamlEntry, key: &str| -> Option<YamlEntry> {
        entry
            .children
            .iter()
            .find(|child| child.key == key)
            .cloned()
    };
    let triggers = match find(entries, "on") {
        Some(on) if !on.children.is_empty() => on
            .children
            .iter()
            .map(|event| {
                let branches = child(event, "branches")
                    .map(|branches| items_of(text, &branches))
                    .unwrap_or_default();
                if branches.is_empty() {
                    event.key.clone()
                } else {
                    format!("{} ({})", event.key, branches.join(", "))
                }
            })
            .collect(),
        Some(on) => items_of(text, on),
        None => Vec::new(),
    };
    let jobs = find(entries, "jobs")
        .map(|jobs| {
            jobs.children
                .iter()
                .map(|job| {
                    let steps = child(job, "steps");
                    Job {
                        name: job.key.clone(),
                        runs_on: child(job, "runs-on")
                            .map(|runs_on| items_of(text, &runs_on).join(", "))
                            .unwrap_or_default(),
                        needs: child(job, "needs")
                            .map(|needs| items_of(text, &needs))
                            .unwrap_or_default(),
                        step_items: steps
                            .as_ref()
                            .map(|steps| list_items(text, steps))
                            .unwrap_or_default(),
                        steps,
                        entry: job.clone(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Workflow {
        name: scalar(entries, "name"),
        triggers,
        jobs,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StepSummary {
    name: String,
    /// The action it uses, or the command it runs.
    runs: String,
    condition: String,
    uses: Option<String>,
    command: Option<String>,
    /// Whether its command spans lines, which its dialog doesn't change.
    multiline_command: bool,
}

fn step_summary(text: &str, step: &ListItem) -> StepSummary {
    let uses = scalar(&step.entries, "uses");
    let run = find(&step.entries, "run");
    let command = run.map(|run| {
        if !run.multiline {
            return display_value(&run.value);
        }
        let start = entry_header_end(text, run).min(run.lines.end);
        let lines = text
            .get(start..run.lines.end)
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>();
        match lines.as_slice() {
            [] => String::new(),
            [only] => only.to_string(),
            [first, ..] => format!("{first} …"),
        }
    });
    let runs = uses.clone().or(command.clone()).unwrap_or_default();
    StepSummary {
        name: scalar(&step.entries, "name").unwrap_or_else(|| runs.clone()),
        runs,
        condition: scalar(&step.entries, "if").unwrap_or_default(),
        uses,
        command,
        multiline_command: run.is_some_and(|run| run.multiline),
    }
}

/// What a step's dialog sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StepValues {
    name: String,
    /// `None` when the dialog leaves what it runs alone.
    kind: Option<String>,
    command: String,
    action: String,
    condition: String,
}

impl StepValues {
    fn from_json(values: &Map<String, Value>) -> Self {
        let kind = text_value(values, "kind");
        Self {
            name: text_value(values, "name"),
            kind: (!kind.is_empty()).then_some(kind),
            command: text_value(values, "command"),
            action: text_value(values, "action"),
            condition: text_value(values, "if"),
        }
    }

    fn keys(&self) -> Vec<(&'static str, String)> {
        let mut keys = vec![("name", self.name.clone())];
        match self.kind.as_deref() {
            Some(ACTION) => {
                keys.push(("uses", self.action.clone()));
                keys.push(("run", String::new()));
            }
            Some(_) => {
                keys.push(("run", self.command.clone()));
                keys.push(("uses", String::new()));
            }
            None => {}
        }
        keys.push(("if", self.condition.clone()));
        keys
    }
}

fn text_value(values: &Map<String, Value>, key: &str) -> String {
    values
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn with_step_edited(text: &str, job: usize, step: usize, values: &StepValues) -> Option<String> {
    let entries = parse_yaml(text)?;
    let workflow = parse_workflow(text, &entries);
    let item = workflow.jobs.get(job)?.step_items.get(step)?;
    let keys = values.keys();
    let keys = keys
        .iter()
        .map(|(key, value)| (*key, value.clone()))
        .collect::<Vec<_>>();
    Some(with_item_values(text, item, &keys))
}

fn with_step_added(
    text: &str,
    job_name: &str,
    after: Option<usize>,
    values: &StepValues,
) -> Option<String> {
    let entries = parse_yaml(text)?;
    let workflow = parse_workflow(text, &entries);
    let job = workflow.jobs.iter().find(|job| job.name == job_name)?;
    let lines = values
        .keys()
        .into_iter()
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(key, value)| format!("{key}: {}", yaml_scalar(&value, None)))
        .collect::<Vec<_>>();
    if lines.is_empty() {
        return None;
    }
    match &job.steps {
        Some(steps) => {
            let dash_indent = job
                .step_items
                .first()
                .map_or(steps.indent + 2, |item| item.dash_indent);
            let code = item_code(dash_indent, &lines);
            Some(with_item_inserted(
                text,
                steps,
                &job.step_items,
                after,
                &code,
            ))
        }
        None => {
            let key_indent = job
                .entry
                .children
                .first()
                .map_or(job.entry.indent + 2, |child| child.indent);
            let mut code = format!("{}steps:\n", " ".repeat(key_indent));
            code.push_str(&item_code(key_indent + 2, &lines));
            let point = job.entry.lines.end;
            if !text[..point].ends_with('\n') {
                code.insert(0, '\n');
            }
            Some(apply_edits(text, vec![(point..point, code)]))
        }
    }
}

// Dependabot

/// What an update's dialog sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct UpdateValues {
    ecosystem: String,
    directory: String,
    interval: String,
    limit: String,
}

impl UpdateValues {
    fn from_json(values: &Map<String, Value>) -> Self {
        Self {
            ecosystem: text_value(values, "ecosystem"),
            directory: text_value(values, "directory"),
            interval: text_value(values, "interval"),
            limit: text_value(values, "limit"),
        }
    }

    fn of(item: &ListItem) -> Self {
        Self {
            ecosystem: scalar(&item.entries, "package-ecosystem").unwrap_or_default(),
            directory: scalar(&item.entries, "directory").unwrap_or_default(),
            interval: scalar(&item.entries, "schedule.interval").unwrap_or_default(),
            limit: scalar(&item.entries, "open-pull-requests-limit").unwrap_or_default(),
        }
    }
}

fn dependabot_updates(text: &str, entries: &[YamlEntry]) -> Vec<ListItem> {
    find(entries, "updates")
        .map(|updates| list_items(text, updates))
        .unwrap_or_default()
}

fn with_update_edited(text: &str, index: usize, values: &UpdateValues) -> Option<String> {
    let entries = parse_yaml(text)?;
    let item = dependabot_updates(text, &entries).into_iter().nth(index)?;
    Some(with_item_values(
        text,
        &item,
        &[
            ("package-ecosystem", values.ecosystem.clone()),
            ("directory", values.directory.clone()),
            ("schedule.interval", values.interval.clone()),
            ("open-pull-requests-limit", values.limit.clone()),
        ],
    ))
}

fn with_update_added(text: &str, values: &UpdateValues) -> Option<String> {
    let entries = parse_yaml(text)?;
    let mut lines = vec![
        format!(
            "package-ecosystem: {}",
            yaml_scalar(&values.ecosystem, None)
        ),
        format!("directory: {}", yaml_scalar(&values.directory, None)),
        "schedule:".to_string(),
        format!("  interval: {}", yaml_scalar(&values.interval, None)),
    ];
    if !values.limit.is_empty() {
        lines.push(format!(
            "open-pull-requests-limit: {}",
            yaml_scalar(&values.limit, None)
        ));
    }
    match find(&entries, "updates").filter(|updates| updates.value.is_empty()) {
        Some(updates) => {
            let items = list_items(text, updates);
            let dash_indent = items
                .first()
                .map_or(updates.indent + 2, |item| item.dash_indent);
            Some(with_item_inserted(
                text,
                updates,
                &items,
                None,
                &item_code(dash_indent, &lines),
            ))
        }
        None if find(&entries, "updates").is_some() => None,
        None => {
            let mut code = String::new();
            if !text.is_empty() && !text.ends_with('\n') {
                code.push('\n');
            }
            code.push_str("updates:\n");
            code.push_str(&item_code(2, &lines));
            Some(format!("{text}{code}"))
        }
    }
}

fn with_row_deleted(text: &str, kind: GithubFile, id: &RowId) -> Option<String> {
    let entries = parse_yaml(text)?;
    let item = match (kind, id) {
        (GithubFile::Dependabot, RowId::Update(index)) => {
            dependabot_updates(text, &entries).into_iter().nth(*index)?
        }
        (GithubFile::Workflow, RowId::Step { job, step }) => parse_workflow(text, &entries)
            .jobs
            .get(*job)?
            .step_items
            .get(*step)?
            .clone(),
        _ => return None,
    };
    Some(without_item(text, &item))
}

// Opening the editor

pub(crate) struct GithubVisualEditor;

impl VisualEditorProvider for GithubVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| github_file(file.path().as_unix_str()).is_some())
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
            .and_then(|file| github_file(file.path().as_unix_str()))
            .unwrap_or(GithubFile::Workflow);
        Box::new(
            cx.new(|cx| GithubFileEditor::new(workspace_handle, project, buffer, kind, window, cx)),
        )
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<GithubFileEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

// The view

#[derive(Clone, Debug, PartialEq, Eq)]
enum RowId {
    Update(usize),
    Step { job: usize, step: usize },
}

#[derive(Clone, Debug)]
struct Row {
    id: RowId,
    cells: Vec<String>,
    /// Where its code starts.
    start: usize,
}

pub(crate) struct GithubFileEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    kind: GithubFile,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// Whether the file holds YAML the editor can show.
    parsed: bool,
    workflow: Workflow,
    rows: Vec<Row>,
    selected: Option<RowId>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl GithubFileEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        kind: GithubFile,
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
            parsed: false,
            workflow: Workflow::default(),
            rows: Vec::new(),
            selected: None,
            context_menu: None,
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this
    }

    fn file_name(&self, cx: &App) -> String {
        self.buffer
            .read(cx)
            .file()
            .and_then(|file| file.path().file_name().map(|name| name.to_string()))
            .unwrap_or_else(|| "The file".to_string())
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.read(cx).text();
        let entries = parse_yaml(&text);
        self.parsed = entries.is_some();
        let entries = entries.unwrap_or_default();
        self.rows.clear();
        match self.kind {
            GithubFile::Workflow => {
                self.workflow = parse_workflow(&text, &entries);
                for (job_index, job) in self.workflow.jobs.iter().enumerate() {
                    for (step_index, item) in job.step_items.iter().enumerate() {
                        let summary = step_summary(&text, item);
                        self.rows.push(Row {
                            id: RowId::Step {
                                job: job_index,
                                step: step_index,
                            },
                            cells: vec![summary.name, summary.runs, summary.condition],
                            start: item.lines.start + item.dash_indent,
                        });
                    }
                }
            }
            GithubFile::Dependabot => {
                for (index, item) in dependabot_updates(&text, &entries).iter().enumerate() {
                    let values = UpdateValues::of(item);
                    self.rows.push(Row {
                        id: RowId::Update(index),
                        cells: vec![
                            values.ecosystem,
                            values.directory,
                            values.interval,
                            values.limit,
                        ],
                        start: item.lines.start + item.dash_indent,
                    });
                }
            }
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|selected| !self.rows.iter().any(|row| &row.id == selected))
        {
            self.selected = None;
        }
        cx.notify();
    }

    fn select(&mut self, id: Option<RowId>, cx: &mut Context<Self>) {
        self.selected = id;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let current = self
            .selected
            .as_ref()
            .and_then(|selected| self.rows.iter().position(|row| &row.id == selected));
        let next = match current {
            Some(current) => current.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        };
        self.selected = self.rows.get(next).map(|row| row.id.clone());
        cx.notify();
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let selected = self.selected.as_ref()?;
        let row = self.rows.iter().find(|row| &row.id == selected)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(row.start.min(snapshot.len())))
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

    /// A handler that changes the text with what its dialog built, unless
    /// the file changed while the dialog was open.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        change: impl Fn(&str, &Map<String, Value>) -> Option<String> + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let file_name = self.file_name(cx);
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                let buffer = this.buffer.read(cx);
                if buffer.version() != version {
                    this.show_error(
                        format!("{file_name} changed while the dialog was open. Try again."),
                        cx,
                    );
                    return;
                }
                let Ok(Value::Object(values)) = serde_json::from_str::<Value>(&built) else {
                    return;
                };
                let text = buffer.text();
                if let Some(edit) =
                    change(&text, &values).and_then(|new_text| minimal_edit(&text, &new_text))
                {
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
        let guide = self.kind.guide().to_string();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_without_preview(workspace, spec, guide, insert, window, cx)
                })
                .log_err();
        });
    }

    fn step_fields(summary: Option<&StepSummary>) -> Vec<OptionField> {
        let mut fields = vec![
            OptionField::text(
                "name",
                "Name",
                "What it shows as in the run's log. Leave empty to show what it runs.",
                "Run tests",
            )
            .initial(
                summary
                    .filter(|summary| summary.name != summary.runs)
                    .map(|summary| summary.name.clone())
                    .unwrap_or_default(),
            ),
        ];
        if !summary.is_some_and(|summary| summary.multiline_command) {
            let kind = match summary {
                Some(summary) if summary.uses.is_some() => ACTION,
                _ => COMMAND,
            };
            fields.push(
                OptionField::choice(
                    "kind",
                    "Runs",
                    "Whether it runs a shell command or uses an action.",
                    STEP_KINDS.iter().map(|kind| kind.to_string()).collect(),
                )
                .initial(kind),
            );
            fields.push(
                OptionField::text(
                    "command",
                    "Command",
                    "The shell command it runs.",
                    "bin/rails test",
                )
                .initial(
                    summary
                        .and_then(|summary| summary.command.clone())
                        .unwrap_or_default(),
                )
                .shown_when("kind", &[COMMAND]),
            );
            fields.push(
                OptionField::text(
                    "action",
                    "Action",
                    "The action it uses, with its version.",
                    "actions/checkout@v6",
                )
                .initial(
                    summary
                        .and_then(|summary| summary.uses.clone())
                        .unwrap_or_default(),
                )
                .shown_when("kind", &[ACTION]),
            );
        }
        fields.push(
            OptionField::text(
                "if",
                "Condition",
                "When it runs, such as failure(). Leave empty to run it once the steps before it succeed.",
                "failure()",
            )
            .initial(
                summary
                    .map(|summary| summary.condition.clone())
                    .unwrap_or_default(),
            ),
        );
        fields
    }

    fn build_step(values: &OptionValues, with_job: bool) -> Result<DialogCommand, &'static str> {
        let kind = values.choice("kind");
        if kind == COMMAND && values.text("command").trim().is_empty() {
            return Err("Enter the command.");
        }
        if kind == ACTION && values.text("action").trim().is_empty() {
            return Err("Enter the action.");
        }
        let mut map = Map::new();
        for key in ["name", "command", "action", "if"] {
            map.insert(key.to_string(), Value::from(values.text(key)));
        }
        map.insert("kind".to_string(), Value::from(kind));
        if with_job {
            map.insert("job".to_string(), Value::from(values.choice("job")));
        }
        Ok(DialogCommand::Insert(Value::Object(map).to_string()))
    }

    fn update_fields(current: &UpdateValues) -> Vec<OptionField> {
        let mut ecosystems = ECOSYSTEMS
            .iter()
            .map(|ecosystem| ecosystem.to_string())
            .collect::<Vec<_>>();
        if !current.ecosystem.is_empty() && !ecosystems.contains(&current.ecosystem) {
            ecosystems.insert(0, current.ecosystem.clone());
        }
        let mut intervals = INTERVALS
            .iter()
            .map(|interval| interval.to_string())
            .collect::<Vec<_>>();
        if !current.interval.is_empty() && !intervals.contains(&current.interval) {
            intervals.insert(0, current.interval.clone());
        }
        vec![
            OptionField::choice(
                "ecosystem",
                "Ecosystem",
                "The package manager whose dependencies it updates.",
                ecosystems,
            )
            .initial(if current.ecosystem.is_empty() {
                "bundler".to_string()
            } else {
                current.ecosystem.clone()
            }),
            OptionField::text(
                "directory",
                "Directory",
                "Where the manifest is, from the repository's root, such as / for the Gemfile.",
                "/",
            )
            .initial(if current.directory.is_empty() {
                "/".to_string()
            } else {
                current.directory.clone()
            }),
            OptionField::choice(
                "interval",
                "Interval",
                "How often it checks for updates.",
                intervals,
            )
            .initial(if current.interval.is_empty() {
                "weekly".to_string()
            } else {
                current.interval.clone()
            }),
            OptionField::text(
                "limit",
                "Pull request limit",
                "The most pull requests it keeps open at once. Leave empty to keep Dependabot's 5.",
                "5",
            )
            .initial(current.limit.clone()),
        ]
    }

    fn build_update(values: &OptionValues) -> Result<DialogCommand, &'static str> {
        if values.text("directory").trim().is_empty() {
            return Err("Enter the directory.");
        }
        let limit = values.text("limit").trim();
        if !limit.is_empty() && limit.parse::<u32>().is_err() {
            return Err("Pull request limit takes a number, such as 10.");
        }
        let mut map = Map::new();
        map.insert(
            "ecosystem".to_string(),
            Value::from(values.choice("ecosystem")),
        );
        map.insert(
            "interval".to_string(),
            Value::from(values.choice("interval")),
        );
        for key in ["directory", "limit"] {
            map.insert(key.to_string(), Value::from(values.text(key)));
        }
        Ok(DialogCommand::Insert(Value::Object(map).to_string()))
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let Some(entries) = parse_yaml(&text) else {
            return;
        };
        match id {
            RowId::Update(index) => {
                let Some(item) = dependabot_updates(&text, &entries).into_iter().nth(index) else {
                    return;
                };
                let current = UpdateValues::of(&item);
                let spec = OptionsSpec {
                    id: "rails-dependabot-update",
                    title: format!("Edit {}", current.ecosystem).into(),
                    description: "Changes how Dependabot keeps these dependencies up to date."
                        .into(),
                    run_label: "Save",
                    fields: Self::update_fields(&current),
                    build: Rc::new(Self::build_update),
                };
                let insert = self.edit_handler(cx, move |text, values| {
                    with_update_edited(text, index, &UpdateValues::from_json(values))
                });
                self.open_dialog(spec, insert, window, cx);
            }
            RowId::Step { job, step } => {
                let workflow = parse_workflow(&text, &entries);
                let Some(item) = workflow
                    .jobs
                    .get(job)
                    .and_then(|found| found.step_items.get(step))
                else {
                    return;
                };
                let summary = step_summary(&text, item);
                let multiline_command = summary.multiline_command;
                let spec = OptionsSpec {
                    id: "rails-workflow-step",
                    title: format!("Edit {}", summary.name).into(),
                    description: if multiline_command {
                        "Its command spans lines. Switch to Code to change it.".into()
                    } else {
                        "Changes what the step runs and when.".into()
                    },
                    run_label: "Save",
                    fields: Self::step_fields(Some(&summary)),
                    build: Rc::new(|values| Self::build_step(values, false)),
                };
                let insert = self.edit_handler(cx, move |text, values| {
                    let mut step_values = StepValues::from_json(values);
                    if multiline_command {
                        step_values.kind = None;
                    }
                    with_step_edited(text, job, step, &step_values)
                });
                self.open_dialog(spec, insert, window, cx);
            }
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            GithubFile::Dependabot => {
                let spec = OptionsSpec {
                    id: "rails-dependabot-update",
                    title: "Add Update".into(),
                    description: "Has Dependabot open pull requests that keep a package manager's dependencies up to date.".into(),
                    run_label: "Add",
                    fields: Self::update_fields(&UpdateValues::default()),
                    build: Rc::new(Self::build_update),
                };
                let insert = self.edit_handler(cx, |text, values| {
                    with_update_added(text, &UpdateValues::from_json(values))
                });
                self.open_dialog(spec, insert, window, cx);
            }
            GithubFile::Workflow => {
                let jobs = self
                    .workflow
                    .jobs
                    .iter()
                    .map(|job| job.name.clone())
                    .collect::<Vec<_>>();
                let Some(first_job) = jobs.first().cloned() else {
                    self.show_error(
                        "The workflow has no jobs yet. Switch to Code to add one.",
                        cx,
                    );
                    return;
                };
                let (selected_job, after) = match self.selected {
                    Some(RowId::Step { job, step }) => (
                        self.workflow.jobs.get(job).map(|job| job.name.clone()),
                        Some(step),
                    ),
                    _ => (None, None),
                };
                let mut fields = vec![
                    OptionField::choice("job", "Job", "The job it runs in.", jobs)
                        .initial(selected_job.clone().unwrap_or(first_job)),
                ];
                fields.extend(Self::step_fields(None));
                let spec = OptionsSpec {
                    id: "rails-workflow-step",
                    title: "Add Step".into(),
                    description: "Adds a step that runs a command or uses an action.".into(),
                    run_label: "Add",
                    fields,
                    build: Rc::new(|values| Self::build_step(values, true)),
                };
                let insert = self.edit_handler(cx, move |text, values| {
                    let job = text_value(values, "job");
                    // A step added to the selected step's job goes after it.
                    let after = after.filter(|_| selected_job.as_deref() == Some(job.as_str()));
                    with_step_added(text, &job, after, &StepValues::from_json(values))
                });
                self.open_dialog(spec, insert, window, cx);
            }
        }
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        if let Some(edit) = with_row_deleted(&text, self.kind, &id)
            .and_then(|new_text| minimal_edit(&text, &new_text))
        {
            self.buffer
                .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
        }
    }

    fn deploy_context_menu(
        &mut self,
        id: RowId,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(id), cx);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action("Edit…", EditRow.boxed_clone())
                .separator()
                .action("Show in Code", ShowRowInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteRow.boxed_clone())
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

    /// A row of cells, all but the last at the kind's fixed widths and the
    /// last as wide as what's left.
    fn cells(&self, cells: Vec<AnyElement>) -> Div {
        let widths = self.kind.widths();
        h_flex()
            .w_full()
            .children(cells.into_iter().enumerate().map(|(column, cell)| {
                let wrapper = div().min_w_0().overflow_x_hidden().px_2().child(cell);
                match widths.get(column) {
                    Some(width) => wrapper.w(*width).flex_none(),
                    None => wrapper.flex_1(),
                }
            }))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let summary = match self.kind {
            GithubFile::Workflow if self.parsed => {
                let mut parts = Vec::new();
                if !self.workflow.triggers.is_empty() {
                    parts.push(format!("On {}", self.workflow.triggers.join(", ")));
                }
                Some((self.workflow.name.clone(), parts.join(" · ")))
            }
            _ => None,
        };
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(h_flex().flex_1().min_w_0().gap_2().when_some(
                summary,
                |row, (name, triggers)| {
                    row.when_some(name, |row, name| {
                        row.child(Label::new(name).weight(FontWeight::SEMIBOLD))
                    })
                    .child(
                        Label::new(triggers)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    )
                },
            ))
            .child(
                Button::new("github-add", self.kind.add_label())
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .disabled(
                        !self.parsed
                            || (self.kind == GithubFile::Workflow && self.workflow.jobs.is_empty()),
                    )
                    .tooltip(Tooltip::text(self.kind.add_tooltip()))
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            )
    }

    fn render_header(&self) -> AnyElement {
        let cells = self
            .kind
            .titles()
            .iter()
            .map(|title| {
                Label::new(*title)
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .into_any_element()
            })
            .collect();
        self.cells(cells).py_0p5().into_any_element()
    }

    fn render_job(&self, job: &Job) -> AnyElement {
        let mut notes = Vec::new();
        if !job.runs_on.is_empty() {
            notes.push(format!("runs on {}", job.runs_on));
        }
        if !job.needs.is_empty() {
            notes.push(format!("after {}", job.needs.join(", ")));
        }
        h_flex()
            .flex_none()
            .gap_2()
            .px_2()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(job.name.clone())
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .child(
                Label::new(notes.join(" · "))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected.as_ref() == Some(&row.id);
        let cells = row
            .cells
            .iter()
            .enumerate()
            .map(|(column, text)| {
                Label::new(text.clone())
                    .size(LabelSize::Small)
                    .color(if column == 0 {
                        Color::Accent
                    } else {
                        Color::Default
                    })
                    .when(column > 0, |label| label.buffer_font(cx))
                    .truncate()
                    .into_any_element()
            })
            .collect();
        let id = row.id.clone();
        self.cells(cells)
            .id(SharedString::from(format!("github-row-{:?}", row.id)))
            .flex_none()
            .py_0p5()
            .when(selected, |element| element.bg(colors.element_selected))
            .when(!selected, |element| {
                element.hover(|style| style.bg(colors.ghost_element_hover))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let id = id.clone();
                    move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.deploy_context_menu(id.clone(), event.position, window, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.select(Some(id.clone()), cx);
                if event.click_count() >= 2 {
                    this.edit_selected(window, cx);
                }
            }))
            .into_any_element()
    }

    fn muted(text: impl Into<SharedString>) -> AnyElement {
        div()
            .px_2()
            .py_0p5()
            .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
            .into_any_element()
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        match self.kind {
            GithubFile::Dependabot => {
                for row in &self.rows {
                    elements.push(self.render_row(row, cx));
                }
            }
            GithubFile::Workflow => {
                for (job_index, job) in self.workflow.jobs.iter().enumerate() {
                    elements.push(self.render_job(job));
                    let mut any = false;
                    for row in self
                        .rows
                        .iter()
                        .filter(|row| matches!(row.id, RowId::Step { job, .. } if job == job_index))
                    {
                        any = true;
                        elements.push(self.render_row(row, cx));
                    }
                    if !any {
                        elements.push(Self::muted("No steps yet. Use Add Step to add one."));
                    }
                }
            }
        }
        elements
    }
}

impl EventEmitter<ItemEvent> for GithubFileEditor {}

impl Focusable for GithubFileEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for GithubFileEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.file_name(cx).into()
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

impl Render for GithubFileEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let message: Option<String> = if !self.parsed {
            Some(format!(
                "{} holds YAML the visual editor can't show. Switch to Code to change it.",
                self.file_name(cx)
            ))
        } else {
            match self.kind {
                GithubFile::Workflow if self.workflow.jobs.is_empty() => {
                    Some("The workflow has no jobs yet. Switch to Code to add one.".to_string())
                }
                GithubFile::Dependabot if self.rows.is_empty() => {
                    Some("No updates yet. Use Add Update to add one.".to_string())
                }
                _ => None,
            }
        };
        let rows = self.render_rows(cx);
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsGithubFileEditor")
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &menu::Confirm, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &EditRow, window, cx| this.edit_selected(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteRow, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowRowInCode, window, cx| this.show_in_code(window, cx)),
            )
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            .child(self.render_toolbar(cx))
            .when(message.is_none(), |this| {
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
                            .id("github-rows")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when_some(message, |list, message| {
                                list.child(
                                    div().p_2().child(
                                        Label::new(message)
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

    const WORKFLOW: &str = "name: CI

on:
  pull_request:
  push:
    branches: [ main ]

jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - name: Checkout code
        uses: actions/checkout@v6

      - name: Set up Ruby
        uses: ruby/setup-ruby@v1
        with:
          bundler-cache: true

      - name: Lint code
        run: bin/rubocop -f github

  test:
    runs-on: ubuntu-latest
    needs: lint
    steps:
      - uses: actions/checkout@v6
      - name: Run tests
        env:
          RAILS_ENV: test
        run: |
          bin/rails db:test:prepare
          bin/rails test
";

    const DEPENDABOT: &str = "version: 2
updates:
- package-ecosystem: bundler
  directory: \"/\"
  schedule:
    interval: weekly
  open-pull-requests-limit: 10
- package-ecosystem: github-actions
  directory: \"/\"
  schedule:
    interval: weekly
";

    fn workflow(text: &str) -> Workflow {
        parse_workflow(text, &parse_yaml(text).expect("the workflow parses"))
    }

    #[test]
    fn test_github_file() {
        assert_eq!(
            github_file(".github/workflows/ci.yml"),
            Some(GithubFile::Workflow)
        );
        assert_eq!(
            github_file("app/.github/workflows/deploy.yaml"),
            Some(GithubFile::Workflow)
        );
        assert_eq!(
            github_file(".github/dependabot.yml"),
            Some(GithubFile::Dependabot)
        );
        assert_eq!(github_file(".github/workflows/notes.md"), None);
        assert_eq!(github_file("config/ci.yml"), None);
    }

    #[test]
    fn test_parse_workflow() {
        let workflow = workflow(WORKFLOW);
        assert_eq!(workflow.name.as_deref(), Some("CI"));
        assert_eq!(workflow.triggers, vec!["pull_request", "push (main)"]);
        let names = workflow
            .jobs
            .iter()
            .map(|job| job.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["lint", "test"]);
        let lint = &workflow.jobs[0];
        assert_eq!(lint.runs_on, "ubuntu-latest");
        assert_eq!(lint.step_items.len(), 3);
        let setup = step_summary(WORKFLOW, &lint.step_items[1]);
        assert_eq!(setup.name, "Set up Ruby");
        assert_eq!(setup.runs, "ruby/setup-ruby@v1");
        let test = &workflow.jobs[1];
        assert_eq!(test.needs, vec!["lint"]);
        let checkout = step_summary(WORKFLOW, &test.step_items[0]);
        assert_eq!(checkout.name, "actions/checkout@v6");
        let run = step_summary(WORKFLOW, &test.step_items[1]);
        assert_eq!(run.runs, "bin/rails db:test:prepare …");
        assert!(run.multiline_command);
    }

    #[test]
    fn test_editing_a_step() {
        let edited = with_step_edited(
            WORKFLOW,
            0,
            2,
            &StepValues {
                name: "Lint".to_string(),
                kind: Some(COMMAND.to_string()),
                command: "bin/rubocop".to_string(),
                action: String::new(),
                condition: "always()".to_string(),
            },
        )
        .expect("it edits");
        assert!(edited.contains(
            "      - name: Lint\n        run: bin/rubocop\n        if: always()\n\n  test:"
        ));

        // An action that becomes a command, on its dash's line.
        let edited = with_step_edited(
            WORKFLOW,
            1,
            0,
            &StepValues {
                name: String::new(),
                kind: Some(COMMAND.to_string()),
                command: "git status".to_string(),
                action: String::new(),
                condition: String::new(),
            },
        )
        .expect("it edits");
        assert!(edited.contains("    steps:\n      - run: git status\n      - name: Run tests"));

        // A name removed from the dash's line leaves the next key there.
        let edited = with_step_edited(
            WORKFLOW,
            0,
            0,
            &StepValues {
                name: String::new(),
                kind: Some(ACTION.to_string()),
                command: String::new(),
                action: "actions/checkout@v6".to_string(),
                condition: String::new(),
            },
        )
        .expect("it edits");
        assert!(edited.contains(
            "    steps:\n      - uses: actions/checkout@v6\n\n      - name: Set up Ruby"
        ));
    }

    #[test]
    fn test_adding_and_deleting_steps() {
        let values = StepValues {
            name: "Audit".to_string(),
            kind: Some(COMMAND.to_string()),
            command: "bin/bundler-audit".to_string(),
            action: String::new(),
            condition: String::new(),
        };
        let added = with_step_added(WORKFLOW, "lint", Some(0), &values).expect("it adds");
        assert!(added.contains(
            "        uses: actions/checkout@v6\n\n      - name: Audit\n        run: bin/bundler-audit\n\n      - name: Set up Ruby"
        ));
        let added = with_step_added(WORKFLOW, "test", None, &values).expect("it adds");
        assert!(added.ends_with(
            "          bin/rails test\n      - name: Audit\n        run: bin/bundler-audit\n"
        ));

        let deleted = with_row_deleted(
            WORKFLOW,
            GithubFile::Workflow,
            &RowId::Step { job: 0, step: 1 },
        )
        .expect("it deletes");
        assert!(deleted.contains("        uses: actions/checkout@v6\n\n      - name: Lint code\n"));
        assert_eq!(workflow(&deleted).jobs[0].step_items.len(), 2);
    }

    #[test]
    fn test_dependabot() {
        let entries = parse_yaml(DEPENDABOT).expect("it parses");
        let updates = dependabot_updates(DEPENDABOT, &entries);
        assert_eq!(updates.len(), 2);
        assert_eq!(
            UpdateValues::of(&updates[0]),
            UpdateValues {
                ecosystem: "bundler".to_string(),
                directory: "/".to_string(),
                interval: "weekly".to_string(),
                limit: "10".to_string(),
            }
        );

        let edited = with_update_edited(
            DEPENDABOT,
            1,
            &UpdateValues {
                ecosystem: "github-actions".to_string(),
                directory: "/".to_string(),
                interval: "monthly".to_string(),
                limit: "5".to_string(),
            },
        )
        .expect("it edits");
        assert!(edited.ends_with(
            "- package-ecosystem: github-actions\n  directory: \"/\"\n  schedule:\n    interval: monthly\n  open-pull-requests-limit: 5\n"
        ));

        let added = with_update_added(
            DEPENDABOT,
            &UpdateValues {
                ecosystem: "npm".to_string(),
                directory: "/".to_string(),
                interval: "daily".to_string(),
                limit: String::new(),
            },
        )
        .expect("it adds");
        assert!(added.ends_with(
            "    interval: weekly\n- package-ecosystem: npm\n  directory: /\n  schedule:\n    interval: daily\n"
        ));

        let deleted = with_row_deleted(DEPENDABOT, GithubFile::Dependabot, &RowId::Update(0))
            .expect("it deletes");
        assert_eq!(
            deleted,
            "version: 2\nupdates:\n- package-ecosystem: github-actions\n  directory: \"/\"\n  schedule:\n    interval: weekly\n"
        );

        let created = with_update_added(
            "version: 2\n",
            &UpdateValues {
                ecosystem: "bundler".to_string(),
                directory: "/".to_string(),
                interval: "weekly".to_string(),
                limit: String::new(),
            },
        )
        .expect("it adds");
        assert_eq!(
            created,
            "version: 2\nupdates:\n  - package-ecosystem: bundler\n    directory: /\n    schedule:\n      interval: weekly\n"
        );
    }
}
