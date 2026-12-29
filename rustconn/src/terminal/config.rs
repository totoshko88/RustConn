//! Terminal configuration
//!
//! This module handles VTE terminal appearance and behavior configuration.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use rustconn_core::config::TerminalSettings;
use rustconn_core::models::{BackspaceSends, ConnectionThemeOverride, DeleteSends};
use rustconn_core::terminal_themes::{Color, TerminalTheme};
use vte4::prelude::*;
use vte4::{CursorBlinkMode, CursorShape, EraseBinding, Terminal};

/// Configures terminal with specific settings
pub fn configure_terminal_with_settings(terminal: &Terminal, settings: &TerminalSettings) {
    // Cursor settings
    let cursor_blink = match settings.cursor_blink.as_str() {
        "On" => CursorBlinkMode::On,
        "Off" => CursorBlinkMode::Off,
        "System" => CursorBlinkMode::System,
        _ => CursorBlinkMode::On,
    };
    terminal.set_cursor_blink_mode(cursor_blink);

    let cursor_shape = match settings.cursor_shape.as_str() {
        "Block" => CursorShape::Block,
        "IBeam" => CursorShape::Ibeam,
        "Underline" => CursorShape::Underline,
        _ => CursorShape::Block,
    };
    terminal.set_cursor_shape(cursor_shape);

    // Scrolling behavior
    terminal.set_scroll_on_output(settings.scroll_on_output);
    terminal.set_scroll_on_keystroke(settings.scroll_on_keystroke);
    terminal.set_scrollback_lines(i64::from(settings.scrollback_lines));

    // Input handling
    terminal.set_input_enabled(true);
    terminal.set_allow_hyperlink(settings.allow_hyperlinks);
    terminal.set_mouse_autohide(settings.mouse_autohide);
    apply_erase_bindings(terminal);

    // Fallback scrolling lets VTE scroll the scrollback buffer with the
    // mouse wheel when the running program has NOT requested mouse tracking.
    // Programs that *do* request mouse tracking (mc, htop, vim) receive
    // scroll events directly from VTE regardless of this setting.
    // Always enable so that normal shell sessions can scroll (#121).
    terminal.set_enable_fallback_scrolling(true);

    // Bell
    terminal.set_audible_bell(settings.audible_bell);

    // Copy on select (X11-style auto-copy)
    // The handler re-checks the flag per event, so turning the option off in
    // Preferences applies to tabs that are already open.
    COPY_ON_SELECT.with(|c| c.set(settings.copy_on_select));
    setup_copy_on_select(terminal);

    // OSC 52 clipboard offers from the remote side. Recorded as a global for the
    // same reason as the safe-paste flag below: the filter that reads it runs on
    // the output stream, which has no `TerminalSettings` of its own.
    super::osc52::set_enabled(settings.allow_osc52_clipboard);

    // Wheel → PageUp/PageDown on full-screen programs (Windows ConPTY
    // agents, less, pagers). A global like the flags above: the handler
    // re-checks it per event, so a Preferences change applies to sessions
    // that are already open.
    super::wheel_paging::set_enabled(settings.wheel_pages_on_alt_screen);

    // Stripping application mouse capture from the output stream. A global
    // like the OSC 52 flag above: the filter that reads it runs on the output
    // stream with no `TerminalSettings` at hand, and a Preferences change
    // applies to the streams that are already running.
    super::mouse_capture::set_enabled(settings.disable_app_mouse_capture);

    // Plain right-click menu override while a program captures mouse events.
    // Recorded as a global for the same reason as the flags above: the gesture
    // that reads it fires per press with no `TerminalSettings` at hand, so a
    // Preferences change applies to sessions that are already open.
    RIGHT_CLICK_MENU_WHEN_CAPTURED.with(|flag| flag.set(settings.right_click_menu_when_captured));

    // Ctrl+click link opening follows the same hyperlinks setting; recorded as a
    // global so already-open sessions follow a change, like osc52 above, and
    // this terminal's link regex is added or removed to match.
    super::link_open::set_enabled(terminal, settings.allow_hyperlinks);

    // Record the multi-line-paste confirmation preference so every paste path
    // (Ctrl+V, the context menu, split-view and detached-window paste) reads
    // one global source. Set before the shortcut controller reads it.
    super::safe_paste::set_confirm_multiline_paste(settings.confirm_multiline_paste);

    // Keyboard shortcuts (Copy/Paste + font zoom)
    setup_keyboard_shortcuts(terminal);
    setup_font_zoom(terminal);

    // Wheel → PageUp/PageDown on full-screen programs. Attached per
    // configure call like the font zoom controller above; the handler
    // re-checks the setting per event.
    super::wheel_paging::setup_wheel_paging(terminal);

    // macOS: Option key composed text handler (when option_is_meta is false)
    #[cfg(target_os = "macos")]
    if !settings.option_is_meta {
        setup_macos_option_key_handler(terminal);
    }

    // Context menu (Right click) — attached to the container, NOT the
    // terminal, to avoid interfering with VTE's internal mouse handling.
    // The context menu is set up separately after the terminal is created
    // (see `setup_context_menu`).

    // Colors and font
    setup_colors_with_theme(terminal, &settings.color_theme);
    setup_font_with_settings(terminal, settings);
}

/// Names what Backspace and Delete send instead of letting VTE work it out.
///
/// VTE's default binding is `Auto`, which it resolves by reading `VERASE` out
/// of the termios of the pseudo-terminal it owns — and here it owns none,
/// because RustConn creates the PTY itself (issue
/// [#247](https://github.com/totoshko88/RustConn/issues/247)). Asking anyway is
/// fatal rather than merely wrong: vte 0.84 still reaches
/// `map_erase_binding()`'s `assert(auto_mode != eTTY)` with no descriptor to
/// read, and an assertion in a library is an `abort()` of the whole process, so
/// a single Backspace press took the window down. Naming both bindings keeps
/// that branch unreachable — the mapper answers from the constant and never
/// looks for a PTY.
///
/// The values are the ones VTE would have arrived at itself. `openpty` leaves
/// the Linux default `VERASE = 0x7f` on our PTY, so Backspace sends DEL, which
/// is what the remote side's `stty erase` agrees with; Delete sends the VT220
/// sequence `\e[3~`, VTE's own fallback for it.
///
/// Applies to every terminal RustConn shows, including read-only ones: key
/// mapping happens before VTE checks whether input is enabled.
pub fn apply_erase_bindings(terminal: &Terminal) {
    terminal.set_backspace_binding(DEFAULT_BACKSPACE_BINDING);
    terminal.set_delete_binding(DEFAULT_DELETE_BINDING);
}

/// Backspace sends DEL (`0x7f`) — the value VTE would resolve `VERASE` to on
/// the PTY `openpty` hands us, and what a remote `stty erase` agrees with.
const DEFAULT_BACKSPACE_BINDING: EraseBinding = EraseBinding::AsciiDelete;

