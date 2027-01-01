//! Custom keybinding configuration
//!
//! Provides [`KeybindingSettings`] for user-customizable keyboard shortcuts
//! and [`KeybindingDef`] for the default keybinding registry.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

/// Custom keybinding overrides stored in user settings.
///
/// Each entry maps a GTK action name (e.g. `"win.copy"`) to a GTK accelerator
/// string (e.g. `"<Control><Shift>c"`). Actions not present in `overrides`
/// use their built-in defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingSettings {
    /// Action name → accelerator string mapping.
    ///
    /// Only overridden bindings are stored; defaults are implicit.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub overrides: HashMap<String, String>,

    /// Actions that remain active even in passthrough mode.
    ///
    /// When passthrough is enabled, all keybindings are disabled except those
    /// listed here. Defaults to the passthrough toggle alone.
    #[serde(default = "default_passthrough_exceptions")]
    #[serde(skip_serializing_if = "is_default_passthrough_exceptions")]
    pub passthrough_exceptions: Vec<String>,

    /// Whether the notice that Quit and Fullscreen go to the session in passthrough
    /// mode was shown. It is shown once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub passthrough_notice_shown: bool,
}

impl Default for KeybindingSettings {
    fn default() -> Self {
        Self {
            overrides: HashMap::new(),
            passthrough_exceptions: default_passthrough_exceptions(),
            passthrough_notice_shown: false,
        }
    }
}

/// The actions that stayed active in passthrough mode by default up to 0.30, next
/// to the toggle.
const QUIT_AND_FULLSCREEN: [&str; 2] = ["app.quit", "win.toggle-fullscreen"];

/// Default actions that remain active in passthrough mode.
///
/// Only the toggle itself: Ctrl+Q and F11 belong to the session too, and
/// both stay reachable from the window's own controls. See
/// [`KeybindingSettings::set_keeps_quit_and_fullscreen`] to keep them.
#[must_use]
pub fn default_passthrough_exceptions() -> Vec<String> {
    vec!["win.toggle-passthrough".into()]
}

/// Returns `true` if the list matches the default passthrough exceptions (for serde skip).
fn is_default_passthrough_exceptions(exceptions: &[String]) -> bool {
    *exceptions == default_passthrough_exceptions()
}

/// A single keybinding definition with its default accelerator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindingDef {
    /// GTK action name (e.g. `"win.new-connection"`)
    pub action: String,
    /// Default accelerator(s), pipe-separated for multiple (e.g. `"<Control>f|<Control>k"`)
    pub default_accels: String,
    /// Human-readable label for the settings UI
    pub label: String,
    /// Category for grouping in the settings UI
    pub category: KeybindingCategory,
}

/// Categories for organizing keybindings in the settings UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeybindingCategory {
    /// Application-level actions (quit, shortcuts help)
    Application,
    /// Connection management (new, import, export)
    Connections,
    /// Navigation (search, focus sidebar/terminal)
    Navigation,
    /// Terminal operations (copy, paste, close tab)
    Terminal,
    /// Split view operations
    SplitView,
    /// View controls (fullscreen)
    View,
}

impl KeybindingCategory {
    /// Returns the display label for this category.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Application => "Application",
            Self::Connections => "Connections",
            Self::Navigation => "Navigation",
            Self::Terminal => "Terminal",
            Self::SplitView => "Split View",
            Self::View => "View",
        }
    }

    /// Returns all categories in display order.
    #[must_use]
    pub fn all() -> &'static [Self] {
        &[
            Self::Application,
            Self::Connections,
            Self::Navigation,
            Self::Terminal,
            Self::SplitView,
            Self::View,
        ]
    }
}

impl KeybindingDef {
    /// Creates a new keybinding definition.
    #[must_use]
    pub fn new(
        action: impl Into<String>,
        default_accels: impl Into<String>,
        label: impl Into<String>,
        category: KeybindingCategory,
    ) -> Self {
        Self {
            action: action.into(),
            default_accels: default_accels.into(),
            label: label.into(),
            category,
        }
    }

    /// Splits the default accelerators into a list; empty for an action that
    /// ships unbound.
    #[must_use]
    pub fn default_accel_list(&self) -> Vec<&str> {
        self.default_accels
            .split('|')
            .filter(|accel| !accel.is_empty())
            .collect()
    }
}

