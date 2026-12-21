//! Which stored credentials an edit strands under an old key, across a whole
//! configuration: the list-level planners behind `secret` edits in the CLI.
//!
//! One copy of the key rules lives in [`super::plan`] and
//! [`super::vault_keys_for_connection`]; this module only applies them to every
//! connection and group of an edit.

use crate::config::SecretBackendType;
use crate::models::{Connection, ConnectionGroup};

/// Where a connection's credential lives in a backend other than KeePass.
///
/// `primary` is the key the GUI saves and resolves under —
/// `RustConn/{group path}/{name} ({protocol})` for the system keyring,
/// `rustconn/{name}` for everything else. Until 0.23.17 this command used
/// `{name} ({protocol})` for all of them, and the connection UUID for a
/// 1Password store and for Passbolt. So `secret get` never found a password the
/// GUI had saved, and a connect never found one `secret set` had saved.
///
/// `legacy` is the rest of the GUI's key list for the connection
/// ([`crate::secret::vault_keys_for_connection`]), plus the keys older
/// releases of this command wrote, so their credentials are still read and still
/// deleted. Every backend's `delete` matches only RustConn's own entries, so a
/// legacy key that was never written deletes nothing.
#[derive(Debug, PartialEq, Eq)]
pub struct VaultKeys {
    /// The key the GUI saves and resolves under.
    pub primary: String,
    /// Every other key the credential may still sit under.
    pub legacy: Vec<String>,
}

/// The keys a connection's credential lives under on `backend`.
#[must_use]
pub fn vault_keys(
    connection: &Connection,
    groups: &[ConnectionGroup],
    backend: SecretBackendType,
) -> VaultKeys {
    // The GUI's list, the same function its save, rename and cleanup use.
    let mut keys = crate::secret::vault_keys_for_connection(
        groups,
        connection,
        // The protocol the GUI keys by. `connection.protocol` is a second
        // persisted copy that nothing keeps in step on load.
        connection.protocol_config.protocol_type().as_str(),
        backend,
    );
    // Plus what this command alone used to write, on the backends it wrote it
    // to. 1Password and Passbolt are left out: the old command stored those
    // under the UUID, which the GUI list already ends with. Proton Pass is
    // newer than that command, so nothing was ever written there either.
    if !matches!(
        backend,
        SecretBackendType::OnePassword
            | SecretBackendType::Passbolt
            | SecretBackendType::ProtonPass
    ) {
        keys.push(format!(
            "{} ({})",
            connection.name,
            connection.protocol.as_str()
        ));
    }
    let primary = keys.remove(0);
    let mut legacy: Vec<String> = Vec::with_capacity(keys.len());
    for key in keys {
        if key != primary && !legacy.contains(&key) {
            legacy.push(key);
        }
    }
    VaultKeys { primary, legacy }
}

/// The KeePass entry path the GUI renames when a connection moves:
/// `RustConn/{group path}/{name} ({protocol})`, the same form `secret delete`
/// addresses.
#[must_use]
pub fn keepass_entry_path(connection: &Connection, groups: &[ConnectionGroup]) -> String {
    format!(
        "{} ({})",
        crate::secret::KeePassHierarchy::build_entry_path(connection, groups),
        connection
            .protocol_config
            .protocol_type()
            .as_str()
            .to_lowercase()
    )
}

/// The first of `owners` whose credential lives where `connection`'s would be
/// stored on `backend`, so that storing `connection`'s would replace it.
///
/// The key compared is the one a store writes: the KeePass entry path on
/// KeePass, [`vault_keys`]'s `primary` everywhere else. A connection is not its
/// own owner. An import uses this before it stores a saved password: a
/// re-imported `Prod/db` whose host changed is added as a new connection, but
/// it keys like the saved `Prod/db` on the keyring and the Keychain, and on a
/// flat backend (`rustconn/{name}`) any same-named connection does.
// ponytail: compares keys on the one `backend` and ignores the KeePass database
// and the owners' own backend profiles, so it can report an owner whose
// credential sits elsewhere; that only costs a password prompt, never a
// password. Compare per resolved backend if that ever annoys.
#[must_use]
pub fn vault_key_owner<'a>(
    connection: &Connection,
    owners: &'a [Connection],
    groups: &[ConnectionGroup],
    backend: SecretBackendType,
) -> Option<&'a Connection> {
    let key = |c: &Connection| {
        if matches!(
            backend,
            SecretBackendType::KdbxFile | SecretBackendType::KeePassXc
        ) {
            keepass_entry_path(c, groups)
        } else {
            vault_keys(c, groups, backend).primary
        }
    };
    let wanted = key(connection);
    owners
        .iter()
        .find(|c| c.id != connection.id && key(c) == wanted)
}