/// Delete sends the VT220 sequence `\e[3~` — VTE's own fallback for the key.
const DEFAULT_DELETE_BINDING: EraseBinding = EraseBinding::DeleteSequence;

/// Overrides the erase bindings with a connection's own choice.
///
/// Some remote sides do not accept the defaults [`apply_erase_bindings`]
/// installs: network appliances and older Unix hosts expect `^H` from
/// Backspace and cannot be told otherwise from their end (issue
/// [#271](https://github.com/totoshko88/RustConn/issues/271)). Telnet and SSH
/// sessions therefore let the connection name the byte.
///
/// `Automatic` reproduces [`apply_erase_bindings`] rather than handing
/// `EraseBinding::Auto` back to VTE — see that function for why asking VTE to
/// work it out aborts the process. Call this *after*
/// [`configure_terminal_with_settings`], which would otherwise overwrite the
/// per-connection choice with the defaults.
pub fn apply_erase_mode(terminal: &Terminal, backspace: BackspaceSends, delete: DeleteSends) {
    let (backspace_binding, delete_binding) = erase_bindings_for(backspace, delete);
    terminal.set_backspace_binding(backspace_binding);
    terminal.set_delete_binding(delete_binding);
}

/// Decides which VTE bindings a connection's erase choice means.
///
/// Split out of [`apply_erase_mode`] so the decision can be asserted without a
/// `Terminal`, which needs a display: the whole point of naming the bindings is
/// that neither `Auto` nor `Tty` may ever come out of here (see
/// [`apply_erase_bindings`] for why that aborts the process), and a test that
/// only runs on a developer's desktop does not hold that line.
#[must_use]
pub const fn erase_bindings_for(
    backspace: BackspaceSends,
    delete: DeleteSends,
) -> (EraseBinding, EraseBinding) {
    let backspace_binding = match backspace {
        // `Delete` resolves to the same byte `Automatic` does today, so the two
        // are indistinguishable in a session — deliberately. Keeping `Delete` a
        // named choice pins DEL for the connections that asked for it by name,
        // so if the meaning of `Automatic` ever changes they do not move with it.
        BackspaceSends::Automatic | BackspaceSends::Delete => EraseBinding::AsciiDelete,
        BackspaceSends::Backspace => EraseBinding::AsciiBackspace,
    };
    let delete_binding = match delete {
        DeleteSends::Automatic => EraseBinding::DeleteSequence,
        DeleteSends::Backspace => EraseBinding::AsciiBackspace,
        DeleteSends::Delete => EraseBinding::AsciiDelete,
    };
    (backspace_binding, delete_binding)
}

thread_local! {
    /// Mirrors `TerminalSettings::copy_on_select`; read per selection event.
    static COPY_ON_SELECT: Cell<bool> = const { Cell::new(false) };
    /// Terminals that already have the selection handler connected.
    static COPY_ON_SELECT_WIRED: std::cell::RefCell<Vec<glib::WeakRef<Terminal>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Automatically copies selected text to the clipboard when the user
/// finishes a selection (X11-style "copy on select").
fn setup_copy_on_select(terminal: &Terminal) {
    // Connect once per terminal: this runs again on every settings save.
    let already = COPY_ON_SELECT_WIRED.with(|w| {
        let mut w = w.borrow_mut();
        w.retain(|t| t.upgrade().is_some());
        if w.iter().any(|t| t.upgrade().as_ref() == Some(terminal)) {
            true
        } else {
            w.push(terminal.downgrade());
            false
        }
    });
    if already {
        return;
    }
    let term = terminal.clone();
    terminal.connect_selection_changed(move |_| {
        if COPY_ON_SELECT.with(Cell::get) && term.has_selection() {
            // Use text_selected + clipboard().set_text instead of
            // copy_clipboard_format to avoid the race where VTE clears
            // the selection during reparenting, triggering
            // `gdk_clipboard_write_async: mime_type != NULL`.
            if let Some(text) = term.text_selected(vte4::Format::Text) {
                term.display().clipboard().set_text(&text);
            }
        }
    });
}

/// A clipboard shortcut the terminal handles itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardShortcut {
    Copy,
    Paste,
    SelectAll,
}

/// Which clipboard shortcut, if any, `key` (already Latin, lowercase) with
/// `state` is.
///
/// Everywhere: `Ctrl+Shift+C` / `Ctrl+Shift+V`, the terminal convention that
/// leaves `Ctrl+C` and `Ctrl+V` to the remote program. On macOS also the
/// platform's own `⌘C`, `⌘V` and `⌘A`: GDK reports the Command key as
/// `META_MASK`, and Command never reaches a remote program anyway, so those
/// keys did nothing at all in a session.
fn clipboard_shortcut(key: char, state: gdk::ModifierType) -> Option<ClipboardShortcut> {
    let ctrl_shift = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
    if state.contains(ctrl_shift) {
        return match key {
            'c' => Some(ClipboardShortcut::Copy),
            'v' => Some(ClipboardShortcut::Paste),
            _ => None,
        };
    }
    let command = state.contains(gdk::ModifierType::META_MASK)
        && !state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK);
    if cfg!(target_os = "macos") && command {
        return match key {
            'c' => Some(ClipboardShortcut::Copy),
            'v' => Some(ClipboardShortcut::Paste),
            'a' => Some(ClipboardShortcut::SelectAll),
            _ => None,
        };
    }
    None
}

/// The CUA paste key: `Shift+Insert` pastes the clipboard.
///
/// VTE would take `Shift+Insert` itself and paste the *primary* selection,
/// not the clipboard that `Ctrl+Insert` (and every other copy here) fills, and
/// it would skip the multi-line paste confirmation. `Ctrl+Insert` is left to
/// VTE, which already copies to the clipboard on it.
///
/// Handled here on the terminal, not as a window accelerator: an accelerator
/// would also take the key from embedded RDP, VNC and Web sessions, whose
/// remote side needs it.
fn insert_clipboard_shortcut(key: gdk::Key, state: gdk::ModifierType) -> Option<ClipboardShortcut> {
    // Not `KP_Insert`: with NumLock on, Shift+Numpad0 reports it and must keep
    // typing 0.
    if key != gdk::Key::Insert {
        return None;
    }
    let held = state
        & (gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK);
    (held == gdk::ModifierType::SHIFT_MASK).then_some(ClipboardShortcut::Paste)
}

/// Adds `controller` to `terminal` unless a controller named `name` is already
/// there. `configure_terminal_with_settings` runs on every Settings save and
/// these handlers read their state per event, so a second copy is pure waste.
/// Only `rc-*` names are matched; VTE's own controllers are unnamed.
pub(super) fn add_controller_once(
    terminal: &Terminal,
    name: &str,
    controller: impl IsA<gtk4::EventController>,
) {
    let present = terminal.observe_controllers().into_iter().any(|item| {
        item.ok()
            .and_then(|o| o.downcast::<gtk4::EventController>().ok())
            .is_some_and(|c| c.name().as_deref() == Some(name))
    });
    if !present {
        controller.set_name(Some(name));
        terminal.add_controller(controller);
    }
}

