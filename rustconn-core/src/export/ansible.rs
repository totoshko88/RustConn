//! Ansible inventory exporter.
//!
//! Exports `RustConn` connections to Ansible inventory format (INI and YAML).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use uuid::Uuid;

use super::asbru::escape_yaml_string;
use super::ssh_config::escape_value;
use super::{
    ExportError, ExportFormat, ExportOperationResult, ExportOptions, ExportResult, ExportTarget,
};
use crate::models::{Connection, ConnectionGroup, ProtocolConfig, ProtocolType};

/// Ansible inventory exporter.
///
/// Exports SSH connections to Ansible inventory format in both INI and YAML formats.
/// Non-SSH connections are skipped with a warning.
pub struct AnsibleExporter;

impl AnsibleExporter {
    /// Creates a new Ansible exporter
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Exports connections to INI format inventory.
    ///
    /// # Arguments
    ///
    /// * `connections` - The connections to export
    /// * `groups` - The connection groups for organization
    ///
    /// # Returns
    ///
    /// A string containing the INI-formatted Ansible inventory.
    #[must_use]
    pub fn export_ini(connections: &[Connection], groups: &[ConnectionGroup]) -> String {
        let mut output = String::new();
        output.push_str("# Ansible inventory exported from RustConn\n\n");

        let (ungrouped, grouped) = Self::hosts_by_group(connections, groups);

        // Output ungrouped connections first (under [all] or no section)
        if !ungrouped.is_empty() {
            output.push_str("[ungrouped]\n");
            for (name, conn) in ungrouped {
                output.push_str(&Self::format_host(&name, conn));
                output.push('\n');
            }
            output.push('\n');
        }

        // Output grouped connections
        for (group_name, hosts) in grouped {
            let _ = writeln!(output, "[{group_name}]");
            for (name, conn) in hosts {
                output.push_str(&Self::format_host(&name, conn));
                output.push('\n');
            }
            output.push('\n');
        }

        output
    }

    /// Exports connections to YAML format inventory.
    ///
    /// # Arguments
    ///
    /// * `connections` - The connections to export
    /// * `groups` - The connection groups for organization
    ///
    /// # Returns
    ///
    /// A string containing the YAML-formatted Ansible inventory.
    #[must_use]
    pub fn export_yaml(connections: &[Connection], groups: &[ConnectionGroup]) -> String {
        let mut output = String::new();
        output.push_str("---\n# Ansible inventory exported from RustConn\n\n");
        output.push_str("all:\n");

        let (ungrouped, grouped) = Self::hosts_by_group(connections, groups);

        // Output ungrouped hosts directly under 'all'
        if !ungrouped.is_empty() {
            output.push_str("  hosts:\n");
            for (name, conn) in ungrouped {
                output.push_str(&Self::format_yaml_host(&name, conn, 4));
            }
        }

        // Output grouped connections under 'children'
        if !grouped.is_empty() {
            output.push_str("  children:\n");
            for (group_name, hosts) in grouped {
                let _ = writeln!(output, "    {group_name}:");
                output.push_str("      hosts:\n");
                for (name, conn) in hosts {
                    output.push_str(&Self::format_yaml_host(&name, conn, 8));
                }
            }
        }

        output
    }

