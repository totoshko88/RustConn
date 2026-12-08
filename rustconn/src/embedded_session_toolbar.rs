//! The floating session toolbar shared by the embedded RDP and VNC viewers.
//!
//! Both viewers used to build their own bar: VNC with text buttons and no
//! overflow menu, RDP with a mix of icons, text and two "more" buttons, each in
//! its own order. [`SessionToolbar`] is the one bar both use now:
//!
//! - icon-only, flat buttons from the Adwaita symbolic set, each with a tooltip
//!   and an accessible label, in the same order for the actions both protocols
//!   have ([`SessionProtocol::bar_actions`]);
//! - **View Only** as a toggle whose state is the pressed look of the button and
//!   the eye icon, not a colour, so no `.accent` anywhere on the bar;
//! - the rare actions (Ctrl+Alt+Del, Autotype, Scripts, Windows admin tools) in
//!   one **More actions** menu at the end of the bar;
//! - placed on the side the operator chose for the reveal handle (Settings ▸
//!   Interface ▸ *Session toolbar position*, top centre by default), so by
//!   default it stays clear of the remote window's corner controls;
//! - never wider than the viewer: once the bar stops fitting, the bar actions
//!   fold into the same More menu in [`SessionProtocol::collapse_order`], decided
//!   by the pure [`collapsed_count`].
//!
//! The viewers keep wiring the buttons themselves (clipboard, Ctrl+Alt+Del,
//! View Only, …): this module builds and lays out the widgets and turns a menu
//! item into a click on the button it stands for, so every existing handler —
//! and the `input_allowed` gate inside it — stays the single place an action
//! is carried out. Reveal and auto-hide stay with
//! [`ToolbarAutoHide`](crate::embedded_toolbar_overflow::ToolbarAutoHide).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, DrawingArea, Label, MenuButton, Orientation, Revealer, ToggleButton,
    Widget, gio,
};

use crate::i18n::i18n;

/// Width above the fitting width required before a folded action comes back.
///
/// Two thresholds stop an action flapping between the bar and the menu while a
/// resize drag settles right on the breakpoint (same value as the Web viewer's
/// overflow in `embedded_toolbar_overflow`).
const HYSTERESIS_PX: i32 = 48;

/// Space between the bar's children (GNOME HIG toolbar spacing).
const BAR_SPACING_PX: i32 = 6;

/// Margin around the bar inside its revealer.
const BAR_MARGIN_PX: i32 = 6;

/// Name of the action group the More menu's own items live in.
const ACTION_GROUP: &str = "session-toolbar";

/// The protocol a [`SessionToolbar`] serves; it decides which actions exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionProtocol {
    Rdp,
    Vnc,
}

/// An action shown as a button on the bar itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarAction {
    Copy,
    Paste,
    SaveFiles,
    FitResolution,
    ActualSize,
    ViewOnly,
}

/// An action that always lives in the More menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuAction {
    CtrlAltDel,
    TypeClipboard,
    TypeText,
    Scripts,
    WindowsAdminTools,
}

impl SessionProtocol {
    /// The bar's buttons, left to right. The More button follows them.
    pub(crate) const fn bar_actions(self) -> &'static [BarAction] {
        match self {
            Self::Rdp => &[
                BarAction::Copy,
                BarAction::Paste,
                BarAction::SaveFiles,
                BarAction::FitResolution,
                BarAction::ActualSize,
                BarAction::ViewOnly,
            ],
            Self::Vnc => &[
                BarAction::Copy,
                BarAction::Paste,
                BarAction::ActualSize,
                BarAction::ViewOnly,
            ],
        }
    }

    /// The bar actions that fold into the More menu on a narrow viewer, the
    /// first to fold first. View Only, Actual Size and More are never folded:
    /// both toggles are states the operator must see at a glance.
    pub(crate) const fn collapse_order(self) -> &'static [BarAction] {
        match self {
            Self::Rdp => &[
                BarAction::FitResolution,
                BarAction::SaveFiles,
                BarAction::Paste,
                BarAction::Copy,
            ],
            Self::Vnc => &[BarAction::Paste, BarAction::Copy],
        }
    }

    /// The fixed part of the More menu, in menu order.
    pub(crate) const fn menu_actions(self) -> &'static [MenuAction] {
        match self {
            Self::Rdp => &[
                MenuAction::CtrlAltDel,
                MenuAction::TypeClipboard,
                MenuAction::TypeText,
                MenuAction::Scripts,
                MenuAction::WindowsAdminTools,
            ],
            Self::Vnc => &[MenuAction::CtrlAltDel],
        }
    }
}

impl BarAction {
    /// Whether the action sends the operator's input to the remote session,
    /// and so is insensitive while View Only is on. Copy and Save Files only
    /// bring data from the remote side, and Fit Resolution changes the size of
    /// the session, not what happens in it.
    pub(crate) const fn blocked_by_view_only(self) -> bool {
        matches!(self, Self::Paste)
    }

    /// Name of the `session-toolbar` action that stands in for the button in
    /// the More menu once the button is folded. `None` for View Only and Actual
    /// Size, which are never folded.
    const fn action_name(self) -> Option<&'static str> {
        match self {
            Self::Copy => Some("copy"),
            Self::Paste => Some("paste"),
            Self::SaveFiles => Some("save-files"),
            Self::FitResolution => Some("fit-resolution"),
            Self::ActualSize | Self::ViewOnly => None,
        }
    }
}

