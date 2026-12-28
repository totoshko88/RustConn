//! Import source trait and result types.
//!
//! This module defines the core abstractions for the import engine,
//! allowing different import sources to be implemented uniformly.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::error::ImportError;
use crate::models::{Connection, ConnectionGroup, Credentials, SmartFolder, Snippet};
use crate::progress::ProgressReporter;

/// Maximum allowed import file size (50 MB).
const MAX_IMPORT_FILE_SIZE: u64 = 50 * 1024 * 1024;

/// Reads a file for import operations with consistent error handling.
///
/// This helper consolidates the duplicated file I/O pattern across all importers,
/// providing uniform error messages and reducing code duplication.
///
/// Includes a file size check (50 MB limit) to prevent out-of-memory conditions
/// when a user accidentally selects a very large file.
///
/// # Arguments
/// * `path` - Path to the file to read
/// * `source_name` - Human-readable name of the import source (e.g., "SSH config")
///
/// # Errors
/// Returns `ImportError::ParseError` if the file cannot be read or exceeds the
/// size limit.
///
/// # Example
/// ```ignore
/// let content = read_import_file(path, "SSH config")?;
/// ```
pub(super) fn read_import_file(path: &Path, source_name: &str) -> Result<String, ImportError> {
    check_import_file_size(path, source_name)?;

    fs::read_to_string(path).map_err(|e| ImportError::ParseError {
        source_name: source_name.to_string(),
        reason: format!("Failed to read {}: {}", path.display(), e),
    })
}

/// Reads a file for import operations as raw bytes.
///
/// Same size guard as [`read_import_file`], for formats that may be a binary
/// container (for example the compressed Royal TS `.rtsz` document).
///
/// # Errors
/// Returns `ImportError::ParseError` if the file cannot be read or exceeds the
/// size limit.
pub(super) fn read_import_bytes(path: &Path, source_name: &str) -> Result<Vec<u8>, ImportError> {
    check_import_file_size(path, source_name)?;

    fs::read(path).map_err(|e| ImportError::ParseError {
        source_name: source_name.to_string(),
        reason: format!("Failed to read {}: {}", path.display(), e),
    })
}

/// Rejects files above [`MAX_IMPORT_FILE_SIZE`] before they are read.
fn check_import_file_size(path: &Path, source_name: &str) -> Result<(), ImportError> {
    let metadata = fs::metadata(path).map_err(|e| ImportError::ParseError {
        source_name: source_name.to_string(),
        reason: format!("Cannot read {}: {}", path.display(), e),
    })?;

    if metadata.len() > MAX_IMPORT_FILE_SIZE {
        return Err(ImportError::ParseError {
            source_name: source_name.to_string(),
            reason: format!(
                "File too large ({:.1} MB, max {} MB)",
                metadata.len() as f64 / (1024.0 * 1024.0),
                MAX_IMPORT_FILE_SIZE / (1024 * 1024),
            ),
        });
    }

    Ok(())
}

