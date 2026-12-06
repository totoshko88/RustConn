//! `telnet://`, `vnc://` and `rdp://` links, reduced to what Quick Connect is
//! filled in with (issue #487).
//!
//! Any web page can hand out a link, so this is a trust boundary, and the parse
//! is strict about what it passes on:
//!
//! - the host has to be a host name or an IP address. One that is empty,
//!   starts with `-` or holds whitespace or control characters is refused, as
//!   it could put an option on the command line of `telnet`, `xfreerdp` or
//!   `vncviewer`;
//! - the port has to be 1-65535;
//! - a password in the link (`telnet://user:password@host`, which RFC 4248
//!   allows) is never decoded or kept: only the user name before the `:` is;
//! - a [`LinkError`] holds nothing from the link but its scheme, so an error
//!   can be logged without the user name and password a link may carry.
//!
//! The forms read:
//!
//! - `telnet://[user[:password]@]host[:port][/]` (RFC 4248), port 23 by default;
//! - `vnc://[user@]host[:port][?parameters]` (RFC 7869), port 5900 by default.
//!   The port is a TCP port, not a display number, and the parameters
//!   (`VncPassword` among them) are ignored;
//! - `rdp://[user@]host[:port]`, port 3389 by default, and the property form
//!   Microsoft's Remote Desktop clients accept,
//!   `rdp://full%20address=s:host:port&username=s:user&…`, of which only the
//!   address, the port and the user name are read.
//!
//! An IPv6 address goes in brackets: `telnet://[2001:db8::1]:2323`.

use std::net::{IpAddr, Ipv6Addr};

use crate::models::ProtocolType;

/// The longest host name DNS allows, in bytes.
const MAX_HOST_LEN: usize = 253;

/// A link Quick Connect can open: the protocol, host, port and user name it
/// names, and nothing else from it.
///
/// Built only by [`parse`], so a value always carries a checked host and port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionLink {
    protocol: ProtocolType,
    host: String,
    port: u16,
    username: Option<String>,
}

impl ConnectionLink {
    /// The protocol: Telnet, VNC or RDP.
    #[must_use]
    pub const fn protocol(&self) -> ProtocolType {
        self.protocol
    }

    /// The host name or IP address, an IPv6 address without its brackets.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The TCP port, the protocol's default when the link gives none.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// The user name, if the link gives one.
    #[must_use]
    pub fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    /// Whether a session on `protocol` to `host` and `port` is the one this
    /// link names.
    ///
    /// Host names are compared without regard to ASCII case, as DNS compares
    /// them, and IP addresses by value, so `2001:DB8::1` and `[2001:db8::1]`
    /// are the same host.
    #[must_use]
    pub fn is_for(&self, protocol: ProtocolType, host: &str, port: u16) -> bool {
        if protocol != self.protocol || port != self.port {
            return false;
        }
        let host = host.trim();
        let host = host
            .strip_prefix('[')
            .and_then(|inner| inner.strip_suffix(']'))
            .unwrap_or(host);
        match (self.host.parse::<IpAddr>(), host.parse::<IpAddr>()) {
            (Ok(ours), Ok(theirs)) => ours == theirs,
            _ => self.host.eq_ignore_ascii_case(host),
        }
    }
}

/// Why a link was refused.
///
/// Holds nothing from the link but its scheme, so it can be logged and shown
/// without the user name and password a link may carry.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// The text does not have the shape of a link, `scheme://…`.
    #[error("not a link")]
    NotALink,
    /// The scheme, in lower case, is not `telnet`, `vnc` or `rdp`.
    #[error("unsupported link scheme {0:?}")]
    UnsupportedScheme(String),
    /// The link names no host.
    #[error("the link names no host")]
    MissingHost,
    /// The host is not a host name or an IP address.
    #[error("the host is not a host name or an IP address")]
    InvalidHost,
    /// The port is not a number from 1 to 65535.
    #[error("the port is not a number from 1 to 65535")]
    InvalidPort,
    /// The user name starts with `-` or holds a control character.
    #[error("the user name starts with '-' or holds a control character")]
    InvalidUsername,
    /// A `%` escape is malformed, or the text it decodes to is not UTF-8.
    #[error("the link holds a malformed %-escape")]
    InvalidEscape,
}

