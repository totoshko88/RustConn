//! Split view window actions (split, unsplit, resize, navigate panes)
//!
//! Extracted from `window/mod.rs` to reduce module complexity.

use super::*;

/// Whether joining would put the first Production session into a split whose
/// Broadcast is already on.
///
/// Enabling Broadcast asks for confirmation when a Production pane takes part;
/// adding the pane afterwards must not skip that question. Placement is
/// synchronous, so it is refused instead of asked.
const fn joining_adds_first_production(
    broadcast_active: bool,
    production_before: usize,
    incoming_production: usize,
) -> bool {
    broadcast_active
        && !rustconn_core::models::broadcast_needs_production_confirmation(production_before)
        && rustconn_core::models::broadcast_needs_production_confirmation(incoming_production)
}

/// Reports whether a "Select Tab" placement must be refused, and says why.
///
/// Asked **before** the session's widget is resolved and reparented: once
/// `move_session_to_panel` has run, a refusal can only report corruption instead
/// of preventing it. Both pickers already filter these sessions out, so this
/// guards any other route into the commit callback — a detached session above all
/// (issue #236).
fn refuses_split_placement(
    notebook: &SharedNotebook,
    session_id: Uuid,
    orientation: &'static str,
) -> bool {
    if notebook.may_place_in_split(session_id) {
        return false;
    }
    tracing::warn!(
        session = %session_id,
        orientation,
        detached = notebook.is_detached(session_id),
        "Select Tab refused: session cannot be placed in a split"
    );
    true
}

/// Wires the callbacks behind a split layout's panel buttons and context menu.
///
/// Both entry points need the same "focus this pane first, then let the window
/// action work on it" behaviour, so they are wired together: `win.close-pane`
/// for the × button and "Close Pane", `win.pop-pane-to-tab` for the
/// "Move to Own Tab" button and menu item (issue #252). Focusing is what makes
/// an action target the panel the user pointed at — the panel's own focus
/// gesture declines clicks that land on a button.
///
/// The pane menus also ask the notebook whether a pane's session has ended, so
/// Reconnect is offered on an ended session only. The notebook is held weakly,
/// so the bridge's menus never keep it alive.
pub(super) fn wire_panel_action_callbacks(bridge: &Rc<SplitViewBridge>, notebook: &SharedNotebook) {
    let notebook_weak = Rc::downgrade(notebook);
    bridge.setup_pane_menu_state(move |session_id| {
        notebook_weak
            .upgrade()
            .is_some_and(|notebook| notebook.is_session_disconnected(session_id))
    });

    let focus_pane = {
        let bridge = Rc::clone(bridge);
        move |pane_uuid: Uuid| {
            bridge.set_focused_pane(Some(pane_uuid));

            // Update focus styling via the adapter
            if let Some(panel_id) = bridge.get_panel_id_for_uuid(pane_uuid)
                && let Err(e) = bridge.adapter_set_focus(panel_id)
            {
                tracing::warn!("Failed to set focus on panel: {}", e);
            }
        }
    };
    bridge.setup_close_panel_callback(focus_pane.clone());
    bridge.setup_pop_panel_callback(focus_pane.clone());
    bridge.setup_detach_panel_callback(focus_pane.clone());
    bridge.setup_reconnect_panel_callback(focus_pane);
}

/// Wires the empty panel's "Local Shell" button for one split layout.
///
/// Select Tab moves a session that already exists; this starts one. The order
/// matters: creating a session also selects its new tab, and
/// [`PanelPlacement::place`] then parks that tab away, at which point
/// `AdwTabView` picks whatever page happens to be next. Restoring the tab the
/// split lives on is therefore part of the operation, not a nicety — without it
/// the user is thrown out of the split they were working in.
fn wire_new_shell_button(placement: PanelPlacement, state: SharedAppState) {
    let bridge = Rc::clone(&placement.bridge);
    bridge.setup_new_shell_callback(move |panel_uuid| {
        let notebook = &placement.notebook;
        // The tab hosting this split, which the new session is about to steal
        // selection from.
        let host_tab = notebook.get_active_session_id();

        let session_id = MainWindow::spawn_local_shell(notebook, Some(&state), None);
        tracing::debug!(%session_id, %panel_uuid, "local shell requested for an empty panel");

        if !placement.place(panel_uuid, session_id) {
            // The session is alive in its own tab, which is a usable outcome —
            // leave the user on it rather than hiding it behind the split.
            tracing::warn!(
                %session_id,
                "local shell could not be placed in the panel; it stays in its own tab"
            );
            return;
        }

        // Defer the tab restore + focus grab to the next idle, after GTK has
        // finished reparenting the freshly spawned VTE into the pane.
        //
        // `place()` has just moved the terminal into the split via
        // `move_session_to_panel` (`set_panel_content` → `unparent` then
        // re-`append` under a new overlay) and parked its standalone tab. Doing
        // `switch_to_tab` + `grab_focus` on that terminal *in the same tick*
        // raced GTK's own teardown of the old parent's surface: GTK was left
        // dispatching a Wayland event against a `wl_proxy` whose surface had
        // already been destroyed, and `wl_proxy_get_version` on it crashed the
        // process with SIGSEGV (confirmed by backtrace — the faulting stack is
        // entirely inside libgtk-4/libwayland-client, no RustConn frame). This
        // only bit the Local Shell path because it spawns *and* reparents a new
        // VTE in one gesture; Select Tab moves an already-settled widget. One
        // idle hop lets GTK settle the reparent and drop the stale proxy before
        // we touch focus, which breaks the race. The widgets are resolved
        // inside the idle (weakly, via the bridge) so a session closed in the
        // meantime is a no-op, not a second dangling reference.
        let notebook = Rc::clone(&placement.notebook);
        let bridge = Rc::clone(&placement.bridge);
        glib::idle_add_local_once(move || {
            if let Some(host_tab) = host_tab {
                notebook.switch_to_tab(host_tab);
            }
            // The user asked for a shell here, so put the cursor here.
            if let Err(e) = bridge.focus_pane(panel_uuid) {
                tracing::debug!(%panel_uuid, "could not focus the new pane: {e}");
            }
            if let Some(widget) = bridge.content_widget(session_id) {
                widget.grab_focus();
            }
        });
    });
}

/// Wires a tab dragged from the tab bar onto one of this layout's panels.
///
/// The panel's drop target hands over the dragged page; once libadwaita has put
/// the tab back in its own view (`terminal::claim_tab_drop`) the session goes
/// through [`PanelPlacement::place`] like a Select Tab pick. That path only fills
/// an empty panel, so a drop on an occupied one, or of a tab that holds a split
/// itself, leaves the tab where it is and says so. A page that is not one of this
/// window's tabs (dragged from another window) is not claimed.
fn wire_tab_drop(placement: PanelPlacement) {
    let bridge = Rc::clone(&placement.bridge);
    bridge.setup_tab_drop_callback(move |panel_uuid, page| {
        let Some(session_id) = placement
            .notebook
            .sessions_map()
            .borrow()
            .iter()
            .find_map(|(sid, p)| (p == page).then_some(*sid))
        else {
            return;
        };
        let placement = placement.clone();
        crate::terminal::claim_tab_drop(page, move || {
            // A tab that holds a split cannot also be a pane of one.
            let owns_split = placement.bridges.borrow().contains_key(&session_id);
            if owns_split || !placement.place(panel_uuid, session_id) {
                crate::toast::show_warning_toast_on_active_window(&crate::i18n::i18n(
                    "Some tabs could not be added to the split.",
                ));
            }
        });
    });
}

/// Everything a session needs done to it to become a pane's content.
///
/// Three routes lead here — Select Tab in a horizontal split, Select Tab in a
/// vertical one, and the empty panel's Local Shell button — and every step below
/// is load-bearing. Skip the tab park and a dead placeholder tab is left in the
/// tab bar; skip the bridge registration and the pane is invisible to the
/// clipboard and broadcast lookups; skip the monitoring suspend and a collector
/// keeps polling a session that no longer has a tab of its own. Keeping one copy
/// is also the point: the two Select Tab paths held near-identical copies, and
/// [#252](https://github.com/totoshko88/RustConn/issues/252) was a fix applied to
/// one of them and not the other.
///
/// Cloneable because the callbacks that use it must be: the bridge re-registers
/// them whenever a layout is rebuilt.
#[derive(Clone)]
struct PanelPlacement {
    notebook: SharedNotebook,
    /// The layout the session is joining.
    bridge: Rc<SplitViewBridge>,
    bridges: SessionSplitBridges,
    monitoring: Rc<MonitoringCoordinator>,
    /// Re-evaluates the broadcast toggle once the pane count changes.
    refresh_broadcast: Rc<dyn Fn()>,
    /// Where the placement came from, for the log only.
    origin: &'static str,
}

