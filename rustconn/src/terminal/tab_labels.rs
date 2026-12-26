//! Tab titles, tooltips, split colours, broadcast/shared markers, groups and pinning.
//!
//! Moved out of `terminal/mod.rs`; behaviour is unchanged.

use super::*;

impl TerminalNotebook {
    /// Sets a color indicator on a tab to show it's in a split pane
    /// Applies a colored left border to the tab's title in the TabBar
    pub fn set_tab_split_color(&self, session_id: Uuid, color_index: usize) {
        // Track split color so protocol/clear operations don't overwrite it
        self.split_session_colors
            .borrow_mut()
            .insert(session_id, color_index);

        if let Some(page) = self.sessions.borrow().get(&session_id) {
            // Remove any existing tab color classes from the page's child
            for (_, tab_class) in crate::split_view::SPLIT_PANE_COLORS {
                page.child().remove_css_class(tab_class);
            }
            // Remove old indicator classes
            for i in 0..6 {
                page.child()
                    .remove_css_class(&format!("split-indicator-{}", i));
            }

            // Add the new tab color class to the page's child
            let tab_class = crate::split_view::get_tab_color_class(color_index);
            page.child().add_css_class(tab_class);

            // Add indicator class for potential CSS styling
            let indicator_class = format!("split-indicator-{}", color_index);
            page.child().add_css_class(&indicator_class);

            // The indicator itself is (re)computed by refresh_tab_indicator,
            // which owns the slot's priority order.
            self.refresh_tab_indicator(session_id);
        }

        // R6.2: reflect the new split membership in the sidebar marker. The
        // borrows above are scoped to the block, so re-reading the map here is
        // safe.
        self.notify_split_colors_changed();
    }

    /// Removes the split color indicator from a tab
    pub fn clear_tab_split_color(&self, session_id: Uuid) {
        // Remove from split color tracking
        self.split_session_colors.borrow_mut().remove(&session_id);

        if let Some(page) = self.sessions.borrow().get(&session_id) {
            // Remove all tab color classes and indicator classes from the page's child
            let child = page.child();
            for (_, tab_class) in crate::split_view::SPLIT_PANE_COLORS {
                child.remove_css_class(tab_class);
            }
            // Remove indicator classes
            for i in 0..6 {
                child.remove_css_class(&format!("split-indicator-{}", i));
            }
        }
        // The indicator itself is recomputed by refresh_tab_indicator — which
        // also restores a View Only eye the split colour had been covering.
        self.refresh_tab_indicator(session_id);

        // R6.2: a session left the split — clear/refresh its sidebar marker.
        self.notify_split_colors_changed();
    }

    /// Marks or unmarks a tab as a member of the cross-tab broadcast group.
    ///
    /// The marker is a title prefix (`⇄ `) rather than the tab indicator icon,
    /// which is already claimed by the split colour, the protocol colour and the
    /// offline state; the prefix stacks with all of them and with a group label
    /// prefix. Idempotent: the prefix is stripped before being re-applied, so
    /// repeated calls never double it, and a tooltip line is kept in sync so the
    /// membership is discoverable on hover (issue #329).
    pub fn set_broadcast_member_marker(&self, session_id: Uuid, member: bool) {
        if let Some(page) = self.sessions.borrow().get(&session_id) {
            let title = page.title().to_string();
            page.set_title(&with_title_marker(
                &title,
                BROADCAST_TITLE_MARKER,
                member,
                &all_title_markers(),
            ));

            let tooltip = page.tooltip().unwrap_or_default().to_string();
            page.set_tooltip(&Self::broadcast_tooltip(&tooltip, member));
        }
    }

    /// Marks or unmarks a tab as shared read-only with other viewers.
    ///
    /// Sharing must never be hidden: the tab title carries a `◉ ` prefix and the
    /// tab menu offers Stop Sharing for as long as it lasts. Like the broadcast
    /// marker, it is stripped before being re-applied, so repeated calls never
    /// double it.
    pub fn set_shared_marker(&self, session_id: Uuid, shared: bool) {
        if shared {
            self.shared_sessions.borrow_mut().insert(session_id);
        } else {
            self.shared_sessions.borrow_mut().remove(&session_id);
        }
        if let Some(page) = self.sessions.borrow().get(&session_id) {
            let title = page.title().to_string();
            page.set_title(&with_title_marker(
                &title,
                SHARED_TITLE_MARKER,
                shared,
                &all_title_markers(),
            ));
        }
        // The ◉ prefix is a glyph; give assistive technology the meaning too.
        let terminal = self.terminals.borrow().get(&session_id).cloned();
        if let Some(terminal) = terminal {
            if shared {
                terminal.update_property(&[gtk4::accessible::Property::Description(
                    &crate::i18n::i18n("This session is shared read-only"),
                )]);
            } else {
                terminal.reset_property(gtk4::AccessibleProperty::Description);
            }
        }
    }

    /// Marks or unmarks a tab as View Only (read-only) while it lasts.
    ///
    /// The tab's indicator icon carries the eye ([`Self::refresh_tab_indicator`])
    /// and the title is left alone, so the state reads in the tab strip without
    /// a session toolbar. It is not written to the connection, so it is dropped
    /// on the next start, the way the toolbar toggle itself is.
    pub fn set_view_only_marker(&self, session_id: Uuid, on: bool) {
        // The state, not the tab, is the source of truth for View Only: the
        // tab is rebuilt on a restore and moves between windows, and the eye
        // has to come back even then. `view_only_sessions` survives both, the
        // way `shared_sessions` does for the shared marker.
        if on {
            self.view_only_sessions.borrow_mut().insert(session_id);
        } else {
            self.view_only_sessions.borrow_mut().remove(&session_id);
        }
        // A session shown in a split tab gets its eye on the pane headers,
        // which the split title path re-derives from the state set (the split
        // tab's own indicator carries the split colour). Only a tab that shows
        // no split is refreshed directly here.
        if Self::refresh_split_tabs_for(&self.tab_chrome(), session_id, None) {
            return;
        }
        if self.sessions.borrow().contains_key(&session_id) {
            // The visible eye is the tab's indicator icon (generated pixels,
            // legible on every font setup and theme), never a title emoji,
            // which monochrome emoji fonts render invisibly small.
            self.refresh_tab_indicator(session_id);
            return;
        }
        tracing::debug!(session = %session_id, on, "view-only marker: no page in this notebook");
        // The session's tab lives in a session group window — its page carries
        // the same eye there, from this same state set. The toolbar toggle that
        // lands here was wired to this notebook at session start, whatever
        // placement the session moved into afterwards. Whether a group window
        // hosts the session is informational: a session in its own detached
        // window has no tab, and the state set above is what its restore and
        // re-derive paths read either way.
        if let Some(registry) = crate::window::detached_window_registry() {
            let _ = registry.set_session_view_only(session_id, on);
        }
    }

