//! Deleting credentials and SPA keys.

use super::*;

/// Deletes a connection's vault credentials from the configured backend.
///
/// For KeePass backends, deletes the hierarchical entry. For flat backends,
/// every key format from [`vault_keys_for_connection`] is deleted so that
/// entries written by earlier releases do not survive the connection.
///
/// This runs on permanent deletion — either when the undo window for a deleted
/// connection closes, or when the trash is emptied — never on the soft-delete
/// itself, so that Undo restores a connection with its password intact.
pub(super) fn delete_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
) -> Result<(), String> {
    use rustconn_core::config::SecretBackendType;
    let settings = connection_store(settings, groups, connection);
    let protocol_str = connection
        .protocol_config
        .protocol_type()
        .as_str()
        .to_lowercase();
    let backend_type = select_backend_for_load(&settings.secrets);

    tracing::debug!(
        ?backend_type,
        connection_name = %connection.name,
        protocol = %protocol_str,
        "Deleting vault credential for connection"
    );

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if let Some(kdbx_path) = settings.secrets.kdbx_path.as_ref() {
                // Built by the same helper the Trash guard compares with.
                let full_entry_path = kdbx_connection_entry(groups, connection, &protocol_str);
                let key_file = settings.secrets.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);
                // Actually remove the entry via keepassxc-cli (previously this
                // only overwrote it with an empty password as a best-effort,
                // leaving the entry behind in the database).
                rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
                    kdbx,
                    settings.secrets.kdbx_password.as_ref(),
                    key,
                    &full_entry_path,
                    settings.secrets.kdbx_yubikey_slot.as_deref(),
                    settings.secrets.kdbx_read_only,
                )
                .map_err(|e| format!("{e}"))
            } else {
                Ok(()) // No KDBX configured, nothing to clean
            }
        }
        _ => {
            // Delete every key format this connection may have been stored
            // under. Best-effort per key: a backend that does not hold one of
            // the legacy keys must not abort cleanup of the others, but a
            // failure on the primary key is still reported.
            let keys = vault_keys_for_connection(groups, connection, &protocol_str, backend_type);
            let mut primary_result = Ok(());
            for (index, key) in keys.iter().enumerate() {
                let result = dispatch_vault_op(&settings.secrets, key, VaultOp::Delete).map(|_| ());
                if let Err(ref e) = result {
                    tracing::debug!(
                        lookup_key = %key,
                        error = %e,
                        "Vault credential delete failed for one key format"
                    );
                }
                if index == 0 {
                    primary_result = result;
                }
            }
            primary_result
        }
    }
}

/// The vault side of the SPA keys (F-08): one entry per key, flat key
/// `rustconn/spa/{id}/{kind}` (see [`rustconn_core::connection::spa_vault`]).
///
/// KDBX takes the key as an entry name like a secret variable does, in the
/// global database: the per-connection database override is not consulted.
pub struct VaultSpaKeyStore<'a>(pub &'a rustconn_core::config::SecretSettings);

impl rustconn_core::connection::spa_vault::SpaKeyStore for VaultSpaKeyStore<'_> {
    fn store(&self, key: &str, value: &secrecy::SecretString) -> Result<(), String> {
        save_secret_by_key(self.0, key, "spa-key", value)
    }

    fn load(&self, key: &str) -> Result<Option<secrecy::SecretString>, String> {
        load_secret_with_key(self.0, "spa-key", key, None, None)
            .map(|found| found.map(|z| secrecy::SecretString::from(z.as_str().to_owned())))
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        use rustconn_core::config::SecretBackendType;

        match select_backend_for_load(self.0) {
            SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
                self.0.kdbx_path.as_ref().map_or(Ok(()), |kdbx_path| {
                    rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
                        std::path::Path::new(kdbx_path),
                        self.0.kdbx_password.as_ref(),
                        self.0.kdbx_key_file.as_deref().map(std::path::Path::new),
                        &format!("RustConn/{key}"),
                        self.0.kdbx_yubikey_slot.as_deref(),
                        self.0.kdbx_read_only,
                    )
                    .map_err(|e| format!("{e}"))
                })
            }
            _ => dispatch_vault_op(self.0, key, VaultOp::Delete).map(|_| ()),
        }
    }
}