    /// The SSH connections without a group, and the others by inventory group name.
    ///
    /// An inventory has one flat list of groups and one of hosts, so the hosts of two
    /// groups of the same name (`Prod/Web` and `Lab/Web`) go into one group, and a
    /// host name already taken gets a suffix. Written twice, a YAML key would drop
    /// the first one.
    fn hosts_by_group<'a>(
        connections: &'a [Connection],
        groups: &[ConnectionGroup],
    ) -> (Vec<Host<'a>>, BTreeMap<String, Vec<Host<'a>>>) {
        let names: HashMap<Uuid, String> = groups
            .iter()
            .map(|g| (g.id, sanitize_group_name(&g.name)))
            .collect();
        let mut used = HashSet::new();
        let mut ungrouped = Vec::new();
        let mut grouped: BTreeMap<String, Vec<Host<'a>>> = BTreeMap::new();
        for conn in connections {
            if conn.protocol != ProtocolType::Ssh {
                continue;
            }
            let host = (
                super::unique_name(sanitize_host_name(&conn.name), &mut used),
                conn,
            );
            match conn.group_id.and_then(|id| names.get(&id)) {
                Some(group) => grouped.entry(group.clone()).or_default().push(host),
                None => ungrouped.push(host),
            }
        }
        (ungrouped, grouped)
    }

    /// Formats a single host entry for INI format.
    ///
    /// # Arguments
    ///
    /// * `connection` - The connection to format
    ///
    /// # Returns
    ///
    /// A string containing the INI-formatted host entry.
    #[must_use]
    pub fn format_host_entry(connection: &Connection) -> String {
        Self::format_host(&sanitize_host_name(&connection.name), connection)
    }

    fn format_host(name: &str, connection: &Connection) -> String {
        let mut entry = name.to_string();
        let mut vars = Vec::new();

        // ansible_host (always include if different from name)
        if connection.host != connection.name {
            vars.push(format!("ansible_host={}", escape_value(&connection.host)));
        }

        // ansible_user
        if let Some(ref user) = connection.username {
            vars.push(format!("ansible_user={}", escape_value(user)));
        }

        // ansible_port (only if not default)
        if connection.port != 22 {
            vars.push(format!("ansible_port={}", connection.port));
        }

        // ansible_ssh_private_key_file
        if let ProtocolConfig::Ssh(ref ssh_config) = connection.protocol_config
            && let Some(ref key_path) = ssh_config.key_path
        {
            vars.push(format!(
                "ansible_ssh_private_key_file={}",
                escape_value(&key_path.display().to_string())
            ));
        }

        if !vars.is_empty() {
            entry.push(' ');
            entry.push_str(&vars.join(" "));
        }

        entry
    }

    /// Formats a single host entry for YAML format.
    fn format_yaml_host(name: &str, connection: &Connection, indent: usize) -> String {
        let indent_str = " ".repeat(indent);
        let mut output = String::new();
        let _ = writeln!(output, "{indent_str}{}:", yaml_scalar(name));

        // ansible_host (always include if different from name)
        if connection.host != connection.name {
            let _ = writeln!(
                output,
                "{indent_str}  ansible_host: {}",
                yaml_scalar(&connection.host)
            );
        }

        // ansible_user
        if let Some(ref user) = connection.username {
            let _ = writeln!(output, "{indent_str}  ansible_user: {}", yaml_scalar(user));
        }

        // ansible_port (only if not default)
        if connection.port != 22 {
            let _ = writeln!(output, "{indent_str}  ansible_port: {}", connection.port);
        }

        // ansible_ssh_private_key_file
        if let ProtocolConfig::Ssh(ref ssh_config) = connection.protocol_config
            && let Some(ref key_path) = ssh_config.key_path
        {
            let _ = writeln!(
                output,
                "{indent_str}  ansible_ssh_private_key_file: {}",
                yaml_scalar(&key_path.display().to_string())
            );
        }

        output
    }
}

impl Default for AnsibleExporter {
    fn default() -> Self {
        Self::new()
    }
}

impl ExportTarget for AnsibleExporter {
    fn format_id(&self) -> ExportFormat {
        ExportFormat::Ansible
    }