/// Sets up keyboard shortcuts for copy/paste (see [`clipboard_shortcut`] and
/// [`insert_clipboard_shortcut`]).
///
/// The pressed key is translated to its Latin equivalent before matching.
/// GDK reports `keyval` according to the *active* layout, so `Ctrl+Shift+C`
/// under a Cyrillic layout arrives as `Cyrillic_es` and a comparison against
/// `"c"` silently fails — the shortcut then falls through to VTE, which sends
/// the control character to the remote host instead. Window accelerators already
/// go through [`crate::utils::latin_keyval`] for exactly this reason; this
/// controller has to as well, because it handles the keys itself rather than
/// through the accelerator table.
fn setup_keyboard_shortcuts(terminal: &Terminal) {
    let controller = gtk4::EventControllerKey::new();
    let term = terminal.clone();
    controller.connect_key_pressed(move |_, key, keycode, state| {
        // Kept in keyboard passthrough on purpose: a terminal cannot carry the
        // Shift, so the session would receive a plain Ctrl+C or Ctrl+V.
        let shortcut = if let Some(shortcut) = insert_clipboard_shortcut(key, state) {
            shortcut
        } else {
            // Every other shortcut needs Ctrl or Command: skip the layout lookup
            // for the plain keystrokes that make up nearly all terminal input.
            if !state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::META_MASK) {
                return glib::Propagation::Proceed;
            }
            let latin = crate::utils::latin_keyval(key, keycode);
            let Some(shortcut) = latin
                .to_unicode()
                .and_then(|c| clipboard_shortcut(c.to_ascii_lowercase(), state))
            else {
                return glib::Propagation::Proceed;
            };
            shortcut
        };
        match shortcut {
            ClipboardShortcut::Copy => {
                if let Some(text) = term.text_selected(vte4::Format::Text) {
                    term.display().clipboard().set_text(&text);
                }
            }
            ClipboardShortcut::Paste => super::safe_paste::paste_into_terminal(&term),
            ClipboardShortcut::SelectAll => term.select_all(),
        }
        glib::Propagation::Stop
    });
    add_controller_once(terminal, "rc-clipboard-keys", controller);
}

thread_local! {
    /// Whether a plain right-click opens the context menu even while the
    /// running program captures mouse events. Mirrors
    /// `TerminalSettings::right_click_menu_when_captured`; read per press, so
    /// a change in Preferences applies to sessions that are already open. GTK
    /// is single-threaded, so a thread-local is the whole-process value here —
    /// the same reasoning as the safe-paste and OSC 52 flags. Written by
    /// `configure_terminal_with_settings`, which the settings dialog re-runs on
    /// save; read by the gesture in `setup_context_menu`.
    static RIGHT_CLICK_MENU_WHEN_CAPTURED: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// MIME types of the "Copy as HTML" clipboard offer, richest first.
/// The largest selection, in bytes of text, whose HTML is kept after VTE clears
/// the selection. Bigger selections need the selection to still be live.
const HTML_FALLBACK_MAX_BYTES: usize = 32 * 1024;

const HTML_CLIPBOARD_MIME: &str = "text/html";
const PLAIN_CLIPBOARD_MIME: &str = "text/plain;charset=utf-8";

/// A clipboard offer of one selection in two forms: HTML for rich targets and
/// plain text for the rest, so a paste into an editor still works.
fn html_clipboard_content(html: &str, text: &str) -> gdk::ContentProvider {
    gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_bytes(HTML_CLIPBOARD_MIME, &glib::Bytes::from(html.as_bytes())),
        gdk::ContentProvider::for_bytes(PLAIN_CLIPBOARD_MIME, &glib::Bytes::from(text.as_bytes())),
    ])
}

