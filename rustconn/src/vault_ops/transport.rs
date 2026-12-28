//! Per-backend operation timeouts and the blocking store helpers.

use super::*;

/// How long one vault operation may take before the GUI stops waiting for it.
///
/// Two budgets, because the backends are two different kinds of thing and until
/// now the smaller number was applied to both. A keyring, a KDBX database and the
/// two file stores answer locally — a D-Bus round trip, a read, an Argon2id
/// derivation — so ten seconds there already means something is wrong. A
/// CLI-backed backend is child processes and network: one Bitwarden store is
/// `bw list folders`, then `bw list items`, then `bw create item` or
/// `bw edit item`, and each of those is a fresh `node` plus a round trip to the
/// vault server.
///
/// Measured on the reporter's machine in issue
/// [#312](https://github.com/totoshko88/RustConn/issues/312) against
/// `bitwarden.eu`: 2.9 s for the folder list, 5.0 s for the item search, and
/// `create item` still in flight when the ten-second budget expired at 10.008 s.
/// The consequence was worse than a save that failed, because dropping that future
/// does not stop the child — `tokio::process` does not kill on drop — so `bw` ran
/// to completion, the item landed in the vault, and RustConn told the user the
/// write had been refused and offered to put the password somewhere else.
///
/// Forty-five seconds is about three times that measured worst case. It is not the
/// only thing bounding a hung CLI: every `bw` invocation carries its own 30 s
/// ceiling inside `rustconn-core`. And none of these calls run on the GTK thread —
/// [`store_primary_blocking`] is reached through `spawn_blocking_with_callback`,
/// and the connect-path resolution runs off the main loop — so a long wait here
/// costs a slow save, not a frozen window.
///
/// The credential-transfer loop keeps its own, deliberately smaller
/// [`TRANSFER_OP_TIMEOUT`]: that budget is per entry across a batch of forty, and
/// changing it is a different trade-off from the one made here.
pub(super) const fn vault_op_timeout(
    backend: rustconn_core::config::SecretBackendType,
) -> std::time::Duration {
    use rustconn_core::config::SecretBackendType;

    match backend {
        // Shells out to a CLI that talks to a remote vault.
        SecretBackendType::Bitwarden
        | SecretBackendType::OnePassword
        | SecretBackendType::Passbolt
        | SecretBackendType::Pass
        | SecretBackendType::ProtonPass => rustconn_core::secret::CLI_VAULT_OP_TIMEOUT,
        // Answers from this machine.
        SecretBackendType::LibSecret
        | SecretBackendType::MacOsKeychain
        | SecretBackendType::KeePassXc
        | SecretBackendType::KdbxFile
        | SecretBackendType::EncryptedFile
        | SecretBackendType::PortableEncryptedFile => std::time::Duration::from_secs(10),
    }
}

/// The message for a vault operation that ran out of its budget.
///
/// One function so the wording and the number cannot drift apart, and so the
/// number shown is the one that was actually applied — the previous messages said
/// "after 10s" as a literal, which would have started lying the moment
/// [`vault_op_timeout`] returned anything else.
pub(super) fn vault_op_timed_out(operation: &str, budget: std::time::Duration) -> String {
    format!("Vault {operation} timed out after {}s", budget.as_secs())
}

/// The fixed `transport` label a vault op's perf line carries for `backend`.
///
/// A `&'static str` per backend so a [`rustconn_core::tracing::perf::PerfSpan`]
/// over a vault operation names which store it hit without ever putting a
/// backend's own `Debug` (which could grow fields) into the log. One mapping so
/// the labels stay stable across the baseline and post-change tables.
pub(super) const fn perf_transport_label(
    backend: rustconn_core::config::SecretBackendType,
) -> &'static str {
    use rustconn_core::config::SecretBackendType;

    match backend {
        SecretBackendType::Bitwarden => "bitwarden",
        SecretBackendType::OnePassword => "1password",
        SecretBackendType::Passbolt => "passbolt",
        SecretBackendType::Pass => "pass",
        SecretBackendType::ProtonPass => "proton-pass",
        SecretBackendType::LibSecret => "libsecret",
        SecretBackendType::MacOsKeychain => "macos-keychain",
        SecretBackendType::KeePassXc => "keepassxc",
        SecretBackendType::KdbxFile => "kdbx-file",
        SecretBackendType::EncryptedFile => "encrypted-file",
        SecretBackendType::PortableEncryptedFile => "portable-encrypted-file",
    }
}

/// Stores credentials in the selected backend, and only in the selected backend.
///
/// `allow_fallback` is passed as `false` to [`SecretManager::store_reported`], so
/// the primary backend's own error comes back unchanged and nothing else in the
/// chain is written to. That is the point: this used to pass
/// `secret_settings.enable_fallback`, which is `true` by default, so any primary
/// failure — a locked vault, an unresponsive keyring — walked the chain and put
/// the password in the encrypted file instead. Nobody was asked, and the connect
/// path does not read that store when another backend is selected, so the
/// password was saved and missing at the same time.
///
/// Where a refused write goes now is the user's call:
/// [`show_vault_store_failed_dialog`] asks, and the encrypted-file destination is
/// reached through [`dispatch_vault_op_for`] naming it explicitly.
///
/// The read side is unchanged and still walks the chain — a password saved before
/// the user switched backend has to keep resolving. `enable_fallback` now governs
/// only that.
///
/// # Errors
///
/// Returns the backend's own [`SecretError`] if the store exceeds
/// [`vault_op_timeout`] for the selected backend, or the backend rejects the
/// write. The typed error is preserved rather than flattened to a string because
/// the caller has to tell a locked portable store apart from an unresponsive
/// keyring — the two need different advice, and a formatted string cannot be
/// matched on.
///
/// [`SecretManager`]: rustconn_core::secret::SecretManager
/// [`SecretManager::store_reported`]: rustconn_core::secret::SecretManager::store_reported
/// [`SecretError`]: rustconn_core::error::SecretError
pub(super) fn store_primary_blocking(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    creds: &rustconn_core::models::Credentials,
) -> Result<(), rustconn_core::error::SecretError> {
    use rustconn_core::error::SecretError;

    let manager = rustconn_core::secret::SecretManager::build_from_settings(secret_settings);
    // The budget follows the backend the manager will actually write to: a hung
    // keyring must not block the callback for as long as a Bitwarden round trip
    // legitimately needs.
    let budget = vault_op_timeout(secret_settings.preferred_backend);

    crate::async_utils::with_runtime(|rt| {
        rt.block_on(async {
            tokio::time::timeout(budget, manager.store_reported(lookup_key, creds, false))
                .await
                .map_err(|_| SecretError::StoreFailed(vault_op_timed_out("store", budget)))?
        })
    })
    .map_err(SecretError::StoreFailed)
    .and_then(|r| r)
    .map(|_| ())
}

/// Writes a credential to the machine-bound encrypted file, naming it explicitly.
///
/// The destination is passed to [`dispatch_vault_op_for`] rather than reached by
/// falling off the end of the backend chain, so this can only ever write where
/// the caller said. Used by the "Save to This Computer" response of
/// [`show_vault_store_failed_dialog`].
///
/// # Errors
///
/// Returns a human-readable error when the encrypted file rejects the write.
pub(super) fn store_in_encrypted_file_blocking(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    creds: &rustconn_core::models::Credentials,
) -> Result<(), String> {
    dispatch_vault_op_for(
        secret_settings,
        rustconn_core::config::SecretBackendType::EncryptedFile,
        lookup_key,
        VaultOp::Store(creds),
    )
    .map(|_| ())
}
