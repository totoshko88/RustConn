//! Listing vault entries and dispatching an operation to a backend.

use super::*;

/// Whether the connection dialog can offer entries of the vault that
/// `secret_settings` describe (see `Connection::vault_entry`): the external
/// vaults can; the stores `RustConn` keeps for itself hold nothing else.
#[must_use]
pub fn lists_vault_entries(secret_settings: &rustconn_core::config::SecretSettings) -> bool {
    use rustconn_core::config::SecretBackendType;
    match secret_settings.preferred_backend {
        SecretBackendType::Bitwarden
        | SecretBackendType::OnePassword
        | SecretBackendType::Passbolt
        | SecretBackendType::Pass
        | SecretBackendType::ProtonPass => true,
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            secret_settings.kdbx_enabled && secret_settings.kdbx_path.is_some()
        }
        _ => false,
    }
}

/// Whether any backend this computer has, the default or a profile, can
/// offer vault entries: the condition for "New Connection from Vault Entry…"
/// to be in the menus. A user with only the system keyring never sees it.
#[must_use]
pub fn vault_entries_available(secret_settings: &rustconn_core::config::SecretSettings) -> bool {
    lists_vault_entries(secret_settings)
        || secret_settings
            .backend_profiles
            .iter()
            .any(|profile| lists_vault_entries(&profile.settings))
}

/// "New Connection from Vault Entry…" for the app and sidebar menus. A menu
/// drops the item while its action is disabled (`hidden-when`), so a user
/// whose backends cannot list entries sees the menu as it was before.
#[must_use]
pub fn vault_entry_menu_item() -> gtk4::gio::MenuItem {
    use gtk4::prelude::ToVariant;
    let item = gtk4::gio::MenuItem::new(
        Some(&crate::i18n::i18n("New Connection from Vault Entry…")),
        Some("win.new-connection-from-vault"),
    );
    item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
    item
}

/// Enables `win.new-connection-from-vault` on `window` when
/// [`vault_entries_available`] for `secret_settings`, and disables it, which
/// hides the menu item, when not.
pub fn refresh_vault_entry_action(
    window: &impl gtk4::prelude::IsA<gtk4::gio::ActionMap>,
    secret_settings: &rustconn_core::config::SecretSettings,
) {
    use gtk4::prelude::{ActionMapExt, Cast};
    if let Some(action) = window
        .lookup_action("new-connection-from-vault")
        .and_then(|action| action.downcast::<gtk4::gio::SimpleAction>().ok())
    {
        action.set_enabled(vault_entries_available(secret_settings));
    }
}

/// The backend whose entries [`lists_vault_entries`] offers, built from
/// `secret_settings`. A `KeePass` database is opened as a file, through
/// `keepassxc-cli`, whichever of the two `KeePass` types is chosen.
pub(super) fn entry_backend(
    secret_settings: &rustconn_core::config::SecretSettings,
    rt: &tokio::runtime::Runtime,
) -> Result<std::sync::Arc<dyn rustconn_core::secret::SecretBackend>, String> {
    use rustconn_core::config::SecretBackendType;
    match secret_settings.preferred_backend {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            let Some(path) = secret_settings.kdbx_path.clone() else {
                return Err("no KeePass database is configured".to_owned());
            };
            let mut backend = rustconn_core::secret::KdbxBackend::new(path)
                .with_read_only(true)
                .with_root_search(secret_settings.kdbx_root_search);
            if let Some(password) = secret_settings.kdbx_password.clone() {
                backend = backend.with_db_password(password);
            }
            if secret_settings.kdbx_use_key_file
                && let Some(key_file) = secret_settings.kdbx_key_file.clone()
            {
                backend = backend.with_key_file(key_file);
            }
            if let Some(slot) = secret_settings.kdbx_yubikey_slot.clone() {
                backend = backend.with_yubikey_slot(slot);
            }
            Ok(std::sync::Arc::new(backend))
        }
        backend_type => build_single_backend(secret_settings, backend_type, rt),
    }
}