/// How many entries of a collapse order to fold into the More menu.
///
/// `widths_px` are the natural widths of the collapsible buttons in collapse
/// order, `0` for a hidden one (it takes no space and gets no menu item).
/// `fixed_px` is what the bar needs with all of them folded, its margins
/// included; `spacing_px` is the bar's spacing. Folding the first `k` entries
/// leaves a bar of `fixed_px + Σ_{i≥k, w_i>0} (w_i + spacing_px)`, and the answer
/// is the smallest `k` whose bar fits into `available_px`. Bringing an action
/// back (a `k` below `previous`) needs [`HYSTERESIS_PX`] more, so a width right
/// on a breakpoint does not move buttons back and forth. When nothing fits,
/// everything folds.
pub(crate) fn collapsed_count(
    available_px: i32,
    fixed_px: i32,
    spacing_px: i32,
    widths_px: &[i32],
    previous: usize,
) -> usize {
    let kept_px = |folded: usize| -> i32 {
        widths_px
            .iter()
            .skip(folded)
            .filter(|width| **width > 0)
            .map(|width| width + spacing_px)
            .sum()
    };
    (0..=widths_px.len())
        .find(|&folded| {
            let margin = if folded < previous { HYSTERESIS_PX } else { 0 };
            fixed_px + kept_px(folded) + margin <= available_px
        })
        .unwrap_or(widths_px.len())
}

/// A tooltip naming why an action is unavailable, on a line of its own.
///
/// Both lines are whole translated sentences; nothing is composed from
/// fragments, so every locale reads them in its own word order.
pub(crate) fn tooltip_with_reason(base: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("{base}\n{reason}"),
        None => base.to_owned(),
    }
}

/// The RDP-only bar buttons, handed back by [`SessionToolbar::rdp`] so the RDP
/// viewer can wire them.
pub(crate) struct RdpBarButtons {
    pub(crate) fit_resolution: Button,
    #[cfg(feature = "rdp-embedded")]
    pub(crate) save_files: Button,
}

/// The floating session toolbar of one embedded RDP or VNC viewer.
///
/// Build it with [`rdp`](Self::rdp) or [`vnc`](Self::vnc), put
/// [`revealer`](Self::revealer) on the viewer's overlay, then call
/// [`attach_width_source`](Self::attach_width_source).
pub(crate) struct SessionToolbar {
    protocol: SessionProtocol,
    revealer: Revealer,
    bar: GtkBox,
    /// Unrooted box holding the folded buttons, so they keep their handlers
    /// and their visibility (which the viewers drive) while off the bar.
    parking: GtkBox,
    status_label: Label,
    copy_button: Button,
    paste_button: Button,
    save_files_button: Button,
    fit_resolution_button: Button,
    actual_size_button: ToggleButton,
    view_only_button: ToggleButton,
    more_button: MenuButton,
    /// Never on the bar: the More menu's "Send Ctrl+Alt+Del" clicks it, so the
    /// viewers' existing Ctrl+Alt+Del handler stays the one that sends it.
    ctrl_alt_del_button: Button,
    /// The More menu's own actions. The bar owns the group through
    /// `insert_action_group`; this handle only lets the tests reach it.
    #[cfg(test)]
    actions: gio::SimpleActionGroup,
    /// First section of the More menu: the bar actions that are folded.
    collapsed_section: gio::Menu,
    /// The items `collapsed_section` holds, to rebuild it only on a change.
    collapsed_items: RefCell<Vec<(String, &'static str)>>,
    /// RDP section holding the Scripts and Windows Admin Tools submenus.
    windows_section: gio::Menu,
    scripts_menu: gio::Menu,
    admin_menu: gio::Menu,
    /// Action groups whose every action is the operator's input, by the name
    /// they are inserted under; disabled while View Only is on.
    /// Each group keeps the enabled state its actions had before View Only,
    /// so leaving it restores exactly that (empty while View Only is off).
    input_groups: RefCell<Vec<InputGroup>>,
    view_only: Cell<bool>,
    /// Whether the session is connected; Send Ctrl+Alt+Del needs both this
    /// and View Only off. False until the viewer reports `Connected`, so the
    /// action stays off while the session is still connecting.
    connected: Cell<bool>,
    collapsed: Cell<usize>,
    last_width: Cell<i32>,
}

impl SessionToolbar {
    /// The RDP toolbar, with the RDP-only buttons for the viewer to wire.
    pub(crate) fn rdp() -> (Rc<Self>, RdpBarButtons) {
        let toolbar = Self::build(SessionProtocol::Rdp);
        let buttons = RdpBarButtons {
            fit_resolution: toolbar.fit_resolution_button.clone(),
            #[cfg(feature = "rdp-embedded")]
            save_files: toolbar.save_files_button.clone(),
        };
        (toolbar, buttons)
    }

    /// The VNC toolbar.
    pub(crate) fn vnc() -> Rc<Self> {
        Self::build(SessionProtocol::Vnc)
    }

