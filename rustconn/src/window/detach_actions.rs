//! Detach and attach window actions.
//!
//! Registers the main-window half of the feature (`win.detach-session`,
//! `win.detach-session-to-monitor`, `win.attach-session`, `win.toggle-detach`)
//! and the session-scoped half installed on every detached window, so a
//! shortcut pressed there acts on that window's own session and never on the
//! main window's selection.
//!
//! `win.toggle-detach` is deliberately one action name registered on both
//! windows with different handlers: GTK resolves `win.*` against the focused
//! window, so a single accelerator detaches from the main window and attaches
//! from a detached one.
//!
//! Every closure holds `Weak` handles to the notebook, the registry, and the
//! main window, so nothing registered here can keep a session alive past its
//! teardown.
//!
//! The free helpers below are `pub` rather than `pub(crate)` even though this
//! module is private: `clippy::redundant_pub_crate` is part of the nursery set
//! this crate enables and it rejects `pub(crate)` on an item in a private
//! module. `MainWindow::setup_detach_actions` can be `pub(crate)` because it is
//! a method on a type that is public elsewhere.

use std::rc::Weak;

use gtk4::gdk;
use rustconn_core::DetachVerdict;

use super::group_broadcast::{
    GROUP_BROADCAST_CONFIRM_THRESHOLD, GroupBroadcast, broadcast_needs_confirmation,
    confirm_large_group_broadcast, production_session_count, wire_group_broadcast_for_session,
};
use super::*;
use crate::detached_window::{DetachedSessionWindow, DetachedWindowParams, DetachedWindowRegistry};
use crate::i18n::i18n;
use crate::session_group_window::SessionGroupWindow;
use crate::toast::ToastType;

/// Variant type of `win.detach-session-to-monitor`: session id plus monitor index.
const DETACH_TO_MONITOR_TYPE: &str = "(su)";

/// Weak handles the detach and attach helpers need.
///
/// The toast overlay is held strongly: it is a plain widget wrapper that owns
/// nothing pointing back here, so it cannot form a cycle.
#[derive(Clone)]
struct DetachHandles {
    notebook: Weak<TerminalNotebook>,
    registry: Weak<DetachedWindowRegistry>,
    main_window: glib::WeakRef<adw::ApplicationWindow>,
    toasts: SharedToastOverlay,
    /// Split layouts, to hide a moved split's pane controls (see
    /// [`set_split_controls`]).
    bridges: Weak<RefCell<std::collections::HashMap<Uuid, Rc<crate::split_view::SplitViewBridge>>>>,
    state: Weak<RefCell<crate::state::AppState>>,
}

/// The upgraded counterparts of [`DetachHandles`].
struct DetachTargets {
    notebook: Rc<TerminalNotebook>,
    registry: Rc<DetachedWindowRegistry>,
    main_window: adw::ApplicationWindow,
}

impl DetachHandles {
    /// Upgrades every handle, or reports `None` once any of them is gone.
    fn upgrade(&self) -> Option<DetachTargets> {
        Some(DetachTargets {
            notebook: self.notebook.upgrade()?,
            registry: self.registry.upgrade()?,
            main_window: self.main_window.upgrade()?,
        })
    }
}

/// Returns the translated explanation for a verdict that blocks a detach.
///
/// Mirrors `DetachVerdict::reason_key()` one-to-one — `detach-already-detached`,
/// `detach-external-viewer`, `detach-split-owner`, `detach-split-guest` — while
/// `detach-allowed` stays unexplained, because nothing is shown for it. Matched
/// on the enum so a future verdict cannot silently fall into a generic message.
/// Sentence case, per the project rules for explanations.
fn verdict_explanation(verdict: DetachVerdict) -> Option<String> {
    match verdict {
        DetachVerdict::Allowed => None,
        DetachVerdict::AlreadyDetached => Some(i18n("This session already has its own window.")),
        DetachVerdict::ExternalViewer => Some(i18n(
            "This session is displayed by a separate viewer, which already runs in its own window.",
        )),
        DetachVerdict::SplitOwner => Some(i18n(
            "Remove the split layout from this tab before moving the session to its own window.",
        )),
        DetachVerdict::SplitGuest => Some(i18n(
            "This session is displayed in a split layout. Return it to its own tab first.",
        )),
    }
}

/// Hides the pane buttons of the split a session owns while it lives in a group
/// window, and gives them back, as the settings say, when it returns.
///
/// The buttons and the pane menu run `win.*` actions that exist only on the main
/// window and resolve their split from its selected tab, so in another window
/// they would do nothing. shortcut: panes are edited after the split is moved
/// back; per-window pane actions would be the upgrade.
fn set_split_controls(handles: &DetachHandles, owner: Uuid, in_group_window: bool) {
    let Some(bridges) = handles.bridges.upgrade() else {
        return;
    };
    let Some(bridge) = bridges
        .borrow()
        .get(&owner)
        .filter(|bridge| bridge.is_owned_by(owner))
        .cloned()
    else {
        return;
    };
    let hidden = in_group_window
        || handles.state.upgrade().is_some_and(|state| {
            state
                .try_borrow()
                .is_ok_and(|s| s.settings().ui.hide_split_pane_hover_controls)
        });
    bridge.set_hide_hover_controls(hidden);
}

/// Parses a session id from an action parameter.
fn session_id_from(text: &str) -> Option<Uuid> {
    match Uuid::parse_str(text) {
        Ok(session_id) => Some(session_id),
        Err(error) => {
            tracing::warn!(%error, text, "detach action received an invalid session id");
            None
        }
    }
}

/// Returns the monitor at `index` in the default display's monitor list.
///
/// A monitor that disappeared between building the menu and activating it
/// yields `None`, and the caller falls back to a normal window.
fn monitor_at(index: u32) -> Option<gdk::Monitor> {
    let monitor = gdk::Display::default()?
        .monitors()
        .item(index)
        .and_downcast::<gdk::Monitor>();
    if monitor.is_none() {
        tracing::debug!(index, "requested monitor is no longer connected");
    }
    monitor
}

/// Captures a monitor identity that survives display-list reordering.
fn monitor_preference(index: u32) -> crate::terminal::DetachMonitor {
    let monitor = monitor_at(index);
    crate::terminal::DetachMonitor::from_monitor(index, monitor.as_ref())
}

/// Resolves a saved monitor by stable identity, using its index only when no
/// identity was available from the display backend.
fn monitor_for_preference(preference: &crate::terminal::DetachMonitor) -> Option<gdk::Monitor> {
    if !preference.has_identity() {
        return monitor_at(preference.index);
    }

    let monitors = gdk::Display::default()?.monitors();
    for index in 0..monitors.n_items() {
        let Some(monitor) = monitors.item(index).and_downcast::<gdk::Monitor>() else {
            continue;
        };
        let connector = monitor.connector();
        let manufacturer = monitor.manufacturer();
        let model = monitor.model();
        if preference.matches_identity(
            connector.as_ref().map(|value| value.as_str()),
            manufacturer.as_ref().map(|value| value.as_str()),
            model.as_ref().map(|value| value.as_str()),
        ) {
            return Some(monitor);
        }
    }

    tracing::debug!(
        connector = ?preference.connector,
        manufacturer = ?preference.manufacturer,
        model = ?preference.model,
        "preferred monitor is no longer connected"
    );
    None
}

/// Returns the window hosting a session, when that session is detached.
///
/// Session-scoped feedback belongs on the window the user is looking at, so
/// anything addressed to a session asks here first and falls back to the main
/// window. The window is cloned out of the registry, so no
/// borrow is held while it is used.
pub fn detached_host_window(session_id: Uuid) -> Option<adw::ApplicationWindow> {
    crate::window::detached_window_registry()?.host_window(session_id)
}

/// Renames every open session of a connection, in tabs and in detached windows.
///
/// A rename used to reach only the sidebar: an open tab kept the old name in its
/// title and tooltip, and a detached window kept it in its own title bar. Called
/// from the rename dialog once the new name is stored (issue #236).
pub fn rename_open_sessions(notebook: &SharedNotebook, connection_id: Uuid, new_name: &str) {
    let renamed = notebook.rename_connection_sessions(connection_id, new_name);
    // Only the relabelled sessions are retitled, each from its own metadata:
    // a custom label stays, and the Host format names each session's own
    // host (issue #597).
    let retitled = crate::window::detached_window_registry().map_or(0, |registry| {
        registry.retitle_sessions(&|session| notebook.renamed_session_tab_name(session, &renamed))
    });
    if !renamed.is_empty() || retitled > 0 {
        tracing::debug!(
            connection = %connection_id,
            sessions = renamed.len(),
            windows = retitled,
            "connection rename applied to open sessions"
        );
    }
}

