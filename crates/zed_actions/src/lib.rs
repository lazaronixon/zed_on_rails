use gpui::{Action, actions};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};

// If the zed binary doesn't use anything in this crate, it will be optimized away
// and the actions won't initialize. So we just provide an empty initialization function
// to be called from main.
//
// These may provide relevant context:
// https://github.com/rust-lang/rust/issues/47384
// https://github.com/mmastrac/rust-ctor/issues/280
pub fn init() {}

/// Opens a URL in the system's default web browser.
#[derive(Clone, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct OpenBrowser {
    pub url: Arc<str>,
}

/// Opens a zed:// URL within the application.
#[derive(Clone, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct OpenZedUrl {
    pub url: Arc<str>,
}

/// Opens the keymap to either add a keybinding or change an existing one
#[derive(PartialEq, Clone, Default, Action, JsonSchema, Serialize, Deserialize)]
#[action(namespace = zed, no_json, no_register)]
pub struct ChangeKeybinding {
    pub action: String,
}

actions!(
    zed,
    [
        /// Opens the settings editor.
        #[action(deprecated_aliases = ["zed_actions::OpenSettingsEditor"])]
        OpenSettings,
        /// Opens the settings JSON file.
        #[action(deprecated_aliases = ["zed_actions::OpenSettings"])]
        OpenSettingsFile,
        /// Opens project-specific settings.
        #[action(deprecated_aliases = ["zed_actions::OpenProjectSettings"])]
        OpenProjectSettings,
        /// Opens the project tasks configuration.
        OpenProjectTasks,
        /// Opens the project tasks configuration with worktree setup guidance.
        OpenWorktreeSetupTasks,
        /// Opens the default keymap file.
        OpenDefaultKeymap,
        /// Opens the user keymap file.
        #[action(deprecated_aliases = ["zed_actions::OpenKeymap"])]
        OpenKeymapFile,
        /// Opens the keymap editor.
        #[action(deprecated_aliases = ["zed_actions::OpenKeymapEditor"])]
        OpenKeymap,
        /// Opens account settings.
        OpenAccountSettings,
        /// Opens server settings.
        OpenServerSettings,
        /// Quits the application.
        Quit,
        /// Shows information about Zed.
        About,
        /// Opens the documentation website.
        OpenDocs,
        /// Views open source licenses.
        OpenLicenses,
        /// Opens the Zed status page.
        OpenStatusPage,
        /// Opens the Zed merch store.
        GetMerch,
        /// Opens the telemetry log.
        OpenTelemetryLog,
        /// Opens the performance profiler.
        OpenPerformanceProfiler,
        /// Opens the onboarding view.
        OpenOnboarding,
        /// Shows the auto-update notification for testing.
        ShowUpdateNotification,
    ]
);

#[derive(PartialEq, Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionCategoryFilter {
    Themes,
    IconThemes,
    Languages,
    Grammars,
    LanguageServers,
    ContextServers,
    Snippets,
    DebugAdapters,
}

/// Opens the extensions management interface.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct Extensions {
    /// Filters the extensions page down to extensions that are in the specified category.
    #[serde(default)]
    pub category_filter: Option<ExtensionCategoryFilter>,
    /// Focuses just the extension with the specified ID.
    #[serde(default)]
    pub id: Option<String>,
}

/// Opens the ACP registry.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct AcpRegistry;

/// Show call diagnostics and connection quality statistics.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = collab)]
#[serde(deny_unknown_fields)]
pub struct ShowCallStats;

/// Decreases the font size in the editor buffer.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct DecreaseBufferFontSize {
    #[serde(default)]
    pub persist: bool,
}

/// Increases the font size in the editor buffer.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct IncreaseBufferFontSize {
    #[serde(default)]
    pub persist: bool,
}

/// Opens the settings editor at a specific path.
#[derive(PartialEq, Clone, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct OpenSettingsAt {
    /// A path to a specific setting (e.g. `theme.mode`)
    pub path: String,
    /// The settings file to select before opening `path`. When omitted, the
    /// existing settings file selection is preserved.
    #[serde(default)]
    pub target: Option<OpenSettingsAtTarget>,
}

#[derive(PartialEq, Clone, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct OpenSettingsPage {
    /// A settings page title (e.g. `AI`).
    pub page: String,
    /// The settings file to select before opening `page`. When omitted, the
    /// existing settings file selection is preserved.
    #[serde(default)]
    pub target: Option<OpenSettingsAtTarget>,
}

/// `OpenSettingsAt` path of the agent skills page in the settings UI.
pub const AGENT_SKILLS_SETTINGS_PATH: &str = "agent.skills";

/// `OpenSettingsAt` path of the agent sandbox permissions page in the settings
/// UI.
pub const AGENT_SANDBOX_SETTINGS_PATH: &str = "agent.sandbox_permissions";

#[derive(PartialEq, Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OpenSettingsAtTarget {
    User,
    Project { worktree_id: usize },
}

/// Resets the buffer font size to the default value.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct ResetBufferFontSize {
    #[serde(default)]
    pub persist: bool,
}

/// Decreases the font size of the user interface.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct DecreaseUiFontSize {
    #[serde(default)]
    pub persist: bool,
}

/// Increases the font size of the user interface.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct IncreaseUiFontSize {
    #[serde(default)]
    pub persist: bool,
}

/// Resets the UI font size to the default value.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct ResetUiFontSize {
    #[serde(default)]
    pub persist: bool,
}

/// Resets all zoom levels (UI and buffer font sizes, including in the agent panel) to their default values.
#[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
#[action(namespace = zed)]
#[serde(deny_unknown_fields)]
pub struct ResetAllZoom {
    #[serde(default)]
    pub persist: bool,
}

pub mod editor {
    use gpui::actions;
    actions!(
        editor,
        [
            /// Moves cursor up.
            MoveUp,
            /// Moves cursor down.
            MoveDown,
            /// Reveals the current file in the system file manager.
            RevealInFileManager,
        ]
    );
}

pub mod dev {
    use gpui::actions;

    actions!(
        dev,
        [
            /// Toggles the developer inspector for debugging UI elements.
            ToggleInspector,
            /// Cycles the debug frame-time overlay between hidden, current
            /// frame-time, and detailed frame-time statistics.
            ToggleFpsOverlay,
            /// Resets the debug frame-time overlay's statistics, except for the
            /// total frame count.
            ResetFrameOverlayStats,
            /// Opens the key context view for debugging keybindings.
            OpenKeyContextView
        ]
    );
}

pub mod remote_debug {
    use gpui::actions;

    actions!(
        remote_debug,
        [
            /// Simulates a disconnection from the remote server for testing purposes.
            /// This will trigger the reconnection logic.
            SimulateDisconnect,
            /// Simulates a timeout/slow connection to the remote server for testing purposes.
            /// This will cause heartbeat failures and trigger reconnection.
            SimulateTimeout,
            /// Simulates a timeout/slow connection to the remote server for testing purposes.
            /// This will cause heartbeat failures and attempting a reconnection while having exhausted all attempts.
            SimulateTimeoutExhausted,
        ]
    );
}

