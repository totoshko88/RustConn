//! Shared utility functions used across command modules.

use std::path::Path;

use rustconn_core::config::ConfigManager;
use rustconn_core::config::merge::shared_base;
use rustconn_core::models::{Connection, ConnectionGroup};

use crate::error::CliError;

/// What came back from asking the user to confirm something.
///
/// Three outcomes rather than a `bool`, because the difference between "the user
/// said no" and "there was nobody to ask" is the whole reason three near-identical
/// prompts had grown in this crate. `connection delete` treats a non-interactive
/// stdin as a silent abort, `history clear` and `snippet run --execute` both fail
/// and name `--force`; a `bool` cannot carry that, so each call site rolled its
/// own prompt to keep its own answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation {
    /// The user typed `y`.
    Confirmed,
    /// The user typed anything else, or closed stdin.
    Declined,
    /// stdin is not a terminal, so no question was asked. Never treat this as
    /// consent: it is how a destructive command ends up running unattended.
    NotInteractive,
}

impl Confirmation {
    /// Whether the action may proceed.
    #[must_use]
    pub const fn is_confirmed(self) -> bool {
        matches!(self, Self::Confirmed)
    }
}

/// Asks a yes/no question on the terminal, defaulting to no.
///
/// `prompt` is the question without the `[y/N]` suffix, which is appended here so
/// every prompt in the CLI looks the same.
///
/// The question goes to stderr, not stdout. A prompt is not output — it must not
/// land in a file or a pipe that is collecting the command's results (clig.dev).
/// The `history clear` copy printed to stdout and consequently needed an explicit
/// flush, because stdout is line-buffered and a prompt has no trailing newline;
/// Rust's stderr is unbuffered, so writing there removes both problems.
///
/// Only a bare `y`/`Y` confirms. Not `yes`, deliberately: every existing copy
/// behaved this way, and widening it here would quietly lower the bar on
/// `connection delete`.
pub fn confirm_on_terminal(prompt: &str) -> Confirmation {
    use std::io::IsTerminal;

    if !std::io::stdin().is_terminal() {
        return Confirmation::NotInteractive;
    }

    eprint!("{prompt} [y/N] ");

    let mut input = String::new();
    // A read error and a typed "n" are the same decision: do not proceed.
    if std::io::stdin().read_line(&mut input).is_err() {
        return Confirmation::Declined;
    }

    if input.trim().eq_ignore_ascii_case("y") {
        Confirmation::Confirmed
    } else {
        Confirmation::Declined
    }
}

/// Creates a `ConfigManager` using the optional custom config directory
/// from CLI args, falling back to the `RUSTCONN_CONFIG_DIR` environment
/// variable when no explicit path is provided.
pub fn create_config_manager(config_path: Option<&Path>) -> Result<ConfigManager, CliError> {
    if let Some(path) = config_path {
        return Ok(ConfigManager::with_config_dir(path.to_path_buf()));
    }

    // `ConfigManager::new` honours `RUSTCONN_CONFIG_DIR` itself.
    ConfigManager::new().map_err(|e| CliError::Config(format!("Failed to initialize config: {e}")))
}
/// Creates a `TemplateManager` using the optional custom config directory.
///
/// Convenience wrapper that builds a `ConfigManager` and initializes
/// a `TemplateManager` from it.
pub fn create_template_manager(
    config_path: Option<&Path>,
) -> Result<rustconn_core::TemplateManager, CliError> {
    let config_manager = create_config_manager(config_path)?;
    rustconn_core::TemplateManager::new(config_manager)
        .map_err(|e| CliError::Template(format!("Failed to initialize template manager: {e}")))
}

/// A list exactly as a command loaded it from `connections.toml` or
/// `groups.toml`, kept as the base that the save of the edited list merges
/// against.
///
/// The GUI and other `rustconn-cli` runs write these files too. A plain
/// `save_connections` or `save_groups` replaces the whole file with this
/// command's list, which drops whatever another process saved between the
/// load and the save. `save` merges by id instead, as the GUI does (see
/// `rustconn_core::config::merge`): what the other process added, changed or
/// removed stays that way, and so does what this command did.
///
/// Only [`connections_to_edit`] and [`groups_to_edit`] make one, so the base is
/// always the list the command read, or, from [`Loaded::save_and_keep`], the
/// list it last saved. A base that lacked an entry would make a deletion here
/// look like an entry another process added, and keep it.
pub struct Loaded<T>(Vec<T>);