impl KeybindingSettings {
    /// Returns the accelerator(s) for an action, falling back to the default.
    ///
    /// If the user has overridden the binding, returns the override.
    /// Otherwise returns the default from the provided definition.
    #[must_use]
    pub fn get_accel<'a>(&'a self, def: &'a KeybindingDef) -> &'a str {
        self.overrides
            .get(&def.action)
            .map(String::as_str)
            .unwrap_or(&def.default_accels)
    }

    /// Returns `true` if the user has overridden any keybindings.
    #[must_use]
    pub fn has_overrides(&self) -> bool {
        !self.overrides.is_empty()
    }

    /// Returns the accelerators to register with GTK for an action.
    ///
    /// A user override is returned as it is. A default accelerator is left out
    /// when the user has bound the same combination to another action: an
    /// explicit choice wins over a default, so a new default (F1 for Help, which
    /// used to open the shortcuts window) cannot take a key the user already
    /// gave to something else.
    #[must_use]
    pub fn registered_accels<'a>(&'a self, def: &'a KeybindingDef) -> Vec<&'a str> {
        if let Some(accel) = self.overrides.get(&def.action) {
            return accel.split('|').collect();
        }
        def.default_accel_list()
            .into_iter()
            .filter(|default| {
                !self.overrides.iter().any(|(action, accel)| {
                    *action != def.action
                        && accel
                            .split('|')
                            .any(|taken| accelerators_equivalent(taken, default))
                })
            })
            .collect()
    }

    /// Resets a single action to its default binding.
    pub fn reset(&mut self, action: &str) {
        self.overrides.remove(action);
    }

    /// Whether Quit and Fullscreen keep their shortcuts in passthrough mode.
    #[must_use]
    pub fn keeps_quit_and_fullscreen(&self) -> bool {
        QUIT_AND_FULLSCREEN
            .iter()
            .all(|action| self.passthrough_exceptions.iter().any(|e| e == action))
    }

    /// Adds Quit and Fullscreen to [`Self::passthrough_exceptions`], or takes them
    /// out. A list that already matches `keep` is left as it is, one that names only
    /// one of the two included.
    pub fn set_keeps_quit_and_fullscreen(&mut self, keep: bool) {
        if self.keeps_quit_and_fullscreen() == keep {
            return;
        }
        self.passthrough_exceptions
            .retain(|e| !QUIT_AND_FULLSCREEN.contains(&e.as_str()));
        if keep {
            self.passthrough_exceptions
                .extend(QUIT_AND_FULLSCREEN.map(String::from));
        }
    }

    /// Whether to show the notice now that passthrough mode is on. The caller sets
    /// [`Self::passthrough_notice_shown`] once it did.
    #[must_use]
    pub fn needs_passthrough_notice(&self) -> bool {
        !self.passthrough_notice_shown && !self.keeps_quit_and_fullscreen()
    }

    /// Resets all overrides, and the passthrough exceptions with them.
    pub fn reset_all(&mut self) {
        self.overrides.clear();
        self.passthrough_exceptions = default_passthrough_exceptions();
    }
}