impl PanelPlacement {
    /// Moves `session_id` into the panel and completes the bookkeeping.
    ///
    /// Returns `false` when the session was refused or could not be moved, in
    /// which case nothing has changed.
    fn place(&self, panel_uuid: Uuid, session_id: Uuid) -> bool {
        let origin = self.origin;
        tracing::debug!(%session_id, %panel_uuid, origin, "placing session in panel");

        // Never overwrite a session that already sits in the panel: the move
        // would drop it from the layout without any message.
        if !self.bridge.is_pane_empty(panel_uuid) {
            tracing::warn!(%session_id, %panel_uuid, origin, "panel is not empty");
            return false;
        }

        // Refuse before anything moves — see `refuses_split_placement`.
        if refuses_split_placement(&self.notebook, session_id, origin) {
            return false;
        }

        // Resolve the display widget BEFORE detaching the session from any other
        // layout. The widget comes from the notebook — terminal or embedded
        // viewer — rather than from the bridge's own map. If it cannot be
        // resolved we must bail while the session is still intact: clearing it
        // from its previous split first and only then discovering we cannot
        // place it would leave the session displayed nowhere (it "was offered
        // but never appeared"). Picking a session already in another split is
        // additionally prevented upstream in the Select Tab picker; this
        // ordering is the defence-in-depth for any other move path.
        let Some(content) = self.notebook.get_session_display_widget(session_id) else {
            tracing::warn!(%session_id, origin, "no content widget for session");
            return false;
        };

        // Broadcast already on: the Production confirmation was given (or not
        // needed) for the current members only. Refuse before anything moves.
        if self.bridge.broadcast_active.get() {
            let members = self.bridge.active_sessions();
            if joining_adds_first_production(
                true,
                super::group_broadcast::production_session_count(&self.notebook, &members),
                super::group_broadcast::production_session_count(&self.notebook, &[session_id]),
            ) {
                tracing::warn!(%session_id, origin, "Production session refused: split Broadcast is on");
                crate::toast::show_warning_toast_on_active_window(&crate::i18n::i18n(
                    "Turn off Broadcast before adding a Production session to this split.",
                ));
                return false;
            }
        }

        self.clear_from_other_layouts(session_id);

        let color_index = match self
            .bridge
            .move_session_to_panel(panel_uuid, session_id, &content)
        {
            Ok(color_index) => color_index,
            Err(e) => {
                tracing::warn!(%session_id, %panel_uuid, origin, "failed to move session to panel: {e}");
                return false;
            }
        };

        self.bridges
            .borrow_mut()
            .insert(session_id, Rc::clone(&self.bridge));
        self.notebook.set_tab_split_color(session_id, color_index);

        // The session lives in this split now, so its standalone tab would only
        // clutter the tab bar and the Tab Overview.
        self.notebook.park_session_tab(session_id);
        self.monitoring.suspend_monitoring(session_id);

        tracing::debug!(
            %session_id,
            %panel_uuid,
            color_index,
            origin,
            "session placed in panel"
        );

        // Update the panel header with the connection name (issue #277).
        // The session is not in the bridge's internal `sessions` map (move does
        // not register it), so we resolve the name from the notebook.
        if let Some(info) = self.notebook.get_session_info(session_id) {
            let name = self
                .notebook
                .session_environment_badge(session_id)
                .map_or_else(
                    || info.name.clone(),
                    |badge| {
                        format!(
                            "{badge}{}{}",
                            rustconn_core::tab_title::ENVIRONMENT_SEPARATOR,
                            info.name
                        )
                    },
                );
            self.bridge
                .set_panel_label_by_uuid(panel_uuid, session_id, &name, &info.protocol);
        }

        // The layout now has one more occupied pane, so the broadcast toggle may
        // need to appear.
        (self.refresh_broadcast)();

        // A session placed while broadcast is already on has to be wired at
        // once, or it would silently miss keystroke mirroring until broadcast is
        // switched off and on again.
        if self.bridge.broadcast_active.get() {
            super::navigation_actions::wire_broadcast_for_session(
                &self.bridge,
                &self.notebook,
                session_id,
            );
        }

        // Deliberately no `switch_to_tab`: the session is displayed inside this
        // tab's split, and switching would navigate away from the split widget.
        true
    }

    /// Removes the session from whatever other layout was showing it.
    ///
    /// A session can only be in one pane at a time, and the layout it is leaving
    /// keeps its colour indicator otherwise.
    fn clear_from_other_layouts(&self, session_id: Uuid) {
        let bridges = self.bridges.borrow();
        for (owner, other) in bridges.iter() {
            if Rc::ptr_eq(other, &self.bridge) {
                continue;
            }
            if other.is_session_displayed(session_id) {
                tracing::debug!(
                    %session_id,
                    previous_owner = %owner,
                    origin = self.origin,
                    "clearing session from its previous split"
                );
                other.clear_session_from_panes(session_id);
                self.notebook.clear_tab_split_color(session_id);
                break;
            }
        }
    }
}

/// Enables `win.unsplit` only while the active tab holds a split layout.
///
/// Everything that reaches `win.unsplit` follows this state: `Ctrl+Shift+J`,
/// the "Remove Split" entries of the tab menu (`tab.unsplit` selects its page,
/// then activates this action) and the pane menu (bound to it directly), the
/// command palette and scripts. A disabled
/// action ignores activation, so none of them can act on a tab without a split.
/// Called whenever a layout changes and whenever another tab is selected.
fn refresh_unsplit_action(
    window: &adw::ApplicationWindow,
    notebook: &SharedNotebook,
    bridges: &SessionSplitBridges,
) {
    let Some(action) = window
        .lookup_action("unsplit")
        .and_downcast::<gio::SimpleAction>()
    else {
        return;
    };
    let is_split = notebook
        .get_active_session_id()
        .and_then(|session_id| bridges.borrow().get(&session_id).cloned())
        .is_some_and(|bridge| bridge.pane_count() > 1);
    action.set_enabled(is_split);
}

/// The window handles needed to take a split layout apart.
///
/// Grouped into one struct because three actions dismantle splits —
/// `win.unsplit`, `win.pop-pane-to-tab` and `win.close-pane` — and each would
/// otherwise capture the same five clones individually in its `'static` closure.
pub(super) struct SplitTeardown {
    notebook: SharedNotebook,
    bridges: SessionSplitBridges,
    monitoring: Rc<MonitoringCoordinator>,
    /// The window-global split view, hidden whenever a per-tab split collapses.
    global_split_view: SharedSplitView,
    /// The window-global split container, hidden alongside `global_split_view`.
    split_container: gtk4::Box,
}

impl SplitTeardown {
    /// Bundles the handles for a teardown run outside the split actions.
    ///
    /// The `on_split_cleanup` hook is stored inside the notebook, so it holds
    /// the notebook weakly and builds this per call from the upgraded handle.
    pub(super) fn new(
        notebook: SharedNotebook,
        bridges: SessionSplitBridges,
        monitoring: Rc<MonitoringCoordinator>,
        global_split_view: SharedSplitView,
        split_container: gtk4::Box,
    ) -> Self {
        Self {
            notebook,
            bridges,
            monitoring,
            global_split_view,
            split_container,
        }
    }

    /// Takes down the pane of a split guest whose session is closing.
    ///
    /// Same layout result as `win.close-pane`, for a guest closed by id from
    /// anywhere (the sidebar's Close, the session manager, a script, a cluster
    /// disconnect, a clean exit): the pane goes away instead of staying as an
    /// empty slot, and a layout left with one session collapses back into an
    /// ordinary tab. The session itself is torn down by the caller's
    /// `close-page`.
    pub(super) fn remove_guest_pane(&self, bridge: &Rc<SplitViewBridge>, guest: Uuid) {
        let removed_all = bridge.close_session_from_panes(guest);
        match bridge.owner_session() {
            Some(owner) if Self::is_spent(bridge, removed_all) => {
                self.collapse(owner, bridge, Some(guest));
            }
            // Removing a panel rebuilds the layout's widget tree empty, so put
            // the surviving sessions' widgets back.
            _ => bridge.restore_panel_contents(),
        }
    }

