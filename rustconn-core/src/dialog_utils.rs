//! Dialog utility functions for parsing and formatting connection data
//!
//! These functions handle the conversion between dialog field formats and
//! structured data types used in Connection configurations.

use std::collections::HashMap;

/// Validation error for dialog field values.
///
/// Display messages are stable English strings that double as gettext msgids:
/// the GUI layer wraps `error.to_string()` in `i18n()` at the call site.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    /// Connection name is empty or whitespace-only.
    #[error("Connection name is required")]
    EmptyName,
    /// Host is empty or whitespace-only.
    #[error("Host is required")]
    EmptyHost,
    /// Host contains spaces.
    #[error("Host cannot contain spaces")]
    HostContainsSpaces,
    /// Port is zero.
    #[error("Port must be greater than 0")]
    InvalidPort,
    /// Host for a Custom Command is not a plain host name or address.
    #[error(
        "Use a plain host name or IP address (letters, digits, dots, hyphens, colons; not starting with a hyphen)"
    )]
    InvalidCommandHost,
    /// User name for a Custom Command is not a plain account name.
    #[error(
        "Use a plain user name (letters, digits, dots, hyphens, underscores; not starting with a hyphen)"
    )]
    InvalidCommandUsername,
    /// Icon value exceeds the maximum length.
    #[error("Icon value is too long (max {max} characters)")]
    IconTooLong {
        /// Maximum allowed length in bytes.
        max: usize,
    },
    /// Icon is neither an emoji sequence nor a valid GTK icon name.
    #[error("Icon must be an emoji or a valid GTK icon name (lowercase letters, digits, hyphens)")]
    InvalidIcon,
}

/// Parses a comma-separated list of key=value pairs into a `HashMap`.
///
/// Accepts both plain `Key=Value` and `-o Key=Value` formats. The `-o` prefix
/// is silently stripped so users can paste SSH CLI snippets directly.
///
/// Format: "Key1=Value1, Key2=Value2, ..."
///   or:   "-o Key1=Value1, -o Key2=Value2, ..."
///
/// # Examples
/// ```
/// use rustconn_core::dialog_utils::parse_custom_options;
///
/// let options = parse_custom_options("ForwardAgent=yes, StrictHostKeyChecking=no");
/// assert_eq!(options.get("ForwardAgent"), Some(&"yes".to_string()));
/// assert_eq!(options.get("StrictHostKeyChecking"), Some(&"no".to_string()));
///
/// // Also accepts -o prefix (common copy-paste from CLI)
/// let options = parse_custom_options("-o ForwardAgent=yes, -o StrictHostKeyChecking=no");
/// assert_eq!(options.get("ForwardAgent"), Some(&"yes".to_string()));
/// ```
#[must_use]
pub fn parse_custom_options(text: &str) -> HashMap<String, String> {
    let mut options = HashMap::new();
    if text.trim().is_empty() {
        return options;
    }

    for part in text.split(',') {
        let part = part.trim();
        // Strip leading "-o " or "-o" prefix (user may copy-paste from CLI)
        let part = part
            .strip_prefix("-o ")
            .or_else(|| part.strip_prefix("-o\t"))
            .unwrap_or(part)
            .trim();
        if let Some((key, value)) = part.split_once('=') {
            let key = key.trim().to_string();
            let value = value.trim().to_string();
            if !key.is_empty() {
                options.insert(key, value);
            }
        }
    }
    options
}

/// Formats a `HashMap` of options into a comma-separated key=value string.
///
/// This is the inverse of `parse_custom_options`.
///
/// # Examples
/// ```
/// use rustconn_core::dialog_utils::format_custom_options;
/// use std::collections::HashMap;
///
/// let mut options = HashMap::new();
/// options.insert("ForwardAgent".to_string(), "yes".to_string());
/// let formatted = format_custom_options(&options);
/// assert!(formatted.contains("ForwardAgent=yes"));
/// ```
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "wrapper takes any HashMap; an explicit S: BuildHasher generic would push one more parameter onto every caller"
)]
pub fn format_custom_options(options: &HashMap<String, String>) -> String {
    let mut pairs: Vec<String> = options.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort(); // Sort for deterministic output
    pairs.join(", ")
}