/// Keeps the tab of a split that moved to its own window named after the
/// focused pane, as the main window's tab is. A split still in the main window
/// is retitled by the notebook, so only a hosted owner is handled here.
pub fn retitle_split_window(
    notebook: &SharedNotebook,
    source: &crate::split_view::SplitTitleSource,
) {
    if !source.is_split {
        return;
    }
    let Some(group) = crate::window::detached_window_registry()
        .and_then(|registry| registry.group_of(source.owner))
    else {
        return;
    };
    let target = crate::terminal::title_session(source.owner, source.focused, &source.displayed);
    if let Some(name) = notebook.shown_session_name(target) {
        group.set_session_title(source.owner, &name);
    }
}

/// The action that re-applies the tab title format to every open session.
const RETITLE_TABS_ACTION: &str = "retitle-tabs";

/// Registers `win.retitle-tabs` on the main window (issue #597).
///
/// Every sidebar rebuild — a folder renamed or moved, a connection moved or
/// edited, a sync — activates it ([`request_tab_retitle`]), and so does a
/// Settings save. The work runs once on the next idle, after the caller has
/// released the state it may hold for writing, and goes through
/// [`retitle_open_tabs`].
pub(super) fn setup_retitle_action(window: &adw::ApplicationWindow, notebook: &SharedNotebook) {
    let action = gio::SimpleAction::new(RETITLE_TABS_ACTION, None);
    let notebook = Rc::downgrade(notebook);
    let pending = Rc::new(std::cell::Cell::new(false));
    action.connect_activate(move |_, _| {
        if pending.replace(true) {
            return;
        }
        let notebook = notebook.clone();
        let pending = Rc::clone(&pending);
        glib::idle_add_local_once(move || {
            pending.set(false);
            if let Some(notebook) = notebook.upgrade() {
                retitle_open_tabs(&notebook);
            }
        });
    });
    window.add_action(&action);
}

/// Asks the main window to retitle every open session on the next idle.
/// A no-op for a widget outside the main window.
pub(crate) fn request_tab_retitle(widget: &impl IsA<gtk4::Widget>) {
    if let Err(e) = widget.activate_action(&format!("win.{RETITLE_TABS_ACTION}"), None) {
        tracing::debug!(error = %e, "tab retitle not available here");
    }
}

/// Re-applies the tab title format to every open session: the main window's
/// tabs, the detached windows and the group windows' tabs (issue #597).
///
/// The one function a change of the setting and a renamed or moved folder go
/// through, so every placement shows the same name. A group-window tab
/// hosting a split names its focused pane, as in the main window.
pub fn retitle_open_tabs(notebook: &SharedNotebook) {
    notebook.retitle_all_sessions();
    if let Some(registry) = crate::window::detached_window_registry() {
        registry.retitle_sessions(&|session| notebook.session_tab_name(session));
    }
}

/// Shows a high-priority error toast inside a detached window.
fn show_error_in_window(window: &DetachedSessionWindow, message: &str) {
    let toast = crate::toast::plain_toast(message);
    toast.set_priority(adw::ToastPriority::High);
    window.toast_overlay().add_toast(toast);
}

/// Moves a session out of its tab into a new detached window.
///
/// A rejected verdict is explained as a toast and changes nothing. Every other
/// failure leaves the session in its tab, because `take_session_content` rolls
/// itself back.
fn detach_session(
    handles: &DetachHandles,
    session_id: Uuid,
    presentation: crate::terminal::DetachPresentation,
) -> bool {
    let Some(targets) = handles.upgrade() else {
        return false;
    };

    let verdict = targets.notebook.detach_verdict(session_id);
    if let Some(explanation) = verdict_explanation(verdict) {
        tracing::info!(
            session = %session_id,
            reason = verdict.reason_key(),
            "detach rejected"
        );
        handles
            .toasts
            .show_toast_with_type(&explanation, ToastType::Warning);
        return false;
    }

    let Some(info) = targets.notebook.get_session_info(session_id) else {
        tracing::warn!(session = %session_id, "detach failed: no session metadata");
        handles
            .toasts
            .show_error(&i18n("Could not move the session to its own window."));
        return false;
    };
    let Some(app) = targets
        .main_window
        .application()
        .and_downcast::<adw::Application>()
    else {
        tracing::warn!(session = %session_id, "detach failed: no application on the main window");
        handles
            .toasts
            .show_error(&i18n("Could not move the session to its own window."));
        return false;
    };

    let Some(content) = targets.notebook.take_session_content(session_id) else {
        handles
            .toasts
            .show_error(&i18n("Could not move the session to its own window."));
        return false;
    };

    // The window is named as the tab was, by the tab title format (issue #597).
    let title = targets
        .notebook
        .shown_session_name(session_id)
        .unwrap_or_else(|| info.name.clone());
    let params = DetachedWindowParams {
        session_id,
        connection_id: info.connection_id,
        title: &title,
        protocol: &info.protocol.to_uppercase(),
    };
    let detached = DetachedSessionWindow::new(&app, &params, &content);
    install_detached_window_actions(&detached, handles);
    wire_detached_window_callbacks(&detached, handles);

    if presentation.fullscreen {
        if let Some(preference) = presentation.monitor {
            if let Some(monitor) = monitor_for_preference(&preference) {
                detached.present_fullscreen_on(&monitor, preference);
            } else {
                // Keep the identity so a later reconnect can target the same
                // display if it returns; do not silently use a reordered index.
                detached.present_fullscreen_preferred(preference);
            }
        } else {
            detached.present_fullscreen();
        }
    } else {
        detached.present();
    }
    targets.registry.insert(detached);

    targets.notebook.is_detached(session_id) && targets.registry.contains(session_id)
}

/// Moves a detached session back into a tab of the main window.
///
/// On failure the session keeps running in its detached window and the error is
/// reported there.
fn attach_session(handles: &DetachHandles, session_id: Uuid) {
    let Some(targets) = handles.upgrade() else {
        return;
    };
    if !targets.notebook.is_detached(session_id) {
        tracing::debug!(session = %session_id, "attach ignored: session is not detached");
        return;
    }

    // A split owner comes back with its layout and every pane.
    let split_content = targets
        .registry
        .group_of(session_id)
        .and_then(|group| group.session_content(session_id))
        .filter(|_| targets.notebook.split_members(session_id).len() >= 2);
    let attached = match &split_content {
        Some(content) => targets.notebook.attach_split(session_id, content),
        None => targets.notebook.attach_session(session_id),
    };
    if attached && split_content.is_some() {
        set_split_controls(handles, session_id, false);
    }
    if !attached {
        let message = i18n("Could not move the session back to the main window.");
        let shown = targets
            .registry
            .with_window(session_id, |window| {
                show_error_in_window(window, &message);
            })
            .is_some();
        if shown {
            return;
        }
        if let Some(group) = targets.registry.group_of(session_id) {
            let toast = crate::toast::plain_toast(&message);
            toast.set_priority(adw::ToastPriority::High);
            group.toast_overlay().add_toast(toast);
        } else {
            handles.toasts.show_error(&message);
        }
        return;
    }

    if let Some(window) = targets.registry.take(session_id) {
        // Marked first, so the close handler treats this as a move rather than
        // as the user ending the session.
        window.begin_attach();
        window.close();
    } else if let Some(group) = targets.registry.group_of(session_id) {
        // The session's content is back in a tab; only its empty page is left.
        group.remove_session(session_id);
    }
    targets.main_window.present();
}

