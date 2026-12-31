//! `RustConn` Core Library
//!
//! This crate provides the core functionality for the `RustConn` connection manager,
//! including connection management, protocol handling, configuration, and import capabilities.
//!
//! # Crate Structure
//!
//! The main modules; the full list is the `pub mod` block below.
//!
//! - [`models`] - Core data structures (Connection, Group, Protocol configs)
//! - [`config`] - Application settings and persistence
//! - [`connection`] - Connection CRUD operations and managers
//! - [`protocol`] - Protocol trait and implementations (SSH, RDP, VNC, SPICE, Telnet, Serial, SFTP, Kubernetes, MOSH, WinRM, Web, Zero Trust)
//! - [`import`] / [`export`] - Format converters (Remmina, Asbru-CM, SSH config, Ansible, MobaXterm,
//!   Royal TS, SecureCRT, PuTTY, mRemoteNG, RDM, RDP files, virt-viewer, libvirt, CSV, native)
//! - [`secret`] - Credential backends and resolvers; host keyring integration is optional
//! - [`search`] - Fuzzy search with caching and debouncing
//! - [`automation`] - Expect scripts, key sequences, tasks
//! - [`performance`] - Search debouncer
//! - [`sync`] / [`session`] / [`ssh_tunnel`] - Cloud/group sync, session logging, SSH tunnels
//!
//! # Feature Flags
//!
//! The default feature set is intentionally empty so `rustconn-core` can be used
//! as a headless domain library.
//!
//! - `system-keyring` - Host keyring integration (`oo7`/macOS Keychain)
//! - `vnc-embedded` - Native VNC client via `vnc-rs`
//! - `rdp-embedded` - Native RDP client via `IronRDP`
//! - `gfx-h264` - RDP EGFX/H.264 pipeline support
//! - `rd-gateway` - Native RD Gateway tunneling for embedded RDP
//! - `web-embedded` - Makes the embedded WebKitGTK browser the default for new Web connections
//! - `bitwarden-serve` - Persistent `bw serve` transport for the Bitwarden backend
//! - `lock-events` - D-Bus listener for screen lock and suspend (Linux; the GUI
//!   always enables it)
//!
//! SPICE sessions use an external viewer (virt-viewer/remote-viewer); the
//! native embedded SPICE client was removed in 0.18.0.

// Enable missing_docs warning for public API documentation
#![warn(missing_docs)]
// Inline test modules import items via `use super::*` and sometimes also via explicit
// `use crate::...` paths — the latter are flagged as redundant. Suppressing here avoids
// touching every inline test module.
#![cfg_attr(
    test,
    allow(
        redundant_imports,
        clippy::print_stderr,
        reason = "test modules use super::* plus explicit imports; tests may print diagnostics"
    )
)]

// Domain model, persistence, and headless management modules.
pub mod activity_monitor;
pub mod automation;
pub mod busy;
pub mod cli_download;
pub mod cluster;
pub mod config;
pub mod connection;
pub mod connection_link;
pub mod crash_report;
pub mod diagnostics;
pub mod dialog_utils;
pub mod display_geometry;
pub mod dynamic_folder;
pub mod embedded_client_error;
pub mod error;
pub mod export;
pub mod flatpak;
pub mod fs_atomic;
pub mod highlight;
pub mod host_check;
pub mod import;
pub mod jump_route;
pub mod lock_events;
pub mod mc_ssh;
pub mod models;
pub mod monitoring;
pub mod network_scan;
pub mod oui;
mod oui_data;
pub mod password_generator;
pub mod performance;
pub mod placeholders;
pub mod proc;
pub mod progress;
pub mod protocol;
pub mod proxmox;
pub mod remote_editor;
pub mod remote_script;
pub mod runtime_dir;
pub mod script;
pub mod search;
pub mod secret;
pub mod session;
pub mod session_placement;
pub mod sftp;
pub mod shell_escape;
pub mod smart_folder;
pub mod snap;
pub mod snippet;
pub mod socks_relay;
pub mod split;
pub mod ssh_agent;
pub mod ssh_askpass;
pub mod ssh_host_key;
pub mod ssh_key_setup;
pub mod ssh_tunnel;
pub mod stale_secrets;
pub mod startup_gate;
pub mod sync;
pub mod tab_title;
pub mod template;
pub mod terminal_themes;
pub mod testing;
#[doc(hidden)]
pub mod tmux_control;
pub mod tracing;
pub mod transfer;
pub mod tunnel_manager;
pub mod tunnel_preview;
pub mod variables;
pub mod which;
pub mod wol;

pub mod workspace;

// Optional desktop/client integration modules. These modules expose pure config
// and availability types without their heavy runtime dependencies unless the
// corresponding feature is enabled.
pub mod rdp_client;
pub mod spice_client;
pub mod vnc_client;

