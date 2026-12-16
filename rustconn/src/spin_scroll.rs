//! The scroll wheel scrolls the page, never the number in a field.
//!
//! GTK gives every `SpinButton` a scroll controller that steps its value.
//! In a dialog that scrolls (the connection editor, Settings, templates), a
//! field passing under the pointer while the user scrolls the page took the
//! wheel instead: the page stopped and the field's value changed, which for a
//! port meant a connection silently saved with another port.
//!
//! A scroll controller on the window cannot stop this. A dialog's modal grab
//! starts event propagation inside the window, so the window's own
//! controllers never see the wheel. Each spin button therefore gets its own
//! capture-phase scroll controller ([`guard`]). It runs before the button's
//! controller, scrolls the page that holds the button and stops the event,
//! focused or not. Typing and the arrow keys still change the value.
//!
//! [`install`] guards the spin buttons of every toplevel window: when the
//! window is shown, and again once it has settled (pages are built lazily).
//! A dialog shown over a window is walked when it appears. A field the walks
//! missed is guarded when it takes focus, which is the moment the wheel would
//! start changing it.

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::{AdwApplicationWindowExt, AdwWindowExt};

/// CSS class marking a window or spin button already handled.
const HOOKED: &str = "rustconn-wheel-hooked";

/// Guards the spin buttons of every toplevel window, open now or later.
pub fn install() {
    let toplevels = gtk4::Window::toplevels();
    attach_range(&toplevels, 0, toplevels.n_items());
    toplevels.connect_items_changed(|toplevels, position, _removed, added| {
        attach_range(toplevels, position, position + added);
    });
}

fn attach_range(toplevels: &gtk4::gio::ListModel, from: u32, to: u32) {
    for index in from..to {
        if let Some(window) = toplevels.item(index).and_downcast::<gtk4::Window>() {
            attach(&window);
        }
    }
}

fn attach(window: &gtk4::Window) {
    if window.has_css_class(HOOKED) {
        return;
    }
    window.add_css_class(HOOKED);
    window.connect_map(|window| {
        guard_all(window);
        let window = window.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            if let Some(window) = window.upgrade() {
                guard_all(&window);
            }
        });
    });
    window.connect_focus_widget_notify(|window| {
        if let Some(spin) = GtkWindowExt::focus(window)
            .and_then(|focus| focus.ancestor(gtk4::SpinButton::static_type()))
            .and_downcast::<gtk4::SpinButton>()
        {
            guard(&spin);
        }
    });
    // An `adw::Dialog` is a widget inside its window, not a window of its own,
    // and the window is mapped long before the dialog is shown, so the walks
    // above never reach it. Without this the first wheel step over a field of
    // a dialog still changed its value (the focus fallback only guards a field
    // once that step has given it focus).
    if let Some(window) = window.downcast_ref::<adw::ApplicationWindow>() {
        window.connect_visible_dialog_notify(|window| guard_dialog(window.visible_dialog()));
    } else if let Some(window) = window.downcast_ref::<adw::Window>() {
        window.connect_visible_dialog_notify(|window| guard_dialog(window.visible_dialog()));
    }
}

/// Guards the spin buttons of `dialog`, now and once it has settled.
fn guard_dialog(dialog: Option<adw::Dialog>) {
    let Some(dialog) = dialog else {
        return;
    };
    guard_all(&dialog);
    let dialog = dialog.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
        if let Some(dialog) = dialog.upgrade() {
            guard_all(&dialog);
        }
    });
}

/// Guards every spin button inside `root`.
fn guard_all(root: &impl IsA<gtk4::Widget>) {
    let mut child = root.as_ref().first_child();
    while let Some(widget) = child {
        if let Some(spin) = widget.downcast_ref::<gtk4::SpinButton>() {
            guard(spin);
        } else {
            guard_all(&widget);
        }
        child = widget.next_sibling();
    }
}

/// Gives `spin` a capture-phase scroll controller that scrolls the page
/// instead of the value. Safe to call more than once.
pub fn guard(spin: &gtk4::SpinButton) {
    if spin.has_css_class(HOOKED) {
        return;
    }
    spin.add_css_class(HOOKED);
    let controller = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
    controller.connect_scroll(|controller, dx, dy| {
        if let Some(page) = controller
            .widget()
            .and_then(|spin| spin.ancestor(gtk4::ScrolledWindow::static_type()))
            .and_downcast::<gtk4::ScrolledWindow>()
        {
            let wheel = controller.unit() == gtk4::gdk::ScrollUnit::Wheel;
            scroll_by(&page.hadjustment(), dx, wheel);
            scroll_by(&page.vadjustment(), dy, wheel);
        }
        glib::Propagation::Stop
    });
    spin.add_controller(controller);
}

/// Moves `adjustment` by `delta`: pixels for a touchpad, or wheel clicks
/// turned into pixels the way `GtkScrolledWindow` does.
fn scroll_by(adjustment: &gtk4::Adjustment, delta: f64, wheel: bool) {
    if delta == 0.0 {
        return;
    }
    adjustment.set_value(adjustment.value() + pixels(delta, adjustment.page_size(), wheel));
}

/// One wheel click scrolls `page_size^(2/3)` pixels, as in GTK's own
/// scrolled window; a touchpad reports pixels already.
fn pixels(delta: f64, page_size: f64, wheel: bool) -> f64 {
    if wheel {
        delta * page_size.powf(2.0 / 3.0)
    } else {
        delta
    }
}

#[cfg(test)]
mod tests {
    use super::pixels;

    #[test]
    fn a_wheel_click_scrolls_like_a_scrolled_window() {
        assert!((pixels(1.0, 1000.0, true) - 100.0).abs() < 1e-9);
        assert!((pixels(-2.0, 1000.0, true) + 200.0).abs() < 1e-9);
        assert!((pixels(7.5, 1000.0, false) - 7.5).abs() < 1e-9);
    }
}
