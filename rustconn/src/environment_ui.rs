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
        rows.combo.connect_selected_notify(move |combo| {
            label_row.set_visible(combo.selected() == POS_OTHER);
        });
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
