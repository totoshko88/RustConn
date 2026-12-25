//! Asbru-CM YAML exporter.
//!
//! Exports `RustConn` connections to Asbru-CM YAML configuration format.

use std::collections::HashMap;

use uuid::Uuid;

use super::{
    ExportError, ExportFormat, ExportOperationResult, ExportOptions, ExportResult, ExportTarget,
};
use crate::models::{Connection, ConnectionGroup, ProtocolConfig, ProtocolType, SshAuthMethod};

/// Asbru-CM YAML exporter.
///
/// Exports connections to Asbru-CM YAML format, preserving group hierarchy
/// and connection properties.
pub struct AsbruExporter;

impl AsbruExporter {
    /// Creates a new Asbru exporter
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Exports connections to Asbru YAML format.
    ///
    /// # Arguments
    ///
    /// * `connections` - The connections to export
    /// * `groups` - The connection groups for hierarchy
    ///
    /// # Returns
    ///
    /// A string containing the YAML-formatted Asbru configuration.
    #[must_use]
    pub fn export(connections: &[Connection], groups: &[ConnectionGroup]) -> String {
        use std::fmt::Write;

        let mut output = String::new();
        output.push_str("---\n# Asbru-CM configuration exported from RustConn\n\n");

        // Build a map from RustConn group IDs to Asbru UUID strings.
        // Populate the full map up front so that a group's `parent:` link
        // resolves correctly regardless of the order groups appear in — a child
        // emitted before its parent must still reference the parent's UUID.
        let mut group_uuid_map: HashMap<Uuid, String> = HashMap::with_capacity(groups.len());
        for group in groups {
            group_uuid_map.insert(group.id, generate_asbru_uuid());
        }

        // Export groups first
        for group in groups {
            let asbru_uuid = group_uuid_map
                .get(&group.id)
                .cloned()
                .unwrap_or_else(generate_asbru_uuid);

            let entry = Self::group_to_entry(group, &group_uuid_map);
            let _ = writeln!(output, "{asbru_uuid}:");
            output.push_str(&entry);
            output.push('\n');
        }

        // Export connections. Skip any protocol with no round-trippable Asbru
        // `method:` here too, not only in the `ExportTarget::export` wrapper: a
        // dead `method: "SPICE"` entry that neither Asbru-CM nor our own
        // importer can read back must never be written, whichever entry point a
        // caller (or a test) reaches this builder through. The trait wrapper
        // still skips+warns before this point, so a connection filtered there
        // never arrives; this guard covers a direct call.
        for conn in connections {
            if !Self::protocol_round_trips(conn.protocol) {
                continue;
            }
            let asbru_uuid = generate_asbru_uuid();
            let entry = Self::connection_to_entry(conn, &group_uuid_map);
            let _ = writeln!(output, "{asbru_uuid}:");
            output.push_str(&entry);
            output.push('\n');
        }

        output
    }

    /// Whether `protocol` has an Asbru `method:` that round-trips through both
    /// Asbru-CM and our own importer.
    ///
    /// This is the single source of truth behind [`Self::supports_protocol`]
    /// (the `ExportTarget` method, which cannot be called from the inherent
    /// `export`/`export_connection` associated functions) and the skip guard in
    /// the raw [`Self::export`] builder. SPICE, Serial, Kubernetes, Mosh and Web
    /// have no round-trippable `method:`; ZeroTrust and SFTP export as SSH,
    /// which does round-trip.
    #[must_use]
    pub(crate) fn protocol_round_trips(protocol: ProtocolType) -> bool {
        matches!(
            protocol,
            ProtocolType::Ssh
                | ProtocolType::ZeroTrust
                | ProtocolType::Rdp
                | ProtocolType::Vnc
                | ProtocolType::Telnet
                | ProtocolType::Sftp
        )
    }

