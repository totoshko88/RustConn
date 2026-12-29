//! Toast notification system using libadwaita
//!
//! Wraps `adw::ToastOverlay` to provide a simple interface for showing notifications.
//! Supports standard toast types (info, success, warning, error) and actions.
//! Also home to [`plain_banner`], so both plain-text constructors live together.
//!
//! # Accessibility
//!
//! Toast notifications are automatically announced by screen readers via
//! libadwaita's built-in accessibility support.

use adw::prelude::*;
use gtk4 as gui;
use gui::glib;
use libadwaita as adw;

/// Builds a toast whose title is shown as plain text.
///
/// `adw::Toast` parses its title as Pango markup by default (`use-markup` is
/// true), so a connection, tunnel, script or shared-folder name containing `&`
/// or `<` would render an empty toast, and `<b>x</b>` would render as bold.
/// Every toast in this crate is built here so caller text is never markup.
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "the one sanctioned adw::Toast constructor: it turns use-markup off"
)]
pub fn plain_toast(message: &str) -> adw::Toast {
    adw::Toast::builder()
        .title(message)
        .use_markup(false)
        .build()
}

/// Builds a banner whose title is shown as plain text.
///
/// `adw::Banner` parses its title as Pango markup by default, the same trap as
/// [`plain_toast`]: a database path, sync group or error text containing `&` or
/// `<` would break the banner or render as markup. It also gets the layout that
/// keeps a wrapped banner off the content below it. Every banner in this crate is
/// built here; set the text later with `set_title`, which keeps the flag.
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "the one sanctioned adw::Banner constructor: it turns use-markup off"
)]
pub fn plain_banner(title: &str) -> adw::Banner {
    adw::Banner::builder()
        .title(title)
        .use_markup(false)
        .layout_manager(&crate::banner_layout::BannerLayout::default())
        .build()
}

/// Seconds an error toast stays up (same as the ad hoc 10 s toasts elsewhere).
const ERROR_TOAST_TIMEOUT_SECS: u32 = 10;

/// Toast message types for styling and semantic meaning
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastType {
    /// Informational message (default)
    Info,
    /// Success message
    Success,
    /// Warning message
    Warning,
    /// Error message
    Error,
}

impl ToastType {
    /// Returns the CSS class for this toast type
    #[must_use]
    pub const fn css_class(&self) -> &'static str {
        match self {
            Self::Info => "toast-info",
            Self::Success => "toast-success",
            Self::Warning => "toast-warning",
            Self::Error => "toast-error",
        }
    }

    /// Returns the icon name for this toast type
    #[must_use]
    pub const fn icon_name(&self) -> &'static str {
        match self {
            Self::Info => "dialog-information-symbolic",
            Self::Success => "object-select-symbolic",
            Self::Warning => "dialog-warning-symbolic",
            Self::Error => "dialog-error-symbolic",
        }
    }

    /// Returns the priority for this toast type
    /// Higher priority toasts are shown first
    #[must_use]
    pub const fn priority(&self) -> adw::ToastPriority {
        match self {
            Self::Info => adw::ToastPriority::Normal,
            Self::Success => adw::ToastPriority::Normal,
            Self::Warning => adw::ToastPriority::High,
            Self::Error => adw::ToastPriority::High,
        }
    }

    /// How long the toast stays up, in seconds. `None` keeps libadwaita's
    /// default (5 s). An error carries the reason a user may need to read or
    /// copy (a failed connection), so it stays twice as long.
    #[must_use]
    const fn timeout_secs(self) -> Option<u32> {
        match self {
            Self::Error => Some(ERROR_TOAST_TIMEOUT_SECS),
            Self::Info | Self::Success | Self::Warning => None,
        }
    }

    /// Applies this type's priority and timeout to `toast`.
    fn apply_to(self, toast: &adw::Toast) {
        toast.set_priority(self.priority());
        if let Some(secs) = self.timeout_secs() {
            toast.set_timeout(secs);
        }
    }

    /// Returns an optional custom title for the toast
    ///
    /// Error and warning toasts get a short prefix so users can quickly
    /// distinguish severity at a glance.
    #[must_use]
    pub fn custom_title(&self) -> Option<String> {
        match self {
            Self::Info | Self::Success => None,
            Self::Warning => Some(crate::i18n::i18n("Warning")),
            Self::Error => Some(crate::i18n::i18n("Error")),
        }
    }
}

/// Toast overlay widget that wraps `adw::ToastOverlay`
pub struct ToastOverlay {
    /// The underlying libadwaita toast overlay
    overlay: adw::ToastOverlay,
}

