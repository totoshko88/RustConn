//! The name a session's tab shows, from the configured [`TabTitleFormat`]
//! (issue #597).
//!
//! Pure and headless: the GUI hands in the session's label and what it knows
//! about the saved connection behind it, and gets back the name to put in the
//! tab title, behind the `[group] ` prefix and the title markers it owns. The
//! sidebar never goes through here.

use uuid::Uuid;

use crate::config::TabTitleFormat;
use crate::models::ConnectionGroup;
use crate::secret::hierarchy::KeePassHierarchy;

/// Separates the folders and the name in a composed title: `Customer1 / PVE`.
///
/// Punctuation around user data, so it is not translated.
pub const TITLE_SEPARATOR: &str = " / ";

/// What the tab title format needs to know about a session's saved connection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabTitleContext {
    /// The format chosen in Settings.
    pub format: TabTitleFormat,
    /// The folders the connection sits in, outermost first; empty when it is
    /// in no folder.
    pub folders: Vec<String>,
    /// The host connected to, with its `${…}` references resolved; `None` for
    /// a connection without one.
    pub host: Option<String>,
    /// The short environment word to put in front of the title (`PROD`),
    /// already translated; `None` when the connection has no environment. It
    /// is text, so the tab says it without colour, to a screen reader too.
    pub environment: Option<String>,
    /// The connection's effective environment is Production. Terminals of such
    /// a session always confirm a multi-line paste.
    pub production: bool,
}

impl TabTitleContext {
    /// The context of a connection in `group_id`, its folder path walked
    /// through `groups` by [`KeePassHierarchy::resolve_group_path`], which stops
    /// at a missing or cyclic parent.
    #[must_use]
    pub fn for_connection(
        format: TabTitleFormat,
        group_id: Option<Uuid>,
        groups: &[ConnectionGroup],
        host: Option<&str>,
    ) -> Self {
        Self {
            format,
            folders: group_id.map_or_else(Vec::new, |id| {
                KeePassHierarchy::resolve_group_path(id, groups)
            }),
            host: host.map(str::to_owned),
            environment: None,
            production: false,
        }
    }
}

/// Separates the environment word from the name in a title: `PROD · PVE`.
pub const ENVIRONMENT_SEPARATOR: &str = " \u{b7} ";

/// `title` behind the context's environment word, if it has one.
fn with_environment(title: String, context: Option<&TabTitleContext>) -> String {
    match context.and_then(|c| c.environment.as_deref()) {
        Some(word) if !word.is_empty() => format!("{word}{ENVIRONMENT_SEPARATOR}{title}"),
        _ => title,
    }
}

/// The name a session's tab shows.
///
/// `name` is the session's label: the connection name, or what the session
/// was opened as (`mc: PVE`). `custom_label` is set while a label the user
/// gave the tab (Rename Tab…) is in force, and then wins over the format.
/// `context` is `None` for a session without a saved connection — a Local
/// Shell, a Quick Connect — which keeps its label.
///
/// A connection in no folder, or with no host, falls back to the label alone.
#[must_use]
pub fn session_tab_name(
    name: &str,
    custom_label: bool,
    context: Option<&TabTitleContext>,
) -> String {
    let Some(context) = context.filter(|_| !custom_label) else {
        return with_environment(name.to_owned(), context);
    };
    let title = match context.format {
        TabTitleFormat::ConnectionName => name.to_owned(),
        TabTitleFormat::ParentFolder => match context.folders.last() {
            Some(parent) => format!("{parent}{TITLE_SEPARATOR}{name}"),
            None => name.to_owned(),
        },
        TabTitleFormat::FolderPath => with_folders(name, &context.folders),
        TabTitleFormat::Host => match context.host.as_deref().map(str::trim) {
            Some(host) if !host.is_empty() => format!("{name}{TITLE_SEPARATOR}{host}"),
            _ => name.to_owned(),
        },
    };
    with_environment(title, Some(context))
}

/// The name a session's tab tooltip shows: the label behind the connection's
/// full folder path, whatever the format, so a title shortened by the format
/// or the tab bar can always be read in full on hover.
#[must_use]
pub fn session_tooltip_name(name: &str, context: Option<&TabTitleContext>) -> String {
    with_environment(
        context.map_or_else(
            || name.to_owned(),
            |context| with_folders(name, &context.folders),
        ),
        context,
    )
}

/// `name` behind every folder of `folders`, or `name` alone without folders.
fn with_folders(name: &str, folders: &[String]) -> String {
    if folders.is_empty() {
        return name.to_owned();
    }
    let mut out = folders.join(TITLE_SEPARATOR);
    out.push_str(TITLE_SEPARATOR);
    out.push_str(name);
    out
}