    /// Records a transient command-result marker for a session's tab.
    ///
    /// One of the states the indicator slot shows:
    /// [`Self::refresh_tab_indicator`] ranks it below the split colour and the
    /// offline mark and above the View Only eye. The marker belongs to the tab
    /// page, so a session without one (parked in a split, or in its own
    /// window) records nothing; the caller's toast still goes out.
    pub fn set_tab_notification(&self, session_id: Uuid, icon_name: &str, tooltip: &str) {
        if !self.sessions.borrow().contains_key(&session_id) {
            return;
        }
        self.notification_indicators
            .borrow_mut()
            .insert(session_id, (icon_name.to_string(), tooltip.to_string()));
        self.refresh_tab_indicator(session_id);
    }

    /// Removes a session's transient command-result marker and recomputes the
    /// indicator from the states left.
    pub fn clear_tab_notification(&self, session_id: Uuid) {
        self.notification_indicators
            .borrow_mut()
            .remove(&session_id);
        self.refresh_tab_indicator(session_id);
    }

    /// Acknowledges a session's tab when the user switches to it.
    ///
    /// Looking at the tab is the acknowledgement: `needs-attention` and the
    /// command notification go, and the indicator is recomputed from what is
    /// left, so a split colour, an offline mark or the View Only eye stays.
    /// The window's tab-selection handler runs this.
    pub(crate) fn acknowledge_tab(&self, session_id: Uuid) {
        let page = self.sessions.borrow().get(&session_id).cloned();
        let Some(page) = page else {
            return;
        };
        // libadwaita does not clear `needs-attention` on selection, and
        // nothing else competes for it, so it is cleared unconditionally.
        page.set_needs_attention(false);
        self.clear_tab_notification(session_id);
    }

    /// Recomputes a tab's indicator icon from the session's state.
    ///
    /// Gathers the session's states and hands them to [`apply_tab_indicator`],
    /// whose [`indicator_for`] is the single place that decides what the slot
    /// shows. Everything that changes one of these states calls this instead
    /// of writing the slot directly, so no writer can clobber another.
    pub(crate) fn refresh_tab_indicator(&self, session_id: Uuid) {
        let Some(page) = self.sessions.borrow().get(&session_id).cloned() else {
            return;
        };
        let notification = self
            .notification_indicators
            .borrow()
            .get(&session_id)
            .cloned();
        let state = TabIndicatorState {
            split_color: self.split_session_colors.borrow().get(&session_id).copied(),
            disconnected: self.disconnected_sessions.borrow().contains(&session_id),
            notification: notification
                .as_ref()
                .map(|(icon_name, tooltip)| (icon_name.as_str(), tooltip.as_str())),
            view_only: self.view_only_sessions.borrow().contains(&session_id),
        };
        apply_tab_indicator(&page, state);
    }
    /// Whether a session is currently View Only, from the notebook's state set.
    /// Readable across the crate's modules: a session group window re-applies
    /// the eye from here when a tab moves in or is relabelled.
    #[must_use]
    pub(crate) fn is_view_only_session(&self, session_id: Uuid) -> bool {
        self.view_only_sessions.borrow().contains(&session_id)
    }

    /// Re-appends the lines a tooltip mutator lifted out, in their fixed order:
    /// a split tab's panes line (issue #421), then the working-directory line.
    fn with_lifted_lines(
        mut tooltip: String,
        panes: Option<String>,
        cwd: Option<String>,
    ) -> String {
        if let Some(panes) = panes {
            tooltip.push_str(&panes);
        }
        if let Some(cwd) = cwd {
            tooltip.push_str(&cwd);
        }
        tooltip
    }

    /// The tooltip with its broadcast line added (`member`) or removed.
    ///
    /// The CWD and panes lines are lifted out first, so neither is mistaken for
    /// the broadcast suffix nor dropped by a toggle, and re-appended after it.
    pub(super) fn broadcast_tooltip(tooltip: &str, member: bool) -> String {
        const TOOLTIP_LINE: &str = "\n[Broadcast]";
        let (without_cwd, cwd_line) = Self::split_cwd_line(tooltip);
        let (without_cwd, panes_line) = split_title::split_panes_line(&without_cwd);
        let base = without_cwd
            .strip_suffix(TOOLTIP_LINE)
            .unwrap_or(&without_cwd);
        let rebuilt = if member {
            format!("{base}{TOOLTIP_LINE}")
        } else {
            base.to_owned()
        };
        Self::with_lifted_lines(rebuilt, panes_line, cwd_line)
    }

    /// The tooltip with its group line set to `group_name`.
    ///
    /// Shared by [`Self::set_tab_group`] and the tab menu's **Set Group…**, so
    /// the two cannot drift. The CWD and panes lines are lifted out first, so
    /// the `\n[` split cannot land on a `[Broadcast]`/old group line and
    /// discard the lines beyond it, and re-appended after the group line.
    pub(super) fn grouped_tooltip(tooltip: &str, group_name: &str) -> String {
        let (without_cwd, cwd_line) = Self::split_cwd_line(tooltip);
        let (without_cwd, panes_line) = split_title::split_panes_line(&without_cwd);
        let base = without_cwd
            .rsplit_once("\n[")
            .map_or(without_cwd.as_str(), |(base, _)| base);
        Self::with_lifted_lines(format!("{base}\n[{group_name}]"), panes_line, cwd_line)
    }

    /// The tooltip without its group line, or `None` when it has none.
    ///
    /// Lifts the CWD and panes lines like [`Self::grouped_tooltip`], so
    /// removing a group keeps the directory line rather than cutting it off.
    pub(super) fn ungrouped_tooltip(tooltip: &str) -> Option<String> {
        let (without_cwd, cwd_line) = Self::split_cwd_line(tooltip);
        let (without_cwd, panes_line) = split_title::split_panes_line(&without_cwd);
        let (base, _) = without_cwd.rsplit_once("\n[")?;
        Some(Self::with_lifted_lines(
            base.to_owned(),
            panes_line,
            cwd_line,
        ))
    }

