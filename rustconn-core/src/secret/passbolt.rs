//! Passbolt CLI backend for password management
//!
//! This module implements credential storage using the Passbolt CLI
//! (`passbolt` / `go-passbolt-cli`). Passbolt is an open-source
//! password manager for teams with a server-based architecture.
//!
//! # Prerequisites
//!
//! The Passbolt CLI must be installed and configured:
//! ```bash
//! passbolt configure --serverAddress https://passbolt.example.org \
//!     --userPrivateKeyFile 'key.asc'
//! ```
//!
//! A passphrase given to [`PassboltBackend::with_user_password`] reaches the CLI
//! through its environment, never its argv.
//!
//! # Resources
//!
//! Credentials are stored as Passbolt "resources" with the naming
//! convention `RustConn: {connection_id}`. Each resource stores
//! username in the name/description and password as the secret.

use std::process::Stdio;

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use tokio::process::Command;

use super::backend::SecretBackend;
use super::entries::VaultEntrySummary;

/// Environment variable go-passbolt-cli reads `userPassword` from.
const USER_PASSWORD_ENV: &str = "USERPASSWORD";
use super::serde_helpers::serde_error_kind;
use crate::error::{SecretError, SecretResult};
use crate::models::Credentials;

/// Ceiling on a single `passbolt` CLI invocation that reaches the server.
///
/// `go-passbolt-cli` talks to a remote Passbolt server for every real
/// operation, so a slow or unreachable host would otherwise block the caller
/// forever. Nothing bounded these calls before. Thirty seconds matches the
/// Bitwarden and 1Password backends: long enough for a genuine round-trip,
/// short enough to fail while the user is still watching. Local `--version`
/// availability probes are left unbounded — they never touch the network.
const PASSBOLT_INVOCATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Passbolt CLI backend
///
/// Uses the `passbolt` command-line tool (go-passbolt-cli) to interact
/// with a Passbolt server. Requires prior configuration via
/// `passbolt configure`.
pub struct PassboltBackend {
    /// Custom server address (overrides config file)
    server_address: Option<String>,
    /// GPG private key passphrase (overrides config file)
    user_password: Option<SecretString>,
    /// When true, every mutating operation is refused with
    /// [`SecretError::ReadOnly`] and the vault is left untouched.
    read_only: bool,
    /// When true, credential reads also match a resource whose name equals the
    /// bare connection id, not only the `RustConn: {id}` convention, so a
    /// resource the user keeps outside RustConn's naming is still found. Writes
    /// are unaffected.
    root_search: bool,
}

/// Passbolt resource from JSON output
#[derive(Debug, Deserialize)]
struct PassboltResource {
    #[serde(alias = "ID")]
    id: String,
    #[serde(alias = "Name")]
    name: String,
    #[serde(rename = "username", alias = "Username", default)]
    username: Option<String>,
    #[serde(rename = "uri", alias = "URI", default)]
    uri: Option<String>,
}

/// Passbolt resource detail (from `get resource`)
#[derive(Debug, Deserialize)]
struct PassboltResourceDetail {
    #[serde(rename = "id", alias = "ID", default)]
    _id: Option<String>,
    #[serde(rename = "name", alias = "Name", default)]
    _name: Option<String>,
    #[serde(rename = "username", alias = "Username", default)]
    username: Option<String>,
    #[serde(
        rename = "password",
        alias = "Password",
        default,
        deserialize_with = "super::serde_helpers::deserialize_optional_secret"
    )]
    password: Option<SecretString>,
    #[serde(rename = "uri", alias = "URI", default)]
    _uri: Option<String>,
    #[serde(rename = "description", alias = "Description", default)]
    _description: Option<String>,
    #[serde(rename = "folder_parent_id", default)]
    _folder_parent_id: Option<String>,
}

/// Passbolt version information
#[derive(Debug, Clone)]
pub struct PassboltVersion {
    /// CLI version string
    pub version: String,
    /// Whether CLI is installed
    pub installed: bool,
}

/// Passbolt status information
#[derive(Debug, Clone)]
pub struct PassboltStatus {
    /// Whether CLI is installed
    pub installed: bool,
    /// CLI version
    pub version: Option<String>,
    /// Whether configuration exists (can connect)
    pub configured: bool,
    /// Server address from config
    pub server_address: Option<String>,
    /// Status message for display
    pub status_message: String,
}

impl PassboltBackend {
    /// Creates a new Passbolt backend
    #[must_use]
    pub fn new() -> Self {
        Self {
            server_address: None,
            user_password: None,
            read_only: false,
            root_search: false,
        }
    }

    /// Creates a Passbolt backend configured from secret settings.
    ///
    /// Applies the server URL, the GPG passphrase and the
    /// `passbolt_read_only` / `passbolt_root_search` toggles. Every caller that
    /// builds this backend for a user operation goes through here, so a
    /// persisted toggle cannot be dropped by a call site that only copied the
    /// connection settings across.
    #[must_use]
    pub fn from_secret_settings(settings: &crate::config::SecretSettings) -> Self {
        let mut backend = Self::new()
            .with_read_only(settings.passbolt_read_only)
            .with_root_search(settings.passbolt_root_search);
        if let Some(ref url) = settings.passbolt_server_url {
            backend = backend.with_server_address(url.clone());
        }
        if let Some(ref passphrase) = settings.passbolt_passphrase {
            backend = backend.with_user_password(passphrase.clone());
        }
        backend
    }

