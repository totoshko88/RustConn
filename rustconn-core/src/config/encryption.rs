//! Encryption of the configuration files under the App Lock password.
//!
//! A random *data key* encrypts the files with AES-256-GCM. The password, through
//! Argon2id, encrypts only that data key, in `app_lock.toml` ([`AppLock`]). So a
//! save costs no Argon2, and changing the password rewrites one small file. Only
//! turning the encryption on or off touches the others.
//!
//! **`app_lock.toml` is therefore part of the data**: without it the password opens
//! nothing. It goes into every encrypted settings backup, and a process that holds
//! the key writes it again when it disappears.
//!
//! An encrypted file is one line that names the format and the data key, and one
//! line of base64 (nonce, ciphertext, tag). The first line is not TOML on purpose: a
//! RustConn that does not know the format fails to parse `connections.toml` and
//! stops, instead of starting with an empty configuration and saving that. This is
//! why turning the encryption on creates that file when there is none, and why its
//! first line tells whether a directory is encrypted when `app_lock.toml` does not.
//!
//! It keeps the content secret, not authentic: plaintext files are still accepted,
//! so that an interrupted switch-over stays readable, and whoever can write the
//! directory can replace a file, though not read one. While RustConn runs, the data
//! key is in its memory, also when the window is locked.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use data_encoding::BASE64;
use secrecy::SecretString;
use zeroize::Zeroizing;

use super::app_lock::{AppLock, Opened};
use super::manager::{
    APP_LOCK_FILE, CONFIG_FILE, CONNECTIONS_FILE, ConfigManager, DATA_FILES, EARLY_UI_FILE,
};
use super::settings::{AppSettings, ColorScheme, RendererPreference};
use crate::error::{ConfigError, ConfigResult};
use crate::secret::local_crypto::{fill_random, open_with_key, seal_with_key};

/// Starts every encrypted file, whatever its version.
const MAGIC_PREFIX: &str = "RUSTCONN-ENCRYPTED-";
/// Starts a file in the format this version writes; the data key's id follows.
const MAGIC: &str = "RUSTCONN-ENCRYPTED-1 ";
/// More than the first line needs; keeps a look at it from loading the content.
const FIRST_LINE_LIMIT: u64 = 256;

/// The key that encrypts the files. No `Debug`: it must not reach a log.
#[derive(Clone)]
pub(super) struct DataKey {
    pub(super) id: String,
    pub(super) key: Zeroizing<[u8; 32]>,
}

impl DataKey {
    fn generate() -> ConfigResult<Self> {
        let mut id = [0u8; 16];
        fill_random(&mut id).map_err(ConfigError::Write)?;
        let mut key = Zeroizing::new([0u8; 32]);
        fill_random(key.as_mut()).map_err(ConfigError::Write)?;
        Ok(Self {
            id: BASE64.encode(&id),
            key,
        })
    }
}

/// What this process has unlocked, by configuration directory. Every
/// `ConfigManager` of a directory needs it, and they are created all over the
/// application. The lock is kept to restore `app_lock.toml` if it disappears.
static UNLOCKED: Mutex<BTreeMap<PathBuf, (DataKey, AppLock)>> = Mutex::new(BTreeMap::new());

fn unlocked() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, (DataKey, AppLock)>> {
    UNLOCKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Something the user should hear about that is no reason to stop; see
/// [`ConfigManager::take_notices`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// A data file (by name) was read as plaintext although the others are
    /// encrypted. An interrupted switch-over does that, and so does whoever
    /// replaced the file. The next save, or the next unlock, encrypts it.
    PlainFile(String),
    /// A copy RustConn once put aside (by name: `.bak`, `.unreadable-…`) could not
    /// be decrypted while the encryption was turned off, so it stays encrypted
    /// with a key that is now gone, and will not open again.
    CopyLeftEncrypted(String),
}

/// The notices of each configuration directory not taken yet.
static NOTICES: Mutex<BTreeMap<PathBuf, Vec<Notice>>> = Mutex::new(BTreeMap::new());

/// Set when a save was refused; see [`take_refused_save`].
static SAVE_REFUSED: AtomicBool = AtomicBool::new(false);

/// Whether a save has been refused with [`ConfigError::Locked`] since the last call.
///
/// Most saves run on background workers that can only log a failure. This one does
/// not go away by itself, so the application asks here and tells the user.
pub fn take_refused_save() -> bool {
    SAVE_REFUSED.swap(false, Ordering::AcqRel)
}

/// The file that holds the `[ui]` settings needed before the unlock (language,
/// renderer, colour scheme): `config.toml`, or its readable extract when that is
/// encrypted.
#[must_use]
pub fn startup_ui_file(config_dir: &Path) -> PathBuf {
    let config = config_dir.join(CONFIG_FILE);
    match read_key_id(&config) {
        Ok(Some(_)) => config_dir.join(EARLY_UI_FILE),
        _ => config,
    }
}

/// The id of the data key a file is encrypted with; `None` for plaintext. A format
/// this version does not know yields its whole first line, which is no key's id.
fn key_id(bytes: &[u8]) -> Option<String> {
    let line = bytes.split(|b| *b == b'\n').next().unwrap_or_default();
    let line = String::from_utf8_lossy(line);
    line.starts_with(MAGIC_PREFIX)
        .then(|| line.strip_prefix(MAGIC).unwrap_or(&line).to_owned())
}

/// [`key_id`] of the file at `path`; `None` also when there is no file.
fn read_key_id(path: &Path) -> io::Result<Option<String>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut head = Vec::new();
    file.take(FIRST_LINE_LIMIT).read_to_end(&mut head)?;
    Ok(key_id(&head))
}

