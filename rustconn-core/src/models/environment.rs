//! Environment label of a connection or group (Production, Staging, ...).
//!
//! The label is a safety cue: the GUI shows it as a badge and the guardrails
//! (script runs on several hosts, Tab Broadcast, multiline paste) ask for
//! confirmation when the effective environment is Production.
//!
//! # Storage and compatibility
//!
//! The value is stored as one string and only when it is not
//! [`Environment::Inherit`]. A file written before this field existed has no
//! key and loads as `Inherit`, so nothing changes for old data. A build that
//! does not know the field ignores the key when reading, but it does not write
//! it back, so **saving with an older build drops the label**; the label
//! returns only when it is set again.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use super::{Connection, ConnectionGroup};

/// Longest custom label kept, in characters.
pub const MAX_ENVIRONMENT_LABEL_CHARS: usize = 24;

/// Deepest group chain walked while resolving the environment, which also
/// ends a cycle in a damaged tree.
const MAX_GROUP_DEPTH: usize = 64;

/// The environment a connection or group belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum Environment {
    /// Not set here: the nearest parent group decides.
    #[default]
    Inherit,
    /// A production system. Guardrails apply.
    Production,
    /// A staging or pre-production system.
    Staging,
    /// A development or test system.
    Development,
    /// Any other user-chosen label, for example `"Lab"`.
    Other(String),
}

impl Environment {
    /// Builds a value from its stored text. Known names and their aliases
    /// (`prod`, `prd`, `live`, `stage`, `dev`; any case) map to their variant,
    /// so the badge and the Production guardrail always agree. The match is
    /// on the whole label only, an empty text or `inherit` to [`Environment::Inherit`],
    /// anything else becomes a sanitised [`Environment::Other`].
    #[must_use]
    pub fn from_label(text: &str) -> Self {
        let label = sanitize_label(text);
        match label.to_lowercase().as_str() {
            "" | "inherit" => Self::Inherit,
            "production" | "prod" | "prd" | "live" => Self::Production,
            "staging" | "stage" => Self::Staging,
            "development" | "dev" => Self::Development,
            _ => Self::Other(label),
        }
    }

    /// Same as [`Self::from_label`]; kept for the command line and `env:`
    /// searches.
    #[must_use]
    pub fn from_alias(text: &str) -> Self {
        Self::from_label(text)
    }

    /// The text written to the configuration. Empty for `Inherit`.
    #[must_use]
    pub fn as_stored(&self) -> &str {
        match self {
            Self::Inherit => "",
            Self::Production => "production",
            Self::Staging => "staging",
            Self::Development => "development",
            Self::Other(label) => label,
        }
    }

    /// The English display text, `None` for `Inherit`. The GUI translates the
    /// three fixed names and shows a custom label as typed.
    #[must_use]
    pub fn display(&self) -> Option<&str> {
        match self {
            Self::Inherit => None,
            Self::Production => Some("Production"),
            Self::Staging => Some("Staging"),
            Self::Development => Some("Development"),
            Self::Other(label) => Some(label),
        }
    }

    /// True when the value is not set here.
    #[must_use]
    pub const fn is_inherit(&self) -> bool {
        matches!(self, Self::Inherit)
    }

    /// True for [`Environment::Production`].
    #[must_use]
    pub const fn is_production(&self) -> bool {
        matches!(self, Self::Production)
    }

    /// Whether this value matches an `env:` search term (a name or alias,
    /// any case). A custom label matches by prefix, the fixed names exactly.
    #[must_use]
    pub fn matches_query(&self, term: &str) -> bool {
        let wanted = Self::from_alias(term);
        if wanted.is_inherit() {
            return false;
        }
        match (&wanted, self) {
            (Self::Other(w), Self::Other(own)) => own.to_lowercase().starts_with(&w.to_lowercase()),
            _ => &wanted == self,
        }
    }
}

impl fmt::Display for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display().unwrap_or(""))
    }
}

impl Serialize for Environment {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_stored())
    }
}

impl<'de> Deserialize<'de> for Environment {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self::from_label(&text))
    }
}

