//! Tab context menu setup and population.
//!
//! Extracted from `terminal/mod.rs` to reduce module complexity.

use gtk4::gdk;
use rustconn_core::DetachVerdict;
use rustconn_core::activity_monitor::MonitorMode;

use super::*;

thread_local! {
    /// Whether the "Command finished needs a few lines" toast was shown in this app session.
    static COMMAND_HINT_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The facts about the right-clicked tab that the context menu adapts to.
///
/// Bundled rather than passed as a row of booleans so the call site names every
/// flag it sets.
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-tab facts, each gating one menu section or item"
)]
pub struct TabMenuState {
    /// The session the tab is named after, when it has one. The session tools
    /// address it explicitly instead of the active tab.
    pub session: Option<Uuid>,
    /// This tab's session is the one being recorded, so the menu offers Stop
    /// instead of Record. Only one recording runs at a time; on any other tab
    /// Record stays and explains that, rather than offering a Stop that would
    /// end a recording of another host.
    pub is_script_recording: bool,
    /// The session is being shared right now; the menu offers Stop instead of Share.
    pub is_shared: bool,
    /// The session is an SSH/SFTP terminal, so a remote file can be edited.
    pub can_edit_remote: bool,
    /// The tab hosts a session. The Welcome tab does not, and the group,
    /// broadcast and monitor items would do nothing there.
    pub has_session: bool,
    /// The saved connection behind the tab and its "Copy" entries, or `None`
    /// for a tab with no saved connection (Welcome, local shell, quick
    /// connect). Drives the Edit Connection section and the Copy submenu
    /// (issue #357).
    pub connection: Option<(Uuid, Vec<TabCopyEntry>)>,
    /// Activity or silence monitoring mode of the tab's session, if any.
    pub monitor_mode: Option<MonitorMode>,
    /// The tab belongs to a tab group.
    pub has_group: bool,
    /// The tab is a member of the cross-tab broadcast group (issue #329).
    pub in_broadcast: bool,
    /// The tab's connection has ended (reconnect is offered) (issue #328).
    pub is_disconnected: bool,
    /// The tab is pinned.
    pub is_pinned: bool,
    /// At least one tab in the window belongs to a group.
    pub any_groups_exist: bool,
    /// The tab's session may be offered a move to its own window.
    pub can_detach: bool,
    /// The tab hosts a split layout, so it can be offered "Remove Split".
    pub hosts_split: bool,
    /// The tab can be offered "Split with Other Tabs…": it is a session that
    /// hosts no split yet and at least one other tab exists (issue #423).
    pub can_split_with_tabs: bool,
    /// The tab is a VTE terminal (SSH, local shell, telnet, serial), so its
    /// scrollback can be offered for saving (issue #371). An embedded viewer
    /// (RDP/VNC/Web) and the Welcome tab have no VTE buffer and clear this.
    pub is_terminal: bool,
    /// The tab's saved connection is SSH or SFTP, so **Open SFTP** is offered,
    /// as in the sidebar's connection menu (issue #240). Needs `connection`.
    pub offers_sftp: bool,
    /// The session the tab is named after is a local shell, whose title is the
    /// only thing that tells it apart from another one, and which therefore may
    /// be relabelled. For a split tab that is the focused pane's session, not
    /// necessarily the owner's (issue #421).
    pub is_local_shell: bool,
    /// The user has enabled the directional "Close to the Left" / "Close to the
    /// Right" items (hidden by default to keep the close block short).
    pub show_directional_close: bool,
}

/// Names the session a tab-menu action was opened on, asked when the action
/// runs. The main window's menu answers from the page it was opened on; the
/// tabbed detached window answers from its own tabs.
pub(super) type SessionOf = Rc<dyn Fn() -> Option<Uuid>>;
/// Retitles the tab a detached window shows for a session, given the tab's
/// session and its new label.
pub(super) type RetitleHosted = Rc<dyn Fn(Uuid, &str)>;
/// One item of the tab menu's **Copy** submenu, holding the translated label
/// and the `"<connection id>|<field key>"` target of
/// `win.copy-connection-field`.
pub(crate) type TabCopyEntry = crate::window::copy_field_actions::CopyMenuEntry;

/// Resolves a connection id to that saved connection's Copy entries, or `None`
/// when no saved connection has that id. `Some` with an empty list still means
/// the connection exists (so Edit Connection… and Duplicate Tab are offered);
/// it just has nothing to copy (issue #357).
pub(crate) type TabConnectionMenuProvider = Rc<dyn Fn(Uuid) -> Option<Vec<TabCopyEntry>>>;

/// Resolves a connection id to its saved name, so **Rename Tab…** on a
/// connection tab can offer the connection's own name as the reset-to-default (an empty
/// label goes back to it rather than leaving the tab untitled).
pub(crate) type TabConnectionNameProvider = Rc<dyn Fn(Uuid) -> Option<String>>;

/// The label **Rename Tab…** applies for what the user typed, or `None` to
/// leave the tab as it is.
///
/// A typed label is trimmed and used. An empty entry goes back to the tab's
/// own name: the default for a local shell, otherwise the connection's saved
/// name (`saved_name`, asked only then), falling back to `current`. A result
/// that is still blank yields `None`, because an untitled tab cannot be told
/// apart from a broken one in the tab bar.
fn rename_tab_label(
    typed: &str,
    is_local_shell: bool,
    saved_name: impl FnOnce() -> Option<String>,
    current: &str,
) -> Option<String> {
    let typed = typed.trim();
    let label = if !typed.is_empty() {
        typed.to_owned()
    } else if is_local_shell {
        local_shell_label("").to_owned()
    } else {
        saved_name().unwrap_or_else(|| current.to_owned())
    };
    let label = label.trim();
    (!label.is_empty()).then(|| label.to_owned())
}

/// Whether the label **Rename Tab…** applies for `typed` is the user's own,
/// shown as typed instead of in the tab title format (issue #597).
///
/// An empty entry goes back to the format, and so does the connection's saved
/// name (`saved_name`) typed over a custom label. The entry is prefilled with
/// the session's name, so applying it unedited changes nothing: the name stays
/// custom only if it already was, and a default name keeps following the
/// format rather than freezing as a bare label.
fn rename_is_custom_label(
    typed: &str,
    current: &str,
    current_is_custom: bool,
    saved_name: Option<&str>,
) -> bool {
    let typed = typed.trim();
    if typed.is_empty() || saved_name.is_some_and(|saved| typed == saved.trim()) {
        return false;
    }
    current_is_custom || typed != current.trim()
}

/// The text **Rename Tab…** commits for what its entry holds: the session's
/// whole name `current` while the entry still holds its `prefill`, which the
/// entry's `max_length` cuts short for a longer name, so an unedited Apply
/// neither pins nor shortens the name.
fn unedited_rename_text<'a>(text: &'a str, prefill: &str, current: &'a str) -> &'a str {
    if text == prefill { current } else { text }
}
/// Reports whether the detach section is offered for a verdict.
///
/// Only an `Allowed` verdict shows "Move to New Window". Every blocking
/// verdict — including a split owner — hides the whole section, so no inert
/// item is ever shown (issue #374): a split tab previously kept the item
/// enabled only to answer a click with a "remove the split first" toast, which
/// reads as a broken control. The split tab reaches the same session through
/// "Remove Split" (shown via `hosts_split`) and then detaching, and the
/// sidebar connection menu offers a one-step "Move to New Window" that pops the
/// pane out of the split for you. A page with no session — the Welcome tab —
/// never reaches this function at all.
const fn offers_detach(verdict: DetachVerdict) -> bool {
    matches!(verdict, DetachVerdict::Allowed)
}

/// The label of the tab menu's close item.
///
/// A tab that hosts a split asks what to do with the split before it closes,
/// so its item carries the ellipsis GNOME uses for an item that opens a dialog.
fn close_tab_label(hosts_split: bool) -> String {
    if hosts_split {
        i18n("Close Tab…")
    } else {
        i18n("Close Tab")
    }
}

/// A filesystem-safe default file name for a session's saved output (#371).
///
/// Built from the session's display name so the save dialog opens with a
/// recognisable name rather than a blank field. Every character that is not
/// alphanumeric is replaced with `_` — covering path separators, spaces and
/// shell metacharacters in one rule — and an empty or whitespace-only name
/// falls back to a generic stem. Always carries a `.txt` suffix because the
/// dump is plain text.
fn session_output_filename(name: Option<&str>) -> String {
    let stem = name.filter(|name| !name.trim().is_empty()).map_or_else(
        || "terminal-output".to_string(),
        |name| {
            name.chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .collect()
        },
    );
    format!("{stem}.txt")
}

/// Writes a terminal's full scrollback to `path` as plain text (#371).
///
/// Dumps the whole VTE buffer (scrollback plus the visible screen) through
/// `write_contents_sync`, not just the viewport `get_terminal_text` returns —
/// the buffer is already bounded by the user's scrollback-lines setting, so this
/// is the full record the user asked to save. The file is created or truncated.
///
// ponytail: dumps the entire buffer in one synchronous call; fine for a
// scrollback bounded by the history limit. If a "last N lines" option is added
// later, extract the tail with `text_range_format` (as `get_terminal_text`
// does) and write that string instead.
fn write_terminal_contents(terminal: &Terminal, path: &std::path::Path) -> Result<(), glib::Error> {
    let file = gio::File::for_path(path);
    // `replace` truncates an existing file; the save dialog already handled the
    // overwrite confirmation.
    let stream = file.replace(
        None,
        false,
        gio::FileCreateFlags::REPLACE_DESTINATION,
        gio::Cancellable::NONE,
    )?;
    let write_result =
        terminal.write_contents_sync(&stream, vte4::WriteFlags::Default, gio::Cancellable::NONE);
    // Close the stream regardless of the write outcome, but surface the write
    // error first — a close error on an already-failed write is noise.
    let close_result = stream.close(gio::Cancellable::NONE);
    write_result.and(close_result)
}