pub mod workspace {
    use gpui::actions;

    actions!(
        workspace,
        [
            #[action(deprecated_aliases = ["editor::CopyPath", "outline_panel::CopyPath", "project_panel::CopyPath"])]
            CopyPath,
            #[action(deprecated_aliases = ["editor::CopyRelativePath", "outline_panel::CopyRelativePath", "project_panel::CopyRelativePath"])]
            CopyRelativePath,
            /// Opens the selected file with the system's default application.
            #[action(deprecated_aliases = ["project_panel::OpenWithSystem"])]
            OpenWithSystem,
        ]
    );
}

/// Describes which ref to base a new git worktree on. The worktree is
/// always created in a detached HEAD state; users can opt into creating
/// a branch afterwards from the worktree itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum NewWorktreeBranchTarget {
    /// Create a detached worktree from the current HEAD.
    #[default]
    CurrentBranch,
    /// Create a detached worktree at the tip of an existing branch.
    ExistingBranch { name: String },
    /// Create a detached worktree at the tip of a remote-tracking branch.
    RemoteBranch {
        remote_name: String,
        branch_name: String,
    },
}

/// Creates a new git worktree and switches the workspace to it.
/// Dispatched by the unified worktree picker when the user selects a "Create new worktree" entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Action)]
#[action(namespace = git)]
#[serde(deny_unknown_fields)]
pub struct CreateWorktree {
    /// When this is None, Zed will randomly generate a worktree name.
    pub worktree_name: Option<String>,
    pub branch_target: NewWorktreeBranchTarget,
}

/// Switches the workspace to an existing linked worktree.
/// Dispatched by the unified worktree picker when the user selects an existing worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Action)]
#[action(namespace = git)]
#[serde(deny_unknown_fields)]
pub struct SwitchWorktree {
    pub path: PathBuf,
    pub display_name: String,
}

/// Opens an existing worktree in a new window.
/// Dispatched by the worktree picker's "Open in New Window" button.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Action)]
#[action(namespace = git)]
#[serde(deny_unknown_fields)]
pub struct OpenWorktreeInNewWindow {
    pub path: PathBuf,
}

pub mod git {
    use gpui::actions;

    actions!(
        git,
        [
            /// Checks out a different git branch.
            CheckoutBranch,
            /// Switches to a different git branch.
            Switch,
            /// Selects a different repository.
            SelectRepo,
            /// Create a git remote.
            CreateRemote,
            /// Opens the git branch selector.
            #[action(deprecated_aliases = ["branches::OpenRecent"])]
            Branch,
            /// Shows uncommitted changes across the project.
            ViewUncommittedChanges,
            /// Shows unstaged changes across the project.
            ViewUnstagedChanges,
            /// Shows staged changes across the project.
            ViewStagedChanges,
            /// Opens the git stash selector.
            ViewStash,
            /// Opens the git worktree selector.
            Worktree,
            /// Creates a pull request for the current branch.
            CreatePullRequest
        ]
    );
}

pub mod rails {
    use gpui::actions;