/// Trims, drops control and format characters (bidi overrides, zero-width
/// marks: Unicode category Cf) and limits the length of a custom label.
#[must_use]
pub fn sanitize_label(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_ENVIRONMENT_LABEL_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// True for the Unicode format characters (category Cf) that can reorder or
/// hide text in a label: bidi controls, zero-width marks, tag characters.
// shortcut: a fixed list of the Cf ranges of Unicode 15, no new dependency;
// extend it when a later Unicode version adds a Cf range.
const fn is_format_char(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Whether enabling Tab Broadcast must ask first.
///
/// True when two or more of the
/// sessions it would type into are Production. One production tab among
/// others is not asked about, because a keystroke there goes to one host the
/// user is already looking at.
#[must_use]
pub const fn broadcast_needs_production_confirmation(production_sessions: usize) -> bool {
    production_sessions >= 2
}

/// The environment in force for a connection.
///
/// Its own value when set,
/// otherwise the nearest group in its chain that sets one, otherwise
/// [`Environment::Inherit`] (nothing set anywhere). A dangling parent or a
/// cycle ends the walk.
#[must_use]
pub fn effective_environment(conn: &Connection, groups: &[ConnectionGroup]) -> Environment {
    effective_environment_with(&conn.environment, conn.group_id, |id| {
        groups.iter().find(|g| g.id == id)
    })
}

/// [`effective_environment`] over a caller-supplied group lookup, so callers
/// that already index groups by id need no slice scan.
#[must_use]
pub fn effective_environment_with<'a>(
    own: &Environment,
    group_id: Option<Uuid>,
    lookup: impl Fn(Uuid) -> Option<&'a ConnectionGroup>,
) -> Environment {
    if !own.is_inherit() {
        return own.clone();
    }
    group_environment_with(group_id, lookup)
}

/// The environment a group gives its members: its own value or the nearest
/// parent's.
#[must_use]
pub fn effective_group_environment(group_id: Uuid, groups: &[ConnectionGroup]) -> Environment {
    group_environment_with(Some(group_id), |id| groups.iter().find(|g| g.id == id))
}

fn group_environment_with<'a>(
    start: Option<Uuid>,
    lookup: impl Fn(Uuid) -> Option<&'a ConnectionGroup>,
) -> Environment {
    let mut seen = Vec::new();
    let mut current = start;
    while let Some(id) = current {
        if seen.len() >= MAX_GROUP_DEPTH || seen.contains(&id) {
            break;
        }
        seen.push(id);
        let Some(group) = lookup(id) else { break };
        if !group.environment.is_inherit() {
            return group.environment.clone();
        }
        current = group.parent_id;
    }
    Environment::Inherit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, parent: Option<Uuid>, env: Environment) -> ConnectionGroup {
        let mut g = ConnectionGroup::new(name.to_owned());
        g.parent_id = parent;
        g.environment = env;
        g
    }

    fn conn(group_id: Option<Uuid>, env: Environment) -> Connection {
        let mut c = Connection::new_ssh("c".to_owned(), "h".to_owned(), 22);
        c.group_id = group_id;
        c.environment = env;
        c
    }

    #[test]
    fn nothing_set_stays_inherit() {
        let g = group("g", None, Environment::Inherit);
        let c = conn(Some(g.id), Environment::Inherit);
        assert_eq!(effective_environment(&c, &[g]), Environment::Inherit);
    }

    #[test]
    fn child_inherits_from_nearest_group() {
        let root = group("root", None, Environment::Production);
        let mid = group("mid", Some(root.id), Environment::Inherit);
        let leaf = group("leaf", Some(mid.id), Environment::Inherit);
        let c = conn(Some(leaf.id), Environment::Inherit);
        let groups = [root, mid, leaf];
        assert_eq!(effective_environment(&c, &groups), Environment::Production);
    }

    #[test]
    fn nearest_group_and_own_value_win() {
        let root = group("root", None, Environment::Production);
        let dev = group("dev", Some(root.id), Environment::Development);
        let own = conn(Some(dev.id), Environment::Staging);
        let inherited = conn(Some(dev.id), Environment::Inherit);
        let groups = [root, dev];
        assert_eq!(effective_environment(&own, &groups), Environment::Staging);
        assert_eq!(
            effective_environment(&inherited, &groups),
            Environment::Development
        );
    }

    #[test]
    fn cycle_and_dangling_parent_end_the_walk() {
        let mut a = group("a", None, Environment::Inherit);
        let mut b = group("b", Some(a.id), Environment::Inherit);
        a.parent_id = Some(b.id);
        b.environment = Environment::Inherit;
        let c = conn(Some(a.id), Environment::Inherit);
        assert_eq!(effective_environment(&c, &[a, b]), Environment::Inherit);
        let orphan = conn(Some(Uuid::new_v4()), Environment::Inherit);
        assert_eq!(effective_environment(&orphan, &[]), Environment::Inherit);
    }

    #[test]
    fn labels_normalise() {
        assert_eq!(
            Environment::from_label(" PRODUCTION "),
            Environment::Production
        );
        assert_eq!(Environment::from_label(""), Environment::Inherit);
        assert_eq!(
            Environment::from_label("Lab"),
            Environment::Other("Lab".to_owned())
        );
        assert_eq!(Environment::from_alias("prod"), Environment::Production);
        assert_eq!(Environment::from_alias("dev"), Environment::Development);
        let long = "x".repeat(100);
        assert_eq!(
            Environment::from_label(&long).as_stored().chars().count(),
            MAX_ENVIRONMENT_LABEL_CHARS
        );
        assert_eq!(
            Environment::from_label("a\nb"),
            Environment::Other("ab".to_owned())
        );
    }

    #[test]
    fn bidi_and_zero_width_characters_are_dropped_from_labels() {
        assert_eq!(
            Environment::from_label("La\u{202E}b\u{200B}"),
            Environment::Other("Lab".to_owned())
        );
        // A hidden character cannot keep a Production alias from matching.
        assert_eq!(
            Environment::from_label("pr\u{200B}od"),
            Environment::Production
        );
        assert_eq!(
            Environment::from_label("\u{202E}\u{2066}"),
            Environment::Inherit
        );
        // Ordinary non-ASCII text stays.
        assert_eq!(
            Environment::from_label("Тест"),
            Environment::Other("Тест".to_owned())
        );
    }

    #[test]
    fn aliases_reach_the_guardrail_from_label_and_serde() {
        for text in ["prod", "PROD", " Prd ", "live", "Production"] {
            assert_eq!(
                Environment::from_label(text),
                Environment::Production,
                "{text}"
            );
            let json = serde_json::to_string(text).unwrap();
            let env: Environment = serde_json::from_str(&json).unwrap();
            assert!(env.is_production(), "{text}");
        }
        assert_eq!(Environment::from_label("stage"), Environment::Staging);
        assert_eq!(Environment::from_label("DEV"), Environment::Development);
        // Whole label only: a longer text stays a custom label.
        assert_eq!(
            Environment::from_label("prod-eu"),
            Environment::Other("prod-eu".to_owned())
        );
    }

    #[test]
    fn broadcast_asks_from_two_production_sessions() {
        assert!(!broadcast_needs_production_confirmation(0));
        assert!(!broadcast_needs_production_confirmation(1));
        assert!(broadcast_needs_production_confirmation(2));
    }

    #[test]
    fn query_matching() {
        assert!(Environment::Production.matches_query("prod"));
        assert!(!Environment::Staging.matches_query("prod"));
        assert!(Environment::Other("Lab-1".to_owned()).matches_query("lab"));
        assert!(!Environment::Inherit.matches_query("inherit"));
    }

    #[test]
    fn serde_round_trip_and_old_files() {
        let mut c = conn(None, Environment::Production);
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"environment\":\"production\""), "{json}");
        let back: Connection = serde_json::from_str(&json).unwrap();
        assert_eq!(back.environment, Environment::Production);

        c.environment = Environment::Other("Lab".to_owned());
        let back: Connection = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.environment, Environment::Other("Lab".to_owned()));

        // Inherit is not written, and a file without the key loads as Inherit.
        c.environment = Environment::Inherit;
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("environment"), "{json}");
        let back: Connection = serde_json::from_str(&json).unwrap();
        assert!(back.environment.is_inherit());
    }

    #[test]
    fn group_serde_old_file() {
        let mut g = group("g", None, Environment::Staging);
        let json = serde_json::to_string(&g).unwrap();
        let back: ConnectionGroup = serde_json::from_str(&json).unwrap();
        assert_eq!(back.environment, Environment::Staging);
        g.environment = Environment::Inherit;
        let json = serde_json::to_string(&g).unwrap();
        assert!(!json.contains("environment"));
        let back: ConnectionGroup = serde_json::from_str(&json).unwrap();
        assert!(back.environment.is_inherit());
    }
}
