//! macOS Keychain backend for credential storage
//!
//! This module implements credential storage using the macOS Security framework
//! (Keychain Services). It provides native integration with the system keychain
//! on macOS, replacing `libsecret`/`secret-tool` which are unavailable on macOS.
//!
//! Uses the `security-framework` crate for safe Rust bindings to Security.framework.

/// `errSecItemNotFound`: the Keychain has no item for the service/account.
#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

/// Whether a Security.framework error means "no such item".
///
/// Matched on the status code, not the message: macOS words it "The specified
/// item could not be found in the keychain.", which carries neither the code
/// nor "not found", so the old text match treated every missing field as a
/// hard error and a connection with no domain could not read its password.
#[cfg(target_os = "macos")]
fn is_item_not_found(error: security_framework::base::Error) -> bool {
    error.code() == ERR_SEC_ITEM_NOT_FOUND
}

#[cfg(target_os = "macos")]
mod inner {
    use async_trait::async_trait;
    use secrecy::SecretString;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    use zeroize::Zeroizing;

    use super::super::backend::SecretBackend;
    use crate::error::{SecretError, SecretResult};
    use crate::models::Credentials;

    /// Service name used for all Keychain entries
    const SERVICE_NAME: &str = "rustconn";

    /// macOS Keychain backend
    ///
    /// Stores credentials in the user's default Keychain using the
    /// Security.framework generic password API. Each credential field
    /// (username, password, domain) is stored as a separate Keychain item
    /// with a composite account name. An SSH key passphrase item an earlier
    /// release stored is never read, rewritten or deleted.
    pub struct MacOsKeychainBackend;