    /// Looks up the split layout of the active tab, if it has one.
    ///
    /// Returns the owning session id together with a *cloned* `Rc` so no borrow
    /// on `bridges` is held: [`Self::collapse`] takes `borrow_mut` on the same
    /// map, and returning a session to its tab re-enters the notebook, whose
    /// `close-page` handler borrows it too.
    fn active_split(&self) -> Option<(Uuid, Rc<SplitViewBridge>)> {
        let owner = self.notebook.get_active_session_id()?;
        let bridge = self.bridges.borrow().get(&owner).cloned()?;
        Some((owner, bridge))
    }

    /// Returns the sessions currently shown in the layout's panes.
    fn displayed(bridge: &SplitViewBridge) -> Vec<Uuid> {
        bridge
            .pane_ids()
            .iter()
            .filter_map(|&pane_id| bridge.get_pane_session(pane_id))
            .collect()
    }

    /// Returns a session that was living in a split panel to its own tab.
    ///
    /// The live widget is moved, never rebuilt: `reparent_terminal_to_tab`
    /// recreates the standalone tab a split guest gave up when it was parked and
    /// re-parents the same instance into it, so the PTY, the child process and an
    /// embedded viewer's protocol connection all survive. The split colour
    /// indicator is dropped and monitoring, suspended when the session entered
    /// the split, resumes against the *new* container.
    fn return_to_tab(&self, session_id: Uuid) {
        self.notebook.clear_tab_split_color(session_id);
        self.notebook.reparent_terminal_to_tab(session_id);
        if self.monitoring.is_suspended(session_id)
            && let Some(container) = self.notebook.get_session_container(session_id)
        {
            self.monitoring.resume_monitoring(session_id, &container);
        }
    }

    /// Dismantles a split layout, returning every session in it to its own tab.
    ///
    /// `departing` names a session the caller handles itself — the pane being
    /// popped out, or the one `win.close-pane` is about to terminate — so it is
    /// skipped here instead of being processed twice.
    ///
    /// The owner goes last: its `switch_to_single` clears the tab container that
    /// holds the bridge widget, so the guests come out of a tree that is still
    /// attached.
    fn collapse(&self, owner: Uuid, bridge: &Rc<SplitViewBridge>, departing: Option<Uuid>) {
        let mut returning: Vec<Uuid> = Self::displayed(bridge)
            .into_iter()
            .filter(|&sid| sid != owner && Some(sid) != departing)
            .collect();
        // The owner is normally in a pane, but its pane may already have been
        // cleared; it always needs its content rebuilt regardless, because the
        // bridge widget is what its tab currently shows.
        if Some(owner) != departing {
            returning.push(owner);
        }

        tracing::debug!(
            owner = %owner,
            ?departing,
            ?returning,
            "collapsing split layout"
        );

        // Broadcast dies with the layout: the per-terminal `commit` handlers stay
        // connected for the life of each session and read this flag, so leaving
        // it set would keep mirroring into a split that no longer exists.
        bridge.broadcast_active.set(false);

        // Clear the "wired" set so a session entering a *different* split later
        // is properly re-wired for the new bridge. The old handler stays
        // connected but becomes inert (is_session_displayed returns false).
        bridge.broadcast_wired_sessions.borrow_mut().clear();

        for session_id in &returning {
            self.return_to_tab(*session_id);
        }

        bridge.widget().set_visible(false);
        self.global_split_view.widget().set_visible(false);
        self.split_container.set_visible(false);
        self.notebook.show_tab_view_content();

        // Drop the bridge entry of every participant. `get_or_create_session_bridge`
        // reuses whatever it finds, so a stale entry would make the next split on
        // any of these sessions reuse this hidden, half-wired layout.
        let mut bridges = self.bridges.borrow_mut();
        bridges.remove(&owner);
        for session_id in &returning {
            bridges.remove(session_id);
        }
        if let Some(departing) = departing {
            bridges.remove(&departing);
        }
        drop(bridges);

        // The owner's tab is an ordinary tab again, named after its own session
        // (issue #421).
        self.notebook.clear_split_tab_title(owner);
    }

    /// Reports whether a layout has stopped being a split after a pane removal.
    ///
    /// One pane holding one session is an ordinary tab, so it collapses rather
    /// than leaving the user with a single-pane "split".
    fn is_spent(bridge: &SplitViewBridge, removed_last_panel: bool) -> bool {
        let remaining = Self::displayed(bridge);
        removed_last_panel
            || bridge.is_empty()
            || (bridge.pane_count() == 1 && remaining.len() == 1)
    }
}

impl MainWindow {
    /// Clones the handles the split-teardown actions need.
    ///
    /// Called once per action so each `'static` closure owns its own set.
    fn split_teardown(&self) -> SplitTeardown {
        SplitTeardown {
            notebook: self.terminal_notebook.clone(),
            bridges: self.session_split_bridges.clone(),
            monitoring: Rc::clone(&self.monitoring),
            global_split_view: self.split_view.clone(),
            split_container: self.split_container.clone(),
        }
    }

