//! The list of credential backends behind the lock indicator.
//!
//! Only used when backend profiles exist: a single-backend setup never sees it
//! and the indicator button keeps acting directly. The popover is built when
//! the button is clicked, so it never exists before the button is mapped, and it
//! is unparented again once closed.

use std::collections::HashSet;

use gtk4::prelude::*;
use rustconn_core::config::{SecretBackendType, SecretSettings};
use rustconn_core::secret::lock_state::BackendLockState;
use uuid::Uuid;

use crate::i18n::{i18n, i18n_f};
use crate::secret_lock::{presentation, state_of};
use crate::state::{AppState, SharedAppState};

/// One backend in the list.
pub(crate) struct BackendRow {
    /// The profile, `None` for the default backend.
    pub profile: Option<Uuid>,
    pub name: String,
    /// `None` for a backend with no lock to report (see [`lockable`]).
    pub state: Option<BackendLockState>,
}

/// Whether RustConn can tell if this backend is locked without probing it.
///
/// A profile of another type is listed by name only: probing every profile's
/// client on each click is what the design rules out.
const fn lockable(backend: SecretBackendType) -> bool {
    matches!(
        backend,
        SecretBackendType::Bitwarden
            | SecretBackendType::KeePassXc
            | SecretBackendType::KdbxFile
            | SecretBackendType::PortableEncryptedFile
    )
}

/// Whether any backend profile is configured. The popover and the
/// "worst state" colouring exist only then.
pub(crate) fn has_profiles(secrets: &SecretSettings) -> bool {
    !secrets.backend_profiles.is_empty()
}

/// The default backend, then every profile a connection or group uses.
///
/// A profile nothing refers to is left out, so it cannot colour the button; a
/// reference to a profile that is not configured here is left out too, because
/// such a connection uses the default backend.
pub(crate) fn rows_in_use(state: &AppState) -> Vec<BackendRow> {
    let secrets = &state.settings().secrets;
    let mut rows = vec![BackendRow {
        profile: None,
        name: crate::dialogs::backend_profiles::default_backend_label(secrets),
        state: Some(state_of(secrets, state.portable_store_unlocked(), true)),
    }];

    let groups = state.list_groups_owned();
    let mut used: HashSet<Uuid> = HashSet::new();
    for connection in state.list_connections() {
        used.extend(rustconn_core::secret::resolve_secret_backend(
            connection, &groups,
        ));
    }
    for group in &groups {
        used.extend(rustconn_core::secret::resolve_group_secret_backend(
            Some(group.id),
            &groups,
        ));
    }

    for profile in &secrets.backend_profiles {
        if !used.contains(&profile.id) {
            continue;
        }
        let s = &profile.settings;
        rows.push(BackendRow {
            profile: Some(profile.id),
            name: profile.name.clone(),
            state: lockable(s.preferred_backend)
                .then(|| state_of(s, s.portable_passphrase.is_some(), false)),
        });
    }
    rows
}

/// The most urgent state among the backends in use and the name of its backend.
pub(crate) fn worst(rows: &[BackendRow]) -> Option<(BackendLockState, &str)> {
    rows.iter()
        .filter_map(|r| r.state.map(|s| (s, r.name.as_str())))
        .max_by_key(|(s, _)| s.severity())
}

fn state_text(state: BackendLockState) -> String {
    use BackendLockState as S;
    match state {
        S::Unlocked => i18n("Unlocked"),
        S::Ready => i18n("Ready"),
        S::Locked => i18n("Locked"),
        S::Unlocking => i18n("Unlocking…"),
        S::NeedsSetup => i18n("Needs setup"),
        S::Unavailable => i18n("Unavailable"),
        S::Checking => i18n("Checking…"),
        S::Disabled => i18n("Turned off"),
    }
}

/// Opens the backend's own password manager application, and says so on
/// `window` when there is none to open or it does not start.
pub(crate) fn open_password_manager(
    window: &gtk4::Window,
    backend: SecretBackendType,
    passbolt_url: Option<&str>,
) {
    if let Err(e) = rustconn_core::secret::open_password_manager(&backend, passbolt_url) {
        tracing::error!(%e, "Failed to open password manager");
        crate::toast::show_toast_on_window(
            window,
            &i18n("Could not open the password manager. Check that its application is installed."),
            crate::toast::ToastType::Warning,
        );
    }
}

