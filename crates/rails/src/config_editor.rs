//! A visual editor of `config/application.rb`, the files in
//! `config/environments` and the assets initializer: the `config.…` settings
//! in their configuration block, or at the initializer's top level, by the
//! framework they configure, with the comment above each as its description.
//! A setting commented out shows muted, to be enabled in place. Settings are
//! edited, added and deleted in dialogs that change only their own lines.

use std::{ops::Range, rc::Rc, sync::LazyLock};

use anyhow::Result;
use gpui::{
    Action as _, Anchor, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Font, FontWeight, KeyContext, MouseButton, MouseDownEvent, Pixels,
    Render, ScrollHandle, Subscription, Task, WeakEntity, Window, actions, anchored, deferred, px,
};
use language::{Buffer, BufferEvent, HighlightedText, Point};
use project::Project;
use ui::{ContextMenu, Tooltip, WithScrollbar as _, prelude::*};
use ui_input::{ErasedEditorEvent, InputField};
use util::ResultExt as _;
use visual_editor::VisualEditorProvider;
use workspace::{
    ItemHandle, ToolbarItemLocation, Workspace,
    item::{Item, ItemEvent, SaveOptions},
};

use crate::options_dialog::{self, DialogCommand, InsertHandler, OptionField, OptionsSpec};
use crate::project_facts::Source;

actions!(
    config_editor,
    [
        /// Opens the dialog that edits the selected setting.
        EditSetting,
        /// Enables the selected setting when it's commented out, and opens
        /// the dialog that edits it otherwise.
        ConfirmSetting,
        /// Uncomments the selected setting.
        EnableSetting,
        /// Deletes the selected setting.
        DeleteSetting,
        /// Shows the code, with the cursor on the selected setting.
        ShowSettingInCode,
    ]
);

const CONFIGURING_GUIDE: &str = "https://guides.rubyonrails.org/configuring.html";
const GENERAL: &str = "General";
/// Setting, Value and Description.
const COLUMN_COUNT: usize = 3;
/// The widths of Setting and Value; Description takes the rest of the row.
const COLUMN_WIDTHS: [Pixels; COLUMN_COUNT - 1] = [px(300.), px(280.)];