impl TerminalNotebook {
    /// Sets up the tab context menu with group management actions.
    ///
    /// The menu is shown on right-click via `adw::TabView::set_menu_model`.
    /// The `setup-menu` signal stores the target page so actions can find it.
    pub(crate) fn setup_tab_context_menu(&self) {
        // Stable GMenu instance — set as the TabView menu model once.
        // The `connect_setup_menu` callback clears and re-populates its
        // items before each show.  Because the *same* GMenu object stays
        // registered, the popover's reference is never invalidated — this
        // prevents the SIGSEGV that occurred when `set_menu_model()` was
        // called repeatedly with a brand-new GMenu each time.
        let menu = gio::Menu::new();
        self.tab_view.set_menu_model(Some(&menu));

        // One stable Copy submenu for this tab view. Its contents follow the
        // right-clicked tab's connection, so it is cleared and refilled in
        // place on every show; keeping the *object* means the popover re-points
        // its existing stack page instead of adding a second one, the rule
        // `monitor_submenu` documents.
        let copy_submenu = gio::Menu::new();

        // Shared cell to store the page that was right-clicked
        let context_page: Rc<RefCell<Option<adw::TabPage>>> = Rc::new(RefCell::new(None));

        let context_page_setup = context_page.clone();
        let sessions_for_menu = self.sessions.clone();
        let session_info_for_menu = self.session_info.clone();
        let terminals_for_menu = self.terminals.clone();
        let activity_for_menu = self.activity_coordinator.clone();
        let detach_hooks_for_menu = self.detach_hooks();
        let broadcast_membership_for_menu = self.tab_broadcast_membership.clone();
        let connection_menu_for_menu = self.tab_connection_menu.clone();
        let disconnected_for_menu = self.disconnected_sessions.clone();
        let directional_close_for_menu = self.show_directional_close.clone();
        let split_tab_titles_for_menu = self.split_tab_titles.clone();
        let recording_for_menu = self.script_recording.clone();
        let shared_for_menu = self.shared_sessions.clone();
        let menu_for_setup = menu;

        // Create the action group and the stateful monitor action up front, so
        // the setup-menu closure can refresh the radio state to the
        // right-clicked tab's current mode before each show.
        let action_group = gio::SimpleActionGroup::new();
        // One resolver for the three actions that also run in a detached window
        // (monitor, rename, save output): the page the menu was opened on, mapped
        // to its session through the main notebook's own table.
        let session_of: SessionOf = {
            let context_page = context_page.clone();
            let sessions = self.sessions.clone();
            Rc::new(move || Self::context_menu_session_id(&context_page, &sessions))
        };
        let set_monitor_action = self.set_monitor_action(Rc::clone(&session_of));
        action_group.add_action(&set_monitor_action);
        let set_monitor_for_setup = set_monitor_action.clone();

        self.tab_view.connect_setup_menu(move |_tab_view, page| {
            *context_page_setup.borrow_mut() = page.cloned();

            // Determine the current monitor mode, group membership and
            // detachability for the right-clicked tab
            let state = page
                .map(|page| {
                    let sessions = sessions_for_menu.borrow();
                    let session_id = sessions.iter().find(|(_, p)| *p == page).map(|(id, _)| *id);
                    let mode = session_id.and_then(|sid| {
                        let coordinator = activity_for_menu.borrow();
                        let coordinator = coordinator.as_ref()?;
                        coordinator.get_mode(sid)
                    });
                    // A page with no session (the Welcome tab) is never
                    // detachable, so the verdict is only asked for real sessions.
                    // The same verdict already distinguishes a tab that hosts a
                    // split layout, so "Remove Split" reuses it rather than
                    // re-deriving split membership from the colour map.
                    let verdict = session_id.map(|sid| detach_hooks_for_menu.verdict(sid));
                    let can_detach = verdict.is_some_and(offers_detach);
                    let hosts_split = verdict == Some(DetachVerdict::SplitOwner);
                    let info_ref = session_info_for_menu.borrow();
                    let has_group = session_id
                        .and_then(|sid| info_ref.get(&sid).and_then(|i| i.tab_group.clone()))
                        .is_some();
                    let in_broadcast = session_id.is_some_and(|sid| {
                        broadcast_membership_for_menu
                            .borrow()
                            .as_ref()
                            .is_some_and(|q| q(sid))
                    });
                    let is_disconnected =
                        session_id.is_some_and(|sid| disconnected_for_menu.borrow().contains(&sid));
                    let connection = session_id
                        .and_then(|sid| info_ref.get(&sid).map(|i| i.connection_id))
                        .and_then(|cid| {
                            let provider = connection_menu_for_menu.borrow();
                            let entries = provider.as_ref()?(cid)?;
                            Some((cid, entries))
                        });
                    TabMenuState {
                        session: session_id,
                        // Stop is offered on the tab being recorded only; any
                        // other tab offers Record, which says one is running.
                        is_script_recording: super::script_recorder::is_recording_session(
                            &recording_for_menu,
                            session_id,
                        ),
                        is_shared: session_id
                            .is_some_and(|sid| shared_for_menu.borrow().contains(&sid)),
                        can_edit_remote: session_id
                            .and_then(|sid| info_ref.get(&sid))
                            .is_some_and(|i| matches!(i.protocol.as_str(), "ssh" | "sftp")),
                        has_session: session_id.is_some(),
                        connection,
                        monitor_mode: mode,
                        has_group,
                        in_broadcast,
                        is_disconnected,
                        is_pinned: page.is_pinned(),
                        // Check if ANY tab has a group assigned (for showing
                        // group-related actions)
                        any_groups_exist: info_ref.values().any(|i| i.tab_group.is_some()),
                        can_detach,
                        hosts_split,
                        can_split_with_tabs: session_id.is_some()
                            && !hosts_split
                            && sessions.len() > 1,
                        // A VTE terminal is exactly a session with an entry in
                        // the terminals map; embedded viewers live in
                        // session_widgets and the Welcome tab has no session.
                        is_terminal: session_id
                            .is_some_and(|sid| terminals_for_menu.borrow().contains_key(&sid)),
                        offers_sftp: session_id.is_some_and(|sid| {
                            info_ref
                                .get(&sid)
                                .is_some_and(|i| i.protocol == "ssh" || i.protocol == "sftp")
                        }),
                        // Asks about the session the tab is named after, the
                        // same one the action renames (issue #421).
                        is_local_shell: session_id
                            .and_then(|sid| {
                                super::split_title::rename_tab_target(
                                    &split_tab_titles_for_menu,
                                    sid,
                                    |id| {
                                        info_ref
                                            .get(&id)
                                            .is_some_and(|i| i.protocol == LOCAL_SHELL_PROTOCOL)
                                    },
                                )
                            })
                            .is_some(),
                        show_directional_close: directional_close_for_menu.get(),
                    }
                })
                .unwrap_or_default();
            // Mutate the existing menu in-place (clear + re-populate)
            menu_for_setup.remove_all();
            // Refresh the monitor radio to the right-clicked tab's current mode
            // so the submenu shows the selected bullet correctly on each show.
            let mode_index =
                crate::monitor_mode::index_of(state.monitor_mode.unwrap_or(MonitorMode::Off));
            set_monitor_for_setup.set_state(&i32::try_from(mode_index).unwrap_or(0).to_variant());
            Self::populate_tab_context_menu(&menu_for_setup, &copy_submenu, state);
        });

        // "Set Group..." action — shows an entry dialog
        let set_group_action = gio::SimpleAction::new("set-group", None);
        let context_page_set = context_page.clone();
        let session_info = self.session_info.clone();
        let sessions = self.sessions.clone();
        let tab_group_manager = self.tab_group_manager.clone();

        set_group_action.connect_activate(move |_, _| {
            let target_page = context_page_set.borrow().clone();
            let Some(target_page) = target_page else {
                return;
            };
            let session_id = {
                let sessions_ref = sessions.borrow();
                sessions_ref
                    .iter()
                    .find(|(_, p)| *p == &target_page)
                    .map(|(id, _)| *id)
            };
            let Some(session_id) = session_id else {
                return;
            };

            // Build the group chooser dialog
            let dialog = adw::AlertDialog::builder()
                .heading(i18n("Set Tab Group"))
                .build();

            let content_box = GtkBox::new(Orientation::Vertical, 12);

            // Show existing groups as clickable buttons
            let known_groups = tab_group_manager.borrow().group_names();
            let entry = gtk4::Entry::builder()
                .placeholder_text(i18n("New group name…"))
                .hexpand(true)
                .build();

            if known_groups.is_empty() {
                let label = gtk4::Label::new(Some(&i18n("Enter a group name for this tab")));
                label.set_halign(gtk4::Align::Start);
                label.add_css_class("dim-label");
                content_box.append(&label);
            } else {
                let groups_label = gtk4::Label::new(Some(&i18n("Existing groups:")));
                groups_label.set_halign(gtk4::Align::Start);
                groups_label.add_css_class("dim-label");
                content_box.append(&groups_label);

                let flow_box = gtk4::FlowBox::new();
                flow_box.set_selection_mode(gtk4::SelectionMode::None);
                flow_box.set_max_children_per_line(4);
                flow_box.set_min_children_per_line(1);
                flow_box.set_row_spacing(6);
                flow_box.set_column_spacing(6);
                flow_box.set_homogeneous(false);

                let mut sorted_groups = known_groups;
                sorted_groups.sort();

                for group_name in &sorted_groups {
                    let btn = gtk4::Button::with_label(group_name);
                    btn.add_css_class("pill");
                    let entry_clone = entry.clone();
                    let name = group_name.clone();
                    btn.connect_clicked(move |_| {
                        entry_clone.set_text(&name);
                    });
                    flow_box.append(&btn);
                }
                content_box.append(&flow_box);

                let or_label = gtk4::Label::new(Some(&i18n("or enter a new name:")));
                or_label.set_halign(gtk4::Align::Start);
                or_label.add_css_class("dim-label");
                content_box.append(&or_label);
            }

            // Pre-fill with current group if any
            if let Some(info) = session_info.borrow().get(&session_id)
                && let Some(ref group) = info.tab_group
            {
                entry.set_text(group);
            }

            content_box.append(&entry);
            dialog.set_extra_child(Some(&content_box));
            dialog.add_response("cancel", &i18n("Cancel"));
            dialog.add_response("apply", &i18n("Apply"));
            dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("apply"));
            dialog.set_close_response("cancel");

            // An empty name would do nothing, so Apply stays off until there is
            // one rather than closing the dialog without an effect.
            dialog.set_response_enabled("apply", !entry.text().trim().is_empty());
            let dialog_for_change = dialog.clone();
            entry.connect_changed(move |e| {
                dialog_for_change.set_response_enabled("apply", !e.text().trim().is_empty());
            });

            let session_info_clone = session_info.clone();
            let tab_group_manager_clone = tab_group_manager.clone();
            let sessions_clone = sessions.clone();

            // One commit path, reached by the "apply" response and by Enter in
            // the entry alike.
            let commit_entry = entry.clone();
            let commit: Rc<dyn Fn()> = Rc::new(move || {
                let group_name = commit_entry.text().trim().to_string();
                if group_name.is_empty() {
                    return;
                }

                let color_index = tab_group_manager_clone
                    .borrow_mut()
                    .get_or_assign_color(&group_name);

                let old_group = session_info_clone
                    .borrow_mut()
                    .get_mut(&session_id)
                    .and_then(|info| {
                        let old = info.tab_group.replace(group_name.clone());
                        info.tab_color_index = Some(color_index);
                        old
                    });

                // Swap the `[group] ` label behind the broadcast and recording
                // markers, so neither marker nor label is lost or stacked.
                let page = sessions_clone.borrow().get(&session_id).cloned();
                if let Some(page) = page {
                    let title = regroup_title(
                        page.title().as_str(),
                        old_group.as_deref(),
                        Some(&group_name),
                        &all_title_markers(),
                    );
                    page.set_title(&title);

                    // The same transformation as `set_tab_group`, which keeps
                    // the panes line (issue #421) and the directory line after
                    // it.
                    let current_tooltip = page.tooltip().unwrap_or_default();
                    page.set_tooltip(&Self::grouped_tooltip(
                        current_tooltip.as_str(),
                        &group_name,
                    ));
                }

                tracing::debug!(
                    session_id = %session_id,
                    group = group_name,
                    color_index,
                    "Tab assigned to group via context menu"
                );
            });

            let commit_for_response = commit.clone();
            dialog.connect_response(None, move |_dialog, response| {
                if response == "apply" {
                    commit_for_response();
                }
            });

            // `close()` alone would emit the close response ("cancel"), so Enter
            // commits first, as Rename Tab does.
            let dialog_for_enter = dialog.clone();
            let entry_for_focus = entry.clone();
            entry.connect_activate(move |e| {
                if e.text().trim().is_empty() {
                    return;
                }
                commit();
                dialog_for_enter.close();
            });

            // Present the dialog
            if let Some(root) = target_page.child().root()
                && let Some(window) = root.downcast_ref::<gtk4::Window>()
            {
                dialog.present(Some(window));
            }
            // Focus the entry once the dialog is mapped; a grab_focus issued
            // straight after `present()` is dropped by GTK.
            glib::idle_add_local_once(move || {
                entry_for_focus.grab_focus();
            });
        });
        action_group.add_action(&set_group_action);

