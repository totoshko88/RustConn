//! Which secret backend profile a connection's password is read from or
//! written to, for the commands that touch a password, and the connections
//! whose password rustconn-cli leaves to RustConn.

use crate::error::CliError;

/// Whether rustconn-cli can open a backend profile of type `backend` on its
/// own. These need no session or unlock beyond what the profile's settings
/// already hold; Bitwarden, 1Password, Passbolt, Proton Pass and the portable
/// file need one, which only RustConn asks for.
pub(crate) const fn cli_opens_profile(backend: rustconn_core::config::SecretBackendType) -> bool {
    use rustconn_core::config::SecretBackendType;
    matches!(
        backend,
        SecretBackendType::KeePassXc
            | SecretBackendType::KdbxFile
            | SecretBackendType::LibSecret
            | SecretBackendType::MacOsKeychain
            | SecretBackendType::EncryptedFile
            | SecretBackendType::Pass
    )
}

/// `secrets` narrowed to the backend profile `profile` names, for the
/// password of `label` (a connection or group name).
///
/// `None` is the default backend. A profile this computer does not have
/// falls back to the default for a read, with a warning, and is refused for
/// a write: writing it to the default backend could put a work password in
/// a personal vault. A profile whose type rustconn-cli cannot open (see
/// [`cli_opens_profile`]) is refused.
///
/// # Errors
/// [`CliError::Secret`] naming the profile, or saying it is missing.
pub(crate) fn profile_secrets<'a>(
    secrets: &'a rustconn_core::config::SecretSettings,
    profile: Option<uuid::Uuid>,
    label: &str,
    write: bool,
) -> Result<std::borrow::Cow<'a, rustconn_core::config::SecretSettings>, CliError> {
    let Some(id) = profile else {
        return Ok(std::borrow::Cow::Borrowed(secrets));
    };
    let Some(found) = secrets.backend_profiles.iter().find(|p| p.id == id) else {
        if write {
            return Err(CliError::Secret(format!(
                "'{label}' uses a credential backend that is not set up on this computer, \
                 so nothing was changed; choose another backend for it in RustConn"
            )));
        }
        eprintln!(
            "Warning: '{label}' uses a credential backend that is not set up on this \
             computer; reading from the default backend"
        );
        return Ok(std::borrow::Cow::Borrowed(secrets));
    };
    if !cli_opens_profile(found.settings.preferred_backend) {
        return Err(CliError::Secret(format!(
            "'{label}' keeps its password in the credential backend '{}' ({}), which \
             rustconn-cli cannot open; manage it in RustConn instead",
            found.name,
            found.settings.preferred_backend.display_name()
        )));
    }
    Ok(std::borrow::Cow::Owned(found.settings.clone()))
}

/// Refuses the password of a connection that reads it from a vault entry the
/// user chose in RustConn (`Connection::vault_entry`).
///
/// rustconn-cli does not read those entries. Reading or writing RustConn's
/// own entry instead would answer "not found", or an old password, for a
/// connection that never uses it.
///
/// # Errors
/// [`CliError::Secret`] naming the entry.
pub(crate) fn refuse_vault_entry(
    connection: &rustconn_core::models::Connection,
) -> Result<(), CliError> {
    match connection.chosen_vault_entry() {
        None => Ok(()),
        Some(entry) => Err(CliError::Secret(format!(
            "'{}' reads its password from the vault entry '{}' chosen in RustConn, \
             which rustconn-cli does not read; manage it in RustConn instead",
            connection.name, entry.name
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::refuse_vault_entry;

    #[test]
    fn a_connection_reading_a_chosen_vault_entry_is_refused() {
        let mut connection =
            rustconn_core::models::Connection::new_ssh("db".into(), "db.example".into(), 22);
        assert!(refuse_vault_entry(&connection).is_ok());
        connection.vault_entry = Some(rustconn_core::models::VaultEntryRef {
            id: "4f1c2e0a".into(),
            name: "Database".into(),
        });
        let error = refuse_vault_entry(&connection)
            .expect_err("refused")
            .to_string();
        assert!(error.contains("'Database'"), "{error}");
    }
}