/// One connection whose vault key an edit changed.
pub struct KeyMove<'a> {
    /// The connection as it was.
    pub before: &'a Connection,
    /// The connection as it is now.
    pub after: &'a Connection,
}

/// The connections whose stored credential an edit strands under an old key.
///
/// Vault-sourced, present before and after, and keyed differently now. The
/// key carries the name on every backend and the group path on the keyring,
/// the Keychain and KeePass, so a rename, a move or a group rename can do it.
#[must_use]
pub fn key_moves<'a>(
    backend_type: SecretBackendType,
    old_conns: &'a [Connection],
    old_groups: &[ConnectionGroup],
    new_conns: &'a [Connection],
    new_groups: &[ConnectionGroup],
) -> Vec<KeyMove<'a>> {
    use crate::models::PasswordSource;
    let keepass = matches!(
        backend_type,
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc
    );
    new_conns
        .iter()
        .filter(|after| after.password_source == PasswordSource::Vault)
        .filter_map(|after| {
            let before = old_conns.iter().find(|c| c.id == after.id)?;
            let moved = if keepass {
                keepass_entry_path(before, old_groups) != keepass_entry_path(after, new_groups)
            } else {
                vault_keys(before, old_groups, backend_type).primary
                    != vault_keys(after, new_groups, backend_type).primary
            };
            moved.then_some(KeyMove { before, after })
        })
        .collect()
}

/// One group whose own KeePass entry an edit renamed.
pub struct GroupKeyMove<'a> {
    /// The group as it was.
    pub before: &'a ConnectionGroup,
    /// The group as it is now.
    pub after: &'a ConnectionGroup,
}

/// The `RustConn/Groups/{path}` entry of a group's own credential.
#[must_use]
pub fn group_entry_path(group: &ConnectionGroup, groups: &[ConnectionGroup]) -> String {
    crate::secret::KeePassHierarchy::build_group_entry_path(group, groups)
}

/// The groups whose own credential an edit strands under an old KeePass entry.
///
/// Vault-sourced, present before and after, with another entry path now. A
/// rename or a re-parent changes the path of the group and of every group
/// beneath it, so each descendant shows up here by itself.
///
/// Every other backend keys a group's credential by the group's UUID, which an
/// edit never changes (the GUI's `transfer_key_for_group` says the same), so
/// there is nothing to move off KeePass.
#[must_use]
pub fn group_key_moves<'a>(
    backend_type: SecretBackendType,
    old_groups: &'a [ConnectionGroup],
    new_groups: &'a [ConnectionGroup],
) -> Vec<GroupKeyMove<'a>> {
    use crate::models::PasswordSource;
    if !matches!(
        backend_type,
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc
    ) {
        return Vec::new();
    }
    new_groups
        .iter()
        .filter(|after| after.password_source == Some(PasswordSource::Vault))
        .filter_map(|after| {
            let before = old_groups.iter().find(|g| g.id == after.id)?;
            (group_entry_path(before, old_groups) != group_entry_path(after, new_groups))
                .then_some(GroupKeyMove { before, after })
        })
        .collect()
}

#[cfg(test)]
mod key_move_tests {
    use crate::config::SecretBackendType;
    use crate::models::{Connection, ConnectionGroup, PasswordSource};

    use super::key_moves;

    fn setup() -> (Connection, ConnectionGroup, ConnectionGroup) {
        let prod = ConnectionGroup::new("Prod".to_string());
        let dev = ConnectionGroup::new("Dev".to_string());
        let mut conn = Connection::new_ssh("db".to_string(), "10.0.0.5".to_string(), 22);
        conn.group_id = Some(prod.id);
        conn.password_source = PasswordSource::Vault;
        (conn, prod, dev)
    }

