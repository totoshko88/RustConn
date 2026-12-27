//! Keybindings settings tab
//!
//! Provides a preferences page for viewing and customizing keyboard shortcuts.
//! Each shortcut is displayed in a row grouped by category, with the ability
//! to record a new accelerator or reset to the default.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Button, EventControllerKey, Label, gio};
use libadwaita as adw;
use rustconn_core::config::keybindings::{
    KeybindingCategory, KeybindingSettings, accelerators_equivalent, default_keybindings,
    is_valid_accelerator,
};

use crate::i18n::{i18n, i18n_f};

/// Direct references to each action's accelerator label, keyed by action name.
///
/// We hold these directly rather than walking the widget tree because the
/// keybinding groups are reparented from their initial page into the Interface
/// page (`move_groups`), and the internal layout of `AdwActionRow` is not a
/// stable traversal target across libadwaita versions.
pub type AccelLabels = Rc<RefCell<HashMap<String, Label>>>;

/// Creates the keybindings preferences page.
///
/// Returns `(page, overrides_cell, accel_labels, keep_row)` where `overrides_cell`
/// holds the current user overrides (updated live as the user records new
/// shortcuts), `accel_labels` maps each action name to its accelerator `Label` for
/// reparent-safe updates, and `keep_row` is the switch that keeps Quit and
/// Fullscreen in passthrough.
///
/// Each category is rendered as a collapsible `ExpanderRow` inside a single
/// `PreferencesGroup`, keeping the Interface page compact.
pub fn create_keybindings_page(
    passthrough_rows: &[&adw::SwitchRow],
) -> (
    adw::PreferencesPage,
    Rc<RefCell<KeybindingSettings>>,
    AccelLabels,
    adw::SwitchRow,
) {
    let page = adw::PreferencesPage::builder()
        .title(i18n("Keybindings"))
        .icon_name("preferences-desktop-keyboard-symbolic")
        .build();

    let overrides_cell: Rc<RefCell<KeybindingSettings>> =
        Rc::new(RefCell::new(KeybindingSettings::default()));

    let accel_labels: AccelLabels = Rc::new(RefCell::new(HashMap::new()));

    let defaults = default_keybindings();

    // Single group for all keybinding categories (collapsible expanders)
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Keyboard Shortcuts"))
        .build();

    // Build one ExpanderRow per category
    for category in KeybindingCategory::all() {
        let cat_defs: Vec<_> = defaults
            .iter()
            .filter(|d| d.category == *category)
            .collect();
        if cat_defs.is_empty() {
            continue;
        }

        let expander = adw::ExpanderRow::builder()
            .title(i18n(category.label()))
            .show_enable_switch(false)
            .build();

        for def in &cat_defs {
            // No subtitle: this row used to carry `def.action` — the internal
            // action name, e.g. "app.close-tab". That is an identifier the code
            // keys its lookups by, not something to show a user, and it was the
            // one untranslated string on the page.
            let row = adw::ActionRow::builder().title(i18n(&def.label)).build();

            // Current accelerator label
            let accel_label = Label::builder()
                .label(display_accels(&def.default_accels))
                .css_classes(["dim-label", "keybinding-accel"])
                .valign(gtk4::Align::Center)
                // Shrinks in a 360 px window instead of pushing the row (and
                // the whole page) wider than the dialog.
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .max_width_chars(18)
                .build();

            // Register the label for reparent-safe lookups.
            accel_labels
                .borrow_mut()
                .insert(def.action.clone(), accel_label.clone());

            // Record button
            let record_btn = Button::builder()
                .label(i18n("Record"))
                .valign(gtk4::Align::Center)
                .tooltip_text(i18n("Press a key combination to set a new shortcut"))
                .build();

            // Reset button
            let reset_btn = Button::builder()
                .icon_name("edit-undo-symbolic")
                .valign(gtk4::Align::Center)
                .tooltip_text(i18n("Reset to default"))
                .css_classes(["flat"])
                .build();
            reset_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
                "Reset keybinding to default",
            ))]);

            row.add_suffix(&accel_label);
            row.add_suffix(&record_btn);
            row.add_suffix(&reset_btn);
            row.set_activatable_widget(Some(&record_btn));

            // --- Record button handler ---
            let action_name = def.action.clone();
            let accel_label_clone = accel_label.clone();
            let overrides_clone = overrides_cell.clone();
            let page_labels = accel_labels.clone();

            record_btn.connect_clicked(move |btn| {
                show_shortcut_recorder(
                    btn,
                    action_name.clone(),
                    accel_label_clone.clone(),
                    overrides_clone.clone(),
                    page_labels.clone(),
                );
            });

            // --- Reset button handler ---
            let action_name = def.action.clone();
            let overrides_clone = overrides_cell.clone();
            let page_labels = accel_labels.clone();

            reset_btn.connect_clicked(move |_| {
                overrides_clone.borrow_mut().reset(&action_name);
                refresh_default_labels(&page_labels, &overrides_clone.borrow());
            });

            expander.add_row(&row);
        }

        group.add(&expander);
    }

    let passthrough_group = adw::PreferencesGroup::builder()
        .title(i18n("Keyboard Passthrough"))
        .build();
    for row in passthrough_rows {
        passthrough_group.add(*row);
    }
    let keep_row = adw::SwitchRow::builder()
        .title(i18n("Keep Quit and Fullscreen shortcuts in passthrough"))
        .subtitle(i18n(
            "When off, the Quit and Fullscreen shortcuts go to the session like every other shortcut",
        ))
        .build();
    let overrides_clone = overrides_cell.clone();
    keep_row.connect_active_notify(move |row| {
        overrides_clone
            .borrow_mut()
            .set_keeps_quit_and_fullscreen(row.is_active());
    });
    passthrough_group.add(&keep_row);

    page.add(&passthrough_group);
    page.add(&group);

    // Reset All button at the bottom
    let reset_all_group = adw::PreferencesGroup::new();
    let reset_all_btn = Button::builder()
        .label(i18n("Reset All to Defaults"))
        .css_classes(["destructive-action"])
        .halign(gtk4::Align::Center)
        .build();

    let overrides_clone = overrides_cell.clone();
    let accel_labels_clone = accel_labels.clone();
    let keep_row_clone = keep_row.clone();
    reset_all_btn.connect_clicked(move |btn| {
        // Mass reset wipes every customized shortcut at once — confirm first
        // (GNOME HIG: destructive actions need an explicit decision).
        let confirm = adw::AlertDialog::new(
            Some(&i18n("Reset all shortcuts?")),
            Some(&i18n(
                "All keyboard shortcuts will be restored to their defaults.",
            )),
        );
        confirm.add_response("cancel", &i18n("Cancel"));
        confirm.add_response("reset", &i18n("Reset All"));
        confirm.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        confirm.set_default_response(Some("cancel"));
        confirm.set_close_response("cancel");

        let overrides_for_reset = overrides_clone.clone();
        let labels_for_reset = accel_labels_clone.clone();
        let keep_row_for_reset = keep_row_clone.clone();
        confirm.connect_response(Some("reset"), move |_, _| {
            overrides_for_reset.borrow_mut().reset_all();
            refresh_accel_labels(&labels_for_reset);
            keep_row_for_reset.set_active(false);
        });
        confirm.present(Some(btn));
    });

    reset_all_group.add(&reset_all_btn);
    page.add(&reset_all_group);

    (page, overrides_cell, accel_labels, keep_row)
}