    /// Assigns a session to a named tab group.
    ///
    /// The group is assigned a color from the palette. The tab indicator is
    /// updated to show the group color (unless a split color is active).
    pub fn set_tab_group(&self, session_id: Uuid, group_name: &str) {
        let color_index = self
            .tab_group_manager
            .borrow_mut()
            .get_or_assign_color(group_name);

        if let Some(info) = self.session_info.borrow_mut().get_mut(&session_id) {
            info.tab_group = Some(group_name.to_owned());
            info.tab_color_index = Some(color_index);
        }

        // Apply group label prefix to tab title (independent of split/protocol indicator)
        self.apply_group_color(session_id, color_index);

        // Update tooltip to include group name.
        if let Some(page) = self.sessions.borrow().get(&session_id) {
            let current_tooltip = page.tooltip().unwrap_or_default().to_string();
            page.set_tooltip(&Self::grouped_tooltip(&current_tooltip, group_name));
        }

        tracing::debug!(session_id = %session_id, group = group_name, color_index, "Tab assigned to group");
    }

    /// Renames one session's tab from a script.
    ///
    /// Unlike [`Self::rename_connection_sessions`] this touches only the open
    /// tab; the saved connection keeps its name, so reconnecting restores the
    /// original title.
    pub fn set_session_caption(&self, session_id: Uuid, caption: &str) {
        let chrome = self.tab_chrome();
        Self::apply_session_label(&chrome, session_id, caption, true);
    }

    /// Renames every open session of a connection, returning the ids it touched.
    ///
    /// A connection rename used to leave open sessions showing the old name.
    /// Updates the session metadata and the tab chrome (title, tooltip, group
    /// prefix); the caller updates whatever else names the session — the title
    /// of a detached window, for one (issue #236).
    ///
    /// A session with a custom label (Rename Tab…, a script caption) keeps it:
    /// the label is the user's, and clearing it in Rename Tab… goes back to
    /// the new name.
    pub fn rename_connection_sessions(&self, connection_id: Uuid, new_name: &str) -> Vec<Uuid> {
        let affected = sessions_named_after(&self.session_info.borrow(), connection_id);

        let chrome = self.tab_chrome();
        for session_id in &affected {
            Self::apply_session_label(&chrome, *session_id, new_name, false);
        }
        if !affected.is_empty() {
            tracing::debug!(
                connection = %connection_id,
                sessions = affected.len(),
                "renamed open sessions after a connection rename"
            );
        }
        affected
    }

    /// Re-applies the connection's icon to its open sessions after an edit.
    ///
    /// A tab applies the icon once, at creation (`icon_render::tab_icon`), so an
    /// edited icon would wait for the tab to be rebuilt without this. The icon
    /// counterpart of `rename_connection_sessions`, which does the same for the
    /// label; returns the number of tabs updated.
    pub fn refresh_connection_icon(&self, connection_id: Uuid) -> usize {
        let custom = self.connection_icon_for(connection_id);
        let affected: Vec<(Uuid, String)> = self
            .session_info
            .borrow()
            .iter()
            .filter(|(_, info)| info.connection_id == connection_id)
            .map(|(id, info)| (*id, info.protocol.clone()))
            .collect();
        for (session_id, protocol) in &affected {
            if let Some(page) = self.sessions.borrow().get(session_id) {
                page.set_icon(Some(&crate::icon_render::tab_icon(
                    &custom,
                    Self::get_protocol_icon(protocol),
                )));
            }
        }
        if !affected.is_empty() {
            tracing::debug!(
                connection = %connection_id,
                sessions = affected.len(),
                "re-applied the connection icon to open sessions"
            );
        }
        affected.len()
    }

    /// Applies a new label to one session: its metadata, the tab title and the
    /// tooltip.
    ///
    /// Takes the two maps rather than `&self` because the tab context menu
    /// reaches it from a `'static` action closure, which holds clones of both
    /// and cannot borrow the notebook.
    ///
    /// The tab chrome is touched here, and the split pane header showing the
    /// session through the relabel hook. A session moved to its own window has
    /// no tab, so for it only the stored name changes here; its window title is
    /// renamed by the caller or read from `info.name` when it is placed.
    ///
    /// The tab hosting a split layout names its focused pane (issue #421), so
    /// a relabelled session — the owner, or a guest in one of its panes, which
    /// Rename Tab targets when the guest's pane has focus — is re-derived there
    /// once the label is stored.
    ///
    /// `custom` says the label is the user's own (Rename Tab…, a script
    /// caption), shown as typed; otherwise the tab title format qualifies it
    /// (issue #597).
    pub(super) fn apply_session_label(
        chrome: &split_title::TabChrome,
        session_id: Uuid,
        label: &str,
        custom: bool,
    ) {
        {
            let mut info_ref = chrome.session_info.borrow_mut();
            let Some(info) = info_ref.get_mut(&session_id) else {
                return;
            };
            info.name = label.to_owned();
            info.custom_label = custom;
        }
        Self::label_session_view(
            &chrome.terminals,
            &chrome.session_widgets,
            session_id,
            label,
        );

        Self::retitle_session(chrome, session_id);

        // The split pane header showing the session follows the rename too.
        // The hook is cloned out first, so it runs with no notebook borrow.
        let hook = chrome.on_session_relabelled.borrow().clone();
        if let Some(hook) = hook {
            hook(session_id, label);
        }
    }

