//! Asbru-CM configuration importer.
//!
//! Parses Asbru-CM YAML configuration files from ~/.config/pac/ or ~/.config/asbru/
//!
//! # Password Import
//!
//! Ásbrú-CM keeps each connection's password in its config file, encrypted with
//! Blowfish-CBC under a key fixed in its source (see [`cipher`]). That hides the
//! text from a casual look but protects nothing. With
//! [`with_password_import(true)`](AsbruImporter::with_password_import) the
//! importer decrypts the passwords and returns them in
//! [`ImportResult::credentials`], for the caller to store in the secret backend
//! the user chose; the connections read them from there (`PasswordSource::Vault`).
//! Disabled by default. SSH key passphrases are not imported: RustConn asks for
//! them when they are needed and never keeps them in a backend.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use uuid::Uuid;

use super::normalize::split_words;
use super::traits::{ImportResult, ImportSource, ImportWarning, SkippedEntry, read_import_file};
use crate::error::ImportError;
use crate::models::{
    Connection, ConnectionGroup, Credentials, PasswordSource, ProtocolConfig, RdpConfig,
    RdpDisplayMode, Resolution, SshAuthMethod, SshConfig, SshKeySource, TelnetConfig, VncConfig,
};

/// Importer for Asbru-CM configuration files.
///
/// Asbru-CM stores connections in YAML format, typically in
/// ~/.config/pac/ (legacy) or ~/.config/asbru/
pub struct AsbruImporter {
    /// Custom paths to search for Asbru config
    custom_paths: Vec<PathBuf>,
    /// Whether to import passwords from YAML (disabled by default for security)
    import_passwords: bool,
}

/// Asbru-CM entry from YAML (flat format with UUID keys)
/// This handles the actual Asbru-CM export format where entries are flat
/// with `_is_group` field to distinguish groups from connections
#[derive(Debug, Deserialize)]
struct AsbruEntry {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    ip: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    user: Option<String>,
    /// Password field - may be plain text or encrypted
    /// Asbru-CM stores passwords as "pass" in YAML
    /// Currently parsed for YAML completeness but not imported by default for security
    ///
    /// Held as [`SecretString`] rather than a plain `String` so the plaintext
    /// Ásbrú stores in its YAML is wrapped the moment it is parsed, redacts
    /// itself in `Debug`, and zeroises on drop — matching the RDM importer
    /// (`rdm.rs`) and `secrets-guide.md` rule #6.
    #[serde(default)]
    pass: Option<SecretString>,
    /// Alternative password field name used in some Asbru versions.
    ///
    /// Same [`SecretString`] handling as [`Self::pass`].
    #[serde(default)]
    password: Option<SecretString>,
    #[serde(default, rename = "type")]
    protocol_type: Option<String>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    auth_type: Option<String>,
    #[serde(default, rename = "public key")]
    public_key: Option<String>,
    #[serde(default)]
    options: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// 0 = connection, 1 = group
    #[serde(default, rename = "_is_group")]
    is_group: Option<i32>,
    /// Parent UUID for hierarchy
    #[serde(default)]
    parent: Option<String>,
    /// Children (usually empty `HashMap` for connections)
    ///
    /// Parsed from YAML for structural completeness but not currently used
    /// for nested group import. Asbru-CM stores children as a flat structure
    /// with parent references rather than nested objects. This field must be
    /// present to correctly deserialize the YAML structure.
    #[serde(default)]
    #[expect(dead_code, reason = "Required for YAML deserialization completeness")]
    children: Option<HashMap<String, serde_yaml::Value>>,
}

impl AsbruImporter {
    /// Creates a new Asbru-CM importer with default paths
    #[must_use]
    pub const fn new() -> Self {
        Self {
            custom_paths: Vec::new(),
            import_passwords: false,
        }
    }

    /// Creates a new Asbru-CM importer with custom paths
    #[must_use]
    pub const fn with_paths(paths: Vec<PathBuf>) -> Self {
        Self {
            custom_paths: paths,
            import_passwords: false,
        }
    }

    /// Enables or disables password import from Asbru YAML files.
    ///
    /// **Security Warning:** Asbru-CM stores passwords in YAML files, which may be
    /// plain text or weakly encrypted. Enabling this option will mark connections
    /// as having stored passwords, but the actual password storage depends on your
    /// configured secret backend.
    ///
    /// After import, consider:
    /// - Moving passwords to a secure backend (libsecret, KeePassXC)
    /// - Deleting the original Asbru config file
    /// - Using SSH keys instead of passwords
    #[must_use]
    pub const fn with_password_import(mut self, import: bool) -> Self {
        self.import_passwords = import;
        self
    }

    /// Returns whether password import is enabled
    #[must_use]
    #[doc(hidden)]
    pub const fn imports_passwords(&self) -> bool {
        self.import_passwords
    }

