//! Variables system for `RustConn`
//!
//! This module provides a hierarchical variable system with support for:
//! - Global and connection-level variables
//! - Variable substitution in strings using `${variable_name}` syntax
//! - Nested variable resolution with cycle detection
//! - Secure storage for secret variables

mod ask;
mod manager;

pub use ask::{AskSpec, is_ask_directive};
use chrono::{DateTime, Utc};
pub(crate) use manager::builtin_temporal;
pub use manager::{TerminalSubstitution, VARIABLE_REGEX, VariableManager};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroize;

/// Maximum depth for nested variable resolution
pub const MAX_NESTING_DEPTH: usize = 10;

/// A variable definition with optional secret flag
///
/// Variables can be defined at different scopes (global, connection)
/// and can be marked as secret for secure storage and masked display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    /// The variable name (used in `${name}` references)
    pub name: String,
    /// The variable value.
    ///
    /// When `is_secret` is `true`, this value is zeroized on drop to prevent
    /// credential leakage in memory. A full migration to `SecretString` is not
    /// feasible here because `Variable` must remain `Serialize + Deserialize`
    /// for settings persistence, and `SecretString` intentionally blocks
    /// serialization. The `Drop` impl below ensures secret values are scrubbed.
    pub value: String,
    /// Whether this variable contains sensitive data
    pub is_secret: bool,
    /// Optional description for documentation
    pub description: Option<String>,
    /// Optional custom KeePass entry path for secret lookup.
    ///
    /// When set, the variable's secret value is read from this specific entry
    /// in the KeePass database instead of the default `rustconn/var/{name}` path.
    /// This allows reusing existing KeePass entries (e.g., `Internet/MyRouter`)
    /// without duplicating them under the RustConn hierarchy.
    ///
    /// The path is relative to the database root (no leading `/`).
    /// Example: `Network/Switches/RADIUS_Secret`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdbx_entry_path: Option<String>,
    /// Optional custom vault entry name for non-KeePass backends.
    ///
    /// When set, the variable's secret value is read from an existing vault
    /// entry matched by **exact name** (Bitwarden, 1Password, Passbolt, Pass)
    /// instead of the default `rustconn/var/{name}` key.
    /// This allows reusing existing vault entries without duplicating them.
    ///
    /// Example: `"AD Credentials"` (matches Bitwarden item named exactly that)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_entry_name: Option<String>,
    /// When the user last created or changed this variable, for Simple Sync.
    ///
    /// `None` for one not edited since this field exists (0.31), and for one that
    /// an older version wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

impl Drop for Variable {
    fn drop(&mut self) {
        if self.is_secret {
            self.value.zeroize();
        }
    }
}

impl Variable {
    /// Creates a new variable with the given name and value
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            is_secret: false,
            description: None,
            kdbx_entry_path: None,
            vault_entry_name: None,
            updated_at: None,
        }
    }

    /// Creates a new secret variable
    #[must_use]
    pub fn new_secret(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            is_secret: true,
            description: None,
            kdbx_entry_path: None,
            vault_entry_name: None,
            updated_at: None,
        }
    }

    /// Sets the description for this variable
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets whether this variable is secret
    #[must_use]
    #[doc(hidden)]
    pub const fn with_secret(mut self, is_secret: bool) -> Self {
        self.is_secret = is_secret;
        self
    }

    /// Returns the value for display, masking secret values
    #[must_use]
    pub fn display_value(&self) -> &str {
        if self.is_secret {
            "********"
        } else {
            &self.value
        }
    }

    /// Returns true if this variable is marked as secret
    #[must_use]
    pub const fn is_secret(&self) -> bool {
        self.is_secret
    }
}

/// Generates the secret backend lookup key for a secret variable.
///
/// Format: `rustconn/var/{name}`
#[must_use]
pub fn variable_secret_key(name: &str) -> String {
    format!("rustconn/var/{name}")
}

/// Returns the effective KeePass lookup key for a variable.
///
/// If the variable has a custom `kdbx_entry_path`, that path is used directly
/// (without the `RustConn/` prefix — the caller adds it). Otherwise falls back
/// to the standard `rustconn/var/{name}` format.
#[must_use]
pub fn variable_kdbx_lookup_key(var: &Variable) -> String {
    if let Some(ref custom_path) = var.kdbx_entry_path
        && !custom_path.trim().is_empty()
    {
        return custom_path.clone();
    }
    variable_secret_key(&var.name)
}

/// Extracts the unique `${name}` variable names from a template.
///
/// Returns each distinct name once, in **first-seen (template) order** — the
/// order the user wrote them in. This is the single canonical extractor for the
/// whole workspace: [`crate::snippet::SnippetManager::extract_variables`] and the
/// GUI's `utils::extract_variables` both delegate here, so a template always
/// yields the same ordered list regardless of which caller asked. Template order
/// is deliberate: a variable-prompt form shows its fields in the order they
/// appear in the command, which reads more naturally than an alphabetical sort.
///
/// # Returns
///
/// A vector of unique variable names in first-seen order (empty for plain text).
#[must_use]
pub fn extract_variable_names(template: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for cap in VARIABLE_REGEX.captures_iter(template) {
        if let Some(var_match) = cap.get(1) {
            let name = var_match.as_str().to_string();
            if !found.contains(&name) {
                found.push(name);
            }
        }
    }
    found
}