/// Moves a freshly opened session into the tabbed window of its group.
///
/// Called on idle for every member of a cluster opened "in a new window", once
/// its tab exists. A session that cannot leave its tab — an external viewer
/// above all — simply stays in the main window; the rest of the cluster still
/// gathers in its own.
fn move_session_to_group_window(
    handles: &DetachHandles,
    group_id: Uuid,
    group_name: &str,
    session_id: Uuid,
) {
    let Some(targets) = handles.upgrade() else {
        return;
    };
    let Some(info) = targets.notebook.get_session_info(session_id) else {
        tracing::debug!(session = %session_id, "group window: session ended before it could move");
        return;
    };
    // A member left in the main window gets the `[cluster]` tab group an
    // ordinary cluster launch gives it, so it still reads as one of the cluster
    // and Close All in Group reaches it.
    let stay_in_main_window = |reason: &str| {
        tracing::info!(
            session = %session_id,
            reason,
            "session stays in the main window instead of its group window"
        );
        targets.notebook.set_tab_group(session_id, group_name);
    };
    let verdict = targets.notebook.detach_verdict(session_id);
    if !verdict.is_allowed() {
        stay_in_main_window(verdict.reason_key());
        return;
    }
    let Some(app) = targets
        .main_window
        .application()
        .and_downcast::<adw::Application>()
    else {
        tracing::warn!(session = %session_id, "group window: no application on the main window");
        stay_in_main_window("no application");
        return;
    };
    // Taken before the window is looked up or created, so a refusal never
    // leaves an empty window behind.
    let Some(content) = targets.notebook.take_session_content(session_id) else {
        stay_in_main_window("content could not be taken");
        return;
    };

    let group = targets.registry.group(group_id).unwrap_or_else(|| {
        let group = SessionGroupWindow::new(&app, group_name);
        wire_group_window(&group, group_id, handles);
        targets.registry.insert_group(group_id, Rc::clone(&group));
        group
    });
    let title = targets
        .notebook
        .shown_session_name(session_id)
        .unwrap_or_else(|| info.name.clone());
    group.add_session(
        session_id,
        &title,
        &info.protocol,
        &targets.notebook.connection_icon_for(info.connection_id),
        &content,
    );
    rederive_group_eye(&targets.notebook, &group, session_id);
    group.present();
}

/// Re-applies the View Only eye, and the offline mark that outranks it, to a
/// tab that just moved into a group window.
///
/// A moved tab is a new page whose indicator starts empty, and the group
/// window keeps no state for a session that is not one of its tabs. The
/// notebook's state sets are the source of truth its own tabs re-derive from,
/// so this window's tab reads the same, even for a session that moved while
/// it was offline.
fn rederive_group_eye(
    notebook: &TerminalNotebook,
    group: &Rc<SessionGroupWindow>,
    session_id: Uuid,
) {
    group.set_session_disconnected(session_id, notebook.is_session_disconnected(session_id));
    group.set_session_view_only(session_id, notebook.is_view_only_session(session_id));
}

/// How long a window opened for a dropped tab may stay empty before it closes.
///
/// The tab reaches it two idles after the drop; a window still empty after this
/// belongs to a drop that was refused (a split tab, an external viewer) or that
/// libadwaita cancelled.
const EMPTY_TAB_WINDOW_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Opens a tabbed window of no particular group for a tab dropped outside every
/// window, and returns its tab view for libadwaita to drop the tab on.
fn open_tab_window(handles: &DetachHandles) -> Option<adw::TabView> {
    let targets = handles.upgrade()?;
    let app = targets
        .main_window
        .application()
        .and_downcast::<adw::Application>()?;
    let group_id = Uuid::new_v4();
    let group = SessionGroupWindow::new(&app, "");
    wire_group_window(&group, group_id, handles);
    targets.registry.insert_group(group_id, Rc::clone(&group));
    group.present();
    tracing::info!(%group_id, "window opened for a tab dropped outside every window");

    let weak = Rc::downgrade(&group);
    glib::timeout_add_local_once(EMPTY_TAB_WINDOW_GRACE, move || {
        if let Some(group) = weak.upgrade()
            && group.is_empty()
            && !group.is_closing()
        {
            tracing::debug!("closing the window of a tab drop that did not arrive");
            group.close();
        }
    });
    Some(group.tab_view().clone())
}

/// Moves the session of a dragged tab to the window it was dropped on.
///
/// Runs once the tab is back in its own view (see
/// `crate::terminal::set_drop_handler`), so the session is found through the
/// ordinary bookkeeping and moved through the ordinary paths: out of the main
/// window as *Move to New Window* takes it, back as *Move Tab to Main Window*
/// brings it. `position` is where it was dropped in the target tab bar.
fn handle_tab_drop(
    handles: &DetachHandles,
    page: &adw::TabPage,
    target: &adw::TabView,
    position: i32,
) {
    let Some(targets) = handles.upgrade() else {
        return;
    };
    let target_group = targets.registry.group_for_view(target);
    let to_main = target == targets.notebook.tab_view();

    if let Some((source, session_id)) = targets.registry.group_hosting_page(page) {
        if to_main {
            tracing::info!(session = %session_id, "tab dragged to the main window");
            attach_session(handles, session_id);
            let page = targets
                .notebook
                .sessions_map()
                .borrow()
                .get(&session_id)
                .cloned();
            if let Some(page) = page {
                let view = targets.notebook.tab_view();
                let position = crate::terminal::clamp_drop_position(
                    position,
                    view.n_pinned_pages(),
                    view.n_pages() - 1,
                );
                view.reorder_page(&page, position);
            }
        } else if let Some(group) = &target_group
            && !Rc::ptr_eq(group, &source)
        {
            move_between_group_windows(handles, &targets, &source, group, session_id, position);
        }
    } else if let Some(group) = &target_group {
        let session_id = targets
            .notebook
            .sessions_map()
            .borrow()
            .iter()
            .find_map(|(sid, p)| (p == page).then_some(*sid));
        if let Some(session_id) = session_id {
            move_main_tab_to_group_window(handles, &targets, session_id, group, position);
        }
    }

    // A window opened for this drop that ended up with nothing in it.
    if let Some(group) = target_group
        && group.is_empty()
        && !group.is_closing()
    {
        group.close();
    }
}

/// Moves a session out of its main-window tab into a group window's tab bar.
///
/// A session that cannot leave its tab is explained as *Move to New Window*
/// explains it, and stays.
fn move_main_tab_to_group_window(
    handles: &DetachHandles,
    targets: &DetachTargets,
    session_id: Uuid,
    group: &Rc<SessionGroupWindow>,
    position: i32,
) {
    let verdict = targets.notebook.detach_verdict(session_id);
    // A split owner takes its whole split along, with every pane's session.
    let whole_split = verdict == DetachVerdict::SplitOwner
        && targets.notebook.split_members(session_id).len() >= 2;
    if !whole_split && let Some(explanation) = verdict_explanation(verdict) {
        tracing::info!(
            session = %session_id,
            reason = verdict.reason_key(),
            "tab drop to another window rejected"
        );
        handles
            .toasts
            .show_toast_with_type(&explanation, ToastType::Warning);
        return;
    }
    let Some(info) = targets.notebook.get_session_info(session_id) else {
        return;
    };
    // The tab's own title: for a split it names the focused pane.
    let title = targets
        .notebook
        .sessions_map()
        .borrow()
        .get(&session_id)
        .map(|page| page.title().to_string())
        .filter(|title| whole_split && !title.is_empty())
        .or_else(|| targets.notebook.shown_session_name(session_id))
        .unwrap_or_else(|| info.name.clone());
    let content = if whole_split {
        targets.notebook.take_split_content(session_id)
    } else {
        targets.notebook.take_session_content(session_id)
    };
    let Some(content) = content else {
        handles
            .toasts
            .show_error(&i18n("Could not move the session to its own window."));
        return;
    };
    if whole_split {
        set_split_controls(handles, session_id, true);
    }
    group.stop_broadcast();
    group.add_session(
        session_id,
        &title,
        &info.protocol,
        &targets.notebook.connection_icon_for(info.connection_id),
        &content,
    );
    rederive_group_eye(&targets.notebook, &group, session_id);
    group.place_session(session_id, position);
    group.present();
    tracing::info!(session = %session_id, whole_split, "tab dragged into another window");
}

/// The title of a tab moved between windows: the focused pane's name, else the
/// session's own.
fn moved_tab_title(focused_name: Option<String>, session_name: &str) -> String {
    focused_name
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| session_name.to_string())
}

/// Moves a session's tab from one group window to another, keeping the session.
///
/// The session stays detached throughout; only the window showing its content
/// box changes, so nothing is reconnected or rebuilt.
fn move_between_group_windows(
    handles: &DetachHandles,
    targets: &DetachTargets,
    source: &Rc<SessionGroupWindow>,
    group: &Rc<SessionGroupWindow>,
    session_id: Uuid,
    position: i32,
) {
    let (Some(content), Some(info)) = (
        source.session_content(session_id),
        targets.notebook.get_session_info(session_id),
    ) else {
        return;
    };
    // A moved split keeps naming its focused pane, as it did in the source
    // window (`retitle_split_window`); the next focus change would be too late.
    let focused_name = super::theme_actions::focused_pane(&handles.bridges, session_id)
        .and_then(|pane| targets.notebook.shown_session_name(pane));
    let own_name = targets
        .notebook
        .shown_session_name(session_id)
        .unwrap_or_else(|| info.name.clone());
    let title = moved_tab_title(focused_name, &own_name);
    // Drops the page only: the session is marked as leaving, so not ended. A
    // source window left empty closes itself, as after any last tab leaves.
    source.remove_session(session_id);
    if content.parent().is_some() {
        content.unparent();
    }
    group.stop_broadcast();
    group.add_session(
        session_id,
        &title,
        &info.protocol,
        &targets.notebook.connection_icon_for(info.connection_id),
        &content,
    );
    rederive_group_eye(&targets.notebook, &group, session_id);
    group.place_session(session_id, position);
    group.present();
    tracing::info!(session = %session_id, "tab dragged between two windows");
}

