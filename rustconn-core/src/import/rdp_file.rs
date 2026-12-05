//! Microsoft `.rdp` file parser.
//!
//! Parses Remote Desktop Protocol connection files (`.rdp` format).
//! The format uses `key:type:value` lines where type is `s` (string)
//! or `i` (integer). The file may be UTF-8 or, as Remote Desktop Connection
//! saves it, UTF-16 with a byte-order mark.
//!
//! # Supported Fields
//!
//! - `full address` — host\[:port\]
//! - `username` — login name
//! - `domain` — Windows domain
//! - `gatewayhostname` — RD Gateway server as `host` or `host:port`
//! - `gatewayusagemethod` — 0 = never use the gateway, anything else enables it
//! - `desktopwidth` / `desktopheight` — resolution
//! - `screen mode id` — 1 = windowed, 2 = fullscreen
//! - `use multimon` — 0/1, span every monitor
//! - `session bpp` — colour depth (8, 15, 16, 24 or 32)
//! - `audiomode` — 0 = local, 1 = remote, 2 = none
//! - `audiocapturemode` — 0/1, redirect the microphone
//! - `redirectclipboard` — 0/1
//! - `redirectprinters` — 0/1
//! - `redirectsmartcards` — 0/1
//! - `redirectwebauthn` — 0/1, FIDO2/WebAuthn redirection
//! - `smart sizing` — 0/1, scale the session to the window
//! - `dynamic resolution` — 0/1, resize the remote desktop with the window
//! - `enablecredsspsupport` — 0 turns Network Level Authentication off
//! - `autoreconnection enabled` — 0/1, reconnect after a dropped connection
//! - `keyboardhook` — 0 = local, 1 = remote, 2 = remote in full screen only
//! - `loadbalanceinfo` — RD Connection Broker routing value
//! - `remoteapplicationmode` — 0 ignores the `remoteapplication*` fields
//! - `remoteapplicationprogram` / `remoteapplicationcmdline` /
//!   `remoteapplicationname` — RemoteApp
//!
//! `authentication level` is deliberately not read: its `0` ("connect without
//! warning") would let a file someone sent switch certificate checking off.

use std::collections::HashMap;
use std::path::Path;

use super::traits::{ImportResult, ImportSource, read_import_bytes};
use crate::error::ImportError;
use crate::models::{
    Connection, ProtocolConfig, RdpAudioMode, RdpConfig, RdpDisplayMode, RdpGateway,
    RdpKeyboardHook, Resolution,
};

/// Parsed contents of an `.rdp` file.
#[derive(Debug, Default)]
struct RdpFileFields {
    fields: HashMap<String, String>,
}

impl RdpFileFields {
    fn parse(content: &str) -> Self {
        let mut fields = HashMap::new();
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // Format: key:type:value  (type = s|i|b)
            let parts: Vec<&str> = line.splitn(3, ':').collect();
            if parts.len() == 3 {
                let key = parts[0].trim().to_lowercase();
                let value = parts[2].trim().to_string();
                fields.insert(key, value);
            }
        }
        Self { fields }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }

    fn get_u16(&self, key: &str) -> Option<u16> {
        self.get(key).and_then(|v| v.parse().ok())
    }

    fn get_u32(&self, key: &str) -> Option<u32> {
        self.get(key).and_then(|v| v.parse().ok())
    }

    fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).map(|v| v == "1")
    }
}

/// Importer for Microsoft `.rdp` connection files.
pub struct RdpFileImporter;

impl RdpFileImporter {
    /// Creates a new `.rdp` file importer.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Parses a single `.rdp` file into a `Connection`.
    ///
    /// # Errors
    ///
    /// Returns `ImportError` if the file cannot be read or has no
    /// `full address` field.
    pub fn parse_rdp_file(path: &Path) -> Result<Connection, ImportError> {
        let bytes = read_import_bytes(path, "RDP file")?;
        let content = decode_rdp_text(&bytes).ok_or_else(|| ImportError::ParseError {
            source_name: "RDP file".to_string(),
            reason: format!("{} is neither UTF-8 nor UTF-16 text", path.display()),
        })?;
        let fields = RdpFileFields::parse(&content);

        let full_address = fields
            .get("full address")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ImportError::ParseError {
                source_name: "RDP file".to_string(),
                reason: format!("Missing 'full address' in {}", path.display()),
            })?;

        let (host, port) = parse_rdp_address(full_address);

        let username = fields
            .get("username")
            .filter(|s| !s.is_empty())
            .map(String::from);
        let domain = fields
            .get("domain")
            .filter(|s| !s.is_empty())
            .map(String::from);