/// Names of the variables that `sources` reference, directly or through the
/// values of the variables they reach (`${HOST}` → `db.${DOMAIN}` → `DOMAIN`).
///
/// Only values known here are followed: a secret still in the vault adds its
/// own name, not what its value may reference. Names are compared exactly, the
/// way [`VariableManager`] looks them up. A cycle ends, since each name is
/// visited once.
#[must_use]
pub fn referenced_variable_names<'a>(
    sources: impl IntoIterator<Item = &'a str>,
    known: &[Variable],
) -> std::collections::BTreeSet<String> {
    let mut found = std::collections::BTreeSet::new();
    let mut queue: Vec<String> = sources
        .into_iter()
        .flat_map(extract_variable_names)
        .collect();
    while let Some(name) = queue.pop() {
        if found.contains(&name) {
            continue;
        }
        for var in known
            .iter()
            .filter(|v| v.name == name && !v.value.is_empty())
        {
            queue.extend(extract_variable_names(&var.value));
        }
        found.insert(name);
    }
    found
}

/// Variable scope for resolution
///
/// Variables are resolved in order from most specific to least specific:
/// Connection -> Global
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VariableScope {
    /// Global variables available to all connections
    Global,
    /// Connection-level variables specific to a single connection
    Connection(Uuid),
}

impl VariableScope {
    /// Returns the parent scope for resolution chain
    ///
    /// Connection -> Global -> None
    #[must_use]
    pub const fn parent(&self) -> Option<Self> {
        match self {
            Self::Connection(_) => Some(Self::Global),
            Self::Global => None,
        }
    }
}

/// Errors that can occur during variable operations
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum VariableError {
    /// Variable reference not found in any scope
    #[error("Undefined variable: {0}")]
    Undefined(String),

    /// Circular reference detected during resolution
    #[error("Circular reference detected: {0}")]
    CircularReference(String),

    /// Invalid variable syntax
    #[error("Invalid syntax: {0}")]
    InvalidSyntax(String),

    /// Maximum nesting depth exceeded during resolution
    #[error("Maximum nesting depth ({0}) exceeded")]
    MaxDepthExceeded(usize),

    /// Empty variable name
    #[error("Empty variable name")]
    EmptyName,

    /// Resolved value contains characters unsafe for command arguments
    #[error("Variable '{name}' contains unsafe characters for command use: {reason}")]
    UnsafeValue {
        /// Variable name
        name: String,
        /// Reason the value is unsafe
        reason: String,
    },
}

/// Result type for variable operations
pub type VariableResult<T> = std::result::Result<T, VariableError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_nothing_references_is_not_wanted() {
        let vars = [
            Variable::new("HOST", "db.${DOMAIN}"),
            Variable::new("DOMAIN", "example.org"),
            Variable::new_secret("TOKEN", ""),
        ];
        let wanted = referenced_variable_names(["${HOST}"], &vars);
        assert!(wanted.contains("HOST"));
        assert!(wanted.contains("DOMAIN"));
        assert!(!wanted.contains("TOKEN"));
    }

    #[test]
    fn a_cycle_terminates() {
        let vars = [Variable::new("A", "${B}"), Variable::new("B", "${A}")];
        assert_eq!(referenced_variable_names(["${A}"], &vars).len(), 2);
    }

    #[test]
    fn plain_text_wants_nothing() {
        let vars = [Variable::new_secret("TOKEN", "")];
        assert!(referenced_variable_names(["db.example.org", ""], &vars).is_empty());
    }

    #[test]
    fn names_are_compared_exactly() {
        let vars = [Variable::new_secret("Token", "")];
        let wanted = referenced_variable_names(["${token}"], &vars);
        assert!(wanted.contains("token"));
        assert!(!wanted.contains("Token"));
    }

    #[test]
    fn a_secret_with_an_empty_value_is_not_followed() {
        let vars = [Variable::new_secret("A", "")];
        assert_eq!(referenced_variable_names(["${A}"], &vars).len(), 1);
    }

    #[test]
    fn test_variable_new() {
        let var = Variable::new("test", "value");
        assert_eq!(var.name, "test");
        assert_eq!(var.value, "value");
        assert!(!var.is_secret);
        assert!(var.description.is_none());
    }

    #[test]
    fn test_variable_new_secret() {
        let var = Variable::new_secret("password", "secret123");
        assert_eq!(var.name, "password");
        assert_eq!(var.value, "secret123");
        assert!(var.is_secret);
    }

    #[test]
    fn test_variable_with_description() {
        let var = Variable::new("host", "example.com").with_description("The target host");
        assert_eq!(var.description, Some("The target host".to_string()));
    }

    #[test]
    fn test_variable_scope_parent() {
        assert_eq!(VariableScope::Global.parent(), None);
        assert_eq!(
            VariableScope::Connection(Uuid::nil()).parent(),
            Some(VariableScope::Global)
        );
    }

    #[test]
    fn test_variable_serialization() {
        let var = Variable::new("test", "value")
            .with_description("A test variable")
            .with_secret(true);

        let json = serde_json::to_string(&var).unwrap();
        let parsed: Variable = serde_json::from_str(&json).unwrap();

        assert_eq!(var, parsed);
    }

    #[test]
    fn test_display_value_masks_secrets() {
        let secret_var = Variable::new_secret("password", "super_secret_123");
        assert_eq!(secret_var.display_value(), "********");

        let normal_var = Variable::new("host", "example.com");
        assert_eq!(normal_var.display_value(), "example.com");
    }

    #[test]
    fn test_is_secret_method() {
        let secret_var = Variable::new_secret("password", "secret");
        assert!(secret_var.is_secret());

        let normal_var = Variable::new("host", "example.com");
        assert!(!normal_var.is_secret());
    }
}
