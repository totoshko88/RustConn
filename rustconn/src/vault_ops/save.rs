//! Saving, renaming and editing connection and group passwords.

use super::*;

/// The `.kdbx` file a connection's Vault entry lives in (issue #411): the
/// connection's own override, else the nearest group's, else the global
/// database from Settings → Secrets.
///
/// Every KDBX read and write for one connection goes through this, so a
/// password is written to the same file a connect reads it from.
#[must_use]
pub fn kdbx_path_for_connection(
    settings: &rustconn_core::config::AppSettings,
    conn: &rustconn_core::models::Connection,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> Option<std::path::PathBuf> {
    let local = rustconn_core::secret::resolve_kdbx_path_override(conn, groups);
    settings
        .secrets
        .database_for(
            rustconn_core::secret::resolve_secret_backend(conn, groups),
            local.as_deref(),
        )
        .map(std::path::Path::to_owned)
}

/// The `.kdbx` file a group's own Vault credential lives in (issue #411): the
/// group's override, else the nearest ancestor's, else the global database.
#[must_use]
pub fn kdbx_path_for_group(
    settings: &rustconn_core::config::AppSettings,
    group_id: uuid::Uuid,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> Option<std::path::PathBuf> {
    let local = rustconn_core::secret::resolve_group_kdbx_path_override(Some(group_id), groups);
    settings
        .secrets
        .database_for(
            rustconn_core::secret::resolve_group_secret_backend(Some(group_id), groups),
            local.as_deref(),
        )
        .map(std::path::Path::to_owned)
}

/// Saves a connection password to the configured vault backend.
///
/// Dispatches to KeePass (hierarchical) or generic backend (flat key)
/// based on the current settings. Password is taken as `&SecretString`
/// so plaintext copies do not leak via call-site `String`s — see
/// `secrets-guide.md`.
#[expect(
    clippy::too_many_arguments,
    reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
)]
pub fn save_password_to_vault(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    conn: Option<&rustconn_core::models::Connection>,
    conn_name: &str,
    conn_host: &str,
    protocol: rustconn_core::models::ProtocolType,
    username: &str,
    password: &secrecy::SecretString,
    conn_id: uuid::Uuid,
) {
    save_password_then(
        settings,
        groups,
        conn,
        conn_name,
        conn_host,
        protocol,
        username,
        password,
        conn_id,
        || {},
    );
}
#[expect(
    clippy::too_many_arguments,
    reason = "shared password save path plus success-only cleanup"
)]
pub(super) fn save_password_then(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    conn: Option<&rustconn_core::models::Connection>,
    conn_name: &str,
    conn_host: &str,
    protocol: rustconn_core::models::ProtocolType,
    username: &str,
    password: &secrecy::SecretString,
    conn_id: uuid::Uuid,
    after_primary_write: impl FnOnce() + Send + 'static,
) {
    use secrecy::ExposeSecret;
    // A connection reading an entry the user chose never writes: that entry is
    // the user's, and RustConn's own would never be read.
    if conn.is_some_and(|c| c.chosen_vault_entry().is_some()) {
        tracing::debug!("Not saving: the connection reads a vault entry the user chose");
        return;
    }
    let settings = &*settings_for_profile(
        settings,
        conn.and_then(|c| rustconn_core::secret::resolve_secret_backend(c, groups)),
    );
    let protocol_str = protocol.as_str().to_lowercase();

    // A password is about to exist where the connect path may have recorded that
    // none did, so drop that record before the write is even attempted (#307).
    // Here rather than at the seven call sites: this function is the choke point,
    // so a new caller cannot forget it. In the prologue rather than after the
    // store because the write happens on a worker whose completion this function
    // does not observe, and because a forget that turns out to have been
    // unnecessary costs one vault lookup.
    crate::vault_miss_cache::forget(conn_id);

    if settings.secrets.kdbx_enabled
        && matches!(
            settings.secrets.preferred_backend,
            rustconn_core::config::SecretBackendType::KeePassXc
                | rustconn_core::config::SecretBackendType::KdbxFile
        )
    {
        // KeePass backend — use hierarchical path, in the database the
        // connection resolves to (its own, a group's, or the global one).
        let kdbx_path = match conn {
            Some(c) => kdbx_path_for_connection(settings, c, groups),
            None => settings.secrets.kdbx_path.clone(),
        };
        if let Some(kdbx_path) = kdbx_path {
            // Which of the two KDBX rows the user picked, so a failure can name
            // it. The branch condition guarantees this is `KeePassXc` or
            // `KdbxFile`; it is read rather than hardcoded so the message follows
            // the selection.
            let kdbx_backend = settings.secrets.preferred_backend;
            let key_file = settings.secrets.kdbx_key_file.clone();
            let db_password = settings.secrets.kdbx_password.clone();
            let yubikey_slot = settings.secrets.kdbx_yubikey_slot.clone();
            let read_only = settings.secrets.kdbx_read_only;
            let entry_name = if let Some(c) = conn {
                let entry_path =
                    rustconn_core::secret::KeePassHierarchy::build_entry_path(c, groups);
                let base_path = entry_path.strip_prefix("RustConn/").unwrap_or(&entry_path);
                format!("{base_path} ({protocol_str})")
            } else {
                format!("{conn_name} ({protocol_str})")
            };
            let username = username.to_string();
            let url = format!("{}://{}", protocol_str, conn_host);
            // The closure below is `move` and runs on another thread, so it needs
            // an owned secret. `SecretString` is `SecretBox<str>` and `str` is not
            // `Clone`, so the secret cannot simply be cloned into it; an `Arc`
            // shares it without a second plaintext copy, which is the same shape
            // `db_password` already uses in the bulk-transfer path below. Cloning
            // the `SecretString` instead would duplicate the `Box<str>`, i.e. make
            // exactly the second plaintext this avoids.
            //
            // The argument has to stay a `to_string()` of a `&str`. That path is
            // `Vec::with_capacity(len)`, so capacity equals length and the
            // `into_boxed_str()` inside `SecretString::from` cannot reallocate.
            // Build the `String` any other way — `format!`, or pushing — and the
            // shrink-to-fit realloc becomes live, freeing the original buffer
            // *unzeroed* and making this weaker than the `Zeroizing<String>` it
            // replaced.
            let pwd = std::sync::Arc::new(secrecy::SecretString::from(
                password.expose_secret().to_string(),
            ));

            crate::utils::spawn_blocking_with_callback(
                move || {
                    let kdbx = std::path::Path::new(&kdbx_path);
                    let key = key_file.as_ref().map(std::path::Path::new);
                    rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
                        kdbx,
                        db_password.as_ref(),
                        key,
                        &entry_name,
                        &username,
                        &pwd,
                        Some(&url),
                        yubikey_slot.as_deref(),
                        read_only,
                    )
                    .inspect(|()| after_primary_write())
                },
                move |result| {
                    if let Err(e) = result {
                        tracing::error!(%conn_id, error = %e, "KDBX refused the password");
                        // No fallback offer here. The KDBX database is a file the
                        // user chose and manages, and a write that failed against
                        // it is a problem with that file — silently or otherwise
                        // putting the password somewhere else would split their
                        // database, which is the opposite of what picking a
                        // database backend asks for.
                        show_vault_store_failed_dialog(kdbx_backend, &e, None);
                    } else {
                        tracing::info!(%conn_id, "Password saved to the KDBX database");
                    }
                },
            );
        }
    } else {
        // Generic backend — dispatch via consolidated helper.
        // Use the same key format that the resolver expects for each backend,
        // so that store and resolve are consistent.
        let backend_type = select_backend_for_load(&settings.secrets);
        // For LibSecret, include group path to prevent name collisions (issue #264).
        // A connection always gets the "RustConn/" prefix, grouped or not, which is
        // what `generate_store_key_for_connection` is for; quick-connect has no
        // connection to take a group from, so it keeps the flat legacy format.
        let lookup_key = match conn {
            Some(c) => generate_store_key_for_connection(
                conn_name,
                conn_host,
                &protocol_str,
                backend_type,
                c.group_id,
                groups,
            ),
            None => generate_store_key(conn_name, conn_host, &protocol_str, backend_type),
        };
        tracing::debug!(
            %lookup_key,
            ?backend_type,
            conn_name,
            conn_host,
            protocol_str,
            "save_password_to_vault: storing with key"
        );
        // One `Arc<Credentials>` shared by the write and by the possible second
        // write after the dialog, so asking the user where the password should go
        // costs no additional plaintext copy. The one copy is `password.clone()`,
        // which the previous version made too; what is new is that it is not made
        // twice when a retry happens.
        let creds = std::sync::Arc::new(rustconn_core::models::Credentials {
            username: Some(username.to_string()),
            password: Some(password.clone()),
            domain: None,
        });
        let secret_settings = settings.secrets.clone();
        let creds_worker = std::sync::Arc::clone(&creds);
        let settings_worker = secret_settings.clone();
        let key_worker = lookup_key.clone();

        crate::utils::spawn_blocking_with_callback(
            move || {
                store_primary_blocking(&settings_worker, &key_worker, &creds_worker)
                    .inspect(|()| after_primary_write())
            },
            move |result: Result<(), rustconn_core::error::SecretError>| match result {
                Ok(()) => {
                    tracing::info!(
                        ?backend_type,
                        %conn_id,
                        "Password saved to the selected vault backend"
                    );
                }
                Err(e) => {
                    // `warn`, not `error`: the write did not happen, but the user
                    // is about to be asked what to do about it, so this is not the
                    // end of the story.
                    tracing::warn!(
                        ?backend_type,
                        %conn_id,
                        error = %e,
                        "Selected vault backend refused the password"
                    );
                    let on_fallback = encrypted_file_fallback_enabled(&secret_settings).then(|| {
                        let settings_retry = secret_settings.clone();
                        let key_retry = lookup_key.clone();
                        let creds_retry = std::sync::Arc::clone(&creds);
                        Box::new(move || {
                            crate::utils::spawn_blocking_with_callback(
                                move || {
                                    store_in_encrypted_file_blocking(
                                        &settings_retry,
                                        &key_retry,
                                        &creds_retry,
                                    )
                                },
                                move |retry: Result<(), String>| match retry {
                                    Ok(()) => {
                                        tracing::info!(
                                            %conn_id,
                                            "Password saved to the encrypted file at the user's request"
                                        );
                                        show_saved_to_fallback_toast(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                        );
                                    }
                                    Err(msg) => {
                                        tracing::error!(
                                            %conn_id,
                                            error = %msg,
                                            "Encrypted-file write refused after the user chose it"
                                        );
                                        show_vault_store_failed_dialog(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                            &rustconn_core::error::SecretError::StoreFailed(msg),
                                            None,
                                        );
                                    }
                                },
                            );
                        }) as Box<dyn FnOnce()>
                    });
                    show_vault_store_failed_dialog(backend_type, &e, on_fallback);
                }
            },
        );
    }
}

