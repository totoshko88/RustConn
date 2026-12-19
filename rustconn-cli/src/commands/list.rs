//! List connections command.

use std::fmt::Write as _;
use std::path::Path;

use rustconn_core::models::{Connection, ConnectionGroup, SshAuthMethod};

use crate::cli::OutputFormat;
use crate::error::CliError;
use crate::format::escape_csv_field;
use crate::util::create_config_manager;

/// List connections command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when connections, groups, or tags cannot be loaded
pub(super) fn cmd_list(
    config_path: Option<&Path>,
    format: OutputFormat,
    protocol: Option<&str>,
    group: Option<&str>,
    recursive: bool,
    tag: Option<&str>,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;

    let filtered = filter_connections(&connections, &groups, protocol, group, recursive, tag)?;

    match format {
        OutputFormat::Table => print_table(&filtered),
        OutputFormat::Json => print_json(&filtered)?,
        OutputFormat::Csv => print_csv(&filtered),
    }

    Ok(())
}

/// The connections `list` shows: those of `protocol`, of the group named
/// `group` (with `recursive` its sub-groups too) and carrying `tag`, each
/// filter left out when it is `None`. The MCP `list_connections` tool selects
/// the same way.
///
/// # Errors
///
/// Returns [`CliError::Group`] when no group is called `group`.
pub(super) fn filter_connections<'a>(
    connections: &'a [Connection],
    groups: &[ConnectionGroup],
    protocol: Option<&str>,
    group: Option<&str>,
    recursive: bool,
    tag: Option<&str>,
) -> Result<Vec<&'a Connection>, CliError> {
    // The groups the filter selects, if a group filter is specified
    let group_ids: Option<Vec<uuid::Uuid>> = group
        .map(|group_filter| {
            find_group_id(groups, group_filter)
                .map(|id| selected_group_ids(id, groups, recursive))
                .ok_or_else(|| CliError::Group(format!("Group not found: {group_filter}")))
        })
        .transpose()?;

    // Filter connections
    let filtered: Vec<&Connection> = connections
        .iter()
        .filter(|c| {
            // Filter by protocol
            if let Some(proto_filter) = protocol
                && c.protocol.as_str() != proto_filter.to_lowercase()
            {
                return false;
            }

            // Filter by group
            if let Some(ids) = &group_ids
                && !c.group_id.is_some_and(|gid| ids.contains(&gid))
            {
                return false;
            }

            // Filter by tag
            if let Some(tag_filter) = tag {
                let tag_lower = tag_filter.to_lowercase();
                if !c.tags.iter().any(|t| t.to_lowercase() == tag_lower) {
                    return false;
                }
            }

            true
        })
        .collect();
    Ok(filtered)
}

/// The group `--group NAME` selects: the first whose name matches
/// case-insensitively. Its connections are those whose `group_id` is this id,
/// and with `--recursive` those of its sub-groups too (see
/// [`selected_group_ids`]). `test --group` selects the same way.
pub(super) fn find_group_id(groups: &[ConnectionGroup], name: &str) -> Option<uuid::Uuid> {
    let group_lower = name.to_lowercase();
    groups
        .iter()
        .find(|g| g.name.to_lowercase() == group_lower)
        .map(|g| g.id)
}

/// The groups whose connections `--group` selects: `id` alone, or with
/// `recursive` `id` and every group below it, the tree "Connect All" opens.
pub(super) fn selected_group_ids(
    id: uuid::Uuid,
    groups: &[ConnectionGroup],
    recursive: bool,
) -> Vec<uuid::Uuid> {
    if recursive {
        rustconn_core::collect_descendant_group_ids(id, groups)
    } else {
        vec![id]
    }
}

/// Print connections as a formatted table
fn print_table(connections: &[&Connection]) {
    let output = format_table(connections);
    // Use pager for long output
    let _ = crate::util::output_with_pager(&output);
}

