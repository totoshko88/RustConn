//! SSH config file importer.
//!
//! Parses ~/.ssh/config and ~/.ssh/config.d/* files to import SSH connections.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use tracing::{debug, info_span};
use uuid::Uuid;

use super::traits::{ImportResult, ImportSource, SkippedEntry, read_import_file};
use crate::error::ImportError;
use crate::models::{Connection, ProtocolConfig, SshAuthMethod, SshConfig, SshKeySource};
use crate::tracing::span_names;

/// Maximum `Include` recursion depth. Matches OpenSSH's own limit and guards
/// against include cycles (a glob that matches its own file).
const MAX_INCLUDE_DEPTH: u8 = 16;

/// Importer for SSH config files.
///
/// Parses standard OpenSSH configuration files and extracts connection
/// information including Host, `HostName`, Port, User, `IdentityFile`, and `ProxyJump`.
pub struct SshConfigImporter {
    /// Custom paths to search for SSH config files
    custom_paths: Vec<PathBuf>,
}

impl SshConfigImporter {
    /// Creates a new SSH config importer with default paths
    #[must_use]
    pub const fn new() -> Self {
        Self {
            custom_paths: Vec::new(),
        }
    }

    /// Creates a new SSH config importer with custom paths
    #[must_use]
    pub const fn with_paths(paths: Vec<PathBuf>) -> Self {
        Self {
            custom_paths: paths,
        }
    }

    /// Parses SSH config content and returns an import result.
    ///
    /// `Include` directives are expanded (glob patterns supported; relative
    /// paths resolve against `~/.ssh`, matching OpenSSH), and each physical
    /// file is parsed at most once.
    #[must_use]
    pub fn parse_config(&self, content: &str, source_path: &str) -> ImportResult {
        let mut result = ImportResult::new();
        let mut visited = HashSet::new();
        let base_dir = Self::user_ssh_dir();
        self.parse_into(
            content,
            source_path,
            &base_dir,
            0,
            &mut visited,
            &mut result,
        );
        Self::link_jump_hosts(&mut result);
        result
    }

    /// Points a `ProxyJump` that names another imported `Host` at that
    /// connection (`jump_host_id`), so the editor shows the jump host in
    /// **Connect via another SSH connection** instead of as free text.
    ///
    /// Only a single hop that is exactly one imported alias is linked:
    /// `user@host`, `host:port`, a chain (`a,b`) or a name not imported in
    /// the same run stays the free-text `ProxyJump` that `ssh -J` resolves.
    fn link_jump_hosts(result: &mut ImportResult) {
        let by_alias: HashMap<String, Uuid> = result
            .connections
            .iter()
            .flat_map(|conn| {
                conn.name
                    .split_whitespace()
                    .map(move |alias| (alias.to_string(), conn.id))
            })
            .collect();
        for conn in &mut result.connections {
            let own_id = conn.id;
            let ProtocolConfig::Ssh(cfg) = &mut conn.protocol_config else {
                continue;
            };
            let Some(jump) = cfg.proxy_jump.as_deref().map(str::trim) else {
                continue;
            };
            if jump.contains([',', '@', ':']) || cfg.jump_host_id.is_some() {
                continue;
            }
            if let Some(&id) = by_alias.get(jump)
                && id != own_id
            {
                cfg.jump_host_id = Some(id);
                cfg.proxy_jump = None;
            }
        }
    }

    /// The directory relative `Include` paths resolve against (`~/.ssh`).
    fn user_ssh_dir() -> PathBuf {
        dirs::home_dir().map_or_else(|| PathBuf::from("."), |home| home.join(".ssh"))
    }

