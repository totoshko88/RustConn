//! The one owner of where the main window's tab bar sits (issue #606).
//!
//! The tab bar has three placements:
//!
//! - [`Placement::Home`]: above the tab view, in the notebook's container,
//!   with the header bar above it. The regular layout, and every layout of a
//!   narrow window.
//! - [`Placement::Merged`]: one row instead of two. The header bar is hidden
//!   and the tab bar takes its place, carrying the header's buttons in its own
//!   start and end action slots, with the window controls at the edges — the
//!   way a browser's tab strip does. For a window short on height: compact
//!   turned on by hand, auto-compact on a window no taller than
//!   `COMPACT_AUTO_MAX_HEIGHT` (the app adds `.compact-merge` for both), and
//!   fullscreen.
//! - [`Placement::Rows`]: under the header bar inside the fullscreen chrome, so
//!   the tab bar slides in and out with it. Fullscreen on a narrow window only.
//!
//! The merged row drops what competes with the tabs for width: the split
//! buttons below the wide tier (`.below-wide`, ≤ 820sp — on a wide monitor
//! they stay; their box is hidden, while the breakpoints hide the buttons
//! themselves on a phone-width window, so the two never undo each other), the Connection
//! Details button (the tab menu's **Copy** offers the same fields), and the
//! labels of the Broadcast, Tab Broadcast, Passthrough and Shell buttons, which
//! keep their icon and colour (CSS on `window.tabs-merged`).
//!
//! A narrow window (the `.narrow` breakpoint class) never merges: on a portrait
//! or phone-sized screen one combined row leaves the tabs too little width, and
//! the height a merge saves matters less there than a tab the size of a finger.
//!
//! The tab bar is not put in the header bar's title slot: the header centres
//! its title at the title's natural width, and a scrolling tab bar's natural
//! width is a tab or two, which left most of the row empty. As a row of its own
//! it gets every pixel between the two button groups.
//!
//! The placement is recomputed from the window's CSS classes and fullscreen
//! state whenever either changes, so every path into a mode (menu, shortcut,
//! settings, resize, F11, the window manager) is covered by one rule.
//!
//! The tab bar stays bound to its tab view through `AdwTabBar:view`, and the
//! `tab` action group, the context menu, the drag source and the Ctrl+D
//! controller are attached to the tab bar itself, so they travel with it. The
//! header's buttons keep their action names, which is how the adaptive
//! breakpoints and every other lookup find them, so moving them changes
//! nothing for those.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{PackType, glib};
use libadwaita as adw;

/// Where the tab bar sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    Home,
    Merged,
    Rows,
}

impl Placement {
    /// The placement for a window in the given state.
    fn for_window(narrow: bool, fullscreen: bool, compact_merge: bool) -> Self {
        match (narrow, fullscreen) {
            (true, true) => Self::Rows,
            (true, false) => Self::Home,
            (false, true) => Self::Merged,
            (false, false) if compact_merge => Self::Merged,
            (false, false) => Self::Home,
        }
    }
}

/// The tab bar, the places it can sit in, and the widgets the merged row
/// borrows from the header bar.
pub(super) struct TabDock {
    window: glib::WeakRef<adw::ApplicationWindow>,
    split_view: glib::WeakRef<adw::OverlaySplitView>,
    tab_bar: adw::TabBar,
    home: gtk4::Box,
    rows: gtk4::Box,
    header_bar: adw::HeaderBar,
    /// The header's start-side and end-side button boxes.
    start_box: gtk4::Box,
    end_box: gtk4::Box,
    /// The tab bar's own end actions (Connection Details, Tab Overview).
    tab_actions: Option<gtk4::Widget>,
    /// The merged row's start slot: window controls, then the start box.
    merged_start: gtk4::Box,
    /// The merged row's end slot: the tab actions, the end box, the controls.
    merged_end: gtk4::Box,
    start_controls: gtk4::WindowControls,
    end_controls: gtk4::WindowControls,
    /// Makes the empty part of the merged row drag the window, and a double
    /// click on it maximize, as the header bar does.
    handle: gtk4::WindowHandle,
    /// Buttons this dock gave the `flat` class when they moved into the tab
    /// bar, to take it off again when they move back.
    flattened: RefCell<Vec<gtk4::Widget>>,
    /// The box of the two split buttons, hidden while merged below the wide
    /// tier.
    split_box: Option<gtk4::Widget>,
    /// Whether an update is already queued for the next idle.
    queued: Cell<bool>,
    current: Cell<Placement>,
}

