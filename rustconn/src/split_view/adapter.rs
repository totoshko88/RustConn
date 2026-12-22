//! Split view adapter bridging core models to GTK widgets
//!
//! This module provides the `SplitViewAdapter` which bridges the core
//! `SplitLayoutModel` from `rustconn-core` with GTK4/libadwaita widgets.
//! It maintains synchronization between the data model and the widget tree.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, CheckButton, DropTarget, EventControllerMotion, Image, Label,
    Orientation, Overlay, Paned, Revealer, gdk, gio, glib,
};
use libadwaita as adw;
use libadwaita::prelude::*;
use rustconn_core::split::{
    DropResult, PanelId, PanelNode, SessionId, SplitDirection, SplitError, SplitLayoutModel,
    SplitNode,
};

use super::types::{DropOutcome, DropSource, EvictionAction, SourceCleanup};
use crate::i18n::{i18n, i18n_f};

/// Below this pane height the empty pane's status page turns `.compact`: the
/// full page (128 px icon, title, description, two pill buttons, margins) is
/// about 480 px tall.
const EMPTY_PANE_COMPACT_SP: f64 = 520.0;
/// Below this pane height only the empty pane's two icon buttons remain: the
/// compact page (title and two buttons, no icon) is about 200 px tall.
const EMPTY_PANE_ICONS_SP: f64 = 300.0;
/// Below this pane width only the empty pane's two icon buttons remain.
const EMPTY_PANE_ICONS_WIDTH_SP: f64 = 260.0;
/// The empty pane's own minimum size: the icon row and a little margin.
const EMPTY_PANE_MIN_WIDTH: i32 = 100;
const EMPTY_PANE_MIN_HEIGHT: i32 = 60;

/// Callback type for "Select Tab" button clicks in empty panels.
///
/// When the user clicks "Select Tab" in an empty panel, this callback is invoked
/// with the panel ID and the clicked button. The UI layer (bridge) should then
/// show a popover with available sessions to choose from, parented to the button
/// — a stable, unique, always-valid per-panel widget (issue #328).
pub type SelectTabCallback = Rc<dyn Fn(PanelId, &Button)>;

/// Callback type for panel affordances that only need the `PanelId`.
///
/// Close/reconnect/local-shell/pop buttons all take this shape; only the
/// "Select Tab" button also needs the clicked widget for popover parenting.
pub type PanelActionCallback = Rc<dyn Fn(PanelId)>;

/// Callback for a tab bar tab dropped on a panel.
pub type TabDropCallback = Rc<dyn Fn(PanelId, &adw::TabPage)>;

/// CSS class marking a pane header that carries the pane's drag source.
const DRAG_HANDLE_CSS_CLASS: &str = "split-pane-drag-handle";

/// The hint shown on a pane header that can be dragged (issue #355).
///
/// A function rather than a constant so the literal stays inside `i18n()`,
/// where `po/update-pot.sh` can extract it.
fn drag_hint() -> String {
    i18n("Drag to move this session to another pane or tab")
}

/// Adapts `SplitLayoutModel` to GTK widgets.
///
/// This struct bridges the core data model with GTK4 widgets, maintaining
/// synchronization between the model state and the widget tree.
///
/// # Drop Handling
///
/// The adapter provides two ways to handle drops:
///
/// 1. **Direct method call**: Use `handle_drop()` or `handle_drop_session()` when
///    you have direct access to the adapter (e.g., from a custom drop handler).
///    These methods return a `DropOutcome` directly.
///
/// 2. **Built-in drop target**: Use `setup_drop_target()` to configure automatic
///    drop handling on panel widgets. After a drop, call `take_last_drop_outcome()`
///    to retrieve the outcome and handle source cleanup and eviction.
pub struct SplitViewAdapter {
    /// The underlying data model (wrapped for callback access)
    model: Rc<RefCell<SplitLayoutModel>>,
    /// Root GTK container
    root_widget: GtkBox,
    /// Map of panel IDs to their GTK containers
    panel_widgets: Rc<RefCell<HashMap<PanelId, GtkBox>>>,
    /// Paned widgets for splits (stored to prevent premature deallocation)
    paned_widgets: Vec<Paned>,
    /// Flag to track if a rebuild is needed (set by close button callbacks)
    needs_rebuild: Rc<RefCell<bool>>,
    /// The last drop outcome from a drop target callback.
    ///
    /// This is set by the drop target's `connect_drop` callback and can be
    /// retrieved via `take_last_drop_outcome()` to handle source cleanup
    /// and eviction in the UI layer.
    last_drop_outcome: Rc<RefCell<Option<DropOutcome>>>,
    /// Callback for "Select Tab" button clicks in empty panels.
    ///
    /// This allows the bridge to show a session selection popover when
    /// the user clicks the "Select Tab" button instead of dragging.
    select_tab_callback: Rc<RefCell<Option<SelectTabCallback>>>,
    /// Callback for "Local Shell" button clicks in empty panels.
    ///
    /// Lets the bridge start a fresh local shell session and place it in the
    /// panel, for when there is no open tab worth moving there.
    new_shell_callback: Rc<RefCell<Option<PanelActionCallback>>>,
    /// Callback for a tab dragged from the tab bar onto a panel.
    ///
    /// The drop itself is refused, so libadwaita puts the tab back home; the
    /// callback only registers the wish (see `terminal::claim_tab_drop`).
    tab_drop_callback: Rc<RefCell<Option<TabDropCallback>>>,
    /// Callback for close button clicks in empty panels.
    ///
    /// This allows the bridge to focus the panel and trigger the close action
    /// when the user clicks the close button on an empty panel.
    close_panel_callback: Rc<RefCell<Option<PanelActionCallback>>>,
    /// Callback for "Move to Own Tab" clicks on an occupied panel.
    ///
    /// Symmetric to `close_panel_callback`: the bridge focuses the panel and
    /// then activates the window action that returns the panel's session to its
    /// own tab, keeping the connection alive (issue #252).
    pop_panel_callback: Rc<RefCell<Option<PanelActionCallback>>>,
    /// Callback for "Reconnect" clicks on an occupied panel (issue #328).
    ///
    /// Symmetric to `pop_panel_callback`: the bridge focuses the panel and then
    /// activates the window action that reconnects the focused pane's session.
    reconnect_panel_callback: Rc<RefCell<Option<PanelActionCallback>>>,
    /// Callback for "Move to New Window" clicks on an occupied panel.
    ///
    /// Symmetric to `pop_panel_callback`: the bridge focuses the panel and then
    /// activates the window action that removes the pane from the split and
    /// lifts its session into its own detached window.
    detach_panel_callback: Rc<RefCell<Option<PanelActionCallback>>>,
    /// Answers, when a pane menu opens, whether the pane's session owns the
    /// split and whether it has ended; see [`Self::set_pane_menu_state_provider`].
    pane_menu_state_provider: Rc<RefCell<Option<PaneMenuStateProvider>>>,
    /// Header widgets for each panel (connection name labels, issue #277).
    ///
    /// These are prepended to the panel container (above session content) and
    /// toggled via [`Self::set_labels_visible`]. The map is cleared on rebuild
    /// and repopulated by [`Self::create_panel_widget`].
    panel_headers: Rc<RefCell<HashMap<PanelId, GtkBox>>>,
    /// Whether split-pane connection name labels are visible.
    show_labels: Rc<Cell<bool>>,
    /// The hover-reveal corner-control containers for each panel (issue #374).
    ///
    /// Tracked so the "Hide hover controls in split panes" setting can toggle
    /// their visibility live without a rebuild. Cleared on rebuild and
    /// repopulated by [`Self::set_panel_content`]. Independent of
    /// [`Self::panel_headers`] — labels and hover controls hide separately.
    panel_reveal_containers: Rc<RefCell<HashMap<PanelId, GtkBox>>>,
    /// Whether the hover-reveal corner controls are hidden (issue #374).
    /// `false` (default) shows them; toggled via
    /// [`Self::set_hover_controls_hidden`].
    hide_hover_controls: Rc<Cell<bool>>,
    /// The "Broadcast" check box in each panel's header.
    ///
    /// Ticked means the panel takes part in the split's keystroke broadcast.
    /// Shown only while broadcast is on, and only on a panel that holds a
    /// terminal; see [`Self::set_broadcast_controls`]. Cleared on rebuild and
    /// repopulated by [`Self::create_panel_widget`].
    broadcast_checks: Rc<RefCell<HashMap<PanelId, CheckButton>>>,
    /// Set while the check boxes are being synchronised from the outside, so
    /// that those programmatic changes are not reported back as user toggles.
    syncing_broadcast_checks: Rc<Cell<bool>>,
    /// Called with `(panel, included)` when the user ticks or unticks a
    /// panel's Broadcast check box.
    broadcast_toggled_callback: Rc<RefCell<Option<BroadcastToggledCallback>>>,
    /// The View Only eye in each panel's header. Cleared on rebuild and
    /// repopulated by [`Self::create_pane_header`].
    view_only_icons: Rc<RefCell<HashMap<PanelId, Image>>>,
    /// The View Only eye drawn over each panel's content, shown only while the
    /// panel's header is hidden. Cleared on rebuild; each
    /// [`Self::set_panel_content`] builds a new overlay and registers its eye.
    view_only_badges: Rc<RefCell<HashMap<PanelId, Image>>>,
    /// The sessions of this layout that are View Only, as last told by
    /// [`Self::set_view_only_sessions`]. Kept so a header rebuilt or relabelled
    /// after a move draws the eye of the session it now shows.
    view_only_sessions: RefCell<HashSet<uuid::Uuid>>,
}

/// Callback for a panel's Broadcast check box: the panel and its new state.
type BroadcastToggledCallback = Box<dyn Fn(PanelId, bool)>;

/// Answers, for a pane's session, what its menu should offer.
type PaneMenuStateProvider = Rc<dyn Fn(SessionId) -> PaneMenuState>;

/// What a pane's context menu depends on, read each time the menu opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PaneMenuState {
    /// The pane's session owns the split: its tab hosts the layout.
    pub(super) is_owner: bool,
    /// The pane's session has ended and can be reconnected.
    pub(super) is_disconnected: bool,
    /// The header's Broadcast check box is shown.
    pub(super) shows_broadcast: bool,
}

/// Builds a split pane's context menu, shared by the pointer, long-press and
/// keyboard routes so their items cannot drift apart.
///
/// - **Reconnect** only for a session that has ended. A live session has
///   nothing to reconnect, and `win.reconnect-pane` refuses it anyway.
/// - **Broadcast** drives `panel.broadcast`, a property action on the header's
///   check box, so it is offered only while that check box is shown.
/// - **Move to Own Tab** only for a guest. On the owner, popping the pane
///   collapses the whole split (`win.pop-pane-to-tab`), so the item would be
///   **Remove Split** under a second name.
///
/// HIG order: the non-destructive actions first, Close Connection last.
fn pane_menu_model(state: PaneMenuState) -> gio::Menu {
    let menu = gio::Menu::new();
    if state.is_disconnected {
        menu.append(Some(&i18n("Reconnect")), Some("panel.reconnect"));
    }
    if state.shows_broadcast {
        menu.append(Some(&i18n("Broadcast")), Some("panel.broadcast"));
    }
    if !state.is_owner {
        menu.append(Some(&i18n("Move to Own Tab")), Some("panel.move-to-tab"));
    }
    menu.append(
        Some(&i18n("Move to New Window")),
        Some("panel.detach-to-window"),
    );
    menu.append(Some(&i18n("Remove Split")), Some("win.unsplit"));
    menu.append(Some(&i18n("Close Pane")), Some("panel.close"));
    menu
}

impl std::fmt::Debug for SplitViewAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SplitViewAdapter")
            .field("model", &self.model)
            .field("root_widget", &self.root_widget)
            .field("panel_widgets", &self.panel_widgets)
            .field("paned_widgets", &self.paned_widgets)
            .field("needs_rebuild", &self.needs_rebuild)
            .field("last_drop_outcome", &self.last_drop_outcome)
            .field("select_tab_callback", &"<callback>")
            .field("new_shell_callback", &"<callback>")
            .field("tab_drop_callback", &"<callback>")
            .field("close_panel_callback", &"<callback>")
            .field("pop_panel_callback", &"<callback>")
            .field("reconnect_panel_callback", &"<callback>")
            .field("detach_panel_callback", &"<callback>")
            .field("pane_menu_state_provider", &"<callback>")
            .field("panel_headers", &self.panel_headers)
            .field("show_labels", &self.show_labels)
            .field("panel_reveal_containers", &self.panel_reveal_containers)
            .field("hide_hover_controls", &self.hide_hover_controls)
            .field("broadcast_checks", &self.broadcast_checks)
            .field("syncing_broadcast_checks", &self.syncing_broadcast_checks)
            .field("broadcast_toggled_callback", &"<callback>")
            .field("view_only_icons", &self.view_only_icons)
            .field("view_only_badges", &self.view_only_badges)
            .field("view_only_sessions", &self.view_only_sessions)
            .finish()
    }
}

