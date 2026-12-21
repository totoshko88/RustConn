//! GUI-side inputs for the secret backend lock state.
//!
//! [`rustconn_core::secret::lock_state`] is pure; this module holds the two
//! facts only the application knows: the verdict of the last client probe and
//! whether an unlock is running. Both are process-wide because the sidebar
//! button, the startup banner and the unlock dialogs all read them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use rustconn_core::config::{SecretBackendType, SecretSettings};
use rustconn_core::secret::lock_state::{BackendLockState, LockInputs, ProbeVerdict, lock_state};

use crate::dialogs::settings::secrets_tab::detection::{BackendReadiness, BwVaultStatus};

/// The last probe result and the backend it was about.
#[derive(Clone, Copy)]
struct LastProbe {
    backend: SecretBackendType,
    verdict: ProbeVerdict,
    /// `false` only when `bw status` said no account is signed in.
    bitwarden_signed_in: bool,
}

static LAST_PROBE: Mutex<Option<LastProbe>> = Mutex::new(None);
static UNLOCKING: AtomicBool = AtomicBool::new(false);

/// Records what the probe for `backend` found.
pub(crate) fn record_probe(
    backend: SecretBackendType,
    readiness: &BackendReadiness,
    bitwarden: Option<&BwVaultStatus>,
) {
    let verdict = match readiness {
        BackendReadiness::Ready(_) => ProbeVerdict::Ready,
        BackendReadiness::NeedsAction(_) => ProbeVerdict::NeedsAction,
        BackendReadiness::NotInstalled => ProbeVerdict::Missing,
        BackendReadiness::Unknown => ProbeVerdict::Unknown,
    };
    let bitwarden_signed_in = !matches!(bitwarden, Some(BwVaultStatus::Unauthenticated));
    if let Ok(mut last) = LAST_PROBE.lock() {
        *last = Some(LastProbe {
            backend,
            verdict,
            bitwarden_signed_in,
        });
    }
}

/// Marks an unlock of the default backend as running or finished.
pub(crate) fn set_unlocking(running: bool) {
    UNLOCKING.store(running, Ordering::Relaxed);
}

/// The lock state of the backend `settings` selects.
///
/// `is_default` is true for the global backend, the only one the probe and the
/// "unlocking" mark describe.
pub(crate) fn state_of(
    settings: &SecretSettings,
    portable_unlocked: bool,
    is_default: bool,
) -> BackendLockState {
    let mut inputs = LockInputs::probe(settings, portable_unlocked);
    if is_default {
        inputs.unlocking = UNLOCKING.load(Ordering::Relaxed);
        if let Ok(last) = LAST_PROBE.lock()
            && let Some(last) = *last
            && last.backend == settings.preferred_backend
        {
            inputs.probe = last.verdict;
            // The account of the default backend has no data directory of its
            // own to look at; the probe is the only source.
            if settings.bitwarden_data_dir.is_none() {
                inputs.bitwarden_signed_in = last.bitwarden_signed_in;
            }
        }
    }
    lock_state(settings, &inputs)
}

/// The icon and the libadwaita style class a state is drawn with.
///
/// Each state has an icon of its own, so the state reads without colour
/// (HIG: not by colour alone); the class only reinforces the shape.
pub(crate) const fn presentation(state: BackendLockState) -> (&'static str, Option<&'static str>) {
    use BackendLockState as S;
    match state {
        S::Unlocked => ("changes-allow-symbolic", Some("success")),
        S::Ready => ("dialog-password-symbolic", None),
        S::Locked => ("changes-prevent-symbolic", Some("warning")),
        S::Unlocking => ("content-loading-symbolic", Some("dim-label")),
        S::NeedsSetup => ("dialog-warning-symbolic", Some("warning")),
        S::Unavailable => ("dialog-error-symbolic", Some("error")),
        S::Checking => ("view-refresh-symbolic", Some("dim-label")),
        S::Disabled => ("action-unavailable-symbolic", Some("dim-label")),
    }
}

