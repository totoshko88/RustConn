//! UI construction and input handling for embedded VNC widget.
//!
//! Contains widget construction (`new()`), drawing setup, input handlers,
//! clipboard buttons, and coordinate transformation utilities.
//!
//! Extracted from `embedded_vnc.rs` as part of ARCH-5 decomposition.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, DrawingArea, EventControllerKey, EventControllerMotion, GestureClick,
    Label, Orientation, ToggleButton, gdk, glib,
};

#[cfg(feature = "vnc-embedded")]
use super::VncClientCommand;

/// How long a VNC tab stays unmapped before its updates are paused.
const HIDE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);
/// Pause between attempts to queue a visibility change on a full command channel.
#[cfg(feature = "vnc-embedded")]
const VISIBILITY_RETRY: std::time::Duration = std::time::Duration::from_millis(100);
/// Attempts before a visibility change is given up (about 5 s).
#[cfg(feature = "vnc-embedded")]
const VISIBILITY_ATTEMPTS: u32 = 50;

/// Queues `SetVisible` without dropping it when the command channel is full
/// (input bursts fill it): a lost show would leave a visible tab paused.
/// Retries on the main loop; a closed channel means the client is gone.
#[cfg(feature = "vnc-embedded")]
pub(super) fn send_visibility(sender: &super::VncCommandSender, visible: bool) {
    send_visibility_attempt(sender.clone(), visible, VISIBILITY_ATTEMPTS);
}

#[cfg(feature = "vnc-embedded")]
fn send_visibility_attempt(sender: super::VncCommandSender, visible: bool, attempts_left: u32) {
    use tokio::sync::mpsc::error::TrySendError;
    match sender.try_send(VncClientCommand::SetVisible(visible)) {
        Ok(()) | Err(TrySendError::Closed(_)) => {}
        Err(TrySendError::Full(_)) if attempts_left > 0 => {
            glib::timeout_add_local_once(VISIBILITY_RETRY, move || {
                send_visibility_attempt(sender, visible, attempts_left - 1);
            });
        }
        Err(TrySendError::Full(_)) => {
            tracing::warn!(
                "[EmbeddedVNC] command channel stayed full; SetVisible({visible}) dropped"
            );
        }
    }
}

use super::{EmbeddedVncWidget, VncConnectionState};
use crate::embedded_trait::show_status_briefly;
use rustconn_core::display_geometry::FrameScaling;

use crate::i18n::{i18n, i18n_f};

impl EmbeddedVncWidget {
    /// Creates a new embedded VNC widget
    #[must_use]
    pub fn new() -> Self {
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);

        // The floating session toolbar shared with the RDP viewer: Copy,
        // Paste, View Only and the More menu (Send Ctrl+Alt+Del).
        let session_toolbar = crate::embedded_session_toolbar::SessionToolbar::vnc();
        let status_label = session_toolbar.status_label().clone();
        let copy_button = session_toolbar.copy_button().clone();
        let paste_button = session_toolbar.paste_button().clone();
        let ctrl_alt_del_button = session_toolbar.ctrl_alt_del_button().clone();
        let view_only_button = session_toolbar.view_only_button().clone();

        let drawing_area = DrawingArea::new();
        drawing_area.set_hexpand(true);
        drawing_area.set_vexpand(true);
        // Do NOT set content_width/content_height to the VNC resolution — this
        // inflates the widget's natural size and causes AdwTabOverview to warn
        // "exceeds AdwApplicationWindow size". The DrawingArea expands to fill
        // available space via hexpand/vexpand; the actual VNC resolution is
        // negotiated dynamically via SetDesktopSize.
        drawing_area.set_content_width(0);
        drawing_area.set_content_height(0);
        drawing_area.set_can_focus(true);
        drawing_area.set_focusable(true);