/// A non-fatal warning about imported data, for the GUI to render.
///
/// `rustconn-core` is GUI-free and has no i18n, so a warning travels as a
/// typed reason rather than as a finished sentence. The GUI matches on the
/// variant and calls `i18n_f` with the literal `xgettext` extracted;
/// [`message`] returns that same literal so the two cannot drift apart, and
/// [`Display`] renders the untranslated English for the CLI, logs and tests.
///
/// [`message`]: Self::message
/// [`Display`]: std::fmt::Display
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportWarning {
    /// The source format encrypts passwords, so none could be imported.
    PasswordsEncrypted {
        /// Display name of the source format, for example `"Royal TS"`.
        source_name: &'static str,
    },
    /// An inline PEM CA certificate was written to a file so TLS works.
    InlineCaCertificateSaved {
        /// Path the certificate was written to.
        path: PathBuf,
    },
    /// An imported connection runs automation the user should review.
    ConnectionAutomation {
        /// Name of the imported connection.
        connection_name: String,
        /// Number of pre-connect and post-disconnect tasks.
        task_count: usize,
        /// Number of expect rules.
        expect_rule_count: usize,
    },
    /// A port the parser had to reject was replaced by the protocol default.
    PortIgnored {
        /// Name of the imported connection.
        connection_name: String,
        /// The raw value as it appeared in the source, for the user to find.
        rejected_port: String,
        /// Port the connection was imported on instead.
        port: u16,
    },
    /// A Cloud Sync document was imported as a one-way group.
    CloudSyncImportMode,
    /// Templates in the source are not carried by a batch import.
    TemplatesNotImported {
        /// Number of templates left behind.
        count: usize,
    },
    /// Clusters in the source are not carried by a batch import.
    ClustersNotImported {
        /// Number of clusters left behind.
        count: usize,
    },
    /// Global variables in the source are not carried by a batch import.
    VariablesNotImported {
        /// Number of variables left behind.
        count: usize,
    },
    /// A plain-FTP session was imported as SFTP because the target tool has no
    /// FTP client; the transport, port and authentication differ.
    FtpImportedAsSftp {
        /// Name of the imported connection.
        connection_name: String,
    },
    /// A saved password looked encrypted but did not decrypt, so it was left
    /// out rather than stored as the password.
    PasswordNotDecrypted {
        /// Name of the imported connection.
        connection_name: String,
    },
    /// The saved password is a placeholder (such as `<<KEYCHAIN>>`) standing
    /// for a password kept outside the file, so there was nothing to import.
    PasswordNotInConfig {
        /// Name of the imported connection.
        connection_name: String,
    },
    /// An imported connection has no name. It was kept as it is.
    ConnectionNameEmpty {
        /// 1-based position of the connection in the import.
        position: usize,
    },
    /// An imported connection has no host. It was kept as it is.
    ConnectionHostEmpty {
        /// Name of the imported connection.
        connection_name: String,
    },
    /// An imported connection has port 0. It was kept as it is.
    ConnectionPortZero {
        /// Name of the imported connection.
        connection_name: String,
    },
    /// An imported connection names a jump host that is not in the import.
    /// It was kept as it is.
    JumpHostMissing {
        /// Name of the imported connection.
        connection_name: String,
    },
    /// The source asked for an SSH tunnel that could not be turned into a jump
    /// host. The connection was imported without it.
    SshTunnelNotImported {
        /// Name of the imported connection.
        connection_name: String,
    },
    /// Remmina keeps its passwords in the Secret Service, which could not be
    /// reached, so no password was imported.
    RemminaKeyringUnavailable,
    /// An imported group has no name. It was kept as it is.
    GroupNameEmpty {
        /// 1-based position of the group in the import.
        position: usize,
    },
    /// An imported snippet has no name or no command. It was kept as it is.
    SnippetIncomplete {
        /// 1-based position of the snippet in the import.
        position: usize,
    },
}

