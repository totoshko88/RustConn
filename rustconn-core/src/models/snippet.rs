//! Snippet model for reusable command templates.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Target execution platform for a snippet.
///
/// Determines where and how the snippet command will be executed:
/// - `Terminal` — sent directly to a VTE terminal (SSH/local shell)
/// - `Windows` — executed on a remote Windows machine via RDP clipboard+paste
/// - `Any` — available in both contexts
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SnippetTarget {
    /// Execute in VTE terminal (Linux/SSH/local shell)
    #[default]
    Terminal,
    /// Execute via RDP clipboard+paste (Windows PowerShell)
    Windows,
    /// Execute in both contexts (universal commands)
    Any,
}

/// Delivery method for sending a snippet to the remote session.
///
/// Controls whether the snippet text is sent via clipboard paste (fast) or
/// character-by-character autotype (reliable for problematic environments).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ScriptDelivery {
    /// Use the connection-level default (`script_paste_via_clipboard` setting)
    #[default]
    Auto,
    /// Always send via clipboard + Ctrl+V (instant, even for large scripts)
    Clipboard,
    /// Always send character-by-character (reliable for Citrix, old CMD, OTP fields)
    Autotype,
}

impl ScriptDelivery {
    /// All variants for UI dropdowns.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Auto, Self::Clipboard, Self::Autotype]
    }

    /// Display name for UI (English, wrapped in i18n at call site).
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Clipboard => "Clipboard (fast)",
            Self::Autotype => "Autotype (reliable)",
        }
    }
}

/// How a list of snippets is ordered (issue #466).
///
/// One key per variant, each with the direction a person expects from it: names
/// run A to Z, dates run newest first. A toggle for the opposite direction would
/// double the choices for little gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SnippetSort {
    /// By name, A to Z, ignoring case
    #[default]
    Name,
    /// By creation date, newest first
    Created,
    /// By last modification, most recent first
    Modified,
}
impl SnippetSort {
    /// All variants for UI dropdowns, in dropdown order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Name, Self::Created, Self::Modified]
    }
    /// Display name for UI (English, wrapped in i18n at call site).
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Created => "Date created",
            Self::Modified => "Date modified",
        }
    }
    /// Index of this option in [`Self::all`].
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Name => 0,
            Self::Created => 1,
            Self::Modified => 2,
        }
    }
    /// The option at `index`, or the default for an index outside the list
    /// (a dropdown with no selection reports one).
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Created,
            2 => Self::Modified,
            _ => Self::Name,
        }
    }
    /// Orders `snippets` by this key.
    ///
    /// Always finishes on name and then id, so two snippets with the same date
    /// (an import creates many in one instant) keep a stable, readable order
    /// instead of the arbitrary one a hash map yields.
    pub fn sort(self, snippets: &mut [&Snippet]) {
        snippets.sort_by(|a, b| {
            let primary = match self {
                Self::Name => std::cmp::Ordering::Equal,
                Self::Created => b.created_at.cmp(&a.created_at),
                Self::Modified => b.updated_at.cmp(&a.updated_at),
            };
            primary
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
}
impl SnippetTarget {
    /// Returns `true` if this snippet is available for VTE terminal sessions.
    #[must_use]
    pub const fn is_terminal_compatible(self) -> bool {
        matches!(self, Self::Terminal | Self::Any)
    }

    /// Returns `true` if this snippet is available for RDP (Windows) sessions.
    #[must_use]
    pub const fn is_windows_compatible(self) -> bool {
        matches!(self, Self::Windows | Self::Any)
    }
}

/// A reusable command template
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    /// Unique identifier for the snippet
    pub id: Uuid,
    /// Human-readable name for the snippet
    pub name: String,
    /// Optional description of what the snippet does
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Command template (may contain ${variable} placeholders)
    pub command: String,
    /// Variables that can be substituted in the command
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<SnippetVariable>,
    /// Category for organization
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Tags for filtering
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Target execution platform (terminal, windows, or any)
    #[serde(default)]
    pub target: SnippetTarget,
    /// Delivery method for RDP sessions (auto, clipboard, or autotype)
    #[serde(default, skip_serializing_if = "is_default_delivery")]
    pub delivery: ScriptDelivery,
    /// Ask for a second confirmation before the command is sent to a session.
    ///
    /// Opt-in per snippet, for commands whose accidental execution is expensive
    /// (`rm -rf`, `mkfs`, a production deploy). Defaults to `false`, so an
    /// existing snippet keeps running on a single activation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm_before_run: bool,
    /// When the snippet was created
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
    /// When the snippet was last modified
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

impl Snippet {
    /// Creates a new snippet with the given name and command
    #[must_use]
    pub fn new(name: String, command: String) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name,
            description: None,
            command,
            variables: Vec::new(),
            category: None,
            tags: Vec::new(),
            target: SnippetTarget::default(),
            delivery: ScriptDelivery::default(),
            confirm_before_run: false,
            created_at: now,
            updated_at: now,
        }
    }

    /// Sets the description for this snippet
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets the category for this snippet
    #[must_use]
    pub fn with_category(mut self, category: impl Into<String>) -> Self {
        self.category = Some(category.into());
        self
    }

    /// Adds variables to this snippet
    #[must_use]
    pub fn with_variables(mut self, variables: Vec<SnippetVariable>) -> Self {
        self.variables = variables;
        self
    }

    /// Adds tags to this snippet
    #[must_use]
    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    /// Sets the target execution platform for this snippet
    #[must_use]
    #[doc(hidden)]
    pub const fn with_target(mut self, target: SnippetTarget) -> Self {
        self.target = target;
        self
    }

    /// Sets the delivery method for this snippet
    #[must_use]
    #[doc(hidden)]
    pub const fn with_delivery(mut self, delivery: ScriptDelivery) -> Self {
        self.delivery = delivery;
        self
    }

    /// Requires a second confirmation before this snippet is sent to a session
    #[must_use]
    pub const fn with_confirm_before_run(mut self, confirm: bool) -> Self {
        self.confirm_before_run = confirm;
        self
    }
}