    /// Parses config `content` into `result`, recursing into `Include` files.
    ///
    /// `visited` holds canonical paths already parsed so that a file reachable
    /// via several `Include`s (or also enumerated in `config.d`) is parsed once.
    fn parse_into(
        &self,
        content: &str,
        source_path: &str,
        base_dir: &Path,
        depth: u8,
        visited: &mut HashSet<PathBuf>,
        result: &mut ImportResult,
    ) {
        // Host blocks, imported once the file is read: a `Host *` at its end, where
        // ssh_config(5) says to put the defaults, applies to every host before it.
        let mut hosts: Vec<(Vec<String>, HashMap<String, String>)> = Vec::new();
        // Defaults for every host: `Host *`, `Match all` and what precedes the
        // first block.
        let mut defaults: HashMap<String, String> = HashMap::new();
        let mut block = Block::Defaults;

        for (line_num, line) in content.lines().enumerate() {
            let line = line.trim();

            // Skip empty lines and comments
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            // Parse key-value pair
            let Some((key, value)) = Self::parse_line(line) else {
                result.add_skipped(SkippedEntry::with_location(
                    format!("line {}", line_num + 1),
                    "Invalid syntax",
                    source_path,
                ));
                continue;
            };

            let key_lower = key.to_lowercase();

            // `Include` is processed at the point it appears, regardless of
            // whether it sits at top level or inside a Host block. Note: an
            // Include nested inside a Host block does not inherit that host's
            // accumulated options — included Host blocks are imported on their
            // own, which is the dominant real-world usage.
            if key_lower == "include" {
                self.process_include(value, base_dir, depth, source_path, visited, result);
                continue;
            }

            let words = split_words(value);
            if key_lower == "host" {
                block = if words == ["*"] {
                    Block::Defaults
                } else {
                    hosts.push((words, HashMap::new()));
                    Block::Host
                };
                continue;
            }
            if key_lower == "match" {
                block = if words.len() == 1 && words[0].eq_ignore_ascii_case("all") {
                    Block::Defaults
                } else {
                    result.add_skipped(SkippedEntry::with_location(
                        format!("Match {value}"),
                        "Match blocks are not imported",
                        source_path,
                    ));
                    Block::Skipped
                };
                continue;
            }

            let options = match block {
                Block::Defaults => &mut defaults,
                Block::Host => match hosts.last_mut() {
                    Some((_, options)) => options,
                    None => continue,
                },
                Block::Skipped => continue,
            };
            // ssh passes the rest of the line to the shell, quotes included.
            let value = if key_lower == "proxycommand" {
                value.to_string()
            } else {
                words.join(" ")
            };
            // The first value of an option is the one ssh uses.
            if !value.is_empty() {
                options.entry(key_lower).or_insert(value);
            }
        }

        for (patterns, options) in hosts {
            let merged = Self::merge_with_defaults(&options, &defaults);
            self.process_host_block(&patterns, &merged, source_path, result);
        }
    }

    /// Expands an `Include` pattern and parses each matched file once.
    fn process_include(
        &self,
        pattern: &str,
        base_dir: &Path,
        depth: u8,
        source_path: &str,
        visited: &mut HashSet<PathBuf>,
        result: &mut ImportResult,
    ) {
        if depth >= MAX_INCLUDE_DEPTH {
            result.add_skipped(SkippedEntry::with_location(
                format!("Include {pattern}"),
                "Maximum Include depth exceeded",
                source_path,
            ));
            return;
        }

        for path in Self::expand_include(pattern, base_dir) {
            // Canonicalize so the same file reached via different patterns is
            // parsed once; fall back to the raw path if it cannot be resolved.
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            if !visited.insert(canonical) {
                continue;
            }
            match read_import_file(&path, "SSH config") {
                Ok(content) => self.parse_into(
                    &content,
                    &path.display().to_string(),
                    base_dir,
                    depth + 1,
                    visited,
                    result,
                ),
                Err(e) => result.add_error(e),
            }
        }
    }