/// Parses a command-line argument string into a vector of arguments,
/// honouring POSIX shell quoting and escaping.
///
/// Uses [`shell_words::split`], so quoted arguments survive intact — a
/// FreeRDP drive mapping like `/drive:docs,"/home/u/My Docs"` or a flag whose
/// value contains a space is split into the tokens the user meant, not on
/// every space. An unbalanced quote falls back to a plain whitespace split so
/// the caller still gets usable tokens rather than nothing.
///
/// This is the single parser the connection and template editors route their
/// custom/extra-args fields through; do not reintroduce a bare
/// `split_whitespace()` at a call site.
///
/// # Examples
/// ```
/// use rustconn_core::dialog_utils::parse_args;
///
/// let args = parse_args("/fullscreen /sound:sys:alsa");
/// assert_eq!(args, vec!["/fullscreen", "/sound:sys:alsa"]);
///
/// // A quoted value with a space stays one argument.
/// let args = parse_args(r#"/drive:docs,"/home/u/My Docs""#);
/// assert_eq!(args, vec!["/drive:docs,/home/u/My Docs"]);
/// ```
#[must_use]
pub fn parse_args(text: &str) -> Vec<String> {
    shell_words::split(text).unwrap_or_else(|_| {
        text.split_whitespace()
            .map(std::string::ToString::to_string)
            .collect()
    })
}

/// Formats a vector of arguments into a space-separated string.
///
/// This is the inverse of `parse_args`.
///
/// # Examples
/// ```
/// use rustconn_core::dialog_utils::format_args;
///
/// let args = vec!["/fullscreen".to_string(), "/sound:sys:alsa".to_string()];
/// let formatted = format_args(&args);
/// assert_eq!(formatted, "/fullscreen /sound:sys:alsa");
/// ```
#[must_use]
pub fn format_args(args: &[String]) -> String {
    args.join(" ")
}

/// Validates a connection name.
///
/// # Errors
///
/// Returns [`ValidationError::EmptyName`] if the name is empty or
/// whitespace-only.
pub fn validate_name(name: &str) -> Result<(), ValidationError> {
    if name.trim().is_empty() {
        return Err(ValidationError::EmptyName);
    }
    Ok(())
}

/// Validates a host address.
///
/// # Errors
///
/// Returns [`ValidationError::EmptyHost`] if the host is empty or
/// whitespace-only, [`ValidationError::HostContainsSpaces`] if it contains
/// spaces.
pub fn validate_host(host: &str) -> Result<(), ValidationError> {
    if host.trim().is_empty() {
        return Err(ValidationError::EmptyHost);
    }
    let host_str = host.trim();
    if host_str.contains(' ') {
        return Err(ValidationError::HostContainsSpaces);
    }
    Ok(())
}

/// Returns `true` if `command` references the `${name}` placeholder.
#[must_use]
pub fn command_uses_placeholder(command: &str, name: &str) -> bool {
    command.contains(&format!("${{{name}}}"))
}

/// Characters a host or user name typed for a Custom Command may contain.
///
/// The value is pasted unquoted into a `sh -c` command line, and the variable
/// expansion only rejects shell metacharacters and control characters. It lets
/// spaces and a leading hyphen through, which would turn the value into extra
/// arguments or an option (`-oProxyCommand=...`). A short allow-list closes
/// that for good.
fn is_plain_command_char(c: char, extra: &[char]) -> bool {
    c.is_ascii_alphanumeric() || extra.contains(&c)
}

/// Validates the host a user types for a Custom Command that uses `${host}`.
///
/// Accepts letters, digits, `.`, `-`, `_`, `:` (IPv6) and `%` (IPv6 zone),
/// up to 253 characters, and refuses a leading hyphen.
///
/// # Errors
///
/// Returns [`ValidationError::EmptyHost`] for an empty value and
/// [`ValidationError::InvalidCommandHost`] for anything else that is not plain.
pub fn validate_command_host(host: &str) -> Result<(), ValidationError> {
    let host = host.trim();
    if host.is_empty() {
        return Err(ValidationError::EmptyHost);
    }
    if host.len() > 253
        || host.starts_with('-')
        || !host
            .chars()
            .all(|c| is_plain_command_char(c, &['.', '-', '_', ':', '%']))
    {
        return Err(ValidationError::InvalidCommandHost);
    }
    Ok(())
}