impl ImportWarning {
    /// Returns the untranslated message template for this warning.
    ///
    /// The `{}` placeholders are filled left to right from [`Self::arguments`],
    /// which is what the GUI's `i18n_f` does with the same literal. Keep every
    /// template here byte-identical to its counterpart in the GUI, or
    /// `xgettext` will extract a msgid the dialog never looks up.
    #[must_use]
    pub const fn message(&self) -> &'static str {
        match self {
            Self::PasswordsEncrypted { .. } => {
                "Passwords were not imported: {} keeps them encrypted inside the document. The affected connections ask for a password on connect."
            }
            Self::InlineCaCertificateSaved { .. } => "Inline CA certificate saved to {}",
            Self::ConnectionAutomation { .. } => {
                "Connection '{}' has {} automation task(s) and {} expect rule(s) — review before running"
            }
            Self::PortIgnored { .. } => {
                "Connection '{}': ignored unusable Port '{}', using port {}"
            }
            Self::CloudSyncImportMode => {
                "Imported as Cloud Sync group (Import mode). Use Sync Now to keep it updated."
            }
            Self::TemplatesNotImported { .. } => {
                "{} template(s) skipped (not supported in batch import)"
            }
            Self::ClustersNotImported { .. } => {
                "{} cluster(s) skipped (not supported in batch import)"
            }
            Self::VariablesNotImported { .. } => {
                "{} variable(s) skipped (not supported in batch import)"
            }
            Self::PasswordNotDecrypted { .. } => {
                "Connection '{}': its saved password could not be decrypted, so it was not imported. The connection asks for a password on connect."
            }
            Self::PasswordNotInConfig { .. } => {
                "Connection '{}': Ásbrú does not keep its password in its config file, so it was not imported. The connection asks for a password on connect."
            }
            Self::FtpImportedAsSftp { .. } => {
                "Connection '{}' was an FTP session, imported as SFTP — RustConn has no FTP client. Check the port (SFTP uses 22), the credentials and whether the server speaks SFTP before connecting."
            }
            Self::ConnectionNameEmpty { .. } => {
                "Connection {} has no name. It was imported as it is; give it a name."
            }
            Self::ConnectionHostEmpty { .. } => {
                "Connection '{}' has no host. It was imported as it is; set a host before connecting."
            }
            Self::ConnectionPortZero { .. } => {
                "Connection '{}' has port 0. It was imported as it is; set a port before connecting."
            }
            Self::JumpHostMissing { .. } => {
                "Connection '{}' uses a jump host that is not part of this import. It was imported as it is; check its jump host before connecting."
            }
            Self::SshTunnelNotImported { .. } => {
                "Connection '{}' uses an SSH tunnel that could not be imported as a jump host. It was imported without it; set a jump host before connecting."
            }
            Self::RemminaKeyringUnavailable => {
                "Remmina passwords were not imported: the Secret Service (GNOME Keyring, KWallet or KeePassXC) is not reachable from RustConn. Start or unlock it, or allow access to org.freedesktop.secrets in a sandbox, and import again. The connections ask for a password on connect."
            }
            Self::GroupNameEmpty { .. } => {
                "Group {} has no name. It was imported as it is; give it a name."
            }
            Self::SnippetIncomplete { .. } => {
                "Snippet {} has no name or no command. It was imported as it is; complete it before running."
            }
        }
    }

    /// Returns the values that fill the placeholders of [`Self::message`].
    #[must_use]
    pub fn arguments(&self) -> Vec<String> {
        match self {
            Self::PasswordsEncrypted { source_name } => vec![(*source_name).to_string()],
            Self::InlineCaCertificateSaved { path } => vec![path.display().to_string()],
            Self::ConnectionAutomation {
                connection_name,
                task_count,
                expect_rule_count,
            } => vec![
                connection_name.clone(),
                task_count.to_string(),
                expect_rule_count.to_string(),
            ],
            Self::PortIgnored {
                connection_name,
                rejected_port,
                port,
            } => vec![
                connection_name.clone(),
                rejected_port.clone(),
                port.to_string(),
            ],
            Self::CloudSyncImportMode | Self::RemminaKeyringUnavailable => Vec::new(),
            Self::TemplatesNotImported { count }
            | Self::ClustersNotImported { count }
            | Self::VariablesNotImported { count } => vec![count.to_string()],
            Self::FtpImportedAsSftp { connection_name }
            | Self::PasswordNotDecrypted { connection_name }
            | Self::PasswordNotInConfig { connection_name }
            | Self::ConnectionHostEmpty { connection_name }
            | Self::ConnectionPortZero { connection_name }
            | Self::JumpHostMissing { connection_name }
            | Self::SshTunnelNotImported { connection_name } => vec![connection_name.clone()],
            Self::ConnectionNameEmpty { position }
            | Self::GroupNameEmpty { position }
            | Self::SnippetIncomplete { position } => vec![position.to_string()],
        }
    }
}

impl fmt::Display for ImportWarning {
    /// Renders the untranslated English message.
    ///
    /// Placeholders are filled by [`crate::placeholders::fill`], the function the
    /// GUI's `i18n_f` uses, so a warning reads the same in a log as it does in
    /// the dialog.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let arguments = self.arguments();
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        f.write_str(&crate::placeholders::fill(self.message(), &arguments))
    }
}