/// Loads the connections for a command that changes them, with the
/// [`Loaded`] base to save them with.
///
/// # Errors
///
/// Returns [`CliError::Config`] when the file cannot be read or parsed.
pub fn connections_to_edit(
    config: &ConfigManager,
) -> Result<(Vec<Connection>, Loaded<Connection>), CliError> {
    let connections = config
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;
    Ok((connections.clone(), Loaded(connections)))
}

/// Loads the groups for a command that changes them, with the [`Loaded`]
/// base to save them with.
///
/// # Errors
///
/// Returns [`CliError::Config`] when the file cannot be read or parsed.
pub fn groups_to_edit(
    config: &ConfigManager,
) -> Result<(Vec<ConnectionGroup>, Loaded<ConnectionGroup>), CliError> {
    let groups = config
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;
    Ok((groups.clone(), Loaded(groups)))
}

impl Loaded<Connection> {
    /// Saves `connections`, merged with what is on disk now. Writes nothing
    /// when they are still the list that was loaded.
    ///
    /// # Errors
    ///
    /// Returns [`CliError::Config`] when the file cannot be locked, serialized
    /// or written.
    pub fn save(self, config: &ConfigManager, connections: &[Connection]) -> Result<(), CliError> {
        if self.0 == connections {
            return Ok(());
        }
        config
            .save_connections_merged(&shared_base(self.0), || Some(connections.to_vec()))
            .map_err(|e| CliError::Config(format!("Failed to save connections: {e}")))
    }

    /// [`Self::save`], returning `connections` as the base of a second save
    /// by the same command: what it changes next is merged against what it
    /// saved, not against what it first read.
    ///
    /// # Errors
    ///
    /// As [`Self::save`].
    pub fn save_and_keep(
        self,
        config: &ConfigManager,
        connections: &[Connection],
    ) -> Result<Self, CliError> {
        self.save(config, connections)?;
        Ok(Self(connections.to_vec()))
    }
}

impl Loaded<ConnectionGroup> {
    /// Saves `groups`, merged with what is on disk now. Writes nothing when
    /// they are still the list that was loaded.
    ///
    /// # Errors
    ///
    /// Returns [`CliError::Config`] when the file cannot be locked, serialized
    /// or written.
    pub fn save(self, config: &ConfigManager, groups: &[ConnectionGroup]) -> Result<(), CliError> {
        if self.0 == groups {
            return Ok(());
        }
        config
            .save_groups_merged(&shared_base(self.0), || Some(groups.to_vec()))
            .map_err(|e| CliError::Config(format!("Failed to save groups: {e}")))
    }
}

/// Parse a baud rate integer into the corresponding `SerialBaudRate` enum.
///
/// Returns an error for unsupported values instead of silently falling back.
pub fn parse_baud_rate(
    baud: u32,
) -> Result<rustconn_core::models::SerialBaudRate, crate::error::CliError> {
    use rustconn_core::models::SerialBaudRate;
    match baud {
        9600 => Ok(SerialBaudRate::B9600),
        19_200 => Ok(SerialBaudRate::B19200),
        38_400 => Ok(SerialBaudRate::B38400),
        57_600 => Ok(SerialBaudRate::B57600),
        115_200 => Ok(SerialBaudRate::B115200),
        230_400 => Ok(SerialBaudRate::B230400),
        460_800 => Ok(SerialBaudRate::B460800),
        921_600 => Ok(SerialBaudRate::B921600),
        _ => Err(crate::error::CliError::Config(format!(
            "Unsupported baud rate: {baud}. \
             Supported: 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600"
        ))),
    }
}

/// A `--kdbx-path` value made absolute against the current directory, so the
/// stored override names the same file when the GUI reads it from elsewhere.
///
/// # Errors
///
/// Returns [`crate::error::CliError::Io`] when the current directory cannot be
/// read.
pub fn absolute_kdbx_path(path: &Path) -> Result<std::path::PathBuf, crate::error::CliError> {
    Ok(std::path::absolute(path)?)
}

/// A clearable `--kdbx-path` value: an empty or blank string is `None`
/// (inherit again), anything else is made absolute.
///
/// # Errors
///
/// As [`absolute_kdbx_path`].
pub fn kdbx_path_arg(value: &str) -> Result<Option<std::path::PathBuf>, crate::error::CliError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    absolute_kdbx_path(Path::new(value)).map(Some)
}