    /// Sets a custom server address (overrides config file)
    #[must_use]
    pub fn with_server_address(mut self, address: impl Into<String>) -> Self {
        self.server_address = Some(address.into());
        self
    }

    /// Puts the backend in read-only mode, where `store` and `delete` are
    /// refused with [`SecretError::ReadOnly`] and the vault is never mutated.
    #[must_use]
    pub const fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Widens credential reads to also match a resource whose name equals the
    /// bare connection id (not only `RustConn: {id}`), so a resource the user
    /// keeps outside RustConn's naming is still found. Writes are unaffected and
    /// still create/update the `RustConn: {id}` resource.
    #[must_use]
    pub const fn with_root_search(mut self, root_search: bool) -> Self {
        self.root_search = root_search;
        self
    }

    /// Sets the GPG private key passphrase (overrides config file)
    #[must_use]
    pub fn with_user_password(mut self, passphrase: SecretString) -> Self {
        self.user_password = Some(passphrase);
        self
    }

    /// Builds a passbolt command with common flags
    fn build_command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("passbolt");
        cmd.env("PATH", crate::cli_download::get_extended_path());
        // `PASSBOLT_INVOCATION_TIMEOUT` drops the future when it fires, and
        // `tokio::process` does not kill the child on drop by default. A
        // resource password can be on this command's argv (see `store`), so an
        // orphan would leave it visible in `/proc/PID/cmdline`.
        cmd.kill_on_drop(true);
        cmd.args(args);

        if let Some(ref addr) = self.server_address {
            cmd.arg("--serverAddress").arg(addr);
        }

        if let Some(ref passphrase) = self.user_password {
            // go-passbolt-cli has no stdin input, but it reads every setting from
            // the environment too (viper `AutomaticEnv`, no prefix), so the
            // passphrase goes there: `/proc/PID/environ` is readable by the owner
            // only, whereas `/proc/PID/cmdline` is world-readable.
            cmd.env(USER_PASSWORD_ENV, passphrase.expose_secret());
        }