/// Returns the complete list of default keybinding definitions.
///
/// This is the single source of truth for all keyboard shortcuts in the
/// application. The order matches the display order in the settings UI.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
)]
pub fn default_keybindings() -> Vec<KeybindingDef> {
    use KeybindingCategory::{Application, Connections, Navigation, SplitView, Terminal, View};
    vec![
        // Application
        KeybindingDef::new("app.quit", "<Control>q", "Quit", Application),
        KeybindingDef::new(
            "app.shortcuts",
            "<Control>question",
            "Keyboard Shortcuts",
            Application,
        ),
        // F1 is Help in the GNOME HIG; it used to open the shortcuts window.
        KeybindingDef::new("app.help", "F1", "Help", Application),
        // Unbound: most desktops keep the usual lock chords for the screen.
        KeybindingDef::new("app.lock", "", "Lock RustConn", Application),
        // Connections
        KeybindingDef::new(
            "win.new-connection",
            "<Control>n",
            "New Connection",
            Connections,
        ),
        KeybindingDef::new(
            "win.new-connection-advanced",
            "<Control><Shift>n",
            "New Connection (Advanced)",
            Connections,
        ),
        KeybindingDef::new(
            "win.new-group",
            "<Control><Shift>g",
            "New Group",
            Connections,
        ),
        KeybindingDef::new("win.import", "<Control>i", "Import", Connections),
        KeybindingDef::new("win.export", "<Control><Shift>e", "Export", Connections),
        KeybindingDef::new(
            "win.quick-connect",
            "<Control><Shift>q",
            "Quick Connect",
            Connections,
        ),
        KeybindingDef::new(
            "win.local-shell",
            "<Control><Shift>t",
            "Local Shell",
            Connections,
        ),
        // Unbound by default: Ctrl+Alt+L locks the screen on Cinnamon, MATE,
        // Xfce and (as an alternative) KDE, so the compositor would swallow it.
        // Users bind it in Settings ▸ Keybindings; the label has no ellipsis
        // because it names the action, not a menu item.
        KeybindingDef::new("win.run-local-script", "", "Run Local Script", Connections),
        KeybindingDef::new(
            "win.manage-scripts",
            "<Control><Alt>s",
            "Scripts",
            Connections,
        ),
        KeybindingDef::new(
            "win.send-command",
            "<Control><Alt>e",
            "Send Command",
            Connections,
        ),
        KeybindingDef::new(
            "win.move-to-group",
            "<Control>m",
            "Move to Group",
            Connections,
        ),
        // Navigation
        KeybindingDef::new("win.search", "<Control>f", "Search", Navigation),
        KeybindingDef::new(
            "win.focus-sidebar",
            "<Control>1|<Alt>1",
            "Focus Sidebar",
            Navigation,
        ),
        KeybindingDef::new(
            "win.focus-terminal",
            "<Control>2|<Alt>2",
            "Focus Terminal",
            Navigation,
        ),
        KeybindingDef::new(
            "win.command-palette",
            "<Control>p",
            "Command Palette",
            Navigation,
        ),
        KeybindingDef::new(
            "win.command-palette-commands",
            "<Control><Shift>p",
            "Command Palette (Commands)",
            Navigation,
        ),
        KeybindingDef::new("win.settings", "<Control>comma", "Settings", Navigation),
        // Terminal
        // Not Ctrl+Insert / Shift+Insert: as window accelerators they would be
        // taken from embedded RDP, VNC and Web sessions too, where the remote
        // side needs them. The terminal handles them itself (`terminal::config`).
        KeybindingDef::new("win.copy", "<Control><Shift>c", "Copy", Terminal),
        KeybindingDef::new(
            "win.copy-connection-address",
            "<Control><Alt>c",
            "Copy Address",
            Terminal,
        ),
        KeybindingDef::new("win.paste", "<Control><Shift>v", "Paste", Terminal),
        // Opens the snippet picker for the focused terminal, the same entry the
        // terminal's right-click menu offers (issue #537).
        KeybindingDef::new(
            "win.execute-snippet",
            "<Control><Shift>z",
            "Execute Snippet",
            Terminal,
        ),
        KeybindingDef::new(
            "win.terminal-search",
            "<Control><Shift>f",
            "Find in Terminal",
            Terminal,
        ),
        KeybindingDef::new(
            "win.close-tab",
            "<Control>w|<Control><Shift>w",
            "Close Tab",
            Terminal,
        ),
        KeybindingDef::new(
            "win.next-tab",
            "<Control>Tab|<Control>Page_Down",
            "Next Tab",
            Terminal,
        ),
        KeybindingDef::new(
            "win.prev-tab",
            "<Control><Shift>Tab|<Control>Page_Up",
            "Previous Tab",
            Terminal,
        ),
        KeybindingDef::new(
            "win.tab-overview",
            "<Control><Shift>o",
            "Tab Overview",
            Terminal,
        ),
        KeybindingDef::new(
            "win.switch-tab-palette",
            "<Control>percent",
            "Switch Tab",
            Terminal,
        ),
        KeybindingDef::new(
            "win.toggle-detach",
            "<Control><Shift>m",
            "Move Session to New Window",
            Terminal,
        ),
        // OSC 133 shell-integration prompt navigation. Two-modifier chords on
        // purpose: `suspend_terminal_accels` (issue #216) strips single-modifier
        // accelerators while the terminal has focus, and these fire with the
        // terminal focused. `[`/`]` is the "back/forward through items" idiom and
        // stays clear of the Tab-navigation block.
        KeybindingDef::new(
            "win.prompt-prev",
            "<Control><Shift>bracketleft",
            "Previous Prompt",
            Terminal,
        ),
        KeybindingDef::new(
            "win.prompt-next",
            "<Control><Shift>bracketright",
            "Next Prompt",
            Terminal,
        ),
        // Split View
        KeybindingDef::new(
            "win.split-horizontal",
            "<Control><Shift>h",
            "Split Down",
            SplitView,
        ),
        KeybindingDef::new(
            "win.split-vertical",
            "<Control><Shift>s",
            "Split Right",
            SplitView,
        ),
        KeybindingDef::new(
            "win.close-pane",
            "<Control><Shift>x",
            "Close Pane",
            SplitView,
        ),
        // Counterpart of Close Pane that keeps the session alive (issue #252):
        // the pane's session goes back to its own tab instead of being closed.
        KeybindingDef::new(
            "win.pop-pane-to-tab",
            "<Control><Shift>r",
            "Move to Own Tab",
            SplitView,
        ),
        // Removes the whole layout, returning every session to its own tab.
        KeybindingDef::new(
            "win.unsplit",
            "<Control><Shift>j",
            "Remove Split",
            SplitView,
        ),
        // Opens the "Split with Other Tabs" picker for the active tab, so the
        // feature is reachable without the tab's context menu (issue #423).
        KeybindingDef::new(
            "win.split-with-tabs",
            "<Control><Shift>k",
            "Split with Other Tabs",
            SplitView,
        ),
        KeybindingDef::new(
            "win.focus-next-pane",
            "<Control>grave",
            "Focus Next Pane",
            SplitView,
        ),
        // Reconnects the focused pane's session, or the active tab's session
        // when the tab is not split (issue #328). A configurable, MobaXterm-style
        // reconnect key that works for any pane, not only a split owner.
        KeybindingDef::new(
            "win.reconnect-pane",
            "<Control><Shift>y",
            "Reconnect Session",
            SplitView,
        ),
        // View
        KeybindingDef::new("win.toggle-fullscreen", "F11", "Toggle Fullscreen", View),
        KeybindingDef::new("win.toggle-sidebar", "F9", "Toggle Sidebar", View),
        KeybindingDef::new(
            "win.toggle-compact",
            "<Control><Shift>d",
            "Toggle Compact Interface",
            View,
        ),
        KeybindingDef::new(
            "win.toggle-passthrough",
            "<Control><Shift>BackSpace",
            "Toggle Keyboard Passthrough",
            View,
        ),
        KeybindingDef::new(
            "win.toggle-broadcast",
            "<Control><Shift>b",
            "Toggle Split Broadcast",
            View,
        ),
        // Cross-tab broadcast group (issue #329), distinct from the split
        // broadcast above: mirrors keystrokes to tabs that each have their own
        // tab rather than to panes of one split.
        KeybindingDef::new(
            "win.toggle-group-broadcast",
            "<Control><Shift>a",
            "Toggle Tab Broadcast",
            View,
        ),
        // Application (additional)
        KeybindingDef::new(
            "win.show-history",
            "<Control>h",
            "Connection History",
            Application,
        ),
        KeybindingDef::new(
            "win.show-statistics",
            "<Control><Shift>i",
            "Statistics",
            Application,
        ),
        KeybindingDef::new(
            "win.password-generator",
            "<Control>g",
            "Password Generator",
            Application,
        ),
        KeybindingDef::new(
            "win.wake-on-lan",
            "<Control><Shift>l",
            "Wake-on-LAN",
            Application,
        ),
        KeybindingDef::new(
            "win.ssh-tunnels",
            "<Control>t",
            "SSH Tunnel Manager",
            Application,
        ),
    ]
}

