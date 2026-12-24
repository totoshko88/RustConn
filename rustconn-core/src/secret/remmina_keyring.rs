//! Read-only lookup of Remmina's saved passwords through the Secret Service.
//!
//! Remmina stores a connection password with libsecret under the
//! `org.remmina.Password` schema. The item carries two attributes the lookup
//! matches on: `filename` (the path of the `.remmina` file, or only its name in
//! old Remmina versions) and `key` (the field, always `password` here).
//!
//! The lookup goes through the in-process [`oo7`] client, the same one the rest
//! of the crate uses, so it needs neither the `secret-tool` binary nor a shell.
//! That matters in a sandbox: Flatpak and Snap grant the Secret Service bus
//! name (`org.freedesktop.secrets`) but do not ship `secret-tool`.
//!
//! The importer is synchronous and runs off the GTK thread, so [`lookup`] hides
//! the async client behind a short-lived thread with its own runtime. Nothing
//! is written to the keyring.

use std::collections::HashMap;

use secrecy::SecretString;
use zeroize::Zeroizing;

/// Result of looking a Remmina password up in the Secret Service.
#[derive(Debug)]
pub enum RemminaLookup {
    /// A non-empty password was found.
    Found(SecretString),
    /// The Secret Service answered and holds no password for the file.
    NotFound,
    /// No Secret Service could be reached at all (no D-Bus name, a sandbox
    /// without the permission, or this build has no keyring support). The
    /// caller may try `secret-tool` and should tell the user if that fails too.
    Unavailable,
    /// The Secret Service was reached but the read failed or timed out (for
    /// example an unlock prompt left open). Trying again elsewhere would only
    /// prompt twice.
    Failed,
}

/// The attributes Remmina's `org.remmina.Password` items are matched by.
///
/// `schema` is deliberately not part of it: libsecret adds `xdg:schema` on its
/// own and a lookup by `filename` and `key` finds the item without it.
#[must_use]
pub fn remmina_attributes(filename: &str) -> HashMap<String, String> {
    HashMap::from([
        ("filename".to_string(), filename.to_string()),
        ("key".to_string(), "password".to_string()),
    ])
}

/// The names Remmina may have stored the password of `file_path` under.
///
/// Most specific first: the full path (current Remmina), then the bare file
/// name (older versions). The second is omitted when it equals the first.
#[must_use]
pub fn candidate_filenames(file_path: &str) -> Vec<String> {
    let basename = std::path::Path::new(file_path)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(file_path);
    let mut names = vec![file_path.to_string()];
    if basename != file_path {
        names.push(basename.to_string());
    }
    names
}

/// Turns the bytes of a Secret Service item into a password.
///
/// Remmina stores the password as it is, so unlike `secret-tool` output there
/// is no trailing newline to drop: every byte, edge spaces included, belongs to
/// it. An empty value is no password. Every intermediate buffer is wiped on
/// drop.
#[must_use]
pub fn password_from_secret_bytes(bytes: &[u8]) -> Option<SecretString> {
    let text = Zeroizing::new(String::from_utf8_lossy(bytes).into_owned());
    (!text.is_empty()).then(|| SecretString::from(text.as_str()))
}

/// Looks up the password of the Remmina file `file_path`.
///
/// Tries the candidate names of [`candidate_filenames`] in one Secret Service
/// session. Blocks the calling thread, so call it from a worker thread only.
///
/// The whole lookup is bounded by `timeout`: a locked keyring raises an unlock
/// prompt that the user has to answer.
#[cfg(all(feature = "system-keyring", not(target_os = "macos")))]
#[must_use]
pub fn lookup(file_path: &str, timeout: std::time::Duration) -> RemminaLookup {
    let names = candidate_filenames(file_path);
    // A dedicated thread: `block_on` panics when called from inside a running
    // runtime, and the caller may be on one. The runtime dies with the thread.
    let worker = std::thread::Builder::new()
        .name("remmina-keyring".to_string())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return RemminaLookup::Unavailable;
            };
            runtime.block_on(async {
                tokio::time::timeout(timeout, lookup_async(&names))
                    .await
                    .unwrap_or_else(|_| {
                        tracing::warn!("Remmina keyring lookup timed out");
                        RemminaLookup::Failed
                    })
            })
        });
    match worker.map(std::thread::JoinHandle::join) {
        Ok(Ok(outcome)) => outcome,
        _ => RemminaLookup::Unavailable,
    }
}

