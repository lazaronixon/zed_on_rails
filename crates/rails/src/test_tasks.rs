use std::path::{Path, PathBuf};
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
        update_test_tasks(project, cx);
        cx.subscribe_self(|project, event, cx| {
            if matches!(
                event,
                project::Event::WorktreeAdded(_) | project::Event::WorktreeRemoved(_)
            ) {
                update_test_tasks(project, cx);
            }
        })
        .detach();
    })
    .detach();
}

fn update_test_tasks(project: &Project, cx: &mut Context<Project>) {
    let roots: Vec<PathBuf> = project
        .visible_worktrees(cx)
        .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
        .collect();
    let fs = project.fs().clone();

    cx.spawn(async move |project, cx| {
        let mut framework = None;
        for root in roots {
            if is_file(&fs, &root.join("bin/rails")).await {
                framework = Some(detect_test_framework(&fs, &root).await);
                break;
            }
        }
        let tasks_json = framework.map(|framework| test_tasks_json(framework).to_string());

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

/// Runs the project's whole test suite in its own terminal tab, which a
/// rerun reuses. Failing tests are reported in that terminal, not as an error.
pub(crate) fn run_all_tests(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    with_rails_project_root(
        workspace,
        window,
        cx,
        |workspace, project_root, window, cx| {
            let fs = workspace.app_state().fs.clone();
            cx.spawn_in(window, async move |workspace, cx| {
                let (program, arguments) = match detect_test_framework(&fs, &project_root).await {
                    TestFramework::Minitest => ("bin/rails", vec!["test".to_string()]),
                    TestFramework::Rspec => {
                        ("bundle", vec!["exec".to_string(), "rspec".to_string()])
                    }
                };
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
async fn detect_test_framework(fs: &Arc<dyn Fs>, root: &Path) -> TestFramework {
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

/// `bin/rails test file:line` only runs the tests whose body contains that
/// line, so for the run button on a test class's `class` line it would run
/// nothing; there the whole file runs instead. RSpec runs the whole group
/// for a `describe` line on its own.
const MINITEST_COMMAND: &str = "if sed -n \"${ZED_ROW}p\" \"$ZED_RELATIVE_FILE\" \
     | grep -qE '^[[:space:]]*class[[:space:]]'; \
     then bin/rails test \"$ZED_RELATIVE_FILE\"; \
     else bin/rails test \"$ZED_RELATIVE_FILE:$ZED_ROW\"; fi";

pub fn test_tasks_json(framework: TestFramework) -> serde_json::Value {
    let (label, command, arguments) = match framework {
        TestFramework::Minitest => ("test $ZED_RELATIVE_FILE:$ZED_ROW", MINITEST_COMMAND, vec![]),
        TestFramework::Rspec => (
            "rspec $ZED_RELATIVE_FILE:$ZED_ROW",
            "bundle",
            vec!["exec", "rspec", "$ZED_RELATIVE_FILE:$ZED_ROW"],
        ),
    };
    json!([{
        "label": label,
        "command": command,
        "args": arguments,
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
    fn test_tasks_parse_as_task_templates() {
        for framework in [TestFramework::Minitest, TestFramework::Rspec] {
            let templates: Vec<task::TaskTemplate> =
                serde_json::from_value(test_tasks_json(framework)).expect("valid task templates");
            assert_eq!(templates.len(), 1);
            assert_eq!(templates[0].tags, vec![RUBY_TEST_TAG.to_string()]);
            assert!(templates[0].unknown_variables().is_empty());
        }
    }
}
