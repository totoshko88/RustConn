//! Secret backend management commands.

use std::path::Path;
use std::sync::Arc;

use crate::cli::SecretCommands;
use crate::error::CliError;
#[cfg(feature = "secret-management")]
use crate::util::{create_config_manager, find_connection};

/// Prints a one-line cue on stderr when a `keepassxc-cli` run blocks on a
/// hardware-key touch.
///
/// KeePassXC's own "touch your YubiKey" prompt never reaches the user because
/// RustConn runs the CLI with `-q` and reads its output only after it exits
/// (issue #350). This observer turns the start of a touch-waiting run into a
/// visible line. It writes only when stderr is a terminal, so a scripted
/// `rustconn-cli secret …` in a pipe stays quiet.
struct StderrTouchCue;

impl rustconn_core::secret::TouchObserver for StderrTouchCue {
    fn touch_started(&self) {
        use std::io::IsTerminal;
        if std::io::stderr().is_terminal() {
            eprintln!("👆 Touch your hardware key to unlock the KeePass database…");
        }
    }

    fn touch_finished(&self) {}
}

/// Returns the one Tokio runtime shared by every async secret backend call in
/// this process.
///
/// The `secret get`/`set`/`delete` commands each touch one backend, often
/// through several `block_on` calls; building a fresh `Runtime` for each was
/// wasteful. A single current-thread runtime, created on first use and reused,
/// is enough — the CLI runs one command and never needs a worker pool.
///
/// # Errors
///
/// Returns [`CliError::Secret`] if the runtime cannot be created.
#[cfg(feature = "secret-management")]
fn secret_runtime() -> Result<&'static tokio::runtime::Runtime, CliError> {
    use std::sync::OnceLock;
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    if let Some(rt) = RUNTIME.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| CliError::Secret(format!("Runtime error: {e}")))?;
    // Another caller may have initialised it between the get and here; keep
    // whichever won and drop ours.
    Ok(RUNTIME.get_or_init(|| rt))
}

/// Creates a `PassBackend` from the current app settings.
#[cfg(feature = "secret-management")]
fn create_pass_backend(
    settings: &rustconn_core::config::AppSettings,
) -> rustconn_core::secret::PassBackend {
    rustconn_core::secret::PassBackend::from_app_settings(settings)
}

/// Where a connection's credential lives in a backend other than KeePass.
///
/// `primary` is the key the GUI saves and resolves under —
/// `RustConn/{group path}/{name} ({protocol})` for the system keyring,
/// `rustconn/{name}` for everything else. Until 0.23.17 this command used
/// `{name} ({protocol})` for all of them, and the connection UUID for a
/// 1Password store and for Passbolt. So `secret get` never found a password the
/// GUI had saved, and a connect never found one `secret set` had saved.
///
/// `legacy` is the rest of the GUI's key list for the connection
/// ([`rustconn_core::secret::vault_keys_for_connection`]), plus the keys older
/// releases of this command wrote, so their credentials are still read and still
/// deleted. Every backend's `delete` matches only RustConn's own entries, so a
/// legacy key that was never written deletes nothing.
#[cfg(feature = "secret-management")]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct VaultKeys {
    primary: String,
    legacy: Vec<String>,
}

/// Where a connection's credential lives in KeePass: which entry, in which
/// `.kdbx` file.
///
/// The file is the connection's own database override, else its nearest
/// group's, else the global database from Settings → Secrets — the order the
/// GUI resolves and saves in (issue #411). Until 0.24.8 this command always
/// used the global database, so `secret set` on a connection with its own
/// database wrote where no connect would look.
#[cfg(feature = "secret-management")]
pub(super) struct KeePassTarget {
    /// Entry key without the `RustConn/` prefix: `{group path}/{name} ({protocol})`.
    entry_key: String,
    /// `None` means the global database.
    database_override: Option<std::path::PathBuf>,
}

#[cfg(feature = "secret-management")]
impl KeePassTarget {
    fn new(
        connection: &rustconn_core::models::Connection,
        groups: &[rustconn_core::models::ConnectionGroup],
    ) -> Self {
        Self {
            entry_key: rustconn_core::secret::KeePassHierarchy::build_entry_name(
                connection, groups,
            ),
            database_override: rustconn_core::secret::resolve_kdbx_path_override(
                connection, groups,
            ),
        }
    }

    /// The `.kdbx` file to open.
    ///
    /// # Errors
    ///
    /// Returns [`CliError::Secret`] when neither the connection, its groups nor
    /// the settings name a database.
    fn database<'a>(
        &'a self,
        settings: &'a rustconn_core::config::AppSettings,
    ) -> Result<&'a Path, CliError> {
        self.database_override
            .as_deref()
            .or(settings.secrets.kdbx_path.as_deref())
            .ok_or_else(|| CliError::Secret("KeePass database not configured".into()))
    }
}

#[cfg(feature = "secret-management")]
fn vault_keys(
    connection: &rustconn_core::models::Connection,
    groups: &[rustconn_core::models::ConnectionGroup],
    backend: rustconn_core::config::SecretBackendType,
) -> VaultKeys {
    use rustconn_core::config::SecretBackendType;

    // The GUI's list, the same function its save, rename and cleanup use.
    let mut keys = rustconn_core::secret::vault_keys_for_connection(
        groups,
        connection,
        // The protocol the GUI keys by. `connection.protocol` is a second
        // persisted copy that nothing keeps in step on load.
        connection.protocol_config.protocol_type().as_str(),
        backend,
    );
    // Plus what this command alone used to write, on the backends it wrote it
    // to. 1Password and Passbolt are left out: the old command stored those
    // under the UUID, which the GUI list already ends with. Proton Pass is
    // newer than that command, so nothing was ever written there either.
    if !matches!(
        backend,
        SecretBackendType::OnePassword
            | SecretBackendType::Passbolt
            | SecretBackendType::ProtonPass
    ) {
        keys.push(format!(
            "{} ({})",
            connection.name,
            connection.protocol.as_str()
        ));
    }
    let primary = keys.remove(0);
    let mut legacy: Vec<String> = Vec::with_capacity(keys.len());
    for key in keys {
        if key != primary && !legacy.contains(&key) {
            legacy.push(key);
        }
    }
    VaultKeys { primary, legacy }
}

/// The other connections whose credential lives under `primary` too.
///
/// `rustconn/{name}` carries no group or protocol, so same-named connections
/// share it — in the GUI as well. A `set` or `delete` here changes it for all
/// of them, and the user only named one.
#[cfg(feature = "secret-management")]
fn connections_sharing_key<'a>(
    primary: &str,
    target: &rustconn_core::models::Connection,
    connections: &'a [rustconn_core::models::Connection],
    groups: &[rustconn_core::models::ConnectionGroup],
    backend: rustconn_core::config::SecretBackendType,
) -> Vec<&'a rustconn_core::models::Connection> {
    connections
        .iter()
        .filter(|c| c.id != target.id && vault_keys(c, groups, backend).primary == primary)
        .collect()
}

/// Tells the user, on stderr, that a `set`/`delete` also affects the
/// connections that share the key. Not an error: the GUI shares it the same way.
///
/// Silent for KeePass: its entry path carries the group and the protocol, so
/// same-named connections do not share it, and `primary` (`rustconn/{name}`) is
/// not the key KeePass is addressed by.
#[cfg(feature = "secret-management")]
fn warn_shared_key(
    backend: rustconn_core::config::SecretBackendType,
    primary: &str,
    others: &[&rustconn_core::models::Connection],
) {
    use rustconn_core::config::SecretBackendType;

    if others.is_empty()
        || matches!(
            backend,
            SecretBackendType::KdbxFile | SecretBackendType::KeePassXc
        )
    {
        return;
    }
    let names: Vec<String> = others
        .iter()
        .map(|c| format!("'{}' ({})", c.name, c.protocol.as_str()))
        .collect();
    eprintln!(
        "Warning: the vault key '{primary}' is shared with {}; this changes their \
         stored credential too.",
        names.join(", ")
    );
}

/// The key plus the connection's name and host, so a backend searching from
/// the vault root can match an entry titled by either — the read a connect does
/// (issue #353). A plain `retrieve(key)` gives root search nothing to match but
/// the key itself.
#[cfg(feature = "secret-management")]
fn identity_of<'a>(
    key: &'a str,
    connection: &'a rustconn_core::models::Connection,
) -> rustconn_core::secret::LookupIdentity<'a> {
    let non_blank = |s: &'a str| Some(s).filter(|s| !s.trim().is_empty());
    rustconn_core::secret::LookupIdentity {
        key,
        name: non_blank(&connection.name),
        host: non_blank(&connection.host),
    }
}

/// Reads a connection's credential: the GUI's key first, root search included,
/// then each legacy key by plain lookup.
#[cfg(feature = "secret-management")]
async fn retrieve_connection_credentials(
    backend: &dyn rustconn_core::secret::SecretBackend,
    keys: &VaultKeys,
    connection: &rustconn_core::models::Connection,
) -> rustconn_core::error::SecretResult<Option<rustconn_core::models::Credentials>> {
    if let Some(creds) = backend
        .retrieve_identity(identity_of(&keys.primary, connection))
        .await?
    {
        return Ok(Some(creds));
    }
    for key in &keys.legacy {
        if let Some(creds) = backend.retrieve(key).await? {
            return Ok(Some(creds));
        }
    }
    Ok(None)
}

/// Deletes a connection's credential under the GUI's key, then under every
/// legacy key.
///
/// The primary key's error fails the command. A legacy key's does not: most of
/// them hold nothing, and the credential the user asked about is the primary.
#[cfg(feature = "secret-management")]
async fn delete_connection_credentials(
    backend: &dyn rustconn_core::secret::SecretBackend,
    keys: &VaultKeys,
) -> rustconn_core::error::SecretResult<()> {
    backend.delete(&keys.primary).await?;
    for key in &keys.legacy {
        if let Err(e) = backend.delete(key).await {
            tracing::debug!(%key, error = %e, "secret delete: legacy key not deleted");
        }
    }
    Ok(())
}

/// Opens the configured backend for the generic retrieve / store / delete
/// path, or `None` for KeePass, which is addressed by entry path instead.
#[cfg(feature = "secret-management")]
fn open_generic_backend(
    settings: &rustconn_core::config::AppSettings,
    backend_type: rustconn_core::config::SecretBackendType,
) -> Result<Option<Box<dyn rustconn_core::secret::SecretBackend>>, CliError> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::secret::{
        BitwardenBackend, EncryptedFileBackend, OnePasswordBackend, PassboltBackend,
        ProtonPassBackend,
    };
    Ok(Some(match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => return Ok(None),
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain => {
            #[cfg(target_os = "macos")]
            let backend = rustconn_core::secret::MacOsKeychainBackend::new();
            #[cfg(not(target_os = "macos"))]
            let backend = rustconn_core::secret::LibSecretBackend::new("rustconn");
            Box::new(backend)
        }
        SecretBackendType::Bitwarden => {
            Box::new(BitwardenBackend::new().with_settings_toggles(&settings.secrets))
        }
        SecretBackendType::OnePassword => {
            Box::new(OnePasswordBackend::from_secret_settings(&settings.secrets))
        }
        SecretBackendType::Passbolt => {
            Box::new(PassboltBackend::from_secret_settings(&settings.secrets))
        }
        SecretBackendType::Pass => Box::new(create_pass_backend(settings)),
        SecretBackendType::ProtonPass => {
            Box::new(ProtonPassBackend::from_secret_settings(&settings.secrets))
        }
        SecretBackendType::EncryptedFile => Box::new(EncryptedFileBackend::new()),
        SecretBackendType::PortableEncryptedFile => {
            Box::new(open_portable_backend(&settings.secrets)?)
        }
    }))
}

/// The KeePass entry path the GUI renames when a connection moves:
/// `RustConn/{group path}/{name} ({protocol})`, the same form `secret delete`
/// addresses.
#[cfg(feature = "secret-management")]
fn keepass_entry_path(
    connection: &rustconn_core::models::Connection,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> String {
    format!(
        "{} ({})",
        rustconn_core::secret::KeePassHierarchy::build_entry_path(connection, groups),
        connection
            .protocol_config
            .protocol_type()
            .as_str()
            .to_lowercase()
    )
}

/// One connection whose vault key an edit changed.
#[cfg(feature = "secret-management")]
struct KeyMove<'a> {
    before: &'a rustconn_core::models::Connection,
    after: &'a rustconn_core::models::Connection,
}