/// Parse a key=value pair for variable substitution
pub fn parse_key_val(s: &str) -> Result<(String, String), String> {
    let pos = s
        .find('=')
        .ok_or_else(|| format!("invalid KEY=value: no `=` found in `{s}`"))?;
    Ok((s[..pos].to_string(), s[pos + 1..].to_string()))
}

/// The connection named `name_or_id` exactly, with that UUID, or named so
/// apart from ASCII case, in that order.
fn exact_connection<'a>(connections: &'a [Connection], name_or_id: &str) -> Option<&'a Connection> {
    if let Some(conn) = connections.iter().find(|c| c.name == name_or_id) {
        return Some(conn);
    }

    if let Ok(uuid) = uuid::Uuid::parse_str(name_or_id)
        && let Some(conn) = connections.iter().find(|c| c.id == uuid)
    {
        return Some(conn);
    }

    connections
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name_or_id))
}

/// "Not found" for `name_or_id`, with up to five names that contain it.
fn connection_not_found(connections: &[Connection], name_or_id: &str) -> CliError {
    // Fuzzy substring suggestions (CLI-08)
    let needle = name_or_id.to_lowercase();
    let suggestions: Vec<&str> = connections
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&needle))
        .take(5)
        .map(|c| c.name.as_str())
        .collect();

    if suggestions.is_empty() {
        CliError::ConnectionNotFound(name_or_id.to_string())
    } else {
        CliError::ConnectionNotFound(format!(
            "'{}'. Did you mean: {}?",
            name_or_id,
            suggestions.join(", ")
        ))
    }
}

/// Find a connection by exact name, UUID or name apart from case only, for a
/// command that runs something on it (`run-command`, `run-script`): there a
/// unique prefix is no answer. `web` must not run on `web-prod` because no
/// `web` exists.
///
/// # Errors
///
/// Returns [`CliError::ConnectionNotFound`], with names that contain
/// `name_or_id` as suggestions.
pub fn find_connection_exact<'a>(
    connections: &'a [Connection],
    name_or_id: &str,
) -> Result<&'a Connection, CliError> {
    exact_connection(connections, name_or_id)
        .ok_or_else(|| connection_not_found(connections, name_or_id))
}

/// Find a connection by name or UUID
pub fn find_connection<'a>(
    connections: &'a [Connection],
    name_or_id: &str,
) -> Result<&'a Connection, CliError> {
    if let Some(conn) = exact_connection(connections, name_or_id) {
        return Ok(conn);
    }

    // Try partial name match (prefix)
    let matches: Vec<_> = connections
        .iter()
        .filter(|c| {
            c.name
                .to_lowercase()
                .starts_with(&name_or_id.to_lowercase())
        })
        .collect();

    match matches.len() {
        0 => Err(connection_not_found(connections, name_or_id)),
        1 => Ok(matches[0]),
        _ => {
            let names: Vec<_> = matches.iter().map(|c| c.name.as_str()).collect();
            Err(CliError::Config(format!(
                "Ambiguous connection name '{}'. Matches: {}",
                name_or_id,
                names.join(", ")
            )))
        }
    }
}

/// Refuses a connection whose stored host or user name starts with `-`.
///
/// `connect` and `sftp` pass both as arguments of their own to `ssh`, `sftp`,
/// `telnet`, a VNC viewer or mc, which would read such a value
/// (`-oProxyCommand=...`) as an option; an imported or synced connection can
/// carry one. The same check as the GUI's,
/// [`rustconn_core::shell_escape::reads_as_option`].
///
/// # Errors
///
/// Returns [`CliError::Refused`] (exit code 2) naming the connection when either value
/// reads as an option.
pub fn refuse_dash_target(connection: &Connection) -> Result<(), CliError> {
    use rustconn_core::shell_escape::reads_as_option;

    if reads_as_option(&connection.host)
        || connection.username.as_deref().is_some_and(reads_as_option)
    {
        return Err(CliError::refused_connection(&format!(
            "The host or user name of '{}' starts with a dash, so it was not used",
            connection.name
        )));
    }
    Ok(())
}