/// The scheme of `text` when it has the shape of a link, `scheme://…`.
///
/// `None` for anything else, a file name included: `a:b.rdp` has a colon but
/// no `//` after it, and `/tmp/x://y` does not start with a scheme.
#[must_use]
pub fn scheme(text: &str) -> Option<&str> {
    split_scheme(text).map(|(scheme, _)| scheme)
}

/// Parses a `telnet://`, `vnc://` or `rdp://` link.
///
/// # Errors
///
/// [`LinkError::NotALink`] when `link` is not `scheme://…`,
/// [`LinkError::UnsupportedScheme`] for any other scheme, and the other
/// variants when the host, port, user name or a `%` escape fails the checks
/// described in the [module documentation](crate::connection_link).
pub fn parse(link: &str) -> Result<ConnectionLink, LinkError> {
    let (scheme, rest) = split_scheme(link).ok_or(LinkError::NotALink)?;
    let protocol = match scheme.to_ascii_lowercase().as_str() {
        "telnet" => ProtocolType::Telnet,
        "vnc" => ProtocolType::Vnc,
        "rdp" => ProtocolType::Rdp,
        other => return Err(LinkError::UnsupportedScheme(other.to_owned())),
    };
    // The authority ends where the path, the query or the fragment begins.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if protocol == ProtocolType::Rdp && authority.contains('=') {
        return parse_rdp_properties(rest);
    }

    let (userinfo, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, host_port)) => (Some(userinfo), host_port),
        None => (None, authority),
    };
    // The user name only: what follows its `:` is a password, never read.
    let username = userinfo
        .map(|userinfo| userinfo.split(':').next().unwrap_or_default())
        .map(percent_decode)
        .transpose()?;
    let (host, port) = split_host_port(host_port)?;
    let host = match host {
        Host::Name(name) => percent_decode(name)?,
        Host::Ip(address) => address,
    };
    build(protocol, host, port, username)
}

/// `scheme` and what follows its `://`, when the scheme has the syntax of
/// RFC 3986: a letter, then letters, digits, `+`, `-` and `.`.
fn split_scheme(text: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = text.split_once("://")?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some((scheme, rest))
}

/// The host part of `host[:port]`, before it is decoded and checked.
enum Host<'a> {
    /// A host name or IPv4 address, still `%`-encoded.
    Name(&'a str),
    /// An IPv6 address from between brackets, already checked.
    Ip(String),
}

/// Splits `host[:port]` or `[ipv6][:port]`.
fn split_host_port(text: &str) -> Result<(Host<'_>, Option<u16>), LinkError> {
    if let Some(bracketed) = text.strip_prefix('[') {
        let (address, after) = bracketed.split_once(']').ok_or(LinkError::InvalidHost)?;
        let address: Ipv6Addr = address.parse().map_err(|_| LinkError::InvalidHost)?;
        let port = match after {
            "" => None,
            after => Some(after.strip_prefix(':').ok_or(LinkError::InvalidPort)?),
        };
        return Ok((Host::Ip(address.to_string()), parse_port(port)?));
    }
    let (host, port) = match text.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (text, None),
    };
    Ok((Host::Name(host), parse_port(port)?))
}

/// A port of 1-65535 in decimal digits. No port and an empty one, which RFC
/// 3986 allows, both mean the protocol's default.
fn parse_port(text: Option<&str>) -> Result<Option<u16>, LinkError> {
    match text {
        None | Some("") => Ok(None),
        // All digits first: `str::parse` would also take a leading `+`.
        Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) => match digits.parse() {
            Ok(0) | Err(_) => Err(LinkError::InvalidPort),
            Ok(port) => Ok(Some(port)),
        },
        Some(_) => Err(LinkError::InvalidPort),
    }
}