#[cfg(test)]
mod tests {
    use super::{TabTitleContext, session_tab_name, session_tooltip_name};
    use crate::config::TabTitleFormat;
    use crate::models::ConnectionGroup;

    fn context(format: TabTitleFormat, folders: &[&str], host: Option<&str>) -> TabTitleContext {
        TabTitleContext {
            format,
            folders: folders.iter().map(|f| (*f).to_owned()).collect(),
            host: host.map(str::to_owned),
            environment: None,
            production: false,
        }
    }

    /// Every format on a connection two folders deep with a host.
    #[test]
    fn each_format_composes_its_title() {
        let folders = ["Customer1", "Linux"];
        let cases = [
            (TabTitleFormat::ConnectionName, "PVE"),
            (TabTitleFormat::ParentFolder, "Linux / PVE"),
            (TabTitleFormat::FolderPath, "Customer1 / Linux / PVE"),
            (TabTitleFormat::Host, "PVE / 10.0.0.5"),
        ];
        for (format, expected) in cases {
            let ctx = context(format, &folders, Some("10.0.0.5"));
            assert_eq!(
                session_tab_name("PVE", false, Some(&ctx)),
                expected,
                "{format:?}"
            );
        }
    }

    /// A connection in no folder shows its name under every folder format.
    #[test]
    fn a_connection_without_a_folder_keeps_its_name() {
        for format in TabTitleFormat::ALL {
            let ctx = context(format, &[], None);
            assert_eq!(
                session_tab_name("DC01", false, Some(&ctx)),
                "DC01",
                "{format:?}"
            );
        }
    }

    /// One folder: the parent and the full path read the same.
    #[test]
    fn a_top_level_folder_is_both_parent_and_path() {
        let parent = context(TabTitleFormat::ParentFolder, &["Customer2"], None);
        let path = context(TabTitleFormat::FolderPath, &["Customer2"], None);
        assert_eq!(
            session_tab_name("PBS", false, Some(&parent)),
            "Customer2 / PBS"
        );
        assert_eq!(
            session_tab_name("PBS", false, Some(&path)),
            "Customer2 / PBS"
        );
    }

    /// No host, or a blank one (Serial, Kubernetes, a `${var}` that resolved
    /// to nothing), falls back to the name.
    #[test]
    fn a_missing_host_falls_back_to_the_name() {
        for host in [None, Some(""), Some("   ")] {
            let ctx = context(TabTitleFormat::Host, &["Customer1"], host);
            assert_eq!(
                session_tab_name("PVE", false, Some(&ctx)),
                "PVE",
                "{host:?}"
            );
        }
        let ctx = context(TabTitleFormat::Host, &[], Some(" pve.example.com "));
        assert_eq!(
            session_tab_name("PVE", false, Some(&ctx)),
            "PVE / pve.example.com"
        );
    }

    /// A label from Rename Tab… wins over every format; a session without a
    /// saved connection keeps its label.
    #[test]
    fn a_custom_label_and_a_session_without_a_connection_keep_their_label() {
        for format in TabTitleFormat::ALL {
            let ctx = context(format, &["Customer1", "Linux"], Some("10.0.0.5"));
            assert_eq!(session_tab_name("my box", true, Some(&ctx)), "my box");
        }
        assert_eq!(session_tab_name("Local Shell", false, None), "Local Shell");
    }

    /// The label the session was opened as is what the format qualifies, so a
    /// prefixed session such as Midnight Commander keeps its prefix.
    #[test]
    fn the_session_label_is_what_gets_qualified() {
        let ctx = context(TabTitleFormat::ParentFolder, &["Customer1"], None);
        assert_eq!(
            session_tab_name("mc: PVE", false, Some(&ctx)),
            "Customer1 / mc: PVE"
        );
    }

    /// The tooltip carries the full path whatever the format, a custom label
    /// included, and a session without a connection shows its label.
    #[test]
    fn the_tooltip_always_carries_the_full_path() {
        for format in TabTitleFormat::ALL {
            let ctx = context(format, &["Customer1", "Linux"], Some("10.0.0.5"));
            assert_eq!(
                session_tooltip_name("PVE", Some(&ctx)),
                "Customer1 / Linux / PVE"
            );
            assert_eq!(
                session_tooltip_name("my box", Some(&ctx)),
                "Customer1 / Linux / my box"
            );
        }
        let ungrouped = context(TabTitleFormat::FolderPath, &[], None);
        assert_eq!(session_tooltip_name("DC01", Some(&ungrouped)), "DC01");
        assert_eq!(session_tooltip_name("Local Shell", None), "Local Shell");
    }