/// Moves plaintext SPA keys of all connections into the vault (F-08).
///
/// Runs a moment later on the main loop (so the caller may still hold a state
/// borrow), reads the vault on a worker thread, then clears the file copies
/// that were confirmed. A key the vault refused (locked, missing, read-only)
/// stays in the file and a warning toast says so; the next start or save
/// retries. One run at a time.
pub fn schedule_spa_key_move(state: &crate::state::SharedAppState) {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let state = state.clone();
    gtk4::glib::idle_add_local_once(move || {
        let (pending, secrets) = {
            let Ok(mut st) = state.try_borrow_mut() else {
                return;
            };
            (
                st.connection_manager()
                    .connections_with_plaintext_spa_keys(),
                st.settings().secrets.clone(),
            )
        };
        if pending.is_empty() || RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        crate::utils::spawn_blocking_with_callback(
            move || {
                rustconn_core::connection::spa_vault::move_keys_to_vault(
                    &pending,
                    &VaultSpaKeyStore(&secrets),
                )
            },
            move |report| {
                RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
                for (id, why) in &report.failed {
                    tracing::warn!(connection_id = %id, reason = %why, "SPA key stays in connections.toml");
                }
                if let Ok(mut st) = state.try_borrow_mut() {
                    match st.connection_manager().apply_spa_vault_move(&report.moved) {
                        Ok(0) => {}
                        Ok(n) => {
                            tracing::info!(connections = n, "SPA keys moved to the vault");
                            crate::toast::show_info_toast_on_active_window(&crate::i18n::i18n(
                                "SPA keys moved to the secret store. connections.toml.pre-spa-vault.bak still holds them. It is deleted after the first successful SPA connection",
                            ));
                        }
                        Err(e) => tracing::error!(error = %e, "SPA keys stay in connections.toml"),
                    }
                }
                if !report.failed.is_empty() {
                    crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n(
                        "SPA keys could not be moved to the vault and stay in the connection file",
                    ));
                }
            },
        );
    });
}

/// Removes the SPA key entries of a permanently deleted connection.
///
/// Only runs for a connection whose file says a key is in the vault, so a
/// connection without SPA costs no vault call. Best effort: a failure is logged.
pub(super) fn delete_spa_keys(
    settings: &rustconn_core::config::AppSettings,
    connection: &rustconn_core::models::Connection,
) {
    use rustconn_core::connection::spa_vault::{VaultFlags, remove_spa_keys};

    let flags = VaultFlags::of(connection.spa_config.as_ref());
    if flags.is_empty() {
        return;
    }
    for error in remove_spa_keys(connection.id, flags, &VaultSpaKeyStore(&settings.secrets)) {
        tracing::warn!(
            connection_id = %connection.id,
            %error,
            "Could not delete an SPA key from the vault"
        );
    }
}

/// Removes the SPA entries an edit left behind (SPA switched off), after the
/// dialog saved. Runs on a worker thread; a failure is a toast, because the
/// entries stay in the vault with no flag pointing at them.
pub fn remove_orphaned_spa_keys(
    settings: &rustconn_core::config::AppSettings,
    old: &rustconn_core::models::Connection,
    new: &rustconn_core::models::Connection,
) {
    use rustconn_core::connection::spa_vault::{orphaned_after_edit, remove_spa_keys};

    let orphans = orphaned_after_edit(old, new);
    if orphans.is_empty() {
        return;
    }
    let secrets = settings.secrets.clone();
    let id = old.id;
    crate::utils::spawn_blocking_with_callback(
        move || remove_spa_keys(id, orphans, &VaultSpaKeyStore(&secrets)),
        move |errors| {
            for error in &errors {
                tracing::warn!(connection_id = %id, %error, "Could not remove an unused SPA key from the vault");
            }
            if !errors.is_empty() {
                crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n(
                    "Unused SPA keys could not be removed from the vault",
                ));
            }
        },
    );
}

