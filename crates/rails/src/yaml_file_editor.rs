//! A visual editor of the YAML files Rails and Kamal generate in `config`:
//! `cable.yml`, `cache.yml`, `queue.yml`, `recurring.yml`, `storage.yml` and
//! `deploy.yml`. Each shows as a table of what it configures, such as the
//! storage services or the queue's workers, edited in dialogs that change only
//! the lines they must, so the file's comments, anchors and ERB stay as they
//! are.

use std::{
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::{LazyLock, OnceLock},
};

use anyhow::{Context as _, Result};
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, MouseButton, MouseDownEvent, Pixels, Render,
    ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::command_picker::project_command_output;
use crate::database_editor::{
    YamlEntry, anchors, deletion_range, display_value, entry_at, entry_header_end,
    entry_with_anchor, environment_note, is_merged, key_line, parse_yaml, yaml_scalar,
};
use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};
use crate::project_facts::Source;

actions!(
    yaml_file_editor,
    [
        /// Opens the dialog that edits the selected row.
        EditRow,
        /// Deletes the selected row.
        DeleteRow,
        /// Shows the code, with the cursor on the selected row.
        ShowRowInCode,
    ]
);

const INDENT: usize = 2;
const NAME_COLUMN_WIDTH: Pixels = px(220.);
const VALUE_COLUMN_WIDTH: Pixels = px(170.);
/// The choice of a choice field whose setting isn't in the file.
const NOT_SET: &str = "Not set";
/// The inherits choice of a mapping that merges nothing in.
const NO_MERGE: &str = "None";
/// The environment choice that names a new one in a text field.
const NEW_ENVIRONMENT: &str = "New environment";
/// The heading of `deploy.yml`'s settings that aren't in a section.
const GENERAL: &str = "General";

// The files

/// What a file's rows are.
#[derive(Clone, Copy)]
enum Rows {
    /// Its top-level mappings, such as the storage services.
    TopLevel,
    /// The mappings in each top-level mapping, such as the recurring tasks of
    /// each environment.
    Nested,
    /// The items of the lists in each top-level mapping, by the name an item
    /// shows as and the list's key, such as the queue's workers.
    ListItems(&'static [(&'static str, &'static str)]),
    /// Each setting with a value, anywhere in the file, as in `deploy.yml`.
    Settings,
}

#[derive(Clone, Copy)]
pub(crate) enum FieldKind {
    Text(&'static str),
    Choice(&'static [&'static str]),
    Switch,
    /// A list of plain values, typed separated by commas or spaces.
    List(&'static str),
    /// Text that the project's names, such as its databases, are offered
    /// for.
    Suggested(&'static str, Source),
    /// A job's class, offered from `app/jobs`, where a job's file name
    /// picked, as `cleanup`, is written as its class, `CleanupJob`.
    Job(&'static str),
    /// Several of the project's names, picked, written as a list.
    Picks(Source),
}

/// A setting a row's dialog has a field for.
#[derive(Clone, Copy)]
struct Field {
    /// Its key in the row, with dots between nested keys.
    key: &'static str,
    title: &'static str,
    description: &'static str,
    kind: FieldKind,
    /// The choice field, by key, and its choices under which it shows.
    shown_when: Option<(&'static str, &'static [&'static str])>,
    /// For list items: the names of the items that have it; all when empty.
    items: &'static [&'static str],
}

const fn field(
    key: &'static str,
    title: &'static str,
    description: &'static str,
    kind: FieldKind,
) -> Field {
    Field {
        key,
        title,
        description,
        kind,
        shown_when: None,
        items: &[],
    }
}

impl Field {
    const fn when(mut self, key: &'static str, choices: &'static [&'static str]) -> Self {
        self.shown_when = Some((key, choices));
        self
    }

    const fn of(mut self, items: &'static [&'static str]) -> Self {
        self.items = items;
        self
    }
}

/// A column of the table after the rows' names.
struct Column {
    title: &'static str,
    key: &'static str,
}

const fn column(title: &'static str, key: &'static str) -> Column {
    Column { title, key }
}

pub(crate) struct FileKind {
    file_name: &'static str,
    guide: &'static str,
    rows: Rows,
    /// What its rows are, as the message of an empty file names them.
    plural: &'static str,
    /// What a row is, such as Service, as its column's heading.
    name_title: &'static str,
    name_placeholder: &'static str,
    columns: &'static [Column],
    fields: &'static [Field],
    add_label: &'static str,
    add_tooltip: &'static str,
}

const CABLE_ADAPTERS: &[&str] = &["async", "test", "redis", "solid_cable", "postgresql"];

const CABLE: FileKind = FileKind {
    file_name: "cable.yml",
    guide: "https://guides.rubyonrails.org/action_cable_overview.html#configuration",
    rows: Rows::TopLevel,
    plural: "environments",
    name_title: "Environment",
    name_placeholder: "staging",
    columns: &[
        column("Adapter", "adapter"),
        column("URL", "url"),
        column("Database", "connects_to.database.writing"),
        column("Polling interval", "polling_interval"),
    ],
    fields: &[
        field(
            "adapter",
            "Adapter",
            "What broadcasts go through.",
            FieldKind::Choice(CABLE_ADAPTERS),
        ),
        field(
            "url",
            "URL",
            "The Redis server's URL.",
            FieldKind::Text("redis://localhost:6379/1"),
        )
        .when("adapter", &["redis"]),
        field(
            "channel_prefix",
            "Channel prefix",
            "Keeps apart the channels of apps that share the Redis server.",
            FieldKind::Text("my_app_production"),
        )
        .when("adapter", &["redis"]),
        field(
            "connects_to.database.writing",
            "Database",
            "The database in database.yml that keeps the messages.",
            FieldKind::Suggested("cable", Source::Databases),
        )
        .when("adapter", &["solid_cable"]),
        field(
            "polling_interval",
            "Polling interval",
            "How often it checks for new messages.",
            FieldKind::Text("0.1.seconds"),
        )
        .when("adapter", &["solid_cable"]),
        field(
            "message_retention",
            "Message retention",
            "How long it keeps messages.",
            FieldKind::Text("1.day"),
        )
        .when("adapter", &["solid_cable"]),
    ],
    add_label: "Add Environment",
    add_tooltip: "Adds an environment, such as staging.",
};

const CACHE: FileKind = FileKind {
    file_name: "cache.yml",
    guide: "https://github.com/rails/solid_cache#configuration",
    rows: Rows::TopLevel,
    plural: "environments",
    name_title: "Environment",
    name_placeholder: "staging",
    columns: &[
        column("Database", "database"),
        column("Max size", "store_options.max_size"),
        column("Max age", "store_options.max_age"),
        column("Namespace", "store_options.namespace"),
    ],
    fields: &[
        field(
            "database",
            "Database",
            "The database in database.yml that keeps the cache.",
            FieldKind::Suggested("cache", Source::Databases),
        ),
        field(
            "store_options.max_size",
            "Max size",
            "The most the cache holds before it removes its oldest entries.",
            FieldKind::Text("<%= 256.megabytes %>"),
        ),
        field(
            "store_options.max_age",
            "Max age",
            "How old, in seconds, an entry gets before it's removed.",
            FieldKind::Text("<%= 60.days.to_i %>"),
        ),
        field(
            "store_options.namespace",
            "Namespace",
            "Keeps apart the entries of environments that share a database.",
            FieldKind::Text("<%= Rails.env %>"),
        ),
    ],
    add_label: "Add Environment",
    add_tooltip: "Adds an environment, such as staging.",
};

const WORKER: &str = "Worker";
const DISPATCHER: &str = "Dispatcher";

const QUEUE: FileKind = FileKind {
    file_name: "queue.yml",
    guide: "https://github.com/rails/solid_queue#configuration",
    rows: Rows::ListItems(&[(WORKER, "workers"), (DISPATCHER, "dispatchers")]),
    plural: "processes",
    name_title: "Process",
    name_placeholder: "",
    columns: &[
        column("Queues", "queues"),
        column("Threads", "threads"),
        column("Processes", "processes"),
        column("Polling interval", "polling_interval"),
        column("Batch size", "batch_size"),
    ],
    fields: &[
        field(
            "queues",
            "Queues",
            "The queues it takes jobs from, such as * for all, or [ default, mailers ].",
            FieldKind::Text("*"),
        )
        .of(&[WORKER]),
        field(
            "threads",
            "Threads",
            "How many jobs it runs at once.",
            FieldKind::Text("3"),
        )
        .of(&[WORKER]),
        field(
            "processes",
            "Processes",
            "How many copies of it run.",
            FieldKind::Text("1"),
        )
        .of(&[WORKER]),
        field(
            "polling_interval",
            "Polling interval",
            "How often, in seconds, it checks for jobs.",
            FieldKind::Text("0.1"),
        ),
        field(
            "batch_size",
            "Batch size",
            "How many scheduled jobs it moves to their queues at a time.",
            FieldKind::Text("500"),
        )
        .of(&[DISPATCHER]),
        field(
            "concurrency_maintenance_interval",
            "Concurrency maintenance interval",
            "How often, in seconds, it releases blocked jobs whose limits ran out.",
            FieldKind::Text("600"),
        )
        .of(&[DISPATCHER]),
    ],
    add_label: "Add Process",
    add_tooltip: "Adds a worker or a dispatcher.",
};

const RECURRING: FileKind = FileKind {
    file_name: "recurring.yml",
    guide: "https://github.com/rails/solid_queue#recurring-tasks",
    rows: Rows::Nested,
    plural: "tasks",
    name_title: "Task",
    name_placeholder: "periodic_cleanup",
    columns: &[
        column("Schedule", "schedule"),
        column("Job", "class"),
        column("Command", "command"),
        column("Queue", "queue"),
    ],
    fields: &[
        field(
            "schedule",
            "Schedule",
            "When it runs, such as every hour or at 5am every day.",
            FieldKind::Text("every hour"),
        ),
        field(
            "class",
            "Job",
            "The job it enqueues.",
            FieldKind::Job("CleanupJob"),
        ),
        field(
            "command",
            "Command",
            "Ruby it runs in place of a job.",
            FieldKind::Text("SoftDeletedRecord.due.delete_all"),
        ),
        field(
            "args",
            "Arguments",
            "The arguments the job gets.",
            FieldKind::Text("[ 1000, { batch_size: 500 } ]"),
        ),
        field(
            "queue",
            "Queue",
            "The queue its job goes to.",
            FieldKind::Text("background"),
        ),
        field(
            "priority",
            "Priority",
            "Its job's priority.",
            FieldKind::Text("2"),
        ),
    ],
    add_label: "Add Task",
    add_tooltip: "Adds a task that runs on a schedule.",
};

const STORAGE_SERVICES: &[&str] = &["Disk", "S3", "GCS", "Mirror"];

const STORAGE: FileKind = FileKind {
    file_name: "storage.yml",
    guide: "https://guides.rubyonrails.org/active_storage_overview.html#setup",
    rows: Rows::TopLevel,
    plural: "services",
    name_title: "Service",
    name_placeholder: "amazon",
    columns: &[
        column("Kind", "service"),
        column("Root", "root"),
        column("Bucket", "bucket"),
        column("Region", "region"),
    ],
    fields: &[
        field(
            "service",
            "Kind",
            "Where it stores files.",
            FieldKind::Choice(STORAGE_SERVICES),
        ),
        field(
            "root",
            "Root",
            "The folder it stores files in.",
            FieldKind::Text("<%= Rails.root.join(\"storage\") %>"),
        )
        .when("service", &["Disk"]),
        field(
            "access_key_id",
            "Access key ID",
            "Best read from the credentials.",
            FieldKind::Text("<%= Rails.application.credentials.dig(:aws, :access_key_id) %>"),
        )
        .when("service", &["S3"]),
        field(
            "secret_access_key",
            "Secret access key",
            "Best read from the credentials.",
            FieldKind::Text("<%= Rails.application.credentials.dig(:aws, :secret_access_key) %>"),
        )
        .when("service", &["S3"]),
        field(
            "region",
            "Region",
            "The bucket's region.",
            FieldKind::Text("us-east-1"),
        )
        .when("service", &["S3"]),
        field(
            "endpoint",
            "Endpoint",
            "The URL of a server that works like S3, such as Cloudflare R2.",
            FieldKind::Text("https://example.r2.cloudflarestorage.com"),
        )
        .when("service", &["S3"]),
        field(
            "project",
            "Project",
            "The Google Cloud project.",
            FieldKind::Text("your_project"),
        )
        .when("service", &["GCS"]),
        field(
            "credentials",
            "Credentials",
            "The key file of the service account.",
            FieldKind::Text("<%= Rails.root.join(\"path/to/gcs.keyfile\") %>"),
        )
        .when("service", &["GCS"]),
        field(
            "bucket",
            "Bucket",
            "The bucket it stores files in.",
            FieldKind::Text("your_own_bucket-<%= Rails.env %>"),
        )
        .when("service", &["S3", "GCS"]),
        field(
            "primary",
            "Primary",
            "The service it reads from and writes to first.",
            FieldKind::Suggested("local", Source::StorageServices),
        )
        .when("service", &["Mirror"]),
        field(
            "mirrors",
            "Mirrors",
            "The services it also writes to.",
            FieldKind::Picks(Source::StorageServices),
        )
        .when("service", &["Mirror"]),
        field(
            "public",
            "Public",
            "Whether its files have public URLs that don't expire.",
            FieldKind::Switch,
        ),
    ],
    add_label: "Add Service",
    add_tooltip: "Adds a service, such as Amazon S3.",
};

const DEPLOY: FileKind = FileKind {
    file_name: "deploy.yml",
    guide: "https://kamal-deploy.org/docs/configuration/overview/",
    rows: Rows::Settings,
    plural: "settings",
    name_title: "Setting",
    name_placeholder: "proxy.host",
    columns: &[],
    // Its settings are in `KAMAL_SETTINGS`.
    fields: &[],
    add_label: "Add Setting",
    add_tooltip: "Adds a setting, such as proxy.host.",
};

const COP_ENABLED: &[&str] = &["true", "false", "pending"];

const RUBOCOP: FileKind = FileKind {
    file_name: ".rubocop.yml",
    guide: "https://docs.rubocop.org/rubocop/configuration.html",
    rows: Rows::TopLevel,
    plural: "cops",
    name_title: "Cop",
    name_placeholder: "Layout/SpaceInsideArrayLiteralBrackets",
    columns: &[
        column("Enabled", "Enabled"),
        column("Style", "EnforcedStyle"),
        column("Max", "Max"),
        column("Exclude", "Exclude"),
    ],
    fields: &[
        field(
            "Enabled",
            "Enabled",
            "Whether the cop runs; pending ones run only when new cops are enabled.",
            FieldKind::Choice(COP_ENABLED),
        ),
        field(
            "EnforcedStyle",
            "Style",
            "The style the cop enforces, among those it supports.",
            FieldKind::Text("double_quotes"),
        ),
        field(
            "Max",
            "Max",
            "The most the cop allows, such as a line's length.",
            FieldKind::Text("120"),
        ),
        field(
            "Include",
            "Include",
            "The only files it checks, separated by commas or spaces.",
            FieldKind::List("app/**/*.rb"),
        ),
        field(
            "Exclude",
            "Exclude",
            "Files it skips, separated by commas or spaces.",
            FieldKind::List("db/schema.rb, bin/*"),
        ),
        field(
            "Severity",
            "Severity",
            "How serious its offenses are.",
            FieldKind::Choice(&[
                "info",
                "refactor",
                "convention",
                "warning",
                "error",
                "fatal",
            ]),
        ),
        field(
            "AutoCorrect",
            "Autocorrect",
            "Whether it fixes its offenses on its own: always, contextual or never.",
            FieldKind::Choice(&["always", "contextual", "never"]),
        ),
    ],
    add_label: "Add Cop",
    add_tooltip: "Configures a cop, such as turning one off.",
};

/// The key of `.rubocop.yml` whose settings apply to every cop.
const ALL_COPS: &str = "AllCops";

const ALL_COPS_FIELDS: &[Field] = &[
    field(
        "TargetRubyVersion",
        "Target Ruby version",
        "The Ruby version the code is checked for. Leave empty to read it from .ruby-version or the Gemfile.lock.",
        FieldKind::Text("3.4"),
    ),
    field(
        "NewCops",
        "New cops",
        "Whether the cops a RuboCop update adds run before they're configured.",
        FieldKind::Choice(&["enable", "disable", "pending"]),
    ),
    field(
        "Exclude",
        "Exclude",
        "Files no cop checks, separated by commas or spaces.",
        FieldKind::List("db/schema.rb, vendor/**/*"),
    ),
    field(
        "SuggestExtensions",
        "Suggest extensions",
        "Whether RuboCop suggests the gems with more cops for the gems the app uses.",
        FieldKind::Switch,
    ),
];

/// What RuboCop's own settings, its `config/default.yml`, say of a cop.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CopDefaults {
    name: &'static str,
    /// The styles it supports, when it enforces one.
    styles: &'static [&'static str],
    has_style: bool,
    has_max: bool,
}

/// The cops of the RuboCop the first `.rubocop.yml` opened bundles, read
/// once. Their names and styles live as long as the app does, as the
/// dialogs' fields take them.
static RUBOCOP_COPS: OnceLock<Vec<CopDefaults>> = OnceLock::new();
static RUBOCOP_COP_NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_string().into_boxed_str())
}

/// The cops RuboCop's settings `text` configure.
fn parse_cop_defaults(text: &str) -> Vec<CopDefaults> {
    let Some(entries) = parse_yaml(text) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter(|entry| entry.key.contains('/') && entry.is_mapping())
        .map(|entry| {
            let styles = child(entry, "SupportedStyles")
                .and_then(|styles| plain_list(text, styles))
                .unwrap_or_default()
                .iter()
                .map(|style| leak(style))
                .collect::<Vec<_>>();
            CopDefaults {
                name: leak(&entry.key),
                styles: Box::leak(styles.into_boxed_slice()),
                has_style: child(entry, "EnforcedStyle").is_some(),
                has_max: child(entry, "Max").is_some(),
            }
        })
        .collect()
}

fn cop_defaults(name: &str) -> Option<&'static CopDefaults> {
    RUBOCOP_COPS.get()?.iter().find(|cop| cop.name == name)
}