/// Opens a modal dialog that captures a single key combination.
///
/// The previous implementation attached an `EventControllerKey` to the toplevel
/// window and relied on `grab_focus()` on the parent row to establish a key
/// event target. That was fragile: inside `AdwPreferencesDialog` the search
/// `key_capture_widget` and the row's focusability differ across libadwaita
/// versions and Wayland/Flatpak, so the recorder often never received any keys.
///
/// A dedicated modal `AdwDialog` owns its own keyboard focus scope. The capture
/// target (`status`) is explicitly focusable and grabs focus on present, so the
/// `EventControllerKey` reliably receives every key press regardless of the
/// launching row or the parent dialog's search state.
///
/// Global application accelerators are still suspended during capture (they are
/// application-scoped and fire even while a modal dialog is open) and restored
/// when the recorder closes for any reason.
///
/// See: <https://github.com/totoshko88/RustConn/issues/167>
/// and <https://github.com/totoshko88/RustConn/issues/170>
fn show_shortcut_recorder(
    anchor: &Button,
    action: String,
    accel_label: Label,
    overrides: Rc<RefCell<KeybindingSettings>>,
    page_labels: AccelLabels,
) {
    let app = gio::Application::default().and_then(|a| a.downcast::<gtk4::Application>().ok());

    // Suspend global accelerators so combinations like Ctrl+W or Ctrl+Shift+W
    // are captured here instead of triggering their currently bound actions.
    if let Some(ref app) = app {
        suspend_accels(app);
    }

    let dialog = adw::Dialog::builder()
        .title(i18n("Set Shortcut"))
        .content_width(420)
        .build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let status = adw::StatusPage::builder()
        .icon_name("preferences-desktop-keyboard-symbolic")
        .title(i18n("Press the new shortcut"))
        .description(i18n("Press Backspace to reset, or Escape to cancel"))
        .build();
    // The status page is the explicit focus target for the key controller, so
    // Capture-phase key events are always delivered to it.
    status.set_focusable(true);
    toolbar.set_content(Some(&status));
    dialog.set_child(Some(&toolbar));

    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);

    // Clone for the close handler before the key handler takes ownership.
    let overrides_for_close = overrides.clone();

    {
        let dialog = dialog.clone();
        let action = action.clone();
        key_ctrl.connect_key_pressed(move |_ctrl, keyval, keycode, state| {
            // Ignore lone modifier presses; wait for a real key.
            if is_modifier_key(keyval) {
                return gtk4::glib::Propagation::Proceed;
            }

            // Only a bare Escape/Backspace is a recorder command; with a
            // modifier held (Ctrl+Shift+Backspace is a default binding) it is
            // an ordinary key to record.
            let bare = (state & gtk4::accelerator_get_default_mod_mask()).is_empty();
            let reserved = recorder_command(
                keyval == gtk4::gdk::Key::Escape,
                keyval == gtk4::gdk::Key::BackSpace,
                bare,
            );

            // Escape cancels without changing the binding.
            if reserved == Some(RecorderCommand::Cancel) {
                dialog.close();
                return gtk4::glib::Propagation::Stop;
            }

            // Backspace resets the binding to its default.
            if reserved == Some(RecorderCommand::Reset) {
                overrides.borrow_mut().reset(&action);
                refresh_default_labels(&page_labels, &overrides.borrow());
                dialog.close();
                return gtk4::glib::Propagation::Stop;
            }

            // Translate to a layout-independent (Latin) keyval so a shortcut
            // recorded under e.g. a Cyrillic layout still stores `<Control>f`
            // rather than `<Control>ф` and keeps working after switching back.
            let keyval = crate::utils::latin_keyval(keyval, keycode);

            // Strip lock modifiers (Caps/Num) so they do not pollute the accel.
            let mods = state & gtk4::accelerator_get_default_mod_mask();
            let accel = gtk4::accelerator_name(keyval, mods);
            if !is_valid_accelerator(&accel) {
                // E.g. a bare letter without modifiers: keep waiting.
                return gtk4::glib::Propagation::Stop;
            }

            if let Some(conflict_label) = find_accel_conflict(&accel, &action, &overrides.borrow())
            {
                // Show a conflict warning but still allow the assignment.
                let warning = i18n_f("Conflicts with: {}", &[&conflict_label]);
                accel_label.set_label(&format!("{}  \u{26A0}", display_accels(&accel)));
                accel_label.set_tooltip_text(Some(&warning));
                accel_label.remove_css_class("dim-label");
                accel_label.add_css_class("warning");
            } else {
                accel_label.set_label(&display_accels(&accel));
                accel_label.set_tooltip_text(None);
                accel_label.remove_css_class("warning");
                accel_label.add_css_class("dim-label");
            }
            overrides
                .borrow_mut()
                .overrides
                .insert(action.clone(), accel.to_string());
            refresh_default_labels(&page_labels, &overrides.borrow());
            dialog.close();
            gtk4::glib::Propagation::Stop
        });
    }
    status.add_controller(key_ctrl);

    // Restore global accelerators whenever the recorder closes, regardless of
    // whether a shortcut was set, reset, or cancelled.
    {
        dialog.connect_closed(move |_| {
            if let Some(ref app) = app {
                restore_accels_with_overrides(app, &overrides_for_close.borrow());
            }
        });
    }

    dialog.present(Some(anchor));
    // Ensure the controller's widget holds focus so Capture-phase key events
    // are delivered to it immediately.
    status.grab_focus();
}

