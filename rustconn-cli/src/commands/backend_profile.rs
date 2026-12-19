//! Which secret backend profile a connection's password is read from or
//! written to, for the commands that touch a password.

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
