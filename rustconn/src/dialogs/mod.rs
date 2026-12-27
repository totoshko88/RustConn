//! Dialog windows for `RustConn`

/// Returns the translated label for an RDP audio mode.
///
/// The variants' `display_name()` strings live in `rustconn-core`, which
/// `xgettext` never scans (`po/update-pot.sh` walks `rustconn/src` only), so
/// wrapping that runtime value in `i18n()` would leave the labels permanently
/// untranslated. Matching on the variant here puts real literals in the GUI
/// crate where the extractor can find them.
#[must_use]
pub(crate) fn rdp_audio_mode_label(mode: rustconn_core::models::RdpAudioMode) -> String {
    use rustconn_core::models::RdpAudioMode;
    match mode {
        RdpAudioMode::None => crate::i18n::i18n("Do not play"),
        RdpAudioMode::Local => crate::i18n::i18n("Play on this computer"),
        RdpAudioMode::Remote => crate::i18n::i18n("Play on the remote computer"),
    }
}

/// Returns the translated label for an RDP clipboard direction.
///
/// Like [`rdp_audio_mode_label`], the variants' `display_name()` strings live in
/// `rustconn-core`, which `xgettext` never scans, so the GUI crate re-states the
/// literals here where the extractor can find them.
#[must_use]
pub(crate) fn rdp_clipboard_direction_label(
    dir: rustconn_core::models::RdpClipboardDirection,
) -> String {
    use rustconn_core::models::RdpClipboardDirection;
    match dir {
        RdpClipboardDirection::Off => crate::i18n::i18n("Off"),
        RdpClipboardDirection::RemoteToLocal => crate::i18n::i18n("Remote to local only"),
        RdpClipboardDirection::LocalToRemote => crate::i18n::i18n("Local to remote only"),
        RdpClipboardDirection::Both => crate::i18n::i18n("Both directions"),
    }
}

/// Returns the translated label for an RDP connection's choice of where
/// Windows key combinations go; `None` follows the application setting.
///
/// The literals are re-stated here for `xgettext`, as in
/// [`rdp_audio_mode_label`].
#[must_use]
pub(crate) fn rdp_keyboard_hook_label(
    hook: Option<rustconn_core::models::RdpKeyboardHook>,
) -> String {
    use rustconn_core::models::RdpKeyboardHook;
    match hook {
        None => crate::i18n::i18n("Follow the app setting"),
        Some(RdpKeyboardHook::Local) => crate::i18n::i18n("On this computer"),
        Some(RdpKeyboardHook::Remote) => crate::i18n::i18n("On the remote computer"),
        Some(RdpKeyboardHook::FullscreenOnly) => crate::i18n::i18n("Only in full screen"),
    }
}

pub mod app_lock;
mod ask_prompt;
mod backend_missing;
pub mod backend_profiles;
mod bitwarden_unlock;
mod cluster;
mod command_palette;
pub(crate) mod connection;
pub mod connection_wizard;
pub mod credential_transfer;
mod diagnostics;
mod diagnostics_text;
mod export;
mod flatpak_components;
mod history;
pub mod icon_picker;
mod import;
pub(crate) mod install_client;
mod kdbx_unlock;
pub mod key_setup;
pub mod key_unlock;
mod log_viewer;
mod network_scan;
mod password;
mod password_generator;
pub mod portable_migration;
pub mod portable_passphrase_change;
mod portable_unlock;
pub mod recording;
pub mod script;
pub(crate) mod script_examples;
pub mod script_reference;
pub(crate) mod settings;
mod shortcuts;
mod smart_folder;
mod snippet;
pub mod split_tabs;
mod statistics;
mod template;
mod template_manager;
mod terminal_search;
pub mod tunnel;
pub mod tunnel_builder;
mod variable_setup;
mod variables;
pub mod vault_entry;
pub mod widgets;
mod wol;
mod workspace;

use std::cell::RefCell;
use std::rc::Rc;