    /// Extracts hostname from an Asbru entry using fallback chain.
    ///
    /// Tries fields in order: ip → host → name → title
    /// Filters out "tmp", empty values, and placeholder names.
    /// For name/title fields, only extracts if they look like hostnames
    /// (contain dots, are IP addresses, or contain dynamic variables).
    #[expect(
        clippy::unused_self,
        reason = "method is part of a uniform helper API where most operations need &self; keeping &self preserves the consistent signature"
    )]
    fn extract_hostname(&self, entry: &AsbruEntry) -> Option<String> {
        // Try ip field first
        if let Some(ip) = &entry.ip
            && Self::is_valid_hostname(ip)
        {
            return Some(ip.clone());
        }

        // Try host field
        if let Some(host) = &entry.host
            && Self::is_valid_hostname(host)
        {
            return Some(host.clone());
        }

        // Try extracting from name field if it looks like a hostname
        if let Some(name) = &entry.name
            && Self::looks_like_hostname(name)
        {
            return Some(name.clone());
        }

        // Try extracting from title field if it looks like a hostname
        if let Some(title) = &entry.title
            && Self::looks_like_hostname(title)
        {
            return Some(title.clone());
        }

        None
    }

    /// Checks if a string is a valid hostname (not empty, not "tmp", not placeholder)
    fn is_valid_hostname(s: &str) -> bool {
        let trimmed = s.trim();
        !trimmed.is_empty()
            && trimmed.to_lowercase() != "tmp"
            && !trimmed.eq_ignore_ascii_case("placeholder")
            && !trimmed.eq_ignore_ascii_case("none")
    }

    /// Checks if a string looks like a hostname (contains dots, is IP-like, or has variables)
    fn looks_like_hostname(s: &str) -> bool {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.to_lowercase() == "tmp" {
            return false;
        }

        // Contains dynamic variable syntax - preserve as-is
        if Self::contains_dynamic_variable(trimmed) {
            return true;
        }

        // Contains dots (like a FQDN)
        if trimmed.contains('.') {
            return true;
        }

        // Looks like an IP address
        if trimmed.parse::<std::net::IpAddr>().is_ok() {
            return true;
        }

        false
    }

    /// Converts Asbru global variable syntax `<GV:VAR_NAME>` to RustConn syntax `${VAR_NAME}`
    ///
    /// Asbru-CM uses `<GV:variable_name>` for global variables.
    /// RustConn uses `${variable_name}` syntax.
    ///
    /// # Examples
    ///
    /// - `<GV:US_Parrallels_User>` → `${US_Parrallels_User}`
    /// - `<GV:dp_SSH_username>` → `${dp_SSH_username}`
    /// - `admin` → `admin` (unchanged)
    fn convert_asbru_variables(s: &str) -> String {
        use std::sync::LazyLock;
        // Match <GV:variable_name> pattern and replace with ${variable_name}
        // Variable names can contain letters, numbers, and underscores
        static ASBRU_GV_REGEX: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"<GV:([a-zA-Z_][a-zA-Z0-9_]*)>")
                .expect("ASBRU_GV_REGEX is a valid regex pattern")
        });
        // Use $$ to escape the literal $ in the replacement string
        ASBRU_GV_REGEX.replace_all(s, "$${$1}").into_owned()
    }

    /// Checks if a string contains dynamic variable syntax (${VAR} or $VAR)
    fn contains_dynamic_variable(s: &str) -> bool {
        s.contains("${")
            || s.contains("<GV:")
            || (s.contains('$') && s.chars().any(|c| c.is_ascii_alphabetic()))
    }

    /// Parses the Ásbrú-CM xfreerdp options string for the two RDP settings
    /// RustConn can carry: the domain (`/d:DOMAIN`) and a fixed geometry
    /// (`/size:WIDTHxHEIGHT`).
    ///
    /// Ásbrú stores RDP configuration as a literal xfreerdp command line in the
    /// connection's `options` field (upstream `PACMethod_xfreerdp.pm`), so the
    /// tokens parsed here are the real wire format, not invented keys. The
    /// percentage form (`/size:90%`) is a scaling mode with no fixed width/height
    /// and is intentionally ignored. Returns `(domain, resolution)`.
    fn parse_asbru_rdp_options(options: &str) -> (Option<String>, Option<Resolution>) {
        let mut domain = None;
        let mut resolution = None;

        for token in options.split_whitespace() {
            if let Some(dom) = token.strip_prefix("/d:") {
                if !dom.is_empty() {
                    domain = Some(dom.to_string());
                }
            } else if let Some(size) = token.strip_prefix("/size:") {
                // Only the explicit WIDTHxHEIGHT form maps to a fixed resolution;
                // `/size:N%` is a scaling percentage.
                if let Some((w, h)) = size.split_once('x')
                    && let (Ok(width), Ok(height)) = (w.parse::<u32>(), h.parse::<u32>())
                    && width > 0
                    && height > 0
                {
                    resolution = Some(Resolution { width, height });
                }
            }
        }

        (domain, resolution)
    }

    /// Parses Asbru YAML content and returns an import result
    #[must_use]
    pub fn parse_config(&self, content: &str, source_path: &str) -> ImportResult {
        let mut result = ImportResult::new();

        // First parse as generic YAML to handle special keys like __PAC__EXPORTED__FULL__
        let raw_config: HashMap<String, serde_yaml::Value> = match serde_yaml::from_str(content) {
            Ok(c) => c,
            Err(e) => {
                result.add_error(ImportError::ParseError {
                    source_name: "Asbru-CM".to_string(),
                    reason: format!("Failed to parse YAML: {e}"),
                });
                return result;
            }
        };

        // Filter out special keys and parse entries
        // Asbru-CM stores connections in two possible locations:
        // 1. Top-level (exported files) - entries are at root level
        // 2. Inside "environments" key (installed Asbru config)
        let mut config: HashMap<String, AsbruEntry> = HashMap::new();

        // Check if this is an installed Asbru config with "environments" key
        if let Some(environments) = raw_config.get("environments")
            && let Some(env_map) = environments.as_mapping()
        {
            for (key, value) in env_map {
                if let Some(key_str) = key.as_str() {
                    // Skip special keys
                    if key_str.starts_with("__") {
                        continue;
                    }
                    // Try to deserialize as AsbruEntry
                    if let Ok(entry) = serde_yaml::from_value(value.clone()) {
                        config.insert(key_str.to_string(), entry);
                    }
                }
            }
        }

        // Also check top-level entries (for exported files)
        for (key, value) in &raw_config {
            // Skip special Asbru metadata keys
            if key.starts_with("__")
                || key == "defaults"
                || key == "environments"
                || key.starts_with("config ")
            {
                continue;
            }

            // Try to deserialize as AsbruEntry
            if let Ok(entry) = serde_yaml::from_value(value.clone()) {
                config.insert(key.clone(), entry);
            }
            // Skip entries that don't match the expected structure
        }

        // Build parent-child relationships
        // First pass: create ALL groups and map original UUIDs to new UUIDs
        // This ensures all groups exist in uuid_map before we try to resolve parent references
        let mut uuid_map: HashMap<String, Uuid> = HashMap::new();
        let mut groups_data: HashMap<String, (ConnectionGroup, Option<String>, Option<String>)> =
            HashMap::new();

        for (key, entry) in &config {
            if entry.is_group == Some(1) {
                let group_name = entry
                    .name
                    .as_ref()
                    .or(entry.title.as_ref())
                    .cloned()
                    .unwrap_or_else(|| key.clone());

                let group = ConnectionGroup::new(group_name);
                uuid_map.insert(key.clone(), group.id);
                groups_data.insert(
                    key.clone(),
                    (group, entry.parent.clone(), entry.description.clone()),
                );
            }
        }

        // Second pass: set parent_id and description for groups using the complete uuid_map
        // Now all groups are in uuid_map, so parent lookups will succeed
        for (_key, (mut group, parent_key, description)) in groups_data {
            if let Some(ref parent_key) = parent_key {
                // Skip special Asbru parent keys that don't map to real groups
                if !parent_key.starts_with("__")
                    && let Some(&parent_uuid) = uuid_map.get(parent_key)
                {
                    group.parent_id = Some(parent_uuid);
                }
            }
            // Set the description the user wrote, without Ásbrú's own first line.
            if let Some(desc) = description.as_deref().and_then(user_description) {
                group.description = Some(desc);
            }
            result.add_group(group);
        }

        // Third pass: process connections
        for (key, entry) in &config {
            if entry.is_group != Some(1)
                && let Some(connection) =
                    self.convert_entry(key, entry, &uuid_map, source_path, &mut result)
            {
                result.add_connection(connection);
            }
        }

        result
    }

    /// Converts an Asbru entry to a Connection
    #[expect(
        clippy::too_many_lines,
        reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
    )]
    fn convert_entry(
        &self,
        key: &str,
        entry: &AsbruEntry,
        uuid_map: &HashMap<String, Uuid>,
        source_path: &str,
        result: &mut ImportResult,
    ) -> Option<Connection> {
        // Get connection name
        let name = entry
            .name
            .as_ref()
            .or(entry.title.as_ref())
            .cloned()
            .unwrap_or_else(|| key.to_string());

        // Get hostname using fallback chain: ip → host → name → title
        let Some(host) = self.extract_hostname(entry) else {
            result.add_skipped(SkippedEntry::with_location(
                &name,
                "No hostname specified in ip, host, name, or title fields",
                source_path,
            ));
            return None;
        };

        // Determine protocol and create config
        // Asbru uses 'method' field primarily, 'type' as fallback
        let protocol_type = entry
            .method
            .as_ref()
            .or(entry.protocol_type.as_ref())
            .map_or_else(|| "ssh".to_string(), |s| s.to_lowercase());

        // Log protocol detection for debugging
        #[cfg(debug_assertions)]
        tracing::debug!(
            name = %name,
            method = ?entry.method,
            protocol_type = ?entry.protocol_type,
            resolved = %protocol_type,
            "Asbru import protocol detection"
        );

        // RDP domain parsed out of the Ásbrú xfreerdp options string, applied to
        // the connection after it is constructed (domain lives on Connection).
        let mut rdp_domain: Option<String> = None;

        let (protocol_config, default_port) = match protocol_type.as_str() {
            "ssh" | "sftp" | "scp" => {
                let auth_method = match entry.auth_type.as_deref() {
                    Some("publickey" | "key") => SshAuthMethod::PublicKey,
                    Some("keyboard-interactive") => SshAuthMethod::KeyboardInteractive,
                    Some("agent") => SshAuthMethod::Agent,
                    _ => SshAuthMethod::Password,
                };

                let key_path = entry
                    .public_key
                    .as_ref()
                    .filter(|p| !p.is_empty())
                    .map(|p| PathBuf::from(shellexpand::tilde(p).into_owned()));

                // Parse SSH options from the options field
                // Asbru stores options like "-X -C -A -o \"Option=value\""
                let mut x11_forwarding = false;
                let mut compression = false;
                let mut agent_forwarding = false;
                let mut custom_options = HashMap::new();

                if let Some(opts) = &entry.options {
                    // An option value keeps its spaces: -o "ProxyCommand=ssh -W %h:%p gw"
                    let parts = split_words(opts);
                    let mut i = 0;
                    while i < parts.len() {
                        let part = parts[i].as_str();
                        match part {
                            "-X" | "-Y" => x11_forwarding = true,
                            // Ásbrú writes -x, which turns it off, when it is not set.
                            "-x" => x11_forwarding = false,
                            "-C" => compression = true,
                            "-A" => agent_forwarding = true,
                            "-o"
                                // Next part is the option value
                                if i + 1 < parts.len() => {
                                    i += 1;
                                    if let Some((k, v)) = parts[i].split_once('=') {
                                        custom_options.insert(k.to_string(), v.to_string());
                                    }
                                }
                            _ if part.contains('=') => {
                                // Standalone option like "Option=value"
                                if let Some((k, v)) = part.split_once('=') {
                                    custom_options.insert(k.to_string(), v.to_string());
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                }

                (
                    ProtocolConfig::Ssh(SshConfig {
                        auth_method,
                        key_path,
                        key_source: SshKeySource::Default,
                        agent_key_fingerprint: None,
                        identities_only: false,
                        jump_host_id: None,
                        proxy_jump: None,
                        proxy_command: None,
                        pkcs11_provider: None,
                        use_control_master: false,
                        agent_forwarding,
                        x11_forwarding,
                        compression,
                        custom_options,
                        startup_command: None,
                        port_forwards: Vec::new(),
                        waypipe: false,
                        ssh_agent_socket: None,
                        keep_alive_interval: None,
                        keep_alive_count_max: None,
                        verbose: false,
                        mptcp: false,
                        remote_path: None,
                        // Ásbrú has no equivalent erase-key setting to carry over.
                        ..Default::default()
                    }),
                    22u16,
                )
            }
            // Match RDP protocols - Asbru stores as "rdp (rdesktop)", "rdp (xfreerdp)", etc.
            s if s == "rdp"
                || s.starts_with("rdp ")
                || s.starts_with("rdp(")
                || s == "rdesktop"
                || s == "xfreerdp"
                || s == "freerdp"
                || s == "rdesktop3" =>
            {
                // Ásbrú-CM keeps RDP settings as an xfreerdp command-line string
                // in the `options` field (see upstream PACMethod_xfreerdp.pm): the
                // domain as `/d:DOMAIN` and a fixed geometry as `/size:WIDTHxHEIGHT`.
                // The import used to discard all of it (RdpConfig::default()), so a
                // domain and a chosen resolution were silently lost. Carry both
                // across; the domain is applied to the connection below.
                let mut rdp_config = RdpConfig::default();
                if let Some(opts) = &entry.options {
                    let (domain, resolution) = Self::parse_asbru_rdp_options(opts);
                    rdp_domain = domain;
                    if let Some(res) = resolution {
                        rdp_config.resolution = Some(res);
                        // A fixed geometry is only honoured in Custom mode.
                        rdp_config.external_display_mode = RdpDisplayMode::Custom;
                    }
                }
                (ProtocolConfig::Rdp(rdp_config), 3389u16)
            }
            // Match VNC protocols - Asbru stores as "vnc (vncviewer)", "vnc (tigervnc)", etc.
            s if s == "vnc"
                || s.starts_with("vnc ")
                || s.starts_with("vnc(")
                || s == "vncviewer"
                || s == "tigervnc"
                || s == "realvnc" =>
            {
                (ProtocolConfig::Vnc(VncConfig::default()), 5900u16)
            }
            "telnet" => (ProtocolConfig::Telnet(TelnetConfig::default()), 23u16),
            _ => {
                result.add_skipped(SkippedEntry::with_location(
                    &name,
                    format!("Unsupported protocol: {protocol_type}"),
                    source_path,
                ));
                return None;
            }
        };

        let port = entry.port.unwrap_or(default_port);

        let mut connection = Connection::new(name, host, port, protocol_config);

        if let Some(user) = &entry.user {
            // Convert Asbru global variable syntax <GV:VAR> to RustConn syntax ${VAR}
            connection.username = Some(Self::convert_asbru_variables(user));
        }

        // Carry the RDP domain parsed from the Ásbrú xfreerdp options (`/d:`);
        // domain lives on the connection, not on RdpConfig.
        if let Some(domain) = rdp_domain.filter(|d| !d.is_empty()) {
            connection.domain = Some(Self::convert_asbru_variables(&domain));
        }

        // The password, decrypted, goes to the secret backend through the
        // import result; the connection reads it from there.
        if self.import_passwords
            && let Some(stored) = entry
                .pass
                .as_ref()
                .or(entry.password.as_ref())
                .filter(|p| !p.expose_secret().is_empty())
        {
            match cipher::decrypt(stored.expose_secret()) {
                // Ásbrú encrypts an empty password too: nothing to store.
                Some(password) if password.expose_secret().is_empty() => {}
                // Ásbrú's "ask for the password when connecting".
                Some(password) if password.expose_secret() == cipher::ASK_PASS => {
                    connection.password_source = PasswordSource::Prompt;
                }
                // A marker for a password kept elsewhere, such as
                // `<<KEYCHAIN>>`: never store it as the password.
                Some(password) if cipher::is_placeholder(password.expose_secret()) => {
                    connection.password_source = PasswordSource::Prompt;
                    result.add_warning(ImportWarning::PasswordNotInConfig {
                        connection_name: connection.name.clone(),
                    });
                }
                Some(password) => {
                    connection.password_source = PasswordSource::Vault;
                    result.add_credentials(
                        connection.id,
                        Credentials {
                            username: connection.username.clone(),
                            password: Some(password),
                            domain: connection.domain.clone(),
                        },
                    );
                }
                None => {
                    // Looks encrypted, but not with Ásbrú's key: never store
                    // the ciphertext as if it were the password.
                    connection.password_source = PasswordSource::Prompt;
                    result.add_warning(ImportWarning::PasswordNotDecrypted {
                        connection_name: connection.name.clone(),
                    });
                }
            }
        }

        // Set parent group if exists
        if let Some(parent_uuid) = &entry.parent
            && let Some(&group_id) = uuid_map.get(parent_uuid)
        {
            connection.group_id = Some(group_id);
        }

        // Set the description the user wrote, without the line Ásbrú fills in on
        // its own, which would mark every imported connection as having notes.
        if let Some(desc) = entry.description.as_deref().and_then(user_description) {
            connection.description = Some(desc);
        }

        Some(connection)
    }

    /// Extracts the password from an Asbru entry if password import is enabled.
    ///
    /// Returns `None` if password import is disabled or no password is present.
    /// The value is returned as a [`SecretString`] so the plaintext never
    /// leaves this crate as a plain `String`; store it in a secure backend and
    /// drop it as soon as possible.
    #[must_use]
    #[doc(hidden)]
    pub fn extract_password(&self, entry_key: &str, content: &str) -> Option<SecretString> {
        if !self.import_passwords {
            return None;
        }

        // Parse the YAML to find the specific entry
        let raw_config: HashMap<String, serde_yaml::Value> = serde_yaml::from_str(content).ok()?;

        // Check environments first
        if let Some(environments) = raw_config.get("environments")
            && let Some(env_map) = environments.as_mapping()
            && let Some(entry_value) = env_map.get(serde_yaml::Value::String(entry_key.to_string()))
            && let Ok(entry) = serde_yaml::from_value::<AsbruEntry>(entry_value.clone())
        {
            return entry
                .pass
                .or(entry.password)
                .filter(|p| !p.expose_secret().is_empty())
                .and_then(|p| cipher::decrypt(p.expose_secret()))
                .filter(|p| {
                    !p.expose_secret().is_empty() && !cipher::is_placeholder(p.expose_secret())
                });
        }

        // Check top-level
        if let Some(entry_value) = raw_config.get(entry_key)
            && let Ok(entry) = serde_yaml::from_value::<AsbruEntry>(entry_value.clone())
        {
            return entry
                .pass
                .or(entry.password)
                .filter(|p| !p.expose_secret().is_empty())
                .and_then(|p| cipher::decrypt(p.expose_secret()))
                .filter(|p| {
                    !p.expose_secret().is_empty() && !cipher::is_placeholder(p.expose_secret())
                });
        }

        None
    }

    /// Finds the Asbru config file in a directory
    #[expect(
        clippy::unused_self,
        reason = "method is part of a uniform helper API where most operations need &self; keeping &self preserves the consistent signature"
    )]
    fn find_config_file(&self, dir: &Path) -> Option<PathBuf> {
        // Asbru stores connections in various files
        let possible_files = [
            "pac.yml",
            "pac.yaml",
            "asbru.yml",
            "asbru.yaml",
            "connections.yml",
        ];

        for filename in &possible_files {
            let path = dir.join(filename);
            if path.exists() {
                return Some(path);
            }
        }

        None
    }
}

impl Default for AsbruImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl ImportSource for AsbruImporter {
    fn source_id(&self) -> &'static str {
        "asbru"
    }

    fn display_name(&self) -> &'static str {
        "Asbru-CM"
    }

    fn is_available(&self) -> bool {
        self.default_paths().iter().any(|p| p.exists())
    }

    fn default_paths(&self) -> Vec<PathBuf> {
        if !self.custom_paths.is_empty() {
            return self.custom_paths.clone();
        }

        let mut paths = Vec::new();

        // Ásbrú writes to `~/.config` whatever the platform, while
        // `dirs::config_dir()` is `~/Library/Application Support` on macOS: a
        // config copied over from Linux (or a Ásbrú run there) is found only
        // under the first.
        let mut config_dirs: Vec<PathBuf> = dirs::config_dir().into_iter().collect();
        if let Some(dot_config) = dirs::home_dir().map(|home| home.join(".config"))
            && !config_dirs.contains(&dot_config)
        {
            config_dirs.push(dot_config);
        }
        for config_dir in config_dirs {
            // ~/.config/asbru/, then ~/.config/pac/ (legacy)
            for name in ["asbru", "pac"] {
                if let Some(config_file) = self.find_config_file(&config_dir.join(name)) {
                    paths.push(config_file);
                }
            }
        }

        paths
    }

    fn import(&self) -> Result<ImportResult, ImportError> {
        let paths = self.default_paths();

        if paths.is_empty() {
            return Err(ImportError::FileNotFound(PathBuf::from("~/.config/asbru/")));
        }

        let mut combined_result = ImportResult::new();

        for path in paths {
            match self.import_from_path(&path) {
                Ok(result) => combined_result.merge(result),
                Err(e) => combined_result.add_error(e),
            }
        }

        Ok(combined_result)
    }

    fn import_from_path(&self, path: &Path) -> Result<ImportResult, ImportError> {
        let content = read_import_file(path, "Asbru-CM")?;

        Ok(self.parse_config(&content, &path.display().to_string()))
    }
}