    fn build(protocol: SessionProtocol) -> Rc<Self> {
        let bar = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(BAR_SPACING_PX)
            .accessible_role(gtk4::AccessibleRole::Toolbar)
            .build();
        bar.add_css_class("embedded-toolbar");
        // The background goes on the bar, not the revealer, so nothing stays
        // painted while the bar is hidden.
        bar.add_css_class("rdp-toolbar-overlay");
        bar.set_margin_start(BAR_MARGIN_PX);
        bar.set_margin_end(BAR_MARGIN_PX);
        bar.set_margin_top(BAR_MARGIN_PX);
        bar.set_margin_bottom(BAR_MARGIN_PX);

        // Reconnect and clipboard feedback (hidden by default). It ellipsizes
        // rather than pushing the bar past the viewer's edge.
        let status_label = Label::new(None);
        status_label.set_visible(false);
        // A status role is a polite live region: a screen reader speaks the
        // text when it changes, as it does for the playback status label.
        status_label.set_accessible_role(gtk4::AccessibleRole::Status);
        status_label.set_margin_start(6);
        status_label.set_margin_end(6);
        status_label.add_css_class("dim-label");
        status_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        // Insensitive until the remote side has sent clipboard data; the
        // viewers switch the tooltip to the plain one when it arrives.
        let copy_button = icon_button(
            "edit-copy-symbolic",
            &i18n("Copy remote clipboard to local (waiting for remote data…)"),
            &i18n("Copy"),
        );
        copy_button.set_sensitive(false);

        let paste_button = icon_button(
            "edit-paste-symbolic",
            &i18n("Paste from local clipboard to remote session"),
            &i18n("Paste"),
        );

        // A transient action carrying a count ("Save 3 Files"), shown only
        // while files wait, so it keeps its text label.
        let save_files_button = Button::with_label(&i18n("Save Files"));
        save_files_button.add_css_class("flat");
        save_files_button.set_tooltip_text(Some(&i18n("Save files from remote clipboard")));
        save_files_button.set_visible(false);

        // Re-requests the RDP resolution to match the window, for servers
        // without dynamic resolution where the session did not fill it.
        let fit_resolution_button = icon_button(
            "video-display-symbolic",
            &i18n("Fit resolution to window"),
            &i18n("Fit resolution to window"),
        );

        // Fit and 1:1 for the frame; never folded, like View Only.
        let actual_size_button = actual_size_toggle();

        // The eye is the one the tab and the split-pane header show for View
        // Only; the state is the button's pressed look (and the pressed state
        // a screen reader announces), never a colour alone.
        let view_only_button = ToggleButton::new();
        view_only_button.set_icon_name("view-reveal-symbolic");
        view_only_button.add_css_class("flat");
        view_only_button.set_tooltip_text(Some(&i18n(
            "Observe only: block all input to the remote session",
        )));
        view_only_button.update_property(&[gtk4::accessible::Property::Label(&i18n("View Only"))]);

        let menu = gio::Menu::new();
        let collapsed_section = gio::Menu::new();
        menu.append_section(None, &collapsed_section);
        let send_section = gio::Menu::new();
        let autotype_section = gio::Menu::new();
        for action in protocol.menu_actions() {
            match action {
                MenuAction::CtrlAltDel => send_section.append(
                    Some(&i18n("Send Ctrl+Alt+Del")),
                    Some(&format!("{ACTION_GROUP}.ctrl-alt-del")),
                ),
                MenuAction::TypeClipboard => autotype_section.append(
                    Some(&i18n("Type Clipboard")),
                    Some("rdp-autotype.type-clipboard"),
                ),
                MenuAction::TypeText => {
                    autotype_section
                        .append(Some(&i18n("Type Text…")), Some("rdp-autotype.type-text"));
                }
                // Filled by set_windows_tools_visible.
                MenuAction::Scripts | MenuAction::WindowsAdminTools => {}
            }
        }
        menu.append_section(None, &send_section);
        if autotype_section.n_items() > 0 {
            menu.append_section(Some(&i18n("Autotype")), &autotype_section);
        }
        let windows_section = gio::Menu::new();
        menu.append_section(None, &windows_section);

        let more_button = MenuButton::new();
        more_button.set_icon_name("view-more-symbolic");
        more_button.add_css_class("flat");
        more_button.set_tooltip_text(Some(&i18n("More actions")));
        more_button.update_property(&[gtk4::accessible::Property::Label(&i18n("More actions"))]);
        more_button.set_menu_model(Some(&menu));

        let ctrl_alt_del_button = Button::new();

        let actions = gio::SimpleActionGroup::new();
        add_click_action(&actions, "copy", &copy_button);
        add_click_action(&actions, "paste", &paste_button);
        add_click_action(&actions, "ctrl-alt-del", &ctrl_alt_del_button);
        if protocol == SessionProtocol::Rdp {
            add_click_action(&actions, "save-files", &save_files_button);
            add_click_action(&actions, "fit-resolution", &fit_resolution_button);
        }
        // On the bar, an ancestor of the More button and so of its menu.
        bar.insert_action_group(ACTION_GROUP, Some(&actions));

        // The revealer floats over the drawing area in an overlay, so the bar
        // takes no height from the session (issue #259). Crossfade, not a
        // slide: a slide re-clips the overlay on every frame and redraws the
        // whole framebuffer underneath.
        let revealer = Revealer::new();
        revealer.set_transition_type(gtk4::RevealerTransitionType::Crossfade);
        revealer.set_transition_duration(150);
        revealer.set_reveal_child(false);
        // Untargetable while hidden, or it would swallow input meant for the
        // remote desktop; ToolbarAutoHide flips it with the reveal state.
        revealer.set_can_target(false);
        revealer.set_valign(gtk4::Align::Start);
        revealer.set_hexpand(true);
        // The revealer and the bar hug the buttons, never the full width:
        // while shown the revealer takes every click in its allocation that
        // misses a button, and a full-width one kept the clicks beside the
        // buttons from the remote desktop (PR #488). They sit on the side the
        // reveal handle does, top centre by default, away from the remote
        // window's minimise/maximise/close in its top corners.
        let halign = crate::embedded_toolbar_overflow::toolbar_halign(
            crate::app::session_toolbar_handle_position(),
        );
        revealer.set_halign(halign);
        bar.set_halign(halign);
        revealer.set_child(Some(&bar));

        let toolbar = Rc::new(Self {
            protocol,
            revealer,
            bar,
            parking: GtkBox::new(Orientation::Horizontal, 0),
            status_label,
            copy_button,
            paste_button,
            save_files_button,
            fit_resolution_button,
            actual_size_button,
            view_only_button,
            more_button,
            ctrl_alt_del_button,
            #[cfg(test)]
            actions,
            collapsed_section,
            collapsed_items: RefCell::new(Vec::new()),
            windows_section,
            scripts_menu: gio::Menu::new(),
            admin_menu: gio::Menu::new(),
            input_groups: RefCell::new(Vec::new()),
            view_only: Cell::new(false),
            connected: Cell::new(false),
            collapsed: Cell::new(0),
            last_width: Cell::new(0),
        });

        toolbar.bar.append(&toolbar.status_label);
        for action in protocol.bar_actions() {
            toolbar.bar.append(&toolbar.bar_widget(*action));
        }
        toolbar.bar.append(&toolbar.more_button);
        toolbar.set_windows_tools_visible(true);
        // Starts disconnected: the button is sensitive until told otherwise,
        // and a viewer only calls set_connected when the state changes.
        toolbar.update_ctrl_alt_del();
        toolbar
    }