/// Opens the list under `button`.
///
/// Must run from the button's own click, which is what guarantees the button is
/// mapped: a popover parented to an unrealised widget is the startup crash this
/// application has had before.
pub(crate) fn show(button: &gtk4::Button, window: &gtk4::Window, state: &SharedAppState) {
    if !button.is_mapped() {
        return;
    }
    let Ok(state_ref) = state.try_borrow() else {
        return;
    };
    let rows = rows_in_use(&state_ref);
    let backend = state_ref.settings().secrets.preferred_backend;
    let passbolt_url = state_ref.settings().secrets.passbolt_server_url.clone();
    drop(state_ref);

    let popover = gtk4::Popover::new();
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    let title = gtk4::Label::builder()
        .label(i18n("Credential Backends"))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    content.append(&title);

    for row in &rows {
        let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        if let Some(lock) = row.state {
            let (icon, class) = presentation(lock);
            let image = gtk4::Image::from_icon_name(icon);
            if let Some(class) = class {
                image.add_css_class(class);
            }
            line.append(&image);
        }
        let name = gtk4::Label::builder()
            .label(&row.name)
            .xalign(0.0)
            .hexpand(true)
            .build();
        line.append(&name);
        if let Some(lock) = row.state {
            line.append(
                &gtk4::Label::builder()
                    .label(state_text(lock))
                    .css_classes(["dim-label"])
                    .build(),
            );
            // Profiles of the other two lockable types keep their session
            // secret in the default backend's settings, so only the default
            // backend and Bitwarden profiles are unlocked from here.
            if lock.is_locked() {
                let unlock = gtk4::Button::builder()
                    .label(i18n("Unlock"))
                    .valign(gtk4::Align::Center)
                    .build();
                unlock.update_property(&[gtk4::accessible::Property::Label(&i18n_f(
                    "Unlock {}",
                    &[&row.name],
                ))]);
                let profile = row.profile;
                let popover_ref = popover.clone();
                let window = window.clone();
                let state = state.clone();
                unlock.connect_clicked(move |_| {
                    popover_ref.popdown();
                    crate::secret_lock::present_unlock(&window, &state, profile);
                });
                line.append(&unlock);
            }
        }
        content.append(&line);
    }

    content.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    let manager = gtk4::Button::builder()
        .label(i18n("Open Password Manager"))
        .css_classes(["flat"])
        .build();
    if let Some(label) = manager.child().and_downcast::<gtk4::Label>() {
        label.set_xalign(0.0);
    }
    {
        let popover_ref = popover.clone();
        let window = window.clone();
        manager.connect_clicked(move |_| {
            popover_ref.popdown();
            open_password_manager(&window, backend, passbolt_url.as_deref());
        });
    }
    content.append(&manager);

    let settings = gtk4::Button::builder()
        .label(i18n("Backend Settings…"))
        .css_classes(["flat"])
        .build();
    if let Some(label) = settings.child().and_downcast::<gtk4::Label>() {
        label.set_xalign(0.0);
    }
    {
        let popover_ref = popover.clone();
        let window = window.clone();
        settings.connect_clicked(move |_| {
            popover_ref.popdown();
            let _ = WidgetExt::activate_action(&window, "win.settings-secrets", None);
        });
    }
    content.append(&settings);

    popover.set_child(Some(&content));
    popover.set_parent(button);
    // Unparented from idle, never inside `closed`: GTK is still tearing the
    // popover down there (see the context menu in `sidebar_ui`).
    popover.connect_closed(|p| {
        let p = p.clone();
        gtk4::glib::idle_add_local_once(move || {
            if p.parent().is_some() {
                p.unparent();
            }
        });
    });
    popover.popup();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &'static str, state: Option<BackendLockState>) -> BackendRow {
        BackendRow {
            profile: None,
            name: name.to_string(),
            state,
        }
    }

    #[test]
    fn the_worst_state_names_its_backend() {
        let rows = [
            row("Home", Some(BackendLockState::Unlocked)),
            row("Work", Some(BackendLockState::Locked)),
            row("Team", None),
        ];
        assert_eq!(worst(&rows), Some((BackendLockState::Locked, "Work")));
    }

    #[test]
    fn a_list_without_lock_states_has_no_worst() {
        assert_eq!(worst(&[row("Team", None)]), None);
    }

    #[test]
    fn only_backends_with_a_lock_are_reported() {
        assert!(lockable(SecretBackendType::Bitwarden));
        assert!(lockable(SecretBackendType::PortableEncryptedFile));
        assert!(!lockable(SecretBackendType::OnePassword));
        assert!(!lockable(SecretBackendType::LibSecret));
    }
}
