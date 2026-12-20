//! Pass (password-store) backend for Unix password manager
//!
//! This module implements credential storage using the standard Unix password
//! manager "pass" (passwordstore.org). Pass uses GPG encryption and git-backed
//! storage, making it ideal for command-line users.

use std::process::Stdio;

use async_trait::async_trait;
use secrecy::SecretString;
use tokio::process::Command;

use super::backend::SecretBackend;
use super::entries::{EntryDetails, VaultEntrySummary, note_field};
use crate::error::{SecretError, SecretResult};
use crate::models::Credentials;

/// Pass (password-store) backend for Unix password manager
///
/// This backend uses the `pass` command-line utility which stores passwords
/// in GPG-encrypted files organized in a directory hierarchy, typically
/// at ~/.password-store/. Each password is stored in a separate file.
pub struct PassBackend {
    /// Optional custom password store directory (defaults to ~/.password-store)
    store_dir: Option<String>,
    /// When true, every mutating operation is refused with
    /// [`SecretError::ReadOnly`] and the store is left untouched.
    read_only: bool,
    /// When true, a missed `rustconn/<id>/<field>` read falls back to
    /// `<id>/<field>` at the store root, so an entry the user keeps outside the
    /// `rustconn/` subtree is still found. Writes stay `rustconn/`-prefixed.
    root_search: bool,
    /// The `pass` program to run; a stub in tests.
    program: String,
}

impl Default for PassBackend {
    fn default() -> Self {
        Self::new(None)
    }
}

impl PassBackend {
    /// Creates a new Pass backend
    ///
    /// # Arguments
    /// * `store_dir` - Optional custom password store directory
    ///
    /// # Returns
    /// A new `PassBackend` instance
    #[must_use]
    pub fn new(store_dir: Option<String>) -> Self {
        Self {
            store_dir,
            read_only: false,
            root_search: false,
            program: "pass".to_string(),
        }
    }

    /// Runs `program` instead of `pass`, so a test can drive the backend
    /// through a stub.
    #[cfg(test)]
    fn with_program(mut self, program: String) -> Self {
        self.program = program;
        self
    }

    /// Puts the backend in read-only mode, where `store` and `delete` are
    /// refused with [`SecretError::ReadOnly`] and the store is never mutated.
    #[must_use]
    pub const fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Widens credential reads: when a `rustconn/<id>/<field>` lookup misses,
    /// `retrieve` also tries `<id>/<field>` at the store root (no `rustconn/`
    /// prefix), so an entry the user keeps outside the `rustconn/` subtree is
    /// still found. Writes stay `rustconn/`-prefixed and are unaffected.
    #[must_use]
    pub const fn with_root_search(mut self, root_search: bool) -> Self {
        self.root_search = root_search;
        self
    }

    /// Creates a `PassBackend` from an optional store directory path.
    ///
    /// Convenience constructor that converts `PathBuf` to `String`.
    /// Avoids code duplication across GUI and CLI crates.
    #[must_use]
    pub fn from_path(store_dir: Option<&std::path::Path>) -> Self {
        Self::new(store_dir.map(|p| p.to_string_lossy().to_string()))
    }

    /// Creates a `PassBackend` from secret settings.
    ///
    /// Extracts `pass_store_dir` from the provided settings and applies the
    /// `pass_read_only` / `pass_root_search` toggles so the persisted choice
    /// reaches the backend. `from_path` already carries the store directory, so
    /// `pass_store_dir` still flows through unchanged.
    #[must_use]
    pub fn from_secret_settings(settings: &crate::config::SecretSettings) -> Self {
        Self::from_path(settings.pass_store_dir.as_deref())
            .with_read_only(settings.pass_read_only)
            .with_root_search(settings.pass_root_search)
    }

    /// Creates a `PassBackend` from app settings.
    ///
    /// Extracts `pass_store_dir` from the app settings' secrets section.
    #[must_use]
    pub fn from_app_settings(settings: &crate::config::AppSettings) -> Self {
        Self::from_secret_settings(&settings.secrets)
    }