/// The property form of `rdp://` that Microsoft's Remote Desktop clients
/// accept: `name=type:value` pairs joined by `&`, such as
/// `full%20address=s:host:port&username=s:user`.
///
/// Only `full address` and `username` are read. Every other property is
/// ignored, so a link cannot turn on drive or device redirection, and the
/// password properties are never looked at.
fn parse_rdp_properties(rest: &str) -> Result<ConnectionLink, LinkError> {
    let mut address = None;
    let mut username = None;
    for pair in rest.trim_end_matches('/').split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        // Only the two names read are decoded, and only their values: a value
        // that is not read, a password among them, is never decoded at all.
        let Ok(name) = percent_decode(name) else {
            continue;
        };
        let slot = match name.trim().to_ascii_lowercase().as_str() {
            "full address" => &mut address,
            "username" => &mut username,
            _ => continue,
        };
        if let Some(value) = percent_decode(value)?.strip_prefix("s:") {
            *slot = Some(value.to_owned());
        }
    }
    let address = address.ok_or(LinkError::MissingHost)?;
    // Decoded with its pair already, so the host is not decoded a second time.
    let (host, port) = split_host_port(&address)?;
    let host = match host {
        Host::Name(name) => name.to_owned(),
        Host::Ip(address) => address,
    };
    build(ProtocolType::Rdp, host, port, username)
}

/// Checks the decoded parts and fills in the default port.
fn build(
    protocol: ProtocolType,
    host: String,
    port: Option<u16>,
    username: Option<String>,
) -> Result<ConnectionLink, LinkError> {
    check_host(&host)?;
    let username = username.filter(|name| !name.is_empty());
    if let Some(name) = &username {
        check_username(name)?;
    }
    Ok(ConnectionLink {
        protocol,
        host,
        port: port.unwrap_or_else(|| protocol.default_port()),
        username,
    })
}

/// A host name or an IP address: letters (international ones included),
/// digits, `-`, `.`, `_`, and `:` for an IPv6 address, not starting with `-`
/// or `.`, and no longer than DNS allows.
///
/// Stricter than the minimum on purpose. Whitespace and control characters
/// fail the character test, and a leading `-` is what would turn the host
/// into an option of the client it is passed to.
fn check_host(host: &str) -> Result<(), LinkError> {
    if host.is_empty() {
        return Err(LinkError::MissingHost);
    }
    if host.parse::<Ipv6Addr>().is_ok() {
        return Ok(());
    }
    let allowed = host
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '.' | '_'));
    if !allowed || host.starts_with(['-', '.']) || host.len() > MAX_HOST_LEN {
        return Err(LinkError::InvalidHost);
    }
    Ok(())
}

/// A user name may hold anything but control characters, and may not start
/// with `-`: Quick Connect hands it to `ssh` as `user@host` when the protocol
/// is switched to SSH, and there a leading `-` would make it an option.
fn check_username(name: &str) -> Result<(), LinkError> {
    if name.starts_with('-') || name.chars().any(char::is_control) {
        return Err(LinkError::InvalidUsername);
    }
    Ok(())
}

/// Decodes `%XX` escapes, strictly: a `%` not followed by two hex digits, or
/// bytes that are not UTF-8, are an error rather than passed through. A `+`
/// stays a `+`; it means a space only in form data, not in a URL.
fn percent_decode(text: &str) -> Result<String, LinkError> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes.next().and_then(hex_value);
            let low = bytes.next().and_then(hex_value);
            let (Some(high), Some(low)) = (high, low) else {
                return Err(LinkError::InvalidEscape);
            };
            decoded.push((high << 4) | low);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).map_err(|_| LinkError::InvalidEscape)
}