/// Validates the user name a user types for a Custom Command that uses
/// `${username}`: letters, digits, `.`, `-` and `_`, up to 64 characters, no
/// leading hyphen.
///
/// # Errors
///
/// Returns [`ValidationError::InvalidCommandUsername`] for an empty or
/// non-plain value.
pub fn validate_command_username(username: &str) -> Result<(), ValidationError> {
    let username = username.trim();
    if username.is_empty()
        || username.len() > 64
        || username.starts_with('-')
        || !username
            .chars()
            .all(|c| is_plain_command_char(c, &['.', '-', '_']))
    {
        return Err(ValidationError::InvalidCommandUsername);
    }
    Ok(())
}

/// The usual port of the database client a Custom Command starts, so a
/// template that uses `${port}` opens on a sensible value and not on 22.
#[must_use]
pub fn default_port_for_command(command: &str) -> Option<u16> {
    match command.split_whitespace().next()? {
        "psql" => Some(5432),
        "mysql" => Some(3306),
        "redis-cli" => Some(6379),
        "mongosh" => Some(27017),
        _ => None,
    }
}

/// Validates a port number.
///
/// # Errors
///
/// Returns [`ValidationError::InvalidPort`] if the port is zero.
pub fn validate_port(port: u16) -> Result<(), ValidationError> {
    if port == 0 {
        return Err(ValidationError::InvalidPort);
    }
    Ok(())
}

/// Maximum length for a custom icon value.
const ICON_MAX_LEN: usize = 64;

/// Returns `true` if the character is likely an emoji or pictographic symbol.
///
/// Checks Unicode general categories commonly used by emoji: symbols (So),
/// modifier symbols, regional indicators, variation selectors, ZWJ, and
/// skin-tone modifiers.
fn is_emoji_char(c: char) -> bool {
    matches!(c,
        '\u{00A9}'                   // Copyright
        | '\u{00AE}'                 // Registered
        | '\u{200D}'                 // ZWJ
        | '\u{20E3}'                 // Combining enclosing keycap
        | '\u{2122}'                 // Trademark
        | '\u{2194}'..='\u{21AA}'    // Arrows used as emoji
        | '\u{2300}'..='\u{23FF}'    // Misc technical
        | '\u{25AA}'..='\u{25FE}'    // Geometric shapes
        | '\u{2600}'..='\u{27BF}'    // Misc symbols + dingbats
        | '\u{2934}'..='\u{2935}'    // Arrows
        | '\u{2B05}'..='\u{2B07}'    // Arrows
        | '\u{2B1B}'..='\u{2B1C}'    // Squares
        | '\u{2B50}'..='\u{2B55}'    // Stars, circles
        | '\u{3030}'                 // Wavy dash
        | '\u{303D}'                 // Part alternation mark
        | '\u{3297}'                 // Circled ideograph congratulation
        | '\u{3299}'                 // Circled ideograph secret
        | '\u{FE00}'..='\u{FE0F}'    // Variation selectors
        | '\u{E0020}'..='\u{E007F}'  // Tags (flag sequences)
        | '\u{1F000}'..='\u{1FAFF}'  // Main emoji blocks
    )
}

/// Upper bound on codepoints in an emoji sequence.
///
/// A single visual glyph can span many codepoints: a ZWJ family emoji uses up
/// to seven, and a subdivision flag adds seven tag characters to its base. Ten
/// leaves room for those without letting arbitrary text through.
const MAX_EMOJI_CODEPOINTS: usize = 10;

/// Upper bound on codepoints accepted by the legacy non-emoji glyph path.
///
/// A symbol outside the emoji ranges is one codepoint, optionally followed by a
/// variation selector. Anything longer is text, and text drawn into a two-char
/// icon slot is only clipped, so it must go down the icon-name path instead.
const MAX_LEGACY_GLYPH_CODEPOINTS: usize = 2;

