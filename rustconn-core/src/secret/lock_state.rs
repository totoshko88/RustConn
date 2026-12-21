//! Lock state of a secret backend, as one typed value.
//!
//! The sidebar key button, the startup banner and the unlock prompts all need
//! the same answer to "can this backend answer a lookup right now, and if not,
//! can the user fix that from RustConn?". It used to be re-derived in three
//! places from different inputs (a hard-coded `(true, true)` per backend, a
//! localised readiness label, a bare session check), and the sidebar said
//! "active" for a Bitwarden vault that was locked (issue #600).
//!
//! [`lock_state`] is a pure function of the saved settings and a snapshot of
//! runtime facts ([`LockInputs`]). Nothing here spawns a process or touches the
//! disk; [`LockInputs::probe`] gathers the cheap facts (in-process session
//! marks and one `stat`) for callers that have no better source.

use crate::config::{SecretBackendType, SecretSettings};
use crate::secret::CredentialStorage;

/// What a probe of the backend's client found.
///
/// A coarse, locale-free form of the GUI's readiness verdict, so this module
/// never has to compare a translated label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProbeVerdict {
    /// No probe has finished (or none was run).
    #[default]
    Unknown,
    /// The client answered and the backend is usable.
    Ready,
    /// The client is there but a step is missing (not signed in, not set up).
    NeedsAction,
    /// The client program is not installed or the service does not exist.
    Missing,
}

/// The state a backend is in, for display and for deciding what a click does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendLockState {
    /// The backend has a lock and it is open.
    Unlocked,
    /// The backend has no lock and works.
    Ready,
    /// The backend has a lock that is closed.
    Locked,
    /// An unlock is running.
    Unlocking,
    /// Selected but not configured (not signed in, no database file).
    NeedsSetup,
    /// Not installed or not reachable.
    Unavailable,
    /// A probe is still running.
    Checking,
    /// The integration is switched off.
    Disabled,
}

impl BackendLockState {
    /// Whether an unlock would change this state.
    #[must_use]
    pub const fn is_locked(self) -> bool {
        matches!(self, Self::Locked)
    }

    /// Ranking for "the worst of several": a higher number is more urgent.
    ///
    /// Used to colour one button for a default backend plus profiles.
    #[must_use]
    pub const fn severity(self) -> u8 {
        match self {
            Self::Unlocked | Self::Ready => 0,
            Self::Disabled => 1,
            Self::Checking | Self::Unlocking => 2,
            Self::Locked => 3,
            Self::NeedsSetup => 4,
            Self::Unavailable => 5,
        }
    }
}

/// Runtime facts [`lock_state`] needs besides the saved settings.
#[derive(Debug, Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts read from different places, not a state machine"
)]
pub struct LockInputs {
    /// The portable store's passphrase is held in memory.
    pub portable_unlocked: bool,
    /// A Bitwarden session key is held for this account.
    pub bitwarden_session: bool,
    /// The Bitwarden account has signed in at least once. `true` when unknown.
    pub bitwarden_signed_in: bool,
    /// The KeePass database file exists.
    pub kdbx_file_exists: bool,
    /// An unlock for this backend is running.
    pub unlocking: bool,
    /// The client probe, for backends whose state comes from one.
    pub probe: ProbeVerdict,
}

impl LockInputs {
    /// Gathers the facts that need no child process: the in-process Bitwarden
    /// session mark, the account's `data.json` (profiles only, the default
    /// account's data directory is `bw`'s own) and the database file.
    #[must_use]
    pub fn probe(settings: &SecretSettings, portable_unlocked: bool) -> Self {
        let dir = settings.bitwarden_data_dir.as_deref();
        Self {
            portable_unlocked,
            bitwarden_session: crate::secret::has_session_key_in(dir),
            bitwarden_signed_in: dir.is_none_or(|d| d.join("data.json").is_file()),
            kdbx_file_exists: settings.kdbx_path.as_ref().is_some_and(|p| p.exists()),
            unlocking: false,
            probe: ProbeVerdict::Unknown,
        }
    }
}

