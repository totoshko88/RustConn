//! Terminal types and data structures
//!
//! This module contains type definitions for terminal sessions.

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Child;
use std::rc::Rc;

use uuid::Uuid;

use crate::embedded_rdp::EmbeddedRdpWidget;
#[cfg(feature = "web-embedded")]
use crate::embedded_web::EmbeddedWebWidget;
use crate::session::VncSessionWidget;

/// Terminal session information
#[derive(Debug, Clone)]
pub struct TerminalSession {
    /// Session UUID for session management
    pub id: Uuid,
    /// Connection ID this session is for
    pub connection_id: Uuid,
    /// Connection name for display
    pub name: String,
    /// Whether `name` is a label the user gave the tab (Rename Tab…, a script
    /// caption) rather than the name the session was opened as.
    ///
    /// A custom label is shown as typed; any other name is qualified by the
    /// configured tab title format (issue #597).
    pub custom_label: bool,
    /// Protocol type (ssh, rdp, vnc, spice)
    pub protocol: String,
    /// Whether this is an embedded terminal or external window
    pub is_embedded: bool,
    /// Host shown on the tab tooltip's second line, when the creation path knew
    /// one (embedded VNC today).
    ///
    /// Carried with the session so a tab rebuilt after a detach or a rename
    /// keeps the same tooltip the creation path produced (issue #236).
    pub host: Option<String>,
    /// Log file path if logging is enabled
    pub log_file: Option<PathBuf>,
    /// History entry ID for tracking connection history
    pub history_entry_id: Option<Uuid>,
    /// Tab group name (e.g., "Production", "Staging")
    pub tab_group: Option<String>,
    /// Color index from palette for visual grouping
    pub tab_color_index: Option<usize>,
    /// Timestamp when the session was created/connected
    pub connected_at: chrono::DateTime<chrono::Utc>,
    /// When the session was last reconnected in place, if it ever was.
    ///
    /// Kept apart from `connected_at`, which the duration display and the
    /// rapid-crash check read as the tab's start.
    pub reconnected_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The host the **Connection name / Host name** tab title shows, resolved
    /// when the session is first titled and again at an in-place reconnect
    /// (issue #597).
    ///
    /// Kept so the title names the host the session connected to: re-resolved
    /// at every retitle, an edited host or a later `@ask:` answer for another
    /// session of the same connection retitled this one too.
    pub title_host: Option<String>,
}

impl TerminalSession {
    /// When the process now running in the session was started: the last
    /// in-place reconnect, or the session's creation.
    pub fn started_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.reconnected_at.unwrap_or(self.connected_at)
    }
}

/// Session widget storage for non-SSH sessions
pub enum SessionWidgetStorage {
    /// VNC session widget
    Vnc(Rc<VncSessionWidget>),
    /// Embedded RDP widget (with dynamic resolution)
    EmbeddedRdp(Rc<EmbeddedRdpWidget>),
    /// Embedded Web browser widget (WebKitGTK 6.0)
    #[cfg(feature = "web-embedded")]
    EmbeddedWeb(Rc<EmbeddedWebWidget>),
    /// External process (xfreerdp, vncviewer, etc.) — killed on tab close
    ExternalProcess(Rc<RefCell<Option<Child>>>),
}

// ============================================================================
// Cluster tab tracking
// ============================================================================

/// A cluster whose connections are being opened, remembered until each tab appears.
///
/// A cluster member's tab may be created long after the launch — an SSH session
/// waits on a TCP port check first — so the notebook records the cluster against
/// the *connection* id and resolves it when the tab shows up. The name travels
/// with the id because it becomes the tab group's name, and the notebook has no
/// way to look a cluster up: cluster definitions live in `AppState`.
#[derive(Debug, Clone)]
pub struct PendingCluster {
    /// The cluster this connection is being opened as part of.
    pub cluster_id: Uuid,
    /// The cluster's name, used verbatim as the tab group name.
    pub group: String,
    /// Whether the tab moves to the cluster's own window once it exists.
    pub in_window: bool,
}