/// Ásbrú-CM's password encryption, from `lib/PACUtils.pm`:
///
/// ```perl
/// my $SALT = '12345678';
/// my $CIPHER = Crypt::CBC->new(-key => 'PAC Manager (David Torrejon Vaquerizas, david.tv@gmail.com)',
///     -cipher => 'Blowfish', -salt => pack('Q', $SALT), -pbkdf => 'opensslv1', -nodeprecate => 1);
/// $$cfg{'environments'}{$uuid}{'pass'} = $CIPHER->encrypt_hex($pass);
/// ```
///
/// So a stored password is hex of `"Salted__"`, the 8-byte salt, and the
/// Blowfish-CBC ciphertext (PKCS#7 padding). The key and IV come from
/// OpenSSL's `EVP_BytesToKey` with MD5 and one round over the fixed passphrase
/// and the salt: 56 key bytes (Blowfish's longest key, which `Crypt::Blowfish`
/// reports as its key size) and an 8-byte IV.
mod cipher {
    use blowfish::Blowfish;
    use blowfish::cipher::block_padding::Pkcs7;
    use blowfish::cipher::{BlockModeDecrypt, InnerIvInit, KeyInit};
    use md5::{Digest, Md5};
    use secrecy::SecretString;
    use zeroize::Zeroizing;