        // "Rename Tab…" action — gives a tab a title of its own. One item serves
        // both local-shell tabs (which open untitled) and saved-connection tabs;
        // the label lives on the session, so it reaches the tab chrome, the
        // split pane header and the session-restore snapshot from one place.
        let rename_label_action = self.rename_label_action(
            Rc::clone(&session_of),
            self.tab_view.clone(),
            Rc::new(|_, _| {}),
        );
        action_group.add_action(&rename_label_action);

        // "Remove from Group" action
        let remove_group_action = gio::SimpleAction::new("remove-group", None);
        let context_page_remove = context_page.clone();
        let session_info = self.session_info.clone();
        let sessions = self.sessions.clone();
        remove_group_action.connect_activate(move |_, _| {
            let target_page = context_page_remove.borrow().clone();
            let Some(target_page) = target_page else {
                return;
            };
            let session_id = {
                let sessions_ref = sessions.borrow();
                sessions_ref
                    .iter()
                    .find(|(_, p)| *p == &target_page)
                    .map(|(id, _)| *id)
            };
            let Some(session_id) = session_id else {
                return;
            };

            // Clear group from session info. A group never used the indicator
            // slot, so there is no indicator to restore.
            let old_group = session_info
                .borrow_mut()
                .get_mut(&session_id)
                .and_then(|info| {
                    info.tab_color_index = None;
                    info.tab_group.take()
                });

            // Remove the group label from the tab title, behind any markers.
            let page = sessions.borrow().get(&session_id).cloned();
            if let Some(page) = page {
                let title = regroup_title(
                    page.title().as_str(),
                    old_group.as_deref(),
                    None,
                    &all_title_markers(),
                );
                page.set_title(&title);
            }

            // Restore original tooltip (remove group suffix)
            if let Some(page) = sessions.borrow().get(&session_id) {
                let tooltip = page.tooltip().unwrap_or_default();
                // Keeps a split tab's panes line (issue #421) and the
                // directory line.
                if let Some(ungrouped) = Self::ungrouped_tooltip(tooltip.as_str()) {
                    page.set_tooltip(&ungrouped);
                }
            }

            tracing::debug!(session_id = %session_id, "Tab removed from group via context menu");
        });
        action_group.add_action(&remove_group_action);

        // "Add to / Remove from Broadcast" action (issue #329). Toggles the
        // right-clicked tab's membership in the cross-tab broadcast group via
        // the window-wired callback.
        let toggle_broadcast_action = gio::SimpleAction::new("toggle-broadcast", None);
        let context_page_bc = context_page.clone();
        let sessions_for_bc = self.sessions.clone();
        let on_tab_broadcast_toggle = self.on_tab_broadcast_toggle.clone();
        toggle_broadcast_action.connect_activate(move |_, _| {
            let Some(target_page) = context_page_bc.borrow().clone() else {
                return;
            };
            let session_id = sessions_for_bc
                .borrow()
                .iter()
                .find(|(_, p)| *p == &target_page)
                .map(|(id, _)| *id);
            let Some(session_id) = session_id else {
                return;
            };
            if let Some(ref cb) = *on_tab_broadcast_toggle.borrow() {
                cb(session_id);
            }
        });
        action_group.add_action(&toggle_broadcast_action);

        // "Reconnect" action (issue #328) — reconnect the right-clicked tab's
        // disconnected session in place, the same path as the banner button.
        // Shown by populate only for a disconnected session.
        let reconnect_action = gio::SimpleAction::new("reconnect", None);
        let context_page_reconnect = context_page.clone();
        let sessions_for_reconnect = self.sessions.clone();
        let session_info_for_reconnect = self.session_info.clone();
        let on_reconnect_for_menu = self.on_reconnect.clone();
        reconnect_action.connect_activate(move |_, _| {
            let Some(target_page) = context_page_reconnect.borrow().clone() else {
                return;
            };
            let session_id = sessions_for_reconnect
                .borrow()
                .iter()
                .find(|(_, p)| *p == &target_page)
                .map(|(id, _)| *id);
            let Some(session_id) = session_id else {
                return;
            };
            let connection_id = session_info_for_reconnect
                .borrow()
                .get(&session_id)
                .map(|i| i.connection_id);
            let Some(connection_id) = connection_id else {
                return;
            };
            if let Some(ref cb) = *on_reconnect_for_menu.borrow() {
                cb(session_id, connection_id);
            }
        });
        action_group.add_action(&reconnect_action);

        // "Refresh Credentials and Reconnect": like Reconnect, but the window
        // forgets the cached credentials first and resolves them again.
        let refresh_action = gio::SimpleAction::new("refresh-reconnect", None);
        let context_page_refresh = context_page.clone();
        let sessions_for_refresh = self.sessions.clone();
        let session_info_for_refresh = self.session_info.clone();
        let on_refresh_for_menu = self.on_refresh_reconnect.clone();
        refresh_action.connect_activate(move |_, _| {
            let Some(target_page) = context_page_refresh.borrow().clone() else {
                return;
            };
            let session_id = sessions_for_refresh
                .borrow()
                .iter()
                .find(|(_, p)| *p == &target_page)
                .map(|(id, _)| *id);
            let connection_id = session_id.and_then(|sid| {
                session_info_for_refresh
                    .borrow()
                    .get(&sid)
                    .map(|i| i.connection_id)
            });
            if let (Some(session_id), Some(connection_id)) = (session_id, connection_id)
                && let Some(ref cb) = *on_refresh_for_menu.borrow()
            {
                cb(session_id, connection_id);
            }
        });
        action_group.add_action(&refresh_action);

        // "Close All in Group" action — closes all tabs belonging to the same group
        let close_all_group_action = gio::SimpleAction::new("close-all-in-group", None);
        let context_page_close_group = context_page.clone();
        let sessions_for_close_group = self.sessions.clone();
        let session_info_for_close_group = self.session_info.clone();
        let split_close_group = self.split_close_hooks();

        close_all_group_action.connect_activate(move |_, _| {
            let target_page = context_page_close_group.borrow().clone();
            let Some(target_page) = target_page else {
                return;
            };
            // Find the group name of the right-clicked tab
            let group_name = {
                let sessions_ref = sessions_for_close_group.borrow();
                let session_id = sessions_ref
                    .iter()
                    .find(|(_, p)| *p == &target_page)
                    .map(|(id, _)| *id);
                session_id.and_then(|sid| {
                    session_info_for_close_group
                        .borrow()
                        .get(&sid)
                        .and_then(|i| i.tab_group.clone())
                })
            };
            let Some(group_name) = group_name else {
                return;
            };

            // Collect all session IDs in this group
            let sessions_to_close: Vec<Uuid> = {
                let info_ref = session_info_for_close_group.borrow();
                let sessions_ref = sessions_for_close_group.borrow();
                info_ref
                    .iter()
                    .filter(|(_, info)| info.tab_group.as_deref() == Some(group_name.as_str()))
                    .filter_map(|(sid, _)| sessions_ref.get(sid).map(|page| (*sid, page.clone())))
                    .map(|(sid, _)| sid)
                    .collect()
            };

            // Show confirmation dialog
            let count = sessions_to_close.len();
            if count == 0 {
                return;
            }

            // A split tab in the group is covered by this one confirmation:
            // the body says so, and the confirmed close ends its guests too.
            let split_hosts = Rc::new(split_close_group.split_hosts(&sessions_to_close));
            let mut body = i18n_f("Close all tabs in group “{}”?", &[&group_name]);
            if !split_hosts.is_empty() {
                body = format!(
                    "{body}\n\n{}",
                    split_close_group.batch_split_note(&split_hosts)
                );
            }
            let confirm = adw::AlertDialog::builder()
                .heading(i18n("Close All in Group"))
                .body(body)
                .build();
            confirm.add_response("cancel", &i18n("Cancel"));
            confirm.add_response("close", &i18n("Close"));
            confirm.set_response_appearance("close", adw::ResponseAppearance::Destructive);
            confirm.set_default_response(Some("cancel"));
            confirm.set_close_response("cancel");

            let sessions_for_confirm = sessions_for_close_group.clone();
            let split_close_confirm = split_close_group.clone();
            confirm.connect_response(None, move |_dialog, response| {
                if response != "close" {
                    return;
                }
                // Collect pages first, then drop the borrow before calling close_page.
                // close_page triggers connect_close_page which also borrows sessions.
                let pages: Vec<adw::TabPage> = {
                    let sessions_ref = sessions_for_confirm.borrow();
                    sessions_to_close
                        .iter()
                        .filter_map(|sid| sessions_ref.get(sid).cloned())
                        .collect()
                };
                split_close_confirm.close_confirmed(&pages, &split_hosts);
                tracing::debug!(
                    group = group_name,
                    count,
                    "Closed all tabs in group via context menu"
                );
            });

            if let Some(root) = target_page.child().root()
                && let Some(window) = root.downcast_ref::<gtk4::Window>()
            {
                confirm.present(Some(window));
            }
        });
        action_group.add_action(&close_all_group_action);