    /// The revealer to add to the viewer's overlay.
    pub(crate) fn revealer(&self) -> &Revealer {
        &self.revealer
    }

    /// The bar inside the revealer.
    pub(crate) fn bar(&self) -> &GtkBox {
        &self.bar
    }

    pub(crate) fn status_label(&self) -> &Label {
        &self.status_label
    }

    pub(crate) fn copy_button(&self) -> &Button {
        &self.copy_button
    }

    pub(crate) fn paste_button(&self) -> &Button {
        &self.paste_button
    }

    pub(crate) fn actual_size_button(&self) -> &ToggleButton {
        &self.actual_size_button
    }

    /// Fit Resolution asks the server for a size; at Actual Size the window
    /// does not set the size, so the button is off and says why.
    pub(crate) fn set_actual_size_active(&self, actual_size: bool) {
        self.fit_resolution_button.set_sensitive(!actual_size);
        let base = i18n("Fit resolution to window");
        let reason = i18n("Unavailable at actual size");
        self.fit_resolution_button
            .set_tooltip_text(Some(&tooltip_with_reason(
                &base,
                actual_size.then_some(reason.as_str()),
            )));
    }

    pub(crate) fn view_only_button(&self) -> &ToggleButton {
        &self.view_only_button
    }

    /// The button the More menu's "Send Ctrl+Alt+Del" clicks; wire its
    /// `clicked` signal. It is never shown.
    pub(crate) fn ctrl_alt_del_button(&self) -> &Button {
        &self.ctrl_alt_del_button
    }

    /// The RDP Scripts submenu, for the viewer to fill.
    pub(crate) fn scripts_menu(&self) -> &gio::Menu {
        &self.scripts_menu
    }

    /// The RDP Windows Admin Tools submenu, for the viewer to fill.
    pub(crate) fn admin_menu(&self) -> &gio::Menu {
        &self.admin_menu
    }

    /// Folds and unfolds the bar actions as the viewer's width changes, and
    /// whenever a button or the status message appears, disappears or changes
    /// its text — each of those changes the width the bar needs.
    ///
    /// `drawing_area` fills the viewer, so its width is the most the bar can
    /// take.
    pub(crate) fn attach_width_source(self: &Rc<Self>, drawing_area: &DrawingArea) {
        let weak = Rc::downgrade(self);
        drawing_area.connect_resize(move |_, width, _| {
            if let Some(toolbar) = weak.upgrade() {
                toolbar.relayout_for(width);
            }
        });

        // The `.compact` class resizes the buttons, so the bar needs another
        // layout pass although the viewer kept its width.
        let weak = Rc::downgrade(self);
        crate::embedded_toolbar_overflow::watch_compact_class(&self.bar, move || {
            if let Some(toolbar) = weak.upgrade() {
                toolbar.relayout();
            }
        });

        let mut watched: Vec<(Widget, &str)> = self
            .protocol
            .collapse_order()
            .iter()
            .map(|action| (self.bar_widget(*action), "visible"))
            .collect();
        watched.push((self.status_label.clone().upcast(), "visible"));
        watched.push((self.status_label.clone().upcast(), "label"));
        if self.protocol == SessionProtocol::Rdp {
            watched.push((self.save_files_button.clone().upcast(), "label"));
        }
        for (widget, property) in watched {
            let weak = Rc::downgrade(self);
            widget.connect_notify_local(Some(property), move |_, _| {
                if let Some(toolbar) = weak.upgrade() {
                    toolbar.relayout();
                }
            });
        }
    }

    /// Mirrors the View Only mode on the bar and in the More menu: the
    /// actions that send input go insensitive, and Paste says why.
    ///
    /// Presentation only. Every handler still checks `input_allowed` itself,
    /// so an action reached some other way stays inert while View Only is on.
    pub(crate) fn set_view_only(&self, active: bool) {
        self.view_only.set(active);
        let reason = active.then(|| i18n("Unavailable while View Only is on"));
        for action in self.protocol.bar_actions() {
            if !action.blocked_by_view_only() {
                continue;
            }
            if *action == BarAction::Paste {
                self.paste_button
                    .set_tooltip_text(Some(&tooltip_with_reason(
                        &i18n("Paste from local clipboard to remote session"),
                        reason.as_deref(),
                    )));
            }
            self.bar_widget(*action).set_sensitive(!active);
        }
        self.update_ctrl_alt_del();
        for entry in self.input_groups.borrow_mut().iter_mut() {
            if active {
                entry.disable();
            } else {
                entry.restore();
            }
        }
    }

    /// Mirrors the connection state: Send Ctrl+Alt+Del is insensitive until
    /// the session is connected, and again once it is disconnected.
    ///
    /// Presentation only, like [`set_view_only`](Self::set_view_only).
    pub(crate) fn set_connected(&self, connected: bool) {
        self.connected.set(connected);
        self.update_ctrl_alt_del();
    }

    fn update_ctrl_alt_del(&self) {
        self.ctrl_alt_del_button
            .set_sensitive(self.connected.get() && !self.view_only.get());
    }

    /// Registers an action group the More menu reaches whose actions are all
    /// the operator's input, so View Only disables them. A group registered
    /// again under the same `key` (RDP rebuilds its user-script group with the
    /// Scripts menu) replaces the old one. The current mode applies at once.
    pub(crate) fn track_input_actions(&self, key: &'static str, group: &gio::SimpleActionGroup) {
        let mut entry = InputGroup {
            key,
            group: group.clone(),
            saved: HashMap::new(),
        };
        if self.view_only.get() {
            entry.disable();
        }
        let mut groups = self.input_groups.borrow_mut();
        groups.retain(|existing| existing.key != key);
        groups.push(entry);
    }

