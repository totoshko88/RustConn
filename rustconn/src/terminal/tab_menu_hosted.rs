//! The tab context menu of a tabbed detached window (issue #460).
//!
//! A cluster opened in its own window, or tabs dragged out of the main window,
//! live in a [`SessionGroupWindow`](crate::session_group_window::SessionGroupWindow)
//! with a tab bar of its own. Its tabs showed no right-click menu at all, while
//! the main window's offers rename, activity monitor, save output, terminal
//! theme, script recording and sharing.
//!
//! The menu here is the short form of the main one: only what makes sense for a
//! session that is already in its own window. Pin, group, broadcast, split and
//! the close variants stay out, because they act on the main notebook's tab
//! list, which this window does not share. The three actions that need the
//! notebook's private session state (rename, monitor, save output) are the main
//! menu's own, built by the same methods with a different "which session is
//! this tab" answer; the rest are `win.*` actions the window registers
//! (`window/detach_actions.rs`).
use super::tab_menu::{RetitleHosted, SessionOf, TabCopyEntry};
use super::*;
use rustconn_core::activity_monitor::MonitorMode;
/// How a tabbed detached window answers the notebook's questions about its tabs.
pub(crate) struct HostedTabs {
    /// The session a tab of the window shows, or `None` for a page that shows
    /// none.
    pub session_of_page: Rc<dyn Fn(&adw::TabPage) -> Option<Uuid>>,
    /// Retitles the window's tab for a session after a rename.
    pub retitle: RetitleHosted,
}
/// The facts about the right-clicked tab that the menu adapts to.
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-tab facts, each gating one menu item"
)]
pub(super) struct HostedTabMenuState {
    /// The session the tab shows.
    pub session: Option<Uuid>,
    /// The saved connection behind the tab and its Copy entries, when it still
    /// exists. Offers **Duplicate Tab** and **Copy ▸**.
    pub connection: Option<(Uuid, Vec<TabCopyEntry>)>,
    /// The tab may be relabelled: a local shell or a saved connection.
    pub can_rename: bool,
    /// The tab is a VTE terminal, so its output can be saved, watched, recorded
    /// and shared. An embedded viewer has none of that.
    pub is_terminal: bool,
    /// Activity or silence monitoring mode of the session, if any.
    pub monitor_mode: Option<MonitorMode>,
    /// This tab's session is the one being recorded, so the menu offers Stop
    /// instead of Record (see `TabMenuState::is_script_recording`).
    pub is_script_recording: bool,
    /// The session is being shared right now; the menu offers Stop instead of Share.
    pub is_shared: bool,
}
impl TerminalNotebook {
    /// Gives the tabs of a detached window the short tab menu.
    ///
    /// Mirrors [`Self::setup_tab_context_menu`]: one stable `gio::Menu` is set as
    /// the view's model and rebuilt in place before each show, because replacing
    /// the model object under a live popover crashed the main window's menu.
    ///
    /// The `tab` action group goes on `window`, not on the tab bar as in the main
    /// window: the popover hangs off the bar's inner tab box, which has actions
    /// of its own and so looked up the group's owner when it was put into the
    /// window. A group added to the bar after that never reaches it, which left
    /// Rename Tab and Save Output greyed out.
    pub(crate) fn install_hosted_tab_menu(
        &self,
        tab_view: &adw::TabView,
        window: &adw::ApplicationWindow,
        hosted: HostedTabs,
    ) {
        let menu = gio::Menu::new();
        tab_view.set_menu_model(Some(&menu));
        // One stable Copy submenu for this window: refilled per show, so its
        // popover stack page is reused by object identity.
        let copy_submenu = gio::Menu::new();
        let context_page: Rc<RefCell<Option<adw::TabPage>>> = Rc::new(RefCell::new(None));
        let HostedTabs {
            session_of_page,
            retitle,
        } = hosted;
        let session_of: SessionOf = {
            let context_page = Rc::clone(&context_page);
            let session_of_page = Rc::clone(&session_of_page);
            Rc::new(move || {
                let page = context_page.borrow().clone()?;
                session_of_page(&page)
            })
        };
        let action_group = gio::SimpleActionGroup::new();
        let set_monitor = self.set_monitor_action(Rc::clone(&session_of));
        action_group.add_action(&set_monitor);
        action_group.add_action(&self.rename_label_action(
            Rc::clone(&session_of),
            tab_view.clone(),
            retitle,
        ));
        action_group.add_action(&self.save_output_action(session_of, tab_view.clone()));
        let session_info = self.session_info.clone();
        let terminals = self.terminals.clone();
        let activity = self.activity_coordinator.clone();
        let recording = self.script_recording.clone();
        let shared = self.shared_sessions.clone();
        let connection_menu = self.tab_connection_menu.clone();
        let split_tab_titles = self.split_tab_titles.clone();
        tab_view.connect_setup_menu(move |_tab_view, page| {
            *context_page.borrow_mut() = page.cloned();
            let session = page.and_then(|page| session_of_page(page));
            let state = session.map_or_else(HostedTabMenuState::default, |sid| {
                let info_ref = session_info.borrow();
                let connection =
                    info_ref
                        .get(&sid)
                        .map(|info| info.connection_id)
                        .and_then(|cid| {
                            let provider = connection_menu.borrow();
                            let entries = provider.as_ref()?(cid)?;
                            Some((cid, entries))
                        });
                // Asks about the session the tab is named after, the same one
                // the action renames (issue #421).
                let is_local_shell =
                    super::split_title::rename_tab_target(&split_tab_titles, sid, |id| {
                        info_ref
                            .get(&id)
                            .is_some_and(|i| i.protocol == LOCAL_SHELL_PROTOCOL)
                    })
                    .is_some();
                let has_connection = connection.is_some();
                HostedTabMenuState {
                    session: Some(sid),
                    connection,
                    can_rename: is_local_shell || has_connection,
                    is_terminal: terminals.borrow().contains_key(&sid),
                    monitor_mode: activity
                        .borrow()
                        .as_ref()
                        .and_then(|coordinator| coordinator.get_mode(sid)),
                    is_script_recording: super::script_recorder::is_recording_session(
                        &recording,
                        Some(sid),
                    ),
                    is_shared: shared.borrow().contains(&sid),
                }
            });
            menu.remove_all();
            // Light the radio bullet of the tab's current mode.
            let mode_index =
                crate::monitor_mode::index_of(state.monitor_mode.unwrap_or(MonitorMode::Off));
            set_monitor.set_state(&i32::try_from(mode_index).unwrap_or(0).to_variant());
            Self::populate_hosted_tab_menu(&menu, &copy_submenu, &state);
        });
        window.insert_action_group("tab", Some(&action_group));
    }
    /// Fills the detached window's tab menu in place.
    ///
    /// Every label is one the main window's tab menu already uses, so the
    /// translations apply as they are.
    pub(super) fn populate_hosted_tab_menu(
        menu: &gio::Menu,
        copy_submenu: &gio::Menu,
        state: &HostedTabMenuState,
    ) {
        if state.can_rename {
            let label_section = gio::Menu::new();
            label_section.append(Some(&i18n("Rename Tab…")), Some("tab.rename-tab-label"));
            menu.append_section(None, &label_section);
        }
        // The same static submenu object the main menu reuses, so a rebuild
        // re-points the popover's stack page instead of adding a second one.
        if state.is_terminal {
            menu.append_submenu(Some(&i18n("Activity Monitor")), &Self::monitor_submenu());
        }
        if let (Some(session), Some((_, copy_entries))) = (state.session, &state.connection) {
            let duplicate_section = gio::Menu::new();
            let duplicate = gio::MenuItem::new(Some(&i18n("Duplicate Tab")), None);
            duplicate.set_action_and_target_value(
                Some("win.duplicate-session"),
                Some(&session.to_string().to_variant()),
            );
            // Without the action behind it the entry would do nothing.
            duplicate.set_attribute_value("hidden-when", Some(&"action-missing".to_variant()));
            duplicate_section.append_item(&duplicate);
            if !copy_entries.is_empty() {
                crate::window::copy_field_actions::fill_copy_submenu(copy_submenu, copy_entries);
                duplicate_section.append_submenu(Some(&i18n("Copy")), copy_submenu);
            }
            menu.append_section(None, &duplicate_section);
        }
        // Every item below carries the right-clicked tab's session id: the
        // window's own selected tab may be another host by the time the menu is
        // used.
        let Some(session) = state.session.filter(|_| state.is_terminal) else {
            return;
        };
        let save_section = gio::Menu::new();
        save_section.append(Some(&i18n("Save Output…")), Some("tab.save-output"));
        let theme = gio::MenuItem::new(Some(&i18n("Terminal Theme…")), None);
        theme.set_action_and_target_value(
            Some("win.pick-terminal-theme-for"),
            Some(&session.to_string().to_variant()),
        );
        save_section.append_item(&theme);
        menu.append_section(None, &save_section);
        let tools = gio::Menu::new();
        if state.is_script_recording {
            tools.append(
                Some(&i18n("Stop Script Recording")),
                Some("win.stop-record-script"),
            );
        } else {
            let record = gio::MenuItem::new(Some(&i18n("Record Script…")), None);
            record.set_action_and_target_value(
                Some("win.record-script-for"),
                Some(&session.to_string().to_variant()),
            );
            tools.append_item(&record);
        }
        if state.is_shared {
            tools.append(Some(&i18n("Stop Sharing")), Some("win.stop-sharing"));
        } else {
            let share = gio::MenuItem::new(Some(&i18n("Share Session (read-only)")), None);
            share.set_action_and_target_value(
                Some("win.share-session-for"),
                Some(&session.to_string().to_variant()),
            );
            tools.append_item(&share);
        }
        menu.append_section(None, &tools);
    }
}
#[cfg(test)]
mod tests {
    use super::{HostedTabMenuState, TerminalNotebook};
    use gtk4::gio;
    use gtk4::prelude::*;
    use uuid::Uuid;
    /// Every action name in a menu model, sections and submenus included.
    fn menu_actions(model: &gio::MenuModel) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0..model.n_items() {
            if let Some(action) = model.item_attribute_value(i, "action", None) {
                out.extend(action.str().map(str::to_owned));
            }
            for link in ["section", "submenu"] {
                if let Some(child) = model.item_link(i, link) {
                    out.extend(menu_actions(&child));
                }
            }
        }
        out
    }
    fn actions_for(state: &HostedTabMenuState) -> Vec<String> {
        let menu = gio::Menu::new();
        let copy_submenu = gio::Menu::new();
        TerminalNotebook::populate_hosted_tab_menu(&menu, &copy_submenu, state);
        menu_actions(menu.as_ref())
    }
    fn copy_entry(id: Uuid) -> super::TabCopyEntry {
        super::TabCopyEntry {
            label: "Address".to_owned(),
            target: format!("{id}|address"),
            is_property: false,
        }
    }
    fn terminal() -> HostedTabMenuState {
        let id = Uuid::new_v4();
        HostedTabMenuState {
            session: Some(Uuid::new_v4()),
            connection: Some((id, vec![copy_entry(id)])),
            can_rename: true,
            is_terminal: true,
            ..Default::default()
        }
    }
    fn has(actions: &[String], name: &str) -> bool {
        actions.iter().any(|a| a == name)
    }
    /// A terminal tab gets everything the issue asked for.
    #[test]
    fn a_terminal_tab_offers_the_requested_items() {
        let actions = actions_for(&terminal());
        for name in [
            "tab.rename-tab-label",
            "tab.set-monitor",
            "win.duplicate-session",
            "win.copy-connection-field",
            "tab.save-output",
            "win.pick-terminal-theme-for",
            "win.record-script-for",
            "win.share-session-for",
        ] {
            assert!(has(&actions, name), "{name} missing from {actions:?}");
        }
    }
    /// The items that act on the main notebook's tab list are not offered.
    #[test]
    fn main_window_only_items_are_left_out() {
        let actions = actions_for(&terminal());
        for name in [
            "tab.pin",
            "tab.set-group",
            "tab.toggle-broadcast",
            "tab.split-with",
            "tab.detach",
            "tab.close-others",
        ] {
            assert!(!has(&actions, name), "{name} must not be offered");
        }
    }
    /// An embedded viewer has no text buffer, no output to watch and no
    /// keystrokes to record, but copying its connection's fields is not a
    /// terminal operation: it keeps rename, duplicate and Copy.
    #[test]
    fn an_embedded_viewer_keeps_connection_items_only() {
        let actions = actions_for(&HostedTabMenuState {
            is_terminal: false,
            ..terminal()
        });
        assert!(has(&actions, "tab.rename-tab-label"));
        assert!(has(&actions, "win.duplicate-session"));
        assert!(has(&actions, "win.copy-connection-field"));
        for name in [
            "tab.save-output",
            "tab.set-monitor",
            "win.record-script-for",
            "win.share-session-for",
        ] {
            assert!(!has(&actions, name), "{name} must not be offered");
        }
    }
    /// A tab with no saved connection (a local shell) cannot be duplicated, and
    /// one that cannot be relabelled has no Rename item.
    #[test]
    fn rename_and_duplicate_follow_their_gates() {
        let actions = actions_for(&HostedTabMenuState {
            connection: None,
            can_rename: false,
            ..terminal()
        });
        assert!(!has(&actions, "tab.rename-tab-label"));
        assert!(!has(&actions, "win.duplicate-session"));
        assert!(has(&actions, "tab.save-output"));
    }
    /// While a recording or a share runs, the menu offers Stop, not a second start.
    #[test]
    fn running_tools_offer_stop_instead_of_start() {
        let actions = actions_for(&HostedTabMenuState {
            is_script_recording: true,
            is_shared: true,
            ..terminal()
        });
        assert!(has(&actions, "win.stop-record-script"));
        assert!(has(&actions, "win.stop-sharing"));
        assert!(!has(&actions, "win.record-script-for"));
        assert!(!has(&actions, "win.share-session-for"));
    }
    /// The session-scoped items name the right-clicked tab's session.
    #[test]
    fn session_items_carry_the_tabs_session_id() {
        let state = terminal();
        let session = state.session.expect("test state has a session").to_string();
        let menu = gio::Menu::new();
        let copy_submenu = gio::Menu::new();
        TerminalNotebook::populate_hosted_tab_menu(&menu, &copy_submenu, &state);
        let targets = collect_targets(menu.as_ref());
        for action in [
            "win.duplicate-session",
            "win.pick-terminal-theme-for",
            "win.record-script-for",
            "win.share-session-for",
        ] {
            assert_eq!(
                targets
                    .iter()
                    .find(|(a, _)| a == action)
                    .map(|(_, t)| t.as_str()),
                Some(session.as_str()),
                "{action} must target the tab's session"
            );
        }
    }
    /// The menu's popover hangs off the tab bar's inner tab box, so that is where
    /// its actions must resolve, in a window that was put together before the
    /// menu was installed.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_tab_actions_reach_the_tab_box() {
        fn descendant(widget: &gtk4::Widget, type_name: &str) -> Option<gtk4::Widget> {
            if widget.type_().name() == type_name {
                return Some(widget.clone());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(found) = descendant(&current, type_name) {
                    return Some(found);
                }
                child = current.next_sibling();
            }
            None
        }
        if libadwaita::init().is_err() {
            return;
        }
        let app = libadwaita::Application::builder()
            .application_id("io.github.totoshko88.RustConn.Test.HostedTabMenu")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let _ = app.register(None::<&gio::Cancellable>);
        let group = crate::session_group_window::SessionGroupWindow::new(&app, "");
        let notebook = TerminalNotebook::new(false);
        notebook.install_hosted_tab_menu(
            group.tab_view(),
            group.window(),
            super::HostedTabs {
                session_of_page: std::rc::Rc::new(|_| None),
                retitle: std::rc::Rc::new(|_, _| {}),
            },
        );
        let tab_box = descendant(group.window().upcast_ref(), "AdwTabBox")
            .expect("the tab bar has a tab box");
        // No tab was right-clicked, so the actions are found but do nothing.
        for action in ["tab.rename-tab-label", "tab.save-output"] {
            assert!(tab_box.activate_action(action, None).is_ok(), "{action}");
        }
    }
    fn collect_targets(model: &gio::MenuModel) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for i in 0..model.n_items() {
            if let (Some(action), Some(target)) = (
                model.item_attribute_value(i, "action", None),
                model.item_attribute_value(i, "target", None),
            ) && let (Some(action), Some(target)) = (action.str(), target.str())
            {
                out.push((action.to_owned(), target.to_owned()));
            }
            for link in ["section", "submenu"] {
                if let Some(child) = model.item_link(i, link) {
                    out.extend(collect_targets(&child));
                }
            }
        }
        out
    }
}