    /// Writes a session's tab title and tooltip header from its metadata and
    /// the configured tab title format (issue #597).
    ///
    /// The one function every retitle goes through: a new tab, a rename, a
    /// group change, a tab rebuilt after a split or a detach, a change of the
    /// setting and a folder renamed or moved. Only the name part of the title
    /// is replaced: the leading markers (broadcast, shared, recording) stay in
    /// front and the `[group] ` prefix follows them. A tab hosting a split
    /// keeps naming its focused pane (issue #421), re-derived from the same
    /// names, and the tooltip keeps its group, broadcast, panes and directory
    /// lines. A session with no tab of its own — parked in a split pane, or in
    /// another window — only has the split tabs showing it re-derived.
    pub(super) fn retitle_session(chrome: &split_title::TabChrome, session_id: Uuid) {
        let Some(titles) = chrome.session_titles(session_id) else {
            return;
        };
        // A production terminal always confirms a multi-line paste; the paste
        // guard reads this class (`environment_ui::PRODUCTION_CSS_CLASS`).
        let terminal = chrome.terminals.borrow().get(&session_id).cloned();
        if let Some(terminal) = terminal {
            match titles.production {
                Some(true) => terminal.add_css_class(crate::environment_ui::PRODUCTION_CSS_CLASS),
                Some(false) => {
                    terminal.remove_css_class(crate::environment_ui::PRODUCTION_CSS_CLASS);
                }
                None => {}
            }
        }
        // Cloned out so no map borrow is held across the GTK setters, which
        // emit `notify` — the window title follows the tab title from there.
        let page = chrome.sessions.borrow().get(&session_id).cloned();
        let split_name = chrome
            .split_tab_titles
            .borrow()
            .get(&session_id)
            .map(split_title::SplitTabTitle::shown_name);
        let mut owner_header = None;
        if let Some(page) = page {
            let current = page.title().to_string();
            let (_, marker_run) = leading_marker_run(&current, &all_title_markers());
            // A split tab's title ends with the name it currently shows; the
            // refresh below swaps that for the focused pane's new name.
            let name = split_name.as_deref().unwrap_or(&titles.tab);
            let title = format!("{marker_run}{}", tab_title(name, titles.group.as_deref()));
            if title != current {
                page.set_title(&title);
            }
            if split_name.is_some() {
                // The split tab's tooltip speaks of its focused pane; the
                // owner's own header waits to be put back when the split ends.
                owner_header = Some(titles.header);
            } else {
                let tooltip = page.tooltip().unwrap_or_default();
                let rebuilt = split_title::with_tooltip_header(tooltip.as_str(), &titles.header);
                if rebuilt != tooltip.as_str() {
                    page.set_tooltip(&rebuilt);
                }
            }
        }
        Self::refresh_split_tabs_for(chrome, session_id, owner_header.as_deref());
    }

    /// Re-applies the tab title format to every session, after the setting
    /// changed or a folder was renamed or moved (issue #597).
    ///
    /// Tabs in this notebook are retitled here; a session in a detached or
    /// group window is retitled by the window layer from
    /// [`Self::session_tab_name`].
    pub fn retitle_all_sessions(&self) {
        let sessions: Vec<Uuid> = self.session_info.borrow().keys().copied().collect();
        let chrome = self.tab_chrome();
        for session_id in sessions {
            Self::retitle_session(&chrome, session_id);
        }
    }

    /// The name the tab title format gives this very session, without a
    /// `[group] ` prefix or markers: what a detached window's title, a group
    /// window's tab and a moved tab show for it (issue #597).
    #[must_use]
    pub fn shown_session_name(&self, session_id: Uuid) -> Option<String> {
        self.tab_chrome()
            .session_titles(session_id)
            .map(|titles| titles.tab)
    }

    /// The short environment word (`PROD`) of a session's connection, `None`
    /// when it has none or the session has no saved connection. A split pane's
    /// header puts it in front of the pane name.
    #[must_use]
    pub fn session_environment_badge(&self, session_id: Uuid) -> Option<String> {
        let connection_id = self.session_info.borrow().get(&session_id)?.connection_id;
        let provider = self.tab_title_context.borrow().clone()?;
        provider(connection_id)?.environment
    }

    /// The name of the session a tab is named after — for a split tab its
    /// focused pane's (issue #421) — composed like [`Self::shown_session_name`].
    #[must_use]
    pub fn session_tab_name(&self, session_id: Uuid) -> Option<String> {
        let named = split_title::named_session(&self.split_tab_titles, session_id);
        self.shown_session_name(named)
    }

    /// [`Self::session_tab_name`], but only when the session the tab is named
    /// after is one of `renamed`, the sessions a connection rename relabelled
    /// ([`Self::rename_connection_sessions`]). A window or group-window tab
    /// whose session kept a custom label gets `None` and keeps its title, and
    /// each one is named after its own session, host included.
    #[must_use]
    pub fn renamed_session_tab_name(&self, session_id: Uuid, renamed: &[Uuid]) -> Option<String> {
        let named = split_title::named_session(&self.split_tab_titles, session_id);
        renamed_title_session(named, renamed).and_then(|named| self.shown_session_name(named))
    }

    /// Sets the provider of what the tab title format needs about a saved
    /// connection: the format, its folders and its host (issue #597).
    pub(crate) fn set_tab_title_context_provider<F>(&self, provider: F)
    where
        F: Fn(Uuid) -> Option<rustconn_core::tab_title::TabTitleContext> + 'static,
    {
        *self.tab_title_context.borrow_mut() = Some(Rc::new(provider));
    }

    /// Gives a session's view the name a screen reader announces for it.
    ///
    /// Without one Orca says only "terminal" or reads an unnamed image, and in
    /// a split layout every pane sounds the same. A terminal is named after
    /// `label`, the session name its tab shows; an embedded RDP or VNC viewer
    /// gets "Remote desktop <code>label</code>" and a hint on taking the keyboard back
    /// ([`crate::embedded::label_remote_view`]). The name lives on the widget,
    /// so it moves with it into a split pane or a detached window. Called when
    /// the tab is created and from [`Self::apply_session_label`] on a rename.
    pub(super) fn label_session_view(
        terminals: &RefCell<HashMap<Uuid, Terminal>>,
        session_widgets: &RefCell<HashMap<Uuid, SessionWidgetStorage>>,
        session_id: Uuid,
        label: &str,
    ) {
        // Cloned out so no map borrow is held while GTK updates the widget.
        let terminal = terminals.borrow().get(&session_id).cloned();
        if let Some(terminal) = terminal {
            terminal.update_property(&[gtk4::accessible::Property::Label(label)]);
            return;
        }
        let viewer = match session_widgets.borrow().get(&session_id) {
            Some(SessionWidgetStorage::EmbeddedRdp(widget)) => Some(widget.drawing_area().clone()),
            Some(SessionWidgetStorage::Vnc(widget)) => Some(widget.drawing_area().clone()),
            _ => None,
        };
        if let Some(viewer) = viewer {
            crate::embedded::label_remote_view(&viewer, label);
        }
    }

    /// Returns the group name for a session, if any.
    #[must_use]
    pub fn get_tab_group(&self, session_id: Uuid) -> Option<String> {
        self.session_info
            .borrow()
            .get(&session_id)
            .and_then(|i| i.tab_group.clone())
    }

    /// Returns whether a session's tab is pinned.
    ///
    /// Reads the TabView page rather than session metadata: pinning is live
    /// page state owned by the TabView, and the tab context menu flips it
    /// through `set_page_pinned` without telling the notebook. A session with
    /// no page — parked in a split, or in its own window — reports `false`,
    /// which is what the restore path wants: it comes back as an ordinary tab.
    #[must_use]
    pub fn is_session_pinned(&self, session_id: Uuid) -> bool {
        self.sessions
            .borrow()
            .get(&session_id)
            .is_some_and(|page| page.is_pinned())
    }

