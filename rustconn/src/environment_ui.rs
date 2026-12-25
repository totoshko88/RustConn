//! How the GUI shows and edits the Environment label (Production, Staging,
//! Development or a custom one).
//!
//! The label is a safety cue, so it is always text, never colour alone: a
//! short word in the tab title, a line in the tooltip and the accessible
//! description, and a CSS class on production terminals that guards the
//! paste confirmation. Orca, Large Text and High Contrast all read the word.

use adw::prelude::*;
use gtk4::StringList;
use libadwaita as adw;
use rustconn_core::models::Environment;

use crate::i18n::{i18n, i18n_f};

/// CSS class on a terminal whose effective environment is Production. The
/// paste guard reads it, so a production terminal always confirms a multi-line
/// paste.
pub const PRODUCTION_CSS_CLASS: &str = "environment-production";

/// Longest custom label shown in a tab title, in characters.
const SHORT_BADGE_CHARS: usize = 8;

/// The translated full name: "Production", "Staging", "Development" or the
/// custom label. `None` for `Inherit`.
#[must_use]
pub fn display_name(environment: &Environment) -> Option<String> {
    match environment {
        Environment::Inherit => None,
        Environment::Production => Some(i18n("Production")),
        Environment::Staging => Some(i18n("Staging")),
        Environment::Development => Some(i18n("Development")),
        Environment::Other(label) => Some(label.clone()),
    }
}

/// The short word for a tab title, for example `PROD`. `None` for `Inherit`.
#[must_use]
pub fn short_badge(environment: &Environment) -> Option<String> {
    match environment {
        Environment::Inherit => None,
        Environment::Production => Some(i18n("PROD")),
        Environment::Staging => Some(i18n("STAGE")),
        Environment::Development => Some(i18n("DEV")),
        Environment::Other(label) => Some(
            label
                .chars()
                .take(SHORT_BADGE_CHARS)
                .collect::<String>()
                .to_uppercase(),
        ),
    }
}

/// The tooltip and accessible-description line, `Environment: Production`.
#[must_use]
pub fn description_line(environment: &Environment) -> Option<String> {
    display_name(environment).map(|name| i18n_f("Environment: {}", &[&name]))
}

/// Whether a custom label reads like Production without being it, such as
/// `prod-eu` or `Prod EU`: only the whole label turns the guardrails on.
#[must_use]
pub fn looks_like_production_label(label: &str) -> bool {
    let label = label.trim();
    label
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("prod"))
        && !Environment::from_label(label).is_production()
}

/// Feedback on the custom-label row, never blocking Save: an empty label
/// (which saves as Inherit) gets the error style, and a label that looks like
/// Production gets a hint that it has no guardrails.
fn refresh_label_feedback(combo: &adw::ComboRow, label: &adw::EntryRow) {
    let other = combo.selected() == POS_OTHER;
    let text = label.text();
    let empty = other && text.trim().is_empty();
    let prod_like = other && looks_like_production_label(&text);
    if empty {
        label.add_css_class("error");
    } else {
        label.remove_css_class("error");
    }
    if prod_like {
        label.add_css_class("warning");
        label.set_title(&i18n("Only Production turns the guardrails on"));
    } else {
        label.remove_css_class("warning");
        label.set_title(&i18n("Environment Label"));
    }
}

/// The two rows that edit an environment: a choice and, for **Other**, a
/// label. Shared by the connection editor and the group dialog.
#[derive(Clone)]
pub struct EnvironmentRows {
    combo: adw::ComboRow,
    label: adw::EntryRow,
}

const POS_INHERIT: u32 = 0;
const POS_PRODUCTION: u32 = 1;
const POS_STAGING: u32 = 2;
const POS_DEVELOPMENT: u32 = 3;
const POS_OTHER: u32 = 4;

impl EnvironmentRows {
    /// Builds the rows. `subtitle` says what **Inherit** means here.
    #[must_use]
    pub fn new(subtitle: &str) -> Self {
        let model = StringList::new(&[
            i18n("Inherit").as_str(),
            i18n("Production").as_str(),
            i18n("Staging").as_str(),
            i18n("Development").as_str(),
            i18n("Other").as_str(),
        ]);
        let combo = adw::ComboRow::builder()
            .title(i18n("Environment"))
            .subtitle(subtitle)
            .model(&model)
            .build();
        let label = adw::EntryRow::builder()
            .title(i18n("Environment Label"))
            .visible(false)
            .build();
        let rows = Self { combo, label };
        let label_row = rows.label.clone();
        let combo_row = rows.combo.clone();
        rows.combo.connect_selected_notify(move |combo| {
            label_row.set_visible(combo.selected() == POS_OTHER);
            refresh_label_feedback(&combo_row, &label_row);
        });
        let label_row = rows.label.clone();
        let combo_row = rows.combo.clone();
        rows.label
            .connect_changed(move |_| refresh_label_feedback(&combo_row, &label_row));
        rows
    }

    /// The rows, to add to a preferences group in this order.
    #[must_use]
    pub fn widgets(&self) -> [&adw::PreferencesRow; 2] {
        [self.combo.upcast_ref(), self.label.upcast_ref()]
    }

    /// Shows `environment`.
    pub fn set(&self, environment: &Environment) {
        let (position, text) = match environment {
            Environment::Inherit => (POS_INHERIT, ""),
            Environment::Production => (POS_PRODUCTION, ""),
            Environment::Staging => (POS_STAGING, ""),
            Environment::Development => (POS_DEVELOPMENT, ""),
            Environment::Other(label) => (POS_OTHER, label.as_str()),
        };
        self.combo.set_selected(position);
        self.label.set_text(text);
        self.label.set_visible(position == POS_OTHER);
    }

    /// The value the rows hold. **Other** with an empty label is `Inherit`.
    #[must_use]
    pub fn get(&self) -> Environment {
        match self.combo.selected() {
            POS_PRODUCTION => Environment::Production,
            POS_STAGING => Environment::Staging,
            POS_DEVELOPMENT => Environment::Development,
            POS_OTHER => Environment::from_label(&self.label.text()),
            _ => Environment::Inherit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::looks_like_production_label;

    #[test]
    fn prod_like_labels_are_flagged_but_exact_aliases_are_not() {
        assert!(looks_like_production_label("prod-eu"));
        assert!(looks_like_production_label("  Prod EU"));
        assert!(!looks_like_production_label("prod"));
        assert!(!looks_like_production_label("PRD"));
        assert!(!looks_like_production_label("lab-1"));
        assert!(!looks_like_production_label("pro"));
        assert!(!looks_like_production_label("прод-1"));
    }
}
