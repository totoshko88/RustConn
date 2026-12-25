//! Tab creation, closing, parking, and reparenting.
//!
//! Extracted from `terminal/mod.rs` to reduce module complexity.
//! Contains methods for creating terminal/VNC/RDP/Web tabs and managing
//! their lifecycle (close, park, restore, reparent).

use super::*;

impl TerminalNotebook {
    // ========================================================================
    // Welcome Tab
    // ========================================================================

    /// Creates the welcome tab content — uses the full welcome screen with features.
    pub(super) fn create_welcome_tab() -> GtkBox {
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);

        // Use the full welcome content from SplitViewBridge for consistency
        let status_page = crate::split_view::SplitViewBridge::create_welcome_content_static();
        container.append(&status_page);
        container
    }

    /// Appends the Welcome tab to an empty `TabView`.
    ///
    /// Shared by both paths that can empty the tab bar: a normal tab close and
    /// parking the last tab into a detached window (issue #236). The caller
    /// checks the user preference and that no pages are left.
    pub(super) fn append_welcome_page(tab_view: &adw::TabView) {
        let welcome = Self::create_welcome_tab();
        let welcome_wrap = TabPageContainer::welcome(&welcome.upcast::<gtk4::Widget>());
        let welcome_page = tab_view.append(welcome_wrap.widget());
        welcome_page.set_title(&i18n("Welcome"));
        welcome_page.set_icon(Some(&gio::ThemedIcon::new("go-home-symbolic")));
    }

    /// Gets the icon name for a protocol.
    pub(super) fn get_protocol_icon(protocol: &str) -> &'static str {
        rustconn_core::get_protocol_icon_by_name(protocol)
    }

    /// Removes the welcome page if it exists.
    ///
    /// Called by every session/tab-creation path *after* the new real page has
    /// been appended **and selected**. The Welcome tab is a placeholder for an
    /// empty notebook (issue #232), so as soon as any real tab exists it must
    /// go. Ordering matters: `AdwTabView::close_page` on the currently-selected
    /// *sole* page defers its reselection to an idle callback, so closing
    /// Welcome *before* the real page was added left it stranded beside the
    /// first tab (`Welcome ⋮ fish1`) while the second tab — where Welcome was no
    /// longer selected — closed synchronously. Running this after the real page
    /// is appended and selected means Welcome is never the selected page at
    /// close time, so it closes immediately on the first tab too.
    ///
    /// The placeholder is found by the marker `TabPageContainer::welcome` puts
    /// on its child, never by title: a session tab named "Welcome" (or the
    /// translation of it) is a real session and must not be closed.
    pub(super) fn remove_welcome_page(&self) {
        let welcome = (0..self.tab_view.n_pages())
            .map(|i| self.tab_view.nth_page(i))
            .find(|page| TabPageContainer::is_welcome(&page.child()));
        if let Some(page) = welcome {
            self.tab_view.close_page(&page);
        }
    }

    /// Closes the selected tab when it belongs to no session, such as a
    /// recording playback tab.
    ///
    /// Returns `false` when there is no such tab to close: nothing is selected,
    /// the selected page is the Welcome placeholder, or it holds a session (those
    /// close through [`Self::close_tab`]). `win.close-tab` closes the window
    /// in that case, so a playback tab must not be mistaken for an empty window.
    pub fn close_selected_sessionless_page(&self) -> bool {
        let Some(page) = self.tab_view.selected_page() else {
            return false;
        };
        if TabPageContainer::is_welcome(&page.child())
            || self.sessions.borrow().values().any(|p| p == &page)
        {
            return false;
        }
        self.tab_view.close_page(&page);
        true
    }

    /// Restores the Welcome page when the configured empty-notebook conditions hold.
    pub(super) fn ensure_welcome_page(&self) {
        if self.show_welcome.get()
            && self.sessions.borrow().is_empty()
            && self.tab_view.n_pages() == 0
        {
            Self::append_welcome_page(&self.tab_view);
        }
    }

    // ========================================================================
    // Tab Tooltip Helper
    // ========================================================================

    /// Builds a tab tooltip from a session title, its host, and its group.
    ///
    /// One place decides the layout — title, then the host line the embedded
    /// creation paths add, then the group line `set_tab_group` appends — so a tab
    /// recreated after a park or a rename is indistinguishable from the original.
    pub(super) fn tab_tooltip(title: &str, host: Option<&str>, group: Option<&str>) -> String {
        use std::fmt::Write;

        let mut tooltip = title.to_owned();
        if let Some(host) = host.filter(|host| !host.is_empty()) {
            tooltip.push('\n');
            tooltip.push_str(host);
        }
        if let Some(group) = group {
            // Writing into a String never fails; the result is discarded the
            // same way the other string builders in the GUI do it.
            let _ = write!(tooltip, "\n[{group}]");
        }
        tooltip
    }

    /// Extracts the filesystem path from an OSC 7 `file://` current-directory
    /// URI, independent of whether the authority is the local host.
    ///
    /// OSC 7 reports `file://<host>/<path>`. `gio::File::for_uri(..).path()`
    /// resolves a path only for a local/empty/`localhost` authority and returns
    /// `None` for any other hostname — so for a genuinely *remote* session (the
    /// whole point of the feature) the directory would never appear. Parse the
    /// URI ourselves instead: take everything from the path-separating `/` after
    /// the authority and percent-decode it. The host portion is intentionally
    /// dropped (the tab already shows the host on its own tooltip line).
    ///
    /// Returns `None` for a non-`file:` scheme or a URI with no path, so the
    /// caller removes the CWD line (unchanged behaviour for those).
    pub(super) fn path_from_osc7_uri(uri: &str) -> Option<String> {
        let rest = uri.strip_prefix("file://")?;
        // `rest` is `<authority><path>`; the path starts at the first `/`
        // (authority may be empty for `file:///path`, giving a leading `/`).
        let path = &rest[rest.find('/')?..];
        if path.is_empty() {
            return None;
        }
        Some(Self::percent_decode(path))
    }

    /// Minimal percent-decoder for an OSC 7 path (`%XX` → byte), lossy-UTF-8 on
    /// the result. Unlike a full URI decoder it touches only `%XX`; anything
    /// else is passed through, so a malformed escape is kept verbatim.
    fn percent_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    out.push((hi * 16 + lo) as u8);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Marker prefixing the working-directory line in a tab tooltip.
    ///
    /// A distinctive, stable prefix so the line can be stripped and re-applied
    /// idempotently. The CWD updater appends it last and never rebuilds the
    /// rest of the tooltip; conversely every mutator that *does* rebuild the
    /// host/group/broadcast portion (`set_tab_group`,
    /// `set_broadcast_member_marker`, `apply_session_label`) lifts this line out
    /// via [`Self::split_cwd_line`] and re-appends it, so the two never fight
    /// and the directory survives a group assignment, a broadcast toggle or a
    /// rename.
    pub(super) const CWD_TOOLTIP_PREFIX: &'static str = "\n\u{1f4c1} ";

    /// Stores a session's latest remote CWD and refreshes its tab tooltip line.
    ///
    /// `dir` is `None` when the directory could not be resolved; the line is then
    /// removed. The update replaces only the trailing CWD line (identified by
    /// [`Self::CWD_TOOLTIP_PREFIX`]), leaving the title, host and any group /
    /// broadcast markers untouched.
    ///
    /// A split tab shows the directory of the session it is named after
    /// (issue #421), so a session that sits in a split — as owner or in a
    /// pane — has its split tab re-derived instead.
    pub(super) fn update_session_cwd(
        chrome: &super::split_title::TabChrome,
        session_id: Uuid,
        dir: Option<String>,
    ) {
        match &dir {
            Some(d) => {
                chrome
                    .session_cwd
                    .borrow_mut()
                    .insert(session_id, d.clone());
            }
            None => {
                chrome.session_cwd.borrow_mut().remove(&session_id);
            }
        }

        if Self::refresh_split_tabs_for(chrome, session_id, None) {
            return;
        }

        let Some(page) = chrome.sessions.borrow().get(&session_id).cloned() else {
            return;
        };
        let tooltip = page.tooltip().unwrap_or_default().to_string();
        // Remove any existing CWD line wherever it sits — not assuming it is
        // last, since a later group/broadcast toggle may append after it. The
        // line runs from its marker to the next line break (or end of string).
        let without_cwd = Self::strip_cwd_line(&tooltip);
        // Append the fresh CWD line at the end when we have one.
        let new_tooltip = match dir {
            Some(d) => format!("{without_cwd}{}{d}", Self::CWD_TOOLTIP_PREFIX),
            None => without_cwd,
        };
        page.set_tooltip(&new_tooltip);
    }

    /// Removes the single CWD line (marker to the following newline, or to the
    /// end) from a tooltip, leaving everything else in place.
    pub(super) fn strip_cwd_line(tooltip: &str) -> String {
        Self::split_cwd_line(tooltip).0
    }

    /// Splits a tooltip into its CWD-free text and the CWD line (if present).
    ///
    /// Returns `(without_cwd, cwd_line)` where `cwd_line` is the full line
    /// including its leading [`Self::CWD_TOOLTIP_PREFIX`] (so it can be
    /// re-appended verbatim). Any tooltip mutator that rebuilds the host/group/
    /// broadcast portion must call this first and re-append `cwd_line` at the
    /// end, so the working-directory line survives a group assignment, a
    /// broadcast toggle or a rename — it is maintained independently of those
    /// lines, as the feature documents.
    pub(super) fn split_cwd_line(tooltip: &str) -> (String, Option<String>) {
        // The marker itself begins with `\n`; the line's content ends at the
        // next `\n` after the marker, or at the end of the string. The split
        // tab's panes line is cut out by the same rule.
        super::split_title::split_marked_line(tooltip, Self::CWD_TOOLTIP_PREFIX)
    }

    // ========================================================================
    // Terminal Tab Creation
    // ========================================================================

    /// Arms `automation`'s Expect rules on `terminal` for `session_id`.
    ///
    /// The one place an `AutomationSession` is built, shared by the initial
    /// attach in [`Self::create_terminal_tab_with_settings`] and the in-place
    /// reconnect in [`Self::reattach_automation`], so the two cannot drift.
    /// `variables` must be the full set from
    /// `window::protocols::automation_variables`: rules whose response uses a
    /// variable missing from it are dropped as undefined. `kept_history_rule`
    /// is the reconnect rule below the scrollback a reconnect kept, if any.
    fn arm_automation(
        &self,
        session_id: Uuid,
        terminal: &Terminal,
        automation: Option<&AutomationConfig>,
        variables: &[rustconn_core::Variable],
        kept_history_rule: Option<String>,
    ) {
        let Some(cfg) = automation.filter(|cfg| !cfg.expect_rules.is_empty()) else {
            return;
        };

        // Build a VariableManager for substituting ${VAR} in Expect responses
        let mut var_manager = rustconn_core::variables::VariableManager::new();
        for var in variables {
            var_manager.set_global(var.clone());
        }

        let rules = prepare_rules_from_config(&cfg.expect_rules, &var_manager);
        if !rules.is_empty() {
            let session = AutomationSession::new(terminal.clone(), rules, kept_history_rule);
            self.automation_sessions
                .borrow_mut()
                .insert(session_id, session);
        }
    }

    /// Re-arms the Expect rules of a session after an in-place reconnect.
    ///
    /// `prepare_for_reconnect` drops the old `AutomationSession`; the reconnect
    /// path calls this immediately before it spawns the new process. A previous
    /// session for the id is replaced, which cancels its timer. When the
    /// reconnect kept the scrollback, the rules match only below its reconnect
    /// rule (see `kept_history_rules`).
    pub(crate) fn reattach_automation(
        &self,
        session_id: Uuid,
        automation: &AutomationConfig,
        variables: &[rustconn_core::Variable],
    ) {
        if let Some(terminal) = self.get_terminal(session_id) {
            let kept_history_rule = self.kept_history_rules.borrow().get(&session_id).cloned();
            self.arm_automation(
                session_id,
                &terminal,
                Some(automation),
                variables,
                kept_history_rule,
            );
        }
    }

    /// Creates a new terminal tab with specific settings
    ///
    /// When `theme_override` is `Some`, the per-connection colors are applied
    /// on top of the global theme. When `None`, the global theme is used as-is.
    ///
    /// `global_variables` are used to substitute `${VAR}` references in
    /// Expect-rule responses before the automation session is created.
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    pub fn create_terminal_tab_with_settings(
        &self,
        connection_id: Uuid,
        title: &str,
        protocol: &str,
        automation: Option<&AutomationConfig>,
        settings: &rustconn_core::config::TerminalSettings,
        theme_override: Option<&rustconn_core::models::ConnectionThemeOverride>,
        global_variables: &[rustconn_core::Variable],
    ) -> Uuid {
        let session_id = Uuid::new_v4();

        let terminal = Terminal::new();
        terminal.set_hexpand(true);
        terminal.set_vexpand(true);

        // Focus-based accelerator suspend (#197): when the VTE gains focus,
        // single-Ctrl chords (Ctrl+F/P/N…) must reach the shell instead of the
        // app accelerators; restore them when focus leaves. The actual
        // suspend/restore (and the `terminal_passthrough_ctrl` setting) is
        // decided by the listener wired via `set_on_terminal_focus`.
        self.attach_focus_passthrough(&terminal);
        // In passthrough the desktop shortcuts go to the terminal too. `Local`
        // because nothing else may take them: without passthrough Alt+Tab is
        // expected to switch windows, whatever the auto-capture setting says.
        self.attach_shortcut_inhibit(
            &terminal,
            Some(Rc::new(std::cell::Cell::new(Some(
                rustconn_core::models::RdpKeyboardHook::Local,
            )))),
        );

        // A new tab has no history above its first connection.
        self.arm_automation(session_id, &terminal, automation, global_variables, None);

        // Apply user settings
        config::configure_terminal_with_settings(&terminal, settings);

        // Ctrl+click URL opening — installed once at widget creation; moving the
        // terminal between a tab, a split pane and a detached window keeps it.
        super::link_open::setup_link_opening(&terminal);

        // A terminal that takes the focus before it is realized keeps an
        // unfocused input method in VTE: no dead keys, IBus or Fcitx on
        // Wayland. Installed once here, it follows the widget like the link
        // handler above.
        super::im_focus::keep_input_method_focused(&terminal);

        // Apply per-connection theme override (if present) on top of the global theme
        if let Some(override_colors) = theme_override {
            let base_theme =
                TerminalTheme::resolve(&settings.color_theme, crate::app::system_is_dark());
            config::apply_theme_override_with_base(&terminal, override_colors, &base_theme);
        }

        // VTE implements GtkScrollable natively — no ScrolledWindow needed.
        // Wrapping in ScrolledWindow intercepts mouse events and breaks
        // ncurses apps (mc, htop) that rely on VTE's internal mouse handling.
        // Instead, pair VTE with a standalone GtkScrollbar connected to its
        // vadjustment — the same approach used by GNOME Terminal.
        let terminal_row = GtkBox::new(Orientation::Horizontal, 0);
        terminal_row.set_hexpand(true);
        terminal_row.set_vexpand(true);
        terminal_row.append(&terminal);

        if settings.show_scrollbar {
            let scrollbar =
                gtk4::Scrollbar::new(Orientation::Vertical, terminal.vadjustment().as_ref());
            terminal_row.append(&scrollbar);
        }

        // Wrap terminal_row in an Overlay so the highlight DrawingArea can
        // be layered on top without interfering with VTE input.
        let terminal_overlay = gtk4::Overlay::new();
        terminal_overlay.set_child(Some(&terminal_row));
        terminal_overlay.set_hexpand(true);
        terminal_overlay.set_vexpand(true);

        // Outer vertical container: terminal row on top, monitoring bar below.
        // get_session_container() returns this box so monitoring can append to it.
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);
        container.append(&terminal_overlay);

        // A connection tab starts under a "Connecting to …" card, which the
        // client's first output takes down. Its output observer is registered
        // here, once: a reconnect only re-arms the card.
        self.add_connecting_card(session_id, protocol, title, &terminal, &terminal_overlay);

        // Right-click context menu actions installed on the terminal widget
        // so they follow it when reparented between TabView and split view.
        // When `right_click_pastes` is enabled (#349) this installs a paste
        // gesture instead of the native menu.
        //
        // Its Reconnect entry re-checks the ended-session state on activation,
        // as R does, and then does what the banner's button does.
        let reconnect: Rc<dyn Fn()> = {
            let on_reconnect = Rc::clone(&self.on_reconnect);
            let reconnect_shown = Rc::clone(&self.reconnect_shown);
            let disconnected = Rc::clone(&self.disconnected_sessions);
            Rc::new(move || {
                let available = session_lifecycle::ended_session_actions_available(
                    reconnect_shown.borrow().contains(&session_id),
                    disconnected.borrow().contains(&session_id),
                );
                if !available {
                    return;
                }
                if let Some(ref callback) = *on_reconnect.borrow() {
                    callback(session_id, connection_id);
                }
            })
        };
        if let Some(item) = config::setup_context_menu(
            &terminal,
            &self.snippet_menu_section,
            &self.script_menu_section,
            settings.right_click_pastes,
            reconnect,
        ) {
            self.vte_reconnect_items
                .borrow_mut()
                .insert(session_id, item);
        }

        // Every move between a tab, a split pane and a window rebuilds the
        // box around this terminal, dropping a reconnect banner with it, and
        // maps the terminal again. Deferred, because `map` fires while the
        // split adapter is borrowed, and the hook reads it again.
        {
            let hook = Rc::clone(&self.on_terminal_mapped);
            terminal.connect_map(move |_| {
                let Some(hook) = hook.borrow().as_ref().map(Rc::clone) else {
                    return;
                };
                glib::idle_add_local_once(move || hook(session_id));
            });
        }

        // Drag-and-drop: insert shell-escaped file paths when files are
        // dragged from a file manager onto the terminal (GNOME Terminal behavior).
        file_drop::setup_file_drop_target(&terminal);

        // Wrap in TabPageContainer to guarantee non-zero allocation for TabOverview
        let tab_container = TabPageContainer::single(&container);

        // Add page to TabView — child is the TabPageContainer outer box
        let page = self.tab_view.append(tab_container.widget());
        page.set_title(title);
        page.set_icon(Some(&crate::icon_render::tab_icon(
            &self.connection_icon_for(connection_id),
            Self::get_protocol_icon(protocol),
        )));
        page.set_tooltip(title);

        // Store session data
        self.sessions.borrow_mut().insert(session_id, page.clone());
        // The tab shows a spinner while its attempt runs (issue #512). Wired
        // here, after the page is registered, so the card's current state is
        // applied at once.
        if let Some(card) = self.connecting_cards.borrow().get(&session_id) {
            card.connect_armed_changed(self.tab_loading_setter(session_id));
        }
        let terminal_for_focus = terminal.clone();

        // Shell integration: give the session a mark registry and feed it
        // from the remote shell's command-end events. A no-op on a build below the
        // `vte-0-78` feature, and dormant on a host without `vte.sh` sourced.
        // (shell-integration-osc133 spec, task 5.)
        let mark_registry = Rc::new(RefCell::new(mark_registry::MarkRegistry::new()));
        termprops::connect_shell_integration(&terminal, Rc::clone(&mark_registry));
        // Failure-marker layer reads the same registry (task 6). Invisible until
        // a command fails; dropped with the session on tab close.
        let failed_marker =
            failed_marker::FailedMarkerOverlay::attach(&terminal, Rc::clone(&mark_registry));
        self.failed_markers
            .borrow_mut()
            .insert(session_id, failed_marker);
        self.mark_registries
            .borrow_mut()
            .insert(session_id, mark_registry);

        // Show the remote working directory on the tab tooltip (OSC 7, emitted
        // by the same vte.sh that drives shell integration). Updated live as the
        // shell reports it; a no-op on a host that never sends OSC 7.
        //
        // `current_directory_uri[_changed]` is deprecated in VTE 0.78 in favour
        // of the `vte.cwd` termprop, but reading that needs `ref_termprop_uri()`,
        // which vte4 0.10 does not generate (see the `termprops` module docs), so
        // the deprecated accessor is the only working route today. Swap to the
        // termprop once the bindings expose it.
        // The deprecation is marked only in the v0_78+ bindings, so the expect
        // is scoped to that feature or it is unfulfilled on the default build.
        #[cfg_attr(
            feature = "vte-0-78",
            expect(
                deprecated,
                reason = "vte.cwd termprop needs ref_termprop_uri(), ungenerated in vte4 0.10"
            )
        )]
        {
            let chrome = self.tab_chrome();
            terminal.connect_current_directory_uri_changed(move |term| {
                let dir = term
                    .current_directory_uri()
                    .and_then(|uri| Self::path_from_osc7_uri(&uri));
                Self::update_session_cwd(&chrome, session_id, dir);
            });
        }

        self.terminals.borrow_mut().insert(session_id, terminal);
        Self::label_session_view(&self.terminals, &self.session_widgets, session_id, title);
        self.terminal_overlays
            .borrow_mut()
            .insert(session_id, terminal_overlay);
        self.tab_containers
            .borrow_mut()
            .insert(session_id, tab_container);

        self.session_info.borrow_mut().insert(
            session_id,
            TerminalSession {
                id: session_id,
                connection_id,
                name: title.to_string(),
                custom_label: false,
                protocol: protocol.to_string(),
                is_embedded: true,
                host: None,
                log_file: None,
                history_entry_id: None,
                tab_group: None,
                tab_color_index: None,
                connected_at: chrono::Utc::now(),
                reconnected_at: None,
                title_host: None,
            },
        );

        // Select the new page
        self.tab_view.set_selected_page(&page);

        // Drop the Welcome placeholder now that a real page exists and is
        // selected (see `remove_welcome_page`: doing this after the append is
        // what makes it fire on the very first tab, not only the second).
        self.remove_welcome_page();

        // Auto-focus the terminal so the user can type immediately (#79).
        // Use idle_add_local_once so the focus request runs after the page
        // is fully mapped, and only if this page is still selected (avoids
        // focus-stealing when multiple tabs open in quick succession).
        let tab_view_focus = self.tab_view.clone();
        let page_focus = page.clone();
        let terminal_focus = terminal_for_focus;
        glib::idle_add_local_once(move || {
            if tab_view_focus.selected_page().as_ref() == Some(&page_focus) {
                terminal_focus.grab_focus();
            }
        });

        // Notify listeners that a new terminal session was created.
        // Single choke point for per-session wiring (activity monitoring):
        // fires for every terminal protocol and for both synchronous and
        // async (port-checked) connection paths, regardless of which connect
        // action started the session.
        if let Some(ref callback) = *self.on_session_created.borrow() {
            callback(session_id, connection_id);
        }

        self.notify_tab_added(session_id, connection_id);

        session_id
    }

    // ========================================================================
    // VNC Tab Creation
    // ========================================================================

    /// Creates a new VNC session tab
    pub fn create_vnc_session_tab(self: &Rc<Self>, connection_id: Uuid, title: &str) -> Uuid {
        self.create_vnc_session_tab_with_host(connection_id, title, "")
    }

    /// Creates a new VNC session tab with host information
    pub fn create_vnc_session_tab_with_host(
        self: &Rc<Self>,
        connection_id: Uuid,
        title: &str,
        host: &str,
    ) -> Uuid {
        let session_id = Uuid::new_v4();

        let vnc_widget = Rc::new(VncSessionWidget::new());
        // Mirror the View Only toggle onto the tab (the eye on its indicator).
        // Wired here, once at creation: every VNC start path — credential
        // resolution, the sidebar Connect action, Quick Connect — goes through
        // this method, so none of them carries its own copy of the wiring.
        let notebook = Rc::downgrade(self);
        vnc_widget.connect_view_only_changed(move |view_only| {
            if let Some(notebook) = notebook.upgrade() {
                notebook.set_view_only_marker(session_id, view_only);
            }
        });

        // The first frame is the first sign of a connected session (issue #505).
        vnc_widget.connect_frame_arrived(self.established_marker(session_id));

        // #197: suspend single-Ctrl accelerators while the viewer has focus.
        self.attach_focus_passthrough(vnc_widget.widget());
        // #356: in passthrough, desktop shortcuts go to the remote desktop too.
        self.attach_shortcut_inhibit(vnc_widget.widget(), None);

        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);
        container.append(vnc_widget.widget());

        let tab_container = TabPageContainer::single(&container);
        let page = self.tab_view.append(tab_container.widget());
        page.set_title(title);
        page.set_icon(Some(&crate::icon_render::tab_icon(
            &self.connection_icon_for(connection_id),
            "video-joined-displays-symbolic",
        )));
        // The host is stored on the session below, so a tab rebuilt after a
        // detach or a rename produces this very tooltip again.
        let session_host = (!host.is_empty()).then(|| host.to_owned());
        page.set_tooltip(&Self::tab_tooltip(title, session_host.as_deref(), None));

        self.sessions.borrow_mut().insert(session_id, page.clone());
        vnc_widget.connect_connecting_changed(self.tab_loading_setter(session_id));
        // Register the container so split (switch_tab_to_split) and unsplit /
        // close-pane (reparent_terminal_to_tab) can swap this tab's content.
        self.tab_containers
            .borrow_mut()
            .insert(session_id, tab_container);
        self.session_widgets
            .borrow_mut()
            .insert(session_id, SessionWidgetStorage::Vnc(vnc_widget));
        Self::label_session_view(&self.terminals, &self.session_widgets, session_id, title);

        self.session_info.borrow_mut().insert(
            session_id,
            TerminalSession {
                id: session_id,
                connection_id,
                name: title.to_string(),
                custom_label: false,
                protocol: "vnc".to_string(),
                is_embedded: true,
                host: session_host,
                log_file: None,
                history_entry_id: None,
                tab_group: None,
                tab_color_index: None,
                connected_at: chrono::Utc::now(),
                reconnected_at: None,
                title_host: None,
            },
        );

        self.tab_view.set_selected_page(&page);
        // Drop the Welcome placeholder after the real page is selected (see
        // `remove_welcome_page`) so it clears on the first tab, not the second.
        self.remove_welcome_page();
        self.notify_tab_added(session_id, connection_id);
        session_id
    }

    // ========================================================================
    // Embedded Session Tab Creation (RDP, Web, External)
    // ========================================================================

    /// Adds an embedded RDP tab with the EmbeddedRdpWidget
    pub fn add_embedded_rdp_tab(
        self: &Rc<Self>,
        session_id: Uuid,
        connection_id: Uuid,
        title: &str,
        widget: Rc<EmbeddedRdpWidget>,
    ) {
        // Mirror the View Only toggle onto the tab (the eye on its indicator).
        // Wired here, once at creation, so both start paths that use this
        // method — credential resolution and Quick Connect — behave the same
        // without each carrying its own copy of the wiring.
        let notebook = Rc::downgrade(self);
        widget.connect_view_only_changed(move |view_only| {
            if let Some(notebook) = notebook.upgrade() {
                notebook.set_view_only_marker(session_id, view_only);
            }
        });
        // A frame from the server is the first sign of a connected session
        // (issue #505). Not the Connecting card's dismiss: that follows drawing,
        // which a viewer in a background tab never does.
        widget.connect_frame_arrived(self.established_marker(session_id));
        // #197: suspend single-Ctrl accelerators while the viewer has focus.
        self.attach_focus_passthrough(widget.widget());
        // #356: in passthrough, desktop shortcuts go to the remote desktop too.
        self.attach_shortcut_inhibit(widget.widget(), Some(widget.keyboard_hook_cell()));

        // Wrap in ToastOverlay for file DnD notifications
        let toast_overlay = libadwaita::ToastOverlay::new();
        toast_overlay.set_child(Some(widget.widget()));
        toast_overlay.set_hexpand(true);
        toast_overlay.set_vexpand(true);
        widget.set_toast_overlay(toast_overlay.clone());

        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);
        container.append(&toast_overlay);

        let tab_container = TabPageContainer::single(&container);
        let page = self.tab_view.append(tab_container.widget());
        page.set_title(title);
        page.set_icon(Some(&crate::icon_render::tab_icon(
            &self.connection_icon_for(connection_id),
            "computer-symbolic",
        )));
        page.set_tooltip(title);

        self.sessions.borrow_mut().insert(session_id, page.clone());
        widget.connect_connecting_changed(self.tab_loading_setter(session_id));
        // Register the container so split (switch_tab_to_split) and unsplit /
        // close-pane (reparent_terminal_to_tab) can swap this tab's content.
        self.tab_containers
            .borrow_mut()
            .insert(session_id, tab_container);
        self.session_widgets
            .borrow_mut()
            .insert(session_id, SessionWidgetStorage::EmbeddedRdp(widget));
        Self::label_session_view(&self.terminals, &self.session_widgets, session_id, title);

        self.session_info.borrow_mut().insert(
            session_id,
            TerminalSession {
                id: session_id,
                connection_id,
                name: title.to_string(),
                custom_label: false,
                protocol: "rdp".to_string(),
                is_embedded: true,
                host: None,
                log_file: None,
                history_entry_id: None,
                tab_group: None,
                tab_color_index: None,
                connected_at: chrono::Utc::now(),
                reconnected_at: None,
                title_host: None,
            },
        );

        self.tab_view.set_selected_page(&page);
        // Drop the Welcome placeholder after the real page is selected (see
        // `remove_welcome_page`) so it clears on the first tab, not the second.
        self.remove_welcome_page();
        self.notify_tab_added(session_id, connection_id);
    }

    /// Adds an embedded Web browser tab with the `EmbeddedWebWidget`.
    ///
    /// Creates a new tab page, stores the widget as
    /// `SessionWidgetStorage::EmbeddedWeb`, and selects the page.
    #[cfg(feature = "web-embedded")]
    pub fn add_embedded_web_tab(
        &self,
        session_id: Uuid,
        connection_id: Uuid,
        title: &str,
        widget: Rc<crate::embedded_web::EmbeddedWebWidget>,
    ) {
        // A committed page is the first sign of a connected tab (issue #505).
        widget.connect_committed(self.established_marker(session_id));
        // #197: suspend single-Ctrl accelerators while the viewer has focus.
        self.attach_focus_passthrough(widget.widget());
        // In passthrough, desktop shortcuts go to the page too.
        self.attach_shortcut_inhibit(
            widget.widget(),
            Some(Rc::new(std::cell::Cell::new(Some(
                rustconn_core::models::RdpKeyboardHook::Local,
            )))),
        );

        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);
        container.append(widget.widget());

        let tab_container = TabPageContainer::single(&container);
        let page = self.tab_view.append(tab_container.widget());
        page.set_title(title);
        page.set_icon(Some(&crate::icon_render::tab_icon(
            &self.connection_icon_for(connection_id),
            "web-browser-symbolic",
        )));
        page.set_tooltip(title);

        self.sessions.borrow_mut().insert(session_id, page.clone());
        widget.connect_connecting_changed(self.tab_loading_setter(session_id));
        self.tab_containers
            .borrow_mut()
            .insert(session_id, tab_container);
        self.session_widgets
            .borrow_mut()
            .insert(session_id, SessionWidgetStorage::EmbeddedWeb(widget));

        self.session_info.borrow_mut().insert(
            session_id,
            TerminalSession {
                id: session_id,
                connection_id,
                name: title.to_string(),
                custom_label: false,
                protocol: "web".to_string(),
                is_embedded: true,
                host: None,
                log_file: None,
                history_entry_id: None,
                tab_group: None,
                tab_color_index: None,
                connected_at: chrono::Utc::now(),
                reconnected_at: None,
                title_host: None,
            },
        );

        self.tab_view.set_selected_page(&page);
        // Drop the Welcome placeholder after the real page is selected (see
        // `remove_welcome_page`) so it clears on the first tab, not the second.
        self.remove_welcome_page();
        self.notify_tab_added(session_id, connection_id);
    }

    /// Adds an embedded session tab (for RDP/VNC external processes)
    pub fn add_embedded_session_tab(
        &self,
        session_id: Uuid,
        connection_id: Uuid,
        title: &str,
        protocol: &str,
        widget: &GtkBox,
        process: Option<Rc<RefCell<Option<std::process::Child>>>>,
    ) {
        let tab_container = TabPageContainer::single(widget);
        let page = self.tab_view.append(tab_container.widget());
        page.set_title(title);
        page.set_icon(Some(&crate::icon_render::tab_icon(
            &self.connection_icon_for(connection_id),
            Self::get_protocol_icon(protocol),
        )));
        page.set_tooltip(title);

        self.sessions.borrow_mut().insert(session_id, page.clone());

        // Store external process for cleanup on tab close
        if let Some(proc) = process {
            self.session_widgets
                .borrow_mut()
                .insert(session_id, SessionWidgetStorage::ExternalProcess(proc));
        }

        self.session_info.borrow_mut().insert(
            session_id,
            TerminalSession {
                id: session_id,
                connection_id,
                name: title.to_string(),
                custom_label: false,
                protocol: protocol.to_string(),
                is_embedded: false,
                host: None,
                log_file: None,
                history_entry_id: None,
                tab_group: None,
                tab_color_index: None,
                connected_at: chrono::Utc::now(),
                reconnected_at: None,
                title_host: None,
            },
        );

        self.tab_view.set_selected_page(&page);
        // Drop the Welcome placeholder after the real page is selected (see
        // `remove_welcome_page`) so it clears on the first tab, not the second.
        self.remove_welcome_page();
        self.notify_tab_added(session_id, connection_id);
    }
}

