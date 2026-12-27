//! The one place a [`SecretBackendType`] becomes a backend.
//!
//! The manager, the GUI vault operations and the CLI used to each carry their
//! own `match` over the backend type. They drifted: one build dropped the
//! read-only toggles, so writes routed through it ignored read-only mode. Every
//! caller now builds through [`build_backend`]; the GUI and CLI add only their
//! own wrapper (the GUI's timed Bitwarden unlock, the CLI's interactive
//! portable passphrase prompt) on top.

use std::sync::Arc;

use crate::config::{SecretBackendType, SecretSettings};

use super::SecretBackend;

/// The system keyring backend: libsecret, or the Keychain on macOS.
///
/// `None` when `system-keyring` is compiled out.
#[must_use]
pub fn keyring_backend() -> Option<Arc<dyn SecretBackend>> {
    #[cfg(all(feature = "system-keyring", target_os = "macos"))]
    {
        Some(Arc::new(super::MacOsKeychainBackend::new()))
    }
    #[cfg(all(feature = "system-keyring", not(target_os = "macos")))]
    {
        Some(Arc::new(super::LibSecretBackend::default_app()))
    }
    #[cfg(not(feature = "system-keyring"))]
    {
        tracing::warn!(
            "System keyring backend requested but rustconn-core/system-keyring is disabled; \
             credentials requiring keyring will not resolve"
        );
        None
    }
}

/// Builds the portable encrypted-file backend, seeded with the passphrase
/// carried in `settings` when it is already known.
#[must_use]
pub fn portable_backend_from_settings(
    settings: &SecretSettings,
) -> super::PortableEncryptedFileBackend {
    let path = super::resolve_portable_store_path(settings.portable_file_path.as_deref());
    let backend = super::PortableEncryptedFileBackend::with_path(path);
    if let Some(ref passphrase) = settings.portable_passphrase {
        backend.set_passphrase(passphrase.clone());
    }
    backend
}

/// Builds the backend for `backend_type` from `settings`.
///
/// Every read-only / root-search toggle is applied here. KeePass types
/// (`KeePassXc`, `KdbxFile`) are addressed by entry path through direct KDBX
/// access, so they yield the system keyring, the operational backend for
/// non-KeePass lookups. Bitwarden is built without unlocking; a caller that
/// needs a ready vault wraps it with [`super::auto_unlock`].
///
/// `None` only when the keyring is needed but compiled out.
#[must_use]
pub fn build_backend(
    settings: &SecretSettings,
    backend_type: SecretBackendType,
) -> Option<Arc<dyn SecretBackend>> {
    Some(match backend_type {
        SecretBackendType::Bitwarden => {
            Arc::new(super::BitwardenBackend::new().with_settings_toggles(settings))
        }
        SecretBackendType::OnePassword => {
            Arc::new(super::OnePasswordBackend::from_secret_settings(settings))
        }
        SecretBackendType::Passbolt => {
            Arc::new(super::PassboltBackend::from_secret_settings(settings))
        }
        SecretBackendType::Pass => Arc::new(super::PassBackend::from_secret_settings(settings)),
        SecretBackendType::ProtonPass => {
            Arc::new(super::ProtonPassBackend::from_secret_settings(settings))
        }
        SecretBackendType::LibSecret
        | SecretBackendType::MacOsKeychain
        | SecretBackendType::KeePassXc
        | SecretBackendType::KdbxFile => return keyring_backend(),
        SecretBackendType::EncryptedFile => Arc::new(super::EncryptedFileBackend::new()),
        SecretBackendType::PortableEncryptedFile => {
            Arc::new(portable_backend_from_settings(settings))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every backend type builds through the one factory, and the app-managed
    /// ones never need the keyring.
    #[test]
    fn app_managed_backends_build_without_keyring() {
        let settings = SecretSettings::default();
        for ty in [
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
            SecretBackendType::EncryptedFile,
            SecretBackendType::PortableEncryptedFile,
        ] {
            assert!(build_backend(&settings, ty).is_some(), "{ty:?}");
        }
    }

    /// The drift this factory exists to prevent: every vault backend it builds
    /// carries its own read-only toggle, so no write path can ignore it.
    #[test]
    fn every_vault_backend_honours_its_read_only_toggle() {
        let all_off = SecretSettings::default();
        let all_on = SecretSettings {
            bitwarden_read_only: true,
            onepassword_read_only: true,
            passbolt_read_only: true,
            pass_read_only: true,
            proton_pass_read_only: true,
            ..SecretSettings::default()
        };
        for ty in [
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
        ] {
            assert!(
                build_backend(&all_on, ty).unwrap().is_read_only(),
                "{ty:?} ignored read-only"
            );
            assert!(
                !build_backend(&all_off, ty).unwrap().is_read_only(),
                "{ty:?} read-only by default"
            );
        }
    }
}
