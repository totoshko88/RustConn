//! Bridge module providing legacy-compatible API over new split view system
//!
//! This module provides `SplitViewBridge` which implements the same API as the
//! legacy `SplitTerminalView` but uses the new `SplitViewAdapter` internally.
//!
//! It also contains `SplitDirection` and `TerminalPane` types that were previously
//! in the legacy module, kept here for backward compatibility with existing code.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Orientation};
use libadwaita as adw;
use libadwaita::prelude::*;
use rustconn_core::split::{ColorPool, PanelId, SessionId};
use uuid::Uuid;
use vte4::Terminal;

use super::adapter::{PaneMenuState, SplitViewAdapter};
use crate::i18n::i18n;
use crate::terminal::TerminalSession;

/// Fewest terminals for which each pane (or tile) gets its own **Broadcast**
/// check box. With two, taking one out leaves nothing to mirror to, which is
/// what the header-bar Broadcast button already does.
pub const MIN_PANES_FOR_BROADCAST_CHECKS: usize = 3;

/// Color palette for split panes
pub const SPLIT_PANE_COLORS: &[(&str, &str)] = &[
    ("split-color-blue", "tab-split-blue"),
    ("split-color-green", "tab-split-green"),
    ("split-color-orange", "tab-split-orange"),
    ("split-color-purple", "tab-split-purple"),
    ("split-color-teal", "tab-split-teal"),
    ("split-color-red", "tab-split-red"),
];

/// Returns the CSS class for a given color index
#[must_use]
pub fn get_split_color_class(color_index: usize) -> &'static str {
    SPLIT_PANE_COLORS
        .get(color_index % SPLIT_PANE_COLORS.len())
        .map_or("split-color-blue", |(class, _)| class)
}

/// Returns the CSS class for tab coloring
#[must_use]
pub fn get_tab_color_class(color_index: usize) -> &'static str {
    SPLIT_PANE_COLORS
        .get(color_index % SPLIT_PANE_COLORS.len())
        .map_or("tab-split-blue", |(_, tab_class)| tab_class)
}

/// The colour of the View Only eye, `#c06838`.
///
/// It follows the rule on `SPLIT_COLOR_VALUES` below, at least 3:1 contrast
/// against both white and `#222226`, so the eye reads on selected and
/// unselected tabs in both themes. The contrast test reads it from here.
const VIEW_ONLY_EYE_COLOR: (u8, u8, u8) = (0xc0, 0x68, 0x38);

/// Builds the View Only eye indicator: a fixed-colour eye glyph.
///
/// Generated pixels rather than a theme icon on purpose — the state must
/// read the same whether the tab is selected or not, and symbolic icons
/// recolour per state while emoji fonts render differently per setup. One
/// fixed colour (`VIEW_ONLY_EYE_COLOR`) reads the same in both tab states.
#[must_use]
pub fn create_view_only_icon(size: u32) -> Option<gtk4::gio::Icon> {
    // The refresh runs on every tab switch and every resolution change, and
    // the pixels never change for a given size — encode once, reuse after.
    thread_local! {
        static EYE_BY_SIZE: RefCell<HashMap<u32, gtk4::gio::Icon>> = RefCell::new(HashMap::new());
    }
    if let Some(cached) = EYE_BY_SIZE.with(|cell| cell.borrow().get(&size).cloned()) {
        return Some(cached);
    }

    let (r, g, b) = VIEW_ONLY_EYE_COLOR;

    let mut rgba_data = vec![0u8; (size * size * 4) as usize];
    let cx = size as f32 / 2.0;
    let cy = size as f32 / 2.0;
    let (rx, ry) = (size as f32 * 0.44, size as f32 * 0.29);
    let pupil = size as f32 * 0.15;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let d = (dx / rx).hypot(dy / ry);
            let pupil_d = dx.hypot(dy);

            let idx = ((y * size + x) * 4) as usize;
            let alpha = if pupil_d <= pupil {
                255u8
            } else if (0.62..=1.25).contains(&d) {
                // Anti-alias the outline edges
                if d > 1.1 {
                    (((1.25 - d) / 0.15) * 255.0) as u8
                } else {
                    255
                }
            } else {
                0
            };
            rgba_data[idx] = r;
            rgba_data[idx + 1] = g;
            rgba_data[idx + 2] = b;
            rgba_data[idx + 3] = alpha;
        }
    }

    let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
        &gtk4::glib::Bytes::from(&rgba_data),
        gtk4::gdk_pixbuf::Colorspace::Rgb,
        true,              // has_alpha
        8,                 // bits_per_sample
        size as i32,       // width
        size as i32,       // height
        (size * 4) as i32, // rowstride
    );

    // Save pixbuf to PNG bytes
    let png_bytes = pixbuf.save_to_bufferv("png", &[]).ok()?;

    // Create a BytesIcon from the PNG data
    let bytes = gtk4::glib::Bytes::from(&png_bytes);
    let icon = gtk4::gio::BytesIcon::new(&bytes).upcast::<gtk4::gio::Icon>();
    EYE_BY_SIZE.with(|cell| cell.borrow_mut().insert(size, icon.clone()));
    Some(icon)
}

/// The colour of the disconnected mark, `#d63a3a`.
///
/// Red, as the issue asks, with at least 3:1 contrast against both white
/// (4.64) and `#222226` (3.42), so it reads on selected and unselected tabs in
/// both themes (the rule on `SPLIT_COLOR_VALUES`). The brighter reds fail on
/// the dark tab: `#e01b24` measures 2.7. The contrast test reads it from here.
const DISCONNECTED_MARK_COLOR: (u8, u8, u8) = (0xd6, 0x3a, 0x3a);

/// Builds the disconnected indicator: a red disc with a white cross.
///
/// The cross is the shape cue: the state must not rely on colour alone. Like
/// the View Only eye it is generated pixels in one fixed colour, so it reads the
/// same on every tab state. A theme icon would take the tab's text colour and
/// be grey. Cached per size, as the pixels never change.
#[must_use]
pub fn create_disconnected_icon(size: u32) -> Option<gtk4::gio::Icon> {
    thread_local! {
        static MARK_BY_SIZE: RefCell<HashMap<u32, gtk4::gio::Icon>> = RefCell::new(HashMap::new());
    }
    if let Some(cached) = MARK_BY_SIZE.with(|cell| cell.borrow().get(&size).cloned()) {
        return Some(cached);
    }

    let (r, g, b) = DISCONNECTED_MARK_COLOR;
    let centre = size as f32 / 2.0;
    let radius = centre - 1.0;
    // The cross: two strokes of half-width `half` along the diagonals, kept
    // inside the disc by `reach`.
    let half = size as f32 * 0.075;
    let reach = radius * 0.55;

    let mut rgba_data = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - centre;
            let dy = y as f32 + 0.5 - centre;
            let idx = ((y * size + x) * 4) as usize;

            // Coverage of the disc (anti-aliased over its last pixel).
            let disc = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
            // Distance to the nearer diagonal, within the cross' reach.
            let on_diagonal = (dx - dy).abs().min((dx + dy).abs()) / std::f32::consts::SQRT_2;
            let within = dx.abs().max(dy.abs()) <= reach;
            let cross = if within {
                (half - on_diagonal + 0.5).clamp(0.0, 1.0)
            } else {
                0.0
            };

            let mix =
                |fg: u8, bg: u8| f32::from(fg).mul_add(cross, f32::from(bg) * (1.0 - cross)) as u8;
            rgba_data[idx] = mix(0xff, r);
            rgba_data[idx + 1] = mix(0xff, g);
            rgba_data[idx + 2] = mix(0xff, b);
            rgba_data[idx + 3] = (disc * 255.0) as u8;
        }
    }

    let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
        &gtk4::glib::Bytes::from(&rgba_data),
        gtk4::gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        size as i32,
        size as i32,
        (size * 4) as i32,
    );
    let png_bytes = pixbuf.save_to_bufferv("png", &[]).ok()?;
    let bytes = gtk4::glib::Bytes::from(&png_bytes);
    let icon = gtk4::gio::BytesIcon::new(&bytes).upcast::<gtk4::gio::Icon>();
    MARK_BY_SIZE.with(|cell| cell.borrow_mut().insert(size, icon.clone()));
    Some(icon)
}

/// Color values for split pane indicators (RGB)
///
/// GNOME palette shades with at least 3:1 contrast against both white and
/// `#222226`, so a marker stays visible in light and dark themes. The same
/// values, in the same order, are in `assets/style.css` (`split-panel-color-*`,
/// `split-color-*`, `tab-split-*`, pane headers) and in the sidebar markers in
/// `sidebar_types.rs`. The order is the `ColorId` index of saved layouts: do
/// not reorder.
pub const SPLIT_COLOR_VALUES: &[(u8, u8, u8)] = &[
    (0x35, 0x84, 0xe4), // Blue 3 (#3584e4)
    (0x26, 0xa2, 0x69), // Green 5 (#26a269)
    (0xe6, 0x61, 0x00), // Orange 4 (#e66100)
    (0xc0, 0x61, 0xcb), // Purple 2 (#c061cb)
    (0x21, 0x90, 0xa4), // Teal (#2190a4)
    (0xed, 0x33, 0x3b), // Red 2 (#ed333b)
];

/// Creates a colored circle icon for tab indicators
///
/// This function generates a small colored circle as a `gio::BytesIcon` that can
/// be used as a tab indicator icon. The color is determined by the color index.
///
/// # Arguments
///
/// * `color_index` - Index into the color palette (0-5, wraps around)
/// * `size` - Size of the icon in pixels (typically 16 for tab indicators)
///
/// # Returns
///
/// A `gio::Icon` containing a colored circle, or `None` if creation fails
#[must_use]
pub fn create_colored_circle_icon(color_index: usize, size: u32) -> Option<gtk4::gio::Icon> {
    let (r, g, b) = SPLIT_COLOR_VALUES
        .get(color_index % SPLIT_COLOR_VALUES.len())
        .copied()
        .unwrap_or((0x35, 0x84, 0xe4)); // Default to blue

    // Create RGBA pixel data for a filled circle
    let mut rgba_data = vec![0u8; (size * size * 4) as usize];
    let center = size as f32 / 2.0;
    let radius = center - 1.0; // Leave 1px margin

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let distance = dx.hypot(dy);

            let idx = ((y * size + x) * 4) as usize;

            if distance <= radius {
                // Inside the circle - use the color
                // Apply anti-aliasing at the edge
                let alpha = if distance > radius - 1.0 {
                    ((radius - distance + 1.0) * 255.0) as u8
                } else {
                    255
                };
                rgba_data[idx] = r;
                rgba_data[idx + 1] = g;
                rgba_data[idx + 2] = b;
                rgba_data[idx + 3] = alpha;
            } else {
                // Outside the circle - transparent
                rgba_data[idx] = 0;
                rgba_data[idx + 1] = 0;
                rgba_data[idx + 2] = 0;
                rgba_data[idx + 3] = 0;
            }
        }
    }

    // Create GdkPixbuf from RGBA data
    let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
        &gtk4::glib::Bytes::from(&rgba_data),
        gtk4::gdk_pixbuf::Colorspace::Rgb,
        true,              // has_alpha
        8,                 // bits_per_sample
        size as i32,       // width
        size as i32,       // height
        (size * 4) as i32, // rowstride
    );

    // Save pixbuf to PNG bytes
    let png_bytes = pixbuf.save_to_bufferv("png", &[]).ok()?;

    // Create a BytesIcon from the PNG data
    let bytes = gtk4::glib::Bytes::from(&png_bytes);
    Some(gtk4::gio::BytesIcon::new(&bytes).upcast())
}

/// Returns the CSS indicator class for a given color index
#[must_use]
pub fn get_split_indicator_class(color_index: usize) -> String {
    let color_class = get_split_color_class(color_index);
    color_class.replace("split-color-", "split-indicator-")
}

/// Represents a split direction for terminal panes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDirection {
    /// Split horizontally (top and bottom panes)
    Horizontal,
    /// Split vertically (left and right panes)
    Vertical,
}

impl SplitDirection {
    /// Converts to GTK orientation
    #[must_use]
    pub const fn to_orientation(self) -> Orientation {
        match self {
            Self::Horizontal => Orientation::Vertical, // Vertical orientation = horizontal split
            Self::Vertical => Orientation::Horizontal, // Horizontal orientation = vertical split
        }
    }

    /// Converts to core split direction
    #[must_use]
    pub const fn to_core(self) -> rustconn_core::split::SplitDirection {
        match self {
            Self::Horizontal => rustconn_core::split::SplitDirection::Horizontal,
            Self::Vertical => rustconn_core::split::SplitDirection::Vertical,
        }
    }
}

/// A pane in the split terminal view
///
/// Internal pane state for tracking session placement in split panels.
///
/// This struct is an internal implementation detail used by the drop target
/// callbacks. External code should use `get_pane_session()` and `get_pane_color()`.
#[derive(Debug)]
struct TerminalPane {
    /// Unique identifier for this pane
    id: Uuid,
    /// Currently displayed session in this pane (if any)
    current_session: Option<Uuid>,
    /// Color index for this pane (used for tab coloring)
    color_index: Option<usize>,
}

impl TerminalPane {
    /// Creates a new terminal pane with a specific ID
    #[must_use]
    fn new_with_id(id: Uuid) -> Self {
        Self {
            id,
            current_session: None,
            color_index: None,
        }
    }

    /// Creates a new terminal pane with a specific ID and color index
    #[must_use]
    pub fn with_id_and_color(id: Uuid, color_index: usize) -> Self {
        Self {
            id,
            current_session: None,
            color_index: Some(color_index),
        }
    }

    /// Returns the pane's unique identifier
    #[must_use]
    pub const fn id(&self) -> Uuid {
        self.id
    }

    /// Returns the currently displayed session ID
    #[must_use]
    pub const fn current_session(&self) -> Option<Uuid> {
        self.current_session
    }

    /// Sets the currently displayed session
    pub fn set_current_session(&mut self, session_id: Option<Uuid>) {
        self.current_session = session_id;
    }

    /// Returns the color index for this pane
    #[must_use]
    pub const fn color_index(&self) -> Option<usize> {
        self.color_index
    }

    /// Sets the color index for this pane
    pub fn set_color_index(&mut self, index: usize) {
        self.color_index = Some(index);
    }
}

/// Shared sessions type
pub type SharedSessions = Rc<RefCell<HashMap<Uuid, TerminalSession>>>;
/// Shared terminals type
pub type SharedTerminals = Rc<RefCell<HashMap<Uuid, Terminal>>>;
/// Session color map type
pub type SessionColorMap = Rc<RefCell<HashMap<Uuid, usize>>>;
/// Shared color pool type for global color allocation across all split containers
pub type SharedColorPool = Rc<RefCell<ColorPool>>;
/// Container color type - the single color assigned to this split container
pub type ContainerColor = Rc<RefCell<Option<usize>>>;

/// Shared panel UUID map type for sharing between bridge and callbacks
type SharedPanelUuidMap = Rc<RefCell<HashMap<PanelId, Uuid>>>;

/// Resolves a session's display widget (VTE terminal or embedded RDP/VNC/SPICE
/// viewer) for placement in a split panel.
///
/// Wired by the window to `TerminalNotebook::get_session_display_widget`, this
/// lets the bridge place any session's content uniformly without knowing the
/// concrete protocol widget type. Shared behind an `Rc<RefCell<..>>` so it can
/// be resolved lazily from `'static` GTK callbacks (drop target).
pub type ContentProvider = Rc<dyn Fn(Uuid) -> Option<gtk4::Widget>>;
/// Shared, settable content-widget provider used by the placement path.
type SharedContentProvider = Rc<RefCell<Option<ContentProvider>>>;

/// What the title of a split tab is derived from (issue #421).
///
/// A layout lives on its owner's `TabPage`, so without this the tab would name
/// the owner whichever pane the user works in. The bridge reports it to its
/// [`TitleListener`] whenever the focused pane or the pane contents change, and
/// the notebook decides the title from it — one path for every protocol a pane
/// can hold, since the bridge does not care what the pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitTitleSource {
    /// The session whose tab hosts the layout.
    pub owner: Uuid,
    /// The session shown in the focused pane, `None` when that pane is empty.
    pub focused: Option<Uuid>,
    /// The sessions shown in the panes, in layout order.
    pub displayed: Vec<Uuid>,
    /// Whether the layout has more than one pane. A single pane is an ordinary
    /// tab and keeps its own title.
    pub is_split: bool,
}