        // Overlay: drawing_area fills the space, toolbar floats on top
        let (viewport, viewport_grid) = crate::frame_viewport::FrameViewport::wrap(&drawing_area);
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&viewport_grid));
        // Before the toolbar revealer, so a revealed toolbar stays above it.
        let connecting = crate::connecting_overlay::ConnectingOverlay::attach(&overlay);
        overlay.add_overlay(session_toolbar.revealer());
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);

        container.append(&overlay);

        // Fold Copy and Paste into the More menu once the bar stops fitting.
        session_toolbar.attach_width_source(&drawing_area);

        let toolbar_auto_hide = crate::embedded_toolbar_overflow::ToolbarAutoHide::attach(
            &overlay,
            session_toolbar.bar(),
            session_toolbar.revealer(),
        );

        // Reconnect banner (shown when disconnected, at bottom like VTE sessions)
        let reconnect_banner = GtkBox::new(Orientation::Horizontal, 6);
        reconnect_banner.set_margin_start(12);
        reconnect_banner.set_margin_end(12);
        reconnect_banner.set_margin_top(6);
        reconnect_banner.set_margin_bottom(6);
        reconnect_banner.set_halign(gtk4::Align::Center);
        reconnect_banner.set_widget_name("reconnect-banner");
        reconnect_banner.set_visible(false);

        let reconnect_label = Label::new(Some(&i18n("Session disconnected")));
        reconnect_label.add_css_class("dim-label");

        let reconnect_button = Button::with_label(&i18n("Reconnect"));
        reconnect_button.add_css_class("suggested-action");
        reconnect_button.set_tooltip_text(Some(&i18n("Reconnect to this session")));

        reconnect_banner.append(&reconnect_label);
        reconnect_banner.append(&reconnect_button);

        container.append(&reconnect_banner);

        let cairo_buffer = Rc::new(RefCell::new(crate::cairo_buffer::CairoBackedBuffer::new(
            1280, 720,
        )));
        let state = Rc::new(RefCell::new(VncConnectionState::Disconnected));
        let width = Rc::new(RefCell::new(1280u32));
        let height = Rc::new(RefCell::new(720u32));
        let vnc_width = Rc::new(RefCell::new(1280u32));
        let vnc_height = Rc::new(RefCell::new(720u32));

        let widget = Self {
            container,
            toolbar_auto_hide,
            status_label,
            copy_button: copy_button.clone(),
            paste_button: paste_button.clone(),
            view_only_button: view_only_button.clone(),
            session_toolbar,
            drawing_area,
            viewport,
            connecting,
            cairo_buffer,
            state,
            config: Rc::new(RefCell::new(None)),
            process: Rc::new(RefCell::new(None)),
            password_file: Rc::new(RefCell::new(None)),
            is_embedded: Rc::new(RefCell::new(false)),
            width,
            height,
            vnc_width,
            vnc_height,
            on_state_changed: Rc::new(RefCell::new(None)),
            on_error: Rc::new(RefCell::new(None)),
            on_frame_update: Rc::new(RefCell::new(None)),
            on_reconnect: Rc::new(RefCell::new(None)),
            on_view_only_changed: Rc::new(RefCell::new(None)),
            on_frame_arrived: Rc::new(RefCell::new(None)),
            reconnect_banner,
            reconnect_button,
            remote_clipboard_text: Rc::new(RefCell::new(None)),
            #[cfg(feature = "vnc-embedded")]
            vnc_client: Rc::new(RefCell::new(None)),
            #[cfg(feature = "vnc-embedded")]
            command_sender: Rc::new(RefCell::new(None)),
            #[cfg(feature = "vnc-embedded")]
            last_requested_size: Rc::new(std::cell::Cell::new((0, 0))),
            #[cfg(feature = "vnc-embedded")]
            resize_timer: Rc::new(RefCell::new(None)),
        };

        widget.setup_drawing();
        widget.setup_input_handlers();
        widget.setup_resize_handler();
        widget.setup_actual_size_button();
        widget.setup_clipboard_buttons(&copy_button, &paste_button);
        widget.setup_ctrl_alt_del_button(&ctrl_alt_del_button);
        widget.setup_view_only_button(&view_only_button);
        widget.setup_reconnect_button();
        widget.setup_visibility_handler();

        widget
    }

    /// Sets up visibility handler to redraw when widget becomes visible again
    /// This fixes the issue where the image disappears when switching tabs
    fn setup_visibility_handler(&self) {
        let drawing_area = self.drawing_area.clone();

        // Redraw when the widget becomes visible (e.g., switching back to this tab)
        self.container.connect_map(move |_| {
            drawing_area.queue_draw();
        });

        // Tell the client when the viewer is not on screen, so the server stops
        // sending frames nobody sees. The pause starts 2 s after the unmap, so
        // flicking through tabs does not cost a full refresh each time; the
        // show sends the whole screen once.
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let hide_sender = self.command_sender.clone();
        let hide_pending = pending.clone();
        self.drawing_area.connect_unmap(move |_| {
            if hide_pending.borrow().is_some() {
                return;
            }
            let sender = hide_sender.clone();
            let done = hide_pending.clone();
            let id = glib::timeout_add_local_once(HIDE_GRACE, move || {
                done.borrow_mut().take();
                if let Some(ref sender) = *sender.borrow() {
                    send_visibility(&sender, false);
                }
            });
            *hide_pending.borrow_mut() = Some(id);
        });
        let show_sender = self.command_sender.clone();
        let drawing_area = self.drawing_area.clone();
        self.drawing_area.connect_map(move |_| {
            if let Some(id) = pending.borrow_mut().take() {
                id.remove();
            }
            if let Some(ref sender) = *show_sender.borrow() {
                send_visibility(sender, true);
            }
            drawing_area.queue_draw();
        });
    }

    /// Sets up the reconnect button click handler
    fn setup_reconnect_button(&self) {
        let on_reconnect = self.on_reconnect.clone();

        self.reconnect_button.connect_clicked(move |_| {
            if let Some(ref callback) = *on_reconnect.borrow() {
                callback();
            }
        });
    }

    /// Connects a callback for reconnect button clicks
    ///
    /// The callback is invoked when the user clicks the Reconnect button
    /// after a session has disconnected or encountered an error.
    pub fn connect_reconnect<F>(&self, callback: F)
    where
        F: Fn() + 'static,
    {
        *self.on_reconnect.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects a callback for View Only toggle changes.
    ///
    /// Fires with the new mode each time the toolbar toggle changes the live
    /// session's read-only state, so the host can mirror it — e.g. add or drop
    /// the tab's eye marker without re-reading the config.
    pub fn connect_view_only_changed<F>(&self, callback: F)
    where
        F: Fn(bool) + 'static,
    {
        *self.on_view_only_changed.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects a callback for every frame the server delivers.
    ///
    /// Driven by the event stream, not by drawing, so it also fires while the
    /// viewer sits in a background tab. It runs once per update, so it must stay
    /// cheap.
    pub fn connect_frame_arrived<F>(&self, callback: F)
    where
        F: Fn() + 'static,
    {
        *self.on_frame_arrived.borrow_mut() = Some(Box::new(callback));
    }

    /// Reports each start and end of the "Connecting to …" attempt, for the
    /// tab's loading spinner (see [`crate::connecting_overlay`]).
    pub fn connect_connecting_changed<F: Fn(bool) + 'static>(&self, callback: F) {
        self.connecting.connect_armed_changed(callback);
    }

    /// Sets up the drawing function for the DrawingArea
    fn setup_drawing(&self) {
        let cairo_buffer = self.cairo_buffer.clone();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let config = self.config.clone();
        let viewport = self.viewport.clone();
        let connecting = self.connecting.clone();

        self.drawing_area
            .set_draw_func(move |area, cr, width, height| {
                let current_state = *state.borrow();
                let embedded = *is_embedded.borrow();

                // The "Connecting to …" card goes with the first frame, a failed
                // attempt, or the hand-off to an external window. Dismissed from
                // an idle callback: it changes widgets, which a draw must not.
                let card_up = connecting.is_armed();
                let has_frame = {
                    let buffer = cairo_buffer.borrow();
                    buffer.width() > 0 && buffer.height() > 0 && buffer.has_data()
                };
                let picture_ready = crate::connecting_overlay::picture_ready(
                    match current_state {
                        VncConnectionState::Connecting => {
                            crate::connecting_overlay::Phase::Connecting
                        }
                        VncConnectionState::Connected => {
                            crate::connecting_overlay::Phase::Connected
                        }
                        VncConnectionState::Disconnected | VncConnectionState::Error => {
                            crate::connecting_overlay::Phase::Ended
                        }
                    },
                    embedded,
                    has_frame,
                );
                if card_up && picture_ready {
                    let connecting = connecting.clone();
                    let area = area.clone();
                    glib::idle_add_local_once(move || {
                        connecting.dismiss();
                        area.queue_draw();
                    });
                }

                if embedded && current_state == VncConnectionState::Connected {
                    // Dark letterbox behind the video. Painted only on this
                    // branch: the status branch below fills the whole area with
                    // its own themed color, so a dark fill first is overdraw.
                    cr.set_source_rgb(0.12, 0.12, 0.14);
                    let _ = cr.paint();

                    // Fast path: use the persistent Cairo surface (zero-copy)
                    let buffer = cairo_buffer.borrow();

                    // After a resize, the last frame until the new desktop is
                    // painted whole (see `resize_keeping_content`).
                    if buffer.has_data()
                        && let Some((surface, buf_width, buf_height)) = buffer.shown_frame()
                        && buf_width > 0
                        && buf_height > 0
                    {
                        // The frame in logical pixels: the buffer at the viewer's
                        // display scale. Fit scales it into the area, Actual Size
                        // draws it unscaled at the panned offset; input repeats
                        // this placement.
                        let eff = frame_scale(area, &config);
                        let frame = (f64::from(buf_width) / eff, f64::from(buf_height) / eff);
                        let placement =
                            viewport.placement((f64::from(width), f64::from(height)), frame, 0.0);

                        cr.translate(placement.origin_x, placement.origin_y);
                        // The buffer is in device pixels: one logical frame
                        // pixel is `eff` of them.
                        cr.scale(placement.scale / eff, placement.scale / eff);
                        let _ = cr.set_source_surface(surface, 0.0, 0.0);
                        let _ = cr.paint();
                    }
                } else {
                    // Show status overlay. The background follows the
                    // light/dark theme instead of the dark video letterbox.
                    let (bg, fg) = crate::utils::placeholder_surface_colors();
                    cr.set_source_rgb(bg.0, bg.1, bg.2);
                    let _ = cr.paint();

                    // The Connecting card stands in for the status text.
                    if card_up && !picture_ready {
                        return;
                    }

                    cr.select_font_face(
                        "Sans",
                        gtk4::cairo::FontSlant::Normal,
                        gtk4::cairo::FontWeight::Normal,
                    );

                    let center_y = f64::from(height) / 2.0 - 40.0;

                    // Protocol icon (circle with "V" for VNC)
                    cr.set_source_rgb(0.5, 0.3, 0.7);
                    cr.arc(
                        f64::from(width) / 2.0,
                        center_y,
                        40.0,
                        0.0,
                        2.0 * std::f64::consts::PI,
                    );
                    let _ = cr.fill();

                    cr.set_source_rgb(1.0, 1.0, 1.0);
                    cr.set_font_size(32.0);
                    if let Ok(extents) = cr.text_extents("V") {
                        cr.move_to(
                            f64::from(width) / 2.0 - extents.width() / 2.0,
                            center_y + extents.height() / 2.0,
                        );
                        let _ = cr.show_text("V");
                    }

                    // Connection info
                    let config_ref = config.borrow();
                    let not_configured = i18n("Not configured");
                    let host = config_ref
                        .as_ref()
                        .map_or(not_configured.as_str(), |c| c.host.as_str());

                    cr.set_source_rgb(fg.0, fg.1, fg.2);
                    cr.set_font_size(18.0);
                    if let Ok(extents) = cr.text_extents(host) {
                        cr.move_to((f64::from(width) - extents.width()) / 2.0, center_y + 70.0);
                        let _ = cr.show_text(host);
                    }

                    // Status message
                    cr.set_font_size(13.0);
                    let status_text = match current_state {
                        VncConnectionState::Disconnected => i18n("Disconnected"),
                        VncConnectionState::Connecting => i18n("Connecting…"),
                        VncConnectionState::Connected if !embedded => {
                            i18n("Session running in external window")
                        }
                        VncConnectionState::Connected => i18n("Connected"),
                        VncConnectionState::Error => i18n("Connection error"),
                    };

                    // A leading glyph co-indicates the state so it reads in
                    // grayscale / with colour-vision deficiency, where the RGB
                    // tint alone would be ambiguous (HIG: status is never
                    // conveyed by colour alone). The glyph is a bare symbol,
                    // not translatable, so it is composed outside i18n().
                    let status_glyph = match current_state {
                        VncConnectionState::Connected => "✓",
                        VncConnectionState::Connecting => "…",
                        VncConnectionState::Error => "⚠",
                        VncConnectionState::Disconnected => "○",
                    };
                    let status_line = format!("{status_glyph}  {status_text}");

                    let color = match current_state {
                        VncConnectionState::Connected => (0.6, 0.8, 0.6),
                        VncConnectionState::Connecting => (0.8, 0.8, 0.6),
                        VncConnectionState::Error => (0.8, 0.4, 0.4),
                        VncConnectionState::Disconnected => (0.5, 0.5, 0.5),
                    };
                    cr.set_source_rgb(color.0, color.1, color.2);

                    if let Ok(extents) = cr.text_extents(&status_line) {
                        cr.move_to((f64::from(width) - extents.width()) / 2.0, center_y + 100.0);
                        let _ = cr.show_text(&status_line);
                    }
                }
            });
    }

    /// Sets up keyboard and mouse input handlers
    #[cfg(feature = "vnc-embedded")]
    fn setup_input_handlers(&self) {
        use glib::translate::IntoGlib;

        // Keyboard input handler
        let key_controller = EventControllerKey::new();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let config = self.config.clone();
        let command_sender = self.command_sender.clone();

        key_controller.connect_key_pressed(move |_controller, keyval, _keycode, _modifier| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);

            if embedded && current_state == VncConnectionState::Connected && !view_only {
                // GDK Key values are compatible with X11 keysyms
                let keysym = keyval.into_glib();
                if let Some(ref sender) = *command_sender.borrow() {
                    // Use try_send to avoid blocking GTK main thread
                    let _ = sender.try_send(VncClientCommand::KeyEvent {
                        keysym,
                        pressed: true,
                    });
                }
                // In keyboard passthrough the key is the remote desktop's alone:
                // Tab and the arrows must not move widget focus here as well.
                if crate::app::passthrough_active() {
                    return gdk::glib::Propagation::Stop;
                }
            }

            gdk::glib::Propagation::Proceed
        });

        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let config = self.config.clone();
        let command_sender = self.command_sender.clone();

        key_controller.connect_key_released(move |_controller, keyval, _keycode, _modifier| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);

            if embedded && current_state == VncConnectionState::Connected && !view_only {
                let keysym = keyval.into_glib();
                if let Some(ref sender) = *command_sender.borrow() {
                    // Use try_send to avoid blocking GTK main thread
                    let _ = sender.try_send(VncClientCommand::KeyEvent {
                        keysym,
                        pressed: false,
                    });
                }
            }
        });

        self.drawing_area.add_controller(key_controller);

        // Track current button state for motion events
        let button_state = Rc::new(RefCell::new(0u8));
        // Latest pointer position sent to the server, where a cancelled press
        // is released.
        let last_pos = Rc::new(std::cell::Cell::new((0u16, 0u16)));

        // Mouse motion handler
        let motion_controller = EventControllerMotion::new();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let config = self.config.clone();
        let command_sender = self.command_sender.clone();
        let button_state_motion = button_state.clone();
        let last_pos_motion = last_pos.clone();
        let width_motion = self.width.clone();
        let height_motion = self.height.clone();
        let vnc_width_motion = self.vnc_width.clone();
        let vnc_height_motion = self.vnc_height.clone();
        let viewport_motion = self.viewport.clone();
        let area_motion = self.drawing_area.clone();
        let config_motion = self.config.clone();

        motion_controller.connect_motion(move |_controller, x, y| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);

            if embedded && current_state == VncConnectionState::Connected && !view_only {
                // Transform widget coordinates to VNC server coordinates
                let widget_w = f64::from(*width_motion.borrow());
                let widget_h = f64::from(*height_motion.borrow());
                let vnc_w = f64::from(*vnc_width_motion.borrow());
                let vnc_h = f64::from(*vnc_height_motion.borrow());

                let (vnc_x, vnc_y) = widget_to_vnc(
                    &viewport_motion,
                    &area_motion,
                    &config_motion,
                    (x, y),
                    (widget_w, widget_h),
                    (vnc_w, vnc_h),
                );

                let vnc_x = crate::utils::coord_to_u16(vnc_x);
                let vnc_y = crate::utils::coord_to_u16(vnc_y);
                let buttons = *button_state_motion.borrow();
                last_pos_motion.set((vnc_x, vnc_y));

                if let Some(ref sender) = *command_sender.borrow() {
                    // Use try_send to avoid blocking GTK main thread
                    let _ = sender.try_send(VncClientCommand::PointerEvent {
                        x: vnc_x,
                        y: vnc_y,
                        buttons,
                    });
                }
            }
        });

        self.drawing_area.add_controller(motion_controller);

        // Mouse click handler
        let click_controller = GestureClick::new();
        click_controller.set_button(0); // Listen to all buttons
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let config = self.config.clone();
        let command_sender = self.command_sender.clone();
        let button_state_press = button_state.clone();
        let last_pos_press = last_pos.clone();
        let width_press = self.width.clone();
        let height_press = self.height.clone();
        let vnc_width_press = self.vnc_width.clone();
        let vnc_height_press = self.vnc_height.clone();
        let viewport_press = self.viewport.clone();
        let area_press = self.drawing_area.clone();
        let config_press = self.config.clone();

        click_controller.connect_pressed(move |gesture, _n_press, x, y| {
            // Grab focus on click so keyboard events are received
            if let Some(widget) = gesture.widget() {
                widget.grab_focus();
            }

            // A touch at Actual Size pans; a tap is sent by the viewport.
            if viewport_press.owns_touch(gesture) {
                return;
            }

            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);

            if embedded && current_state == VncConnectionState::Connected && !view_only {
                let button = gesture.current_button();

                // Transform widget coordinates to VNC server coordinates
                let widget_w = f64::from(*width_press.borrow());
                let widget_h = f64::from(*height_press.borrow());
                let vnc_w = f64::from(*vnc_width_press.borrow());
                let vnc_h = f64::from(*vnc_height_press.borrow());

                let (vnc_x, vnc_y) = widget_to_vnc(
                    &viewport_press,
                    &area_press,
                    &config_press,
                    (x, y),
                    (widget_w, widget_h),
                    (vnc_w, vnc_h),
                );

                let vnc_x = crate::utils::coord_to_u16(vnc_x);
                let vnc_y = crate::utils::coord_to_u16(vnc_y);

                last_pos_press.set((vnc_x, vnc_y));
                // Convert GTK button to VNC button mask and update state
                let button_bit = gtk_button_to_vnc_mask(button);
                let buttons = *button_state_press.borrow() | button_bit;
                *button_state_press.borrow_mut() = buttons;

                if let Some(ref sender) = *command_sender.borrow() {
                    // Use try_send to avoid blocking GTK main thread
                    let _ = sender.try_send(VncClientCommand::PointerEvent {
                        x: vnc_x,
                        y: vnc_y,
                        buttons,
                    });
                }
            }
        });

        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let config = self.config.clone();
        let command_sender = self.command_sender.clone();
        let button_state_release = button_state.clone();
        let last_pos_release = last_pos.clone();
        let width_release = self.width.clone();
        let height_release = self.height.clone();
        let vnc_width_release = self.vnc_width.clone();
        let vnc_height_release = self.vnc_height.clone();
        let viewport_release = self.viewport.clone();
        let area_release = self.drawing_area.clone();
        let config_release = self.config.clone();

        click_controller.connect_released(move |gesture, _n_press, x, y| {
            if viewport_release.owns_touch(gesture) {
                return;
            }
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);

            if embedded && current_state == VncConnectionState::Connected && !view_only {
                let button = gesture.current_button();

                // Transform widget coordinates to VNC server coordinates
                let widget_w = f64::from(*width_release.borrow());
                let widget_h = f64::from(*height_release.borrow());
                let vnc_w = f64::from(*vnc_width_release.borrow());
                let vnc_h = f64::from(*vnc_height_release.borrow());

                let (vnc_x, vnc_y) = widget_to_vnc(
                    &viewport_release,
                    &area_release,
                    &config_release,
                    (x, y),
                    (widget_w, widget_h),
                    (vnc_w, vnc_h),
                );

                let vnc_x = crate::utils::coord_to_u16(vnc_x);
                let vnc_y = crate::utils::coord_to_u16(vnc_y);

                last_pos_release.set((vnc_x, vnc_y));
                // Clear the button bit from state
                let button_bit = gtk_button_to_vnc_mask(button);
                let buttons = *button_state_release.borrow() & !button_bit;
                *button_state_release.borrow_mut() = buttons;

                if let Some(ref sender) = *command_sender.borrow() {
                    // Use try_send to avoid blocking GTK main thread
                    let _ = sender.try_send(VncClientCommand::PointerEvent {
                        x: vnc_x,
                        y: vnc_y,
                        buttons,
                    });
                }
            }
        });

        // GTK ends a press with `cancel` or `unpaired-release` instead of
        // `released` in some cases; a forwarded press with no release would leave
        // the button down on the server (issue #607 for RDP). Release what was
        // forwarded, even when View Only was turned on meanwhile.
        {
            let release = {
                let command_sender = self.command_sender.clone();
                let button_state = button_state.clone();
                let last_pos = last_pos.clone();
                move |only: Option<u32>| {
                    let Some(buttons) = buttons_after_release(*button_state.borrow(), only) else {
                        return;
                    };
                    *button_state.borrow_mut() = buttons;
                    let (x, y) = last_pos.get();
                    if let Some(ref sender) = *command_sender.borrow() {
                        let _ = sender.try_send(VncClientCommand::PointerEvent { x, y, buttons });
                    }
                }
            };
            let on_cancel = release.clone();
            click_controller.connect_cancel(move |_, _| on_cancel(None));
            click_controller.connect_unpaired_release(move |_, _, _, button, _| {
                release(Some(button));
            });
        }

        self.drawing_area.add_controller(click_controller);
    }

    /// Sets up keyboard and mouse input handlers (fallback when vnc-embedded is disabled)
    #[cfg(not(feature = "vnc-embedded"))]
    fn setup_input_handlers(&self) {
        // No-op when vnc-embedded feature is disabled
        // Input is handled by external VNC viewer
    }

    /// Sets up the resize handler
    ///
    /// The drawing area scales the frame at once; 500 ms after the last resize
    /// the server is asked for a desktop of the viewer's size.
    #[cfg(feature = "vnc-embedded")]
    fn setup_resize_handler(&self) {
        use rustconn_core::display_geometry::{
            RESIZE_HYSTERESIS_CSS_PX, WindowJump, resize_exceeds_hysteresis,
        };

        let width = self.width.clone();
        let height = self.height.clone();
        let vnc_width = self.vnc_width.clone();
        let vnc_height = self.vnc_height.clone();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let command_sender = self.command_sender.clone();
        let config = self.config.clone();
        let last_requested = self.last_requested_size.clone();
        let resize_timer = self.resize_timer.clone();
        let viewport = self.viewport.clone();
        let window_jump = std::cell::RefCell::new(WindowJump::default());

        self.drawing_area
            .connect_resize(move |area, new_width, new_height| {
                let area_size = (new_width.unsigned_abs(), new_height.unsigned_abs());
                *width.borrow_mut() = area_size.0;
                *height.borrow_mut() = area_size.1;
                // Fullscreen or maximize, and back: one step, so the request goes
                // out now; leaving, for the size from before (see `WindowJump`).
                let jump = window_jump
                    .borrow_mut()
                    .on_resize(crate::utils::window_mode(area), area_size);
                let target = jump.unwrap_or(area_size);

                if !*is_embedded.borrow() || *state.borrow() != VncConnectionState::Connected {
                    return;
                }
                // At Actual Size the window does not set the desktop's size;
                // going back to Fit asks for it (the toggle).
                if viewport.scaling() == FrameScaling::ActualSize {
                    return;
                }

                if let Some(source_id) = resize_timer.borrow_mut().take() {
                    source_id.remove();
                }

                let viewport = viewport.clone();
                let area = area.clone();
                let state = state.clone();
                let command_sender = command_sender.clone();
                let config = config.clone();
                let vnc_width = vnc_width.clone();
                let vnc_height = vnc_height.clone();
                let last_requested = last_requested.clone();
                let timer = resize_timer.clone();
                let request = move || {
                    timer.borrow_mut().take();
                    if *state.borrow() != VncConnectionState::Connected
                        || viewport.scaling() == FrameScaling::ActualSize
                    {
                        return;
                    }
                    let Some((scale, wanted)) = config.borrow().as_ref().and_then(|c| {
                        super::wanted_desktop_size_at(&area, c, false, target)
                            .map(|size| (super::viewer_scale(&area, c), size))
                    }) else {
                        return;
                    };
                    let wanted = (u32::from(wanted.0), u32::from(wanted.1));
                    let last = last_requested.get();
                    // The dead zone is in logical pixels; the sizes are in
                    // desktop pixels.
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a small positive threshold"
                    )]
                    let threshold = (f64::from(RESIZE_HYSTERESIS_CSS_PX) * scale)
                        .ceil()
                        .max(1.0) as u32;
                    let first = last == (0, 0);
                    if !first && !resize_exceeds_hysteresis(last, wanted, threshold) {
                        return;
                    }
                    if wanted == (*vnc_width.borrow(), *vnc_height.borrow()) {
                        last_requested.set(wanted);
                        return;
                    }
                    last_requested.set(wanted);
                    if let Some(ref sender) = *command_sender.borrow() {
                        super::try_send_desktop_size(
                            sender,
                            &last_requested,
                            crate::utils::dimension_to_u16(wanted.0),
                            crate::utils::dimension_to_u16(wanted.1),
                        );
                        tracing::debug!(
                            "[VNC] Requesting desktop size {}x{} (scale {:.2})",
                            wanted.0,
                            wanted.1,
                            scale
                        );
                    }
                };
                if jump.is_some() {
                    request();
                } else {
                    let source_id = glib::timeout_add_local_once(
                        std::time::Duration::from_millis(500),
                        request,
                    );
                    *resize_timer.borrow_mut() = Some(source_id);
                }
            });
    }

    #[cfg(not(feature = "vnc-embedded"))]
    fn setup_resize_handler(&self) {
        let width = self.width.clone();
        let height = self.height.clone();
        let cairo_buffer = self.cairo_buffer.clone();

        self.drawing_area
            .connect_resize(move |_area, new_width, new_height| {
                let new_width = new_width.unsigned_abs();
                let new_height = new_height.unsigned_abs();

                *width.borrow_mut() = new_width;
                *height.borrow_mut() = new_height;

                cairo_buffer.borrow_mut().resize(new_width, new_height);
            });
    }

    /// Wires the toolbar's Actual Size toggle: the viewport switches between Fit
    /// and 1:1, the wheel pans at 1:1 (the viewer forwards none), and leaving
    /// 1:1 asks the server for the window's size again, since the window may
    /// have changed meanwhile and the area itself did not, so no resize follows.
    pub(super) fn setup_actual_size_button(&self) {
        self.viewport.enable_wheel_pan();
        let viewport = self.viewport.clone();
        let toolbar = self.session_toolbar.clone();
        #[cfg(feature = "vnc-embedded")]
        let sync = {
            let area = self.drawing_area.clone();
            let config = self.config.clone();
            let state = self.state.clone();
            let command_sender = self.command_sender.clone();
            let last_requested = self.last_requested_size.clone();
            Rc::new(move || {
                if *state.borrow() != VncConnectionState::Connected {
                    return;
                }
                let Some((width, height)) = config
                    .borrow()
                    .as_ref()
                    .and_then(|c| super::wanted_desktop_size(&area, c, false))
                else {
                    return;
                };
                if let Some(ref sender) = *command_sender.borrow() {
                    super::try_send_desktop_size(sender, &last_requested, width, height);
                } else {
                    last_requested.set((u32::from(width), u32::from(height)));
                }
            })
        };
        self.session_toolbar
            .actual_size_button()
            .connect_toggled(move |button| {
                let actual = button.is_active();
                viewport.set_scaling(if actual {
                    FrameScaling::ActualSize
                } else {
                    FrameScaling::Fit
                });
                toolbar.set_actual_size_active(actual);
                // The scrollbars leave in an idle callback and the area grows
                // into their room afterwards, so the size is read a moment later.
                #[cfg(feature = "vnc-embedded")]
                if !actual {
                    let sync = sync.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(150),
                        move || {
                            sync();
                        },
                    );
                }
            });

        // A touch that did not pan at Actual Size is a tap: click where it landed.
        #[cfg(feature = "vnc-embedded")]
        {
            let state = self.state.clone();
            let is_embedded = self.is_embedded.clone();
            let config = self.config.clone();
            let command_sender = self.command_sender.clone();
            let (width, height) = (self.width.clone(), self.height.clone());
            let (vnc_width, vnc_height) = (self.vnc_width.clone(), self.vnc_height.clone());
            let viewport = self.viewport.clone();
            let area = self.drawing_area.clone();
            self.viewport.connect_tap(move |x, y| {
                let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);
                if !*is_embedded.borrow()
                    || *state.borrow() != VncConnectionState::Connected
                    || view_only
                {
                    return;
                }
                let (vnc_x, vnc_y) = widget_to_vnc(
                    &viewport,
                    &area,
                    &config,
                    (x, y),
                    (f64::from(*width.borrow()), f64::from(*height.borrow())),
                    (
                        f64::from(*vnc_width.borrow()),
                        f64::from(*vnc_height.borrow()),
                    ),
                );
                let (x, y) = (
                    crate::utils::coord_to_u16(vnc_x),
                    crate::utils::coord_to_u16(vnc_y),
                );
                if let Some(ref sender) = *command_sender.borrow() {
                    for buttons in [0x01, 0x00] {
                        let _ = sender.try_send(VncClientCommand::PointerEvent { x, y, buttons });
                    }
                }
            });
        }
    }

    /// Sets up the clipboard Copy/Paste button handlers
    #[cfg(feature = "vnc-embedded")]
    fn setup_clipboard_buttons(&self, copy_btn: &Button, paste_btn: &Button) {
        // Copy button — put the last server-pushed clipboard text into the local
        // clipboard. RFB has no "read remote clipboard" request, so this replays
        // what `ServerCutText` already delivered rather than fetching anything;
        // it matters when the local clipboard has since been overwritten.
        {
            let container = self.container.clone();
            let state = self.state.clone();
            let is_embedded = self.is_embedded.clone();
            let remote_clipboard_text = self.remote_clipboard_text.clone();
            let status_label = self.status_label.clone();

            copy_btn.connect_clicked(move |_| {
                let current_state = *state.borrow();
                let embedded = *is_embedded.borrow();

                if current_state != VncConnectionState::Connected || !embedded {
                    tracing::debug!(
                        protocol = "vnc",
                        ?current_state,
                        embedded,
                        "Copy button: not connected or not embedded"
                    );
                    return;
                }

                let Some(text) = remote_clipboard_text.borrow().clone() else {
                    tracing::debug!(
                        protocol = "vnc",
                        "Copy button: no remote clipboard data available"
                    );
                    show_status_briefly(&status_label, &i18n("No remote clipboard data"), 2);
                    return;
                };

                // Use the top-level window's display: on Wayland the clipboard
                // belongs to the focused surface, so the window surface is the
                // most reliable owner.
                let clipboard = if let Some(root) = container.root()
                    && let Some(window) = root.downcast_ref::<gtk4::Window>()
                {
                    gtk4::prelude::WidgetExt::display(window).clipboard()
                } else {
                    container.display().clipboard()
                };
                clipboard.set_text(&text);

                let char_count = text.chars().count();
                tracing::debug!(
                    protocol = "vnc",
                    chars = char_count,
                    "Copy button: set local clipboard from remote"
                );
                show_status_briefly(
                    &status_label,
                    &i18n_f("Copied {} chars", &[&char_count.to_string()]),
                    2,
                );
            });
        }

        // Paste button - send local clipboard text to remote
        {
            let command_sender = self.command_sender.clone();
            let drawing_area = self.drawing_area.clone();
            let state = self.state.clone();
            let is_embedded = self.is_embedded.clone();
            let config = self.config.clone();
            let status_label = self.status_label.clone();

            paste_btn.connect_clicked(move |_| {
                let current_state = *state.borrow();
                let embedded = *is_embedded.borrow();
                let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);

                // Paste types the local clipboard into the remote session — the
                // operator's own input — so View Only suppresses it (the button
                // stays enabled so the mode is visible).
                if !super::input_allowed(embedded, current_state, view_only) {
                    return;
                }

                // Return focus to the session content as soon as the paste is
                // accepted. Without this the Paste button keeps the keyboard focus
                // it took on the click, so the operator's next Enter (aimed at the
                // remote) re-activates the button and pastes a second time. It also
                // lets the auto-hide controller see focus leave the toolbar and
                // fold the pill back to its handle.
                //
                // Deliberately only when the paste is accepted: the two early
                // returns above (not connected / View Only) leave focus on the
                // button, which is fine — the toolbar is still revealed and the
                // operator is mid-action, so a follow-up Enter re-pasting is at
                // most harmless, and stealing focus there would just flicker.
                drawing_area.grab_focus();

                // Get text from local clipboard and send to remote
                let display = drawing_area.display();
                let clipboard = display.clipboard();
                let tx = command_sender.clone();
                let status = status_label.clone();
                // Re-check View Only when the async read completes: the user can
                // flip the toggle while the clipboard is being read.
                let config_async = config.clone();

                clipboard.read_text_async(
                    None::<&gtk4::gio::Cancellable>,
                    move |result: Result<Option<glib::GString>, glib::Error>| {
                        if let Ok(Some(text)) = result {
                            if config_async.borrow().as_ref().is_some_and(|c| c.view_only) {
                                return;
                            }
                            // chars().count(), not len(): len() is the UTF-8
                            // byte count, so the log said "chars" while
                            // reporting bytes for any multibyte text. Matches
                            // the Copy path above.
                            let char_count = text.chars().count();
                            tracing::debug!("[VNC] Pasting {char_count} chars to remote");

                            // Send text as key presses via VNC client
                            // (ClipboardText only syncs clipboard, doesn't paste)
                            if let Some(ref sender) = *tx.borrow() {
                                // Use try_send to avoid blocking GTK main thread
                                let _ =
                                    sender.try_send(VncClientCommand::TypeText(text.to_string()));
                                // Show brief feedback
                                status.set_text(&i18n_f(
                                    "Pasted {} chars",
                                    &[&char_count.to_string()],
                                ));
                                status.set_visible(true);
                                // Hide after 2 seconds
                                let status_hide = status.clone();
                                glib::timeout_add_local_once(
                                    std::time::Duration::from_secs(2),
                                    move || {
                                        status_hide.set_visible(false);
                                    },
                                );
                            }
                        }
                    },
                );
            });
        }
    }

    /// Sets up the clipboard Copy/Paste button handlers (no-op when vnc-embedded is disabled)
    #[cfg(not(feature = "vnc-embedded"))]
    fn setup_clipboard_buttons(&self, _copy_btn: &Button, _paste_btn: &Button) {
        // No-op when vnc-embedded feature is disabled
    }

    /// Sets up the Ctrl+Alt+Del button handler
    #[cfg(feature = "vnc-embedded")]
    fn setup_ctrl_alt_del_button(&self, button: &Button) {
        let command_sender = self.command_sender.clone();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let config = self.config.clone();

        button.connect_clicked(move |_| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let view_only = config.borrow().as_ref().is_some_and(|c| c.view_only);

            // Ctrl+Alt+Del is the operator's own input, so View Only suppresses
            // it too (the button stays enabled so the mode is visible).
            if !super::input_allowed(embedded, current_state, view_only) {
                return;
            }

            // Send Ctrl+Alt+Del via VNC client
            if let Some(ref sender) = *command_sender.borrow() {
                // Use try_send to avoid blocking GTK main thread
                let _ = sender.try_send(VncClientCommand::SendCtrlAltDel);
                tracing::debug!("[VNC] Sent Ctrl+Alt+Del");
            }
        });
    }

    /// Sets up the Ctrl+Alt+Del button handler (no-op when vnc-embedded is disabled)
    #[cfg(not(feature = "vnc-embedded"))]
    fn setup_ctrl_alt_del_button(&self, _button: &Button) {
        // No-op when vnc-embedded feature is disabled
    }

    /// Sets up the View Only toggle handler
    ///
    /// The button's active state is the user's view of `VncConfig::view_only`;
    /// writing the flag back into the config is what makes it live, because the
    /// key, motion, click and Ctrl+Alt+Del paths all read `view_only` at event
    /// time. No `set_active` here: the click already moved it, and emitting it
    /// again would just re-enter this handler.
    fn setup_view_only_button(&self, button: &ToggleButton) {
        let config = self.config.clone();
        // The input actions reflect the mode (insensitive while View Only is
        // on), so the operator can see at a glance what the toggle is holding.
        // Weak: the toolbar owns this button, and so this closure.
        let session_toolbar = Rc::downgrade(&self.session_toolbar);
        let on_view_only_changed = self.on_view_only_changed.clone();

        button.connect_toggled(move |toggle| {
            let view_only = toggle.is_active();
            if let Some(cfg) = config.borrow_mut().as_mut() {
                cfg.view_only = view_only;
            }
            if let Some(toolbar) = session_toolbar.upgrade() {
                toolbar.set_view_only(view_only);
            }
            if let Some(callback) = on_view_only_changed.borrow().as_ref() {
                callback(view_only);
            }
            tracing::debug!(view_only, "[VNC] View Only toggled");
        });
    }
}