/// The kind of value a setting Rails knows takes.
#[derive(Debug, PartialEq, Eq)]
enum KnownValue {
    /// `true` or `false`.
    Boolean,
    /// One of a few values.
    Choices(Vec<&'static str>),
    /// Any Ruby, such as the example given.
    Ruby(&'static str),
}

/// A setting from the Rails configuration guide.
struct KnownSetting {
    /// Its name after `config.`.
    path: &'static str,
    value: KnownValue,
    description: &'static str,
}

/// The settings the Rails configuration guide documents that are assigned,
/// in its order: name after `config.` | BOOL, CHOICES or RUBY | the choices,
/// or an example of the Ruby | what it does.
const KNOWN_SETTINGS_TABLE: &str = r##"
add_autoload_paths_to_load_path | BOOL | | Whether autoload paths are added to the load path; false is recommended with Zeitwerk.
allow_concurrency | BOOL | | Whether requests run concurrently; set false only if the code is not thread safe.
asset_host | RUBY | "cdn.example.com" | Host used for assets, useful when a CDN serves them.
assume_ssl | BOOL | | Makes the app treat every request as HTTPS, for use behind an SSL-terminating proxy.
autoflush_log | BOOL | | Whether log output is written immediately instead of being buffered.
autoload_once_paths | RUBY | [] | Paths whose autoloaded constants are not wiped on each reload.
autoload_paths | RUBY | [] | Paths Rails autoloads constants from; changing them is discouraged since Rails 6.
beginning_of_week | CHOICES | :monday, :tuesday, :wednesday, :thursday, :friday, :saturday, :sunday | The default beginning of the week for the application.
cache_classes | BOOL | | Old setting equal to the inverse of enable_reloading, kept for compatibility.
cache_store | CHOICES | :memory_store, :file_store, :mem_cache_store, :null_store, :redis_cache_store, :solid_cache_store | Which store backs Rails.cache.
colorize_logging | BOOL | | Whether log output uses ANSI color codes.
consider_all_requests_local | BOOL | | Whether errors show detailed debugging information in the HTTP response.
console | RUBY | Pry | The class used as the console when running bin/rails console.
content_security_policy_nonce_auto | BOOL | | Whether CSP nonces are added automatically.
content_security_policy_nonce_directives | RUBY | %w[ script-src style-src ] | Which CSP directives receive nonces.
content_security_policy_nonce_generator | RUBY | ->(request) { SecureRandom.base64(16) } | Generates the CSP nonce value.
content_security_policy_report_only | BOOL | | Whether CSP violations are only reported instead of blocked.
credentials.content_path | RUBY | "config/credentials/production.yml.enc" | Path of the encrypted credentials file.
credentials.key_path | RUBY | "config/credentials/production.key" | Path of the encrypted credentials key file.
debug_exception_response_format | CHOICES | :api, :default | Response format for errors in development; :api for API-only apps by default.
disable_sandbox | BOOL | | Whether starting a console in sandbox mode is prohibited, to avoid long sessions.
dom_testing_default_html_version | CHOICES | :html4, :html5 | Whether test helpers parse HTML with the HTML4 or HTML5 parser by default.
eager_load | BOOL | | Whether all registered eager load namespaces are loaded at boot.
eager_load_paths | RUBY | ["app/services"] | Paths eager loaded at boot when eager_load is true; defaults to every app folder.
enable_reloading | BOOL | | Whether application classes are reloaded between web requests when they change.
encoding | RUBY | "UTF-8" | The application-wide encoding.
exceptions_app | RUBY | MyExceptionsApp | Rack app that ShowExceptions calls when an exception happens.
file_watcher | RUBY | ActiveSupport::EventedFileUpdateChecker | Class used to detect file changes when reload_classes_only_on_change is set.
filter_parameters | RUBY | [:passw, :secret, :token] | Parameter names filtered out of logs and out of Active Record inspect output.
filter_redirect | RUBY | ["s3.amazonaws.com", /private-match/] | Redirect URLs, as strings or regexps, filtered out of application logs.
force_ssl | BOOL | | Forces all requests over HTTPS and makes https the default URL protocol.
helpers_paths | RUBY | ["lib/helpers"] | Additional paths from which view helpers are loaded.
host_authorization | RUBY | { exclude: ->(request) { request.path == "/up" } } | Options for the HostAuthorization middleware, such as excluded requests.
javascript_path | RUBY | "javascript" | Path of the app's JavaScript, relative to the app directory.
log_file_size | RUBY | 104_857_600 | Maximum size of the Rails log file in bytes.
log_formatter | RUBY | ActiveSupport::Logger::SimpleFormatter.new | Formatter used by the Rails logger.
log_level | CHOICES | :debug, :info, :warn, :error, :fatal, :unknown | How verbose the Rails logger is; :info in production, :debug elsewhere by default.
log_tags | RUBY | [:request_id] | Request details, such as request id or subdomain, added as tags to log lines.
logger | RUBY | ActiveSupport::Logger.new(STDOUT) | The logger used for Rails.logger and related Active Record logging.
precompile_filter_parameters | BOOL | | Whether filter_parameters is precompiled up front for faster filtering.
public_file_server.enabled | BOOL | | Whether Rails serves static files from public; set false if the web server should.
railties_order | RUBY | [:all] | The order in which Railties and engines are loaded.
rake_eager_load | BOOL | | Whether the application is eager loaded when running Rake tasks.
relative_url_root | RUBY | "/app1" | Path prefix used when the app is deployed to a subdirectory.
reload_classes_only_on_change | BOOL | | Whether reloading happens only when tracked files change; ignored if reloading is off.
require_master_key | BOOL | | Whether the app refuses to boot without a master key.
sandbox_by_default | BOOL | | Whether the Rails console starts in sandbox mode unless --no-sandbox is given.
secret_key_base | RUBY | ENV["SECRET_KEY_BASE"] | Fallback secret for the key generator; credentials are recommended instead.
server_timing | BOOL | | Whether the ServerTiming middleware adds performance headers to responses.
silence_healthcheck_path | RUBY | "/up" | Health check path whose requests are kept out of the logs.
ssl_options | RUBY | {} | Options for the ActionDispatch::SSL middleware.
time_zone | RUBY | "Central Time (US & Canada)" | The application's default time zone, which also makes Active Record zone aware.
yjit | RUBY | { stats: true } | Enables YJIT on Ruby 3.3 and later; can also take a hash of YJIT options.
assets.css_compressor | CHOICES | :yui | CSS compressor; sass-rails sets the default and :yui is the listed alternative.
assets.js_compressor | CHOICES | :terser, :closure, :uglifier, :yui | JavaScript compressor, each option needing its matching gem.
assets.gzip | BOOL | | Whether gzipped copies of compiled assets are created alongside plain ones.
assets.paths | RUBY | ["vendor/assets/fonts"] | Extra directories searched when looking up assets.
assets.precompile | RUBY | ["admin.css", "admin.js"] | Extra assets precompiled by assets:precompile.
assets.unknown_asset_fallback | BOOL | | Controls pipeline behavior when a requested asset is missing from the pipeline.
assets.prefix | RUBY | "/assets" | URL prefix from which assets are served.
assets.manifest | RUBY | "public/assets/manifest.json" | Full path of the asset precompiler's manifest file.
assets.digest | BOOL | | Whether asset names include SHA256 fingerprints.
assets.debug | BOOL | | Whether asset concatenation and compression are disabled.
assets.version | RUBY | "1.0" | String mixed into the hash so all assets are recompiled when it changes.
assets.compile | BOOL | | Whether live Sprockets compilation is enabled in production.
assets.logger | RUBY | Logger.new(STDOUT) | Logger for asset requests; false turns off asset request logging.
assets.quiet | BOOL | | Whether logging of asset requests is disabled.
i18n.available_locales | RUBY | [:en, :es] | Permitted locales for the app; defaults to all locale keys found in locale files.
i18n.default_locale | RUBY | :en | The default locale used for internationalization.
i18n.enforce_available_locales | BOOL | | Whether locales missing from available_locales raise an error.
i18n.load_path | RUBY | Rails.root.glob("config/locales/**/*.{yml,rb}") | Where Rails looks for locale files.
i18n.raise_on_missing_translations | CHOICES | true, false, :strict | Whether missing translations raise; :strict also raises in models.
i18n.fallbacks | RUBY | true | Fallback locales for missing translations; can be true, a list or a per-locale hash.
active_model.i18n_customize_full_message | BOOL | | Whether locale files can override the format used by full error messages.
active_record.logger | RUBY | ActiveSupport::Logger.new(STDOUT) | Logger passed to new database connections; nil disables logging.
active_record.primary_key_prefix_type | CHOICES | nil, :table_name, :table_name_with_underscore | How primary key columns are named; nil keeps the default id name.
active_record.table_name_prefix | RUBY | "northwest_" | A string prepended to all table names.
active_record.table_name_suffix | RUBY | "_northwest" | A string appended to all table names.
active_record.schema_migrations_table_name | RUBY | "schema_migrations" | Name of the schema migrations table.
active_record.internal_metadata_table_name | RUBY | "ar_internal_metadata" | Name of the internal metadata table.
active_record.protected_environments | RUBY | ["production"] | Environments where destructive actions are prohibited.
active_record.pluralize_table_names | BOOL | | Whether model class names map to plural table names.
active_record.default_timezone | CHOICES | :utc, :local | Whether dates read from the database are treated as UTC or local time.
active_record.schema_format | CHOICES | :ruby, :sql | Format used when dumping the database schema to a file.
active_record.error_on_ignored_order | BOOL | | Whether an ignored order in a batch query raises an error instead of warning.
active_record.timestamped_migrations | BOOL | | Whether migrations are named with timestamps instead of serial numbers.
active_record.automatically_invert_plural_associations | BOOL | | Whether inverse association lookups also try plural association names.
active_record.validate_migration_timestamps | BOOL | | Whether migrations dated more than a day ahead raise an error.
active_record.db_warnings_action | CHOICES | :ignore, :log, :raise, :report | What happens on SQL warnings; a custom proc is also accepted.
active_record.db_warnings_ignore | RUBY | [/Invalid utf8mb4 character string/, "1062"] | Warning codes or messages to ignore, given as strings or regexps.
active_record.migration_error | CHOICES | :page_load, :app_start, false | Raises an error when migrations are pending.
active_record.migration_strategy | RUBY | CustomMigrationStrategy | Class that performs the schema statements used inside migrations.
active_record.schema_versions_formatter | RUBY | CustomSchemaVersionsFormatter | Class that formats the version rows written by the schema dumper.
active_record.lock_optimistically | BOOL | | Whether Active Record uses optimistic locking.
active_record.cache_timestamp_format | RUBY | :usec | Format of the timestamp value used in cache keys.
active_record.record_timestamps | BOOL | | Whether create and update operations set timestamps on records.
active_record.partial_inserts | BOOL | | Whether new records insert only attributes that differ from the defaults.
active_record.partial_updates | BOOL | | Whether updates write only changed attributes; pair it with optimistic locking.
active_record.maintain_test_schema | BOOL | | Whether the test database schema is kept in sync with the schema file.
active_record.dump_schema_after_migration | BOOL | | Whether the schema file is dumped after running migrations.
active_record.dump_schemas | CHOICES | :schema_search_path, :all | Which schemas are dumped; comma-separated schema names also work.
active_record.before_committed_on_all_records | BOOL | | Whether before_committed callbacks run on every enrolled copy of a record.
active_record.belongs_to_required_by_default | BOOL | | Whether belongs_to associations are required, so records fail validation without them.
active_record.belongs_to_required_validates_foreign_key | BOOL | | Whether required belongs_to validation checks only the foreign key columns.
active_record.marshalling_format_version | CHOICES | 6.1, 7.1 | Marshal format for records; 7.1 is faster but unreadable by Rails older than 7.1.
active_record.action_on_strict_loading_violation | CHOICES | :raise, :log | Whether strict loading violations raise an exception or are logged.
active_record.strict_loading_by_default | BOOL | | Whether strict loading mode is enabled by default.
active_record.strict_loading_mode | CHOICES | :all, :n_plus_one_only | Which strict loading violations are reported.
active_record.index_nested_attribute_errors | BOOL | | Whether errors for nested has_many records are shown with their index.
active_record.use_schema_cache_dump | BOOL | | Whether schema information is read from the schema cache dump file.
active_record.cache_versioning | BOOL | | Whether cache_key stays stable while the changing part moves into cache_version.
active_record.collection_cache_versioning | BOOL | | Lets relation cache keys be reused by moving changing data into the cache version.
active_record.has_many_inversing | BOOL | | Whether traversing belongs_to also sets the inverse on has_many associations.
active_record.automatic_scope_inversing | BOOL | | Whether inverse_of is inferred automatically for associations with a scope.
active_record.destroy_association_async_job | RUBY | ActiveRecord::DestroyAssociationAsyncJob | Job class used to destroy associated records in the background.
active_record.destroy_association_async_batch_size | RUBY | nil | Maximum records destroyed per background job for dependent destroy_async.
active_record.queues.destroy | RUBY | nil | Active Job queue for destroy jobs; nil uses the default queue.
active_record.enumerate_columns_in_select_statements | BOOL | | Whether SELECT statements list columns explicitly instead of using a wildcard.
active_record.verify_foreign_keys_for_fixtures | BOOL | | Whether foreign keys are checked after test fixtures load; PostgreSQL and SQLite only.
active_record.raise_on_assign_to_attr_readonly | BOOL | | Whether assigning attr_readonly attributes raises instead of being silently ignored.
active_record.run_commit_callbacks_on_first_saved_instances_in_transaction | BOOL | | Whether transaction callbacks run on the first saving instance, not the freshest.
active_record.default_column_serializer | RUBY | nil | Serializer for serialize and store columns that do not name one.
active_record.run_after_transaction_callbacks_in_order_defined | BOOL | | Whether after_commit callbacks run in the order they are defined.
active_record.query_log_tags_enabled | BOOL | | Whether adapter-level SQL query comments are added; disables prepared statements.
active_record.query_log_tags | RUBY | [:application, :controller, :action, :job] | Key/value tags inserted as SQL comments.
active_record.query_log_tags_format | CHOICES | :sqlcommenter, :legacy | Formatter used for query log tags.
active_record.cache_query_log_tags | BOOL | | Whether query log tags are cached for the lifetime of a request or job.
active_record.query_log_tags_prepend_comment | BOOL | | Whether query log comments go at the start of the query instead of the end.
active_record.schema_cache_ignored_tables | RUBY | ["ar_internal_metadata"] | Tables, as names or regexps, left out of the schema cache.
active_record.verbose_query_logs | BOOL | | Whether source locations of queries are logged below each query.
active_record.sqlite3_adapter_strict_strings_by_default | BOOL | | Whether SQLite runs in strict strings mode, which disables double-quoted literals.
active_record.postgresql_adapter_decode_dates | BOOL | | Whether PostgreSQL date columns are decoded into Date objects.
active_record.async_query_executor | CHOICES | nil, :global_thread_pool, :multi_thread_pool | Pool for async queries; nil runs load_async in the foreground.
active_record.global_executor_concurrency | RUBY | 4 | How many async queries can run at once with the global thread pool.
active_record.yaml_column_permitted_classes | RUBY | [Symbol] | Extra classes permitted when loading YAML columns safely.
active_record.use_yaml_unsafe_load | BOOL | | Whether YAML columns may use unsafe_load.
active_record.raise_int_wider_than_64bit | BOOL | | Whether an integer wider than 64 bits raises in the PostgreSQL adapter.
active_record.generate_secure_token_on | CHOICES | :create, :initialize | When has_secure_token values are generated.
active_record.permanent_connection_checkout | CHOICES | :disallowed, :deprecated, true | Whether ActiveRecord::Base.connection raises, warns, or does neither.
active_record.database_cli | RUBY | { postgresql: "pgcli", mysql: %w[ mycli mysql ] } | Command-line tool per database used by bin/rails dbconsole.
active_record.use_legacy_signed_id_verifier | CHOICES | :generate_and_verify, :verify, false | Whether signed IDs use legacy verifier options or the unified message verifiers.
active_record.attributes_for_inspect | RUBY | [:id] | The attributes inspect shows.
active_record.encryption.support_unencrypted_data | BOOL | | Whether unencrypted data can be read; false makes it raise errors.
active_record.encryption.extend_queries | BOOL | | Whether queries on deterministic attributes also match older encrypted values.
active_record.encryption.encrypt_fixtures | BOOL | | Whether encryptable attributes in fixtures are encrypted when loaded.
active_record.encryption.store_key_references | BOOL | | Whether encrypted messages store a key reference for faster decryption.
active_record.encryption.add_to_filter_parameters | BOOL | | Whether encrypted attribute names are added to filter_parameters.
active_record.encryption.excluded_from_filter_parameters | RUBY | [] | Parameters left unfiltered even when encrypted attribute names are filtered.
active_record.encryption.validate_column_size | BOOL | | Whether a column size validation guards against huge, compressible payloads.
active_record.encryption.primary_key | RUBY | ENV["AR_ENCRYPTION_PRIMARY_KEY"] | Keys used to derive root encryption keys; credentials are the preferred source.
active_record.encryption.deterministic_key | RUBY | ENV["AR_ENCRYPTION_DETERMINISTIC_KEY"] | Key or keys for deterministic encryption; credentials are the preferred source.
active_record.encryption.key_derivation_salt | RUBY | ENV["AR_ENCRYPTION_KEY_DERIVATION_SALT"] | Salt used when deriving keys; credentials are the preferred source.
active_record.encryption.forced_encoding_for_deterministic_encryption | RUBY | Encoding::UTF_8 | Encoding forced on deterministically encrypted attributes; nil disables it.
active_record.encryption.hash_digest_class | RUBY | OpenSSL::Digest::SHA256 | Digest algorithm used by Active Record Encryption.
active_record.encryption.support_sha1_for_non_deterministic_encryption | BOOL | | Whether data encrypted with a SHA-1 digest can still be decrypted.
active_record.encryption.compressor | RUBY | Zlib | Compressor for encrypted payloads; any class with deflate and inflate works.
active_record.protocol_adapters | RUBY | { mysql: "trilogy" } | Maps URL protocols to database adapters, such as mysql to trilogy.
active_record.deprecated_associations_options | RUBY | { mode: :notify, backtrace: true } | Mode and backtrace settings for accessing deprecated associations.
active_record.raise_on_missing_required_finder_order_columns | BOOL | | Whether order-dependent finders like first raise when no order column exists.
action_controller.asset_host | RUBY | "cdn.example.com" | Asset host, needed only if it differs from the Action Mailer setting.
action_controller.perform_caching | BOOL | | Whether Action Controller caching features run; off in development, on in production.
action_controller.default_static_extension | RUBY | ".html" | Extension used for cached pages.
action_controller.include_all_helpers | BOOL | | Whether all view helpers are available everywhere, not just in their own controller.
action_controller.logger | RUBY | Logger.new(STDOUT) | Logger for Action Controller messages; nil disables logging.
action_controller.request_forgery_protection_token | RUBY | :authenticity_token | Parameter name used for the CSRF token.
action_controller.allow_forgery_protection | BOOL | | Whether CSRF protection is enabled; off in test by default.
action_controller.forgery_protection_origin_check | BOOL | | Whether the Origin header is checked against the site as extra CSRF defense.
action_controller.per_form_csrf_tokens | BOOL | | Whether CSRF tokens are valid only for the method and action they were made for.
action_controller.default_protect_from_forgery | BOOL | | Whether forgery protection is added to ActionController::Base by default.
action_controller.relative_url_root | RUBY | "/app1" | Subdirectory prefix; defaults to the app-wide relative_url_root.
action_controller.permit_all_parameters | BOOL | | Whether all parameters are permitted for mass assignment by default.
action_controller.action_on_unpermitted_parameters | CHOICES | false, :log, :raise | What happens to parameters that were not explicitly permitted.
action_controller.always_permitted_parameters | RUBY | ["controller", "action"] | Parameter names that are always permitted.
action_controller.enable_fragment_cache_logging | BOOL | | Whether fragment cache reads and writes are logged in verbose form.
action_controller.raise_on_missing_callback_actions | BOOL | | Whether a callback naming a missing action raises an error.
action_controller.raise_on_open_redirects | BOOL | | Whether redirects to external hosts raise; deprecated for action_on_open_redirect.
action_controller.action_on_open_redirect | CHOICES | :log, :notify, :raise | How redirects to external hosts are handled.
action_controller.action_on_path_relative_redirect | CHOICES | :log, :notify, :raise | How path-relative redirects that may be unsafe are handled.
action_controller.log_query_tags_around_actions | BOOL | | Whether controller context for query tags is updated automatically around actions.
action_controller.wrap_parameters_by_default | BOOL | | Enables JSON parameter wrapping, replacing the old wrap_parameters initializer.
action_controller.allowed_redirect_hosts | RUBY | ["example.com"] | Hosts that redirect_to may send users to without raising an error.
action_controller.escape_json_responses | BOOL | | Whether JSON responses escape HTML and characters invalid in JavaScript.
action_dispatch.cookies_serializer | CHOICES | :marshal, :json, :json_allow_marshal, :message_pack, :message_pack_allow_marshal, :hybrid | Serializer used for cookie values.
action_dispatch.debug_exception_log_level | RUBY | :error | Log level for uncaught exceptions logged by the DebugExceptions middleware.
action_dispatch.default_headers | RUBY | { "X-Frame-Options" => "SAMEORIGIN" } | HTTP headers set by default on every response.
action_dispatch.default_charset | RUBY | nil | Default character set for all renders.
action_dispatch.tld_length | RUBY | 1 | Top-level domain length used when parsing host names.
action_dispatch.domain_extractor | RUBY | CustomDomainExtractor | Object that splits host names into domain and subdomain parts.
action_dispatch.ignore_accept_header | BOOL | | Whether the Accept header is ignored when determining the request format.
action_dispatch.x_sendfile_header | RUBY | "X-Sendfile" | Server-specific header for accelerated file sending, such as on Apache.
action_dispatch.http_auth_salt | RUBY | "http authentication" | Salt used for HTTP authentication.
action_dispatch.signed_cookie_salt | RUBY | "signed cookie" | Salt used for signed cookies.
action_dispatch.encrypted_cookie_salt | RUBY | "encrypted cookie" | Salt used for encrypted cookies.
action_dispatch.encrypted_signed_cookie_salt | RUBY | "signed encrypted cookie" | Salt used for signed encrypted cookies.
action_dispatch.authenticated_encrypted_cookie_salt | RUBY | "authenticated encrypted cookie" | Salt used for authenticated encrypted cookies.
action_dispatch.encrypted_cookie_cipher | RUBY | "aes-256-gcm" | Cipher used for encrypted cookies.
action_dispatch.signed_cookie_digest | RUBY | "SHA1" | Digest used for signed cookies.
action_dispatch.use_authenticated_cookie_encryption | BOOL | | Whether cookies use AES-256-GCM instead of the older AES-256-CBC cipher.
action_dispatch.use_cookies_with_metadata | BOOL | | Whether cookies are written with their purpose metadata embedded.
action_dispatch.perform_deep_munge | BOOL | | Whether deep_munge runs on request parameters.
action_dispatch.rescue_responses | RUBY | { "MyAuthenticationError" => :unauthorized } | Maps exception class names to HTTP status symbols.
action_dispatch.cookies_same_site_protection | CHOICES | nil, :lax, :strict | Default SameSite attribute for cookies; nil omits it, and a proc is also accepted.
action_dispatch.ssl_default_redirect_status | RUBY | 308 | HTTP status used when redirecting non-GET requests from HTTP to HTTPS.
action_dispatch.log_rescued_responses | BOOL | | Whether exceptions mapped in rescue_responses are logged.
action_dispatch.show_exceptions | CHOICES | :all, :rescuable, :none | Which exceptions render error pages; :none raises all of them.
action_dispatch.strict_freshness | BOOL | | Whether the ETag takes precedence over Last-Modified when both are present.
action_dispatch.always_write_cookie | BOOL | | Whether cookies are written even when the request is not secure, SSL, or onion.
action_dispatch.verbose_redirect_logs | BOOL | | Whether the source location of redirects is logged below the relevant lines.
action_view.cache_template_loading | BOOL | | Whether templates are cached instead of reloaded on each request.
action_view.field_error_proc | RUBY | ->(html_tag, _instance) { html_tag } | Proc that generates the HTML wrapping fields with Active Model errors.
action_view.default_form_builder | RUBY | "MyFormBuilder" | Form builder used by default; a string loads it after initialization.
action_view.logger | RUBY | Logger.new(STDOUT) | Logger for Action View messages; nil disables logging.
action_view.erb_trim_mode | RUBY | "-" | ERB trimming mode; any other value turns off trimming of tail spaces and newlines.
action_view.frozen_string_literal | BOOL | | Whether templates compile with the frozen string literal magic comment.
action_view.embed_authenticity_token_in_remote_forms | BOOL | | Whether remote forms embed the authenticity token; off by default.
action_view.prefix_partial_path_with_controller_namespace | BOOL | | Whether partials in namespaced controllers are looked up in a matching subdirectory.
action_view.automatically_disable_submit_tag | BOOL | | Whether submit_tag disables itself when clicked.
action_view.debug_missing_translation | BOOL | | Whether missing translation keys are wrapped in a span tag.
action_view.form_with_generates_remote_forms | BOOL | | Whether form_with generates remote forms.
action_view.form_with_generates_ids | BOOL | | Whether form_with generates ids on inputs.
action_view.default_enforce_utf8 | BOOL | | Whether forms include a hidden tag that forces old Internet Explorer to submit UTF-8.
action_view.image_loading | CHOICES | nil, "lazy", "eager" | Default loading attribute for images rendered by image_tag.
action_view.image_decoding | RUBY | nil | Default decoding attribute for images rendered by image_tag.
action_view.annotate_rendered_view_with_filenames | BOOL | | Whether rendered views are annotated with their template file names.
action_view.preload_links_header | BOOL | | Whether asset include tags generate a preload link header.
action_view.button_to_generates_button_tag | BOOL | | Whether button_to always renders a button tag inside the form.
action_view.apply_stylesheet_media_default | BOOL | | Whether stylesheet_link_tag uses screen media when none is given.
action_view.prepend_content_exfiltration_prevention | BOOL | | Whether form_tag and button_to prepend HTML that guards against content capture.
action_view.sanitizer_vendor | CHOICES | Rails::HTML4::Sanitizer, Rails::HTML5::Sanitizer | HTML sanitizer used by Action View; the default parses HTML5 from 7.1 on.
action_view.remove_hidden_field_autocomplete | BOOL | | Whether hidden inputs omit the autocomplete off attribute.
action_view.render_tracker | CHOICES | :regex, :ruby | Strategy for tracking dependencies between templates.
action_mailbox.logger | RUBY | ActiveSupport::Logger.new(STDOUT) | Logger used by Action Mailbox; defaults to Rails.logger.
action_mailbox.incinerate_after | RUBY | 30.days | How long processed inbound emails are kept before they are destroyed.
action_mailbox.queues.incineration | RUBY | nil | Active Job queue for incineration jobs; nil uses the default queue.
action_mailbox.queues.routing | RUBY | nil | Active Job queue for routing jobs; nil uses the default queue.
action_mailbox.storage_service | RUBY | :amazon | Active Storage service used to upload emails; nil uses the default service.
action_mailer.asset_host | RUBY | "cdn.example.com" | Host for mailer assets, needed only if it differs from the controller setting.
action_mailer.logger | RUBY | Logger.new(STDOUT) | Logger for Action Mailer messages; nil disables logging.
action_mailer.smtp_settings | RUBY | { address: "smtp.example.com", port: 587, enable_starttls: true } | Options for the SMTP delivery method, such as address, port, and credentials.
action_mailer.smtp_timeout | RUBY | 5 | Default open and read timeouts in seconds for SMTP requests.
action_mailer.sendmail_settings | RUBY | { location: "/usr/sbin/sendmail", arguments: %w[ -i ] } | Options for the sendmail delivery method.
action_mailer.file_settings | RUBY | { location: "tmp/mails", extension: ".eml" } | Options for the file delivery method, such as where files are saved.
action_mailer.raise_delivery_errors | BOOL | | Whether a failed email delivery raises an error.
action_mailer.delivery_method | CHOICES | :smtp, :sendmail, :file, :test | Delivery method used to send mail.
action_mailer.perform_deliveries | BOOL | | Whether mail is actually delivered; often turned off in tests.
action_mailer.default_options | RUBY | { from: "noreply@example.com" } | Default options such as from or reply_to applied to every mailer.
action_mailer.default_url_options | RUBY | { host: "example.com" } | The host and port of the links in emails.
action_mailer.observers | RUBY | ["MailObserver"] | Observers notified when mail is delivered.
action_mailer.interceptors | RUBY | ["MailInterceptor"] | Interceptors called before mail is sent.
action_mailer.preview_interceptors | RUBY | ["MyPreviewMailInterceptor"] | Interceptors called before mail is previewed.
action_mailer.show_previews | BOOL | | Whether mailer previews are shown; true by default in development.
action_mailer.perform_caching | BOOL | | Whether mailer templates perform fragment caching.
action_mailer.deliver_later_queue_name | RUBY | nil | Active Job queue for the default delivery job; nil uses the default queue.
action_mailer.delivery_job | RUBY | "ActionMailer::MailDeliveryJob" | The job class used to deliver mail.
active_support.bare | BOOL | | Whether loading active_support/all at boot is skipped.
active_support.test_order | CHOICES | :random, :sorted | Order in which test cases run.
active_support.escape_html_entities_in_json | BOOL | | Whether HTML entities are escaped during JSON serialization.
active_support.use_standard_json_time_format | BOOL | | Whether dates serialize to ISO 8601 format.
active_support.time_precision | RUBY | 3 | Precision of JSON encoded time values.
active_support.hash_digest_class | RUBY | OpenSSL::Digest::SHA256 | Digest class for non-sensitive digests, such as the ETag header.
active_support.key_generator_hash_digest_class | RUBY | OpenSSL::Digest::SHA256 | Digest class for deriving secrets from the secret base, such as for cookies.
active_support.use_authenticated_message_encryption | BOOL | | Whether AES-256-GCM replaces AES-256-CBC as the default message cipher.
active_support.message_serializer | CHOICES | :marshal, :json, :json_allow_marshal, :message_pack, :message_pack_allow_marshal | Default serializer for message encryptors and verifiers.
active_support.use_message_serializer_for_metadata | BOOL | | Whether message data and metadata are serialized together for speed.
active_support.cache_format_version | CHOICES | 7.0, 7.1 | Serialization format used for cache entries.
active_support.deprecation | CHOICES | :log, :stderr, :raise, :notify, :silence | How deprecation warnings behave.
active_support.disallowed_deprecation | CHOICES | :raise, :log, :stderr, :notify, :silence | How disallowed deprecation warnings behave, mainly in development and test.
active_support.disallowed_deprecation_warnings | RUBY | ["Old API is deprecated"] | Deprecation warnings the app treats as disallowed, so they can fail hard.
active_support.report_deprecations | BOOL | | When false, disables all deprecation warnings from the application's deprecators.
active_support.isolation_level | CHOICES | :thread, :fiber | Locality of most Rails internal state; use :fiber with fiber-based servers.
active_support.executor_around_test_case | BOOL | | Whether test cases are wrapped in the executor so they behave like requests.
active_support.raise_on_invalid_cache_expiration_time | BOOL | | Whether an invalid expires_in or expires_at on cache calls raises an error.
active_support.event_reporter_context_store | RUBY | nil | Custom context store class for the Event Reporter; nil uses the default store.
active_support.escape_js_separators_in_json | BOOL | | Whether U+2028 and U+2029 are escaped in generated JSON.
active_job.queue_adapter | CHOICES | :async, :inline, :solid_queue, :sidekiq, :test | Backend adapter for queuing jobs.
active_job.default_queue_name | RUBY | "default" | Name of the default queue.
active_job.queue_name_prefix | RUBY | Rails.env | Prefix added to all queue names; blank and unused by default.
active_job.queue_name_delimiter | RUBY | "_" | Separator placed between the prefix and the queue name.
active_job.logger | RUBY | Logger.new(STDOUT) | Logger for Active Job messages; nil disables logging.
active_job.custom_serializers | RUBY | [] | Extra serializers for custom job argument types.
active_job.log_arguments | BOOL | | Whether job arguments are logged.
active_job.verbose_enqueue_logs | BOOL | | Whether enqueue log lines include source locations; on in development only.
active_job.retry_jitter | RUBY | 0.15 | Random variation applied to the delay before retrying failed jobs.
active_job.log_query_tags_around_perform | BOOL | | Whether job context for query tags is updated automatically around perform.
action_cable.url | RUBY | "wss://cable.example.com/cable" | URL of a separately hosted Action Cable server.
action_cable.mount_path | RUBY | "/cable" | Path where Action Cable is mounted; nil skips mounting it.
action_cable.precompile_assets | BOOL | | Whether Action Cable assets are added to precompilation; needs Sprockets.
action_cable.allow_same_origin_as_host | BOOL | | Whether an origin matching the cable server itself is permitted.
action_cable.allowed_request_origins | RUBY | [/https?:\/\/localhost:\d+/] | Request origins the cable server accepts.
action_cable.disable_request_forgery_protection | BOOL | | Accepts Action Cable connections from any origin.
active_storage.service | RUBY | :local | The service in config/storage.yml files are stored with.
active_storage.variant_processor | CHOICES | :mini_magick, :vips, :disabled | Library used for variant transformations and blob analysis.
active_storage.analyzers | RUBY | [] | Analyzer classes for blobs; an empty array disables analysis.
active_storage.previewers | RUBY | [ActiveStorage::Previewer::VideoPreviewer] | Classes that generate preview images for blobs.
active_storage.paths | RUBY | { ffprobe: "/usr/local/bin/ffprobe" } | Locations of the ffprobe, mutool, and ffmpeg executables.
active_storage.variable_content_types | RUBY | %w(image/png image/gif image/jpeg) | Content types the variant processor can transform.
active_storage.web_image_content_types | RUBY | %w(image/png image/jpeg image/gif image/webp) | Image types that can be variants without conversion to PNG.
active_storage.content_types_to_serve_as_binary | RUBY | %w(text/html image/svg+xml) | Content types always served as an attachment rather than inline.
active_storage.content_types_allowed_inline | RUBY | %w(image/webp image/png application/pdf) | Content types allowed to be served inline.
active_storage.queues.analysis | RUBY | nil | Active Job queue for analysis jobs; nil uses the default queue.
active_storage.queues.mirror | RUBY | nil | Active Job queue for direct upload mirroring jobs; nil uses the default queue.
active_storage.queues.preview_image | RUBY | nil | Active Job queue for image preview jobs; nil uses the default queue.
active_storage.queues.purge | RUBY | nil | Active Job queue for purge jobs; nil uses the default queue.
active_storage.queues.transform | RUBY | nil | Active Job queue for variant preprocessing; nil uses the default queue.
active_storage.logger | RUBY | ActiveSupport::Logger.new(STDOUT) | Logger used by Active Storage.
active_storage.service_urls_expire_in | RUBY | 5.minutes | Default expiry of generated service URLs for blobs, previews, and variants.
active_storage.urls_expire_in | RUBY | nil | Default expiry of URLs the application generates for Active Storage.
active_storage.touch_attachment_records | BOOL | | Whether updating an attachment touches the record that owns it.
active_storage.routes_prefix | RUBY | "/rails/active_storage" | Route prefix for Active Storage routes.
active_storage.track_variants | BOOL | | Whether variants are recorded in the database.
active_storage.draw_routes | BOOL | | Whether Active Storage routes are generated.
active_storage.resolve_model_to_route | CHOICES | :rails_storage_redirect, :rails_storage_proxy | How files are delivered: a redirect to their URL, or a proxied download.
active_storage.video_preview_arguments | RUBY | "-y -vframes 1 -f image2" | ffmpeg arguments used when generating video preview images.
active_storage.ffmpeg_allowed_formats | RUBY | %w[ mov matroska avi mpeg ] | Formats ffmpeg may demux for previews and analysis; nil allows any it supports.
active_storage.multiple_file_field_include_hidden | BOOL | | Whether file fields render a hidden field so an empty collection can be submitted.
active_storage.precompile_assets | BOOL | | Whether Active Storage assets are added to precompilation; needs Sprockets.
active_storage.streaming_max_ranges | RUBY | 1 | Maximum number of byte ranges one range request may contain.
action_text.attachment_tag_name | RUBY | "action-text-attachment" | HTML tag used to wrap attachments.
action_text.sanitizer_vendor | CHOICES | Rails::HTML4::Sanitizer, Rails::HTML5::Sanitizer | HTML sanitizer used by Action Text; the default parses HTML5 from 7.1 on.
"##;

static KNOWN_SETTINGS: LazyLock<Vec<KnownSetting>> = LazyLock::new(|| {
    KNOWN_SETTINGS_TABLE
        .lines()
        .filter_map(parse_known_setting)
        .collect()
});

/// A line of `KNOWN_SETTINGS_TABLE`.
fn parse_known_setting(line: &'static str) -> Option<KnownSetting> {
    let mut columns = line.split('|').map(str::trim);
    let path = columns.next().filter(|path| !path.is_empty())?;
    let kind = columns.next()?;
    let values = columns.next()?;
    let description = columns.next()?;
    if columns.next().is_some() {
        return None;
    }
    let value = match kind {
        "BOOL" => KnownValue::Boolean,
        "CHOICES" => KnownValue::Choices(values.split(',').map(str::trim).collect()),
        "RUBY" => KnownValue::Ruby(values),
        _ => return None,
    };
    Some(KnownSetting {
        path,
        value,
        description,
    })
}

/// The field the Edit dialog gives a setting's value.
#[derive(Clone, Copy)]
enum ValueField {
    /// It has no value to edit there.
    None,
    Switch,
    Choice(&'static [&'static str]),
    Text,
}

/// The names of `KNOWN_SETTINGS`, which the setting field suggests.
static KNOWN_SETTING_PATHS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| KNOWN_SETTINGS.iter().map(|setting| setting.path).collect());

