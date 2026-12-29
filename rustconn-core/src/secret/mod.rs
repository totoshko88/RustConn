//! Secret management module for `RustConn`
//!
//! This module provides secure credential storage through multiple backends:
//! - Direct KDBX file access (compatible with `KeePassXC`, GNOME Secrets, `OneKeePass`)
//! - libsecret / macOS Keychain integration when the `system-keyring` feature is enabled
//! - Bitwarden CLI integration
//! - 1Password CLI integration
//! - Proton Pass CLI integration
//!
//! The `SecretManager` provides a unified interface with automatic fallback
//! when the primary backend is unavailable.

mod backend;
mod bitwarden;
/// Persistent `bw serve` HTTP transport (feature `bitwarden-serve`, W2).
#[cfg(feature = "bitwarden-serve")]
pub mod bitwarden_serve;
mod cancellation;
mod detection;
mod edit_plan;
mod encrypted_file;
pub mod entries;
mod factory;
pub mod hierarchy;
mod kdbx_backend;
mod kdbx_keyring;
mod kdbx_move;
pub mod keyring;
#[cfg(all(feature = "system-keyring", not(target_os = "macos")))]
mod libsecret;
pub(crate) mod local_crypto;
pub mod lock_state;
#[cfg(all(feature = "system-keyring", target_os = "macos"))]
pub mod macos_keychain;
mod manager;
pub mod migration;
mod onepassword;
mod pass;
mod passbolt;
pub mod passphrase_strength;
pub mod plan;
mod portable_encrypted_file;
mod proton_pass;
pub mod remmina_keyring;
mod resolver;
pub mod script_resolver;
pub mod serde_helpers;
mod status;
mod store_key;
mod touch;
mod transfer_plan;
mod vault_identity;
mod verification;

/// The time limit of one operation of a vault reached through its command line tool.
///
/// That is Bitwarden, 1Password, Passbolt, `pass` and Proton Pass. The GUI bounds each vault operation with it, and a
/// backend that bounds its own commands uses the same value.
pub const CLI_VAULT_OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);