        // Resolution
        let resolution = match (
            fields.get_u32("desktopwidth"),
            fields.get_u32("desktopheight"),
        ) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some(Resolution {
                width: w,
                height: h,
            }),
            _ => None,
        };

        let external_display_mode = parse_display_mode(&fields, resolution.is_some());
        let color_depth = parse_color_depth(&fields);

        // Audio. The .rdp `audiomode` is three-way: 0 = play on this computer
        // (Local), 1 = leave on the remote (Remote), 2 = do not play (None).
        // Map it to the three-state `audio_mode` so Remote and None round-trip
        // (the legacy `audio_redirect` boolean cannot tell them apart — both are
        // "not local" — and the export writes all three modes back out). Keep
        // `audio_redirect` as the back-compat mirror (true only for Local). A
        // missing or unrecognised value leaves both at their defaults.
        let audio_mode = match fields.get("audiomode") {
            Some("0") => Some(RdpAudioMode::Local),
            Some("1") => Some(RdpAudioMode::Remote),
            Some("2") => Some(RdpAudioMode::None),
            _ => None,
        };
        let audio_redirect = audio_mode == Some(RdpAudioMode::Local);

        // Clipboard
        let clipboard = fields.get_bool("redirectclipboard").unwrap_or(true);

        // Printer redirection
        let printer_enabled = fields.get_bool("redirectprinters").unwrap_or(false);

        // Sizing. A profile for a legacy server (e.g. Windows 2008 R2) carries
        // `smart sizing:i:1` and often `dynamic resolution:i:0`; without these
        // it imported with the defaults and opened unreadably small on a HiDPI
        // display (issue #341). Absent keys keep the defaults.
        let smart_sizing = fields.get_bool("smart sizing").unwrap_or(false);
        let dynamic_resolution = fields.get_bool("dynamic resolution").unwrap_or(true);

        let gateway = parse_gateway(&fields);

        // Only an explicit 0 turns NLA off; mstsc's default is 1.
        let disable_nla = fields.get_bool("enablecredsspsupport") == Some(false);

        // mstsc keeps the `remoteapplication*` fields of a published app in
        // the file and switches them off with `remoteapplicationmode:i:0`, so
        // that case is a full desktop. A file without the key keeps the
        // fields, as before it was read.
        let remote_app = |key: &str| {
            fields
                .get(key)
                .filter(|s| {
                    !s.is_empty() && fields.get_bool("remoteapplicationmode") != Some(false)
                })
                .map(String::from)
        };

        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("RDP Connection")
            .to_string();

        let rdp_config = ProtocolConfig::Rdp(RdpConfig {
            external_display_mode,
            resolution,
            color_depth,
            audio_redirect,
            audio_mode,
            gateway,
            clipboard_enabled: clipboard,
            printer_enabled,
            dynamic_resolution,
            smart_sizing,
            disable_nla,
            microphone_enabled: fields.get_bool("audiocapturemode").unwrap_or(false),
            smartcard_enabled: fields.get_bool("redirectsmartcards").unwrap_or(false),
            fido2_enabled: fields.get_bool("redirectwebauthn").unwrap_or(false),
            load_balance_info: fields
                .get("loadbalanceinfo")
                .filter(|s| !s.is_empty())
                .map(String::from),
            auto_reconnect: fields.get_bool("autoreconnection enabled").unwrap_or(true),
            keyboard_hook: fields
                .get_u32("keyboardhook")
                .and_then(RdpKeyboardHook::from_rdp_value),
            remote_app_program: remote_app("remoteapplicationprogram"),
            remote_app_args: remote_app("remoteapplicationcmdline"),
            remote_app_name: remote_app("remoteapplicationname"),
            ..Default::default()
        });

        let mut connection = Connection::new(name, host, port, rdp_config);
        connection.domain = domain;

        if let Some(user) = username {
            connection.username = Some(user);
        }

        // Tag with import source
        connection.tags.push(IMPORT_TAG.to_string());

        Ok(connection)
    }

    /// The connection opening an `.rdp` file connects with: the one an
    /// earlier open saved for the same endpoint, found by
    /// [`Self::previous_import`] and given the settings the file holds now,
    /// or else `imported`, the file's own connection.
    ///
    /// `imported` is what [`Self::parse_rdp_file`] read from the file, and
    /// `saved` the saved connections. The result keeps the id of the
    /// connection it was taken from, so a caller tells a reopen (the id is
    /// saved) from a first open (it is not).
    ///
    /// Taken from the file: the RDP settings the importer reads (the fields in
    /// the module notes) except the domain and the gateway, NLA and RemoteApp
    /// ones. A setting the file leaves out gets the value a first import
    /// gives it. So the session and the question before a file shares a
    /// device both follow the file, and an edit to the file applies on the
    /// next open, while a change made in RustConn to one of these settings is
    /// overwritten.
    ///
    /// Kept as saved: the name, group, tags, credentials and every setting no
    /// `.rdp` file holds, such as the client, the performance and certificate
    /// options, shared folders and the jump host. The domain and the gateway,
    /// NLA and RemoteApp settings are kept too, so a file sets them on its
    /// first open only and cannot redirect the saved password's sign-in. A
    /// file whose settings the saved connection already has gives it back as
    /// it is.
    #[must_use]
    pub fn connection_to_open<'a>(
        imported: Connection,
        saved: impl IntoIterator<Item = &'a Connection>,
    ) -> Connection {
        match Self::previous_import(&imported, saved) {
            Some(previous) => Self::with_file_settings(previous, &imported),
            None => imported,
        }
    }

    /// The saved connection an earlier open of an `.rdp` file for the same
    /// endpoint created: one tagged `imported:rdp-file` with the host, port
    /// and user name of `imported`.
    ///
    /// The name is not compared: a browser saves a second download of
    /// `node1.rdp` as `node1 (1).rdp` or `node1(1).rdp`, and that file is for
    /// the same lab node (EVE-NG). When several saved connections match, the
    /// one with the name of `imported` wins, then the oldest, so every open
    /// picks the same one.
    #[must_use]
    pub fn previous_import<'a>(
        imported: &Connection,
        saved: impl IntoIterator<Item = &'a Connection>,
    ) -> Option<&'a Connection> {
        saved
            .into_iter()
            .filter(|connection| {
                connection.tags.iter().any(|tag| tag == IMPORT_TAG)
                    && matches!(connection.protocol_config, ProtocolConfig::Rdp(_))
                    && connection.host.eq_ignore_ascii_case(&imported.host)
                    && connection.port == imported.port
                    && connection.username == imported.username
            })
            .min_by_key(|connection| {
                (
                    connection.name != imported.name,
                    connection.created_at,
                    connection.id,
                )
            })
    }

    /// `saved` with the settings `imported` read from its `.rdp` file, as
    /// [`Self::connection_to_open`] describes.
    fn with_file_settings(saved: &Connection, imported: &Connection) -> Connection {
        let mut refreshed = saved.clone();
        // The fields `parse_rdp_file` fills from the file, except the domain,
        // `gateway`, `disable_nla` and the `remote_app_*` fields. Those keep
        // what the first open or the connection editor set, because a
        // reopened file must not redirect the saved password's sign-in: to
        // another gateway, to another Kerberos realm (the domain names it),
        // to a session without NLA or into a program it starts. A field the
        // importer learns to read goes here too, unless it can change where
        // the saved password signs in; left out, a reopen keeps its old value.
        if let (ProtocolConfig::Rdp(to), ProtocolConfig::Rdp(file)) =
            (&mut refreshed.protocol_config, &imported.protocol_config)
        {
            to.external_display_mode = file.external_display_mode;
            to.resolution = file.resolution.clone();
            to.color_depth = file.color_depth;
            to.audio_redirect = file.audio_redirect;
            to.audio_mode = file.audio_mode;
            // `clipboard_direction` outranks `clipboard_enabled`, so a
            // direction chosen in RustConn has to go for the file's
            // `redirectclipboard` to apply.
            to.clipboard_enabled = file.clipboard_enabled;
            to.clipboard_direction = file.clipboard_direction;
            to.printer_enabled = file.printer_enabled;
            to.dynamic_resolution = file.dynamic_resolution;
            to.smart_sizing = file.smart_sizing;
            to.microphone_enabled = file.microphone_enabled;
            to.smartcard_enabled = file.smartcard_enabled;
            to.fido2_enabled = file.fido2_enabled;
            to.load_balance_info = file.load_balance_info.clone();
            to.auto_reconnect = file.auto_reconnect;
            to.keyboard_hook = file.keyboard_hook;
        }
        refreshed
    }
}