/// Runs `op` against the vault `secret_settings` describe, on the calling
/// (worker) thread, serialised with every other vault op. A Bitwarden vault is
/// unlocked first and refreshed in the background after.
pub(super) fn with_entry_backend<T>(
    secret_settings: &rustconn_core::config::SecretSettings,
    op: impl AsyncFnOnce(
        &dyn rustconn_core::secret::SecretBackend,
    ) -> rustconn_core::error::SecretResult<T>,
) -> Result<T, String> {
    if !lists_vault_entries(secret_settings) {
        return Err("this password store does not list its entries".to_owned());
    }
    let bitwarden =
        secret_settings.preferred_backend == rustconn_core::config::SecretBackendType::Bitwarden;
    let budget = vault_op_timeout(secret_settings.preferred_backend);
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let account =
        bitwarden.then(|| bitwarden_account_lock(secret_settings.bitwarden_data_dir.as_deref()));
    let _account = account.as_ref().map(|account| {
        account
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });
    crate::async_utils::with_runtime(|rt| {
        let backend = entry_backend(secret_settings, rt)?;
        rt.block_on(async {
            let result = tokio::time::timeout(budget, op(backend.as_ref()))
                .await
                .map_err(|_| vault_op_timed_out("list", budget))?
                .map_err(|e| format!("{e}"));
            if bitwarden {
                refresh_in_background(secret_settings);
            }
            result
        })
    })?
}

/// Runs `op` against the unlocked Bitwarden vault `secret_settings` describe,
/// on the calling (worker) thread, serialised with every other vault op.
pub(super) fn with_bitwarden<T>(
    secret_settings: &rustconn_core::config::SecretSettings,
    op: impl AsyncFnOnce(
        &rustconn_core::secret::BitwardenBackend,
    ) -> rustconn_core::error::SecretResult<T>,
) -> Result<T, String> {
    if secret_settings.preferred_backend != rustconn_core::config::SecretBackendType::Bitwarden {
        return Err("only a Bitwarden vault has organizations".to_owned());
    }
    let budget = vault_op_timeout(secret_settings.preferred_backend);
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let account = bitwarden_account_lock(secret_settings.bitwarden_data_dir.as_deref());
    let _account = account
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::async_utils::with_runtime(|rt| {
        rt.block_on(async {
            let backend = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                rustconn_core::secret::auto_unlock(secret_settings),
            )
            .await
            .map_err(|_| "Bitwarden auto-unlock timed out after 30s".to_string())?
            .map_err(|e| format!("{e}"))?;
            let result = tokio::time::timeout(budget, op(&backend))
                .await
                .map_err(|_| vault_op_timed_out("list", budget))?
                .map_err(|e| format!("{e}"));
            refresh_in_background(secret_settings);
            result
        })
    })?
}

pub(super) type AccountKey = Option<std::path::PathBuf>;

/// One lock per Bitwarden account (its `bw` data directory, `None` for `bw`'s
/// own): every `bw` command of an account runs under it.
///
/// Vault ops take it after [`VAULT_OP_LOCK`]; a background `bw sync` takes it
/// alone. So a sync never runs alongside another `bw` of its account, whose
/// local copy it rewrites, and only that account's ops wait for it. (While
/// one of them waits it holds the global lock, so the ops queued behind it
/// wait too: the price of keeping one op at a time.)
/// The order (global lock, then account lock; never the reverse) leaves no
/// room for a deadlock.
pub(super) static BITWARDEN_ACCOUNTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<AccountKey, std::sync::Arc<std::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(Default::default);

/// The lock of the Bitwarden account in `dir` (see [`BITWARDEN_ACCOUNTS`]).
pub(super) fn bitwarden_account_lock(
    dir: Option<&std::path::Path>,
) -> std::sync::Arc<std::sync::Mutex<()>> {
    BITWARDEN_ACCOUNTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(dir.map(std::path::Path::to_path_buf))
        .or_default()
        .clone()
}

/// The accounts whose background `bw sync` is running, so reads in a row
/// start one per account only.
pub(super) static REFRESHING: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<AccountKey>>,
> = std::sync::LazyLock::new(Default::default);