    fn moved(
        backend: SecretBackendType,
        before: &Connection,
        old_groups: &[ConnectionGroup],
        after: &Connection,
        new_groups: &[ConnectionGroup],
    ) -> usize {
        key_moves(
            backend,
            std::slice::from_ref(before),
            old_groups,
            std::slice::from_ref(after),
            new_groups,
        )
        .len()
    }

    /// A group move strands the password on the keyring, the Keychain and
    /// KeePass, whose keys carry the group path, and on no flat backend.
    #[test]
    fn a_group_move_moves_only_path_keyed_backends() {
        let (before, prod, dev) = setup();
        let groups = [prod, dev.clone()];
        let mut after = before.clone();
        after.group_id = Some(dev.id);
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::KeePassXc,
            SecretBackendType::KdbxFile,
        ] {
            assert_eq!(
                moved(backend, &before, &groups, &after, &groups),
                1,
                "{backend:?}"
            );
        }
        for backend in [SecretBackendType::Bitwarden, SecretBackendType::Pass] {
            assert_eq!(
                moved(backend, &before, &groups, &after, &groups),
                0,
                "{backend:?}"
            );
        }
    }

    /// A rename changes the key on every backend.
    #[test]
    fn a_rename_moves_every_backend() {
        let (before, prod, dev) = setup();
        let groups = [prod, dev];
        let mut after = before.clone();
        after.name = "db-new".to_string();
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::KeePassXc,
            SecretBackendType::Bitwarden,
            SecretBackendType::Pass,
        ] {
            assert_eq!(
                moved(backend, &before, &groups, &after, &groups),
                1,
                "{backend:?}"
            );
        }
    }

    /// Renaming the group the connection sits in moves a path-keyed key.
    #[test]
    fn a_group_rename_moves_the_connections_beneath_it() {
        let (conn, prod, dev) = setup();
        let old_groups = [prod.clone(), dev.clone()];
        let mut renamed = prod;
        renamed.name = "Production".to_string();
        let new_groups = [renamed, dev];
        assert_eq!(
            moved(
                SecretBackendType::LibSecret,
                &conn,
                &old_groups,
                &conn,
                &new_groups
            ),
            1
        );
        assert_eq!(
            moved(
                SecretBackendType::Bitwarden,
                &conn,
                &old_groups,
                &conn,
                &new_groups
            ),
            0
        );
    }

    /// No stored password, no unchanged key, no move.
    #[test]
    fn nothing_moves_without_a_vault_password_or_a_key_change() {
        let (mut before, prod, dev) = setup();
        let groups = [prod, dev.clone()];
        assert_eq!(
            moved(
                SecretBackendType::LibSecret,
                &before,
                &groups,
                &before,
                &groups
            ),
            0
        );
        before.password_source = PasswordSource::Prompt;
        let mut after = before.clone();
        after.group_id = Some(dev.id);
        assert_eq!(
            moved(
                SecretBackendType::LibSecret,
                &before,
                &groups,
                &after,
                &groups
            ),
            0
        );
    }
}

#[cfg(test)]
mod group_key_move_tests {
    use crate::config::SecretBackendType;
    use crate::models::{ConnectionGroup, PasswordSource};

    use super::group_key_moves;

    /// Root -> Child -> Leaf, each with a Vault password.
    fn tree() -> Vec<ConnectionGroup> {
        let root = ConnectionGroup::new("Root".to_string());
        let child = ConnectionGroup::with_parent("Child".to_string(), root.id);
        let leaf = ConnectionGroup::with_parent("Leaf".to_string(), child.id);
        let mut groups = vec![root, child, leaf];
        for g in &mut groups {
            g.password_source = Some(PasswordSource::Vault);
        }
        groups
    }

    fn names(
        backend: SecretBackendType,
        old: &[ConnectionGroup],
        new: &[ConnectionGroup],
    ) -> Vec<String> {
        let mut v: Vec<_> = group_key_moves(backend, old, new)
            .iter()
            .map(|m| m.after.name.clone())
            .collect();
        v.sort();
        v
    }