    actions!(
        rails,
        [
            /// Opens a dialog that creates a new Ruby on Rails application with `rails new`.
            NewProject,
            /// Lists the generators `rails generate` reports; picking one opens a form built
            /// from its `--help`.
            Generate,
            /// Lists the kinds of Rails code it can write, such as an Active Record validation or
            /// callback; picking one opens a dialog that inserts it at the cursor.
            InsertCode,
            /// Starts `rails server` for the current Rails project, restarting it if it is already running.
            Server,
            /// Opens `rails console` for the current Rails project in a new terminal tab.
            Console,
            /// Opens `rails dbconsole` for the current Rails project in a new terminal tab.
            DatabaseConsole,
            /// Opens a dialog that runs Ruby code with `rails runner`.
            RunCode,
            /// Picks a script in `script/` and runs it with `rails runner` in the current Rails project.
            RunScript,
            /// Runs `rails boot`, which loads the current Rails project and exits, to check that it starts.
            Boot,
            /// Opens a form for `rails routes` options (controller, search, expanded, unused) and lists
            /// the current Rails project's routes.
            Routes,
            /// Shows the versions and environment of the current Rails project with `rails about`.
            About,
            /// Lists the current Rails project's initializers in the order they run, with
            /// `rails initializers`.
            Initializers,
            /// Lists the current Rails project's Rack middleware stack with `rails middleware`.
            Middleware,
            /// Shows code statistics (lines, classes, methods, test ratio) for the current Rails
            /// project with `rails stats`.
            Stats,
            /// Compiles the current Rails project's assets with `rails assets:precompile`.
            AssetsPrecompile,
            /// Opens a dialog that removes old compiled assets with `rails assets:clean`,
            /// keeping a chosen number of versions.
            AssetsClean,
            /// Opens a dialog that lists annotated comments, such as TODO, with `rails notes`.
            Notes,
            /// Clears the cache, sockets and screenshots in `tmp/` with `rails tmp:clear`.
            TmpClear,
            /// Clears `tmp/cache` with `rails tmp:cache:clear`.
            TmpCacheClear,
            /// Clears `tmp/sockets` with `rails tmp:sockets:clear`.
            TmpSocketsClear,
            /// Clears `tmp/screenshots` with `rails tmp:screenshots:clear`.
            TmpScreenshotsClear,
            /// Creates the `tmp/` directories for cache, sockets and pids with `rails tmp:create`.
            TmpCreate,
            /// Generates a random secret key with `rails secret`.
            Secret,
            /// Opens a dialog that picks the credentials' environment, then opens them in a Zed tab
            /// with `rails credentials:edit`; closing the tab encrypts them again.
            CredentialsEdit,
            /// Opens a dialog that picks the credentials' environment, then prints them with
            /// `rails credentials:show`.
            CredentialsShow,
            /// Removes all compiled assets with `rails assets:clobber`.
            AssetsClobber,
            /// Lists the assets available in the asset paths with `rails assets:reveal`.
            AssetsReveal,
            /// Lists the full paths of the available assets with `rails assets:reveal:full`.
            AssetsRevealFull,
            /// Runs the current Rails project's whole test suite with `rails test`, or `rspec` in RSpec projects.
            RunAllTests,
            /// Runs `rails db:create` in the current Rails project.
            DatabaseCreate,
            /// Runs `rails db:drop` in the current Rails project, after asking for confirmation.
            DatabaseDrop,
            /// Runs `rails db:seed` in the current Rails project.
            DatabaseSeed,
            /// Runs `rails db:setup` in the current Rails project, after asking for confirmation.
            DatabaseSetup,
            /// Runs `rails db:seed:replant` in the current Rails project, after asking for confirmation.
            DatabaseSeedReplant,
            /// Runs `rails db:reset` in the current Rails project, after asking for confirmation.
            DatabaseReset,
            /// Runs `rails db:migrate` in the current Rails project.
            DatabaseMigrate,
            /// Picks a migration and runs `rails db:migrate:up` for it in the current Rails project.
            DatabaseMigrateUp,
            /// Picks a migration and runs `rails db:migrate:down` for it in the current Rails project.
            DatabaseMigrateDown,
            /// Runs `rails db:rollback` in the current Rails project, after asking for confirmation.
            DatabaseRollback,
            /// Asks how far back to go and runs `rails db:rollback STEP=n` in the
            /// current Rails project.
            DatabaseRollbackSteps,
            /// Runs `rails db:migrate:redo` in the current Rails project, after asking for
            /// confirmation.
            DatabaseMigrateRedo,
            /// Runs `rails db:migrate:status` in the current Rails project.
            DatabaseMigrateStatus,
            /// Runs `rails db:schema:dump` in the current Rails project.
            DatabaseSchemaDump,
            /// Runs `rails db:schema:load` in the current Rails project, after asking for confirmation.
            DatabaseSchemaLoad,
            /// Runs `rails db:version` in the current Rails project.
            DatabaseVersion,
            /// Runs `rails db:fixtures:load` in the current Rails project, after asking for confirmation.
            DatabaseFixturesLoad,
            /// Picks a database adapter and runs `rails db:system:change` in the current Rails project.
            DatabaseSystemChange,
            /// Runs `rails db:encryption:init` in the current Rails project.
            DatabaseEncryptionInit,
            /// Opens a dialog that removes the code a generator made, with `rails destroy`.
            Destroy,
            /// Runs every test, system tests included, with `rails test:all`, or `rspec` in RSpec
            /// projects.
            TestAll,
            /// Runs the system tests with `rails test:system`, or `rspec spec/system` in RSpec
            /// projects.
            TestSystem,
            /// Opens the dialog that generates a model, with `rails generate model`.
            GenerateModel,
            /// Opens the dialog that generates a migration, with `rails generate migration`.
            GenerateMigration,
            /// Opens the dialog that generates a controller, with `rails generate controller`.
            GenerateController,
            /// Opens the dialog that generates a scaffold, with `rails generate scaffold`.
            GenerateScaffold,
            /// Resets the test database and runs the tests with `rails test:db`.
            TestDatabase,
            /// Creates the database if it is missing, or migrates it, with `rails db:prepare`.
            DatabasePrepare,
            /// Drops the database and recreates it from the migrations with `rails db:migrate:reset`, once confirmed.
            DatabaseMigrateReset,
            /// Writes db/schema_cache.yml with `rails db:schema:cache:dump`.
            DatabaseSchemaCacheDump,
            /// Deletes db/schema_cache.yml with `rails db:schema:cache:clear`.
            DatabaseSchemaCacheClear,
            /// Records the current environment in the database with `rails db:environment:set`.
            DatabaseEnvironmentSet,
            /// Opens a dialog that prints one value from the credentials with
            /// `rails credentials:fetch`.
            CredentialsFetch,
            /// Shows decrypted credentials in `git diff` with `rails credentials:diff --enroll`.
            CredentialsDiffEnroll,
            /// Stops showing decrypted credentials in `git diff` with `rails credentials:diff --disenroll`.
            CredentialsDiffDisenroll,
            /// Picks an encrypted file and edits it with `rails encrypted:edit`.
            EncryptedEdit,
            /// Picks an encrypted file and prints it with `rails encrypted:show`.
            EncryptedShow,
            /// Empties the log files with `rails log:clear`.
            LogClear,
            /// Restarts the running server by touching tmp/restart.txt with `rails restart`.
            Restart,
            /// Shows the Rails version with `rails version`.
            Version,
            /// Checks that the app's files load the way Zeitwerk expects with `rails zeitwerk:check`.
            ZeitwerkCheck,
            /// Opens a dialog that lists the time zones Rails knows, for a country or offset if
            /// given, with `rails time:zones`.
            TimeZones,
            /// Turns caching in development on or off with `rails dev:cache`.
            DevCache,
            /// Installs Action Text with `rails action_text:install`.
            InstallActionText,
            /// Installs Active Storage with `rails active_storage:install`.
            InstallActiveStorage,
            /// Installs Action Mailbox with `rails action_mailbox:install`.
            InstallActionMailbox,
            /// Installs Solid Queue with `rails solid_queue:install`.
            InstallSolidQueue,
            /// Installs Solid Cache with `rails solid_cache:install`.
            InstallSolidCache,
            /// Installs Solid Cable with `rails solid_cable:install`.
            InstallSolidCable,
            /// Installs Turbo with `rails turbo:install`.
            InstallTurbo,
            /// Installs Stimulus with `rails stimulus:install`.
            InstallStimulus,
            /// Installs Importmap with `rails importmap:install`.
            InstallImportmap,
            /// Generates a Dev Container setup with `rails devcontainer`.
            InstallDevcontainer,
            /// Picks a log file and empties it with `rails log:clear`.
            LogClearSelected,
            /// Installs Turbo for an app that uses Importmap.
            InstallTurboImportmap,
            /// Installs Turbo for an app that bundles JavaScript with Bun.
            InstallTurboBun,
            /// Installs Turbo for an app that bundles JavaScript with Node.
            InstallTurboNode,
            /// Installs Stimulus for an app that uses Importmap.
            InstallStimulusImportmap,
            /// Installs Stimulus for an app that bundles JavaScript with Bun.
            InstallStimulusBun,
            /// Installs Stimulus for an app that bundles JavaScript with Node.
            InstallStimulusNode,
            /// Copies Action Text's new migrations into the app.
            InstallActionTextMigrations,
            /// Copies Action Mailbox's new migrations into the app.
            InstallActionMailboxMigrations,
            /// Updates the app's configuration files after a Rails upgrade with `rails app:update`.
            AppUpdate,
            /// Takes a template's path or URL and applies it with `rails app:template`.
            AppTemplate,
            /// Takes a path and creates a plugin there with `rails plugin new`.
            PluginNew,
            /// Starts Solid Queue's supervisor with `rails solid_queue:start`.
            SolidQueueStart,
            /// Checks the Solid Queue configuration with `rails solid_queue:check`.
            SolidQueueCheck,
            /// Copies Solid Queue's new migrations into the app with `rails solid_queue:update`.
            SolidQueueUpdate,
            /// Shows the Stimulus manifest with `rails stimulus:manifest:display`.
            StimulusManifestDisplay,
            /// Rewrites the Stimulus manifest with `rails stimulus:manifest:update`.
            StimulusManifestUpdate,
            /// Installs the JavaScript dependencies with `rails yarn:install`.
            YarnInstall,
            /// Builds the JavaScript bundle with `rails javascript:build`, in apps that use jsbundling-rails.
            JavascriptBuild,
            /// Removes the JavaScript builds with `rails javascript:clobber`.
            JavascriptClobber,
            /// Installs the JavaScript dependencies with the app's package manager, with `rails javascript:install`.
            JavascriptInstall,
            /// Sets up Bun as the JavaScript bundler with `rails javascript:install:bun`.
            InstallJavascriptBun,
            /// Sets up esbuild as the JavaScript bundler with `rails javascript:install:esbuild`.
            InstallJavascriptEsbuild,
            /// Sets up Rollup as the JavaScript bundler with `rails javascript:install:rollup`.
            InstallJavascriptRollup,
            /// Sets up Webpack as the JavaScript bundler with `rails javascript:install:webpack`.
            InstallJavascriptWebpack,
            /// Builds the CSS bundle with `rails css:build`, in apps that use cssbundling-rails.
            CssBuild,
            /// Removes the CSS builds with `rails css:clobber`.
            CssClobber,
            /// Installs the CSS dependencies with the app's package manager, with `rails css:install`.
            CssInstall,
            /// Sets up Tailwind with cssbundling-rails, with `rails css:install:tailwind`.
            InstallCssTailwind,
            /// Sets up Bootstrap with cssbundling-rails, with `rails css:install:bootstrap`.
            InstallCssBootstrap,
            /// Sets up Bulma with cssbundling-rails, with `rails css:install:bulma`.
            InstallCssBulma,
            /// Sets up PostCSS with cssbundling-rails, with `rails css:install:postcss`.
            InstallCssPostcss,
            /// Sets up Sass with cssbundling-rails, with `rails css:install:sass`.
            InstallCssSass,
            /// Builds the Tailwind CSS with `rails tailwindcss:build`, in apps that use tailwindcss-rails.
            TailwindBuild,
            /// Rebuilds the Tailwind CSS whenever a file changes, with `rails tailwindcss:watch`.
            TailwindWatch,
            /// Removes the Tailwind CSS builds with `rails tailwindcss:clobber`.
            TailwindClobber,
            /// Creates Tailwind entry points for the app's engines with `rails tailwindcss:engines`.
            TailwindEngines,
            /// Upgrades the app from Tailwind CSS v3 to v4 with `rails tailwindcss:upgrade`.
            TailwindUpgrade,
            /// Sets up Tailwind with tailwindcss-rails, with `rails tailwindcss:install`.
            InstallTailwind,
            /// Builds the Dart Sass CSS with `rails dartsass:build`, in apps that use dartsass-rails.
            DartSassBuild,
            /// Rebuilds the Dart Sass CSS whenever a file changes, with `rails dartsass:watch`.
            DartSassWatch,
            /// Removes the Dart Sass CSS builds with `rails dartsass:clobber`.
            DartSassClobber,
            /// Sets up Dart Sass with dartsass-rails, with `rails dartsass:install`.
            InstallDartSass,
            /// Opens a dialog that lists the templates a template renders, nested ones too if
            /// asked, with `rails cache_digests:dependencies`.
            CacheDigestsDependencies,
            /// Opens a dialog that starts the server on a chosen port and address.
            ServerWithOptions,
            /// Opens a console in a new terminal tab that rolls back its database changes on
            /// exit, with `rails console --sandbox`.
            ConsoleSandbox,
            /// Opens a database console in a new terminal tab, logged in with the password from
            /// `config/database.yml`, with `rails dbconsole --include-password`.
            DatabaseConsoleWithPassword,
            /// Opens a dialog that runs `rails test` with chosen paths, name, seed and options.
            TestWithOptions,
        ]
    );