        // "Close All Tabs" action
        // The bulk closes below hand their page list to `close_pages`, which
        // asks once for the whole batch when it includes a split tab (item 11).
        let close_all_action = gio::SimpleAction::new("close-all", None);
        let tab_view_for_close_all = self.tab_view.clone();
        let split_close_all = self.split_close_hooks();
        close_all_action.connect_activate(move |_, _| {
            let pages: Vec<_> = (0..tab_view_for_close_all.n_pages())
                .map(|i| tab_view_for_close_all.nth_page(i))
                .collect();
            split_close_all.close_pages(pages);
        });
        action_group.add_action(&close_all_action);

        // "Close Others" action — close all except selected
        let close_others_action = gio::SimpleAction::new("close-others", None);
        let tab_view_for_close_others = self.tab_view.clone();
        let split_close_others = self.split_close_hooks();
        let context_page_others = context_page.clone();
        close_others_action.connect_activate(move |_, _| {
            // The right-clicked tab, not the selected one: a right-click does
            // not select the tab.
            let selected = context_page_others.borrow().clone();
            let pages: Vec<_> = (0..tab_view_for_close_others.n_pages())
                .map(|i| tab_view_for_close_others.nth_page(i))
                .filter(|p| selected.as_ref() != Some(p))
                .collect();
            split_close_others.close_pages(pages);
        });
        action_group.add_action(&close_others_action);

        // "Close to the Left" action
        let close_left_action = gio::SimpleAction::new("close-left", None);
        let tab_view_for_close_left = self.tab_view.clone();
        let split_close_left = self.split_close_hooks();
        let context_page_left = context_page.clone();
        close_left_action.connect_activate(move |_, _| {
            let target = context_page_left.borrow().clone();
            if let Some(selected) = target {
                let pos = tab_view_for_close_left.page_position(&selected);
                let pages: Vec<_> = (0..pos)
                    .map(|i| tab_view_for_close_left.nth_page(i))
                    .collect();
                split_close_left.close_pages(pages);
            }
        });
        action_group.add_action(&close_left_action);

        // "Close to the Right" action
        let close_right_action = gio::SimpleAction::new("close-right", None);
        let tab_view_for_close_right = self.tab_view.clone();
        let split_close_right = self.split_close_hooks();
        let context_page_right = context_page.clone();
        close_right_action.connect_activate(move |_, _| {
            let target = context_page_right.borrow().clone();
            if let Some(selected) = target {
                let pos = tab_view_for_close_right.page_position(&selected);
                let pages: Vec<_> = ((pos + 1)..tab_view_for_close_right.n_pages())
                    .map(|i| tab_view_for_close_right.nth_page(i))
                    .collect();
                split_close_right.close_pages(pages);
            }
        });
        action_group.add_action(&close_right_action);

        // "Close All Ungrouped" action — close tabs without a tab group
        let close_ungrouped_action = gio::SimpleAction::new("close-ungrouped", None);
        let split_close_ungrouped = self.split_close_hooks();
        let sessions_for_close_ungrouped = self.sessions.clone();
        let session_info_for_close_ungrouped = self.session_info.clone();
        close_ungrouped_action.connect_activate(move |_, _| {
            let info = session_info_for_close_ungrouped.borrow();
            let sessions_ref = sessions_for_close_ungrouped.borrow();
            let ungrouped_pages: Vec<_> = sessions_ref
                .iter()
                .filter(|(sid, _)| info.get(sid).and_then(|i| i.tab_group.as_ref()).is_none())
                .map(|(_, page)| page.clone())
                .collect();
            drop(info);
            drop(sessions_ref);
            split_close_ungrouped.close_pages(ungrouped_pages);
        });
        action_group.add_action(&close_ungrouped_action);

        // "Pin Tab" action
        let pin_action = gio::SimpleAction::new("pin", None);
        let context_page_pin = context_page.clone();
        let tab_view_pin = self.tab_view.clone();
        pin_action.connect_activate(move |_, _| {
            if let Some(page) = context_page_pin.borrow().clone() {
                tab_view_pin.set_page_pinned(&page, true);
            }
        });
        action_group.add_action(&pin_action);

        // "Unpin Tab" action
        let unpin_action = gio::SimpleAction::new("unpin", None);
        let context_page_unpin = context_page.clone();
        let tab_view_unpin = self.tab_view.clone();
        unpin_action.connect_activate(move |_, _| {
            if let Some(page) = context_page_unpin.borrow().clone() {
                tab_view_unpin.set_page_pinned(&page, false);
            }
        });
        action_group.add_action(&unpin_action);

        // "Close Tab" action
        let close_action = gio::SimpleAction::new("close", None);
        let context_page_close = context_page.clone();
        let tab_view_clone = self.tab_view.clone();
        close_action.connect_activate(move |_, _| {
            if let Some(page) = context_page_close.borrow().clone() {
                tab_view_clone.close_page(&page);
            }
        });
        action_group.add_action(&close_action);

        // "Move to New Window" action — hands the session to the window layer,
        // which re-checks the verdict and explains a rejection with a toast.
        // "Remove Split" — returns every session in this tab's split layout to
        // its own tab, closing none of them (issue #252). The page is selected
        // first because `win.unsplit` acts on the active tab; without it a
        // right-click on a background split tab would dismantle the wrong
        // layout. Selecting is the expected side effect anyway — the user is
        // about to change that tab's contents.
        let unsplit_action = gio::SimpleAction::new("unsplit", None);
        let context_page_unsplit = context_page.clone();
        let tab_view_for_unsplit = self.tab_view.clone();
        unsplit_action.connect_activate(move |_, _| {
            let Some(page) = context_page_unsplit.borrow().clone() else {
                return;
            };
            tab_view_for_unsplit.set_selected_page(&page);
            if let Some(window) = tab_view_for_unsplit
                .root()
                .and_then(|root| root.downcast::<gtk4::ApplicationWindow>().ok())
            {
                gtk4::prelude::ActionGroupExt::activate_action(&window, "unsplit", None);
            } else {
                tracing::warn!("tab.unsplit: could not find ApplicationWindow");
            }
        });
        action_group.add_action(&unsplit_action);

        // "Split with Other Tabs…" — selects the page, then hands over to
        // `win.split-with-tabs`, which acts on the active tab and asks which
        // other tabs to bring along (issue #423).
        let split_with_action = gio::SimpleAction::new("split-with", None);
        let context_page_split_with = context_page.clone();
        let tab_view_for_split_with = self.tab_view.clone();
        split_with_action.connect_activate(move |_, _| {
            let Some(page) = context_page_split_with.borrow().clone() else {
                return;
            };
            tab_view_for_split_with.set_selected_page(&page);
            if let Some(window) = tab_view_for_split_with
                .root()
                .and_then(|root| root.downcast::<gtk4::ApplicationWindow>().ok())
            {
                gtk4::prelude::ActionGroupExt::activate_action(&window, "split-with-tabs", None);
            } else {
                tracing::warn!("tab.split-with: could not find ApplicationWindow");
            }
        });
        action_group.add_action(&split_with_action);

        let detach_action = gio::SimpleAction::new("detach", None);
        let context_page_detach = context_page.clone();
        let sessions_for_detach = self.sessions.clone();
        let detach_hooks = self.detach_hooks();
        detach_action.connect_activate(move |_, _| {
            if let Some(session_id) =
                Self::context_menu_session_id(&context_page_detach, &sessions_for_detach)
            {
                let _ = detach_hooks
                    .notify_detach_request(session_id, super::DetachPresentation::default());
            }
        });
        action_group.add_action(&detach_action);

        // "Move to New Window on…" submenu entries — the target is the monitor
        // index in the default display's monitor list.
        let detach_monitor_action =
            gio::SimpleAction::new("detach-to-monitor", Some(glib::VariantTy::UINT32));
        let context_page_detach_monitor = context_page.clone();
        let sessions_for_detach_monitor = self.sessions.clone();
        let detach_hooks_monitor = self.detach_hooks();
        detach_monitor_action.connect_activate(move |_, param| {
            let Some(monitor) = param.and_then(glib::Variant::get::<u32>) else {
                tracing::warn!("tab.detach-to-monitor activated without a monitor index");
                return;
            };
            if let Some(session_id) = Self::context_menu_session_id(
                &context_page_detach_monitor,
                &sessions_for_detach_monitor,
            ) {
                let selected = gdk::Display::default()
                    .and_then(|display| display.monitors().item(monitor))
                    .and_downcast::<gdk::Monitor>();
                let preference = super::DetachMonitor::from_monitor(monitor, selected.as_ref());
                let _ = detach_hooks_monitor.notify_detach_request(
                    session_id,
                    super::DetachPresentation {
                        fullscreen: true,
                        monitor: Some(preference),
                    },
                );
            }
        });
        action_group.add_action(&detach_monitor_action);