    impl std::fmt::Debug for MacOsKeychainBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("MacOsKeychainBackend").finish()
        }
    }

    impl Default for MacOsKeychainBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl MacOsKeychainBackend {
        /// Creates a new macOS Keychain backend
        #[must_use]
        pub const fn new() -> Self {
            Self
        }

        /// Builds the account name for a Keychain item
        ///
        /// Format: `{connection_id}/{field}`
        fn account_name(connection_id: &str, field: &str) -> String {
            format!("{connection_id}/{field}")
        }

        /// Stores a single value in the Keychain under `service`
        ///
        /// `service` is [`SERVICE_NAME`] everywhere but in the opt-in tests,
        /// which use a throwaway one so they never touch a real item.
        fn store_field(
            service: &str,
            connection_id: &str,
            field: &str,
            value: &str,
        ) -> SecretResult<()> {
            let account = Self::account_name(connection_id, field);
            set_generic_password(service, &account, value.as_bytes()).map_err(|e| {
                SecretError::StoreFailed(format!("Keychain store failed for {field}: {e}"))
            })
        }

        /// Retrieves a single value from the Keychain
        fn retrieve_field(
            service: &str,
            connection_id: &str,
            field: &str,
        ) -> SecretResult<Option<String>> {
            let account = Self::account_name(connection_id, field);
            match get_generic_password(service, &account) {
                Ok(bytes) => {
                    // `from_utf8` reuses the buffer on success; on success the
                    // decoded value is moved by the caller into a `SecretString`
                    // (zeroized on drop). On failure the raw bytes may still hold
                    // password material, so zeroize them before returning.
                    let value = match String::from_utf8(bytes) {
                        Ok(value) => value,
                        Err(e) => {
                            // Wipe the raw bytes (may hold password material)
                            // before returning — `Zeroizing` zeroizes on drop.
                            drop(Zeroizing::new(e.into_bytes()));
                            return Err(SecretError::LibSecret(format!(
                                "Keychain value is not valid UTF-8 for {field}"
                            )));
                        }
                    };
                    if value.is_empty() {
                        Ok(None)
                    } else {
                        Ok(Some(value))
                    }
                }
                Err(e) => {
                    if super::is_item_not_found(e) {
                        Ok(None)
                    } else {
                        Err(SecretError::LibSecret(format!(
                            "Keychain lookup failed for {field}: {e}"
                        )))
                    }
                }
            }
        }

        /// Deletes a single value from the Keychain
        fn delete_field(service: &str, connection_id: &str, field: &str) -> SecretResult<()> {
            let account = Self::account_name(connection_id, field);
            match delete_generic_password(service, &account) {
                Ok(()) => Ok(()),
                Err(e) => {
                    // Ignore "not found" errors during deletion
                    if super::is_item_not_found(e) {
                        Ok(())
                    } else {
                        Err(SecretError::DeleteFailed(format!(
                            "Keychain delete failed for {field}: {e}"
                        )))
                    }
                }
            }
        }

        /// Stores the fields `credentials` carries under `connection_id`.
        fn store_credentials(
            service: &str,
            connection_id: &str,
            credentials: &Credentials,
        ) -> SecretResult<()> {
            if let Some(ref username) = credentials.username {
                Self::store_field(service, connection_id, "username", username)?;
            }
            if let Some(password) = credentials.expose_password() {
                Self::store_field(service, connection_id, "password", password)?;
            }
            if let Some(ref domain) = credentials.domain {
                Self::store_field(service, connection_id, "domain", domain)?;
            }
            Ok(())
        }

        /// Whether a password item exists, found by its attributes only.
        ///
        /// Reading an item's data is what can make the Keychain ask the user;
        /// asking for attributes, with items that need authentication
        /// skipped, does not.
        fn has_password_item(service: &str, connection_id: &str) -> SecretResult<Option<bool>> {
            use security_framework::item::{ItemClass, ItemSearchOptions, Limit};

            let account = Self::account_name(connection_id, "password");
            let found = ItemSearchOptions::new()
                .class(ItemClass::generic_password())
                .service(service)
                .account(&account)
                .load_attributes(true)
                .skip_authenticated_items(true)
                .limit(Limit::Max(1))
                .search();
            match found {
                Ok(items) => Ok(Some(!items.is_empty())),
                Err(e) if super::is_item_not_found(e) => Ok(Some(false)),
                Err(e) => Err(SecretError::RetrieveFailed(format!(
                    "Keychain search failed: {e}"
                ))),
            }
        }

        /// Reads the username, password and domain of `connection_id`;
        /// `None` when none of the three is stored.
        fn read_credentials(
            service: &str,
            connection_id: &str,
        ) -> SecretResult<Option<Credentials>> {
            let username = Self::retrieve_field(service, connection_id, "username")?;
            let password = Self::retrieve_field(service, connection_id, "password")?;
            let domain = Self::retrieve_field(service, connection_id, "domain")?;
            // A key passphrase an earlier release stored is not read: SSH
            // login must not depend on the vault.

            if username.is_none() && password.is_none() && domain.is_none() {
                return Ok(None);
            }

            Ok(Some(Credentials {
                username,
                password: password.map(SecretString::from),
                domain,
            }))
        }

        /// Deletes the username, password and domain of `connection_id`.
        ///
        /// Individual errors are ignored (fields might not exist). A
        /// `key_passphrase` item an earlier release stored is left alone: a
        /// rename or move is retrieve + store + delete, so deleting it here
        /// would destroy the only copy.
        fn delete_credentials(service: &str, connection_id: &str) {
            let _ = Self::delete_field(service, connection_id, "username");
            let _ = Self::delete_field(service, connection_id, "password");
            let _ = Self::delete_field(service, connection_id, "domain");
        }
    }

    #[async_trait]
    impl SecretBackend for MacOsKeychainBackend {
        async fn store(&self, connection_id: &str, credentials: &Credentials) -> SecretResult<()> {
            let conn_id = connection_id.to_string();
            let creds = credentials.clone();

            tokio::task::spawn_blocking(move || {
                Self::store_credentials(SERVICE_NAME, &conn_id, &creds)
            })
            .await
            .map_err(|e| SecretError::LibSecret(format!("Keychain task panicked: {e}")))?
        }

        /// Looks the password item up by its attributes only, so it never
        /// asks the user for anything.
        async fn has_password(&self, connection_id: &str) -> SecretResult<Option<bool>> {
            let conn_id = connection_id.to_string();
            tokio::task::spawn_blocking(move || Self::has_password_item(SERVICE_NAME, &conn_id))
                .await
                .map_err(|e| SecretError::LibSecret(format!("Keychain task panicked: {e}")))?
        }

        async fn retrieve(&self, connection_id: &str) -> SecretResult<Option<Credentials>> {
            let conn_id = connection_id.to_string();

            tokio::task::spawn_blocking(move || Self::read_credentials(SERVICE_NAME, &conn_id))
                .await
                .map_err(|e| SecretError::LibSecret(format!("Keychain task panicked: {e}")))?
        }

        async fn delete(&self, connection_id: &str) -> SecretResult<()> {
            let conn_id = connection_id.to_string();

            tokio::task::spawn_blocking(move || {
                Self::delete_credentials(SERVICE_NAME, &conn_id);
                Ok(())
            })
            .await
            .map_err(|e| SecretError::LibSecret(format!("Keychain task panicked: {e}")))?
        }

        async fn is_available(&self) -> bool {
            // macOS Keychain is always available on macOS
            true
        }

        fn backend_id(&self) -> &'static str {
            "macos_keychain"
        }

        fn display_name(&self) -> &'static str {
            "macOS Keychain"
        }
    }

    #[cfg(test)]
    mod debug_tests {
        use super::*;

        #[test]
        fn debug_does_not_leak_secret() {
            // MacOsKeychainBackend is a unit struct — no in-process secrets.
            // Sentinel test guards against future field additions.
            let backend = MacOsKeychainBackend::new();
            let rendered = format!("{backend:?}");
            assert_eq!(rendered, "MacOsKeychainBackend");
        }
    }

    /// The Keychain item a connection's credential is written to, built from
    /// the vault key without touching the Keychain.
    #[cfg(test)]
    mod key_shape_tests {
        use super::*;
        use crate::config::SecretBackendType;
        use crate::models::{Connection, ConnectionGroup};
        use crate::secret::BackendAvailability;
        use crate::secret::vault_keys;

        fn db_in(group: Option<&ConnectionGroup>, name: &str) -> Connection {
            let mut conn = Connection::new_ssh(name.to_string(), "10.0.0.1".to_string(), 22);
            conn.group_id = group.map(|g| g.id);
            conn
        }

        /// One account per field, `{vault key}/{field}`, under service
        /// `rustconn`; the vault key is the hierarchical keyring key, the
        /// same one libsecret uses, so a configuration carried over from
        /// Linux addresses the same items.
        #[test]
        fn a_grouped_connection_is_stored_under_its_hierarchical_key() {
            let prod = ConnectionGroup::new("Prod".to_string());
            let groups = [prod.clone()];
            let conn = db_in(Some(&prod), "db");
            let key = vault_keys(&conn, &groups, SecretBackendType::MacOsKeychain).primary;
            assert_eq!(key, "RustConn/Prod/db (ssh)");
            assert_eq!(
                key,
                vault_keys(&conn, &groups, SecretBackendType::LibSecret).primary
            );
            assert_eq!(
                MacOsKeychainBackend::account_name(&key, "password"),
                "RustConn/Prod/db (ssh)/password"
            );
            assert_eq!(SERVICE_NAME, "rustconn");
        }

        /// A nested group is a path, an ungrouped connection keeps the
        /// `RustConn/` prefix (issue #316), and a `/` in the name becomes `-`
        /// so it cannot pose as a group.
        #[test]
        fn nesting_no_group_and_a_slash_in_the_name() {
            let prod = ConnectionGroup::new("Prod".to_string());
            let mut web = ConnectionGroup::new("Web".to_string());
            web.parent_id = Some(prod.id);
            let groups = [prod, web.clone()];
            let keychain = SecretBackendType::MacOsKeychain;
            assert_eq!(
                vault_keys(&db_in(Some(&web), "db"), &groups, keychain).primary,
                "RustConn/Prod/Web/db (ssh)"
            );
            assert_eq!(
                vault_keys(&db_in(None, "db"), &groups, keychain).primary,
                "RustConn/db (ssh)"
            );
            assert_eq!(
                vault_keys(&db_in(Some(&web), "a/b"), &groups, keychain).primary,
                "RustConn/Prod/Web/a-b (ssh)"
            );
        }

        /// Identity and availability need no Keychain access: availability is
        /// what `secret status` and Settings ▸ Secrets show.
        #[tokio::test]
        async fn identity_and_availability_touch_no_item() {
            let backend = MacOsKeychainBackend::new();
            assert_eq!(backend.backend_id(), "macos_keychain");
            assert_eq!(backend.display_name(), "macOS Keychain");
            assert!(backend.is_available().await);
            assert!(matches!(
                backend.availability().await,
                BackendAvailability::Available
            ));
        }
    }

    /// Round trips through the user's login Keychain.
    ///
    /// Ignored by default: they need an unlocked login Keychain in a logged-in
    /// macOS session, and a locked one shows an unlock dialog that blocks the
    /// test until someone answers. They never read or write a real RustConn
    /// item: every test uses a service of its own,
    /// `rustconn-test-<pid>-<nanos>-<test>`, and deletes what it wrote when it
    /// ends, also on failure. Run them by hand, one at a time:
    ///
    /// ```text
    /// PATH="$HOME/.cargo/bin:$PATH" cargo test -p rustconn-core \
    ///     --features system-keyring --lib login_keychain_tests -- \
    ///     --ignored --test-threads=1
    /// ```
    ///
    /// Leftovers, if a run was killed: `security find-generic-password -s
    /// <service>` lists them and `security delete-generic-password -s
    /// <service> -a <account>` removes one.
    #[cfg(test)]
    mod login_keychain_tests {
        use secrecy::ExposeSecret;

        use super::*;

        /// A service name no real item uses, and the accounts to delete from
        /// it when the test ends.
        struct ThrowawayService {
            service: String,
            ids: Vec<String>,
        }

        impl ThrowawayService {
            fn new(test: &str) -> Self {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.subsec_nanos());
                Self {
                    service: format!("rustconn-test-{}-{nanos}-{test}", std::process::id()),
                    ids: Vec::new(),
                }
            }

            /// Registers `id` for cleanup and returns it.
            fn id(&mut self, id: &str) -> String {
                self.ids.push(id.to_string());
                id.to_string()
            }
        }

        impl Drop for ThrowawayService {
            fn drop(&mut self) {
                for id in &self.ids {
                    MacOsKeychainBackend::delete_credentials(&self.service, id);
                    let _ = MacOsKeychainBackend::delete_field(&self.service, id, "key_passphrase");
                }
            }
        }

        fn password_only(password: &str) -> Credentials {
            Credentials {
                username: None,
                password: Some(SecretString::from(password.to_string())),
                domain: None,
            }
        }

        fn read_password(service: &str, id: &str) -> Option<String> {
            MacOsKeychainBackend::read_credentials(service, id)
                .expect("read")
                .and_then(|c| c.password.map(|p| p.expose_secret().to_string()))
        }

        /// Store, find without reading, read, delete, and find nothing.
        #[test]
        #[ignore = "writes a throwaway item to the login Keychain; needs an unlocked login Keychain"]
        fn store_find_read_delete() {
            let mut scratch = ThrowawayService::new("round-trip");
            let id = scratch.id("RustConn/Prod/db (ssh)");
            let service = scratch.service.clone();
            let creds = Credentials {
                username: Some("alice".to_string()),
                password: Some(SecretString::from("not-a-real-password".to_string())),
                domain: None,
            };
            MacOsKeychainBackend::store_credentials(&service, &id, &creds).expect("store");
            assert_eq!(
                MacOsKeychainBackend::has_password_item(&service, &id).expect("search"),
                Some(true)
            );
            let read = MacOsKeychainBackend::read_credentials(&service, &id)
                .expect("read")
                .expect("stored credentials are found");
            assert_eq!(read.username.as_deref(), Some("alice"));
            assert_eq!(
                read.password.as_ref().map(ExposeSecret::expose_secret),
                Some("not-a-real-password")
            );
            assert_eq!(read.domain, None);

            MacOsKeychainBackend::delete_credentials(&service, &id);
            assert_eq!(
                MacOsKeychainBackend::has_password_item(&service, &id).expect("search"),
                Some(false)
            );
            assert!(
                MacOsKeychainBackend::read_credentials(&service, &id)
                    .expect("a missing item is not an error")
                    .is_none()
            );
            // Deleting what is gone is not an error either.
            MacOsKeychainBackend::delete_field(&service, &id, "password")
                .expect("errSecItemNotFound on delete is ignored");
        }

        /// One field stored is enough to read credentials back; the missing
        /// ones are `None`, not an error (the 0.28 text match failed here).
        #[test]
        #[ignore = "writes a throwaway item to the login Keychain; needs an unlocked login Keychain"]
        fn a_single_stored_field_reads_back_with_the_rest_absent() {
            let mut scratch = ThrowawayService::new("one-field");
            let id = scratch.id("RustConn/win (rdp)");
            let service = scratch.service.clone();
            let creds = Credentials {
                username: None,
                password: None,
                domain: Some("CORP".to_string()),
            };
            MacOsKeychainBackend::store_credentials(&service, &id, &creds).expect("store");
            let read = MacOsKeychainBackend::read_credentials(&service, &id)
                .expect("read")
                .expect("a domain alone is credentials");
            assert_eq!(read.domain.as_deref(), Some("CORP"));
            assert!(read.username.is_none() && read.password.is_none());
            assert_eq!(
                MacOsKeychainBackend::has_password_item(&service, &id).expect("search"),
                Some(false)
            );
        }

        /// Delete leaves an earlier release's `key_passphrase` item: a rename
        /// is retrieve + store + delete, and it holds the only copy.
        #[test]
        #[ignore = "writes a throwaway item to the login Keychain; needs an unlocked login Keychain"]
        fn delete_keeps_an_old_key_passphrase_item() {
            let mut scratch = ThrowawayService::new("passphrase");
            let id = scratch.id("RustConn/db (ssh)");
            let service = scratch.service.clone();
            MacOsKeychainBackend::store_field(&service, &id, "key_passphrase", "old-passphrase")
                .expect("store passphrase");
            MacOsKeychainBackend::store_credentials(&service, &id, &password_only("pw"))
                .expect("store");
            MacOsKeychainBackend::delete_credentials(&service, &id);
            assert!(read_password(&service, &id).is_none());
            assert_eq!(
                MacOsKeychainBackend::retrieve_field(&service, &id, "key_passphrase")
                    .expect("read passphrase")
                    .as_deref(),
                Some("old-passphrase")
            );
        }

        /// The import collision rule (`vault_key_owner`) compares vault keys
        /// byte for byte, so `Prod/db` and `Prod/DB` do not collide there.
        /// The Keychain must agree, or storing one would replace the other.
        #[test]
        #[ignore = "writes a throwaway item to the login Keychain; needs an unlocked login Keychain"]
        fn accounts_that_differ_only_in_case_are_separate_items() {
            let mut scratch = ThrowawayService::new("case");
            let lower = scratch.id("RustConn/Prod/db (ssh)");
            let upper = scratch.id("RustConn/Prod/DB (ssh)");
            let service = scratch.service.clone();
            MacOsKeychainBackend::store_credentials(&service, &lower, &password_only("lower"))
                .expect("store lower");
            MacOsKeychainBackend::store_credentials(&service, &upper, &password_only("upper"))
                .expect("store upper");
            assert_eq!(read_password(&service, &lower).as_deref(), Some("lower"));
            assert_eq!(read_password(&service, &upper).as_deref(), Some("upper"));
        }

        /// The same for a name written precomposed (`café`, U+00E9) and
        /// decomposed (`e` + U+0301), as two importers can produce it.
        #[test]
        #[ignore = "writes a throwaway item to the login Keychain; needs an unlocked login Keychain"]
        fn accounts_that_differ_only_in_unicode_normalization_are_separate_items() {
            let mut scratch = ThrowawayService::new("nfd");
            let composed = scratch.id("RustConn/caf\u{e9} (ssh)");
            let decomposed = scratch.id("RustConn/cafe\u{301} (ssh)");
            let service = scratch.service.clone();
            MacOsKeychainBackend::store_credentials(&service, &composed, &password_only("nfc"))
                .expect("store composed");
            MacOsKeychainBackend::store_credentials(&service, &decomposed, &password_only("nfd"))
                .expect("store decomposed");
            assert_eq!(read_password(&service, &composed).as_deref(), Some("nfc"));
            assert_eq!(read_password(&service, &decomposed).as_deref(), Some("nfd"));
        }
    }
}