    /// Opens the dialog of one `rails generate` generator, such as `job` or
    /// `mailer`, built from its `--help`.
    #[derive(PartialEq, Clone, serde::Deserialize, Default, schemars::JsonSchema, gpui::Action)]
    #[action(namespace = rails)]
    #[serde(deny_unknown_fields)]
    pub struct GenerateWith {
        pub generator: String,
    }
}

pub mod bundle {
    use gpui::actions;

    actions!(
        bundle,
        [
            /// Installs the current Rails project's gems with `bundle install`.
            Install,
            /// Updates every gem to its latest allowed version with `bundle update`, once confirmed.
            Update,
            /// Opens a dialog that adds a gem to the Gemfile and installs it with `bundle add`.
            Add,
            /// Picks gems from the Gemfile, or takes typed gem names, and removes them with `bundle remove`.
            Remove,
            /// Picks a gem in the bundle and opens its installed source in a new window, like `bundle open`.
            Open,
            /// Lists the gems that have newer versions with `bundle outdated`.
            Outdated,
            /// Opens a dialog that lists outdated gems, filtered by kind of update.
            OutdatedWithOptions,
            /// Opens a dialog that updates all or chosen gems with `bundle update`, up to a
            /// chosen kind of update.
            UpdateWithOptions,
            /// Opens a dialog that installs the gems with chosen options.
            InstallWithOptions,
            /// Checks that every gem the Gemfile needs is installed, with `bundle check`.
            Check,
            /// Lists the gems in the bundle with `bundle list`.
            List,
            /// Picks a gem and prints its version, summary and links with `bundle info`.
            Info,
            /// Picks a gem and prints where it is installed with `bundle show`.
            Show,
            /// Prints each gem's license with `bundle licenses`.
            Licenses,
            /// Lists the gems that ask for funding with `bundle fund`.
            Fund,
            /// Shows the platforms the bundle supports with `bundle platform`.
            Platform,
            /// Takes a command and runs it with the bundle's gems, with `bundle exec`.
            Exec,
            /// Picks gems and writes binstubs for their executables with `bundle binstubs`.
            Binstubs,
            /// Copies the bundle's .gem files to vendor/cache with `bundle cache`.
            Cache,
            /// Writes Gemfile.lock without installing anything, with `bundle lock`.
            Lock,
            /// Takes a platform and adds it to Gemfile.lock with `bundle lock --add-platform`.
            LockAddPlatform,
            /// Takes a platform and removes it from Gemfile.lock with `bundle lock --remove-platform`.
            LockRemovePlatform,
            /// Lists Bundler's settings and where each is set, with `bundle config list`.
            ConfigList,
            /// Takes a setting and a value and sets it for this project with `bundle config set --local`.
            ConfigSet,
            /// Takes a setting and removes it from this project with `bundle config unset --local`.
            ConfigUnset,
            /// Removes gems the bundle no longer uses with `bundle clean`, once confirmed.
            Clean,
            /// Looks for common problems with the bundle with `bundle doctor`.
            Doctor,
            /// Prints the environment Bundler runs in with `bundle env`.
            Env,
            /// Prints what to include when reporting a Bundler bug, with `bundle issue`.
            Issue,
            /// Lists the installed Bundler plugins with `bundle plugin list`.
            PluginList,
            /// Takes a plugin and installs it with `bundle plugin install`.
            PluginInstall,
            /// Takes a plugin and uninstalls it with `bundle plugin uninstall`.
            PluginUninstall,
            /// Shows Bundler's version with `bundle version`.
            Version,
            /// Picks a Bundler command and opens its manual.
            Help,
        ]
    );
}

