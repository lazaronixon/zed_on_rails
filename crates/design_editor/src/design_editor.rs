//! Opens a file that has a design editor, such as a Rails routes file, in
//! that editor, and lets its tab switch between the design and the code with
//! the Design and Code switch at the top of the tab.
//!
//! Showing the design puts the design editor in the code editor's place in
//! the pane, and keeps the code editor, with its scroll position and
//! selections, until the code shows again. Both edit the same buffer, so
//! changes and undo history carry over.

use std::rc::Rc;

use collections::HashMap;
use editor::Editor;
use editor::{SelectionEffects, scroll::Autoscroll};
use gpui::{
    AnyWeakView, App, Context, Entity, EntityId, EventEmitter, Global, WeakEntity, Window, actions,
};
use language::{Buffer, Point};
use ui::{ToggleButtonGroup, ToggleButtonGroupSize, ToggleButtonSimple, prelude::*};
use util::ResultExt as _;
use workspace::{
    ItemHandle, Pane, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, Workspace,
};

actions!(
    design_editor,
    [
        /// Switches the active file between its design and its code, for files
        /// that have a design editor, such as a Rails routes file.
        Toggle
    ]
);

/// A kind of file with a design editor, such as a Rails routes file.
pub trait DesignEditorProvider: 'static {
    /// Whether it has a design editor for the file `buffer` holds.
    fn handles(&self, buffer: &Buffer, cx: &App) -> bool;

    /// The design editor of `buffer`, which shows in place of its code.
    fn build(
        &self,
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Box<dyn ItemHandle>;

    /// Where the code should show the selection of `design`, one of its
    /// design editors, when the tab switches to the code.
    fn code_point(&self, _design: &dyn ItemHandle, _cx: &App) -> Option<Point> {
        None
    }
}

#[derive(Default)]
struct DesignEditors {
    providers: Vec<Rc<dyn DesignEditorProvider>>,
    /// The code editor each design editor took the place of, by the design
    /// editor's item id, kept until the code shows again.
    replaced_code: HashMap<EntityId, ReplacedCode>,
    /// The code editors whose code was asked for, which stay code when they
    /// are added to a pane again, as when they move to another pane.
    showing_code: HashMap<EntityId, WeakEntity<Editor>>,
}

struct ReplacedCode {
    design: AnyWeakView,
    editor: Entity<Editor>,
    provider: Rc<dyn DesignEditorProvider>,
}

impl Global for DesignEditors {}

impl DesignEditors {
    /// Lets go of the code editors whose design editor or tab was closed.
    fn forget_closed(&mut self) {
        self.replaced_code
            .retain(|_, replaced| replaced.design.upgrade().is_some());
        self.showing_code
            .retain(|_, editor| editor.upgrade().is_some());
    }
}

pub fn init(cx: &mut App) {
    cx.default_global::<DesignEditors>();
    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        workspace.register_action(|workspace, _: &Toggle, window, cx| {
            let Some(item) = workspace.active_pane().read(cx).active_item() else {
                return;
            };
            if is_design_editor(item.item_id(), cx) {
                show_code(workspace, item.item_id(), window, cx);
            } else if let Some(editor) = item.act_as::<Editor>(cx)
                && has_design_editor(editor.read(cx), cx)
            {
                show_design(workspace, &editor, window, cx);
            } else {
                workspace.show_error("This file has no design editor.".to_string(), cx);
            }
        });
        let Some(window) = window else {
            return;
        };
        // A file with a design editor opens in it.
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
                let opens_in_design = has_design_editor(editor.read(cx), cx)
                    && !cx.try_global::<DesignEditors>().is_some_and(|editors| {
                        editors.showing_code.contains_key(&editor.entity_id())
                    });
                if !opens_in_design {
                    return;
                }
                // The pane that added it is still being updated.
                let workspace = cx.weak_entity();
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            show_design(workspace, &editor, window, cx);
                        })
                        .log_err();
                });
            },
        )
        .detach();
    })
    .detach();
}

/// Adds a kind of file with a design editor.
pub fn register(provider: impl DesignEditorProvider, cx: &mut App) {
    cx.default_global::<DesignEditors>()
        .providers
        .push(Rc::new(provider));
}

fn provider_for(editor: &Editor, cx: &App) -> Option<Rc<dyn DesignEditorProvider>> {
    let buffer = editor.buffer().read(cx).as_singleton()?;
    let buffer = buffer.read(cx);
    cx.try_global::<DesignEditors>()?
        .providers
        .iter()
        .find(|provider| provider.handles(buffer, cx))
        .cloned()
}