impl ToastOverlay {
    /// Creates a new toast overlay
    #[must_use]
    pub fn new() -> Self {
        Self {
            overlay: adw::ToastOverlay::new(),
        }
    }

    /// Wraps an overlay the window already owns, so actions running in that
    /// window show their toast there instead of on the main window.
    #[must_use]
    pub fn from_overlay(overlay: adw::ToastOverlay) -> Self {
        Self { overlay }
    }

    /// Returns the overlay widget to add to the UI
    #[must_use]
    pub fn widget(&self) -> &adw::ToastOverlay {
        &self.overlay
    }

    /// Sets the main content of the overlay
    pub fn set_child(&self, child: Option<&impl IsA<gui::Widget>>) {
        self.overlay.set_child(child);
    }

    /// Shows a toast message with default options
    pub fn show_toast(&self, message: &str) {
        let toast = plain_toast(message);
        self.overlay.add_toast(toast);
    }

    /// Shows a typed toast with appropriate priority and custom title
    ///
    /// Uses `adw::ToastPriority` to ensure important messages (warnings, errors)
    /// are shown before less important ones. Applies a custom title prefix
    /// for error/warning toasts to improve scannability.
    pub fn show_toast_with_type(&self, message: &str, toast_type: ToastType) {
        let toast = plain_toast(message);
        toast_type.apply_to(&toast);
        if let Some(title) = toast_type.custom_title() {
            let title_text = format!("{title}: {message}");
            toast.set_custom_title(Some(&Self::build_toast_title_widget(
                &title_text,
                toast_type,
            )));
        }
        self.overlay.add_toast(toast);
    }

    /// Builds a small icon + label widget for custom toast titles
    fn build_toast_title_widget(label_text: &str, toast_type: ToastType) -> gui::Widget {
        let hbox = gui::Box::new(gui::Orientation::Horizontal, 6);
        hbox.set_halign(gui::Align::Center);
        let icon = gui::Image::from_icon_name(toast_type.icon_name());
        icon.set_pixel_size(16);
        // A custom title replaces AdwToast's own, which wraps; wrap here too so a
        // long error reason is not one clipped line.
        let label = gui::Label::builder()
            .label(label_text)
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .max_width_chars(60)
            .xalign(0.0)
            .build();
        icon.set_valign(gui::Align::Start);
        hbox.append(&icon);
        hbox.append(&label);
        hbox.upcast()
    }

    /// Shows a success toast message
    pub fn show_success(&self, message: &str) {
        self.show_toast_with_type(message, ToastType::Success);
    }

    /// Shows a warning toast message (high priority)
    pub fn show_warning(&self, message: &str) {
        self.show_toast_with_type(message, ToastType::Warning);
    }

    /// Shows an error toast message (high priority)
    pub fn show_error(&self, message: &str) {
        self.show_toast_with_type(message, ToastType::Error);
    }
}

impl Default for ToastOverlay {
    fn default() -> Self {
        Self::new()
    }
}

/// Shows a typed toast with an action button on a window
///
/// Like [`show_toast_on_window`] but adds a clickable button that triggers
/// the given action. Useful for "open Settings" or "retry" scenarios.
pub fn show_toast_with_action_on_window(
    window: &impl IsA<gui::Window>,
    message: &str,
    button_label: &str,
    action_name: &str,
    toast_type: ToastType,
) {
    let build_toast = |overlay: &adw::ToastOverlay| {
        let toast = plain_toast(message);
        toast_type.apply_to(&toast);
        toast.set_button_label(Some(button_label));
        toast.set_action_name(Some(action_name));
        overlay.add_toast(toast);
    };

    if let Some(child) = window.child()
        && let Some(overlay) = find_toast_overlay(&child)
    {
        build_toast(&overlay);
        return;
    }

    let widget = window.as_ref().upcast_ref::<gui::Widget>();
    if let Some(overlay) = find_toast_overlay(widget) {
        build_toast(&overlay);
        return;
    }

    // Fallback without action button
    show_toast_on_window(window, message, toast_type);
}

