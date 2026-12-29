//! Copying a connection password between backend profiles.

use super::*;

/// `settings` narrowed to one backend profile: `.secrets` becomes the
/// profile's own settings. The default backend (`None`), or a profile not
/// configured on this computer, borrows `settings` as it is: such a
/// connection or group always works on the global backend, for a read, a
/// write and a delete alike, so what it saved is what it loads.
///
/// Every function here that reads or writes one connection's or group's
/// credential starts with this, so the rest of its body, which reads the
/// backend and its options from `settings.secrets`, goes to the right
/// backend unchanged. Calling it on already narrowed settings is a no-op: a
/// profile's settings list no profiles of their own.
#[must_use]
pub fn settings_for_profile(
    settings: &rustconn_core::config::AppSettings,
    profile: Option<uuid::Uuid>,
) -> std::borrow::Cow<'_, rustconn_core::config::AppSettings> {
    let Some(found) = profile.and_then(|id| {
        settings
            .secrets
            .backend_profiles
            .iter()
            .find(|p| p.id == id)
    }) else {
        if let Some(id) = profile {
            // A profile removed, or chosen on another computer: the global
            // backend stands in for it everywhere.
            tracing::warn!(profile = %id, "Backend profile not configured here; using the default backend");
        }
        return std::borrow::Cow::Borrowed(settings);
    };
    let mut narrowed = settings.clone();
    narrowed.secrets = found.settings.clone();
    std::borrow::Cow::Owned(narrowed)
}

pub(super) fn same_file(a: &std::path::Path, b: &std::path::Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    if a == b {
        return Some(true);
    }
    let (a, b) = (a.metadata().ok()?, b.metadata().ok()?);
    Some(a.dev() == b.dev() && a.ino() == b.ino())
}
/// Whether two store addresses with the same lookup key identify one record.
/// `None` means the backend does not expose enough identity to decide safely.
pub(super) fn same_profile_store(
    from: &rustconn_core::config::SecretSettings,
    to: &rustconn_core::config::SecretSettings,
) -> Option<bool> {
    use rustconn_core::config::SecretBackendType as B;
    match (select_backend_for_load(from), select_backend_for_load(to)) {
        (B::KdbxFile | B::KeePassXc, B::KdbxFile | B::KeePassXc) => {
            same_file(from.kdbx_path.as_deref()?, to.kdbx_path.as_deref()?)
        }
        (B::PortableEncryptedFile, B::PortableEncryptedFile) => same_file(
            &rustconn_core::secret::resolve_portable_store_path(from.portable_file_path.as_deref()),
            &rustconn_core::secret::resolve_portable_store_path(to.portable_file_path.as_deref()),
        ),
        (B::LibSecret | B::MacOsKeychain, B::LibSecret | B::MacOsKeychain)
        | (B::EncryptedFile, B::EncryptedFile) => Some(true),
        (a, b) if a != b => Some(false),
        _ if from.keyring_scope == to.keyring_scope => Some(true),
        _ => None,
    }
}

/// Never remove an unconfirmed or shared source, even after a successful write.
pub(super) fn finish_profile_copy(
    complete: bool,
    exclusive: bool,
    remove: impl FnOnce() -> Result<(), String>,
    warning: String,
) -> Option<String> {
    (!(complete && exclusive && remove().is_ok())).then_some(warning)
}
pub(super) fn profile_label(
    settings: &rustconn_core::config::SecretSettings,
    id: Option<uuid::Uuid>,
) -> String {
    settings
        .backend_profiles
        .iter()
        .find(|p| Some(p.id) == id)
        .map_or_else(
            || crate::dialogs::backend_profiles::default_backend_label(settings),
            |p| p.name.clone(),
        )
}