/// The data file `path` is, or is a copy of (`.bak`, `.unreadable-…`).
fn data_file(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    DATA_FILES.iter().copied().find(|file| {
        name.strip_prefix(file)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// Binds the content to the file it belongs to, so one file cannot be passed off as
/// another. A copy belongs to its original: it opens after it is renamed back.
fn aad(path: &Path) -> Vec<u8> {
    format!(
        "rustconn-config-file-v1:{}",
        data_file(path).unwrap_or_default()
    )
    .into_bytes()
}

/// Renders `content` as the encrypted file at `path`.
fn seal(path: &Path, content: &[u8], key: &DataKey) -> ConfigResult<String> {
    let sealed = seal_with_key(&key.key, &aad(path), content).map_err(ConfigError::Write)?;
    Ok(format!("{MAGIC}{}\n{}\n", key.id, BASE64.encode(&sealed)))
}

/// Replaces the file at `path`.
pub(super) fn write(path: &Path, bytes: &[u8]) -> ConfigResult<()> {
    crate::fs_atomic::atomic_write(path, bytes, crate::fs_atomic::MODE_PRIVATE)
        .map_err(|e| ConfigError::Write(format!("Failed to write {}: {e}", path.display())))
}

fn unreadable(path: &Path, e: &dyn std::fmt::Display) -> ConfigError {
    ConfigError::Parse(format!("Failed to read {}: {e}", path.display()))
}

fn locked(reason: impl Into<String>) -> ConfigError {
    ConfigError::Locked(reason.into())
}

/// The outcome of [`ConfigManager::set_app_lock`].
#[derive(Debug)]
pub struct SavedAppLock {
    /// The lock now in force.
    pub lock: AppLock,
    /// Why some files are not encrypted yet. The lock itself is saved, and the next
    /// unlock tries those files again.
    pub unfinished: Option<ConfigError>,
}

impl ConfigManager {
    // ========== The lock ==========

    /// Checks `password` and, when it is right, makes the encrypted files of this
    /// directory readable in this process. Returns whether it was right.
    ///
    /// Runs Argon2id (about half a second); call it off the GTK thread.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] when the lock is damaged. The caller
    /// must treat that as locked.
    pub fn unlock_app(&self, lock: &AppLock, password: &SecretString) -> ConfigResult<bool> {
        let Opened::Right(data_key) = lock.open(password)? else {
            return Ok(false);
        };
        if let Some(key) = data_key {
            self.remember(&key, lock);
            // Finishes what a crash, a full disk or a restored plaintext file left
            // undone. A failure here must not keep the user out.
            let due = self.private_files().iter().any(|(path, _)| {
                path.exists() && !matches!(read_key_id(path), Ok(Some(id)) if id == key.id)
            });
            if due
                && let Err(e) = self.with_write_lock(|manager| {
                    // Turned off or replaced meanwhile: nothing to finish.
                    match manager.current_key()? {
                        Some(current) if current.id == key.id => manager.sweep(Some(&key)),
                        _ => Ok(()),
                    }
                })
            {
                tracing::warn!(error = %e, "Some files could not be encrypted; trying again at the next unlock");
            }
        }
        Ok(true)
    }

    /// Sets the App Lock up or changes it: from now on it opens with `password`,
    /// and the files are encrypted when `encrypt` is set.
    ///
    /// The caller has checked the current password with [`Self::unlock_app`]; to
    /// keep it, pass it again. Runs Argon2id; call it off the GTK thread.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] for a password that is too short,
    /// [`ConfigError::Locked`] when the files are encrypted and this process has
    /// not unlocked them, or the error that kept the lock from being saved. The
    /// lock in force is then still the old one.
    pub fn set_app_lock(
        &self,
        password: &SecretString,
        idle_minutes: u32,
        lock_with_screen: bool,
        encrypt: bool,
    ) -> ConfigResult<SavedAppLock> {
        let id = |key: &Option<DataKey>| key.as_ref().map(|k| k.id.clone());
        let current = self.with_write_lock(Self::current_key)?;
        let data_key = match &current {
            _ if !encrypt => None,
            Some(key) => Some(key.clone()),
            None => Some(DataKey::generate()?),
        };
        // Argon2, so before taking the lock every other save waits for.
        let lock = AppLock::new(password, idle_minutes, lock_with_screen, data_key.as_ref())?;

        self.with_write_lock(|manager| {
            if id(&manager.current_key()?) != id(&current) {
                return Err(locked(
                    "App Lock was changed by another RustConn; try again",
                ));
            }
            let Some(key) = &data_key else {
                // Decrypt first: if this stops halfway, the lock that opens the
                // rest is still there.
                if current.is_some() {
                    manager.sweep(None)?;
                }
                manager.write_app_lock(&lock)?;
                manager.forget();
                return Ok(SavedAppLock {
                    lock,
                    unfinished: None,
                });
            };
            // The lock first, so there is no encrypted file without the lock that
            // opens it.
            manager.write_app_lock(&lock)?;
            manager.remember(key, &lock);
            // With the encryption on already, this finds nothing to do.
            let unfinished = manager.sweep(Some(key)).err();
            Ok(SavedAppLock { lock, unfinished })
        })
    }

    /// Turns the App Lock off and decrypts the files; fine if there is no lock.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Locked`] when the files are encrypted and this
    /// process has not unlocked them, or the error that kept a file from being
    /// decrypted. The lock then stays on.
    pub fn remove_app_lock(&self) -> ConfigResult<()> {
        self.with_write_lock(|manager| {
            if manager.current_key()?.is_some() {
                manager.sweep(None)?;
            }
            manager.delete_app_lock()?;
            manager.forget();
            Ok(())
        })
    }

    /// Fails when a file is encrypted although `app_lock.toml` has no key for it.
    pub(super) fn check_no_lock_is_missing(&self) -> ConfigResult<()> {
        let encrypted = |name: &&str| {
            // A file that cannot be read at all is no sign of encryption, and must
            // not lock out a user who never set an App Lock.
            matches!(read_key_id(&self.config_dir().join(name)), Ok(Some(_)))
        };
        match DATA_FILES.iter().copied().find(encrypted) {
            None => Ok(()),
            Some(name) => Err(locked(format!(
                "{name} needs the {APP_LOCK_FILE} it was encrypted with, and that file is missing or not the right one; put it back from a settings backup"
            ))),
        }
    }

    /// The lock on disk. Call it holding the write lock.
    ///
    /// When `app_lock.toml` is gone or replaced while the files are encrypted, it is
    /// written again from memory, or this fails when this process has not unlocked
    /// them.
    fn current_lock(&self) -> ConfigResult<Option<AppLock>> {
        let stored = self.read_app_lock()?;
        if stored.as_ref().is_some_and(AppLock::encrypts) {
            return Ok(stored);
        }
        let connections = self.config_dir().join(CONNECTIONS_FILE);
        let Ok(Some(id)) = read_key_id(&connections) else {
            return Ok(stored);
        };
        self.data_key(&connections, &id)?;
        let lock = unlocked()
            .get(self.config_dir())
            .map(|(_, lock)| lock.clone());
        if let Some(lock) = &lock {
            tracing::warn!("{APP_LOCK_FILE} was missing or replaced; writing it again");
            self.write_app_lock(lock)?;
        }
        Ok(lock)
    }

    /// The data key in force; `None` when the files are not encrypted. Call it
    /// holding the write lock.
    fn current_key(&self) -> ConfigResult<Option<DataKey>> {
        match self.current_lock()?.and_then(|lock| lock.data_key_id) {
            Some(id) => self.data_key(self.config_dir(), &id).map(Some),
            None => Ok(None),
        }
    }

    /// The unlocked data key named `id`, which `path` needs.
    fn data_key(&self, path: &Path, id: &str) -> ConfigResult<DataKey> {
        if let Some((key, _)) = unlocked().get(self.config_dir())
            && key.id == id
        {
            return Ok(key.clone());
        }
        Err(locked(if id.starts_with(MAGIC_PREFIX) {
            format!("{} was encrypted by a newer RustConn", path.display())
        } else {
            format!(
                "this RustConn was not unlocked with the password of {}; restart it",
                path.display()
            )
        }))
    }

    fn remember(&self, key: &DataKey, lock: &AppLock) {
        unlocked().insert(self.config_dir().to_path_buf(), (key.clone(), lock.clone()));
    }

    fn forget(&self) {
        unlocked().remove(self.config_dir());
    }

    /// What happened since the last call that the user should be told, once. They
    /// are kept until taken, and a repeat of one that is waiting is not added.
    pub fn take_notices(&self) -> Vec<Notice> {
        NOTICES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(self.config_dir())
            .unwrap_or_default()
    }

    fn note(&self, notice: Notice) {
        fn add(waiting: &mut Vec<Notice>, notice: Notice) {
            if !waiting.contains(&notice) {
                waiting.push(notice);
            }
        }
        add(
            NOTICES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(self.config_dir().to_path_buf())
                .or_default(),
            notice,
        );
    }

    // ========== Reading and writing files ==========

    /// Reads a file of the configuration directory that may be encrypted; `None`
    /// when it does not exist.
    ///
    /// For the files that are not TOML. Those have their own `load_*` methods.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Locked`] when the file is encrypted and this process
    /// has not unlocked it, [`ConfigError::Deserialize`] when it is damaged, and
    /// [`ConfigError::Parse`] when it cannot be read.
    pub fn read_private_file(&self, path: &Path) -> ConfigResult<Option<Zeroizing<String>>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(unreadable(path, &e)),
        };
        if key_id(&bytes).is_none() {
            self.note_if_plain_among_encrypted(path);
        }
        let mut plain = self.decrypt(path, bytes)?;
        String::from_utf8(std::mem::take(&mut *plain))
            .map(|text| Some(Zeroizing::new(text)))
            .map_err(|e| unreadable(path, &e.utf8_error()))
    }

    /// Notes `path`, a data file just read as plaintext, when the lock on disk says
    /// the files are encrypted and this process has their key.
    fn note_if_plain_among_encrypted(&self, path: &Path) {
        let name = path.file_name().and_then(|name| name.to_str());
        let Some(file) = data_file(path).filter(|file| Some(*file) == name) else {
            return;
        };
        if unlocked().contains_key(self.config_dir())
            && self
                .read_app_lock()
                .is_ok_and(|lock| lock.is_some_and(|lock| lock.encrypts()))
        {
            tracing::warn!(file, "A file is not encrypted; the next save encrypts it");
            self.note(Notice::PlainFile(file.to_string()));
        }
    }

    /// Writes a file of the configuration directory, encrypted when the App Lock
    /// encrypts them.
    ///
    /// Counterpart of [`Self::read_private_file`]: atomic, owner-only, and under
    /// the configuration lock.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Locked`] as [`Self::read_private_file`] does, or
    /// [`ConfigError::Write`].
    pub fn write_private_file(&self, path: &Path, content: &str) -> ConfigResult<()> {
        self.with_write_lock(|manager| {
            let content = manager.protect(path, content)?;
            write(path, content.as_bytes())
        })
    }

    /// Returns the plaintext of `bytes`, read from `path`.
    pub(super) fn decrypt(&self, path: &Path, bytes: Vec<u8>) -> ConfigResult<Zeroizing<Vec<u8>>> {
        let Some(id) = key_id(&bytes) else {
            return Ok(Zeroizing::new(bytes));
        };
        let key = self.data_key(path, &id)?;
        let body = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(&[][..], |end| bytes[end..].trim_ascii());
        BASE64
            .decode(body)
            .map_err(|e| e.to_string())
            .and_then(|sealed| open_with_key(&key.key, &aad(path), &sealed))
            .map_err(|e| {
                ConfigError::Deserialize(format!(
                    "{} is encrypted and damaged: {e}",
                    path.display()
                ))
            })
    }

    /// Returns what a save of `content` puts on disk: encrypted when the lock on
    /// disk says so. Call it holding the write lock.
    ///
    /// The disk decides, not this process: another RustConn may have turned the
    /// encryption on or off since this one started. Then this save must neither
    /// bring back a plaintext file nor replace one it cannot read.
    pub(super) fn protect<'c>(&self, path: &Path, content: &'c str) -> ConfigResult<Cow<'c, str>> {
        let decide = || {
            if let Ok(Some(id)) = read_key_id(path) {
                self.data_key(path, &id)?;
            }
            match self.current_key()? {
                Some(key) => seal(path, content.as_bytes(), &key).map(Cow::Owned),
                None => Ok(Cow::Borrowed(content)),
            }
        };
        decide().inspect_err(|e| {
            if matches!(e, ConfigError::Locked(_)) {
                SAVE_REFUSED.store(true, Ordering::Release);
            }
        })
    }

    /// Keeps the extract of [`startup_ui_file`] in step with `settings`, or removes
    /// it when `config.toml` is not encrypted.
    pub(super) fn sync_early_ui(&self, settings: &AppSettings) -> ConfigResult<()> {
        #[derive(serde::Serialize)]
        struct EarlyUi<'a> {
            language: &'a str,
            renderer: &'a RendererPreference,
            color_scheme: &'a ColorScheme,
        }
        #[derive(serde::Serialize)]
        struct File<'a> {
            ui: EarlyUi<'a>,
        }
        let path = self.config_dir().join(EARLY_UI_FILE);
        if startup_ui_file(self.config_dir()) != path {
            return match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(ConfigError::Write(format!(
                    "Failed to delete {}: {e}",
                    path.display()
                ))),
                _ => Ok(()),
            };
        }
        let content = Self::render_toml(&File {
            ui: EarlyUi {
                language: &settings.ui.language,
                renderer: &settings.ui.renderer,
                color_scheme: &settings.ui.color_scheme,
            },
        })?;
        write(&path, content.as_bytes())
    }

    // ========== Switching over ==========

    /// Every file to encrypt, and whether RustConn needs it: a copy it once put
    /// aside may be damaged, and must not keep the encryption from being turned
    /// off.
    fn private_files(&self) -> Vec<(PathBuf, bool)> {
        let dir = self.config_dir();
        let is_copy = |name: &str| {
            data_file(Path::new(name)).is_some_and(|file| {
                let rest = &name[file.len()..];
                rest.starts_with(".unreadable-")
                    || rest.strip_suffix(".bak").is_some_and(|tag| tag.len() > 1)
            })
        };
        let copies = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_str().is_some_and(is_copy))
            .map(|entry| (entry.path(), false));
        DATA_FILES
            .iter()
            .map(|name| (dir.join(name), true))
            .chain(copies)
            .collect()
    }

    /// Encrypts every file with `key`, or decrypts them all. Call it holding the
    /// write lock.
    ///
    /// Each file is replaced atomically and can be read before and after, so
    /// stopping anywhere loses nothing. Goes on after a failure and returns the
    /// first one that matters.
    fn sweep(&self, key: Option<&DataKey>) -> ConfigResult<()> {
        let mut failure = None;
        let mut left_encrypted = Vec::new();
        for (path, needed) in self.private_files() {
            if let Err(e) = self.convert(&path, key) {
                tracing::warn!(file = %path.display(), error = %e, "Could not change a file's encryption");
                // Any file left readable matters; one left encrypted only if
                // RustConn needs it.
                if needed || key.is_some() {
                    failure.get_or_insert(e);
                } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    left_encrypted.push(Notice::CopyLeftEncrypted(name.to_string()));
                }
            }
        }
        if let Err(e) = self
            .load_main_settings()
            .and_then(|settings| self.sync_early_ui(&settings))
        {
            tracing::warn!(error = %e, "The language and renderer are not known before the next unlock");
        }
        if let Some(e) = failure {
            return Err(e);
        }
        // Only now is the key about to go; until then they still open.
        for notice in left_encrypted {
            self.note(notice);
        }
        Ok(())
    }

    fn convert(&self, path: &Path, key: Option<&DataKey>) -> ConfigResult<()> {
        let id = read_key_id(path).map_err(|e| unreadable(path, &e))?;
        if id.as_deref() == key.map(|key| key.id.as_str()) {
            return Ok(());
        }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            // It marks the directory as encrypted; see the module docs.
            Err(e) if e.kind() == io::ErrorKind::NotFound && path.ends_with(CONNECTIONS_FILE) => {
                Vec::new()
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(unreadable(path, &e)),
        };
        let plain = self.decrypt(path, bytes)?;
        match key {
            Some(key) => write(path, seal(path, &plain, key)?.as_bytes()),
            None => write(path, &plain),
        }
    }

    // ========== Restoring a backup ==========

    /// Whether the backup `entries` have to be written as they are, still encrypted
    /// and with their own lock, because they belong to another password.
    ///
    /// That works only where no App Lock is set. The next start then asks for the
    /// backup's password.
    pub(super) fn restore_as_encrypted(&self, entries: &[(String, Vec<u8>)]) -> ConfigResult<bool> {
        let ids: BTreeSet<String> = entries.iter().filter_map(|(_, b)| key_id(b)).collect();
        let ours = |id: &String| self.data_key(self.config_dir(), id).is_ok();
        if ids.iter().all(ours) {
            return Ok(false);
        }
        if self.load_app_lock()?.is_some() {
            return Err(locked(
                "the backup was made with another App Lock password; turn App Lock off, restore the backup, and RustConn asks for that password at the next start",
            ));
        }
        let lock_id = entries
            .iter()
            .find(|(name, _)| name == APP_LOCK_FILE)
            .and_then(|(_, bytes)| toml::from_slice::<AppLock>(bytes).ok()?.data_key_id);
        if ids.len() != 1 || lock_id.as_ref() != ids.first() {
            return Err(locked(format!(
                "the backup does not hold the {APP_LOCK_FILE} that opens its files"
            )));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::watch::ConfigWatcher;
    use crate::models::Connection;

    const HOST: &str = "secret-host.example.com";
    const ONE: &str = "password one";
    const TWO: &str = "password two";

    fn secret(text: &str) -> SecretString {
        SecretString::from(text.to_string())
    }

    fn connection(name: &str) -> Connection {
        Connection::new_ssh(name.to_string(), HOST.to_string(), 22)
    }

    fn plain() -> (ConfigManager, tempfile::TempDir) {
        let dir = tempfile::TempDir::new().unwrap();
        (
            ConfigManager::with_config_dir(dir.path().to_path_buf()),
            dir,
        )
    }

    fn encrypt(manager: &ConfigManager, password: &str) {
        let saved = manager
            .set_app_lock(&secret(password), 5, true, true)
            .unwrap();
        assert!(saved.unfinished.is_none(), "{:?}", saved.unfinished);
    }

    /// A directory with the connection "a", encrypted under [`ONE`].
    fn encrypted() -> (ConfigManager, tempfile::TempDir) {
        let (manager, dir) = plain();
        manager.save_connections(&[connection("a")]).unwrap();
        encrypt(&manager, ONE);
        (manager, dir)
    }

    /// As a RustConn that has just started: nothing is unlocked.
    fn restarted(dir: &Path) -> ConfigManager {
        unlocked().remove(dir);
        ConfigManager::with_config_dir(dir.to_path_buf())
    }

    fn unlock(manager: &ConfigManager, password: &str) -> bool {
        let lock = manager.load_app_lock().unwrap().unwrap();
        manager.unlock_app(&lock, &secret(password)).unwrap()
    }

    fn read(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap()
    }

    fn assert_encrypted(dir: &Path, name: &str) {
        let text = read(dir, name);
        assert!(text.starts_with(MAGIC), "{name} is not encrypted: {text}");
        assert!(!text.contains(HOST), "{name} shows the host");
    }

    fn names(manager: &ConfigManager) -> Vec<String> {
        let connections = manager.load_connections().unwrap();
        connections.into_iter().map(|c| c.name).collect()
    }

    fn is_locked<T>(result: &ConfigResult<T>) -> bool {
        matches!(result, Err(ConfigError::Locked(_)))
    }

    #[test]
    fn files_are_read_only_after_the_right_password() {
        let (_, dir) = encrypted();
        assert_encrypted(dir.path(), "connections.toml");

        let manager = restarted(dir.path());
        assert!(is_locked(&manager.load_connections()));
        assert!(!unlock(&manager, TWO));
        assert!(is_locked(&manager.load_connections()));
        assert!(unlock(&manager, ONE));
        assert_eq!(names(&manager), ["a"]);
    }

    #[test]
    fn every_kind_of_file_is_encrypted_and_decrypted_again() {
        let (manager, dir) = plain();
        let copies = [
            "connections.toml.pre-spa-vault.bak",
            "connections.toml.0.99.0.bak",
            "config.toml.unreadable-20260101T000000Z",
        ];
        let not_ours = ["connections.toml.bak", "connections.toml.old", "notes.toml"];
        let content = format!("# {HOST}\n");
        for name in DATA_FILES.iter().chain(&copies).chain(&not_ours) {
            fs::write(dir.path().join(name), &content).unwrap();
        }
        // A damaged file is as private as a good one.
        fs::write(dir.path().join(copies[2]), [0xff, 0xfe, 0]).unwrap();

        encrypt(&manager, ONE);
        for name in DATA_FILES.iter().chain(&copies) {
            assert_encrypted(dir.path(), name);
        }
        for name in not_ours {
            assert_eq!(read(dir.path(), name), content);
        }

        manager.remove_app_lock().unwrap();
        for name in DATA_FILES.iter().chain(&copies[..2]) {
            assert_eq!(read(dir.path(), name), content, "{name}");
        }
        assert_eq!(
            fs::read(dir.path().join(copies[2])).unwrap(),
            [0xff, 0xfe, 0]
        );
        assert!(manager.load_app_lock().unwrap().is_none());
        assert!(!dir.path().join(EARLY_UI_FILE).exists());
    }

    #[test]
    fn saves_stay_encrypted_and_only_the_early_settings_are_readable() {
        let (manager, dir) = plain();
        assert!(startup_ui_file(dir.path()).ends_with("config.toml"));
        let mut settings = AppSettings::default();
        settings.ui.language = "uk".to_string();
        manager.save_settings(&settings).unwrap();
        encrypt(&manager, ONE);
        let early = || fs::read_to_string(startup_ui_file(dir.path())).unwrap();
        assert!(early().contains("[ui]\nlanguage = \"uk\"\n"), "{}", early());

        settings.ui.language = "de".to_string();
        settings.global_variables = vec![crate::variables::Variable::new("v", HOST)];
        manager.save_settings(&settings).unwrap();
        manager.save_connections(&[connection("b")]).unwrap();
        assert_encrypted(dir.path(), "connections.toml");
        assert_encrypted(dir.path(), "config.toml");
        assert!(early().contains("language = \"de\""));
        assert!(!early().contains(HOST));
        assert_eq!(manager.load_settings().unwrap().global_variables.len(), 1);
        assert_eq!(names(&manager), ["b"]);

        manager.remove_app_lock().unwrap();
        assert!(startup_ui_file(dir.path()).ends_with("config.toml"));
    }

    /// The files stay as they are, so there is nothing to interrupt.
    #[test]
    fn a_changed_password_rewrites_only_the_lock_file() {
        let (manager, dir) = encrypted();
        let before = read(dir.path(), "connections.toml");
        encrypt(&manager, TWO);
        assert_eq!(read(dir.path(), "connections.toml"), before);
        let manager = restarted(dir.path());
        assert!(!unlock(&manager, ONE));
        assert!(unlock(&manager, TWO));
        assert_eq!(names(&manager), ["a"]);
    }

    /// Stopped after any number of files, turning it on or off leaves a mix that is
    /// readable, and the next unlock encrypts the rest.
    #[test]
    fn an_interrupted_switch_is_finished_by_the_next_unlock() {
        let (manager, dir) = encrypted();
        manager.save_groups(&[]).unwrap();
        let files = ["connections.toml", "groups.toml"];
        for stopped_after in 0..=files.len() {
            for name in &files[..stopped_after] {
                let path = dir.path().join(name);
                let content = manager.read_private_file(&path).unwrap().unwrap();
                fs::write(&path, &*content).unwrap();
            }
            assert_eq!(names(&manager), ["a"]);
            let manager = restarted(dir.path());
            assert!(unlock(&manager, ONE));
            assert_eq!(names(&manager), ["a"]);
            for name in files {
                assert_encrypted(dir.path(), name);
            }
        }
    }

    #[test]
    fn without_the_lock_file_nothing_opens_and_nothing_is_overwritten() {
        let (_, dir) = encrypted();
        let lock_file = dir.path().join(APP_LOCK_FILE);
        let good = fs::read(&lock_file).unwrap();
        let before = read(dir.path(), "connections.toml");
        let (theirs, their_dir) = plain();
        theirs
            .set_app_lock(&secret("their password"), 0, true, false)
            .unwrap();
        let other_lock = fs::read(their_dir.path().join(APP_LOCK_FILE)).unwrap();

        for replaced_by in [None, Some(b"garbage".to_vec()), Some(other_lock)] {
            fs::remove_file(&lock_file).unwrap();
            if let Some(bytes) = replaced_by {
                fs::write(&lock_file, bytes).unwrap();
            }
            let manager = restarted(dir.path());
            assert!(is_locked(&manager.load_app_lock()));
            assert!(manager.save_connections(&[]).is_err());
            assert!(manager.save_groups(&[]).is_err());
            assert!(manager.set_app_lock(&secret(TWO), 0, true, false).is_err());
            assert!(manager.remove_app_lock().is_err());
            assert_eq!(read(dir.path(), "connections.toml"), before);
            assert!(!dir.path().join("groups.toml").exists());

            fs::write(&lock_file, &good).unwrap();
            assert!(unlock(&manager, ONE));
            assert_eq!(names(&manager), ["a"]);
        }
    }

    /// `app_lock.toml` is read before the password is checked, so a hostile one
    /// must cost nothing: no Argon2 with its values, no file touched.
    #[test]
    fn a_hostile_lock_file_is_refused_without_paying_its_cost() {
        let (_, dir) = encrypted();
        let lock_file = dir.path().join(APP_LOCK_FILE);
        let good = read(dir.path(), APP_LOCK_FILE);
        let before = read(dir.path(), "connections.toml");
        let table = good.find("[kdf_params]").unwrap();
        for costs in [
            "m_cost = 4294967295\nt_cost = 1\np_cost = 1\n",
            "m_cost = 64\nt_cost = 4294967295\np_cost = 1\n",
            "m_cost = 64\nt_cost = 1\np_cost = 4294967295\n",
        ] {
            fs::write(
                &lock_file,
                format!("{}[kdf_params]\n{costs}", &good[..table]),
            )
            .unwrap();
            let manager = restarted(dir.path());
            let lock = manager.load_app_lock().unwrap().unwrap();
            let started = std::time::Instant::now();
            assert!(manager.unlock_app(&lock, &secret(ONE)).is_err(), "{costs}");
            assert!(started.elapsed() < std::time::Duration::from_secs(1));
            assert!(is_locked(&manager.load_connections()));
            assert!(manager.save_connections(&[]).is_err());
            assert_eq!(read(dir.path(), "connections.toml"), before);
        }
        fs::write(&lock_file, &good).unwrap();
        assert!(unlock(&restarted(dir.path()), ONE));
    }

    #[test]
    fn a_running_process_puts_a_lost_lock_file_back() {
        let (manager, dir) = encrypted();
        fs::remove_file(dir.path().join(APP_LOCK_FILE)).unwrap();
        manager.save_groups(&[]).unwrap();
        assert_encrypted(dir.path(), "groups.toml");
        assert!(unlock(&restarted(dir.path()), ONE));
    }

    #[test]
    fn a_process_without_the_key_cannot_overwrite_encrypted_files() {
        let (_, dir) = encrypted();
        let before = read(dir.path(), "connections.toml");
        let manager = restarted(dir.path());
        take_refused_save();
        assert!(is_locked(&manager.save_connections(&[connection("b")])));
        assert!(take_refused_save());
        assert!(is_locked(&manager.save_groups(&[])));
        assert!(manager.set_app_lock(&secret(TWO), 0, true, true).is_err());
        assert!(manager.remove_app_lock().is_err());
        assert_eq!(read(dir.path(), "connections.toml"), before);
        assert!(!dir.path().join("groups.toml").exists());
    }

    #[test]
    fn a_process_with_an_outdated_key_follows_the_disk() {
        let (manager, dir) = encrypted();
        let outdated = unlocked().get(dir.path()).cloned().unwrap();
        let pretend = || {
            unlocked().insert(dir.path().to_path_buf(), outdated.clone());
        };

        // Turned off elsewhere: plaintext again, no matter the key still held.
        manager.remove_app_lock().unwrap();
        pretend();
        manager.save_connections(&[connection("b")]).unwrap();
        assert!(read(dir.path(), "connections.toml").contains(HOST));

        // Turned on again elsewhere, with another key: hands off.
        manager.remove_app_lock().unwrap();
        encrypt(&manager, TWO);
        pretend();
        assert!(is_locked(&manager.load_connections()));
        assert!(is_locked(&manager.save_connections(&[])));
    }

    #[test]
    fn a_file_passed_off_as_another_is_refused_and_a_copy_renamed_back_is_not() {
        let (manager, dir) = encrypted();
        manager.save_groups(&[]).unwrap();
        let copy = dir.path().join("connections.toml.0.99.0.bak");
        fs::copy(dir.path().join("connections.toml"), &copy).unwrap();
        fs::copy(&copy, dir.path().join("groups.toml")).unwrap();
        assert!(matches!(
            manager.load_groups(),
            Err(ConfigError::Deserialize(_))
        ));
        fs::rename(&copy, dir.path().join("connections.toml")).unwrap();
        assert_eq!(names(&manager), ["a"]);
    }

    #[test]
    fn a_damaged_or_newer_file_is_an_error() {
        let (manager, dir) = encrypted();
        let path = dir.path().join("connections.toml");
        let good = read(dir.path(), "connections.toml");
        let body = good.find('\n').unwrap() + 1;
        let mut flipped = good.clone();
        let other = if good[body..].starts_with('A') {
            "B"
        } else {
            "A"
        };
        flipped.replace_range(body..=body, other);
        for damaged in [flipped.as_str(), &good[..body], &good[..body + 40]] {
            fs::write(&path, damaged).unwrap();
            assert!(
                matches!(manager.load_connections(), Err(ConfigError::Deserialize(_))),
                "{damaged}"
            );
        }
        let newer = good.replacen(MAGIC, "RUSTCONN-ENCRYPTED-2 ", 1);
        fs::write(&path, &newer).unwrap();
        assert!(is_locked(&manager.load_connections()));
        assert!(is_locked(&manager.save_connections(&[])));
        assert_eq!(read(dir.path(), "connections.toml"), newer);
    }

    /// Settings of another password are not garbage to put aside; damaged ones are.
    #[test]
    fn startup_puts_damaged_settings_aside_and_leaves_locked_ones_alone() {
        let (manager, dir) = plain();
        manager.save_settings(&AppSettings::default()).unwrap();
        encrypt(&manager, ONE);
        let before = read(dir.path(), "config.toml");

        let locked_out = restarted(dir.path());
        let (settings, kept) = locked_out.load_startup_settings();
        assert!(kept.is_empty(), "{kept:?}");
        assert!(locked_out.save_settings(&settings).is_err());
        assert_eq!(read(dir.path(), "config.toml"), before);

        assert!(unlock(&manager, ONE));
        fs::write(dir.path().join("config.toml"), &before[..before.len() / 2]).unwrap();
        assert_eq!(manager.load_startup_settings().1.len(), 1);
    }

    /// `connections.toml` is what stops a RustConn without this feature at startup,
    /// so it has to be there, and must not parse as an empty list.
    #[test]
    fn an_older_rustconn_always_meets_a_file_it_cannot_parse() {
        let (manager, dir) = plain();
        encrypt(&manager, ONE);
        let text = read(dir.path(), "connections.toml");
        assert!(toml::from_str::<toml::Table>(&text).is_err());
        assert!(names(&manager).is_empty());
    }

    #[test]
    fn a_newer_versions_encrypted_file_is_backed_up_and_readable_again() {
        let (manager, dir) = encrypted();
        let path = dir.path().join("history.toml");
        let newer = "written_by = \"99.0.0\"\nentries = []\n";
        manager.write_private_file(&path, newer).unwrap();
        manager.save_history(&[]).unwrap();
        let copy = dir.path().join("history.toml.99.0.0.bak");
        assert_encrypted(dir.path(), "history.toml.99.0.0.bak");
        assert_eq!(*manager.read_private_file(&copy).unwrap().unwrap(), newer);
    }

    /// A plaintext file where the others are encrypted is accepted, so that an
    /// interrupted switch-over stays readable. Whoever can write the directory could
    /// also have put it there, so the user is told once per file.
    #[test]
    fn a_plain_file_among_encrypted_ones_is_noted() {
        let (manager, dir) = encrypted();
        assert!(manager.take_notices().is_empty());
        fs::write(dir.path().join("connections.toml"), "connections = []\n").unwrap();
        assert!(names(&manager).is_empty());
        assert!(names(&manager).is_empty());
        assert_eq!(
            manager.take_notices(),
            [Notice::PlainFile("connections.toml".to_string())]
        );
        assert!(manager.take_notices().is_empty());

        // The next save puts it right, and nothing is noted for it again.
        manager.save_connections(&[connection("b")]).unwrap();
        assert_encrypted(dir.path(), "connections.toml");
        assert_eq!(names(&manager), ["b"]);
        assert!(manager.take_notices().is_empty());

        // Without encryption, plaintext is what is expected.
        manager.remove_app_lock().unwrap();
        assert_eq!(names(&manager), ["b"]);
        assert!(manager.take_notices().is_empty());
    }

    #[test]
    fn a_damaged_copy_does_not_keep_the_encryption_on_but_a_damaged_file_does() {
        let (manager, dir) = encrypted();
        let good = read(dir.path(), "connections.toml");
        let damaged = &good[..good.len() / 2];
        let copy = "connections.toml.0.99.0.bak";
        fs::write(dir.path().join(copy), damaged).unwrap();
        fs::write(dir.path().join("groups.toml"), damaged).unwrap();
        assert!(manager.remove_app_lock().is_err());
        assert!(unlock(&restarted(dir.path()), ONE));

        // The lock stays, and the copy still opens with it.
        assert!(manager.take_notices().is_empty());
        fs::remove_file(dir.path().join("groups.toml")).unwrap();
        manager.remove_app_lock().unwrap();
        assert_eq!(names(&manager), ["a"]);
        assert_eq!(read(dir.path(), copy), damaged);
        // Its key is gone with the lock, so the user hears that it stays shut.
        assert_eq!(
            manager.take_notices(),
            [Notice::CopyLeftEncrypted(copy.to_string())]
        );
        // The copy left behind does not look like a missing lock.
        assert!(manager.load_app_lock().unwrap().is_none());
        manager.save_connections(&[]).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_no_lock_and_blocks_no_other_save() {
        let (manager, dir) = plain();
        // Not a file: reading it fails, for root too.
        fs::create_dir(dir.path().join("history.toml")).unwrap();
        assert!(manager.load_app_lock().unwrap().is_none());
        manager.save_connections(&[connection("a")]).unwrap();
        assert_eq!(names(&manager), ["a"]);
    }

    #[test]
    fn a_file_that_cannot_be_encrypted_is_reported_and_the_lock_still_holds() {
        let (manager, dir) = plain();
        manager.save_connections(&[connection("a")]).unwrap();
        fs::create_dir(dir.path().join("groups.toml")).unwrap();
        let saved = manager.set_app_lock(&secret(ONE), 0, true, true).unwrap();
        assert!(saved.unfinished.is_some());
        assert_encrypted(dir.path(), "connections.toml");
        assert_eq!(manager.load_app_lock().unwrap(), Some(saved.lock));
        assert!(unlock(&restarted(dir.path()), ONE));
    }

    #[test]
    fn the_watcher_tells_an_encrypted_save_of_ours_from_another_process() {
        let (manager, dir) = encrypted();
        let watcher = ConfigWatcher::new(dir.path()).unwrap();
        let reported = || {
            (0..20).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(25));
                watcher.take_changed(std::time::Duration::ZERO)
            })
        };
        manager.save_connections(&[connection("b")]).unwrap();
        assert!(!reported());
        let path = dir.path().join("connections.toml");
        let key = unlocked().get(dir.path()).cloned().unwrap().0;
        fs::write(&path, seal(&path, b"connections = []\n", &key).unwrap()).unwrap();
        assert!(reported());
        assert!(names(&manager).is_empty());
    }

    /// The merge reads what another writer saved, so it has to decrypt it; and a
    /// process that cannot decrypt it must not fall back to its own copy.
    #[test]
    fn a_merged_save_keeps_the_other_writers_encrypted_change() {
        let (manager, dir) = encrypted();
        let base = crate::config::merge::shared_base(manager.load_connections().unwrap());
        let mut theirs = manager.load_connections().unwrap();
        theirs.push(connection("theirs"));
        manager.save_connections(&theirs).unwrap();

        let mut mine = base.lock().unwrap().clone();
        mine.push(connection("mine"));
        manager
            .save_connections_merged(&base, || Some(mine.clone()))
            .unwrap();
        assert_encrypted(dir.path(), "connections.toml");
        let mut merged = names(&manager);
        merged.sort();
        assert_eq!(merged, ["a", "mine", "theirs"]);

        let before = read(dir.path(), "connections.toml");
        let locked_out = restarted(dir.path());
        let result = locked_out.save_connections_merged(&base, || Some(Vec::new()));
        assert!(is_locked(&result));
        assert_eq!(read(dir.path(), "connections.toml"), before);
    }

    /// Saves on other threads while the encryption is turned on, off and on
    /// again: each save lands on one side of a switch, so none fails, none is
    /// lost, and none is left in plain text after the last one.
    #[test]
    fn saves_racing_a_switch_over_are_neither_lost_nor_left_plain() {
        use crate::models::ConnectionGroup;
        let (manager, dir) = plain();
        let stop = AtomicBool::new(false);
        let save = |writer: usize| {
            let manager = ConfigManager::with_config_dir(dir.path().to_path_buf());
            let mut saved = 0;
            while saved == 0 || !stop.load(Ordering::Acquire) {
                saved = saved % 5 + 1;
                match writer {
                    0 => manager
                        .save_connections(&(0..saved).map(|_| connection("c")).collect::<Vec<_>>()),
                    1 => manager.save_groups(
                        &(0..saved)
                            .map(|_| ConnectionGroup::new("g".into()))
                            .collect::<Vec<_>>(),
                    ),
                    _ => manager.save_history(&[]),
                }
                .unwrap();
            }
            saved
        };
        let counts = std::thread::scope(|scope| {
            let writers = [0, 1, 2].map(|writer| scope.spawn(move || save(writer)));
            for encrypt in [true, false, true] {
                manager
                    .set_app_lock(&secret(ONE), 0, true, encrypt)
                    .unwrap();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            stop.store(true, Ordering::Release);
            writers.map(|writer| writer.join().unwrap())
        });

        for name in ["connections.toml", "groups.toml", "history.toml"] {
            assert_encrypted(dir.path(), name);
        }
        let manager = restarted(dir.path());
        assert!(unlock(&manager, ONE));
        assert_eq!(manager.load_connections().unwrap().len(), counts[0]);
        assert_eq!(manager.load_groups().unwrap().len(), counts[1]);
        assert!(manager.load_history().unwrap().is_empty());
    }

    fn backup_of(manager: &ConfigManager, dir: &Path) -> PathBuf {
        let archive = dir.join("backup.zip");
        manager.backup_to_archive(&archive).unwrap();
        archive
    }

    #[test]
    fn a_backup_from_before_a_password_change_restores_under_the_new_one() {
        let (manager, dir) = encrypted();
        let archive = backup_of(&manager, dir.path());
        encrypt(&manager, TWO);
        manager.save_connections(&[]).unwrap();
        manager.restore_from_archive(&archive).unwrap();
        assert_eq!(names(&manager), ["a"]);
        // The backup's own lock stayed in the archive.
        assert!(!unlock(&restarted(dir.path()), ONE));
    }

    #[test]
    fn an_encrypted_backup_moves_to_a_new_computer_with_its_password() {
        let (manager, dir) = encrypted();
        let mut settings = AppSettings::default();
        settings.ui.language = "uk".to_string();
        manager.save_settings(&settings).unwrap();
        let archive = backup_of(&manager, dir.path());

        let (manager, new) = plain();
        manager.save_connections(&[connection("mine")]).unwrap();
        manager.restore_from_archive(&archive).unwrap();
        assert!(read(new.path(), EARLY_UI_FILE).contains("uk"));
        // The running process cannot read them, so it must not replace them.
        assert!(is_locked(&manager.load_settings()));
        assert!(is_locked(&manager.save_connections(&[])));

        let manager = restarted(new.path());
        assert!(unlock(&manager, ONE));
        assert_eq!(names(&manager), ["a"]);
    }

    #[test]
    fn a_backup_of_another_password_changes_nothing_while_a_lock_is_set() {
        let (other, other_dir) = encrypted();
        let archive = backup_of(&other, other_dir.path());
        for encrypt in [false, true] {
            let (manager, _dir) = plain();
            manager.save_connections(&[connection("mine")]).unwrap();
            manager
                .set_app_lock(&secret("my password"), 0, true, encrypt)
                .unwrap();
            assert!(is_locked(&manager.restore_from_archive(&archive)));
            assert_eq!(names(&manager), ["mine"]);
        }
    }

    #[test]
    fn a_plaintext_backup_is_encrypted_when_restored() {
        let (source, source_dir) = plain();
        source.save_connections(&[connection("old")]).unwrap();
        // A lock without encryption stays at home.
        source.set_app_lock(&secret(TWO), 0, true, false).unwrap();
        let archive = backup_of(&source, source_dir.path());

        let (manager, dir) = encrypted();
        manager.restore_from_archive(&archive).unwrap();
        assert_encrypted(dir.path(), "connections.toml");
        assert_eq!(names(&manager), ["old"]);
        assert!(unlock(&restarted(dir.path()), ONE));

        let (manager, _dir) = plain();
        manager.restore_from_archive(&archive).unwrap();
        assert!(manager.load_app_lock().unwrap().is_none());
    }

    #[test]
    fn the_data_key_is_not_on_disk() {
        let (_, dir) = encrypted();
        let (key, _) = unlocked().get(dir.path()).cloned().unwrap();
        for entry in fs::read_dir(dir.path()).unwrap().flatten() {
            let text = String::from_utf8_lossy(&fs::read(entry.path()).unwrap()).into_owned();
            assert!(!text.contains(&BASE64.encode(key.key.as_slice())));
        }
    }
}
