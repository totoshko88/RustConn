//! Vault credential operations
//!
//! Functions for saving, loading, renaming, deleting, and copying credentials
//! in the configured secret backend (KeePass, libsecret, Bitwarden, 1Password,
//! Passbolt, Pass). Extracted from `state.rs` to reduce module complexity.

mod delete;
mod dispatch;
mod entries;
mod globals;
mod migrate;
mod notices;
mod profile_copy;
mod save;
mod transfer;
mod transport;

pub use delete::*;
pub use dispatch::*;
pub use entries::*;
pub use globals::*;
pub use migrate::*;
pub use notices::*;
pub use profile_copy::*;
pub use save::*;
pub use transfer::*;
use transport::*;

// The vault-key functions live in core so the CLI builds the same keys as the
// GUI (issue #353). Re-exported here so `crate::state::` and `vault_ops::`
// paths keep working.
use rustconn_core::secret::vault_keys_for_connection;
pub use rustconn_core::secret::{generate_store_key, generate_store_key_for_connection};

pub use rustconn_core::secret::portable_backend_from_settings;

#[cfg(test)]
mod kdbx_cross_move_tests {
    use std::cell::RefCell;
    use std::path::Path;

    use rustconn_core::secret::EntryStore;
    use secrecy::{ExposeSecret, SecretString};

    const OLD: &str = "/vault/old.kdbx";
    const NEW: &str = "/vault/new.kdbx";

    /// Two in-memory databases, keyed `(db, name)`.
    #[derive(Default)]
    struct Fake {
        entries: RefCell<Vec<(String, String, String)>>,
        fail_save: bool,
    }

    impl Fake {
        fn has(&self, db: &str, name: &str) -> Option<String> {
            self.entries
                .borrow()
                .iter()
                .find(|(d, n, _)| d == db && n == name)
                .map(|(_, _, p)| p.clone())
        }
    }

    impl EntryStore for Fake {
        fn read(&self, db: &Path, name: &str) -> Result<Option<SecretString>, String> {
            Ok(self
                .has(&db.to_string_lossy(), name)
                .map(SecretString::from))
        }
        fn save(&self, db: &Path, name: &str, password: &SecretString) -> Result<(), String> {
            if self.fail_save {
                return Err("disk full".into());
            }
            self.entries.borrow_mut().push((
                db.to_string_lossy().into_owned(),
                name.into(),
                password.expose_secret().to_string(),
            ));
            Ok(())
        }
        fn delete(&self, db: &Path, name: &str) -> Result<(), String> {
            let db = db.to_string_lossy();
            self.entries
                .borrow_mut()
                .retain(|(d, n, _)| !(d == db.as_ref() && n == name));
            Ok(())
        }
        fn rename(&self, _db: &Path, _old: &str, _new: &str) -> Result<(), String> {
            Err("not used".into())
        }
    }

    fn with_old() -> Fake {
        let fake = Fake::default();
        fake.entries
            .borrow_mut()
            .push((OLD.into(), "A/db (ssh)".into(), "pw".into()));
        fake
    }

    fn mv(fake: &Fake, read_only: bool) -> Result<(), String> {
        super::move_kdbx_entry_between(
            fake,
            Path::new(OLD),
            Path::new(NEW),
            "RustConn/A/db (ssh)",
            "RustConn/B/db (ssh)",
            read_only,
        )
    }

    /// D4-08: an edit that moves a connection to another `.kdbx` carries its
    /// password there instead of leaving it behind.
    #[test]
    fn a_connection_moved_to_another_database_takes_its_password() {
        let fake = with_old();
        assert_eq!(mv(&fake, false), Ok(()));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
    }

    /// A failed copy keeps the only copy and tells the user where it is.
    #[test]
    fn a_failed_copy_keeps_the_password_and_reports_it() {
        let mut fake = with_old();
        fake.fail_save = true;
        let err = mv(&fake, false).unwrap_err();
        assert!(err.contains(OLD) && err.contains(NEW), "{err}");
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
    }

    /// A read-only target is never written and the user is told.
    #[test]
    fn a_read_only_target_keeps_the_password_and_reports_it() {
        let fake = with_old();
        assert!(mv(&fake, true).is_err());
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(NEW, "B/db (ssh)"), None);
    }
}

#[cfg(test)]
mod tests {
    /// Only the system keyring can say without reading; every other backend
    /// answers `None` before it touches a vault or the lock.
    #[test]
    fn saved_password_state_is_unknown_for_backends_that_must_read() {
        for backend in [
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
            SecretBackendType::EncryptedFile,
        ] {
            let settings = default_secret_settings(backend);
            assert_eq!(saved_password_state(&settings, "k", "k-old"), Ok(None));
        }
    }

    use rustconn_core::config::{SecretBackendType, SecretSettings};
    use rustconn_core::models::{Connection, ConnectionGroup};
    use rustconn_core::secret::generate_store_key_with_group;

    use super::*;

    #[test]
    fn a_group_move_takes_only_the_passwords_that_follow_the_group() {
        use rustconn_core::models::PasswordSource;
        let work = uuid::Uuid::new_v4();
        let own = uuid::Uuid::new_v4();
        let mut group = ConnectionGroup::new("Servers".into());
        group.secret_backend = Some(work);
        group.password_source = Some(PasswordSource::Vault);
        let mut follows = Connection::new_ssh("a".into(), "a.example".into(), 22);
        follows.group_id = Some(group.id);
        follows.password_source = PasswordSource::Vault;
        let mut chooses = follows.clone();
        chooses.id = uuid::Uuid::new_v4();
        chooses.secret_backend = Some(own);
        let mut outside = follows.clone();
        outside.id = uuid::Uuid::new_v4();
        outside.group_id = None;
        let groups = vec![group.clone()];
        let connections = vec![follows.clone(), chooses, outside];

        let plan = group_password_move(&groups, &connections, group.id, None);
        assert_eq!(
            rustconn_core::secret::resolve_group_secret_backend(Some(group.id), &plan.groups),
            Some(work)
        );
        assert_eq!(
            plan.connections.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![follows.id]
        );
        assert_eq!(plan.password_groups.len(), 1);
        assert_eq!(
            rustconn_core::secret::resolve_secret_backend(&follows, &plan.from_groups),
            None
        );

        // Onto the backend it already uses: nothing, or the same entry would
        // be written and then deleted.
        assert!(group_password_move(&groups, &connections, group.id, Some(work)).is_empty());
    }

    #[test]
    fn a_group_collision_refuses_every_write_and_removal() {
        use rustconn_core::config::SecretBackendProfile;
        let mut settings = keepass_app_settings();
        let destination = SecretBackendProfile::new(
            "flat".into(),
            SecretBackendType::EncryptedFile,
            std::path::Path::new("/unused"),
        );
        let mut root = ConnectionGroup::new("Servers".into());
        root.secret_backend = Some(destination.id);
        settings.secrets.backend_profiles.push(destination);
        let mut prod = ConnectionGroup::new("Prod".into());
        prod.parent_id = Some(root.id);
        let mut test = ConnectionGroup::new("Test".into());
        test.parent_id = Some(root.id);
        let connections = [
            vault_connection("unrelated", Some(root.id)),
            vault_connection("web", Some(prod.id)),
            vault_connection("web", Some(test.id)),
        ];
        let id = root.id;
        let plan = group_password_move(&[root, prod, test], &connections, id, None);
        assert_eq!(plan.len(), 3);
        let result =
            crate::async_utils::with_runtime(|rt| perform_group_move(&settings, &plan, rt))
                .unwrap();
        assert_eq!(
            result.unwrap_err(),
            ["RustConn/Servers/Prod/web", "RustConn/Servers/Test/web"]
        );
    }

