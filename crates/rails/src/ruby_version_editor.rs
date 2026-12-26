//! A visual editor of the app's `.ruby-version`: the Ruby it names, whether
//! mise has it installed and actually runs it, and the Rubies mise has, to
//! switch to one or install another.

use std::{ops::Range, path::PathBuf, rc::Rc};

use anyhow::{Context as _, Result};
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Font, FontWeight,
    Render, ScrollHandle, Subscription, Task, WeakEntity, Window, actions,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{Tooltip, WithScrollbar as _, prelude::*};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::command_picker::project_command_output;
use crate::options_dialog::{self, DialogCommand, OptionField, OptionsSpec};

actions!(
    ruby_version_editor,
    [
        /// Makes the selected Ruby the app's.
        UseRubyVersion,
    ]
);

const MISE_GUIDE: &str = "https://mise.jdx.dev/lang/ruby.html";

/// The mise setting that lists the tools whose own version files, such as
/// `.ruby-version`, mise reads.
const VERSION_FILE_SETTING: &str = "idiomatic_version_file_enable_tools";

// The file

/// The version `.ruby-version` names, without the `ruby-` some tools write
/// before it, and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileVersion {
    version: String,
    prefixed: bool,
    range: Range<usize>,
}

fn file_version(text: &str) -> Option<FileVersion> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let start = line_start + (line.len() - line.trim_start().len());
        let (version, prefixed) = match trimmed.strip_prefix("ruby-") {
            Some(version) => (version, true),
            None => (trimmed, false),
        };
        return Some(FileVersion {
            version: version.to_string(),
            prefixed,
            range: start..start + trimmed.len(),
        });
    }
    None
}

/// The edit that makes `version` the file's, written the way the file
/// writes it.
fn version_edit(text: &str, version: &str) -> (Range<usize>, String) {
    match file_version(text) {
        Some(current) => {
            let prefix = if current.prefixed { "ruby-" } else { "" };
            (current.range, format!("{prefix}{version}"))
        }
        None => (0..text.len(), format!("{version}\n")),
    }
}

/// The numbers of `version`, to order versions by, as `[3, 4, 2]`.
fn version_numbers(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map_while(|part| part.parse::<u64>().ok())
        .collect()
}

/// Whether `version` is a release, such as `3.4.2`, not a preview.
fn is_release(version: &str) -> bool {
    let parts = version.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
        })
}

fn newest_first(versions: &mut Vec<String>) {
    versions.sort_by_key(|version| std::cmp::Reverse(version_numbers(version)));
    versions.dedup();
}

// What mise says

/// The Ruby mise runs in the app's folder, and the file that asks for it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveRuby {
    version: String,
    source: Option<PathBuf>,
}

/// The Rubies `mise ls ruby --json` lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MiseRubies {
    /// Those installed, newest first.
    installed: Vec<String>,
    active: Option<ActiveRuby>,
}

fn mise_rubies(json: &str) -> Result<MiseRubies> {
    let value: serde_json::Value =
        serde_json::from_str(json).context("mise listed its Rubies in a way Zed can't read")?;
    let tools = value.as_array().cloned().unwrap_or_default();
    let mut installed = tools
        .iter()
        .filter(|tool| tool["installed"].as_bool() == Some(true))
        .filter_map(|tool| tool["version"].as_str().map(str::to_string))
        .collect::<Vec<_>>();
    newest_first(&mut installed);
    let active = tools
        .iter()
        .find(|tool| tool["active"].as_bool() == Some(true))
        .and_then(|tool| {
            Some(ActiveRuby {
                version: tool["version"].as_str()?.to_string(),
                source: tool["source"]["path"].as_str().map(PathBuf::from),
            })
        });
    Ok(MiseRubies { installed, active })
}

/// The Ruby releases `mise ls-remote ruby` lists, newest first.
fn available_versions(output: &str) -> Vec<String> {
    let mut versions = output
        .lines()
        .map(str::trim)
        .filter(|version| is_release(version))
        .map(str::to_string)
        .collect::<Vec<_>>();
    newest_first(&mut versions);
    versions
}

