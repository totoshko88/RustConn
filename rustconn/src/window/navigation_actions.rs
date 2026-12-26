//! Navigation and group operations window actions
//!
//! Extracted from `window/mod.rs` to reduce module complexity.

use super::*;
use crate::i18n::i18n;

/// Says once that keyboard passthrough now sends the Quit and Fullscreen shortcuts to
/// the session, with a button that keeps them in RustConn as before 0.30.1. The keys
/// are not named, because both can be rebound.
fn show_passthrough_notice(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    overlay: &crate::toast::ToastOverlay,
) {
    if !with_state(state, |s| {
        s.settings().keybindings.needs_passthrough_notice()
    }) {
        return;
    }
    // The toast goes to this window's overlay. When the switch came from a detached
    // window the main one is hidden or covered, and the one-time notice would be
    // spent unseen: leave it for the next switch from here.
    let shown_here = window.is_mapped()
        && window
            .application()
            .and_then(|app| app.active_window())
            .is_none_or(|active| &active == window.upcast_ref::<gtk4::Window>());
    if !shown_here {
        return;
    }
    update_keybindings(state, |keybindings| {
        keybindings.passthrough_notice_shown = true;
    });
    let title = i18n("Quit and Fullscreen shortcuts now go to the session");
    let toast = crate::toast::plain_toast(&title);
    // A toast's own title is cut off in a narrow window, next to a button.
    let label = gtk4::Label::builder()
        .label(&title)
        .css_classes(["heading"])
        .wrap(true)
        .natural_wrap_mode(gtk4::NaturalWrapMode::None)
        .xalign(0.0)
        .build();
    toast.set_custom_title(Some(&label));
    // Long enough to read and choose, but it must not hold back the toasts
    // queued behind it: the notice is shown only once and the choice stays in
    // Settings.
    toast.set_timeout(20);
    toast.set_button_label(Some(&i18n("Keep in RustConn")));
    let window = window.downgrade();
    let state = state.clone();
    toast.connect_button_clicked(move |_| {
        update_keybindings(&state, |keybindings| {
            keybindings.set_keeps_quit_and_fullscreen(true);
        });
        if crate::app::passthrough_active()
            && let Some(app) = window
                .upgrade()
                .and_then(|w| w.application())
                .and_downcast::<adw::Application>()
        {
            crate::app::set_passthrough(&app, &state, true);
        }
    });
    overlay.widget().add_toast(toast);
}

/// Changes the keybinding settings and saves them.
fn update_keybindings(
    state: &SharedAppState,
    change: impl FnOnce(&mut rustconn_core::config::keybindings::KeybindingSettings),
) {
    let mut state = state.borrow_mut();
    change(&mut state.settings_mut().keybindings);
    if let Err(e) = state.save_settings() {
        tracing::warn!(error = %e, "Failed to save the keyboard passthrough settings");
    }
}

