//! Application settings model
//!
//! This module defines the application-wide settings stored in config.toml.

use std::path::PathBuf;

use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::activity_monitor::ActivityMonitorDefaults;
use crate::models::{HighlightRule, HistorySettings, SmartFolder};
use crate::monitoring::MonitoringSettings;
use crate::secret::CredentialStorage;
use crate::sync::SyncSettings;
use crate::variables::Variable;

/// Application-wide settings
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Version of the `RustConn` that last saved this file, or `None` for a file
    /// that predates the marker.
    ///
    /// [`crate::config::ConfigManager::save_settings`] stamps it on the copy it
    /// writes, never on the value it is given. An in-memory `AppSettings` keeps
    /// the marker it was loaded with, so a save cannot make two of them compare
    /// unequal — the Settings dialog decides whether anything changed that way.
    /// Older versions ignore the key. It has to stay a plain string: a version
    /// that reads it as one fails to load the whole file if it is anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_by: Option<String>,
    /// Terminal settings
    #[serde(default)]
    pub terminal: TerminalSettings,
    /// Logging settings
    #[serde(default)]
    pub logging: LoggingSettings,
    /// Secret storage settings
    #[serde(default)]
    pub secrets: SecretSettings,
    /// UI settings
    #[serde(default)]
    pub ui: UiSettings,
    /// Connection settings
    #[serde(default)]
    pub connection: ConnectionSettings,
    /// Application-wide bastion settings, the outermost tier of proxy inheritance
    #[serde(default)]
    pub network: NetworkSettings,
    /// Global variables
    #[serde(default)]
    pub global_variables: Vec<Variable>,
    /// Connection history settings
    #[serde(default)]
    pub history: HistorySettings,
    /// Custom keybinding overrides
    #[serde(default)]
    pub keybindings: super::keybindings::KeybindingSettings,
    /// Remote host monitoring settings
    #[serde(default)]
    pub monitoring: MonitoringSettings,
    /// Terminal activity monitor defaults
    #[serde(default)]
    pub activity_monitor: ActivityMonitorDefaults,
    /// Global highlight rules for regex-based text highlighting
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlight_rules: Vec<HighlightRule>,
    /// Whether to suppress the built-in ERROR/WARNING/CRITICAL/FATAL highlight
    /// rules.
    ///
    /// Off by default (the built-ins apply), matching the historical
    /// behaviour and the derived `Default`. When `true` the four built-in
    /// log-level rules are dropped from the compiled set, so a user who wants
    /// no automatic highlighting (issue #343) can turn them off without the
    /// built-ins re-adding a coloured underline on every restart. Phrased as
    /// "disabled" so both a fresh install (`AppSettings::default()`) and a
    /// config predating this field keep the built-ins on.
    #[serde(default)]
    pub highlight_builtin_defaults_disabled: bool,
    /// Saved smart folders for dynamic connection grouping
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub smart_folders: Vec<SmartFolder>,
    /// Global custom SSH agent socket path.
    /// Overrides auto-detected SSH_AUTH_SOCK for all connections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_agent_socket: Option<String>,
    /// Cloud Sync settings
    #[serde(default)]
    pub sync: SyncSettings,
    /// Standalone SSH tunnels (port forwarding without terminal sessions)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standalone_tunnels: Vec<crate::models::StandaloneTunnel>,
    /// Quick Connect history (protocol/host/port/username, no secrets)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_connect_history: Vec<QuickConnectHistoryItem>,
}

/// Terminal-related settings
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)] // Terminal settings are independent boolean flags
pub struct TerminalSettings {
    /// Font family for terminal
    #[serde(default = "default_font_family")]
    pub font_family: String,
    /// Font size in points
    #[serde(default = "default_font_size")]
    pub font_size: u32,
    /// Scrollback buffer lines
    #[serde(default = "default_scrollback")]
    pub scrollback_lines: u32,
    /// Color theme
    #[serde(default = "default_color_theme")]
    pub color_theme: String,
    /// Cursor shape
    #[serde(default = "default_cursor_shape")]
    pub cursor_shape: String,
    /// Cursor blink mode
    #[serde(default = "default_cursor_blink")]
    pub cursor_blink: String,
    /// Scroll on output
    #[serde(default = "default_scroll_on_output")]
    pub scroll_on_output: bool,
    /// Scroll on keystroke
    #[serde(default = "default_scroll_on_keystroke")]
    pub scroll_on_keystroke: bool,
    /// Allow hyperlinks
    #[serde(default = "default_allow_hyperlinks")]
    pub allow_hyperlinks: bool,
    /// Mouse autohide
    #[serde(default = "default_mouse_autohide")]
    pub mouse_autohide: bool,
    /// Audible bell
    #[serde(default = "default_audible_bell")]
    pub audible_bell: bool,
    /// Legacy home of the log timestamps switch, now
    /// [`LoggingSettings::log_timestamps`]. Read only so an older
    /// `config.toml` migrates on load (`ConfigManager`), never written back.
    #[serde(default, skip_serializing)]
    pub log_timestamps: bool,
    /// Open SFTP via Midnight Commander in local shell
    ///
    /// Defaults to `true` in Flatpak builds (mc is bundled and avoids
    /// the sandbox/host SSH-agent mismatch with external file managers).
    #[serde(default = "default_sftp_use_mc")]
    pub sftp_use_mc: bool,
    /// Automatically copy selected text to clipboard (X11-style)
    #[serde(default)]
    pub copy_on_select: bool,
    /// Honour OSC 52 clipboard offers from the remote side, opt-in.
    ///
    /// A remote program can ask the terminal to put text on the local clipboard
    /// (`OSC 52 ; c ; <base64>`) — the mechanism tmux's `set-clipboard
    /// external` and Neovim's OSC 52 provider use. RustConn needs the setting
    /// because VTE parses that sequence and discards it: through 0.84 its
    /// `XTERM_SET_XSELECTION` handler is a no-op, so the yank goes nowhere.
    ///
    /// Off by default, and it should stay that way — a host that can write the
    /// clipboard can aim a pastejacking payload at the next terminal the user
    /// pastes into, and that is a trust decision rather than a preference.
    /// Reads are never served regardless: an `OSC 52 ; c ; ?` query is dropped
    /// unanswered, so the local clipboard cannot be exfiltrated this way.
    #[serde(default)]
    pub allow_osc52_clipboard: bool,
    /// Strip the DECSET sequences with which a program turns mouse reporting
    /// on (`CSI ? 1000 ; … h` and the related modes) from the PTY output, so
    /// the program never captures the mouse and the terminal keeps drag
    /// selection, right-click and wheel scrolling for itself. Off by default:
    /// tmux with mouse on and clickable TUIs need the capture to work.
    #[serde(default)]
    pub disable_app_mouse_capture: bool,
    /// On full-screen programs (the alternate screen), translate the wheel
    /// into PageUp/PageDown key presses instead of the arrow keys VTE sends,
    /// for programs whose interface scrolls on those keys, such as agent
    /// TUIs. A page per wheel step is coarse for `less` or an editor, so it
    /// is off by default. It yields to a program whose mouse tracking
    /// reaches the terminal; with `disable_app_mouse_capture` on, that
    /// tracking is stripped, so the wheel pages there too.
    #[serde(default)]
    pub wheel_pages_on_alt_screen: bool,
    /// Right-click pastes the clipboard immediately (xterm-style), opt-in.
    ///
    /// Off by default: a right-click shows VTE's native context menu (Copy,
    /// Paste, Select All, snippets), the long-standing behaviour. When `true`,
    /// the secondary button instead pastes the clipboard straight into the
    /// terminal the way xterm and rxvt do, with no menu — the workflow some
    /// users expect from a terminal (issue #349). Security: the paste still
    /// goes through the shared safe-paste path, so a multi-line clipboard is
    /// previewed and confirmed exactly as a Ctrl+V paste is, honouring
    /// [`Self::confirm_multiline_paste`].
    #[serde(default)]
    pub right_click_pastes: bool,
    /// Right-click shows the context menu even while the running program
    /// captures mouse events, opt-in.
    ///
    /// When a program enables mouse reporting (tmux with `mouse on`, a TUI with
    /// clickable areas), VTE forwards the right button to it, so a plain
    /// right-click is swallowed by the program and the context menu is only
    /// reachable through Shift+right-click or the Menu key — nothing a user
    /// stuck in such a program can be expected to find. With `true`, RustConn
    /// claims plain (unmodified) right-clicks and opens the context menu
    /// itself; the program then never sees the right button, which costs the
    /// program's own right-click interface (tmux's display-menu, for one).
    /// Modified right-clicks (Shift, Ctrl, …) keep reaching VTE, whose own
    /// menu path and key bindings are unchanged. Applies to sessions that are
    /// already open, like the other mouse-behaviour settings.
    ///
    /// Off by default so a program's right-click interface keeps working, the
    /// long-standing behaviour; and never honoured together with
    /// [`Self::right_click_pastes`], which replaces the menu entirely.
    #[serde(default)]
    pub right_click_menu_when_captured: bool,
    /// Show a scrollbar next to the terminal
    #[serde(default = "default_show_scrollbar")]
    pub show_scrollbar: bool,
    /// Custom command to run in Local Shell instead of the default login shell.
    ///
    /// When set, Local Shell executes this command (e.g. `fish`, `bash --norc`,
    /// `neofetch && bash`, or any custom script) instead of `$SHELL`.
    /// Empty string means use the default shell.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_shell_command: String,
    /// Keep the terminal scrollback when a session reconnects in place.
    ///
    /// When `true` (default), the output of the previous session stays readable
    /// after a reconnect — the common case being a session dropped by an idle
    /// timeout, where the user still wants to consult what was on screen
    /// (issue #253). A dim separator marks where the new session begins.
    /// When `false`, the terminal is cleared on reconnect.
    #[serde(default = "default_keep_history_on_reconnect")]
    pub keep_history_on_reconnect: bool,
    /// Maximum scrollback lines to retain after a reconnect.
    ///
    /// When a session reconnects and `keep_history_on_reconnect` is true, VTE
    /// adds the new session's output on top of whatever was already there. Over
    /// many reconnects (e.g. an idle-timeout loop) the buffer can grow without
    /// bound. This cap removes the oldest lines *before* the reconnect rule is
    /// inserted, so the buffer never exceeds `scrollback_lines + this limit`.
    /// `None` (the default) means no cap beyond VTE's own scrollback_lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_scrollback_on_reconnect: Option<u32>,
    /// Automatically close the tab when the session exits cleanly (exit code 0).
    ///
    /// When `true`, SSH/Telnet/Serial sessions that terminate with exit code 0
    /// (e.g. user typed `exit` or `logout`) will close the tab automatically
    /// instead of showing the reconnect overlay.
    /// Defaults to `false` (show reconnect overlay).
    #[serde(default)]
    pub close_on_clean_exit: bool,
    /// macOS only: treat Option key as Meta/Alt (send ESC prefix).
    ///
    /// When `false` (default on macOS), the Option key produces composed
    /// characters according to the active keyboard layout (e.g. Option+L → @
    /// on German keyboard). When `true`, the Option key sends ESC-prefixed
    /// escape sequences (useful for emacs/vim users).
    ///
    /// On Linux this setting is ignored — Alt always sends ESC sequences.
    #[serde(default)]
    pub option_is_meta: bool,
    /// Confirm before pasting clipboard text that spans multiple lines.
    ///
    /// A multi-line paste runs every line the moment the newline arrives, so
    /// text copied from a web page can carry a hidden command that executes
    /// before it can be read (a "pastejacking" trap). When `true` (default), a
    /// paste containing a newline shows a preview and waits for confirmation;
    /// single-line pastes are never interrupted. When `false`, every paste goes
    /// straight to the terminal as before.
    #[serde(default = "default_true")]
    pub confirm_multiline_paste: bool,
    /// Let GTK compose dead keys and Compose sequences itself instead of the
    /// desktop's input method, opt-in, Linux only (issue #486).
    ///
    /// Plasma Keyboard composes nothing for a field that says it is a
    /// terminal, which every VTE terminal does, and GTK 4.20 and later leaves
    /// composing to the input method under Wayland, so `¨` then `o` types `o`.
    /// When `true`, the application sets `gtk-im-module` to `simple`, which
    /// composes in GTK. That turns off IBus and Fcitx (CJK input) for the whole
    /// application, so it stays off by default. A `GTK_IM_MODULE` in the
    /// environment takes precedence over the setting. Ignored on macOS.
    #[serde(default)]
    pub builtin_compose: bool,
}

fn default_font_family() -> String {
    "Monospace".to_string()
}

const fn default_font_size() -> u32 {
    12
}

const fn default_scrollback() -> u32 {
    10000
}

/// Default terminal theme: follow the desktop's light/dark preference.
///
/// Only reached when `color_theme` is absent from `settings.toml` — a fresh
/// install, or a config written before the field existed. Anyone who has ever
/// saved Preferences has an explicit value stored and keeps it.
fn default_color_theme() -> String {
    crate::terminal_themes::FOLLOW_SYSTEM_THEME.to_string()
}

fn default_cursor_shape() -> String {
    "Block".to_string()
}

fn default_cursor_blink() -> String {
    "On".to_string()
}

const fn default_scroll_on_output() -> bool {
    false
}

const fn default_scroll_on_keystroke() -> bool {
    true
}

const fn default_allow_hyperlinks() -> bool {
    true
}

const fn default_mouse_autohide() -> bool {
    true
}

const fn default_audible_bell() -> bool {
    false
}

/// Returns `true` when running inside a Flatpak sandbox.
///
/// In Flatpak, external file managers (Dolphin, Nautilus) cannot access
/// the sandbox's SSH agent, so mc is a better default — it runs inside
/// the sandbox and inherits `SSH_AUTH_SOCK` directly.
fn default_sftp_use_mc() -> bool {
    crate::flatpak::is_flatpak()
}

const fn default_show_scrollbar() -> bool {
    true
}

const fn default_keep_history_on_reconnect() -> bool {
    true
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: default_font_family(),
            font_size: default_font_size(),
            scrollback_lines: default_scrollback(),
            color_theme: default_color_theme(),
            cursor_shape: default_cursor_shape(),
            cursor_blink: default_cursor_blink(),
            scroll_on_output: default_scroll_on_output(),
            scroll_on_keystroke: default_scroll_on_keystroke(),
            allow_hyperlinks: default_allow_hyperlinks(),
            mouse_autohide: default_mouse_autohide(),
            audible_bell: default_audible_bell(),
            log_timestamps: false,
            sftp_use_mc: default_sftp_use_mc(),
            copy_on_select: false,
            allow_osc52_clipboard: false,
            disable_app_mouse_capture: false,
            wheel_pages_on_alt_screen: false,
            right_click_pastes: false,
            right_click_menu_when_captured: false,
            show_scrollbar: default_show_scrollbar(),
            local_shell_command: String::new(),
            keep_history_on_reconnect: default_keep_history_on_reconnect(),
            max_scrollback_on_reconnect: None,
            close_on_clean_exit: false,
            option_is_meta: false,
            confirm_multiline_paste: true,
            builtin_compose: false,
        }
    }
}

/// Logging settings
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)] // Logging modes are independent boolean flags
pub struct LoggingSettings {
    /// Enable session logging
    #[serde(default)]
    pub enabled: bool,
    /// Directory for log files (relative to config dir if not absolute)
    #[serde(default = "default_log_dir")]
    pub log_directory: PathBuf,
    /// Number of days to retain logs
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    /// Log terminal activity (change counts) - default mode
    #[serde(default = "default_true")]
    pub log_activity: bool,
    /// Log user input (commands)
    #[serde(default)]
    pub log_input: bool,
    /// Log full terminal output (transcript)
    #[serde(default)]
    pub log_output: bool,
    /// Prepend timestamps to session log lines. Formerly
    /// `[terminal] log_timestamps`, which an older file still carries.
    #[serde(default)]
    pub log_timestamps: bool,
}

fn default_log_dir() -> PathBuf {
    PathBuf::from("logs")
}

const fn default_retention_days() -> u32 {
    30
}

impl Default for LoggingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            log_directory: default_log_dir(),
            retention_days: default_retention_days(),
            log_activity: true,
            log_input: false,
            log_output: false,
            log_timestamps: false,
        }
    }
}

