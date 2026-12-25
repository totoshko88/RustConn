//! The Connection Details button and its popover (issue #521).
//!
//! The button sits at the end of a tab bar, or in a detached window's header
//! bar. Its popover lists the fields of the connection on screen, the ones the
//! **Copy ▸** menu offers, each with its value and a copy button. The buttons
//! run the same `win.copy-connection-field` action as the menu, so its rules
//! (secrets cleared from the clipboard after 30 seconds, user name and
//! password resolved from the secret backend) are not repeated here.
//!
//! The rows are rebuilt each time the popover opens, for the connection the
//! window's "active connection" closure names: the selected tab, the focused
//! pane of a split, or a detached window's session.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use uuid::Uuid;

use super::copy_field_actions::{COPY_FIELD_ACTION, ConnectionDetails, DetailRow};
use crate::i18n::i18n;

/// Narrowest the row list gets, so short values do not make a thin popover.
const MIN_LIST_WIDTH: i32 = 320;
/// Widest the row list gets; a longer value (an SSH command, a URL) wraps.
const MAX_LIST_WIDTH: i32 = 420;
/// Tallest the row list gets before it scrolls. The HIG keeps a popover to
/// about a third of its window; a connection with many custom properties
/// would otherwise outgrow that.
const MAX_LIST_HEIGHT: i32 = 360;

/// Widget name of the Connection Details button; the merged compact header
/// row (`TabDock`) hides it.
pub(crate) const BUTTON_NAME: &str = "connection-details";

/// Builds the Connection Details button.
///
/// `active_connection` names the connection the popover describes each time
/// it opens. It answers `None` for a tab with no saved connection (the
/// Welcome tab, a local shell, a quick connection), and the popover says so.
/// The button is always enabled, so it never has to follow tab switches.
pub(crate) fn details_button(
    state: Weak<RefCell<crate::state::AppState>>,
    active_connection: Rc<dyn Fn() -> Option<Uuid>>,
) -> gtk4::MenuButton {
    let button = gtk4::MenuButton::new();
    button.set_widget_name(BUTTON_NAME);
    button.set_icon_name("dialog-information-symbolic");
    button.add_css_class("flat");
    let label = i18n("Connection Details");
    button.set_tooltip_text(Some(&label));
    button.update_property(&[gtk4::accessible::Property::Label(&label)]);

    let popover = gtk4::Popover::new();
    button.set_popover(Some(&popover));
    // GTK calls this on every open, popover or not, so the content always
    // describes the connection on screen now.
    button.set_create_popup_func(move |button| {
        let details = active_connection().and_then(|id| {
            let state = state.upgrade()?;
            let Ok(state_ref) = state.try_borrow() else {
                tracing::debug!("Connection Details: application state is busy");
                return None;
            };
            super::copy_field_actions::connection_details(&state_ref, id)
        });
        if let Some(popover) = button.popover() {
            popover.set_child(Some(&popover_content(details.as_ref())));
        }
    });
    button
}

/// The popover's content: the connection's name and protocol, then its
/// built-in fields and its custom properties as two boxed lists.
fn popover_content(details: Option<&ConnectionDetails>) -> gtk4::Widget {
    let Some(details) = details else {
        let label = gtk4::Label::new(Some(&i18n("This session has no saved connection")));
        label.add_css_class("dim-label");
        label.set_wrap(true);
        label.set_max_width_chars(32);
        set_margins(&label, 12);
        return label.upcast();
    };

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    set_margins(&content, 6);

    let heading = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    let name = gtk4::Label::new(Some(&details.name));
    name.add_css_class("heading");
    name.set_xalign(0.0);
    name.set_wrap(true);
    name.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    heading.append(&name);
    let protocol = gtk4::Label::new(Some(&details.protocol));
    protocol.add_css_class("dim-label");
    protocol.add_css_class("caption");
    protocol.set_xalign(0.0);
    heading.append(&protocol);
    content.append(&heading);

    if details.rows.is_empty() {
        return content.upcast();
    }

    let lists = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    let builtins = adw::PreferencesGroup::new();
    let properties = adw::PreferencesGroup::new();
    let (mut has_builtins, mut has_properties) = (false, false);
    for row in &details.rows {
        if row.is_property {
            properties.add(&detail_row(row));
            has_properties = true;
        } else {
            builtins.add(&detail_row(row));
            has_builtins = true;
        }
    }
    if has_builtins {
        lists.append(&builtins);
    }
    if has_properties {
        lists.append(&properties);
    }

    let diagnose = gtk4::Button::with_label(&i18n("Diagnose Connection…"));
    diagnose.set_action_name(Some("win.diagnose-connection"));
    diagnose.set_action_target_value(Some(&details.id.to_string().to_variant()));
    diagnose.set_halign(gtk4::Align::Start);

    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .min_content_width(MIN_LIST_WIDTH)
        .max_content_width(MAX_LIST_WIDTH)
        .max_content_height(MAX_LIST_HEIGHT)
        .child(&lists)
        .build();
    content.append(&scrolled);
    content.append(&diagnose);
    content.upcast()
}

/// One field: its name, its value when it may be shown, and a copy button
/// that the whole row activates.
fn detail_row(row: &DetailRow) -> adw::ActionRow {
    let action_row = adw::ActionRow::new();
    // A host, a user name or a property name is the user's text, not markup.
    action_row.set_use_markup(false);
    action_row.set_title(&row.label);
    if let Some(value) = &row.value {
        action_row.set_subtitle(value);
    }

    let copy = gtk4::Button::from_icon_name("edit-copy-symbolic");
    copy.add_css_class("flat");
    copy.set_valign(gtk4::Align::Center);
    let copy_label = i18n("Copy");
    copy.set_tooltip_text(Some(&copy_label));
    copy.update_property(&[
        gtk4::accessible::Property::Label(&copy_label),
        gtk4::accessible::Property::Description(&row.label),
    ]);
    copy.set_action_name(Some(&format!("win.{COPY_FIELD_ACTION}")));
    copy.set_action_target_value(Some(&row.target.to_variant()));
    action_row.add_suffix(&copy);
    action_row.set_activatable_widget(Some(&copy));
    action_row
}

/// Sets the same margin on all four sides.
fn set_margins(widget: &impl IsA<gtk4::Widget>, margin: i32) {
    widget.set_margin_top(margin);
    widget.set_margin_bottom(margin);
    widget.set_margin_start(margin);
    widget.set_margin_end(margin);
}