/// Format connections as a table string
#[must_use]
pub(super) fn format_table(connections: &[&Connection]) -> String {
    if connections.is_empty() {
        return "No connections found.".to_string();
    }

    let mut output = String::new();

    // Calculate column widths
    let name_width = connections
        .iter()
        .map(|c| c.name.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let host_width = connections
        .iter()
        .map(|c| c.host.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let protocol_width = 8;
    let port_width = 5;

    // Print header
    let _ = writeln!(
        output,
        "{:<name_width$}  {:<host_width$}  \
         {:<port_width$}  {:<protocol_width$}",
        "NAME", "HOST", "PORT", "PROTOCOL"
    );
    let _ = writeln!(
        output,
        "{:-<name_width$}  {:-<host_width$}  \
         {:-<port_width$}  {:-<protocol_width$}",
        "", "", "", ""
    );

    // Print rows
    for conn in connections {
        let _ = writeln!(
            output,
            "{:<name_width$}  {:<host_width$}  \
             {:<port_width$}  {:<protocol_width$}",
            conn.name,
            conn.host,
            crate::util::display_port(conn),
            conn.protocol
        );
    }

    output.trim_end().to_string()
}

/// Print connections as JSON
fn print_json(connections: &[&Connection]) -> Result<(), CliError> {
    let json = format_json(connections)?;
    println!("{json}");
    Ok(())
}

/// Format connections as JSON string
///
/// # Errors
///
/// Returns `CliError::Config` if JSON serialization fails.
pub(super) fn format_json(connections: &[&Connection]) -> Result<String, CliError> {
    let output: Vec<ConnectionOutput> = connections.iter().map(|c| (*c).into()).collect();
    serde_json::to_string_pretty(&output)
        .map_err(|e| CliError::Config(format!("Failed to serialize to JSON: {e}")))
}

/// Print connections as CSV
fn print_csv(connections: &[&Connection]) {
    println!("{}", format_csv(connections));
}

/// Format connections as CSV string
#[must_use]
pub(super) fn format_csv(connections: &[&Connection]) -> String {
    let mut output = String::new();

    // Print header
    output.push_str("name,host,port,protocol\n");

    // Print rows
    for conn in connections {
        let name = escape_csv_field(&conn.name);
        let host = escape_csv_field(&conn.host);
        let _ = writeln!(
            output,
            "{},{},{},{}",
            name,
            host,
            crate::util::display_port(conn),
            conn.protocol.as_str()
        );
    }

    output.trim_end().to_string()
}

/// Simplified connection output for CLI
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct ConnectionOutput {
    pub id: String,
    pub name: String,
    pub host: String,
    /// `null` for a connection without a port of its own (Zero Trust).
    pub port: Option<u16>,
    pub protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_connected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baud_rate: Option<String>,
}

impl From<&Connection> for ConnectionOutput {
    fn from(conn: &Connection) -> Self {
        let auth_method =
            if let rustconn_core::models::ProtocolConfig::Ssh(ref cfg) = conn.protocol_config {
                let s = match cfg.auth_method {
                    SshAuthMethod::Password => "password",
                    SshAuthMethod::PublicKey => "publickey",
                    SshAuthMethod::KeyboardInteractive => "keyboard-interactive",
                    SshAuthMethod::Agent => "agent",
                    SshAuthMethod::SecurityKey => "security-key",
                };
                Some(s.to_string())
            } else {
                None
            };

        let (device, baud_rate) =
            if let rustconn_core::models::ProtocolConfig::Serial(ref cfg) = conn.protocol_config {
                (
                    Some(cfg.device.clone()),
                    Some(cfg.baud_rate.display_name().to_string()),
                )
            } else {
                (None, None)
            };

        Self {
            id: conn.id.to_string(),
            name: conn.name.clone(),
            host: conn.host.clone(),
            port: crate::util::effective_port(conn),
            protocol: conn.protocol.as_str().to_string(),
            username: conn.username.clone(),
            description: conn.description.clone(),
            group_id: conn.group_id.map(|id| id.to_string()),
            tags: conn.tags.clone(),
            icon: conn.icon.clone(),
            last_connected: conn.last_connected.map(|t| t.to_rfc3339()),
            auth_method,
            device,
            baud_rate,
        }
    }
}

#[cfg(test)]
mod schema_tests {
    use rustconn_core::models::Connection;

    use super::format_json;

    /// The documented `list --format json` schema (docs/CLI_REFERENCE.md,
    /// "JSON schema"): an array of objects with `id`, `name`, `host`, `port`
    /// and `protocol` always, and the optional keys only when they have a value.
    #[test]
    fn list_json_has_the_documented_keys() {
        let mut conn = Connection::new_ssh("web1".into(), "192.0.2.5".into(), 22);
        let bare = format_json(&[&conn]).expect("json");
        let bare: serde_json::Value = serde_json::from_str(&bare).expect("valid JSON");
        let object = bare[0].as_object().expect("an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["auth_method", "host", "id", "name", "port", "protocol"]
        );
        assert_eq!(object["port"], 22);
        assert_eq!(object["protocol"], "ssh");

        conn.username = Some("deploy".into());
        conn.tags = vec!["a".into()];
        conn.description = Some("d".into());
        let full = format_json(&[&conn]).expect("json");
        let full: serde_json::Value = serde_json::from_str(&full).expect("valid JSON");
        let mut keys: Vec<&str> = full[0]
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "auth_method",
                "description",
                "host",
                "id",
                "name",
                "port",
                "protocol",
                "tags",
                "username"
            ]
        );
    }

    #[test]
    fn an_empty_list_is_an_empty_array() {
        assert_eq!(format_json(&[]).expect("json"), "[]");
    }
}