    /// Shows or hides the RDP Scripts and Windows Admin Tools submenus, which
    /// do nothing on a Linux server (issue #366).
    pub(crate) fn set_windows_tools_visible(&self, visible: bool) {
        self.windows_section.remove_all();
        if !visible {
            return;
        }
        for action in self.protocol.menu_actions() {
            match action {
                MenuAction::Scripts => self
                    .windows_section
                    .append_submenu(Some(&i18n("Scripts")), &self.scripts_menu),
                MenuAction::WindowsAdminTools => self
                    .windows_section
                    .append_submenu(Some(&i18n("Windows Admin Tools")), &self.admin_menu),
                MenuAction::CtrlAltDel | MenuAction::TypeClipboard | MenuAction::TypeText => {}
            }
        }
    }

    /// Whether the More menu item for `detailed` ("group.action") is enabled,
    /// for the viewers' tests: the toolbar's own items and those of the
    /// groups registered with [`track_input_actions`](Self::track_input_actions).
    #[cfg(test)]
    pub(crate) fn menu_action_enabled(&self, detailed: &str) -> bool {
        let Some((group, name)) = detailed.split_once('.') else {
            return false;
        };
        if group == ACTION_GROUP {
            return self.actions.is_action_enabled(name);
        }
        self.input_groups
            .borrow()
            .iter()
            .find(|entry| entry.key == group)
            .is_some_and(|entry| entry.group.is_action_enabled(name))
    }

    fn bar_widget(&self, action: BarAction) -> Widget {
        match action {
            BarAction::Copy => self.copy_button.clone().upcast(),
            BarAction::Paste => self.paste_button.clone().upcast(),
            BarAction::SaveFiles => self.save_files_button.clone().upcast(),
            BarAction::FitResolution => self.fit_resolution_button.clone().upcast(),
            BarAction::ActualSize => self.actual_size_button.clone().upcast(),
            BarAction::ViewOnly => self.view_only_button.clone().upcast(),
        }
    }

    fn is_on_bar(&self, widget: &Widget) -> bool {
        widget.parent().as_ref() == Some(self.bar.upcast_ref::<Widget>())
    }

    fn relayout_for(&self, width: i32) {
        self.last_width.set(width);
        self.relayout();
    }

    /// Moves the collapsible buttons between the bar and the More menu so the
    /// bar fits the last width the viewer reported.
    fn relayout(&self) {
        // 0 until the viewer is first allocated; folding for it would empty
        // the bar before it is ever on screen.
        let width = self.last_width.get();
        if width <= 0 {
            return;
        }
        let order = self.protocol.collapse_order();
        let widgets: Vec<Widget> = order
            .iter()
            .map(|action| self.bar_widget(*action))
            .collect();
        let widths: Vec<i32> = widgets.iter().map(natural_width).collect();
        let spacing = self.bar.spacing();
        // `measure` includes the bar's margins, which is what has to fit into
        // the viewer's width. The status message ellipsizes, so it counts at
        // its minimum width: a long one shrinks instead of folding buttons.
        let (_, bar_natural, _, _) = self.bar.measure(Orientation::Horizontal, -1);
        let status_slack = if self.status_label.is_visible() {
            let (minimum, natural, _, _) = self.status_label.measure(Orientation::Horizontal, -1);
            natural - minimum
        } else {
            0
        };
        let on_bar_px: i32 = widgets
            .iter()
            .zip(&widths)
            .filter(|(widget, width)| **width > 0 && self.is_on_bar(widget))
            .map(|(_, width)| width + spacing)
            .sum();
        let folded = collapsed_count(
            width,
            bar_natural - on_bar_px - status_slack,
            spacing,
            &widths,
            self.collapsed.get(),
        );
        self.collapsed.set(folded);

        for widget in widgets.iter().take(folded) {
            if self.is_on_bar(widget) {
                self.bar.remove(widget);
                self.parking.append(widget);
            }
        }
        // In display order, so each returning button's predecessor is
        // already back in place when it is used as the anchor.
        let mut anchor: Widget = self.status_label.clone().upcast();
        for action in self.protocol.bar_actions() {
            let widget = self.bar_widget(*action);
            let keep = order
                .iter()
                .position(|candidate| candidate == action)
                .is_none_or(|index| index >= folded);
            if keep && !self.is_on_bar(&widget) {
                self.parking.remove(&widget);
                self.bar.insert_child_after(&widget, Some(&anchor));
            }
            if self.is_on_bar(&widget) {
                anchor = widget;
            }
        }
        self.update_collapsed_section();
    }