/// Marks `dir`'s refresh as started; `false` when one already runs.
pub(super) fn start_refresh(dir: Option<&std::path::Path>) -> bool {
    REFRESHING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(dir.map(std::path::Path::to_path_buf))
}

/// Marks `dir`'s refresh as over.
pub(super) fn end_refresh(dir: Option<&std::path::Path>) {
    REFRESHING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&dir.map(std::path::Path::to_path_buf));
}

/// Brings the Bitwarden account's local copy up to date after a read, when
/// [`rustconn_core::secret::refresh_due_in`] says it is old, on a thread of its
/// own: reads answer from the local copy and never wait for the download of
/// the whole vault that `bw sync` is.
///
/// The thread holds the account's lock only ([`BITWARDEN_ACCOUNTS`]): a read
/// of the same account waits for the sync, nothing else does.
pub(super) fn refresh_in_background(secret_settings: &rustconn_core::config::SecretSettings) {
    let dir = secret_settings.bitwarden_data_dir.clone();
    if !rustconn_core::secret::refresh_due_in(dir.as_deref()) || !start_refresh(dir.as_deref()) {
        return;
    }
    let settings = secret_settings.clone();
    let thread_dir = dir.clone();
    let spawned = std::thread::Builder::new()
        .name("bw-refresh".to_owned())
        .spawn(move || {
            let account = bitwarden_account_lock(thread_dir.as_deref());
            let started = std::time::Instant::now();
            let outcome = {
                let _account = account
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                crate::async_utils::with_runtime(|rt| {
                    rt.block_on(async {
                        let backend = rustconn_core::secret::auto_unlock(&settings).await?;
                        backend.sync_if_due().await
                    })
                })
            };
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            match outcome {
                Ok(Ok(())) => tracing::debug!(ms, "Bitwarden: background sync done"),
                Ok(Err(e)) => tracing::debug!(error = %e, "Bitwarden: background sync failed"),
                Err(e) => tracing::debug!(error = %e, "Bitwarden: no runtime for the sync"),
            }
            end_refresh(thread_dir.as_deref());
        });
    if spawned.is_err() {
        end_refresh(dir.as_deref());
    }
}