/// Secret storage settings
///
/// `Debug` is implemented manually (see below) rather than derived: the
/// `SecretString` fields redact themselves, but the `*_encrypted` fields are
/// plain `String`s holding a machine-key-encrypted credential, and a derived
/// `Debug` would print those ciphertexts verbatim. The manual impl redacts
/// every secret-bearing field, and `secret_settings_debug_does_not_leak` proves
/// it (M-PUBLIC-DEBUG).
#[derive(Clone, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)]
pub struct SecretSettings {
    /// Preferred secret backend
    #[serde(default = "default_secret_backend")]
    pub preferred_backend: SecretBackendType,
    /// Bitwarden CLI data directory for this account (`BITWARDENCLI_APPDATA_DIR`).
    ///
    /// `bw` keeps its server, login and vault cache in one directory, so it can
    /// be signed in to one account per directory. `None` is `bw`'s own default
    /// directory, which is what every existing setup uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_data_dir: Option<PathBuf>,
    /// Bitwarden server for this account (self-hosted or EU), applied with
    /// `bw config server` before an API-key login. `None` leaves the server
    /// `bw` already has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_server_url: Option<String>,
    /// Name the user gave the default backend, shown wherever a backend is
    /// chosen. `None` shows the backend's own name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_profile_name: Option<String>,
    /// Named backends configured besides this default one.
    ///
    /// Each profile carries a complete [`SecretSettings`] of its own, so two
    /// profiles may use the same backend type with different accounts (a home
    /// and a work Bitwarden). A connection or group picks one by id in its
    /// `secret_backend`; see [`Self::for_profile`]. Only the top-level settings
    /// hold profiles: a profile's own list is always empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backend_profiles: Vec<SecretBackendProfile>,
    /// Organization a Bitwarden backend creates RustConn's entries in, with
    /// `bitwarden_collection_id`; `None` (the default) is the personal vault.
    /// Entries that already exist stay where they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_organization_id: Option<String>,
    /// The collection of `bitwarden_organization_id` new entries go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_collection_id: Option<String>,
    /// "Organization / Collection", as shown when it was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_save_location: Option<String>,
    /// Suffix for this backend's system-keyring entries (its master password,
    /// token or passphrase): `None` for the default backend, the profile id
    /// for a profile, so two profiles of one type never share an entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyring_scope: Option<String>,
    /// Enable fallback to libsecret if `KeePassXC` unavailable
    #[serde(default = "default_true")]
    pub enable_fallback: bool,
    /// Path to `KeePass` database file (.kdbx)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdbx_path: Option<PathBuf>,
    /// Whether `KeePass` integration is enabled
    #[serde(default)]
    pub kdbx_enabled: bool,
    /// `KeePass` database password (NOT serialized for security - runtime only)
    #[serde(skip)]
    pub kdbx_password: Option<SecretString>,
    /// Encrypted `KeePass` password for persistence (base64 encoded)
    /// Uses machine-specific key derivation for security
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdbx_password_encrypted: Option<String>,
    /// Path to `KeePass` key file (.keyx or .key) - alternative to password
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdbx_key_file: Option<PathBuf>,
    /// Whether to use key file for authentication
    #[serde(default)]
    pub kdbx_use_key_file: bool,
    /// Whether to use password for authentication
    #[serde(default = "default_true")]
    pub kdbx_use_password: bool,
    /// `YubiKey` Challenge-Response slot for unlocking the database, as
    /// `slot[:serial]` (e.g. `"2"` or `"2:12345678"`). Passed to
    /// `keepassxc-cli` as `-y <slot[:serial]>` and composed with the master
    /// password and/or key file. `None` means no hardware-key second factor,
    /// which is the historical behaviour. Not a secret — a slot number and
    /// serial identify the key, they do not authenticate as it — so it is
    /// serialized in plaintext like the key-file path above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdbx_yubikey_slot: Option<String>,
    /// Bitwarden master password (NOT serialized for security - runtime only)
    #[serde(skip)]
    pub bitwarden_password: Option<SecretString>,
    /// Encrypted Bitwarden master password for persistence (hex encoded)
    /// Uses machine-specific key derivation for security
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_password_encrypted: Option<String>,
    /// Whether to use API key authentication for Bitwarden
    #[serde(default)]
    pub bitwarden_use_api_key: bool,
    /// Bitwarden API client_id (NOT serialized - runtime only)
    #[serde(skip)]
    pub bitwarden_client_id: Option<SecretString>,
    /// Encrypted Bitwarden client_id for persistence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_client_id_encrypted: Option<String>,
    /// Bitwarden API client_secret (NOT serialized - runtime only)
    #[serde(skip)]
    pub bitwarden_client_secret: Option<SecretString>,
    /// Encrypted Bitwarden client_secret for persistence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitwarden_client_secret_encrypted: Option<String>,
    /// Whether to save Bitwarden master password to libsecret
    #[serde(default)]
    pub bitwarden_save_to_keyring: bool,
    /// Whether to save KeePass password to system keyring (libsecret/KWallet)
    #[serde(default)]
    pub kdbx_save_to_keyring: bool,
    /// 1Password service account token (NOT serialized - runtime only)
    #[serde(skip)]
    pub onepassword_service_account_token: Option<SecretString>,
    /// Encrypted 1Password service account token for persistence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onepassword_service_account_token_encrypted: Option<String>,
    /// Whether to save 1Password token to system keyring
    #[serde(default)]
    pub onepassword_save_to_keyring: bool,
    /// Passbolt GPG passphrase (NOT serialized - runtime only)
    #[serde(skip)]
    pub passbolt_passphrase: Option<SecretString>,
    /// Encrypted Passbolt GPG passphrase for persistence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passbolt_passphrase_encrypted: Option<String>,
    /// Whether to save Passbolt passphrase to system keyring
    #[serde(default)]
    pub passbolt_save_to_keyring: bool,
    /// Passbolt server URL for web vault access
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passbolt_server_url: Option<String>,
    /// Pass password store directory (defaults to ~/.password-store)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_store_dir: Option<PathBuf>,
    /// Open the KeePass (kdbx) backend read-only (refuses writes). Default
    /// false. Enforced by the `KeePassStatus` writers (save, delete, rename),
    /// which take this flag as a required parameter and return
    /// `SecretError::ReadOnly` before running `keepassxc-cli`. Reads are
    /// unaffected.
    #[serde(default)]
    pub kdbx_read_only: bool,
    /// Widen KeePass (kdbx) reads to the whole vault, not just the RustConn
    /// scope. Read-widening only (#327-safe).
    #[serde(default)]
    pub kdbx_root_search: bool,
    /// Open the Bitwarden backend read-only (refuses writes). Default false.
    #[serde(default)]
    pub bitwarden_read_only: bool,
    /// Widen Bitwarden reads to the whole vault, not just the RustConn scope.
    #[serde(default)]
    pub bitwarden_root_search: bool,
    /// Keep a persistent `bw serve` process for the session instead of spawning
    /// one `bw` per vault operation. Faster (the unlocked vault stays in memory
    /// and answers over a local loopback socket) but holds the decrypted vault
    /// in the CLI process for the whole unlocked session. Falls back to
    /// spawn-per-call automatically when the CLI is too old or the transport
    /// fails. Default false (feature `bitwarden-serve`). See W2.
    #[serde(default)]
    pub bitwarden_persistent_cli: bool,
    /// Open the 1Password backend read-only (refuses writes). Default false.
    #[serde(default)]
    pub onepassword_read_only: bool,
    /// Widen 1Password reads to the whole vault, not just the RustConn scope.
    #[serde(default)]
    pub onepassword_root_search: bool,
    /// Open the Passbolt backend read-only (refuses writes). Default false.
    #[serde(default)]
    pub passbolt_read_only: bool,
    /// Widen Passbolt reads to the whole vault, not just the RustConn scope.
    #[serde(default)]
    pub passbolt_root_search: bool,
    /// Open the Pass backend read-only (refuses writes). Default false.
    #[serde(default)]
    pub pass_read_only: bool,
    /// Widen Pass reads to the store root, not just the `rustconn/` subtree.
    #[serde(default)]
    pub pass_root_search: bool,
    /// Open the Proton Pass backend read-only (refuses writes). Default false.
    #[serde(default)]
    pub proton_pass_read_only: bool,
    /// Widen Proton Pass reads to every vault, not just the `RustConn` vault.
    #[serde(default)]
    pub proton_pass_root_search: bool,
    /// Path to the portable encrypted credential file.
    ///
    /// Can point to a cloud-synced directory (Dropbox, Syncthing, etc.) so the
    /// same file is accessible from multiple machines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable_file_path: Option<PathBuf>,
    /// Portable file passphrase (NOT serialized — runtime only).
    ///
    /// Set after the user unlocks the portable file at the start of a session.
    #[serde(skip)]
    pub portable_passphrase: Option<SecretString>,
    /// Machine-local encrypted copy of the portable passphrase for convenience.
    ///
    /// Encrypted with the machine key (same as other `*_encrypted` fields) so
    /// the user does not have to re-enter the passphrase every session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable_passphrase_encrypted: Option<String>,
    /// Whether to save the portable passphrase to the system keyring.
    #[serde(default)]
    pub portable_save_to_keyring: bool,
    /// When RustConn asks to unlock this backend if no password is stored for
    /// it. Not written while it is the default, so a file saved by this version
    /// is the same as before for anyone who never touched it.
    #[serde(default, skip_serializing_if = "UnlockMode::is_default")]
    pub unlock_mode: UnlockMode,
}

/// When RustConn asks the user to unlock a backend whose password it does not
/// store (Bitwarden, KeePass database, portable file).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockMode {
    /// At the first connection that needs the backend, in the context of that
    /// connection.
    #[default]
    OnDemand,
    /// Once, right after the window is shown. Ignored for backend profiles.
    AtStartup,
    /// Never on its own: the user unlocks from Settings or the lock indicator,
    /// and the startup banner stays up while the backend is locked.
    Manual,
}

impl UnlockMode {
    /// Whether this is the default, for `skip_serializing_if`.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::OnDemand)
    }
}

const fn default_true() -> bool {
    true
}

/// Default start page for the tunnelled browser (see
/// [`UiSettings::tunnel_browser_start_url`]).
fn default_tunnel_start_url() -> String {
    "https://www.google.com".to_string()
}

/// Default secret backend, chosen per platform.
///
/// macOS ships the system Keychain (Security.framework) and has no libsecret,
/// so a fresh install defaults to [`SecretBackendType::MacOsKeychain`] there.
/// Every other platform defaults to [`SecretBackendType::LibSecret`].
fn default_secret_backend() -> SecretBackendType {
    #[cfg(target_os = "macos")]
    {
        SecretBackendType::MacOsKeychain
    }
    #[cfg(not(target_os = "macos"))]
    {
        SecretBackendType::LibSecret
    }
}

impl std::fmt::Debug for SecretSettings {
    /// Redacts every secret-bearing field.
    ///
    /// `SecretString` redacts itself, but the `*_encrypted` fields are plain
    /// `String` ciphertexts a derived `Debug` would print verbatim. Both kinds
    /// are shown as a presence marker (`<set>` / `<none>`) so a debug dump still
    /// tells you whether a credential is configured without disclosing it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        /// Presence marker for an `Option` holding a secret, without its value.
        fn redacted<T>(opt: Option<&T>) -> &'static str {
            if opt.is_some() { "<set>" } else { "<none>" }
        }

        f.debug_struct("SecretSettings")
            .field("preferred_backend", &self.preferred_backend)
            .field("bitwarden_data_dir", &self.bitwarden_data_dir)
            .field("bitwarden_server_url", &self.bitwarden_server_url)
            .field("default_profile_name", &self.default_profile_name)
            .field("backend_profiles", &self.backend_profiles)
            .field("bitwarden_organization_id", &self.bitwarden_organization_id)
            .field("bitwarden_collection_id", &self.bitwarden_collection_id)
            .field("bitwarden_save_location", &self.bitwarden_save_location)
            .field("keyring_scope", &self.keyring_scope)
            .field("enable_fallback", &self.enable_fallback)
            .field("kdbx_path", &self.kdbx_path)
            .field("kdbx_enabled", &self.kdbx_enabled)
            .field("kdbx_password", &redacted(self.kdbx_password.as_ref()))
            .field(
                "kdbx_password_encrypted",
                &redacted(self.kdbx_password_encrypted.as_ref()),
            )
            .field("kdbx_key_file", &self.kdbx_key_file)
            .field("kdbx_use_key_file", &self.kdbx_use_key_file)
            .field("kdbx_use_password", &self.kdbx_use_password)
            .field("kdbx_yubikey_slot", &self.kdbx_yubikey_slot)
            .field("kdbx_read_only", &self.kdbx_read_only)
            .field("kdbx_root_search", &self.kdbx_root_search)
            .field(
                "bitwarden_password",
                &redacted(self.bitwarden_password.as_ref()),
            )
            .field(
                "bitwarden_password_encrypted",
                &redacted(self.bitwarden_password_encrypted.as_ref()),
            )
            .field("bitwarden_use_api_key", &self.bitwarden_use_api_key)
            .field(
                "bitwarden_client_id",
                &redacted(self.bitwarden_client_id.as_ref()),
            )
            .field(
                "bitwarden_client_id_encrypted",
                &redacted(self.bitwarden_client_id_encrypted.as_ref()),
            )
            .field(
                "bitwarden_client_secret",
                &redacted(self.bitwarden_client_secret.as_ref()),
            )
            .field(
                "bitwarden_client_secret_encrypted",
                &redacted(self.bitwarden_client_secret_encrypted.as_ref()),
            )
            .field("bitwarden_save_to_keyring", &self.bitwarden_save_to_keyring)
            .field("kdbx_save_to_keyring", &self.kdbx_save_to_keyring)
            .field(
                "onepassword_service_account_token",
                &redacted(self.onepassword_service_account_token.as_ref()),
            )
            .field(
                "onepassword_service_account_token_encrypted",
                &redacted(self.onepassword_service_account_token_encrypted.as_ref()),
            )
            .field(
                "onepassword_save_to_keyring",
                &self.onepassword_save_to_keyring,
            )
            .field(
                "passbolt_passphrase",
                &redacted(self.passbolt_passphrase.as_ref()),
            )
            .field(
                "passbolt_passphrase_encrypted",
                &redacted(self.passbolt_passphrase_encrypted.as_ref()),
            )
            .field("passbolt_save_to_keyring", &self.passbolt_save_to_keyring)
            .field("passbolt_server_url", &self.passbolt_server_url)
            .field("pass_store_dir", &self.pass_store_dir)
            .field("bitwarden_read_only", &self.bitwarden_read_only)
            .field("bitwarden_root_search", &self.bitwarden_root_search)
            .field("bitwarden_persistent_cli", &self.bitwarden_persistent_cli)
            .field("onepassword_read_only", &self.onepassword_read_only)
            .field("onepassword_root_search", &self.onepassword_root_search)
            .field("passbolt_read_only", &self.passbolt_read_only)
            .field("passbolt_root_search", &self.passbolt_root_search)
            .field("pass_read_only", &self.pass_read_only)
            .field("pass_root_search", &self.pass_root_search)
            .field("proton_pass_read_only", &self.proton_pass_read_only)
            .field("proton_pass_root_search", &self.proton_pass_root_search)
            .field("portable_file_path", &self.portable_file_path)
            .field(
                "portable_passphrase",
                &redacted(self.portable_passphrase.as_ref()),
            )
            .field(
                "portable_passphrase_encrypted",
                &redacted(self.portable_passphrase_encrypted.as_ref()),
            )
            .field("portable_save_to_keyring", &self.portable_save_to_keyring)
            .field("unlock_mode", &self.unlock_mode)
            .finish()
    }
}

impl Default for SecretSettings {
    fn default() -> Self {
        Self {
            preferred_backend: default_secret_backend(),
            bitwarden_data_dir: None,
            bitwarden_server_url: None,
            default_profile_name: None,
            backend_profiles: Vec::new(),
            bitwarden_organization_id: None,
            bitwarden_collection_id: None,
            bitwarden_save_location: None,
            keyring_scope: None,
            enable_fallback: true,
            kdbx_path: None,
            kdbx_enabled: false,
            kdbx_password: None,
            kdbx_password_encrypted: None,
            kdbx_key_file: None,
            kdbx_use_key_file: false,
            kdbx_use_password: true,
            kdbx_yubikey_slot: None,
            bitwarden_password: None,
            bitwarden_password_encrypted: None,
            bitwarden_use_api_key: false,
            bitwarden_client_id: None,
            bitwarden_client_id_encrypted: None,
            bitwarden_client_secret: None,
            bitwarden_client_secret_encrypted: None,
            bitwarden_save_to_keyring: false,
            kdbx_save_to_keyring: false,
            onepassword_service_account_token: None,
            onepassword_service_account_token_encrypted: None,
            onepassword_save_to_keyring: false,
            passbolt_passphrase: None,
            passbolt_passphrase_encrypted: None,
            passbolt_save_to_keyring: false,
            passbolt_server_url: None,
            pass_store_dir: None,
            bitwarden_read_only: false,
            bitwarden_root_search: false,
            bitwarden_persistent_cli: false,
            onepassword_read_only: false,
            onepassword_root_search: false,
            passbolt_read_only: false,
            passbolt_root_search: false,
            pass_read_only: false,
            pass_root_search: false,
            proton_pass_read_only: false,
            proton_pass_root_search: false,
            kdbx_read_only: false,
            kdbx_root_search: false,
            portable_file_path: None,
            portable_passphrase: None,
            portable_passphrase_encrypted: None,
            portable_save_to_keyring: false,
            unlock_mode: UnlockMode::OnDemand,
        }
    }
}

impl PartialEq for SecretSettings {
    fn eq(&self, other: &Self) -> bool {
        self.preferred_backend == other.preferred_backend
            && self.bitwarden_data_dir == other.bitwarden_data_dir
            && self.bitwarden_server_url == other.bitwarden_server_url
            && self.default_profile_name == other.default_profile_name
            && self.backend_profiles == other.backend_profiles
            && self.bitwarden_organization_id == other.bitwarden_organization_id
            && self.bitwarden_collection_id == other.bitwarden_collection_id
            && self.bitwarden_save_location == other.bitwarden_save_location
            && self.keyring_scope == other.keyring_scope
            && self.enable_fallback == other.enable_fallback
            && self.kdbx_path == other.kdbx_path
            && self.kdbx_enabled == other.kdbx_enabled
            && self.kdbx_key_file == other.kdbx_key_file
            && self.kdbx_use_key_file == other.kdbx_use_key_file
            && self.kdbx_use_password == other.kdbx_use_password
            && self.kdbx_yubikey_slot == other.kdbx_yubikey_slot
            && self.kdbx_password_encrypted == other.kdbx_password_encrypted
            && self.kdbx_save_to_keyring == other.kdbx_save_to_keyring
            && self.bitwarden_password_encrypted == other.bitwarden_password_encrypted
            && self.bitwarden_use_api_key == other.bitwarden_use_api_key
            && self.bitwarden_client_id_encrypted == other.bitwarden_client_id_encrypted
            && self.bitwarden_client_secret_encrypted == other.bitwarden_client_secret_encrypted
            && self.bitwarden_save_to_keyring == other.bitwarden_save_to_keyring
            && self.onepassword_service_account_token_encrypted
                == other.onepassword_service_account_token_encrypted
            && self.onepassword_save_to_keyring == other.onepassword_save_to_keyring
            && self.passbolt_passphrase_encrypted == other.passbolt_passphrase_encrypted
            && self.passbolt_save_to_keyring == other.passbolt_save_to_keyring
            && self.passbolt_server_url == other.passbolt_server_url
            && self.pass_store_dir == other.pass_store_dir
            && self.bitwarden_read_only == other.bitwarden_read_only
            && self.bitwarden_root_search == other.bitwarden_root_search
            && self.bitwarden_persistent_cli == other.bitwarden_persistent_cli
            && self.onepassword_read_only == other.onepassword_read_only
            && self.onepassword_root_search == other.onepassword_root_search
            && self.passbolt_read_only == other.passbolt_read_only
            && self.passbolt_root_search == other.passbolt_root_search
            && self.pass_read_only == other.pass_read_only
            && self.pass_root_search == other.pass_root_search
            && self.proton_pass_read_only == other.proton_pass_read_only
            && self.proton_pass_root_search == other.proton_pass_root_search
            && self.kdbx_read_only == other.kdbx_read_only
            && self.kdbx_root_search == other.kdbx_root_search
            && self.portable_file_path == other.portable_file_path
            && self.portable_passphrase_encrypted == other.portable_passphrase_encrypted
            && self.portable_save_to_keyring == other.portable_save_to_keyring
            && self.unlock_mode == other.unlock_mode
        // Note: runtime-only SecretString fields (kdbx_password, bitwarden_password,
        // bitwarden_client_id, bitwarden_client_secret, onepassword_service_account_token,
        // passbolt_passphrase, portable_passphrase) are intentionally excluded — they are
        // #[serde(skip)] and not persisted, so they shouldn't affect settings equality.
    }
}

