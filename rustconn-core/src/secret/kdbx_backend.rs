//! KDBX (`KeePass`) [`SecretBackend`] wrapper.
//!
//! `KeePass`/kdbx access historically lived as a set of associated functions on
//! [`KeePassStatus`] (in `status.rs`): the writers `save_password_to_kdbx`,
//! `delete_entry_from_kdbx`, `rename_entry_in_kdbx`, and the readers
//! `get_password_from_kdbx*`. Unlike every other secret store, kdbx was never a
//! [`SecretBackend`] — it was invoked directly by the credential resolver.
//!
//! [`KdbxBackend`] is a **thin wrapper** that makes kdbx a first-class
//! [`SecretBackend`] by *delegating* to those existing [`KeePassStatus`]
//! functions. It introduces **zero behaviour change**:
//!
//! * `store`   → [`KeePassStatus::save_password_to_kdbx`]
//! * `retrieve` → [`KeePassStatus::get_password_from_kdbx_with_key`]
//! * `delete`  → [`KeePassStatus::delete_entry_from_kdbx`]
//!
//! Because it delegates, it reuses the exact `RustConn/`-prefix and hierarchy
//! handling those functions already perform — in particular the issue #327
//! doubled-prefix fix in [`super::hierarchy`]. This wrapper never reimplements
//! prefixing.
//!
//! This struct is **additive**: nothing in the application is rewired to go
//! through it yet. The GUI and CLI keep calling `KeePassStatus::*` directly.
//! Routing credential resolution through this backend is a later step.
//!
//! ## Read-only / root-search capabilities
//!
//! Read-only is enforced in two places that agree. The delegated
//! [`KeePassStatus`] writers take the `kdbx_read_only` flag as a required
//! parameter and refuse with [`SecretError::ReadOnly`] before anything runs —
//! that is the chokepoint every direct GUI and CLI write goes through. This
//! backend additionally calls [`SecretBackend::ensure_writable`] as the first
//! action of `store` and `delete` (mirroring `PassBackend`), and passes its
//! [`KdbxBackend::with_read_only`] flag through to the writers as well. Both refusals
//! run ahead of path validation, so an invalid path still surfaces as
//! `ReadOnly`, and both name the backend identically.
//!
//! [`SecretError::ReadOnly`]: crate::error::SecretError::ReadOnly
//!
//! [`KdbxBackend::searches_from_root`] reports the stored root-search flag. When set
//! (via [`KdbxBackend::with_root_search`]), `retrieve` first tries the
//! `RustConn/`-scoped reader and, only on a miss, widens to a whole-database
//! search. This widens **reads only** — `store`/`delete` stay `RustConn/`-scoped,
//! so the root-prefix handling issue #327 fixed is never exercised by a
//! root-search read.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use secrecy::SecretString;

use super::backend::SecretBackend;
use super::status::KeePassStatus;
use crate::error::SecretResult;
use crate::models::Credentials;

/// The unlock factors a kdbx database needs, mirroring the parameters the
/// existing [`KeePassStatus`] readers and writers already take.
///
/// Grouped into one struct so [`KdbxBackend`] can hold them as a unit and hand
/// them to the delegated functions unchanged.
#[derive(Default)]
struct UnlockFactors {
    /// Master password, if the database uses one.
    db_password: Option<SecretString>,
    /// Key file, if the database uses one.
    key_file: Option<PathBuf>,
    /// `YubiKey` Challenge-Response slot as `slot[:serial]`, if configured.
    yubikey_slot: Option<String>,
}

/// A [`SecretBackend`] over a `KeePass`/kdbx database file.
///
/// Thin wrapper that delegates every operation to the pre-existing
/// [`KeePassStatus`] associated functions; see the module docs for the mapping
/// and for how read-only is enforced.
pub struct KdbxBackend {
    /// Path to the `.kdbx` database file.
    kdbx_path: PathBuf,
    /// How to unlock the database (password / key file / `YubiKey`).
    unlock: UnlockFactors,
    /// When true, [`Self::is_read_only`] reports read-only and `store`/`delete`
    /// refuse with [`SecretError::ReadOnly`](crate::error::SecretError::ReadOnly) via `ensure_writable()`.
    read_only: bool,
    /// When true, [`Self::searches_from_root`] reports root-search and
    /// `retrieve` widens a missed `RustConn/`-scoped lookup to a whole-database
    /// search. Reads only — `store`/`delete` stay `RustConn/`-scoped.
    root_search: bool,
}