/// Resolves a group name to its UUID, creating the group if it does not exist.
///
/// Tries case-sensitive match, then case-insensitive. If no match is found,
/// appends a new `ConnectionGroup` to the slice's owner via the provided callback.
///
/// # Errors
///
/// Returns `CliError::Config` if the name is empty.
pub fn find_or_create_group_id(
    groups: &mut Vec<rustconn_core::models::ConnectionGroup>,
    name: &str,
) -> Result<uuid::Uuid, CliError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CliError::Config("Group name cannot be empty".to_string()));
    }

    if let Some(g) = groups.iter().find(|g| g.name == trimmed) {
        return Ok(g.id);
    }

    if let Some(g) = groups.iter().find(|g| g.name.eq_ignore_ascii_case(trimmed)) {
        return Ok(g.id);
    }

    // Group doesn't exist — create it
    let new_group = rustconn_core::models::ConnectionGroup::new(trimmed.to_string());
    let id = new_group.id;
    groups.push(new_group);
    Ok(id)
}

/// The Font Awesome icons the GUI bundles, one `style\tname\tlabel\tterms`
/// line each; the GUI registers them as `fa-<style>-<name>-symbolic`
/// (`rustconn/src/fontawesome.rs`).
const FONTAWESOME_INDEX: &str = include_str!("../../rustconn/assets/fontawesome/index.tsv");

/// Whether `icon` names one of the bundled Font Awesome icons.
fn is_bundled_fontawesome(icon: &str) -> bool {
    FONTAWESOME_INDEX.lines().any(|line| {
        let mut fields = line.split('\t');
        matches!(
            (fields.next(), fields.next()),
            (Some(style), Some(name)) if icon == format!("fa-{style}-{name}-symbolic")
        )
    })
}

/// Checks an `--icon` value the way the GUI's Icon field does: an emoji, or an
/// icon name. An empty value is fine (it clears the icon where that applies).
///
/// A name in the Font Awesome form (`fa-…`) that is not bundled gets a warning:
/// the GUI would show no icon, and a typo is otherwise silent. Other icon names
/// come from the icon theme, which a headless command cannot see.
///
/// # Errors
///
/// Returns `CliError::Config` when the value is neither an emoji nor a valid
/// icon name, or is longer than the GUI accepts.
pub fn check_icon(icon: &str) -> Result<(), CliError> {
    let icon = icon.trim();
    rustconn_core::dialog_utils::validate_icon(icon)
        .map_err(|e| CliError::Config(format!("Invalid icon '{icon}': {e}")))?;
    if icon.starts_with("fa-") && !is_bundled_fontawesome(icon) {
        eprintln!(
            "Warning: '{icon}' is not one of the bundled Font Awesome icons, so the GUI shows \
             no icon. Their names look like fa-brands-ubuntu-symbolic."
        );
    }
    Ok(())
}

/// Shortens `text` to at most `max` characters for a table column, `marker`
/// included. Counts characters, not bytes: a byte index can fall inside a
/// non-ASCII character, and slicing there panics.
pub fn truncate(text: &str, max: usize, marker: &str) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept = max.saturating_sub(marker.chars().count());
    text.chars().take(kept).chain(marker.chars()).collect()
}

/// Outputs content through a pager (`less`) if stdout is a terminal and
/// the content exceeds 40 lines. Falls back to direct printing otherwise.
///
/// # Errors
///
/// Returns `CliError` if writing to the pager fails.
pub fn output_with_pager(content: &str) -> Result<(), CliError> {
    use std::io::{IsTerminal, Write};

    // The tables end on their last row without a newline, which left the
    // shell prompt (or the next line of a script's output) glued to it.
    let content = if content.is_empty() || content.ends_with('\n') {
        std::borrow::Cow::Borrowed(content)
    } else {
        std::borrow::Cow::Owned(format!("{content}\n"))
    };
    let content = content.as_ref();

    if !std::io::stdout().is_terminal() || content.lines().count() < 40 {
        print!("{content}");
        return Ok(());
    }

    let pager = std::process::Command::new("less")
        .args(["-FIRX"])
        .stdin(std::process::Stdio::piped())
        .spawn();

    if let Ok(mut child) = pager {
        if let Some(ref mut stdin) = child.stdin {
            let _ = stdin.write_all(content.as_bytes());
        }
        let _ = child.wait();
        Ok(())
    } else {
        // Fallback: print directly if less is not available
        print!("{content}");
        Ok(())
    }
}