impl TerminalNotebook {
    // ========================================================================
    // Tab Parking (Split View Support)
    // ========================================================================

    /// Parks (temporarily removes) a session's tab when entering a split pane.
    ///
    /// Closing the tab page frees its place in the tab bar while the session
    /// (its live widget, metadata, terminal/viewer backing, connection state,
    /// history, monitoring state) stays alive. Keeping split guests out of the
    /// tab bar and Tab Overview avoids redundant placeholder tabs. The tab is
    /// recreated by [`Self::restore_session_tab`] when the session leaves the
    /// split. No-op if the session has no tab (already parked).
    pub fn park_session_tab(&self, session_id: Uuid) {
        // A session that is already parked for another reason lives somewhere
        // else entirely — a detached window today. Silently doing nothing would
        // leave it marked detached while its widget moved into a split, so
        // refuse loudly instead (issue #236).
        if self.is_detached(session_id) {
            tracing::warn!(
                session = %session_id,
                "refusing to park a session that lives in a detached window"
            );
            return;
        }
        if !self.sessions.borrow().contains_key(&session_id) {
            tracing::debug!(session = %session_id, "park skipped: session has no tab");
            return;
        }
        // Mark before closing so the close-page handler skips teardown and only
        // removes the tab page (see `setup_tab_view_signals`).
        self.parked_in_split.borrow_mut().insert(session_id);
        if !self.park_tab_page(session_id) {
            // Mirror `take_session_content`: an un-parkable session must not be
            // left marked as parked.
            self.parked_in_split.borrow_mut().remove(&session_id);
            tracing::warn!(session = %session_id, "park failed: no tab page to close");
        }
    }

