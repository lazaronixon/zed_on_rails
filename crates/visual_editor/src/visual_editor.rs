//! Opens a file that has a visual editor, such as a Rails routes file, in
//! that editor, and lets its tab switch between the visual editor and the
//! code with the Visual and Code switch at the top of the tab.
//!
//! Showing the visual editor puts it in the code editor's place in
//! the pane, and keeps the code editor, with its scroll position and
//! selections, until the code shows again. Both edit the same buffer, so
//! changes and undo history carry over.

use std::rc::Rc;

use collections::HashMap;
use editor::Editor;
use editor::{SelectionEffects, scroll::Autoscroll};
use gpui::{
    AnyWeakView, App, Context, Entity, EntityId, EventEmitter, Font, Global, WeakEntity, Window,
    actions,
};
use language::{Buffer, HighlightedText, Point};
use project::Project;
use settings::Settings as _;
use theme_settings::ThemeSettings;
use ui::{
    ToggleButtonGroup, ToggleButtonGroupSize, ToggleButtonGroupStyle, ToggleButtonSimple,
    prelude::*,
};
use util::ResultExt as _;
use workspace::{
    ItemHandle, Pane, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, Workspace,
};

actions!(
    visual_editor,
    [
        /// Switches the active file between its visual editor and its code, for files
        /// that have a visual editor, such as a Rails routes file.
        Toggle
    ]
);

/// A kind of file with a visual editor, such as a Rails routes file.
pub trait VisualEditorProvider: 'static {
    /// Whether it has a visual editor for the file `buffer` holds.
    fn handles(&self, buffer: &Buffer, cx: &App) -> bool;

    /// The visual editor of `buffer`, which shows in place of its code.
    fn build(
        &self,
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Box<dyn ItemHandle>;

    /// Where the code should show the selection of `visual`, one of its
    /// visual editors, when the tab switches to the code.
    fn code_point(&self, _visual: &dyn ItemHandle, _cx: &App) -> Option<Point> {
        None
    }

    /// The name of its visual editor on the switch beside Code.
    fn label(&self) -> &'static str {
        "Visual"
    }
}

#[derive(Default)]
struct VisualEditors {
    providers: Vec<Rc<dyn VisualEditorProvider>>,
    /// The code editor each visual editor took the place of, by the visual
    /// editor's item id, kept until the code shows again.
    replaced_code: HashMap<EntityId, ReplacedCode>,
    /// The code editors whose code was asked for, which stay code when they
    /// are added to a pane again, as when they move to another pane.
    showing_code: HashMap<EntityId, WeakEntity<Editor>>,
}

struct ReplacedCode {
    visual: AnyWeakView,
    editor: Entity<Editor>,
    provider: Rc<dyn VisualEditorProvider>,
}

impl Global for VisualEditors {}

impl VisualEditors {
    /// Lets go of the code editors whose visual editor or tab was closed.
    fn forget_closed(&mut self) {
        self.replaced_code
            .retain(|_, replaced| replaced.visual.upgrade().is_some());
        self.showing_code
            .retain(|_, editor| editor.upgrade().is_some());
    }
}

pub fn init(cx: &mut App) {
    cx.default_global::<VisualEditors>();
    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        workspace.register_action(|workspace, _: &Toggle, window, cx| {
            let Some(item) = workspace.active_pane().read(cx).active_item() else {
                return;
            };
            if is_visual_editor(item.item_id(), cx) {
                show_code(workspace, item.item_id(), window, cx);
            } else if let Some(editor) = item.act_as::<Editor>(cx)
                && has_visual_editor(editor.read(cx), cx)
            {
                show_visual(workspace, &editor, window, cx);
            } else {
                workspace.show_error("This file has no visual editor.".to_string(), cx);
            }
        });
        let Some(window) = window else {
            return;
        };
        // A file with a visual editor opens in it.
        cx.subscribe_in(
            &cx.entity(),
            window,
            |_, _, event: &workspace::Event, window, cx| {
                let workspace::Event::ItemAdded { item } = event else {
                    return;
                };
                let Some(editor) = item.downcast::<Editor>() else {
                    return;
                };
                let opens_in_visual = has_visual_editor(editor.read(cx), cx)
                    && !cx.try_global::<VisualEditors>().is_some_and(|editors| {
                        editors.showing_code.contains_key(&editor.entity_id())
                    });
                if !opens_in_visual {
                    return;
                }
                // The pane that added it is still being updated.
                let workspace = cx.weak_entity();
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            show_visual(workspace, &editor, window, cx);
                        })
                        .log_err();
                });
            },
        )
        .detach();
    })
    .detach();
}