/// Helper function to show a toast on a window
///
/// Tries to find an `adw::ToastOverlay` in the window structure. If no overlay
/// is found, falls back to an `adw::AlertDialog` so the message is never lost.
pub fn show_toast_on_window(window: &impl IsA<gui::Window>, message: &str, toast_type: ToastType) {
    // Try window.child() first (works for GtkWindow / AdwApplicationWindow)
    if let Some(child) = window.child()
        && let Some(overlay) = find_toast_overlay(&child)
    {
        let toast = plain_toast(message);
        toast_type.apply_to(&toast);
        overlay.add_toast(toast);
        return;
    }

    // For adw::Window (dialogs) — walk the widget tree directly via first_child()
    // since adw::Window.child() may return None while content is set via set_content()
    let widget = window.as_ref().upcast_ref::<gui::Widget>();
    if let Some(overlay) = find_toast_overlay(widget) {
        let toast = plain_toast(message);
        toast_type.apply_to(&toast);
        overlay.add_toast(toast);
        return;
    }

    // Fallback: show an AlertDialog so the user still sees the message
    tracing::warn!(toast_message = %message, "ToastOverlay not found, falling back to AlertDialog");
    let heading = toast_type
        .custom_title()
        .unwrap_or_else(|| crate::i18n::i18n("Info"));
    let dialog = adw::AlertDialog::new(Some(&heading), Some(message));
    dialog.add_response("ok", &crate::i18n::i18n("OK"));
    dialog.set_default_response(Some("ok"));
    dialog.present(Some(widget));
}

/// Helper to recursively find a `ToastOverlay` in the widget tree
///
/// Walks the tree using `first_child()` / `next_sibling()` which works
/// regardless of internal `adw::ApplicationWindow` wrapper widgets.
fn find_toast_overlay(widget: &gui::Widget) -> Option<adw::ToastOverlay> {
    if let Some(overlay) = widget.downcast_ref::<adw::ToastOverlay>() {
        return Some(overlay.clone());
    }

    // Walk children: GTK4 uses first_child / next_sibling linked list
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(found) = find_toast_overlay(&c) {
            return Some(found);
        }
        child = c.next_sibling();
    }

    None
}

/// Shows an informational toast whose button runs `on_click`.
///
/// For a call to action that is not a named action, on the application's
/// active window. Without an active window or toast overlay nothing is shown and the notice is
/// logged.
pub fn show_info_toast_with_button_on_active_window(
    message: &str,
    button_label: &str,
    on_click: impl Fn(&gui::Window) + 'static,
) {
    let window = gui::gio::Application::default()
        .and_then(|app| app.downcast::<gui::Application>().ok())
        .and_then(|app| app.active_window());
    let Some(window) = window else {
        tracing::warn!(toast_message = %message, "No active window, cannot show toast");
        return;
    };
    let overlay = window.child().and_then(|child| find_toast_overlay(&child));
    let Some(overlay) = overlay else {
        tracing::warn!(toast_message = %message, "No toast overlay, cannot show toast");
        return;
    };
    let toast = plain_toast(message);
    ToastType::Info.apply_to(&toast);
    toast.set_button_label(Some(button_label));
    toast.connect_button_clicked(move |_| on_click(&window));
    overlay.add_toast(toast);
}

/// Helper to show an Undo toast on a window
///
/// Undo is a shortcut for `win.undo-delete`. The deleted item stays in the
/// trash after the toast closes, where the sidebar's Trash row can still
/// restore it; only Empty Trash makes the deletion permanent and removes the
/// credential from the password vault (issue #263).
pub fn show_undo_toast_on_window(
    window: &impl IsA<gui::Window>,
    message: &str,
    action_target: &str,
) {
    if let Some(child) = window.child()
        && let Some(overlay) = find_toast_overlay(&child)
    {
        let toast = plain_toast(message);
        toast.set_button_label(Some(&crate::i18n::i18n("Undo")));
        toast.set_action_name(Some("win.undo-delete"));
        toast.set_action_target_value(Some(&glib::Variant::from(action_target)));

        overlay.add_toast(toast);
    }
}

/// An Undo toast for several deleted items at once: `win.undo-delete-many`
/// restores every item named in `action_target` (see
/// `sidebar::trash::restore_many_target`).
pub fn show_undo_many_toast_on_window(
    window: &impl IsA<gui::Window>,
    message: &str,
    action_target: &str,
) {
    if let Some(child) = window.child()
        && let Some(overlay) = find_toast_overlay(&child)
    {
        let toast = plain_toast(message);
        toast.set_button_label(Some(&crate::i18n::i18n("Undo")));
        toast.set_action_name(Some("win.undo-delete-many"));
        toast.set_action_target_value(Some(&glib::Variant::from(action_target)));
        overlay.add_toast(toast);
    }
}