/// Saves a group password to the configured vault backend.
///
/// Password is taken as `&SecretString` so plaintext copies do not leak
/// via call-site `String`s.
pub fn save_group_password_to_vault(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    group_id: uuid::Uuid,
    group_path: &str,
    lookup_key: &str,
    username: &str,
    password: &secrecy::SecretString,
) {
    use secrecy::ExposeSecret;
    let settings = &*settings_for_profile(
        settings,
        rustconn_core::secret::resolve_group_secret_backend(Some(group_id), groups),
    );

    if settings.secrets.kdbx_enabled
        && matches!(
            settings.secrets.preferred_backend,
            rustconn_core::config::SecretBackendType::KeePassXc
                | rustconn_core::config::SecretBackendType::KdbxFile
        )
    {
        // The group's own database, else an ancestor's, else the global one —
        // the file an Inherit connection under this group reads (issue #411).
        if let Some(kdbx_path) = kdbx_path_for_group(settings, group_id, groups) {
            // See the connection path: read rather than hardcoded so a failure
            // names the row the user actually picked.
            let kdbx_backend = settings.secrets.preferred_backend;
            let key_file = settings.secrets.kdbx_key_file.clone();
            let db_password = settings.secrets.kdbx_password.clone();
            let yubikey_slot = settings.secrets.kdbx_yubikey_slot.clone();
            let read_only = settings.secrets.kdbx_read_only;
            let entry_name = group_path
                .strip_prefix("RustConn/")
                .unwrap_or(group_path)
                .to_string();
            let username_val = username.to_string();
            // Owned for the `move` closure, shared rather than copied — see the
            // note in `save_password_to_vault` above.
            let password_val = std::sync::Arc::new(secrecy::SecretString::from(
                password.expose_secret().to_string(),
            ));

            crate::utils::spawn_blocking_with_callback(
                move || {
                    let kdbx = std::path::Path::new(&kdbx_path);
                    let key = key_file.as_ref().map(std::path::Path::new);
                    rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
                        kdbx,
                        db_password.as_ref(),
                        key,
                        &entry_name,
                        &username_val,
                        &password_val,
                        None,
                        yubikey_slot.as_deref(),
                        read_only,
                    )
                },
                move |result| {
                    if let Err(e) = result {
                        tracing::error!(error = %e, "KDBX refused the group password");
                        show_vault_store_failed_dialog(kdbx_backend, &e, None);
                    } else {
                        tracing::info!("Group password saved to the KDBX database");
                    }
                },
            );
        }
    } else {
        // Same shape as the connection path above: the selected backend alone is
        // written to, and a refusal asks the user where the password should go
        // rather than relocating it silently.
        let backend_type = select_backend_for_load(&settings.secrets);
        let lookup_key = lookup_key.to_string();
        let creds = std::sync::Arc::new(rustconn_core::models::Credentials {
            username: Some(username.to_string()),
            password: Some(password.clone()),
            domain: None,
        });
        let secret_settings = settings.secrets.clone();
        let creds_worker = std::sync::Arc::clone(&creds);
        let settings_worker = secret_settings.clone();
        let key_worker = lookup_key.clone();

        crate::utils::spawn_blocking_with_callback(
            move || store_primary_blocking(&settings_worker, &key_worker, &creds_worker),
            move |result: Result<(), rustconn_core::error::SecretError>| match result {
                Ok(()) => {
                    tracing::info!(
                        ?backend_type,
                        "Group password saved to the selected backend"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        ?backend_type,
                        error = %e,
                        "Selected vault backend refused the group password"
                    );
                    let on_fallback = encrypted_file_fallback_enabled(&secret_settings).then(|| {
                        let settings_retry = secret_settings.clone();
                        let key_retry = lookup_key.clone();
                        let creds_retry = std::sync::Arc::clone(&creds);
                        Box::new(move || {
                            crate::utils::spawn_blocking_with_callback(
                                move || {
                                    store_in_encrypted_file_blocking(
                                        &settings_retry,
                                        &key_retry,
                                        &creds_retry,
                                    )
                                },
                                move |retry: Result<(), String>| match retry {
                                    Ok(()) => {
                                        tracing::info!(
                                            "Group password saved to the encrypted file at the user's request"
                                        );
                                        show_saved_to_fallback_toast(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                        );
                                    }
                                    Err(msg) => {
                                        tracing::error!(
                                            error = %msg,
                                            "Encrypted-file write refused after the user chose it"
                                        );
                                        show_vault_store_failed_dialog(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                            &rustconn_core::error::SecretError::StoreFailed(msg),
                                            None,
                                        );
                                    }
                                },
                            );
                        }) as Box<dyn FnOnce()>
                    });
                    show_vault_store_failed_dialog(backend_type, &e, on_fallback);
                }
            },
        );
    }
}

