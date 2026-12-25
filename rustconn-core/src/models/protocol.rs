//! Protocol configuration types for SSH, RDP, and VNC connections.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Protocol type identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProtocolType {
    /// SSH protocol
    Ssh,
    /// RDP protocol
    Rdp,
    /// VNC protocol
    Vnc,
    /// SPICE protocol
    Spice,
    /// Telnet protocol
    Telnet,
    /// Zero Trust connection (cloud-based secure access)
    ZeroTrust,
    /// Serial console protocol
    Serial,
    /// SFTP file transfer protocol (SSH-based)
    Sftp,
    /// Kubernetes pod shell (kubectl exec)
    Kubernetes,
    /// MOSH protocol (mobile shell)
    Mosh,
    /// Web bookmark (opens URL in default browser)
    Web,
    /// Windows Remote Management shell (external `evil-winrm` client)
    WinRm,
}

impl ProtocolType {
    /// Returns the protocol identifier as a lowercase string
    ///
    /// This matches the protocol IDs used in the protocol registry.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Rdp => "rdp",
            Self::Vnc => "vnc",
            Self::Spice => "spice",
            Self::Telnet => "telnet",
            Self::ZeroTrust => "zerotrust",
            Self::Serial => "serial",
            Self::Sftp => "sftp",
            Self::Kubernetes => "kubernetes",
            Self::Mosh => "mosh",
            Self::Web => "web",
            Self::WinRm => "winrm",
        }
    }

    /// Returns the default port for this protocol type
    #[must_use]
    pub const fn default_port(&self) -> u16 {
        match self {
            Self::Ssh => 22,
            Self::Rdp => 3389,
            Self::Vnc | Self::Spice => 5900,
            Self::Telnet => 23,
            Self::ZeroTrust | Self::Serial => 0,
            Self::Sftp => 22,
            Self::Kubernetes => 0,
            Self::Mosh => 22,
            Self::Web => 443,
            Self::WinRm => 5985,
        }
    }
}

impl std::fmt::Display for ProtocolType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ssh => write!(f, "SSH"),
            Self::Rdp => write!(f, "RDP"),
            Self::Vnc => write!(f, "VNC"),
            Self::Spice => write!(f, "SPICE"),
            Self::Telnet => write!(f, "Telnet"),
            Self::ZeroTrust => write!(f, "Zero Trust"),
            Self::Serial => write!(f, "Serial"),
            Self::Sftp => write!(f, "SFTP"),
            Self::Kubernetes => write!(f, "Kubernetes"),
            Self::Mosh => write!(f, "MOSH"),
            Self::Web => write!(f, "Web"),
            Self::WinRm => write!(f, "WinRM"),
        }
    }
}

/// Protocol-specific configuration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ProtocolConfig {
    /// SSH protocol configuration
    Ssh(SshConfig),
    /// RDP protocol configuration
    Rdp(RdpConfig),
    /// VNC protocol configuration
    Vnc(VncConfig),
    /// SPICE protocol configuration
    Spice(SpiceConfig),
    /// Telnet protocol configuration
    Telnet(TelnetConfig),
    /// Zero Trust connection configuration
    ZeroTrust(ZeroTrustConfig),
    /// Serial console protocol configuration
    Serial(SerialConfig),
    /// SFTP file transfer configuration (reuses SSH config)
    Sftp(SshConfig),
    /// Kubernetes pod shell configuration
    Kubernetes(KubernetesConfig),
    /// MOSH protocol configuration
    Mosh(MoshConfig),
    /// Web bookmark configuration (opens URL in default browser)
    Web(WebConfig),
    /// WinRM shell configuration
    WinRm(WinRmConfig),
}

impl ProtocolConfig {
    /// Returns the protocol type for this configuration
    #[must_use]
    pub const fn protocol_type(&self) -> ProtocolType {
        match self {
            Self::Ssh(_) => ProtocolType::Ssh,
            Self::Rdp(_) => ProtocolType::Rdp,
            Self::Vnc(_) => ProtocolType::Vnc,
            Self::Spice(_) => ProtocolType::Spice,
            Self::Telnet(_) => ProtocolType::Telnet,
            Self::ZeroTrust(_) => ProtocolType::ZeroTrust,
            Self::Serial(_) => ProtocolType::Serial,
            Self::Sftp(_) => ProtocolType::Sftp,
            Self::Kubernetes(_) => ProtocolType::Kubernetes,
            Self::Mosh(_) => ProtocolType::Mosh,
            Self::Web(_) => ProtocolType::Web,
            Self::WinRm(_) => ProtocolType::WinRm,
        }
    }

    /// Returns what Backspace and Delete send for this protocol.
    ///
    /// The one place the per-connection erase choice is derived from a stored
    /// configuration, so the terminal notebook, the SSH launcher and the MOSH
    /// launcher cannot drift apart on it (issue
    /// [#271](https://github.com/totoshko88/RustConn/issues/271)).
    ///
    /// Protocols with no VTE session of their own return the defaults rather
    /// than nothing, so a caller re-applying the modes always has a value to
    /// install. SFTP is deliberately among them: it shares [`SshConfig`] and so
    /// carries the two fields, but its session is a file-manager tab that never
    /// applies them, which is why the connection editor hides the choice when
    /// SFTP is selected.
    #[must_use]
    pub const fn erase_modes(&self) -> (BackspaceSends, DeleteSends) {
        match self {
            Self::Ssh(cfg) => (cfg.backspace_sends, cfg.delete_sends),
            Self::Telnet(cfg) => (cfg.backspace_sends, cfg.delete_sends),
            Self::Mosh(cfg) => (cfg.backspace_sends, cfg.delete_sends),
            Self::Serial(cfg) => (cfg.backspace_sends, cfg.delete_sends),
            _ => (BackspaceSends::Automatic, DeleteSends::Automatic),
        }
    }
}

/// What the Backspace key sends in a terminal session
///
/// Not protocol-specific: the remote side decides which byte erases the
/// character to the left, and it disagrees with the local default on both
/// Telnet hosts and SSH ones — network appliances and older Unix systems
/// commonly expect `^H` where a Linux host expects `^?`
/// (issue [#271](https://github.com/totoshko88/RustConn/issues/271)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackspaceSends {
    /// Automatic (use terminal default)
    #[default]
    Automatic,
    /// Send Backspace (^H, 0x08)
    Backspace,
    /// Send Delete (^?, 0x7F)
    Delete,
}

impl BackspaceSends {
    /// Returns all available options
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Automatic, Self::Backspace, Self::Delete]
    }

    /// Returns the display name for this option
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic (^?)",
            Self::Backspace => "Backspace (^H)",
            Self::Delete => "Delete (^?)",
        }
    }

    /// Returns the index of this option in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Automatic => 0,
            Self::Backspace => 1,
            Self::Delete => 2,
        }
    }

    /// Creates an option from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Backspace,
            2 => Self::Delete,
            _ => Self::Automatic,
        }
    }
}

/// What the Delete key sends in a terminal session
///
/// Shares [`BackspaceSends`]' reason for existing, but stays a separate type so
/// the two keys cannot be configured with each other's value by accident:
/// `Automatic` means the VT220 sequence here and DEL there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeleteSends {
    /// Automatic (use terminal default)
    #[default]
    Automatic,
    /// Send Backspace (^H, 0x08)
    Backspace,
    /// Send Delete (^?, 0x7F)
    Delete,
}

impl DeleteSends {
    /// Returns all available options
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Automatic, Self::Backspace, Self::Delete]
    }

    /// Returns the display name for this option
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic (\\e[3~)",
            Self::Backspace => "Backspace (^H)",
            Self::Delete => "Delete (^?)",
        }
    }

    /// Returns the index of this option in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Automatic => 0,
            Self::Backspace => 1,
            Self::Delete => 2,
        }
    }

    /// Creates an option from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Backspace,
            2 => Self::Delete,
            _ => Self::Automatic,
        }
    }
}

/// Telnet protocol configuration
///
/// Configuration for Telnet connections including keyboard behavior.
/// Telnet sessions are spawned via VTE terminal using an external `telnet` client.
///
/// The backspace/delete key settings address a common issue where these keys
/// are inverted on some remote systems. Users can configure what each key sends
/// to match the remote system's expectations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelnetConfig {
    /// Custom command-line arguments for the telnet client
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
    /// What the Backspace key sends
    #[serde(default)]
    pub backspace_sends: BackspaceSends,
    /// What the Delete key sends
    #[serde(default)]
    pub delete_sends: DeleteSends,
}

/// WinRM protocol configuration
///
/// Sessions run the external `evil-winrm` client in a VTE terminal. The password
/// is never part of its command line, see [`crate::protocol::WinRmProtocol`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinRmConfig {
    /// Connect over HTTPS, usually port 5986, instead of HTTP on 5985
    #[serde(default)]
    pub use_ssl: bool,
    /// Custom command-line arguments for the client
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
    /// SSH connection to reach the host through, by an SSH tunnel
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<uuid::Uuid>,
    /// Accept a self-signed or mismatched HTTPS certificate when running scripts.
    /// Interactive sessions do not verify it at all: `evil-winrm` has no option
    /// to do so.
    #[serde(default)]
    pub accept_invalid_certs: bool,
}

/// MOSH prediction mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoshPredictMode {
    /// Adaptive prediction (default)
    #[default]
    Adaptive,
    /// Always predict
    Always,
    /// Never predict
    Never,
}

/// MOSH protocol configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoshConfig {
    /// SSH port for the initial handshake
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_port: Option<u16>,
    /// UDP port range for MOSH (e.g., "60000:60010")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_range: Option<String>,
    /// Path to the mosh-server binary on the remote host
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_binary: Option<String>,
    /// Prediction mode
    #[serde(default)]
    pub predict_mode: MoshPredictMode,
    /// Custom command-line arguments for the mosh client
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
    /// What the Backspace key sends to this host.
    ///
    /// MOSH runs in the same VTE widget as SSH and Telnet, so the hosts that
    /// expect `^H` (`0x08`) where the default sends DEL (`0x7f`) expect it over
    /// MOSH too, and cannot be reconfigured from their end (issue
    /// [#271](https://github.com/totoshko88/RustConn/issues/271)).
    ///
    /// `Automatic` is the pre-existing behaviour, so stored connections keep
    /// working unchanged.
    #[serde(default)]
    pub backspace_sends: BackspaceSends,
    /// What the Delete key sends to this host.
    ///
    /// Counterpart to [`MoshConfig::backspace_sends`]: `Automatic` sends the
    /// VT220 sequence `\e[3~`, while hosts that treat Delete as an erase key
    /// need `^H` or `^?` named explicitly.
    #[serde(default)]
    pub delete_sends: DeleteSends,
}

/// Serial port baud rate
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SerialBaudRate {
    /// 9600 baud
    B9600,
    /// 19200 baud
    B19200,
    /// 38400 baud
    B38400,
    /// 57600 baud
    B57600,
    /// 115200 baud (default)
    #[default]
    B115200,
    /// 230400 baud
    B230400,
    /// 460800 baud
    B460800,
    /// 921600 baud
    B921600,
}

impl SerialBaudRate {
    /// Returns all available baud rates
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::B9600,
            Self::B19200,
            Self::B38400,
            Self::B57600,
            Self::B115200,
            Self::B230400,
            Self::B460800,
            Self::B921600,
        ]
    }

    /// Returns the display name for this baud rate
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::B9600 => "9600",
            Self::B19200 => "19200",
            Self::B38400 => "38400",
            Self::B57600 => "57600",
            Self::B115200 => "115200",
            Self::B230400 => "230400",
            Self::B460800 => "460800",
            Self::B921600 => "921600",
        }
    }

    /// Returns the index of this baud rate in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::B9600 => 0,
            Self::B19200 => 1,
            Self::B38400 => 2,
            Self::B57600 => 3,
            Self::B115200 => 4,
            Self::B230400 => 5,
            Self::B460800 => 6,
            Self::B921600 => 7,
        }
    }

    /// Creates a baud rate from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            0 => Self::B9600,
            1 => Self::B19200,
            2 => Self::B38400,
            3 => Self::B57600,
            5 => Self::B230400,
            6 => Self::B460800,
            7 => Self::B921600,
            _ => Self::B115200,
        }
    }

    /// Returns the numeric baud rate value
    #[must_use]
    pub const fn value(self) -> u32 {
        match self {
            Self::B9600 => 9600,
            Self::B19200 => 19_200,
            Self::B38400 => 38_400,
            Self::B57600 => 57_600,
            Self::B115200 => 115_200,
            Self::B230400 => 230_400,
            Self::B460800 => 460_800,
            Self::B921600 => 921_600,
        }
    }
}

/// Serial port data bits
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SerialDataBits {
    /// 5 data bits
    Five,
    /// 6 data bits
    Six,
    /// 7 data bits
    Seven,
    /// 8 data bits (default)
    #[default]
    Eight,
}

impl SerialDataBits {
    /// Returns all available data bit options
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Five, Self::Six, Self::Seven, Self::Eight]
    }

    /// Returns the display name for this option
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Five => "5",
            Self::Six => "6",
            Self::Seven => "7",
            Self::Eight => "8",
        }
    }

    /// Returns the index of this option in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Five => 0,
            Self::Six => 1,
            Self::Seven => 2,
            Self::Eight => 3,
        }
    }

    /// Creates an option from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            0 => Self::Five,
            1 => Self::Six,
            2 => Self::Seven,
            _ => Self::Eight,
        }
    }

    /// Returns the numeric data bits value
    #[must_use]
    pub const fn value(self) -> u8 {
        match self {
            Self::Five => 5,
            Self::Six => 6,
            Self::Seven => 7,
            Self::Eight => 8,
        }
    }
}

/// Serial port stop bits
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SerialStopBits {
    /// 1 stop bit (default)
    #[default]
    One,
    /// 2 stop bits
    Two,
}

impl SerialStopBits {
    /// Returns all available stop bit options
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::One, Self::Two]
    }

    /// Returns the display name for this option
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::One => "1",
            Self::Two => "2",
        }
    }

    /// Returns the index of this option in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::One => 0,
            Self::Two => 1,
        }
    }

    /// Creates an option from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Two,
            _ => Self::One,
        }
    }
}

/// Serial port parity
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SerialParity {
    /// No parity (default)
    #[default]
    None,
    /// Odd parity
    Odd,
    /// Even parity
    Even,
}

impl SerialParity {
    /// Returns all available parity options
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::None, Self::Odd, Self::Even]
    }

    /// Returns the display name for this option
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Odd => "Odd",
            Self::Even => "Even",
        }
    }

    /// Returns the index of this option in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Odd => 1,
            Self::Even => 2,
        }
    }

    /// Creates an option from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Odd,
            2 => Self::Even,
            _ => Self::None,
        }
    }
}

/// Serial port flow control
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SerialFlowControl {
    /// No flow control (default)
    #[default]
    None,
    /// Hardware flow control (RTS/CTS)
    Hardware,
    /// Software flow control (XON/XOFF)
    Software,
}

impl SerialFlowControl {
    /// Returns all available flow control options
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::None, Self::Hardware, Self::Software]
    }

    /// Returns the display name for this option
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Hardware => "Hardware (RTS/CTS)",
            Self::Software => "Software (XON/XOFF)",
        }
    }

    /// Returns the index of this option in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Hardware => 1,
            Self::Software => 2,
        }
    }

    /// Creates an option from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Hardware,
            2 => Self::Software,
            _ => Self::None,
        }
    }
}

/// Serial console protocol configuration
///
/// Configuration for serial port connections. Serial sessions are
/// spawned via VTE terminal using an external serial client
/// (`picocom`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialConfig {
    /// Serial device path (e.g., /dev/ttyUSB0, /dev/ttyACM0)
    pub device: String,
    /// Baud rate
    #[serde(default)]
    pub baud_rate: SerialBaudRate,
    /// Data bits
    #[serde(default)]
    pub data_bits: SerialDataBits,
    /// Stop bits
    #[serde(default)]
    pub stop_bits: SerialStopBits,
    /// Parity
    #[serde(default)]
    pub parity: SerialParity,
    /// Flow control
    #[serde(default)]
    pub flow_control: SerialFlowControl,
    /// Custom command-line arguments for the serial client
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
    /// What the Backspace key sends to the device.
    ///
    /// The console draws into the same VTE widget as SSH and Telnet, and the
    /// devices people reach over a serial line (switches, routers, embedded
    /// boards) are the ones that most often expect `^H` (`0x08`) where the
    /// default sends DEL (`0x7f`) and that cannot be reconfigured from their end
    /// (issue [#464](https://github.com/totoshko88/RustConn/issues/464), after
    /// [#271](https://github.com/totoshko88/RustConn/issues/271)).
    ///
    /// `Automatic` is the pre-existing behaviour, so stored connections keep
    /// working unchanged.
    #[serde(default)]
    pub backspace_sends: BackspaceSends,
    /// What the Delete key sends to the device.
    ///
    /// Counterpart to [`SerialConfig::backspace_sends`]: `Automatic` sends the
    /// VT220 sequence `\e[3~`, while a device that treats Delete as an erase key
    /// needs `^H` or `^?` named explicitly.
    #[serde(default)]
    pub delete_sends: DeleteSends,
}

/// Direction of an SSH port forward
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PortForwardDirection {
    /// Local port forwarding (`-L`): binds a local port and forwards traffic
    /// through the SSH tunnel to a remote destination
    #[default]
    Local,
    /// Remote port forwarding (`-R`): binds a port on the remote host and
    /// forwards traffic back through the tunnel to a local destination
    Remote,
    /// Dynamic port forwarding (`-D`): opens a local SOCKS proxy that routes
    /// traffic through the SSH tunnel
    Dynamic,
}

impl std::fmt::Display for PortForwardDirection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local => write!(f, "Local (-L)"),
            Self::Remote => write!(f, "Remote (-R)"),
            Self::Dynamic => write!(f, "Dynamic (-D)"),
        }
    }
}

/// A single SSH port forwarding rule
///
/// Supports local (`-L`), remote (`-R`), and dynamic (`-D`) forwarding.
/// For dynamic forwarding only `local_port` is used (SOCKS proxy).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortForward {
    /// Forwarding direction
    #[serde(default)]
    pub direction: PortForwardDirection,
    /// Local port to bind
    pub local_port: u16,
    /// Remote host to forward to (unused for dynamic)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remote_host: String,
    /// Remote port to forward to (unused for dynamic)
    #[serde(default)]
    pub remote_port: u16,
}

impl PortForward {
    /// Builds the SSH command-line argument for this port forward rule
    ///
    /// The local port is deliberately passed without a bind address: a forward
    /// the user wrote follows OpenSSH's `GatewayPorts` (default `no`, so loopback),
    /// exactly like a hand-typed `ssh -L/-D`. Only the forwards RustConn creates
    /// for itself (jump-host tunnels, the browser SOCKS proxy) are pinned to
    /// `127.0.0.1`.
    #[must_use]
    pub fn to_ssh_arg(&self) -> Vec<String> {
        // An IPv6 address needs brackets to be told from the ports around it.
        let host = crate::remote_editor::bracket_host(&self.remote_host);
        match self.direction {
            PortForwardDirection::Local => {
                vec![
                    "-L".to_string(),
                    format!("{}:{}:{}", self.local_port, host, self.remote_port),
                ]
            }
            PortForwardDirection::Remote => {
                vec![
                    "-R".to_string(),
                    format!("{}:{}:{}", self.local_port, host, self.remote_port),
                ]
            }
            PortForwardDirection::Dynamic => {
                vec!["-D".to_string(), self.local_port.to_string()]
            }
        }
    }

    /// Returns a human-readable summary of this forwarding rule
    #[must_use]
    pub fn display_summary(&self) -> String {
        match self.direction {
            PortForwardDirection::Local => {
                format!(
                    "L {} → {}:{}",
                    self.local_port, self.remote_host, self.remote_port
                )
            }
            PortForwardDirection::Remote => {
                format!(
                    "R {} → {}:{}",
                    self.local_port, self.remote_host, self.remote_port
                )
            }
            PortForwardDirection::Dynamic if self.local_port == 0 => "D auto (SOCKS)".to_string(),
            PortForwardDirection::Dynamic => {
                format!("D {} (SOCKS)", self.local_port)
            }
        }
    }

    /// Returns `true` for a dynamic SOCKS forward whose local port is to be
    /// chosen automatically at connection time.
    ///
    /// A `Dynamic` forward with `local_port == 0` is the sentinel for "pick a
    /// free port": zero is never a bindable listening port, so it cannot
    /// collide with a real request. The chosen port is exposed to the session
    /// as `${SOCKS5_PORT}`.
    #[must_use]
    pub const fn is_random_dynamic(&self) -> bool {
        matches!(self.direction, PortForwardDirection::Dynamic) && self.local_port == 0
    }
}

/// SSH authentication method
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SshAuthMethod {
    /// Password authentication
    #[default]
    Password,
    /// Public key authentication
    PublicKey,
    /// Keyboard-interactive authentication
    KeyboardInteractive,
    /// SSH agent authentication
    Agent,
    /// FIDO2/Security Key authentication (sk-ssh-ed25519, sk-ecdsa)
    SecurityKey,
}

/// Elevated/privilege escalation credentials for automatic sudo password injection.
///
/// When enabled, the connection's password is sent automatically once a
/// privilege-escalation prompt (sudo, su, doas, a Cisco-style `enable`) appears
/// on the active prompt line. The mechanism is the ordinary expect engine:
/// [`crate::automation::elevated_credentials_rules`] turns this configuration
/// into [`crate::automation::ExpectRule`]s whose response is the `${password}`
/// placeholder, so the credential is resolved and scrubbed on exactly the same
/// path a hand-written rule takes.
///
/// # Security
///
/// Injection answers whatever matches, so the patterns decide what the password
/// can be handed to. Two properties keep that bounded:
///
/// 1. **The defaults are anchored** with `^` and `$`. That is not cosmetic: the
///    unanchored `\w+'s password:` matches inside OpenSSH's own
///    `user@host's password:`, and an unanchored `Password:` matches it too, so
///    either one would type the elevated password at the *login* prompt — and
///    behind a jump host that prompt can be the bastion's, which is the leak the
///    issue #191 guard exists to prevent.
/// 2. **Only the active prompt line is matched**, because these rules are not
///    one-shot; a stale sudo prompt left higher up the screen cannot re-trigger
///    them.
///
/// A custom pattern gives up the first property. Anchor it.
///
/// Remaining exposure, unchanged by any of the above: a program on the remote
/// host can print something that looks like a sudo prompt and be answered.
/// Prefer `sudoers` `NOPASSWD` for trusted commands, and enable this only on
/// hosts you trust.
///
/// # A distinct elevated password
///
/// There is deliberately no second credential slot here. A sudo password that
/// differs from the login password goes in a connection-local secret variable
/// (issue #317) referenced from a hand-written expect rule — that route already
/// stores, resolves and scrubs a second secret, where a new field on this struct
/// would need the same work repeated in every keyring backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedCredentials {
    /// Enable automatic sudo password injection.
    #[serde(default)]
    pub enabled: bool,

    /// Custom prompts to detect (regex patterns).
    /// When empty, uses the default patterns: sudo, su, doas and enable prompts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_prompts: Vec<String>,

    /// Delay before sending the password, in milliseconds.
    ///
    /// Network equipment often prints its prompt before it is ready to read the
    /// answer, and swallows a reply that arrives too early. `0` sends
    /// immediately.
    ///
    /// Read through [`ElevatedCredentials::effective_delay_ms`] rather than
    /// directly: the field is whatever was stored, which for a hand-edited or
    /// imported config can be far past what the UI allows.
    #[serde(default = "default_sudo_delay")]
    pub delay_ms: u32,
}

/// The longest delay that may be configured before sending a credential, in ms.
///
/// The same ceiling the SSH options dialog offers, enforced here as well because
/// the dialog is not the only way a value arrives: a shared or hand-edited config
/// deserializes straight into this struct. The ceiling is a security property, not
/// a UI nicety — the delayed send is what makes a prompt able to disappear before
/// the response lands, so a five-minute delay would be a five-minute window in
/// which the password can be typed into whatever took the prompt's place.
pub const MAX_ELEVATED_DELAY_MS: u32 = 5_000;

/// Enough for a local `sudo` to finish switching the tty to no-echo, short
/// enough not to be felt. Network gear usually needs several hundred ms more.
const fn default_sudo_delay() -> u32 {
    100
}

impl Default for ElevatedCredentials {
    fn default() -> Self {
        Self {
            enabled: false,
            custom_prompts: Vec::new(),
            delay_ms: default_sudo_delay(),
        }
    }
}

/// The word for "password" in the languages whose `sudo` and `su` prompts RustConn
/// answers, as a regex alternation (used inside a case-insensitive group).
///
/// A closed list on purpose: the elevated-credentials rules type a stored password
/// at whatever line matches, so a pattern that accepted any text after `[sudo]`
/// would hand the password to a program printing `[sudo] enter the API key:`.
const PASSWORD_WORDS: &str =
    "password|mot de passe|passwort|contraseña|senha|wachtwoord|пароль|hasło|heslo";