    pub(crate) fn setup_split_view_actions(&self, window: &adw::ApplicationWindow) {
        // Helper function to get or create a split bridge for a session
        // Each tab maintains its own independent split layout
        // A session gets its own bridge when it initiates a split.
        // If the session is already displayed in another bridge, we still create
        // a new bridge for it (the session will be moved to the new bridge).
        fn get_or_create_session_bridge(
            session_id: Uuid,
            session_split_bridges: &SessionSplitBridges,
            color_pool: &SharedColorPool,
            notebook: &SharedNotebook,
        ) -> Rc<SplitViewBridge> {
            let mut bridges = session_split_bridges.borrow_mut();
            // Check if this session already owns a bridge
            if let Some(bridge) = bridges.get(&session_id) {
                // Session already has its own bridge - use it
                tracing::debug!(
                    "get_or_create_session_bridge: REUSING existing bridge for session {:?}, \
                     pool_ptr={:p}, pool_allocated={}",
                    session_id,
                    &*color_pool.borrow(),
                    color_pool.borrow().allocated_count()
                );
                bridge.clone()
            } else {
                // Create a new bridge for this session with the shared color pool
                // This ensures different split containers get different colors
                tracing::debug!(
                    "get_or_create_session_bridge: CREATING new bridge for session {:?}, \
                     pool_ptr={:p}, pool_allocated={}",
                    session_id,
                    &*color_pool.borrow(),
                    color_pool.borrow().allocated_count()
                );
                // The terminal map is shared with the notebook rather than left
                // empty: the bridge uses it to tell a terminal session from an
                // embedded RDP/VNC viewer, and an empty map answers "embedded"
                // for everything — which is what kept keystroke broadcast
                // permanently unavailable.
                let new_bridge = Rc::new(SplitViewBridge::with_shared_terminals_and_color_pool(
                    notebook.shared_terminals(),
                    Rc::clone(color_pool),
                ));
                // This session asked for the split, so its tab is where the
                // layout widget lives. Everything placed into the layout later is
                // a guest, and the difference decides what closing a tab does to
                // the layout — see `SplitViewBridge::is_owned_by`.
                new_bridge.set_owner_session(session_id);
                // That tab is named after the focused pane, whatever protocol
                // the pane shows (issue #421). The listener holds the notebook,
                // not the bridge, so no cycle runs through the bridge.
                let notebook_for_title = notebook.clone();
                new_bridge.set_title_listener(Rc::new(move |source| {
                    notebook_for_title.update_split_tab_title(source);
                    super::detach_actions::retitle_split_window(&notebook_for_title, source);
                }));
                bridges.insert(session_id, new_bridge.clone());
                new_bridge
            }
        }

        // Helper closure that refreshes the broadcast toggle button state and
        // whether `win.unsplit` (Ctrl+Shift+J, the menus' and the command
        // palette's Remove Split) is enabled. Cloned into every callback that may change a split's
        // session count (split, unsplit, close pane, move to panel) so both
        // reflect the active tab's split layout. Workspace restore and "Split
        // with Other Tabs…" split through `win.split-*`, so they land here too;
        // closing or moving a tab changes the selected page, which the
        // `selected_page_notify` handler next to `win.unsplit` covers.
        //
        // It also drives a one-shot discoverability toast: the very first
        // time a split has ≥2 active panels in this app session we tell the
        // user that broadcast is now an option. The flag lives on
        // `MainWindow::broadcast_hint_shown` and is not persisted.
        let refresh_broadcast: Rc<dyn Fn()> = {
            let window_weak = window.downgrade();
            let notebook = self.terminal_notebook.clone();
            let bridges = self.session_split_bridges.clone();
            let toggle = self.broadcast_toggle.clone();
            let toast_overlay = self.toast_overlay.clone();
            let hint_shown = self.broadcast_hint_shown.clone();
            Rc::new(move || {
                if let Some(win) = window_weak.upgrade() {
                    super::navigation_actions::refresh_broadcast_toggle(
                        &win, &notebook, &bridges, &toggle,
                    );
                    refresh_unsplit_action(&win, &notebook, &bridges);

                    // First-time hint: only when the toggle just became
                    // visible (i.e. a split with ≥2 active panels exists)
                    // and we haven't shown the hint yet this session.
                    if !hint_shown.get() && toggle.is_visible() {
                        hint_shown.set(true);
                        let hint = crate::i18n::i18n(
                            "Tip: press Ctrl+Shift+B or use the Broadcast button to mirror keystrokes across split panes",
                        );
                        let toast = crate::toast::plain_toast(&hint);
                        toast.set_timeout(6);
                        toast_overlay.widget().add_toast(toast);
                    }
                }
            })
        };

        // Split horizontal action
        let split_horizontal_action = gio::SimpleAction::new("split-horizontal", None);
        let session_bridges = self.session_split_bridges.clone();
        let notebook_for_split_h = self.terminal_notebook.clone();
        // Needed by the panel's Local Shell button, which reads the configured
        // shell command out of settings.
        let state_h = self.state.clone();
        let split_container_h = self.split_container.clone();
        let global_split_view_h = self.split_view.clone();
        let color_pool_h = self.global_color_pool.clone();
        let window_weak_h = window.downgrade();
        let monitoring_h = self.monitoring.clone();
        let refresh_broadcast_h = refresh_broadcast.clone();
        split_horizontal_action.connect_activate(move |_, _| {
            // Get current active session before splitting
            let Some(current_session) = notebook_for_split_h.get_active_session_id() else {
                return; // No active session to split
            };

            // Gate split on the session's eligibility rather than a hardcoded
            // protocol allowlist: VTE terminals and in-process embedded viewers
            // (RDP/VNC/SPICE) are Embeddable; external-process viewers are declined.
            match notebook_for_split_h.split_eligibility(current_session) {
                crate::terminal::SplitEligibility::Embeddable => {}
                crate::terminal::SplitEligibility::ExternalViewer => {
                    tracing::debug!(
                        "split-horizontal: session {:?} uses an external viewer, declining split",
                        current_session
                    );
                    if let Some(win) = window_weak_h.upgrade() {
                        crate::toast::show_toast_on_window(
                            &win,
                            &crate::i18n::i18n("Split view is not available for external-viewer sessions. Switch this connection to embedded mode to use split."),
                            crate::toast::ToastType::Warning,
                        );
                    }
                    return;
                }
                crate::terminal::SplitEligibility::None => return,
            }

            tracing::debug!("split-horizontal: splitting session {:?}", current_session);

            // Get or create a split bridge for this session (with shared color pool)
            let split_view = get_or_create_session_bridge(
                current_session,
                &session_bridges,
                &color_pool_h,
                &notebook_for_split_h,
            );

            // Apply the pane labels setting from current config (issue #277).
            if let Ok(s) = state_h.try_borrow() {
                split_view.set_show_pane_labels(s.settings().ui.show_split_pane_labels);
                split_view.set_hide_hover_controls(s.settings().ui.hide_split_pane_hover_controls);
            }

            // Wire the content provider so the bridge can place any session's
            // display widget (VTE terminal or embedded RDP/VNC/SPICE viewer)
            // through the uniform content-widget path.
            let notebook_for_content_provider_h = notebook_for_split_h.clone();
            split_view.set_content_provider(Rc::new(move |sid| {
                notebook_for_content_provider_h.get_session_display_widget(sid)
            }));

            // Check if this is the first split (bridge has only 1 panel)
            // If bridge already has multiple panels, we don't need to show the current session
            // because restore_panel_contents() already restored all terminals
            let is_first_split = split_view.pane_count() == 1;

            // Clone for close callback
            let sv_for_close = split_view.clone();
            if let Some((new_pane_id, new_color_index, original_color_index)) = split_view
                .split_with_close_callback(SplitDirection::Horizontal, move || {
                    let _ = sv_for_close.close_pane();
                })
            {
                tracing::debug!(
                    "split-horizontal: session {:?} got original_color={}, new_color={}, \
                     is_first_split={}",
                    current_session,
                    original_color_index,
                    new_color_index,
                    is_first_split
                );

                let notebook = notebook_for_split_h.clone();
                let notebook_for_drop = notebook_for_split_h.clone();
                let sv_for_click = split_view.clone();

                // Per spec: Split transforms current tab into Container Tab
                // Only show current session in the original pane if this is the FIRST split
                // For subsequent splits, restore_panel_contents() already restored all terminals
                if is_first_split {
                    // Ensure session is registered in split_view
                    if let Some(info) = notebook_for_split_h.get_session_info(current_session) {
                        split_view.add_session(info);
                    }
                    // Show in the focused (original) pane
                    let _ = split_view.show_session(current_session);

                    // Use the original pane's color (properly allocated during split)
                    split_view.set_session_color(current_session, original_color_index);
                    notebook_for_split_h.set_tab_split_color(current_session, original_color_index);
                    tracing::debug!(
                        "split-horizontal: applied color {} to tab for session {:?}",
                        original_color_index,
                        current_session
                    );

                    // Suspend monitoring — bar is not visible in split view
                    monitoring_h.suspend_monitoring(current_session);
                }

                // Place split view widget inside the TabPage via TabPageContainer
                split_view.widget().set_vexpand(true);
                split_view.widget().set_hexpand(true);
                notebook_for_split_h.switch_tab_to_split(current_session, split_view.widget());

                // Also hide global split view (we're using per-tab now)
                global_split_view_h.widget().set_visible(false);
                split_container_h.set_visible(false);

                // Setup drop target for the new (empty) pane
                let sv_for_drop = split_view.clone();
                split_view.setup_pane_drop_target_with_callbacks(
                    new_pane_id,
                    move |session_id| {
                        let info = notebook.get_session_info(session_id)?;
                        let terminal = notebook.get_terminal(session_id);
                        Some((info, terminal))
                    },
                    move |session_id, color_index| {
                        // Store session color in split_view for tracking
                        sv_for_drop.set_session_color(session_id, color_index);
                        // Set tab color indicator when session is dropped into pane
                        notebook_for_drop.set_tab_split_color(session_id, color_index);
                    },
                );

                // Setup click handlers for ALL panes (both original and new)
                // This ensures focus rectangle moves correctly when clicking any pane
                let sv_for_focus = sv_for_click.clone();
                let sv_for_session = sv_for_click.clone();
                let sv_for_terminal = sv_for_click.clone();
                sv_for_click.setup_all_panel_click_handlers(move |clicked_pane_uuid| {
                    // Update the bridge's focused pane state (handles all focus styling)
                    sv_for_focus.set_focused_pane(Some(clicked_pane_uuid));
                    // Get session_id from the clicked pane via adapter
                    let session_to_focus = sv_for_session.get_pane_session(clicked_pane_uuid);
                    // Grab focus on the terminal in the clicked pane.
                    // Do NOT call switch_to_tab() here — the split widget lives on the
                    // split-owner's TabPage. Switching to another session's tab would
                    // navigate away from the split widget and make the content disappear.
                    if let Some(session_id) = session_to_focus
                        && let Some(widget) = sv_for_terminal.content_widget(session_id)
                    {
                        widget.grab_focus();
                    }
                });

                // Setup select tab callback for this per-session bridge
                let notebook_for_provider = notebook_for_split_h.clone();
                // Clone for provider closure
                let split_view_for_provider = split_view.clone();
                let split_colors_h = Rc::clone(notebook_for_split_h.split_colors());
                // Everything a placement needs, in one handle: the same sequence
                // serves this callback and the panel's Local Shell button.
                let placement_h = PanelPlacement {
                    notebook: notebook_for_split_h.clone(),
                    bridge: split_view.clone(),
                    bridges: session_bridges.clone(),
                    monitoring: monitoring_h.clone(),
                    refresh_broadcast: refresh_broadcast_h.clone(),
                    origin: "horizontal",
                };
                split_view.setup_select_tab_callback_with_provider(
                    move || {
                        // Get all sessions from the notebook, excluding those already in THIS split.
                        // Include VTE terminals and in-process embedded viewers (Embeddable);
                        // external-process viewers are excluded via eligibility (R4.3).
                        notebook_for_provider
                            .get_all_sessions()
                            .into_iter()
                            .filter(|s| {
                                matches!(
                                    notebook_for_provider.split_eligibility(s.id),
                                    crate::terminal::SplitEligibility::Embeddable
                                )
                            })
                            // A detached session's widget lives in its own
                            // window; offering it here would rip it out and
                            // leave an empty window behind (issue #236). Same
                            // predicate the commit callback refuses with.
                            .filter(|s| notebook_for_provider.may_place_in_split(s.id))
                            .map(|s| (s.id, s.name, s.protocol))
                            .filter(|(id, _, _)| !split_view_for_provider.is_session_displayed(*id))
                            .collect()
                    },
                    {
                        let placement = placement_h.clone();
                        move |panel_uuid, session_id| {
                            placement.place(panel_uuid, session_id);
                        }
                    },
                    split_colors_h,
                );

                // The panel's other way out of being empty: a fresh local shell.
                wire_tab_drop(placement_h.clone());
                wire_new_shell_button(placement_h, state_h.clone());

                // Wire the panel buttons and panel context menu
                wire_panel_action_callbacks(&split_view, &notebook_for_split_h);
            }

            // Layout changed — refresh the broadcast toggle so it reflects the
            // new session count of the active tab's split.
            refresh_broadcast_h();
        });
        window.add_action(&split_horizontal_action);

        // Split vertical action
        let split_vertical_action = gio::SimpleAction::new("split-vertical", None);
        let session_bridges_v = self.session_split_bridges.clone();
        let notebook_for_split_v = self.terminal_notebook.clone();
        // Needed by the panel's Local Shell button, which reads the configured
        // shell command out of settings.
        let state_v = self.state.clone();
        let split_container_v = self.split_container.clone();
        let global_split_view_v = self.split_view.clone();
        let color_pool_v = self.global_color_pool.clone();
        let window_weak_v = window.downgrade();
        let monitoring_v = self.monitoring.clone();
        let refresh_broadcast_v = refresh_broadcast.clone();
        split_vertical_action.connect_activate(move |_, _| {
            // Get current active session before splitting
            let Some(current_session) = notebook_for_split_v.get_active_session_id() else {
                return; // No active session to split
            };

            // Gate split on the session's eligibility rather than a hardcoded
            // protocol allowlist: VTE terminals and in-process embedded viewers
            // (RDP/VNC/SPICE) are Embeddable; external-process viewers are declined.
            match notebook_for_split_v.split_eligibility(current_session) {
                crate::terminal::SplitEligibility::Embeddable => {}
                crate::terminal::SplitEligibility::ExternalViewer => {
                    tracing::debug!(
                        "split-vertical: session {:?} uses an external viewer, declining split",
                        current_session
                    );
                    if let Some(win) = window_weak_v.upgrade() {
                        crate::toast::show_toast_on_window(
                            &win,
                            &crate::i18n::i18n("Split view is not available for external-viewer sessions. Switch this connection to embedded mode to use split."),
                            crate::toast::ToastType::Warning,
                        );
                    }
                    return;
                }
                crate::terminal::SplitEligibility::None => return,
            }

            tracing::debug!("split-vertical: splitting session {:?}", current_session);

            // Get or create a split bridge for this session (with shared color pool)
            let split_view = get_or_create_session_bridge(
                current_session,
                &session_bridges_v,
                &color_pool_v,
                &notebook_for_split_v,
            );

            // Apply the pane labels setting from current config (issue #277).
            if let Ok(s) = state_v.try_borrow() {
                split_view.set_show_pane_labels(s.settings().ui.show_split_pane_labels);
                split_view.set_hide_hover_controls(s.settings().ui.hide_split_pane_hover_controls);
            }

            // Wire the content provider so the bridge can place any session's
            // display widget (VTE terminal or embedded RDP/VNC/SPICE viewer)
            // through the uniform content-widget path.
            let notebook_for_content_provider_v = notebook_for_split_v.clone();
            split_view.set_content_provider(Rc::new(move |sid| {
                notebook_for_content_provider_v.get_session_display_widget(sid)
            }));

            // Check if this is the first split (bridge has only 1 panel)
            // If bridge already has multiple panels, we don't need to show the current session
            // because restore_panel_contents() already restored all terminals
            let is_first_split = split_view.pane_count() == 1;

            // Clone for close callback
            let sv_for_close = split_view.clone();
            if let Some((new_pane_id, new_color_index, original_color_index)) = split_view
                .split_with_close_callback(SplitDirection::Vertical, move || {
                    let _ = sv_for_close.close_pane();
                })
            {
                tracing::debug!(
                    "split-vertical: session {:?} got original_color={}, new_color={}, \
                     is_first_split={}",
                    current_session,
                    original_color_index,
                    new_color_index,
                    is_first_split
                );

                let notebook = notebook_for_split_v.clone();
                let notebook_for_drop = notebook_for_split_v.clone();
                let sv_for_click = split_view.clone();

                // Per spec: Split transforms current tab into Container Tab
                // Only show current session in the original pane if this is the FIRST split
                // For subsequent splits, restore_panel_contents() already restored all terminals
                if is_first_split {
                    // Ensure session is registered in split_view
                    if let Some(info) = notebook_for_split_v.get_session_info(current_session) {
                        split_view.add_session(info);
                    }
                    // Show in the focused (original) pane
                    let _ = split_view.show_session(current_session);

                    // Use the original pane's color (properly allocated during split)
                    split_view.set_session_color(current_session, original_color_index);
                    notebook_for_split_v.set_tab_split_color(current_session, original_color_index);
                    tracing::debug!(
                        "split-vertical: applied color {} to tab for session {:?}",
                        original_color_index,
                        current_session
                    );

                    // Suspend monitoring — bar is not visible in split view
                    monitoring_v.suspend_monitoring(current_session);
                }

                // Place split view widget inside the TabPage via TabPageContainer
                split_view.widget().set_vexpand(true);
                split_view.widget().set_hexpand(true);
                notebook_for_split_v.switch_tab_to_split(current_session, split_view.widget());

                // Also hide global split view (we're using per-tab now)
                global_split_view_v.widget().set_visible(false);
                split_container_v.set_visible(false);

                // Setup drop target for the new (empty) pane
                let sv_for_drop = split_view.clone();
                split_view.setup_pane_drop_target_with_callbacks(
                    new_pane_id,
                    move |session_id| {
                        let info = notebook.get_session_info(session_id)?;
                        let terminal = notebook.get_terminal(session_id);
                        Some((info, terminal))
                    },
                    move |session_id, color_index| {
                        // Store session color in split_view for tracking
                        sv_for_drop.set_session_color(session_id, color_index);
                        // Set tab color indicator when session is dropped into pane
                        notebook_for_drop.set_tab_split_color(session_id, color_index);
                    },
                );

                // Setup click handlers for ALL panes (both original and new)
                // This ensures focus rectangle moves correctly when clicking any pane
                let sv_for_focus = sv_for_click.clone();
                let sv_for_session = sv_for_click.clone();
                let sv_for_terminal = sv_for_click.clone();
                sv_for_click.setup_all_panel_click_handlers(move |clicked_pane_uuid| {
                    // Update the bridge's focused pane state (handles all focus styling)
                    sv_for_focus.set_focused_pane(Some(clicked_pane_uuid));
                    // Get session_id from the clicked pane via adapter
                    let session_to_focus = sv_for_session.get_pane_session(clicked_pane_uuid);
                    // Grab focus on the terminal in the clicked pane.
                    // Do NOT call switch_to_tab() here — the split widget lives on the
                    // split-owner's TabPage. Switching to another session's tab would
                    // navigate away from the split widget and make the content disappear.
                    if let Some(session_id) = session_to_focus
                        && let Some(widget) = sv_for_terminal.content_widget(session_id)
                    {
                        widget.grab_focus();
                    }
                });

                // Setup select tab callback for this per-session bridge
                let notebook_for_provider = notebook_for_split_v.clone();
                // Clone for provider closure
                let split_view_for_provider = split_view.clone();
                let split_colors_v = Rc::clone(notebook_for_split_v.split_colors());
                // Everything a placement needs, in one handle: the same sequence
                // serves this callback and the panel's Local Shell button.
                let placement_v = PanelPlacement {
                    notebook: notebook_for_split_v.clone(),
                    bridge: split_view.clone(),
                    bridges: session_bridges_v.clone(),
                    monitoring: monitoring_v.clone(),
                    refresh_broadcast: refresh_broadcast_v.clone(),
                    origin: "vertical",
                };
                split_view.setup_select_tab_callback_with_provider(
                    move || {
                        // Get all sessions from the notebook, excluding those already in THIS split.
                        // Include VTE terminals and in-process embedded viewers (Embeddable);
                        // external-process viewers are excluded via eligibility (R4.3).
                        notebook_for_provider
                            .get_all_sessions()
                            .into_iter()
                            .filter(|s| {
                                matches!(
                                    notebook_for_provider.split_eligibility(s.id),
                                    crate::terminal::SplitEligibility::Embeddable
                                )
                            })
                            // A detached session's widget lives in its own
                            // window; offering it here would rip it out and
                            // leave an empty window behind (issue #236). Same
                            // predicate the commit callback refuses with.
                            .filter(|s| notebook_for_provider.may_place_in_split(s.id))
                            .map(|s| (s.id, s.name, s.protocol))
                            .filter(|(id, _, _)| !split_view_for_provider.is_session_displayed(*id))
                            .collect()
                    },
                    {
                        let placement = placement_v.clone();
                        move |panel_uuid, session_id| {
                            placement.place(panel_uuid, session_id);
                        }
                    },
                    split_colors_v,
                );

                // The panel's other way out of being empty: a fresh local shell.
                wire_tab_drop(placement_v.clone());
                wire_new_shell_button(placement_v, state_v.clone());

                // Wire the panel buttons and panel context menu
                wire_panel_action_callbacks(&split_view, &notebook_for_split_v);
            }

            // Layout changed — refresh broadcast toggle.
            refresh_broadcast_v();
        });
        window.add_action(&split_vertical_action);

        // Close pane action
        let close_pane_action = gio::SimpleAction::new("close-pane", None);
        let teardown_close = self.split_teardown();
        let refresh_broadcast_close = refresh_broadcast.clone();
        close_pane_action.connect_activate(move |_, _| {
            if let Some((owner, bridge)) = teardown_close.active_split() {
                // The session in the focused pane — the one about to be closed.
                let departing = bridge.get_focused_session();

                tracing::debug!(
                    owner = %owner,
                    ?departing,
                    pane_count_before = bridge.pane_count(),
                    "close-pane: closing focused pane"
                );

                match bridge.close_pane() {
                    Ok(removed_last_panel) => {
                        if let Some(session_id) = departing {
                            teardown_close.notebook.clear_tab_split_color(session_id);
                        }

                        if SplitTeardown::is_spent(&bridge, removed_last_panel) {
                            teardown_close.collapse(owner, &bridge, departing);
                        } else {
                            // Panels remain — the rebuild emptied them, so put the
                            // surviving sessions' widgets back.
                            bridge.restore_panel_contents();
                        }

                        // Terminate the session whose pane was just closed: a split
                        // guest has no standalone tab to fall back to, so closing its
                        // pane closes the session. `win.pop-pane-to-tab` is the
                        // variant that keeps it alive (issue #252).
                        if let Some(session_id) = departing {
                            teardown_close.notebook.close_session(session_id);
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Failed to close pane: {}", e);
                    }
                }
            }

            // Layout changed — refresh broadcast toggle.
            refresh_broadcast_close();
        });
        window.add_action(&close_pane_action);

        // Remove the focused pane's session from the split without closing it:
        // the session goes back to its own tab with the connection intact
        // (issue #252).
        let pop_pane_action = gio::SimpleAction::new("pop-pane-to-tab", None);
        let teardown_pop = self.split_teardown();
        let refresh_broadcast_pop = refresh_broadcast.clone();
        pop_pane_action.connect_activate(move |_, _| {
            let Some((owner, bridge)) = teardown_pop.active_split() else {
                tracing::debug!("pop-pane-to-tab: the active tab has no split layout");
                return;
            };
            let Some(departing) = bridge.get_focused_session() else {
                tracing::debug!("pop-pane-to-tab: the focused pane holds no session");
                return;
            };

            // The bridge widget lives in the owner's tab container, so the owner
            // cannot leave on its own — the layout would have no host left. The
            // last remaining pane is the same situation. Either way the whole
            // split comes down, which is what "back to a single tab" means.
            if departing == owner || bridge.pane_count() <= 1 {
                teardown_pop.collapse(owner, &bridge, None);
                refresh_broadcast_pop();
                return;
            }

            // `close_pane` only removes the focused panel and its bookkeeping.
            // The session teardown that `win.close-pane` runs afterwards is
            // precisely what this action must skip.
            if let Err(e) = bridge.close_pane() {
                tracing::warn!(error = %e, "pop-pane-to-tab: could not remove the focused pane");
                return;
            }

            teardown_pop.return_to_tab(departing);
            teardown_pop.bridges.borrow_mut().remove(&departing);

            // Allow re-wiring: the old commit handler stays connected but is
            // inert (is_session_displayed returns false). Removing the entry
            // lets wire_broadcast_for_session run again if the session is placed
            // back into a split later.
            bridge
                .broadcast_wired_sessions
                .borrow_mut()
                .remove(&departing);

            if SplitTeardown::is_spent(&bridge, false) {
                teardown_pop.collapse(owner, &bridge, Some(departing));
            } else {
                bridge.restore_panel_contents();
            }

            // Show the session where it now lives, so the move is visible rather
            // than the pane just vanishing.
            teardown_pop.notebook.switch_to_tab(departing);
            tracing::info!(
                session = %departing,
                owner = %owner,
                "session removed from split and returned to its own tab"
            );
            refresh_broadcast_pop();
        });
        window.add_action(&pop_pane_action);

        // Move the focused pane's session out of the split and into its own
        // detached window (issue #209/#236 reuse). This is "Move to Own Tab"
        // followed by "Move to New Window": the same pane teardown as
        // `win.pop-pane-to-tab` runs first — the session goes back to a real
        // tab with its widget, PTY and connection intact — and then
        // `win.detach-session` lifts that tab into a window. Composing the two
        // existing, tested actions avoids a second reparenting path: the
        // detach action re-checks eligibility and explains a refusal with a
        // toast exactly as it does from the tab menu and sidebar.
        let detach_pane_action = gio::SimpleAction::new("detach-pane-to-window", None);
        let teardown_detach = self.split_teardown();
        let refresh_broadcast_detach = refresh_broadcast.clone();
        let window_for_detach = window.downgrade();
        detach_pane_action.connect_activate(move |_, _| {
            let Some((owner, bridge)) = teardown_detach.active_split() else {
                tracing::debug!("detach-pane-to-window: the active tab has no split layout");
                return;
            };
            let Some(departing) = bridge.get_focused_session() else {
                tracing::debug!("detach-pane-to-window: the focused pane holds no session");
                return;
            };

            // The split owner hosts the layout and the single-pane case brings
            // the whole split down — collapse to one tab first, then detach that
            // tab. (Mirrors the pop-pane-to-tab guard; the session still ends up
            // in a window via the detach activation below.)
            if departing == owner || bridge.pane_count() <= 1 {
                teardown_detach.collapse(owner, &bridge, None);
            } else {
                if let Err(e) = bridge.close_pane() {
                    tracing::warn!(error = %e, "detach-pane-to-window: could not remove the focused pane");
                    return;
                }
                teardown_detach.return_to_tab(departing);
                teardown_detach.bridges.borrow_mut().remove(&departing);
                bridge
                    .broadcast_wired_sessions
                    .borrow_mut()
                    .remove(&departing);
                if SplitTeardown::is_spent(&bridge, false) {
                    teardown_detach.collapse(owner, &bridge, Some(departing));
                } else {
                    bridge.restore_panel_contents();
                }
            }

            // The session now lives in its own tab; hand that tab to the window
            // layer, which re-checks the detach verdict and surfaces a refusal
            // with a toast rather than failing silently.
            if let Some(window) = window_for_detach.upgrade() {
                gtk4::prelude::ActionGroupExt::activate_action(
                    &window,
                    "detach-session",
                    Some(&departing.to_string().to_variant()),
                );
            }
            tracing::info!(
                session = %departing,
                owner = %owner,
                "session removed from split and moved to a new window"
            );
            refresh_broadcast_detach();
        });
        window.add_action(&detach_pane_action);

        // Remove the whole split layout, returning every session in it to its own
        // tab. None of them are closed (issue #252).
        let unsplit_action = gio::SimpleAction::new("unsplit", None);
        let teardown_unsplit = self.split_teardown();
        let refresh_broadcast_unsplit = refresh_broadcast.clone();
        unsplit_action.connect_activate(move |_, _| {
            let Some((owner, bridge)) = teardown_unsplit.active_split() else {
                tracing::debug!("unsplit: the active tab has no split layout");
                return;
            };
            if bridge.pane_count() <= 1 {
                tracing::debug!(session = %owner, "unsplit: layout has a single pane");
                return;
            }
            teardown_unsplit.collapse(owner, &bridge, None);
            tracing::info!(owner = %owner, "split layout removed, sessions returned to tabs");
            refresh_broadcast_unsplit();
        });
        // Disabled until a tab is split, so Ctrl+Shift+J and the command
        // palette do nothing on a tab without one.
        unsplit_action.set_enabled(false);
        window.add_action(&unsplit_action);
        {
            let window_weak = window.downgrade();
            let notebook = self.terminal_notebook.clone();
            let bridges = self.session_split_bridges.clone();
            self.terminal_notebook
                .tab_view()
                .connect_selected_page_notify(move |_| {
                    if let Some(win) = window_weak.upgrade() {
                        refresh_unsplit_action(&win, &notebook, &bridges);
                    }
                });
        }
        {
            // Closing a split guest by id closes a page that was never selected
            // (`close_session` restores it unselected), so the selection does
            // not change while the guest's pane goes away and the layout may
            // collapse. Every page close detaches its page, so refresh there,
            // after the `close-page` handler has finished.
            let refresh_broadcast_detached = refresh_broadcast.clone();
            self.terminal_notebook
                .tab_view()
                .connect_page_detached(move |_, _, _| {
                    let refresh = Rc::clone(&refresh_broadcast_detached);
                    glib::idle_add_local_once(move || refresh());
                });
        }

        // Focus next pane action
        let focus_next_pane_action = gio::SimpleAction::new("focus-next-pane", None);
        let session_bridges_focus = self.session_split_bridges.clone();
        let notebook_for_focus = self.terminal_notebook.clone();
        focus_next_pane_action.connect_activate(move |_, _| {
            if let Some(session_id) = notebook_for_focus.get_active_session_id() {
                let bridges = session_bridges_focus.borrow();
                if let Some(bridge) = bridges.get(&session_id) {
                    let _ = bridge.focus_next_pane();
                }
            }
        });
        window.add_action(&focus_next_pane_action);

        // Reconnect the focused pane's session, or the active tab's session when
        // the tab is not split (issue #328). The per-pane context menu and the
        // reconnect keybinding both activate this action; the in-pane banner
        // button calls the reconnect callback directly with its own session id.
        //
        // The reconnect engine is keyed by (session_id, connection_id) and is
        // already pane-agnostic — only the target session had to be resolved
        // per pane, which is what a split-owner tab could not express before:
        // its Reconnect banner reached only the one session that owned the tab.
        let reconnect_pane_action = gio::SimpleAction::new("reconnect-pane", None);
        let notebook_for_reconnect = self.terminal_notebook.clone();
        let session_bridges_reconnect = self.session_split_bridges.clone();
        reconnect_pane_action.connect_activate(move |_, _| {
            let Some(active) = notebook_for_reconnect.get_active_session_id() else {
                tracing::debug!("reconnect-pane: no active session");
                return;
            };
            // In a split, target the focused pane's session; otherwise the
            // active session itself. A split with no focused pane falls back to
            // the owner so the shortcut is never a no-op inside a split.
            let target = {
                let bridges = session_bridges_reconnect.borrow();
                match bridges.get(&active) {
                    Some(bridge) => bridge.get_focused_session().unwrap_or(active),
                    None => active,
                }
            };
            // Cheap early-out on a live pane so the shortcut does no work and
            // logs nothing when pressed by accident. This is an optimisation,
            // not the safety net: `prepare_for_reconnect` refuses a live session
            // regardless of how it is reached (issue #328), so the invariant
            // does not depend on this check being here.
            if !notebook_for_reconnect.is_session_disconnected(target) {
                tracing::debug!(
                    session = %target,
                    "reconnect-pane: session is live, ignoring"
                );
                return;
            }
            let Some(connection_id) = notebook_for_reconnect
                .get_session_info(target)
                .map(|i| i.connection_id)
            else {
                tracing::debug!(session = %target, "reconnect-pane: session has no info");
                return;
            };
            if let Some(ref callback) = *notebook_for_reconnect.reconnect_callback().borrow() {
                tracing::info!(session = %target, %connection_id, "reconnect-pane: reconnecting");
                callback(target, connection_id);
            }
        });
        window.add_action(&reconnect_pane_action);

        // Split with Other Tabs (issue #423): the active tab becomes the split
        // owner, the tabs the user ticks fill a balanced grid around it. The
        // panels come from the same `win.split-*` actions and the same
        // `PanelPlacement` Select Tab uses, so the result is exactly what the
        // user would have built by hand.
        let split_tabs_action = gio::SimpleAction::new("split-with-tabs", None);
        let notebook_tabs = self.terminal_notebook.clone();
        let bridges_tabs = self.session_split_bridges.clone();
        let monitoring_tabs = self.monitoring.clone();
        let refresh_broadcast_tabs = refresh_broadcast.clone();
        let window_weak_tabs = window.downgrade();
        split_tabs_action.connect_activate(move |_, _| {
            let Some(win) = window_weak_tabs.upgrade() else {
                return;
            };
            let Some(owner) = notebook_tabs.get_active_session_id() else {
                return;
            };
            let toast = |message: String| {
                crate::toast::show_toast_on_window(&win, &message, crate::toast::ToastType::Warning);
            };
            let embeddable = |id: Uuid| {
                matches!(
                    notebook_tabs.split_eligibility(id),
                    crate::terminal::SplitEligibility::Embeddable
                ) && notebook_tabs.may_place_in_split(id)
            };
            // The owner's own tab hosts the layout, so it must not host one
            // already (that tab uses Select Tab in its empty panels).
            if bridges_tabs.borrow().contains_key(&owner) {
                toast(crate::i18n::i18n(
                    "This tab already has a split. Remove it first, or use Select Tab in a pane.",
                ));
                return;
            }
            if !embeddable(owner) {
                toast(crate::i18n::i18n(
                    "Split view is not available for external-viewer sessions. Switch this connection to embedded mode to use split.",
                ));
                return;
            }
            let owner_name = notebook_tabs
                .get_session_info(owner)
                .map(|i| i.name)
                .unwrap_or_default();
            let choices: Vec<crate::dialogs::split_tabs::SplitTabChoice> = notebook_tabs
                .sessions_in_tab_order()
                .into_iter()
                .filter(|s| s.id != owner && embeddable(s.id))
                .filter(|s| !bridges_tabs.borrow().contains_key(&s.id))
                .map(|s| crate::dialogs::split_tabs::SplitTabChoice {
                    session_id: s.id,
                    name: s.name,
                    protocol: s.protocol,
                })
                .collect();
            if choices.is_empty() {
                toast(crate::i18n::i18n(
                    "There are no other tabs that can be shown in a split.",
                ));
                return;
            }

            let notebook = notebook_tabs.clone();
            let bridges = bridges_tabs.clone();
            let monitoring = monitoring_tabs.clone();
            let refresh_broadcast = refresh_broadcast_tabs.clone();
            let win_weak = win.downgrade();
            crate::dialogs::split_tabs::show_split_tabs_dialog(
                &win,
                &owner_name,
                choices,
                move |chosen| {
                    let Some(win) = win_weak.upgrade() else {
                        return;
                    };
                    create_split_from_tabs(
                        &win,
                        &notebook,
                        &bridges,
                        &monitoring,
                        &refresh_broadcast,
                        owner,
                        &chosen,
                    );
                },
            );
        });
        window.add_action(&split_tabs_action);
    }
}

/// Builds a balanced split on `owner`'s tab and moves `guests` into it.
///
/// The empty panels are all created first and only then filled: parking a
/// guest's tab makes `AdwTabView` select another page, and every split step
/// resolves its layout through the *active* tab, so interleaving the two would
/// split the wrong tab.
fn create_split_from_tabs(
    win: &adw::ApplicationWindow,
    notebook: &SharedNotebook,
    bridges: &SessionSplitBridges,
    monitoring: &Rc<MonitoringCoordinator>,
    refresh_broadcast: &Rc<dyn Fn()>,
    owner: Uuid,
    guests: &[Uuid],
) {
    // The dialog is modal and closes before this runs, but tabs may have been
    // closed or moved in the meantime: keep only guests that can still join.
    let guests: Vec<Uuid> = guests
        .iter()
        .copied()
        .filter(|id| *id != owner && notebook.may_place_in_split(*id))
        .collect();
    if guests.is_empty() || bridges.borrow().contains_key(&owner) {
        return;
    }
    notebook.switch_to_tab(owner);

    let (width, height) = (win.width(), win.height());
    let mut panes: Vec<Uuid> = Vec::with_capacity(guests.len());
    crate::split_view::run_balanced_splits(
        win.upcast_ref(),
        notebook,
        bridges,
        f64::from(width),
        f64::from(height),
        guests.len(),
        |_, pane| panes.push(pane),
    );

    let Some(bridge) = bridges.borrow().get(&owner).cloned() else {
        tracing::warn!(%owner, "split-with-tabs: the split was not created");
        return;
    };
    let placement = PanelPlacement {
        notebook: notebook.clone(),
        bridge: Rc::clone(&bridge),
        bridges: bridges.clone(),
        monitoring: Rc::clone(monitoring),
        refresh_broadcast: Rc::clone(refresh_broadcast),
        origin: "tabs",
    };
    let placed = panes
        .iter()
        .zip(&guests)
        .filter(|(pane, guest)| placement.place(**pane, **guest))
        .count();
    if placed < guests.len() {
        tracing::warn!(
            panes = panes.len(),
            placed,
            wanted = guests.len(),
            "split-with-tabs: some tabs were not placed"
        );
        crate::toast::show_toast_on_window(
            win,
            &crate::i18n::i18n("Some tabs could not be added to the split."),
            crate::toast::ToastType::Warning,
        );
    }

    // Parking the guests' tabs moved the selection; return to the split, one
    // idle later for the same reparent race `wire_new_shell_button` documents.
    let notebook = Rc::clone(notebook);
    glib::idle_add_local_once(move || {
        notebook.switch_to_tab(owner);
        if let Some(widget) = bridge.content_widget(owner) {
            widget.grab_focus();
        }
    });
}

/// Where a session shown in a split lives on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SplitPaneLocation {
    /// The session whose tab hosts the layout; selecting it shows the split.
    pub host_tab: Uuid,
    /// The pane showing the session. A pane id, never a session id: the
    /// bridge's focus methods look panes up by this id only.
    pub pane: Uuid,
}