pub use ask_prompt::{show_ask_dialog, show_macro_ask_dialog};
pub use backend_missing::{BackendMissingResponse, show_backend_missing_dialog};
pub use bitwarden_unlock::{
    BitwardenUnlockContext, BitwardenUnlockResponse, show_bitwarden_unlock_dialog,
};
pub use cluster::{ClusterCallback, ClusterDialog, ClusterListDialog, ClusterSummary};
pub use command_palette::{CommandPaletteDialog, OpenTabInfo, SnippetSummary};
pub use connection::ConnectionDialog;
pub use connection_wizard::{ConnectionWizard, PartialConnection, WizardResult};
pub use diagnostics::{ActionHandler as DiagnosticsActionHandler, present_diagnostics};
pub use export::{ExportCallback, ExportDialog};
pub use flatpak_components::{FlatpakComponentsDialog, should_show_flatpak_components_menu};
pub use history::HistoryDialog;
pub use import::ImportDialog;
pub use install_client::present_missing_client;
pub use kdbx_unlock::{KdbxUnlockResponse, show_kdbx_unlock_dialog};
pub use log_viewer::LogViewerDialog;
pub use network_scan::NetworkScanDialog;
pub use password::{PasswordDialog, PasswordDialogResult};
pub use password_generator::show_password_generator_dialog;
pub use portable_unlock::{PortableUnlockResponse, show_portable_unlock_dialog};
pub use recording::RecordingsDialog;
use rustconn_core::config::AppSettings;
use rustconn_core::import::ImportResult;
use rustconn_core::models::{Connection, Snippet};
use rustconn_core::variables::Variable;
use secrecy::SecretString;
pub use settings::SettingsDialog;
pub use shortcuts::ShortcutsDialog;
pub(crate) use shortcuts::fixed_shortcut_accels;
pub use smart_folder::{SmartFolderCallback, SmartFolderDialog};
pub use snippet::SnippetDialog;
pub use statistics::{StatisticsDialog, empty_statistics};
pub use template::{TemplateCallback, TemplateDialog};
pub use template_manager::TemplateManagerDialog;
pub use terminal_search::TerminalSearchBar;
pub use tunnel::TunnelManagerWindow;
pub use variable_setup::{VariableSetupResponse, show_variable_setup_dialog};
pub use variables::VariablesDialog;
pub use wol::WolDialog;
pub use workspace::WorkspaceManagerDialog;

/// Result from connection dialog containing connection and optional password
#[derive(Debug, Clone)]
pub struct ConnectionDialogResult {
    /// The connection configuration
    pub connection: Connection,
    /// Password value if user entered one (for KeePass/Keyring/Stored sources)
    pub password: Option<SecretString>,
}

/// Type alias for connection dialog callback
pub type ConnectionCallback = Rc<RefCell<Option<Box<dyn Fn(Option<ConnectionDialogResult>)>>>>;

/// Type alias for import dialog callback
pub type ImportCallback = Rc<RefCell<Option<Box<dyn Fn(Option<ImportResult>)>>>>;

/// A saved connection the user chose to update from an import (update mode of the
/// review step).
#[derive(Debug, Clone)]
pub struct ImportUpdate {
    /// The saved connection with the settings of the import.
    pub connection: Connection,
    /// `updated_at` of the saved connection the review compared against. If the saved
    /// one changed since, the update is not applied.
    pub base_updated_at: chrono::DateTime<chrono::Utc>,
}

/// Type alias for import dialog callback with source name and the chosen updates
pub type ImportWithSourceCallback =
    Rc<RefCell<Option<Box<dyn Fn(Option<ImportResult>, String, Vec<ImportUpdate>)>>>>;

/// Type alias for settings dialog callback
pub type SettingsCallback = Rc<RefCell<Option<Box<dyn Fn(Option<AppSettings>)>>>>;

/// Type alias for snippet dialog callback
pub type SnippetCallback = Rc<RefCell<Option<Box<dyn Fn(Option<Snippet>)>>>>;

/// Type alias for variables dialog callback
pub type VariablesCallback = Rc<RefCell<Option<Box<dyn Fn(Option<Vec<Variable>>)>>>>;