impl MainWindow {
    pub(crate) fn setup_navigation_actions(
        &self,
        window: &adw::ApplicationWindow,
        terminal_notebook: &SharedNotebook,
        sidebar: &SharedSidebar,
        state: &SharedAppState,
        session_split_bridges: &SessionSplitBridges,
    ) {
        // Focus sidebar action
        let focus_sidebar_action = gio::SimpleAction::new("focus-sidebar", None);
        let sidebar_clone = sidebar.clone();
        let split_view_weak = self.overlay_split_view.downgrade();
        focus_sidebar_action.connect_activate(move |_, _| {
            // As for Ctrl+F: a hidden sidebar cannot show where the focus went.
            if let Some(split_view) = split_view_weak.upgrade()
                && !split_view.shows_sidebar()
            {
                split_view.set_show_sidebar(true);
            }
            sidebar_clone.list_view().grab_focus();
        });
        window.add_action(&focus_sidebar_action);

        // Focus terminal action
        let focus_terminal_action = gio::SimpleAction::new("focus-terminal", None);
        let notebook_clone = terminal_notebook.clone();
        focus_terminal_action.connect_activate(move |_, _| {
            if let Some(terminal) = notebook_clone.get_active_terminal() {
                terminal.grab_focus();
            }
        });
        window.add_action(&focus_terminal_action);

        // Next tab action
        let next_tab_action = gio::SimpleAction::new("next-tab", None);
        let notebook_clone = terminal_notebook.clone();
        next_tab_action.connect_activate(move |_, _| {
            let tab_view = notebook_clone.tab_view();
            let n_pages = tab_view.n_pages();
            if n_pages > 0
                && let Some(selected) = tab_view.selected_page()
            {
                let current_pos = tab_view.page_position(&selected);
                let next_pos = (current_pos + 1) % n_pages;
                let next_page = tab_view.nth_page(next_pos);
                tab_view.set_selected_page(&next_page);
            }
        });
        window.add_action(&next_tab_action);

        // Previous tab action
        let prev_tab_action = gio::SimpleAction::new("prev-tab", None);
        let notebook_clone = terminal_notebook.clone();
        prev_tab_action.connect_activate(move |_, _| {
            let tab_view = notebook_clone.tab_view();
            let n_pages = tab_view.n_pages();
            if n_pages > 0
                && let Some(selected) = tab_view.selected_page()
            {
                let current_pos = tab_view.page_position(&selected);
                let prev_pos = if current_pos == 0 {
                    n_pages - 1
                } else {
                    current_pos - 1
                };
                let prev_page = tab_view.nth_page(prev_pos);
                tab_view.set_selected_page(&prev_page);
            }
        });
        window.add_action(&prev_tab_action);

        // Tab overview action — opens the grid view of all tabs
        let tab_overview_action = gio::SimpleAction::new("tab-overview", None);
        let notebook_clone = terminal_notebook.clone();
        tab_overview_action.connect_activate(move |_, _| {
            notebook_clone.open_tab_overview();
        });
        window.add_action(&tab_overview_action);

        // Switch tab via command palette (% prefix)
        let switch_tab_action = gio::SimpleAction::new("switch-tab-palette", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let notebook_clone = terminal_notebook.clone();
        let split_view_clone = self.split_view.clone();
        let monitoring_clone = self.monitoring.clone();
        let bridges_clone = self.session_split_bridges.clone();
        let activity_clone = self.activity_coordinator.clone();
        switch_tab_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_command_palette(
                    &win,
                    &state_clone,
                    &sidebar_clone,
                    &notebook_clone,
                    &split_view_clone,
                    &monitoring_clone,
                    &bridges_clone,
                    &activity_clone,
                    "%",
                );
            }
        });
        window.add_action(&switch_tab_action);

        // Toggle fullscreen action (stateful per GNOME HIG — menu shows checkmark).
        //
        // The state follows the window's `fullscreened` property, not the
        // action: F11 runs this action, but the window manager can fullscreen
        // or restore the window without it, and the checkmark used to stay
        // wrong after that until the action ran twice. The property also only
        // changes once the compositor has agreed, so the checkmark never shows
        // a fullscreen that was refused.
        let toggle_fullscreen_action = gio::SimpleAction::new_stateful(
            "toggle-fullscreen",
            None,
            &window.is_fullscreen().to_variant(),
        );
        let window_weak = window.downgrade();
        toggle_fullscreen_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                if win.is_fullscreen() {
                    win.unfullscreen();
                } else {
                    win.fullscreen();
                }
            }
        });
        {
            let action = toggle_fullscreen_action.clone();
            window.connect_fullscreened_notify(move |win| {
                action.set_state(&win.is_fullscreen().to_variant());
            });
        }
        window.add_action(&toggle_fullscreen_action);

        // Toggle compact interface (stateful per GNOME HIG — menu shows a
        // checkmark). Reflects and persists the compact setting.
        let initial_compact = state.borrow().settings().ui.compact_ui;
        let toggle_compact_action =
            gio::SimpleAction::new_stateful("toggle-compact", None, &initial_compact.to_variant());
        let state_for_compact = state.clone();
        toggle_compact_action.connect_activate(move |action, _| {
            let compact = {
                let mut st = state_for_compact.borrow_mut();
                let ui = &mut st.settings_mut().ui;
                ui.compact_ui = !ui.compact_ui;
                ui.compact_ui
            };
            if let Err(e) = state_for_compact.borrow().save_settings() {
                tracing::warn!(error = %e, "Failed to persist compact interface toggle");
            }
            crate::app::set_compact_pref(compact);
            action.set_state(&compact.to_variant());
        });
        window.add_action(&toggle_compact_action);

        // Show-welcome-on-startup stateful action (issue #232).
        // State `false` means "Don't show" (checkbox checked on the Welcome page).
        // Toggling persists the preference and updates TerminalNotebook.
        let initial_show_welcome = !state.borrow().settings().ui.show_welcome_on_startup;
        let show_welcome_action = gio::SimpleAction::new_stateful(
            "show-welcome-on-startup",
            None,
            &initial_show_welcome.to_variant(),
        );
        let state_for_welcome = state.clone();
        let notebook_for_welcome = terminal_notebook.clone();
        show_welcome_action.connect_activate(move |action, _| {
            let new_dont_show = {
                let current = action
                    .state()
                    .and_then(|state| state.get::<bool>())
                    .unwrap_or(false);
                !current
            };
            action.set_state(&new_dont_show.to_variant());
            // Persist: show_welcome_on_startup is the inverse of "don't show"
            let show = !new_dont_show;
            {
                let mut st = state_for_welcome.borrow_mut();
                st.settings_mut().ui.show_welcome_on_startup = show;
            }
            if let Err(e) = state_for_welcome.borrow().save_settings() {
                tracing::warn!(error = %e, "Failed to persist show-welcome-on-startup toggle");
            }
            notebook_for_welcome.set_show_welcome(show);
        });
        window.add_action(&show_welcome_action);

        // Toggle keyboard passthrough mode (stateful)
        // When enabled, all keybindings except the toggle itself are disabled so
        // keys pass through to VTE terminal or embedded viewer.
        let toggle_passthrough_action =
            gio::SimpleAction::new_stateful("toggle-passthrough", None, &false.to_variant());
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let toast_overlay_clone = self.toast_overlay.clone();
        let passthrough_indicator_clone = self.passthrough_indicator.clone();
        let menu_button_clone = self.menu_button.clone();
        let notebook_for_passthrough = terminal_notebook.clone();
        toggle_passthrough_action.connect_activate(move |action, _| {
            if let Some(win) = window_weak.upgrade() {
                let is_passthrough = action
                    .state()
                    .and_then(|v| v.get::<bool>())
                    .unwrap_or(false);
                let new_state = !is_passthrough;
                action.set_state(&new_state.to_variant());

                if let Some(app) = win.application().and_downcast::<adw::Application>() {
                    crate::app::set_passthrough(&app, &state_clone, new_state);
                }
                // Per-connection command-macro accels are not in the keybinding
                // table `set_passthrough` walks; the dispatcher clears them while
                // passthrough is on (it reads this action's new state) and
                // registers them again when it goes off.
                super::macro_dispatch::request_refresh(&win);

                // Toggle passthrough indicator visibility in header bar
                passthrough_indicator_clone.set_visible(new_state);

                // The F10 primary-menu binding is GTK-internal (triggered by
                // the menu button's `primary` property), not an application
                // accelerator, so `set_passthrough` cannot remove it. Drop
                // the `primary` flag while passthrough is active so F10 also
                // reaches the remote session.
                menu_button_clone.set_primary(!new_state);

                // Same story for AdwTabView's own tab shortcuts (Ctrl+Tab,
                // Ctrl+Shift+Tab, Ctrl+Page Up/Down, Alt+1…9): they live on
                // the TabView, not in the accelerator table (issue #356).
                notebook_for_passthrough.set_keyboard_passthrough(new_state);

                // Show toast notification about the mode change
                let message = if new_state {
                    crate::i18n::i18n("Keyboard passthrough enabled — shortcuts disabled")
                } else {
                    crate::i18n::i18n("Keyboard passthrough disabled — shortcuts restored")
                };
                toast_overlay_clone.show_toast(&message);
                if win.is_fullscreen()
                    && let Some(hint) = super::fullscreen_header::pointer_hint(&win)
                {
                    toast_overlay_clone.show_toast(&hint);
                }
                // Last: it stays until it is dismissed, and holds back the toasts
                // queued after it.
                if new_state {
                    show_passthrough_notice(&win, &state_clone, &toast_overlay_clone);
                }
            }
        });
        window.add_action(&toggle_passthrough_action);

        // Fullscreen hides the header, and in passthrough F11 does not bring it back.
        let toast_for_fullscreen = self.toast_overlay.clone();
        window.connect_fullscreened_notify(move |win| {
            if win.is_fullscreen()
                && let Some(hint) = super::fullscreen_header::pointer_hint(win)
            {
                let toast = crate::toast::plain_toast(&hint);
                // Shown even while the passthrough notice waits to be dismissed.
                toast.set_priority(adw::ToastPriority::High);
                toast_for_fullscreen.widget().add_toast(toast);
            }
        });

        // Restore saved passthrough state from the previous session. If the
        // user had passthrough active at last close, re-engage it now so the
        // mode survives a restart (issue #274 follow-up). Only once the window is
        // up: the shortcuts are registered after this, which undid it, and a toast
        // added earlier never times out.
        if with_state(state, |s| s.settings().ui.keyboard_passthrough) {
            let pending = std::cell::Cell::new(Some(toggle_passthrough_action));
            window.connect_map(move |_| {
                if let Some(action) = pending.take() {
                    glib::idle_add_local_once(move || action.activate(None));
                }
            });
        }

        // Toggle cluster broadcast mode (stateful, per active tab's cluster).
        // Toggle split-view broadcast mode (stateful).
        // The action is enabled only when the active tab has a split layout with ≥2 sessions.
        // Activating mirrors keystrokes from any panel to all other panels in the same split.
        let toggle_broadcast_action =
            gio::SimpleAction::new_stateful("toggle-broadcast", None, &false.to_variant());
        toggle_broadcast_action.set_enabled(false);
        let notebook_for_action = terminal_notebook.clone();
        let bridges_for_action = session_split_bridges.clone();
        let toast_for_action = self.toast_overlay.clone();
        let broadcast_toggle_widget = self.broadcast_toggle.clone();
        let window_for_action = window.downgrade();
        let confirmed_for_production = Rc::new(std::cell::Cell::new(false));
        toggle_broadcast_action.connect_activate(move |action, _| {
            let Some(session_id) = notebook_for_action.get_active_session_id() else {
                return;
            };
            let Some(bridge) = bridges_for_action.borrow().get(&session_id).cloned() else {
                return;
            };
            let new_state = !bridge.broadcast_active.get();
            // Any production pane: ask before the first keystroke
            // can reach them, and enable through the same code on accept.
            if new_state {
                let sessions = bridge.active_sessions();
                let production = super::group_broadcast::production_session_count(
                    &notebook_for_action,
                    &sessions,
                );
                if rustconn_core::models::broadcast_needs_production_confirmation(production)
                    && !confirmed_for_production.replace(false)
                    && let Some(win) = window_for_action.upgrade()
                {
                    let action = action.clone();
                    let confirmed = Rc::clone(&confirmed_for_production);
                    super::group_broadcast::confirm_large_group_broadcast(
                        &win,
                        sessions.len(),
                        production,
                        move || {
                            confirmed.set(true);
                            action.activate(None);
                        },
                    );
                    return;
                }
            }
            bridge.broadcast_active.set(new_state);
            // Each terminal panel gets its Broadcast check box, or loses it.
            bridge.refresh_broadcast_controls();
            action.set_state(&new_state.to_variant());
            broadcast_toggle_widget.set_active(new_state);

            // When enabling broadcast, wire commit handlers for any sessions in this
            // split that don't have one yet.
            if new_state {
                for &sid in &bridge.active_sessions() {
                    wire_broadcast_for_session(&bridge, &notebook_for_action, sid);
                }
            }

            let message = if new_state {
                crate::i18n::i18n(
                    "Split Broadcast enabled — keystrokes mirrored to all split panes",
                )
            } else {
                crate::i18n::i18n(
                    "Split Broadcast disabled — keystrokes go to the focused pane only",
                )
            };
            toast_for_action.show_toast(&message);
        });
        window.add_action(&toggle_broadcast_action);

        // Track active tab → update broadcast toggle visibility/state.
        // The toggle is visible only when the active tab has a split with ≥2 sessions.
        {
            let notebook_for_signal = terminal_notebook.clone();
            let bridges_for_signal = session_split_bridges.clone();
            let toggle_widget = self.broadcast_toggle.clone();
            let action_for_signal = toggle_broadcast_action.clone();
            terminal_notebook
                .tab_view()
                .connect_selected_page_notify(move |_| {
                    update_broadcast_toggle_state(
                        &notebook_for_signal,
                        &bridges_for_signal,
                        &toggle_widget,
                        &action_for_signal,
                    );
                });
        }

        // Track active tab → reflect the connection name in the window title,
        // when the user opted in (issue #211). The setting is read live from
        // state on each switch, so toggling it in Preferences needs no restart.
        // The handlers live on the notebook's own TabView and its pages, so they
        // hold the notebook weakly: a strong one would be a reference cycle.
        {
            let window_weak = window.downgrade();
            let notebook_for_title = Rc::downgrade(terminal_notebook);
            let state_for_title = state.clone();
            let refresh_title: Rc<dyn Fn()> = Rc::new(move || {
                let Some(win) = window_weak.upgrade() else {
                    return;
                };
                let Some(notebook_for_title) = notebook_for_title.upgrade() else {
                    return;
                };
                // A tab title can now change from any code path, not only a tab
                // switch, so one that holds the state for writing skips this
                // refresh rather than panicking; the next switch catches up.
                let Ok(state) = state_for_title.try_borrow() else {
                    tracing::debug!("window title: state busy, refresh skipped");
                    return;
                };
                let enabled = state.settings().ui.window_title_shows_connection;
                drop(state);
                Self::update_window_title(&win, &notebook_for_title, enabled);
            });
            let refresh_on_switch = Rc::clone(&refresh_title);
            terminal_notebook
                .tab_view()
                .connect_selected_page_notify(move |_| refresh_on_switch());

            // The selected tab can also be retitled in place — a split tab
            // follows its focused pane (issue #421), a rename relabels it — and
            // the window title must not keep the old name until the next switch.
            let watch_title = move |page: &adw::TabPage| {
                let refresh = Rc::clone(&refresh_title);
                page.connect_title_notify(move |page| {
                    if page.is_selected() {
                        refresh();
                    }
                });
            };
            let tab_view = terminal_notebook.tab_view();
            for position in 0..tab_view.n_pages() {
                watch_title(&tab_view.nth_page(position));
            }
            tab_view.connect_page_attached(move |_, page, _| watch_title(page));
        }
    }

    /// Sets up group operations actions (select all, delete selected, etc.)
    pub(crate) fn setup_group_operations_actions(
        &self,
        window: &adw::ApplicationWindow,
        state: &SharedAppState,
        sidebar: &SharedSidebar,
    ) {
        // Group operations action (toggle mode)
        let group_ops_action =
            gio::SimpleAction::new_stateful("group-operations", None, &false.to_variant());
        let sidebar_clone = sidebar.clone();
        group_ops_action.connect_activate(move |action, _| {
            let current = action
                .state()
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);
            action.set_state(&(!current).to_variant());
            Self::toggle_group_operations_mode(&sidebar_clone, !current);
        });
        window.add_action(&group_ops_action);

        // Select all action
        let select_all_action = gio::SimpleAction::new("select-all", None);
        let sidebar_clone = sidebar.clone();
        select_all_action.connect_activate(move |_, _| {
            if sidebar_clone.is_group_operations_mode() {
                sidebar_clone.select_all();
            }
        });
        window.add_action(&select_all_action);

        // Clear selection action
        let clear_selection_action = gio::SimpleAction::new("clear-selection", None);
        let sidebar_clone = sidebar.clone();
        clear_selection_action.connect_activate(move |_, _| {
            sidebar_clone.clear_selection();
        });
        window.add_action(&clear_selection_action);

        // Delete selected action
        let delete_selected_action = gio::SimpleAction::new("delete-selected", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        delete_selected_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::delete_selected_connections(win.upcast_ref(), &state_clone, &sidebar_clone);
            }
        });
        window.add_action(&delete_selected_action);

        // Batch edit selected connections action
        let batch_edit_action = gio::SimpleAction::new("batch-edit-selected", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let toast_clone = self.toast_overlay.widget().clone();
        batch_edit_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                super::batch_edit::show_batch_edit_dialog(
                    win.upcast_ref(),
                    &state_clone,
                    &sidebar_clone,
                    &toast_clone,
                );
            }
        });
        window.add_action(&batch_edit_action);

        // Move selected to group action
        let move_selected_action = gio::SimpleAction::new("move-selected-to-group", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        move_selected_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_move_selected_to_group_dialog(
                    win.upcast_ref(),
                    &state_clone,
                    &sidebar_clone,
                );
            }
        });
        window.add_action(&move_selected_action);

        // Sort connections action
        let sort_action = gio::SimpleAction::new("sort-connections", None);
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        sort_action.connect_activate(move |_, _| {
            Self::sort_connections(&state_clone, &sidebar_clone);
        });
        window.add_action(&sort_action);

        // Sort recent action
        let sort_recent_action = gio::SimpleAction::new("sort-recent", None);
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        sort_recent_action.connect_activate(move |_, _| {
            Self::sort_recent(&state_clone, &sidebar_clone);
        });
        window.add_action(&sort_recent_action);
    }
}