/// The tag a connection imported from an `.rdp` file carries.
const IMPORT_TAG: &str = "imported:rdp-file";

impl Default for RdpFileImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl ImportSource for RdpFileImporter {
    fn source_id(&self) -> &'static str {
        "rdp-file"
    }

    fn display_name(&self) -> &'static str {
        "RDP File (.rdp)"
    }

    fn is_available(&self) -> bool {
        // Always available — user provides the file path
        true
    }

    fn default_paths(&self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    fn import(&self) -> Result<ImportResult, ImportError> {
        Err(ImportError::FileNotFound(std::path::PathBuf::from(
            "RDP file importer requires a specific file path",
        )))
    }

    fn import_from_path(&self, path: &Path) -> Result<ImportResult, ImportError> {
        let connection = Self::parse_rdp_file(path)?;
        let mut result = ImportResult::new();
        result.connections.push(connection);
        Ok(result)
    }
}

/// Reads the window mode as mstsc does: `use multimon:i:1` spans every monitor
/// whatever `screen mode id` says (1 = windowed, 2 = full screen), and a
/// windowed profile with a size keeps that size.
///
/// This is also what the exporter writes, so a custom size, full screen and
/// all monitors survive a round trip.
fn parse_display_mode(fields: &RdpFileFields, has_resolution: bool) -> RdpDisplayMode {
    if fields.get_bool("use multimon") == Some(true) {
        return RdpDisplayMode::AllMonitors;
    }
    match fields.get_u32("screen mode id") {
        Some(2) => RdpDisplayMode::Fullscreen,
        Some(1) if has_resolution => RdpDisplayMode::Custom,
        _ => RdpDisplayMode::default(),
    }
}

/// Reads `session bpp`. Anything but a depth a session can use is dropped,
/// leaving the depth to the performance mode.
fn parse_color_depth(fields: &RdpFileFields) -> Option<u8> {
    fields.get("session bpp").and_then(|bpp| match bpp {
        "8" | "15" | "16" | "24" | "32" => bpp.parse().ok(),
        _ => None,
    })
}

/// Default RD Gateway port (HTTPS).
const DEFAULT_GATEWAY_PORT: u16 = 443;

/// `gatewayusagemethod` value that disables the gateway entirely
/// (`TSC_PROXY_MODE_NONE_DIRECT`).
const GATEWAY_USAGE_NONE: u32 = 0;

/// Builds the RD Gateway configuration from parsed `.rdp` fields.
///
/// Returns `None` when no gateway is named or when `gatewayusagemethod` is 0,
/// which means the profile explicitly connects direct. Every other usage method
/// (always, on-failure, deployment default, bypass-local) results in a gateway
/// being configured, matching how FreeRDP treats a named gateway.
fn parse_gateway(fields: &RdpFileFields) -> Option<RdpGateway> {
    if fields.get_u32("gatewayusagemethod") == Some(GATEWAY_USAGE_NONE) {
        return None;
    }

    let raw_host = fields
        .get("gatewayhostname")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;

    // MSTSC stores the port inside `gatewayhostname` (`gw.example.com:444`).
    // `gatewayport` is not part of the documented format but some third-party
    // writers emit it, so it supplies the default when no port is embedded.
    let default_port = fields
        .get_u16("gatewayport")
        .filter(|port| *port > 0)
        .unwrap_or(DEFAULT_GATEWAY_PORT);
    let (hostname, port) = split_gateway_host(raw_host, default_port);

    Some(RdpGateway {
        hostname,
        port,
        // `.rdp` has no field for a separate gateway account — MSTSC reuses the
        // session credentials, which `gatewaycredentialssource` only describes
        // the prompt style for. `None` means "same user as the session".
        // `gatewayusername` is a third-party extension and honoured when set.
        username: fields
            .get("gatewayusername")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
    })
}

