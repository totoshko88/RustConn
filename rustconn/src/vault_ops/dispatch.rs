//! The `VaultOp` dispatch and credential retrieval.

use super::*;

/// Operation to perform on a vault backend.
///
/// Used by [`dispatch_vault_op`] to consolidate the repeated
/// `match backend_type { … }` dispatch blocks throughout this module.
pub enum VaultOp<'a> {
    /// Store credentials under the given key.
    Store(&'a rustconn_core::models::Credentials),
    /// Retrieve credentials for the given key.
    Retrieve,
    /// Retrieve a *connection's* credentials: the key, plus the connection's
    /// name and host for a backend searching from the vault root to match an
    /// entry titled by either (issue #353). A backend not searching from root
    /// ignores them, so this reads exactly like [`Self::Retrieve`] there.
    ///
    /// [`Self::Retrieve`] passes no aliases, which left root search on
    /// Bitwarden, 1Password, Passbolt and `pass` matching nothing but the
    /// internal `rustconn/{name}` key — an entry title no user writes.
    RetrieveFor {
        /// The connection's display name.
        name: &'a str,
        /// The connection's host.
        host: &'a str,
    },
    /// Delete credentials for the given key.
    Delete,
}

/// The identity a retrieve hands its backend: `lookup_key`, plus the name and
/// host when `op` is [`VaultOp::RetrieveFor`]. Blank values become `None`, so
/// a connection with no host contributes no empty candidate.
pub(super) fn lookup_identity<'a>(
    lookup_key: &'a str,
    op: &VaultOp<'a>,
) -> rustconn_core::secret::LookupIdentity<'a> {
    let non_blank = |s: &'a str| Some(s).filter(|s| !s.trim().is_empty());
    let (name, host) = match *op {
        VaultOp::RetrieveFor { name, host } => (non_blank(name), non_blank(host)),
        _ => (None, None),
    };
    rustconn_core::secret::LookupIdentity {
        key: lookup_key,
        name,
        host,
    }
}

/// Reads a connection's credentials for the editor's load and test buttons
/// the way a connect does: under `current_key`, then under `legacy_key`.
///
/// A connect has always tried the legacy flat key second, but the buttons read
/// only the current one, so a password a connect found was reported missing.
/// Import used to write that flat key. An entry with an empty password
/// is no hit, as for a connect; an error on the current key is returned
/// without trying the legacy one, as a connect reports it too.
///
/// # Errors
/// Returns the backend's error as [`dispatch_vault_op`] does.
pub fn retrieve_with_legacy_key(
    secret_settings: &rustconn_core::config::SecretSettings,
    current_key: &str,
    legacy_key: &str,
    name: &str,
    host: &str,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    use secrecy::ExposeSecret;

    let mut keys = vec![current_key];
    if legacy_key != current_key {
        keys.push(legacy_key);
    }
    let mut last = Ok(None);
    for key in keys {
        let found = dispatch_vault_op(secret_settings, key, VaultOp::RetrieveFor { name, host })?;
        let has_password = found
            .as_ref()
            .and_then(|creds| creds.password.as_ref())
            .is_some_and(|password| !password.expose_secret().is_empty());
        if has_password {
            return Ok(found);
        }
        if last.as_ref().is_ok_and(Option::is_none) {
            last = Ok(found);
        }
    }
    last
}

/// Whether a password is saved for a connection, found without reading it,
/// under `current_key` and then `legacy_key` as a connect looks.
///
/// Only the system keyring (libsecret, the macOS Keychain) can say so without
/// unlocking anything; for every other backend, and for a KeePass database,
/// this returns `Ok(None)` and nothing is opened. The connection editor uses
/// it when it opens, so it must never ask the user for anything.
///
/// # Errors
/// Returns the backend's error as a string.
pub fn saved_password_state(
    secret_settings: &rustconn_core::config::SecretSettings,
    current_key: &str,
    legacy_key: &str,
) -> Result<Option<bool>, String> {
    use rustconn_core::config::SecretBackendType;

    let backend_type = select_backend_for_load(secret_settings);
    if !matches!(
        backend_type,
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain
    ) {
        return Ok(None);
    }
    let budget = vault_op_timeout(backend_type);
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::async_utils::with_runtime(|rt| {
        let backend = build_single_backend(secret_settings, backend_type, rt)?;
        let mut keys = vec![current_key];
        if legacy_key != current_key {
            keys.push(legacy_key);
        }
        let mut answer = None;
        for key in keys {
            let found = rt.block_on(async {
                tokio::time::timeout(budget, backend.has_password(key))
                    .await
                    .map_err(|_| vault_op_timed_out("look up", budget))?
                    .map_err(|e| format!("{e}"))
            })?;
            match found {
                Some(true) => return Ok(Some(true)),
                Some(false) => answer = Some(false),
                None => return Ok(None),
            }
        }
        Ok(answer)
    })
    .and_then(|r| r)
}

/// Dispatches a single vault operation to the configured non-KeePass backend.
///
/// This helper eliminates the repeated `match backend_type` blocks that were
/// duplicated across `save_password_to_vault`, `save_group_password_to_vault`,
/// `rename_vault_credential`, `resolve_credentials_blocking` (Inherit branch),
/// and credential cleanup on delete.
///
/// For KeePass backends, callers must handle KDBX operations directly because
/// they use a different API (`save_password_to_kdbx` / `get_password_from_kdbx`).
///
/// # Errors
///
/// Returns a human-readable error string if the backend is unavailable or the
/// operation fails.
///
/// # See also
///
/// - `CredentialResolver::resolve_inherited_credentials` — async equivalent
///   in `rustconn-core`
pub fn dispatch_vault_op(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    op: VaultOp<'_>,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    dispatch_vault_op_for(
        secret_settings,
        select_backend_for_load(secret_settings),
        lookup_key,
        op,
    )
}
