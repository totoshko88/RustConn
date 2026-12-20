//! 1Password CLI backend for password management
//!
//! This module implements credential storage using the 1Password CLI (`op`).
//! It supports both personal accounts and service accounts.
//!
//! # Authentication
//!
//! 1Password CLI v2 integrates with the 1Password desktop app for authentication.
//! When the desktop app integration is enabled, `op` commands automatically prompt
//! for biometric authentication (Touch ID, Windows Hello, etc.) or the account password.
//!
//! For automation/service accounts, use `OP_SERVICE_ACCOUNT_TOKEN` environment variable.

use std::process::Stdio;

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use tokio::process::Command;

use super::backend::SecretBackend;
use super::entries::VaultEntrySummary;
use super::serde_helpers::serde_error_kind;
use crate::error::{SecretError, SecretResult};
use crate::models::Credentials;

/// Ceiling on a single `op` invocation.
///
/// The `op` CLI reaches the 1Password service for most operations and can stall
/// on a slow or unreachable network, or on a biometric prompt that never gets
/// answered. Nothing bounded these calls before, so a stalled `op` blocked its
/// caller forever. Thirty seconds matches `BW_INVOCATION_TIMEOUT` in the
/// Bitwarden backend: long enough for a real round-trip plus an unlock prompt,
/// short enough to fail while the user is still watching.
///
/// Named in prose rather than linked: `bitwarden` is a private module, so an
/// intra-doc link to it fires `rustdoc::private_intra_doc_links`.
const OP_INVOCATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 1Password CLI backend
///
/// This backend uses the `op` command-line utility to interact with
/// 1Password vaults. Requires either:
/// - 1Password desktop app with CLI integration enabled (recommended)
/// - Service account token for automation
pub struct OnePasswordBackend {
    /// Service account token (for automation)
    service_account_token: Option<SecretString>,
    /// Vault name for RustConn entries
    vault_name: String,
    /// Account shorthand (for multi-account setups)
    account: Option<String>,
    /// When true, every mutating operation is refused with
    /// [`SecretError::ReadOnly`] and the vault is left untouched.
    read_only: bool,
    /// When true, credential reads widen to the whole account instead of only
    /// the `RustConn` vault, so entries living outside it are still found.
    root_search: bool,
}

/// 1Password item structure for JSON parsing
#[derive(Debug, Deserialize)]
struct OnePasswordItem {
    id: String,
    title: String,
    #[serde(default)]
    fields: Vec<OnePasswordField>,
}

/// 1Password field structure
#[derive(Debug, Deserialize)]
struct OnePasswordField {
    id: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    label: Option<String>,
}

/// 1Password vault structure
#[derive(Debug, Deserialize)]
struct OnePasswordVault {
    id: String,
    name: String,
}

/// 1Password whoami response
#[derive(Debug, Deserialize)]
pub struct OnePasswordWhoami {
    pub url: Option<String>,
    pub email: Option<String>,
    pub user_uuid: Option<String>,
    pub account_uuid: Option<String>,
}

/// 1Password status information
#[derive(Debug, Clone)]
pub struct OnePasswordStatus {
    /// Whether CLI is installed
    pub installed: bool,
    /// CLI version
    pub version: Option<String>,
    /// Whether user is signed in
    pub signed_in: bool,
    /// Account email (if signed in)
    pub email: Option<String>,
    /// Account URL
    pub url: Option<String>,
    /// Status message for display
    pub status_message: String,
}

impl OnePasswordBackend {
    /// Creates a new 1Password backend
    #[must_use]
    pub fn new() -> Self {
        Self {
            service_account_token: None,
            vault_name: "RustConn".to_string(),
            account: None,
            read_only: false,
            root_search: false,
        }
    }

    /// Creates a new 1Password backend with a service account token
    #[must_use]
    pub fn with_service_account(token: SecretString) -> Self {
        Self {
            service_account_token: Some(token),
            vault_name: "RustConn".to_string(),
            account: None,
            read_only: false,
            root_search: false,
        }
    }

    /// Creates a 1Password backend configured from secret settings.
    ///
    /// Applies the service account token and the `onepassword_read_only` /
    /// `onepassword_root_search` toggles. Every caller that builds this backend
    /// for a user operation goes through here, so a persisted toggle cannot be
    /// dropped by a call site that only copied the token across.
    #[must_use]
    pub fn from_secret_settings(settings: &crate::config::SecretSettings) -> Self {
        let mut backend = Self::new()
            .with_read_only(settings.onepassword_read_only)
            .with_root_search(settings.onepassword_root_search);
        if let Some(ref token) = settings.onepassword_service_account_token {
            backend.set_service_account_token(token.clone());
        }
        backend
    }