    /// Builds the pass path for a connection's credential field
    ///
    /// Structure: `rustconn/<connection_id>/<field>`
    /// Where field is one of: username, password, domain. A legacy
    /// `key_passphrase` entry an earlier release stored is never read, written
    /// or removed.
    #[expect(
        clippy::unused_self,
        reason = "method is part of a uniform helper API where most operations need &self; keeping &self preserves the consistent signature"
    )]
    fn build_pass_path(&self, connection_id: &str, field: &str) -> String {
        // Sanitize connection_id to prevent path traversal (e.g. "../../other")
        let safe_id = connection_id.replace(['/', '\\', '.'], "_");
        let safe_field = field.replace(['/', '\\', '.'], "_");
        format!("rustconn/{safe_id}/{safe_field}")
    }

    /// Builds the root-search fallback path `<connection_id>/<field>` — the same
    /// entry WITHOUT the `rustconn/` prefix, for an entry the user keeps at the
    /// store root.
    ///
    /// Applies the identical path-traversal sanitization as
    /// [`Self::build_pass_path`]; the only difference is the dropped `rustconn/`
    /// prefix. Pure (no `self` state read) so the root-widening path shape is
    /// unit-tested without the `pass` CLI.
    #[expect(
        clippy::unused_self,
        reason = "mirrors build_pass_path's uniform &self helper signature"
    )]
    fn build_root_path(&self, connection_id: &str, field: &str) -> String {
        let safe_id = connection_id.replace(['/', '\\', '.'], "_");
        let safe_field = field.replace(['/', '\\', '.'], "_");
        format!("{safe_id}/{safe_field}")
    }

    /// Sets up the Command with optional PASSWORD_STORE_DIR
    fn setup_command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        // The caller bounds each call with a timeout and drops the future; without
        // this, `pass`/`gpg` would stay behind waiting on pinentry.
        cmd.kill_on_drop(true);
        cmd.env("PATH", crate::cli_download::get_extended_path());
        if let Some(ref dir) = self.store_dir {
            cmd.env("PASSWORD_STORE_DIR", dir);
        }
        cmd
    }

    /// Stores a value using pass insert
    async fn store_value(&self, connection_id: &str, field: &str, value: &str) -> SecretResult<()> {
        let path = self.build_pass_path(connection_id, field);

        let mut child = self
            .setup_command()
            .arg("insert")
            .arg("--force") // Overwrite if exists
            .arg("--multiline")
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| SecretError::Pass(format!("Failed to spawn pass: {e}")))?;

        // Write the secret to stdin and close it
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin
                .write_all(value.as_bytes())
                .await
                .map_err(|e| SecretError::Pass(format!("Failed to write secret: {e}")))?;
            stdin
                .write_all(b"\n")
                .await
                .map_err(|e| SecretError::Pass(format!("Failed to write newline: {e}")))?;
            // Close stdin to signal EOF for --multiline
            drop(stdin);
        }

        let output = child
            .wait_with_output()
            .await
            .map_err(|e| SecretError::Pass(format!("Failed to wait for pass: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SecretError::StoreFailed(format!(
                "pass insert failed: {stderr}"
            )));
        }

        Ok(())
    }

    /// Retrieves a value using pass show, widening to the connection's host and
    /// name aliases at the store root when root-search is on (issue #353). The
    /// scoped `rustconn/<id>/<field>` lookup still wins first. When root-search
    /// is on, a scoped miss falls back to `<candidate>/<field>` at the store
    /// root for each candidate (the connection id first, then the supplied
    /// host/name aliases), so an entry the user keeps outside the `rustconn/`
    /// subtree and titled by host or name is still found. Reads only — writes
    /// stay `rustconn/`-prefixed. With `aliases` empty, behaviour is
    /// byte-identical to the id-only scoped-then-root lookup.
    async fn retrieve_value_with_aliases(
        &self,
        connection_id: &str,
        aliases: &[&str],
        field: &str,
    ) -> SecretResult<Option<String>> {
        // Scoped lookup first — unchanged behaviour. Found-first for back-compat:
        // a `rustconn/`-scoped entry wins over an identically-named one at the
        // store root.
        let scoped = self
            .show_path(&self.build_pass_path(connection_id, field))
            .await?;
        if scoped.is_some() {
            return Ok(scoped);
        }

        // Root-search fallback: only on a scoped miss, and only when enabled,
        // look up `<candidate>/<field>` at the store root (no `rustconn/`
        // prefix) for the connection id and each alias (host/name). This widens
        // READS only — `store`/`delete` stay `rustconn/`-prefixed. When
        // root-search is off, behaviour is byte-identical to the scoped-only
        // lookup above.
        if self.root_search {
            // Candidate order: id first (back-compat), then aliases;
            // de-duplicated case-insensitively, blanks dropped. Empty aliases
            // reduces to the single-id root fallback that was here before.
            let mut candidates: Vec<&str> = Vec::with_capacity(1 + aliases.len());
            for cand in std::iter::once(connection_id).chain(aliases.iter().copied()) {
                let cand = cand.trim();
                if !cand.is_empty() && !candidates.iter().any(|c| c.eq_ignore_ascii_case(cand)) {
                    candidates.push(cand);
                }
            }
            for cand in candidates {
                if let Some(value) = self.show_path(&self.build_root_path(cand, field)).await? {
                    return Ok(Some(value));
                }
            }
        }

        Ok(None)
    }

    /// The password store's directory: the configured one, else
    /// `$PASSWORD_STORE_DIR`, else `~/.password-store`.
    fn store_root(&self) -> Option<std::path::PathBuf> {
        if let Some(dir) = self.store_dir.as_deref().filter(|d| !d.trim().is_empty()) {
            return Some(std::path::PathBuf::from(dir));
        }
        if let Some(dir) = std::env::var_os("PASSWORD_STORE_DIR").filter(|d| !d.is_empty()) {
            return Some(dir.into());
        }
        dirs::home_dir().map(|home| home.join(".password-store"))
    }

    /// Every entry of the store outside `rustconn/` (the passwords `RustConn`
    /// saved itself), by path. Reads file names only: nothing is decrypted.
    fn list_store(&self) -> SecretResult<Vec<VaultEntrySummary>> {
        let Some(root) = self.store_root() else {
            return Err(SecretError::Pass("No password store directory".to_string()));
        };
        if !root.is_dir() {
            return Err(SecretError::Pass(format!(
                "No password store at {}",
                root.display()
            )));
        }
        let mut entries = Vec::new();
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in read.flatten() {
                let path = item.path();
                let name = item.file_name();
                if name.to_string_lossy().starts_with('.') {
                    continue; // .git, .gpg-id, .extensions
                }
                let Ok(kind) = item.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    pending.push(path);
                } else if let Some(id) = store_entry_id(&root, &path) {
                    let title = id.rsplit('/').next().unwrap_or(&id).to_owned();
                    let mut entry = VaultEntrySummary::new(id.clone(), title);
                    entry.organization = id.rsplit_once('/').map(|(folder, _)| folder.to_owned());
                    entries.push(entry);
                }
            }
        }
        super::entries::sort_entries(&mut entries);
        Ok(entries)
    }

    /// The whole decrypted text of entry `id`, wiped on drop; `None` when it
    /// does not exist.
    async fn show_entry(&self, id: &str) -> SecretResult<Option<zeroize::Zeroizing<String>>> {
        if !is_entry_id(id) {
            return Ok(None);
        }
        let output = tokio::time::timeout(
            super::CLI_VAULT_OP_TIMEOUT,
            self.setup_command().arg("show").arg(id).output(),
        )
        .await
        .map_err(|_| SecretError::Pass("pass show timed out".to_string()))?
        .map_err(|e| SecretError::Pass(format!("Failed to run pass: {e}")))?;
        let stdout = zeroize::Zeroizing::new(output.stdout);
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("is not in the password store") {
                return Ok(None);
            }
            return Err(SecretError::Pass(format!(
                "pass show failed: {}",
                stderr.trim()
            )));
        }
        Ok(Some(zeroize::Zeroizing::new(
            String::from_utf8_lossy(&stdout).into_owned(),
        )))
    }

    /// Runs `pass show <path>` and returns the first stored line, or `None` for
    /// a genuine miss. Shared by the scoped lookup and the root-search fallback
    /// so both treat a missing entry and a not-ready store identically.
    async fn show_path(&self, path: &str) -> SecretResult<Option<String>> {
        let output = self
            .setup_command()
            .arg("show")
            .arg(path)
            .output()
            .await
            .map_err(|e| SecretError::Pass(format!("Failed to run pass: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // Only a genuine miss is `Ok(None)`. Every non-zero exit used to be
            // one, with the stderr discarded, so an uninitialised store, a
            // missing or expired GPG key and a locked gpg-agent were all
            // indistinguishable from "no such password" — and `Ok(None)` reaches
            // the user as "Vault entry not found. You will be prompted for a
            // password", which is the wrong thing to say and gives them nothing
            // to act on. Every other backend reports a not-ready state as an
            // error, which the connect path turns into a dialog naming the
            // backend; `pass` was the only one that did not.
            //
            // `is not in the password store` is pass's own wording for a missing
            // entry, and `delete_value` below already matches on it for the same
            // reason, so this is the existing convention rather than a new guess.
            if stderr.contains("is not in the password store") {
                return Ok(None);
            }
            return Err(SecretError::Pass(format!(
                "pass show failed: {}",
                stderr.trim()
            )));
        }

        let value = String::from_utf8_lossy(&output.stdout)
            .lines()
            .next() // Pass stores the password on the first line
            .unwrap_or("")
            .trim()
            .to_string();

        if value.is_empty() {
            Ok(None)
        } else {
            Ok(Some(value))
        }
    }

    /// Shared retrieve path for both [`SecretBackend::retrieve`] and the
    /// alias-aware [`SecretBackend::retrieve_identity`]. `aliases` are the
    /// connection host/name that root-search may also match (issue #353); empty
    /// for the plain path, in which case behaviour is byte-identical to the old
    /// `retrieve`. Each field is looked up scoped-first then root-widened
    /// across the candidate paths.
    async fn retrieve_with_aliases(
        &self,
        connection_id: &str,
        aliases: &[&str],
    ) -> SecretResult<Option<Credentials>> {
        let username = self
            .retrieve_value_with_aliases(connection_id, aliases, "username")
            .await?;
        let password = self
            .retrieve_value_with_aliases(connection_id, aliases, "password")
            .await?;
        let domain = self
            .retrieve_value_with_aliases(connection_id, aliases, "domain")
            .await?;
        // A key passphrase an earlier release stored is not read: SSH login
        // must not depend on the vault.

        // If nothing was found, return None
        if username.is_none() && password.is_none() && domain.is_none() {
            return Ok(None);
        }

        Ok(Some(Credentials {
            username,
            password: password.map(SecretString::from),
            domain,
        }))
    }

    /// Deletes a value using pass rm
    async fn delete_value(&self, connection_id: &str, field: &str) -> SecretResult<()> {
        let path = self.build_pass_path(connection_id, field);

        let output = self
            .setup_command()
            .arg("rm")
            .arg("--force") // Don't prompt for confirmation
            .arg(&path)
            .output()
            .await
            .map_err(|e| SecretError::Pass(format!("Failed to run pass: {e}")))?;

        if !output.status.success() {
            // It's okay if the file doesn't exist
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.contains("is not in the password store") {
                return Err(SecretError::DeleteFailed(format!(
                    "pass rm failed: {stderr}"
                )));
            }
        }

        Ok(())
    }

    /// Deletes the entire connection directory if empty
    async fn cleanup_directory(&self, connection_id: &str) -> SecretResult<()> {
        use std::path::PathBuf;

        // Determine the password store directory
        let store_dir = if let Some(ref custom_dir) = self.store_dir {
            PathBuf::from(custom_dir)
        } else if let Some(home) = dirs::home_dir() {
            // Default is ~/.password-store
            home.join(".password-store")
        } else {
            // Fallback if home directory cannot be determined
            PathBuf::from(".password-store")
        };

        // Try to remove the connection directory (will only succeed if empty)
        let conn_dir = store_dir.join("rustconn").join(connection_id);
        let _ = tokio::fs::remove_dir(&conn_dir).await;

        // Try to remove rustconn directory if empty
        let rustconn_dir = store_dir.join("rustconn");
        let _ = tokio::fs::remove_dir(&rustconn_dir).await;

        Ok(())
    }
}

/// The keys of the username line in an entry, after the password: `pass`
/// itself sets no convention, these are the ones its browser extensions read.
const USERNAME_KEYS: &[&str] = &["user", "username", "login", "email"];

/// The keys of the URL line in an entry.
const URL_KEYS: &[&str] = &["url", "uri", "website", "host"];

/// The id `pass` knows the entry file `path` by: its path under `root`
/// without `.gpg`. `None` for other files and for `RustConn`'s own subtree.
fn store_entry_id(root: &std::path::Path, path: &std::path::Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let id = relative.to_str()?.strip_suffix(".gpg")?.replace('\\', "/");
    (is_entry_id(&id) && !id.starts_with("rustconn/")).then_some(id)
}

/// Whether `id` is safe to hand to `pass show`: the check every backend
/// makes ([`crate::models::VaultEntryRef::id_is_safe`]), then relative and
/// without `..`, since it is a path in the store.
fn is_entry_id(id: &str) -> bool {
    crate::models::VaultEntryRef::id_is_safe(id)
        && !id.starts_with('/')
        && !id.split('/').any(|part| part.is_empty() || part == "..")
}

#[async_trait]
impl SecretBackend for PassBackend {
    fn lists_entries(&self) -> bool {
        true
    }

    async fn list_login_entries(&self) -> SecretResult<Vec<VaultEntrySummary>> {
        self.list_store()
    }

    async fn entry_details(&self, entry: &VaultEntrySummary) -> SecretResult<EntryDetails> {
        let Some(text) = self.show_entry(&entry.id).await? else {
            return Ok(entry.details());
        };
        let fields = text.split_once('\n').map_or("", |(_, rest)| rest);
        Ok(EntryDetails {
            username: note_field(fields, USERNAME_KEYS).map(str::to_owned),
            url: note_field(fields, URL_KEYS).map(str::to_owned),
        })
    }

    async fn retrieve_entry(&self, id: &str) -> SecretResult<Option<Credentials>> {
        let Some(text) = self.show_entry(id).await? else {
            return Ok(None);
        };
        let (password, fields) = text.split_once('\n').unwrap_or((text.as_str(), ""));
        let password = password.trim_end_matches('\r');
        Ok(Some(Credentials {
            username: note_field(fields, USERNAME_KEYS).map(str::to_owned),
            password: (!password.is_empty()).then(|| SecretString::from(password.to_owned())),
            domain: None,
        }))
    }

    async fn store(&self, connection_id: &str, credentials: &Credentials) -> SecretResult<()> {
        self.ensure_writable()?;
        // Store username if present
        if let Some(username) = &credentials.username {
            self.store_value(connection_id, "username", username)
                .await?;
        }

        // Store password if present
        if let Some(password) = credentials.expose_password() {
            self.store_value(connection_id, "password", password)
                .await?;
        }

        // Store domain if present
        if let Some(domain) = &credentials.domain {
            self.store_value(connection_id, "domain", domain).await?;
        }

        Ok(())
    }

    async fn retrieve(&self, connection_id: &str) -> SecretResult<Option<Credentials>> {
        self.retrieve_with_aliases(connection_id, &[]).await
    }

    async fn retrieve_identity(
        &self,
        identity: super::backend::LookupIdentity<'_>,
    ) -> SecretResult<Option<Credentials>> {
        let aliases = identity.aliases();
        self.retrieve_with_aliases(identity.key, &aliases).await
    }

    async fn delete(&self, connection_id: &str) -> SecretResult<()> {
        self.ensure_writable()?;
        // Delete all stored values for this connection
        // Ignore errors for individual fields (they might not exist)
        let _ = self.delete_value(connection_id, "username").await;
        let _ = self.delete_value(connection_id, "password").await;
        // A `key_passphrase` entry an earlier release stored is left alone: a
        // rename or move is retrieve + store + delete, so removing it here
        // would destroy the only copy (secrets-guide.md).
        let _ = self.delete_value(connection_id, "domain").await;

        // Try to clean up empty directories; one still holding a legacy
        // `key_passphrase` entry stays.
        let _ = self.cleanup_directory(connection_id).await;

        Ok(())
    }

    async fn is_available(&self) -> bool {
        // In-process PATH lookup: no process spawn per secret operation.
        crate::which::is_available("pass")
    }

    fn backend_id(&self) -> &'static str {
        "pass"
    }

    fn display_name(&self) -> &'static str {
        "Pass (Unix Password Manager)"
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn searches_from_root(&self) -> bool {
        self.root_search
    }
}

