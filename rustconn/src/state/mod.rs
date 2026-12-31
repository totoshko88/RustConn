//! Application state management
//!
//! This module provides the central application state that holds all managers
//! and provides thread-safe access to core functionality.

mod connections;
mod sessions;
pub mod startup_secrets;
mod sync;
pub use sync::{IMPORT_UPDATE_BACKUP_FILE, ImportBackup, ImportUpdateReport};

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rustconn_core::automation::FolderConnectionTracker;
use rustconn_core::cluster::ClusterManager;
use rustconn_core::config::{AppSettings, ConfigManager};
use rustconn_core::connection::ConnectionManager;
use rustconn_core::models::{
    Connection, ConnectionGroup, ConnectionHistoryEntry, Credentials, PasswordSource,
};
use rustconn_core::secret::{CredentialResolver, SecretManager};
use rustconn_core::snippet::SnippetManager;
use rustconn_core::startup_gate::StartupGate;
use rustconn_core::sync::SyncManager;
use rustconn_core::template::TemplateManager;
use rustconn_core::workspace::WorkspaceProfileManager;
use secrecy::SecretString;
use uuid::Uuid;

use startup_secrets::{KEYRING_WAIT, KeyringGate, StartupKeyringJobs, StartupSnapshot};

/// Internal clipboard for connection copy/paste operations
///
/// Stores a copied connection and its source group for paste operations.
/// The clipboard is session-only and not persisted.
#[derive(Debug, Clone, Default)]
pub struct ConnectionClipboard {
    /// Copied connection data
    connection: Option<Connection>,
    /// Source group ID where the connection was copied from
    source_group: Option<Uuid>,
}

impl ConnectionClipboard {
    /// Creates a new empty clipboard
    #[must_use]
    pub const fn new() -> Self {
        Self {
            connection: None,
            source_group: None,
        }
    }

    /// Copies a connection to the clipboard
    ///
    /// # Arguments
    /// * `connection` - The connection to copy
    /// * `group_id` - The source group ID (if any)
    pub fn copy(&mut self, connection: &Connection, group_id: Option<Uuid>) {
        self.connection = Some(connection.clone());
        self.source_group = group_id;
    }

    /// Pastes the connection from the clipboard, creating a duplicate
    ///
    /// Returns a new connection with:
    /// - A new unique ID
    /// - "(Copy)" suffix appended to the name
    /// - Updated timestamps, and not a favorite (see `Connection::duplicate_as`)
    ///
    /// # Returns
    /// `Some(Connection)` if there's content in the clipboard, `None` otherwise
    #[must_use]
    pub fn paste(&self) -> Option<Connection> {
        self.connection
            .as_ref()
            .map(|conn| conn.duplicate_as(format!("{} (Copy)", conn.name)))
    }

    /// Gets the source group ID where the connection was copied from
    #[must_use]
    pub const fn source_group(&self) -> Option<Uuid> {
        self.source_group
    }

    /// Gets a reference to the original copied connection (before paste transforms it).
    #[must_use]
    pub fn original_connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }
}

/// Default TTL for cached credentials in seconds (5 minutes)
pub const DEFAULT_CREDENTIAL_TTL_SECONDS: u64 = 300;

/// Cached credentials for a connection (session-only, not persisted)
///
/// Credentials are automatically expired after `ttl_seconds` to minimize
/// the window of exposure for sensitive data in memory.
#[derive(Clone)]
pub struct CachedCredentials {
    /// Username
    pub username: String,
    /// Password (stored securely in memory)
    pub password: SecretString,
    /// Domain for Windows authentication
    pub domain: String,
    /// Timestamp when credentials were cached
    cached_at: chrono::DateTime<chrono::Utc>,
    /// Time-to-live in seconds (credentials expire after this duration)
    ttl_seconds: u64,
}

impl CachedCredentials {
    /// Creates new cached credentials with default TTL
    #[must_use]
    pub fn new(username: String, password: SecretString, domain: String) -> Self {
        Self {
            username,
            password,
            domain,
            cached_at: chrono::Utc::now(),
            ttl_seconds: DEFAULT_CREDENTIAL_TTL_SECONDS,
        }
    }

    /// Checks if the cached credentials have expired
    #[must_use]
    pub fn is_expired(&self) -> bool {
        let elapsed = chrono::Utc::now() - self.cached_at;
        // Handle negative durations gracefully (clock skew)
        elapsed.num_seconds().max(0) as u64 > self.ttl_seconds
    }

    /// Refreshes the cache timestamp (extends TTL)
    pub fn refresh(&mut self) {
        self.cached_at = chrono::Utc::now();
    }
}

/// The session's [`CachedCredentials`], one entry per connection.
///
/// A type of its own so that forgetting an entry is a tested operation and not
/// a bare map call buried in [`AppState`], which a unit test cannot build.
#[derive(Default)]
struct CredentialCache(HashMap<Uuid, CachedCredentials>);

impl CredentialCache {
    /// Stores `credentials` for `connection_id`, replacing any earlier entry.
    ///
    /// Expired entries of every connection are dropped first, so a password
    /// past its TTL does not stay in memory until its own connection happens to
    /// be cached again.
    fn insert(&mut self, connection_id: Uuid, credentials: CachedCredentials) {
        self.0.retain(|_, cached| !cached.is_expired());
        self.0.insert(connection_id, credentials);
    }

    /// The entry for `connection_id`, unless it has expired.
    fn get(&self, connection_id: Uuid) -> Option<&CachedCredentials> {
        self.0
            .get(&connection_id)
            .filter(|creds| !creds.is_expired())
    }

    /// Drops the entry for `connection_id`. Returns whether there was one.
    fn forget(&mut self, connection_id: Uuid) -> bool {
        self.0.remove(&connection_id).is_some()
    }

    /// Drops every entry. Returns how many there were.
    fn clear(&mut self) -> usize {
        let count = self.0.len();
        self.0.clear();
        count
    }
}

/// What startup found wrong with the config files, reported once by the main window.
///
/// Only the most pressing finding is kept: an unreadable file means defaults
/// are in use right now, which matters more than a note that a newer RustConn
/// wrote something this version can still read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigFileNotice {
    /// A file could not be parsed, so defaults are in use; its bytes were kept here.
    KeptUnreadable(std::path::PathBuf),
    /// A file was written by this newer RustConn version; it is backed up before
    /// this version first changes it.
    WrittenByNewer(String),
}

/// How long a failover decision covers the steps of one launch.
///
/// ponytail: a launch passes through more than one entry point (credential
/// resolution, then the protocol start), and this window is what keeps them from
/// probing a dead primary twice. A deliberate retry inside it reuses the answer;
/// pass the launch through one owner if that ever matters.
const GATEWAY_CHOICE_FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// One failover decision. See [`AppState::set_gateway_choice`].
#[derive(Debug, Clone, Copy)]
struct GatewayChoice {
    gateway_id: Uuid,
    fresh_until: Option<std::time::Instant>,
}

/// Application state holding all managers
///
/// This struct provides centralized access to all core functionality
/// and is shared across the application using Rc<`RefCell`<>>.
pub struct AppState {
    /// Connection manager for CRUD operations
    connection_manager: ConnectionManager,
    /// Snippet manager for command snippets
    snippet_manager: SnippetManager,
    /// Template manager for connection templates
    template_manager: TemplateManager,
    /// Secret manager for credentials
    secret_manager: SecretManager,
    /// Configuration manager for persistence
    config_manager: ConfigManager,
    /// Cluster manager for connection clusters
    cluster_manager: ClusterManager,
    /// Application settings
    settings: AppSettings,
    /// Session-level password cache (cleared on app exit)
    ///
    /// The negative counterpart — which connections the vault had *nothing* for —
    /// deliberately does not live here; see [`crate::vault_miss_cache`] for why.
    password_cache: CredentialCache,
    /// Transient answers to interactive `@ask:` variables, per connection.
    ///
    /// Populated at connect time from the ASK prompt dialog and consumed by the
    /// variable-substitution builders for that connect. Session-only and never
    /// serialized — a secret answer must not outlive the process, and every
    /// connect re-prompts because the stored variable keeps its `@ask:`
    /// directive. Overwritten on each connect and cleared when the session ends.
    ask_answers: HashMap<Uuid, Vec<rustconn_core::Variable>>,
    /// Connection clipboard for copy/paste operations
    clipboard: ConnectionClipboard,
    /// Connection history entries
    history_entries: Vec<ConnectionHistoryEntry>,
    /// Whether `history_entries` has unsaved changes (see `mark_history_dirty`)
    history_dirty: std::cell::Cell<bool>,
    /// Wakes the debounced history flusher in `app.rs`; `None` until the
    /// flusher is installed (or in tests), in which case saves are immediate
    history_dirty_tx: Option<async_channel::Sender<()>>,
    /// Whether `settings` has a change that `request_settings_save` queued
    settings_dirty: std::cell::Cell<bool>,
    /// Wakes the debounced settings flusher in `app.rs`; `None` until it is
    /// installed (or in tests), in which case saves are immediate
    settings_dirty_tx: Option<async_channel::Sender<()>>,

    /// Backends whose "remember this on the machine" request the last settings
    /// save could not honour.
    ///
    /// Set by [`Self::update_settings`] and read once by the Settings save path.
    /// It is state rather than a return value because `update_settings` has eight
    /// callers and only one of them can put a dialog on screen; the rest would
    /// have had to thread a value they cannot act on.
    persistence_failures: Vec<&'static str>,
    /// Cloud Sync manager for export/import operations
    sync_manager: SyncManager,
    /// Simple Sync deletion tombstones (only populated when Simple Sync is on)
    tombstones: Vec<rustconn_core::sync::Tombstone>,
    /// Set when local data changed and Simple Sync should re-export (debounced
    /// by the poll loop in `app.rs`). Ignored when Simple Sync is disabled.
    simple_sync_dirty: std::rc::Rc<std::cell::Cell<bool>>,
    /// A background Simple Sync export is running; the poll loop starts no
    /// second one and leaves `simple_sync_dirty` alone until it ends.
    simple_sync_in_flight: std::rc::Rc<std::cell::Cell<bool>>,
    /// Workspace profile manager for named session sets
    workspace_manager: WorkspaceProfileManager,
    /// Shared folder connection tracker for conditional task execution
    folder_tracker: Arc<std::sync::Mutex<FolderConnectionTracker>>,
    /// Whether the KeePass keyring load at startup failed or timed out.
    /// Checked once after the main window is shown to display a toast.
    kdbx_keyring_failed: bool,
    /// Keyring reads still to do after the window is shown; taken once by
    /// [`Self::take_startup_keyring_jobs`].
    keyring_jobs: StartupKeyringJobs,
    /// Opens when those reads are over (already open when none were needed).
    keyring_gate: Arc<KeyringGate>,
    /// What startup found wrong with the config files, if anything. Taken once
    /// by the main window for its banner, like `kdbx_keyring_failed`.
    config_file_notice: Option<ConfigFileNotice>,
    /// Local record of where each connection last connected, to warn when a
    /// shared connection has been re-pointed (see `rustconn_core::connection::
    /// routing_memory`). `RefCell` so the check/remember path can update it
    /// through a shared borrow; persisted outside the synced catalog.
    routing_memory: std::cell::RefCell<rustconn_core::connection::RoutingMemory>,
    /// The jump host failover picked for each connection's latest launch, and
    /// when. Session-only; the stored connection keeps its configured primary.
    gateway_choices: std::cell::RefCell<std::collections::HashMap<Uuid, GatewayChoice>>,
    /// Connections whose changed route the user accepted this session, so a
    /// confirmed re-point does not ask again until the app restarts.
    confirmed_reroutes: std::cell::RefCell<std::collections::HashSet<Uuid>>,
    /// Connections the user chose to connect without their unusable jump host
    /// this session (issue #345), so the warning does not ask again until the
    /// app restarts — the same scope as `confirmed_reroutes`.
    confirmed_bastion_skips: std::cell::RefCell<std::collections::HashSet<Uuid>>,
}

/// A jump-host reference the connect path would skip, and what the connection
/// falls back to instead (issue #345).
#[derive(Debug, Clone)]
pub struct SkippedBastion {
    /// The unusable reference (missing or self-referencing).
    pub dangling: rustconn_core::connection::jump_chain::DanglingBastion,
    /// What the connection does without it.
    pub fallback: rustconn_core::connection::jump_chain::BastionFallback,
}

/// Held by [`AppState::spawn_credential_resolution`] workers so that the vault
/// reads of a bulk connect run one after another.
static CREDENTIAL_RESOLVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Bundles the parameters needed for blocking credential resolution.
///
/// This avoids `clippy::too_many_arguments` on `resolve_credentials_blocking`.
///
/// `Clone` is derived so [`AppState::resolve_credentials_blocking`] can re-run a
/// resolution attempt against a warming secret backend. A clone copies the KDBX
/// master password plaintext into a fresh allocation, so it is taken only on the
/// retry path (a genuine transient failure), never on the common first-attempt
/// success.
#[derive(Clone)]
struct CredentialResolutionContext {
    connection: Connection,
    groups: Vec<ConnectionGroup>,
    kdbx_enabled: bool,
    kdbx_password: Option<SecretString>,
    kdbx_key_file: Option<std::path::PathBuf>,
    secret_settings: rustconn_core::config::SecretSettings,
    secret_manager: SecretManager,
    global_variables: Vec<rustconn_core::Variable>,
    /// Set when the startup keyring reads were still running as this context
    /// was built; `None` when it already holds the final secrets.
    keyring_gate: Option<Arc<KeyringGate>>,
}

impl CredentialResolutionContext {
    /// Waits (worker thread only) for the startup keyring reads, then takes
    /// their result: the loaded secrets and the secret manager built with them.
    /// A connect made right after start therefore resolves with the same
    /// secrets as one made later. On timeout the context is used as it is.
    fn after_startup_keyring(mut self) -> Self {
        let Some(gate) = self.keyring_gate.take() else {
            return self;
        };
        match gate.wait(KEYRING_WAIT) {
            Some(Some(snapshot)) => self.overlay(snapshot),
            Some(None) => {}
            None => tracing::warn!(
                "startup keyring reads did not finish in time; resolving without them"
            ),
        }
        self
    }

    /// Narrows the context to the backend profile the connection's
    /// credential lives in (its own, else its group chain's).
    ///
    /// The resolver below reads the store to query and every backend option
    /// from `secret_settings`, so handing it the profile's settings, and a
    /// manager and KeePass fields built from them, is all a profile needs. A
    /// connection on the default backend, or naming a profile that does not
    /// exist here, keeps the context as it is.
    fn for_connection_profile(mut self, profile: Option<uuid::Uuid>) -> Self {
        let Some(profile) = profile else {
            return self;
        };
        if !self
            .secret_settings
            .backend_profiles
            .iter()
            .any(|p| p.id == profile)
        {
            tracing::warn!(
                %profile,
                connection = %self.connection.name,
                "backend profile not configured on this computer; using the default backend"
            );
            return self;
        }
        let settings = self.secret_settings.for_profile(Some(profile)).clone();
        self.kdbx_enabled = settings.kdbx_enabled;
        self.kdbx_password.clone_from(&settings.kdbx_password);
        self.kdbx_key_file.clone_from(&settings.kdbx_key_file);
        self.secret_manager = SecretManager::build_from_settings(&settings);
        self.secret_settings = settings;
        self
    }

    fn overlay(&mut self, snapshot: StartupSnapshot) {
        if self.kdbx_password.is_none() {
            self.kdbx_password = snapshot.secrets.kdbx_password.clone();
        }
        self.secret_settings = snapshot.secrets;
        self.secret_manager = snapshot.manager;
    }
}

impl AppState {
    /// Creates a new application state
    ///
    /// Initializes all managers and loads configuration from disk.
    ///
    /// # Errors
    ///
    /// Returns an error if initialization fails.
    pub fn new() -> Result<Self, String> {
        let config_manager = ConfigManager::new()
            .map_err(|e| format!("Failed to initialize config manager: {e}"))?;
        Self::with_config_manager(config_manager)
    }