/// Renames a credential in the configured vault backend when a connection
/// is renamed.
///
/// Thin wrapper over [`migrate_vault_credential_for_edit`]; `protocol_str` is
/// accepted for call-site compatibility but the protocol is derived from
/// `updated_conn` so that a caller cannot pass one that disagrees with it.
/// `settings` are the application's, not narrowed to a profile: the
/// migration narrows them itself, and a second narrowing finds no profile in
/// the first one's result.
///
/// # Errors
///
/// Returns a human-readable error string if the backend rejects the migration.
pub fn rename_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    updated_conn: &rustconn_core::models::Connection,
    old_name: &str,
    _protocol_str: &str,
    live: &[rustconn_core::models::Connection],
) -> Result<(), String> {
    let mut old_conn = updated_conn.clone();
    old_conn.name = old_name.to_string();
    migrate_vault_credential_for_edit(settings, groups, groups, &old_conn, updated_conn, live)
}

pub use rustconn_core::secret::{
    CredentialTransferItem, import_store_key, plan_credential_transfer, plan_vault_key_migration,
    select_backend_for_load, transfer_key_for_group, transfer_keys_for_connection,
};

/// A connection's backend and its physical database, resolved before narrowing.
pub(super) fn connection_store<'a>(
    settings: &'a rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    conn: &rustconn_core::models::Connection,
) -> std::borrow::Cow<'a, rustconn_core::config::AppSettings> {
    let mut store = settings_for_profile(
        settings,
        rustconn_core::secret::resolve_secret_backend(conn, groups),
    );
    let db = kdbx_path_for_connection(settings, conn, groups);
    if store.secrets.kdbx_path != db {
        store.to_mut().secrets.kdbx_path = db;
    }
    store
}

/// Save the typed password first. A failed write (including fallback) leaves the old key alone.
///
/// `live` is every connection after the edit; an old key another of them
/// still resolves to is left in place.
pub fn save_edited_password(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    old: &rustconn_core::models::Connection,
    new: &rustconn_core::models::Connection,
    password: &secrecy::SecretString,
    live: &[rustconn_core::models::Connection],
) {
    let cleanup = previous_password(settings, groups, old, new, live);
    save_password_then(
        settings,
        groups,
        Some(new),
        &new.name,
        &new.host,
        new.protocol,
        new.username.as_deref().unwrap_or_default(),
        password,
        new.id,
        move || {
            if let Some((source, backend, key)) = cleanup {
                let result = crate::async_utils::with_runtime(|rt| {
                    TransferPort::open(&source, backend, rt)?.remove(&key, rt)
                });
                if !matches!(result, Ok(Ok(()))) {
                    tracing::warn!("Could not remove the previous password after an edit");
                }
            }
        },
    );
}