/// Receives a [`SplitTitleSource`] after every focus or pane-content change.
pub type TitleListener = Rc<dyn Fn(&SplitTitleSource)>;

/// The bridge state a [`SplitTitleSource`] is read from, cloneable into the
/// `'static` drop-target closure that places a session without going through a
/// bridge method.
#[derive(Clone)]
struct TitleProbe {
    adapter: Rc<RefCell<SplitViewAdapter>>,
    uuid_panel_map: Rc<RefCell<HashMap<Uuid, PanelId>>>,
    focused_pane_uuid: Rc<RefCell<Option<Uuid>>>,
    owner_session: Rc<std::cell::Cell<Option<Uuid>>>,
    listener: Rc<RefCell<Option<TitleListener>>>,
}

impl TitleProbe {
    /// Reports the current title source to the listener, if one is set.
    ///
    /// A layout with no owner (the window-global split view) has no tab to
    /// title, so it reports nothing. Callers invoke this after releasing their
    /// own borrows; if the layout is still borrowed mutably the refresh is
    /// skipped rather than panicking, and the next focus change catches up.
    fn emit(&self) {
        let Some(owner) = self.owner_session.get() else {
            return;
        };
        let listener = self.listener.borrow().clone();
        let Some(listener) = listener else {
            return;
        };
        let Some(source) = self.snapshot(owner) else {
            tracing::debug!(%owner, "split title: layout busy, title refresh skipped");
            return;
        };
        listener(&source);
    }

    fn snapshot(&self, owner: Uuid) -> Option<SplitTitleSource> {
        let adapter = self.adapter.try_borrow().ok()?;
        let focused_pane = *self.focused_pane_uuid.try_borrow().ok()?;
        let focused_panel = match focused_pane {
            Some(uuid) => self.uuid_panel_map.try_borrow().ok()?.get(&uuid).copied(),
            None => None,
        };
        let focused = focused_panel
            .and_then(|panel_id| adapter.get_panel_session(panel_id))
            .map(|session| session.as_uuid());
        let displayed = adapter
            .panel_ids()
            .into_iter()
            .filter_map(|panel_id| adapter.get_panel_session(panel_id))
            .map(|session| session.as_uuid())
            .collect();
        Some(SplitTitleSource {
            owner,
            focused,
            displayed,
            is_split: adapter.panel_count() > 1,
        })
    }
}

/// Bridge providing legacy-compatible API over new split view system
pub struct SplitViewBridge {
    /// The underlying adapter
    adapter: Rc<RefCell<SplitViewAdapter>>,
    /// Root container widget
    root: GtkBox,
    /// Shared sessions map
    sessions: SharedSessions,
    /// Shared terminals map.
    ///
    /// Retained only for the VTE-specific broadcast feature and legacy focus
    /// lookups; the placement path resolves content through
    /// [`Self::content_widget`] instead.
    terminals: SharedTerminals,
    /// Resolves any session's display widget for uniform placement.
    ///
    /// Set by the window via [`Self::set_content_provider`]. When unset, the
    /// placement path falls back to the internal `terminals` map.
    content_provider: SharedContentProvider,
    /// Session color map
    session_colors: SessionColorMap,
    /// Color pool for allocation (shared across all split containers)
    color_pool: SharedColorPool,
    /// Container color - the single color assigned to this entire split container
    /// All panels/sessions in this container share this color
    container_color: ContainerColor,
    /// Panel ID to Uuid mapping (for legacy compatibility)
    /// Wrapped in Rc for sharing with callbacks
    panel_uuid_map: SharedPanelUuidMap,
    /// Uuid to Panel ID mapping
    uuid_panel_map: Rc<RefCell<HashMap<Uuid, PanelId>>>,
    /// Focused pane UUID (legacy compatibility)
    /// Wrapped in Rc for sharing with callbacks
    focused_pane_uuid: Rc<RefCell<Option<Uuid>>>,
    /// Legacy panes for backward compatibility with panes_ref() API
    panes: Rc<RefCell<Vec<TerminalPane>>>,
    /// Whether to show a scrollbar next to VTE terminals
    show_scrollbar: bool,
    /// Whether broadcast mode is active for this split view.
    /// When true, keystrokes typed in any panel are mirrored to all other panels.
    pub broadcast_active: Rc<std::cell::Cell<bool>>,
    /// Sessions that already have a broadcast commit handler wired.
    /// Used to avoid double-wiring when broadcast is toggled multiple times.
    pub broadcast_wired_sessions: Rc<RefCell<HashSet<Uuid>>>,
    /// Re-entrancy guard shared across all wired commit handlers in this split.
    /// When the first source session emits a commit and we feed text to other
    /// terminals, those terminals also emit commit signals; without a single
    /// shared guard each handler's per-instance flag would let the rebroadcast
    /// fire and characters would be doubled. The shared cell is set to `true`
    /// while a broadcast pass is in progress and reset when the pass completes.
    pub broadcast_busy: Rc<std::cell::Cell<bool>>,
    /// Sessions the user took out of the broadcast with their panel's check
    /// box. Such a session stays visible in its pane; it neither receives the
    /// keystrokes typed elsewhere nor sends its own to the other panes.
    pub broadcast_excluded: Rc<RefCell<HashSet<Uuid>>>,
    /// The session whose tab hosts this layout.
    ///
    /// A layout is keyed in `session_split_bridges` under every session it
    /// displays, because several lookups need to find the layout a session is
    /// in. Only one of those sessions owns it, though: the one that asked for
    /// the split, whose `TabPage` the split widget actually lives on. Closing
    /// that tab destroys the layout and its guests have to be sent home first;
    /// closing a guest must leave the layout alone. The map cannot tell the two
    /// apart, so the bridge records it.
    owner_session: Rc<std::cell::Cell<Option<Uuid>>>,
    /// Cache of session display names for panel headers (issue #277).
    ///
    /// Populated by [`Self::set_panel_label_by_uuid`] and
    /// [`Self::update_panel_label`]. Used by `restore_panel_contents` to
    /// re-apply labels after a layout rebuild, since moved sessions are not
    /// in the `sessions` map.
    label_cache: Rc<RefCell<HashMap<Uuid, (String, String)>>>,
    /// Told what the owner tab's title should name (issue #421); see
    /// [`Self::set_title_listener`].
    title_listener: Rc<RefCell<Option<TitleListener>>>,
}

impl SplitViewBridge {
    /// Creates a new split view bridge with its own color pool
    #[must_use]
    pub fn new() -> Self {
        Self::with_color_pool(Rc::new(RefCell::new(ColorPool::new())))
    }

    /// Creates a new split view bridge with a shared color pool
    ///
    /// This ensures that different split containers get different colors
    /// from the same pool, providing visual distinction between them.
    #[must_use]
    pub fn with_color_pool(color_pool: SharedColorPool) -> Self {
        let adapter = SplitViewAdapter::new();
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);

        // Add adapter widget to root
        root.append(adapter.widget());

        // Get initial panel ID and create UUID mapping
        let panel_ids = adapter.panel_ids();
        let mut panel_uuid_map = HashMap::new();
        let mut uuid_panel_map = HashMap::new();
        let mut panes = Vec::new();

        let focused_uuid = if let Some(&panel_id) = panel_ids.first() {
            let uuid = Uuid::new_v4();
            panel_uuid_map.insert(panel_id, uuid);
            uuid_panel_map.insert(uuid, panel_id);

            // Create initial legacy pane for backward compatibility
            let pane = TerminalPane::new_with_id(uuid);
            panes.push(pane);

            // Show welcome content in the initial panel
            let welcome = Self::create_welcome_content();
            adapter.set_panel_content(panel_id, &welcome);

            Some(uuid)
        } else {
            None
        };

        let adapter = Rc::new(RefCell::new(adapter));
        let broadcast_excluded: Rc<RefCell<HashSet<Uuid>>> = Rc::new(RefCell::new(HashSet::new()));
        // The check box names a panel; the exclusion is kept per session, so it
        // follows the session and not whatever is placed in that panel later.
        // Weak, because the adapter owns this callback.
        {
            let adapter_weak = Rc::downgrade(&adapter);
            let excluded = Rc::clone(&broadcast_excluded);
            adapter
                .borrow()
                .set_broadcast_toggled_callback(move |panel_id, included| {
                    let session = adapter_weak
                        .upgrade()
                        .and_then(|adapter| adapter.try_borrow().ok()?.get_panel_session(panel_id));
                    let Some(session) = session else {
                        return;
                    };
                    let session_id = session.as_uuid();
                    if included {
                        excluded.borrow_mut().remove(&session_id);
                    } else {
                        excluded.borrow_mut().insert(session_id);
                    }
                    tracing::info!(%session_id, included, "split broadcast membership changed");
                });
        }