    /// [`Self::new`] on the configuration directory of `config_manager`, which a
    /// test points at a temporary one.
    fn with_config_manager(config_manager: ConfigManager) -> Result<Self, String> {
        // Files that do not parse are copied aside before the fallbacks below
        // let a routine save replace them; the window reports the first one.
        let (mut settings, mut kept_unreadable) = config_manager.load_startup_settings();
        // The marker as loaded. A save stamps only the copy it writes, so this
        // still names the newer version after the KDBX check below has saved.
        let mut newer_version = settings
            .written_by
            .clone()
            .filter(|version| rustconn_core::config::is_newer_than_running(version));

        // Validate KDBX integration at startup
        if settings.secrets.kdbx_enabled {
            let mut disable_integration = false;

            // Check if KDBX file exists
            if let Some(ref kdbx_path) = settings.secrets.kdbx_path {
                if !kdbx_path.exists() {
                    tracing::warn!(
                        path = %kdbx_path.display(),
                        "KeePass database file not found. Disabling integration."
                    );
                    disable_integration = true;
                }
            } else {
                tracing::warn!(
                    "KeePass integration enabled but no database path configured. Disabling."
                );
                disable_integration = true;
            }

            if disable_integration {
                settings.secrets.kdbx_enabled = false;
                settings.secrets.clear_password();
                // Save updated settings
                if let Err(e) = config_manager.save_settings(&settings) {
                    tracing::error!(%e, "Failed to save settings after disabling KDBX");
                }
            } else {
                // Try to decrypt stored password
                if settings.secrets.decrypt_password() {
                    tracing::info!("KeePass password restored from encrypted storage");
                }

                // A password still missing and kept in the system keyring is read
                // after the window is shown (`startup_secrets`).
            }
        }

        // Note: Bitwarden password decryption and vault auto-unlock are deferred
        // to startup which runs asynchronously after the
        // main window is presented. This avoids blocking the UI on startup.

        // Decrypt 1Password / Passbolt credentials at startup (decrypt is ~instant).
        // Only for the preferred backend — lazy init principle.
        match settings.secrets.preferred_backend {
            rustconn_core::config::SecretBackendType::OnePassword => {
                if settings
                    .secrets
                    .onepassword_service_account_token_encrypted
                    .is_some()
                    && settings.secrets.decrypt_onepassword_token()
                {
                    tracing::info!(
                        "1Password service account token restored from encrypted storage"
                    );
                }
            }
            rustconn_core::config::SecretBackendType::Passbolt => {
                if settings.secrets.passbolt_passphrase_encrypted.is_some()
                    && settings.secrets.decrypt_passbolt_passphrase()
                {
                    tracing::info!("Passbolt passphrase restored from encrypted storage");
                }
            }
            #[allow(
                clippy::collapsible_match,
                reason = "the decrypt has a side effect; keep it out of a guard"
            )]
            rustconn_core::config::SecretBackendType::PortableEncryptedFile => {
                // Restore the portable store passphrase so the first connection
                // of the session does not have to prompt. Without this the
                // "Save passphrase" choice in Settings had no effect at all:
                // the blob was written and never read back.
                if settings.secrets.portable_passphrase_encrypted.is_some()
                    && settings.secrets.decrypt_portable_passphrase()
                {
                    tracing::info!("Portable file passphrase restored from encrypted storage");
                }
            }
            _ => {
                // Bitwarden: handled in app.rs idle_add_local_once
                // KeePass: handled above
                // LibSecret, Pass, Proton Pass, macOS Keychain: stateless
                // (Proton Pass keeps its session inside pass-cli)
            }
        }

        // Backend profiles: restore their encrypted secrets too. Their keyring
        // secrets are read with the default backend's, below.
        settings.secrets.decrypt_profile_secrets();

        // What the keyring still has to supply. Read after the window is shown;
        // until then the gate is closed and credential lookups wait for it.
        let keyring_jobs = StartupKeyringJobs::for_settings(&settings.secrets);
        let keyring_gate: Arc<KeyringGate> = Arc::new(if keyring_jobs.any() {
            StartupGate::pending()
        } else {
            StartupGate::ready(None)
        });

        // Initialize connection manager
        let connection_manager = ConnectionManager::new(config_manager.clone())
            .map_err(|e| format!("Failed to initialize connection manager: {e}"))?;
        // Its loads flag a connections.toml or groups.toml a newer RustConn wrote.
        // Their saves are debounced, so nothing has backed them up and cleared
        // the flags yet.
        if newer_version.is_none() {
            newer_version = config_manager
                .newer_version_files()
                .into_iter()
                .next()
                .map(|(_, version)| version);
        }

        // Create the log directory up front when logging is enabled
        if settings.logging.enabled {
            let log_dir = if settings.logging.log_directory.is_absolute() {
                settings.logging.log_directory.clone()
            } else {
                config_manager
                    .config_dir()
                    .join(&settings.logging.log_directory)
            };
            if let Err(e) = std::fs::create_dir_all(&log_dir) {
                tracing::warn!(dir = %log_dir.display(), error = %e, "Failed to create log directory");
            }
        }

        // Initialize snippet manager
        let snippet_manager = SnippetManager::new(config_manager.clone())
            .map_err(|e| format!("Failed to initialize snippet manager: {e}"))?;

        // Initialize template manager
        let template_manager = TemplateManager::new(config_manager.clone())
            .map_err(|e| format!("Failed to initialize template manager: {e}"))?;

        // Initialize secret manager with backends from settings
        let secret_manager = SecretManager::build_from_settings(&settings.secrets);

        // Initialize cluster manager and load clusters
        let mut cluster_manager = ClusterManager::new();
        let clusters = config_manager.load_clusters().unwrap_or_else(|e| {
            kept_unreadable.extend(keep_unreadable_file(
                &config_manager,
                ConfigManager::CLUSTERS_FILE_NAME,
                &e,
            ));
            Vec::new()
        });
        cluster_manager.load_clusters(clusters);

        // Load connection history
        let history_entries = config_manager.load_history().unwrap_or_else(|e| {
            kept_unreadable.extend(keep_unreadable_file(
                &config_manager,
                ConfigManager::HISTORY_FILE_NAME,
                &e,
            ));
            Vec::new()
        });

        // Initialize Cloud Sync manager
        let sync_manager = SyncManager::new(settings.sync.clone());

        // Load Simple Sync tombstones
        let tombstones = config_manager.load_tombstones().unwrap_or_else(|e| {
            kept_unreadable.extend(keep_unreadable_file(
                &config_manager,
                ConfigManager::TOMBSTONES_FILE_NAME,
                &e,
            ));
            Vec::new()
        });

        // Custom terminal themes are JSON outside ConfigManager with the same
        // failure mode. Loaded now instead of on first use, so an unreadable
        // file is kept aside and reported together with the files above.
        let kept_themes = rustconn_core::terminal_themes::TerminalTheme::preload_custom_themes();
        kept_unreadable.extend(kept_themes);
        let config_file_notice = kept_unreadable
            .into_iter()
            .next()
            .map(ConfigFileNotice::KeptUnreadable)
            .or_else(|| newer_version.map(ConfigFileNotice::WrittenByNewer));

        // Initialize Workspace Profile manager
        let workspace_manager = WorkspaceProfileManager::new(config_manager.clone())
            .unwrap_or_else(|e| {
                tracing::warn!("Failed to load workspace profiles: {e}");
                WorkspaceProfileManager::new_empty(config_manager.clone())
            });

        // Every ssh-based launch reads the Settings agent socket from core.
        rustconn_core::sftp::set_global_agent_socket(settings.ssh_agent_socket.as_deref());

        let routing_memory = rustconn_core::connection::RoutingMemory::load(&config_manager);

        Ok(Self {
            connection_manager,
            snippet_manager,
            template_manager,
            secret_manager,
            config_manager,
            cluster_manager,
            settings,
            password_cache: CredentialCache::default(),
            ask_answers: HashMap::new(),
            clipboard: ConnectionClipboard::new(),
            history_entries,
            history_dirty: std::cell::Cell::new(false),
            history_dirty_tx: None,
            settings_dirty: std::cell::Cell::new(false),
            settings_dirty_tx: None,
            persistence_failures: Vec::new(),
            sync_manager,
            tombstones,
            simple_sync_dirty: std::rc::Rc::new(std::cell::Cell::new(false)),
            simple_sync_in_flight: std::rc::Rc::new(std::cell::Cell::new(false)),
            workspace_manager,
            folder_tracker: Arc::new(std::sync::Mutex::new(FolderConnectionTracker::new())),
            kdbx_keyring_failed: false,
            keyring_jobs,
            keyring_gate,
            config_file_notice,
            routing_memory: std::cell::RefCell::new(routing_memory),
            confirmed_reroutes: std::cell::RefCell::new(std::collections::HashSet::new()),
            confirmed_bastion_skips: std::cell::RefCell::new(std::collections::HashSet::new()),
            gateway_choices: std::cell::RefCell::new(std::collections::HashMap::new()),
        })
    }

    // ========== Password Cache Operations ==========

    /// Caches credentials for a connection (session-only)
    ///
    /// Credentials are cached with [`DEFAULT_CREDENTIAL_TTL_SECONDS`] and will
    /// automatically expire.
    pub fn cache_credentials(
        &mut self,
        connection_id: Uuid,
        username: &str,
        password: &str,
        domain: &str,
    ) {
        self.password_cache.insert(
            connection_id,
            CachedCredentials::new(
                username.to_string(),
                SecretString::from(password.to_string()),
                domain.to_string(),
            ),
        );
    }

    /// Gets cached credentials for a connection if not expired
    ///
    /// Returns `None` if credentials are not cached or have expired. An expired
    /// entry stays in the map until the next insert of any connection, or until
    /// [`Self::forget_cached_credentials`] drops it.
    ///
    /// The entry comes back with the connection's current identity applied
    /// ([`reconcile_cached_identity`]): a user name edited on a `Vault`
    /// connection wins over the one cached by the last connect. Every cache
    /// reader goes through here, so none of them replays the old name.
    #[must_use]
    pub fn get_cached_credentials(&self, connection_id: Uuid) -> Option<CachedCredentials> {
        let cached = self.password_cache.get(connection_id)?.clone();
        Some(match self.get_connection(connection_id) {
            Some(conn) => reconcile_cached_identity(
                conn.username.as_deref(),
                conn.domain.as_deref(),
                &conn.password_source,
                cached,
            ),
            None => cached,
        })
    }

    /// Drops every cached credential of every connection, for App Lock.
    ///
    /// Same three copies as [`Self::forget_cached_credentials`], but for all
    /// connections. Open sessions are not touched; the next connect reads the
    /// vault again.
    pub fn forget_all_cached_credentials(&mut self) {
        let removed = self.password_cache.clear();
        crate::vault_miss_cache::forget_all();
        rustconn_core::secret::sync_on_next_unlock();
        let manager = self.secret_manager.clone();
        gtk4::glib::spawn_future_local(async move {
            manager.clear_cache().await;
        });
        tracing::info!(removed, "Cached credentials dropped");
    }

    /// Drops every cached copy of how to sign in to a connection (issue #351).
    ///
    /// For a connection attempt that was refused or never reached a session, so
    /// the next attempt reads the vault again instead of retrying the same
    /// answer until [`DEFAULT_CREDENTIAL_TTL_SECONDS`] runs out. After the user
    /// corrects a vault entry, three copies can still hold the old one:
    ///
    /// - this session cache, keyed by connection;
    /// - the core `SecretManager` cache, keyed by vault entry. It has no removal
    ///   by entry that leaves the vault alone, so it is cleared whole, which
    ///   costs other connections one extra lookup at most;
    /// - Bitwarden's local copy of the vault, which `bw` refreshes only on sync.
    ///
    /// Nothing is lost: every copy is read from the vault again on next use.
    pub fn forget_cached_credentials(&mut self, connection_id: Uuid) {
        let had_entry = self.password_cache.forget(connection_id);
        crate::vault_miss_cache::forget(connection_id);
        rustconn_core::secret::sync_on_next_unlock();
        // The cache's lock is async, so the clear is spawned, as in
        // `lock_portable_store`. The `Arc` inside makes the clone clear the
        // same map.
        let manager = self.secret_manager.clone();
        gtk4::glib::spawn_future_local(async move {
            manager.clear_cache().await;
        });
        tracing::debug!(
            %connection_id,
            had_entry,
            "Dropped cached credentials after a failed connection attempt"
        );
    }

    // ========== Interactive (ASK) answers ==========

    /// Stores the answers to a connection's interactive `@ask:` variables for
    /// the current connect, replacing any previous set.
    ///
    /// Each answer is an ordinary (non-directive) [`rustconn_core::Variable`]
    /// named after the ASK variable it answers, so it shadows the stored
    /// directive during substitution. Session-only.
    pub fn set_ask_answers(&mut self, connection_id: Uuid, answers: Vec<rustconn_core::Variable>) {
        self.ask_answers.insert(connection_id, answers);
    }

    /// Returns the stored ASK answers for a connection, or an empty slice.
    ///
    /// Answers are session-only and reused across a reconnect of the same
    /// connection; they are overwritten on the next fresh connect and scrubbed
    /// (secret values via `Variable`'s `Drop`) when the process exits.
    #[must_use]
    pub fn ask_answers(&self, connection_id: Uuid) -> &[rustconn_core::Variable] {
        self.ask_answers
            .get(&connection_id)
            .map_or(&[], Vec::as_slice)
    }

    // ========== Jump Host Failover ==========

    /// Returns the gateways to probe before launching `conn`; empty when
    /// failover does not apply to it.
    #[must_use]
    pub fn gateway_probes(
        &self,
        conn: &Connection,
    ) -> Vec<rustconn_core::connection::gateway_failover::GatewayProbe> {
        rustconn_core::connection::gateway_failover::gateway_probes_by(
            conn,
            |id| self.get_connection(id),
            &self.list_groups_owned(),
            &self.settings().network,
        )
    }

    /// Records the gateway chosen for the launch of `connection_id`.
    pub fn set_gateway_choice(&self, connection_id: Uuid, gateway_id: Uuid) {
        self.gateway_choices.borrow_mut().insert(
            connection_id,
            GatewayChoice {
                gateway_id,
                fresh_until: Some(std::time::Instant::now() + GATEWAY_CHOICE_FRESH_FOR),
            },
        );
    }

    /// Returns `true` when `connection_id` was probed moments ago, so the
    /// launch steps that follow do not probe again.
    #[must_use]
    pub fn gateway_choice_is_fresh(&self, connection_id: Uuid) -> bool {
        self.gateway_choices
            .borrow()
            .get(&connection_id)
            .and_then(|choice| choice.fresh_until)
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    /// Makes the next launch of `connection_id` probe again, even within the
    /// freshness window. For a reconnect, whose gateway may just have died.
    pub fn expire_gateway_choice(&self, connection_id: Uuid) {
        if let Some(choice) = self.gateway_choices.borrow_mut().get_mut(&connection_id) {
            choice.fresh_until = None;
        }
    }

    /// Forgets the choice for a connection that no longer has failover.
    pub fn clear_gateway_choice(&self, connection_id: Uuid) {
        self.gateway_choices.borrow_mut().remove(&connection_id);
    }

    /// Returns the gateway failover chose for `conn`, if it is still one of its
    /// configured candidates.
    #[must_use]
    pub fn chosen_gateway(
        &self,
        conn: &Connection,
        groups: &[rustconn_core::models::ConnectionGroup],
    ) -> Option<Uuid> {
        let chosen = self.gateway_choices.borrow().get(&conn.id)?.gateway_id;
        rustconn_core::connection::ssh_inheritance::resolve_ssh_jump_host_candidates(
            conn,
            groups,
            &self.settings().network,
        )
        .contains(&chosen)
        .then_some(chosen)
    }

    // ========== Routing Memory (re-point detection) ==========

    /// Builds the current effective [`rustconn_core::connection::Route`] for a connection.
    ///
    /// Resolves the bastion the same way the launcher does, so an inherited or
    /// global jump host is part of the route and a change to it is caught.
    #[must_use]
    fn current_route(&self, conn: &Connection) -> rustconn_core::connection::Route {
        self.route_with(conn, &self.list_groups_owned(), &self.settings().network)
    }

    /// [`Self::current_route`] against `groups` and `network` handed in, so a
    /// snapshot of many connections clones the groups once.
    fn route_with(
        &self,
        conn: &Connection,
        groups: &[rustconn_core::models::ConnectionGroup],
        network: &rustconn_core::config::NetworkSettings,
    ) -> rustconn_core::connection::Route {
        let jump = rustconn_core::connection::gateway_failover::gateway_route_by(
            conn,
            |id| self.get_connection(id),
            groups,
            network,
        );
        let password_source = match &conn.password_source {
            rustconn_core::models::PasswordSource::None => "none".to_string(),
            rustconn_core::models::PasswordSource::Vault => "vault".to_string(),
            rustconn_core::models::PasswordSource::Prompt => "prompt".to_string(),
            rustconn_core::models::PasswordSource::Inherit => "inherit".to_string(),
            rustconn_core::models::PasswordSource::Variable(name) => format!("variable:{name}"),
            rustconn_core::models::PasswordSource::Script(_) => "script".to_string(),
        };
        rustconn_core::connection::Route {
            host: conn.host.clone(),
            port: conn.port,
            username: conn.username.clone().unwrap_or_default(),
            password_source,
            jump,
        }
    }

    /// The current route of every connection that has a remembered one.
    ///
    /// Take it **before** applying an edit the user made in one of RustConn's
    /// own editors, and hand it to [`Self::absorb_local_route_change`] after.
    #[must_use]
    pub fn remembered_route_snapshot(
        &self,
    ) -> std::collections::HashMap<Uuid, rustconn_core::connection::Route> {
        let groups = self.list_groups_owned();
        let network = &self.settings().network;
        let memory = self.routing_memory.borrow();
        self.list_connections()
            .into_iter()
            .filter(|c| memory.knows(c.id))
            .map(|c| (c.id, self.route_with(c, &groups, network)))
            .collect()
    }

    /// Records the route change a local edit caused as the known route.
    ///
    /// `before` is [`Self::remembered_route_snapshot`] taken ahead of the edit.
    /// Only a connection whose remembered route equals what it was **before**
    /// moves, so a change that arrived by sync, import or a hand-edited file
    /// still differs and still asks (see `routing_memory`). Call this only for
    /// edits the user made in RustConn's editors, never from sync or import.
    pub fn absorb_local_route_change(
        &self,
        before: &std::collections::HashMap<Uuid, rustconn_core::connection::Route>,
    ) {
        if before.is_empty() {
            return;
        }
        let after = self.remembered_route_snapshot();
        let changed = self
            .routing_memory
            .borrow_mut()
            .absorb_local_change(before, &after);
        if changed == 0 {
            return;
        }
        tracing::info!(changed, "Recorded a local route change as the known route");
        if let Err(e) = self.routing_memory.borrow().save(&self.config_manager) {
            tracing::warn!(error = %e, "Failed to persist connection routing memory");
        }
    }

    /// Checks whether a connection's route changed since it last connected.
    ///
    /// Returns the verdict and the current route (so the caller can remember it
    /// on success without recomputing). A connection the user already confirmed
    /// this session, or one on a non-shared catalog, should be treated as
    /// unchanged by the caller — this only reports the raw comparison.
    #[must_use]
    pub fn check_route(
        &self,
        conn: &Connection,
    ) -> (
        rustconn_core::connection::RouteVerdict,
        rustconn_core::connection::Route,
    ) {
        let route = self.current_route(conn);
        let verdict = self.routing_memory.borrow().check(conn.id, &route);
        (verdict, route)
    }

    /// Returns `true` when the user already accepted this connection's changed
    /// route during this session.
    #[must_use]
    pub fn reroute_confirmed(&self, connection_id: Uuid) -> bool {
        self.confirmed_reroutes.borrow().contains(&connection_id)
    }

    /// Marks a connection's changed route as accepted for the rest of the
    /// session, so the warning is not shown again until restart.
    pub fn confirm_reroute(&self, connection_id: Uuid) {
        self.confirmed_reroutes.borrow_mut().insert(connection_id);
    }

    /// Returns `true` when the user already chose to connect this connection
    /// without its unusable jump host during this session.
    #[must_use]
    pub fn bastion_skip_confirmed(&self, connection_id: Uuid) -> bool {
        self.confirmed_bastion_skips
            .borrow()
            .contains(&connection_id)
    }

    /// Records that the user accepted connecting without the unusable jump
    /// host, for the rest of the session.
    pub fn confirm_bastion_skip(&self, connection_id: Uuid) {
        self.confirmed_bastion_skips
            .borrow_mut()
            .insert(connection_id);
    }

    /// Checks each of `connection_ids` for a jump-host reference the connect
    /// path would skip (issue #345).
    ///
    /// Hops are looked up in the connection map, so the connection list is
    /// never cloned; the group list is cloned at most once for the whole batch,
    /// and not at all when no connection routes through a jump host. A
    /// cluster connect checks all its members in one call rather than once per
    /// member. Connections already confirmed this session are skipped.
    #[must_use]
    pub fn skipped_bastions(&self, connection_ids: &[Uuid]) -> Vec<(Uuid, SkippedBastion)> {
        use rustconn_core::connection::jump_chain::{
            bastion_fallback, failover_covers_missing_primary, find_dangling_bastions_by,
            routes_through_jump_host,
        };

        let candidates: Vec<&Connection> = connection_ids
            .iter()
            .filter(|id| !self.bastion_skip_confirmed(**id))
            .filter_map(|id| self.get_connection(*id))
            .filter(|conn| routes_through_jump_host(conn))
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }

        let groups = self.list_groups_owned();
        let network = &self.settings().network;
        candidates
            .into_iter()
            .filter_map(|conn| {
                // The GUI fails over, so a gone primary with a live fallback
                // is not a skipped hop: the session goes through the fallback.
                if failover_covers_missing_primary(
                    conn,
                    |id| self.get_connection(id),
                    &groups,
                    network,
                ) {
                    return None;
                }
                let dangling =
                    find_dangling_bastions_by(conn, |id| self.get_connection(id), &groups, network);
                let fallback = bastion_fallback(conn, &dangling, &groups, network);
                dangling
                    .into_iter()
                    .next()
                    .map(|dangling| (conn.id, SkippedBastion { dangling, fallback }))
            })
            .collect()
    }

    /// Records a connection's route as the last one connected to, and persists
    /// the routing memory.
    ///
    /// Call only after a connection actually starts, so a failed attempt cannot
    /// launder a re-point into the record. A persistence failure is logged, not
    /// surfaced — the in-memory record still protects the current session.
    pub fn remember_route(&self, connection_id: Uuid, route: rustconn_core::connection::Route) {
        {
            let mut mem = self.routing_memory.borrow_mut();
            mem.remember(connection_id, route);
        }
        if let Err(e) = self.routing_memory.borrow().save(&self.config_manager) {
            tracing::warn!(error = %e, "Failed to persist connection routing memory");
        }
    }

    // ========== GTK-Friendly Async Credential Operations ==========

    /// Resolves credentials for a connection without blocking the GTK main thread
    ///
    /// This method spawns the credential resolution in a background thread and
    /// delivers the result via callback in the GTK main thread. It does not
    /// touch the session cache; GUI code calls the free
    /// [`resolve_credentials_gtk`], which wraps this and caches the answer.
    ///
    /// # Arguments
    /// * `connection_id` - The ID of the connection to resolve credentials for
    /// * `callback` - Function called with the result when resolution completes
    fn spawn_credential_resolution<F>(&self, connection_id: Uuid, callback: F)
    where
        F: FnOnce(Result<rustconn_core::sync::CredentialResolutionResult, String>) + 'static,
    {
        // Get connection and settings needed for resolution
        let connection = if let Some(conn) = self.get_connection(connection_id) {
            conn.clone()
        } else {
            callback(Err(format!("Connection not found: {connection_id}")));
            return;
        };
        self.spawn_credential_resolution_for(connection, callback);
    }

    /// Resolves the credentials of a connection that need not be saved, in a
    /// background thread, like [`Self::spawn_credential_resolution`].
    ///
    /// A dynamic folder's refresh passes a stand-in connection placed in the
    /// folder, to find the password the folder's connections inherit.
    pub(crate) fn spawn_credential_resolution_for<F>(&self, connection: Connection, callback: F)
    where
        F: FnOnce(Result<rustconn_core::sync::CredentialResolutionResult, String>) + 'static,
    {
        // Capture settings needed for KeePass resolution
        let kdbx_enabled = self.settings.secrets.kdbx_enabled;
        let kdbx_password = self.settings.secrets.kdbx_password.clone();
        let kdbx_key_file = self.settings.secrets.kdbx_key_file.clone();
        let secret_settings = self.settings.secrets.clone();
        let secret_manager = self.secret_manager.clone();
        let global_variables = self.settings.global_variables.clone();
        let keyring_gate = self
            .keyring_gate
            .get()
            .is_none()
            .then(|| Arc::clone(&self.keyring_gate));

        // Get groups for hierarchical path building
        let groups: Vec<ConnectionGroup> = self
            .connection_manager
            .list_groups()
            .iter()
            .cloned()
            .cloned()
            .collect();

        // Spawn blocking operation in background thread
        crate::utils::spawn_blocking_with_callback(
            move || {
                // One vault read at a time. "Connect All" on a group starts one
                // of these per connection, and each `keepassxc-cli` run pays the
                // database's full KDF cost (memory and CPU). Run side by side
                // they overrun the 10 s read budget, and every connection then
                // reports the backend as unreadable. Taken here and in
                // `resolve_password_blocking`, not inside the resolver.
                // ponytail: one lock for all backends; a fast backend queues
                // behind a slow one. Key it by backend if that is ever felt.
                let _one_at_a_time = CREDENTIAL_RESOLVE_LOCK
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                Self::resolve_credentials_blocking(CredentialResolutionContext {
                    connection,
                    groups,
                    kdbx_enabled,
                    kdbx_password,
                    kdbx_key_file,
                    secret_settings,
                    secret_manager,
                    global_variables,
                    keyring_gate,
                })
            },
            callback,
        );
    }

    /// The inputs of a single-attempt password resolution for `connection`.
    fn password_resolution_context(&self, connection: &Connection) -> CredentialResolutionContext {
        let groups: Vec<ConnectionGroup> = self
            .connection_manager
            .list_groups()
            .iter()
            .cloned()
            .cloned()
            .collect();

        CredentialResolutionContext {
            connection: connection.clone(),
            groups,
            kdbx_enabled: self.settings.secrets.kdbx_enabled,
            kdbx_password: self.settings.secrets.kdbx_password.clone(),
            kdbx_key_file: self.settings.secrets.kdbx_key_file.clone(),
            secret_settings: self.settings.secrets.clone(),
            secret_manager: self.secret_manager.clone(),
            global_variables: self.settings.global_variables.clone(),
            // The worker waits for the startup keyring reads (bounded), like a
            // connect does, so a warm-up right after start sees the same secrets.
            keyring_gate: self
                .keyring_gate
                .get()
                .is_none()
                .then(|| Arc::clone(&self.keyring_gate)),
        }
    }

    /// Resolves a password from `ctx`, returning only the secret (or `None`
    /// when unset or empty). BLOCKS on the vault: call it from a worker thread
    /// only, see [`warm_connection_passwords`].
    ///
    /// Shares the exact resolution logic of
    /// [`Self::resolve_credentials_blocking`] (every `PasswordSource` and every
    /// backend), so the jump-host and reconnect consumers stay in lockstep with
    /// a normal connect (issue #191). It is the single-attempt resolver, not the
    /// retrying wrapper: a cold-backend miss degrades to the prompt-aware path.
    fn resolve_password_blocking(ctx: CredentialResolutionContext) -> Option<SecretString> {
        use rustconn_core::sync::CredentialResolutionResult;
        use secrecy::ExposeSecret;

        let ctx = ctx.after_startup_keyring();
        // One vault read at a time, as in `spawn_credential_resolution_for`.
        let _one_at_a_time = CREDENTIAL_RESOLVE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match Self::resolve_credentials_blocking_once(ctx) {
            Ok(CredentialResolutionResult::Resolved(creds)) => {
                creds.password.filter(|p| !p.expose_secret().is_empty())
            }
            _ => None,
        }
    }

    /// Returns the connection's target password from the session cache, never
    /// from the vault. `None` when the cache has none (or it is empty).
    ///
    /// The reconnect paths used to read this password from the cache alone, and
    /// that cache expires after [`DEFAULT_CREDENTIAL_TTL_SECONDS`], so a
    /// reconnect more than five minutes after the last connect launched with no
    /// password (issue #330). They now call [`warm_connection_passwords`] first,
    /// which refills the cache from the vault on a worker thread, and read it
    /// here. This function therefore never blocks the GTK thread: a vault read
    /// that failed leaves the cache empty and the launch takes the prompt path.
    pub(crate) fn cached_connection_password(&self, connection_id: Uuid) -> Option<SecretString> {
        use secrecy::ExposeSecret;

        self.get_cached_credentials(connection_id)
            .map(|c| c.password.clone())
            .filter(|p| !p.expose_secret().is_empty())
    }

    /// The vault read a warm-up of `connection_id` needs, or `None` when the
    /// cache already holds the password, the connection is gone, or its
    /// password source never carries a vault lookup (key or agent logins pay
    /// nothing).
    fn password_warmup_job(&self, connection_id: Uuid) -> Option<PasswordWarmupJob> {
        if self.cached_connection_password(connection_id).is_some() {
            return None;
        }
        let connection = self.get_connection(connection_id)?;
        if !password_source_needs_resolution(&connection.password_source) {
            return None;
        }
        Some(PasswordWarmupJob {
            id: connection_id,
            username: connection.username.clone().unwrap_or_default(),
            ctx: self.password_resolution_context(connection),
        })
    }

    /// The jump hosts a launch of `connection_id` reads passwords for: the
    /// first hop as `resolve_first_hop_id` picks it, then the rest of the
    /// chain by their own `jump_host_id`. The target itself is not included.
    pub(crate) fn jump_password_ids(&self, connection_id: Uuid) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = Vec::new();
        let Some(conn) = self.get_connection(connection_id) else {
            return ids;
        };
        let mut next = crate::window::protocols::resolve_first_hop_id(self, conn);
        while let Some(id) = next
            && id != connection_id
            && !ids.contains(&id)
            && ids.len() < 10
        {
            ids.push(id);
            next = self
                .get_connection(id)
                .and_then(|c| match &c.protocol_config {
                    rustconn_core::ProtocolConfig::Ssh(ssh) => ssh.jump_host_id,
                    _ => None,
                });
        }
        ids
    }

    /// Reports that the portable store must be unlocked before resolving.
    ///
    /// Returns `None` when the preferred backend is not the portable file, or
    /// when the session passphrase is already in hand. Both credential paths
    /// (variable-sourced and vault-sourced) ask before doing any lookup, because
    /// a locked backend can only answer `PassphraseRequired` and that would
    /// surface as a bare failure rather than a prompt.
    fn portable_unlock_request(
        secret_settings: &rustconn_core::config::SecretSettings,
        profile: Option<uuid::Uuid>,
        connection_id: uuid::Uuid,
    ) -> Option<rustconn_core::sync::CredentialResolutionResult> {
        if !matches!(
            secret_settings.preferred_backend,
            rustconn_core::config::SecretBackendType::PortableEncryptedFile
        ) || secret_settings.portable_passphrase.is_some()
        {
            return None;
        }
        if secret_settings.unlock_mode == rustconn_core::config::UnlockMode::Manual {
            return Some(rustconn_core::sync::CredentialResolutionResult::NotNeeded);
        }
        Some(
            rustconn_core::sync::CredentialResolutionResult::PortableFileLocked {
                profile,
                file_path: rustconn_core::secret::resolve_portable_store_path(
                    secret_settings.portable_file_path.as_deref(),
                ),
                connection_id,
            },
        )
    }

    /// Reports that a Bitwarden vault whose master password is not stored must
    /// be unlocked before resolving.
    ///
    /// `None` when the backend is not Bitwarden, a password is stored (the
    /// resolution unlocks by itself), a session is already held, or `BW_SESSION`
    /// supplies one. When the user already declined to unlock this account in
    /// this session the answer is `CredentialResolutionResult::NotNeeded`, so
    /// the connection goes straight to asking for its own password instead of
    /// asking for the vault again and again.
    fn bitwarden_unlock_request(
        secret_settings: &rustconn_core::config::SecretSettings,
        connection_id: uuid::Uuid,
    ) -> Option<rustconn_core::sync::CredentialResolutionResult> {
        use rustconn_core::sync::CredentialResolutionResult;

        let dir = secret_settings.bitwarden_data_dir.as_deref();
        if secret_settings.preferred_backend != rustconn_core::config::SecretBackendType::Bitwarden
            || secret_settings.bitwarden_storage() != rustconn_core::secret::CredentialStorage::None
            || rustconn_core::secret::has_session_key_in(dir)
            || (dir.is_none() && std::env::var_os("BW_SESSION").is_some_and(|v| !v.is_empty()))
        {
            return None;
        }
        if secret_settings.unlock_mode == rustconn_core::config::UnlockMode::Manual
            || crate::secret_lock::is_dismissed(dir)
        {
            return Some(CredentialResolutionResult::NotNeeded);
        }
        Some(CredentialResolutionResult::BitwardenLocked {
            data_dir: secret_settings.bitwarden_data_dir.clone(),
            connection_id,
        })
    }

    fn locked_database_request(
        settings: &rustconn_core::config::SecretSettings,
        profile: Option<uuid::Uuid>,
        path: &std::path::Path,
        connection_id: uuid::Uuid,
    ) -> rustconn_core::sync::CredentialResolutionResult {
        use rustconn_core::sync::CredentialResolutionResult;
        if settings.unlock_mode == rustconn_core::config::UnlockMode::Manual {
            return CredentialResolutionResult::NotNeeded;
        }
        CredentialResolutionResult::KdbxLocked {
            profile,
            kdbx_path: path.to_owned(),
            connection_id,
        }
    }
    /// Internal blocking credential resolution (runs in background thread)
    ///
    /// This is extracted from `resolve_credentials` to be callable from a background
    /// thread without needing `&self`.
    ///
    /// Returns a [`rustconn_core::sync::CredentialResolutionResult`] that the UI layer uses to show
    /// the appropriate dialog (variable setup, backend missing, etc.) instead
    /// of silently returning `None`.
    fn resolve_credentials_blocking(
        ctx: CredentialResolutionContext,
    ) -> Result<rustconn_core::sync::CredentialResolutionResult, String> {
        use rustconn_core::sync::CredentialResolutionResult;

        // How many times a transient backend failure is retried before it is
        // reported to the user, and the pause between attempts.
        //
        // The bug: on the first connect right after startup (or immediately
        // after saving a password) the secret backend may still be cold — the
        // encrypted Secret Service session is still being set up, `keepassxc-cli`
        // is paying its first process start, or a Bitwarden unlock spawned at
        // startup has not warmed the process-global session yet. A read against a
        // not-yet-ready backend fails, and a single failure used to collapse
        // straight into `BackendNotConfigured` / a password prompt with the
        // secret sitting in the vault the whole time. A short bounded retry gives
        // the backend the fraction of a second it needs to answer.
        //
        // Only a *transient* outcome is retried (see `is_transient` below): a
        // genuine miss (`VaultEntryMissing`), a real lockout (`KdbxLocked`), a
        // resolved secret, or "no password needed" are all final on the first
        // pass. A permanently absent backend simply exhausts the retries and
        // reports the same `BackendNotConfigured` it would have, delayed by at
        // most `RETRY_ATTEMPTS * RETRY_BACKOFF`.
        const RETRY_ATTEMPTS: u32 = 3;
        const RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(400);

        // A `BackendNotConfigured` or a hard `Err` is the only signal we have that
        // the backend could not be *read*, as opposed to answering "not here".
        // Both are what a cold backend produces, so both are worth another try.
        fn is_transient(outcome: &Result<CredentialResolutionResult, String>) -> bool {
            matches!(
                outcome,
                Err(_) | Ok(CredentialResolutionResult::BackendNotConfigured { .. })
            )
        }

        // Times the whole credential-resolve phase (including the cold-backend
        // retries below). It runs off the GTK main thread via
        // `spawn_credential_resolution`, so this measures the resolve cost the
        // 0.24 SSH targets care about, not a main-thread stall. Off unless
        // `RUST_LOG=rustconn::perf=info`. Placed after the item declarations
        // above so it is the function's first statement (clippy
        // `items_after_statements`).
        // Not `ssh.`: every protocol (RDP, VNC, SPICE, …) resolves through here.
        let _perf = rustconn_core::tracing::perf::PerfSpan::new("connect.resolve", "credentials");

        let ctx = ctx.after_startup_keyring();

        // Captured before the context moves into the final attempt.
        let conn_username = ctx.connection.username.clone();
        let conn_domain = ctx.connection.domain.clone();
        let conn_source = ctx.connection.password_source.clone();
        let with_identity = |outcome| {
            Self::apply_vault_identity(
                conn_username.as_deref(),
                conn_domain.as_deref(),
                &conn_source,
                outcome,
            )
        };

        let mut attempt = 0;
        loop {
            // Clone only when a further attempt is actually possible; the final
            // attempt (and the common first-attempt success) moves the context in
            // without copying the master password.
            let outcome = if attempt + 1 < RETRY_ATTEMPTS {
                Self::resolve_credentials_blocking_once(ctx.clone())
            } else {
                return with_identity(Self::resolve_credentials_blocking_once(ctx));
            };

            if !is_transient(&outcome) {
                return with_identity(outcome);
            }

            attempt += 1;
            tracing::debug!(
                attempt,
                "[resolve_credentials_blocking] backend not ready, retrying after backoff"
            );
            std::thread::sleep(RETRY_BACKOFF);
        }
    }

    /// Applies the one identity rule to a resolved credential: a non-empty user
    /// name or domain from the vault replaces the connection's, an empty one
    /// keeps it, and `DOMAIN\user` is split
    /// ([`rustconn_core::secret::merge_vault_identity`]).
    ///
    /// One exception: for a `Vault` password the connection's own non-empty
    /// user name wins. The vault entry keeps the name it was saved with, so an
    /// edit of the name on the connection would otherwise never take effect.
    /// A vault name for a different user is ignored together with its domain
    /// prefix and the entry's domain field; a `DOMAIN\same-user` entry still
    /// supplies the domain. `Inherit`
    /// is left alone: the group's override is applied by the resolver.
    ///
    /// Every resolution path ends here, so every backend and protocol sees the
    /// same answer. Before, a Bitwarden user name reached RDP but not SSH, and a
    /// KeePass one reached nothing.
    fn apply_vault_identity(
        conn_username: Option<&str>,
        conn_domain: Option<&str>,
        source: &PasswordSource,
        outcome: Result<rustconn_core::sync::CredentialResolutionResult, String>,
    ) -> Result<rustconn_core::sync::CredentialResolutionResult, String> {
        use rustconn_core::sync::CredentialResolutionResult;
        match outcome {
            Ok(CredentialResolutionResult::Resolved(mut creds)) => {
                let own = own_vault_username(conn_username, source);
                let vault_user = creds
                    .username
                    .as_deref()
                    .filter(|v| own.is_none_or(|own| is_same_user(v, own)));
                // An entry saved for another user carries that user's domain;
                // it must not follow the name the connection was edited to.
                let other_user = vault_user.is_none()
                    && creds
                        .username
                        .as_deref()
                        .is_some_and(|v| !v.trim().is_empty());
                let vault_domain = if other_user {
                    None
                } else {
                    creds.domain.as_deref()
                };
                let identity = rustconn_core::secret::merge_vault_identity(
                    conn_username,
                    conn_domain,
                    vault_user,
                    vault_domain,
                );
                creds.username = own.map(str::to_string).or(identity.username);
                creds.domain = identity.domain;
                Ok(CredentialResolutionResult::Resolved(creds))
            }
            other => other,
        }
    }

    /// One attempt at blocking credential resolution — see
    /// [`Self::resolve_credentials_blocking`], which wraps this in a bounded
    /// retry for a cold backend.
    fn resolve_credentials_blocking_once(
        ctx: CredentialResolutionContext,
    ) -> Result<rustconn_core::sync::CredentialResolutionResult, String> {
        use rustconn_core::secret::{KeePassHierarchy, KeePassStatus};
        use rustconn_core::sync::CredentialResolutionResult;
        use secrecy::ExposeSecret;

        let boundary = rustconn_core::secret::inheritance_boundary(
            &ctx.connection,
            &ctx.groups,
            &ctx.secret_settings,
        );
        let (requested, local) =
            rustconn_core::secret::password_route(&ctx.connection, &ctx.groups);
        let profile = requested.filter(|id| ctx.secret_settings.has_profile(Some(*id)));
        let kdbx_path = ctx
            .secret_settings
            .database_for(profile, local.as_deref())
            .map(std::path::Path::to_owned);
        let ctx = ctx.for_connection_profile(requested);
        let connection = &ctx.connection;
        let groups = &ctx.groups;
        let kdbx_enabled = ctx.kdbx_enabled;
        let kdbx_password = ctx.kdbx_password;
        let kdbx_key_file = ctx.kdbx_key_file;
        let secret_settings = ctx.secret_settings;
        let secret_manager = ctx.secret_manager;

        // PasswordSource::None means the connection does not use a vault/variable
        // password (e.g. key-based SSH, agent auth). Skip the expensive vault
        // fallback lookup entirely — it wastes 3-6s per Bitwarden CLI call for
        // connections that will never have a vault entry.
        // ponytail: legacy migration (enable_fallback) preserved only in
        // resolver.resolve_with_hierarchy; if a migrated connection still has
        // PasswordSource::None with a vault entry, user should set source to Vault.
        if connection.password_source == PasswordSource::None {
            return Ok(CredentialResolutionResult::NotNeeded);
        }

        // For Variable password source — resolve directly via vault backend
        if let PasswordSource::Variable(ref var_name) = connection.password_source {
            tracing::debug!(
                var_name,
                "[resolve_credentials_blocking] Resolving variable password"
            );

            // Check if the KDBX database needs to be unlocked before we can
            // resolve the variable. This covers the "Don't save" mode where
            // kdbx_password is None at runtime (#273).
            if kdbx_enabled
                && matches!(
                    secret_settings.preferred_backend,
                    rustconn_core::config::SecretBackendType::KeePassXc
                        | rustconn_core::config::SecretBackendType::KdbxFile
                )
                && secret_settings.kdbx_use_password
                && kdbx_password.is_none()
                && let Some(ref kdbx_path) = kdbx_path
            {
                tracing::debug!(
                    var_name,
                    "[resolve_credentials_blocking] KDBX password unavailable, requesting unlock"
                );
                return Ok(Self::locked_database_request(
                    &secret_settings,
                    profile,
                    kdbx_path,
                    connection.id,
                ));
            }

            // Check if the portable encrypted file needs to be unlocked.
            if let Some(locked) =
                Self::portable_unlock_request(&secret_settings, profile, connection.id)
            {
                tracing::debug!(
                    var_name,
                    "[resolve_credentials_blocking] Portable passphrase unavailable, requesting unlock"
                );
                return Ok(locked);
            }

            // A Bitwarden vault that is locked and not stored has to be opened
            // before a secret variable can be read from it.
            if let Some(locked) = Self::bitwarden_unlock_request(&secret_settings, connection.id) {
                tracing::debug!(
                    var_name,
                    "[resolve_credentials_blocking] Bitwarden locked, requesting unlock"
                );
                return Ok(locked);
            }

            // Look up the variable's custom kdbx_entry_path if configured
            let kdbx_entry_path = ctx
                .global_variables
                .iter()
                .find(|v| v.name == *var_name)
                .and_then(|v| v.kdbx_entry_path.as_deref());
            let vault_entry_name = ctx
                .global_variables
                .iter()
                .find(|v| v.name == *var_name)
                .and_then(|v| v.vault_entry_name.as_deref());
            match load_variable_from_vault_with_path(
                &secret_settings,
                var_name,
                kdbx_entry_path,
                vault_entry_name,
            ) {
                Ok(Some(password)) => {
                    tracing::debug!(var_name, "[resolve_credentials_blocking] Variable resolved");
                    let creds = if let Some(ref username) = connection.username {
                        Credentials::with_password(username, password.as_str())
                    } else {
                        Credentials {
                            username: None,
                            password: Some(secrecy::SecretString::from(
                                password.as_str().to_owned(),
                            )),
                            domain: None,
                        }
                    };
                    return Ok(CredentialResolutionResult::Resolved(creds));
                }
                Ok(None) => {
                    tracing::warn!(
                        var_name,
                        "[resolve_credentials_blocking] No secret found for variable"
                    );
                    // Variable exists but has no value on this device
                    return Ok(CredentialResolutionResult::VariableMissing {
                        variable_name: var_name.clone(),
                        description: None,
                        is_secret: true,
                    });
                }
                Err(e) => {
                    tracing::error!(
                        var_name,
                        error = %e,
                        "[resolve_credentials_blocking] Failed to load variable from vault"
                    );
                    // Backend may not be configured
                    return Ok(CredentialResolutionResult::VariableMissing {
                        variable_name: var_name.clone(),
                        description: None,
                        is_secret: true,
                    });
                }
            }
        }

        // For Vault password source with KeePass backend
        if connection.password_source == PasswordSource::Vault
            && kdbx_enabled
            && matches!(
                secret_settings.preferred_backend,
                rustconn_core::config::SecretBackendType::KeePassXc
                    | rustconn_core::config::SecretBackendType::KdbxFile
            )
            && let Some(ref kdbx_path) = kdbx_path
        {
            // Check if the KDBX database needs to be unlocked (#273).
            // When "Save password = Don't save", kdbx_password is None and
            // keepassxc-cli cannot unlock the database without it.
            if secret_settings.kdbx_use_password && kdbx_password.is_none() {
                tracing::debug!(
                    "[resolve_credentials_blocking] KDBX password unavailable for Vault source, requesting unlock"
                );
                return Ok(Self::locked_database_request(
                    &secret_settings,
                    profile,
                    kdbx_path,
                    connection.id,
                ));
            }

            // `{group path}/{name} ({protocol})` without `RustConn/`, which
            // get_password_from_kdbx_with_key adds back: the key every KeePass
            // read and write of a connection's password shares.
            let protocol_str = connection.protocol_config.protocol_type().as_str();
            let lookup_key = KeePassHierarchy::build_entry_name(connection, groups);

            // Get credentials - password and key file can be used together
            let db_password = kdbx_password.as_ref();
            let key_file = kdbx_key_file.as_deref();

            // The database is named so a per-connection or per-group override
            // (#411) can be told apart from the global one in a debug log.
            tracing::debug!(
                database = %kdbx_path.display(),
                "[resolve_credentials_blocking] KeePass lookup: key='{}', has_password={}, has_key_file={}",
                lookup_key,
                db_password.is_some(),
                key_file.is_some()
            );

            match KeePassStatus::get_password_from_kdbx_with_key(
                kdbx_path,
                db_password,
                key_file,
                &lookup_key,
                None,
                secret_settings.kdbx_yubikey_slot.as_deref(),
            ) {
                Ok(Some(password)) => {
                    tracing::debug!("[resolve_credentials_blocking] Found password in KeePass");
                    let creds = if let Some(ref username) = connection.username {
                        Credentials::with_password(username, password.expose_secret())
                    } else {
                        Credentials {
                            username: None,
                            password: Some(password),
                            domain: None,
                        }
                    };
                    return Ok(CredentialResolutionResult::Resolved(creds));
                }
                // Both arms below return. Until now they logged and fell
                // through, and the fall-through was the bug: the non-KeePass
                // Vault block is skipped (wrong backend), the Inherit block is
                // skipped (wrong source), so execution reached the generic
                // resolver at the end of this function — which holds the
                // `SecretManager` *chain*, i.e. the system keyring plus the
                // encrypted file.
                //
                // So with KeePassXC selected and the database locked, the CLI
                // missing or the path wrong, a password could be read out of
                // libsecret or out of `credentials.enc` and used to log in, with
                // nothing anywhere saying the chosen database had not been
                // consulted. And a genuine miss came back as `NotNeeded`, so the
                // KeePass user did not even get the "Vault entry not found"
                // notice every other backend produces.
                //
                // Now KeePass answers the way the others do, and the two arms
                // differ the way they differ everywhere else in this function: a
                // database that could not be *read* is reported and nothing else
                // is consulted, while a database that opened and does not hold the
                // entry falls back to the encrypted file if the user left that
                // switch on — the same one line the block below ends with.
                //
                // The distinction is the whole fix. What was wrong was a *locked*
                // database serving a password out of libsecret or `credentials.enc`
                // with nothing saying the chosen database was never opened. A
                // genuine miss on an open database saying "then look where the
                // user told me to also look" is not that, and refusing it would
                // make **Also read from the encrypted file** mean one thing for
                // KeePassXC and another for every other backend.
                Ok(None) => {
                    tracing::debug!(
                        lookup_key = %lookup_key,
                        "[resolve_credentials_blocking] No password under this key in KeePass"
                    );
                    // #327-safe read-widening: when the user opted into
                    // searching from the vault root, retry the SAME lookup key
                    // against the whole database (no RustConn/ scoping) before
                    // falling through to the encrypted-file fallback. This never
                    // mutates and never touches the write path. Scoped-first,
                    // root only on a scoped miss; a no-op when the flag is off.
                    //
                    // Logged unconditionally so a "root search never ran" report
                    // (issue #353) shows the gate's value directly, instead of
                    // leaving us to infer it from the absence of a later line.
                    tracing::debug!(
                        kdbx_root_search = secret_settings.kdbx_root_search,
                        preferred_backend = ?secret_settings.preferred_backend,
                        "[resolve_credentials_blocking] scoped KeePass lookup missed; root-search gate about to be evaluated"
                    );
                    if secret_settings.kdbx_root_search {
                        match KeePassStatus::get_password_from_kdbx_root(
                            kdbx_path,
                            db_password,
                            key_file,
                            &[
                                lookup_key.as_str(),
                                connection.host.as_str(),
                                connection.name.as_str(),
                            ],
                            secret_settings.kdbx_yubikey_slot.as_deref(),
                        ) {
                            Ok(Some(password)) => {
                                tracing::debug!(
                                    "[resolve_credentials_blocking] Found password via KeePass root search"
                                );
                                let creds = if let Some(ref username) = connection.username {
                                    Credentials::with_password(username, password.expose_secret())
                                } else {
                                    Credentials {
                                        username: None,
                                        password: Some(password),
                                        domain: None,
                                    }
                                };
                                return Ok(CredentialResolutionResult::Resolved(creds));
                            }
                            Ok(None) => {
                                tracing::debug!(
                                    lookup_key = %lookup_key,
                                    "[resolve_credentials_blocking] KeePass root search also found nothing"
                                );
                            }
                            Err(e) => {
                                tracing::warn!(
                                    error = %e,
                                    "[resolve_credentials_blocking] KeePass root search could not read the database"
                                );
                            }
                        }
                    }
                    // The flat `rustconn/{name}` key, which is what
                    // `generate_store_key` yields for KeePassXC and for every
                    // other non-keyring backend — so a password saved before the
                    // switch to KeePassXC is under the key this asks for.
                    let fallback_key = generate_store_key(
                        &connection.name,
                        &connection.host,
                        &protocol_str.to_lowercase(),
                        secret_settings.preferred_backend,
                    );
                    if let Some(creds) = retrieve_from_encrypted_file_fallback(
                        &secret_settings,
                        std::slice::from_ref(&fallback_key),
                    ) {
                        tracing::debug!(
                            "[resolve_credentials_blocking] Found password in the encrypted-file fallback"
                        );
                        return Ok(CredentialResolutionResult::Resolved(creds));
                    }
                    return Ok(CredentialResolutionResult::VaultEntryMissing {
                        connection_name: connection.name.clone(),
                        lookup_key,
                    });
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        "[resolve_credentials_blocking] KeePass database could not be read"
                    );
                    return Ok(CredentialResolutionResult::BackendNotConfigured {
                        required_backend: secret_settings.preferred_backend,
                    });
                }
            }
        }

        // For Vault password source with non-KeePass backends (Bitwarden, 1Password, etc.)
        // Use dispatch_vault_op which calls auto_unlock to ensure the vault is accessible.
        if connection.password_source == PasswordSource::Vault
            && !matches!(
                secret_settings.preferred_backend,
                rustconn_core::config::SecretBackendType::KeePassXc
                    | rustconn_core::config::SecretBackendType::KdbxFile
            )
        {
            // Check if the portable encrypted file needs to be unlocked first.
            if let Some(locked) =
                Self::portable_unlock_request(&secret_settings, profile, connection.id)
            {
                tracing::debug!(
                    "[resolve_credentials_blocking] Portable passphrase unavailable for Vault source, requesting unlock"
                );
                return Ok(locked);
            }

            // A locked Bitwarden vault with no stored master password is
            // unlocked in context, not reported as an unconfigured backend.
            if let Some(locked) = Self::bitwarden_unlock_request(&secret_settings, connection.id) {
                tracing::debug!(
                    "[resolve_credentials_blocking] Bitwarden locked for Vault source, requesting unlock"
                );
                return Ok(locked);
            }

            // An entry the user chose in the vault is read directly, and only
            // it: the keys below are RustConn's own entry, which such a
            // connection does not use.
            if let Some(entry) = connection.chosen_vault_entry()
                && crate::vault_ops::lists_vault_entries(&secret_settings)
            {
                return Ok(
                    match crate::vault_ops::retrieve_vault_entry(&secret_settings, &entry.id) {
                        Ok(Some(mut creds))
                            if creds
                                .password
                                .as_ref()
                                .is_some_and(|p| !p.expose_secret().is_empty()) =>
                        {
                            // The connection's own username wins, as everywhere.
                            if connection.username.is_some() {
                                creds.username.clone_from(&connection.username);
                            }
                            CredentialResolutionResult::Resolved(creds)
                        }
                        Ok(_) => CredentialResolutionResult::VaultEntryMissing {
                            connection_name: connection.name.clone(),
                            lookup_key: entry.name.clone(),
                        },
                        Err(e) => {
                            tracing::warn!(
                                error = %e,
                                "[resolve_credentials_blocking] The chosen vault entry could not be read"
                            );
                            CredentialResolutionResult::BackendNotConfigured {
                                required_backend: secret_settings.preferred_backend,
                            }
                        }
                    },
                );
            }

            let backend_type = select_backend_for_load(&secret_settings);
            let protocol_str = connection
                .protocol_config
                .protocol_type()
                .as_str()
                .to_lowercase();

            // Look the credential up where it is written. Saving goes through
            // `generate_store_key_with_group`, which for keyring backends
            // produces `RustConn/{group_path}/{name} ({protocol})`; resolving
            // used `generate_store_key`, which passes no group and produces the
            // flat `{name} ({protocol})`. So a password saved normally was
            // searched for at a key nothing is written to any more: the lookup
            // reported "no password found", and the connection fell through to
            // the credential prompt with the secret sitting in the keyring the
            // whole time. Same defect the doc comment on
            // `generate_store_key_with_group` records for the macOS Keychain in
            // 0.19.19 — the load side of it was left behind.
            //
            // Fixing it in 0.21.0 left half of it in place, and that half is issue
            // #316: this built the group path with `connection.group_id.map(…)`,
            // which is `None` for an ungrouped connection, and `None` means the
            // *flat* key rather than the prefixed one an ungrouped connection is
            // saved under. So a grouped connection resolved and an ungrouped one
            // never did. The ungrouped decision now lives in one function.
            let hierarchical_key = generate_store_key_for_connection(
                &connection.name,
                &connection.host,
                &protocol_str,
                backend_type,
                connection.group_id,
                groups,
            );
            // Tried second so credentials written by a release that stored flat
            // keep resolving, exactly as `resolve_from_keyring_hierarchical`
            // falls back for the keyring backends it handles.
            let legacy_key = generate_store_key(
                &connection.name,
                &connection.host,
                &protocol_str,
                backend_type,
            );

            let mut lookup_keys = vec![hierarchical_key.clone()];
            if legacy_key != hierarchical_key {
                lookup_keys.push(legacy_key);
            }

            for lookup_key in &lookup_keys {
                tracing::debug!(
                    lookup_key = %lookup_key,
                    ?backend_type,
                    "[resolve_credentials_blocking] Vault (non-KeePass): resolving"
                );

                // `RetrieveFor`, not `Retrieve`: a backend searching from the
                // vault root also needs the name and host to match an entry
                // titled by either (issue #353).
                match dispatch_vault_op(
                    &secret_settings,
                    lookup_key,
                    VaultOp::RetrieveFor {
                        name: &connection.name,
                        host: &connection.host,
                    },
                ) {
                    // An entry holding an empty password is not a hit. Older
                    // releases left such entries behind under the flat key, and
                    // accepting one would end the search before the key that
                    // actually holds the secret is tried.
                    Ok(Some(creds))
                        if creds
                            .password
                            .as_ref()
                            .is_some_and(|password| !password.expose_secret().is_empty()) =>
                    {
                        tracing::debug!(
                            lookup_key = %lookup_key,
                            "[resolve_credentials_blocking] Found password in vault"
                        );
                        return Ok(CredentialResolutionResult::Resolved(creds));
                    }
                    Ok(_) => {
                        tracing::debug!(
                            lookup_key = %lookup_key,
                            "[resolve_credentials_blocking] No password under this key"
                        );
                    }
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            "[resolve_credentials_blocking] Vault lookup failed"
                        );
                        // Backend may not be properly configured
                        return Ok(CredentialResolutionResult::BackendNotConfigured {
                            required_backend: secret_settings.preferred_backend,
                        });
                    }
                }
            }

            // The selected backend answered "not here" under either key. Before
            // giving up, look where the **Also read from the encrypted file**
            // switch says to look — with the same keys, because that is where the
            // "Save to This Computer" response of the store-failure dialog wrote.
            //
            // This block is what makes that response mean anything. Without it
            // the dialog offered a destination, the toast confirmed the save, and
            // then this function queried the selected backend alone and reported
            // the password missing — the same "saved and missing at the same time"
            // the silent redirect produced, only with the user's consent on it.
            //
            // Deliberately on the miss path only. The `Err` arm above reports
            // `BackendNotConfigured` and does not come here: a store that could
            // not be read has not said the password is absent, and serving one
            // from elsewhere is what was wrong with the old KeePass fall-through.
            if let Some(creds) =
                retrieve_from_encrypted_file_fallback(&secret_settings, &lookup_keys)
            {
                tracing::debug!(
                    "[resolve_credentials_blocking] Found password in the encrypted-file fallback"
                );
                return Ok(CredentialResolutionResult::Resolved(creds));
            }

            tracing::debug!("[resolve_credentials_blocking] No password found in vault");
            // Vault entry not found — return specific result so UI can prompt.
            // The key reported is the hierarchical one, since that is where a
            // credential saved from here on will land.
            return Ok(CredentialResolutionResult::VaultEntryMissing {
                connection_name: connection.name.clone(),
                lookup_key: hierarchical_key,
            });
        }

        // For Inherit password source, traverse parent groups to find credentials
        if connection.password_source == PasswordSource::Inherit
            && kdbx_enabled
            && matches!(
                secret_settings.preferred_backend,
                rustconn_core::config::SecretBackendType::KeePassXc
                    | rustconn_core::config::SecretBackendType::KdbxFile
            )
            && let Some(ref kdbx_path) = kdbx_path
        {
            // Check if the KDBX database needs to be unlocked (#273).
            if secret_settings.kdbx_use_password && kdbx_password.is_none() {
                tracing::debug!(
                    "[resolve_credentials_blocking] KDBX password unavailable for Inherit source, requesting unlock"
                );
                return Ok(Self::locked_database_request(
                    &secret_settings,
                    profile,
                    kdbx_path,
                    connection.id,
                ));
            }

            let db_password = kdbx_password.as_ref();
            let key_file = kdbx_key_file.as_deref();

            // Traverse up the group hierarchy
            let mut current_group_id = connection.group_id;
            let mut visited = std::collections::HashSet::new();
            while let Some(group_id) = current_group_id {
                if Some(group_id) == boundary {
                    return Ok(CredentialResolutionResult::NotNeeded);
                }
                // Cycle detection
                if !visited.insert(group_id) {
                    tracing::warn!(
                        %group_id,
                        "Cycle detected in KeePass group hierarchy during Inherit resolution"
                    );
                    break;
                }

                let Some(group) = groups.iter().find(|g| g.id == group_id) else {
                    break;
                };

                // Check if this group has Vault credentials configured
                if group.password_source == Some(PasswordSource::Vault) {
                    // Use the entry NAME without the `RustConn/` root prefix:
                    // get_password_from_kdbx_with_key prepends `RustConn/` itself
                    // via candidate_entry_paths. Passing the full path from
                    // build_group_entry_path here produced a doubled
                    // `RustConn/RustConn/Groups/…` and the inherited group
                    // password was never found — the host fell back to a
                    // password prompt (issue #327, the Inherit half missed by
                    // the 0.22.0 direct-load fix).
                    let group_name = KeePassHierarchy::build_group_entry_name(group, groups);

                    tracing::debug!(
                        "[resolve_credentials_blocking] Inherit: checking group '{}' at entry '{}'",
                        group.name,
                        group_name
                    );

                    match KeePassStatus::get_password_from_kdbx_with_key(
                        kdbx_path,
                        db_password,
                        key_file,
                        &group_name,
                        None,
                        secret_settings.kdbx_yubikey_slot.as_deref(),
                    ) {
                        Ok(Some(password)) => {
                            tracing::debug!(
                                "[resolve_credentials_blocking] Found inherited password from group '{}'",
                                group.name
                            );
                            // Use group's username if connection doesn't have one
                            let username = connection
                                .username
                                .clone()
                                .or_else(|| group.username.clone());
                            let creds = if let Some(ref uname) = username {
                                Credentials::with_password(uname, password.expose_secret())
                            } else {
                                Credentials {
                                    username: None,
                                    password: Some(password),
                                    domain: None,
                                }
                            };
                            return Ok(CredentialResolutionResult::Resolved(creds));
                        }
                        Ok(None) => {
                            tracing::debug!(
                                "[resolve_credentials_blocking] No password in group '{}'",
                                group.name
                            );
                            // #327-safe read-widening for the Inherit path:
                            // retry the SAME group entry name against the whole
                            // database when the user enabled root search. Scoped
                            // group lookup first, root only on its miss; read
                            // only, never a write path; a no-op when off.
                            if secret_settings.kdbx_root_search {
                                match KeePassStatus::get_password_from_kdbx_root(
                                    kdbx_path,
                                    db_password,
                                    key_file,
                                    &[group_name.as_str()],
                                    secret_settings.kdbx_yubikey_slot.as_deref(),
                                ) {
                                    Ok(Some(password)) => {
                                        tracing::debug!(
                                            "[resolve_credentials_blocking] Found inherited password via KeePass root search for group '{}'",
                                            group.name
                                        );
                                        let username = connection
                                            .username
                                            .clone()
                                            .or_else(|| group.username.clone());
                                        let creds = if let Some(ref uname) = username {
                                            Credentials::with_password(
                                                uname,
                                                password.expose_secret(),
                                            )
                                        } else {
                                            Credentials {
                                                username: None,
                                                password: Some(password),
                                                domain: None,
                                            }
                                        };
                                        return Ok(CredentialResolutionResult::Resolved(creds));
                                    }
                                    Ok(None) => {
                                        tracing::debug!(
                                            "[resolve_credentials_blocking] KeePass root search found nothing for group '{}'",
                                            group.name
                                        );
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            "[resolve_credentials_blocking] KeePass root search error for group '{}': {}",
                                            group.name,
                                            e
                                        );
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(
                                "[resolve_credentials_blocking] KeePass error for group '{}': {}",
                                group.name,
                                e
                            );
                        }
                    }
                } else if group.password_source == Some(PasswordSource::Inherit) {
                    // Continue to parent
                    tracing::debug!(
                        "[resolve_credentials_blocking] Group '{}' also inherits, continuing to parent",
                        group.name
                    );
                }

                // Move to parent group
                current_group_id = group.parent_id;
            }

            tracing::debug!(
                "[resolve_credentials_blocking] No inherited credentials found in group hierarchy"
            );
        }

        // For Inherit password source with non-KeePass backends
        // See also: CredentialResolver::resolve_inherited_credentials() in resolver.rs
        if connection.password_source == PasswordSource::Inherit
            && !matches!(
                secret_settings.preferred_backend,
                rustconn_core::config::SecretBackendType::KeePassXc
                    | rustconn_core::config::SecretBackendType::KdbxFile
            )
        {
            let mut current_group_id = connection.group_id;
            let mut visited = std::collections::HashSet::new();

            while let Some(group_id) = current_group_id {
                if Some(group_id) == boundary {
                    return Ok(CredentialResolutionResult::NotNeeded);
                }
                if !visited.insert(group_id) {
                    tracing::warn!(
                        %group_id,
                        "Cycle detected in group hierarchy during Inherit resolution"
                    );
                    break;
                }

                let Some(group) = groups.iter().find(|g| g.id == group_id) else {
                    break;
                };

                if group.password_source == Some(PasswordSource::Vault) {
                    let group_key = group.id.to_string();

                    if let Some(locked) =
                        Self::bitwarden_unlock_request(&secret_settings, connection.id)
                    {
                        return Ok(locked);
                    }

                    tracing::debug!(
                        "[resolve_credentials_blocking] Inherit (non-KeePass): checking group '{}' with key '{}'",
                        group.name,
                        group_key
                    );

                    // The key is the group's UUID; its name rides along so a
                    // backend searching from root can match an entry titled
                    // by it, as the KeePass Inherit branch above does (#353).
                    match dispatch_vault_op(
                        &secret_settings,
                        &group_key,
                        VaultOp::RetrieveFor {
                            name: &group.name,
                            host: "",
                        },
                    ) {
                        Ok(Some(mut creds)) => {
                            tracing::debug!(
                                "[resolve_credentials_blocking] Found inherited password from group '{}'",
                                group.name
                            );
                            // Merge group overrides
                            if let Some(ref uname) = group.username {
                                creds.username = Some(uname.clone());
                            }
                            if let Some(ref dom) = group.domain {
                                creds.domain = Some(dom.clone());
                            }
                            return Ok(CredentialResolutionResult::Resolved(creds));
                        }
                        Ok(None) => {
                            tracing::debug!(
                                "[resolve_credentials_blocking] No password in group '{}'",
                                group.name
                            );
                        }
                        Err(e) => {
                            tracing::warn!(
                                "[resolve_credentials_blocking] Backend error for group '{}': {}",
                                group.name,
                                e
                            );
                        }
                    }
                } else if group.password_source == Some(PasswordSource::Inherit) {
                    tracing::debug!(
                        "[resolve_credentials_blocking] Group '{}' also inherits, continuing to parent",
                        group.name
                    );
                }

                current_group_id = group.parent_id;
            }

            tracing::debug!(
                "[resolve_credentials_blocking] No inherited credentials found in non-KeePass hierarchy"
            );
        }

        // Fall back to the standard resolver for other password sources
        let resolver = CredentialResolver::new(Arc::new(secret_manager), secret_settings);
        let connection = connection.clone();
        let groups = groups.clone();

        // Use thread-local runtime (created lazily per thread)
        // 30-second timeout prevents indefinite hangs if the backend is unresponsive
        let fallback_result = crate::async_utils::with_runtime(|rt| {
            rt.block_on(async {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    resolver.resolve_in_store(&connection, &groups, boundary),
                )
                .await
                {
                    Ok(result) => result.map_err(|e| format!("Failed to resolve credentials: {e}")),
                    Err(_) => Err("Credential resolution timed out after 30s".to_string()),
                }
            })
        })?;

        // Convert Option<Credentials> to CredentialResolutionResult
        Ok(match fallback_result {
            Ok(Some(creds)) => CredentialResolutionResult::Resolved(creds),
            Ok(None) => CredentialResolutionResult::NotNeeded,
            Err(e) => return Err(e),
        })
    }

    // ========== Settings Operations ==========

    /// Gets the current settings
    pub const fn settings(&self) -> &AppSettings {
        &self.settings
    }

    /// Returns the shared folder connection tracker for task conditional execution
    pub fn folder_tracker(&self) -> &Arc<std::sync::Mutex<FolderConnectionTracker>> {
        &self.folder_tracker
    }

    /// Returns `true` (once) if the KeePass keyring load at startup failed.
    ///
    /// After the first call the flag is cleared, so the toast is shown only once.
    pub fn take_kdbx_keyring_failed(&mut self) -> bool {
        std::mem::take(&mut self.kdbx_keyring_failed)
    }

    /// Takes the keyring reads startup still has to do, once.
    pub fn take_startup_keyring_jobs(&mut self) -> StartupKeyringJobs {
        std::mem::take(&mut self.keyring_jobs)
    }

    /// Applies the startup keyring reads, rebuilds the secret manager when they
    /// filled anything, and opens the gate that credential lookups wait on.
    ///
    /// Secrets set meanwhile (Settings, an unlock dialog) are kept, and only
    /// the backends configured now are filled ([`startup_secrets::KeyringSecrets::apply`]).
    pub fn finish_startup_keyring(&mut self, loaded: startup_secrets::KeyringSecrets) {
        self.kdbx_keyring_failed |= loaded.kdbx_failed;
        if loaded.apply(&mut self.settings.secrets) {
            self.secret_manager
                .rebuild_from_settings(&self.settings.secrets);
            // A connect made before the keyring answered may have found a secret
            // global variable unreadable; with the passphrases in, ask again.
            crate::vault_ops::forget_global_secret_misses();
        }
        self.keyring_gate.open(Some(StartupSnapshot {
            secrets: self.settings.secrets.clone(),
            manager: self.secret_manager.clone(),
        }));
    }

    /// True when a connect to `connection` must first wait for the startup
    /// keyring reads: they are still running and the launch will look up a
    /// jump host's password. That lookup runs on the GTK thread and cannot
    /// wait itself, so the connect goes through the gated worker path first.
    #[must_use]
    pub fn connect_waits_for_startup_keyring(&self, connection: &Connection) -> bool {
        needs_startup_keyring_wait(
            self.keyring_gate.get().is_none(),
            connection,
            &self.list_groups_owned(),
            &self.settings.network,
        )
    }

    /// Takes what startup found wrong with the config files, once.
    ///
    /// The main window shows it in a banner; a second call returns `None`, as
    /// with [`Self::take_kdbx_keyring_failed`].
    pub fn take_config_file_notice(&mut self) -> Option<ConfigFileNotice> {
        self.config_file_notice.take()
    }

    /// Gets mutable reference to settings for in-place modifications
    ///
    /// Note: After modifying, call `save_settings()` to persist changes.
    pub fn settings_mut(&mut self) -> &mut AppSettings {
        &mut self.settings
    }

    /// Stores the verified password only in the backend that requested it.
    pub fn unlock_kdbx_profile(
        &mut self,
        profile: Option<uuid::Uuid>,
        password: SecretString,
    ) -> bool {
        let Some(secrets) = self.settings.secrets.exact_profile_mut(profile) else {
            return false;
        };
        secrets.kdbx_password = Some(password);
        crate::vault_ops::forget_global_secret_misses();
        true
    }

    /// Unlocks the exact portable profile, including its live default backend when applicable.
    pub fn unlock_portable_profile(
        &mut self,
        profile: Option<uuid::Uuid>,
        passphrase: SecretString,
    ) -> bool {
        if profile.is_none() {
            self.unlock_portable_store(passphrase);
        } else if let Some(secrets) = self.settings.secrets.exact_profile_mut(profile) {
            secrets.portable_passphrase = Some(passphrase);
        } else {
            return false;
        }
        true
    }

    /// Records a verified portable-store passphrase for the rest of the session.
    ///
    /// Both destinations are required. The settings field is what the GUI's own
    /// credential paths read and what the "Save passphrase" choice persists from;
    /// the secret manager holds the live backend, and nothing would otherwise
    /// hand it the passphrase — `rebuild_from_settings` only runs when
    /// `SecretSettings` compares unequal, and the runtime passphrase is
    /// deliberately excluded from that comparison. Updating one and not the other
    /// is why unlocking appeared to succeed and the next lookup still failed.
    pub fn unlock_portable_store(&mut self, passphrase: secrecy::SecretString) {
        self.settings.secrets.portable_passphrase = Some(passphrase.clone());
        if !self.secret_manager.set_portable_passphrase(passphrase) {
            tracing::debug!(
                "Portable passphrase stored in settings; no portable backend is configured"
            );
        }
        // A secret global variable the locked store could not answer is asked again.
        crate::vault_ops::forget_global_secret_misses();
    }

    /// Reports whether the portable credential store is unlocked this session.
    ///
    /// `false` also when no portable backend is configured, which reads as "no
    /// unlock needed" — callers should only consult this when the portable
    /// backend is the preferred one.
    #[must_use]
    pub fn portable_store_unlocked(&self) -> bool {
        self.secret_manager.portable_unlocked()
    }

    /// Takes the local-encryption failures recorded by the last settings save.
    ///
    /// Draining is deliberate: the failure is reported once, on the save that
    /// produced it, and a later unrelated save must not repeat a stale warning.
    pub fn take_persistence_failures(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.persistence_failures)
    }

    /// Locks the portable credential store, dropping the session passphrase.
    ///
    /// Clears both copies the unlock set — the settings field the GUI reads and
    /// the live backend's own passphrase and cached data key — so the next
    /// credential lookup prompts again. Used by the explicit lock action and on
    /// shutdown; without a caller the passphrase simply lived for the whole
    /// process, which is the one thing a "remember for this session only" choice
    /// is supposed to bound.
    pub fn lock_portable_store(&mut self) {
        self.settings.secrets.portable_passphrase = None;
        // Synchronously, so this is complete even when called from the window's
        // close handler: once `lock_portable` returns, neither the passphrase nor
        // the derived key is left in memory.
        self.secret_manager.lock_portable();

        // Clearing the credential cache needs the cache's async lock, so it is
        // spawned. On the shutdown path the main loop can stop before this future
        // runs — which is exactly why the part that matters is the synchronous
        // call above. The cache is behind an `Arc`, so the clone clears the same
        // map.
        let manager = self.secret_manager.clone();
        gtk4::glib::spawn_future_local(async move {
            manager.clear_cache().await;
        });
    }

    /// Saves current settings to disk
    ///
    /// # Errors
    ///
    /// Returns an error if settings cannot be saved.
    pub fn save_settings(&self) -> Result<(), String> {
        self.config_manager
            .save_settings(&self.settings)
            .map_err(|e| format!("Failed to save settings: {e}"))?;
        // Everything in memory is on disk now, so a queued request is moot.
        self.settings_dirty.set(false);
        Ok(())
    }

    /// Installs the sender that wakes the debounced settings flusher in
    /// `app.rs`. Until installed, `request_settings_save` saves immediately.
    pub fn set_settings_dirty_sender(&mut self, sender: async_channel::Sender<()>) {
        self.settings_dirty_tx = Some(sender);
    }

    /// Asks for the settings to be saved soon.
    ///
    /// For frequent, low-value changes (search history): a save costs an
    /// fsync on the GTK thread, so with a flusher installed this only wakes it
    /// and a burst becomes one write. Without a flusher it saves immediately,
    /// as `mark_history_dirty` does. Does not touch Simple Sync state;
    /// `update_settings` stays the only place that marks it.
    pub fn request_settings_save(&self) {
        self.settings_dirty.set(true);
        if let Some(tx) = &self.settings_dirty_tx {
            let _ = tx.try_send(());
        } else if let Err(e) = self.save_settings() {
            tracing::warn!(%e, "Failed to save settings");
        }
    }

    /// Saves the settings if `request_settings_save` queued a change
    /// (flusher tick and shutdown path).
    pub(crate) fn flush_settings_if_dirty(&self) {
        if self.settings_dirty.get()
            && let Err(e) = self.save_settings()
        {
            tracing::error!(%e, "Failed to flush settings");
        }
    }

    /// Records a search query in the history and queues a save, only when the
    /// list changed (re-running the query that is already first changes nothing).
    pub fn record_search_query(&mut self, query: &str) {
        let before = self.settings.ui.search_history.clone();
        self.settings.ui.add_search_history(query);
        if self.settings.ui.search_history != before {
            self.request_settings_save();
        }
    }

    /// Updates and saves settings
    pub fn update_settings(&mut self, mut settings: AppSettings) -> Result<(), String> {
        // Turn each backend's storage choice into what actually lands on disk.
        // "System keyring" makes the keyring the persistence layer, so an
        // encrypted blob would duplicate the secret on disk against the user's
        // explicit choice — the runtime password is kept in memory only and
        // written to the keyring by the Settings dialog (issue #272). Until
        // 0.19.19 only KDBX honoured that; the rule now lives in one pure,
        // test-covered method so it stays symmetric across all five backends.
        // A backend whose local encryption failed is recorded rather than
        // ignored: the user asked for the secret to be remembered, and for the
        // portable store that secret is the key to every credential in the file.
        // "Don't save" clears the portable passphrase so it never reaches disk,
        // but the user just typed it to open the file: keep it for this session,
        // as the unlock dialog does. Without this the Settings page created or
        // checked the file and the first connection still asked for it.
        let entered_portable_passphrase = settings.secrets.portable_passphrase.clone();
        self.persistence_failures = settings.secrets.apply_storage_persistence();

        self.config_manager
            .save_settings(&settings)
            .map_err(|e| format!("Failed to save settings: {e}"))?;

        // Preserve runtime-only secret fields (#[serde(skip)]) that the
        // Settings dialog does not collect (password entries are intentionally
        // left blank for security). Without this, closing the dialog would
        // wipe the in-memory passwords loaded at startup, breaking vault
        // access until restart (issue #259).
        if settings.secrets.kdbx_password.is_none() {
            settings.secrets.kdbx_password = self.settings.secrets.kdbx_password.clone();
        }
        if settings.secrets.bitwarden_password.is_none() {
            settings.secrets.bitwarden_password = self.settings.secrets.bitwarden_password.clone();
        }
        if settings.secrets.bitwarden_client_id.is_none() {
            settings.secrets.bitwarden_client_id =
                self.settings.secrets.bitwarden_client_id.clone();
        }
        if settings.secrets.bitwarden_client_secret.is_none() {
            settings.secrets.bitwarden_client_secret =
                self.settings.secrets.bitwarden_client_secret.clone();
        }
        if settings.secrets.onepassword_service_account_token.is_none() {
            settings.secrets.onepassword_service_account_token = self
                .settings
                .secrets
                .onepassword_service_account_token
                .clone();
        }
        if settings.secrets.passbolt_passphrase.is_none() {
            settings.secrets.passbolt_passphrase =
                self.settings.secrets.passbolt_passphrase.clone();
        }
        // The portable passphrase is the one runtime secret that can also arrive
        // from outside the Settings dialog: `unlock_portable_store` records it
        // when a connection prompts for it mid-session. Under the default
        // "Don't save" choice the dialog collects `None` for it, so without this
        // line pressing Save re-locked the session — the GUI prompted again on
        // the next connection while the manager's backend was still unlocked and
        // would have answered.
        if settings.secrets.portable_passphrase.is_none() {
            settings.secrets.portable_passphrase = entered_portable_passphrase
                .or_else(|| self.settings.secrets.portable_passphrase.clone());
        }
        // A passphrase new to this session must reach the live backend too.
        // The rebuild below hands it over only when the secret settings differ,
        // and the runtime passphrase is excluded from that comparison.
        let newly_unlocked = self.settings.secrets.portable_passphrase.is_none()
            && settings.secrets.portable_passphrase.is_some();
        // The same for each backend profile.
        settings
            .secrets
            .restore_runtime_secrets(&self.settings.secrets);

        // Runtime-only secret restoration happens *before* the rebuild below,
        // not after. `rebuild_from_settings` hands the portable passphrase to the
        // new backend, so restoring it afterwards left the rebuilt backend locked
        // while `settings.secrets.portable_passphrase` said otherwise: the next
        // connection prompted for a passphrase the session already had.
        // Rebuild secret manager backends if secret settings changed
        if self.settings.secrets != settings.secrets {
            // A change to the *preferred backend* (not merely a read-only or
            // root-search toggle) must drop the process-global unlock marks the
            // rebuild leaves behind: a stale Bitwarden session key would keep
            // answering the fast path, and a cached global secret resolved from
            // the old backend would be served for up to its TTL. Compared before
            // the rebuild, and gated on the backend identity so an unrelated
            // toggle does not re-lock an unlocked session (a speed regression).
            let preferred_changed =
                self.settings.secrets.preferred_backend != settings.secrets.preferred_backend;
            self.secret_manager.rebuild_from_settings(&settings.secrets);
            if preferred_changed {
                rustconn_core::secret::clear_bitwarden_session_state();
                crate::vault_ops::invalidate_global_secret_cache();
            }
            // A `bw serve` child holds the unlocked vault in its memory, so it
            // stops as soon as the saved settings stop asking for it, not at the
            // next unlock: "Keep the CLI running" saved off, or a backend other
            // than Bitwarden preferred. Saved on with Bitwarden preferred, the
            // toggle is still applied by the next unlock (`auto_unlock`).
            if !rustconn_core::secret::keeps_bitwarden_cli_running(&settings.secrets) {
                rustconn_core::secret::set_serve_preferred(false);
            }
        }

        if newly_unlocked && let Some(passphrase) = settings.secrets.portable_passphrase.clone() {
            self.secret_manager.set_portable_passphrase(passphrase);
            crate::vault_ops::forget_global_secret_misses();
        }

        // Keep the sync manager's settings copy in step (sync_dir, device
        // identity, retention, simple_sync toggle) so Simple/Group Sync use
        // the current configuration without an app restart.
        if self.settings.sync != settings.sync {
            self.sync_manager.set_settings(settings.sync.clone());
        }

        // Simple Sync: a change to the (non-secret) global variables must be
        // republished. Compared against the still-current `self.settings`.
        if self.settings.global_variables != settings.global_variables {
            self.mark_simple_sync_dirty();
        }

        rustconn_core::sftp::set_global_agent_socket(settings.ssh_agent_socket.as_deref());
        self.settings = settings;
        Ok(())
    }

    /// Gets the config manager
    pub const fn config_manager(&self) -> &ConfigManager {
        &self.config_manager
    }

    /// Updates the expanded groups in settings and saves
    pub fn update_expanded_groups(
        &mut self,
        expanded: std::collections::HashSet<uuid::Uuid>,
    ) -> Result<(), String> {
        self.settings.ui.expanded_groups = expanded;
        self.config_manager
            .save_settings(&self.settings)
            .map_err(|e| format!("Failed to save settings: {e}"))
    }

    /// Gets the expanded groups from settings
    #[must_use]
    pub fn expanded_groups(&self) -> &std::collections::HashSet<uuid::Uuid> {
        &self.settings.ui.expanded_groups
    }

    /// Directory that holds the configuration files.
    #[must_use]
    pub fn config_dir(&self) -> std::path::PathBuf {
        self.config_manager.config_dir().to_path_buf()
    }

    /// Gets the connection manager
    pub fn connection_manager(&mut self) -> &mut ConnectionManager {
        &mut self.connection_manager
    }

    // ========== Cluster Operations ==========
}