/// Sets up context menu using VTE's native `set_context_menu_model` API.
///
/// VTE 0.76+ handles right-click internally: it preserves the text
/// selection, positions the popover correctly, and routes actions through
/// the widget hierarchy. The previous approach (a `GestureClick` on the
/// container) broke Copy/Paste because the popover stole focus from VTE
/// before the action callbacks could run (#84).
///
/// Copy uses `text_selected()` to snapshot the selection text before VTE
/// clears it, avoiding the `gdk_clipboard_write_async: mime_type != NULL`
/// assertion that `copy_clipboard_format` triggers on an empty selection.
///
/// The `snippet_section` is a shared live `gio::Menu` model — all terminals
/// reference the same instance so snippet changes propagate automatically.
/// `script_section` is shared the same way: the recorder toggle and the three
/// read-only network tools all follow the same terminal menu.
///
/// When `right_click_pastes` is set (opt-in, off by default; issue #349) the
/// native menu is not installed at all: a secondary-button `GestureClick`
/// pastes the clipboard directly through the shared safe-paste path, matching
/// the xterm/rxvt convention. The menu model and the paste gesture are
/// mutually exclusive by construction, so they never fight over the popover —
/// which is what regressed Copy/Paste in #84. Copy and Select All remain
/// reachable through Ctrl+Shift+C and the existing key bindings.
///
/// `reconnect` runs when the menu's **Reconnect** entry is chosen. The entry
/// heads the menu, and is offered only while the session has ended: the
/// returned [`VteReconnectItem`] is how the notebook offers and withdraws it.
/// `None` in right-click-pastes mode, which has no menu.
pub(crate) fn setup_context_menu(
    terminal: &Terminal,
    snippet_section: &Rc<gtk4::gio::Menu>,
    script_section: &Rc<gtk4::gio::Menu>,
    right_click_pastes: bool,
    reconnect: Rc<dyn Fn()>,
) -> Option<VteReconnectItem> {
    use std::cell::RefCell;

    use gtk4::gio;

    // Opt-in xterm-style right-click paste (#349): install a secondary-button
    // gesture instead of the native context menu, and return before any menu
    // model is built so the two can never coexist.
    if right_click_pastes {
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(gdk::BUTTON_SECONDARY);
        let term_paste = terminal.clone();
        gesture.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            super::safe_paste::paste_into_terminal(&term_paste);
        });
        terminal.add_controller(gesture);
        return None;
    }

    // Cache the last selection so Copy still works after VTE clears it
    // on right-click.
    let last_selection: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    // Snapshot selection whenever it changes (including when it appears
    // and when VTE clears it on right-click).
    let sel = last_selection.clone();
    let last_html: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let sel_html = last_html.clone();
    let term_sel = terminal.clone();
    terminal.connect_selection_changed(move |_| {
        if term_sel.has_selection() {
            *sel.borrow_mut() = term_sel
                .text_selected(vte4::Format::Text)
                .map(|s| s.to_string());
            // Copy as HTML renders the HTML itself while the selection is
            // live. Only a small selection is also kept as HTML, for the case
            // VTE clears it before the menu item is chosen; the HTML of a
            // large one (ten times the text) is never rendered here, and a
            // drag does not pay for it at every step.
            let small = sel
                .borrow()
                .as_deref()
                .is_some_and(|text| text.len() <= HTML_FALLBACK_MAX_BYTES);
            *sel_html.borrow_mut() = if small {
                term_sel
                    .text_selected(vte4::Format::Html)
                    .map(|s| s.to_string())
            } else {
                None
            };
        }
        // When selection is cleared we intentionally keep the cached
        // value so the Copy action can still use it.
    });

    // Build the menu model (shared across all right-click invocations).
    // The recovery action comes first; its section is empty, and renders
    // nothing, while the session is live.
    let menu = gio::Menu::new();
    let reconnect_item = VteReconnectItem::new(reconnect);
    menu.append_section(None, &reconnect_item.section);
    let clipboard_section = gio::Menu::new();
    clipboard_section.append_item(&menu_item_with_accel(
        &crate::i18n::i18n("Copy"),
        "terminal.copy",
        "win.copy",
    ));
    clipboard_section.append_item(&menu_item_with_accel(
        &crate::i18n::i18n("Paste"),
        "terminal.paste",
        "win.paste",
    ));
    clipboard_section.append(
        Some(&crate::i18n::i18n("Select All")),
        Some("terminal.select-all"),
    );
    clipboard_section.append(
        Some(&crate::i18n::i18n("Copy as HTML")),
        Some("terminal.copy-html"),
    );
    clipboard_section.append(
        Some(&crate::i18n::i18n("Save Selection as Snippet…")),
        Some("terminal.save-selection-snippet"),
    );
    menu.append_section(None, &clipboard_section);

    // Snippet section — shared live model, updated externally
    menu.append_section(None, snippet_section.as_ref());

    // Script section — a shared live model too, so the Record/Stop label
    // follows recording state across every terminal at once. This is the only
    // place a script action is reachable from: see `window/script_actions.rs`
    // for why these stay out of the app menu.
    menu.append_section(None, script_section.as_ref());

    // Register the action group on the container so VTE's popover can
    // resolve "terminal.*" actions by walking up the widget tree.
    let action_group = gio::SimpleActionGroup::new();

    let term_copy = terminal.clone();
    let sel_copy = last_selection.clone();
    let action_copy = gio::SimpleAction::new("copy", None);
    action_copy.connect_activate(move |_, _| {
        // Always use cached selection to avoid the race where VTE clears
        // the selection between has_selection() and copy_clipboard_format(),
        // triggering `gdk_clipboard_write_async: mime_type != NULL`.
        // Prefer a fresh snapshot if selection is still live.
        let text = if term_copy.has_selection() {
            term_copy
                .text_selected(vte4::Format::Text)
                .map(|s| s.to_string())
                .or_else(|| sel_copy.borrow().clone())
        } else {
            sel_copy.borrow().clone()
        };
        if let Some(text) = text {
            let display = term_copy.display();
            display.clipboard().set_text(&text);
        }
    });
    action_group.add_action(&action_copy);

    // Copy as HTML (#598): the selection with its colours and styles for a
    // document or a chat, plus the plain text for editors that take no HTML.
    let term_html = terminal.clone();
    let sel_plain = last_selection.clone();
    let action_copy_html = gio::SimpleAction::new("copy-html", None);
    action_copy_html.connect_activate(move |_, _| {
        let live = term_html.has_selection();
        let html = if live {
            term_html
                .text_selected(vte4::Format::Html)
                .map(|s| s.to_string())
        } else {
            None
        }
        .or_else(|| last_html.borrow_mut().take());
        let text = if live {
            term_html
                .text_selected(vte4::Format::Text)
                .map(|s| s.to_string())
        } else {
            None
        }
        .or_else(|| sel_plain.borrow().clone());
        if let (Some(html), Some(text)) = (html, text)
            && let Err(e) = term_html
                .display()
                .clipboard()
                .set_content(Some(&html_clipboard_content(&html, &text)))
        {
            tracing::warn!("Copy as HTML failed: {e}");
        }
    });
    action_group.add_action(&action_copy_html);

    let term_paste = terminal.clone();
    let action_paste = gio::SimpleAction::new("paste", None);
    action_paste.connect_activate(move |_, _| {
        super::safe_paste::paste_into_terminal(&term_paste);
    });
    action_group.add_action(&action_paste);

    let term_select = terminal.clone();
    let action_select = gio::SimpleAction::new("select-all", None);
    action_select.connect_activate(move |_, _| {
        term_select.select_all();
    });
    action_group.add_action(&action_select);

    // Save Selection as Snippet… reads the selection of *this* terminal — the
    // one that was right-clicked — not the main notebook's active tab, which is
    // a different terminal for a split pane or a detached window (#315). The
    // snippet editor lives on the main window, so the text is handed to its
    // `win.save-selection-snippet` action, looked up through the application
    // because a detached window has no such action of its own.
    let term_save = terminal.clone();
    let sel_save = last_selection;
    let action_save = gio::SimpleAction::new("save-selection-snippet", None);
    action_save.connect_activate(move |_, _| {
        let text = if term_save.has_selection() {
            term_save
                .text_selected(vte4::Format::Text)
                .map(|s| s.to_string())
                .or_else(|| sel_save.borrow().clone())
        } else {
            sel_save.borrow().clone()
        };
        request_save_selection_snippet(&term_save, &text.unwrap_or_default());
    });
    action_group.add_action(&action_save);
    action_group.add_action(&reconnect_item.action);

    // Install on the terminal itself so the action group follows the
    // widget when it is reparented between TabView and split view panels.
    terminal.insert_action_group("terminal", Some(&action_group));

    // Let VTE handle the right-click popover natively.
    terminal.set_context_menu_model(Some(&menu));

    // Plain right-click while the program captures mouse events (tmux with
    // `mouse on`, a TUI with clickable areas): opt-in override
    // (`right_click_menu_when_captured`). VTE hands the right button to the
    // program when the program reports the mouse, so its own menu paths —
    // Shift+right-click and the Menu key — are all the plain-click user gets
    // otherwise, and nothing points at them. Capture phase and a claim on the
    // press: VTE's own click gesture would forward the press (and, claimed,
    // never see the release), so the program loses this button for as long as
    // the setting is on — the price the setting's documentation names.
    // Modified right-clicks stay unclaimed so VTE's Shift+right-click menu and
    // every program binding on a modified button keep working, and the flag is
    // read per press so a Preferences change applies to open sessions.
    let menu_for_gesture = menu;
    // Weak, so the controller the terminal owns does not own the terminal
    // (the same reasoning as `selection_hold.rs`).
    let term_for_gesture = terminal.downgrade();
    let popover_slot: Rc<RefCell<Option<gtk4::PopoverMenu>>> = Rc::new(RefCell::new(None));
    // The cached popover is a child of the terminal: unparent it when the
    // terminal goes away, so GTK does not finalize a widget with a child left
    // (as `PlaybackToolbar`'s `Drop` does for its popover). Not on `closed`:
    // the activated item's "terminal.*" action resolves through the popover's
    // parent and runs after `closed`.
    {
        let popover_slot = Rc::clone(&popover_slot);
        terminal.connect_destroy(move |_| {
            if let Some(popover) = popover_slot.borrow_mut().take() {
                popover.unparent();
            }
        });
    }
    let gesture = gtk4::GestureClick::new();
    gesture.set_button(gdk::BUTTON_SECONDARY);
    gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let popover_slot = Rc::clone(&popover_slot);
        gesture.connect_pressed(move |gesture, _n_press, x, y| {
            if !RIGHT_CLICK_MENU_WHEN_CAPTURED.with(std::cell::Cell::get) {
                return;
            }
            // Any modifier: leave the click to VTE. Shift+right-click is its
            // own context-menu path (the same model), and the other modifiers
            // belong to the program or are unused. GTK 4's default accelerator
            // mask is exactly Shift, Control, Alt, Super, Hyper and Meta.
            let modifiers =
                gesture.current_event_state() & gtk4::accelerator_get_default_mod_mask();
            if !modifiers.is_empty() {
                return;
            }
            let Some(term_for_gesture) = term_for_gesture.upgrade() else {
                return;
            };
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            let mut slot = popover_slot.borrow_mut();
            // Built on first use and kept for the terminal's lifetime, the way
            // VTE keeps the popover it builds from this same model: the
            // "terminal.*" actions resolve through the action group above,
            // which the popover sees by being parented to the terminal.
            let popover = slot.get_or_insert_with(|| {
                let popover = gtk4::PopoverMenu::from_model(Some(&menu_for_gesture));
                popover.add_css_class("context-menu");
                popover.set_has_arrow(false);
                popover
            });
            if popover.parent().is_none() {
                popover.set_parent(&term_for_gesture);
            }
            // The anchor and the side VTE's own menu uses (vte 0.76,
            // `Widget::show_context_menu`): a point at the click, flipping to
            // the trailing side in right-to-left locales.
            popover.set_halign(
                if term_for_gesture.direction() == gtk4::TextDirection::Rtl {
                    gtk4::Align::End
                } else {
                    gtk4::Align::Start
                },
            );
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.popup();
        });
    }
    terminal.add_controller(gesture);

    Some(reconnect_item)
}

