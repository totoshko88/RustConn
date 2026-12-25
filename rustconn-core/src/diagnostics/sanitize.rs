//! Keeping what must not be shared out of a report.
//!
//! Two layers. The first is structural: a report is built from typed
//! [`Field`]s, and [`Field::visible_in`] decides which a level may print, so a
//! user name, an identifier or a secret has no way in. The second is this
//! module's [`scrub`] and [`clean`], for the few free texts that do get in
//! (a program's error line, a host name that a user typed): they are cut to one
//! short line and stripped of what looks like a credential. The scrubber is the
//! second fence; it is not what keeps secrets out.

use std::sync::LazyLock;

use regex::Regex;

use super::model::{Detail, DiagnosticsReport, Field};

/// Who is running, so their name and home directory can be removed from text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    /// The login name.
    pub user: Option<String>,
    /// The home directory.
    pub home: Option<String>,
    /// This computer's host name.
    pub host: Option<String>,
}

impl Identity {
    /// The identity of the running process, from the environment.
    #[must_use]
    pub fn current() -> Self {
        Self {
            user: std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .ok()
                .filter(|u| !u.is_empty()),
            home: dirs::home_dir().map(|p| p.display().to_string()),
            host: hostname::get()
                .ok()
                .and_then(|h| h.into_string().ok())
                .filter(|h| !h.is_empty()),
        }
    }
}

/// The longest text a free field may carry into a report.
pub const MAX_FREE_TEXT: usize = 160;

static USERINFO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([a-z][a-z0-9+.\-]*://)[^/\s@]*@").expect("static pattern"));
static KEYED_SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(pass(?:word|wd|phrase)?|secret|token|api[_-]?key|authorization|bearer)\b(\s*[=:]\s*|\s+)\S+",
    )
    .expect("static pattern")
});
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
        .expect("static pattern")
});
static USER_AT_HOST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[\w.\-]+@([\w.\-]+)").expect("static pattern"));
static LONG_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9+/_\-=]{32,}").expect("static pattern"));
static ABS_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"~?(?:/[^\s/:'"]+){2,}"#).expect("static pattern"));

/// Replaces `needle` where it is not part of a longer word, so the user "bob"
/// does not turn "bobcat" into `<user>cat`.
fn replace_word(text: &str, needle: &str, with: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut before: Option<char> = None;
    while let Some(at) = rest.find(needle) {
        let end = at + needle.len();
        let prev = rest[..at].chars().next_back().or(before);
        let standalone = !prev.is_some_and(word) && !rest[end..].chars().next().is_some_and(word);
        out.push_str(&rest[..at]);
        out.push_str(if standalone { with } else { needle });
        before = needle.chars().next_back();
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Replaces what looks like a credential, an identity or a path in `text`.
///
/// Known literals (the user name, the home directory, this computer's name) go
/// first, because the others would cut them in pieces.
#[must_use]
pub fn scrub(text: &str, who: &Identity) -> String {
    let mut out = text.to_string();
    if let Some(home) = who.home.as_deref().filter(|h| h.len() > 1) {
        out = out.replace(home, "~");
    }
    if let Some(user) = who.user.as_deref().filter(|u| u.chars().count() >= 2) {
        out = replace_word(&out, user, "<user>");
    }
    if let Some(host) = who.host.as_deref().filter(|h| h.chars().count() >= 2) {
        out = out.replace(host, "<this-host>");
    }
    out = USERINFO.replace_all(&out, "${1}<redacted>@").into_owned();
    out = KEYED_SECRET
        .replace_all(&out, "${1}=<redacted>")
        .into_owned();
    out = UUID.replace_all(&out, "<id>").into_owned();
    out = USER_AT_HOST.replace_all(&out, "<user>@${1}").into_owned();
    out = LONG_TOKEN.replace_all(&out, "<redacted>").into_owned();
    // A path inside a URL loses its directories too; that is the safe side of
    // the same rule.
    ABS_PATH
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let last = caps[0].rsplit('/').next().unwrap_or_default();
            format!("<path>/{last}")
        })
        .into_owned()
}