    fn display_name(&self) -> &'static str {
        "Ansible Inventory"
    }

    fn export(
        &self,
        connections: &[Connection],
        groups: &[ConnectionGroup],
        options: &ExportOptions,
    ) -> ExportOperationResult<ExportResult> {
        let mut result = ExportResult::new();

        // Filter SSH connections and count skipped
        let ssh_connections: Vec<&Connection> = connections
            .iter()
            .filter(|c| {
                if c.protocol == ProtocolType::Ssh {
                    true
                } else {
                    result.increment_skipped();
                    result.add_warning(format!(
                        "Skipped non-SSH connection '{}' (protocol: {})",
                        c.name, c.protocol
                    ));
                    false
                }
            })
            .collect();

        // Prepare filtered groups
        let filtered_groups = if options.include_groups {
            groups.to_vec()
        } else {
            Vec::new()
        };

        let connections_vec: Vec<_> = ssh_connections.iter().copied().cloned().collect();

        // Generate content based on file extension
        let content = if options
            .output_path
            .extension()
            .is_some_and(|ext| ext == "yml" || ext == "yaml")
        {
            Self::export_yaml(&connections_vec, &filtered_groups)
        } else {
            Self::export_ini(&connections_vec, &filtered_groups)
        };

        // Write to file
        super::write_export_file(&options.output_path, &content)?;

        result.exported_count = ssh_connections.len();
        result.add_output_file(options.output_path.clone());

        Ok(result)
    }

    fn export_connection(&self, connection: &Connection) -> ExportOperationResult<String> {
        if connection.protocol != ProtocolType::Ssh {
            return Err(ExportError::UnsupportedProtocol(format!(
                "{}",
                connection.protocol
            )));
        }

        Ok(Self::format_host_entry(connection))
    }

    fn supports_protocol(&self, protocol: &ProtocolType) -> bool {
        *protocol == ProtocolType::Ssh
    }
}

/// A host: its name in the inventory and its connection.
type Host<'a> = (String, &'a Connection);

/// `value` as a YAML string: as it is when YAML reads it back unchanged, quoted when
/// it would read a number, a boolean, a comment or a mapping.
fn yaml_scalar(value: &str) -> String {
    match serde_yaml::from_str(value) {
        Ok(serde_yaml::Value::String(read)) if read == value => value.to_string(),
        _ => format!("\"{}\"", escape_yaml_string(value)),
    }
}