pub mod mise {
    use gpui::actions;

    actions!(
        mise,
        [
            /// Installs the tools the project's mise config asks for, with `mise install`.
            Install,
            /// Picks a tool, or takes a typed `tool@version`, and installs it with `mise install`.
            InstallTool,
            /// Picks a tool, such as ruby or node, or takes a typed `tool@version`, and adds it
            /// to the project's mise.toml with `mise use`.
            Use,
            /// Picks one of the project's tools and removes it from its mise.toml with `mise unuse`.
            Unuse,
            /// Lists the project's tools that have newer versions, with `mise outdated`.
            Outdated,
            /// Upgrades the project's tools to the newest versions their config allows, with
            /// `mise upgrade`, once confirmed.
            Upgrade,
            /// Picks one of the project's tools and upgrades it with `mise upgrade`.
            UpgradeTool,
            /// Upgrades the project's tools to their newest versions and writes those versions
            /// to the config, with `mise upgrade --bump`, once confirmed.
            UpgradeBump,
            /// Lists the tools the project uses and the versions installed, with `mise ls --current`.
            List,
            /// Picks one of the project's mise tasks, or takes a typed name, and runs it with
            /// `mise run`.
            RunTask,
            /// Picks one of the project's mise tasks and reruns it when files change, with
            /// `mise watch`.
            WatchTask,
            /// Lists the project's mise tasks with `mise tasks ls`.
            Tasks,
            /// Takes a command and runs it with the project's tools, with `mise exec`.
            Exec,
            /// Picks a tool and lists the versions available to install, with `mise ls-remote`.
            Versions,
            /// Picks a tool and prints its newest version, with `mise latest`.
            Latest,
            /// Picks a tool and describes it, with `mise tool`.
            ToolInfo,
            /// Picks a tool and prints where it is installed, with `mise where`.
            Where,
            /// Picks a tool or takes an executable and prints its path, with `mise which`.
            Which,
            /// Picks an installed tool version and removes it, with `mise uninstall`.
            Uninstall,
            /// Takes words and looks for tools in mise's registry, with `mise search`.
            Search,
            /// Lists the tools mise can install, with `mise registry`.
            Registry,
            /// Trusts the project's mise config so mise loads it, with `mise trust`.
            Trust,
            /// Stops trusting the project's mise config, with `mise trust --untrust`.
            Untrust,
            /// Prints the environment mise sets for the project, with `mise env`.
            Env,
            /// Lists the variables the project's mise config sets, with `mise set`.
            Variables,
            /// Takes a `NAME=value` and puts it in the project's mise.toml, with `mise set`.
            SetVariable,
            /// Picks one of the project's variables and removes it, with `mise unset`.
            UnsetVariable,
            /// Lists the config files mise loads for the project, with `mise config ls`.
            ConfigFiles,
            /// Formats the project's mise.toml with `mise fmt`.
            Format,
            /// Lists mise's settings with `mise settings`.
            Settings,
            /// Takes a setting and a value and sets it, with `mise settings set`.
            SetSetting,
            /// Lists the version aliases, such as node's lts, with `mise alias ls`.
            Aliases,
            /// Lists the installed plugins with `mise plugins ls`.
            Plugins,
            /// Takes a plugin and installs it with `mise plugins install`.
            PluginInstall,
            /// Updates the installed plugins with `mise plugins update`.
            PluginUpdate,
            /// Picks an installed plugin and removes it with `mise plugins uninstall`.
            PluginUninstall,
            /// Lists the backends mise installs tools with, with `mise backends ls`.
            Backends,
            /// Looks for problems with mise's setup with `mise doctor`.
            Doctor,
            /// Writes the shims of the installed tools again, with `mise reshim`.
            Reshim,
            /// Removes tool versions no config uses anymore with `mise prune`, once confirmed.
            Prune,
            /// Clears mise's cache with `mise cache clear`.
            ClearCache,
            /// Updates the checksums and URLs in mise.lock with `mise lock`.
            Lock,
            /// Lists the folders of the active tools' executables, with `mise bin-paths`.
            BinPaths,
            /// Updates mise itself with `mise self-update`, once confirmed.
            SelfUpdate,
            /// Shows mise's version with `mise version`.
            Version,
        ]
    );
}

pub mod kamal {
    use gpui::actions;