/// A terminal-menu entry that runs `action` and shows the key bound to the
/// window action `accel_action`.
///
/// The entry's own action lives in the terminal's `terminal.*` group, which GTK
/// has no accelerator for, so the key is read from the application and set as
/// the item's `accel` attribute, which the popover draws at the right. Read when
/// the terminal is built: a key changed in Settings shows on terminals opened
/// afterwards. An action with no key bound gets a plain entry.
fn menu_item_with_accel(label: &str, action: &str, accel_action: &str) -> gtk4::gio::MenuItem {
    let item = gtk4::gio::MenuItem::new(Some(label), Some(action));
    let accel = gtk4::gio::Application::default()
        .and_downcast::<gtk4::Application>()
        .and_then(|app| app.accels_for_action(accel_action).into_iter().next());
    if let Some(accel) = accel {
        item.set_attribute_value("accel", Some(&accel.as_str().to_variant()));
    }
    item
}

/// The **Reconnect** entry at the head of a terminal's right-click menu.
///
/// Offered only while the session has ended, so a live session's menu is the
/// clipboard and snippet sections alone. The action calls a closure rather
/// than a `win.*` action, so it reconnects the right-clicked session in a
/// tab, a split pane, a detached window and a cluster window alike.
pub(crate) struct VteReconnectItem {
    section: gtk4::gio::Menu,
    action: gtk4::gio::SimpleAction,
}

impl VteReconnectItem {
    /// Builds the entry, withdrawn, with `reconnect` behind its action.
    fn new(reconnect: Rc<dyn Fn()>) -> Self {
        let action = gtk4::gio::SimpleAction::new("reconnect", None);
        action.set_enabled(false);
        action.connect_activate(move |_, _| {
            // The popover is still closing on this terminal: reconnect after.
            let reconnect = Rc::clone(&reconnect);
            glib::idle_add_local_once(move || reconnect());
        });
        Self {
            section: gtk4::gio::Menu::new(),
            action,
        }
    }

    /// Offers the entry (`true`) or withdraws it (`false`). Idempotent.
    pub(crate) fn set_offered(&self, offered: bool) {
        if offered {
            if self.section.n_items() == 0 {
                self.section.append_item(&menu_item_with_accel(
                    &crate::i18n::i18n("Reconnect"),
                    "terminal.reconnect",
                    "win.reconnect-pane",
                ));
            }
        } else {
            self.section.remove_all();
        }
        self.action.set_enabled(offered);
    }
}

/// Maximum number of snippets to show inline in the context menu.
/// If more exist, a single "Execute Snippet…" item opens the picker.
pub const SNIPPET_INLINE_LIMIT: usize = 5;

/// Rebuilds the snippet section of the terminal context menu.
///
/// Only shows snippets with `target` compatible with VTE terminals
/// (i.e. `Terminal` or `Any`; Windows-only snippets are excluded).
///
/// - ≤ `SNIPPET_INLINE_LIMIT` snippets → each shown as a direct menu item
///   with action `win.run-snippet-direct('uuid')`.
/// - Always, last → an "Execute Snippet…" item opening the picker (which says
///   so when there are no snippets).
pub fn rebuild_snippet_menu_section(
    section: &gtk4::gio::Menu,
    state: &crate::state::SharedAppState,
) {
    section.remove_all();

    let state_ref = state.borrow();
    let snippets: Vec<_> = state_ref
        .list_snippets()
        .into_iter()
        .filter(|s| s.target.is_terminal_compatible())
        .collect();

    if snippets.len() <= SNIPPET_INLINE_LIMIT {
        // Few snippets — show each inline for quick access
        for snippet in snippets {
            let action = format!("win.run-snippet-direct('{}')", snippet.id);
            section.append(Some(&snippet.name), Some(&action));
        }
    }
    // The picker is always offered, after the inline entries when there are
    // any: its menu entry is where the key of `win.execute-snippet` shows, and
    // with a few snippets it used to be missing (issue #537).
    section.append(
        Some(&crate::i18n::i18n("Execute Snippet…")),
        Some("win.execute-snippet"),
    );
}

/// Hands `text` (the right-clicked terminal's selection) to the main window's
/// `win.save-selection-snippet` action, which opens the snippet editor.
///
/// Inside the main window the action resolves through the widget tree. A
/// detached session window has no such action, so the request is routed to the
/// application window that does.
fn request_save_selection_snippet(terminal: &Terminal, text: &str) {
    let param = text.to_variant();
    if WidgetExt::activate_action(terminal, "win.save-selection-snippet", Some(&param)).is_ok() {
        return;
    }
    let main_window = gtk4::gio::Application::default()
        .and_downcast::<gtk4::Application>()
        .and_then(|app| {
            app.windows().into_iter().find_map(|w| {
                w.downcast::<gtk4::ApplicationWindow>()
                    .ok()
                    .filter(|w| w.has_action("save-selection-snippet"))
            })
        });
    if let Some(win) = main_window {
        gtk4::gio::prelude::ActionGroupExt::activate_action(
            &win,
            "save-selection-snippet",
            Some(&param),
        );
    } else {
        tracing::warn!("no window offers save-selection-snippet");
    }
}

