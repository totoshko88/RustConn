//! Ansible inventory importer.
//!
//! Parses Ansible inventory files in INI and YAML formats.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use super::normalize::split_words;
use super::traits::{ImportResult, ImportSource, SkippedEntry, read_import_file};
use crate::error::ImportError;
use crate::models::{Connection, ConnectionGroup, ProtocolConfig, SshConfig};

/// Importer for Ansible inventory files.
///
/// Supports both INI-style and YAML inventory formats.
pub struct AnsibleInventoryImporter {
    /// Custom paths to search for inventory files
    custom_paths: Vec<PathBuf>,
}

impl AnsibleInventoryImporter {
    /// Creates a new Ansible inventory importer with default paths
    #[must_use]
    pub const fn new() -> Self {
        Self {
            custom_paths: Vec::new(),
        }
    }

    /// Creates a new Ansible inventory importer with custom paths
    #[must_use]
    pub const fn with_paths(paths: Vec<PathBuf>) -> Self {
        Self {
            custom_paths: paths,
        }
    }

    /// Parses inventory content (auto-detects format)
    #[must_use]
    pub fn parse_inventory(&self, content: &str, source_path: &str) -> ImportResult {
        // Try YAML first, then INI
        if content.trim().starts_with("---") || content.contains("hosts:") {
            self.parse_yaml_inventory(content, source_path)
        } else {
            self.parse_ini_inventory(content, source_path)
        }
    }

    /// Parses INI-style Ansible inventory
    #[must_use]
    pub fn parse_ini_inventory(&self, content: &str, source_path: &str) -> ImportResult {
        let mut result = ImportResult::new();
        let mut section = Section::Hosts(None);
        let mut group_vars: HashMap<String, Vars> = HashMap::new();
        // Group name to the groups that list it under `:children`.
        let mut parents: HashMap<String, Vec<String>> = HashMap::new();
        // Hosts, imported once the variables of every group are known.
        let mut hosts: Vec<(usize, &str, Option<GroupRef>)> = Vec::new();

        for (line_num, line) in content.lines().enumerate() {
            let line = line.trim();

            // Skip empty lines and comments
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }

            // Check for group header
            if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = if let Some(name) = header.strip_suffix(":vars") {
                    Section::Vars(name.to_string())
                } else if let Some(name) = header.strip_suffix(":children") {
                    Section::Children(name.to_string())
                } else {
                    let group = ConnectionGroup::new(header.to_string());
                    let group_id = group.id;
                    result.add_group(group);
                    Section::Hosts(Some((header.to_string(), group_id)))
                };
                continue;
            }