/// Opens the unlock dialog for the backend of `profile` (`None` is the default
/// backend) on behalf of the lock indicator, and refreshes the indicator after.
///
/// The dialog differs by backend: Bitwarden asks for the master password, the
/// KeePass database for its password, the portable file for its passphrase.
/// Session secrets belong only to the selected backend.
pub(crate) fn present_unlock(
    parent: &impl gtk4::prelude::IsA<gtk4::Widget>,
    state: &crate::state::SharedAppState,
    profile: Option<uuid::Uuid>,
) {
    let (secrets, name) = {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        let all = &state_ref.settings().secrets;
        if !all.has_profile(profile) {
            return;
        }
        let secrets = all.for_profile(profile).clone();
        let name = if profile.is_some() {
            all.backend_profiles
                .iter()
                .find(|p| Some(p.id) == profile)
                .map_or_else(
                    || crate::vault_ops::backend_display_name(secrets.preferred_backend),
                    |p| p.name.clone(),
                )
        } else {
            crate::vault_ops::backend_display_name(secrets.preferred_backend)
        };
        (secrets, name)
    };

    match secrets.preferred_backend {
        SecretBackendType::Bitwarden => {
            forget_dismissal(secrets.bitwarden_data_dir.as_deref());
            crate::dialogs::show_bitwarden_unlock_dialog(
                parent,
                &name,
                secrets.bitwarden_data_dir.clone(),
                &crate::dialogs::BitwardenUnlockContext::Indicator,
                |_| {},
            );
        }
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile => {
            let Some(path) = secrets.kdbx_path.clone() else {
                return;
            };
            let state = state.clone();
            crate::dialogs::show_kdbx_unlock_dialog(
                parent,
                &path,
                secrets.kdbx_key_file.as_deref(),
                secrets.kdbx_yubikey_slot.as_deref(),
                false,
                move |response| {
                    if let crate::dialogs::KdbxUnlockResponse::Unlocked { password } = response {
                        if let Ok(mut state_ref) = state.try_borrow_mut() {
                            state_ref.unlock_kdbx_profile(profile, password);
                        }
                        crate::app::recheck_secret_backend_on_active_window();
                    }
                },
            );
        }
        SecretBackendType::PortableEncryptedFile => {
            let path = rustconn_core::secret::resolve_portable_store_path(
                secrets.portable_file_path.as_deref(),
            );
            let state = state.clone();
            crate::dialogs::show_portable_unlock_dialog(parent, &path, false, move |response| {
                if let crate::dialogs::PortableUnlockResponse::Unlocked { passphrase } = response
                    && let Ok(mut state_ref) = state.try_borrow_mut()
                {
                    state_ref.unlock_portable_profile(profile, passphrase);
                    drop(state_ref);
                    crate::app::recheck_secret_backend_on_active_window();
                }
            });
        }
        _ => {}
    }
}

/// Accounts whose unlock prompt the user dismissed this session.
///
/// Keyed by the account's `bw` data directory (`None` is the default account).
/// Memory only: a new launch asks again.
static DISMISSED: Mutex<Vec<Option<std::path::PathBuf>>> = Mutex::new(Vec::new());

/// Remembers that the user declined to unlock the account in `dir`, so the next
/// connection goes straight to asking for its own password.
pub(crate) fn remember_dismissal(dir: Option<&std::path::Path>) {
    if let Ok(mut set) = DISMISSED.lock()
        && !set.iter().any(|d| d.as_deref() == dir)
    {
        set.push(dir.map(std::path::Path::to_path_buf));
    }
}

/// Whether the user declined to unlock the account in `dir` this session.
pub(crate) fn is_dismissed(dir: Option<&std::path::Path>) -> bool {
    DISMISSED
        .lock()
        .is_ok_and(|set| set.iter().any(|d| d.as_deref() == dir))
}

/// Forgets the dismissal for one account (it was unlocked).
pub(crate) fn forget_dismissal(dir: Option<&std::path::Path>) {
    if let Ok(mut set) = DISMISSED.lock() {
        set.retain(|d| d.as_deref() != dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_lock_state_has_an_icon_of_its_own() {
        use BackendLockState as S;
        let all = [
            S::Unlocked,
            S::Ready,
            S::Locked,
            S::Unlocking,
            S::NeedsSetup,
            S::Unavailable,
            S::Checking,
            S::Disabled,
        ];
        let icons: std::collections::HashSet<_> = all.iter().map(|s| presentation(*s).0).collect();
        assert_eq!(icons.len(), all.len());
    }

    #[test]
    fn dismissal_is_per_account_and_resettable() {
        // Other tests use the global set, so only this test's own accounts are
        // looked at here.
        let home = std::path::Path::new("/tmp/bw-test-home");
        let work = std::path::Path::new("/tmp/bw-test-work");
        assert!(!is_dismissed(Some(home)));
        remember_dismissal(Some(home));
        remember_dismissal(Some(home));
        assert!(is_dismissed(Some(home)));
        assert!(!is_dismissed(Some(work)));
        remember_dismissal(Some(work));
        forget_dismissal(Some(home));
        assert!(!is_dismissed(Some(home)));
        assert!(is_dismissed(Some(work)));
        forget_dismissal(Some(work));
        assert!(!is_dismissed(Some(work)));
    }
}