    /// Pins or unpins a session's tab.
    ///
    /// The same entry point the session restore path uses to reapply a pin that
    /// was set before the restart, so there is one way to reach page pinning
    /// rather than two that can drift. The page is cloned out of the map first:
    /// `set_page_pinned` emits `page-pinned`, and holding the `sessions` borrow
    /// across the call would let a handler that reaches the notebook re-borrow
    /// it.
    pub fn set_session_pinned(&self, session_id: Uuid, pinned: bool) {
        let page = self.sessions.borrow().get(&session_id).cloned();
        if let Some(page) = page {
            self.tab_view.set_page_pinned(&page, pinned);
        }
    }

    /// Applies a group label prefix to a tab title.
    pub(super) fn apply_group_color(&self, session_id: Uuid, _color_index: usize) {
        let grouped = self
            .session_info
            .borrow()
            .get(&session_id)
            .is_some_and(|info| info.tab_group.is_some());
        if grouped && self.sessions.borrow().contains_key(&session_id) {
            // Composed from `info.name`, the structural base label, not from
            // the rendered title: stripping a prefix off the title would eat the
            // first segment of a user label that happens to look like `[x] y`.
            // A split tab names its focused pane instead (issue #421).
            Self::retitle_session(&self.tab_chrome(), session_id);
        }
    }
}

/// The states that compete for a tab's one `indicator-icon` slot.
///
/// A session group window has no split colour or command notification, so it
/// passes `None` for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TabIndicatorState<'a> {
    /// The split pane colour index, when the session is in a split.
    pub(crate) split_color: Option<usize>,
    /// The session's connection is gone.
    pub(crate) disconnected: bool,
    /// A transient command-result marker: icon name and tooltip.
    pub(crate) notification: Option<(&'a str, &'a str)>,
    /// The session is View Only.
    pub(crate) view_only: bool,
}

/// What a tab's indicator slot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabIndicator<'a> {
    /// The split colour circle, by colour index.
    SplitColor(usize),
    /// The offline mark.
    Disconnected,
    /// A command notification: icon name and tooltip.
    Notification(&'a str, &'a str),
    /// The View Only eye.
    ViewOnly,
    /// Nothing.
    None,
}

/// The single place that decides what a tab's indicator shows: the split
/// colour first (it identifies the pane), then the offline mark, then a
/// command notification, then the View Only eye.
#[must_use]
pub(crate) fn indicator_for(state: TabIndicatorState<'_>) -> TabIndicator<'_> {
    if let Some(color_index) = state.split_color {
        TabIndicator::SplitColor(color_index)
    } else if state.disconnected {
        TabIndicator::Disconnected
    } else if let Some((icon_name, tooltip)) = state.notification {
        TabIndicator::Notification(icon_name, tooltip)
    } else if state.view_only {
        TabIndicator::ViewOnly
    } else {
        TabIndicator::None
    }
}

/// Writes [`indicator_for`]'s choice into `page`'s indicator slot.
///
/// Used by the main window's notebook and by a session group window, so the
/// two show the same icon and tooltip for the same state.
pub(crate) fn apply_tab_indicator(page: &adw::TabPage, state: TabIndicatorState<'_>) {
    page.set_indicator_activatable(false);
    match indicator_for(state) {
        TabIndicator::SplitColor(color_index) => {
            if let Some(icon) = crate::split_view::create_colored_circle_icon(color_index, 16) {
                page.set_indicator_icon(Some(&icon));
                page.set_indicator_tooltip("");
            } else {
                // No circle could be drawn: show what ranks next instead.
                apply_tab_indicator(
                    page,
                    TabIndicatorState {
                        split_color: None,
                        ..state
                    },
                );
            }
        }
        TabIndicator::Disconnected => {
            // A fixed-colour red mark with a cross (issue #512), generated like
            // the View Only eye. The themed offline icon stays as the fallback
            // when no pixels can be encoded, and it follows high-contrast and
            // forced-colour themes that the generated mark does not.
            if let Some(icon) = crate::split_view::create_disconnected_icon(16) {
                page.set_indicator_icon(Some(&icon));
            } else {
                page.set_indicator_icon(Some(&gio::ThemedIcon::new("network-offline-symbolic")));
            }
            page.set_indicator_tooltip(&i18n("Session disconnected"));
        }
        TabIndicator::Notification(icon_name, tooltip) => {
            page.set_indicator_icon(Some(&gio::ThemedIcon::new(icon_name)));
            page.set_indicator_tooltip(tooltip);
        }
        TabIndicator::ViewOnly => {
            // Generated pixels rather than a theme icon: symbolic icons
            // recolour per tab state, and on the selected tab's lighter pill
            // the dim eye lost its contrast entirely. One fixed colour with at
            // least 3:1 contrast on both tab backgrounds reads the same on
            // every tab, in every theme.
            if let Some(icon) = crate::split_view::create_view_only_icon(16) {
                page.set_indicator_icon(Some(&icon));
            } else {
                page.set_indicator_icon(Some(&gio::ThemedIcon::new("view-reveal-symbolic")));
            }
            page.set_indicator_tooltip(&i18n("View Only"));
        }
        TabIndicator::None => {
            page.set_indicator_icon(gio::Icon::NONE);
            page.set_indicator_tooltip("");
        }
    }
}

/// The sessions of `connection_id` a connection rename relabels: every one
/// still named after the connection, not those with a custom label.
fn sessions_named_after(
    sessions: &HashMap<Uuid, TerminalSession>,
    connection_id: Uuid,
) -> Vec<Uuid> {
    sessions
        .iter()
        .filter(|(_, info)| info.connection_id == connection_id && !info.custom_label)
        .map(|(id, _)| *id)
        .collect()
}

/// The session whose name a window title takes after a connection rename:
/// `named`, the session the window or tab is named after, when the rename
/// relabelled it; otherwise `None`, and the title stays.
fn renamed_title_session(named: Uuid, renamed: &[Uuid]) -> Option<Uuid> {
    renamed.contains(&named).then_some(named)
}

#[cfg(test)]
mod connection_rename_tests {
    use std::collections::HashMap;

    use uuid::Uuid;

    use super::{TerminalSession, renamed_title_session, sessions_named_after};

    fn session(connection_id: Uuid, name: &str, custom_label: bool) -> TerminalSession {
        TerminalSession {
            id: Uuid::new_v4(),
            connection_id,
            name: name.to_owned(),
            custom_label,
            protocol: "ssh".to_owned(),
            is_embedded: true,
            host: None,
            log_file: None,
            history_entry_id: None,
            tab_group: None,
            tab_color_index: None,
            connected_at: chrono::Utc::now(),
            reconnected_at: None,
            title_host: None,
        }
    }

    /// A Rename Tab label or a script caption survives a connection rename;
    /// a tab named after the connection follows it.
    #[test]
    fn a_connection_rename_keeps_a_custom_label() {
        let connection = Uuid::new_v4();
        let plain = session(connection, "PVE", false);
        let renamed = session(connection, "my box", true);
        let other = session(Uuid::new_v4(), "DC01", false);
        let sessions: HashMap<Uuid, TerminalSession> = [&plain, &renamed, &other]
            .into_iter()
            .map(|s| (s.id, s.clone()))
            .collect();
        assert_eq!(sessions_named_after(&sessions, connection), vec![plain.id]);
    }

    /// The window retitle after a connection rename takes only the sessions
    /// the rename relabelled: a detached window or group-window tab of a
    /// custom-labelled session keeps its title, and one named after a
    /// relabelled pane is retitled from that pane.
    #[test]
    fn a_connection_rename_retitles_only_relabelled_windows() {
        let connection = Uuid::new_v4();
        let plain = session(connection, "PVE", false);
        let custom = session(connection, "my box", true);
        let sessions: HashMap<Uuid, TerminalSession> = [&plain, &custom]
            .into_iter()
            .map(|s| (s.id, s.clone()))
            .collect();
        let renamed = sessions_named_after(&sessions, connection);
        assert_eq!(renamed_title_session(plain.id, &renamed), Some(plain.id));
        assert_eq!(renamed_title_session(custom.id, &renamed), None);
        assert_eq!(renamed_title_session(Uuid::new_v4(), &renamed), None);
    }
}

#[cfg(test)]
mod indicator_priority_tests {
    use super::{TabIndicator, TabIndicatorState, indicator_for};

    const ALL: TabIndicatorState<'static> = TabIndicatorState {
        split_color: Some(2),
        disconnected: true,
        notification: Some(("dialog-information-symbolic", "done")),
        view_only: true,
    };

    #[test]
    fn each_state_outranks_the_ones_after_it() {
        assert_eq!(indicator_for(ALL), TabIndicator::SplitColor(2));
        let no_split = TabIndicatorState {
            split_color: None,
            ..ALL
        };
        assert_eq!(indicator_for(no_split), TabIndicator::Disconnected);
        let online = TabIndicatorState {
            disconnected: false,
            ..no_split
        };
        assert_eq!(
            indicator_for(online),
            TabIndicator::Notification("dialog-information-symbolic", "done")
        );
        let quiet = TabIndicatorState {
            notification: None,
            ..online
        };
        assert_eq!(indicator_for(quiet), TabIndicator::ViewOnly);
        let plain = TabIndicatorState {
            view_only: false,
            ..quiet
        };
        assert_eq!(indicator_for(plain), TabIndicator::None);
    }
}

