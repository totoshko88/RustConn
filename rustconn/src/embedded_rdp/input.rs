//! Input handler setup for the embedded RDP widget
//!
//! Contains keyboard, mouse, and scroll event handlers with coordinate
//! transformation between widget space and RDP framebuffer space.

use std::cell::{Cell, RefCell};
#[cfg(feature = "rdp-embedded")]
use std::collections::HashMap;
use std::rc::Rc;

#[cfg(feature = "rdp-embedded")]
use gtk4::EventControllerFocus;
use gtk4::glib::translate::IntoGlib;
use gtk4::prelude::*;
use gtk4::{
    EventControllerKey, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags,
    GestureClick, gdk,
};
#[cfg(feature = "rdp-embedded")]
use rustconn_core::rdp_client::RdpClientCommand;

use super::types::RdpCommand;

/// Sends a key event via IronRDP using the fallback chain: keycode → keyval → Unicode.
///
/// This fixes keyboard layout issues (e.g. German QWERTZ) where keyval-based
/// mapping produces wrong characters (#15).
#[cfg(feature = "rdp-embedded")]
fn send_ironrdp_key(
    keycode: u32,
    keyval: gdk::Key,
    pressed: bool,
    ironrdp_tx: &Rc<RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>>,
) {
    use rustconn_core::rdp_client::{keyval_to_scancode, keyval_to_unicode};

    let gdk_keyval = keyval.into_glib();

    // The GDK hardware keycode is interpreted differently per platform. On
    // Linux/BSD it is an evdev keycode the evdev→AT table understands; on the
    // macOS Quartz backend it is an Apple virtual keycode (`NSEvent.keyCode`),
    // which the evdev table would mis-map to a neighbouring key (issue #412).
    // Pick the matching table at compile time so the first-choice scancode path
    // is correct on every platform.
    #[cfg(target_os = "macos")]
    let keycode_scancode = rustconn_core::rdp_client::macos_keycode_to_scancode(keycode);
    #[cfg(not(target_os = "macos"))]
    let keycode_scancode = rustconn_core::rdp_client::keycode_to_scancode(keycode);

    if let Some(scancode) = keycode_scancode {
        if let Some(ref tx) = *ironrdp_tx.borrow() {
            let _ = tx.send(RdpClientCommand::KeyEvent {
                scancode: scancode.code,
                pressed,
                extended: scancode.extended,
            });
        }
    } else if let Some(scancode) = keyval_to_scancode(gdk_keyval) {
        if let Some(ref tx) = *ironrdp_tx.borrow() {
            let _ = tx.send(RdpClientCommand::KeyEvent {
                scancode: scancode.code,
                pressed,
                extended: scancode.extended,
            });
        }
    } else if let Some(ch) = keyval_to_unicode(gdk_keyval) {
        if let Some(ref tx) = *ironrdp_tx.borrow() {
            let _ = tx.send(RdpClientCommand::UnicodeEvent {
                character: ch,
                pressed,
            });
        }
    } else if pressed {
        tracing::warn!(
            keycode,
            keyval = format_args!("0x{:X}", gdk_keyval),
            "[IronRDP] Unknown key"
        );
    }
}

/// Releases every key currently tracked as pressed and clears the tracking set.
///
/// Invoked when the RDP widget loses keyboard focus. The compositor can grab a
/// key chord (e.g. GNOME `Super`+digit to switch workspace) before its release
/// reaches us, leaving the modifier stuck down in the remote session until a
/// reconnect (#193). Sending a synthetic release on focus-out clears that state.
#[cfg(feature = "rdp-embedded")]
fn release_all_keys(
    pressed_keys: &Rc<RefCell<HashMap<u32, gdk::Key>>>,
    using_ironrdp: bool,
    freerdp_thread: &Rc<RefCell<Option<super::FreeRdpThread>>>,
    ironrdp_tx: &Rc<RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>>,
) {
    let keys: Vec<(u32, gdk::Key)> = pressed_keys.borrow_mut().drain().collect();
    for (keycode, keyval) in keys {
        if using_ironrdp {
            send_ironrdp_key(keycode, keyval, false, ironrdp_tx);
        } else if let Some(ref thread) = *freerdp_thread.borrow() {
            let _ = thread.send_command(RdpCommand::KeyEvent {
                keyval: keyval.into_glib(),
                pressed: false,
            });
        }
    }
}