/// Whether the file `editor` shows has a design editor.
pub fn has_design_editor(editor: &Editor, cx: &App) -> bool {
    provider_for(editor, cx).is_some()
}

/// Whether the item `item_id` is a design editor showing in place of code.
pub fn is_design_editor(item_id: EntityId, cx: &App) -> bool {
    cx.try_global::<DesignEditors>()
        .is_some_and(|editors| editors.replaced_code.contains_key(&item_id))
}

/// Shows the design editor of the file `editor` shows in its place, and
/// returns it. `None` when the file has no design editor or `editor` isn't
/// in a pane.
pub fn show_design(
    workspace: &mut Workspace,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Option<Box<dyn ItemHandle>> {
    let provider = provider_for(editor.read(cx), cx)?;
    let buffer = editor.read(cx).buffer().read(cx).as_singleton()?;
    let pane = workspace.pane_for(editor)?;
    let design = provider.build(workspace, buffer, window, cx);
    let editors = cx.default_global::<DesignEditors>();
    editors.forget_closed();
    editors.showing_code.remove(&editor.entity_id());
    editors.replaced_code.insert(
        design.item_id(),
        ReplacedCode {
            design: design.to_any_view().downgrade(),
            editor: editor.clone(),
            provider,
        },
    );
    replace_item(&pane, editor.item_id(), design.boxed_clone(), window, cx);
    Some(design)
}

/// Shows the code the design editor `design_id` took the place of in its
/// place, with the cursor where the design's selection is, and returns the
/// code's editor.
pub fn show_code(
    workspace: &mut Workspace,
    design_id: EntityId,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Option<Entity<Editor>> {
    let (pane, design) = workspace.panes().iter().find_map(|pane| {
        let design = pane
            .read(cx)
            .items()
            .find(|item| item.item_id() == design_id)?
            .boxed_clone();
        Some((pane.clone(), design))
    })?;
    let editors = cx.default_global::<DesignEditors>();
    let replaced = editors.replaced_code.remove(&design_id)?;
    editors
        .showing_code
        .insert(replaced.editor.entity_id(), replaced.editor.downgrade());
    let point = replaced.provider.code_point(design.as_ref(), cx);
    replace_item(
        &pane,
        design_id,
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
    Design,
    Code,
}

/// The Design and Code switch at the top of a tab whose file has a design
/// editor.
pub struct DesignEditorSwitch {
    workspace: WeakEntity<Workspace>,
    active_item: Option<(Showing, Box<dyn ItemHandle>)>,
}

impl DesignEditorSwitch {
    pub fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self {
            workspace,
            active_item: None,
        }
    }

    /// Shows the design or the code of the file in the active tab. It takes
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
                Showing::Design => {
                    if let Some(editor) = item.act_as::<Editor>(cx) {
                        show_design(workspace, &editor, window, cx);
                    }
                }
            })
            .log_err();
    }
}

impl EventEmitter<ToolbarItemEvent> for DesignEditorSwitch {}

impl ToolbarItemView for DesignEditorSwitch {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        cx.default_global::<DesignEditors>().forget_closed();
        self.active_item = active_pane_item.and_then(|item| {
            if is_design_editor(item.item_id(), cx) {
                return Some((Showing::Design, item.boxed_clone()));
            }
            let editor = item.act_as::<Editor>(cx)?;
            has_design_editor(editor.read(cx), cx).then(|| (Showing::Code, item.boxed_clone()))
        });
        cx.notify();
        if self.active_item.is_some() {
            ToolbarItemLocation::PrimaryLeft
        } else {
            ToolbarItemLocation::Hidden
        }
    }
}

impl Render for DesignEditorSwitch {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((showing, _)) = &self.active_item else {
            return div().into_any_element();
        };
        let selected_index = match showing {
            Showing::Design => 0,
            Showing::Code => 1,
        };
        let this = cx.weak_entity();
        let button = |label: &'static str, showing: Showing| {
            let this = this.clone();
            ToggleButtonSimple::new(label, move |_, window, cx| {
                Self::switch_to(&this, showing, window, cx);
            })
            .tooltip(move |_window, cx| {
                ui::Tooltip::for_action(
                    match showing {
                        Showing::Design => "Show Design",
                        Showing::Code => "Show Code",
                    },
                    &Toggle,
                    cx,
                )
            })
        };
        ToggleButtonGroup::single_row(
            "design-editor-switch",
            [
                button("Design", Showing::Design),
                button("Code", Showing::Code),
            ],
        )
        .size(ToggleButtonGroupSize::Default)
        .auto_width()
        .selected_index(selected_index)
        .into_any_element()
    }
}