/// The word for "password" in PAM's `Password: ` prompt in further languages
/// sudo-rs is translated into (ro, bg, ka, zh_CN), accepted after a `[sudo…]`
/// or `[su: …]` tag only.
// ponytail: kept out of the bare su pattern, which has no tag to show what is
// asking, so each word added there widens which program's bare prompt gets the
// elevated password; zh_CN util-linux su (`密码： `) needs a custom prompt.
// Merge into PASSWORD_WORDS, and accept U+FF1A there, if the bare form should
// answer them too.
const TAGGED_ONLY_PASSWORD_WORDS: &str = "parola|парола|პაროლი|密码";

/// A sudo-rs prompt: the tag `tag` (a regex) in brackets, then the word for
/// "password" and a colon, `:` or the full-width U+FF1A.
fn tagged_prompt_pattern(tag: &str) -> String {
    format!(
        r"^\[{tag}\] (?i:{PASSWORD_WORDS}|{TAGGED_ONLY_PASSWORD_WORDS})\b[^:]*[:\x{{FF1A}}]\s*$"
    )
}

impl ElevatedCredentials {
    /// The pattern for a `sudo` password prompt in any of those languages.
    ///
    /// The `[sudo]` tag is never translated; the words after it are
    /// (`[sudo] Mot de passe de user :`, `[sudo] Passwort für user:`). It must start
    /// with the word for "password", and may carry a space before the colon.
    ///
    /// sudo-rs, the default `sudo` from Ubuntu 25.10, writes a context in the
    /// tag: `[sudo: authenticate] Password: `. The context is translated
    /// (`[sudo: authentifizieren]`, `[sudo: 验证]`), so it may be letters of any
    /// script and spaces; the same word is required after the tag. Chinese PAM
    /// ends the prompt with the full-width colon U+FF1A (`密码： `), which is
    /// accepted in place of `:`.
    pub(crate) fn sudo_prompt_pattern() -> String {
        tagged_prompt_pattern(r"sudo(?:: [\p{L} ]+)?")
    }

    /// The pattern for the password prompt of sudo-rs's `su`, which writes it
    /// the way sudo-rs's `sudo` does: `[su: authenticate] Password: `, the
    /// context translated (`[su: 验证] 密码： `). The context is required, as
    /// no `su` prints a bare `[su]` tag.
    fn su_rs_prompt_pattern() -> String {
        tagged_prompt_pattern(r"su: [\p{L} ]+")
    }
    /// Returns the default privilege-escalation prompt patterns.
    ///
    /// Every pattern is anchored to the whole line. See the type's security
    /// notes for why: the unanchored forms also match OpenSSH's login prompt.
    #[must_use]
    pub fn default_prompts() -> Vec<String> {
        vec![
            Self::sudo_prompt_pattern(),
            // su on most systems, and `sudo -S` with a bare prompt. Anchored, so
            // `user@host's password:` does not match. French typography puts a
            // space before the colon, hence `\s*:`.
            format!(r"^(?i:{PASSWORD_WORDS})\s*:\s*$"),
            // su from sudo-rs prints `[su: authenticate] Password: `.
            Self::su_rs_prompt_pattern(),
            // doas prints `doas (user@host) password:`.
            r"^doas \([^)]+\) password:\s*$".to_string(),
            // Cisco-style enable prompt on network equipment.
            r"^[Ee]nable [Pp]assword:\s*$".to_string(),
        ]
    }

    /// Returns the prompts to use, falling back to defaults if custom is empty.
    #[must_use]
    pub fn effective_prompts(&self) -> Vec<String> {
        if self.custom_prompts.is_empty() {
            Self::default_prompts()
        } else {
            self.custom_prompts.clone()
        }
    }

    /// Returns the delay to actually use, clamped to [`MAX_ELEVATED_DELAY_MS`].
    ///
    /// Clamped rather than rejected: a config with an out-of-range delay is still
    /// a usable config, and refusing to build the rule at all would turn a value
    /// nobody may have typed on purpose into silently missing sudo injection.
    #[must_use]
    pub const fn effective_delay_ms(&self) -> u32 {
        if MAX_ELEVATED_DELAY_MS < self.delay_ms {
            MAX_ELEVATED_DELAY_MS
        } else {
            self.delay_ms
        }
    }
}

/// SSH protocol configuration
// Allow 6 bools - these are distinct SSH connection options that map directly to CLI flags
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConfig {
    /// Authentication method
    #[serde(default)]
    pub auth_method: SshAuthMethod,
    /// Path to SSH private key file
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_path: Option<PathBuf>,
    /// Key source (file, agent, or default)
    #[serde(default, skip_serializing_if = "is_default_key_source")]
    pub key_source: SshKeySource,
    /// Agent key fingerprint (when using agent key source)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_key_fingerprint: Option<String>,
    /// Use only the specified identity file (prevents "Too many authentication failures")
    /// When enabled, adds `-o IdentitiesOnly=yes` to the SSH command
    #[serde(default)]
    pub identities_only: bool,
    /// `ProxyJump` configuration (host or user@host)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
    /// Enable SSH `ControlMaster` for connection multiplexing
    #[serde(default)]
    pub use_control_master: bool,
    /// Enable SSH agent forwarding (`-A` flag)
    /// Allows the remote host to use local SSH agent for authentication
    #[serde(default)]
    pub agent_forwarding: bool,
    /// Enable X11 forwarding (`-X` flag)
    /// Allows running graphical applications on the remote host
    #[serde(default)]
    pub x11_forwarding: bool,
    /// Enable compression (`-C` flag)
    /// Compresses all data for faster transfer over slow connections
    #[serde(default)]
    pub compression: bool,
    /// Custom SSH options (key-value pairs)
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub custom_options: HashMap<String, String>,
    /// Command to execute on connection
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup_command: Option<String>,
    /// ID of another connection to use as a Jump Host
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<uuid::Uuid>,
    /// Port forwarding rules (local, remote, dynamic)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub port_forwards: Vec<PortForward>,
    /// Enable Wayland application forwarding via `waypipe`
    /// Wraps the SSH command with `waypipe ssh` for Wayland display forwarding
    #[serde(default)]
    pub waypipe: bool,
    /// Custom SSH agent socket path override for this connection.
    /// When set, overrides both the global setting and auto-detected socket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_agent_socket: Option<String>,
    /// Custom `ProxyCommand` for connections that require a proxy (e.g., Tor `.onion` hosts).
    /// When set, SSH uses this command instead of a direct TCP connection.
    /// Example: `ncat --proxy 127.0.0.1:9050 --proxy-type socks5 %h %p`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_command: Option<String>,
    /// Path to a PKCS#11 provider library for hardware-token authentication
    /// (YubiKey/PIV/smart cards). Maps to `-o PKCS11Provider=<path>`.
    /// Example: `/usr/lib64/libykcs11.so.2`.
    ///
    /// Works alongside any auth method — the provider offers the token's keys.
    /// Empty/`None` means no token. The literal `none` disables an inherited
    /// provider (OpenSSH 8.1+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pkcs11_provider: Option<String>,
    /// SSH keep-alive interval in seconds (`ServerAliveInterval`).
    /// Sends a keep-alive packet every N seconds to prevent idle disconnects.
    /// `None` means "use the built-in default" — `build_command_args` fills in
    /// 15 s so a dead peer is noticed promptly, unless the user set the option
    /// in `custom_options`.
    ///
    /// To defer to `ServerAliveInterval` from `~/.ssh/config` instead, add
    /// `ServerAliveInterval` to `custom_options` with an **empty value**: a `-o`
    /// on the command line always beats the config file, so suppressing the
    /// option entirely is the only way to let the file's value apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_alive_interval: Option<u32>,
    /// Maximum number of keep-alive messages without a response (`ServerAliveCountMax`).
    /// Connection is terminated after this many unanswered keep-alive packets.
    /// `None` means "use the built-in default" — `build_command_args` fills in 3,
    /// unless the user set the option in `custom_options`. An empty
    /// `custom_options` entry defers to `~/.ssh/config`, as for
    /// [`Self::keep_alive_interval`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_alive_count_max: Option<u32>,
    /// Enable verbose/debug output for SSH connections (`-v` flag).
    /// Useful for diagnosing connection issues (e.g., reset by remote device).
    #[serde(default)]
    pub verbose: bool,
    /// Enable Multipath TCP via `mptcpize run` wrapper.
    /// Uses multiple network paths for seamless mobility and bandwidth aggregation.
    /// Requires `mptcpize` (mptcpd) and kernel MPTCP support (Linux 5.6+).
    /// Falls back to regular TCP transparently when unavailable.
    #[serde(default)]
    pub mptcp: bool,
    /// Initial remote directory for the SFTP file-browser URI.
    ///
    /// The GVFS sftp backend mounts at the server root `/`, so a bare
    /// `sftp://host` URI opens `/` — inaccessible on shared hosting (issue
    /// #212). When set, this absolute path is appended to the URI so the file
    /// manager opens where the user has access. When empty, the login home
    /// directory is resolved automatically (best-effort `ssh … pwd`), falling
    /// back to the server root. Only affects the file-manager path; `ssh`, the
    /// `sftp` CLI and `mc` already start in `$HOME`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_path: Option<String>,
    /// What the Backspace key sends to this host.
    ///
    /// Backspace normally sends DEL (`0x7f`), which is what a Linux host's
    /// `stty erase` agrees with. Network appliances and older Unix systems
    /// often expect `^H` (`0x08`) instead and echo `^?` or beep rather than
    /// erasing, with no way to fix it from the remote end (issue
    /// [#271](https://github.com/totoshko88/RustConn/issues/271)). Telnet
    /// sessions have had this switch since the same problem appeared there.
    ///
    /// `Automatic` is the pre-existing behaviour, so stored connections keep
    /// working unchanged.
    #[serde(default)]
    pub backspace_sends: BackspaceSends,
    /// What the Delete key sends to this host.
    ///
    /// Counterpart to [`SshConfig::backspace_sends`]: `Automatic` sends the
    /// VT220 sequence `\e[3~`, while hosts that treat Delete as an erase key
    /// need `^H` or `^?` named explicitly.
    #[serde(default)]
    pub delete_sends: DeleteSends,

    /// Elevated/privilege escalation credentials for automatic SUDO injection.
    /// When enabled and a SUDO/su/doas prompt is detected, the password is
    /// automatically sent to the terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevated: Option<ElevatedCredentials>,
}

fn default_true() -> bool {
    true
}

/// Default zoom level: 100%.
fn default_zoom() -> f64 {
    1.0
}

const fn default_jiggler_interval() -> u32 {
    60
}

const fn default_autotype_delay() -> u32 {
    20
}

impl SshConfig {
    /// Builds SSH command arguments based on the configuration
    ///
    /// Returns a vector of command-line arguments to pass to the SSH command.
    /// This includes options like `-o IdentitiesOnly=yes` when enabled.
    ///
    /// # Key Selection Behavior
    ///
    /// - **File auth method**: When `key_source` is `SshKeySource::File`, adds `-i <path>`
    ///   and `-o IdentitiesOnly=yes` to prevent SSH from trying other keys (avoiding
    ///   "Too many authentication failures" errors).
    /// - **Agent auth method**: When `key_source` is `SshKeySource::Agent`, uses the key
    ///   comment (which often contains the key file path) to specify the identity file.
    ///   SSH will match this to the corresponding key in the agent.
    /// - **Legacy behavior**: If `identities_only` is explicitly set to true, it will
    ///   still be honored for backward compatibility.
    #[must_use]
    pub fn build_command_args(&self) -> Vec<String> {
        /// Default `ServerAliveInterval` in seconds — a probe every 15 s.
        const DEFAULT_SERVER_ALIVE_INTERVAL: u32 = 15;
        /// Default `ServerAliveCountMax` — give up after 3 unanswered probes,
        /// so a dead peer is noticed in ~45 s.
        const DEFAULT_SERVER_ALIVE_COUNT_MAX: u32 = 3;
        /// Default `ConnectTimeout` in seconds for the initial TCP/banner phase.
        ///
        /// `ServerAliveInterval`/`CountMax` above only bound a stall *after* the
        /// connection is up; they do nothing while ssh is still opening the
        /// socket or waiting for the SSH banner. Without a `ConnectTimeout` a
        /// session to a dead host — or, for a jump-host connection whose port
        /// check is skipped, a dead bastion or target — waits on the OS TCP
        /// timeout, which can be minutes, and the tab just sits on "Connecting…".
        /// Fifteen seconds is generous for a reachable host on a slow link and
        /// short enough that a dead one fails while the user is still watching,
        /// after which the terminal shows "Connection timed out" and the session
        /// is treated as failed rather than established.
        const DEFAULT_CONNECT_TIMEOUT: u32 = 15;

        let mut args = Vec::new();

        // Add verbose flag for debugging connection issues
        if self.verbose {
            args.push("-v".to_string());
        }

        // Determine if we should add IdentitiesOnly based on key source
        // File auth method should always use IdentitiesOnly to prevent "Too many auth failures"
        // Agent auth method with a valid key path should also use IdentitiesOnly
        let should_use_identities_only =
            self.identities_only || matches!(self.key_source, SshKeySource::File { .. });

        // Add identity file if specified via key_source (preferred) or key_path (legacy)
        match &self.key_source {
            SshKeySource::File { path } if !path.as_os_str().is_empty() => {
                args.push("-i".to_string());
                args.push(path.display().to_string());
            }
            SshKeySource::Agent { .. } => {
                // When using SSH agent authentication, do NOT pass -i <path> even if the
                // comment contains a file path. Passing -i causes SSH to first attempt
                // file-based auth (triggering an agent confirmation in Bitwarden/KeeAgent),
                // then fall back to agent auth (triggering a second confirmation).
                // Without -i, the agent offers keys naturally with a single prompt.
                // See: https://github.com/totoshko88/RustConn/issues/125
            }
            SshKeySource::Default | SshKeySource::File { .. } | SshKeySource::Inherit => {
                // Default or File with empty path - check legacy key_path field
                if let Some(ref key_path) = self.key_path
                    && !key_path.as_os_str().is_empty()
                {
                    args.push("-i".to_string());
                    args.push(key_path.display().to_string());
                }
            }
        }

        // Add IdentitiesOnly option if needed (after -i flag for proper ordering)
        // This prevents SSH from trying other keys when a specific key file is selected
        if should_use_identities_only {
            args.push("-o".to_string());
            args.push("IdentitiesOnly=yes".to_string());
        }

        // Add proxy jump if specified (skip when ProxyCommand is set — it takes precedence)
        if self.proxy_command.is_none()
            && let Some(ref proxy) = self.proxy_jump
        {
            args.push("-J".to_string());
            args.push(proxy.clone());
        }

        // Add ProxyCommand if specified (e.g., for Tor .onion hosts)
        if let Some(ref proxy_cmd) = self.proxy_command {
            args.push("-o".to_string());
            args.push(format!("ProxyCommand={proxy_cmd}"));
        }

        // Add PKCS#11 provider for hardware-token auth (YubiKey/PIV/smart cards).
        // The provider offers the token's keys independently of auth_method; no
        // -i and no IdentitiesOnly are forced (PKCS11Provider is its own
        // configured identity source, so its keys are offered regardless).
        if let Some(provider) = self.pkcs11_provider.as_deref()
            && !provider.trim().is_empty()
        {
            args.push("-o".to_string());
            args.push(format!("PKCS11Provider={}", provider.trim()));
        }

        // Add control master options if enabled
        if self.use_control_master {
            args.push("-o".to_string());
            args.push("ControlMaster=auto".to_string());
            args.push("-o".to_string());
            // ponytail: 60s persist — short enough to recover after network
            // changes (#217), long enough for monitoring multiplex; make it a
            // setting if a user needs a longer or shorter idle window.
            args.push("ControlPersist=60".to_string());
        }

        // Add agent forwarding if enabled
        if self.agent_forwarding {
            args.push("-A".to_string());
        }

        // Add X11 forwarding if enabled
        if self.x11_forwarding {
            args.push("-X".to_string());
        }

        // Add compression if enabled
        if self.compression {
            args.push("-C".to_string());
        }

        // MPTCP (Multipath TCP) for SSH is handled at the command-launch level
        // by prefixing with `mptcpize run` — not via an SSH option.
        // See: protocol/ssh.rs build_command(), terminal/mod.rs spawn_ssh(),
        // and tunnel_manager.rs start_tunnel().

        // Add keep-alive options if configured
        // Keep-alive options. `ServerAliveInterval` sends a probe every N
        // seconds; `ServerAliveCountMax` drops the connection after that many
        // unanswered probes. The pair lets a dead peer be noticed in about
        // `interval × count` seconds — with the defaults below, ~45 s — which is
        // what lets auto-reconnect fire promptly after a network change (#217).
        //
        // These defaults are applied here, in the shared argument builder, so
        // that every SSH command RustConn constructs carries them: the GUI
        // terminal, the CLI, and the standalone tunnels alike. They used to be
        // injected only in the GUI terminal, which left CLI sessions and tunnels
        // without keep-alive despite the User Guide stating the defaults apply to
        // "all SSH sessions". A value set on the connection (`keep_alive_*`) or in
        // `custom_options` still wins — the default only fills the gap when
        // neither is present. (The defaults are declared at the top of this
        // function to satisfy `clippy::items_after_statements`.)

        let user_set_interval = self
            .custom_options
            .keys()
            .any(|k| k.eq_ignore_ascii_case("ServerAliveInterval"));
        if !user_set_interval {
            let interval = self
                .keep_alive_interval
                .unwrap_or(DEFAULT_SERVER_ALIVE_INTERVAL);
            args.push("-o".to_string());
            args.push(format!("ServerAliveInterval={interval}"));
        }

        let user_set_count = self
            .custom_options
            .keys()
            .any(|k| k.eq_ignore_ascii_case("ServerAliveCountMax"));
        if !user_set_count {
            let count = self
                .keep_alive_count_max
                .unwrap_or(DEFAULT_SERVER_ALIVE_COUNT_MAX);
            args.push("-o".to_string());
            args.push(format!("ServerAliveCountMax={count}"));
        }

        // Bound the initial connect so a dead host fails fast instead of hanging
        // the tab on "Connecting…" (see DEFAULT_CONNECT_TIMEOUT). A value in
        // custom_options wins and suppresses this default, matching how the
        // keep-alive defaults above defer to the user.
        let user_set_connect_timeout = self
            .custom_options
            .keys()
            .any(|k| k.eq_ignore_ascii_case("ConnectTimeout"));
        if !user_set_connect_timeout {
            args.push("-o".to_string());
            args.push(format!("ConnectTimeout={DEFAULT_CONNECT_TIMEOUT}"));
        }

        // Add custom options (filter out dangerous directives)
        self.push_custom_options(&mut args);

        // Add port forwarding rules
        for pf in &self.port_forwards {
            args.extend(pf.to_ssh_arg());
        }

        args
    }

    /// Appends the user's Custom Options as `-o KEY=VALUE` pairs.
    ///
    /// Two kinds of entry are dropped rather than emitted. Directives that can
    /// execute an arbitrary command (`ProxyCommand`, `LocalCommand`,
    /// `PermitLocalCommand`, `RemoteCommand`, `Match`) are refused here — the
    /// dedicated ProxyJump/ProxyCommand field is the only supported route for
    /// that.
    ///
    /// An entry with an **empty value** is also dropped, which is what lets a
    /// value from the user's own `~/.ssh/config` stand. A `-o` on the command
    /// line always overrides the config file, so an option RustConn supplies a
    /// default for — `ServerAliveInterval`, `ServerAliveCountMax` — cannot
    /// otherwise be deferred to it: naming it in `custom_options` suppresses the
    /// built-in default (that check keys on presence, not value) and this skip
    /// suppresses the option itself, so nothing reaches the command line. It has
    /// to be dropped in any case: `-o Name=` is a syntax error to OpenSSH, so
    /// emitting it turned a blank field into a connection that refuses to start.
    fn push_custom_options(&self, args: &mut Vec<String>) {
        for (key, value) in &self.custom_options {
            let key_lower = key.to_lowercase();
            if matches!(
                key_lower.as_str(),
                "proxycommand" | "localcommand" | "permitlocalcommand" | "remotecommand" | "match"
            ) {
                tracing::warn!(
                    option = %key,
                    "Skipping dangerous SSH custom option"
                );
                continue;
            }
            if value.is_empty() {
                tracing::debug!(
                    option = %key,
                    "Custom SSH option left empty; deferring it to ssh_config"
                );
                continue;
            }
            args.push("-o".to_string());
            args.push(format!("{key}={value}"));
        }
    }

    /// Returns `true` if any port forward is a random dynamic SOCKS forward
    /// (a `Dynamic` rule with `local_port == 0`).
    #[must_use]
    pub fn has_random_socks_forward(&self) -> bool {
        self.port_forwards
            .iter()
            .any(PortForward::is_random_dynamic)
    }

    /// Assigns a concrete local port to every random dynamic SOCKS forward,
    /// returning the first port assigned (the value for `${SOCKS5_PORT}`).
    ///
    /// A `Dynamic` forward stored with `local_port == 0` means "pick a free
    /// port at connection time" (see [`PortForward::is_random_dynamic`]). The
    /// port itself is chosen by `pick`, which the caller supplies — typically
    /// [`crate::ssh_tunnel::find_free_port`] — so this stays deterministic and
    /// testable without opening a socket. Forwards with an explicit port and
    /// non-dynamic forwards are left untouched.
    ///
    /// Returns `None` when there is no random dynamic forward, or when `pick`
    /// yields no port (so the caller can fall back or report the failure).
    ///
    /// # Errors
    ///
    /// Propagates whatever error type `pick` returns on the first failure; the
    /// config is then left with any ports already assigned before the failure.
    pub fn assign_random_socks_ports<E>(
        &mut self,
        mut pick: impl FnMut() -> Result<u16, E>,
    ) -> Result<Option<u16>, E> {
        let mut first_assigned = None;
        for pf in &mut self.port_forwards {
            if pf.is_random_dynamic() {
                let port = pick()?;
                pf.local_port = port;
                if first_assigned.is_none() {
                    first_assigned = Some(port);
                }
            }
        }
        Ok(first_assigned)
    }

    /// Returns the effective SOCKS proxy port, if a dynamic forward is
    /// configured with a concrete (already-assigned) port.
    ///
    /// Returns `None` when no dynamic forward exists or its port is still the
    /// `0` "pick at connection time" sentinel.
    #[must_use]
    pub fn socks_proxy_port(&self) -> Option<u16> {
        self.port_forwards
            .iter()
            .find(|pf| matches!(pf.direction, PortForwardDirection::Dynamic) && pf.local_port != 0)
            .map(|pf| pf.local_port)
    }

    /// Checks if this SSH config uses File authentication method
    ///
    /// Returns true if `key_source` is `SshKeySource::File` with a non-empty path.
    #[must_use]
    pub fn uses_file_auth(&self) -> bool {
        matches!(&self.key_source, SshKeySource::File { path } if !path.as_os_str().is_empty())
    }

    /// Checks if this SSH config uses Agent authentication method
    ///
    /// Returns true if `key_source` is `SshKeySource::Agent`.
    #[must_use]
    pub const fn uses_agent_auth(&self) -> bool {
        matches!(&self.key_source, SshKeySource::Agent { .. })
    }
}

/// Key source for SSH connections
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum SshKeySource {
    /// Key from file path
    File {
        /// Path to the key file
        path: PathBuf,
    },
    /// Key from SSH agent (identified by fingerprint)
    Agent {
        /// Key fingerprint for identification
        fingerprint: String,
        /// Key comment for display
        comment: String,
    },
    /// No specific key (use default SSH behavior)
    #[default]
    Default,
    /// Inherit SSH key from parent group chain
    Inherit,
}

/// Helper function for serde to skip serializing default key source
const fn is_default_key_source(source: &SshKeySource) -> bool {
    matches!(source, SshKeySource::Default)
}

/// Screen resolution
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
}

impl Resolution {
    /// Creates a new resolution
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Parses a `WIDTHxHEIGHT` resolution such as `2560x1440`.
    ///
    /// The separator may be `x` or `X`. Returns `None` for anything that is not
    /// two positive integers, so a caller can report the bad value rather than
    /// silently substituting a default.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (width, height) = text
            .trim()
            .split_once(['x', 'X'])
            .map(|(width, height)| (width.trim(), height.trim()))?;
        let width: u32 = width.parse().ok()?;
        let height: u32 = height.parse().ok()?;
        (width > 0 && height > 0).then_some(Self::new(width, height))
    }
}