/// The View Only eye drawn over a pane whose header is hidden, so a pane
/// stays marked with "Show connection name in split panes" off. An overlay,
/// not the header: showing the header would resize an RDP/VNC pane on every
/// toggle, and an RDP resize can reconnect.
///
/// Hidden until [`SplitViewAdapter::sync_view_only_icon`] shows it. It takes
/// no input, so a click goes through to the session underneath.
fn pane_view_only_badge() -> Image {
    let badge = Image::from_icon_name("view-reveal-symbolic");
    badge.add_css_class("osd");
    badge.add_css_class("pane-view-only-badge");
    badge.set_halign(Align::Start);
    badge.set_valign(Align::Start);
    badge.set_margin_top(6);
    badge.set_margin_start(6);
    badge.set_can_target(false);
    badge.set_visible(false);
    badge.set_widget_name("pane-view-only-badge");
    let hint = i18n("Keyboard and pointer input are not sent to this session");
    badge.update_property(&[
        gtk4::accessible::Property::Label(&i18n("View Only")),
        gtk4::accessible::Property::Description(&hint),
    ]);
    badge
}

impl SplitViewAdapter {
    /// Creates a new adapter with an empty layout.
    #[must_use]
    pub fn new() -> Self {
        let model = Rc::new(RefCell::new(SplitLayoutModel::new()));
        let root_widget = GtkBox::new(Orientation::Vertical, 0);
        root_widget.set_hexpand(true);
        root_widget.set_vexpand(true);

        let mut adapter = Self {
            model,
            root_widget,
            panel_widgets: Rc::new(RefCell::new(HashMap::new())),
            paned_widgets: Vec::new(),
            needs_rebuild: Rc::new(RefCell::new(false)),
            last_drop_outcome: Rc::new(RefCell::new(None)),
            select_tab_callback: Rc::new(RefCell::new(None)),
            new_shell_callback: Rc::new(RefCell::new(None)),
            tab_drop_callback: Rc::new(RefCell::new(None)),
            close_panel_callback: Rc::new(RefCell::new(None)),
            pop_panel_callback: Rc::new(RefCell::new(None)),
            reconnect_panel_callback: Rc::new(RefCell::new(None)),
            detach_panel_callback: Rc::new(RefCell::new(None)),
            pane_menu_state_provider: Rc::new(RefCell::new(None)),
            panel_headers: Rc::new(RefCell::new(HashMap::new())),
            show_labels: Rc::new(Cell::new(false)),
            panel_reveal_containers: Rc::new(RefCell::new(HashMap::new())),
            hide_hover_controls: Rc::new(Cell::new(false)),
            broadcast_checks: Rc::new(RefCell::new(HashMap::new())),
            syncing_broadcast_checks: Rc::new(Cell::new(false)),
            broadcast_toggled_callback: Rc::new(RefCell::new(None)),
            view_only_icons: Rc::new(RefCell::new(HashMap::new())),
            view_only_badges: Rc::new(RefCell::new(HashMap::new())),
            view_only_sessions: RefCell::new(HashSet::new()),
        };

        adapter.rebuild_widgets();
        adapter
    }

    /// Creates a new adapter with a session in the initial panel.
    #[must_use]
    pub fn with_session(session: SessionId) -> Self {
        let model = Rc::new(RefCell::new(SplitLayoutModel::with_session(session)));
        let root_widget = GtkBox::new(Orientation::Vertical, 0);
        root_widget.set_hexpand(true);
        root_widget.set_vexpand(true);

        let mut adapter = Self {
            model,
            root_widget,
            panel_widgets: Rc::new(RefCell::new(HashMap::new())),
            paned_widgets: Vec::new(),
            needs_rebuild: Rc::new(RefCell::new(false)),
            last_drop_outcome: Rc::new(RefCell::new(None)),
            select_tab_callback: Rc::new(RefCell::new(None)),
            new_shell_callback: Rc::new(RefCell::new(None)),
            tab_drop_callback: Rc::new(RefCell::new(None)),
            close_panel_callback: Rc::new(RefCell::new(None)),
            pop_panel_callback: Rc::new(RefCell::new(None)),
            reconnect_panel_callback: Rc::new(RefCell::new(None)),
            detach_panel_callback: Rc::new(RefCell::new(None)),
            pane_menu_state_provider: Rc::new(RefCell::new(None)),
            panel_headers: Rc::new(RefCell::new(HashMap::new())),
            show_labels: Rc::new(Cell::new(false)),
            panel_reveal_containers: Rc::new(RefCell::new(HashMap::new())),
            hide_hover_controls: Rc::new(Cell::new(false)),
            broadcast_checks: Rc::new(RefCell::new(HashMap::new())),
            syncing_broadcast_checks: Rc::new(Cell::new(false)),
            broadcast_toggled_callback: Rc::new(RefCell::new(None)),
            view_only_icons: Rc::new(RefCell::new(HashMap::new())),
            view_only_badges: Rc::new(RefCell::new(HashMap::new())),
            view_only_sessions: RefCell::new(HashSet::new()),
        };

        adapter.rebuild_widgets();
        adapter
    }

    /// Returns the root widget for embedding in the UI.
    #[must_use]
    pub fn widget(&self) -> &GtkBox {
        &self.root_widget
    }

    /// Takes the last drop outcome, if any.
    ///
    /// This method retrieves and clears the drop outcome that was stored by
    /// the drop target callback. Call this after a drop operation to handle
    /// source cleanup and eviction.
    ///
    /// # Returns
    ///
    /// Returns `Some(DropOutcome)` if a drop occurred since the last call,
    /// or `None` if no drop has occurred.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // After a drop event is signaled (e.g., via needs_rebuild flag)
    /// if let Some(outcome) = adapter.take_last_drop_outcome() {
    ///     // Handle source cleanup
    ///     match outcome.source_cleanup {
    ///         SourceCleanup::RemoveTab { session_id } => {
    ///             tab_manager.close_tab(session_id);
    ///         }
    ///         SourceCleanup::ClearPanel { source_tab_id, panel_id } => {
    ///             // Clear the source panel
    ///         }
    ///         SourceCleanup::None => {}
    ///     }
    ///
    ///     // Handle eviction
    ///     if let EvictionAction::CreateTab { evicted_session } = outcome.eviction {
    ///         tab_manager.create_tab_for_session(evicted_session);
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn take_last_drop_outcome(&self) -> Option<DropOutcome> {
        self.last_drop_outcome.borrow_mut().take()
    }