    #[test]
    fn occupied_destination_outside_the_group_prevents_every_write() {
        use rustconn_core::config::SecretBackendProfile;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("source"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let mut profile = SecretBackendProfile::new("target".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("dest"));
        profile.settings.portable_passphrase = Some("synthetic".into());
        let mut group = ConnectionGroup::new("Prod".into());
        group.secret_backend = Some(profile.id);
        let mut nested = ConnectionGroup::new("DB".into());
        nested.parent_id = Some(group.id);
        nested.password_source = Some(rustconn_core::models::PasswordSource::Vault);
        let nested_key = nested.id.to_string();
        let mut outside = vault_connection("web", None);
        outside.secret_backend = Some(profile.id);
        let id = group.id;
        settings.secrets.backend_profiles.push(profile);
        let stores = [
            &settings.secrets,
            &settings.secrets.backend_profiles[0].settings,
        ];
        let plan = group_password_move(
            &[group, nested],
            &[vault_connection("web", Some(id)), outside],
            id,
            None,
        );
        assert_eq!(plan.len(), 2);
        let write = |i: usize, key: &str, v: &'static str| {
            let creds = rustconn_core::models::Credentials {
                username: None,
                domain: None,
                password: Some(v.into()),
            };
            dispatch_vault_op(stores[i], key, VaultOp::Store(&creds)).unwrap();
        };
        let web = import_store_key(&plan.groups, &plan.connections[0], kind).unwrap();
        write(0, &web, "source");
        write(1, &web, "outside");
        write(0, &nested_key, "nested");
        let check = |i: usize, key: &str, value: Option<&str>| {
            let got = dispatch_vault_op(stores[i], key, VaultOp::Retrieve).unwrap();
            let matches = got
                .as_ref()
                .and_then(rustconn_core::models::Credentials::expose_password)
                == value;
            assert!(matches, "unexpected credential in the test store");
        };
        let result =
            crate::async_utils::with_runtime(|rt| perform_group_move(&settings, &plan, rt))
                .unwrap();
        assert_eq!(result.unwrap_err(), ["RustConn/Prod/web", "RustConn/web"]);
        check(0, &web, Some("source"));
        check(1, &web, Some("outside"));
        check(0, &nested_key, Some("nested"));
        check(1, &nested_key, None);
        // The outside connection now uses the source. Its copy must survive cleanup.
        dispatch_vault_op(stores[1], &web, VaultOp::Delete).unwrap();
        let mut plan = plan;
        plan.other_connections[0].secret_backend = None;
        let (failed, partial) =
            crate::async_utils::with_runtime(|rt| perform_group_move(&settings, &plan, rt))
                .unwrap()
                .unwrap();
        assert!(failed.is_empty());
        assert_eq!(partial.len(), 1);
        check(0, &web, Some("source"));
        check(1, &web, Some("source"));
        check(0, &nested_key, None);
        check(1, &nested_key, Some("nested"));
    }
    #[test]
    fn editor_and_paste_refuse_occupied_destination_before_publishing() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("source"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let mut profile = SecretBackendProfile::new("new".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("destination"));
        profile.settings.portable_passphrase = Some("synthetic".into());
        let old = vault_connection("web", None);
        let mut new = old.clone();
        new.secret_backend = Some(profile.id);
        let key = import_store_key(&[], &old, kind).unwrap();
        let source = Credentials::with_password("test", "source");
        let destination = Credentials::with_password("test", "destination");
        dispatch_vault_op(&settings.secrets, &key, VaultOp::Store(&source)).unwrap();
        dispatch_vault_op(&profile.settings, &key, VaultOp::Store(&destination)).unwrap();
        settings.secrets.backend_profiles.push(profile);
        assert!(copy_connection_password(&settings, &[], &[], &old, &new, None).is_err());
        assert!(copy_vault_credential(&settings, &[], &old, &new).is_err());
        assert_eq!(
            dispatch_vault_op(&settings.secrets, &key, VaultOp::Retrieve).unwrap(),
            Some(source)
        );
        assert_eq!(
            dispatch_vault_op(
                &settings.secrets.backend_profiles[0].settings,
                &key,
                VaultOp::Retrieve
            )
            .unwrap(),
            Some(destination)
        );
    }
    #[test]
    fn flat_source_stays_when_one_owner_moves_to_keepass() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("source"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let groups = [
            ConnectionGroup::new("Prod".into()),
            ConnectionGroup::new("Test".into()),
        ];
        let old = vault_connection("web", Some(groups[0].id));
        let other = vault_connection("web", Some(groups[1].id));
        let key = import_store_key(&groups, &old, kind).unwrap();
        let creds = Credentials::with_password("test", "shared");
        dispatch_vault_op(&settings.secrets, &key, VaultOp::Store(&creds)).unwrap();
        let mut new = old.clone();
        let mut profile =
            SecretBackendProfile::new("work".into(), SecretBackendType::KdbxFile, dir.path());
        profile.settings.kdbx_enabled = true;
        let db = dir.path().join("work.kdbx");
        let key_file = dir.path().join("key");
        profile.settings.kdbx_path = Some(db.clone());
        profile.settings.kdbx_key_file = Some(key_file.clone());
        profile.settings.kdbx_use_password = false;
        new.secret_backend = Some(profile.id);
        settings.secrets.backend_profiles.push(profile);
        // Exercise the file format too when the optional viewer is installed.
        // Without it, the ownership and real flat-file removal checks still run.
        let copy = if let Some(cli) = rustconn_core::secret::KeePassStatus::detect().keepassxc_path
        {
            assert!(
                std::process::Command::new(cli)
                    .args(["db-create", "--set-key-file"])
                    .arg(&key_file)
                    .arg(&db)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            let receipt = copy_connection_password(&settings, &groups, &groups, &old, &new, None)
                .unwrap()
                .unwrap();
            let value = rustconn_core::secret::KeePassStatus::get_password_from_kdbx_with_key(
                &db,
                None,
                Some(&key_file),
                "Prod/web (ssh)",
                None,
                None,
            )
            .unwrap()
            .unwrap();
            let copied = secrecy::ExposeSecret::expose_secret(&value) == "shared";
            assert!(copied, "unexpected password at destination");
            receipt
        } else {
            let source =
                crate::async_utils::with_runtime(|rt| TransferPort::open(&settings, kind, rt))
                    .unwrap()
                    .unwrap();
            PasswordCopy {
                from: source,
                source: settings.secrets.clone(),
                key: key.clone(),
                complete: true,
                warning: "partial copy".into(),
            }
        };
        let live = password_addresses(&settings, &groups, [&new, &other].into_iter());
        assert!(live[0].keys.iter().any(|k| k == "Prod/web (ssh)"));
        assert!(copy.is_exclusive(&settings, &live[..1]));
        let exclusive = copy.is_exclusive(&settings, &live);
        assert!(!exclusive);
        assert!(copy.finish(exclusive).is_some());
        assert_eq!(
            dispatch_vault_op(&settings.secrets, &key, VaultOp::Retrieve).unwrap(),
            Some(creds)
        );
    }
    #[test]
    fn editor_and_trash_compare_both_database_files() {
        use rustconn_core::config::SecretBackendProfile;
        let dir = tempfile::tempdir().unwrap();
        let mut settings = keepass_app_settings();
        let old_file = dir.path().join("old.kdbx");
        std::fs::write(&old_file, []).unwrap();
        settings.secrets.kdbx_path = Some(old_file.clone());
        let old = vault_connection("web", None);
        let mut new = old.clone();
        new.id = uuid::Uuid::new_v4();
        let mut p =
            SecretBackendProfile::new("work".into(), SecretBackendType::KdbxFile, dir.path());
        let other = dir.path().join("other.kdbx");
        std::fs::write(&other, []).unwrap();
        p.settings.kdbx_enabled = true;
        p.settings.kdbx_path = Some(other);
        new.secret_backend = Some(p.id);
        settings.secrets.backend_profiles.push(p);
        assert!(previous_password(&settings, &[], &old, &new, &[]).is_some());
        assert!(
            live_connection_sharing_vault_key(&settings, &[], &old, std::slice::from_ref(&new))
                .is_none()
        );
        let alias = dir.path().join("alias.kdbx");
        std::fs::hard_link(old_file, &alias).unwrap();
        settings.secrets.backend_profiles[0].settings.kdbx_path = Some(alias);
        assert!(previous_password(&settings, &[], &old, &new, &[]).is_none());
        assert!(
            live_connection_sharing_vault_key(&settings, &[], &old, std::slice::from_ref(&new))
                .is_some()
        );
    }

    #[test]
    fn group_password_and_sync_use_the_groups_own_keepass_profile() {
        use rustconn_core::config::SecretBackendProfile;
        let mut settings = app_settings(SecretBackendType::EncryptedFile);
        let mut p = SecretBackendProfile::new(
            "group".into(),
            SecretBackendType::KdbxFile,
            std::path::Path::new("/unused"),
        );
        let db = std::path::PathBuf::from("group.kdbx");
        p.settings.kdbx_enabled = true;
        p.settings.kdbx_path = Some(db.clone());
        let mut old = ConnectionGroup::new("Before".into());
        old.secret_backend = Some(p.id);
        old.password_source = Some(rustconn_core::models::PasswordSource::Vault);
        settings.secrets.backend_profiles.push(p);
        let mut new = old.clone();
        new.name = "After".into();
        let before = std::slice::from_ref(&old);
        let after = std::slice::from_ref(&new);
        assert_eq!(
            group_rename(&settings, before, after, &new),
            Some((
                db,
                "RustConn/Groups/Before".into(),
                "RustConn/Groups/After".into()
            ))
        );
        let conn = vault_connection("web", Some(old.id));
        assert!(sync_moves_password(&settings, before, after, &conn, &conn));
        assert!(!sync_moves_password(
            &settings, before, before, &conn, &conn
        ));
    }

    #[test]
    fn trash_removes_spa_from_default_and_password_from_profile() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::connection::spa_vault::{SpaKeyKind, spa_secret_key};
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("default"));
        settings.secrets.portable_passphrase =
            Some(secrecy::SecretString::from("synthetic default"));
        let mut profile = SecretBackendProfile::new("separate".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("profile"));
        profile.settings.portable_passphrase =
            Some(secrecy::SecretString::from("synthetic profile"));
        let mut conn = vault_connection("web", None);
        conn.secret_backend = Some(profile.id);
        conn.spa_config = Some(rustconn_core::connection::SpaConfig {
            hmac_key_in_vault: true,
            ..Default::default()
        });
        settings.secrets.backend_profiles.push(profile);
        let password = import_store_key(&[], &conn, kind).unwrap();
        let spa = spa_secret_key(conn.id, SpaKeyKind::Hmac);
        let stores = [
            &settings.secrets,
            &settings.secrets.backend_profiles[0].settings,
        ];
        let creds = rustconn_core::models::Credentials {
            username: None,
            password: Some(secrecy::SecretString::from("synthetic value")),
            domain: None,
        };
        for store in stores {
            for key in [&password, &spa] {
                dispatch_vault_op(store, key, VaultOp::Store(&creds)).unwrap();
            }
        }
        delete_trashed_vault_credential(&settings, &[], &conn, &[]).unwrap();
        for (i, store) in stores.into_iter().enumerate() {
            assert_eq!(
                dispatch_vault_op(store, &spa, VaultOp::Retrieve)
                    .unwrap()
                    .is_some(),
                i == 1
            );
            assert_eq!(
                dispatch_vault_op(store, &password, VaultOp::Retrieve)
                    .unwrap()
                    .is_some(),
                i == 0
            );
        }
    }

    #[test]
    fn profile_move_skips_the_same_keepass_record_for_connections_and_groups() {
        use rustconn_core::config::{AppSettings, SecretBackendProfile};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.kdbx");
        let alias = dir.path().join("alias.kdbx");
        std::fs::write(&path, b"not a real database").unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        let mut settings = AppSettings::default();
        let mut group = ConnectionGroup::new("group".into());
        let conn = Connection::new_ssh("host".into(), "host.example".into(), 22);
        let mut sides = Vec::new();
        for db in [path, alias] {
            let mut p =
                SecretBackendProfile::new("vault".into(), SecretBackendType::KdbxFile, dir.path());
            p.settings.kdbx_enabled = true;
            p.settings.kdbx_path = Some(db);
            group.secret_backend = Some(p.id);
            sides.push(group.clone());
            settings.secrets.backend_profiles.push(p);
        }
        let [old, new] = sides.as_slice() else {
            unreachable!()
        };
        let mut conn = conn;
        conn.password_source = rustconn_core::models::PasswordSource::Vault;
        conn.group_id = Some(group.id);
        let before = std::slice::from_ref(old);
        let after = std::slice::from_ref(new);
        assert_eq!(
            crate::async_utils::with_runtime(|rt| {
                let mut groups = after.to_vec();
                groups[0].password_source = Some(rustconn_core::models::PasswordSource::Vault);
                let plan = group_password_move(&groups, &[], group.id, old.secret_backend);
                perform_group_move(&settings, &plan, rt)
            })
            .unwrap(),
            Ok((Vec::new(), Vec::new()))
        );
        assert!(
            copy_connection_password(&settings, before, after, &conn, &conn, None)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn copy_survives_a_failed_source_removal() {
        let warning = finish_profile_copy(
            true,
            true,
            || Err("synthetic private detail".into()),
            "partial copy".into(),
        );
        assert_eq!(warning.as_deref(), Some("partial copy"));
    }
    #[test]
    fn ambiguous_remote_record_is_copied_without_calling_delete() {
        use rustconn_core::config::SecretBackendProfile;
        let profile = |name: &str| {
            SecretBackendProfile::new(
                name.into(),
                SecretBackendType::Bitwarden,
                std::path::Path::new("/data"),
            )
        };
        let old = profile("one");
        let new = profile("two");
        let same = same_profile_store(&old.settings, &new.settings);
        assert!(same.is_none());
        assert!(
            finish_profile_copy(
                same == Some(false),
                true,
                || panic!("ambiguous source removed"),
                "partial copy".into()
            )
            .is_some()
        );
    }
    #[test]
    fn settings_for_profile_narrows_to_the_profile() {
        let profile = rustconn_core::config::SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::Bitwarden,
            std::path::Path::new("/data"),
        );
        let id = profile.id;
        let mut settings = rustconn_core::config::AppSettings::default();
        settings.secrets.preferred_backend = SecretBackendType::LibSecret;
        settings.secrets.backend_profiles.push(profile);

        let narrowed = settings_for_profile(&settings, Some(id));
        assert_eq!(
            narrowed.secrets.preferred_backend,
            SecretBackendType::Bitwarden
        );
        assert!(matches!(narrowed, std::borrow::Cow::Owned(_)));
        // Narrowing again changes nothing: a profile lists no profiles.
        let twice = settings_for_profile(&narrowed, Some(id));
        assert_eq!(
            twice.secrets.preferred_backend,
            SecretBackendType::Bitwarden
        );

        assert!(matches!(
            settings_for_profile(&settings, None),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(
            settings_for_profile(&settings, Some(uuid::Uuid::new_v4()))
                .secrets
                .preferred_backend,
            SecretBackendType::LibSecret
        );
    }

    #[test]
    fn vault_entries_are_offered_when_the_default_or_a_profile_lists_them() {
        let mut secrets = rustconn_core::config::SecretSettings {
            preferred_backend: SecretBackendType::LibSecret,
            ..Default::default()
        };
        // One backend, the keyring: nothing to choose from, no menu item.
        assert!(!vault_entries_available(&secrets));
        let profile = rustconn_core::config::SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::Bitwarden,
            std::path::Path::new("/data"),
        );
        secrets.backend_profiles.push(profile);
        assert!(vault_entries_available(&secrets));
        secrets.preferred_backend = SecretBackendType::Pass;
        secrets.backend_profiles.clear();
        assert!(vault_entries_available(&secrets));
    }

    #[test]
    fn a_missing_profile_always_means_the_default_backend() {
        let profile = rustconn_core::config::SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::Bitwarden,
            std::path::Path::new("/data"),
        );
        let id = profile.id;
        let mut settings = rustconn_core::config::AppSettings::default();
        settings.secrets.preferred_backend = SecretBackendType::LibSecret;
        settings.secrets.backend_profiles.push(profile);

        let backend = |profile| {
            settings_for_profile(&settings, profile)
                .secrets
                .preferred_backend
        };
        assert_eq!(backend(Some(id)), SecretBackendType::Bitwarden);
        assert_eq!(backend(None), SecretBackendType::LibSecret);
        // Removed, or chosen on another computer: the default backend, for a
        // read, a write and a delete alike (they all start here).
        assert_eq!(
            backend(Some(uuid::Uuid::new_v4())),
            SecretBackendType::LibSecret
        );
    }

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

    // ── resolve_global_variables_for (issue #516) ────────────────────

    /// The cache answers every read in these tests, so none reaches a vault.
    /// The cache is process-wide and `invalidate_global_secret_cache` clears all
    /// of it, so every test that touches it holds this lock.
    static CACHE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn cache_lock() -> std::sync::MutexGuard<'static, ()> {
        CACHE_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn settings_with(vars: Vec<rustconn_core::Variable>) -> rustconn_core::config::AppSettings {
        rustconn_core::config::AppSettings {
            global_variables: vars,
            ..Default::default()
        }
    }

    fn seed(name: &str, value: &str) {
        store_global_secret(name, &zeroize::Zeroizing::new(value.to_string()));
    }

    fn value_of(vars: &[rustconn_core::Variable], name: &str) -> String {
        vars.iter()
            .find(|v| v.name == name)
            .map(|v| v.value.clone())
            .unwrap_or_default()
    }

    #[test]
    fn only_the_wanted_secret_is_read() {
        let _guard = cache_lock();
        seed("t516_used", "u");
        seed("t516_unused", "x");
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_used", ""),
            rustconn_core::Variable::new_secret("t516_unused", ""),
        ]);
        let wanted = std::collections::BTreeSet::from(["t516_used".to_string()]);
        let vars = resolve_global_variables_for(&settings, &wanted);
        assert_eq!(value_of(&vars, "t516_used"), "u");
        assert_eq!(value_of(&vars, "t516_unused"), "");
    }

    #[test]
    fn nothing_wanted_reads_no_secret() {
        let _guard = cache_lock();
        seed("t516_none", "x");
        let settings = settings_with(vec![rustconn_core::Variable::new_secret("t516_none", "")]);
        let vars = resolve_global_variables_for(&settings, &std::collections::BTreeSet::new());
        assert_eq!(value_of(&vars, "t516_none"), "");
    }

    /// A secret whose value references another secret pulls that one in too,
    /// because `VariableManager` expands the value; a cycle between two secrets
    /// ends after one read each.
    #[test]
    fn a_reference_inside_a_secret_value_is_followed() {
        let _guard = cache_lock();
        seed("t516_outer", "pre-${t516_inner}");
        seed("t516_inner", "in");
        seed("t516_loop_a", "${t516_loop_b}");
        seed("t516_loop_b", "${t516_loop_a}");
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_outer", ""),
            rustconn_core::Variable::new_secret("t516_inner", ""),
            rustconn_core::Variable::new_secret("t516_loop_a", ""),
            rustconn_core::Variable::new_secret("t516_loop_b", ""),
        ]);
        let wanted =
            std::collections::BTreeSet::from(["t516_outer".to_string(), "t516_loop_a".to_string()]);
        let vars = resolve_global_variables_for(&settings, &wanted);
        assert_eq!(value_of(&vars, "t516_inner"), "in");
        assert_eq!(value_of(&vars, "t516_loop_b"), "${t516_loop_a}");
    }

    /// What a connect still has to read before it starts: a secret that is
    /// wanted, empty, not cached and not just found missing. Once a read came
    /// back empty the secret is not missing any more, so a start that waited for
    /// the read does not wait again, and a second read does not reach the vault.
    #[test]
    fn missing_secrets_are_the_wanted_ones_nobody_has_tried() {
        let _guard = cache_lock();
        invalidate_global_secret_cache();
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_cold", ""),
            rustconn_core::Variable::new_secret("t516_warm", ""),
            rustconn_core::Variable::new_secret("t516_absent", ""),
            rustconn_core::Variable::new_secret("t516_idle", ""),
            rustconn_core::Variable::new("t516_plain", "v"),
        ]);
        seed("t516_warm", "w");
        note_global_secret_miss("t516_absent");
        let wanted: std::collections::BTreeSet<String> =
            ["t516_cold", "t516_warm", "t516_absent", "t516_plain"]
                .map(String::from)
                .into();
        let missing = missing_global_secrets(&settings, &wanted);
        assert_eq!(
            missing,
            std::collections::BTreeSet::from(["t516_cold".to_string()])
        );

        // A saved variable set forgets the miss, so the next connect asks again.
        invalidate_global_secret_cache();
        assert!(missing_global_secrets(&settings, &wanted).contains("t516_absent"));
    }

    /// Unlocking the vault forgets the misses recorded while it was locked, so
    /// the next connect asks again, and keeps the values already read.
    #[test]
    fn forgetting_misses_keeps_cached_values() {
        let _guard = cache_lock();
        invalidate_global_secret_cache();
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_locked", ""),
            rustconn_core::Variable::new_secret("t516_read", ""),
        ]);
        seed("t516_read", "r");
        note_global_secret_miss("t516_locked");
        let wanted: std::collections::BTreeSet<String> =
            ["t516_locked", "t516_read"].map(String::from).into();
        assert!(missing_global_secrets(&settings, &wanted).is_empty());

        forget_global_secret_misses();
        assert_eq!(
            missing_global_secrets(&settings, &wanted),
            std::collections::BTreeSet::from(["t516_locked".to_string()])
        );
        assert_eq!(
            cached_global_secret("t516_read")
                .as_deref()
                .map(String::as_str),
            Some("r")
        );
    }

    /// A prefetch limited to the names nobody reads yet keeps only those.
    #[test]
    fn a_restricted_prefetch_reads_only_the_given_names() {
        let settings = settings_with(Vec::new());
        let job =
            GlobalSecretPrefetch::new(&settings, ["t516_a", "t516_b"].map(String::from).into())
                .restricted_to(&std::collections::BTreeSet::from(["t516_b".to_string()]));
        assert_eq!(
            job.wanted,
            std::collections::BTreeSet::from(["t516_b".to_string()])
        );
    }

    /// A secret found missing is not read from the vault again: the resolve
    /// leaves it empty without a lookup.
    #[test]
    fn a_secret_found_missing_is_not_looked_up_again() {
        let _guard = cache_lock();
        invalidate_global_secret_cache();
        note_global_secret_miss("t516_gone");
        let settings = settings_with(vec![rustconn_core::Variable::new_secret("t516_gone", "")]);
        let wanted = std::collections::BTreeSet::from(["t516_gone".to_string()]);
        let vars = resolve_global_variables_for(&settings, &wanted);
        assert_eq!(value_of(&vars, "t516_gone"), "");
    }

    // ── lookup_identity (issue #353) ─────────────────────────────────

    /// The reporter's Bitwarden case: the only root-search candidate used to be
    /// `rustconn/hanfile03`, because the connect path and both editor buttons
    /// went through a retrieve that carried no name or host. A `RetrieveFor`
    /// must reach the backend with both, so an entry titled `hanfile03` matches.
    #[test]
    fn retrieve_for_hands_the_backend_the_connections_name_and_host() {
        let op = VaultOp::RetrieveFor {
            name: "hanfile03",
            host: "hanfile03.aag.local",
        };
        let identity = lookup_identity("rustconn/hanfile03", &op);
        assert_eq!(identity.key, "rustconn/hanfile03");
        assert_eq!(identity.aliases(), vec!["hanfile03.aag.local", "hanfile03"]);
    }

    /// Every other retrieve — variables, renames, group keys — keeps reading by
    /// its key alone.
    #[test]
    fn plain_retrieve_still_passes_no_aliases() {
        let identity = lookup_identity("rustconn/var/token", &VaultOp::Retrieve);
        assert_eq!(identity.key, "rustconn/var/token");
        assert!(identity.aliases().is_empty());
    }

    #[test]
    fn retrieve_for_drops_a_blank_host() {
        let op = VaultOp::RetrieveFor {
            name: "web",
            host: "  ",
        };
        assert_eq!(lookup_identity("rustconn/web", &op).aliases(), vec!["web"]);
    }

    // ── vault_op_timeout ─────────────────────────────────────────────

    /// The two tiers exist because a CLI-backed backend is child processes and a
    /// network round trip while the rest answer from this machine. Asserted as a
    /// relation rather than as two literals, so retuning either number does not
    /// break the test — only collapsing them back into one would.
    #[test]
    fn a_cli_backed_backend_gets_a_longer_budget_than_a_local_one() {
        let cli = [
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
        ];
        let local = [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::KeePassXc,
            SecretBackendType::KdbxFile,
            SecretBackendType::EncryptedFile,
            SecretBackendType::PortableEncryptedFile,
        ];

        for remote in cli {
            for near in local {
                assert!(
                    vault_op_timeout(remote) > vault_op_timeout(near),
                    "{remote:?} must outlast {near:?}"
                );
            }
        }
    }

    /// The measurement the budget was chosen from: one Bitwarden store was three
    /// `bw` invocations totalling over ten seconds on the reporter's machine in
    /// issue #312, and the old ten-second budget expired mid-write while `bw`
    /// carried on and completed it. Anything at or below that measurement
    /// reintroduces the bug where a successful store is reported as refused.
    #[test]
    fn the_bitwarden_budget_clears_the_measured_worst_case() {
        let budget = vault_op_timeout(SecretBackendType::Bitwarden);
        assert!(
            budget > std::time::Duration::from_secs(10),
            "10s is the budget that expired mid-write; got {budget:?}"
        );
    }

    /// The message has to state the budget that was applied. It used to say "10s"
    /// as a literal, which would start lying the moment the budget was no longer
    /// ten seconds — which is exactly what this release did.
    #[test]
    fn the_timeout_message_names_the_budget_that_was_applied() {
        let budget = vault_op_timeout(SecretBackendType::Bitwarden);
        let message = vault_op_timed_out("store", budget);

        assert!(message.contains("store"), "operation missing: {message}");
        assert!(
            message.contains(&budget.as_secs().to_string()),
            "budget missing: {message}"
        );
        assert!(
            !message.contains("10s"),
            "still reporting the old hardcoded budget: {message}"
        );
    }

    // ── read-only toggle ─────────────────────────────────────────────

    /// The direct-dispatch path (migrations, deletes, copies, transfers) must
    /// build CLI backends with the persisted read-only toggle, or those writes
    /// ignore read-only mode while the main save path honours it.
    #[test]
    fn single_backend_carries_the_read_only_toggle() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        for (backend_type, settings) in [
            (
                SecretBackendType::OnePassword,
                SecretSettings {
                    onepassword_read_only: true,
                    ..default_secret_settings(SecretBackendType::OnePassword)
                },
            ),
            (
                SecretBackendType::Passbolt,
                SecretSettings {
                    passbolt_read_only: true,
                    ..default_secret_settings(SecretBackendType::Passbolt)
                },
            ),
            (
                SecretBackendType::Pass,
                SecretSettings {
                    pass_read_only: true,
                    ..default_secret_settings(SecretBackendType::Pass)
                },
            ),
            (
                SecretBackendType::ProtonPass,
                SecretSettings {
                    proton_pass_read_only: true,
                    ..default_secret_settings(SecretBackendType::ProtonPass)
                },
            ),
        ] {
            let backend = build_single_backend(&settings, backend_type, &rt).unwrap();
            assert!(
                backend.is_read_only(),
                "{backend_type:?} lost its read-only toggle"
            );
        }
    }

    // ── generate_store_key ───────────────────────────────────────────

    #[test]
    fn store_key_libsecret_format() {
        let key = generate_store_key("My Server", "10.0.0.1", "ssh", SecretBackendType::LibSecret);
        assert_eq!(key, "My Server (ssh)");
    }

    #[test]
    fn store_key_libsecret_strips_slashes() {
        let key = generate_store_key(
            "Prod/Web-01",
            "10.0.0.1",
            "ssh",
            SecretBackendType::LibSecret,
        );
        assert_eq!(key, "Prod-Web-01 (ssh)");
    }

    #[test]
    fn store_key_bitwarden_format() {
        let key = generate_store_key("My Server", "10.0.0.1", "ssh", SecretBackendType::Bitwarden);
        assert_eq!(key, "rustconn/My Server");
    }

    #[test]
    fn store_key_empty_name_falls_back_to_host() {
        let key = generate_store_key("", "10.0.0.1", "rdp", SecretBackendType::Bitwarden);
        assert_eq!(key, "rustconn/10.0.0.1");
    }

    #[test]
    fn store_key_whitespace_name_falls_back_to_host() {
        let key = generate_store_key("   ", "10.0.0.1", "rdp", SecretBackendType::OnePassword);
        assert_eq!(key, "rustconn/10.0.0.1");
    }

    #[test]
    fn store_key_pass_format() {
        let key = generate_store_key("DB Server", "db.local", "ssh", SecretBackendType::Pass);
        assert_eq!(key, "rustconn/DB Server");
    }

    /// Issue #316, as the invariant that was missing.
    ///
    /// Nothing compared the key the GUI writes against the key the resolver
    /// reads, so the two drifted apart for exactly one case — a connection in no
    /// group — and every existing test used a grouped one. This asserts they are
    /// the same string, which is the only thing the Secret Service cares about:
    /// it matches attributes exactly, so a one-character difference is a miss.
    #[test]
    fn an_ungrouped_connection_is_stored_where_the_resolver_looks() {
        let conn = ssh_connection("admin", None);
        let ours = generate_store_key_for_connection(
            &conn.name,
            &conn.host,
            "ssh",
            SecretBackendType::LibSecret,
            conn.group_id,
            &[],
        );
        assert_eq!(ours, "RustConn/admin (ssh)");
        assert_eq!(
            ours,
            rustconn_core::secret::CredentialResolver::generate_keyring_key_with_hierarchy(
                &conn,
                &[]
            ),
            "the store key and the resolver's lookup key must be one string"
        );
    }

    #[test]
    fn a_grouped_connection_still_is() {
        // The case that worked, so the fix cannot have been a swap.
        let group = ConnectionGroup::new("oracle".to_string());
        let conn = ssh_connection("admin", Some(group.id));
        let groups = std::slice::from_ref(&group);
        let ours = generate_store_key_for_connection(
            &conn.name,
            &conn.host,
            "ssh",
            SecretBackendType::LibSecret,
            conn.group_id,
            groups,
        );
        assert_eq!(ours, "RustConn/oracle/admin (ssh)");
        assert_eq!(
            ours,
            rustconn_core::secret::CredentialResolver::generate_keyring_key_with_hierarchy(
                &conn, groups
            )
        );
    }

    /// The distinction the bug turned on, pinned so it cannot be "simplified".
    ///
    /// `Some("")` is an ungrouped connection and keeps the prefix; `None` is the
    /// pre-0.19.18 flat key and belongs to no connection. They are not
    /// interchangeable, and reading them as if they were is issue #316.
    #[test]
    fn an_empty_group_path_is_not_the_same_as_no_group_path() {
        let with_prefix = generate_store_key_with_group(
            "admin",
            "10.0.0.1",
            "ssh",
            SecretBackendType::LibSecret,
            Some(""),
        );
        let legacy = generate_store_key_with_group(
            "admin",
            "10.0.0.1",
            "ssh",
            SecretBackendType::LibSecret,
            None,
        );
        assert_eq!(with_prefix, "RustConn/admin (ssh)");
        assert_eq!(legacy, "admin (ssh)");
        assert_ne!(with_prefix, legacy);
    }

    /// Quick-connect keeps the flat key: it has no connection, so it has no group
    /// and no entry under a prefixed key either.
    #[test]
    fn a_connectionless_save_still_uses_the_flat_key() {
        let key = generate_store_key("admin", "10.0.0.1", "ssh", SecretBackendType::LibSecret);
        assert_eq!(key, "admin (ssh)");
    }

    /// On macOS the libsecret choice, a KeePass setting the vault falls back
    /// from and the Keychain itself all resolve to the Keychain backend.
    /// Building it opens no Keychain item.
    #[cfg(target_os = "macos")]
    #[test]
    fn keyring_shaped_backends_are_the_keychain_on_macos() {
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        for backend in [
            SecretBackendType::MacOsKeychain,
            SecretBackendType::LibSecret,
            SecretBackendType::KeePassXc,
            SecretBackendType::KdbxFile,
        ] {
            let settings = default_secret_settings(backend);
            let built = build_single_backend(&settings, backend, &rt)
                .expect("the Keychain backend needs no unlock to build");
            assert_eq!(built.backend_id(), "macos_keychain", "{backend:?}");
        }
    }

    #[test]
    fn store_key_macos_keychain_is_hierarchical_like_libsecret() {
        // The resolver reads the Keychain through the hierarchical keyring path,
        // so the store key must match it rather than the flat "rustconn/{name}".
        let key = generate_store_key_with_group(
            "admin",
            "10.0.0.1",
            "ssh",
            SecretBackendType::MacOsKeychain,
            Some("oracle"),
        );
        assert_eq!(key, "RustConn/oracle/admin (ssh)");
    }

    // ── vault_keys_for_connection ────────────────────────────────────

    fn ssh_connection(name: &str, group_id: Option<uuid::Uuid>) -> Connection {
        let mut conn = Connection::new(
            name.to_string(),
            "10.0.0.1".to_string(),
            22,
            rustconn_core::models::ProtocolConfig::Ssh(rustconn_core::models::SshConfig::default()),
        );
        conn.group_id = group_id;
        conn
    }

    #[test]
    fn keyring_keys_lead_with_the_group_scoped_key() {
        // Deleting by the flat key alone left the keyring item behind (#263),
        // because the item is stored under the group-scoped key (#264).
        let group = ConnectionGroup::new("oracle".to_string());
        let conn = ssh_connection("admin", Some(group.id));
        let keys = vault_keys_for_connection(
            std::slice::from_ref(&group),
            &conn,
            "ssh",
            SecretBackendType::LibSecret,
        );

        assert_eq!(
            keys.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
        assert!(
            keys.iter().any(|k| k == "admin (ssh)"),
            "legacy flat key must stay in the cleanup set: {keys:?}"
        );
        assert!(
            keys.iter().any(|k| *k == conn.id.to_string()),
            "UUID key must stay in the cleanup set: {keys:?}"
        );
    }

    #[test]
    fn keyring_keys_differ_between_groups_for_the_same_name() {
        // The collision from issue #264: two "admin" connections in different
        // groups must never share a primary key.
        let oracle = ConnectionGroup::new("oracle".to_string());
        let pve = ConnectionGroup::new("pve".to_string());
        let groups = vec![oracle.clone(), pve.clone()];

        let in_oracle = ssh_connection("admin", Some(oracle.id));
        let in_pve = ssh_connection("admin", Some(pve.id));

        let oracle_key =
            vault_keys_for_connection(&groups, &in_oracle, "ssh", SecretBackendType::LibSecret);
        let pve_key =
            vault_keys_for_connection(&groups, &in_pve, "ssh", SecretBackendType::LibSecret);

        assert_eq!(
            oracle_key.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
        assert_eq!(
            pve_key.first().map(String::as_str),
            Some("RustConn/pve/admin (ssh)")
        );
        assert_ne!(oracle_key.first(), pve_key.first());
    }

    #[test]
    fn flat_backend_keys_use_the_rustconn_prefix() {
        let conn = ssh_connection("admin", None);
        let keys = vault_keys_for_connection(&[], &conn, "ssh", SecretBackendType::Bitwarden);
        assert_eq!(keys.first().map(String::as_str), Some("rustconn/admin"));
    }

    #[test]
    fn stored_credentials_are_the_same_only_when_every_field_agrees() {
        use rustconn_core::models::Credentials;
        let base = Credentials::with_password("admin", "secret");
        assert!(same_stored_credentials(
            &base,
            &Credentials::with_password("admin", "secret")
        ));
        assert!(!same_stored_credentials(
            &base,
            &Credentials::with_password("admin", "other")
        ));
        assert!(!same_stored_credentials(
            &base,
            &Credentials::with_password("root", "secret")
        ));
    }

    // ── settings fixtures ────────────────────────────────────────────

    fn app_settings(backend: SecretBackendType) -> rustconn_core::config::AppSettings {
        rustconn_core::config::AppSettings {
            secrets: default_secret_settings(backend),
            ..Default::default()
        }
    }

    fn keepass_app_settings() -> rustconn_core::config::AppSettings {
        rustconn_core::config::AppSettings {
            secrets: SecretSettings {
                preferred_backend: SecretBackendType::KeePassXc,
                kdbx_enabled: true,
                kdbx_path: Some("/tmp/does-not-need-to-exist.kdbx".into()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    // ── credential transfer ──────────────────────────────────────────
    //
    // The transfer's correctness is entirely a claim about *agreement*: the key it
    // writes has to be the key the save path would have written and the resolver
    // will later look for. Nothing in the type system enforces that, so these
    // tests pin it per backend shape.

    /// A vault-backed connection, since the plan only includes those.
    fn vault_connection(name: &str, group_id: Option<uuid::Uuid>) -> Connection {
        let mut conn = ssh_connection(name, group_id);
        conn.password_source = rustconn_core::models::PasswordSource::Vault;
        conn
    }

    #[test]
    fn an_old_key_is_in_use_when_any_key_of_another_connection_matches() {
        let old = vec!["rustconn/web".to_string(), "rustconn/legacy".to_string()];
        let others = vec![vec![
            "rustconn/db".to_string(),
            "rustconn/legacy".to_string(),
        ]];
        assert_eq!(keys_used_by_others(&old, &others), vec!["rustconn/legacy"]);
        assert!(keys_used_by_others(&old, &[]).is_empty());
        assert!(keys_used_by_others(&old, &[vec!["rustconn/x".to_string()]]).is_empty());
    }

    // ── Trash guard: a live twin keeps the shared entry ──────────────
    //
    // Group Sync recreates a connection it cannot match and trashes the old
    // copy, so the Trash can hold a predecessor with the name, the group and
    // the protocol of a live connection — everything a vault key is built
    // from. Deleting the predecessor's credential deleted the live password.

    #[test]
    fn a_trashed_twin_of_a_live_connection_keeps_its_keyring_entry() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let group = ConnectionGroup::new("production-servers".to_string());
        let groups = std::slice::from_ref(&group);
        let trashed = vault_connection("bastion", Some(group.id));
        let live = vec![vault_connection("bastion", Some(group.id))];

        let twin = live_connection_sharing_vault_key(&settings, groups, &trashed, &live);
        assert_eq!(twin.map(|c| c.id), Some(live[0].id));
    }

    #[test]
    fn a_trashed_connection_with_a_key_of_its_own_is_deleted() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let prod = ConnectionGroup::new("Prod".to_string());
        let staging = ConnectionGroup::new("Staging".to_string());
        let groups = vec![prod.clone(), staging.clone()];
        let trashed = vault_connection("web", Some(prod.id));
        // The same name in another group, another name in the same group:
        // neither shares the group-scoped keyring key.
        let live = vec![
            vault_connection("web", Some(staging.id)),
            vault_connection("db", Some(prod.id)),
        ];

        let twin = live_connection_sharing_vault_key(&settings, &groups, &trashed, &live);
        assert!(twin.is_none());
    }

    #[test]
    fn a_trashed_twin_keeps_its_keepass_entry() {
        let settings = keepass_app_settings();
        let group = ConnectionGroup::new("production-servers".to_string());
        let groups = std::slice::from_ref(&group);
        let trashed = vault_connection("bastion", Some(group.id));
        let twin = vault_connection("bastion", Some(group.id));
        let mut over_rdp = vault_connection("bastion", Some(group.id));
        over_rdp.protocol_config =
            rustconn_core::models::ProtocolConfig::Rdp(rustconn_core::models::RdpConfig::default());

        // The entry the delete removes is the one the twin resolves to.
        assert_eq!(
            kdbx_connection_entry(groups, &trashed, "ssh"),
            "RustConn/production-servers/bastion (ssh)"
        );
        let live = std::slice::from_ref(&twin);
        assert!(live_connection_sharing_vault_key(&settings, groups, &trashed, live).is_some());

        // Another protocol is another entry ("… (rdp)"), so nothing is kept.
        let live = std::slice::from_ref(&over_rdp);
        assert!(live_connection_sharing_vault_key(&settings, groups, &trashed, live).is_none());
    }

    /// Bitwarden and the other flat backends key on the name alone, so a
    /// same-named live connection in any group resolves to the trashed one's
    /// entry.
    #[test]
    fn a_flat_key_is_shared_across_groups() {
        let settings = app_settings(SecretBackendType::Bitwarden);
        let prod = ConnectionGroup::new("Prod".to_string());
        let staging = ConnectionGroup::new("Staging".to_string());
        let groups = vec![prod.clone(), staging.clone()];
        let trashed = vault_connection("web", Some(prod.id));
        let live = vec![vault_connection("web", Some(staging.id))];

        let twin = live_connection_sharing_vault_key(&settings, &groups, &trashed, &live);
        assert!(twin.is_some());
    }

    /// A live connection reading an entry chosen in the vault may be reading
    /// the trashed one's own entry (its id is opaque), so the Trash keeps it,
    /// unless the chosen entry is provably in another store.
    #[test]
    fn a_chosen_entry_in_the_same_store_keeps_the_trashed_entry() {
        use rustconn_core::config::SecretBackendProfile;
        let mut settings = app_settings(SecretBackendType::Bitwarden);
        let trashed = vault_connection("web", None);
        let mut chooser = vault_connection("db", None);
        chooser.vault_entry = Some(rustconn_core::models::VaultEntryRef {
            id: "0f1e2d3c".into(),
            name: "RustConn: rustconn/web".into(),
        });
        let live = std::slice::from_ref(&chooser);
        let twin = live_connection_sharing_vault_key(&settings, &[], &trashed, live);
        assert_eq!(twin.map(|c| c.id), Some(chooser.id));

        // The switch off: the connection reads RustConn's own entry again.
        let mut own = chooser.clone();
        own.vault_entry_off = true;
        let live = std::slice::from_ref(&own);
        assert!(live_connection_sharing_vault_key(&settings, &[], &trashed, live).is_none());

        // A chosen entry in a backend of another type is another store.
        let profile = SecretBackendProfile::new(
            "keyring".into(),
            SecretBackendType::LibSecret,
            std::path::Path::new("/unused"),
        );
        chooser.secret_backend = Some(profile.id);
        settings.secrets.backend_profiles.push(profile);
        let live = std::slice::from_ref(&chooser);
        assert!(live_connection_sharing_vault_key(&settings, &[], &trashed, live).is_none());
    }

    /// Two `web` connections in different groups share `rustconn/web` on a
    /// flat backend. Renaming one copies the password to its new key and
    /// leaves the shared key to the other; with no other owner it moves.
    #[test]
    fn a_rename_keeps_a_flat_key_another_connection_uses() {
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("store"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let groups = [
            ConnectionGroup::new("Prod".into()),
            ConnectionGroup::new("Test".into()),
        ];
        let prod = vault_connection("web", Some(groups[0].id));
        let test = vault_connection("web", Some(groups[1].id));
        let shared = import_store_key(&groups, &prod, kind).unwrap();
        assert_eq!(import_store_key(&groups, &test, kind), Some(shared.clone()));
        let creds = Credentials::with_password("test", "shared");
        dispatch_vault_op(&settings.secrets, &shared, VaultOp::Store(&creds)).unwrap();
        let mut renamed = prod.clone();
        renamed.name = "web2".into();
        let new_key = import_store_key(&groups, &renamed, kind).unwrap();
        let read =
            |key: &str| dispatch_vault_op(&settings.secrets, key, VaultOp::Retrieve).unwrap();

        // The editor's cleanup after a typed password checks the same thing.
        let live = [renamed.clone(), test.clone()];
        assert!(previous_password(&settings, &groups, &prod, &renamed, &live).is_none());
        assert!(previous_password(&settings, &groups, &prod, &renamed, &live[..1]).is_some());

        rename_vault_credential(&settings, &groups, &renamed, "web", "ssh", &live).unwrap();
        assert_eq!(read(&new_key), Some(creds.clone()));
        assert_eq!(read(&shared), Some(creds.clone()), "the other web keeps it");

        dispatch_vault_op(&settings.secrets, &new_key, VaultOp::Delete).unwrap();
        rename_vault_credential(&settings, &groups, &renamed, "web", "ssh", &live[..1]).unwrap();
        assert_eq!(read(&new_key), Some(creds));
        assert_eq!(read(&shared), None, "no other owner: the password moved");
    }

    /// A rename of a connection with a backend profile of its own migrates
    /// inside that profile (Simple Sync passes the merged copy, A1-F1), from
    /// the application's settings as they are (not narrowed twice).
    #[test]
    fn a_rename_moves_the_password_inside_the_connections_profile() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("default"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let mut profile = SecretBackendProfile::new("work".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("work"));
        profile.settings.portable_passphrase = Some("synthetic".into());
        let mut conn = vault_connection("web", None);
        conn.secret_backend = Some(profile.id);
        let store = profile.settings.clone();
        settings.secrets.backend_profiles.push(profile);
        let old_key = import_store_key(&[], &conn, kind).unwrap();
        let creds = Credentials::with_password("test", "work");
        dispatch_vault_op(&store, &old_key, VaultOp::Store(&creds)).unwrap();
        let mut renamed = conn.clone();
        renamed.name = "web2".into();
        let new_key = import_store_key(&[], &renamed, kind).unwrap();

        let live = std::slice::from_ref(&renamed);
        rename_vault_credential(&settings, &[], &renamed, "web", "ssh", live).unwrap();
        let read = |key: &str| dispatch_vault_op(&store, key, VaultOp::Retrieve).unwrap();
        assert_eq!(read(&new_key), Some(creds));
        assert_eq!(read(&old_key), None);
        assert_eq!(
            dispatch_vault_op(&settings.secrets, &new_key, VaultOp::Retrieve).unwrap(),
            None,
            "nothing lands in the default backend"
        );
    }

    /// The editor drops a cross-profile copy only when the connection's
    /// password moved meanwhile, not for any change to it.
    #[test]
    fn only_a_moved_password_changes_the_password_address() {
        let settings = app_settings(SecretBackendType::Bitwarden);
        let old = vault_connection("web", None);
        let mut connected = old.clone();
        connected.last_connected = Some(chrono::Utc::now());
        assert!(same_password_address(&settings, &[], &connected, &old));
        let mut renamed = old.clone();
        renamed.name = "web2".into();
        assert!(!same_password_address(&settings, &[], &renamed, &old));
        let mut prompted = old.clone();
        prompted.password_source = rustconn_core::models::PasswordSource::Prompt;
        assert!(!same_password_address(&settings, &[], &prompted, &old));
        let mut other_profile = old.clone();
        other_profile.secret_backend = Some(uuid::Uuid::new_v4());
        assert!(!same_password_address(&settings, &[], &other_profile, &old));
    }

    /// A connection never protects itself: a caller that passes every
    /// connection, the trashed one included, still gets the entry deleted.
    #[test]
    fn a_trashed_connection_is_not_its_own_twin() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let trashed = vault_connection("web", None);
        let live = std::slice::from_ref(&trashed);
        assert!(live_connection_sharing_vault_key(&settings, &[], &trashed, live).is_none());
    }

    // ── P1: global secret cache ───────────────────────────────────────────

    #[test]
    fn an_unknown_global_secret_is_a_miss() {
        // SHALL CONTINUE TO: a name never resolved (a vault miss is not cached)
        // reads as absent, so the next connect re-queries the vault.
        assert!(cached_global_secret("p1_never_stored_var_xyz").is_none());
    }

    /// Store → hit → invalidate → miss, as one serial test because the cache is
    /// a process-global static: splitting these across parallel tests would let
    /// one test's `invalidate_global_secret_cache` (which clears the whole map)
    /// race another's stored key.
    #[test]
    fn store_hit_then_invalidate_is_a_miss() {
        let _guard = cache_lock();
        let name = "p1_cache_lifecycle_var";
        let secret = zeroize::Zeroizing::new("top-secret-value".to_string());

        store_global_secret(name, &secret);
        let got = cached_global_secret(name).expect("a freshly stored secret is a cache hit");
        assert_eq!(*got, *secret);

        invalidate_global_secret_cache();
        assert!(
            cached_global_secret(name).is_none(),
            "invalidation must clear the cached secret so an edited value is not served stale"
        );
    }

    // ── R1.0 golden keys (`.agents/tasks/0.28.0/r1-vault-planners-plan.md`) ──
    //
    // `rustconn-cli/src/commands/secret.rs` holds the same fixture and the same
    // expected lines in `vault_key_golden_tests`; when one side changes, the
    // other must change with it, byte for byte.

    fn golden_fixture() -> (Vec<ConnectionGroup>, Vec<Connection>) {
        let fixed = uuid::Uuid::from_u128;
        let mut prod = ConnectionGroup::new("Prod".to_string());
        prod.id = fixed(1);
        let mut db_group = ConnectionGroup::with_parent("DB".to_string(), prod.id);
        db_group.id = fixed(2);
        let mut db = Connection::new_ssh("db".to_string(), "10.0.0.5".to_string(), 22);
        db.id = fixed(3);
        db.group_id = Some(db_group.id);
        let mut web = Connection::new_rdp("web".to_string(), "10.0.0.6".to_string(), 3389);
        web.id = fixed(4);
        (vec![prod, db_group], vec![db, web])
    }

    fn golden_settings(backend: SecretBackendType) -> rustconn_core::config::AppSettings {
        if backend == SecretBackendType::KdbxFile {
            rustconn_core::config::AppSettings {
                secrets: SecretSettings {
                    preferred_backend: backend,
                    kdbx_enabled: true,
                    kdbx_path: Some("/tmp/does-not-need-to-exist.kdbx".into()),
                    ..Default::default()
                },
                ..Default::default()
            }
        } else {
            app_settings(backend)
        }
    }

    /// The key a connection is stored under, the way the save path derives it.
    fn golden_key(
        settings: &rustconn_core::config::AppSettings,
        conn: &Connection,
        groups: &[ConnectionGroup],
    ) -> String {
        let protocol = conn.protocol_config.protocol_type().as_str().to_lowercase();
        if settings.secrets.kdbx_enabled {
            let base = rustconn_core::secret::KeePassHierarchy::build_entry_path(conn, groups);
            format!("{base} ({protocol})")
        } else {
            let backend = select_backend_for_load(&settings.secrets);
            vault_keys_for_connection(groups, conn, &protocol, backend)
                .into_iter()
                .next()
                .unwrap()
        }
    }

    fn golden_lines() -> Vec<String> {
        let (groups, conns) = golden_fixture();
        let mut out = Vec::new();
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::Bitwarden,
            SecretBackendType::KdbxFile,
        ] {
            let settings = golden_settings(backend);
            for conn in &conns {
                out.push(format!(
                    "{backend:?} {}: {}",
                    conn.name,
                    golden_key(&settings, conn, &groups)
                ));
            }
            let mut renamed_group = groups.clone();
            renamed_group[1].name = "Data".to_string();
            let mut moved = conns[0].clone();
            moved.group_id = Some(groups[0].id);
            let mut renamed = conns[0].clone();
            renamed.name = "dba".to_string();
            let edits = [
                ("group renamed", renamed_group, conns[0].clone()),
                ("connection moved", groups.clone(), moved),
                ("connection renamed", groups.clone(), renamed),
            ];
            for (label, new_groups, new_conn) in edits {
                let line = match plan_vault_key_migration(
                    &settings,
                    &groups,
                    &new_groups,
                    &conns[0],
                    &new_conn,
                ) {
                    Some(plan) => format!(
                        "{backend:?} {label}: {} -> {}",
                        plan.old_keys[0], plan.new_key
                    ),
                    None => format!("{backend:?} {label}: unchanged"),
                };
                out.push(line);
            }
        }
        out
    }

    const PINNED: [&str; 20] = [
        "LibSecret db: RustConn/Prod/DB/db (ssh)",
        "LibSecret web: RustConn/web (rdp)",
        "LibSecret group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "LibSecret connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "LibSecret connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
        "MacOsKeychain db: RustConn/Prod/DB/db (ssh)",
        "MacOsKeychain web: RustConn/web (rdp)",
        "MacOsKeychain group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "MacOsKeychain connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "MacOsKeychain connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
        "Bitwarden db: rustconn/db",
        "Bitwarden web: rustconn/web",
        "Bitwarden group renamed: unchanged",
        "Bitwarden connection moved: unchanged",
        "Bitwarden connection renamed: rustconn/db -> rustconn/dba",
        "KdbxFile db: RustConn/Prod/DB/db (ssh)",
        "KdbxFile web: RustConn/web (rdp)",
        "KdbxFile group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "KdbxFile connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "KdbxFile connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
    ];

    #[test]
    fn vault_key_planners_match_the_pinned_fixture() {
        assert_eq!(golden_lines(), PINNED);
    }

    /// A background sync is tracked per account: a second read of the same
    /// account starts none, another account's read starts its own. Each
    /// account has its own lock, so one's sync holds up no other.
    #[test]
    fn background_syncs_are_per_account() {
        let home = std::path::Path::new("/nonexistent/rustconn-test/refresh-home");
        let work = std::path::Path::new("/nonexistent/rustconn-test/refresh-work");
        assert!(super::start_refresh(Some(home)));
        assert!(!super::start_refresh(Some(home)), "one sync per account");
        assert!(
            super::start_refresh(Some(work)),
            "another account starts its own"
        );
        super::end_refresh(Some(home));
        assert!(
            super::start_refresh(Some(home)),
            "a finished sync can run again"
        );
        super::end_refresh(Some(home));
        super::end_refresh(Some(work));

        let home_lock = super::bitwarden_account_lock(Some(home));
        let _held = home_lock.lock().expect("home lock");
        assert!(
            super::bitwarden_account_lock(Some(work)).try_lock().is_ok(),
            "a held account lock leaves the other accounts free"
        );
        assert!(
            std::sync::Arc::ptr_eq(&home_lock, &super::bitwarden_account_lock(Some(home))),
            "an account always gets the same lock"
        );
    }

    #[test]
    fn an_edit_to_or_from_an_existing_entry_moves_no_password() {
        let own = Connection::new_ssh("pve".to_string(), "10.0.0.2".to_string(), 22);
        let mut entry = own.clone();
        entry.vault_entry = Some(rustconn_core::models::VaultEntryRef {
            id: "a34d".to_string(),
            name: "Login".to_string(),
        });
        assert!(edit_moves_own_password(&own, &own));
        assert!(!edit_moves_own_password(&own, &entry));
        assert!(!edit_moves_own_password(&entry, &own));
        assert!(!edit_moves_own_password(&entry, &entry));
    }
}