/// Returns `true` if two GTK accelerator strings denote the same shortcut.
///
/// Comparison ignores the order of modifier tokens, so `<Control><Shift>w`
/// and `<Shift><Control>w` are treated as equal. The `<Primary>` and `<Ctrl>`
/// aliases are normalised to `<Control>`. Key names are compared
/// case-insensitively.
///
/// This is a pure, GTK-independent equivalent of comparing the output of
/// `gtk4::accelerator_parse`, kept in `rustconn-core` so it can be unit-tested
/// without a display.
#[must_use]
pub fn accelerators_equivalent(a: &str, b: &str) -> bool {
    match (parse_accelerator(a), parse_accelerator(b)) {
        (Some(parsed_a), Some(parsed_b)) => parsed_a == parsed_b,
        // Fall back to exact comparison when either side cannot be parsed.
        _ => a == b,
    }
}

/// Why an accelerator cannot be used as a per-connection command-macro keybind.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MacroKeybindError {
    /// Not a parsable `<Modifier>key` accelerator string.
    #[error("not a valid accelerator")]
    Invalid,
    /// A key other than F1–F24 without Ctrl, Alt or Super. Such a chord is
    /// ordinary typing (a letter, Shift+letter, Enter, …) and would be stolen
    /// from the terminal.
    #[error("a macro shortcut needs Ctrl, Alt or Super; only F1 to F24 may be used alone")]
    MissingModifier,
    /// Already bound to one of the application's own actions; the macro would
    /// either shadow it or never fire.
    #[error("already used by the application action {action}")]
    AppShortcut {
        /// GTK action name, e.g. `win.copy`.
        action: String,
        /// Untranslated label of that action, for the GUI to translate.
        label: String,
    },
}