    /// Ásbrú's fixed passphrase; public in its source, so not a secret.
    const PASSPHRASE: &[u8] = b"PAC Manager (David Torrejon Vaquerizas, david.tv@gmail.com)";
    const MAGIC: &[u8] = b"Salted__";
    const KEY_LEN: usize = 56;
    const BLOCK: usize = 8;

    /// Ásbrú's value for "ask for the password when connecting".
    pub(super) const ASK_PASS: &str = "<<ASK_PASS>>";

    /// Whether `value` is one of Ásbrú's `<<NAME>>` markers (`<<ASK_PASS>>`,
    /// or `<<KEYCHAIN>>` where the password is kept in the macOS Keychain)
    /// rather than a password.
    pub(super) fn is_placeholder(value: &str) -> bool {
        value
            .strip_prefix("<<")
            .and_then(|rest| rest.strip_suffix(">>"))
            .is_some_and(|name| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
            })
    }

    /// The password `stored` in an Ásbrú config.
    ///
    /// A value that is not in Ásbrú's encrypted form (older PAC Manager files,
    /// hand-written configs) is a plain password and returned as it is. `None`
    /// when it has that form but does not decrypt: that text is not the
    /// password, and must not be stored as one.
    pub(super) fn decrypt(stored: &str) -> Option<SecretString> {
        let Some(sealed) = sealed(stored.trim()) else {
            return Some(SecretString::from(stored.to_owned()));
        };
        let (salt, body) = sealed[MAGIC.len()..].split_at(BLOCK);
        let material = bytes_to_key(salt);
        let (key, iv) = material.split_at(KEY_LEN);
        let blowfish = Blowfish::new_from_slice(key).ok()?;
        let mut buffer = Zeroizing::new(body.to_vec());
        let plain = cbc::Decryptor::<Blowfish>::inner_iv_slice_init(blowfish, iv)
            .ok()?
            .decrypt_padded::<Pkcs7>(&mut buffer)
            .ok()?;
        let text = std::str::from_utf8(plain).ok()?;
        Some(SecretString::from(text.to_owned()))
    }

    /// The decoded bytes when `stored` has Ásbrú's encrypted form: even-length
    /// hex of the magic, a salt and at least one whole block.
    fn sealed(stored: &str) -> Option<Zeroizing<Vec<u8>>> {
        let bytes = Zeroizing::new(hex::decode(stored).ok()?);
        let body = bytes.len().checked_sub(MAGIC.len() + BLOCK)?;
        (bytes.starts_with(MAGIC) && body > 0 && body % BLOCK == 0).then_some(bytes)
    }

    /// OpenSSL `EVP_BytesToKey(MD5, count = 1)`: `D_i = MD5(D_{i-1} || pass || salt)`
    /// until there are key and IV bytes enough.
    fn bytes_to_key(salt: &[u8]) -> Zeroizing<Vec<u8>> {
        let mut material = Zeroizing::new(Vec::with_capacity(KEY_LEN + BLOCK + 16));
        let mut previous: Vec<u8> = Vec::new();
        while material.len() < KEY_LEN + BLOCK {
            let mut hasher = Md5::new();
            hasher.update(&previous);
            hasher.update(PASSPHRASE);
            hasher.update(salt);
            previous = hasher.finalize().to_vec();
            material.extend_from_slice(&previous);
        }
        material.truncate(KEY_LEN + BLOCK);
        material
    }

    #[cfg(test)]
    pub(super) mod tests {
        use super::{BLOCK, KEY_LEN, MAGIC, bytes_to_key, decrypt};
        use blowfish::Blowfish;
        use blowfish::cipher::block_padding::Pkcs7;
        use blowfish::cipher::{BlockModeEncrypt, InnerIvInit, KeyInit};
        use secrecy::ExposeSecret;

        /// `plain` as Ásbrú stores it, the inverse of [`decrypt`].
        pub(in super::super) fn seal(plain: &str) -> String {
            let salt = 12_345_678_u64.to_le_bytes();
            let material = bytes_to_key(&salt);
            let (key, iv) = material.split_at(KEY_LEN);
            let blowfish = Blowfish::new_from_slice(key).expect("key");
            let mut buffer = vec![0_u8; plain.len() + BLOCK];
            buffer[..plain.len()].copy_from_slice(plain.as_bytes());
            let sealed = cbc::Encryptor::<Blowfish>::inner_iv_slice_init(blowfish, iv)
                .expect("iv")
                .encrypt_padded::<Pkcs7>(&mut buffer, plain.len())
                .map(<[u8]>::to_vec);
            let mut out = MAGIC.to_vec();
            out.extend_from_slice(&salt);
            out.extend(sealed.expect("room for the padding"));
            hex::encode(out)
        }

        #[test]
        fn seal_matches_asbru() {
            for (plain, stored) in PERL {
                assert_eq!(seal(plain), *stored);
            }
        }

        /// Made by Ásbrú's own code: Perl `Crypt::CBC` 3.04 with the
        /// arguments above, `encrypt_hex(encode('UTF-8', $pass))`.
        const PERL: &[(&str, &str)] = &[
            ("secret", "53616c7465645f5f4e61bc00000000003a94b6ce27c57a2a"),
            (
                "p@ss w0rd!",
                "53616c7465645f5f4e61bc00000000009cce45f4357f6c4355f0aac1894550d0",
            ),
            (
                "pässwörd €",
                "53616c7465645f5f4e61bc0000000000c8d76adb2e856c64aedff399e53ccc92",
            ),
            (
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "53616c7465645f5f4e61bc0000000000bb3c711e20b056e31ce453c65cd631cfe3c2e8cce68f6aeeaef383a25682feacc9a6fe220e35c9b5c05d2c07ab6b08db",
            ),
            ("x", "53616c7465645f5f4e61bc00000000008c0bf737c70cd3e9"),
        ];

        #[test]
        fn decrypts_what_asbru_encrypted() {
            for (plain, stored) in PERL {
                let got = decrypt(stored).expect("decrypts");
                assert_eq!(got.expose_secret(), *plain);
                let upper = decrypt(&stored.to_uppercase()).expect("hex in capitals");
                assert_eq!(upper.expose_secret(), *plain);
            }
        }

        #[test]
        fn a_plain_password_is_kept_as_it_is() {
            for plain in ["hunter2", "deadbeef", "53616c7465645f5f", "Salted__x"] {
                assert_eq!(decrypt(plain).expect("plain").expose_secret(), plain);
            }
        }

        #[test]
        fn an_encrypted_value_that_does_not_decrypt_is_no_password() {
            // Right shape, wrong ciphertext: last block flipped.
            let mut tampered = PERL[0].1.to_owned();
            tampered.replace_range(tampered.len() - 2.., "00");
            assert!(decrypt(&tampered).is_none());
        }
    }
}