/// Sanitizes a group name for use in Ansible inventory.
///
/// Replaces spaces and special characters with underscores.
fn sanitize_group_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Sanitizes a host name for use in Ansible inventory.
///
/// Replaces spaces with underscores and removes invalid characters.
fn sanitize_host_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn create_ssh_connection(name: &str, host: &str, port: u16) -> Connection {
        Connection::new_ssh(name.to_string(), host.to_string(), port)
    }

    #[test]
    fn test_format_host_entry_simple() {
        let conn = create_ssh_connection("webserver", "webserver", 22);
        let entry = AnsibleExporter::format_host_entry(&conn);
        assert_eq!(entry, "webserver");
    }

    #[test]
    fn test_format_host_entry_with_different_host() {
        let conn = create_ssh_connection("webserver", "192.168.1.100", 22);
        let entry = AnsibleExporter::format_host_entry(&conn);
        assert!(entry.contains("ansible_host=192.168.1.100"));
    }

    #[test]
    fn test_format_host_entry_with_custom_port() {
        let conn = create_ssh_connection("webserver", "webserver", 2222);
        let entry = AnsibleExporter::format_host_entry(&conn);
        assert!(entry.contains("ansible_port=2222"));
    }

    #[test]
    fn test_format_host_entry_with_username() {
        let conn = create_ssh_connection("webserver", "webserver", 22).with_username("admin");
        let entry = AnsibleExporter::format_host_entry(&conn);
        assert!(entry.contains("ansible_user=admin"));
    }

    #[test]
    fn test_format_host_entry_with_key_path() {
        let mut conn = create_ssh_connection("webserver", "webserver", 22);
        if let ProtocolConfig::Ssh(ref mut ssh_config) = conn.protocol_config {
            ssh_config.key_path = Some(PathBuf::from("/home/user/.ssh/id_rsa"));
        }
        let entry = AnsibleExporter::format_host_entry(&conn);
        assert!(entry.contains("ansible_ssh_private_key_file=/home/user/.ssh/id_rsa"));
    }

    #[test]
    fn test_export_ini_simple() {
        let connections = vec![
            create_ssh_connection("web1", "192.168.1.1", 22),
            create_ssh_connection("web2", "192.168.1.2", 22),
        ];
        let output = AnsibleExporter::export_ini(&connections, &[]);
        assert!(output.contains("[ungrouped]"));
        assert!(output.contains("web1"));
        assert!(output.contains("web2"));
    }

    #[test]
    fn test_export_ini_with_groups() {
        let group = ConnectionGroup::new("webservers".to_string());
        let group_id = group.id;

        let connections = vec![
            create_ssh_connection("web1", "192.168.1.1", 22).with_group(group_id),
            create_ssh_connection("web2", "192.168.1.2", 22).with_group(group_id),
        ];

        let output = AnsibleExporter::export_ini(&connections, &[group]);
        assert!(output.contains("[webservers]"));
        assert!(output.contains("web1"));
        assert!(output.contains("web2"));
    }

    #[test]
    fn test_export_yaml_simple() {
        let connections = vec![
            create_ssh_connection("web1", "192.168.1.1", 22),
            create_ssh_connection("web2", "192.168.1.2", 22),
        ];
        let output = AnsibleExporter::export_yaml(&connections, &[]);
        assert!(output.contains("all:"));
        assert!(output.contains("hosts:"));
        assert!(output.contains("web1:"));
        assert!(output.contains("web2:"));
    }

    #[test]
    fn test_export_yaml_with_groups() {
        let group = ConnectionGroup::new("webservers".to_string());
        let group_id = group.id;

        let connections = vec![
            create_ssh_connection("web1", "192.168.1.1", 22).with_group(group_id),
            create_ssh_connection("web2", "192.168.1.2", 22).with_group(group_id),
        ];

        let output = AnsibleExporter::export_yaml(&connections, &[group]);
        assert!(output.contains("children:"));
        assert!(output.contains("webservers:"));
    }

    /// Two folders of one name, two servers of one name, and values a plain writer
    /// breaks: everything must come back from both formats.
    #[test]
    fn every_host_survives_a_round_trip() {
        let mut groups = Vec::new();
        let mut connections = Vec::new();
        for (parent, host) in [("Prod", "10.0.0.1"), ("Lab", "10.0.0.2")] {
            let parent = ConnectionGroup::new(parent.to_string());
            let web = ConnectionGroup::with_parent("Web".to_string(), parent.id);
            let mut conn = create_ssh_connection("srv", host, 22);
            conn.group_id = Some(web.id);
            conn.username = Some("CORP\\ann: 1".to_string());
            if let ProtocolConfig::Ssh(ref mut ssh) = conn.protocol_config {
                ssh.key_path = Some("/keys/my key".into());
            }
            groups.extend([parent, web]);
            connections.push(conn);
        }

        let importer = crate::import::AnsibleInventoryImporter::new();
        let ini = AnsibleExporter::export_ini(&connections, &groups);
        let yaml = AnsibleExporter::export_yaml(&connections, &groups);
        for result in [
            importer.parse_ini_inventory(&ini, "test"),
            importer.parse_yaml_inventory(&yaml, "test"),
        ] {
            assert!(result.errors.is_empty(), "{yaml}");
            let hosts: Vec<&str> = result.connections.iter().map(|c| c.host.as_str()).collect();
            assert_eq!(hosts, ["10.0.0.1", "10.0.0.2"], "{ini}\n{yaml}");
            for conn in &result.connections {
                assert_eq!(conn.username.as_deref(), Some("CORP\\ann: 1"));
                let ProtocolConfig::Ssh(ssh) = &conn.protocol_config else {
                    panic!("Expected SSH config");
                };
                assert_eq!(ssh.key_path, Some("/keys/my key".into()));
            }
        }
    }

    #[test]
    fn test_sanitize_group_name() {
        assert_eq!(sanitize_group_name("web servers"), "web_servers");
        assert_eq!(sanitize_group_name("web-servers"), "web-servers");
        assert_eq!(sanitize_group_name("web_servers"), "web_servers");
        assert_eq!(sanitize_group_name("web@servers!"), "web_servers_");
    }

    #[test]
    fn test_sanitize_host_name() {
        assert_eq!(sanitize_host_name("web server"), "web_server");
        assert_eq!(sanitize_host_name("web.example.com"), "web.example.com");
        assert_eq!(sanitize_host_name("web-server"), "web-server");
    }

    #[test]
    fn test_supports_protocol() {
        let exporter = AnsibleExporter::new();
        assert!(exporter.supports_protocol(&ProtocolType::Ssh));
        assert!(!exporter.supports_protocol(&ProtocolType::Rdp));
        assert!(!exporter.supports_protocol(&ProtocolType::Vnc));
    }
}