    /// Closes a session's tab page without running session teardown.
    ///
    /// The shared half of parking: the caller must have already marked the
    /// session in one of the park sets (`parked_in_split` today) so the
    /// `close-page` handler drops only the page and its container mapping.
    /// Returns `false` when the session has no tab page to close.
    pub(super) fn park_tab_page(&self, session_id: Uuid) -> bool {
        let Some(page) = self.sessions.borrow().get(&session_id).cloned() else {
            return false;
        };
        self.tab_view.close_page(&page);
        true
    }

    /// Reports whether a session is currently parked for any reason.
    ///
    /// Read-only counterpart of [`Self::clear_park_marks`], so a caller can
    /// validate before it changes any state.
    pub(super) fn is_parked(&self, session_id: Uuid) -> bool {
        self.parked_in_split.borrow().contains(&session_id)
            || self.detached.borrow().contains(&session_id)
    }

    /// Clears every park marker for a session, returning whether one was set.
    ///
    /// The set arithmetic lives in [`detach::take_park_mark`] so it can be
    /// checked without a display; this method only hands it the two live sets.
    pub(super) fn clear_park_marks(&self, session_id: Uuid) -> bool {
        detach::take_park_mark(
            &mut self.parked_in_split.borrow_mut(),
            &mut self.detached.borrow_mut(),
            session_id,
        )
        .is_some()
    }