/// `errSecItemNotFound` is the only status read as "no such item".
#[cfg(all(test, target_os = "macos"))]
mod item_not_found_tests {
    #[test]
    fn only_err_sec_item_not_found_means_missing() {
        use security_framework::base::Error;
        assert!(super::is_item_not_found(Error::from_code(-25300)));
        // errSecAuthFailed, errSecInteractionNotAllowed, errSecDuplicateItem.
        for code in [-25293, -25308, -25299] {
            assert!(!super::is_item_not_found(Error::from_code(code)), "{code}");
        }
    }
}

#[cfg(target_os = "macos")]
pub use inner::MacOsKeychainBackend;

/// Shared keyring operations for macOS Keychain
///
/// These functions mirror the `keyring.rs` API but use macOS Keychain
/// instead of `secret-tool`. Used by backends that need simple key-value
/// storage in the system keyring (e.g., storing Bitwarden session keys,
/// 1Password tokens, KeePassXC passwords).
#[cfg(target_os = "macos")]
pub mod keychain_ops {
    use zeroize::Zeroizing;

    use crate::error::{SecretError, SecretResult};

    /// Application identifier used as the service name in Keychain entries
    const APP_SERVICE: &str = "rustconn";

    /// Checks whether macOS Keychain is available (always true on macOS)
    pub fn is_keychain_available() -> bool {
        true
    }