/// Result of an import operation containing successful imports and any issues encountered.
#[derive(Debug, Default)]
pub struct ImportResult {
    /// Successfully imported connections
    pub connections: Vec<Connection>,
    /// Successfully imported or created groups
    pub groups: Vec<ConnectionGroup>,
    /// Entries that were skipped (invalid but non-fatal)
    pub skipped: Vec<SkippedEntry>,
    /// Errors encountered during import
    pub errors: Vec<ImportError>,
    /// Credentials extracted during import, keyed by connection UUID
    pub credentials: HashMap<Uuid, Credentials>,
    /// Snippets imported (native format only)
    pub snippets: Vec<Snippet>,
    /// Smart folders imported (native format only)
    pub smart_folders: Vec<SmartFolder>,
    /// Warnings generated during import (non-fatal informational messages)
    pub warnings: Vec<ImportWarning>,
}

impl ImportResult {
    /// Creates a new empty import result
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the total number of entries processed
    #[must_use]
    pub fn total_processed(&self) -> usize {
        self.connections.len() + self.skipped.len() + self.errors.len()
    }

    /// Returns true if the import had any errors
    #[must_use]
    #[doc(hidden)]
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// Returns true if any entries were skipped
    #[must_use]
    pub fn has_skipped(&self) -> bool {
        !self.skipped.is_empty()
    }