/// Whether a password source warrants a vault lookup on a cache miss.
///
/// `None` (SSH key / agent / no password) and `Prompt` (asked interactively)
/// never read the vault, so a reconnect on such a connection must not pay the
/// blocking backend call. Every other source — `Vault`, `Variable`, `Inherit`,
/// `Script` — resolves through the backend and so is worth the lookup.
pub(crate) fn password_source_needs_resolution(source: &PasswordSource) -> bool {
    !matches!(source, PasswordSource::None | PasswordSource::Prompt)
}

/// The connection's own user name when it overrides a stored one: non-empty
/// after trimming, and only for a `Vault` password. A stored credential keeps
/// the name it was saved with, so an edit on the connection must win.
fn own_vault_username<'a>(
    conn_username: Option<&'a str>,
    source: &PasswordSource,
) -> Option<&'a str> {
    conn_username
        .map(str::trim)
        .filter(|u| !u.is_empty() && *source == PasswordSource::Vault)
}

/// Whether a stored user name (possibly `DOMAIN\user`) names `own`.
fn is_same_user(stored: &str, own: &str) -> bool {
    let user = rustconn_core::secret::split_down_level(stored)
        .map_or_else(|| stored.trim().to_string(), |(_, user)| user);
    user.eq_ignore_ascii_case(own)
}