impl KdbxBackend {
    /// Creates a new kdbx backend for the database at `kdbx_path`, with no
    /// unlock factors set yet. Chain the `with_*` builders to supply them.
    #[must_use]
    pub fn new(kdbx_path: impl Into<PathBuf>) -> Self {
        Self {
            kdbx_path: kdbx_path.into(),
            unlock: UnlockFactors::default(),
            read_only: false,
            root_search: false,
        }
    }

    /// Sets the master password used to unlock the database.
    #[must_use]
    pub fn with_db_password(mut self, db_password: SecretString) -> Self {
        self.unlock.db_password = Some(db_password);
        self
    }

    /// Sets the key file used to unlock the database.
    #[must_use]
    pub fn with_key_file(mut self, key_file: impl Into<PathBuf>) -> Self {
        self.unlock.key_file = Some(key_file.into());
        self
    }

    /// Sets the `YubiKey` Challenge-Response slot (`slot[:serial]`).
    #[must_use]
    pub fn with_yubikey_slot(mut self, yubikey_slot: impl Into<String>) -> Self {
        self.unlock.yubikey_slot = Some(yubikey_slot.into());
        self
    }

    /// Records whether the backend is read-only.
    ///
    /// When `true`, `store` and `delete` are refused with
    /// [`SecretError::ReadOnly`](crate::error::SecretError::ReadOnly) (via `ensure_writable()`) before the vault is
    /// touched, matching the `with_read_only` shape of the other backends (e.g.
    /// `PassBackend`).
    #[must_use]
    pub const fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Records whether this backend widens credential reads to the whole vault.
    ///
    /// When `true`, [`Self::searches_from_root`] reports root-search and
    /// `retrieve` first tries the `RustConn/`-scoped reader and, only on a miss,
    /// falls back to a whole-database search ([`KeePassStatus::get_password_from_kdbx_root`]).
    /// This widens READS only — `store` and `delete` stay `RustConn/`-scoped, so
    /// the root-prefix handling issue #327 fixed is never exercised here.
    #[must_use]
    pub const fn with_root_search(mut self, root_search: bool) -> Self {
        self.root_search = root_search;
        self
    }

    /// Borrows the configured kdbx path.
    #[must_use]
    pub fn kdbx_path(&self) -> &Path {
        &self.kdbx_path
    }

    /// Convenience accessors for the delegated calls, keeping the `Option<&T>`
    /// shapes the [`KeePassStatus`] functions expect.
    fn db_password(&self) -> Option<&SecretString> {
        self.unlock.db_password.as_ref()
    }

    fn key_file(&self) -> Option<&Path> {
        self.unlock.key_file.as_deref()
    }

    fn yubikey_slot(&self) -> Option<&str> {
        self.unlock.yubikey_slot.as_deref()
    }

    /// Shared retrieve path for both [`SecretBackend::retrieve`] and the
    /// alias-aware [`SecretBackend::retrieve_identity`].
    ///
    /// The `RustConn/`-scoped lookup is always by `connection_id` (the UUID),
    /// unchanged. Only the root-search widening (issue #353) also tries the
    /// `aliases` (connection name/host); `aliases` is empty on the plain path,
    /// so behaviour there is byte-identical to before.
    fn retrieve_with_aliases(
        &self,
        connection_id: &str,
        aliases: &[&str],
    ) -> SecretResult<Option<Credentials>> {
        // Scoped lookup first — unchanged behaviour, and found-first for
        // back-compat: a `RustConn/`-scoped entry wins over an identically-named
        // one elsewhere in the vault.
        let password = KeePassStatus::get_password_from_kdbx_with_key(
            &self.kdbx_path,
            self.db_password(),
            self.key_file(),
            connection_id,
            None,
            self.yubikey_slot(),
        )?;

        // When root-search is enabled and the scoped lookup missed, widen to a
        // whole-database search. READ-WIDENING ONLY: this never writes and never
        // prepends `RustConn/` (the matched path comes verbatim from the vault
        // listing), so it cannot reintroduce issue #327. When root-search is
        // off, this branch is skipped and behaviour is byte-identical to today.
        let password = match password {
            Some(secret) => Some(secret),
            None if self.root_search => {
                // Candidates in priority order: UUID first (back-compat / UUID
                // wins), then the connection name and host (issue #353).
                let mut candidates: Vec<&str> = Vec::with_capacity(1 + aliases.len());
                candidates.push(connection_id);
                candidates.extend_from_slice(aliases);
                KeePassStatus::get_password_from_kdbx_root(
                    &self.kdbx_path,
                    self.db_password(),
                    self.key_file(),
                    &candidates,
                    self.yubikey_slot(),
                )?
            }
            None => None,
        };

        Ok(password.map(|secret| Credentials {
            username: None,
            password: Some(secret),
            domain: None,
        }))
    }
}