#[cfg(test)]
mod tab_tooltip_tests {
    use super::TerminalNotebook;

    #[test]
    fn title_only_tooltip_is_just_the_title() {
        assert_eq!(
            TerminalNotebook::tab_tooltip("prod-db", None, None),
            "prod-db"
        );
        // An empty host must not add a blank second line.
        assert_eq!(
            TerminalNotebook::tab_tooltip("prod-db", Some(""), None),
            "prod-db"
        );
    }

    #[test]
    fn host_and_group_each_get_their_own_line() {
        assert_eq!(
            TerminalNotebook::tab_tooltip("prod-db", Some("10.0.0.5"), None),
            "prod-db\n10.0.0.5"
        );
        assert_eq!(
            TerminalNotebook::tab_tooltip("prod-db", None, Some("Production")),
            "prod-db\n[Production]"
        );
        // The group line stays last, so the group strip/append logic in
        // `set_tab_group` keeps finding it and leaves the host line alone.
        assert_eq!(
            TerminalNotebook::tab_tooltip("prod-db", Some("10.0.0.5"), Some("Production")),
            "prod-db\n10.0.0.5\n[Production]"
        );
    }

    // The working-directory line is added by `update_session_cwd` through
    // `strip_cwd_line`, which must remove exactly its own line wherever it sits.
    const CWD: &str = TerminalNotebook::CWD_TOOLTIP_PREFIX; // "\n📁 "

    #[test]
    fn strip_cwd_line_is_a_noop_without_one() {
        assert_eq!(
            TerminalNotebook::strip_cwd_line("prod-db\n10.0.0.5"),
            "prod-db\n10.0.0.5"
        );
    }

    #[test]
    fn strip_cwd_line_removes_a_trailing_cwd() {
        let t = format!("prod-db\n10.0.0.5{CWD}/var/log");
        assert_eq!(TerminalNotebook::strip_cwd_line(&t), "prod-db\n10.0.0.5");
    }

    #[test]
    fn strip_cwd_line_removes_a_cwd_followed_by_a_group_line() {
        // A group toggle may append after the CWD line; the strip must remove
        // only the CWD line and keep the group line and its leading newline.
        let t = format!("prod-db{CWD}/home/me\n[Production]");
        assert_eq!(
            TerminalNotebook::strip_cwd_line(&t),
            "prod-db\n[Production]"
        );
    }

    #[test]
    fn stripping_then_appending_replaces_in_place() {
        let t = format!("prod-db{CWD}/old\n[Production]");
        let base = TerminalNotebook::strip_cwd_line(&t);
        assert_eq!(base, "prod-db\n[Production]");
        // Appending the fresh CWD line, then stripping again, returns the base —
        // the update is idempotent however many times the directory changes.
        let updated = format!("{base}{CWD}/new");
        assert_eq!(updated, format!("prod-db\n[Production]{CWD}/new"));
        assert_eq!(TerminalNotebook::strip_cwd_line(&updated), base);
    }

    #[test]
    fn split_cwd_line_returns_the_line_for_reappending() {
        let t = format!("prod-db\n10.0.0.5{CWD}/var/log");
        let (without, cwd) = TerminalNotebook::split_cwd_line(&t);
        assert_eq!(without, "prod-db\n10.0.0.5");
        assert_eq!(cwd.as_deref(), Some(format!("{CWD}/var/log").as_str()));
        // Re-appending the lifted line restores the original exactly.
        assert_eq!(format!("{without}{}", cwd.unwrap()), t);
    }