    // ========================================================================
    // Tab Restore
    // ========================================================================

    /// Recreates the standalone tab for a session that was parked by
    /// [`Self::park_session_tab`], so its widget has a home again after it
    /// leaves the split. No-op if the session was not parked.
    ///
    /// The fresh tab starts with an empty single-mode container; the caller's
    /// subsequent [`Self::reparent_terminal_to_tab`] moves the live widget in.
    pub(crate) fn restore_session_tab(&self, session_id: Uuid) -> bool {
        if !self.is_parked(session_id) {
            return false;
        }
        // Resolve the metadata *before* touching the park marks: a session
        // without metadata would otherwise lose its mark and gain no tab, which
        // leaves it in no placement at all (issue #236).
        let Some((title, protocol, group, host, connection_id)) =
            self.session_info.borrow().get(&session_id).map(|info| {
                (
                    info.name.clone(),
                    info.protocol.clone(),
                    info.tab_group.clone(),
                    info.host.clone(),
                    info.connection_id,
                )
            })
        else {
            tracing::warn!(
                session = %session_id,
                "cannot restore a tab for a session without metadata; park mark kept"
            );
            return false;
        };

        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);
        let tab_container = TabPageContainer::single(&container);
        let page = self.tab_view.append(tab_container.widget());
        // A grouped tab keeps its `[group] ` prefix. This used to set the bare
        // name, so a tab that came back from a split pane silently lost its group
        // label — visible only in the tooltip — while still being a member of the
        // group for every operation. Nothing else re-applies it on this path.
        // The View Only eye is not part of the title any more: the tab's
        // indicator icon carries it (restored below), legible on every font
        // setup. The grouped `[group] ` prefix stays.
        let title = tab_title(&title, group.as_deref());
        page.set_title(&title);
        page.set_icon(Some(&crate::icon_render::tab_icon(
            &self.connection_icon_for(connection_id),
            Self::get_protocol_icon(&protocol),
        )));
        // The creation path sets a tooltip too, and a grouped tab carries the
        // group name as a second line.
        page.set_tooltip(&Self::tab_tooltip(
            &title,
            host.as_deref(),
            group.as_deref(),
        ));

