use std::{collections::HashMap, path::PathBuf, rc::Rc};

use fs::Fs;
use futures::StreamExt as _;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Global, Render,
    Window,
};
use ui::{Modal, ModalFooter, ModalHeader, prelude::*};
use ui_input::InputField;
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{
    settings_layout::{self, DropdownEntry, ScrollingContent},
    with_rails_project_root,
};

/// Where Kamal commands run: a destination's config and a subset of its servers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KamalTarget {
    /// The `X` in `config/deploy.X.yml`; the base `config/deploy.yml` when empty.
    pub destination: String,
    /// Hosts, separated by commas; every host when empty.
    pub hosts: String,
    /// Roles, separated by commas; every role when empty.
    pub roles: String,
    pub primary: bool,
}

impl KamalTarget {
    /// The global Kamal options for this target.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = Vec::new();
        for (flag, value) in [
            ("--destination", &self.destination),
            ("--hosts", &self.hosts),
            ("--roles", &self.roles),
        ] {
            let value = value.trim();
            if !value.is_empty() {
                arguments.push(format!("{flag}={value}"));
            }
        }
        if self.primary {
            arguments.push("--primary".to_string());
        }
        arguments
    }
}

/// The target chosen for each project, for the rest of the session.
#[derive(Default)]
struct KamalTargets(HashMap<PathBuf, KamalTarget>);

impl Global for KamalTargets {}

pub(crate) fn kamal_target(project_root: &PathBuf, cx: &App) -> KamalTarget {
    cx.try_global::<KamalTargets>()
        .and_then(|targets| targets.0.get(project_root).cloned())
        .unwrap_or_default()
}

/// The destination in a `deploy.X.yml` file name.
fn destination_name(file_name: &str) -> Option<&str> {
    file_name
        .strip_prefix("deploy.")?
        .strip_suffix(".yml")
        .filter(|destination| !destination.is_empty() && !destination.contains('.'))
}

/// The destinations with a `config/deploy.X.yml` file, sorted.
pub(crate) async fn kamal_destinations(fs: &dyn Fs, project_root: &PathBuf) -> Vec<String> {
    let mut destinations = Vec::new();
    if let Ok(mut entries) = fs.read_dir(&project_root.join("config")).await {
        while let Some(entry) = entries.next().await {
            let Some(path) = entry.log_err() else {
                continue;
            };
            if let Some(destination) = path
                .file_name()
                .and_then(|file_name| file_name.to_str())
                .and_then(destination_name)
            {
                destinations.push(destination.to_string());
            }
        }
    }
    destinations.sort();
    destinations
}

pub(crate) struct KamalTargetDialog {
    project_root: PathBuf,
    destinations: Vec<String>,
    focus_handle: FocusHandle,
    content: ScrollingContent,
    hosts_input: Entity<InputField>,
    roles_input: Entity<InputField>,
    destination: String,
    primary: bool,
}

impl KamalTargetDialog {
    /// Opens the dialog for the Rails project, with its destinations and the current target.
    pub(crate) fn toggle(
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        with_rails_project_root(
            workspace,
            window,
            cx,
            move |workspace, project_root, window, cx| {
                let fs = workspace.app_state().fs.clone();
                cx.spawn_in(window, async move |workspace, cx| {
                    let destinations = kamal_destinations(fs.as_ref(), &project_root).await;
                    workspace
                        .update_in(cx, |workspace, window, cx| {
                            workspace.toggle_modal(window, cx, |window, cx| {
                                Self::new(project_root, destinations, window, cx)
                            });
                        })
                        .log_err();
                })
                .detach();
            },
        );
    }

    fn new(
        project_root: PathBuf,
        destinations: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let target = kamal_target(&project_root, cx);
        let mut input = |placeholder: &str, text: &str| {
            cx.new(|cx| {
                let input = InputField::new(window, cx, placeholder).tab_index(0);
                input.set_text(text, window, cx);
                input
            })
        };
        let hosts_input = input("192.168.0.1, 192.168.0.2", &target.hosts);
        let roles_input = input("web, job", &target.roles);
        Self {
            project_root,
            destinations,
            focus_handle: cx.focus_handle(),
            content: ScrollingContent::new(cx),
            hosts_input,
            roles_input,
            destination: target.destination,
            primary: target.primary,
        }
    }