/// Whether mise reads `.ruby-version`, from what
/// `mise settings get idiomatic_version_file_enable_tools` printed. A mise
/// without that setting reads it on its own, so anything else counts as yes.
fn reads_ruby_version(setting: &str) -> bool {
    let setting = setting.trim();
    !setting.starts_with('[') || setting.contains("\"ruby\"")
}

/// Something about the app's Ruby the user can fix from the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    /// mise hasn't installed the Ruby the file names.
    NotInstalled(String),
    /// mise doesn't read `.ruby-version`.
    NotRead,
    /// mise runs another Ruby here, as the file `source` asks; `in_app`
    /// says whether that file is the app's own.
    OtherSource {
        version: String,
        source: String,
        in_app: bool,
    },
}

fn notices(
    file: Option<&FileVersion>,
    rubies: &MiseRubies,
    reads_file: bool,
    app_root: &std::path::Path,
) -> Vec<Notice> {
    let mut notices = Vec::new();
    let Some(file) = file else {
        return notices;
    };
    if !rubies.installed.contains(&file.version) {
        notices.push(Notice::NotInstalled(file.version.clone()));
    }
    if !reads_file {
        notices.push(Notice::NotRead);
    } else if let Some(active) = &rubies.active
        && active.version != file.version
        && let Some(source) = &active.source
        && source
            .file_name()
            .is_some_and(|name| name != ".ruby-version")
    {
        notices.push(Notice::OtherSource {
            version: active.version.clone(),
            source: source
                .strip_prefix(app_root)
                .unwrap_or(source)
                .to_string_lossy()
                .into_owned(),
            in_app: source.parent() == Some(app_root),
        });
    }
    notices
}

// Opening the editor

pub(crate) struct RubyVersionVisualEditor;

impl VisualEditorProvider for RubyVersionVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_ruby_version_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| RubyVersionEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, _visual: &dyn ItemHandle, _cx: &App) -> Option<Point> {
        None
    }
}

/// Whether `path` is an app's `.ruby-version`.
pub(crate) fn is_ruby_version_path(path: &str) -> bool {
    path == ".ruby-version" || path.ends_with("/.ruby-version")
}

// The view

enum Mise {
    Loading,
    Ready {
        rubies: MiseRubies,
        available: Vec<String>,
        reads_file: bool,
    },
    Unavailable(String),
}