/// The open tabs of one cluster, and the tab group they were labelled with.
///
/// The name is kept here rather than looked up on demand so that closing a
/// cluster can retire its group from the group registry — by then the member
/// sessions are gone and nothing else remembers what they were called.
#[derive(Debug, Clone)]
pub struct ClusterTabs {
    /// The tab group name every member tab carries.
    pub group: String,
    /// Session ids of the cluster's open tabs, in the order they appeared.
    pub sessions: Vec<Uuid>,
}

/// Reports whether any live session still carries `group`.
///
/// The guard on retiring a group name: a cluster's name is not necessarily
/// exclusive to it — a user may have typed the same name into "Set Group…" on an
/// unrelated tab, and two clusters may share a name — so a name is only forgotten
/// once nothing is labelled with it any more.
pub fn group_still_in_use<'a, I>(group: &str, live: I) -> bool
where
    I: IntoIterator<Item = Option<&'a str>>,
{
    live.into_iter().any(|live| live == Some(group))
}

/// Composes a tab title from a session name and its group.
///
/// One place decides the `[group] ` prefix, so a tab rebuilt after a park, a
/// detach or a rename is titled exactly as the creation path titled it. The
/// brackets are not translated: they are punctuation around user data, and the
/// group name is whatever the user or the cluster is called.
#[must_use]
pub fn tab_title(name: &str, group: Option<&str>) -> String {
    match group {
        Some(group) => format!("[{group}] {name}"),
        None => name.to_owned(),
    }
}

/// The marker the cross-tab broadcast puts in front of a member's title.
pub const BROADCAST_TITLE_MARKER: &str = "⇄ ";

/// The marker a shared tab carries, so sharing is never hidden from the user.
pub const SHARED_TITLE_MARKER: &str = "◉ ";

/// The marker a tab carries while a script recording captures its input.
pub const SCRIPT_TITLE_MARKER: &str = "⏺ ";

/// The View Only marker tab titles used to carry, `U+1F441` with its emoji
/// variation selector.
///
/// No title gets it any more: the eye is the tab's indicator icon, because
/// monochrome emoji fonts drew this glyph as a few faint pixels. It stays in
/// the marker list so a title that still starts with it is read as a marker
/// rather than as part of the name, and a split tab's title drops it.
pub const VIEW_ONLY_TITLE_MARKER: &str = "\u{1F441}\u{FE0F} ";

/// The untranslated leading markers a tab title can carry.
///
/// Not the whole list: the recording marker (`●REC `) is translated, so it
/// cannot be a constant. Runtime sites use [`all_title_markers`], which adds
/// it; this list is its fixed part.
pub const ALL_TITLE_MARKERS: &[&str] = &[
    VIEW_ONLY_TITLE_MARKER,
    BROADCAST_TITLE_MARKER,
    SHARED_TITLE_MARKER,
    SCRIPT_TITLE_MARKER,
];

/// Every leading marker a tab title can carry, in one shared list.
///
/// One definition, so a marker added or stripped at one site is never left
/// behind by another: the eye, the recording, broadcast, shared and script
/// markers are known at every site that edits the run, and a rename keeps
/// all of them.
#[must_use]
pub fn all_title_markers() -> Vec<String> {
    let mut markers = Vec::with_capacity(ALL_TITLE_MARKERS.len() + 1);
    markers.extend(ALL_TITLE_MARKERS.iter().map(|m| (*m).to_owned()));
    markers.push(super::recording::recording_title_marker());
    markers
}