        // Always request JSON output for parsing
        cmd.arg("--json");

        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd
    }

    /// Removes the secret values this client passes on the command line from
    /// `text`.
    ///
    /// `go-passbolt-cli` takes both the account passphrase and the resource
    /// password as flags (see [`Self::build_command`]), and it answers a rejected
    /// invocation by quoting the invocation. That put the credential into
    /// [`SecretError::ConnectionFailed`], which callers log: `vault_ops` logs it on
    /// every failed connection and group password save, and the bulk credential
    /// transfer would have multiplied it by the number of stored passwords.
    ///
    /// Redacting at the point the error is built covers every caller, rather than
    /// asking each one to remember. Three passes, from the most to the least
    /// structural:
    ///
    /// 1. The token after a password flag in `text` is masked whatever its length
    ///    or encoding, so a quoted, escaped or one-character value is covered
    ///    without knowing it.
    /// 2. A secret of 4 or more characters is replaced wherever it appears, in
    ///    its raw and its JSON-escaped form.
    /// 3. A shorter secret is replaced only as a whole token, because as a
    ///    substring it would turn every occurrence of those characters in an
    ///    ordinary diagnostic into `***`.
    fn redact_secrets(&self, text: &str, args: &[&str]) -> String {
        /// Below this length a secret is replaced only as a whole token.
        const MIN_SUBSTRING_LEN: usize = 4;

        let mut redacted = mask_after_password_flags(text);
        // Wiped on drop: this is a function whose whole purpose is handling secret
        // values, so the copies it makes of them are the last place to be casual
        // about it.
        let mut secrets: Vec<zeroize::Zeroizing<String>> = Vec::new();

        if let Some(ref passphrase) = self.user_password {
            secrets.push(zeroize::Zeroizing::new(
                passphrase.expose_secret().to_owned(),
            ));
        }
        // Values that follow a password-bearing flag. Taken from the argv this
        // call actually built, so a new flag added to `store` is covered as soon
        // as it is named here rather than silently leaking.
        for pair in args.windows(2) {
            if PASSWORD_FLAGS.contains(&pair[0]) {
                secrets.push(zeroize::Zeroizing::new(pair[1].to_owned()));
            }
        }

        for secret in &secrets {
            if secret.is_empty() {
                continue;
            }
            if secret.len() >= MIN_SUBSTRING_LEN {
                redacted = redacted.replace(secret.as_str(), "***");
                // The form a JSON or Go `%q` dump would print (`\"`, `\\`, `\n`).
                if let Ok(json) = serde_json::to_string(secret.as_str()) {
                    let escaped = zeroize::Zeroizing::new(json);
                    if let Some(inner) = escaped
                        .strip_prefix('"')
                        .and_then(|j| j.strip_suffix('"'))
                        .filter(|inner| *inner != secret.as_str())
                    {
                        redacted = redacted.replace(inner, "***");
                    }
                }
            } else {
                redacted = replace_whole_token(&redacted, secret);
            }
        }
        redacted
    }

    /// Runs a passbolt command and returns stdout
    async fn run_command(&self, args: &[&str]) -> SecretResult<String> {
        let output = tokio::time::timeout(
            PASSBOLT_INVOCATION_TIMEOUT,
            self.build_command(args).output(),
        )
        .await
        .map_err(|_| {
            SecretError::ConnectionFailed(format!(
                "passbolt command timed out after {}s",
                PASSBOLT_INVOCATION_TIMEOUT.as_secs()
            ))
        })?
        .map_err(|e| SecretError::ConnectionFailed(format!("Failed to run passbolt: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SecretError::ConnectionFailed(format!(
                "passbolt command failed: {}",
                self.redact_secrets(&stderr, args)
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Generates a unique resource name for a connection entry
    fn entry_name(connection_id: &str) -> String {
        format!("RustConn: {connection_id}")
    }

    /// Decides whether a resource `name` matches the connection, honouring the
    /// root-search widening.
    ///
    /// The scoped form `RustConn: {connection_id}` always matches. When
    /// `root_search` is on, a resource whose name equals the bare
    /// `connection_id` matches too — this is the read-widening that finds a
    /// resource the user keeps outside RustConn's naming convention. Pure (no
    /// CLI, no `self`) so the widening logic is unit-tested deterministically.
    #[cfg(test)]
    fn name_matches(connection_id: &str, name: &str, root_search: bool) -> bool {
        name == Self::entry_name(connection_id)
            || (root_search && super::backend::root_alias_eq(name, connection_id))
    }

    /// Finds RustConn's own resource for `connection_id`, named
    /// `RustConn: {id}` — never a root-search match.
    ///
    /// `store` and `delete` use this, and must. They used to go through the
    /// root-widened lookup, so with root search on a write could land on a
    /// resource the user keeps outside RustConn — `delete` removed it for good.
    /// Root search widens reads only.
    async fn find_resource(&self, connection_id: &str) -> SecretResult<Option<PassboltResource>> {
        self.find_resource_in(connection_id, &[], false).await
    }

    /// Alias-aware form of [`Self::find_resource`] (issue #353). The scoped
    /// `RustConn: {id}` match still wins first. When root-search is on, a
    /// resource whose name equals the bare id OR any alias (connection
    /// name/host) is accepted as the fallback — matched case-insensitively and
    /// exactly, id first so a bare-id entry wins. Reads only.
    async fn find_resource_with_aliases(
        &self,
        connection_id: &str,
        aliases: &[&str],
    ) -> SecretResult<Option<PassboltResource>> {
        self.find_resource_in(connection_id, aliases, self.root_search)
            .await
    }

    /// One `passbolt list resource`, matched by name: `RustConn: {id}` first,
    /// then — only when `widen` — a bare `id` or alias.
    async fn find_resource_in(
        &self,
        connection_id: &str,
        aliases: &[&str],
        widen: bool,
    ) -> SecretResult<Option<PassboltResource>> {
        let output = self.run_command(&["list", "resource"]).await;

        // If command fails, assume no resources
        let output = match output {
            Ok(o) => o,
            Err(_) => return Ok(None),
        };

        let resources: Vec<PassboltResource> = serde_json::from_str(&output).unwrap_or_default();
        Ok(Self::pick_resource(
            resources,
            connection_id,
            aliases,
            widen,
        ))
    }

    /// The name match behind [`Self::find_resource_in`], apart from the CLI so
    /// it can be tested: `RustConn: {id}` wins; a bare id or alias counts only
    /// when `widen` — which `store` and `delete` never pass.
    fn pick_resource(
        resources: Vec<PassboltResource>,
        connection_id: &str,
        aliases: &[&str],
        widen: bool,
    ) -> Option<PassboltResource> {
        // Candidate order for the bare match: id first (back-compat), then the
        // supplied aliases; de-duplicated case-insensitively, blanks dropped.
        let mut bare_candidates: Vec<&str> = Vec::with_capacity(1 + aliases.len());
        for cand in std::iter::once(connection_id).chain(aliases.iter().copied()) {
            let cand = cand.trim();
            if !cand.is_empty() && !bare_candidates.iter().any(|c| c.eq_ignore_ascii_case(cand)) {
                bare_candidates.push(cand);
            }
        }

        // Scoped match wins first: a `RustConn: {id}` resource is preferred over
        // a bare-named one even when root-search is on, so enabling the flag
        // never changes which resource a RustConn-created entry resolves to. A
        // single pass keeps the first bare candidate as a fallback but returns
        // immediately on the scoped match. The root-search fallback is only
        // consulted when the flag is on — otherwise behaviour is scoped-only, as
        // before.
        let scoped_name = Self::entry_name(connection_id);
        let mut bare_fallback: Option<PassboltResource> = None;
        for resource in resources {
            if resource.name == scoped_name {
                return Some(resource);
            }
            // Keep the first resource whose name matches any bare candidate when
            // root-search is on.
            if bare_fallback.is_none()
                && widen
                && bare_candidates
                    .iter()
                    .any(|cand| super::backend::root_alias_eq(&resource.name, cand))
            {
                bare_fallback = Some(resource);
            }
        }

        // A root-search hit hands a password RustConn did not store to a
        // connection; say which one, so a wrong match can be traced.
        if let Some(ref resource) = bare_fallback {
            tracing::info!(
                matched = %resource.name,
                %connection_id,
                "Passbolt root search matched a resource outside RustConn"
            );
        }
        bare_fallback
    }

    /// Gets full resource details including password
    async fn get_resource_detail(&self, resource_id: &str) -> SecretResult<PassboltResourceDetail> {
        let output = self
            .run_command(&["get", "resource", "--id", resource_id])
            .await?;

        // The serde error's `Display` is deliberately not used. It quotes the
        // value it choked on, and the value being parsed here is the resource's
        // password: a numeric password arrives as a JSON number, the deserializer
        // reports `invalid type: integer \`1234\`, expected a string`, and that
        // string then reaches `tracing::error!` through `vault_ops`. The position
        // is what a report needs; the token is what leaks.
        serde_json::from_str(&output).map_err(|e| {
            SecretError::RetrieveFailed(format!(
                "Failed to parse resource: {} error at line {}, column {}",
                serde_error_kind(&e),
                e.line(),
                e.column()
            ))
        })
    }

    /// Every resource this user can read, as entries to choose from. The
    /// listing carries name, username and URI, never a password.
    async fn list_resources(&self) -> SecretResult<Vec<VaultEntrySummary>> {
        let output = self.run_command(&["list", "resource"]).await?;
        resource_summaries(&output)
    }

    /// The credentials of resource `id`; `None` when it no longer exists.
    async fn resource_credentials(&self, id: &str) -> SecretResult<Option<Credentials>> {
        match self.get_resource_detail(id).await {
            Ok(detail) => Ok(Some(Credentials {
                username: detail.username.filter(|u| !u.trim().is_empty()),
                password: detail.password,
                domain: None,
            })),
            Err(e) if e.to_string().to_lowercase().contains("not found") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Checks if the CLI is configured and can connect
    pub async fn is_configured(&self) -> bool {
        // Try listing users as a connectivity check
        self.run_command(&["list", "user"]).await.is_ok()
    }

    /// Shared retrieve path for both [`SecretBackend::retrieve`] and the
    /// alias-aware [`SecretBackend::retrieve_identity`]. `aliases` are the
    /// connection name/host that root-search may also match (issue #353); empty
    /// for the plain path.
    async fn retrieve_with_aliases(
        &self,
        connection_id: &str,
        aliases: &[&str],
    ) -> SecretResult<Option<Credentials>> {
        if !self.is_configured().await {
            return Err(SecretError::BackendUnavailable(
                "Passbolt CLI not configured. Run \
                 'passbolt configure' first"
                    .to_string(),
            ));
        }

        let resource = match self
            .find_resource_with_aliases(connection_id, aliases)
            .await?
        {
            Some(r) => r,
            None => return Ok(None),
        };

        // Get full details including password
        let detail = self.get_resource_detail(&resource.id).await?;

        Ok(Some(Credentials {
            username: detail.username.filter(|u| !u.is_empty()),
            password: detail
                .password
                .filter(|p| !ExposeSecret::expose_secret(p).is_empty()),
            domain: None,
        }))
    }
}

impl Default for PassboltBackend {
    fn default() -> Self {
        Self::new()
    }
}

/// The resources in `passbolt list resource --json` output, sorted by name.
fn resource_summaries(json: &str) -> SecretResult<Vec<VaultEntrySummary>> {
    let resources: Vec<PassboltResource> = serde_json::from_str(json).map_err(|e| {
        SecretError::RetrieveFailed(format!(
            "Failed to parse resources: {} error at line {}, column {}",
            serde_error_kind(&e),
            e.line(),
            e.column()
        ))
    })?;
    let mut entries: Vec<VaultEntrySummary> = resources
        .into_iter()
        .map(|r| {
            VaultEntrySummary::new(r.id, r.name)
                .with_username(r.username)
                .with_url(r.uri)
        })
        .collect();
    super::entries::sort_entries(&mut entries);
    Ok(entries)
}

#[async_trait]
impl SecretBackend for PassboltBackend {
    fn lists_entries(&self) -> bool {
        true
    }

    async fn list_login_entries(&self) -> SecretResult<Vec<VaultEntrySummary>> {
        self.list_resources().await
    }

    async fn retrieve_entry(&self, id: &str) -> SecretResult<Option<Credentials>> {
        super::entries::check_entry_id(id)?;
        self.resource_credentials(id).await
    }

    async fn store(&self, connection_id: &str, credentials: &Credentials) -> SecretResult<()> {
        self.ensure_writable()?;
        if !self.is_configured().await {
            return Err(SecretError::BackendUnavailable(
                "Passbolt CLI not configured. Run \
                 'passbolt configure' first"
                    .to_string(),
            ));
        }

        let name = Self::entry_name(connection_id);
        let username = credentials.username.clone().unwrap_or_default();
        // Wiped on drop. The CLI takes the resource password only as the
        // `--password` flag (a plain cobra flag: no stdin, no environment), a
        // documented exception in AGENTS.md; that is no reason to also leave
        // the copy behind in freed memory.
        let password = zeroize::Zeroizing::new(
            credentials
                .expose_password()
                .unwrap_or_default()
                .to_string(),
        );

        // Check if resource already exists
        if let Some(existing) = self.find_resource(connection_id).await? {
            // Update existing resource
            let mut args = vec!["update", "resource", "--id", &existing.id];

            // Only update fields that have values
            if !username.is_empty() {
                args.extend(["--username", &username]);
            }
            if !password.is_empty() {
                args.extend(["--password", &password]);
            }

            self.run_command(&args).await?;
        } else {
            // Create new resource
            let mut args = vec!["create", "resource", "--name", &name];

            if !username.is_empty() {
                args.extend(["--username", &username]);
            }
            if !password.is_empty() {
                args.extend(["--password", &password]);
            }

            self.run_command(&args).await?;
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
        let aliases: Vec<&str> = [identity.name, identity.host]
            .into_iter()
            .flatten()
            .collect();
        self.retrieve_with_aliases(identity.key, &aliases).await
    }

    async fn delete(&self, connection_id: &str) -> SecretResult<()> {
        self.ensure_writable()?;
        if !self.is_configured().await {
            return Err(SecretError::BackendUnavailable(
                "Passbolt CLI not configured. Run \
                 'passbolt configure' first"
                    .to_string(),
            ));
        }

        let resource = match self.find_resource(connection_id).await? {
            Some(r) => r,
            None => return Ok(()),
        };

        self.run_command(&["delete", "resource", "--id", &resource.id])
            .await?;

        Ok(())
    }

    async fn is_available(&self) -> bool {
        // Check if passbolt CLI is installed
        let installed = crate::which::is_available("passbolt");

        if !installed {
            return false;
        }

        // Check if configured and can connect
        self.is_configured().await
    }

    fn backend_id(&self) -> &'static str {
        "passbolt"
    }

    fn display_name(&self) -> &'static str {
        "Passbolt"
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn searches_from_root(&self) -> bool {
        self.root_search
    }
}

/// Gets Passbolt CLI version
pub async fn get_passbolt_version() -> Option<PassboltVersion> {
    let output = Command::new("passbolt")
        .env("PATH", crate::cli_download::get_extended_path())
        .arg("--version")
        .output()
        .await
        .ok()?;

    if output.status.success() {
        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Some(PassboltVersion {
            version,
            installed: true,
        })
    } else {
        None
    }
}

/// Reads the Passbolt server address from the CLI configuration file.
///
/// The `go-passbolt-cli` stores configuration in
/// `~/.config/go-passbolt-cli/config.json` with a `serverAddress` field.
fn read_passbolt_server_address() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let config_path = std::path::PathBuf::from(home)
        .join(".config")
        .join("go-passbolt-cli")
        .join("config.json");

    let content = std::fs::read_to_string(config_path).ok()?;
    let config: serde_json::Value = serde_json::from_str(&content).ok()?;
    config
        .get("serverAddress")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Gets comprehensive Passbolt status
pub async fn get_passbolt_status() -> PassboltStatus {
    // Check if installed
    let version_output = Command::new("passbolt")
        .env("PATH", crate::cli_download::get_extended_path())
        .arg("--version")
        .output()
        .await;

    let (installed, version) = match version_output {
        Ok(output) if output.status.success() => {
            let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
            (true, Some(ver))
        }
        _ => (false, None),
    };

    if !installed {
        return PassboltStatus {
            installed: false,
            version: None,
            configured: false,
            server_address: None,
            status_message: "Not installed".to_string(),
        };
    }

    // Try to read server address from CLI config
    let server_address = read_passbolt_server_address();

    // Check if configured by trying to list users. This reaches the server, so
    // bound it: a timeout is treated the same as any other failure to list —
    // "not configured" — which is what the `Err` arm below already does.
    let list_output = match tokio::time::timeout(
        PASSBOLT_INVOCATION_TIMEOUT,
        Command::new("passbolt")
            .env("PATH", crate::cli_download::get_extended_path())
            // Bounded below, so the child must not outlive the timeout.
            .kill_on_drop(true)
            .args(["list", "user", "--json"])
            .output(),
    )
    .await
    {
        Ok(result) => result,
        Err(_elapsed) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!(
                "passbolt list user timed out after {}s",
                PASSBOLT_INVOCATION_TIMEOUT.as_secs()
            ),
        )),
    };

    match list_output {
        Ok(output) if output.status.success() => PassboltStatus {
            installed: true,
            version,
            configured: true,
            server_address,
            status_message: "Configured".to_string(),
        },
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = if stderr.contains("no configuration") {
                "Not configured"
            } else if stderr.contains("authentication") || stderr.contains("passphrase") {
                "Authentication failed"
            } else {
                "Not configured"
            };
            PassboltStatus {
                installed: true,
                version,
                configured: false,
                server_address,
                status_message: message.to_string(),
            }
        }
        Err(_) => PassboltStatus {
            installed: true,
            version,
            configured: false,
            server_address,
            status_message: "Error checking status".to_string(),
        },
    }
}

// ============================================================================
// Keyring storage for Passbolt credentials
// ============================================================================

const KEY_PB_PASSPHRASE: &str = "passbolt-passphrase";

/// Stores Passbolt GPG passphrase in system keyring
///
/// # Errors
/// Returns `SecretError` if storage fails
pub async fn store_passphrase_in_keyring(passphrase: &SecretString) -> SecretResult<()> {
    store_passphrase_in_keyring_scoped(None, passphrase).await
}

/// [`store_passphrase_in_keyring`] for the backend whose keyring entries carry `scope`
/// (a backend profile); `None` is the default backend.
///
/// # Errors
/// As [`store_passphrase_in_keyring`].
pub async fn store_passphrase_in_keyring_scoped(
    scope: Option<&str>,
    passphrase: &SecretString,
) -> SecretResult<()> {
    super::keyring::store(
        &super::keyring::scoped_key(KEY_PB_PASSPHRASE, scope),
        passphrase.expose_secret(),
        "Passbolt GPG Passphrase",
    )
    .await
}

/// Retrieves Passbolt GPG passphrase from system keyring
///
/// # Errors
/// Returns `SecretError` if retrieval fails
pub async fn get_passphrase_from_keyring() -> SecretResult<Option<SecretString>> {
    get_passphrase_from_keyring_scoped(None).await
}

/// [`get_passphrase_from_keyring`] for the backend whose keyring entries carry `scope`
/// (a backend profile); `None` is the default backend.
///
/// # Errors
/// As [`get_passphrase_from_keyring`].
pub async fn get_passphrase_from_keyring_scoped(
    scope: Option<&str>,
) -> SecretResult<Option<SecretString>> {
    super::keyring::lookup(&super::keyring::scoped_key(KEY_PB_PASSPHRASE, scope))
        .await
        .map(|opt| opt.map(SecretString::from))
}

/// Deletes Passbolt GPG passphrase from system keyring
///
/// # Errors
/// Returns `SecretError` if deletion fails
pub async fn delete_passphrase_from_keyring() -> SecretResult<()> {
    delete_passphrase_from_keyring_scoped(None).await
}

/// [`delete_passphrase_from_keyring`] for the backend whose keyring entries carry `scope`
/// (a backend profile); `None` is the default backend.
///
/// # Errors
/// As [`delete_passphrase_from_keyring`].
pub async fn delete_passphrase_from_keyring_scoped(scope: Option<&str>) -> SecretResult<()> {
    super::keyring::clear(&super::keyring::scoped_key(KEY_PB_PASSPHRASE, scope)).await
}

impl std::fmt::Debug for PassboltBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PassboltBackend")
            .field("server_address", &self.server_address)
            .field(
                "user_password",
                &self.user_password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("read_only", &self.read_only)
            .field("root_search", &self.root_search)
            .finish()
    }
}

/// Flags `go-passbolt-cli` takes a credential on.
const PASSWORD_FLAGS: [&str; 2] = ["--password", "--userPassword"];

/// Masks the value after each password flag in `text`: `--flag value`,
/// `--flag=value`, and a single- or double-quoted value (a backslash escapes a
/// quote). The value ends at whitespace, or at the closing quote.
fn mask_after_password_flags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let next = PASSWORD_FLAGS
            .iter()
            .filter_map(|flag| rest.find(flag).map(|at| (at, flag.len())))
            .min_by_key(|(at, _)| *at);
        let Some((at, len)) = next else {
            out.push_str(rest);
            return out;
        };
        let after_flag = &rest[at + len..];
        out.push_str(&rest[..at + len]);
        // `--passwordFile` and the like are other flags: leave them alone.
        let value = if let Some(v) = after_flag.strip_prefix('=') {
            out.push('=');
            v
        } else if after_flag.starts_with(' ') {
            let v = after_flag.trim_start_matches(' ');
            out.push_str(&after_flag[..after_flag.len() - v.len()]);
            v
        } else {
            rest = after_flag;
            continue;
        };
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let body = if quote.is_some() { &value[1..] } else { value };
        let mut end = body.len();
        let mut escaped = false;
        for (i, c) in body.char_indices() {
            let stop = match quote {
                Some(q) => !escaped && c == q,
                None => c.is_whitespace(),
            };
            if stop {
                end = i;
                break;
            }
            escaped = quote.is_some() && !escaped && c == '\\';
        }
        if let Some(q) = quote {
            out.push(q);
            out.push_str("***");
            // Keep the closing quote when there is one.
            if end < body.len() {
                out.push(q);
                rest = &body[end + q.len_utf8()..];
            } else {
                rest = "";
            }
        } else {
            out.push_str("***");
            rest = &body[end..];
        }
    }
}