/// Wires the callbacks and the window actions of a fresh group window.
///
/// The closures hold the window weakly: the registry owns the only strong
/// reference, so dropping its entry releases the window.
fn wire_group_window(group: &Rc<SessionGroupWindow>, group_id: Uuid, handles: &DetachHandles) {
    // A tab may be released anywhere on this window to move into it.
    crate::terminal::accept_tab_drops(group.window(), group.tab_view());
    let handles_attach = handles.clone();
    group.set_on_attach(move |session_id| attach_session(&handles_attach, session_id));

    // Closing a tab, or the window, ends the session exactly as closing its tab
    // in the main window would.
    let notebook = handles.notebook.clone();
    group.set_on_close(move |session_id| {
        if let Some(notebook) = notebook.upgrade() {
            // A moved split ends with every session it shows. Asked before the
            // owner closes, because closing it gives the guests their tabs back.
            let guests: Vec<Uuid> = notebook
                .split_members(session_id)
                .into_iter()
                .filter(|id| *id != session_id)
                .collect();
            notebook.close_session(session_id);
            for guest in guests {
                notebook.close_session(guest);
            }
        }
    });

    // A connected session asks before its tab or window closes, by the same
    // rule and setting as a main-window tab (issue #505), read live.
    let notebook_asks = handles.notebook.clone();
    group.set_close_would_ask(move |session_id| {
        notebook_asks
            .upgrade()
            .and_then(|notebook| notebook.close_ask(session_id))
    });

    let notebook_weight = handles.notebook.clone();
    group.set_session_weight(move |session_id| {
        notebook_weight
            .upgrade()
            .map_or(1, |notebook| notebook.split_members(session_id).len())
    });

    wire_group_window_broadcast(group, &handles.notebook);

    // Forgotten when the window closes, on idle so the entry is not dropped
    // from inside the window's own close handler. `destroy` is too late for
    // this: it fires when the last reference goes, and the registry holds one.
    let registry = handles.registry.clone();
    group.window().connect_close_request(move |window| {
        let registry = registry.clone();
        let window = window.clone();
        glib::idle_add_local_once(move || {
            if let Some(registry) = registry.upgrade() {
                registry.forget_group(group_id, &window);
            }
        });
        glib::Propagation::Proceed
    });

    let window = group.window().clone();
    let add = |name: &str, run: Box<dyn Fn(&SessionGroupWindow)>| {
        let action = gio::SimpleAction::new(name, None);
        let group = Rc::downgrade(group);
        action.connect_activate(move |_, _| {
            if let Some(group) = group.upgrade() {
                run(&group);
            }
        });
        window.add_action(&action);
    };

    add("next-tab", Box::new(|group| group.select_adjacent(true)));
    add("prev-tab", Box::new(|group| group.select_adjacent(false)));
    // Ctrl+W ends the selected tab's session — or, while a dialog is open in
    // the window, closes just the dialog.
    add(
        "close-tab",
        Box::new(|group| {
            if !super::terminal_actions::close_visible_dialog(group.window()) {
                group.close_selected();
            }
        }),
    );
    // Same accelerator as detach in the main window, opposite direction.
    let handles_toggle = handles.clone();
    add(
        "toggle-detach",
        Box::new(move |group| {
            if let Some(session_id) = group.selected_session() {
                attach_session(&handles_toggle, session_id);
            }
        }),
    );
    let notebook_copy = handles.notebook.clone();
    add(
        "copy",
        Box::new(move |group| {
            if super::terminal_actions::clipboard_to_focused_text(group.window(), false) {
                return;
            }
            if let Some(notebook) = notebook_copy.upgrade()
                && let Some(session_id) = group.selected_session()
                && let Some(terminal) = notebook.get_terminal(session_id)
                && let Some(text) = terminal.text_selected(vte4::Format::Text)
            {
                terminal.display().clipboard().set_text(&text);
            }
        }),
    );
    let notebook_paste = handles.notebook.clone();
    add(
        "paste",
        Box::new(move |group| {
            if super::terminal_actions::clipboard_to_focused_text(group.window(), true) {
                return;
            }
            if let Some(notebook) = notebook_paste.upgrade()
                && let Some(session_id) = group.selected_session()
                && let Some(terminal) = notebook.get_terminal(session_id)
            {
                crate::terminal::safe_paste::paste_into_terminal(&terminal);
            }
        }),
    );
    let notebook_search = handles.notebook.clone();
    add(
        "terminal-search",
        Box::new(move |group| {
            if let Some(notebook) = notebook_search.upgrade()
                && let Some(session_id) = group.selected_session()
                && let Some(terminal) = notebook.get_terminal(session_id)
            {
                crate::dialogs::TerminalSearchBar::show(&terminal);
            }
        }),
    );
    add(
        "toggle-fullscreen",
        Box::new(|group| {
            let window = group.window();
            if window.is_fullscreen() {
                window.unfullscreen();
            } else {
                window.fullscreen();
            }
        }),
    );
    install_passthrough_action(&window, handles);
    // The tab view's own shortcuts (Ctrl+Tab, Alt+digit) are not accelerators.
    let tab_view = group.tab_view().downgrade();
    follow_passthrough(&window, handles, move |passthrough| {
        if let Some(tab_view) = tab_view.upgrade() {
            tab_view.set_shortcuts(crate::terminal::tab_view_shortcuts_for_passthrough(
                passthrough,
            ));
        }
    });
    // Settings are application-wide and their dialog lives on the main window.
    let main_window = handles.main_window.clone();
    add(
        "settings",
        Box::new(move |_| {
            if let Some(main_window) = main_window.upgrade() {
                main_window.present();
                let _ = WidgetExt::activate_action(&main_window, "win.settings", None);
            }
        }),
    );
    install_group_window_tab_menu(group, handles);
    // Copy Address and the Connection Details button follow this window's
    // selected tab; the Copy submenu the tab menu shows targets the
    // right-clicked tab's own connection. All of them toast here.
    let group_connection = Rc::downgrade(group);
    let notebook_for_copy = handles.notebook.clone();
    let active_connection: Rc<dyn Fn() -> Option<Uuid>> = Rc::new(move || {
        let session = group_connection.upgrade()?.selected_session()?;
        notebook_for_copy
            .upgrade()?
            .get_session_info(session)
            .map(|info| info.connection_id)
    });
    super::copy_field_actions::install_copy_actions(
        group.window(),
        handles.state.clone(),
        Rc::new(crate::toast::ToastOverlay::from_overlay(
            group.toast_overlay().clone(),
        )),
        Rc::clone(&active_connection),
    );
    group
        .tab_bar()
        .set_end_action_widget(Some(&super::connection_details::details_button(
            handles.state.clone(),
            active_connection,
        )));
    // The theme picker acts on this window's selected tab, and by name only on
    // a tab this window hosts.
    let group_active = Rc::downgrade(group);
    let group_hosts = Rc::downgrade(group);
    super::theme_actions::install_picker_actions(
        group.window(),
        &picker_source(handles),
        move || group_active.upgrade()?.selected_session(),
        move |session| {
            group_hosts
                .upgrade()
                .is_some_and(|group| group.sessions().contains(&session))
        },
    );
}

/// Gives a group window the right-click menu of its tabs (issue #460).
///
/// The menu is the short form of the main window's (`TerminalNotebook::
/// install_hosted_tab_menu`). Its `tab.*` actions are installed there; the
/// `win.*` ones it names are registered here, each scoped to the sessions this
/// window shows, so a stray target cannot act on a terminal in another window.
fn install_group_window_tab_menu(group: &Rc<SessionGroupWindow>, handles: &DetachHandles) {
    if let Some(notebook) = handles.notebook.upgrade() {
        let for_page = Rc::downgrade(group);
        let for_title = Rc::downgrade(group);
        let notebook_for_title = handles.notebook.clone();
        notebook.install_hosted_tab_menu(
            group.tab_view(),
            group.window(),
            crate::terminal::HostedTabs {
                session_of_page: Rc::new(move |page| for_page.upgrade()?.session_for_page(page)),
                retitle: Rc::new(move |session, label| {
                    if let Some(group) = for_title.upgrade() {
                        group.set_session_title(session, label);
                        // The eye lives on the tab's indicator, which a relabel
                        // leaves alone; it is re-derived here from the state set
                        // the notebook reads, as after a move, so this tab
                        // cannot drift from it.
                        if let Some(notebook) = notebook_for_title.upgrade() {
                            group.set_session_view_only(
                                session,
                                notebook.is_view_only_session(session),
                            );
                        }
                    }
                }),
            },
        );
    }
    let hosts = {
        let group = Rc::downgrade(group);
        move |session: Uuid| {
            group
                .upgrade()
                .is_some_and(|group| group.sessions().contains(&session))
        }
    };
    super::script_actions::setup_hosted_script_actions(
        group.window(),
        handles.notebook.clone(),
        handles.bridges.clone(),
        hosts.clone(),
    );
    super::network_tools::setup_hosted_share_actions(
        group.window(),
        handles.notebook.clone(),
        hosts,
    );
    let _ = forward_to_main_window(group.window(), handles, "duplicate-session");
}

