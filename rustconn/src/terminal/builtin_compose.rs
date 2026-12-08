//! The "Compose dead keys in RustConn" switch (issue #486).
//!
//! Plasma Keyboard composes nothing for a field that says it is a terminal,
//! which every VTE terminal does, and GTK 4.20 and later leaves composing to
//! the desktop's input method under Wayland. So in a terminal `¨` then `o`
//! types `o`. `gtk-im-module = simple` makes GTK compose by itself. It turns off
//! IBus and Fcitx for the whole application, which is why the switch is opt-in.
//!
//! `GtkIMMulticontext` reads `GTK_IM_MODULE` first and the `gtk-im-module`
//! property second, and listens for changes of the property, so setting it at
//! run time should also switch terminals that are already open. A
//! `GTK_IM_MODULE` in the environment wins and this switch then does nothing.

use std::cell::RefCell;

/// The module GTK composes with on its own.
const SIMPLE: &str = "simple";

/// A value of `gtk-im-module`, which can also be unset (`ImModule(None)`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ImModule(Option<String>);

impl ImModule {
    fn simple() -> Self {
        Self(Some(SIMPLE.to_owned()))
    }
}

thread_local! {
    /// `gtk-im-module` as it was before the switch first replaced it (what the
    /// desktop or the portal had set, often `None`), so turning the switch off
    /// puts that back instead of clearing it. `None` while not overridden.
    static ORIGINAL: RefCell<Option<ImModule>> = const { RefCell::new(None) };
}

/// What `gtk-im-module` must become, if it must change.
///
/// `current` is its present value and `original` the remembered value from
/// before the first override. Returns the new value to set, or `None` when
/// nothing is to be done. Pure so the sequence can be tested without a display.
fn next_module(
    enabled: bool,
    original: &mut Option<ImModule>,
    current: Option<String>,
) -> Option<ImModule> {
    if enabled {
        if original.is_some() {
            return None;
        }
        *original = Some(ImModule(current));
        Some(ImModule::simple())
    } else {
        original.take()
    }
}

/// Makes GTK compose dead keys and Compose sequences itself instead of the
/// desktop's input method, or puts the previous module back.
///
/// Linux only: macOS composes through the Quartz module and is never
/// overridden. Call it at startup and whenever the setting is saved.
pub(crate) fn apply_builtin_compose(enabled: bool) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    let current = settings.gtk_im_module().map(String::from);
    let change = ORIGINAL.with_borrow_mut(|original| next_module(enabled, original, current));
    if let Some(module) = change {
        tracing::info!(module = ?module.0, "Changed gtk-im-module (compose dead keys setting)");
        settings.set_gtk_im_module(module.0.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_it_on_and_off_restores_what_the_desktop_had_set() {
        let mut original = None;
        assert_eq!(
            next_module(true, &mut original, Some("ibus".into())),
            Some(ImModule::simple())
        );
        // Saving Settings again while it is on changes nothing.
        assert_eq!(
            next_module(true, &mut original, Some("simple".into())),
            None
        );
        assert_eq!(
            next_module(false, &mut original, Some("simple".into())),
            Some(ImModule(Some("ibus".to_owned())))
        );
        assert_eq!(next_module(false, &mut original, None), None);
    }

    #[test]
    fn an_unset_module_is_put_back_unset() {
        let mut original = None;
        next_module(true, &mut original, None);
        assert_eq!(
            next_module(false, &mut original, Some("simple".into())),
            Some(ImModule(None))
        );
    }

    #[test]
    fn off_without_an_override_touches_nothing() {
        assert_eq!(next_module(false, &mut None, Some("ibus".into())), None);
    }
}