/// Applies the connection's identity to a session-cache entry, the cache-side
/// twin of [`AppState::apply_vault_identity`].
///
/// The cache keeps the name the last connect used. When the connection now
/// carries a different name of its own (see [`own_vault_username`]), that name
/// wins, and the cached domain, which belonged to the other user, is replaced
/// by the connection's own (empty when it has none). The password is kept.
fn reconcile_cached_identity(
    conn_username: Option<&str>,
    conn_domain: Option<&str>,
    source: &PasswordSource,
    mut cached: CachedCredentials,
) -> CachedCredentials {
    let Some(own) = own_vault_username(conn_username, source) else {
        return cached;
    };
    if cached.username.trim().is_empty() {
        // A password-only entry: the connection supplies the name.
        cached.username = own.to_string();
    } else if !is_same_user(&cached.username, own) {
        cached.username = own.to_string();
        cached.domain = conn_domain.map(str::trim).unwrap_or_default().to_string();
    }
    cached
}

/// Copies a config file startup could not parse aside before falling back to defaults.
///
/// Only a [`rustconn_core::ConfigError::Deserialize`] is copied: the file was
/// read but not understood — a newer RustConn's value or a bad hand edit — and
/// the default that replaces it in memory is what the next routine save writes
/// back. Any other failure is logged and left alone. Returns where the copy is.
fn keep_unreadable_file(
    config_manager: &ConfigManager,
    file_name: &str,
    error: &rustconn_core::ConfigError,
) -> Option<std::path::PathBuf> {
    if !matches!(error, rustconn_core::ConfigError::Deserialize(_)) {
        tracing::warn!(
            file = file_name,
            error = %error,
            "Config file could not be loaded; using defaults"
        );
        return None;
    }
    // The parse message quotes the offending line, which can be a host name or
    // an encrypted credential, so it stays below the default log level.
    tracing::debug!(file = file_name, error = %error, "Config file parse error");
    match config_manager.quarantine_unreadable(file_name) {
        Ok(kept) => {
            tracing::warn!(
                file = file_name,
                kept_as = %kept.display(),
                "Config file could not be parsed; kept a copy and using defaults"
            );
            Some(kept)
        }
        Err(e) => {
            tracing::warn!(
                file = file_name,
                error = %e,
                "Config file could not be parsed or copied aside; using defaults"
            );
            None
        }
    }
}

