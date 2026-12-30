use collab_ui::collab_panel;
use gpui::{App, Menu, MenuItem, OsAction};
use project::DisableAiSettings;
use release_channel::ReleaseChannel;
use settings::Settings;
use terminal_view::terminal_panel;
use zed_actions::{Quit, assistant, debug_panel, dev, git_panel, project_panel};

/// An item that opens the dialog of the Rails generator `generator`.
fn generate(label: &'static str, generator: &str) -> MenuItem {
    MenuItem::action(
        label,
        zed_actions::rails::GenerateWith {
            generator: generator.to_string(),
        },
    )
}

/// File > New: an empty file and what's made most days, each opening its
/// generator's dialog, with the other generators under More.
fn new_menu() -> Menu {
    Menu::new("New").items([
        MenuItem::action("File", workspace::NewFile),
        MenuItem::separator(),
        MenuItem::action("Model…", zed_actions::rails::GenerateModel),
        MenuItem::action("Migration…", zed_actions::rails::GenerateMigration),
        MenuItem::action("Controller…", zed_actions::rails::GenerateController),
        MenuItem::action("Scaffold…", zed_actions::rails::GenerateScaffold),
        generate("Stimulus Controller…", "stimulus"),
        generate("Job…", "job"),
        MenuItem::separator(),
        MenuItem::submenu(Menu::new("More").items([
            generate("Resource…", "resource"),
            generate("Scaffold Controller…", "scaffold_controller"),
            generate("Helper…", "helper"),
            MenuItem::separator(),
            generate("Mailer…", "mailer"),
            generate("Mailbox…", "mailbox"),
            generate("Channel…", "channel"),
            MenuItem::separator(),
            generate("Integration Test…", "integration_test"),
            generate("System Test…", "system_test"),
            generate("Benchmark…", "benchmark"),
            MenuItem::separator(),
            generate("Authentication…", "authentication"),
            generate("Rake Task…", "task"),
            generate("Custom Generator…", "generator"),
        ])),
    ])
}