// =============================================================================
// Convenience re-exports
//
// These flat re-exports exist for backward compatibility with property tests
// and integration tests. New code in `rustconn` (GUI) and `rustconn-cli`
// should import via modular paths (e.g. `rustconn_core::models::Connection`)
// rather than the flat namespace (`rustconn_core::Connection`).
// =============================================================================

pub use activity_monitor::{ActivityMonitorConfig, ActivityMonitorDefaults, MonitorMode};
pub use automation::{
    AutomationTemplate, CompiledRule, ConnectionTask, ExpectEngine, ExpectError, ExpectResult,
    ExpectRule, FolderConnectionTracker, KeyElement, KeySequence, KeySequenceError,
    KeySequenceResult, PendingKind, ScriptEngine, ScriptHost, ScriptParseError, ScriptProgram,
    ScriptStep, SpecialKey, StepRecorder, TaskCondition, TaskError, TaskExecutor, TaskResult,
    TaskTiming, builtin_templates, elevated_credentials_rules, render_script,
    templates_for_protocol,
};
pub use busy::{BusyGuard, BusyStack};
pub use cli_download::{
    ChecksumPolicy, CliDownloadError, CliDownloadResult, ComponentCategory,
    DOWNLOADABLE_COMPONENTS, DownloadCancellation, DownloadProgress, DownloadableComponent,
    InstallMethod, NativeArch, NativeBuild, NativeOs, PYWINRM_COMPONENT, can_install_here,
    get_arch, get_available_components, get_cli_install_dir, get_component,
    get_components_by_category, get_installation_status, get_pinned_versions,
    get_user_friendly_error, install_component, is_managed_path, uninstall_component,
};
pub use cluster::{Cluster, ClusterError, ClusterManager, ClusterResult};
pub use config::{
    AppSettings, ConfigManager, ConnectionSettings, KeybindingCategory, KeybindingDef,
    KeybindingSettings, NetworkSettings, SecretBackendType, StartupAction, default_keybindings,
    default_passthrough_exceptions, is_valid_accelerator,
};
pub use connection::{
    ConnectionManager, LoginAction, LoginPrompt, LoginPromptMatcher, LoginSequence, PortCheckError,
    PortCheckResult, ReloadOutcome, RetryConfig, RetryState, check_port, check_port_async,
    looks_like_password_prompt, looks_like_username_prompt,
};
pub use display_geometry::{DesktopRequest, desktop_request_for_area};
pub use embedded_client_error::EmbeddedClientError;
pub use error::{
    ConfigError, ConfigResult, ImportError, ProtocolError, RustConnError, SecretError,
    SessionError, SessionResult,
};
pub use export::{
    BATCH_EXPORT_THRESHOLD, BatchExportCancelHandle, BatchExportResult, BatchExporter,
    DEFAULT_EXPORT_BATCH_SIZE, ExportError, ExportFormat, ExportOptions, ExportResult,
    ExportTarget, NATIVE_FILE_EXTENSION, NATIVE_FORMAT_VERSION, NativeExport, NativeImportError,
};
pub use flatpak::{
    copy_key_to_flatpak_ssh, get_flatpak_known_hosts_path, get_flatpak_ssh_dir, host_visible_path,
    is_flatpak, is_portal_path, resolve_key_path,
};
pub use highlight::{
    CompiledHighlightRules, HighlightMatch, Rgb, builtin_defaults, parse_hex_color,
};
pub use runtime_dir::secret_file_dir;
pub use stale_secrets::{sweep_dead_owner_files, sweep_gui_owned_files};
// Deprecated flatpak-spawn functions (host_command, host_exec, host_has_command,
// host_spawn, host_which) are no longer re-exported since Flathub policy change in v0.7.7.
pub use import::{
    AnsibleInventoryImporter, AsbruImporter, BATCH_IMPORT_THRESHOLD, BatchCancelHandle,
    BatchImportResult, BatchImporter, DEFAULT_IMPORT_BATCH_SIZE, ImportResult, ImportSource,
    LibvirtXmlImporter, RdpFileImporter, RemminaImporter, RoyalTsImporter, SkippedEntry,
    SshConfigImporter, VirtViewerImporter,
};
pub use mc_ssh::{McSshEnv, cleanup_mc_ssh_env, prepare_mc_ssh_env};
pub use models::{
    BackspaceSends, Connection, ConnectionGroup, ConnectionHistoryEntry, ConnectionStatistics,
    ConnectionTemplate, Credentials, CustomProperty, DeleteSends, DynamicConnectionEntry,
    DynamicFolderConfig, DynamicFolderResult, Environment, HighlightRule, HistorySettings,
    KubernetesConfig, MoshConfig, MoshPredictMode, NetworkMode, PasswordSource, PortForward,
    PortForwardDirection, PropertyType, ProtocolConfig, ProtocolType, RdpAudioMode, RdpConfig,
    RdpGateway, RdpServerOs, Resolution, ScaleOverride, SerialBaudRate, SerialConfig,
    SerialDataBits, SerialFlowControl, SerialParity, SerialStopBits, Snippet, SnippetSort,
    SnippetTarget, SnippetVariable, SpiceConfig, SpiceImageCompression, SshAuthMethod, SshConfig,
    SshKeySource, StandaloneTunnel, TelnetConfig, TemplateError, TunnelStatus, VncConfig,
    WinRmConfig, WindowGeometry, WindowMode, WorkspaceEntry, WorkspaceProfile,
    WorkspaceSplitLayout, collect_descendant_group_ids, effective_environment,
    group_templates_by_protocol,
};
pub use monitoring::{
    CollectorHandle, CpuSnapshot, DiskMetrics, LoadAverage, METRICS_COMMAND, MemoryMetrics,
    MetricsComputer, MetricsEvent, MetricsParser, MonitoringConfig, MonitoringError,
    MonitoringOverride, MonitoringResult, MonitoringSettings, NetworkMetrics, NetworkSnapshot,
    RemoteMetrics, RemoteOsType, SYSTEM_INFO_COMMAND, SystemInfo, close_all_control_sockets,
    close_control_socket, close_dead_control_sockets, control_socket_present, effective_monitoring,
    effective_monitoring_interval, ssh_control_path, ssh_exec_factory, start_collector,
};
pub use password_generator::{
    CharacterSet, PasswordGenerator, PasswordGeneratorConfig, PasswordGeneratorError,
    PasswordGeneratorResult, PasswordStrength, estimate_crack_time,
};
pub use performance::Debouncer;
pub use progress::{
    CallbackProgressReporter, CancelHandle, LocalProgressReporter, NoOpProgressReporter,
    ProgressReporter,
};
pub use protocol::{
    ClientDetectionResult, ClientInfo, CloudProvider, FreeRdpConfig, KubernetesProtocol,
    MoshProtocol, PROTOCOL_TAB_CSS_CLASSES, Protocol, ProtocolRegistry, ProviderIconCache,
    RdpProtocol, SerialProtocol, SftpProtocol, SpiceProtocol, SshProtocol, TelnetProtocol,
    VncProtocol, WinRmProtocol, build_freerdp_args, detect_aws_cli, detect_azure_cli,
    detect_boundary, detect_cloudflared, detect_gcloud_cli, detect_hoop, detect_kubectl,
    detect_mosh, detect_oci_cli, detect_picocom, detect_provider, detect_rdp_client,
    detect_ssh_client, detect_tailscale, detect_teleport, detect_telnet_client, detect_vnc_client,
    extract_geometry_from_args, get_protocol_color_rgb, get_protocol_icon,
    get_protocol_icon_by_name, get_protocol_tab_css_class, get_zero_trust_provider_icon,
    has_decorations_flag,
};
pub use rdp_client::keyboard_layout::{
    LAYOUT_US_ENGLISH, detect_keyboard_layout, xkb_name_to_klid,
};
pub use rdp_client::quick_actions::{
    QUICK_ACTIONS, QuickAction, build_enter_sequence, build_hotkey_sequence, build_open_run_dialog,
    run_command_for,
};
pub use rdp_client::{
    AudioFormatInfo, ClipboardFormatInfo, PixelFormat, RdpClientCommand, RdpClientConfig,
    RdpClientError, RdpClientEvent, RdpRect, RdpSecurityProtocol, convert_to_bgra,
    create_frame_update, create_frame_update_with_conversion,
    input::{
        CoordinateTransform,
        MAX_RDP_HEIGHT,
        MAX_RDP_WIDTH,
        MIN_RDP_HEIGHT,
        MIN_RDP_WIDTH,
        // Keyboard input
        RdpScancode,
        SCANCODE_ALT,
        SCANCODE_CTRL,
        SCANCODE_DELETE,
        STANDARD_RESOLUTIONS,
        ctrl_alt_del_sequence,
        find_best_standard_resolution,
        generate_resize_request,
        is_modifier_keyval,
        is_printable_keyval,
        keycode_to_scancode,
        keyval_to_scancode,
        macos_keycode_to_scancode,
        should_resize,
    },
    is_embedded_rdp_available, keyval_to_unicode,
};
#[cfg(feature = "rdp-embedded")]
pub use rdp_client::{RdpClient, RdpCommandSender, RdpEventReceiver};
pub use search::cache::SearchCache;
pub use search::command_palette::{
    CommandPaletteAction, PaletteItem, PaletteMode, builtin_commands, parse_palette_input,
};
pub use search::saved::{
    MAX_SAVED_SEARCH_NAME_CHARS, MAX_SAVED_SEARCHES, SavedSearch, SavedSearchError,
    add_saved_search, remove_saved_search, rename_saved_search,
};
pub use search::{
    ConnectionSearchResult, DebouncedSearchEngine, MatchHighlight, SearchEngine, SearchError,
    SearchFilter, SearchQuery, SearchResult, benchmark,
};
// Host keyring backends are compiled only when explicitly requested. The
// headless default keeps DBus/macOS Security.framework out of rustconn-core.
#[cfg(all(feature = "system-keyring", not(target_os = "macos")))]
pub use secret::LibSecretBackend;
pub use secret::{
    CACHE_TTL_SECONDS, CancellationToken, CredentialResolver, GroupCreationResult,
    KEEPASS_ROOT_GROUP, KeePassHierarchy, KeePassStatus, PassBackend, SecretBackend, SecretManager,
    parse_keepassxc_version,
};
// shortcut: no GUI or CLI consumer; hidden from the docs until the owner decides on removal.
#[doc(hidden)]
pub use secret::{
    CredentialStatus, CredentialVerificationManager, DialogPreFillData, VerifiedCredentials,
};
pub use session::{LogConfig, LogContext, LogError, LogResult, SessionLogger, SessionType};
// Session placement (tab / split / detached window) decisions
pub use session_placement::{DetachContext, DetachVerdict, detach_verdict, may_place_in_split};
pub use sftp::{
    IdentityLoadError, build_mc_sftp_command, build_sftp_browser_uri, build_sftp_command,
    build_sftp_uri, build_sftp_uri_from_connection, ensure_identity_loaded, ensure_key_in_agent,
    get_downloads_dir, get_ssh_key_path, resolve_remote_home,
};
// `ensure_flatpak_mc_ssh_wrapper` was replaced by `mc_ssh::prepare_mc_ssh_env`,
// which generates a full ssh_config instead of only a known_hosts override.
pub use snap::{
    get_config_dir, get_confinement_message, get_data_dir, get_known_hosts_path, get_ssh_dir,
    is_interface_connected, is_sandboxed, is_snap,
};
pub use snippet::SnippetManager;
pub use spice_client::{
    SpiceClientConfig, SpiceClientError, SpiceCompression, SpiceSecurityProtocol,
    SpiceSharedFolder, build_spice_extra_flags, build_spice_viewer_args, build_vv_connection_file,
    detect_spice_viewer,
};
// Split view types (tab-scoped layouts)
pub use split::SplitDirection;
pub use split::{
    ColorId, ColorPool, DropResult, LeafPanel, PanelId, PanelNode, SPLIT_COLORS, SplitError,
    SplitLayoutModel, SplitNode, TabGroupManager, TabId,
};
pub use ssh_agent::{
    AgentError, AgentKey, AgentResult, AgentStatus, SshAgentManager, parse_agent_output,
    parse_key_list,
};
pub use sync::{
    Inventory, InventoryEntry, SYNC_TAG_PREFIX, SyncResult, default_port_for_protocol,
    load_inventory, parse_inventory_json, parse_inventory_yaml, sync_inventory, sync_tag,
};
pub use template::{
    GENERIC_TEMPLATE_ICON, PREDEFINED_TEMPLATES, PredefinedTemplate, TemplateCategory,
    TemplateManager, all_predefined_templates, find_predefined_template, symbolic_icon_for_glyph,
    templates_by_category,
};
pub use testing::{
    ConnectionTester, DEFAULT_CONCURRENCY, DEFAULT_TEST_TIMEOUT_SECS, TestError, TestResult,
    TestSummary,
};
pub use tracing::span_names;
pub use variables::{
    AskSpec, Variable, VariableError, VariableManager, VariableResult, VariableScope,
    is_ask_directive, variable_kdbx_lookup_key, variable_secret_key,
};
pub use vnc_client::is_embedded_vnc_available;
#[cfg(feature = "vnc-embedded")]
pub use vnc_client::{
    VncClient, VncClientCommand, VncClientConfig, VncClientError, VncClientEvent, VncCommandSender,
    VncEventReceiver, VncRect, VncVisibility,
};
pub use wol::{
    DEFAULT_BROADCAST_ADDRESS, DEFAULT_WOL_PORT, DEFAULT_WOL_WAIT_SECONDS, MAGIC_PACKET_SIZE,
    MacAddress, WolConfig, WolError, WolResult, generate_magic_packet, send_magic_packet, send_wol,
};
pub use workspace::WorkspaceProfileManager;