/// `text` as one short, printable line: control characters become spaces,
/// runs of white space collapse, and anything past `max` characters is cut.
///
/// This is what stops a host name or a message with a line break from writing
/// a line of its own in a report.
#[must_use]
pub fn clean(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut out = String::with_capacity(flat.len().min(max + 3));
    let mut count = 0;
    for word in flat.split_whitespace() {
        if count > 0 {
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count >= max {
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// The last element of a path, as text.
#[must_use]
pub fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A copy of `report` that holds only what `detail` allows, for JSON output.
///
/// The text report filters by field kind as it prints; this applies the same
/// rule to the data itself, so `--format json` is as safe as Copy Report.
#[must_use]
pub fn redacted(report: &DiagnosticsReport, detail: Detail, who: &Identity) -> DiagnosticsReport {
    let mut out = report.clone();
    out.app_version = clean(&report.app_version, 30);
    out.protocol = clean(&report.protocol, 20);
    out.connection_name = if detail == Detail::Detailed {
        clean(&scrub(&report.connection_name, who), 80)
    } else {
        String::new()
    };
    for step in &mut out.steps {
        for check in &mut step.checks {
            let fields = std::mem::take(&mut check.finding.fields);
            check.finding.fields = fields
                .into_iter()
                .filter_map(|f| redact_field(f, detail, who))
                .collect();
        }
    }
    out
}

fn redact_field(field: Field, detail: Detail, who: &Identity) -> Option<Field> {
    let detailed = detail == Detail::Detailed;
    Some(match field {
        // The alias stays, so a reader can tell which hop a check is about.
        Field::Host(target, host) => Field::Host(
            target,
            if detailed {
                clean(&scrub(&host, who), 253)
            } else {
                String::new()
            },
        ),
        Field::File(path) if detailed => Field::File(file_name(&path).into()),
        Field::Raw(text) if detailed => Field::Raw(clean(&scrub(&text, who), MAX_FREE_TEXT)),
        Field::ConnectionName(_) | Field::File(_) | Field::Raw(_) => return None,
        Field::Version(v) => Field::Version(clean(&scrub(&v, who), 40)),
        Field::CredentialKind(k) => Field::CredentialKind(clean(&k, 20)),
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who() -> Identity {
        Identity {
            user: Some("alice".into()),
            home: Some("/home/alice".into()),
            host: Some("alice-laptop".into()),
        }
    }

    #[test]
    fn a_short_user_name_is_replaced_only_as_a_whole_word() {
        let who = Identity {
            user: Some("bob".into()),
            ..Identity::default()
        };
        assert_eq!(
            scrub("bob ran bobcat as bob, not xbob_", &who),
            "<user> ran bobcat as <user>, not xbob_"
        );
        assert_eq!(scrub("bobbob", &who), "bobbob");
    }

    #[test]
    fn scrub_removes_credentials_and_identity() {
        let text = "ssh://bob:s3cr3t@db.example.com failed: password=hunter2 \
                    token: abcDEF123 for alice@db.example.com key /home/alice/.ssh/id_ed25519 \
                    on alice-laptop id 3f2b8c1e-1111-4222-8333-444455556666";
        let out = scrub(text, &who());
        for needle in [
            "bob",
            "s3cr3t",
            "hunter2",
            "abcDEF123",
            "alice",
            "3f2b8c1e",
            "/home",
        ] {
            assert!(!out.contains(needle), "{needle:?} left in {out:?}");
        }
        assert!(out.contains("db.example.com"));
    }

    #[test]
    fn scrub_removes_long_tokens_and_bearer_headers() {
        let long = "A".repeat(40);
        let out = scrub(&format!("Authorization: Bearer {long} then {long}"), &who());
        assert!(!out.contains(&long), "{out}");
    }

    #[test]
    fn scrub_keeps_only_the_file_name_of_a_path() {
        let out = scrub(
            "cannot open /etc/ssh/keys/prod/id_rsa now",
            &Identity::default(),
        );
        assert_eq!(out, "cannot open <path>/id_rsa now");
    }

    #[test]
    fn one_letter_user_name_is_not_replaced_everywhere() {
        let who = Identity {
            user: Some("a".into()),
            ..Identity::default()
        };
        assert_eq!(scrub("a banana", &who), "a banana");
    }

    #[test]
    fn clean_makes_one_short_line() {
        assert_eq!(
            clean("a\nb\r\n[Result] FAILED\t\u{1b}[31m", 80),
            "a b [Result] FAILED [31m"
        );
        let long = "x".repeat(300);
        let out = clean(&long, 10);
        assert_eq!(out.chars().count(), 11);
        assert!(out.ends_with('…'));
    }
}