/// Registers on a detached window an action that runs the main window's one of
/// the same name, with the same target.
///
/// The main window is raised first: it may be behind this one or hidden in the
/// tray, and it shows what the action asks.
fn forward_to_main_window(
    window: &adw::ApplicationWindow,
    handles: &DetachHandles,
    name: &str,
) -> Option<gio::SimpleAction> {
    let Some(action) = handles
        .main_window
        .upgrade()
        .and_then(|main_window| main_window.lookup_action(name))
    else {
        tracing::error!(name, "main window has no such action to forward to");
        // Not a silent entry: say so when it is used. The target type is the
        // string of `duplicate-session`, the only action forwarded.
        let unavailable = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let window_weak = window.downgrade();
        unavailable.connect_activate(move |_, _| {
            if let Some(window) = window_weak.upgrade() {
                crate::toast::show_toast_on_window(
                    &window,
                    &i18n("This action is not available right now"),
                    ToastType::Error,
                );
            }
        });
        window.add_action(&unavailable);
        return None;
    };
    let forward = gio::SimpleAction::new(name, action.parameter_type().as_deref());
    let main_window = handles.main_window.clone();
    forward.connect_activate(move |_, target| {
        if let Some(main_window) = main_window.upgrade() {
            main_window.present();
            action.activate(target);
        }
    });
    window.add_action(&forward);
    Some(forward)
}

/// Where a duplicate's tab goes in a tabbed window: right after its source, or
/// at the end when the source is not found there (`place_session` clamps it).
fn duplicate_position(source_position: Option<i32>) -> i32 {
    source_position.map_or(i32::MAX, |position| position + 1)
}

/// Puts a duplicated session where the one it was duplicated from is shown.
///
/// The session starts in the main window, as every session does, and moves once
/// it exists: next to its source in a tabbed window, or into a window of its own
/// when the source has one. A source in the main window needs nothing.
///
/// An SFTP connection never reaches the observer: its start opens the file
/// manager directly (`handle_sftp_connect` takes no observer), so its duplicate
/// stays in the main window, as the user guide says.
fn duplicate_observer(
    handles: &DetachHandles,
    source: Uuid,
) -> Option<super::types::SessionStartObserver> {
    let registry = handles.registry.upgrade()?;
    let group = registry.group_of(source).map(|group| Rc::downgrade(&group));
    if group.is_none() && !registry.contains(source) {
        return None;
    }
    let handles = handles.clone();
    Some(super::types::SessionStartObserver::new(move |session_id| {
        // On idle: the observer may run from inside the tab's own creation.
        glib::idle_add_local_once(move || {
            let Some(group) = group else {
                let _ = detach_session(
                    &handles,
                    session_id,
                    crate::terminal::DetachPresentation::default(),
                );
                return;
            };
            // The window may have been closed while the connection started.
            if let Some(targets) = handles.upgrade()
                && let Some(group) = group.upgrade().filter(|group| !group.is_closing())
            {
                let position = duplicate_position(group.position_of(source));
                move_main_tab_to_group_window(&handles, &targets, session_id, &group, position);
            }
        });
    }))
}

/// The theme picker's view of the notebook, the split layouts and the state.
fn picker_source(handles: &DetachHandles) -> super::theme_actions::PickerSource {
    super::theme_actions::PickerSource {
        notebook: handles.notebook.clone(),
        bridges: handles.bridges.clone(),
        state: handles.state.clone(),
    }
}

/// Gives a group window its own broadcast to every terminal tab it hosts
/// (issue #436).
///
/// The set is every terminal-backed tab of the window, kept in step as tabs
/// arrive and leave: a cluster opened in its own window is already the group
/// the user wants to type into, so nothing is opted in tab by tab. It is a
/// [`GroupBroadcast`] of its own, separate from the main window's, so two
/// cluster windows broadcast independently. It is off until the user turns it
/// on, and more than [`GROUP_BROADCAST_CONFIRM_THRESHOLD`] tabs ask first.
///
/// A tab that leaves is removed, not forgotten: its `commit` handler stays
/// connected, and keeping it in the wired record means a return can never
/// connect a second handler that would mirror every keystroke twice.
fn wire_group_window_broadcast(group: &Rc<SessionGroupWindow>, notebook: &Weak<TerminalNotebook>) {
    let broadcast = GroupBroadcast::new();
    let broadcast_probe = broadcast.clone();

    let refresh = {
        let group = Rc::downgrade(group);
        let broadcast = broadcast.clone();
        let notebook = notebook.clone();
        move || {
            let (Some(group), Some(notebook)) = (group.upgrade(), notebook.upgrade()) else {
                return;
            };
            let hosted: std::collections::HashSet<Uuid> = group
                .sessions()
                .into_iter()
                .filter(|sid| notebook.get_terminal(*sid).is_some())
                .collect();
            group.retain_excluded(&hosted);
            // A tile the user unticked stays out until it is ticked again.
            let excluded = group.excluded_sessions();
            for sid in broadcast.members() {
                if !hosted.contains(&sid) || excluded.contains(&sid) {
                    broadcast.remove(sid);
                }
            }
            for &sid in hosted.iter().filter(|sid| !excluded.contains(sid)) {
                if broadcast.add(sid) {
                    wire_group_broadcast_for_session(&broadcast, &notebook, sid);
                }
            }
            // The toggle is offered while two tabs are here, even when
            // unticked tiles leave fewer than two to mirror to.
            group.show_broadcast(
                hosted.len() >= 2,
                broadcast.is_active(),
                broadcast.member_count(),
            );
        }
    };
    let refresh = Rc::new(refresh);
    {
        let refresh = Rc::clone(&refresh);
        group.set_on_members_changed(move || refresh());
    }

    let apply = {
        let group = Rc::downgrade(group);
        let broadcast = broadcast.clone();
        Rc::new(move |wanted: bool| {
            let Some(group) = group.upgrade() else {
                return;
            };
            let count = broadcast.member_count();
            let active = wanted && count >= 2;
            let was_active = broadcast.is_active();
            broadcast.set_active(active);
            group.show_broadcast(group.sessions().len() >= 2, active, count);
            tracing::info!(active, sessions = count, "group window broadcast toggled");
            if was_active && !active {
                group
                    .toast_overlay()
                    .add_toast(crate::toast::plain_toast(&i18n(
                        "Tab Broadcast disabled — keystrokes go to the focused tab only",
                    )));
            }
        })
    };

    // A tile's **Broadcast** check puts that tab in or out of the set. Taking
    // out so many that fewer than two are left ends the broadcast, which the
    // user is told, as with Stop.
    {
        let group_weak = Rc::downgrade(group);
        let broadcast = broadcast.clone();
        let refresh = Rc::clone(&refresh);
        group.set_on_tile_broadcast(move |sid, included| {
            let was_active = broadcast.is_active();
            tracing::info!(session = %sid, included, "group window tile broadcast membership changed");
            refresh();
            if was_active
                && !broadcast.is_active()
                && let Some(group) = group_weak.upgrade()
            {
                group
                    .toast_overlay()
                    .add_toast(crate::toast::plain_toast(&i18n(
                        "Tab Broadcast disabled — keystrokes go to the focused tab only",
                    )));
            }
        });
    }

    let group_weak = Rc::downgrade(group);
    let notebook_for_request = notebook.clone();
    let request = Rc::new(move |wanted: bool| {
        let Some(group) = group_weak.upgrade() else {
            return;
        };
        let count = broadcast.member_count();
        let members = broadcast.members();
        let asks = notebook_for_request
            .upgrade()
            .is_some_and(|nb| broadcast_needs_confirmation(&nb, &members));
        if wanted && (count > GROUP_BROADCAST_CONFIRM_THRESHOLD || asks) {
            // The toggle stays off until the user agrees.
            group.show_broadcast(true, false, count);
            let apply = Rc::clone(&apply);
            let production = notebook_for_request
                .upgrade()
                .map_or(0, |nb| production_session_count(&nb, &members));
            confirm_large_group_broadcast(group.window(), count, production, move || apply(true));
            return;
        }
        apply(wanted);
        if wanted && count < 2 {
            // `apply` leaves the broadcast off; say why instead of ignoring the key.
            group
                .toast_overlay()
                .add_toast(crate::toast::plain_toast(&i18n(
                    "Tab Broadcast needs two or more terminal tabs",
                )));
        }
    });
    let request_toggle = Rc::clone(&request);
    group.set_on_broadcast_toggled(move |wanted| request_toggle(wanted));

    // Ctrl+Shift+A is bound application-wide to `win.toggle-group-broadcast`;
    // GTK resolves it against the focused window, so registering the same name
    // here makes the main window's shortcut drive this window's broadcast.
    let action = gio::SimpleAction::new("toggle-group-broadcast", None);
    let active_probe = broadcast_probe;
    action.connect_activate(move |_, _| request(!active_probe.is_active()));
    group.window().add_action(&action);
}