impl Eq for SecretSettings {}

/// System-keyring entries orphaned by a settings change.
///
/// Produced by [`SecretSettings::keyring_revocations`]; each flag marks a
/// credential whose backend no longer stores it in the system keyring, so the
/// stale entry has to be removed. Kept as a plain flag record rather than a set
/// so the caller can name each keyring key explicitly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent flag per keyring entry; a set would hide which key is meant"
)]
pub struct KeyringRevocations {
    /// The KeePass database password entry is stale.
    pub kdbx_password: bool,
    /// The Bitwarden master password entry is stale.
    pub bitwarden_password: bool,
    /// The Bitwarden API `client_id` / `client_secret` entries are stale.
    pub bitwarden_api_credentials: bool,
    /// The 1Password service account token entry is stale.
    pub onepassword_token: bool,
    /// The Passbolt GPG passphrase entry is stale.
    pub passbolt_passphrase: bool,
    /// The portable encrypted file passphrase entry is stale.
    pub portable_passphrase: bool,
}

impl KeyringRevocations {
    /// Reports whether anything needs revoking at all.
    #[must_use]
    pub const fn any(&self) -> bool {
        self.kdbx_password
            || self.bitwarden_password
            || self.bitwarden_api_credentials
            || self.onepassword_token
            || self.passbolt_passphrase
            || self.portable_passphrase
    }
}

/// Secret backend type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretBackendType {
    /// `KeePassXC` browser integration
    KeePassXc,
    /// Direct KDBX file access (GNOME Secrets, `OneKeePass`, KeePass compatible)
    KdbxFile,
    /// libsecret (GNOME Keyring/KDE Wallet)
    #[default]
    LibSecret,
    /// Bitwarden CLI
    Bitwarden,
    /// 1Password CLI
    OnePassword,
    /// Passbolt CLI
    Passbolt,
    /// Pass (Unix Password Manager)
    Pass,
    /// macOS Keychain (Security.framework)
    MacOsKeychain,
    /// Application-managed encrypted file (no system keyring required).
    ///
    /// Per-entry AES-256-GCM blobs stored under the user data dir; serialized
    /// as `"encrypted_file"` via `#[serde(rename_all = "snake_case")]`. Kept
    /// last so existing configs round-trip unchanged.
    EncryptedFile,
    /// Portable encrypted file — passphrase-based, cloud-syncable.
    ///
    /// Uses the same AES-256-GCM primitive as [`Self::EncryptedFile`], but a
    /// different key scheme: instead of deriving a key per entry from a
    /// machine-specific key, it derives one key-encryption-key from a
    /// user-supplied passphrase (Argon2id) that unwraps a single random
    /// data-encryption key shared by every entry (see
    /// `secret::portable_encrypted_file`). That is what lets the file live in a
    /// cloud-synced directory and open on any machine with the same passphrase,
    /// and what makes a passphrase change rewrap 32 bytes rather than
    /// re-encrypt every credential.
    PortableEncryptedFile,
    /// Proton Pass CLI (`pass-cli`). Appended after the older variants so
    /// existing configs round-trip unchanged.
    ProtonPass,
}

/// A named secret backend configured besides the default one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretBackendProfile {
    /// What connections and groups refer to it by.
    pub id: Uuid,
    /// Name the user gave it ("Bitwarden - Work").
    pub name: String,
    /// The backend and its configuration. `preferred_backend` is the type.
    pub settings: SecretSettings,
}

impl SecretBackendProfile {
    /// The `bw` data directory of the profile `id`: `<data_root>/bitwarden/<id>`.
    ///
    /// The only directory a profile ever uses, and the only one removing the
    /// profile deletes (see [`remove_profile_data_dir`]). The value stored
    /// in the file is not trusted: [`SecretSettings::normalize_profiles`]
    /// puts this one back on load.
    #[must_use]
    pub fn data_dir(data_root: &std::path::Path, id: Uuid) -> std::path::PathBuf {
        data_root.join("bitwarden").join(id.to_string())
    }

    /// A new profile of type `backend`, named `name`.
    ///
    /// Copies nothing from the default backend's configuration: a profile is
    /// a separate account. Every profile gets its own keyring scope and its
    /// own `bw` data directory under `data_root` (used only while its type is
    /// Bitwarden), so it signs in and remembers its secrets independently.
    #[must_use]
    pub fn new(name: String, backend: SecretBackendType, data_root: &std::path::Path) -> Self {
        let id = Uuid::new_v4();
        let settings = SecretSettings {
            preferred_backend: backend,
            bitwarden_data_dir: Some(Self::data_dir(data_root, id)),
            keyring_scope: Some(id.to_string()),
            ..SecretSettings::default()
        };
        Self { id, name, settings }
    }
}

/// Deletes the `bw` data directory of the profile `id`, after making sure it
/// is that profile's own directory under `data_root`.
///
/// The directory is resolved on disk and must be exactly
/// `<data_root>/bitwarden/<id>`, a real directory and not a link to one;
/// anything else is refused and left alone, since the deletion cannot be
/// undone. A directory that does not exist is nothing to delete.
///
/// # Errors
/// Returns why the directory was refused or could not be deleted.
pub fn remove_profile_data_dir(data_root: &std::path::Path, id: Uuid) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let dir = SecretBackendProfile::data_dir(data_root, id);
    let meta = match std::fs::symlink_metadata(&dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("{} is not a directory", dir.display()),
        ));
    }
    let parent = std::fs::canonicalize(data_root.join("bitwarden"))?;
    let real = std::fs::canonicalize(&dir)?;
    let name_matches = real
        .file_name()
        .is_some_and(|name| name == std::ffi::OsStr::new(&id.to_string()));
    if !name_matches || real.parent() != Some(parent.as_path()) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("{} is not the profile's own directory", real.display()),
        ));
    }
    std::fs::remove_dir_all(real)
}

/// What `secret_backends.toml` holds: the backend profiles and the name of
/// the default backend, kept apart from `config.toml`.
///
/// An older `RustConn` that saves `config.toml` writes back only the fields
/// it knows, so profiles kept there would be dropped without a word. In a
/// file of their own they survive a run of an older version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendProfilesFile {
    /// [`SecretSettings::default_profile_name`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_profile_name: Option<String>,
    /// [`SecretSettings::backend_profiles`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backend_profiles: Vec<SecretBackendProfile>,
}

impl BackendProfilesFile {
    /// True when there is nothing to keep.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.default_profile_name.is_none() && self.backend_profiles.is_empty()
    }
}

impl SecretSettings {
    /// Takes the profiles and the default backend's name out of these
    /// settings, leaving them as an older `RustConn` would write them.
    pub fn take_profiles(&mut self) -> BackendProfilesFile {
        BackendProfilesFile {
            default_profile_name: self.default_profile_name.take(),
            backend_profiles: std::mem::take(&mut self.backend_profiles),
        }
    }

    /// Restores every profile's runtime secrets from their encrypted copies.
    ///
    /// The default backend's are restored lazily, for its type only; a
    /// profile's are few and decrypting is local and instant, so all of them
    /// are restored at once. Secrets kept in the system keyring are read
    /// separately (they may block).
    pub fn decrypt_profile_secrets(&mut self) {
        for profile in &mut self.backend_profiles {
            let s = &mut profile.settings;
            if s.kdbx_password.is_none() && s.kdbx_password_encrypted.is_some() {
                s.decrypt_password();
            }
            if s.bitwarden_password.is_none() && s.bitwarden_password_encrypted.is_some() {
                s.decrypt_bitwarden_password();
            }
            if s.bitwarden_client_id_encrypted.is_some()
                || s.bitwarden_client_secret_encrypted.is_some()
            {
                s.decrypt_bitwarden_api_credentials();
            }
            if s.onepassword_service_account_token.is_none()
                && s.onepassword_service_account_token_encrypted.is_some()
            {
                s.decrypt_onepassword_token();
            }
            if s.passbolt_passphrase.is_none() && s.passbolt_passphrase_encrypted.is_some() {
                s.decrypt_passbolt_passphrase();
            }
            if s.portable_passphrase.is_none() && s.portable_passphrase_encrypted.is_some() {
                s.decrypt_portable_passphrase();
            }
        }
    }

    /// Fills each runtime-only secret still empty here from `previous`, for
    /// the default backend and for every profile `previous` also has.
    ///
    /// For settings that were just collected from a dialog, which leaves
    /// password entries blank: without this, saving would forget the secrets
    /// loaded at startup until the next start (issue #259).
    pub fn restore_runtime_secrets(&mut self, previous: &Self) {
        fn fill(slot: &mut Option<SecretString>, from: Option<&SecretString>) {
            if slot.is_none() {
                *slot = from.cloned();
            }
        }
        fn one(to: &mut SecretSettings, from: &SecretSettings) {
            fill(&mut to.kdbx_password, from.kdbx_password.as_ref());
            fill(&mut to.bitwarden_password, from.bitwarden_password.as_ref());
            fill(
                &mut to.bitwarden_client_id,
                from.bitwarden_client_id.as_ref(),
            );
            fill(
                &mut to.bitwarden_client_secret,
                from.bitwarden_client_secret.as_ref(),
            );
            fill(
                &mut to.onepassword_service_account_token,
                from.onepassword_service_account_token.as_ref(),
            );
            fill(
                &mut to.passbolt_passphrase,
                from.passbolt_passphrase.as_ref(),
            );
            fill(
                &mut to.portable_passphrase,
                from.portable_passphrase.as_ref(),
            );
        }
        one(self, previous);
        for profile in &mut self.backend_profiles {
            if let Some(old) = previous
                .backend_profiles
                .iter()
                .find(|p| p.id == profile.id)
            {
                one(&mut profile.settings, &old.settings);
            }
        }
    }

    /// Puts every profile back in the shape the rest of the code relies on.
    ///
    /// A profile is one backend: its own settings never hold profiles or a
    /// default-profile name, and its keyring scope is its id. Both are only
    /// set that way by [`SecretBackendProfile::new`], so a hand-edited or
    /// damaged config file is corrected here when it is loaded, rather than
    /// trusted.
    ///
    /// A profile's `bw` data directory is put back to
    /// [`SecretBackendProfile::data_dir`] under `data_root` as well, since
    /// removing the profile deletes that directory.
    pub fn normalize_profiles(&mut self, data_root: &std::path::Path) {
        for profile in &mut self.backend_profiles {
            let s = &mut profile.settings;
            let dir = Some(SecretBackendProfile::data_dir(data_root, profile.id));
            if s.bitwarden_data_dir != dir {
                tracing::warn!(
                    profile = %profile.id,
                    "Secret backend profile named another bw data directory; reset to its own"
                );
                s.bitwarden_data_dir = dir;
            }
            if !s.backend_profiles.is_empty() || s.default_profile_name.is_some() {
                tracing::warn!(
                    profile = %profile.id,
                    "Secret backend profile held profiles of its own; dropped"
                );
                s.backend_profiles.clear();
                s.default_profile_name = None;
            }
            let scope = Some(profile.id.to_string());
            if s.keyring_scope != scope {
                tracing::warn!(
                    profile = %profile.id,
                    "Secret backend profile had another keyring scope; reset to its id"
                );
                s.keyring_scope = scope;
            }
        }
    }

    /// Whether `profile` names a backend that can be used here: `None` (the
    /// default backend), or the id of a profile configured on this computer.
    #[must_use]
    pub fn has_profile(&self, profile: Option<Uuid>) -> bool {
        profile.is_none_or(|id| self.backend_profiles.iter().any(|p| p.id == id))
    }

    /// The database of a selected profile, or the effective default database.
    ///
    /// A narrowed profile retains its UUID as its keyring scope. Its database
    /// remains authoritative even when no file is configured for that profile.
    #[must_use]
    pub fn database_for<'a>(
        &'a self,
        profile: Option<Uuid>,
        local: Option<&'a std::path::Path>,
    ) -> Option<&'a std::path::Path> {
        if let Some(id) = profile {
            if let Some(found) = self.backend_profiles.iter().find(|p| p.id == id) {
                return found.settings.kdbx_path.as_deref();
            }
            if self
                .keyring_scope
                .as_deref()
                .and_then(|s| Uuid::parse_str(s).ok())
                == Some(id)
            {
                return self.kdbx_path.as_deref();
            }
        }
        local.or(self.kdbx_path.as_deref())
    }

    /// Mutable runtime settings for this exact profile; never substitutes the default.
    pub fn exact_profile_mut(&mut self, profile: Option<Uuid>) -> Option<&mut Self> {
        match profile {
            None => Some(self),
            Some(id) => self
                .backend_profiles
                .iter_mut()
                .find(|p| p.id == id)
                .map(|p| &mut p.settings),
        }
    }

    /// The settings vault operations use for the backend `profile` names.
    ///
    /// `None`, and an id with no profile (a choice made on another computer,
    /// or a profile since removed), give these default settings, so such a
    /// connection falls back to the default backend rather than failing.
    #[must_use]
    pub fn for_profile(&self, profile: Option<Uuid>) -> &Self {
        profile
            .and_then(|id| self.backend_profiles.iter().find(|p| p.id == id))
            .map_or(self, |p| &p.settings)
    }
}

impl SecretBackendType {
    /// Returns the untranslated name to show a user for this backend.
    ///
    /// Wrap the result in `i18n()` at the call site. The product names are not
    /// translated; the three descriptive ones are, which is why this returns the
    /// English form rather than a localised string.
    ///
    /// This exists because the alternative is `format!("{self:?}")`, and the
    /// startup banner did exactly that — telling users their backend was
    /// `MacOsKeychain` or `LibSecret`, which are Rust variant names and not
    /// anything the interface calls them. Any message naming a backend goes
    /// through here so the name cannot drift per call site.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::KeePassXc => "KeePassXC",
            Self::KdbxFile => "KDBX file",
            Self::LibSecret => "libsecret",
            Self::Bitwarden => "Bitwarden",
            Self::OnePassword => "1Password",
            Self::Passbolt => "Passbolt",
            // Lowercase because that is the program's name: `pass`, the standard
            // unix password manager. Capitalising it made the selector row read
            // as a product called "Pass" while the row's own description, the
            // status label and the documentation all say `pass`.
            Self::Pass => "pass",
            Self::MacOsKeychain => "macOS Keychain",
            Self::EncryptedFile => "Encrypted file",
            Self::PortableEncryptedFile => "Portable encrypted file",
            Self::ProtonPass => "Proton Pass",
        }
    }

    /// Maps a [`SecretBackend::backend_id`] string back to its configuration variant.
    ///
    /// Needed because [`crate::secret::StoreOutcome::Fallback`] and its retrieve
    /// counterpart report *which backend answered* as a `backend_id`, and a
    /// message that has to name that backend needs a [`Self`] to call
    /// [`Self::display_name`] on. Returns `None` for an unrecognised id rather
    /// than guessing, so a caller can fall back to printing the raw id.
    ///
    /// `keepassxc` and `kdbx_file` are listed but cannot occur today: KDBX is
    /// reached through `KeePassStatus` and the `keepassxc-cli` binary, not
    /// through a [`SecretBackend`] implementation, so no chain ever reports
    /// those ids. They are here so that changing that does not silently start
    /// printing a raw id.
    ///
    /// [`SecretBackend`]: crate::secret::SecretBackend
    /// [`SecretBackend::backend_id`]: crate::secret::SecretBackend::backend_id
    #[must_use]
    pub fn from_backend_id(backend_id: &str) -> Option<Self> {
        match backend_id {
            "keepassxc" => Some(Self::KeePassXc),
            "kdbx_file" => Some(Self::KdbxFile),
            "libsecret" => Some(Self::LibSecret),
            "bitwarden" => Some(Self::Bitwarden),
            "onepassword" => Some(Self::OnePassword),
            "passbolt" => Some(Self::Passbolt),
            "pass" => Some(Self::Pass),
            "macos_keychain" => Some(Self::MacOsKeychain),
            "encrypted_file" => Some(Self::EncryptedFile),
            "portable_encrypted_file" => Some(Self::PortableEncryptedFile),
            "proton_pass" => Some(Self::ProtonPass),
            _ => None,
        }
    }
}

/// Color scheme preference
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorScheme {
    /// Follow system preference
    #[default]
    System,
    /// Force light theme
    Light,
    /// Force dark theme
    Dark,
}