pub(crate) struct RubyVersionEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    version: Option<FileVersion>,
    mise: Mise,
    /// The selected Ruby among those mise has installed.
    selected: Option<usize>,
    load_mise: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl RubyVersionEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(cx),
            BufferEvent::Saved => {
                // mise reads the file from disk, so what it runs changes once
                // the file is saved.
                this.load_mise(cx);
                cx.emit(ItemEvent::UpdateTab);
            }
            BufferEvent::DirtyChanged | BufferEvent::FileHandleChanged => {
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
            version: None,
            mise: Mise::Loading,
            selected: None,
            load_mise: Task::ready(()),
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this.load_mise(cx);
        this
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.version = file_version(&self.buffer.read(cx).text());
        cx.notify();
    }

    fn app_root(&self, cx: &App) -> Option<PathBuf> {
        let file = self.buffer.read(cx).file()?.as_local()?;
        Some(file.abs_path(cx).parent()?.to_path_buf())
    }

    fn installed(&self) -> &[String] {
        match &self.mise {
            Mise::Ready { rubies, .. } => &rubies.installed,
            _ => &[],
        }
    }

    fn load_mise(&mut self, cx: &mut Context<Self>) {
        let Some(app_root) = self.app_root(cx) else {
            self.mise = Mise::Unavailable("The file isn't on this computer.".to_string());
            return;
        };
        let run = |arguments: &[&str], require_success: bool, cx: &mut Context<Self>| {
            project_command_output(
                &self.project,
                PathBuf::from("mise"),
                "mise",
                app_root.clone(),
                arguments
                    .iter()
                    .map(|argument| argument.to_string())
                    .collect(),
                require_success,
                cx,
            )
        };
        let rubies = run(&["ls", "ruby", "--json"], true, cx);
        let available = run(&["ls-remote", "ruby"], true, cx);
        let setting = run(&["settings", "get", VERSION_FILE_SETTING], false, cx);
        self.load_mise = cx.spawn(async move |this, cx| {
            let mise = match async { mise_rubies(&rubies.await?) }.await {
                Ok(rubies) => Mise::Ready {
                    rubies,
                    // Without a network, only installing a new Ruby is off.
                    available: available
                        .await
                        .map(|output| available_versions(&output))
                        .unwrap_or_default(),
                    reads_file: setting
                        .await
                        .map(|output| reads_ruby_version(&output))
                        .unwrap_or(true),
                },
                Err(error) => Mise::Unavailable(format!("{error:#}")),
            };
            this.update(cx, |this, cx| {
                this.mise = mise;
                if this
                    .selected
                    .is_some_and(|selected| selected >= this.installed().len())
                {
                    this.selected = None;
                }
                cx.notify();
            })
            .log_err();
        });
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    fn set_version(&mut self, version: &str, cx: &mut Context<Self>) {
        let text = self.buffer.read(cx).text();
        let edit = version_edit(&text, version);
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
    }

    fn use_selected(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self
            .selected
            .and_then(|selected| self.installed().get(selected))
            .cloned()
        else {
            return;
        };
        self.set_version(&version, cx);
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let count = self.installed().len();
        if count == 0 {
            return;
        }
        self.selected = Some(match self.selected {
            Some(current) => current.saturating_add_signed(offset).min(count - 1),
            None if offset < 0 => count - 1,
            None => 0,
        });
        cx.notify();
    }

    /// Runs mise with `arguments` in a terminal, then reads what mise says
    /// again, and runs `then` once it succeeded.
    fn run_mise(
        &mut self,
        arguments: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let Some(app_root) = self.app_root(cx) else {
            return;
        };
        let label = format!("mise {}", arguments.join(" "));
        let command = match crate::run_in_terminal(
            &self.workspace,
            "mise",
            &arguments,
            app_root,
            label,
            window,
            cx,
        ) {
            Ok(command) => command,
            Err(error) => {
                self.show_error(format!("{error:#}"), cx);
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let result = command.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => then(this, cx),
                    Err(error) => this.show_error(format!("{error:#}"), cx),
                }
                this.load_mise(cx);
            })
            .log_err();
        })
        .detach();
    }

    /// Installs `version` with mise, then makes it the app's when `use_it`
    /// is set.
    fn install(
        &mut self,
        version: String,
        use_it: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let arguments = vec!["install".to_string(), format!("ruby@{version}")];
        self.run_mise(arguments, window, cx, move |this, cx| {
            if use_it {
                this.set_version(&version, cx);
            }
        });
    }

    fn open_install_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Mise::Ready { available, .. } = &self.mise else {
            return;
        };
        if available.is_empty() {
            self.show_error(
                "mise couldn't list the Rubies it can install. Check the network and try again.",
                cx,
            );
            return;
        }
        let initial = available.first().cloned().unwrap_or_default();
        let spec = OptionsSpec {
            id: "rails-ruby-version-install",
            title: "Install Ruby".into(),
            description: "Installs a Ruby with mise, in a terminal, which can take a few minutes."
                .into(),
            run_label: "Install",
            fields: vec![
                OptionField::choice(
                    "version",
                    "Version",
                    "The Ruby release to install, newest first.",
                    available.clone(),
                )
                .initial(initial),
                OptionField::switch(
                    "use",
                    "Use it for this app",
                    "Writes it to .ruby-version once it's installed.",
                    true,
                ),
            ],
            build: Rc::new(|values| {
                Ok(DialogCommand::Insert(format!(
                    "{}\n{}",
                    values.choice("version"),
                    values.switch("use")
                )))
            }),
        };
        let this = cx.weak_entity();
        let insert: options_dialog::InsertHandler = Rc::new(move |built, window, cx| {
            let mut lines = built.lines();
            let Some(version) = lines.next().map(str::to_string) else {
                return;
            };
            let use_it = lines.next() == Some("true");
            this.update(cx, |this, cx| this.install(version, use_it, window, cx))
                .log_err();
        });
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_without_preview(
                        workspace,
                        spec,
                        MISE_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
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
                Button::new("install-ruby", "Install Ruby")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .disabled(!matches!(self.mise, Mise::Ready { .. }))
                    .tooltip(Tooltip::text(
                        "Installs a Ruby with mise, such as a newer one.",
                    ))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_install_dialog(window, cx)),
                    ),
            )
    }

    fn render_notice(&self, index: usize, notice: Notice, cx: &mut Context<Self>) -> AnyElement {
        let (message, action): (String, Option<(String, Vec<String>)>) = match &notice {
            Notice::NotInstalled(version) => (
                format!("mise hasn't installed Ruby {version}."),
                Some((
                    format!("Install {version}"),
                    vec!["install".to_string(), format!("ruby@{version}")],
                )),
            ),
            Notice::NotRead => (
                "mise doesn't read .ruby-version, so it runs another Ruby here.".to_string(),
                Some((
                    "Let mise Read It".to_string(),
                    vec![
                        "settings".to_string(),
                        "add".to_string(),
                        VERSION_FILE_SETTING.to_string(),
                        "ruby".to_string(),
                    ],
                )),
            ),
            Notice::OtherSource {
                version,
                source,
                in_app,
            } => (
                format!("mise runs Ruby {version} here instead, as {source} asks."),
                in_app.then(|| {
                    (
                        format!("Remove Ruby from {source}"),
                        vec![
                            "unuse".to_string(),
                            "--no-prune".to_string(),
                            "ruby".to_string(),
                        ],
                    )
                }),
            ),
        };
        h_flex()
            .gap_2()
            .child(
                Icon::new(IconName::Warning)
                    .size(IconSize::Small)
                    .color(Color::Warning),
            )
            .child(Label::new(message).size(LabelSize::Small))
            .when_some(action, |row, (label, arguments)| {
                row.child(
                    Button::new(("ruby-version-notice", index), label)
                        .label_size(LabelSize::Small)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_mise(arguments.clone(), window, cx, |_, _| {})
                        })),
                )
            })
            .into_any_element()
    }

    fn render_summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = match &self.version {
            Some(version) => format!("This app uses Ruby {}", version.version),
            None => "The file names no Ruby yet. Pick one below.".to_string(),
        };
        let mut summary = v_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(Label::new(title).weight(FontWeight::SEMIBOLD));
        match &self.mise {
            Mise::Loading => {
                summary = summary.child(
                    Label::new("Checking mise…")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                );
            }
            Mise::Unavailable(error) => {
                summary = summary.child(
                    Label::new(format!("mise isn't available: {error}"))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                );
            }
            Mise::Ready {
                rubies, reads_file, ..
            } => {
                let app_root = self.app_root(cx).unwrap_or_default();
                let notices = notices(self.version.as_ref(), rubies, *reads_file, &app_root);
                if notices.is_empty() && self.version.is_some() {
                    summary = summary.child(
                        Label::new("mise has it installed and runs it here.")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    );
                }
                for (index, notice) in notices.into_iter().enumerate() {
                    summary = summary.child(self.render_notice(index, notice, cx));
                }
            }
        }
        summary.into_any_element()
    }

    fn render_installed(&self, index: usize, version: &str, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let in_file = self
            .version
            .as_ref()
            .is_some_and(|current| current.version == version);
        let version_text = version.to_string();
        h_flex()
            .id(("ruby-version", index))
            .flex_none()
            .w_full()
            .px_2()
            .py_0p5()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(version_text.clone())
                        .size(LabelSize::Small)
                        .color(Color::Accent)
                        .buffer_font(cx),
                ),
            )
            .child(if in_file {
                Label::new("This app's")
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .into_any_element()
            } else {
                Button::new(("use-ruby", index), "Use")
                    .label_size(LabelSize::Small)
                    .tooltip(Tooltip::text("Writes it to .ruby-version."))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_version(&version_text, cx)),
                    )
                    .into_any_element()
            })
            .when(selected, |row| row.bg(colors.element_selected))
            .when(!selected, |row| {
                row.hover(|style| style.bg(colors.ghost_element_hover))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.selected = Some(index);
                if event.click_count() >= 2 {
                    this.use_selected(cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for RubyVersionEditor {}

impl Focusable for RubyVersionEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for RubyVersionEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        ".ruby-version".into()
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

impl Render for RubyVersionEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let installed = self.installed().to_vec();
        let rows = installed
            .iter()
            .enumerate()
            .map(|(index, version)| self.render_installed(index, version, cx))
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsRubyVersionEditor")
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(cx.listener(|this, _: &menu::Confirm, _, cx| this.use_selected(cx)))
            .on_action(cx.listener(|this, _: &UseRubyVersion, _, cx| this.use_selected(cx)))
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            .child(self.render_toolbar(cx))
            .child(self.render_summary(cx))
            .when(matches!(self.mise, Mise::Ready { .. }), |this| {
                this.child(
                    h_flex().flex_none().px_2().pt_2().pb_0p5().child(
                        Label::new("Installed with mise")
                            .size(LabelSize::Small)
                            .weight(FontWeight::SEMIBOLD)
                            .color(Color::Muted),
                    ),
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
                            .id("ruby-versions")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when(
                                installed.is_empty() && matches!(self.mise, Mise::Ready { .. }),
                                |list| {
                                    list.child(
                                        div().p_2().child(
                                            Label::new(
                                                "No Rubies yet. Use Install Ruby to add one.",
                                            )
                                            .size(LabelSize::Small)
                                            .color(Color::Muted),
                                        ),
                                    )
                                },
                            ),
                    )
                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn test_file_version() {
        let version = file_version("ruby-4.0.9\n").expect("it has one");
        assert_eq!(version.version, "4.0.9");
        assert!(version.prefixed);
        assert_eq!(version.range, 0..10);
        assert_eq!(
            file_version("\n3.4.2\n").map(|version| version.version),
            Some("3.4.2".to_string())
        );
        assert_eq!(file_version(""), None);
    }

    #[test]
    fn test_version_edit() {
        let text = "ruby-4.0.9\n";
        let (range, new_text) = version_edit(text, "3.4.2");
        let mut edited = text.to_string();
        edited.replace_range(range, &new_text);
        assert_eq!(edited, "ruby-3.4.2\n");
        assert_eq!(version_edit("", "3.4.2"), (0..0, "3.4.2\n".to_string()));
    }

    #[test]
    fn test_mise_versions() {
        let json = r#"[
            {"version": "3.4.2", "installed": true, "active": false},
            {"version": "4.0.10", "installed": true, "active": false},
            {"version": "4.1.0", "installed": true, "active": true,
             "source": {"type": "mise.toml", "path": "/app/mise.toml"}},
            {"version": "3.3.0", "installed": false, "active": false}
        ]"#;
        assert_eq!(
            mise_rubies(json).expect("it reads"),
            MiseRubies {
                installed: vec!["4.1.0".into(), "4.0.10".into(), "3.4.2".into()],
                active: Some(ActiveRuby {
                    version: "4.1.0".into(),
                    source: Some(PathBuf::from("/app/mise.toml")),
                }),
            }
        );
        assert_eq!(
            available_versions("3.4.2\n4.0.10\n4.1.0-preview1\n4.0.9\n4.1-dev\n"),
            vec!["4.0.10", "4.0.9", "3.4.2"]
        );
        assert!(reads_ruby_version("[\"ruby\"]\n"));
        assert!(!reads_ruby_version("[]\n"));
        assert!(reads_ruby_version(""));
    }

    #[test]
    fn test_notices() {
        let file = file_version("ruby-4.0.9\n");
        let rubies = MiseRubies {
            installed: vec!["4.1.0".into()],
            active: Some(ActiveRuby {
                version: "4.1.0".into(),
                source: Some(PathBuf::from("/app/mise.toml")),
            }),
        };
        let app_root = Path::new("/app");
        assert_eq!(
            notices(file.as_ref(), &rubies, true, app_root),
            vec![
                Notice::NotInstalled("4.0.9".into()),
                Notice::OtherSource {
                    version: "4.1.0".into(),
                    source: "mise.toml".into(),
                    in_app: true,
                },
            ]
        );
        assert_eq!(
            notices(file.as_ref(), &rubies, false, app_root),
            vec![Notice::NotInstalled("4.0.9".into()), Notice::NotRead]
        );
        let in_use = MiseRubies {
            installed: vec!["4.0.9".into()],
            active: Some(ActiveRuby {
                version: "4.0.9".into(),
                source: Some(PathBuf::from("/app/.ruby-version")),
            }),
        };
        assert!(notices(file.as_ref(), &in_use, true, app_root).is_empty());
    }
}
