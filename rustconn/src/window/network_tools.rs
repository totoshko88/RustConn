//! Cross-platform network tools: session sharing, TFTP server, remote file editing.
//!
//! These are window actions rather than `MainWindow` methods: a `SimpleAction`
//! closure cannot hold a `MainWindow` (it is a plain struct, not a `glib::Object`).
//! The same shape is used by `script_actions.rs`.
//!
//! All three act on what the user is looking at — the focused terminal or its
//! connection — so they are reachable from the command palette, not the app menu.

mod remote_edit;
mod share;
mod tftp;

use std::cell::RefCell;
use std::net::IpAddr;
use std::rc::Rc;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::network_scan::local_interfaces;
use uuid::Uuid;

use self::remote_edit::{begin_remote_edit, begin_remote_edit_connection};
use self::share::{join_shared_session, start_sharing, stop_all_sharing};
use self::tftp::choose_tftp_directory;
use super::types::SharedNotebook;
use crate::i18n::{i18n, i18n_f};
use crate::state::AppState;
use crate::toast::{ToastType, show_toast_on_window};

/// Where the viewer of a share connects.
#[derive(Clone, Copy)]
pub(super) enum Access {
    /// This computer, over loopback.
    Loopback,
    /// One local interface, over the LAN.
    Interface(IpAddr),
    /// The internet, over WebTransport through STUN-discovered NAT mappings.
    Internet,
}

/// Registers the per-session sharing actions on a detached window (issue #460).
///
/// The tab menu's **Share Session (read-only)** names `share-session-for` and
/// its **Stop Sharing** names `stop-sharing`. `hosts` says whether the window
/// shows a session, so a stray target cannot share a terminal from another
/// window. The notebook is held weakly and read per activation.
pub(crate) fn setup_hosted_share_actions(
    window: &adw::ApplicationWindow,
    notebook: std::rc::Weak<crate::terminal::TerminalNotebook>,
    hosts: impl Fn(Uuid) -> bool + 'static,
) {
    let hosts: Rc<dyn Fn(Uuid) -> bool> = Rc::new(hosts);
    let notebook_for_ai = notebook.clone();
    let hosts_for_ai = hosts.clone();
    let share_for = gio::SimpleAction::new("share-session-for", Some(glib::VariantTy::STRING));
    let win = window.downgrade();
    share_for.connect_activate(move |_, target| {
        let Some(id) = target
            .and_then(|v| v.get::<String>())
            .and_then(|id| Uuid::parse_str(&id).ok())
        else {
            return;
        };
        if !hosts(id) {
            tracing::debug!(session = %id, "share-session-for ignored a session this window does not host");
            return;
        }
        if let (Some(win), Some(nb)) = (win.upgrade(), notebook.upgrade()) {
            start_sharing(&win, &nb, Some(id));
        }
    });
    window.add_action(&share_for);
    window.add_action(&stop_sharing_action(window));
    for action in ai_share_actions(window, notebook_for_ai, hosts_for_ai) {
        window.add_action(&action);
    }
}

/// The tab menu's **Share with AI Assistant ▸ Read Only** action.
const SHARE_WITH_AI_ACTION: &str = "share-with-ai-for";
/// The tab menu's **Share with AI Assistant ▸ Read and Write** action.
const SHARE_WITH_AI_RW_ACTION: &str = "share-with-ai-rw-for";

/// The tab menu's **Share with AI Assistant ▸ Read Only**
/// (`share-with-ai-for`), **Read and Write** (`share-with-ai-rw-for`) and
/// **Stop Sharing** (`stop-sharing-with-ai-for`) of a window. On a shared tab
/// the first two change its permission. `hosts` says whether the window shows
/// a session, as for read-only sharing.
fn ai_share_actions(
    window: &adw::ApplicationWindow,
    notebook: std::rc::Weak<crate::terminal::TerminalNotebook>,
    hosts: Rc<dyn Fn(Uuid) -> bool>,
) -> [gio::SimpleAction; 3] {
    let share = |name: &str, writable: bool| {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let win = window.downgrade();
        let shows = hosts.clone();
        let nb = notebook.clone();
        action.connect_activate(move |_, target| {
            let Some(id) = session_of(target).filter(|id| shows(*id)) else {
                return;
            };
            let (Some(win), Some(nb)) = (win.upgrade(), nb.upgrade()) else {
                return;
            };
            share_with_ai(&win, &nb, id, writable);
        });
        action
    };
    let read_only = share(SHARE_WITH_AI_ACTION, false);
    let read_write = share(SHARE_WITH_AI_RW_ACTION, true);

    let stop = gio::SimpleAction::new("stop-sharing-with-ai-for", Some(glib::VariantTy::STRING));
    let win = window.downgrade();
    stop.connect_activate(move |_, target| {
        let Some(id) = session_of(target).filter(|id| hosts(*id)) else {
            return;
        };
        crate::ai_share::unshare(id);
        if let Some(win) = win.upgrade() {
            show_toast_on_window(
                &win,
                &i18n("No longer shared with AI assistants"),
                ToastType::Info,
            );
        }
    });
    [read_only, read_write, stop]
}