/// Mouse buttons forwarded to the server, with what is needed to release them.
///
/// GTK ends a press with `cancel` or `unpaired-release` instead of `released`
/// in some cases (a side button held while the pointer moves, issue #607). A
/// forwarded press with no release leaves the button down on the server and
/// clicks stop working until a reconnect.
#[cfg(feature = "rdp-embedded")]
#[derive(Clone)]
struct ReleaseCtx {
    /// One bit per GTK button number whose press was forwarded.
    held: Rc<Cell<u16>>,
    /// RDP position of the latest forwarded press.
    last_pos: Rc<Cell<(u16, u16)>>,
    /// RDP button mask kept for pointer-move events.
    button_state: Rc<RefCell<u8>>,
    is_ironrdp: Rc<RefCell<bool>>,
    freerdp_thread: Rc<RefCell<Option<super::FreeRdpThread>>>,
    ironrdp_tx: Rc<RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>>,
}
/// GTK buttons to release: those set in the `held` bit mask, narrowed to
/// `only` when it is `Some`. Pure, so the selection can be unit tested.
#[cfg(feature = "rdp-embedded")]
fn buttons_to_release(held: u16, only: Option<u32>) -> Vec<u32> {
    super::ui::FORWARDED_BUTTONS
        .into_iter()
        .filter(|&button| held & (1u16 << button) != 0 && only.is_none_or(|b| b == button))
        .collect()
}

#[cfg(feature = "rdp-embedded")]
impl ReleaseCtx {
    /// Releases the held button `only`, or every held button for `None`.
    fn release(&self, only: Option<u32>) {
        let (x, y) = self.last_pos.get();
        for button in buttons_to_release(self.held.get(), only) {
            let bit = 1u16 << button;
            self.held.set(self.held.get() & !bit);
            let mask = super::ui::gtk_button_to_rdp_mask(button);
            let buttons = *self.button_state.borrow() & !mask;
            *self.button_state.borrow_mut() = buttons;
            if *self.is_ironrdp.borrow() {
                if let Some(ref tx) = *self.ironrdp_tx.borrow() {
                    let _ = tx.send(RdpClientCommand::MouseButtonRelease {
                        x,
                        y,
                        button: super::ui::gtk_button_to_rdp_button(button),
                    });
                }
            } else if let Some(ref thread) = *self.freerdp_thread.borrow() {
                let _ = thread.send_command(RdpCommand::MouseEvent {
                    x: i32::from(x),
                    y: i32::from(y),
                    button,
                    pressed: false,
                });
            }
        }
    }
}
impl super::EmbeddedRdpWidget {
    /// Sets up keyboard and mouse input handlers with coordinate transformation
    #[cfg(feature = "rdp-embedded")]
    pub(super) fn setup_input_handlers(&self) {
        // Keyboard input handler
        let key_controller = EventControllerKey::new();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        let freerdp_thread = self.freerdp_thread.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();

        // Tracks keys currently held down (keycode -> keyval) so we can release
        // them if the widget loses focus mid-press (#193). Shared between the
        // press/release handlers and the focus controller below.
        let pressed_keys: Rc<RefCell<HashMap<u32, gdk::Key>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let pressed_keys_pressed = pressed_keys.clone();
        let view_only = self.view_only.clone();

        key_controller.connect_key_pressed(move |_controller, keyval, keycode, _modifier| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let using_ironrdp = *is_ironrdp.borrow();

            if super::types::input_allowed(embedded, current_state, view_only.get()) {
                pressed_keys_pressed.borrow_mut().insert(keycode, keyval);
                if using_ironrdp {
                    send_ironrdp_key(keycode, keyval, true, &ironrdp_tx);
                } else if let Some(ref thread) = *freerdp_thread.borrow() {
                    let _ = thread.send_command(RdpCommand::KeyEvent {
                        keyval: keyval.into_glib(),
                        pressed: true,
                    });
                }
                // Stop propagation so GTK doesn't also handle the key
                // (e.g. arrow keys moving widget focus instead of going to RDP)
                gdk::glib::Propagation::Stop
            } else {
                gdk::glib::Propagation::Proceed
            }
        });

        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        let freerdp_thread = self.freerdp_thread.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();
        let pressed_keys_released = pressed_keys.clone();
        let view_only = self.view_only.clone();