/// Returns `true` if the string looks like an emoji sequence.
///
/// An emoji sequence is 1-[`MAX_EMOJI_CODEPOINTS`] codepoints where every
/// character passes [`is_emoji_char`]. Keycap sequences are accepted as well:
/// their base is an ASCII digit, `#` or `*`, which only becomes an emoji
/// through the trailing combining enclosing keycap. The base is only allowed at
/// the start of the string, so a run of digits with a stray keycap somewhere in
/// it stays plain text.
fn is_emoji_sequence(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() || chars.len() > MAX_EMOJI_CODEPOINTS {
        return false;
    }
    let has_keycap = chars.contains(&'\u{20E3}');
    chars.iter().enumerate().all(|(i, c)| {
        is_emoji_char(*c) || (i == 0 && has_keycap && matches!(c, '0'..='9' | '#' | '*'))
    })
}

/// Returns `true` if the string is a valid GTK icon name.
///
/// Valid GTK icon names consist of ASCII lowercase letters, digits,
/// hyphens, and underscores.  They must not be empty and must not
/// exceed [`ICON_MAX_LEN`] characters.
fn is_valid_gtk_icon_name(s: &str) -> bool {
    if s.is_empty() || s.len() > ICON_MAX_LEN {
        return false;
    }
    s.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !s.starts_with('-')
        && !s.starts_with('_')
}

/// Validates a custom icon value for a connection or group.
///
/// Accepted formats:
/// - Empty string (no icon)
/// - Emoji sequence (1-2 visible glyphs, e.g. "🇺🇦", "🖥️", "⚡")
/// - GTK icon name (lowercase ASCII + hyphens, e.g. "starred-symbolic")
///
/// # Errors
///
/// Returns [`ValidationError::IconTooLong`] when the value exceeds the
/// 64-byte limit, [`ValidationError::InvalidIcon`] when it is
/// neither an emoji sequence nor a valid GTK icon name. Display messages
/// are English msgids suitable for wrapping with `i18n()` on the GUI side.
pub fn validate_icon(icon: &str) -> Result<(), ValidationError> {
    let icon = icon.trim();
    if icon.is_empty() {
        return Ok(());
    }

    // Try emoji first
    if is_emoji_sequence(icon) {
        return Ok(());
    }

    // Try GTK icon name
    if is_valid_gtk_icon_name(icon) {
        return Ok(());
    }

    // Neither — produce a helpful error
    if icon.len() > ICON_MAX_LEN {
        return Err(ValidationError::IconTooLong { max: ICON_MAX_LEN });
    }

    Err(ValidationError::InvalidIcon)
}