/// A successful write whose old key still exists. Cleanup runs only after the
/// new binding is committed, against the then-current owners.
pub struct PasswordCopy {
    pub(super) from: TransferPort,
    pub(super) key: String,
    pub(super) source: rustconn_core::config::SecretSettings,
    pub(super) complete: bool,
    pub(super) warning: String,
}
impl PasswordCopy {
    pub(super) fn is_exclusive(
        &self,
        settings: &rustconn_core::config::AppSettings,
        live: &[GroupMoveAddress],
    ) -> bool {
        key_is_exclusive(settings, &self.source, &self.key, live)
    }
    pub fn exclusive_after_edit(&self, state: &crate::state::AppState) -> bool {
        let groups = state.list_groups_owned();
        let live = password_addresses(
            state.settings(),
            &groups,
            state.list_connections().into_iter(),
        );
        self.is_exclusive(state.settings(), &live)
    }
    pub fn retained_message(&self) -> &str {
        &self.warning
    }
    pub fn finish(self, exclusive: bool) -> Option<String> {
        let warning = self.warning.clone();
        crate::async_utils::with_runtime(|rt| self.finish_with_runtime(exclusive, rt))
            .unwrap_or(Some(warning))
    }
    pub(super) fn finish_with_runtime(
        self,
        exclusive: bool,
        rt: &tokio::runtime::Runtime,
    ) -> Option<String> {
        finish_profile_copy(
            self.complete,
            exclusive,
            || self.from.remove(&self.key, rt),
            self.warning,
        )
    }
}
/// Whether no address in `live` can hold `key` in the store `source`, so
/// removing it there takes no other owner's password.
pub(super) fn key_is_exclusive(
    settings: &rustconn_core::config::AppSettings,
    source: &rustconn_core::config::SecretSettings,
    key: &str,
    live: &[GroupMoveAddress],
) -> bool {
    !live.iter().any(|addr| {
        (addr.keys.is_empty() || addr.keys.iter().any(|k| k == key))
            && same_profile_store(source, &addr.settings(settings).secrets) != Some(false)
    })
}
/// The password addresses of the connections in `live` other than `own`, and
/// of every group, for [`key_is_exclusive`].
pub(super) fn other_password_addresses(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::ConnectionGroup],
    live: &[rustconn_core::Connection],
    own: uuid::Uuid,
) -> Vec<GroupMoveAddress> {
    password_addresses(settings, groups, live.iter().filter(|c| c.id != own))
}
pub(super) fn password_addresses<'a>(
    settings: &rustconn_core::config::AppSettings,
    groups: &'a [rustconn_core::ConnectionGroup],
    connections: impl Iterator<Item = &'a rustconn_core::Connection>,
) -> Vec<GroupMoveAddress> {
    use rustconn_core::models::PasswordSource;
    connections
        .filter(|c| c.password_source == PasswordSource::Vault)
        .map(PasswordOwner::Connection)
        .chain(
            groups
                .iter()
                .filter(|g| g.password_source == Some(PasswordSource::Vault))
                .map(PasswordOwner::Group),
        )
        .map(|owner| {
            let mut addr = owner.address(settings, groups);
            // A chosen entry can name the old key by an opaque backend ID.
            // In that store we cannot disprove ownership by comparing names.
            if matches!(owner, PasswordOwner::Connection(c) if c.chosen_vault_entry().is_some()) {
                addr.keys.clear();
            }
            addr
        })
        .collect()
}
// A backend has no conditional insert. Serialize our own preflights and writes
// so two concurrent pastes cannot both observe an empty destination.
pub(super) static COPY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Copy before publishing an edited or pasted connection. An occupied
/// destination is an error even when the old key has no saved password.
pub fn copy_connection_password(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::ConnectionGroup],
    new_groups: &[rustconn_core::ConnectionGroup],
    old: &rustconn_core::Connection,
    new: &rustconn_core::Connection,
    password: Option<&secrecy::SecretString>,
) -> Result<Option<PasswordCopy>, String> {
    let _guard = COPY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let source = PasswordOwner::Connection(old).address(settings, old_groups);
    let dest = PasswordOwner::Connection(new).address(settings, new_groups);
    let copy = GroupCopy {
        item: CredentialTransferItem {
            label: PasswordOwner::Connection(new).label(new_groups),
            source_keys: source.keys.clone(),
            destination_key: dest.keys[0].clone(),
            username: new.username.clone(),
        },
        source,
        dest,
    };
    crate::async_utils::with_runtime(|rt| {
        let failure = |_| {
            crate::i18n::i18n("Failed to save secret to vault. Check secret backend in Settings.")
        };
        match copy
            .prepare(
                settings,
                password,
                old.password_source == rustconn_core::models::PasswordSource::Vault,
                rt,
            )
            .map_err(failure)?
        {
            CopyCheck::Skip => Ok(None),
            CopyCheck::Occupied => Err(crate::i18n::i18n(
                "These entries would end up in the same place in the destination, so one would overwrite the other. Rename one of them, or choose a destination that keeps groups apart.",
            )),
            CopyCheck::Ready(ready) => {
                let ReadyCopy { source, to, creds } = *ready;
                let url = format!(
                    "{}://{}",
                    new.protocol_config.protocol_type().as_str().to_lowercase(),
                    new.host
                );
                let dropped = to
                    .store_with_url(&copy.item, &creds, Some(url), rt)
                    .map_err(failure)?;
                crate::vault_miss_cache::forget(new.id);
                Ok(source.map(|(from, key)| PasswordCopy {
                    from,
                    complete: dropped.is_empty()
                        && (key != copy.item.destination_key
                            || copy.source.same_store(&copy.dest, settings) == Some(false)),
                    key: key.to_owned(),
                    source: copy.source.settings(settings).secrets.clone(),
                    warning: copy.warning(settings),
                }))
            }
        }
    })?
}