/// Without keyring support (macOS, or the `system-keyring` feature is off) the
/// Secret Service cannot be reached from here.
#[cfg(not(all(feature = "system-keyring", not(target_os = "macos"))))]
#[must_use]
pub fn lookup(_file_path: &str, _timeout: std::time::Duration) -> RemminaLookup {
    RemminaLookup::Unavailable
}

#[cfg(all(feature = "system-keyring", not(target_os = "macos")))]
async fn lookup_async(names: &[String]) -> RemminaLookup {
    use super::keyring::{map_oo7_retrieve_error, map_oo7_service_error, with_dbus_timeout};

    let service =
        match with_dbus_timeout("connect to the Secret Service", oo7::dbus::Service::new()).await {
            Ok(Ok(service)) => service,
            Ok(Err(e)) => return unavailable(&map_oo7_service_error(e)),
            Err(_) => return RemminaLookup::Failed,
        };
    let collection = match with_dbus_timeout(
        "open the default collection",
        service.default_collection(),
    )
    .await
    {
        Ok(Ok(collection)) => collection,
        Ok(Err(e)) => return unavailable(&map_oo7_service_error(e)),
        Err(_) => return RemminaLookup::Failed,
    };

    for name in names {
        let attrs = remmina_attributes(name);
        let items = match with_dbus_timeout("search the keyring", collection.search_items(&attrs))
            .await
        {
            Ok(Ok(items)) => items,
            Ok(Err(e)) => {
                tracing::debug!(error = %map_oo7_retrieve_error(e), "Remmina keyring search failed");
                return RemminaLookup::Failed;
            }
            Err(_) => return RemminaLookup::Failed,
        };
        let Some(item) = items.into_iter().next() else {
            continue;
        };
        // The call that can wait on an unlock prompt; the caller's outer
        // timeout bounds it, so no shorter D-Bus budget is applied here.
        let secret = match item.secret().await {
            Ok(secret) => secret,
            Err(e) => {
                tracing::debug!(error = %map_oo7_retrieve_error(e), "Remmina keyring read failed");
                return RemminaLookup::Failed;
            }
        };
        if let Some(password) = password_from_secret_bytes(secret.as_bytes()) {
            return RemminaLookup::Found(password);
        }
    }
    RemminaLookup::NotFound
}

/// Connect-stage errors that mean "nobody is listening" fall back to
/// `secret-tool`; the rest are a failed read.
#[cfg(all(feature = "system-keyring", not(target_os = "macos")))]
fn unavailable(error: &crate::error::SecretError) -> RemminaLookup {
    tracing::debug!(%error, "Secret Service not reachable for Remmina import");
    if matches!(error, crate::error::SecretError::BackendUnavailable(_)) {
        RemminaLookup::Unavailable
    } else {
        RemminaLookup::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;

    #[test]
    fn attributes_match_remmina_schema() {
        let attrs = remmina_attributes("/home/u/.local/share/remmina/a.remmina");
        assert_eq!(attrs.len(), 2);
        assert_eq!(attrs["filename"], "/home/u/.local/share/remmina/a.remmina");
        assert_eq!(attrs["key"], "password");
    }

    #[test]
    fn candidates_are_full_path_then_basename() {
        assert_eq!(
            candidate_filenames("/d/remmina/x_y.remmina"),
            vec!["/d/remmina/x_y.remmina", "x_y.remmina"]
        );
        // A bare name has nothing to fall back to.
        assert_eq!(candidate_filenames("x.remmina"), vec!["x.remmina"]);
    }

    #[test]
    fn secret_bytes_keep_every_byte_of_the_password() {
        let pw = |b: &[u8]| password_from_secret_bytes(b).map(|p| p.expose_secret().to_owned());
        assert_eq!(pw(b"  pa ss \n").as_deref(), Some("  pa ss \n"));
        assert_eq!(pw("пароль".as_bytes()).as_deref(), Some("пароль"));
        assert_eq!(pw(b""), None);
    }
}