/// Updates the broadcast toggle button's visibility and state based on the
/// active tab. Hidden if the tab has no split layout (or only 1 active pane),
/// otherwise shown with the toggle reflecting the split's current broadcast
/// flag. When broadcast is on, also adds a `.broadcasting` CSS class so the
/// button gets a visible accent (defined in `assets/style.css`).
pub(super) fn update_broadcast_toggle_state(
    notebook: &SharedNotebook,
    bridges: &SessionSplitBridges,
    toggle: &gtk4::ToggleButton,
    action: &gio::SimpleAction,
) {
    let Some(session_id) = notebook.get_active_session_id() else {
        tracing::debug!("update_broadcast_toggle_state: no active session, hiding toggle");
        toggle.set_visible(false);
        toggle.remove_css_class("broadcasting");
        action.set_enabled(false);
        return;
    };

    let bridge = bridges.borrow().get(&session_id).cloned();
    // Broadcast mirrors VTE `commit` signals, so the toggle is meaningful only
    // when the split holds ≥2 terminal sessions (R8.3) and the focused panel is
    // itself a terminal — an embedded viewer in focus hides it (R8.2).
    let show_toggle = bridge.as_ref().is_some_and(|b| {
        let focused_is_embedded = b
            .get_focused_session()
            .is_some_and(|sid| b.get_terminal(sid).is_none());
        b.terminal_sessions().len() >= 2 && !focused_is_embedded
    });
    match bridge {
        Some(b) if show_toggle => {
            let active = b.broadcast_active.get();
            tracing::debug!(
                "update_broadcast_toggle_state: showing toggle for session {} (terminal_sessions={}, broadcast_active={})",
                session_id,
                b.terminal_sessions().len(),
                active
            );
            toggle.set_visible(true);
            toggle.set_active(active);
            if active {
                toggle.add_css_class("broadcasting");
            } else {
                toggle.remove_css_class("broadcasting");
            }
            action.set_state(&active.to_variant());
            action.set_enabled(true);
        }
        Some(b) => {
            tracing::debug!(
                "update_broadcast_toggle_state: hiding toggle — session {} has {} terminal session(s) / embedded_panel={}",
                session_id,
                b.terminal_sessions().len(),
                b.has_embedded_panel()
            );
            toggle.set_visible(false);
            toggle.remove_css_class("broadcasting");
            action.set_enabled(false);
        }
        None => {
            tracing::debug!(
                "update_broadcast_toggle_state: hiding toggle — no bridge for session {} (bridges count={})",
                session_id,
                bridges.borrow().len()
            );
            toggle.set_visible(false);
            toggle.remove_css_class("broadcasting");
            action.set_enabled(false);
        }
    }
}

