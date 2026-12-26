//! A read-only view of `Gemfile.lock`: the gems Bundler resolved, with their
//! versions, platforms and sources, and what requires each. Bundler writes
//! the lockfile, so the view only shows it.

use std::collections::HashMap;

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, Font, Hsla, KeyContext, MouseButton, MouseDownEvent, Pixels, Render, ScrollHandle,
    Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

actions!(
    gemfile_lock_editor,
    [
        /// Shows the code, with the cursor on the selected gem.
        ShowGemInCode,
        /// Puts the cursor in the search field.
        FocusSearch,
    ]
);

const NAME_COLUMN_WIDTH: Pixels = px(220.);
const VERSION_COLUMN_WIDTH: Pixels = px(110.);
const PLATFORMS_COLUMN_WIDTH: Pixels = px(200.);
const SOURCE_COLUMN_WIDTH: Pixels = px(220.);

/// The platform of a gem whose version names none: one in plain Ruby.
const RUBY_PLATFORM: &str = "ruby";

// The file

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lockfile {
    /// One per gem, in the order the lockfile first lists them.
    pub(crate) gems: Vec<LockedGem>,
    /// The gems the Gemfile asks for, from `DEPENDENCIES`.
    pub(crate) dependencies: Vec<GemfileDependency>,
    pub(crate) platforms: Vec<String>,
    pub(crate) ruby_version: Option<String>,
    pub(crate) bundled_with: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LockedGem {
    pub(crate) name: String,
    pub(crate) version: String,
    /// The platforms the lockfile has a build of the gem for, such as
    /// `ruby` and `arm64-darwin`.
    pub(crate) platforms: Vec<String>,
    pub(crate) source: GemSource,
    /// The names of the gems it depends on.
    pub(crate) dependencies: Vec<String>,
    /// The names of the gems that depend on it.
    pub(crate) required_by: Vec<String>,
    /// Whether the Gemfile asks for it.
    pub(crate) direct: bool,
    /// Where its first spec line starts.
    pub(crate) start: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceKind {
    Rubygems,
    Git,
    Path,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GemSource {
    pub(crate) kind: SourceKind,
    pub(crate) remote: String,
    pub(crate) revision: Option<String>,
    /// The branch, tag or ref a git source follows.
    pub(crate) reference: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GemfileDependency {
    pub(crate) name: String,
    pub(crate) requirement: Option<String>,
    /// Whether it comes from a git or path source, which `!` marks.
    pub(crate) pinned: bool,
}

impl GemSource {
    fn new(kind: SourceKind) -> Self {
        Self {
            kind,
            remote: String::new(),
            revision: None,
            reference: None,
        }
    }

    /// The source as the view shows it: the host of a gem server, a git
    /// repository with its short revision, or a path.
    pub(crate) fn label(&self) -> String {
        match self.kind {
            SourceKind::Rubygems => strip_scheme(&self.remote).trim_end_matches('/').to_string(),
            SourceKind::Git => {
                let repository = strip_scheme(&self.remote);
                let repository = repository
                    .strip_suffix(".git")
                    .unwrap_or(repository)
                    .trim_end_matches('/');
                let mut label = repository.to_string();
                if let Some(revision) = &self.revision {
                    label.push_str(" @ ");
                    label.extend(revision.chars().take(7));
                }
                if let Some(reference) = &self.reference {
                    label.push_str(&format!(" ({reference})"));
                }
                label
            }
            SourceKind::Path => format!("{} (path)", self.remote),
        }
    }
}

fn strip_scheme(remote: &str) -> &str {
    remote
        .split_once("://")
        .map(|(_, rest)| rest)
        .or_else(|| remote.strip_prefix("git@"))
        .unwrap_or(remote)
}

/// The name and what's in the parentheses of `name (text)`, or the name
/// alone when there are none.
fn split_name(text: &str) -> (&str, Option<&str>) {
    match text.split_once(" (") {
        Some((name, rest)) => (
            name.trim(),
            Some(rest.strip_suffix(')').unwrap_or(rest).trim()),
        ),
        None => (text.trim(), None),
    }
}

enum Section {
    Source(GemSource),
    Platforms,
    Dependencies,
    RubyVersion,
    BundledWith,
    Other,
}

pub(crate) fn parse_lockfile(text: &str) -> Lockfile {
    let mut lockfile = Lockfile::default();
    let mut gem_indexes = HashMap::<String, usize>::new();
    let mut section = Section::Other;
    // The gem whose dependencies the lines at six spaces list.
    let mut current_gem = None;
    let mut offset = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end();
        let content = line.trim_start();
        if content.is_empty() {
            continue;
        }
        let indent = line.len() - content.len();
        if indent == 0 {
            section = match content {
                "GEM" | "PLUGIN SOURCE" => Section::Source(GemSource::new(SourceKind::Rubygems)),
                "GIT" => Section::Source(GemSource::new(SourceKind::Git)),
                "PATH" => Section::Source(GemSource::new(SourceKind::Path)),
                "PLATFORMS" => Section::Platforms,
                "DEPENDENCIES" => Section::Dependencies,
                "RUBY VERSION" => Section::RubyVersion,
                "BUNDLED WITH" => Section::BundledWith,
                _ => Section::Other,
            };
            current_gem = None;
            continue;
        }
        match &mut section {
            Section::Source(source) => {
                if indent <= 2 {
                    current_gem = None;
                    if let Some((key, value)) = content.split_once(':') {
                        let value = value.trim().to_string();
                        match key {
                            "remote" => source.remote = value,
                            "revision" => source.revision = Some(value),
                            "branch" | "tag" | "ref" => source.reference = Some(value),
                            _ => {}
                        }
                    }
                } else if indent <= 4 {
                    let (name, Some(full_version)) = split_name(content) else {
                        current_gem = None;
                        continue;
                    };
                    let (version, platform) = full_version
                        .split_once('-')
                        .unwrap_or((full_version, RUBY_PLATFORM));
                    let index = *gem_indexes.entry(name.to_string()).or_insert_with(|| {
                        lockfile.gems.push(LockedGem {
                            name: name.to_string(),
                            version: version.to_string(),
                            platforms: Vec::new(),
                            source: source.clone(),
                            dependencies: Vec::new(),
                            required_by: Vec::new(),
                            direct: false,
                            start: line_start + indent,
                        });
                        lockfile.gems.len() - 1
                    });
                    if let Some(gem) = lockfile.gems.get_mut(index)
                        && !gem.platforms.iter().any(|known| known == platform)
                    {
                        gem.platforms.push(platform.to_string());
                    }
                    current_gem = Some(index);
                } else if let Some(gem) = current_gem.and_then(|index| lockfile.gems.get_mut(index))
                {
                    let (name, _) = split_name(content);
                    if !gem.dependencies.iter().any(|known| known == name) {
                        gem.dependencies.push(name.to_string());
                    }
                }
            }
            Section::Platforms => lockfile.platforms.push(content.to_string()),
            Section::Dependencies => {
                let pinned = content.ends_with('!');
                let (name, requirement) = split_name(content.trim_end_matches('!'));
                lockfile.dependencies.push(GemfileDependency {
                    name: name.to_string(),
                    requirement: requirement.map(str::to_string),
                    pinned,
                });
            }
            Section::RubyVersion => {
                lockfile.ruby_version =
                    Some(content.strip_prefix("ruby ").unwrap_or(content).to_string());
            }
            Section::BundledWith => lockfile.bundled_with = Some(content.to_string()),
            Section::Other => {}
        }
    }

    let mut required_by = HashMap::<String, Vec<String>>::new();
    for gem in &lockfile.gems {
        for dependency in &gem.dependencies {
            required_by
                .entry(dependency.clone())
                .or_default()
                .push(gem.name.clone());
        }
    }
    for gem in &mut lockfile.gems {
        gem.required_by = required_by.remove(&gem.name).unwrap_or_default();
        gem.direct = lockfile
            .dependencies
            .iter()
            .any(|dependency| dependency.name == gem.name);
    }
    lockfile
}

impl Lockfile {
    fn gem_index(&self, name: &str) -> Option<usize> {
        self.gems.iter().position(|gem| gem.name == name)
    }

    fn dependency(&self, name: &str) -> Option<&GemfileDependency> {
        self.dependencies
            .iter()
            .find(|dependency| dependency.name == name)
    }
}

// Opening the view

pub(crate) struct GemfileLockVisualEditor;

impl VisualEditorProvider for GemfileLockVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_gemfile_lock_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| GemfileLockView::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<GemfileLockView>()?
            .read(cx)
            .selected_point(cx)
    }
}

pub(crate) fn is_gemfile_lock_path(path: &str) -> bool {
    path == "Gemfile.lock" || path.ends_with("/Gemfile.lock")
}

// The view

pub(crate) struct GemfileLockView {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    search: Entity<InputField>,
    lockfile: Lockfile,
    /// The selected gem, by index.
    selected: Option<usize>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl GemfileLockView {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(cx),
            BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                cx.emit(ItemEvent::UpdateTab);
            }
            _ => {}
        });
        let search = cx.new(|cx| InputField::new(window, cx, "Search gems…"));
        let search_subscription = {
            let this = cx.weak_entity();
            let editor = search.read(cx).editor().clone();
            editor.subscribe(
                Box::new(move |event, _, cx| {
                    if event == ErasedEditorEvent::BufferEdited {
                        this.update(cx, |this, cx| this.search_changed(cx))
                            .log_err();
                    }
                }),
                window,
                cx,
            )
        };
        let mut this = Self {
            workspace,
            project,
            buffer,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            search,
            lockfile: Lockfile::default(),
            selected: None,
            context_menu: None,
            _subscriptions: vec![subscription, search_subscription],
        };
        this.reparse(cx);
        this
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        self.lockfile = parse_lockfile(&self.buffer.read(cx).text());
        if self
            .selected
            .is_some_and(|selected| selected >= self.lockfile.gems.len())
        {
            self.selected = None;
        }
        cx.notify();
    }

    /// The gems the search shows, by index.
    fn shown_gems(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).text(cx).trim().to_lowercase();
        self.lockfile
            .gems
            .iter()
            .enumerate()
            .filter(|(_, gem)| gem.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    /// Keeps the selection on a shown gem, or on none.
    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown_gems(cx);
        if self
            .selected
            .is_some_and(|selected| !shown.contains(&selected))
        {
            self.selected = None;
        }
        self.scroll_handle.set_offset(gpui::Point::default());
        cx.notify();
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.selected = index;
        if let Some(index) = index
            && let Some(position) = self.shown_gems(cx).iter().position(|shown| *shown == index)
        {
            self.scroll_handle.scroll_to_item(position);
        }
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let shown = self.shown_gems(cx);
        let Some(last) = shown.len().checked_sub(1) else {
            return;
        };
        let position = match self
            .selected
            .and_then(|selected| shown.iter().position(|index| *index == selected))
        {
            Some(current) => current.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        };
        self.select(shown.get(position).copied(), cx);
    }

    /// Selects the gem named `name`, as a link to it does, clearing a search
    /// that hides it.
    fn go_to_gem(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.lockfile.gem_index(name) else {
            return;
        };
        if !self.shown_gems(cx).contains(&index) {
            let editor = self.search.read(cx).editor().clone();
            editor.set_text("", window, cx);
        }
        window.focus(&self.focus_handle, cx);
        self.select(Some(index), cx);
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.search.read(cx).editor().clone();
        window.focus(&editor.focus_handle(cx), cx);
        editor.select_all(window, cx);
    }

    /// Clears the search and gives the focus back to the gems, or else lets
    /// Escape do what it does around the view.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search_focused = self.search.focus_handle(cx).contains_focused(window, cx);
        if self.search.read(cx).is_empty(cx) && !search_focused {
            cx.propagate();
            return;
        }
        let editor = self.search.read(cx).editor().clone();
        editor.set_text("", window, cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let gem = self.lockfile.gems.get(self.selected?)?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(gem.start.min(snapshot.len())))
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
                .action("Show in Code", ShowGemInCode.boxed_clone())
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

    fn muted(text: impl Into<SharedString>) -> Label {
        Label::new(text).size(LabelSize::Small).color(Color::Muted)
    }

    fn cell(width: Option<Pixels>, child: impl IntoElement) -> Div {
        let cell = div().min_w_0().overflow_x_hidden().px_2().child(child);
        match width {
            Some(width) => cell.w(width).flex_none(),
            None => cell.flex_1(),
        }
    }

    fn header_row(cells: &[(Option<Pixels>, &'static str)], border: Hsla) -> Div {
        h_flex()
            .w_full()
            .py_0p5()
            .border_b_1()
            .border_color(border)
            .children(
                cells
                    .iter()
                    .map(|(width, title)| Self::cell(*width, Self::muted(*title))),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(div().flex_1().min_w_0().child(self.search.clone()))
    }

    fn render_summary(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.lockfile.gems.len();
        let mut parts = vec![
            format!("{count} {}", if count == 1 { "gem" } else { "gems" }),
            format!("{} in the Gemfile", self.lockfile.dependencies.len()),
        ];
        if let Some(ruby_version) = &self.lockfile.ruby_version {
            parts.push(format!("Ruby {ruby_version}"));
        }
        if let Some(bundled_with) = &self.lockfile.bundled_with {
            parts.push(format!("Bundler {bundled_with}"));
        }
        if !self.lockfile.platforms.is_empty() {
            parts.push(format!("platforms {}", self.lockfile.platforms.join(", ")));
        }
        h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().colors().border_variant)
            .child(Self::muted(parts.join(" · ")))
    }

    fn gem_link(id: SharedString, name: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let target = name.to_string();
        Button::new(id, name.to_string())
            .label_size(LabelSize::Small)
            .color(Color::Accent)
            .tooltip(Tooltip::text(format!("Shows {name}")))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_gem(&target, window, cx)))
    }

    fn render_gem(&self, index: usize, gem: &LockedGem, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let pure_ruby = gem
            .platforms
            .iter()
            .all(|platform| platform == RUBY_PLATFORM);
        let platforms = gem.platforms.join(", ");
        let platforms_cell = Self::cell(
            Some(PLATFORMS_COLUMN_WIDTH),
            Label::new(platforms.clone())
                .size(LabelSize::Small)
                .color(if pure_ruby {
                    Color::Muted
                } else {
                    Color::Default
                })
                .buffer_font(cx)
                .truncate(),
        )
        .id(SharedString::from(format!(
            "gemfile-lock-platforms-{index}"
        )))
        .when(gem.platforms.len() > 1, |cell| {
            cell.tooltip(Tooltip::text(platforms))
        });
        let mut required_by = h_flex().gap_1();
        if gem.direct {
            let requirement = self
                .lockfile
                .dependency(&gem.name)
                .and_then(|dependency| dependency.requirement.clone());
            required_by = required_by.child(
                Label::new(match requirement {
                    Some(requirement) => format!("Gemfile ({requirement})"),
                    None => "Gemfile".to_string(),
                })
                .size(LabelSize::Small),
            );
        }
        for (position, name) in gem.required_by.iter().enumerate() {
            required_by = required_by.child(Self::gem_link(
                SharedString::from(format!("gemfile-lock-required-by-{index}-{position}")),
                name,
                cx,
            ));
        }
        h_flex()
            .id(("gemfile-lock-gem", index))
            .flex_none()
            .w_full()
            .py_0p5()
            .when(selected, |row| row.bg(colors.element_selected))
            .when(!selected, |row| {
                row.hover(|style| style.bg(colors.ghost_element_hover))
            })
            .child(Self::cell(
                Some(NAME_COLUMN_WIDTH),
                Label::new(gem.name.clone())
                    .size(LabelSize::Small)
                    .color(if gem.direct {
                        Color::Accent
                    } else {
                        Color::Default
                    })
                    .buffer_font(cx)
                    .truncate(),
            ))
            .child(Self::cell(
                Some(VERSION_COLUMN_WIDTH),
                Label::new(gem.version.clone())
                    .size(LabelSize::Small)
                    .buffer_font(cx)
                    .truncate(),
            ))
            .child(platforms_cell)
            .child(Self::cell(
                Some(SOURCE_COLUMN_WIDTH),
                Self::muted(gem.source.label()).truncate(),
            ))
            .child(Self::cell(None, required_by))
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
                    this.show_in_code(window, cx);
                }
            }))
            .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for GemfileLockView {}