// --- Coordinate transformation utilities (merged from embedded_vnc_ui.rs) ---

/// The display scale the frame is shown at: Auto is logical (1.0), Native
/// follows the display. A frame in logical pixels is the buffer divided by it.
#[cfg(feature = "vnc-embedded")]
fn frame_scale(area: &DrawingArea, config: &Rc<RefCell<Option<super::VncConfig>>>) -> f64 {
    config
        .borrow()
        .as_ref()
        .map_or(1.0, |c| super::viewer_scale(area, c))
}

#[cfg(not(feature = "vnc-embedded"))]
fn frame_scale(_area: &DrawingArea, _config: &Rc<RefCell<Option<super::VncConfig>>>) -> f64 {
    1.0
}

/// Transforms widget coordinates to VNC framebuffer coordinates, with the
/// placement the draw function uses (Fit or Actual Size, panned or not). The
/// result is clamped to the framebuffer.
#[must_use]
pub(super) fn widget_to_vnc(
    viewport: &Rc<crate::frame_viewport::FrameViewport>,
    area: &DrawingArea,
    config: &Rc<RefCell<Option<super::VncConfig>>>,
    point: (f64, f64),
    widget: (f64, f64),
    vnc: (f64, f64),
) -> (f64, f64) {
    let eff = frame_scale(area, config);
    let frame = (vnc.0 / eff, vnc.1 / eff);
    let placement = viewport.placement(widget, frame, 0.0);
    let (x, y) = placement.frame_point(point.0, point.1, frame);
    (
        (x * eff).clamp(0.0, (vnc.0 - 1.0).max(0.0)),
        (y * eff).clamp(0.0, (vnc.1 - 1.0).max(0.0)),
    )
}