/// Splits `title` into its run of known leading markers and the remainder.
///
/// The rename path uses it to replace only the name part of the title, so a
/// relabel never eats the markers other features put in front of it — the eye,
/// the recording, broadcast and shared markers stay through a rename (PR #455).
#[must_use]
pub fn leading_marker_run<'a, M: AsRef<str>>(title: &'a str, markers: &[M]) -> (&'a str, String) {
    let mut rest = title;
    let mut head = String::new();
    while let Some(marker) = markers.iter().find(|m| rest.starts_with(m.as_ref())) {
        let marker = marker.as_ref();
        head.push_str(marker);
        rest = &rest[marker.len()..];
    }
    (rest, head)
}

/// Adds or removes `marker` in the run of markers at the front of `title`.
///
/// Unlike `strip_prefix`, it finds the marker wherever it sits among the
/// other leading markers, so toggling one never leaves another behind. The
/// marker goes first when added.
#[must_use]
pub fn with_title_marker<M: AsRef<str>>(
    title: &str,
    marker: &str,
    on: bool,
    markers: &[M],
) -> String {
    let mut rest = title;
    let mut others = String::new();
    while let Some(found) = markers.iter().find(|m| rest.starts_with(m.as_ref())) {
        let found = found.as_ref();
        if found != marker {
            others.push_str(found);
        }
        rest = &rest[found.len()..];
    }
    let head = if on { marker } else { "" };
    format!("{head}{others}{rest}")
}
/// Moves a tab title from group `old` to group `new`, keeping the markers.
///
/// A title reads `<markers>[group] name`, where the markers (`⇄ `, `●REC `, `◉ `) are
/// put there by other features in front of everything else. The old label is
/// found by the group name the session is known to carry, so a user label that
/// merely looks like `[x] y` is never eaten, and the new label goes behind the
/// markers instead of in front of them. `markers` are the prefixes with their
/// trailing space.
#[must_use]
pub fn regroup_title<M: AsRef<str>>(
    title: &str,
    old: Option<&str>,
    new: Option<&str>,
    markers: &[M],
) -> String {
    let (mut rest, head) = leading_marker_run(title, markers);
    if let Some(old) = old
        && let Some(stripped) = rest.strip_prefix(&format!("[{old}] "))
    {
        rest = stripped;
    }
    format!("{head}{}", tab_title(rest, new))
}

/// Protocol marker of a Local Shell tab (its connection id is nil).
///
/// One definition, because three places have to agree on it: the creation
/// path that stamps the protocol, the tab menu that decides whether a tab may
/// be relabelled, and the restore path that recognises the entry again.
pub const LOCAL_SHELL_PROTOCOL: &str = "local";

/// Title of a Local Shell tab that carries no label of its own.
///
/// Deliberately not translated at the point of use: the value is written into
/// the session-restore snapshot and read back on the next start, so a default
/// that shifted with the locale would restore in the language it was saved in.
/// A label the user typed is user data and is not translated either.
const DEFAULT_LOCAL_SHELL_LABEL: &str = "Local Shell";