    /// Lists the folded, visible bar actions at the top of the More menu, in
    /// bar order. A hidden button (Save Files with no files waiting, Copy
    /// while disconnected) gets no item.
    fn update_collapsed_section(&self) {
        let items: Vec<(String, &'static str)> = self
            .protocol
            .bar_actions()
            .iter()
            .filter_map(|action| {
                let widget = self.bar_widget(*action);
                if self.is_on_bar(&widget) || !widget.is_visible() {
                    return None;
                }
                let name = action.action_name()?;
                Some((self.menu_label(*action), name))
            })
            .collect();
        if *self.collapsed_items.borrow() == items {
            return;
        }
        self.collapsed_section.remove_all();
        for (label, name) in &items {
            self.collapsed_section
                .append(Some(label), Some(&format!("{ACTION_GROUP}.{name}")));
        }
        *self.collapsed_items.borrow_mut() = items;
    }

    fn menu_label(&self, action: BarAction) -> String {
        match action {
            BarAction::Copy => i18n("Copy"),
            BarAction::Paste => i18n("Paste"),
            // The button's own label carries the file count ("Save 3 Files").
            BarAction::SaveFiles => self
                .save_files_button
                .label()
                .map_or_else(|| i18n("Save Files"), String::from),
            BarAction::FitResolution => i18n("Fit Resolution to Window"),
            BarAction::ActualSize => i18n("Actual Size"),
            BarAction::ViewOnly => i18n("View Only"),
        }
    }
}

/// The Actual Size toggle of the RDP, VNC and Web toolbars: one icon, tooltip
/// and accessible name for all three. Pressed: the remote screen or the page at
/// 1:1, scrolled instead of scaled. Released: Fit.
///
/// "Fit" stays out of the name: "Fit Resolution to Window" sits beside it and is
/// another action, one that changes the size on the server.
pub(crate) fn actual_size_toggle() -> ToggleButton {
    let toggle = ToggleButton::new();
    toggle.set_icon_name("zoom-original-symbolic");
    toggle.add_css_class("flat");
    toggle.set_tooltip_text(Some(&i18n(
        "Show at actual size and scroll instead of scaling",
    )));
    toggle.update_property(&[gtk4::accessible::Property::Label(&i18n("Actual Size"))]);
    toggle
}

/// A flat icon-only button with its tooltip and its accessible label.
fn icon_button(icon: &str, tooltip: &str, label: &str) -> Button {
    let button = Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button.update_property(&[gtk4::accessible::Property::Label(label)]);
    button
}

/// Adds an action that clicks `button`, enabled exactly while `button` is
/// sensitive, so a menu item and its button can never disagree.
fn add_click_action(group: &gio::SimpleActionGroup, name: &str, button: &Button) {
    let action = gio::SimpleAction::new(name, None);
    let target = button.downgrade();
    action.connect_activate(move |_, _| {
        if let Some(button) = target.upgrade() {
            button.emit_clicked();
        }
    });
    button
        .bind_property("sensitive", &action, "enabled")
        .sync_create()
        .build();
    group.add_action(&action);
}

/// An action group tracked by [`SessionToolbar::track_input_actions`].
struct InputGroup {
    key: &'static str,
    group: gio::SimpleActionGroup,
    /// Enabled state of each action before View Only disabled it.
    saved: HashMap<String, bool>,
}

impl InputGroup {
    /// Remembers every action's enabled state, then disables them. A second
    /// call while already disabled keeps the first snapshot.
    fn disable(&mut self) {
        if !self.saved.is_empty() {
            return;
        }
        for name in self.group.list_actions() {
            if let Some(action) = self.simple_action(&name) {
                self.saved.insert(name.to_string(), action.is_enabled());
                action.set_enabled(false);
            }
        }
    }

    /// Puts each action back to the state it had before View Only. An action
    /// added to the group meanwhile has no snapshot and becomes enabled.
    fn restore(&mut self) {
        for name in self.group.list_actions() {
            if let Some(action) = self.simple_action(&name) {
                action.set_enabled(self.saved.get(name.as_str()).copied().unwrap_or(true));
            }
        }
        self.saved.clear();
    }

    fn simple_action(&self, name: &str) -> Option<gio::SimpleAction> {
        self.group
            .lookup_action(name)
            .and_downcast::<gio::SimpleAction>()
    }
}

/// The natural width of a bar button, `0` while it is hidden.
fn natural_width(widget: &Widget) -> i32 {
    if !widget.is_visible() {
        return 0;
    }
    let (_, natural, _, _) = widget.measure(Orientation::Horizontal, -1);
    natural
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [SessionProtocol; 2] = [SessionProtocol::Rdp, SessionProtocol::Vnc];

    #[test]
    fn both_protocols_share_the_order_of_the_actions_they_both_have() {
        for protocol in BOTH {
            let shared: Vec<BarAction> = protocol
                .bar_actions()
                .iter()
                .copied()
                .filter(|action| SessionProtocol::Vnc.bar_actions().contains(action))
                .collect();
            assert_eq!(
                shared,
                [
                    BarAction::Copy,
                    BarAction::Paste,
                    BarAction::ActualSize,
                    BarAction::ViewOnly
                ],
                "{protocol:?}"
            );
            assert_eq!(
                protocol.menu_actions().first(),
                Some(&MenuAction::CtrlAltDel),
                "{protocol:?}: Send Ctrl+Alt+Del opens the fixed part of the menu"
            );
        }
    }

    #[test]
    fn view_only_never_folds_and_only_bar_actions_do() {
        for protocol in BOTH {
            let order = protocol.collapse_order();
            assert!(!order.contains(&BarAction::ViewOnly), "{protocol:?}");
            assert!(!order.contains(&BarAction::ActualSize), "{protocol:?}");
            for action in order {
                assert!(protocol.bar_actions().contains(action), "{protocol:?}");
                assert!(action.action_name().is_some(), "{protocol:?}: {action:?}");
            }
            for action in protocol.bar_actions() {
                assert!(
                    matches!(action, BarAction::ViewOnly | BarAction::ActualSize)
                        || order.contains(action),
                    "{protocol:?}: {action:?} can neither fold nor stay"
                );
            }
        }
    }

    #[test]
    fn vnc_offers_no_rdp_only_action() {
        let bar = SessionProtocol::Vnc.bar_actions();
        assert!(!bar.contains(&BarAction::FitResolution));
        assert!(!bar.contains(&BarAction::SaveFiles));
        assert_eq!(
            SessionProtocol::Vnc.menu_actions(),
            [MenuAction::CtrlAltDel]
        );
    }

    #[test]
    fn only_paste_on_the_bar_is_blocked_by_view_only() {
        for protocol in BOTH {
            let blocked: Vec<BarAction> = protocol
                .bar_actions()
                .iter()
                .copied()
                .filter(|action| action.blocked_by_view_only())
                .collect();
            assert_eq!(blocked, [BarAction::Paste], "{protocol:?}");
        }
    }

    #[test]
    fn a_wide_viewer_folds_nothing() {
        assert_eq!(collapsed_count(2000, 100, 6, &[40, 40, 40], 0), 0);
    }

    #[test]
    fn a_narrowing_viewer_folds_in_collapse_order() {
        // Everything: 100 + 3 × 46 = 238.
        let widths = [40, 40, 40];
        assert_eq!(collapsed_count(238, 100, 6, &widths, 0), 0);
        assert_eq!(collapsed_count(237, 100, 6, &widths, 0), 1);
        assert_eq!(collapsed_count(192, 100, 6, &widths, 0), 1);
        assert_eq!(collapsed_count(191, 100, 6, &widths, 0), 2);
        assert_eq!(collapsed_count(146, 100, 6, &widths, 0), 2);
        assert_eq!(collapsed_count(145, 100, 6, &widths, 0), 3);
    }

    #[test]
    fn a_viewer_too_narrow_for_anything_folds_everything() {
        assert_eq!(collapsed_count(10, 100, 6, &[40, 40], 0), 2);
        assert_eq!(collapsed_count(10, 100, 6, &[], 0), 0);
    }

    #[test]
    fn a_folded_action_returns_only_past_the_hysteresis_band() {
        let widths = [40, 40, 40];
        // 192 fits one folded action; with two folded, getting one back needs 48 more.
        assert_eq!(collapsed_count(192, 100, 6, &widths, 2), 2);
        assert_eq!(
            collapsed_count(192 + HYSTERESIS_PX - 1, 100, 6, &widths, 2),
            2
        );
        assert_eq!(collapsed_count(192 + HYSTERESIS_PX, 100, 6, &widths, 2), 1);
        // Getting all back from two folded needs 238 + 48.
        assert_eq!(collapsed_count(238 + HYSTERESIS_PX, 100, 6, &widths, 2), 0);
        // Folding further does not wait for the band.
        assert_eq!(collapsed_count(145, 100, 6, &widths, 2), 3);
    }

    #[test]
    fn a_hidden_action_takes_no_room_and_stays_unfolded() {
        // The first entry is hidden: folding it frees nothing, so it is not
        // folded for a width that fits the rest.
        assert_eq!(collapsed_count(192, 100, 6, &[0, 40, 40], 0), 0);
        assert_eq!(collapsed_count(191, 100, 6, &[0, 40, 40], 0), 2);
    }

    #[test]
    fn a_reason_goes_on_its_own_line() {
        assert_eq!(tooltip_with_reason("Paste", None), "Paste");
        assert_eq!(
            tooltip_with_reason("Paste", Some("Unavailable")),
            "Paste\nUnavailable"
        );
    }

    // --- GTK structure tests; their real run is CI's `gui-tests` job ---------

    fn children(bar: &GtkBox) -> Vec<Widget> {
        let mut out = Vec::new();
        let mut child = bar.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            out.push(widget);
        }
        out
    }