/// Refreshes the broadcast toggle by looking up the action on the given window.
/// Used by other modules (e.g. split_view_actions) that don't have direct
/// access to the action handle but do have the window reference.
pub(super) fn refresh_broadcast_toggle(
    window: &adw::ApplicationWindow,
    notebook: &SharedNotebook,
    bridges: &SessionSplitBridges,
    toggle: &gtk4::ToggleButton,
) {
    use gtk4::prelude::*;
    let Some(action) = window
        .lookup_action("toggle-broadcast")
        .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
    else {
        return;
    };
    update_broadcast_toggle_state(notebook, bridges, toggle, &action);
}

/// Wires a single split-view session into the broadcast mirroring chain.
///
/// Idempotent: if the session is already in `broadcast_wired_sessions`, this
/// is a no-op. Safe to call from any code path that introduces a new session
/// into the split (initial enable, Select Tab placement, drop-target).
///
/// The handler uses `bridge.broadcast_active` as a guard so it is a no-op
/// while broadcast is off, and a SHARED `broadcast_busy` re-entrancy guard
/// on the bridge prevents the `feed_child → commit → feed_child` cascade
/// across all wired sessions (otherwise each commit handler would have its
/// own per-instance flag and characters would be doubled when text is fed
/// back into the source terminal's neighbours).
pub(super) fn wire_broadcast_for_session(
    bridge: &std::rc::Rc<crate::split_view::SplitViewBridge>,
    notebook: &SharedNotebook,
    sid: uuid::Uuid,
) {
    // Broadcast mirrors VTE `commit` signals; embedded RDP/VNC/SPICE sessions
    // have no terminal, so never wire them — mirroring stays terminal-only
    // (R8.1, R8.4, R8.5).
    if bridge.get_terminal(sid).is_none() {
        tracing::debug!("wire_broadcast_for_session: skipping non-terminal session {sid}");
        return;
    }
    if bridge.broadcast_wired_sessions.borrow().contains(&sid) {
        return;
    }
    bridge.broadcast_wired_sessions.borrow_mut().insert(sid);

    let bridge_for_cb = bridge.clone();
    let notebook_for_cb = notebook.clone();

    notebook.connect_commit(sid, move |text| {
        // Text RustConn sends itself (auto-login, expect answers, macros,
        // snippets) is not what the user typed and must not be mirrored.
        if crate::terminal::script_recorder::in_automated_send() {
            return;
        }
        if !bridge_for_cb.broadcast_active.get() {
            return;
        }
        // The handler stays connected to the terminal for the rest of the
        // session's life — there is no unwire step — so a session that has left
        // this split (pane closed, popped back to its own tab, moved into
        // another split) would otherwise keep mirroring its keystrokes into a
        // layout it no longer belongs to.
        if !bridge_for_cb.is_session_displayed(sid) {
            return;
        }
        if bridge_for_cb.broadcast_busy.get() {
            return;
        }
        // A panel taken out of the broadcast is out both ways: what is typed
        // in it stays in it, and it receives nothing typed elsewhere. Typing
        // and pasting both arrive here as `commit`.
        let targets = bridge_for_cb.broadcast_targets(sid);
        if targets.is_empty() {
            return;
        }
        bridge_for_cb.broadcast_busy.set(true);
        for target_id in targets {
            notebook_for_cb.send_text_to_session(target_id, text);
        }
        bridge_for_cb.broadcast_busy.set(false);
    });
}