/// Parse a protocol string into `ProtocolType`
pub fn parse_protocol_type(s: &str) -> Result<rustconn_core::models::ProtocolType, CliError> {
    use rustconn_core::models::ProtocolType;
    match s.to_lowercase().as_str() {
        "ssh" => Ok(ProtocolType::Ssh),
        "rdp" => Ok(ProtocolType::Rdp),
        "vnc" => Ok(ProtocolType::Vnc),
        "spice" => Ok(ProtocolType::Spice),
        "telnet" => Ok(ProtocolType::Telnet),
        "winrm" => Ok(ProtocolType::WinRm),
        "serial" => Ok(ProtocolType::Serial),
        "sftp" => Ok(ProtocolType::Sftp),
        "kubernetes" | "k8s" => Ok(ProtocolType::Kubernetes),
        "zerotrust" | "zero-trust" | "zt" => Ok(ProtocolType::ZeroTrust),
        "mosh" => Ok(ProtocolType::Mosh),
        "web" | "http" | "https" => Ok(ProtocolType::Web),
        _ => Err(CliError::Config(format!("Unknown protocol: {s}"))),
    }
}

/// The port a connection really uses, or `None` when it has none.
///
/// A Zero Trust connection names a resource (an instance ID, a VM, a target)
/// and reaches it through the provider's CLI, which never reads the port, so
/// a stored number is a placeholder (older files hold `22`). A Web connection
/// keeps its URL in `host`; its port is the URL's, or the scheme's default
/// (`http` 80, `https` 443) — not a stored one that may disagree with it.
pub fn effective_port(connection: &rustconn_core::models::Connection) -> Option<u16> {
    use rustconn_core::models::ProtocolConfig;
    match &connection.protocol_config {
        ProtocolConfig::ZeroTrust(_) => None,
        ProtocolConfig::Web(_) => Some(web_port(&connection.host, connection.port)),
        _ => Some(connection.port),
    }
}

/// The port of a Web URL: its own, or the scheme's default; `fallback` when
/// the URL has neither or cannot be read.
pub fn web_port(url: &str, fallback: u16) -> u16 {
    rustconn_core::testing::web_endpoint(url, fallback).map_or(fallback, |(_, port)| port)
}

/// [`effective_port`] as a table or CSV cell: empty for a connection that has
/// no port.
pub fn display_port(connection: &rustconn_core::models::Connection) -> String {
    effective_port(connection).map_or_else(String::new, |port| port.to_string())
}

/// Where a connection points, for a message: `host:port`, or the host alone
/// when the port is not its own — a Web URL already carries it, and a Zero
/// Trust resource has none.
pub fn display_endpoint(connection: &rustconn_core::models::Connection) -> String {
    use rustconn_core::models::ProtocolConfig;
    match (&connection.protocol_config, effective_port(connection)) {
        (ProtocolConfig::Web(_), _) | (_, None) => connection.host.clone(),
        (_, Some(port)) => format!("{}:{port}", connection.host),
    }
}

/// Get the default port for a protocol
pub fn default_port_for_protocol(proto: rustconn_core::models::ProtocolType) -> u16 {
    use rustconn_core::models::ProtocolType;
    match proto {
        ProtocolType::Ssh | ProtocolType::Sftp | ProtocolType::Mosh => 22,
        ProtocolType::Rdp => 3389,
        ProtocolType::Vnc => 5900,
        ProtocolType::Spice => 5930,
        ProtocolType::Telnet => 23,
        ProtocolType::WinRm => 5985,
        ProtocolType::Serial => 0,
        ProtocolType::Kubernetes => 0,
        // The provider CLI reaches the resource; no port is read.
        ProtocolType::ZeroTrust => 0,
        ProtocolType::Web => 443,
    }
}

#[cfg(test)]
mod merged_save_tests {
    use std::path::{Path, PathBuf};

    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::{Connection, ConnectionGroup};

    use super::{connections_to_edit, groups_to_edit};

    fn ssh(name: &str) -> Connection {
        Connection::new_ssh(name.to_string(), format!("{name}.example.com"), 22)
    }

    /// Two managers on one directory: this command and another process, the
    /// GUI or a second `rustconn-cli`.
    fn two_processes() -> (tempfile::TempDir, ConfigManager, ConfigManager) {
        let dir = tempfile::tempdir().unwrap();
        let this = ConfigManager::with_config_dir(dir.path().to_path_buf());
        let other = ConfigManager::with_config_dir(dir.path().to_path_buf());
        (dir, this, other)
    }