impl std::fmt::Debug for PassBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PassBackend")
            .field("store_dir", &self.store_dir)
            .field("read_only", &self.read_only)
            .field("root_search", &self.root_search)
            .field("program", &self.program)
            .finish()
    }
}

#[cfg(test)]
mod debug_tests {
    use super::*;

    #[test]
    fn store_listing_takes_gpg_files_outside_rustconn() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        for path in ["servers/db01.gpg", "rustconn/abc/password.gpg", "web.gpg"] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, b"x").expect("write");
        }
        std::fs::write(root.join(".gpg-id"), b"key").expect("write");
        let backend = PassBackend::new(Some(root.display().to_string()));
        let entries = backend.list_store().expect("listing");
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["servers/db01", "web"]);
        assert_eq!(entries[0].name, "db01");
        assert_eq!(entries[0].organization.as_deref(), Some("servers"));
    }

    #[test]
    fn entry_ids_cannot_escape_the_store() {
        assert!(is_entry_id("servers/db01"));
        for bad in ["", "../x", "a/../b", "/etc/passwd", "-x", "a//b"] {
            assert!(!is_entry_id(bad), "{bad}");
        }
    }

    #[test]
    fn debug_does_not_leak_secret() {
        // PassBackend stores no secrets — the password store directory
        // path is non-secret. The test ensures that future additions
        // (e.g. cached GPG passphrase) cannot leak through Debug.
        let backend = PassBackend::new(Some("/tmp/fake-store-hunter2".to_string()));
        let rendered = format!("{backend:?}");
        assert!(rendered.contains("PassBackend"));
        // The store dir is not a secret, so it may appear; but the
        // rendered output must not gain new fields containing passwords.
        // Sentinel: ensure we are still rendering only known fields.
        assert!(
            rendered.contains("store_dir"),
            "unexpected Debug shape: {rendered}"
        );
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;
    use crate::error::SecretError;
    use crate::models::Credentials;

    #[test]
    fn with_read_only_sets_capability() {
        assert!(!PassBackend::new(None).is_read_only());
        assert!(PassBackend::new(None).with_read_only(true).is_read_only());
    }

    #[tokio::test]
    async fn read_only_refuses_store_before_touching_the_store() {
        // The guard is the first line of store(), so it short-circuits with
        // ReadOnly whether or not `pass` is installed — a deterministic test
        // that does not depend on the environment.
        let backend = PassBackend::new(Some("/nonexistent/store".to_string())).with_read_only(true);
        let err = backend
            .store("conn-1", &Credentials::default())
            .await
            .unwrap_err();
        assert!(
            matches!(err, SecretError::ReadOnly(name) if name == "Pass (Unix Password Manager)")
        );
    }

    #[tokio::test]
    async fn read_only_refuses_delete() {
        let backend = PassBackend::new(Some("/nonexistent/store".to_string())).with_read_only(true);
        let err = backend.delete("conn-1").await.unwrap_err();
        assert!(matches!(err, SecretError::ReadOnly(_)));
    }
}

