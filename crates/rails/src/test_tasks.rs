use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use fs::Fs;
use gpui::{App, Context, Window};
use project::{Project, task_store::TaskSettingsLocation};
use serde_json::json;
use util::ResultExt as _;
use workspace::Workspace;

use crate::{command_preview, spawn_command, with_rails_project_root};

/// The tag the Ruby extension puts on tests (`test "…"`, `def test_…`, RSpec examples).
const RUBY_TEST_TAG: &str = "ruby-test";

/// The key the built-in tasks are stored under in a project's task inventory.
/// It is not a real file: it only keeps these tasks apart from the user's own
/// global `tasks.json`.
const BUILT_IN_TASKS_SOURCE: &str = "Zed on Rails";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestFramework {
    Minitest,
    Rspec,
}

/// Registers a `ruby-test` task in every local Rails project, so the gutter
/// shows a run button next to each test without a `.zed/tasks.json`.
pub(crate) fn init(cx: &mut App) {
    cx.observe_new(|project: &mut Project, _window, cx| {
        if !project.is_local() {
            return;
        }
        let latest_update = Rc::new(Cell::new(0));
        update_test_tasks(project, &latest_update, cx);
        cx.subscribe_self(move |project, event, cx| {
            if matches!(
                event,
                project::Event::WorktreeAdded(_) | project::Event::WorktreeRemoved(_)
            ) {
                update_test_tasks(project, &latest_update, cx);
            }
        })
        .detach();
    })
    .detach();
}

/// Registers the test task while any folder of the project is a Rails app.
/// Folders added or removed in quick succession each start an update, and
/// only the latest one applies, whichever finishes last.
fn update_test_tasks(
    project: &Project,
    latest_update: &Rc<Cell<usize>>,
    cx: &mut Context<Project>,
) {
    let roots: Vec<PathBuf> = project
        .visible_worktrees(cx)
        .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
        .collect();
    let fs = project.fs().clone();
    let update = latest_update.get() + 1;
    latest_update.set(update);
    let latest_update = latest_update.clone();

    cx.spawn(async move |project, cx| {
        let mut has_rails_app = false;
        for root in roots {
            if is_file(&fs, &root.join("bin/rails")).await {
                has_rails_app = true;
                break;
            }
        }
        if latest_update.get() != update {
            return;
        }
        let tasks_json = has_rails_app.then(|| test_tasks_json().to_string());

        project
            .update(cx, |project, cx| {
                let Some(inventory) = project.task_store().read(cx).task_inventory().cloned()
                else {
                    return;
                };
                inventory.update(cx, |inventory, _| {
                    inventory
                        .update_file_based_tasks(
                            TaskSettingsLocation::Global(Path::new(BUILT_IN_TASKS_SOURCE)),
                            tasks_json.as_deref(),
                        )
                        .log_err();
                });
            })
            .log_err();
    })
    .detach();
}

/// Which tests a run covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TestScope {
    /// The tests `bin/rails test` runs: every test but the system tests.
    All,
    /// Only the system tests.
    System,
    /// Every test, the system tests too.
    AllWithSystem,
    /// One file, by its path in the project.
    File(String),
    /// The test at a line of a file, counted from 1.
    Line(String, u32),
}

/// The program and arguments that run `scope` with `framework`.
pub(crate) fn test_command(
    framework: TestFramework,
    scope: &TestScope,
) -> (&'static str, Vec<String>) {
    let owned = |arguments: &[&str]| {
        arguments
            .iter()
            .map(|argument| argument.to_string())
            .collect::<Vec<_>>()
    };
    match framework {
        TestFramework::Minitest => (
            "bin/rails",
            match scope {
                TestScope::All => owned(&["test"]),
                TestScope::System => owned(&["test:system"]),
                TestScope::AllWithSystem => owned(&["test:all"]),
                TestScope::File(path) => vec!["test".to_string(), path.clone()],
                TestScope::Line(path, line) => vec!["test".to_string(), format!("{path}:{line}")],
            },
        ),
        TestFramework::Rspec => {
            let mut arguments = owned(&["exec", "rspec"]);
            match scope {
                // RSpec runs the system specs with the others.
                TestScope::All | TestScope::AllWithSystem => {}
                TestScope::System => arguments.push("spec/system".to_string()),
                TestScope::File(path) => arguments.push(path.clone()),
                TestScope::Line(path, line) => arguments.push(format!("{path}:{line}")),
            }
            ("bundle", arguments)
        }
    }
}

/// Runs the project's whole test suite in its own terminal tab, which a
/// rerun reuses. Failing tests are reported in that terminal, not as an error.
pub(crate) fn run_all_tests(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    run_tests(workspace, TestScope::All, window, cx);
}

/// Runs the test file open in the active editor, or the test at its cursor
/// when `at_cursor`.
pub(crate) fn run_active_test(
    workspace: &mut Workspace,
    at_cursor: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(editor) = workspace.active_item_as::<editor::Editor>(cx) else {
        workspace.show_error("Open a test file to run its tests.".to_string(), cx);
        return;
    };
    let (path, row) = editor.update(cx, |editor, cx| {
        let path = editor
            .buffer()
            .read(cx)
            .as_singleton()
            .and_then(|buffer| buffer.read(cx).file().map(|file| file.path().clone()));
        let snapshot = editor.display_snapshot(cx);
        let row = editor
            .selections
            .newest::<language::Point>(&snapshot)
            .head()
            .row;
        (path, row)
    });
    let Some(path) = path else {
        workspace.show_error("Save the test file to run its tests.".to_string(), cx);
        return;
    };
    let path = path.as_unix_str().to_string();
    let scope = if at_cursor {
        TestScope::Line(path, row + 1)
    } else {
        TestScope::File(path)
    };
    run_tests(workspace, scope, window, cx);
}