/// The connections whose stored credential an edit strands under an old key:
/// Vault-sourced, present before and after, and keyed differently now. The
/// key carries the name on every backend and the group path on the keyring,
/// the Keychain and KeePass, so a rename, a move or a group rename can do it.
#[cfg(feature = "secret-management")]
fn key_moves<'a>(
    backend_type: rustconn_core::config::SecretBackendType,
    old_conns: &'a [rustconn_core::models::Connection],
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_conns: &'a [rustconn_core::models::Connection],
    new_groups: &[rustconn_core::models::ConnectionGroup],
) -> Vec<KeyMove<'a>> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::PasswordSource;
    let keepass = matches!(
        backend_type,
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc
    );
    new_conns
        .iter()
        .filter(|after| after.password_source == PasswordSource::Vault)
        .filter_map(|after| {
            let before = old_conns.iter().find(|c| c.id == after.id)?;
            let moved = if keepass {
                keepass_entry_path(before, old_groups) != keepass_entry_path(after, new_groups)
            } else {
                vault_keys(before, old_groups, backend_type).primary
                    != vault_keys(after, new_groups, backend_type).primary
            };
            moved.then_some(KeyMove { before, after })
        })
        .collect()
}

/// One group whose own KeePass entry an edit renamed.
#[cfg(feature = "secret-management")]
struct GroupKeyMove<'a> {
    before: &'a rustconn_core::models::ConnectionGroup,
    after: &'a rustconn_core::models::ConnectionGroup,
}

/// The `RustConn/Groups/{path}` entry of a group's own credential.
#[cfg(feature = "secret-management")]
fn group_entry_path(
    group: &rustconn_core::models::ConnectionGroup,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> String {
    rustconn_core::secret::KeePassHierarchy::build_group_entry_path(group, groups)
}

/// The groups whose own credential an edit strands under an old KeePass entry:
/// Vault-sourced, present before and after, with another entry path now. A
/// rename or a re-parent changes the path of the group and of every group
/// beneath it, so each descendant shows up here by itself.
///
/// Every other backend keys a group's credential by the group's UUID, which an
/// edit never changes (the GUI's `transfer_key_for_group` says the same), so
/// there is nothing to move off KeePass.
#[cfg(feature = "secret-management")]
fn group_key_moves<'a>(
    backend_type: rustconn_core::config::SecretBackendType,
    old_groups: &'a [rustconn_core::models::ConnectionGroup],
    new_groups: &'a [rustconn_core::models::ConnectionGroup],
) -> Vec<GroupKeyMove<'a>> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::PasswordSource;
    if !matches!(
        backend_type,
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc
    ) {
        return Vec::new();
    }
    new_groups
        .iter()
        .filter(|after| after.password_source == Some(PasswordSource::Vault))
        .filter_map(|after| {
            let before = old_groups.iter().find(|g| g.id == after.id)?;
            (group_entry_path(before, old_groups) != group_entry_path(after, new_groups))
                .then_some(GroupKeyMove { before, after })
        })
        .collect()
}

/// The `.kdbx` a group's own credential lives in: its own override, else an
/// ancestor's, else the global database.
#[cfg(feature = "secret-management")]
fn group_database(
    group: &rustconn_core::models::ConnectionGroup,
    groups: &[rustconn_core::models::ConnectionGroup],
    settings: &rustconn_core::config::AppSettings,
) -> Result<std::path::PathBuf, CliError> {
    rustconn_core::secret::resolve_group_kdbx_path_override(Some(group.id), groups)
        .or_else(|| settings.secrets.kdbx_path.clone())
        .ok_or_else(|| CliError::Secret("KeePass database not configured".into()))
}

/// Moves the stored credential of every connection whose vault key the edit
/// changed, as the GUI does on Move to Group, a rename and a group rename.
///
/// Called after the edit was saved. A failure is a warning, never an error:
/// the edit stands, and the credential stays readable under its old key.
/// A key another connection still uses is copied, not moved.
#[cfg(feature = "secret-management")]
pub(super) fn migrate_credentials_after_edit(
    config_path: Option<&Path>,
    old_conns: &[rustconn_core::models::Connection],
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_conns: &[rustconn_core::models::Connection],
    new_groups: &[rustconn_core::models::ConnectionGroup],
) {
    if let Err(e) =
        try_migrate_credentials(config_path, old_conns, old_groups, new_conns, new_groups)
    {
        eprintln!(
            "Warning: the stored password was not moved to the new name or group: {e}. \
             It is still stored under the old one; set it again with 'rustconn-cli secret set'."
        );
    }
}

/// What an edit does with a KeePass entry, given the database it was in and
/// the one it now belongs to.
#[cfg(feature = "secret-management")]
#[derive(Debug, PartialEq, Eq)]
enum KdbxMovePlan {
    /// Same database: rename in place.
    Rename,
    /// Another database: copy, then delete the old entry.
    Copy,
    /// Another database that cannot be written: the entry stays.
    KeepOld,
}

#[cfg(feature = "secret-management")]
fn kdbx_move_plan(from: &Path, to: &Path, read_only: bool) -> KdbxMovePlan {
    if from == to {
        KdbxMovePlan::Rename
    } else if read_only {
        KdbxMovePlan::KeepOld
    } else {
        KdbxMovePlan::Copy
    }
}

/// The three database operations a cross-database move needs, so the order
/// they run in can be tested without a database.
#[cfg(feature = "secret-management")]
trait EntryStore {
    fn read(&self, db: &Path, name: &str) -> Result<Option<secrecy::SecretString>, String>;
    fn save(&self, db: &Path, name: &str, password: &secrecy::SecretString) -> Result<(), String>;
    fn delete(&self, db: &Path, name: &str) -> Result<(), String>;
    /// Renames `old_name` to `new_name` inside `db`.
    fn rename(&self, db: &Path, old_name: &str, new_name: &str) -> Result<(), String>;
}

#[cfg(feature = "secret-management")]
#[derive(Debug, PartialEq, Eq)]
enum CopyOutcome {
    /// Written to the new database and removed from the old one.
    Moved,
    /// The old entry had no password: nothing to move.
    NothingToMove,
    /// Written, but the old entry could not be removed.
    CopiedOldKept(String),
    /// The new database already held a different password: both stay.
    DifferentKept,
}

/// Copies `old_name` in `from` to `new_name` in `to`, then deletes the old
/// entry. The old entry is deleted only once the new one is known to exist, so
/// a failure at any step leaves the credential readable where it was. An entry
/// already in `to` is kept; the old one is then deleted only when it holds the
/// same password, otherwise both stay and [`CopyOutcome::DifferentKept`] says
/// so. Both lookups are exact: a legacy fallback hit must never stand in for
/// the entry at the new path.
///
/// # Errors
///
/// The message of the first step that failed; nothing was deleted by then.
#[cfg(feature = "secret-management")]
fn copy_then_delete(
    store: &dyn EntryStore,
    from: &Path,
    to: &Path,
    old_name: &str,
    new_name: &str,
) -> Result<CopyOutcome, String> {
    use secrecy::ExposeSecret;
    let Some(password) = store.read(from, old_name)? else {
        return Ok(CopyOutcome::NothingToMove);
    };
    // Reading the target first proves it can be opened with the settings'
    // unlock factors before anything is written.
    match store.read(to, new_name)? {
        None => store.save(to, new_name, &password)?,
        Some(existing) if existing.expose_secret() != password.expose_secret() => {
            return Ok(CopyOutcome::DifferentKept);
        }
        Some(_) => {}
    }
    Ok(match store.delete(from, old_name) {
        Ok(()) => CopyOutcome::Moved,
        Err(e) => CopyOutcome::CopiedOldKept(e),
    })
}

/// [`EntryStore`] over `keepassxc-cli`, with the global unlock factors.
#[cfg(feature = "secret-management")]
struct KdbxStore<'a> {
    settings: &'a rustconn_core::config::AppSettings,
    username: &'a str,
    url: Option<String>,
}

#[cfg(feature = "secret-management")]
impl EntryStore for KdbxStore<'_> {
    /// Exact path only: the fallback reader also matches legacy names, which
    /// may belong to another connection.
    fn read(&self, db: &Path, name: &str) -> Result<Option<secrecy::SecretString>, String> {
        let s = &self.settings.secrets;
        rustconn_core::secret::KeePassStatus::get_password_from_kdbx_exact(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            &format!("RustConn/{name}"),
            s.kdbx_yubikey_slot.as_deref(),
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }

    fn save(&self, db: &Path, name: &str, password: &secrecy::SecretString) -> Result<(), String> {
        let s = &self.settings.secrets;
        rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            name,
            self.username,
            password,
            self.url.as_deref(),
            s.kdbx_yubikey_slot.as_deref(),
            s.kdbx_read_only,
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }

    fn delete(&self, db: &Path, name: &str) -> Result<(), String> {
        let s = &self.settings.secrets;
        rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            &format!("RustConn/{name}"),
            s.kdbx_yubikey_slot.as_deref(),
            s.kdbx_read_only,
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }

    fn rename(&self, db: &Path, old_name: &str, new_name: &str) -> Result<(), String> {
        let s = &self.settings.secrets;
        rustconn_core::secret::KeePassStatus::rename_entry_in_kdbx(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            &format!("RustConn/{old_name}"),
            &format!("RustConn/{new_name}"),
            s.kdbx_yubikey_slot.as_deref(),
            s.kdbx_read_only,
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }
}

/// One KeePass entry an edit renamed, with where it was and where it goes.
#[cfg(feature = "secret-management")]
struct KdbxEntryMove<'a> {
    /// What the user sees in messages: `'name'` or `group 'name'`.
    label: String,
    db_from: std::path::PathBuf,
    db_to: std::path::PathBuf,
    /// Full `RustConn/...` paths, as `rename_entry_in_kdbx` takes them.
    old_path: String,
    new_path: String,
    store: Box<dyn EntryStore + 'a>,
}

/// Moves one entry: renames it in place, or copies it across databases.
///
/// A rename first looks for the old entry and does nothing when there is none:
/// a Vault-sourced connection without a stored password is normal, and
/// `keepassxc-cli mv` of a missing entry fails (and would create the empty
/// destination groups).
#[cfg(feature = "secret-management")]
fn move_kdbx_entry(m: &KdbxEntryMove<'_>, read_only: bool) -> Result<(), String> {
    let strip = |p: &str| p.strip_prefix("RustConn/").unwrap_or(p).to_string();
    let (old, new) = (strip(&m.old_path), strip(&m.new_path));
    match kdbx_move_plan(&m.db_from, &m.db_to, read_only) {
        KdbxMovePlan::Rename => {
            if m.store.read(&m.db_from, &old)?.is_some() {
                m.store.rename(&m.db_from, &old, &new)?;
                println!("Moved the stored password of {}", m.label);
            }
        }
        KdbxMovePlan::KeepOld => eprintln!(
            "Warning: {} now uses the KeePass database '{}', which is read-only; its entry stays in '{}'.",
            m.label,
            m.db_to.display(),
            m.db_from.display()
        ),
        KdbxMovePlan::Copy => match copy_then_delete(&*m.store, &m.db_from, &m.db_to, &old, &new) {
            Ok(CopyOutcome::Moved) => println!(
                "Moved the stored password of {} to '{}'",
                m.label,
                m.db_to.display()
            ),
            Ok(CopyOutcome::NothingToMove) => {}
            Ok(CopyOutcome::DifferentKept) => eprintln!(
                "Warning: '{}' already holds a different password for {}; both passwords exist and the old entry in '{}' was kept. Delete the one you do not need.",
                m.db_to.display(),
                m.label,
                m.db_from.display()
            ),
            Ok(CopyOutcome::CopiedOldKept(e)) => eprintln!(
                "Warning: the password of {} was copied to '{}' but the old entry in '{}' was not removed: {e}",
                m.label,
                m.db_to.display(),
                m.db_from.display()
            ),
            Err(e) => eprintln!(
                "Warning: {} now uses the KeePass database '{}'; its entry stays in '{}': {e}",
                m.label,
                m.db_to.display(),
                m.db_from.display()
            ),
        },
    }
    Ok(())
}