#[cfg(test)]
mod root_search_tests {
    use super::*;

    #[test]
    fn searches_from_root_defaults_false_and_builder_toggles_it() {
        assert!(!PassBackend::new(None).searches_from_root());
        assert!(
            PassBackend::new(None)
                .with_root_search(true)
                .searches_from_root()
        );
        // Setting it back to false is honoured.
        assert!(
            !PassBackend::new(None)
                .with_root_search(true)
                .with_root_search(false)
                .searches_from_root()
        );
    }

    #[test]
    fn read_only_and_root_search_are_independent() {
        let both = PassBackend::new(None)
            .with_read_only(true)
            .with_root_search(true);
        assert!(both.is_read_only());
        assert!(both.searches_from_root());
    }

    /// The two path builders are the whole of the root-search widening for pass
    /// (`retrieve_value` only chooses scoped-first then root on a miss), so
    /// unit-testing the path shapes covers the logic without the `pass` CLI.
    /// The scoped path keeps the `rustconn/` prefix; the root path drops it;
    /// both apply the same path-traversal sanitization.
    #[test]
    fn scoped_path_keeps_prefix_and_root_path_drops_it() {
        let backend = PassBackend::new(None);

        assert_eq!(
            backend.build_pass_path("conn-1", "password"),
            "rustconn/conn-1/password"
        );
        assert_eq!(
            backend.build_root_path("conn-1", "password"),
            "conn-1/password"
        );
    }