    /// Audit item B3: a command loaded the connections, another process added
    /// one, and the command's save of its own list dropped it.
    #[test]
    fn a_connection_added_after_the_load_survives_a_deletion() {
        let (_dir, this, other) = two_processes();
        let doomed = ssh("doomed");
        this.save_connections(&[ssh("kept"), doomed.clone()])
            .unwrap();

        let (mut connections, loaded) = connections_to_edit(&this).unwrap();

        let mut theirs = other.load_connections().unwrap();
        theirs.push(ssh("added-elsewhere"));
        other.save_connections(&theirs).unwrap();

        connections.retain(|c| c.id != doomed.id);
        loaded.save(&this, &connections).unwrap();

        let names: Vec<String> = this
            .load_connections()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["kept", "added-elsewhere"]);
    }

    /// The same for the groups file: `group create` next to a GUI that adds
    /// a group of its own.
    #[test]
    fn a_group_added_after_the_load_survives_another_addition() {
        let (_dir, this, other) = two_processes();
        this.save_groups(&[ConnectionGroup::new("first".to_string())])
            .unwrap();

        let (mut groups, loaded) = groups_to_edit(&this).unwrap();

        let mut theirs = other.load_groups().unwrap();
        theirs.push(ConnectionGroup::new("added-elsewhere".to_string()));
        other.save_groups(&theirs).unwrap();

        groups.push(ConnectionGroup::new("added-here".to_string()));
        loaded.save(&this, &groups).unwrap();

        let names: Vec<String> = this
            .load_groups()
            .unwrap()
            .into_iter()
            .map(|g| g.name)
            .collect();
        assert_eq!(names, ["first", "added-here", "added-elsewhere"]);
    }

    /// A command that changes nothing, such as an import of duplicates only,
    /// does not write the file.
    #[test]
    fn an_unchanged_list_is_not_written() {
        let (dir, this, _) = two_processes();
        let (connections, loaded) = connections_to_edit(&this).unwrap();
        loaded.save(&this, &connections).unwrap();
        let (groups, loaded) = groups_to_edit(&this).unwrap();
        loaded.save(&this, &groups).unwrap();

        assert!(!dir.path().join("connections.toml").exists());
        assert!(!dir.path().join("groups.toml").exists());
    }

    /// Every command saves connections and groups through `Loaded::save`. A
    /// plain `save_connections` or `save_groups`, or its `_async` twin,
    /// writes the whole file and drops what another process saved after the
    /// command loaded it. Test code below a file's first `#[cfg(test)]` may
    /// still set up its files with one.
    #[test]
    fn no_command_writes_the_connection_or_group_file_whole() {
        fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    rust_files(&path, found);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    found.push(path);
                }
            }
        }

        let mut files = Vec::new();
        rust_files(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(
            files.iter().any(|f| f.ends_with("commands/delete.rs")),
            "the command sources were not found: {files:?}"
        );
        for file in &files {
            let source = std::fs::read_to_string(file).unwrap();
            let code = source.split("#[cfg(test)]").next().unwrap_or_default();
            for call in [
                ".save_connections(",
                ".save_connections_async(",
                ".save_groups(",
                ".save_groups_async(",
            ] {
                assert!(
                    !code.contains(call),
                    "{} calls {call}…), which replaces the file; save through util::Loaded",
                    file.display()
                );
            }
        }
    }
}

#[cfg(test)]
mod confirmation_tests {
    use super::Confirmation;

    /// The rule the three-way enum exists to protect: only an explicit yes lets a
    /// destructive command proceed. `NotInteractive` in particular must never read
    /// as consent — that is how `snippet run --execute` or `history clear` would
    /// end up running unattended in a pipeline.
    #[test]
    fn only_an_explicit_confirmation_proceeds() {
        assert!(Confirmation::Confirmed.is_confirmed());
        assert!(!Confirmation::Declined.is_confirmed());
        assert!(!Confirmation::NotInteractive.is_confirmed());
    }

