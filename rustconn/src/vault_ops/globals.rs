//! Global secret variables: store, load, cache and prefetch.

use super::*;

/// Saves a secret variable value to the configured vault backend.
///
/// Respects `preferred_backend` from secret settings, using the same
/// backend selection logic as connection passwords. Password is taken
/// as `&SecretString` so plaintext copies do not leak via call-site
/// `String`s.
///
/// # Errors
///
/// Returns an error string if the configured backend is unreachable, the
/// KeePass database cannot be written to, or no fallback backend is
/// available when the primary backend fails.
pub fn save_variable_to_vault(
    settings: &rustconn_core::config::SecretSettings,
    var_name: &str,
    password: &secrecy::SecretString,
) -> Result<(), String> {
    save_secret_by_key(
        settings,
        &rustconn_core::variable_secret_key(var_name),
        var_name,
        password,
    )
}

/// Saves one secret under a flat vault key, in the backend the settings prefer.
///
/// The body of [`save_variable_to_vault`], shared with the SPA keys (F-08):
/// KDBX gets the key as an entry name, every other backend as its flat lookup
/// key. `label` is only for logs and must not be the secret.
///
/// # Errors
///
/// Returns an error string if the configured backend is unreachable, the
/// KeePass database cannot be written to, or no fallback backend is
/// available when the primary backend fails.
pub(super) fn save_secret_by_key(
    settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    var_name: &str,
    password: &secrecy::SecretString,
) -> Result<(), String> {
    use rustconn_core::config::SecretBackendType;

    let backend_type = select_backend_for_load(settings);

    tracing::debug!(?backend_type, var_name, "Saving secret variable to vault");

    let creds = rustconn_core::models::Credentials {
        username: None,
        password: Some(password.clone()),
        domain: None,
    };

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if let Some(kdbx_path) = settings.kdbx_path.as_ref() {
                let key_file = settings.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);
                // No intermediate plaintext at all now that the callee takes a
                // `&SecretString`: this call is synchronous, so the caller's secret
                // can simply be borrowed. It used to copy into a `Zeroizing<String>`
                // because the signature asked for `&str`.
                let result = rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
                    kdbx,
                    settings.kdbx_password.as_ref(),
                    key,
                    lookup_key,
                    "",
                    password,
                    None,
                    settings.kdbx_yubikey_slot.as_deref(),
                    settings.kdbx_read_only,
                );

                match result {
                    Ok(()) => Ok(()),
                    // Read-only is the user's refusal, not an outage: writing the
                    // keyring instead would violate it and leave a copy that
                    // shadows the database's own value.
                    Err(e @ rustconn_core::error::SecretError::ReadOnly(_)) => Err(format!("{e}")),
                    // If KeePass save failed and fallback is enabled, try LibSecret
                    Err(_) if settings.enable_fallback => {
                        tracing::info!(var_name, "KeePass save failed, falling back to LibSecret");
                        dispatch_vault_op(settings, lookup_key, VaultOp::Store(&creds))?;
                        Ok(())
                    }
                    Err(e) => Err(format!("{e}")),
                }
            } else if settings.enable_fallback {
                tracing::info!(
                    var_name,
                    "KeePass not configured, falling back to LibSecret"
                );
                dispatch_vault_op(settings, lookup_key, VaultOp::Store(&creds))?;
                Ok(())
            } else {
                Err("KeePass enabled but no database file configured".to_string())
            }
        }
        _ => {
            dispatch_vault_op(settings, lookup_key, VaultOp::Store(&creds))?;
            Ok(())
        }
    }
}

/// Loads a secret variable value from the configured vault backend,
/// optionally using a custom KeePass entry path or vault entry name.
///
/// When `kdbx_entry_path` is `Some(path)`, the KeePass backend looks up
/// the entry at that exact path (the function prepends `RustConn/` prefix
/// is NOT added — the path is used as-is for direct entry lookup).
/// This allows referencing existing entries in the user's KeePass database.
///
/// When `vault_entry_name` is `Some(name)`, non-KeePass backends
/// (Bitwarden, 1Password, Passbolt, Pass) search for an existing entry
/// by exact name instead of the default `rustconn/var/{name}` key.
/// This allows reusing credentials already stored in the vault.
pub fn load_variable_from_vault_with_path(
    settings: &rustconn_core::config::SecretSettings,
    var_name: &str,
    kdbx_entry_path: Option<&str>,
    vault_entry_name: Option<&str>,
) -> Result<Option<zeroize::Zeroizing<String>>, String> {
    load_secret_with_key(
        settings,
        var_name,
        &rustconn_core::variable_secret_key(var_name),
        kdbx_entry_path,
        vault_entry_name,
    )
}