    /// Sets the vault name for storing RustConn entries
    #[must_use]
    pub fn with_vault_name(mut self, name: impl Into<String>) -> Self {
        self.vault_name = name.into();
        self
    }

    /// Puts the backend in read-only mode, where `store` and `delete` are
    /// refused with [`SecretError::ReadOnly`] and the vault is never mutated.
    #[must_use]
    pub const fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Widens credential reads to the whole account instead of only the
    /// `RustConn` vault. Entries created outside the `RustConn` vault — e.g. by
    /// hand or imported from another tool — are then found as well. Writes are
    /// unaffected and still target the `RustConn` vault.
    #[must_use]
    pub const fn with_root_search(mut self, root_search: bool) -> Self {
        self.root_search = root_search;
        self
    }

    /// Sets the account shorthand for multi-account setups
    #[must_use]
    pub fn with_account(mut self, account: impl Into<String>) -> Self {
        self.account = Some(account.into());
        self
    }

    /// Sets the service account token
    pub fn set_service_account_token(&mut self, token: SecretString) {
        self.service_account_token = Some(token);
    }

    /// Builds command with appropriate authentication
    fn build_command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("op");
        cmd.env("PATH", crate::cli_download::get_extended_path());
        // `OP_INVOCATION_TIMEOUT` drops the future when it fires, and
        // `tokio::process` does not kill the child on drop by default — without
        // this an `op` waiting on a biometric prompt nobody answers would be left
        // running after the timeout gave up on it.
        cmd.kill_on_drop(true);
        cmd.args(args);

        // Add service account token if available.
        //
        // In the environment because `op` takes a service account token from
        // `OP_SERVICE_ACCOUNT_TOKEN` and nowhere else; there is no stdin channel
        // for it, and argv would be world-readable through /proc/PID/cmdline. A
        // documented exception to the stdin rule (AGENTS.md): only this user and
        // root can read the child's environment, but whatever `op` starts
        // inherits the variable.
        if let Some(ref token) = self.service_account_token {
            cmd.env("OP_SERVICE_ACCOUNT_TOKEN", token.expose_secret());
        }

        // Add account if specified
        if let Some(ref account) = self.account {
            cmd.arg("--account").arg(account);
        }