/// Shared application state type
pub type SharedAppState = Rc<RefCell<AppState>>;

/// Runs [`AppState::forget_all_cached_credentials`], waiting for the next idle
/// when the state is borrowed. Called when App Lock engages.
pub fn forget_all_cached_credentials(state: &SharedAppState) {
    if let Ok(mut state_mut) = state.try_borrow_mut() {
        state_mut.forget_all_cached_credentials();
        return;
    }
    let state = state.clone();
    gtk4::glib::idle_add_local_once(move || {
        if let Ok(mut state_mut) = state.try_borrow_mut() {
            state_mut.forget_all_cached_credentials();
        } else {
            tracing::warn!("Application state busy; cached credentials are kept until they expire");
        }
    });
}

/// Runs [`AppState::forget_cached_credentials`] from a session callback.
///
/// A failure is reported from inside widget callbacks, which can run while
/// the code that started the connection still holds the state. Then the
/// forgetting waits for the next idle, which is still long before the user can
/// try again, instead of being skipped.
pub fn forget_cached_credentials(state: &SharedAppState, connection_id: Uuid) {
    if let Ok(mut state_mut) = state.try_borrow_mut() {
        state_mut.forget_cached_credentials(connection_id);
        return;
    }
    let state = state.clone();
    gtk4::glib::idle_add_local_once(move || {
        if let Ok(mut state_mut) = state.try_borrow_mut() {
            state_mut.forget_cached_credentials(connection_id);
        } else {
            tracing::warn!(
                %connection_id,
                "Application state busy; cached credentials are kept until they expire"
            );
        }
    });
}