        Self {
            adapter,
            root,
            sessions: Rc::new(RefCell::new(HashMap::new())),
            terminals: Rc::new(RefCell::new(HashMap::new())),
            content_provider: Rc::new(RefCell::new(None)),
            session_colors: Rc::new(RefCell::new(HashMap::new())),
            color_pool,
            container_color: Rc::new(RefCell::new(None)),
            panel_uuid_map: Rc::new(RefCell::new(panel_uuid_map)),
            uuid_panel_map: Rc::new(RefCell::new(uuid_panel_map)),
            focused_pane_uuid: Rc::new(RefCell::new(focused_uuid)),
            panes: Rc::new(RefCell::new(panes)),
            show_scrollbar: true,
            broadcast_active: Rc::new(std::cell::Cell::new(false)),
            broadcast_wired_sessions: Rc::new(RefCell::new(HashSet::new())),
            broadcast_busy: Rc::new(std::cell::Cell::new(false)),
            broadcast_excluded,
            owner_session: Rc::new(std::cell::Cell::new(None)),
            label_cache: Rc::new(RefCell::new(HashMap::new())),
            title_listener: Rc::new(RefCell::new(None)),
        }
    }

    /// Sets the listener told which session the owner tab's title names.
    ///
    /// Called after every change of the focused pane — a click, the pane
    /// navigation shortcut, a pane closing — and of the pane contents, so the
    /// tab follows the pane the user works in rather than staying on whichever
    /// session joined last (issue #421).
    pub fn set_title_listener(&self, listener: TitleListener) {
        *self.title_listener.borrow_mut() = Some(listener);
    }

    fn title_probe(&self) -> TitleProbe {
        TitleProbe {
            adapter: Rc::clone(&self.adapter),
            uuid_panel_map: Rc::clone(&self.uuid_panel_map),
            focused_pane_uuid: Rc::clone(&self.focused_pane_uuid),
            owner_session: Rc::clone(&self.owner_session),
            listener: Rc::clone(&self.title_listener),
        }
    }

    /// Reports the title source to the listener. Call with no bridge borrow held.
    fn emit_title_source(&self) {
        self.title_probe().emit();
    }

    /// Records which session's tab hosts this layout.
    ///
    /// Set once, when the layout is created for the session that asked to split.
    pub fn set_owner_session(&self, session_id: Uuid) {
        self.owner_session.set(Some(session_id));
    }

    /// Returns whether `session_id` is the session whose tab hosts this layout.
    ///
    /// The distinction decides what closing a tab means: the owner's tab takes
    /// the layout with it, so its guests must be returned to their own tabs
    /// first, while a guest leaving changes nothing for the rest.
    #[must_use]
    pub fn is_owned_by(&self, session_id: Uuid) -> bool {
        self.owner_session.get() == Some(session_id)
    }

    /// Returns the session whose tab hosts this layout, if set.
    ///
    /// Used by the sidebar's split actions (issue #374) to switch to the
    /// hosting tab before activating the active-tab-scoped `win.pop-pane-to-tab`
    /// / `win.close-pane` actions on a pane the user picked from the sidebar.
    #[must_use]
    pub fn owner_session(&self) -> Option<Uuid> {
        self.owner_session.get()
    }

    /// Creates a bridge that reads the notebook's live terminal map.
    ///
    /// The map is what distinguishes a terminal session from an embedded
    /// RDP/VNC viewer, which decides whether keystroke broadcast is offered at
    /// all ([`Self::terminal_sessions`], [`Self::has_embedded_panel`]). A bridge
    /// left with its own empty map answers "no terminals, embedded panel
    /// present" for every layout, so the broadcast toggle stays hidden and
    /// `wire_broadcast_for_session` declines every session.
    #[must_use]
    pub fn with_shared_terminals_and_color_pool(
        terminals: SharedTerminals,
        color_pool: SharedColorPool,
    ) -> Self {
        let mut bridge = Self::with_color_pool(color_pool);
        bridge.terminals = terminals;
        bridge
    }

    /// Returns the root widget
    #[must_use]
    pub fn widget(&self) -> &GtkBox {
        &self.root
    }

    /// Returns the session color map
    #[must_use]
    pub fn session_colors(&self) -> SessionColorMap {
        Rc::clone(&self.session_colors)
    }

    /// Gets the color index for a session
    #[must_use]
    pub fn get_session_color(&self, session_id: Uuid) -> Option<usize> {
        self.session_colors.borrow().get(&session_id).copied()
    }

    /// Sets the color for a session
    pub fn set_session_color(&self, session_id: Uuid, color_index: usize) {
        self.session_colors
            .borrow_mut()
            .insert(session_id, color_index);
    }

    /// Clears the color for a session
    pub fn clear_session_color(&self, session_id: Uuid) {
        self.session_colors.borrow_mut().remove(&session_id);
    }

    /// Returns the container color for this split view
    ///
    /// All panels/sessions in this container share this single color.
    /// Returns `None` if no color has been allocated yet (before first split).
    #[must_use]
    pub fn get_container_color(&self) -> Option<usize> {
        *self.container_color.borrow()
    }

    /// Allocates and sets the container color if not already set
    ///
    /// This should be called on the first split to assign a unique color
    /// to this container. All subsequent panels will use this same color.
    fn ensure_container_color(&self) -> usize {
        let mut container_color = self.container_color.borrow_mut();
        if let Some(color) = *container_color {
            color
        } else {
            let color = usize::from(self.color_pool.borrow_mut().allocate().index());
            *container_color = Some(color);
            tracing::debug!(
                "ensure_container_color: allocated container color {} for this bridge",
                color
            );
            color
        }
    }

    /// Returns shared sessions reference
    #[must_use]
    pub fn shared_sessions(&self) -> SharedSessions {
        Rc::clone(&self.sessions)
    }

    /// Returns shared terminals reference
    #[must_use]
    pub fn shared_terminals(&self) -> SharedTerminals {
        Rc::clone(&self.terminals)
    }

    /// Returns the number of panes
    #[must_use]
    pub fn pane_count(&self) -> usize {
        self.adapter.borrow().panel_count()
    }

    /// Returns the top-level split direction and position, if this bridge is
    /// currently split.
    ///
    /// Used to persist the layout in a workspace profile. Returns `None` for a
    /// single (unsplit) pane.
    #[must_use]
    pub fn root_split(&self) -> Option<(rustconn_core::split::SplitDirection, f64)> {
        self.adapter.borrow().root_split()
    }

    /// Sets the root split divider position as a fraction (0.0..=1.0).
    ///
    /// Reapplies a split ratio saved in a workspace profile after
    /// `apply_layout` has recreated the split (which otherwise opens 50/50).
    /// Returns `false` when the view is not split.
    pub fn set_root_split_position(&self, fraction: f64) -> bool {
        self.adapter.borrow_mut().set_root_split_position(fraction)
    }

    /// Returns the direction of every split in the tree (pre-order DFS).
    #[must_use]
    pub fn all_split_directions(&self) -> Vec<rustconn_core::split::SplitDirection> {
        self.adapter.borrow().all_split_directions()
    }

    /// Returns all pane UUIDs (legacy compatibility)
    #[must_use]
    pub fn pane_ids(&self) -> Vec<Uuid> {
        self.panel_uuid_map.borrow().values().copied().collect()
    }

    /// Returns the UUID of the first pane that has no session placed in it.
    ///
    /// Used by workspace restore to find the empty panel created by
    /// `apply_layout` so the deferred guest session can be placed there.
    #[must_use]
    pub fn first_empty_pane_uuid(&self) -> Option<Uuid> {
        let adapter = self.adapter.borrow();
        let map = self.panel_uuid_map.borrow();
        for (&panel_id, &uuid) in map.iter() {
            if adapter.get_panel_session(panel_id).is_none() {
                return Some(uuid);
            }
        }
        None
    }

    /// Returns true when `pane_uuid` is a known pane with no session in it.
    #[must_use]
    pub fn is_pane_empty(&self, pane_uuid: Uuid) -> bool {
        let Some(&panel_id) = self.uuid_panel_map.borrow().get(&pane_uuid) else {
            return false;
        };
        self.adapter.borrow().get_panel_session(panel_id).is_none()
    }

    /// Returns the focused pane UUID
    #[must_use]
    pub fn focused_pane_id(&self) -> Option<Uuid> {
        *self.focused_pane_uuid.borrow()
    }

    /// Returns true if there is a focused pane
    #[must_use]
    pub fn has_focused_pane(&self) -> bool {
        self.focused_pane_uuid.borrow().is_some()
    }

    /// Returns all session IDs known to this bridge.
    ///
    /// Sourced from the internal `sessions` map, which is populated only by
    /// [`Self::add_session`]. Sessions moved into a pane via
    /// [`Self::move_session_to_panel_with_terminal`] are tracked in the pane's
    /// `current_session` field; for those, prefer [`Self::active_sessions`].
    #[must_use]
    pub fn session_ids(&self) -> Vec<Uuid> {
        self.sessions.borrow().keys().copied().collect()
    }

    /// Returns the number of sessions known to the `sessions` map.
    ///
    /// Note: this counts sessions registered via [`Self::add_session`], not
    /// necessarily the number of panels currently displaying a session.
    /// For broadcast / split-view UI gating use [`Self::active_session_count`].
    #[must_use]
    pub fn session_count(&self) -> usize {
        self.sessions.borrow().len()
    }

    /// Returns the IDs of sessions currently displayed in panes.
    ///
    /// Computed from each pane's `current_session` rather than the bridge's
    /// `sessions` map, so it reflects sessions placed via
    /// [`Self::move_session_to_panel_with_terminal`] (used by Select Tab) as
    /// well as those added via [`Self::add_session`].
    #[must_use]
    pub fn active_sessions(&self) -> Vec<Uuid> {
        self.panes
            .borrow()
            .iter()
            .filter_map(TerminalPane::current_session)
            .collect()
    }

    /// Returns the number of panes currently displaying a session.
    ///
    /// This is the correct count for UI gating (e.g. broadcast toggle):
    /// it reflects what the user actually sees on screen, not the internal
    /// `sessions` map state.
    #[must_use]
    pub fn active_session_count(&self) -> usize {
        self.panes
            .borrow()
            .iter()
            .filter(|p| p.current_session().is_some())
            .count()
    }

    /// Returns the displayed sessions that are backed by a VTE terminal.
    ///
    /// Keystroke broadcast mirrors VTE `commit` signals, so only these
    /// sessions can participate; embedded RDP/VNC/SPICE viewers are excluded.
    #[must_use]
    pub fn terminal_sessions(&self) -> Vec<Uuid> {
        let terminals = self.terminals.borrow();
        self.active_sessions()
            .into_iter()
            .filter(|sid| terminals.contains_key(sid))
            .collect()
    }

    /// Returns true if any displayed session lacks a VTE terminal.
    ///
    /// Signals that an embedded viewer occupies a panel, which the broadcast
    /// gating uses to keep keystroke mirroring terminal-only.
    #[must_use]
    pub fn has_embedded_panel(&self) -> bool {
        let terminals = self.terminals.borrow();
        self.active_sessions()
            .iter()
            .any(|sid| !terminals.contains_key(sid))
    }

    /// Returns true if any pane has an active session
    #[must_use]
    pub fn has_active_sessions(&self) -> bool {
        let adapter = self.adapter.borrow();
        adapter
            .panel_ids()
            .iter()
            .any(|&pid| adapter.get_panel_session(pid).is_some())
    }

    /// Adds a session to the shared session list.
    ///
    /// The display widget is no longer passed here: it is resolved on demand
    /// via the content provider (see [`Self::content_widget`]), which lets a
    /// panel host any session's widget (VTE terminal or embedded viewer)
    /// uniformly.
    pub fn add_session(&self, session: TerminalSession) {
        let session_id = session.id;
        tracing::debug!("add_session: session_id={}", session_id);
        self.sessions.borrow_mut().insert(session_id, session);
    }

    /// Sets the provider used to resolve a session's display widget.
    ///
    /// The window wires this to `TerminalNotebook::get_session_display_widget`
    /// so the bridge can place terminals and embedded viewers through one path.
    pub fn set_content_provider(&self, provider: ContentProvider) {
        *self.content_provider.borrow_mut() = Some(provider);
    }

    /// Resolves the display widget for a session for placement in a panel.
    ///
    /// Uses the wired content provider first (VTE terminal or embedded
    /// RDP/VNC/SPICE viewer); falls back to the internal `terminals` map when
    /// no provider is set. Returns `None` when the session has no live widget.
    #[must_use]
    pub fn content_widget(&self, session_id: Uuid) -> Option<gtk4::Widget> {
        let provider = self.content_provider.borrow().as_ref().map(Rc::clone);
        if let Some(provider) = provider
            && let Some(widget) = provider(session_id)
        {
            return Some(widget);
        }
        self.terminals
            .borrow()
            .get(&session_id)
            .map(|t| t.clone().upcast())
    }

    /// Removes a session from the shared session list
    pub fn remove_session(&self, session_id: Uuid) {
        self.sessions.borrow_mut().remove(&session_id);
        self.terminals.borrow_mut().remove(&session_id);
    }

    /// Gets session info by ID
    #[must_use]
    pub fn get_session_info(&self, session_id: Uuid) -> Option<TerminalSession> {
        self.sessions.borrow().get(&session_id).cloned()
    }

    /// Gets terminal by session ID
    #[must_use]
    pub fn get_terminal(&self, session_id: Uuid) -> Option<Terminal> {
        self.terminals.borrow().get(&session_id).cloned()
    }

    /// Returns the focused pane's current session
    #[must_use]
    pub fn get_focused_session(&self) -> Option<Uuid> {
        let focused_uuid = (*self.focused_pane_uuid.borrow())?;
        let panel_id = *self.uuid_panel_map.borrow().get(&focused_uuid)?;
        let adapter = self.adapter.borrow();
        adapter.get_panel_session(panel_id).map(|sid| sid.as_uuid())
    }

    /// Gets the session displayed in a specific pane
    ///
    /// This uses the pane's `current_session` field which is updated when
    /// sessions are moved to panels via `move_session_to_panel_with_terminal`
    /// or `show_session`.
    /// Returns the session currently displayed in a pane
    ///
    /// This queries the adapter's panel model directly via the UUID→PanelId mapping.
    #[must_use]
    pub fn get_pane_session(&self, pane_uuid: Uuid) -> Option<Uuid> {
        let panel_id = *self.uuid_panel_map.borrow().get(&pane_uuid)?;
        self.adapter
            .borrow()
            .get_panel_session(panel_id)
            .map(|sid| sid.as_uuid())
    }

    /// Gets the color index for a specific pane by its UUID
    ///
    /// All panes in a split container share the same container color.
    #[must_use]
    pub fn get_pane_color(&self, _pane_uuid: Uuid) -> Option<usize> {
        *self.container_color.borrow()
    }

    /// Returns true if a session is displayed in any pane
    #[must_use]
    pub fn is_session_displayed(&self, session_id: Uuid) -> bool {
        let adapter = self.adapter.borrow();
        let session = SessionId::from_uuid(session_id);
        adapter
            .panel_ids()
            .iter()
            .any(|&pid| adapter.get_panel_session(pid) == Some(session))
    }

    /// Splits the focused pane
    ///
    /// Returns (new_pane_uuid, new_pane_color_index, original_pane_color_index)
    #[must_use]
    pub fn split(&self, direction: SplitDirection) -> Option<(Uuid, usize, usize)> {
        self.split_with_close_callback(direction, || {})
    }

    /// Splits with a close callback
    ///
    /// Returns (new_pane_uuid, container_color_index, container_color_index)
    /// Both color indices are the same - the container's color.
    /// All panels in this split container share the same color.
    pub fn split_with_close_callback<F>(
        &self,
        direction: SplitDirection,
        _on_close: F,
    ) -> Option<(Uuid, usize, usize)>
    where
        F: Fn() + 'static,
    {
        // Get the focused (original) pane before splitting
        let original_uuid = (*self.focused_pane_uuid.borrow())?;
        let _original_panel_id = *self.uuid_panel_map.borrow().get(&original_uuid)?;

        let mut adapter = self.adapter.borrow_mut();
        let new_panel_id = adapter.split(direction.to_core()).ok()?;
        drop(adapter); // Release borrow before modifying other state

        // Ensure container has a color allocated (only allocates once on first split)
        let container_color = self.ensure_container_color();

        tracing::debug!(
            "split_with_close_callback: using container color {} for all panels in this bridge",
            container_color
        );

        // Set the container color on all panes (both existing and new)
        {
            let mut panes = self.panes.borrow_mut();
            for pane in panes.iter_mut() {
                pane.set_color_index(container_color);
            }
        }

        // Create UUID mapping for new panel
        let new_uuid = Uuid::new_v4();
        self.panel_uuid_map
            .borrow_mut()
            .insert(new_panel_id, new_uuid);
        self.uuid_panel_map
            .borrow_mut()
            .insert(new_uuid, new_panel_id);

        // Create legacy pane for backward compatibility with the container color
        let new_pane = TerminalPane::with_id_and_color(new_uuid, container_color);
        self.panes.borrow_mut().push(new_pane);

        // Focus stays on original pane (where session will be displayed)
        // This is already the case since we didn't change focused_pane_uuid

        // Restore terminal content in all panels after rebuild_widgets()
        // This is critical: adapter.split() calls rebuild_widgets() which recreates
        // all panel widgets with "Loading..." placeholders for occupied panels.
        // We need to restore the actual terminal content from self.terminals.
        self.restore_panel_contents();

        // Return the same color for both - all panels share the container color
        Some((new_uuid, container_color, container_color))
    }

    /// Shows a session in the focused pane
    ///
    /// This method places a session in the currently focused pane and sets
    /// the session's color to match the pane's color for consistent tab coloring.
    pub fn show_session(&self, session_id: Uuid) -> Result<(), String> {
        tracing::debug!("show_session: session_id={}", session_id);

        let focused_uuid = self.focused_pane_uuid.borrow().ok_or("No focused pane")?;
        let panel_id = *self
            .uuid_panel_map
            .borrow()
            .get(&focused_uuid)
            .ok_or("Panel not found")?;

        tracing::debug!(
            "show_session: focused_uuid={}, panel_id={}",
            focused_uuid,
            panel_id
        );

        let session = SessionId::from_uuid(session_id);
        self.adapter
            .borrow_mut()
            .place_in_panel(panel_id, session)
            .map_err(|e| e.to_string())?;

        // Update pane's current_session so active_session_count() / active_sessions()
        // reflect that this pane is now displaying a session. Without this the
        // header-bar broadcast toggle (which relies on these helpers) would stay
        // hidden even after the first split is fully populated.
        {
            let mut panes = self.panes.borrow_mut();
            if let Some(pane) = panes.iter_mut().find(|p| p.id() == focused_uuid) {
                pane.set_current_session(Some(session_id));
            } else {
                tracing::warn!(
                    "show_session: pane not found for focused uuid={}",
                    focused_uuid
                );
            }
        }

        // Session is now tracked by the adapter via place_in_panel above.
        // Set session color to match container color for consistent tab coloring.
        if let Some(color_index) = *self.container_color.borrow() {
            self.set_session_color(session_id, color_index);
        }

        // Set content (VTE terminal or embedded viewer) if resolvable.
        if let Some(content) = self.content_widget(session_id) {
            tracing::debug!(
                "show_session: found content widget for session {}, setting panel content",
                session_id
            );
            // Remove the widget from any previous parent first — a GTK widget
            // can only have one parent, and we reparent the same instance.
            Self::detach_from_parent(&content);

            let placed = self.wrap_content_for_panel(&content);
            self.adapter.borrow().set_panel_content(panel_id, &placed);

            // Ensure the content widget is visible
            content.set_visible(true);
        } else {
            tracing::warn!(
                "show_session: no content widget found for session {}",
                session_id
            );
        }

        // Update the panel header with the connection name (issue #277).
        self.update_panel_label(panel_id, session_id);

        self.emit_title_source();
        Ok(())
    }

    /// Reparents a terminal from TabView back to its split pane
    ///
    /// This is called when switching to a tab that has a split_color assigned,
    /// meaning the session belongs to a split view. The terminal needs to be
    /// moved from the TabView page back into the appropriate split pane.
    pub fn reparent_terminal_to_split(&self, session_id: Uuid) -> Result<(), String> {
        let session = SessionId::from_uuid(session_id);

        // First, check if session is already displayed in a panel
        let adapter = self.adapter.borrow();
        let existing_panel = adapter
            .panel_ids()
            .into_iter()
            .find(|&pid| adapter.get_panel_session(pid) == Some(session));
        drop(adapter);

        let panel_id = if let Some(pid) = existing_panel {
            // Session is already in a panel, just need to reparent terminal
            pid
        } else {
            // Session is not in any panel - need to find panel by color and place session
            let color_index = self
                .get_session_color(session_id)
                .ok_or("Session has no color assigned")?;

            // Find pane with matching color
            let panes = self.panes.borrow();
            let pane_uuid = panes
                .iter()
                .find(|p| p.color_index() == Some(color_index))
                .map(|p| p.id())
                .ok_or("No pane found with matching color")?;
            drop(panes);

            // Get panel ID from UUID
            let panel_id = *self
                .uuid_panel_map
                .borrow()
                .get(&pane_uuid)
                .ok_or("Panel not found for pane UUID")?;

            // Place session in the panel
            self.adapter
                .borrow_mut()
                .place_in_panel(panel_id, session)
                .map_err(|e| e.to_string())?;

            panel_id
        };

        // Resolve the content widget (terminal or embedded viewer) for this session
        let content = self
            .content_widget(session_id)
            .ok_or("Content widget not found")?;

        // Detach from current parent (reparent the same instance)
        Self::detach_from_parent(&content);

        // Set the widget as panel content (scrollbar added only for VTE)
        let placed = self.wrap_content_for_panel(&content);
        self.adapter.borrow().set_panel_content(panel_id, &placed);

        // Ensure the content widget is visible
        content.set_visible(true);

        // Update the panel header with the connection name (issue #277).
        self.update_panel_label(panel_id, session_id);

        self.emit_title_source();
        Ok(())
    }

    /// Detaches a widget from its current parent.
    ///
    /// Generic over any content widget (VTE terminal or embedded viewer): a
    /// `GtkBox` parent uses `remove`, any other parent uses `unparent`. GTK
    /// widgets can only have one parent, so this must run before re-attaching
    /// the same instance elsewhere.
    fn detach_from_parent(widget: &gtk4::Widget) {
        if let Some(parent) = widget.parent() {
            if let Some(box_widget) = parent.downcast_ref::<GtkBox>() {
                box_widget.remove(widget);
            } else {
                widget.unparent();
            }
        }
    }

    /// Prepares a terminal for placement in a split panel.
    ///
    /// VTE implements `GtkScrollable` natively — no `ScrolledWindow` needed.
    /// Wrapping in `ScrolledWindow` intercepts mouse events and breaks
    /// ncurses apps (mc, htop) that rely on VTE's internal mouse handling.
    fn prepare_terminal_for_panel(terminal: &Terminal) {
        terminal.set_hexpand(true);
        terminal.set_vexpand(true);
    }

    /// Prepares a content widget for placement in a split panel.
    ///
    /// A `vte4::Terminal` is wrapped in a horizontal box with a standalone
    /// `GtkScrollbar` bound to its `vadjustment` (the same approach used by
    /// GNOME Terminal). Any other widget (embedded RDP/VNC/SPICE viewer) is
    /// placed directly — it carries its own toolbar and reconnect banner — and
    /// the same instance is returned so no widget content is ever cloned.
    fn wrap_content_for_panel(&self, content: &gtk4::Widget) -> gtk4::Widget {
        Self::wrap_content_for_panel_impl(content, self.show_scrollbar)
    }

    /// Associated form of [`Self::wrap_content_for_panel`] for use from
    /// `'static` GTK callbacks that do not hold `&self` (drop target).
    fn wrap_content_for_panel_impl(content: &gtk4::Widget, show_scrollbar: bool) -> gtk4::Widget {
        if let Some(terminal) = content.downcast_ref::<Terminal>() {
            Self::prepare_terminal_for_panel(terminal);
            let wrapper = GtkBox::new(Orientation::Horizontal, 0);
            wrapper.set_hexpand(true);
            wrapper.set_vexpand(true);
            wrapper.append(terminal);
            if show_scrollbar {
                let scrollbar =
                    gtk4::Scrollbar::new(Orientation::Vertical, terminal.vadjustment().as_ref());
                wrapper.append(&scrollbar);
            }
            wrapper.upcast()
        } else {
            content.set_hexpand(true);
            content.set_vexpand(true);
            content.clone()
        }
    }

    /// Sets whether split panels show a scrollbar next to VTE terminals.
    pub fn set_show_scrollbar(&mut self, show: bool) {
        self.show_scrollbar = show;
    }

    /// Sets whether split panels show a connection name header (issue #277).
    pub fn set_show_pane_labels(&self, show: bool) {
        self.adapter.borrow().set_labels_visible(show);
    }

    /// Sets whether the hover-reveal corner controls are hidden (issue #374).
    pub fn set_hide_hover_controls(&self, hidden: bool) {
        self.adapter.borrow().set_hover_controls_hidden(hidden);
    }

    /// Updates the panel header label from the session map.
    ///
    /// Call after placing a session in a panel to populate the connection name
    /// header (issue #277). Safe to call unconditionally — when labels are
    /// disabled the adapter hides the header regardless.
    fn update_panel_label(&self, panel_id: rustconn_core::split::PanelId, session_id: Uuid) {
        let sessions = self.sessions.borrow();
        if let Some(session) = sessions.get(&session_id) {
            self.adapter.borrow().set_panel_label(
                panel_id,
                Some(&session.name),
                Some(&session.protocol),
            );
            self.label_cache
                .borrow_mut()
                .insert(session_id, (session.name.clone(), session.protocol.clone()));
        } else if let Some((name, protocol)) = self.label_cache.borrow().get(&session_id) {
            // Fallback: session was placed via move_session_to_panel and its
            // label was cached by a prior set_panel_label_by_uuid call.
            self.adapter
                .borrow()
                .set_panel_label(panel_id, Some(name), Some(protocol));
        }
    }

    /// Updates the panel header with explicit name and protocol values.
    ///
    /// Use this when the session is not in the internal `sessions` map (e.g.
    /// sessions placed via [`Self::move_session_to_panel`] which intentionally
    /// does not register into the map). Issue #277.
    pub fn set_panel_label_by_uuid(
        &self,
        panel_uuid: Uuid,
        session_id: Uuid,
        name: &str,
        protocol: &str,
    ) {
        if let Some(&panel_id) = self.uuid_panel_map.borrow().get(&panel_uuid) {
            self.adapter
                .borrow()
                .set_panel_label(panel_id, Some(name), Some(protocol));
        }
        // Cache so restore_panel_contents can re-apply after a layout rebuild.
        self.label_cache
            .borrow_mut()
            .insert(session_id, (name.to_string(), protocol.to_string()));
    }

    /// Draws the View Only eye in the header of each pane whose session is in
    /// `sessions`, and clears it everywhere else.
    ///
    /// Called from the notebook's split title path with the notebook's View
    /// Only state, the one the tab indicators read too. A layout that is busy
    /// (borrowed mutably) is skipped; the next title refresh catches up.
    pub fn set_view_only_sessions(&self, sessions: &[Uuid]) {
        let Ok(adapter) = self.adapter.try_borrow() else {
            tracing::debug!("split view: layout busy, view-only headers not refreshed");
            return;
        };
        adapter.set_view_only_sessions(sessions);
    }

    /// Shows a session's new name in the header of the pane that holds it.
    ///
    /// The header (issue #277) is otherwise written only when a session is
    /// placed, so after a rename it kept the old name while the tab title
    /// showed the new one (issue #421). Updates the bridge's own copy of the
    /// name and the label cache too, so a layout rebuild keeps the new name.
    /// A session this bridge never labelled is left alone.
    pub fn relabel_session(&self, session_id: Uuid, name: &str) {
        let protocol = self
            .sessions
            .borrow_mut()
            .get_mut(&session_id)
            .map(|session| {
                name.clone_into(&mut session.name);
                session.protocol.clone()
            })
            .or_else(|| {
                self.label_cache
                    .borrow()
                    .get(&session_id)
                    .map(|(_, protocol)| protocol.clone())
            });
        let Some(protocol) = protocol else {
            return;
        };
        self.label_cache
            .borrow_mut()
            .insert(session_id, (name.to_owned(), protocol.clone()));
        let adapter = self.adapter.borrow();
        for panel_id in adapter.panel_ids() {
            if adapter
                .get_panel_session(panel_id)
                .is_some_and(|session| session.as_uuid() == session_id)
            {
                adapter.set_panel_label(panel_id, Some(name), Some(&protocol));
            }
        }
    }

    /// Clears a session from all panes
    pub fn clear_session_from_panes(&self, session_id: Uuid) {
        let session = SessionId::from_uuid(session_id);
        let adapter = self.adapter.borrow_mut();

        // Find panel with this session and clear it
        for panel_id in adapter.panel_ids() {
            if adapter.get_panel_session(panel_id) == Some(session) {
                adapter.clear_panel(panel_id);
                // Hide the panel header (issue #277).
                adapter.set_panel_label(panel_id, None, None);

                // Also clear current_session on the corresponding pane
                if let Some(&pane_uuid) = self.panel_uuid_map.borrow().get(&panel_id) {
                    let mut panes = self.panes.borrow_mut();
                    if let Some(pane) = panes.iter_mut().find(|p| p.id() == pane_uuid) {
                        pane.set_current_session(None);
                    }
                }
                break;
            }
        }
        drop(adapter);

        self.clear_session_color(session_id);
        self.remove_session(session_id);
        self.forget_broadcast_exclusion(session_id);
        self.emit_title_source();
    }

    /// Closes a session from panes with auto-cleanup
    ///
    /// Returns `true` if the split view should be closed (no panels remain or
    /// this was the last session and the split should be closed).
    #[must_use]
    pub fn close_session_from_panes(&self, session_id: Uuid) -> bool {
        let session = SessionId::from_uuid(session_id);
        let mut adapter = self.adapter.borrow_mut();

        // Find panel with this session
        let panel_to_remove = adapter
            .panel_ids()
            .into_iter()
            .find(|&pid| adapter.get_panel_session(pid) == Some(session));

        self.clear_session_color(session_id);
        self.remove_session(session_id);
        self.forget_broadcast_exclusion(session_id);

        if let Some(panel_id) = panel_to_remove {
            // Try to remove the panel
            let _ = adapter.remove_panel(panel_id);

            // Remove from UUID maps
            let removed_uuid = self.panel_uuid_map.borrow_mut().remove(&panel_id);
            if let Some(uuid) = removed_uuid {
                self.uuid_panel_map.borrow_mut().remove(&uuid);
                // Remove from panes list
                self.panes.borrow_mut().retain(|p| p.id() != uuid);
                // A focused pane that is gone would make the next
                // `close_pane` fail with "Panel not found"; move the focus to
                // the first remaining pane, as `close_pane` does.
                if *self.focused_pane_uuid.borrow() == Some(uuid) {
                    let next = adapter.panel_ids().first().and_then(|next_panel| {
                        self.panel_uuid_map.borrow().get(next_panel).copied()
                    });
                    *self.focused_pane_uuid.borrow_mut() = next;
                }
            }
        }

        // Check remaining state
        let remaining_panels = adapter.panel_ids();
        let no_panels = remaining_panels.is_empty();
        let no_sessions = !remaining_panels
            .iter()
            .any(|&pid| adapter.get_panel_session(pid).is_some());

        // Release container color only when closing the entire split view
        if (no_panels || no_sessions)
            && let Some(color) = *self.container_color.borrow()
        {
            self.color_pool
                .borrow_mut()
                .release(rustconn_core::split::ColorId::new(color as u8));
            *self.container_color.borrow_mut() = None;
        }
        drop(adapter);
        self.emit_title_source();

        // When the last remaining Panel in a Split_Container
        // is closed, close the parent Root_Tab. We signal this by returning true
        // when no panels remain OR when no sessions remain (the split should close).
        no_panels || no_sessions
    }

    /// Closes the focused pane
    ///
    /// Returns `Ok(true)` if the split view should be closed (no panels remain),
    /// `Ok(false)` if there are still panels remaining.
    pub fn close_pane(&self) -> Result<bool, String> {
        let focused_uuid = self.focused_pane_uuid.borrow().ok_or("No focused pane")?;
        let panel_id = *self
            .uuid_panel_map
            .borrow()
            .get(&focused_uuid)
            .ok_or("Panel not found")?;

        // Get the session in this pane before closing (for color cleanup)
        let session_in_pane = {
            let adapter = self.adapter.borrow();
            adapter.get_panel_session(panel_id).map(|s| s.as_uuid())
        };

        // Clear session color if there was a session
        if let Some(session_id) = session_in_pane {
            self.clear_session_color(session_id);
            self.forget_broadcast_exclusion(session_id);
        }

        let mut adapter = self.adapter.borrow_mut();
        adapter.remove_panel(panel_id).map_err(|e| e.to_string())?;

        // Remove from UUID maps
        self.panel_uuid_map.borrow_mut().remove(&panel_id);
        self.uuid_panel_map.borrow_mut().remove(&focused_uuid);

        // Remove from panes list
        self.panes.borrow_mut().retain(|p| p.id() != focused_uuid);

        // Check if this was the last panel
        let remaining_panels = adapter.panel_ids();
        let should_close_split = remaining_panels.is_empty();
        drop(adapter);

        // Release container color only when closing the entire split view
        if should_close_split && let Some(color) = *self.container_color.borrow() {
            self.color_pool
                .borrow_mut()
                .release(rustconn_core::split::ColorId::new(color as u8));
            *self.container_color.borrow_mut() = None;
        }

        // Update focused pane to first available
        if let Some(&new_panel_id) = remaining_panels.first() {
            if let Some(&new_uuid) = self.panel_uuid_map.borrow().get(&new_panel_id) {
                *self.focused_pane_uuid.borrow_mut() = Some(new_uuid);
            }
        } else {
            *self.focused_pane_uuid.borrow_mut() = None;
        }

        // The focus moved to the first remaining pane, so the tab title follows
        // it there.
        self.emit_title_source();
        Ok(should_close_split)
    }

    /// Restores terminal content to all panels that have sessions
    ///
    /// This is called after closing a pane to ensure remaining panels
    /// display their terminal content properly instead of placeholders.
    pub fn restore_panel_contents(&self) {
        let adapter = self.adapter.borrow();
        let panel_ids = adapter.panel_ids();

        tracing::debug!(
            "restore_panel_contents: restoring {} panels",
            panel_ids.len()
        );

        for panel_id in panel_ids {
            if let Some(session_id) = adapter.get_panel_session(panel_id) {
                let session_uuid = session_id.as_uuid();

                tracing::debug!(
                    "restore_panel_contents: panel {} has session {}, resolving content widget",
                    panel_id,
                    session_uuid
                );

                // Resolve the content widget (terminal or embedded viewer)
                if let Some(content) = self.content_widget(session_uuid) {
                    // Detach from current parent (reparent the same instance)
                    Self::detach_from_parent(&content);

                    // Set the widget as panel content (scrollbar added only for VTE)
                    let placed = self.wrap_content_for_panel(&content);
                    adapter.set_panel_content(panel_id, &placed);

                    // Ensure the content widget is visible
                    content.set_visible(true);

                    // Update the panel header with the connection name (issue #277).
                    // Cannot call update_panel_label here because `adapter` is
                    // already borrowed — inline the lookup with label_cache fallback.
                    {
                        let sessions = self.sessions.borrow();
                        if let Some(session) = sessions.get(&session_uuid) {
                            adapter.set_panel_label(
                                panel_id,
                                Some(&session.name),
                                Some(&session.protocol),
                            );
                        } else {
                            drop(sessions);
                            let cache = self.label_cache.borrow();
                            if let Some((name, protocol)) = cache.get(&session_uuid) {
                                adapter.set_panel_label(panel_id, Some(name), Some(protocol));
                            }
                        }
                    }

                    tracing::debug!(
                        "restore_panel_contents: restored content for session {} in panel {}",
                        session_uuid,
                        panel_id
                    );
                } else {
                    tracing::warn!(
                        "restore_panel_contents: no content widget for session {} in panel {} \
                         — showing empty placeholder so the pane keeps its actions",
                        session_uuid,
                        panel_id
                    );
                    // Defensive fallback (issue #374 follow-up): a panel whose
                    // session has no resolvable content widget — e.g. a stale
                    // reused layout pointing at a killed session — would
                    // otherwise be left with NO content and NO placeholder: a
                    // dead pane with no header actions, no hover buttons and no
                    // Select Tab / close X. Clearing it to the empty placeholder
                    // gives the user a way to act on it (pick a tab, or close
                    // it) even when the primary fix (dropping the stale bridge
                    // entry on teardown) is bypassed by some other path.
                    adapter.clear_panel(panel_id);
                }
            } else {
                tracing::debug!("restore_panel_contents: panel {} has no session", panel_id);
            }
        }
        drop(adapter);
        // The rebuild made new headers, with new Broadcast check boxes.
        self.refresh_broadcast_controls();
    }

    /// Reports whether a session takes part in this split's broadcast.
    #[must_use]
    pub fn is_broadcast_member(&self, session_id: Uuid) -> bool {
        !self.broadcast_excluded.borrow().contains(&session_id)
    }

    /// Returns the sessions a keystroke typed in `source` is mirrored to.
    ///
    /// Empty when `source` is out of the broadcast. Whether broadcast is on and
    /// whether `source` is still in this split are the caller's checks.
    #[must_use]
    pub fn broadcast_targets(&self, source: Uuid) -> Vec<Uuid> {
        broadcast_targets(
            source,
            &self.active_sessions(),
            &self.broadcast_excluded.borrow(),
        )
    }

    /// Drops a session's exclusion when it leaves this split.
    ///
    /// The exclusion is a choice made for this split: a session that comes
    /// back later, from its own tab or another split, comes back included and
    /// its ticked check box says so.
    fn forget_broadcast_exclusion(&self, session_id: Uuid) {
        self.broadcast_excluded.borrow_mut().remove(&session_id);
    }

    /// Brings the panels' Broadcast check boxes in line with the split's state.
    ///
    /// Call after broadcast is switched on or off and after the panes or their
    /// contents change: the check boxes are rebuilt with the panes, and one is
    /// only offered on a panel that holds a terminal. Exclusions of sessions no
    /// longer in any panel (replaced by another session) are dropped here.
    pub fn refresh_broadcast_controls(&self) {
        let active = self.broadcast_active.get();
        let adapter = self.adapter.borrow();
        let placed: HashSet<Uuid> = adapter
            .panel_ids()
            .into_iter()
            .filter_map(|panel_id| adapter.get_panel_session(panel_id))
            .map(|session| session.as_uuid())
            .collect();
        self.broadcast_excluded
            .borrow_mut()
            .retain(|session_id| placed.contains(session_id));
        // With two terminals, unticking one leaves nothing to mirror to, which
        // the header-bar Broadcast button already does. The check boxes are
        // offered from three terminals on; below that every pane is back in,
        // so no pane stays out with no box to put it back.
        let terminals = placed
            .iter()
            .filter(|session_id| self.get_terminal(**session_id).is_some())
            .count();
        let offer_checks = terminals >= MIN_PANES_FOR_BROADCAST_CHECKS;
        if !offer_checks {
            self.broadcast_excluded.borrow_mut().clear();
        }
        adapter.set_broadcast_controls(active && offer_checks, |panel_id| {
            let session_id = adapter.get_panel_session(panel_id)?.as_uuid();
            self.get_terminal(session_id)?;
            Some(self.is_broadcast_member(session_id))
        });
    }

    /// Returns true if the split view has no active sessions in any pane
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let adapter = self.adapter.borrow();
        !adapter
            .panel_ids()
            .iter()
            .any(|&pid| adapter.get_panel_session(pid).is_some())
    }

    /// Returns true if the split view has only one panel (not actually split)
    #[must_use]
    pub fn is_single_panel(&self) -> bool {
        self.adapter.borrow().panel_count() <= 1
    }

    /// Focuses the next pane
    ///
    /// Cycles through panes and updates both internal tracking and visual styling.
    pub fn focus_next_pane(&self) -> Result<(), String> {
        let pane_uuids: Vec<Uuid> = self.pane_ids();
        if pane_uuids.is_empty() {
            return Err("No panes".to_string());
        }

        let current = self.focused_pane_uuid.borrow();
        let current_idx = current
            .and_then(|uuid| pane_uuids.iter().position(|&u| u == uuid))
            .unwrap_or(0);

        let next_idx = (current_idx + 1) % pane_uuids.len();
        let next_uuid = pane_uuids[next_idx];

        // Use focus_pane to update both internal state and visual styling
        drop(current); // Release borrow before calling focus_pane
        self.focus_pane(next_uuid)
    }

    /// Focuses a specific pane
    ///
    /// Updates both the internal focused pane tracking and the adapter's
    /// visual focus styling (adds `focused-panel` CSS class).
    pub fn focus_pane(&self, pane_uuid: Uuid) -> Result<(), String> {
        let panel_id = *self
            .uuid_panel_map
            .borrow()
            .get(&pane_uuid)
            .ok_or("Pane not found")?;

        *self.focused_pane_uuid.borrow_mut() = Some(pane_uuid);

        // Update adapter focus styling
        let styled = self
            .adapter
            .borrow_mut()
            .set_focus(panel_id)
            .map_err(|e| e.to_string());
        self.emit_title_source();
        styled
    }

    /// Sets up drop target for a pane with callbacks
    ///
    /// When a session is dropped onto this pane:
    /// 1. `get_session_info` is called to get the session info and terminal
    /// 2. The session is placed in the panel
    /// 3. `on_drop` is called with the session ID and the pane's color index
    ///
    /// The pane's color index is used so that the tab color matches the pane color.
    pub fn setup_pane_drop_target_with_callbacks<F, G>(
        &self,
        pane_uuid: Uuid,
        get_session_info: F,
        on_drop: G,
    ) where
        F: Fn(Uuid) -> Option<(TerminalSession, Option<Terminal>)> + 'static,
        G: Fn(Uuid, usize) + 'static,
    {
        let panel_id = match self.uuid_panel_map.borrow().get(&pane_uuid) {
            Some(&id) => id,
            None => return,
        };

        let Some(widget) = self.adapter.borrow().get_panel_widget(panel_id) else {
            return;
        };

        // Create drop target that accepts string data (session ID as string)
        let drop_target =
            gtk4::DropTarget::new(gtk4::glib::Type::STRING, gtk4::gdk::DragAction::MOVE);

        // Clone references for callbacks
        let widget_for_enter = widget.clone();
        let widget_for_leave = widget.clone();
        let widget_for_drop = widget.clone();
        let adapter_rc = Rc::clone(&self.adapter);
        let container_color_rc = Rc::clone(&self.container_color);
        let sessions_rc = Rc::clone(&self.sessions);
        let terminals_rc = Rc::clone(&self.terminals);
        let content_provider_rc = Rc::clone(&self.content_provider);
        let focused_pane_uuid = Rc::new(RefCell::new(pane_uuid));
        let show_scrollbar_for_drop = self.show_scrollbar;
        let title_probe = self.title_probe();

        // Visual feedback on enter
        drop_target.connect_enter(move |_target, _x, _y| {
            widget_for_enter.add_css_class("drop-target-highlight");
            gtk4::gdk::DragAction::MOVE
        });

        // Remove highlight on leave
        drop_target.connect_leave(move |_target| {
            widget_for_leave.remove_css_class("drop-target-highlight");
        });

        // Handle the drop
        let get_session_info = Rc::new(get_session_info);
        let on_drop = Rc::new(on_drop);

        drop_target.connect_drop(move |_target, value, _x, _y| {
            widget_for_drop.remove_css_class("drop-target-highlight");

            // Parse session ID from drop data
            let drag_data = match value.get::<String>() {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("Failed to get string from drop value: {e}");
                    return false;
                }
            };

            // Skip group drops
            if drag_data.starts_with("group:") {
                tracing::debug!("Groups cannot be dropped on split panels");
                return false;
            }

            // Parse session ID (format: "uuid" or "conn:uuid" for sidebar items)
            let session_uuid = if let Some(conn_id_str) = drag_data.strip_prefix("conn:") {
                // Sidebar connection - we can't handle this here, need to create session first
                tracing::debug!(
                    "Sidebar connection {} dropped - not handled by this drop target",
                    conn_id_str
                );
                return false;
            } else {
                match uuid::Uuid::parse_str(&drag_data) {
                    Ok(uuid) => uuid,
                    Err(e) => {
                        tracing::warn!("Failed to parse session ID from drop data: {e}");
                        return false;
                    }
                }
            };

            // Get session info and terminal using the callback
            let Some((session_info, terminal_opt)) = get_session_info(session_uuid) else {
                tracing::warn!("Failed to get session info for {}", session_uuid);
                return false;
            };

            // Add session to our internal maps
            sessions_rc.borrow_mut().insert(session_uuid, session_info);
            if let Some(ref terminal) = terminal_opt {
                terminals_rc
                    .borrow_mut()
                    .insert(session_uuid, terminal.clone());
            }

            // Place session in panel
            let session = rustconn_core::split::SessionId::from_uuid(session_uuid);
            if let Err(e) = adapter_rc.borrow_mut().place_in_panel(panel_id, session) {
                tracing::warn!("Failed to place session in panel: {e}");
                return false;
            }

            // Display the session's content widget: prefer the content provider
            // (VTE terminal or embedded RDP/VNC/SPICE viewer), falling back to
            // the dropped terminal when no provider is wired.
            let content = content_provider_rc
                .borrow()
                .as_ref()
                .and_then(|provider| provider(session_uuid))
                .or_else(|| terminal_opt.as_ref().map(|t| t.clone().upcast()));
            if let Some(content) = content {
                Self::detach_from_parent(&content);
                let placed = Self::wrap_content_for_panel_impl(&content, show_scrollbar_for_drop);
                adapter_rc.borrow().set_panel_content(panel_id, &placed);
                content.set_visible(true);
            }

            // Update the panel header with the connection name (issue #277).
            {
                let sessions = sessions_rc.borrow();
                if let Some(session) = sessions.get(&session_uuid) {
                    adapter_rc.borrow().set_panel_label(
                        panel_id,
                        Some(&session.name),
                        Some(&session.protocol),
                    );
                }
            }

            // Get the container color and call the on_drop callback
            // (adapter already knows about the session via place_in_panel above)
            let color_index = *container_color_rc.borrow();

            if let Some(color) = color_index {
                tracing::debug!(
                    "Drop: session {} placed in pane {} with color {}",
                    session_uuid,
                    *focused_pane_uuid.borrow(),
                    color
                );
                on_drop(session_uuid, color);
            } else {
                tracing::warn!(
                    "Drop: pane {} has no color assigned",
                    *focused_pane_uuid.borrow()
                );
            }

            // The layout gained a session, which the tab tooltip lists.
            title_probe.emit();
            true
        });

        widget.add_controller(drop_target);
    }

    /// Shows info content in the focused pane
    pub fn show_info_content(&self, connection: &rustconn_core::Connection) {
        if let Some(focused_uuid) = *self.focused_pane_uuid.borrow()
            && let Some(&panel_id) = self.uuid_panel_map.borrow().get(&focused_uuid)
        {
            let adapter = self.adapter.borrow();
            let info_content = Self::create_info_content(connection);
            adapter.set_panel_content(panel_id, &info_content);
            // Update the panel header with the connection name (issue #277).
            // `as_str`, not `{:?}`: every other caller of `set_panel_label`
            // passes `SessionInfo::protocol`, which is this same lowercase
            // identifier. Debug would put the Rust variant name in the header —
            // "Ssh", "ZeroTrust" — and only in this one pane.
            adapter.set_panel_label(
                panel_id,
                Some(&connection.name),
                Some(connection.protocol.as_str()),
            );
        }
    }

    /// Creates info content widget for a connection
    fn create_info_content(connection: &rustconn_core::Connection) -> GtkBox {
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_hexpand(true);
        scroll.set_vexpand(true);
        scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(24);
        content.set_margin_bottom(24);
        content.set_margin_start(24);
        content.set_margin_end(24);
        content.set_valign(gtk4::Align::Start);

        // Connection name header
        let name_label = gtk4::Label::builder()
            .label(&connection.name)
            .css_classes(["title-1"])
            .halign(gtk4::Align::Start)
            .build();
        content.append(&name_label);

        // Basic info section
        let basic_frame = adw::PreferencesGroup::builder()
            .title(i18n("Basic Information"))
            .build();

        // Protocol row
        let protocol_row = adw::ActionRow::builder()
            .title(i18n("Protocol"))
            .subtitle(format!("{:?}", connection.protocol))
            .build();
        basic_frame.add(&protocol_row);

        // Host row
        let host_row = adw::ActionRow::builder()
            .title(i18n("Host"))
            .subtitle(format!("{}:{}", connection.host, connection.port))
            .build();
        basic_frame.add(&host_row);

        // Username row
        if let Some(ref username) = connection.username {
            let username_row = adw::ActionRow::builder()
                .title(i18n("Username"))
                .subtitle(username)
                .build();
            basic_frame.add(&username_row);
        }

        content.append(&basic_frame);

        // Wrap in scrolled window
        // A clamp, not a width request: a 600 px minimum inside a scroller
        // that cannot scroll sideways was clipped in a narrow window.
        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .child(&content)
            .build();
        scroll.set_child(Some(&clamp));

        let wrapper = GtkBox::new(Orientation::Vertical, 0);
        wrapper.set_hexpand(true);
        wrapper.set_vexpand(true);
        wrapper.append(&scroll);
        wrapper
    }

    /// Resets the split view to initial state
    #[must_use]
    pub fn reset(&self) -> Vec<Uuid> {
        let displayed_sessions: Vec<Uuid> = self
            .adapter
            .borrow()
            .panel_ids()
            .iter()
            .filter_map(|&pid| {
                self.adapter
                    .borrow()
                    .get_panel_session(pid)
                    .map(|s| s.as_uuid())
            })
            .collect();

        // Release container color back to pool
        if let Some(color) = *self.container_color.borrow() {
            self.color_pool
                .borrow_mut()
                .release(rustconn_core::split::ColorId::new(color as u8));
        }

        // Clear all state
        *self.container_color.borrow_mut() = None;
        self.session_colors.borrow_mut().clear();
        self.sessions.borrow_mut().clear();
        self.terminals.borrow_mut().clear();
        self.panel_uuid_map.borrow_mut().clear();
        self.uuid_panel_map.borrow_mut().clear();
        self.panes.borrow_mut().clear();

        // Create new adapter
        let new_adapter = SplitViewAdapter::new();

        // Remove old widget and add new one
        while let Some(child) = self.root.first_child() {
            self.root.remove(&child);
        }
        self.root.append(new_adapter.widget());

        // Set up initial panel mapping and pane
        if let Some(&panel_id) = new_adapter.panel_ids().first() {
            let uuid = Uuid::new_v4();
            self.panel_uuid_map.borrow_mut().insert(panel_id, uuid);
            self.uuid_panel_map.borrow_mut().insert(uuid, panel_id);
            *self.focused_pane_uuid.borrow_mut() = Some(uuid);

            // Create initial legacy pane
            let pane = TerminalPane::new_with_id(uuid);
            self.panes.borrow_mut().push(pane);
        }

        *self.adapter.borrow_mut() = new_adapter;

        self.emit_title_source();
        displayed_sessions
    }

    /// Returns the shared focused pane reference for callbacks
    ///
    /// This returns a clone of the Rc, so callbacks can update the actual
    /// focused pane state in the bridge.
    #[must_use]
    pub fn focused_pane_ref(&self) -> Rc<RefCell<Option<Uuid>>> {
        Rc::clone(&self.focused_pane_uuid)
    }

    /// Updates the focused pane UUID and visual styling
    ///
    /// This should be called by click handlers to update the bridge's focus state.
    /// It also updates the visual focus styling on the adapter's panel widgets.
    ///
    /// Note: This method handles all focus styling updates. Click handlers should
    /// NOT manually add/remove CSS classes - just call this method.
    pub fn set_focused_pane(&self, pane_uuid: Option<Uuid>) {
        *self.focused_pane_uuid.borrow_mut() = pane_uuid;

        // Update the adapter's focus styling (this updates the actual visible widgets)
        if let Some(uuid) = pane_uuid
            && let Some(&panel_id) = self.uuid_panel_map.borrow().get(&uuid)
            && let Err(e) = self.adapter.borrow_mut().set_focus(panel_id)
        {
            tracing::warn!("Failed to set adapter focus: {}", e);
        }
        self.emit_title_source();
    }

    /// Returns the panel widget for a pane UUID
    ///
    /// This returns the actual visible GTK widget from the adapter, not the
    /// legacy `TerminalPane` container. Use this for focus styling updates.
    #[must_use]
    pub fn get_panel_widget(&self, pane_uuid: Uuid) -> Option<gtk4::Box> {
        let panel_id = *self.uuid_panel_map.borrow().get(&pane_uuid)?;
        self.adapter.borrow().get_panel_widget(panel_id)
    }

    /// Returns the container box of the pane currently showing `session_id`.
    ///
    /// This is the `split-panel` box a reconnect banner attaches to for a split
    /// guest (issue #328), which has no `TabPage` of its own — so
    /// [`crate::terminal::TerminalNotebook::session_content_box`] returns `None`
    /// for it and falls back to this. Returns `None` when the session is not
    /// displayed in any pane of this layout.
    #[must_use]
    pub fn pane_container_for_session(&self, session_id: Uuid) -> Option<gtk4::Box> {
        let session = SessionId::from_uuid(session_id);
        let adapter = self.adapter.borrow();
        let panel_id = adapter
            .panel_ids()
            .into_iter()
            .find(|&pid| adapter.get_panel_session(pid) == Some(session))?;
        adapter.get_panel_widget(panel_id)
    }

    /// Gets the panel ID for a given pane UUID.
    ///
    /// This is useful when you need to interact with the adapter using panel IDs
    /// but only have the pane UUID.
    #[must_use]
    pub fn get_panel_id_for_uuid(&self, pane_uuid: Uuid) -> Option<PanelId> {
        self.uuid_panel_map.borrow().get(&pane_uuid).copied()
    }

    /// Sets focus on a panel via the adapter.
    ///
    /// This updates the visual focus styling in the adapter.
    ///
    /// # Errors
    ///
    /// Returns an error if the panel is not found.
    pub fn adapter_set_focus(&self, panel_id: PanelId) -> Result<(), String> {
        self.adapter
            .borrow_mut()
            .set_focus(panel_id)
            .map_err(|e| e.to_string())
    }

    /// Sets up click handlers for ALL panels in the split view.
    ///
    /// This should be called after a split operation to ensure all panels
    /// (both original and new) have click handlers for focus management.
    ///
    /// The click handler:
    /// 1. Updates the bridge's focused pane state
    /// 2. Updates the adapter's visual focus styling
    /// 3. Optionally switches to the tab containing the clicked pane's session
    ///
    /// # Arguments
    ///
    /// * `on_click` - A closure that receives the pane UUID when a panel is clicked.
    ///   The closure should handle tab switching if needed.
    pub fn setup_all_panel_click_handlers<F>(&self, on_click: F)
    where
        F: Fn(Uuid) + Clone + 'static,
    {
        let adapter = self.adapter.borrow();
        let panel_uuid_map = self.panel_uuid_map.borrow();

        for panel_id in adapter.panel_ids() {
            if panel_uuid_map.get(&panel_id).is_some() {
                let uuid_panel_map = Rc::clone(&self.uuid_panel_map);
                let on_click_clone = on_click.clone();

                adapter.setup_panel_click_handler(panel_id, move |clicked_panel_id| {
                    // Find the pane UUID for this panel
                    let pane_uuid = {
                        let map = uuid_panel_map.borrow();
                        // Reverse lookup: find UUID for panel_id
                        map.iter()
                            .find(|&(_, &pid)| pid == clicked_panel_id)
                            .map(|(&uuid, _)| uuid)
                    };

                    if let Some(uuid) = pane_uuid {
                        // Call the user's callback - it handles focus updates via set_focused_pane()
                        on_click_clone(uuid);
                    }
                });
            }
        }
    }

    /// Creates welcome content with full feature showcase
    fn create_welcome_content() -> adw::StatusPage {
        let status_page = adw::StatusPage::new();

        // Use GTK themed icon — same as About dialog. GTK handles
        // HiDPI scaling automatically via librsvg, rendering the SVG
        // at the correct resolution for the display scale factor.
        status_page.set_icon_name(Some("io.github.totoshko88.RustConn"));

        status_page.set_title("RustConn");
        status_page.set_description(Some(&i18n("Manage remote connections easily")));

        // Create content box for additional elements
        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_halign(gtk4::Align::Fill);
        content.set_hexpand(true);
        content.set_margin_top(6);
        content.set_margin_bottom(12);
        content.set_margin_start(24);
        content.set_margin_end(24);

        // Quick actions in a FlowBox so the three pills reflow to fewer rows as
        // the window narrows instead of a fixed horizontal row pinning the
        // welcome (and therefore the whole window) to their combined width
        // (#204). A flow box reports a single-button minimum width, letting the
        // window shrink down to what the header bar needs.
        //
        // Homogeneous: GTK 4.14 (Ubuntu 24.04) under-measures
        // a non-homogeneous FlowBox that is centred, so the pills wrapped one per
        // line into a height measured for one line and spilled over the Features
        // and Keyboard Shortcuts columns below. Equal-width pills measure the
        // same on every GTK version.
        let actions = gtk4::FlowBox::builder()
            .max_children_per_line(3)
            .min_children_per_line(1)
            .selection_mode(gtk4::SelectionMode::None)
            .homogeneous(true)
            .column_spacing(12)
            .row_spacing(12)
            .halign(gtk4::Align::Center)
            .build();

        let new_conn_btn = gtk4::Button::builder()
            .label(i18n("New Connection"))
            .css_classes(["suggested-action", "pill"])
            .action_name("win.new-connection")
            .build();
        actions.insert(&new_conn_btn, -1);

        let quick_btn = gtk4::Button::builder()
            .label(i18n("Quick Connect"))
            .css_classes(["pill"])
            .action_name("win.quick-connect")
            .build();
        actions.insert(&quick_btn, -1);

        let import_btn = gtk4::Button::builder()
            .label(i18n("Import"))
            .css_classes(["pill"])
            .action_name("win.import")
            .build();
        actions.insert(&import_btn, -1);

        crate::dialogs::widgets::make_flow_box_layout_only(&actions);
        content.append(&actions);

        // Feature / shortcut / extras groups in a GtkFlowBox: three columns when
        // wide, reflowing to two then one as the window narrows, scrolling
        // vertically inside AdwStatusPage's own scrolled window (#204). FlowBox
        // reports a one-column minimum width, so it never pins the window open
        // (unlike a fixed horizontal row), and it has no "child must fit"
        // constraint (unlike AdwBreakpointBin). Shortcut combos are pinned to one
        // line (see build_welcome_shortcuts_column) so nothing wraps by character.
        let columns = gtk4::FlowBox::builder()
            .max_children_per_line(3)
            .min_children_per_line(1)
            .selection_mode(gtk4::SelectionMode::None)
            .homogeneous(true)
            .column_spacing(18)
            .row_spacing(18)
            .margin_top(24)
            .hexpand(true)
            .halign(gtk4::Align::Fill)
            .build();
        columns.insert(&Self::build_welcome_features_column(), -1);
        columns.insert(&Self::build_welcome_shortcuts_column(), -1);
        columns.insert(&Self::build_welcome_extras_column(), -1);
        crate::dialogs::widgets::make_flow_box_layout_only(&columns);
        content.append(&columns);

        // Hint at the bottom. Wrap it: a non-wrapping GtkLabel reports its full
        // text width as the minimum, and this sentence is locale-dependent
        // (some translations run longer than the English original), so it would
        // otherwise pin the welcome — and therefore the window's measured
        // minimum width — wider in verbose locales, the same class of bug as the
        // sidebar labels in #204. Wrapping drops the minimum to the longest word.
        let hint = gtk4::Label::builder()
            .label(i18n(
                "Double-click a connection in the sidebar to get started",
            ))
            .css_classes(["dim-label"])
            .margin_top(12)
            .wrap(true)
            .justify(gtk4::Justification::Center)
            .halign(gtk4::Align::Center)
            .build();
        content.append(&hint);

        // "Don't show at startup" check button — wired to win.show-welcome-on-startup
        // action (issue #232). The action is a stateful boolean registered by the
        // window; toggling the check flips the persisted setting.
        let dont_show_check = gtk4::CheckButton::builder()
            .label(i18n("Don't show this page at startup"))
            .halign(gtk4::Align::Center)
            .margin_top(12)
            .action_name("win.show-welcome-on-startup")
            .build();
        dont_show_check.add_css_class("dim-label");
        content.append(&dont_show_check);

        status_page.set_child(Some(&content));
        status_page
    }

    /// Builds the Features column for the welcome screen
    fn build_welcome_features_column() -> GtkBox {
        let col = GtkBox::new(Orientation::Vertical, 6);
        col.set_valign(gtk4::Align::Start);
        col.set_hexpand(true);

        let features_group = adw::PreferencesGroup::builder()
            .title(i18n("Features"))
            .build();

        let features: [(&str, String); 9] = [
            (
                "utilities-terminal-symbolic",
                i18n("Embedded SSH, RDP, VNC, SPICE"),
            ),
            ("security-high-symbolic", i18n("Secure credential storage")),
            (
                "power-profile-performance-symbolic",
                i18n("Remote host monitoring"),
            ),
            ("view-refresh-symbolic", i18n("Cloud Sync across devices")),
            ("system-run-symbolic", i18n("Expect automation & tasks")),
            ("folder-symbolic", i18n("Groups, tags, and templates")),
            ("network-workgroup-symbolic", i18n("Zero Trust tunnels")),
            ("edit-paste-symbolic", i18n("Command snippets & clusters")),
            (
                "mail-attachment-symbolic",
                i18n("Drag & drop files to sessions"),
            ),
        ];

        for (icon, description) in &features {
            let row = adw::ActionRow::builder()
                .title(gtk4::glib::markup_escape_text(description))
                .build();
            row.add_prefix(&gtk4::Image::from_icon_name(icon));
            // macOS: reduce row height to match tighter native list spacing.
            #[cfg(target_os = "macos")]
            row.set_height_request(36);
            features_group.add(&row);
        }
        col.append(&features_group);
        col
    }

    /// Builds the Keyboard Shortcuts column for the welcome screen
    fn build_welcome_shortcuts_column() -> GtkBox {
        let col = GtkBox::new(Orientation::Vertical, 6);
        col.set_valign(gtk4::Align::Start);
        col.set_hexpand(true);

        let shortcuts_group = adw::PreferencesGroup::builder()
            .title(i18n("Keyboard Shortcuts"))
            .build();

        // Keys come from the live accelerators. They are read each time the row
        // is shown, not when it is built: the first window, and its welcome, is
        // built before the application registers its accelerators, so reading
        // them here showed no keys at all. Reading on map also picks up a
        // rebinding made in Settings. An action without a key shows no label.
        let shortcuts: [(&str, String); 9] = [
            ("win.new-connection", i18n("New connection")),
            ("win.quick-connect", i18n("Quick Connect")),
            ("win.command-palette", i18n("Command Palette")),
            ("win.local-shell", i18n("Local Shell")),
            ("win.search", i18n("Search")),
            ("win.split-vertical", i18n("Split vertical / horizontal")),
            ("win.toggle-passthrough", i18n("Disable shortcuts")),
            ("win.import", i18n("Import connections")),
            ("win.settings", i18n("Settings")),
        ];

        for (action, description) in &shortcuts {
            let row = adw::ActionRow::builder().title(description).build();
            let label = gtk4::Label::builder()
                // A key combo must never wrap character-by-character (#204);
                // keep it on one line and let the row title take the slack.
                .wrap(false)
                .css_classes(["dim-label", "monospace"])
                .build();
            let show_keys = {
                let action = *action;
                move |label: &gtk4::Label| {
                    let combo = crate::i18n::accel_label(action);
                    let combo = if action == "win.split-vertical" {
                        split_shortcuts(combo, crate::i18n::accel_label("win.split-horizontal"))
                    } else {
                        combo
                    };
                    label.set_label(combo.as_deref().unwrap_or_default());
                    label.set_visible(combo.is_some());
                }
            };
            show_keys(&label);
            // On the row: a hidden label is never mapped, so it would not hear it.
            row.connect_map({
                let label = label.downgrade();
                move |_| {
                    if let Some(label) = label.upgrade() {
                        show_keys(&label);
                    }
                }
            });
            row.add_suffix(&label);
            #[cfg(target_os = "macos")]
            row.set_height_request(36);
            shortcuts_group.add(&row);
        }
        col.append(&shortcuts_group);
        col
    }

    /// Builds the Quick Access & Import column for the welcome screen
    fn build_welcome_extras_column() -> GtkBox {
        let col = GtkBox::new(Orientation::Vertical, 6);
        col.set_valign(gtk4::Align::Start);
        col.set_hexpand(true);

        let quick_group = adw::PreferencesGroup::builder()
            .title(i18n("Quick Access"))
            .build();

        let quick_features: [(&str, String); 4] = [
            ("edit-find-symbolic", i18n("Fuzzy search & command palette")),
            ("starred-symbolic", i18n("Pin favorites to sidebar")),
            ("view-dual-symbolic", i18n("Split view for terminals")),
            (
                "view-grid-symbolic",
                crate::i18n::with_accel(&i18n("Tab Overview grid"), "win.tab-overview"),
            ),
        ];

        for (icon, description) in &quick_features {
            let row = adw::ActionRow::builder()
                .title(gtk4::glib::markup_escape_text(description))
                .build();
            row.add_prefix(&gtk4::Image::from_icon_name(icon));
            #[cfg(target_os = "macos")]
            row.set_height_request(36);
            quick_group.add(&row);
        }
        col.append(&quick_group);

        // Import formats. Four lines so the two groups in this column add up to
        // the same number of rows (4 + 4) as the single nine-row groups in the
        // Features and Shortcuts columns once the second group's header is
        // counted, keeping the three columns close to the same height.
        let formats_group = adw::PreferencesGroup::builder()
            .title(i18n("Import Formats"))
            .margin_top(6)
            .build();

        let formats = [
            "SSH Config / Ansible / RDP / CSV",
            "Remmina / Asbru-CM / MobaXterm / SecureCRT",
            "PuTTY / KiTTY / mRemoteNG / Royal TS / RDM",
            "Libvirt XML / Virt-Viewer",
        ];

        for format in formats {
            let row = adw::ActionRow::builder().title(format).build();
            row.add_prefix(&gtk4::Image::from_icon_name("document-open-symbolic"));
            #[cfg(target_os = "macos")]
            row.set_height_request(36);
            formats_group.add(&row);
        }
        col.append(&formats_group);
        col
    }

    /// Sets up the "Local Shell" callback for empty panel placeholders.
    ///
    /// The adapter knows panels by `PanelId`, while everything above the bridge
    /// works in pane UUIDs, so the translation happens here — the same one
    /// [`Self::setup_select_tab_callback_with_provider`] performs before handing a
    /// panel to the window layer.
    ///
    /// # Arguments
    ///
    /// * `on_shell_requested` - Receives the pane UUID that should hold the new
    ///   local shell session.
    pub fn setup_new_shell_callback<F>(&self, on_shell_requested: F)
    where
        F: Fn(Uuid) + 'static,
    {
        let panel_uuid_map = Rc::clone(&self.panel_uuid_map);
        self.adapter
            .borrow()
            .set_new_shell_callback(move |panel_id| {
                let Some(panel_uuid) = panel_uuid_map.borrow().get(&panel_id).copied() else {
                    tracing::warn!("No UUID found for panel {panel_id}");
                    return;
                };
                on_shell_requested(panel_uuid);
            });
    }

    /// Sets up the callback for a tab bar tab dropped on a panel.
    ///
    /// Receives the pane UUID and the dragged page, like
    /// [`Self::setup_new_shell_callback`] translates the panel.
    pub fn setup_tab_drop_callback<F>(&self, on_tab_dropped: F)
    where
        F: Fn(Uuid, &adw::TabPage) + 'static,
    {
        let panel_uuid_map = Rc::clone(&self.panel_uuid_map);
        self.adapter
            .borrow()
            .set_tab_drop_callback(move |panel_id, page| {
                if let Some(panel_uuid) = panel_uuid_map.borrow().get(&panel_id).copied() {
                    on_tab_dropped(panel_uuid, page);
                }
            });
    }

    /// Sets up the "Select Tab" callback for empty panel placeholders.
    ///
    /// When the user clicks the "Select Tab" button in an empty panel,
    /// this callback shows a popover with available sessions to choose from.
    /// Only sessions NOT already displayed in this split view are shown.
    /// This provides an alternative to drag-and-drop for moving sessions
    /// to split panels.
    ///
    /// # Arguments
    ///
    /// * `on_session_selected` - Callback invoked when a session is selected.
    ///   Receives (panel_uuid, session_id) and should move the session to the panel.
    pub fn setup_select_tab_callback<F>(&self, on_session_selected: F)
    where
        F: Fn(Uuid, Uuid) + Clone + 'static,
    {
        let sessions = Rc::clone(&self.sessions);
        // Use the provider-based version with a closure that reads from internal sessions
        self.setup_select_tab_callback_with_provider(
            move || {
                sessions
                    .borrow()
                    .iter()
                    .map(|(id, session)| (*id, session.name.clone(), session.protocol.clone()))
                    .collect()
            },
            on_session_selected,
            Rc::new(RefCell::new(HashMap::new())), // No global color info available internally
        );
    }

    /// Sets up the "Select Tab" callback with an external session provider.
    ///
    /// This version allows the caller to provide a function that returns all
    /// available sessions (e.g., from `TerminalNotebook`), rather than using
    /// the internal sessions map which may not contain all open tabs.
    ///
    /// # Arguments
    ///
    /// * `session_provider` - Function that returns all available sessions as (id, name, protocol) tuples
    /// * `on_session_selected` - Callback invoked when a session is selected.
    ///   Receives (panel_uuid, session_id) and should move the session to the panel.
    /// * `split_colors` - Global map of session_id → color_index for sessions in any split view
    pub fn setup_select_tab_callback_with_provider<P, F>(
        &self,
        session_provider: P,
        on_session_selected: F,
        split_colors: Rc<RefCell<HashMap<Uuid, usize>>>,
    ) where
        P: Fn() -> Vec<(Uuid, String, String)> + Clone + 'static,
        F: Fn(Uuid, Uuid) + Clone + 'static,
    {
        // Share the actual panel_uuid_map reference instead of cloning
        // This ensures new panels added during splits are visible to the callback
        let panel_uuid_map = Rc::clone(&self.panel_uuid_map);
        let adapter = Rc::clone(&self.adapter);

        self.adapter
            .borrow()
            .set_select_tab_callback(move |panel_id, button| {
                // Get the panel UUID for this panel_id
                let Some(panel_uuid) = panel_uuid_map.borrow().get(&panel_id).copied() else {
                    tracing::warn!("No UUID found for panel {panel_id}");
                    return;
                };

                // Parent the popover to the panel *container*, not to the
                // clicked button, and point it at the button (issue #328). The
                // button lives inside an `Overlay` with `Overflow::Hidden`
                // (create_empty_placeholder clips it so the placeholder cannot
                // force the Paned past 50 %), and a popover parented into that
                // clipped subtree is clipped away — it maps and pops up but
                // paints nothing. In the right pane of a vertical split the
                // clip is on the width, which is exactly what the popover needs,
                // so it vanished there while the bottom pane of a horizontal
                // split (clipped on height, full width) still showed it. The
                // panel container is the unclipped `split-panel` box that the
                // working context menu already parents to; use the same target.
                let popover_parent = adapter
                    .borrow()
                    .get_panel_widget(panel_id)
                    .map(|w| w.upcast::<gtk4::Widget>());
                let Some(popover_parent) = popover_parent else {
                    tracing::warn!("No panel widget for panel {panel_id}; cannot show picker");
                    return;
                };

                // Point the popover at the button's position within the panel
                // container, so the arrow still lands on "Select Tab".
                let pointing_to = button
                    .compute_bounds(&popover_parent)
                    .map(|b| {
                        gtk4::gdk::Rectangle::new(
                            b.x() as i32,
                            b.y() as i32,
                            b.width() as i32,
                            b.height() as i32,
                        )
                    });

                // Tear down any previously open context menu / select popover
                // before building a new one. This is the same shared mechanism
                // the panel context menu uses and is what makes repeated opens
                // reliable — one active popover at a time (issue #87, #328).
                crate::sidebar_ui::close_active_popover();

                tracing::debug!(
                    "select_tab_callback: panel_id={}, panel_uuid={}, parent_mapped={}, has_point={}",
                    panel_id,
                    panel_uuid,
                    popover_parent.is_mapped(),
                    pointing_to.is_some(),
                );

                // Sessions already displayed in THIS split view (via the adapter —
                // more reliable than pane.current_session(), which may be stale).
                let sessions_in_split: std::collections::HashSet<Uuid> = {
                    let adapter_ref = adapter.borrow();
                    adapter_ref
                        .panel_ids()
                        .iter()
                        .filter_map(|&pid| adapter_ref.get_panel_session(pid))
                        .map(|sid| sid.as_uuid())
                        .collect()
                };

                // Get all sessions from the provider
                let all_sessions = session_provider();

                // Offer only sessions not already in ANY split view. A session
                // can live in exactly one pane, so a session shown in another
                // split must not be offered here: picking it would yank it out
                // of its current split and, if its content widget cannot be
                // resolved mid-move, leave it displayed nowhere (it "was
                // offered but never appeared"). `split_colors` is the global
                // session_id → colour map kept in sync with every split
                // placement/clear, so it is the authority on "in some split".
                let sessions_in_any_split: std::collections::HashSet<Uuid> =
                    split_colors.borrow().keys().copied().collect();
                let available_sessions: Vec<(Uuid, String, String)> = all_sessions
                    .into_iter()
                    .filter(|(id, _, _)| {
                        !sessions_in_split.contains(id) && !sessions_in_any_split.contains(id)
                    })
                    .collect();

                if available_sessions.is_empty() {
                    tracing::debug!("No sessions available to select (all already in split view)");
                    // Message that all sessions are already displayed.
                    let popover = gtk4::Popover::new();
                    popover.set_parent(&popover_parent);
                    // Parented to the unclipped panel container, autohide
                    // behaves: the container is not an embedded RDP/web surface,
                    // so it does not repaint and steal the popover's grab.
                    // autohide gives correct click-outside and Escape dismissal
                    // for free (issue #328).
                    popover.set_autohide(true);
                    popover.set_has_arrow(true);
                    if let Some(ref rect) = pointing_to {
                        popover.set_pointing_to(Some(rect));
                    }
                    // Open downward — see the note on the session-list popover
                    // below (issue #328): the right split pane has no room to
                    // the side.
                    popover.set_position(gtk4::PositionType::Bottom);

                    let content = GtkBox::new(Orientation::Vertical, 6);
                    content.set_margin_top(12);
                    content.set_margin_bottom(12);
                    content.set_margin_start(12);
                    content.set_margin_end(12);

                    let label = gtk4::Label::builder()
                        .label(i18n("All tabs are already displayed in this split view"))
                        .css_classes(["dim-label"])
                        .build();
                    content.append(&label);

                    popover.set_child(Some(&content));

                    // Track as the single active popover and clean up on close,
                    // mirroring the panel context menu (issue #87, #328).
                    crate::sidebar_ui::set_active_popover(popover.upcast_ref::<gtk4::Popover>());
                    popover.connect_closed(move |pop| {
                        crate::sidebar_ui::clear_active_popover(pop.upcast_ref::<gtk4::Popover>());
                        if pop.parent().is_some() {
                            pop.unparent();
                        }
                    });
                    popover.popup();
                    return;
                }

                // Create a popover with session list, parented to the panel
                // container (not the clipped button — see the parent note above).
                let popover = gtk4::Popover::new();
                popover.set_parent(&popover_parent);
                // autohide=true — see the note on the empty-state popover above
                // (issue #328): parented to the unclipped panel container (not to
                // an embedded pane that repaints), the grab survives and autohide
                // gives correct click-outside/Escape dismissal.
                popover.set_autohide(true);
                popover.set_has_arrow(true);
                if let Some(ref rect) = pointing_to {
                    popover.set_pointing_to(Some(rect));
                }
                // Open downward, not sideways. In the right pane of a vertical
                // split the button sits against the window's right edge, so a
                // popover opening to the side has nowhere to go and GTK, unable
                // to place it, shows nothing (issue #328). The pane always has
                // room below, and the scroller below caps the size so it fits.
                popover.set_position(gtk4::PositionType::Bottom);

                let content = GtkBox::new(Orientation::Vertical, 6);
                content.set_margin_top(12);
                content.set_margin_bottom(12);
                content.set_margin_start(12);
                content.set_margin_end(12);

                let title = gtk4::Label::builder()
                    .label(i18n("Select a tab to display"))
                    .css_classes(["heading"])
                    .halign(gtk4::Align::Start)
                    .build();
                content.append(&title);

                // Search only once the list is long enough to scroll.
                let show_search = available_sessions.len() > TAB_SEARCH_MIN_TABS;
                let search = gtk4::SearchEntry::builder()
                    .placeholder_text(i18n("Search tabs"))
                    .visible(show_search)
                    .build();
                search.update_property(&[gtk4::accessible::Property::Label(&i18n("Search tabs"))]);
                content.append(&search);

                let list_box = gtk4::ListBox::builder()
                    .selection_mode(gtk4::SelectionMode::None)
                    .css_classes(["boxed-list"])
                    .build();
                // The placeholder only answers a search; without the search
                // entry it can never show, and a short list must not carry its
                // 24 px of margin as a blank strip under the last row.
                if show_search {
                    list_box.set_placeholder(Some(
                        &gtk4::Label::builder()
                            .label(i18n("No matching tabs"))
                            .css_classes(["dim-label"])
                            .margin_top(12)
                            .margin_bottom(12)
                            .build(),
                    ));
                }
                let query = Rc::new(RefCell::new(String::new()));
                {
                    let query = Rc::clone(&query);
                    list_box.set_filter_func(move |row| {
                        row.downcast_ref::<adw::ActionRow>()
                            .is_none_or(|row| tab_title_matches(&row.title(), &query.borrow()))
                    });
                }
                {
                    let query = Rc::clone(&query);
                    let list_box = list_box.clone();
                    search.connect_search_changed(move |entry| {
                        *query.borrow_mut() = entry.text().to_string();
                        list_box.invalidate_filter();
                    });
                }
                {
                    // Enter takes the first tab that still matches.
                    let list_box = list_box.clone();
                    search.connect_activate(move |_| {
                        let mut child = list_box.first_child();
                        while let Some(widget) = child {
                            if widget.is_child_visible()
                                && let Some(row) = widget.downcast_ref::<adw::ActionRow>()
                            {
                                adw::prelude::ActionRowExt::activate(row);
                                return;
                            }
                            child = widget.next_sibling();
                        }
                    });
                }
                {
                    // Escape clears the query first and closes only when empty.
                    let popover_weak = popover.downgrade();
                    search.connect_stop_search(move |entry| {
                        if entry.text().is_empty() {
                            if let Some(pop) = popover_weak.upgrade() {
                                pop.popdown();
                            }
                        } else {
                            entry.set_text("");
                        }
                    });
                }

                for (session_id, session_name, protocol) in available_sessions {
                    let row = adw::ActionRow::builder()
                        .title(&session_name)
                        .use_markup(false)
                        .activatable(true)
                        .build();
                    let icon_name =
                        rustconn_core::protocol::icons::get_protocol_icon_by_name(&protocol);
                    row.add_prefix(&gtk4::Image::from_icon_name(icon_name));
                    // No split-colour badge: every session in some split was
                    // filtered out of `available_sessions` above.

                    let callback = on_session_selected.clone();
                    let popover_weak = popover.downgrade();
                    row.connect_activated(move |_| {
                        callback(panel_uuid, session_id);
                        if let Some(pop) = popover_weak.upgrade() {
                            pop.popdown();
                        }
                    });

                    list_box.append(&row);
                }

                // Cap the list's size and let it scroll. Without a cap the
                // popover is as wide and tall as the full session list, which in
                // a narrow right-hand split pane exceeds the space GTK has to
                // place the popover — so it silently fails to appear. A bounded,
                // scrolling child always fits (issue #328). `propagate_natural_*`
                // keeps a short list exactly as small as its rows.
                let scroller = gtk4::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk4::PolicyType::Never)
                    .vscrollbar_policy(gtk4::PolicyType::Automatic)
                    .propagate_natural_height(true)
                    .propagate_natural_width(true)
                    .max_content_height(360)
                    .min_content_width(240)
                    .max_content_width(360)
                    .child(&list_box)
                    .build();
                content.append(&scroller);
                popover.set_child(Some(&content));

                // Track as the single active popover and clean up on close,
                // mirroring the panel context menu (issue #87, #328). autohide
                // and the per-row popdown() handle dismissal.
                crate::sidebar_ui::set_active_popover(popover.upcast_ref::<gtk4::Popover>());
                popover.connect_closed(move |pop| {
                    crate::sidebar_ui::clear_active_popover(pop.upcast_ref::<gtk4::Popover>());
                    if pop.parent().is_some() {
                        pop.unparent();
                    }
                });

                popover.popup();
                if show_search {
                    search.grab_focus();
                }
            });
    }

    /// Sets up the close panel callback for panel close buttons.
    ///
    /// When the user clicks the close button (X) on a panel, this callback:
    /// 1. Focuses the panel (so `close_pane()` closes the correct one)
    /// 2. Activates the `win.close-pane` action to properly close the panel
    ///
    /// # Arguments
    ///
    /// * `on_focus` - Callback to focus the panel, receives the pane UUID
    pub fn setup_close_panel_callback<F>(&self, on_focus: F)
    where
        F: Fn(Uuid) + Clone + 'static,
    {
        let handler = self.panel_action_handler("close-pane", on_focus);
        self.adapter.borrow().set_close_panel_callback(handler);
    }

    /// Sets up the "Move to Own Tab" callback for panel buttons and menu items.
    ///
    /// Same two steps as [`Self::setup_close_panel_callback`], but activates
    /// `win.pop-pane-to-tab`, which hands the panel's session back to its own
    /// tab with the connection intact instead of terminating it (issue #252).
    ///
    /// # Arguments
    ///
    /// * `on_focus` - Callback to focus the panel, receives the pane UUID
    pub fn setup_pop_panel_callback<F>(&self, on_focus: F)
    where
        F: Fn(Uuid) + Clone + 'static,
    {
        let handler = self.panel_action_handler("pop-pane-to-tab", on_focus);
        self.adapter.borrow().set_pop_panel_callback(handler);
    }

    /// Sets up the "Reconnect" callback for the panel context menu (issue #328).
    ///
    /// Same two steps as [`Self::setup_pop_panel_callback`], but activates
    /// `win.reconnect-pane`, which reconnects the focused pane's session in
    /// place.
    ///
    /// # Arguments
    ///
    /// * `on_focus` - Callback to focus the panel, receives the pane UUID
    pub fn setup_reconnect_panel_callback<F>(&self, on_focus: F)
    where
        F: Fn(Uuid) + Clone + 'static,
    {
        let handler = self.panel_action_handler("reconnect-pane", on_focus);
        self.adapter.borrow().set_reconnect_panel_callback(handler);
    }

    /// Tells the pane menus whether a pane's session owns this split and
    /// whether it has ended, asked each time a menu opens.
    ///
    /// The owner's menu leaves out Move to Own Tab, which on the owner would
    /// collapse the whole split like Remove Split; Reconnect is offered only
    /// while `is_disconnected` holds for the pane's session.
    ///
    /// # Arguments
    ///
    /// * `is_disconnected` - Whether a session has ended and can be reconnected
    pub fn setup_pane_menu_state<F>(&self, is_disconnected: F)
    where
        F: Fn(Uuid) -> bool + 'static,
    {
        let owner = Rc::clone(&self.owner_session);
        self.adapter
            .borrow()
            .set_pane_menu_state_provider(move |session| {
                let session = session.as_uuid();
                PaneMenuState {
                    is_owner: owner.get() == Some(session),
                    is_disconnected: is_disconnected(session),
                    shows_broadcast: false,
                }
            });
    }

    /// Sets up the "Move to New Window" callback for the panel button and menu.
    ///
    /// Same two steps as [`Self::setup_pop_panel_callback`], but activates
    /// `win.detach-pane-to-window`, which removes the focused pane from the
    /// split and lifts its session into its own detached window.
    ///
    /// # Arguments
    ///
    /// * `on_focus` - Callback to focus the panel, receives the pane UUID
    pub fn setup_detach_panel_callback<F>(&self, on_focus: F)
    where
        F: Fn(Uuid) + Clone + 'static,
    {
        let handler = self.panel_action_handler("detach-pane-to-window", on_focus);
        self.adapter.borrow().set_detach_panel_callback(handler);
    }

    /// Builds the "focus this panel, then activate a window action" handler that
    /// every panel button and panel menu item shares.
    ///
    /// The window actions all operate on the *focused* pane, and a click on a
    /// panel button never reaches the panel's own focus gesture (it declines
    /// button clicks so the button can handle them), so focusing here is what
    /// makes the action target the panel the user pointed at.
    fn panel_action_handler<F>(
        &self,
        action_name: &'static str,
        on_focus: F,
    ) -> impl Fn(PanelId) + use<F>
    where
        F: Fn(Uuid) + Clone + 'static,
    {
        let panel_uuid_map = Rc::clone(&self.panel_uuid_map);
        let root = self.root.clone();

        move |panel_id| {
            // Find the pane UUID for this panel
            let pane_uuid = {
                let map = panel_uuid_map.borrow();
                map.get(&panel_id).copied()
            };

            let Some(uuid) = pane_uuid else {
                tracing::warn!("{action_name}: no UUID found for panel {panel_id}");
                return;
            };

            tracing::debug!("{action_name}: focusing panel {panel_id} (uuid={uuid})");

            // Focus the panel first
            on_focus(uuid);

            // Activate the action on the window: it owns the full teardown
            // (color release, UUID maps, widget reparenting, bridge bookkeeping).
            if let Some(window) = root
                .root()
                .and_then(|r| r.downcast::<gtk4::ApplicationWindow>().ok())
            {
                tracing::debug!("{action_name}: activating action");
                gtk4::prelude::ActionGroupExt::activate_action(&window, action_name, None);
            } else {
                tracing::warn!("{action_name}: could not find ApplicationWindow");
            }
        }
    }

    /// Moves a session into a panel, displaying the given content widget.
    ///
    /// This is the uniform placement path used by Select Tab and drag-and-drop:
    /// `content` may be a VTE terminal or an embedded RDP/VNC/SPICE viewer. The
    /// same widget instance is reparented into the panel (never cloned), so a
    /// live protocol connection is preserved. A VTE terminal is stored in the
    /// internal `terminals` map for the broadcast feature; embedded widgets are
    /// not.
    ///
    /// The session's color is set to match the container's color, ensuring
    /// consistent tab coloring for all sessions in this split container.
    ///
    /// # Arguments
    ///
    /// * `panel_uuid` - The UUID of the target panel
    /// * `session_id` - The UUID of the session to move
    /// * `content` - The display widget to place in the panel
    ///
    /// # Returns
    ///
    /// `Ok(color_index)` with the container's color on success, or an error
    /// message on failure.
    pub fn move_session_to_panel(
        &self,
        panel_uuid: Uuid,
        session_id: Uuid,
        content: &gtk4::Widget,
    ) -> Result<usize, String> {
        tracing::debug!(
            "move_session_to_panel: panel_uuid={}, session_id={}",
            panel_uuid,
            session_id
        );

        let panel_id = *self
            .uuid_panel_map
            .borrow()
            .get(&panel_uuid)
            .ok_or_else(|| {
                let available = self
                    .uuid_panel_map
                    .borrow()
                    .keys()
                    .copied()
                    .collect::<Vec<_>>();
                format!(
                    "Panel not found: uuid={}, available uuids={:?}",
                    panel_uuid, available
                )
            })?;

        tracing::debug!(
            "move_session_to_panel: resolved panel_id={} for uuid={}",
            panel_id,
            panel_uuid
        );

        let session = rustconn_core::split::SessionId::from_uuid(session_id);

        // Place session in panel
        self.adapter
            .borrow_mut()
            .place_in_panel(panel_id, session)
            .map_err(|e| e.to_string())?;

        // Keep the internal `terminals` map populated for VTE terminals only —
        // it backs the broadcast feature and legacy focus lookups. Embedded
        // viewers are resolved on demand via the content provider.
        //
        // Note: we do NOT register the session into `self.sessions` here —
        // the source of truth for "what is in this split" is each pane's
        // `current_session` (updated below). Helpers that iterate over the
        // split's contents must use [`Self::active_sessions`] /
        // [`Self::active_session_count`] rather than `session_ids()` /
        // `session_count()`.
        if let Some(terminal) = content.downcast_ref::<Terminal>() {
            self.terminals
                .borrow_mut()
                .insert(session_id, terminal.clone());
        }

        // Detach the widget from any previous parent and display it in the panel
        Self::detach_from_parent(content);
        let placed = self.wrap_content_for_panel(content);
        self.adapter.borrow().set_panel_content(panel_id, &placed);
        content.set_visible(true);

        // Update the panel header with the connection name (issue #277).
        self.update_panel_label(panel_id, session_id);

        // Update pane's current_session for filtering in Select Tab
        {
            let mut panes = self.panes.borrow_mut();
            if let Some(pane) = panes.iter_mut().find(|p| p.id() == panel_uuid) {
                pane.set_current_session(Some(session_id));
            } else {
                tracing::warn!(
                    "move_session_to_panel: pane not found for uuid={}",
                    panel_uuid
                );
            }
        }

        // Use the container's color for consistent tab coloring
        let color_index = self.get_container_color().ok_or_else(|| {
            format!(
                "Container has no color assigned (panel_uuid={})",
                panel_uuid
            )
        })?;
        self.set_session_color(session_id, color_index);

        // Update focused pane UUID
        *self.focused_pane_uuid.borrow_mut() = Some(panel_uuid);

        // Update focus styling in the adapter
        if let Err(e) = self.adapter.borrow_mut().set_focus(panel_id) {
            tracing::warn!("Failed to set focus on panel {}: {}", panel_id, e);
        }

        tracing::debug!(
            "move_session_to_panel: SUCCESS - session {} in panel {} with container color {}",
            session_id,
            panel_id,
            color_index
        );

        self.emit_title_source();
        // The panel holds another session now; its check box must say so.
        self.refresh_broadcast_controls();
        Ok(color_index)
    }

    /// Moves a session to a specific panel, displaying an externally provided
    /// VTE terminal.
    ///
    /// Thin wrapper over [`Self::move_session_to_panel`] kept for call sites
    /// that already hold a `vte4::Terminal` (e.g. the global split view). New
    /// code should prefer the generic [`Self::move_session_to_panel`] with a
    /// content widget resolved via [`Self::content_widget`].
    ///
    /// # Arguments
    ///
    /// * `panel_uuid` - The UUID of the target panel
    /// * `session_id` - The UUID of the session to move
    /// * `terminal` - The VTE terminal widget to display in the panel
    ///
    /// # Returns
    ///
    /// `Ok(color_index)` with the container's color on success, or an error message on failure.
    pub fn move_session_to_panel_with_terminal(
        &self,
        panel_uuid: Uuid,
        session_id: Uuid,
        terminal: &Terminal,
    ) -> Result<usize, String> {
        self.move_session_to_panel(panel_uuid, session_id, terminal.upcast_ref())
    }

    /// Creates welcome content - static version for use by other modules
    /// This provides a unified welcome screen across the application
    #[must_use]
    pub fn create_welcome_content_static() -> adw::StatusPage {
        Self::create_welcome_content()
    }
}