    /// Returns a summary string of the import result
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "Imported: {}, Groups: {}, Skipped: {}, Errors: {}",
            self.connections.len(),
            self.groups.len(),
            self.skipped.len(),
            self.errors.len()
        )
    }

    /// Drops the connections whose lowercase name is a key of `existing`
    /// (name -> id of the connection already saved under it).
    ///
    /// A kept connection whose jump host was dropped is re-pointed at the
    /// existing connection, so a skipped bastion never leaves a dangling link.
    #[doc(hidden)]
    pub fn skip_existing(&mut self, existing: &HashMap<String, Uuid>) {
        self.skip_saved(|c| existing.get(&c.name.to_lowercase()).copied());
    }

    /// Drops the connections for which `saved` names an already saved one, and
    /// points every jump host reference to a dropped connection at that one.
    ///
    /// Returns the saved id for the id of each dropped connection.
    pub fn skip_saved(
        &mut self,
        saved: impl Fn(&Connection) -> Option<Uuid>,
    ) -> HashMap<Uuid, Uuid> {
        let remap: HashMap<Uuid, Uuid> = self
            .connections
            .iter()
            .filter_map(|c| Some((c.id, saved(c)?)))
            .collect();
        self.connections.retain(|c| !remap.contains_key(&c.id));
        self.remap_jump_hosts(&remap);
        remap
    }

    /// Gives a new id to each connection whose id `is_used` reports as taken.
    ///
    /// A native export carries the ids of the connections it was made from, so a
    /// copy imported next to them would replace them. The jump host references and
    /// the credentials of a renewed connection follow it.
    ///
    /// Returns the new id for each id that was taken.
    pub fn renew_used_ids(&mut self, is_used: impl Fn(Uuid) -> bool) -> HashMap<Uuid, Uuid> {
        let mut remap = HashMap::new();
        for conn in &mut self.connections {
            if is_used(conn.id) {
                let fresh = Uuid::new_v4();
                remap.insert(conn.id, fresh);
                conn.id = fresh;
            }
        }
        self.remap_jump_hosts(&remap);
        for (old, new) in &remap {
            if let Some(credentials) = self.credentials.remove(old) {
                self.credentials.insert(*new, credentials);
            }
        }
        remap
    }

    /// Replaces the ids in every jump host reference by those `remap` gives.
    fn remap_jump_hosts(&mut self, remap: &HashMap<Uuid, Uuid>) {
        let update = |id: &mut Uuid| {
            if let Some(new_id) = remap.get(id) {
                *id = *new_id;
            }
        };
        for conn in &mut self.connections {
            if let Some(mut id) = conn.jump_host_id() {
                update(&mut id);
                conn.set_jump_host_id(id);
            }
            conn.fallback_jump_host_ids.iter_mut().for_each(update);
        }
        for group in &mut self.groups {
            group.ssh_jump_host_id.iter_mut().for_each(update);
            group.ssh_fallback_jump_host_ids.iter_mut().for_each(update);
        }
    }

    /// Adds a connection to the result
    pub fn add_connection(&mut self, connection: Connection) {
        // Warn about imported connections with automation/expect rules (TASK-005)
        let expect_count = connection.automation.expect_rules.len();
        let has_tasks =
            connection.pre_connect_task.is_some() || connection.post_disconnect_task.is_some();
        if has_tasks || expect_count > 0 {
            let task_count = usize::from(connection.pre_connect_task.is_some())
                + usize::from(connection.post_disconnect_task.is_some());
            self.add_warning(ImportWarning::ConnectionAutomation {
                connection_name: connection.name.clone(),
                task_count,
                expect_rule_count: expect_count,
            });
        }
        self.connections.push(connection);
    }

    /// Adds a group to the result
    pub fn add_group(&mut self, group: ConnectionGroup) {
        self.groups.push(group);
    }

    /// Adds a skipped entry to the result
    pub fn add_skipped(&mut self, entry: SkippedEntry) {
        self.skipped.push(entry);
    }

    /// Adds an error to the result
    pub fn add_error(&mut self, error: ImportError) {
        self.errors.push(error);
    }

    /// Adds a non-fatal warning about the imported data.
    ///
    /// Use it for a limitation of the source format that the user has to act
    /// on, such as passwords a format cannot export. Pick the [`ImportWarning`]
    /// variant that fits, or add one — the GUI translates per variant, so a
    /// warning cannot be expressed as free text here.
    pub fn add_warning(&mut self, warning: ImportWarning) {
        self.warnings.push(warning);
    }

    /// Adds credentials for a connection
    pub fn add_credentials(&mut self, connection_id: Uuid, creds: Credentials) {
        self.credentials.insert(connection_id, creds);
    }

    /// Returns true if the import has any credentials to store
    #[must_use]
    pub fn has_credentials(&self) -> bool {
        !self.credentials.is_empty()
    }

    /// Merges another import result into this one
    pub fn merge(&mut self, other: Self) {
        self.connections.extend(other.connections);
        self.groups.extend(other.groups);
        self.skipped.extend(other.skipped);
        self.errors.extend(other.errors);
        self.credentials.extend(other.credentials);
        self.snippets.extend(other.snippets);
        self.smart_folders.extend(other.smart_folders);
        self.warnings.extend(other.warnings);
    }
}

/// An entry that was skipped during import
#[derive(Debug, Clone)]
pub struct SkippedEntry {
    /// Identifier or name of the skipped entry
    pub identifier: String,
    /// Reason why the entry was skipped
    pub reason: String,
    /// Source location (file path, line number, etc.)
    pub location: Option<String>,
}

impl SkippedEntry {
    /// Creates a new skipped entry
    #[must_use]
    pub fn new(identifier: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            identifier: identifier.into(),
            reason: reason.into(),
            location: None,
        }
    }

    /// Creates a new skipped entry with location information
    #[must_use]
    pub fn with_location(
        identifier: impl Into<String>,
        reason: impl Into<String>,
        location: impl Into<String>,
    ) -> Self {
        Self {
            identifier: identifier.into(),
            reason: reason.into(),
            location: Some(location.into()),
        }
    }
}

/// Information about a field that was not imported
#[derive(Debug, Clone)]
pub struct SkippedField {
    /// Name of the connection this field belongs to
    pub connection_name: String,
    /// Name of the field that was skipped
    pub field_name: String,
    /// Original value that couldn't be imported
    pub original_value: Option<String>,
    /// Reason why the field was skipped
    pub reason: SkippedFieldReason,
}