/// Moves every entry. A failure on one is a warning naming it; the rest still
/// move, as in the GUI's `vault_ops`.
#[cfg(feature = "secret-management")]
fn move_each(moves: &[KdbxEntryMove<'_>], read_only: bool) {
    for m in moves {
        if let Err(e) = move_kdbx_entry(m, read_only) {
            eprintln!(
                "Warning: the stored password of {} was not moved: {e}. \
                 It is still stored under the old name or group.",
                m.label
            );
        }
    }
}

/// Moves the KeePass entries of the moved connections and groups, each from
/// the database it was in to the one it now belongs to. An entry whose
/// database cannot be resolved is skipped with a warning.
#[cfg(feature = "secret-management")]
fn migrate_keepass_entries(
    settings: &rustconn_core::config::AppSettings,
    moves: &[KeyMove<'_>],
    group_moves: &[GroupKeyMove<'_>],
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
) {
    if !settings.secrets.kdbx_enabled {
        return;
    }
    let mut entries = Vec::new();
    let skipped = |label: &str, e: CliError| {
        eprintln!("Warning: the stored password of {label} was not moved: {e}.");
    };
    for m in moves {
        let from = KeePassTarget::new(m.before, old_groups);
        let to = KeePassTarget::new(m.after, new_groups);
        let url = entry_url(m.after);
        let label = format!("'{}'", m.after.name);
        let (db_from, db_to) = match (from.database(settings), to.database(settings)) {
            (Ok(f), Ok(t)) => (f.to_path_buf(), t.to_path_buf()),
            (Err(e), _) | (_, Err(e)) => {
                skipped(&label, e);
                continue;
            }
        };
        entries.push(KdbxEntryMove {
            label,
            db_from,
            db_to,
            old_path: keepass_entry_path(m.before, old_groups),
            new_path: keepass_entry_path(m.after, new_groups),
            store: Box::new(KdbxStore {
                settings,
                username: m.after.username.as_deref().unwrap_or_default(),
                url: Some(url),
            }),
        });
    }
    for m in group_moves {
        let label = format!("group '{}'", m.after.name);
        let (db_from, db_to) = match (
            group_database(m.before, old_groups, settings),
            group_database(m.after, new_groups, settings),
        ) {
            (Ok(f), Ok(t)) => (f, t),
            (Err(e), _) | (_, Err(e)) => {
                skipped(&label, e);
                continue;
            }
        };
        entries.push(KdbxEntryMove {
            label,
            db_from,
            db_to,
            old_path: group_entry_path(m.before, old_groups),
            new_path: group_entry_path(m.after, new_groups),
            store: Box::new(KdbxStore {
                settings,
                username: m.after.username.as_deref().unwrap_or_default(),
                url: None,
            }),
        });
    }
    move_each(&entries, settings.secrets.kdbx_read_only);
}

/// Whether two stored credentials hold the same user name, password and domain.
#[cfg(feature = "secret-management")]
fn same_credentials(
    a: &rustconn_core::models::Credentials,
    b: &rustconn_core::models::Credentials,
) -> bool {
    a.username == b.username && a.domain == b.domain && a.expose_password() == b.expose_password()
}

#[cfg(feature = "secret-management")]
fn try_migrate_credentials(
    config_path: Option<&Path>,
    old_conns: &[rustconn_core::models::Connection],
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_conns: &[rustconn_core::models::Connection],
    new_groups: &[rustconn_core::models::ConnectionGroup],
) -> Result<(), CliError> {
    // Nothing Vault-sourced changed: no settings read, no backend opened.
    let settings_needed = new_conns.iter().any(|c| {
        c.password_source == rustconn_core::models::PasswordSource::Vault
            && old_conns.iter().any(|o| o.id == c.id)
    }) || new_groups.iter().any(|g| {
        g.password_source == Some(rustconn_core::models::PasswordSource::Vault)
            && old_groups.iter().any(|o| o.id == g.id)
    });
    if !settings_needed {
        return Ok(());
    }
    let settings = create_config_manager(config_path)?
        .load_settings()
        .map_err(|e| CliError::Config(format!("Failed to load settings: {e}")))?;
    let backend_type = settings.secrets.preferred_backend;
    let moves = key_moves(backend_type, old_conns, old_groups, new_conns, new_groups);
    let group_moves = group_key_moves(backend_type, old_groups, new_groups);
    if moves.is_empty() && group_moves.is_empty() {
        return Ok(());
    }

    let Some(backend) = open_generic_backend(&settings, backend_type)? else {
        migrate_keepass_entries(&settings, &moves, &group_moves, old_groups, new_groups);
        return Ok(());
    };

    let rt = secret_runtime()?;
    let limit = vault_op_timeout(backend_type);
    migrate_each(&moves, |m| {
        let from = vault_keys(m.before, old_groups, backend_type);
        let to = vault_keys(m.after, new_groups, backend_type);
        let found = vault_call(
            rt,
            limit,
            retrieve_connection_credentials(&*backend, &from, m.before),
        )?;
        let Some(creds) = found else {
            return Ok(());
        };
        // A credential already under the new key is kept. The old one is
        // deleted only when it holds the same credential.
        match vault_call(rt, limit, backend.retrieve(&to.primary))? {
            None => vault_call(rt, limit, backend.store(&to.primary, &creds))?,
            Some(ref e) if !same_credentials(e, &creds) => {
                eprintln!(
                    "Warning: '{}' already has a different stored password under its new name or group; both exist and the old one was kept. Delete the one you do not need.",
                    m.after.name
                );
                return Ok(());
            }
            Some(_) => {}
        }
        let still_used = new_conns.iter().any(|c| {
            c.id != m.after.id
                && c.password_source == rustconn_core::models::PasswordSource::Vault
                && vault_keys(c, new_groups, backend_type).primary == from.primary
        });
        if !still_used {
            let stale = VaultKeys {
                primary: from.primary.clone(),
                legacy: from
                    .legacy
                    .iter()
                    .filter(|k| **k != to.primary)
                    .cloned()
                    .collect(),
            };
            if let Err(e) = vault_call(rt, limit, delete_connection_credentials(&*backend, &stale))
            {
                eprintln!(
                    "Warning: the old copy of the stored password of '{}' was not removed: {e}",
                    m.after.name
                );
            }
        }
        println!("Moved the stored password of '{}'", m.after.name);
        Ok(())
    });
    Ok(())
}

/// Moves each connection's credential with `move_one`. A failure is a warning
/// naming the connection, and the rest still move, as [`move_each`] does for
/// KeePass: the edit is already saved, so a re-run would not retry them.
#[cfg(feature = "secret-management")]
fn migrate_each<'a>(
    moves: &[KeyMove<'a>],
    mut move_one: impl FnMut(&KeyMove<'a>) -> Result<(), CliError>,
) {
    for m in moves {
        if let Err(e) = move_one(m) {
            eprintln!(
                "Warning: the stored password of '{}' was not moved to its new name or group: {e}. \
                 It is still stored under the old one; set it again with 'rustconn-cli secret set'.",
                m.after.name
            );
        }
    }
}

/// How long one vault store, retrieve or delete may take: 10 s for a backend
/// that answers from this machine, 45 s for one that shells out to a CLI
/// talking to a remote vault. The same budgets as the GUI's `vault_op_timeout`
/// (`rustconn/src/vault_ops.rs`, measured in issue #312).
#[cfg(feature = "secret-management")]
const fn vault_op_timeout(
    backend: rustconn_core::config::SecretBackendType,
) -> std::time::Duration {
    use rustconn_core::config::SecretBackendType;

    match backend {
        SecretBackendType::Bitwarden
        | SecretBackendType::OnePassword
        | SecretBackendType::Passbolt
        | SecretBackendType::Pass
        | SecretBackendType::ProtonPass => std::time::Duration::from_secs(45),
        SecretBackendType::LibSecret
        | SecretBackendType::MacOsKeychain
        | SecretBackendType::KeePassXc
        | SecretBackendType::KdbxFile
        | SecretBackendType::EncryptedFile
        | SecretBackendType::PortableEncryptedFile => std::time::Duration::from_secs(10),
    }
}

/// Runs one vault call on `rt`, giving up after `limit`.
///
/// # Errors
///
/// [`CliError::Secret`] when the call fails or does not finish within `limit`.
#[cfg(feature = "secret-management")]
fn vault_call<T, E: std::fmt::Display>(
    rt: &tokio::runtime::Runtime,
    limit: std::time::Duration,
    call: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, CliError> {
    match rt.block_on(async { tokio::time::timeout(limit, call).await }) {
        Ok(result) => result.map_err(|e| CliError::Secret(e.to_string())),
        Err(_elapsed) => Err(CliError::Secret(format!(
            "the secret backend did not answer within {} s",
            limit.as_secs()
        ))),
    }
}

/// Secret command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when configuration cannot be read
/// - [`CliError::ConnectionNotFound`] when the targeted connection does not exist
/// - [`CliError::Secret`] when the configured secret backend is unreachable
///   or the requested operation (get / set / delete / status) fails
pub fn cmd_secret(config_path: Option<&Path>, subcmd: SecretCommands) -> Result<(), CliError> {
    // Every secret subcommand can open a KeePass database, and any of them may
    // block on a hardware-key touch. Install the stderr cue once for all of them.
    rustconn_core::secret::set_touch_observer(Some(Arc::new(StderrTouchCue)));

    match subcmd {
        #[cfg(feature = "secret-management")]
        SecretCommands::Status => cmd_secret_status(config_path),
        #[cfg(feature = "secret-management")]
        SecretCommands::Get {
            connection,
            backend,
        } => cmd_secret_get(config_path, &connection, backend.as_deref()),
        #[cfg(feature = "secret-management")]
        SecretCommands::Set {
            connection,
            user,
            password,
            password_stdin,
            backend,
        } => cmd_secret_set(
            config_path,
            &connection,
            user.as_deref(),
            password,
            password_stdin,
            backend.as_deref(),
        ),
        #[cfg(feature = "secret-management")]
        SecretCommands::Delete {
            connection,
            backend,
        } => cmd_secret_delete(config_path, &connection, backend.as_deref()),
        SecretCommands::VerifyKeepass {
            database,
            key_file,
            yubikey,
        } => cmd_secret_verify_keepass(
            config_path,
            &database,
            key_file.as_deref(),
            yubikey.as_deref(),
        ),
    }
}

/// How long `secret status` waits for one CLI's `--version`.
#[cfg(feature = "secret-management")]
const CLI_VERSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Prints one `secret status` line for a CLI: its `--version` output, or "Not
/// installed" when it cannot be run. `label` carries the column padding.
///
/// `program` is looked up on the GUI's extended PATH, so a CLI RustConn
/// installed itself is found too. A CLI that does not answer within
/// [`CLI_VERSION_TIMEOUT`] is reported as not installed rather than hanging
/// the command.
#[cfg(feature = "secret-management")]
fn print_cli_version(label: &str, program: &str, first_line_only: bool) {
    let waited = std::process::Command::new(program)
        .env("PATH", rustconn_core::cli_download::get_extended_path())
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|child| {
            rustconn_core::proc::wait_bounded(child, CLI_VERSION_TIMEOUT, "secret status --version")
        });
    match waited {
        Ok(rustconn_core::proc::Waited::Exited(output)) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let version = if first_line_only {
                stdout.lines().next().unwrap_or("")
            } else {
                &stdout
            };
            println!("{label}Available ✓ (version {})", version.trim());
        }
        _ => println!("{label}Not installed"),
    }
}

/// The `secret status` text for an answer of the keyring's availability probe.
#[cfg(feature = "secret-management")]
fn keyring_status(availability: &rustconn_core::secret::BackendAvailability) -> &'static str {
    use rustconn_core::secret::BackendAvailability;
    match availability {
        BackendAvailability::Available => "Available ✓",
        BackendAvailability::ServiceUnavailable => "Not available (no keyring service responding)",
        BackendAvailability::ClientMissing => "Not installed",
    }
}

#[cfg(feature = "secret-management")]
fn cmd_secret_status(config_path: Option<&Path>) -> Result<(), CliError> {
    use rustconn_core::secret::{KeePassStatus, SecretBackend};

    println!("Secret Backend Status");
    println!("=====================\n");

    // The keyring backend's own availability probe, the check Settings ▸
    // Secrets makes: the system Keychain on macOS, elsewhere a Secret Service
    // answering on D-Bus. RustConn reaches that service in process through
    // oo7, so whether `secret-tool` is installed says nothing about it.
    #[cfg(target_os = "macos")]
    let (label, keyring) = (
        "Keyring (Keychain):   ",
        rustconn_core::secret::MacOsKeychainBackend::new(),
    );
    #[cfg(not(target_os = "macos"))]
    let (label, keyring) = (
        "Keyring (libsecret):  ",
        rustconn_core::secret::LibSecretBackend::new("rustconn"),
    );
    let availability = secret_runtime()?.block_on(keyring.availability());
    println!("{label}{}", keyring_status(&availability));

    let keepass_status = KeePassStatus::detect();
    if keepass_status.keepassxc_installed {
        let version = keepass_status
            .keepassxc_version
            .as_deref()
            .unwrap_or("unknown");
        println!("KeePassXC:            Available ✓ (version {version})");
        if let Some(ref path) = keepass_status.keepassxc_path {
            println!("  CLI path: {}", path.display());
        }
    } else {
        println!("KeePassXC:            Not installed");
    }

    // `pass --version` prints a banner; its first line carries the version.
    print_cli_version("Bitwarden CLI:        ", "bw", false);
    print_cli_version("1Password CLI:        ", "op", false);
    print_cli_version("Passbolt CLI:         ", "passbolt", false);
    print_cli_version("Pass (passwordstore):  ", "pass", true);
    print_cli_version("Proton Pass CLI:      ", "pass-cli", false);

    let config_manager = create_config_manager(config_path)?;

    if let Ok(settings) = config_manager.load_settings() {
        println!("\nConfiguration:");
        println!(
            "  Preferred backend: {:?}",
            settings.secrets.preferred_backend
        );
        if settings.secrets.kdbx_enabled {
            if let Some(ref path) = settings.secrets.kdbx_path {
                println!("  KDBX database: {}", path.display());
            }
            if let Some(ref key) = settings.secrets.kdbx_key_file {
                println!("  KDBX key file: {}", key.display());
            }
        }
    }

    Ok(())
}

/// Parse backend string into `SecretBackendType`
#[cfg(feature = "secret-management")]
fn parse_backend(b: &str) -> Result<rustconn_core::config::SecretBackendType, CliError> {
    use rustconn_core::config::SecretBackendType;
    match b.to_lowercase().as_str() {
        "keyring" | "libsecret" => Ok(SecretBackendType::LibSecret),
        "keepass" | "kdbx" | "keepassxc" => Ok(SecretBackendType::KdbxFile),
        "bitwarden" | "bw" => Ok(SecretBackendType::Bitwarden),
        "1password" | "onepassword" | "op" => Ok(SecretBackendType::OnePassword),
        "passbolt" => Ok(SecretBackendType::Passbolt),
        "pass" => Ok(SecretBackendType::Pass),
        "proton-pass" | "proton_pass" | "protonpass" | "pass-cli" => {
            Ok(SecretBackendType::ProtonPass)
        }
        // Both file backends already have handlers in get/set/delete; until now
        // there was simply no spelling that reached them.
        "encrypted-file" | "encrypted_file" | "file" => Ok(SecretBackendType::EncryptedFile),
        "portable" | "portable-file" | "portable_file" => {
            Ok(SecretBackendType::PortableEncryptedFile)
        }
        _ => Err(CliError::Secret(format!(
            "Unknown backend: {b}. Use: keyring, keepass, bitwarden, \
             1password, passbolt, pass, proton-pass, encrypted-file, or portable"
        ))),
    }
}

#[cfg(feature = "secret-management")]
#[expect(
    clippy::too_many_lines,
    reason = "get handler dispatches across every backend kind with backend-specific error \
              translation; splitting per backend would duplicate the connection lookup"
)]
fn cmd_secret_get(
    config_path: Option<&Path>,
    connection_name: &str,
    backend: Option<&str>,
) -> Result<(), CliError> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::Credentials;
    use rustconn_core::secret::KeePassStatus;

    let config_manager = create_config_manager(config_path)?;

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;

    let connection = find_connection(&connections, connection_name)?;
    let keepass = KeePassTarget::new(connection, &groups);
    let keepass_key = keepass.entry_key.as_str();

    let settings = config_manager
        .load_settings()
        .map_err(|e| CliError::Config(format!("Failed to load settings: {e}")))?;

    let backend_type = backend
        .map(parse_backend)
        .transpose()?
        .unwrap_or(settings.secrets.preferred_backend);
    let keys = vault_keys(connection, &groups, backend_type);

    match backend_type {
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain => {
            let rt = secret_runtime()?;

            // macOS routes the keyring backend to the system Keychain;
            // LibSecretBackend is not compiled there (R10.1, R10.2).
            #[cfg(target_os = "macos")]
            let backend = rustconn_core::secret::MacOsKeychainBackend::new();
            #[cfg(not(target_os = "macos"))]
            let backend = rustconn_core::secret::LibSecretBackend::new("rustconn");
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!("Password:   ********");
                        if cfg!(target_os = "macos") {
                            println!(
                                "\nUse Keychain Access (service \"rustconn\") to view actual value"
                            );
                        } else {
                            println!("\nUse 'secret-tool' to view actual value");
                        }
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("Keyring error: {e}"))),
            }
        }
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if !settings.secrets.kdbx_enabled {
                return Err(CliError::Secret(
                    "KeePass is not enabled in settings".into(),
                ));
            }
            let kdbx_path = keepass.database(&settings)?;

            let key_file = settings
                .secrets
                .kdbx_key_file
                .as_ref()
                .map(std::path::Path::new);

            let mut result = KeePassStatus::get_password_from_kdbx_with_key(
                kdbx_path,
                settings.secrets.kdbx_password.as_ref(),
                key_file,
                keepass_key,
                Some(connection.protocol.as_str()),
                settings.secrets.kdbx_yubikey_slot.as_deref(),
            );

            // Root-search fallback, mirroring the GUI resolver
            // (`resolve_credentials_blocking_once`): when the user enabled
            // "Search from vault root" and the scoped `RustConn/…` lookup missed,
            // widen to a whole-database search keyed by the connection's name and
            // host as well as the scoped key (issue #353). Read-widening only; it
            // never writes and never prepends `RustConn/`. Keeping `secret get`
            // in step with the resolver means the CLI can diagnose exactly what a
            // connect would find.
            if settings.secrets.kdbx_root_search && matches!(result, Ok(None)) {
                result = KeePassStatus::get_password_from_kdbx_root(
                    kdbx_path,
                    settings.secrets.kdbx_password.as_ref(),
                    key_file,
                    &[
                        keepass_key,
                        connection.host.as_str(),
                        connection.name.as_str(),
                    ],
                    settings.secrets.kdbx_yubikey_slot.as_deref(),
                );
            }

            match result {
                Ok(Some(_)) => {
                    println!("Connection: {}", connection.name);
                    println!(
                        "Username:   {}",
                        connection.username.as_deref().unwrap_or("-")
                    );
                    println!("Password:   ******** (stored in KeePass)");
                    println!("Database:   {}", kdbx_path.display());
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No password found in KeePass database '{}' for '{}'",
                    kdbx_path.display(),
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!(
                    "KeePass error in '{}': {e}",
                    kdbx_path.display()
                ))),
            }
        }
        SecretBackendType::Bitwarden => {
            use rustconn_core::secret::BitwardenBackend;

            let rt = secret_runtime()?;

            let backend = BitwardenBackend::new().with_settings_toggles(&settings.secrets);
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!(
                            "Password:   ******** \
                             (stored in Bitwarden)"
                        );
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found in Bitwarden for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("Bitwarden error: {e}"))),
            }
        }
        SecretBackendType::OnePassword => {
            use rustconn_core::secret::OnePasswordBackend;

            let rt = secret_runtime()?;

            // Token plus the read-only / root-search toggles from settings.
            let backend = OnePasswordBackend::from_secret_settings(&settings.secrets);
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!(
                            "Password:   ******** \
                             (stored in 1Password)"
                        );
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found in 1Password for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("1Password error: {e}"))),
            }
        }
        SecretBackendType::Passbolt => {
            use rustconn_core::secret::PassboltBackend;

            let rt = secret_runtime()?;

            // Server, passphrase and the read-only / root-search toggles.
            let backend = PassboltBackend::from_secret_settings(&settings.secrets);
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!(
                            "Password:   ******** \
                             (stored in Passbolt)"
                        );
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found in Passbolt for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("Passbolt error: {e}"))),
            }
        }
        SecretBackendType::Pass => {
            let rt = secret_runtime()?;

            let backend = create_pass_backend(&settings);
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!(
                            "Password:   ******** \
                             (stored in Pass)"
                        );
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found in Pass for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("Pass error: {e}"))),
            }
        }
        SecretBackendType::ProtonPass => {
            use rustconn_core::secret::ProtonPassBackend;

            let rt = secret_runtime()?;

            // The read-only / root-search toggles from settings; the session
            // itself is pass-cli's own.
            let backend = ProtonPassBackend::from_secret_settings(&settings.secrets);
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!(
                            "Password:   ******** \
                             (stored in Proton Pass)"
                        );
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found in Proton Pass for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("Proton Pass error: {e}"))),
            }
        }
        SecretBackendType::EncryptedFile => {
            use rustconn_core::secret::EncryptedFileBackend;

            let rt = secret_runtime()?;

            let backend = EncryptedFileBackend::new();
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!(
                            "Password:   ******** \
                             (stored in encrypted file)"
                        );
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found in encrypted file for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("Encrypted file error: {e}"))),
            }
        }
        SecretBackendType::PortableEncryptedFile => {
            let backend = open_portable_backend(&settings.secrets)?;
            let rt = secret_runtime()?;
            let result: Result<Option<Credentials>, _> =
                rt.block_on(retrieve_connection_credentials(&backend, &keys, connection));

            match result {
                Ok(Some(creds)) => {
                    println!("Connection: {}", connection.name);
                    if let Some(ref user) = creds.username {
                        println!("Username:   {user}");
                    }
                    if creds.expose_password().is_some() {
                        println!(
                            "Password:   ******** \
                             (stored in portable encrypted file)"
                        );
                    } else {
                        println!("Password:   (not set)");
                    }
                    Ok(())
                }
                Ok(None) => Err(CliError::Secret(format!(
                    "No credentials found in the portable encrypted file for '{}'",
                    connection.name
                ))),
                Err(e) => Err(CliError::Secret(format!("Portable file error: {e}"))),
            }
        }
    }
}