    /// Sets the callback for "Select Tab" button clicks in empty panels.
    ///
    /// When the user clicks the "Select Tab" button in an empty panel,
    /// this callback is invoked with the panel ID. The callback should
    /// show a popover or dialog allowing the user to select which session
    /// to display in the panel.
    ///
    /// This provides an alternative to drag-and-drop for moving sessions
    /// to split panels, which is useful since `AdwTabBar` intercepts drag
    /// events and prevents direct tab-to-panel dragging.
    ///
    /// # Arguments
    ///
    /// * `callback` - A closure that receives the `PanelId` and the clicked
    ///   button, so the popover can be parented to that button (issue #328)
    pub fn set_select_tab_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId, &Button) + 'static,
    {
        *self.select_tab_callback.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets a callback for "Local Shell" button clicks in empty panels.
    ///
    /// Invoked with the panel's `PanelId` when the user asks for a fresh local
    /// shell rather than moving an existing tab into the panel.
    ///
    /// # Arguments
    ///
    /// * `callback` - A closure that receives the `PanelId` when the button is clicked
    pub fn set_new_shell_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId) + 'static,
    {
        *self.new_shell_callback.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets a callback for a tab dragged from the tab bar onto a panel.
    pub fn set_tab_drop_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId, &adw::TabPage) + 'static,
    {
        *self.tab_drop_callback.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets a callback for close button clicks in empty panels.
    ///
    /// When the user clicks the close button (X) in an empty panel,
    /// this callback is invoked with the panel ID. The callback should
    /// focus the panel and trigger the close action.
    ///
    /// # Arguments
    ///
    /// * `callback` - A closure that receives the `PanelId` when the close button is clicked
    pub fn set_close_panel_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId) + 'static,
    {
        *self.close_panel_callback.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets a callback for "Move to Own Tab" clicks on an occupied panel.
    ///
    /// Invoked with the panel ID when the user asks for the panel's session to
    /// leave the split without being closed. The callback should focus the panel
    /// and trigger the corresponding window action (issue #252).
    ///
    /// # Arguments
    ///
    /// * `callback` - A closure that receives the `PanelId` when the button is clicked
    pub fn set_pop_panel_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId) + 'static,
    {
        *self.pop_panel_callback.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets a callback for "Reconnect" clicks on an occupied panel (issue #328).
    ///
    /// Invoked with the panel ID when the user asks to reconnect the panel's
    /// session. The callback should focus the panel and trigger the
    /// corresponding window action.
    ///
    /// # Arguments
    ///
    /// * `callback` - A closure that receives the `PanelId` when the item is activated
    pub fn set_reconnect_panel_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId) + 'static,
    {
        *self.reconnect_panel_callback.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets the function a pane menu asks, each time it opens, whether the
    /// pane's session owns the split and whether it has ended.
    ///
    /// Asked on open rather than at build time, so the menu follows the
    /// session's state without a rebuild. Without a provider the menu treats
    /// the session as a live guest: no Reconnect, Move to Own Tab offered.
    /// `shows_broadcast` in the answer is ignored; the adapter fills it in.
    pub(super) fn set_pane_menu_state_provider<F>(&self, provider: F)
    where
        F: Fn(SessionId) -> PaneMenuState + 'static,
    {
        *self.pane_menu_state_provider.borrow_mut() = Some(Rc::new(provider));
    }

    /// Sets the callback for the panel's "Move to New Window" action.
    ///
    /// # Arguments
    ///
    /// * `callback` - A closure that receives the `PanelId` when the item is activated
    pub fn set_detach_panel_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId) + 'static,
    {
        *self.detach_panel_callback.borrow_mut() = Some(Rc::new(callback));
    }

    /// Returns a reference to the underlying model.
    ///
    /// Note: This returns a clone of the `Rc<RefCell<SplitLayoutModel>>` for
    /// external access. Use `with_model()` for internal operations.
    #[must_use]
    pub fn model(&self) -> Rc<RefCell<SplitLayoutModel>> {
        Rc::clone(&self.model)
    }

    /// Returns true if this layout has splits.
    #[must_use]
    pub fn is_split(&self) -> bool {
        self.model.borrow().is_split()
    }

    /// Returns the top-level split direction and position, if split.
    #[must_use]
    pub fn root_split(&self) -> Option<(SplitDirection, f64)> {
        self.model.borrow().root_split()
    }

    /// Sets the root split divider position as a fraction (0.0..=1.0) and
    /// rebuilds the widget tree so the new position takes effect.
    ///
    /// Used by workspace restore to reapply a saved split ratio: a freshly
    /// created split defaults to 0.5, so the persisted fraction has to be
    /// written back into the model after the split action fires. The fraction
    /// is keyed on the first (leftmost/topmost) panel of the root split, the
    /// same key `build_split_widget` uses when it saves a user drag. Returns
    /// `false` if the layout is not split.
    pub fn set_root_split_position(&mut self, fraction: f64) -> bool {
        let first_panel_id = {
            let model = self.model.borrow();
            if !model.is_split() {
                return false;
            }
            model.first_panel().id
        };
        let updated = self
            .model
            .borrow_mut()
            .update_split_position(first_panel_id, fraction);
        if updated {
            self.rebuild_widgets();
        }
        updated
    }

    /// Returns the direction of every split in the tree (pre-order DFS).
    #[must_use]
    pub fn all_split_directions(&self) -> Vec<SplitDirection> {
        self.model.borrow().all_split_directions()
    }

    /// Returns the total number of panels in the layout.
    #[must_use]
    pub fn panel_count(&self) -> usize {
        self.model.borrow().panel_count()
    }

    /// Returns all panel IDs in the layout.
    #[must_use]
    pub fn panel_ids(&self) -> Vec<PanelId> {
        self.model.borrow().panel_ids()
    }

    /// Returns the ID of the currently focused panel.
    #[must_use]
    pub fn get_focused_panel(&self) -> Option<PanelId> {
        self.model.borrow().get_focused_panel()
    }

    /// Sets focus to a specific panel.
    pub fn set_focus(&mut self, panel_id: PanelId) -> Result<(), SplitError> {
        self.model.borrow_mut().set_focus(panel_id)?;
        self.update_focus_styling();
        Ok(())
    }

    /// Returns the session in a panel (if any).
    #[must_use]
    pub fn get_panel_session(&self, panel_id: PanelId) -> Option<SessionId> {
        self.model.borrow().get_panel_session(panel_id)
    }

    /// Returns the widget for a specific panel.
    #[must_use]
    pub fn get_panel_widget(&self, panel_id: PanelId) -> Option<GtkBox> {
        self.panel_widgets.borrow().get(&panel_id).cloned()
    }

    /// Splits the focused panel in the given direction.
    pub fn split(&mut self, direction: SplitDirection) -> Result<PanelId, SplitError> {
        let new_panel_id = self.model.borrow_mut().split(direction)?;
        self.rebuild_widgets();
        Ok(new_panel_id)
    }

    /// Places a session in the specified panel.
    pub fn place_in_panel(
        &mut self,
        panel_id: PanelId,
        session_id: SessionId,
    ) -> Result<DropResult, SplitError> {
        self.model.borrow_mut().place_in_panel(panel_id, session_id)
    }

    /// Handles a session disconnect event.
    ///
    /// When a session disconnects (server closes connection, user exits, etc.),
    /// this method finds the panel containing that session and removes it from
    /// the split container.
    ///
    /// Handles a drop operation on a panel.
    ///
    /// This method processes a drag-and-drop operation, placing a session in the
    /// target panel and returning a comprehensive `DropOutcome` that describes:
    /// - The result from the core model (`DropResult::Placed` or `DropResult::Evicted`)
    /// - What cleanup is needed at the drag source
    /// - What action is needed for any evicted session
    ///
    /// # Drop Source Handling
    ///
    /// ## `RootTab`
    /// - Session is moved from the tab to the panel
    /// - Source tab should be removed from the tab bar
    /// - If panel was occupied, evicted session goes to a new root tab
    ///
    /// ## `SplitPane`
    /// - Session is moved from source panel to target panel
    /// - Source panel should be cleared or removed
    /// - If panel was occupied, evicted session goes to a new root tab
    ///
    /// ## `SidebarItem`
    /// - A new session is created for the connection
    /// - No source cleanup needed (sidebar item remains)
    /// - If panel was occupied, evicted session goes to a new root tab
    ///
    /// # Arguments
    ///
    /// * `panel_id` - The target panel to drop onto
    /// * `source` - The source of the drag operation
    /// * `session_factory` - A closure that creates a new session for sidebar items.
    ///   This is called only for `SidebarItem` sources. The closure receives the
    ///   `ConnectionId` and should return a new `SessionId`.
    ///
    /// # Returns
    ///
    /// Returns a `DropOutcome` containing all information needed to complete the
    /// drop operation in the UI layer.
    ///
    /// # Errors
    ///
    /// Returns `SplitError::PanelNotFound` if the target panel doesn't exist.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let outcome = adapter.handle_drop(
    ///     panel_id,
    ///     &DropSource::root_tab(session_id),
    ///     |_conn_id| SessionId::new(), // Not used for RootTab
    /// )?;
    ///
    /// // Handle source cleanup
    /// if let SourceCleanup::RemoveTab { session_id } = outcome.source_cleanup {
    ///     tab_manager.close_tab(session_id);
    /// }
    ///
    /// // Handle eviction
    /// if let EvictionAction::CreateTab { evicted_session } = outcome.eviction {
    ///     tab_manager.create_tab_for_session(evicted_session);
    /// }
    /// ```
    pub fn handle_drop<F>(
        &mut self,
        panel_id: PanelId,
        source: &DropSource,
        session_factory: F,
    ) -> Result<DropOutcome, SplitError>
    where
        F: FnOnce(&super::types::ConnectionId) -> SessionId,
    {
        // Determine the session to place and the source cleanup action
        let (session_to_place, source_cleanup) = match source {
            DropSource::RootTab { session_id } => {
                // Remove source tab from tab bar
                let cleanup = SourceCleanup::RemoveTab {
                    session_id: *session_id,
                };
                (*session_id, cleanup)
            }
            DropSource::SplitPane {
                source_tab_id,
                panel_id: source_panel_id,
                session_id,
            } => {
                // Move connection from another split container
                let cleanup = SourceCleanup::ClearPanel {
                    source_tab_id: *source_tab_id,
                    panel_id: *source_panel_id,
                };
                (*session_id, cleanup)
            }
            DropSource::SidebarItem { connection_id } => {
                // Create new connection from sidebar item
                // No cleanup needed - sidebar item remains in place
                let new_session = session_factory(connection_id);
                (new_session, SourceCleanup::None)
            }
        };

        // Place the session in the panel
        let drop_result = self
            .model
            .borrow_mut()
            .place_in_panel(panel_id, session_to_place)?;

        // Determine eviction action based on drop result
        let eviction = match &drop_result {
            DropResult::Placed => EvictionAction::None,
            DropResult::Evicted { evicted_session } => {
                // Evicted connection goes to new Root_Tab
                EvictionAction::CreateTab {
                    evicted_session: *evicted_session,
                }
            }
        };

        // Rebuild widgets to reflect the new state
        self.rebuild_widgets();

        Ok(DropOutcome::new(
            drop_result,
            source_cleanup,
            eviction,
            session_to_place,
        ))
    }

    /// Handles a drop operation with a pre-existing session ID.
    ///
    /// This is a convenience method for cases where the session ID is already
    /// known (e.g., from serialized drag data). It's equivalent to calling
    /// `handle_drop()` with a `RootTab` source.
    ///
    /// # Arguments
    ///
    /// * `panel_id` - The target panel to drop onto
    /// * `session_id` - The session ID to place in the panel
    ///
    /// # Returns
    ///
    /// Returns a `DropOutcome` with `SourceCleanup::RemoveTab` indicating the
    /// source tab should be removed.
    pub fn handle_drop_session(
        &mut self,
        panel_id: PanelId,
        session_id: SessionId,
    ) -> Result<DropOutcome, SplitError> {
        let source = DropSource::RootTab { session_id };
        self.handle_drop(panel_id, &source, |_| {
            // This closure is never called for RootTab sources
            unreachable!("session_factory should not be called for RootTab source")
        })
    }

    /// Sets up a drop target on a panel widget for drag-and-drop operations.
    ///
    /// This method configures a `gtk4::DropTarget` on the given panel widget to:
    /// - Accept string data (serialized session ID or connection ID)
    /// - Provide visual feedback when a draggable item enters/leaves the panel
    /// - Handle the drop operation by calling `handle_drop()`
    ///
    /// # Visual Feedback
    ///
    /// The drop target provides different visual feedback based on panel state:
    /// - **Empty panels**: Use `drop-target-empty` CSS class (accent color, inviting)
    /// - **Occupied panels**: Use `drop-target-occupied` CSS class (warning color, indicates eviction)
    ///
    /// # Arguments
    ///
    /// * `panel_id` - The ID of the panel to set up the drop target for
    /// * `widget` - The GTK widget (panel container) to attach the drop target to
    pub fn setup_drop_target(&self, panel_id: PanelId, widget: &GtkBox) {
        // Create drop target that accepts string data (session ID as string)
        let drop_target = DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);

        // Clone references for the enter callback
        let model_for_enter = Rc::clone(&self.model);
        let widget_for_enter = widget.clone();

        // Connect enter signal for highlight feedback
        // Highlight target zone with focus border when drag enters
        // Distinguish between Empty_Panel and Occupied_Panel
        drop_target.connect_enter(move |_target, _x, _y| {
            // Determine if panel is empty or occupied to apply appropriate styling
            let is_occupied = model_for_enter
                .borrow()
                .get_panel_session(panel_id)
                .is_some();

            if is_occupied {
                widget_for_enter.add_css_class("drop-target-occupied");
            } else {
                widget_for_enter.add_css_class("drop-target-empty");
            }

            // Also add the generic highlight class for backward compatibility
            widget_for_enter.add_css_class("drop-target-highlight");

            gdk::DragAction::MOVE
        });

        // Clone reference for the leave callback
        let widget_for_leave = widget.clone();

        // Connect leave signal to remove highlight
        // Remove highlight when drag leaves
        drop_target.connect_leave(move |_target| {
            widget_for_leave.remove_css_class("drop-target-highlight");
            widget_for_leave.remove_css_class("drop-target-empty");
            widget_for_leave.remove_css_class("drop-target-occupied");
        });

        // Clone references for the drop callback
        let model_for_drop = Rc::clone(&self.model);
        let needs_rebuild_for_drop = Rc::clone(&self.needs_rebuild);
        let last_drop_outcome_for_drop = Rc::clone(&self.last_drop_outcome);
        let widget_for_drop = widget.clone();

        // Connect drop signal to handle the drop operation
        // Handle drops from tabs and sidebar
        drop_target.connect_drop(move |_target, value, _x, _y| {
            // Remove highlight classes first
            widget_for_drop.remove_css_class("drop-target-highlight");
            widget_for_drop.remove_css_class("drop-target-empty");
            widget_for_drop.remove_css_class("drop-target-occupied");

            // Try to extract the drag data from the drop value
            let drag_data = match value.get::<String>() {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("Failed to get string from drop value: {e}");
                    return false;
                }
            };

            // Parse the drag data to determine the source type
            // Format 1: "conn:uuid" - Connection from sidebar
            // Format 2: "uuid" - Session ID from tab or split pane
            // Format 3: "group:uuid" - Group from sidebar (not droppable to panels)
            let (source_cleanup, session_id) = if let Some(conn_id_str) = drag_data.strip_prefix("conn:") {
                // Sidebar connection item
                // Parse the connection ID
                let conn_uuid = match uuid::Uuid::parse_str(conn_id_str) {
                    Ok(uuid) => uuid,
                    Err(e) => {
                        tracing::warn!("Failed to parse connection ID from sidebar drag data '{conn_id_str}': {e}");
                        return false;
                    }
                };

                // For sidebar items, we need to create a new session
                // The UI layer will handle this via the DropOutcome
                // For now, we create a placeholder session ID that the UI layer
                // will replace with a real session when it creates the connection
                let placeholder_session = SessionId::new();

                tracing::debug!(
                    "Sidebar connection {conn_uuid} dropped on panel {panel_id}, \
                     placeholder session {placeholder_session}"
                );

                // No source cleanup needed for sidebar items - they stay in the sidebar
                (SourceCleanup::None, placeholder_session)
            } else if drag_data.starts_with("group:") {
                // Group from sidebar - cannot be dropped on panels
                tracing::debug!("Groups cannot be dropped on split panels");
                return false;
            } else {
                // Session ID from tab or split pane
                let session_uuid = match uuid::Uuid::parse_str(&drag_data) {
                    Ok(uuid) => uuid,
                    Err(e) => {
                        tracing::warn!("Failed to parse session ID from drop data '{drag_data}': {e}");
                        return false;
                    }
                };
                let session_id = SessionId::from_uuid(session_uuid);

                // Source tab should be removed
                (SourceCleanup::RemoveTab { session_id }, session_id)
            };

            // Perform the drop operation on the model
            match model_for_drop.borrow_mut().place_in_panel(panel_id, session_id) {
                Ok(drop_result) => {
                    // Determine eviction action based on drop result
                    let eviction = match &drop_result {
                        DropResult::Placed => {
                            tracing::debug!(
                                "Session {session_id} placed in panel {panel_id}"
                            );
                            EvictionAction::None
                        }
                        DropResult::Evicted { evicted_session } => {
                            tracing::debug!(
                                "Session {session_id} placed in panel {panel_id}, \
                                 evicted session {evicted_session}"
                            );
                            // Evicted connection goes to new Root_Tab
                            EvictionAction::CreateTab {
                                evicted_session: *evicted_session,
                            }
                        }
                    };

                    // Create the drop outcome
                    let outcome = DropOutcome::new(
                        drop_result,
                        source_cleanup,
                        eviction,
                        session_id,
                    );

                    // Store the outcome for retrieval by the UI layer
                    *last_drop_outcome_for_drop.borrow_mut() = Some(outcome);

                    // Signal that a rebuild may be needed to update the UI
                    *needs_rebuild_for_drop.borrow_mut() = true;
                    true
                }
                Err(e) => {
                    tracing::warn!("Failed to place session in panel {panel_id}: {e}");
                    false
                }
            }
        });

        // Add the drop target controller to the widget
        widget.add_controller(drop_target);

        // A tab dragged from the tab bar carries its `AdwTabPage`. The panel
        // takes the drag (so the compositor delivers the drop) and refuses it:
        // libadwaita then puts the tab back, and the callback places it.
        let tab_target = DropTarget::new(adw::TabPage::static_type(), gdk::DragAction::MOVE);
        let model_for_tab = Rc::clone(&self.model);
        let widget_for_tab_enter = widget.clone();
        tab_target.connect_enter(move |_, _, _| {
            if model_for_tab.borrow().get_panel_session(panel_id).is_none() {
                widget_for_tab_enter.add_css_class("drop-target-highlight");
            }
            gdk::DragAction::MOVE
        });
        let widget_for_tab_leave = widget.clone();
        tab_target.connect_leave(move |_| {
            widget_for_tab_leave.remove_css_class("drop-target-highlight");
        });
        let callback = Rc::clone(&self.tab_drop_callback);
        let widget_for_tab_drop = widget.clone();
        tab_target.connect_drop(move |_, value, _, _| {
            widget_for_tab_drop.remove_css_class("drop-target-highlight");
            if let Ok(page) = value.get::<adw::TabPage>()
                && let Some(callback) = callback.borrow().clone()
            {
                callback(panel_id, &page);
            }
            false
        });
        widget.add_controller(tab_target);
    }

    /// Removes a panel from the layout.
    pub fn remove_panel(&mut self, panel_id: PanelId) -> Result<Option<SessionId>, SplitError> {
        let session = self.model.borrow_mut().remove_panel(panel_id)?;
        self.rebuild_widgets();
        Ok(session)
    }

    /// Sets the content widget for a panel.
    pub fn set_panel_content(&self, panel_id: PanelId, widget: &impl IsA<gtk4::Widget>) {
        if let Some(panel_widget) = self.panel_widgets.borrow().get(&panel_id).cloned() {
            tracing::debug!(
                "set_panel_content: found panel widget for panel_id={}, clearing and setting content",
                panel_id
            );
            // Remove all children except the pane header (issue #277).
            // The header is prepended by create_panel_widget and must survive
            // content replacements (drag-and-drop, Select Tab, reparent).
            let mut child = panel_widget.first_child();
            while let Some(c) = child {
                let next = c.next_sibling();
                if !c.has_css_class("split-pane-header") {
                    panel_widget.remove(&c);
                }
                child = next;
            }
            // Only unparent if the widget has a parent to avoid GTK-CRITICAL warning
            if widget.parent().is_some() {
                widget.unparent();
            }
            widget.set_hexpand(true);
            widget.set_vexpand(true);

            // Overlay the panel's corner buttons so a session shown in a split
            // pane can be acted on directly — a split guest has no standalone
            // tab to right-click.
            //
            // Unconditional, including for a connection that switched its own
            // session toolbar off (issue #260). These two buttons are the split
            // view's, not the viewer's: Move to Own Tab and Close session are
            // the only discoverable way to dismantle a pane, and #260 asked for
            // an unobstructed *session*, not a pane that cannot be closed. The
            // suppression that #260 introduced covered this overlay too, which
            // left RDP, VNC and Web panes with no visible way out.
            //
            // What #260 does still remove is the viewer's own reveal handle —
            // that one belongs to the viewer widget and is switched off inside
            // it, before it ever reaches this function.
            let overlay = Overlay::new();
            overlay.set_hexpand(true);
            overlay.set_vexpand(true);
            overlay.set_child(Some(widget));

            // Auto-hide pane controls: a small reveal arrow at the vertical
            // centre of the RIGHT edge shows on hover; clicking or hovering it
            // reveals the actual close/detach buttons. The mid-right position
            // keeps these controls off the top edge, which belongs to the
            // viewer's session toolbar (and its right-end overflow menu) — see
            // `panel_corner_buttons_autohide` and `ToolbarOverflow::attach`. Do
            // NOT move either back to the top-right: that re-creates the RDP
            // floating-panel pile-up on the toolbar's overflow menu, in split
            // and fullscreen alike.
            let (reveal_container, _revealer) = self.panel_corner_buttons_autohide(panel_id);
            // Hover controls are shown unless the user turned them off (#374).
            // Independent of pane labels — both have their own setting.
            reveal_container.set_visible(!self.hide_hover_controls.get());
            self.panel_reveal_containers
                .borrow_mut()
                .insert(panel_id, reveal_container.clone());
            overlay.add_overlay(&reveal_container);

            // The View Only eye for a pane whose header is hidden. Top-left:
            // the top centre belongs to the session toolbar and the middle of
            // the right edge to the reveal arrow above.
            let badge = pane_view_only_badge();
            overlay.add_overlay(&badge);
            self.view_only_badges.borrow_mut().insert(panel_id, badge);

            panel_widget.append(&overlay);
            self.sync_view_only_icon(panel_id);
        } else {
            tracing::warn!(
                "set_panel_content: panel_id={} NOT FOUND in panel_widgets (available: {:?})",
                panel_id,
                self.panel_widgets.borrow().keys().collect::<Vec<_>>()
            );
        }
    }

    /// Creates the compact header widget for a split pane (issue #277).
    ///
    /// The header shows the connection name on a colored background matching
    /// the panel's color. Its visibility follows "Show connection name in split
    /// panes" in settings (on by default since #355), and on an occupied panel
    /// it is also the drag handle.
    fn create_pane_header(&self, panel_id: PanelId) -> GtkBox {
        let header = GtkBox::new(Orientation::Horizontal, 4);
        header.add_css_class("split-pane-header");
        // The Broadcast check box starts hidden, so only the labels setting
        // counts here.
        header.set_visible(self.show_labels.get());

        let name_label = Label::new(None);
        name_label.set_hexpand(true);
        name_label.set_halign(Align::Start);
        name_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        name_label.set_single_line_mode(true);
        name_label.set_widget_name("pane-header-name");
        header.append(&name_label);

        let protocol_label = Label::new(None);
        protocol_label.add_css_class("dim-label");
        protocol_label.set_halign(Align::End);
        protocol_label.set_single_line_mode(true);
        protocol_label.set_widget_name("pane-header-protocol");
        header.append(&protocol_label);

        // The View Only eye of the session in this pane: the split tab itself
        // shows its split colour rather than an eye, so each header carries its
        // own. Appended after the two labels, which `set_panel_label` finds by
        // position.
        let view_only_icon = Image::from_icon_name("view-reveal-symbolic");
        view_only_icon.set_halign(Align::End);
        view_only_icon.set_visible(false);
        view_only_icon.set_widget_name("pane-header-view-only");
        let view_only_hint = i18n("Keyboard and pointer input are not sent to this session");
        view_only_icon.set_tooltip_text(Some(&view_only_hint));
        view_only_icon.update_property(&[
            gtk4::accessible::Property::Label(&i18n("View Only")),
            gtk4::accessible::Property::Description(&view_only_hint),
        ]);
        header.append(&view_only_icon);
        self.view_only_icons
            .borrow_mut()
            .insert(panel_id, view_only_icon);

        // Takes this panel out of the keystroke broadcast, and back in. Hidden
        // until broadcast is switched on (`set_broadcast_controls`).
        let broadcast_check = CheckButton::with_label(&i18n("Broadcast"));
        broadcast_check.set_active(true);
        broadcast_check.set_visible(false);
        broadcast_check.set_halign(Align::End);
        // A click leaves the keyboard focus in the terminal, so typing goes on
        // where it was. From the keyboard the pane menu (Shift+F10, Menu key)
        // carries the same switch, see `setup_panel_context_menu`.
        broadcast_check.set_focus_on_click(false);
        broadcast_check.set_tooltip_text(Some(&i18n(
            "Untick to keep this pane out of the keystroke broadcast",
        )));
        let syncing = Rc::clone(&self.syncing_broadcast_checks);
        let callback = Rc::clone(&self.broadcast_toggled_callback);
        broadcast_check.connect_toggled(move |check| {
            if syncing.get() {
                return;
            }
            if let Some(ref callback) = *callback.borrow() {
                callback(panel_id, check.is_active());
            }
        });
        header.append(&broadcast_check);
        self.broadcast_checks
            .borrow_mut()
            .insert(panel_id, broadcast_check);

        header
    }

    /// Whether a panel's header should be shown: when labels are enabled, and
    /// also while it carries a visible Broadcast check box. A panel without
    /// one (empty, or an embedded viewer) keeps following the labels setting.
    fn header_wanted(&self, panel_id: PanelId) -> bool {
        self.show_labels.get()
            || self
                .broadcast_checks
                .borrow()
                .get(&panel_id)
                .is_some_and(WidgetExt::is_visible)
    }

    /// Sets the callback for a panel's Broadcast check box.
    pub fn set_broadcast_toggled_callback<F>(&self, callback: F)
    where
        F: Fn(PanelId, bool) + 'static,
    {
        *self.broadcast_toggled_callback.borrow_mut() = Some(Box::new(callback));
    }

    /// Shows or hides the Broadcast check boxes and sets their state.
    ///
    /// `included` answers, for a panel, whether it takes part in the broadcast;
    /// `None` means the panel cannot (it is empty, or holds an embedded viewer)
    /// and gets no check box. With `active` false every check box is hidden and
    /// the headers go back to following the labels setting alone.
    pub fn set_broadcast_controls(&self, active: bool, included: impl Fn(PanelId) -> Option<bool>) {
        self.syncing_broadcast_checks.set(true);
        for (panel_id, check) in self.broadcast_checks.borrow().iter() {
            match included(*panel_id).filter(|_| active) {
                Some(included) => {
                    check.set_active(included);
                    check.set_visible(true);
                }
                None => check.set_visible(false),
            }
        }
        self.syncing_broadcast_checks.set(false);
        // Headers that were hidden by the labels setting have to appear now,
        // and disappear again afterwards.
        self.set_labels_visible(self.show_labels.get());
    }

    /// Sets the text content of a panel's header label.
    ///
    /// Call this after placing a session in a panel so the header shows the
    /// connection name and protocol. When `name` is `None`, the header is
    /// hidden for that panel (e.g. when the panel is empty).
    pub fn set_panel_label(&self, panel_id: PanelId, name: Option<&str>, protocol: Option<&str>) {
        let headers = self.panel_headers.borrow();
        if let Some(header) = headers.get(&panel_id) {
            if let Some(name) = name {
                // Find the name label (first child)
                if let Some(name_widget) = header.first_child()
                    && let Some(name_label) = name_widget.downcast_ref::<Label>()
                {
                    name_label.set_label(name);
                }
                // Find the protocol label (second child)
                if let Some(name_widget) = header.first_child()
                    && let Some(next) = name_widget.next_sibling()
                    && let Some(proto_label) = next.downcast_ref::<Label>()
                {
                    proto_label.set_label(protocol.unwrap_or(""));
                }
                // The name label ellipsizes in a narrow pane, so the tooltip
                // carries the full name; on a drag handle the drag hint follows
                // it (issue #355).
                let tooltip = if header.has_css_class(DRAG_HANDLE_CSS_CLASS) {
                    format!("{name}\n{}", drag_hint())
                } else {
                    name.to_owned()
                };
                header.set_tooltip_text(Some(&tooltip));
                // A screen reader hears which session the check box is for;
                // the visible "Broadcast" stays part of the name.
                if let Some(check) = self.broadcast_checks.borrow().get(&panel_id) {
                    check.update_property(&[gtk4::accessible::Property::Label(&i18n_f(
                        "Broadcast: {}",
                        &[name],
                    ))]);
                }
                // Show header only if labels are globally enabled, or while
                // it carries a broadcast check box
                header.set_visible(self.header_wanted(panel_id));
                // A session moved into this panel brings its own eye, in the
                // header or over the pane, whichever is showing.
                self.sync_view_only_icon(panel_id);
            } else {
                // No session — hide the header regardless of global flag, and
                // drop the old name: `set_labels_visible` shows any header
                // whose name is set, and an empty panel must stay without one.
                if let Some(name_widget) = header.first_child()
                    && let Some(name_label) = name_widget.downcast_ref::<Label>()
                {
                    name_label.set_label("");
                }
                header.set_visible(false);
                self.sync_view_only_icon(panel_id);
            }
        }
    }

    /// Records which of this layout's sessions are View Only and redraws the
    /// eye in every pane header.
    ///
    /// Told by the notebook whenever the tab title is re-derived, from the
    /// same View Only state the tab indicators read, so a pane header and a
    /// tab never disagree about a session. A pane whose header is hidden keeps
    /// the icon hidden with it.
    pub fn set_view_only_sessions(&self, sessions: &[uuid::Uuid]) {
        {
            let mut stored = self.view_only_sessions.borrow_mut();
            stored.clear();
            stored.extend(sessions.iter().copied());
        }
        let panels: Vec<PanelId> = self.view_only_icons.borrow().keys().copied().collect();
        for panel_id in panels {
            self.sync_view_only_icon(panel_id);
        }
    }

    /// Shows a panel's eye when the session it holds is View Only: in the
    /// header while the header is shown, over the pane while it is hidden, never
    /// both.
    ///
    /// The overlay copy exists because "Show connection name in split panes"
    /// hides the header, and the split tab shows its split colour rather than
    /// an eye, so a hidden header left a View Only pane unmarked. Showing the
    /// header for it instead would resize an RDP/VNC pane on every toggle, and
    /// an RDP resize can reconnect (`RdpConfig::resize_needs_reconnect`).
    ///
    /// Call it after anything that changes a header's visibility or the session
    /// a panel holds.
    fn sync_view_only_icon(&self, panel_id: PanelId) {
        let on = self.get_panel_session(panel_id).is_some_and(|session| {
            self.view_only_sessions
                .borrow()
                .contains(&session.as_uuid())
        });
        // The header's own flag, not `is_visible`, which also reads every
        // parent: a sync while the split is not on screen would otherwise
        // turn the badge on, and both eyes would show once it is.
        let header_shown = self
            .panel_headers
            .borrow()
            .get(&panel_id)
            .is_some_and(WidgetExt::get_visible);
        if let Some(icon) = self.view_only_icons.borrow().get(&panel_id) {
            icon.set_visible(on);
        }
        if let Some(badge) = self.view_only_badges.borrow().get(&panel_id) {
            badge.set_visible(on && !header_shown);
        }
    }

    /// Toggles visibility of all panel headers.
    ///
    /// Called when the user changes the "Show connection name in split panes"
    /// setting. Only headers with a label text set are shown.
    pub fn set_labels_visible(&self, visible: bool) {
        self.show_labels.set(visible);
        for (panel_id, header) in self.panel_headers.borrow().iter() {
            // Only show if the header has text (i.e. a session is placed)
            if self.header_wanted(*panel_id) {
                if let Some(name_widget) = header.first_child()
                    && let Some(name_label) = name_widget.downcast_ref::<Label>()
                {
                    header.set_visible(!name_label.label().is_empty());
                }
            } else {
                header.set_visible(false);
            }
        }
        // A header that appeared or went away moves the eye with it.
        let panels: Vec<PanelId> = self.panel_headers.borrow().keys().copied().collect();
        for panel_id in panels {
            self.sync_view_only_icon(panel_id);
        }
    }

    /// Hides or shows the hover-reveal corner controls on all panels (#374).
    ///
    /// Called when the user changes "Hide hover controls in split panes" in
    /// settings. Independent of [`Self::set_labels_visible`]: the pane headers
    /// and the hover controls have separate switches and neither hides the
    /// other. `hidden == false` (default) shows the reveal arrow.
    pub fn set_hover_controls_hidden(&self, hidden: bool) {
        self.hide_hover_controls.set(hidden);
        for container in self.panel_reveal_containers.borrow().values() {
            container.set_visible(!hidden);
        }
    }

    /// Builds the auto-hide corner buttons for an occupied split panel.
    ///
    /// Returns a container with a small reveal arrow (vertical centre of the
    /// right edge) that shows the actual close/detach buttons on hover. The
    /// buttons fade in/out to avoid conflicting with the session toolbar that
    /// owns the top edge, or with window controls.
    fn panel_corner_buttons_autohide(&self, panel_id: PanelId) -> (GtkBox, Revealer) {
        // Positioned at the RIGHT edge, vertically CENTRED — not the top-right
        // corner. The top edge is owned by the viewer's session toolbar (RDP
        // Copy/Paste/Autotype/Ctrl+Alt+Del and its "⋯" overflow menu), whose
        // most important actions sit at its right end. A top-right placement
        // put this reveal arrow directly on top of that overflow menu, in a
        // split pane and — because every pane, including a lone fullscreen one,
        // gets this overlay — in fullscreen too, making Ctrl+Alt+Del and the
        // overflow menu nearly unclickable. Dropping to the vertical centre of
        // the right edge takes these pane controls off the contested top edge
        // entirely: the toolbar owns the top, the pane controls own the
        // mid-right, and they no longer compete. (The name "corner" is kept for
        // continuity; the controls are now a mid-right OSD island.)
        let container = GtkBox::new(Orientation::Horizontal, 0);
        container.set_halign(Align::End);
        container.set_valign(Align::Center);

        // The actual action buttons inside a revealer
        let buttons = self.panel_corner_buttons(panel_id);
        let revealer = Revealer::new();
        revealer.set_transition_type(gtk4::RevealerTransitionType::Crossfade);
        revealer.set_transition_duration(150);
        revealer.set_reveal_child(false);
        revealer.set_child(Some(&buttons));

        // Small arrow that triggers reveal on hover
        let reveal_arrow = Button::from_icon_name("pan-start-symbolic");
        reveal_arrow.add_css_class("flat");
        reveal_arrow.add_css_class("circular");
        reveal_arrow.add_css_class("panel-reveal-arrow");
        // 44px is the GNOME HIG minimum pointer/touch target (the sibling
        // reveal handle in embedded_toolbar_overflow.rs uses the same floor via
        // its TOUCH_TARGET_PX constant). The 16px symbolic icon stays visually
        // small inside the circular button; only the clickable area grows.
        reveal_arrow.set_size_request(44, 44);
        reveal_arrow.set_tooltip_text(Some(&i18n("Show pane actions")));
        reveal_arrow.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Show pane actions",
        ))]);

        // Click the arrow to toggle reveal
        let rev_for_click = revealer.clone();
        reveal_arrow.connect_clicked(move |_| {
            rev_for_click.set_reveal_child(!rev_for_click.reveals_child());
        });

        // Hover over the arrow reveals buttons
        let arrow_motion = EventControllerMotion::new();
        let rev_for_enter = revealer.clone();
        arrow_motion.connect_enter(move |_, _, _| {
            rev_for_enter.set_reveal_child(true);
        });
        reveal_arrow.add_controller(arrow_motion);

        // Hover over the buttons keeps them visible; leaving hides after delay
        let buttons_motion = EventControllerMotion::new();
        let rev_for_buttons = revealer.clone();
        buttons_motion.connect_leave(move |_| {
            // Hide after a short delay so the user can move between buttons
            let rev = rev_for_buttons.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
                // Only hide if the revealer still exists and is revealed
                if rev.parent().is_some() {
                    rev.set_reveal_child(false);
                }
            });
        });
        buttons.add_controller(buttons_motion);

        // Also hide when pointer leaves the arrow (if not over buttons)
        let arrow_leave_motion = EventControllerMotion::new();
        let rev_for_leave = revealer.clone();
        let buttons_ref = buttons.clone();
        arrow_leave_motion.connect_leave(move |_| {
            // Schedule hide — will be cancelled if pointer enters buttons
            let rev = rev_for_leave.clone();
            let btns = buttons_ref.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                // Check if pointer is now over buttons (they'll have their own enter)
                if rev.parent().is_some() && !btns.has_css_class("pointer-in") {
                    rev.set_reveal_child(false);
                }
            });
        });
        reveal_arrow.add_controller(arrow_leave_motion);

        // Track pointer-in state on buttons to prevent premature hide
        let buttons_enter_motion = EventControllerMotion::new();
        let btns_for_enter = buttons.clone();
        buttons_enter_motion.connect_enter(move |_, _, _| {
            btns_for_enter.add_css_class("pointer-in");
        });
        let btns_for_leave = buttons.clone();
        buttons_enter_motion.connect_leave(move |_| {
            btns_for_leave.remove_css_class("pointer-in");
        });
        buttons.add_controller(buttons_enter_motion);

        container.append(&revealer);
        container.append(&reveal_arrow);

        (container, revealer)
    }

    /// Builds the corner button strip overlaid on an occupied panel.
    ///
    /// Two actions, ordered least destructive first per the GNOME HIG:
    /// "Move to Own Tab" hands the session back to its own tab with the
    /// connection intact (issue #252), and the close (×) button terminates it.
    /// Both go through the bridge callbacks, which focus this panel before
    /// activating the matching window action — the actions operate on the
    /// focused pane, and a click on a button never reaches the panel's own
    /// focus gesture.
    fn panel_corner_buttons(&self, panel_id: PanelId) -> GtkBox {
        // Stacked vertically, one under another, now that these controls live
        // at the vertical centre of the right edge: a vertical strip hugs that
        // edge instead of reaching across the top of the pane. HIG order is kept
        // — the non-destructive action (Move to Own Tab) on top, the
        // destructive Close at the bottom.
        let buttons = GtkBox::new(Orientation::Vertical, 0);
        buttons.set_halign(Align::End);
        buttons.set_valign(Align::Center);

        let pop_button = Button::builder()
            .icon_name("tab-new-symbolic")
            .tooltip_text(i18n(
                "Remove this session from the split and show it in its own tab",
            ))
            .build();
        pop_button.add_css_class("flat");
        pop_button.add_css_class("circular");
        pop_button.add_css_class("panel-close-button");
        pop_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Move to Own Tab"))]);
        let pop_callback_ref = Rc::clone(&self.pop_panel_callback);
        pop_button.connect_clicked(move |_| {
            if let Some(ref callback) = *pop_callback_ref.borrow() {
                callback(panel_id);
            }
        });
        buttons.append(&pop_button);

        let detach_button = Button::builder()
            .icon_name("window-new-symbolic")
            .tooltip_text(i18n(
                "Move this session out of the split into its own window",
            ))
            .build();
        detach_button.add_css_class("flat");
        detach_button.add_css_class("circular");
        detach_button.add_css_class("panel-close-button");
        detach_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Move to New Window",
        ))]);
        let detach_callback_ref = Rc::clone(&self.detach_panel_callback);
        detach_button.connect_clicked(move |_| {
            if let Some(ref callback) = *detach_callback_ref.borrow() {
                callback(panel_id);
            }
        });
        buttons.append(&detach_button);

        let close_button = Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(i18n("Close Pane"))
            .build();
        close_button.add_css_class("flat");
        close_button.add_css_class("circular");
        close_button.add_css_class("panel-close-button");
        close_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Close Pane"))]);
        let close_callback_ref = Rc::clone(&self.close_panel_callback);
        // The hover reveal buttons are overlaid only on an OCCUPIED pane
        // (set_panel_content); an empty pane uses create_empty_placeholder's
        // own X. So this close always terminates a live session, and because
        // the reveal arrow is a single fragile hover-then-click gesture (unlike
        // the header menu's deliberate right-click → item), it is guarded by a
        // confirmation so a stray click does not drop a connection (issue
        // #374). The header-menu and sidebar close paths are two deliberate
        // clicks and are intentionally NOT confirmed.
        let model_for_close = Rc::clone(&self.model);
        close_button.connect_clicked(move |button| {
            let has_session = model_for_close
                .borrow()
                .get_panel_session(panel_id)
                .is_some();
            let close_callback_ref = Rc::clone(&close_callback_ref);
            let do_close = move || {
                if let Some(ref callback) = *close_callback_ref.borrow() {
                    callback(panel_id);
                }
            };
            if !has_session {
                do_close();
                return;
            }
            let dialog = adw::AlertDialog::new(
                Some(&i18n("Close this pane?")),
                Some(&i18n(
                    "The session in this pane will be disconnected and closed.",
                )),
            );
            dialog.add_response("cancel", &i18n("Cancel"));
            dialog.add_response("close", &i18n("Close"));
            dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            dialog.connect_response(None, move |_, response| {
                if response == "close" {
                    do_close();
                }
            });
            dialog.present(Some(button));
        });
        buttons.append(&close_button);

        buttons
    }

    /// Clears the content of a panel and shows the empty placeholder.
    pub fn clear_panel(&self, panel_id: PanelId) {
        if let Some(panel_widget) = self.panel_widgets.borrow().get(&panel_id).cloned() {
            // Remove all children except the pane header (issue #277).
            let mut child = panel_widget.first_child();
            while let Some(c) = child {
                let next = c.next_sibling();
                if !c.has_css_class("split-pane-header") {
                    panel_widget.remove(&c);
                }
                child = next;
            }
            let placeholder = self.create_empty_placeholder(panel_id);
            panel_widget.append(&placeholder);
        }
    }

    /// Checks if a rebuild is needed and performs it.
    ///
    /// This is called after close button callbacks have requested a rebuild.
    /// Returns true if a rebuild was performed.
    pub fn check_and_rebuild(&mut self) -> bool {
        if *self.needs_rebuild.borrow() {
            *self.needs_rebuild.borrow_mut() = false;
            self.rebuild_widgets();
            true
        } else {
            false
        }
    }

    /// Rebuilds the widget tree from the model.
    pub fn rebuild_widgets(&mut self) {
        while let Some(child) = self.root_widget.first_child() {
            self.root_widget.remove(&child);
        }
        self.panel_widgets.borrow_mut().clear();
        self.panel_headers.borrow_mut().clear();
        self.broadcast_checks.borrow_mut().clear();
        self.view_only_icons.borrow_mut().clear();
        self.view_only_badges.borrow_mut().clear();
        self.panel_reveal_containers.borrow_mut().clear();
        self.paned_widgets.clear();

        let model = self.model.borrow();
        if model.is_split() {
            let root_node = model.root().cloned();
            drop(model); // Release borrow before building widgets
            if let Some(node) = root_node {
                let widget = self.build_node_widget(&node);
                self.root_widget.append(&widget);
            }
        } else {
            let panel_id = model.panel_ids()[0];
            drop(model); // Release borrow before building widgets
            let panel_widget = self.create_panel_widget(panel_id);
            self.panel_widgets
                .borrow_mut()
                .insert(panel_id, panel_widget.clone());
            self.root_widget.append(&panel_widget);
        }

        self.update_focus_styling();
    }

    fn build_node_widget(&mut self, node: &PanelNode) -> gtk4::Widget {
        match node {
            PanelNode::Leaf(leaf) => {
                let panel_widget = self.create_panel_widget(leaf.id);
                self.panel_widgets
                    .borrow_mut()
                    .insert(leaf.id, panel_widget.clone());
                panel_widget.upcast()
            }
            PanelNode::Split(split) => self.build_split_widget(split),
        }
    }

    fn build_split_widget(&mut self, split: &SplitNode) -> gtk4::Widget {
        let orientation = match split.direction {
            SplitDirection::Horizontal => Orientation::Vertical,
            SplitDirection::Vertical => Orientation::Horizontal,
        };

        let paned = Paned::new(orientation);
        paned.set_hexpand(true);
        paned.set_vexpand(true);

        // Set resize behavior for equal split
        paned.set_resize_start_child(true);
        paned.set_resize_end_child(true);
        // Allow children to shrink below their natural minimum size so
        // that the 50/50 split position is honoured even when one child
        // (e.g. the empty placeholder StatusPage) requests a large
        // minimum allocation.
        paned.set_shrink_start_child(true);
        paned.set_shrink_end_child(true);

        let first_widget = self.build_node_widget(&split.first);
        let second_widget = self.build_node_widget(&split.second);

        paned.set_start_child(Some(&first_widget));
        paned.set_end_child(Some(&second_widget));

        // Use the model's fractional position (0.0-1.0) to set the
        // initial divider position once the widget has a valid size.
        // A one-shot flag ensures we only apply the initial position
        // once, after which the user's manual adjustments take over.
        let target_fraction = split.position;
        let position_set = Rc::new(Cell::new(false));
        let position_set_for_map = Rc::clone(&position_set);
        let paned_weak = paned.downgrade();
        paned.connect_map(move |_| {
            if position_set_for_map.get() {
                return;
            }
            let paned_weak_inner = paned_weak.clone();
            let flag = Rc::clone(&position_set_for_map);
            // Poll until the Paned has a non-zero allocation.  The
            // first idle callback often fires before nested Paned
            // widgets receive their final size, so we retry a few
            // times with a short interval.
            glib::timeout_add_local(std::time::Duration::from_millis(10), move || {
                if flag.get() {
                    return glib::ControlFlow::Break;
                }
                if let Some(p) = paned_weak_inner.upgrade() {
                    let size = if p.orientation() == Orientation::Horizontal {
                        p.width()
                    } else {
                        p.height()
                    };
                    if size > 0 {
                        let pos = (f64::from(size) * target_fraction).round() as i32;
                        p.set_position(pos);
                        flag.set(true);
                        return glib::ControlFlow::Break;
                    }
                } else {
                    // Widget was dropped — stop polling
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        });

        // Save user-dragged divider positions back to the model.
        // Identify this split by the first panel ID in its first
        // child subtree.
        let first_panel_id = split.first.first_panel().id;
        let model_for_notify = Rc::clone(&self.model);
        let position_set_for_notify = Rc::clone(&position_set);
        paned.connect_notify_local(Some("position"), move |p, _| {
            // Only save after the initial position has been applied
            if !position_set_for_notify.get() {
                return;
            }
            let size = if p.orientation() == Orientation::Horizontal {
                p.width()
            } else {
                p.height()
            };
            if size > 0 {
                let fraction = f64::from(p.position()) / f64::from(size);
                model_for_notify
                    .borrow_mut()
                    .update_split_position(first_panel_id, fraction);
            }
        });

        self.paned_widgets.push(paned.clone());
        paned.upcast()
    }

    /// Creates a panel widget with proper expansion and color border styling.
    ///
    /// The panel widget is a `GtkBox` container that:
    /// - Expands horizontally and vertically to fill available space
    /// - Has a CSS class `split-panel` for base styling
    /// - Has a color-specific CSS class based on the layout's `ColorId` (e.g., `split-panel-color-0`)
    /// - Contains either an empty placeholder or occupied placeholder based on panel state
    /// - Has a drop target configured for drag-and-drop operations
    /// - Has a drag source configured for occupied panels
    ///
    /// # Color Border Styling
    ///
    /// When the layout has a `ColorId` assigned, the panel receives a CSS class
    /// `split-panel-color-N` where N is the color index (0-5). This allows CSS
    /// to apply colored borders to visually identify panels belonging to the
    /// same split container.
    fn create_panel_widget(&self, panel_id: PanelId) -> GtkBox {
        let container = GtkBox::new(Orientation::Vertical, 0);

        // Set up proper expansion to fill available space
        container.set_hexpand(true);
        container.set_vexpand(true);

        // Allow the panel to shrink to zero so that gtk::Paned can honour
        // the 50 % split position even when one child (e.g. the empty
        // placeholder StatusPage) has a large natural minimum size.
        container.set_size_request(0, 0);

        // Apply base panel styling
        container.add_css_class("split-panel");

        // Accessibility: label the panel for screen readers
        container.update_property(&[gtk4::accessible::Property::Label(&i18n("Terminal pane"))]);

        // Apply color border styling based on ColorId
        // The CSS class format is `split-panel-color-N` where N is the color index
        if let Some(color_id) = self.model.borrow().color_id() {
            let color_class = format!("split-panel-color-{}", color_id.index());
            container.add_css_class(&color_class);
        }

        // Prepend a compact connection name header (issue #277).
        // Visibility follows the show_labels flag (set_labels_visible).
        let header = self.create_pane_header(panel_id);
        container.append(&header);
        // Keep a clone to use as the drag handle below before the header is
        // moved into panel_headers (issue #355).
        let header_for_drag = header.clone();
        self.panel_headers.borrow_mut().insert(panel_id, header);

        // Set up drop target for drag-and-drop operations
        // Drop target with visual feedback
        self.setup_drop_target(panel_id, &container);

        // Handle both empty and occupied panel states
        if let Some(session_id) = self.model.borrow().get_panel_session(panel_id) {
            // Set up drag source for occupied panels. The drag source lives on
            // the pane HEADER, not the whole container: the session widget
            // inside the container (a VTE terminal, or an RDP/VNC DrawingArea)
            // grabs button-press in the default bubble phase, so a drag source
            // on the container never saw the gesture start and "Drag to move"
            // did nothing (issue #355). The header is a plain label box with no
            // competing input and is visible by default (#355), so it works as
            // a dedicated drag handle.
            self.setup_drag_source(panel_id, session_id, &container, &header_for_drag);

            // Set up context menu on the pane HEADER (issue #374). Attaching it
            // to the header rather than the container keeps VTE's own native
            // Copy/Paste right-click menu intact over the terminal content,
            // while still giving the pane Reconnect / Move to Own Tab /
            // Remove Split / Close Connection.
            self.setup_panel_context_menu(panel_id, session_id, &header_for_drag, &container);

            let placeholder = self.create_occupied_placeholder();
            container.append(&placeholder);
        } else {
            let placeholder = self.create_empty_placeholder(panel_id);
            container.append(&placeholder);
        }

        container
    }

    /// Sets up a drag source on an occupied panel's header handle.
    ///
    /// This method configures a `gtk4::DragSource` on the pane HEADER to:
    /// - Provide the session ID as drag data (serialized as string)
    /// - Add visual feedback during drag (CSS class `dragging`) on the panel
    /// - Handle removal from source after successful drop
    ///
    /// The drag source is attached to `handle` (the pane header) rather than
    /// `widget` (the panel container) because the session widget inside the
    /// container claims button-press in the default bubble phase, which stopped
    /// the container-level drag source from ever starting a drag (issue #355).
    ///
    /// # Arguments
    ///
    /// * `panel_id` - The ID of the panel being dragged
    /// * `session_id` - The session ID in the panel
    /// * `widget` - The panel container (receives the `dragging` CSS feedback)
    /// * `handle` - The pane header that acts as the drag handle
    fn setup_drag_source(
        &self,
        panel_id: PanelId,
        session_id: SessionId,
        widget: &GtkBox,
        handle: &GtkBox,
    ) {
        let drag_source = gtk4::DragSource::new();
        drag_source.set_actions(gdk::DragAction::MOVE);

        // Prepare the drag data - session ID as string
        let session_str = session_id.to_string();
        drag_source.connect_prepare(move |_source, _x, _y| {
            let value = glib::Value::from(&session_str);
            let content = gdk::ContentProvider::for_value(&value);
            Some(content)
        });

        // Visual feedback: add CSS class when drag starts
        // Visual feedback during drag
        let widget_for_begin = widget.clone();
        drag_source.connect_drag_begin(move |_source, _drag| {
            widget_for_begin.add_css_class("dragging");
            tracing::debug!("Started dragging panel {panel_id} with session {session_id}");
        });

        // Remove CSS class when drag ends and handle source cleanup
        let widget_for_end = widget.clone();
        let model_for_end = Rc::clone(&self.model);
        let needs_rebuild_for_end = Rc::clone(&self.needs_rebuild);
        drag_source.connect_drag_end(move |_source, _drag, delete_data| {
            widget_for_end.remove_css_class("dragging");

            // If delete_data is true, the drop was successful and we should clear the source panel
            if delete_data {
                tracing::debug!("Drag ended successfully, clearing source panel {panel_id}");
                // Clear the session from the source panel
                // Note: The actual removal is handled by the drop target, but we need to
                // signal a rebuild to update the UI
                if model_for_end.borrow().get_panel_session(panel_id).is_some() {
                    // The session is still in this panel, which means the drop was to a
                    // different location. We don't need to do anything here as the drop
                    // handler will have already updated the model.
                    *needs_rebuild_for_end.borrow_mut() = true;
                }
            }
        });

        // A cancelled drag is the third outcome next to begin and end, and the
        // only one that would otherwise leave no trace when a drag "does
        // nothing" (issue #355).
        drag_source.connect_drag_cancel(move |_source, _drag, reason| {
            tracing::debug!(%panel_id, %session_id, ?reason, "Split pane drag cancelled");
            false
        });

        // Mark the header as a handle: the tooltip set by `set_panel_label`
        // appends the drag hint only to headers carrying this class, and the
        // grab cursor shows that the header can be picked up.
        handle.add_css_class(DRAG_HANDLE_CSS_CLASS);
        handle.set_cursor_from_name(Some("grab"));
        handle.set_tooltip_text(Some(&drag_hint()));

        handle.add_controller(drag_source);
    }

    /// Sets up a right-click (and touch long-press) context menu on a split
    /// pane's **header**, not its content container.
    ///
    /// The menu is [`pane_menu_model`]: Reconnect (ended sessions only),
    /// Broadcast, Move to Own Tab (guests only), Move to New Window, Remove
    /// Split and Close Connection. It is attached to the header widget rather than the panel
    /// container because the session widget inside the container (a VTE
    /// terminal, or an RDP/VNC `DrawingArea`) claims button-press in the
    /// default bubble phase, so a secondary-click gesture on the container
    /// never fired over the content — and worse, moving the gesture into the
    /// capture phase to beat the terminal would swallow VTE's own native
    /// Copy/Paste context menu (the #84 regression). The header is a plain
    /// label box with no competing input, so a bubble-phase gesture there is
    /// safe and leaves the terminal's own menu intact (issue #374).
    ///
    /// A `GestureLongPress` mirrors the right-click for touch, per the GNOME
    /// HIG requirement to pair long-press with every right-click menu.
    ///
    /// A keyboard route is also installed on the pane **container** (Shift+F10
    /// and the Menu key), and the action group is inserted on the container as
    /// well as the header. This matters because the header is hidden
    /// (`set_visible(false)`) when connection-name labels are off: without a
    /// container-level route the pane's Close / Move to Own Tab actions would
    /// be reachable only through the hover reveal controls — a hover-only
    /// affordance with no keyboard or touch path (GNOME HIG violation, and
    /// unreachable entirely when hover controls are also hidden). The container
    /// is always present and focusable, so the keyboard menu works regardless of
    /// header or hover-control visibility (issues #374, SPLIT-01/02).
    ///
    /// # Arguments
    ///
    /// * `panel_id` - The ID of the panel
    /// * `session_id` - The session ID in the panel
    /// * `header` - The pane header widget to attach the pointer gestures to
    /// * `container` - The pane container, host of the keyboard route and a
    ///   mirror of the action group so it works when the header is hidden
    fn setup_panel_context_menu(
        &self,
        panel_id: PanelId,
        session_id: SessionId,
        header: &GtkBox,
        container: &GtkBox,
    ) {
        let widget = header;
        // Create action group for the panel
        let action_group = gio::SimpleActionGroup::new();

        // Both items delegate to the bridge callbacks, exactly like the panel's
        // corner buttons: the callback focuses this panel and then activates the
        // window action, which owns the full teardown (colour release, UUID maps,
        // widget reparenting, `session_split_bridges` bookkeeping).
        //
        // They used to mutate `SplitLayoutModel` directly and set
        // `needs_rebuild`, but nothing outside this file ever polled that flag
        // (`check_and_rebuild` had no callers), so the model desynchronised from
        // both the widget tree and the bridge's maps and neither item did
        // anything visible — the cause of issue #252's "Move to New Tab" doing
        // nothing.
        let pop_action = gio::SimpleAction::new("move-to-tab", None);
        let pop_callback_ref = Rc::clone(&self.pop_panel_callback);
        pop_action.connect_activate(move |_, _| {
            tracing::debug!(
                "Context menu: Move to Own Tab for panel {panel_id} with session {session_id}"
            );
            if let Some(ref callback) = *pop_callback_ref.borrow() {
                callback(panel_id);
            }
        });
        action_group.add_action(&pop_action);

        let detach_action = gio::SimpleAction::new("detach-to-window", None);
        let detach_callback_ref = Rc::clone(&self.detach_panel_callback);
        detach_action.connect_activate(move |_, _| {
            tracing::debug!(
                "Context menu: Move to New Window for panel {panel_id} with session {session_id}"
            );
            if let Some(ref callback) = *detach_callback_ref.borrow() {
                callback(panel_id);
            }
        });
        action_group.add_action(&detach_action);

        let reconnect_action = gio::SimpleAction::new("reconnect", None);
        let reconnect_callback_ref = Rc::clone(&self.reconnect_panel_callback);
        reconnect_action.connect_activate(move |_, _| {
            tracing::debug!(
                "Context menu: Reconnect for panel {panel_id} with session {session_id}"
            );
            if let Some(ref callback) = *reconnect_callback_ref.borrow() {
                callback(panel_id);
            }
        });
        action_group.add_action(&reconnect_action);

        let close_action = gio::SimpleAction::new("close", None);
        let close_callback_ref = Rc::clone(&self.close_panel_callback);
        close_action.connect_activate(move |_, _| {
            tracing::debug!("Context menu: Close Connection for panel {panel_id}");
            if let Some(ref callback) = *close_callback_ref.borrow() {
                callback(panel_id);
            }
        });
        action_group.add_action(&close_action);

        // The header's Broadcast check box as a menu item. A terminal keeps Tab
        // for itself, so this is the keyboard route to the check box; it is
        // offered only while the check box is shown.
        let broadcast_check = self.broadcast_checks.borrow().get(&panel_id).cloned();
        if let Some(ref check) = broadcast_check {
            action_group.add_action(&gio::PropertyAction::new("broadcast", check, "active"));
        }
        let broadcast_check = broadcast_check.map(|check| check.downgrade());

        // Insert the action group into the widget
        widget.insert_action_group("panel", Some(&action_group));

        // One menu model for every route, built on each open from the pane's
        // current session, so Reconnect follows the session's state and the
        // owner/guest split is never stale. The Reconnect action is enabled to
        // match, so nothing can trigger it on a live session.
        let model_for_menu = Rc::clone(&self.model);
        let state_provider = Rc::clone(&self.pane_menu_state_provider);
        let reconnect_for_menu = reconnect_action.clone();
        let build_menu: Rc<dyn Fn() -> gio::Menu> = Rc::new(move || {
            let session = model_for_menu
                .borrow()
                .get_panel_session(panel_id)
                .unwrap_or(session_id);
            let provider = state_provider.borrow().clone();
            let mut state = provider
                .map(|provider| provider(session))
                .unwrap_or_default();
            state.shows_broadcast = broadcast_check
                .as_ref()
                .and_then(glib::WeakRef::upgrade)
                .is_some_and(|check| check.is_visible());
            reconnect_for_menu.set_enabled(state.is_disconnected);
            pane_menu_model(state)
        });

        // Shared menu opener used by both the secondary-click gesture and the
        // touch long-press gesture. A popover is created fresh on each open to
        // avoid GTK popup-grab issues when reusing one across clicks.
        let widget_for_menu = widget.clone();
        let build_for_pointer = Rc::clone(&build_menu);
        let open_menu: Rc<dyn Fn(f64, f64)> = Rc::new(move |x: f64, y: f64| {
            // Close any previously open context menu (sidebar or split view)
            crate::sidebar_ui::close_active_popover();

            let menu = build_for_pointer();

            // Create popover dynamically for this open
            let popover = gtk4::PopoverMenu::from_model(Some(&menu));
            popover.set_parent(&widget_for_menu);
            popover.set_has_arrow(true);
            popover.set_autohide(true);

            // Position the popover at the pointer / long-press location
            let rect = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
            popover.set_pointing_to(Some(&rect));

            // Track as active popover
            crate::sidebar_ui::set_active_popover(popover.upcast_ref::<gtk4::Popover>());

            popover.popup();

            // Clean up popover when closed
            let widget_weak = widget_for_menu.downgrade();
            popover.connect_closed(move |pop| {
                crate::sidebar_ui::clear_active_popover(pop.upcast_ref::<gtk4::Popover>());
                if widget_weak.upgrade().is_some() {
                    pop.unparent();
                }
            });
        });

        // Secondary-button (right-click) gesture — bubble phase is enough on
        // the header, which has no terminal child competing for the event.
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(gdk::BUTTON_SECONDARY);
        let open_for_click = Rc::clone(&open_menu);
        gesture.connect_pressed(move |gesture, _n_press, x, y| {
            open_for_click(x, y);
            gesture.set_state(gtk4::EventSequenceState::Claimed);
        });
        widget.add_controller(gesture);

        // Touch long-press mirrors the right-click, per the GNOME HIG rule that
        // every right-click context menu has a long-press equivalent on touch
        // (issue #374). Touch-only so a mouse press-and-hold still selects.
        let long_press = gtk4::GestureLongPress::new();
        long_press.set_touch_only(true);
        let open_for_long = Rc::clone(&open_menu);
        long_press.connect_pressed(move |gesture, x, y| {
            open_for_long(x, y);
            gesture.set_state(gtk4::EventSequenceState::Claimed);
        });
        widget.add_controller(long_press);

        // Keyboard + hidden-header route (SPLIT-01/02). Mirror the action group
        // onto the container so `panel.*` resolves from the focused content, and
        // bind Shift+F10 and the Menu key to open the same menu anchored to the
        // container (which, unlike the header, is always visible and focusable).
        container.insert_action_group("panel", Some(&action_group));
        container.set_focusable(true);

        let container_for_menu = container.clone();
        let open_from_keyboard: Rc<dyn Fn()> = Rc::new(move || {
            crate::sidebar_ui::close_active_popover();

            let menu = build_menu();

            let popover = gtk4::PopoverMenu::from_model(Some(&menu));
            popover.set_parent(&container_for_menu);
            popover.set_has_arrow(true);
            popover.set_autohide(true);

            // Anchor to the top-centre of the pane rather than a pointer point.
            let w = container_for_menu.width();
            let rect = gdk::Rectangle::new(w / 2, 0, 1, 1);
            popover.set_pointing_to(Some(&rect));

            crate::sidebar_ui::set_active_popover(popover.upcast_ref::<gtk4::Popover>());
            popover.popup();

            let popover_weak = popover.downgrade();
            popover.connect_closed(move |pop| {
                crate::sidebar_ui::clear_active_popover(pop.upcast_ref::<gtk4::Popover>());
                if popover_weak.upgrade().is_some() {
                    pop.unparent();
                }
            });
        });

        let shortcuts = gtk4::ShortcutController::new();
        shortcuts.set_scope(gtk4::ShortcutScope::Local);
        for trigger in ["<Shift>F10", "Menu"] {
            let opener = Rc::clone(&open_from_keyboard);
            let action = gtk4::CallbackAction::new(move |_, _| {
                opener();
                gtk4::glib::Propagation::Stop
            });
            if let Some(trig) = gtk4::ShortcutTrigger::parse_string(trigger) {
                shortcuts.add_shortcut(gtk4::Shortcut::new(Some(trig), Some(action)));
            }
        }
        container.add_controller(shortcuts);
    }

    /// Creates the empty panel placeholder widget with close button and select tab button.
    ///
    /// The placeholder consists of:
    /// - An `adw::StatusPage` with instructions for selecting a tab
    /// - A "Select Tab" button below the status page for choosing a session
    /// - A close button (X) in the top-right corner using `gtk4::Overlay`
    /// - The close button triggers panel removal when clicked
    ///
    /// The status page has a fixed size (a 128 px icon, a large title, two pill
    /// buttons), which a small pane cuts off. An `adw::BreakpointBin` scales it
    /// with the pane, by the pane's own size: below
    /// [`EMPTY_PANE_COMPACT_SP`] the page is libadwaita's `.compact` one with no
    /// icon and no description, and below [`EMPTY_PANE_ICONS_SP`] (or a pane narrower than
    /// [`EMPTY_PANE_ICONS_WIDTH_SP`]) only the two actions remain, as icon
    /// buttons with their tooltips and accessible names.
    fn create_empty_placeholder(&self, panel_id: PanelId) -> Overlay {
        // Create the status page with placeholder content
        // Use tab-symbolic icon to indicate this is for selecting tabs
        let status_page = adw::StatusPage::builder()
            .icon_name("tab-new-symbolic")
            .title(i18n("Empty Pane"))
            .description(i18n("Select an existing tab to display in this pane"))
            .hexpand(true)
            .vexpand(true)
            .build();

        status_page.add_css_class("empty-panel-placeholder");

        // Create "Select Tab" button as an alternative to drag-and-drop
        // This is useful because AdwTabBar intercepts drag events
        let select_button = Button::builder()
            .label(i18n("Select Tab…"))
            .tooltip_text(i18n("Choose an open tab to display in this pane"))
            .halign(Align::Center)
            .build();
        select_button.add_css_class("suggested-action");
        select_button.add_css_class("pill");

        // Connect select button to callback. Pass the button itself so the
        // bridge can parent its popover to it: the button is a stable, unique,
        // always-mapped per-panel widget, which avoids the parent conflicts and
        // popover accumulation that plagued parenting to the panel/root widget
        // (issue #328).
        let callback_ref = Rc::clone(&self.select_tab_callback);
        select_button.connect_clicked(move |button| {
            tracing::debug!("Select Tab button clicked for panel {panel_id}");
            if let Some(ref callback) = *callback_ref.borrow() {
                callback(panel_id, button);
            } else {
                tracing::debug!(
                    "Select Tab button clicked for panel {panel_id}, but no callback set"
                );
            }
        });

        // A second way to fill the panel: start a local shell in it, for when
        // there is no open tab worth moving here. Deliberately not
        // `suggested-action` — the panel has one primary action, and it is
        // choosing an existing session; this one keeps the same pill shape so the
        // pair reads as one group.
        let shell_button = Button::builder()
            .label(i18n("Local Shell"))
            .tooltip_text(i18n("Open a new local shell in this pane"))
            .halign(Align::Center)
            .build();
        shell_button.add_css_class("pill");

        let shell_callback_ref = Rc::clone(&self.new_shell_callback);
        shell_button.connect_clicked(move |_| {
            tracing::debug!("Local Shell button clicked for panel {panel_id}");
            if let Some(ref callback) = *shell_callback_ref.borrow() {
                callback(panel_id);
            } else {
                tracing::debug!(
                    "Local Shell button clicked for panel {panel_id}, but no callback set"
                );
            }
        });

        // `AdwStatusPage` takes a single child, so the two buttons share a box.
        let buttons = GtkBox::new(Orientation::Vertical, 6);
        buttons.set_halign(Align::Center);
        buttons.append(&select_button);
        buttons.append(&shell_button);
        status_page.set_child(Some(&buttons));
        // The same two actions as icon buttons, for a pane too small for the
        // status page. Local Shell clicks the labelled button, so it has one
        // handler. Select Tab calls the callback itself: the callback hangs its
        // popover off the button it is given, and the labelled one is hidden
        // when this row shows.
        let select_icon = Button::builder()
            .icon_name("tab-new-symbolic")
            .tooltip_text(i18n("Choose an open tab to display in this pane"))
            .valign(Align::Center)
            .build();
        select_icon.add_css_class("circular");
        select_icon.add_css_class("suggested-action");
        select_icon.update_property(&[gtk4::accessible::Property::Label(&i18n("Select Tab…"))]);
        {
            let callback_ref = Rc::clone(&self.select_tab_callback);
            select_icon.connect_clicked(move |button| {
                if let Some(ref callback) = *callback_ref.borrow() {
                    callback(panel_id, button);
                }
            });
        }
        let shell_icon = Button::builder()
            .icon_name("utilities-terminal-symbolic")
            .tooltip_text(i18n("Open a new local shell in this pane"))
            .valign(Align::Center)
            .build();
        shell_icon.add_css_class("circular");
        shell_icon.update_property(&[gtk4::accessible::Property::Label(&i18n("Local Shell"))]);
        {
            let shell_button = shell_button.clone();
            shell_icon.connect_clicked(move |_| shell_button.emit_clicked());
        }
        let icons = GtkBox::new(Orientation::Horizontal, 12);
        icons.set_halign(Align::Center);
        icons.set_valign(Align::Center);
        icons.set_hexpand(true);
        icons.set_vexpand(true);
        icons.append(&select_icon);
        icons.append(&shell_icon);
        icons.set_visible(false);
        let content = GtkBox::new(Orientation::Vertical, 0);
        content.append(&status_page);
        content.append(&icons);
        let bin = adw::BreakpointBin::builder()
            .child(&content)
            // A breakpoint bin needs a minimum size of its own (libadwaita
            // warns otherwise). Small, so it does not hold the split open:
            // the icon row needs about this much.
            .width_request(EMPTY_PANE_MIN_WIDTH)
            .height_request(EMPTY_PANE_MIN_HEIGHT)
            .hexpand(true)
            .vexpand(true)
            .build();
        let max = |kind, sp| adw::BreakpointCondition::new_length(kind, sp, adw::LengthUnit::Sp);
        let compact = adw::Breakpoint::new(max(
            adw::BreakpointConditionLengthType::MaxHeight,
            EMPTY_PANE_COMPACT_SP,
        ));
        compact.add_setter(
            &status_page,
            "css-classes",
            Some(&vec!["empty-panel-placeholder".to_owned(), "compact".to_owned()].to_value()),
        );
        compact.add_setter(
            &status_page,
            "description",
            Some(&None::<String>.to_value()),
        );
        // The 128 px icon alone is most of the page's height; `.compact` does
        // not shrink it enough for a pane this short.
        compact.add_setter(&status_page, "icon-name", Some(&None::<String>.to_value()));
        compact.connect_apply(move |_| tracing::debug!(%panel_id, "empty pane: compact"));
        bin.add_breakpoint(compact);
        // Added last, so it wins where both match.
        let icons_only = adw::Breakpoint::new(adw::BreakpointCondition::new_or(
            max(
                adw::BreakpointConditionLengthType::MaxHeight,
                EMPTY_PANE_ICONS_SP,
            ),
            max(
                adw::BreakpointConditionLengthType::MaxWidth,
                EMPTY_PANE_ICONS_WIDTH_SP,
            ),
        ));
        icons_only.add_setter(&status_page, "visible", Some(&false.to_value()));
        icons_only.add_setter(&icons, "visible", Some(&true.to_value()));
        icons_only.connect_apply(move |_| tracing::debug!(%panel_id, "empty pane: icons only"));
        bin.add_breakpoint(icons_only);

        // Create the close button
        let close_button = Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(i18n("Close Pane"))
            .halign(Align::End)
            .valign(Align::Start)
            .margin_top(6)
            .margin_end(6)
            .build();

        close_button.add_css_class("flat");
        close_button.add_css_class("circular");
        close_button.add_css_class("panel-close-button");
        close_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Close Pane"))]);

        // Create overlay to position close button over status page
        let overlay = Overlay::new();
        overlay.set_child(Some(&bin));
        overlay.add_overlay(&close_button);
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);
        // Clip content so the placeholder doesn't force the Paned to
        // allocate more than 50 % to this panel.
        overlay.set_overflow(gtk4::Overflow::Hidden);

        // Connect close button to callback which will focus the panel and trigger close action
        // This ensures the correct panel is focused before the close-pane action runs
        let close_callback_ref = Rc::clone(&self.close_panel_callback);
        close_button.connect_clicked(move |_| {
            if let Some(ref callback) = *close_callback_ref.borrow() {
                tracing::debug!("Close button clicked for panel {panel_id}");
                callback(panel_id);
            } else {
                tracing::debug!("Close button clicked for panel {panel_id}, but no callback set");
            }
        });

        overlay
    }

    fn create_occupied_placeholder(&self) -> adw::StatusPage {
        adw::StatusPage::builder()
            .icon_name("content-loading-symbolic")
            .title(i18n("Loading…"))
            .hexpand(true)
            .vexpand(true)
            .build()
    }

    fn update_focus_styling(&self) {
        let focused_id = self.model.borrow().get_focused_panel();
        let panel_count = self.panel_widgets.borrow().len();

        for (panel_id, widget) in self.panel_widgets.borrow().iter() {
            // Only show focus border when there are multiple panels (split view)
            if panel_count > 1 && Some(*panel_id) == focused_id {
                widget.add_css_class("focused-panel");
            } else {
                widget.remove_css_class("focused-panel");
            }
        }
    }

    /// Sets up a click handler on a panel widget for focus management.
    ///
    /// When the panel is clicked, the callback is invoked with the panel ID.
    /// This allows the bridge to update focus state and switch tabs.
    ///
    /// The gesture only *observes* the press: it never claims it, so whatever
    /// was clicked handles the press itself. It runs in the capture phase on the
    /// panel, ahead of every child, so a claim here takes the press away from
    /// all of them. It used to claim every press that did not land on a widget
    /// from a short list (button, VTE, drawing area, web view), and the
    /// terminal's scrollbar was not on it: its slider could not be dragged in a
    /// split pane, only scrolled with the wheel (issue #358). The pane header's
    /// drag source sat outside the list in the same way.
    ///
    /// # Arguments
    ///
    /// * `panel_id` - The ID of the panel
    /// * `callback` - A closure that receives the `PanelId` when the panel is clicked
    pub fn setup_panel_click_handler<F>(&self, panel_id: PanelId, callback: F)
    where
        F: Fn(PanelId) + 'static,
    {
        let Some(widget) = self.panel_widgets.borrow().get(&panel_id).cloned() else {
            tracing::warn!("Cannot set up click handler: panel {} not found", panel_id);
            return;
        };

        // Remove any existing click gesture controllers to avoid duplicates
        // that can cause focus styling to not update correctly.
        let controllers_to_remove: Vec<_> = widget
            .observe_controllers()
            .into_iter()
            .filter_map(|obj| obj.ok())
            .filter_map(|obj| obj.downcast::<gtk4::GestureClick>().ok())
            .filter(|g| g.button() == gdk::BUTTON_PRIMARY)
            .collect();
        for controller in controllers_to_remove {
            widget.remove_controller(&controller);
        }

        let click = gtk4::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);

        click.connect_pressed(move |gesture, _, x, y| {
            // Never claim: deny, so the press continues to whatever was hit —
            // VTE (mouse tracking for mc/vim, selection), an RDP/VNC drawing
            // area, a web view, the terminal's scrollbar, the header's drag
            // source. See the doc comment for what claiming broke (#358).
            gesture.set_state(gtk4::EventSequenceState::Denied);

            // A button (corner actions, empty-pane placeholder) focuses its
            // panel through its own callback; focusing here as well would move
            // keyboard focus into the session before the button acts.
            let on_button = gesture
                .widget()
                .and_then(|panel| panel.pick(x, y, gtk4::PickFlags::DEFAULT))
                .is_some_and(|target| {
                    target.downcast_ref::<Button>().is_some()
                        || target.ancestor(Button::static_type()).is_some()
                });
            if on_button {
                tracing::debug!(%panel_id, "Panel click handler: press on a button");
                return;
            }

            tracing::debug!(%panel_id, "Panel click handler: focusing panel");
            callback(panel_id);
        });

        widget.add_controller(click);
    }
}