        // "Save Output…" — dump the right-clicked terminal's scrollback to a
        // text file (issue #371). Offered only for VTE terminal tabs (the menu
        // gates on `is_terminal`), so the terminal lookup here should always
        // succeed; it still bails quietly if the tab closed between the menu
        // showing and the action firing.
        let save_output_action =
            self.save_output_action(Rc::clone(&session_of), self.tab_view.clone());
        action_group.add_action(&save_output_action);

        // "Set Monitor" is created up front (before the setup-menu closure) so
        // the closure can refresh its radio state; see the top of this function.

        // Attach action group to the TabView widget and TabBar
        // The TabBar needs the action group because the context menu popover
        // is parented to the TabBar, and GTK looks up actions by walking
        // up the widget tree from the popover's parent.
        self.tab_view
            .insert_action_group("tab", Some(&action_group));
        self.tab_bar.insert_action_group("tab", Some(&action_group));
    }

    /// The stateful `tab.set-monitor` action: sets the activity-monitor mode of
    /// the session `session_of` names when the item is chosen.
    ///
    /// Shared by the main window's tab menu and the tabbed detached window's, so
    /// both set a mode the same way. The caller refreshes the action's state to
    /// the right-clicked tab's mode before each show.
    pub(super) fn set_monitor_action(&self, session_of: SessionOf) -> gio::SimpleAction {
        let action = gio::SimpleAction::new_stateful(
            "set-monitor",
            Some(glib::VariantTy::INT32),
            &0i32.to_variant(),
        );
        let activity = self.activity_coordinator.clone();
        action.connect_activate(move |action, target| {
            let Some(index) = target.and_then(glib::Variant::get::<i32>) else {
                return;
            };
            let mode = crate::monitor_mode::from_index(u32::try_from(index).unwrap_or(0));
            let Some(session_id) = session_of() else {
                return;
            };
            let coordinator = activity.borrow();
            let Some(coordinator) = coordinator.as_ref() else {
                return;
            };
            coordinator.set_mode(session_id, mode);
            action.set_state(&index.to_variant());
            if mode == MonitorMode::Command && !COMMAND_HINT_SHOWN.replace(true) {
                // Once per app session, so choosing the mode again does not
                // repeat it. The mode stays quiet until the server's shell reports finished
                // commands, which takes lines in its startup file; say so where
                // the mode was picked.
                crate::toast::show_info_toast_with_button_on_active_window(
                    &crate::i18n::i18n("Command finished needs a few lines on the server"),
                    &crate::i18n::i18n("Copy Lines"),
                    |window| crate::monitor_mode::copy_shell_setup(window),
                );
            }
            tracing::debug!(
                session_id = %session_id,
                mode = ?mode,
                "Monitor mode set via context menu"
            );
        });
        action
    }

    /// The `tab.rename-tab-label` action: asks for a title for the tab
    /// `session_of` names and stores it on the session.
    ///
    /// The dialog opens over the window `tab_view` sits in. `retitle` is told the
    /// tab's session and the new label once it is stored, so a window that shows
    /// the session in a tab of its own can retitle that tab; the main window,
    /// whose tab the notebook retitles itself, passes a no-op.
    pub(super) fn rename_label_action(
        &self,
        session_of: SessionOf,
        tab_view: adw::TabView,
        retitle: RetitleHosted,
    ) -> gio::SimpleAction {
        let rename_label_action = gio::SimpleAction::new("rename-tab-label", None);
        let chrome = self.tab_chrome();
        let connection_name = self.tab_connection_name.clone();

        rename_label_action.connect_activate(move |_, _| {
            let session_info = &chrome.session_info;
            let split_tab_titles = &chrome.split_tab_titles;
            let Some(tab_session) = session_of() else {
                return;
            };
            // A split tab is named after its focused pane (issue #421), which
            // may hold a guest rather than the tab's owner. The dialog edits the
            // name the user reads in the tab bar, so it targets that session —
            // through the same check the menu gate made. A local shell or a
            // saved connection may be relabelled; the other tab kinds may not.
            let Some(session_id) =
                super::split_title::rename_tab_target(split_tab_titles, tab_session, |id| {
                    session_info
                        .borrow()
                        .get(&id)
                        .is_some_and(|i| {
                            i.protocol == LOCAL_SHELL_PROTOCOL || i.connection_id != Uuid::nil()
                        })
                })
            else {
                return;
            };

            let (current, current_is_custom) = session_info
                .borrow()
                .get(&session_id)
                .map_or_else(
                    || (String::new(), false),
                    |info| (info.name.clone(), info.custom_label),
                );
            // The reset path reads the tab kind once, outside the commit closure:
            // a local shell goes back to its default name, a saved connection to
            // the connection's own name.
            let (is_local_shell, connection_id) = session_info
                .borrow()
                .get(&session_id)
                .map(|info| {
                    (
                        info.protocol == LOCAL_SHELL_PROTOCOL,
                        info.connection_id,
                    )
                })
                .unwrap_or((true, Uuid::nil()));

            let dialog = adw::AlertDialog::builder()
                .heading(i18n("Rename Tab"))
                .body(i18n(
                    "The label names this tab only. Leave it empty to go back to the tab's own name.",
                ))
                .build();

            let entry = gtk4::Entry::builder()
                .text(&current)
                .placeholder_text(i18n("Tab name"))
                .hexpand(true)
                .max_length(64)
                .build();
            // The entry is the dialog's labelled control, so assistive technology
            // announces it — the placeholder alone is not read when it is filled.
            entry.update_property(&[gtk4::accessible::Property::Label(
                &i18n("Tab name"),
            )]);
            dialog.set_extra_child(Some(&entry));
            dialog.add_response("cancel", &i18n("Cancel"));
            dialog.add_response("apply", &i18n("Apply"));
            dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("apply"));
            dialog.set_close_response("cancel");

            // The maps are cloned per activation: the action closure is `Fn`,
            // so it may run again and cannot hand its own captures to the
            // one-shot response handler.
            let chrome_for_apply = chrome.clone();
            let name_provider = connection_name.clone();
            let retitle_for_apply = Rc::clone(&retitle);

            // One commit path, reached by the "apply" response and by Enter in
            // the entry alike. An empty entry resets the title to the tab's own
            // name — the default for a local shell, the connection's saved name
            // for a connection — rather than leaving the tab untitled, which the
            // tab bar cannot show apart from a broken tab.
            let commit_entry = entry.clone();
            // What the entry holds before any edit: `max_length` cuts a longer
            // name, so an unedited Apply is told by this, not by `current`.
            let prefill = entry.text().to_string();
            let commit: Rc<dyn Fn()> = Rc::new(move || {
                let text = commit_entry.text();
                let typed = unedited_rename_text(text.as_str(), &prefill, &current);
                let saved_name = (!is_local_shell)
                    .then(|| {
                        name_provider
                            .borrow()
                            .as_ref()
                            .and_then(|p| p(connection_id))
                    })
                    .flatten();
                // A typed label is the user's own and ignores the tab title
                // format; the reset-to-default, the connection's own name and
                // an unedited Apply go back to the format (issue #597).
                let custom = rename_is_custom_label(
                    typed,
                    &current,
                    current_is_custom,
                    saved_name.as_deref(),
                );
                let Some(label) =
                    rename_tab_label(typed, is_local_shell, || saved_name.clone(), &current)
                else {
                    return;
                };
                Self::apply_session_label(&chrome_for_apply, session_id, &label, custom);
                // A session shown in a detached window has its tab there, not in
                // the notebook's own (parked) page. It shows the name the main
                // window's tab would.
                let shown = chrome_for_apply
                    .session_titles(session_id)
                    .map_or_else(|| label.clone(), |titles| titles.tab);
                retitle_for_apply(tab_session, &shown);
                tracing::debug!(session_id = %session_id, label, "Tab relabelled");
            });

            let commit_for_response = commit.clone();

            dialog.connect_response(None, move |_dialog, response| {
                if response == "apply" {
                    commit_for_response();
                }
            });

            // Enter in the entry saves and closes, matching every other
            // text-entry dialog in the app. `close()` alone would emit the
            // close response ("cancel"), so the label would be discarded.
            let commit_for_enter = commit.clone();
            let dialog_for_enter = dialog.clone();
            entry.connect_activate(move |_| {
                commit_for_enter();
                dialog_for_enter.close();
            });

            if let Some(root) = tab_view.root()
                && let Some(window) = root.downcast_ref::<gtk4::Window>()
            {
                dialog.present(Some(window));
            }

            // Focus the entry once the dialog is mapped, so the user can type
            // immediately without clicking. A grab_focus issued straight after
            // `present()` lands on a dialog that has no focus yet and is
            // dropped by GTK.
            glib::idle_add_local_once(move || {
                entry.grab_focus();
            });
        });
        rename_label_action
    }

    /// The `tab.save-output` action: dumps the scrollback of the terminal
    /// `session_of` names to a text file chosen in a save dialog over the window
    /// `tab_view` sits in.
    pub(super) fn save_output_action(
        &self,
        session_of: SessionOf,
        tab_view: adw::TabView,
    ) -> gio::SimpleAction {
        let save_output_action = gio::SimpleAction::new("save-output", None);
        let terminals_for_save = self.terminals.clone();
        let session_info_for_save = self.session_info.clone();
        let focused_provider_for_save = self.focused_session_provider.clone();
        save_output_action.connect_activate(move |_, _| {
            let Some(owner_id) = session_of() else {
                return;
            };
            // In a split tab, save the focused pane's session rather than the
            // tab owner (the first pane) — the pane the user is looking at
            // (issue #371). The provider is wired by the window; without it, or
            // for a normal tab, this is the owner session itself.
            let session_id = focused_provider_for_save
                .borrow()
                .as_ref()
                .and_then(|resolve| resolve(owner_id))
                .unwrap_or(owner_id);
            let Some(terminal) = terminals_for_save.borrow().get(&session_id).cloned() else {
                tracing::warn!(%session_id, "tab.save-output: no terminal for session");
                return;
            };
            let initial_name = session_output_filename(
                session_info_for_save
                    .borrow()
                    .get(&session_id)
                    .map(|info| info.name.as_str()),
            );
            let window = tab_view
                .root()
                .and_then(|root| root.downcast::<gtk4::Window>().ok());

            let file_dialog = gtk4::FileDialog::builder()
                .title(i18n("Save Output"))
                .initial_name(initial_name)
                .modal(true)
                .build();
            let filter = gtk4::FileFilter::new();
            filter.add_pattern("*.txt");
            filter.set_name(Some(&i18n("Text files")));
            let filters = gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);
            file_dialog.set_filters(Some(&filters));

            let window_for_result = window.clone();
            file_dialog.save(window.as_ref(), gio::Cancellable::NONE, move |result| {
                // A cancelled dialog returns Err(Dismissed); only a real
                // error is worth reporting.
                let file = match result {
                    Ok(file) => file,
                    Err(error) => {
                        if !error.matches(gtk4::DialogError::Dismissed) {
                            tracing::warn!(?error, "tab.save-output: save dialog failed");
                        }
                        return;
                    }
                };
                let Some(path) = file.path() else {
                    return;
                };
                match write_terminal_contents(&terminal, &path) {
                    Ok(()) => {
                        if let Some(window) = &window_for_result {
                            crate::toast::show_toast_on_window(
                                window,
                                &i18n("Output saved"),
                                crate::toast::ToastType::Success,
                            );
                        }
                    }
                    Err(error) => {
                        tracing::error!(?error, "tab.save-output: write failed");
                        if let Some(window) = &window_for_result {
                            crate::alert::show_error(
                                window,
                                &i18n("Could not save output"),
                                &error.to_string(),
                            );
                        }
                    }
                }
            });
        });
        save_output_action
    }

    /// Resolves the right-clicked page to its session id.
    ///
    /// Mirrors the lookup `tab.set-group` performs, so every handler in this
    /// action group finds its session the same way.
    fn context_menu_session_id(
        context_page: &Rc<RefCell<Option<adw::TabPage>>>,
        sessions: &Rc<RefCell<HashMap<Uuid, adw::TabPage>>>,
    ) -> Option<Uuid> {
        let target_page = context_page.borrow().clone()?;
        let sessions_ref = sessions.borrow();
        sessions_ref
            .iter()
            .find(|(_, page)| *page == &target_page)
            .map(|(id, _)| *id)
    }

    /// Appends one flat "Move to New Window on …" item per monitor.
    ///
    /// With a single monitor there is no choice to present, so nothing is added
    /// and only the plain "Move to New Window" item stands.
    /// These are flat items rather than a submenu because the labels are
    /// *dynamic* — one per connected monitor — so a submodel built here would
    /// be a fresh object on every rebuild, and re-appending a different submenu
    /// under the same name re-adds its page to the reused PopoverMenu's
    /// internal `GtkStack` (`duplicate child name in GtkStack`). A submenu whose
    /// content is static can be reused by object identity and is safe (see
    /// `monitor_submenu`); these monitor labels are not, so they stay flat.
    fn append_monitor_detach_items(section: &gio::Menu) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors = display.monitors();
        let count = monitors.n_items();
        if count < 2 {
            return;
        }

        for index in 0..count {
            let monitor = monitors.item(index).and_downcast::<gdk::Monitor>();
            let target = Self::monitor_label(index, monitor.as_ref());
            let label = i18n_f("Move to New Window on {}", &[&target]);
            let item = gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(
                Some("tab.detach-to-monitor"),
                Some(&index.to_variant()),
            );
            section.append_item(&item);
        }
    }

    /// Names a monitor for the submenu, for example "Monitor 1 (DP-1)".
    ///
    /// The connector is the name the desktop's display settings show; the model
    /// is the fallback, and a monitor that reports neither is listed by number
    /// alone.
    fn monitor_label(index: u32, monitor: Option<&gdk::Monitor>) -> String {
        let number = (index + 1).to_string();
        let descriptor =
            monitor.and_then(|monitor| monitor.connector().or_else(|| monitor.model()));
        match descriptor {
            Some(descriptor) => i18n_f("Monitor {} ({})", &[&number, descriptor.as_str()]),
            None => i18n_f("Monitor {}", &[&number]),
        }
    }

    /// Builds the Monitor submenu's radio items once and reuses the same model
    /// object on every rebuild.
    ///
    /// Reuse by object identity is what makes a submenu safe in this
    /// repeatedly-rebuilt menu: appending the *same* `gio::Menu` under the same
    /// name re-points the popover's existing `GtkStack` page rather than adding
    /// a second one, so the `duplicate child name in GtkStack` warning that a
    /// freshly-built submodel caused never fires. The modes are static
    /// (Off/Activity/Silence/Command finished), so the content never needs to
    /// change — only which radio bullet is lit, which the `tab.set-monitor`
    /// action's state drives (refreshed before each show in
    /// `setup_tab_context_menu`).
    pub(super) fn monitor_submenu() -> gio::Menu {
        thread_local! {
            static MONITOR_SUBMENU: gio::Menu = {
                let submenu = gio::Menu::new();
                for (index, mode) in MonitorMode::all().iter().enumerate() {
                    let item = gio::MenuItem::new(Some(&i18n(mode.display_name())), None);
                    let target = i32::try_from(index).unwrap_or(0);
                    item.set_action_and_target_value(
                        Some("tab.set-monitor"),
                        Some(&target.to_variant()),
                    );
                    submenu.append_item(&item);
                }
                submenu
            };
        }
        MONITOR_SUBMENU.with(gio::Menu::clone)
    }

    /// Populates the tab context menu model in-place.
    ///
    /// The caller must pass an existing `gio::Menu` that has already been set
    /// as the `TabView` menu model.  This avoids replacing the model object
    /// (which would invalidate the popover's reference and cause a SIGSEGV on
    /// rapid repeated right-clicks).
    pub(crate) fn populate_tab_context_menu(
        menu: &gio::Menu,
        copy_submenu: &gio::Menu,
        state: TabMenuState,
    ) {
        // Reconnect section — only for a disconnected session, whose connection
        // has ended but whose tab is still open (issue #328). The primary action
        // for such a tab, so it comes first.
        if state.is_disconnected {
            let reconnect_section = gio::Menu::new();
            reconnect_section.append(Some(&i18n("Reconnect")), Some("tab.reconnect"));
            // A saved connection only: a local shell has no credentials.
            if state.connection.is_some() {
                reconnect_section.append(
                    Some(&i18n("Refresh Credentials and Reconnect")),
                    Some("tab.refresh-reconnect"),
                );
            }
            menu.append_section(None, &reconnect_section);
        }

        // Pin/Unpin section
        let pin_section = gio::Menu::new();
        if state.is_pinned {
            pin_section.append(Some(&i18n("Unpin Tab")), Some("tab.unpin"));
        } else {
            pin_section.append(Some(&i18n("Pin Tab")), Some("tab.pin"));
        }
        menu.append_section(None, &pin_section);

        // Label section. Offered for a local shell tab — every local shell is
        // titled "Local Shell" until the user says otherwise, so without this
        // two of them are told apart by nothing but the shell they run — and
        // for a saved-connection tab, where it relabels this tab only (until
        // the next start), distinct from editing the connection itself. One
        // item, one dialog, for both.
        if state.is_local_shell || state.connection.is_some() {
            let label_section = gio::Menu::new();
            label_section.append(Some(&i18n("Rename Tab…")), Some("tab.rename-tab-label"));
            menu.append_section(None, &label_section);
        }

        // Group, broadcast and monitor act on a session; the Welcome tab has none.
        if state.has_session {
            // Group section — adaptive: only show group actions when groups exist
            let group_section = gio::Menu::new();
            // HIG: the ellipsis marks an item that opens a dialog, and it is the
            // single character U+2026 rather than three periods.
            group_section.append(Some(&i18n("Set Group…")), Some("tab.set-group"));
            if state.has_group {
                group_section.append(Some(&i18n("Remove from Group")), Some("tab.remove-group"));
                group_section.append(
                    Some(&i18n("Close All in Group")),
                    Some("tab.close-all-in-group"),
                );
            }
            menu.append_section(None, &group_section);

            // Broadcast section (issue #329) — add or remove this tab from the
            // cross-tab broadcast group. The label reflects current membership.
            let broadcast_section = gio::Menu::new();
            let broadcast_label = if state.in_broadcast {
                i18n("Remove from Tab Broadcast")
            } else {
                i18n("Add to Tab Broadcast")
            };
            broadcast_section.append(Some(&broadcast_label), Some("tab.toggle-broadcast"));
            menu.append_section(None, &broadcast_section);

            // Monitor submenu — one radio item per mode, with the current mode
            // selected. This collapses what used to be a five-row labelled section
            // (a heading plus four modes) back to a single `Monitor` row that
            // slides to its choices, which is what GNOME HIG expects and what keeps
            // the menu from towering. The action is `tab.set-monitor` with the mode
            // index as its i32 target; its state is refreshed to the current mode
            // before the menu is shown (see `setup_tab_context_menu`), so the right
            // bullet is lit.
            //
            // A submenu is safe here — contrary to the flat Copy/detach blocks —
            // because the submodel is built ONCE and reused by object identity on
            // every rebuild (see `monitor_submenu`). The `duplicate child name in
            // GtkStack` warning only fired when a *fresh* submodel was appended
            // under the same name each `setup-menu`; re-appending the same stable
            // object re-points the existing stack page instead of adding a second
            // one. Verified with an isolated GTK repro (0 collisions over repeated
            // rebuilds) before adopting the pattern.
            // Only a VTE terminal has output to watch; embedded viewers do not.
            if state.is_terminal {
                menu.append_submenu(Some(&i18n("Activity Monitor")), &Self::monitor_submenu());
            }
        }

        // Split section — only for the tab that hosts a split layout, and the
        // reason the detach item directly below it is currently refused
        // (issue #252).
        if state.hosts_split || state.can_split_with_tabs {
            let split_section = gio::Menu::new();
            if state.can_split_with_tabs {
                split_section.append(
                    Some(&i18n("Split with Other Tabs…")),
                    Some("tab.split-with"),
                );
            }
            if state.hosts_split {
                split_section.append(Some(&i18n("Remove Split")), Some("tab.unsplit"));
            }
            menu.append_section(None, &split_section);
        }
        // Detach section — sits directly above the close section, and is
        // omitted entirely for a session that cannot be moved to its own window.
        if state.can_detach {
            let detach_section = gio::Menu::new();
            detach_section.append(Some(&i18n("Move to New Window")), Some("tab.detach"));
            // Per-monitor targets are appended as flat items, not a submenu.
            // Their labels are dynamic (one per connected monitor), so a
            // submodel here would be a fresh object each rebuild, and
            // re-appending a different submenu under the same name re-adds its
            // page to the reused PopoverMenu's internal GtkStack —
            // `Gtk-WARNING: duplicate child name in GtkStack: Move to New
            // Window on`. A *static* submenu reused by object identity is safe
            // (see `monitor_submenu`); these are not, so they stay flat
            // (issue #328 follow-up).
            Self::append_monitor_detach_items(&detach_section);
            menu.append_section(None, &detach_section);
        }

        // Connection section (issue #357) — edit the tab's saved connection and
        // copy its fields, addressed by connection id so the sidebar selection
        // does not matter. Properties-like actions, so above Close (GNOME HIG).
        //
        // Copy is a submenu here, not the flat six-row block removed in 0.23.1:
        // one **Copy ▸** row keeps the tab menu short while still copying the
        // tab's own connection. `copy_submenu` is one stable object refilled per
        // show, so a rebuilt popover re-points its stack page instead of adding
        // another (the rule `monitor_submenu` documents).
        if let Some((connection_id, copy_entries)) = &state.connection {
            let edit_section = gio::Menu::new();
            // Duplicate Tab (issue #437) opens another session of the tab's
            // saved connection, the tab-side counterpart of the sidebar's
            // **Open new session**. Addressed by connection id like Edit
            // Connection…, so the sidebar selection does not matter. Named
            // after the tab, as in GNOME Web and Console, so it is not confused
            // with the sidebar's **Duplicate**, which copies the connection.
            let duplicate = gio::MenuItem::new(Some(&i18n("Duplicate Tab")), None);
            duplicate.set_action_and_target_value(
                Some("win.open-new-session-by-id"),
                Some(&connection_id.to_string().to_variant()),
            );
            edit_section.append_item(&duplicate);
            // Same wording as the sidebar: a new saved connection, prefilled
            // from this tab's, opened in the wizard.
            let duplicate_wizard = gio::MenuItem::new(Some(&i18n("Duplicate via Wizard…")), None);
            duplicate_wizard.set_action_and_target_value(
                Some("win.duplicate-via-wizard-by-id"),
                Some(&connection_id.to_string().to_variant()),
            );
            edit_section.append_item(&duplicate_wizard);
            let edit = gio::MenuItem::new(Some(&i18n("Edit Connection…")), None);
            edit.set_action_and_target_value(
                Some("win.edit-connection-by-id"),
                Some(&connection_id.to_string().to_variant()),
            );
            edit_section.append_item(&edit);
            let diagnose = gio::MenuItem::new(Some(&i18n("Diagnose Connection…")), None);
            diagnose.set_action_and_target_value(
                Some("win.diagnose-connection"),
                Some(&connection_id.to_string().to_variant()),
            );
            edit_section.append_item(&diagnose);
            // Open SFTP for the tab's connection, as the sidebar menu does.
            // Same label, so the existing translations apply (issue #240).
            if state.offers_sftp {
                let sftp = gio::MenuItem::new(Some(&i18n("Open SFTP")), None);
                sftp.set_action_and_target_value(
                    Some("win.open-sftp-by-id"),
                    Some(&connection_id.to_string().to_variant()),
                );
                edit_section.append_item(&sftp);
            }
            // The connection's fields, as one submenu. The entry list follows
            // this tab's connection, so it changes with the right-clicked tab.
            if !copy_entries.is_empty() {
                crate::window::copy_field_actions::fill_copy_submenu(copy_submenu, copy_entries);
                edit_section.append_submenu(Some(&i18n("Copy")), copy_submenu);
            }
            menu.append_section(None, &edit_section);
        }

        // Save Output section — only for a VTE terminal tab, whose scrollback
        // can be dumped to a text file (issue #371). An embedded viewer has no
        // text buffer, so the item is omitted there rather than shown inert. A
        // utility action, so it sits above the Close block (GNOME HIG). The
        // ellipsis marks that it opens a file chooser.
        if state.is_terminal {
            let save_section = gio::Menu::new();
            save_section.append(Some(&i18n("Save Output…")), Some("tab.save-output"));
            if let Some(session) = state.session {
                let theme = gio::MenuItem::new(Some(&i18n("Terminal Theme…")), None);
                theme.set_action_and_target_value(
                    Some("win.pick-terminal-theme-for"),
                    Some(&session.to_string().to_variant()),
                );
                save_section.append_item(&theme);
            }
            menu.append_section(None, &save_section);
        }

        // Session tools — recorder, read-only sharing and the remote editor.
        // Every item carries the right-clicked tab's session id, because the
        // window actions the palette uses would otherwise act on the active
        // tab, which may be a different host by the time the menu is used.
        if state.is_terminal
            && let Some(session) = state.session
        {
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
            if state.can_edit_remote {
                let edit = gio::MenuItem::new(Some(&i18n("Edit Remote File…")), None);
                edit.set_action_and_target_value(
                    Some("win.edit-remote-file-for"),
                    Some(&session.to_string().to_variant()),
                );
                tools.append_item(&edit);
            }
            tools.append(Some(&i18n("Start TFTP Server")), Some("win.start-tftp"));
            menu.append_section(None, &tools);
        }

        // Close section — minimal by default, expanded when groups exist
        let close_section = gio::Menu::new();
        close_section.append(Some(&close_tab_label(state.hosts_split)), Some("tab.close"));
        close_section.append(Some(&i18n("Close Others")), Some("tab.close-others"));
        // The directional closes are opt-in (Settings → Interface): a narrower
        // workflow that lengthens the menu for everyone when always shown, so
        // GNOME-style the default stays short and the user turns them on.
        if state.show_directional_close {
            close_section.append(Some(&i18n("Close to the Left")), Some("tab.close-left"));
            close_section.append(Some(&i18n("Close to the Right")), Some("tab.close-right"));
        }
        if state.any_groups_exist {
            close_section.append(
                Some(&i18n("Close All Ungrouped")),
                Some("tab.close-ungrouped"),
            );
        }
        close_section.append(Some(&i18n("Close All Tabs")), Some("tab.close-all"));
        menu.append_section(None, &close_section);
    }
}

