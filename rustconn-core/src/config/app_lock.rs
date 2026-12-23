//! App Lock: the password that guards the RustConn window.
//!
//! The settings live in `app_lock.toml`, apart from `config.toml`: the Settings
//! dialog writes back a snapshot of `config.toml` when it closes, and a settings
//! backup must not carry a lock to a computer whose user never set one.
//!
//! The file holds an Argon2id salt and a verifier, never the password. This is a
//! lock on the window, not encryption: whoever can write the user's files can
//! delete it, and `rustconn-cli` does not ask for it.

use data_encoding::BASE64;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

use crate::error::ConfigError;
use crate::secret::local_crypto::{
    PassphraseKdfParams, derive_passphrase_key, fill_random, open_with_key, seal_with_key,
};

/// Binds the verifier to its purpose, so no other sealed blob passes for one.
const VERIFIER_AAD: &[u8] = b"rustconn-app-lock-v1";
const SALT_LEN: usize = 16;

/// The cost of deriving a key from the password. Unit tests derive dozens, and
/// what they test does not depend on it.
#[cfg(not(test))]
fn kdf_params() -> PassphraseKdfParams {
    PassphraseKdfParams::default()
}
#[cfg(test)]
fn kdf_params() -> PassphraseKdfParams {
    PassphraseKdfParams {
        m_cost: 64,
        t_cost: 1,
        p_cost: 1,
    }
}

/// A configured App Lock. Its absence means the lock is off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLock {
    /// Minutes without input before the window locks; 0 never locks.
    #[serde(default)]
    pub idle_minutes: u32,
    /// Lock together with the screen, and on suspend.
    #[serde(default = "default_true")]
    pub lock_with_screen: bool,
    salt: String,
    /// An empty message sealed under the derived key: it opens only with the
    /// right password, and AES-GCM compares the tag in constant time.
    verifier: String,
    kdf_params: PassphraseKdfParams,
}

const fn default_true() -> bool {
    true
}

impl AppLock {
    /// The shortest password a lock accepts, in characters. Whoever has the file
    /// can try passwords against it without RustConn, so the password's own
    /// strength is the only limit on that.
    pub const MIN_PASSWORD_CHARS: usize = 8;

    /// Creates a lock that opens with `password`.
    ///
    /// Runs Argon2id (about half a second); call it off the GTK thread.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] for a password shorter than
    /// [`Self::MIN_PASSWORD_CHARS`], or when the system random source or the key
    /// derivation fails.
    pub fn new(
        password: &SecretString,
        idle_minutes: u32,
        lock_with_screen: bool,
    ) -> Result<Self, ConfigError> {
        if password.expose_secret().chars().count() < Self::MIN_PASSWORD_CHARS {
            return Err(invalid(format!(
                "the password is shorter than {} characters",
                Self::MIN_PASSWORD_CHARS
            )));
        }
        let kdf_params = kdf_params();
        let mut salt = [0u8; SALT_LEN];
        fill_random(&mut salt).map_err(invalid)?;
        let key = derive_passphrase_key(password.expose_secret().as_bytes(), &salt, &kdf_params)
            .map_err(invalid)?;
        let verifier = seal_with_key(&key, VERIFIER_AAD, &[]).map_err(invalid)?;
        Ok(Self {
            idle_minutes,
            lock_with_screen,
            salt: BASE64.encode(&salt),
            verifier: BASE64.encode(&verifier),
            kdf_params,
        })
    }

    /// Whether `password` opens the lock.
    ///
    /// Runs Argon2id (about half a second); call it off the GTK thread.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] when the stored values are damaged. The
    /// caller must treat that as locked.
    pub fn verify(&self, password: &SecretString) -> Result<bool, ConfigError> {
        let salt = BASE64
            .decode(self.salt.as_bytes())
            .map_err(|e| invalid(format!("damaged salt: {e}")))?;
        let verifier = BASE64
            .decode(self.verifier.as_bytes())
            .map_err(|e| invalid(format!("damaged verifier: {e}")))?;
        let key =
            derive_passphrase_key(password.expose_secret().as_bytes(), &salt, &self.kdf_params)
                .map_err(invalid)?;
        Ok(open_with_key(&key, VERIFIER_AAD, &verifier).is_ok())
    }
}

fn invalid(reason: impl Into<String>) -> ConfigError {
    ConfigError::Validation {
        field: "app_lock".to_string(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigManager;

    fn secret(text: &str) -> SecretString {
        SecretString::from(text.to_string())
    }

    #[test]
    fn only_the_right_password_opens_the_lock() {
        let lock = AppLock::new(&secret("пароль 1"), 5, true).unwrap();
        assert!(lock.verify(&secret("пароль 1")).unwrap());
        assert!(!lock.verify(&secret("пароль 2")).unwrap());
        assert!(!lock.verify(&secret("")).unwrap());
    }

    #[test]
    fn a_short_password_is_refused() {
        for short in ["", "1234567", "пароль7"] {
            assert!(AppLock::new(&secret(short), 0, true).is_err(), "{short}");
        }
        assert!(AppLock::new(&secret("пароль 8"), 0, true).is_ok());
    }

    /// The file is read before the password is checked, so its costs are not to be
    /// trusted: without a limit these would allocate terabytes or run for hours.
    #[test]
    fn an_implausible_cost_is_refused_before_it_is_paid() {
        let lock = AppLock::new(&secret("password"), 0, true).unwrap();
        let costs: [fn(&mut PassphraseKdfParams); 6] = [
            |p| p.m_cost = u32::MAX,
            |p| p.m_cost = 256 * 1024 + 1,
            |p| p.t_cost = u32::MAX,
            |p| p.p_cost = 17,
            |p| p.m_cost = 0,
            |p| p.t_cost = 0,
        ];
        for change in costs {
            let mut lock = lock.clone();
            change(&mut lock.kdf_params);
            assert!(lock.verify(&secret("password")).is_err());
        }
    }

    #[test]
    fn a_damaged_lock_never_opens() {
        let mut lock = AppLock::new(&secret("password"), 0, true).unwrap();
        lock.verifier = String::new();
        assert!(!lock.verify(&secret("password")).unwrap_or(false));
        lock.salt = "%".to_string();
        assert!(lock.verify(&secret("password")).is_err());
    }

    #[test]
    fn the_lock_survives_the_disk_and_the_password_does_not_reach_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let manager = ConfigManager::with_config_dir(dir.path().to_path_buf());
        assert!(manager.load_app_lock().unwrap().is_none());

        let lock = AppLock::new(&secret("hunter2-secret"), 7, false).unwrap();
        manager.save_app_lock(&lock).unwrap();
        assert_eq!(manager.load_app_lock().unwrap(), Some(lock));

        let path = dir.path().join("app_lock.toml");
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("hunter2-secret")
        );

        manager.remove_app_lock().unwrap();
        manager.remove_app_lock().unwrap();
        assert!(manager.load_app_lock().unwrap().is_none());
    }

    #[test]
    fn an_unreadable_file_is_an_error_and_not_an_open_lock() {
        let dir = tempfile::TempDir::new().unwrap();
        let manager = ConfigManager::with_config_dir(dir.path().to_path_buf());
        for damaged in ["", "idle_minutes = 5", "not toml"] {
            std::fs::write(dir.path().join("app_lock.toml"), damaged).unwrap();
            assert!(manager.load_app_lock().is_err(), "{damaged:?} read as open");
        }
    }
}