    actions!(
        kamal,
        [
            /// Installs Docker on the servers, boots the accessories and deploys with `kamal setup`, once confirmed.
            Setup,
            /// Builds the app image and deploys it to the servers with `kamal deploy`.
            Deploy,
            /// Deploys without bootstrapping the servers, starting the proxy or pruning, with `kamal redeploy`.
            Redeploy,
            /// Opens a Rails console in the app container on the servers.
            Console,
            /// Opens a database console in the app container on the servers.
            DatabaseConsole,
            /// Opens a shell in the app container on the servers.
            Shell,
            /// Follows the app's logs on the servers with `kamal app logs -f`.
            Logs,
            /// Opens a dialog that shows the app's logs with a chosen line count, search and start.
            LogsWithOptions,
            /// Shows details about every container with `kamal details`.
            Details,
            /// Shows the app containers on the servers with `kamal app containers`.
            Containers,
            /// Shows the app version running on the servers with `kamal app version`.
            Version,
            /// Shows the deploy audit log from the servers with `kamal audit`.
            Audit,
            /// Reports whether the deploy lock is held with `kamal lock status`.
            LockStatus,
            /// Shows the combined configuration, secrets included, with `kamal config`, once confirmed.
            Config,
            /// Boots the app on the servers, or reboots it, with `kamal app boot`.
            AppBoot,
            /// Starts the existing app container on the servers with `kamal app start`.
            AppStart,
            /// Stops the app container on the servers with `kamal app stop`, once confirmed.
            AppStop,
            /// Puts the app in maintenance mode with `kamal app maintenance`, once confirmed.
            Maintenance,
            /// Takes the app out of maintenance mode with `kamal app live`.
            Live,
            /// Releases the deploy lock with `kamal lock release`, once confirmed.
            LockRelease,
            /// Removes unused images and stopped containers, except the last few, with `kamal prune all`.
            Prune,
            /// Logs in to the image registry locally and on the servers with `kamal registry login`.
            RegistryLogin,
            /// Removes the proxy, app, accessories and registry session from the servers with `kamal remove`, once confirmed.
            Remove,
            /// Picks a recent commit, or takes a typed version, and rolls the app back to it with `kamal rollback`.
            Rollback,
            /// Picks an accessory and boots it with `kamal accessory boot`.
            AccessoryBoot,
            /// Picks an accessory and reboots it with `kamal accessory reboot`.
            AccessoryReboot,
            /// Picks an accessory and restarts its container with `kamal accessory restart`.
            AccessoryRestart,
            /// Picks an accessory and starts its container with `kamal accessory start`.
            AccessoryStart,
            /// Picks an accessory and stops its container with `kamal accessory stop`.
            AccessoryStop,
            /// Picks an accessory and shows its details with `kamal accessory details`.
            AccessoryDetails,
            /// Picks an accessory and follows its logs with `kamal accessory logs -f`.
            AccessoryLogs,
            /// Picks an accessory and removes its container, image and data with `kamal accessory remove`.
            AccessoryRemove,
            /// Boots kamal-proxy on the servers with `kamal proxy boot`.
            ProxyBoot,
            /// Reboots kamal-proxy on the servers with `kamal proxy reboot`.
            ProxyReboot,
            /// Restarts the kamal-proxy container with `kamal proxy restart`.
            ProxyRestart,
            /// Starts the kamal-proxy container with `kamal proxy start`.
            ProxyStart,
            /// Stops kamal-proxy on the servers with `kamal proxy stop`, once confirmed.
            ProxyStop,
            /// Shows details about the kamal-proxy container with `kamal proxy details`.
            ProxyDetails,
            /// Follows kamal-proxy's logs with `kamal proxy logs -f`.
            ProxyLogs,
            /// Removes the kamal-proxy container and image with `kamal proxy remove`, once confirmed.
            ProxyRemove,
            /// Opens a dialog that runs a command in the app container with `kamal app exec`.
            Exec,
            /// Picks an accessory and opens a dialog that runs a command in its container with
            /// `kamal accessory exec`.
            AccessoryExec,
            /// Opens a dialog that sets the destination, hosts and roles the Kamal commands run on.
            Target,
            /// Builds the app image and pushes it to the registry with `kamal build push`.
            BuildPush,
            /// Pulls the app image from the registry onto the servers with `kamal build pull`.
            BuildPull,
            /// Builds and pushes the app image, then pulls it onto the servers, with `kamal build deliver`.
            BuildDeliver,
            /// Builds the working directory into a local image tagged as dirty with `kamal build dev`.
            BuildDev,
            /// Shows the build setup with `kamal build details`.
            BuildDetails,
            /// Creates the build setup with `kamal build create`.
            BuildCreate,
            /// Removes the build setup with `kamal build remove`, once confirmed.
            BuildRemove,
            /// Creates config/deploy.yml and .kamal/secrets stubs with `kamal init`.
            Init,
            /// Installs Docker on the servers with `kamal server bootstrap`.
            ServerBootstrap,
            /// Takes a command and runs it on the servers themselves with `kamal server exec`.
            ServerExec,
            /// Shows the app images on the servers with `kamal app images`.
            AppImages,
            /// Shows the app's stale containers with `kamal app stale_containers`.
            AppStaleContainers,
            /// Stops the app's stale containers with `kamal app stale_containers --stop`, once confirmed.
            AppStopStaleContainers,
            /// Removes the app containers and images from the servers with `kamal app remove`, once confirmed.
            AppRemove,
            /// Removes unused images with `kamal prune images`.
            PruneImages,
            /// Removes stopped containers, except the last few, with `kamal prune containers`.
            PruneContainers,
            /// Takes a message and holds the deploy lock with `kamal lock acquire`.
            LockAcquire,
            /// Logs out of the image registry locally and on the servers with `kamal registry logout`.
            RegistryLogout,
            /// Sets up the local registry, or logs in to the remote one, with `kamal registry setup`.
            RegistrySetup,
            /// Removes the local registry, or logs out of the remote one, with `kamal registry remove`, once confirmed.
            RegistryRemove,
            /// Takes an adapter, its options and secret names and fetches them with `kamal secrets fetch`.
            SecretsFetch,
            /// Takes a secret's name and fetched JSON and extracts it with `kamal secrets extract`.
            SecretsExtract,
            /// Prints the app's secrets with `kamal secrets print`, once confirmed.
            SecretsPrint,
            /// Picks a section of the configuration reference and prints it with `kamal docs`.
            Docs,
            /// Shows the installed Kamal version with `kamal version`.
            KamalVersion,
        ]
    );
}

pub mod toast {
    use gpui::actions;

    actions!(
        toast,
        [
            /// Runs the action associated with a toast notification.
            RunAction
        ]
    );
}

pub mod command_palette {
    use gpui::actions;

    actions!(
        command_palette,
        [
            /// Toggles the command palette.
            Toggle,
        ]
    );
}

pub mod text_finder {
    use gpui::actions;

    actions!(
        text_finder,
        [
            /// Opens the Project Search Picker.
            Toggle,
        ]
    );
}

pub mod project_panel {
    use gpui::actions;

    actions!(
        project_panel,
        [
            /// Toggles the project panel.
            Toggle,
            /// Toggles focus on the project panel.
            ToggleFocus
        ]
    );
}

pub mod auto_update {
    use gpui::actions;

    actions!(
        auto_update,
        [
            /// Checks for available updates.
            Check,
        ]
    );
}

pub mod feedback {
    use gpui::actions;

    actions!(
        feedback,
        [
            /// Opens email client to send feedback to Zed support.
            EmailZed,
            /// Opens the bug report form.
            FileBugReport,
            /// Opens the feature request form.
            RequestFeature
        ]
    );
}

pub mod theme {
    use gpui::actions;

    actions!(theme, [ToggleMode]);
}

pub mod theme_selector {
    use gpui::Action;
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Toggles the theme selector interface.
    #[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
    #[action(namespace = theme_selector)]
    #[serde(deny_unknown_fields)]
    pub struct Toggle {
        /// A list of theme names to filter the theme selector down to.
        pub themes_filter: Option<Vec<String>>,
    }
}

pub mod icon_theme_selector {
    use gpui::Action;
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Toggles the icon theme selector interface.
    #[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
    #[action(namespace = icon_theme_selector)]
    #[serde(deny_unknown_fields)]
    pub struct Toggle {
        /// A list of icon theme names to filter the theme selector down to.
        pub themes_filter: Option<Vec<String>>,
    }
}

pub mod search {
    use gpui::{Action, actions};

    /// Opens a new project search filtered down to the given directory.
    ///
    /// An internal forwarding action: the user-facing, keybindable entry
    /// point is `project_panel::NewSearchInDirectory`, which resolves the
    /// selected directory and dispatches this action with it.
    #[derive(Clone, Debug, Default, PartialEq, Action)]
    #[action(namespace = search, no_json, no_register)]
    pub struct NewSearchInDirectory {
        pub directory: String,
    }