impl Default for SplitViewBridge {
    fn default() -> Self {
        Self::new()
    }
}

/// Tabs in the "Select Tab" list above which a search field is shown.
///
/// About six rows fit before the list scrolls (it is capped at 360 px).
const TAB_SEARCH_MIN_TABS: usize = 6;

/// Whether a tab title matches the search `query`: every whitespace-separated
/// word of the query occurs in the title, ignoring case. An empty query matches
/// everything.
#[must_use]
fn tab_title_matches(title: &str, query: &str) -> bool {
    let title = title.to_lowercase();
    query
        .split_whitespace()
        .all(|word| title.contains(&word.to_lowercase()))
}

/// Decides where a keystroke typed in `source` is mirrored.
///
/// `displayed` is every session shown in the split, `excluded` the sessions the
/// user took out of the broadcast. An excluded pane is out both ways: what is
/// typed in it goes nowhere else, and it is never a target. Typing into the
/// wrong host is the failure this guards against, so the rule lives here, apart
/// from the GTK wiring, where it can be tested.
#[must_use]
fn broadcast_targets(source: Uuid, displayed: &[Uuid], excluded: &HashSet<Uuid>) -> Vec<Uuid> {
    if excluded.contains(&source) {
        return Vec::new();
    }
    displayed
        .iter()
        .copied()
        .filter(|target| *target != source && !excluded.contains(target))
        .collect()
}

