//! Configuration management for `RustConn`
//!
//! This module provides the `ConfigManager` for loading and saving
//! configuration files in TOML format.

pub mod app_lock;
mod encryption;
pub mod keybindings;
mod manager;
pub mod merge;
pub mod settings;
mod version_skew;
pub mod watch;

pub use app_lock::AppLock;
pub use encryption::{Notice, SavedAppLock, startup_ui_file, take_refused_save};
pub use keybindings::{
    KeybindingCategory, KeybindingDef, KeybindingSettings, MacroKeybindError, default_keybindings,
    default_passthrough_exceptions, is_valid_accelerator, validate_macro_keybind,
};
pub use manager::{
    BackupStatus, ConfigManager, TrashLists, config_dir_override, rustconn_config_dir,
    set_config_dir_override,
};
pub use settings::{
    AppSettings, BackendProfilesFile, ColorScheme, ConnectionSettings, KeyringRevocations,
    LoggingSettings, NetworkSettings, QuickConnectHistoryItem, RendererPreference,
    SIDEBAR_ROW_MARGIN_MAX, SIDEBAR_ROW_MARGIN_MIN, SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX,
    SIDEBAR_WIDTH_MIN, SecretBackendProfile, SecretBackendType, SecretSettings,
    SessionRestoreSettings, SessionToolbarHandlePosition, SidebarAutoAction, SidebarFontSize,
    StartupAction, TabTitleFormat, TerminalSettings, UiSettings, UnlockMode, clamp_sidebar_width,
    remove_profile_data_dir, sidebar_action_on_session_closed, sidebar_action_on_session_shown,
};
pub use version_skew::is_newer_than_running;
pub(crate) use version_skew::quarantine_file;
// MonitoringSettings is re-exported from the monitoring module, not config