/// Which GSK renderer the GUI should ask GTK for.
///
/// GTK offers no API for this — the `GSK_RENDERER` environment variable is the
/// only interface, and it must be set before `gtk_init`. The value is therefore
/// read at startup and takes effect on the next launch, not immediately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RendererPreference {
    /// Let RustConn decide per environment.
    ///
    /// Picks software rendering where the GPU path is known to be worse: X11
    /// sessions whose compositor paints GTK4 popovers blank until hovered
    /// (issue #85), and macOS guests running under a hypervisor, where the
    /// paravirtualised GPU offers Metal but no accelerated OpenGL, so GSK's GL
    /// renderer lands on a software fallback that is slower than Cairo and
    /// burns CPU (issue #274). Everywhere else GTK's own default stands.
    #[default]
    Auto,
    /// Always let GTK choose its default (GPU) renderer.
    ///
    /// The way out for a user whom [`Self::Auto`] downgrades unnecessarily —
    /// an X11 session with a working driver, for instance.
    Gpu,
    /// Always use the Cairo (software) renderer.
    Software,
}

impl RendererPreference {
    /// Returns the untranslated label for this preference.
    ///
    /// Wrap the result in `i18n()` at the call site.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Gpu => "Hardware (GPU)",
            Self::Software => "Software (Cairo)",
        }
    }
}

/// Text size of the sidebar connection-list rows.
///
/// Scales only the row *label* font — not the whole window — so icons,
/// expanders and the row's fixed-size suffix indicators keep their metrics.
/// The GUI maps each variant to a CSS class on the connection list
/// (`sidebar-font-s` / `sidebar-font-l`); [`Self::Medium`] applies no class and
/// inherits the theme default. A per-label class is used rather than a
/// `window`-level `font-size`, which cascades unpredictably in GTK4 (VTE and
/// em-based metrics) and leaves text floating inside the rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarFontSize {
    /// Smaller label text — fits more hosts on screen (issue #379).
    Small,
    /// Theme default — no font override.
    #[default]
    Medium,
    /// Larger label text — accessibility / high-DPI preference.
    Large,
}

impl SidebarFontSize {
    /// CSS class to apply to the connection list for this size, or `None` for
    /// [`Self::Medium`] (which inherits the theme default and needs no class).
    #[must_use]
    pub const fn css_class(self) -> Option<&'static str> {
        match self {
            Self::Small => Some("sidebar-font-s"),
            Self::Medium => None,
            Self::Large => Some("sidebar-font-l"),
        }
    }

    /// All CSS classes this enum can apply, for cleaning before re-applying.
    #[must_use]
    pub const fn all_css_classes() -> [&'static str; 2] {
        ["sidebar-font-s", "sidebar-font-l"]
    }

    /// Returns the untranslated label for this size.
    ///
    /// Wrap the result in `i18n()` at the call site.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }

    /// Maps a dropdown position (Small=0, Medium=1, Large=2) back to the enum.
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            0 => Self::Small,
            2 => Self::Large,
            _ => Self::Medium,
        }
    }

    /// Dropdown position for this size (Small=0, Medium=1, Large=2).
    #[must_use]
    pub const fn to_index(self) -> u32 {
        match self {
            Self::Small => 0,
            Self::Medium => 1,
            Self::Large => 2,
        }
    }
}

/// What a connection's tab title shows besides the connection name (issue #597).
///
/// Lets tabs of identically named connections in different folders (`PVE` under
/// two customers) be told apart. The sidebar is not affected. The composition
/// itself is [`crate::tab_title::session_tab_name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabTitleFormat {
    /// The connection name alone, the behaviour before the setting existed.
    #[default]
    ConnectionName,
    /// `Parent folder / Connection name`: the folder the connection sits in.
    ParentFolder,
    /// `Folder / Subfolder / Connection name`: every folder from the top.
    FolderPath,
    /// `Connection name / Host`: the host that was connected to.
    Host,
}

impl TabTitleFormat {
    /// Every format, in the order the Settings combo lists them.
    pub const ALL: [Self; 4] = [
        Self::ConnectionName,
        Self::ParentFolder,
        Self::FolderPath,
        Self::Host,
    ];

    /// Maps a combo position back to the format; an unknown index is the default.
    #[must_use]
    pub fn from_index(index: u32) -> Self {
        usize::try_from(index)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
            .unwrap_or_default()
    }

    /// Combo position of this format, the inverse of [`Self::from_index`].
    #[must_use]
    pub fn to_index(self) -> u32 {
        Self::ALL
            .iter()
            .position(|format| *format == self)
            .and_then(|i| u32::try_from(i).ok())
            .unwrap_or(0)
    }
}

/// Action to perform when the application starts
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupAction {
    /// Do nothing (show empty session area)
    #[default]
    None,
    /// Open a local shell terminal
    LocalShell,
    /// Connect to a specific saved connection by UUID
    Connection(uuid::Uuid),
    /// Open and connect from an `.rdp` file
    RdpFile(std::path::PathBuf),
    /// Open and connect from a virt-viewer `.vv` file (SPICE/VNC)
    VvFile(std::path::PathBuf),
}

/// Where the compacted session-toolbar handle sits on an embedded RDP/VNC/Web
/// view while its toolbar is auto-hidden.
///
/// The handle is the small arrow the operator touches to reveal the floating
/// toolbar (Copy/Paste/Ctrl+Alt+Del/View Only). It used to be pinned to the top
/// centre, which is exactly where the remote's own title bar and the embedded
/// browser's tab row live — so a handle there swallows input meant for the remote
/// (issue #260's "clear of the corners" note). This moves it to an edge corner or
/// to the bottom instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionToolbarHandlePosition {
    /// Top edge, centred horizontally (the long-standing default)
    #[default]
    TopCentre,
    /// Top edge, physical left — stays on the left in both LTR and RTL
    TopLeft,
    /// Top edge, physical right
    TopRight,
    /// Bottom edge, centred horizontally
    BottomCentre,
    /// Bottom edge, physical left
    BottomLeft,
    /// Bottom edge, physical right
    BottomRight,
}

/// Maximum number of search history entries to persist
const MAX_SEARCH_HISTORY_ENTRIES: usize = 20;

/// UI settings
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)]
pub struct UiSettings {
    /// Color scheme preference
    #[serde(default)]
    pub color_scheme: ColorScheme,
    /// Which GSK renderer to ask GTK for; applies from the next start.
    #[serde(default)]
    pub renderer: RendererPreference,
    /// Language override (locale code like "uk", "de", "fr", or "system" for auto-detect)
    #[serde(default = "default_language")]
    pub language: String,
    /// Remember window geometry
    #[serde(default = "default_true")]
    pub remember_window_geometry: bool,
    /// Window width
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_width: Option<i32>,
    /// Window height
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_height: Option<i32>,
    /// Whether the window was maximized at last close (restored on startup, #202)
    #[serde(default)]
    pub window_maximized: bool,
    /// The one width of the connection sidebar, in the split view's
    /// `sidebar-width-unit` (sp). Written by the Settings spin row and, when
    /// opted in, by dragging the sidebar edge (issue #3). `None` means the
    /// default; read it through [`UiSettings::effective_sidebar_width`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<i32>,
    /// Allow resizing the sidebar by dragging its inner edge (issue #3). The
    /// drag rewrites `sidebar_width` within the same range the spin row offers.
    /// Off by default because libadwaita's adaptive sidebar has no draggable
    /// edge.
    #[serde(default)]
    pub sidebar_drag_resize: bool,
    /// Show a Quick Connect button in the header bar, after the sidebar
    /// toggle (issue #606). Off by default; the main menu and the sidebar keep
    /// their own entries.
    #[serde(default)]
    pub show_header_quick_connect: bool,
    /// Show a Search Connections button in the header bar, next to the
    /// optional Quick Connect button (issue #606). It opens the command
    /// palette, which searches saved connections without showing the sidebar.
    /// Off by default.
    #[serde(default)]
    pub show_header_search: bool,
    /// Enable tray icon
    #[serde(default = "default_true")]
    pub enable_tray_icon: bool,
    /// Minimize to tray instead of quitting when closing window
    #[serde(default)]
    pub minimize_to_tray: bool,
    /// IDs of groups that are expanded in the sidebar (for state persistence)
    #[serde(default, skip_serializing_if = "std::collections::HashSet::is_empty")]
    pub expanded_groups: std::collections::HashSet<uuid::Uuid>,
    /// Session restore settings
    #[serde(default)]
    pub session_restore: SessionRestoreSettings,
    /// Search history for sidebar (persisted across sessions)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub search_history: Vec<String>,
    /// Named sidebar searches (query + protocol filters), applied with one click.
    /// Kept here, not in `connections.toml`; older builds ignore the unknown key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_searches: Vec<crate::search::saved::SavedSearch>,
    /// Action to perform on application startup
    #[serde(default)]
    pub startup_action: StartupAction,
    /// Show Welcome tab when the application starts (and no startup action opens a session)
    ///
    /// Default `true`. When `false`, the Welcome tab is never shown — neither at
    /// startup nor when all sessions are closed. Users can disable this via
    /// Settings or the "Don't show again" toggle on the Welcome tab itself
    /// (issue #232).
    #[serde(default = "default_true")]
    pub show_welcome_on_startup: bool,
    /// Reveal the floating session toolbar when the pointer touches its handle
    ///
    /// Default `true`, the long-standing behaviour. The handle sits at the top
    /// centre of an embedded RDP/VNC view, so moving the pointer towards the
    /// top of the remote screen — reaching for the remote window's own title
    /// bar, its close button, or a maximised app's menu — opens the toolbar
    /// over exactly the area being aimed at. Set to `false` to require a click
    /// on the handle instead: the handle and every action stay where they are,
    /// only the accidental trigger goes away.
    #[serde(default = "default_true")]
    pub reveal_session_toolbar_on_hover: bool,
    /// Position of the compacted session-toolbar handle while it is auto-hidden
    ///
    /// Default `TopCentre`, the long-standing placement. The handle reveals the
    /// floating RDP/VNC/Web toolbar; top-centre overlaps the remote's own title
    /// bar and the embedded browser's tab row, so this can move it to a corner or
    /// to the bottom edge of the view instead.
    #[serde(default)]
    pub session_toolbar_handle_position: SessionToolbarHandlePosition,
    /// Retired in 0.23 and ignored: was "colour tab indicators by protocol".
    ///
    /// Unused (audit D3-12). shortcut: kept for old `config.toml` files, revisit in 0.32.
    ///
    /// Tabs already show the protocol's symbolic icon, so the indicator only
    /// repeated it. Kept so configs written by older builds still load and so
    /// a downgrade finds the value it wrote.
    #[serde(default)]
    pub color_tabs_by_protocol: bool,
    /// Retired in 0.23 and ignored: was "show the protocol filter bar".
    ///
    /// Unused (audit D3-12). shortcut: kept for old `config.toml` files, revisit in 0.32.
    ///
    /// The filters now live in a popover behind the sidebar's Filter button,
    /// which has no persistent visible state to remember. Kept for the same
    /// load/downgrade reason as `color_tabs_by_protocol`.
    #[serde(default)]
    pub show_protocol_filters: bool,
    /// Show Smart Folders section in sidebar
    #[serde(default)]
    pub show_smart_folders: bool,
    /// Compact interface — denser chrome across the whole window
    ///
    /// Reduces vertical chrome (header bar, tab bar, monitoring bar, banners,
    /// split panel margins, playback toolbar, button padding) so more space is
    /// available for the active session content. Especially useful on small
    /// laptop screens (≤14"), macOS, and KDE Plasma where the default Adwaita
    /// chrome looks taller than native Qt/AppKit apps. Off by default on every
    /// platform, macOS included: the scaling problems that once made it the
    /// macOS default are fixed.
    #[serde(default)]
    pub compact_ui: bool,
    /// Retired in 0.29.3 and ignored: was "compact automatically on small
    /// windows".
    ///
    /// Unused (audit D3-12). shortcut: kept for old `config.toml` files, revisit in 0.32.
    ///
    /// Compact is an explicit choice ([`Self::compact_ui`]), and a narrow
    /// window already returns to the full layout, so the automatic switch was
    /// redundant. Kept for the same load/downgrade reason as
    /// `color_tabs_by_protocol`.
    #[serde(default)]
    pub compact_auto: bool,
    /// Vertical margin (px) above and below each sidebar connection row.
    ///
    /// The dominant lever over sidebar list density (issue #379: a user with
    /// 200+ hosts wants tighter rows). Applied as a GTK **widget** margin on
    /// each row's content box in `sidebar/view.rs` — CSS cannot override a
    /// widget margin property (it is added outside the CSS box), so density has
    /// to live here, not in the stylesheet. Range 0–12; the default `7`
    /// reproduces the historical row rhythm exactly, so existing users see no
    /// change until they move the slider. Independent of
    /// [`Self::compact_ui`] (which only touches window chrome).
    #[serde(default = "default_sidebar_row_margin")]
    pub sidebar_row_margin: u32,
    /// Text size of the sidebar connection-list labels (issue #379).
    ///
    /// [`SidebarFontSize::Medium`] (default) inherits the theme font; Small/Large
    /// apply a CSS class scoped to the row label only.
    #[serde(default)]
    pub sidebar_font_size: SidebarFontSize,
    /// Send single-Ctrl terminal control shortcuts (Ctrl+F/P/N/W/H/M/I) to the
    /// focused terminal/viewer instead of the application accelerators.
    ///
    /// Default `true`: while the terminal or an embedded viewer has focus, the
    /// colliding single-Ctrl accelerators are temporarily suspended so readline
    /// chords reach the shell (issue #197). When `false`, accelerators stay active
    /// (the old behavior).
    #[serde(default = "default_true")]
    pub terminal_passthrough_ctrl: bool,
    /// Show the active connection name in the window title bar.
    ///
    /// Default `false` for privacy: connection names would otherwise be visible
    /// in the taskbar, window list, and screen shares. When `true`, the title
    /// becomes `"RustConn - <active tab>"`, which lets time-tracking tools such
    /// as ManicTime attribute usage per connection by reading the window title
    /// (issue #211).
    #[serde(default)]
    pub window_title_shows_connection: bool,
    /// Show the active connection's group hierarchy path as the header
    /// subtitle (Nautilus-style breadcrumb), e.g. "AWS Test Lab / Prod".
    /// Independent of the WM window title (issue #211 is unaffected).
    #[serde(default)]
    pub window_title_shows_path: bool,
    /// What a connection's tab title shows next to the connection name
    /// (issue #597). The window title follows the tab title. A config written
    /// before the key existed loads as [`TabTitleFormat::ConnectionName`], the
    /// earlier behaviour.
    #[serde(default)]
    pub tab_title_format: TabTitleFormat,
    /// Make a double-click in the sidebar always start another session.
    ///
    /// Default `false`: a double-click focuses the connection's already-open
    /// session instead of duplicating it (the smart double-click introduced in
    /// 0.18.3), and a new session needs Shift/Ctrl or "Open new session". When
    /// `true`, every double-click launches a new session, as it did before
    /// 0.18.3 — the workflow of users who keep several concurrent sessions per
    /// host (issue #242).
    #[serde(default)]
    pub double_click_opens_new_session: bool,
    /// Auto-hide the connection sidebar when a session is opened (issue #401).
    ///
    /// Default `false` — sidebar visibility is user-controlled, as before. When
    /// `true`, showing any session (SSH/Telnet/Serial/local shell, embedded or
    /// external VNC/RDP/SPICE, Web) collapses the sidebar to free space. The
    /// sidebar stays hidden until the user reveals it with the sidebar toggle, or
    /// until the last open session closes, when it is shown again. The hide fires
    /// only at the moment a session is shown, so a manual reveal is honoured until
    /// the next connect.
    #[serde(default)]
    pub auto_hide_sidebar_on_connect: bool,
    /// Open the "Open Browser via Tunnel" SSH action in the embedded browser
    /// rather than an external one.
    ///
    /// Default `true`: use the in-app WebKit browser when this build has it, so
    /// the tunnel's lifetime matches the tab — on every build type, the snap
    /// included (0.24.0 parity with Flatpak). When `false` (or on a build
    /// without the embedded browser) the action launches an external
    /// Chromium-based browser in incognito mode through the tunnel instead.
    /// A stored value is never rewritten.
    #[serde(default = "default_true")]
    pub open_tunnelled_browser_in_embedded: bool,
    /// Start page for the "Open Browser via Tunnel" SSH action.
    ///
    /// The browser (embedded or external) opens here so it is visible the
    /// tunnel works — a blank page would look dead. Default
    /// `https://www.google.com`; the Settings dialog also offers DuckDuckGo and
    /// `ifconfig.me` (which shows the exit IP, confirming the SOCKS route) or a
    /// custom URL. A value without a scheme is treated as `https://`.
    #[serde(default = "default_tunnel_start_url")]
    pub tunnel_browser_start_url: String,
    /// External browser command for the "Open Browser via Tunnel" action.
    ///
    /// Only consulted for the external (non-embedded) path. Empty (the default)
    /// means auto-detect: `$BROWSER`, then the first Chromium-family binary on
    /// `PATH`. A value here overrides that — a command or path to a
    /// Chromium-family browser binary that accepts `--incognito` and
    /// `--proxy-server` (e.g. `chromium`, `brave-browser`, `/opt/foo/chrome`).
    /// Extra arguments after the binary are passed through before the proxy
    /// flags. A non-Chromium browser (e.g. Firefox) cannot take a command-line
    /// proxy and is rejected with a toast rather than browsing un-tunnelled.
    #[serde(default)]
    pub tunnel_browser_command: String,
    /// Show connection name as a compact header on each split-view pane.
    ///
    /// Default `true`. A thin colored banner with the connection name appears at
    /// the top of every pane in a split layout, making it easy to identify which
    /// pane belongs to which connection at a glance — useful with 3+ panes side
    /// by side (issue #277). The banner also doubles as the drag handle for
    /// moving a pane between panels/tabs (issue #355).
    #[serde(default = "default_true")]
    pub show_split_pane_labels: bool,
    /// Hide the hover-reveal corner controls (close/detach arrow) on split panes.
    ///
    /// Default `false` — the hover controls are shown. When a user finds the
    /// top-right reveal arrow distracting (the pane header and the sidebar
    /// connection menu already offer close/detach), turning this on hides the
    /// hover controls entirely. Independent of "Show connection name in split
    /// panes": both the header labels and the hover controls have their own
    /// switch, so neither hides the other (issue #374).
    #[serde(default)]
    pub hide_split_pane_hover_controls: bool,
    /// Show "Close to the Left" / "Close to the Right" in the tab context menu.
    ///
    /// Default `false`. The tab menu's close block is minimal by default —
    /// "Close Tab", "Close Others" and "Close All Tabs" — because the
    /// directional closes serve a narrower workflow (closing a run of tabs to
    /// one side) and, shown unconditionally, they lengthen the menu for
    /// everyone. GNOME's own apps keep context menus short for this reason.
    /// Users who rely on the directional closes enable them here, and they then
    /// appear in the close block alongside the always-present items. Independent
    /// of "Close All Ungrouped", which is governed by whether any tab group
    /// exists rather than by a preference.
    #[serde(default)]
    pub show_directional_tab_close: bool,
    /// Ask before closing a tab whose session is connected (issue #505).
    ///
    /// Default `true`: ending a live session by a stray click or Ctrl+W loses
    /// the work in it, and the window's own quit already asks. A config written
    /// before the key existed therefore also gets the question; the setting is
    /// the way to turn it off. Applies to the main window's tab bar. A tab still
    /// connecting, a disconnected one, an idle local shell (one running a command
    /// asks too, issue #616) and a close the application
    /// makes itself (Disconnect, a finished script) never ask.
    #[serde(default = "default_true")]
    pub confirm_close_connected_tab: bool,
    /// Remember keyboard passthrough state across restarts.
    ///
    /// Automatically capture system keyboard shortcuts (such as Alt+Tab and
    /// Super/Windows key) when an embedded remote desktop session (RDP or VNC)
    /// has keyboard focus, matching the behavior of Windows App.
    ///
    /// Default `false`: users opt in, because capturing inhibits the desktop's
    /// own shortcuts (and on GNOME shows the inhibit prompt) whenever a viewer
    /// has focus. When `true` and an embedded viewer gains focus, system
    /// shortcuts are inhibited on Wayland/X11 so they reach the remote desktop,
    /// and restored when focus leaves. When `false`, shortcuts only pass through
    /// if global keyboard passthrough is explicitly enabled.
    #[serde(default)]
    pub remote_desktop_auto_capture_shortcuts: bool,
    /// Default `false`. When `true` at startup the global passthrough mode
    /// (`win.toggle-passthrough`) is re-engaged, disabling all accelerators
    /// except `keybindings.passthrough_exceptions`. Stored on window close
    /// so the mode survives a restart (issue #274 follow-up).
    #[serde(default)]
    pub keyboard_passthrough: bool,
}