    #[test]
    fn split_cwd_line_is_none_without_one() {
        let (without, cwd) = TerminalNotebook::split_cwd_line("prod-db\n[Production]");
        assert_eq!(without, "prod-db\n[Production]");
        assert_eq!(cwd, None);
    }

    // The tooltip mutators that rebuild the host/group/broadcast portion must
    // lift the CWD line out first and re-append it, so a group assignment, a
    // broadcast toggle or a rename never drops or mis-orders the directory.
    // The tests call the transformations the mutators themselves use.

    fn broadcast_tooltip(tooltip: &str, member: bool) -> String {
        TerminalNotebook::broadcast_tooltip(tooltip, member)
    }

    fn group_tooltip(tooltip: &str, group: &str) -> String {
        TerminalNotebook::grouped_tooltip(tooltip, group)
    }

    #[test]
    fn tab_menu_set_group_keeps_the_cwd_line_last() {
        // Review of #421, finding 5: the tab menu's Set Group lifted the panes
        // line but not the directory line, so the group line landed after 📁.
        let t = format!("prod-db\n10.0.0.5{CWD}/var/log");
        assert_eq!(
            group_tooltip(&t, "Production"),
            format!("prod-db\n10.0.0.5\n[Production]{CWD}/var/log")
        );
        // Regrouping replaces the group line in place.
        let regrouped = group_tooltip(&group_tooltip(&t, "Production"), "Staging");
        assert_eq!(
            regrouped,
            format!("prod-db\n10.0.0.5\n[Staging]{CWD}/var/log")
        );
    }

    #[test]
    fn removing_a_group_keeps_the_cwd_and_panes_lines() {
        const PANES: &str = "\nPanes: server_A, server_B";
        let t = format!("server_A\n10.0.0.5\n[Production]{PANES}{CWD}/var/log");
        assert_eq!(
            TerminalNotebook::ungrouped_tooltip(&t),
            Some(format!("server_A\n10.0.0.5{PANES}{CWD}/var/log"))
        );
        // No group line: nothing to remove, the tooltip is left alone.
        assert_eq!(
            TerminalNotebook::ungrouped_tooltip(&format!("prod-db{CWD}/var/log")),
            None
        );
    }

    #[test]
    fn a_split_tabs_panes_line_survives_broadcast_and_group_changes() {
        // Issue #421: the panes line is appended last, after a broadcast line;
        // turning broadcast off must still find and strip `[Broadcast]`, and
        // a group assignment must not cut the panes line off with it.
        const PANES: &str = "\nPanes: server_A, server_B";
        let split = format!("server_A\n10.0.0.5\n[Broadcast]{PANES}");
        assert_eq!(
            broadcast_tooltip(&split, false),
            format!("server_A\n10.0.0.5{PANES}")
        );
        assert_eq!(
            group_tooltip(&split, "Production"),
            format!("server_A\n10.0.0.5\n[Production]{PANES}")
        );
        // With a directory line too, both lines come back.
        let with_cwd = format!("server_A{PANES}{CWD}/var/log");
        assert_eq!(
            broadcast_tooltip(&with_cwd, true),
            format!("server_A\n[Broadcast]{PANES}{CWD}/var/log")
        );
    }

    #[test]
    fn broadcast_toggle_keeps_the_cwd_line() {
        let with_cwd = format!("prod-db\n10.0.0.5{CWD}/var/log");
        // Enabling broadcast keeps the directory, with broadcast before it.
        let on = broadcast_tooltip(&with_cwd, true);
        assert_eq!(on, format!("prod-db\n10.0.0.5\n[Broadcast]{CWD}/var/log"));
        // Disabling it again strips only the broadcast line, directory intact.
        let off = broadcast_tooltip(&on, false);
        assert_eq!(off, with_cwd);
    }

    #[test]
    fn group_assignment_keeps_the_cwd_line_even_with_broadcast_present() {
        // The exact clobber case: broadcast line sits before the CWD line.
        let t = format!("prod-db\n10.0.0.5\n[Broadcast]{CWD}/var/log");
        let grouped = group_tooltip(&t, "Production");
        // The group split lands on `[Broadcast]` (not the CWD line), and the
        // directory is re-appended last rather than discarded.
        assert_eq!(
            grouped,
            format!("prod-db\n10.0.0.5\n[Production]{CWD}/var/log")
        );
    }

    #[test]
    fn osc7_uri_keeps_the_path_for_a_remote_host() {
        // The remote case GIO's File::path() drops to None — we must keep the
        // path and ignore the authority.
        assert_eq!(
            TerminalNotebook::path_from_osc7_uri("file://remotehost/var/log"),
            Some("/var/log".to_string())
        );
        // Local / empty authority still works.
        assert_eq!(
            TerminalNotebook::path_from_osc7_uri("file:///home/me"),
            Some("/home/me".to_string())
        );
        assert_eq!(
            TerminalNotebook::path_from_osc7_uri("file://localhost/etc"),
            Some("/etc".to_string())
        );
    }

    #[test]
    fn osc7_uri_percent_decodes_and_rejects_non_file() {
        assert_eq!(
            TerminalNotebook::path_from_osc7_uri("file://host/home/a%20b/%D1%82"),
            Some("/home/a b/т".to_string())
        );
        // Non-file scheme or no path → None (CWD line removed).
        assert_eq!(TerminalNotebook::path_from_osc7_uri("http://host/x"), None);
        assert_eq!(TerminalNotebook::path_from_osc7_uri("file://host"), None);
    }

    #[test]
    fn rename_keeps_the_cwd_line() {
        // `retitle_session` replaces the header and keeps the CWD line.
        let old = format!("prod-db\n10.0.0.5{CWD}/var/log");
        let rebuilt = crate::terminal::split_title::with_tooltip_header(&old, "renamed\n10.0.0.5");
        assert_eq!(rebuilt, format!("renamed\n10.0.0.5{CWD}/var/log"));
    }

    /// A retitle swaps only the header: the group and broadcast lines, the
    /// panes line and the directory line stay, in their order (issue #597).
    #[test]
    fn a_retitle_keeps_every_line_after_the_header() {
        let panes =
            crate::terminal::split_title::panes_tooltip_line(&["a".to_owned(), "b".to_owned()])
                .unwrap_or_default();
        let old = format!("PVE\n[ci]\n[Broadcast]{panes}{CWD}/root");
        let rebuilt =
            crate::terminal::split_title::with_tooltip_header(&old, "Customer1 / Linux / PVE");
        assert_eq!(
            rebuilt,
            format!("Customer1 / Linux / PVE\n[ci]\n[Broadcast]{panes}{CWD}/root")
        );
        assert_eq!(
            crate::terminal::split_title::with_tooltip_header("PVE", "Customer1 / PVE"),
            "Customer1 / PVE"
        );
    }
}