/// RDP gateway configuration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpGateway {
    /// Gateway hostname
    pub hostname: String,
    /// Gateway port (default: 443)
    #[serde(default = "default_gateway_port")]
    pub port: u16,
    /// Gateway username (if different from connection username)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// A shared folder for RDP connections
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFolder {
    /// Local directory path to share
    pub local_path: PathBuf,
    /// Share name visible in the remote session
    pub share_name: String,
}

const fn default_gateway_port() -> u16 {
    443
}

/// RDP performance mode for quality/speed tradeoff
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RdpPerformanceMode {
    /// Best quality - RemoteFX codec, lossless compression, all visual effects
    #[default]
    Quality,
    /// Balanced - RemoteFX codec, adaptive compression, font smoothing
    Balanced,
    /// Best speed - Legacy bitmap, maximum compression, no visual effects
    Speed,
}

impl RdpPerformanceMode {
    /// Returns all available performance modes
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Quality, Self::Balanced, Self::Speed]
    }

    /// Returns the display name for this mode
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Quality => "Quality (RemoteFX)",
            Self::Balanced => "Balanced (Adaptive)",
            Self::Speed => "Speed (Legacy)",
        }
    }

    /// Returns the index of this mode in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Quality => 0,
            Self::Balanced => 1,
            Self::Speed => 2,
        }
    }

    /// Creates a mode from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            0 => Self::Quality,
            2 => Self::Speed,
            _ => Self::Balanced,
        }
    }

    /// Returns the recommended color depth for this mode
    #[must_use]
    pub const fn color_depth(self) -> u8 {
        match self {
            Self::Quality => 32,
            Self::Balanced => 24,
            Self::Speed => 16,
        }
    }
}

/// RDP client mode selection
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RdpClientMode {
    /// Use embedded RDP viewer (default) with dynamic resolution
    #[default]
    Embedded,
    /// Use external RDP client (xfreerdp)
    External,
}

impl RdpClientMode {
    /// Returns all available RDP client modes
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Embedded, Self::External]
    }

    /// Returns the display name for this mode
    #[must_use]
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::Embedded => "Embedded",
            Self::External => "External RDP client",
        }
    }

    /// Returns the index of this mode in the `all()` array
    #[must_use]
    pub const fn index(&self) -> u32 {
        match self {
            Self::Embedded => 0,
            Self::External => 1,
        }
    }

    /// Creates a mode from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::External,
            _ => Self::Embedded,
        }
    }
}

/// How the external RDP client sizes its window.
///
/// Read only by the external FreeRDP client. The embedded viewer has no use for
/// it: it is drawn into a widget whose size it already knows and renegotiates
/// over MS-RDPEDISP on every resize, so there is no monitor for it to size
/// against.
///
/// [`Self::FitScreen`] is the default because the previous behaviour — a fixed
/// resolution taken from a spin button the connection editor hides in embedded
/// mode — produced a `1920x1080` window on every display, including 4K ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RdpDisplayMode {
    /// Cover the monitor, keeping the window decorations (`/size:100%`).
    #[default]
    FitScreen,
    /// Take over the monitor completely (`/f`).
    Fullscreen,
    /// Use the resolution stored in [`RdpConfig::resolution`] (`/w:` + `/h:`).
    Custom,
    /// Span every connected monitor (`/multimon`).
    AllMonitors,
}

impl RdpDisplayMode {
    /// Returns all available display modes, in dropdown order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::FitScreen,
            Self::Fullscreen,
            Self::Custom,
            Self::AllMonitors,
        ]
    }

    /// Returns the untranslated display name for this mode.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::FitScreen => "Fit to screen",
            Self::Fullscreen => "Fullscreen",
            Self::Custom => "Custom resolution",
            Self::AllMonitors => "All monitors",
        }
    }

    /// Returns the dropdown index for this mode.
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::FitScreen => 0,
            Self::Fullscreen => 1,
            Self::Custom => 2,
            Self::AllMonitors => 3,
        }
    }

    /// Creates a mode from a dropdown index.
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Fullscreen,
            2 => Self::Custom,
            3 => Self::AllMonitors,
            _ => Self::FitScreen,
        }
    }

    /// Parses the `rustconn-cli` spelling of a display mode.
    ///
    /// Returns `None` for an unknown name so the caller can report it. The CLI's
    /// `value_parser` already restricts the input, which makes `None` a
    /// programming mismatch between the two lists rather than user error.
    #[must_use]
    pub fn from_cli_name(name: &str) -> Option<Self> {
        match name {
            "fit" => Some(Self::FitScreen),
            "fullscreen" => Some(Self::Fullscreen),
            "custom" => Some(Self::Custom),
            "multimon" => Some(Self::AllMonitors),
            _ => None,
        }
    }

    /// Returns the `rustconn-cli` spelling of this mode.
    #[must_use]
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::FitScreen => "fit",
            Self::Fullscreen => "fullscreen",
            Self::Custom => "custom",
            Self::AllMonitors => "multimon",
        }
    }

    /// Whether this mode sizes the session from a stored resolution.
    ///
    /// The connection editor uses this to decide whether the resolution row is
    /// worth showing, and the config builder to decide whether to store one.
    #[must_use]
    pub const fn uses_stored_resolution(self) -> bool {
        matches!(self, Self::Custom)
    }

    /// Returns the FreeRDP arguments that size the session for this mode.
    ///
    /// `resolution` is only read for [`Self::Custom`]; a `Custom` mode with no
    /// stored resolution falls back to filling the screen rather than letting
    /// FreeRDP apply its own `1024x768` default, which no display has.
    #[must_use]
    pub fn freerdp_args(self, resolution: Option<&Resolution>) -> Vec<String> {
        match self {
            // `/size:<p>%` with no `w`/`h` suffix applies the percentage to both
            // dimensions, so this is "as large as the monitor" (FreeRDP #5171).
            Self::FitScreen => vec!["/size:100%".to_string()],
            Self::Fullscreen => vec!["/f".to_string()],
            Self::Custom => resolution.map_or_else(
                || vec!["/size:100%".to_string()],
                |res| vec![format!("/w:{}", res.width), format!("/h:{}", res.height)],
            ),
            Self::AllMonitors => vec!["/multimon".to_string()],
        }
    }
}

/// Returns the FreeRDP arguments that pick which monitors the session uses.
///
/// An empty list adds nothing, so FreeRDP keeps its default (the current
/// monitor) and [`RdpDisplayMode::AllMonitors`] still means every monitor. A
/// non-empty list wins over `AllMonitors`. FreeRDP reads `/monitors:` only in
/// fullscreen or multi-monitor mode (`xfreerdp /?`), so `/multimon` is added
/// unless the mode already emits it or the session is `/f` on a single monitor.
#[must_use]
pub fn freerdp_monitor_args(mode: RdpDisplayMode, ids: &[u32]) -> Vec<String> {
    if ids.is_empty() {
        return Vec::new();
    }
    let list = ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let mut args = vec![format!("/monitors:{list}")];
    let single_fullscreen = ids.len() == 1 && mode == RdpDisplayMode::Fullscreen;
    if !single_fullscreen && mode != RdpDisplayMode::AllMonitors {
        args.push("/multimon".to_string());
    }
    args
}

/// Parses a comma-separated list of FreeRDP monitor ids (`0,2`).
///
/// Blank input is an empty list. Duplicates are dropped, order is kept.
///
/// # Errors
///
/// Returns the offending token when it is not a non-negative number.
pub fn parse_monitor_ids(text: &str) -> Result<Vec<u32>, String> {
    let mut ids = Vec::new();
    for token in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let id = token.parse::<u32>().map_err(|_| token.to_string())?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Smallest desktop scale factor MS-RDPEDISP accepts, and FreeRDP's own default.
const FREERDP_MIN_SCALE_PERCENT: u16 = 100;

/// Largest desktop scale factor MS-RDPEDISP accepts.
const FREERDP_MAX_SCALE_PERCENT: u16 = 500;

/// The only three device scale factors MS-RDPEDISP accepts.
///
/// A desktop scale factor is discarded outright when the device scale factor is
/// not one of these, which is why [`ScaleOverride::freerdp_scale_args`] always
/// emits the pair.
const FREERDP_DEVICE_SCALE_STEPS: [u16; 3] = [100, 140, 180];

/// Returns the accepted device scale factor closest to `percent`.
fn nearest_freerdp_device_scale(percent: u16) -> u16 {
    FREERDP_DEVICE_SCALE_STEPS
        .into_iter()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(FREERDP_MIN_SCALE_PERCENT)
}

/// Display scale override for embedded protocol viewers.
///
/// Controls the scale factor used to convert CSS pixels to device pixels
/// when negotiating resolution with the remote server. `Auto` uses the
/// system-reported scale factor; explicit values override it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScaleOverride {
    /// Request the widget's logical resolution and upscale locally (default,
    /// bandwidth-saving)
    #[default]
    Auto,
    /// Follow the display's HiDPI scale factor for a full-resolution
    /// ("retina") remote desktop that adapts across monitors
    Native,
    /// 1.25× scale
    Scale125,
    /// 1.5× scale
    Scale150,
    /// 2× scale
    Scale200,
    /// 3× scale
    Scale300,
    /// 4× scale
    Scale400,
}

impl ScaleOverride {
    /// Returns all available scale override options
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Auto,
            Self::Native,
            Self::Scale125,
            Self::Scale150,
            Self::Scale200,
            Self::Scale300,
            Self::Scale400,
        ]
    }

    /// Returns the display name for this scale override
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto (system)",
            Self::Native => "Native (full HiDPI)",
            Self::Scale125 => "125%",
            Self::Scale150 => "150%",
            Self::Scale200 => "200%",
            Self::Scale300 => "300%",
            Self::Scale400 => "400%",
        }
    }

    /// Returns the dropdown index for this scale override
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Auto => 0,
            Self::Native => 1,
            Self::Scale125 => 2,
            Self::Scale150 => 3,
            Self::Scale200 => 4,
            Self::Scale300 => 5,
            Self::Scale400 => 6,
        }
    }

    /// Creates a scale override from a dropdown index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Native,
            2 => Self::Scale125,
            3 => Self::Scale150,
            4 => Self::Scale200,
            5 => Self::Scale300,
            6 => Self::Scale400,
            _ => Self::Auto,
        }
    }

    /// Returns the resolution multiplier applied to the logical (CSS) size,
    /// using the live display `system_scale` (compositor scale factor) for
    /// [`Self::Native`].
    ///
    /// `Auto` returns `1.0`: the remote desktop is requested at the widget's
    /// logical resolution, minimising network traffic. On fractional-scaling
    /// displays (125%, 150%) this means the compositor applies bilinear upscale
    /// — slightly softer text but much faster over WAN. For pixel-perfect
    /// sharpness on fractional displays, use `Native`.
    ///
    /// `Native` returns the real compositor scale (including fractional values
    /// like 1.25), so the RDP framebuffer matches device pixels exactly —
    /// the compositor renders 1:1 with no interpolation. Costs more bandwidth
    /// (≈56% more pixels at 125%) but eliminates blur.
    ///
    /// The explicit steps (125%–400%) request a fixed multiplier regardless of
    /// the display.
    #[must_use]
    pub fn resolved_scale(self, system_scale: f64) -> f64 {
        match self {
            Self::Auto => 1.0,
            Self::Native => system_scale.max(1.0),
            Self::Scale125 => 1.25,
            Self::Scale150 => 1.5,
            Self::Scale200 => 2.0,
            Self::Scale300 => 3.0,
            Self::Scale400 => 4.0,
        }
    }

    /// Returns the FreeRDP DPI arguments for this scale override.
    ///
    /// `system_scale_percent` is the live compositor scale as a percentage (for
    /// example `200` on a 2× display) and is only read for [`Self::Native`].
    ///
    /// Emits `/scale-desktop:` — the desktop scale factor sent to the server,
    /// which MS-RDPEDISP accepts between
    /// [`FREERDP_MIN_SCALE_PERCENT`] and [`FREERDP_MAX_SCALE_PERCENT`] — paired
    /// with the nearest accepted `/scale-device:`. The pair is deliberate: a
    /// desktop scale factor is ignored when the device scale factor is not one
    /// of [`FREERDP_DEVICE_SCALE_STEPS`], so the desktop value alone changes
    /// nothing.
    ///
    /// [`Self::Auto`] returns an empty vector, matching FreeRDP's own 100%
    /// default: the session is requested at the window's own size with no DPI
    /// override, which is what "Auto" means for the embedded viewer too.
    #[must_use]
    pub fn freerdp_scale_args(self, system_scale_percent: u16) -> Vec<String> {
        let requested = match self {
            Self::Auto => return Vec::new(),
            Self::Native => system_scale_percent,
            Self::Scale125 => 125,
            Self::Scale150 => 150,
            Self::Scale200 => 200,
            Self::Scale300 => 300,
            Self::Scale400 => 400,
        };
        let desktop = requested.clamp(FREERDP_MIN_SCALE_PERCENT, FREERDP_MAX_SCALE_PERCENT);
        // A 100% desktop scale factor is FreeRDP's default; saying it explicitly
        // adds an argument that changes nothing. This is the `Native` case on a
        // display that is not scaled at all.
        if desktop == FREERDP_MIN_SCALE_PERCENT {
            return Vec::new();
        }
        vec![
            format!("/scale-desktop:{desktop}"),
            format!("/scale-device:{}", nearest_freerdp_device_scale(desktop)),
        ]
    }
}

/// RDP security layer selection for FreeRDP connections.
///
/// Controls which security protocol is used during the RDP handshake.
/// Legacy servers (Windows Server 2012 / Windows 7) may require `Rdp` or `Tls`
/// instead of the default `Negotiate`.
///
/// **Note:** `Rdp` and `Tls` modes are incompatible with IronRDP (which requires
/// TLS 1.2+ via `rustls`). When these modes are selected, the connection
/// automatically falls back to external FreeRDP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RdpSecurityLayer {
    /// Server negotiates the best available method (default)
    #[default]
    Negotiate,
    /// RDP Security Layer only (legacy, no TLS — for very old servers)
    Rdp,
    /// TLS encryption without NLA
    Tls,
    /// Network Level Authentication (CredSSP over TLS)
    Nla,
}

impl RdpSecurityLayer {
    /// Returns all available security layers
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Negotiate, Self::Rdp, Self::Tls, Self::Nla]
    }

    /// Returns the display name for this security layer
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Negotiate => "Negotiate (Auto)",
            Self::Rdp => "RDP (Legacy)",
            Self::Tls => "TLS",
            Self::Nla => "NLA",
        }
    }

    /// Returns the index of this layer in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Negotiate => 0,
            Self::Rdp => 1,
            Self::Tls => 2,
            Self::Nla => 3,
        }
    }

    /// Creates a security layer from a dropdown index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Rdp,
            2 => Self::Tls,
            3 => Self::Nla,
            _ => Self::Negotiate,
        }
    }

    /// Returns the FreeRDP `/sec:` argument for this security layer.
    ///
    /// `Negotiate` returns `None` (FreeRDP default behavior).
    #[must_use]
    pub const fn freerdp_arg(self) -> Option<&'static str> {
        match self {
            Self::Negotiate => None,
            Self::Rdp => Some("/sec:rdp"),
            Self::Tls => Some("/sec:tls"),
            Self::Nla => Some("/sec:nla"),
        }
    }

    /// Whether this security layer requires FreeRDP (incompatible with IronRDP).
    ///
    /// IronRDP uses `rustls` which only supports TLS 1.2+, so `Rdp` (no TLS)
    /// cannot work. `Tls` without NLA also requires OpenSSL-level control
    /// that `rustls` doesn't provide.
    #[must_use]
    pub const fn requires_freerdp(self) -> bool {
        matches!(self, Self::Rdp | Self::Tls)
    }
}

/// What operating system the RDP server runs, for tailoring the embedded
/// viewer's toolbar.
///
/// The embedded viewer's quick-actions menu launches Windows admin consoles
/// (`compmgmt.msc`, `regedit`, …) and offers PowerShell/CMD shell launchers.
/// Against a Linux RDP server (GNOME Remote Desktop, KDE's KRdp) those are
/// meaningless — they only open a Run dialog that does not exist — so the viewer
/// hides them when the server is known to be Linux (issue #366).
///
/// RDP does not reliably report the server OS (a Linux server advertises no
/// Windows build), so this is a per-connection hint the user sets. `Auto`
/// preserves today's behaviour (the Windows tools are shown), since the vast
/// majority of RDP targets are Windows and that is the safe default for an
/// existing profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RdpServerOs {
    /// Unknown / not set: show the Windows admin tools, as RustConn always has.
    #[default]
    Auto,
    /// A Windows server: show the Windows admin tools and shell launchers.
    Windows,
    /// A Linux server (GNOME Remote Desktop, KRdp, xrdp): hide the Windows-only
    /// admin tools and PowerShell/CMD launchers; keep Copy/Paste, Ctrl+Alt+Del,
    /// Auto Type and user scripts, which work on any server.
    Linux,
}

impl RdpServerOs {
    /// Returns all variants, in dropdown order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Auto, Self::Windows, Self::Linux]
    }

    /// Returns the untranslated display name (the GUI wraps it in `i18n()`).
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Windows tools shown)",
            Self::Windows => "Windows",
            Self::Linux => "Linux (hide Windows tools)",
        }
    }

    /// Returns the dropdown index for this value.
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Auto => 0,
            Self::Windows => 1,
            Self::Linux => 2,
        }
    }

    /// Creates a value from a dropdown index.
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Windows,
            2 => Self::Linux,
            _ => Self::Auto,
        }
    }

    /// Whether the embedded viewer should show the Windows-only admin tools and
    /// shell launchers for this server. True for `Auto` and `Windows`; false for
    /// `Linux`.
    #[must_use]
    pub const fn shows_windows_tools(self) -> bool {
        matches!(self, Self::Auto | Self::Windows)
    }
}

/// Where the remote session's audio is played.
///
/// Mirrors the three RDP audio modes defined by MS-RDPBCGR and offered by
/// `mstsc`: bring the sound to the client, leave it on the remote machine's
/// own output, or disable session audio entirely. The wire representation is
/// two independent Client Info flags (`INFO_NOAUDIOPLAYBACK` and
/// `INFO_REMOTECONSOLEAUDIO`), which is why a plain bool cannot express it —
/// "not redirected" and "played on the server" are different states, and
/// neither of them is the absence of the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RdpAudioMode {
    /// Do not play session audio anywhere (`/audio-mode:2`).
    ///
    /// Default, because it matches what RustConn has always done and what the
    /// previous `audio_redirect: false` meant. Windows reports no audio device
    /// inside the session in this mode.
    #[default]
    None,
    /// Redirect the remote audio to this computer (`/sound`).
    Local,
    /// Leave the audio on the remote computer's own output
    /// (`/audio-mode:1`).
    Remote,
}

impl RdpAudioMode {
    /// Returns all available audio modes, in dropdown order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::None, Self::Local, Self::Remote]
    }

    /// Returns the untranslated display name for this mode.
    ///
    /// Callers in the GUI wrap the result in `i18n()`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::None => "Do not play",
            Self::Local => "Play on this computer",
            Self::Remote => "Play on the remote computer",
        }
    }

    /// Returns the dropdown index for this mode.
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Local => 1,
            Self::Remote => 2,
        }
    }

    /// Creates a mode from a dropdown index.
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Local,
            2 => Self::Remote,
            _ => Self::None,
        }
    }

    /// Returns the FreeRDP argument that selects this mode.
    ///
    /// Always returns an argument: leaving the mode implicit makes FreeRDP
    /// apply its own default (`AudioPlayback` and `RemoteConsoleAudio` both
    /// false, i.e. no audio at all), which is what issue #245 was about.
    /// Numeric `/audio-mode:` values are used rather than the `redirect`,
    /// `server` and `none` aliases because the aliases only exist in recent
    /// FreeRDP 3.x, while the numbers are accepted by FreeRDP 2 as well.
    #[must_use]
    pub const fn freerdp_arg(self) -> &'static str {
        match self {
            // `/sound` also selects the platform audio backend, which a bare
            // `/audio-mode:0` does not do.
            Self::Local => "/sound",
            Self::Remote => "/audio-mode:1",
            Self::None => "/audio-mode:2",
        }
    }

    /// Whether this mode requires FreeRDP instead of IronRDP.
    ///
    /// `ironrdp-connector` only exposes `enable_audio_playback`, which maps to
    /// `INFO_NOAUDIOPLAYBACK`. It never sets `INFO_REMOTECONSOLEAUDIO`, so
    /// "play on the remote computer" cannot be expressed by the embedded
    /// client and has to go through FreeRDP.
    #[must_use]
    pub const fn requires_freerdp(self) -> bool {
        matches!(self, Self::Remote)
    }

    /// Whether the remote audio stream is played by this client.
    #[must_use]
    pub const fn is_local_playback(self) -> bool {
        matches!(self, Self::Local)
    }

    /// Returns the CLI token for this mode.
    #[must_use]
    pub const fn as_cli_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }

    /// Parses a mode from its CLI token, case-insensitively.
    ///
    /// Returns `None` for anything else, so the caller can report the invalid
    /// value rather than silently picking a default.
    #[must_use]
    pub fn from_cli_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" | "off" => Some(Self::None),
            "local" | "client" => Some(Self::Local),
            "remote" | "server" => Some(Self::Remote),
            _ => None,
        }
    }
}

/// Where Windows key combinations such as Alt+Tab and Super apply while an
/// embedded RDP viewer has keyboard focus — Remote Desktop Connection's "Apply
/// Windows key combinations" (`.rdp` `keyboardhook`).
///
/// Stored as `Option<Self>` in [`RdpConfig::keyboard_hook`]: `None` follows the
/// application's "Auto-capture shortcuts in remote desktop" setting, so a
/// connection only overrides it when asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RdpKeyboardHook {
    /// The shortcuts stay with the local desktop (`keyboardhook:i:0`).
    Local,
    /// The shortcuts go to the remote session while it has focus
    /// (`keyboardhook:i:1`).
    Remote,
    /// The shortcuts go to the remote session only while its window is full
    /// screen (`keyboardhook:i:2`, Remote Desktop Connection's default).
    FullscreenOnly,
}

impl RdpKeyboardHook {
    /// Returns all values, in dropdown order after "follow the app setting".
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Local, Self::Remote, Self::FullscreenOnly]
    }

    /// Returns the untranslated display name.
    ///
    /// Callers in the GUI wrap the result in `i18n()`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Local => "On this computer",
            Self::Remote => "On the remote computer",
            Self::FullscreenOnly => "Only in full screen",
        }
    }

    /// Returns the `.rdp` `keyboardhook` value.
    #[must_use]
    pub const fn rdp_value(self) -> u32 {
        match self {
            Self::Local => 0,
            Self::Remote => 1,
            Self::FullscreenOnly => 2,
        }
    }

    /// Reads an `.rdp` `keyboardhook` value, or `None` for anything else —
    /// including `3`, which applies only to a published Remote Desktop
    /// Connection app.
    #[must_use]
    pub const fn from_rdp_value(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Local),
            1 => Some(Self::Remote),
            2 => Some(Self::FullscreenOnly),
            _ => None,
        }
    }

    /// Returns the dropdown index of `hook`, where `0` is "follow the app
    /// setting" (`None`).
    #[must_use]
    pub fn index_of(hook: Option<Self>) -> u32 {
        hook.map_or(0, |hook| hook.rdp_value() + 1)
    }

    /// The inverse of [`Self::index_of`]; an index past the end follows the
    /// app setting.
    #[must_use]
    pub fn from_index(index: u32) -> Option<Self> {
        index.checked_sub(1).and_then(Self::from_rdp_value)
    }
}

#[cfg(test)]
mod keyboard_hook_tests {
    use super::RdpKeyboardHook;

    #[test]
    fn dropdown_index_round_trips_with_follow_app_first() {
        assert_eq!(RdpKeyboardHook::index_of(None), 0);
        assert_eq!(RdpKeyboardHook::from_index(0), None);
        for (position, hook) in RdpKeyboardHook::all().iter().enumerate() {
            let index = RdpKeyboardHook::index_of(Some(*hook));
            assert_eq!(index as usize, position + 1);
            assert_eq!(RdpKeyboardHook::from_index(index), Some(*hook));
        }
        assert_eq!(RdpKeyboardHook::from_index(99), None);
    }
}

/// Which way the RDP clipboard synchronises.
///
/// Supersedes the `clipboard_enabled: bool` the same way [`RdpAudioMode`]
/// supersedes `audio_redirect`: the bool is kept for compatibility and this
/// enum is read through [`RdpConfig::effective_clipboard_direction`].
/// `Both` is the historical behaviour (`clipboard_enabled: true`); `Off` is
/// `false`. `RemoteToLocal` and `LocalToRemote` are the two one-way modes users
/// previously reached only through a hand-written `/clipboard:direction-to:`
/// custom argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RdpClipboardDirection {
    /// No clipboard channel at all. Maps to the old `clipboard_enabled: false`.
    Off,
    /// Remote → local only: paste from the remote session into the local
    /// clipboard, but never push the local clipboard to the remote.
    RemoteToLocal,
    /// Local → remote only: push the local clipboard to the remote, but never
    /// pull the remote clipboard into the local one.
    LocalToRemote,
    /// Both directions. The historical default (`clipboard_enabled: true`).
    #[default]
    Both,
}