/// Reason why a field was skipped during import
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkippedFieldReason {
    /// Field is not supported by the target protocol
    NotSupported,
    /// Field value is invalid or malformed
    InvalidValue,
    /// Field is deprecated in the source format
    Deprecated,
    /// Field requires a feature that is not available
    FeatureUnavailable,
    /// Field is intentionally ignored (e.g., UI-only settings)
    Ignored,
    /// Unknown field in source format
    Unknown,
}

impl SkippedFieldReason {
    /// Returns a human-readable description of the reason
    #[must_use]
    pub const fn description(&self) -> &'static str {
        match self {
            Self::NotSupported => "Field not supported by target protocol",
            Self::InvalidValue => "Invalid or malformed value",
            Self::Deprecated => "Deprecated field in source format",
            Self::FeatureUnavailable => "Required feature not available",
            Self::Ignored => "Field intentionally ignored",
            Self::Unknown => "Unknown field in source format",
        }
    }
}

impl SkippedField {
    /// Creates a new skipped field entry
    #[must_use]
    pub fn new(
        connection_name: impl Into<String>,
        field_name: impl Into<String>,
        reason: SkippedFieldReason,
    ) -> Self {
        Self {
            connection_name: connection_name.into(),
            field_name: field_name.into(),
            original_value: None,
            reason,
        }
    }

    /// Creates a skipped field with the original value
    #[must_use]
    #[doc(hidden)]
    pub fn with_value(
        connection_name: impl Into<String>,
        field_name: impl Into<String>,
        value: impl Into<String>,
        reason: SkippedFieldReason,
    ) -> Self {
        Self {
            connection_name: connection_name.into(),
            field_name: field_name.into(),
            original_value: Some(value.into()),
            reason,
        }
    }
}

/// Detailed import statistics with field-level tracking
#[derive(Debug, Clone, Default)]
pub struct ImportStatistics {
    /// Total connections processed
    pub total_connections: usize,
    /// Successfully imported connections
    pub imported_connections: usize,
    /// Connections that failed to import
    pub failed_connections: usize,
    /// Total groups processed
    pub total_groups: usize,
    /// Successfully imported groups
    pub imported_groups: usize,
    /// Fields that were skipped during import
    pub skipped_fields: Vec<SkippedField>,
    /// Warnings generated during import
    pub warnings: Vec<String>,
}

