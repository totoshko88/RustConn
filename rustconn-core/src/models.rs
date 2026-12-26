//! Core data models for `RustConn`
//!
//! This module defines the primary data structures used throughout `RustConn`,
//! including connections, groups, credentials, snippets, templates, and history.

mod connection;
mod credentials;
mod custom_property;
mod dynamic_folder;
mod environment;
mod group;
mod highlight;
mod history;
mod protocol;
mod smart_folder;
mod snippet;
mod template;
mod tunnel;
mod workspace;

pub use connection::{
    AutomationConfig, CommandMacro, CommandMacroError, Connection, ConnectionThemeOverride,
    NetworkMode, PasswordSource, PostpendCommand, VaultEntryRef, WindowGeometry, WindowMode,
};
pub use credentials::Credentials;
pub use custom_property::{CustomProperty, PropertyType};
pub use dynamic_folder::{
    DynamicConnectionEntry, DynamicFolderConfig, DynamicFolderResult, ProxmoxSource,
    ProxmoxSourceError,
};
pub use environment::{
    Environment, MAX_ENVIRONMENT_LABEL_CHARS, broadcast_needs_production_confirmation,
    effective_environment, effective_environment_with, effective_group_environment,
    sanitize_label as sanitize_environment_label,
};
pub use group::{ConnectionGroup, collect_descendant_group_ids};
pub use highlight::HighlightRule;
pub use history::{ConnectionHistoryEntry, ConnectionStatistics, HistorySettings};
pub use protocol::{
    AwsSsmConfig, AzureBastionConfig, AzureSshConfig, BackspaceSends, BoundaryConfig,
    CloudflareAccessConfig, DeleteSends, ElevatedCredentials, GcpIapConfig, GenericZeroTrustConfig,
    HoopDevConfig, KubernetesConfig, MAX_ELEVATED_DELAY_MS, MoshConfig, MoshPredictMode,
    OciBastionConfig, PortForward, PortForwardDirection, ProtocolConfig, ProtocolType,
    RdpAudioMode, RdpClientMode, RdpClipboardDirection, RdpConfig, RdpDisplayMode, RdpGateway,
    RdpKeyboardHook, RdpPerformanceMode, RdpSecurityLayer, RdpServerOs, Resolution, ScaleOverride,
    SerialBaudRate, SerialConfig, SerialDataBits, SerialFlowControl, SerialParity, SerialStopBits,
    SharedFolder, SpiceConfig, SpiceImageCompression, SshAuthMethod, SshConfig, SshKeySource,
    TailscaleSshConfig, TeleportConfig, TelnetConfig, VncClientMode, VncConfig, VncDesktopSize,
    VncPerformanceMode, WebBrowserMode, WebConfig, WinRmConfig, ZeroTrustConfig, ZeroTrustProvider,
    ZeroTrustProviderConfig, build_remote_app_freerdp_args, freerdp_monitor_args,
    parse_monitor_ids,
};
pub use smart_folder::SmartFolder;
pub use snippet::{ScriptDelivery, Snippet, SnippetSort, SnippetTarget, SnippetVariable};
pub use template::{ConnectionTemplate, TemplateError, group_templates_by_protocol};
pub use tunnel::{StandaloneTunnel, TunnelStatus};
pub use workspace::{WorkspaceEntry, WorkspaceProfile, WorkspaceSplitLayout};