/// Stores a connection's credential in the resolved backend, under the GUI's
/// vault key, and returns the one-line confirmation for the caller to print
/// (`add --print-id` sends it to stderr).
///
/// This is the single store path shared by `secret set` and `add
/// --password-stdin`, so a password provisioned at `add` time lands exactly
/// where the GUI's resolver and a later `secret get` look for it. The
/// `password` is consumed (moved into the backend's `Credentials`) so it is not
/// copied past this call.
///
/// # Errors
///
/// Returns [`CliError::Secret`] when the backend is unreachable, not configured
/// (KeePass without a database), or rejects the write.
#[cfg(feature = "secret-management")]
#[expect(
    clippy::too_many_lines,
    reason = "store dispatches across every backend kind with backend-specific storage \
              paths and construction; splitting per backend would only relocate the arms"
)]
pub(super) fn store_connection_credentials_in_backend(
    settings: &rustconn_core::config::AppSettings,
    backend_type: rustconn_core::config::SecretBackendType,
    keys: &VaultKeys,
    keepass: &KeePassTarget,
    connection: &rustconn_core::models::Connection,
    username_value: &str,
    password_value: secrecy::SecretString,
) -> Result<String, CliError> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::secret::KeePassStatus;
    let user_note = user_note(username_value);

    match backend_type {
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::SecretBackend;

            let rt = secret_runtime()?;

            // macOS routes the keyring backend to the system Keychain;
            // LibSecretBackend is not compiled there (R10.1, R10.2).
            #[cfg(target_os = "macos")]
            let backend = rustconn_core::secret::MacOsKeychainBackend::new();
            #[cfg(not(target_os = "macos"))]
            let backend = rustconn_core::secret::LibSecretBackend::new("rustconn");
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("Keyring error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in Keyring{user_note}",
                connection.name
            ))
        }
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if !settings.secrets.kdbx_enabled {
                return Err(CliError::Secret(
                    "KeePass is not enabled in settings".into(),
                ));
            }
            let kdbx_path = keepass.database(settings)?;

            let key_file = settings
                .secrets
                .kdbx_key_file
                .as_ref()
                .map(std::path::Path::new);

            KeePassStatus::save_password_to_kdbx(
                kdbx_path,
                settings.secrets.kdbx_password.as_ref(),
                key_file,
                &keepass.entry_key,
                username_value,
                &password_value,
                Some(&entry_url(connection)),
                settings.secrets.kdbx_yubikey_slot.as_deref(),
                settings.secrets.kdbx_read_only,
            )
            .map_err(|e| {
                CliError::Secret(format!("KeePass error in '{}': {e}", kdbx_path.display()))
            })?;

            Ok(format!(
                "Stored credentials for '{}' in KeePass database '{}'{user_note}",
                connection.name,
                kdbx_path.display()
            ))
        }
        SecretBackendType::Bitwarden => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::{BitwardenBackend, SecretBackend};

            let rt = secret_runtime()?;

            let backend = BitwardenBackend::new().with_settings_toggles(&settings.secrets);
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("Bitwarden error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in Bitwarden{user_note}",
                connection.name
            ))
        }
        SecretBackendType::OnePassword => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::{OnePasswordBackend, SecretBackend};

            let rt = secret_runtime()?;

            // Token plus the read-only / root-search toggles from settings.
            let backend = OnePasswordBackend::from_secret_settings(&settings.secrets);
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("1Password error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in 1Password{user_note}",
                connection.name
            ))
        }
        SecretBackendType::Passbolt => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::{PassboltBackend, SecretBackend};

            let rt = secret_runtime()?;

            // Server, passphrase and the read-only / root-search toggles.
            let backend = PassboltBackend::from_secret_settings(&settings.secrets);
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("Passbolt error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in Passbolt{user_note}",
                connection.name
            ))
        }
        SecretBackendType::Pass => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::SecretBackend;

            let rt = secret_runtime()?;

            let backend = create_pass_backend(settings);
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("Pass error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in Pass{user_note}",
                connection.name
            ))
        }
        SecretBackendType::ProtonPass => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::{ProtonPassBackend, SecretBackend};

            let rt = secret_runtime()?;

            let backend = ProtonPassBackend::from_secret_settings(&settings.secrets);
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("Proton Pass error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in Proton Pass{user_note}",
                connection.name
            ))
        }
        SecretBackendType::EncryptedFile => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::{EncryptedFileBackend, SecretBackend};

            let rt = secret_runtime()?;

            let backend = EncryptedFileBackend::new();
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("Encrypted file error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in encrypted file{user_note}",
                connection.name
            ))
        }
        SecretBackendType::PortableEncryptedFile => {
            use rustconn_core::models::Credentials;
            use rustconn_core::secret::SecretBackend;

            let rt = secret_runtime()?;

            let backend = open_portable_backend(&settings.secrets)?;
            let creds = Credentials {
                username: Some(username_value.to_string()),
                password: Some(password_value),
                domain: connection.domain.clone(),
            };

            rt.block_on(backend.store(&keys.primary, &creds))
                .map_err(|e| CliError::Secret(format!("Portable file error: {e}")))?;

            Ok(format!(
                "Stored credentials for '{}' in the portable encrypted file{user_note}",
                connection.name
            ))
        }
    }
}