    /// Converts a connection to an Asbru YAML entry.
    ///
    /// # Arguments
    ///
    /// * `connection` - The connection to convert
    /// * `group_uuid_map` - Map from `RustConn` group IDs to Asbru UUID strings
    ///
    /// # Returns
    ///
    /// A string containing the YAML entry for the connection.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
    )]
    pub fn connection_to_entry(
        connection: &Connection,
        group_uuid_map: &HashMap<Uuid, String>,
    ) -> String {
        let mut lines = Vec::new();
        let name = escape_yaml_string(&connection.name);
        let host = escape_yaml_string(&connection.host);
        let port = connection.port;

        // _is_group: 0 for connections
        lines.push("  _is_group: 0".to_string());

        // name
        lines.push(format!("  name: \"{name}\""));

        // title (same as name for simplicity)
        lines.push(format!("  title: \"{name}\""));

        // ip (hostname)
        lines.push(format!("  ip: \"{host}\""));

        // port
        lines.push(format!("  port: {port}"));

        // user
        if let Some(ref user) = connection.username {
            let user = escape_yaml_string(user);
            lines.push(format!("  user: \"{user}\""));
        }

        // method (protocol type)
        let method = match connection.protocol {
            ProtocolType::Ssh | ProtocolType::ZeroTrust => "SSH", // ZeroTrust exported as SSH
            ProtocolType::Rdp => "RDP",
            ProtocolType::Vnc => "VNC",
            ProtocolType::Spice => "SPICE",
            ProtocolType::Telnet => "telnet",
            ProtocolType::Serial => "serial",
            ProtocolType::Sftp => "SFTP",
            ProtocolType::Kubernetes => "kubernetes",
            ProtocolType::Mosh => "mosh",
            ProtocolType::Web => "web",
            ProtocolType::WinRm => "winrm",
        };
        lines.push(format!("  method: \"{method}\""));

        // Protocol-specific fields
        match &connection.protocol_config {
            ProtocolConfig::Ssh(ssh_config) => {
                // auth_type
                let auth_type = match ssh_config.auth_method {
                    crate::models::SshAuthMethod::PublicKey
                    | crate::models::SshAuthMethod::SecurityKey => "publickey",
                    crate::models::SshAuthMethod::Agent => "agent",
                    crate::models::SshAuthMethod::KeyboardInteractive => "keyboard-interactive",
                    crate::models::SshAuthMethod::Password => "password",
                };
                lines.push(format!("  auth_type: \"{auth_type}\""));

                // public key path
                if let Some(ref key_path) = ssh_config.key_path {
                    let key = escape_yaml_string(&key_path.display().to_string());
                    lines.push(format!("  public key: \"{key}\""));
                }

                // custom options
                if !ssh_config.custom_options.is_empty() {
                    let opts: Vec<String> = ssh_config
                        .custom_options
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "-o \"{k}={}\"",
                                v.replace('\\', "\\\\").replace('"', "\\\"")
                            )
                        })
                        .collect();
                    // Quotes inside a quoted YAML string: unescaped, they made the
                    // whole file unreadable.
                    let opts_str = escape_yaml_string(&opts.join(" "));
                    lines.push(format!("  options: \"{opts_str}\""));
                }
            }
            ProtocolConfig::Rdp(rdp_config) => {
                // RDP-specific fields
                if let Some(ref domain) = connection.domain {
                    let domain = escape_yaml_string(domain);
                    lines.push(format!("  domain: \"{domain}\""));
                }
                if let Some(ref resolution) = rdp_config.resolution {
                    let width = resolution.width;
                    let height = resolution.height;
                    lines.push(format!("  resolution: \"{width}x{height}\""));
                }
            }
            ProtocolConfig::Vnc(_)
            | ProtocolConfig::Spice(_)
            | ProtocolConfig::Telnet(_)
            | ProtocolConfig::WinRm(_)
            | ProtocolConfig::ZeroTrust(_)
            | ProtocolConfig::Serial(_)
            | ProtocolConfig::Kubernetes(_)
            | ProtocolConfig::Mosh(_)
            | ProtocolConfig::Web(_) => {
                // VNC, Telnet and ZeroTrust (exported as SSH) carry no extra
                // Asbru fields beyond the common ones above. SPICE, Serial,
                // Kubernetes, Mosh and Web are filtered out before this builder
                // runs (`protocol_round_trips`), so those arms are only reached
                // by a direct call with an unsupported protocol and likewise
                // emit nothing protocol-specific.
            }
            ProtocolConfig::Sftp(ssh_config) => {
                // SFTP reuses SSH config — export SSH auth fields
                let auth_type = match ssh_config.auth_method {
                    SshAuthMethod::Password => "userpassword",
                    SshAuthMethod::PublicKey | SshAuthMethod::SecurityKey => "publickey",
                    SshAuthMethod::Agent => "agent",
                    SshAuthMethod::KeyboardInteractive => "keyboard-interactive",
                };
                lines.push(format!("  auth_type: \"{auth_type}\""));
            }
        }

        // parent (group membership)
        if let Some(group_id) = connection.group_id
            && let Some(parent_uuid) = group_uuid_map.get(&group_id)
        {
            lines.push(format!("  parent: \"{parent_uuid}\""));
        }

        // description - prefer direct field, fall back to tags
        if let Some(ref desc) = connection.description {
            if !desc.is_empty() {
                let desc = escape_yaml_string(desc);
                lines.push(format!("  description: \"{desc}\""));
            }
        } else {
            // Legacy: check for description in tags
            let desc_tags: Vec<&str> = connection
                .tags
                .iter()
                .filter_map(|t| t.strip_prefix("desc:"))
                .collect();
            if !desc_tags.is_empty() {
                let desc = escape_yaml_string(&desc_tags.join(", "));
                lines.push(format!("  description: \"{desc}\""));
            }
        }

        // children (empty for connections)
        lines.push("  children: {}".to_string());

        lines.join("\n")
    }

    /// Converts a group to an Asbru YAML entry.
    ///
    /// # Arguments
    ///
    /// * `group` - The group to convert
    /// * `group_uuid_map` - Map from `RustConn` group IDs to Asbru UUID strings
    ///
    /// # Returns
    ///
    /// A string containing the YAML entry for the group.
    #[must_use]
    pub fn group_to_entry(
        group: &ConnectionGroup,
        group_uuid_map: &HashMap<Uuid, String>,
    ) -> String {
        let mut lines = Vec::new();
        let name = escape_yaml_string(&group.name);

        // _is_group: 1 for groups
        lines.push("  _is_group: 1".to_string());

        // name
        lines.push(format!("  name: \"{name}\""));

        // parent (for nested groups)
        if let Some(parent_id) = group.parent_id
            && let Some(parent_uuid) = group_uuid_map.get(&parent_id)
        {
            lines.push(format!("  parent: \"{parent_uuid}\""));
        }

        // description
        if let Some(ref desc) = group.description
            && !desc.is_empty()
        {
            let desc = escape_yaml_string(desc);
            lines.push(format!("  description: \"{desc}\""));
        }

        // children (empty placeholder - actual children reference this group via parent)
        lines.push("  children: {}".to_string());

        lines.join("\n")
    }
}