/// Helper for serde `skip_serializing_if` — skips when delivery is `Auto`.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "&self chosen for API consistency with sibling impls that need the borrow"
)]
fn is_default_delivery(d: &ScriptDelivery) -> bool {
    matches!(d, ScriptDelivery::Auto)
}

/// A variable placeholder in a snippet command
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetVariable {
    /// Variable name (used in ${name} placeholders)
    pub name: String,
    /// Optional description of the variable
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Default value for the variable
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
}

impl SnippetVariable {
    /// Creates a new variable with the given name
    #[must_use]
    pub const fn new(name: String) -> Self {
        Self {
            name,
            description: None,
            default_value: None,
        }
    }

    /// Sets the description for this variable
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets the default value for this variable
    #[must_use]
    #[doc(hidden)]
    pub fn with_default(mut self, default_value: impl Into<String>) -> Self {
        self.default_value = Some(default_value.into());
        self
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// The labels are extracted for translation from `rustconn/src/i18n_markers.rs`
    /// as literals, because the dropdown passes them through a variable. A rename
    /// here without a matching change there would leave the dropdown untranslated
    /// with no build error.
    #[test]
    fn snippet_sort_labels_are_stable() {
        let labels: Vec<&str> = SnippetSort::all()
            .iter()
            .map(|sort| sort.display_name())
            .collect();
        assert_eq!(labels, ["Name", "Date created", "Date modified"]);
    }
    #[test]
    fn snippet_sort_defaults_to_name_and_round_trips_its_index() {
        assert_eq!(SnippetSort::default(), SnippetSort::Name);
        for (position, sort) in SnippetSort::all().iter().enumerate() {
            assert_eq!(sort.index() as usize, position);
            assert_eq!(SnippetSort::from_index(sort.index()), *sort);
        }
    }
}