/// ` (user: NAME)` for a store message, or nothing when there is no user
/// name (a VNC or SPICE password has none).
#[cfg(feature = "secret-management")]
fn user_note(username: &str) -> String {
    if username.trim().is_empty() {
        String::new()
    } else {
        format!(" (user: {username})")
    }
}

/// The URL written into a KeePass entry: `protocol://host:port`, or a Web
/// connection's own URL.
#[cfg(feature = "secret-management")]
fn entry_url(connection: &rustconn_core::models::Connection) -> String {
    if matches!(
        connection.protocol_config,
        rustconn_core::models::ProtocolConfig::Web(_)
    ) {
        return connection.host.clone();
    }
    format!(
        "{}://{}",
        connection.protocol.as_str().to_lowercase(),
        crate::util::display_endpoint(connection)
    )
}

/// Promotes a connection's `password_source` to `Vault` when it is still `None`.
///
/// Storing a vault secret for a connection whose source is `None` is pointless:
/// a connect never reads the vault, so the credential just saved would never be
/// used (found while testing issue #353). Only `None` is promoted — an explicit
/// `Prompt`, `Variable`, `Inherit` or `Script` is the user's choice and is left
/// untouched. Shared by `secret set` and `add --password-stdin`.
///
/// # Errors
///
/// Returns [`CliError::Config`] when the connection list cannot be re-saved.
#[cfg(feature = "secret-management")]
pub(super) fn promote_password_source_to_vault(
    config_manager: &rustconn_core::config::ConfigManager,
    connection_id: uuid::Uuid,
) -> Result<bool, CliError> {
    let (mut connections, loaded) = crate::util::connections_to_edit(config_manager)?;
    if let Some(conn) = connections.iter_mut().find(|c| c.id == connection_id)
        && conn.password_source == rustconn_core::models::PasswordSource::None
    {
        conn.password_source = rustconn_core::models::PasswordSource::Vault;
        // When another process edited this connection meanwhile, the merged
        // save keeps the edit with the later `updated_at`.
        conn.touch();
        loaded.save(config_manager, &connections)?;
        return Ok(true);
    }
    Ok(false)
}

/// Resolves the vault key material (GUI primary + legacy keys, and the KeePass
/// entry and database) for a connection, so `add --password-stdin` stores
/// under exactly the keys `secret set` and the GUI use.
#[cfg(feature = "secret-management")]
pub(super) fn vault_keys_and_keepass_key(
    connection: &rustconn_core::models::Connection,
    groups: &[rustconn_core::models::ConnectionGroup],
    backend_type: rustconn_core::config::SecretBackendType,
) -> (VaultKeys, KeePassTarget) {
    (
        vault_keys(connection, groups, backend_type),
        KeePassTarget::new(connection, groups),
    )
}

/// Parses an optional backend name, defaulting to the preferred backend.
///
/// # Errors
///
/// Returns [`CliError::Secret`] when the name is not a known backend.
#[cfg(feature = "secret-management")]
pub(super) fn resolve_backend_type(
    backend: Option<&str>,
    settings: &rustconn_core::config::AppSettings,
) -> Result<rustconn_core::config::SecretBackendType, CliError> {
    Ok(backend
        .map(parse_backend)
        .transpose()?
        .unwrap_or(settings.secrets.preferred_backend))
}

#[cfg(feature = "secret-management")]
fn cmd_secret_set(
    config_path: Option<&Path>,
    connection_name: &str,
    username: Option<&str>,
    password_arg: Option<String>,
    password_stdin: bool,
    backend: Option<&str>,
) -> Result<(), CliError> {
    use zeroize::Zeroizing;

    if password_arg.is_some() {
        eprintln!(
            "Warning: --password is deprecated and insecure (visible in \
             /proc/cmdline). Use --password-stdin or interactive prompt instead."
        );
    }

    // Wrap the argv password in Zeroizing immediately to minimize plain-heap lifetime.
    let password_zeroizing: Option<Zeroizing<String>> = password_arg.map(Zeroizing::new);

    let config_manager = create_config_manager(config_path)?;

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;

    let connection = find_connection(&connections, connection_name)?;
    let keepass = KeePassTarget::new(connection, &groups);

    let settings = config_manager
        .load_settings()
        .map_err(|e| CliError::Config(format!("Failed to load settings: {e}")))?;

    let backend_type = backend
        .map(parse_backend)
        .transpose()?
        .unwrap_or(settings.secrets.preferred_backend);
    let keys = vault_keys(connection, &groups, backend_type);
    warn_shared_key(
        backend_type,
        &keys.primary,
        &connections_sharing_key(
            &keys.primary,
            connection,
            &connections,
            &groups,
            backend_type,
        ),
    );

    let password_value = if let Some(pwd) = password_zeroizing {
        secrecy::SecretString::from(pwd.as_str())
    } else if password_stdin {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        let line = Zeroizing::new(
            stdin
                .lock()
                .lines()
                .next()
                .ok_or_else(|| CliError::Secret("No input on stdin".to_string()))?
                .map_err(|e| CliError::Secret(format!("Failed to read stdin: {e}")))?,
        );
        secrecy::SecretString::from(line.as_str())
    } else {
        eprint!("Enter password for '{}': ", connection.name);
        let prompted = Zeroizing::new(
            rpassword::read_password()
                .map_err(|e| CliError::Secret(format!("Failed to read password: {e}")))?,
        );
        secrecy::SecretString::from(prompted.as_str())
    };

    let username_value = username
        .map(String::from)
        .or_else(|| connection.username.clone())
        .unwrap_or_default();

    // Needed after the store to mark the connection as vault-backed.
    let connection_id = connection.id;

    let stored = store_connection_credentials_in_backend(
        &settings,
        backend_type,
        &keys,
        &keepass,
        connection,
        &username_value,
        password_value,
    )?;
    println!("{stored}");

    if promote_password_source_to_vault(&config_manager, connection_id)? {
        println!("Set password source to Vault for this connection.");
    }

    Ok(())
}

/// Removes the vault credential of a connection that `delete` is about to drop.
///
/// Called before the connection leaves the configuration, while its vault key
/// can still be resolved. Does nothing unless the password source is the vault.
/// A key shared with a remaining connection (the keyring backends key by name
/// only) is left alone, since removing it would take the other connection's
/// credential with it.
///
/// # Errors
/// Returns [`CliError::Secret`] when the backend refuses the removal; the caller
/// reports it and still deletes the connection.
#[cfg(feature = "secret-management")]
pub(super) fn remove_credentials_of_deleted(
    config_path: Option<&Path>,
    connection_id: &str,
) -> Result<(), CliError> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::PasswordSource;

    let config_manager = create_config_manager(config_path)?;
    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;
    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;
    let connection = find_connection(&connections, connection_id)?;
    if connection.password_source != PasswordSource::Vault {
        return Ok(());
    }
    let settings = config_manager
        .load_settings()
        .map_err(|e| CliError::Config(format!("Failed to load settings: {e}")))?;
    let backend_type = settings.secrets.preferred_backend;
    let keys = vault_keys(connection, &groups, backend_type);
    let sharing = connections_sharing_key(
        &keys.primary,
        connection,
        &connections,
        &groups,
        backend_type,
    );
    if !sharing.is_empty()
        && !matches!(
            backend_type,
            SecretBackendType::KdbxFile | SecretBackendType::KeePassXc
        )
    {
        eprintln!(
            "Note: the vault key '{}' is shared with another connection, so the stored \
             credential was kept.",
            keys.primary
        );
        return Ok(());
    }
    cmd_secret_delete(config_path, connection_id, None)
}

#[cfg(feature = "secret-management")]
#[expect(
    clippy::too_many_lines,
    reason = "delete handler dispatches across every backend kind; splitting per backend \
              would duplicate the connection lookup and confirmation prompt"
)]
fn cmd_secret_delete(
    config_path: Option<&Path>,
    connection_name: &str,
    backend: Option<&str>,
) -> Result<(), CliError> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::secret::{KeePassHierarchy, KeePassStatus};

    let config_manager = create_config_manager(config_path)?;

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;

    let connection = find_connection(&connections, connection_name)?;
    let keepass_base = KeePassHierarchy::build_entry_path(connection, &groups);
    let keepass_entry_path = format!(
        "{} ({})",
        keepass_base,
        connection.protocol.as_str().to_lowercase()
    );

    let settings = config_manager
        .load_settings()
        .map_err(|e| CliError::Config(format!("Failed to load settings: {e}")))?;

    let backend_type = backend
        .map(parse_backend)
        .transpose()?
        .unwrap_or(settings.secrets.preferred_backend);
    let keys = vault_keys(connection, &groups, backend_type);
    warn_shared_key(
        backend_type,
        &keys.primary,
        &connections_sharing_key(
            &keys.primary,
            connection,
            &connections,
            &groups,
            backend_type,
        ),
    );

    match backend_type {
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain => {
            let rt = secret_runtime()?;

            // macOS routes the keyring backend to the system Keychain;
            // LibSecretBackend is not compiled there (R10.1, R10.2).
            #[cfg(target_os = "macos")]
            let backend = rustconn_core::secret::MacOsKeychainBackend::new();
            #[cfg(not(target_os = "macos"))]
            let backend = rustconn_core::secret::LibSecretBackend::new("rustconn");
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("Keyring error: {e}")))?;

            println!("Deleted credentials for '{}' from Keyring", connection.name);
            Ok(())
        }
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if !settings.secrets.kdbx_enabled {
                return Err(CliError::Secret(
                    "KeePass is not enabled in settings".into(),
                ));
            }
            let keepass = KeePassTarget::new(connection, &groups);
            let kdbx_path = keepass.database(&settings)?;

            let key_file = settings
                .secrets
                .kdbx_key_file
                .as_ref()
                .map(std::path::Path::new);

            KeePassStatus::delete_entry_from_kdbx(
                kdbx_path,
                settings.secrets.kdbx_password.as_ref(),
                key_file,
                &keepass_entry_path,
                settings.secrets.kdbx_yubikey_slot.as_deref(),
                settings.secrets.kdbx_read_only,
            )
            .map_err(|e| {
                CliError::Secret(format!("KeePass error in '{}': {e}", kdbx_path.display()))
            })?;

            println!(
                "Deleted credentials for '{}' from KeePass database '{}'",
                connection.name,
                kdbx_path.display()
            );
            Ok(())
        }
        SecretBackendType::Bitwarden => {
            use rustconn_core::secret::BitwardenBackend;

            let rt = secret_runtime()?;

            let backend = BitwardenBackend::new().with_settings_toggles(&settings.secrets);
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("Bitwarden error: {e}")))?;

            println!(
                "Deleted credentials for '{}' from Bitwarden",
                connection.name
            );
            Ok(())
        }
        SecretBackendType::OnePassword => {
            use rustconn_core::secret::OnePasswordBackend;

            let rt = secret_runtime()?;

            // Token plus the read-only / root-search toggles from settings.
            let backend = OnePasswordBackend::from_secret_settings(&settings.secrets);
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("1Password error: {e}")))?;

            println!(
                "Deleted credentials for '{}' from 1Password",
                connection.name
            );
            Ok(())
        }
        SecretBackendType::Passbolt => {
            use rustconn_core::secret::PassboltBackend;

            let rt = secret_runtime()?;

            // Server, passphrase and the read-only / root-search toggles.
            let backend = PassboltBackend::from_secret_settings(&settings.secrets);
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("Passbolt error: {e}")))?;

            println!(
                "Deleted credentials for '{}' from Passbolt",
                connection.name
            );
            Ok(())
        }
        SecretBackendType::Pass => {
            let rt = secret_runtime()?;

            let backend = create_pass_backend(&settings);
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("Pass error: {e}")))?;

            println!("Deleted credentials for '{}' from Pass", connection.name);
            Ok(())
        }
        SecretBackendType::ProtonPass => {
            use rustconn_core::secret::ProtonPassBackend;

            let rt = secret_runtime()?;

            let backend = ProtonPassBackend::from_secret_settings(&settings.secrets);
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("Proton Pass error: {e}")))?;

            println!(
                "Deleted credentials for '{}' from Proton Pass",
                connection.name
            );
            Ok(())
        }
        SecretBackendType::EncryptedFile => {
            use rustconn_core::secret::EncryptedFileBackend;

            let rt = secret_runtime()?;

            let backend = EncryptedFileBackend::new();
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("Encrypted file error: {e}")))?;

            println!(
                "Deleted credentials for '{}' from encrypted file",
                connection.name
            );
            Ok(())
        }
        SecretBackendType::PortableEncryptedFile => {
            let backend = open_portable_backend(&settings.secrets)?;
            let rt = secret_runtime()?;
            rt.block_on(delete_connection_credentials(&backend, &keys))
                .map_err(|e| CliError::Secret(format!("Portable file error: {e}")))?;

            println!(
                "Deleted credentials for '{}' from the portable encrypted file",
                connection.name
            );
            Ok(())
        }
    }
}