/// Why a session in the split map could not be located in its layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SplitPaneMiss {
    /// The layout records no owner, so there is no tab to select.
    NoOwner,
    /// No pane of the layout shows the session: a stale map entry.
    NotDisplayed,
}

/// Finds the tab and the pane showing `session_id` in one split layout.
///
/// `panes` lists the layout's panes as `(pane id, session shown)`. Terminals and
/// embedded RDP/VNC/SPICE viewers sit in panes the same way, so the protocol
/// plays no part. The owner is located like any guest: its pane is the one
/// the split actions must focus before collapsing the layout.
pub(super) fn locate_split_pane(
    session_id: Uuid,
    owner: Option<Uuid>,
    panes: &[(Uuid, Option<Uuid>)],
) -> Result<SplitPaneLocation, SplitPaneMiss> {
    let host_tab = owner.ok_or(SplitPaneMiss::NoOwner)?;
    let pane = panes
        .iter()
        .find(|(_, shown)| *shown == Some(session_id))
        .map(|(pane, _)| *pane)
        .ok_or(SplitPaneMiss::NotDisplayed)?;
    Ok(SplitPaneLocation { host_tab, pane })
}

/// Shows the split pane holding `session_id` and makes it the focused pane.
///
/// Selects the layout's host tab, then focuses the session's pane, so the
/// active-tab actions that work on the focused pane (`win.pop-pane-to-tab`,
/// `win.detach-pane-to-window`) act on this session. Shared by the sidebar's
/// Move to Own Tab / Remove Split / Move to New Window and by Show Session.
///
/// Returns the layout, or `None` (logged) when the session is not in a split
/// or cannot be found in the layout its map entry names.
pub(super) fn focus_split_pane(
    notebook: &SharedNotebook,
    bridges: &SessionSplitBridges,
    session_id: Uuid,
) -> Option<Rc<SplitViewBridge>> {
    // Clone the `Rc` out: switching tabs and focusing re-enter code that
    // borrows the same map.
    let Some(bridge) = bridges.borrow().get(&session_id).cloned() else {
        tracing::debug!(session = %session_id, "split pane focus: session is not in a split");
        return None;
    };
    let panes: Vec<(Uuid, Option<Uuid>)> = bridge
        .pane_ids()
        .into_iter()
        .map(|pane| (pane, bridge.get_pane_session(pane)))
        .collect();
    let location = match locate_split_pane(session_id, bridge.owner_session(), &panes) {
        Ok(location) => location,
        Err(miss) => {
            tracing::warn!(
                session = %session_id,
                ?miss,
                panes = panes.len(),
                "split pane focus: session not found in its split"
            );
            return None;
        }
    };
    notebook.switch_to_tab(location.host_tab);
    notebook.show_tab_view_content();
    if let Err(e) = bridge.focus_pane(location.pane) {
        tracing::warn!(session = %session_id, pane = %location.pane, "split pane focus: {e}");
        return None;
    }
    tracing::debug!(
        session = %session_id,
        host_tab = %location.host_tab,
        pane = %location.pane,
        "split pane focus: pane focused"
    );
    Some(bridge)
}