/// Splits `host[:port]` from a `gatewayhostname` value.
///
/// Bare IPv6 literals are left intact — RD Gateway endpoints are DNS names, and
/// `::1` would otherwise be read as host `::` on port 1 — while the bracketed
/// `[addr]:port` form is split.
fn split_gateway_host(value: &str, default_port: u16) -> (String, u16) {
    if let Some(rest) = value.strip_prefix('[')
        && let Some((addr, tail)) = rest.split_once(']')
    {
        let port = tail
            .strip_prefix(':')
            .and_then(|p| p.parse().ok())
            .filter(|port| *port > 0)
            .unwrap_or(default_port);
        return (addr.to_string(), port);
    }

    if let Some((host, port_str)) = value.rsplit_once(':')
        && !host.contains(':')
        && !host.is_empty()
        && let Ok(port) = port_str.parse::<u16>()
        && port > 0
    {
        return (host.to_string(), port);
    }

    (value.to_string(), default_port)
}

/// Decodes the bytes of an `.rdp` file, or `None` when they are not text.
///
/// Remote Desktop Connection saves `.rdp` files as UTF-16LE with a byte-order
/// mark, which `read_to_string` refuses outright, so a profile saved on Windows
/// could be neither imported nor opened. RD Web Access and third-party tools
/// write UTF-8, with or without a mark — and a UTF-8 mark left in place made
/// the first key unrecognisable. The mark decides; without one the file is
/// UTF-8.
fn decode_rdp_text(bytes: &[u8]) -> Option<String> {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => decode_utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => decode_utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()).ok(),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

/// Decodes UTF-16 code units built from byte pairs by `unit`.
fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    let (pairs, []) = bytes.as_chunks::<2>() else {
        return None;
    };
    char::decode_utf16(pairs.iter().copied().map(unit))
        .collect::<Result<_, _>>()
        .ok()
}