/// Whether the cop `name` takes the setting `key`, as far as RuboCop's
/// settings, once read, tell.
fn cop_takes(name: &str, key: &str) -> bool {
    if RUBOCOP_COPS.get().is_none() {
        return true;
    }
    match key {
        "EnforcedStyle" => cop_defaults(name).is_some_and(|cop| cop.has_style),
        "Max" => cop_defaults(name).is_some_and(|cop| cop.has_max),
        _ => true,
    }
}

const KINDS: &[&FileKind] = &[
    &CABLE, &CACHE, &QUEUE, &RECURRING, &STORAGE, &DEPLOY, &RUBOCOP,
];

/// The settings of `deploy.yml` that take a value, from Kamal's
/// configuration reference: `path | BOOL, LIST or TEXT | example |
/// description`. `servers.web` and `accessories.db` stand for any role and
/// accessory.
const KAMAL_SETTINGS_TABLE: &str = r##"
service | TEXT | my_app | The name of the app, which its containers are named after.
image | TEXT | my-user/my_app | The name of the image, pushed to the registry.
volumes | LIST | my_app_storage:/rails/storage | Volumes mounted into the app's containers.
registry.server | TEXT | ghcr.io | The registry's host; a localhost one is started locally. Docker Hub when unset.
registry.username | TEXT | my-user | The user it signs in to the registry as.
registry.password | LIST | KAMAL_REGISTRY_PASSWORD | The secret that holds the registry's password.
servers.web | LIST | 192.168.0.1 | The hosts the web role runs on.
servers.web.hosts | LIST | 192.168.0.1 | The hosts of a role that has other settings.
servers.web.cmd | TEXT | bin/jobs | The command the role's containers run.
servers.web.stop_timeout | TEXT | 30 | Seconds it waits after SIGTERM before stopping the role's containers.
servers.web.proxy | BOOL | false | Whether the role's containers run behind the proxy.
servers.web.asset_path | TEXT | /rails/public/assets | The role's asset path, in place of the app's.
servers.job.hosts | LIST | 192.168.0.1 | The hosts the job role runs on.
servers.job.cmd | TEXT | bin/jobs | The command the job role runs.
env.secret | LIST | RAILS_MASTER_KEY | Environment variables set from the secrets; NAME:SECRET aliases one.
asset_path | TEXT | /rails/public/assets | Where assets are bridged between versions, to avoid 404s.
hooks_path | TEXT | .kamal/hooks | The folder of the hooks. .kamal/hooks when unset.
hooks_output | TEXT | :verbose | Whether hooks show their output: :quiet or :verbose.
secrets_path | TEXT | .kamal/secrets | Where the secrets are. .kamal/secrets when unset.
error_pages_path | TEXT | public | The app's folder of 404, 500, 502, 503 and 504 pages.
require_destination | BOOL | true | Whether deploys must name a destination.
primary_role | TEXT | web | The role that runs the proxy and the primary app. web when unset.
allow_empty_roles | BOOL | true | Whether roles may have no servers.
retain_containers | TEXT | 5 | How many old containers and images it keeps.
minimum_version | TEXT | 2.0.0 | The oldest Kamal that can deploy with this configuration.
readiness_delay | TEXT | 7 | Seconds it waits for containers with no proxy or healthcheck to start.
deploy_timeout | TEXT | 30 | Seconds a new container has to become ready.
drain_timeout | TEXT | 30 | Seconds an old container has to finish its requests.
stop_timeout | TEXT | 30 | Seconds it waits after SIGTERM before stopping a container.
run_directory | TEXT | .kamal | The folder on the hosts for Kamal's files. .kamal when unset.
ssh.user | TEXT | app | The user it connects to the hosts as. root when unset.
ssh.port | TEXT | 22 | The port it connects to the hosts on.
ssh.proxy | TEXT | root@proxy-host | A host it connects through, as user@host.
ssh.proxy_command | TEXT | ssh -W %h:%p user@proxy | A command it connects through, for older SSH versions.
ssh.log_level | TEXT | debug | How much SSH logs. fatal when unset.
ssh.keys_only | BOOL | true | Whether it uses only the keys listed, not others from ssh-agent.
ssh.keys | LIST | ~/.ssh/id.pem | The private key files it signs in with.
ssh.key_data | LIST | SSH_PRIVATE_KEY | The secrets that hold private keys.
ssh.config | TEXT | ~/.ssh/myconfig | Whether it loads SSH's config files, or which: true, false or a path.
ssh.forward_agent | BOOL | false | Whether it forwards the local SSH agent to the hosts.
builder.arch | LIST | amd64 | The architectures it builds for: amd64, arm64 or both.
builder.remote | TEXT | ssh://docker@docker-builder | A server that builds for an architecture other than this machine's.
builder.local | BOOL | false | Whether it builds locally when it can, rather than always on the remote.
builder.pack.builder | TEXT | heroku/builder:24 | The image that builds with Cloud Native Buildpacks.
builder.pack.buildpacks | LIST | heroku/ruby, heroku/procfile | The buildpacks it builds with.
builder.cache.type | TEXT | registry | Where the build cache is kept: gha or registry.
builder.cache.options | TEXT | mode=max | Options of the registry cache.
builder.cache.image | TEXT | my_app-build-cache | The image of the registry cache.
builder.context | TEXT | . | What it builds from. A clean clone of the repository when unset.
builder.dockerfile | TEXT | Dockerfile.production | The Dockerfile it builds. Dockerfile when unset.
builder.target | TEXT | production | The Dockerfile's stage it builds.
builder.secrets | LIST | GITHUB_TOKEN | The secrets the build can read.
builder.ssh | TEXT | default=$SSH_AUTH_SOCK | The SSH agent or keys the build can use.
builder.driver | TEXT | docker | The build driver. docker-container when unset.
builder.provenance | TEXT | mode=max | The provenance attestation of the build, or false for none.
builder.sbom | BOOL | true | Whether it generates a software bill of materials.
accessories.db.service | TEXT | mysql | The accessory's container name. The app's and the accessory's when unset.
accessories.db.image | TEXT | mysql:8.0 | The image the accessory runs.
accessories.db.host | TEXT | 192.168.0.2 | The host the accessory runs on.
accessories.db.hosts | LIST | 192.168.0.2 | The hosts the accessory runs on.
accessories.db.role | TEXT | web | The role whose hosts run the accessory.
accessories.db.roles | LIST | web | The roles whose hosts run the accessory.
accessories.db.tag | TEXT | writer | The host tag of the hosts that run the accessory.
accessories.db.tags | LIST | writer, reader | The host tags of the hosts that run the accessory.
accessories.db.cmd | TEXT | bin/mysqld | The command the accessory runs.
accessories.db.port | TEXT | 127.0.0.1:3306:3306 | The port it publishes; with no IP, on every interface.
accessories.db.env.secret | LIST | MYSQL_ROOT_PASSWORD | The accessory's environment variables set from the secrets.
accessories.db.files | LIST | config/my.cnf:/etc/mysql/my.cnf | Files uploaded to the host and mounted; ERB in them runs.
accessories.db.directories | LIST | data:/var/lib/mysql | Folders made on the host and mounted.
accessories.db.volumes | LIST | /path/to/logs:/var/log/mysql | Other volumes mounted as they are.
accessories.db.network | TEXT | kamal | The Docker network the accessory joins. kamal when unset.
proxy.host | TEXT | app.example.com | The host name the app answers on.
proxy.hosts | LIST | app.example.com, www.example.com | The host names the app answers on.
proxy.app_port | TEXT | 3000 | The port the app listens on in its container. 80 when unset.
proxy.ssl | BOOL | true | Whether it gets a Let's Encrypt certificate and serves HTTPS, on one server.
proxy.ssl.certificate_pem | TEXT | CERTIFICATE_PEM | The secret that holds a certificate of your own.
proxy.ssl.private_key_pem | TEXT | PRIVATE_KEY_PEM | The secret that holds the certificate's private key.
proxy.ssl_redirect | BOOL | false | Whether it redirects HTTP to HTTPS when serving HTTPS.
proxy.forward_headers | BOOL | true | Whether it forwards X-Forwarded-For and X-Forwarded-Proto.
proxy.response_timeout | TEXT | 30 | Seconds a request has to complete.
proxy.path_prefix | TEXT | /api | The path prefixes it routes to the app, separated by commas.
proxy.path_prefixes | LIST | /api, /oauth_callback | The path prefixes it routes to the app.
proxy.strip_path_prefix | BOOL | false | Whether it takes the prefix off the path it forwards.
proxy.healthcheck.interval | TEXT | 1 | Seconds between healthchecks while deploying.
proxy.healthcheck.path | TEXT | /up | The path of the healthcheck. /up when unset.
proxy.healthcheck.timeout | TEXT | 5 | Seconds a healthcheck has to answer.
proxy.buffering.requests | BOOL | true | Whether it buffers request bodies.
proxy.buffering.responses | BOOL | true | Whether it buffers response bodies.
proxy.buffering.max_request_body | TEXT | 40_000_000 | The largest request body, in bytes, it buffers.
proxy.buffering.max_response_body | TEXT | 0 | The largest response body, in bytes; 0 for no limit.
proxy.buffering.memory | TEXT | 1_000_000 | The bytes it buffers in memory before using the disk.
proxy.logging.request_headers | LIST | Cache-Control, X-Forwarded-Proto | The request headers it logs.
proxy.logging.response_headers | LIST | X-Request-ID, X-Request-Start | The response headers it logs.
proxy.run.http_port | TEXT | 80 | The port the proxy serves HTTP on.
proxy.run.https_port | TEXT | 443 | The port the proxy serves HTTPS on.
proxy.run.metrics_port | TEXT | 9090 | The port of the proxy's Prometheus metrics.
proxy.run.debug | BOOL | true | Whether the proxy logs for debugging.
proxy.run.log_max_size | TEXT | 10m | The largest the proxy's log gets.
proxy.run.publish | BOOL | false | Whether the proxy's ports are published on the host.
proxy.run.bind_ips | LIST | 0.0.0.0 | The IPs its ports are published on.
proxy.run.registry | TEXT | registry:4443 | The registry of the proxy's image. Docker Hub when unset.
proxy.run.repository | TEXT | basecamp/kamal-proxy | The repository of the proxy's image.
proxy.run.version | TEXT | v0.10.5 | The version of the proxy's image.
sshkit.max_concurrent_starts | TEXT | 30 | The most SSH connections it starts at once.
sshkit.pool_idle_timeout | TEXT | 900 | Seconds an idle SSH connection stays open.
sshkit.dns_retries | TEXT | 3 | How often it retries a failed DNS lookup; 0 for never.
boot.limit | TEXT | 25% | How many hosts restart at once, as a number or a percentage.
boot.wait | TEXT | 10 | Seconds it waits between groups of hosts.
boot.parallel_roles | BOOL | true | Whether a host's roles start at the same time.
logging.driver | TEXT | json-file | Docker's logging driver for the containers.
output.otel.endpoint | TEXT | http://otel-gateway:4318 | An OpenTelemetry endpoint that gets the deploy's logs.
output.file.path | TEXT | /var/log/kamal/ | A folder it writes each deploy's log to.
aliases.console | TEXT | app exec --interactive --reuse "bin/rails console" | A command bin/kamal runs by a name of its own.
"##;