fn split_shortcuts(vertical: Option<String>, horizontal: Option<String>) -> Option<String> {
    match (vertical, horizontal) {
        (Some(a), Some(b)) => {
            if let (Some((prefix, _)), Some((other, key))) =
                (a.rsplit_once('+'), b.rsplit_once('+'))
                && prefix == other
                && !key.is_empty()
            {
                return Some(format!("{a}/{key}"));
            }
            Some(format!("{a} / {b}"))
        }
        (a, b) => a.or(b),
    }
}
#[cfg(test)]
mod welcome_tests {
    use super::split_shortcuts;
    #[test]
    fn split_keys_follow_both_bindings() {
        for (a, b, expected) in [
            (
                Some("Ctrl+Shift+S"),
                Some("Ctrl+Shift+H"),
                Some("Ctrl+Shift+S/H"),
            ),
            (Some("Alt+S"), Some("Ctrl+H"), Some("Alt+S / Ctrl+H")),
            (Some("F4"), None, Some("F4")),
            (None, Some("F5"), Some("F5")),
            (None, None, None),
        ] {
            assert_eq!(
                split_shortcuts(a.map(str::to_owned), b.map(str::to_owned)).as_deref(),
                expected
            );
        }
    }
}
#[cfg(test)]
mod broadcast_target_tests {
    use std::collections::HashSet;