/// Copies the SPA vault entries of each `(original, copy)` pair to the copy's
/// id, after the copies exist (duplicate, group duplicate, paste).
///
/// Runs on a worker thread. A pair whose copy did not fully arrive has its
/// `*_key_in_vault` flags cleared again and a toast says so, so no connection
/// claims a key the vault lacks. Pairs without a vaulted SPA key cost nothing.
pub fn schedule_spa_key_copy(
    state: &crate::state::SharedAppState,
    pairs: Vec<(
        rustconn_core::models::Connection,
        rustconn_core::models::Connection,
    )>,
) {
    use rustconn_core::connection::spa_vault::{VaultFlags, copy_spa_keys};

    let pairs: Vec<_> = pairs
        .into_iter()
        .filter(|(from, _)| !VaultFlags::of(from.spa_config.as_ref()).is_empty())
        .collect();
    if pairs.is_empty() {
        return;
    }
    let state = state.clone();
    gtk4::glib::idle_add_local_once(move || {
        let Ok(st) = state.try_borrow() else {
            return;
        };
        let secrets = st.settings().secrets.clone();
        drop(st);
        crate::utils::spawn_blocking_with_callback(
            move || {
                let store = VaultSpaKeyStore(&secrets);
                pairs
                    .iter()
                    .filter_map(|(from, to)| {
                        let cfg = from.spa_config.as_ref()?;
                        let report = copy_spa_keys(from.id, cfg, to.id, &store);
                        (!report.missing.is_empty()).then_some((to.id, report))
                    })
                    .collect::<Vec<_>>()
            },
            move |failed| {
                if failed.is_empty() {
                    return;
                }
                for (id, report) in &failed {
                    for error in &report.failed {
                        tracing::warn!(connection_id = %id, %error, "SPA keys were not copied to the duplicate");
                    }
                    if let Ok(mut st) = state.try_borrow_mut()
                        && let Err(e) = st
                            .connection_manager()
                            .clear_spa_vault_flags(*id, report.missing)
                    {
                        tracing::error!(connection_id = %id, error = %e, "Could not clear the SPA key flags");
                    }
                }
                crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n(
                    "SPA keys were not copied to the new connection; open it and enter them again",
                ));
            },
        );
    });
}

/// The KDBX entry `delete_vault_credential` removes for `connection`: the
/// full hierarchical path, `RustConn/` prefix included, plus the protocol
/// suffix — e.g. `"RustConn/Group/Name (rdp)"`, the format
/// `delete_entry_from_kdbx` (and the CLI) expect.
pub(super) fn kdbx_connection_entry(
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
    protocol_str: &str,
) -> String {
    let entry_path = rustconn_core::secret::KeePassHierarchy::build_entry_path(connection, groups);
    format!("{entry_path} ({protocol_str})")
}

/// Every key `delete_vault_credential` removes for `connection` on
/// `backend_type`, the key the credential is stored under today first.
pub(super) fn vault_keys_deleted_for(
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
    backend_type: rustconn_core::config::SecretBackendType,
) -> Vec<String> {
    use rustconn_core::config::SecretBackendType;

    let protocol_str = connection
        .protocol_config
        .protocol_type()
        .as_str()
        .to_lowercase();
    if matches!(
        backend_type,
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
    ) {
        return vec![kdbx_connection_entry(groups, connection, &protocol_str)];
    }
    vault_keys_for_connection(groups, connection, &protocol_str, backend_type)
}

/// The key `connection`'s credential is stored under today: the first of the
/// keys `delete_vault_credential` would remove for it.
pub(super) fn current_vault_key(
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
    backend_type: rustconn_core::config::SecretBackendType,
) -> Option<String> {
    vault_keys_deleted_for(groups, connection, backend_type)
        .into_iter()
        .next()
}

/// Finds a live connection whose credential would go with `trashed`'s if the
/// latter were deleted now.
///
/// A vault key is built from a connection's name, group path and protocol —
/// never from its id — so a trashed connection and a live one that agree on
/// those three resolve to the same entry. Group Sync produces exactly that
/// pair whenever it recreates a connection: the old copy goes to the Trash,
/// and the new one keeps the name and lands in the same group. Emptying the
/// Trash then deleted the live copy's password together with the old one's.
///
/// Each live connection's current key is compared with every key deleting
/// `trashed` removes, using the builders `delete_vault_credential` uses, so
/// `groups` must be the hierarchy that delete is called with. Any live
/// connection counts, whatever its password source: keeping a shared entry
/// costs an orphan at worst, deleting it costs a password.
///
/// A live vault connection that reads an entry chosen in the vault counts as
/// well when that entry may be in the trashed one's store: the entry is
/// named by an opaque backend id, which may be RustConn's own entry for
/// `trashed`, and names cannot disprove it (the rule `password_addresses`
/// applies to an edit).
#[must_use]
pub fn live_connection_sharing_vault_key<'a>(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    trashed: &rustconn_core::models::Connection,
    live: &'a [rustconn_core::models::Connection],
) -> Option<&'a rustconn_core::models::Connection> {
    let removed = connection_store(settings, groups, trashed);
    let backend_type = select_backend_for_load(&removed.secrets);
    let doomed = vault_keys_deleted_for(groups, trashed, backend_type);
    // ponytail: rebuilds every live key for each trashed connection, so a purge
    // is O(trashed × live); fine for a Trash of dozens against hundreds of
    // connections — collect the live keys into a HashSet once per purge if a
    // profile ever shows it.
    live.iter()
        .filter(|candidate| candidate.id != trashed.id)
        .find(|candidate| {
            let store = connection_store(settings, groups, candidate);
            let reads_chosen_entry = candidate.password_source
                == rustconn_core::models::PasswordSource::Vault
                && candidate.chosen_vault_entry().is_some();
            same_profile_store(&removed.secrets, &store.secrets) != Some(false)
                && (reads_chosen_entry
                    || current_vault_key(
                        groups,
                        candidate,
                        select_backend_for_load(&store.secrets),
                    )
                    .is_some_and(|key| doomed.contains(&key)))
        })
}