/// The settings of `deploy.yml` the editor knows, as fields.
static KAMAL_SETTINGS: LazyLock<Vec<Field>> = LazyLock::new(|| {
    KAMAL_SETTINGS_TABLE
        .lines()
        .filter_map(parse_kamal_setting)
        .collect()
});

static KAMAL_SETTING_PATHS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| KAMAL_SETTINGS.iter().map(|field| field.key).collect());

fn parse_kamal_setting(line: &'static str) -> Option<Field> {
    let mut parts = line.splitn(4, '|').map(str::trim);
    let key = parts.next().filter(|key| !key.is_empty())?;
    let kind = parts.next()?;
    let example = parts.next()?;
    let description = parts.next()?;
    let kind = match kind {
        "BOOL" => FieldKind::Switch,
        "LIST" => FieldKind::List(example),
        "TEXT" => FieldKind::Text(example),
        _ => return None,
    };
    Some(field(key, key, description, kind))
}

/// The setting `key`, with the role or accessory it names read as the
/// table's `web` or `db`.
fn kamal_setting(key: &str) -> Option<&'static Field> {
    let key = key.trim();
    let generic = match key.split('.').collect::<Vec<_>>().as_slice() {
        ["servers", _] => "servers.web".to_string(),
        ["servers", _, rest @ ..] => format!("servers.web.{}", rest.join(".")),
        ["accessories", _, rest @ ..] => format!("accessories.db.{}", rest.join(".")),
        _ => key.to_string(),
    };
    KAMAL_SETTINGS
        .iter()
        .find(|field| field.key == key)
        .or_else(|| KAMAL_SETTINGS.iter().find(|field| field.key == generic))
}

/// The kind of the file at `path`, relative to its worktree.
pub(crate) fn file_kind(path: &str) -> Option<&'static FileKind> {
    KINDS.iter().copied().find(|kind| {
        // A dotfile such as `.rubocop.yml` is at the app's root.
        let kind_path = if kind.file_name.starts_with('.') {
            kind.file_name.to_string()
        } else {
            format!("config/{}", kind.file_name)
        };
        path == kind_path || path.ends_with(&format!("/{kind_path}"))
    })
}

impl FileKind {
    fn field(&self, key: &str) -> Option<&'static Field> {
        if matches!(self.rows, Rows::Settings) {
            return kamal_setting(key);
        }
        let fields: &'static [Field] = self.fields;
        fields.iter().find(|field| field.key == key).or_else(|| {
            self.is_rubocop()
                .then(|| ALL_COPS_FIELDS.iter().find(|field| field.key == key))
                .flatten()
        })
    }

    fn is_rubocop(&self) -> bool {
        self.file_name == RUBOCOP.file_name
    }

    /// The fields of the row `name`: those of `AllCops`, or the file's.
    fn fields_of(&self, name: &str) -> &'static [Field] {
        if self.is_rubocop() && name == ALL_COPS {
            ALL_COPS_FIELDS
        } else {
            self.fields
        }
    }

    /// The keys a row's values are read for.
    fn keys(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        let columns: &'static [Column] = self.columns;
        let all_cops: &'static [Field] = if self.is_rubocop() {
            ALL_COPS_FIELDS
        } else {
            &[]
        };
        for key in columns
            .iter()
            .map(|column| column.key)
            .chain(self.fields.iter().map(|field| field.key))
            .chain(all_cops.iter().map(|field| field.key))
        {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }
}

// Reading the rows

/// A value of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowValue {
    pub(crate) text: String,
    /// Whether it comes from the settings the row merges in.
    pub(crate) inherited: bool,
    /// Whether it goes on over lines the editor doesn't change.
    pub(crate) multiline: bool,
    /// For a list of plain values: its items.
    list: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RowId {
    /// A mapping, or a setting, by where it is among the file's keys.
    Entry(Vec<usize>),
    /// An item of the list `list` in the top-level mapping `entry`.
    Item {
        entry: usize,
        list: String,
        item: usize,
    },
    /// An item the top-level mapping `entry` takes from the list `list` of
    /// the mapping `source` it merges in, as an environment of `queue.yml`
    /// takes the shared workers.
    MergedItem {
        entry: usize,
        source: usize,
        list: String,
        item: usize,
    },
    /// A cop `.rubocop.yml` takes from a gem's settings and doesn't set.
    Inherited(String),
}

#[derive(Clone, Debug)]
struct Row {
    id: RowId,
    /// The heading it shows under: the top-level mapping's index, or `None`
    /// for `deploy.yml`'s settings outside any section.
    group: Option<usize>,
    name: String,
    /// For a list item: the name its kind shows as, such as Worker.
    item_kind: Option<&'static str>,
    values: Vec<(String, RowValue)>,
}

impl Row {
    fn value(&self, key: &str) -> Option<&RowValue> {
        self.values
            .iter()
            .find(|(value_key, _)| value_key == key)
            .map(|(_, value)| value)
    }
}

fn child<'a>(entry: &'a YamlEntry, key: &str) -> Option<&'a YamlEntry> {
    entry.children.iter().find(|child| child.key == key)
}

fn descend<'a>(entry: &'a YamlEntry, segments: &[&str]) -> Option<&'a YamlEntry> {
    let (first, rest) = segments.split_first()?;
    let found = child(entry, first)?;
    if rest.is_empty() {
        Some(found)
    } else {
        descend(found, rest)
    }
}

/// The items of `entry`'s value when it's a list of plain values, written
/// as `[a, b]` or one `- a` per line.
fn plain_list(text: &str, entry: &YamlEntry) -> Option<Vec<String>> {
    if !entry.children.is_empty() {
        return None;
    }
    if let Some(inner) = entry
        .value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        if inner.contains(['[', '{']) {
            return None;
        }
        return Some(
            inner
                .split(',')
                .map(|item| display_value(item.trim()))
                .filter(|item| !item.is_empty())
                .collect(),
        );
    }
    if !entry.multiline || !entry.value.is_empty() {
        return None;
    }
    let body = text.get(entry_header_end(text, entry).min(entry.lines.end)..entry.lines.end)?;
    let mut items = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let item = trimmed.strip_prefix("- ")?.trim();
        if key_line(item, 0).is_some() || item.starts_with(['[', '{']) {
            return None;
        }
        items.push(display_value(item));
    }
    Some(items)
}

fn row_value(text: &str, entry: &YamlEntry, inherited: bool) -> RowValue {
    let list = plain_list(text, entry);
    RowValue {
        text: match &list {
            Some(items) => items.join(", "),
            None if entry.multiline => "…".to_string(),
            None => display_value(&entry.value),
        },
        inherited,
        multiline: entry.multiline && list.is_none(),
        list,
    }
}

/// The value at `key`, with dots between nested keys, of the mapping
/// `entry`: its own, or one of the settings it merges in.
pub(crate) fn lookup(
    text: &str,
    entries: &[YamlEntry],
    entry: &YamlEntry,
    key: &str,
) -> Option<RowValue> {
    let segments = key.split('.').collect::<Vec<_>>();
    let mut source = Some(entry);
    let mut inherited = false;
    let mut seen = Vec::new();
    while let Some(current) = source {
        if let Some(found) = descend(current, &segments) {
            if found.is_mapping() {
                return None;
            }
            return Some(row_value(text, found, inherited));
        }
        let anchor = current.merged()?;
        if seen.contains(&anchor) {
            break;
        }
        seen.push(anchor);
        source = entry_with_anchor(entries, anchor);
        inherited = true;
    }
    None
}

/// A `- key: value` item of a list of mappings, such as a queue worker.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ListItem {
    lines: Range<usize>,
    /// The column its keys start at.
    key_indent: usize,
    keys: Vec<ItemKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ItemKey {
    key: String,
    value: String,
    value_range: Range<usize>,
    /// Where its key starts.
    start: usize,
    lines: Range<usize>,
    multiline: bool,
}

/// The items of the list `list`, when they're mappings.
fn list_items(text: &str, list: &YamlEntry) -> Vec<ListItem> {
    let body_start = entry_header_end(text, list).min(list.lines.end);
    let Some(body) = text.get(body_start..list.lines.end) else {
        return Vec::new();
    };
    let mut items: Vec<ListItem> = Vec::new();
    let mut offset = body_start;
    for raw_line in body.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix('-')
            .filter(|rest| rest.is_empty() || rest.starts_with(' '))
        {
            let key_indent = indent + 1 + (rest.len() - rest.trim_start().len());
            let mut item = ListItem {
                lines: line_start..offset,
                key_indent,
                keys: Vec::new(),
            };
            if let Some(key) = item_key(
                rest.trim_start(),
                line_start + key_indent,
                line_start..offset,
            ) {
                item.keys.push(key);
            }
            items.push(item);
            continue;
        }
        let Some(item) = items.last_mut() else {
            continue;
        };
        item.lines.end = offset;
        if indent == item.key_indent
            && let Some(key) = item_key(trimmed, line_start + indent, line_start..offset)
        {
            item.keys.push(key);
        } else if let Some(last) = item.keys.last_mut() {
            last.lines.end = offset;
            last.multiline = true;
        }
    }
    items
}

fn item_key(line: &str, start: usize, lines: Range<usize>) -> Option<ItemKey> {
    let (key, _, value, value_range) = key_line(line, start)?;
    Some(ItemKey {
        multiline: value.is_empty(),
        key,
        value,
        value_range,
        start,
        lines,
    })
}

/// The top-level keys of `.rubocop.yml` that configure RuboCop rather than
/// a cop.
const RUBOCOP_DIRECTIVES: &[&str] = &[
    "inherit_gem",
    "inherit_from",
    "inherit_mode",
    "require",
    "plugins",
];

/// A cop, and the values it's given, in the settings of a gem.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InheritedCop {
    name: String,
    values: Vec<(String, RowValue)>,
}

/// The gems `inherit_gem` takes settings from, each with its files, as
/// `inherit_gem: { rubocop-rails-omakase: rubocop.yml }`.
fn inherit_gems(text: &str, entries: &[YamlEntry]) -> Vec<(String, Vec<String>)> {
    let Some(entry) = entries.iter().find(|entry| entry.key == "inherit_gem") else {
        return Vec::new();
    };
    let files_of = |value: &str| -> Vec<String> {
        match value
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            Some(inner) => inner
                .split(',')
                .map(|file| display_value(file.trim()))
                .filter(|file| !file.is_empty())
                .collect(),
            None => vec![display_value(value)],
        }
    };
    if let Some(inner) = entry
        .value
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    {
        // Split at the commas outside brackets, which separate the gems.
        let mut pairs = Vec::new();
        let mut depth = 0;
        let mut start = 0;
        for (index, character) in inner.char_indices() {
            match character {
                '[' => depth += 1,
                ']' => depth -= 1,
                ',' if depth == 0 => {
                    pairs.push(&inner[start..index]);
                    start = index + 1;
                }
                _ => {}
            }
        }
        pairs.push(&inner[start..]);
        return pairs
            .into_iter()
            .filter_map(|pair| {
                let (gem, files) = pair.split_once(':')?;
                Some((display_value(gem.trim()), files_of(files.trim())))
            })
            .filter(|(gem, files)| !gem.is_empty() && !files.is_empty())
            .collect();
    }
    entry
        .children
        .iter()
        .map(|gem| {
            let files = plain_list(text, gem).unwrap_or_else(|| files_of(&gem.value));
            (gem.key.clone(), files)
        })
        .filter(|(_, files)| files.iter().any(|file| !file.is_empty()))
        .collect()
}

/// The cops a gem's RuboCop settings `text` configure, with their values.
fn inherited_cops(kind: &FileKind, text: &str) -> Vec<InheritedCop> {
    let Some(entries) = parse_yaml(text) else {
        return Vec::new();
    };
    let keys = kind.keys();
    entries
        .iter()
        .filter(|entry| {
            entry.value.is_empty()
                && !entry.multiline
                && !RUBOCOP_DIRECTIVES.contains(&entry.key.as_str())
        })
        .map(|entry| InheritedCop {
            name: entry.key.clone(),
            values: keys
                .iter()
                .filter_map(|key| {
                    let mut value = lookup(text, &entries, entry, key)?;
                    value.inherited = true;
                    Some((key.to_string(), value))
                })
                .collect(),
        })
        .collect()
}

/// Adds `cop`'s values to `cops`, over those of an earlier file of the
/// same cop.
fn merge_cop(cops: &mut Vec<InheritedCop>, cop: InheritedCop) {
    match cops.iter_mut().find(|existing| existing.name == cop.name) {
        Some(existing) => {
            for (key, value) in cop.values {
                existing
                    .values
                    .retain(|(existing_key, _)| *existing_key != key);
                existing.values.push((key, value));
            }
        }
        None => cops.push(cop),
    }
}

/// Fills the cops of `rows` in with the values they inherit from `sources`,
/// each a gem and its cops, and adds the cops only the gems configure,
/// grouped by gem.
fn with_inherited(kind: &FileKind, rows: &mut Vec<Row>, sources: &[(String, Vec<InheritedCop>)]) {
    let keys = kind.keys();
    let inherited_values = |name: &str| -> Vec<(String, RowValue)> {
        let mut values: Vec<(String, RowValue)> = Vec::new();
        for (_, cops) in sources {
            if let Some(cop) = cops.iter().find(|cop| cop.name == name) {
                for (key, value) in &cop.values {
                    values.retain(|(existing, _)| existing != key);
                    values.push((key.clone(), value.clone()));
                }
            }
        }
        values
    };
    for row in rows.iter_mut() {
        let inherited = inherited_values(&row.name);
        if inherited.is_empty() {
            continue;
        }
        let own = std::mem::take(&mut row.values);
        row.values = keys
            .iter()
            .filter_map(|key| {
                own.iter()
                    .chain(inherited.iter())
                    .find(|(value_key, _)| value_key == key)
                    .cloned()
            })
            .collect();
    }
    let mut shown = rows.iter().map(|row| row.name.clone()).collect::<Vec<_>>();
    for (index, (_, cops)) in sources.iter().enumerate() {
        for cop in cops {
            if shown.contains(&cop.name) {
                continue;
            }
            shown.push(cop.name.clone());
            let inherited = inherited_values(&cop.name);
            rows.push(Row {
                id: RowId::Inherited(cop.name.clone()),
                group: Some(index),
                name: cop.name.clone(),
                item_kind: None,
                values: keys
                    .iter()
                    .filter_map(|key| {
                        inherited
                            .iter()
                            .find(|(value_key, _)| value_key == key)
                            .cloned()
                    })
                    .collect(),
            });
        }
    }
}