/// Returns `true` when a stored icon value has to be drawn as a text glyph.
///
/// The GUI stores one field for both icon kinds, so every render site has to
/// decide whether to hand the value to the icon theme or to a label. Anything
/// that is not a valid GTK icon name can never be resolved by the theme, so
/// emoji — including multi-codepoint ZWJ sequences and flags — as well as any
/// other short non-ASCII glyph are drawn as text. Longer values are rejected so
/// a stray string cannot stretch a sidebar row.
#[must_use]
pub fn is_glyph_icon(icon: &str) -> bool {
    let icon = icon.trim();
    if icon.is_empty() || is_valid_gtk_icon_name(icon) {
        return false;
    }
    if is_emoji_sequence(icon) {
        return true;
    }
    // Legacy values stored before `validate_icon` existed (or imported from
    // another manager) may hold a symbol outside the emoji ranges, such as `→`.
    // Showing it is still better than an unresolvable icon name. Letters and
    // digits are excluded on purpose: a short word like `Сервер` or `产品` is a
    // label, not a glyph, and the icon slot would only clip it.
    icon.chars().count() <= MAX_LEGACY_GLYPH_CODEPOINTS
        && !icon.is_ascii()
        && !icon.chars().any(char::is_alphanumeric)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTILE: &[&str] = &[
        "; id",
        "$(id)",
        "`id`",
        "-oProxyCommand=x",
        "-h",
        "a b",
        "host\nid",
        "ho\rst",
        "a|b",
        "a&&b",
        "a>b",
        "a'b",
        "a\"b",
        "a\\b",
        "a*",
        "a\0b",
        "",
        "   ",
    ];

    #[test]
    fn command_host_accepts_names_and_addresses() {
        for ok in [
            "db.example.com",
            "db-1",
            "localhost",
            "10.0.0.5",
            "::1",
            "fe80::1%eth0",
            " pg.internal ",
        ] {
            assert!(validate_command_host(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn command_host_rejects_hostile_values() {
        for bad in HOSTILE {
            assert!(validate_command_host(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn command_username_rejects_hostile_values() {
        for ok in ["postgres", "app.user", "a_b-c"] {
            assert!(validate_command_username(ok).is_ok(), "{ok}");
        }
        for bad in HOSTILE {
            assert!(validate_command_username(bad).is_err(), "{bad:?}");
        }
        assert!(validate_command_username("a@b").is_err());
    }

    #[test]
    fn placeholders_and_default_ports() {
        assert!(command_uses_placeholder("psql -h ${host}", "host"));
        assert!(!command_uses_placeholder("psql -h $host", "host"));
        assert!(!command_uses_placeholder("ssh ${hostname}", "host"));
        assert_eq!(default_port_for_command("psql -h ${host}"), Some(5432));
        assert_eq!(default_port_for_command("redis-cli -h x"), Some(6379));
        assert_eq!(default_port_for_command("ssh x"), None);
        assert_eq!(default_port_for_command(""), None);
    }

    #[test]
    fn test_parse_custom_options_empty() {
        let options = parse_custom_options("");
        assert!(options.is_empty());
    }

    #[test]
    fn test_parse_custom_options_single() {
        let options = parse_custom_options("Key=Value");
        assert_eq!(options.len(), 1);
        assert_eq!(options.get("Key"), Some(&"Value".to_string()));
    }

    #[test]
    fn test_parse_custom_options_multiple() {
        let options = parse_custom_options("Key1=Value1, Key2=Value2");
        assert_eq!(options.len(), 2);
        assert_eq!(options.get("Key1"), Some(&"Value1".to_string()));
        assert_eq!(options.get("Key2"), Some(&"Value2".to_string()));
    }

    #[test]
    fn test_parse_args_empty() {
        let args = parse_args("");
        assert!(args.is_empty());
    }

    #[test]
    fn test_parse_args_single() {
        let args = parse_args("/fullscreen");
        assert_eq!(args, vec!["/fullscreen"]);
    }

    #[test]
    fn test_parse_args_multiple() {
        let args = parse_args("/fullscreen /sound:sys:alsa");
        assert_eq!(args, vec!["/fullscreen", "/sound:sys:alsa"]);
    }

    #[test]
    fn test_validate_icon_empty() {
        assert!(validate_icon("").is_ok());
        assert!(validate_icon("  ").is_ok());
    }

    #[test]
    fn test_validate_icon_emoji() {
        assert!(validate_icon("⚡").is_ok());
        assert!(validate_icon("🖥️").is_ok());
        assert!(validate_icon("🇺🇦").is_ok());
        assert!(validate_icon("🔒").is_ok());
    }

    #[test]
    fn test_validate_icon_gtk_name() {
        assert!(validate_icon("starred-symbolic").is_ok());
        assert!(validate_icon("network-server-symbolic").is_ok());
        assert!(validate_icon("computer-symbolic").is_ok());
        assert!(validate_icon("folder-symbolic").is_ok());
    }

    #[test]
    fn test_validate_icon_rejects_arbitrary_text() {
        assert!(validate_icon("hello world").is_err());
        assert!(validate_icon("Ж").is_err());
        assert!(validate_icon("abc DEF").is_err());
        assert!(validate_icon("My Icon").is_err());
        assert!(validate_icon("<script>").is_err());
    }

    #[test]
    fn test_validate_icon_rejects_uppercase() {
        assert!(validate_icon("Starred-Symbolic").is_err());
        assert!(validate_icon("ICON").is_err());
    }

    #[test]
    fn test_validate_icon_rejects_too_long() {
        let long = "a".repeat(65);
        assert!(validate_icon(&long).is_err());
    }

    #[test]
    fn test_validate_icon_rejects_leading_hyphen() {
        assert!(validate_icon("-symbolic").is_err());
    }

    #[test]
    fn test_validate_icon_accepts_zwj_sequences() {
        // ZWJ sequences and keycaps are single glyphs made of many codepoints.
        assert!(validate_icon("👨‍💻").is_ok());
        assert!(validate_icon("🏳️‍🌈").is_ok());
        assert!(validate_icon("❤️‍🔥").is_ok());
        assert!(validate_icon("1️⃣").is_ok());
    }

    #[test]
    fn test_is_glyph_icon_multi_codepoint_emoji() {
        // Regression: these validate fine but used to be handed to the icon
        // theme as a name, which drew nothing at all.
        assert!(is_glyph_icon("👨‍💻"));
        assert!(is_glyph_icon("🏳️‍🌈"));
        assert!(is_glyph_icon("❤️‍🔥"));
        assert!(is_glyph_icon("🇺🇦"));
        assert!(is_glyph_icon("🖥️"));
        assert!(is_glyph_icon("⚡"));
    }

    #[test]
    fn test_is_glyph_icon_rejects_icon_names_and_empty() {
        assert!(!is_glyph_icon(""));
        assert!(!is_glyph_icon("   "));
        assert!(!is_glyph_icon("starred-symbolic"));
        assert!(!is_glyph_icon("network-server-symbolic"));
    }

    #[test]
    fn test_is_glyph_icon_rejects_long_text() {
        assert!(!is_glyph_icon("не іконка а цілий рядок тексту"));
        assert!(!is_glyph_icon("hello world"));
    }

    #[test]
    fn test_is_glyph_icon_rejects_short_non_ascii_text() {
        // Short words are labels, not glyphs — the icon slot is two chars wide,
        // so drawing them there would only clip them.
        assert!(!is_glyph_icon("Сервер"));
        assert!(!is_glyph_icon("产品"));
        assert!(!is_glyph_icon("Ük"));
    }

    #[test]
    fn test_is_glyph_icon_accepts_legacy_symbol() {
        // Outside the emoji ranges but still a single visual symbol.
        assert!(is_glyph_icon("→"));
        assert!(is_glyph_icon("§"));
    }

    #[test]
    fn test_validate_icon_rejects_digits_with_stray_keycap() {
        // A keycap only encloses the character right before it; a whole run of
        // digits is text, not an emoji sequence.
        assert!(validate_icon("12345\u{20E3}").is_err());
        // A bare digit run is not an emoji; it only validates because ASCII
        // digits are a legal GTK icon name, and it renders through the theme.
        assert!(validate_icon("42").is_ok());
        assert!(!is_glyph_icon("42"));
    }

    #[test]
    fn test_parse_custom_options_strips_dash_o_prefix() {
        let options =
            parse_custom_options("-o StrictHostKeyChecking=no, -o ServerAliveInterval=60");
        assert_eq!(options.len(), 2);
        assert_eq!(
            options.get("StrictHostKeyChecking"),
            Some(&"no".to_string())
        );
        assert_eq!(options.get("ServerAliveInterval"), Some(&"60".to_string()));
    }

    #[test]
    fn test_parse_custom_options_mixed_formats() {
        let options = parse_custom_options("StrictHostKeyChecking=no, -o ServerAliveInterval=60");
        assert_eq!(options.len(), 2);
        assert_eq!(
            options.get("StrictHostKeyChecking"),
            Some(&"no".to_string())
        );
        assert_eq!(options.get("ServerAliveInterval"), Some(&"60".to_string()));
    }

    #[test]
    fn test_parse_custom_options_ignores_non_kv_entries() {
        // -L flags and other non key=value entries are silently ignored
        let options = parse_custom_options("-L5906:localhost:5906");
        assert!(options.is_empty());
    }
}