pub fn app_menus(cx: &mut App) -> Vec<Menu> {
    let mut view_items = vec![
        MenuItem::action(
            "Zoom In",
            zed_actions::IncreaseBufferFontSize { persist: false },
        ),
        MenuItem::action(
            "Zoom Out",
            zed_actions::DecreaseBufferFontSize { persist: false },
        ),
        MenuItem::action(
            "Reset Zoom",
            zed_actions::ResetBufferFontSize { persist: false },
        ),
        MenuItem::action(
            "Reset All Zoom",
            zed_actions::ResetAllZoom { persist: false },
        ),
        MenuItem::separator(),
        MenuItem::action("Toggle Left Dock", workspace::ToggleLeftDock),
        MenuItem::action("Toggle Right Dock", workspace::ToggleRightDock),
        MenuItem::action("Toggle Bottom Dock", workspace::ToggleBottomDock),
        MenuItem::action("Toggle All Docks", workspace::ToggleAllDocks),
        MenuItem::submenu(Menu {
            name: "Editor Layout".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Split Up", workspace::SplitUp::default()),
                MenuItem::action("Split Down", workspace::SplitDown::default()),
                MenuItem::action("Split Left", workspace::SplitLeft::default()),
                MenuItem::action("Split Right", workspace::SplitRight::default()),
            ],
        }),
        MenuItem::separator(),
        MenuItem::action("Project Panel", project_panel::ToggleFocus),
        MenuItem::action("Outline Panel", outline_panel::ToggleFocus),
        MenuItem::action("Collab Panel", collab_panel::ToggleFocus),
        MenuItem::action("Terminal Panel", terminal_panel::Toggle),
        MenuItem::action("Debugger Panel", debug_panel::ToggleFocus),
    ];

    if !DisableAiSettings::get_global(cx).disable_ai {
        view_items.push(MenuItem::action("Agent Panel", assistant::ToggleFocus));
    }

    view_items.extend([
        MenuItem::action("Git Panel", git_panel::ToggleFocus),
        MenuItem::separator(),
        MenuItem::action("Diagnostics", diagnostics::Deploy),
        MenuItem::separator(),
    ]);

    if ReleaseChannel::try_global(cx) == Some(ReleaseChannel::Dev) {
        view_items.push(MenuItem::action(
            "Toggle GPUI Inspector",
            dev::ToggleInspector,
        ));
        view_items.push(MenuItem::separator());
    }

    let mut menus = vec![
        Menu {
            name: "Zed".into(),
            disabled: false,
            items: vec![
                MenuItem::action("About Zed on Rails", zed_actions::About),
                MenuItem::action("Check for Updates", auto_update::Check),
                MenuItem::separator(),
                MenuItem::submenu(Menu::new("Settings").items([
                    MenuItem::action("Open Settings", zed_actions::OpenSettings),
                    MenuItem::action("Open Settings File", super::OpenSettingsFile),
                    MenuItem::action("Open Project Settings", zed_actions::OpenProjectSettings),
                    MenuItem::action("Open Project Settings File", super::OpenProjectSettingsFile),
                    MenuItem::action("Open Default Settings", super::OpenDefaultSettings),
                    MenuItem::separator(),
                    MenuItem::action("Open Keymap", zed_actions::OpenKeymap),
                    MenuItem::action("Open Keymap File", zed_actions::OpenKeymapFile),
                    MenuItem::action("Open Default Key Bindings", zed_actions::OpenDefaultKeymap),
                    MenuItem::separator(),
                    MenuItem::action(
                        "Select Theme...",
                        zed_actions::theme_selector::Toggle::default(),
                    ),
                    MenuItem::action(
                        "Select Icon Theme...",
                        zed_actions::icon_theme_selector::Toggle::default(),
                    ),
                ])),
                MenuItem::separator(),
                #[cfg(target_os = "macos")]
                MenuItem::os_submenu("Services", gpui::SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Extensions", zed_actions::Extensions::default()),
                #[cfg(not(target_os = "windows"))]
                MenuItem::action("Install CLI", install_cli::InstallCliBinary),
                MenuItem::separator(),
                #[cfg(target_os = "macos")]
                MenuItem::action("Hide Zed on Rails", super::Hide),
                #[cfg(target_os = "macos")]
                MenuItem::action("Hide Others", super::HideOthers),
                #[cfg(target_os = "macos")]
                MenuItem::action("Show All", super::ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Zed on Rails", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            disabled: false,
            items: vec![
                MenuItem::submenu(new_menu()),
                MenuItem::action("New Window", workspace::NewWindow),
                MenuItem::action("New Project…", zed_actions::rails::NewProject),
                MenuItem::separator(),
                #[cfg(not(target_os = "macos"))]
                MenuItem::action("Open File...", workspace::OpenFiles),
                MenuItem::action(
                    if cfg!(not(target_os = "macos")) {
                        "Open Folder..."
                    } else {
                        "Open…"
                    },
                    workspace::Open::default(),
                ),
                MenuItem::action("Open Recent…", zed_actions::OpenRecent::default()),
                MenuItem::action("Open Remote…", zed_actions::OpenRemote::default()),
                MenuItem::separator(),
                MenuItem::action("Add Folder to Project…", workspace::AddFolderToProject),
                MenuItem::separator(),
                MenuItem::action("Save", workspace::Save { save_intent: None }),
                MenuItem::action("Save As…", workspace::SaveAs),
                MenuItem::action("Save All", workspace::SaveAll { save_intent: None }),
                MenuItem::separator(),
                MenuItem::action(
                    "Close Editor",
                    workspace::CloseActiveItem {
                        save_intent: None,
                        close_pinned: true,
                    },
                ),
                MenuItem::action("Close Project", workspace::CloseProject),
                MenuItem::action("Close Window", workspace::CloseWindow),
            ],
        },
        Menu {
            name: "Edit".into(),
            disabled: false,
            items: vec![
                MenuItem::os_action("Undo", editor::actions::Undo, OsAction::Undo),
                MenuItem::os_action("Redo", editor::actions::Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", editor::actions::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", editor::actions::Copy, OsAction::Copy),
                MenuItem::action("Copy and Trim", editor::actions::CopyAndTrim),
                MenuItem::os_action("Paste", editor::actions::Paste, OsAction::Paste),
                MenuItem::separator(),
                MenuItem::action("Find", search::buffer_search::Deploy::find()),
                MenuItem::action("Find in Project", workspace::DeploySearch::default()),
                MenuItem::separator(),
                MenuItem::action("Insert Code", zed_actions::rails::InsertCode),
                MenuItem::action(
                    "Toggle Line Comment",
                    editor::actions::ToggleComments::default(),
                ),
            ],
        },
        Menu {
            name: "Selection".into(),
            disabled: false,
            items: vec![
                MenuItem::os_action(
                    "Select All",
                    editor::actions::SelectAll,
                    OsAction::SelectAll,
                ),
                MenuItem::action("Expand Selection", editor::actions::SelectLargerSyntaxNode),
                MenuItem::action("Shrink Selection", editor::actions::SelectSmallerSyntaxNode),
                MenuItem::action("Select Next Sibling", editor::actions::SelectNextSyntaxNode),
                MenuItem::action(
                    "Select Previous Sibling",
                    editor::actions::SelectPreviousSyntaxNode,
                ),
                MenuItem::separator(),
                MenuItem::action(
                    "Add Cursor Above",
                    editor::actions::AddSelectionAbove {
                        skip_soft_wrap: true,
                    },
                ),
                MenuItem::action(
                    "Add Cursor Below",
                    editor::actions::AddSelectionBelow {
                        skip_soft_wrap: true,
                    },
                ),
                MenuItem::action(
                    "Select Next Occurrence",
                    editor::actions::SelectNext {
                        replace_newest: false,
                    },
                ),
                MenuItem::action(
                    "Select Previous Occurrence",
                    editor::actions::SelectPrevious {
                        replace_newest: false,
                    },
                ),
                MenuItem::action("Select All Occurrences", editor::actions::SelectAllMatches),
                MenuItem::separator(),
                MenuItem::action("Move Line Up", editor::actions::MoveLineUp),
                MenuItem::action("Move Line Down", editor::actions::MoveLineDown),
                MenuItem::action("Duplicate Selection", editor::actions::DuplicateLineDown),
            ],
        },
        Menu {
            name: "View".into(),
            disabled: false,
            items: view_items,
        },
        Menu {
            name: "Go".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Back", workspace::GoBack),
                MenuItem::action("Forward", workspace::GoForward),
                MenuItem::separator(),
                MenuItem::action("Command Palette...", zed_actions::command_palette::Toggle),
                MenuItem::separator(),
                MenuItem::action("Go to File...", workspace::ToggleFileFinder::default()),
                // MenuItem::action("Go to Symbol in Project", project_symbols::Toggle),
                MenuItem::action(
                    "Go to Symbol in Editor...",
                    zed_actions::outline::ToggleOutline,
                ),
                MenuItem::action("Go to Line/Column...", editor::actions::ToggleGoToLine),
                MenuItem::separator(),
                MenuItem::action(
                    "Go to Definition",
                    editor::actions::GoToDefinition::default(),
                ),
                MenuItem::action(
                    "Go to Declaration",
                    editor::actions::GoToDeclaration::default(),
                ),
                MenuItem::action(
                    "Go to Type Definition",
                    editor::actions::GoToTypeDefinition::default(),
                ),
                MenuItem::action(
                    "Find All References",
                    editor::actions::FindAllReferences::default(),
                ),
                MenuItem::action("Show Incoming Calls", call_hierarchy::ShowIncomingCalls),
                MenuItem::action("Show Outgoing Calls", call_hierarchy::ShowOutgoingCalls),
                MenuItem::separator(),
                MenuItem::action("Next Problem", editor::actions::GoToDiagnostic::default()),
                MenuItem::action(
                    "Previous Problem",
                    editor::actions::GoToPreviousDiagnostic::default(),
                ),
            ],
        },
        Menu {
            name: "Run".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Run Project", zed_actions::rails::Server),
                MenuItem::action("Run Tests", zed_actions::rails::RunAllTests),
                MenuItem::separator(),
                MenuItem::action("Migrate", zed_actions::rails::DatabaseMigrate),
                MenuItem::action("Console", zed_actions::rails::Console),
                MenuItem::separator(),
                MenuItem::submenu(Menu::new("Rails").items([
                    MenuItem::action("Generate…", zed_actions::rails::Generate),
                    MenuItem::action("Destroy…", zed_actions::rails::Destroy),
                    MenuItem::separator(),
                    MenuItem::submenu(Menu::new("Server").items([
                        MenuItem::action("Start", zed_actions::rails::Server),
                        MenuItem::action("Start…", zed_actions::rails::ServerWithOptions),
                        MenuItem::separator(),
                        MenuItem::action("Restart Running Server", zed_actions::rails::Restart),
                    ])),
                    MenuItem::submenu(Menu::new("Interact").items([
                        MenuItem::action("Console", zed_actions::rails::Console),
                        MenuItem::action("Sandbox Console", zed_actions::rails::ConsoleSandbox),
                        MenuItem::action("DB Console", zed_actions::rails::DatabaseConsole),
                        MenuItem::action(
                            "DB Console with Password",
                            zed_actions::rails::DatabaseConsoleWithPassword,
                        ),
                        MenuItem::separator(),
                        MenuItem::action("Run Code…", zed_actions::rails::RunCode),
                        MenuItem::action("Run Script…", zed_actions::rails::RunScript),
                        MenuItem::separator(),
                        MenuItem::action("Run Boot", zed_actions::rails::Boot),
                    ])),
                    MenuItem::submenu(Menu::new("Test").items([
                        MenuItem::action("Run Tests", zed_actions::rails::RunAllTests),
                        MenuItem::action("Run Tests…", zed_actions::rails::TestWithOptions),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Run Tests (Including System)",
                            zed_actions::rails::TestAll,
                        ),
                        MenuItem::action("Run System Tests", zed_actions::rails::TestSystem),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Reset Database and Run Tests",
                            zed_actions::rails::TestDatabase,
                        ),
                    ])),
                    MenuItem::submenu(Menu::new("Database").items([
                        MenuItem::submenu(Menu::new("Create and Seed").items([
                            MenuItem::action("Create", zed_actions::rails::DatabaseCreate),
                            MenuItem::action("Drop", zed_actions::rails::DatabaseDrop),
                            MenuItem::separator(),
                            MenuItem::action("Seed", zed_actions::rails::DatabaseSeed),
                            MenuItem::action(
                                "Replant Seeds",
                                zed_actions::rails::DatabaseSeedReplant,
                            ),
                            MenuItem::separator(),
                            MenuItem::action("Prepare", zed_actions::rails::DatabasePrepare),
                            MenuItem::action("Setup", zed_actions::rails::DatabaseSetup),
                            MenuItem::action("Reset", zed_actions::rails::DatabaseReset),
                        ])),
                        MenuItem::submenu(Menu::new("Migrations").items([
                            MenuItem::action("Migrate", zed_actions::rails::DatabaseMigrate),
                            MenuItem::action("Migrate Up…", zed_actions::rails::DatabaseMigrateUp),
                            MenuItem::action(
                                "Migrate Down…",
                                zed_actions::rails::DatabaseMigrateDown,
                            ),
                            MenuItem::separator(),
                            MenuItem::action("Rollback", zed_actions::rails::DatabaseRollback),
                            MenuItem::action(
                                "Rollback…",
                                zed_actions::rails::DatabaseRollbackSteps,
                            ),
                            MenuItem::separator(),
                            MenuItem::action(
                                "Migrate Redo",
                                zed_actions::rails::DatabaseMigrateRedo,
                            ),
                            MenuItem::action(
                                "Migrate Reset",
                                zed_actions::rails::DatabaseMigrateReset,
                            ),
                            MenuItem::action(
                                "Migrate Status",
                                zed_actions::rails::DatabaseMigrateStatus,
                            ),
                        ])),
                        MenuItem::submenu(Menu::new("Schema").items([
                            MenuItem::action("Dump", zed_actions::rails::DatabaseSchemaDump),
                            MenuItem::action("Load", zed_actions::rails::DatabaseSchemaLoad),
                            MenuItem::separator(),
                            MenuItem::action(
                                "Dump Cache",
                                zed_actions::rails::DatabaseSchemaCacheDump,
                            ),
                            MenuItem::action(
                                "Clear Cache",
                                zed_actions::rails::DatabaseSchemaCacheClear,
                            ),
                        ])),
                        MenuItem::submenu(Menu::new("Other").items([
                            MenuItem::action("Version", zed_actions::rails::DatabaseVersion),
                            MenuItem::action(
                                "Load Fixtures",
                                zed_actions::rails::DatabaseFixturesLoad,
                            ),
                            MenuItem::action(
                                "Set Environment",
                                zed_actions::rails::DatabaseEnvironmentSet,
                            ),
                            MenuItem::action(
                                "Change Database System…",
                                zed_actions::rails::DatabaseSystemChange,
                            ),
                            MenuItem::action(
                                "Generate Encryption Keys",
                                zed_actions::rails::DatabaseEncryptionInit,
                            ),
                        ])),
                    ])),
                    MenuItem::submenu(Menu::new("Assets").items([
                        MenuItem::action("Precompile", zed_actions::rails::AssetsPrecompile),
                        MenuItem::action("Clean…", zed_actions::rails::AssetsClean),
                        MenuItem::action("Clobber", zed_actions::rails::AssetsClobber),
                        MenuItem::separator(),
                        MenuItem::action("Reveal", zed_actions::rails::AssetsReveal),
                        MenuItem::action("Reveal Full Paths", zed_actions::rails::AssetsRevealFull),
                    ])),
                    MenuItem::submenu(Menu::new("Credentials").items([
                        MenuItem::action("Edit…", zed_actions::rails::CredentialsEdit),
                        MenuItem::action("Show…", zed_actions::rails::CredentialsShow),
                        MenuItem::action("Fetch…", zed_actions::rails::CredentialsFetch),
                        MenuItem::separator(),
                        MenuItem::action("Edit Encrypted File…", zed_actions::rails::EncryptedEdit),
                        MenuItem::action("Show Encrypted File…", zed_actions::rails::EncryptedShow),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Enable Readable Diffs",
                            zed_actions::rails::CredentialsDiffEnroll,
                        ),
                        MenuItem::action(
                            "Disable Readable Diffs",
                            zed_actions::rails::CredentialsDiffDisenroll,
                        ),
                        MenuItem::separator(),
                        MenuItem::action("Generate Secret", zed_actions::rails::Secret),
                    ])),
                    MenuItem::submenu(Menu::new("Solid Queue").items([
                        MenuItem::action("Start", zed_actions::rails::SolidQueueStart),
                        MenuItem::action(
                            "Check Configuration",
                            zed_actions::rails::SolidQueueCheck,
                        ),
                        MenuItem::action("Update Migrations", zed_actions::rails::SolidQueueUpdate),
                    ])),
                    MenuItem::submenu(Menu::new("JavaScript").items([
                        MenuItem::action("Build", zed_actions::rails::JavascriptBuild),
                        MenuItem::action("Clobber", zed_actions::rails::JavascriptClobber),
                        MenuItem::action(
                            "Install Dependencies",
                            zed_actions::rails::JavascriptInstall,
                        ),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Show Stimulus Manifest",
                            zed_actions::rails::StimulusManifestDisplay,
                        ),
                        MenuItem::action(
                            "Update Stimulus Manifest",
                            zed_actions::rails::StimulusManifestUpdate,
                        ),
                        MenuItem::separator(),
                        MenuItem::action("Yarn Install", zed_actions::rails::YarnInstall),
                    ])),
                    MenuItem::submenu(Menu::new("CSS").items([
                        MenuItem::action("Build", zed_actions::rails::CssBuild),
                        MenuItem::action("Clobber", zed_actions::rails::CssClobber),
                        MenuItem::action("Install Dependencies", zed_actions::rails::CssInstall),
                        MenuItem::separator(),
                        MenuItem::submenu(Menu::new("Tailwind").items([
                            MenuItem::action("Build", zed_actions::rails::TailwindBuild),
                            MenuItem::action("Watch", zed_actions::rails::TailwindWatch),
                            MenuItem::action("Clobber", zed_actions::rails::TailwindClobber),
                            MenuItem::separator(),
                            MenuItem::action(
                                "Create Engine Entry Points",
                                zed_actions::rails::TailwindEngines,
                            ),
                            MenuItem::action("Upgrade to v4", zed_actions::rails::TailwindUpgrade),
                        ])),
                        MenuItem::submenu(Menu::new("Dart Sass").items([
                            MenuItem::action("Build", zed_actions::rails::DartSassBuild),
                            MenuItem::action("Watch", zed_actions::rails::DartSassWatch),
                            MenuItem::action("Clobber", zed_actions::rails::DartSassClobber),
                        ])),
                    ])),
                    MenuItem::submenu(Menu::new("Install").items([
                        MenuItem::action("Action Text", zed_actions::rails::InstallActionText),
                        MenuItem::action(
                            "Active Storage",
                            zed_actions::rails::InstallActiveStorage,
                        ),
                        MenuItem::action(
                            "Action Mailbox",
                            zed_actions::rails::InstallActionMailbox,
                        ),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Action Text Migrations",
                            zed_actions::rails::InstallActionTextMigrations,
                        ),
                        MenuItem::action(
                            "Action Mailbox Migrations",
                            zed_actions::rails::InstallActionMailboxMigrations,
                        ),
                        MenuItem::separator(),
                        MenuItem::action("Solid Queue", zed_actions::rails::InstallSolidQueue),
                        MenuItem::action("Solid Cache", zed_actions::rails::InstallSolidCache),
                        MenuItem::action("Solid Cable", zed_actions::rails::InstallSolidCable),
                        MenuItem::separator(),
                        MenuItem::submenu(Menu::new("Turbo").items([
                            MenuItem::action("Detect Setup", zed_actions::rails::InstallTurbo),
                            MenuItem::separator(),
                            MenuItem::action(
                                "With Importmap",
                                zed_actions::rails::InstallTurboImportmap,
                            ),
                            MenuItem::action("With Bun", zed_actions::rails::InstallTurboBun),
                            MenuItem::action("With Node", zed_actions::rails::InstallTurboNode),
                        ])),
                        MenuItem::submenu(Menu::new("Stimulus").items([
                            MenuItem::action("Detect Setup", zed_actions::rails::InstallStimulus),
                            MenuItem::separator(),
                            MenuItem::action(
                                "With Importmap",
                                zed_actions::rails::InstallStimulusImportmap,
                            ),
                            MenuItem::action("With Bun", zed_actions::rails::InstallStimulusBun),
                            MenuItem::action("With Node", zed_actions::rails::InstallStimulusNode),
                        ])),
                        MenuItem::action("Importmap", zed_actions::rails::InstallImportmap),
                        MenuItem::submenu(Menu::new("JavaScript Bundler").items([
                            MenuItem::action("Bun", zed_actions::rails::InstallJavascriptBun),
                            MenuItem::action(
                                "esbuild",
                                zed_actions::rails::InstallJavascriptEsbuild,
                            ),
                            MenuItem::action("Rollup", zed_actions::rails::InstallJavascriptRollup),
                            MenuItem::action(
                                "Webpack",
                                zed_actions::rails::InstallJavascriptWebpack,
                            ),
                        ])),
                        MenuItem::submenu(Menu::new("CSS Bundler").items([
                            MenuItem::action("Tailwind", zed_actions::rails::InstallCssTailwind),
                            MenuItem::action("Bootstrap", zed_actions::rails::InstallCssBootstrap),
                            MenuItem::action("Bulma", zed_actions::rails::InstallCssBulma),
                            MenuItem::action("PostCSS", zed_actions::rails::InstallCssPostcss),
                            MenuItem::action("Sass", zed_actions::rails::InstallCssSass),
                        ])),
                        MenuItem::action("Tailwind", zed_actions::rails::InstallTailwind),
                        MenuItem::action("Dart Sass", zed_actions::rails::InstallDartSass),
                        MenuItem::separator(),
                        MenuItem::action("Dev Container", zed_actions::rails::InstallDevcontainer),
                    ])),
                    MenuItem::submenu(Menu::new("Project").items([
                        MenuItem::action(
                            "Update After Rails Upgrade",
                            zed_actions::rails::AppUpdate,
                        ),
                        MenuItem::action("Apply Template…", zed_actions::rails::AppTemplate),
                        MenuItem::separator(),
                        MenuItem::action("New Plugin…", zed_actions::rails::PluginNew),
                    ])),
                    MenuItem::submenu(Menu::new("Inspect").items([
                        MenuItem::action("Routes…", zed_actions::rails::Routes),
                        MenuItem::action("About", zed_actions::rails::About),
                        MenuItem::action("Version", zed_actions::rails::Version),
                        MenuItem::action("Initializers", zed_actions::rails::Initializers),
                        MenuItem::action("Middleware", zed_actions::rails::Middleware),
                        MenuItem::action("Stats", zed_actions::rails::Stats),
                        MenuItem::separator(),
                        MenuItem::action("Notes…", zed_actions::rails::Notes),
                        MenuItem::separator(),
                        MenuItem::action("Check Autoloading", zed_actions::rails::ZeitwerkCheck),
                        MenuItem::action("Time Zones…", zed_actions::rails::TimeZones),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Template Dependencies…",
                            zed_actions::rails::CacheDigestsDependencies,
                        ),
                    ])),
                    MenuItem::submenu(Menu::new("Other").items([
                        MenuItem::action("Clear Tmp", zed_actions::rails::TmpClear),
                        MenuItem::action("Clear Cache", zed_actions::rails::TmpCacheClear),
                        MenuItem::action("Clear Sockets", zed_actions::rails::TmpSocketsClear),
                        MenuItem::action(
                            "Clear Screenshots",
                            zed_actions::rails::TmpScreenshotsClear,
                        ),
                        MenuItem::action("Create Tmp Directories", zed_actions::rails::TmpCreate),
                        MenuItem::separator(),
                        MenuItem::action("Clear Logs", zed_actions::rails::LogClear),
                        MenuItem::action("Clear Log…", zed_actions::rails::LogClearSelected),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Toggle Development Caching",
                            zed_actions::rails::DevCache,
                        ),
                    ])),
                ])),
                MenuItem::submenu(Menu::new("Kamal").items([
                    MenuItem::action("Init", zed_actions::kamal::Init),
                    MenuItem::separator(),
                    MenuItem::action("Setup", zed_actions::kamal::Setup),
                    MenuItem::action("Deploy", zed_actions::kamal::Deploy),
                    MenuItem::action("Redeploy", zed_actions::kamal::Redeploy),
                    MenuItem::action("Rollback…", zed_actions::kamal::Rollback),
                    MenuItem::separator(),
                    MenuItem::action("Target…", zed_actions::kamal::Target),
                    MenuItem::separator(),
                    MenuItem::submenu(Menu::new("Interact").items([
                        MenuItem::action("Console", zed_actions::kamal::Console),
                        MenuItem::action("DB Console", zed_actions::kamal::DatabaseConsole),
                        MenuItem::action("Shell", zed_actions::kamal::Shell),
                        MenuItem::action("Exec…", zed_actions::kamal::Exec),
                        MenuItem::separator(),
                        MenuItem::action("Logs", zed_actions::kamal::Logs),
                        MenuItem::action("Logs…", zed_actions::kamal::LogsWithOptions),
                    ])),
                    MenuItem::submenu(Menu::new("Inspect").items([
                        MenuItem::action("Details", zed_actions::kamal::Details),
                        MenuItem::action("Containers", zed_actions::kamal::Containers),
                        MenuItem::action(
                            "Stale Containers",
                            zed_actions::kamal::AppStaleContainers,
                        ),
                        MenuItem::action("Images", zed_actions::kamal::AppImages),
                        MenuItem::action("Version", zed_actions::kamal::Version),
                        MenuItem::action("Audit", zed_actions::kamal::Audit),
                        MenuItem::action("Lock Status", zed_actions::kamal::LockStatus),
                        MenuItem::separator(),
                        MenuItem::action("Show Config", zed_actions::kamal::Config),
                    ])),
                    MenuItem::submenu(Menu::new("App").items([
                        MenuItem::action("Boot", zed_actions::kamal::AppBoot),
                        MenuItem::action("Start", zed_actions::kamal::AppStart),
                        MenuItem::action("Stop", zed_actions::kamal::AppStop),
                        MenuItem::separator(),
                        MenuItem::action("Maintenance Mode", zed_actions::kamal::Maintenance),
                        MenuItem::action("Live Mode", zed_actions::kamal::Live),
                        MenuItem::separator(),
                        MenuItem::action(
                            "Stop Stale Containers",
                            zed_actions::kamal::AppStopStaleContainers,
                        ),
                        MenuItem::action("Remove", zed_actions::kamal::AppRemove),
                    ])),
                    MenuItem::submenu(Menu::new("Build").items([
                        MenuItem::action("Push", zed_actions::kamal::BuildPush),
                        MenuItem::action("Pull", zed_actions::kamal::BuildPull),
                        MenuItem::action("Deliver", zed_actions::kamal::BuildDeliver),
                        MenuItem::action("Dev", zed_actions::kamal::BuildDev),
                        MenuItem::separator(),
                        MenuItem::action("Details", zed_actions::kamal::BuildDetails),
                        MenuItem::action("Create", zed_actions::kamal::BuildCreate),
                        MenuItem::action("Remove", zed_actions::kamal::BuildRemove),
                    ])),
                    MenuItem::submenu(Menu::new("Accessories").items([
                        MenuItem::action("Boot…", zed_actions::kamal::AccessoryBoot),
                        MenuItem::action("Reboot…", zed_actions::kamal::AccessoryReboot),
                        MenuItem::action("Restart…", zed_actions::kamal::AccessoryRestart),
                        MenuItem::action("Start…", zed_actions::kamal::AccessoryStart),
                        MenuItem::action("Stop…", zed_actions::kamal::AccessoryStop),
                        MenuItem::separator(),
                        MenuItem::action("Details…", zed_actions::kamal::AccessoryDetails),
                        MenuItem::action("Logs…", zed_actions::kamal::AccessoryLogs),
                        MenuItem::action("Exec…", zed_actions::kamal::AccessoryExec),
                        MenuItem::separator(),
                        MenuItem::action("Remove…", zed_actions::kamal::AccessoryRemove),
                    ])),
                    MenuItem::submenu(Menu::new("Proxy").items([
                        MenuItem::action("Boot", zed_actions::kamal::ProxyBoot),
                        MenuItem::action("Reboot", zed_actions::kamal::ProxyReboot),
                        MenuItem::action("Restart", zed_actions::kamal::ProxyRestart),
                        MenuItem::action("Start", zed_actions::kamal::ProxyStart),
                        MenuItem::action("Stop", zed_actions::kamal::ProxyStop),
                        MenuItem::separator(),
                        MenuItem::action("Details", zed_actions::kamal::ProxyDetails),
                        MenuItem::action("Logs", zed_actions::kamal::ProxyLogs),
                        MenuItem::separator(),
                        MenuItem::action("Remove", zed_actions::kamal::ProxyRemove),
                    ])),
                    MenuItem::submenu(Menu::new("Server").items([
                        MenuItem::action("Bootstrap", zed_actions::kamal::ServerBootstrap),
                        MenuItem::action("Exec…", zed_actions::kamal::ServerExec),
                    ])),
                    MenuItem::submenu(Menu::new("Registry").items([
                        MenuItem::action("Login", zed_actions::kamal::RegistryLogin),
                        MenuItem::action("Logout", zed_actions::kamal::RegistryLogout),
                        MenuItem::separator(),
                        MenuItem::action("Setup", zed_actions::kamal::RegistrySetup),
                        MenuItem::action("Remove", zed_actions::kamal::RegistryRemove),
                    ])),
                    MenuItem::submenu(Menu::new("Secrets").items([
                        MenuItem::action("Fetch…", zed_actions::kamal::SecretsFetch),
                        MenuItem::action("Extract…", zed_actions::kamal::SecretsExtract),
                        MenuItem::separator(),
                        MenuItem::action("Print", zed_actions::kamal::SecretsPrint),
                    ])),
                    MenuItem::submenu(Menu::new("Other").items([
                        MenuItem::action("Acquire Lock…", zed_actions::kamal::LockAcquire),
                        MenuItem::action("Release Lock", zed_actions::kamal::LockRelease),
                        MenuItem::separator(),
                        MenuItem::action("Prune All", zed_actions::kamal::Prune),
                        MenuItem::action("Prune Images", zed_actions::kamal::PruneImages),
                        MenuItem::action("Prune Containers", zed_actions::kamal::PruneContainers),
                        MenuItem::separator(),
                        MenuItem::action("Docs…", zed_actions::kamal::Docs),
                        MenuItem::action("Kamal Version", zed_actions::kamal::KamalVersion),
                        MenuItem::separator(),
                        MenuItem::action("Remove", zed_actions::kamal::Remove),
                    ])),
                ])),
                MenuItem::submenu(Menu::new("Bundler").items([
                    MenuItem::action("Install", zed_actions::bundle::Install),
                    MenuItem::action("Install…", zed_actions::bundle::InstallWithOptions),
                    MenuItem::action("Check", zed_actions::bundle::Check),
                    MenuItem::separator(),
                    MenuItem::action("Add…", zed_actions::bundle::Add),
                    MenuItem::action("Remove…", zed_actions::bundle::Remove),
                    MenuItem::separator(),
                    MenuItem::action("Outdated", zed_actions::bundle::Outdated),
                    MenuItem::action("Outdated…", zed_actions::bundle::OutdatedWithOptions),
                    MenuItem::action("Update", zed_actions::bundle::Update),
                    MenuItem::action("Update…", zed_actions::bundle::UpdateWithOptions),
                    MenuItem::separator(),
                    MenuItem::action("Exec…", zed_actions::bundle::Exec),
                    MenuItem::separator(),
                    MenuItem::submenu(Menu::new("Gems").items([
                        MenuItem::action("List", zed_actions::bundle::List),
                        MenuItem::action("Info…", zed_actions::bundle::Info),
                        MenuItem::action("Show Path…", zed_actions::bundle::Show),
                        MenuItem::action("Open…", zed_actions::bundle::Open),
                        MenuItem::separator(),
                        MenuItem::action("Licenses", zed_actions::bundle::Licenses),
                        MenuItem::action("Funding", zed_actions::bundle::Fund),
                        MenuItem::separator(),
                        MenuItem::action("Binstubs…", zed_actions::bundle::Binstubs),
                    ])),
                    MenuItem::submenu(Menu::new("Lockfile").items([
                        MenuItem::action("Lock", zed_actions::bundle::Lock),
                        MenuItem::separator(),
                        MenuItem::action("Platforms", zed_actions::bundle::Platform),
                        MenuItem::action("Add Platform…", zed_actions::bundle::LockAddPlatform),
                        MenuItem::action(
                            "Remove Platform…",
                            zed_actions::bundle::LockRemovePlatform,
                        ),
                    ])),
                    MenuItem::submenu(Menu::new("Config").items([
                        MenuItem::action("List", zed_actions::bundle::ConfigList),
                        MenuItem::action("Set…", zed_actions::bundle::ConfigSet),
                        MenuItem::action("Unset…", zed_actions::bundle::ConfigUnset),
                    ])),
                    MenuItem::submenu(Menu::new("Maintenance").items([
                        MenuItem::action("Doctor", zed_actions::bundle::Doctor),
                        MenuItem::separator(),
                        MenuItem::action("Cache", zed_actions::bundle::Cache),
                        MenuItem::action("Clean", zed_actions::bundle::Clean),
                    ])),
                    MenuItem::submenu(Menu::new("Plugins").items([
                        MenuItem::action("List", zed_actions::bundle::PluginList),
                        MenuItem::action("Install…", zed_actions::bundle::PluginInstall),
                        MenuItem::action("Uninstall…", zed_actions::bundle::PluginUninstall),
                    ])),
                    MenuItem::submenu(Menu::new("Other").items([
                        MenuItem::action("Environment", zed_actions::bundle::Env),
                        MenuItem::action("Issue Report", zed_actions::bundle::Issue),
                        MenuItem::action("Version", zed_actions::bundle::Version),
                        MenuItem::separator(),
                        MenuItem::action("Help…", zed_actions::bundle::Help),
                    ])),
                ])),
                MenuItem::submenu(Menu::new("Mise").items([
                    MenuItem::action("Install", zed_actions::mise::Install),
                    MenuItem::action("Install…", zed_actions::mise::InstallTool),
                    MenuItem::action("Trust", zed_actions::mise::Trust),
                    MenuItem::separator(),
                    MenuItem::action("Use…", zed_actions::mise::Use),
                    MenuItem::action("Unuse…", zed_actions::mise::Unuse),
                    MenuItem::action("List", zed_actions::mise::List),
                    MenuItem::separator(),
                    MenuItem::action("Outdated", zed_actions::mise::Outdated),
                    MenuItem::action("Upgrade", zed_actions::mise::Upgrade),
                    MenuItem::action("Upgrade…", zed_actions::mise::UpgradeTool),
                    MenuItem::action("Upgrade to Latest", zed_actions::mise::UpgradeBump),
                    MenuItem::separator(),
                    MenuItem::action("Run Task…", zed_actions::mise::RunTask),
                    MenuItem::action("Watch Task…", zed_actions::mise::WatchTask),
                    MenuItem::action("Tasks", zed_actions::mise::Tasks),
                    MenuItem::separator(),
                    MenuItem::action("Exec…", zed_actions::mise::Exec),
                    MenuItem::separator(),
                    MenuItem::submenu(Menu::new("Tools").items([
                        MenuItem::action("Versions…", zed_actions::mise::Versions),
                        MenuItem::action("Latest Version…", zed_actions::mise::Latest),
                        MenuItem::action("Info…", zed_actions::mise::ToolInfo),
                        MenuItem::separator(),
                        MenuItem::action("Where…", zed_actions::mise::Where),
                        MenuItem::action("Which…", zed_actions::mise::Which),
                        MenuItem::separator(),
                        MenuItem::action("Search…", zed_actions::mise::Search),
                        MenuItem::action("Registry", zed_actions::mise::Registry),
                        MenuItem::separator(),
                        MenuItem::action("Uninstall…", zed_actions::mise::Uninstall),
                    ])),
                    MenuItem::submenu(Menu::new("Environment").items([
                        MenuItem::action("Show", zed_actions::mise::Env),
                        MenuItem::action("Variables", zed_actions::mise::Variables),
                        MenuItem::separator(),
                        MenuItem::action("Set…", zed_actions::mise::SetVariable),
                        MenuItem::action("Unset…", zed_actions::mise::UnsetVariable),
                    ])),
                    MenuItem::submenu(Menu::new("Config").items([
                        MenuItem::action("Files", zed_actions::mise::ConfigFiles),
                        MenuItem::action("Format mise.toml", zed_actions::mise::Format),
                        MenuItem::separator(),
                        MenuItem::action("Untrust", zed_actions::mise::Untrust),
                        MenuItem::separator(),
                        MenuItem::action("Settings", zed_actions::mise::Settings),
                        MenuItem::action("Set Setting…", zed_actions::mise::SetSetting),
                        MenuItem::action("Aliases", zed_actions::mise::Aliases),
                    ])),
                    MenuItem::submenu(Menu::new("Plugins").items([
                        MenuItem::action("List", zed_actions::mise::Plugins),
                        MenuItem::action("Install…", zed_actions::mise::PluginInstall),
                        MenuItem::action("Update", zed_actions::mise::PluginUpdate),
                        MenuItem::action("Uninstall…", zed_actions::mise::PluginUninstall),
                        MenuItem::separator(),
                        MenuItem::action("Backends", zed_actions::mise::Backends),
                    ])),
                    MenuItem::submenu(Menu::new("Maintenance").items([
                        MenuItem::action("Doctor", zed_actions::mise::Doctor),
                        MenuItem::separator(),
                        MenuItem::action("Reshim", zed_actions::mise::Reshim),
                        MenuItem::action("Prune", zed_actions::mise::Prune),
                        MenuItem::action("Clear Cache", zed_actions::mise::ClearCache),
                        MenuItem::action("Lock", zed_actions::mise::Lock),
                    ])),
                    MenuItem::submenu(Menu::new("Other").items([
                        MenuItem::action("Bin Paths", zed_actions::mise::BinPaths),
                        MenuItem::separator(),
                        MenuItem::action("Self Update", zed_actions::mise::SelfUpdate),
                        MenuItem::action("Version", zed_actions::mise::Version),
                    ])),
                ])),
                MenuItem::separator(),
                MenuItem::action(
                    "Spawn Task",
                    zed_actions::Spawn::ViaModal {
                        reveal_target: None,
                    },
                ),
                MenuItem::action("Start Debugger", debugger_ui::Start),
                MenuItem::separator(),
                MenuItem::action("Edit tasks.json…", zed_actions::OpenProjectTasks),
                MenuItem::action("Edit debug.json…", zed_actions::OpenProjectDebugTasks),
                MenuItem::separator(),
                MenuItem::action("Continue", debugger_ui::Continue),
                MenuItem::action("Step Over", debugger_ui::StepOver),
                MenuItem::action("Step Into", debugger_ui::StepInto),
                MenuItem::action("Step Out", debugger_ui::StepOut),
                MenuItem::separator(),
                MenuItem::action("Toggle Breakpoint", editor::actions::ToggleBreakpoint),
                MenuItem::action("Edit Breakpoint", editor::actions::EditLogBreakpoint),
                MenuItem::action("Clear All Breakpoints", debugger_ui::ClearAllBreakpoints),
            ],
        },
        Menu {
            name: "Window".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Minimize", super::Minimize),
                MenuItem::action("Zoom", super::Zoom),
                MenuItem::separator(),
            ],
        },
        Menu {
            name: "Help".into(),
            disabled: false,
            items: vec![
                MenuItem::action(
                    "View Release Notes Locally",
                    auto_update_ui::ViewReleaseNotesLocally,
                ),
                MenuItem::action("View Telemetry", zed_actions::OpenTelemetryLog),
                MenuItem::action("View Dependency Licenses", zed_actions::OpenLicenses),
                MenuItem::action("Show Welcome", onboarding::ShowWelcome),
                MenuItem::separator(),
                MenuItem::action("File Bug Report...", zed_actions::feedback::FileBugReport),
                MenuItem::action("Request Feature...", zed_actions::feedback::RequestFeature),
                MenuItem::action("Email Us...", zed_actions::feedback::EmailZed),
                MenuItem::separator(),
                MenuItem::action(
                    "Documentation",
                    super::OpenBrowser {
                        url: "https://zed.dev/docs".into(),
                    },
                ),
                MenuItem::action("Zed Repository", feedback::OpenZedRepo),
                MenuItem::action(
                    "Zed Twitter",
                    super::OpenBrowser {
                        url: "https://twitter.com/zeddotdev".into(),
                    },
                ),
                MenuItem::action(
                    "Join the Team",
                    super::OpenBrowser {
                        url: "https://zed.dev/jobs".into(),
                    },
                ),
            ],
        },
    ];
    rails::disable_unavailable_commands(&mut menus, cx);
    menus
}