    /// Resolves an `Include` pattern (possibly several whitespace-separated
    /// globs) to a sorted list of existing files.
    fn expand_include(pattern: &str, base_dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for token in split_words(pattern) {
            let expanded = shellexpand::tilde(&token).into_owned();
            let full = if Path::new(&expanded).is_absolute() {
                expanded
            } else {
                base_dir.join(&expanded).to_string_lossy().into_owned()
            };
            if let Ok(paths) = glob::glob(&full) {
                let mut matched: Vec<PathBuf> = paths.flatten().filter(|p| p.is_file()).collect();
                matched.sort();
                out.extend(matched);
            }
        }
        out
    }

    /// Merges host-specific options with global `Host *` defaults.
    /// Host-specific values take priority over defaults.
    fn merge_with_defaults(
        host_options: &HashMap<String, String>,
        defaults: &HashMap<String, String>,
    ) -> HashMap<String, String> {
        if defaults.is_empty() {
            return host_options.clone();
        }
        let mut merged = defaults.clone();
        for (k, v) in host_options {
            merged.insert(k.clone(), v.clone());
        }
        merged
    }

    /// Parses a single line into key-value pair.
    ///
    /// The keyword ends at the first space or `=`, as in `Port 22`, `Port=22` and
    /// `Port = 22`; a later `=` belongs to the value.
    fn parse_line(line: &str) -> Option<(&str, &str)> {
        let (key, rest) = line.split_at(line.find(|c: char| c.is_whitespace() || c == '=')?);
        let rest = rest.trim_start();
        let value = rest.strip_prefix('=').unwrap_or(rest).trim();
        (!key.is_empty() && !value.is_empty()).then_some((key, value))
    }

    /// Imports one `Host` block.
    ///
    /// Several aliases of one `HostName` are one connection. Without a `HostName`,
    /// or with `%h` in it, each alias is a server of its own.
    fn process_host_block(
        &self,
        patterns: &[String],
        options: &HashMap<String, String>,
        source_path: &str,
        result: &mut ImportResult,
    ) {
        let hostname = options.get("hostname");
        if patterns.len() > 1 && hostname.is_none_or(|name| name.contains("%h")) {
            for pattern in patterns {
                self.process_host_entry(pattern, options, source_path, result);
            }
        } else {
            self.process_host_entry(&patterns.join(" "), options, source_path, result);
        }
    }