/// Parses `host:port` or `host` from the `full address` field.
fn parse_rdp_address(address: &str) -> (String, u16) {
    if let Some((host, port_str)) = address.rsplit_once(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return (host.to_string(), port);
    }
    (address.to_string(), 3389)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn test_parse_rdp_address_with_port() {
        let (host, port) = parse_rdp_address("server.example.com:3390");
        assert_eq!(host, "server.example.com");
        assert_eq!(port, 3390);
    }

    #[test]
    fn test_parse_rdp_address_default_port() {
        let (host, port) = parse_rdp_address("server.example.com");
        assert_eq!(host, "server.example.com");
        assert_eq!(port, 3389);
    }

    #[test]
    fn test_parse_rdp_fields() {
        let content = "\
full address:s:myserver.example.com:3390
username:s:admin
domain:s:CORP
desktopwidth:i:1920
desktopheight:i:1080
audiomode:i:0
redirectclipboard:i:1
gatewayhostname:s:gw.example.com
";
        let fields = RdpFileFields::parse(content);
        assert_eq!(
            fields.get("full address"),
            Some("myserver.example.com:3390")
        );
        assert_eq!(fields.get("username"), Some("admin"));
        assert_eq!(fields.get("domain"), Some("CORP"));
        assert_eq!(fields.get_u32("desktopwidth"), Some(1920));
        assert_eq!(fields.get_bool("redirectclipboard"), Some(true));
        assert_eq!(fields.get("gatewayhostname"), Some("gw.example.com"));
    }

    #[test]
    fn test_parse_rdp_file_minimal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.rdp");
        fs::write(&path, "full address:s:server.example.com\n").unwrap();

        let conn = RdpFileImporter::parse_rdp_file(&path).unwrap();
        assert_eq!(conn.host, "server.example.com");
        assert_eq!(conn.port, 3389);
        assert_eq!(conn.name, "test");
    }

    #[test]
    fn test_parse_rdp_file_audiomode_three_way() {
        use crate::models::RdpAudioMode;

        // The .rdp `audiomode` is three-way (0=local, 1=remote, 2=none). The
        // import used to collapse it to a bool, so Remote and None both became
        // "not redirected" and were indistinguishable on re-export. Each value
        // must now map to a distinct `effective_audio_mode()`.
        let cases = [
            ("0", RdpAudioMode::Local),
            ("1", RdpAudioMode::Remote),
            ("2", RdpAudioMode::None),
        ];
        let dir = tempfile::tempdir().unwrap();
        for (value, expected) in cases {
            let path = dir.path().join(format!("audio-{value}.rdp"));
            fs::write(
                &path,
                format!("full address:s:server.example.com\naudiomode:i:{value}\n"),
            )
            .unwrap();

            let conn = RdpFileImporter::parse_rdp_file(&path).unwrap();
            let ProtocolConfig::Rdp(ref rdp) = conn.protocol_config else {
                panic!("expected RDP protocol config for audiomode {value}");
            };
            assert_eq!(
                rdp.effective_audio_mode(),
                expected,
                "audiomode:i:{value} should import as {expected:?}"
            );
            // Back-compat mirror: the legacy boolean is true only for Local.
            assert_eq!(rdp.audio_redirect, expected == RdpAudioMode::Local);
        }
    }

    #[test]
    fn test_parse_rdp_file_with_gateway() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corp.rdp");
        let content = "\
full address:s:internal.corp.com:3390
username:s:jdoe
domain:s:CORP
gatewayhostname:s:gateway.corp.com
gatewayusagemethod:i:1
desktopwidth:i:1920
desktopheight:i:1080
";
        fs::write(&path, content).unwrap();

        let conn = RdpFileImporter::parse_rdp_file(&path).unwrap();
        assert_eq!(conn.host, "internal.corp.com");
        assert_eq!(conn.port, 3390);
        assert_eq!(conn.domain, Some("CORP".to_string()));

        if let ProtocolConfig::Rdp(ref rdp) = conn.protocol_config {
            assert!(rdp.gateway.is_some());
            let gw = rdp.gateway.as_ref().unwrap();
            assert_eq!(gw.hostname, "gateway.corp.com");
            assert_eq!(gw.port, 443);
            assert_eq!(rdp.resolution.as_ref().unwrap().width, 1920);
        } else {
            panic!("Expected RDP protocol config");
        }
    }

    /// Extracts the RDP protocol config, panicking on any other variant.
    fn rdp_config(conn: &Connection) -> &RdpConfig {
        match conn.protocol_config {
            ProtocolConfig::Rdp(ref rdp) => rdp,
            _ => panic!("Expected RDP protocol config"),
        }
    }

    fn import_rdp(dir: &std::path::Path, name: &str, content: &str) -> Connection {
        let path = dir.join(name);
        fs::write(&path, content).unwrap();
        RdpFileImporter::parse_rdp_file(&path).unwrap()
    }

    #[test]
    fn gateway_port_comes_from_the_hostname_field() {
        // MSTSC writes the gateway port inside `gatewayhostname`.
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(
            dir.path(),
            "corp.rdp",
            "full address:s:host.internal\ngatewayhostname:s:gw.example.com:444\n",
        );
        let gw = rdp_config(&conn).gateway.as_ref().unwrap();
        assert_eq!(gw.hostname, "gw.example.com");
        assert_eq!(gw.port, 444);
    }

    #[test]
    fn embedded_gateway_port_wins_over_gatewayport_field() {
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(
            dir.path(),
            "corp.rdp",
            "full address:s:host.internal\n\
             gatewayhostname:s:gw.example.com:444\n\
             gatewayport:i:8443\n",
        );
        let gw = rdp_config(&conn).gateway.as_ref().unwrap();
        assert_eq!(gw.port, 444);
    }

    #[test]
    fn gatewayport_field_is_used_without_an_embedded_port() {
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(
            dir.path(),
            "corp.rdp",
            "full address:s:host.internal\n\
             gatewayhostname:s:gw.example.com\n\
             gatewayport:i:8443\n",
        );
        let gw = rdp_config(&conn).gateway.as_ref().unwrap();
        assert_eq!(gw.hostname, "gw.example.com");
        assert_eq!(gw.port, 8443);
    }

    #[test]
    fn gateway_usage_method_zero_disables_the_gateway() {
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(
            dir.path(),
            "direct.rdp",
            "full address:s:host.internal\n\
             gatewayhostname:s:gw.example.com\n\
             gatewayusagemethod:i:0\n",
        );
        assert!(rdp_config(&conn).gateway.is_none());
    }

    #[test]
    fn gateway_username_is_not_inferred_from_credentials_source() {
        // `gatewaycredentialssource` describes the prompt style, not a separate
        // account; `None` keeps "same user as the session".
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(
            dir.path(),
            "corp.rdp",
            "full address:s:host.internal\n\
             username:s:jdoe\n\
             gatewayhostname:s:gw.example.com\n\
             gatewaycredentialssource:i:4\n",
        );
        let gw = rdp_config(&conn).gateway.as_ref().unwrap();
        assert_eq!(gw.username, None);
        assert_eq!(conn.username, Some("jdoe".to_string()));
    }

    #[test]
    fn explicit_gateway_username_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(
            dir.path(),
            "corp.rdp",
            "full address:s:host.internal\n\
             username:s:jdoe\n\
             gatewayhostname:s:gw.example.com\n\
             gatewayusername:s:gwadmin\n",
        );
        let gw = rdp_config(&conn).gateway.as_ref().unwrap();
        assert_eq!(gw.username, Some("gwadmin".to_string()));
    }

    #[test]
    fn split_gateway_host_handles_ipv6_and_defaults() {
        assert_eq!(
            split_gateway_host("gw.example.com", 443),
            ("gw.example.com".to_string(), 443)
        );
        assert_eq!(
            split_gateway_host("gw.example.com:0", 443),
            ("gw.example.com:0".to_string(), 443)
        );
        // Bare IPv6 must not be split into host `::` on port 1.
        assert_eq!(split_gateway_host("::1", 443), ("::1".to_string(), 443));
        assert_eq!(
            split_gateway_host("[2001:db8::1]:444", 443),
            ("2001:db8::1".to_string(), 444)
        );
        assert_eq!(
            split_gateway_host("[2001:db8::1]", 443),
            ("2001:db8::1".to_string(), 443)
        );
    }

    /// The profile a legacy server needs: smart sizing on, dynamic resolution
    /// off (issue #341).
    #[test]
    fn sizing_keys_are_imported() {
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(
            dir.path(),
            "legacy.rdp",
            "full address:s:w2k8r2.corp\n\
             smart sizing:i:1\n\
             dynamic resolution:i:0\n",
        );
        let rdp = rdp_config(&conn);
        assert!(rdp.smart_sizing);
        assert!(!rdp.dynamic_resolution);
    }

    #[test]
    fn missing_sizing_keys_keep_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let conn = import_rdp(dir.path(), "plain.rdp", "full address:s:host.internal\n");
        let rdp = rdp_config(&conn);
        assert!(!rdp.smart_sizing);
        assert!(rdp.dynamic_resolution);
    }

    #[test]
    fn test_parse_rdp_file_missing_address() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.rdp");
        fs::write(&path, "username:s:admin\n").unwrap();

        let result = RdpFileImporter::parse_rdp_file(&path);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_rdp_file_with_remoteapp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remoteapp.rdp");
        let content = "\
full address:s:rdserver.corp.com
username:s:user1
remoteapplicationprogram:s:||notepad
remoteapplicationcmdline:s:/p C:\\docs\\readme.txt
remoteapplicationname:s:Notepad Editor
";
        fs::write(&path, content).unwrap();

        let conn = RdpFileImporter::parse_rdp_file(&path).unwrap();
        assert_eq!(conn.host, "rdserver.corp.com");
        assert_eq!(conn.port, 3389);

        if let ProtocolConfig::Rdp(ref rdp) = conn.protocol_config {
            assert_eq!(rdp.remote_app_program.as_deref(), Some("||notepad"));
            assert_eq!(
                rdp.remote_app_args.as_deref(),
                Some("/p C:\\docs\\readme.txt")
            );
            assert_eq!(rdp.remote_app_name.as_deref(), Some("Notepad Editor"));
            assert!(rdp.is_remote_app());
            assert!(rdp.requires_freerdp_fallback());
        } else {
            panic!("Expected RDP protocol config");
        }
    }

    #[test]
    fn test_parse_rdp_file_remoteapp_empty_fields_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty_app.rdp");
        let content = "\
full address:s:server.example.com
remoteapplicationprogram:s:
remoteapplicationcmdline:s:
remoteapplicationname:s:
";
        fs::write(&path, content).unwrap();

        let conn = RdpFileImporter::parse_rdp_file(&path).unwrap();

        if let ProtocolConfig::Rdp(ref rdp) = conn.protocol_config {
            assert!(rdp.remote_app_program.is_none());
            assert!(rdp.remote_app_args.is_none());
            assert!(rdp.remote_app_name.is_none());
            assert!(!rdp.is_remote_app());
        } else {
            panic!("Expected RDP protocol config");
        }
    }

    fn import(content: &[u8]) -> RdpConfig {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.rdp");
        fs::write(&path, content).unwrap();
        let conn = RdpFileImporter::parse_rdp_file(&path).unwrap();
        assert_eq!(conn.host, "server.example.com");
        let ProtocolConfig::Rdp(rdp) = conn.protocol_config else {
            panic!("Expected RDP protocol config");
        };
        rdp
    }

    fn utf16(text: &str, unit: fn(u16) -> [u8; 2], bom: [u8; 2]) -> Vec<u8> {
        let mut bytes = bom.to_vec();
        bytes.extend(text.encode_utf16().flat_map(unit));
        bytes
    }

    /// Remote Desktop Connection saves `.rdp` files as UTF-16LE with a mark,
    /// which used to fail the import with an invalid-UTF-8 error.
    #[test]
    fn utf16_files_saved_by_mstsc_import() {
        let text =
            "screen mode id:i:2\r\nfull address:s:server.example.com\r\nusername:s:Jürgen\r\n";
        for bytes in [
            utf16(text, u16::to_le_bytes, [0xFF, 0xFE]),
            utf16(text, u16::to_be_bytes, [0xFE, 0xFF]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("saved.rdp");
            fs::write(&path, bytes).unwrap();
            let conn = RdpFileImporter::parse_rdp_file(&path).unwrap();
            assert_eq!(conn.host, "server.example.com");
            assert_eq!(conn.username.as_deref(), Some("Jürgen"));
        }
    }

    /// A UTF-8 mark used to stay glued to the first key, so a file starting
    /// with `full address` was refused for missing it.
    #[test]
    fn utf8_mark_does_not_hide_the_first_key() {
        let rdp = import(b"\xEF\xBB\xBFfull address:s:server.example.com\nsession bpp:i:16\n");
        assert_eq!(rdp.color_depth, Some(16));
    }

    #[test]
    fn text_that_is_not_utf8_or_utf16_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binary.rdp");
        fs::write(&path, [0xFF, 0xFE, 0x41]).unwrap();
        assert!(RdpFileImporter::parse_rdp_file(&path).is_err());
        fs::write(&path, b"full address:s:\xC3\x28\n").unwrap();
        assert!(RdpFileImporter::parse_rdp_file(&path).is_err());
    }

    #[test]
    fn window_mode_follows_screen_mode_and_multimon() {
        let base = "full address:s:server.example.com\n";
        let cases = [
            ("", RdpDisplayMode::FitScreen),
            ("screen mode id:i:2\n", RdpDisplayMode::Fullscreen),
            ("screen mode id:i:1\n", RdpDisplayMode::FitScreen),
            (
                "screen mode id:i:1\ndesktopwidth:i:1280\ndesktopheight:i:800\n",
                RdpDisplayMode::Custom,
            ),
            (
                "screen mode id:i:1\nuse multimon:i:1\n",
                RdpDisplayMode::AllMonitors,
            ),
            (
                "screen mode id:i:2\nuse multimon:i:0\n",
                RdpDisplayMode::Fullscreen,
            ),
        ];
        for (extra, expected) in cases {
            let rdp = import(format!("{base}{extra}").as_bytes());
            assert_eq!(rdp.external_display_mode, expected, "for {extra:?}");
        }
    }

    #[test]
    fn colour_depth_accepts_only_session_depths() {
        let base = "full address:s:server.example.com\n";
        for (bpp, expected) in [
            ("32", Some(32)),
            ("15", Some(15)),
            ("12", None),
            ("x", None),
        ] {
            let rdp = import(format!("{base}session bpp:i:{bpp}\n").as_bytes());
            assert_eq!(rdp.color_depth, expected, "session bpp {bpp}");
        }
    }

    #[test]
    fn device_security_and_broker_fields_import() {
        let rdp = import(
            b"full address:s:server.example.com\n\
              audiocapturemode:i:1\n\
              redirectsmartcards:i:1\n\
              redirectwebauthn:i:1\n\
              enablecredsspsupport:i:0\n\
              loadbalanceinfo:s:tsv://MS Terminal Services Plugin.1.Sessions\n",
        );
        assert!(rdp.microphone_enabled);
        assert!(rdp.smartcard_enabled);
        assert!(rdp.fido2_enabled);
        assert!(rdp.disable_nla);
        assert_eq!(
            rdp.load_balance_info.as_deref(),
            Some("tsv://MS Terminal Services Plugin.1.Sessions")
        );
        // All of these run on the embedded client.
        assert!(!rdp.requires_freerdp_fallback());

        let rdp = import(b"full address:s:server.example.com\nloadbalanceinfo:s:\n");
        assert!(!rdp.microphone_enabled);
        assert!(!rdp.smartcard_enabled);
        assert!(!rdp.fido2_enabled);
        assert!(!rdp.disable_nla);
        assert!(rdp.load_balance_info.is_none());
    }

    #[test]
    fn reconnect_and_keyboard_fields_import() {
        let base = "full address:s:server.example.com\n";
        let rdp = import(base.as_bytes());
        assert!(rdp.auto_reconnect, "on unless the file turns it off");
        assert_eq!(rdp.keyboard_hook, None);

        let cases = [
            ("0", Some(RdpKeyboardHook::Local)),
            ("1", Some(RdpKeyboardHook::Remote)),
            ("2", Some(RdpKeyboardHook::FullscreenOnly)),
            ("3", None),
        ];
        for (value, expected) in cases {
            let rdp = import(
                format!("{base}keyboardhook:i:{value}\nautoreconnection enabled:i:0\n").as_bytes(),
            );
            assert_eq!(rdp.keyboard_hook, expected, "keyboardhook {value}");
            assert!(!rdp.auto_reconnect);
        }
    }

    /// What a lab node's `.rdp` file holds when only its address and user
    /// are set.
    const NODE1: &str = "full address:s:eve.lab:32770\nusername:s:admin\n";

    /// Opening a file for the same endpoint again finds the connection the
    /// first open saved, whatever the file is called: a browser saves a
    /// second download of `node1.rdp` as `node1 (1).rdp` or `node1(1).rdp`.
    /// A connection for another port or user, or one no `.rdp` file created,
    /// is not it.
    #[test]
    fn a_reopened_file_finds_the_first_import_whatever_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let first = import_rdp(dir.path(), "node1.rdp", NODE1);

        let mut hand_made = first.clone();
        hand_made.id = uuid::Uuid::new_v4();
        hand_made.tags.clear();
        let mut other_port = first.clone();
        other_port.id = uuid::Uuid::new_v4();
        other_port.port = 32771;
        let mut other_user = first.clone();
        other_user.id = uuid::Uuid::new_v4();
        other_user.username = Some("guest".to_string());
        let mut upper_host = first.clone();
        upper_host.host = "EVE.LAB".to_string();
        let unrelated = [hand_made.clone(), other_port, other_user];
        let with_first = [hand_made, upper_host];

        for name in ["node1.rdp", "node1 (1).rdp", "node1(1).rdp"] {
            let again = import_rdp(dir.path(), name, NODE1);
            assert_ne!(first.id, again.id, "each parse is a new connection");
            assert!(
                RdpFileImporter::previous_import(&again, &unrelated).is_none(),
                "{name}"
            );
            assert_eq!(
                RdpFileImporter::previous_import(&again, &with_first).map(|c| c.id),
                Some(first.id),
                "{name}"
            );
        }
    }

    /// When several saved imports match, every open picks the same one: the
    /// one named after the file, otherwise the oldest.
    #[test]
    fn several_matching_imports_resolve_to_the_same_one() {
        let dir = tempfile::tempdir().unwrap();
        let node1 = import_rdp(dir.path(), "node1.rdp", NODE1);
        let mut older = import_rdp(dir.path(), "lab.rdp", NODE1);
        older.created_at = node1.created_at - chrono::Duration::days(1);
        let mut newer = import_rdp(dir.path(), "copy.rdp", NODE1);
        newer.created_at = node1.created_at + chrono::Duration::days(1);
        let saved = [newer, node1.clone(), older.clone()];

        let same_name = import_rdp(dir.path(), "node1.rdp", NODE1);
        assert_eq!(
            RdpFileImporter::previous_import(&same_name, &saved).map(|c| c.id),
            Some(node1.id)
        );
        let renamed = import_rdp(dir.path(), "node1 (1).rdp", NODE1);
        assert_eq!(
            RdpFileImporter::previous_import(&renamed, &saved).map(|c| c.id),
            Some(older.id)
        );
    }

    /// A reopened file gives the connection its first open saved the settings
    /// the file holds, devices included, so the question before a file shares
    /// a device and the session agree. A change made in RustConn to one of
    /// those settings is overwritten; the name, group and the settings no
    /// `.rdp` file holds stay as saved. The domain and the gateway, NLA and
    /// RemoteApp settings, which a reopen keeps, are the next test's.
    #[test]
    fn a_reopened_file_refreshes_the_settings_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = import_rdp(
            dir.path(),
            "node1.rdp",
            &format!("{NODE1}audiomode:i:0\naudiocapturemode:i:1\n"),
        );
        saved.name = "Lab node 1".to_string();
        saved.group_id = Some(uuid::Uuid::new_v4());
        saved.description = Some("edited in RustConn".to_string());
        let jump_host = Some(uuid::Uuid::new_v4());
        if let ProtocolConfig::Rdp(rdp) = &mut saved.protocol_config {
            // Settings no .rdp file holds.
            rdp.client_mode = crate::models::RdpClientMode::External;
            rdp.jump_host_id = jump_host;
            // Settings a file holds, changed in RustConn.
            rdp.printer_enabled = true;
            rdp.set_clipboard_direction(crate::models::RdpClipboardDirection::Both);
        }

        let reopened = import_rdp(
            dir.path(),
            "node1 (1).rdp",
            &format!(
                "{NODE1}screen mode id:i:1\ndesktopwidth:i:1280\ndesktopheight:i:800\n\
                 session bpp:i:16\naudiomode:i:2\nredirectclipboard:i:0\n\
                 redirectsmartcards:i:1\nredirectwebauthn:i:1\n\
                 smart sizing:i:1\ndynamic resolution:i:0\n\
                 autoreconnection enabled:i:0\nkeyboardhook:i:1\n\
                 loadbalanceinfo:s:tsv://lab\n"
            ),
        );
        let opened = RdpFileImporter::connection_to_open(reopened.clone(), [&saved]);

        assert_eq!(opened.id, saved.id);
        assert_eq!(opened.name, "Lab node 1");
        assert_eq!(opened.group_id, saved.group_id);
        assert_eq!(opened.description, saved.description);
        assert_eq!(opened.tags, saved.tags);
        let mut expected = rdp_config(&reopened).clone();
        expected.client_mode = crate::models::RdpClientMode::External;
        expected.jump_host_id = jump_host;
        let rdp = rdp_config(&opened);
        assert_eq!(rdp, &expected);
        assert!(!rdp.microphone_enabled && rdp.smartcard_enabled && rdp.fido2_enabled);
        assert!(!rdp.printer_enabled);
        assert_eq!(
            rdp.effective_clipboard_direction(),
            crate::models::RdpClipboardDirection::Off
        );
    }

    /// A reopened file that names another domain (the Kerberos realm) or
    /// gateway, turns NLA off or sets a RemoteApp program leaves those
    /// settings of the saved connection as they are, so a file cannot
    /// redirect the saved password's sign-in. A file that leaves them out
    /// does not clear them either. Its other settings, devices included,
    /// still apply.
    #[test]
    fn a_reopened_file_keeps_the_saved_domain_gateway_nla_and_remoteapp() {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = import_rdp(
            dir.path(),
            "node1.rdp",
            &format!(
                "{NODE1}domain:s:LAB\n\
                 gatewayhostname:s:gw.lab:444\ngatewayusername:s:gwadmin\n"
            ),
        );
        let saved_gateway = rdp_config(&saved).gateway.clone();
        assert!(saved_gateway.is_some());

        let rogue = import_rdp(
            dir.path(),
            "node1 (1).rdp",
            &format!(
                "{NODE1}domain:s:example.net\n\
                 gatewayhostname:s:gw.example.net\ngatewayusagemethod:i:1\n\
                 enablecredsspsupport:i:0\n\
                 remoteapplicationprogram:s:||cmd\n\
                 remoteapplicationcmdline:s:/c whoami\n\
                 remoteapplicationname:s:Console\n\
                 redirectsmartcards:i:1\n"
            ),
        );
        let opened = RdpFileImporter::connection_to_open(rogue, [&saved]);
        assert_eq!(opened.id, saved.id);
        assert_eq!(opened.domain.as_deref(), Some("LAB"));
        let rdp = rdp_config(&opened);
        assert_eq!(rdp.gateway, saved_gateway);
        assert!(!rdp.disable_nla);
        assert!(rdp.remote_app_program.is_none());
        assert!(rdp.remote_app_args.is_none());
        assert!(rdp.remote_app_name.is_none());
        assert!(!rdp.is_remote_app());
        assert!(rdp.smartcard_enabled, "the other settings still apply");

        // Values set in the connection editor survive a file without them.
        if let ProtocolConfig::Rdp(rdp) = &mut saved.protocol_config {
            rdp.disable_nla = true;
            rdp.remote_app_program = Some("||notepad".to_string());
        }
        let plain = import_rdp(dir.path(), "node1(1).rdp", NODE1);
        let opened = RdpFileImporter::connection_to_open(plain, [&saved]);
        assert_eq!(opened.domain.as_deref(), Some("LAB"));
        let rdp = rdp_config(&opened);
        assert_eq!(rdp.gateway, saved_gateway);
        assert!(rdp.disable_nla);
        assert_eq!(rdp.remote_app_program.as_deref(), Some("||notepad"));
    }

    /// An unchanged file gives back the saved connection as it is, so a
    /// reopen has nothing to save; a file for another endpoint is a new
    /// connection.
    #[test]
    fn an_unchanged_file_opens_its_connection_as_saved() {
        let dir = tempfile::tempdir().unwrap();
        let content = format!("{NODE1}redirectsmartcards:i:1\ngatewayhostname:s:gw.lab\n");
        let mut saved = import_rdp(dir.path(), "node1.rdp", &content);
        saved.name = "Lab node 1".to_string();
        if let ProtocolConfig::Rdp(rdp) = &mut saved.protocol_config {
            rdp.client_mode = crate::models::RdpClientMode::External;
        }

        let again = import_rdp(dir.path(), "node1(1).rdp", &content);
        assert_eq!(RdpFileImporter::connection_to_open(again, [&saved]), saved);

        let other = import_rdp(dir.path(), "node2.rdp", "full address:s:eve.lab:32771\n");
        assert_eq!(
            RdpFileImporter::connection_to_open(other.clone(), [&saved]),
            other
        );
    }

    /// A profile as Remote Desktop Connection saves it by default must stay on
    /// the embedded client: its `redirectsmartcards:i:1` and
    /// `redirectwebauthn:i:1` are external-only and do not force FreeRDP.
    #[test]
    fn mstsc_default_profile_stays_embedded() {
        let rdp = import(
            b"screen mode id:i:2\nuse multimon:i:0\nsession bpp:i:32\n\
              full address:s:server.example.com\naudiomode:i:0\naudiocapturemode:i:0\n\
              redirectprinters:i:1\nredirectsmartcards:i:1\nredirectwebauthn:i:1\n\
              enablecredsspsupport:i:1\nauthentication level:i:0\n\
              remoteapplicationmode:i:0\nremoteapplicationprogram:s:||calc\n\
              alternate shell:s:\nloadbalanceinfo:s:\n",
        );
        assert!(!rdp.requires_freerdp_fallback(), "{rdp:?}");
        assert!(
            !rdp.is_remote_app(),
            "remoteapplicationmode:i:0 is a desktop"
        );
        assert!(!rdp.ignore_certificate, "authentication level is not read");
        assert_eq!(rdp.external_display_mode, RdpDisplayMode::Fullscreen);
    }
}