/// The value of one hex digit.
const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionLink, LinkError, parse, scheme};
    use crate::models::ProtocolType;

    fn parsed(text: &str) -> ConnectionLink {
        parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn each_scheme_opens_its_protocol_on_its_default_port() {
        for (text, protocol, port) in [
            ("telnet://eve.lab", ProtocolType::Telnet, 23),
            ("vnc://eve.lab", ProtocolType::Vnc, 5900),
            ("rdp://eve.lab", ProtocolType::Rdp, 3389),
            // An empty port (RFC 3986) is the default too.
            ("telnet://eve.lab:", ProtocolType::Telnet, 23),
            // The scheme is case-insensitive.
            ("VNC://eve.lab", ProtocolType::Vnc, 5900),
        ] {
            let link = parsed(text);
            assert_eq!(link.protocol(), protocol, "{text}");
            assert_eq!(link.host(), "eve.lab", "{text}");
            assert_eq!(link.port(), port, "{text}");
            assert_eq!(link.username(), None, "{text}");
        }
    }

    /// What EVE-NG hands out, and what RFC 4248 and RFC 7869 add to it.
    #[test]
    fn a_port_user_path_and_query_are_read_or_ignored() {
        let telnet = parsed("telnet://admin@192.0.2.10:32769/");
        assert_eq!(telnet.host(), "192.0.2.10");
        assert_eq!(telnet.port(), 32769);
        assert_eq!(telnet.username(), Some("admin"));

        // A VNC port is a TCP port, not a display number: 1 means TCP port 1.
        let vnc = parsed("vnc://192.0.2.10:1");
        assert_eq!(vnc.port(), 1);
        // RFC 7869 parameters, the password among them, are ignored.
        let vnc = parsed("vnc://192.0.2.10:5901?VncPassword=secret&ColorLevel=full");
        assert_eq!((vnc.host(), vnc.port()), ("192.0.2.10", 5901));

        let rdp = parsed("rdp://ws01.corp.example:3390");
        assert_eq!((rdp.host(), rdp.port()), ("ws01.corp.example", 3390));
    }

    #[test]
    fn an_ipv6_address_goes_in_brackets() {
        let link = parsed("telnet://[2001:DB8::1]:2323");
        assert_eq!(link.host(), "2001:db8::1");
        assert_eq!(link.port(), 2323);
        assert_eq!(parse("vnc://[::1]").map(|l| l.port()), Ok(5900));

        assert_eq!(parse("telnet://2001:db8::1"), Err(LinkError::InvalidPort));
        assert_eq!(parse("telnet://[2001:db8::1"), Err(LinkError::InvalidHost));
        assert_eq!(
            parse("telnet://[not-an-ip]:23"),
            Err(LinkError::InvalidHost)
        );
        assert_eq!(parse("telnet://[::1]23"), Err(LinkError::InvalidPort));
    }

    #[test]
    fn the_microsoft_rdp_form_gives_address_port_and_user_only() {
        let link = parsed(
            "rdp://full%20address=s:ws01.corp.example:3390&username=s:CORP%5Calice\
             &audiomode=i:2&drivestoredirect=s:*&password%2051=b:01000000",
        );
        assert_eq!(link.protocol(), ProtocolType::Rdp);
        assert_eq!(link.host(), "ws01.corp.example");
        assert_eq!(link.port(), 3390);
        assert_eq!(link.username(), Some("CORP\\alice"));

        let default_port = parse("rdp://full%20address=s:ws01/").map(|l| l.port());
        assert_eq!(default_port, Ok(3389));
        let ipv6 = parsed("rdp://full%20address=s:[2001:db8::5]:3391");
        assert_eq!((ipv6.host(), ipv6.port()), ("2001:db8::5", 3391));

        // A property that is not read is not decoded either, so even a
        // malformed escape in a password does not matter.
        let ignored = parsed("rdp://full%20address=s:ws01&password%2051=b:%zz&gate%zz=s:x");
        assert_eq!((ignored.host(), ignored.username()), ("ws01", None));

        assert_eq!(parse("rdp://username=s:alice"), Err(LinkError::MissingHost));
        assert_eq!(
            parse("rdp://full%20address=s:-oProxyCommand=x"),
            Err(LinkError::InvalidHost)
        );
        // Decoded once: `%2541` is `%41` as text, which no host may hold.
        assert_eq!(
            parse("rdp://full%20address=s:ws%2541"),
            Err(LinkError::InvalidHost)
        );
    }

    /// RFC 4248 allows `user:password@`. The password is never decoded or kept,
    /// so even a malformed one does not matter, and nothing keeps its text.
    #[test]
    fn a_password_in_the_link_is_dropped() {
        let link = parsed("telnet://admin:s3cr%3At@eve.lab:2001");
        assert_eq!(link.username(), Some("admin"));
        assert!(!format!("{link:?}").contains("s3cr"), "{link:?}");

        let link = parse("vnc://:%zz@eve.lab").map(|l| l.username().map(str::to_owned));
        assert_eq!(link, Ok(None));
        // A percent-encoded user name is decoded.
        let link = parse("telnet://j%C3%BCrgen@eve.lab");
        assert_eq!(
            link.map(|l| l.username().map(str::to_owned)),
            Ok(Some("jürgen".to_owned()))
        );
    }

    #[test]
    fn a_host_that_could_be_an_option_or_is_not_a_host_is_refused() {
        for text in [
            "telnet://-oProxyCommand=evil",
            "telnet://-l",
            "vnc://-via%20evil",
            "rdp://%2Dfoo:3389",
            "telnet://eve%20lab",
            "telnet://eve%09lab",
            "telnet://eve%0Alab",
            "telnet://eve;reboot",
            "telnet://.eve.lab",
            "telnet://eve%25lab",
        ] {
            assert_eq!(parse(text), Err(LinkError::InvalidHost), "{text}");
        }
        let long = format!("telnet://{}", "a".repeat(254));
        assert_eq!(parse(&long), Err(LinkError::InvalidHost));

        for text in ["telnet://", "vnc://:5900", "rdp://admin@", "telnet:///path"] {
            assert_eq!(parse(text), Err(LinkError::MissingHost), "{text}");
        }
        // International names are host names.
        assert_eq!(parsed("telnet://сервер.укр").host(), "сервер.укр");
    }

    #[test]
    fn a_port_outside_1_to_65535_is_refused() {
        for text in [
            "telnet://eve.lab:0",
            "telnet://eve.lab:65536",
            "telnet://eve.lab:99999999999999999999",
            "telnet://eve.lab:+23",
            "telnet://eve.lab:-23",
            "telnet://eve.lab:23a",
            "telnet://eve.lab:2 3",
        ] {
            assert_eq!(parse(text), Err(LinkError::InvalidPort), "{text}");
        }
        assert_eq!(parsed("telnet://eve.lab:65535").port(), 65535);
    }

    #[test]
    fn a_user_name_that_could_be_an_option_is_refused() {
        for text in ["telnet://-oProxyCommand=x@eve.lab", "vnc://bob%0A@eve.lab"] {
            assert_eq!(parse(text), Err(LinkError::InvalidUsername), "{text}");
        }
        assert_eq!(
            parse("rdp://full%20address=s:ws01&username=s:-x"),
            Err(LinkError::InvalidUsername)
        );
    }

    #[test]
    fn an_unknown_scheme_or_a_non_link_is_refused() {
        assert_eq!(
            parse("ssh://eve.lab"),
            Err(LinkError::UnsupportedScheme("ssh".to_owned()))
        );
        assert_eq!(
            parse("Spice://eve.lab"),
            Err(LinkError::UnsupportedScheme("spice".to_owned()))
        );
        assert_eq!(parse("eve.lab:23"), Err(LinkError::NotALink));
        assert_eq!(parse("telnet:eve.lab"), Err(LinkError::NotALink));
        assert_eq!(parse("telnet://eve%4"), Err(LinkError::InvalidEscape));
        assert_eq!(parse("telnet://eve%FF"), Err(LinkError::InvalidEscape));
    }

    #[test]
    fn only_scheme_shaped_text_has_a_scheme() {
        assert_eq!(scheme("vnc://eve.lab"), Some("vnc"));
        assert_eq!(scheme("file:///tmp/a.rdp"), Some("file"));
        assert_eq!(scheme("svn+ssh://host"), Some("svn+ssh"));
        assert_eq!(scheme("a:b.rdp"), None);
        assert_eq!(scheme("/tmp/x://y.rdp"), None);
        assert_eq!(scheme("1abc://host"), None);
        assert_eq!(scheme("://host"), None);
    }

    #[test]
    fn a_link_names_the_session_on_its_protocol_host_and_port() {
        let link = parsed("telnet://EVE.lab:32769");
        assert!(link.is_for(ProtocolType::Telnet, "eve.LAB", 32769));
        assert!(!link.is_for(ProtocolType::Telnet, "eve.lab", 32770));
        assert!(!link.is_for(ProtocolType::Ssh, "eve.lab", 32769));
        assert!(!link.is_for(ProtocolType::Telnet, "eve.lab.example", 32769));

        let ipv6 = parse("vnc://[2001:db8::1]:5901").expect("IPv6 link");
        assert!(ipv6.is_for(ProtocolType::Vnc, "2001:DB8:0::1", 5901));
        assert!(ipv6.is_for(ProtocolType::Vnc, "[2001:db8::1]", 5901));
    }
}