    /// Renaming the root changes the path of the root and of every group below.
    #[test]
    fn a_root_rename_moves_the_group_and_every_descendant() {
        let old = tree();
        let mut new = old.clone();
        new[0].name = "Top".to_string();
        assert_eq!(
            names(SecretBackendType::KeePassXc, &old, &new),
            ["Child", "Leaf", "Top"]
        );
    }

    /// Renaming a middle group leaves the root alone.
    #[test]
    fn a_nested_rename_leaves_the_ancestors() {
        let old = tree();
        let mut new = old.clone();
        new[1].name = "Kid".to_string();
        assert_eq!(
            names(SecretBackendType::KdbxFile, &old, &new),
            ["Kid", "Leaf"]
        );
    }

    /// Re-parenting a middle group to the top moves it and the group below it.
    #[test]
    fn a_reparent_moves_the_group_and_its_descendants() {
        let old = tree();
        let mut new = old.clone();
        new[1].parent_id = None;
        assert_eq!(
            names(SecretBackendType::KeePassXc, &old, &new),
            ["Child", "Leaf"]
        );
    }

    /// A group without a Vault password has no entry to move.
    #[test]
    fn a_group_without_a_vault_password_is_skipped() {
        let mut old = tree();
        old[1].password_source = Some(PasswordSource::Prompt);
        old[2].password_source = None;
        let mut new = old.clone();
        new[0].name = "Top".to_string();
        assert_eq!(names(SecretBackendType::KeePassXc, &old, &new), ["Top"]);
    }

    /// Off KeePass a group credential is keyed by UUID: nothing moves.
    #[test]
    fn other_backends_key_groups_by_uuid_and_move_nothing() {
        let old = tree();
        let mut new = old.clone();
        new[0].name = "Top".to_string();
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::Bitwarden,
            SecretBackendType::Pass,
        ] {
            assert!(names(backend, &old, &new).is_empty(), "{backend:?}");
        }
    }

    /// No change, and a group that did not exist before, move nothing.
    #[test]
    fn unchanged_and_new_groups_are_skipped() {
        let old = tree();
        assert!(names(SecretBackendType::KeePassXc, &old, &old).is_empty());
        let mut new = old.clone();
        let mut fresh = ConnectionGroup::new("Fresh".to_string());
        fresh.password_source = Some(PasswordSource::Vault);
        new.push(fresh);
        assert!(names(SecretBackendType::KeePassXc, &old, &new).is_empty());
    }
}

#[cfg(test)]
mod vault_key_owner_tests {
    use crate::config::SecretBackendType;
    use crate::models::{Connection, ConnectionGroup};

    use super::vault_key_owner;

    fn db(host: &str, group: &ConnectionGroup) -> Connection {
        let mut conn = Connection::new_ssh("db".to_string(), host.to_string(), 22);
        conn.group_id = Some(group.id);
        conn
    }