    actions!(
        search,
        [
            /// Focuses on the search input field.
            FocusSearch,
            /// Selects the next search match.
            SelectNextMatch,
            /// Selects the previous search match.
            SelectPreviousMatch,
            /// Toggles case-sensitive search.
            ToggleCaseSensitive,
            /// Toggles searching in ignored files.
            ToggleIncludeIgnored
        ]
    );
}
pub mod buffer_search {
    use gpui::{Action, actions};
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Opens the buffer search interface with the specified configuration.
    #[derive(PartialEq, Clone, Deserialize, JsonSchema, Action)]
    #[action(namespace = buffer_search)]
    #[serde(deny_unknown_fields)]
    pub struct Deploy {
        #[serde(default = "util::serde::default_true")]
        pub focus: bool,
        #[serde(default)]
        pub replace_enabled: bool,
        #[serde(default)]
        pub selection_search_enabled: bool,
    }

    impl Deploy {
        pub fn find() -> Self {
            Self {
                focus: true,
                replace_enabled: false,
                selection_search_enabled: false,
            }
        }

        pub fn replace() -> Self {
            Self {
                focus: true,
                replace_enabled: true,
                selection_search_enabled: false,
            }
        }
    }

    actions!(
        buffer_search,
        [
            /// Deploys the search and replace interface.
            DeployReplace,
            /// Dismisses the search bar.
            Dismiss,
            /// Focuses back on the editor.
            FocusEditor,
            /// Sets the search query from the selection or word under cursor.
            UseSelectionForFind,
        ]
    );
}
pub mod settings_profile_selector {
    use gpui::Action;
    use schemars::JsonSchema;
    use serde::Deserialize;

    #[derive(PartialEq, Clone, Default, Debug, Deserialize, JsonSchema, Action)]
    #[action(namespace = settings_profile_selector)]
    pub struct Toggle;
}

pub mod agent {
    use gpui::{Action, SharedString, actions};
    use schemars::JsonSchema;
    use serde::Deserialize;

    actions!(
        agent,
        [
            /// Opens the agent settings UI.
            #[action(deprecated_aliases = ["agent::OpenConfiguration"])]
            OpenSettings,
            /// Resets the agent onboarding state.
            ResetOnboarding,
            /// Starts a chat conversation with the agent.
            Chat,
            /// Toggles the language model selector dropdown.
            #[action(deprecated_aliases = ["assistant::ToggleModelSelector", "assistant2::ToggleModelSelector"])]
            ToggleModelSelector,
            /// Cycles through favorited models in the ACP model selector.
            CycleFavoriteModels,
            /// Triggers re-authentication on Gemini
            ReauthenticateAgent,
            /// Logs out of the current external agent
            LogoutAgent,
            /// Add the current selection as context for threads in the agent panel.
            #[action(deprecated_aliases = ["assistant::QuoteSelection", "agent::QuoteSelection"])]
            AddSelectionToThread,
            /// Resets the agent panel zoom levels (agent UI and buffer font sizes).
            ResetAgentZoom,
            /// Pastes clipboard content without any formatting.
            PasteRaw,
        ]
    );

    /// Selects the agent used for new threads in the agent panel, without
    /// opening the panel. The selected agent is launched the next time the
    /// panel is opened.
    #[derive(Clone, PartialEq, Deserialize, JsonSchema, Action)]
    #[action(namespace = agent)]
    #[serde(deny_unknown_fields)]
    pub struct SelectAgent {
        /// The id of the agent to select.
        pub agent: String,
    }

    /// Opens a new agent thread with the provided branch diff for review.
    #[derive(Clone, PartialEq, Deserialize, JsonSchema, Action)]
    #[action(namespace = agent)]
    #[serde(deny_unknown_fields)]
    pub struct ReviewBranchDiff {
        /// The full text of the diff to review.
        pub diff_text: SharedString,
        /// The base ref that the diff was computed against (e.g. "main").
        pub base_ref: SharedString,
    }

    /// A single merge conflict region extracted from a file.
    #[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
    pub struct ConflictContent {
        pub file_path: String,
        pub conflict_text: String,
        pub ours_branch_name: String,
        pub theirs_branch_name: String,
    }

    /// Opens a new agent thread to resolve specific merge conflicts.
    #[derive(Clone, PartialEq, Deserialize, JsonSchema, Action)]
    #[action(namespace = agent)]
    #[serde(deny_unknown_fields)]
    pub struct ResolveConflictsWithAgent {
        /// Individual conflicts with their full text.
        pub conflicts: Vec<ConflictContent>,
    }

    /// Opens a new agent thread to resolve merge conflicts in the given file paths.
    #[derive(Clone, PartialEq, Deserialize, JsonSchema, Action)]
    #[action(namespace = agent)]
    #[serde(deny_unknown_fields)]
    pub struct ResolveConflictedFilesWithAgent {
        /// File paths with unresolved conflicts (for project-wide resolution).
        pub conflicted_file_paths: Vec<String>,
    }
}

pub mod assistant {
    use gpui::actions;

    actions!(
        agent,
        [
            /// Toggles the agent panel.
            Toggle,
            #[action(deprecated_aliases = ["assistant::ToggleFocus"])]
            ToggleFocus,
            FocusAgent,
            /// Opens the skill creator window for creating a new skill.
            OpenSkillCreator,
            /// Opens the skill creator window to import a skill from a GitHub URL.
            CreateSkillFromUrl,
            /// Opens the user-global AGENTS.md rules file.
            #[action(name = "OpenGlobalAGENTS.mdRules")]
            OpenGlobalAgentsMdRules,
            /// Opens the project AGENTS.md rules file.
            #[action(name = "OpenProjectAGENTS.mdRules")]
            OpenProjectAgentsMdRules,
            /// Opens the skills manager in the settings window.
            #[action(deprecated_aliases = ["agent::OpenRulesLibrary", "assistant::OpenRulesLibrary", "assistant::DeployPromptLibrary"])]
            ManageSkills,
        ]
    );
}

/// Opens the recent projects interface.
#[derive(PartialEq, Clone, Deserialize, Default, JsonSchema, Action)]
#[action(namespace = projects)]
#[serde(deny_unknown_fields)]
pub struct OpenRecent {
    #[serde(default)]
    pub create_new_window: Option<bool>,
}

/// Creates a project from a selected template.
#[derive(PartialEq, Clone, Deserialize, Default, JsonSchema, Action)]
#[action(namespace = projects)]
#[serde(deny_unknown_fields)]
pub struct OpenRemote {
    #[serde(default)]
    pub from_existing_connection: bool,
    #[serde(default)]
    pub create_new_window: Option<bool>,
}

/// Opens the dev container connection modal.
#[derive(PartialEq, Clone, Deserialize, Default, JsonSchema, Action)]
#[action(namespace = projects)]
#[serde(deny_unknown_fields)]
pub struct OpenDevContainer;

/// Where to spawn the task in the UI.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RevealTarget {
    /// In the central pane group, "main" editor area.
    Center,
    /// In the terminal dock, "regular" terminal items' place.
    #[default]
    Dock,
}