/// Builds an unlocked portable backend from settings, prompting if needed.
///
/// Resolution order mirrors what the GUI does at startup: the machine-local
/// encrypted copy first, then the system keyring, then an interactive prompt.
/// The passphrase is verified against the store before the caller uses it, so a
/// typo fails with "incorrect passphrase" instead of creating a second key
/// inside a file that already has one.
///
/// # Errors
/// Returns [`CliError::Secret`] if no passphrase can be obtained (for example a
/// non-interactive shell with nothing persisted) or if it does not open the file.
#[cfg(feature = "secret-management")]
fn open_portable_backend(
    settings: &rustconn_core::config::SecretSettings,
) -> Result<rustconn_core::secret::PortableEncryptedFileBackend, CliError> {
    use rustconn_core::secret::{
        PortableEncryptedFileBackend, resolve_portable_store_path, verify_portable_passphrase,
    };
    use zeroize::Zeroizing;

    let path = resolve_portable_store_path(settings.portable_file_path.as_deref());

    // Where the passphrase came from decides what a rejection means. One the user
    // just typed is a typo; one restored from disk is a stale saved copy, and
    // telling that user their passphrase is "incorrect" names something they never
    // entered and offers nothing to do about it.
    let mut passphrase_was_restored = true;
    let passphrase = if let Some(ref existing) = settings.portable_passphrase {
        existing.clone()
    } else if let Some(restored) = restore_portable_passphrase(settings) {
        restored
    } else {
        passphrase_was_restored = false;
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return Err(CliError::Secret(
                "The portable credential file needs a passphrase and there is no terminal \
                 to ask on. Store it with \"Save passphrase\" in Settings ▸ Secrets, or run \
                 this command interactively."
                    .to_string(),
            ));
        }
        eprint!("Enter passphrase for '{}': ", path.display());
        let prompted = Zeroizing::new(
            rpassword::read_password()
                .map_err(|e| CliError::Secret(format!("Failed to read passphrase: {e}")))?,
        );

        // Creating a new store means whatever was typed becomes the passphrase,
        // with nothing to check it against. A typo there is unrecoverable: the
        // file is written, the intended passphrase never opens it, and there is
        // no recovery path. The GUI guards this with a confirmation entry; the
        // CLI has to ask twice for the same reason.
        if !path.exists() {
            eprintln!(
                "'{}' does not exist yet and will be created. There is no way to recover \
                 this passphrase if it is lost.",
                path.display()
            );
            eprint!("Confirm passphrase: ");
            let confirm = Zeroizing::new(
                rpassword::read_password()
                    .map_err(|e| CliError::Secret(format!("Failed to read passphrase: {e}")))?,
            );
            if confirm.as_str() != prompted.as_str() {
                return Err(CliError::Secret(
                    "The two passphrases do not match; nothing was written.".to_string(),
                ));
            }
        }

        secrecy::SecretString::from(prompted.as_str())
    };

    verify_portable_passphrase(&path, &passphrase).map_err(|e| {
        // The remembered copy is only rewritten when Settings is saved, so a
        // passphrase changed in the GUI and not yet saved lands here on every
        // machine that remembered the old one. That is the common cause, and
        // "incorrect passphrase" describes it from the file's point of view
        // rather than the user's.
        if passphrase_was_restored
            && matches!(e, rustconn_core::error::SecretError::IncorrectPassphrase)
        {
            return CliError::Secret(format!(
                "The saved passphrase no longer opens '{}'. If it was changed in \
                 Settings ▸ Secrets ▸ Change Passphrase, save the settings there so the \
                 copy kept on this computer is updated too.",
                path.display()
            ));
        }
        CliError::Secret(format!("Cannot open portable credential file: {e}"))
    })?;

    let backend = PortableEncryptedFileBackend::with_path(path);
    backend.set_passphrase(passphrase);
    Ok(backend)
}

/// Recovers a stored portable passphrase without prompting.
///
/// Tries the machine-local encrypted copy, then the system keyring under the
/// same 5-second ceiling the GUI uses, so an unresponsive Secret Service falls
/// through to the prompt instead of hanging the command.
#[cfg(feature = "secret-management")]
fn restore_portable_passphrase(
    settings: &rustconn_core::config::SecretSettings,
) -> Option<secrecy::SecretString> {
    let mut probe = settings.clone();
    if probe.decrypt_portable_passphrase() {
        return probe.portable_passphrase;
    }
    if !settings.portable_save_to_keyring {
        return None;
    }

    let rt = secret_runtime().ok()?;
    match rt.block_on(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            rustconn_core::secret::get_portable_passphrase_from_keyring(),
        )
        .await
    }) {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "Portable passphrase lookup failed");
            None
        }
        Err(_elapsed) => {
            tracing::warn!("Keyring query for the portable passphrase timed out after 5s");
            None
        }
    }
}

fn cmd_secret_verify_keepass(
    _config_path: Option<&Path>,
    database: &Path,
    key_file: Option<&Path>,
    yubikey: Option<&str>,
) -> Result<(), CliError> {
    use rustconn_core::secret::KeePassStatus;

    KeePassStatus::validate_kdbx_path(database)
        .map_err(|e| CliError::Secret(format!("Invalid database: {e}")))?;

    if yubikey.is_some() {
        println!("Touch your YubiKey when it blinks…");
    }

    // A YubiKey slot alone (no key file) still authenticates the database, so a
    // key-file-less run is only password-only when there is also no YubiKey.
    if let Some(kf) = key_file {
        if !kf.exists() {
            return Err(CliError::Secret(format!(
                "Key file not found: {}",
                kf.display()
            )));
        }

        KeePassStatus::verify_kdbx_credentials(database, None, Some(kf), yubikey)
            .map_err(|e| CliError::Secret(format!("Verification failed: {e}")))?;

        println!(
            "✓ KeePass database verified successfully \
             (using key file)"
        );
        println!("  Database: {}", database.display());
        println!("  Key file: {}", kf.display());
    } else if yubikey.is_some() {
        // YubiKey-only (no key file): try without a password first; the slot is
        // the second (or only) factor.
        KeePassStatus::verify_kdbx_credentials(database, None, None, yubikey)
            .map_err(|e| CliError::Secret(format!("Verification failed: {e}")))?;

        println!("✓ KeePass database verified successfully (using YubiKey)");
        println!("  Database: {}", database.display());
    } else {
        eprint!("Enter database password: ");
        let password = rpassword::read_password()
            .map_err(|e| CliError::Secret(format!("Failed to read password: {e}")))?;
        let password = secrecy::SecretString::from(password);

        KeePassStatus::verify_kdbx_credentials(database, Some(&password), None, yubikey)
            .map_err(|e| CliError::Secret(format!("Verification failed: {e}")))?;

        println!("✓ KeePass database verified successfully");
        println!("  Database: {}", database.display());
    }

    Ok(())
}
#[cfg(all(test, feature = "secret-management"))]
mod vault_key_tests {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::{Connection, ConnectionGroup};

    use super::{VaultKeys, connections_sharing_key, vault_keys};

    /// The reporter's connection from issue #353: `hanfile03` in groups
    /// `AME/DE/11`.
    fn grouped_rdp() -> (Connection, Vec<ConnectionGroup>) {
        let ame = ConnectionGroup::new("AME".to_string());
        let de = ConnectionGroup::with_parent("DE".to_string(), ame.id);
        let eleven = ConnectionGroup::with_parent("11".to_string(), de.id);
        let mut conn = Connection::new_rdp(
            "hanfile03".to_string(),
            "hanfile03.aag.local".to_string(),
            3389,
        );
        conn.group_id = Some(eleven.id);
        (conn, vec![ame, de, eleven])
    }

    /// `secret get` reads, and `secret set` writes, under the key the GUI saves
    /// and resolves with — `rustconn/{name}` — and not under `{name} (rdp)`,
    /// which only this command ever used.
    #[test]
    fn cli_backends_use_the_guis_flat_key() {
        let (conn, groups) = grouped_rdp();
        for backend in [
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
            SecretBackendType::EncryptedFile,
            SecretBackendType::PortableEncryptedFile,
        ] {
            assert_eq!(
                vault_keys(&conn, &groups, backend).primary,
                "rustconn/hanfile03",
                "{backend:?}"
            );
        }
    }

    /// Credentials an older release wrote stay reachable: the GUI's UUID key,
    /// and the `{name} ({protocol})` key the old `secret set` used.
    #[test]
    fn older_cli_keys_are_kept_as_legacy() {
        let (conn, groups) = grouped_rdp();
        let keys = vault_keys(&conn, &groups, SecretBackendType::Bitwarden);
        assert_eq!(
            keys,
            VaultKeys {
                primary: "rustconn/hanfile03".to_string(),
                legacy: vec![conn.id.to_string(), "hanfile03 (rdp)".to_string()],
            }
        );
    }

    /// The old command never wrote `{name} ({protocol})` to 1Password or
    /// Passbolt — it used the UUID — so `delete` must not go looking for it
    /// there.
    #[test]
    fn onepassword_and_passbolt_get_no_name_protocol_key() {
        let (conn, groups) = grouped_rdp();
        for backend in [
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::ProtonPass,
        ] {
            assert_eq!(
                vault_keys(&conn, &groups, backend).legacy,
                vec![conn.id.to_string()],
                "{backend:?}"
            );
        }
    }

    /// The keyring key is the one the GUI saves under (group path, no import
    /// sanitising), and the legacy list is the GUI's cleanup list.
    #[test]
    fn keyring_uses_the_guis_key_list() {
        let (conn, groups) = grouped_rdp();
        let keys = vault_keys(&conn, &groups, SecretBackendType::LibSecret);
        assert_eq!(keys.primary, "RustConn/AME/DE/11/hanfile03 (rdp)");
        assert_eq!(
            keys.legacy,
            vec![
                "hanfile03 (rdp)".to_string(),
                "rustconn/hanfile03".to_string(),
                conn.id.to_string(),
            ]
        );
    }