/// Loads keybinding settings into the page by updating accelerator labels.
///
/// Uses the `accel_labels` map (action → `Label`) populated by
/// [`create_keybindings_page`] so it works regardless of where the rows have
/// been reparented in the widget tree.
pub fn load_keybinding_settings(
    accel_labels: &AccelLabels,
    overrides_cell: &Rc<RefCell<KeybindingSettings>>,
    keep_row: &adw::SwitchRow,
    settings: &KeybindingSettings,
) {
    *overrides_cell.borrow_mut() = settings.clone();
    keep_row.set_active(settings.keeps_quit_and_fullscreen());

    let defaults = default_keybindings();
    let labels = accel_labels.borrow();
    for def in &defaults {
        if let Some(label) = labels.get(&def.action) {
            set_accel_label(label, &settings.registered_accels(def).join("|"));
        }
    }
}

/// Refreshes the labels of the actions the user has not rebound.
///
/// Such a row shows its defaults minus any another action's binding has taken
/// ([`KeybindingSettings::registered_accels`], what GTK gets), so a change to
/// one binding can change another row: binding F1 to Keyboard Shortcuts
/// leaves Help with no key, and resetting it gives F1 back. Rows with a binding
/// of their own keep their label, including a conflict warning.
fn refresh_default_labels(accel_labels: &AccelLabels, settings: &KeybindingSettings) {
    let defaults = default_keybindings();
    let labels = accel_labels.borrow();
    for def in &defaults {
        if !settings.overrides.contains_key(&def.action)
            && let Some(label) = labels.get(&def.action)
        {
            set_accel_label(label, &settings.registered_accels(def).join("|"));
        }
    }
}