        self.sessions.borrow_mut().insert(session_id, page);
        self.tab_containers
            .borrow_mut()
            .insert(session_id, tab_container);
        // Named by the tab title format like the tab it replaces (issue #597),
        // with the folder path in the tooltip.
        Self::retitle_session(&self.tab_chrome(), session_id);
        // The session has a home again, so the park mark may go.
        self.clear_park_marks(session_id);
        // A fresh page has an empty indicator: put back what the session's
        // state holds (the split colour, the offline mark or the View Only eye).
        self.refresh_tab_indicator(session_id);
        true
    }

    /// Closes (terminates) a session by id, running the standard tab-close
    /// teardown regardless of whether it currently has a standalone tab.
    ///
    /// A split guest has no tab, so its tab is recreated first (unselected, so
    /// the user sees no content switch) and then closed — the `close-page`
    /// handler disconnects the live widget and kills the child process via the
    /// session maps, which hold the widget wherever it currently lives. The
    /// caller is responsible for having removed the session's split panel first
    /// (e.g. via `close_pane`); `on_split_cleanup` clears any remaining split
    /// membership as part of the close.
    pub fn close_session(&self, session_id: Uuid) {
        self.restore_session_tab(session_id);
        let page = self.sessions.borrow().get(&session_id).cloned();
        if let Some(page) = page {
            // A pane close, a detached window or a failed edit ends exactly
            // this session: never hold it for the split close dialog.
            self.mark_programmatic_close(session_id);
            self.tab_view.close_page(&page);
        }
    }

    // ========================================================================
    // Widget Reparenting
    // ========================================================================

    /// Used by the split close-pane / unsplit paths: when a session leaves a
    /// split panel, the *same* widget instance is reparented back into its
    /// single-session tab. For an embedded RDP/VNC/SPICE viewer this moves the
    /// live viewer widget (never disconnecting or recreating the connection);
    /// for a VTE session it rebuilds the terminal + scrollbar layout.
    pub fn reparent_terminal_to_tab(&self, session_id: Uuid) {
        // Option B: a split guest has no standalone tab (it was parked by
        // `park_session_tab`). Recreate the tab first so the widget has a home;
        // no-op for a session that still has its tab.
        self.restore_session_tab(session_id);

        // Rebuild a fresh single-session content box around the live widget and
        // switch TabPageContainer back to single mode. This correctly handles the
        // case where the tab was previously in split mode (TabPageContainer
        // contained the split bridge widget).
        let Some(content) = self.build_session_content(session_id) else {
            return;
        };

        let mut containers = self.tab_containers.borrow_mut();
        if let Some(tab_container) = containers.get_mut(&session_id) {
            tab_container.switch_to_single(&content);
        }
    }

    /// Builds a fresh single-session content box around a session's live widget.
    ///
    /// The widget instance is unparented from wherever it currently lives (split
    /// panel, tab container) and rewrapped exactly as the creation path does, so
    /// every caller ends up with an identical layout: a VTE terminal goes into a
    /// horizontal `terminal_row` inside a `gtk4::Overlay` (re-registered in
    /// `terminal_overlays` for highlight support), an embedded viewer is
    /// appended directly. The live protocol connection is never touched.
    ///
    /// Returns `None` when the session has neither a terminal nor an embedded
    /// widget, in which case nothing was moved.
    pub(super) fn build_session_content(&self, session_id: Uuid) -> Option<GtkBox> {
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);

        // Embedded viewers have no VTE terminal — they travel as their own
        // widget instance (carrying their in-container toolbar and reconnect
        // banner). Handle them first; fall through to the VTE path otherwise.
        if self.append_embedded_content(session_id, &container) {
            return Some(container);
        }

        let Some(terminal) = self.terminals.borrow().get(&session_id).cloned() else {
            tracing::warn!(
                session = %session_id,
                "no live widget for session, cannot build content"
            );
            return None;
        };

        // Remove terminal from current parent (split pane wrapper, etc.)
        Self::detach_widget_from_parent(terminal.upcast_ref());

        // Re-wrap terminal with scrollbar (matching create_terminal_tab_with_settings layout)
        let terminal_row = GtkBox::new(Orientation::Horizontal, 0);
        terminal_row.set_hexpand(true);
        terminal_row.set_vexpand(true);
        terminal_row.append(&terminal);

        // Re-create overlay for highlight support
        let terminal_overlay = gtk4::Overlay::new();
        terminal_overlay.set_child(Some(&terminal_row));
        terminal_overlay.set_hexpand(true);
        terminal_overlay.set_vexpand(true);
        container.append(&terminal_overlay);

        // Update terminal overlay tracking
        self.terminal_overlays
            .borrow_mut()
            .insert(session_id, terminal_overlay);

        terminal.set_visible(true);

        Some(container)
    }

    /// Appends a session's embedded viewer widget into a fresh content box.
    ///
    /// Returns `true` when `session_id` is an embedded RDP/VNC/Web viewer and
    /// was handled; `false` when it is not embedded (the caller then falls back
    /// to the VTE terminal path). The same widget instance is moved, so the
    /// live protocol connection is preserved — nothing is disconnected.
    pub(super) fn append_embedded_content(&self, session_id: Uuid, container: &GtkBox) -> bool {
        // Resolve the concrete widget while scoping the borrow, so no
        // `session_widgets` borrow is held across GTK reparenting.
        enum Embedded {
            Vnc(Rc<VncSessionWidget>),
            Rdp(Rc<EmbeddedRdpWidget>),
            #[cfg(feature = "web-embedded")]
            Web(Rc<crate::embedded_web::EmbeddedWebWidget>),
        }
        let embedded = {
            let widgets = self.session_widgets.borrow();
            match widgets.get(&session_id) {
                Some(SessionWidgetStorage::Vnc(w)) => Embedded::Vnc(Rc::clone(w)),
                Some(SessionWidgetStorage::EmbeddedRdp(w)) => Embedded::Rdp(Rc::clone(w)),
                #[cfg(feature = "web-embedded")]
                Some(SessionWidgetStorage::EmbeddedWeb(w)) => Embedded::Web(Rc::clone(w)),
                _ => return false,
            }
        };

        // Mirror the creation path so the embedded widget is wrapped exactly as
        // when its tab was first built.
        match embedded {
            Embedded::Vnc(w) => {
                let widget = w.widget();
                Self::detach_widget_from_parent(widget);
                widget.set_hexpand(true);
                widget.set_vexpand(true);
                container.append(widget);
                widget.set_visible(true);
            }
            Embedded::Rdp(w) => {
                let widget = w.widget();
                Self::detach_widget_from_parent(widget.upcast_ref());
                // Append the RDP container directly (mirroring the VNC
                // arm). Wrapping it in a freshly-created `adw::ToastOverlay`
                // here left the reparented `DrawingArea` unable to repaint (its
                // draw func was never re-invoked, so live frames landed in the
                // buffer but never reached the screen — a blank viewer). The
                // file-drop ToastOverlay is only needed while DnD is active and
                // is re-established elsewhere; a plain re-parent restores drawing.
                widget.set_hexpand(true);
                widget.set_vexpand(true);
                container.append(widget);
                widget.set_visible(true);
            }
            #[cfg(feature = "web-embedded")]
            Embedded::Web(w) => {
                let widget = w.widget();
                Self::detach_widget_from_parent(widget.upcast_ref());
                widget.set_hexpand(true);
                widget.set_vexpand(true);
                container.append(widget);
                widget.set_visible(true);
            }
        }

        // Nudge a repaint once the re-parented viewer has settled into its new
        // allocation (the live frame lives in a Rust-side buffer, not GTK's
        // surface cache). The idle runs after the caller has placed the content,
        // so the queue_draw hits the final allocation.
        let content = container.clone();
        glib::idle_add_local_once(move || {
            content.queue_draw();
        });
        true
    }

    /// Detaches a widget from its current parent so the same instance can be
    /// re-attached elsewhere (GTK widgets may only have one parent).
    ///
    /// A `GtkBox` parent uses `remove`; any other parent uses `unparent`.
    pub(super) fn detach_widget_from_parent(widget: &Widget) {
        if let Some(parent) = widget.parent() {
            if let Some(box_widget) = parent.downcast_ref::<GtkBox>() {
                box_widget.remove(widget);
            } else {
                widget.unparent();
            }
        }
    }
}
