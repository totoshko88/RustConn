//! Pure planning of a credential transfer between two vault backends: which
//! credentials move and which key each side files them under.
//!
//! The run itself (threads, progress, toasts) stays in the GUI crate.

use crate::config::{AppSettings, SecretBackendType};
use crate::models::{Connection, ConnectionGroup};
use crate::secret::{KeePassHierarchy, vault_keys_for_connection};

/// One credential to move, resolved to the key each side files it under.
///
/// The two sides need separate keys because the shape is per backend, not per
/// credential: the system keyring uses `RustConn/{group}/{name} ({protocol})`,
/// KDBX uses an entry path, and the remaining backends use `rustconn/{name}`.
/// Copying a key verbatim between two backends of different shape would write a
/// credential that the resolver never looks for again.
#[derive(Debug, Clone)]
pub struct CredentialTransferItem {
    /// What to call this entry when reporting — a connection, group or variable
    /// name. Never a secret.
    pub label: String,
    /// Keys to try in the source, most-current format first, so credentials
    /// written by earlier releases are picked up rather than reported missing.
    pub source_keys: Vec<String>,
    /// Key to write in the destination.
    pub destination_key: String,
    /// Username to pair with the password when the source cannot supply one.
    ///
    /// The KDBX read path returns a password and nothing else, so without this a
    /// KeePassXC-to-anywhere transfer would drop every username.
    pub username: Option<String>,
}

/// What a transfer would move, and what stands in its way.
#[derive(Debug, Clone, Default)]
pub struct CredentialTransferPlan {
    /// The credentials to copy, one entry each.
    pub items: Vec<CredentialTransferItem>,
    /// Entries that would overwrite one another in the destination, grouped by
    /// the key they share. See [`find_destination_collisions`] for why this can
    /// happen and why the answer is to refuse rather than to pick a winner.
    pub collisions: Vec<Vec<String>>,
}

/// Builds the list of credentials a transfer from `source` to `destination`
/// would move.
///
/// The `SecretBackend` trait cannot enumerate: six of the eight backends offer no
/// way to list what they hold, so the set of credentials is taken from what
/// RustConn knows it stored — every connection and group set to use the vault,
/// plus every secret variable. A vault may well contain entries RustConn never
/// created; those are not touched, and cannot be, because nothing can name them.
///
/// Variables that point at a pre-existing external entry (`kdbx_entry_path` or
/// `vault_entry_name`) are skipped on purpose. Those are references to entries the
/// user maintains elsewhere, not credentials RustConn owns, and copying one into
/// another backend would duplicate someone else's secret under a name the
/// resolver would not look for anyway.
#[must_use]
pub fn plan_credential_transfer(
    settings: &AppSettings,
    connections: &[Connection],
    groups: &[ConnectionGroup],
    source: SecretBackendType,
    destination: SecretBackendType,
) -> CredentialTransferPlan {
    use crate::connection::spa_vault::{SpaKeyKind, spa_secret_key};
    use crate::models::PasswordSource;

    let mut items = Vec::new();

    for conn in connections {
        if conn.password_source != PasswordSource::Vault {
            continue;
        }
        let protocol = conn.protocol_config.protocol_type().as_str().to_lowercase();
        let source_keys = transfer_keys_for_connection(groups, conn, &protocol, source);
        let Some(destination_key) =
            transfer_keys_for_connection(groups, conn, &protocol, destination)
                .into_iter()
                .next()
        else {
            continue;
        };
        items.push(CredentialTransferItem {
            label: conn.name.clone(),
            source_keys,
            destination_key,
            username: conn.username.clone(),
        });
    }

    // SPA keys (F-08) are flat entries under the connection id, the same on
    // every backend, so source and destination key are one string.
    for conn in connections {
        let flags = crate::connection::spa_vault::VaultFlags::of(conn.spa_config.as_ref());
        for (present, kind, what) in [
            (flags.rijndael, SpaKeyKind::Rijndael, "SPA Rijndael key"),
            (flags.hmac, SpaKeyKind::Hmac, "SPA HMAC key"),
        ] {
            if !present {
                continue;
            }
            let key = spa_secret_key(conn.id, kind);
            items.push(CredentialTransferItem {
                label: format!("{} ({what})", conn.name),
                source_keys: vec![key.clone()],
                destination_key: key,
                username: None,
            });
        }
    }

    for group in groups {
        if group.password_source != Some(PasswordSource::Vault) {
            continue;
        }
        items.push(CredentialTransferItem {
            label: group.name.clone(),
            source_keys: vec![transfer_key_for_group(groups, group, source)],
            destination_key: transfer_key_for_group(groups, group, destination),
            username: group.username.clone(),
        });
    }

    for variable in &settings.global_variables {
        if !variable.is_secret
            || variable.kdbx_entry_path.is_some()
            || variable.vault_entry_name.is_some()
        {
            continue;
        }
        let key = crate::variables::variable_secret_key(&variable.name);
        items.push(CredentialTransferItem {
            label: variable.name.clone(),
            source_keys: vec![key.clone()],
            destination_key: key,
            username: None,
        });
    }

    let collisions = find_destination_collisions(&items);
    CredentialTransferPlan { items, collisions }
}