fn rows(kind: &FileKind, text: &str, entries: &[YamlEntry]) -> Vec<Row> {
    let keys = kind.keys();
    let mapping_row = |id: Vec<usize>, group: Option<usize>, entry: &YamlEntry| Row {
        id: RowId::Entry(id),
        group,
        name: entry.key.clone(),
        item_kind: None,
        values: keys
            .iter()
            .filter_map(|key| {
                lookup(text, entries, entry, key).map(|value| (key.to_string(), value))
            })
            .collect(),
    };
    let mut rows = Vec::new();
    match kind.rows {
        Rows::TopLevel => {
            let directives: &[&str] = if kind.file_name == RUBOCOP.file_name {
                RUBOCOP_DIRECTIVES
            } else {
                &[]
            };
            for (index, entry) in entries.iter().enumerate() {
                if entry.value.is_empty()
                    && !entry.multiline
                    && !directives.contains(&entry.key.as_str())
                {
                    rows.push(mapping_row(vec![index], None, entry));
                }
            }
        }
        Rows::Nested => {
            for (index, entry) in entries.iter().enumerate() {
                for (child_index, child) in entry.children.iter().enumerate() {
                    if child.key != "<<" && child.value.is_empty() && !child.multiline {
                        rows.push(mapping_row(vec![index, child_index], Some(index), child));
                    }
                }
            }
        }
        Rows::ListItems(lists) => {
            for (index, entry) in entries.iter().enumerate() {
                for (item_kind, list_key) in lists {
                    // A list the mapping doesn't have of its own comes from
                    // the settings it merges in, and shows muted.
                    let (list, source) = match child(entry, list_key) {
                        Some(list) => (list, None),
                        None => {
                            let Some((source_index, source)) = entry.merged().and_then(|anchor| {
                                entries.iter().enumerate().find(|(_, candidate)| {
                                    candidate.anchor.as_deref() == Some(anchor)
                                })
                            }) else {
                                continue;
                            };
                            let Some(list) = child(source, list_key) else {
                                continue;
                            };
                            (list, Some(source_index))
                        }
                    };
                    for (item_index, item) in list_items(text, list).iter().enumerate() {
                        let id = match source {
                            Some(source) => RowId::MergedItem {
                                entry: index,
                                source,
                                list: list_key.to_string(),
                                item: item_index,
                            },
                            None => RowId::Item {
                                entry: index,
                                list: list_key.to_string(),
                                item: item_index,
                            },
                        };
                        rows.push(Row {
                            id,
                            group: Some(index),
                            name: item_kind.to_string(),
                            item_kind: Some(item_kind),
                            values: item
                                .keys
                                .iter()
                                .map(|key| {
                                    (
                                        key.key.clone(),
                                        RowValue {
                                            text: if key.multiline {
                                                "…".to_string()
                                            } else {
                                                display_value(&key.value)
                                            },
                                            inherited: source.is_some(),
                                            multiline: key.multiline,
                                            list: None,
                                        },
                                    )
                                })
                                .collect(),
                        });
                    }
                }
            }
        }
        Rows::Settings => {
            let mut general = Vec::new();
            let mut sections = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                if entry.is_mapping() {
                    settings_rows(text, entry, vec![index], "", Some(index), &mut sections);
                } else {
                    settings_rows(text, entry, vec![index], "", None, &mut general);
                }
            }
            rows.extend(general);
            rows.extend(sections);
        }
    }
    rows
}

/// The rows of `entry`'s settings, named by their keys below the section.
fn settings_rows(
    text: &str,
    entry: &YamlEntry,
    path: Vec<usize>,
    prefix: &str,
    group: Option<usize>,
    rows: &mut Vec<Row>,
) {
    if entry.is_mapping() {
        let prefix = if path.len() == 1 {
            String::new()
        } else {
            format!("{prefix}{}.", entry.key)
        };
        for (index, child) in entry.children.iter().enumerate() {
            let mut child_path = path.clone();
            child_path.push(index);
            settings_rows(text, child, child_path, &prefix, group, rows);
        }
        return;
    }
    rows.push(Row {
        id: RowId::Entry(path),
        group,
        name: format!("{prefix}{}", entry.key),
        item_kind: None,
        values: vec![("value".to_string(), row_value(text, entry, false))],
    });
}

/// The full key of a `deploy.yml` setting row, such as `proxy.host`.
fn setting_key(entries: &[YamlEntry], path: &[usize]) -> String {
    let mut keys = Vec::new();
    let mut level = entries;
    for index in path {
        let Some(entry) = level.get(*index) else {
            break;
        };
        keys.push(entry.key.clone());
        level = &entry.children;
    }
    keys.join(".")
}

// Edits

fn indent(width: usize) -> String {
    " ".repeat(width)
}

/// The column `entry`'s keys go at.
fn child_indent(entry: &YamlEntry) -> usize {
    entry
        .children
        .first()
        .map_or(entry.indent + INDENT, |child| child.indent)
}

/// An edit that puts `code`, whole lines, after the last line of `entry`.
fn append_to(text: &str, entry: &YamlEntry, code: String) -> (Range<usize>, String) {
    let at = entry.lines.end;
    if at > 0 && text.as_bytes().get(at - 1) != Some(&b'\n') {
        (at..at, format!("\n{code}"))
    } else {
        (at..at, code)
    }
}

/// An edit that puts `code`, whole lines, at the end of the file, after a
/// blank line.
pub(crate) fn append_to_file(text: &str, code: String) -> (Range<usize>, String) {
    let mut prefix = String::new();
    if !text.is_empty() && !text.ends_with('\n') {
        prefix.push('\n');
    }
    if !text.trim().is_empty() {
        prefix.push('\n');
    }
    (text.len()..text.len(), format!("{prefix}{code}"))
}

/// `value` written for `kind`: a list as one `- item` per line at `column`,
/// and anything else as a YAML value.
fn value_code(value: &str, kind: Option<FieldKind>, replaces: Option<&str>) -> String {
    match kind {
        Some(FieldKind::List(_) | FieldKind::Picks(_)) => format!("[ {} ]", list_code(value)),
        _ => yaml_scalar(value, replaces),
    }
}