    use uuid::Uuid;

    use super::broadcast_targets;

    #[test]
    fn mirrors_to_every_other_pane_when_none_excluded() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let targets = broadcast_targets(a, &[a, b, c], &HashSet::new());
        assert_eq!(targets, vec![b, c]);
    }

    #[test]
    fn excluded_source_sends_nothing() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let excluded = HashSet::from([a]);
        assert!(broadcast_targets(a, &[a, b, c], &excluded).is_empty());
    }

    #[test]
    fn excluded_target_receives_nothing() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let excluded = HashSet::from([b]);
        assert_eq!(broadcast_targets(a, &[a, b, c], &excluded), vec![c]);
        assert_eq!(broadcast_targets(c, &[a, b, c], &excluded), vec![a]);
    }

    #[test]
    fn excluding_the_only_other_pane_leaves_no_target() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let excluded = HashSet::from([b]);
        assert!(broadcast_targets(a, &[a, b], &excluded).is_empty());
        assert!(broadcast_targets(b, &[a, b], &excluded).is_empty());
    }

    #[test]
    fn exclusion_of_a_session_not_shown_changes_nothing() {
        let (a, b, gone) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let excluded = HashSet::from([gone]);
        assert_eq!(broadcast_targets(a, &[a, b], &excluded), vec![b]);
    }

    #[test]
    fn source_is_never_its_own_target() {
        let a = Uuid::new_v4();
        assert!(broadcast_targets(a, &[a], &HashSet::new()).is_empty());
    }
}

