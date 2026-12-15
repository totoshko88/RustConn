//! Pure planning of vault key moves: which key a credential lives under now and
//! which key it must end up under after an edit.
//!
//! These lived beside the GTK toasts in the GUI crate. They take settings,
//! groups and connections and return data; nothing here touches a backend, a
//! thread or a widget.

use crate::config::{AppSettings, SecretBackendType, SecretSettings};
use crate::models::{Connection, ConnectionGroup};
use crate::secret::{KeePassHierarchy, vault_keys_for_connection};

/// The backend a credential is loaded from, given the configured preference.
///
/// KeePass needs an enabled database with a path; without one it falls back to
/// the Secret Service when the fallback is on.
#[must_use]
pub fn select_backend_for_load(secrets: &SecretSettings) -> SecretBackendType {
    match secrets.preferred_backend {
        SecretBackendType::Bitwarden => SecretBackendType::Bitwarden,
        SecretBackendType::OnePassword => SecretBackendType::OnePassword,
        SecretBackendType::Passbolt => SecretBackendType::Passbolt,
        SecretBackendType::Pass => SecretBackendType::Pass,
        SecretBackendType::ProtonPass => SecretBackendType::ProtonPass,
        SecretBackendType::MacOsKeychain => SecretBackendType::MacOsKeychain,
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile => {
            if secrets.kdbx_enabled && secrets.kdbx_path.is_some() {
                SecretBackendType::KdbxFile
            } else if secrets.enable_fallback {
                SecretBackendType::LibSecret
            } else {
                secrets.preferred_backend
            }
        }
        SecretBackendType::LibSecret => SecretBackendType::LibSecret,
        // EncryptedFile is a flat-key backend; identity mapping mirrors the
        // other app-managed backends above. (Allowed flat-key wiring for 2.4.)
        SecretBackendType::EncryptedFile => SecretBackendType::EncryptedFile,
        // PortableEncryptedFile is also a flat-key backend (passphrase-based).
        SecretBackendType::PortableEncryptedFile => SecretBackendType::PortableEncryptedFile,
    }
}

/// Where a connection's credential currently lives and where it must end up.
///
/// `old_keys` is ordered most-current-format first; the migration walks it and
/// uses the first key that yields a credential, so entries written by earlier
/// releases are picked up rather than orphaned.
#[derive(Debug, PartialEq, Eq)]
pub struct VaultKeyMigration {
    /// Candidate keys the credential may live under, current format first.
    pub old_keys: Vec<String>,
    /// The key the credential must end up under.
    pub new_key: String,
    /// Whether the keys are KeePass entry paths rather than flat vault keys.
    pub is_keepass: bool,
}

/// Computes the key migration for a connection edit, or `None` when the edit
/// cannot have changed the lookup key.
///
/// Kept separate from the I/O so the key derivation — the part that has been
/// wrong in several different ways — is unit-testable without a live vault.
#[must_use]
pub fn plan_vault_key_migration(
    settings: &AppSettings,
    old_groups: &[ConnectionGroup],
    new_groups: &[ConnectionGroup],
    old_conn: &Connection,
    new_conn: &Connection,
) -> Option<VaultKeyMigration> {
    let old_protocol = old_conn
        .protocol_config
        .protocol_type()
        .as_str()
        .to_lowercase();
    let new_protocol = new_conn
        .protocol_config
        .protocol_type()
        .as_str()
        .to_lowercase();

    let is_keepass = settings.secrets.kdbx_enabled
        && matches!(
            settings.secrets.preferred_backend,
            SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
        );

    let (old_keys, new_key) = if is_keepass {
        let old_base = KeePassHierarchy::build_entry_path(old_conn, old_groups);
        let new_base = KeePassHierarchy::build_entry_path(new_conn, new_groups);
        (
            vec![format!("{old_base} ({old_protocol})")],
            format!("{new_base} ({new_protocol})"),
        )
    } else {
        let backend_type = select_backend_for_load(&settings.secrets);
        let old_keys = vault_keys_for_connection(old_groups, old_conn, &old_protocol, backend_type);
        let new_key = vault_keys_for_connection(new_groups, new_conn, &new_protocol, backend_type)
            .into_iter()
            .next()?;
        (old_keys, new_key)
    };

    if old_keys.first() == Some(&new_key) {
        return None;
    }

    Some(VaultKeyMigration {
        old_keys,
        new_key,
        is_keepass,
    })
}