/// Collects the current keybinding overrides from the page state.
pub fn collect_keybinding_settings(
    overrides_cell: &Rc<RefCell<KeybindingSettings>>,
) -> KeybindingSettings {
    overrides_cell.borrow().clone()
}

/// Checks whether `accel` conflicts with another action's shortcut.
///
/// Returns the translated label of the conflicting action, or `None`.
///
/// Two sources have to be consulted: the rebindable registry, and the fixed
/// shortcuts that widget key controllers own — sidebar row actions, VTE
/// font zoom, the primary menu. The latter never reach `set_accels_for_action`,
/// yet they occupy the combination just as firmly (issue #295).
fn find_accel_conflict(
    accel: &str,
    current_action: &str,
    overrides: &KeybindingSettings,
) -> Option<String> {
    let defaults = default_keybindings();
    for def in &defaults {
        if def.action == current_action {
            continue;
        }
        let effective = overrides.get_accel(def);
        // Check each pipe-separated accelerator
        for existing in effective.split('|') {
            if accelerators_equivalent(existing, accel) {
                return Some(i18n(&def.label));
            }
        }
    }

    // Then the shortcuts that live in widget key controllers and never reach
    // the rebindable registry. Without them, recording e.g. Ctrl+V for terminal
    // paste shows no conflict even though the sidebar's paste-connection handler
    // fires on Ctrl+V whenever the sidebar has focus (issue #295). The list
    // comes from the help dialog so the two cannot drift apart; its labels are
    // already translated.
    crate::dialogs::shortcuts::fixed_shortcut_accels()
        .into_iter()
        .find(|(fixed_accel, _)| accelerators_equivalent(fixed_accel, accel))
        .map(|(_, label)| label)
}

/// Returns `true` if the keyval is a modifier key (Shift, Control, Alt, Super).
fn is_modifier_key(keyval: gtk4::gdk::Key) -> bool {
    matches!(
        keyval,
        gtk4::gdk::Key::Shift_L
            | gtk4::gdk::Key::Shift_R
            | gtk4::gdk::Key::Control_L
            | gtk4::gdk::Key::Control_R
            | gtk4::gdk::Key::Alt_L
            | gtk4::gdk::Key::Alt_R
            | gtk4::gdk::Key::Super_L
            | gtk4::gdk::Key::Super_R
            | gtk4::gdk::Key::Meta_L
            | gtk4::gdk::Key::Meta_R
            | gtk4::gdk::Key::Hyper_L
            | gtk4::gdk::Key::Hyper_R
            | gtk4::gdk::Key::ISO_Level3_Shift
    )
}

/// Refreshes all accelerator labels to show their default bindings.
///
/// Used by the "Reset All" button after clearing overrides.
fn refresh_accel_labels(accel_labels: &AccelLabels) {
    let defaults = default_keybindings();
    let labels = accel_labels.borrow();
    for def in &defaults {
        if let Some(label) = labels.get(&def.action) {
            set_accel_label(label, &def.default_accels);
        }
    }
}

