//! Login entries of an external vault, as the connection dialog lists them.
//!
//! Bitwarden, 1Password, Passbolt, Proton Pass, `pass` and `KeePass` files hold
//! entries the user made outside `RustConn`: a title, a username, a URL and a
//! password. A connection can read its password from one of them
//! ([`crate::models::VaultEntryRef`]), and a new connection can be filled in
//! from one ([`ConnectionHint`]). The [`crate::secret::SecretBackend`] trait
//! lists them ([`list_login_entries`]), reads the non-secret details of one
//! ([`entry_details`]) and its credentials ([`retrieve_entry`]).
//!
//! The stores `RustConn` keeps for itself (the system keyring, the encrypted
//! files) hold only the passwords it saved for its own connections, and the
//! `KeePassXC` browser protocol answers only for a given URL, so neither lists
//! entries.
//!
//! [`list_login_entries`]: crate::secret::SecretBackend::list_login_entries
//! [`entry_details`]: crate::secret::SecretBackend::entry_details
//! [`retrieve_entry`]: crate::secret::SecretBackend::retrieve_entry

use crate::models::ProtocolType;

/// Refuses an entry id that is not safe to hand to a vault's command line
/// tool ([`crate::models::VaultEntryRef::id_is_safe`]): every backend that
/// runs one checks the id this way before it reaches the command.
///
/// # Errors
/// [`crate::error::SecretError::RetrieveFailed`] for such an id.
pub(crate) fn check_entry_id(id: &str) -> crate::error::SecretResult<()> {
    if crate::models::VaultEntryRef::id_is_safe(id) {
        Ok(())
    } else {
        Err(crate::error::SecretError::RetrieveFailed(
            "the chosen vault entry has an invalid id; choose it again".into(),
        ))
    }
}

/// A login entry of the vault, as the connection dialog lists it to choose
/// from. No password: listing never needs one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultEntrySummary {
    /// The backend's own id for the entry, which survives a rename.
    pub id: String,
    /// The entry's title.
    pub name: String,
    /// Its login username, if the listing carries it.
    pub username: Option<String>,
    /// The host of its first URL, if the listing carries one: tells apart
    /// entries of one title.
    pub host: Option<String>,
    /// Its first URL as written in the vault, if the listing carries one.
    pub url: Option<String>,
    /// Where it sits in the vault when that is worth showing: a Bitwarden
    /// organization, a 1Password or Proton Pass vault, a `KeePass` group.
    /// `None` in the personal vault or at the top.
    pub organization: Option<String>,
}

impl VaultEntrySummary {
    /// An entry with only an id and a title; the other fields empty.
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            username: None,
            host: None,
            url: None,
            organization: None,
        }
    }

    /// Sets the URL, and the host from it.
    #[must_use]
    pub fn with_url(mut self, url: Option<String>) -> Self {
        let url = url.filter(|u| !u.trim().is_empty());
        self.host = url.as_deref().and_then(uri_host).map(str::to_owned);
        self.url = url;
        self
    }

    /// Sets the username; a blank one counts as none.
    #[must_use]
    pub fn with_username(mut self, username: Option<String>) -> Self {
        self.username = username.filter(|u| !u.trim().is_empty());
        self
    }

    /// The details this listing already carries.
    #[must_use]
    pub fn details(&self) -> EntryDetails {
        EntryDetails {
            username: self.username.clone(),
            url: self.url.clone(),
        }
    }
}

/// The non-secret details of one entry: what a new connection is filled in
/// from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryDetails {
    /// The login username.
    pub username: Option<String>,
    /// The first URL, as written in the vault.
    pub url: Option<String>,
}

/// What a new connection takes from a vault entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionHint {
    /// The connection's name: the entry's title.
    pub name: String,
    /// The host from the entry's URL; `None` when it has none.
    pub host: Option<String>,
    /// The port, when the URL names one.
    pub port: Option<u16>,
    /// The protocol, when the URL's scheme names one `RustConn` speaks.
    pub protocol: Option<ProtocolType>,
    /// The login username; the URL's user part when the entry has none.
    pub username: Option<String>,
}

