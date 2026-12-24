use std::{path::PathBuf, rc::Rc};

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Task,
    WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    combo_box::combo_box,
    project_facts::{ProjectFacts, Source},
    run_rails_command,
    settings_layout::{self, DropdownEntry, ScrollingContent},
};

/// Where the names of what `generator` made come from, for the generators
/// whose output the project's files tell.
fn names_source(generator: &str) -> Option<Source> {
    match generator {
        "model" | "scaffold" | "resource" | "scaffold_controller" => Some(Source::Models),
        "controller" => Some(Source::Controllers),
        "mailer" => Some(Source::Mailers),
        "job" => Some(Source::Jobs),
        "channel" => Some(Source::Channels),
        "migration" => Some(Source::Migrations),
        "helper" => Some(Source::Helpers),
        "mailbox" => Some(Source::Mailboxes),
        "stimulus" => Some(Source::StimulusControllers),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestroyOptions {
    pub generator: String,
    pub name: String,
}

impl DestroyOptions {
    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec!["destroy".to_string(), self.generator.clone()];
        let name = self.name.trim();
        if !name.is_empty() {
            arguments.push(name.to_string());
        }
        arguments
    }
}

/// The generator picked when the dialog opens, if the project has it.
const DEFAULT_GENERATOR: &str = "scaffold";

pub(crate) struct DestroyDialog {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    generators: Vec<String>,
    selected_generator: usize,
    name_input: Entity<InputField>,
    facts: ProjectFacts,
    _load_facts: Task<()>,
}

impl DestroyDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        generators: Vec<String>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected_generator = generators
            .iter()
            .position(|generator| generator == DEFAULT_GENERATOR)
            .unwrap_or(0);
        let load_facts =
            ProjectFacts::load_root_into(project_root, cx, |this: &mut Self, facts| {
                this.facts = facts
            });
        Self {
            facts: ProjectFacts::default(),
            _load_facts: load_facts,
            workspace,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            generators,
            selected_generator,
            name_input: cx.new(|cx| InputField::new(window, cx, "Post").tab_index(0)),
        }
    }

    fn generator(&self) -> String {
        self.generators
            .get(self.selected_generator)
            .cloned()
            .unwrap_or_default()
    }

    fn options(&self, cx: &App) -> DestroyOptions {
        DestroyOptions {
            generator: self.generator(),
            name: self.name_input.read(cx).text(cx),
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = self.options(cx).arguments();
        cx.emit(DismissEvent);
        self.workspace
            .update(cx, |workspace, cx| {
                run_rails_command(workspace, arguments, window, cx)
            })
            .log_err();
    }

    fn render_destroy_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let generator_entries = self
            .generators
            .iter()
            .enumerate()
            .map(|(index, generator)| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: generator.clone().into(),
                    on_select: Rc::new(move |window, cx| {
                        this.update(cx, |this, cx| {
                            if this.selected_generator != index {
                                // A name picked for another generator names something else.
                                let editor = this.name_input.read(cx).editor().clone();
                                editor.set_text("", window, cx);
                            }
                            this.selected_generator = index;
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let generator = self.generator();
        let name = match names_source(&generator) {
            Some(source) => combo_box(
                &format!("destroy-name-{generator}"),
                &self.name_input,
                self.facts.items(source),
                false,
                window,
                cx,
            ),
            None => settings_layout::text_input(&self.name_input).into_any_element(),
        };
        let rows = vec![
            settings_layout::row(
                "Generator",
                Some("The generator that made the code.".into()),
                settings_layout::dropdown(
                    "destroy-generator",
                    generator,
                    generator_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Name",
                Some(
                    "The name the code was generated with. Leave it empty for a generator \
                     that takes none, such as authentication."
                        .into(),
                ),
                name,
            ),
        ];
        settings_layout::group("Destroy", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for DestroyDialog {}

impl ModalView for DestroyDialog {}

impl Focusable for DestroyDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name_input.read(cx).focus_handle(cx)
    }
}

impl Render for DestroyDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.render_destroy_section(window, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsDestroyDialog")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                window.focus_next(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.focus_handle.focus(window, cx);
                    window.focus_next(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                window.focus_prev(cx);
                if !this.focus_handle.contains_focused(window, cx) {
                    this.content.end_focus_handle().focus(window, cx);
                    window.focus_prev(cx);
                }
                this.content.reveal_focused(window, cx);
            }))
            .elevation_3(cx)
            .w(rems(40.))
            .max_h(rems(44.))
            .child(
                Modal::new("rails-destroy", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Destroy")
                            .description("Removes the code a generator made, with rails destroy.")
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new().end_slot(
                            Button::new("destroy", "Destroy")
                                .style(ButtonStyle::Subtle)
                                .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_arguments() {
        let options = DestroyOptions {
            generator: "model".to_string(),
            name: " Post ".to_string(),
        };
        assert_eq!(options.arguments(), ["destroy", "model", "Post"]);

        let options = DestroyOptions {
            generator: "authentication".to_string(),
            name: "  ".to_string(),
        };
        assert_eq!(options.arguments(), ["destroy", "authentication"]);
    }
}