/// The body of [`load_variable_from_vault_with_path`] for any default flat key;
/// the SPA keys (F-08) call it with no custom entry path or name.
pub(super) fn load_secret_with_key(
    settings: &rustconn_core::config::SecretSettings,
    var_name: &str,
    default_key: &str,
    kdbx_entry_path: Option<&str>,
    vault_entry_name: Option<&str>,
) -> Result<Option<zeroize::Zeroizing<String>>, String> {
    use rustconn_core::config::SecretBackendType;
    use secrecy::ExposeSecret;

    // Filter out empty/whitespace-only custom paths — treat them as "no custom path".
    let effective_custom_path = kdbx_entry_path.filter(|p| !p.trim().is_empty());
    let lookup_key = effective_custom_path.unwrap_or(default_key);
    let backend_type = select_backend_for_load(settings);

    tracing::debug!(
        ?backend_type,
        var_name,
        lookup_key,
        "Loading secret variable from vault"
    );

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if let Some(kdbx_path) = settings.kdbx_path.as_ref() {
                let key_file = settings.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);

                // Custom path → exact lookup (no RustConn/ prefix, no fallbacks)
                // Default path → standard lookup with RustConn/ prefix and fallbacks
                let kdbx_result = if effective_custom_path.is_some() {
                    rustconn_core::secret::KeePassStatus::get_password_from_kdbx_exact(
                        kdbx,
                        settings.kdbx_password.as_ref(),
                        key,
                        lookup_key,
                        settings.kdbx_yubikey_slot.as_deref(),
                    )
                } else {
                    rustconn_core::secret::KeePassStatus::get_password_from_kdbx_with_key(
                        kdbx,
                        settings.kdbx_password.as_ref(),
                        key,
                        lookup_key,
                        None,
                        settings.kdbx_yubikey_slot.as_deref(),
                    )
                }
                .map(|opt| opt.map(|s| zeroize::Zeroizing::new(s.expose_secret().to_string())))
                .map_err(|e| format!("{e}"));

                // If KeePass returned Ok(None) or Err and fallback is enabled,
                // try LibSecret as a fallback (the variable may have been saved
                // there via the "Variable Not Configured" dialog).
                match &kdbx_result {
                    Ok(Some(_)) => kdbx_result,
                    Ok(None) | Err(_) if settings.enable_fallback => {
                        tracing::debug!(
                            var_name,
                            "KeePass lookup returned nothing, trying LibSecret fallback"
                        );
                        let fallback = dispatch_vault_op(settings, default_key, VaultOp::Retrieve);
                        match fallback {
                            Ok(Some(creds)) if creds.expose_password().is_some() => Ok(creds
                                .expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))),
                            _ => kdbx_result,
                        }
                    }
                    _ => kdbx_result,
                }
            } else {
                Err("KeePass enabled but no database file configured".to_string())
            }
        }
        _ => {
            // For non-KeePass backends: if vault_entry_name is set, search by
            // exact name in the vault (Bitwarden, 1Password, etc.) instead of
            // the default rustconn/var/{name} key.
            let effective_entry_name = vault_entry_name.filter(|n| !n.trim().is_empty());

            if let Some(entry_name) = effective_entry_name {
                // Direct lookup by exact vault entry name
                retrieve_by_vault_entry_name(settings, entry_name)
            } else {
                let creds = dispatch_vault_op(settings, default_key, VaultOp::Retrieve)?;
                Ok(creds.and_then(|c| {
                    c.expose_password()
                        .map(|p| zeroize::Zeroizing::new(p.to_string()))
                }))
            }
        }
    }
}