    /// Both builders must neutralise path-traversal characters identically, so
    /// the root fallback cannot be a traversal the scoped form rejected.
    #[test]
    fn both_builders_sanitize_traversal_characters() {
        let backend = PassBackend::new(None);

        // `.`, `/` and `\` all collapse to `_` in both id and field, so
        // `../etc` becomes `___etc` (two dots + one slash) and `pass/word`
        // becomes `pass_word`.
        assert_eq!(
            backend.build_pass_path("../etc", "pass/word"),
            "rustconn/___etc/pass_word"
        );
        assert_eq!(
            backend.build_root_path("../etc", "pass/word"),
            "___etc/pass_word"
        );
    }

    /// Issue #353: the root-search fallback tries `<candidate>/<field>` at the
    /// store root for the connection id AND each host/name alias, so an entry
    /// titled by host or name is found. The root path for each alias is the
    /// alias (sanitized) joined to the field — distinct from the id's root path
    /// — which is the whole of the per-candidate widening
    /// (`retrieve_value_with_aliases` only iterates these paths). A host (with a
    /// dot) is sanitized the same way as any other candidate.
    #[test]
    fn root_paths_cover_id_host_and_name_aliases() {
        let backend = PassBackend::new(None);

        // The connection id (back-compat), still the first candidate tried.
        assert_eq!(
            backend.build_root_path("conn-1", "password"),
            "conn-1/password"
        );
        // A host alias — the `.` in a hostname is sanitized to `_`, exactly as
        // the scoped builder would, so host and scoped share one sanitizer.
        assert_eq!(
            backend.build_root_path("db.example.com", "password"),
            "db_example_com/password"
        );
        // A name alias.
        assert_eq!(
            backend.build_root_path("Prod Database", "username"),
            "Prod Database/username"
        );
        // Each candidate's root path is distinct from the scoped `rustconn/`
        // path, so an alias entry is never already caught by the scoped pass.
        assert_ne!(
            backend.build_root_path("db.example.com", "password"),
            backend.build_pass_path("conn-1", "password")
        );
    }
}