/// Groups of entries that would land on the same key in the destination.
///
/// The flat key shape the six non-keyring backends use is `rustconn/{name}` with
/// no group in it, while the keyring and KDBX shapes both carry the group path.
/// Two connections called `web` in `Prod` and `Staging` therefore have distinct
/// keys in a keyring or a database and *one* key in the portable file — so a
/// keyring-to-portable transfer would read two different passwords, write both to
/// the same entry, and count two successes. The user then has a connection that
/// authenticates with another connection's password, silently.
///
/// This is a property of the key shape, not of the transfer, and predates it (the
/// group was added to the keyring key for issue #264 and to nothing else). But
/// the transfer is the first thing that walks every entry at once, so it is the
/// first thing that can see the collision — and refusing is the only honest
/// response, since there is no key for the second entry to go to.
fn find_destination_collisions(items: &[CredentialTransferItem]) -> Vec<Vec<String>> {
    let mut by_key: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    for item in items {
        by_key
            .entry(item.destination_key.as_str())
            .or_default()
            .push(item.label.as_str());
    }

    let mut collisions: Vec<Vec<String>> = by_key
        .into_values()
        .filter(|labels| labels.len() > 1)
        .map(|labels| {
            let mut owned: Vec<String> = labels.into_iter().map(str::to_owned).collect();
            owned.sort_unstable();
            owned
        })
        .collect();
    // Deterministic order so the dialog and the log do not reshuffle per run.
    collisions.sort_unstable();
    collisions
}

/// The key a connection's credential is written under in `backend_type`: the
/// one saving from the connection editor writes, and so the one its load button
/// and a connect read first.
///
/// Import stores under this key. It used to store under the flat
/// `{name} ({protocol})`, a key the editor never reads and a connect reads only
/// as a legacy fallback on the keyrings (and never on the other backends).
#[must_use]
pub fn import_store_key(
    groups: &[ConnectionGroup],
    connection: &Connection,
    backend_type: SecretBackendType,
) -> Option<String> {
    let protocol = connection
        .protocol_config
        .protocol_type()
        .as_str()
        .to_lowercase();
    transfer_keys_for_connection(groups, connection, &protocol, backend_type)
        .into_iter()
        .next()
}

/// Keys a connection's credential can live under in `backend_type`, current
/// format first.
#[must_use]
pub fn transfer_keys_for_connection(
    groups: &[ConnectionGroup],
    connection: &Connection,
    protocol_str: &str,
    backend_type: SecretBackendType,
) -> Vec<String> {
    if matches!(
        backend_type,
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
    ) {
        // The same string `save_password_to_vault` writes: the hierarchical entry
        // path without the `RustConn/` prefix, which both KDBX helpers add back,
        // plus the protocol suffix.
        let entry_path = KeePassHierarchy::build_entry_path(connection, groups);
        let base = entry_path.strip_prefix("RustConn/").unwrap_or(&entry_path);
        return vec![format!("{base} ({protocol_str})")];
    }

    vault_keys_for_connection(groups, connection, protocol_str, backend_type)
}