/// The tab indicator slot: which state it shows, and when that state goes.
/// Each test initialises GTK, which a process does on one thread only, so
/// each runs in a process of its own (`scripts/run-ignored-gui-tests.sh`).
#[cfg(test)]
mod tab_indicator_tests {
    use gtk4::prelude::*;
    use libadwaita as adw;
    use uuid::Uuid;

    use crate::i18n::i18n;
    use crate::terminal::TerminalNotebook;

    /// Adds an embedded tab for `session` and returns its page.
    fn add_tab(notebook: &TerminalNotebook, session: Uuid) -> adw::TabPage {
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        notebook.add_embedded_session_tab(session, Uuid::from_u128(9), "s", "vnc", &content, None);
        page_of(notebook, session)
    }

    /// The page the notebook keeps for `session`.
    fn page_of(notebook: &TerminalNotebook, session: Uuid) -> adw::TabPage {
        notebook
            .sessions_map()
            .borrow()
            .get(&session)
            .cloned()
            .expect("the session has a tab")
    }

    /// Whether a tab's indicator is the View Only eye: the generated icon,
    /// with its tooltip.
    fn shows_the_eye(page: &adw::TabPage) -> bool {
        let eye = crate::split_view::create_view_only_icon(16).expect("the eye icon is built");
        page.indicator_icon()
            .is_some_and(|icon| icon.equal(Some(&eye)))
            && page.indicator_tooltip().as_str() == i18n("View Only")
    }

    /// Whether the page's indicator is the generated red disconnected mark,
    /// with its tooltip.
    fn shows_the_disconnected_mark(page: &adw::TabPage) -> bool {
        let mark = crate::split_view::create_disconnected_icon(16).expect("the mark is built");
        page.indicator_icon()
            .is_some_and(|icon| icon.equal(Some(&mark)))
            && page.indicator_tooltip().as_str() == i18n("Session disconnected")
    }

    /// The theme icon a tab's indicator shows: the command notification is a
    /// theme icon, the eye and the offline mark are not.
    fn themed_indicator(page: &adw::TabPage) -> Option<String> {
        page.indicator_icon()
            .and_downcast::<gtk4::gio::ThemedIcon>()
            .and_then(|icon| icon.names().first().map(ToString::to_string))
    }

    /// The View Only eye is the tab's indicator icon (the generated eye, with
    /// a "View Only" tooltip) and the title carries no emoji, so the state
    /// shows whatever emoji fonts are installed. The offline mark outranks the
    /// eye while it lasts, and the eye comes back on reconnect.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_view_only_eye_is_the_tabs_indicator_icon() {
        if adw::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        let session = Uuid::from_u128(61);
        let page = add_tab(&notebook, session);

        notebook.set_view_only_marker(session, true);
        assert!(
            shows_the_eye(&page),
            "the View Only eye must be the tab's indicator icon"
        );
        assert_eq!(
            page.title().as_str(),
            "s",
            "the title must stay free of the eye emoji"
        );

        notebook.set_view_only_marker(session, false);
        assert!(
            page.indicator_icon().is_none(),
            "toggling off must clear the indicator"
        );

        notebook.set_view_only_marker(session, true);
        notebook.mark_tab_disconnected(session);
        assert!(
            shows_the_disconnected_mark(&page),
            "the offline mark outranks the eye"
        );
        notebook.mark_tab_connected(session);
        assert!(shows_the_eye(&page), "reconnecting must bring the eye back");
    }

    /// Switching to a tab runs [`TerminalNotebook::acknowledge_tab`] (from the
    /// window's tab-selection handler), and it must leave the View Only eye in
    /// place: the acknowledgement used to clear the whole indicator slot, so
    /// selecting a View Only tab wiped its eye. A command notification
    /// outranks the eye until the acknowledgement clears it, together with
    /// `needs-attention`.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_tab_switch_acknowledgement_keeps_the_view_only_eye() {
        if adw::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        let session = Uuid::from_u128(62);
        let page = add_tab(&notebook, session);
        notebook.set_view_only_marker(session, true);

        notebook.acknowledge_tab(session);
        assert!(
            shows_the_eye(&page),
            "selecting a View Only tab must keep its eye"
        );

        notebook.set_tab_notification(session, "object-select-symbolic", "");
        page.set_needs_attention(true);
        assert_eq!(
            themed_indicator(&page).as_deref(),
            Some("object-select-symbolic"),
            "a command notification outranks the eye"
        );
        notebook.acknowledge_tab(session);
        assert!(
            shows_the_eye(&page),
            "the acknowledgement must clear the notification and keep the eye"
        );
        assert!(!page.needs_attention());
        assert!(
            !notebook
                .notification_indicators
                .borrow()
                .contains_key(&session)
        );
    }

    /// A command notification belongs to its tab page. It goes when the page
    /// does, whether the session moves into a split (its tab is parked) or
    /// ends, and a session without a tab records none. A restored tab shows
    /// the lasting state at once, the View Only eye here.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_notification_leaves_with_its_tab_and_a_restored_tab_shows_the_eye() {
        if adw::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        let session = Uuid::from_u128(63);
        add_tab(&notebook, session);
        notebook.set_view_only_marker(session, true);
        notebook.set_tab_notification(session, "dialog-information-symbolic", "");
        let recorded = |notebook: &TerminalNotebook| {
            notebook
                .notification_indicators
                .borrow()
                .contains_key(&session)
        };

        notebook.park_session_tab(session);
        assert!(
            !recorded(&notebook),
            "parking must drop the notification with the page"
        );
        notebook.set_tab_notification(session, "dialog-information-symbolic", "");
        assert!(
            !recorded(&notebook),
            "a session without a tab must record no notification"
        );

        assert!(notebook.restore_session_tab(session));
        assert!(
            shows_the_eye(&page_of(&notebook, session)),
            "a restored tab must show its eye at once"
        );

        notebook.set_tab_notification(session, "dialog-information-symbolic", "");
        assert!(recorded(&notebook));
        notebook.close_tab(session);
        assert!(!recorded(&notebook), "closing must drop the notification");
        assert!(
            !notebook.is_view_only_session(session),
            "closing must end the View Only state"
        );
    }
}
