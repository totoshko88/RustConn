//! VNC client configuration

use secrecy::SecretString;
use serde::{Deserialize, Serialize};

use super::VncTransport;

/// Configuration for VNC client connection
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VncClientConfig {
    /// Target hostname or IP address
    pub host: String,

    /// Target port (default: 5900)
    pub port: u16,

    /// Password for authentication (if required)
    #[serde(skip)]
    pub password: Option<SecretString>,

    /// Preferred pixel format
    pub pixel_format: PixelFormat,

    /// Preferred encodings in order of preference
    pub encodings: Vec<VncEncoding>,

    /// Allow shared session (multiple clients)
    pub shared: bool,

    /// View-only mode (no input forwarding)
    pub view_only: bool,

    /// Connection timeout in seconds
    pub timeout_secs: u64,

    /// Enable Multipath TCP for the embedded VNC connection.
    /// Uses multiple network paths for seamless mobility and bandwidth aggregation.
    /// Requires kernel MPTCP support (Linux 5.6+). Falls back to regular TCP.
    #[serde(default)]
    pub mptcp: bool,
    /// How the connection reaches the server. Set by the caller that raised
    /// the tunnel, never guessed from the address.
    #[serde(default)]
    pub transport: VncTransport,
}

impl Default for VncClientConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 5900,
            password: None,
            pixel_format: PixelFormat::Bgra,
            // Tight is offered first: its JPEG sub-encoding is the most
            // efficient for photographic content and is now decoded to BGRA
            // (see client.rs::decode_jpeg_to_bgra). ZRLE/CopyRect/Raw remain
            // as fallbacks the server can pick from.
            // Pseudo-encodings follow data encodings per RFB convention:
            // CursorPseudo makes the server send cursor shape updates instead
            // of drawing the pointer into the framebuffer (required on Wayland
            // where the compositor does not composite the hardware cursor).
            // DesktopSizePseudo enables dynamic resolution change notifications;
            // ExtendedDesktopSizePseudo is what lets the client ask for a new
            // size (`SetDesktopSize`) on TigerVNC/Xvnc servers.
            encodings: vec![
                VncEncoding::Tight,
                VncEncoding::Zrle,
                VncEncoding::CopyRect,
                VncEncoding::Raw,
                VncEncoding::CursorPseudo,
                VncEncoding::DesktopSizePseudo,
                VncEncoding::ExtendedDesktopSizePseudo,
            ],
            shared: true,
            view_only: false,
            timeout_secs: 30,
            mptcp: false,
            transport: VncTransport::Direct,
        }
    }
}

impl VncClientConfig {
    /// Creates a new configuration with the specified host
    #[must_use]
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            ..Default::default()
        }
    }

    /// Sets the port
    #[must_use]
    pub const fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Sets the password
    #[must_use]
    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(SecretString::from(password.into()));
        self
    }

    /// Sets view-only mode
    #[must_use]
    pub const fn with_view_only(mut self, view_only: bool) -> Self {
        self.view_only = view_only;
        self
    }

    /// Sets shared session mode
    #[must_use]
    pub const fn with_shared(mut self, shared: bool) -> Self {
        self.shared = shared;
        self
    }

    /// Moves the named encoding to the front of the offered list.
    ///
    /// A name the embedded client does not implement (e.g. `"hextile"`, or
    /// anything stored by an older version) changes nothing: the default list
    /// stays, it is never an error. Returns whether the list was changed.
    pub fn prefer_encoding(&mut self, name: &str) -> bool {
        let Some(preferred) = VncEncoding::from_name(name) else {
            return false;
        };
        self.encodings.retain(|e| *e != preferred);
        self.encodings.insert(0, preferred);
        true
    }

    /// Whether the connection goes over the network in the clear: it does
    /// unless the caller said it runs through an SSH tunnel. A loopback
    /// `host` alone says nothing, it may be a local VNC server.
    #[must_use]
    pub const fn is_sent_in_the_clear(&self) -> bool {
        matches!(self.transport, VncTransport::Direct)
    }

    /// Returns the server address as "host:port"
    #[must_use]
    pub fn server_address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// Pixel format for VNC framebuffer
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PixelFormat {
    /// BGRA format (blue, green, red, alpha) - native for most displays
    #[default]
    Bgra,
    /// RGBA format (red, green, blue, alpha)
    Rgba,
    /// RGB format (red, green, blue) - no alpha
    Rgb,
}