/// Converts Color to gdk::RGBA
fn color_to_rgba(color: &Color) -> gdk::RGBA {
    gdk::RGBA::new(color.r, color.g, color.b, 1.0)
}

/// Sets up terminal colors with theme
pub(crate) fn setup_colors_with_theme(terminal: &Terminal, theme_name: &str) {
    let theme = TerminalTheme::resolve(theme_name, crate::app::system_is_dark());

    let bg_color = color_to_rgba(&theme.background);
    let fg_color = color_to_rgba(&theme.foreground);
    let cursor_color = color_to_rgba(&theme.cursor);

    terminal.set_color_background(&bg_color);
    terminal.set_color_foreground(&fg_color);
    terminal.set_color_cursor(Some(&cursor_color));

    // Set up palette colors
    let palette_rgba: Vec<gdk::RGBA> = theme.palette.iter().map(color_to_rgba).collect();
    let palette_refs: Vec<&gdk::RGBA> = palette_rgba.iter().collect();
    terminal.set_colors(Some(&fg_color), Some(&bg_color), &palette_refs);
}

/// Minimum font scale factor (roughly 50% of base size)
const FONT_SCALE_MIN: f64 = 0.5;
/// Maximum font scale factor (roughly 400% of base size)
const FONT_SCALE_MAX: f64 = 4.0;
/// Step for each zoom increment/decrement
const FONT_SCALE_STEP: f64 = 0.1;

/// What a terminal zoom key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZoomShortcut {
    In,
    Out,
    Reset,
}

/// Whether `state` holds the zoom modifier: `Ctrl` everywhere, and on macOS
/// also `⌘`, the platform's own zoom key (GDK reports Command as `META_MASK`).
fn zoom_modifier(state: gdk::ModifierType) -> bool {
    state.contains(gdk::ModifierType::CONTROL_MASK)
        || (cfg!(target_os = "macos") && state.contains(gdk::ModifierType::META_MASK))
}

/// Which zoom shortcut, if any, the key named `key` with `state` is:
/// `+` (or `=`) zooms in, `-` zooms out, and `0` or `*` resets, from either
/// the main keys or the keypad. `*` is the reset key of other connection
/// managers such as Ásbrú.
fn zoom_shortcut(key: &str, state: gdk::ModifierType) -> Option<ZoomShortcut> {
    if !zoom_modifier(state) {
        return None;
    }
    match key {
        "plus" | "equal" | "KP_Add" => Some(ZoomShortcut::In),
        "minus" | "KP_Subtract" => Some(ZoomShortcut::Out),
        "0" | "KP_0" | "asterisk" | "KP_Multiply" => Some(ZoomShortcut::Reset),
        _ => None,
    }
}

/// Sets up font zoom via Ctrl+Scroll, Ctrl+Plus/Minus, and Ctrl+0 or Ctrl+* to
/// reset; on macOS ⌘ works in place of Ctrl.
///
/// Uses VTE's built-in `set_font_scale()` which scales the configured font
/// without changing the underlying `FontDescription`. This means the zoom
/// level is per-terminal and resets when a new session is created.
fn setup_font_zoom(terminal: &Terminal) {
    // Ctrl+Scroll wheel zoom
    let scroll_controller =
        gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    let term_scroll = terminal.clone();
    scroll_controller.connect_scroll(move |_, _, dy| {
        let state = gdk::Display::default()
            .and_then(|d| d.default_seat())
            .and_then(|s| s.keyboard())
            .map(|k| k.modifier_state())
            .unwrap_or_else(gdk::ModifierType::empty);

        if !zoom_modifier(state) {
            return glib::Propagation::Proceed;
        }

        let current = term_scroll.font_scale();
        let new_scale = if dy < 0.0 {
            (current + FONT_SCALE_STEP).min(FONT_SCALE_MAX)
        } else {
            (current - FONT_SCALE_STEP).max(FONT_SCALE_MIN)
        };
        term_scroll.set_font_scale(new_scale);
        glib::Propagation::Stop
    });
    add_controller_once(terminal, "rc-zoom-scroll", scroll_controller);

    // Ctrl+Plus / Ctrl+Minus / Ctrl+0 (or Ctrl+*) keyboard zoom
    let key_controller = gtk4::EventControllerKey::new();
    let term_key = terminal.clone();
    key_controller.connect_key_pressed(move |_, key, _, state| {
        // In keyboard passthrough the zoom chords belong to the session.
        if crate::app::passthrough_active() {
            return glib::Propagation::Proceed;
        }
        let Some(shortcut) = key.name().and_then(|name| zoom_shortcut(&name, state)) else {
            return glib::Propagation::Proceed;
        };
        let scale = match shortcut {
            ZoomShortcut::In => (term_key.font_scale() + FONT_SCALE_STEP).min(FONT_SCALE_MAX),
            ZoomShortcut::Out => (term_key.font_scale() - FONT_SCALE_STEP).max(FONT_SCALE_MIN),
            ZoomShortcut::Reset => 1.0,
        };
        term_key.set_font_scale(scale);
        glib::Propagation::Stop
    });
    add_controller_once(terminal, "rc-zoom-keys", key_controller);
}

/// Sets up terminal font with settings
fn setup_font_with_settings(terminal: &Terminal, settings: &TerminalSettings) {
    // Guard against zero/invalid font size that causes Pango assertion failures
    let font_size = if settings.font_size == 0 {
        12
    } else {
        settings.font_size
    };
    let font_desc = gtk4::pango::FontDescription::from_string(&format!(
        "{} {}",
        settings.font_family, font_size
    ));
    terminal.set_font(Some(&font_desc));
}

/// Converts a hex color string (`#RRGGBB` or `#RRGGBBAA`) to a GDK RGBA value.
///
/// Returns `None` if the string is not a valid hex color. The value is a stored
/// theme override that an import or a sync can fill with anything, and this
/// runs on every terminal start, so it uses the shared parser that refuses a
/// multi-byte character instead of panicking on it (issue #343).
fn hex_to_rgba(hex: &str) -> Option<gdk::RGBA> {
    let [r, g, b, a] = rustconn_core::terminal_themes::parse_hex_channels(hex.strip_prefix('#')?)?;
    Some(gdk::RGBA::new(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        f32::from(a) / 255.0,
    ))
}