/// The Add Setting dialog's fields: the setting, with Rails' own suggested,
/// then the value field that fits the one named, then its description.
fn add_setting_fields() -> Vec<OptionField> {
    let mut fields = vec![
        OptionField::text(
            "name",
            "Setting",
            "Its name after config., one of Rails' own or one of yours.",
            "time_zone",
        )
        .suggest(Source::Fixed(&KNOWN_SETTING_PATHS), false),
    ];
    // A value field for each setting Rails knows, keyed by its name, shows
    // only while that setting is named.
    for known in KNOWN_SETTINGS.iter() {
        let path = known.path;
        let field = match &known.value {
            KnownValue::Boolean => OptionField::switch(path, "Value", known.description, false),
            KnownValue::Choices(choices) => OptionField::choice(
                path,
                "Value",
                known.description,
                choices.iter().map(|choice| choice.to_string()).collect(),
            ),
            KnownValue::Ruby(example) => {
                OptionField::text(path, "Value", known.description, *example)
            }
        };
        fields.push(field.shown_if("name", move |name| {
            known_setting(name).is_some_and(|named| named.path == path)
        }));
    }
    fields.push(
        OptionField::text(
            "value",
            "Value",
            "Ruby, as it goes in the file, such as true, :local or \"example.com\".",
            "\"example.com\"",
        )
        .shown_if("name", |name| known_setting(name).is_none()),
    );
    fields.push(
        OptionField::text(
            "description",
            "Description",
            "What it's for. It's written as a comment above the setting.",
            "",
        )
        .text_from("name", |name| {
            known_setting(name)
                .map(|known| known.description.to_string())
                .unwrap_or_default()
        }),
    );
    fields
}