impl Default for SplitViewAdapter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use gtk4::gio::prelude::*;

    use super::{PaneMenuState, pane_menu_model};

    /// A View Only session shows its eye in the header while the header is
    /// shown and over the pane while it is hidden, never both.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --exact split_view::adapter::tests::view_only_eye_moves_between_header_and_pane`"]
    fn view_only_eye_moves_between_header_and_pane() {
        use gtk4::prelude::WidgetExt;
        use rustconn_core::split::{SessionId, SplitDirection};

        if gtk4::init().is_err() {
            // No display here: runs on a desktop or under Xvfb in CI.
            return;
        }
        let session = SessionId::new();
        let mut adapter = super::SplitViewAdapter::with_session(session);
        adapter.split(SplitDirection::Horizontal).expect("split");
        let panel = adapter
            .panel_ids()
            .into_iter()
            .find(|p| adapter.get_panel_session(*p) == Some(session))
            .expect("the panel holding the session");
        adapter.set_panel_content(panel, &gtk4::Box::new(gtk4::Orientation::Vertical, 0));
        adapter.set_panel_label(panel, Some("host"), Some("SSH"));
        adapter.set_view_only_sessions(&[session.as_uuid()]);

        // `is_visible` is `gtk_widget_is_visible`, which also checks every
        // parent: the header's eye shows only while the header does. That is
        // what the user sees, not the eye's own `visible` flag.
        let eyes = |a: &super::SplitViewAdapter| {
            (
                a.view_only_icons.borrow()[&panel].is_visible(),
                a.view_only_badges.borrow()[&panel].is_visible(),
            )
        };
        adapter.set_labels_visible(true);
        assert_eq!(eyes(&adapter), (true, false), "names on: the header's eye");
        adapter.set_labels_visible(false);
        assert_eq!(
            eyes(&adapter),
            (false, true),
            "names off: only the eye over the pane"
        );
        adapter.set_view_only_sessions(&[]);
        assert_eq!(eyes(&adapter), (false, false), "not View Only: no eye");
        adapter.set_view_only_sessions(&[session.as_uuid()]);
        adapter.set_labels_visible(true);
        assert_eq!(
            eyes(&adapter),
            (true, false),
            "names back on: the header again"
        );
    }

    /// The action name of every item, in order.
    fn actions_for(state: PaneMenuState) -> Vec<String> {
        let menu = pane_menu_model(state);
        (0..menu.n_items())
            .filter_map(|i| menu.item_attribute_value(i, "action", None))
            .filter_map(|action| action.str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn a_live_guest_gets_move_to_own_tab_and_no_reconnect() {
        assert_eq!(
            actions_for(PaneMenuState::default()),
            [
                "panel.move-to-tab",
                "panel.detach-to-window",
                "win.unsplit",
                "panel.close"
            ]
        );
    }

    #[test]
    fn the_owner_hides_move_to_own_tab_which_would_repeat_remove_split() {
        let actions = actions_for(PaneMenuState {
            is_owner: true,
            ..Default::default()
        });
        assert!(!actions.iter().any(|a| a == "panel.move-to-tab"));
        assert!(actions.iter().any(|a| a == "win.unsplit"));
        // The menu-length floor of three items holds on the shortest menu.
        assert_eq!(actions.len(), 3);
    }

    #[test]
    fn reconnect_is_offered_only_for_an_ended_session() {
        let ended = actions_for(PaneMenuState {
            is_disconnected: true,
            ..Default::default()
        });
        assert_eq!(ended.first().map(String::as_str), Some("panel.reconnect"));

        let live_owner = actions_for(PaneMenuState {
            is_owner: true,
            shows_broadcast: true,
            ..Default::default()
        });
        assert!(!live_owner.iter().any(|a| a == "panel.reconnect"));
    }

    #[test]
    fn broadcast_follows_the_check_box_and_close_stays_last() {
        let actions = actions_for(PaneMenuState {
            is_disconnected: true,
            shows_broadcast: true,
            ..Default::default()
        });
        assert_eq!(
            actions,
            [
                "panel.reconnect",
                "panel.broadcast",
                "panel.move-to-tab",
                "panel.detach-to-window",
                "win.unsplit",
                "panel.close"
            ]
        );
        assert!(
            !actions_for(PaneMenuState::default())
                .iter()
                .any(|a| a == "panel.broadcast")
        );
    }
}