    /// `Declined` and `NotInteractive` both refuse, but they are not the same
    /// answer and callers act differently on them: `connection delete` aborts
    /// silently on a non-interactive stdin, while `history clear` and
    /// `snippet run --execute` fail and name `--force`. Collapsing the two back
    /// into a `bool` is what produced three copies of the prompt.
    #[test]
    fn declining_and_having_nobody_to_ask_stay_distinguishable() {
        assert_ne!(Confirmation::Declined, Confirmation::NotInteractive);
    }
}

#[cfg(test)]
mod protocol_parse_tests {
    use super::parse_protocol_type;
    use rustconn_core::models::ProtocolType;

    /// `add --help` advertises `web`, and the Web construction path
    /// (`ProtocolType::Web`) exists, but the parser used to reject it — so a
    /// documented protocol could not be created at all. Guard the three
    /// accepted spellings.
    #[test]
    fn web_aliases_parse() {
        for s in ["web", "http", "https", "WEB", "HTTPS"] {
            assert_eq!(parse_protocol_type(s).unwrap(), ProtocolType::Web);
        }
    }

    /// A few of the other protocols, to prove the added branch did not shadow
    /// them.
    #[test]
    fn known_protocols_still_parse() {
        assert_eq!(parse_protocol_type("ssh").unwrap(), ProtocolType::Ssh);
        assert_eq!(
            parse_protocol_type("k8s").unwrap(),
            ProtocolType::Kubernetes
        );
        assert_eq!(parse_protocol_type("zt").unwrap(), ProtocolType::ZeroTrust);
        assert!(parse_protocol_type("nonsense").is_err());
    }

    #[test]
    fn zero_trust_connections_have_no_port() {
        use rustconn_core::models::{
            AwsSsmConfig, Connection, GcpIapConfig, ProtocolConfig, ZeroTrustConfig,
            ZeroTrustProvider, ZeroTrustProviderConfig,
        };
        let ssh = Connection::new_ssh("a".into(), "h".into(), 2222);
        assert_eq!(super::display_port(&ssh), "2222");
        assert_eq!(super::display_endpoint(&ssh), "h:2222");

        let zero_trust = |provider, provider_config| {
            // Files written before 0.26.5 hold the placeholder 22.
            let mut conn = Connection::new_ssh("b".into(), "i-0abc".into(), 22);
            conn.protocol_config = ProtocolConfig::ZeroTrust(ZeroTrustConfig {
                provider,
                provider_config,
                custom_args: Vec::new(),
            });
            conn
        };
        let ssm = zero_trust(
            ZeroTrustProvider::AwsSsm,
            ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                target: "i-0abc".into(),
                profile: "default".into(),
                region: None,
            }),
        );
        let iap = zero_trust(
            ZeroTrustProvider::GcpIap,
            ZeroTrustProviderConfig::GcpIap(GcpIapConfig::default()),
        );
        for conn in [ssm, iap] {
            assert_eq!(super::effective_port(&conn), None);
            assert_eq!(super::display_port(&conn), "");
            assert_eq!(super::display_endpoint(&conn), "i-0abc");
        }
    }

    /// I4: `add -H https://203.0.113.10:9090 -P web` stored and printed 443 and
    /// announced `https://203.0.113.10:9090:443`.
    #[test]
    fn a_web_port_comes_from_its_url() {
        use rustconn_core::models::{Connection, ProtocolConfig, WebConfig};
        assert_eq!(super::web_port("https://203.0.113.10:9090", 443), 9090);
        assert_eq!(super::web_port("https://example.com/app", 8080), 443);
        assert_eq!(super::web_port("http://example.com", 443), 80);
        assert_eq!(super::web_port("example.com:8443", 443), 8443);
        assert_eq!(super::web_port("example.com", 443), 443);

        // A connection saved with the wrong port shows the URL's.
        let web = Connection::new(
            "w".into(),
            "https://203.0.113.10:9090".into(),
            443,
            ProtocolConfig::Web(WebConfig::default()),
        );
        assert_eq!(super::effective_port(&web), Some(9090));
        assert_eq!(super::display_endpoint(&web), "https://203.0.113.10:9090");
    }

    /// `connect` and `sftp` pass the stored host and user name to argv, so a
    /// dash-leading one is refused before anything starts.
    #[test]
    fn a_dash_leading_host_or_user_is_refused() {
        use rustconn_core::models::Connection;

        let mut conn = Connection::new_ssh("pve".into(), "-oProxyCommand=x".into(), 22);
        assert!(super::refuse_dash_target(&conn).is_err());
        conn.host = " -oProxyCommand=x".into();
        assert!(super::refuse_dash_target(&conn).is_err());
        conn.host = "my-host".into();
        assert!(super::refuse_dash_target(&conn).is_ok());
        conn.username = Some("-l".into());
        assert!(super::refuse_dash_target(&conn).is_err());
        conn.username = Some("a-b".into());
        assert!(super::refuse_dash_target(&conn).is_ok());
    }
}