    /// Processes a host entry and adds it to the result
    fn process_host_entry(
        &self,
        host_pattern: &str,
        options: &HashMap<String, String>,
        source_path: &str,
        result: &mut ImportResult,
    ) {
        // Skip wildcard patterns and special entries
        if host_pattern.contains('*') || host_pattern.contains('?') || host_pattern == "*" {
            result.add_skipped(SkippedEntry::with_location(
                host_pattern,
                "Wildcard patterns are not imported",
                source_path,
            ));
            return;
        }

        // Get the actual hostname (HostName option or use the Host pattern)
        let hostname = options.get("hostname").map_or_else(
            || host_pattern.to_string(),
            |name| name.replace("%h", host_pattern),
        );

        // Skip if hostname is empty or a pattern
        if hostname.is_empty() || hostname.contains('*') {
            result.add_skipped(SkippedEntry::with_location(
                host_pattern,
                "No valid hostname",
                source_path,
            ));
            return;
        }

        // Parse port
        let port = options
            .get("port")
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(22);

        // Auth method and key path. Without an `IdentityFile`, ssh tries the
        // agent and the default keys (and then asks for a password in the
        // terminal), which is RustConn's public key with the default key
        // source. Password auth with no password source is not a state the
        // editor lets you save, so it is not what an import produces.
        let key_path = options
            .get("identityfile")
            .map(|identity_file| PathBuf::from(shellexpand::tilde(identity_file).into_owned()));
        let auth_method = SshAuthMethod::PublicKey;

        // Check for IdentitiesOnly option
        let identities_only = options
            .get("identitiesonly")
            .is_some_and(|v| v.to_lowercase() == "yes");

        // Check for ForwardAgent option
        let agent_forwarding = options
            .get("forwardagent")
            .is_some_and(|v| v.to_lowercase() == "yes");

        // Check for X11 forwarding option
        let x11_forwarding = options
            .get("forwardx11")
            .is_some_and(|v| v.to_lowercase() == "yes");

        // Check for compression option (also stored in custom_options for CLI args)
        let compression = options
            .get("compression")
            .is_some_and(|v| v.to_lowercase() == "yes");

        // Build SSH config
        let ssh_config = SshConfig {
            auth_method,
            key_path,
            key_source: SshKeySource::Default,
            agent_key_fingerprint: None,
            identities_only,
            jump_host_id: None,
            proxy_jump: options.get("proxyjump").cloned(),
            proxy_command: options.get("proxycommand").cloned(),
            pkcs11_provider: options.get("pkcs11provider").cloned(),
            use_control_master: options
                .get("controlmaster")
                .is_some_and(|v| v.to_lowercase() == "auto" || v.to_lowercase() == "yes"),
            agent_forwarding,
            x11_forwarding,
            compression,
            custom_options: self.extract_recognized_options(options),
            startup_command: None,
            port_forwards: Vec::new(),
            waypipe: false,
            ssh_agent_socket: None,
            keep_alive_interval: options
                .get("serveraliveinterval")
                .and_then(|v| v.parse::<u32>().ok()),
            keep_alive_count_max: options
                .get("serveralivecountmax")
                .and_then(|v| v.parse::<u32>().ok()),
            verbose: false,
            mptcp: false,
            remote_path: None,
            // Nothing in ssh_config(5) describes what Backspace/Delete send.
            ..Default::default()
        };

        // Create connection
        let mut connection = Connection::new(
            host_pattern.to_string(),
            hostname,
            port,
            ProtocolConfig::Ssh(ssh_config),
        );

        // Set username if specified
        if let Some(user) = options.get("user") {
            connection.username = Some(user.clone());
        }

        result.add_connection(connection);
    }
    /// Extracts recognized SSH options as custom_options for the connection
    #[expect(
        clippy::unused_self,
        reason = "method is part of a uniform helper API where most operations need &self; keeping &self preserves the consistent signature"
    )]
    fn extract_recognized_options(
        &self,
        options: &HashMap<String, String>,
    ) -> HashMap<String, String> {
        // Keys that are mapped to dedicated SshConfig fields and should NOT
        // be duplicated in custom_options:
        //   - serveraliveinterval → keep_alive_interval
        //   - serveralivecountmax → keep_alive_count_max
        //   - compression → compression (bool field)
        let dedicated_field_keys = ["serveraliveinterval", "serveralivecountmax", "compression"];

        let recognized_keys = [
            "serveraliveinterval",
            "serveralivecountmax",
            "compression",
            "tcpkeepalive",
            "stricthostkeychecking",
            "userknownhostsfile",
            "loglevel",
            "connecttimeout",
            "connectionattempts",
        ];

        options
            .iter()
            .filter(|(k, _)| recognized_keys.contains(&k.as_str()))
            .filter(|(k, _)| !dedicated_field_keys.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Reads and parses a single SSH config file
    fn import_file(&self, path: &Path) -> Result<ImportResult, ImportError> {
        let mut result = ImportResult::new();
        let mut visited = HashSet::new();
        self.import_file_into(path, &mut visited, &mut result)?;
        Self::link_jump_hosts(&mut result);
        Ok(result)
    }

    /// Reads `path` and parses it into `result`, skipping files already in
    /// `visited` and recording the file as visited.
    fn import_file_into(
        &self,
        path: &Path,
        visited: &mut HashSet<PathBuf>,
        result: &mut ImportResult,
    ) -> Result<(), ImportError> {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if !visited.insert(canonical) {
            return Ok(());
        }
        let content = read_import_file(path, "SSH config")?;
        let base_dir = Self::user_ssh_dir();
        self.parse_into(
            &content,
            &path.display().to_string(),
            &base_dir,
            0,
            visited,
            result,
        );
        Ok(())
    }
}

/// The block of the config file a line belongs to.
enum Block {
    /// Options for every host.
    Defaults,
    /// The last `Host` block read.
    Host,
    /// A `Match` block, whose conditions an import cannot check.
    Skipped,
}

/// Splits an option value into its words, as ssh does: quotes group a word and are
/// removed, a backslash escapes a quote or a backslash, and a `#` at the start of a
/// word begins a comment.
fn split_words(value: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(escaped) = chars.next_if(|next| matches!(next, '"' | '\'' | '\\'))
        {
            word.get_or_insert_default().push(escaped);
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '"' | '\'') {
            quote = Some(c);
            word.get_or_insert_default();
        } else if quote.is_none() && c.is_whitespace() {
            words.extend(word.take());
        } else if quote.is_none() && c == '#' && word.is_none() {
            break;
        } else {
            word.get_or_insert_default().push(c);
        }
    }
    words.extend(word);
    words
}