/// Every login entry of the vault `secret_settings` describe, for the
/// connection dialog to choose from. Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be unlocked or read.
pub fn list_vault_entries(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> Result<Vec<rustconn_core::secret::VaultEntrySummary>, String> {
    with_entry_backend(secret_settings, async |backend| {
        backend.list_login_entries().await
    })
}

/// Whether the Bitwarden account `secret_settings` describe belongs to an
/// organization, for showing "Save In" only to those who can use it.
/// Blocking: call from a worker thread.
///
/// `None` when that cannot be told without unlocking the vault: only a vault
/// RustConn already holds a session for is asked, so opening Settings never
/// unlocks one.
#[must_use]
pub fn bitwarden_has_organizations(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> Option<bool> {
    if !rustconn_core::secret::has_session_key_in(secret_settings.bitwarden_data_dir.as_deref()) {
        return None;
    }
    with_bitwarden(secret_settings, async |backend| backend.has_organizations().await)
        .inspect_err(|e| tracing::debug!(error = %e, "Could not tell whether the Bitwarden account has organizations"))
        .ok()
}

/// The username and URL of `entry`, for filling a new connection in.
/// Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be read.
pub fn vault_entry_details(
    secret_settings: &rustconn_core::config::SecretSettings,
    entry: &rustconn_core::secret::VaultEntrySummary,
) -> Result<rustconn_core::secret::EntryDetails, String> {
    with_entry_backend(secret_settings, async |backend| {
        backend.entry_details(entry).await
    })
}

/// The organization collections the Bitwarden account `secret_settings`
/// describe can save to. Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be unlocked or read.
pub fn list_save_locations(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> Result<Vec<rustconn_core::secret::SaveLocation>, String> {
    with_bitwarden(secret_settings, async |backend| {
        backend.list_save_locations().await
    })
}

/// The credentials of the vault entry `id` the user chose for a connection;
/// `None` when it no longer exists. Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be unlocked or read.
pub fn retrieve_vault_entry(
    secret_settings: &rustconn_core::config::SecretSettings,
    id: &str,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    with_entry_backend(secret_settings, async |backend| {
        backend.retrieve_entry(id).await
    })
}

/// Constructs one backend of the named type from `secret_settings`.
///
/// Split out of [`dispatch_vault_op_for`] so a caller that performs many
/// operations against the same backend can build it **once**. That is not a
/// micro-optimisation for the portable file: its `store` derives the data key
/// from the passphrase with Argon2id, and the derivation is cached *per backend
/// instance*, so a fresh instance per credential means a full ~0.5 s KDF pass
/// each time. Its `write_lock` is per instance too, so separate instances
/// serialise nothing against each other.
///
/// `KeePassXc` / `KdbxFile` deliberately resolve to the system keyring here,
/// because KDBX proper is not a [`rustconn_core::SecretBackend`] — it goes through
/// `KeePassStatus` and the `keepassxc-cli` binary. Callers that mean the database
/// itself must intercept those two variants before calling this.
///
/// # Errors
///
/// Returns a human-readable error when the backend cannot be constructed, which
/// today only happens for Bitwarden, whose construction includes an unlock.
pub(super) fn build_single_backend(
    secret_settings: &rustconn_core::config::SecretSettings,
    backend_type: rustconn_core::config::SecretBackendType,
    rt: &tokio::runtime::Runtime,
) -> Result<std::sync::Arc<dyn rustconn_core::secret::SecretBackend>, String> {
    use rustconn_core::config::SecretBackendType;

    // Bitwarden's construction includes an unlock (with a timeout); every other
    // backend comes from the one core factory, which carries the read-only and
    // root-search toggles.
    if backend_type == SecretBackendType::Bitwarden {
        let backend = rt.block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                rustconn_core::secret::auto_unlock(secret_settings),
            )
            .await
            .map_err(|_| "Bitwarden auto-unlock timed out after 30s".to_string())?
            .map_err(|e| format!("{e}"))
        })?;
        return Ok(std::sync::Arc::new(backend));
    }
    rustconn_core::secret::build_backend(secret_settings, backend_type)
        .ok_or_else(|| "System keyring support is not compiled in".to_string())
}

