use collab_ui::collab_panel;
use gpui::{App, Menu, MenuItem, OsAction};
use project::DisableAiSettings;
use release_channel::ReleaseChannel;
use settings::Settings;
use terminal_view::terminal_panel;
use zed_actions::{Quit, assistant, debug_panel, dev, git_panel, project_panel};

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

    vec![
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
                MenuItem::action("New", workspace::NewFile),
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
                MenuItem::action("Insert Code…", zed_actions::rails::InsertCode),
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
                MenuItem::submenu(Menu::new("Rails").items([
                    MenuItem::action("Generate…", zed_actions::rails::Generate),
                    MenuItem::separator(),
                    MenuItem::submenu(Menu::new("Interact").items([
                        MenuItem::action("Console", zed_actions::rails::Console),
                        MenuItem::action("DB Console", zed_actions::rails::DatabaseConsole),
                        MenuItem::separator(),
                        MenuItem::action("Run Code…", zed_actions::rails::RunCode),
                        MenuItem::action("Run Script…", zed_actions::rails::RunScript),
                        MenuItem::separator(),
                        MenuItem::action("Run Boot", zed_actions::rails::Boot),
                    ])),
                    MenuItem::submenu(Menu::new("Inspect").items([
                        MenuItem::action("Routes…", zed_actions::rails::Routes),
                        MenuItem::action("About", zed_actions::rails::About),
                        MenuItem::action("Initializers", zed_actions::rails::Initializers),
                        MenuItem::action("Middleware", zed_actions::rails::Middleware),
                        MenuItem::action("Stats", zed_actions::rails::Stats),
                    ])),
                    MenuItem::submenu(Menu::new("Assets").items([
                        MenuItem::action("Precompile", zed_actions::rails::AssetsPrecompile),
                        MenuItem::action("Clean", zed_actions::rails::AssetsClean),
                        MenuItem::action("Clobber", zed_actions::rails::AssetsClobber),
                        MenuItem::separator(),
                        MenuItem::action("Reveal", zed_actions::rails::AssetsReveal),
                        MenuItem::action("Reveal Full Paths", zed_actions::rails::AssetsRevealFull),
                    ])),
                    MenuItem::submenu(Menu::new("Database").items([
                        MenuItem::submenu(Menu::new("Setup").items([
                            MenuItem::action("Create", zed_actions::rails::DatabaseCreate),
                            MenuItem::action("Create All", zed_actions::rails::DatabaseCreateAll),
                            MenuItem::action("Drop", zed_actions::rails::DatabaseDrop),
                            MenuItem::action("Drop All", zed_actions::rails::DatabaseDropAll),
                            MenuItem::separator(),
                            MenuItem::action("Seed", zed_actions::rails::DatabaseSeed),
                            MenuItem::action(
                                "Replant Seeds",
                                zed_actions::rails::DatabaseSeedReplant,
                            ),
                            MenuItem::separator(),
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
                                "Migrate Status",
                                zed_actions::rails::DatabaseMigrateStatus,
                            ),
                        ])),
                        MenuItem::submenu(Menu::new("Schema").items([
                            MenuItem::action("Dump", zed_actions::rails::DatabaseSchemaDump),
                            MenuItem::action("Load", zed_actions::rails::DatabaseSchemaLoad),
                        ])),
                        MenuItem::submenu(Menu::new("Other").items([
                            MenuItem::action("Version", zed_actions::rails::DatabaseVersion),
                            MenuItem::action(
                                "Load Fixtures",
                                zed_actions::rails::DatabaseFixturesLoad,
                            ),
                            MenuItem::action(
                                "Change Database System…",
                                zed_actions::rails::DatabaseSystemChange,
                            ),
                            MenuItem::action(
                                "Encryption Init",
                                zed_actions::rails::DatabaseEncryptionInit,
                            ),
                        ])),
                    ])),
                    MenuItem::submenu(Menu::new("Other").items([
                        MenuItem::action("Notes", zed_actions::rails::Notes),
                        MenuItem::action(
                            "Notes by Annotation…",
                            zed_actions::rails::NotesByAnnotation,
                        ),
                        MenuItem::separator(),
                        MenuItem::action("Clear Tmp", zed_actions::rails::TmpClear),
                        MenuItem::action("Clear Cache", zed_actions::rails::TmpCacheClear),
                        MenuItem::action("Clear Sockets", zed_actions::rails::TmpSocketsClear),
                        MenuItem::action(
                            "Clear Screenshots",
                            zed_actions::rails::TmpScreenshotsClear,
                        ),
                        MenuItem::action("Create Tmp Directories", zed_actions::rails::TmpCreate),
                        MenuItem::separator(),
                        MenuItem::action("Generate Secret", zed_actions::rails::Secret),
                        MenuItem::action("Edit Credentials", zed_actions::rails::CredentialsEdit),
                        MenuItem::action("Show Credentials", zed_actions::rails::CredentialsShow),
                    ])),
                ])),
                MenuItem::submenu(Menu::new("Bundler").items([
                    MenuItem::action("Install", zed_actions::bundle::Install),
                    MenuItem::separator(),
                    MenuItem::action("Add…", zed_actions::bundle::Add),
                    MenuItem::action("Remove…", zed_actions::bundle::Remove),
                    MenuItem::separator(),
                    MenuItem::action("Outdated", zed_actions::bundle::Outdated),
                    MenuItem::action("Update…", zed_actions::bundle::UpdateGems),
                    MenuItem::action("Update All", zed_actions::bundle::Update),
                    MenuItem::separator(),
                    MenuItem::action("Open…", zed_actions::bundle::Open),
                ])),
                MenuItem::submenu(Menu::new("Kamal").items([
                    MenuItem::action("Setup", zed_actions::kamal::Setup),
                    MenuItem::action("Deploy", zed_actions::kamal::Deploy),
                    MenuItem::action("Redeploy", zed_actions::kamal::Redeploy),
                    MenuItem::separator(),
                    MenuItem::submenu(Menu::new("Interact").items([
                        MenuItem::action("Console", zed_actions::kamal::Console),
                        MenuItem::action("DB Console", zed_actions::kamal::DatabaseConsole),
                        MenuItem::action("Shell", zed_actions::kamal::Shell),
                        MenuItem::separator(),
                        MenuItem::action("Logs", zed_actions::kamal::Logs),
                    ])),
                    MenuItem::submenu(Menu::new("Inspect").items([
                        MenuItem::action("Details", zed_actions::kamal::Details),
                        MenuItem::action("Containers", zed_actions::kamal::Containers),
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
                    ])),
                    MenuItem::submenu(Menu::new("Other").items([
                        MenuItem::action("Release Lock", zed_actions::kamal::LockRelease),
                        MenuItem::action("Prune", zed_actions::kamal::Prune),
                        MenuItem::action("Registry Login", zed_actions::kamal::RegistryLogin),
                        MenuItem::separator(),
                        MenuItem::action("Remove", zed_actions::kamal::Remove),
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
    ]
}