#[async_trait]
impl SecretBackend for KdbxBackend {
    fn lists_entries(&self) -> bool {
        true
    }

    async fn list_login_entries(&self) -> SecretResult<Vec<super::VaultEntrySummary>> {
        let paths = KeePassStatus::list_kdbx_entry_paths(
            &self.kdbx_path,
            self.db_password(),
            self.key_file(),
            self.yubikey_slot(),
        )?;
        let mut entries: Vec<super::VaultEntrySummary> = paths
            .into_iter()
            .map(|path| {
                let (group, title) = path
                    .rsplit_once('/')
                    .map_or((None, path.as_str()), |(g, t)| (Some(g.to_owned()), t));
                let mut entry = super::VaultEntrySummary::new(path.clone(), title);
                entry.organization = group;
                entry
            })
            .collect();
        super::entries::sort_entries(&mut entries);
        Ok(entries)
    }

    async fn entry_details(
        &self,
        entry: &super::VaultEntrySummary,
    ) -> SecretResult<super::EntryDetails> {
        super::entries::check_entry_id(&entry.id)?;
        let found = KeePassStatus::kdbx_entry_username_url(
            &self.kdbx_path,
            self.db_password(),
            self.key_file(),
            &entry.id,
            self.yubikey_slot(),
        )?;
        Ok(found.map_or_else(
            || entry.details(),
            |(username, url)| super::EntryDetails { username, url },
        ))
    }

    async fn retrieve_entry(&self, id: &str) -> SecretResult<Option<Credentials>> {
        super::entries::check_entry_id(id)?;
        let Some((username, _)) = KeePassStatus::kdbx_entry_username_url(
            &self.kdbx_path,
            self.db_password(),
            self.key_file(),
            id,
            self.yubikey_slot(),
        )?
        else {
            return Ok(None);
        };
        let password = KeePassStatus::get_password_from_kdbx_exact(
            &self.kdbx_path,
            self.db_password(),
            self.key_file(),
            id,
            self.yubikey_slot(),
        )?;
        Ok(Some(Credentials {
            username,
            password,
            domain: None,
        }))
    }

    /// Stores credentials by delegating to
    /// [`KeePassStatus::save_password_to_kdbx`].
    ///
    /// The connection id is used as the entry name exactly as the existing call
    /// sites pass it; `save_password_to_kdbx` applies the `RustConn/` prefixing
    /// internally, so no prefixing is reimplemented here.
    async fn store(&self, connection_id: &str, credentials: &Credentials) -> SecretResult<()> {
        // Read-only enforcement: refuse before any kdbx side effect, mirroring
        // `PassBackend::store`. The guard runs ahead of the delegated writer's
        // own path validation, so a read-only backend returns `ReadOnly` even
        // for an invalid path.
        self.ensure_writable()?;
        let username = credentials.username.as_deref().unwrap_or("");
        // Delegate the password write. A `None` password still records the
        // entry/username, matching how the entry would otherwise be created.
        let password = credentials
            .password
            .clone()
            .unwrap_or_else(|| SecretString::from(String::new()));
        KeePassStatus::save_password_to_kdbx(
            &self.kdbx_path,
            self.db_password(),
            self.key_file(),
            connection_id,
            username,
            &password,
            None,
            self.yubikey_slot(),
            self.read_only,
        )
    }

    /// Retrieves credentials by delegating to
    /// [`KeePassStatus::get_password_from_kdbx_with_key`], which performs the
    /// `RustConn/`-prefixed candidate-path lookup (the issue #327 logic).
    ///
    /// When [`Self::searches_from_root`] is on and the scoped lookup misses,
    /// the read is widened to a whole-database search via
    /// [`KeePassStatus::get_password_from_kdbx_root`]. This is read-widening
    /// only; writes stay `RustConn/`-scoped.
    ///
    /// **Password only: `username` is always `None`.** The delegated readers
    /// return the password and nothing else, and do not report which candidate
    /// path matched. Reading the username would cost a second `keepassxc-cli`
    /// run — another full database open (Argon2) and, on a `YubiKey` database,
    /// another touch — so callers that need it take it from the connection, as
    /// the existing KeePass call sites do.
    async fn retrieve(&self, connection_id: &str) -> SecretResult<Option<Credentials>> {
        self.retrieve_with_aliases(connection_id, &[])
    }