fn known_setting(path: &str) -> Option<&'static KnownSetting> {
    let path = path.trim();
    let path = path.strip_prefix("config.").unwrap_or(path);
    KNOWN_SETTINGS.iter().find(|setting| setting.path == path)
}

/// The kind of value `path` takes, if Rails knows it.
fn known_value(path: &str) -> Option<&'static KnownValue> {
    known_setting(path).map(|setting| &setting.value)
}

// The file

/// How a setting gives its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    /// `config.name = value`
    Assign,
    /// `config.name << value`
    Append,
    /// `config.name(value)`, or `config.name value`, or `config.name`.
    Call { parentheses: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfigSetting {
    /// Its name after `config.`, such as `action_mailer.perform_caching`.
    pub(crate) path: String,
    operator: Operator,
    /// Its value as written, or its first line for one over several lines.
    pub(crate) value: String,
    value_range: Range<usize>,
    /// Where its name ends.
    path_end: usize,
    /// Where its code starts, after the indentation.
    code_start: usize,
    /// Whether it is inside a condition, such as an `if`, of the block.
    pub(crate) conditional: bool,
    /// Whether its value goes on over lines of its own.
    pub(crate) multiline: bool,
    /// The comment above it, its lines joined.
    pub(crate) description: Option<String>,
    /// Where the comment above it starts.
    description_start: Option<usize>,
    /// The start of its first line.
    line_start: usize,
    /// The end of its last line, newline included.
    line_end: usize,
    indent: String,
    /// Where the `# ` of each of its lines is, for a setting commented out,
    /// which Rails' generated files have for settings worth knowing about.
    comment_markers: Vec<Range<usize>>,
}

impl ConfigSetting {
    pub(crate) fn is_commented(&self) -> bool {
        !self.comment_markers.is_empty()
    }

    /// The edits that uncomment it, in file order.
    fn enable_edits(&self) -> Vec<(Range<usize>, String)> {
        self.comment_markers
            .iter()
            .map(|marker| (marker.clone(), String::new()))
            .collect()
    }

    /// The framework it configures, such as `action_mailer`, or empty for
    /// the application itself.
    fn group(&self) -> &str {
        match self.path.split_once('.') {
            Some((group, _)) => group,
            None => "",
        }
    }

    /// Its name within its group.
    fn short_name(&self) -> &str {
        match self.path.split_once('.') {
            Some((_, name)) => name,
            None => &self.path,
        }
    }

    /// Whether it takes a value: all but a call without arguments, such as
    /// `config.generators.apply_rubocop_autocorrect_after_generate!`.
    fn takes_value(&self) -> bool {
        !(self.operator == Operator::Call { parentheses: false } && self.value.is_empty())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConfigFile {
    pub(crate) settings: Vec<ConfigSetting>,
    /// The start of the line of the block's `end`, where settings are added.
    block_end: usize,
    /// The indentation of the block's settings.
    body_indent: String,
    /// What its settings start with: `config.` in a block, and
    /// `Rails.application.config.` in an initializer that has none.
    prefix: &'static str,
}

const BLOCK_PREFIX: &str = "config.";
const TOP_LEVEL_PREFIX: &str = "Rails.application.config.";

/// The settings of the `Rails.application.configure do` block, or of the
/// `class Application < Rails::Application` body, in `text`. Without either,
/// those an initializer such as `assets.rb` sets with
/// `Rails.application.config.…` at its top level, or `None` without any.
pub(crate) fn parse_config(text: &str) -> Option<ConfigFile> {
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        lines.push((offset, line));
        offset += line.len();
    }
    let indent_of = |line: &str| line.len() - line.trim_start().len();
    let opener = lines.iter().position(|(_, line)| {
        let code = strip_comment(line);
        code.contains(".configure do") || code.contains("< Rails::Application")
    });
    // The lines its settings are between, the indentation of those outside
    // any condition, and what they start with.
    let (first, end, body_indent, prefix) = match opener {
        Some(opener) => {
            let opener_indent = indent_of(lines.get(opener)?.1);
            let end = (opener + 1..lines.len()).find(|index| {
                lines.get(*index).is_some_and(|(_, line)| {
                    indent_of(line) == opener_indent && line.trim() == "end"
                })
            })?;
            (opener + 1, end, opener_indent + 2, BLOCK_PREFIX)
        }
        None if text.contains(TOP_LEVEL_PREFIX) => (0, lines.len(), 0, TOP_LEVEL_PREFIX),
        None => return None,
    };
    let block_indent = body_indent;
    let body_indent = " ".repeat(body_indent);
    let mut settings = Vec::new();
    let mut description: Option<(usize, Vec<String>)> = None;
    let mut index = first;
    while index < end {
        let Some(&(line_start, line)) = lines.get(index) else {
            break;
        };
        index += 1;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            description = None;
            continue;
        }
        let indent = indent_of(line);
        let mut code_start = line_start + indent;
        let mut code = trimmed;
        let mut comment_markers = Vec::new();
        if let Some(after_hash) = trimmed.strip_prefix('#') {
            let commented_code = after_hash.strip_prefix(' ').unwrap_or(after_hash);
            if !commented_code.starts_with(prefix) {
                description
                    .get_or_insert_with(|| (line_start, Vec::new()))
                    .1
                    .push(after_hash.trim().to_string());
                continue;
            }
            let marker_length = trimmed.len() - commented_code.len();
            comment_markers.push(code_start..code_start + marker_length);
            code_start += marker_length;
            code = commented_code;
        }
        if !code.starts_with(prefix) {
            description = None;
            continue;
        }
        let mut line_end = line_start + line.len();
        // A value goes on over the lines after one that opens a bracket or
        // a block, or ends in a comma or a backslash. Those of a setting
        // commented out are commented out too.
        let commented = !comment_markers.is_empty();
        let mut open = open_brackets(strip_comment(code));
        let mut continues = continues_line(strip_comment(code));
        let mut multiline = false;
        while (open > 0 || continues)
            && index < end
            && let Some(&(next_start, next_line)) = lines.get(index)
        {
            let mut next_code = next_line.trim();
            if commented {
                let Some(after_hash) = next_code.strip_prefix('#') else {
                    break;
                };
                let uncommented = after_hash.strip_prefix(' ').unwrap_or(after_hash);
                let marker_start = next_start + indent_of(next_line);
                comment_markers
                    .push(marker_start..marker_start + next_code.len() - uncommented.len());
                next_code = uncommented;
            }
            open += open_brackets(strip_comment(next_code));
            continues = continues_line(strip_comment(next_code));
            line_end = next_start + next_line.len();
            multiline = true;
            index += 1;
        }
        let Some((path, operator, value, value_range, path_end)) =
            parse_statement(code, code_start, prefix)
        else {
            description = None;
            continue;
        };
        let (description, description_start) = match description.take() {
            Some((start, lines)) => {
                let joined = lines
                    .iter()
                    .filter(|line| !line.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
                ((!joined.is_empty()).then_some(joined), Some(start))
            }
            None => (None, None),
        };
        settings.push(ConfigSetting {
            path,
            operator,
            value,
            value_range,
            path_end,
            code_start,
            conditional: indent > block_indent,
            multiline,
            description,
            description_start,
            line_start,
            line_end,
            indent: line.get(..indent).unwrap_or_default().to_string(),
            comment_markers,
        });
    }
    Some(ConfigFile {
        settings,
        block_end: lines.get(end).map_or(text.len(), |(start, _)| *start),
        body_indent,
        prefix,
    })
}

/// The name, operator and value of the statement `code`, which starts at
/// `offset` in the file and with `prefix`, with where its value is and where
/// its name ends.
fn parse_statement(
    code: &str,
    offset: usize,
    prefix: &str,
) -> Option<(String, Operator, String, Range<usize>, usize)> {
    let statement = strip_comment(code).trim_end();
    let rest = statement.strip_prefix(prefix)?;
    let path_length = rest
        .find(|character: char| {
            !(character.is_alphanumeric() || matches!(character, '_' | '.' | '!' | '?'))
        })
        .unwrap_or(rest.len());
    let path = rest.get(..path_length)?;
    if path.is_empty() || path.starts_with('.') || path.ends_with('.') {
        return None;
    }
    let path_end = offset + prefix.len() + path_length;
    let after = rest.get(path_length..)?;
    let trimmed = after.trim_start();
    let gap = after.len() - trimmed.len();
    let value_at = |skip: usize| {
        let value = trimmed.get(skip..).unwrap_or_default();
        let value_trimmed = value.trim_start();
        let start = path_end + gap + skip + (value.len() - value_trimmed.len());
        (
            value_trimmed.to_string(),
            start..start + value_trimmed.len(),
        )
    };
    let (operator, value, value_range) = if after.starts_with('(') {
        let inner = after.strip_prefix('(').unwrap_or_default();
        let inner = inner.strip_suffix(')').unwrap_or(inner);
        let start = path_end + 1;
        (
            Operator::Call { parentheses: true },
            inner.to_string(),
            start..start + inner.len(),
        )
    } else if trimmed.starts_with("<<") {
        let (value, range) = value_at(2);
        (Operator::Append, value, range)
    } else if trimmed.starts_with('=') && !trimmed.starts_with("==") && !trimmed.starts_with("=~") {
        let (value, range) = value_at(1);
        (Operator::Assign, value, range)
    } else if trimmed.is_empty() {
        (
            Operator::Call { parentheses: false },
            String::new(),
            path_end..path_end,
        )
    } else if gap > 0 {
        let (value, range) = value_at(0);
        (Operator::Call { parentheses: false }, value, range)
    } else {
        return None;
    };
    Some((path.to_string(), operator, value, value_range, path_end))
}

/// `code` without a `# comment` after it, minding strings.
pub(crate) fn strip_comment(code: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    let mut previous = ' ';
    for (index, character) in code.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '#' && previous.is_whitespace() => {
                return code.get(..index).unwrap_or(code);
            }
            None => {}
        }
        previous = character;
    }
    code
}