impl UiSettings {
    /// The sidebar width to apply: the saved value when it lies in
    /// `SIDEBAR_WIDTH_MIN..=SIDEBAR_WIDTH_MAX`, otherwise
    /// [`SIDEBAR_WIDTH_DEFAULT`] (unset, hand-edited, or > 500 from the old
    /// 360 px minimum — reset rather than clamped, as in 0.23.12).
    #[must_use]
    pub fn effective_sidebar_width(&self) -> i32 {
        match self.sidebar_width {
            Some(w) if (SIDEBAR_WIDTH_MIN..=SIDEBAR_WIDTH_MAX).contains(&w) => w,
            _ => SIDEBAR_WIDTH_DEFAULT,
        }
    }

    /// Adds a search query to the persisted history
    ///
    /// Moves existing entries to front and limits to max entries.
    pub fn add_search_history(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }

        // Remove if already exists (to move to front)
        self.search_history.retain(|q| q != query);

        // Add to front
        self.search_history.insert(0, query.to_string());

        // Trim to max size
        self.search_history.truncate(MAX_SEARCH_HISTORY_ENTRIES);
    }
}

/// Session restore settings
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRestoreSettings {
    /// Whether to restore sessions on startup
    #[serde(default)]
    pub enabled: bool,
    /// Whether to prompt before restoring
    #[serde(default = "default_true")]
    pub prompt_on_restore: bool,
    /// Maximum age of sessions to restore (in hours, 0 = no limit)
    #[serde(default = "default_session_max_age")]
    pub max_age_hours: u32,
}

const fn default_session_max_age() -> u32 {
    24
}

impl Default for SessionRestoreSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            prompt_on_restore: true,
            max_age_hours: default_session_max_age(),
        }
    }
}

/// Default language value (system auto-detect)
fn default_language() -> String {
    "system".to_string()
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            color_scheme: ColorScheme::default(),
            renderer: RendererPreference::default(),
            language: default_language(),
            remember_window_geometry: true,
            window_width: None,
            window_height: None,
            window_maximized: false,
            sidebar_width: None,
            sidebar_drag_resize: false,
            show_header_quick_connect: false,
            show_header_search: false,
            enable_tray_icon: true,
            minimize_to_tray: false,
            expanded_groups: std::collections::HashSet::new(),
            session_restore: SessionRestoreSettings::default(),
            search_history: Vec::new(),
            saved_searches: Vec::new(),
            startup_action: StartupAction::default(),
            show_welcome_on_startup: true,
            reveal_session_toolbar_on_hover: true,
            session_toolbar_handle_position: SessionToolbarHandlePosition::TopCentre,
            color_tabs_by_protocol: false,
            show_protocol_filters: false,
            show_smart_folders: false,
            compact_ui: false,
            compact_auto: false,
            sidebar_row_margin: default_sidebar_row_margin(),
            sidebar_font_size: SidebarFontSize::default(),
            terminal_passthrough_ctrl: true,
            window_title_shows_connection: false,
            window_title_shows_path: false,
            tab_title_format: TabTitleFormat::default(),
            double_click_opens_new_session: false,
            auto_hide_sidebar_on_connect: false,
            open_tunnelled_browser_in_embedded: default_true(),
            tunnel_browser_start_url: default_tunnel_start_url(),
            tunnel_browser_command: String::new(),
            show_split_pane_labels: true,
            hide_split_pane_hover_controls: false,
            show_directional_tab_close: false,
            confirm_close_connected_tab: true,
            keyboard_passthrough: false,
            remote_desktop_auto_capture_shortcuts: false,
        }
    }
}

/// Connection settings for pre-connect checks and timeouts
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionSettings {
    /// Enable TCP port check before connecting (faster failure detection)
    ///
    /// Read, but has no Settings row: it is changed in `config.toml` only (owner
    /// decision for 0.31, audit D6-13/D3-12). shortcut: no UI and the key stays;
    /// revisit in 0.32.
    #[serde(default = "default_true")]
    pub pre_connect_port_check: bool,
    /// Timeout in seconds for port check (default: 3)
    #[serde(default = "default_port_check_timeout")]
    pub port_check_timeout_secs: u32,
    /// Whether a downloaded Cisco OpenH264 codec may be used for RDP GFX H.264.
    ///
    /// Default `true`: an installed codec is used. Turning it off lets the user
    /// disable H.264 without deleting the blob (the OpenH264 binary licence
    /// requires an enable/disable/re-enable path), and the loader probe
    /// (`gfx_handler::openh264_candidates`) honours it via
    /// `gfx_handler::set_openh264_enabled`.
    #[serde(default = "default_true")]
    pub use_openh264: bool,
}

/// Application-wide bastion settings — the outermost tier of proxy inheritance.
///
/// Resolution order for a connection's bastion is: its own `proxy_jump` /
/// `jump_host_id`, then the group chain (`ConnectionGroup::ssh_proxy_jump` /
/// `ssh_jump_host_id`), then this. A connection with
/// [`NetworkMode::Direct`](crate::models::NetworkMode) stops before the group
/// chain and never reaches here.
///
/// This tier exists because a group cannot express "everything". There is no
/// single implicit root group — `parent_id: None` just means top level, and
/// there can be many — and an ungrouped connection has `group_id: None`, so its
/// chain is empty and it inherits nothing at all (issue
/// [#301](https://github.com/totoshko88/RustConn/issues/301)).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSettings {
    /// `ProxyJump` applied to every connection that inherits, in OpenSSH syntax
    /// (`user@host`, or several hops comma-separated, client-first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
    /// ID of a saved SSH connection to use as the bastion for every connection
    /// that inherits.
    ///
    /// Offered alongside [`Self::proxy_jump`] rather than instead of it because a
    /// saved connection also carries its port, its identity file and its own
    /// bastion chain — none of which fit in the text field.
    ///
    /// Setting both is not a conflict: the two are resolved independently and end
    /// up as two hops of one chain, exactly as they do at the connection and
    /// group levels. This one is the hop nearer the *client* — the free-text
    /// [`Self::proxy_jump`] is pushed first and
    /// [`JumpChain::hops`](crate::connection::JumpChain::hops) is ordered
    /// target-first — so `ssh -J` contacts this bastion first and reaches the
    /// free-text one through it. See
    /// [`resolve_jump_chain`](crate::connection::resolve_jump_chain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<Uuid>,
}

const fn default_port_check_timeout() -> u32 {
    3
}

/// Minimum sidebar row margin (px) the Settings slider allows.
pub const SIDEBAR_ROW_MARGIN_MIN: u32 = 0;

/// Maximum sidebar row margin (px) the Settings slider allows.
pub const SIDEBAR_ROW_MARGIN_MAX: u32 = 12;

/// Narrowest sidebar width (sp) the Settings spin row offers and a drag may
/// reach (issue #3). Matches the `AdwOverlaySplitView` `min-sidebar-width`.
pub const SIDEBAR_WIDTH_MIN: i32 = 180;

/// Widest sidebar width (sp) the Settings spin row offers and a drag may reach
/// (issue #3). Saved values above it date from the old 360 px minimum.
pub const SIDEBAR_WIDTH_MAX: i32 = 500;

/// Sidebar width (sp) used when none is saved or the saved one is out of range.
pub const SIDEBAR_WIDTH_DEFAULT: i32 = 320;

/// Clamps a sidebar width into `SIDEBAR_WIDTH_MIN..=SIDEBAR_WIDTH_MAX`, the
/// range the Settings spin row offers and a drag may reach (issue #3).
#[must_use]
pub const fn clamp_sidebar_width(width: i32) -> i32 {
    if width < SIDEBAR_WIDTH_MIN {
        SIDEBAR_WIDTH_MIN
    } else if width > SIDEBAR_WIDTH_MAX {
        SIDEBAR_WIDTH_MAX
    } else {
        width
    }
}

/// What the sidebar auto-hide feature should do in response to a session event.
///
/// `None` means "leave the sidebar as the user left it".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarAutoAction {
    /// Collapse the sidebar (a session was just shown).
    Hide,
    /// Reveal the sidebar (the last session just closed).
    Show,
}

/// Decides the auto-hide action when a session is **shown**.
///
/// Returns `Some(Hide)` whenever the feature is enabled — *every* connect event
/// hides, including one that follows a manual reveal (there is no persistent
/// "user wants it shown" override; issue #401, settled contract). The caller
/// applies it idempotently: hiding an already-hidden sidebar is a no-op.
#[must_use]
pub fn sidebar_action_on_session_shown(enabled: bool) -> Option<SidebarAutoAction> {
    enabled.then_some(SidebarAutoAction::Hide)
}

/// Decides the auto-hide action when a session is **closed**.
///
/// `live_session_count_after_close` is the number of sessions that remain once
/// this one is gone. When it reaches zero and the feature is on, the sidebar is
/// revealed again.
#[must_use]
pub fn sidebar_action_on_session_closed(
    enabled: bool,
    live_session_count_after_close: usize,
) -> Option<SidebarAutoAction> {
    (enabled && live_session_count_after_close == 0).then_some(SidebarAutoAction::Show)
}

/// Historical per-row vertical margin, kept as the default so existing
/// configs render identically until the user moves the slider.
const fn default_sidebar_row_margin() -> u32 {
    7
}

impl Default for ConnectionSettings {
    fn default() -> Self {
        Self {
            pre_connect_port_check: true,
            port_check_timeout_secs: default_port_check_timeout(),
            use_openh264: true,
        }
    }
}

/// A persisted Quick Connect history entry (no secrets)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickConnectHistoryItem {
    /// Protocol name: "SSH", "RDP", "VNC", "Telnet"
    pub protocol: String,
    /// Host or IP address
    pub host: String,
    /// Port number
    pub port: u16,
    /// Username (if provided)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

// The `RCSC` blob format and machine-key crypto live in
// [`crate::secret::local_crypto`]; this module delegates to it so the
// encrypted-file backend and the `*_encrypted` settings fields share one
// implementation. The on-disk format is preserved byte-for-byte.

/// Password encryption utilities for credential persistence
///
/// Uses AES-256-GCM with Argon2id key derivation from a machine-specific key.
impl SecretSettings {
    /// Reads the canonical credential storage choice for the KDBX backend
    /// from the legacy `kdbx_password_encrypted` + `kdbx_save_to_keyring`
    /// pair.
    #[must_use]
    pub fn kdbx_storage(&self) -> CredentialStorage {
        CredentialStorage::from_legacy(
            self.kdbx_password_encrypted.is_some(),
            self.kdbx_save_to_keyring,
        )
    }