        // Always request JSON output for parsing
        cmd.arg("--format").arg("json");

        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd
    }

    /// Runs an op command and returns stdout
    async fn run_command(&self, args: &[&str]) -> SecretResult<String> {
        let output = tokio::time::timeout(OP_INVOCATION_TIMEOUT, self.build_command(args).output())
            .await
            .map_err(|_| {
                SecretError::ConnectionFailed(format!(
                    "op command timed out after {}s",
                    OP_INVOCATION_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| SecretError::ConnectionFailed(format!("Failed to run op: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SecretError::ConnectionFailed(format!(
                "op command failed: {stderr}"
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Runs an op command with a field value piped via stdin.
    ///
    /// This avoids exposing sensitive values in `/proc/PID/cmdline`.
    /// The `field_name` is appended as `field_name={{.stdin}}` assignment
    /// using the `op` CLI's stdin template support.
    async fn run_command_with_stdin(
        &self,
        args: &[&str],
        stdin_value: &str,
        field_name: &str,
    ) -> SecretResult<String> {
        use tokio::io::AsyncWriteExt;

        // Build the field assignment that reads from stdin
        let stdin_assignment = format!("{field_name}={{{{.stdin}}}}");
        let mut all_args: Vec<&str> = args.to_vec();
        all_args.push(&stdin_assignment);

        let mut child = self
            .build_command(&all_args)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| SecretError::ConnectionFailed(format!("Failed to run op: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(stdin_value.as_bytes()).await;
            drop(stdin);
        }

        let output = tokio::time::timeout(OP_INVOCATION_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| {
                SecretError::ConnectionFailed(format!(
                    "op command timed out after {}s",
                    OP_INVOCATION_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| SecretError::ConnectionFailed(format!("Failed to wait for op: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SecretError::ConnectionFailed(format!(
                "op command failed: {stderr}"
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Gets the current account status
    ///
    /// # Errors
    /// Returns `SecretError` if the command fails
    pub async fn whoami(&self) -> SecretResult<OnePasswordWhoami> {
        let output = self.run_command(&["whoami"]).await?;
        serde_json::from_str(&output)
            .map_err(|e| SecretError::ConnectionFailed(format!("Failed to parse whoami: {e}")))
    }

    /// Checks if the user is signed in
    pub async fn is_signed_in(&self) -> bool {
        self.whoami().await.is_ok()
    }

    /// Gets or creates the RustConn vault
    async fn get_or_create_vault(&self) -> SecretResult<String> {
        // List vaults
        let output = self.run_command(&["vault", "list"]).await?;
        let vaults: Vec<OnePasswordVault> = serde_json::from_str(&output)
            .map_err(|e| SecretError::ConnectionFailed(format!("Failed to parse vaults: {e}")))?;

        // Find existing vault
        if let Some(vault) = vaults.iter().find(|v| v.name == self.vault_name) {
            return Ok(vault.id.clone());
        }

        // Create vault
        let output = self
            .run_command(&["vault", "create", &self.vault_name])
            .await?;
        let vault: OnePasswordVault = serde_json::from_str(&output)
            .map_err(|e| SecretError::StoreFailed(format!("Failed to create vault: {e}")))?;

        Ok(vault.id)
    }

    /// Generates a unique title for a connection entry
    fn entry_title(connection_id: &str) -> String {
        format!("RustConn: {connection_id}")
    }

    /// Finds RustConn's own item for `connection_id`: `RustConn: {id}` in the
    /// RustConn vault, tagged `rustconn` — never a root-search match.
    ///
    /// `store` and `delete` use this, and must. They used to go through the
    /// root-widened [`Self::find_item_with_aliases`], so with root search on a
    /// write could land on an item the user keeps outside RustConn. Root search
    /// widens reads only.
    async fn find_item(&self, connection_id: &str) -> SecretResult<Option<OnePasswordItem>> {
        let title = Self::entry_title(connection_id);
        self.find_item_in(
            &title,
            &[],
            &[
                "item",
                "list",
                "--vault",
                &self.vault_name,
                "--tags",
                "rustconn",
            ],
            /* match_bare_id */ false,
        )
        .await
    }

    /// The bare candidate titles a root-search fallback may match, in priority
    /// order: the connection id first (back-compat), then the supplied aliases
    /// (connection host/name — issue #353). De-duplicated case-insensitively
    /// with blanks dropped. Empty `aliases` yields `[id]`, so the fallback is
    /// byte-identical to the id-only form it replaced.
    fn bare_candidates<'c>(connection_id: &'c str, aliases: &[&'c str]) -> Vec<&'c str> {
        let mut candidates: Vec<&str> = Vec::with_capacity(1 + aliases.len());
        for cand in std::iter::once(connection_id).chain(aliases.iter().copied()) {
            let cand = cand.trim();
            if !cand.is_empty() && !candidates.iter().any(|c| c.eq_ignore_ascii_case(cand)) {
                candidates.push(cand);
            }
        }
        candidates
    }

    /// The root-search match predicate: does an item titled `item_title` match
    /// this connection? The scoped `RustConn: {id}` title always matches. When
    /// `match_bare_id` is set (the root pass), the item also matches if its
    /// title equals ANY bare `candidate` (the UUID, host or name) under
    /// case-insensitive, trimmed EXACT matching ([`super::backend::root_alias_eq`]).
    ///
    /// Pure (no CLI, no `self`) so the issue #353 widening is unit-tested
    /// deterministically: it must accept the UUID, name and host, do so
    /// case-insensitively, and reject a mere substring.
    fn title_matches(
        scoped_title: &str,
        item_title: &str,
        match_bare_id: bool,
        candidates: &[&str],
    ) -> bool {
        if item_title == scoped_title {
            return true;
        }
        match_bare_id
            && candidates
                .iter()
                .any(|cand| super::backend::root_alias_eq(item_title, cand))
    }

    /// Alias-aware form of [`Self::find_item`] (issue #353). The scoped pass
    /// (RustConn vault, `rustconn` tag) still wins first and matches only
    /// `RustConn: {id}`. The root-search fallback widens to the whole account
    /// and additionally accepts an item titled by the bare connection id OR any
    /// alias (host/name). Reads only — writes still target the RustConn vault.
    async fn find_item_with_aliases(
        &self,
        connection_id: &str,
        aliases: &[&str],
    ) -> SecretResult<Option<OnePasswordItem>> {
        // Primary pass: the RustConn vault, tagged items only — the historical,
        // narrow scope. No bare-id/alias matching here.
        if let Some(item) = self.find_item(connection_id).await? {
            return Ok(Some(item));
        }
        let title = Self::entry_title(connection_id);

        // Root-search fallback: widen to the whole account (no vault, no tag
        // filter) and accept either the `RustConn: {id}` title or the bare
        // connection id / host / name, so an entry the user keeps outside the
        // RustConn vault is still found. Reads only — writes still target the
        // RustConn vault.
        if self.root_search {
            let candidates = Self::bare_candidates(connection_id, aliases);
            return self
                .find_item_in(
                    &title,
                    &candidates,
                    &["item", "list"],
                    /* match_bare_id */ true,
                )
                .await;
        }

        Ok(None)
    }

    /// Runs one `op item list …` query and returns the first item whose title
    /// matches, resolving it to full detail. The scoped `RustConn: {id}` title
    /// always matches; when `match_bare_id` is true an item titled exactly by
    /// any bare `candidate` (the connection id, host or name) also matches,
    /// which is what widens a root search to hand-made entries (issue #353).
    async fn find_item_in(
        &self,
        title: &str,
        candidates: &[&str],
        list_args: &[&str],
        match_bare_id: bool,
    ) -> SecretResult<Option<OnePasswordItem>> {
        let output = match self.run_command(list_args).await {
            Ok(o) => o,
            // If vault doesn't exist or is empty, treat as no match.
            Err(_) => return Ok(None),
        };

        let items: Vec<OnePasswordItem> = match serde_json::from_str(&output) {
            Ok(items) => items,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    output_len = output.len(),
                    "1Password: failed to parse item list JSON, treating as empty"
                );
                Vec::new()
            }
        };

        for item in items {
            if Self::title_matches(title, &item.title, match_bare_id, candidates) {
                // A root-search hit on anything but RustConn's own title hands a
                // password RustConn did not store to a connection; say which,
                // so a wrong match can be traced.
                if item.title != title {
                    tracing::info!(
                        matched = %item.title,
                        "1Password root search matched an item outside RustConn"
                    );
                }
                // Get full item details with fields. The item may live in any
                // vault here, so look it up by id without a --vault constraint.
                let details = self.run_command(&["item", "get", &item.id]).await?;
                // Position, not the serde `Display`. `op item get` returns the
                // item's field *values*, password included, and serde reports a
                // type mismatch by quoting the value it choked on — which puts
                // the credential into an error that `vault_ops` logs and shows.
                let full_item: OnePasswordItem = serde_json::from_str(&details).map_err(|e| {
                    SecretError::RetrieveFailed(format!(
                        "Failed to parse item: {} error at line {}, column {}",
                        serde_error_kind(&e),
                        e.line(),
                        e.column()
                    ))
                })?;
                return Ok(Some(full_item));
            }
        }

        Ok(None)
    }

    /// Shared retrieve path for both [`SecretBackend::retrieve`] and the
    /// alias-aware [`SecretBackend::retrieve_identity`]. `aliases` are the
    /// connection host/name that root-search may also match (issue #353); empty
    /// for the plain path, in which case behaviour is byte-identical to the old
    /// `retrieve`.
    async fn retrieve_with_aliases(
        &self,
        connection_id: &str,
        aliases: &[&str],
    ) -> SecretResult<Option<Credentials>> {
        // Check if signed in
        if !self.is_signed_in().await {
            return Err(SecretError::BackendUnavailable(
                "Not signed in to 1Password. Run 'op signin' or enable desktop app integration"
                    .to_string(),
            ));
        }

        let item = match self.find_item_with_aliases(connection_id, aliases).await? {
            Some(item) => item,
            None => return Ok(None),
        };

        Ok(Some(item_credentials(&item)))
    }

    /// `op item list` across every vault this account reaches, login items
    /// only. The listing carries the username (`additional_information`) and
    /// the URLs, never a field value.
    async fn list_logins(&self) -> SecretResult<Vec<VaultEntrySummary>> {
        if !self.is_signed_in().await {
            return Err(not_signed_in());
        }
        let output = self
            .run_command(&["item", "list", "--categories", "Login"])
            .await?;
        login_summaries(&output)
    }

    /// `op item get <id>`; `None` when the item no longer exists.
    async fn get_item_credentials(&self, id: &str) -> SecretResult<Option<Credentials>> {
        if !self.is_signed_in().await {
            return Err(not_signed_in());
        }
        let details = match self.run_command(&["item", "get", id]).await {
            Ok(details) => details,
            Err(e) if is_not_found(&e.to_string()) => return Ok(None),
            Err(e) => return Err(e),
        };
        let item: OnePasswordItem = serde_json::from_str(&details).map_err(|e| {
            SecretError::RetrieveFailed(format!(
                "Failed to parse item: {} error at line {}, column {}",
                serde_error_kind(&e),
                e.line(),
                e.column()
            ))
        })?;
        Ok(Some(item_credentials(&item)))
    }
}

fn not_signed_in() -> SecretError {
    SecretError::BackendUnavailable(
        "Not signed in to 1Password. Run 'op signin' or enable desktop app integration".to_string(),
    )
}

/// Whether an `op` error says the item does not exist.
fn is_not_found(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("isn't an item") || message.contains("not found")
}

/// One item of `op item list` output: no field values.
#[derive(Debug, Deserialize)]
struct OnePasswordListItem {
    id: String,
    title: String,
    #[serde(default)]
    vault: Option<OnePasswordVaultRef>,
    #[serde(default)]
    urls: Vec<OnePasswordUrl>,
    #[serde(default)]
    additional_information: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OnePasswordVaultRef {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OnePasswordUrl {
    #[serde(default)]
    href: Option<String>,
    #[serde(default)]
    primary: bool,
}

/// The entries in `op item list --categories Login` output, sorted by title.
fn login_summaries(json: &str) -> SecretResult<Vec<VaultEntrySummary>> {
    let items: Vec<OnePasswordListItem> = serde_json::from_str(json).map_err(|e| {
        SecretError::RetrieveFailed(format!(
            "Failed to parse items: {} error at line {}, column {}",
            serde_error_kind(&e),
            e.line(),
            e.column()
        ))
    })?;
    let mut entries: Vec<VaultEntrySummary> = items
        .into_iter()
        .map(|item| {
            let url = item
                .urls
                .iter()
                .find(|u| u.primary)
                .or_else(|| item.urls.first())
                .and_then(|u| u.href.clone());
            let mut entry = VaultEntrySummary::new(item.id, item.title)
                .with_username(item.additional_information)
                .with_url(url);
            entry.organization = item.vault.and_then(|v| v.name);
            entry
        })
        .collect();
    super::entries::sort_entries(&mut entries);
    Ok(entries)
}

/// The username and password fields of a full item.
fn item_credentials(item: &OnePasswordItem) -> Credentials {
    {
        let mut username = None;
        let mut password = None;

        for field in &item.fields {
            match field.id.as_str() {
                "username" => username = field.value.clone(),
                "password" => password = field.value.clone(),
                _ => {
                    // Also check by label for custom fields
                    if let Some(ref label) = field.label {
                        match label.to_lowercase().as_str() {
                            "username" => username = field.value.clone(),
                            "password" => password = field.value.clone(),
                            _ => {}
                        }
                    }
                }
            }
        }

        Credentials {
            username,
            password: password.map(SecretString::from),
            domain: None,
        }
    }
}

impl Default for OnePasswordBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SecretBackend for OnePasswordBackend {
    fn lists_entries(&self) -> bool {
        true
    }

    async fn list_login_entries(&self) -> SecretResult<Vec<VaultEntrySummary>> {
        self.list_logins().await
    }

    async fn retrieve_entry(&self, id: &str) -> SecretResult<Option<Credentials>> {
        super::entries::check_entry_id(id)?;
        self.get_item_credentials(id).await
    }

    async fn store(&self, connection_id: &str, credentials: &Credentials) -> SecretResult<()> {
        self.ensure_writable()?;
        // Check if signed in
        if !self.is_signed_in().await {
            return Err(SecretError::BackendUnavailable(
                "Not signed in to 1Password. Run 'op signin' or enable desktop app integration"
                    .to_string(),
            ));
        }

        // Get or create vault
        let vault_id = self.get_or_create_vault().await?;

        let title = Self::entry_title(connection_id);
        let username = credentials.username.clone().unwrap_or_default();
        // Wiped on drop. The value reaches `op` over stdin, which is the part that
        // matters, but the intermediate copy was outliving the call.
        let password = zeroize::Zeroizing::new(
            credentials
                .expose_password()
                .unwrap_or_default()
                .to_string(),
        );

        // Check if item already exists
        if let Some(existing) = self.find_item(connection_id).await? {
            // Update existing item — pass password via stdin to avoid
            // exposure in /proc/PID/cmdline
            let username_assignment = format!("username={username}");

            self.run_command_with_stdin(
                &[
                    "item",
                    "edit",
                    &existing.id,
                    "--vault",
                    &self.vault_name,
                    &username_assignment,
                ],
                &password,
                "password",
            )
            .await?;
        } else {
            // Create new item — pass password via stdin to avoid
            // exposure in /proc/PID/cmdline
            let username_assignment = format!("username={username}");

            self.run_command_with_stdin(
                &[
                    "item",
                    "create",
                    "--category",
                    "login",
                    "--title",
                    &title,
                    "--vault",
                    &vault_id,
                    "--tags",
                    "rustconn",
                    &username_assignment,
                ],
                &password,
                "password",
            )
            .await?;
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
        // Check if signed in
        if !self.is_signed_in().await {
            return Err(SecretError::BackendUnavailable(
                "Not signed in to 1Password. Run 'op signin' or enable desktop app integration"
                    .to_string(),
            ));
        }

        let item = match self.find_item(connection_id).await? {
            Some(item) => item,
            None => return Ok(()), // Already deleted
        };

        // Delete the item (moves to Recently Deleted in 1Password)
        self.run_command(&["item", "delete", &item.id, "--vault", &self.vault_name])
            .await?;

        Ok(())
    }

    async fn is_available(&self) -> bool {
        // Check if op CLI is installed
        let installed = crate::which::is_available("op");

        if !installed {
            return false;
        }

        // Check if signed in (either via desktop app integration or service account)
        self.is_signed_in().await
    }

    fn backend_id(&self) -> &'static str {
        "onepassword"
    }

    fn display_name(&self) -> &'static str {
        "1Password"
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn searches_from_root(&self) -> bool {
        self.root_search
    }
}

/// 1Password version information
#[derive(Debug, Clone)]
pub struct OnePasswordVersion {
    /// CLI version string
    pub version: String,
    /// Whether CLI is installed
    pub installed: bool,
}

/// Gets 1Password CLI version
pub async fn get_onepassword_version() -> Option<OnePasswordVersion> {
    let output = Command::new("op")
        .env("PATH", crate::cli_download::get_extended_path())
        .arg("--version")
        .output()
        .await
        .ok()?;

    if output.status.success() {
        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Some(OnePasswordVersion {
            version,
            installed: true,
        })
    } else {
        None
    }
}

/// Gets comprehensive 1Password status
pub async fn get_onepassword_status() -> OnePasswordStatus {
    // Check if installed
    let version_output = Command::new("op")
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
        return OnePasswordStatus {
            installed: false,
            version: None,
            signed_in: false,
            email: None,
            url: None,
            status_message: "Not installed".to_string(),
        };
    }

    // Check if signed in using whoami
    // This will trigger desktop app authentication if integration is enabled —
    // which is exactly why it needs a bound: an unanswered biometric prompt
    // would otherwise park this status probe forever. A timeout is treated like
    // any other failure to answer, i.e. "not signed in".
    let whoami_output = match tokio::time::timeout(
        OP_INVOCATION_TIMEOUT,
        Command::new("op")
            .env("PATH", crate::cli_download::get_extended_path())
            .kill_on_drop(true)
            .args(["whoami", "--format", "json"])
            .output(),
    )
    .await
    {
        Ok(result) => result,
        Err(_elapsed) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!(
                "op whoami timed out after {}s",
                OP_INVOCATION_TIMEOUT.as_secs()
            ),
        )),
    };

    match whoami_output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Ok(whoami) = serde_json::from_str::<OnePasswordWhoami>(&stdout) {
                OnePasswordStatus {
                    installed: true,
                    version,
                    signed_in: true,
                    email: whoami.email,
                    url: whoami.url,
                    status_message: "Signed in".to_string(),
                }
            } else {
                OnePasswordStatus {
                    installed: true,
                    version,
                    signed_in: true,
                    email: None,
                    url: None,
                    status_message: "Signed in".to_string(),
                }
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = if stderr.contains("not signed in") || stderr.contains("sign in") {
                "Not signed in"
            } else if stderr.contains("session expired") {
                "Session expired"
            } else {
                "Not signed in"
            };
            OnePasswordStatus {
                installed: true,
                version,
                signed_in: false,
                email: None,
                url: None,
                status_message: message.to_string(),
            }
        }
        Err(_) => OnePasswordStatus {
            installed: true,
            version,
            signed_in: false,
            email: None,
            url: None,
            status_message: "Error checking status".to_string(),
        },
    }
}

/// Signs out from 1Password
///
/// # Errors
/// Returns `SecretError` if sign-out fails
pub async fn signout() -> SecretResult<()> {
    // Reaches the service, so it is bounded like every other networked `op` call.
    let output = tokio::time::timeout(
        OP_INVOCATION_TIMEOUT,
        Command::new("op")
            .env("PATH", crate::cli_download::get_extended_path())
            .kill_on_drop(true)
            .arg("signout")
            .output(),
    )
    .await
    .map_err(|_| {
        SecretError::ConnectionFailed(format!(
            "op signout timed out after {}s",
            OP_INVOCATION_TIMEOUT.as_secs()
        ))
    })?
    .map_err(|e| SecretError::ConnectionFailed(format!("Failed to run op signout: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(SecretError::ConnectionFailed(format!(
            "Sign-out failed: {stderr}"
        )));
    }

    Ok(())
}

// ============================================================================
// Keyring storage for 1Password credentials
// ============================================================================

const KEY_OP_TOKEN: &str = "onepassword-token";

/// Stores 1Password service account token in system keyring
///
/// # Errors
/// Returns `SecretError` if storage fails
pub async fn store_token_in_keyring(token: &SecretString) -> SecretResult<()> {
    store_token_in_keyring_scoped(None, token).await
}

/// [`store_token_in_keyring`] for the backend whose keyring entries carry `scope`
/// (a backend profile); `None` is the default backend.
///
/// # Errors
/// As [`store_token_in_keyring`].
pub async fn store_token_in_keyring_scoped(
    scope: Option<&str>,
    token: &SecretString,
) -> SecretResult<()> {
    super::keyring::store(
        &super::keyring::scoped_key(KEY_OP_TOKEN, scope),
        token.expose_secret(),
        "1Password Service Account Token",
    )
    .await
}

/// Retrieves 1Password service account token from system keyring
///
/// # Errors
/// Returns `SecretError` if retrieval fails
pub async fn get_token_from_keyring() -> SecretResult<Option<SecretString>> {
    get_token_from_keyring_scoped(None).await
}

/// [`get_token_from_keyring`] for the backend whose keyring entries carry `scope`
/// (a backend profile); `None` is the default backend.
///
/// # Errors
/// As [`get_token_from_keyring`].
pub async fn get_token_from_keyring_scoped(
    scope: Option<&str>,
) -> SecretResult<Option<SecretString>> {
    super::keyring::lookup(&super::keyring::scoped_key(KEY_OP_TOKEN, scope))
        .await
        .map(|opt| opt.map(SecretString::from))
}

/// Deletes 1Password service account token from system keyring
///
/// # Errors
/// Returns `SecretError` if deletion fails
pub async fn delete_token_from_keyring() -> SecretResult<()> {
    delete_token_from_keyring_scoped(None).await
}

/// [`delete_token_from_keyring`] for the backend whose keyring entries carry `scope`
/// (a backend profile); `None` is the default backend.
///
/// # Errors
/// As [`delete_token_from_keyring`].
pub async fn delete_token_from_keyring_scoped(scope: Option<&str>) -> SecretResult<()> {
    super::keyring::clear(&super::keyring::scoped_key(KEY_OP_TOKEN, scope)).await
}

impl std::fmt::Debug for OnePasswordBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnePasswordBackend")
            // SecretString uses redacting Debug — but we never expose the
            // wrapped `SecretString` itself either way; show only presence.
            .field(
                "service_account_token_present",
                &self.service_account_token.is_some(),
            )
            .field("vault_name", &self.vault_name)
            .field("account", &self.account)
            .field("read_only", &self.read_only)
            .field("root_search", &self.root_search)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod debug_tests {
    use super::*;

    #[test]
    fn debug_does_not_leak_secret() {
        let token = SecretString::from("hunter2-service-token".to_string());
        let backend = OnePasswordBackend::with_service_account(token)
            .with_vault_name("hunter2-vault")
            .with_account("hunter2-acct");
        let rendered = format!("{backend:?}");
        assert!(
            !rendered.contains("hunter2-service-token"),
            "Debug leaked the service account token: {rendered}"
        );
        assert!(rendered.contains("OnePasswordBackend"));
        assert!(rendered.contains("service_account_token_present"));
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;
    use crate::error::SecretError;
    use crate::models::Credentials;

    #[test]
    fn with_read_only_sets_capability() {
        assert!(!OnePasswordBackend::new().is_read_only());
        assert!(
            OnePasswordBackend::new()
                .with_read_only(true)
                .is_read_only()
        );
    }

    #[tokio::test]
    async fn read_only_refuses_store_before_signin_check() {
        // ensure_writable() precedes the is_signed_in() check, so no `op`
        // process is spawned when read-only.
        let backend = OnePasswordBackend::new().with_read_only(true);
        let err = backend
            .store("conn-1", &Credentials::default())
            .await
            .unwrap_err();
        assert!(matches!(err, SecretError::ReadOnly(name) if name == "1Password"));
    }

    #[tokio::test]
    async fn read_only_refuses_delete() {
        let backend = OnePasswordBackend::new().with_read_only(true);
        let err = backend.delete("conn-1").await.unwrap_err();
        assert!(matches!(err, SecretError::ReadOnly(_)));
    }
}

#[cfg(test)]
mod root_search_tests {
    use super::*;

    #[test]
    fn searches_from_root_defaults_false_and_builder_toggles_it() {
        assert!(!OnePasswordBackend::new().searches_from_root());
        assert!(
            OnePasswordBackend::new()
                .with_root_search(true)
                .searches_from_root()
        );
        // Setting it back to false is honoured.
        assert!(
            !OnePasswordBackend::new()
                .with_root_search(true)
                .with_root_search(false)
                .searches_from_root()
        );
    }

    #[test]
    fn read_only_and_root_search_are_independent() {
        let both = OnePasswordBackend::new()
            .with_read_only(true)
            .with_root_search(true);
        assert!(both.is_read_only());
        assert!(both.searches_from_root());
    }

    /// Documents the two titles the root-search widening compares against. The
    /// scoped pass runs `op item list --vault RustConn --tags rustconn` and
    /// matches `title == "RustConn: {id}"`; the root pass runs `op item list`
    /// (whole account, no tag) and `find_item_in` is called with
    /// `match_bare_id = true`, which additionally accepts `title == {id}`. These
    /// two strings are the whole of the match predicate — but the `op item list`
    /// calls require the live `op` CLI and a signed-in account, so the
    /// end-to-end widening is not unit-tested here (CLI output is not faked).
    #[test]
    fn entry_title_is_the_scoped_form_and_the_bare_id_is_the_fallback_form() {
        assert_eq!(
            OnePasswordBackend::entry_title("conn-1"),
            "RustConn: conn-1"
        );
        assert_ne!(OnePasswordBackend::entry_title("conn-1"), "conn-1");
    }

    /// Issue #353: the root-search fallback must match an item titled by the
    /// connection NAME or HOST, not only the UUID — case-insensitively, exact
    /// (not substring). `title_matches` over the candidate set `[uuid,host,name]`
    /// is the whole of that predicate (`find_item_in` only runs the `op` query
    /// around it), so it is unit-tested here without the live CLI.
    #[test]
    fn title_matches_uuid_name_and_host_exactly_and_case_insensitively() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let host = "db.example.com";
        let name = "Prod Database";
        let scoped = OnePasswordBackend::entry_title(uuid);
        let candidates = OnePasswordBackend::bare_candidates(uuid, &[host, name]);

        // Scoped `RustConn: {id}` always matches, regardless of match_bare_id.
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            &scoped,
            false,
            &[]
        ));
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            &scoped,
            true,
            &candidates
        ));

        // On the root pass (match_bare_id = true) the UUID, host and name all
        // match by bare title.
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            uuid,
            true,
            &candidates
        ));
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            host,
            true,
            &candidates
        ));
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            name,
            true,
            &candidates
        ));
        // Case-insensitive and whitespace-trimmed.
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            "  DB.EXAMPLE.COM  ",
            true,
            &candidates
        ));
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            "prod database",
            true,
            &candidates
        ));

        // But NOT on the scoped pass (match_bare_id = false): only the scoped
        // title matches there, never a bare id/host/name.
        assert!(!OnePasswordBackend::title_matches(
            &scoped,
            uuid,
            false,
            &candidates
        ));
        assert!(!OnePasswordBackend::title_matches(
            &scoped,
            host,
            false,
            &candidates
        ));

        // Exact, NOT substring, even on the root pass.
        assert!(!OnePasswordBackend::title_matches(
            &scoped,
            "db.example.com.evil",
            true,
            &candidates
        ));
        assert!(!OnePasswordBackend::title_matches(
            &scoped,
            "Prod Database (old)",
            true,
            &candidates
        ));
        assert!(!OnePasswordBackend::title_matches(
            &scoped,
            "unrelated",
            true,
            &candidates
        ));
    }

    /// With no aliases the candidate set is just `[id]`, so the root pass is
    /// byte-identical to the pre-#353 bare-id-only behaviour.
    #[test]
    fn empty_aliases_reduces_to_id_only_matching() {
        let candidates = OnePasswordBackend::bare_candidates("conn-1", &[]);
        assert_eq!(candidates, vec!["conn-1"]);
        let scoped = OnePasswordBackend::entry_title("conn-1");
        assert!(OnePasswordBackend::title_matches(
            &scoped,
            "conn-1",
            true,
            &candidates
        ));
        assert!(!OnePasswordBackend::title_matches(
            &scoped,
            "other-host",
            true,
            &candidates
        ));
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn login_listing_gives_username_url_and_vault() {
        let json = r#"[{"id":"a1","title":"db01","vault":{"id":"v","name":"Infra"},
            "urls":[{"href":"https://x"},{"href":"ssh://db01:2222","primary":true}],
            "additional_information":"root"},
            {"id":"b2","title":"Alpha"}]"#;
        let entries = login_summaries(json).expect("parsed");
        assert_eq!(entries[0].name, "Alpha");
        let db = &entries[1];
        assert_eq!(db.username.as_deref(), Some("root"));
        assert_eq!(db.url.as_deref(), Some("ssh://db01:2222"));
        assert_eq!(db.host.as_deref(), Some("db01"));
        assert_eq!(db.organization.as_deref(), Some("Infra"));
    }

    #[test]
    fn a_missing_item_reads_as_not_found() {
        assert!(is_not_found("[ERROR] \"x\" isn't an item in any vault."));
        assert!(!is_not_found("You are not currently signed in."));
    }
}