/// How many more brackets and blocks `code` opens than it closes.
pub(crate) fn open_brackets(code: &str) -> isize {
    let mut open = 0;
    let mut quote = None;
    let mut escaped = false;
    for character in code.chars() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(close) if character == close => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '(' | '[' | '{' => open += 1,
                ')' | ']' | '}' => open -= 1,
                _ => {}
            },
        }
    }
    let words = code.split_whitespace().collect::<Vec<_>>();
    let opens_block = words.last() == Some(&"do")
        || words
            .iter()
            .rposition(|word| *word == "do")
            .is_some_and(|position| {
                words
                    .get(position + 1)
                    .is_some_and(|word| word.starts_with('|'))
                    && code.trim_end().ends_with('|')
            });
    if opens_block {
        open += 1;
    }
    if words.first() == Some(&"end") {
        open -= 1;
    }
    open
}

/// Whether the statement goes on on the next line after `code`.
pub(crate) fn continues_line(code: &str) -> bool {
    let code = code.trim_end();
    code.ends_with(',') || code.ends_with('\\')
}

/// `description` as a comment line, newline included, or nothing for none.
fn comment_line(description: &str, indent: &str) -> String {
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if description.is_empty() {
        String::new()
    } else {
        format!("{indent}# {description}\n")
    }
}

// Edits

/// The edits that give `setting` `value`, when given, and describe it by
/// `description`. Only what changes is touched, so a description over
/// several lines stays as written while it's the same. The edits are in file
/// order and don't touch one another.
fn setting_edits(
    setting: &ConfigSetting,
    value: Option<&str>,
    description: &str,
) -> Vec<(Range<usize>, String)> {
    let mut edits = Vec::new();
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if description != setting.description.clone().unwrap_or_default() {
        let start = setting.description_start.unwrap_or(setting.line_start);
        edits.push((
            start..setting.line_start,
            comment_line(&description, &setting.indent),
        ));
    }
    if let Some(value) = value.map(str::trim)
        && value != setting.value
        && !setting.multiline
    {
        match setting.operator {
            Operator::Call { parentheses: false } => {
                let arguments = if value.is_empty() {
                    String::new()
                } else {
                    format!(" {value}")
                };
                edits.push((setting.path_end..setting.value_range.end, arguments));
            }
            _ => edits.push((setting.value_range.clone(), value.to_string())),
        }
    }
    in_file_order(edits)
}

/// `edits` sorted, with those that touch joined, as a buffer takes them.
fn in_file_order(mut edits: Vec<(Range<usize>, String)>) -> Vec<(Range<usize>, String)> {
    edits.sort_by_key(|(range, _)| range.start);
    let mut joined: Vec<(Range<usize>, String)> = Vec::new();
    for (range, new_text) in edits {
        match joined.last_mut() {
            Some((last, last_text)) if last.end >= range.start => {
                last.end = last.end.max(range.end);
                last_text.push_str(&new_text);
            }
            _ => joined.push((range, new_text)),
        }
    }
    joined
}

/// The lines of `setting` and the comment above it, which a deletion takes
/// out, with a blank line after them when one is before them too.
fn deletion_range(text: &str, setting: &ConfigSetting) -> Range<usize> {
    let start = setting.description_start.unwrap_or(setting.line_start);
    let mut end = setting.line_end;
    let blank_before = text
        .get(..start)
        .is_some_and(|before| before.ends_with("\n\n"));
    if blank_before && let Some(rest) = text.get(end..) {
        let next_line_end = rest.find('\n').map_or(rest.len(), |index| index + 1);
        if rest
            .get(..next_line_end)
            .is_some_and(|line| line.trim().is_empty())
        {
            end += next_line_end;
        }
    }
    start..end
}

/// The edit that adds `config.{path} = {value}`, described by
/// `description`, at the end of the configuration block.
fn addition_edit(
    text: &str,
    config: &ConfigFile,
    path: &str,
    value: &str,
    description: &str,
) -> (Range<usize>, String) {
    let indent = &config.body_indent;
    let mut code = String::new();
    let before = text.get(..config.block_end).unwrap_or_default();
    if !before.ends_with("\n\n") && !before.trim_end().ends_with("do") {
        code.push('\n');
    }
    code.push_str(&comment_line(description, indent));
    code.push_str(&format!(
        "{indent}{}{path} = {}\n",
        config.prefix,
        value.trim()
    ));
    (config.block_end..config.block_end, code)
}

/// The edits that set `config.{path} = {value}`: in place of the line that
/// has it commented out, when there is one outside a condition, and at the
/// end of the configuration block otherwise. A commented line keeps its
/// comment when `description` is empty.
fn addition_edits(
    text: &str,
    config: &ConfigFile,
    path: &str,
    value: &str,
    description: &str,
) -> Vec<(Range<usize>, String)> {
    let commented = config.settings.iter().find(|setting| {
        setting.path == path && setting.is_commented() && !setting.conditional && !setting.multiline
    });
    match commented {
        Some(setting) => {
            let description = if description.trim().is_empty() {
                setting.description.clone().unwrap_or_default()
            } else {
                description.to_string()
            };
            let mut edits = setting.enable_edits();
            if setting.operator == Operator::Assign {
                edits.extend(setting_edits(setting, Some(value), &description));
            } else {
                // Its statement is written as the dialog wrote it.
                edits.extend(setting_edits(setting, None, &description));
                edits.push((
                    setting.code_start..setting.line_end,
                    format!("{}{path} = {}\n", config.prefix, value.trim()),
                ));
            }
            in_file_order(edits)
        }
        None => vec![addition_edit(text, config, path, value, description)],
    }
}