#[cfg(test)]
mod broadcast_gating_tests {
    use uuid::Uuid;

    use super::{SplitViewBridge, TerminalPane};

    // The bridge builds real GTK widgets (adapter panes) and `vte4::Terminal`
    // instances, so these tests need a display; skip cleanly when headless,
    // mirroring `terminal::split_eligibility_tests`.
    #[test]
    // GTK can only be initialized from one thread per process; the default
    // multi-threaded test harness makes this unsafe, so this widget-constructing
    // test is opt-in.
    #[ignore = "initialises GTK: needs a display and its own process; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --exact <this test path>`"]
    fn terminal_sessions_excludes_embedded_and_flags_embedded_panel() {
        if gtk4::init().is_err() {
            return;
        }
        let bridge = SplitViewBridge::new();
        let term_id = Uuid::new_v4();
        let embedded_id = Uuid::new_v4();

        // Only the terminal session is registered in the VTE `terminals` map;
        // the embedded session intentionally has no terminal.
        bridge
            .terminals
            .borrow_mut()
            .insert(term_id, vte4::Terminal::new());

        {
            let mut panes = bridge.panes.borrow_mut();
            if let Some(pane) = panes.first_mut() {
                pane.set_current_session(Some(term_id));
            }
            let mut extra = TerminalPane::new_with_id(Uuid::new_v4());
            extra.set_current_session(Some(embedded_id));
            panes.push(extra);
        }

        assert_eq!(bridge.terminal_sessions(), vec![term_id]);
        assert!(bridge.has_embedded_panel());
    }