impl Focusable for GemfileLockView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for GemfileLockView {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        "Gemfile.lock".into()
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

impl Render for GemfileLockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsGemfileLockView");
        // Enter shows the selected gem only while nothing is being typed.
        if !self.search.focus_handle(cx).contains_focused(window, cx) {
            key_context.add("not_editing");
        }
        let shown = self.shown_gems(cx);
        let message = if self.lockfile.gems.is_empty() {
            Some("The lockfile has no gems yet.")
        } else if shown.is_empty() {
            Some("No gems match the search.")
        } else {
            None
        };
        let rows = shown
            .iter()
            .filter_map(|index| Some((*index, self.lockfile.gems.get(*index)?.clone())))
            .map(|(index, gem)| self.render_gem(index, &gem, cx))
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context(key_context)
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| this.cancel(window, cx)))
            .on_action(
                cx.listener(|this, _: &ShowGemInCode, window, cx| this.show_in_code(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FocusSearch, window, cx| this.focus_search(window, cx)),
            )
            .child(self.render_toolbar(cx))
            .when(!self.lockfile.gems.is_empty(), |view| {
                view.child(Self::header_row(
                    &[
                        (Some(NAME_COLUMN_WIDTH), "Gem"),
                        (Some(VERSION_COLUMN_WIDTH), "Version"),
                        (Some(PLATFORMS_COLUMN_WIDTH), "Platforms"),
                        (Some(SOURCE_COLUMN_WIDTH), "Source"),
                        (None, "Required by"),
                    ],
                    colors.border_variant,
                ))
            })
            // The scrollbar goes on a wrapper rather than on the list: on the
            // list it would scroll with the rows and count toward their height.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("gemfile-lock-gems")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when_some(message, |list, message| {
                                list.child(div().p_2().child(Self::muted(message)))
                            }),
                    )
                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
            )
            .child(self.render_summary(cx))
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

    const LOCKFILE: &str = "GIT
  remote: https://github.com/rails/solid_queue.git
  revision: 5e2c1f0a9b8d7c6e5f4a3b2c1d0e9f8a7b6c5d4e
  branch: main
  specs:
    solid_queue (1.8.0)
      activejob (>= 7.1)
      fugit (~> 1.11)