/// The items of a list typed in a text field, separated by commas or
/// spaces. ERB, as `<%= ENV["HOSTS"] %>`, stays one item.
fn list_items_of(value: &str) -> Vec<String> {
    if value.contains("<%") {
        return value
            .split(',')
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect();
    }
    value
        .split(|character: char| character == ',' || character.is_whitespace())
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn list_code(value: &str) -> String {
    list_items_of(value)
        .iter()
        .map(|item| yaml_scalar(item, None))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The edit that sets `key`, with dots between nested keys, of the mapping
/// `entry` to `value`, adding the mappings it's nested in that are missing,
/// or deletes it for an empty `value`.
pub(crate) fn set_key(
    text: &str,
    entry: &YamlEntry,
    key: &str,
    value: &str,
    kind: Option<FieldKind>,
) -> Option<(Range<usize>, String)> {
    let segments = key.split('.').collect::<Vec<_>>();
    let (last, parents) = segments.split_last()?;
    let mut current = entry;
    for (depth, segment) in parents.iter().enumerate() {
        match child(current, segment).filter(|found| found.is_mapping()) {
            Some(found) => current = found,
            None => {
                if value.is_empty() {
                    return None;
                }
                let base = child_indent(current);
                let mut code = String::new();
                for (offset, missing) in parents[depth..].iter().enumerate() {
                    code.push_str(&format!("{}{missing}:\n", indent(base + INDENT * offset)));
                }
                code.push_str(&format!(
                    "{}{last}: {}\n",
                    indent(base + INDENT * (parents.len() - depth)),
                    value_code(value, kind, None)
                ));
                return Some(append_to(text, current, code));
            }
        }
    }
    match child(current, last) {
        Some(found) if found.is_mapping() => None,
        Some(found) if value.is_empty() => Some((deletion_range(text, found), String::new())),
        Some(found) if plain_list(text, found).is_some() => {
            Some(set_plain_list(text, found, &list_items_of(value)))
        }
        Some(found) if found.multiline => None,
        Some(found) if display_value(&found.value) == value => None,
        Some(found) => {
            let replaced = text
                .get(found.value_range.clone())
                .filter(|replaced| !replaced.is_empty());
            Some((found.value_range.clone(), value_code(value, kind, replaced)))
        }
        None if value.is_empty() => None,
        None => Some(append_to(
            text,
            current,
            format!(
                "{}{last}: {}\n",
                indent(child_indent(current)),
                value_code(value, kind, None)
            ),
        )),
    }
}

/// The edit that gives the list `entry` the items `items`, in the style it
/// is written in.
fn set_plain_list(text: &str, entry: &YamlEntry, items: &[String]) -> (Range<usize>, String) {
    if items.is_empty() {
        return (deletion_range(text, entry), String::new());
    }
    if entry.value.starts_with('[') {
        let code = items
            .iter()
            .map(|item| yaml_scalar(item, None))
            .collect::<Vec<_>>()
            .join(", ");
        return (entry.value_range.clone(), format!("[ {code} ]"));
    }
    let header_end = entry_header_end(text, entry).min(entry.lines.end);
    let item_indent = text
        .get(header_end..entry.lines.end)
        .and_then(|body| {
            body.lines()
                .find(|line| line.trim_start().starts_with('-'))
                .map(|line| line.len() - line.trim_start().len())
        })
        .unwrap_or(entry.indent + INDENT);
    let mut code = String::new();
    for item in items {
        code.push_str(&format!(
            "{}- {}\n",
            indent(item_indent),
            yaml_scalar(item, None)
        ));
    }
    (header_end..entry.lines.end, code)
}

/// The edit that sets `key` of the list item `item` to `value`, or deletes
/// it for an empty `value`.
fn set_item_key(
    text: &str,
    item: &ListItem,
    key: &str,
    value: &str,
) -> Option<(Range<usize>, String)> {
    let position = item.keys.iter().position(|item_key| item_key.key == key);
    match position.and_then(|position| item.keys.get(position).map(|found| (position, found))) {
        Some((_, found)) if found.multiline => None,
        Some((0, found)) if value.is_empty() => {
            // The first key is on the line of the item's dash, which the next
            // key moves up to.
            let next = item.keys.get(1)?;
            let dash = text.get(found.lines.start..found.start)?;
            let next_code = text.get(next.start..next.lines.end)?;
            Some((
                found.lines.start..next.lines.end,
                format!("{dash}{next_code}"),
            ))
        }
        Some((_, found)) if value.is_empty() => Some((found.lines.clone(), String::new())),
        Some((_, found)) if display_value(&found.value) == value => None,
        Some((_, found)) => {
            let replaced = text
                .get(found.value_range.clone())
                .filter(|replaced| !replaced.is_empty());
            Some((found.value_range.clone(), yaml_scalar(value, replaced)))
        }
        None if value.is_empty() => None,
        None => {
            let at = item.lines.end;
            let code = format!(
                "{}{key}: {}\n",
                indent(item.key_indent),
                yaml_scalar(value, None)
            );
            if at > 0 && text.as_bytes().get(at - 1) != Some(&b'\n') {
                Some((at..at, format!("\n{code}")))
            } else {
                Some((at..at, code))
            }
        }
    }
}

/// The text after giving the row `row` the values `changes`, each a key and
/// its value, or empty to delete it, made one at a time so each sees those
/// before it.
fn apply_changes(
    kind: &FileKind,
    text: &str,
    row: &RowId,
    changes: &[(String, String)],
) -> Option<String> {
    if let RowId::Inherited(name) = row {
        // A cop from a gem's settings is overridden by one of the file's own,
        // with only what's changed.
        let pairs = changes
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .cloned()
            .collect::<Vec<_>>();
        if pairs.is_empty() {
            return Some(text.to_string());
        }
        let code = format!("{name}:\n{}", keys_code(&pairs, kind, INDENT));
        let (range, new_text) = append_to_file(text, code);
        let mut text = text.to_string();
        text.get(range.clone())?;
        text.replace_range(range, &new_text);
        return Some(text);
    }
    let mut text = text.to_string();
    for (key, value) in changes {
        let entries = parse_yaml(&text)?;
        let edit = match row {
            RowId::Entry(path) if matches!(kind.rows, Rows::Settings) => {
                let entry = entry_at(&entries, path)?;
                let key = setting_key(&entries, path);
                let field_kind = kind.field(&key).map(|field| field.kind);
                if plain_list(&text, entry).is_some() {
                    Some(set_plain_list(&text, entry, &list_items_of(value)))
                } else if value.is_empty() {
                    Some((deletion_range(&text, entry), String::new()))
                } else if entry.multiline || display_value(&entry.value) == *value {
                    None
                } else {
                    let replaced = text
                        .get(entry.value_range.clone())
                        .filter(|replaced| !replaced.is_empty());
                    let code = value_code(value, field_kind, replaced);
                    if entry.value_range.is_empty() {
                        // A key with no value yet, as `key:`.
                        let at = entry_header_end(&text, entry);
                        let colon_end = text
                            .get(entry.start..at)
                            .and_then(|line| line.find(':'))
                            .map_or(at, |colon| entry.start + colon + 1);
                        Some((colon_end..colon_end, format!(" {code}")))
                    } else {
                        Some((entry.value_range.clone(), code))
                    }
                }
            }
            RowId::Entry(path) => {
                let entry = entry_at(&entries, path)?;
                let field_kind = kind.field(key).map(|field| field.kind);
                set_key(&text, entry, key, value, field_kind)
            }
            // Handled before the loop, as a whole new cop; a merged item is
            // edited as the item it is in the settings merged in.
            RowId::Inherited(_) | RowId::MergedItem { .. } => None,
            RowId::Item { entry, list, item } => {
                let list = child(entries.get(*entry)?, list)?;
                let items = list_items(&text, list);
                set_item_key(&text, items.get(*item)?, key, value)
            }
        };
        if let Some((range, new_text)) = edit {
            text.get(range.clone())?;
            text.replace_range(range, &new_text);
        }
    }
    Some(text)
}

/// The one edit that turns `old` into `new`, leaving out what they share at
/// their start and end.
pub(crate) fn minimal_edit(old: &str, new: &str) -> Option<(Range<usize>, String)> {
    if old == new {
        return None;
    }
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(old_byte, new_byte)| old_byte == new_byte)
        .count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = old[start..]
        .bytes()
        .rev()
        .zip(new[start..].bytes().rev())
        .take_while(|(old_byte, new_byte)| old_byte == new_byte)
        .count();
    while !old.is_char_boundary(old.len() - end) || !new.is_char_boundary(new.len() - end) {
        end -= 1;
    }
    Some((
        start..old.len() - end,
        new[start..new.len() - end].to_string(),
    ))
}

/// The lines of a new mapping's keys, at `column`.
fn keys_code(pairs: &[(String, String)], kind: &FileKind, column: usize) -> String {
    let mut code = String::new();
    for (key, value) in pairs {
        let segments = key.split('.').collect::<Vec<_>>();
        let field_kind = kind.field(key).map(|field| field.kind);
        let Some((last, parents)) = segments.split_last() else {
            continue;
        };
        for (depth, parent) in parents.iter().enumerate() {
            code.push_str(&format!("{}{parent}:\n", indent(column + INDENT * depth)));
        }
        code.push_str(&format!(
            "{}{last}: {}\n",
            indent(column + INDENT * parents.len()),
            value_code(value, field_kind, None)
        ));
    }
    code
}

/// The edit that adds what the Add dialog of `kind` built, as its lines:
/// the name, the place it goes, then its `key=value` settings.
fn addition_edit(kind: &FileKind, text: &str, built: &str) -> Option<(Range<usize>, String)> {
    let entries = parse_yaml(text)?;
    let mut lines = built.lines();
    let name = lines.next()?.to_string();
    let place = lines.next().unwrap_or_default().to_string();
    let pairs = lines
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect::<Vec<_>>();
    match kind.rows {
        Rows::TopLevel => {
            let mut code = format!("{name}:\n");
            if !place.is_empty() {
                code.push_str(&format!("{}<<: *{place}\n", indent(INDENT)));
            }
            code.push_str(&keys_code(&pairs, kind, INDENT));
            Some(append_to_file(text, code))
        }
        Rows::Nested => {
            let task = format!("{name}:\n");
            match entries.iter().find(|entry| entry.key == place) {
                Some(environment) => {
                    let column = child_indent(environment);
                    let code = format!(
                        "{}{task}{}",
                        indent(column),
                        keys_code(&pairs, kind, column + INDENT)
                    );
                    Some(append_to(text, environment, code))
                }
                None => Some(append_to_file(
                    text,
                    format!(
                        "{place}:\n{}{task}{}",
                        indent(INDENT),
                        keys_code(&pairs, kind, INDENT * 2)
                    ),
                )),
            }
        }
        Rows::ListItems(lists) => {
            let list_key = lists
                .iter()
                .find(|(item_kind, _)| *item_kind == name)
                .map(|(_, list_key)| *list_key)?;
            let item_code = |dash: usize| {
                let mut code = String::new();
                for (index, (key, value)) in pairs.iter().enumerate() {
                    let prefix = if index == 0 {
                        format!("{}- ", indent(dash))
                    } else {
                        indent(dash + INDENT)
                    };
                    code.push_str(&format!("{prefix}{key}: {}\n", yaml_scalar(value, None)));
                }
                code
            };
            let environment = entries.iter().find(|entry| entry.key == place);
            match environment.and_then(|environment| child(environment, list_key)) {
                Some(list) => {
                    let dash = text
                        .get(entry_header_end(text, list).min(list.lines.end)..list.lines.end)
                        .and_then(|body| {
                            body.lines()
                                .find(|line| line.trim_start().starts_with('-'))
                                .map(|line| line.len() - line.trim_start().len())
                        })
                        .unwrap_or(list.indent + INDENT);
                    Some(append_to(text, list, item_code(dash)))
                }
                None => match environment {
                    Some(environment) => {
                        let column = child_indent(environment);
                        let code = format!(
                            "{}{list_key}:\n{}",
                            indent(column),
                            item_code(column + INDENT)
                        );
                        Some(append_to(text, environment, code))
                    }
                    None => Some(append_to_file(
                        text,
                        format!(
                            "{place}:\n{}{list_key}:\n{}",
                            indent(INDENT),
                            item_code(INDENT * 2)
                        ),
                    )),
                },
            }
        }
        Rows::Settings => {
            let (_, value) = pairs.first()?;
            let segments = name.split('.').collect::<Vec<_>>();
            let (first, rest) = segments.split_first()?;
            let field_kind = kind.field(&name).map(|field| field.kind);
            match entries.iter().find(|entry| entry.key == *first) {
                Some(section) if !rest.is_empty() && section.value.is_empty() => {
                    set_key(text, section, &rest.join("."), value, field_kind)
                }
                Some(_) => None,
                None => {
                    let mut code = String::new();
                    let Some((last, parents)) = segments.split_last() else {
                        return None;
                    };
                    for (depth, parent) in parents.iter().enumerate() {
                        code.push_str(&format!("{}{parent}:\n", indent(INDENT * depth)));
                    }
                    code.push_str(&format!(
                        "{}{last}: {}\n",
                        indent(INDENT * parents.len()),
                        value_code(value, field_kind, None)
                    ));
                    Some(append_to_file(text, code))
                }
            }
        }
    }
}

/// The class of the job `name`: itself when it's a class, as `CleanupJob`,
/// or the class of a job's file name from `app/jobs`, as `CleanupJob` for
/// `cleanup` and `Admin::CleanupJob` for `admin/cleanup`.
fn job_class(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.chars().any(|character| character.is_uppercase()) {
        return name.to_string();
    }
    let camelized = name
        .split('/')
        .map(|segment| {
            segment
                .split('_')
                .map(|word| {
                    let mut characters = word.chars();
                    characters
                        .next()
                        .map(|first| first.to_uppercase().chain(characters).collect::<String>())
                        .unwrap_or_default()
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("::");
    format!("{camelized}Job")
}

/// Whether `name` can be a key the editor adds.
fn is_key_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_alphanumeric() || matches!(character, '_' | '-'))
}

/// Whether `name` can be a cop's name, as `Style/StringLiterals`.
fn is_cop_name(name: &str) -> bool {
    !name.is_empty() && name.split('/').all(is_key_name)
}

// Opening the editor

pub(crate) struct YamlFileVisualEditor;

impl VisualEditorProvider for YamlFileVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| file_kind(file.path().as_unix_str()).is_some())
    }

    fn build(
        &self,
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Box<dyn ItemHandle> {
        let workspace_handle = cx.weak_entity();
        let project = workspace.project().clone();
        let kind = buffer
            .read(cx)
            .file()
            .and_then(|file| file_kind(file.path().as_unix_str()))
            .unwrap_or(&DEPLOY);
        Box::new(
            cx.new(|cx| YamlFileEditor::new(workspace_handle, project, buffer, kind, window, cx)),
        )
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<YamlFileEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

// The view

pub(crate) struct YamlFileEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    kind: &'static FileKind,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// The file's keys, or `None` when it holds YAML the editor can't show.
    entries: Option<Vec<YamlEntry>>,
    rows: Vec<Row>,
    selected: Option<RowId>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    /// For `.rubocop.yml`: the gems `inherit_gem` names, with their files.
    inherit_gems: Vec<(String, Vec<String>)>,
    /// The cops of each of those gems' settings, once read.
    inherited: Vec<(String, Vec<InheritedCop>)>,
    /// Why a gem's settings couldn't be read.
    inherited_error: Option<String>,
    load_inherited: Task<()>,
    load_cop_defaults: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl YamlFileEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        kind: &'static FileKind,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
            BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(cx),
            BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                cx.emit(ItemEvent::UpdateTab);
            }
            _ => {}
        });
        let mut this = Self {
            workspace,
            project,
            buffer,
            kind,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            entries: None,
            rows: Vec::new(),
            selected: None,
            context_menu: None,
            inherit_gems: Vec::new(),
            inherited: Vec::new(),
            inherited_error: None,
            load_inherited: Task::ready(()),
            load_cop_defaults: Task::ready(()),
            _subscriptions: vec![subscription],
        };
        this.reparse(cx);
        this.load_cop_defaults(cx);
        this
    }

    /// Reads the cops of the RuboCop the app bundles, so dialogs can offer
    /// their names and styles.
    fn load_cop_defaults(&mut self, cx: &mut Context<Self>) {
        if !self.kind.is_rubocop() || RUBOCOP_COPS.get().is_some() {
            return;
        }
        let Some(project_root) = self.project_root(cx) else {
            return;
        };
        let fs = self.project.read(cx).fs().clone();
        let output = project_command_output(
            &self.project,
            PathBuf::from("bundle"),
            "bundle",
            project_root,
            vec![
                "info".to_string(),
                "--path".to_string(),
                "rubocop".to_string(),
            ],
            true,
            cx,
        );
        self.load_cop_defaults = cx.spawn(async move |this, cx| {
            let result = async {
                let output = output.await?;
                let gem_path = output
                    .lines()
                    .map(str::trim)
                    .rfind(|line| !line.is_empty())
                    .map(PathBuf::from)
                    .context("Bundler didn't say where rubocop is installed.")?;
                let text = fs.load(&gem_path.join("config/default.yml")).await?;
                anyhow::Ok(parse_cop_defaults(&text))
            }
            .await;
            let Some(cops) = result.log_err() else {
                return;
            };
            let names = cops.iter().map(|cop| cop.name).collect::<Vec<_>>();
            RUBOCOP_COPS.get_or_init(|| cops);
            RUBOCOP_COP_NAMES.get_or_init(|| names);
            this.update(cx, |_, cx| cx.notify()).log_err();
        });
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.read(cx).text();
        self.entries = parse_yaml(&text);
        if self.kind.file_name == RUBOCOP.file_name {
            let gems = self
                .entries
                .as_deref()
                .map(|entries| inherit_gems(&text, entries))
                .unwrap_or_default();
            if gems != self.inherit_gems {
                self.inherit_gems = gems;
                self.load_inherited(cx);
            }
        }
        self.rows = self
            .entries
            .as_deref()
            .map(|entries| rows(self.kind, &text, entries))
            .unwrap_or_default();
        with_inherited(self.kind, &mut self.rows, &self.inherited);
        if self.selected_row().is_none() {
            self.selected = None;
        }
        cx.notify();
    }

    /// Reads the settings of the gems `inherit_gem` names, from where
    /// Bundler installed them.
    fn load_inherited(&mut self, cx: &mut Context<Self>) {
        self.inherited.clear();
        self.inherited_error = None;
        let project_root = self
            .buffer
            .read(cx)
            .file()
            .and_then(|file| file.as_local())
            .and_then(|file| Some(file.abs_path(cx).parent()?.to_path_buf()));
        let Some(project_root) = project_root.filter(|_| !self.inherit_gems.is_empty()) else {
            self.load_inherited = Task::ready(());
            return;
        };
        let fs = self.project.read(cx).fs().clone();
        let lookups = self
            .inherit_gems
            .iter()
            .map(|(gem, files)| {
                let output = project_command_output(
                    &self.project,
                    PathBuf::from("bundle"),
                    "bundle",
                    project_root.clone(),
                    vec!["info".to_string(), "--path".to_string(), gem.clone()],
                    true,
                    cx,
                );
                (gem.clone(), files.clone(), output)
            })
            .collect::<Vec<_>>();
        let kind = self.kind;
        self.load_inherited = cx.spawn(async move |this, cx| {
            let mut sources = Vec::new();
            let mut error = None;
            for (gem, files, output) in lookups {
                let result = async {
                    let output = output.await?;
                    let gem_path = output
                        .lines()
                        .map(str::trim)
                        .rfind(|line| !line.is_empty())
                        .map(PathBuf::from)
                        .with_context(|| format!("Bundler didn't say where {gem} is installed."))?;
                    let mut cops = Vec::new();
                    for file in &files {
                        let text = fs
                            .load(&gem_path.join(file))
                            .await
                            .with_context(|| format!("Couldn't read {file} in {gem}."))?;
                        for cop in inherited_cops(kind, &text) {
                            merge_cop(&mut cops, cop);
                        }
                    }
                    anyhow::Ok(cops)
                }
                .await;
                match result {
                    Ok(cops) => sources.push((gem, cops)),
                    Err(load_error) => {
                        error.get_or_insert(format!("{load_error:#}"));
                    }
                }
            }
            this.update(cx, |this, cx| {
                this.inherited = sources;
                this.inherited_error = error;
                this.reparse(cx);
            })
            .log_err();
        });
    }

    fn selected_row(&self) -> Option<&Row> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().find(|row| &row.id == selected)
    }

    fn select(&mut self, id: Option<RowId>, cx: &mut Context<Self>) {
        self.selected = id;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|selected| self.rows.iter().position(|row| &row.id == selected));
        let next = match current {
            Some(current) => current
                .saturating_add_signed(offset)
                .min(self.rows.len().saturating_sub(1)),
            None if offset < 0 => self.rows.len() - 1,
            None => 0,
        };
        self.selected = self.rows.get(next).map(|row| row.id.clone());
        cx.notify();
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    /// A handler that applies the edit `edit` makes of the text with what its
    /// dialog built, unless the file changed while the dialog was open.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        edit: impl Fn(&str, &str) -> Option<(Range<usize>, String)> + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let file_name = self.kind.file_name;
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                let buffer = this.buffer.read(cx);
                if buffer.version() != version {
                    this.show_error(
                        format!("{file_name} changed while the dialog was open. Try again."),
                        cx,
                    );
                    return;
                }
                let text = buffer.text();
                if let Some(edit) = edit(&text, &built) {
                    this.buffer
                        .update(cx, |buffer, cx| buffer.edit([edit], None, cx));
                }
            })
            .log_err();
        })
    }

    fn open_dialog(
        &self,
        spec: OptionsSpec,
        insert: InsertHandler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        let guide = self.kind.guide.to_string();
        let project_root = self.project_root(cx);
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| match project_root {
                    Some(project_root) => options_dialog::open_without_preview_in_project(
                        workspace,
                        spec,
                        guide,
                        insert,
                        project_root,
                        window,
                        cx,
                    ),
                    None => options_dialog::open_without_preview(
                        workspace, spec, guide, insert, window, cx,
                    ),
                })
                .log_err();
        });
    }

    /// The app's root: the folder of `.rubocop.yml`, or the one above
    /// `config`.
    fn project_root(&self, cx: &App) -> Option<PathBuf> {
        let file = self.buffer.read(cx).file()?.as_local()?;
        let path = file.abs_path(cx);
        let folder = path.parent()?;
        if self.kind.file_name.starts_with('.') {
            Some(folder.to_path_buf())
        } else {
            Some(folder.parent()?.to_path_buf())
        }
    }

    /// The dialog field for `field`, starting at `current`.
    fn option_field(field: &Field, current: &str) -> OptionField {
        let option_field = match field.kind {
            FieldKind::Text(placeholder) | FieldKind::List(placeholder) => {
                OptionField::text(field.key, field.title, field.description, placeholder)
                    .initial(current)
            }
            FieldKind::Suggested(placeholder, source) => {
                OptionField::text(field.key, field.title, field.description, placeholder)
                    .initial(current)
                    .suggest(source, false)
            }
            FieldKind::Job(placeholder) => {
                OptionField::text(field.key, field.title, field.description, placeholder)
                    .initial(current)
                    .suggest(Source::Jobs, false)
            }
            FieldKind::Picks(source) => {
                OptionField::picks(field.key, field.title, field.description, source, "None")
                    .initial(list_items_of(current).join(" "))
            }
            FieldKind::Switch => {
                OptionField::switch(field.key, field.title, field.description, current == "true")
            }
            FieldKind::Choice(choices) => {
                let mut options = choices
                    .iter()
                    .map(|choice| choice.to_string())
                    .collect::<Vec<_>>();
                if current.is_empty() {
                    options.insert(0, NOT_SET.to_string());
                } else if !options.iter().any(|option| option == current) {
                    options.insert(0, current.to_string());
                }
                let initial = if current.is_empty() { NOT_SET } else { current };
                OptionField::choice(field.key, field.title, field.description, options)
                    .initial(initial)
            }
        };
        match field.shown_when {
            Some((key, choices)) => option_field.shown_when(key, choices),
            None => option_field,
        }
    }

    /// What the field `field` holds, as the file writes it.
    fn field_value(field: &Field, values: &options_dialog::OptionValues) -> String {
        match field.kind {
            FieldKind::Text(_) | FieldKind::List(_) | FieldKind::Suggested(..) => {
                values.text(field.key).to_string()
            }
            FieldKind::Job(_) => job_class(values.text(field.key)),
            FieldKind::Picks(_) => list_items_of(values.text(field.key)).join(", "),
            FieldKind::Switch => values.switch(field.key).to_string(),
            FieldKind::Choice(_) => match values.choice(field.key) {
                NOT_SET => String::new(),
                choice => choice.to_string(),
            },
        }
    }

    /// Whether `field` shows, given the choices in `values`.
    fn field_shown(field: &Field, values: &options_dialog::OptionValues) -> bool {
        field
            .shown_when
            .is_none_or(|(key, choices)| choices.contains(&values.choice(key)))
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        let Some(entries) = &self.entries else {
            return;
        };
        if matches!(self.kind.rows, Rows::Settings) {
            self.edit_setting(&row, window, cx);
            return;
        }
        let own_entry = match &row.id {
            RowId::Entry(path) => entry_at(entries, path),
            RowId::Item { .. } | RowId::MergedItem { .. } | RowId::Inherited(_) => None,
        };
        let merges = own_entry.and_then(|entry| entry.merged()).is_some();
        let is_cop = self.kind.is_rubocop() && row.name != ALL_COPS;
        let mut fields = Vec::new();
        let mut edited = Vec::new();
        let mut multiline_titles = Vec::new();
        for field in self.kind.fields_of(&row.name) {
            if let Some(item_kind) = row.item_kind
                && !field.items.is_empty()
                && !field.items.contains(&item_kind)
            {
                continue;
            }
            let value = row.value(field.key);
            // A value over several lines is changed in the code.
            if value.is_some_and(|value| value.multiline) {
                multiline_titles.push(field.title);
                continue;
            }
            let current = value.map(|value| value.text.clone()).unwrap_or_default();
            if is_cop && current.is_empty() && !cop_takes(&row.name, field.key) {
                continue;
            }
            // A nested value the row takes from the settings it merges in is
            // hidden whole by a mapping of its own, so changing one writes
            // the others under the same key too.
            let inherited_prefix =
                field
                    .key
                    .split_once('.')
                    .map(|(first, _)| first)
                    .filter(|first| {
                        value.is_some_and(|value| value.inherited)
                            && own_entry.is_some_and(|entry| child(entry, first).is_none())
                    });
            let mut field = *field;
            if is_cop
                && field.key == "EnforcedStyle"
                && let Some(cop) = cop_defaults(&row.name).filter(|cop| !cop.styles.is_empty())
            {
                field.kind = FieldKind::Choice(cop.styles);
            }
            fields.push(Self::option_field(&field, &current));
            edited.push((field, current, inherited_prefix));
        }
        let title = match row.item_kind {
            Some(item_kind) => format!("Edit {}", item_kind.to_lowercase()),
            None => format!("Edit {}", row.name),
        };
        let mut description = Vec::new();
        if let RowId::MergedItem { source, .. } = &row.id {
            let source_name = entries
                .get(*source)
                .map_or(String::new(), |source| source.key.clone());
            description.push(format!(
                "It's in {source_name}, so the change applies to every environment that merges {source_name} in."
            ));
        }
        if merges {
            description.push(
                "Values it takes from the settings it merges in stay there until changed here."
                    .to_string(),
            );
        }
        if !multiline_titles.is_empty() {
            description.push(format!(
                "{} {} over several lines, so {} in the code.",
                multiline_titles.join(", "),
                if multiline_titles.len() == 1 {
                    "goes"
                } else {
                    "go"
                },
                if multiline_titles.len() == 1 {
                    "it changes"
                } else {
                    "they change"
                },
            ));
        }
        description.push("ERB such as <%= ENV[\"REDIS_URL\"] %> is kept as written.".to_string());
        let spec = OptionsSpec {
            id: "rails-yaml-file-row",
            title: title.into(),
            description: description.join(" ").into(),
            run_label: "Save",
            fields,
            build: Rc::new(move |values| {
                let mut changes = Vec::new();
                let mut overridden = Vec::new();
                for (field, initial, inherited_prefix) in &edited {
                    if !Self::field_shown(field, values) {
                        continue;
                    }
                    let mut value = Self::field_value(field, values);
                    // A switch left off for a setting that isn't there stays
                    // unset.
                    if matches!(field.kind, FieldKind::Switch)
                        && initial.is_empty()
                        && value == "false"
                    {
                        value = String::new();
                    }
                    if value != *initial {
                        if let Some(prefix) = inherited_prefix {
                            overridden.push(*prefix);
                        }
                        changes.push((field.key, value));
                    }
                }
                for (field, initial, inherited_prefix) in &edited {
                    if inherited_prefix.is_some_and(|prefix| overridden.contains(&prefix))
                        && !initial.is_empty()
                        && !changes.iter().any(|(key, _)| *key == field.key)
                    {
                        changes.push((field.key, initial.clone()));
                    }
                }
                Ok(DialogCommand::Insert(
                    changes
                        .iter()
                        .map(|(key, value)| format!("{key}={value}\n"))
                        .collect(),
                ))
            }),
        };
        let kind = self.kind;
        let id = match row.id.clone() {
            // An item merged in is changed where it is.
            RowId::MergedItem {
                source, list, item, ..
            } => RowId::Item {
                entry: source,
                list,
                item,
            },
            id => id,
        };
        let insert = self.edit_handler(cx, move |text, built| {
            let changes = built
                .lines()
                .filter_map(|line| line.split_once('='))
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect::<Vec<_>>();
            let edited = apply_changes(kind, text, &id, &changes)?;
            minimal_edit(text, &edited)
        });
        self.open_dialog(spec, insert, window, cx);
    }

    /// The dialog of a `deploy.yml` setting: its value alone.
    fn edit_setting(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(value) = row.value("value").cloned() else {
            return;
        };
        if value.multiline {
            self.show_error(
                format!(
                    "{} goes on over several lines. Change it in the code.",
                    row.name
                ),
                cx,
            );
            return;
        }
        let known = match (&row.id, &self.entries) {
            (RowId::Entry(path), Some(entries)) => kamal_setting(&setting_key(entries, path)),
            _ => None,
        };
        let is_switch = matches!(value.text.as_str(), "true" | "false") && value.list.is_none();
        let field = if is_switch {
            OptionField::switch(
                "value",
                "Value",
                known.map_or("Whether it's on.", |field| field.description),
                value.text == "true",
            )
        } else if value.list.is_some() {
            OptionField::text(
                "value",
                "Values",
                known.map_or("Separate them with commas.", |field| field.description),
                "",
            )
            .initial(value.text)
        } else {
            OptionField::text(
                "value",
                "Value",
                known.map_or("What it's set to.", |field| field.description),
                "",
            )
            .initial(value.text)
        };
        let spec = OptionsSpec {
            id: "rails-yaml-file-setting",
            title: format!("Edit {}", row.name).into(),
            description: "Separate a list's items with commas, and leave the value empty to delete the setting. ERB such as <%= ENV[\"HOST\"] %> is kept as written.".into(),
            run_label: "Save",
            fields: vec![field],
            build: Rc::new(move |values| {
                let value = if is_switch {
                    values.switch("value").to_string()
                } else {
                    values.text("value").to_string()
                };
                Ok(DialogCommand::Insert(format!("value={value}\n")))
            }),
        };
        let kind = self.kind;
        let id = row.id.clone();
        let insert = self.edit_handler(cx, move |text, built| {
            let value = built.lines().next()?.strip_prefix("value=")?.to_string();
            let edited = apply_changes(kind, text, &id, &[("value".to_string(), value)])?;
            minimal_edit(text, &edited)
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entries) = &self.entries else {
            self.show_error(
                format!(
                    "{} holds YAML the visual editor can't show. Switch to Code to change it.",
                    self.kind.file_name
                ),
                cx,
            );
            return;
        };
        let kind = self.kind;
        let top_level = entries
            .iter()
            .map(|entry| entry.key.clone())
            .collect::<Vec<_>>();
        let environments = entries
            .iter()
            .filter(|entry| entry.is_mapping())
            .map(|entry| entry.key.clone())
            .collect::<Vec<_>>();
        let environment_field = |initial: String, description: &'static str| {
            let mut choices = environments.clone();
            choices.push(NEW_ENVIRONMENT.to_string());
            let initial = if environments.contains(&initial) {
                initial
            } else {
                NEW_ENVIRONMENT.to_string()
            };
            [
                OptionField::choice("place", "Environment", description, choices).initial(initial),
                OptionField::text(
                    "new_place",
                    "New environment",
                    "Its name, with letters, digits and underscores.",
                    "staging",
                )
                .shown_when("place", &[NEW_ENVIRONMENT]),
            ]
        };
        let setting_keys = match kind.rows {
            Rows::Settings => self
                .rows
                .iter()
                .filter_map(|row| match &row.id {
                    RowId::Entry(path) => Some(setting_key(entries, path)),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let mut fields = Vec::new();
        match kind.rows {
            Rows::TopLevel => {
                let name_description = if kind.is_rubocop() {
                    "Its department and name, such as Style/StringLiterals."
                } else {
                    "Its name, with letters, digits and underscores."
                };
                let mut name_field = OptionField::text(
                    "name",
                    kind.name_title,
                    name_description,
                    kind.name_placeholder,
                );
                if kind.is_rubocop()
                    && let Some(names) = RUBOCOP_COP_NAMES.get()
                {
                    name_field = name_field.suggest(Source::Fixed(names.as_slice()), false);
                }
                fields.push(name_field);
                let mut merge_choices = Vec::new();
                anchors(entries, &mut merge_choices);
                if !merge_choices.is_empty() {
                    let default_merge = merge_choices.first().cloned().unwrap_or_default();
                    merge_choices.push(NO_MERGE.to_string());
                    fields.push(
                        OptionField::choice(
                            "place",
                            "Inherits",
                            "The shared settings it starts from.",
                            merge_choices,
                        )
                        .initial(default_merge),
                    );
                }
            }
            Rows::Nested => {
                let environment = entries
                    .iter()
                    .rev()
                    .find(|entry| entry.is_mapping())
                    .map_or("production".to_string(), |entry| entry.key.clone());
                fields.extend(environment_field(
                    environment,
                    "The environment it runs in.",
                ));
                fields.push(OptionField::text(
                    "name",
                    kind.name_title,
                    "Its name, with letters, digits and underscores.",
                    kind.name_placeholder,
                ));
            }
            Rows::ListItems(lists) => {
                fields.push(OptionField::choice(
                    "name",
                    "Kind",
                    "Workers run jobs; dispatchers move scheduled jobs to their queues.",
                    lists
                        .iter()
                        .map(|(item_kind, _)| item_kind.to_string())
                        .collect(),
                ));
                let environment = entries
                    .iter()
                    .find(|entry| {
                        lists
                            .iter()
                            .any(|(_, list_key)| child(entry, list_key).is_some())
                    })
                    .map_or("default".to_string(), |entry| entry.key.clone());
                fields.extend(environment_field(
                    environment,
                    "Where it goes: the shared settings, or an environment.",
                ));
            }
            Rows::Settings => {
                fields.push(
                    OptionField::text(
                        "name",
                        "Setting",
                        "Its keys joined by dots, such as proxy.host.",
                        kind.name_placeholder,
                    )
                    .suggest(Source::Fixed(&KAMAL_SETTING_PATHS), false),
                );
                let is_switch = |name: &str| {
                    kamal_setting(name).is_some_and(|field| matches!(field.kind, FieldKind::Switch))
                };
                fields.push(
                    OptionField::switch("enabled", "Value", "Whether it's on.", false)
                        .shown_if("name", is_switch),
                );
                fields.push(
                    OptionField::text("value", "Value", "Separate a list's items with commas.", "")
                        .placeholder_from("name", |name| match kamal_setting(name) {
                            Some(Field {
                                kind: FieldKind::Text(example) | FieldKind::List(example),
                                ..
                            }) => example.to_string(),
                            _ => String::new(),
                        })
                        .shown_if("name", move |name| !is_switch(name)),
                );
            }
        }
        let mut added = Vec::new();
        if !matches!(kind.rows, Rows::Settings) {
            for field in kind.fields {
                // A nested setting is added by editing the new row.
                if field.key.contains('.') {
                    continue;
                }
                // A choice other fields show by, as a storage service's kind,
                // starts on its first choice, as a new row needs one.
                let decides = kind
                    .fields
                    .iter()
                    .any(|other| other.shown_when.is_some_and(|(key, _)| key == field.key));
                let mut option_field = match field.kind {
                    FieldKind::Choice(choices) if decides => OptionField::choice(
                        field.key,
                        field.title,
                        field.description,
                        choices.iter().map(|choice| choice.to_string()).collect(),
                    ),
                    _ => Self::option_field(field, ""),
                };
                if !field.items.is_empty() {
                    option_field = option_field.shown_when("name", field.items);
                }
                if kind.is_rubocop() && matches!(field.key, "EnforcedStyle" | "Max") {
                    let key = field.key;
                    option_field = option_field.shown_if("name", move |name| cop_takes(name, key));
                    if key == "EnforcedStyle" {
                        option_field = option_field.placeholder_from("name", |name| {
                            cop_defaults(name)
                                .and_then(|cop| cop.styles.first())
                                .map_or("double_quotes".to_string(), |style| style.to_string())
                        });
                    }
                }
                fields.push(option_field);
                added.push(*field);
            }
        }
        let spec = OptionsSpec {
            id: "rails-yaml-file-add",
            title: kind.add_label.into(),
            description: kind.add_tooltip.into(),
            run_label: "Add",
            fields,
            build: Rc::new(move |values| {
                let environment = match values.choice("place") {
                    NEW_ENVIRONMENT => values.text("new_place"),
                    place => place,
                };
                let (name, place) = match kind.rows {
                    Rows::ListItems(_) => (values.choice("name"), environment),
                    Rows::Nested => (values.text("name"), environment),
                    Rows::TopLevel => (
                        values.text("name"),
                        match values.choice("place") {
                            NO_MERGE => "",
                            place => place,
                        },
                    ),
                    Rows::Settings => (values.text("name"), ""),
                };
                match kind.rows {
                    Rows::Settings => {
                        if name.is_empty() {
                            return Err("Enter the setting.");
                        }
                        if !name.split('.').all(is_key_name) {
                            return Err("Setting takes keys joined by dots, such as proxy.host.");
                        }
                        if setting_keys.iter().any(|existing| existing == name) {
                            return Err("The file has that setting already. Edit it instead.");
                        }
                        let value = match kamal_setting(name) {
                            Some(Field {
                                kind: FieldKind::Switch,
                                ..
                            }) => values.switch("enabled").to_string(),
                            _ => values.text("value").to_string(),
                        };
                        if value.is_empty() {
                            return Err("Enter the value.");
                        }
                        return Ok(DialogCommand::Insert(format!("{name}\n\nvalue={value}\n")));
                    }
                    Rows::TopLevel if kind.is_rubocop() => {
                        if name.is_empty() {
                            return Err("Enter the cop.");
                        }
                        if !is_cop_name(name) {
                            return Err(
                                "Cop takes its department and name, such as Style/StringLiterals.",
                            );
                        }
                        if top_level.iter().any(|existing| existing == name) {
                            return Err("The file has that cop already. Edit it instead.");
                        }
                    }
                    Rows::TopLevel => {
                        if name.is_empty() {
                            return Err("Enter the name.");
                        }
                        if !is_key_name(name) {
                            return Err(
                                "Name takes letters, digits and underscores, such as staging.",
                            );
                        }
                        if top_level.iter().any(|existing| existing == name) {
                            return Err("The file has that name already. Edit it instead.");
                        }
                    }
                    Rows::Nested => {
                        if place.is_empty() {
                            return Err("Enter the environment.");
                        }
                        if name.is_empty() {
                            return Err("Enter the name.");
                        }
                        if !is_key_name(name) || !is_key_name(place) {
                            return Err(
                                "Name takes letters, digits and underscores, such as periodic_cleanup.",
                            );
                        }
                    }
                    Rows::ListItems(_) => {
                        if place.is_empty() {
                            return Err("Enter the environment.");
                        }
                        if !is_key_name(place) {
                            return Err(
                                "Environment takes letters, digits and underscores, such as staging.",
                            );
                        }
                    }
                }
                let mut built = format!("{name}\n{place}\n");
                let mut any = false;
                for field in &added {
                    if !Self::field_shown(field, values)
                        || (!field.items.is_empty() && !field.items.contains(&name))
                    {
                        continue;
                    }
                    let value = Self::field_value(field, values);
                    if value.is_empty()
                        || (matches!(field.kind, FieldKind::Switch) && value == "false")
                    {
                        continue;
                    }
                    any = true;
                    built.push_str(&format!("{}={value}\n", field.key));
                }
                if !any && !matches!(kind.rows, Rows::TopLevel) {
                    return Err("Enter at least one setting.");
                }
                Ok(DialogCommand::Insert(built))
            }),
        };
        let insert = self.edit_handler(cx, move |text, built| addition_edit(kind, text, built));
        self.open_dialog(spec, insert, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        let Some(entries) = &self.entries else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let range = match &row.id {
            RowId::Entry(path) => {
                // A section it's the only setting of goes with it, as an
                // empty one would be read as a null.
                let mut path = path.as_slice();
                while let Some((_, parent_path)) = path.split_last()
                    && entry_at(entries, parent_path)
                        .is_some_and(|parent| parent.children.len() == 1)
                {
                    path = parent_path;
                }
                let Some(entry) = entry_at(entries, path) else {
                    return;
                };
                if let Some(anchor) = &entry.anchor
                    && is_merged(entries, anchor)
                {
                    self.show_error(
                        format!(
                            "Others take their settings from `{anchor}`. Delete those first, or change it in the code."
                        ),
                        cx,
                    );
                    return;
                }
                deletion_range(&text, entry)
            }
            RowId::Item { entry, list, item } => {
                let Some(list) = entries.get(*entry).and_then(|entry| child(entry, list)) else {
                    return;
                };
                let items = list_items(&text, list);
                // The last item goes with its list, which would be left empty.
                if items.len() <= 1 {
                    deletion_range(&text, list)
                } else {
                    let Some(item) = items.get(*item) else {
                        return;
                    };
                    item.lines.clone()
                }
            }
            RowId::Inherited(name) => {
                self.show_error(
                    format!("{name} comes from a gem's settings. Edit it to override them."),
                    cx,
                );
                return;
            }
            RowId::MergedItem { entry, source, .. } => {
                let name = |index: &usize| {
                    entries
                        .get(*index)
                        .map_or(String::new(), |entry| entry.key.clone())
                };
                self.show_error(
                    format!(
                        "{} takes this {} from {}. Delete it there, or give {} its own in the code.",
                        name(entry),
                        row.name.to_lowercase(),
                        name(source),
                        name(entry),
                    ),
                    cx,
                );
                return;
            }
        };
        self.selected = None;
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let entries = self.entries.as_ref()?;
        let text = self.buffer.read(cx).text();
        let offset = match self.selected.as_ref()? {
            RowId::Entry(path) => entry_at(entries, path)?.start,
            RowId::Item {
                entry: list_entry,
                list,
                item,
            }
            | RowId::MergedItem {
                source: list_entry,
                list,
                item,
                ..
            } => {
                let list = child(entries.get(*list_entry)?, list)?;
                let item = list_items(&text, list).get(*item)?.clone();
                item.keys.first().map_or(item.lines.start, |key| key.start)
            }
            RowId::Inherited(_) => return None,
        };
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(offset.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn deploy_context_menu(
        &mut self,
        id: RowId,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inherited = matches!(id, RowId::Inherited(_));
        let merged = matches!(id, RowId::MergedItem { .. });
        self.select(Some(id), cx);
        let focus_handle = self.focus_handle.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .action(
                    if inherited { "Override…" } else { "Edit…" },
                    EditRow.boxed_clone(),
                )
                .separator()
                .action_disabled_when(inherited, "Show in Code", ShowRowInCode.boxed_clone())
                .separator()
                .action_disabled_when(inherited || merged, "Delete", DeleteRow.boxed_clone())
        });
        window.focus(&menu.focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
                if this
                    .context_menu
                    .as_ref()
                    .is_some_and(|(menu, _, _)| menu.focus_handle(cx).contains_focused(window, cx))
                {
                    window.focus(&this.focus_handle, cx);
                }
                this.context_menu = None;
                cx.notify();
            });
        self.context_menu = Some((menu, position, subscription));
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .justify_end()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                Button::new("add-row", self.kind.add_label)
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text(self.kind.add_tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            )
    }

    /// The column titles after the name's.
    fn value_titles(&self) -> Vec<&'static str> {
        if matches!(self.kind.rows, Rows::Settings) {
            vec!["Value"]
        } else {
            self.kind
                .columns
                .iter()
                .map(|column| column.title)
                .collect()
        }
    }

    fn value_keys(&self) -> Vec<&'static str> {
        if matches!(self.kind.rows, Rows::Settings) {
            vec!["value"]
        } else {
            self.kind.columns.iter().map(|column| column.key).collect()
        }
    }

    /// A row of cells: the name's, then the values', all but the last at
    /// fixed widths and the last as wide as what's left.
    fn cells(cells: Vec<AnyElement>) -> Div {
        let count = cells.len();
        h_flex()
            .w_full()
            .children(cells.into_iter().enumerate().map(|(column, cell)| {
                let wrapper = div().min_w_0().overflow_x_hidden().px_2().child(cell);
                if column + 1 == count {
                    wrapper.flex_1()
                } else if column == 0 {
                    wrapper.w(NAME_COLUMN_WIDTH).flex_none()
                } else {
                    wrapper.w(VALUE_COLUMN_WIDTH).flex_none()
                }
            }))
    }

    fn render_header(&self) -> AnyElement {
        let heading = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        let mut cells = vec![heading(self.kind.name_title)];
        cells.extend(self.value_titles().into_iter().map(heading));
        Self::cells(cells).py_0p5().into_any_element()
    }

    fn render_group(&self, title: String, note: Option<String>) -> AnyElement {
        h_flex()
            .flex_none()
            .gap_2()
            .px_2()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(title)
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .when_some(note, |row, note| {
                row.child(Label::new(note).size(LabelSize::Small).color(Color::Muted))
            })
            .into_any_element()
    }

    fn render_row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected.as_ref() == Some(&row.id);
        // A value it takes from the settings it merges in shows muted.
        let cell = |key: &str, cx: &App| {
            let (text, color) = match row.value(key) {
                Some(value) if value.inherited => (value.text.clone(), Color::Muted),
                Some(value) => (value.text.clone(), Color::Default),
                None => (String::new(), Color::Muted),
            };
            Label::new(text)
                .size(LabelSize::Small)
                .color(color)
                .buffer_font(cx)
                .truncate()
                .into_any_element()
        };
        let mut cells = vec![
            Label::new(row.name.clone())
                .size(LabelSize::Small)
                .color(Color::Accent)
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
        ];
        for key in self.value_keys() {
            cells.push(cell(key, cx));
        }
        let id = row.id.clone();
        let description = match (&row.id, &self.entries) {
            (RowId::Entry(path), Some(entries)) if matches!(self.kind.rows, Rows::Settings) => {
                kamal_setting(&setting_key(entries, path)).map(|field| field.description)
            }
            _ => None,
        };
        Self::cells(cells)
            .id(SharedString::from(format!("yaml-row-{:?}", row.id)))
            .when_some(description, |element, description| {
                element.tooltip(Tooltip::text(description))
            })
            .flex_none()
            .py_0p5()
            .when(selected, |element| element.bg(colors.element_selected))
            .when(!selected, |element| {
                element.hover(|style| style.bg(colors.ghost_element_hover))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let id = id.clone();
                    move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.deploy_context_menu(id.clone(), event.position, window, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.select(Some(id.clone()), cx);
                if event.click_count() >= 2 {
                    this.edit_selected(window, cx);
                }
            }))
            .into_any_element()
    }

    /// The rows with the headings of the groups they're in.
    fn render_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(entries) = &self.entries else {
            return Vec::new();
        };
        let mut elements = Vec::new();
        match self.kind.rows {
            Rows::TopLevel => {
                for row in self.rows.iter().filter(|row| row.group.is_none()) {
                    elements.push(self.render_row(row, cx));
                }
                // The cops `.rubocop.yml` takes from gems, under each gem.
                for (index, (gem, _)) in self.inherited.iter().enumerate() {
                    elements.push(self.render_group(
                        format!("From {gem}"),
                        Some("Edit one to override it.".to_string()),
                    ));
                    for row in self.rows.iter().filter(|row| row.group == Some(index)) {
                        elements.push(self.render_row(row, cx));
                    }
                }
                if let Some(error) = &self.inherited_error {
                    elements.push(self.render_group(
                        "Gem settings".to_string(),
                        Some(format!("Couldn't be read: {error}")),
                    ));
                }
            }
            Rows::Nested | Rows::ListItems(_) => {
                for (index, entry) in entries.iter().enumerate() {
                    if !entry.value.is_empty() {
                        continue;
                    }
                    elements.push(self.render_group(entry.key.clone(), environment_note(entry)));
                    for row in self.rows.iter().filter(|row| row.group == Some(index)) {
                        elements.push(self.render_row(row, cx));
                    }
                }
            }
            Rows::Settings => {
                let mut group = None;
                for (position, row) in self.rows.iter().enumerate() {
                    if position == 0 || row.group != group {
                        group = row.group;
                        let title = match row.group {
                            Some(index) => entries
                                .get(index)
                                .map_or_else(String::new, |entry| entry.key.clone()),
                            None => GENERAL.to_string(),
                        };
                        elements.push(self.render_group(title, None));
                    }
                    elements.push(self.render_row(row, cx));
                }
            }
        }
        elements
    }
}