/// Drops the tab of a session that ended while shown in a group window.
///
/// On idle, like [`close_detached_window_later`], so a page is never closed
/// from inside a handler of its own tab view.
fn drop_group_tab_later(registry: &Weak<DetachedWindowRegistry>, session_id: Uuid) {
    let Some(group) = registry
        .upgrade()
        .and_then(|registry| registry.group_of(session_id))
    else {
        return;
    };
    glib::idle_add_local_once(move || {
        if group.remove_session(session_id) {
            tracing::debug!(session = %session_id, "group window tab dropped after session end");
        }
    });
}

/// Ends a detached session and closes its window.
///
/// `close_session` runs the standard tab-close teardown, so the window must not
/// run it a second time: it is marked as "closing without teardown" first.
fn close_detached_session(handles: &DetachHandles, session_id: Uuid) {
    let Some(targets) = handles.upgrade() else {
        return;
    };
    let window = targets.registry.take(session_id);
    targets.notebook.close_session(session_id);
    if let Some(window) = window {
        window.begin_attach();
        window.close();
    }
}

/// Drops a session's detached window on idle, without a second teardown.
///
/// Deferred to idle so a window is never closed from inside its own close
/// handler, and idempotent: whichever path reaches the registry first takes the
/// entry, the others find nothing. `begin_attach` marks the close as a move so
/// the window's close handler does not run `close_session` again.
fn close_detached_window_later(registry: &Weak<DetachedWindowRegistry>, session_id: Uuid) {
    // Most sessions that end live in a tab; scheduling an idle for each of them
    // would be work with nothing to do. Asking first also keeps the log quiet.
    if !registry
        .upgrade()
        .is_some_and(|registry| registry.contains(session_id))
    {
        return;
    }
    let registry = registry.clone();
    glib::idle_add_local_once(move || {
        if let Some(registry) = registry.upgrade()
            && let Some(window) = registry.take(session_id)
        {
            window.begin_attach();
            window.close();
            tracing::debug!(session = %session_id, "detached window dropped after session end");
        }
    });
}

/// Wires the attach button and the close handler of a fresh detached window.
fn wire_detached_window_callbacks(detached: &DetachedSessionWindow, handles: &DetachHandles) {
    let handles_attach = handles.clone();
    detached.set_on_attach(move |session_id| {
        attach_session(&handles_attach, session_id);
    });

    // A connected session asks before its window closes, by the same rule and
    // setting as a tab (issue #505), read live from the notebook.
    let notebook_asks = handles.notebook.clone();
    detached.set_close_would_ask(move |session_id| {
        notebook_asks
            .upgrade()
            .and_then(|notebook| notebook.close_ask(session_id))
    });

    // The user closing the window ends the session, exactly as closing its tab
    // would. The registry entry goes away on idle, so it is not removed from
    // inside the window's own close handler.
    let notebook = handles.notebook.clone();
    let registry = handles.registry.clone();
    detached.set_on_close(move |session_id| {
        if let Some(notebook) = notebook.upgrade() {
            notebook.close_session(session_id);
        }
        close_detached_window_later(&registry, session_id);
    });
}

/// Installs the session-scoped actions of a detached window.
///
/// Every handler targets `detached.session_id()`, so a shortcut pressed here
/// never reaches the main window's selected tab.
fn install_detached_window_actions(detached: &DetachedSessionWindow, handles: &DetachHandles) {
    let window = detached.window().clone();
    let session_id = detached.session_id();

    // Same accelerator as detach in the main window, opposite direction.
    let toggle_action = gio::SimpleAction::new("toggle-detach", None);
    let handles_toggle = handles.clone();
    toggle_action.connect_activate(move |_, _| {
        attach_session(&handles_toggle, session_id);
    });
    window.add_action(&toggle_action);

    // Scoped to this window's session: a parameter naming another session is
    // ignored, so a stray target cannot act on a different window.
    let attach_action = gio::SimpleAction::new("attach-session", Some(glib::VariantTy::STRING));
    let handles_attach = handles.clone();
    attach_action.connect_activate(move |_, param| {
        if let Some(requested) = param
            .and_then(glib::Variant::get::<String>)
            .as_deref()
            .and_then(session_id_from)
            && requested != session_id
        {
            tracing::debug!(
                session = %session_id,
                requested = %requested,
                "detached window ignored an attach request for another session"
            );
            return;
        }
        attach_session(&handles_attach, session_id);
    });
    window.add_action(&attach_action);

    let copy_action = gio::SimpleAction::new("copy", None);
    let notebook_copy = handles.notebook.clone();
    let window_copy = window.downgrade();
    copy_action.connect_activate(move |_, _| {
        if window_copy
            .upgrade()
            .is_some_and(|win| super::terminal_actions::clipboard_to_focused_text(&win, false))
        {
            return;
        }
        // Embedded viewers keep their own copy handling on the widget, which
        // travelled into this window with the session.
        if let Some(notebook) = notebook_copy.upgrade()
            && let Some(terminal) = notebook.get_terminal(session_id)
            && let Some(text) = terminal.text_selected(vte4::Format::Text)
        {
            terminal.display().clipboard().set_text(&text);
        }
    });
    window.add_action(&copy_action);

    // The same connection-level copy as the main window's tab menu, and its
    // Connection Details button: the fixed session's connection is the only
    // one this window can address.
    let connection_id = detached.connection_id();
    let active_connection: Rc<dyn Fn() -> Option<Uuid>> = Rc::new(move || Some(connection_id));
    super::copy_field_actions::install_copy_actions(
        &window,
        handles.state.clone(),
        Rc::new(crate::toast::ToastOverlay::from_overlay(
            detached.toast_overlay().clone(),
        )),
        Rc::clone(&active_connection),
    );
    detached.pack_header_end(&super::connection_details::details_button(
        handles.state.clone(),
        active_connection,
    ));

    let paste_action = gio::SimpleAction::new("paste", None);
    let notebook_paste = handles.notebook.clone();
    let window_paste = window.downgrade();
    paste_action.connect_activate(move |_, _| {
        if window_paste
            .upgrade()
            .is_some_and(|win| super::terminal_actions::clipboard_to_focused_text(&win, true))
        {
            return;
        }
        if let Some(notebook) = notebook_paste.upgrade()
            && let Some(terminal) = notebook.get_terminal(session_id)
        {
            crate::terminal::safe_paste::paste_into_terminal(&terminal);
        }
    });
    window.add_action(&paste_action);

    let search_action = gio::SimpleAction::new("terminal-search", None);
    let notebook_search = handles.notebook.clone();
    search_action.connect_activate(move |_, _| {
        if let Some(notebook) = notebook_search.upgrade()
            && let Some(terminal) = notebook.get_terminal(session_id)
        {
            crate::dialogs::TerminalSearchBar::show(&terminal);
        }
    });
    window.add_action(&search_action);

    // Ctrl+W in a detached window ends only this session — or, while a dialog
    // is open in the window, closes just the dialog.
    let close_action = gio::SimpleAction::new("close-tab", None);
    let handles_close = handles.clone();
    let window_close = window.downgrade();
    close_action.connect_activate(move |_, _| {
        if let Some(window) = window_close.upgrade()
            && super::terminal_actions::close_visible_dialog(&window)
        {
            return;
        }
        // A connected session asks first: the window's own close request holds
        // the close and asks, and the answer closes the window once.
        if let Some(targets) = handles_close.upgrade()
            && targets
                .registry
                .with_window(session_id, DetachedSessionWindow::close_would_ask)
                == Some(true)
        {
            targets
                .registry
                .with_window(session_id, DetachedSessionWindow::request_close);
            return;
        }
        close_detached_session(&handles_close, session_id);
    });
    window.add_action(&close_action);

    // Stateful, like the main window's, so the checkmark semantics stay
    // identical if the action is ever surfaced in a menu. The state follows the
    // window's `fullscreened` property rather than the action, mirroring
    // `window/navigation_actions.rs`: F11 runs this action, but the window
    // manager or `present_fullscreen_on` can also change full screen without
    // it, and the checkmark would otherwise go stale (#388).
    let fullscreen_action = gio::SimpleAction::new_stateful(
        "toggle-fullscreen",
        None,
        &window.is_fullscreen().to_variant(),
    );
    let window_fullscreen = window.downgrade();
    let presentation = detached.presentation_handle();
    fullscreen_action.connect_activate(move |_, _| {
        if let Some(window) = window_fullscreen.upgrade() {
            let is_fullscreen = window.is_fullscreen();
            if is_fullscreen {
                window.unfullscreen();
            } else {
                window.fullscreen();
            }
            *presentation.borrow_mut() = crate::terminal::DetachPresentation {
                fullscreen: !is_fullscreen,
                monitor: None,
            };
        }
    });
    {
        let action = fullscreen_action.clone();
        window.connect_fullscreened_notify(move |win| {
            action.set_state(&win.is_fullscreen().to_variant());
        });
    }
    window.add_action(&fullscreen_action);

    install_passthrough_action(&window, handles);

    // Ctrl+, and the menu's Settings… open Settings, which are application-wide
    // and whose dialog lives on the main window: raise the main window (it may
    // be behind this one, or hidden in the tray) and run its action there.
    let settings_action = gio::SimpleAction::new("settings", None);
    let main_window = handles.main_window.clone();
    settings_action.connect_activate(move |_, _| {
        if let Some(main_window) = main_window.upgrade() {
            main_window.present();
            let _ = WidgetExt::activate_action(&main_window, "win.settings", None);
        }
    });
    window.add_action(&settings_action);
    // Greyed out for a local shell, which has no saved connection to reopen.
    if let Some(duplicate) = forward_to_main_window(&window, handles, "duplicate-session") {
        duplicate.set_enabled(handles.state.upgrade().is_some_and(|state| {
            state
                .borrow()
                .get_connection(detached.connection_id())
                .is_some()
        }));
    }
    // The theme picker repaints this window's session and no other.
    super::theme_actions::install_picker_actions(
        &window,
        &picker_source(handles),
        move || Some(session_id),
        move |session| session == session_id,
    );

    // F10 comes from the menu button's GTK-internal `primary` flag, not from the
    // accelerator table, so `set_passthrough` cannot drop it.
    let button = detached.menu_button().downgrade();
    follow_passthrough(&window, handles, move |passthrough| {
        if let Some(button) = button.upgrade() {
            button.set_primary(!passthrough);
        }
    });
}