/// Deletes a trashed connection's vault credential, unless a live connection
/// still resolves to the same entry (see [`live_connection_sharing_vault_key`]).
///
/// Used by every permanent delete — the Undo window closing and emptying the
/// Trash — in place of a bare `delete_vault_credential`.
///
/// # Errors
///
/// Returns the error of `delete_vault_credential`. Keeping a shared entry is
/// not an error.
pub fn delete_trashed_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    trashed: &rustconn_core::models::Connection,
    live: &[rustconn_core::models::Connection],
) -> Result<(), String> {
    delete_spa_keys(settings, trashed);
    if trashed.password_source != rustconn_core::models::PasswordSource::Vault {
        return Ok(());
    }
    if let Some(twin) = live_connection_sharing_vault_key(settings, groups, trashed, live) {
        tracing::debug!(
            connection_id = %trashed.id,
            connection_name = %trashed.name,
            live_connection_id = %twin.id,
            "Kept a trashed connection's vault credential: a live connection uses the same key"
        );
        return Ok(());
    }
    delete_vault_credential(settings, groups, trashed)
}

/// Deletes a group's vault credentials from the configured backend.
///
/// Similar to `delete_vault_credential` but for group-level passwords.
pub fn delete_group_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    group: &rustconn_core::models::ConnectionGroup,
) -> Result<(), String> {
    use rustconn_core::config::SecretBackendType;
    let profile = group
        .secret_backend
        .filter(|_| !group.secret_backend_off)
        .or_else(|| rustconn_core::secret::resolve_group_secret_backend(group.parent_id, groups));
    let settings = &*settings_for_profile(settings, profile);
    let backend_type = select_backend_for_load(&settings.secrets);

    tracing::debug!(
        ?backend_type,
        group_name = %group.name,
        "Deleting vault credential for group"
    );

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            // From the group value itself, not only its id: the group may
            // already be gone from `groups` when its credential is purged.
            let local = group.kdbx_path_override.clone().or_else(|| {
                rustconn_core::secret::resolve_group_kdbx_path_override(group.parent_id, groups)
            });
            if let Some(kdbx_path) = settings.secrets.database_for(profile, local.as_deref()) {
                let group_path =
                    rustconn_core::secret::KeePassHierarchy::build_group_entry_path(group, groups);
                let key_file = settings.secrets.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);
                // Actually remove the entry. Overwriting it with an empty
                // username/password (the previous behaviour) left a visible
                // orphan entry in the user's database after the group was gone.
                rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
                    kdbx,
                    settings.secrets.kdbx_password.as_ref(),
                    key,
                    &group_path,
                    settings.secrets.kdbx_yubikey_slot.as_deref(),
                    settings.secrets.kdbx_read_only,
                )
                .map_err(|e| format!("{e}"))
            } else {
                Ok(())
            }
        }
        _ => {
            let lookup_key = group.id.to_string();
            dispatch_vault_op(&settings.secrets, &lookup_key, VaultOp::Delete)?;
            Ok(())
        }
    }
}

/// Copies vault credentials from one connection to another.
///
/// Retrieves credentials under the old connection's key and stores them
/// under the new connection's key. Used during clipboard paste to duplicate
/// credentials for the copied connection.
pub fn copy_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    old_conn: &rustconn_core::models::Connection,
    new_conn: &rustconn_core::models::Connection,
) -> Result<(), String> {
    if !edit_moves_own_password(old_conn, new_conn) {
        return Ok(());
    }
    copy_connection_password(settings, groups, groups, old_conn, new_conn, None).map(|_| ())
}