impl ConnectionHint {
    /// The hint for `entry`, with its `details` (which may come from a second
    /// read when the listing does not carry them).
    #[must_use]
    pub fn new(entry: &VaultEntrySummary, details: &EntryDetails) -> Self {
        let url = details.url.as_deref().or(entry.url.as_deref());
        let parsed = url.map(parse_url).unwrap_or_default();
        let username = details
            .username
            .clone()
            .or_else(|| entry.username.clone())
            .or(parsed.user)
            .filter(|u| !u.trim().is_empty());
        Self {
            name: entry.name.trim().to_owned(),
            host: parsed.host.or_else(|| entry.host.clone()),
            port: parsed.port,
            protocol: parsed.protocol,
            username,
        }
    }
}

/// The parts of a URL a connection can use.
#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedUrl {
    host: Option<String>,
    port: Option<u16>,
    protocol: Option<ProtocolType>,
    user: Option<String>,
}

/// The protocol a URL scheme names, if `RustConn` speaks it.
fn scheme_protocol(scheme: &str) -> Option<ProtocolType> {
    Some(match scheme.to_ascii_lowercase().as_str() {
        "ssh" => ProtocolType::Ssh,
        "sftp" => ProtocolType::Sftp,
        "rdp" | "ms-rd" => ProtocolType::Rdp,
        "vnc" => ProtocolType::Vnc,
        "spice" => ProtocolType::Spice,
        "telnet" => ProtocolType::Telnet,
        "mosh" => ProtocolType::Mosh,
        "http" | "https" => ProtocolType::Web,
        "winrm" => ProtocolType::WinRm,
        _ => return None,
    })
}

/// Splits `ssh://user@host:2222/path`, `host:22`, `user@host`, `[::1]:22` or a
/// bare host into the parts a connection uses. A `https` URL keeps no port
/// unless it names one: the Web protocol's default is the right one.
fn parse_url(url: &str) -> ParsedUrl {
    let url = url.trim();
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, url),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user.split(':').next().unwrap_or(user)), host),
        None => (None, authority),
    };
    let (host, port) = if let Some(v6) = host_port.strip_prefix('[') {
        let (host, after) = v6.split_once(']').unwrap_or((v6, ""));
        (host, after.strip_prefix(':'))
    } else if host_port.matches(':').count() > 1 {
        // A bare IPv6 address: no port can be told apart from it.
        (host_port, None)
    } else {
        match host_port.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        }
    };
    let host = host.trim();
    let user = user.map(percent_decode).filter(|u| !u.trim().is_empty());
    ParsedUrl {
        host: (!host.is_empty() && !host.contains(char::is_whitespace)).then(|| host.to_owned()),
        port: port.and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0),
        protocol: scheme.and_then(scheme_protocol),
        user,
    }
}

/// `%40` and the like in a URL's user part.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The host of `uri`: scheme, user, port and path stripped.
#[must_use]
pub fn uri_host(uri: &str) -> Option<&str> {
    let uri = uri.trim();
    let rest = uri.split_once("://").map_or(uri, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next()?
    } else if host_port.matches(':').count() > 1 {
        host_port
    } else {
        host_port.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

/// Sorts entries for the chooser: by title, then username.
pub fn sort_entries(entries: &mut [VaultEntrySummary]) {
    entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.username.clone()));
}