/// How `show` and `group show` name the backend profile `id`: the profile's
/// name, or a note that this computer does not have it. `None` when nothing
/// is chosen (the backend comes from the group, then the default one).
pub fn backend_profile_label(
    config_manager: &ConfigManager,
    id: Option<uuid::Uuid>,
) -> Option<String> {
    let id = id?;
    let name = config_manager.load_settings().ok().and_then(|settings| {
        settings
            .secrets
            .backend_profiles
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| p.name)
    });
    Some(name.unwrap_or_else(|| format!("{id} (not set up on this computer)")))
}

#[cfg(test)]
mod find_connection_exact_tests {
    use rustconn_core::models::Connection;

    use super::{find_connection, find_connection_exact};

    /// `run-command web --yes` with no `web` must not run on `web-prod`, the
    /// one name that starts with it.
    #[test]
    fn a_unique_prefix_is_not_a_target() {
        let connections = [Connection::new_ssh(
            "web-prod".into(),
            "10.0.0.9".into(),
            22,
        )];
        assert!(find_connection(&connections, "web").is_ok());
        let err = find_connection_exact(&connections, "web").expect_err("no exact match");
        assert!(err.to_string().contains("web-prod"), "{err}");
    }

    #[test]
    fn exact_name_id_and_case_still_match() {
        let connections = [Connection::new_ssh("Web".into(), "10.0.0.9".into(), 22)];
        let id = connections[0].id.to_string();
        for reference in ["Web", "web", id.as_str()] {
            assert!(
                find_connection_exact(&connections, reference).is_ok(),
                "{reference}"
            );
        }
    }
}

#[cfg(test)]
mod truncate_tests {
    use super::truncate;

    #[test]
    fn truncate_counts_characters_not_bytes() {
        assert_eq!(truncate("Serveurs", 20, "..."), "Serveurs");
        // 20 characters, 24 bytes: fits.
        assert_eq!(
            truncate("éééé0123456789abcdef", 20, "..."),
            "éééé0123456789abcdef"
        );
        // Byte 17 is inside a character.
        assert_eq!(
            truncate("0123456789abcdefé-long", 20, "..."),
            "0123456789abcdefé..."
        );
        assert_eq!(
            truncate("Продакшн сервери Київ", 18, "…"),
            "Продакшн сервери …"
        );
    }
}

/// Whether Simple Sync is on. An unreadable settings file counts as off.
pub fn simple_sync_enabled(config_manager: &ConfigManager) -> bool {
    config_manager
        .load_settings()
        .is_ok_and(|s| s.sync.simple_sync_enabled)
}

/// Leaves the Simple Sync tombstones `make` returns, as the GUI does for a
/// deletion, merged with those already on disk. Does nothing when Simple Sync is
/// off or `make` returns none (`make` runs only when it is on). A failure is a
/// warning: the deletion is already saved. Call it only after the save succeeded.
pub fn record_tombstones(
    config_manager: &ConfigManager,
    make: impl FnOnce() -> Vec<rustconn_core::sync::Tombstone>,
) {
    let Ok(settings) = config_manager.load_settings() else {
        return;
    };
    if !settings.sync.simple_sync_enabled {
        return;
    }
    let new = make();
    if new.is_empty() {
        return;
    }
    if let Err(e) = config_manager.merge_tombstones(&new, settings.sync.tombstone_retention_days) {
        eprintln!("Warning: could not record the Simple Sync tombstone: {e}");
    }
}

/// One tombstone for each id, all of the entity type `kind`.
pub fn tombstones_of(
    kind: rustconn_core::sync::SyncEntityType,
    ids: impl IntoIterator<Item = uuid::Uuid>,
) -> Vec<rustconn_core::sync::Tombstone> {
    ids.into_iter()
        .map(|id| rustconn_core::sync::Tombstone::new(kind, id))
        .collect()
}