    /// Issue #353: widen the whole-database (root) search to also match a vault
    /// entry titled by the connection's name/host, not only its UUID.
    async fn retrieve_identity(
        &self,
        identity: super::backend::LookupIdentity<'_>,
    ) -> SecretResult<Option<Credentials>> {
        let aliases = identity.aliases();
        self.retrieve_with_aliases(identity.key, &aliases)
    }

    /// Deletes an entry by delegating to
    /// [`KeePassStatus::delete_entry_from_kdbx`].
    ///
    /// The delete target is the full entry path `RustConn/<connection_id>`,
    /// matching the path `save_password_to_kdbx` writes to.
    async fn delete(&self, connection_id: &str) -> SecretResult<()> {
        // Read-only enforcement: refuse before computing the entry path or
        // delegating, so a read-only backend never touches the vault.
        self.ensure_writable()?;
        let entry_path = format!(
            "{}{}{}",
            super::hierarchy::KEEPASS_ROOT_GROUP,
            super::hierarchy::PATH_SEPARATOR,
            connection_id
        );
        KeePassStatus::delete_entry_from_kdbx(
            &self.kdbx_path,
            self.db_password(),
            self.key_file(),
            &entry_path,
            self.yubikey_slot(),
            self.read_only,
        )
    }

    async fn is_available(&self) -> bool {
        // The kdbx backend is usable when the database file validates and the
        // keepassxc-cli is present — exactly what the delegated functions
        // require before doing anything. `validate_kdbx_path` is the same check
        // every writer/reader runs first.
        KeePassStatus::validate_kdbx_path(&self.kdbx_path).is_ok()
            && KeePassStatus::detect().keepassxc_installed
    }

    fn backend_id(&self) -> &'static str {
        "kdbx"
    }

    fn display_name(&self) -> &'static str {
        super::status::KDBX_DISPLAY_NAME
    }

    fn is_read_only(&self) -> bool {
        // Reports the stored flag; `store`/`delete` enforce it via
        // `ensure_writable()`.
        self.read_only
    }

    fn searches_from_root(&self) -> bool {
        // Reports the stored flag; `retrieve` consults it to decide whether to
        // widen a scoped miss to a whole-database search.
        self.root_search
    }
}

impl std::fmt::Debug for KdbxBackend {
    /// Never renders unlock secrets; shows only their presence.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KdbxBackend")
            .field("kdbx_path", &self.kdbx_path)
            .field("has_db_password", &self.unlock.db_password.is_some())
            .field("has_key_file", &self.unlock.key_file.is_some())
            .field("has_yubikey_slot", &self.unlock.yubikey_slot.is_some())
            .field("read_only", &self.read_only)
            .field("root_search", &self.root_search)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SecretError;

    #[test]
    fn backend_identity_and_display_name() {
        let backend = KdbxBackend::new("/tmp/vault.kdbx");
        assert_eq!(backend.backend_id(), "kdbx");
        assert_eq!(backend.display_name(), "KeePass (KDBX file)");
        assert_eq!(backend.kdbx_path(), Path::new("/tmp/vault.kdbx"));
    }

    #[test]
    fn capabilities_default_to_false() {
        // Mirrors the trait defaults: writable, scoped (not root-search).
        let backend = KdbxBackend::new("/tmp/vault.kdbx");
        assert!(!backend.is_read_only());
        assert!(!backend.searches_from_root());
    }

    #[test]
    fn with_read_only_stores_the_flag() {
        // The flag is recorded and reported by is_read_only(); enforcement in
        // store/delete is covered by the read_only_* tests below.
        assert!(!KdbxBackend::new("/tmp/vault.kdbx").is_read_only());
        assert!(
            KdbxBackend::new("/tmp/vault.kdbx")
                .with_read_only(true)
                .is_read_only()
        );
        // Setting it back to false is honoured too.
        assert!(
            !KdbxBackend::new("/tmp/vault.kdbx")
                .with_read_only(true)
                .with_read_only(false)
                .is_read_only()
        );
    }