    /// Stores a value in the macOS Keychain
    ///
    /// # Errors
    /// Returns `SecretError::StoreFailed` if the Keychain operation fails.
    pub fn store(key: &str, value: &str) -> SecretResult<()> {
        use security_framework::passwords::set_generic_password;

        set_generic_password(APP_SERVICE, key, value.as_bytes())
            .map_err(|e| SecretError::StoreFailed(format!("Keychain store failed: {e}")))
    }

    /// Decodes raw Keychain bytes into an optional UTF-8 value.
    ///
    /// An empty stored value is reported as absent. On success `from_utf8`
    /// reuses the buffer and the caller moves the value onward; on failure the
    /// bytes may still hold password material, so they are wiped instead of
    /// being dropped as-is.
    ///
    /// # Errors
    /// Returns `SecretError::LibSecret` if the bytes are not valid UTF-8.
    fn decode_secret_bytes(bytes: Vec<u8>) -> SecretResult<Option<String>> {
        let value = match String::from_utf8(bytes) {
            Ok(value) => value,
            Err(e) => {
                drop(Zeroizing::new(e.into_bytes()));
                return Err(SecretError::LibSecret(
                    "Keychain value is not valid UTF-8".to_string(),
                ));
            }
        };

        if value.is_empty() {
            Ok(None)
        } else {
            Ok(Some(value))
        }
    }