    /// The folder path comes from the hierarchy: nested folders outermost
    /// first, no folder for an ungrouped connection.
    #[test]
    fn the_context_walks_nested_folders() {
        let customer = ConnectionGroup::new("Customer1".to_string());
        let linux = ConnectionGroup::with_parent("Linux".to_string(), customer.id);
        let groups = vec![customer, linux.clone()];
        let ctx = TabTitleContext::for_connection(
            TabTitleFormat::FolderPath,
            Some(linux.id),
            &groups,
            Some("10.0.0.5"),
        );
        assert_eq!(ctx.folders, vec!["Customer1", "Linux"]);
        assert_eq!(ctx.host.as_deref(), Some("10.0.0.5"));
        assert_eq!(
            session_tab_name("PVE", false, Some(&ctx)),
            "Customer1 / Linux / PVE"
        );
        let ungrouped =
            TabTitleContext::for_connection(TabTitleFormat::FolderPath, None, &groups, None);
        assert!(ungrouped.folders.is_empty());
    }

    /// A parent that no longer exists ends the path at the folder that
    /// does, and a folder whose id is gone gives no path at all.
    #[test]
    fn a_missing_parent_ends_the_path() {
        let orphan = ConnectionGroup::with_parent("Linux".to_string(), uuid::Uuid::new_v4());
        let groups = vec![orphan.clone()];
        let ctx = TabTitleContext::for_connection(
            TabTitleFormat::FolderPath,
            Some(orphan.id),
            &groups,
            None,
        );
        assert_eq!(session_tab_name("PVE", false, Some(&ctx)), "Linux / PVE");
        let gone = TabTitleContext::for_connection(
            TabTitleFormat::ParentFolder,
            Some(uuid::Uuid::new_v4()),
            &groups,
            None,
        );
        assert_eq!(session_tab_name("PVE", false, Some(&gone)), "PVE");
    }

    /// A cycle of parents, which a sync merge can leave behind, ends the walk
    /// instead of looping, and each folder appears once.
    #[test]
    fn a_cyclic_parent_ends_the_path() {
        let mut a = ConnectionGroup::new("A".to_string());
        let b = ConnectionGroup::with_parent("B".to_string(), a.id);
        a.parent_id = Some(b.id);
        let groups = vec![a, b.clone()];
        let ctx =
            TabTitleContext::for_connection(TabTitleFormat::FolderPath, Some(b.id), &groups, None);
        assert_eq!(session_tab_name("PVE", false, Some(&ctx)), "A / B / PVE");
        let parent = TabTitleContext::for_connection(
            TabTitleFormat::ParentFolder,
            Some(b.id),
            &groups,
            None,
        );
        assert_eq!(session_tab_name("PVE", false, Some(&parent)), "B / PVE");
    }

    /// The combo index round-trips, and an index out of range is the default.
    #[test]
    fn the_format_index_round_trips() {
        for format in TabTitleFormat::ALL {
            assert_eq!(TabTitleFormat::from_index(format.to_index()), format);
        }
        assert_eq!(
            TabTitleFormat::from_index(99),
            TabTitleFormat::ConnectionName
        );
    }

    /// A settings file written before the key existed loads as today's
    /// behaviour, and the stored spelling is stable.
    #[test]
    fn an_old_config_loads_with_the_name_only_format() {
        let ui: crate::config::UiSettings = toml::from_str("").unwrap();
        assert_eq!(ui.tab_title_format, TabTitleFormat::ConnectionName);
        let ui: crate::config::UiSettings =
            toml::from_str("tab_title_format = \"folder_path\"").unwrap();
        assert_eq!(ui.tab_title_format, TabTitleFormat::FolderPath);
    }

    /// The environment word leads every title, a Rename Tab label included,
    /// and a session without a context has none.
    #[test]
    fn the_environment_word_leads_the_title() {
        let mut ctx = context(TabTitleFormat::FolderPath, &["Customer1"], None);
        ctx.environment = Some("PROD".to_owned());
        assert_eq!(
            session_tab_name("PVE", false, Some(&ctx)),
            "PROD \u{b7} Customer1 / PVE"
        );
        assert_eq!(
            session_tab_name("my box", true, Some(&ctx)),
            "PROD \u{b7} my box"
        );
        assert_eq!(
            session_tooltip_name("PVE", Some(&ctx)),
            "PROD \u{b7} Customer1 / PVE"
        );
        assert_eq!(session_tab_name("Local Shell", false, None), "Local Shell");
    }
}