/// Key a group's credential lives under in `backend_type`.
#[must_use]
pub fn transfer_key_for_group(
    groups: &[ConnectionGroup],
    group: &ConnectionGroup,
    backend_type: SecretBackendType,
) -> String {
    if matches!(
        backend_type,
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
    ) {
        // The entry name without the `RustConn/` root — the KDBX helpers add it
        // back (see issue #327). Shared with the group load path.
        return KeePassHierarchy::build_group_entry_name(group, groups);
    }

    // Every other backend keys group credentials by the group's UUID, which is
    // why a group rename does not have to migrate them.
    group.id.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{PasswordSource, ProtocolConfig, SshConfig};

    fn vault_connection(name: &str, group_id: Option<uuid::Uuid>) -> Connection {
        let mut conn = Connection::new(
            name.to_string(),
            "10.0.0.1".to_string(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );
        conn.group_id = group_id;
        conn.password_source = PasswordSource::Vault;
        conn
    }

    #[test]
    fn import_stores_where_the_editor_and_a_connect_read() {
        let group = ConnectionGroup::new("Prod".to_string());
        let conn = vault_connection("web", Some(group.id));
        let groups = std::slice::from_ref(&group);

        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::Bitwarden,
            SecretBackendType::EncryptedFile,
            SecretBackendType::KdbxFile,
        ] {
            assert_eq!(
                import_store_key(groups, &conn, backend),
                transfer_keys_for_connection(groups, &conn, "ssh", backend)
                    .into_iter()
                    .next(),
                "{backend:?}"
            );
        }
        assert_eq!(
            import_store_key(groups, &conn, SecretBackendType::LibSecret).as_deref(),
            Some("RustConn/Prod/web (ssh)")
        );
    }

    #[test]
    fn transfer_destination_key_matches_what_the_save_path_writes() {
        let group = ConnectionGroup::new("Prod".to_string());
        let conn = vault_connection("web", Some(group.id));
        let groups = std::slice::from_ref(&group);

        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
            SecretBackendType::EncryptedFile,
            SecretBackendType::PortableEncryptedFile,
        ] {
            let transfer = transfer_keys_for_connection(groups, &conn, "ssh", backend);
            let expected = vault_keys_for_connection(groups, &conn, "ssh", backend)[0].clone();
            assert_eq!(
                transfer.first(),
                Some(&expected),
                "{backend:?}: the transfer would write a key nothing reads"
            );
        }
    }

    /// KDBX is the one shape that does not come from `vault_keys_for_connection`,
    /// because the database is addressed by entry path rather than by lookup key.
    #[test]
    fn transfer_kdbx_key_matches_the_kdbx_save_path() {
        let group = ConnectionGroup::new("Prod".to_string());
        let conn = vault_connection("web", Some(group.id));
        let groups = std::slice::from_ref(&group);

        let keys = transfer_keys_for_connection(groups, &conn, "ssh", SecretBackendType::KdbxFile);

        // Exactly what `save_password_to_vault`'s KDBX arm builds: the entry path
        // with the `RustConn/` prefix stripped, plus the protocol suffix.
        assert_eq!(keys, vec!["Prod/web (ssh)".to_string()]);
    }

    #[test]
    fn transfer_group_key_is_the_uuid_off_kdbx_and_a_path_on_it() {
        let group = ConnectionGroup::new("Prod".to_string());
        let groups = std::slice::from_ref(&group);

        assert_eq!(
            transfer_key_for_group(groups, &group, SecretBackendType::LibSecret),
            group.id.to_string(),
            "every non-KDBX backend keys group credentials by UUID"
        );
        assert_eq!(
            transfer_key_for_group(groups, &group, SecretBackendType::KdbxFile),
            "Groups/Prod",
            "KDBX keys them by entry path, prefix stripped"
        );
    }

    #[test]
    fn plan_includes_flagged_spa_entries_only() {
        use crate::connection::spa_vault::{SpaKeyKind, spa_secret_key};

        let mut both = Connection::new_ssh("spa".to_string(), "h".to_string(), 22);
        let mut cfg = crate::connection::knock::SpaConfig::new();
        cfg.rijndael_key_in_vault = true;
        cfg.hmac_key_in_vault = true;
        both.spa_config = Some(cfg.clone());
        let mut one = Connection::new_ssh("one".to_string(), "h".to_string(), 22);
        cfg.hmac_key_in_vault = false;
        one.spa_config = Some(cfg);
        let plain = Connection::new_ssh("plain".to_string(), "h".to_string(), 22);
        let (both_id, one_id) = (both.id, one.id);

        let spa_plan = plan_credential_transfer(
            &crate::config::AppSettings::default(),
            &[both, one, plain],
            &[],
            SecretBackendType::LibSecret,
            SecretBackendType::KdbxFile,
        );
        let keys: Vec<_> = spa_plan
            .items
            .iter()
            .map(|i| (i.source_keys.clone(), i.destination_key.clone()))
            .collect();
        let rij = spa_secret_key(both_id, SpaKeyKind::Rijndael);
        let hmac = spa_secret_key(both_id, SpaKeyKind::Hmac);
        let one_rij = spa_secret_key(one_id, SpaKeyKind::Rijndael);
        assert_eq!(
            keys,
            vec![
                (vec![rij.clone()], rij),
                (vec![hmac.clone()], hmac),
                (vec![one_rij.clone()], one_rij),
            ]
        );
        assert!(spa_plan.collisions.is_empty());
    }

    /// The flat key shape carries no group, so two same-named connections in
    /// different groups map onto one destination entry. Writing both would leave
    /// one connection authenticating with the other's password, and the report
    /// would call it two successes.
    #[test]
    fn plan_refuses_when_two_entries_would_share_a_destination_key() {
        let prod = ConnectionGroup::new("Prod".to_string());
        let staging = ConnectionGroup::new("Staging".to_string());
        let groups = vec![prod.clone(), staging.clone()];
        let connections = vec![
            vault_connection("web", Some(prod.id)),
            vault_connection("web", Some(staging.id)),
        ];
        let settings = crate::config::AppSettings::default();

        let plan = plan_credential_transfer(
            &settings,
            &connections,
            &groups,
            SecretBackendType::LibSecret,
            SecretBackendType::PortableEncryptedFile,
        );

        assert_eq!(plan.items.len(), 2);
        assert_eq!(
            plan.collisions,
            vec![vec!["web".to_string(), "web".to_string()]],
            "the flat destination key must be reported as shared, not silently reused"
        );

        // The same pair is fine when the destination keeps groups apart.
        let keyring_plan = plan_credential_transfer(
            &settings,
            &connections,
            &groups,
            SecretBackendType::PortableEncryptedFile,
            SecretBackendType::LibSecret,
        );
        assert!(
            keyring_plan.collisions.is_empty(),
            "the keyring key carries the group path, so there is no collision"
        );
    }

    #[test]
    fn plan_skips_variables_that_point_at_an_external_entry() {
        let settings = crate::config::AppSettings {
            global_variables: vec![
                crate::variables::Variable {
                    name: "ours".to_string(),
                    value: String::new(),
                    is_secret: true,
                    description: None,
                    kdbx_entry_path: None,
                    vault_entry_name: None,
                    updated_at: None,
                },
                crate::variables::Variable {
                    name: "theirs".to_string(),
                    value: String::new(),
                    is_secret: true,
                    description: None,
                    kdbx_entry_path: Some("Internet/MyRouter".to_string()),
                    vault_entry_name: None,
                    updated_at: None,
                },
                crate::variables::Variable {
                    name: "plain".to_string(),
                    value: "not a secret".to_string(),
                    is_secret: false,
                    description: None,
                    kdbx_entry_path: None,
                    vault_entry_name: None,
                    updated_at: None,
                },
            ],
            ..crate::config::AppSettings::default()
        };

        let plan = plan_credential_transfer(
            &settings,
            &[],
            &[],
            SecretBackendType::LibSecret,
            SecretBackendType::PortableEncryptedFile,
        );

        let labels: Vec<&str> = plan.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["ours"],
            "only secret variables RustConn itself stores are ours to copy"
        );
    }
}