#[cfg(test)]
mod tests {
    use rustconn_core::DetachVerdict;

    use super::{
        close_tab_label, offers_detach, rename_is_custom_label, rename_tab_label,
        session_output_filename, unedited_rename_text,
    };

    /// A typed label is trimmed and used as is, and the saved name is not
    /// even asked for.
    #[test]
    fn rename_tab_uses_the_typed_label() {
        let asked = std::cell::Cell::new(false);
        let saved = || {
            asked.set(true);
            Some("saved".to_owned())
        };
        assert_eq!(
            rename_tab_label("  web  ", false, saved, "current"),
            Some("web".to_owned())
        );
        assert!(!asked.get());
    }

    /// An empty entry resets: a local shell to its default, a connection to
    /// its saved name, then to the current name; blank everywhere keeps it.
    #[test]
    fn an_empty_rename_goes_back_to_the_tabs_own_name() {
        assert_eq!(
            rename_tab_label("   ", true, || Some("saved".to_owned()), "x"),
            Some("Local Shell".to_owned())
        );
        assert_eq!(
            rename_tab_label("", false, || Some("prod-db".to_owned()), "x"),
            Some("prod-db".to_owned())
        );
        assert_eq!(
            rename_tab_label("", false, || None, "current"),
            Some("current".to_owned())
        );
        assert_eq!(rename_tab_label("", false, || None, "  "), None);
        assert_eq!(
            rename_tab_label("", false, || Some(" ".to_owned()), ""),
            None
        );
    }