/// Retrieves a password from a vault entry matched by exact name.
///
/// Used when a variable has a custom `vault_entry_name` — searches
/// for an existing entry in Bitwarden/1Password/Passbolt/Pass by
/// its exact name (without `RustConn:` prefix or `rustconn/var/` key).
///
/// # Errors
/// Returns an error string if vault operations fail or time out.
pub(super) fn retrieve_by_vault_entry_name(
    settings: &rustconn_core::config::SecretSettings,
    entry_name: &str,
) -> Result<Option<zeroize::Zeroizing<String>>, String> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::secret::SecretBackend;
    use secrecy::ExposeSecret;

    let backend_type = select_backend_for_load(settings);
    // The Bitwarden arm below opens with `auto_unlock`, which is itself allowed
    // 30 s elsewhere in this module, and then runs a `bw list items` on top of it.
    // Ten seconds could not cover the first step alone.
    let budget = vault_op_timeout(backend_type);

    crate::async_utils::with_runtime(|rt| {
        rt.block_on(async {
            tokio::time::timeout(budget, async {
                match backend_type {
                    SecretBackendType::Bitwarden => {
                        let bw = rustconn_core::secret::auto_unlock(settings)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        let password = bw
                            .find_password_by_exact_name(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(
                            password
                                .map(|p| zeroize::Zeroizing::new(p.expose_secret().to_string())),
                        )
                    }
                    SecretBackendType::OnePassword => {
                        // 1Password: use `op item get "{name}" --fields password`
                        let backend =
                            rustconn_core::secret::OnePasswordBackend::from_secret_settings(
                                settings,
                            );
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::Pass => {
                        // Pass: entry_name is the pass path (e.g. "work/ad-creds")
                        let backend =
                            rustconn_core::secret::PassBackend::from_secret_settings(settings);
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::Passbolt => {
                        let backend =
                            rustconn_core::secret::PassboltBackend::from_secret_settings(settings);
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::ProtonPass => {
                        // Proton Pass: entry_name is the item title in the
                        // RustConn vault (or any vault, with root search on).
                        let backend =
                            rustconn_core::secret::ProtonPassBackend::from_secret_settings(
                                settings,
                            );
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    #[cfg(target_os = "macos")]
                    SecretBackendType::MacOsKeychain => {
                        let backend = rustconn_core::secret::MacOsKeychainBackend::new();
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::EncryptedFile => {
                        // Application-managed encrypted file: retrieve by the
                        // flat entry name (same key scheme as the other
                        // app-managed backends).
                        let backend = rustconn_core::secret::EncryptedFileBackend::new();
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::PortableEncryptedFile => {
                        // Passphrase-based portable file: needs the session
                        // passphrase from settings to unlock.
                        let backend = portable_backend_from_settings(settings);
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    _ => {
                        // System keyring — lookup by entry_name as attribute.
                        // macOS uses the Keychain; LibSecretBackend (oo7) is
                        // not compiled there (R10.1, R10.2).
                        #[cfg(target_os = "macos")]
                        let backend = rustconn_core::secret::MacOsKeychainBackend::new();
                        #[cfg(not(target_os = "macos"))]
                        let backend = rustconn_core::secret::LibSecretBackend::new("rustconn");
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                }
            })
            .await
            .map_err(|_| vault_op_timed_out("retrieve by entry name", budget))?
        })
    })?
}

/// Session cache of resolved secret global variables, keyed by variable name.
///
/// A secret global variable's value lives in the vault, so every connect that
/// substitutes one used to pay a full vault read for it — and a single SSH
/// connect reads the globals two to three times (the ASK scan, the launch
/// substitution, and the reconnect path), each a fresh blocking lookup on the
/// GTK main thread (issue, P1). This caches the resolved `Zeroizing` value
/// for [`GLOBAL_SECRET_TTL`] so the second and third reads of one connect, and
/// a reconnect within the window, cost nothing.
///
/// It mirrors the per-connection credential cache in `crate::state`: same 300 s
/// window, same `Instant` clock, same "a secret in memory for the session is
/// the accepted cost of not asking the vault every time". A miss is not a
/// value here; it is remembered separately and for a minute only
/// ([`GLOBAL_SECRET_MISSES`]). The entry is wiped on drop (`Zeroizing`), and
/// [`invalidate_global_secret_cache`] clears it whenever the variables are
/// saved, so an edited secret is never served stale.
pub(super) static GLOBAL_SECRET_CACHE: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::HashMap<String, (zeroize::Zeroizing<String>, std::time::Instant)>,
    >,
> = std::sync::OnceLock::new();

/// How long a resolved secret global variable is trusted before re-reading it
/// from the vault.
///
/// 300 s, the same window as the per-connection credential cache — long enough
/// that the two-to-three reads of one connect and a quick reconnect are served
/// from memory, short enough that a secret rotated in the vault is picked up
/// within five minutes without a restart.
pub(super) const GLOBAL_SECRET_TTL: std::time::Duration = std::time::Duration::from_secs(300);

pub(super) fn global_secret_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<String, (zeroize::Zeroizing<String>, std::time::Instant)>,
> {
    GLOBAL_SECRET_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Names a vault read came back empty or failed for, with the time of that
/// read.
///
/// A miss is not a cache entry (the next connect may find a secret that was
/// added meanwhile), but a connect that reads its secrets on a worker thread
/// first (issue #516, [`prefetch_global_secrets`]) must not find the same
/// secret missing again when it re-enters, or it would prefetch forever, and
/// the synchronous read behind it must not go back to the vault on the main
/// thread for a secret that was just found absent. So a miss is remembered for
/// [`GLOBAL_SECRET_MISS_TTL`] and read as "tried, nothing". It is cleared with
/// the cache by [`invalidate_global_secret_cache`], and on its own by
/// [`forget_global_secret_misses`] when the vault may answer differently.
pub(super) static GLOBAL_SECRET_MISSES: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
> = std::sync::OnceLock::new();

/// How long a missing or unreadable secret is not looked up again.
///
/// 60 s: long enough to cover the prefetch and the connect that follows it,
/// and a cluster started together; short enough that a secret added to the
/// vault by hand is found by the next connect a minute later. It also stops a
/// failing vault (a locked database, a YubiKey that was not touched) from
/// being asked once per connect.
pub(super) const GLOBAL_SECRET_MISS_TTL: std::time::Duration = std::time::Duration::from_mins(1);

pub(super) fn global_secret_misses()
-> &'static std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>> {
    GLOBAL_SECRET_MISSES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(super) fn recently_missed_global_secret(var_name: &str) -> bool {
    let guard = global_secret_misses()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .get(var_name)
        .is_some_and(|at| at.elapsed() < GLOBAL_SECRET_MISS_TTL)
}

pub(super) fn note_global_secret_miss(var_name: &str) {
    let mut guard = global_secret_misses()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.insert(var_name.to_string(), std::time::Instant::now());
}

/// Reads a fresh (unexpired) cached secret for `var_name`, if any.
pub(super) fn cached_global_secret(var_name: &str) -> Option<zeroize::Zeroizing<String>> {
    let guard = global_secret_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.get(var_name).and_then(|(value, at)| {
        if at.elapsed() < GLOBAL_SECRET_TTL {
            Some(value.clone())
        } else {
            None
        }
    })
}

/// Stores a freshly resolved secret for `var_name`.
pub(super) fn store_global_secret(var_name: &str, value: &zeroize::Zeroizing<String>) {
    let mut guard = global_secret_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.insert(
        var_name.to_string(),
        (value.clone(), std::time::Instant::now()),
    );
}

/// Clears the resolved-secret cache for every global variable.
///
/// Call this whenever the global variables are saved: a secret value may have
/// changed in the vault, so a cached copy must not be served afterwards. Clears
/// the whole map rather than one name because a save rewrites the whole set and
/// the cost of re-reading on the next connect is one vault lookup.
pub fn invalidate_global_secret_cache() {
    let mut guard = global_secret_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.clear();
    forget_global_secret_misses();
}

/// Forgets every remembered miss ([`GLOBAL_SECRET_MISSES`]) and keeps the
/// cached values.
///
/// Call it when the vault may now answer what it could not a minute ago: it
/// was unlocked (a KeePass password or a portable passphrase entered for a
/// connect, the KeePass password read from the keyring at startup, Bitwarden
/// unlocked at startup) or Settings were saved (a KeePass password or key file,
/// a Bitwarden unlock in Settings, another backend). A miss recorded while the
/// vault was locked would otherwise leave the next connect with an empty secret
/// for up to [`GLOBAL_SECRET_MISS_TTL`].
pub fn forget_global_secret_misses() {
    global_secret_misses()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

/// Reads one secret global variable: from the session cache, else from the
/// vault (and then into the cache). `None` for a miss or a failed read, which
/// is remembered briefly ([`GLOBAL_SECRET_MISSES`]) but not cached as a value.
pub(super) fn read_secret_variable(
    secrets: &rustconn_core::config::SecretSettings,
    var: &rustconn_core::Variable,
) -> Option<zeroize::Zeroizing<String>> {
    // Serve from the session cache first: the repeated reads of one connect,
    // and a reconnect within the TTL, must not re-hit the vault (P1).
    if let Some(cached) = cached_global_secret(&var.name) {
        return Some(cached);
    }
    if recently_missed_global_secret(&var.name) {
        return None;
    }
    match load_variable_from_vault_with_path(
        secrets,
        &var.name,
        var.kdbx_entry_path.as_deref(),
        var.vault_entry_name.as_deref(),
    ) {
        Ok(Some(pwd)) => {
            store_global_secret(&var.name, &pwd);
            Some(pwd)
        }
        Ok(None) => {
            tracing::debug!(var_name = %var.name, "No secret found in vault for variable");
            note_global_secret_miss(&var.name);
            None
        }
        Err(e) => {
            tracing::warn!(var_name = %var.name, error = %e, "Failed to load secret variable from vault");
            note_global_secret_miss(&var.name);
            None
        }
    }
}

/// Returns the global variables, with the secrets that `wanted` names restored
/// from the vault.
///
/// Non-secret variables are returned as-is. A secret variable with an empty
/// value is read from the configured vault backend, through the session cache
/// ([`GLOBAL_SECRET_CACHE`]), only when its name is in `wanted`; every other
/// secret keeps its empty value and costs no vault read (issue #516: with
/// KeePass each read is a `keepassxc-cli` run that pays the database's key
/// derivation). Vault load failures are logged but do not prevent other
/// variables from being returned.
///
/// A secret that was read can itself reference another variable
/// (`${OTHER}`), which `VariableManager` expands. Those names are added to
/// `wanted` and read as well, until no new secret is reached; each variable is
/// read once, so a cycle ends.
///
/// When a variable has a custom `kdbx_entry_path`, that path is used
/// for KeePass lookup instead of the default `rustconn/var/{name}`.
pub fn resolve_global_variables_for(
    settings: &rustconn_core::config::AppSettings,
    wanted: &std::collections::BTreeSet<String>,
) -> Vec<rustconn_core::Variable> {
    resolve_variables_for(
        &settings.secrets,
        settings.global_variables.clone(),
        wanted.clone(),
    )
}

pub(super) fn resolve_variables_for(
    secrets: &rustconn_core::config::SecretSettings,
    mut vars: Vec<rustconn_core::Variable>,
    mut wanted: std::collections::BTreeSet<String>,
) -> Vec<rustconn_core::Variable> {
    use zeroize::Zeroize;

    let mut read = vec![false; vars.len()];
    loop {
        let mut progressed = false;
        for (index, var) in vars.iter_mut().enumerate() {
            if read[index]
                || !(var.is_secret && var.value.is_empty())
                || !wanted.contains(&var.name)
            {
                continue;
            }
            read[index] = true;
            progressed = true;
            if let Some(pwd) = read_secret_variable(secrets, var) {
                wanted.extend(rustconn_core::variables::extract_variable_names(&pwd));
                // Zeroize the previous value before overwriting — clone_from
                // frees the old buffer via the allocator (no zeroize), so a
                // stale secret could linger in freed heap memory.
                var.value.zeroize();
                var.value.clone_from(&pwd);
            }
        }
        if !progressed {
            break;
        }
    }
    vars
}

/// The secret global variables in `wanted` that a synchronous
/// [`resolve_global_variables_for`] would still have to read from the vault:
/// secret, empty, neither cached nor recently found missing.
///
/// Only the names `wanted` lists are checked. A name a secret's value adds is
/// read by the same prefetch and cached with it, so it is not missing once
/// its parent is cached.
#[must_use]
pub fn missing_global_secrets(
    settings: &rustconn_core::config::AppSettings,
    wanted: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<String> {
    settings
        .global_variables
        .iter()
        .filter(|v| v.is_secret && v.value.is_empty() && wanted.contains(&v.name))
        .filter(|v| {
            cached_global_secret(&v.name).is_none() && !recently_missed_global_secret(&v.name)
        })
        .map(|v| v.name.clone())
        .collect()
}

/// A snapshot of what [`prefetch_global_secrets`] reads, owned so it can move
/// to a worker thread.
pub struct GlobalSecretPrefetch {
    pub(super) secrets: rustconn_core::config::SecretSettings,
    pub(super) variables: Vec<rustconn_core::Variable>,
    pub(super) wanted: std::collections::BTreeSet<String>,
}

impl GlobalSecretPrefetch {
    /// Captures the settings the read needs: the vault settings and the
    /// variable definitions (a secret's value is empty until it is read).
    #[must_use]
    pub fn new(
        settings: &rustconn_core::config::AppSettings,
        missing: std::collections::BTreeSet<String>,
    ) -> Self {
        Self {
            secrets: settings.secrets.clone(),
            variables: settings.global_variables.clone(),
            wanted: missing,
        }
    }

    /// The same read limited to `names`: the part no prefetch already in
    /// flight reads, so a shared secret is read once.
    #[must_use]
    pub fn restricted_to(mut self, names: &std::collections::BTreeSet<String>) -> Self {
        self.wanted.retain(|name| names.contains(name));
        self
    }
}

/// Reads the secrets of `job` from the vault into the session cache, so the
/// synchronous [`resolve_global_variables_for`] that follows is answered from
/// memory. Blocking: run it on a worker thread. The values stay in the cache
/// (`Zeroizing`) and are not returned.
pub fn prefetch_global_secrets(job: GlobalSecretPrefetch) {
    let GlobalSecretPrefetch {
        secrets,
        variables,
        wanted,
    } = job;
    drop(resolve_variables_for(&secrets, variables, wanted));
}