/// Lets a detached window turn keyboard passthrough on and off.
///
/// Passthrough is application-wide (it drops accelerators from the whole
/// application), so this forwards to the main window's stateful action instead
/// of keeping a second copy of the state and the indicator.
fn install_passthrough_action(window: &adw::ApplicationWindow, handles: &DetachHandles) {
    let action = gio::SimpleAction::new("toggle-passthrough", None);
    let main_window = handles.main_window.clone();
    action.connect_activate(move |_, _| {
        if let Some(main_window) = main_window.upgrade() {
            let _ = WidgetExt::activate_action(&main_window, "win.toggle-passthrough", None);
        }
    });
    window.add_action(&action);
}

/// Calls `apply` with the keyboard passthrough state, now and on every change.
///
/// For the bindings of a detached window that GTK or libadwaita keep outside the
/// accelerator table, which the main window suspends for itself in the
/// `win.toggle-passthrough` handler. The handler is removed when the window is
/// destroyed.
fn follow_passthrough(
    window: &adw::ApplicationWindow,
    handles: &DetachHandles,
    apply: impl Fn(bool) + 'static,
) {
    let Some(action) = handles
        .main_window
        .upgrade()
        .and_then(|main_window| main_window.lookup_action("toggle-passthrough"))
        .and_downcast::<gio::SimpleAction>()
    else {
        tracing::warn!("detached window: no passthrough action to follow");
        return;
    };
    let passthrough_on =
        |action: &gio::SimpleAction| action.state().and_then(|v| v.get::<bool>()) == Some(true);

    apply(passthrough_on(&action));
    let state_watch = action.connect_state_notify(move |action| apply(passthrough_on(action)));

    let action_weak = action.downgrade();
    let state_watch = std::cell::RefCell::new(Some(state_watch));
    window.connect_destroy(move |_| {
        if let Some(action) = action_weak.upgrade()
            && let Some(id) = state_watch.take()
        {
            action.disconnect(id);
        }
    });
}