/// The lock state of the backend `settings` selects.
#[must_use]
pub fn lock_state(settings: &SecretSettings, inputs: &LockInputs) -> BackendLockState {
    use BackendLockState as S;

    let locked_or_unlocking = |locked: bool| match (locked, inputs.unlocking) {
        (false, _) => S::Unlocked,
        (true, true) => S::Unlocking,
        (true, false) => S::Locked,
    };

    match settings.preferred_backend {
        SecretBackendType::Bitwarden => {
            if inputs.bitwarden_session {
                S::Unlocked
            } else if inputs.probe == ProbeVerdict::Missing {
                S::Unavailable
            } else if !inputs.bitwarden_signed_in {
                S::NeedsSetup
            } else {
                locked_or_unlocking(true)
            }
        }
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile => {
            if !settings.kdbx_enabled {
                S::Disabled
            } else if settings.kdbx_path.is_none() || !inputs.kdbx_file_exists {
                S::NeedsSetup
            } else if inputs.probe == ProbeVerdict::Missing {
                S::Unavailable
            } else {
                // The condition that makes a connection ask for the password
                // (`KdbxLocked`): a password is needed and not held. A stored
                // password is read after startup, so until it arrives the
                // database is not reported as locked: nothing is asked of the
                // user, and a stored password that cannot be read still ends in
                // the unlock dialog when a connection needs it.
                locked_or_unlocking(
                    settings.kdbx_use_password
                        && settings.kdbx_password.is_none()
                        && settings.kdbx_storage() == CredentialStorage::None,
                )
            }
        }
        // Same reasoning as the KeePass database: a stored passphrase is read
        // after startup and is not a lock the user has to open.
        SecretBackendType::PortableEncryptedFile => locked_or_unlocking(
            !inputs.portable_unlocked && settings.portable_storage() == CredentialStorage::None,
        ),
        SecretBackendType::EncryptedFile => S::Ready,
        SecretBackendType::LibSecret
        | SecretBackendType::MacOsKeychain
        | SecretBackendType::OnePassword
        | SecretBackendType::Passbolt
        | SecretBackendType::Pass
        | SecretBackendType::ProtonPass => match inputs.probe {
            ProbeVerdict::Unknown => S::Checking,
            ProbeVerdict::Ready => S::Ready,
            ProbeVerdict::NeedsAction => S::NeedsSetup,
            ProbeVerdict::Missing => S::Unavailable,
        },
    }
}

/// Whether RustConn can unlock this backend itself, and the unlock is not
/// already automatic.
///
/// True for Bitwarden, KeePassXC/KDBX and the portable file when no password
/// is stored for them. A stored password (system keyring or encrypted file)
/// unlocks without asking, so no unlock choice or prompt is offered.
#[must_use]
pub fn can_unlock_here(settings: &SecretSettings) -> bool {
    let storage = match settings.preferred_backend {
        SecretBackendType::Bitwarden => settings.bitwarden_storage(),
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile => settings.kdbx_storage(),
        SecretBackendType::PortableEncryptedFile => settings.portable_storage(),
        _ => return false,
    };
    storage == CredentialStorage::None
}

#[cfg(test)]
mod tests {
    use super::BackendLockState as S;
    use super::*;
    use secrecy::SecretString;

    fn settings(backend: SecretBackendType) -> SecretSettings {
        SecretSettings {
            preferred_backend: backend,
            ..SecretSettings::default()
        }
    }

    fn inputs() -> LockInputs {
        LockInputs {
            bitwarden_signed_in: true,
            ..LockInputs::default()
        }
    }

    #[test]
    fn bitwarden_without_session_is_locked() {
        let s = settings(SecretBackendType::Bitwarden);
        assert_eq!(lock_state(&s, &inputs()), S::Locked);
    }