    /// Two connections with one name share `rustconn/{name}`, so `set`/`delete`
    /// on one must say it reaches the other. A different name does not.
    #[test]
    fn same_named_connections_are_reported_as_sharing_the_key() {
        let (conn, groups) = grouped_rdp();
        let twin = Connection::new_ssh("hanfile03".to_string(), "other".to_string(), 22);
        let other = Connection::new_ssh("web".to_string(), "web".to_string(), 22);
        let all = vec![conn.clone(), twin.clone(), other];
        let keys = vault_keys(&conn, &groups, SecretBackendType::Bitwarden);
        let sharing = connections_sharing_key(
            &keys.primary,
            &conn,
            &all,
            &groups,
            SecretBackendType::Bitwarden,
        );
        assert_eq!(sharing.len(), 1);
        assert_eq!(sharing[0].id, twin.id);
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod keepass_target_tests {
    use std::path::{Path, PathBuf};

    use rustconn_core::config::AppSettings;
    use rustconn_core::models::{Connection, ConnectionGroup};

    use super::KeePassTarget;

    fn settings_with_global(path: Option<&str>) -> AppSettings {
        let mut settings = AppSettings::default();
        settings.secrets.kdbx_path = path.map(PathBuf::from);
        settings
    }

    /// Issue #411: `secret set/get/delete` open the database the connection
    /// resolves to — its own, then its group chain's — before the global one.
    #[test]
    fn the_connections_own_database_wins_then_the_groups_then_the_global() {
        let mut parent = ConnectionGroup::new("Prod".to_string());
        parent.kdbx_path_override = Some(PathBuf::from("/vaults/prod.kdbx"));
        let child = ConnectionGroup::with_parent("Web".to_string(), parent.id);
        let groups = vec![parent, child.clone()];
        let settings = settings_with_global(Some("/vaults/global.kdbx"));

        let mut conn = Connection::new_ssh("web1".to_string(), "10.0.0.1".to_string(), 22);
        assert_eq!(
            KeePassTarget::new(&conn, &groups)
                .database(&settings)
                .expect("global database"),
            Path::new("/vaults/global.kdbx"),
        );

        conn.group_id = Some(child.id);
        assert_eq!(
            KeePassTarget::new(&conn, &groups)
                .database(&settings)
                .expect("inherited database"),
            Path::new("/vaults/prod.kdbx"),
        );

        conn.kdbx_path_override = Some(PathBuf::from("/vaults/web1.kdbx"));
        let target = KeePassTarget::new(&conn, &groups);
        assert_eq!(
            target.database(&settings).expect("own database"),
            Path::new("/vaults/web1.kdbx"),
        );
        assert_eq!(target.entry_key, "Prod/Web/web1 (ssh)");
    }

    #[test]
    fn no_database_anywhere_is_an_error() {
        let conn = Connection::new_ssh("web1".to_string(), "10.0.0.1".to_string(), 22);
        assert!(
            KeePassTarget::new(&conn, &[])
                .database(&settings_with_global(None))
                .is_err()
        );
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod store_message_tests {
    use rustconn_core::models::{Connection, ProtocolConfig, WebConfig};

    /// M2: a VNC or SPICE password has no user, and the message printed
    /// `(user: )` for it.
    #[test]
    fn a_store_message_names_a_user_only_when_there_is_one() {
        assert_eq!(super::user_note("admin"), " (user: admin)");
        assert_eq!(super::user_note(""), "");
        assert_eq!(super::user_note("  "), "");
    }

    #[test]
    fn a_keepass_entry_url_has_one_port() {
        let ssh = Connection::new_ssh("s".into(), "10.0.0.5".into(), 2222);
        assert_eq!(super::entry_url(&ssh), "ssh://10.0.0.5:2222");
        let web = Connection::new(
            "w".into(),
            "https://203.0.113.10:9090".into(),
            443,
            ProtocolConfig::Web(WebConfig::default()),
        );
        assert_eq!(super::entry_url(&web), "https://203.0.113.10:9090");
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod keyring_status_tests {
    use rustconn_core::secret::BackendAvailability;

    use super::keyring_status;

    /// The keyring line reports the keyring's own availability probe, as
    /// Settings ▸ Secrets does. It used to look for `secret-tool` on `PATH` and
    /// print "Not available (secret-tool not found)" on Linux without that
    /// program, although RustConn reaches the keyring without it.
    #[test]
    fn the_keyring_line_follows_the_keyring_probe() {
        assert_eq!(
            keyring_status(&BackendAvailability::Available),
            "Available ✓"
        );
        assert_eq!(
            keyring_status(&BackendAvailability::ServiceUnavailable),
            "Not available (no keyring service responding)"
        );
        assert_eq!(
            keyring_status(&BackendAvailability::ClientMissing),
            "Not installed"
        );
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod generic_move_tests {
    use std::time::Duration;

    use rustconn_core::models::Connection;

    use super::{KeyMove, migrate_each, secret_runtime, vault_call};
    use crate::error::CliError;

    #[test]
    fn a_hung_backend_call_ends_as_a_secret_error() {
        let rt = secret_runtime().unwrap();
        let hung = std::future::pending::<Result<(), String>>();
        let err = vault_call(rt, Duration::from_millis(20), hung).unwrap_err();
        assert!(matches!(err, CliError::Secret(ref m) if m.contains("did not answer")));
    }

    #[test]
    fn a_failed_backend_call_keeps_its_message() {
        let rt = secret_runtime().unwrap();
        let failed = async { Err::<(), _>("locked") };
        let err = vault_call(rt, Duration::from_secs(1), failed).unwrap_err();
        assert!(matches!(err, CliError::Secret(ref m) if m == "locked"));
    }

    #[test]
    fn one_failed_move_does_not_stop_the_next() {
        let conns: Vec<Connection> = ["one", "two", "three"]
            .into_iter()
            .map(|n| Connection::new_ssh(n.to_string(), "10.0.0.1".to_string(), 22))
            .collect();
        let moves: Vec<KeyMove<'_>> = conns
            .iter()
            .map(|c| KeyMove {
                before: c,
                after: c,
            })
            .collect();
        let mut attempted = Vec::new();
        migrate_each(&moves, |m| {
            attempted.push(m.after.name.clone());
            if m.after.name == "one" {
                Err(CliError::Secret("locked".into()))
            } else {
                Ok(())
            }
        });
        assert_eq!(attempted, ["one", "two", "three"]);
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod key_move_tests {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource};

    use super::key_moves;

    fn setup() -> (Connection, ConnectionGroup, ConnectionGroup) {
        let prod = ConnectionGroup::new("Prod".to_string());
        let dev = ConnectionGroup::new("Dev".to_string());
        let mut conn = Connection::new_ssh("db".to_string(), "10.0.0.5".to_string(), 22);
        conn.group_id = Some(prod.id);
        conn.password_source = PasswordSource::Vault;
        (conn, prod, dev)
    }

    fn moved(
        backend: SecretBackendType,
        before: &Connection,
        old_groups: &[ConnectionGroup],
        after: &Connection,
        new_groups: &[ConnectionGroup],
    ) -> usize {
        key_moves(
            backend,
            std::slice::from_ref(before),
            old_groups,
            std::slice::from_ref(after),
            new_groups,
        )
        .len()
    }

    /// A group move strands the password on the keyring, the Keychain and
    /// KeePass, whose keys carry the group path, and on no flat backend.
    #[test]
    fn a_group_move_moves_only_path_keyed_backends() {
        let (before, prod, dev) = setup();
        let groups = [prod, dev.clone()];
        let mut after = before.clone();
        after.group_id = Some(dev.id);
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::KeePassXc,
            SecretBackendType::KdbxFile,
        ] {
            assert_eq!(
                moved(backend, &before, &groups, &after, &groups),
                1,
                "{backend:?}"
            );
        }
        for backend in [SecretBackendType::Bitwarden, SecretBackendType::Pass] {
            assert_eq!(
                moved(backend, &before, &groups, &after, &groups),
                0,
                "{backend:?}"
            );
        }
    }

    /// A rename changes the key on every backend.
    #[test]
    fn a_rename_moves_every_backend() {
        let (before, prod, dev) = setup();
        let groups = [prod, dev];
        let mut after = before.clone();
        after.name = "db-new".to_string();
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::KeePassXc,
            SecretBackendType::Bitwarden,
            SecretBackendType::Pass,
        ] {
            assert_eq!(
                moved(backend, &before, &groups, &after, &groups),
                1,
                "{backend:?}"
            );
        }
    }

    /// Renaming the group the connection sits in moves a path-keyed key.
    #[test]
    fn a_group_rename_moves_the_connections_beneath_it() {
        let (conn, prod, dev) = setup();
        let old_groups = [prod.clone(), dev.clone()];
        let mut renamed = prod;
        renamed.name = "Production".to_string();
        let new_groups = [renamed, dev];
        assert_eq!(
            moved(
                SecretBackendType::LibSecret,
                &conn,
                &old_groups,
                &conn,
                &new_groups
            ),
            1
        );
        assert_eq!(
            moved(
                SecretBackendType::Bitwarden,
                &conn,
                &old_groups,
                &conn,
                &new_groups
            ),
            0
        );
    }

    /// No stored password, no unchanged key, no move.
    #[test]
    fn nothing_moves_without_a_vault_password_or_a_key_change() {
        let (mut before, prod, dev) = setup();
        let groups = [prod, dev.clone()];
        assert_eq!(
            moved(
                SecretBackendType::LibSecret,
                &before,
                &groups,
                &before,
                &groups
            ),
            0
        );
        before.password_source = PasswordSource::Prompt;
        let mut after = before.clone();
        after.group_id = Some(dev.id);
        assert_eq!(
            moved(
                SecretBackendType::LibSecret,
                &before,
                &groups,
                &after,
                &groups
            ),
            0
        );
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod group_key_move_tests {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::{ConnectionGroup, PasswordSource};

    use super::group_key_moves;

    /// Root -> Child -> Leaf, each with a Vault password.
    fn tree() -> Vec<ConnectionGroup> {
        let root = ConnectionGroup::new("Root".to_string());
        let child = ConnectionGroup::with_parent("Child".to_string(), root.id);
        let leaf = ConnectionGroup::with_parent("Leaf".to_string(), child.id);
        let mut groups = vec![root, child, leaf];
        for g in &mut groups {
            g.password_source = Some(PasswordSource::Vault);
        }
        groups
    }

    fn names(
        backend: SecretBackendType,
        old: &[ConnectionGroup],
        new: &[ConnectionGroup],
    ) -> Vec<String> {
        let mut v: Vec<_> = group_key_moves(backend, old, new)
            .iter()
            .map(|m| m.after.name.clone())
            .collect();
        v.sort();
        v
    }

    /// Renaming the root changes the path of the root and of every group below.
    #[test]
    fn a_root_rename_moves_the_group_and_every_descendant() {
        let old = tree();
        let mut new = old.clone();
        new[0].name = "Top".to_string();
        assert_eq!(
            names(SecretBackendType::KeePassXc, &old, &new),
            ["Child", "Leaf", "Top"]
        );
    }

    /// Renaming a middle group leaves the root alone.
    #[test]
    fn a_nested_rename_leaves_the_ancestors() {
        let old = tree();
        let mut new = old.clone();
        new[1].name = "Kid".to_string();
        assert_eq!(
            names(SecretBackendType::KdbxFile, &old, &new),
            ["Kid", "Leaf"]
        );
    }

    /// Re-parenting a middle group to the top moves it and the group below it.
    #[test]
    fn a_reparent_moves_the_group_and_its_descendants() {
        let old = tree();
        let mut new = old.clone();
        new[1].parent_id = None;
        assert_eq!(
            names(SecretBackendType::KeePassXc, &old, &new),
            ["Child", "Leaf"]
        );
    }

    /// A group without a Vault password has no entry to move.
    #[test]
    fn a_group_without_a_vault_password_is_skipped() {
        let mut old = tree();
        old[1].password_source = Some(PasswordSource::Prompt);
        old[2].password_source = None;
        let mut new = old.clone();
        new[0].name = "Top".to_string();
        assert_eq!(names(SecretBackendType::KeePassXc, &old, &new), ["Top"]);
    }

    /// Off KeePass a group credential is keyed by UUID: nothing moves.
    #[test]
    fn other_backends_key_groups_by_uuid_and_move_nothing() {
        let old = tree();
        let mut new = old.clone();
        new[0].name = "Top".to_string();
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::Bitwarden,
            SecretBackendType::Pass,
        ] {
            assert!(names(backend, &old, &new).is_empty(), "{backend:?}");
        }
    }

    /// No change, and a group that did not exist before, move nothing.
    #[test]
    fn unchanged_and_new_groups_are_skipped() {
        let old = tree();
        assert!(names(SecretBackendType::KeePassXc, &old, &old).is_empty());
        let mut new = old.clone();
        let mut fresh = ConnectionGroup::new("Fresh".to_string());
        fresh.password_source = Some(PasswordSource::Vault);
        new.push(fresh);
        assert!(names(SecretBackendType::KeePassXc, &old, &new).is_empty());
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod kdbx_copy_tests {
    use std::cell::RefCell;
    use std::path::Path;

    use secrecy::{ExposeSecret, SecretString};

    use super::{
        CopyOutcome, EntryStore, KdbxEntryMove, KdbxMovePlan, copy_then_delete, kdbx_move_plan,
        move_each,
    };

    const OLD: &str = "/vault/old.kdbx";
    const NEW: &str = "/vault/new.kdbx";

    /// An in-memory pair of databases that records every call in order.
    #[derive(Default)]
    struct Fake {
        entries: RefCell<Vec<(String, String, String)>>,
        calls: RefCell<Vec<String>>,
        fail_read_on: Option<&'static str>,
        fail_save: bool,
        fail_delete: bool,
        /// Entry names whose rename fails, like `keepassxc-cli mv` of a missing one.
        fail_rename_of: Vec<&'static str>,
    }

    impl Fake {
        fn with(db: &str, name: &str, password: &str) -> Self {
            let fake = Self::default();
            fake.entries
                .borrow_mut()
                .push((db.into(), name.into(), password.into()));
            fake
        }

        fn has(&self, db: &str, name: &str) -> Option<String> {
            self.entries
                .borrow()
                .iter()
                .find(|(d, n, _)| d == db && n == name)
                .map(|(_, _, p)| p.clone())
        }
    }

    impl EntryStore for Fake {
        fn read(&self, db: &Path, name: &str) -> Result<Option<SecretString>, String> {
            let db = db.to_string_lossy();
            let db = db.as_ref();
            self.calls.borrow_mut().push(format!("read {db}"));
            if self.fail_read_on == Some(db) {
                return Err("cannot unlock".into());
            }
            Ok(self.has(db, name).map(SecretString::from))
        }

        fn save(&self, db: &Path, name: &str, password: &SecretString) -> Result<(), String> {
            let db = db.to_string_lossy();
            let db = db.as_ref();
            self.calls.borrow_mut().push(format!("save {db}"));
            if self.fail_save {
                return Err("disk full".into());
            }
            self.entries.borrow_mut().push((
                db.into(),
                name.into(),
                password.expose_secret().to_string(),
            ));
            Ok(())
        }

        fn delete(&self, db: &Path, name: &str) -> Result<(), String> {
            let db = db.to_string_lossy();
            let db = db.as_ref();
            self.calls.borrow_mut().push(format!("delete {db}"));
            if self.fail_delete {
                return Err("locked".into());
            }
            self.entries
                .borrow_mut()
                .retain(|(d, n, _)| !(d == db && n == name));
            Ok(())
        }

        fn rename(&self, db: &Path, old: &str, new: &str) -> Result<(), String> {
            let db = db.to_string_lossy();
            self.calls.borrow_mut().push(format!("rename {old}"));
            if self.fail_rename_of.contains(&old) {
                return Err(format!("Could not find entry with path {old}"));
            }
            for e in self.entries.borrow_mut().iter_mut() {
                if e.0 == db && e.1 == old {
                    e.1 = new.to_string();
                }
            }
            Ok(())
        }
    }

    /// Lets several entry moves share one fake database.
    struct Shared<'a>(&'a Fake);

    impl EntryStore for Shared<'_> {
        fn read(&self, db: &Path, name: &str) -> Result<Option<SecretString>, String> {
            self.0.read(db, name)
        }
        fn save(&self, db: &Path, name: &str, pw: &SecretString) -> Result<(), String> {
            self.0.save(db, name, pw)
        }
        fn delete(&self, db: &Path, name: &str) -> Result<(), String> {
            self.0.delete(db, name)
        }
        fn rename(&self, db: &Path, old: &str, new: &str) -> Result<(), String> {
            self.0.rename(db, old, new)
        }
    }

    fn rename_move<'a>(fake: &'a Fake, from: &str, to: &str) -> KdbxEntryMove<'a> {
        KdbxEntryMove {
            label: format!("'{from}'"),
            db_from: OLD.into(),
            db_to: OLD.into(),
            old_path: format!("RustConn/{from}"),
            new_path: format!("RustConn/{to}"),
            store: Box::new(Shared(fake)),
        }
    }

    fn run(fake: &Fake) -> Result<CopyOutcome, String> {
        copy_then_delete(
            fake,
            Path::new(OLD),
            Path::new(NEW),
            "A/db (ssh)",
            "B/db (ssh)",
        )
    }

    #[test]
    fn plan_renames_in_the_same_database_and_copies_across() {
        let (old, new) = (Path::new(OLD), Path::new(NEW));
        assert_eq!(kdbx_move_plan(old, old, false), KdbxMovePlan::Rename);
        assert_eq!(kdbx_move_plan(old, new, false), KdbxMovePlan::Copy);
    }

    #[test]
    fn plan_keeps_the_entry_when_a_read_only_database_is_involved() {
        let (old, new) = (Path::new(OLD), Path::new(NEW));
        assert_eq!(kdbx_move_plan(old, new, true), KdbxMovePlan::KeepOld);
        // Same database: the rename itself reports the read-only refusal.
        assert_eq!(kdbx_move_plan(old, old, true), KdbxMovePlan::Rename);
    }

    #[test]
    fn the_old_entry_goes_only_after_the_new_one_is_saved() {
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        assert_eq!(run(&fake), Ok(CopyOutcome::Moved));
        assert_eq!(
            *fake.calls.borrow(),
            [
                format!("read {OLD}"),
                format!("read {NEW}"),
                format!("save {NEW}"),
                format!("delete {OLD}")
            ]
        );
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
    }

    #[test]
    fn a_failed_save_deletes_nothing() {
        let mut fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.fail_save = true;
        assert_eq!(run(&fake), Err("disk full".to_string()));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("delete")));
    }

    #[test]
    fn a_target_that_cannot_be_opened_is_not_written_and_keeps_the_old_entry() {
        let mut fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.fail_read_on = Some(NEW);
        assert_eq!(run(&fake), Err("cannot unlock".to_string()));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("save")));
    }

    #[test]
    fn the_same_password_already_in_the_new_database_lets_the_old_entry_go() {
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.entries
            .borrow_mut()
            .push((NEW.into(), "B/db (ssh)".into(), "pw".into()));
        assert_eq!(run(&fake), Ok(CopyOutcome::Moved));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("save")));
    }