impl Default for AsbruExporter {
    fn default() -> Self {
        Self::new()
    }
}

impl ExportTarget for AsbruExporter {
    fn format_id(&self) -> ExportFormat {
        ExportFormat::Asbru
    }

    fn display_name(&self) -> &'static str {
        "Asbru-CM"
    }

    fn export(
        &self,
        connections: &[Connection],
        groups: &[ConnectionGroup],
        options: &ExportOptions,
    ) -> ExportOperationResult<ExportResult> {
        let mut result = ExportResult::new();

        // Filter groups if not including them
        let filtered_groups = if options.include_groups {
            groups.to_vec()
        } else {
            Vec::new()
        };

        // Skip protocols that have no round-trippable Asbru `method:` (SPICE,
        // Serial, Kubernetes, Mosh, Web) rather than silently writing entries
        // that neither Asbru-CM nor our own importer can read back. This mirrors
        // the MobaXterm exporter, which already skips unsupported protocols.
        let mut exportable: Vec<Connection> = Vec::with_capacity(connections.len());
        for conn in connections {
            if self.supports_protocol(&conn.protocol) {
                exportable.push(conn.clone());
            } else {
                result.increment_skipped();
                result.add_warning(format!(
                    "Skipped \"{}\": Asbru-CM export does not support the {} protocol",
                    conn.name, conn.protocol
                ));
            }
        }

        // Generate content from only the exportable connections
        let content = Self::export(&exportable, &filtered_groups);

        // Write to file
        super::write_export_file(&options.output_path, &content)?;

        result.exported_count = exportable.len();
        result.add_output_file(options.output_path.clone());

        Ok(result)
    }

    fn export_connection(&self, connection: &Connection) -> ExportOperationResult<String> {
        // Guard the single-connection path the same way the multi-connection
        // `export` does: a protocol with no round-trippable Asbru `method:`
        // (SPICE, Serial, Kubernetes, Mosh, Web) must not be written as a dead
        // entry that neither Asbru-CM nor our own importer can read back. The
        // bulk path skips+warns; this one has a single connection to report, so
        // it returns UnsupportedProtocol — the same contract the MobaXterm
        // exporter uses, which callers already translate into a skip.
        if !self.supports_protocol(&connection.protocol) {
            return Err(ExportError::UnsupportedProtocol(
                connection.protocol.to_string(),
            ));
        }
        let group_uuid_map = HashMap::new();
        let asbru_uuid = generate_asbru_uuid();
        let entry = Self::connection_to_entry(connection, &group_uuid_map);
        Ok(format!("{asbru_uuid}:\n{entry}"))
    }

    fn supports_protocol(&self, protocol: &ProtocolType) -> bool {
        // Only the protocols Asbru-CM understands AND our own Asbru importer can
        // read back. SPICE, Serial, Kubernetes, Mosh and Web have no Asbru
        // `method:` that round-trips — the importer's protocol match has no arm
        // for them and skips them as "Unsupported protocol" — so exporting them
        // would write entries neither Asbru nor RustConn can re-read. ZeroTrust
        // and SFTP are exported as SSH, which does round-trip. One source of
        // truth with the raw `export` builder's skip guard.
        Self::protocol_round_trips(*protocol)
    }
}