/// The session id an action's string target names.
fn session_of(target: Option<&glib::Variant>) -> Option<Uuid> {
    target
        .and_then(|v| v.get::<String>())
        .and_then(|id| Uuid::parse_str(&id).ok())
}

/// Shares a session's terminal with AI assistants, or changes how, and says so.
fn share_with_ai(
    win: &adw::ApplicationWindow,
    nb: &crate::terminal::TerminalNotebook,
    id: Uuid,
    writable: bool,
) {
    let Some(terminal) = nb.get_terminal(id) else {
        show_toast_on_window(
            win,
            &i18n("Only a terminal tab can be shared with an AI assistant"),
            ToastType::Warning,
        );
        return;
    };
    let (connection, name, protocol) = nb
        .get_session_info(id)
        .map(|info| (Some(info.connection_id), info.name, info.protocol))
        .unwrap_or_default();
    match crate::ai_share::share(id, connection, &name, &protocol, &terminal, writable) {
        Ok(()) if writable => show_toast_on_window(
            win,
            &i18n("An AI assistant can now read and type in this terminal"),
            ToastType::Warning,
        ),
        Ok(()) => show_toast_on_window(
            win,
            &i18n("An AI assistant can now read this terminal"),
            ToastType::Info,
        ),
        Err(e) => show_toast_on_window(
            win,
            &i18n_f("Could not share with AI assistants: {}", &[&e]),
            ToastType::Warning,
        ),
    }
}

/// The `stop-sharing` action of a window.
///
/// One definition for the main window and for a detached one, so both answer
/// the same way, including when nothing is being shared.
fn stop_sharing_action(window: &adw::ApplicationWindow) -> gio::SimpleAction {
    let stop_share = gio::SimpleAction::new("stop-sharing", None);
    let win = window.downgrade();
    stop_share.connect_activate(move |_, _| {
        let stopped = stop_all_sharing();
        if let Some(win) = win.upgrade() {
            // Reachable from the command palette at any time, so "nothing to
            // stop" gets an answer instead of silence.
            let (message, kind) = if stopped {
                (i18n("Sharing stopped"), ToastType::Success)
            } else {
                (i18n("Nothing is being shared"), ToastType::Info)
            };
            show_toast_on_window(&win, &message, kind);
        }
    });
    stop_share
}
/// Registers the three window actions.
pub(crate) fn setup_network_tools(
    window: &adw::ApplicationWindow,
    state: &Rc<RefCell<AppState>>,
    notebook: &SharedNotebook,
) {
    let share = gio::SimpleAction::new("share-session", None);
    let win = window.downgrade();
    let nb = notebook.clone();
    share.connect_activate(move |_, _| {
        if let Some(win) = win.upgrade() {
            start_sharing(&win, &nb, None);
        }
    });
    window.add_action(&share);

    // The tab and connection menus know which session they were opened on;
    // without a target they would act on the active tab and could share or
    // edit a different host.
    let share_for = gio::SimpleAction::new("share-session-for", Some(glib::VariantTy::STRING));
    let win = window.downgrade();
    let nb = notebook.clone();
    share_for.connect_activate(move |_, target| {
        let Some(id) = target.and_then(|v| v.get::<String>()) else {
            return;
        };
        let Ok(id) = Uuid::parse_str(&id) else { return };
        if let Some(win) = win.upgrade() {
            start_sharing(&win, &nb, Some(id));
        }
    });
    window.add_action(&share_for);

    window.add_action(&stop_sharing_action(window));

    for action in ai_share_actions(window, Rc::downgrade(notebook), Rc::new(|_| true)) {
        window.add_action(&action);
    }
    let activity = gio::SimpleAction::new("show-ai-activity", None);
    let win = window.downgrade();
    activity.connect_activate(move |_, _| {
        if let Some(win) = win.upgrade() {
            crate::ai_share::show_activity(&win);
        }
    });
    window.add_action(&activity);
    // A share starts or ends from any window's menu; the main window's tabs
    // refresh their indicator here, a detached window's in its own wiring.
    let nb = Rc::downgrade(notebook);
    crate::ai_share::subscribe(move |id, _| {
        if let Some(nb) = nb.upgrade() {
            nb.refresh_tab_indicator(id);
        }
    });

    let share_connection =
        gio::SimpleAction::new("share-connection-session", Some(glib::VariantTy::STRING));
    let win = window.downgrade();
    let nb = notebook.clone();
    share_connection.connect_activate(move |_, target| {
        let Some(id) = target
            .and_then(glib::Variant::get::<String>)
            .and_then(|id| Uuid::parse_str(&id).ok())
        else {
            return;
        };
        let Some(win) = win.upgrade() else { return };
        let Some(session) = nb.session_for_connection(id) else {
            show_toast_on_window(
                &win,
                &i18n("That connection has no open session"),
                ToastType::Warning,
            );
            return;
        };
        start_sharing(&win, &nb, Some(session));
    });
    window.add_action(&share_connection);

    let join = gio::SimpleAction::new("join-shared-session", None);
    let win = window.downgrade();
    join.connect_activate(move |_, _| {
        if let Some(win) = win.upgrade() {
            join_shared_session(&win);
        }
    });
    window.add_action(&join);

    let tftp = gio::SimpleAction::new("start-tftp", None);
    let win = window.downgrade();
    tftp.connect_activate(move |_, _| {
        if let Some(win) = win.upgrade() {
            choose_tftp_directory(&win);
        }
    });
    window.add_action(&tftp);

    let edit = gio::SimpleAction::new("edit-remote-file", None);
    let win = window.downgrade();
    let st = state.clone();
    let nb = notebook.clone();
    edit.connect_activate(move |_, _| {
        if let Some(win) = win.upgrade() {
            begin_remote_edit(&win, &st, &nb, None);
        }
    });
    window.add_action(&edit);

    let edit_for = gio::SimpleAction::new("edit-remote-file-for", Some(glib::VariantTy::STRING));
    let win = window.downgrade();
    let st = state.clone();
    let nb = notebook.clone();
    edit_for.connect_activate(move |_, target| {
        let Some(id) = target.and_then(|v| v.get::<String>()) else {
            return;
        };
        let Ok(id) = Uuid::parse_str(&id) else { return };
        if let Some(win) = win.upgrade() {
            begin_remote_edit(&win, &st, &nb, Some(id));
        }
    });
    window.add_action(&edit_for);

    let edit_connection =
        gio::SimpleAction::new("edit-connection-file", Some(glib::VariantTy::STRING));
    let win = window.downgrade();
    let st = state.clone();
    edit_connection.connect_activate(move |_, target| {
        let Some(id) = target
            .and_then(|v| v.get::<String>())
            .and_then(|id| Uuid::parse_str(&id).ok())
        else {
            return;
        };
        let Some(win) = win.upgrade() else { return };
        let connection = st
            .borrow_mut()
            .connection_manager()
            .get_connection(id)
            .cloned();
        let Some(connection) = connection else {
            show_error(
                &win,
                &i18n("Remote file editor"),
                &i18n("Connection not found"),
            );
            return;
        };
        begin_remote_edit_connection(&win, &st, &connection);
    });
    window.add_action(&edit_connection);
}