    fn rdp() -> Rc<SessionToolbar> {
        SessionToolbar::rdp().0
    }

    fn section_labels(section: &gio::Menu) -> Vec<String> {
        (0..section.n_items())
            .filter_map(|index| {
                section
                    .item_attribute_value(index, "label", None)
                    .and_then(|value| value.get::<String>())
            })
            .collect()
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_bar_holds_flat_labelled_icon_buttons_in_bar_order() {
        if libadwaita::init().is_err() {
            return;
        }
        for toolbar in [rdp(), SessionToolbar::vnc()] {
            let mut expected: Vec<Widget> = vec![toolbar.status_label.clone().upcast()];
            expected.extend(
                toolbar
                    .protocol
                    .bar_actions()
                    .iter()
                    .map(|action| toolbar.bar_widget(*action)),
            );
            expected.push(toolbar.more_button.clone().upcast());
            assert_eq!(children(toolbar.bar()), expected, "{:?}", toolbar.protocol);

            for widget in children(toolbar.bar()).iter().skip(1) {
                let name = format!("{:?}: {}", toolbar.protocol, widget.type_().name());
                assert!(widget.has_css_class("flat"), "{name} is flat");
                assert!(!widget.has_css_class("accent"), "{name} has no accent");
                assert!(
                    widget.tooltip_text().is_some_and(|text| !text.is_empty()),
                    "{name} has a tooltip"
                );
                if *widget == toolbar.save_files_button.clone().upcast::<Widget>() {
                    continue;
                }
                let icon = widget
                    .downcast_ref::<Button>()
                    .and_then(|button| button.icon_name())
                    .or_else(|| {
                        widget
                            .downcast_ref::<MenuButton>()
                            .and_then(|button| button.icon_name())
                    });
                assert!(
                    icon.is_some_and(|icon| icon.ends_with("-symbolic")),
                    "{name} shows a symbolic icon"
                );
            }
        }
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn view_only_makes_the_input_actions_insensitive_and_says_why() {
        if libadwaita::init().is_err() {
            return;
        }
        let toolbar = rdp();
        let group = gio::SimpleActionGroup::new();
        let input = gio::SimpleAction::new("type", None);
        group.add_action(&input);
        toolbar.track_input_actions("test", &group);
        let ctrl_alt_del = toolbar
            .actions
            .lookup_action("ctrl-alt-del")
            .expect("the menu's Ctrl+Alt+Del action exists");
        let reason = i18n("Unavailable while View Only is on");
        toolbar.set_connected(true);

        toolbar.set_view_only(true);
        assert!(!toolbar.paste_button().is_sensitive());
        assert!(
            toolbar
                .paste_button()
                .tooltip_text()
                .is_some_and(|text| text.ends_with(reason.as_str()))
        );
        assert!(!ctrl_alt_del.is_enabled());
        assert!(!input.is_enabled());
        assert!(
            toolbar.view_only_button().is_sensitive(),
            "View Only stays reachable"
        );

        // A group registered while View Only is on starts disabled.
        let late = gio::SimpleActionGroup::new();
        let late_action = gio::SimpleAction::new("late", None);
        late.add_action(&late_action);
        toolbar.track_input_actions("late", &late);
        assert!(!late_action.is_enabled());

        toolbar.set_view_only(false);
        assert!(toolbar.paste_button().is_sensitive());
        assert_eq!(
            toolbar.paste_button().tooltip_text().as_deref(),
            Some(i18n("Paste from local clipboard to remote session").as_str())
        );
        assert!(ctrl_alt_del.is_enabled());
        assert!(input.is_enabled());
        assert!(late_action.is_enabled());

        // An action that was disabled before View Only stays disabled after.
        let off = gio::SimpleAction::new("off", None);
        off.set_enabled(false);
        group.add_action(&off);
        toolbar.track_input_actions("test", &group);
        toolbar.set_view_only(true);
        toolbar.set_view_only(false);
        assert!(input.is_enabled());
        assert!(!off.is_enabled());
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn ctrl_alt_del_needs_a_connected_session_and_view_only_off() {
        if libadwaita::init().is_err() {
            return;
        }
        let toolbar = SessionToolbar::vnc();
        // Off from the start: the session is still connecting.
        assert!(!toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));

        toolbar.set_connected(true);
        assert!(toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));
        toolbar.set_connected(false);
        assert!(!toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));
        // Leaving View Only while disconnected does not re-enable it.
        toolbar.set_view_only(true);
        toolbar.set_view_only(false);
        assert!(!toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));