/// Converts GTK button number to VNC button mask bit
///
/// GTK buttons: 1=left, 2=middle, 3=right
/// VNC mask bits: 0x01=left, 0x02=middle, 0x04=right
#[must_use]
pub const fn gtk_button_to_vnc_mask(gtk_button: u32) -> u8 {
    match gtk_button {
        1 => 0x01, // Left
        2 => 0x02, // Middle
        3 => 0x04, // Right
        _ => 0x00,
    }
}

/// Button mask to send when GTK cancels a press (`only` is `None`) or reports
/// an unpaired release of `only`, given the mask of forwarded buttons still
/// down. `None` means nothing was forwarded for it, so nothing is sent.
#[must_use]
pub const fn buttons_after_release(held: u8, only: Option<u32>) -> Option<u8> {
    let released = match only {
        Some(button) => gtk_button_to_vnc_mask(button),
        None => held,
    };
    if held & released == 0 {
        None
    } else {
        Some(held & !released)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_releases_only_forwarded_buttons() {
        assert_eq!(buttons_after_release(0, None), None);
        assert_eq!(buttons_after_release(0x05, None), Some(0));
        // Unpaired release of a button that was never forwarded sends nothing.
        assert_eq!(buttons_after_release(0x01, Some(3)), None);
        assert_eq!(buttons_after_release(0x01, Some(8)), None);
        assert_eq!(buttons_after_release(0, Some(1)), None);
        // Releasing one keeps the others held.
        assert_eq!(buttons_after_release(0x05, Some(1)), Some(0x04));
        assert_eq!(buttons_after_release(0x07, Some(2)), Some(0x05));
    }

    /// The formula `transform_widget_to_vnc` used before Actual Size existed,
    /// kept as the reference the shared placement must keep matching in Fit.
    fn reference_transform(x: f64, y: f64, widget: (f64, f64), vnc: (f64, f64)) -> (f64, f64) {
        let scale = (widget.0 / vnc.0).min(widget.1 / vnc.1);
        let offset_x = vnc.0.mul_add(-scale, widget.0) / 2.0;
        let offset_y = vnc.1.mul_add(-scale, widget.1) / 2.0;
        (
            ((x - offset_x) / scale).clamp(0.0, vnc.0 - 1.0),
            ((y - offset_y) / scale).clamp(0.0, vnc.1 - 1.0),
        )
    }

    #[test]
    fn fit_placement_matches_the_old_transform() {
        use rustconn_core::display_geometry::{FrameScaling, place_frame};

        let sizes = [
            (1920.0, 1080.0),
            (800.0, 600.0),
            (3840.0, 2160.0),
            (1000.0, 1000.0),
            (390.0, 844.0),
            (1366.0, 700.0),
        ];
        for widget in sizes {
            for vnc in sizes {
                for point in [
                    (0.0, 0.0),
                    (100.0, 100.0),
                    (widget.0 - 1.0, widget.1 / 2.0),
                    (-50.0, 9000.0),
                ] {
                    let placement = place_frame(widget, vnc, FrameScaling::Fit, (0.0, 0.0));
                    let (fx, fy) = placement.frame_point(point.0, point.1, vnc);
                    let new = (fx.clamp(0.0, vnc.0 - 1.0), fy.clamp(0.0, vnc.1 - 1.0));
                    let old = reference_transform(point.0, point.1, widget, vnc);
                    assert!(
                        (new.0 - old.0).abs() < 1e-6 && (new.1 - old.1).abs() < 1e-6,
                        "{widget:?} {vnc:?} {point:?}: {new:?} vs {old:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_gtk_button_to_vnc_mask() {
        assert_eq!(gtk_button_to_vnc_mask(1), 0x01); // Left
        assert_eq!(gtk_button_to_vnc_mask(2), 0x02); // Middle
        assert_eq!(gtk_button_to_vnc_mask(3), 0x04); // Right
        assert_eq!(gtk_button_to_vnc_mask(4), 0x00); // Unknown
    }

    /// The viewer's own View Only button, not the toolbar API, drives the
    /// More menu: toggling it disables Send Ctrl+Alt+Del and Paste, and
    /// toggling it back enables them again.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_view_only_button_disables_the_menu_input_actions() {
        if libadwaita::init().is_err() {
            return;
        }
        let widget = EmbeddedVncWidget::new();
        let toolbar = &widget.session_toolbar;
        toolbar.set_connected(true);
        assert!(toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));

        widget.view_only_button.set_active(true);
        assert!(!toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));
        assert!(!toolbar.paste_button().is_sensitive());

        widget.view_only_button.set_active(false);
        assert!(toolbar.menu_action_enabled("session-toolbar.ctrl-alt-del"));
        assert!(toolbar.paste_button().is_sensitive());
    }
}