/// Spawns a task with name or opens tasks modal.
#[derive(Debug, PartialEq, Clone, Deserialize, JsonSchema, Action)]
#[action(namespace = task)]
#[serde(untagged)]
pub enum Spawn {
    /// Spawns a task by the name given.
    ByName {
        task_name: String,
        #[serde(default)]
        reveal_target: Option<RevealTarget>,
    },
    /// Spawns a task by the tag given.
    ByTag {
        task_tag: String,
        #[serde(default)]
        reveal_target: Option<RevealTarget>,
    },
    /// Spawns a task via modal's selection.
    ViaModal {
        /// Selected task's `reveal_target` property override.
        #[serde(default)]
        reveal_target: Option<RevealTarget>,
    },
}

impl Spawn {
    pub fn modal() -> Self {
        Self::ViaModal {
            reveal_target: None,
        }
    }
}

/// Reruns the last task.
#[derive(PartialEq, Clone, Deserialize, Default, JsonSchema, Action)]
#[action(namespace = task)]
#[serde(deny_unknown_fields)]
pub struct Rerun {
    /// Controls whether the task context is reevaluated prior to execution of a task.
    /// If it is not, environment variables such as ZED_COLUMN, ZED_FILE are gonna be the same as in the last execution of a task
    /// If it is, these variables will be updated to reflect current state of editor at the time task::Rerun is executed.
    /// default: false
    #[serde(default)]
    pub reevaluate_context: bool,
    /// Overrides `allow_concurrent_runs` property of the task being reran.
    /// Default: null
    #[serde(default)]
    pub allow_concurrent_runs: Option<bool>,
    /// Overrides `use_new_terminal` property of the task being reran.
    /// Default: null
    #[serde(default)]
    pub use_new_terminal: Option<bool>,

    /// If present, rerun the task with this ID, otherwise rerun the last task.
    #[serde(skip)]
    pub task_id: Option<String>,
}

pub mod outline {
    use std::sync::OnceLock;

    use gpui::{AnyView, App, Window, actions};

    actions!(
        outline,
        [
            #[action(name = "Toggle")]
            ToggleOutline
        ]
    );
    /// A pointer to outline::toggle function, exposed here to sewer the breadcrumbs <-> outline dependency.
    pub static TOGGLE_OUTLINE: OnceLock<fn(AnyView, &mut Window, &mut App)> = OnceLock::new();
}

actions!(
    zed_predict_onboarding,
    [
        /// Opens the Zed Predict onboarding modal.
        OpenZedPredictOnboarding
    ]
);
actions!(
    call_hierarchy,
    [ShowIncomingCalls, ShowOutgoingCalls, ToggleDirection]
);

pub mod debug_panel {
    use gpui::actions;
    actions!(
        debug_panel,
        [
            /// Toggles the debug panel.
            Toggle,
            /// Toggles focus on the debug panel.
            ToggleFocus
        ]
    );
}

actions!(
    debugger,
    [
        /// Toggles the enabled state of a breakpoint.
        ToggleEnableBreakpoint,
        /// Removes a breakpoint.
        UnsetBreakpoint,
        /// Opens the project debug tasks configuration.
        OpenProjectDebugTasks,
    ]
);

pub mod vim {
    use gpui::actions;

    actions!(
        vim,
        [
            /// Opens the default keymap file.
            OpenDefaultKeymap
        ]
    );
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WslConnectionOptions {
    pub distro_name: String,
    pub user: Option<String>,
}

// `debug_assertions` makes the actions visible for the docs preprocessor
#[cfg(any(debug_assertions, target_os = "windows"))]
pub mod wsl_actions {
    use gpui::Action;
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Opens a folder inside Wsl.
    #[derive(PartialEq, Clone, Deserialize, Default, JsonSchema, Action)]
    #[action(namespace = projects)]
    #[serde(deny_unknown_fields)]
    pub struct OpenFolderInWsl {
        #[serde(default)]
        pub create_new_window: Option<bool>,
    }

    /// Open a wsl distro.
    #[derive(PartialEq, Clone, Deserialize, Default, JsonSchema, Action)]
    #[action(namespace = projects)]
    #[serde(deny_unknown_fields)]
    pub struct OpenWsl {
        #[serde(default)]
        pub create_new_window: Option<bool>,
    }
}

pub mod preview {
    pub mod markdown {
        use gpui::actions;

        actions!(
            markdown,
            [
                /// Opens a markdown preview for the current file.
                OpenPreview,
                /// Opens a markdown preview in a split pane.
                OpenPreviewToTheSide,
            ]
        );
    }

    pub mod svg {
        use gpui::actions;

        actions!(
            svg,
            [
                /// Opens an SVG preview for the current file.
                OpenPreview,
                /// Opens an SVG preview in a split pane.
                OpenPreviewToTheSide,
            ]
        );
    }
}

pub mod agents_sidebar {
    use gpui::{Action, actions};
    use schemars::JsonSchema;
    use serde::Deserialize;

    /// Toggles the thread switcher popup when the sidebar is focused.
    #[derive(PartialEq, Clone, Deserialize, JsonSchema, Default, Action)]
    #[action(namespace = agents_sidebar)]
    #[serde(deny_unknown_fields)]
    pub struct ToggleThreadSwitcher {
        #[serde(default)]
        pub select_last: bool,
    }

    actions!(
        agents_sidebar,
        [
            /// Moves focus to the sidebar's search/filter editor.
            FocusSidebarFilter,
            /// Opens the modal that imports threads from external agents.
            ImportThreads,
        ]
    );
}

pub mod notebook {
    use gpui::actions;

    actions!(
        notebook,
        [
            /// Opens a Jupyter notebook file.
            OpenNotebook,
            /// Runs all cells in the notebook.
            RunAll,
            /// Runs the current cell and stays on it.
            Run,
            /// Runs the current cell and advances to the next cell.
            RunAndAdvance,
            /// Clears all cell outputs.
            ClearOutputs,
            /// Moves the current cell up.
            MoveCellUp,
            /// Moves the current cell down.
            MoveCellDown,
            /// Adds a new markdown cell.
            AddMarkdownBlock,
            /// Adds a new code cell.
            AddCodeBlock,
            /// Deletes the current cell.
            DeleteCell,
            /// Restarts the kernel.
            RestartKernel,
            /// Interrupts the current execution.
            InterruptKernel,
            /// Move down in cells.
            NotebookMoveDown,
            /// Move up in cells.
            NotebookMoveUp,
            /// Enters the current cell's editor (edit mode).
            EnterEditMode,
            /// Exits the cell editor and returns to cell command mode.
            EnterCommandMode,
        ]
    );
}

pub mod git_panel {
    use gpui::actions;

    actions!(
        git_panel,
        [
            /// Toggles focus on the git panel.
            ToggleFocus,
        ]
    );
}