impl RdpClipboardDirection {
    /// Returns all directions, in dropdown order (`Off` first, `Both` last).
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Off,
            Self::RemoteToLocal,
            Self::LocalToRemote,
            Self::Both,
        ]
    }

    /// Returns the untranslated display name for this direction.
    ///
    /// Callers in the GUI wrap the result in `i18n()`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::RemoteToLocal => "Remote to local only",
            Self::LocalToRemote => "Local to remote only",
            Self::Both => "Both directions",
        }
    }

    /// Returns the dropdown index for this direction.
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::RemoteToLocal => 1,
            Self::LocalToRemote => 2,
            Self::Both => 3,
        }
    }

    /// Creates a direction from a dropdown index.
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            0 => Self::Off,
            1 => Self::RemoteToLocal,
            2 => Self::LocalToRemote,
            _ => Self::Both,
        }
    }

    /// Returns the destination token for the FreeRDP 3.x
    /// `/clipboard:direction-to:` argument.
    ///
    /// `local` = toward the local machine (remote→local), `remote` = toward the
    /// remote (local→remote), `all` = both. `Off` is handled before this is
    /// called, so its `"off"` token exists only for completeness.
    #[must_use]
    pub const fn freerdp_direction_to(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::RemoteToLocal => "local",
            Self::LocalToRemote => "remote",
            Self::Both => "all",
        }
    }

    /// Whether any clipboard channel is active.
    ///
    /// Used by the embedded path to decide whether to insert the CLIPRDR
    /// channel, by the bool-only exporters, and to keep the legacy bool in sync.
    #[must_use]
    pub const fn enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Builds the FreeRDP 3.x `/clipboard:` argument for this direction.
    ///
    /// Returns `None` for `Off` — emitting *nothing* rather than
    /// `/clipboard:direction-to:off`, because the pre-0.24.2 `clipboard_enabled:
    /// false` emitted no argument at all and negotiated no channel.
    /// `direction-to:off` would still negotiate the CLIPRDR channel, a behaviour
    /// change we do not want for the disabled case.
    ///
    /// The text/data direction and the file direction follow the one UI control
    /// together (`direction-to:{to},files-to:{to}`). If a live FreeRDP rejects
    /// the composite form, drop `,files-to:{to}`; the per-direction string tests
    /// are the single source of truth and change with this together.
    #[must_use]
    pub fn freerdp_arg(self) -> Option<String> {
        if matches!(self, Self::Off) {
            return None;
        }
        let to = self.freerdp_direction_to(); // all | local | remote
        Some(format!("/clipboard:direction-to:{to},files-to:{to}"))
    }

    /// Whether the remote clipboard may flow into the local one.
    #[must_use]
    pub const fn allows_remote_to_local(self) -> bool {
        matches!(self, Self::RemoteToLocal | Self::Both)
    }

    /// Whether the local clipboard may flow to the remote.
    #[must_use]
    pub const fn allows_local_to_remote(self) -> bool {
        matches!(self, Self::LocalToRemote | Self::Both)
    }

    /// Returns the CLI token for this direction.
    #[must_use]
    pub const fn as_cli_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::RemoteToLocal => "remote-to-local",
            Self::LocalToRemote => "local-to-remote",
            Self::Both => "both",
        }
    }

    /// Parses a direction from its CLI token, case-insensitively.
    ///
    /// Accepts the aliases `all`→`Both`, `none`→`Off`, `local`→`RemoteToLocal`,
    /// `remote`→`LocalToRemote` (mirroring [`RdpAudioMode::from_cli_str`]'s
    /// tolerance). Returns `None` for anything else.
    #[must_use]
    pub fn from_cli_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "remote-to-local" | "local" => Some(Self::RemoteToLocal),
            "local-to-remote" | "remote" => Some(Self::LocalToRemote),
            "both" | "all" => Some(Self::Both),
            _ => None,
        }
    }
}

/// RDP protocol configuration
// Allow 4 bools - these are distinct RDP connection options
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpConfig {
    /// RDP client mode (embedded or external)
    #[serde(default)]
    pub client_mode: RdpClientMode,
    /// Performance mode (quality/balanced/speed)
    #[serde(default)]
    pub performance_mode: RdpPerformanceMode,
    /// Graphics pipeline mode for embedded IronRDP client.
    /// Auto (default) negotiates GFX/H.264; Legacy skips GFX entirely.
    /// Only relevant for Embedded mode. (Issue #218)
    #[serde(default)]
    pub graphics_mode: crate::rdp_client::graphics::GraphicsMode,
    /// How the external client sizes its window.
    ///
    /// Only read when the session runs in an external FreeRDP window — either
    /// because [`Self::client_mode`] says so, or because the embedded client
    /// handed the connection over. The embedded viewer sizes itself from the
    /// widget it is drawn into.
    #[serde(default)]
    pub external_display_mode: RdpDisplayMode,
    /// FreeRDP monitor ids (`/monitors:`) the external client should use.
    ///
    /// Empty means FreeRDP's own choice (the current monitor), or every monitor
    /// under [`RdpDisplayMode::AllMonitors`]. Ids are FreeRDP's, as listed by
    /// `xfreerdp /list:monitor`. Read only by the external client; absent in
    /// files written before 0.25.0, which older versions simply ignore.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub monitor_ids: Vec<u32>,
    /// Screen resolution, used when [`Self::external_display_mode`] is
    /// [`RdpDisplayMode::Custom`].
    ///
    /// `None` means "no fixed resolution was chosen". It used to be written
    /// unconditionally from a spin button the editor hides in embedded mode, so
    /// every profile carried the spin button's `1920x1080` default whether the
    /// user had ever seen the row or not — and that value then sized every
    /// external window, including on 4K displays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
    /// Color depth (8, 15, 16, 24, or 32) - overrides performance_mode if set
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_depth: Option<u8>,
    /// Enable audio redirection to this computer.
    ///
    /// Superseded by [`RdpConfig::audio_mode`], kept for compatibility: older
    /// RustConn versions and the import/export formats (Remmina, `MobaXterm`,
    /// `.rdp`) only understand this boolean. It is written on save so that
    /// downgrading does not lose the setting, and it is the fallback when
    /// `audio_mode` is absent. Read it through
    /// [`RdpConfig::effective_audio_mode`] rather than directly.
    #[serde(default)]
    pub audio_redirect: bool,
    /// Where the session audio is played. `None` means "not migrated yet" —
    /// fall back to `audio_redirect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_mode: Option<RdpAudioMode>,
    /// What OS the server runs, for tailoring the embedded viewer toolbar
    /// (issue #366). `Auto` (the default) keeps the Windows admin tools shown.
    #[serde(default)]
    pub server_os: RdpServerOs,
    /// Enable printer redirection (maps local CUPS printer into the session)
    #[serde(default)]
    pub printer_enabled: bool,
    /// RDP gateway configuration
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway: Option<RdpGateway>,
    /// Shared folders for drive redirection
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_folders: Vec<SharedFolder>,
    /// Custom command-line arguments
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
    /// Keyboard layout override (Windows KLID). None = auto-detect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_layout: Option<u32>,
    /// Explicit FreeRDP client binary for the external client. `None` (the
    /// default) auto-detects the best available client. Set it to a binary name
    /// (e.g. `sdl-freerdp3`, `xfreerdp3`, `wlfreerdp3`) to force that client;
    /// an unavailable choice falls back to auto-detection with a warning
    /// (issue #340). Only applies to the external client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freerdp_client_override: Option<String>,
    /// Display scale override for embedded mode
    #[serde(default)]
    pub scale_override: ScaleOverride,
    /// Disable Network Level Authentication
    #[serde(default)]
    pub disable_nla: bool,
    /// Connect to the console/admin session (`/admin`).
    ///
    /// Passes `/admin` to the external FreeRDP hand-off, which requests the
    /// server's console/administrative session instead of a normal RDS session.
    /// This bypasses RDS CAL licensing — useful when a licensing server is
    /// unavailable or over its limit (issue #366). External FreeRDP only; the
    /// embedded IronRDP path cannot request the admin session yet (IronRDP
    /// #1629). Off by default, and stored with a serde default so profiles
    /// written before this option load unchanged.
    #[serde(default)]
    pub admin_session: bool,
    /// Start the session observing only: the viewer gates keyboard and mouse
    /// input, the toolbar's View Only toggle starts on, and the tab carries the
    /// View Only eye. Mirrors [`VncConfig::view_only`]; the operator can still
    /// take over mid-session from the toolbar. Off by default, and stored with
    /// a serde default so profiles written before this option load unchanged.
    #[serde(default)]
    pub view_only: bool,
    /// Security layer selection (Negotiate/RDP/TLS/NLA).
    /// Legacy servers (Windows 2012/Win7) may need `Rdp` or `Tls`.
    /// `Rdp` and `Tls` force FreeRDP fallback (incompatible with IronRDP).
    #[serde(default)]
    pub security_layer: RdpSecurityLayer,
    /// TLS security level for FreeRDP (0–5). `None` = FreeRDP default.
    /// Level 0 enables compatibility with legacy servers (TLS 1.0).
    /// Only effective with FreeRDP; IronRDP uses `rustls` (TLS 1.2+ only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_security_level: Option<u8>,
    /// Skip TLS certificate verification (use `/cert:ignore` instead of `/cert:tofu`).
    /// Default: false (TOFU — trust-on-first-use, like SSH known_hosts).
    #[serde(default)]
    pub ignore_certificate: bool,
    /// Enable clipboard sharing between local and remote.
    ///
    /// Superseded by [`RdpConfig::clipboard_direction`], kept for compatibility:
    /// older RustConn versions and the on/off-only import/export formats (.rdp
    /// `redirectclipboard`, `MobaXterm`) only understand this boolean. It is
    /// written on save (via [`RdpConfig::set_clipboard_direction`]) so a
    /// downgrade keeps the on/off state, and it is the fallback when
    /// `clipboard_direction` is absent. Read it through
    /// [`RdpConfig::effective_clipboard_direction`], not directly.
    #[serde(default = "default_true")]
    pub clipboard_enabled: bool,
    /// Which way the clipboard synchronises. `None` means "not migrated yet" —
    /// fall back to `clipboard_enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard_direction: Option<RdpClipboardDirection>,
    /// Show local mouse cursor over embedded viewer (disable to avoid double cursor)
    #[serde(default = "default_true")]
    pub show_local_cursor: bool,
    /// Remove the floating session toolbar and its reveal handle from the
    /// embedded viewer (issue #260).
    ///
    /// Stated negatively so that `false` — the value `Default::default()` and a
    /// stored profile without the key both produce — keeps the toolbar. Every
    /// importer, template and wizard builds its protocol config from
    /// [`Default`], so a positive `default_true` field would have arrived
    /// switched off through all of them.
    ///
    /// Scoped to the viewer's own chrome. The split view's panel corner buttons
    /// stay put: they are the only discoverable way to close or detach a pane,
    /// and suppressing them left RDP, VNC and Web panes with no way out.
    #[serde(default)]
    pub hide_floating_toolbar: bool,
    /// Enable mouse jiggler to prevent idle disconnect
    #[serde(default)]
    pub jiggler_enabled: bool,
    /// Mouse jiggler interval in seconds (10–600, default: 60)
    #[serde(default = "default_jiggler_interval")]
    pub jiggler_interval_secs: u32,
    /// ID of an SSH connection to use as a jump host (SSH tunnel).
    /// The RDP connection is tunnelled through this SSH host via local
    /// port forwarding (`ssh -L`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<uuid::Uuid>,

    /// Inter-character delay for autotype in milliseconds.
    /// Controls how fast characters are sent when using "Type Clipboard" or
    /// "Type Text" features. Higher values needed for Citrix/slow gateways.
    /// Range: 5–200ms. Default: 20ms.
    #[serde(default = "default_autotype_delay")]
    pub autotype_delay_ms: u32,

    /// Initial delay before autotype starts in milliseconds.
    /// Gives the user time to focus the target input field on the remote desktop.
    /// Range: 0–5000ms. Default: 0ms.
    #[serde(default)]
    pub autotype_initial_delay_ms: u32,

    /// Force full reconnect on window resize instead of using Display Control Channel.
    /// Useful for legacy RDP servers that don't support MS-RDPEDISP or when the
    /// server ignores dynamic resolution changes.
    /// Default: false (use Display Control for seamless resize).
    #[serde(default)]
    pub reconnect_on_resize: bool,

    /// Request dynamic desktop resizing on the external client
    /// (`/dynamic-resolution`).
    ///
    /// Default: true — every external session asked for it before it became
    /// configurable. Turn it off for legacy servers (e.g. Windows 2008 R2) that
    /// do not support MS-RDPEDISP, which is a precondition for
    /// [`Self::smart_sizing`] (issue #341). Only applies to External mode.
    #[serde(default = "default_true")]
    pub dynamic_resolution: bool,

    /// Scale the remote framebuffer to the external window (`/smart-sizing`).
    ///
    /// Default: false. Makes a fixed-resolution session from a legacy server
    /// resizable by scaling its content, so it stays readable on a HiDPI
    /// display. Mutually exclusive with [`Self::dynamic_resolution`]; when both
    /// are set, smart-sizing wins (issue #341). Only applies to External mode.
    #[serde(default)]
    pub smart_sizing: bool,

    /// Send scripts via clipboard paste (Ctrl+V) instead of character-by-character
    /// autotype. Clipboard paste is instant regardless of script length, while
    /// autotype at 5ms/char takes ~10s for a 2000-char script.
    /// Default: true (use clipboard paste for speed).
    #[serde(default = "default_true")]
    pub script_paste_via_clipboard: bool,

    /// RemoteApp program path or alias.
    /// When set, the RDP session launches a single application instead of a full desktop.
    /// Forces FreeRDP fallback (IronRDP does not support RAIL protocol).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_app_program: Option<String>,

    /// RemoteApp command-line arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_app_args: Option<String>,

    /// RemoteApp display name (shown in taskbar/window title).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_app_name: Option<String>,

    /// Enable Multipath TCP for the embedded RDP connection.
    /// Uses multiple network paths for seamless mobility and bandwidth aggregation.
    /// Requires kernel MPTCP support (Linux 5.6+). Falls back to regular TCP.
    /// Only applies to Embedded mode; External FreeRDP handles its own sockets.
    #[serde(default)]
    pub mptcp: bool,

    /// Enable FIDO2/WebAuthn device redirection.
    /// Allows using local FIDO2 security keys for authentication in the remote session.
    /// Requires FreeRDP 3.x with `/fido` support. Only applies to External mode.
    #[serde(default)]
    pub fido2_enabled: bool,

    /// Redirect the local microphone into the session (`.rdp`
    /// `audiocapturemode`, FreeRDP `/microphone`).
    ///
    /// The embedded client carries it over the MS-RDPEAI `AUDIO_INPUT`
    /// channel, captured by the GUI; the external client gets `/microphone`.
    /// Off by default.
    #[serde(default)]
    pub microphone_enabled: bool,

    /// Redirect local smart cards into the session (`.rdp`
    /// `redirectsmartcards`, FreeRDP `/smartcard`).
    ///
    /// External FreeRDP only, like [`Self::fido2_enabled`]: the embedded
    /// IronRDP client answers no smart-card calls. Unlike the microphone it
    /// does not send the session to FreeRDP, because Remote Desktop Connection
    /// writes `redirectsmartcards:i:1` into every `.rdp` file it saves, and
    /// every imported Windows profile would otherwise leave the embedded
    /// client. That FreeRDP must be built with PC/SC and find a running
    /// `pcscd`. Off by default.
    #[serde(default)]
    pub smartcard_enabled: bool,

    /// RD Connection Broker routing value (`.rdp` `loadbalanceinfo`, FreeRDP
    /// `/load-balance-info:`), such as
    /// `tsv://MS Terminal Services Plugin.1.Sessions`.
    ///
    /// `.rdp` files published by RD Web Access carry it so the broker can place
    /// the session in the right collection. Both clients send it and follow
    /// the broker's redirection to the session host. `None` (the default)
    /// sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_balance_info: Option<String>,

    /// Reconnect by itself when the connection of an established session
    /// drops, as Remote Desktop Connection does (`.rdp` `autoreconnection
    /// enabled`).
    ///
    /// Embedded IronRDP client only: up to
    /// [`crate::rdp_client::AUTO_RECONNECT_MAX_ATTEMPTS`] attempts, spaced by
    /// [`crate::rdp_client::auto_reconnect_delay`]. A session the server ends —
    /// a logoff, or an administrator disconnecting it — is not reconnected.
    /// On by default, like the Windows client.
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,

    /// Where Windows key combinations apply while the embedded viewer has
    /// focus (`.rdp` `keyboardhook`). `None` (the default) follows the
    /// application's "Auto-capture shortcuts in remote desktop" setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_hook: Option<RdpKeyboardHook>,

    /// Authenticate NLA (CredSSP) with Kerberos instead of NTLM.
    ///
    /// Only affects the embedded IronRDP path. Required for accounts in the AD
    /// "Protected Users" group, which may not use NTLM, so an NTLM sign-in fails
    /// with `STATUS_ACCOUNT_RESTRICTION` (0xc000006e) (issue #351). Signs in with
    /// the password saved for the connection — a `kinit` ticket is not used —
    /// and needs the server's DNS name as the host and the DNS domain as the
    /// domain. There is no NTLM fallback when the KDC cannot be found or reached.
    /// Off by default.
    #[serde(default)]
    pub kerberos_enabled: bool,

    /// The editor's "KDC Address", used only when [`Self::kerberos_enabled`] is
    /// set; stored normalized (`tcp://dc.example.com:88`, or an MS-KKDCP proxy
    /// URL such as `https://gateway.example.com/KdcProxy`).
    ///
    /// `None` means the KDC is looked up: `SSPI_KDC_URL_<REALM>`, `SSPI_KDC_URL`,
    /// then the `krb5.conf` `[realms]` entry, then the realm's own DNS name. The
    /// field name predates the editor field and is kept so stored profiles load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdc_proxy_url: Option<String>,
}

/// Written out by hand rather than derived, so that it agrees with the serde
/// defaults above.
///
/// `#[derive(Default)]` does not read `#[serde(default = "…")]`, so the two
/// disagreed on five fields: `clipboard_enabled`, `show_local_cursor` and
/// `script_paste_via_clipboard` came back `false` where a stored profile without
/// the key deserialises to `true`, `jiggler_interval_secs` came back `0` instead
/// of 60, and `autotype_delay_ms` `0` instead of 20 — fast enough that autotype
/// drops characters on a Citrix or gateway session. That mattered because
/// `RdpConfig::default()` is not a corner case: every importer (Remmina,
/// RoyalTS, RDM, SecureCRT, CSV, Ásbrú, libvirt), `models::template`,
/// `sync::inventory`, the connection wizard and RDP quick-connect all build
/// their config from it. Adding `hide_floating_toolbar` (issue #260) is what
/// surfaced this: the field is negative precisely so it cannot be caught by the
/// same trap, and then the trap turned out to be worth closing.
///
/// `SpiceConfig` already did this; `default_agrees_with_serde` in
/// `default_consistency_tests` now checks all three so the next added field
/// cannot re-open the gap silently.
impl Default for RdpConfig {
    fn default() -> Self {
        Self {
            client_mode: RdpClientMode::default(),
            performance_mode: RdpPerformanceMode::default(),
            graphics_mode: crate::rdp_client::graphics::GraphicsMode::default(),
            external_display_mode: RdpDisplayMode::default(),
            monitor_ids: Vec::new(),
            resolution: None,
            color_depth: None,
            audio_redirect: false,
            audio_mode: None,
            view_only: false,
            server_os: RdpServerOs::default(),
            clipboard_direction: None,
            printer_enabled: false,
            gateway: None,
            shared_folders: Vec::new(),
            custom_args: Vec::new(),
            keyboard_layout: None,
            freerdp_client_override: None,
            scale_override: ScaleOverride::default(),
            disable_nla: false,
            admin_session: false,
            security_layer: RdpSecurityLayer::default(),
            tls_security_level: None,
            ignore_certificate: false,
            clipboard_enabled: default_true(),
            show_local_cursor: default_true(),
            hide_floating_toolbar: false,
            jiggler_enabled: false,
            jiggler_interval_secs: default_jiggler_interval(),
            jump_host_id: None,
            autotype_delay_ms: default_autotype_delay(),
            autotype_initial_delay_ms: 0,
            reconnect_on_resize: false,
            dynamic_resolution: default_true(),
            smart_sizing: false,
            script_paste_via_clipboard: default_true(),
            remote_app_program: None,
            remote_app_args: None,
            remote_app_name: None,
            mptcp: false,
            fido2_enabled: false,
            microphone_enabled: false,
            smartcard_enabled: false,
            load_balance_info: None,
            auto_reconnect: default_true(),
            keyboard_hook: None,
            kerberos_enabled: false,
            kdc_proxy_url: None,
        }
    }
}

impl RdpConfig {
    /// Returns the effective color depth based on performance mode and explicit setting
    #[must_use]
    pub fn effective_color_depth(&self) -> u8 {
        self.color_depth
            .unwrap_or_else(|| self.performance_mode.color_depth())
    }

    /// Returns where the session audio should be played.
    ///
    /// Prefers the three-state [`RdpConfig::audio_mode`] and falls back to the
    /// legacy `audio_redirect` boolean for profiles written before the mode
    /// existed: `true` becomes [`RdpAudioMode::Local`], `false` becomes
    /// [`RdpAudioMode::None`], which is what that boolean actually meant on
    /// the wire.
    #[must_use]
    pub fn effective_audio_mode(&self) -> RdpAudioMode {
        self.audio_mode.unwrap_or({
            if self.audio_redirect {
                RdpAudioMode::Local
            } else {
                RdpAudioMode::None
            }
        })
    }

    /// Sets the audio mode, keeping the legacy `audio_redirect` bool in sync.
    ///
    /// Writing both means an older RustConn reading the same profile still
    /// sees local redirection turned on or off correctly, and the Remmina /
    /// `MobaXterm` exporters keep working unchanged.
    pub const fn set_audio_mode(&mut self, mode: RdpAudioMode) {
        self.audio_mode = Some(mode);
        self.audio_redirect = mode.is_local_playback();
    }

    /// Returns which way the clipboard synchronises.
    ///
    /// Prefers the four-state [`RdpConfig::clipboard_direction`] and falls back
    /// to the legacy `clipboard_enabled` boolean for profiles written before the
    /// direction existed: `true` becomes [`RdpClipboardDirection::Both`],
    /// `false` becomes [`RdpClipboardDirection::Off`].
    #[must_use]
    pub const fn effective_clipboard_direction(&self) -> RdpClipboardDirection {
        match self.clipboard_direction {
            Some(dir) => dir,
            None if self.clipboard_enabled => RdpClipboardDirection::Both,
            None => RdpClipboardDirection::Off,
        }
    }

    /// Sets the clipboard direction, keeping the legacy `clipboard_enabled` bool
    /// in sync so an older RustConn and the bool-only exporters stay correct.
    pub const fn set_clipboard_direction(&mut self, dir: RdpClipboardDirection) {
        self.clipboard_direction = Some(dir);
        self.clipboard_enabled = dir.enabled();
    }

    /// Whether this configuration requires FreeRDP instead of IronRDP.
    ///
    /// Returns `true` when the security layer or TLS level is incompatible
    /// with IronRDP's `rustls` backend (TLS 1.2+ only), when RemoteApp
    /// is configured (IronRDP does not support RAIL protocol), when the
    /// audio mode is one IronRDP cannot signal.
    #[must_use]
    pub fn requires_freerdp_fallback(&self) -> bool {
        // RemoteApp requires RAIL protocol — not supported by IronRDP
        if self.is_remote_app() {
            return true;
        }
        // Security layer incompatible with IronRDP
        if self.security_layer.requires_freerdp() {
            return true;
        }
        // TLS security level < 2 requires OpenSSL (legacy TLS 1.0/1.1)
        if let Some(level) = self.tls_security_level
            && level < 2
        {
            return true;
        }
        // "Play on the remote computer" needs INFO_REMOTECONSOLEAUDIO, which
        // ironrdp-connector never sets (issue #245)
        self.effective_audio_mode().requires_freerdp()
    }

    /// Returns whether this is a RemoteApp session.
    #[must_use]
    pub fn is_remote_app(&self) -> bool {
        self.remote_app_program
            .as_ref()
            .is_some_and(|p| !p.is_empty())
    }