/// Runs the tests of `scope` with the project's test framework, in a terminal
/// tab a rerun of the same tests reuses.
pub(crate) fn run_tests(
    workspace: &mut Workspace,
    scope: TestScope,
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
                let framework = detect_test_framework(&fs, &project_root).await;
                let (program, arguments) = test_command(framework, &scope);
                let label = command_preview(program, &arguments);
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        match spawn_command(
                            workspace,
                            program,
                            &arguments,
                            project_root,
                            label,
                            false,
                            window,
                            cx,
                        ) {
                            Ok(run) => run.detach(),
                            Err(error) => workspace.show_error(format!("{error:#}"), cx),
                        }
                    })
                    .log_err();
            })
            .detach();
        },
    );
}

async fn is_file(fs: &Arc<dyn Fs>, path: &Path) -> bool {
    matches!(fs.metadata(path).await, Ok(Some(metadata)) if !metadata.is_dir)
}

/// RSpec projects have a `spec` folder and `rspec-core` in their lockfile;
/// every other Rails project uses the Minitest runner behind `bin/rails test`.
pub(crate) async fn detect_test_framework(fs: &Arc<dyn Fs>, root: &Path) -> TestFramework {
    let has_spec_folder = matches!(
        fs.metadata(&root.join("spec")).await,
        Ok(Some(metadata)) if metadata.is_dir
    );
    if !has_spec_folder {
        return TestFramework::Minitest;
    }
    match fs.load(&root.join("Gemfile.lock")).await {
        Ok(lockfile) if lockfile_has_rspec(&lockfile) => TestFramework::Rspec,
        _ => TestFramework::Minitest,
    }
}

pub fn lockfile_has_rspec(lockfile: &str) -> bool {
    lockfile
        .lines()
        .any(|line| line.trim_start().starts_with("rspec-core "))
}

/// One task serves every folder of the project, so it picks the runner in the
/// folder of the test being run, the way `detect_test_framework` does: RSpec
/// with a `spec` folder and `rspec-core` in the lockfile, Minitest otherwise.
///
/// `bin/rails test file:line` only runs the tests whose body contains that
/// line, so for the run button on a test class's `class` line it would run
/// nothing; there the whole file runs instead. RSpec runs the whole group
/// for a `describe` line on its own.
const TEST_COMMAND: &str = "if [ -d spec ] \
     && grep -qE '^[[:space:]]*rspec-core ' Gemfile.lock 2>/dev/null; \
     then bundle exec rspec \"$ZED_RELATIVE_FILE:$ZED_ROW\"; \
     elif sed -n \"${ZED_ROW}p\" \"$ZED_RELATIVE_FILE\" \
     | grep -qE '^[[:space:]]*class[[:space:]]'; \
     then bin/rails test \"$ZED_RELATIVE_FILE\"; \
     else bin/rails test \"$ZED_RELATIVE_FILE:$ZED_ROW\"; fi";

pub fn test_tasks_json() -> serde_json::Value {
    json!([{
        "label": "test $ZED_RELATIVE_FILE:$ZED_ROW",
        "command": TEST_COMMAND,
        "args": [],
        "cwd": "$ZED_WORKTREE_ROOT",
        "tags": [RUBY_TEST_TAG],
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lockfile_has_rspec() {
        assert!(lockfile_has_rspec(
            "GEM\n  specs:\n    rspec-core (3.13.0)\n      rspec-support (~> 3.13.0)\n"
        ));
        assert!(!lockfile_has_rspec(
            "GEM\n  specs:\n    minitest (5.25.1)\n    rspec-support (3.13.0)\n"
        ));
    }

    #[test]
    fn test_test_command() {
        assert_eq!(
            test_command(TestFramework::Minitest, &TestScope::AllWithSystem),
            ("bin/rails", vec!["test:all".to_string()])
        );
        assert_eq!(
            test_command(
                TestFramework::Minitest,
                &TestScope::Line("test/models/user_test.rb".to_string(), 12)
            ),
            (
                "bin/rails",
                vec![
                    "test".to_string(),
                    "test/models/user_test.rb:12".to_string()
                ]
            )
        );
        assert_eq!(
            test_command(TestFramework::Rspec, &TestScope::System),
            (
                "bundle",
                vec![
                    "exec".to_string(),
                    "rspec".to_string(),
                    "spec/system".to_string()
                ]
            )
        );
        assert_eq!(
            test_command(TestFramework::Rspec, &TestScope::All),
            ("bundle", vec!["exec".to_string(), "rspec".to_string()])
        );
    }

    #[test]
    fn test_tasks_parse_as_task_templates() {
        let templates: Vec<task::TaskTemplate> =
            serde_json::from_value(test_tasks_json()).expect("valid task templates");
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].tags, vec![RUBY_TEST_TAG.to_string()]);
        assert!(templates[0].unknown_variables().is_empty());
    }
}