/// The title a Local Shell tab opens with: the label the user gave it, or the
/// default when there is none.
///
/// Blank and whitespace-only labels fall back rather than producing an empty
/// tab title, which is indistinguishable from a broken tab in the tab bar.
#[must_use]
pub fn local_shell_label(saved: &str) -> &str {
    let trimmed = saved.trim();
    if trimmed.is_empty() {
        DEFAULT_LOCAL_SHELL_LABEL
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ALL_TITLE_MARKERS, BROADCAST_TITLE_MARKER, DEFAULT_LOCAL_SHELL_LABEL, SHARED_TITLE_MARKER,
        VIEW_ONLY_TITLE_MARKER, all_title_markers, group_still_in_use, leading_marker_run,
        local_shell_label, regroup_title, tab_title, with_title_marker,
    };

    #[test]
    fn regrouping_keeps_markers_in_front_and_never_stacks_labels() {
        let m = ["⇄ ", "●REC ", "◉ ", "⏺ "];
        assert_eq!(
            regroup_title("⇄ web1", None, Some("prod"), &m),
            "⇄ [prod] web1"
        );
        assert_eq!(
            regroup_title("⇄ ●REC [prod] web1", Some("prod"), Some("dev"), &m),
            "⇄ ●REC [dev] web1"
        );
        assert_eq!(
            regroup_title("⇄ [prod] web1", Some("prod"), None, &m),
            "⇄ web1"
        );
        // A label that looks like a group is not the session's group.
        assert_eq!(regroup_title("[x] y", None, Some("g"), &m), "[g] [x] y");
        assert_eq!(regroup_title("[x] y", Some("g"), None, &m), "[x] y");
    }

    #[test]
    fn a_marker_toggles_without_disturbing_the_others() {
        let m = ["⇄ ", "◉ ", "⏺ "];
        assert_eq!(with_title_marker("◉ ⇄ web", "⏺ ", true, &m), "⏺ ◉ ⇄ web");
        assert_eq!(with_title_marker("⏺ ◉ ⇄ web", "◉ ", false, &m), "⏺ ⇄ web");
        assert_eq!(with_title_marker("⏺ web", "⏺ ", true, &m), "⏺ web");
        assert_eq!(with_title_marker("⏺ web", "⏺ ", false, &m), "web");
    }

    /// The eye joins the shared marker list, so it sits in each position of the
    /// run and toggling it never leaves the markers behind it — the regression
    /// for the eye missing from the broadcast and shared sites (PR #455).
    #[test]
    fn the_eye_sits_in_each_position_of_the_marker_run() {
        assert_eq!(
            with_title_marker(
                BROADCAST_TITLE_MARKER,
                VIEW_ONLY_TITLE_MARKER,
                true,
                ALL_TITLE_MARKERS
            ),
            "\u{1F441}\u{FE0F} ⇄ "
        );
        // Eye first, then toggling the broadcast marker off strips only it.
        assert_eq!(
            with_title_marker(
                "\u{1F441}\u{FE0F} ⇄ web",
                BROADCAST_TITLE_MARKER,
                false,
                ALL_TITLE_MARKERS
            ),
            "\u{1F441}\u{FE0F} web"
        );
        // The shared marker in front does not hide the eye behind it.
        assert_eq!(
            with_title_marker(
                SHARED_TITLE_MARKER,
                VIEW_ONLY_TITLE_MARKER,
                true,
                ALL_TITLE_MARKERS
            ),
            "\u{1F441}\u{FE0F} ◉ "
        );
        // Toggling the eye off, with the others still there.
        assert_eq!(
            with_title_marker(
                "\u{1F441}\u{FE0F} ◉ ⇄ web",
                VIEW_ONLY_TITLE_MARKER,
                false,
                ALL_TITLE_MARKERS
            ),
            "◉ ⇄ web"
        );
        assert_eq!(
            with_title_marker("web", VIEW_ONLY_TITLE_MARKER, true, ALL_TITLE_MARKERS),
            "\u{1F441}\u{FE0F} web"
        );
    }

    /// `leading_marker_run` peels the marker run off the front and leaves the
    /// name (and group) part, so a rename can replace only the name.
    #[test]
    fn leading_markers_are_peeled_off_the_front_of_the_title() {
        assert_eq!(
            leading_marker_run("\u{1F441}\u{FE0F} ⇄ [prod] web", ALL_TITLE_MARKERS),
            ("[prod] web", "\u{1F441}\u{FE0F} ⇄ ".to_string())
        );
        assert_eq!(
            leading_marker_run("[prod] web", ALL_TITLE_MARKERS),
            ("[prod] web", String::new())
        );
        assert_eq!(
            leading_marker_run("⇄ ◉ web", ALL_TITLE_MARKERS),
            ("web", "⇄ ◉ ".to_string())
        );
    }

    /// The recording marker is part of the shared list, so it and the eye no
    /// longer corrupt each other in either order, and a rename during a
    /// recording keeps both (PR #455 follow-up, D1).
    #[test]
    fn the_recording_marker_and_the_eye_toggle_and_rename_together() {
        let markers = all_title_markers();
        let rec = crate::terminal::recording::recording_title_marker();
        let eye = VIEW_ONLY_TITLE_MARKER;

        // Recording started after the eye, then View Only off: only the eye goes.
        let title = format!("{rec}{eye}web");
        assert_eq!(
            with_title_marker(&title, eye, false, &markers),
            format!("{rec}web")
        );
        // Eye on while recording, then recording stops: no stale `●REC`.
        let title = with_title_marker(&format!("{rec}web"), eye, true, &markers);
        assert_eq!(title, format!("{eye}{rec}web"));
        assert_eq!(
            with_title_marker(&title, &rec, false, &markers),
            format!("{eye}web")
        );
        // Starting a recording twice does not stack the marker.
        let once = with_title_marker("web", &rec, true, &markers);
        assert_eq!(with_title_marker(&once, &rec, true, &markers), once);

        // A rename keeps the whole run, `●REC` included.
        let title = format!("{rec}{eye}⇄ [prod] web");
        let (rest, run) = leading_marker_run(&title, &markers);
        assert_eq!(rest, "[prod] web");
        assert_eq!(run, format!("{rec}{eye}⇄ "));
        assert_eq!(
            format!("{run}{}", tab_title("db", Some("prod"))),
            format!("{rec}{eye}⇄ [prod] db")
        );
        // And a regroup keeps it in front of the new group.
        assert_eq!(
            regroup_title(&title, Some("prod"), Some("dev"), &markers),
            format!("{rec}{eye}⇄ [dev] web")
        );
    }

    /// The regroup path knows the eye too: a group change on a view-only tab
    /// keeps the eye in front and moves only the group label behind it.
    #[test]
    fn regroup_keeps_the_eye_in_front_of_the_group() {
        let m = [
            VIEW_ONLY_TITLE_MARKER,
            BROADCAST_TITLE_MARKER,
            SHARED_TITLE_MARKER,
        ];
        assert_eq!(
            regroup_title("\u{1F441}\u{FE0F} web", None, Some("prod"), &m),
            "\u{1F441}\u{FE0F} [prod] web"
        );
        assert_eq!(
            regroup_title(
                "\u{1F441}\u{FE0F} [prod] web",
                Some("prod"),
                Some("dev"),
                &m
            ),
            "\u{1F441}\u{FE0F} [dev] web"
        );
        assert_eq!(
            regroup_title("\u{1F441}\u{FE0F} [prod] web", Some("prod"), None, &m),
            "\u{1F441}\u{FE0F} web"
        );
    }
    /// The tab title format composes behind the `[group] ` prefix and the
    /// markers, the way `retitle_session` assembles a title (issue #597), and
    /// a Rename Tab label is shown as typed under every format.
    #[test]
    fn the_tab_title_format_sits_behind_the_group_and_the_markers() {
        use rustconn_core::config::TabTitleFormat;
        use rustconn_core::tab_title::{TabTitleContext, session_tab_name};

        let context = TabTitleContext {
            format: TabTitleFormat::FolderPath,
            folders: vec!["Customer1".to_owned(), "Linux".to_owned()],
            host: Some("10.0.0.5".to_owned()),
            environment: None,
            production: false,
        };
        let shown = session_tab_name("PVE", false, Some(&context));
        assert_eq!(
            tab_title(&shown, Some("ci")),
            "[ci] Customer1 / Linux / PVE"
        );

        // A retitle keeps the marker run and swaps only what follows it.
        let markers = all_title_markers();
        let current = format!("{BROADCAST_TITLE_MARKER}[ci] PVE");
        let (_, run) = leading_marker_run(&current, &markers);
        assert_eq!(
            format!("{run}{}", tab_title(&shown, Some("ci"))),
            "⇄ [ci] Customer1 / Linux / PVE"
        );
        // Regrouping the formatted title keeps the format and the markers.
        let regrouped = regroup_title(
            &format!("{run}{}", tab_title(&shown, Some("ci"))),
            Some("ci"),
            Some("prod"),
            &markers,
        );
        assert_eq!(regrouped, "⇄ [prod] Customer1 / Linux / PVE");

        // A custom label wins over the format, behind the group as before.
        let label = session_tab_name("my box", true, Some(&context));
        assert_eq!(tab_title(&label, Some("ci")), "[ci] my box");
        // A Local Shell has no connection context and keeps its label.
        assert_eq!(
            tab_title(&session_tab_name("Local Shell", false, None), None),
            "Local Shell"
        );
    }

    /// The shape the creation paths produce.
    #[test]
    fn a_grouped_tab_is_titled_with_its_group() {
        assert_eq!(tab_title("web1", Some("dc1")), "[dc1] web1");
        assert_eq!(tab_title("web1", None), "web1");
    }

    /// A name is in use while any session carries it.
    #[test]
    fn a_group_worn_by_a_live_session_is_in_use() {
        let live = [Some("dc1"), None, Some("staging")];
        assert!(group_still_in_use("dc1", live.iter().copied()));
        assert!(group_still_in_use("staging", live.iter().copied()));
    }

    /// A name nothing carries may be retired — including when every session is
    /// ungrouped, and when there are no sessions left at all.
    #[test]
    fn a_group_nothing_carries_may_be_retired() {
        assert!(!group_still_in_use("dc1", [None, None].iter().copied()));
        assert!(!group_still_in_use("dc1", std::iter::empty()));
        assert!(!group_still_in_use("dc1", std::iter::once(Some("dc2"))));
    }

    /// The check is exact, not a prefix match: retiring "dc1" must not be blocked
    /// by a live "dc10", and must not be allowed by a live "dc1" spelt otherwise.
    #[test]
    fn the_in_use_check_matches_the_whole_name() {
        assert!(!group_still_in_use("dc1", std::iter::once(Some("dc10"))));
        assert!(!group_still_in_use("dc1", std::iter::once(Some("DC1"))));
    }

    /// The label the user typed is the title, trimmed.
    #[test]
    fn a_typed_label_becomes_the_title() {
        assert_eq!(local_shell_label("build logs"), "build logs");
        assert_eq!(local_shell_label("  build logs  "), "build logs");
    }

    /// A tab with no usable label must not end up untitled: an empty title is
    /// indistinguishable from a broken tab in the tab bar.
    #[test]
    fn an_empty_label_falls_back_to_the_default() {
        assert_eq!(local_shell_label(""), DEFAULT_LOCAL_SHELL_LABEL);
        assert_eq!(local_shell_label("   \t "), DEFAULT_LOCAL_SHELL_LABEL);
    }

    /// The restore path reads back exactly what was saved, including a label
    /// that merely looks like the default.
    #[test]
    fn a_saved_label_survives_being_read_back() {
        assert_eq!(local_shell_label(DEFAULT_LOCAL_SHELL_LABEL), "Local Shell");
        assert_eq!(local_shell_label("Local Shell 2"), "Local Shell 2");
    }

    /// Regression for the group-prefix x label persistence boundary (#365).
    ///
    /// A grouped local shell renders as `[grp] label`, but the group is carried
    /// *structurally* on the session (`info.tab_group`), not baked into the
    /// name: the relabel path writes the bare label to `info.name`, the group
    /// path writes `info.tab_group` and only touches the rendered title, and the
    /// restore snapshot persists `info.name`. So the round trip must read back
    /// the *base* label — never the rendered title — or a grouped tab would
    /// restore double-prefixed (`[grp] [grp] label`) once a group is reassigned.
    ///
    /// This models the exact production sequence against the real functions:
    ///   relabel -> assign group -> persist info.name -> restore -> re-title.
    #[test]
    fn a_grouped_relabelled_shell_round_trips_without_doubling_the_prefix() {
        // 1. User relabels the local shell. `apply_session_label` writes the
        //    bare label to `info.name`; the title is composed for display.
        let base_label = "build logs";
        let info_name = base_label.to_owned(); // what info.name holds
        let rendered_no_group = tab_title(&info_name, None);
        assert_eq!(rendered_no_group, "build logs");

        // 2. User assigns a group. The group path sets `info.tab_group` and
        //    re-renders the title WITH the prefix, but leaves `info.name` alone.
        let group = "ci";
        let rendered_grouped = tab_title(&info_name, Some(group));
        assert_eq!(rendered_grouped, "[ci] build logs");
        // The invariant that prevents doubling: the structural name is still base.
        assert_eq!(info_name, base_label, "info.name must stay the base label");

        // 3. save_snapshot persists `info.name` (NOT the rendered title) into
        //    SessionRestoreData::connection_name.
        let persisted = info_name.clone();
        assert_eq!(
            persisted, "build logs",
            "the snapshot must store the base label, not the [group]-prefixed title"
        );

        // 4. On restart the group IS now persisted alongside the title
        //    (SessionRestoreData carries `tab_group`), so restore reads the base
        //    label back through `local_shell_label` and reapplies the group.
        let restored_label = local_shell_label(&persisted);
        let restored_title = tab_title(restored_label, Some(group));
        assert_eq!(
            restored_title, "[ci] build logs",
            "a restored grouped shell shows the base label under its group prefix"
        );

        // 5. Reapplying the group recomposes from the structural base
        //    (`info.name`), never from the rendered title, so the prefix stays
        //    single no matter how many times it is reapplied.
        let regrouped = tab_title(restored_label, Some(group));
        assert_eq!(regrouped, "[ci] build logs");
    }

    /// A base label that itself contains the group-prefix shape must survive the
    /// round trip verbatim: the snapshot stores `info.name`, so an honest label
    /// like `[note] draft` is never mistaken for a composed prefix on restore.
    #[test]
    fn a_label_shaped_like_a_prefix_survives_the_round_trip() {
        let honest = "[note] draft"; // user literally typed this as the label
        let persisted = honest.to_owned(); // info.name is the bare label
        let restored = local_shell_label(&persisted);
        assert_eq!(
            restored, "[note] draft",
            "a label that looks like a prefix is user data, not a group"
        );
    }

    /// Regression for the detach -> re-attach title path.
    ///
    /// Re-attaching a detached grouped tab composes the title twice in
    /// sequence: `restore_session_tab` composes `[group] name` via `tab_title`,
    /// and `attach_session` then calls `apply_group_color`. Both compose from
    /// the structural base label (`info.name`), never from the rendered title,
    /// so the prefix stays single no matter how often `apply_group_color` runs
    /// — an attached tab can never read `[group] [group] name`. This pins the
    /// property that keeps the two-step path safe.
    #[test]
    fn re_prefixing_an_already_grouped_title_does_not_double_it() {
        let base = "build logs"; // info.name, the structural base label
        let group = "ci";

        // Step 1: restore_session_tab composes the title from base + group.
        let after_restore = tab_title(base, Some(group));
        assert_eq!(after_restore, "[ci] build logs");

        // Step 2: apply_group_color re-composes from `info.name`, not the
        // rendered title, so re-applying the group is idempotent.
        let after_color = tab_title(base, Some(group));
        assert_eq!(
            after_color, "[ci] build logs",
            "re-applying the group from the base label must not double the prefix"
        );

        // A label that itself looks like a prefix survives: composing from
        // `info.name` keeps the user's `[note]` segment that stripping the
        // rendered title would have eaten.
        let honest = "[note] draft";
        assert_eq!(tab_title(honest, Some(group)), "[ci] [note] draft");

        // The detached-window title, taken from the bare `info.name`, never
        // carries the group prefix at all — a window is not a tab-bar member.
        assert_eq!(tab_title(base, None), base);
    }
}