impl Default for SshConfigImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl ImportSource for SshConfigImporter {
    fn source_id(&self) -> &'static str {
        "ssh_config"
    }

    fn display_name(&self) -> &'static str {
        "SSH Config"
    }

    fn is_available(&self) -> bool {
        self.default_paths().iter().any(|p| p.exists())
    }

    fn default_paths(&self) -> Vec<PathBuf> {
        if !self.custom_paths.is_empty() {
            return self.custom_paths.clone();
        }

        let mut paths = Vec::new();

        // Candidate `~/.ssh` roots. Normally just `dirs::home_dir()`, but inside
        // a Flatpak sandbox `$HOME` points at the per-app sandbox home while the
        // host `~/.ssh` (granted via `--filesystem=home/.ssh:ro`) lives at the
        // real host home. Probing both fixes the default import silently
        // yielding zero entries under Flatpak (issue #368).
        let mut ssh_roots: Vec<PathBuf> = Vec::new();
        if let Some(home) = dirs::home_dir() {
            ssh_roots.push(home.join(".ssh"));
        }
        if let Some(host_home) = crate::flatpak::host_home_dir() {
            let host_ssh = host_home.join(".ssh");
            if !ssh_roots.contains(&host_ssh) {
                ssh_roots.push(host_ssh);
            }
        }

        for ssh_dir in &ssh_roots {
            let config_path = ssh_dir.join("config");
            if config_path.exists() && !paths.contains(&config_path) {
                paths.push(config_path);
            }

            let config_d = ssh_dir.join("config.d");
            if config_d.is_dir()
                && let Ok(entries) = fs::read_dir(&config_d)
            {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() && !paths.contains(&path) {
                        paths.push(path);
                    }
                }
            }
        }

        paths
    }

    fn import(&self) -> Result<ImportResult, ImportError> {
        let _span = info_span!(span_names::IMPORT_EXECUTE, format = "ssh_config").entered();

        let paths = self.default_paths();

        if paths.is_empty() {
            return Err(ImportError::FileNotFound(PathBuf::from("~/.ssh/config")));
        }

        debug!(path_count = paths.len(), "Importing from SSH config files");

        let mut combined_result = ImportResult::new();
        // Shared across all default paths so a file pulled in by `Include` is
        // not also imported a second time when enumerated directly (e.g.
        // `config.d/*` that the main config also includes).
        let mut visited = HashSet::new();

        for path in paths {
            if let Err(e) = self.import_file_into(&path, &mut visited, &mut combined_result) {
                combined_result.add_error(e);
            }
        }

        Self::link_jump_hosts(&mut combined_result);

        debug!(
            imported = combined_result.connections.len(),
            skipped = combined_result.skipped.len(),
            "SSH config import completed"
        );

        Ok(combined_result)
    }

    fn import_from_path(&self, path: &Path) -> Result<ImportResult, ImportError> {
        let _span = info_span!(
            span_names::IMPORT_EXECUTE,
            format = "ssh_config",
            path = %path.display()
        )
        .entered();

        if !path.exists() {
            return Err(ImportError::FileNotFound(path.to_path_buf()));
        }

        self.import_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_host() {
        let importer = SshConfigImporter::new();
        let config = r"
Host myserver
    HostName 192.168.1.100
    User admin
    Port 2222
";

        let result = importer.parse_config(config, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        assert_eq!(conn.name, "myserver");
        assert_eq!(conn.host, "192.168.1.100");
        assert_eq!(conn.port, 2222);
        assert_eq!(conn.username, Some("admin".to_string()));
    }

    #[test]
    fn test_parse_with_identity_file() {
        let importer = SshConfigImporter::new();
        let config = r"
Host secure-server
    HostName secure.example.com
    User deploy
    IdentityFile ~/.ssh/id_ed25519
";

        let result = importer.parse_config(config, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        if let ProtocolConfig::Ssh(ssh_config) = &conn.protocol_config {
            assert_eq!(ssh_config.auth_method, SshAuthMethod::PublicKey);
            assert!(ssh_config.key_path.is_some());
        } else {
            panic!("Expected SSH config");
        }
    }

    fn import(config: &str) -> ImportResult {
        SshConfigImporter::new().parse_config(config, "test")
    }

    #[test]
    fn an_equals_sign_in_a_value_stays_in_the_value() {
        let result = import(
            "Host a\n  HostName=10.0.0.1\n  User = root\n  ProxyCommand ssh -o X=y \"g w\" -W %h:%p\n",
        );
        let conn = &result.connections[0];
        assert_eq!(conn.host, "10.0.0.1");
        assert_eq!(conn.username.as_deref(), Some("root"));
        assert_eq!(
            ssh(conn).proxy_command.as_deref(),
            Some("ssh -o X=y \"g w\" -W %h:%p")
        );
    }

    #[test]
    fn quotes_and_trailing_comments_are_not_part_of_a_value() {
        let result = import(
            "Host \"My Server\"\n  HostName 10.0.0.1 # office\n  IdentityFile \"/tmp/my key\"\n",
        );
        let conn = &result.connections[0];
        assert_eq!(conn.name, "My Server");
        assert_eq!(conn.host, "10.0.0.1");
        assert_eq!(ssh(conn).key_path, Some(PathBuf::from("/tmp/my key")));
    }

    #[test]
    fn defaults_apply_wherever_they_stand() {
        let result = import(
            "Port 2200\nHost a\n  HostName 10.0.0.1\nHost b\n  User ann\nHost *\n  User root\n",
        );
        let users: Vec<_> = result
            .connections
            .iter()
            .map(|c| (c.username.as_deref(), c.port))
            .collect();
        assert_eq!(users, [(Some("root"), 2200), (Some("ann"), 2200)]);
    }

    #[test]
    fn a_match_block_does_not_change_the_host_before_it() {
        let result = import(
            "Host a\n  HostName 10.0.0.1\nMatch user bob\n  HostName 10.9.9.9\n  Port 99\nMatch all\n  User root\n",
        );
        let conn = &result.connections[0];
        assert_eq!((conn.host.as_str(), conn.port), ("10.0.0.1", 22));
        assert_eq!(conn.username.as_deref(), Some("root"));
        assert_eq!(result.skipped.len(), 1);
    }

    #[test]
    fn the_first_value_of_an_option_wins() {
        let result = import("Host a\n  Port 1022\n  Port 2022\n");
        assert_eq!(result.connections[0].port, 1022);
    }

    #[test]
    fn aliases_without_a_hostname_are_separate_servers() {
        let hosts = |config: &str| -> Vec<(String, String)> {
            import(config)
                .connections
                .into_iter()
                .map(|c| (c.name, c.host))
                .collect()
        };
        let pair = |name: &str, host: &str| (name.to_string(), host.to_string());
        assert_eq!(
            hosts("Host web db\n  User root\n"),
            [pair("web", "web"), pair("db", "db")]
        );
        assert_eq!(
            hosts("Host web db\n  HostName %h.lan\n"),
            [pair("web", "web.lan"), pair("db", "db.lan")]
        );
        assert_eq!(
            hosts("Host web www\n  HostName 10.0.0.1\n"),
            [pair("web www", "10.0.0.1")]
        );
    }

    #[test]
    fn test_skip_wildcard_hosts() {
        let importer = SshConfigImporter::new();
        let config = r"
Host *
    ServerAliveInterval 60

Host *.example.com
    User admin
";

        let result = importer.parse_config(config, "test");
        // Host * is consumed as defaults (not skipped), *.example.com is skipped
        assert_eq!(result.connections.len(), 0);
        assert_eq!(result.skipped.len(), 1);
    }

    #[test]
    fn test_host_star_defaults_applied() {
        let importer = SshConfigImporter::new();
        let config = r"
Host *
    ServerAliveInterval 60
    ServerAliveCountMax 5
    Compression yes

Host myserver
    HostName 192.168.1.100
    User admin
    ServerAliveCountMax 10
";

        let result = importer.parse_config(config, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        if let ProtocolConfig::Ssh(ssh_config) = &conn.protocol_config {
            // Inherited from Host *
            assert_eq!(ssh_config.keep_alive_interval, Some(60));
            assert!(ssh_config.compression);
            // Overridden by host-specific value
            assert_eq!(ssh_config.keep_alive_count_max, Some(10));
        } else {
            panic!("Expected SSH config");
        }
    }

    fn ssh(conn: &Connection) -> &SshConfig {
        match &conn.protocol_config {
            ProtocolConfig::Ssh(cfg) => cfg,
            other => panic!("not SSH: {other:?}"),
        }
    }

    #[test]
    fn a_proxy_jump_naming_an_imported_host_links_to_it() {
        let config = "
Host jump
    HostName 10.0.0.1
    User jumpuser

Host app web
    HostName app.example.test
    ProxyJump jump

Host db
    HostName db.example.test
    ProxyJump web

Host far
    HostName far.example.test
    ProxyJump admin@bastion.example.test

Host chain
    HostName chain.example.test
    ProxyJump jump,web

Host elsewhere
    HostName x.example.test
    ProxyJump not-imported
";
        let result = SshConfigImporter::new().parse_config(config, "test");
        let id = |name: &str| {
            result
                .connections
                .iter()
                .find(|c| c.name == name)
                .expect(name)
                .id
        };
        let cfg = |name: &str| {
            ssh(result
                .connections
                .iter()
                .find(|c| c.name == name)
                .expect(name))
        };

        assert_eq!(cfg("app web").jump_host_id, Some(id("jump")));
        assert_eq!(cfg("app web").proxy_jump, None);
        // Any alias of a multi-alias Host names it.
        assert_eq!(cfg("db").jump_host_id, Some(id("app web")));
        // Not one imported alias: left to `ssh -J` as it is.
        for (name, jump) in [
            ("far", "admin@bastion.example.test"),
            ("chain", "jump,web"),
            ("elsewhere", "not-imported"),
        ] {
            assert_eq!(cfg(name).jump_host_id, None, "{name}");
            assert_eq!(cfg(name).proxy_jump.as_deref(), Some(jump), "{name}");
        }
    }

    #[test]
    fn a_host_without_identity_file_uses_the_default_keys() {
        let result = SshConfigImporter::new()
            .parse_config("Host plain\n    HostName plain.example.test\n", "test");
        let conn = &result.connections[0];
        assert_eq!(ssh(conn).auth_method, SshAuthMethod::PublicKey);
        assert_eq!(ssh(conn).key_source, SshKeySource::Default);
        assert_eq!(ssh(conn).key_path, None);
    }

    #[test]
    fn test_parse_proxy_jump() {
        let importer = SshConfigImporter::new();
        let config = r"
Host internal
    HostName 10.0.0.5
    ProxyJump bastion.example.com
";

        let result = importer.parse_config(config, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        if let ProtocolConfig::Ssh(ssh_config) = &conn.protocol_config {
            assert_eq!(
                ssh_config.proxy_jump,
                Some("bastion.example.com".to_string())
            );
        } else {
            panic!("Expected SSH config");
        }
    }

    #[test]
    fn test_parse_multiple_hosts() {
        let importer = SshConfigImporter::new();
        let config = r"
Host server1
    HostName 192.168.1.1
    User user1

Host server2
    HostName 192.168.1.2
    User user2
    Port 22022
";

        let result = importer.parse_config(config, "test");
        assert_eq!(result.connections.len(), 2);
    }

    #[test]
    fn test_parse_forward_agent() {
        let importer = SshConfigImporter::new();
        let config = r"
Host bastion
    HostName bastion.example.com
    ForwardAgent yes
";

        let result = importer.parse_config(config, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        if let ProtocolConfig::Ssh(ssh_config) = &conn.protocol_config {
            assert!(ssh_config.agent_forwarding);
        } else {
            panic!("Expected SSH config");
        }
    }

    #[test]
    fn test_include_directive_expands_files() {
        // Main config Includes another file via an absolute path; both the
        // included host and the inline host must be imported.
        let dir = std::env::temp_dir().join(format!("rc-ssh-inc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let included = dir.join("extra_hosts");
        std::fs::write(
            &included,
            "Host included-host\n    HostName 10.9.8.7\n    User inc\n",
        )
        .expect("write included file");

        let main = format!(
            "Include {}\n\nHost main-host\n    HostName 1.2.3.4\n",
            included.display()
        );
        let importer = SshConfigImporter::new();
        let result = importer.parse_config(&main, "test");

        let names: Vec<&str> = result.connections.iter().map(|c| c.name.as_str()).collect();
        assert!(
            names.contains(&"included-host"),
            "included host missing: {names:?}"
        );
        assert!(names.contains(&"main-host"), "main host missing: {names:?}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_parse_keepalive_options() {
        let importer = SshConfigImporter::new();
        let config = r"
Host keepalive-server
    HostName server.example.com
    ServerAliveInterval 60
    ServerAliveCountMax 3
    TCPKeepAlive yes
    Compression yes
    ConnectTimeout 30
";

        let result = importer.parse_config(config, "test");
        assert_eq!(result.connections.len(), 1);

        let conn = &result.connections[0];
        if let ProtocolConfig::Ssh(ssh_config) = &conn.protocol_config {
            // keep-alive and compression are mapped to dedicated fields
            assert_eq!(ssh_config.keep_alive_interval, Some(60));
            assert_eq!(ssh_config.keep_alive_count_max, Some(3));
            assert!(ssh_config.compression);

            // These should NOT be in custom_options (mapped to dedicated fields)
            assert!(
                !ssh_config
                    .custom_options
                    .contains_key("serveraliveinterval")
            );
            assert!(
                !ssh_config
                    .custom_options
                    .contains_key("serveralivecountmax")
            );
            assert!(!ssh_config.custom_options.contains_key("compression"));

            // These should still be in custom_options
            assert_eq!(
                ssh_config.custom_options.get("tcpkeepalive"),
                Some(&"yes".to_string())
            );
            assert_eq!(
                ssh_config.custom_options.get("connecttimeout"),
                Some(&"30".to_string())
            );
        } else {
            panic!("Expected SSH config");
        }
    }
}