/// Adds a kind of file with a visual editor.
pub fn register(provider: impl VisualEditorProvider, cx: &mut App) {
    cx.default_global::<VisualEditors>()
        .providers
        .push(Rc::new(provider));
}

fn provider_for(editor: &Editor, cx: &App) -> Option<Rc<dyn VisualEditorProvider>> {
    let buffer = editor.buffer().read(cx).as_singleton()?;
    let buffer = buffer.read(cx);
    cx.try_global::<VisualEditors>()?
        .providers
        .iter()
        .find(|provider| provider.handles(buffer, cx))
        .cloned()
}

/// Whether the file `editor` shows has a visual editor.
pub fn has_visual_editor(editor: &Editor, cx: &App) -> bool {
    provider_for(editor, cx).is_some()
}

/// Whether the item `item_id` is a visual editor showing in place of code.
pub fn is_visual_editor(item_id: EntityId, cx: &App) -> bool {
    cx.try_global::<VisualEditors>()
        .is_some_and(|editors| editors.replaced_code.contains_key(&item_id))
}

/// Shows the visual editor of the file `editor` shows in its place, and
/// returns it. `None` when the file has no visual editor or `editor` isn't
/// in a pane.
pub fn show_visual(
    workspace: &mut Workspace,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Option<Box<dyn ItemHandle>> {
    let provider = provider_for(editor.read(cx), cx)?;
    let buffer = editor.read(cx).buffer().read(cx).as_singleton()?;
    let pane = workspace.pane_for(editor)?;
    let visual = provider.build(workspace, buffer, window, cx);
    let editors = cx.default_global::<VisualEditors>();
    editors.forget_closed();
    editors.showing_code.remove(&editor.entity_id());
    editors.replaced_code.insert(
        visual.item_id(),
        ReplacedCode {
            visual: visual.to_any_view().downgrade(),
            editor: editor.clone(),
            provider,
        },
    );
    replace_item(&pane, editor.item_id(), visual.boxed_clone(), window, cx);
    Some(visual)
}

/// Shows the code the visual editor `visual_id` took the place of in its
/// place, with the cursor where the visual editor's selection is, and returns the
/// code's editor.
pub fn show_code(
    workspace: &mut Workspace,
    visual_id: EntityId,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Option<Entity<Editor>> {
    let (pane, visual) = workspace.panes().iter().find_map(|pane| {
        let visual = pane
            .read(cx)
            .items()
            .find(|item| item.item_id() == visual_id)?
            .boxed_clone();
        Some((pane.clone(), visual))
    })?;
    let editors = cx.default_global::<VisualEditors>();
    let replaced = editors.replaced_code.remove(&visual_id)?;
    editors
        .showing_code
        .insert(replaced.editor.entity_id(), replaced.editor.downgrade());
    let point = replaced.provider.code_point(visual.as_ref(), cx);
    replace_item(
        &pane,
        visual_id,
        Box::new(replaced.editor.clone()),
        window,
        cx,
    );
    if let Some(point) = point {
        replaced.editor.update(cx, |editor, cx| {
            editor.change_selections(
                SelectionEffects::scroll(Autoscroll::center()),
                window,
                cx,
                |selections| selections.select_ranges([point..point]),
            );
        });
    }
    Some(replaced.editor)
}

/// Shows the code in place of the visual editor `visual_id` once the update
/// in progress is over, since taking a view out of its pane updates it.
pub fn show_code_deferred(
    workspace: WeakEntity<Workspace>,
    visual_id: EntityId,
    window: &mut Window,
    cx: &mut App,
) {
    window.defer(cx, move |window, cx| {
        workspace
            .update(cx, |workspace, cx| {
                show_code(workspace, visual_id, window, cx);
            })
            .log_err();
    });
}

/// The breadcrumb of a visual editor of `buffer`: the file's path, as the
/// code editor shows it, so it stays put when the tab switches between the
/// visual editor and the code.
pub fn file_breadcrumbs(
    buffer: &Entity<Buffer>,
    project: &Entity<Project>,
    cx: &App,
) -> Option<(Vec<HighlightedText>, Option<Font>)> {
    let include_root = project.read(cx).visible_worktrees(cx).count() > 1;
    let path = buffer
        .read(cx)
        .snapshot()
        .resolve_file_path(include_root, cx)?;
    let font = ThemeSettings::get_global(cx).buffer_font.clone();
    Some((
        vec![HighlightedText {
            text: path.into(),
            highlights: Vec::new(),
        }],
        Some(font),
    ))
}

/// Puts `item` in the place of the item `replaced_id` in `pane`, focused.
fn replace_item(
    pane: &Entity<Pane>,
    replaced_id: EntityId,
    item: Box<dyn ItemHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    pane.update(cx, |pane, cx| {
        let index = pane.items().position(|item| item.item_id() == replaced_id);
        pane.add_item(item, true, true, index, window, cx);
        pane.remove_item(replaced_id, false, false, window, cx);
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Showing {
    Visual,
    Code,
}

/// The Visual and Code switch at the top of a tab whose file has a visual
/// editor.
pub struct VisualEditorSwitch {
    workspace: WeakEntity<Workspace>,
    active_item: Option<(Showing, Box<dyn ItemHandle>)>,
    visual_label: &'static str,
}

impl VisualEditorSwitch {
    pub fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self {
            workspace,
            active_item: None,
            visual_label: "Visual",
        }
    }

    /// Shows the visual editor or the code of the file in the active tab. It takes
    /// the switch as a weak handle and only reads it, because swapping the
    /// pane's items tells the switch the active item changed, which updates
    /// it.
    fn switch_to(this: &WeakEntity<Self>, showing: Showing, window: &mut Window, cx: &mut App) {
        let Ok(Some((workspace, item))) = this.read_with(cx, |this, _| {
            let (current, item) = this.active_item.as_ref()?;
            (*current != showing).then(|| (this.workspace.clone(), item.boxed_clone()))
        }) else {
            return;
        };
        workspace
            .update(cx, |workspace, cx| match showing {
                Showing::Code => {
                    show_code(workspace, item.item_id(), window, cx);
                }
                Showing::Visual => {
                    if let Some(editor) = item.act_as::<Editor>(cx) {
                        show_visual(workspace, &editor, window, cx);
                    }
                }
            })
            .log_err();
    }
}

impl EventEmitter<ToolbarItemEvent> for VisualEditorSwitch {}

impl ToolbarItemView for VisualEditorSwitch {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        cx.default_global::<VisualEditors>().forget_closed();
        let active = active_pane_item.and_then(|item| {
            if let Some(replaced) = cx
                .try_global::<VisualEditors>()
                .and_then(|editors| editors.replaced_code.get(&item.item_id()))
            {
                return Some((
                    Showing::Visual,
                    item.boxed_clone(),
                    replaced.provider.label(),
                ));
            }
            let editor = item.act_as::<Editor>(cx)?;
            let provider = provider_for(editor.read(cx), cx)?;
            Some((Showing::Code, item.boxed_clone(), provider.label()))
        });
        self.active_item = active.map(|(showing, item, label)| {
            self.visual_label = label;
            (showing, item)
        });
        cx.notify();
        if self.active_item.is_some() {
            ToolbarItemLocation::PrimaryLeft
        } else {
            ToolbarItemLocation::Hidden
        }
    }
}

impl Render for VisualEditorSwitch {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((showing, _)) = &self.active_item else {
            return div().into_any_element();
        };
        let selected_index = match showing {
            Showing::Visual => 0,
            Showing::Code => 1,
        };
        let this = cx.weak_entity();
        let button = |label: &'static str, showing: Showing| {
            let this = this.clone();
            ToggleButtonSimple::new(label, move |_, window, cx| {
                Self::switch_to(&this, showing, window, cx);
            })
            .tooltip(move |_window, cx| {
                ui::Tooltip::for_action(format!("Show {label}"), &Toggle, cx)
            })
        };
        // The file's path follows in the same toolbar row, as far from the
        // switch as the toolbar keeps it from the tab's edge.
        div()
            .pr(DynamicSpacing::Base08.rems(cx))
            .child(
                ToggleButtonGroup::single_row(
                    "visual-editor-switch",
                    [
                        button(self.visual_label, Showing::Visual),
                        button("Code", Showing::Code),
                    ],
                )
                .style(ToggleButtonGroupStyle::Filled)
                .size(ToggleButtonGroupSize::Default)
                .auto_width()
                .selected_index(selected_index),
            )
            .into_any_element()
    }
}