/// Checks whether `accel` may be bound to a command macro.
///
/// A macro keybind needs a Ctrl, Alt or Super modifier — only the function keys
/// F1–F24 may be bound bare (or with Shift alone) — and must not collide with
/// any of the application's own shortcuts as currently configured: each
/// default from [`default_keybindings`] with the user's `keybindings`
/// overrides applied. GTK-level key-name validity is not checked here (that
/// needs a display); the GUI adds it on top.
///
/// # Errors
/// Returns [`MacroKeybindError::Invalid`] for a malformed string,
/// [`MacroKeybindError::MissingModifier`] for a chord without a required
/// modifier and [`MacroKeybindError::AppShortcut`] for a collision.
pub fn validate_macro_keybind(
    accel: &str,
    keybindings: &KeybindingSettings,
) -> Result<(), MacroKeybindError> {
    let (modifiers, key) = parse_accelerator(accel).ok_or(MacroKeybindError::Invalid)?;

    let is_function_key = key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    // `parse_accelerator` already folds <Primary>/<Ctrl> into "control"; GTK
    // also spells Alt as <Mod1>.
    let has_required_modifier = modifiers
        .iter()
        .any(|m| matches!(m.as_str(), "control" | "alt" | "mod1" | "super"));
    if !is_function_key && !has_required_modifier {
        return Err(MacroKeybindError::MissingModifier);
    }

    for def in default_keybindings() {
        let taken = keybindings
            .get_accel(&def)
            .split('|')
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .any(|a| accelerators_equivalent(a, accel));
        if taken {
            return Err(MacroKeybindError::AppShortcut {
                action: def.action,
                label: def.label,
            });
        }
    }
    Ok(())
}

/// Parses an accelerator into its set of modifiers and its key name.
///
/// Returns `None` when the string is empty, has an unterminated `<...>` token,
/// or has no trailing key after the modifiers.
fn parse_accelerator(accel: &str) -> Option<(BTreeSet<String>, String)> {
    let trimmed = accel.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut modifiers = BTreeSet::new();
    let mut rest = trimmed;
    while let Some(after_open) = rest.strip_prefix('<') {
        let close = after_open.find('>')?;
        let token = after_open[..close].trim().to_ascii_lowercase();
        if token.is_empty() {
            return None;
        }
        // Normalise the only unambiguous GTK aliases; leave others as-is so we
        // never merge genuinely distinct modifiers (e.g. Super vs Meta).
        let canonical = match token.as_str() {
            "primary" | "ctrl" => "control",
            other => other,
        };
        modifiers.insert(canonical.to_owned());
        rest = &after_open[close + 1..];
    }

    let key = rest.trim();
    if key.is_empty() {
        return None;
    }
    Some((modifiers, key.to_ascii_lowercase()))
}