    /// Applying the prefilled, unedited name keeps a default name in the tab
    /// title format and a custom label custom; a changed name is custom; an
    /// empty entry goes back to the format (issue #597).
    #[test]
    fn rename_tab_marks_only_a_changed_label_custom() {
        assert!(!rename_is_custom_label("PVE", "PVE", false, Some("PVE")));
        assert!(!rename_is_custom_label("  PVE ", "PVE", false, Some("PVE")));
        assert!(rename_is_custom_label(
            "my box",
            "my box",
            true,
            Some("PVE")
        ));
        assert!(rename_is_custom_label(
            "PVE Kunde A",
            "PVE",
            false,
            Some("PVE")
        ));
        assert!(rename_is_custom_label(
            "PVE Kunde A",
            "my box",
            true,
            Some("PVE")
        ));
        assert!(!rename_is_custom_label("   ", "PVE", false, Some("PVE")));
        assert!(!rename_is_custom_label("", "my box", true, Some("PVE")));
        // A local shell has no saved name: an unedited custom label stays.
        assert!(rename_is_custom_label("build", "build", true, None));
    }

    /// The connection's own name typed over a custom label (a Rename Tab
    /// label or a script caption) goes back to the format, like an empty entry.
    #[test]
    fn rename_tab_to_the_connection_name_goes_back_to_the_format() {
        assert!(!rename_is_custom_label("PVE", "my box", true, Some("PVE")));
        assert!(!rename_is_custom_label(" PVE ", "build", true, Some("PVE")));
        // Only the exact saved name: a different one stays custom.
        assert!(rename_is_custom_label("pve", "my box", true, Some("PVE")));
    }

    /// An unedited Apply commits the session's whole name, even when the
    /// entry's 64-character limit cut the prefill short.
    #[test]
    fn an_unedited_rename_keeps_a_long_name_whole() {
        let long = "a".repeat(80);
        let prefill = "a".repeat(64);
        let typed = unedited_rename_text(&prefill, &prefill, &long);
        assert_eq!(typed, long);
        assert!(!rename_is_custom_label(typed, &long, false, Some(&long)));
        // An edit is committed as typed.
        assert_eq!(unedited_rename_text("web", &prefill, &long), "web");
        assert_eq!(unedited_rename_text("PVE", "PVE", "PVE"), "PVE");
    }
    #[test]
    fn close_tab_label_has_ellipsis_only_for_split_host() {
        assert!(close_tab_label(true).ends_with('…'));
        assert!(!close_tab_label(false).ends_with('…'));
    }