    /// Builds FreeRDP command-line arguments for RemoteApp (RAIL) mode.
    ///
    /// Returns an empty `Vec` if no RemoteApp program is configured.
    /// The returned args use FreeRDP 3.x syntax: `/app:`, `/app-cmd:`, `/app-name:`.
    /// Values containing spaces are quoted for correct FreeRDP parsing.
    #[must_use]
    pub fn remote_app_freerdp_args(&self) -> Vec<String> {
        build_remote_app_freerdp_args(
            self.remote_app_program.as_deref(),
            self.remote_app_args.as_deref(),
            self.remote_app_name.as_deref(),
        )
    }
}

/// VNC performance mode for quality/speed tradeoff
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VncPerformanceMode {
    /// Best quality - Tight encoding, no compression, max quality
    Quality,
    /// Balanced - Tight encoding, moderate compression/quality
    #[default]
    Balanced,
    /// Best speed - ZRLE encoding, max compression, low quality
    Speed,
}

impl VncPerformanceMode {
    /// Returns all available performance modes
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Quality, Self::Balanced, Self::Speed]
    }

    /// Returns the display name for this mode
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Speed => "Speed",
        }
    }

    /// Returns the index of this mode in the `all()` array
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Quality => 0,
            Self::Balanced => 1,
            Self::Speed => 2,
        }
    }

    /// Creates a mode from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            0 => Self::Quality,
            2 => Self::Speed,
            _ => Self::Balanced,
        }
    }

    /// Returns the recommended encoding for this mode
    #[must_use]
    pub const fn encoding(self) -> &'static str {
        match self {
            Self::Quality | Self::Balanced => "tight",
            Self::Speed => "zrle",
        }
    }

    /// Returns the recommended compression level (0-9) for this mode
    #[must_use]
    pub const fn compression(self) -> u8 {
        match self {
            Self::Quality => 0,
            Self::Balanced => 5,
            Self::Speed => 9,
        }
    }

    /// Returns the recommended quality level (0-9) for this mode
    #[must_use]
    pub const fn quality(self) -> u8 {
        match self {
            Self::Quality => 9,
            Self::Balanced => 5,
            Self::Speed => 1,
        }
    }
}

/// VNC client mode selection
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VncClientMode {
    /// Use embedded VNC viewer (default) with dynamic resolution
    #[default]
    Embedded,
    /// Use external VNC viewer application
    External,
}

impl VncClientMode {
    /// Returns all available VNC client modes
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Embedded, Self::External]
    }

    /// Returns the display name for this mode
    #[must_use]
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::Embedded => "Embedded",
            Self::External => "External VNC client",
        }
    }

    /// Returns the index of this mode in the `all()` array
    #[must_use]
    pub const fn index(&self) -> u32 {
        match self {
            Self::Embedded => 0,
            Self::External => 1,
        }
    }

    /// Creates a mode from an index
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::External,
            _ => Self::Embedded,
        }
    }
}

/// What an embedded VNC viewer asks the server's desktop size to be.
///
/// Only the embedded client reads it; an external viewer sizes itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VncDesktopSize {
    /// The viewer's size on connect and after every resize. Also the mode of a
    /// stored profile that has no `desktop_size` field.
    #[default]
    FitWindow,
    /// [`VncConfig::resolution`], requested once on connect.
    Fixed,
    /// Never asked: the desktop keeps the size the server gives it.
    Server,
}

impl VncDesktopSize {
    /// Returns all modes, in dropdown order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::FitWindow, Self::Fixed, Self::Server]
    }

    /// Returns the untranslated display name for this mode.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::FitWindow => "Fit to window",
            Self::Fixed => "Fixed size",
            Self::Server => "Server size",
        }
    }

    /// Returns the dropdown index for this mode.
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::FitWindow => 0,
            Self::Fixed => 1,
            Self::Server => 2,
        }
    }

    /// Creates a mode from a dropdown index.
    #[must_use]
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Fixed,
            2 => Self::Server,
            _ => Self::FitWindow,
        }
    }

    /// Parses the `rustconn-cli` spelling (`fit-window`, `fixed`, `server`).
    #[must_use]
    pub fn from_cli_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "fit-window" | "fit_window" => Some(Self::FitWindow),
            "fixed" => Some(Self::Fixed),
            "server" => Some(Self::Server),
            _ => None,
        }
    }

    /// Whether the mode reads [`VncConfig::resolution`].
    #[must_use]
    pub const fn uses_stored_resolution(self) -> bool {
        matches!(self, Self::Fixed)
    }
}

/// VNC protocol configuration
// Allow 4 bools - these are distinct VNC connection options
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VncConfig {
    /// VNC client mode (embedded or external)
    #[serde(default)]
    pub client_mode: VncClientMode,
    /// Performance mode (quality/balanced/speed)
    #[serde(default)]
    pub performance_mode: VncPerformanceMode,
    /// Preferred encoding (e.g., "tight", "zrle", "hextile") - overrides performance_mode if set
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// Compression level (0-9) - overrides performance_mode if set
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compression: Option<u8>,
    /// Quality level (0-9) - overrides performance_mode if set
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
    /// View-only mode (no input)
    #[serde(default)]
    pub view_only: bool,
    /// Scale display to fit window (for embedded mode)
    #[serde(default = "default_true")]
    pub scaling: bool,
    /// Enable clipboard sharing
    #[serde(default = "default_true")]
    pub clipboard_enabled: bool,
    /// Custom command-line arguments (for external client)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
    /// Explicit VNC viewer binary for the external client. `None` (the default)
    /// auto-detects the best available viewer. Set it to a binary name (e.g.
    /// `vncviewer`, `remmina`, `gvncviewer`) to force that viewer; an
    /// unavailable choice falls back to auto-detection with a warning
    /// (issue #340). Only applies to the external client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vnc_viewer_override: Option<String>,
    /// Display scale override for embedded mode
    #[serde(default)]
    pub scale_override: ScaleOverride,
    /// Show local mouse cursor over embedded viewer (disable to avoid double cursor)
    #[serde(default = "default_true")]
    pub show_local_cursor: bool,
    /// Remove the floating session toolbar and its reveal handle from the
    /// embedded viewer (issue #260).
    ///
    /// See [`RdpConfig::hide_floating_toolbar`] for why this reads as "hide"
    /// rather than "show".
    #[serde(default)]
    pub hide_floating_toolbar: bool,
    /// ID of an SSH connection to use as a jump host (SSH tunnel).
    /// The VNC connection is tunnelled through this SSH host via local
    /// port forwarding (`ssh -L`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<uuid::Uuid>,
    /// Accept untrusted/self-signed TLS certificates without prompting.
    /// When true, the external VNC viewer will be instructed to skip
    /// certificate verification (similar to RDP's `ignore_certificate`).
    /// Default: false (strict verification — connection fails on untrusted cert).
    #[serde(default)]
    pub accept_certificate: bool,

    /// Enable Multipath TCP for the embedded VNC connection.
    /// Uses multiple network paths for seamless mobility and bandwidth aggregation.
    /// Requires kernel MPTCP support (Linux 5.6+). Falls back to regular TCP.
    /// Only applies to Embedded mode; External viewers handle their own sockets.
    #[serde(default)]
    pub mptcp: bool,

    /// How the embedded viewer sizes the server's desktop.
    #[serde(default)]
    pub desktop_size: VncDesktopSize,
    /// The size requested under [`VncDesktopSize::Fixed`]; `None` until the user
    /// picks one, the rule [`RdpConfig::resolution`] follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

/// Written out by hand rather than derived, for the reason given on
/// [`RdpConfig`]'s `Default`: `scaling`, `clipboard_enabled` and
/// `show_local_cursor` all deserialise to `true` from a stored profile that
/// omits them, and a derived `Default` handed back `false`.
impl Default for VncConfig {
    fn default() -> Self {
        Self {
            client_mode: VncClientMode::default(),
            performance_mode: VncPerformanceMode::default(),
            encoding: None,
            compression: None,
            quality: None,
            view_only: false,
            scaling: default_true(),
            clipboard_enabled: default_true(),
            custom_args: Vec::new(),
            vnc_viewer_override: None,
            scale_override: ScaleOverride::default(),
            show_local_cursor: default_true(),
            hide_floating_toolbar: false,
            jump_host_id: None,
            accept_certificate: false,
            mptcp: false,
            desktop_size: VncDesktopSize::default(),
            resolution: None,
        }
    }
}

impl VncConfig {
    /// Returns the effective encoding based on performance mode and explicit setting
    #[must_use]
    pub fn effective_encoding(&self) -> &str {
        self.encoding
            .as_deref()
            .unwrap_or_else(|| self.performance_mode.encoding())
    }

    /// Returns the effective compression level based on performance mode and explicit setting
    #[must_use]
    pub fn effective_compression(&self) -> u8 {
        self.compression
            .unwrap_or_else(|| self.performance_mode.compression())
    }

    /// Returns the effective quality level based on performance mode and explicit setting
    #[must_use]
    pub fn effective_quality(&self) -> u8 {
        self.quality
            .unwrap_or_else(|| self.performance_mode.quality())
    }
}

/// SPICE image compression mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpiceImageCompression {
    /// Automatic compression selection
    #[default]
    Auto,
    /// No compression
    Off,
    /// GLZ compression
    Glz,
    /// LZ compression
    Lz,
    /// QUIC compression
    Quic,
}

/// SPICE protocol configuration
// Allow 4 bools - these are distinct configuration options for SPICE protocol
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpiceConfig {
    /// Enable TLS encryption
    #[serde(default)]
    pub tls_enabled: bool,
    /// CA certificate path for TLS verification
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_cert_path: Option<PathBuf>,
    /// Skip certificate verification (insecure)
    #[serde(default)]
    pub skip_cert_verify: bool,
    /// Enable USB redirection
    #[serde(default)]
    pub usb_redirection: bool,
    /// Shared folders for folder sharing
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_folders: Vec<SharedFolder>,
    /// Enable clipboard sharing
    #[serde(default = "default_true")]
    pub clipboard_enabled: bool,
    /// Preferred image compression mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_compression: Option<SpiceImageCompression>,
    /// SPICE proxy URL (e.g. `http://proxy:3128`) for Proxmox VE tunnelled connections
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// Show local mouse cursor over embedded viewer (disable to avoid double cursor)
    #[serde(default = "default_true")]
    pub show_local_cursor: bool,
    /// ID of an SSH connection to use as a jump host (SSH tunnel).
    /// The SPICE connection is tunnelled through this SSH host via local
    /// port forwarding (`ssh -L`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<uuid::Uuid>,
    /// Path to a SPICE unix socket (e.g. `/run/libvirt/qemu/vm-spice.sock`).
    /// When set, the connection uses `spice+unix://` URI instead of host:port.
    /// Mutually exclusive with host:port — jump_host_id is ignored when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_socket_path: Option<PathBuf>,
}

impl Default for SpiceConfig {
    fn default() -> Self {
        Self {
            tls_enabled: false,
            ca_cert_path: None,
            skip_cert_verify: false,
            usb_redirection: false,
            shared_folders: Vec::new(),
            clipboard_enabled: true,
            image_compression: None,
            proxy: None,
            show_local_cursor: true,
            jump_host_id: None,
            unix_socket_path: None,
        }
    }
}

/// Zero Trust provider type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ZeroTrustProvider {
    /// AWS Systems Manager Session Manager
    #[default]
    AwsSsm,
    /// Google Cloud Identity-Aware Proxy (IAP)
    GcpIap,
    /// Azure Bastion with AAD authentication
    AzureBastion,
    /// Azure SSH with AAD authentication
    AzureSsh,
    /// Oracle Cloud Infrastructure Bastion
    OciBastion,
    /// Cloudflare Access
    CloudflareAccess,
    /// Teleport
    Teleport,
    /// Tailscale SSH
    TailscaleSsh,
    /// `HashiCorp` Boundary
    Boundary,
    /// Hoop.dev zero-trust access gateway
    #[serde(rename = "hoop_dev")]
    HoopDev,
    /// Generic custom command
    Generic,
}

impl ZeroTrustProvider {
    /// Returns the display name for this provider
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::AwsSsm => "AWS Session Manager",
            Self::GcpIap => "GCP IAP Tunnel",
            Self::AzureBastion => "Azure Bastion",
            Self::AzureSsh => "Azure SSH (AAD)",
            Self::OciBastion => "OCI Bastion",
            Self::CloudflareAccess => "Cloudflare Access",
            Self::Teleport => "Teleport",
            Self::TailscaleSsh => "Tailscale SSH",
            Self::Boundary => "HashiCorp Boundary",
            Self::HoopDev => "Hoop.dev",
            Self::Generic => "Generic Command",
        }
    }

    /// Returns the GTK symbolic icon name for this provider
    ///
    /// Uses standard Adwaita icons that are guaranteed to exist in all GTK themes.
    /// Each provider has a unique icon - no duplicates with SSH or other protocols.
    ///
    /// Icons must match sidebar.rs `get_protocol_icon()` for consistency.
    #[must_use]
    pub const fn icon_name(self) -> &'static str {
        match self {
            Self::AwsSsm => "network-workgroup-symbolic", // AWS - workgroup
            Self::GcpIap => "weather-overcast-symbolic",  // GCP - cloud
            Self::AzureBastion => "weather-few-clouds-symbolic", // Azure - clouds
            Self::AzureSsh => "weather-showers-symbolic", // Azure SSH - showers
            Self::OciBastion => "drive-harddisk-symbolic", // OCI - harddisk
            Self::CloudflareAccess => "security-high-symbolic", // Cloudflare - security
            Self::Teleport => "preferences-system-symbolic", // Teleport - system/gear
            Self::TailscaleSsh => "network-vpn-symbolic", // Tailscale - VPN
            Self::Boundary => "dialog-password-symbolic", // Boundary - password/lock
            Self::HoopDev => "network-transmit-symbolic", // Hoop.dev - network transmit
            Self::Generic => "system-run-symbolic",       // Generic - run command
        }
    }

    /// Returns the CLI command name for this provider
    #[must_use]
    pub const fn cli_command(self) -> &'static str {
        match self {
            Self::AwsSsm => "aws",
            Self::GcpIap => "gcloud",
            Self::AzureBastion | Self::AzureSsh => "az",
            Self::OciBastion => "oci",
            Self::CloudflareAccess => "cloudflared",
            Self::Teleport => "tsh",
            Self::TailscaleSsh => "tailscale",
            Self::Boundary => "boundary",
            Self::HoopDev => "hoop",
            Self::Generic => "",
        }
    }

    /// Returns all available providers
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::AwsSsm,
            Self::GcpIap,
            Self::AzureBastion,
            Self::AzureSsh,
            Self::OciBastion,
            Self::CloudflareAccess,
            Self::Teleport,
            Self::TailscaleSsh,
            Self::Boundary,
            Self::HoopDev,
            Self::Generic,
        ]
    }
}

impl std::fmt::Display for ZeroTrustProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display_name())
    }
}

/// Zero Trust connection configuration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZeroTrustConfig {
    /// Zero Trust provider
    pub provider: ZeroTrustProvider,
    /// Provider-specific configuration
    #[serde(flatten)]
    pub provider_config: ZeroTrustProviderConfig,
    /// Custom command-line arguments (appended to generated command)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
}

impl Default for ZeroTrustConfig {
    fn default() -> Self {
        Self {
            provider: ZeroTrustProvider::default(),
            provider_config: ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig::default()),
            custom_args: Vec::new(),
        }
    }
}

impl ZeroTrustConfig {
    /// Validates provider-specific configuration fields.
    ///
    /// Returns `Ok(())` if the configuration is valid, or a `ProtocolError`
    /// describing which required field is missing or invalid.
    ///
    /// # Errors
    ///
    /// Returns `ProtocolError::InvalidConfig` if required fields are empty.
    #[expect(
        clippy::too_many_lines,
        reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
    )] // Single match over 10 provider variants
    pub fn validate(&self) -> crate::error::ProtocolResult<()> {
        use crate::error::ProtocolError;

        match &self.provider_config {
            ZeroTrustProviderConfig::AwsSsm(cfg) => {
                if cfg.target.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "AWS SSM target cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::GcpIap(cfg) => {
                if cfg.instance.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "GCP IAP instance cannot be empty".into(),
                    ));
                }
                if cfg.zone.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "GCP IAP zone cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::AzureBastion(cfg) => {
                if cfg.target_resource_id.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Azure Bastion target resource ID cannot be empty".into(),
                    ));
                }
                if cfg.resource_group.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Azure Bastion resource group cannot be empty".into(),
                    ));
                }
                if cfg.bastion_name.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Azure Bastion name cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::AzureSsh(cfg) => {
                if cfg.vm_name.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Azure SSH VM name cannot be empty".into(),
                    ));
                }
                if cfg.resource_group.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Azure SSH resource group cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::OciBastion(cfg) => {
                if cfg.bastion_id.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "OCI Bastion ID cannot be empty".into(),
                    ));
                }
                if cfg.target_resource_id.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "OCI target resource ID cannot be empty".into(),
                    ));
                }
                if cfg.target_private_ip.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "OCI target private IP cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::CloudflareAccess(cfg) => {
                if cfg.hostname.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Cloudflare Access hostname cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::Teleport(cfg) => {
                if cfg.host.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Teleport host cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::TailscaleSsh(cfg) => {
                if cfg.host.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Tailscale SSH host cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::Boundary(cfg) => {
                if cfg.target.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Boundary target cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::HoopDev(cfg) => {
                if cfg.connection_name.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Hoop.dev connection name cannot be empty".into(),
                    ));
                }
            }
            ZeroTrustProviderConfig::Generic(cfg) => {
                if cfg.command_template.trim().is_empty() {
                    return Err(ProtocolError::InvalidConfig(
                        "Generic ZeroTrust command template cannot be empty".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Builds the command and arguments for this Zero Trust connection
    ///
    /// Returns a tuple of (program, arguments) that can be used to spawn the process.
    /// The `username` parameter is used for providers that support it.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
    )]
    pub fn build_command(&self, username: Option<&str>) -> (String, Vec<String>) {
        let mut args = match &self.provider_config {
            ZeroTrustProviderConfig::AwsSsm(cfg) => {
                let mut a = vec![
                    "ssm".to_string(),
                    "start-session".to_string(),
                    "--target".to_string(),
                    cfg.target.clone(),
                ];
                if cfg.profile != "default" {
                    a.push("--profile".to_string());
                    a.push(cfg.profile.clone());
                }
                if let Some(ref region) = cfg.region {
                    a.push("--region".to_string());
                    a.push(region.clone());
                }
                ("aws".to_string(), a)
            }
            ZeroTrustProviderConfig::GcpIap(cfg) => {
                let mut a = vec![
                    "compute".to_string(),
                    "ssh".to_string(),
                    cfg.instance.clone(),
                    "--zone".to_string(),
                    cfg.zone.clone(),
                    "--tunnel-through-iap".to_string(),
                ];
                if let Some(ref project) = cfg.project {
                    a.push("--project".to_string());
                    a.push(project.clone());
                }
                // In Flatpak, ~/.ssh/ is read-only so gcloud cannot
                // generate its SSH key pair there. Redirect to the
                // writable sandbox SSH directory and copy existing
                // host keys if available.
                if let Some(ssh_dir) = crate::flatpak::get_flatpak_ssh_dir() {
                    let key_path = ssh_dir.join("google_compute_engine");
                    // Copy existing gcloud SSH keys from host if not
                    // yet present in the writable directory.
                    if !key_path.exists()
                        && let Ok(home) = std::env::var("HOME")
                    {
                        let host_key =
                            std::path::PathBuf::from(&home).join(".ssh/google_compute_engine");
                        if host_key.exists() {
                            let _ = std::fs::copy(&host_key, &key_path);
                            // Also copy the public key
                            let host_pub = host_key.with_extension("pub");
                            let sandbox_pub = key_path.with_extension("pub");
                            if host_pub.exists() {
                                let _ = std::fs::copy(&host_pub, &sandbox_pub);
                            }
                        }
                    }
                    a.push("--ssh-key-file".to_string());
                    a.push(key_path.display().to_string());
                    // gcloud also writes google_compute_known_hosts
                    // to ~/.ssh/ which is read-only. The file is written
                    // by gcloud's own Python code (not ssh), so --ssh-flag
                    // alone doesn't help. Use --strict-host-key-checking=no
                    // to skip gcloud's known_hosts write (IAP tunnel already
                    // authenticates via Google infrastructure), and redirect
                    // ssh's own UserKnownHostsFile to the writable dir.
                    let known_hosts = ssh_dir.join("google_compute_known_hosts");
                    a.push("--strict-host-key-checking=no".to_string());
                    a.extend(gcloud_known_hosts_flags(&known_hosts));
                }
                ("gcloud".to_string(), a)
            }
            ZeroTrustProviderConfig::AzureBastion(cfg) => {
                let a = vec![
                    "network".to_string(),
                    "bastion".to_string(),
                    "ssh".to_string(),
                    "--name".to_string(),
                    cfg.bastion_name.clone(),
                    "--resource-group".to_string(),
                    cfg.resource_group.clone(),
                    "--target-resource-id".to_string(),
                    cfg.target_resource_id.clone(),
                    "--auth-type".to_string(),
                    "AAD".to_string(),
                ];
                ("az".to_string(), a)
            }
            ZeroTrustProviderConfig::AzureSsh(cfg) => {
                let a = vec![
                    "ssh".to_string(),
                    "vm".to_string(),
                    "--name".to_string(),
                    cfg.vm_name.clone(),
                    "--resource-group".to_string(),
                    cfg.resource_group.clone(),
                ];
                ("az".to_string(), a)
            }
            ZeroTrustProviderConfig::OciBastion(cfg) => {
                let mut a = vec![
                    "bastion".to_string(),
                    "session".to_string(),
                    "create-managed-ssh".to_string(),
                    "--bastion-id".to_string(),
                    cfg.bastion_id.clone(),
                    "--target-resource-id".to_string(),
                    cfg.target_resource_id.clone(),
                    "--target-private-ip".to_string(),
                    cfg.target_private_ip.clone(),
                    "--session-ttl".to_string(),
                    cfg.session_ttl.to_string(),
                ];
                if cfg.ssh_public_key_file.as_os_str() != "" {
                    a.push("--ssh-public-key-file".to_string());
                    a.push(cfg.ssh_public_key_file.display().to_string());
                }
                ("oci".to_string(), a)
            }
            ZeroTrustProviderConfig::CloudflareAccess(cfg) => {
                let mut a = vec![
                    "access".to_string(),
                    "ssh".to_string(),
                    "--hostname".to_string(),
                    cfg.hostname.clone(),
                ];
                let user = cfg.username.as_deref().or(username);
                if let Some(u) = user {
                    a.push("--user".to_string());
                    a.push(u.to_string());
                }
                ("cloudflared".to_string(), a)
            }
            ZeroTrustProviderConfig::Teleport(cfg) => {
                let mut a = vec!["ssh".to_string()];
                if let Some(ref cluster) = cfg.cluster {
                    a.push("--cluster".to_string());
                    a.push(cluster.clone());
                }
                let user = cfg.username.as_deref().or(username);
                let target = user.map_or_else(|| cfg.host.clone(), |u| format!("{u}@{}", cfg.host));
                a.push(target);
                ("tsh".to_string(), a)
            }
            ZeroTrustProviderConfig::TailscaleSsh(cfg) => {
                let a = vec!["ssh".to_string(), cfg.destination(username)];
                ("tailscale".to_string(), a)
            }
            ZeroTrustProviderConfig::Boundary(cfg) => {
                let mut a = vec![
                    "connect".to_string(),
                    "ssh".to_string(),
                    "-target-id".to_string(),
                    cfg.target.clone(),
                ];
                if let Some(ref addr) = cfg.addr {
                    a.push("-addr".to_string());
                    a.push(addr.clone());
                }
                ("boundary".to_string(), a)
            }
            ZeroTrustProviderConfig::HoopDev(cfg) => {
                let mut a = vec!["connect".to_string(), cfg.connection_name.clone()];
                if let Some(ref url) = cfg.gateway_url
                    && !url.is_empty()
                {
                    a.push("--api-url".to_string());
                    a.push(url.clone());
                }
                if let Some(ref url) = cfg.grpc_url
                    && !url.is_empty()
                {
                    a.push("--grpc-url".to_string());
                    a.push(url.clone());
                }
                ("hoop".to_string(), a)
            }
            ZeroTrustProviderConfig::Generic(cfg) => {
                // Parse the command template
                let mut cmd = cfg.command_template.clone();
                // Embed custom_args into the shell command (appending after -c
                // would make them positional parameters $0/$1 which are ignored
                // unless the template explicitly references them)
                if !self.custom_args.is_empty() {
                    cmd.push(' ');
                    cmd.push_str(&self.custom_args.join(" "));
                }
                // Simple shell execution
                let a = vec!["-c".to_string(), cmd];
                ("sh".to_string(), a)
            }
        };

        // Append custom args (skip for Generic — already embedded above)
        if !matches!(self.provider_config, ZeroTrustProviderConfig::Generic(_)) {
            args.1.extend(self.custom_args.clone());
        }

        args
    }
}

/// Provider-specific Zero Trust configuration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider_type", rename_all = "snake_case")]
pub enum ZeroTrustProviderConfig {
    /// AWS SSM configuration
    AwsSsm(AwsSsmConfig),
    /// GCP IAP configuration
    GcpIap(GcpIapConfig),
    /// Azure Bastion configuration
    AzureBastion(AzureBastionConfig),
    /// Azure SSH configuration
    AzureSsh(AzureSshConfig),
    /// OCI Bastion configuration
    OciBastion(OciBastionConfig),
    /// Cloudflare Access configuration
    CloudflareAccess(CloudflareAccessConfig),
    /// Teleport configuration
    Teleport(TeleportConfig),
    /// Tailscale SSH configuration
    TailscaleSsh(TailscaleSshConfig),
    /// `HashiCorp` Boundary configuration
    Boundary(BoundaryConfig),
    /// Hoop.dev zero-trust access gateway configuration
    HoopDev(HoopDevConfig),
    /// Generic custom command configuration
    Generic(GenericZeroTrustConfig),
}

impl ZeroTrustProviderConfig {
    /// Build a `ZeroTrustProviderConfig` from wizard-style positional fields.
    ///
    /// Maps the provider enum + up to 3 string fields into the correct config struct.
    /// Used by the Connection Wizard and property tests.
    ///
    /// # Field mapping per provider
    ///
    /// | Provider | field1 | field2 | field3 |
    /// |----------|--------|--------|--------|
    /// | Generic | — (uses `command`) | — | — |
    /// | AwsSsm | target | region | profile |
    /// | GcpIap | instance | zone | project |
    /// | AzureBastion | resource_id | resource_group | bastion_name |
    /// | AzureSsh | vm_name | resource_group | — |
    /// | CloudflareAccess | hostname | — | — |
    /// | Teleport | host | cluster | — |
    /// | TailscaleSsh | host | — | — |
    /// | Boundary | target | addr | — |
    /// | HoopDev | connection_name | gateway_url | — |
    /// | OciBastion | — (uses `command` fallback) | — | — |
    #[must_use]
    pub fn from_wizard_fields(
        provider: ZeroTrustProvider,
        command: Option<&str>,
        field1: Option<&str>,
        field2: Option<&str>,
        field3: Option<&str>,
    ) -> Self {
        match provider {
            ZeroTrustProvider::Generic => Self::Generic(GenericZeroTrustConfig {
                command_template: command.unwrap_or_default().to_string(),
                keep_shell_open: false,
            }),
            ZeroTrustProvider::AwsSsm => Self::AwsSsm(AwsSsmConfig {
                target: field1.unwrap_or_default().to_string(),
                region: field2.map(String::from),
                profile: field3.unwrap_or("default").to_string(),
            }),
            ZeroTrustProvider::GcpIap => Self::GcpIap(GcpIapConfig {
                instance: field1.unwrap_or_default().to_string(),
                zone: field2.unwrap_or_default().to_string(),
                project: field3.map(String::from),
            }),
            ZeroTrustProvider::AzureBastion => Self::AzureBastion(AzureBastionConfig {
                target_resource_id: field1.unwrap_or_default().to_string(),
                resource_group: field2.unwrap_or_default().to_string(),
                bastion_name: field3.unwrap_or_default().to_string(),
            }),
            ZeroTrustProvider::AzureSsh => Self::AzureSsh(AzureSshConfig {
                vm_name: field1.unwrap_or_default().to_string(),
                resource_group: field2.unwrap_or_default().to_string(),
            }),
            ZeroTrustProvider::CloudflareAccess => Self::CloudflareAccess(CloudflareAccessConfig {
                hostname: field1.unwrap_or_default().to_string(),
                username: None,
            }),
            ZeroTrustProvider::Teleport => Self::Teleport(TeleportConfig {
                host: field1.unwrap_or_default().to_string(),
                username: None,
                cluster: field2.map(String::from),
            }),
            ZeroTrustProvider::TailscaleSsh => Self::TailscaleSsh(TailscaleSshConfig {
                host: field1.unwrap_or_default().to_string(),
                username: None,
            }),
            ZeroTrustProvider::Boundary => Self::Boundary(BoundaryConfig {
                target: field1.unwrap_or_default().to_string(),
                addr: field2.map(String::from),
            }),
            ZeroTrustProvider::HoopDev => Self::HoopDev(HoopDevConfig {
                connection_name: field1.unwrap_or_default().to_string(),
                gateway_url: field2.map(String::from),
                grpc_url: None,
            }),
            ZeroTrustProvider::OciBastion => {
                // OCI Bastion not in wizard (too many fields) — use Generic fallback
                Self::Generic(GenericZeroTrustConfig {
                    command_template: command.unwrap_or_default().to_string(),
                    keep_shell_open: false,
                })
            }
        }
    }
}

/// AWS Systems Manager Session Manager configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwsSsmConfig {
    /// EC2 instance ID (e.g., i-0123456789abcdef0)
    pub target: String,
    /// AWS profile name (default: "default")
    #[serde(default = "default_aws_profile")]
    pub profile: String,
    /// AWS region (optional, uses profile default if not set)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

fn default_aws_profile() -> String {
    "default".to_string()
}

/// GCP Identity-Aware Proxy configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GcpIapConfig {
    /// Instance name
    pub instance: String,
    /// GCP zone (e.g., us-central1-a)
    pub zone: String,
    /// GCP project (optional, uses gcloud default if not set)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// Azure Bastion configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AzureBastionConfig {
    /// Target resource ID
    pub target_resource_id: String,
    /// Resource group name
    pub resource_group: String,
    /// Bastion host name
    pub bastion_name: String,
}