/// Validates a GTK accelerator string.
///
/// Returns `true` if the string looks like a valid GTK accelerator
/// (contains at least one key name with at least one modifier, or is
/// a function/special key). Bare character keys without modifiers are
/// rejected to avoid conflicts with text input.
#[must_use]
pub fn is_valid_accelerator(accel: &str) -> bool {
    if accel.is_empty() {
        return false;
    }
    let trimmed = accel.trim();
    if trimmed.is_empty() || trimmed.ends_with('>') {
        return false;
    }
    // Allow function keys (F1–F12), Escape, Delete, etc. without modifiers
    let has_modifier = trimmed.contains('<');
    if has_modifier {
        return true;
    }
    // Without modifiers, only allow special keys (multi-char names)
    // Single characters like "a", "x" conflict with text input
    let key_name = trimmed;
    key_name.len() > 1
        && key_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keyboard passthrough sends every shortcut to the session but its own
    /// toggle, also for a settings file that never named the exceptions.
    #[test]
    fn passthrough_keeps_only_its_toggle() {
        let settings: KeybindingSettings = toml::from_str("").unwrap();
        assert_eq!(settings.passthrough_exceptions, ["win.toggle-passthrough"]);
        assert!(
            default_keybindings()
                .iter()
                .any(|def| def.action == "win.toggle-passthrough")
        );
    }

    /// The list a user wrote out while it was the default is theirs: it survives a
    /// load and a save, and still keeps Quit and Fullscreen.
    #[test]
    fn an_explicit_list_with_quit_and_fullscreen_survives_a_round_trip() {
        let written = "passthrough_exceptions = [\"win.toggle-passthrough\", \"app.quit\", \"win.toggle-fullscreen\"]\n";
        let settings: KeybindingSettings = toml::from_str(written).unwrap();
        assert!(settings.keeps_quit_and_fullscreen());

        let saved = toml::to_string(&settings).unwrap();
        assert!(saved.contains("app.quit"), "{saved}");
        let loaded: KeybindingSettings = toml::from_str(&saved).unwrap();
        assert_eq!(loaded, settings);
    }

    /// A settings file from before 0.30.1 that names other keys but not the
    /// exceptions gets the one-entry default, not the old three.
    #[test]
    fn settings_without_the_passthrough_key_get_the_one_entry_default() {
        let old = "[overrides]\n\"win.new-tab\" = \"<Control>t\"\n";
        let settings: KeybindingSettings = toml::from_str(old).unwrap();
        assert_eq!(settings.overrides.len(), 1);
        assert_eq!(settings.passthrough_exceptions.len(), 1);
        assert_eq!(settings.passthrough_exceptions, ["win.toggle-passthrough"]);
        assert!(!settings.keeps_quit_and_fullscreen());
    }

    #[test]
    fn the_passthrough_notice_is_due_once_and_only_when_something_changed() {
        let mut settings = KeybindingSettings::default();
        assert!(settings.needs_passthrough_notice());
        settings.set_keeps_quit_and_fullscreen(true);
        assert!(!settings.needs_passthrough_notice());

        settings.set_keeps_quit_and_fullscreen(false);
        settings.passthrough_notice_shown = true;
        let saved = toml::to_string(&settings).unwrap();
        let loaded: KeybindingSettings = toml::from_str(&saved).unwrap();
        assert!(!loaded.needs_passthrough_notice(), "{saved}");
    }

    #[test]
    fn quit_and_fullscreen_are_added_and_taken_out_together() {
        let mut settings = KeybindingSettings::default();
        assert!(!settings.keeps_quit_and_fullscreen());
        settings.set_keeps_quit_and_fullscreen(true);
        assert_eq!(
            settings.passthrough_exceptions,
            [
                "win.toggle-passthrough",
                "app.quit",
                "win.toggle-fullscreen"
            ]
        );
        settings.set_keeps_quit_and_fullscreen(false);
        assert_eq!(settings, KeybindingSettings::default());

        // A list of the user's own is not touched by a value it already has.
        settings.passthrough_exceptions = vec!["app.quit".into(), "app.lock".into()];
        let own = settings.clone();
        settings.set_keeps_quit_and_fullscreen(false);
        assert_eq!(settings, own);
    }

    #[test]
    fn default_keybindings_are_non_empty() {
        let defs = default_keybindings();
        assert!(!defs.is_empty());
    }

    #[test]
    fn all_defaults_have_valid_accelerators() {
        for def in default_keybindings() {
            for accel in def.default_accel_list() {
                assert!(
                    is_valid_accelerator(accel),
                    "Invalid accelerator '{}' for action '{}'",
                    accel,
                    def.action
                );
            }
        }
    }

    #[test]
    fn all_actions_are_unique() {
        let defs = default_keybindings();
        let mut seen = std::collections::HashSet::new();
        for def in &defs {
            assert!(seen.insert(&def.action), "Duplicate action: {}", def.action);
        }
    }

    #[test]
    fn settings_get_accel_returns_override() {
        let mut settings = KeybindingSettings::default();
        let def = KeybindingDef::new(
            "win.copy",
            "<Control><Shift>c",
            "Copy",
            KeybindingCategory::Terminal,
        );
        assert_eq!(settings.get_accel(&def), "<Control><Shift>c");

        settings
            .overrides
            .insert("win.copy".into(), "<Control>c".into());
        assert_eq!(settings.get_accel(&def), "<Control>c");
    }

    #[test]
    fn f1_opens_help_and_ctrl_question_the_shortcuts() {
        let defs = default_keybindings();
        let accels_of = |action: &str| {
            defs.iter()
                .find(|d| d.action == action)
                .map(|d| d.default_accels.clone())
        };
        assert_eq!(accels_of("app.help").as_deref(), Some("F1"));
        assert_eq!(
            accels_of("app.shortcuts").as_deref(),
            Some("<Control>question")
        );
        for def in defs.iter().filter(|d| d.action != "app.help") {
            assert!(
                !def.default_accel_list()
                    .iter()
                    .any(|a| accelerators_equivalent(a, "F1")),
                "'{}' also claims F1",
                def.action
            );
        }
    }

    #[test]
    fn registered_accels_keep_an_override_as_it_is() {
        let mut settings = KeybindingSettings::default();
        let def = KeybindingDef::new(
            "app.shortcuts",
            "<Control>question",
            "Keyboard Shortcuts",
            KeybindingCategory::Application,
        );
        assert_eq!(settings.registered_accels(&def), vec!["<Control>question"]);

        settings
            .overrides
            .insert("app.shortcuts".into(), "F1".into());
        assert_eq!(settings.registered_accels(&def), vec!["F1"]);
    }

    #[test]
    fn registered_accels_leave_a_default_the_user_bound_elsewhere() {
        // A user who had bound F1 to the shortcuts window keeps it: the new
        // Help default must not take F1 back.
        let mut settings = KeybindingSettings::default();
        settings
            .overrides
            .insert("app.shortcuts".into(), "F1".into());
        let help = KeybindingDef::new("app.help", "F1", "Help", KeybindingCategory::Application);
        assert!(settings.registered_accels(&help).is_empty());

        // Only the colliding default goes; the others stay.
        settings
            .overrides
            .insert("win.copy".into(), "<Control>w".into());
        let close = KeybindingDef::new(
            "win.close-tab",
            "<Control>w|<Control><Shift>w",
            "Close Tab",
            KeybindingCategory::Terminal,
        );
        assert_eq!(
            settings.registered_accels(&close),
            vec!["<Control><Shift>w"]
        );
    }

    #[test]
    fn settings_reset_removes_override() {
        let mut settings = KeybindingSettings::default();
        settings
            .overrides
            .insert("win.copy".into(), "<Control>c".into());
        assert!(settings.has_overrides());
        settings.reset("win.copy");
        assert!(!settings.has_overrides());
    }

    #[test]
    fn settings_reset_all_clears_everything() {
        let mut settings = KeybindingSettings::default();
        settings
            .overrides
            .insert("win.copy".into(), "<Control>c".into());
        settings
            .overrides
            .insert("win.paste".into(), "<Control>v".into());
        settings.reset_all();
        assert!(!settings.has_overrides());
    }

    #[test]
    fn settings_reset_all_drops_quit_and_fullscreen_from_the_exceptions() {
        let mut settings = KeybindingSettings::default();
        settings.set_keeps_quit_and_fullscreen(true);
        assert!(settings.keeps_quit_and_fullscreen());
        settings.reset_all();
        assert!(!settings.keeps_quit_and_fullscreen());
        assert_eq!(
            settings.passthrough_exceptions,
            default_passthrough_exceptions()
        );
    }

    #[test]
    fn toggle_detach_is_registered_without_accel_conflict() {
        let defs = default_keybindings();
        let detach = defs
            .iter()
            .find(|d| d.action == "win.toggle-detach")
            .expect("win.toggle-detach must be registered");
        assert_eq!(detach.default_accels, "<Control><Shift>m");
        assert_eq!(detach.category, KeybindingCategory::Terminal);

        for other in defs.iter().filter(|d| d.action != detach.action) {
            for accel in other.default_accel_list() {
                assert!(
                    !accelerators_equivalent(accel, &detach.default_accels),
                    "'{}' conflicts with win.toggle-detach",
                    other.action
                );
            }
        }
    }

    #[test]
    fn execute_snippet_default_is_ctrl_shift_z() {
        let defs = default_keybindings();
        let def = defs
            .iter()
            .find(|d| d.action == "win.execute-snippet")
            .expect("win.execute-snippet must be registered");
        assert_eq!(def.default_accels, "<Control><Shift>z");
        // A binding saved before 0.28.2 stays as the user set it.
        let mut settings = KeybindingSettings::default();
        assert_eq!(settings.get_accel(def), "<Control><Shift>z");
        settings
            .overrides
            .insert("win.execute-snippet".into(), "<Control><Alt>e".into());
        assert_eq!(settings.get_accel(def), "<Control><Alt>e");
    }

    #[test]
    fn no_two_actions_share_a_default_accelerator() {
        let defs = default_keybindings();
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for def in &defs {
            for accel in def.default_accel_list() {
                if let Some((action, _)) = seen
                    .iter()
                    .find(|(_, other)| accelerators_equivalent(other, accel))
                {
                    panic!(
                        "'{accel}' is the default of both {action} and {}",
                        def.action
                    );
                }
                seen.push((def.action.as_str(), accel));
            }
        }
    }

    #[test]
    fn all_categories_have_at_least_one_binding() {
        let defs = default_keybindings();
        for cat in KeybindingCategory::all() {
            assert!(
                defs.iter().any(|d| d.category == *cat),
                "Category {:?} has no bindings",
                cat
            );
        }
    }

    #[test]
    fn valid_accelerator_checks() {
        // With modifiers — always valid
        assert!(is_valid_accelerator("<Control>q"));
        assert!(is_valid_accelerator("<Control><Shift>c"));
        assert!(is_valid_accelerator("<Alt>F4"));
        assert!(is_valid_accelerator("<Super>e"));

        // Special/function keys without modifiers — valid (multi-char)
        assert!(is_valid_accelerator("F11"));
        assert!(is_valid_accelerator("F1"));
        assert!(is_valid_accelerator("Escape"));
        assert!(is_valid_accelerator("Delete"));
        assert!(is_valid_accelerator("Home"));
        assert!(is_valid_accelerator("Return"));

        // Invalid: empty or incomplete
        assert!(!is_valid_accelerator(""));
        assert!(!is_valid_accelerator("<Control>"));

        // Invalid: bare single characters conflict with text input
        assert!(!is_valid_accelerator("a"));
        assert!(!is_valid_accelerator("x"));
        assert!(!is_valid_accelerator("1"));
    }

    #[test]
    fn accels_equivalent_ignores_modifier_order() {
        assert!(accelerators_equivalent(
            "<Control><Shift>w",
            "<Shift><Control>w"
        ));
        assert!(accelerators_equivalent(
            "<Control><Shift><Alt>p",
            "<Alt><Shift><Control>p"
        ));
    }

    #[test]
    fn accels_equivalent_identical_strings() {
        assert!(accelerators_equivalent("<Control>q", "<Control>q"));
        assert!(accelerators_equivalent("F11", "F11"));
    }

    #[test]
    fn accels_equivalent_normalises_primary_and_ctrl_aliases() {
        assert!(accelerators_equivalent("<Primary>c", "<Control>c"));
        assert!(accelerators_equivalent("<Ctrl>c", "<Control>c"));
        assert!(accelerators_equivalent(
            "<Primary><Shift>c",
            "<Shift><Control>c"
        ));
    }

    #[test]
    fn accels_equivalent_key_case_insensitive() {
        assert!(accelerators_equivalent("<Control>W", "<Control>w"));
    }

    #[test]
    fn accels_not_equivalent_different_key() {
        assert!(!accelerators_equivalent("<Control>w", "<Control>q"));
    }

    #[test]
    fn accels_not_equivalent_different_modifiers() {
        assert!(!accelerators_equivalent("<Control>w", "<Control><Shift>w"));
        assert!(!accelerators_equivalent("<Control>w", "<Alt>w"));
        // Super and Meta must not be merged.
        assert!(!accelerators_equivalent("<Super>e", "<Meta>e"));
    }

    #[test]
    fn accels_equivalent_unparseable_falls_back_to_exact() {
        // Unterminated token cannot be parsed; equal strings still match.
        assert!(accelerators_equivalent("<Control", "<Control"));
        assert!(!accelerators_equivalent("<Control", "<Shift"));
    }

    #[test]
    fn all_default_accels_are_self_equivalent() {
        // Every default accelerator must compare equal to itself under the
        // order-insensitive comparison (guards the conflict-detection path).
        for def in default_keybindings() {
            for accel in def.default_accel_list() {
                assert!(
                    accelerators_equivalent(accel, accel),
                    "accel '{}' not self-equivalent",
                    accel
                );
            }
        }
    }
}
