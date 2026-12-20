//! Connection tree sidebar
//!
//! This module provides the sidebar widget for displaying and managing
//! the connection hierarchy with drag-and-drop support.
//!
//! The sidebar builds the whole tree at once; there is no lazy loading of groups.

// Allow items_after_statements for const definitions inside functions
#![allow(
    clippy::items_after_statements,
    reason = "module-wide override for legacy code; refactored case by case"
)]

// Re-export types for external use
pub use crate::sidebar_types::{
    DropIndicator, DropPosition, MAX_SEARCH_HISTORY, RowIndicators, SelectionModelWrapper,
    SessionStatusInfo, TreeState, drop_position,
};

// Submodules
pub mod drag_drop;
pub mod filter;
pub mod saved_searches;
pub mod search;
pub mod trash;
pub mod view;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::subclass::prelude::ObjectSubclassIsExt;
use gtk4::{
    Box as GtkBox, Button, DropTarget, EventControllerKey, GestureClick, Label, ListItem, ListView,
    Orientation, PolicyType, ScrolledWindow, SearchEntry, SignalListItemFactory, SingleSelection,
    TreeExpander, TreeListModel, TreeListRow, Widget, gdk, gio, glib,
};
use libadwaita as adw;
use rustconn_core::Debouncer;
use rustconn_core::models::{Connection, SmartFolder};
use rustconn_core::search::DebouncedSearchEngine;
use rustconn_core::secret::lock_state::BackendLockState;
use uuid::Uuid;

use crate::i18n::{i18n, i18n_f};
use crate::sidebar_ui;
use crate::smart_folder_ui::SmartFoldersSidebar;

/// The ID of the virtual "Favorites" group shown at the top of the tree.
///
/// Not a real group: it has no `ConnectionGroup` behind it and its ID is this
/// literal rather than a UUID. Anything that resolves a group by parsing the ID
/// must account for it, and rows *inside* it are the same connections shown a
/// second time (their real place carries the star emblem instead).
pub const PINNED_GROUP_ID: &str = "__pinned__";

/// IDs of the selected connections and groups, each once, in list order.
///
/// Rows without a UUID id (the Trash row and what it holds) are skipped.
fn selected_ids(selection: &SelectionModelWrapper) -> Vec<Uuid> {
    let positions = selection.get_selected_positions();

    let mut ids = Vec::new();
    for pos in positions {
        if let Some(model) = selection.model()
            && let Some(item) = model.item(pos)
        {
            // Handle TreeListRow wrapping
            let conn_item = if let Some(row) = item.downcast_ref::<TreeListRow>() {
                row.item().and_downcast::<ConnectionItem>()
            } else {
                item.downcast::<ConnectionItem>().ok()
            };

            // A pinned connection has two rows (Favorites and its own group),
            // so the same id can be selected twice; every caller wants it once.
            if let Some(conn_item) = conn_item
                && let Ok(uuid) = Uuid::parse_str(&conn_item.id())
                && !ids.contains(&uuid)
            {
                ids.push(uuid);
            }
        }
    }
    ids
}

/// The bulk actions bar's count line. One msgid for every count, so no plural
/// forms are needed in the catalogues.
fn selected_count_text(count: usize) -> String {
    i18n_f("Selected: {}", &[&count.to_string()])
}

/// Sidebar widget for connection tree display
pub struct ConnectionSidebar {
    container: GtkBox,
    search_entry: SearchEntry,
    /// Search bar wrapping the search row (collapses behind the header toggle).
    search_bar: gtk4::SearchBar,
    list_view: ListView,
    /// Store for connection data - will be populated from `ConnectionManager`
    store: gio::ListStore,
    /// Tree list model for hierarchical display
    tree_model: TreeListModel,
    /// Selection model - switches between Single and Multi
    selection_model: Rc<RefCell<SelectionModelWrapper>>,
    /// Bulk actions revealer (animated show/hide in group ops mode)
    bulk_actions_revealer: gtk4::Revealer,
    /// "N selected" line of the bulk actions bar
    selection_counter: Label,
    /// Current mode
    group_ops_mode: Rc<RefCell<bool>>,

    /// Search history
    search_history: Rc<RefCell<Vec<String>>>,
    /// Saved searches section of the Filter popover
    saved_searches: saved_searches::SavedSearchesSection,
    /// Search history popover
    #[expect(dead_code, reason = "Kept alive for GTK widget lifecycle")]
    history_popover: gtk4::Popover,
    /// Drop indicator for drag-and-drop visual feedback
    drop_indicator: Rc<DropIndicator>,
    /// Scrolled window containing the list view
    scrolled_window: ScrolledWindow,
    /// Map of connection IDs to their session status info
    /// Tracks status and active session count for proper multi-session handling
    connection_statuses: Rc<RefCell<std::collections::HashMap<String, SessionStatusInfo>>>,
    /// Row decorations kept across tree rebuilds, keyed by connection ID.
    ///
    /// The counterpart of [`Self::connection_statuses`] for the recording dot,
    /// the external-viewer emblem and the split marker — see [`RowIndicators`]
    /// for why they need to be readable back.
    row_indicators: Rc<RefCell<std::collections::HashMap<String, RowIndicators>>>,
    /// Debouncer for rate-limiting search operations (100ms delay)
    search_debouncer: Rc<Debouncer>,
    /// Cached search engine with result caching for search-as-you-type performance
    search_engine: Rc<DebouncedSearchEngine>,
    /// Spinner widget to show search is pending during debounce
    search_spinner: crate::spinner::Spinner,
    /// Pending search query during debounce period
    pending_search_query: Rc<RefCell<Option<String>>>,
    /// Saved tree state before search (for restoration when search is cleared)
    pre_search_state: Rc<RefCell<Option<TreeState>>>,
    /// KeePass button for showing integration status
    keepass_button: Button,
    /// Callback to check if a connection has an active recording session
    /// Takes a connection ID string and returns true if recording is active
    recording_checker: Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>>,
    /// Callback to check whether a connection has MORE THAN ONE live session.
    /// Takes a connection ID string and returns true when ≥2 sessions are
    /// open for it, so the per-session sidebar controls (Disconnect / Move to
    /// Own Tab / Move to New Window) can be hidden as ambiguous (issue #374).
    multi_session_checker: Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>>,
    /// Smart Folders sidebar section (dynamic tag-based grouping)
    smart_folders_sidebar: SmartFoldersSidebar,
    /// Revealer for Smart Folders section (toggled via toolbar button)
    smart_folders_revealer: gtk4::Revealer,
    /// Toolbar view containing the connection tree (for vexpand toggling)
    toolbar_view: adw::ToolbarView,
}

/// Whether a bare Left/Right arrow expands (else collapses / goes to the
/// parent) in the connection tree (issue #380). The tree nests toward the
/// reading direction's end, so in RTL the keys swap.
const fn arrow_expands(right_key: bool, rtl: bool) -> bool {
    right_key != rtl
}