/// Helper to show a missing CLI tool toast
///
/// In a sandbox (snap or Flatpak), adds an "Install" button that opens the
/// Components dialog. Outside a sandbox, shows a plain error toast.
pub fn show_missing_cli_toast(window: &impl IsA<gui::Window>, message: &str) {
    if let Some(child) = window.child()
        && let Some(overlay) = find_toast_overlay(&child)
    {
        let toast = plain_toast(message);
        ToastType::Error.apply_to(&toast);
        let title_text = format!("{}: {}", crate::i18n::i18n("Error"), message);
        toast.set_custom_title(Some(&ToastOverlay::build_toast_title_widget(
            &title_text,
            ToastType::Error,
        )));
        if rustconn_core::is_sandboxed() {
            toast.set_button_label(Some(&crate::i18n::i18n("Install")));
            toast.set_action_name(Some("win.flatpak-components"));
        }
        overlay.add_toast(toast);
        return;
    }

    show_toast_on_window(window, message, ToastType::Error);
}

/// Shows an error toast on the currently active application window.
///
/// Useful in callbacks (e.g. VTE `spawn_async`) where no window reference
/// is available. Falls back to a log message if no active window is found.
pub fn show_error_toast_on_active_window(message: &str) {
    let Some(app) = gui::gio::Application::default() else {
        tracing::warn!(toast_message = %message, "No default application, cannot show toast");
        return;
    };
    let Some(gtk_app) = app.downcast_ref::<gui::Application>() else {
        tracing::warn!(toast_message = %message, "Application is not a GtkApplication");
        return;
    };
    let Some(window) = gtk_app.active_window() else {
        tracing::warn!(toast_message = %message, "No active window, cannot show toast");
        return;
    };
    show_toast_on_window(&window, message, ToastType::Error);
}

/// Shows a warning toast on the application's active window.
///
/// Like [`show_error_toast_on_active_window`] but with warning styling — for a
/// transient problem the user should notice without it blocking anything (e.g.
/// part of a session restore referring to connections that were since deleted).
/// Falls back to a log message if no active window is found.
pub fn show_warning_toast_on_active_window(message: &str) {
    let Some(app) = gui::gio::Application::default() else {
        tracing::warn!(toast_message = %message, "No default application, cannot show toast");
        return;
    };
    let Some(gtk_app) = app.downcast_ref::<gui::Application>() else {
        tracing::warn!(toast_message = %message, "Application is not a GtkApplication");
        return;
    };
    let Some(window) = gtk_app.active_window() else {
        tracing::warn!(toast_message = %message, "No active window, cannot show toast");
        return;
    };
    show_toast_on_window(&window, message, ToastType::Warning);
}

/// Shows an informational toast on the application's active window.
///
/// Like [`show_error_toast_on_active_window`] but with informational styling —
/// for transient, non-error notices (e.g. "already running in an external
/// window") raised from a callback with no window reference. Falls back to a
/// log message if no active window is found.
pub fn show_info_toast_on_active_window(message: &str) {
    let Some(app) = gui::gio::Application::default() else {
        tracing::warn!(toast_message = %message, "No default application, cannot show toast");
        return;
    };
    let Some(gtk_app) = app.downcast_ref::<gui::Application>() else {
        tracing::warn!(toast_message = %message, "Application is not a GtkApplication");
        return;
    };
    let Some(window) = gtk_app.active_window() else {
        tracing::warn!(toast_message = %message, "No active window, cannot show toast");
        return;
    };
    show_toast_on_window(&window, message, ToastType::Info);
}

/// Shows a warning toast with an action button on the active window.
///
/// Like [`show_warning_toast_on_active_window`] but the toast carries a
/// clickable button wired to `action_name` (e.g. `win.settings`). Lets a
/// transient notice stay short — the call-to-action lives in the button, not
/// in a long sentence the single-line toast would ellipsize. Falls back to a
/// log message if no active window is found.
pub fn show_warning_toast_with_action_on_active_window(
    message: &str,
    button_label: &str,
    action_name: &str,
) {
    let Some(app) = gui::gio::Application::default() else {
        tracing::warn!(toast_message = %message, "No default application, cannot show toast");
        return;
    };
    let Some(gtk_app) = app.downcast_ref::<gui::Application>() else {
        tracing::warn!(toast_message = %message, "Application is not a GtkApplication");
        return;
    };
    let Some(window) = gtk_app.active_window() else {
        tracing::warn!(toast_message = %message, "No active window, cannot show toast");
        return;
    };
    show_toast_with_action_on_window(
        &window,
        message,
        button_label,
        action_name,
        ToastType::Warning,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_errors_outlive_the_default_timeout() {
        assert_eq!(ToastType::Error.timeout_secs(), Some(10));
        assert_eq!(ToastType::Info.timeout_secs(), None);
        assert_eq!(ToastType::Success.timeout_secs(), None);
        assert_eq!(ToastType::Warning.timeout_secs(), None);
    }
}