    #[test]
    fn a_different_password_in_the_new_database_keeps_both_entries() {
        let fake = Fake::with(OLD, "A/db (ssh)", "old");
        fake.entries
            .borrow_mut()
            .push((NEW.into(), "B/db (ssh)".into(), "other".into()));
        assert_eq!(run(&fake), Ok(CopyOutcome::DifferentKept));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("other"));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("old"));
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("delete")));
    }

    #[test]
    fn a_legacy_entry_in_the_target_is_not_the_entry_at_the_new_path() {
        // The real reader is exact; the fake models a database whose only
        // match is a legacy name, which an exact read does not see.
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.entries
            .borrow_mut()
            .push((NEW.into(), "B/db".into(), "someone else's".into()));
        assert_eq!(run(&fake), Ok(CopyOutcome::Moved));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(NEW, "B/db").as_deref(), Some("someone else's"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
    }

    #[test]
    fn credentials_are_the_same_only_when_every_field_matches() {
        use rustconn_core::models::Credentials;
        let a = Credentials::with_password("u", "pw");
        assert!(super::same_credentials(
            &a,
            &Credentials::with_password("u", "pw")
        ));
        assert!(!super::same_credentials(
            &a,
            &Credentials::with_password("u", "x")
        ));
        assert!(!super::same_credentials(
            &a,
            &Credentials::with_password("v", "pw")
        ));
    }

    #[test]
    fn an_entry_that_was_never_stored_moves_nothing() {
        let fake = Fake::default();
        assert_eq!(run(&fake), Ok(CopyOutcome::NothingToMove));
        assert_eq!(*fake.calls.borrow(), [format!("read {OLD}")]);
    }

    #[test]
    fn a_failed_delete_leaves_both_copies_and_says_so() {
        let mut fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.fail_delete = true;
        assert_eq!(run(&fake), Ok(CopyOutcome::CopiedOldKept("locked".into())));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
    }

    #[test]
    fn a_rename_of_a_missing_entry_is_skipped_without_touching_the_database() {
        let fake = Fake::default();
        let moves = [rename_move(&fake, "A/none (ssh)", "B/none (ssh)")];
        move_each(&moves, false);
        assert_eq!(*fake.calls.borrow(), [format!("read {OLD}")]);
    }

    #[test]
    fn one_failed_rename_does_not_stop_the_next() {
        let mut fake = Fake::with(OLD, "A/one (ssh)", "p1");
        fake.entries
            .borrow_mut()
            .push((OLD.into(), "A/two (ssh)".into(), "p2".into()));
        fake.fail_rename_of = vec!["A/one (ssh)"];
        let moves = [
            rename_move(&fake, "A/one (ssh)", "B/one (ssh)"),
            rename_move(&fake, "A/two (ssh)", "B/two (ssh)"),
        ];
        move_each(&moves, false);
        assert_eq!(fake.has(OLD, "A/one (ssh)").as_deref(), Some("p1"));
        assert_eq!(fake.has(OLD, "B/two (ssh)").as_deref(), Some("p2"));
    }
}

#[cfg(all(test, feature = "secret-management"))]
mod promotion_tests {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::{Connection, PasswordSource};

    use super::promote_password_source_to_vault;

    /// The promotion that `secret set` and `add --password-stdin` make bumps
    /// the connection's `updated_at`. The merged save gives a connection that
    /// another process changed meanwhile to the newer stamp, so without the
    /// bump the promotion would be lost to that edit and the stored password
    /// never read.
    #[test]
    fn a_promotion_to_the_vault_bumps_updated_at() {
        let dir = tempfile::tempdir().unwrap();
        let config = ConfigManager::with_config_dir(dir.path().to_path_buf());
        let mut conn = Connection::new_ssh("db".into(), "db.example.com".into(), 22);
        conn.updated_at = chrono::DateTime::UNIX_EPOCH;
        // Saved through `Loaded`, not a plain save: the source scan in `util`
        // reads all of this file, whose test modules name the feature in
        // their `cfg`.
        let (_, loaded) = crate::util::connections_to_edit(&config).unwrap();
        loaded.save(&config, std::slice::from_ref(&conn)).unwrap();

        assert!(promote_password_source_to_vault(&config, conn.id).unwrap());

        let saved = config.load_connections().unwrap();
        assert_eq!(saved[0].password_source, PasswordSource::Vault);
        assert!(saved[0].updated_at > conn.updated_at, "the stamp was kept");
    }
}

/// R1.0 (`.agents/tasks/0.28.0/r1-vault-planners-plan.md`): pins the keys this
/// crate's planners produce for one fixture. `rustconn/src/vault_ops.rs` holds
/// the same fixture and the same expected lines in `vault_key_golden_tests`;
/// when one side changes, the other must change with it, byte for byte.
#[cfg(all(test, feature = "secret-management"))]
mod vault_key_golden_tests {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource};

    use super::{keepass_entry_path, key_moves, vault_keys};

    fn fixed(n: u128) -> uuid::Uuid {
        uuid::Uuid::from_u128(n)
    }

    /// `Prod` > `DB`, the SSH connection `db` in `DB`, and the RDP connection
    /// `web` outside every group. Ids are fixed so a UUID key is stable.
    fn fixture() -> (Vec<ConnectionGroup>, Vec<Connection>) {
        let mut prod = ConnectionGroup::new("Prod".to_string());
        prod.id = fixed(1);
        let mut db_group = ConnectionGroup::with_parent("DB".to_string(), prod.id);
        db_group.id = fixed(2);
        let mut db = Connection::new_ssh("db".to_string(), "10.0.0.5".to_string(), 22);
        db.id = fixed(3);
        db.group_id = Some(db_group.id);
        db.password_source = PasswordSource::Vault;
        let mut web = Connection::new_rdp("web".to_string(), "10.0.0.6".to_string(), 3389);
        web.id = fixed(4);
        web.password_source = PasswordSource::Vault;
        (vec![prod, db_group], vec![db, web])
    }

    fn key(backend: SecretBackendType, conn: &Connection, groups: &[ConnectionGroup]) -> String {
        match backend {
            SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
                keepass_entry_path(conn, groups)
            }
            _ => vault_keys(conn, groups, backend).primary,
        }
    }

    const PINNED: [&str; 20] = [
        "LibSecret db: RustConn/Prod/DB/db (ssh)",
        "LibSecret web: RustConn/web (rdp)",
        "LibSecret group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "LibSecret connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "LibSecret connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
        "MacOsKeychain db: RustConn/Prod/DB/db (ssh)",
        "MacOsKeychain web: RustConn/web (rdp)",
        "MacOsKeychain group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "MacOsKeychain connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "MacOsKeychain connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
        "Bitwarden db: rustconn/db",
        "Bitwarden web: rustconn/web",
        "Bitwarden group renamed: unchanged",
        "Bitwarden connection moved: unchanged",
        "Bitwarden connection renamed: rustconn/db -> rustconn/dba",
        "KdbxFile db: RustConn/Prod/DB/db (ssh)",
        "KdbxFile web: RustConn/web (rdp)",
        "KdbxFile group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "KdbxFile connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "KdbxFile connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
    ];

    fn lines() -> Vec<String> {
        let (groups, conns) = fixture();
        let mut out = Vec::new();
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::Bitwarden,
            SecretBackendType::KdbxFile,
        ] {
            for conn in &conns {
                out.push(format!(
                    "{backend:?} {}: {}",
                    conn.name,
                    key(backend, conn, &groups)
                ));
            }
            // (label, groups after, connections after)
            let mut renamed_group = groups.clone();
            renamed_group[1].name = "Data".to_string();
            let mut regrouped = conns.clone();
            regrouped[0].group_id = Some(groups[0].id);
            let mut renamed = conns.clone();
            renamed[0].name = "dba".to_string();
            let edits = [
                ("group renamed", renamed_group, conns.clone()),
                ("connection moved", groups.clone(), regrouped),
                ("connection renamed", groups.clone(), renamed),
            ];
            for (label, new_groups, new_conns) in edits {
                let moves = key_moves(backend, &conns, &groups, &new_conns, &new_groups);
                let line = match moves.first() {
                    Some(m) => format!(
                        "{backend:?} {label}: {} -> {}",
                        key(backend, m.before, &groups),
                        key(backend, m.after, &new_groups)
                    ),
                    None => format!("{backend:?} {label}: unchanged"),
                };
                assert!(moves.len() <= 1, "{line}");
                out.push(line);
            }
        }
        out
    }

    #[test]
    fn vault_keys_match_the_pinned_fixture() {
        assert_eq!(lines(), PINNED);
    }
}