impl ConnectionSidebar {
    /// Creates a new connection sidebar
    #[must_use]
    pub fn new() -> Self {
        let container = GtkBox::new(Orientation::Vertical, 0);
        // Minimum sidebar width — one constant shared with the OverlaySplitView
        // minimum (window/mod.rs) and the Settings spin row (ui_tab.rs).
        container.set_width_request(rustconn_core::config::SIDEBAR_WIDTH_MIN);
        container.add_css_class("sidebar");

        // Search box with entry and help button
        // Reduced spacing per GNOME HIG (6px between related elements)
        let search_box = GtkBox::new(Orientation::Horizontal, 4);
        search_box.add_css_class("sidebar-search-row");
        search_box.set_margin_start(6);
        search_box.set_margin_end(6);
        search_box.set_margin_top(6);
        search_box.set_margin_bottom(6);
        // No custom background class — let libadwaita handle
        // @sidebar_bg_color for proper light/dark theme support

        // Search entry
        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some(&i18n("Search… (? for help)")));
        search_entry.set_hexpand(true);
        // Accessibility: set label for screen readers
        search_entry.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Search connections",
        ))]);
        search_box.append(&search_entry);

        // Search pending spinner (hidden by default)
        let search_spinner = {
            let s = crate::spinner::new();
            s.set_visible(false);
            s.set_tooltip_text(Some(&i18n("Search pending…")));
            s
        };
        search_box.append(&search_spinner);

        // Search syntax help popover. There is no standalone help button in the
        // search box any more (GNOME HIG §4: a lone "?" icon next to the search
        // field was the inconsistent help affordance the review flagged). The
        // popover is kept — it is parented on the search entry and shown when the
        // user types a bare "?" (handled in connect_search_changed below), the
        // power-user path documented inside the popover itself. "Keyboard
        // Shortcuts…" and "About RustConn" already live in the primary menu,
        // which is where GNOME apps surface help.
        let help_popover = search::create_search_help_popover();
        help_popover.set_parent(&search_entry);

        // Active protocol filters state
        let active_protocol_filters = Rc::new(RefCell::new(HashSet::new()));

        // Create programmatic flag for preventing recursive updates
        let programmatic_flag = Rc::new(RefCell::new(false));

        // Single "Filter" menu button (HIG §2a) replacing the former row of 9
        // permanent protocol pill buttons. Its popover holds one GtkCheckButton
        // per protocol; toggling a checkbox drives the SAME filtering mechanism
        // (`search::update_search_with_filters`) the old pills used.
        let (protocol_filter_menu, protocol_filter_checks, saved_searches) =
            Self::create_protocol_filter_menu(
                &search_entry,
                &active_protocol_filters,
                &programmatic_flag,
            );
        search_box.append(&protocol_filter_menu);

        // Sidebar as a proper panel: an AdwToolbarView whose TOP BAR is the
        // sidebar headerbar and whose content is the search box + connection
        // list (GNOME HIG §7c, like Files/Settings). This gives the header its
        // real panel top-bar styling and background and makes the panel read as
        // a distinct, divided panel beside the content, instead of a plain box
        // with a header appended into it. `container` (class `sidebar`) stays
        // the returned widget; the toolbar view is its single child.
        let (sidebar_header, search_toggle) = sidebar_ui::create_sidebar_header();
        let sidebar_toolbar = adw::ToolbarView::new();
        sidebar_toolbar.add_top_bar(&sidebar_header);
        sidebar_toolbar.set_top_bar_style(adw::ToolbarStyle::Flat);
        sidebar_toolbar.set_vexpand(true);
        // All sidebar body widgets go into this content box (the toolbar view's
        // content), not straight into `container`.
        let sidebar_body = GtkBox::new(Orientation::Vertical, 0);
        sidebar_toolbar.set_content(Some(&sidebar_body));
        container.append(&sidebar_toolbar);

        // Wrap the search box in a GtkSearchBar so it collapses behind the
        // header's search toggle (Nautilus/Settings pattern). The toggle's
        // `active` is two-way bound to the bar's `search-mode-enabled`, so the
        // row reveals/hides from the icon, Ctrl+F, or type-to-search (the key
        // capture widget is set to the list view once it exists, below).
        let search_bar = gtk4::SearchBar::new();
        search_bar.set_child(Some(&search_box));
        search_bar.connect_entry(&search_entry);
        search_toggle
            .bind_property("active", &search_bar, "search-mode-enabled")
            .bidirectional()
            .sync_create()
            .build();
        sidebar_body.append(&search_bar);

        // Separator between search box and connection list
        let separator = gtk4::Separator::new(Orientation::Horizontal);
        separator.add_css_class("spacer");
        sidebar_body.append(&separator);

        // Create search history storage and popover
        let search_history: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let history_popover = search::create_history_popover(&search_entry, search_history.clone());
        history_popover.set_parent(&search_entry);

        // Show help popover when user types '?' and handle filter clearing
        let help_popover_for_key = help_popover.clone();
        let active_filters_for_clear = active_protocol_filters.clone();
        let checks_for_clear = protocol_filter_checks.clone();
        let filter_menu_for_clear = protocol_filter_menu.downgrade();
        let programmatic_flag_for_search = programmatic_flag.clone();
        search_entry.connect_search_changed(move |entry| {
            let text = entry.text();

            // Skip if this is a programmatic update
            if *programmatic_flag_for_search.borrow() {
                return;
            }

            // Handle help popover
            if text.as_str() == "?" {
                *programmatic_flag_for_search.borrow_mut() = true;
                entry.set_text("");
                *programmatic_flag_for_search.borrow_mut() = false;
                help_popover_for_key.popup();
                return;
            }

            // Clear the protocol checkboxes whenever the query is emptied — by
            // the user, or by the search bar clearing its entry as it closes —
            // so the boxes, the Filter button and the list never disagree.
            if text.is_empty()
                && let Ok(mut filters) = active_filters_for_clear.try_borrow_mut()
                && !filters.is_empty()
            {
                filters.clear();
                drop(filters);
                if let Some(menu) = filter_menu_for_clear.upgrade() {
                    Self::sync_filter_indicator(&menu, false);
                }

                // Uncheck every protocol checkbox. Guard with the programmatic
                // flag so each `set_active(false)` does not re-enter the toggled
                // handler and re-touch the (now empty) filter set / search entry.
                *programmatic_flag_for_search.borrow_mut() = true;
                for check in checks_for_clear.borrow().values() {
                    check.set_active(false);
                }
                *programmatic_flag_for_search.borrow_mut() = false;
            }
        });

        // Show history dropdown when search entry is focused and empty
        let history_popover_for_focus = history_popover.clone();
        let search_history_for_focus = search_history.clone();
        search_entry.connect_has_focus_notify(move |entry| {
            if entry.has_focus() && entry.text().is_empty() {
                let history = search_history_for_focus.borrow();
                if !history.is_empty() {
                    history_popover_for_focus.popup();
                }
            }
        });

        // Setup search entry key handler for operator hints and history navigation
        let search_entry_clone = search_entry.clone();
        let search_history_clone = search_history.clone();
        let history_popover_clone = history_popover.clone();
        search::setup_search_entry_hints(
            &search_entry,
            &search_entry_clone,
            &history_popover_clone,
            &search_history_clone,
        );

        // Create bulk actions toolbar wrapped in Revealer (hidden by default)
        let (bulk_actions_bar, selection_counter) = sidebar_ui::create_bulk_actions_bar();
        let bulk_actions_revealer = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::SlideDown)
            .transition_duration(200)
            .reveal_child(false)
            .child(&bulk_actions_bar)
            .build();
        sidebar_body.append(&bulk_actions_revealer);

        // Create the list store for connection items
        let store = gio::ListStore::new::<ConnectionItem>();

        // Create tree list model for hierarchical display
        // autoexpand=false so we can control which groups are expanded via saved state
        let tree_model = TreeListModel::new(store.clone(), false, false, |item| {
            item.downcast_ref::<ConnectionItem>()
                .and_then(ConnectionItem::children)
        });

        // Create selection model (starts in single selection mode)
        let selection_wrapper = SelectionModelWrapper::new_single(tree_model.clone());
        let selection_model = Rc::new(RefCell::new(selection_wrapper));

        // Create the factory for list items
        let factory = SignalListItemFactory::new();
        let group_ops_mode = Rc::new(RefCell::new(false));
        let group_ops_mode_clone = group_ops_mode.clone();

        // Map to store signal handlers: ListItem -> property-notify handlers
        // (status + is-recording), disconnected on unbind
        let signal_handlers: Rc<
            RefCell<std::collections::HashMap<ListItem, Vec<glib::SignalHandlerId>>>,
        > = Rc::new(RefCell::new(std::collections::HashMap::new()));
        let signal_handlers_bind = signal_handlers.clone();
        let signal_handlers_unbind = signal_handlers.clone();

        let search_entry_bind = search_entry.clone();
        let recording_checker: Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>> =
            Rc::new(RefCell::new(None));
        let multi_session_checker: Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>> =
            Rc::new(RefCell::new(None));
        let recording_checker_clone = recording_checker.clone();
        let multi_session_checker_clone = multi_session_checker.clone();
        factory.connect_setup(move |factory, obj| {
            if let Some(list_item) = obj.downcast_ref::<ListItem>() {
                view::setup_list_item(
                    factory,
                    list_item,
                    *group_ops_mode_clone.borrow(),
                    recording_checker_clone.clone(),
                    multi_session_checker_clone.clone(),
                );
            }
        });
        factory.connect_bind(move |factory, obj| {
            if let Some(list_item) = obj.downcast_ref::<ListItem>() {
                view::bind_list_item(
                    factory,
                    list_item,
                    &signal_handlers_bind,
                    &search_entry_bind.text(),
                );
            }
        });
        factory.connect_unbind(move |factory, obj| {
            if let Some(list_item) = obj.downcast_ref::<ListItem>() {
                view::unbind_list_item(factory, list_item, &signal_handlers_unbind);
            }
        });

        // Create the list view with single selection initially
        let list_view = {
            let sel = selection_model.borrow();
            match &*sel {
                SelectionModelWrapper::Single(s) => ListView::new(Some(s.clone()), Some(factory)),
                SelectionModelWrapper::Multi(m) => ListView::new(Some(m.clone()), Some(factory)),
            }
        };
        list_view.add_css_class("navigation-sidebar");

        // Type-to-search: a keystroke on the connection list reveals the search
        // bar and routes into the entry (Nautilus/Settings behaviour).
        search_bar.set_key_capture_widget(Some(&list_view));

        // Set accessibility properties
        list_view.update_property(&[gtk4::accessible::Property::Label(&i18n("Connection list"))]);
        list_view.set_focusable(true);
        list_view.set_can_focus(true);

        // Set up keyboard navigation
        let selection_model_clone = selection_model.clone();
        let list_view_weak = list_view.downgrade();
        let recording_checker_for_keys = recording_checker.clone();
        let multi_session_for_keys = multi_session_checker.clone();
        let key_controller = EventControllerKey::new();
        key_controller.connect_key_pressed(move |_controller, key, _code, modifier| {
            // Use is_multi() to check if we're in multi-selection mode
            let is_multi_mode = selection_model_clone.borrow().is_multi();
            let ctrl = modifier.contains(gdk::ModifierType::CONTROL_MASK);
            // Several rows selected: one-row commands do nothing rather than
            // act on an arbitrary row of the selection; Delete takes them all.
            let several = is_multi_mode
                && list_view_weak
                    .upgrade()
                    .and_then(|lv| lv.model())
                    .is_some_and(|m| view::has_multi_selection(&m));

            // Handle keyboard navigation
            // Shortcuts like Delete, Ctrl+E, Ctrl+D are scoped to the sidebar
            // so they don't intercept input in VTE terminals or embedded viewers.
            // See: https://github.com/totoshko88/RustConn/issues/4
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    // Let the event reach the ListView so it emits `activate`,
                    // which is what actually opens the selected connection.
                    // Returning `Stop` here swallowed the key and made Enter a
                    // no-op — the fix claimed in the 0.18.5 notes was never
                    // applied to this handler.
                    glib::Propagation::Proceed
                }
                gdk::Key::Delete => {
                    // Delete selected connection/group, or the whole selection
                    if let Some(lv) = list_view_weak.upgrade() {
                        let action = if several {
                            "win.delete-selected"
                        } else {
                            "win.delete-connection"
                        };
                        let _ = lv.activate_action(action, None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::F2 | gdk::Key::e | gdk::Key::E | gdk::Key::d | gdk::Key::D
                    if several && (ctrl || key == gdk::Key::F2) =>
                {
                    glib::Propagation::Stop
                }
                gdk::Key::F2 => {
                    // F2: Rename selected connection/group
                    if let Some(lv) = list_view_weak.upgrade() {
                        let _ = lv.activate_action("win.rename-item", None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::e | gdk::Key::E if ctrl => {
                    // Ctrl+E: Edit selected connection
                    if let Some(lv) = list_view_weak.upgrade() {
                        let _ = lv.activate_action("win.edit-connection", None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::d | gdk::Key::D if ctrl => {
                    // Ctrl+D: Duplicate selected connection
                    if let Some(lv) = list_view_weak.upgrade() {
                        let _ = lv.activate_action("win.duplicate-connection", None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::c | gdk::Key::C if ctrl => {
                    // Ctrl+C: Copy selected connection
                    if let Some(lv) = list_view_weak.upgrade() {
                        let _ = lv.activate_action("win.copy-connection", None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::v | gdk::Key::V if ctrl => {
                    // Ctrl+V: Paste connection
                    if let Some(lv) = list_view_weak.upgrade() {
                        let _ = lv.activate_action("win.paste-connection", None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::m | gdk::Key::M if ctrl => {
                    // Ctrl+M: Move to group
                    if let Some(lv) = list_view_weak.upgrade() {
                        let _ = lv.activate_action("win.move-to-group", None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::a | gdk::Key::A if ctrl && is_multi_mode => {
                    // Ctrl+A: Select all in multi-selection mode
                    selection_model_clone.borrow().select_all();
                    glib::Propagation::Stop
                }
                gdk::Key::Escape if is_multi_mode => {
                    // Escape leaves the selection mode; the toggle action also
                    // swaps the model back, which drops the selection.
                    if let Some(lv) = list_view_weak.upgrade() {
                        let _ = lv.activate_action("win.group-operations", None);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::Menu => {
                    // Menu key: open the context menu for the selected row.
                    // Keyboard fallback for environments where right-click
                    // on nested rows is unreliable (#157).
                    if let Some(lv) = list_view_weak.upgrade() {
                        Self::show_context_menu_for_selected_row(
                            &lv,
                            &recording_checker_for_keys,
                            &multi_session_for_keys,
                        );
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::F10 if modifier.contains(gdk::ModifierType::SHIFT_MASK) => {
                    // Shift+F10: same as the Menu key (GNOME HIG)
                    if let Some(lv) = list_view_weak.upgrade() {
                        Self::show_context_menu_for_selected_row(
                            &lv,
                            &recording_checker_for_keys,
                            &multi_session_for_keys,
                        );
                    }
                    glib::Propagation::Stop
                }
                key @ (gdk::Key::Right
                | gdk::Key::KP_Right
                | gdk::Key::Left
                | gdk::Key::KP_Left)
                    if !ctrl =>
                {
                    // Bare Left/Right expand and collapse groups (issue #380).
                    // In RTL the tree nests toward the left, so the keys swap.
                    let Some(lv) = list_view_weak.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    let right = matches!(key, gdk::Key::Right | gdk::Key::KP_Right);
                    let rtl = lv.direction() == gtk4::TextDirection::Rtl;
                    if arrow_expands(right, rtl) {
                        Self::expand_focused_group(&lv)
                    } else {
                        Self::collapse_or_go_to_parent(&lv)
                    }
                }
                _ => glib::Propagation::Proceed,
            }
        });
        list_view.add_controller(key_controller);

        // Fallback right-click handler on the ListView itself (#157).
        // In the normal case the per-row CAPTURE gesture on each TreeExpander
        // (view.rs) fires first and claims the press, which cancels this one.
        // On some environments (reported on KDE Plasma) right-clicks on rows
        // nested deeper than the root level never reach the per-row gesture;
        // this fallback resolves the row from the click coordinates via
        // pick() instead of relying on per-row event dispatch, so it works
        // at any nesting depth.
        let recording_for_fallback = recording_checker.clone();
        let multi_session_for_fallback = multi_session_checker.clone();
        let row_menu_fallback = GestureClick::new();
        row_menu_fallback.set_button(gdk::BUTTON_SECONDARY);
        row_menu_fallback.connect_pressed(move |gesture, _n_press, x, y| {
            let Some(widget) = gesture.widget() else {
                return;
            };
            let Some(lv) = widget.downcast_ref::<ListView>() else {
                return;
            };
            if Self::show_row_context_menu_at(
                lv,
                x,
                y,
                &recording_for_fallback,
                &multi_session_for_fallback,
            ) {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            }
        });
        list_view.add_controller(row_menu_fallback);

        // Touch: long-press opens the same context menu (GNOME HIG —
        // touch screens have no right-click). touch-only so mouse
        // long-presses keep their default behavior.
        let recording_for_long_press = recording_checker.clone();
        let multi_session_for_long_press = multi_session_checker.clone();
        let row_menu_long_press = gtk4::GestureLongPress::new();
        row_menu_long_press.set_touch_only(true);
        row_menu_long_press.connect_pressed(move |gesture, x, y| {
            let Some(widget) = gesture.widget() else {
                return;
            };
            let Some(lv) = widget.downcast_ref::<ListView>() else {
                return;
            };
            if Self::show_row_context_menu_at(
                lv,
                x,
                y,
                &recording_for_long_press,
                &multi_session_for_long_press,
            ) {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            }
        });
        list_view.add_controller(row_menu_long_press);

        // Create drop indicator for drag-and-drop visual feedback
        let drop_indicator = Rc::new(DropIndicator::new());

        // Create an overlay to position the drop indicator over the list
        let overlay = gtk4::Overlay::new();

        // Wrap in scrolled window
        let scrolled_window = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&list_view)
            .build();

        // Add right-click handler for empty space context menu.
        // Use BUBBLE phase (default) so item-level gestures (CAPTURE) fire first.
        // Check that no list row exists at the click coordinates — otherwise
        // this gesture races with the per-item gesture on some Wayland compositors
        // and closes the item context menu immediately after it opens (#168).
        let list_view_for_empty = list_view.clone();
        let empty_space_gesture = GestureClick::new();
        empty_space_gesture.set_button(gdk::BUTTON_SECONDARY);
        empty_space_gesture.connect_pressed(move |gesture, _n_press, x, y| {
            // Translate coordinates from ScrolledWindow to ListView
            // to check whether the click landed on an actual row.
            if let Some(sw) = gesture.widget() {
                let point = gtk4::graphene::Point::new(x as f32, y as f32);
                let (lv_x, lv_y) = sw
                    .compute_point(&list_view_for_empty, &point)
                    .map(|p| (f64::from(p.x()), f64::from(p.y())))
                    .unwrap_or((-1.0, -1.0));
                // If pick() finds a widget that is a descendant of a TreeExpander
                // (i.e. an actual row) → the click is on a list item, not on
                // empty space.  Let the per-item gesture handle it.
                if lv_x >= 0.0
                    && lv_y >= 0.0
                    && let Some(picked) =
                        list_view_for_empty.pick(lv_x, lv_y, gtk4::PickFlags::DEFAULT)
                {
                    // Walk up from picked widget to see if it belongs to a row
                    let has_row_ancestor = picked.ancestor(TreeExpander::static_type()).is_some()
                        || picked.downcast_ref::<TreeExpander>().is_some();
                    if has_row_ancestor {
                        return;
                    }
                }
                sidebar_ui::show_empty_space_context_menu(&sw, x, y);
            }
        });
        scrolled_window.add_controller(empty_space_gesture);

        // Dismiss the active context menu on any left-click in the sidebar.
        // Because the context menu popover uses autohide=false (to avoid the
        // double-click problem), we need to close it manually on left-click.
        let dismiss_gesture = GestureClick::new();
        dismiss_gesture.set_button(gdk::BUTTON_PRIMARY);
        dismiss_gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        dismiss_gesture.connect_pressed(move |_gesture, _n_press, _x, _y| {
            sidebar_ui::close_active_popover();
        });
        scrolled_window.add_controller(dismiss_gesture);

        overlay.set_child(Some(&scrolled_window));

        // Add drop indicator as overlay - it will be positioned via margin_top
        let indicator_widget = drop_indicator.widget();
        overlay.add_overlay(indicator_widget);
        // Don't let the overlay affect the size measurement
        overlay.set_measure_overlay(indicator_widget, false);
        // Ensure indicator is clipped to overlay bounds
        overlay.set_clip_overlay(indicator_widget, true);

        // Empty state: shown over the list when the tree has no rows, so an
        // empty sidebar (Welcome tab off or closed) or a search with no match
        // is not a blank panel. It does not take input, so the empty-space
        // context menu underneath keeps working.
        let empty_page = adw::StatusPage::new();
        empty_page.set_vexpand(true);
        empty_page.set_can_target(false);
        empty_page.set_visible(false);
        empty_page.add_css_class("compact");
        overlay.add_overlay(&empty_page);
        overlay.set_measure_overlay(&empty_page, false);
        {
            let update_empty = {
                let tree_model = tree_model.clone();
                let search_entry = search_entry.clone();
                let empty_page = empty_page.clone();
                move || {
                    use gtk4::prelude::ListModelExt;
                    if tree_model.n_items() > 0 {
                        empty_page.set_visible(false);
                    } else if search_entry.text().is_empty() {
                        empty_page.set_icon_name(Some("network-server-symbolic"));
                        empty_page.set_title(&i18n("No Connections Yet"));
                        empty_page.set_description(Some(&i18n(
                            "Add a connection or import existing ones.",
                        )));
                        empty_page.set_visible(true);
                    } else {
                        empty_page.set_icon_name(Some("system-search-symbolic"));
                        empty_page.set_title(&i18n("No results"));
                        empty_page.set_description(None);
                        empty_page.set_visible(true);
                    }
                }
            };
            let on_change = update_empty.clone();
            tree_model.connect_items_changed(move |_, _, _, _| on_change());
            search_entry.connect_search_changed(move |_| update_empty());
        }

        // Set up drop target on the list view for motion tracking
        let list_view_drop_target = DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);

        // Track motion during drag for visual feedback
        let drop_indicator_motion = drop_indicator.clone();
        let list_view_for_motion = list_view.clone();
        let tree_model_for_motion = tree_model.clone();
        list_view_drop_target.connect_motion(move |_target, x, y| {
            Self::update_drop_indicator(
                &drop_indicator_motion,
                &list_view_for_motion,
                &tree_model_for_motion,
                x,
                y,
            )
        });

        // Hide indicator when drag leaves
        let drop_indicator_leave = drop_indicator.clone();
        let list_view_for_leave = list_view.clone();
        list_view_drop_target.connect_leave(move |_target| {
            // Hide the line indicator. `hide()` also clears the row's
            // `drop-target-*` class, which is the whole of the highlight.
            drop_indicator_leave.hide();
            // Remove all drop-related CSS classes
            list_view_for_leave.remove_css_class("drop-active");
        });

        // Handle drop on the list view
        let drop_indicator_drop = drop_indicator.clone();
        list_view_drop_target.connect_drop(move |target, value, _x, _y| {
            // Parse drag data
            // Parse drag data
            let payload = match crate::sidebar::drag_drop::parse_drag_data(value) {
                Some(p) => p,
                None => return false,
            };

            let (item_type, item_id) = match &payload {
                crate::sidebar::drag_drop::DragPayload::Group(id) => ("group", id),
                crate::sidebar::drag_drop::DragPayload::Connection(id) => ("conn", id),
            };

            // Get target info from indicator state
            let position = match drop_indicator_drop.position() {
                Some(p) => p,
                None => return false,
            };

            let target_widget = match drop_indicator_drop.current_widget() {
                Some(w) => w,
                None => return false,
            };

            let target_item = match Self::get_item_from_widget(&target_widget) {
                Some(item) => item,
                None => return false,
            };

            let target_id = target_item.id();
            let target_is_group = target_item.is_group();

            // Don't allow dropping on self
            if *item_id == target_id {
                return false;
            }

            // Encode drop position for proper handling
            let position_str = match position {
                DropPosition::Before => "before",
                DropPosition::After => "after",
                DropPosition::Into => "into",
            };

            // Activate the drag-drop action with the data
            // Format: "item_type:item_id:target_id:target_is_group:position"
            let action_data =
                format!("{item_type}:{item_id}:{target_id}:{target_is_group}:{position_str}");

            if let Some(widget) = target.widget() {
                // Hide drop indicator before processing the drop
                let _ = widget.activate_action("win.hide-drop-indicator", None);
                let _ =
                    widget.activate_action("win.drag-drop-item", Some(&action_data.to_variant()));
            }

            true
        });

        list_view.add_controller(list_view_drop_target);

        // Add bottom toolbar with secondary actions via ToolbarView
        // Use Flat style for transparent background (icons on transparent bg)
        let (bottom_toolbar, keepass_button) = sidebar_ui::create_sidebar_bottom_toolbar();
        let toolbar_view = adw::ToolbarView::new();
        // Content = connection list + smart-folders revealer in one vertical box,
        // so the bottom toolbar (the toolbar view's bottom bar) is ALWAYS pinned
        // to the very bottom of the sidebar and never moves when smart folders
        // open (GNOME HIG §8c: a bottom bar is stable; a revealed section grows
        // in the content area above it, not by pushing the toolbar up).
        let list_content = GtkBox::new(Orientation::Vertical, 0);
        list_content.append(&overlay);
        toolbar_view.set_content(Some(&list_content));
        toolbar_view.add_bottom_bar(&bottom_toolbar);
        toolbar_view.set_bottom_bar_style(adw::ToolbarStyle::Flat);
        toolbar_view.set_vexpand(true);
        sidebar_body.append(&toolbar_view);

        // Smart Folders section — wrapped in Revealer (hidden by default, toggled via toolbar)
        let smart_folders_sidebar = SmartFoldersSidebar::new();
        // Wrap smart folders in a ScrolledWindow so expanded folders can scroll
        let smart_folders_scrolled = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(smart_folders_sidebar.widget())
            .build();

        let smart_folders_revealer = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::SlideUp)
            .transition_duration(200)
            .reveal_child(false)
            .child(&smart_folders_scrolled)
            .build();
        // When revealed, smart folders expand to fill available sidebar space
        smart_folders_revealer.set_vexpand(false);
        // Inside the toolbar view's content (above the pinned bottom toolbar),
        // so opening it does not push the toolbar icons up (§8c).
        list_content.append(&smart_folders_revealer);

        // Create debouncer for search with 100ms delay
        let search_debouncer = Rc::new(Debouncer::for_search());

        // A GtkRevealer with a SlideUp/SlideDown transition animates only its
        // height, yet a *collapsed* revealer still reserves its child's WIDTH.
        // The filter and bulk-action bars are horizontal button rows (~300px
        // min width) that don't wrap without adw-1-7, so even while hidden they
        // pinned the sidebar minimum width to ~300px (root cause of #204). Drop
        // each revealer from layout entirely while fully collapsed, and restore
        // it the instant it starts revealing so the open/close animation stays.
        fn drop_when_collapsed(revealer: &gtk4::Revealer) {
            revealer.set_visible(revealer.reveals_child());
            revealer.connect_reveal_child_notify(|r| {
                if r.reveals_child() {
                    r.set_visible(true);
                }
            });
            revealer.connect_child_revealed_notify(|r| {
                if !r.is_child_revealed() {
                    r.set_visible(false);
                }
            });
        }
        drop_when_collapsed(&bulk_actions_revealer);
        drop_when_collapsed(&smart_folders_revealer);

        Self {
            container,
            search_entry,
            search_bar,
            list_view,
            store,
            tree_model,
            selection_model,
            bulk_actions_revealer,
            selection_counter,
            group_ops_mode,

            search_history,
            saved_searches,
            history_popover,
            drop_indicator,
            scrolled_window,
            connection_statuses: Rc::new(RefCell::new(std::collections::HashMap::new())),
            row_indicators: Rc::new(RefCell::new(std::collections::HashMap::new())),
            search_debouncer,
            search_engine: Rc::new(DebouncedSearchEngine::for_search()),
            search_spinner,
            pending_search_query: Rc::new(RefCell::new(None)),
            pre_search_state: Rc::new(RefCell::new(None)),
            keepass_button,
            recording_checker,
            multi_session_checker,
            smart_folders_sidebar,
            smart_folders_revealer,
            toolbar_view,
        }
    }

    /// The currently selected row as a [`TreeListRow`], if exactly one row is
    /// selected and the model yields a tree row at that position.
    ///
    /// Used by the Left/Right arrow handlers (issue #380). In multi-selection
    /// mode this returns the first selected position's row, so arrow
    /// expand/collapse acts on a single anchor rather than the whole selection.
    fn selected_tree_list_row(list_view: &ListView) -> Option<TreeListRow> {
        let model = list_view.model()?;
        let selected = model
            .downcast_ref::<SingleSelection>()
            .map(SingleSelection::selected)
            .filter(|p| *p != gtk4::INVALID_LIST_POSITION)
            .or_else(|| {
                // Multi-selection: act on the first selected position.
                let sel = model.selection();
                (sel.size() > 0).then(|| sel.nth(0))
            })?;
        model.item(selected).and_downcast::<TreeListRow>()
    }

    /// Whether a tree row wraps a group [`ConnectionItem`] (vs a leaf
    /// connection). Groups are the only rows that expand/collapse (issue #380).
    fn row_is_group(row: &TreeListRow) -> bool {
        row.item()
            .and_downcast::<ConnectionItem>()
            .is_some_and(|item| item.is_group())
    }

    /// The "expand" arrow key (issue #380): on a collapsed group it expands it.
    /// On a leaf or an already-expanded group it falls through so the ListView
    /// keeps its default focus behaviour. Multi-select acts on the single
    /// focused row only.
    fn expand_focused_group(lv: &ListView) -> glib::Propagation {
        if let Some(row) = Self::selected_tree_list_row(lv)
            && Self::row_is_group(&row)
            && !row.is_expanded()
        {
            row.set_expanded(true);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    }

    /// The "collapse" arrow key (issue #380): collapses an expanded group; on a
    /// collapsed group or a leaf it moves selection to the parent group — the
    /// behaviour users miss most. A top-level row has no parent, so it falls
    /// through.
    fn collapse_or_go_to_parent(lv: &ListView) -> glib::Propagation {
        if let Some(row) = Self::selected_tree_list_row(lv) {
            if Self::row_is_group(&row) && row.is_expanded() {
                row.set_expanded(false);
                return glib::Propagation::Stop;
            }
            if let Some(parent) = row.parent()
                && let Some(model) = lv.model()
                && let Some(pos) = crate::sidebar::view::position_of_row(&model, &parent)
            {
                crate::sidebar::view::select_single_position(&model, pos);
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    }

    /// Builds the single "Filter" menu button (GNOME HIG §2a) and its popover of
    /// per-protocol check buttons.
    ///
    /// Returns the [`gtk4::MenuButton`] (ready to append to the search box) and a
    /// map of protocol-name -> [`gtk4::CheckButton`] so callers can read and
    /// clear the checkbox states. Each checkbox's `toggled` handler inserts or
    /// removes its protocol key in `active_protocol_filters` and then re-applies
    /// the filter via [`search::update_search_with_filters`] — the exact same
    /// mechanism the former pill buttons used (including the SSH->MOSH nuance,
    /// which lives inside `update_search_with_filters`). The `programmatic_flag`
    /// is honoured so programmatic `set_active` calls (e.g. the clear paths) do
    /// not re-enter the handler.
    fn create_protocol_filter_menu(
        search_entry: &SearchEntry,
        active_protocol_filters: &Rc<RefCell<HashSet<String>>>,
        programmatic_flag: &Rc<RefCell<bool>>,
    ) -> (
        gtk4::MenuButton,
        Rc<RefCell<std::collections::HashMap<String, gtk4::CheckButton>>>,
        saved_searches::SavedSearchesSection,
    ) {
        // Protocol key paired with its translatable label. The key, lowercased,
        // becomes the `protocol:`/`protocols:` query (see
        // `update_search_with_filters`), so it must match the family part of
        // `window::types::get_protocol_string` — "kubernetes", "zerotrust" (which
        // the window filter matches against every "zerotrust:<provider>").
        let protocols: [(&str, String); 10] = [
            ("SSH", i18n("SSH")),
            ("RDP", i18n("RDP")),
            ("VNC", i18n("VNC")),
            ("SPICE", i18n("SPICE")),
            ("Telnet", i18n("Telnet")),
            ("WinRM", i18n("WinRM")),
            ("Serial", i18n("Serial")),
            ("ZeroTrust", i18n("ZeroTrust")),
            ("Kubernetes", i18n("Kubernetes")),
            ("Web", i18n("Web")),
        ];

        let list_box = GtkBox::new(Orientation::Vertical, 2);
        list_box.set_margin_start(12);
        list_box.set_margin_end(12);
        list_box.set_margin_top(12);
        list_box.set_margin_bottom(12);

        let checks: Rc<RefCell<std::collections::HashMap<String, gtk4::CheckButton>>> =
            Rc::new(RefCell::new(std::collections::HashMap::new()));

        let menu_button = gtk4::MenuButton::new();

        for (key, label) in protocols {
            let check = gtk4::CheckButton::with_label(&label);
            // Accessibility: built from the translated label, not the key.
            let accessible_label = crate::i18n::i18n_f("Filter by {} protocol", &[&label]);
            check.update_property(&[gtk4::accessible::Property::Label(&accessible_label)]);

            let proto = key.to_string();
            let filters = active_protocol_filters.clone();
            let entry = search_entry.clone();
            let flag = programmatic_flag.clone();
            // The check lives in the button's own popover: hold it weakly.
            let button_weak = menu_button.downgrade();
            check.connect_toggled(move |cb| {
                // Skip programmatic updates (e.g. the clear paths), which would
                // otherwise re-touch the filter set / search entry recursively.
                if *flag.borrow() {
                    return;
                }
                let Ok(mut set) = filters.try_borrow_mut() else {
                    return;
                };
                if cb.is_active() {
                    set.insert(proto.clone());
                } else {
                    set.remove(&proto);
                }
                let any_active = !set.is_empty();
                drop(set);
                if let Some(button) = button_weak.upgrade() {
                    Self::sync_filter_indicator(&button, any_active);
                }
                // Reuse the existing filter application (handles SSH->MOSH and
                // single/multi protocol query syntax).
                if let Ok(set) = filters.try_borrow() {
                    search::update_search_with_filters(&set, &entry, &flag);
                }
            });

            list_box.append(&check);
            checks.borrow_mut().insert(key.to_string(), check);
        }

        let popover = gtk4::Popover::new();
        let saved = saved_searches::SavedSearchesSection::new(search_entry, &popover);
        list_box.append(&gtk4::Separator::new(Orientation::Horizontal));
        list_box.append(saved.widget());
        popover.set_child(Some(&list_box));

        menu_button.set_icon_name(crate::icon_render::theme_icon_or(
            "funnel-symbolic",
            "view-list-bullet-symbolic",
        ));
        menu_button.add_css_class("flat");
        menu_button.set_popover(Some(&popover));
        menu_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Filter by protocol",
        ))]);
        Self::sync_filter_indicator(&menu_button, false);

        (menu_button, checks, saved)
    }

    /// Shows on the Filter button whether any protocol filter is on.
    ///
    /// Accent colour plus a tooltip, so the state is not carried by colour
    /// alone. The button's accessible label stays "Filter by protocol"; the
    /// checked boxes inside report their own state to a screen reader.
    fn sync_filter_indicator(menu_button: &gtk4::MenuButton, any_active: bool) {
        if any_active {
            menu_button.add_css_class("accent");
            menu_button.set_tooltip_text(Some(&i18n("Filter by protocol (filters active)")));
        } else {
            menu_button.remove_css_class("accent");
            menu_button.set_tooltip_text(Some(&i18n("Filter by protocol")));
        }
    }

    /// Returns the main widget for this sidebar
    #[must_use]
    pub const fn widget(&self) -> &GtkBox {
        &self.container
    }

    /// Returns the search entry widget
    #[must_use]
    pub const fn search_entry(&self) -> &SearchEntry {
        &self.search_entry
    }

    /// Reveals the search bar (if collapsed behind the header toggle) and
    /// focuses the entry. Used by the Ctrl+F action — grabbing focus on a
    /// hidden entry would not show the row, so enable search mode first.
    pub fn focus_search(&self) {
        self.search_bar.set_search_mode(true);
        self.search_entry.grab_focus();
    }

    /// Returns the search debouncer
    #[must_use]
    pub fn search_debouncer(&self) -> Rc<Debouncer> {
        Rc::clone(&self.search_debouncer)
    }

    /// Returns the cached search engine (debounced + result caching)
    #[must_use]
    pub fn search_engine(&self) -> &DebouncedSearchEngine {
        &self.search_engine
    }

    /// Invalidates cached search results.
    ///
    /// Call after connections are added, modified, or deleted so that
    /// the next search re-evaluates against fresh data.
    pub fn invalidate_search_cache(&self) {
        self.search_engine.invalidate_cache();
    }

    /// Sets the callback used to check if a connection has an active recording
    pub fn set_recording_checker<F: Fn(&str) -> bool + 'static>(&self, checker: F) {
        *self.recording_checker.borrow_mut() = Some(Box::new(checker));
    }

    /// Sets the callback used to check whether a connection has ≥2 live
    /// sessions, so the per-session controls can be hidden as ambiguous (#374).
    pub fn set_multi_session_checker<F: Fn(&str) -> bool + 'static>(&self, checker: F) {
        *self.multi_session_checker.borrow_mut() = Some(Box::new(checker));
    }

    /// Shows the search pending indicator
    pub fn show_search_pending(&self) {
        self.search_spinner.set_visible(true);
    }

    /// Hides the search pending indicator
    pub fn hide_search_pending(&self) {
        self.search_spinner.set_visible(false);
    }

    /// Sets the pending search query
    pub fn set_pending_search_query(&self, query: Option<String>) {
        *self.pending_search_query.borrow_mut() = query;
    }

    /// Gets the pending search query
    #[must_use]
    pub fn pending_search_query(&self) -> Option<String> {
        self.pending_search_query.borrow().clone()
    }

    /// Returns the list view widget
    #[must_use]
    pub const fn list_view(&self) -> &ListView {
        &self.list_view
    }

    /// Whether the virtual Trash row is currently expanded.
    #[must_use]
    pub fn trash_expanded(&self) -> bool {
        (0..self.tree_model.n_items()).any(|i| {
            self.tree_model
                .item(i)
                .and_downcast::<TreeListRow>()
                .is_some_and(|row| {
                    row.is_expanded()
                        && row
                            .item()
                            .and_downcast::<ConnectionItem>()
                            .is_some_and(|item| item.id() == trash::TRASH_GROUP_ID)
                })
        })
    }

    /// Replaces the virtual Trash row at the end of the tree.
    ///
    /// The row exists only while `entries` is non-empty, so emptying the trash or
    /// restoring its last item removes it. `expanded` re-opens it afterwards,
    /// because the new `ConnectionItem` starts collapsed.
    pub fn set_trash_row(&self, entries: &[trash::TrashEntry], expanded: bool) {
        for i in 0..self.store.n_items() {
            if self
                .store
                .item(i)
                .and_downcast::<ConnectionItem>()
                .is_some_and(|item| item.id() == trash::TRASH_GROUP_ID)
            {
                self.store.remove(i);
                break;
            }
        }
        if !trash::row_visible(entries) {
            return;
        }
        let trash_item =
            ConnectionItem::new_group_with_icon(trash::TRASH_GROUP_ID, &i18n("Trash"), "🗑");
        for entry in entries {
            let id = trash::trash_item_id(entry.kind, entry.id);
            let child = match entry.kind {
                trash::TrashKind::Group => {
                    ConnectionItem::new_group_with_icon(&id, &entry.name, "📁")
                }
                trash::TrashKind::Connection => ConnectionItem::new_connection_full_with_icon(
                    &id,
                    &entry.name,
                    &entry.protocol,
                    &entry.host,
                    "disconnected",
                    false,
                    "",
                ),
            };
            trash_item.add_child(&child);
        }
        self.store.append(&trash_item);
        if expanded {
            let tree_model = self.tree_model.clone();
            glib::idle_add_local_once(move || {
                for i in 0..tree_model.n_items() {
                    if let Some(row) = tree_model.item(i).and_downcast::<TreeListRow>()
                        && row
                            .item()
                            .and_downcast::<ConnectionItem>()
                            .is_some_and(|item| item.id() == trash::TRASH_GROUP_ID)
                    {
                        row.set_expanded(true);
                        break;
                    }
                }
            });
        }
    }

    /// Returns the underlying store
    #[must_use]
    pub const fn store(&self) -> &gio::ListStore {
        &self.store
    }

    /// Returns the tree list model
    #[must_use]
    pub const fn tree_model(&self) -> &TreeListModel {
        &self.tree_model
    }

    /// Updates the status of a connection item
    ///
    /// This method updates the visual status in the sidebar tree.
    /// For proper session counting, use `increment_session_count` when opening
    /// a session and `decrement_session_count` when closing.
    pub fn update_connection_status(&self, id: &str, status: &str) {
        // Update the status in the map
        {
            let mut statuses = self.connection_statuses.borrow_mut();
            if let Some(info) = statuses.get_mut(id) {
                info.status = status.to_string();
            } else {
                statuses.insert(
                    id.to_string(),
                    SessionStatusInfo {
                        status: status.to_string(),
                        sessions: std::collections::HashSet::new(),
                    },
                );
            }
        }

        // Update the visual status in the tree
        Self::update_item_status_recursive(self.store.upcast_ref::<gio::ListModel>(), id, status);
    }

    /// Records `session` as open for connection `id` and sets status to connected
    ///
    /// Call this when a session for the connection is established. Idempotent:
    /// a second report for the same session (a reconnect in the same tab)
    /// does not count it twice.
    pub fn increment_session_count(&self, id: &str, session: Uuid) {
        let status = {
            let mut statuses = self.connection_statuses.borrow_mut();
            let info = statuses.entry(id.to_string()).or_default();
            info.sessions.insert(session);
            info.status = "connected".to_string();
            tracing::debug!(
                "[Sidebar] increment_session_count: id={}, session={}, count={}, status={}",
                id,
                session,
                info.sessions.len(),
                info.status
            );
            info.status.clone()
        };

        let updated = Self::update_item_status_recursive(
            self.store.upcast_ref::<gio::ListModel>(),
            id,
            &status,
        );
        if updated == 0 {
            tracing::warn!(
                "[Sidebar] increment_session_count: item not found in tree for id={}",
                id
            );
        }
    }

    /// Records `session` of connection `id` as ended
    ///
    /// Call this when a session closes or disconnects. Status is cleared (or
    /// set to failed) once no session of the connection remains. Idempotent:
    /// a session reported as ended twice is removed once, so a duplicate report
    /// cannot end a different session of the same connection.
    ///
    /// Returns the new status.
    pub fn decrement_session_count(&self, id: &str, session: Uuid, failed: bool) -> String {
        let status = {
            let mut statuses = self.connection_statuses.borrow_mut();
            if let Some(info) = statuses.get_mut(id) {
                let removed = info.sessions.remove(&session);
                tracing::debug!(
                    "[Sidebar] decrement_session_count: id={}, session={}, removed={}, remaining={}, failed={}",
                    id,
                    session,
                    removed,
                    info.sessions.len(),
                    failed,
                );
                if info.sessions.is_empty() {
                    if failed {
                        // Mark as failed when last session exits with error
                        info.status = "failed".to_string();
                        tracing::debug!(
                            "[Sidebar] decrement_session_count: marking failed for id={}",
                            id
                        );
                    } else {
                        // Clear status when no active sessions - status icons are only
                        // meaningful for open tabs
                        info.status = String::new();
                        tracing::debug!(
                            "[Sidebar] decrement_session_count: clearing status for id={}",
                            id
                        );
                    }
                }
                // If still has active sessions, keep "connected" status
                info.status.clone()
            } else {
                tracing::debug!(
                    "[Sidebar] decrement_session_count: id={} not found in statuses",
                    id
                );
                String::new()
            }
        };

        tracing::debug!(
            "[Sidebar] decrement_session_count: calling update_item_status_recursive for id={}, status='{}'",
            id,
            status
        );
        let updated = Self::update_item_status_recursive(
            self.store.upcast_ref::<gio::ListModel>(),
            id,
            &status,
        );
        tracing::debug!(
            "[Sidebar] decrement_session_count: updated {} row(s) for id={}",
            updated,
            id
        );
        status
    }

    /// Applies `update` to **every** row in the tree whose connection ID matches.
    ///
    /// Deliberately does not stop at the first match. A pinned connection is in
    /// the store twice — once under the virtual "Favorites" group, once in its
    /// real place — as two distinct `ConnectionItem`s that happen to share an ID,
    /// and each row binds to the `notify::` signals of *its own* object
    /// (`view.rs`), so setting a property on one cannot reach the other.
    /// Favorites is store index 0, so a walker that returned on the first hit
    /// only ever updated that copy: the row in the group or at the root kept no
    /// status icon, no recording dot, no external emblem and no split marker.
    ///
    /// The visible damage went past the icons. `view.rs` reads `item.status()`
    /// and `item.external_session()` from the row that was actually clicked, so
    /// right-clicking a pinned connection at its real place offered *Connect* for
    /// a session that was already open and hid *Stop Recording* while it was
    /// recording.
    ///
    /// Returns how many rows were updated; `0` means the ID is not in the tree.
    fn update_items_with_id(
        model: &gio::ListModel,
        id: &str,
        update: &impl Fn(&ConnectionItem),
    ) -> usize {
        let mut updated = 0;
        for i in 0..model.n_items() {
            let Some(item) = model.item(i).and_downcast::<ConnectionItem>() else {
                continue;
            };
            if item.id() == id {
                update(&item);
                updated += 1;
            }
            // Descend unconditionally: a group's ID is a group UUID and can
            // never equal a connection's, so there is nothing to skip, and the
            // second copy of a pinned row lives under a *different* parent.
            if item.is_group()
                && let Some(children) = item.children()
            {
                updated += Self::update_items_with_id(&children, id, update);
            }
        }
        updated
    }

    /// Sets the visual status on every row of a connection.
    fn update_item_status_recursive(model: &gio::ListModel, id: &str, status: &str) -> usize {
        Self::update_items_with_id(model, id, &|item| item.set_status(status))
    }

    /// Updates the recording indicator of a connection row.
    ///
    /// Sets the `is-recording` property on the matching `ConnectionItem`;
    /// the bound row reacts via `notify::is-recording` and shows/hides the
    /// red record icon (active session recording must be visible at a
    /// glance — it is privacy-sensitive).
    pub fn update_connection_recording(&self, id: &str, recording: bool) {
        self.row_indicators
            .borrow_mut()
            .entry(id.to_string())
            .or_default()
            .recording = recording;
        Self::update_items_with_id(self.store.upcast_ref::<gio::ListModel>(), id, &|item| {
            item.set_is_recording(recording);
        });
    }

    /// Shows or hides the external-viewer emblem of a connection row (issue #209).
    ///
    /// Sets the `external-session` property on the matching `ConnectionItem`;
    /// the bound row reacts via `notify::external-session` and shows/hides the
    /// `window-new-symbolic` emblem alongside the green connected icon. Called
    /// from the `ExternalSessionRegistry` callbacks: `true` on registration,
    /// `false` once the connection's external session count reaches zero.
    pub fn set_external_session(&self, id: &str, external: bool) {
        self.row_indicators
            .borrow_mut()
            .entry(id.to_string())
            .or_default()
            .external_session = external;
        Self::update_items_with_id(self.store.upcast_ref::<gio::ListModel>(), id, &|item| {
            item.set_external_session(external);
        });
    }

    /// Shows, recolors, or hides the split-membership marker of a row (R6.2).
    ///
    /// Maps `None` to `-1` (not in a split) and `Some(index)` to the split
    /// color palette index, then sets the `split-color` property on the
    /// matching `ConnectionItem`. The bound row reacts via `notify::split-color`
    /// and shows/hides a small filled-square marker tinted with the matching
    /// split pane color. Called when a session joins or leaves a split.
    pub fn set_split_color(&self, id: &str, color: Option<usize>) {
        // -1 = not in a split; otherwise the palette index. `try_from` guards
        // against a pathologically large index wrapping into a negative value.
        let value = match color {
            None => -1,
            Some(index) => i32::try_from(index).unwrap_or(i32::MAX),
        };
        self.row_indicators
            .borrow_mut()
            .entry(id.to_string())
            .or_default()
            .split_color = value;
        Self::update_items_with_id(self.store.upcast_ref::<gio::ListModel>(), id, &|item| {
            item.set_split_color(value);
        });
    }

    /// Gets the status of a connection item
    pub fn get_connection_status(&self, id: &str) -> Option<String> {
        self.connection_statuses
            .borrow()
            .get(id)
            .map(|info| info.status.clone())
    }

    /// Returns the row decorations recorded for a connection, if any.
    ///
    /// Read by `rebuild_sidebar_sorted` so a freshly built row starts with the
    /// recording dot, external-viewer emblem and split marker it had before the
    /// rebuild — the counterpart of [`Self::get_connection_status`].
    #[must_use]
    pub fn row_indicators(&self, id: &str) -> Option<RowIndicators> {
        self.row_indicators.borrow().get(id).copied()
    }

    /// Returns whether group operations mode is active
    #[must_use]
    pub fn is_group_operations_mode(&self) -> bool {
        *self.group_ops_mode.borrow()
    }

    /// Toggles group operations mode
    /// Switches between `SingleSelection` and `MultiSelection` models
    pub fn set_group_operations_mode(&self, enabled: bool) {
        // Update mode flag
        *self.group_ops_mode.borrow_mut() = enabled;

        // Show/hide bulk actions toolbar with animation
        self.bulk_actions_revealer.set_reveal_child(enabled);

        // Create new selection model
        let new_wrapper = if enabled {
            SelectionModelWrapper::new_multi(self.tree_model.clone())
        } else {
            SelectionModelWrapper::new_single(self.tree_model.clone())
        };

        // Update the list view with new selection model
        match &new_wrapper {
            SelectionModelWrapper::Single(s) => {
                self.list_view.set_model(Some(s));
            }
            SelectionModelWrapper::Multi(m) => {
                self.list_view.set_model(Some(m));
            }
        }

        // Keep the "N selected" line in step with the new model.
        if let SelectionModelWrapper::Multi(m) = &new_wrapper {
            let counter = self.selection_counter.clone();
            let wrapper = Rc::clone(&self.selection_model);
            m.connect_selection_changed(move |_, _, _| {
                if let Ok(selection) = wrapper.try_borrow() {
                    counter.set_text(&selected_count_text(selected_ids(&selection).len()));
                }
            });
        }

        // Store the new wrapper
        *self.selection_model.borrow_mut() = new_wrapper;
        self.selection_counter
            .set_text(&selected_count_text(self.get_selected_ids().len()));

        // Update CSS class for visual feedback
        if enabled {
            self.list_view.add_css_class("group-operations-mode");
        } else {
            self.list_view.remove_css_class("group-operations-mode");
        }
    }

    /// Gets all selected connection/group IDs
    #[must_use]
    pub fn get_selected_ids(&self) -> Vec<Uuid> {
        selected_ids(&self.selection_model.borrow())
    }

    /// Gets the first selected `ConnectionItem` (works in both single and multi-selection modes)
    #[must_use]
    pub fn get_selected_item(&self) -> Option<ConnectionItem> {
        let selection = self.selection_model.borrow();
        let positions = selection.get_selected_positions();

        if let Some(&pos) = positions.first()
            && let Some(model) = selection.model()
            && let Some(item) = model.item(pos)
        {
            // Handle TreeListRow wrapping
            return if let Some(row) = item.downcast_ref::<TreeListRow>() {
                row.item().and_downcast::<ConnectionItem>()
            } else {
                item.downcast::<ConnectionItem>().ok()
            };
        }
        None
    }

    /// Opens the connection the search results point at: the connection with
    /// `preferred_id` when the list still holds it, otherwise the first
    /// connection in the list.
    ///
    /// Called when Enter is pressed in the search entry, so a search can be
    /// finished from the keyboard without moving focus into the list. The
    /// caller passes the connection that was selected *before* it re-filtered
    /// the list, because rebuilding the store resets the selection to the first
    /// row. It goes through the list view's own `activate` signal, which is
    /// what a double-click or Enter on a row emits, so every route opens a
    /// connection the same way. Returns `false` when the list holds no
    /// connection.
    pub fn activate_search_result(&self, preferred_id: Option<&str>) -> bool {
        let rows: Vec<Option<String>> = {
            let selection = self.selection_model.borrow();
            let Some(model) = selection.model() else {
                return false;
            };
            (0..model.n_items())
                .map(|position| {
                    let item = model.item(position)?;
                    let conn_item = if let Some(row) = item.downcast_ref::<TreeListRow>() {
                        row.item().and_downcast::<ConnectionItem>()
                    } else {
                        item.downcast::<ConnectionItem>().ok()
                    };
                    conn_item.filter(|c| !c.is_group()).map(|c| c.id())
                })
                .collect()
        };

        let Some(position) = search::pick_search_result(&rows, preferred_id) else {
            tracing::debug!("search activation: no connection in the result list");
            return false;
        };
        self.list_view
            .scroll_to(position, gtk4::ListScrollFlags::SELECT, None);
        self.list_view.emit_by_name::<()>("activate", &[&position]);
        true
    }

    /// Resolves the row under (`x`, `y`) in `list_view` coordinates,
    /// selects it, and shows its context menu anchored at the pointer.
    ///
    /// Shared by the right-click fallback gesture and the touch
    /// long-press gesture (#157). Returns `true` when a row menu was
    /// shown; `false` when there is no row at the position (the caller
    /// lets the empty-space gesture on the `ScrolledWindow` handle it).
    fn show_row_context_menu_at(
        list_view: &ListView,
        x: f64,
        y: f64,
        recording_checker: &Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>>,
        multi_session_checker: &Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>>,
    ) -> bool {
        let activation = sidebar_ui::MenuActivation::PointerFallback;
        let Some(picked) = list_view.pick(x, y, gtk4::PickFlags::DEFAULT) else {
            return false;
        };
        let expander = if let Some(e) = picked.downcast_ref::<TreeExpander>() {
            Some(e.clone())
        } else {
            picked
                .ancestor(TreeExpander::static_type())
                .and_downcast::<TreeExpander>()
        };
        let Some(expander) = expander else {
            return false;
        };
        let Some(row) = expander.list_row() else {
            return false;
        };
        let Some(item) = row.item().and_downcast::<ConnectionItem>() else {
            return false;
        };

        // Select the row so context-menu actions target it
        if let Some(model) = list_view.model() {
            let row_obj: &glib::Object = row.upcast_ref();
            for i in 0..model.n_items() {
                if model.item(i).as_ref() == Some(row_obj) {
                    if view::select_for_context_menu(&model, i) {
                        let point = gtk4::graphene::Point::new(x as f32, y as f32);
                        let (ex, ey) = list_view
                            .compute_point(&expander, &point)
                            .map_or((16.0, 16.0), |p| (f64::from(p.x()), f64::from(p.y())));
                        sidebar_ui::show_multi_select_context_menu(&expander, ex, ey, activation);
                        return true;
                    }
                    break;
                }
            }
        }

        // Anchor the menu at the row, translating ListView → expander coords
        let point = gtk4::graphene::Point::new(x as f32, y as f32);
        let (ex, ey) = list_view
            .compute_point(&expander, &point)
            .map_or((16.0, 16.0), |p| (f64::from(p.x()), f64::from(p.y())));
        view::show_context_menu_for_connection_item(
            expander.upcast_ref(),
            ex,
            ey,
            &item,
            recording_checker,
            multi_session_checker,
            activation,
        );
        true
    }

    /// Shows the sidebar context menu for the currently selected row.
    ///
    /// Keyboard fallback for the Menu key / Shift+F10 (#157): the menu is
    /// anchored to the selected row's widget when it is realized, or to
    /// the list view itself when the row is scrolled out of view.
    fn show_context_menu_for_selected_row(
        list_view: &ListView,
        recording_checker: &Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>>,
        multi_session_checker: &Rc<RefCell<Option<Box<dyn Fn(&str) -> bool>>>>,
    ) {
        let Some(model) = list_view.model() else {
            return;
        };
        let selection = model.selection();
        if selection.is_empty() {
            return;
        }
        if view::has_multi_selection(&model) {
            sidebar_ui::show_multi_select_context_menu(
                list_view,
                16.0,
                16.0,
                sidebar_ui::MenuActivation::Keyboard,
            );
            return;
        }
        let pos = selection.nth(0);
        let Some(row) = model.item(pos).and_downcast::<TreeListRow>() else {
            return;
        };
        let Some(item) = row.item().and_downcast::<ConnectionItem>() else {
            return;
        };

        // Find the realized row widget to anchor the menu; fall back to
        // the list view's top-left corner if the row is not realized.
        let mut anchor_widget: Widget = list_view.clone().upcast();
        let mut anchor_y = 16.0;
        let mut child = list_view.first_child();
        while let Some(w) = child {
            if let Some(expander) = w.first_child().and_downcast::<TreeExpander>()
                && expander.list_row().as_ref() == Some(&row)
            {
                anchor_y = f64::from(expander.height()) / 2.0;
                anchor_widget = expander.upcast();
                break;
            }
            child = w.next_sibling();
        }

        view::show_context_menu_for_connection_item(
            &anchor_widget,
            16.0,
            anchor_y,
            &item,
            recording_checker,
            multi_session_checker,
            sidebar_ui::MenuActivation::Keyboard,
        );
    }

    /// Selects all visible items (only works in group operations mode)
    pub fn select_all(&self) {
        self.selection_model.borrow().select_all();
    }

    /// Clears all selections
    pub fn clear_selection(&self) {
        self.selection_model.borrow().clear_selection();
    }

    /// Updates the drop indicator position based on drag coordinates
    ///
    /// This method calculates whether the drop should be before, after, or into
    /// a target item based on the Y coordinate of the drag.
    /// Uses CSS classes on row widgets for precise visual feedback.
    fn update_drop_indicator(
        drop_indicator: &DropIndicator,
        list_view: &ListView,
        _tree_model: &TreeListModel,
        x: f64,
        y: f64,
    ) -> gdk::DragAction {
        // Try to find the widget at the current position using pick()
        // This gives us the exact widget under the cursor
        let picked_widget = list_view.pick(x, y, gtk4::PickFlags::DEFAULT);

        // Find the TreeExpander ancestor of the picked widget
        let row_widget = picked_widget.and_then(|w| {
            // Walk up the widget tree to find TreeExpander
            let mut current: Option<Widget> = Some(w);
            while let Some(widget) = current {
                if widget.type_().name() == "GtkTreeExpander" {
                    return Some(widget);
                }
                // Also check for the content box inside TreeExpander
                if let Some(parent) = widget.parent()
                    && parent.type_().name() == "GtkTreeExpander"
                {
                    return Some(parent);
                }
                current = widget.parent();
            }
            None
        });

        // If we couldn't find a row widget, hide the indicator
        let Some(row_widget) = row_widget else {
            drop_indicator.hide();
            return gdk::DragAction::empty();
        };

        // Favorites, Trash and its items, and the Favorites copy of a connection
        // take no drop: a copy would move the connection out of its real group
        // and the rest do nothing. Refuse it so no "into" highlight is shown.
        if Self::get_item_from_widget(&row_widget).is_some_and(|item| {
            let id = item.id();
            id == PINNED_GROUP_ID
                || id == trash::TRASH_GROUP_ID
                || trash::parse_trash_item_id(&id).is_some()
                || item.in_favorites()
        }) {
            drop_indicator.hide();
            return gdk::DragAction::empty();
        }

        // The row's real allocated height (not its preferred minimum): the pointer's
        // Y is measured in the row's own pixels, so the before/after/into bands below
        // are a fixed fraction of what is actually on screen — a short row keeps
        // short zones, a tall row keeps tall zones.
        let row_height = f64::from(row_widget.height().max(1));

        // Get the Y position relative to the row widget
        // Use compute_point for GTK4.12+ compatibility
        let point = gtk4::graphene::Point::new(x as f32, y as f32);
        let y_in_widget = list_view
            .compute_point(&row_widget, &point)
            .map(|p| f64::from(p.y()))
            .unwrap_or(y);

        // Determine drop position based on Y within the row. `drop_position` keeps
        // the zones symmetric over the whole row and covers the import-group and
        // group cases (see the unit tests for the 36/44/60 px bands).
        let is_group = Self::is_row_widget_group(&row_widget);
        let is_import_group = Self::get_item_from_widget(&row_widget)
            .is_some_and(|item| item.sync_mode() == "import");
        let position = drop_position(y_in_widget, row_height, is_group, is_import_group);

        // Update visual feedback using CSS classes
        drop_indicator.show(position);
        drop_indicator.set_current_widget(Some(row_widget), position);

        gdk::DragAction::MOVE
    }

    /// Checks if a row widget represents a group
    fn is_row_widget_group(row_widget: &Widget) -> bool {
        if let Some(item) = Self::get_item_from_widget(row_widget) {
            return item.is_group();
        }
        false
    }

    /// Helper to get ConnectionItem from a widget in the list view
    fn get_item_from_widget(widget: &Widget) -> Option<ConnectionItem> {
        // Walk up to find TreeExpander
        let mut current = Some(widget.clone());
        while let Some(w) = current {
            if let Some(expander) = w.downcast_ref::<TreeExpander>()
                && let Some(row) = expander.list_row()
            {
                return row.item().and_then(|i| i.downcast::<ConnectionItem>().ok());
            }
            current = w.parent();
        }
        None
    }

    /// Hides the drop indicator (called on drag end or leave)
    pub fn hide_drop_indicator(&self) {
        self.drop_indicator.hide();
    }

    /// Adds a query to search history
    pub fn add_to_search_history(&self, query: &str) {
        search::add_to_history(&self.search_history, query);
    }

    /// Loads search history from persisted settings
    ///
    /// Call this after creating the sidebar to restore previous search history.
    pub fn load_search_history(&self, history: &[String]) {
        let mut current = self.search_history.borrow_mut();
        current.clear();
        current.extend(history.iter().cloned());
        current.truncate(MAX_SEARCH_HISTORY);
    }

    /// Loads saved searches from persisted settings
    pub fn load_saved_searches(&self, items: &[rustconn_core::SavedSearch]) {
        self.saved_searches.set_items(items);
    }

    /// Registers the persistence callback; it gets the full list after each change
    pub fn connect_saved_searches_changed<F: Fn(&[rustconn_core::SavedSearch]) + 'static>(
        &self,
        f: F,
    ) {
        self.saved_searches.connect_changed(f);
    }

    /// Saves the current tree state before starting a search
    /// Call this when the user starts typing in the search box
    pub fn save_pre_search_state(&self) {
        // Only save if we don't already have a saved state (first search keystroke)
        if self.pre_search_state.borrow().is_none() {
            *self.pre_search_state.borrow_mut() = Some(self.save_state());
        }
    }

    /// Restores the tree state saved before search and clears the saved state
    /// Call this when the search box is cleared
    pub fn restore_pre_search_state(&self) {
        if let Some(state) = self.pre_search_state.borrow_mut().take() {
            self.restore_state(&state);
        }
    }

    /// Saves the current tree state for later restoration
    ///
    /// Captures expanded groups, scroll position, and selected item.
    /// Use this before refresh operations to preserve user's view.
    #[must_use]
    pub fn save_state(&self) -> TreeState {
        // Collect expanded groups (inverse of collapsed)
        let expanded_groups = self.get_expanded_groups();

        // Save scroll position from the scrolled window's vertical adjustment
        let adj = self.scrolled_window.vadjustment();
        let scroll_position = adj.value();

        // Save selected item ID
        let selected_id = self
            .get_selected_item()
            .and_then(|item| Uuid::parse_str(&item.id()).ok());

        TreeState {
            expanded_groups,
            scroll_position,
            selected_id,
        }
    }

    /// Restores tree state after a refresh operation
    ///
    /// Expands the previously expanded groups, restores scroll position,
    /// and re-selects the previously selected item.
    pub fn restore_state(&self, state: &TreeState) {
        // Restore expanded groups, scroll position, and selection in a single
        // deferred callback so that scroll restoration happens AFTER groups
        // have been fully expanded (which changes content height).
        let expanded_groups = state.expanded_groups.clone();
        let scroll_position = state.scroll_position;
        let selected_id = state.selected_id;
        let tree_model = self.tree_model.clone();
        let scrolled_window = self.scrolled_window.clone();
        let selection_model = self.selection_model.clone();

        glib::idle_add_local_once(move || {
            // 1. Expand groups first (synchronously within this callback)
            if !expanded_groups.is_empty() {
                Self::apply_expanded_state_recursive(&tree_model, &expanded_groups);
            }

            // 2. Restore selection
            if let Some(sel_id) = selected_id {
                let item_id_str = sel_id.to_string();
                let n_items = tree_model.n_items();
                for i in 0..n_items {
                    if let Some(row) = tree_model
                        .item(i)
                        .and_then(|o| o.downcast::<gtk4::TreeListRow>().ok())
                        && let Some(item) =
                            row.item().and_then(|o| o.downcast::<ConnectionItem>().ok())
                        && item.id() == item_id_str
                    {
                        let sel = selection_model.borrow();
                        match &*sel {
                            SelectionModelWrapper::Single(s) => {
                                s.set_selected(i);
                            }
                            SelectionModelWrapper::Multi(m) => {
                                m.unselect_all();
                                m.select_item(i, false);
                            }
                        }
                        break;
                    }
                }
            }

            // 3. Restore scroll position AFTER groups are expanded and layout is updated
            let scrolled_window_inner = scrolled_window.clone();
            glib::idle_add_local_once(move || {
                let adj = scrolled_window_inner.vadjustment();
                adj.set_value(scroll_position);
            });
        });
    }

    /// Gets the IDs of all expanded groups in the tree
    /// Returns a HashSet of group UUIDs that are currently expanded
    #[must_use]
    pub fn get_expanded_groups(&self) -> HashSet<Uuid> {
        let mut expanded = HashSet::new();
        let n_items = self.tree_model.n_items();

        for i in 0..n_items {
            if let Some(row) = self
                .tree_model
                .item(i)
                .and_then(|o| o.downcast::<TreeListRow>().ok())
                && let Some(item) = row.item().and_then(|o| o.downcast::<ConnectionItem>().ok())
            {
                // Include groups that are expanded
                if item.is_group()
                    && row.is_expanded()
                    && let Ok(id) = Uuid::parse_str(&item.id())
                {
                    expanded.insert(id);
                }
            }
        }

        expanded
    }

    /// Applies expanded state to groups after populating the sidebar
    /// Groups in the provided set will be expanded, others will remain collapsed
    /// This method handles nested groups by expanding from root to leaves
    pub fn apply_expanded_groups(&self, expanded: &HashSet<Uuid>) {
        if expanded.is_empty() {
            return;
        }

        let tree_model = self.tree_model.clone();
        let expanded = expanded.clone();

        // Use idle_add to ensure tree model is ready
        // We need multiple passes because expanding a group reveals its children
        glib::idle_add_local_once(move || {
            Self::apply_expanded_state_recursive(&tree_model, &expanded);
        });
    }

    /// Expands every requested group whose ancestors are all requested too
    ///
    /// One walk from the first row down. Expanding the row at `i` inserts its
    /// children at `i + 1`, so the next steps visit them, and every row that
    /// moved down is still ahead of the walk. The row count is read again at
    /// every step because it grows as groups open. The walk ends because `i`
    /// grows by one each step and the count is bounded: a row opens at most once
    /// and the item tree is finite, so there is no pass limit to tune. A group
    /// whose parent is not requested is never reached and stays hidden; a
    /// requested id that is not in the tree is ignored.
    fn apply_expanded_state_recursive(tree_model: &TreeListModel, expanded: &HashSet<Uuid>) {
        let mut i = 0;
        while i < tree_model.n_items() {
            if let Some(row) = tree_model
                .item(i)
                .and_then(|o| o.downcast::<TreeListRow>().ok())
                && row.is_expandable()
                && !row.is_expanded()
                && let Some(item) = row.item().and_then(|o| o.downcast::<ConnectionItem>().ok())
                && item.is_group()
                && let Ok(id) = Uuid::parse_str(&item.id())
                && expanded.contains(&id)
            {
                row.set_expanded(true);
            }
            i += 1;
        }
    }

    /// Selects an item by its UUID
    ///
    /// Searches through the tree model to find and select the item with the given ID.
    pub fn select_item_by_id(&self, item_id: Uuid) {
        let tree_model = self.tree_model.clone();
        let selection_model = self.selection_model.clone();
        let item_id_str = item_id.to_string();

        // Use idle_add to ensure tree model is ready
        glib::idle_add_local_once(move || {
            let n_items = tree_model.n_items();

            for i in 0..n_items {
                if let Some(row) = tree_model
                    .item(i)
                    .and_then(|o| o.downcast::<TreeListRow>().ok())
                    && let Some(item) = row.item().and_then(|o| o.downcast::<ConnectionItem>().ok())
                    && item.id() == item_id_str
                {
                    // Found the item, select it
                    let sel = selection_model.borrow();
                    match &*sel {
                        SelectionModelWrapper::Single(s) => {
                            s.set_selected(i);
                        }
                        SelectionModelWrapper::Multi(m) => {
                            m.unselect_all();
                            m.select_item(i, false);
                        }
                    }
                    return;
                }
            }
        });
    }

    /// Shows the lock state of the selected secret backend on the key button.
    ///
    /// The state is carried by the icon shape, the tooltip and the accessible
    /// label as well as by a standard libadwaita style class, so colour is never
    /// the only signal. `backend` is the display name of the backend.
    pub fn update_secret_state(&self, state: BackendLockState, backend: &str) {
        use BackendLockState as S;

        let (icon, class, text) = match state {
            S::Unlocked => (
                "dialog-password-symbolic",
                Some("success"),
                i18n_f(
                    "{}: unlocked. Click to open the password manager",
                    &[backend],
                ),
            ),
            S::Ready => (
                "dialog-password-symbolic",
                None,
                i18n_f("{}: ready. Click to open the password manager", &[backend]),
            ),
            S::Locked => (
                "changes-prevent-symbolic",
                Some("warning"),
                i18n_f("{} is locked. Click to unlock", &[backend]),
            ),
            S::Unlocking => (
                "content-loading-symbolic",
                Some("dim-label"),
                i18n_f("Unlocking {}…", &[backend]),
            ),
            S::NeedsSetup => (
                "dialog-warning-symbolic",
                Some("warning"),
                i18n_f("{} needs setup. Click to open Settings", &[backend]),
            ),
            S::Unavailable => (
                "dialog-error-symbolic",
                Some("error"),
                i18n_f("{} is unavailable. Click to open Settings", &[backend]),
            ),
            S::Checking => (
                "dialog-password-symbolic",
                Some("dim-label"),
                i18n_f("Checking {}…", &[backend]),
            ),
            S::Disabled => (
                "dialog-password-symbolic",
                Some("dim-label"),
                i18n("Password vault is turned off. Click to open Settings"),
            ),
        };

        for old in ["success", "warning", "error", "dim-label"] {
            self.keepass_button.remove_css_class(old);
        }
        if let Some(class) = class {
            self.keepass_button.add_css_class(class);
        }
        self.keepass_button.set_icon_name(icon);
        self.keepass_button.set_tooltip_text(Some(&text));
        self.keepass_button
            .update_property(&[gtk4::accessible::Property::Label(&text)]);
    }

    /// Refreshes the Smart Folders section with current data.
    ///
    /// Evaluates each smart folder's filters against the provided connections
    /// and updates the sidebar widget with match counts.
    pub fn refresh_smart_folders(&self, folders: &[SmartFolder], connections: &[Connection]) {
        self.smart_folders_sidebar.update(folders, connections);
    }

    /// Returns a reference to the Smart Folders sidebar widget for signal wiring.
    #[must_use]
    pub const fn smart_folders_sidebar(&self) -> &SmartFoldersSidebar {
        &self.smart_folders_sidebar
    }

    /// Sets the visibility of the Smart Folders section.
    ///
    /// When shown, smart folders expand to fill available sidebar height
    /// and the connection tree collapses (only bottom toolbar remains visible).
    /// When hidden, the tree is restored to full height.
    pub fn set_smart_folders_visible(&self, visible: bool) {
        self.smart_folders_revealer.set_reveal_child(visible);
        self.smart_folders_revealer.set_vexpand(visible);
        // Hide the connection tree AND drop its vexpand so the Overlay stops
        // reserving vertical space; otherwise the revealed Smart Folders section
        // only takes its minimum height and sticks to the top of the freed area
        // instead of filling it (the bug: folders bunched at the top, empty space
        // below). With the overlay collapsed, the revealer is the sole vexpand
        // child and grows to fill the sidebar; the bottom toolbar stays pinned.
        self.scrolled_window.set_vexpand(!visible);
        self.scrolled_window.set_visible(!visible);
        self.toolbar_view.set_vexpand(true);
    }

    /// Returns whether the Smart Folders section is currently visible.
    #[must_use]
    pub fn is_smart_folders_visible(&self) -> bool {
        self.smart_folders_revealer.reveals_child()
    }
}

impl Default for ConnectionSidebar {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Connection Item GObject wrapper
// ============================================================================

mod imp {
    use std::cell::RefCell;

    use glib::Properties;
    use glib::prelude::*;
    use glib::subclass::prelude::*;

    use super::{gio, glib};

    #[derive(Properties)]
    #[properties(wrapper_type = super::ConnectionItem)]
    pub struct ConnectionItem {
        #[property(get, set)]
        id: RefCell<String>,
        #[property(get, set)]
        name: RefCell<String>,
        #[property(get, set)]
        protocol: RefCell<String>,
        #[property(get, set)]
        is_group: RefCell<bool>,
        #[property(get, set)]
        host: RefCell<String>,
        #[property(get, set)]
        status: RefCell<String>,
        #[property(get, set)]
        is_pinned: RefCell<bool>,
        /// Whether this row is the copy shown inside the virtual Favorites
        /// group. Hides the star emblem there (every row in that group is a
        /// favorite), while `is_pinned` keeps the connection's real state so
        /// the context menu still offers **Remove from Favorites**.
        #[property(get, set)]
        in_favorites: RefCell<bool>,
        #[property(get, set)]
        icon: RefCell<String>,
        /// Cloud Sync mode for groups: "none", "master", or "import".
        #[property(get, set)]
        sync_mode: RefCell<String>,
        /// Cloud Sync error message (empty string = no error).
        #[property(get, set)]
        sync_error: RefCell<String>,
        /// Whether this group is a root group (parent_id is None).
        #[property(get, set)]
        is_root_group: RefCell<bool>,
        /// Whether this group has a dynamic folder configuration.
        #[property(get, set)]
        has_dynamic_folder: RefCell<bool>,
        /// Whether a session of this connection is currently being recorded.
        #[property(get, set)]
        is_recording: RefCell<bool>,
        /// Whether this connection has an active external-viewer session
        /// (issue #209). Drives the `window-new-symbolic` emblem shown
        /// alongside the connected status icon; visible while the external
        /// session count is greater than zero.
        #[property(get, set)]
        external_session: RefCell<bool>,
        /// Whether this connection can host a SOCKS tunnel for "Open Browser
        /// via Tunnel". Set from `rustconn_core::ssh_tunnel::supports_browser_tunnel`
        /// when the row is built, so the menu and the action share one predicate.
        #[property(get, set)]
        browser_tunnel: RefCell<bool>,
        /// Whether the connection has a Wake-on-LAN configuration (MAC
        /// address). Without one the menu has nothing to send, so the
        /// "Wake-on-LAN" item is left out.
        #[property(get, set)]
        wol_configured: RefCell<bool>,
        /// Split-pane color index, or `-1` when the connection is not part of
        /// a split (Phase 2, R6.2). Drives a small filled-square marker in the
        /// sidebar row tinted with the matching split pane color; the square
        /// shape keeps it distinguishable in grayscale, never color alone.
        #[property(get, set, default = -1)]
        split_color: RefCell<i32>,
        /// Connection description/notes (empty string = none); drives the
        /// notes badge in the sidebar row.
        #[property(get, set)]
        description: RefCell<String>,
        pub(super) children: RefCell<Option<gio::ListStore>>,
    }

    impl Default for ConnectionItem {
        fn default() -> Self {
            Self {
                id: RefCell::default(),
                name: RefCell::default(),
                protocol: RefCell::default(),
                is_group: RefCell::default(),
                host: RefCell::default(),
                status: RefCell::default(),
                is_pinned: RefCell::default(),
                in_favorites: RefCell::default(),
                icon: RefCell::default(),
                sync_mode: RefCell::default(),
                sync_error: RefCell::default(),
                is_root_group: RefCell::default(),
                has_dynamic_folder: RefCell::default(),
                is_recording: RefCell::default(),
                external_session: RefCell::default(),
                browser_tunnel: RefCell::default(),
                wol_configured: RefCell::default(),
                // -1 = not in a split; keep the stored default consistent with
                // the `split_color` ParamSpec default so a fresh row never
                // shows a (blue, index 0) split marker before joining a split.
                split_color: RefCell::new(-1),
                description: RefCell::default(),
                children: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConnectionItem {
        const NAME: &'static str = "RustConnConnectionItem";
        type Type = super::ConnectionItem;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ConnectionItem {}
}

glib::wrapper! {
    /// A GObject wrapper for connection/group items in the tree view
    pub struct ConnectionItem(ObjectSubclass<imp::ConnectionItem>);
}

impl ConnectionItem {
    /// Creates a new connection item
    #[must_use]
    pub fn new_connection(id: &str, name: &str, protocol: &str, host: &str) -> Self {
        glib::Object::builder()
            .property("id", id)
            .property("name", name)
            .property("protocol", protocol)
            .property("is-group", false)
            .property("host", host)
            .property("status", "disconnected")
            .property("is-pinned", false)
            .property("icon", "")
            .build()
    }

    /// Creates a new connection item with status
    #[must_use]
    pub fn new_connection_with_status(
        id: &str,
        name: &str,
        protocol: &str,
        host: &str,
        status: &str,
    ) -> Self {
        glib::Object::builder()
            .property("id", id)
            .property("name", name)
            .property("protocol", protocol)
            .property("is-group", false)
            .property("host", host)
            .property("status", status)
            .property("is-pinned", false)
            .property("icon", "")
            .build()
    }

    /// Creates a new connection item with status and pin state
    #[must_use]
    pub fn new_connection_full(
        id: &str,
        name: &str,
        protocol: &str,
        host: &str,
        status: &str,
        is_pinned: bool,
    ) -> Self {
        Self::new_connection_full_with_icon(id, name, protocol, host, status, is_pinned, "")
    }

    /// Creates a new connection item with status, pin state, and custom icon
    #[must_use]
    pub fn new_connection_full_with_icon(
        id: &str,
        name: &str,
        protocol: &str,
        host: &str,
        status: &str,
        is_pinned: bool,
        icon: &str,
    ) -> Self {
        glib::Object::builder()
            .property("id", id)
            .property("name", name)
            .property("protocol", protocol)
            .property("is-group", false)
            .property("host", host)
            .property("status", status)
            .property("is-pinned", is_pinned)
            .property("icon", icon)
            .build()
    }

    /// Creates a new group item
    #[must_use]
    pub fn new_group(id: &str, name: &str) -> Self {
        Self::new_group_with_icon(id, name, "")
    }

    /// Creates a new group item with a custom icon
    #[must_use]
    pub fn new_group_with_icon(id: &str, name: &str, icon: &str) -> Self {
        Self::new_group_full(id, name, icon, "none", "", false)
    }

    /// Creates a new group item with icon, sync mode, sync error, and root group flag
    #[must_use]
    pub fn new_group_full(
        id: &str,
        name: &str,
        icon: &str,
        sync_mode: &str,
        sync_error: &str,
        is_root_group: bool,
    ) -> Self {
        Self::new_group_full_with_dynamic(
            id,
            name,
            icon,
            sync_mode,
            sync_error,
            is_root_group,
            false,
        )
    }

    /// Creates a new group item with all properties including dynamic folder flag
    #[must_use]
    pub fn new_group_full_with_dynamic(
        id: &str,
        name: &str,
        icon: &str,
        sync_mode: &str,
        sync_error: &str,
        is_root_group: bool,
        has_dynamic_folder: bool,
    ) -> Self {
        let item: Self = glib::Object::builder()
            .property("id", id)
            .property("name", name)
            .property("protocol", "")
            .property("is-group", true)
            .property("host", "")
            .property("icon", icon)
            .property("sync-mode", sync_mode)
            .property("sync-error", sync_error)
            .property("is-root-group", is_root_group)
            .property("has-dynamic-folder", has_dynamic_folder)
            .build();

        // Initialize children store for groups
        *item.imp().children.borrow_mut() = Some(gio::ListStore::new::<Self>());

        item
    }

    /// Returns the children list store for groups
    pub fn children(&self) -> Option<gio::ListModel> {
        self.imp()
            .children
            .borrow()
            .as_ref()
            .map(|store| store.clone().upcast())
    }

    /// Adds a child item to this group
    pub fn add_child(&self, child: &Self) {
        if let Some(ref store) = *self.imp().children.borrow() {
            store.append(child);
        }
    }
}

impl Default for ConnectionItem {
    fn default() -> Self {
        Self::new_connection("", "Unnamed", "ssh", "")
    }
}

#[cfg(test)]
mod tests {
    use super::{arrow_expands, selected_count_text};

    #[test]
    fn arrow_keys_swap_in_rtl() {
        // (right_key, rtl) -> expands
        assert!(arrow_expands(true, false));
        assert!(!arrow_expands(false, false));
        assert!(!arrow_expands(true, true));
        assert!(arrow_expands(false, true));
    }

    #[test]
    fn count_line_names_the_number() {
        assert!(selected_count_text(0).contains('0'));
        assert!(selected_count_text(12).contains("12"));
    }

    /// Selection mode counts the selected rows, ticks them, and leaving it
    /// drops the selection. Needs a display: run alone under Xvfb.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --exact <this test path>`"]
    fn selection_mode_counts_selected_rows() {
        use super::{ConnectionItem, ConnectionSidebar};

        if gtk4::init().is_err() {
            return;
        }
        let sidebar = ConnectionSidebar::new();
        for name in ["a", "b", "c"] {
            let id = uuid::Uuid::new_v4().to_string();
            sidebar
                .store()
                .append(&ConnectionItem::new_connection(&id, name, "ssh", "host"));
        }
        let shown = || sidebar.selection_counter.text().to_string();

        sidebar.set_group_operations_mode(true);
        assert_eq!(shown(), selected_count_text(0), "empty selection");

        sidebar.select_all();
        assert_eq!(shown(), selected_count_text(3));
        assert_eq!(sidebar.get_selected_ids().len(), 3);

        sidebar.clear_selection();
        assert_eq!(shown(), selected_count_text(0), "cleared");

        sidebar.select_all();
        sidebar.set_group_operations_mode(false);
        assert!(
            sidebar.get_selected_ids().len() <= 1,
            "leaving drops the multi selection"
        );
        sidebar.set_group_operations_mode(true);
        assert_eq!(shown(), selected_count_text(0), "re-entering starts empty");
    }

    mod expand {
        //! `apply_expanded_state_recursive` over a real `TreeListModel`. The model
        //! and the items are plain GObjects, so none of this needs a display.

        use std::collections::{HashMap, HashSet};

        use gtk4::prelude::*;
        use gtk4::{TreeListModel, TreeListRow, gio};
        use uuid::Uuid;

        use super::super::{ConnectionItem, ConnectionSidebar};

        /// A group tree described by parent index, plus `conns` connections in
        /// each group. Groups are listed parent before child.
        struct Shape {
            parents: Vec<Option<usize>>,
            conns: Vec<usize>,
        }

        struct Built {
            model: TreeListModel,
            ids: Vec<Uuid>,
            shape: Shape,
        }

        impl Shape {
            fn chains(roots: usize, depth: usize, conns_total: usize) -> Self {
                let mut parents = Vec::new();
                for _ in 0..roots {
                    let mut parent = None;
                    for _ in 0..depth {
                        parents.push(parent);
                        parent = Some(parents.len() - 1);
                    }
                }
                Self::spread(parents, conns_total)
            }

            /// Complete tree: `branching` children per group, `levels` levels.
            fn tree(branching: usize, levels: usize, conns_total: usize) -> Self {
                let mut parents: Vec<Option<usize>> = Vec::new();
                let mut level: Vec<Option<usize>> = vec![None];
                for _ in 0..levels {
                    let mut next = Vec::new();
                    for p in &level {
                        for _ in 0..branching {
                            parents.push(*p);
                            next.push(Some(parents.len() - 1));
                        }
                    }
                    level = next;
                }
                Self::spread(parents, conns_total)
            }

            /// Hands out `total` connections to the groups in turn.
            fn spread(parents: Vec<Option<usize>>, total: usize) -> Self {
                let mut conns = vec![0; parents.len()];
                for n in 0..total {
                    conns[n % parents.len()] += 1;
                }
                Self { parents, conns }
            }

            fn build(self) -> Built {
                let ids: Vec<Uuid> = self.parents.iter().map(|_| Uuid::new_v4()).collect();
                let items: Vec<ConnectionItem> = ids
                    .iter()
                    .map(|id| ConnectionItem::new_group(&id.to_string(), "g"))
                    .collect();
                let store = gio::ListStore::new::<ConnectionItem>();
                // Child groups first, then connections, as the sidebar builds them.
                for (i, parent) in self.parents.iter().enumerate() {
                    match parent {
                        Some(p) => items[*p].add_child(&items[i]),
                        None => store.append(&items[i]),
                    }
                }
                for (i, n) in self.conns.iter().enumerate() {
                    for _ in 0..*n {
                        let id = Uuid::new_v4().to_string();
                        items[i].add_child(&ConnectionItem::new_connection(&id, "c", "ssh", "h"));
                    }
                }
                let model = TreeListModel::new(store, false, false, |item| {
                    item.downcast_ref::<ConnectionItem>()
                        .and_then(ConnectionItem::children)
                });
                Built {
                    model,
                    ids,
                    shape: self,
                }
            }
        }

        impl Built {
            fn requested(&self, which: impl Fn(usize) -> bool) -> HashSet<Uuid> {
                (0..self.ids.len())
                    .filter(|i| which(*i))
                    .map(|i| self.ids[i])
                    .collect()
            }

            /// Ids of the groups that are open in the model.
            fn open(&self) -> HashSet<Uuid> {
                (0..self.model.n_items())
                    .filter_map(|i| self.model.item(i)?.downcast::<TreeListRow>().ok())
                    .filter(|row| row.is_expanded())
                    .filter_map(|row| row.item()?.downcast::<ConnectionItem>().ok())
                    .filter_map(|item| Uuid::parse_str(&item.id()).ok())
                    .collect()
            }

            /// Groups that must be open: requested, with every ancestor requested.
            fn should_be_open(&self, requested: &HashSet<Uuid>) -> HashSet<Uuid> {
                let index: HashMap<Uuid, usize> = self
                    .ids
                    .iter()
                    .enumerate()
                    .map(|(i, id)| (*id, i))
                    .collect();
                let reachable = |mut i: usize| loop {
                    if !requested.contains(&self.ids[i]) {
                        return false;
                    }
                    match self.shape.parents[i] {
                        Some(p) => i = p,
                        None => return true,
                    }
                };
                self.ids
                    .iter()
                    .filter(|id| reachable(index[id]))
                    .copied()
                    .collect()
            }

            /// Rows the model shows when `open` groups are open: the roots plus
            /// the children of every open group.
            fn rows_if_open(&self, open: &HashSet<Uuid>) -> usize {
                let roots = self.shape.parents.iter().filter(|p| p.is_none()).count();
                let children_of = |i: usize| {
                    self.shape.conns[i]
                        + self.shape.parents.iter().filter(|p| **p == Some(i)).count()
                };
                roots
                    + self
                        .ids
                        .iter()
                        .enumerate()
                        .filter(|(_, id)| open.contains(id))
                        .map(|(i, _)| children_of(i))
                        .sum::<usize>()
            }

            /// Applies the requested set and checks the end state against the
            /// definition. Returns the row count.
            fn expand_and_check(&self, requested: &HashSet<Uuid>) -> usize {
                ConnectionSidebar::apply_expanded_state_recursive(&self.model, requested);
                let want = self.should_be_open(requested);
                assert_eq!(self.open(), want, "open groups");
                let rows = self.model.n_items() as usize;
                assert_eq!(rows, self.rows_if_open(&want), "rows");
                rows
            }
        }

        /// The loop this one replaced, kept to show what its pass limit cost.
        fn expand_by_passes(tree_model: &TreeListModel, expanded: &HashSet<Uuid>, passes: usize) {
            for _ in 0..passes {
                let mut expanded_any = false;
                for i in 0..tree_model.n_items() {
                    if let Some(row) = tree_model
                        .item(i)
                        .and_then(|o| o.downcast::<TreeListRow>().ok())
                        && row.is_expandable()
                        && !row.is_expanded()
                        && let Some(item) =
                            row.item().and_then(|o| o.downcast::<ConnectionItem>().ok())
                        && item.is_group()
                        && let Ok(id) = Uuid::parse_str(&item.id())
                        && expanded.contains(&id)
                    {
                        row.set_expanded(true);
                        expanded_any = true;
                    }
                }
                if !expanded_any {
                    break;
                }
            }
        }

        fn flat_profile_stays_collapsed_when_nothing_is_requested() {
            let b = Shape::chains(50, 1, 5000).build();
            assert_eq!(b.expand_and_check(&HashSet::new()), 50);
        }

        fn flat_profile_opens_every_requested_group() {
            let b = Shape::chains(50, 1, 5000).build();
            let all = b.requested(|_| true);
            assert_eq!(b.expand_and_check(&all), 5050);
        }

        fn tree_profile_opens_all_1092_groups() {
            let b = Shape::tree(3, 6, 5000).build();
            assert_eq!(b.ids.len(), 1092);
            let all = b.requested(|_| true);
            assert_eq!(b.expand_and_check(&all), 1092 + 5000);
            assert_eq!(b.open().len(), 1092);
        }

        fn chain_profile_shows_5048_rows() {
            let b = Shape::chains(4, 12, 5000).build();
            let all = b.requested(|_| true);
            assert_eq!(b.expand_and_check(&all), 5048);
        }

        fn a_chain_deeper_than_the_old_limit_opens_fully() {
            let b = Shape::chains(4, 40, 5000).build();
            let all = b.requested(|_| true);
            assert_eq!(b.expand_and_check(&all), 160 + 5000);
        }

        fn more_roots_than_the_first_row_count_all_open() {
            // 30 roots of 6 levels: each root's children push the next root far
            // past the row count the first sweep started with.
            let b = Shape::chains(30, 6, 5000).build();
            let all = b.requested(|_| true);
            assert_eq!(b.expand_and_check(&all), 180 + 5000);
        }

        fn the_old_pass_limit_left_groups_closed() {
            let all_rows = |passes: usize| {
                let b = Shape::chains(30, 6, 5000).build();
                let all = b.requested(|_| true);
                expand_by_passes(&b.model, &all, passes);
                (b.open().len(), b.model.n_items())
            };
            let (open_capped, rows_capped) = all_rows(10);
            let (open_free, rows_free) = all_rows(1000);
            assert_eq!(open_free, 180);
            assert_eq!(rows_free, 180 + 5000);
            assert!(open_capped < open_free, "10 passes leave groups closed");
            assert!(rows_capped < rows_free);
        }

        fn the_new_walk_matches_the_old_loop_when_the_old_one_finishes() {
            for shape in [
                Shape::chains(4, 12, 5000),
                Shape::chains(50, 1, 5000),
                Shape::tree(3, 3, 400),
            ] {
                let a = shape.build();
                let all = a.requested(|_| true);
                expand_by_passes(&a.model, &all, 1000);
                let b = Shape {
                    parents: a.shape.parents.clone(),
                    conns: a.shape.conns.clone(),
                }
                .build();
                let all_b = b.requested(|_| true);
                ConnectionSidebar::apply_expanded_state_recursive(&b.model, &all_b);
                assert_eq!(a.open().len(), b.open().len());
                assert_eq!(a.model.n_items(), b.model.n_items());
            }
        }

        fn a_requested_last_row_opens() {
            // Three roots; only the last one is requested.
            let b = Shape::chains(3, 1, 30).build();
            let last = b.ids[2];
            let req = HashSet::from([last]);
            assert_eq!(b.expand_and_check(&req), 3 + 10);
        }

        fn a_requested_child_of_the_last_open_row_opens() {
            // One root that is the last row, with a child group and a connection.
            let b = Shape::chains(2, 2, 6).build();
            let req = HashSet::from([b.ids[2], b.ids[3]]);
            b.expand_and_check(&req);
            assert!(b.open().contains(&b.ids[3]));
        }

        fn a_requested_id_that_is_not_in_the_tree_is_ignored() {
            let b = Shape::chains(3, 2, 30).build();
            let mut req = b.requested(|_| true);
            req.insert(Uuid::new_v4());
            b.expand_and_check(&req);
        }

        fn a_group_with_a_closed_parent_stays_closed() {
            let b = Shape::chains(2, 3, 30).build();
            // Only the middle and last group of the first chain are requested.
            let req = HashSet::from([b.ids[1], b.ids[2]]);
            assert_eq!(b.expand_and_check(&req), 2);
            assert!(b.open().is_empty());
        }

        fn open_rows_stay_open() {
            let b = Shape::chains(3, 2, 30).build();
            let all = b.requested(|_| true);
            let first = b.expand_and_check(&all);
            assert_eq!(
                b.expand_and_check(&all),
                first,
                "a second call changes nothing"
            );
        }

        /// A `TreeListModel` needs GTK initialised on the main thread, so every
        /// case runs from this one test:
        /// `cargo test -p rustconn --bin rustconn -- --ignored --test-threads=1 --exact sidebar::tests::expand::expanded_state_walk`
        #[test]
        #[ignore = "initialises GTK: needs a display and the main thread; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --test-threads=1 --exact sidebar::tests::expand::expanded_state_walk`"]
        #[expect(
            clippy::print_stderr,
            reason = "names each case before it runs, so a panic shows which one failed"
        )]
        fn expanded_state_walk() {
            assert!(gtk4::init().is_ok(), "GTK did not initialise");
            let cases: &[(&str, fn())] = &[
                (
                    "flat_profile_stays_collapsed_when_nothing_is_requested",
                    flat_profile_stays_collapsed_when_nothing_is_requested,
                ),
                (
                    "flat_profile_opens_every_requested_group",
                    flat_profile_opens_every_requested_group,
                ),
                (
                    "tree_profile_opens_all_1092_groups",
                    tree_profile_opens_all_1092_groups,
                ),
                (
                    "chain_profile_shows_5048_rows",
                    chain_profile_shows_5048_rows,
                ),
                (
                    "a_chain_deeper_than_the_old_limit_opens_fully",
                    a_chain_deeper_than_the_old_limit_opens_fully,
                ),
                (
                    "more_roots_than_the_first_row_count_all_open",
                    more_roots_than_the_first_row_count_all_open,
                ),
                (
                    "the_old_pass_limit_left_groups_closed",
                    the_old_pass_limit_left_groups_closed,
                ),
                (
                    "the_new_walk_matches_the_old_loop_when_the_old_one_finishes",
                    the_new_walk_matches_the_old_loop_when_the_old_one_finishes,
                ),
                ("a_requested_last_row_opens", a_requested_last_row_opens),
                (
                    "a_requested_child_of_the_last_open_row_opens",
                    a_requested_child_of_the_last_open_row_opens,
                ),
                (
                    "a_requested_id_that_is_not_in_the_tree_is_ignored",
                    a_requested_id_that_is_not_in_the_tree_is_ignored,
                ),
                (
                    "a_group_with_a_closed_parent_stays_closed",
                    a_group_with_a_closed_parent_stays_closed,
                ),
                ("open_rows_stay_open", open_rows_stay_open),
            ];
            for (name, case) in cases {
                eprintln!("case {name}");
                case();
            }
        }
    }
}