            match &section {
                Section::Hosts(group) => hosts.push((line_num + 1, line, group.clone())),
                Section::Vars(name) => {
                    if let Some((key, value)) = Self::parse_var_line(line) {
                        group_vars
                            .entry(name.clone())
                            .or_default()
                            .insert(key, value);
                    }
                }
                Section::Children(name) => {
                    if let Some(child) = line.split_whitespace().next() {
                        parents
                            .entry(child.to_string())
                            .or_default()
                            .push(name.clone());
                    }
                }
            }
        }

        for (line_num, line, group) in hosts {
            let inherited =
                Self::inherited_vars(group.as_ref().map(|(n, _)| n), &group_vars, &parents);
            if let Some(connection) = Self::parse_host_line(
                line,
                line_num,
                group.map(|(_, id)| id),
                inherited,
                source_path,
                &mut result,
            ) {
                result.add_connection(connection);
            }
        }

        result
    }

    /// The variables a host gets from its group, the groups above it and `all`. The
    /// nearest group wins, as in Ansible.
    fn inherited_vars(
        group: Option<&String>,
        group_vars: &HashMap<String, Vars>,
        parents: &HashMap<String, Vec<String>>,
    ) -> Vars {
        let mut chain: Vec<&str> = group.map(String::as_str).into_iter().collect();
        let mut next = 0;
        while let Some(name) = chain.get(next) {
            for parent in parents.get(*name).into_iter().flatten() {
                // Also what ends a loop in a broken inventory.
                if !chain.contains(&parent.as_str()) {
                    chain.push(parent);
                }
            }
            next += 1;
        }
        chain.retain(|name| *name != "all");
        chain.push("all");

        let mut vars = Vars::new();
        for (key, value) in chain
            .iter()
            .filter_map(|name| group_vars.get(*name))
            .flatten()
        {
            vars.entry(key.clone()).or_insert_with(|| value.clone());
        }
        vars
    }

    /// Parses a variable assignment line
    fn parse_var_line(line: &str) -> Option<(String, String)> {
        if let Some(eq_pos) = line.find('=') {
            let key = line[..eq_pos].trim().to_string();
            let value = line[eq_pos + 1..].trim();
            let value = ['"', '\'']
                .iter()
                .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
                .unwrap_or(value)
                .to_string();
            if !key.is_empty() {
                return Some((key, value));
            }
        }
        None
    }

    /// Parses a host line from INI inventory
    fn parse_host_line(
        line: &str,
        line_num: usize,
        group_id: Option<Uuid>,
        mut vars: Vars,
        source_path: &str,
        result: &mut ImportResult,
    ) -> Option<Connection> {
        let parts = split_words(line);
        if parts.is_empty() {
            return None;
        }

        let host_pattern = parts[0].as_str();

        // Skip patterns with ranges like web[1:10]
        if host_pattern.contains('[') && host_pattern.contains(':') {
            result.add_skipped(SkippedEntry::with_location(
                host_pattern,
                "Host ranges are not supported",
                format!("{source_path}:{line_num}"),
            ));
            return None;
        }

        // Inline variables override the ones of the groups
        for part in &parts[1..] {
            if let Some((key, value)) = Self::parse_var_line(part) {
                vars.insert(key, value);
            }
        }

        let connection = Self::build_connection(host_pattern, &vars, group_id);

        // Skip if hostname looks like a pattern
        if connection.host.contains('*') || connection.host.contains('?') {
            result.add_skipped(SkippedEntry::with_location(
                host_pattern,
                "Wildcard patterns are not supported",
                format!("{source_path}:{line_num}"),
            ));
            return None;
        }

        Some(connection)
    }

    /// Builds the connection of one host from its variables, the inherited ones
    /// included.
    fn build_connection(name: &str, vars: &Vars, group_id: Option<Uuid>) -> Connection {
        // A template can only be resolved by Ansible.
        let var = |names: [&str; 2]| {
            names
                .iter()
                .find_map(|name| vars.get(*name))
                .filter(|value| !value.is_empty() && !value.contains("{{"))
        };

        let hostname = var(["ansible_host", "ansible_ssh_host"])
            .cloned()
            .unwrap_or_else(|| name.to_string());
        let port = var(["ansible_port", "ansible_ssh_port"])
            .and_then(|p| p.parse().ok())
            .unwrap_or(22);
        let key_path = var(["ansible_ssh_private_key_file", "ansible_private_key_file"])
            .map(|p| PathBuf::from(shellexpand::tilde(p).into_owned()));

        let mut connection = Connection::new(
            name.to_string(),
            hostname,
            port,
            ProtocolConfig::Ssh(SshConfig {
                key_path,
                ..Default::default()
            }),
        );
        connection.username = var(["ansible_user", "ansible_ssh_user"]).cloned();
        connection.group_id = group_id;
        connection
    }

    /// Parses YAML-style Ansible inventory
    #[must_use]
    pub fn parse_yaml_inventory(&self, content: &str, source_path: &str) -> ImportResult {
        let mut result = ImportResult::new();

        // Parse YAML
        let yaml: serde_yaml::Value = match serde_yaml::from_str(content) {
            Ok(v) => v,
            Err(e) => {
                result.add_error(ImportError::ParseError {
                    source_name: "Ansible inventory".to_string(),
                    reason: format!("Failed to parse YAML: {e}"),
                });
                return result;
            }
        };

        // Process top-level groups
        if let serde_yaml::Value::Mapping(map) = yaml {
            // `all` applies to the groups written next to it too.
            let all_vars = yaml_vars(map.get("all").and_then(|all| all.get("vars")), &Vars::new());
            for (group_name, group_value) in map {
                if let serde_yaml::Value::String(name) = group_name {
                    // Skip special keys
                    if name == "all" {
                        // Process 'all' group's children
                        if let serde_yaml::Value::Mapping(all_map) = group_value {
                            let vars = yaml_vars(all_map.get("vars"), &Vars::new());
                            if let Some(serde_yaml::Value::Mapping(children)) =
                                all_map.get("children")
                            {
                                for (child_name, child_value) in children {
                                    if let serde_yaml::Value::String(child_name_str) = child_name {
                                        Self::process_yaml_group(
                                            child_name_str,
                                            child_value,
                                            None,
                                            &vars,
                                            source_path,
                                            &mut result,
                                        );
                                    }
                                }
                            }
                            // Also process hosts directly under 'all'
                            if let Some(hosts) = all_map.get("hosts") {
                                Self::process_yaml_hosts(
                                    hosts,
                                    None,
                                    &vars,
                                    source_path,
                                    &mut result,
                                );
                            }
                        }
                    } else {
                        Self::process_yaml_group(
                            &name,
                            &group_value,
                            None,
                            &all_vars,
                            source_path,
                            &mut result,
                        );
                    }
                }
            }
        }

        result
    }

    /// Processes a YAML group
    fn process_yaml_group(
        name: &str,
        value: &serde_yaml::Value,
        parent_id: Option<Uuid>,
        inherited: &Vars,
        source_path: &str,
        result: &mut ImportResult,
    ) {
        // Create group
        let group = parent_id.map_or_else(
            || ConnectionGroup::new(name.to_string()),
            |parent| ConnectionGroup::with_parent(name.to_string(), parent),
        );
        let group_id = group.id;
        result.add_group(group);

        if let serde_yaml::Value::Mapping(map) = value {
            let vars = yaml_vars(map.get("vars"), inherited);

            // Process hosts
            if let Some(hosts) = map.get("hosts") {
                Self::process_yaml_hosts(hosts, Some(group_id), &vars, source_path, result);
            }

            // Process children groups
            if let Some(serde_yaml::Value::Mapping(children)) = map.get("children") {
                for (child_name, child_value) in children {
                    if let serde_yaml::Value::String(child_name_str) = child_name {
                        Self::process_yaml_group(
                            child_name_str,
                            child_value,
                            Some(group_id),
                            &vars,
                            source_path,
                            result,
                        );
                    }
                }
            }
        }
    }

    /// Processes YAML hosts section
    fn process_yaml_hosts(
        hosts: &serde_yaml::Value,
        group_id: Option<Uuid>,
        inherited: &Vars,
        source_path: &str,
        result: &mut ImportResult,
    ) {
        if let serde_yaml::Value::Mapping(hosts_map) = hosts {
            for (host_name, host_vars) in hosts_map {
                if let serde_yaml::Value::String(name) = host_name {
                    // Skip patterns
                    if name.contains('*') || name.contains('?') || name.contains('[') {
                        result.add_skipped(SkippedEntry::with_location(
                            name,
                            "Patterns are not supported",
                            source_path,
                        ));
                        continue;
                    }

                    if !matches!(
                        host_vars,
                        serde_yaml::Value::Mapping(_) | serde_yaml::Value::Null
                    ) {
                        continue;
                    }
                    let vars = yaml_vars(Some(host_vars), inherited);
                    result.add_connection(Self::build_connection(name, &vars, group_id));
                }
            }
        }
    }
}

