mod new_project;

use gpui::App;
use workspace::Workspace;

pub use new_project::{CssFramework, Database, JavaScriptBundler, RailsNewOptions, SkipOption};

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _window, _cx| {
        workspace.register_action(|workspace, _: &zed_actions::rails::NewProject, window, cx| {
            new_project::NewProjectWizard::toggle(workspace, window, cx);
        });
    })
    .detach();
}