/// Replaces `secret` with `***` only where it stands as a whole token, so a
/// short secret inside a longer word (`ab` in `cab`) is left alone.
fn replace_whole_token(text: &str, secret: &str) -> String {
    let is_boundary = |c: Option<char>| {
        c.is_none_or(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '`' | '[' | ']' | ',' | '=' | ':' | ';' | '(' | ')'
                )
        })
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let tail = &text[i..];
        if tail.starts_with(secret)
            && is_boundary(text[..i].chars().next_back())
            && is_boundary(tail[secret.len()..].chars().next())
        {
            out.push_str("***");
            i += secret.len();
        } else if let Some(c) = tail.chars().next() {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod debug_tests {
    use super::*;

    #[test]
    fn debug_does_not_leak_secret() {
        let backend = PassboltBackend::new()
            .with_server_address("https://passbolt.example.org")
            .with_user_password(SecretString::from("hunter2"));
        let rendered = format!("{backend:?}");
        assert!(rendered.contains("PassboltBackend"));
        assert!(
            rendered.contains("server_address"),
            "unexpected Debug shape: {rendered}"
        );
        assert!(
            !rendered.contains("hunter2"),
            "Debug leaks passphrase: {rendered}"
        );
        assert!(
            rendered.contains("[REDACTED]"),
            "Debug must show redacted marker: {rendered}"
        );
    }

    /// The account passphrase must reach the CLI through its environment: argv
    /// is world-readable in `/proc/PID/cmdline`.
    #[test]
    fn the_account_passphrase_is_passed_by_env_not_argv() {
        let backend = PassboltBackend::new()
            .with_user_password(SecretString::from("s3cret-phrase".to_owned()));
        let cmd = backend.build_command(&["list", "resource"]);
        let std_cmd = cmd.as_std();

        assert!(
            std_cmd
                .get_args()
                .all(|a| a != "s3cret-phrase" && a != "--userPassword"),
            "passphrase on argv: {:?}",
            std_cmd.get_args().collect::<Vec<_>>()
        );
        assert!(
            std_cmd
                .get_envs()
                .any(|(k, v)| k == USER_PASSWORD_ENV
                    && v == Some(std::ffi::OsStr::new("s3cret-phrase"))),
            "passphrase missing from the environment"
        );
    }

    /// The CLI answers a rejected invocation by quoting it, and the invocation
    /// carries the password as a flag, so its stderr is a credential source.
    #[test]
    fn redaction_removes_the_resource_password_from_backend_output() {
        let backend = PassboltBackend::new();
        let args = ["create", "resource", "--password", "correct-horse"];
        let stderr =
            "Error: unknown flag\nUsage: passbolt create resource --password correct-horse";

        let redacted = backend.redact_secrets(stderr, &args);

        assert!(
            !redacted.contains("correct-horse"),
            "password survived redaction: {redacted}"
        );
        assert!(
            redacted.contains("unknown flag"),
            "the diagnostic itself must survive: {redacted}"
        );
    }

    #[test]
    fn redaction_removes_the_account_passphrase_from_backend_output() {
        let backend = PassboltBackend::new()
            .with_user_password(SecretString::from("s3cret-phrase".to_owned()));

        let redacted = backend.redact_secrets("failed with --userPassword s3cret-phrase", &[]);

        assert!(
            !redacted.contains("s3cret-phrase"),
            "passphrase survived redaction: {redacted}"
        );
    }

    /// A very short secret appears inside ordinary words, so replacing it as a
    /// substring would shred the diagnostic to protect something trivially
    /// guessable.
    #[test]
    fn redaction_leaves_a_short_secret_inside_a_word_alone() {
        let backend = PassboltBackend::new();
        let args = ["create", "resource", "--password", "ab"];

        let redacted = backend.redact_secrets("unable to reach the server (cab)", &args);

        assert_eq!(redacted, "unable to reach the server (cab)");
    }

    #[test]
    fn redaction_masks_a_short_secret_as_a_whole_token() {
        let backend = PassboltBackend::new();
        let args = ["create", "resource", "--password", "ab"];

        let redacted = backend.redact_secrets("value ab rejected, got [x ab]", &args);

        assert_eq!(redacted, "value *** rejected, got [x ***]");
    }

    #[test]
    fn redaction_masks_the_value_after_the_flag_at_any_length() {
        let backend = PassboltBackend::new();
        for (text, want) in [
            (
                "Usage: --password a --name x",
                "Usage: --password *** --name x",
            ),
            ("--password ab", "--password ***"),
            ("--password=abc tail", "--password=*** tail"),
            ("--userPassword=q tail", "--userPassword=*** tail"),
            (r#"--password "p w" tail"#, r#"--password "***" tail"#),
            ("--password='p w' tail", "--password='***' tail"),
            (r#"--password "a\"b c" tail"#, r#"--password "***" tail"#),
            (r#"--password "unterminated"#, r#"--password "***"#),
            ("--password пароль next", "--password *** next"),
        ] {
            assert_eq!(backend.redact_secrets(text, &[]), want, "input: {text}");
        }
    }

    #[test]
    fn redaction_leaves_other_flags_and_plain_text_alone() {
        let backend = PassboltBackend::new();
        for text in [
            "unknown flag --passwordFile x",
            "the password is wrong",
            "--name resource --json",
        ] {
            assert_eq!(backend.redact_secrets(text, &[]), text);
        }
    }

    #[test]
    fn redaction_covers_the_escaped_and_unicode_forms_of_a_secret() {
        let backend = PassboltBackend::new();
        let args = ["create", "resource", "--password", "pa\"ss\\word"];
        let redacted =
            backend.redact_secrets(r#"dump: {"p":"pa\"ss\\word"} raw pa"ss\word"#, &args);
        assert!(
            !redacted.contains("ss"),
            "escaped form survived: {redacted}"
        );

        let args = ["create", "resource", "--password", "пароль-é"];
        let redacted = backend.redact_secrets("failed: пароль-é in input", &args);
        assert_eq!(redacted, "failed: *** in input");
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;
    use crate::error::SecretError;
    use crate::models::Credentials;

    #[test]
    fn with_read_only_sets_capability() {
        assert!(!PassboltBackend::new().is_read_only());
        assert!(PassboltBackend::new().with_read_only(true).is_read_only());
    }

    #[tokio::test]
    async fn read_only_refuses_store_before_configured_check() {
        // ensure_writable() precedes the is_configured() check, so no
        // `passbolt` process is spawned when read-only.
        let backend = PassboltBackend::new().with_read_only(true);
        let err = backend
            .store("conn-1", &Credentials::default())
            .await
            .unwrap_err();
        assert!(matches!(err, SecretError::ReadOnly(name) if name == "Passbolt"));
    }

    #[tokio::test]
    async fn read_only_refuses_delete() {
        let backend = PassboltBackend::new().with_read_only(true);
        let err = backend.delete("conn-1").await.unwrap_err();
        assert!(matches!(err, SecretError::ReadOnly(_)));
    }
}

#[cfg(test)]
mod root_search_tests {
    use super::*;

    #[test]
    fn searches_from_root_defaults_false_and_builder_toggles_it() {
        assert!(!PassboltBackend::new().searches_from_root());
        assert!(
            PassboltBackend::new()
                .with_root_search(true)
                .searches_from_root()
        );
        // Setting it back to false is honoured.
        assert!(
            !PassboltBackend::new()
                .with_root_search(true)
                .with_root_search(false)
                .searches_from_root()
        );
    }

    #[test]
    fn read_only_and_root_search_are_independent() {
        let both = PassboltBackend::new()
            .with_read_only(true)
            .with_root_search(true);
        assert!(both.is_read_only());
        assert!(both.searches_from_root());
    }

    /// The pure name-matcher is the whole of the root-search widening decision
    /// (`find_resource` only orders the scoped-first preference around it), so
    /// unit-testing it covers the logic without the live `passbolt` CLI.
    #[test]
    fn name_matcher_widens_to_bare_id_only_when_root_search_on() {
        // Scoped `RustConn: {id}` always matches, regardless of the flag.
        assert!(PassboltBackend::name_matches(
            "conn-1",
            "RustConn: conn-1",
            false
        ));
        assert!(PassboltBackend::name_matches(
            "conn-1",
            "RustConn: conn-1",
            true
        ));

        // The bare id matches ONLY when root-search is on.
        assert!(!PassboltBackend::name_matches("conn-1", "conn-1", false));
        assert!(PassboltBackend::name_matches("conn-1", "conn-1", true));

        // An unrelated name never matches either way.
        assert!(!PassboltBackend::name_matches("conn-1", "other", false));
        assert!(!PassboltBackend::name_matches("conn-1", "other", true));
    }

    fn resources(names: &[&str]) -> Vec<PassboltResource> {
        let json: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, n)| format!(r#"{{"id":"r{i}","name":"{n}"}}"#))
            .collect();
        serde_json::from_str(&format!("[{}]", json.join(","))).unwrap()
    }

    /// `store` and `delete` look up without widening, so a user's own resource
    /// titled by the bare key or the connection name is never theirs to edit or
    /// remove — the issue #353 review found `delete` doing exactly that.
    #[test]
    fn a_write_lookup_never_matches_a_bare_or_alias_title() {
        let list = resources(&["rustconn/web", "web", "web.example.com"]);
        let got = PassboltBackend::pick_resource(
            list,
            "rustconn/web",
            &["web.example.com", "web"],
            false,
        );
        assert!(got.is_none());
    }

    /// A read with root search on finds the alias-titled resource, and still
    /// prefers RustConn's own one when both exist.
    #[test]
    fn a_widened_read_matches_an_alias_but_prefers_the_scoped_resource() {
        let alias_only = resources(&["web.example.com"]);
        let got =
            PassboltBackend::pick_resource(alias_only, "rustconn/web", &["web.example.com"], true);
        assert_eq!(got.unwrap().id, "r0");

        let both = resources(&["web.example.com", "RustConn: rustconn/web"]);
        let got = PassboltBackend::pick_resource(both, "rustconn/web", &["web.example.com"], true);
        assert_eq!(got.unwrap().id, "r1");
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn resource_listing_gives_username_and_uri() {
        let json = r#"[{"ID":"r1","Name":"pve","Username":"root@pam","URI":"https://pve:8006"},
            {"ID":"r2","Name":"bare","Username":"","URI":""}]"#;
        let entries = resource_summaries(json).expect("parsed");
        assert_eq!(entries[0].name, "bare");
        assert_eq!(entries[0].username, None);
        assert_eq!(entries[1].username.as_deref(), Some("root@pam"));
        assert_eq!(entries[1].host.as_deref(), Some("pve"));
    }
}