#[cfg(test)]
mod tests {
    use super::{
        SplitPaneLocation, SplitPaneMiss, joining_adds_first_production, locate_split_pane,
    };
    use uuid::Uuid;

    #[test]
    fn only_the_first_production_session_joining_live_broadcast_is_refused() {
        assert!(joining_adds_first_production(true, 0, 1));
        assert!(!joining_adds_first_production(false, 0, 1), "broadcast off");
        assert!(
            !joining_adds_first_production(true, 1, 1),
            "already confirmed"
        );
        assert!(!joining_adds_first_production(true, 0, 0), "not Production");
    }

    #[test]
    fn a_guest_is_found_by_its_pane_not_its_session_id() {
        let owner = Uuid::new_v4();
        let guest = Uuid::new_v4();
        let (owner_pane, guest_pane, empty_pane) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let panes = [
            (owner_pane, Some(owner)),
            (empty_pane, None),
            (guest_pane, Some(guest)),
        ];
        let location = locate_split_pane(guest, Some(owner), &panes);
        assert_eq!(
            location,
            Ok(SplitPaneLocation {
                host_tab: owner,
                pane: guest_pane
            })
        );
        // The bug: the session id was handed to the pane focus as a pane id.
        assert_ne!(location.map(|l| l.pane), Ok(guest));
    }

    #[test]
    fn the_owner_is_located_in_its_own_pane() {
        let owner = Uuid::new_v4();
        let owner_pane = Uuid::new_v4();
        let panes = [
            (Uuid::new_v4(), Some(Uuid::new_v4())),
            (owner_pane, Some(owner)),
        ];
        assert_eq!(
            locate_split_pane(owner, Some(owner), &panes),
            Ok(SplitPaneLocation {
                host_tab: owner,
                pane: owner_pane
            })
        );
    }

    #[test]
    fn a_stale_entry_is_reported_not_focused() {
        let owner = Uuid::new_v4();
        let gone = Uuid::new_v4();
        let panes = [(Uuid::new_v4(), Some(owner)), (Uuid::new_v4(), None)];
        assert_eq!(
            locate_split_pane(gone, Some(owner), &panes),
            Err(SplitPaneMiss::NotDisplayed)
        );
    }

    #[test]
    fn a_layout_without_owner_has_no_tab_to_show() {
        let guest = Uuid::new_v4();
        let panes = [(Uuid::new_v4(), Some(guest))];
        assert_eq!(
            locate_split_pane(guest, None, &panes),
            Err(SplitPaneMiss::NoOwner)
        );
    }
}