/// Azure SSH (AAD) configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AzureSshConfig {
    /// VM name
    pub vm_name: String,
    /// Resource group name
    pub resource_group: String,
}

/// OCI Bastion configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OciBastionConfig {
    /// Bastion OCID
    pub bastion_id: String,
    /// Target resource OCID
    pub target_resource_id: String,
    /// Target private IP
    pub target_private_ip: String,
    /// SSH public key file path
    #[serde(default = "default_ssh_pub_key")]
    pub ssh_public_key_file: PathBuf,
    /// Session TTL in seconds (default: 1800)
    #[serde(default = "default_session_ttl")]
    pub session_ttl: u32,
}

fn default_ssh_pub_key() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".ssh/id_rsa.pub")
}

const fn default_session_ttl() -> u32 {
    1800
}

/// Cloudflare Access configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudflareAccessConfig {
    /// Target hostname
    pub hostname: String,
    /// SSH username
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Teleport configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeleportConfig {
    /// Target host
    pub host: String,
    /// SSH username
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Teleport cluster (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster: Option<String>,
}

/// Tailscale SSH configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleSshConfig {
    /// Target host (Tailscale hostname or IP)
    pub host: String,
    /// SSH username
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl TailscaleSshConfig {
    /// The `[user@]host` destination `tailscale ssh` is given — the connection's
    /// own user wins over `fallback_username` (the connection-level username).
    #[must_use]
    pub fn destination(&self, fallback_username: Option<&str>) -> String {
        let user = self.username.as_deref().or(fallback_username);
        user.map_or_else(|| self.host.clone(), |u| format!("{u}@{}", self.host))
    }
}

/// `HashiCorp` Boundary configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryConfig {
    /// Target ID or name
    pub target: String,
    /// Boundary address (optional, uses `BOUNDARY_ADDR` env if not set)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addr: Option<String>,
}

/// Hoop.dev zero-trust access gateway configuration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoopDevConfig {
    /// Connection name identifier in Hoop.dev (passed as `hoop connect <connection_name>`)
    pub connection_name: String,
    /// Gateway API URL (optional, passed as `--api-url`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway_url: Option<String>,
    /// gRPC server URL (optional, passed as `--grpc-url`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grpc_url: Option<String>,
}

/// Generic Zero Trust command configuration
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenericZeroTrustConfig {
    /// Full command template, executed verbatim through `sh -c`.
    ///
    /// Not processed for RustConn placeholders (`{host}`, `{user}`, `{port}`);
    /// shell syntax (variables, pipes, quoting) applies as-is.
    pub command_template: String,
    /// Run the command in a local shell that stays open once the command has
    /// finished, so the user can keep working in the tab (one-shot commands
    /// such as `aws sso login`). Off by default, which ends the tab with the
    /// command; older configurations without the field read as off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_shell_open: bool,
}

/// Default shell for Kubernetes connections
fn default_shell() -> String {
    "/bin/sh".to_string()
}

/// Default busybox image for temporary pods
fn default_busybox_image() -> String {
    "busybox:latest".to_string()
}

/// Kubernetes pod shell configuration (kubectl exec)
///
/// Each connection stores its own kubeconfig, context, namespace,
/// pod, container, shell, and busybox settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KubernetesConfig {
    /// Path to kubeconfig file (uses default if None)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig: Option<PathBuf>,
    /// Kubernetes context to use (uses current-context if None)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Namespace (uses default namespace if None)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// Pod name to exec into
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod: Option<String>,
    /// Container name within the pod (optional for single-container pods)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// Shell to use inside the container
    #[serde(default = "default_shell")]
    pub shell: String,
    /// Whether to use a temporary busybox pod instead of exec
    #[serde(default)]
    pub use_busybox: bool,
    /// Busybox image to use for temporary pods
    #[serde(default = "default_busybox_image")]
    pub busybox_image: String,
    /// Additional kubectl arguments
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_args: Vec<String>,
}

impl Default for KubernetesConfig {
    fn default() -> Self {
        Self {
            kubeconfig: None,
            context: None,
            namespace: None,
            pod: None,
            container: None,
            shell: default_shell(),
            use_busybox: false,
            busybox_image: default_busybox_image(),
            custom_args: Vec::new(),
        }
    }
}

/// Builds FreeRDP command-line arguments for RemoteApp (RAIL) mode.
///
/// This is a shared implementation used by both `rustconn_core::models::RdpConfig`
/// and `rustconn::embedded_rdp::types::RdpConfig` to avoid code duplication.
///
/// Returns an empty `Vec` if `program` is `None` or empty.
/// The returned args use FreeRDP 3.x syntax: `/app:`, `/app-cmd:`, `/app-name:`.
/// Values containing spaces are quoted for correct FreeRDP parsing.
#[must_use]
pub fn build_remote_app_freerdp_args(
    program: Option<&str>,
    cmd_args: Option<&str>,
    name: Option<&str>,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(program) = program
        && !program.is_empty()
    {
        // FreeRDP 3.x syntax: /app:program:<path>,cmd:<args>,name:<name>
        // FreeRDP 2.x used separate /app: /app-cmd: /app-name: arguments,
        // but 3.x uses a single /app: with comma-separated key:value pairs.
        let mut app_parts = vec![format!("program:{program}")];
        if let Some(cmd_args) = cmd_args
            && !cmd_args.is_empty()
        {
            app_parts.push(format!("cmd:{cmd_args}"));
        }
        if let Some(name) = name
            && !name.is_empty()
        {
            app_parts.push(format!("name:{name}"));
        }
        args.push(format!("/app:{}", app_parts.join(",")));
    }
    args
}

/// The `gcloud compute ssh` flags that point ssh's `UserKnownHostsFile` at
/// `known_hosts`, or none when the path cannot be passed.
///
/// The option comes from [`crate::ssh_tunnel::user_known_hosts_option`]. gcloud
/// splits every `--ssh-flag` value on whitespace, quotes included, so a path
/// with a space is left out too; ssh then uses its default `known_hosts`.
// ponytail: gcloud also replaces %USER%, %INSTANCE% and %INTERNAL% in the
// value; a home path holding one of those is not guarded against.
fn gcloud_known_hosts_flags(known_hosts: &std::path::Path) -> Vec<String> {
    crate::ssh_tunnel::user_known_hosts_option(known_hosts)
        .filter(|option| !option.chars().any(char::is_whitespace))
        .map(|option| vec!["--ssh-flag=-o".to_string(), format!("--ssh-flag={option}")])
        .unwrap_or_default()
}

#[cfg(test)]
mod zerotrust_tests {
    use super::*;

    /// Review item cleanup-gcloud-known-hosts: the gcloud flag goes through
    /// the shared helper, and a path gcloud would split is left out.
    #[test]
    fn gcloud_known_hosts_flags_use_the_shared_helper() {
        use std::path::Path;
        assert_eq!(
            gcloud_known_hosts_flags(Path::new("/home/u/.var/app/x/.ssh/kh")),
            [
                "--ssh-flag=-o",
                "--ssh-flag=UserKnownHostsFile=/home/u/.var/app/x/.ssh/kh"
            ]
        );
        assert_eq!(
            gcloud_known_hosts_flags(Path::new("/home/100%u/.ssh/kh")),
            [
                "--ssh-flag=-o",
                "--ssh-flag=UserKnownHostsFile=/home/100%%u/.ssh/kh"
            ]
        );
        assert!(gcloud_known_hosts_flags(Path::new("/home/my name/.ssh/kh")).is_empty());
        assert!(gcloud_known_hosts_flags(Path::new("/home/a\"b/kh")).is_empty());
    }

    #[test]
    fn test_aws_ssm_build_command() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::AwsSsm,
            provider_config: ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                target: "i-0123456789abcdef0".to_string(),
                profile: "production".to_string(),
                region: Some("us-west-2".to_string()),
            }),
            custom_args: vec![],
        };

        let (program, args) = config.build_command(None);
        assert_eq!(program, "aws");
        assert!(args.contains(&"ssm".to_string()));
        assert!(args.contains(&"start-session".to_string()));
        assert!(args.contains(&"--target".to_string()));
        assert!(args.contains(&"i-0123456789abcdef0".to_string()));
        assert!(args.contains(&"--profile".to_string()));
        assert!(args.contains(&"production".to_string()));
        assert!(args.contains(&"--region".to_string()));
        assert!(args.contains(&"us-west-2".to_string()));
    }

    #[test]
    fn test_gcp_iap_build_command() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::GcpIap,
            provider_config: ZeroTrustProviderConfig::GcpIap(GcpIapConfig {
                instance: "my-instance".to_string(),
                zone: "us-central1-a".to_string(),
                project: Some("my-project".to_string()),
            }),
            custom_args: vec![],
        };

        let (program, args) = config.build_command(None);
        assert_eq!(program, "gcloud");
        assert!(args.contains(&"compute".to_string()));
        assert!(args.contains(&"ssh".to_string()));
        assert!(args.contains(&"my-instance".to_string()));
        assert!(args.contains(&"--zone".to_string()));
        assert!(args.contains(&"us-central1-a".to_string()));
        assert!(args.contains(&"--project".to_string()));
        assert!(args.contains(&"my-project".to_string()));
    }

    #[test]
    fn test_teleport_build_command_with_username() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::Teleport,
            provider_config: ZeroTrustProviderConfig::Teleport(TeleportConfig {
                host: "server.example.com".to_string(),
                username: None,
                cluster: Some("production".to_string()),
            }),
            custom_args: vec![],
        };

        let (program, args) = config.build_command(Some("admin"));
        assert_eq!(program, "tsh");
        assert!(args.contains(&"ssh".to_string()));
        assert!(args.contains(&"--cluster".to_string()));
        assert!(args.contains(&"production".to_string()));
        assert!(args.contains(&"admin@server.example.com".to_string()));
    }

    #[test]
    fn test_tailscale_build_command() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::TailscaleSsh,
            provider_config: ZeroTrustProviderConfig::TailscaleSsh(TailscaleSshConfig {
                host: "my-server".to_string(),
                username: Some("root".to_string()),
            }),
            custom_args: vec![],
        };

        let (program, args) = config.build_command(None);
        assert_eq!(program, "tailscale");
        assert!(args.contains(&"ssh".to_string()));
        assert!(args.contains(&"root@my-server".to_string()));
    }

    #[test]
    fn generic_keep_shell_open_is_backward_compatible() {
        let old: GenericZeroTrustConfig =
            serde_json::from_str(r#"{"command_template":"az login"}"#).expect("old config");
        assert!(!old.keep_shell_open);
        assert!(
            !serde_json::to_string(&old)
                .expect("ser")
                .contains("keep_shell")
        );
        let on = GenericZeroTrustConfig {
            command_template: "az login".into(),
            keep_shell_open: true,
        };
        let back: GenericZeroTrustConfig =
            serde_json::from_str(&serde_json::to_string(&on).expect("ser")).expect("de");
        assert_eq!(back, on);
    }

    #[test]
    fn test_generic_build_command() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::Generic,
            provider_config: ZeroTrustProviderConfig::Generic(GenericZeroTrustConfig {
                command_template: "ssh -o ProxyCommand='nc -x proxy:1080 %h %p' user@host"
                    .to_string(),
                keep_shell_open: false,
            }),
            custom_args: vec![],
        };

        let (program, args) = config.build_command(None);
        assert_eq!(program, "sh");
        assert_eq!(args[0], "-c");
        assert!(args[1].contains("ProxyCommand"));
    }

    #[test]
    fn test_custom_args_appended() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::AwsSsm,
            provider_config: ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                target: "i-123".to_string(),
                profile: "default".to_string(),
                region: None,
            }),
            custom_args: vec!["--debug".to_string(), "--verbose".to_string()],
        };

        let (_, args) = config.build_command(None);
        assert!(args.contains(&"--debug".to_string()));
        assert!(args.contains(&"--verbose".to_string()));
    }

    #[test]
    fn test_zerotrust_config_serialization() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::AwsSsm,
            provider_config: ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                target: "i-123".to_string(),
                profile: "default".to_string(),
                region: None,
            }),
            custom_args: vec![],
        };

        let json = serde_json::to_string(&config).unwrap();
        let parsed: ZeroTrustConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(config, parsed);
    }

    #[test]
    fn test_zerotrust_provider_display() {
        assert_eq!(
            ZeroTrustProvider::AwsSsm.display_name(),
            "AWS Session Manager"
        );
        assert_eq!(ZeroTrustProvider::GcpIap.display_name(), "GCP IAP Tunnel");
        assert_eq!(ZeroTrustProvider::Teleport.display_name(), "Teleport");
        assert_eq!(ZeroTrustProvider::Generic.display_name(), "Generic Command");
    }

    #[test]
    fn test_zerotrust_provider_cli_command() {
        assert_eq!(ZeroTrustProvider::AwsSsm.cli_command(), "aws");
        assert_eq!(ZeroTrustProvider::GcpIap.cli_command(), "gcloud");
        assert_eq!(ZeroTrustProvider::Teleport.cli_command(), "tsh");
        assert_eq!(ZeroTrustProvider::Generic.cli_command(), "");
    }

    // ====================================================================
    // HoopDev unit tests
    // ====================================================================

    #[test]
    fn test_hoop_dev_serde_rename() {
        let json = serde_json::to_string(&ZeroTrustProvider::HoopDev)
            .expect("serialize ZeroTrustProvider::HoopDev");
        assert!(
            json.contains("hoop_dev"),
            "HoopDev serde rename must be 'hoop_dev', got: {json}"
        );
    }

    #[test]
    fn test_hoop_dev_display_name() {
        assert_eq!(ZeroTrustProvider::HoopDev.display_name(), "Hoop.dev");
    }

    #[test]
    fn test_hoop_dev_cli_command() {
        assert_eq!(ZeroTrustProvider::HoopDev.cli_command(), "hoop");
    }

    #[test]
    fn test_hoop_dev_in_all() {
        let all = ZeroTrustProvider::all();
        let hoop_pos = all.iter().position(|p| *p == ZeroTrustProvider::HoopDev);
        let generic_pos = all.iter().position(|p| *p == ZeroTrustProvider::Generic);
        assert!(hoop_pos.is_some(), "HoopDev must be in all()");
        assert!(generic_pos.is_some(), "Generic must be in all()");
        assert!(
            hoop_pos.expect("checked") < generic_pos.expect("checked"),
            "HoopDev must appear before Generic in all()"
        );
    }

    #[test]
    fn test_hoop_dev_validate_empty_name() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::HoopDev,
            provider_config: ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: String::new(),
                gateway_url: None,
                grpc_url: None,
            }),
            custom_args: vec![],
        };
        assert!(
            config.validate().is_err(),
            "Empty connection_name must be rejected"
        );
    }

    #[test]
    fn test_hoop_dev_validate_whitespace_name() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::HoopDev,
            provider_config: ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: "   ".to_string(),
                gateway_url: None,
                grpc_url: None,
            }),
            custom_args: vec![],
        };
        assert!(
            config.validate().is_err(),
            "Whitespace-only connection_name must be rejected"
        );
    }

    #[test]
    fn test_hoop_dev_validate_valid() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::HoopDev,
            provider_config: ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: "my-database".to_string(),
                gateway_url: Some("https://app.hoop.dev".to_string()),
                grpc_url: Some("grpc.hoop.dev:8443".to_string()),
            }),
            custom_args: vec![],
        };
        assert!(
            config.validate().is_ok(),
            "Valid HoopDevConfig must pass validation"
        );
    }

    #[test]
    fn test_hoop_dev_build_command_basic() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::HoopDev,
            provider_config: ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: "my-db".to_string(),
                gateway_url: None,
                grpc_url: None,
            }),
            custom_args: vec![],
        };
        let (program, args) = config.build_command(None);
        assert_eq!(program, "hoop");
        assert_eq!(args, vec!["connect", "my-db"]);
    }

    #[test]
    fn test_hoop_dev_build_command_with_urls() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::HoopDev,
            provider_config: ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: "prod-server".to_string(),
                gateway_url: Some("https://app.hoop.dev".to_string()),
                grpc_url: Some("grpc.hoop.dev:8443".to_string()),
            }),
            custom_args: vec![],
        };
        let (program, args) = config.build_command(None);
        assert_eq!(program, "hoop");
        assert_eq!(
            args,
            vec![
                "connect",
                "prod-server",
                "--api-url",
                "https://app.hoop.dev",
                "--grpc-url",
                "grpc.hoop.dev:8443"
            ]
        );
    }

    #[test]
    fn test_hoop_dev_build_command_with_custom_args() {
        let config = ZeroTrustConfig {
            provider: ZeroTrustProvider::HoopDev,
            provider_config: ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: "staging".to_string(),
                gateway_url: None,
                grpc_url: None,
            }),
            custom_args: vec!["--debug".to_string(), "--verbose".to_string()],
        };
        let (program, args) = config.build_command(None);
        assert_eq!(program, "hoop");
        assert_eq!(args, vec!["connect", "staging", "--debug", "--verbose"]);
    }
}

/// Browser mode selection for Web connections.
///
/// Determines how a Web connection URL is opened: embedded inside the tab,
/// in the system default browser, or via a custom command.
///
/// Every variant exists in every build, `web-embedded` or not. It is the feature
/// that decides whether `Embedded` can be *run*, not whether it can be
/// *represented* — and the difference is the whole point. `Embedded` used to be
/// `#[cfg]`-gated, so a build without the feature parsed
/// `browser_mode = "embedded"` as `System`; the connection then sat in memory as
/// `System`, and the next save of *any* connection — updating `last_connected`
/// on connect is enough — rewrote the file with `browser_mode = "system"` and
/// destroyed the user's choice for good, silently, at debug log level. That is
/// not a hypothetical mixed install: `rustconn-cli` takes `rustconn-core` with
/// `default-features = false` and never enables the feature, so a CLI built on
/// its own did it too, and every distribution build without WebKitGTK 6.0 does
/// it to a config written by a Flatpak build that has it. See
/// `crate::protocol::web` and the GUI's web connect path for where the
/// feature is honoured instead: at the point of use, where falling back to the
/// system browser costs the user nothing permanent.
///
/// Uses a manual `Deserialize` so an unrecognised mode from a newer release
/// falls back to `System` instead of failing the whole config parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WebBrowserMode {
    /// Embedded WebKitGTK 6.0 WebView inside the tab.
    ///
    /// Requires the `web-embedded` feature to actually open a WebView; builds
    /// without it fall back to the system browser at launch time and leave the
    /// stored value alone.
    Embedded,
    /// System default browser (xdg-open / UriLauncher)
    System,
    /// Custom browser command
    Custom,
}

impl<'de> serde::Deserialize<'de> for WebBrowserMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        match s.as_str() {
            "embedded" => Ok(Self::Embedded),
            "system" => Ok(Self::System),
            "custom" => Ok(Self::Custom),
            other => {
                tracing::warn!(
                    browser_mode = other,
                    "Unknown browser_mode value; falling back to System"
                );
                Ok(Self::System)
            }
        }
    }
}

/// Unlike the enum itself, the *default* stays feature-conditional: a
/// brand-new Web connection created on a build that cannot open a WebView
/// should not start out asking for one. Every environment, the snap included,
/// gets the same default — there is no sandbox-based special case here.
///
/// This doc comment is also what keeps `clippy::derivable_impls` quiet, which is
/// why the `#[expect]` that used to sit here is gone: clippy skips a `Default`
/// impl that carries documentation, on the reasoning that a documented manual
/// impl is deliberate. Delete the comment and the lint comes back.
impl Default for WebBrowserMode {
    fn default() -> Self {
        #[cfg(feature = "web-embedded")]
        {
            Self::Embedded
        }
        #[cfg(not(feature = "web-embedded"))]
        {
            Self::System
        }
    }
}

