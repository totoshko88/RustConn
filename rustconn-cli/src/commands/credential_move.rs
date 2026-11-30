//! Keeps a stored password reachable when an edit changes its vault key.
//!
//! The key holds the connection's name on every backend, and its group path on
//! the keyring, the macOS Keychain and KeePass. `move`, `update --new-name` /
//! `--group`, `group add-connection` / `remove-connection` and `group edit
//! --new-name` / `--parent` call this after saving, so the password follows the
//! connection as it does in the GUI.

use std::path::Path;

use rustconn_core::models::{Connection, ConnectionGroup};

/// Moves the stored password of every Vault-sourced connection whose key the
/// edit changed. Never fails: a problem is a warning on stderr.
pub(super) fn migrate_credentials_after_edit(
    config_path: Option<&Path>,
    old_conns: &[Connection],
    old_groups: &[ConnectionGroup],
    new_conns: &[Connection],
    new_groups: &[ConnectionGroup],
) {
    #[cfg(feature = "secret-management")]
    super::secret::migrate_credentials_after_edit(
        config_path,
        old_conns,
        old_groups,
        new_conns,
        new_groups,
    );
    #[cfg(not(feature = "secret-management"))]
    {
        let _ = config_path;
        let vault =
            |c: &Connection| c.password_source == rustconn_core::models::PasswordSource::Vault;
        let group_vault = |g: &ConnectionGroup| {
            g.password_source == Some(rustconn_core::models::PasswordSource::Vault)
        };
        if new_conns
            .iter()
            .any(|c| vault(c) && old_conns.iter().any(|o| o.id == c.id && o != c))
            || new_groups
                .iter()
                .any(|g| group_vault(g) && old_groups.iter().any(|o| o.id == g.id && o != g))
        {
            eprintln!(
                "Warning: this build has no secret-management feature, so a stored password \
                 does not follow a rename or a group change; set it again with the GUI."
            );
        }
    }
}
