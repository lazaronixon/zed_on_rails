use std::path::PathBuf;

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Task, WeakEntity, Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    combo_box::{combo_box, select_box},
    command_preview,
    project_facts::{ProjectFacts, Source},
    run_rails_command,
    settings_layout::{self, ScrollingContent},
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

/// Whether what `generator` made includes a migration, which should be rolled
/// back before its file is deleted.
fn makes_migration(generator: &str) -> bool {
    matches!(
        generator,
        "model" | "scaffold" | "resource" | "migration" | "authentication"
    )
}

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
    generators: Vec<String>,
    generator_input: Entity<InputField>,
    /// The generator the name was entered for, to clear the name when the
    /// generator changes, since it would name something else.
    name_generator: String,
    name_input: Entity<InputField>,
    pretend: bool,
    /// Whether the footer says why it can't run yet: once a field has
    /// changed or Enter was pressed.
    show_error: bool,
    facts: ProjectFacts,
    _load_facts: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl DestroyDialog {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        generators: Vec<String>,
        project_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load_facts =
            ProjectFacts::load_root_into(project_root, cx, |this: &mut Self, facts| {
                this.facts = facts
            });
        let generator_input = cx.new(|cx| InputField::new(window, cx, "scaffold").tab_index(0));
        let name_input = cx.new(|cx| InputField::new(window, cx, "Post").tab_index(0));
        let subscriptions = settings_layout::on_edit(
            [&generator_input, &name_input],
            |this: &mut Self| this.show_error = true,
            window,
            cx,
        );
        Self {
            facts: ProjectFacts::default(),
            _load_facts: load_facts,
            _subscriptions: subscriptions,
            workspace,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            generators,
            generator_input,
            name_generator: String::new(),
            name_input,
            pretend: false,
            show_error: false,
        }
    }

    /// The arguments, or why they can't run yet: the generators whose output
    /// the project's files tell need the name of what to destroy.
    fn command(&self, cx: &App) -> Result<Vec<String>, SharedString> {
        let options = self.options(cx);
        if options.generator.is_empty() {
            return Err("Pick the generator.".into());
        }
        if !self.generators.contains(&options.generator) {
            return Err("Pick one of the project's generators.".into());
        }
        if options.name.trim().is_empty() && names_source(&options.generator).is_some() {
            return Err(format!("Pick the {} to destroy.", options.generator).into());
        }
        Ok(options.arguments())
    }

    fn generator(&self, cx: &App) -> String {
        self.generator_input.read(cx).text(cx).trim().to_string()
    }

    fn options(&self, cx: &App) -> DestroyOptions {
        DestroyOptions {
            generator: self.generator(cx),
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
        let Ok(arguments) = self.command(cx) else {
            self.show_error = true;
            cx.notify();
            return;
        };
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
        let generator = self.generator(cx);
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
        let generator_description = if makes_migration(&generator) {
            "The generator that made the code. Roll back its migration first: destroying it \
             deletes the migration file, but not the tables or columns it made."
        } else {
            "The generator that made the code."
        };
        let rows = vec![
            settings_layout::row(
                "Generator",
                Some(generator_description.into()),
                select_box(
                    "destroy-generator",
                    &self.generator_input,
                    self.generators.clone(),
                    false,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Name",
                Some(
                    "The name the code was generated with. Leave empty for a generator that \
                     takes none, such as authentication."
                        .into(),
                ),
                name,
            ),
            settings_layout::row(
                "Preview only",
                Some("List the files it would delete, without deleting them.".into()),
                settings_layout::switch(
                    "destroy-pretend",
                    self.pretend,
                    cx.weak_entity(),
                    |this: &mut Self, value| this.pretend = value,
                ),
            ),
        ];
        settings_layout::group("Destroy", rows, cx)
    }
}

impl EventEmitter<DismissEvent> for DestroyDialog {}

impl ModalView for DestroyDialog {}

impl Focusable for DestroyDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.generator_input.read(cx).focus_handle(cx)
    }
}

impl Render for DestroyDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let generator = self.generator(cx);
        if generator != self.name_generator {
            self.name_generator = generator;
            let editor = self.name_input.read(cx).editor().clone();
            editor.set_text("", window, cx);
        }
        let command = self.command(cx);
        let can_run = command.is_ok();
        let error = command.as_ref().err().cloned().filter(|_| self.show_error);
        let items = self.render_destroy_section(window, cx);
        let items = settings_layout::with_command_preview(
            items,
            command.map(|arguments| command_preview("bin/rails", &arguments)),
            cx,
        );
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsDestroyDialog")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(|this, _: &menu::SelectNext, window, cx| {
                this.content
                    .move_focus(&this.focus_handle, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, window, cx| {
                this.content
                    .move_focus(&this.focus_handle, false, window, cx);
            }))
            .elevation_3(cx)
            .w(settings_layout::dialog_width())
            .max_h(rems(44.))
            .child(
                Modal::new("rails-destroy", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Destroy")
                            .description(
                                "Removes the code a generator made, with bin/rails destroy.",
                            )
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new()
                            .start_slot::<Label>(error.map(settings_layout::error_label))
                            .end_slot(
                                Button::new("destroy", "Destroy")
                                    .style(ButtonStyle::Subtle)
                                    .disabled(!can_run)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.run(window, cx)),
                                    ),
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
            generator: "authentication".to_string(),
            name: "  ".to_string(),
            pretend: true,
        };
        assert_eq!(
            options.arguments(),
            ["destroy", "authentication", "--pretend"]
        );
    }
}