/// Resolves a connection's credentials off the GTK main thread and keeps a
/// usable answer in the session cache.
///
/// Every GUI read of a saved connection's credentials goes through here
/// (Connect, Copy Password, Copy Username), so a second read within
/// [`DEFAULT_CREDENTIAL_TTL_SECONDS`] can be served from the cache instead of
/// asking the vault again — a Bitwarden lookup costs seconds. Before, only the
/// connect branches cached, so a Copy followed by a Connect, or two Copies,
/// each paid for a full vault lookup. What is cached is decided by
/// [`cacheable_credentials`]. Callers still check the cache first themselves;
/// this only fills it.
///
/// The editor's "Test credential resolution" button does not come through
/// here on purpose: it exists to ask the vault. A refused connection still
/// drops the entry through [`forget_cached_credentials`] (issue #351).
///
/// The cache is written on the main thread before `callback` runs, so a
/// connect handler that caches by its own rule still has the last word.
pub fn resolve_credentials_gtk<F>(state: &SharedAppState, connection_id: Uuid, callback: F)
where
    F: FnOnce(Result<rustconn_core::sync::CredentialResolutionResult, String>) + 'static,
{
    let Ok(state_ref) = state.try_borrow() else {
        callback(Err("Application state is busy".to_string()));
        return;
    };
    let protocol = state_ref
        .get_connection(connection_id)
        .map(|c| c.protocol_config.protocol_type());
    let state_weak = Rc::downgrade(state);
    state_ref.spawn_credential_resolution(connection_id, move |result| {
        if let Ok(rustconn_core::sync::CredentialResolutionResult::Resolved(creds)) = &result
            && let Some(protocol) = protocol
            && let Some(state) = state_weak.upgrade()
        {
            cache_resolved_credentials(&state, connection_id, protocol, creds);
            // A Resolved result from the Bitwarden backend means the vault is now
            // unlocked; the "vault is locked" launch banner would otherwise stay
            // up until a Settings save. Re-probe so it clears. Gated to Bitwarden
            // because the other backends do not show that unlock-at-connect
            // banner and the probe spawns `bw` children.
            if state.try_borrow().is_ok_and(|s| {
                s.settings().secrets.preferred_backend
                    == rustconn_core::config::SecretBackendType::Bitwarden
            }) {
                crate::app::recheck_secret_backend_on_active_window();
            }
        }
        callback(result);
    });
}