    /// `Prod/db` re-imported with another host keys like the saved one on the
    /// keyring and KeePass, whose keys carry the group and the protocol.
    #[test]
    fn a_same_named_connection_in_the_same_group_owns_the_key() {
        let prod = ConnectionGroup::new("Prod".to_string());
        let groups = [prod.clone()];
        let saved = [db("10.0.0.1", &prod)];
        let imported = db("10.0.0.2", &prod);
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::KdbxFile,
            SecretBackendType::Bitwarden,
            SecretBackendType::EncryptedFile,
        ] {
            let owner = vault_key_owner(&imported, &saved, &groups, backend);
            assert_eq!(owner.map(|c| c.id), Some(saved[0].id), "{backend:?}");
        }
    }

    /// Another group keeps the keyring and KeePass apart; a flat
    /// `rustconn/{name}` backend shares the key all the same.
    #[test]
    fn another_group_owns_the_key_only_on_a_flat_backend() {
        let prod = ConnectionGroup::new("Prod".to_string());
        let dev = ConnectionGroup::new("Dev".to_string());
        let groups = [prod.clone(), dev.clone()];
        let saved = [db("10.0.0.1", &prod)];
        let imported = db("10.0.0.2", &dev);
        for backend in [SecretBackendType::LibSecret, SecretBackendType::KeePassXc] {
            assert!(
                vault_key_owner(&imported, &saved, &groups, backend).is_none(),
                "{backend:?}"
            );
        }
        for backend in [SecretBackendType::Bitwarden, SecretBackendType::Pass] {
            assert!(
                vault_key_owner(&imported, &saved, &groups, backend).is_some(),
                "{backend:?}"
            );
        }
    }

    /// A connection is not its own owner, and another name owns nothing.
    #[test]
    fn itself_and_other_names_own_nothing() {
        let prod = ConnectionGroup::new("Prod".to_string());
        let groups = [prod.clone()];
        let imported = db("10.0.0.2", &prod);
        let mut other = db("10.0.0.3", &prod);
        other.name = "web".to_string();
        let owners = [imported.clone(), other];
        assert!(
            vault_key_owner(&imported, &owners, &groups, SecretBackendType::Bitwarden).is_none()
        );
    }

    /// The Keychain is keyed like libsecret (`RustConn/{group}/{name}
    /// ({protocol})`), so the rule answers the same for both, case by case:
    /// on macOS a configuration that names libsecret writes to the Keychain
    /// under that key.
    #[test]
    fn the_keychain_answers_like_libsecret() {
        let prod = ConnectionGroup::new("Prod".to_string());
        let dev = ConnectionGroup::new("Dev".to_string());
        let groups = [prod.clone(), dev.clone()];
        let saved = [db("10.0.0.1", &prod)];
        let mut ungrouped = db("10.0.0.2", &prod);
        ungrouped.group_id = None;
        let mut rdp = Connection::new_rdp("db".to_string(), "10.0.0.2".to_string(), 3389);
        rdp.group_id = Some(prod.id);
        let cases = [
            ("same group", db("10.0.0.2", &prod), true),
            ("other group", db("10.0.0.2", &dev), false),
            ("ungrouped", ungrouped, false),
            ("other protocol", rdp, false),
        ];
        for (case, imported, collides) in cases {
            for backend in [
                SecretBackendType::MacOsKeychain,
                SecretBackendType::LibSecret,
            ] {
                assert_eq!(
                    vault_key_owner(&imported, &saved, &groups, backend).is_some(),
                    collides,
                    "{case}, {backend:?}"
                );
            }
        }
    }

    /// The Keychain key turns `/` in a name into `-` and trims it, so `a/b`
    /// and `a-b`, or `db ` and `db`, in one group are one Keychain item and
    /// collide there, while the flat `rustconn/{name}` key keeps them apart.
    #[test]
    fn names_the_keychain_key_folds_together_collide_there_only() {
        let prod = ConnectionGroup::new("Prod".to_string());
        let groups = [prod.clone()];
        for (saved_name, imported_name) in [("a/b", "a-b"), ("db ", "db")] {
            let mut saved = db("10.0.0.1", &prod);
            saved.name = saved_name.to_string();
            let mut imported = db("10.0.0.2", &prod);
            imported.name = imported_name.to_string();
            let saved = [saved];
            let owner =
                vault_key_owner(&imported, &saved, &groups, SecretBackendType::MacOsKeychain);
            assert_eq!(owner.map(|c| c.id), Some(saved[0].id), "{saved_name:?}");
            assert!(
                vault_key_owner(&imported, &saved, &groups, SecretBackendType::Bitwarden).is_none(),
                "{saved_name:?}"
            );
        }
    }

    /// Names that differ in case are different keys. That holds on the
    /// Keychain only because its account match is case-sensitive, which
    /// `macos_keychain::login_keychain_tests` checks against a real Keychain.
    #[test]
    fn a_name_in_another_case_owns_nothing_on_the_keychain() {
        let prod = ConnectionGroup::new("Prod".to_string());
        let groups = [prod.clone()];
        let saved = [db("10.0.0.1", &prod)];
        let mut imported = db("10.0.0.2", &prod);
        imported.name = "DB".to_string();
        assert!(
            vault_key_owner(&imported, &saved, &groups, SecretBackendType::MacOsKeychain).is_none()
        );
    }
}