impl MainWindow {
    /// Registers the main-window detach and attach actions and the notebook hooks.
    pub(crate) fn setup_detach_actions(&self, window: &adw::ApplicationWindow) {
        let handles = DetachHandles {
            notebook: Rc::downgrade(&self.terminal_notebook),
            registry: Rc::downgrade(&self.detached_windows),
            main_window: window.downgrade(),
            toasts: Rc::clone(&self.toast_overlay),
            bridges: Rc::downgrade(&self.session_split_bridges),
            state: Rc::downgrade(&self.state),
        };

        let detach_action = gio::SimpleAction::new("detach-session", Some(glib::VariantTy::STRING));
        let handles_detach = handles.clone();
        detach_action.connect_activate(move |_, param| {
            if let Some(session_id) = param
                .and_then(glib::Variant::get::<String>)
                .as_deref()
                .and_then(session_id_from)
            {
                let _ = detach_session(
                    &handles_detach,
                    session_id,
                    crate::terminal::DetachPresentation::default(),
                );
            }
        });
        window.add_action(&detach_action);

        match glib::VariantTy::new(DETACH_TO_MONITOR_TYPE) {
            Ok(variant_type) => {
                let monitor_action =
                    gio::SimpleAction::new("detach-session-to-monitor", Some(variant_type));
                let handles_monitor = handles.clone();
                monitor_action.connect_activate(move |_, param| {
                    if let Some((session, monitor)) =
                        param.and_then(glib::Variant::get::<(String, u32)>)
                        && let Some(session_id) = session_id_from(&session)
                    {
                        let _ = detach_session(
                            &handles_monitor,
                            session_id,
                            crate::terminal::DetachPresentation {
                                fullscreen: true,
                                monitor: Some(monitor_preference(monitor)),
                            },
                        );
                    }
                });
                window.add_action(&monitor_action);
            }
            Err(error) => {
                tracing::error!(%error, "could not register win.detach-session-to-monitor");
            }
        }

        // **Duplicate Tab** of a detached window: another session of the same
        // saved connection, shown in the window of the one it is taken from.
        let duplicate_action =
            gio::SimpleAction::new("duplicate-session", Some(glib::VariantTy::STRING));
        let handles_duplicate = handles.clone();
        let sidebar = self.sidebar.clone();
        let split_view = self.split_view.clone();
        let monitoring = self.monitoring.clone();
        let activity = self.activity_coordinator.clone();
        let window_weak = window.downgrade();
        duplicate_action.connect_activate(move |_, param| {
            let (Some(notebook), Some(state), Some(source)) = (
                handles_duplicate.notebook.upgrade(),
                handles_duplicate.state.upgrade(),
                param
                    .and_then(glib::Variant::get::<String>)
                    .as_deref()
                    .and_then(session_id_from),
            ) else {
                return;
            };
            let Some(connection_id) = notebook
                .get_session_info(source)
                .map(|info| info.connection_id)
                .filter(|id| state.borrow().get_connection(*id).is_some())
            else {
                tracing::warn!(session = %source, "duplicate: no saved connection behind the session");
                // Not a silent no-op: the saved connection was deleted.
                if let Some(window) = window_weak.upgrade() {
                    crate::toast::show_toast_on_window(
                        &window,
                        &i18n("This action is not available right now"),
                        ToastType::Warning,
                    );
                }
                return;
            };
            sidebar.update_connection_status(&connection_id.to_string(), "connecting");
            Self::start_connection_with_credential_resolution_observed(
                state,
                notebook,
                split_view.clone(),
                sidebar.clone(),
                monitoring.clone(),
                connection_id,
                Some(activity.clone()),
                duplicate_observer(&handles_duplicate, source),
            );
        });
        window.add_action(&duplicate_action);

        // Tabs dragged between windows, or out of every window. A tab may be
        // released anywhere on the main window to come back to it.
        crate::terminal::accept_tab_drops(window, self.terminal_notebook.tab_view());
        let handles_drop = handles.clone();
        crate::terminal::set_drop_handler(move |page, target, position| {
            handle_tab_drop(&handles_drop, page, target, position);
        });
        let handles_window = handles.clone();
        crate::terminal::set_new_window_handler(move || open_tab_window(&handles_window));

        let attach_action = gio::SimpleAction::new("attach-session", Some(glib::VariantTy::STRING));
        let handles_attach = handles.clone();
        attach_action.connect_activate(move |_, param| {
            if let Some(session_id) = param
                .and_then(glib::Variant::get::<String>)
                .as_deref()
                .and_then(session_id_from)
            {
                attach_session(&handles_attach, session_id);
            }
        });
        window.add_action(&attach_action);

        // Same accelerator as attach in a detached window; GTK routes it to
        // whichever window has focus.
        let toggle_action = gio::SimpleAction::new("toggle-detach", None);
        let handles_toggle = handles.clone();
        toggle_action.connect_activate(move |_, _| {
            let Some(notebook) = handles_toggle.notebook.upgrade() else {
                return;
            };
            let Some(session_id) = notebook.get_active_session_id() else {
                tracing::debug!("toggle-detach ignored: no active session");
                return;
            };
            let _ = detach_session(
                &handles_toggle,
                session_id,
                crate::terminal::DetachPresentation::default(),
            );
        });
        window.add_action(&toggle_action);

        // Focusing a detached session presents its window instead of selecting a
        // tab, so sidebar activation, the session manager, and workspace restore
        // need no changes of their own.
        let registry_focus = handles.registry.clone();
        self.terminal_notebook
            .set_on_focus_detached(move |session_id| {
                if let Some(registry) = registry_focus.upgrade()
                    && !registry.present(session_id)
                {
                    tracing::warn!(
                        session = %session_id,
                        "detached session has no window to present"
                    );
                }
            });

        // A detached session can also end without the window being involved: a
        // remote disconnect, its child exiting, or a terminate from the session
        // manager all tear it down inside the notebook. Closing the window from
        // here is what keeps no empty detached window behind.
        let registry_ended = handles.registry.clone();
        self.terminal_notebook
            .set_on_session_ended(move |session_id| {
                close_detached_window_later(&registry_ended, session_id);
                drop_group_tab_later(&registry_ended, session_id);
            });

        // A split hosted in a group window can fall apart there (a pane's session
        // ends and the layout collapses), which gives its owner a tab in the main
        // window again. The group window's tab is then an empty shell: drop it.
        let registry_back = handles.registry.clone();
        let notebook_back = handles.notebook.clone();
        self.terminal_notebook
            .tab_view()
            .connect_page_attached(move |_, page, _| {
                let (registry, notebook) = (registry_back.clone(), notebook_back.clone());
                let page = page.clone();
                glib::idle_add_local_once(move || {
                    let (Some(registry), Some(notebook)) = (registry.upgrade(), notebook.upgrade())
                    else {
                        return;
                    };
                    let owner = notebook
                        .sessions_map()
                        .borrow()
                        .iter()
                        .find_map(|(sid, p)| (*p == page).then_some(*sid));
                    if let Some(owner) = owner
                        && !notebook.is_detached(owner)
                        && let Some(group) = registry.group_of(owner)
                    {
                        group.remove_session(owner);
                    }
                });
            });

        // A cluster opened "in a new window": each member's tab is moved into
        // the cluster's own window as it appears. On idle, because the tab is
        // announced from inside its own creation, which is not finished yet.
        let handles_group = handles.clone();
        self.terminal_notebook.set_on_cluster_window_tab(
            move |cluster_id, cluster_name, session_id| {
                let handles = handles_group.clone();
                let cluster_name = cluster_name.to_owned();
                glib::idle_add_local_once(move || {
                    move_session_to_group_window(&handles, cluster_id, &cluster_name, session_id);
                });
            },
        );

        let handles_request = handles;
        self.terminal_notebook
            .set_on_detach_request(move |session_id, presentation| {
                detach_session(&handles_request, session_id, presentation)
            });
    }
}

#[cfg(test)]
mod tests {
    use gtk4::gio;
    use gtk4::prelude::*;
    use libadwaita as adw;
    use rustconn_core::DetachVerdict;
    use uuid::Uuid;

    use super::{
        DETACH_TO_MONITOR_TYPE, duplicate_position, moved_tab_title, rederive_group_eye,
        session_id_from, verdict_explanation,
    };
    use crate::session_group_window::SessionGroupWindow;
    use crate::terminal::TerminalNotebook;

    #[test]
    fn a_duplicate_goes_after_its_source_or_to_the_end() {
        assert_eq!(duplicate_position(Some(0)), 1);
        assert_eq!(duplicate_position(Some(4)), 5);
        assert_eq!(duplicate_position(None), i32::MAX);
    }

    #[test]
    fn a_moved_split_is_titled_after_its_focused_pane() {
        assert_eq!(moved_tab_title(Some("db-2".into()), "web-1"), "db-2");
        assert_eq!(moved_tab_title(None, "web-1"), "web-1");
        assert_eq!(moved_tab_title(Some(String::new()), "web-1"), "web-1");
    }

    #[test]
    fn every_blocking_verdict_has_an_explanation() {
        for verdict in [
            DetachVerdict::AlreadyDetached,
            DetachVerdict::ExternalViewer,
            DetachVerdict::SplitOwner,
            DetachVerdict::SplitGuest,
        ] {
            let explanation = verdict_explanation(verdict)
                .unwrap_or_else(|| panic!("{} needs an explanation", verdict.reason_key()));
            assert_ne!(explanation, "");
        }
    }

    #[test]
    fn an_allowed_verdict_explains_nothing() {
        assert!(verdict_explanation(DetachVerdict::Allowed).is_none());
    }

    #[test]
    fn session_ids_round_trip_and_garbage_is_rejected() {
        let id = uuid::Uuid::new_v4();
        assert_eq!(session_id_from(&id.to_string()), Some(id));
        assert!(session_id_from("not-a-uuid").is_none());
        assert!(session_id_from("").is_none());
    }

    #[test]
    fn monitor_action_type_is_a_valid_variant_type() {
        assert!(gtk4::glib::VariantTy::new(DETACH_TO_MONITOR_TYPE).is_ok());
    }

    /// A session that moves into a group window while it is offline shows its
    /// offline mark there at once. The group window hears of the offline state
    /// only from connection events while the session is one of its tabs, and
    /// forgets it when the tab leaves, so [`rederive_group_eye`] brings it
    /// along: on a first move, and when the session comes back still offline.
    /// One that comes back connected shows its View Only eye instead.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_session_entering_a_group_window_offline_shows_its_offline_mark() {
        if adw::init().is_err() {
            return;
        }
        let app = adw::Application::builder()
            .application_id("io.github.totoshko88.RustConn.Test.GroupWindowOffline")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let _ = app.register(None::<&gio::Cancellable>);

        let notebook = TerminalNotebook::new(false);
        let (session, other) = (Uuid::from_u128(71), Uuid::from_u128(72));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        notebook.add_embedded_session_tab(session, Uuid::from_u128(9), "s", "vnc", &content, None);
        notebook.set_view_only_marker(session, true);
        notebook.mark_tab_disconnected(session);
        // The session's tab leaves the main window, as a move takes it.
        notebook.park_session_tab(session);

        let group = SessionGroupWindow::new(&app, "");
        let enter = |id: Uuid| {
            group.add_session(
                id,
                "s",
                "vnc",
                "",
                &gtk4::Box::new(gtk4::Orientation::Vertical, 0),
            );
            rederive_group_eye(&notebook, &group, id);
        };
        // A second tab keeps the window open while the session is away.
        enter(other);

        enter(session);
        assert_eq!(
            group.session_indicator_kind(session).as_deref(),
            Some("disconnected-mark"),
            "a session that moves in offline must show its offline mark"
        );

        assert!(group.remove_session(session));
        enter(session);
        assert_eq!(
            group.session_indicator_kind(session).as_deref(),
            Some("disconnected-mark"),
            "a session that comes back still offline must show its offline mark"
        );

        assert!(group.remove_session(session));
        notebook.mark_tab_connected(session);
        enter(session);
        assert_eq!(
            group.session_indicator_kind(session).as_deref(),
            Some("bytes-icon"),
            "a session that comes back connected must show its View Only eye"
        );
    }
}