    #[test]
    fn with_root_search_stores_the_flag() {
        // Default is scoped (false); the builder records true and reports it via
        // searches_from_root(); setting back to false is honoured.
        assert!(!KdbxBackend::new("/tmp/vault.kdbx").searches_from_root());
        assert!(
            KdbxBackend::new("/tmp/vault.kdbx")
                .with_root_search(true)
                .searches_from_root()
        );
        assert!(
            !KdbxBackend::new("/tmp/vault.kdbx")
                .with_root_search(true)
                .with_root_search(false)
                .searches_from_root()
        );
        // read-only and root-search are independent flags.
        let both = KdbxBackend::new("/tmp/vault.kdbx")
            .with_read_only(true)
            .with_root_search(true);
        assert!(both.is_read_only());
        assert!(both.searches_from_root());
    }

    #[test]
    fn builder_records_unlock_factors_without_leaking_them() {
        let backend = KdbxBackend::new("/tmp/vault.kdbx")
            .with_db_password(SecretString::from("hunter2".to_string()))
            .with_key_file("/tmp/vault.key")
            .with_yubikey_slot("2:12345678");

        // The delegated-call accessors see what the builder stored.
        assert!(backend.db_password().is_some());
        assert_eq!(backend.key_file(), Some(Path::new("/tmp/vault.key")));
        assert_eq!(backend.yubikey_slot(), Some("2:12345678"));

        // Debug must not render the secret password material.
        let rendered = format!("{backend:?}");
        assert!(rendered.contains("KdbxBackend"));
        assert!(rendered.contains("has_db_password: true"));
        assert!(!rendered.contains("hunter2"));
    }

    /// An entry id that keepassxc-cli would read as an option is refused
    /// before the database is opened, as every other backend does.
    #[tokio::test]
    async fn entries_refuse_an_id_that_starts_with_a_dash() {
        let backend = KdbxBackend::new("/nonexistent/vault.kdbx");
        let id = "-oProxyCommand=x";
        assert!(backend.retrieve_entry(id).await.is_err());
        let entry = super::super::VaultEntrySummary::new(id, "x");
        assert!(backend.entry_details(&entry).await.is_err());
        // The same id passes the check, so the error above is the check's.
        assert!(super::super::entries::check_entry_id("Group/Title").is_ok());
    }

    /// Delegation smoke test: against a path that is not a real kdbx file,
    /// `retrieve` must surface the delegated validator's error rather than
    /// succeeding or panicking — proving the call is actually wired through
    /// [`KeePassStatus`] and reuses its path validation (no reimplementation).
    #[tokio::test]
    async fn retrieve_delegates_through_keepass_status_validation() {
        let backend = KdbxBackend::new("/nonexistent/not-a-vault.txt")
            .with_db_password(SecretString::from("x".to_string()));
        // Non-`.kdbx` extension is rejected by KeePassStatus::validate_kdbx_path,
        // which the delegated reader calls first. If this wrapper reimplemented
        // anything, this error would not be the delegated one.
        let err = backend.retrieve("conn-1").await.unwrap_err();
        assert!(
            matches!(err, crate::error::SecretError::KeePassXC(ref m) if m.contains(".kdbx")),
            "expected delegated KeePassXC .kdbx validation error, got {err:?}"
        );
    }

    /// Read-only enforcement: `store` must return [`SecretError::ReadOnly`]
    /// naming this backend, and must do so BEFORE the delegated writer's path
    /// validation — proving the `ensure_writable()` guard is the first action.
    /// `/nonexistent/x.kdbx` would otherwise yield a `KeePassXC` validation
    /// error; getting `ReadOnly` instead proves the guard short-circuits first.
    #[tokio::test]
    async fn read_only_refuses_store_before_delegating() {
        let backend = KdbxBackend::new("/nonexistent/x.kdbx").with_read_only(true);
        let err = backend
            .store("conn-1", &Credentials::default())
            .await
            .unwrap_err();
        assert!(
            matches!(err, SecretError::ReadOnly(ref name) if name == "KeePass (KDBX file)"),
            "expected ReadOnly(KeePass (KDBX file)), got {err:?}"
        );
    }

    /// Read-only enforcement: `delete` must likewise return
    /// [`SecretError::ReadOnly`] before touching the vault.
    #[tokio::test]
    async fn read_only_refuses_delete_before_delegating() {
        let backend = KdbxBackend::new("/nonexistent/x.kdbx").with_read_only(true);
        let err = backend.delete("conn-1").await.unwrap_err();
        assert!(
            matches!(err, SecretError::ReadOnly(ref name) if name == "KeePass (KDBX file)"),
            "expected ReadOnly(KeePass (KDBX file)), got {err:?}"
        );
    }
}