/// Applies per-connection theme override colors to a VTE terminal.
///
/// Applies per-connection theme override colors to a VTE terminal.
///
/// Rebuilds the full palette via `set_colors()` so that both the explicit
/// foreground/background AND the ANSI palette entries (7=white, 15=bright
/// white for foreground; 0=black, 8=bright black for background) are
/// consistent with the override. Without this, shells that emit ANSI color
/// codes (e.g. palette index 7 for "white") would still show the global
/// theme's grey instead of the user's chosen white (#145).
///
/// The `base_theme` provides the palette skeleton — only entries affected
/// by the override are replaced.
pub fn apply_theme_override_with_base(
    terminal: &Terminal,
    theme_override: &ConnectionThemeOverride,
    base_theme: &TerminalTheme,
) {
    let fg_rgba = theme_override
        .foreground
        .as_deref()
        .and_then(hex_to_rgba)
        .unwrap_or_else(|| color_to_rgba(&base_theme.foreground));

    let bg_rgba = theme_override
        .background
        .as_deref()
        .and_then(hex_to_rgba)
        .unwrap_or_else(|| color_to_rgba(&base_theme.background));

    // Build palette from base theme, overriding relevant ANSI entries
    let mut palette_rgba: Vec<gdk::RGBA> = base_theme.palette.iter().map(color_to_rgba).collect();

    // If foreground is overridden, also update palette white (7) and
    // bright white (15) so ANSI-colored output matches the custom color.
    if theme_override.foreground.is_some() {
        palette_rgba[7] = fg_rgba;
        palette_rgba[15] = fg_rgba;
    }

    // If background is overridden, also update palette black (0) and
    // bright black (8) for consistency.
    if theme_override.background.is_some() {
        palette_rgba[0] = bg_rgba;
        palette_rgba[8] = bg_rgba;
    }

    let palette_refs: Vec<&gdk::RGBA> = palette_rgba.iter().collect();
    terminal.set_colors(Some(&fg_rgba), Some(&bg_rgba), &palette_refs);

    // Cursor override (independent of palette)
    if let Some(ref cursor) = theme_override.cursor
        && let Some(rgba) = hex_to_rgba(cursor)
    {
        terminal.set_color_cursor(Some(&rgba));
    }
}

/// macOS: intercepts Option+key combinations in Capture phase and sends the
/// composed Unicode character directly to the PTY instead of letting VTE
/// interpret it as Alt/Meta + escape sequence.
///
/// On macOS with non-US keyboard layouts (German, French, etc.), the Option
/// key is used to type common characters like @ (Option+L on German) or €
/// (Option+E on many layouts). VTE treats Option as Alt/Meta and sends
/// `ESC + keycode`, which is incorrect for composed text input.
///
/// This handler checks whether the GDK keyval produced by the macOS IM has
/// a printable Unicode mapping. If so, it feeds the character directly to
/// the terminal and stops propagation, preventing VTE's internal Alt handler.
///
/// When `option_is_meta` is `true` in settings, this handler is NOT installed
/// and VTE's default behavior (ESC prefix) is used — suitable for vim/emacs.
#[cfg(target_os = "macos")]
fn setup_macos_option_key_handler(terminal: &Terminal) {
    let controller = gtk4::EventControllerKey::new();
    // Capture phase — intercept BEFORE VTE's internal key handler
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);

    let term = terminal.clone();
    controller.connect_key_pressed(move |_ctrl, keyval, _keycode, modifiers| {
        // Only act when Option/Alt is pressed
        if !modifiers.contains(gdk::ModifierType::ALT_MASK) {
            return glib::Propagation::Proceed;
        }
        // Do not intercept Ctrl+Option or Super+Option combos
        if modifiers.contains(gdk::ModifierType::CONTROL_MASK)
            || modifiers.contains(gdk::ModifierType::SUPER_MASK)
        {
            return glib::Propagation::Proceed;
        }
        // Do not intercept Shift+Option (uppercase compose is handled by the
        // same logic — the keyval already reflects the shifted character)
        // but we do NOT block it, Shift+Option is also a compose trigger.

        // If GDK resolved this to a printable Unicode character, it came from
        // the macOS IMContext compose path. Feed it as text to the PTY.
        if let Some(ch) = keyval.to_unicode() {
            if ch.is_control() || ch == '\u{ffff}' {
                // Non-printable or invalid — let VTE handle as Alt+key
                return glib::Propagation::Proceed;
            }
            let mut buf = [0u8; 4];
            let text = ch.encode_utf8(&mut buf);
            term.feed_child(text.as_bytes());
            return glib::Propagation::Stop;
        }

        glib::Propagation::Proceed
    });
    add_controller_once(terminal, "rc-macos-option", controller);
}

#[cfg(test)]
mod erase_binding_tests {
    use super::{
        BackspaceSends, DEFAULT_BACKSPACE_BINDING, DEFAULT_DELETE_BINDING, DeleteSends,
        EraseBinding, erase_bindings_for,
    };

    /// `Automatic` means "what RustConn installs by default". Pinned here so the
    /// two cannot drift: a connection left on `Automatic` must behave exactly as
    /// one that never had the setting.
    #[test]
    fn automatic_matches_the_global_defaults() {
        assert_eq!(
            erase_bindings_for(BackspaceSends::Automatic, DeleteSends::Automatic),
            (DEFAULT_BACKSPACE_BINDING, DEFAULT_DELETE_BINDING)
        );
    }

    /// VTE resolves `Auto`/`Tty` by reading `VERASE` from a PTY it does not own,
    /// which aborts the process. No combination may produce either.
    #[test]
    fn no_combination_leaves_the_binding_to_vte() {
        for backspace in BackspaceSends::all() {
            for delete in DeleteSends::all() {
                let (backspace_binding, delete_binding) = erase_bindings_for(*backspace, *delete);
                assert!(
                    !matches!(backspace_binding, EraseBinding::Auto | EraseBinding::Tty),
                    "backspace {backspace:?} left the binding to VTE"
                );
                assert!(
                    !matches!(delete_binding, EraseBinding::Auto | EraseBinding::Tty),
                    "delete {delete:?} left the binding to VTE"
                );
            }
        }
    }

    #[test]
    fn backspace_choice_selects_the_named_byte() {
        let (control_h, _) = erase_bindings_for(BackspaceSends::Backspace, DeleteSends::Automatic);
        assert_eq!(control_h, EraseBinding::AsciiBackspace);
        // `Delete` is the same byte as `Automatic` today — see erase_bindings_for.
        let (del, _) = erase_bindings_for(BackspaceSends::Delete, DeleteSends::Automatic);
        assert_eq!(del, EraseBinding::AsciiDelete);
    }

    #[test]
    fn delete_choice_selects_the_named_byte() {
        let (_, control_h) = erase_bindings_for(BackspaceSends::Automatic, DeleteSends::Backspace);
        assert_eq!(control_h, EraseBinding::AsciiBackspace);
        let (_, del) = erase_bindings_for(BackspaceSends::Automatic, DeleteSends::Delete);
        assert_eq!(del, EraseBinding::AsciiDelete);
    }
}

#[cfg(test)]
mod vte_reconnect_item_tests {
    use std::rc::Rc;

    use gtk4::gio;
    use gtk4::prelude::*;

    use super::VteReconnectItem;

    /// The action each item in the entry's section activates.
    fn items(item: &VteReconnectItem) -> Vec<Option<String>> {
        (0..item.section.n_items())
            .map(|i| {
                item.section
                    .item_attribute_value(i, gio::MENU_ATTRIBUTE_ACTION, None)
                    .and_then(|v| v.get::<String>())
            })
            .collect()
    }