PATH
  remote: engines/billing
  specs:
    billing (0.1.0)
      activejob

GEM
  remote: https://rubygems.org/
  specs:
    activejob (8.1.4.1)
      activesupport (= 8.1.4.1)
      globalid (>= 0.3.6)
    activesupport (8.1.4.1)
      concurrent-ruby (~> 1.0, >= 1.3.1)
    concurrent-ruby (1.3.8)
    fugit (1.14.0)
      concurrent-ruby (~> 1.0)
    globalid (1.5.0)
      activesupport (>= 6.1)
    mini_portile2 (2.8.9)
    nokogiri (1.19.7)
      mini_portile2 (~> 2.8.2)
      racc (~> 1.4)
    nokogiri (1.19.7-arm64-darwin)
      racc (~> 1.4)
    nokogiri (1.19.7-x86_64-linux-gnu)
      racc (~> 1.4)
    racc (1.8.1)

PLATFORMS
  arm64-darwin-24
  ruby
  x86_64-linux-gnu

DEPENDENCIES
  activejob (~> 8.1.4)
  billing!
  nokogiri (>= 1.15)
  solid_queue!
  tzinfo-data

CHECKSUMS
  activejob (8.1.4.1) sha256=82c4c9311ea1016d5f7f134a0c5f9b6527cad5a6237f5f3f60aa17984ef36229
  nokogiri (1.19.7-arm64-darwin) sha256=f27d7f25f4873fbc3aa35a2cc2fb680c98555fec1925348da439d0869d541142