    /// Retrieves a value from the macOS Keychain
    ///
    /// Returns `Ok(None)` when the key does not exist.
    ///
    /// # Errors
    /// Returns `SecretError::LibSecret` if the Keychain operation fails.
    pub fn lookup(key: &str) -> SecretResult<Option<String>> {
        use security_framework::passwords::get_generic_password;

        match get_generic_password(APP_SERVICE, key) {
            Ok(bytes) => decode_secret_bytes(bytes),
            Err(e) => {
                if super::is_item_not_found(e) {
                    Ok(None)
                } else {
                    Err(SecretError::LibSecret(format!(
                        "Keychain lookup failed: {e}"
                    )))
                }
            }
        }
    }

    /// Deletes a value from the macOS Keychain
    ///
    /// # Errors
    /// Returns `SecretError::DeleteFailed` if the Keychain operation fails.
    pub fn clear(key: &str) -> SecretResult<()> {
        use security_framework::passwords::delete_generic_password;

        match delete_generic_password(APP_SERVICE, key) {
            Ok(()) => Ok(()),
            Err(e) => {
                if super::is_item_not_found(e) {
                    Ok(())
                } else {
                    Err(SecretError::DeleteFailed(format!(
                        "Keychain clear failed: {e}"
                    )))
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn decode_secret_bytes_returns_value() {
            let decoded = decode_secret_bytes(b"s3cret".to_vec()).expect("valid UTF-8 decodes");
            assert_eq!(decoded, Some("s3cret".to_string()));
        }

        #[test]
        fn decode_secret_bytes_treats_empty_as_absent() {
            let decoded = decode_secret_bytes(Vec::new()).expect("empty value decodes");
            assert_eq!(decoded, None);
        }

        #[test]
        fn decode_secret_bytes_rejects_invalid_utf8_without_leaking() {
            // 0xff is never valid UTF-8; the raw bytes must be wiped and the
            // error must not echo any of the stored material.
            let error = decode_secret_bytes(vec![b's', b'3', 0xff]).expect_err("invalid UTF-8");
            let rendered = error.to_string();
            assert!(rendered.contains("not valid UTF-8"), "{rendered}");
            assert!(!rendered.contains("s3"), "{rendered}");
        }
    }
}