    /// Writes the canonical credential storage choice for the KDBX backend
    /// back to the legacy `kdbx_password_encrypted` + `kdbx_save_to_keyring`
    /// fields. The encrypted blob is preserved when switching to
    /// [`CredentialStorage::EncryptedFile`] so a later
    /// [`Self::encrypt_password`] call can populate it; switching to any
    /// other state clears both.
    pub fn set_kdbx_storage(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => {
                self.kdbx_save_to_keyring = false;
                self.kdbx_password_encrypted = None;
            }
            CredentialStorage::EncryptedFile => {
                self.kdbx_save_to_keyring = false;
                // Leave kdbx_password_encrypted untouched: encrypt_password()
                // will populate it from kdbx_password before save.
            }
            CredentialStorage::SystemKeyring => {
                self.kdbx_save_to_keyring = true;
                self.kdbx_password_encrypted = None;
            }
        }
    }

    /// Reads the canonical credential storage choice for the Bitwarden
    /// backend.
    #[must_use]
    pub fn bitwarden_storage(&self) -> CredentialStorage {
        CredentialStorage::from_legacy(
            self.bitwarden_password_encrypted.is_some(),
            self.bitwarden_save_to_keyring,
        )
    }

    /// Writes the canonical credential storage choice for the Bitwarden
    /// backend.
    pub fn set_bitwarden_storage(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => {
                self.bitwarden_save_to_keyring = false;
                self.bitwarden_password_encrypted = None;
            }
            CredentialStorage::EncryptedFile => {
                self.bitwarden_save_to_keyring = false;
            }
            CredentialStorage::SystemKeyring => {
                self.bitwarden_save_to_keyring = true;
                self.bitwarden_password_encrypted = None;
            }
        }
    }

    /// Reads the canonical credential storage choice for the 1Password
    /// backend.
    #[must_use]
    pub fn onepassword_storage(&self) -> CredentialStorage {
        CredentialStorage::from_legacy(
            self.onepassword_service_account_token_encrypted.is_some(),
            self.onepassword_save_to_keyring,
        )
    }

    /// Writes the canonical credential storage choice for the 1Password
    /// backend.
    pub fn set_onepassword_storage(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => {
                self.onepassword_save_to_keyring = false;
                self.onepassword_service_account_token_encrypted = None;
            }
            CredentialStorage::EncryptedFile => {
                self.onepassword_save_to_keyring = false;
            }
            CredentialStorage::SystemKeyring => {
                self.onepassword_save_to_keyring = true;
                self.onepassword_service_account_token_encrypted = None;
            }
        }
    }

    /// Reads the canonical credential storage choice for the Passbolt
    /// backend.
    #[must_use]
    pub fn passbolt_storage(&self) -> CredentialStorage {
        CredentialStorage::from_legacy(
            self.passbolt_passphrase_encrypted.is_some(),
            self.passbolt_save_to_keyring,
        )
    }

    /// Writes the canonical credential storage choice for the Passbolt
    /// backend.
    pub fn set_passbolt_storage(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => {
                self.passbolt_save_to_keyring = false;
                self.passbolt_passphrase_encrypted = None;
            }
            CredentialStorage::EncryptedFile => {
                self.passbolt_save_to_keyring = false;
            }
            CredentialStorage::SystemKeyring => {
                self.passbolt_save_to_keyring = true;
                self.passbolt_passphrase_encrypted = None;
            }
        }
    }

    /// Reads the canonical credential storage choice for the portable
    /// encrypted file passphrase.
    #[must_use]
    pub fn portable_storage(&self) -> CredentialStorage {
        CredentialStorage::from_legacy(
            self.portable_passphrase_encrypted.is_some(),
            self.portable_save_to_keyring,
        )
    }

    /// Writes the canonical credential storage choice for the portable
    /// encrypted file passphrase.
    pub fn set_portable_storage(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => {
                self.portable_save_to_keyring = false;
                self.portable_passphrase_encrypted = None;
            }
            CredentialStorage::EncryptedFile => {
                self.portable_save_to_keyring = false;
            }
            CredentialStorage::SystemKeyring => {
                self.portable_save_to_keyring = true;
                self.portable_passphrase_encrypted = None;
            }
        }
    }

    /// Reports whether `self` carries a runtime secret that `previous` lacks.
    ///
    /// The runtime `SecretString` fields are `#[serde(skip)]` and deliberately
    /// excluded from [`PartialEq`], so a password freshly typed into the
    /// Settings dialog looks like "nothing changed" to the dirty check that
    /// decides whether the save path runs at all. For a keyring-backed backend
    /// that save is the only thing that ever reaches the keyring, so the typed
    /// password would be dropped on dialog close (issue #272).
    ///
    /// Only values that are *newly present or different* count. A field left
    /// `None` is never a change: the dialog intentionally leaves password
    /// entries it could not load empty, and an untouched open/close round trip
    /// must stay a no-op.
    #[must_use]
    pub fn has_new_runtime_secret(&self, previous: &Self) -> bool {
        fn is_new(current: Option<&SecretString>, previous: Option<&SecretString>) -> bool {
            use secrecy::ExposeSecret;
            current.is_some_and(|current| {
                previous.is_none_or(|previous| previous.expose_secret() != current.expose_secret())
            })
        }

        is_new(self.kdbx_password.as_ref(), previous.kdbx_password.as_ref())
            || is_new(
                self.bitwarden_password.as_ref(),
                previous.bitwarden_password.as_ref(),
            )
            || is_new(
                self.bitwarden_client_id.as_ref(),
                previous.bitwarden_client_id.as_ref(),
            )
            || is_new(
                self.bitwarden_client_secret.as_ref(),
                previous.bitwarden_client_secret.as_ref(),
            )
            || is_new(
                self.onepassword_service_account_token.as_ref(),
                previous.onepassword_service_account_token.as_ref(),
            )
            || is_new(
                self.passbolt_passphrase.as_ref(),
                previous.passbolt_passphrase.as_ref(),
            )
            || is_new(
                self.portable_passphrase.as_ref(),
                previous.portable_passphrase.as_ref(),
            )
    }

    /// Applies every backend's storage choice to its persisted blob.
    ///
    /// One rule, identical for all five backends:
    /// [`CredentialStorage::SystemKeyring`] makes the keyring the persistence
    /// layer, so no encrypted blob is written — duplicating the secret on disk
    /// would contradict the user's explicit choice (issue #272);
    /// [`CredentialStorage::EncryptedFile`] encrypts whatever runtime secret was
    /// collected and otherwise leaves the blob already on disk alone;
    /// [`CredentialStorage::None`] clears both copies.
    ///
    /// Meant to run immediately before the settings are written to disk.
    /// Clearing a runtime secret here is safe for the GUI caller: it restores
    /// runtime-only fields from the previous settings afterwards, so the session
    /// keeps working while nothing lands on disk.
    ///
    /// Returns the backends whose requested local encryption failed, so the
    /// caller can say so. An empty result means every "remember this on the
    /// machine" request was honoured. Local encryption fails when no machine key
    /// can be derived, and the user's request is then silently not carried out —
    /// which for the portable store means the key to every credential in the
    /// file is gone at the next start, with nothing on screen to explain it.
    pub fn apply_storage_persistence(&mut self) -> Vec<&'static str> {
        // Read every choice up front — the per-backend steps below mutate the
        // very blobs the `*_storage()` helpers derive their answer from.
        let kdbx = self.kdbx_storage();
        let bitwarden = self.bitwarden_storage();
        let onepassword = self.onepassword_storage();
        let passbolt = self.passbolt_storage();
        let portable = self.portable_storage();

        self.apply_kdbx_persistence(kdbx);
        self.apply_bitwarden_persistence(bitwarden);
        self.apply_onepassword_persistence(onepassword);
        self.apply_passbolt_persistence(passbolt);

        let mut failed = Vec::new();
        if !self.apply_portable_persistence(portable) {
            failed.push("Portable encrypted file");
        }
        // Each profile follows the same rule with its own choices.
        for profile in &mut self.backend_profiles {
            for backend in profile.settings.apply_storage_persistence() {
                if !failed.contains(&backend) {
                    failed.push(backend);
                }
            }
        }
        failed
    }

    /// KDBX half of [`Self::apply_storage_persistence`].
    fn apply_kdbx_persistence(&mut self, storage: CredentialStorage) {
        if !self.kdbx_enabled {
            self.clear_password();
            return;
        }
        match storage {
            CredentialStorage::None => self.clear_password(),
            CredentialStorage::EncryptedFile => {
                if self.kdbx_password.is_some() {
                    self.encrypt_password();
                }
            }
            CredentialStorage::SystemKeyring => self.kdbx_password_encrypted = None,
        }
    }

    /// Bitwarden half of [`Self::apply_storage_persistence`], covering both the
    /// master password and the API key pair.
    fn apply_bitwarden_persistence(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => self.clear_bitwarden_password(),
            CredentialStorage::EncryptedFile => {
                if self.bitwarden_password.is_some() {
                    self.encrypt_bitwarden_password();
                }
            }
            CredentialStorage::SystemKeyring => self.bitwarden_password_encrypted = None,
        }

        // The API key pair has no selector of its own — "Save master password"
        // is the only storage choice the Bitwarden section offers, so the
        // keyring case follows it and the credentials go to the keyring instead
        // of to disk. `EncryptedFile` and `None` deliberately keep encrypting:
        // an API key is an *alternative* to the master password, and users who
        // authenticate with one while leaving the selector at its "Don't save"
        // default still expect it to survive a restart.
        if self.bitwarden_use_api_key {
            if storage == CredentialStorage::SystemKeyring {
                self.bitwarden_client_id_encrypted = None;
                self.bitwarden_client_secret_encrypted = None;
            } else if self.bitwarden_client_id.is_some() || self.bitwarden_client_secret.is_some() {
                self.encrypt_bitwarden_api_credentials();
            }
        }
    }

    /// 1Password half of [`Self::apply_storage_persistence`].
    fn apply_onepassword_persistence(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => {
                self.onepassword_service_account_token = None;
                self.onepassword_service_account_token_encrypted = None;
            }
            CredentialStorage::EncryptedFile => {
                if self.onepassword_service_account_token.is_some() {
                    self.encrypt_onepassword_token();
                }
            }
            CredentialStorage::SystemKeyring => {
                self.onepassword_service_account_token_encrypted = None;
            }
        }
    }

    /// Passbolt half of [`Self::apply_storage_persistence`].
    fn apply_passbolt_persistence(&mut self, storage: CredentialStorage) {
        match storage {
            CredentialStorage::None => {
                self.passbolt_passphrase = None;
                self.passbolt_passphrase_encrypted = None;
            }
            CredentialStorage::EncryptedFile => {
                if self.passbolt_passphrase.is_some() {
                    self.encrypt_passbolt_passphrase();
                }
            }
            CredentialStorage::SystemKeyring => self.passbolt_passphrase_encrypted = None,
        }
    }

    /// Portable-file half of [`Self::apply_storage_persistence`].
    ///
    /// The passphrase this persists is the key to every credential in the
    /// portable store, so "Don't save" has to clear both copies: leaving a blob
    /// behind after the user asked for no persistence would keep the whole file
    /// openable from disk alone.
    /// Returns `false` if an encrypted copy was requested and could not be
    /// written — the one outcome the caller has to report rather than absorb.
    fn apply_portable_persistence(&mut self, storage: CredentialStorage) -> bool {
        match storage {
            CredentialStorage::None => {
                self.portable_passphrase = None;
                self.portable_passphrase_encrypted = None;
                true
            }
            CredentialStorage::EncryptedFile => {
                if self.portable_passphrase.is_none() {
                    return true;
                }
                if self.encrypt_portable_passphrase() {
                    return true;
                }
                // Drop the placeholder the dialog planted. Leaving it would make
                // `portable_storage()` keep answering "EncryptedFile" for a blob
                // that is not there, so the next start would try to decrypt a
                // placeholder and report a corrupt store rather than a missing
                // one.
                self.portable_passphrase_encrypted = None;
                false
            }
            CredentialStorage::SystemKeyring => {
                self.portable_passphrase_encrypted = None;
                true
            }
        }
    }

    /// Carries runtime secrets the dialog could not collect over from
    /// `previous`, so changing the storage mode alone never strands a secret.
    ///
    /// Only [`CredentialStorage::SystemKeyring`] needs this. There the runtime
    /// `SecretString` is the *only* copy that ever reaches the keyring, and the
    /// dialog leaves a password entry blank whenever the keyring could not
    /// pre-fill it. Migrating "Encrypted file" → "System keyring" without
    /// retyping therefore used to drop the blob from disk *and* write nothing to
    /// the keyring, so the password was gone at the next restart. The
    /// encrypted-file choice keeps its own blob, and "Don't save" is a request
    /// for no persistence at all, so neither is touched.
    pub fn carry_over_runtime_secrets(&mut self, previous: &Self) {
        if self.kdbx_enabled
            && self.kdbx_use_password
            && self.kdbx_storage() == CredentialStorage::SystemKeyring
            && self.kdbx_password.is_none()
        {
            self.kdbx_password = previous.kdbx_password.clone();
        }

        if self.bitwarden_storage() == CredentialStorage::SystemKeyring {
            if self.bitwarden_password.is_none() {
                self.bitwarden_password = previous.bitwarden_password.clone();
            }
            if self.bitwarden_use_api_key {
                if self.bitwarden_client_id.is_none() {
                    self.bitwarden_client_id = previous.bitwarden_client_id.clone();
                }
                if self.bitwarden_client_secret.is_none() {
                    self.bitwarden_client_secret = previous.bitwarden_client_secret.clone();
                }
            }
        }

        if self.onepassword_storage() == CredentialStorage::SystemKeyring
            && self.onepassword_service_account_token.is_none()
        {
            self.onepassword_service_account_token =
                previous.onepassword_service_account_token.clone();
        }

        if self.passbolt_storage() == CredentialStorage::SystemKeyring
            && self.passbolt_passphrase.is_none()
        {
            self.passbolt_passphrase = previous.passbolt_passphrase.clone();
        }

        if self.portable_storage() == CredentialStorage::SystemKeyring
            && self.portable_passphrase.is_none()
        {
            self.portable_passphrase = previous.portable_passphrase.clone();
        }
    }

    /// Reports which system-keyring entries the move from `previous` to `self`
    /// has orphaned.
    ///
    /// Switching a backend away from "System keyring" (or turning the backend
    /// off) used to leave its keyring entry behind forever, so there was no way
    /// to revoke a stored secret — the mirror image of the leak issue #272
    /// fixed. Emptying a password entry deliberately does *not* count: a blank
    /// field means "I did not retype it", not "delete it".
    #[must_use]
    pub fn keyring_revocations(&self, previous: &Self) -> KeyringRevocations {
        let bitwarden_left_keyring = previous.bitwarden_save_to_keyring
            && !(self.bitwarden_save_to_keyring && self.bitwarden_use_api_key);
        KeyringRevocations {
            kdbx_password: previous.kdbx_save_to_keyring
                && !(self.kdbx_save_to_keyring && self.kdbx_enabled && self.kdbx_use_password),
            bitwarden_password: previous.bitwarden_save_to_keyring
                && !self.bitwarden_save_to_keyring,
            bitwarden_api_credentials: previous.bitwarden_use_api_key && bitwarden_left_keyring,
            onepassword_token: previous.onepassword_save_to_keyring
                && !self.onepassword_save_to_keyring,
            passbolt_passphrase: previous.passbolt_save_to_keyring
                && !self.passbolt_save_to_keyring,
            portable_passphrase: previous.portable_save_to_keyring
                && !self.portable_save_to_keyring,
        }
    }

    /// Encrypts the KDBX password for storage using AES-256-GCM
    pub fn encrypt_password(&mut self) {
        if let Some(ref password) = self.kdbx_password {
            use secrecy::ExposeSecret;
            if let Ok(encrypted) = encrypt_credential(
                password.expose_secret().as_bytes(),
                &Self::get_machine_key(),
            ) {
                self.kdbx_password_encrypted = Some(hex_encode(&encrypted));
            }
        }
    }

    /// Decrypts the stored KDBX password
    ///
    /// Decrypts AES-256-GCM (RCSC) credentials.
    /// Returns true if decryption was successful.
    pub fn decrypt_password(&mut self) -> bool {
        if let Some(ref encrypted) = self.kdbx_password_encrypted
            && let Some(decoded) = hex_decode(encrypted)
        {
            let key = Self::get_machine_key();
            if let Ok(plaintext) = decrypt_credential(&decoded, &key)
                && let Ok(password_str) = std::str::from_utf8(&plaintext)
            {
                self.kdbx_password = Some(SecretString::from(password_str.to_owned()));
                return true;
            }
        }
        false
    }

    /// Clears both encrypted and runtime password
    pub fn clear_password(&mut self) {
        self.kdbx_password = None;
        self.kdbx_password_encrypted = None;
    }

    /// Encrypts the Bitwarden master password for storage using AES-256-GCM
    pub fn encrypt_bitwarden_password(&mut self) {
        if let Some(ref password) = self.bitwarden_password {
            use secrecy::ExposeSecret;
            if let Ok(encrypted) = encrypt_credential(
                password.expose_secret().as_bytes(),
                &Self::get_machine_key(),
            ) {
                self.bitwarden_password_encrypted = Some(hex_encode(&encrypted));
            }
        }
    }

    /// Decrypts the stored Bitwarden master password
    ///
    /// Decrypts AES-256-GCM (RCSC) credentials.
    /// Returns true if decryption was successful.
    pub fn decrypt_bitwarden_password(&mut self) -> bool {
        if let Some(ref encrypted) = self.bitwarden_password_encrypted
            && let Some(decoded) = hex_decode(encrypted)
        {
            let key = Self::get_machine_key();
            if let Ok(plaintext) = decrypt_credential(&decoded, &key)
                && let Ok(password_str) = std::str::from_utf8(&plaintext)
            {
                self.bitwarden_password = Some(SecretString::from(password_str.to_owned()));
                return true;
            }
        }
        false
    }

    /// Clears both encrypted and runtime Bitwarden password
    pub fn clear_bitwarden_password(&mut self) {
        self.bitwarden_password = None;
        self.bitwarden_password_encrypted = None;
    }

    /// Encrypts the Bitwarden API credentials (client_id + client_secret) for storage
    pub fn encrypt_bitwarden_api_credentials(&mut self) {
        use secrecy::ExposeSecret;
        let key = Self::get_machine_key();
        if let Some(ref client_id) = self.bitwarden_client_id
            && let Ok(encrypted) = encrypt_credential(client_id.expose_secret().as_bytes(), &key)
        {
            self.bitwarden_client_id_encrypted = Some(hex_encode(&encrypted));
        }
        if let Some(ref client_secret) = self.bitwarden_client_secret
            && let Ok(encrypted) =
                encrypt_credential(client_secret.expose_secret().as_bytes(), &key)
        {
            self.bitwarden_client_secret_encrypted = Some(hex_encode(&encrypted));
        }
    }

    /// Decrypts the stored Bitwarden API credentials (client_id + client_secret)
    ///
    /// Decrypts AES-256-GCM (RCSC) credentials.
    /// Returns true if at least one credential was decrypted successfully.
    pub fn decrypt_bitwarden_api_credentials(&mut self) -> bool {
        let key = Self::get_machine_key();
        let id_ok = if let Some(ref encrypted) = self.bitwarden_client_id_encrypted
            && let Some(decoded) = hex_decode(encrypted)
            && let Ok(plaintext) = decrypt_credential(&decoded, &key)
            && let Ok(s) = std::str::from_utf8(&plaintext)
        {
            self.bitwarden_client_id = Some(SecretString::from(s.to_owned()));
            true
        } else {
            false
        };
        let secret_ok = if let Some(ref encrypted) = self.bitwarden_client_secret_encrypted
            && let Some(decoded) = hex_decode(encrypted)
            && let Ok(plaintext) = decrypt_credential(&decoded, &key)
            && let Ok(s) = std::str::from_utf8(&plaintext)
        {
            self.bitwarden_client_secret = Some(SecretString::from(s.to_owned()));
            true
        } else {
            false
        };
        id_ok || secret_ok
    }

    /// Encrypts the 1Password service account token for storage using AES-256-GCM
    pub fn encrypt_onepassword_token(&mut self) {
        if let Some(ref token) = self.onepassword_service_account_token {
            use secrecy::ExposeSecret;
            if let Ok(encrypted) =
                encrypt_credential(token.expose_secret().as_bytes(), &Self::get_machine_key())
            {
                self.onepassword_service_account_token_encrypted = Some(hex_encode(&encrypted));
            }
        }
    }

    /// Decrypts the stored 1Password service account token
    ///
    /// Decrypts AES-256-GCM (RCSC) credentials.
    /// Returns true if decryption was successful.
    pub fn decrypt_onepassword_token(&mut self) -> bool {
        if let Some(ref encrypted) = self.onepassword_service_account_token_encrypted
            && let Some(decoded) = hex_decode(encrypted)
        {
            let key = Self::get_machine_key();
            if let Ok(plaintext) = decrypt_credential(&decoded, &key)
                && let Ok(token_str) = std::str::from_utf8(&plaintext)
            {
                self.onepassword_service_account_token =
                    Some(SecretString::from(token_str.to_owned()));
                return true;
            }
        }
        false
    }

    /// Encrypts the Passbolt GPG passphrase for storage using AES-256-GCM
    pub fn encrypt_passbolt_passphrase(&mut self) {
        if let Some(ref passphrase) = self.passbolt_passphrase {
            use secrecy::ExposeSecret;
            if let Ok(encrypted) = encrypt_credential(
                passphrase.expose_secret().as_bytes(),
                &Self::get_machine_key(),
            ) {
                self.passbolt_passphrase_encrypted = Some(hex_encode(&encrypted));
            }
        }
    }

    /// Decrypts the stored Passbolt GPG passphrase
    ///
    /// Decrypts AES-256-GCM (RCSC) credentials.
    /// Returns true if decryption was successful.
    pub fn decrypt_passbolt_passphrase(&mut self) -> bool {
        if let Some(ref encrypted) = self.passbolt_passphrase_encrypted
            && let Some(decoded) = hex_decode(encrypted)
        {
            let key = Self::get_machine_key();
            if let Ok(plaintext) = decrypt_credential(&decoded, &key)
                && let Ok(pass_str) = std::str::from_utf8(&plaintext)
            {
                self.passbolt_passphrase = Some(SecretString::from(pass_str.to_owned()));
                return true;
            }
        }
        false
    }

    /// Gets a machine-specific key for encryption.
    ///
    /// Delegates to [`crate::secret::local_crypto::get_machine_key`].
    fn get_machine_key() -> zeroize::Zeroizing<Vec<u8>> {
        crate::secret::local_crypto::get_machine_key()
    }

    /// Encrypts the portable file passphrase for local storage using AES-256-GCM.
    ///
    /// The passphrase itself is encrypted with the machine key so it can be
    /// restored without user interaction on this machine. The portable
    /// credential file remains decryptable on other machines because it uses
    /// the passphrase (not the machine key) as input to its own KDF.
    /// Returns whether the encrypted copy was written.
    pub fn encrypt_portable_passphrase(&mut self) -> bool {
        use secrecy::ExposeSecret;
        let Some(ref passphrase) = self.portable_passphrase else {
            return false;
        };
        match encrypt_credential(
            passphrase.expose_secret().as_bytes(),
            &Self::get_machine_key(),
        ) {
            Ok(encrypted) => {
                self.portable_passphrase_encrypted = Some(hex_encode(&encrypted));
                true
            }
            Err(e) => {
                // Logged *and* returned: the log is for the maintainer, the
                // return value is what reaches the user. A warning alone left
                // the next session prompting with nothing on screen to explain
                // why the passphrase it was told to remember was gone.
                tracing::warn!(
                    error = %e,
                    "Could not encrypt the portable file passphrase for local storage"
                );
                false
            }
        }
    }

    /// Decrypts the stored portable file passphrase.
    ///
    /// Returns true if decryption was successful.
    pub fn decrypt_portable_passphrase(&mut self) -> bool {
        if let Some(ref encrypted) = self.portable_passphrase_encrypted
            && let Some(decoded) = hex_decode(encrypted)
        {
            let key = Self::get_machine_key();
            if let Ok(plaintext) = decrypt_credential(&decoded, &key)
                && let Ok(pass_str) = std::str::from_utf8(&plaintext)
            {
                self.portable_passphrase = Some(SecretString::from(pass_str.to_owned()));
                return true;
            }
        }
        false
    }
}