/// The value of a `key: value` line in a free-form note, such as the lines
/// after the password in a `pass` entry. Keys match case-insensitively.
#[must_use]
pub fn note_field<'a>(text: &'a str, keys: &[&str]) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        let key = key.trim();
        let value = value.trim();
        (keys.iter().any(|k| key.eq_ignore_ascii_case(k)) && !value.is_empty()).then_some(value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(url: Option<&str>, username: Option<&str>) -> ConnectionHint {
        let entry = VaultEntrySummary::new("id", " db01 ");
        let details = EntryDetails {
            username: username.map(str::to_owned),
            url: url.map(str::to_owned),
        };
        ConnectionHint::new(&entry, &details)
    }

    #[test]
    fn an_ssh_url_gives_protocol_host_port_and_user() {
        let h = hint(Some("ssh://admin@db01.example.org:2222/"), None);
        assert_eq!(h.name, "db01");
        assert_eq!(h.protocol, Some(ProtocolType::Ssh));
        assert_eq!(h.host.as_deref(), Some("db01.example.org"));
        assert_eq!(h.port, Some(2222));
        assert_eq!(h.username.as_deref(), Some("admin"));
    }

    #[test]
    fn the_entry_username_wins_over_the_url_user() {
        let h = hint(Some("ssh://admin@db01"), Some("root"));
        assert_eq!(h.username.as_deref(), Some("root"));
    }

    #[test]
    fn schemes_map_to_protocols() {
        for (url, protocol) in [
            ("rdp://win01", ProtocolType::Rdp),
            ("vnc://h:5901", ProtocolType::Vnc),
            ("https://pve.lan:8006", ProtocolType::Web),
            ("sftp://files", ProtocolType::Sftp),
            ("telnet://sw01", ProtocolType::Telnet),
        ] {
            assert_eq!(hint(Some(url), None).protocol, Some(protocol), "{url}");
        }
        assert_eq!(hint(Some("ftp://x"), None).protocol, None);
    }

    #[test]
    fn a_web_url_keeps_its_port_only_when_it_names_one() {
        assert_eq!(hint(Some("https://pve.lan:8006/"), None).port, Some(8006));
        assert_eq!(hint(Some("https://pve.lan/ui"), None).port, None);
    }

    #[test]
    fn bare_hosts_and_host_port_pairs_have_no_protocol() {
        let h = hint(Some("10.0.0.5:22"), None);
        assert_eq!(h.host.as_deref(), Some("10.0.0.5"));
        assert_eq!(h.port, Some(22));
        assert_eq!(h.protocol, None);
        let h = hint(Some("user@host.lan"), None);
        assert_eq!(h.host.as_deref(), Some("host.lan"));
        assert_eq!(h.username.as_deref(), Some("user"));
    }

    #[test]
    fn ipv6_hosts_are_kept_whole() {
        let h = hint(Some("ssh://[fe80::1]:2200"), None);
        assert_eq!(h.host.as_deref(), Some("fe80::1"));
        assert_eq!(h.port, Some(2200));
        let h = hint(Some("fe80::1"), None);
        assert_eq!(h.host.as_deref(), Some("fe80::1"));
        assert_eq!(h.port, None);
    }

    #[test]
    fn a_url_password_is_never_taken_as_the_username() {
        let h = hint(Some("ssh://admin:secret@db01"), None);
        assert_eq!(h.username.as_deref(), Some("admin"));
    }

    #[test]
    fn an_encoded_user_is_decoded() {
        let h = hint(Some("rdp://ad%5Cadmin@win01"), None);
        assert_eq!(h.username.as_deref(), Some("ad\\admin"));
    }

    #[test]
    fn no_url_leaves_host_empty_and_text_is_not_a_host() {
        assert_eq!(hint(None, None).host, None);
        assert_eq!(hint(Some("not a host"), None).host, None);
    }

    #[test]
    fn with_url_fills_the_host() {
        let entry = VaultEntrySummary::new("1", "a").with_url(Some("https://x.lan/a".into()));
        assert_eq!(entry.host.as_deref(), Some("x.lan"));
        let entry = VaultEntrySummary::new("1", "a").with_url(Some("  ".into()));
        assert_eq!(entry.url, None);
    }

    #[test]
    fn note_fields_match_keys_case_insensitively() {
        let note = "s3cret\nLogin: alice\nURL: ssh://h\n";
        assert_eq!(note_field(note, &["user", "login"]), Some("alice"));
        assert_eq!(note_field(note, &["url"]), Some("ssh://h"));
        assert_eq!(note_field(note, &["email"]), None);
    }
}