RUBY VERSION
   ruby 3.4.1p0

BUNDLED WITH
   2.6.2
";

    fn gem<'a>(lockfile: &'a Lockfile, name: &str) -> &'a LockedGem {
        let index = lockfile.gem_index(name);
        assert!(index.is_some(), "no gem named {name}");
        &lockfile.gems[index.unwrap_or_default()]
    }

    #[test]
    fn test_parse_lockfile() {
        let lockfile = parse_lockfile(LOCKFILE);
        let names = lockfile
            .gems
            .iter()
            .map(|gem| gem.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                "solid_queue",
                "billing",
                "activejob",
                "activesupport",
                "concurrent-ruby",
                "fugit",
                "globalid",
                "mini_portile2",
                "nokogiri",
                "racc",
            ]
        );
        assert_eq!(
            lockfile.platforms,
            vec!["arm64-darwin-24", "ruby", "x86_64-linux-gnu"]
        );
        assert_eq!(lockfile.ruby_version.as_deref(), Some("3.4.1p0"));
        assert_eq!(lockfile.bundled_with.as_deref(), Some("2.6.2"));
        assert_eq!(
            lockfile.dependencies,
            vec![
                GemfileDependency {
                    name: "activejob".to_string(),
                    requirement: Some("~> 8.1.4".to_string()),
                    pinned: false,
                },
                GemfileDependency {
                    name: "billing".to_string(),
                    requirement: None,
                    pinned: true,
                },
                GemfileDependency {
                    name: "nokogiri".to_string(),
                    requirement: Some(">= 1.15".to_string()),
                    pinned: false,
                },
                GemfileDependency {
                    name: "solid_queue".to_string(),
                    requirement: None,
                    pinned: true,
                },
                GemfileDependency {
                    name: "tzinfo-data".to_string(),
                    requirement: None,
                    pinned: false,
                },
            ]
        );

        let solid_queue = gem(&lockfile, "solid_queue");
        assert_eq!(solid_queue.version, "1.8.0");
        assert_eq!(solid_queue.source.kind, SourceKind::Git);
        assert_eq!(solid_queue.source.reference.as_deref(), Some("main"));
        assert_eq!(
            solid_queue.source.label(),
            "github.com/rails/solid_queue @ 5e2c1f0 (main)"
        );
        assert_eq!(solid_queue.dependencies, vec!["activejob", "fugit"]);

        let billing = gem(&lockfile, "billing");
        assert_eq!(billing.source.kind, SourceKind::Path);
        assert_eq!(billing.source.label(), "engines/billing (path)");

        let activesupport = gem(&lockfile, "activesupport");
        assert_eq!(activesupport.version, "8.1.4.1");
        assert_eq!(activesupport.platforms, vec!["ruby"]);
        assert_eq!(activesupport.source.label(), "rubygems.org");
        assert_eq!(activesupport.dependencies, vec!["concurrent-ruby"]);
        assert_eq!(
            &LOCKFILE[activesupport.start..activesupport.start + 13],
            "activesupport"
        );

        let nokogiri = gem(&lockfile, "nokogiri");
        assert_eq!(nokogiri.version, "1.19.7");
        assert_eq!(
            nokogiri.platforms,
            vec!["ruby", "arm64-darwin", "x86_64-linux-gnu"]
        );
        assert_eq!(nokogiri.dependencies, vec!["mini_portile2", "racc"]);
        assert_eq!(
            &LOCKFILE[nokogiri.start..nokogiri.start + 17],
            "nokogiri (1.19.7)"
        );
    }

    #[test]
    fn test_required_by() {
        let lockfile = parse_lockfile(LOCKFILE);
        let activejob = gem(&lockfile, "activejob");
        assert!(activejob.direct);
        assert_eq!(activejob.required_by, vec!["solid_queue", "billing"]);

        let activesupport = gem(&lockfile, "activesupport");
        assert!(!activesupport.direct);
        assert_eq!(activesupport.required_by, vec!["activejob", "globalid"]);

        // Its three platforms' specs each depend on racc, which counts once.
        assert_eq!(gem(&lockfile, "racc").required_by, vec!["nokogiri"]);
        assert_eq!(
            gem(&lockfile, "concurrent-ruby").required_by,
            vec!["activesupport", "fugit"]
        );

        let solid_queue = gem(&lockfile, "solid_queue");
        assert!(solid_queue.direct);
        assert!(solid_queue.required_by.is_empty());
        assert!(gem(&lockfile, "billing").direct);
        assert!(!gem(&lockfile, "fugit").direct);
    }

    #[test]
    fn test_parse_empty_lockfile() {
        assert_eq!(parse_lockfile(""), Lockfile::default());
    }

    #[test]
    fn test_is_gemfile_lock_path() {
        assert!(is_gemfile_lock_path("Gemfile.lock"));
        assert!(is_gemfile_lock_path("blog/Gemfile.lock"));
        assert!(!is_gemfile_lock_path("Gemfile"));
        assert!(!is_gemfile_lock_path("gems.locked"));
        assert!(!is_gemfile_lock_path("MyGemfile.lock"));
    }
}