impl EventEmitter<ItemEvent> for YamlFileEditor {}

impl Focusable for YamlFileEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for YamlFileEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        self.kind.file_name.into()
    }

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        f(*event)
    }

    fn breadcrumb_location(&self, _cx: &App) -> ToolbarItemLocation {
        ToolbarItemLocation::PrimaryLeft
    }

    fn breadcrumbs(&self, cx: &App) -> Option<(Vec<HighlightedText>, Option<Font>)> {
        visual_editor::file_breadcrumbs(&self.buffer, &self.project, cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_dirty()
    }

    fn has_conflict(&self, cx: &App) -> bool {
        self.buffer.read(cx).has_conflict()
    }

    fn can_save(&self, _cx: &App) -> bool {
        true
    }

    fn save(
        &mut self,
        _options: SaveOptions,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let buffer = self.buffer.clone();
        project.update(cx, |project, cx| project.save_buffer(buffer, cx))
    }
}

impl Render for YamlFileEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let message: Option<SharedString> = match &self.entries {
            None => Some(
                format!(
                    "{} holds YAML the visual editor can't show. Switch to Code to change it.",
                    self.kind.file_name
                )
                .into(),
            ),
            Some(_) if self.rows.is_empty() => Some(
                format!(
                    "No {} yet. Use {} to add one.",
                    self.kind.plural, self.kind.add_label
                )
                .into(),
            ),
            Some(_) => None,
        };
        let rows = self.render_rows(cx);
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context("RailsYamlFileEditor")
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &menu::Confirm, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &EditRow, window, cx| this.edit_selected(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteRow, _, cx| this.delete_selected(cx)))
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| buffer.redo(cx));
            }))
            .on_action(
                cx.listener(|this, _: &ShowRowInCode, window, cx| this.show_in_code(window, cx)),
            )
            .child(self.render_toolbar(cx))
            .when(!self.rows.is_empty(), |this| {
                this.child(
                    div()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(self.render_header()),
                )
            })
            // The scrollbar goes on a wrapper rather than on the list: on the
            // list it would scroll with the rows and count toward their height.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("yaml-file-rows")
                            .size_full()
                            .pb_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(rows)
                            .when_some(message, |list, message| {
                                list.child(
                                    div().p_2().child(
                                        Label::new(message)
                                            .size(LabelSize::Small)
                                            .color(Color::Muted),
                                    ),
                                )
                            }),
                    )
                    .vertical_scrollbar_for(&self.scroll_handle, window, cx),
            )
            .children(self.context_menu.as_ref().map(|(menu, position, _)| {
                deferred(
                    anchored()
                        .position(*position)
                        .anchor(Anchor::TopLeft)
                        .child(menu.clone()),
                )
                .with_priority(1)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CACHE_YML: &str = "default: &default
  store_options:
    # max_age: <%= 60.days.to_i %>
    max_size: <%= 256.megabytes %>
    namespace: <%= Rails.env %>

development:
  <<: *default

production:
  database: cache
  <<: *default
";

    const QUEUE_YML: &str = "default: &default
  dispatchers:
    - polling_interval: 1
      batch_size: 500
  workers:
    - queues: \"*\"
      threads: 3
      polling_interval: 1

production:
  <<: *default
";

    const RECURRING_YML: &str = "# examples:
#   periodic_cleanup:
#     class: CleanSoftDeletedRecordsJob

production:
  clear_solid_queue_finished_jobs:
    command: \"SolidQueue::Job.clear_finished_in_batches\"
    schedule: every hour at minute 12
";

    const DEPLOY_YML: &str = "service: app

servers:
  web:
    - 192.168.0.1

registry:
  server: localhost:5555

env:
  secret:
    - RAILS_MASTER_KEY
  clear:
    SOLID_QUEUE_IN_PUMA: true

volumes:
  - \"app_storage:/rails/storage\"
";

    fn rows_of(kind: &FileKind, text: &str) -> Vec<Row> {
        let entries = parse_yaml(text).expect("the file parses");
        rows(kind, text, &entries)
    }

    fn value<'a>(row: &'a Row, key: &str) -> Option<&'a str> {
        row.value(key).map(|value| value.text.as_str())
    }

    fn applied(edit: Option<(Range<usize>, String)>, text: &str) -> String {
        let (range, new_text) = edit.expect("there is an edit");
        let mut text = text.to_string();
        text.replace_range(range, &new_text);
        text
    }

    #[test]
    fn test_file_kinds() {
        assert!(file_kind("config/cable.yml").is_some());
        assert!(file_kind("app/config/storage.yml").is_some());
        assert!(file_kind("config/deploy.yml").is_some());
        assert!(file_kind("config/deploy.staging.yml").is_none());
        assert!(file_kind("config/database.yml").is_none());
        assert!(file_kind("cable.yml").is_none());
    }

    #[test]
    fn test_inherited_nested_values() {
        let rows = rows_of(&CACHE, CACHE_YML);
        let names = rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, vec!["default", "development", "production"]);
        let production = &rows[2];
        assert_eq!(value(production, "database"), Some("cache"));
        let max_size = production
            .value("store_options.max_size")
            .expect("it merges max_size in");
        assert!(max_size.inherited);
        assert_eq!(max_size.text, "<%= 256.megabytes %>");
        assert_eq!(value(&rows[0], "store_options.max_age"), None);
    }

    #[test]
    fn test_setting_a_nested_key() {
        let changes = [(
            "store_options.max_age".to_string(),
            "<%= 1.day %>".to_string(),
        )];
        let edited = apply_changes(&CACHE, CACHE_YML, &RowId::Entry(vec![0]), &changes)
            .expect("the change applies");
        assert!(edited.contains("    namespace: <%= Rails.env %>\n    max_age: <%= 1.day %>\n"));
        let changes = [("store_options.max_size".to_string(), "1".to_string())];
        let edited = apply_changes(&CACHE, CACHE_YML, &RowId::Entry(vec![2]), &changes)
            .expect("the change applies");
        assert!(edited.ends_with("  <<: *default\n  store_options:\n    max_size: 1\n"));
    }

    #[test]
    fn test_queue_processes() {
        let rows = rows_of(&QUEUE, QUEUE_YML);
        let summary = rows
            .iter()
            .map(|row| {
                (
                    row.name.as_str(),
                    value(row, "queues"),
                    value(row, "batch_size"),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            vec![
                ("Worker", Some("*"), None),
                ("Dispatcher", None, Some("500")),
                // production's, which it takes from default.
                ("Worker", Some("*"), None),
                ("Dispatcher", None, Some("500")),
            ]
        );
        assert!(!rows[0].values[0].1.inherited);
        assert!(rows[2].values[0].1.inherited);
        assert_eq!(
            rows[2].id,
            RowId::MergedItem {
                entry: 1,
                source: 0,
                list: "workers".to_string(),
                item: 0,
            }
        );
        let worker = rows[0].id.clone();
        let changes = [
            ("threads".to_string(), "5".to_string()),
            ("polling_interval".to_string(), String::new()),
            ("processes".to_string(), "2".to_string()),
        ];
        let edited = apply_changes(&QUEUE, QUEUE_YML, &worker, &changes).expect("it applies");
        assert!(edited.contains("    - queues: \"*\"\n      threads: 5\n      processes: 2\n\n"));
    }

    #[test]
    fn test_adding_a_second_worker() {
        let built = "Worker\ndefault\nqueues=mailers\nthreads=1\n";
        let edited = applied(addition_edit(&QUEUE, QUEUE_YML, built), QUEUE_YML);
        assert!(edited.contains(
            "      polling_interval: 1\n    - queues: mailers\n      threads: 1\n\nproduction:"
        ));
        let rows = rows_of(&QUEUE, &edited);
        assert_eq!(rows.len(), 6);
        assert_eq!(value(&rows[1], "queues"), Some("mailers"));
    }

    #[test]
    fn test_recurring_tasks() {
        let rows = rows_of(&RECURRING, RECURRING_YML);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "clear_solid_queue_finished_jobs");
        assert_eq!(value(&rows[0], "schedule"), Some("every hour at minute 12"));
        let built = "cleanup\nproduction\nclass=CleanupJob\nschedule=every day\n";
        let edited = applied(
            addition_edit(&RECURRING, RECURRING_YML, built),
            RECURRING_YML,
        );
        assert!(
            edited.ends_with(
                "minute 12\n  cleanup:\n    class: CleanupJob\n    schedule: every day\n"
            )
        );
    }

    #[test]
    fn test_adding_a_service() {
        let text = "local:\n  service: Disk\n";
        let built = "amazon\n\nservice=S3\nbucket=files\n";
        let edited = applied(addition_edit(&STORAGE, text, built), text);
        assert_eq!(
            edited,
            "local:\n  service: Disk\n\namazon:\n  service: S3\n  bucket: files\n"
        );
    }

    #[test]
    fn test_deploy_settings() {
        let rows = rows_of(&DEPLOY, DEPLOY_YML);
        let summary = rows
            .iter()
            .map(|row| (row.group, row.name.as_str(), value(row, "value")))
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            vec![
                (None, "service", Some("app")),
                (None, "volumes", Some("app_storage:/rails/storage")),
                (Some(1), "web", Some("192.168.0.1")),
                (Some(2), "server", Some("localhost:5555")),
                (Some(3), "secret", Some("RAILS_MASTER_KEY")),
                (Some(3), "clear.SOLID_QUEUE_IN_PUMA", Some("true")),
            ]
        );
        let web = rows[2].id.clone();
        let changes = [("value".to_string(), "10.0.0.1, 10.0.0.2".to_string())];
        let edited = apply_changes(&DEPLOY, DEPLOY_YML, &web, &changes).expect("it applies");
        assert!(edited.contains("  web:\n    - 10.0.0.1\n    - 10.0.0.2\n\nregistry:"));
    }

    #[test]
    fn test_adding_deploy_settings() {
        let edited = applied(
            addition_edit(&DEPLOY, DEPLOY_YML, "proxy.host\n\nvalue=app.example.com\n"),
            DEPLOY_YML,
        );
        assert!(edited.ends_with("\n\nproxy:\n  host: app.example.com\n"));
        let edited = applied(
            addition_edit(&DEPLOY, DEPLOY_YML, "registry.username\n\nvalue=me\n"),
            DEPLOY_YML,
        );
        assert!(edited.contains("  server: localhost:5555\n  username: me\n"));
        assert_eq!(
            addition_edit(&DEPLOY, DEPLOY_YML, "service\n\nvalue=other\n"),
            None
        );
    }

    #[test]
    fn test_kamal_settings() {
        let parsed = KAMAL_SETTINGS_TABLE
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        assert_eq!(KAMAL_SETTINGS.len(), parsed, "every line parses");
        assert!(KAMAL_SETTINGS.len() > 100);
        let mut paths = KAMAL_SETTING_PATHS.clone();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), KAMAL_SETTINGS.len(), "paths are unique");
        assert!(matches!(
            kamal_setting("servers.workers.cmd").map(|field| field.kind),
            Some(FieldKind::Text(_))
        ));
        assert!(matches!(
            kamal_setting("accessories.redis.directories").map(|field| field.kind),
            Some(FieldKind::List(_))
        ));
        assert!(matches!(
            kamal_setting("proxy.ssl").map(|field| field.kind),
            Some(FieldKind::Switch)
        ));
        let edited = applied(
            addition_edit(&DEPLOY, DEPLOY_YML, "builder.secrets\n\nvalue=A, B\n"),
            DEPLOY_YML,
        );
        assert!(
            edited.ends_with("\n\nbuilder:\n  secrets: [ A, B ]\n"),
            "{edited}"
        );
    }

    #[test]
    fn test_rubocop_inherit_gem() {
        let text = "inherit_gem: { rubocop-rails-omakase: rubocop.yml }\n\nStyle/StringLiterals:\n  Exclude: [ bin/* ]\n";
        let entries = parse_yaml(text).expect("it parses");
        assert_eq!(
            inherit_gems(text, &entries),
            vec![(
                "rubocop-rails-omakase".to_string(),
                vec!["rubocop.yml".to_string()]
            )]
        );
        let block = "inherit_gem:\n  a-gem:\n    - one.yml\n    - two.yml\n";
        let block_entries = parse_yaml(block).expect("it parses");
        assert_eq!(
            inherit_gems(block, &block_entries),
            vec![(
                "a-gem".to_string(),
                vec!["one.yml".to_string(), "two.yml".to_string()]
            )]
        );

        let gem_settings = "plugins:\n  - rubocop-rails\n\ninherit_mode:\n  merge:\n    - Exclude\n\nStyle:\n  Enabled: false\n\nStyle/StringLiterals:\n  Enabled: true\n  EnforcedStyle: double_quotes\n";
        let cops = inherited_cops(&RUBOCOP, gem_settings);
        let names = cops.iter().map(|cop| cop.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, vec!["Style", "Style/StringLiterals"]);

        let mut rows = rows_of(&RUBOCOP, text);
        assert_eq!(rows.len(), 1);
        with_inherited(
            &RUBOCOP,
            &mut rows,
            &[("rubocop-rails-omakase".to_string(), cops)],
        );
        let names = rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, vec!["Style/StringLiterals", "Style"]);
        let own = &rows[0];
        assert_eq!(value(own, "EnforcedStyle"), Some("double_quotes"));
        assert!(
            own.value("EnforcedStyle")
                .is_some_and(|value| value.inherited)
        );
        assert!(own.value("Exclude").is_some_and(|value| !value.inherited));
        assert_eq!(rows[1].id, RowId::Inherited("Style".to_string()));
        assert_eq!(rows[1].group, Some(0));

        let changes = [("Enabled".to_string(), "true".to_string())];
        let edited = apply_changes(&RUBOCOP, text, &rows[1].id, &changes).expect("it applies");
        assert!(
            edited.ends_with("\n\nStyle:\n  Enabled: true\n"),
            "{edited}"
        );
    }

    #[test]
    fn test_rubocop() {
        let text = "# Omakase Ruby styling for Rails\ninherit_gem: { rubocop-rails-omakase: rubocop.yml }\n\nStyle/StringLiterals:\n  EnforcedStyle: single_quotes\n";
        assert!(file_kind(".rubocop.yml").is_some());
        assert!(file_kind("blog/.rubocop.yml").is_some());
        let rows = rows_of(&RUBOCOP, text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Style/StringLiterals");
        assert_eq!(value(&rows[0], "EnforcedStyle"), Some("single_quotes"));
        let built = "Layout/LineLength\n\nEnabled=false\nExclude=db/schema.rb, bin/*\n";
        let edited = applied(addition_edit(&RUBOCOP, text, built), text);
        assert!(
            edited.ends_with(
                "\n\nLayout/LineLength:\n  Enabled: false\n  Exclude: [ db/schema.rb, bin/* ]\n"
            ),
            "{edited}"
        );
        assert!(is_cop_name("Style/StringLiterals"));
        assert!(!is_cop_name("Style/"));
    }

    #[test]
    fn test_minimal_edit() {
        assert_eq!(minimal_edit("abc", "abc"), None);
        assert_eq!(minimal_edit("a1c", "a22c"), Some((1..2, "22".to_string())));
    }

    #[test]
    fn test_list_items_and_job_classes() {
        assert_eq!(
            list_items_of("db/schema.rb, bin/*  vendor/**/*"),
            vec!["db/schema.rb", "bin/*", "vendor/**/*"]
        );
        assert_eq!(
            list_items_of("<%= ENV[\"A B\"] %>, c"),
            vec!["<%= ENV[\"A B\"] %>", "c"]
        );
        assert_eq!(job_class("cleanup"), "CleanupJob");
        assert_eq!(job_class("admin/purge_users"), "Admin::PurgeUsersJob");
        assert_eq!(job_class("CleanupJob"), "CleanupJob");
    }

    #[test]
    fn test_cop_defaults() {
        let cops = parse_cop_defaults(
            "AllCops:\n  NewCops: pending\n\nStyle/StringLiterals:\n  Enabled: true\n  EnforcedStyle: single_quotes\n  SupportedStyles:\n    - single_quotes\n    - double_quotes\n\nLayout/LineLength:\n  Max: 120\n",
        );
        assert_eq!(cops.len(), 2);
        assert_eq!(cops[0].name, "Style/StringLiterals");
        assert_eq!(cops[0].styles, &["single_quotes", "double_quotes"]);
        assert!(cops[0].has_style && !cops[0].has_max);
        assert!(cops[1].has_max && !cops[1].has_style);
    }

    #[test]
    fn test_all_cops_fields() {
        assert_eq!(RUBOCOP.fields_of(ALL_COPS)[0].key, "TargetRubyVersion");
        assert_eq!(RUBOCOP.fields_of("Style/StringLiterals")[0].key, "Enabled");
        assert!(matches!(
            RUBOCOP.field("NewCops").map(|field| field.kind),
            Some(FieldKind::Choice(_))
        ));
        let rows = rows_of(&RUBOCOP, "AllCops:\n  TargetRubyVersion: 3.3\n");
        assert_eq!(value(&rows[0], "TargetRubyVersion"), Some("3.3"));
    }

    #[test]
    fn test_overriding_an_inherited_nested_value_keeps_the_others() {
        // What the dialog builds when production's max_size changes: the
        // namespace it took from default is written along with it.
        let rows = rows_of(&CACHE, CACHE_YML);
        let production = rows
            .iter()
            .find(|row| row.name == "production")
            .expect("production shows");
        let changes = [
            ("store_options.max_size".to_string(), "1".to_string()),
            (
                "store_options.namespace".to_string(),
                "<%= Rails.env %>".to_string(),
            ),
        ];
        let edited =
            apply_changes(&CACHE, CACHE_YML, &production.id, &changes).expect("it applies");
        assert!(edited.contains(
            "production:\n  database: cache\n  <<: *default\n  store_options:\n    max_size: 1\n    namespace: <%= Rails.env %>\n"
        ));
    }
}