impl TabDock {
    /// `home` must be the tab bar's parent at this point. Returns `None`, and
    /// leaves the tab bar where it is, when the header bar has no button boxes.
    pub(super) fn new(
        window: &adw::ApplicationWindow,
        split_view: &adw::OverlaySplitView,
        tab_bar: &adw::TabBar,
        home: &gtk4::Box,
        rows: &gtk4::Box,
        header_bar: &adw::HeaderBar,
    ) -> Option<Self> {
        let find_box = |name| {
            super::find_named(header_bar.upcast_ref(), name)
                .and_then(|w| w.downcast::<gtk4::Box>().ok())
        };
        let start_box = find_box(super::HEADER_START_BOX)?;
        let end_box = find_box(super::HEADER_END_BOX)?;
        let start_controls = gtk4::WindowControls::new(PackType::Start);
        // On macOS the header bar shows the system's own window buttons, on the
        // start side; the merged row must show the same ones, not GTK's.
        #[cfg(all(target_os = "macos", feature = "gtk-4-18"))]
        start_controls.set_use_native_controls(true);
        let end_controls = gtk4::WindowControls::new(PackType::End);
        let merged_start = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        merged_start.append(&start_controls);
        let merged_end = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        merged_end.append(&end_controls);
        Some(Self {
            window: window.downgrade(),
            split_view: split_view.downgrade(),
            tab_bar: tab_bar.clone(),
            home: home.clone(),
            rows: rows.clone(),
            header_bar: header_bar.clone(),
            start_box,
            end_box,
            tab_actions: tab_bar.end_action_widget(),
            merged_start,
            merged_end,
            start_controls,
            end_controls,
            handle: gtk4::WindowHandle::new(),
            flattened: RefCell::new(Vec::new()),
            split_box: super::find_named(header_bar.upcast_ref(), super::HEADER_SPLIT_BOX),
            queued: Cell::new(false),
            current: Cell::new(Placement::Home),
        })
    }

    /// Places the tab bar for the window's current state now, and again on
    /// every change of its CSS classes, its fullscreen state or the sidebar.
    pub(super) fn install(self) {
        let dock = Rc::new(self);
        dock.update();
        let (Some(window), Some(split_view)) = (dock.window.upgrade(), dock.split_view.upgrade())
        else {
            return;
        };
        {
            let dock = Rc::clone(&dock);
            window.connect_css_classes_notify(move |_| Self::update_soon(&dock));
        }
        {
            let dock = Rc::clone(&dock);
            window.connect_fullscreened_notify(move |_| Self::update_soon(&dock));
        }
        {
            let dock = Rc::clone(&dock);
            split_view.connect_show_sidebar_notify(move |_| dock.update_controls());
        }
        {
            let dock = Rc::clone(&dock);
            split_view.connect_collapsed_notify(move |_| dock.update_controls());
        }
        // Once more after the window is built: the Connection Details button
        // joins the tab actions after this point, and a window that starts in
        // compact mode would otherwise show it until the next resize.
        Self::update_soon(&dock);
    }

    /// Queues one [`update`](Self::update) for the next idle, however many
    /// changes arrive before it: entering fullscreen or crossing a breakpoint
    /// changes several classes and properties in a row, and the tab bar should
    /// move once, to where they all point.
    fn update_soon(dock: &Rc<Self>) {
        if dock.queued.replace(true) {
            return;
        }
        let dock = Rc::clone(dock);
        glib::idle_add_local_once(move || {
            dock.queued.set(false);
            dock.update();
        });
    }

    fn update(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.place(Placement::for_window(
            window.has_css_class("narrow"),
            window.is_fullscreen(),
            window.has_css_class("compact-merge"),
        ));
        self.update_controls();
        let merged = self.current.get() == Placement::Merged;
        if let Some(split_box) = &self.split_box {
            split_box.set_visible(!(merged && window.has_css_class("below-wide")));
        }
        // The Connection Details button is added to the tab actions after the
        // dock is installed, so its visibility is applied on every update.
        if let Some(actions) = &self.tab_actions {
            let mut child = actions.first_child();
            while let Some(widget) = child {
                if widget.widget_name() == super::connection_details::BUTTON_NAME {
                    widget.set_visible(!merged);
                }
                child = widget.next_sibling();
            }
        }
    }

    /// Shows the merged row's window controls where the header bar would.
    ///
    /// None in fullscreen. The start side only when the sidebar is not shown
    /// beside the content: the sidebar's own header bar carries them then, as
    /// libadwaita does for a header bar inside an `AdwOverlaySplitView`.
    fn update_controls(&self) {
        let fullscreen = self.window.upgrade().is_some_and(|w| w.is_fullscreen());
        let sidebar_beside = self
            .split_view
            .upgrade()
            .is_some_and(|s| s.shows_sidebar() && !s.is_collapsed());
        self.start_controls
            .set_visible(!fullscreen && !sidebar_beside);
        // Never on macOS: the system buttons are all on the start side there.
        self.end_controls
            .set_visible(!fullscreen && !cfg!(target_os = "macos"));
    }