pub use backend::{BackendAvailability, LookupIdentity, SecretBackend};
pub use bitwarden::{
    BitwardenBackend, BitwardenVersion, SaveLocation, auto_unlock, clear_bitwarden_session_state,
    clear_session_key, configure_server, delete_api_credentials_from_keyring,
    delete_master_password_from_keyring, get_api_credentials_from_keyring, get_bitwarden_version,
    get_bw_cmd, get_master_password_from_keyring, get_session_key, has_session_key,
    is_serve_preferred, keeps_bitwarden_cli_running, lock_vault, login_with_api_key, logout,
    resolve_bw_cmd, set_bw_cmd, set_serve_preferred, set_session_key, shutdown_serve,
    stop_serve_on_lock, store_api_credentials_in_keyring, store_master_password_in_keyring,
    sync_on_next_unlock, unlock_vault, unlock_vault_blocking,
};
/// Per-account forms of the Bitwarden functions above, for a backend profile
/// with its own `bw` data directory (`None` is the default account).
pub use bitwarden::{
    ServerUrlError, check_server_url, clear_session_key_in, configure_server_in,
    delete_api_credentials_from_keyring_scoped, delete_master_password_from_keyring_scoped,
    get_api_credentials_from_keyring_scoped, get_master_password_from_keyring_scoped,
    get_session_key_in, has_session_key_in, instance_keyring_key, lock_vault_in,
    login_with_api_key_in, logout_in, refresh_due_in, set_session_key_in,
    store_api_credentials_in_keyring_scoped, store_master_password_in_keyring_scoped,
    sync_on_next_unlock_in, unlock_vault_blocking_in, unlock_vault_in,
};
pub use cancellation::CancellationToken;
pub use detection::{
    PasswordManagerInfo, VERSION_REGEX, detect_bitwarden, detect_gnome_secrets, detect_keepass,
    detect_keepassxc, detect_libsecret, detect_onepassword, detect_pass, detect_passbolt,
    detect_password_managers, get_password_manager_launch_command, open_password_manager,
    url_open_command,
};
pub use encrypted_file::{EncryptedFileBackend, default_encrypted_store_path};
pub use entries::{ConnectionHint, EntryDetails, VaultEntrySummary};
pub use factory::{build_backend, keyring_backend, portable_backend_from_settings};
pub use hierarchy::{
    GROUPS_SUBFOLDER, GroupCreationResult, KEEPASS_ROOT_GROUP, KeePassHierarchy, PATH_SEPARATOR,
};
pub use kdbx_backend::KdbxBackend;
pub use kdbx_keyring::{
    delete_kdbx_password_from_keyring, get_kdbx_password_from_keyring,
    store_kdbx_password_in_keyring,
};
/// Keyring entries of a backend profile: the same helpers with the profile's
/// keyring scope (`SecretSettings::keyring_scope`; `None` is the default
/// backend).
pub use kdbx_keyring::{
    delete_kdbx_password_from_keyring_scoped, get_kdbx_password_from_keyring_scoped,
    store_kdbx_password_in_keyring_scoped,
};
#[cfg(all(feature = "system-keyring", not(target_os = "macos")))]
pub use libsecret::LibSecretBackend;
#[cfg(all(feature = "system-keyring", target_os = "macos"))]
pub use macos_keychain::MacOsKeychainBackend;
pub use manager::{
    BulkOperationResult, CACHE_TTL_SECONDS, CredentialUpdate, SecretManager, StoreOutcome,
};
pub use onepassword::{
    OnePasswordBackend, OnePasswordStatus, OnePasswordVersion, delete_token_from_keyring,
    get_onepassword_status, get_onepassword_version, get_token_from_keyring,
    signout as onepassword_signout, store_token_in_keyring,
};
pub use onepassword::{
    delete_token_from_keyring_scoped, get_token_from_keyring_scoped, store_token_in_keyring_scoped,
};
pub use pass::PassBackend;
pub use passbolt::{
    PassboltBackend, PassboltStatus, PassboltVersion, delete_passphrase_from_keyring,
    get_passbolt_status, get_passbolt_version, get_passphrase_from_keyring,
    store_passphrase_in_keyring,
};
pub use passbolt::{
    delete_passphrase_from_keyring_scoped, get_passphrase_from_keyring_scoped,
    store_passphrase_in_keyring_scoped,
};
pub use portable_encrypted_file::{
    delete_portable_passphrase_from_keyring_scoped, get_portable_passphrase_from_keyring_scoped,
    store_portable_passphrase_in_keyring_scoped,
};
pub use vault_identity::{VaultIdentity, merge_vault_identity, sanitize_domain, split_down_level};
// `MIN_REASONABLE_LENGTH` is deliberately *not* re-exported here. Flattened to
// this level it reads as `MIN_PASSPHRASE_LENGTH`, which is the name of an
// enforced minimum, and the whole point of the module is that there is none —
// the same field opens existing files, so a floor would lock users out of their
// own credentials. `PassphraseStrength::TooShort` tells the UI everything it
// needs. Reach for the constant under `passphrase_strength::` if a caller ever
// genuinely needs the number.
pub use edit_plan::{
    GroupKeyMove, KeyMove, VaultKeys, group_entry_path, group_key_moves, keepass_entry_path,
    key_moves, vault_key_owner, vault_keys,
};
pub use kdbx_move::{
    CopyOutcome, EntryStore, KdbxEntryStore, KdbxMovePlan, KdbxMoveReport, apply_kdbx_move,
    copy_then_delete, kdbx_move_plan,
};
pub use passphrase_strength::{PassphraseStrength, assess_passphrase};
pub use plan::{
    VaultKeyMigration, plan_vault_key_migration, select_backend_for_load, vault_key_changed_by_edit,
};
pub use portable_encrypted_file::{
    PORTABLE_STORE_FILE_NAME, PortableEncryptedFileBackend, PortableStoreSetup,
    change_portable_passphrase, delete_portable_passphrase_from_keyring,
    entry_count as portable_entry_count, get_portable_passphrase_from_keyring,
    prepare_portable_store, resolve_portable_store_path, store_portable_passphrase_in_keyring,
    verify_portable_passphrase,
};
pub use proton_pass::{ProtonPassBackend, pass_cli_sandbox_env};
pub use resolver::{
    CredentialResolver, inheritance_boundary, password_route, resolve_group_kdbx_path_override,
    resolve_group_secret_backend, resolve_kdbx_path_override, resolve_secret_backend,
};
pub use status::{KeePassStatus, parse_keepassxc_version};
pub use store_key::{
    generate_store_key, generate_store_key_for_connection, generate_store_key_with_group,
    vault_keys_for_connection,
};
pub use touch::{TouchObserver, set_touch_observer};
pub use transfer_plan::{
    CredentialTransferItem, CredentialTransferPlan, import_store_key, plan_credential_transfer,
    transfer_key_for_group, transfer_keys_for_connection,
};
// shortcut: no GUI or CLI consumer; hidden from the docs until the owner decides on removal.
#[doc(hidden)]
pub use verification::{
    CredentialStatus, CredentialVerificationManager, DialogPreFillData, VerifiedCredentials,
};

/// Three-state credential storage choice for backend master credentials.
///
/// Used by Settings → Secrets to consolidate the previous "Save password" and
/// "Save to system keyring" check pair into a single canonical selector.
///
/// Persistence in [`crate::config::SecretSettings`] uses two underlying fields
/// for backward compatibility:
/// - `*_password_encrypted: Option<String>` — set when [`Self::EncryptedFile`]
/// - `*_save_to_keyring: bool`             — set when [`Self::SystemKeyring`]
///
/// The two fields are mutually exclusive; combinations are reduced through
/// [`Self::from_legacy`] so old configs continue to work unchanged.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
pub enum CredentialStorage {
    /// The credential is not persisted between sessions. The user enters it
    /// each time the application launches.
    #[default]
    None,
    /// The credential is encrypted with a machine-specific key (AES-256-GCM)
    /// and stored in `config.toml`. Convenient but tied to one machine.
    EncryptedFile,
    /// The credential is stored in the system keyring (GNOME Keyring / KDE
    /// Wallet) via libsecret. Recommended; works across machines that share a
    /// keyring backend.
    SystemKeyring,
}

impl CredentialStorage {
    /// Reduces a legacy `(encrypted_present, save_to_keyring)` pair to a single
    /// canonical [`CredentialStorage`]. Conflicting inputs (both true) prefer
    /// the keyring choice — historically the more recent and recommended one.
    #[must_use]
    pub const fn from_legacy(encrypted_present: bool, save_to_keyring: bool) -> Self {
        if save_to_keyring {
            Self::SystemKeyring
        } else if encrypted_present {
            Self::EncryptedFile
        } else {
            Self::None
        }
    }
}