/// Generates a UUID string in Asbru format (lowercase with hyphens).
fn generate_asbru_uuid() -> String {
    Uuid::new_v4().to_string()
}

/// Escapes special characters in a YAML string value.
pub(super) fn escape_yaml_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn create_ssh_connection(name: &str, host: &str, port: u16) -> Connection {
        Connection::new_ssh(name.to_string(), host.to_string(), port)
    }

    fn create_rdp_connection(name: &str, host: &str, port: u16) -> Connection {
        Connection::new_rdp(name.to_string(), host.to_string(), port)
    }

    fn create_vnc_connection(name: &str, host: &str, port: u16) -> Connection {
        Connection::new_vnc(name.to_string(), host.to_string(), port)
    }

    /// One connection with a custom SSH option used to make the file invalid YAML,
    /// so none of the exported connections could be read back.
    #[test]
    fn custom_ssh_options_survive_a_round_trip() {
        let options = [
            ("Compression", "yes"),
            ("SetEnv", "A=\"b c\""),
            ("IdentityAgent", "C:\\agent"),
        ];
        let mut conn = Connection::new(
            "srv".to_string(),
            "10.0.0.1".to_string(),
            22,
            ProtocolConfig::Ssh(crate::models::SshConfig::default()),
        );
        if let ProtocolConfig::Ssh(ref mut ssh) = conn.protocol_config {
            ssh.custom_options = options
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
        }
        let yaml = AsbruExporter::export(std::slice::from_ref(&conn), &[]);
        let result = crate::import::AsbruImporter::new().parse_config(&yaml, "test");
        assert!(result.errors.is_empty(), "the exported file does not parse");
        let (ProtocolConfig::Ssh(before), ProtocolConfig::Ssh(after)) = (
            &conn.protocol_config,
            &result.connections[0].protocol_config,
        ) else {
            panic!("Expected SSH config");
        };
        assert_eq!(after.custom_options, before.custom_options);
    }

    #[test]
    fn test_connection_to_entry_ssh() {
        let conn = create_ssh_connection("webserver", "192.168.1.100", 22);
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains("_is_group: 0"));
        assert!(entry.contains("name: \"webserver\""));
        assert!(entry.contains("ip: \"192.168.1.100\""));
        assert!(entry.contains("port: 22"));
        assert!(entry.contains("method: \"SSH\""));
        assert!(entry.contains("children: {}"));
    }

    #[test]
    fn test_connection_to_entry_with_username() {
        let conn = create_ssh_connection("webserver", "192.168.1.100", 22).with_username("admin");
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains("user: \"admin\""));
    }

    #[test]
    fn test_connection_to_entry_with_key_path() {
        let mut conn = create_ssh_connection("webserver", "192.168.1.100", 22);
        if let ProtocolConfig::Ssh(ref mut ssh_config) = conn.protocol_config {
            ssh_config.key_path = Some(PathBuf::from("/home/user/.ssh/id_rsa"));
        }
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains("public key: \"/home/user/.ssh/id_rsa\""));
    }

    #[test]
    fn test_connection_to_entry_rdp() {
        let mut conn = create_rdp_connection("windows", "192.168.1.50", 3389);
        conn.domain = Some("DOMAIN".to_string());
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains("_is_group: 0"));
        assert!(entry.contains("method: \"RDP\""));
        assert!(entry.contains("domain: \"DOMAIN\""));
    }

    #[test]
    fn test_connection_to_entry_vnc() {
        let conn = create_vnc_connection("vnc-server", "192.168.1.60", 5901);
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains("_is_group: 0"));
        assert!(entry.contains("method: \"VNC\""));
        assert!(entry.contains("port: 5901"));
    }

    #[test]
    fn test_group_to_entry() {
        let group = ConnectionGroup::new("Production".to_string());
        let group_map = HashMap::new();
        let entry = AsbruExporter::group_to_entry(&group, &group_map);

        assert!(entry.contains("_is_group: 1"));
        assert!(entry.contains("name: \"Production\""));
        assert!(entry.contains("children: {}"));
    }

    #[test]
    fn test_group_to_entry_with_parent() {
        let parent_group = ConnectionGroup::new("Servers".to_string());
        let child_group = ConnectionGroup::with_parent("Web Servers".to_string(), parent_group.id);

        let mut group_map = HashMap::new();
        let parent_uuid = generate_asbru_uuid();
        group_map.insert(parent_group.id, parent_uuid.clone());

        let entry = AsbruExporter::group_to_entry(&child_group, &group_map);

        assert!(entry.contains("_is_group: 1"));
        assert!(entry.contains("name: \"Web Servers\""));
        assert!(entry.contains(&format!("parent: \"{parent_uuid}\"")));
    }

    #[test]
    fn test_connection_with_group() {
        let group = ConnectionGroup::new("Production".to_string());
        let group_id = group.id;
        let conn = create_ssh_connection("web1", "192.168.1.1", 22).with_group(group_id);

        let mut group_map = HashMap::new();
        let group_uuid = generate_asbru_uuid();
        group_map.insert(group_id, group_uuid.clone());

        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains(&format!("parent: \"{group_uuid}\"")));
    }

    #[test]
    fn test_export_simple() {
        let connections = vec![
            create_ssh_connection("web1", "192.168.1.1", 22),
            create_ssh_connection("web2", "192.168.1.2", 22),
        ];
        let output = AsbruExporter::export(&connections, &[]);

        assert!(output.contains("# Asbru-CM configuration exported from RustConn"));
        assert!(output.contains("name: \"web1\""));
        assert!(output.contains("name: \"web2\""));
        assert!(output.contains("_is_group: 0"));
    }

    #[test]
    fn test_export_skips_unsupported_protocol_in_raw_builder() {
        // The raw `export` builder must not write a dead `method: "SPICE"`
        // entry even when reached directly (not through the ExportTarget
        // wrapper that pre-filters). The SSH connection survives; the SPICE one
        // is skipped entirely.
        let connections = vec![
            create_ssh_connection("web1", "192.168.1.1", 22),
            Connection::new_spice("vm1".to_string(), "192.168.1.9".to_string(), 5900),
        ];
        let output = AsbruExporter::export(&connections, &[]);

        assert!(output.contains("name: \"web1\""));
        assert!(
            !output.contains("name: \"vm1\""),
            "SPICE connection must be skipped, not written: {output}"
        );
        assert!(
            !output.contains("SPICE"),
            "no dead SPICE method may be emitted: {output}"
        );
    }

    #[test]
    fn test_export_with_groups() {
        let group = ConnectionGroup::new("webservers".to_string());
        let group_id = group.id;

        let connections = vec![
            create_ssh_connection("web1", "192.168.1.1", 22).with_group(group_id),
            create_ssh_connection("web2", "192.168.1.2", 22).with_group(group_id),
        ];

        let output = AsbruExporter::export(&connections, &[group]);

        assert!(output.contains("_is_group: 1"));
        assert!(output.contains("name: \"webservers\""));
        assert!(output.contains("name: \"web1\""));
        assert!(output.contains("name: \"web2\""));
        // Connections should have parent field
        assert!(output.contains("parent:"));
    }

    #[test]
    fn test_export_nested_groups_order_independent() {
        // Parent -> Child, but pass them child-first to expose order-dependent
        // parent UUID resolution.
        let parent = ConnectionGroup::new("Servers".to_string());
        let child = ConnectionGroup::with_parent("Web".to_string(), parent.id);
        let parent_id = parent.id;
        let child_id = child.id;

        let output = AsbruExporter::export(&[], &[child, parent]);

        // The child group must reference its parent regardless of emit order.
        // Exactly one `parent:` line is expected (the child group's link).
        let parent_lines = output.matches("parent:").count();
        assert_eq!(
            parent_lines, 1,
            "child group must keep its parent link even when emitted before the parent"
        );

        // Both groups must be present.
        assert!(output.contains("name: \"Servers\""));
        assert!(output.contains("name: \"Web\""));

        // Sanity: the two groups are distinct entries.
        assert_ne!(parent_id, child_id);
    }

    #[test]
    fn test_escape_yaml_string() {
        assert_eq!(escape_yaml_string("simple"), "simple");
        assert_eq!(escape_yaml_string("with\"quote"), "with\\\"quote");
        assert_eq!(escape_yaml_string("with\\backslash"), "with\\\\backslash");
        assert_eq!(escape_yaml_string("with\nnewline"), "with\\nnewline");
    }

    #[test]
    fn test_supports_protocol() {
        let exporter = AsbruExporter::new();
        assert!(exporter.supports_protocol(&ProtocolType::Ssh));
        assert!(exporter.supports_protocol(&ProtocolType::Rdp));
        assert!(exporter.supports_protocol(&ProtocolType::Vnc));
        assert!(exporter.supports_protocol(&ProtocolType::Telnet));
        // SPICE and Serial have no round-trippable Asbru `method:` — they must
        // report unsupported so the exporter skips them instead of writing a
        // fake entry.
        assert!(!exporter.supports_protocol(&ProtocolType::Spice));
        assert!(!exporter.supports_protocol(&ProtocolType::Serial));
    }

    #[test]
    fn test_connection_to_entry_with_description() {
        let mut conn = create_ssh_connection("webserver", "192.168.1.100", 22);
        conn.description = Some("Production web server for main site".to_string());
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains("description: \"Production web server for main site\""));
    }

    #[test]
    fn test_connection_to_entry_description_from_tags_fallback() {
        let mut conn = create_ssh_connection("webserver", "192.168.1.100", 22);
        conn.tags
            .push("desc:Legacy description from tags".to_string());
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        assert!(entry.contains("description: \"Legacy description from tags\""));
    }

    #[test]
    fn test_connection_to_entry_description_prefers_field_over_tags() {
        let mut conn = create_ssh_connection("webserver", "192.168.1.100", 22);
        conn.description = Some("Direct description field".to_string());
        conn.tags.push("desc:Tag description".to_string());
        let group_map = HashMap::new();
        let entry = AsbruExporter::connection_to_entry(&conn, &group_map);

        // Should use direct field, not tags
        assert!(entry.contains("description: \"Direct description field\""));
        assert!(!entry.contains("Tag description"));
    }

    #[test]
    fn test_group_to_entry_with_description() {
        let mut group = ConnectionGroup::new("Production".to_string());
        group.description = Some("Production servers for main datacenter".to_string());
        let group_map = HashMap::new();
        let entry = AsbruExporter::group_to_entry(&group, &group_map);

        assert!(entry.contains("_is_group: 1"));
        assert!(entry.contains("name: \"Production\""));
        assert!(entry.contains("description: \"Production servers for main datacenter\""));
    }

    #[test]
    fn test_group_to_entry_empty_description_not_exported() {
        let mut group = ConnectionGroup::new("Production".to_string());
        group.description = Some(String::new());
        let group_map = HashMap::new();
        let entry = AsbruExporter::group_to_entry(&group, &group_map);

        // Empty description should not be exported
        assert!(!entry.contains("description:"));
    }

    #[test]
    fn test_export_skips_unsupported_protocols() {
        let temp_dir = tempfile::tempdir().unwrap();
        let output_path = temp_dir.path().join("asbru.yml");

        let connections = vec![
            create_ssh_connection("ssh-server", "192.168.1.1", 22),
            Connection::new_spice("spice-vm".to_string(), "192.168.1.2".to_string(), 5900),
        ];

        let exporter = AsbruExporter::new();
        let options = ExportOptions::new(ExportFormat::Asbru, output_path.clone());
        let result = exporter.export(&connections, &[], &options).unwrap();

        // SSH exported, SPICE skipped with a warning; the fake `method: "SPICE"`
        // entry that neither Asbru nor our importer can read is never written.
        assert_eq!(result.exported_count, 1);
        assert_eq!(result.skipped_count, 1);
        assert!(result.has_warnings());
        let content = std::fs::read_to_string(&output_path).unwrap();
        assert!(content.contains("ssh-server"));
        assert!(!content.contains("SPICE"));
    }

    #[test]
    fn test_export_connection_rejects_unsupported_protocol() {
        // The single-connection export path must apply the same guard as the
        // bulk `export`: a protocol with no round-trippable Asbru `method:`
        // (here SPICE) is rejected with UnsupportedProtocol rather than
        // serialized into a dead entry neither Asbru nor our importer can read.
        let exporter = AsbruExporter::new();

        let spice = Connection::new_spice("spice-vm".to_string(), "192.168.1.2".to_string(), 5900);
        let err = exporter
            .export_connection(&spice)
            .expect_err("SPICE must be rejected on the single-connection path");
        assert!(matches!(err, ExportError::UnsupportedProtocol(_)));

        // A supported protocol still exports successfully.
        let ssh = create_ssh_connection("ssh-server", "192.168.1.1", 22);
        let out = exporter
            .export_connection(&ssh)
            .expect("SSH exports on the single-connection path");
        assert!(out.contains("ssh-server"));
    }
}