/// Renders GTK accelerator strings the way the shortcuts dialog does
/// (`<Control><Shift>q` becomes `Ctrl+Shift+Q`); alternatives join with " / ".
/// A string GTK cannot parse is shown as written; an action with no shortcut
/// (`win.run-local-script` ships unbound) reads **Disabled**, not a blank.
fn display_accels(accels: &str) -> String {
    if accels.trim().is_empty() {
        return i18n("Disabled");
    }
    accels
        .split('|')
        .map(|a| match gtk4::accelerator_parse(a) {
            Some((key, mods)) => gtk4::accelerator_get_label(key, mods).to_string(),
            None => a.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

/// What a key press means to the shortcut recorder itself.
#[derive(Debug, PartialEq, Eq)]
enum RecorderCommand {
    Cancel,
    Reset,
}

/// Escape cancels and Backspace resets, but only without a modifier.
fn recorder_command(is_escape: bool, is_backspace: bool, bare: bool) -> Option<RecorderCommand> {
    match (bare, is_escape, is_backspace) {
        (true, true, _) => Some(RecorderCommand::Cancel),
        (true, _, true) => Some(RecorderCommand::Reset),
        _ => None,
    }
}

/// Sets an accelerator label's text and resets it to the neutral (non-warning) style.
fn set_accel_label(label: &Label, accel: &str) {
    label.set_label(&display_accels(accel));
    label.remove_css_class("warning");
    label.add_css_class("dim-label");
    label.set_tooltip_text(None);
}

/// Temporarily removes all application accelerators.
///
/// This prevents global shortcuts (e.g. `Ctrl+W` for close-tab) from
/// intercepting key events while the user is recording a new shortcut.
/// Call [`restore_accels_with_overrides`] after recording completes or is cancelled.
///
/// See: <https://github.com/totoshko88/RustConn/issues/167>
fn suspend_accels(app: &gtk4::Application) {
    let defaults = default_keybindings();
    for def in &defaults {
        app.set_accels_for_action(&def.action, &[]);
    }
}

/// Restores all application accelerators respecting user overrides.
///
/// This re-applies the currently effective accelerators (user overrides
/// where present, defaults otherwise) after a recording session has ended.
/// Also called on dialog close to guarantee accelerators are never left empty.
pub fn restore_accels_with_overrides(app: &gtk4::Application, overrides: &KeybindingSettings) {
    let passthrough = crate::app::passthrough_active();
    for def in &default_keybindings() {
        let accels = accels_to_register(def, overrides, passthrough);
        app.set_accels_for_action(&def.action, &accels);
    }
}

/// The accelerators an action should hold right now. In keyboard passthrough
/// mode only the configured exceptions keep theirs, so closing Settings or the
/// recorder must not bring every other shortcut back.
fn accels_to_register<'a>(
    def: &'a rustconn_core::config::keybindings::KeybindingDef,
    overrides: &'a KeybindingSettings,
    passthrough: bool,
) -> Vec<&'a str> {
    if passthrough && !overrides.passthrough_exceptions.contains(&def.action) {
        return Vec::new();
    }
    overrides.registered_accels(def)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modified_backspace_and_escape_are_recorded_not_commands() {
        assert_eq!(
            recorder_command(false, true, true),
            Some(RecorderCommand::Reset)
        );
        assert_eq!(
            recorder_command(true, false, true),
            Some(RecorderCommand::Cancel)
        );
        // Ctrl+Shift+Backspace is a default binding: it must be recordable.
        assert_eq!(recorder_command(false, true, false), None);
        assert_eq!(recorder_command(true, false, false), None);
    }

    #[test]
    fn passthrough_keeps_only_exceptions() {
        let defs = default_keybindings();
        let settings = KeybindingSettings {
            passthrough_exceptions: vec![defs[0].action.clone()],
            ..Default::default()
        };
        assert!(!accels_to_register(&defs[0], &settings, true).is_empty());
        assert!(accels_to_register(&defs[1], &settings, true).is_empty());
        assert!(!accels_to_register(&defs[1], &settings, false).is_empty());
    }

    /// Closing Settings in passthrough leaves Ctrl+Q and F11 with the session, or
    /// registers them again at once when the switch was turned on there.
    #[test]
    fn quit_and_fullscreen_follow_the_switch_in_passthrough() {
        let defs = default_keybindings();
        let mut settings = KeybindingSettings::default();
        for keep in [false, true] {
            settings.set_keeps_quit_and_fullscreen(keep);
            for (action, accel) in [("app.quit", "<Control>q"), ("win.toggle-fullscreen", "F11")] {
                let def = defs.iter().find(|d| d.action == action).unwrap();
                let accels = accels_to_register(def, &settings, true);
                assert_eq!(accels.contains(&accel), keep, "{action}: {accels:?}");
                assert_eq!(accels.is_empty(), !keep);
                assert!(accels_to_register(def, &settings, false).contains(&accel));
            }
        }
    }
}