/// The code of a setting, as its dialog previews it: the comment that
/// describes it, then its statement, written as `operator` writes it.
fn setting_code(path: &str, operator: Operator, value: &str, description: &str) -> String {
    let value = value.trim();
    let statement = match operator {
        Operator::Assign => format!("config.{path} = {value}"),
        Operator::Append => format!("config.{path} << {value}"),
        Operator::Call { parentheses: true } => format!("config.{path}({value})"),
        Operator::Call { parentheses: false } if value.is_empty() => format!("config.{path}"),
        Operator::Call { parentheses: false } => format!("config.{path} {value}"),
    };
    format!("{}{statement}", comment_line(description, ""))
}

/// The name, value and description of the setting `code` holds, as
/// `setting_code` writes it.
fn parse_setting_code(code: &str) -> Option<(String, String, String)> {
    let mut description = Vec::new();
    for line in code.lines() {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix('#') {
            description.push(comment.trim());
        } else if line.starts_with(BLOCK_PREFIX) {
            let (path, _, value, _, _) = parse_statement(line, 0, BLOCK_PREFIX)?;
            return Some((path, value, description.join(" ")));
        }
    }
    None
}

/// Whether `path` names a setting: words joined by dots.
fn is_setting_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('.').all(|word| {
            word.chars()
                .next()
                .is_some_and(|first| first.is_ascii_lowercase() || first == '_')
                && word
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
}

/// The heading of the group `group`, such as Action Mailer.
fn group_title(group: &str) -> String {
    match group {
        "" => GENERAL.to_string(),
        "i18n" => "I18n".to_string(),
        _ => group
            .split('_')
            .map(|word| {
                let mut characters = word.chars();
                characters
                    .next()
                    .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

// Opening the editor

pub(crate) struct ConfigVisualEditor;

impl VisualEditorProvider for ConfigVisualEditor {
    fn handles(&self, buffer: &Buffer, _cx: &App) -> bool {
        buffer
            .file()
            .is_some_and(|file| is_config_path(file.path().as_unix_str()))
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
        Box::new(cx.new(|cx| ConfigEditor::new(workspace_handle, project, buffer, window, cx)))
    }

    fn code_point(&self, visual: &dyn ItemHandle, cx: &App) -> Option<Point> {
        visual
            .downcast::<ConfigEditor>()?
            .read(cx)
            .selected_point(cx)
    }
}

/// Whether `path` is `config/application.rb`, the assets initializer or a
/// file of `config/environments`.
pub(crate) fn is_config_path(path: &str) -> bool {
    let is = |relative: &str| path == relative || path.ends_with(&format!("/{relative}"));
    let is_application = is("config/application.rb") || is("config/initializers/assets.rb");
    let is_environment = path.ends_with(".rb")
        && path.rsplit_once('/').is_some_and(|(folder, _)| {
            folder == "config/environments" || folder.ends_with("/config/environments")
        });
    is_application || is_environment
}

// The view

pub(crate) struct ConfigEditor {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    buffer: Entity<Buffer>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    /// The file's settings, or `None` when it has no configuration block.
    config: Option<ConfigFile>,
    /// The selected setting, by index in the file's settings.
    selected: Option<usize>,
    /// The setting just added, by name, to select once it's read.
    added: Option<String>,
    search: Entity<InputField>,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl ConfigEditor {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let buffer_subscription =
            cx.subscribe(&buffer, |this, _, event: &BufferEvent, cx| match event {
                BufferEvent::Edited { .. } | BufferEvent::Reloaded => this.reparse(cx),
                BufferEvent::DirtyChanged | BufferEvent::Saved | BufferEvent::FileHandleChanged => {
                    cx.emit(ItemEvent::UpdateTab);
                }
                _ => {}
            });
        let search = cx.new(|cx| InputField::new(window, cx, "Search settings…"));
        let search_subscription = {
            let this = cx.weak_entity();
            let editor = search.read(cx).editor().clone();
            editor.subscribe(
                Box::new(move |event, _, cx| {
                    if event == ErasedEditorEvent::BufferEdited {
                        this.update(cx, |_, cx| cx.notify()).log_err();
                    }
                }),
                window,
                cx,
            )
        };
        let mut this = Self {
            workspace,
            project,
            buffer,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            config: None,
            selected: None,
            added: None,
            search,
            context_menu: None,
            _subscriptions: vec![buffer_subscription, search_subscription],
        };
        this.reparse(cx);
        this
    }

    fn settings(&self) -> &[ConfigSetting] {
        self.config
            .as_ref()
            .map_or(&[], |config| config.settings.as_slice())
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let selected_path = self.selected_setting().map(|setting| setting.path.clone());
        self.config = parse_config(&self.buffer.read(cx).text());
        let wanted = self.added.take().or(selected_path);
        self.selected = wanted.and_then(|path| {
            self.settings()
                .iter()
                .position(|setting| setting.path == path)
        });
        cx.notify();
    }

    /// The settings the search shows, by index, General first and then by
    /// group, each in file order.
    fn shown_settings(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).text(cx).to_lowercase();
        let query = query.trim();
        let settings = self.settings();
        let mut shown = (0..settings.len())
            .filter(|index| {
                settings.get(*index).is_some_and(|setting| {
                    query.is_empty()
                        || setting.path.to_lowercase().contains(query)
                        || setting.value.to_lowercase().contains(query)
                        || setting
                            .description
                            .as_ref()
                            .is_some_and(|description| description.to_lowercase().contains(query))
                })
            })
            .collect::<Vec<_>>();
        shown.sort_by_key(|index| {
            settings
                .get(*index)
                .map(|setting| {
                    let group = setting.group();
                    (!group.is_empty(), group_title(group), *index)
                })
                .unwrap_or_default()
        });
        shown
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.selected = index;
        cx.notify();
    }

    fn select_offset(&mut self, offset: isize, cx: &mut Context<Self>) {
        let shown = self.shown_settings(cx);
        if shown.is_empty() {
            return;
        }
        let current = self
            .selected
            .and_then(|selected| shown.iter().position(|index| *index == selected));
        let next = match current {
            Some(current) => current
                .saturating_add_signed(offset)
                .min(shown.len().saturating_sub(1)),
            None if offset < 0 => shown.len() - 1,
            None => 0,
        };
        self.selected = shown.get(next).copied();
        cx.notify();
    }

    fn selected_setting(&self) -> Option<&ConfigSetting> {
        self.settings().get(self.selected?)
    }

    fn file_name(&self, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .file()
            .and_then(|file| file.path().file_name().map(|name| name.to_string()))
            .unwrap_or_else(|| "config".to_string())
            .into()
    }

    fn unreadable_message(&self, cx: &App) -> String {
        format!(
            "{} holds Ruby the visual editor can't show. Switch to Code to change it.",
            self.file_name(cx)
        )
    }

    fn show_error(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(message, cx))
            .log_err();
    }

    /// A handler that applies the edits `edits` makes of the text with what
    /// its dialog built, unless the file changed while it was open. `edits`
    /// returns the edits and the name of the setting to select after them.
    fn edit_handler(
        &self,
        cx: &mut Context<Self>,
        edits: impl Fn(&str, &ConfigFile, &str) -> Option<(Vec<(Range<usize>, String)>, String)>
        + 'static,
    ) -> InsertHandler {
        let version = self.buffer.read(cx).version();
        let this = cx.weak_entity();
        Rc::new(move |built, _, cx| {
            this.update(cx, |this, cx| {
                if this.buffer.read(cx).version() != version {
                    this.show_error("The file changed while the dialog was open. Try again.", cx);
                    return;
                }
                let text = this.buffer.read(cx).text();
                let Some(config) = parse_config(&text) else {
                    return;
                };
                if let Some((edits, selected)) = edits(&text, &config, &built) {
                    this.added = Some(selected);
                    if !edits.is_empty() {
                        this.buffer
                            .update(cx, |buffer, cx| buffer.edit(edits, None, cx));
                    }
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
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    options_dialog::open_insert_with(
                        workspace,
                        spec,
                        CONFIGURING_GUIDE.to_string(),
                        insert,
                        window,
                        cx,
                    )
                })
                .log_err();
        });
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setting) = self.selected_setting().cloned() else {
            return;
        };
        let editable_value = setting.takes_value() && !setting.multiline;
        let known_description = known_setting(&setting.path).map(|known| known.description);
        let description_text = known_description.unwrap_or("The value it takes.");
        let mut fields = Vec::new();
        // A switch only for a literal true or false, so a value worked out in
        // Ruby, such as ENV["CI"].present?, stays as written.
        let value_field = if !editable_value {
            ValueField::None
        } else if matches!(setting.value.as_str(), "true" | "false") {
            ValueField::Switch
        } else if let Some(KnownValue::Choices(choices)) = known_value(&setting.path) {
            ValueField::Choice(choices.as_slice())
        } else {
            ValueField::Text
        };
        match value_field {
            ValueField::None => {}
            ValueField::Switch => fields.push(OptionField::switch(
                "value",
                "Value",
                description_text,
                setting.value == "true",
            )),
            ValueField::Choice(choices) => {
                let mut choices = choices
                    .iter()
                    .map(|choice| choice.to_string())
                    .collect::<Vec<_>>();
                if !choices.contains(&setting.value) {
                    choices.insert(0, setting.value.clone());
                }
                fields.push(
                    OptionField::choice("value", "Value", description_text, choices)
                        .initial(setting.value.clone()),
                );
            }
            ValueField::Text => fields.push(
                OptionField::text(
                    "value",
                    "Value",
                    match known_description {
                        Some(known) => format!("{known} Ruby, as it goes in the file."),
                        None => {
                            "Ruby, as it goes in the file, such as true, :local or \"example.com\"."
                                .to_string()
                        }
                    },
                    "",
                )
                .initial(setting.value.clone()),
            ),
        }
        fields.push(
            OptionField::text(
                "description",
                "Description",
                "What it's for, written as a comment above the setting. Leave empty for none.",
                "",
            )
            .initial(setting.description.clone().unwrap_or_default()),
        );
        let needs_value =
            setting.operator == Operator::Assign || setting.operator == Operator::Append;
        let mut description = String::from(if setting.multiline {
            "Its value goes on over several lines; change it in the code."
        } else {
            "Ruby values are written as typed."
        });
        if setting.conditional {
            description.push_str(" It is set inside a condition, which stays as it is.");
        }
        if setting.is_commented() {
            description.push_str(" It's commented out; saving enables it.");
        }
        let path = setting.path.clone();
        let operator = setting.operator;
        let current_value = setting.value.clone();
        let spec = OptionsSpec {
            id: "rails-config-setting",
            title: format!("Edit {}", setting.path).into(),
            description: description.into(),
            run_label: "Save",
            fields,
            build: Rc::new(move |values| {
                let value = match value_field {
                    ValueField::None => current_value.clone(),
                    ValueField::Switch => values.switch("value").to_string(),
                    ValueField::Choice(_) => values.choice("value").to_string(),
                    ValueField::Text => values.text("value").to_string(),
                };
                if editable_value && needs_value && value.is_empty() {
                    return Err("Enter the value.");
                }
                Ok(DialogCommand::Insert(setting_code(
                    &path,
                    operator,
                    &value,
                    values.text("description"),
                )))
            }),
        };
        let index = self.selected;
        let path = setting.path.clone();
        let insert = self.edit_handler(cx, move |_, config, built| {
            let setting = config.settings.get(index?)?;
            let (_, value, description) = parse_setting_code(built)?;
            let value = editable_value.then_some(value.as_str());
            let mut edits = setting_edits(setting, value, &description);
            edits.extend(setting.enable_edits());
            Some((in_file_order(edits), path.clone()))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    /// Uncomments the selected setting, when it's commented out.
    fn enable_selected(&mut self, cx: &mut Context<Self>) {
        let Some(setting) = self.selected_setting() else {
            return;
        };
        let edits = setting.enable_edits();
        if edits.is_empty() {
            return;
        }
        self.added = Some(setting.path.clone());
        self.buffer
            .update(cx, |buffer, cx| buffer.edit(edits, None, cx));
    }

    /// Enter: enables the selected setting when it's commented out, and
    /// edits it otherwise.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .selected_setting()
            .is_some_and(ConfigSetting::is_commented)
        {
            self.enable_selected(cx);
        } else {
            self.edit_selected(window, cx);
        }
    }

    fn add_setting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = &self.config else {
            self.show_error(self.unreadable_message(cx), cx);
            return;
        };
        let existing = config
            .settings
            .iter()
            .filter(|setting| !setting.is_commented())
            .map(|setting| setting.path.clone())
            .collect::<Vec<_>>();
        let spec = OptionsSpec {
            id: "rails-config-add-setting",
            title: "Add Setting".into(),
            description: "Adds `config.name = value` at the end of the file's configuration, or enables the line that has it commented out."
                .into(),
            run_label: "Add",
            fields: add_setting_fields(),
            build: Rc::new(move |values| {
                let name = values.text("name").trim();
                let name = name.strip_prefix("config.").unwrap_or(name);
                if name.is_empty() {
                    return Err("Enter the setting.");
                }
                if !is_setting_path(name) {
                    return Err(
                        "Setting takes words joined by dots, such as action_mailer.perform_caching.",
                    );
                }
                if existing.iter().any(|path| path == name) {
                    return Err("The file has that setting already. Edit it instead.");
                }
                let value = match known_setting(name) {
                    Some(known) => match &known.value {
                        KnownValue::Boolean => values.switch(known.path).to_string(),
                        KnownValue::Choices(_) => values.choice(known.path).to_string(),
                        KnownValue::Ruby(_) => values.text(known.path).to_string(),
                    },
                    None => values.text("value").to_string(),
                };
                if value.is_empty() {
                    return Err("Enter the value.");
                }
                Ok(DialogCommand::Insert(setting_code(
                    name,
                    Operator::Assign,
                    &value,
                    values.text("description"),
                )))
            }),
        };
        let insert = self.edit_handler(cx, |text, config, built| {
            let (name, value, description) = parse_setting_code(built)?;
            let edits = addition_edits(text, config, &name, &value, &description);
            Some((edits, name))
        });
        self.open_dialog(spec, insert, window, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(setting) = self.selected_setting() else {
            return;
        };
        let text = self.buffer.read(cx).text();
        let range = deletion_range(&text, setting);
        self.selected = None;
        self.buffer
            .update(cx, |buffer, cx| buffer.edit([(range, "")], None, cx));
    }

    fn selected_point(&self, cx: &App) -> Option<Point> {
        let setting = self.selected_setting()?;
        let snapshot = self.buffer.read(cx).snapshot();
        Some(snapshot.offset_to_point(setting.code_start.min(snapshot.len())))
    }

    fn show_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        visual_editor::show_code_deferred(self.workspace.clone(), cx.entity_id(), window, cx);
    }

    fn deploy_context_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(index), cx);
        let focus_handle = self.focus_handle.clone();
        let commented = self
            .selected_setting()
            .is_some_and(ConfigSetting::is_commented);
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus_handle)
                .when(commented, |menu| {
                    menu.action("Enable", EnableSetting.boxed_clone())
                })
                .action("Edit…", EditSetting.boxed_clone())
                .separator()
                .action("Show in Code", ShowSettingInCode.boxed_clone())
                .separator()
                .action("Delete", DeleteSetting.boxed_clone())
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
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .child(
                Button::new("add-setting", "Add Setting")
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small))
                    .tooltip(Tooltip::text("Adds a setting to the file's configuration."))
                    .on_click(cx.listener(|this, _, window, cx| this.add_setting(window, cx))),
            )
    }

    /// A row of the columns: Setting and Value at fixed widths, and
    /// Description as wide as what's left.
    fn columns(cells: [AnyElement; COLUMN_COUNT]) -> Div {
        h_flex()
            .w_full()
            .children(cells.into_iter().enumerate().map(|(column, cell)| {
                let wrapper = div().min_w_0().overflow_x_hidden().px_2().child(cell);
                match COLUMN_WIDTHS.get(column) {
                    Some(width) => wrapper.w(*width).flex_none(),
                    None => wrapper.flex_1(),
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
        Self::columns([heading("Setting"), heading("Value"), heading("Description")])
            .py_0p5()
            .into_any_element()
    }

    fn render_group(&self, title: String) -> AnyElement {
        h_flex()
            .flex_none()
            .px_2()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(title)
                    .size(LabelSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_setting(
        &self,
        index: usize,
        setting: &ConfigSetting,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let selected = self.selected == Some(index);
        let value = if setting.multiline {
            format!("{} …", setting.value)
        } else {
            setting.value.clone()
        };
        let mut description = setting.description.clone().unwrap_or_default();
        if setting.conditional {
            description = format!("In a condition. {description}");
        }
        let commented = setting.is_commented();
        if commented {
            description = format!("Commented out. {description}");
        }
        Self::columns([
            Label::new(setting.short_name().to_string())
                .size(LabelSize::Small)
                .color(if commented {
                    Color::Muted
                } else {
                    Color::Accent
                })
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
            Label::new(value)
                .size(LabelSize::Small)
                .when(commented, |label| label.color(Color::Muted))
                .buffer_font(cx)
                .truncate()
                .into_any_element(),
            Label::new(description.trim().to_string())
                .size(LabelSize::Small)
                .color(Color::Muted)
                .truncate()
                .into_any_element(),
        ])
        .id(SharedString::from(format!("setting-{index}")))
        .flex_none()
        .py_0p5()
        .when(selected, |row| row.bg(colors.element_selected))
        .when(!selected, |row| {
            row.hover(|style| style.bg(colors.ghost_element_hover))
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.deploy_context_menu(index, event.position, window, cx);
            }),
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            window.focus(&this.focus_handle, cx);
            this.select(Some(index), cx);
            if event.click_count() >= 2 {
                this.edit_selected(window, cx);
            }
        }))
        .into_any_element()
    }
}

impl EventEmitter<ItemEvent> for ConfigEditor {}

impl Focusable for ConfigEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for ConfigEditor {
    type Event = ItemEvent;

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.file_name(cx)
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

impl Render for ConfigEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
        key_context.add("RailsConfigEditor");
        // Keys such as Backspace act on the selected setting only while the
        // search isn't being typed in.
        if !self.search.focus_handle(cx).contains_focused(window, cx) {
            key_context.add("not_editing");
        }
        let shown = self.shown_settings(cx);
        let searching = !self.search.read(cx).is_empty(cx);
        let message: Option<SharedString> = if self.config.is_none() {
            Some(self.unreadable_message(cx).into())
        } else if shown.is_empty() && searching {
            Some("No settings match the search.".into())
        } else if self.settings().is_empty() {
            Some("No settings yet. Use Add Setting to add one.".into())
        } else {
            None
        };
        let mut rows = Vec::new();
        let mut group = None;
        for index in shown {
            let Some(setting) = self.settings().get(index).cloned() else {
                continue;
            };
            let title = group_title(setting.group());
            if group.as_ref() != Some(&title) {
                group = Some(title.clone());
                rows.push(self.render_group(title));
            }
            rows.push(self.render_setting(index, &setting, cx));
        }
        v_flex()
            .size_full()
            // The pane puts its toolbar above the item, so the item has to
            // shrink to fit under it rather than keep its content's height.
            .min_h_0()
            .key_context(key_context)
            .track_focus(&self.focus_handle)
            .bg(colors.editor_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_offset(1, cx)))
            .on_action(
                cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_offset(-1, cx)),
            )
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &ConfirmSetting, window, cx| this.confirm(window, cx)))
            .on_action(
                cx.listener(|this, _: &EditSetting, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &EnableSetting, _, cx| this.enable_selected(cx)))
            .on_action(cx.listener(|this, _: &DeleteSetting, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &ShowSettingInCode, window, cx| {
                    this.show_in_code(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &editor::actions::Undo, _, cx| {
                this.buffer.update(cx, |buffer, cx| {
                    buffer.undo(cx);
                });
            }))
            .on_action(cx.listener(|this, _: &editor::actions::Redo, _, cx| {
                this.buffer.update(cx, |buffer, cx| {
                    buffer.redo(cx);
                });
            }))
            .on_action(
                cx.listener(|this, _: &zed_actions::search::FocusSearch, window, cx| {
                    window.focus(&this.search.focus_handle(cx), cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &editor::actions::Cancel, window, cx| {
                    if this.search.focus_handle(cx).contains_focused(window, cx) {
                        this.search
                            .update(cx, |search, cx| search.set_text("", window, cx));
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    } else {
                        cx.propagate();
                    }
                }),
            )
            .child(self.render_toolbar(cx))
            .when(!self.settings().is_empty(), |this| {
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
                            .id("config-settings")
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

    const DEVELOPMENT: &str = r#"require "active_support/core_ext/integer/time"

Rails.application.configure do
  # Settings specified here will take precedence over those in config/application.rb.

  # Make code changes take effect immediately without server restart.
  config.enable_reloading = true

  # Enable/disable Action Controller caching. By default Action Controller caching is disabled.
  # Run rails dev:cache to toggle Action Controller caching.
  if Rails.root.join("tmp/caching-dev.txt").exist?
    config.action_controller.perform_caching = true
    config.public_file_server.headers = { "cache-control" => "public, max-age=#{2.days.to_i}" }
  else
    config.action_controller.perform_caching = false
  end

  # Change to :null_store to avoid any caching.
  config.cache_store = :memory_store

  # Set localhost to be used by links generated in mailer templates.
  config.action_mailer.default_url_options = { host: "localhost", port: 3000 }

  # Raises error for missing translations.
  # config.i18n.raise_on_missing_translations = true

  # Apply autocorrection by RuboCop to files generated by `bin/rails generate`.
  # config.generators.apply_rubocop_autocorrect_after_generate!

  config.logger   = ActiveSupport::TaggedLogging.logger(STDOUT)
  config.hosts = [
    "example.com",
  ]

  # config.hosts = [
  #   "example.com",     # Allow requests from example.com
  # ]
  # Force SSL.
  config.force_ssl = true
end
"#;

    const APPLICATION: &str = r#"require_relative "boot"

module TestingApp
  class Application < Rails::Application
    # Initialize configuration defaults for originally generated Rails version.
    config.load_defaults 8.1

    config.autoload_lib(ignore: %w[assets tasks])

    # Configuration for the application, engines, and railties goes here.
    #
    # config.time_zone = "Central Time (US & Canada)"
    # config.eager_load_paths << Rails.root.join("extras")
  end
end
"#;

    /// `text` with `edits` made, which must be in file order and not touch,
    /// as a buffer takes them.
    fn apply(text: &str, edits: Vec<(Range<usize>, String)>) -> String {
        for pair in edits.windows(2) {
            assert!(
                pair[0].0.end < pair[1].0.start,
                "edits out of order: {edits:?}"
            );
        }
        let mut edited = text.to_string();
        for (range, new_text) in edits.into_iter().rev() {
            edited.replace_range(range, &new_text);
        }
        edited
    }

    fn setting<'a>(config: &'a ConfigFile, path: &str) -> &'a ConfigSetting {
        config
            .settings
            .iter()
            .find(|setting| setting.path == path)
            .expect("the setting is there")
    }

    #[test]
    fn test_parse_environment() {
        let config = parse_config(DEVELOPMENT).expect("parses");
        let paths = config
            .settings
            .iter()
            .map(|setting| {
                (
                    setting.path.as_str(),
                    setting.conditional,
                    setting.is_commented(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            [
                ("enable_reloading", false, false),
                ("action_controller.perform_caching", true, false),
                ("public_file_server.headers", true, false),
                ("action_controller.perform_caching", true, false),
                ("cache_store", false, false),
                ("action_mailer.default_url_options", false, false),
                ("i18n.raise_on_missing_translations", false, true),
                (
                    "generators.apply_rubocop_autocorrect_after_generate!",
                    false,
                    true
                ),
                ("logger", false, false),
                ("hosts", false, false),
                ("hosts", false, true),
                ("force_ssl", false, false),
            ]
        );
        let translations = setting(&config, "i18n.raise_on_missing_translations");
        assert_eq!(
            translations.description.as_deref(),
            Some("Raises error for missing translations.")
        );
        assert_eq!(translations.value, "true");
        assert_eq!(&DEVELOPMENT[translations.value_range.clone()], "true");
        // The lines of a value commented out aren't the next description.
        assert_eq!(
            setting(&config, "force_ssl").description.as_deref(),
            Some("Force SSL.")
        );
        let reloading = setting(&config, "enable_reloading");
        assert_eq!(reloading.value, "true");
        assert_eq!(
            reloading.description.as_deref(),
            Some("Make code changes take effect immediately without server restart.")
        );
        let headers = setting(&config, "public_file_server.headers");
        assert_eq!(
            headers.value,
            r#"{ "cache-control" => "public, max-age=#{2.days.to_i}" }"#
        );
        assert_eq!(&DEVELOPMENT[headers.value_range.clone()], headers.value);
        assert_eq!(
            setting(&config, "logger").value,
            "ActiveSupport::TaggedLogging.logger(STDOUT)"
        );
        assert!(setting(&config, "hosts").multiline);
        assert_eq!(setting(&config, "cache_store").group(), "");
        assert_eq!(group_title("action_mailer"), "Action Mailer");
        assert_eq!(group_title("i18n"), "I18n");
    }

    #[test]
    fn test_parse_application() {
        let config = parse_config(APPLICATION).expect("parses");
        let summary = config
            .settings
            .iter()
            .map(|setting| (setting.path.as_str(), setting.value.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                ("load_defaults", "8.1"),
                ("autoload_lib", "ignore: %w[assets tasks]"),
                ("time_zone", "\"Central Time (US & Canada)\""),
                ("eager_load_paths", "Rails.root.join(\"extras\")"),
            ]
        );
        assert_eq!(
            setting(&config, "load_defaults").description.as_deref(),
            Some("Initialize configuration defaults for originally generated Rails version.")
        );
        assert_eq!(config.body_indent, "    ");
        assert!(parse_config("puts 1\n").is_none());
    }

    #[test]
    fn test_edit_value() {
        let config = parse_config(DEVELOPMENT).expect("parses");
        let cache = setting(&config, "cache_store");
        let description = cache.description.clone().unwrap_or_default();
        let edited = apply(
            DEVELOPMENT,
            setting_edits(cache, Some(":null_store"), &description),
        );
        assert!(edited.contains(
            "  # Change to :null_store to avoid any caching.\n  config.cache_store = :null_store\n"
        ));
        assert_eq!(
            apply(DEVELOPMENT, setting_edits(cache, None, &description)),
            DEVELOPMENT
        );
    }

    #[test]
    fn test_edit_description_and_calls() {
        let config = parse_config(DEVELOPMENT).expect("parses");
        let reloading = setting(&config, "enable_reloading");
        let edited = apply(
            DEVELOPMENT,
            setting_edits(reloading, Some("false"), "Reload code"),
        );
        assert!(edited.contains("  # Reload code\n  config.enable_reloading = false\n"));
        let application = parse_config(APPLICATION).expect("parses");
        let defaults = setting(&application, "load_defaults");
        let description = defaults.description.clone().unwrap_or_default();
        let edited = apply(
            APPLICATION,
            setting_edits(defaults, Some("8.0"), &description),
        );
        assert!(edited.contains("    config.load_defaults 8.0\n"));
        let autoload = setting(&application, "autoload_lib");
        let edited = apply(
            APPLICATION,
            setting_edits(autoload, Some("ignore: %w[assets]"), ""),
        );
        assert!(edited.contains("    config.autoload_lib(ignore: %w[assets])\n"));
    }

    #[test]
    fn test_known_settings() {
        let mut paths = Vec::new();
        let table_lines = KNOWN_SETTINGS_TABLE
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        assert_eq!(KNOWN_SETTINGS.len(), table_lines, "a line doesn't parse");
        assert!(KNOWN_SETTINGS.len() > 300);
        for known in KNOWN_SETTINGS.iter() {
            assert!(is_setting_path(known.path), "{}", known.path);
            // Their value fields are keyed by their names.
            assert!(!["name", "value", "description"].contains(&known.path));
            assert!(
                !paths.contains(&known.path),
                "{} is listed twice",
                known.path
            );
            paths.push(known.path);
        }
        assert_eq!(
            known_value(" config.force_ssl "),
            Some(&KnownValue::Boolean)
        );
        assert_eq!(
            known_value("active_record.schema_format"),
            Some(&KnownValue::Choices(vec![":ruby", ":sql"]))
        );
        assert_eq!(known_value("my_app.feature"), None);
    }

    #[test]
    fn test_add_and_delete() {
        let application = parse_config(APPLICATION).expect("parses");
        let edited = apply(
            APPLICATION,
            vec![addition_edit(
                APPLICATION,
                &application,
                "active_job.queue_adapter",
                ":solid_queue",
                "Run jobs in the database",
            )],
        );
        assert!(edited.ends_with(
            "extras\")\n\n    # Run jobs in the database\n    config.active_job.queue_adapter = :solid_queue\n  end\nend\n"
        ));
        let config = parse_config(DEVELOPMENT).expect("parses");
        let cache = setting(&config, "cache_store");
        let mut edited = DEVELOPMENT.to_string();
        edited.replace_range(deletion_range(DEVELOPMENT, cache), "");
        assert!(edited.contains("  end\n\n  # Set localhost"));
        assert!(is_setting_path("action_mailer.perform_caching"));
        assert!(!is_setting_path("Action.mailer"));
        assert!(is_config_path("config/environments/production.rb"));
        assert!(is_config_path("app/config/application.rb"));
        assert!(!is_config_path("config/initializers/cors.rb"));
    }

    #[test]
    fn test_enable_commented_settings() {
        let config = parse_config(DEVELOPMENT).expect("parses");
        let translations = setting(&config, "i18n.raise_on_missing_translations");
        let enabled = apply(DEVELOPMENT, translations.enable_edits());
        assert!(enabled.contains(
            "  # Raises error for missing translations.\n  config.i18n.raise_on_missing_translations = true\n"
        ));
        let hosts = config
            .settings
            .iter()
            .find(|setting| setting.path == "hosts" && setting.is_commented())
            .expect("the commented hosts are there");
        let enabled = apply(DEVELOPMENT, hosts.enable_edits());
        assert!(enabled.contains(
            "  config.hosts = [\n    \"example.com\",     # Allow requests from example.com\n  ]\n"
        ));

        // Adding a setting that's commented out enables its line, keeping
        // its comment, rather than adding another.
        let edited = apply(
            DEVELOPMENT,
            addition_edits(
                DEVELOPMENT,
                &config,
                "i18n.raise_on_missing_translations",
                "false",
                "",
            ),
        );
        assert!(edited.contains(
            "  # Raises error for missing translations.\n  config.i18n.raise_on_missing_translations = false\n"
        ));
        assert_eq!(edited.matches("raise_on_missing_translations").count(), 1);
        let application = parse_config(APPLICATION).expect("parses");
        let edited = apply(
            APPLICATION,
            addition_edits(
                APPLICATION,
                &application,
                "time_zone",
                "\"Lisbon\"",
                "Where the app is",
            ),
        );
        assert!(edited.contains("    # Where the app is\n    config.time_zone = \"Lisbon\"\n"));
    }

    #[test]
    fn test_setting_code() {
        let code = setting_code("cache_store", Operator::Assign, ":null_store", "No cache");
        assert_eq!(code, "# No cache\nconfig.cache_store = :null_store");
        assert_eq!(
            parse_setting_code(&code),
            Some((
                "cache_store".to_string(),
                ":null_store".to_string(),
                "No cache".to_string()
            ))
        );
        assert_eq!(
            setting_code(
                "autoload_lib",
                Operator::Call { parentheses: true },
                "ignore: %w[assets]",
                ""
            ),
            "config.autoload_lib(ignore: %w[assets])"
        );
        assert_eq!(
            parse_setting_code("config.load_defaults 8.1").map(|(_, value, _)| value),
            Some("8.1".to_string())
        );
    }

    #[test]
    fn test_assets_initializer() {
        let text = "# Be sure to restart your server when you modify this file.

# Version of your assets, change this if you want to expire all your assets.
Rails.application.config.assets.version = \"1.0\"

# Add additional assets to the asset load path.
# Rails.application.config.assets.paths << Emoji.images_path
";
        assert!(is_config_path("config/initializers/assets.rb"));
        let config = parse_config(text).expect("parses");
        let settings = config
            .settings
            .iter()
            .map(|setting| {
                (
                    setting.path.as_str(),
                    setting.value.as_str(),
                    setting.is_commented(),
                    setting.conditional,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            settings,
            vec![
                ("assets.version", "\"1.0\"", false, false),
                ("assets.paths", "Emoji.images_path", true, false),
            ]
        );
        assert_eq!(
            config.settings[0].description.as_deref(),
            Some("Version of your assets, change this if you want to expire all your assets.")
        );

        let edits = addition_edits(text, &config, "assets.prefix", "\"/static\"", "");
        let mut added = text.to_string();
        for (range, new_text) in edits.into_iter().rev() {
            added.replace_range(range, &new_text);
        }
        assert!(
            added
                .ends_with("images_path\n\nRails.application.config.assets.prefix = \"/static\"\n")
        );

        let edits = addition_edits(text, &config, "assets.paths", "Emoji.images_path", "");
        let mut enabled = text.to_string();
        for (range, new_text) in edits.into_iter().rev() {
            enabled.replace_range(range, &new_text);
        }
        assert!(enabled.contains(
            "# Add additional assets to the asset load path.\nRails.application.config.assets.paths = Emoji.images_path\n"
        ));
    }
}