    #[test]
    fn bitwarden_with_session_is_unlocked() {
        let s = settings(SecretBackendType::Bitwarden);
        let i = LockInputs {
            bitwarden_session: true,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &i), S::Unlocked);
    }

    #[test]
    fn bitwarden_not_signed_in_needs_setup() {
        let s = settings(SecretBackendType::Bitwarden);
        let i = LockInputs {
            bitwarden_signed_in: false,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &i), S::NeedsSetup);
    }

    #[test]
    fn bitwarden_missing_client_is_unavailable() {
        let s = settings(SecretBackendType::Bitwarden);
        let i = LockInputs {
            probe: ProbeVerdict::Missing,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &i), S::Unavailable);
    }

    #[test]
    fn running_unlock_shows_unlocking() {
        let s = settings(SecretBackendType::Bitwarden);
        let i = LockInputs {
            unlocking: true,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &i), S::Unlocking);
    }

    #[test]
    fn kdbx_states() {
        let mut s = settings(SecretBackendType::KdbxFile);
        assert_eq!(lock_state(&s, &inputs()), S::Disabled);

        s.kdbx_enabled = true;
        assert_eq!(lock_state(&s, &inputs()), S::NeedsSetup);

        s.kdbx_path = Some("/nonexistent/db.kdbx".into());
        assert_eq!(lock_state(&s, &inputs()), S::NeedsSetup);

        let exists = LockInputs {
            kdbx_file_exists: true,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &exists), S::Locked);

        s.kdbx_password = Some(SecretString::from("pw".to_string()));
        assert_eq!(lock_state(&s, &exists), S::Unlocked);
    }

    #[test]
    fn kdbx_key_file_only_has_nothing_to_unlock() {
        let mut s = settings(SecretBackendType::KeePassXc);
        s.kdbx_enabled = true;
        s.kdbx_path = Some("/x.kdbx".into());
        s.kdbx_use_password = false;
        let i = LockInputs {
            kdbx_file_exists: true,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &i), S::Unlocked);
    }

    #[test]
    fn a_stored_password_is_not_a_lock_to_open() {
        let mut s = settings(SecretBackendType::KdbxFile);
        s.kdbx_enabled = true;
        s.kdbx_path = Some("/x.kdbx".into());
        s.set_kdbx_storage(CredentialStorage::SystemKeyring);
        let i = LockInputs {
            kdbx_file_exists: true,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &i), S::Unlocked);

        let mut p = settings(SecretBackendType::PortableEncryptedFile);
        p.set_portable_storage(CredentialStorage::SystemKeyring);
        assert_eq!(lock_state(&p, &inputs()), S::Unlocked);
    }

    #[test]
    fn portable_follows_the_held_passphrase() {
        let s = settings(SecretBackendType::PortableEncryptedFile);
        assert_eq!(lock_state(&s, &inputs()), S::Locked);
        let i = LockInputs {
            portable_unlocked: true,
            ..inputs()
        };
        assert_eq!(lock_state(&s, &i), S::Unlocked);
    }

    #[test]
    fn encrypted_file_is_always_ready() {
        let s = settings(SecretBackendType::EncryptedFile);
        assert_eq!(lock_state(&s, &inputs()), S::Ready);
    }

    #[test]
    fn probed_backends_follow_the_probe() {
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
        ] {
            let s = settings(backend);
            let with = |probe| LockInputs { probe, ..inputs() };
            assert_eq!(lock_state(&s, &with(ProbeVerdict::Unknown)), S::Checking);
            assert_eq!(lock_state(&s, &with(ProbeVerdict::Ready)), S::Ready);
            assert_eq!(
                lock_state(&s, &with(ProbeVerdict::NeedsAction)),
                S::NeedsSetup
            );
            assert_eq!(lock_state(&s, &with(ProbeVerdict::Missing)), S::Unavailable);
        }
    }

    #[test]
    fn unlock_is_offered_only_where_rustconn_unlocks_and_nothing_is_stored() {
        let mut s = settings(SecretBackendType::Bitwarden);
        assert!(can_unlock_here(&s));
        s.set_bitwarden_storage(CredentialStorage::SystemKeyring);
        assert!(!can_unlock_here(&s));

        assert!(can_unlock_here(&settings(SecretBackendType::KdbxFile)));
        assert!(can_unlock_here(&settings(
            SecretBackendType::PortableEncryptedFile
        )));
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::OnePassword,
            SecretBackendType::EncryptedFile,
            SecretBackendType::Pass,
        ] {
            assert!(!can_unlock_here(&settings(backend)));
        }
    }

    #[test]
    fn severity_orders_the_worst_state_last() {
        assert!(S::Unavailable.severity() > S::NeedsSetup.severity());
        assert!(S::NeedsSetup.severity() > S::Locked.severity());
        assert!(S::Locked.severity() > S::Unlocked.severity());
    }
}