/// One vault read of a [`warm_connection_passwords`] run.
struct PasswordWarmupJob {
    id: Uuid,
    username: String,
    ctx: CredentialResolutionContext,
}

/// Fills the session credential cache for `ids` from the vault, off the GTK
/// thread, then runs `then` on it.
///
/// Ids whose password is cached, whose source needs no lookup, or that no
/// longer exist are skipped; when nothing is left (the common case: a warm
/// cache, or key and agent logins) `then` runs at once, before this returns.
/// Otherwise the window keeps painting while the vault is read and `then` runs
/// when the worker finishes. A failed read leaves the cache empty; the launch
/// then takes the prompt path, as it did when the vault read failed on the GTK
/// thread. Read the result with [`AppState::cached_connection_password`].
///
/// No `AppState` borrow is held while the worker runs. When the state is busy
/// the warm-up is skipped and `then` runs at once.
pub fn warm_connection_passwords<F>(state: &SharedAppState, ids: &[Uuid], then: F)
where
    F: FnOnce() + 'static,
{
    use secrecy::ExposeSecret;

    let jobs: Vec<PasswordWarmupJob> = state
        .try_borrow()
        .map(|s| {
            ids.iter()
                .filter_map(|id| s.password_warmup_job(*id))
                .collect()
        })
        .unwrap_or_default();
    if jobs.is_empty() {
        then();
        return;
    }
    let state = Rc::downgrade(state);
    crate::utils::spawn_blocking_with_callback(
        move || {
            jobs.into_iter()
                .filter_map(|job| {
                    let password = AppState::resolve_password_blocking(job.ctx)?;
                    Some((job.id, job.username, password))
                })
                .collect::<Vec<_>>()
        },
        move |resolved| {
            if let Some(state) = state.upgrade()
                && let Ok(mut state) = state.try_borrow_mut()
            {
                for (id, username, password) in &resolved {
                    // An entry cached meanwhile (a connect finished first) wins.
                    if state.cached_connection_password(*id).is_none() {
                        state.cache_credentials(*id, username, password.expose_secret(), "");
                    }
                }
            }
            then();
        },
    );
}

/// The decision behind [`AppState::connect_waits_for_startup_keyring`]: the
/// keyring reads are `pending` and the launch reaches a jump host saved as a
/// connection (only those carry a vault password; free-text hops do not).
fn needs_startup_keyring_wait(
    pending: bool,
    connection: &Connection,
    groups: &[ConnectionGroup],
    network: &rustconn_core::config::NetworkSettings,
) -> bool {
    pending
        && rustconn_core::connection::jump_chain::routes_through_jump_host(connection)
        && rustconn_core::connection::ssh_inheritance::resolve_ssh_jump_host_id(
            connection, groups, network,
        )
        .is_some()
}

/// Runs `proceed` on the main loop once the startup keyring reads are done,
/// when `wait` is set and they are still running; otherwise runs it now.
///
/// The wait happens on a worker thread (bounded by `KEYRING_WAIT`), so the GTK
/// thread is never blocked. After a timeout `proceed` runs anyway, as the
/// credential path does.
pub fn run_after_startup_keyring<F>(state: &SharedAppState, wait: bool, proceed: F)
where
    F: FnOnce() + 'static,
{
    let gate = wait
        .then(|| state.try_borrow().ok().map(|s| Arc::clone(&s.keyring_gate)))
        .flatten()
        .filter(|g| g.get().is_none());
    let Some(gate) = gate else {
        proceed();
        return;
    };
    crate::utils::spawn_blocking_with_callback(
        move || {
            if gate.wait(KEYRING_WAIT).is_none() {
                tracing::warn!(
                    "startup keyring reads did not finish in time; connecting without them"
                );
            }
        },
        move |()| proceed(),
    );
}

/// Stores a resolved credential in the session cache when
/// [`cacheable_credentials`] allows it.
///
/// For read paths outside [`resolve_credentials_gtk`] that produce the same
/// answer a connect would (the editor's "Load password from vault" on an
/// unedited connection). A busy state skips the write: the next read goes to
/// the vault, which is the behaviour before this cache existed, not a fault.
pub fn cache_resolved_credentials(
    state: &SharedAppState,
    connection_id: Uuid,
    protocol: rustconn_core::models::ProtocolType,
    creds: &rustconn_core::models::Credentials,
) {
    let Some((username, password, domain)) = cacheable_credentials(protocol, creds) else {
        tracing::debug!(
            %connection_id,
            ?protocol,
            "Resolved credentials not cached: no password, or no user name for a protocol that needs one"
        );
        return;
    };
    if let Ok(mut state_mut) = state.try_borrow_mut() {
        state_mut.cache_credentials(connection_id, username, password, domain);
    } else {
        tracing::debug!(
            %connection_id,
            "Application state busy; resolved credentials not cached"
        );
    }
}

/// What a resolved credential leaves in the session cache: `(username,
/// password, domain)`, or `None` when it must not be cached.
///
/// - No password, or an empty one: nothing worth replaying.
/// - RDP and Web without a user name: not cached. Both sign in as a user, and
///   the connect fast path replays a cache entry as-is, so a cached
///   password-only answer would launch with an empty login instead of asking
///   for one. This is the rule their connect branches already apply.
/// - Every other protocol: a password-only answer is cached with an empty
///   user name — a Custom Command resolving `${password}` or a VNC login
///   needs nothing else, which is the SSH-family connect rule (issue #151).
fn cacheable_credentials(
    protocol: rustconn_core::models::ProtocolType,
    creds: &rustconn_core::models::Credentials,
) -> Option<(&str, &str, &str)> {
    use rustconn_core::models::ProtocolType;

    let password = creds.expose_password().filter(|p| !p.is_empty())?;
    let username = creds.username.as_deref().unwrap_or_default();
    if matches!(protocol, ProtocolType::Rdp | ProtocolType::Web) && username.trim().is_empty() {
        return None;
    }
    Some((
        username,
        password,
        creds.domain.as_deref().unwrap_or_default(),
    ))
}

/// Safe read access to `SharedAppState`, preventing borrow panics from
/// leaking across callback boundaries.
pub fn with_state<R>(state: &SharedAppState, f: impl FnOnce(&AppState) -> R) -> R {
    f(&state.borrow())
}

/// Safe read access that returns `None` if the state is already mutably borrowed.
pub fn try_with_state<R>(state: &SharedAppState, f: impl FnOnce(&AppState) -> R) -> Option<R> {
    state.try_borrow().ok().map(|s| f(&s))
}

/// Safe write access to `SharedAppState`.
pub fn with_state_mut<R>(state: &SharedAppState, f: impl FnOnce(&mut AppState) -> R) -> R {
    f(&mut state.borrow_mut())
}

/// Safe write access that returns `None` if the state is already borrowed.
pub fn try_with_state_mut<R>(
    state: &SharedAppState,
    f: impl FnOnce(&mut AppState) -> R,
) -> Option<R> {
    state.try_borrow_mut().ok().map(|mut s| f(&mut s))
}

/// Creates a new shared application state
pub fn create_shared_state() -> Result<SharedAppState, String> {
    AppState::new().map(|state| Rc::new(RefCell::new(state)))
}

// Vault credential operations — extracted to reduce module complexity.
// Re-exported here so all `crate::state::` paths continue to work.
pub use crate::vault_ops::*;

#[cfg(test)]
mod credential_cache_tests {
    use secrecy::{ExposeSecret, SecretString};
    use uuid::Uuid;

    use super::{CachedCredentials, CredentialCache, DEFAULT_CREDENTIAL_TTL_SECONDS};

    fn creds(password: &str) -> CachedCredentials {
        CachedCredentials::new(
            "user".to_string(),
            SecretString::from(password.to_string()),
            String::new(),
        )
    }

    /// Issue #351: after a refused sign-in the next attempt must miss the cache
    /// and read the vault, so the entry has to go, and only that one.
    #[test]
    fn a_forgotten_connection_misses_the_cache_and_others_keep_theirs() {
        let mut cache = CredentialCache::default();
        let refused = Uuid::new_v4();
        let other = Uuid::new_v4();
        cache.insert(refused, creds("wrong"));
        cache.insert(other, creds("right"));

        assert!(cache.forget(refused));

        assert!(cache.get(refused).is_none());
        let kept = cache.get(other).expect("an unrelated entry survives");
        assert_eq!(kept.password.expose_secret(), "right");
    }

    #[test]
    fn clearing_the_cache_drops_every_entry() {
        let mut cache = CredentialCache::default();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        cache.insert(a, creds("one"));
        cache.insert(b, creds("two"));

        assert_eq!(cache.clear(), 2);

        assert!(cache.get(a).is_none() && cache.get(b).is_none());
        assert_eq!(cache.clear(), 0);
    }

    #[test]
    fn forgetting_a_connection_with_no_entry_reports_nothing_removed() {
        let mut cache = CredentialCache::default();
        assert!(!cache.forget(Uuid::new_v4()));
    }

    /// WHEN an entry is fresh THEN the cache SHALL CONTINUE TO serve it, and
    /// WHEN it is past its TTL THEN it SHALL CONTINUE TO be treated as absent.
    #[test]
    fn a_fresh_entry_is_served_and_an_expired_one_is_not() {
        let mut cache = CredentialCache::default();
        let fresh = Uuid::new_v4();
        let stale = Uuid::new_v4();
        cache.insert(fresh, creds("fresh"));
        let mut old = creds("stale");
        let age = i64::try_from(DEFAULT_CREDENTIAL_TTL_SECONDS).expect("the TTL fits in i64") + 1;
        old.cached_at = chrono::Utc::now() - chrono::Duration::seconds(age);
        cache.insert(stale, old);

        assert!(cache.get(fresh).is_some());
        assert!(cache.get(stale).is_none());
    }

    /// An expired password must not linger in memory: the next insert, for any
    /// connection, drops it, and leaves fresh entries alone.
    #[test]
    fn an_insert_drops_every_expired_entry() {
        let mut cache = CredentialCache::default();
        let fresh = Uuid::new_v4();
        let stale = Uuid::new_v4();
        cache.insert(fresh, creds("fresh"));
        let mut old = creds("stale");
        let age = i64::try_from(DEFAULT_CREDENTIAL_TTL_SECONDS).expect("the TTL fits in i64") + 1;
        old.cached_at = chrono::Utc::now() - chrono::Duration::seconds(age);
        cache.insert(stale, old);
        assert!(cache.0.contains_key(&stale));

        cache.insert(Uuid::new_v4(), creds("new"));

        assert!(!cache.0.contains_key(&stale), "expired entry still held");
        assert!(cache.get(fresh).is_some());
        assert_eq!(cache.0.len(), 2);
    }
}

#[cfg(test)]
mod cacheable_credentials_tests {
    use rustconn_core::models::{Credentials, ProtocolType};
    use secrecy::SecretString;

    use super::cacheable_credentials;

    fn resolved(
        username: Option<&str>,
        password: Option<&str>,
        domain: Option<&str>,
    ) -> Credentials {
        Credentials {
            username: username.map(str::to_string),
            password: password.map(|p| SecretString::from(p.to_string())),
            domain: domain.map(str::to_string),
        }
    }

    const ALL_PROTOCOLS: [ProtocolType; 12] = [
        ProtocolType::Ssh,
        ProtocolType::Rdp,
        ProtocolType::Vnc,
        ProtocolType::Spice,
        ProtocolType::Telnet,
        ProtocolType::ZeroTrust,
        ProtocolType::Serial,
        ProtocolType::Sftp,
        ProtocolType::Kubernetes,
        ProtocolType::Mosh,
        ProtocolType::Web,
        ProtocolType::WinRm,
    ];

    /// A full answer is cached for every protocol, domain included.
    #[test]
    fn a_full_answer_is_cached_for_every_protocol() {
        let creds = resolved(Some("admin"), Some("pw"), Some("CORP"));
        for protocol in ALL_PROTOCOLS {
            assert_eq!(
                cacheable_credentials(protocol, &creds),
                Some(("admin", "pw", "CORP")),
                "{protocol:?}"
            );
        }
    }

    /// No password, or an empty one, is never cached: there is nothing to
    /// replay, and Copy Password would only report an empty cached password.
    #[test]
    fn an_answer_without_a_password_is_never_cached() {
        for protocol in ALL_PROTOCOLS {
            assert_eq!(
                cacheable_credentials(protocol, &resolved(Some("admin"), None, None)),
                None
            );
            assert_eq!(
                cacheable_credentials(protocol, &resolved(Some("admin"), Some(""), None)),
                None
            );
        }
    }