        key_controller.connect_key_released(move |_controller, keyval, keycode, _modifier| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let using_ironrdp = *is_ironrdp.borrow();

            pressed_keys_released.borrow_mut().remove(&keycode);

            if super::types::input_allowed(embedded, current_state, view_only.get()) {
                if using_ironrdp {
                    send_ironrdp_key(keycode, keyval, false, &ironrdp_tx);
                } else if let Some(ref thread) = *freerdp_thread.borrow() {
                    let _ = thread.send_command(RdpCommand::KeyEvent {
                        keyval: keyval.into_glib(),
                        pressed: false,
                    });
                }
            }
        });

        self.drawing_area.add_controller(key_controller);

        // Release any held keys when the widget loses keyboard focus, so a
        // modifier grabbed by the compositor (GNOME Super+digit workspace
        // switch) does not stay stuck down in the remote session (#193).
        let focus_controller = EventControllerFocus::new();
        let is_ironrdp = self.is_ironrdp.clone();
        let freerdp_thread = self.freerdp_thread.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();
        let pressed_keys_focus = pressed_keys.clone();

        focus_controller.connect_leave(move |_controller| {
            release_all_keys(
                &pressed_keys_focus,
                *is_ironrdp.borrow(),
                &freerdp_thread,
                &ironrdp_tx,
            );
        });

        self.drawing_area.add_controller(focus_controller);

        // Track current button state for motion events
        let button_state = Rc::new(RefCell::new(0u8));
        // GTK buttons whose press was forwarded and whose release was not yet,
        // one bit per button number, and where the last one was pressed. GTK can
        // end a press with `cancel` or `unpaired-release` instead of `released`
        // (issue #607), and a forwarded press with no release leaves the button
        // down on the server.
        let held_gtk = Rc::new(Cell::new(0u16));
        let last_pos = Rc::new(Cell::new((0u16, 0u16)));

        // Mouse motion handler with coordinate transformation
        let motion_controller = EventControllerMotion::new();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        let freerdp_thread = self.freerdp_thread.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();
        let button_state_motion = button_state.clone();
        let width_motion = self.width.clone();
        let height_motion = self.height.clone();
        let rdp_width_motion = self.rdp_width.clone();
        let rdp_height_motion = self.rdp_height.clone();
        let viewport_motion = self.viewport.clone();
        let area_motion = self.drawing_area.clone();
        let config_motion = self.config.clone();
        let last_pos_motion = last_pos.clone();

        let view_only = self.view_only.clone();

        motion_controller.connect_motion(move |_controller, x, y| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let using_ironrdp = *is_ironrdp.borrow();

            if super::types::input_allowed(embedded, current_state, view_only.get()) {
                let widget_w = f64::from(*width_motion.borrow());
                let widget_h = f64::from(*height_motion.borrow());
                let rdp_w = f64::from(*rdp_width_motion.borrow());
                let rdp_h = f64::from(*rdp_height_motion.borrow());

                let (rdp_x, rdp_y) = crate::embedded_rdp::ui::widget_to_rdp(
                    &viewport_motion,
                    &area_motion,
                    &config_motion,
                    (x, y),
                    (widget_w, widget_h),
                    (rdp_w, rdp_h),
                );
                // Keep the pointer position current so a GTK cancel or an
                // unpaired release frees held buttons where the pointer is, not
                // where the press began.
                last_pos_motion.set((
                    crate::utils::coord_to_u16(rdp_x),
                    crate::utils::coord_to_u16(rdp_y),
                ));
                let buttons = *button_state_motion.borrow();

                if using_ironrdp {
                    if let Some(ref tx) = *ironrdp_tx.borrow() {
                        let _ = tx.send(RdpClientCommand::PointerEvent {
                            x: crate::utils::coord_to_u16(rdp_x),
                            y: crate::utils::coord_to_u16(rdp_y),
                            buttons,
                        });
                    }
                } else if let Some(ref thread) = *freerdp_thread.borrow() {
                    let _ = thread.send_command(RdpCommand::MouseEvent {
                        x: crate::utils::coord_to_i32(rdp_x),
                        y: crate::utils::coord_to_i32(rdp_y),
                        button: u32::from(buttons),
                        pressed: false,
                    });
                }
            }
        });

        self.drawing_area.add_controller(motion_controller);

        // Mouse click handler with coordinate transformation
        let click_controller = GestureClick::new();
        click_controller.set_button(0);
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        let freerdp_thread = self.freerdp_thread.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();
        let button_state_press = button_state.clone();
        let held_press = held_gtk.clone();
        let last_pos_press = last_pos.clone();
        let width_press = self.width.clone();
        let height_press = self.height.clone();
        let rdp_width_press = self.rdp_width.clone();
        let rdp_height_press = self.rdp_height.clone();
        let viewport_press = self.viewport.clone();
        let area_press = self.drawing_area.clone();
        let config_press = self.config.clone();
        let drawing_area_press = self.drawing_area.clone();

        let view_only = self.view_only.clone();

        click_controller.connect_pressed(move |gesture, _n_press, x, y| {
            // Grab focus on click to receive keyboard events
            drawing_area_press.grab_focus();

            // A touch at Actual Size pans; a tap is sent by the viewport.
            if viewport_press.owns_touch(gesture) {
                return;
            }

            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let using_ironrdp = *is_ironrdp.borrow();

            if super::types::input_allowed(embedded, current_state, view_only.get()) {
                let button = gesture.current_button();
                if !super::ui::is_forwarded_button(button) {
                    return;
                }
                held_press.set(held_press.get() | (1 << button));

                let widget_w = f64::from(*width_press.borrow());
                let widget_h = f64::from(*height_press.borrow());
                let rdp_w = f64::from(*rdp_width_press.borrow());
                let rdp_h = f64::from(*rdp_height_press.borrow());

                let (rdp_x, rdp_y) = crate::embedded_rdp::ui::widget_to_rdp(
                    &viewport_press,
                    &area_press,
                    &config_press,
                    (x, y),
                    (widget_w, widget_h),
                    (rdp_w, rdp_h),
                );

                // Convert GTK button to RDP button mask
                last_pos_press.set((
                    crate::utils::coord_to_u16(rdp_x),
                    crate::utils::coord_to_u16(rdp_y),
                ));
                let button_bit = crate::embedded_rdp::ui::gtk_button_to_rdp_mask(button);
                let buttons = *button_state_press.borrow() | button_bit;
                *button_state_press.borrow_mut() = buttons;

                if using_ironrdp {
                    if let Some(ref tx) = *ironrdp_tx.borrow() {
                        let rdp_button = crate::embedded_rdp::ui::gtk_button_to_rdp_button(button);
                        let _ = tx.send(RdpClientCommand::MouseButtonPress {
                            x: crate::utils::coord_to_u16(rdp_x),
                            y: crate::utils::coord_to_u16(rdp_y),
                            button: rdp_button,
                        });
                    }
                } else if let Some(ref thread) = *freerdp_thread.borrow() {
                    let _ = thread.send_command(RdpCommand::MouseEvent {
                        x: crate::utils::coord_to_i32(rdp_x),
                        y: crate::utils::coord_to_i32(rdp_y),
                        button,
                        pressed: true,
                    });
                }
            }
        });

        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        let freerdp_thread = self.freerdp_thread.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();
        let button_state_release = button_state.clone();
        let held_release = held_gtk.clone();
        let width_release = self.width.clone();
        let height_release = self.height.clone();
        let rdp_width_release = self.rdp_width.clone();
        let rdp_height_release = self.rdp_height.clone();
        let viewport_release = self.viewport.clone();
        let area_release = self.drawing_area.clone();
        let config_release = self.config.clone();

        let view_only = self.view_only.clone();

        click_controller.connect_released(move |gesture, _n_press, x, y| {
            if viewport_release.owns_touch(gesture) {
                return;
            }
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let using_ironrdp = *is_ironrdp.borrow();

            if super::types::input_allowed(embedded, current_state, view_only.get()) {
                let button = gesture.current_button();
                if !super::ui::is_forwarded_button(button) {
                    return;
                }
                held_release.set(held_release.get() & !(1 << button));

                let widget_w = f64::from(*width_release.borrow());
                let widget_h = f64::from(*height_release.borrow());
                let rdp_w = f64::from(*rdp_width_release.borrow());
                let rdp_h = f64::from(*rdp_height_release.borrow());

                let (rdp_x, rdp_y) = crate::embedded_rdp::ui::widget_to_rdp(
                    &viewport_release,
                    &area_release,
                    &config_release,
                    (x, y),
                    (widget_w, widget_h),
                    (rdp_w, rdp_h),
                );

                let button_bit = crate::embedded_rdp::ui::gtk_button_to_rdp_mask(button);
                let buttons = *button_state_release.borrow() & !button_bit;
                *button_state_release.borrow_mut() = buttons;

                if using_ironrdp {
                    if let Some(ref tx) = *ironrdp_tx.borrow() {
                        let rdp_button = crate::embedded_rdp::ui::gtk_button_to_rdp_button(button);
                        let _ = tx.send(RdpClientCommand::MouseButtonRelease {
                            x: crate::utils::coord_to_u16(rdp_x),
                            y: crate::utils::coord_to_u16(rdp_y),
                            button: rdp_button,
                        });
                    }
                } else if let Some(ref thread) = *freerdp_thread.borrow() {
                    let _ = thread.send_command(RdpCommand::MouseEvent {
                        x: crate::utils::coord_to_i32(rdp_x),
                        y: crate::utils::coord_to_i32(rdp_y),
                        button,
                        pressed: false,
                    });
                }
            }
        });

        // GTK ends a press with `cancel` or `unpaired-release` when the pointer
        // moves while a side button is held or another controller claims the
        // sequence; `released` is not sent then. Release what was forwarded.
        {
            let ctx = ReleaseCtx {
                held: held_gtk.clone(),
                last_pos: last_pos.clone(),
                button_state: button_state.clone(),
                is_ironrdp: self.is_ironrdp.clone(),
                freerdp_thread: self.freerdp_thread.clone(),
                ironrdp_tx: self.ironrdp_command_tx.clone(),
            };
            let on_cancel = ctx.clone();
            click_controller.connect_cancel(move |_, _| on_cancel.release(None));
            click_controller.connect_unpaired_release(move |_, _, _, button, _| {
                ctx.release(Some(button));
            });
        }
        self.drawing_area.add_controller(click_controller);

        // A touch that did not pan at Actual Size is a tap: click where it landed.
        {
            let state = self.state.clone();
            let is_embedded = self.is_embedded.clone();
            let is_ironrdp = self.is_ironrdp.clone();
            let ironrdp_tx = self.ironrdp_command_tx.clone();
            let view_only = self.view_only.clone();
            let (width, height) = (self.width.clone(), self.height.clone());
            let (rdp_width, rdp_height) = (self.rdp_width.clone(), self.rdp_height.clone());
            let viewport = self.viewport.clone();
            let area = self.drawing_area.clone();
            let config = self.config.clone();
            self.viewport.connect_tap(move |x, y| {
                if !super::types::input_allowed(
                    *is_embedded.borrow(),
                    *state.borrow(),
                    view_only.get(),
                ) || !*is_ironrdp.borrow()
                {
                    return;
                }
                let (rdp_x, rdp_y) = crate::embedded_rdp::ui::widget_to_rdp(
                    &viewport,
                    &area,
                    &config,
                    (x, y),
                    (f64::from(*width.borrow()), f64::from(*height.borrow())),
                    (
                        f64::from(*rdp_width.borrow()),
                        f64::from(*rdp_height.borrow()),
                    ),
                );
                if let Some(ref tx) = *ironrdp_tx.borrow() {
                    let (x, y) = (
                        crate::utils::coord_to_u16(rdp_x),
                        crate::utils::coord_to_u16(rdp_y),
                    );
                    let _ = tx.send(RdpClientCommand::MouseButtonPress { x, y, button: 1 });
                    let _ = tx.send(RdpClientCommand::MouseButtonRelease { x, y, button: 1 });
                }
            });
        }

        // Mouse scroll handler for wheel events
        let scroll_controller = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();

        let view_only = self.view_only.clone();

        scroll_controller.connect_scroll(move |controller, dx, dy| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();
            let using_ironrdp = *is_ironrdp.borrow();

            if super::types::input_allowed(embedded, current_state, view_only.get())
                && using_ironrdp
                && let Some(ref tx) = *ironrdp_tx.borrow()
            {
                // In GTK4 on Wayland, controller.unit() differentiates discrete wheel
                // clicks from smooth touchpad pixels.
                let multiplier = match controller.unit() {
                    gtk4::gdk::ScrollUnit::Wheel => 120.0,
                    _ => 6.0,
                };
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "clamped wheel delta comfortably fits i16"
                )]
                let v_delta = (-dy * multiplier).clamp(-240.0, 240.0) as i16;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "clamped wheel delta comfortably fits i16"
                )]
                let h_delta = (dx * multiplier).clamp(-240.0, 240.0) as i16;
                if v_delta != 0 || h_delta != 0 {
                    let _ = tx.send(RdpClientCommand::WheelEvent {
                        horizontal: h_delta,
                        vertical: v_delta,
                    });
                }
            }

            gdk::glib::Propagation::Proceed
        });

        self.drawing_area.add_controller(scroll_controller);
    }

    /// Sets up keyboard and mouse input handlers (fallback when rdp-embedded is disabled)
    #[cfg(not(feature = "rdp-embedded"))]
    pub(super) fn setup_input_handlers(&self) {
        // Simplified handlers for FreeRDP-only mode
        let key_controller = EventControllerKey::new();
        let state = self.state.clone();
        let is_embedded = self.is_embedded.clone();
        let freerdp_thread = self.freerdp_thread.clone();

        let view_only = self.view_only.clone();

        key_controller.connect_key_pressed(move |_controller, keyval, _keycode, _modifier| {
            let current_state = *state.borrow();
            let embedded = *is_embedded.borrow();

            if super::types::input_allowed(embedded, current_state, view_only.get()) {
                if let Some(ref thread) = *freerdp_thread.borrow() {
                    let _ = thread.send_command(RdpCommand::KeyEvent {
                        keyval: keyval.into_glib(),
                        pressed: true,
                    });
                }
            }

            gdk::glib::Propagation::Proceed
        });

        self.drawing_area.add_controller(key_controller);

        // Expose a "release everything held" hook so turning View Only on while
        // the operator is mid-press releases the held keys and mouse buttons on
        // the remote session instead of leaving them stuck (issue #450, review).
        #[cfg(feature = "rdp-embedded")]
        {
            let held_pressed_keys = pressed_keys.clone();
            let held_button_state = button_state.clone();
            let held_is_ironrdp = self.is_ironrdp.clone();
            let held_freerdp = self.freerdp_thread.clone();
            let held_ironrdp_tx = self.ironrdp_command_tx.clone();
            let held_buttons = ReleaseCtx {
                held: held_gtk.clone(),
                last_pos: last_pos.clone(),
                button_state: button_state.clone(),
                is_ironrdp: self.is_ironrdp.clone(),
                freerdp_thread: self.freerdp_thread.clone(),
                ironrdp_tx: self.ironrdp_command_tx.clone(),
            };
            *self.release_held_input.borrow_mut() = Some(Box::new(move || {
                release_all_keys(
                    &held_pressed_keys,
                    *held_is_ironrdp.borrow(),
                    &held_freerdp,
                    &held_ironrdp_tx,
                );
                held_buttons.release(None);
                if *held_button_state.borrow() != 0 {
                    *held_button_state.borrow_mut() = 0;
                    if *held_is_ironrdp.borrow() {
                        if let Some(ref tx) = *held_ironrdp_tx.borrow() {
                            let _ = tx.send(RdpClientCommand::PointerEvent {
                                x: 0,
                                y: 0,
                                buttons: 0,
                            });
                        }
                    } else if let Some(ref thread) = *held_freerdp.borrow() {
                        let _ = thread.send_command(RdpCommand::MouseEvent {
                            x: 0,
                            y: 0,
                            button: 0,
                            pressed: false,
                        });
                    }
                }
            }));
        }
    }
}

#[cfg(all(test, feature = "rdp-embedded"))]
mod tests {
    use super::buttons_to_release;

    #[test]
    fn releases_only_the_requested_held_button() {
        let held = (1u16 << 1) | (1 << 8);
        assert_eq!(buttons_to_release(held, Some(8)), vec![8]);
    }

    #[test]
    fn releases_every_held_button_for_none_in_forwarded_order() {
        let held = (1u16 << 9) | (1 << 1) | (1 << 3);
        assert_eq!(buttons_to_release(held, None), vec![1, 3, 9]);
    }

    #[test]
    fn releases_nothing_when_nothing_is_held() {
        assert!(buttons_to_release(0, None).is_empty());
        assert!(buttons_to_release(0, Some(1)).is_empty());
    }

    #[test]
    fn ignores_a_requested_button_that_is_not_held() {
        let held = 1u16 << 1;
        assert!(buttons_to_release(held, Some(8)).is_empty());
    }

    #[test]
    fn ignores_held_bits_of_buttons_that_are_not_forwarded() {
        assert!(buttons_to_release(1u16 << 4, None).is_empty());
    }
}