    #[test]
    fn vte_reconnect_is_withdrawn_until_offered() {
        let item = VteReconnectItem::new(Rc::new(|| {}));
        assert!(items(&item).is_empty());
        assert!(!item.action.is_enabled());
    }

    #[test]
    fn vte_reconnect_offered_twice_shows_one_entry() {
        let item = VteReconnectItem::new(Rc::new(|| {}));
        item.set_offered(true);
        item.set_offered(true);
        assert_eq!(items(&item), vec![Some("terminal.reconnect".to_string())]);
        assert!(item.action.is_enabled());
        assert_eq!(item.action.name(), "reconnect");
    }

    #[test]
    fn vte_reconnect_withdrawn_leaves_nothing() {
        let item = VteReconnectItem::new(Rc::new(|| {}));
        item.set_offered(true);
        item.set_offered(false);
        assert!(items(&item).is_empty());
        assert!(!item.action.is_enabled());
    }
}

#[cfg(test)]
mod clipboard_shortcut_tests {
    use super::{ClipboardShortcut, clipboard_shortcut, insert_clipboard_shortcut};
    use gtk4::gdk::{Key, ModifierType as M};

    #[test]
    fn shift_insert_pastes_and_ctrl_insert_is_left_to_vte() {
        // VTE copies to the clipboard on Ctrl+Insert itself.
        assert_eq!(
            insert_clipboard_shortcut(Key::Insert, M::CONTROL_MASK),
            None
        );
        assert_eq!(
            insert_clipboard_shortcut(Key::Insert, M::SHIFT_MASK),
            Some(ClipboardShortcut::Paste)
        );
        // Lock keys do not get in the way.
        assert_eq!(
            insert_clipboard_shortcut(Key::Insert, M::SHIFT_MASK | M::LOCK_MASK),
            Some(ClipboardShortcut::Paste)
        );
        // Shift+Numpad0 with NumLock keeps typing 0.
        assert_eq!(
            insert_clipboard_shortcut(Key::KP_Insert, M::SHIFT_MASK),
            None
        );
        assert_eq!(
            insert_clipboard_shortcut(Key::KP_Insert, M::CONTROL_MASK),
            None
        );
        // Plain Insert and other combinations go to the remote program.
        assert_eq!(insert_clipboard_shortcut(Key::Insert, M::empty()), None);
        assert_eq!(
            insert_clipboard_shortcut(Key::Insert, M::CONTROL_MASK | M::SHIFT_MASK),
            None
        );
        assert_eq!(insert_clipboard_shortcut(Key::Insert, M::ALT_MASK), None);
        assert_eq!(insert_clipboard_shortcut(Key::Delete, M::SHIFT_MASK), None);
    }

    #[test]
    fn ctrl_shift_copies_and_pastes_everywhere() {
        let ctrl_shift = M::CONTROL_MASK | M::SHIFT_MASK;
        assert_eq!(
            clipboard_shortcut('c', ctrl_shift),
            Some(ClipboardShortcut::Copy)
        );
        assert_eq!(
            clipboard_shortcut('v', ctrl_shift),
            Some(ClipboardShortcut::Paste)
        );
        assert_eq!(clipboard_shortcut('a', ctrl_shift), None);
    }

    #[test]
    fn plain_ctrl_goes_to_the_remote_program() {
        for key in ['a', 'c', 'v'] {
            assert_eq!(clipboard_shortcut(key, M::CONTROL_MASK), None, "{key}");
        }
    }

    #[test]
    fn command_keys_only_on_macos() {
        let expected = |shortcut| cfg!(target_os = "macos").then_some(shortcut);
        assert_eq!(
            clipboard_shortcut('c', M::META_MASK),
            expected(ClipboardShortcut::Copy)
        );
        assert_eq!(
            clipboard_shortcut('v', M::META_MASK),
            expected(ClipboardShortcut::Paste)
        );
        assert_eq!(
            clipboard_shortcut('a', M::META_MASK),
            expected(ClipboardShortcut::SelectAll)
        );
        // ⌘⌥C and ⌃⌘C are not the copy shortcut.
        assert_eq!(clipboard_shortcut('c', M::META_MASK | M::ALT_MASK), None);
        assert_eq!(
            clipboard_shortcut('c', M::META_MASK | M::CONTROL_MASK),
            None
        );
        assert_eq!(clipboard_shortcut('x', M::META_MASK), None);
    }
}

#[cfg(test)]
mod zoom_shortcut_tests {
    use super::{ZoomShortcut, zoom_shortcut};
    use gtk4::gdk::ModifierType as M;

    #[test]
    fn ctrl_zooms_everywhere() {
        for key in ["plus", "equal", "KP_Add"] {
            assert_eq!(
                zoom_shortcut(key, M::CONTROL_MASK),
                Some(ZoomShortcut::In),
                "{key}"
            );
        }
        for key in ["minus", "KP_Subtract"] {
            assert_eq!(
                zoom_shortcut(key, M::CONTROL_MASK),
                Some(ZoomShortcut::Out),
                "{key}"
            );
        }
        for key in ["0", "KP_0", "asterisk", "KP_Multiply"] {
            assert_eq!(
                zoom_shortcut(key, M::CONTROL_MASK),
                Some(ZoomShortcut::Reset),
                "{key}"
            );
        }
        // `+` and `*` take Shift on most layouts.
        let ctrl_shift = M::CONTROL_MASK | M::SHIFT_MASK;
        assert_eq!(zoom_shortcut("plus", ctrl_shift), Some(ZoomShortcut::In));
        assert_eq!(
            zoom_shortcut("asterisk", ctrl_shift),
            Some(ZoomShortcut::Reset)
        );
    }

    #[test]
    fn no_modifier_and_other_keys_do_nothing() {
        assert_eq!(zoom_shortcut("0", M::empty()), None);
        assert_eq!(zoom_shortcut("asterisk", M::SHIFT_MASK), None);
        assert_eq!(zoom_shortcut("1", M::CONTROL_MASK), None);
    }

    #[test]
    fn command_zooms_only_on_macos() {
        let expected = |shortcut| cfg!(target_os = "macos").then_some(shortcut);
        assert_eq!(
            zoom_shortcut("plus", M::META_MASK),
            expected(ZoomShortcut::In)
        );
        assert_eq!(
            zoom_shortcut("minus", M::META_MASK),
            expected(ZoomShortcut::Out)
        );
        assert_eq!(
            zoom_shortcut("0", M::META_MASK),
            expected(ZoomShortcut::Reset)
        );
    }
}

#[cfg(test)]
mod html_copy_tests {
    use super::*;

    #[test]
    fn copy_as_html_offers_html_and_plain_text() {
        let provider = html_clipboard_content("<pre>x</pre>", "x");
        let formats = provider.formats();
        assert!(formats.contain_mime_type("text/html"));
        assert!(formats.contain_mime_type("text/plain;charset=utf-8"));
    }
}