/// Web connection configuration.
///
/// Configuration for web bookmark connections. These connections open a URL
/// in the user's default browser or an embedded WebView. Credentials
/// (username/password) are stored in the configured secret backend and can
/// be used for autofill in embedded mode.
///
/// `Serialize` is derived, but `Deserialize` is implemented manually to
/// validate `user_agent` length (max 512 chars) and clamp `zoom_level`
/// to the [0.3, 3.0] range at parse time.
#[expect(
    clippy::struct_excessive_bools,
    reason = "settings/flags struct mirrors persisted config 1:1; bools represent independent toggles, not a state machine"
)]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebConfig {
    /// Custom browser command (None = system default via xdg-open / portal)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// Open in private/incognito mode
    #[serde(default)]
    pub private_mode: bool,
    /// Browser mode: Embedded, System, or Custom
    pub browser_mode: WebBrowserMode,
    /// Whether JavaScript is enabled in the embedded WebView
    pub javascript_enabled: bool,
    /// Custom user agent string (None = WebKitGTK default, max 512 chars)
    pub user_agent: Option<String>,
    /// Persisted zoom level (1.0 = 100%, range 0.3–3.0)
    #[serde(default = "default_zoom")]
    pub zoom_level: f64,
    /// Accept invalid TLS certificates (self-signed, expired, wrong host).
    /// Useful for local services like Cockpit, Proxmox, or dev environments.
    #[serde(default)]
    pub accept_invalid_certs: bool,
    /// Remove the floating navigation toolbar and its reveal handle from the
    /// embedded browser (issue #260).
    ///
    /// See [`RdpConfig::hide_floating_toolbar`] for why this reads as "hide"
    /// rather than "show". Only the embedded browser has a toolbar to remove;
    /// the System and Custom modes hand the URL to another program.
    #[serde(default)]
    pub hide_floating_toolbar: bool,
    /// ID of an SSH connection whose host to browse *through*, via an
    /// automatically-raised dynamic SOCKS proxy (`ssh -N -D`).
    ///
    /// When set, opening this Web connection first brings up a SOCKS tunnel to
    /// the referenced SSH connection on a free local port, then points the
    /// browser at `socks5://127.0.0.1:<port>`. The tunnel lives for the
    /// browsing session. The embedded browser applies it through its
    /// `NetworkSession`; the Custom-browser mode via a `--proxy-server` flag.
    /// `None` means a direct connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_via: Option<uuid::Uuid>,
    /// An existing SOCKS5 proxy to browse through, as `socks5://host:port`
    /// (see [`crate::protocol::normalize_socks_proxy`]). Unlike [`Self::tunnel_via`]
    /// nothing is started: the proxy must already be running. The two are
    /// mutually exclusive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socks_proxy: Option<String>,
    /// Username for a [`Self::socks_proxy`] that requires a login. Browsers
    /// cannot log in to one, so RustConn relays through
    /// [`crate::socks_relay::SocksRelay`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socks_proxy_username: Option<String>,
    /// Name of the secret global variable holding that login's password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socks_proxy_password_variable: Option<String>,
}

// Manual Eq: zoom_level is always clamped to [0.3, 3.0] (finite, no NaN),
// so total equality is safe. Required because ProtocolConfig derives Eq.
impl Eq for WebConfig {}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            browser: None,
            private_mode: false,
            browser_mode: WebBrowserMode::default(),
            javascript_enabled: true,
            user_agent: None,
            zoom_level: 1.0,
            accept_invalid_certs: false,
            hide_floating_toolbar: false,
            tunnel_via: None,
            socks_proxy: None,
            socks_proxy_username: None,
            socks_proxy_password_variable: None,
        }
    }
}

impl<'de> Deserialize<'de> for WebConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        /// Internal helper for raw deserialization before validation.
        #[expect(
            clippy::struct_excessive_bools,
            reason = "mirrors WebConfig field for field; the whole point is to be a 1:1 wire shape"
        )]
        #[derive(Deserialize)]
        struct WebConfigRaw {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            browser: Option<String>,
            #[serde(default)]
            private_mode: bool,
            #[serde(default)]
            browser_mode: WebBrowserMode,
            #[serde(default = "default_true")]
            javascript_enabled: bool,
            #[serde(default)]
            user_agent: Option<String>,
            #[serde(default = "default_zoom")]
            zoom_level: f64,
            #[serde(default)]
            accept_invalid_certs: bool,
            #[serde(default)]
            hide_floating_toolbar: bool,
            #[serde(default)]
            tunnel_via: Option<uuid::Uuid>,
            #[serde(default)]
            socks_proxy: Option<String>,
            #[serde(default)]
            socks_proxy_username: Option<String>,
            #[serde(default)]
            socks_proxy_password_variable: Option<String>,
        }

        let raw = WebConfigRaw::deserialize(deserializer)?;

        // Validate user_agent length (max 512 Unicode characters)
        if let Some(ref ua) = raw.user_agent
            && ua.chars().count() > 512
        {
            return Err(serde::de::Error::custom(
                "user_agent exceeds maximum allowed length of 512 characters",
            ));
        }

        Ok(Self {
            browser: raw.browser,
            private_mode: raw.private_mode,
            browser_mode: raw.browser_mode,
            javascript_enabled: raw.javascript_enabled,
            user_agent: raw.user_agent,
            zoom_level: raw.zoom_level.clamp(0.3, 3.0),
            accept_invalid_certs: raw.accept_invalid_certs,
            hide_floating_toolbar: raw.hide_floating_toolbar,
            tunnel_via: raw.tunnel_via,
            socks_proxy: raw.socks_proxy,
            socks_proxy_username: raw.socks_proxy_username,
            socks_proxy_password_variable: raw.socks_proxy_password_variable,
        })
    }
}

#[cfg(test)]
mod web_browser_mode_tests {
    use super::*;

    /// The regression that made this file's `#[cfg]` on `Embedded` a bug: a build
    /// without `web-embedded` read `"embedded"` as `System`, and the next save of
    /// any connection wrote `"system"` back. The round trip has to hold in *both*
    /// feature configurations, which is why this test carries no `#[cfg]` of its
    /// own — that is the entire assertion.
    #[test]
    fn embedded_browser_mode_round_trips() {
        let config: WebConfig = toml::from_str("browser_mode = \"embedded\"\n")
            .expect("a stored embedded browser_mode must parse");
        assert_eq!(config.browser_mode, WebBrowserMode::Embedded);

        let rendered = toml::to_string(&config).expect("WebConfig must serialize");
        assert!(
            rendered.contains("browser_mode = \"embedded\""),
            "saving must not downgrade the stored mode, got:\n{rendered}"
        );
    }

    /// `WebBrowserMode::default()` follows only the build's `web-embedded`
    /// feature. There is no snap or environment special case — every build
    /// type agrees, which is the whole point of the 0.24.0 parity change.
    #[test]
    fn default_follows_only_the_build() {
        let expected = if cfg!(feature = "web-embedded") {
            WebBrowserMode::Embedded
        } else {
            WebBrowserMode::System
        };
        assert_eq!(WebBrowserMode::default(), expected);
        assert_eq!(WebConfig::default().browser_mode, expected);
    }

    /// A stored Web record without a `browser_mode` key reads as the same
    /// default as a brand-new connection — no snap-specific keyless default.
    #[test]
    fn keyless_browser_mode_reads_as_the_default() {
        let config: WebConfig = toml::from_str("javascript_enabled = true\n")
            .expect("a record without browser_mode must parse");
        assert_eq!(config.browser_mode, WebBrowserMode::default());
    }

    /// Runs the defaults above again inside a child process with `SNAP` set,
    /// to prove the snap gets the exact same answers as every other build type.
    /// `std::env::set_var` is forbidden workspace-wide, so this spawns the test
    /// binary itself with `Command::env` (which only touches the child's
    /// environment) rather than mutating the parent process.
    #[test]
    fn defaults_are_the_same_inside_a_snap() {
        let exe = std::env::current_exe().expect("test binary path");
        let output = std::process::Command::new(exe)
            .args([
                "--exact",
                "models::protocol::web_browser_mode_tests::snap_env_child_checks_defaults",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("SNAP", "/snap/rustconn/x1")
            .env("RUSTCONN_SNAP_DEFAULTS_CHILD", "1")
            .output()
            .expect("spawning the test binary as a child process must succeed");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "child process failed; stdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            stdout.contains("1 passed"),
            "expected the child test to actually run, got stdout:\n{stdout}"
        );
    }

    /// No-op under a normal test run; only asserts when spawned by
    /// `defaults_are_the_same_inside_a_snap` with `SNAP` and
    /// `RUSTCONN_SNAP_DEFAULTS_CHILD` set.
    #[test]
    fn snap_env_child_checks_defaults() {
        if std::env::var("RUSTCONN_SNAP_DEFAULTS_CHILD").is_err() {
            return;
        }
        assert!(
            crate::snap::is_snap(),
            "the child process must see the SNAP env var this test set"
        );
        let expected = if cfg!(feature = "web-embedded") {
            WebBrowserMode::Embedded
        } else {
            WebBrowserMode::System
        };
        assert_eq!(WebBrowserMode::default(), expected);
        assert_eq!(WebConfig::default().browser_mode, expected);

        let config: WebConfig = toml::from_str("javascript_enabled = true\n")
            .expect("a record without browser_mode must parse inside a snap");
        assert_eq!(config.browser_mode, expected);

        let config: WebConfig = toml::from_str("browser_mode = \"embedded\"\n")
            .expect("a stored embedded browser_mode must parse inside a snap");
        assert_eq!(config.browser_mode, WebBrowserMode::Embedded);
        let rendered = toml::to_string(&config).expect("WebConfig must serialize inside a snap");
        assert!(
            rendered.contains("browser_mode = \"embedded\""),
            "the snap must not rewrite the stored mode, got:\n{rendered}"
        );

        assert!(crate::config::UiSettings::default().open_tunnelled_browser_in_embedded);
        let ui: crate::config::UiSettings =
            toml::from_str("").expect("an [ui] table without the key must parse inside a snap");
        assert!(ui.open_tunnelled_browser_in_embedded);
    }

    #[test]
    fn tunnel_via_round_trips_and_defaults_to_none() {
        // Absent in stored config -> None, and not written back when None.
        let plain: WebConfig =
            toml::from_str("browser_mode = \"embedded\"\n").expect("parse without tunnel_via");
        assert_eq!(plain.tunnel_via, None);
        let rendered = toml::to_string(&plain).expect("serialize");
        assert!(
            !rendered.contains("tunnel_via"),
            "a None tunnel_via must be skipped, got:\n{rendered}"
        );

        // A stored id survives the round trip.
        let id = uuid::Uuid::new_v4();
        let with_tunnel: WebConfig =
            toml::from_str(&format!("tunnel_via = \"{id}\"\n")).expect("parse with tunnel_via");
        assert_eq!(with_tunnel.tunnel_via, Some(id));
        let rendered = toml::to_string(&with_tunnel).expect("serialize");
        assert!(rendered.contains(&id.to_string()));
    }

    #[test]
    fn system_and_custom_browser_modes_round_trip() {
        for (stored, expected) in [
            ("system", WebBrowserMode::System),
            ("custom", WebBrowserMode::Custom),
        ] {
            let config: WebConfig = toml::from_str(&format!("browser_mode = \"{stored}\"\n"))
                .expect("a stored browser_mode must parse");
            assert_eq!(config.browser_mode, expected);
            let rendered = toml::to_string(&config).expect("WebConfig must serialize");
            assert!(rendered.contains(&format!("browser_mode = \"{stored}\"")));
        }
    }

    /// A mode written by a future release must not fail the whole config parse —
    /// one unknown value would otherwise take every connection in the file down
    /// with it.
    #[test]
    fn unknown_browser_mode_falls_back_to_system() {
        let config: WebConfig = toml::from_str("browser_mode = \"holographic\"\n")
            .expect("an unknown browser_mode must not fail the parse");
        assert_eq!(config.browser_mode, WebBrowserMode::System);
    }
}

#[cfg(test)]
mod erase_mode_tests {
    use super::*;

    /// A stored connection predating issue #271 has neither key in its config.
    /// The CHANGELOG promises those keep behaving exactly as before, which only
    /// holds while both fields deserialize to `Automatic`.
    #[test]
    fn ssh_config_without_erase_fields_deserializes_to_automatic() {
        let json = r#"{"auth_method":"public_key","host":"example.com"}"#;
        let config: SshConfig =
            serde_json::from_str(json).expect("legacy SSH JSON must still deserialize");
        assert_eq!(config.backspace_sends, BackspaceSends::Automatic);
        assert_eq!(config.delete_sends, DeleteSends::Automatic);
    }

    #[test]
    fn ssh_config_toml_without_erase_fields_deserializes_to_automatic() {
        let config: SshConfig = toml::from_str("auth_method = \"public_key\"\n")
            .expect("legacy SSH TOML must still deserialize");
        assert_eq!(config.backspace_sends, BackspaceSends::Automatic);
        assert_eq!(config.delete_sends, DeleteSends::Automatic);
    }

    #[test]
    fn mosh_config_without_erase_fields_deserializes_to_automatic() {
        let json = r#"{"ssh_port":2222,"predict_mode":"always"}"#;
        let config: MoshConfig =
            serde_json::from_str(json).expect("legacy MOSH JSON must still deserialize");
        assert_eq!(config.backspace_sends, BackspaceSends::Automatic);
        assert_eq!(config.delete_sends, DeleteSends::Automatic);
    }

    #[test]
    fn mosh_config_toml_without_erase_fields_deserializes_to_automatic() {
        let config: MoshConfig =
            toml::from_str("ssh_port = 2222\n").expect("legacy MOSH TOML must still deserialize");
        assert_eq!(config.backspace_sends, BackspaceSends::Automatic);
        assert_eq!(config.delete_sends, DeleteSends::Automatic);
    }

    /// A serial connection saved before issue #464 has neither key either.
    #[test]
    fn serial_config_without_erase_fields_deserializes_to_automatic() {
        let json = r#"{"device":"/dev/ttyUSB0","baud_rate":"b9600"}"#;
        let config: SerialConfig =
            serde_json::from_str(json).expect("legacy Serial JSON must still deserialize");
        assert_eq!(config.backspace_sends, BackspaceSends::Automatic);
        assert_eq!(config.delete_sends, DeleteSends::Automatic);
    }
    #[test]
    fn serial_config_toml_without_erase_fields_deserializes_to_automatic() {
        let config: SerialConfig = toml::from_str("device = \"/dev/ttyUSB0\"\n")
            .expect("legacy Serial TOML must still deserialize");
        assert_eq!(config.backspace_sends, BackspaceSends::Automatic);
        assert_eq!(config.delete_sends, DeleteSends::Automatic);
    }
    /// The terminal reads the pair through `erase_modes`, so a serial console that
    /// asks for `^H` must get it from there and not fall through to the defaults.
    #[test]
    fn serial_erase_modes_come_from_the_config() {
        let config = ProtocolConfig::Serial(SerialConfig {
            device: "/dev/ttyUSB0".to_string(),
            backspace_sends: BackspaceSends::Backspace,
            delete_sends: DeleteSends::Delete,
            ..SerialConfig::default()
        });
        assert_eq!(
            config.erase_modes(),
            (BackspaceSends::Backspace, DeleteSends::Delete)
        );
    }
    /// The dropdown stores nothing but a row index, so `index()`/`from_index()`
    /// being inverse is what keeps the editor from saving a different value than
    /// the one on screen.
    #[test]
    fn backspace_sends_index_round_trips() {
        for mode in BackspaceSends::all() {
            assert_eq!(BackspaceSends::from_index(mode.index()), *mode);
        }
    }

    #[test]
    fn delete_sends_index_round_trips() {
        for mode in DeleteSends::all() {
            assert_eq!(DeleteSends::from_index(mode.index()), *mode);
        }
    }

    /// An index past the end of `all()` cannot come from the dropdown, so it can
    /// only mean the model and the UI disagree — fall back to the pre-#271
    /// behaviour rather than to an arbitrary variant.
    #[test]
    fn out_of_range_index_falls_back_to_automatic() {
        let past_end = u32::try_from(BackspaceSends::all().len()).unwrap_or(u32::MAX);
        assert_eq!(
            BackspaceSends::from_index(past_end),
            BackspaceSends::Automatic
        );
        assert_eq!(
            BackspaceSends::from_index(u32::MAX),
            BackspaceSends::Automatic
        );
        let past_end = u32::try_from(DeleteSends::all().len()).unwrap_or(u32::MAX);
        assert_eq!(DeleteSends::from_index(past_end), DeleteSends::Automatic);
        assert_eq!(DeleteSends::from_index(u32::MAX), DeleteSends::Automatic);
    }

    /// The labels are in the translation catalogue, so changing them silently
    /// orphans every existing `po` entry.
    #[test]
    fn erase_mode_display_names_are_stable() {
        assert_eq!(BackspaceSends::Automatic.display_name(), "Automatic (^?)");
        assert_eq!(BackspaceSends::Backspace.display_name(), "Backspace (^H)");
        assert_eq!(BackspaceSends::Delete.display_name(), "Delete (^?)");
        assert_eq!(DeleteSends::Automatic.display_name(), "Automatic (\\e[3~)");
        assert_eq!(DeleteSends::Backspace.display_name(), "Backspace (^H)");
        assert_eq!(DeleteSends::Delete.display_name(), "Delete (^?)");
    }

    #[test]
    fn erase_modes_reads_ssh_config() {
        let config = ProtocolConfig::Ssh(SshConfig {
            backspace_sends: BackspaceSends::Backspace,
            delete_sends: DeleteSends::Delete,
            ..SshConfig::default()
        });
        assert_eq!(
            config.erase_modes(),
            (BackspaceSends::Backspace, DeleteSends::Delete)
        );
    }

    #[test]
    fn erase_modes_reads_telnet_config() {
        let config = ProtocolConfig::Telnet(TelnetConfig {
            backspace_sends: BackspaceSends::Backspace,
            delete_sends: DeleteSends::Backspace,
            ..TelnetConfig::default()
        });
        assert_eq!(
            config.erase_modes(),
            (BackspaceSends::Backspace, DeleteSends::Backspace)
        );
    }

    #[test]
    fn erase_modes_reads_mosh_config() {
        let config = ProtocolConfig::Mosh(MoshConfig {
            backspace_sends: BackspaceSends::Delete,
            delete_sends: DeleteSends::Backspace,
            ..MoshConfig::default()
        });
        assert_eq!(
            config.erase_modes(),
            (BackspaceSends::Delete, DeleteSends::Backspace)
        );
    }

    /// A protocol without the setting still has to answer, so callers that
    /// re-apply the modes over a whole window always have something to install.
    #[test]
    fn erase_modes_falls_back_to_automatic_without_the_setting() {
        let defaults = (BackspaceSends::Automatic, DeleteSends::Automatic);
        assert_eq!(
            ProtocolConfig::Rdp(RdpConfig::default()).erase_modes(),
            defaults
        );
        assert_eq!(
            ProtocolConfig::Serial(SerialConfig::default()).erase_modes(),
            defaults
        );
        // SFTP shares SshConfig, so it carries the fields — but its session is a
        // file-manager tab that never applies them, and the editor hides the
        // choice accordingly.
        let sftp = ProtocolConfig::Sftp(SshConfig {
            backspace_sends: BackspaceSends::Backspace,
            delete_sends: DeleteSends::Backspace,
            ..SshConfig::default()
        });
        assert_eq!(sftp.erase_modes(), defaults);
    }
}

#[cfg(test)]
mod floating_toolbar_tests {
    use super::*;

    /// Every stored profile written before issue #260 lacks the key, and all of
    /// them must keep their toolbar. This is the whole reason the field reads as
    /// "hide" rather than "show".
    #[test]
    fn rdp_config_without_the_key_keeps_the_toolbar() {
        let json = r#"{"client_mode":"embedded","performance_mode":"balanced"}"#;
        let config: RdpConfig =
            serde_json::from_str(json).expect("legacy RDP JSON must still deserialize");
        assert!(!config.hide_floating_toolbar);

        let config: RdpConfig = toml::from_str("performance_mode = \"balanced\"\n")
            .expect("legacy RDP TOML must still deserialize");
        assert!(!config.hide_floating_toolbar);
    }

    #[test]
    fn vnc_config_without_the_key_keeps_the_toolbar() {
        let json = r#"{"client_mode":"embedded","view_only":false}"#;
        let config: VncConfig =
            serde_json::from_str(json).expect("legacy VNC JSON must still deserialize");
        assert!(!config.hide_floating_toolbar);

        let config: VncConfig =
            toml::from_str("view_only = false\n").expect("legacy VNC TOML must still deserialize");
        assert!(!config.hide_floating_toolbar);
    }

    /// `WebConfig` has a hand-written `Deserialize` going through `WebConfigRaw`,
    /// so a new field has to be threaded through four places and a miss here is
    /// silent rather than a compile error.
    #[test]
    fn web_config_without_the_key_keeps_the_toolbar() {
        let json = r#"{"browser_mode":"embedded","javascript_enabled":true}"#;
        let config: WebConfig =
            serde_json::from_str(json).expect("legacy Web JSON must still deserialize");
        assert!(!config.hide_floating_toolbar);

        let config: WebConfig = toml::from_str("javascript_enabled = true\n")
            .expect("legacy Web TOML must still deserialize");
        assert!(!config.hide_floating_toolbar);
    }

    /// The importers, templates, wizard and `sync::inventory` all build their
    /// protocol config from `Default`, so the derived default and the serde
    /// default have to agree — for this field they do, by construction.
    #[test]
    fn default_agrees_with_the_serde_default() {
        assert!(!RdpConfig::default().hide_floating_toolbar);
        assert!(!VncConfig::default().hide_floating_toolbar);
        assert!(!WebConfig::default().hide_floating_toolbar);
    }

    #[test]
    fn hidden_toolbar_survives_a_round_trip() {
        let rdp = RdpConfig {
            hide_floating_toolbar: true,
            ..RdpConfig::default()
        };
        let restored: RdpConfig =
            serde_json::from_str(&serde_json::to_string(&rdp).expect("RdpConfig must serialize"))
                .expect("RdpConfig must round-trip");
        assert!(restored.hide_floating_toolbar);

        let vnc = VncConfig {
            hide_floating_toolbar: true,
            ..VncConfig::default()
        };
        let restored: VncConfig =
            serde_json::from_str(&serde_json::to_string(&vnc).expect("VncConfig must serialize"))
                .expect("VncConfig must round-trip");
        assert!(restored.hide_floating_toolbar);

        let web = WebConfig {
            hide_floating_toolbar: true,
            ..WebConfig::default()
        };
        let restored: WebConfig =
            serde_json::from_str(&serde_json::to_string(&web).expect("WebConfig must serialize"))
                .expect("WebConfig must round-trip");
        assert!(restored.hide_floating_toolbar);
    }
}

#[cfg(test)]
mod default_consistency_tests {
    use super::*;

    /// `Default::default()` and "deserialise an empty object" are two answers to
    /// the same question, and every importer, template and wizard asks the first
    /// one while every stored profile answers the second. They diverged for
    /// `RdpConfig` and `VncConfig` until the hand-written `Default` impls above,
    /// because `#[derive(Default)]` cannot see `#[serde(default = "…")]`.
    ///
    /// Comparing the two whole structs rather than naming fields is the point:
    /// a field added later with a non-`Default` serde default fails here without
    /// anyone remembering to extend the test.
    #[test]
    fn default_agrees_with_serde() {
        let from_serde: RdpConfig =
            serde_json::from_str("{}").expect("RdpConfig must deserialise from an empty object");
        assert_eq!(RdpConfig::default(), from_serde);

        let from_serde: VncConfig =
            serde_json::from_str("{}").expect("VncConfig must deserialise from an empty object");
        assert_eq!(VncConfig::default(), from_serde);

        let from_serde: SpiceConfig =
            serde_json::from_str("{}").expect("SpiceConfig must deserialise from an empty object");
        assert_eq!(SpiceConfig::default(), from_serde);

        let from_serde: WebConfig =
            serde_json::from_str("{}").expect("WebConfig must deserialise from an empty object");
        assert_eq!(WebConfig::default(), from_serde);
    }