impl ImportStatistics {
    /// Creates new empty statistics
    #[must_use]
    pub const fn new() -> Self {
        Self {
            total_connections: 0,
            imported_connections: 0,
            failed_connections: 0,
            total_groups: 0,
            imported_groups: 0,
            skipped_fields: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Records a successful connection import
    #[doc(hidden)]
    pub fn record_connection_success(&mut self) {
        self.total_connections += 1;
        self.imported_connections += 1;
    }

    /// Records a failed connection import
    #[doc(hidden)]
    pub fn record_connection_failure(&mut self) {
        self.total_connections += 1;
        self.failed_connections += 1;
    }

    /// Records a successful group import
    #[doc(hidden)]
    pub fn record_group_success(&mut self) {
        self.total_groups += 1;
        self.imported_groups += 1;
    }

    /// Records a skipped field
    #[doc(hidden)]
    pub fn record_skipped_field(&mut self, field: SkippedField) {
        self.skipped_fields.push(field);
    }

    /// Records a warning
    #[doc(hidden)]
    pub fn record_warning(&mut self, warning: impl Into<String>) {
        self.warnings.push(warning.into());
    }

    /// Returns true if any fields were skipped
    #[must_use]
    #[doc(hidden)]
    pub fn has_skipped_fields(&self) -> bool {
        !self.skipped_fields.is_empty()
    }

    /// Returns true if any warnings were generated
    #[must_use]
    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    /// Returns the success rate as a percentage
    #[must_use]
    pub fn success_rate(&self) -> f64 {
        if self.total_connections == 0 {
            100.0
        } else {
            (self.imported_connections as f64 / self.total_connections as f64) * 100.0
        }
    }

    /// Returns a summary of skipped fields grouped by reason
    #[must_use]
    pub fn skipped_fields_summary(&self) -> std::collections::HashMap<SkippedFieldReason, usize> {
        let mut summary = std::collections::HashMap::new();
        for field in &self.skipped_fields {
            *summary.entry(field.reason).or_insert(0) += 1;
        }
        summary
    }

    /// Returns skipped fields for a specific connection
    #[must_use]
    #[doc(hidden)]
    pub fn skipped_fields_for_connection(&self, connection_name: &str) -> Vec<&SkippedField> {
        self.skipped_fields
            .iter()
            .filter(|f| f.connection_name == connection_name)
            .collect()
    }

    /// Generates a detailed report of the import
    #[must_use]
    #[doc(hidden)]
    pub fn detailed_report(&self) -> String {
        use std::fmt::Write;

        let mut report = String::new();

        let _ = write!(
            report,
            "Import Statistics:\n\
             - Connections: {}/{} imported ({:.1}% success)\n\
             - Groups: {}/{} imported\n\
             - Skipped fields: {}\n\
             - Warnings: {}\n",
            self.imported_connections,
            self.total_connections,
            self.success_rate(),
            self.imported_groups,
            self.total_groups,
            self.skipped_fields.len(),
            self.warnings.len()
        );

        if !self.skipped_fields.is_empty() {
            report.push_str("\nSkipped Fields:\n");
            for (reason, count) in self.skipped_fields_summary() {
                let _ = writeln!(report, "  - {}: {count}", reason.description());
            }
        }

        if !self.warnings.is_empty() {
            report.push_str("\nWarnings:\n");
            for warning in &self.warnings {
                let _ = writeln!(report, "  - {warning}");
            }
        }

        report
    }
}

/// Trait for import source implementations.
///
/// Each import source (SSH config, Asbru-CM, Remmina, Ansible) implements
/// this trait to provide a uniform interface for importing connections.
pub trait ImportSource: Send + Sync {
    /// Returns the unique identifier for this import source
    fn source_id(&self) -> &'static str;

    /// Returns a human-readable name for this import source
    fn display_name(&self) -> &'static str;

    /// Checks if this import source is available (e.g., config files exist)
    fn is_available(&self) -> bool;

    /// Returns the default paths where this source looks for configuration
    fn default_paths(&self) -> Vec<std::path::PathBuf>;

    /// Imports connections from the source
    ///
    /// # Errors
    ///
    /// Returns an error if the import fails completely (e.g., file not found).
    /// Partial failures (invalid entries) are recorded in the `ImportResult`.
    fn import(&self) -> Result<ImportResult, ImportError>;

    /// Imports connections from a specific path
    ///
    /// # Errors
    ///
    /// Returns an error if the import fails completely.
    fn import_from_path(&self, path: &std::path::Path) -> Result<ImportResult, ImportError>;

    /// Imports connections from a specific path with progress reporting.
    ///
    /// This method allows callers to receive progress updates during the import
    /// and optionally cancel the operation.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to import from
    /// * `progress` - Optional progress reporter for receiving updates
    ///
    /// # Errors
    ///
    /// Returns an error if the import fails completely or is cancelled.
    fn import_from_path_with_progress(
        &self,
        path: &std::path::Path,
        progress: Option<&dyn ProgressReporter>,
    ) -> Result<ImportResult, ImportError> {
        // Default implementation delegates to import_from_path
        // Subclasses can override for actual progress reporting
        if let Some(reporter) = progress {
            reporter.report(0, 1, "Starting import...");
            if reporter.is_cancelled() {
                return Err(ImportError::Cancelled);
            }
        }

        let result = self.import_from_path(path)?;

        if let Some(reporter) = progress {
            reporter.report(1, 1, "Import complete");
        }

        Ok(result)
    }

    /// Imports connections from the source with progress reporting.
    ///
    /// # Arguments
    ///
    /// * `progress` - Optional progress reporter for receiving updates
    ///
    /// # Errors
    ///
    /// Returns an error if the import fails completely or is cancelled.
    fn import_with_progress(
        &self,
        progress: Option<&dyn ProgressReporter>,
    ) -> Result<ImportResult, ImportError> {
        let paths = self.default_paths();

        if paths.is_empty() {
            return Err(ImportError::FileNotFound(std::path::PathBuf::from(
                "No default paths found",
            )));
        }

        let total = paths.len();
        let mut combined_result = ImportResult::new();

        for (index, path) in paths.iter().enumerate() {
            if let Some(reporter) = progress {
                reporter.report(index, total, &format!("Importing from {}", path.display()));
                if reporter.is_cancelled() {
                    return Err(ImportError::Cancelled);
                }
            }

            match self.import_from_path(path) {
                Ok(result) => combined_result.merge(result),
                Err(e) => combined_result.add_error(e),
            }
        }

        if let Some(reporter) = progress {
            reporter.report(total, total, "Import complete");
        }

        Ok(combined_result)
    }
}

#[cfg(test)]
mod skip_existing_tests {
    use super::*;

    /// A native export imported where it was made: the copies must not take the
    /// place of the saved connections, and must still reach each other.
    #[test]
    fn renew_used_ids_keeps_references_together() {
        let bastion = Connection::new_ssh("bastion".into(), "b".into(), 22);
        let mut target = Connection::new_ssh("target".into(), "t".into(), 22);
        target.set_jump_host_id(bastion.id);
        target.fallback_jump_host_ids = vec![bastion.id];
        let fresh = Connection::new_ssh("fresh".into(), "f".into(), 22);
        let mut group = ConnectionGroup::new("g".into());
        group.ssh_jump_host_id = Some(bastion.id);
        let used = [bastion.id, target.id];

        let mut result = ImportResult::new();
        result
            .credentials
            .insert(target.id, Credentials::with_username("u"));
        result.connections = vec![bastion, target, fresh.clone()];
        result.groups = vec![group];
        result.renew_used_ids(|id| used.contains(&id));

        let ids: Vec<Uuid> = result.connections.iter().map(|c| c.id).collect();
        assert!(ids[..2].iter().all(|id| !used.contains(id)));
        assert_eq!(ids[2], fresh.id);
        assert_eq!(result.connections[1].jump_host_id(), Some(ids[0]));
        assert_eq!(result.connections[1].fallback_jump_host_ids, [ids[0]]);
        assert_eq!(result.groups[0].ssh_jump_host_id, Some(ids[0]));
        assert!(result.credentials.contains_key(&ids[1]));
    }

    #[test]
    fn skipped_bastion_relinks_kept_connection_to_the_existing_one() {
        let bastion = Connection::new_ssh("root@bastion (SSH tunnel)".into(), "bastion".into(), 22);
        let mut rdp = Connection::new_rdp("new-rdp".into(), "10.0.0.5".into(), 3389);
        rdp.set_jump_host_id(bastion.id);
        let existing_id = Uuid::new_v4();
        let mut result = ImportResult::new();
        result.connections = vec![bastion, rdp];

        let existing = HashMap::from([("root@bastion (ssh tunnel)".to_string(), existing_id)]);
        result.skip_existing(&existing);

        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.connections[0].jump_host_id(), Some(existing_id));
    }

    /// A batch import must carry the passwords and snippets of every file.
    #[test]
    fn merge_keeps_snippets_and_credentials() {
        let conn = Connection::new_ssh("web".into(), "w".into(), 22);
        let mut first = ImportResult::new();
        first
            .credentials
            .insert(conn.id, Credentials::with_username("u"));
        first.connections.push(conn.clone());
        let mut second = ImportResult::new();
        second
            .snippets
            .push(Snippet::new("ls".into(), "ls -l".into()));

        first.merge(second);

        assert_eq!(first.snippets.len(), 1);
        assert!(first.credentials.contains_key(&conn.id));
    }
}