/// Serialises every vault backend operation across the process.
///
/// The connect path resolves credentials on a background thread
/// ([`crate::utils::spawn_blocking_with_callback`]), so opening several RDP connections in
/// quick succession fires several `dispatch_vault_op_for` calls at once. Without
/// a lock they collide on the one backend underneath — a CLI backend runs
/// `bw`/`op`/`pass` twice, a `keepassxc-cli` database opens twice, Secret Service
/// gets two concurrent D-Bus round trips — and the loser stalls long enough to
/// hit [`vault_op_timeout`]. A timed-out or empty resolve then collapses to
/// [`rustconn_core::sync::CredentialResolutionResult::NotNeeded`] and the connection falls through to
/// the password prompt, which is exactly the "asks for a password even though it
/// is saved" race the RDP reporter hit.
///
/// A plain [`std::sync::Mutex`]: these calls never run on the GTK thread, so
/// blocking one background resolve behind another is a short serial wait, not a
/// frozen window. It does not dedupe identical requests — the app-level
/// `password_cache` is what keeps the second connect from looking up at all once
/// the first has warmed it — it only stops two lookups from running *at the same
/// time*. A poisoned lock (a panic mid-operation) must not wedge every future
/// vault call, so the guard is recovered with `into_inner()`.
pub(super) static VAULT_OP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Dispatches a single vault operation to an explicitly named backend.
///
/// [`dispatch_vault_op`] always addresses whichever backend the settings prefer,
/// which is right for saving and deleting a credential. A credential *transfer*
/// has to address two backends in one operation, neither of which need be the
/// preferred one, so the type is a parameter here.
///
/// `secret_settings` is still needed in full: it carries the per-backend
/// configuration (Bitwarden unlock, the 1Password token, the Passbolt server and
/// passphrase, the `pass` store directory, the portable file's path and
/// passphrase) that constructing the backend requires.
///
/// `KeePassXc` / `KdbxFile` are **not** handled here. They resolve to the system
/// keyring, which is correct for `dispatch_vault_op`'s callers — KDBX proper goes
/// through `KeePassStatus` — but would be a silent substitution for a transfer
/// that names KeePass explicitly. [`TransferPort`] intercepts those two variants
/// for that reason.
///
/// # Errors
///
/// Returns a human-readable error string if the backend is unavailable or the
/// operation fails.
pub fn dispatch_vault_op_for(
    secret_settings: &rustconn_core::config::SecretSettings,
    backend_type: rustconn_core::config::SecretBackendType,
    lookup_key: &str,
    op: VaultOp<'_>,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    // Times every vault retrieve/store/delete, labelled by operation and by the
    // backend transport it ran against. The 0.24 retrieve/store targets are read
    // from these lines. Off unless `RUST_LOG=rustconn::perf=info`.
    let _perf = rustconn_core::tracing::perf::PerfSpan::new(
        match op {
            VaultOp::Store(_) => "vault.store",
            VaultOp::Retrieve | VaultOp::RetrieveFor { .. } => "vault.retrieve",
            VaultOp::Delete => "vault.delete",
        },
        perf_transport_label(backend_type),
    );

    // One budget for whichever operation follows, derived from the backend that
    // was named rather than assumed to be a local one.
    let budget = vault_op_timeout(backend_type);

    // Serialise against any other in-flight vault op — see VAULT_OP_LOCK. Held
    // for the whole build-plus-operation so a concurrent call cannot slip its
    // backend construction (a Bitwarden unlock, an Argon2id derivation) between
    // this one's lock and its work. Recover a poisoned guard rather than
    // propagating the panic and wedging the backend for the session.
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // A Bitwarden op also waits for a background `bw sync` of its account.
    let account = (backend_type == rustconn_core::config::SecretBackendType::Bitwarden)
        .then(|| bitwarden_account_lock(secret_settings.bitwarden_data_dir.as_deref()));
    let _account = account.as_ref().map(|lock| {
        lock.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });

    crate::async_utils::with_runtime(|rt| {
        let backend = build_single_backend(secret_settings, backend_type, rt)?;

        match op {
            VaultOp::Store(creds) => {
                tracing::debug!(
                    %lookup_key,
                    ?backend_type,
                    "dispatch_vault_op: storing credentials"
                );
                rt.block_on(async {
                    tokio::time::timeout(budget, backend.store(lookup_key, creds))
                        .await
                        .map_err(|_| vault_op_timed_out("store", budget))?
                        .map_err(|e| format!("{e}"))
                })?;
                tracing::debug!(%lookup_key, "dispatch_vault_op: store succeeded");
                Ok(None)
            }
            VaultOp::Retrieve | VaultOp::RetrieveFor { .. } => {
                let identity = lookup_identity(lookup_key, &op);
                tracing::debug!(
                    %lookup_key,
                    ?backend_type,
                    aliases = ?identity.aliases(),
                    "dispatch_vault_op: retrieving credentials"
                );
                let result = rt.block_on(async {
                    tokio::time::timeout(budget, backend.retrieve_identity(identity))
                        .await
                        .map_err(|_| vault_op_timed_out("retrieve", budget))?
                        .map_err(|e| format!("{e}"))
                })?;
                tracing::debug!(
                    %lookup_key,
                    found = result.is_some(),
                    "dispatch_vault_op: retrieve completed"
                );
                if backend_type == rustconn_core::config::SecretBackendType::Bitwarden {
                    refresh_in_background(secret_settings);
                }
                Ok(result)
            }
            VaultOp::Delete => {
                rt.block_on(async {
                    tokio::time::timeout(budget, backend.delete(lookup_key))
                        .await
                        .map_err(|_| vault_op_timed_out("delete", budget))?
                        .map_err(|e| format!("{e}"))
                })?;
                Ok(None)
            }
        }
    })
    .and_then(|r| r)
}

// ─────────────────────────────────────────────────────────────────────────────
// Credential transfer between backends
// ─────────────────────────────────────────────────────────────────────────────