    /// Every action name in a menu model, sections and submenus included.
    fn menu_actions(model: &gtk4::gio::MenuModel) -> Vec<String> {
        use gtk4::gio::prelude::*;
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

    fn actions_for(state: super::TabMenuState) -> Vec<String> {
        let menu = gtk4::gio::Menu::new();
        let copy_submenu = gtk4::gio::Menu::new();
        super::TerminalNotebook::populate_tab_context_menu(&menu, &copy_submenu, state);
        menu_actions(menu.as_ref())
    }

    #[test]
    fn split_with_is_offered_only_when_a_split_can_be_created() {
        // Issue #423.
        let offered = actions_for(super::TabMenuState {
            can_split_with_tabs: true,
            ..Default::default()
        });
        assert!(offered.iter().any(|a| a == "tab.split-with"));
        assert!(!offered.iter().any(|a| a == "tab.unsplit"));

        let hidden = actions_for(super::TabMenuState::default());
        assert!(!hidden.iter().any(|a| a == "tab.split-with"));
    }

    #[test]
    fn the_welcome_tab_is_not_offered_session_only_items() {
        let welcome = actions_for(super::TabMenuState::default());
        for action in ["tab.set-group", "tab.toggle-broadcast", "tab.set-monitor"] {
            assert!(!welcome.iter().any(|a| a == action), "{action}");
        }
        assert!(welcome.iter().any(|a| a == "tab.pin"));
        let session = actions_for(super::TabMenuState {
            has_session: true,
            ..Default::default()
        });
        assert!(session.iter().any(|a| a == "tab.set-group"));
        assert!(session.iter().any(|a| a == "tab.toggle-broadcast"));
    }

    #[test]
    fn the_monitor_submenu_is_offered_only_for_a_terminal_tab() {
        let embedded = actions_for(super::TabMenuState {
            has_session: true,
            ..Default::default()
        });
        assert!(!embedded.iter().any(|a| a == "tab.set-monitor"));
        let terminal = actions_for(super::TabMenuState {
            has_session: true,
            is_terminal: true,
            ..Default::default()
        });
        assert!(terminal.iter().any(|a| a == "tab.set-monitor"));
    }

    #[test]
    fn a_split_owner_is_offered_remove_split_not_split_with() {
        let actions = actions_for(super::TabMenuState {
            hosts_split: true,
            ..Default::default()
        });
        assert!(actions.iter().any(|a| a == "tab.unsplit"));
        assert!(!actions.iter().any(|a| a == "tab.split-with"));
    }

    #[test]
    fn a_detachable_session_gets_the_menu_item() {
        assert!(offers_detach(DetachVerdict::Allowed));
    }

    #[test]
    fn duplicate_tab_is_offered_only_for_a_saved_connection() {
        // Issue #437.
        let offered = actions_for(super::TabMenuState {
            connection: Some((uuid::Uuid::new_v4(), Vec::new())),
            ..Default::default()
        });
        assert!(offered.iter().any(|a| a == "win.open-new-session-by-id"));
        assert!(offered.iter().any(|a| a == "win.edit-connection-by-id"));
        assert!(
            offered
                .iter()
                .any(|a| a == "win.duplicate-via-wizard-by-id")
        );

        let hidden = actions_for(super::TabMenuState::default());
        assert!(!hidden.iter().any(|a| a == "win.open-new-session-by-id"));
        assert!(!hidden.iter().any(|a| a == "win.duplicate-via-wizard-by-id"));
    }

    #[test]
    fn open_sftp_is_offered_only_for_an_ssh_tab_with_a_saved_connection() {
        // Issue #240.
        let offered = actions_for(super::TabMenuState {
            connection: Some((uuid::Uuid::new_v4(), Vec::new())),
            offers_sftp: true,
            ..Default::default()
        });
        assert!(offered.iter().any(|a| a == "win.open-sftp-by-id"));

        let hidden = actions_for(super::TabMenuState {
            connection: Some((uuid::Uuid::new_v4(), Vec::new())),
            ..Default::default()
        });
        assert!(!hidden.iter().any(|a| a == "win.open-sftp-by-id"));
    }

    #[test]
    fn copy_submenu_is_offered_only_for_a_saved_connection_with_fields() {
        // Issue #357: the entries follow the tab's own connection, and a
        // connection with nothing to copy keeps Edit/Duplicate but shows no
        // empty Copy submenu.
        let id = uuid::Uuid::new_v4();
        let entry = super::TabCopyEntry {
            label: "Address".to_owned(),
            target: format!("{id}|address"),
            is_property: false,
        };
        let offered = actions_for(super::TabMenuState {
            connection: Some((id, vec![entry])),
            ..Default::default()
        });
        assert!(offered.iter().any(|a| a == "win.copy-connection-field"));

        let nothing = actions_for(super::TabMenuState {
            connection: Some((id, Vec::new())),
            ..Default::default()
        });
        assert!(!nothing.iter().any(|a| a == "win.copy-connection-field"));
        assert!(nothing.iter().any(|a| a == "win.edit-connection-by-id"));
    }

    #[test]
    fn output_filename_sanitises_and_suffixes_the_session_name() {
        // Spaces, slashes and dots all collapse to `_`, and the `.txt` suffix
        // is always added — so the result can never be a path or a dotfile.
        assert_eq!(
            session_output_filename(Some("prod/web 01.example")),
            "prod_web_01_example.txt"
        );
        // Non-ASCII letters are alphanumeric and kept verbatim.
        assert_eq!(session_output_filename(Some("Сервер")), "Сервер.txt");
    }

    #[test]
    fn output_filename_falls_back_when_the_name_is_missing_or_blank() {
        assert_eq!(session_output_filename(None), "terminal-output.txt");
        assert_eq!(session_output_filename(Some("   ")), "terminal-output.txt");
    }

    #[test]
    fn a_split_owner_hides_the_detach_item_rather_than_showing_an_inert_one() {
        // Issue #374: a split tab used to keep "Move to New Window" enabled only
        // to answer a click with a "remove the split first" toast, which reads
        // as a broken control. It is now hidden; the split is dismantled via
        // "Remove Split" (or the sidebar's one-step "Move to New Window").
        assert!(!offers_detach(DetachVerdict::SplitOwner));
    }

    #[test]
    fn only_an_allowed_verdict_shows_the_detach_item() {
        assert!(offers_detach(DetachVerdict::Allowed));
    }

    #[test]
    fn session_tools_are_offered_only_for_a_terminal_and_edit_only_for_ssh() {
        let session = uuid::Uuid::new_v4();
        let terminal = actions_for(super::TabMenuState {
            is_terminal: true,
            session: Some(session),
            ..Default::default()
        });
        for action in [
            "win.record-script-for",
            "win.pick-terminal-theme-for",
            "win.share-session-for",
            "win.start-tftp",
        ] {
            assert!(terminal.iter().any(|a| a == action), "{action}");
        }
        assert!(!terminal.iter().any(|a| a == "win.edit-remote-file-for"));

        let ssh = actions_for(super::TabMenuState {
            is_terminal: true,
            session: Some(session),
            can_edit_remote: true,
            ..Default::default()
        });
        assert!(ssh.iter().any(|a| a == "win.edit-remote-file-for"));

        let welcome = actions_for(super::TabMenuState::default());
        assert!(!welcome.iter().any(|a| a == "win.share-session-for"));
    }

    #[test]
    fn a_shared_tab_offers_stop_instead_of_share() {
        let shared = actions_for(super::TabMenuState {
            is_terminal: true,
            session: Some(uuid::Uuid::new_v4()),
            is_shared: true,
            ..Default::default()
        });
        assert!(shared.iter().any(|a| a == "win.stop-sharing"));
        assert!(!shared.iter().any(|a| a == "win.share-session-for"));
    }

    #[test]
    fn every_blocking_verdict_hides_the_section() {
        for verdict in [
            DetachVerdict::AlreadyDetached,
            DetachVerdict::ExternalViewer,
            DetachVerdict::SplitGuest,
            DetachVerdict::SplitOwner,
        ] {
            assert!(
                !offers_detach(verdict),
                "{} must not show an inert menu item",
                verdict.reason_key()
            );
        }
    }

    /// The Monitor submenu must survive the reused-menu rebuild cycle without
    /// the `duplicate child name in GtkStack` warning that a freshly-built
    /// submenu caused.
    ///
    /// This pins the one property the submenu's safety rests on: the submodel
    /// is reused by object identity (`monitor_submenu` returns a clone of a
    /// single thread-local `gio::Menu`), so re-appending it under the same name
    /// on every `setup-menu` re-points the popover's existing stack page rather
    /// than adding a second one. It initialises GTK and realises a live
    /// `PopoverMenu`, so it is opt-in and must run alone:
    ///
    /// ```text
    /// cargo test -p rustconn --bin rustconn -- --ignored --exact \
    ///     terminal::tab_menu::tests::the_monitor_submenu_survives_menu_rebuilds
    /// ```
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --exact <this test path>`"]
    fn the_monitor_submenu_survives_menu_rebuilds() {
        use gtk4::gio;

        if gtk4::init().is_err() {
            return;
        }

        let collisions = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = collisions.clone();
        gtk4::glib::log_set_default_handler(move |_domain, _level, msg| {
            if msg.contains("duplicate child name") || msg.contains("GtkStack") {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        });

        // One long-lived top-level model bound to a live popover — the exact
        // shape adw::TabView keeps. The closure only mutates the model; it is
        // never re-bound.
        let top = gio::Menu::new();
        let popover = gtk4::PopoverMenu::from_model(Some(&top));

        for cycle in 0..8 {
            top.remove_all();
            top.append(Some(&format!("Pin {cycle}")), None);
            top.append_submenu(
                Some("Monitor"),
                &crate::terminal::TerminalNotebook::monitor_submenu(),
            );
            top.append(Some("Close"), None);
            // Re-realize the model the way opening the menu would, without the
            // unparented `popup()` that crashes a display-less harness.
            popover.set_menu_model(Some(&top));
            let ctx = gtk4::glib::MainContext::default();
            for _ in 0..20 {
                ctx.iteration(false);
            }
        }

        assert_eq!(
            collisions.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the stable Monitor submenu must not re-add its GtkStack page on rebuild"
        );
    }
}