    /// The partial-result rule: RDP and Web need a user name, because the
    /// connect fast path would replay a password-only entry as an empty login;
    /// everything else caches a password-only answer (issue #151).
    #[test]
    fn a_password_only_answer_is_cached_except_for_rdp_and_web() {
        for username in [None, Some(""), Some("  ")] {
            let creds = resolved(username, Some("pw"), None);
            for protocol in ALL_PROTOCOLS {
                let cached = cacheable_credentials(protocol, &creds);
                if matches!(protocol, ProtocolType::Rdp | ProtocolType::Web) {
                    assert_eq!(cached, None, "{protocol:?} with user name {username:?}");
                } else {
                    assert_eq!(
                        cached.map(|(_, password, _)| password),
                        Some("pw"),
                        "{protocol:?} with user name {username:?}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::password_source_needs_resolution;
    use rustconn_core::models::PasswordSource;
    use std::sync::Arc;

    // Root cause of issue #330: the reconnect path read the target password
    // from the session cache only. When the cache is empty (expired past the
    // TTL), a Vault-sourced connection must fall back to a vault lookup — the
    // predicate that gates that lookup must say "yes" for every source that
    // reads a backend.
    #[test]
    fn vault_backed_sources_need_resolution_on_cache_miss() {
        assert!(password_source_needs_resolution(&PasswordSource::Vault));
        assert!(password_source_needs_resolution(&PasswordSource::Variable(
            "SECRET".to_string()
        )));
        assert!(password_source_needs_resolution(&PasswordSource::Inherit));
        assert!(password_source_needs_resolution(&PasswordSource::Script(
            "op read".to_string()
        )));
    }

    // SHALL CONTINUE TO: a key/agent connection (None) and an interactively
    // prompted one (Prompt) never read the vault, so a reconnect on them must
    // not trigger a blocking backend call — the predicate must say "no" so the
    // fast path is preserved and no latency is added.
    #[test]
    fn keyless_and_prompt_sources_skip_resolution() {
        assert!(!password_source_needs_resolution(&PasswordSource::None));
        assert!(!password_source_needs_resolution(&PasswordSource::Prompt));
    }

    // Forum bug: the connection was edited from user-01 to user-00 with the
    // vault password kept, yet RDP still logged in as user-01, the name stored
    // in the vault entry. The connection's own non-empty user name must win.
    fn resolved(
        user: Option<&str>,
        domain: Option<&str>,
    ) -> Result<rustconn_core::sync::CredentialResolutionResult, String> {
        Ok(rustconn_core::sync::CredentialResolutionResult::Resolved(
            rustconn_core::Credentials {
                username: user.map(str::to_string),
                password: Some(secrecy::SecretString::from("pw".to_string())),
                domain: domain.map(str::to_string),
            },
        ))
    }

    fn identity_of(
        outcome: Result<rustconn_core::sync::CredentialResolutionResult, String>,
    ) -> (Option<String>, Option<String>) {
        match outcome {
            Ok(rustconn_core::sync::CredentialResolutionResult::Resolved(c)) => {
                (c.username, c.domain)
            }
            other => panic!("expected Resolved, got {other:?}"),
        }
    }

    #[test]
    fn an_edited_connection_user_name_beats_the_vault_entry() {
        let out = super::AppState::apply_vault_identity(
            Some("user-00"),
            None,
            &PasswordSource::Vault,
            resolved(Some("user-01"), None),
        );
        assert_eq!(identity_of(out).0.as_deref(), Some("user-00"));
    }

    #[test]
    fn an_empty_connection_user_name_falls_back_to_the_vault_entry() {
        for empty in [None, Some(""), Some("  ")] {
            let out = super::AppState::apply_vault_identity(
                empty,
                None,
                &PasswordSource::Vault,
                resolved(Some("user-01"), None),
            );
            assert_eq!(identity_of(out).0.as_deref(), Some("user-01"), "{empty:?}");
        }
    }

    #[test]
    fn a_down_level_vault_name_for_the_same_user_still_supplies_the_domain() {
        let out = super::AppState::apply_vault_identity(
            Some("alice"),
            None,
            &PasswordSource::Vault,
            resolved(Some(r"CORP\alice"), None),
        );
        assert_eq!(
            identity_of(out),
            (Some("alice".to_string()), Some("CORP".to_string()))
        );
    }

    // The vault entry was saved for user-01 in CORP; the connection now names
    // user-00 and has no domain. CORP belongs to user-01 and must not apply.
    #[test]
    fn another_users_vault_domain_does_not_follow_the_edited_name() {
        let out = super::AppState::apply_vault_identity(
            Some("user-00"),
            None,
            &PasswordSource::Vault,
            resolved(Some("user-01"), Some("CORP")),
        );
        assert_eq!(identity_of(out), (Some("user-00".to_string()), None));
    }

    #[test]
    fn another_users_vault_domain_keeps_the_connections_domain() {
        let out = super::AppState::apply_vault_identity(
            Some("user-00"),
            Some("HOME"),
            &PasswordSource::Vault,
            resolved(Some("user-01"), Some("CORP")),
        );
        assert_eq!(
            identity_of(out),
            (Some("user-00".to_string()), Some("HOME".to_string()))
        );
    }

    #[test]
    fn the_same_users_vault_domain_still_applies() {
        let out = super::AppState::apply_vault_identity(
            Some("alice"),
            None,
            &PasswordSource::Vault,
            resolved(Some("Alice"), Some("CORP")),
        );
        assert_eq!(
            identity_of(out),
            (Some("alice".to_string()), Some("CORP".to_string()))
        );
    }

    fn cached(user: &str, domain: &str) -> super::CachedCredentials {
        super::CachedCredentials::new(
            user.to_string(),
            secrecy::SecretString::from("pw".to_string()),
            domain.to_string(),
        )
    }

    // The session cache held user-01 from the last connect; the connection was
    // edited to user-00. Every cache reader must see user-00, not user-01, and
    // not user-01's domain.
    #[test]
    fn an_edited_user_name_beats_the_cached_one() {
        use secrecy::ExposeSecret;
        let out = super::reconcile_cached_identity(
            Some("user-00"),
            None,
            &PasswordSource::Vault,
            cached("user-01", "CORP"),
        );
        assert_eq!(out.username, "user-00");
        assert_eq!(out.domain, "");
        assert_eq!(out.password.expose_secret(), "pw");

        let out = super::reconcile_cached_identity(
            Some("user-00"),
            Some("HOME"),
            &PasswordSource::Vault,
            cached("user-01", "CORP"),
        );
        assert_eq!(
            (out.username.as_str(), out.domain.as_str()),
            ("user-00", "HOME")
        );
    }

    #[test]
    fn a_cached_entry_for_the_same_user_is_kept() {
        let out = super::reconcile_cached_identity(
            Some("alice"),
            None,
            &PasswordSource::Vault,
            cached(r"CORP\Alice", "CORP"),
        );
        assert_eq!(
            (out.username.as_str(), out.domain.as_str()),
            (r"CORP\Alice", "CORP")
        );
    }

    #[test]
    fn the_cached_name_stands_without_an_own_vault_name() {
        for (user, source) in [
            (None, PasswordSource::Vault),
            (Some("  "), PasswordSource::Vault),
            (Some("user-00"), PasswordSource::Inherit),
            (Some("user-00"), PasswordSource::Prompt),
        ] {
            let out =
                super::reconcile_cached_identity(user, None, &source, cached("user-01", "CORP"));
            assert_eq!(
                (out.username.as_str(), out.domain.as_str()),
                ("user-01", "CORP"),
                "{user:?} {source:?}"
            );
        }
    }

    #[test]
    fn a_password_only_cache_entry_takes_the_connections_name() {
        let out = super::reconcile_cached_identity(
            Some("user-00"),
            None,
            &PasswordSource::Vault,
            cached("", ""),
        );
        assert_eq!(out.username, "user-00");
    }

    // The group-level override on an Inherit connection is applied inside the
    // resolver and must keep winning over the connection's own name.
    #[test]
    fn an_inherited_group_user_name_still_wins() {
        let out = super::AppState::apply_vault_identity(
            Some("user-00"),
            None,
            &PasswordSource::Inherit,
            resolved(Some("group-user"), None),
        );
        assert_eq!(identity_of(out).0.as_deref(), Some("group-user"));
    }

    fn early_context(gate: Arc<super::KeyringGate>) -> super::CredentialResolutionContext {
        let secrets = rustconn_core::config::SecretSettings::default();
        super::CredentialResolutionContext {
            connection: rustconn_core::models::Connection::new_ssh("c".into(), "h".into(), 22),
            groups: Vec::new(),
            kdbx_enabled: true,
            kdbx_password: None,
            kdbx_key_file: None,
            secret_manager: rustconn_core::secret::SecretManager::build_from_settings(&secrets),
            secret_settings: secrets,
            global_variables: Vec::new(),
            keyring_gate: Some(gate),
        }
    }

    #[test]
    fn profile_retry_reads_its_own_unlock_material() {
        use rustconn_core::config::{SecretBackendProfile, SecretBackendType};
        let mut ctx = early_context(Arc::new(super::KeyringGate::ready(None)));
        let mut profile = SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::KdbxFile,
            std::path::Path::new("/data"),
        );
        let id = Some(profile.id);
        profile.settings.kdbx_key_file = Some("work.keyx".into());
        profile.settings.kdbx_yubikey_slot = Some("2".into());
        ctx.secret_settings.kdbx_password = Some(secrecy::SecretString::from("default-marker"));
        ctx.secret_settings.backend_profiles.push(profile);
        let before = ctx.clone().for_connection_profile(id);
        assert!(before.kdbx_password.is_none());
        assert_eq!(
            before.kdbx_key_file.as_deref(),
            Some(std::path::Path::new("work.keyx"))
        );
        assert_eq!(
            before.secret_settings.kdbx_yubikey_slot.as_deref(),
            Some("2")
        );
        let owner = ctx.secret_settings.exact_profile_mut(id).unwrap();
        owner.kdbx_password = Some(secrecy::SecretString::from("work-marker"));
        let retry = ctx.clone().for_connection_profile(id);
        assert_eq!(
            secrecy::ExposeSecret::expose_secret(retry.kdbx_password.as_ref().unwrap()),
            "work-marker"
        );
        let owner = ctx.secret_settings.exact_profile_mut(id).unwrap();
        owner.preferred_backend = SecretBackendType::PortableEncryptedFile;
        let locked = super::AppState::portable_unlock_request(owner, id, ctx.connection.id);
        assert!(
            matches!(locked, Some(rustconn_core::sync::CredentialResolutionResult::PortableFileLocked {profile, ..}) if profile == id)
        );
        owner.portable_passphrase = Some(secrecy::SecretString::from("portable-marker"));
        assert!(super::AppState::portable_unlock_request(owner, id, ctx.connection.id).is_none());
        assert!(ctx.secret_settings.portable_passphrase.is_none());
    }

    // A lookup that starts before the keyring reads finish waits for them and
    // then holds the loaded secret, not the `None` it was built with.
    #[test]
    fn early_lookup_waits_for_the_keyring_reads() {
        use secrecy::ExposeSecret;
        let gate = Arc::new(super::KeyringGate::pending());
        let worker = {
            let ctx = early_context(Arc::clone(&gate));
            std::thread::spawn(move || ctx.after_startup_keyring())
        };
        std::thread::sleep(std::time::Duration::from_millis(30));
        let loaded = rustconn_core::config::SecretSettings {
            kdbx_password: Some(secrecy::SecretString::from("pw")),
            ..Default::default()
        };
        gate.open(Some(super::StartupSnapshot {
            manager: rustconn_core::secret::SecretManager::build_from_settings(&loaded),
            secrets: loaded,
        }));
        let ctx = worker.join().unwrap();
        assert_eq!(ctx.kdbx_password.unwrap().expose_secret(), "pw");
        assert!(ctx.keyring_gate.is_none());
    }

    // A gate that was already open at capture time costs nothing and changes nothing.
    #[test]
    fn no_gate_leaves_the_context_alone() {
        let mut ctx = early_context(Arc::new(super::KeyringGate::ready(None)));
        ctx.keyring_gate = None;
        assert!(ctx.after_startup_keyring().kdbx_password.is_none());
    }

    fn ssh_via(jump: Option<uuid::Uuid>) -> rustconn_core::models::Connection {
        let mut c = rustconn_core::models::Connection::new_ssh("c".into(), "h".into(), 22);
        if let rustconn_core::ProtocolConfig::Ssh(cfg) = &mut c.protocol_config {
            cfg.jump_host_id = jump;
        }
        c
    }

    // Only a launch that looks up a saved jump host's password waits, and only
    // while the keyring reads are running.
    #[test]
    fn only_a_pending_gate_and_a_saved_jump_host_wait() {
        let net = rustconn_core::config::NetworkSettings::default();
        let via = ssh_via(Some(uuid::Uuid::new_v4()));
        assert!(super::needs_startup_keyring_wait(true, &via, &[], &net));
        assert!(!super::needs_startup_keyring_wait(false, &via, &[], &net));
        assert!(!super::needs_startup_keyring_wait(
            true,
            &ssh_via(None),
            &[],
            &net
        ));
        let telnet = rustconn_core::models::Connection::new_telnet("t".into(), "h".into(), 23);
        assert!(!super::needs_startup_keyring_wait(true, &telnet, &[], &net));
    }
}

#[cfg(test)]
mod bitwarden_unlock_request_tests {
    use super::AppState;
    use rustconn_core::config::{SecretBackendType, SecretSettings};
    use rustconn_core::secret::CredentialStorage;
    use rustconn_core::sync::CredentialResolutionResult as R;

    /// A Bitwarden account no other test touches, so the process-global session
    /// and dismissal marks are this test's own.
    fn settings(dir: &str) -> SecretSettings {
        SecretSettings {
            preferred_backend: SecretBackendType::Bitwarden,
            bitwarden_data_dir: Some(std::path::PathBuf::from(dir)),
            ..SecretSettings::default()
        }
    }

    fn request(s: &SecretSettings) -> Option<R> {
        AppState::bitwarden_unlock_request(s, uuid::Uuid::new_v4())
    }

    #[test]
    fn locked_vault_without_stored_password_asks_once_then_steps_aside() {
        let s = settings("/tmp/rustconn-test-bw-ask");
        assert!(matches!(request(&s), Some(R::BitwardenLocked { .. })));

        crate::secret_lock::remember_dismissal(s.bitwarden_data_dir.as_deref());
        assert!(matches!(request(&s), Some(R::NotNeeded)));
        crate::secret_lock::forget_dismissal(s.bitwarden_data_dir.as_deref());
    }

    #[test]
    fn a_stored_password_or_another_backend_never_asks() {
        let mut s = settings("/tmp/rustconn-test-bw-stored");
        s.set_bitwarden_storage(CredentialStorage::SystemKeyring);
        assert!(request(&s).is_none());

        let other = SecretSettings {
            preferred_backend: SecretBackendType::OnePassword,
            ..SecretSettings::default()
        };
        assert!(request(&other).is_none());
    }

    #[test]
    fn manual_unlock_does_not_prompt_during_a_connection() {
        let mut s = settings("/tmp/rustconn-test-bw-manual");
        s.unlock_mode = rustconn_core::config::UnlockMode::Manual;
        let id = uuid::Uuid::new_v4();
        assert!(matches!(request(&s), Some(R::NotNeeded)));
        s.preferred_backend = SecretBackendType::PortableEncryptedFile;
        assert!(matches!(
            AppState::portable_unlock_request(&s, None, id),
            Some(R::NotNeeded)
        ));
        s.preferred_backend = SecretBackendType::KdbxFile;
        assert!(matches!(
            AppState::locked_database_request(&s, None, std::path::Path::new("db.kdbx"), id),
            R::NotNeeded
        ));
    }
    #[test]
    fn an_unlocked_account_never_asks() {
        let s = settings("/tmp/rustconn-test-bw-open");
        rustconn_core::secret::set_session_key_in(
            s.bitwarden_data_dir.as_deref(),
            secrecy::SecretString::from("k".to_string()),
        );
        assert!(request(&s).is_none());
        rustconn_core::secret::clear_session_key_in(s.bitwarden_data_dir.as_deref());
    }
}

#[cfg(test)]
mod warm_password_tests {
    use super::AppState;
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::{Connection, PasswordSource, ProtocolConfig};
    use secrecy::ExposeSecret;
    use uuid::Uuid;

    fn state(name: &str) -> (AppState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rustconn-warm-{name}-{}", Uuid::new_v4()));
        let config = ConfigManager::with_config_dir(dir.join("config"));
        (AppState::with_config_manager(config).unwrap(), dir)
    }

    fn ssh(state: &mut AppState, name: &str, source: PasswordSource, jump: Option<Uuid>) -> Uuid {
        let mut conn = Connection::new_ssh(name.to_string(), format!("{name}.example"), 22);
        conn.password_source = source;
        if let ProtocolConfig::Ssh(ssh) = &mut conn.protocol_config {
            ssh.jump_host_id = jump;
        }
        state.create_connection(conn).unwrap()
    }

    /// A cache miss on a vault-backed connection is a job for the worker; the
    /// GTK-thread read of the same miss is `None` and never asks the vault.
    #[test]
    fn a_cache_miss_is_a_worker_job_and_a_cache_read_is_empty() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (mut state, dir) = state("miss");
        let vault = ssh(&mut state, "vault", PasswordSource::Vault, None);

        assert!(state.password_warmup_job(vault).is_some());
        assert!(state.cached_connection_password(vault).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_warm_cache_or_a_source_without_lookup_needs_no_job() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (mut state, dir) = state("skip");
        let vault = ssh(&mut state, "vault", PasswordSource::Vault, None);
        let none = ssh(&mut state, "none", PasswordSource::None, None);
        let prompt = ssh(&mut state, "prompt", PasswordSource::Prompt, None);

        assert!(state.password_warmup_job(none).is_none());
        assert!(state.password_warmup_job(prompt).is_none());
        assert!(state.password_warmup_job(Uuid::new_v4()).is_none());

        state.cache_credentials(vault, "u", "secret", "");
        assert!(state.password_warmup_job(vault).is_none());
        let hit = state.cached_connection_password(vault).unwrap();
        assert_eq!(hit.expose_secret(), "secret");

        // An empty cached password is a miss, as it was for the old fallback.
        state.cache_credentials(vault, "u", "", "");
        assert!(state.cached_connection_password(vault).is_none());
        assert!(state.password_warmup_job(vault).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The warm-up reads the target's whole jump chain, outermost last, and
    /// stops on a loop.
    #[test]
    fn the_jump_chain_is_followed_and_a_loop_ends_it() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (mut state, dir) = state("chain");
        let outer = ssh(&mut state, "outer", PasswordSource::Vault, None);
        let inner = ssh(&mut state, "inner", PasswordSource::Vault, Some(outer));
        let target = ssh(&mut state, "target", PasswordSource::Vault, Some(inner));

        assert_eq!(state.jump_password_ids(target), vec![inner, outer]);
        assert!(state.jump_password_ids(outer).is_empty());

        // outer -> inner closes a loop between the hops: each id appears once.
        let mut looped = state.get_connection(outer).unwrap().clone();
        if let ProtocolConfig::Ssh(ssh) = &mut looped.protocol_config {
            ssh.jump_host_id = Some(inner);
        }
        state.update_connection(outer, looped).unwrap();
        assert_eq!(state.jump_password_ids(target), vec![inner, outer]);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod settings_save_tests {
    use super::AppState;
    use rustconn_core::config::ConfigManager;
    use uuid::Uuid;
    fn state() -> (AppState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rustconn-setsave-{}", Uuid::new_v4()));
        let config = ConfigManager::with_config_dir(dir.join("config"));
        (AppState::with_config_manager(config).unwrap(), dir)
    }
    fn on_disk(state: &AppState) -> Vec<String> {
        state
            .config_manager
            .load_settings()
            .unwrap()
            .ui
            .search_history
    }
    #[test]
    fn without_a_flusher_a_request_saves_at_once() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (mut state, dir) = state();
        state.record_search_query("alpha");
        assert_eq!(on_disk(&state), vec!["alpha"]);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn a_burst_of_requests_is_one_deferred_write_of_the_latest_value() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (mut state, dir) = state();
        let (tx, rx) = async_channel::unbounded::<()>();
        state.set_settings_dirty_sender(tx);
        for q in ["a", "b", "c", "d"] {
            state.record_search_query(q);
        }
        assert!(state.settings_dirty.get());
        assert!(
            on_disk(&state).is_empty(),
            "nothing written before the flush"
        );
        assert_eq!(rx.len(), 4, "each request only wakes the flusher");
        state.flush_settings_if_dirty();
        assert!(!state.settings_dirty.get());
        assert_eq!(on_disk(&state), vec!["d", "c", "b", "a"]);
        // A second flush with nothing queued writes nothing.
        state.settings.ui.search_history.clear();
        state.flush_settings_if_dirty();
        assert_eq!(on_disk(&state), vec!["d", "c", "b", "a"]);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn an_unchanged_history_requests_no_save() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (mut state, dir) = state();
        let (tx, rx) = async_channel::unbounded::<()>();
        state.set_settings_dirty_sender(tx);
        state.record_search_query("a");
        state.record_search_query("b");
        state.flush_settings_if_dirty();
        while rx.try_recv().is_ok() {}
        // "b" is already first: no change, no request.
        state.record_search_query("b");
        state.record_search_query("  b ");
        state.record_search_query("");
        assert!(!state.settings_dirty.get());
        assert!(rx.is_empty());
        // Moving an older entry to the front is a change.
        state.record_search_query("a");
        assert!(state.settings_dirty.get());
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn a_direct_save_clears_the_queued_request() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let (mut state, dir) = state();
        let (tx, _rx) = async_channel::unbounded::<()>();
        state.set_settings_dirty_sender(tx);
        state.record_search_query("a");
        state.save_settings().unwrap();
        assert!(!state.settings_dirty.get());
        let _ = std::fs::remove_dir_all(dir);
    }
}
