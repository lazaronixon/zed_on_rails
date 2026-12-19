use std::sync::Arc;

use futures::StreamExt as _;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, Task,
    WeakEntity, Window,
};
use picker::{Picker, PickerDelegate};
use ui::{ListItem, ListItemSpacing, prelude::*};
use util::ResultExt as _;
use workspace::{ModalView, Workspace};

use crate::{Database, run_rails_command, with_rails_project_root};

/// The migration tasks that take a `VERSION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationDirection {
    Up,
    Down,
}

impl MigrationDirection {
    fn task(self) -> &'static str {
        match self {
            Self::Up => "db:migrate:up",
            Self::Down => "db:migrate:down",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Up => "Choose a migration to run (db:migrate:up)…",
            Self::Down => "Choose a migration to revert (db:migrate:down)…",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Migration {
    pub version: String,
    pub name: String,
}

/// Parses a migration file name such as `20240101120000_create_users.rb`.
pub fn parse_migration_file_name(file_name: &str) -> Option<Migration> {
    let stem = file_name.strip_suffix(".rb")?;
    let (version, name) = stem.split_once('_')?;
    if version.is_empty() || !version.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    Some(Migration {
        version: version.to_string(),
        name: name.to_string(),
    })
}

/// One choice in a [`CommandPicker`]: picking it runs `bin/rails` with `arguments`.
struct CommandChoice {
    label: String,
    detail: String,
    arguments: Vec<String>,
}

/// Lists the project's migrations and runs `db:migrate:up` or `db:migrate:down`
/// with the `VERSION` of the one the user picks.
pub(crate) fn toggle_migration_picker(
    direction: MigrationDirection,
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
            let migrate_directory = project_root.join("db/migrate");
            cx.spawn_in(window, async move |workspace, cx| {
                let mut migrations = Vec::new();
                if let Some(mut entries) = fs.read_dir(&migrate_directory).await.log_err() {
                    while let Some(entry) = entries.next().await {
                        let Some(path) = entry.log_err() else {
                            continue;
                        };
                        if let Some(migration) = path
                            .file_name()
                            .and_then(|file_name| file_name.to_str())
                            .and_then(parse_migration_file_name)
                        {
                            migrations.push(migration);
                        }
                    }
                }
                // Versions are timestamps, so the newest migrations come first.
                migrations.sort_by(|left, right| right.version.cmp(&left.version));
                let choices = migrations
                    .into_iter()
                    .map(|migration| CommandChoice {
                        arguments: vec![
                            direction.task().to_string(),
                            format!("VERSION={}", migration.version),
                        ],
                        label: migration.name,
                        detail: migration.version,
                    })
                    .collect::<Vec<_>>();

                workspace
                    .update_in(cx, |workspace, window, cx| {
                        if choices.is_empty() {
                            workspace.show_error(
                                "This project has no migrations in db/migrate.".to_string(),
                                cx,
                            );
                            return;
                        }
                        toggle_command_picker(
                            workspace,
                            direction.placeholder(),
                            choices,
                            window,
                            cx,
                        );
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

/// Asks which database adapter to switch to and runs
/// `db:system:change --to=<adapter>`.
pub(crate) fn toggle_database_system_picker(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let choices = Database::ALL
        .into_iter()
        .map(|database| CommandChoice {
            label: database.label().to_string(),
            detail: database.flag_value().to_string(),
            arguments: vec![
                "db:system:change".to_string(),
                format!("--to={}", database.flag_value()),
            ],
        })
        .collect();
    toggle_command_picker(
        workspace,
        "Change the database system to… (db:system:change)",
        choices,
        window,
        cx,
    );
}

fn toggle_command_picker(
    workspace: &mut Workspace,
    placeholder: &'static str,
    choices: Vec<CommandChoice>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace_handle = cx.weak_entity();
    workspace.toggle_modal(window, cx, |window, cx| {
        CommandPicker::new(placeholder, choices, workspace_handle, window, cx)
    });
}

struct CommandPicker {
    picker: Entity<Picker<CommandPickerDelegate>>,
}

impl CommandPicker {
    fn new(
        placeholder: &'static str,
        choices: Vec<CommandChoice>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = CommandPickerDelegate {
            command_picker: cx.weak_entity(),
            workspace,
            placeholder,
            matches: (0..choices.len()).collect(),
            choices,
            selected_index: 0,
        };
        let picker = cx.new(|cx| Picker::uniform_list(delegate, window, cx));
        Self { picker }
    }
}

impl Render for CommandPicker {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().w(rems(34.)).child(self.picker.clone())
    }
}

impl Focusable for CommandPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.picker.focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for CommandPicker {}

impl ModalView for CommandPicker {}

struct CommandPickerDelegate {
    command_picker: WeakEntity<CommandPicker>,
    workspace: WeakEntity<Workspace>,
    placeholder: &'static str,
    choices: Vec<CommandChoice>,
    /// Indices into `choices` that match the query.
    matches: Vec<usize>,
    selected_index: usize,
}

impl PickerDelegate for CommandPickerDelegate {
    type ListItem = ListItem;

    fn name() -> &'static str {
        "rails command picker"
    }

    fn placeholder_text(&self, _window: &mut Window, _cx: &mut App) -> Arc<str> {
        self.placeholder.into()
    }

    fn no_matches_text(&self, _window: &mut Window, _cx: &mut App) -> Option<SharedString> {
        Some("Nothing matches.".into())
    }

    fn match_count(&self) -> usize {
        self.matches.len()
    }

    fn selected_index(&self) -> usize {
        self.selected_index
    }

    fn set_selected_index(
        &mut self,
        index: usize,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) {
        self.selected_index = index;
    }

    fn update_matches(
        &mut self,
        query: String,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) -> Task<()> {
        let query = query.trim().to_lowercase();
        self.matches = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                choice.label.to_lowercase().contains(&query)
                    || choice.detail.to_lowercase().contains(&query)
            })
            .map(|(index, _)| index)
            .collect();
        self.selected_index = 0;
        Task::ready(())
    }

    fn confirm(&mut self, _secondary: bool, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(choice) = self
            .matches
            .get(self.selected_index)
            .and_then(|index| self.choices.get(*index))
        else {
            return;
        };
        let arguments = choice.arguments.clone();
        self.dismissed(window, cx);
        self.workspace
            .update(cx, |workspace, cx| {
                run_rails_command(workspace, arguments, window, cx)
            })
            .log_err();
    }

    fn dismissed(&mut self, _window: &mut Window, cx: &mut Context<Picker<Self>>) {
        self.command_picker
            .update(cx, |_, cx| cx.emit(DismissEvent))
            .log_err();
    }

    fn render_match(
        &self,
        index: usize,
        selected: bool,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) -> Option<Self::ListItem> {
        let choice = self.choices.get(*self.matches.get(index)?)?;
        Some(
            ListItem::new(index)
                .inset(true)
                .spacing(ListItemSpacing::Sparse)
                .toggle_state(selected)
                .child(
                    h_flex()
                        .gap_2()
                        .child(Label::new(choice.label.clone()))
                        .child(
                            Label::new(choice.detail.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_migration_file_name() {
        assert_eq!(
            parse_migration_file_name("20240101120000_create_users.rb"),
            Some(Migration {
                version: "20240101120000".to_string(),
                name: "create_users".to_string(),
            })
        );
        assert_eq!(parse_migration_file_name("schema.rb"), None);
        assert_eq!(
            parse_migration_file_name("20240101120000_create_users.sql"),
            None
        );
        assert_eq!(parse_migration_file_name("_create_users.rb"), None);
        assert_eq!(parse_migration_file_name(".keep"), None);
    }
}
