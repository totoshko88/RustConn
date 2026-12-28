//! Terminal theme section of the Edit Group dialog (issue #649).
//!
//! Same colours and presets as the connection editor's Terminal Theme section
//! (`advanced_tab`), behind an enable switch like the group's Automation
//! section. Connections in the group inherit the colours; a connection's own
//! theme overrides them (see
//! `rustconn_core::connection::theme_inheritance::resolve_theme_override`).

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{ColorDialogButton, DropDown, StringList};
use libadwaita as adw;
use rustconn_core::models::ConnectionThemeOverride;

use super::advanced_tab::{env_preset_colors, hex_to_rgba, rgba_to_hex};
use crate::i18n::i18n;

/// Widgets of the group Terminal Theme section.
pub(crate) struct GroupThemeSection {
    /// Group to append to the page.
    pub group: adw::PreferencesGroup,
    expander: adw::ExpanderRow,
    bg: ColorDialogButton,
    fg: ColorDialogButton,
    cursor: ColorDialogButton,
}

impl GroupThemeSection {
    /// Builds the section filled from the group's stored override.
    pub(crate) fn new(theme: Option<&ConnectionThemeOverride>) -> Self {
        let enabled = theme.is_some_and(|t| !t.is_empty());
        let expander = adw::ExpanderRow::builder()
            .title(i18n("Terminal Theme"))
            .subtitle(i18n(
                "Terminal colors inherited by connections in this group; a connection's own theme overrides them",
            ))
            .show_enable_switch(true)
            .enable_expansion(enabled)
            .expanded(enabled)
            .build();

        let presets = [
            i18n("Custom"),
            i18n("DEV"),
            i18n("QA"),
            i18n("STAGE"),
            i18n("PROD"),
            i18n("DEMO"),
        ];
        let custom_names = rustconn_core::terminal_themes::TerminalTheme::custom_theme_names();
        let mut items: Vec<String> = presets.to_vec();
        items.extend(custom_names.iter().cloned());
        let item_strs: Vec<&str> = items.iter().map(String::as_str).collect();
        let preset_dropdown = DropDown::builder()
            .model(&StringList::new(&item_strs))
            .selected(0)
            .valign(gtk4::Align::Center)
            .build();
        let preset_row = adw::ActionRow::builder()
            .title(i18n("Preset"))
            .subtitle(i18n("Quick color presets for environment identification"))
            .build();
        preset_row.add_suffix(&preset_dropdown);
        expander.add_row(&preset_row);

        let dialog = gtk4::ColorDialog::new();
        let make_button = |hex: Option<&String>, default: (f32, f32, f32)| {
            let button = ColorDialogButton::new(Some(dialog.clone()));
            button.set_valign(gtk4::Align::Center);
            button.set_rgba(&gtk4::gdk::RGBA::new(default.0, default.1, default.2, 1.0));
            if let Some(rgba) = hex.and_then(|h| hex_to_rgba(h)) {
                button.set_rgba(&rgba);
            }
            button
        };
        let bg = make_button(theme.and_then(|t| t.background.as_ref()), (0.0, 0.0, 0.0));
        let fg = make_button(theme.and_then(|t| t.foreground.as_ref()), (1.0, 1.0, 1.0));
        let cursor = make_button(theme.and_then(|t| t.cursor.as_ref()), (1.0, 1.0, 1.0));
        for (title, button) in [
            (i18n("Background"), &bg),
            (i18n("Foreground"), &fg),
            (i18n("Cursor Color"), &cursor),
        ] {
            let row = adw::ActionRow::builder().title(title).build();
            row.add_suffix(button);
            expander.add_row(&row);
        }

        {
            let (bg, fg, cursor) = (bg.clone(), fg.clone(), cursor.clone());
            preset_dropdown.connect_selected_notify(move |dropdown| {
                let selected = dropdown.selected();
                let colors = env_preset_colors(selected)
                    .map(|(b, f, c)| (b.to_owned(), f.to_owned(), c.to_owned()))
                    .or_else(|| {
                        let name = custom_names.get(selected.checked_sub(6)? as usize)?;
                        let t = rustconn_core::terminal_themes::TerminalTheme::by_name(name)?;
                        Some((
                            t.background.to_hex(),
                            t.foreground.to_hex(),
                            t.cursor.to_hex(),
                        ))
                    });
                if let Some((b, f, c)) = colors {
                    apply(&bg, &b);
                    apply(&fg, &f);
                    apply(&cursor, &c);
                }
            });
        }

        let group = adw::PreferencesGroup::new();
        group.add(&expander);
        Self {
            group,
            expander,
            bg,
            fg,
            cursor,
        }
    }

    /// The override to store: `None` when the switch is off or every colour is
    /// left at the editor default (black, white, white), as in the connection
    /// editor.
    pub(crate) fn value(&self) -> Option<ConnectionThemeOverride> {
        if !self.expander.enables_expansion() {
            return None;
        }
        let pick = |button: &ColorDialogButton, default: &str| {
            let hex = rgba_to_hex(&button.rgba());
            (hex != default).then_some(hex)
        };
        let theme = ConnectionThemeOverride {
            background: pick(&self.bg, "#000000"),
            foreground: pick(&self.fg, "#ffffff"),
            cursor: pick(&self.cursor, "#ffffff"),
        };
        (!theme.is_empty()).then_some(theme)
    }
}

fn apply(button: &ColorDialogButton, hex: &str) {
    if let Some(rgba) = hex_to_rgba(hex) {
        button.set_rgba(&rgba);
    }
}