    /// Moves the tab bar to `placement`; does nothing when it is already there.
    fn place(&self, placement: Placement) {
        if self.current.get() == placement {
            return;
        }
        match self.current.get() {
            Placement::Home => self.home.remove(&self.tab_bar),
            Placement::Rows => self.rows.remove(&self.tab_bar),
            Placement::Merged => self.unmerge(),
        }
        match placement {
            Placement::Home => self.home.prepend(&self.tab_bar),
            Placement::Rows => self.rows.append(&self.tab_bar),
            Placement::Merged => self.merge(),
        }
        self.current.set(placement);
    }

    fn merge(&self) {
        self.header_bar.remove(&self.start_box);
        self.header_bar.remove(&self.end_box);
        self.tab_bar.set_end_action_widget(None::<&gtk4::Widget>);
        self.merged_start.append(&self.start_box);
        self.merged_end.prepend(&self.end_box);
        if let Some(actions) = &self.tab_actions {
            self.merged_end.prepend(actions);
        }
        self.flatten_buttons();
        self.tab_bar
            .set_start_action_widget(Some(&self.merged_start));
        self.tab_bar.set_end_action_widget(Some(&self.merged_end));
        self.handle.set_child(Some(&self.tab_bar));
        self.rows.append(&self.handle);
        self.header_bar.set_visible(false);
        if let Some(window) = self.window.upgrade() {
            window.add_css_class("tabs-merged");
        }
    }

    fn unmerge(&self) {
        self.header_bar.set_visible(true);
        self.rows.remove(&self.handle);
        self.handle.set_child(None::<&gtk4::Widget>);
        self.tab_bar.set_start_action_widget(None::<&gtk4::Widget>);
        self.tab_bar.set_end_action_widget(None::<&gtk4::Widget>);
        self.merged_start.remove(&self.start_box);
        self.merged_end.remove(&self.end_box);
        if let Some(actions) = &self.tab_actions {
            self.merged_end.remove(actions);
        }
        for widget in self.flattened.take() {
            widget.remove_css_class("flat");
        }
        self.header_bar.pack_start(&self.start_box);
        self.header_bar.pack_end(&self.end_box);
        self.tab_bar
            .set_end_action_widget(self.tab_actions.as_ref());
        if let Some(window) = self.window.upgrade() {
            window.remove_css_class("tabs-merged");
        }
    }

    /// Gives the moved buttons the look they had in the header bar.
    ///
    /// A header bar draws its buttons flat; a tab bar's action slots do not.
    /// The Shell button (already flat) and the Broadcast and Passthrough pills
    /// keep their own look in both places.
    /// Boxes inside a side (the split buttons' box) are walked into, so their
    /// buttons are flattened rather than the box.
    fn flatten_buttons(&self) {
        let mut flattened = self.flattened.borrow_mut();
        for side in [&self.start_box, &self.end_box] {
            Self::flatten_children(side.upcast_ref(), &mut flattened);
        }
    }

    fn flatten_children(parent: &gtk4::Widget, flattened: &mut Vec<gtk4::Widget>) {
        let mut child = parent.first_child();
        while let Some(widget) = child {
            if widget.is::<gtk4::Box>() {
                Self::flatten_children(&widget, flattened);
            } else if !["flat", "accent", "warning", "pill"]
                .iter()
                .any(|class| widget.has_css_class(class))
            {
                widget.add_css_class("flat");
                flattened.push(widget.clone());
            }
            child = widget.next_sibling();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Placement;

    #[test]
    fn regular_window_keeps_the_tab_bar_home() {
        assert_eq!(Placement::for_window(false, false, false), Placement::Home);
    }

    #[test]
    fn compact_merge_makes_one_row() {
        assert_eq!(Placement::for_window(false, false, true), Placement::Merged);
    }

    #[test]
    fn fullscreen_merges_for_everyone() {
        assert_eq!(Placement::for_window(false, true, false), Placement::Merged);
        assert_eq!(Placement::for_window(false, true, true), Placement::Merged);
    }

    #[test]
    fn narrow_window_never_merges() {
        assert_eq!(Placement::for_window(true, false, true), Placement::Home);
        assert_eq!(Placement::for_window(true, false, false), Placement::Home);
        assert_eq!(Placement::for_window(true, true, true), Placement::Rows);
        assert_eq!(Placement::for_window(true, true, false), Placement::Rows);
    }
}