/// Builds the labelled full-width "Access" dropdown shared by the share and
/// TFTP dialogs. Session sharing adds an internet option; TFTP stops at the
/// local network because it has no encryption or authentication.
///
/// `AdwComboRow` squeezes its value into a few characters inside an
/// `AlertDialog`, which also makes the click target tiny; a plain
/// `GtkDropDown` under its own label keeps the whole row usable.
pub(super) fn access_widgets(
    hint: &str,
    include_internet: bool,
) -> (gtk4::Box, gtk4::DropDown, Vec<Access>) {
    let interfaces = local_interfaces();
    let mut labels: Vec<String> = vec![i18n("This computer only")];
    let mut access = vec![Access::Loopback];
    for interface in &interfaces {
        labels.push(if interface.name.is_empty() {
            interface.address.to_string()
        } else {
            format!("{} — {}", interface.name, interface.address)
        });
        access.push(Access::Interface(interface.address));
    }
    if include_internet {
        labels.push(i18n("Internet — WebTransport in a browser"));
        access.push(Access::Internet);
    }
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = gtk4::DropDown::new(
        Some(gtk4::StringList::new(&label_refs)),
        gtk4::Expression::NONE,
    );
    dropdown.set_selected(0);
    dropdown.set_hexpand(true);
    dropdown.update_property(&[gtk4::accessible::Property::Label(&i18n("Access"))]);

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let title = gtk4::Label::builder()
        .label(i18n("Access"))
        .xalign(0.0)
        .build();
    title.add_css_class("heading");
    let subtitle = gtk4::Label::builder()
        .label(hint)
        .xalign(0.0)
        .wrap(true)
        .build();
    subtitle.add_css_class("dim-label");
    column.append(&title);
    column.append(&subtitle);
    column.append(&dropdown);
    (column, dropdown, access)
}

pub(super) fn show_error(window: &adw::ApplicationWindow, heading: &str, body: &str) {
    crate::alert::show_error(window, heading, body);
}