/// VNC encoding types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VncEncoding {
    /// Raw encoding (uncompressed)
    Raw,
    /// `CopyRect` encoding (copy rectangle from another location)
    CopyRect,
    /// Tight encoding (compressed)
    Tight,
    /// ZRLE encoding (Zlib Run-Length Encoding)
    Zrle,
    /// Cursor pseudo-encoding (RFB -239): server sends cursor shape separately
    /// instead of drawing it into the framebuffer. Required for Wayland sessions
    /// where the compositor does not composite the hardware cursor into the
    /// captured surface.
    CursorPseudo,
    /// Desktop-size pseudo-encoding (RFB -223): server notifies about resolution
    /// changes instead of disconnecting. Enables dynamic resize.
    DesktopSizePseudo,
    /// Extended desktop-size pseudo-encoding (RFB -308). The server reports its
    /// screen layout with it and answers `SetDesktopSize` requests; offering it
    /// is what lets the client ask for a new desktop size (`client.rs`,
    /// `DesktopResize`).
    ExtendedDesktopSizePseudo,
}

impl VncEncoding {
    /// Maps a user-facing encoding name to an encoding the embedded client can
    /// negotiate. `None` for names it does not implement.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "tight" => Some(Self::Tight),
            "zrle" => Some(Self::Zrle),
            "copyrect" => Some(Self::CopyRect),
            "raw" => Some(Self::Raw),
            "cursor" => Some(Self::CursorPseudo),
            "desktopsize" => Some(Self::DesktopSizePseudo),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret;

    use super::*;

    // Only the caller's word makes a connection tunnelled; the tunnel's
    // 127.0.0.1 address does not.
    #[test]
    fn only_a_tunnel_the_caller_names_is_not_in_the_clear() {
        let loopback = VncClientConfig::new("127.0.0.1").with_port(41_234);
        assert!(loopback.is_sent_in_the_clear());
        let mut tunnelled = loopback;
        tunnelled.transport = VncTransport::SshTunnel;
        assert!(!tunnelled.is_sent_in_the_clear());
        assert!(VncClientConfig::new("vnc.example.com").is_sent_in_the_clear());
    }

    #[test]
    fn test_config_builder() {
        let config = VncClientConfig::new("192.168.1.100")
            .with_port(5901)
            .with_password("secret")
            .with_view_only(true)
            .with_shared(false);

        assert_eq!(config.host, "192.168.1.100");
        assert_eq!(config.port, 5901);
        assert_eq!(
            config.password.as_ref().map(ExposeSecret::expose_secret),
            Some("secret")
        );
        assert!(config.view_only);
        assert!(!config.shared);
    }

    #[test]
    fn test_server_address() {
        let config = VncClientConfig::new("localhost").with_port(5900);
        assert_eq!(config.server_address(), "localhost:5900");
    }

    #[test]
    fn test_default_encodings() {
        let config = VncClientConfig::default();
        // Tight is offered first now that its JPEG sub-encoding is decoded to
        // BGRA; ZRLE/CopyRect/Raw remain as fallbacks.
        assert_eq!(config.encodings.first(), Some(&VncEncoding::Tight));
        assert!(config.encodings.contains(&VncEncoding::Zrle));
        assert!(config.encodings.contains(&VncEncoding::Raw));
        // Pseudo-encodings required for Wayland cursor and dynamic resize
        assert!(config.encodings.contains(&VncEncoding::CursorPseudo));
        assert!(config.encodings.contains(&VncEncoding::DesktopSizePseudo));
        assert!(
            config
                .encodings
                .contains(&VncEncoding::ExtendedDesktopSizePseudo)
        );
    }

    #[test]
    fn a_known_encoding_moves_to_the_front() {
        let mut config = VncClientConfig::default();
        assert!(config.prefer_encoding(" ZRLE "));
        assert_eq!(config.encodings.first(), Some(&VncEncoding::Zrle));
        let count = config
            .encodings
            .iter()
            .filter(|e| **e == VncEncoding::Zrle)
            .count();
        assert_eq!(count, 1, "no duplicate");
    }

    #[test]
    fn an_unknown_encoding_keeps_the_default_list() {
        for name in ["hextile", "", "nonsense", "auto"] {
            let mut config = VncClientConfig::default();
            assert!(!config.prefer_encoding(name), "{name}");
            assert_eq!(config.encodings, VncClientConfig::default().encodings);
        }
    }
}