#[cfg(test)]
#[cfg(unix)]
mod legacy_passphrase_tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::*;

    /// A plain-file stand-in for `pass`: `show`, `insert --force --multiline`
    /// and `rm --force` on `$PASSWORD_STORE_DIR/<path>.gpg`, with pass's own
    /// "is not in the password store" wording for a missing entry.
    const STUB_PASS: &str = "#!/bin/sh\n\
        miss() { echo \"Error: $1 is not in the password store.\" >&2; exit 1; }\n\
        case \"$1\" in\n\
          show) f=\"$PASSWORD_STORE_DIR/$2.gpg\"; [ -f \"$f\" ] || miss \"$2\"; cat \"$f\" ;;\n\
          insert) f=\"$PASSWORD_STORE_DIR/$4.gpg\"; mkdir -p \"${f%/*}\"; cat > \"$f\" ;;\n\
          rm) f=\"$PASSWORD_STORE_DIR/$3.gpg\"; [ -f \"$f\" ] || miss \"$3\"; rm \"$f\" ;;\n\
          *) exit 2 ;;\n\
        esac\n";

    const LEGACY_SECRET: &str = "legacy-key-passphrase-sentinel";

    fn write_entry(store: &Path, path: &str, value: &str) {
        let file = store.join(format!("{path}.gpg"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, format!("{value}\n")).unwrap();
    }

    /// A key move (rename, group move, protocol change, legacy-key migration)
    /// is `retrieve(old)`, `store(new)`, `delete(old)`. The legacy passphrase
    /// entry an earlier release stored must come out of that untouched: not
    /// read into the credentials, not copied, and not removed with the rest.
    #[tokio::test]
    async fn key_move_leaves_legacy_passphrase_entry_in_place() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = dir.path().join("store");
        let stub = dir.path().join("pass");
        std::fs::write(&stub, STUB_PASS).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o700)).unwrap();

        write_entry(&store, "rustconn/old/username", "alice");
        write_entry(&store, "rustconn/old/password", "hunter2");
        write_entry(&store, "rustconn/old/key_passphrase", LEGACY_SECRET);

        let backend = PassBackend::new(Some(store.to_string_lossy().into_owned()))
            .with_program(stub.to_string_lossy().into_owned());

        // ETXTBSY race: a just-written stub can still be held open for write
        // by a fork in a parallel test, so the first exec may fail with "Text
        // file busy". A harness artefact, not a backend bug: retry on it.
        let mut attempts = 0;
        let creds = loop {
            attempts += 1;
            match backend.retrieve("old").await {
                Ok(creds) => break creds.expect("the old entry is found"),
                Err(e) if e.to_string().contains("Text file busy") && attempts < 10 => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(e) => panic!("retrieve through the stub pass: {e:?}"),
            }
        };
        assert_eq!(creds.username.as_deref(), Some("alice"));
        assert_eq!(creds.expose_password(), Some("hunter2"));
        assert!(!format!("{creds:?}").contains(LEGACY_SECRET));

        backend.store("new", &creds).await.unwrap();
        backend.delete("old").await.unwrap();

        let legacy = store.join("rustconn/old/key_passphrase.gpg");
        assert_eq!(
            std::fs::read_to_string(&legacy).unwrap(),
            format!("{LEGACY_SECRET}\n"),
            "the legacy entry stays where it was"
        );
        assert!(!store.join("rustconn/old/password.gpg").exists());
        assert!(!store.join("rustconn/old/username.gpg").exists());
        assert!(store.join("rustconn/new/password.gpg").exists());
        assert!(
            !store.join("rustconn/new/key_passphrase.gpg").exists(),
            "nothing writes a key passphrase"
        );
    }
}