/// The part of an Ásbrú description the user wrote, or `None` when there is
/// none.
///
/// Ásbrú starts every new connection's description with `Connection with
/// '<name>'`, every new group's with `Connection group '<name>'`, and gives its
/// built-in local shell `A shell on the local machine`. Imported as-is that line
/// becomes a note, and the sidebar marks every imported connection with the
/// notes badge. Users often write their own notes below it, so only that first
/// line is dropped and the rest is kept. The quoted name is the one at creation
/// time, so a renamed entry still carries the old one: the line is matched by
/// its shape, not by the current name.
fn user_description(description: &str) -> Option<String> {
    let text = description.trim();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let first = first.trim();
    let generated = first == "A shell on the local machine"
        || ["Connection with '", "Connection group '"]
            .iter()
            .any(|prefix| {
                first.len() > prefix.len() && first.starts_with(prefix) && first.ends_with('\'')
            });
    let kept = if generated { rest.trim() } else { text };
    (!kept.is_empty()).then(|| kept.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_connection() {
        let importer = AsbruImporter::new();
        // Real Asbru format with UUID keys
        let yaml = r#"
00c67275-e7bb-4e65-98a3-14e29b0e4258:
  _is_group: 0
  name: "My Server"
  ip: "192.168.1.100"
  port: 22
  user: "admin"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        assert_eq!(conn.name, "My Server");
        assert_eq!(conn.host, "192.168.1.100");
        assert_eq!(conn.port, 22);
        assert_eq!(conn.username, Some("admin".to_string()));
    }

    #[test]
    fn test_parse_with_groups() {
        let importer = AsbruImporter::new();
        // Real Asbru format with groups
        let yaml = r#"
group-uuid-1234:
  _is_group: 1
  name: "Production"
  children: {}

conn-uuid-5678:
  _is_group: 0
  name: "Web Server 1"
  ip: "10.0.0.1"
  method: "SSH"
  parent: "group-uuid-1234"

conn-uuid-9012:
  _is_group: 0
  name: "Web Server 2"
  ip: "10.0.0.2"
  method: "SSH"
  parent: "group-uuid-1234"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.connections.len(), 2);

        // Connections should have group_id set
        for conn in &result.connections {
            assert!(conn.group_id.is_some());
        }
    }

    #[test]
    fn test_parse_nested_groups() {
        let importer = AsbruImporter::new();
        // Test nested group hierarchy like:
        // Root Group
        // └── Child Group
        //     └── Grandchild Group
        //         └── Connection
        // Note: HashMap iteration order is not guaranteed, so this tests
        // that parent_id is correctly set regardless of processing order
        let yaml = r#"
grandchild-group:
  _is_group: 1
  name: "Grandchild"
  parent: "child-group"
  children: {}

child-group:
  _is_group: 1
  name: "Child"
  parent: "root-group"
  children:
    grandchild-group: 1

root-group:
  _is_group: 1
  name: "Root"
  parent: "__PAC__EXPORTED__"
  children:
    child-group: 1

connection-uuid:
  _is_group: 0
  name: "Server"
  ip: "10.0.0.1"
  method: "SSH"
  parent: "grandchild-group"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.groups.len(), 3, "Should have 3 groups");
        assert_eq!(result.connections.len(), 1, "Should have 1 connection");

        // Find groups by name
        let root = result.groups.iter().find(|g| g.name == "Root").unwrap();
        let child = result.groups.iter().find(|g| g.name == "Child").unwrap();
        let grandchild = result
            .groups
            .iter()
            .find(|g| g.name == "Grandchild")
            .unwrap();

        // Root should have no parent (special __PAC__ keys are skipped)
        assert!(root.parent_id.is_none(), "Root should have no parent");

        // Child should have Root as parent
        assert_eq!(
            child.parent_id,
            Some(root.id),
            "Child should have Root as parent"
        );

        // Grandchild should have Child as parent
        assert_eq!(
            grandchild.parent_id,
            Some(child.id),
            "Grandchild should have Child as parent"
        );

        // Connection should be in Grandchild group
        let conn = &result.connections[0];
        assert_eq!(
            conn.group_id,
            Some(grandchild.id),
            "Connection should be in Grandchild group"
        );
    }

    #[test]
    fn test_parse_group_description() {
        let importer = AsbruImporter::new();
        // Test that group description is imported from Asbru
        let yaml = r#"
group-with-desc:
  _is_group: 1
  name: "Project Group"
  description: |-
    Connection group 'Project'
    
    notify-project@example.com
    
    TimeReport: 24/7 cover
    
    AWS
    US West (Oregon) - us-west-2
  children: {}

group-no-desc:
  _is_group: 1
  name: "Empty Description Group"
  description: ""
  children: {}

group-missing-desc:
  _is_group: 1
  name: "No Description Field"
  children: {}
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.groups.len(), 3, "Should have 3 groups");

        // Find groups by name
        let with_desc = result
            .groups
            .iter()
            .find(|g| g.name == "Project Group")
            .unwrap();
        let empty_desc = result
            .groups
            .iter()
            .find(|g| g.name == "Empty Description Group")
            .unwrap();
        let no_desc = result
            .groups
            .iter()
            .find(|g| g.name == "No Description Field")
            .unwrap();

        // Group with description should have it set
        assert!(
            with_desc.description.is_some(),
            "Group should have description"
        );
        assert!(
            with_desc
                .description
                .as_ref()
                .unwrap()
                .contains("notify-project@example.com"),
            "Description should contain email"
        );

        // Empty description should be None
        assert!(
            empty_desc.description.is_none(),
            "Empty description should be None"
        );

        // Missing description field should be None
        assert!(
            no_desc.description.is_none(),
            "Missing description should be None"
        );
    }

    #[test]
    fn test_parse_rdp_connection() {
        let importer = AsbruImporter::new();
        let yaml = r#"
windows-uuid:
  _is_group: 0
  name: "Windows Server"
  ip: "192.168.1.50"
  port: 3389
  user: "Administrator"
  method: "RDP"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        assert!(matches!(conn.protocol_config, ProtocolConfig::Rdp(_)));
    }

    #[test]
    fn test_parse_rdp_rdesktop_format() {
        let importer = AsbruImporter::new();
        // Asbru-CM stores RDP with client info like "rdp (rdesktop)"
        let yaml = r#"
rdp-rdesktop-uuid:
  _is_group: 0
  name: "Windows via rdesktop"
  ip: "192.168.1.50"
  port: 3389
  user: "Administrator"
  method: "rdp (rdesktop)"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);

        let conn = &result.connections[0];
        assert!(matches!(conn.protocol_config, ProtocolConfig::Rdp(_)));
    }

    #[test]
    fn test_parse_rdp_xfreerdp_format() {
        let importer = AsbruImporter::new();
        // Asbru-CM stores RDP with client info like "rdp (xfreerdp)"
        let yaml = r#"
rdp-xfreerdp-uuid:
  _is_group: 0
  name: "Windows via xfreerdp"
  ip: "192.168.1.50"
  port: 3389
  user: "Administrator"
  method: "rdp (xfreerdp)"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);

        let conn = &result.connections[0];
        assert!(matches!(conn.protocol_config, ProtocolConfig::Rdp(_)));
    }

    #[test]
    fn test_parse_rdp_imports_domain_and_resolution_from_options() {
        let importer = AsbruImporter::new();
        // Ásbrú stores RDP settings as an xfreerdp command line in `options`:
        // `/d:DOMAIN` for the domain, `/size:WIDTHxHEIGHT` for a fixed geometry.
        let yaml = r#"
rdp-domain-uuid:
  _is_group: 0
  name: "Windows Dev Box"
  ip: "192.168.1.100"
  port: 3389
  user: "Administrator"
  method: "rdp (xfreerdp)"
  options: "/bpp:24 /d:CORP /size:1920x1080 +clipboard"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);

        let conn = &result.connections[0];
        // Domain is carried onto the connection (not RdpConfig).
        assert_eq!(conn.domain.as_deref(), Some("CORP"));

        let ProtocolConfig::Rdp(rdp) = &conn.protocol_config else {
            panic!("expected RDP protocol config");
        };
        assert_eq!(
            rdp.resolution,
            Some(Resolution {
                width: 1920,
                height: 1080,
            })
        );
        // A fixed geometry is only honoured in Custom display mode.
        assert_eq!(rdp.external_display_mode, RdpDisplayMode::Custom);
    }

    #[test]
    fn test_parse_rdp_without_options_keeps_defaults() {
        let importer = AsbruImporter::new();
        // No options string: domain stays unset and the resolution is not forced,
        // so the display mode keeps its default (not Custom).
        let yaml = r#"
rdp-plain-uuid:
  _is_group: 0
  name: "Plain RDP"
  ip: "192.168.1.101"
  port: 3389
  user: "Administrator"
  method: "rdp (xfreerdp)"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        assert_eq!(conn.domain, None);

        let ProtocolConfig::Rdp(rdp) = &conn.protocol_config else {
            panic!("expected RDP protocol config");
        };
        assert_eq!(rdp.resolution, None);
        assert_ne!(rdp.external_display_mode, RdpDisplayMode::Custom);
    }

    #[test]
    fn test_parse_vnc_vncviewer_format() {
        let importer = AsbruImporter::new();
        // Asbru-CM stores VNC with client info like "vnc (vncviewer)"
        let yaml = r#"
vnc-viewer-uuid:
  _is_group: 0
  name: "Linux via VNC"
  ip: "192.168.1.60"
  port: 5900
  method: "vnc (vncviewer)"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);

        let conn = &result.connections[0];
        assert!(matches!(conn.protocol_config, ProtocolConfig::Vnc(_)));
    }

    #[test]
    fn test_skip_invalid_entries() {
        let importer = AsbruImporter::new();
        let yaml = r#"
valid-uuid:
  _is_group: 0
  name: "Valid Server"
  ip: "192.168.1.1"
  method: "SSH"
invalid-uuid:
  _is_group: 0
  name: "No Host"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 1);
    }

    #[test]
    fn test_hostname_extraction_fallback_from_name() {
        let importer = AsbruImporter::new();
        // Entry with "tmp" in ip field but valid hostname in name
        let yaml = r#"
fallback-uuid:
  _is_group: 0
  name: "server.example.com"
  ip: "tmp"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);
        assert_eq!(result.connections[0].host, "server.example.com");
    }

    #[test]
    fn test_hostname_extraction_fallback_from_title() {
        let importer = AsbruImporter::new();
        // Entry with empty ip/host but valid hostname in title
        let yaml = r#"
fallback-uuid:
  _is_group: 0
  name: "My Server"
  title: "192.168.1.50"
  ip: ""
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);
        assert_eq!(result.connections[0].host, "192.168.1.50");
    }

    #[test]
    fn test_hostname_extraction_with_dynamic_variable() {
        let importer = AsbruImporter::new();
        // Entry with dynamic variable in name
        let yaml = r#"
dynamic-uuid:
  _is_group: 0
  name: "${SERVER_HOST}"
  ip: ""
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);
        assert_eq!(result.connections[0].host, "${SERVER_HOST}");
    }

    #[test]
    fn test_hostname_extraction_skips_tmp_and_empty() {
        let importer = AsbruImporter::new();
        // Entry with only "tmp" and empty values - should be skipped
        let yaml = r#"
skip-uuid:
  _is_group: 0
  name: "tmp"
  title: ""
  ip: "tmp"
  host: ""
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 0);
        assert_eq!(result.skipped.len(), 1);
    }

    #[test]
    fn test_parse_with_options() {
        let importer = AsbruImporter::new();
        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server with options"
  ip: "192.168.1.1"
  method: "SSH"
  options: ' -x -C -o "PubkeyAuthentication=no"'
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        if let ProtocolConfig::Ssh(ssh) = &conn.protocol_config {
            assert!(ssh.custom_options.contains_key("PubkeyAuthentication"));
            assert!(!ssh.x11_forwarding, "-x turns X11 forwarding off");
        }
    }

    #[test]
    fn test_dynamic_variables_preserved_in_all_fields() {
        let importer = AsbruImporter::new();
        // Entry with dynamic variables in multiple fields
        let yaml = r#"
dynamic-uuid:
  _is_group: 0
  name: "Dynamic Server"
  ip: "${DB_HOST}"
  user: "${DB_USER}"
  port: 5432
  method: "SSH"
  description: "Connect to ${ENV} database"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.skipped.len(), 0);

        let conn = &result.connections[0];
        // Dynamic variables should be preserved as-is
        assert_eq!(conn.host, "${DB_HOST}");
        assert_eq!(conn.username, Some("${DB_USER}".to_string()));
        // Description with variable should be in description field (not tags)
        assert!(
            conn.description
                .as_ref()
                .is_some_and(|d| d.contains("${ENV}"))
        );
    }

    #[test]
    fn test_dynamic_variable_in_host_field() {
        let importer = AsbruImporter::new();
        // Entry with dynamic variable in host field (not ip)
        let yaml = r#"
host-var-uuid:
  _is_group: 0
  name: "Host Variable Server"
  host: "${REMOTE_HOST}"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.connections[0].host, "${REMOTE_HOST}");
    }

    #[test]
    fn test_dollar_sign_variable_syntax() {
        let importer = AsbruImporter::new();
        // Entry with $VAR syntax (without braces)
        let yaml = r#"
dollar-uuid:
  _is_group: 0
  name: "$HOSTNAME"
  ip: ""
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.connections[0].host, "$HOSTNAME");
    }

    #[test]
    fn test_parse_installed_asbru_format() {
        let importer = AsbruImporter::new();
        // Real installed Asbru-CM format with environments key
        let yaml = r#"
---
__PAC__EXPORTED__FULL__: 1
config version: 2
defaults:
  auto save: 1
environments:
  group-uuid-1234:
    _is_group: 1
    name: "Production"
    children: {}
  conn-uuid-5678:
    _is_group: 0
    name: "Web Server"
    ip: "10.0.0.1"
    port: 22
    user: "ubuntu"
    method: "SSH"
    parent: "group-uuid-1234"
  conn-uuid-9012:
    _is_group: 0
    name: "Database"
    ip: "10.0.0.2"
    port: 22
    user: "admin"
    method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.groups.len(), 1, "Should have 1 group");
        assert_eq!(result.connections.len(), 2, "Should have 2 connections");

        // Check group name
        assert_eq!(result.groups[0].name, "Production");

        // Check that one connection has parent group
        let with_parent = result
            .connections
            .iter()
            .filter(|c| c.group_id.is_some())
            .count();
        assert_eq!(with_parent, 1, "One connection should have parent group");
    }

    #[test]
    fn test_parse_mixed_format() {
        let importer = AsbruImporter::new();
        // Test that both top-level and environments entries are parsed
        let yaml = r#"
---
environments:
  env-conn-uuid:
    _is_group: 0
    name: "Env Server"
    ip: "10.0.0.1"
    method: "SSH"
top-level-uuid:
  _is_group: 0
  name: "Top Level Server"
  ip: "10.0.0.2"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 2, "Should parse both formats");
    }

    #[test]
    fn test_password_import_disabled_by_default() {
        let importer = AsbruImporter::new();
        assert!(!importer.imports_passwords());

        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server with password"
  ip: "192.168.1.1"
  user: "admin"
  pass: "secret123"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        // Password should NOT be marked as stored when import is disabled
        assert_eq!(result.connections[0].password_source, PasswordSource::None);
    }

    #[test]
    fn test_password_import_enabled() {
        let importer = AsbruImporter::new().with_password_import(true);
        assert!(importer.imports_passwords());

        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server with password"
  ip: "192.168.1.1"
  user: "admin"
  pass: "secret123"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        // A plain password (older PAC Manager files) is imported as it is.
        let conn = &result.connections[0];
        assert_eq!(conn.password_source, PasswordSource::Vault);
        let creds = result.credentials.get(&conn.id).expect("credentials");
        assert_eq!(
            creds.password.as_ref().map(ExposeSecret::expose_secret),
            Some("secret123")
        );
        assert_eq!(creds.username.as_deref(), Some("admin"));
    }

    #[test]
    fn an_installed_config_gives_the_decrypted_password() {
        let importer = AsbruImporter::new().with_password_import(true);
        // `pass` as Ásbrú writes it: "secret", encrypted by its Perl code.
        let yaml = r#"
environments:
  0f1d2c3b-aaaa-bbbb-cccc-000000000001:
    _is_group: 0
    name: "Encrypted"
    ip: "10.0.0.5"
    user: "root"
    pass: "53616c7465645f5f4e61bc00000000003a94b6ce27c57a2a"
    method: "SSH"
"#;
        let result = importer.parse_config(yaml, "test");
        let conn = &result.connections[0];
        assert_eq!(conn.password_source, PasswordSource::Vault);
        let creds = result.credentials.get(&conn.id).expect("credentials");
        assert_eq!(
            creds.password.as_ref().map(ExposeSecret::expose_secret),
            Some("secret")
        );
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn a_password_that_does_not_decrypt_is_left_out_with_a_warning() {
        let importer = AsbruImporter::new().with_password_import(true);
        let yaml = r#"
s:
  _is_group: 0
  name: "Broken"
  ip: "10.0.0.6"
  pass: "53616c7465645f5f4e61bc00000000003a94b6ce27c57a00"
  method: "SSH"
"#;
        let result = importer.parse_config(yaml, "test");
        let conn = &result.connections[0];
        assert_eq!(conn.password_source, PasswordSource::Prompt);
        assert!(result.credentials.is_empty());
        assert_eq!(
            result.warnings,
            vec![ImportWarning::PasswordNotDecrypted {
                connection_name: "Broken".to_owned()
            }]
        );
    }

    #[test]
    fn an_encrypted_empty_password_is_no_password() {
        let importer = AsbruImporter::new().with_password_import(true);
        // "" as Ásbrú stores it: one block of padding.
        let yaml = format!(
            "s:\n  _is_group: 0\n  name: \"Key only\"\n  ip: \"10.0.0.8\"\n  description: \"kept\"\n  pass: \"{}\"\n  method: \"SSH\"\n",
            super::cipher::tests::seal("")
        );
        let result = importer.parse_config(&yaml, "test");
        let conn = &result.connections[0];
        assert!(result.credentials.is_empty());
        assert_eq!(conn.password_source, PasswordSource::None);
        assert_eq!(conn.description.as_deref(), Some("kept"));
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn a_placeholder_is_no_password() {
        let importer = AsbruImporter::new().with_password_import(true);
        let entry = |name: &str, plain: &str| {
            format!(
                "{name}:\n  _is_group: 0\n  name: \"{name}\"\n  ip: \"10.0.0.9\"\n  pass: \"{}\"\n  method: \"SSH\"\n",
                super::cipher::tests::seal(plain)
            )
        };
        let yaml = entry("ask", "<<ASK_PASS>>") + &entry("kc", "<<KEYCHAIN>>");
        let result = importer.parse_config(&yaml, "test");
        assert!(result.credentials.is_empty());
        for conn in &result.connections {
            assert_eq!(
                conn.password_source,
                PasswordSource::Prompt,
                "{}",
                conn.name
            );
        }
        // Asking is a choice; a password kept elsewhere is worth a word.
        assert_eq!(
            result.warnings,
            vec![ImportWarning::PasswordNotInConfig {
                connection_name: "kc".to_string()
            }]
        );
        assert!(importer.extract_password("kc", &yaml).is_none());
    }

    #[test]
    fn only_markers_are_placeholders() {
        use super::cipher::is_placeholder;
        assert!(is_placeholder("<<KEYCHAIN>>"));
        assert!(is_placeholder("<<ASK_PASS>>"));
        for value in [
            "<<>>",
            "<<Keychain>>",
            "<<A1>>",
            "<<KEY CHAIN>>",
            "<KEYCHAIN>",
            "x<<A>>",
        ] {
            assert!(!is_placeholder(value), "{value} is not a marker");
        }
    }

    #[test]
    fn passwords_stay_out_unless_asked_for() {
        let yaml = r#"
s:
  _is_group: 0
  name: "S"
  ip: "10.0.0.7"
  pass: "53616c7465645f5f4e61bc00000000003a94b6ce27c57a2a"
  method: "SSH"
"#;
        let result = AsbruImporter::new().parse_config(yaml, "test");
        assert!(result.credentials.is_empty());
        assert_eq!(result.connections[0].password_source, PasswordSource::None);
    }

    #[test]
    fn test_password_import_alternative_field_name() {
        let importer = AsbruImporter::new().with_password_import(true);

        // Some Asbru versions use "password" instead of "pass"
        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server with password"
  ip: "192.168.1.1"
  user: "admin"
  password: "secret456"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        let conn = &result.connections[0];
        assert_eq!(conn.password_source, PasswordSource::Vault);
        assert_eq!(
            result.credentials[&conn.id]
                .password
                .as_ref()
                .map(ExposeSecret::expose_secret),
            Some("secret456")
        );
    }

    #[test]
    fn test_password_import_empty_password() {
        let importer = AsbruImporter::new().with_password_import(true);

        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server without password"
  ip: "192.168.1.1"
  user: "admin"
  pass: ""
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        // Empty password should not be marked as stored
        assert_eq!(result.connections[0].password_source, PasswordSource::None);
    }

    #[test]
    fn test_extract_password() {
        let importer = AsbruImporter::new().with_password_import(true);

        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server"
  ip: "192.168.1.1"
  pass: "my_secret_password"
  method: "SSH"
"#;

        let password = importer.extract_password("server-uuid", yaml);
        assert_eq!(
            password.as_ref().map(ExposeSecret::expose_secret),
            Some("my_secret_password")
        );
    }

    #[test]
    fn test_extract_password_from_environments() {
        let importer = AsbruImporter::new().with_password_import(true);

        let yaml = r#"
environments:
  server-uuid:
    _is_group: 0
    name: "Server"
    ip: "192.168.1.1"
    pass: "env_password"
    method: "SSH"
"#;

        let password = importer.extract_password("server-uuid", yaml);
        assert_eq!(
            password.as_ref().map(ExposeSecret::expose_secret),
            Some("env_password")
        );
    }

    #[test]
    fn test_extract_password_disabled() {
        let importer = AsbruImporter::new(); // Password import disabled

        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server"
  ip: "192.168.1.1"
  pass: "should_not_extract"
  method: "SSH"
"#;

        let password = importer.extract_password("server-uuid", yaml);
        assert!(password.is_none());
    }

    #[test]
    fn test_convert_asbru_global_variables() {
        // Test the static conversion function
        assert_eq!(
            AsbruImporter::convert_asbru_variables("<GV:US_Parrallels_User>"),
            "${US_Parrallels_User}"
        );
        assert_eq!(
            AsbruImporter::convert_asbru_variables("<GV:dp_SSH_username>"),
            "${dp_SSH_username}"
        );
        assert_eq!(
            AsbruImporter::convert_asbru_variables("<GV:C2S_User>"),
            "${C2S_User}"
        );
        // Plain text should remain unchanged
        assert_eq!(AsbruImporter::convert_asbru_variables("admin"), "admin");
        // Already RustConn syntax should remain unchanged
        assert_eq!(
            AsbruImporter::convert_asbru_variables("${MY_VAR}"),
            "${MY_VAR}"
        );
        // Mixed content
        assert_eq!(
            AsbruImporter::convert_asbru_variables("prefix_<GV:VAR>_suffix"),
            "prefix_${VAR}_suffix"
        );
    }

    #[test]
    fn test_import_converts_asbru_global_variables_in_username() {
        let importer = AsbruImporter::new();
        // Entry with Asbru global variable in user field
        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server with GV"
  ip: "192.168.1.1"
  user: "<GV:US_Parrallels_User>"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        // Username should be converted from <GV:...> to ${...}
        assert_eq!(
            result.connections[0].username,
            Some("${US_Parrallels_User}".to_string())
        );
    }

    #[test]
    fn test_import_preserves_plain_username() {
        let importer = AsbruImporter::new();
        let yaml = r#"
server-uuid:
  _is_group: 0
  name: "Server"
  ip: "192.168.1.1"
  user: "admin"
  method: "SSH"
"#;

        let result = importer.parse_config(yaml, "test");
        assert_eq!(result.connections.len(), 1);
        // Plain username should remain unchanged
        assert_eq!(result.connections[0].username, Some("admin".to_string()));
    }

    #[test]
    fn asbru_generated_line_is_dropped() {
        assert_eq!(user_description("Connection with 'web01'"), None);
        assert_eq!(user_description("Connection with 'an old name'"), None);
        assert_eq!(user_description("Connection group 'Servers'"), None);
        assert_eq!(user_description("A shell on the local machine"), None);
        assert_eq!(
            user_description("Connection group 'Project'\n\nnotify@example.com\n"),
            Some("notify@example.com".to_string())
        );
        assert_eq!(
            user_description("Connection with 'db' via the VPN"),
            Some("Connection with 'db' via the VPN".to_string())
        );
        assert_eq!(
            user_description("Production database\nConnection with 'x'"),
            Some("Production database\nConnection with 'x'".to_string())
        );
        assert_eq!(user_description("   "), None);
    }

    #[test]
    fn default_descriptions_are_not_imported() {
        let yaml = r"
group-uuid-1:
  _is_group: 1
  name: Servers
  parent: __PAC__EXPORTED__
  description: Connection group 'Servers'
conn-uuid-1:
  _is_group: 0
  name: web01
  ip: web01.example.com
  method: SSH
  parent: group-uuid-1
  description: Connection with 'web01'
conn-uuid-2:
  _is_group: 0
  name: db01
  ip: db01.example.com
  method: SSH
  parent: group-uuid-1
  description: Restart only in the maintenance window
";
        let importer = AsbruImporter::new();
        let result = importer.parse_config(yaml, "test");
        let group = result
            .groups
            .iter()
            .find(|g| g.name == "Servers")
            .expect("group");
        assert!(group.description.is_none());
        let web = result
            .connections
            .iter()
            .find(|c| c.name == "web01")
            .expect("web01");
        assert!(web.description.is_none());
        let db = result
            .connections
            .iter()
            .find(|c| c.name == "db01")
            .expect("db01");
        assert_eq!(
            db.description.as_deref(),
            Some("Restart only in the maintenance window")
        );
    }
}