    /// The values a Remmina or RoyalTS import used to arrive with. Named
    /// separately from the struct comparison above so a regression says which
    /// behaviour broke rather than printing two thirty-field structs.
    #[test]
    fn imported_rdp_connection_keeps_its_usable_defaults() {
        let config = RdpConfig::default();
        assert!(config.clipboard_enabled, "clipboard was silently off");
        assert_eq!(
            config.effective_clipboard_direction(),
            RdpClipboardDirection::Both,
            "the default clipboard direction must stay bidirectional"
        );
        assert!(config.show_local_cursor, "local cursor was silently off");
        assert!(
            config.script_paste_via_clipboard,
            "scripts fell back to character-by-character autotype"
        );
        assert_eq!(
            config.autotype_delay_ms, 20,
            "a 0 ms inter-character delay drops characters on slow gateways"
        );
        assert_eq!(config.jiggler_interval_secs, 60);
        // The one this release added, stated negatively on purpose.
        assert!(!config.hide_floating_toolbar);
    }

    #[test]
    fn imported_vnc_connection_keeps_its_usable_defaults() {
        let config = VncConfig::default();
        assert!(config.scaling, "scaling to fit the window was silently off");
        assert!(config.clipboard_enabled, "clipboard was silently off");
        assert!(config.show_local_cursor, "local cursor was silently off");
        assert!(!config.hide_floating_toolbar);
    }
}

#[cfg(test)]
mod rdp_clipboard_direction_tests {
    use super::*;

    #[test]
    fn rdp_clipboard_direction_round_trips_index_and_cli() {
        for dir in RdpClipboardDirection::all() {
            assert_eq!(RdpClipboardDirection::from_index(dir.index()), *dir);
            assert_eq!(
                RdpClipboardDirection::from_cli_str(dir.as_cli_str()),
                Some(*dir)
            );
        }
    }

    #[test]
    fn rdp_config_legacy_clipboard_bool_true_is_both() {
        let config: RdpConfig = serde_json::from_str(r#"{"clipboard_enabled": true}"#)
            .expect("RdpConfig must deserialise");
        assert_eq!(config.clipboard_direction, None);
        assert_eq!(
            config.effective_clipboard_direction(),
            RdpClipboardDirection::Both
        );
    }

    #[test]
    fn rdp_config_legacy_clipboard_bool_false_is_off() {
        let config: RdpConfig = serde_json::from_str(r#"{"clipboard_enabled": false}"#)
            .expect("RdpConfig must deserialise");
        assert_eq!(config.clipboard_direction, None);
        assert_eq!(
            config.effective_clipboard_direction(),
            RdpClipboardDirection::Off
        );
    }

    #[test]
    fn rdp_config_explicit_direction_wins_over_bool() {
        // A one-way direction with the bool still true: the new field wins.
        let config: RdpConfig = serde_json::from_str(
            r#"{"clipboard_enabled": true, "clipboard_direction": "remote_to_local"}"#,
        )
        .expect("RdpConfig must deserialise");
        assert_eq!(
            config.effective_clipboard_direction(),
            RdpClipboardDirection::RemoteToLocal
        );
    }

    #[test]
    fn rdp_config_absent_clipboard_defaults_to_both() {
        let config: RdpConfig = serde_json::from_str("{}").expect("RdpConfig must deserialise");
        assert!(config.clipboard_enabled);
        assert_eq!(config.clipboard_direction, None);
        assert_eq!(
            config.effective_clipboard_direction(),
            RdpClipboardDirection::Both
        );
    }

    #[test]
    fn set_clipboard_direction_keeps_bool_in_sync() {
        let mut config = RdpConfig::default();
        config.set_clipboard_direction(RdpClipboardDirection::Off);
        assert!(!config.clipboard_enabled);
        config.set_clipboard_direction(RdpClipboardDirection::RemoteToLocal);
        assert!(config.clipboard_enabled);
        assert_eq!(
            config.clipboard_direction,
            Some(RdpClipboardDirection::RemoteToLocal)
        );
    }

    #[test]
    fn direction_predicates_truth_table() {
        use RdpClipboardDirection::{Both, LocalToRemote, Off, RemoteToLocal};
        assert!(!Off.allows_remote_to_local() && !Off.allows_local_to_remote());
        assert!(RemoteToLocal.allows_remote_to_local() && !RemoteToLocal.allows_local_to_remote());
        assert!(!LocalToRemote.allows_remote_to_local() && LocalToRemote.allows_local_to_remote());
        assert!(Both.allows_remote_to_local() && Both.allows_local_to_remote());
        assert!(!Off.enabled());
        assert!(RemoteToLocal.enabled() && LocalToRemote.enabled() && Both.enabled());
    }
}

#[cfg(test)]
mod external_display_tests {
    use super::*;

    /// Every mode must produce at least one argument that decides the session
    /// size. A mode that emits nothing inherits FreeRDP's `1024x768` default,
    /// which is the shape of the bug this enum exists to fix.
    #[test]
    fn every_mode_sizes_the_session() {
        for mode in RdpDisplayMode::all() {
            let args = mode.freerdp_args(Some(&Resolution::new(1280, 1024)));
            assert!(
                !args.is_empty(),
                "{mode:?} left the session size to FreeRDP's default"
            );
        }
    }

    #[test]
    fn monitor_args_cover_every_selection() {
        use RdpDisplayMode::{AllMonitors, FitScreen, Fullscreen};
        // Current monitor: nothing added, FreeRDP decides.
        assert!(freerdp_monitor_args(Fullscreen, &[]).is_empty());
        // One monitor: no /multimon needed.
        assert_eq!(freerdp_monitor_args(Fullscreen, &[1]), ["/monitors:1"]);
        // Fit/custom size ignore /monitors: on their own, so they get /multimon.
        assert_eq!(
            freerdp_monitor_args(FitScreen, &[1]),
            ["/monitors:1", "/multimon"]
        );
        // Several: /multimon is required.
        assert_eq!(
            freerdp_monitor_args(FitScreen, &[0, 2]),
            ["/monitors:0,2", "/multimon"]
        );
        // All monitors already emits /multimon, so it is not repeated.
        assert_eq!(
            freerdp_monitor_args(AllMonitors, &[0, 2]),
            ["/monitors:0,2"]
        );
        // "All monitors" with no list stays the display mode's own /multimon.
        assert!(freerdp_monitor_args(AllMonitors, &[]).is_empty());
    }

    #[test]
    fn monitor_ids_parse_and_reject() {
        assert_eq!(parse_monitor_ids(""), Ok(vec![]));
        assert_eq!(parse_monitor_ids(" 0, 2,2 ,"), Ok(vec![0, 2]));
        assert_eq!(parse_monitor_ids("0,x"), Err("x".to_string()));
        assert_eq!(parse_monitor_ids("-1"), Err("-1".to_string()));
    }

    /// A connection saved before 0.25.0 has no `monitor_ids`; a default one
    /// writes none, so older versions read files from this one unchanged.
    #[test]
    fn monitor_ids_are_optional_in_both_directions() {
        let old: RdpConfig = serde_json::from_str(r#"{"external_display_mode":"fullscreen"}"#)
            .expect("a pre-0.25 RdpConfig must still load");
        assert!(old.monitor_ids.is_empty());
        assert!(
            !serde_json::to_string(&old)
                .expect("serialises")
                .contains("monitor_ids")
        );

        let chosen = RdpConfig {
            monitor_ids: vec![1, 2],
            ..RdpConfig::default()
        };
        let back: RdpConfig =
            serde_json::from_str(&serde_json::to_string(&chosen).expect("serialises"))
                .expect("round-trips");
        assert_eq!(back.monitor_ids, [1, 2]);
    }

    #[test]
    fn fit_to_screen_asks_for_the_whole_monitor() {
        // `/size:<p>%` with no `w`/`h` suffix applies to both dimensions.
        assert_eq!(
            RdpDisplayMode::FitScreen.freerdp_args(None),
            vec!["/size:100%".to_string()]
        );
    }

    #[test]
    fn custom_mode_uses_the_stored_resolution() {
        let args = RdpDisplayMode::Custom.freerdp_args(Some(&Resolution::new(3840, 2160)));
        assert_eq!(args, vec!["/w:3840".to_string(), "/h:2160".to_string()]);
    }

    /// A profile can carry `Custom` with no resolution — the CLI can write one,
    /// and so can a hand-edited `connections.toml`. Falling through to FreeRDP's
    /// own default would reintroduce a fixed small window.
    #[test]
    fn custom_mode_without_a_resolution_falls_back_to_the_screen() {
        assert_eq!(
            RdpDisplayMode::Custom.freerdp_args(None),
            vec!["/size:100%".to_string()]
        );
    }

    #[test]
    fn only_custom_mode_reads_a_stored_resolution() {
        for mode in RdpDisplayMode::all() {
            assert_eq!(
                mode.uses_stored_resolution(),
                *mode == RdpDisplayMode::Custom,
                "{mode:?} disagrees with its own freerdp_args"
            );
        }
    }

    /// The dropdown wraps these in `i18n()` at the call site, so the literals
    /// live here while the translation markers live in
    /// `rustconn/src/i18n_markers.rs` — `po/update-pot.sh` does not scan this
    /// crate. Renaming a label here without updating that file leaves the row
    /// untranslated in every locale, silently. Change them here first, then
    /// there.
    #[test]
    fn display_mode_labels_are_stable() {
        assert_eq!(RdpDisplayMode::FitScreen.display_name(), "Fit to screen");
        assert_eq!(RdpDisplayMode::Fullscreen.display_name(), "Fullscreen");
        assert_eq!(RdpDisplayMode::Custom.display_name(), "Custom resolution");
        assert_eq!(RdpDisplayMode::AllMonitors.display_name(), "All monitors");
    }

    #[test]
    fn display_mode_index_round_trips() {
        for mode in RdpDisplayMode::all() {
            assert_eq!(RdpDisplayMode::from_index(mode.index()), *mode);
        }
    }

    /// An out-of-range dropdown index must land on the default rather than on
    /// whichever variant happens to be first in the match.
    #[test]
    fn unknown_display_mode_index_is_the_default() {
        assert_eq!(RdpDisplayMode::from_index(99), RdpDisplayMode::default());
        assert_eq!(RdpDisplayMode::default(), RdpDisplayMode::FitScreen);
    }

    #[test]
    fn auto_scale_sends_no_dpi_override() {
        assert!(ScaleOverride::Auto.freerdp_scale_args(200).is_empty());
    }

    /// `Native` on an unscaled display resolves to 100%, which is already
    /// FreeRDP's default — saying it adds an argument that changes nothing.
    #[test]
    fn native_scale_on_an_unscaled_display_sends_nothing() {
        assert!(ScaleOverride::Native.freerdp_scale_args(100).is_empty());
    }

    #[test]
    fn native_scale_follows_the_compositor() {
        assert_eq!(
            ScaleOverride::Native.freerdp_scale_args(200),
            vec![
                "/scale-desktop:200".to_string(),
                "/scale-device:180".to_string()
            ]
        );
    }

    /// MS-RDPEDISP discards the desktop scale factor unless the device scale
    /// factor is exactly 100, 140 or 180, so the pair is always emitted together
    /// and the device value is always one of the three.
    #[test]
    fn device_scale_is_always_an_accepted_step() {
        for scale in ScaleOverride::all() {
            let args = scale.freerdp_scale_args(250);
            if args.is_empty() {
                continue;
            }
            let device = args
                .iter()
                .find_map(|arg| arg.strip_prefix("/scale-device:"))
                .expect("a desktop scale factor was sent without its device pair");
            let device: u16 = device.parse().expect("device scale must be numeric");
            assert!(
                FREERDP_DEVICE_SCALE_STEPS.contains(&device),
                "{scale:?} produced device scale {device}, which the server ignores"
            );
        }
    }

    /// The protocol caps the desktop scale factor at 500%; `Native` on an
    /// extreme compositor scale must be clamped rather than rejected wholesale.
    #[test]
    fn desktop_scale_is_clamped_to_the_protocol_ceiling() {
        let args = ScaleOverride::Native.freerdp_scale_args(900);
        assert!(
            args.contains(&format!("/scale-desktop:{FREERDP_MAX_SCALE_PERCENT}")),
            "expected the ceiling, got {args:?}"
        );
    }

    #[test]
    fn fixed_scale_steps_ignore_the_compositor() {
        // 125% is closer to the 140 step than to 100.
        assert_eq!(
            ScaleOverride::Scale125.freerdp_scale_args(100),
            vec![
                "/scale-desktop:125".to_string(),
                "/scale-device:140".to_string()
            ]
        );
    }
}

#[cfg(test)]
mod resolution_parse_tests {
    use super::*;

    #[test]
    fn parses_a_plain_resolution() {
        assert_eq!(
            Resolution::parse("2560x1440"),
            Some(Resolution::new(2560, 1440))
        );
    }

    #[test]
    fn accepts_an_uppercase_separator_and_surrounding_space() {
        assert_eq!(
            Resolution::parse(" 3840X2160 "),
            Some(Resolution::new(3840, 2160))
        );
    }

    /// A zero dimension is not a resolution any server can allocate, and it is
    /// what `"x1080"` and `"0x0"` would otherwise produce.
    #[test]
    fn rejects_values_that_are_not_two_positive_integers() {
        for bad in [
            "",
            "1920",
            "1920x",
            "x1080",
            "0x0",
            "1920x0",
            "-1x5",
            "1920*1080",
            "axb",
        ] {
            assert_eq!(Resolution::parse(bad), None, "{bad:?} was accepted");
        }
    }

    #[test]
    fn cli_display_mode_names_round_trip() {
        for mode in RdpDisplayMode::all() {
            assert_eq!(
                RdpDisplayMode::from_cli_name(mode.cli_name()),
                Some(*mode),
                "{mode:?} does not survive its own CLI name"
            );
        }
    }

    #[test]
    fn unknown_cli_display_mode_is_rejected() {
        assert_eq!(RdpDisplayMode::from_cli_name("fit-to-screen"), None);
    }
}

#[cfg(test)]
mod port_forward_socks_tests {
    use super::*;

    fn dynamic(local_port: u16) -> PortForward {
        PortForward {
            direction: PortForwardDirection::Dynamic,
            local_port,
            remote_host: String::new(),
            remote_port: 0,
        }
    }

    fn local(local_port: u16) -> PortForward {
        PortForward {
            direction: PortForwardDirection::Local,
            local_port,
            remote_host: "db".to_string(),
            remote_port: 5432,
        }
    }

    #[test]
    fn a_dynamic_forward_with_port_zero_is_a_random_socks_forward() {
        assert!(dynamic(0).is_random_dynamic());
        assert!(!dynamic(1080).is_random_dynamic());
        assert!(!local(0).is_random_dynamic());
    }

    #[test]
    fn display_summary_marks_an_auto_port() {
        assert_eq!(dynamic(0).display_summary(), "D auto (SOCKS)");
        assert_eq!(dynamic(1080).display_summary(), "D 1080 (SOCKS)");
    }

    #[test]
    fn assign_random_socks_ports_fills_only_the_zero_dynamic_forward() {
        let mut cfg = SshConfig {
            port_forwards: vec![local(5432), dynamic(0), dynamic(1080)],
            ..SshConfig::default()
        };
        assert!(cfg.has_random_socks_forward());

        // Deterministic picker standing in for find_free_port().
        let mut next = 40000u16;
        let assigned = cfg
            .assign_random_socks_ports::<std::convert::Infallible>(|| {
                let p = next;
                next += 1;
                Ok(p)
            })
            .unwrap();

        // The first (and here only zero) dynamic forward gets the first port.
        assert_eq!(assigned, Some(40000));
        // The explicit local and explicit dynamic ports are untouched.
        assert_eq!(cfg.port_forwards[0].local_port, 5432);
        assert_eq!(cfg.port_forwards[1].local_port, 40000);
        assert_eq!(cfg.port_forwards[2].local_port, 1080);
        // After assignment nothing is random anymore.
        assert!(!cfg.has_random_socks_forward());
    }

    #[test]
    fn assign_returns_none_when_there_is_no_random_forward() {
        let mut cfg = SshConfig {
            port_forwards: vec![local(5432), dynamic(1080)],
            ..SshConfig::default()
        };
        let assigned = cfg
            .assign_random_socks_ports::<std::convert::Infallible>(|| {
                unreachable!("no random forward")
            })
            .unwrap();
        assert_eq!(assigned, None);
    }

    #[test]
    fn socks_proxy_port_reports_a_concrete_port_only() {
        // Still the sentinel — no concrete port yet.
        let unresolved = SshConfig {
            port_forwards: vec![dynamic(0)],
            ..SshConfig::default()
        };
        assert_eq!(unresolved.socks_proxy_port(), None);

        // Explicit / already-assigned port is reported.
        let resolved = SshConfig {
            port_forwards: vec![dynamic(1080)],
            ..SshConfig::default()
        };
        assert_eq!(resolved.socks_proxy_port(), Some(1080));

        // No dynamic forward at all.
        let none = SshConfig {
            port_forwards: vec![local(5432)],
            ..SshConfig::default()
        };
        assert_eq!(none.socks_proxy_port(), None);
    }

    #[test]
    fn to_ssh_arg_brackets_an_ipv6_remote_host() {
        let forward = PortForward {
            direction: PortForwardDirection::Local,
            local_port: 8080,
            remote_host: "2001:db8::5".to_string(),
            remote_port: 80,
        };
        assert_eq!(forward.to_ssh_arg(), ["-L", "8080:[2001:db8::5]:80"]);
    }

    #[test]
    fn to_ssh_arg_renders_a_bare_d_flag_for_dynamic() {
        assert_eq!(dynamic(1080).to_ssh_arg(), vec!["-D", "1080"]);
    }
}

#[cfg(test)]
mod keep_alive_default_tests {
    use super::*;

    /// With nothing configured, the shared builder must still emit the keep-alive
    /// defaults, so CLI sessions and tunnels get them and not only the GUI
    /// terminal (#217). This is the case the defaults used to miss.
    #[test]
    fn build_command_args_emits_keep_alive_defaults() {
        let args = SshConfig::default().build_command_args();
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-o" && w[1] == "ServerAliveInterval=15")
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-o" && w[1] == "ServerAliveCountMax=3")
        );
    }

    /// An explicit connection value overrides the default.
    #[test]
    fn build_command_args_honours_configured_keep_alive() {
        let config = SshConfig {
            keep_alive_interval: Some(60),
            keep_alive_count_max: Some(5),
            ..SshConfig::default()
        };
        let args = config.build_command_args();
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-o" && w[1] == "ServerAliveInterval=60")
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-o" && w[1] == "ServerAliveCountMax=5")
        );
        assert!(
            !args.iter().any(|a| a == "ServerAliveInterval=15"),
            "the default must not be emitted alongside the configured value"
        );
    }

    /// A value set in custom_options wins and is not duplicated by the default.
    #[test]
    fn build_command_args_defers_to_custom_options() {
        let mut custom = std::collections::HashMap::new();
        custom.insert("ServerAliveInterval".to_string(), "30".to_string());
        let config = SshConfig {
            custom_options: custom,
            ..SshConfig::default()
        };
        let args = config.build_command_args();
        assert!(args.iter().any(|a| a == "ServerAliveInterval=30"));
        assert!(
            !args.iter().any(|a| a == "ServerAliveInterval=15"),
            "the default must not be emitted when custom_options sets the option"
        );
        // The count default still applies — only the interval was overridden.
        assert!(args.iter().any(|a| a == "ServerAliveCountMax=3"));
    }

    /// An empty `custom_options` value is the escape hatch for deferring to
    /// `~/.ssh/config`: it suppresses both the built-in default and the option
    /// itself, so nothing on the command line overrides the config file. Without
    /// it there was no way at all to honour a user's own `ServerAliveInterval`,
    /// because every route ends in a `-o`.
    #[test]
    fn an_empty_custom_option_defers_to_ssh_config() {
        let mut custom = std::collections::HashMap::new();
        custom.insert("ServerAliveInterval".to_string(), String::new());
        let config = SshConfig {
            custom_options: custom,
            ..SshConfig::default()
        };
        let args = config.build_command_args();

        assert!(
            !args.iter().any(|a| a.starts_with("ServerAliveInterval")),
            "the option must not reach the command line in any form"
        );
        // The other default is untouched — the hatch is per option.
        assert!(args.iter().any(|a| a == "ServerAliveCountMax=3"));
    }

    /// `-o Name=` is a syntax error to OpenSSH, so an empty custom option must
    /// never be emitted — whatever the option is.
    #[test]
    fn an_empty_custom_option_never_emits_a_bare_assignment() {
        let mut custom = std::collections::HashMap::new();
        custom.insert("Ciphers".to_string(), String::new());
        let config = SshConfig {
            custom_options: custom,
            ..SshConfig::default()
        };
        let args = config.build_command_args();

        assert!(
            !args.iter().any(|a| a == "Ciphers="),
            "an empty assignment would make ssh refuse to start"
        );
    }

    /// A default `ConnectTimeout` is emitted so a dead host fails fast instead
    /// of hanging the tab on the OS TCP timeout (the "jump-host connections
    /// hang" report). The keep-alive pair only bounds a stall after connect.
    #[test]
    fn build_command_args_emits_connect_timeout_default() {
        let args = SshConfig::default().build_command_args();
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-o" && w[1] == "ConnectTimeout=15"),
            "a default ConnectTimeout must bound the initial connect"
        );
    }

    /// A user's own `ConnectTimeout` in custom_options wins and suppresses the
    /// default, the same way the keep-alive defaults defer.
    #[test]
    fn build_command_args_defers_connect_timeout_to_custom_options() {
        let mut custom = std::collections::HashMap::new();
        custom.insert("ConnectTimeout".to_string(), "3".to_string());
        let config = SshConfig {
            custom_options: custom,
            ..SshConfig::default()
        };
        let args = config.build_command_args();
        assert!(args.iter().any(|a| a == "ConnectTimeout=3"));
        assert!(
            !args.iter().any(|a| a == "ConnectTimeout=15"),
            "the default must not be emitted alongside the user's value"
        );
    }

    #[test]
    fn rdp_server_os_round_trips_and_gates_the_windows_tools() {
        // Default is Auto, which keeps today's behaviour (Windows tools shown).
        assert_eq!(RdpServerOs::default(), RdpServerOs::Auto);
        assert!(RdpServerOs::Auto.shows_windows_tools());
        assert!(RdpServerOs::Windows.shows_windows_tools());
        // Only Linux hides them.
        assert!(!RdpServerOs::Linux.shows_windows_tools());

        // index <-> from_index is a stable round-trip for every variant, so the
        // dropdown order and the persisted value cannot drift apart.
        for os in RdpServerOs::all() {
            assert_eq!(RdpServerOs::from_index(os.index()), *os, "{os:?}");
        }
        // An out-of-range index falls back to Auto, never panics.
        assert_eq!(RdpServerOs::from_index(99), RdpServerOs::Auto);
    }

    #[test]
    fn a_vnc_profile_without_the_size_fields_fits_the_window() {
        // Q4: stored profiles, including `scaling = false` ones, get FitWindow.
        let config: VncConfig = toml::from_str("scaling = false\n").expect("old profile loads");
        assert_eq!(config.desktop_size, VncDesktopSize::FitWindow);
        assert_eq!(config.resolution, None);
        assert!(!config.scaling);
        assert_eq!(VncConfig::default().desktop_size, VncDesktopSize::FitWindow);
    }

    #[test]
    fn vnc_desktop_size_round_trips_through_toml_and_json() {
        let config = VncConfig {
            desktop_size: VncDesktopSize::Fixed,
            resolution: Some(Resolution::new(720, 1280)),
            ..VncConfig::default()
        };
        let toml_text = toml::to_string(&config).expect("serializes");
        assert!(
            toml_text.contains("desktop_size = \"fixed\""),
            "{toml_text}"
        );
        let from_toml: VncConfig = toml::from_str(&toml_text).expect("round-trips");
        assert_eq!(from_toml, config);
        let json = serde_json::to_string(&config).expect("serializes");
        let from_json: VncConfig = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(from_json, config);
    }

    #[test]
    fn vnc_desktop_size_index_and_cli_name_round_trip() {
        for mode in VncDesktopSize::all() {
            assert_eq!(VncDesktopSize::from_index(mode.index()), *mode);
        }
        assert_eq!(VncDesktopSize::from_index(99), VncDesktopSize::FitWindow);
        assert_eq!(
            VncDesktopSize::from_cli_name("Fit-Window"),
            Some(VncDesktopSize::FitWindow)
        );
        assert_eq!(
            VncDesktopSize::from_cli_name("fixed"),
            Some(VncDesktopSize::Fixed)
        );
        assert_eq!(
            VncDesktopSize::from_cli_name("server"),
            Some(VncDesktopSize::Server)
        );
        assert_eq!(VncDesktopSize::from_cli_name("huge"), None);
    }

    /// `i18n(display_name())` cannot be followed by xgettext; the labels are
    /// extracted from `rustconn/src/i18n_markers.rs`, so they must not drift.
    #[test]
    fn vnc_desktop_size_labels_are_stable() {
        let labels: Vec<_> = VncDesktopSize::all()
            .iter()
            .map(|mode| mode.display_name())
            .collect();
        assert_eq!(labels, ["Fit to window", "Fixed size", "Server size"]);
    }
}
