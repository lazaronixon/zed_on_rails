use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, WeakEntity,
    Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    run_rails_command,
    settings_layout::{self, ScrollingContent},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestroyOptions {
    pub generator: String,
    pub name: String,
    pub pretend: bool,
}

impl DestroyOptions {
    /// Arguments for `bin/rails`, unquoted.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec!["destroy".to_string(), self.generator.clone()];
        let name = self.name.trim();
        if !name.is_empty() {
            arguments.push(name.to_string());
        }
        if self.pretend {
            arguments.push("--pretend".to_string());
        }
        arguments
    }
}

pub(crate) struct DestroyDialog {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    generator: String,
    name_input: Entity<InputField>,
    pretend: bool,
}

impl DestroyDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        generator: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            workspace,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            generator,
            name_input: cx.new(|cx| InputField::new(window, cx, "Post").tab_index(0)),
            pretend: false,
        }
    }

    fn options(&self, cx: &App) -> DestroyOptions {
        DestroyOptions {
            generator: self.generator.clone(),
            name: self.name_input.read(cx).text(cx),
            pretend: self.pretend,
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

    fn render_destroy_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let rows = vec![settings_layout::row(
            "Name",
            Some(
                "The name the code was generated with. Leave it empty for a generator \
                 that takes none, such as authentication."
                    .into(),
            ),
            settings_layout::text_input(&self.name_input),
        )];
        settings_layout::group("Destroy", rows, cx)
    }

    fn render_run_section(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let rows = vec![settings_layout::row(
            "Preview only",
            Some("List the files it would remove without changing anything.".into()),
            settings_layout::switch("pretend", self.pretend, this, |this, value| {
                this.pretend = value
            }),
        )];
        settings_layout::group("Run", rows, cx)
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut items = self.render_destroy_section(cx);
        items.extend(self.render_run_section(cx));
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
                            .headline(format!("Destroy {}", self.generator))
                            .description(format!(
                                "Removes the code the {} generator made, with rails destroy {}.",
                                self.generator, self.generator
                            ))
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
            pretend: false,
        };
        assert_eq!(options.arguments(), ["destroy", "model", "Post"]);

        let options = DestroyOptions {
            generator: "scaffold".to_string(),
            name: "admin/post".to_string(),
            pretend: true,
        };
        assert_eq!(
            options.arguments(),
            ["destroy", "scaffold", "admin/post", "--pretend"]
        );

        let options = DestroyOptions {
            generator: "authentication".to_string(),
            name: "  ".to_string(),
            pretend: false,
        };
        assert_eq!(options.arguments(), ["destroy", "authentication"]);
    }
}