    #[test]
    // GTK can only be initialized from one thread per process; the default
    // multi-threaded test harness makes this unsafe, so this widget-constructing
    // test is opt-in.
    #[ignore = "initialises GTK: needs a display and its own process; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --exact <this test path>`"]
    fn pure_terminal_split_has_no_embedded_panel() {
        if gtk4::init().is_err() {
            return;
        }
        let bridge = SplitViewBridge::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        bridge
            .terminals
            .borrow_mut()
            .insert(a, vte4::Terminal::new());
        bridge
            .terminals
            .borrow_mut()
            .insert(b, vte4::Terminal::new());

        {
            let mut panes = bridge.panes.borrow_mut();
            if let Some(pane) = panes.first_mut() {
                pane.set_current_session(Some(a));
            }
            let mut extra = TerminalPane::new_with_id(Uuid::new_v4());
            extra.set_current_session(Some(b));
            panes.push(extra);
        }

        let mut sessions = bridge.terminal_sessions();
        sessions.sort();
        let mut expected = vec![a, b];
        expected.sort();
        assert_eq!(sessions, expected);
        assert!(!bridge.has_embedded_panel());
    }

    #[test]
    // GTK can only be initialized from one thread per process; the default
    // multi-threaded test harness makes this unsafe, so this widget-constructing
    // test is opt-in.
    #[ignore = "initialises GTK: needs a display and its own process; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --exact <this test path>`"]
    fn reset_after_split_restores_a_clean_single_panel_model() {
        // Regression for the #374 follow-up dead-pane bug: a split that is torn
        // down and whose bridge is later reused must not keep stale panels.
        // reset() is what a reused bridge relies on to come back to a single
        // clean panel; this pins that it drops the extra pane and reports the
        // sessions that were displayed.
        if gtk4::init().is_err() {
            return;
        }
        let bridge = SplitViewBridge::new();
        assert!(bridge.is_single_panel(), "a fresh bridge is single-panel");

        let a = Uuid::new_v4();
        bridge
            .terminals
            .borrow_mut()
            .insert(a, vte4::Terminal::new());
        {
            let mut panes = bridge.panes.borrow_mut();
            if let Some(pane) = panes.first_mut() {
                pane.set_current_session(Some(a));
            }
        }
        // Grow the layout, as a real split does.
        assert!(
            bridge
                .split(crate::split_view::SplitDirection::Vertical)
                .is_some()
        );
        assert!(
            !bridge.is_single_panel(),
            "after a split the bridge is no longer single-panel"
        );

        // Teardown path relies on reset() to clear the stale layout.
        let _displayed = bridge.reset();
        assert!(
            bridge.is_single_panel(),
            "reset() must restore a clean single-panel model so a reused bridge \
             carries no stale panels"
        );
        assert_eq!(
            bridge.pane_count(),
            1,
            "reset() leaves exactly one pane behind"
        );
    }
}

#[cfg(test)]
mod generated_icon_contrast_tests {
    use super::*;

    fn relative_luminance(colour: (u8, u8, u8)) -> f64 {
        let channels = [
            f64::from(colour.0) / 255.0,
            f64::from(colour.1) / 255.0,
            f64::from(colour.2) / 255.0,
        ];
        let linear: Vec<f64> = channels
            .iter()
            .map(|v| {
                if *v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            })
            .collect();
        0.2126_f64.mul_add(
            linear[0],
            0.7152_f64.mul_add(linear[1], 0.0722_f64 * linear[2]),
        )
    }

    fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// The rule on `SPLIT_COLOR_VALUES`: generated tab markers need at least
    /// 3:1 contrast against white and `#222226`, so they read on selected and
    /// unselected tabs in both themes. The View Only eye obeys it too.
    #[test]
    fn generated_marker_colors_hold_three_to_one_on_both_tab_backgrounds() {
        const WHITE: (u8, u8, u8) = (0xff, 0xff, 0xff);
        const DARK: (u8, u8, u8) = (0x22, 0x22, 0x26);
        for (index, colour) in SPLIT_COLOR_VALUES.iter().enumerate() {
            let on_white = contrast(*colour, WHITE);
            let on_dark = contrast(*colour, DARK);
            assert!(
                on_white >= 3.0 && on_dark >= 3.0,
                "split colour {index} {colour:?}: {on_white:.2} on white, {on_dark:.2} on dark"
            );
        }
        let eye = VIEW_ONLY_EYE_COLOR;
        let on_white = contrast(eye, WHITE);
        let on_dark = contrast(eye, DARK);
        assert!(
            on_white >= 3.0 && on_dark >= 3.0,
            "the View Only eye {eye:?}: {on_white:.2} on white, {on_dark:.2} on dark"
        );
        let mark = DISCONNECTED_MARK_COLOR;
        let on_white = contrast(mark, WHITE);
        let on_dark = contrast(mark, DARK);
        assert!(
            on_white >= 3.0 && on_dark >= 3.0,
            "the disconnected mark {mark:?}: {on_white:.2} on white, {on_dark:.2} on dark"
        );
        // The white cross must read on the red disc.
        let cross = contrast(WHITE, mark);
        assert!(cross >= 3.0, "the cross on the disc: {cross:.2}");
    }
}

#[cfg(test)]
mod tab_title_match_tests {
    use super::tab_title_matches;

    #[test]
    fn an_empty_query_matches_every_title() {
        assert!(tab_title_matches("aws-linux-mosh", ""));
        assert!(tab_title_matches("aws-linux-mosh", "   "));
    }

    #[test]
    fn matching_ignores_case_and_needs_every_word() {
        assert!(tab_title_matches("mc: aws-linux-sftp", "SFTP"));
        assert!(tab_title_matches("aws-linux-vnc-embedded", "vnc aws"));
        assert!(!tab_title_matches("aws-linux-vnc-embedded", "vnc rdp"));
    }

    #[test]
    fn a_title_without_the_text_does_not_match() {
        assert!(!tab_title_matches("aws-linux-mosh", "k8s"));
    }
}