/// Encrypts credential data using AES-256-GCM with Argon2id key derivation.
///
/// Output format: `RCSC` (4) + version (1) + salt (16) + nonce (12) +
/// ciphertext + tag (16). Delegates to
/// [`crate::secret::local_crypto::encrypt_credential`].
fn encrypt_credential(plaintext: &[u8], machine_key: &[u8]) -> Result<Vec<u8>, String> {
    crate::secret::local_crypto::encrypt_credential(plaintext, machine_key)
}

/// Decrypts AES-256-GCM (`RCSC`) credential data.
///
/// Returns the recovered plaintext wrapped in [`Zeroizing`] so it is wiped on
/// drop. Delegates to [`crate::secret::local_crypto::decrypt_credential`].
fn decrypt_credential(data: &[u8], machine_key: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    crate::secret::local_crypto::decrypt_credential(data, machine_key)
}

/// Hex-encodes binary data to a string
fn hex_encode(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(data.len() * 2);
    for byte in data {
        write!(result, "{byte:02x}").ok();
    }
    result
}

/// Hex-decodes a string to binary data
fn hex_decode(data: &str) -> Option<Vec<u8>> {
    let mut result = Vec::with_capacity(data.len() / 2);
    let mut chars = data.chars();
    while let (Some(a), Some(b)) = (chars.next(), chars.next()) {
        let byte = u8::from_str_radix(&format!("{a}{b}"), 16).ok()?;
        result.push(byte);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::{
        RendererPreference, SessionToolbarHandlePosition, SidebarAutoAction, UiSettings,
        clamp_sidebar_width, sidebar_action_on_session_closed, sidebar_action_on_session_shown,
    };

    /// `open_tunnelled_browser_in_embedded` defaults to `true` on every build
    /// type, the snap included (0.24.0 parity with Flatpak) — both for a fresh
    /// `UiSettings` and for a `[ui]` table that omits the key entirely.
    #[test]
    fn tunnelled_browser_defaults_to_embedded() {
        assert!(UiSettings::default().open_tunnelled_browser_in_embedded);

        let without_key: UiSettings =
            toml::from_str("color_scheme = \"system\"\n").expect("a [ui] table without the key");
        assert!(without_key.open_tunnelled_browser_in_embedded);
    }

    /// A stored `true` is kept, and nothing is rewritten.
    #[test]
    fn stored_tunnelled_true_is_kept() {
        let ui: UiSettings = toml::from_str("open_tunnelled_browser_in_embedded = true\n")
            .expect("a stored value must parse");
        assert!(ui.open_tunnelled_browser_in_embedded);
        let rendered = toml::to_string(&ui).expect("serialize");
        assert!(rendered.contains("open_tunnelled_browser_in_embedded = true"));
    }

    /// A stored `false` — the user's choice of an external browser — survives
    /// the round trip; the default only ever applies where no value is stored.
    #[test]
    fn stored_tunnelled_false_is_kept() {
        let ui: UiSettings = toml::from_str("open_tunnelled_browser_in_embedded = false\n")
            .expect("a stored value must parse");
        assert!(!ui.open_tunnelled_browser_in_embedded);
        let rendered = toml::to_string(&ui).expect("serialize");
        assert!(rendered.contains("open_tunnelled_browser_in_embedded = false"));
    }

    /// The retired `snap_embedded_browser_allowed`/`snap_browser_notice_shown`
    /// keys are not rejected (no `deny_unknown_fields` on `UiSettings`) and are
    /// simply dropped on the next save.
    #[test]
    fn stale_snap_browser_keys_are_ignored() {
        let ui: UiSettings = toml::from_str(
            "snap_embedded_browser_allowed = true\nsnap_browser_notice_shown = true\n",
        )
        .expect("a config with the retired keys must still parse");
        let rendered = toml::to_string(&ui).expect("serialize");
        assert!(!rendered.contains("snap_embedded_browser_allowed"));
        assert!(!rendered.contains("snap_browser_notice_shown"));
    }
    /// A dev build of 0.29.3 wrote `sidebar_fit_content`; the key is gone and
    /// is dropped on the next save. The retired `compact_auto` still loads and
    /// round-trips, so a downgrade finds the value it wrote.
    #[test]
    fn retired_sidebar_fit_and_compact_auto_keys_load() {
        let ui: UiSettings = toml::from_str("sidebar_fit_content = true\ncompact_auto = true\n")
            .expect("a config with the retired keys must still parse");
        assert!(ui.compact_auto);
        let rendered = toml::to_string(&ui).expect("serialize");
        assert!(!rendered.contains("sidebar_fit_content"));
        assert!(rendered.contains("compact_auto = true"));
    }

    /// Right-click paste is opt-in: a fresh install must default to `false`, so
    /// the long-standing native context menu stays the default behaviour
    /// (issue #349).
    #[test]
    fn right_click_pastes_defaults_to_false() {
        use super::TerminalSettings;

        assert!(!TerminalSettings::default().right_click_pastes);
    }

    /// A config written before the field existed must still parse, and must
    /// load with right-click paste off — the behaviour those users already have.
    #[test]
    fn terminal_settings_without_right_click_field_default_to_false() {
        use super::TerminalSettings;

        let older_config = r#"
            font_family = "Monospace"
            font_size = 12
        "#;

        let settings: TerminalSettings =
            toml::from_str(older_config).expect("a config predating the field must still parse");

        assert!(!settings.right_click_pastes);
    }

    /// OSC 52 clipboard offers are opt-in: a fresh install must default to
    /// `false`, because a remote host that can write the local clipboard can aim
    /// a pastejacking payload at the next terminal the user pastes into.
    #[test]
    fn allow_osc52_clipboard_defaults_to_false() {
        use super::TerminalSettings;

        assert!(!TerminalSettings::default().allow_osc52_clipboard);
    }

    /// `false`, because tmux with mouse on and clickable TUIs need the capture
    /// to reach them; taking the mouse away from every program is a choice.
    #[test]
    fn disable_app_mouse_capture_defaults_to_false() {
        use super::TerminalSettings;

        assert!(!TerminalSettings::default().disable_app_mouse_capture);
    }

    /// Off by default: on the normal screen the wheel already scrolls the
    /// scrollback, and translating it to keys would surprise every program
    /// that reads them.
    #[test]
    fn wheel_pages_on_alt_screen_defaults_to_false() {
        use super::TerminalSettings;

        assert!(!TerminalSettings::default().wheel_pages_on_alt_screen);
    }

    /// A config written before the field existed must still parse, and must load
    /// with OSC 52 off — the behaviour those users already have.
    #[test]
    fn terminal_settings_without_osc52_field_default_to_false() {
        use super::TerminalSettings;

        let older_config = r#"
            font_family = "Monospace"
            font_size = 12
        "#;

        let settings: TerminalSettings =
            toml::from_str(older_config).expect("a config predating the field must still parse");

        assert!(!settings.allow_osc52_clipboard);
    }

    /// The right-click menu override is off by default — a program that
    /// captures the mouse keeps its own right-click interface — and a config
    /// that predates the key loads as off.
    #[test]
    fn right_click_menu_when_captured_defaults_to_false() {
        use super::TerminalSettings;

        assert!(!TerminalSettings::default().right_click_menu_when_captured);

        let older_config = r#"
            font_family = "Monospace"
            font_size = 12
        "#;
        let settings: TerminalSettings =
            toml::from_str(older_config).expect("a config predating the field must still parse");
        assert!(!settings.right_click_menu_when_captured);

        let opt_in: TerminalSettings = toml::from_str("right_click_menu_when_captured = true")
            .expect("an explicit opt-in must parse");
        assert!(opt_in.right_click_menu_when_captured);
    }

    /// A config written before the renderer preference existed must still load,
    /// and must load as `Auto` — the behaviour those users already have.
    #[test]
    fn ui_settings_without_renderer_field_default_to_auto() {
        let older_config = r#"
            color_scheme = "system"
            language = "system"
        "#;

        let settings: UiSettings =
            toml::from_str(older_config).expect("a config predating the field must still parse");

        assert_eq!(settings.renderer, RendererPreference::Auto);
    }

    /// Split-pane labels are on by default (issue #355), including for a config
    /// that omits the key. A config that stores `false` keeps it: every version
    /// since the setting was added (0.20.1) writes the key, so `false` there may
    /// be a deliberate choice, and loading must never overwrite it.
    #[test]
    fn split_pane_labels_default_on_and_explicit_false_is_kept() {
        assert!(UiSettings::default().show_split_pane_labels);

        let without_key: UiSettings = toml::from_str(r#"color_scheme = "system""#)
            .expect("a config without the key must parse");
        assert!(without_key.show_split_pane_labels);

        let explicit_off: UiSettings = toml::from_str("show_split_pane_labels = false")
            .expect("a config with the key must parse");
        assert!(!explicit_off.show_split_pane_labels);
    }

    /// The split-pane hover controls are shown by default; hiding them is
    /// opt-in. A config written before the key existed keeps them shown, and a
    /// user who turned the hide on keeps it across loads (issue #374).
    #[test]
    fn hide_split_pane_hover_controls_default_off_and_opt_in_is_kept() {
        assert!(!UiSettings::default().hide_split_pane_hover_controls);

        let without_key: UiSettings = toml::from_str(r#"color_scheme = "system""#)
            .expect("a config without the key must parse");
        assert!(!without_key.hide_split_pane_hover_controls);

        let explicit_on: UiSettings = toml::from_str("hide_split_pane_hover_controls = true")
            .expect("a config with the key must parse");
        assert!(explicit_on.hide_split_pane_hover_controls);
    }

    /// The directional tab-close items are opt-in: the default is off, a config
    /// written before the key existed stays off, and a user who turned them on
    /// keeps them on across loads.
    #[test]
    fn directional_tab_close_default_off_and_explicit_true_is_kept() {
        assert!(!UiSettings::default().show_directional_tab_close);

        let without_key: UiSettings = toml::from_str(r#"color_scheme = "system""#)
            .expect("a config without the key must parse");
        assert!(!without_key.show_directional_tab_close);

        let explicit_on: UiSettings = toml::from_str("show_directional_tab_close = true")
            .expect("a config with the key must parse");
        assert!(explicit_on.show_directional_tab_close);
    }

    /// The close confirmation is on by default, also for a config written before
    /// the key existed, and an explicit off is kept.
    #[test]
    fn confirm_close_connected_tab_default_on_and_explicit_false_is_kept() {
        assert!(UiSettings::default().confirm_close_connected_tab);

        let without_key: UiSettings = toml::from_str(r#"color_scheme = "system""#)
            .expect("a config without the key must parse");
        assert!(without_key.confirm_close_connected_tab);

        let explicit_off: UiSettings = toml::from_str("confirm_close_connected_tab = false")
            .expect("a config with the key must parse");
        assert!(!explicit_off.confirm_close_connected_tab);

        let round_trip: UiSettings =
            toml::from_str(&toml::to_string(&explicit_off).expect("serialises"))
                .expect("round trip");
        assert!(!round_trip.confirm_close_connected_tab);
    }

    /// The persisted spelling is part of the config format: renaming a variant
    /// would silently reset the preference of everyone who set it.
    #[test]
    fn renderer_preference_round_trips_through_toml() {
        for (preference, expected) in [
            (RendererPreference::Auto, "auto"),
            (RendererPreference::Gpu, "gpu"),
            (RendererPreference::Software, "software"),
        ] {
            let settings = UiSettings {
                renderer: preference,
                ..Default::default()
            };

            let encoded = toml::to_string(&settings).expect("UiSettings is serializable");
            assert!(
                encoded.contains(&format!("renderer = \"{expected}\"")),
                "expected `renderer = \"{expected}\"` in:\n{encoded}"
            );

            let decoded: UiSettings = toml::from_str(&encoded).expect("round trip");
            assert_eq!(decoded.renderer, preference);
        }
    }

    /// Every variant has a label, and no two share one — the settings combo
    /// maps positions to variants by this list.
    #[test]
    fn every_preference_has_a_distinct_label() {
        let labels: Vec<&str> = [
            RendererPreference::Auto,
            RendererPreference::Gpu,
            RendererPreference::Software,
        ]
        .iter()
        .map(|preference| preference.display_name())
        .collect();

        assert!(labels.iter().all(|label| !label.is_empty()));
        let mut unique = labels.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), labels.len(), "labels must be distinct");
    }

    /// `SecretSettings` has a manual `Debug` because a derived one would print
    /// the `*_encrypted` ciphertexts in the clear. Prove nothing sensitive —
    /// neither a `SecretString` value nor a stored ciphertext — reaches the
    /// output (M-PUBLIC-DEBUG).
    #[test]
    fn secret_settings_debug_does_not_leak() {
        use super::SecretSettings;
        use secrecy::SecretString;

        const RUNTIME_SECRET: &str = "runtime-secret-sentinel";
        const CIPHERTEXT_SENTINEL: &str = "encrypted-ciphertext-sentinel";

        let settings = SecretSettings {
            kdbx_password: Some(SecretString::from(RUNTIME_SECRET)),
            bitwarden_password: Some(SecretString::from(RUNTIME_SECRET)),
            bitwarden_client_id: Some(SecretString::from(RUNTIME_SECRET)),
            bitwarden_client_secret: Some(SecretString::from(RUNTIME_SECRET)),
            onepassword_service_account_token: Some(SecretString::from(RUNTIME_SECRET)),
            passbolt_passphrase: Some(SecretString::from(RUNTIME_SECRET)),
            portable_passphrase: Some(SecretString::from(RUNTIME_SECRET)),
            kdbx_password_encrypted: Some(CIPHERTEXT_SENTINEL.to_string()),
            bitwarden_password_encrypted: Some(CIPHERTEXT_SENTINEL.to_string()),
            bitwarden_client_id_encrypted: Some(CIPHERTEXT_SENTINEL.to_string()),
            bitwarden_client_secret_encrypted: Some(CIPHERTEXT_SENTINEL.to_string()),
            onepassword_service_account_token_encrypted: Some(CIPHERTEXT_SENTINEL.to_string()),
            passbolt_passphrase_encrypted: Some(CIPHERTEXT_SENTINEL.to_string()),
            portable_passphrase_encrypted: Some(CIPHERTEXT_SENTINEL.to_string()),
            ..Default::default()
        };

        let rendered = format!("{settings:?}");

        assert!(
            !rendered.contains(RUNTIME_SECRET),
            "runtime secret leaked into Debug: {rendered}"
        );
        assert!(
            !rendered.contains(CIPHERTEXT_SENTINEL),
            "stored ciphertext leaked into Debug: {rendered}"
        );
        // The presence marker must still be there so a debug dump is useful.
        assert!(
            rendered.contains("<set>"),
            "expected a `<set>` presence marker in: {rendered}"
        );
    }

    /// Two `SecretSettings` that differ only in one of the new per-backend
    /// read-only / root-search bools must compare UNEQUAL. `PartialEq` is manual
    /// here, so a field left out of its `&&` chain would make the settings look
    /// equal after a toggle — and `rebuild_from_settings` fires only on an
    /// unequal compare, so the toggle would silently never reach the backend.
    #[test]
    fn secret_settings_eq_distinguishes_each_new_backend_toggle() {
        use super::SecretSettings;

        // One assertion per field so a single omission from the manual `&&`
        // chain is caught by the exact field it dropped. `assert_ne!` holds
        // only if that field participates in the comparison.
        macro_rules! assert_toggle_distinguishes {
            ($field:ident) => {{
                let base = SecretSettings::default();
                let mut toggled = SecretSettings::default();
                toggled.$field = true;
                assert_ne!(
                    base, toggled,
                    concat!(
                        "settings differing only in `",
                        stringify!($field),
                        "` must not compare equal — the field is missing from \
                         the manual PartialEq chain"
                    )
                );
            }};
        }

        assert_toggle_distinguishes!(bitwarden_read_only);
        assert_toggle_distinguishes!(bitwarden_root_search);
        assert_toggle_distinguishes!(bitwarden_persistent_cli);
        assert_toggle_distinguishes!(onepassword_read_only);
        assert_toggle_distinguishes!(onepassword_root_search);
        assert_toggle_distinguishes!(passbolt_read_only);
        assert_toggle_distinguishes!(passbolt_root_search);
        assert_toggle_distinguishes!(pass_read_only);
        assert_toggle_distinguishes!(pass_root_search);
        assert_toggle_distinguishes!(proton_pass_read_only);
        assert_toggle_distinguishes!(proton_pass_root_search);
        assert_toggle_distinguishes!(kdbx_read_only);
        assert_toggle_distinguishes!(kdbx_root_search);
    }

    /// The kdbx read-only / root-search toggles default off, so the resolver's
    /// `if secret_settings.kdbx_root_search` gate is false on a fresh install
    /// and the root-widening fallback never runs unless the user opts in. This
    /// is the config half of #327-safe read-widening; the live keepassxc-cli
    /// path is covered end-to-end only, not in a unit test.
    #[test]
    fn secret_settings_kdbx_read_widening_toggles_default_off() {
        use super::SecretSettings;
        let d = SecretSettings::default();
        assert!(!d.kdbx_read_only);
        assert!(!d.kdbx_root_search);
    }

    /// A config predating the kdbx read-only / root-search fields must still
    /// load, with both toggles off — `#[serde(default)]` is what makes the old
    /// behaviour (scoped reads only) survive the upgrade.
    #[test]
    fn secret_settings_without_kdbx_read_widening_fields_still_deserializes() {
        use super::SecretSettings;

        let older_config = r"
            kdbx_enabled = true
            kdbx_use_password = true
        ";

        let settings: SecretSettings =
            toml::from_str(older_config).expect("a config predating the fields must still parse");

        assert!(!settings.kdbx_read_only);
        assert!(!settings.kdbx_root_search);
        assert!(settings.kdbx_enabled);
    }

    /// A fresh install has no hardware-key second factor: the field defaults to
    /// `None`, preserving the historical password/key-file-only unlock.
    #[test]
    fn secret_settings_default_has_no_yubikey_slot() {
        use super::SecretSettings;
        assert_eq!(SecretSettings::default().kdbx_yubikey_slot, None);
    }

    /// A config written before the YubiKey slot existed must still load, and
    /// must load with `kdbx_yubikey_slot == None` — the behaviour those users
    /// already have. `#[serde(default)]` on the field is what makes this hold.
    #[test]
    fn secret_settings_without_yubikey_slot_field_still_deserializes() {
        use super::SecretSettings;

        let older_config = r"
            kdbx_enabled = true
            kdbx_use_password = true
        ";

        let settings: SecretSettings =
            toml::from_str(older_config).expect("a config predating the field must still parse");

        assert_eq!(settings.kdbx_yubikey_slot, None);
        assert!(settings.kdbx_enabled);
    }

    /// A configured slot round-trips through TOML unchanged, including the
    /// `slot:serial` form.
    #[test]
    fn secret_settings_yubikey_slot_round_trips_through_toml() {
        use super::SecretSettings;

        let settings = SecretSettings {
            kdbx_yubikey_slot: Some("2:12345678".to_string()),
            ..Default::default()
        };

        let encoded = toml::to_string(&settings).expect("SecretSettings is serializable");
        let decoded: SecretSettings = toml::from_str(&encoded).expect("round trip");
        assert_eq!(decoded.kdbx_yubikey_slot, Some("2:12345678".to_string()));
    }

    /// Issue #3: the spin row and a drag share one 180..=500 range.
    #[test]
    fn clamp_sidebar_width_keeps_the_settings_range() {
        assert_eq!(clamp_sidebar_width(179), 180);
        assert_eq!(clamp_sidebar_width(180), 180);
        assert_eq!(clamp_sidebar_width(320), 320);
        assert_eq!(clamp_sidebar_width(500), 500);
        assert_eq!(clamp_sidebar_width(501), 500);
    }

    /// Issue #401: with the feature off, showing a session never hides the
    /// sidebar.
    #[test]
    fn sidebar_action_on_shown_is_none_when_disabled() {
        assert_eq!(sidebar_action_on_session_shown(false), None);
    }

    /// Issue #401: with the feature on, every session shown hides the sidebar —
    /// the settled AC4 contract (a connect hides even after a manual reveal).
    #[test]
    fn sidebar_action_on_shown_hides_when_enabled() {
        assert_eq!(
            sidebar_action_on_session_shown(true),
            Some(SidebarAutoAction::Hide)
        );
    }

    /// Issue #401: closing the last session (zero remaining) reveals the sidebar
    /// when the feature is on.
    #[test]
    fn sidebar_action_on_last_close_reveals_when_enabled() {
        assert_eq!(
            sidebar_action_on_session_closed(true, 0),
            Some(SidebarAutoAction::Show)
        );
    }

    /// Issue #401: closing a session while others remain leaves the sidebar
    /// hidden, regardless of how many remain.
    #[test]
    fn sidebar_action_on_non_last_close_does_nothing() {
        assert_eq!(sidebar_action_on_session_closed(true, 1), None);
        assert_eq!(sidebar_action_on_session_closed(true, 3), None);
    }

    /// Issue #401: with the feature off, closing the last session does not
    /// touch the sidebar (FR5).
    #[test]
    fn sidebar_action_on_close_is_none_when_disabled() {
        assert_eq!(sidebar_action_on_session_closed(false, 0), None);
    }

    /// Issue #401: the setting is opt-in — a fresh `UiSettings` has it off.
    #[test]
    fn auto_hide_sidebar_defaults_to_false() {
        assert!(!UiSettings::default().auto_hide_sidebar_on_connect);
    }

    /// Issue #401: a config predating the field parses with auto-hide off, and
    /// an explicit `true` round-trips (mirrors the sibling serde tests).
    #[test]
    fn auto_hide_sidebar_round_trips_through_toml() {
        let without_key: UiSettings =
            toml::from_str("color_scheme = \"system\"\n").expect("a [ui] table without the key");
        assert!(!without_key.auto_hide_sidebar_on_connect);

        let enabled: UiSettings = toml::from_str("auto_hide_sidebar_on_connect = true\n")
            .expect("a stored value must parse");
        assert!(enabled.auto_hide_sidebar_on_connect);
    }

    /// Issue #486: a config predating `builtin_compose` loads with it off, and
    /// an explicit `true` survives a save and a load.
    #[test]
    fn builtin_compose_round_trips_through_toml() {
        use crate::config::TerminalSettings;

        let without_key: TerminalSettings =
            toml::from_str("font_size = 11\n").expect("a [terminal] table without the key");
        assert!(!without_key.builtin_compose);

        let on = TerminalSettings {
            builtin_compose: true,
            ..Default::default()
        };
        let text = toml::to_string(&on).expect("terminal settings serialise");
        let back: TerminalSettings = toml::from_str(&text).expect("and parse back");
        assert!(back.builtin_compose);
    }

    /// Issue #3: an unset or out-of-range saved width resets to the default
    /// (as in 0.23.12) instead of being clamped; an in-range one is kept.
    #[test]
    fn effective_sidebar_width_falls_back_to_default() {
        let width = |w| {
            UiSettings {
                sidebar_width: w,
                ..Default::default()
            }
            .effective_sidebar_width()
        };
        assert_eq!(width(None), 320);
        assert_eq!(width(Some(600)), 320);
        assert_eq!(width(Some(150)), 320);
        assert_eq!(width(Some(250)), 250);
    }

    /// A config written by an older build (no `session_toolbar_handle_position`
    /// key) still loads and falls back to the top-centre default.
    #[test]
    fn ui_settings_without_handle_position_load_as_top_centre() {
        let toml = "\n            sidebar_width = 480\n            reveal_session_toolbar_on_hover = true\n        ";
        let loaded: UiSettings = toml::from_str(toml).expect("older config still parses");
        assert_eq!(
            loaded.session_toolbar_handle_position,
            SessionToolbarHandlePosition::TopCentre
        );
    }
}

/// The platform default backend, and where a backend profile falls back to,
/// asserted per platform: the system Keychain on macOS, libsecret elsewhere.
#[cfg(test)]
mod platform_default_backend_tests {
    use super::{AppSettings, SecretBackendProfile, SecretBackendType, SecretSettings};
    use crate::secret::plan::select_backend_for_load;
    use std::path::Path;

    const PLATFORM_DEFAULT: SecretBackendType = if cfg!(target_os = "macos") {
        SecretBackendType::MacOsKeychain
    } else {
        SecretBackendType::LibSecret
    };

    /// A fresh install, a settings file without `[secrets]`, and a
    /// `[secrets]` table without `preferred_backend` all get the platform's
    /// keyring.
    #[test]
    fn a_missing_backend_is_the_platform_keyring() {
        assert_eq!(
            SecretSettings::default().preferred_backend,
            PLATFORM_DEFAULT
        );
        let no_table: AppSettings = toml::from_str("").expect("an empty settings file");
        assert_eq!(no_table.secrets.preferred_backend, PLATFORM_DEFAULT);
        let no_field: AppSettings = toml::from_str("[secrets]\nkdbx_enabled = false\n")
            .expect("a [secrets] table without preferred_backend");
        assert_eq!(no_field.secrets.preferred_backend, PLATFORM_DEFAULT);
    }

    /// A stored choice is kept on every platform: a configuration copied
    /// from Linux still says libsecret on macOS (the Keychain serves it),
    /// and is not rewritten on load.
    #[test]
    fn a_stored_backend_is_kept() {
        for (stored, expected) in [
            ("lib_secret", SecretBackendType::LibSecret),
            ("mac_os_keychain", SecretBackendType::MacOsKeychain),
        ] {
            let parsed: AppSettings =
                toml::from_str(&format!("[secrets]\npreferred_backend = \"{stored}\"\n"))
                    .expect("a stored backend");
            assert_eq!(parsed.secrets.preferred_backend, expected, "{stored}");
        }
        let rendered = toml::to_string(&SecretSettings {
            preferred_backend: SecretBackendType::MacOsKeychain,
            ..SecretSettings::default()
        })
        .expect("serialize");
        assert!(
            rendered.contains("preferred_backend = \"mac_os_keychain\""),
            "{rendered}"
        );
    }

    /// A profile that names no usable profile (removed, or made on another
    /// computer) reads with the default backend, which is the Keychain on a
    /// fresh macOS install; a KeePass profile with no database falls back
    /// to the keyring too.
    #[test]
    fn profiles_fall_back_to_the_platform_keyring() {
        let mut secrets = SecretSettings::default();
        let keepass = SecretBackendProfile::new(
            "KeePass".into(),
            SecretBackendType::KeePassXc,
            Path::new("/data"),
        );
        let keepass_id = keepass.id;
        secrets.backend_profiles.push(keepass);
        let unknown = Some(uuid::Uuid::new_v4());
        assert_eq!(
            select_backend_for_load(secrets.for_profile(unknown)),
            PLATFORM_DEFAULT
        );
        assert_eq!(
            select_backend_for_load(secrets.for_profile(None)),
            PLATFORM_DEFAULT
        );
        let profile = secrets.for_profile(Some(keepass_id));
        assert_eq!(profile.preferred_backend, SecretBackendType::KeePassXc);
        assert!(profile.kdbx_path.is_none() && profile.enable_fallback);
        assert_eq!(
            select_backend_for_load(profile),
            SecretBackendType::LibSecret
        );
    }
}

#[cfg(test)]
mod backend_profile_tests {
    use super::{AppSettings, SecretBackendProfile, SecretBackendType, SecretSettings};
    use secrecy::{ExposeSecret, SecretString};
    use std::path::Path;

    fn work() -> SecretBackendProfile {
        SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::Bitwarden,
            Path::new("/data"),
        )
    }

    #[test]
    fn session_unlock_does_not_fall_back_or_modify_another_profile() {
        let mut settings = SecretSettings::default();
        for name in ["Work", "Home"] {
            settings.backend_profiles.push(SecretBackendProfile::new(
                name.into(),
                SecretBackendType::KdbxFile,
                std::path::Path::new("/data"),
            ));
        }
        let id = settings.backend_profiles[0].id;
        settings.exact_profile_mut(Some(id)).unwrap().kdbx_password =
            Some(secrecy::SecretString::from("synthetic"));
        assert!(settings.for_profile(Some(id)).kdbx_password.is_some());
        assert!(settings.kdbx_password.is_none());
        assert!(
            settings.backend_profiles[1]
                .settings
                .kdbx_password
                .is_none()
        );
        settings.backend_profiles.remove(0);
        assert!(settings.exact_profile_mut(Some(id)).is_none());
    }

    #[test]
    fn a_new_profile_has_its_own_account_and_keyring_scope() {
        let a = work();
        let b = work();
        assert_ne!(a.id, b.id);
        assert_eq!(
            a.settings.keyring_scope.as_deref(),
            Some(a.id.to_string().as_str())
        );
        assert_eq!(
            a.settings.bitwarden_data_dir.as_deref(),
            Some(
                Path::new("/data/bitwarden")
                    .join(a.id.to_string())
                    .as_path()
            )
        );
        assert_ne!(a.settings.bitwarden_data_dir, b.settings.bitwarden_data_dir);
    }

    #[test]
    fn a_loaded_profile_holds_no_profiles_and_is_scoped_by_its_id() {
        let mut settings = SecretSettings::default();
        let mut profile = SecretBackendProfile::new(
            "Work".to_owned(),
            SecretBackendType::Bitwarden,
            std::path::Path::new("/data"),
        );
        let nested = profile.clone();
        profile.settings.backend_profiles.push(nested);
        profile.settings.default_profile_name = Some("Nested".to_owned());
        profile.settings.keyring_scope = Some("something-else".to_owned());
        let id = profile.id;
        settings.backend_profiles.push(profile);

        settings.normalize_profiles(std::path::Path::new("/data"));

        let loaded = &settings.backend_profiles[0].settings;
        assert!(loaded.backend_profiles.is_empty());
        assert!(loaded.default_profile_name.is_none());
        assert_eq!(loaded.keyring_scope, Some(id.to_string()));
    }

    #[test]
    fn unlock_mode_is_not_written_while_default_and_old_files_read_as_default() {
        let default_text = toml::to_string(&SecretSettings::default()).unwrap();
        assert!(!default_text.contains("unlock_mode"));
        let old: SecretSettings = toml::from_str("preferred_backend = \"bitwarden\"").unwrap();
        assert_eq!(old.unlock_mode, crate::config::UnlockMode::OnDemand);

        let manual = SecretSettings {
            unlock_mode: crate::config::UnlockMode::Manual,
            ..SecretSettings::default()
        };
        let text = toml::to_string(&manual).unwrap();
        assert!(text.contains("unlock_mode = \"manual\""));
        let back: SecretSettings = toml::from_str(&text).unwrap();
        assert_eq!(back.unlock_mode, crate::config::UnlockMode::Manual);
        assert_ne!(back, SecretSettings::default());
    }

    #[test]
    fn for_profile_falls_back_to_the_default() {
        let profile = work();
        let id = profile.id;
        let secrets = SecretSettings {
            preferred_backend: SecretBackendType::LibSecret,
            backend_profiles: vec![profile],
            ..SecretSettings::default()
        };
        assert_eq!(
            secrets.for_profile(Some(id)).preferred_backend,
            SecretBackendType::Bitwarden
        );
        assert_eq!(
            secrets.for_profile(None).preferred_backend,
            SecretBackendType::LibSecret
        );
        // A profile removed, or made on another computer.
        assert_eq!(
            secrets
                .for_profile(Some(uuid::Uuid::new_v4()))
                .preferred_backend,
            SecretBackendType::LibSecret
        );
    }

    #[test]
    fn profiles_survive_a_save_and_load() {
        let mut settings = AppSettings::default();
        settings.secrets.default_profile_name = Some("Home".into());
        settings.secrets.backend_profiles.push(work());
        let text = toml::to_string(&settings).expect("serialize");
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert_eq!(back.secrets.default_profile_name.as_deref(), Some("Home"));
        assert_eq!(
            back.secrets.backend_profiles,
            settings.secrets.backend_profiles
        );
    }

    #[test]
    fn settings_without_profiles_write_no_profile_keys() {
        let text = toml::to_string(&AppSettings::default()).expect("serialize");
        assert!(!text.contains("backend_profiles"), "{text}");
        assert!(!text.contains("keyring_scope"), "{text}");
    }

    #[test]
    fn runtime_secrets_are_restored_for_each_profile() {
        let mut before = SecretSettings::default();
        let mut profile = work();
        profile.settings.bitwarden_password = Some(SecretString::from("work-pw"));
        before.backend_profiles.push(profile);
        before.passbolt_passphrase = Some(SecretString::from("home-pp"));

        // As collected from a dialog: entries blank.
        let mut collected = before.clone();
        collected.passbolt_passphrase = None;
        collected.backend_profiles[0].settings.bitwarden_password = None;

        collected.restore_runtime_secrets(&before);
        assert_eq!(
            collected
                .passbolt_passphrase
                .as_ref()
                .unwrap()
                .expose_secret(),
            "home-pp"
        );
        assert_eq!(
            collected.backend_profiles[0]
                .settings
                .bitwarden_password
                .as_ref()
                .unwrap()
                .expose_secret(),
            "work-pw"
        );
    }
}