/// Returns whether an edit moved the connection's vault lookup key.
///
/// Lets a caller that has just written a freshly typed password under the new
/// key decide whether the entry under the previous key is now stale. Returns
/// `false` when the key is unchanged, where deleting the old entry would delete
/// the credential that was just saved.
#[must_use]
pub fn vault_key_changed_by_edit(
    settings: &AppSettings,
    old_groups: &[ConnectionGroup],
    new_groups: &[ConnectionGroup],
    old_conn: &Connection,
    new_conn: &Connection,
) -> bool {
    plan_vault_key_migration(settings, old_groups, new_groups, old_conn, new_conn).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ProtocolConfig, RdpConfig, SshConfig};

    fn default_secret_settings(backend: SecretBackendType) -> SecretSettings {
        SecretSettings {
            preferred_backend: backend,
            kdbx_enabled: false,
            kdbx_path: None,
            kdbx_key_file: None,
            kdbx_password: None,
            enable_fallback: false,
            ..Default::default()
        }
    }

    fn ssh_connection(name: &str, group_id: Option<uuid::Uuid>) -> Connection {
        let mut conn = Connection::new(
            name.to_string(),
            "10.0.0.1".to_string(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );
        conn.group_id = group_id;
        conn
    }

    fn app_settings(backend: SecretBackendType) -> AppSettings {
        AppSettings {
            secrets: default_secret_settings(backend),
            ..Default::default()
        }
    }

    fn keepass_app_settings() -> AppSettings {
        AppSettings {
            secrets: SecretSettings {
                preferred_backend: SecretBackendType::KeePassXc,
                kdbx_enabled: true,
                kdbx_path: Some("/tmp/does-not-need-to-exist.kdbx".into()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn select_backend_bitwarden() {
        let s = default_secret_settings(SecretBackendType::Bitwarden);
        assert_eq!(select_backend_for_load(&s), SecretBackendType::Bitwarden);
    }

    #[test]
    fn select_backend_onepassword() {
        let s = default_secret_settings(SecretBackendType::OnePassword);
        assert_eq!(select_backend_for_load(&s), SecretBackendType::OnePassword);
    }

    #[test]
    fn select_backend_passbolt() {
        let s = default_secret_settings(SecretBackendType::Passbolt);
        assert_eq!(select_backend_for_load(&s), SecretBackendType::Passbolt);
    }

    #[test]
    fn select_backend_pass() {
        let s = default_secret_settings(SecretBackendType::Pass);
        assert_eq!(select_backend_for_load(&s), SecretBackendType::Pass);
    }

    #[test]
    fn select_backend_proton_pass() {
        let s = default_secret_settings(SecretBackendType::ProtonPass);
        assert_eq!(select_backend_for_load(&s), SecretBackendType::ProtonPass);
    }

    #[test]
    fn select_backend_libsecret() {
        let s = default_secret_settings(SecretBackendType::LibSecret);
        assert_eq!(select_backend_for_load(&s), SecretBackendType::LibSecret);
    }

    #[test]
    fn select_backend_keepass_with_kdbx_enabled() {
        let s = SecretSettings {
            preferred_backend: SecretBackendType::KeePassXc,
            kdbx_enabled: true,
            kdbx_path: Some(std::path::PathBuf::from("/tmp/test.kdbx")),
            ..Default::default()
        };
        assert_eq!(select_backend_for_load(&s), SecretBackendType::KdbxFile);
    }

    #[test]
    fn select_backend_keepass_without_kdbx_falls_back() {
        let s = SecretSettings {
            preferred_backend: SecretBackendType::KeePassXc,
            kdbx_enabled: false,
            kdbx_path: None,
            enable_fallback: true,
            ..Default::default()
        };
        assert_eq!(select_backend_for_load(&s), SecretBackendType::LibSecret);
    }

    #[test]
    fn select_backend_keepass_no_fallback() {
        let s = SecretSettings {
            preferred_backend: SecretBackendType::KeePassXc,
            kdbx_enabled: false,
            kdbx_path: None,
            enable_fallback: false,
            ..Default::default()
        };
        assert_eq!(select_backend_for_load(&s), SecretBackendType::KeePassXc);
    }

    #[test]
    fn plan_migration_is_none_when_the_edit_changed_nothing_in_the_key() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let conn = ssh_connection("admin", None);
        // A description or tag edit leaves the key alone.
        let mut edited = conn.clone();
        edited.description = Some("touched".to_string());

        assert!(plan_vault_key_migration(&settings, &[], &[], &conn, &edited).is_none());
    }

    #[test]
    fn plan_migration_detects_a_rename() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let group = ConnectionGroup::new("oracle".to_string());
        let old = ssh_connection("admin", Some(group.id));
        let mut new = old.clone();
        new.name = "dba".to_string();

        let groups = std::slice::from_ref(&group);
        let plan = plan_vault_key_migration(&settings, groups, groups, &old, &new).unwrap();

        assert_eq!(plan.new_key, "RustConn/oracle/dba (ssh)");
        assert_eq!(
            plan.old_keys.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
        assert!(!plan.is_keepass);
    }

    #[test]
    fn plan_migration_detects_a_group_change() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let oracle = ConnectionGroup::new("oracle".to_string());
        let pve = ConnectionGroup::new("pve".to_string());
        let groups = vec![oracle.clone(), pve.clone()];

        let old = ssh_connection("admin", Some(oracle.id));
        let mut new = old.clone();
        new.group_id = Some(pve.id);

        let plan = plan_vault_key_migration(&settings, &groups, &groups, &old, &new).unwrap();

        assert_eq!(plan.new_key, "RustConn/pve/admin (ssh)");
        assert_eq!(
            plan.old_keys.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
    }

    #[test]
    fn plan_migration_detects_a_protocol_change() {
        // The protocol is part of the key suffix, and neither pre-0.19.19 helper
        // could express a protocol change — both used one protocol string for the
        // old and the new key.
        let settings = app_settings(SecretBackendType::LibSecret);
        let old = ssh_connection("admin", None);
        let mut new = old.clone();
        new.protocol_config = ProtocolConfig::Rdp(RdpConfig::default());

        let plan = plan_vault_key_migration(&settings, &[], &[], &old, &new).unwrap();

        assert_eq!(plan.new_key, "RustConn/admin (rdp)");
        assert_eq!(
            plan.old_keys.first().map(String::as_str),
            Some("RustConn/admin (ssh)")
        );
    }

    #[test]
    fn plan_migration_handles_name_group_and_protocol_at_once() {
        // The connection edit dialog rebuilds the whole connection, so a single
        // save can change all three.
        let settings = app_settings(SecretBackendType::LibSecret);
        let oracle = ConnectionGroup::new("oracle".to_string());
        let pve = ConnectionGroup::new("pve".to_string());
        let groups = vec![oracle.clone(), pve.clone()];

        let old = ssh_connection("admin", Some(oracle.id));
        let mut new = old.clone();
        new.name = "dba".to_string();
        new.group_id = Some(pve.id);
        new.protocol_config = ProtocolConfig::Rdp(RdpConfig::default());

        let plan = plan_vault_key_migration(&settings, &groups, &groups, &old, &new).unwrap();

        assert_eq!(plan.new_key, "RustConn/pve/dba (rdp)");
        assert_eq!(
            plan.old_keys.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
    }

    #[test]
    fn plan_migration_keepass_uses_hierarchical_entry_paths() {
        let settings = keepass_app_settings();
        let group = ConnectionGroup::new("oracle".to_string());
        let old = ssh_connection("admin", Some(group.id));
        let mut new = old.clone();
        new.name = "dba".to_string();

        let groups = std::slice::from_ref(&group);
        let plan = plan_vault_key_migration(&settings, groups, groups, &old, &new).unwrap();

        assert!(plan.is_keepass);
        assert_eq!(plan.new_key, "RustConn/oracle/dba (ssh)");
        assert_eq!(
            plan.old_keys.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
    }

    #[test]
    fn plan_migration_flat_backend_ignores_a_group_change() {
        // Bitwarden and friends key on the name alone, so moving between groups
        // cannot move the entry.
        let settings = app_settings(SecretBackendType::Bitwarden);
        let oracle = ConnectionGroup::new("oracle".to_string());
        let pve = ConnectionGroup::new("pve".to_string());
        let groups = vec![oracle.clone(), pve.clone()];

        let old = ssh_connection("admin", Some(oracle.id));
        let mut new = old.clone();
        new.group_id = Some(pve.id);

        assert!(plan_vault_key_migration(&settings, &groups, &groups, &old, &new).is_none());
    }

    #[test]
    fn plan_migration_flat_backend_detects_a_rename() {
        let settings = app_settings(SecretBackendType::Bitwarden);
        let old = ssh_connection("admin", None);
        let mut new = old.clone();
        new.name = "dba".to_string();

        let plan = plan_vault_key_migration(&settings, &[], &[], &old, &new).unwrap();

        assert_eq!(plan.new_key, "rustconn/dba");
        assert_eq!(
            plan.old_keys.first().map(String::as_str),
            Some("rustconn/admin")
        );
    }
}