        toolbar.set_connected(true);
        assert!(toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));
        toolbar.set_view_only(true);
        toolbar.set_connected(true);
        assert!(!toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_long_status_message_shrinks_instead_of_folding_buttons() {
        if libadwaita::init().is_err() {
            return;
        }
        let vnc = SessionToolbar::vnc();
        let wide = children(vnc.bar());
        let (_, bar_natural, _, _) = vnc.bar().measure(Orientation::Horizontal, -1);
        vnc.relayout_for(bar_natural + 100);
        assert_eq!(children(vnc.bar()), wide);

        vnc.status_label().set_label(&"x".repeat(400));
        vnc.status_label().set_visible(true);
        vnc.relayout_for(bar_natural + 100);
        assert!(vnc.is_on_bar(&vnc.copy_button().clone().upcast()));
        assert!(vnc.is_on_bar(&vnc.paste_button().clone().upcast()));
        assert_eq!(vnc.collapsed_section.n_items(), 0);
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_menu_item_clicks_the_button_it_stands_for() {
        if libadwaita::init().is_err() {
            return;
        }
        let toolbar = rdp();
        let clicks = Rc::new(RefCell::new(Vec::new()));
        for (name, button) in [
            ("copy", toolbar.copy_button().clone()),
            ("paste", toolbar.paste_button().clone()),
            ("ctrl-alt-del", toolbar.ctrl_alt_del_button().clone()),
            ("fit-resolution", toolbar.fit_resolution_button.clone()),
        ] {
            let clicks = Rc::clone(&clicks);
            button.connect_clicked(move |_| clicks.borrow_mut().push(name));
        }
        // Copy is insensitive until remote data arrives, and so is its item.
        assert!(!toolbar.actions.is_action_enabled("copy"));
        toolbar.copy_button().set_sensitive(true);
        assert!(toolbar.actions.is_action_enabled("copy"));
        // A disabled action ignores activation, and Ctrl+Alt+Del needs a session.
        toolbar.set_connected(true);
        for name in ["copy", "paste", "ctrl-alt-del", "fit-resolution"] {
            toolbar.actions.activate_action(name, None);
        }
        assert_eq!(
            *clicks.borrow(),
            ["copy", "paste", "ctrl-alt-del", "fit-resolution"]
        );
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_narrow_viewer_folds_bar_actions_into_the_more_menu_and_back() {
        if libadwaita::init().is_err() {
            return;
        }
        let vnc = SessionToolbar::vnc();
        let wide = children(vnc.bar());
        vnc.relayout_for(10_000);
        assert_eq!(children(vnc.bar()), wide);
        assert_eq!(vnc.collapsed_section.n_items(), 0);

        vnc.relayout_for(1);
        assert!(!vnc.is_on_bar(&vnc.copy_button().clone().upcast()));
        assert!(!vnc.is_on_bar(&vnc.paste_button().clone().upcast()));
        assert!(vnc.is_on_bar(&vnc.view_only_button().clone().upcast()));
        assert_eq!(
            section_labels(&vnc.collapsed_section),
            [i18n("Copy"), i18n("Paste")]
        );

        vnc.relayout_for(10_000);
        assert_eq!(children(vnc.bar()), wide, "the buttons come back in order");
        assert_eq!(vnc.collapsed_section.n_items(), 0);

        // RDP: a hidden Save Files gets no item; once shown it does.
        let rdp = rdp();
        rdp.relayout_for(1);
        assert_eq!(
            section_labels(&rdp.collapsed_section),
            [
                i18n("Copy"),
                i18n("Paste"),
                i18n("Fit Resolution to Window")
            ]
        );
        rdp.save_files_button.set_visible(true);
        rdp.relayout_for(1);
        assert_eq!(
            section_labels(&rdp.collapsed_section),
            [
                i18n("Copy"),
                i18n("Paste"),
                i18n("Save Files"),
                i18n("Fit Resolution to Window")
            ]
        );
        rdp.relayout_for(10_000);
        let expected: Vec<Widget> = std::iter::once(rdp.status_label.clone().upcast())
            .chain(
                SessionProtocol::Rdp
                    .bar_actions()
                    .iter()
                    .map(|action| rdp.bar_widget(*action)),
            )
            .chain(std::iter::once(rdp.more_button.clone().upcast()))
            .collect();
        assert_eq!(children(rdp.bar()), expected);
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_default_position_puts_the_bar_at_the_top_centre() {
        if libadwaita::init().is_err() {
            return;
        }
        for toolbar in [rdp(), SessionToolbar::vnc()] {
            assert_eq!(toolbar.revealer().halign(), gtk4::Align::Center);
            assert_eq!(toolbar.bar().halign(), gtk4::Align::Center);
            assert_eq!(toolbar.revealer().valign(), gtk4::Align::Start);
        }
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn linux_servers_lose_the_windows_submenus() {
        if libadwaita::init().is_err() {
            return;
        }
        let toolbar = rdp();
        assert_eq!(
            section_labels(&toolbar.windows_section),
            [i18n("Scripts"), i18n("Windows Admin Tools")]
        );
        toolbar.set_windows_tools_visible(false);
        assert_eq!(toolbar.windows_section.n_items(), 0);
        toolbar.set_windows_tools_visible(true);
        assert_eq!(toolbar.windows_section.n_items(), 2);
    }
}