    fn target(&self, cx: &App) -> KamalTarget {
        KamalTarget {
            destination: self.destination.clone(),
            hosts: self.hosts_input.read(cx).text(cx).trim().to_string(),
            roles: self.roles_input.read(cx).text(cx).trim().to_string(),
            primary: self.primary,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, _window: &mut Window, cx: &mut Context<Self>) {
        self.save(cx);
    }

    fn cancel(&mut self, _: &menu::Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let target = self.target(cx);
        cx.default_global::<KamalTargets>()
            .0
            .insert(self.project_root.clone(), target);
        cx.emit(DismissEvent);
    }

    fn render_target_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let destination_entries = std::iter::once(String::new())
            .chain(self.destinations.iter().cloned())
            .map(|destination| {
                let this = cx.weak_entity();
                DropdownEntry {
                    label: destination_label(&destination).into(),
                    on_select: Rc::new(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.destination = destination.clone();
                            cx.notify();
                        })
                        .log_err();
                    }),
                }
            })
            .collect();
        let rows = vec![
            settings_layout::row(
                "Destination",
                Some("Merges config/deploy.NAME.yml over config/deploy.yml.".into()),
                settings_layout::dropdown(
                    "kamal-destination",
                    destination_label(&self.destination),
                    destination_entries,
                    window,
                    cx,
                ),
            ),
            settings_layout::row(
                "Hosts",
                Some(
                    "Optional. Run on these hosts only, separated by commas; * matches any text."
                        .into(),
                ),
                settings_layout::text_input(&self.hosts_input),
            ),
            settings_layout::row(
                "Roles",
                Some("Optional. Run on these roles' servers only, separated by commas.".into()),
                settings_layout::text_input(&self.roles_input),
            ),
            settings_layout::row(
                "Primary only",
                Some("Run on the primary host only.".into()),
                settings_layout::switch(
                    "kamal-primary",
                    self.primary,
                    cx.weak_entity(),
                    |this, value| this.primary = value,
                ),
            ),
        ];
        settings_layout::group("Target", rows, cx)
    }
}

fn destination_label(destination: &str) -> String {
    if destination.is_empty() {
        "Default".to_string()
    } else {
        destination.to_string()
    }
}

impl EventEmitter<DismissEvent> for KamalTargetDialog {}

impl ModalView for KamalTargetDialog {}

impl Focusable for KamalTargetDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.hosts_input.read(cx).focus_handle(cx)
    }
}

impl Render for KamalTargetDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.render_target_section(window, cx);
        let items = self.content.render(items, cx);
        v_flex()
            .key_context("RailsKamalTargetDialog")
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
            .w(rems(44.))
            .max_h(rems(44.))
            .child(
                Modal::new("rails-kamal-target", Some(self.content.scroll_handle()))
                    .header(
                        ModalHeader::new()
                            .headline("Kamal Target")
                            .description(
                                "Where the Kamal commands in this window run, until Zed quits.",
                            )
                            .show_dismiss_button(true),
                    )
                    .children(items)
                    .footer(
                        ModalFooter::new().end_slot(
                            h_flex()
                                .gap_1()
                                .child(settings_layout::documentation_button(
                                    "https://kamal-deploy.org/docs/configuration/overview/#destinations"
                                        .to_string(),
                                ))
                                .child(
                                    Button::new("set", "Set")
                                        .style(ButtonStyle::Subtle)
                                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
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
    fn test_kamal_target_arguments() {
        assert!(KamalTarget::default().arguments().is_empty());
        assert_eq!(
            KamalTarget {
                destination: "staging".to_string(),
                hosts: " 10.0.0.1,10.0.0.2 ".to_string(),
                roles: "web".to_string(),
                primary: true,
            }
            .arguments(),
            vec![
                "--destination=staging",
                "--hosts=10.0.0.1,10.0.0.2",
                "--roles=web",
                "--primary",
            ]
        );
    }

    #[test]
    fn test_destination_name() {
        assert_eq!(destination_name("deploy.staging.yml"), Some("staging"));
        assert_eq!(destination_name("deploy.yml"), None);
        assert_eq!(destination_name("deploy..yml"), None);
        assert_eq!(destination_name("deploy.staging.yml.bak"), None);
        assert_eq!(destination_name("database.yml"), None);
    }
}