/// Variables of a host or a group, by name.
type Vars = HashMap<String, String>;

/// A group of the inventory: its name and the id of the group made for it.
type GroupRef = (String, Uuid);

/// The section of an INI inventory a line belongs to.
enum Section {
    /// Hosts, in a group or before the first one.
    Hosts(Option<GroupRef>),
    /// `[group:vars]`
    Vars(String),
    /// `[group:children]`: names of groups, not hosts.
    Children(String),
}

/// `inherited`, overridden by the variables of a YAML mapping.
fn yaml_vars(vars: Option<&serde_yaml::Value>, inherited: &Vars) -> Vars {
    let mut merged = inherited.clone();
    if let Some(serde_yaml::Value::Mapping(vars)) = vars {
        for (key, value) in vars {
            let value = match value {
                serde_yaml::Value::String(text) => text.clone(),
                serde_yaml::Value::Number(number) => number.to_string(),
                _ => continue,
            };
            if let Some(key) = key.as_str() {
                merged.insert(key.to_string(), value);
            }
        }
    }
    merged
}

impl Default for AnsibleInventoryImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl ImportSource for AnsibleInventoryImporter {
    fn source_id(&self) -> &'static str {
        "ansible"
    }

    fn display_name(&self) -> &'static str {
        "Ansible Inventory"
    }

    fn is_available(&self) -> bool {
        // Ansible inventory can be anywhere, so we just check common locations
        self.default_paths().iter().any(|p| p.exists())
    }

    fn default_paths(&self) -> Vec<PathBuf> {
        if !self.custom_paths.is_empty() {
            return self.custom_paths.clone();
        }

        let mut paths = Vec::new();

        // Check common inventory locations
        let common_paths = [
            "/etc/ansible/hosts",
            "inventory",
            "inventory.yml",
            "inventory.yaml",
            "inventory.ini",
            "hosts",
            "hosts.yml",
            "hosts.yaml",
        ];

        for path_str in &common_paths {
            let path = PathBuf::from(path_str);
            if path.exists() {
                paths.push(path);
            }
        }

        // Check home directory
        if let Some(home) = dirs::home_dir() {
            let ansible_dir = home.join(".ansible");
            if ansible_dir.is_dir() {
                for name in ["hosts", "inventory", "inventory.yml"] {
                    let path = ansible_dir.join(name);
                    if path.exists() {
                        paths.push(path);
                    }
                }
            }
        }

        paths
    }

    fn import(&self) -> Result<ImportResult, ImportError> {
        let paths = self.default_paths();

        if paths.is_empty() {
            return Err(ImportError::FileNotFound(PathBuf::from("inventory")));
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
        let content = read_import_file(path, "Ansible inventory")?;

        Ok(self.parse_inventory(&content, &path.display().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ini_simple() {
        let importer = AnsibleInventoryImporter::new();
        let content = r"
[webservers]
web1.example.com
web2.example.com ansible_host=192.168.1.2 ansible_port=2222

[dbservers]
db1.example.com ansible_user=postgres
";

        let result = importer.parse_ini_inventory(content, "test");
        assert_eq!(result.groups.len(), 2);
        assert_eq!(result.connections.len(), 3);

        // Check web2 has custom host and port
        let web2 = result
            .connections
            .iter()
            .find(|c| c.name == "web2.example.com")
            .unwrap();
        assert_eq!(web2.host, "192.168.1.2");
        assert_eq!(web2.port, 2222);

        // Check db1 has username
        let db1 = result
            .connections
            .iter()
            .find(|c| c.name == "db1.example.com")
            .unwrap();
        assert_eq!(db1.username, Some("postgres".to_string()));
    }

    #[test]
    fn test_parse_yaml_simple() {
        let importer = AnsibleInventoryImporter::new();
        let content = r"
all:
  children:
    webservers:
      hosts:
        web1.example.com:
          ansible_host: 192.168.1.1
        web2.example.com:
          ansible_host: 192.168.1.2
          ansible_port: 2222
    dbservers:
      hosts:
        db1.example.com:
          ansible_user: postgres
";

        let result = importer.parse_yaml_inventory(content, "test");
        assert_eq!(result.groups.len(), 2);
        assert_eq!(result.connections.len(), 3);
    }

    type Summary = (String, String, u16, Option<String>);

    fn summary(result: &ImportResult) -> Vec<Summary> {
        result
            .connections
            .iter()
            .map(|c| (c.name.clone(), c.host.clone(), c.port, c.username.clone()))
            .collect()
    }

    fn host(name: &str, host: &str, port: u16, user: &str) -> Summary {
        (
            name.to_string(),
            host.to_string(),
            port,
            Some(user.to_string()),
        )
    }

    /// The nearest definition wins, wherever the sections stand, and the names under
    /// `:children` are groups, not hosts.
    #[test]
    fn ini_hosts_inherit_group_variables() {
        let result = AnsibleInventoryImporter::new().parse_ini_inventory(
            r#"
[web]
web1
web2 ansible_user=ann

[db]
db1 ansible_host="10.0.0.9"

[prod:children]
web

[web:children]
prod

[prod:vars]
ansible_port=2222
ansible_user=prod

[web:vars]
ansible_user=deploy

[all:vars]
ansible_user=root
ansible_port={{ port }}
"#,
            "test",
        );
        assert_eq!(
            summary(&result),
            [
                host("web1", "web1", 2222, "deploy"),
                host("web2", "web2", 2222, "ann"),
                host("db1", "10.0.0.9", 22, "root"),
            ]
        );
    }

    #[test]
    fn yaml_hosts_inherit_group_variables() {
        let result = AnsibleInventoryImporter::new().parse_yaml_inventory(
            r#"
all:
  vars:
    ansible_user: root
  children:
    prod:
      vars:
        ansible_port: 2222
      children:
        web:
          vars:
            ansible_user: deploy
          hosts:
            web1:
            web2:
              ansible_user: ann
              ansible_port: "2200"
    lab:
      hosts:
        lab1:
          ansible_port: 67758
"#,
            "test",
        );
        assert_eq!(
            summary(&result),
            [
                host("web1", "web1", 2222, "deploy"),
                host("web2", "web2", 2200, "ann"),
                // Not a port: 67758 must not become 2222 by losing its high bits.
                host("lab1", "lab1", 22, "root"),
            ]
        );
    }

    #[test]
    fn test_skip_host_ranges() {
        let importer = AnsibleInventoryImporter::new();
        let content = r"
[webservers]
web[1:10].example.com
";

        let result = importer.parse_ini_inventory(content, "test");
        assert_eq!(result.connections.len(), 0);
        assert_eq!(result.skipped.len(), 1);
    }

    #[test]
    fn test_auto_detect_format() {
        let importer = AnsibleInventoryImporter::new();

        // INI format
        let ini_content = "[servers]\nserver1";
        let result = importer.parse_inventory(ini_content, "test");
        assert_eq!(result.connections.len(), 1);

        // YAML format
        let yaml_content = "---\nall:\n  hosts:\n    server1:";
        let result = importer.parse_inventory(yaml_content, "test");
        assert_eq!(result.connections.len(), 1);
    }
}
