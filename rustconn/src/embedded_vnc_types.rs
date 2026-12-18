//! Type definitions for embedded VNC widget
//!
//! This module contains types, enums, and helper structs used by the embedded VNC widget.

use rustconn_core::models::{ScaleOverride, VncDesktopSize};
use thiserror::Error;

/// Error type for embedded VNC operations
#[derive(Debug, Error, Clone)]
pub enum EmbeddedVncError {
    /// Wayland subsurface creation failed
    #[error("Wayland subsurface creation failed: {0}")]
    SubsurfaceCreation(String),

    /// VNC client initialization failed
    #[error("VNC client initialization failed: {0}")]
    VncClientInit(String),

    /// Connection to VNC server failed
    #[error("Connection failed: {0}")]
    Connection(String),

    /// Native VNC client is not available, falling back to external mode
    #[error("Native VNC client not available, falling back to external mode")]
    NativeVncNotAvailable,

    /// Input forwarding error
    #[error("Input forwarding error: {0}")]
    InputForwarding(String),

    /// Resize handling error
    #[error("Resize handling error: {0}")]
    ResizeError(String),

    /// Authentication failed
    #[error("Authentication failed: {0}")]
    AuthenticationFailed(String),
}

/// Connection state for embedded VNC widget
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VncConnectionState {
    /// Not connected
    #[default]
    Disconnected,
    /// Connection in progress
    Connecting,
    /// Connected and rendering
    Connected,
    /// Connection error occurred
    Error,
}

impl std::fmt::Display for VncConnectionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disconnected => write!(f, "Disconnected"),
            Self::Connecting => write!(f, "Connecting"),
            Self::Connected => write!(f, "Connected"),
            Self::Error => write!(f, "Error"),
        }
    }
}

/// Whether a user-initiated input command may reach the remote VNC session.
///
/// The single gate shared by every input path — the keyboard, mouse and wheel
/// handlers and the toolbar Paste / Ctrl+Alt+Del buttons — so "View Only"
/// blocks the same set of channels everywhere instead of each handler
/// re-deriving it. Not embedded, or not connected, sends nothing; `view_only`
/// suppresses the operator's own input while inbound clipboard sync is allowed.
#[must_use]
pub(crate) fn input_allowed(embedded: bool, state: VncConnectionState, view_only: bool) -> bool {
    embedded && state == VncConnectionState::Connected && !view_only
}

/// VNC connection configuration
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "VNC protocol config has natural boolean flags"
)]
pub struct VncConfig {
    /// Target hostname or IP address
    pub host: String,
    /// Target port (default: 5900)
    pub port: u16,
    /// Password for authentication (stored securely, zeroized on drop)
    pub password: Option<secrecy::SecretString>,
    /// Desired width in pixels
    pub width: u32,
    /// Desired height in pixels
    pub height: u32,
    /// Encoding preference (e.g., "tight", "zrle", "raw")
    pub encoding: Option<String>,
    /// Quality level (0-9, higher is better quality)
    pub quality: Option<u8>,
    /// Compression level (0-9, higher is more compression)
    pub compression: Option<u8>,
    /// Enable clipboard sharing
    pub clipboard_enabled: bool,
    /// View only mode (no input forwarding)
    pub view_only: bool,
    /// Display scale override for embedded mode
    pub scale_override: ScaleOverride,
    /// Additional VNC viewer arguments
    pub extra_args: Vec<String>,
    /// Show local mouse cursor over embedded viewer (disable to avoid double cursor)
    pub show_local_cursor: bool,
    /// Accept untrusted TLS certificates (for VeNCrypt connections)
    pub accept_certificate: bool,
    /// Explicit VNC viewer binary for external mode. `None` auto-detects.
    /// An unavailable choice falls back to auto-detection (issue #340).
    pub vnc_viewer_override: Option<String>,
    /// Enable Multipath TCP for the embedded VNC connection.
    /// Uses multiple network paths for seamless mobility and bandwidth aggregation.
    /// Requires kernel MPTCP support (Linux 5.6+). Falls back to regular TCP.
    pub mptcp: bool,
    /// How the server's desktop is sized (`width`/`height` apply to `Fixed`)
    pub desktop_size: VncDesktopSize,
    /// How the connection reaches the server. Through RustConn's SSH tunnel,
    /// `host:port` is the tunnel's local end.
    pub transport: rustconn_core::vnc_client::VncTransport,
}

impl VncConfig {
    /// Creates a new VNC configuration with default settings
    #[must_use]
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: 5900,
            password: None,
            width: 1280,
            height: 720,
            encoding: None,
            quality: None,
            compression: None,
            clipboard_enabled: true,
            view_only: false,
            scale_override: ScaleOverride::default(),
            extra_args: Vec::new(),
            show_local_cursor: true,
            accept_certificate: false,
            vnc_viewer_override: None,
            mptcp: false,
            desktop_size: VncDesktopSize::default(),
            transport: rustconn_core::vnc_client::VncTransport::Direct,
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
        self.password = Some(secrecy::SecretString::new(password.into().into()));
        self
    }

    /// Sets the resolution
    #[must_use]
    pub const fn with_resolution(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Sets the encoding preference
    #[must_use]
    pub fn with_encoding(mut self, encoding: impl Into<String>) -> Self {
        self.encoding = Some(encoding.into());
        self
    }

    /// Sets the quality level (0-9)
    #[must_use]
    pub const fn with_quality(mut self, quality: u8) -> Self {
        self.quality = Some(if quality > 9 { 9 } else { quality });
        self
    }

    /// Sets the compression level (0-9)
    #[must_use]
    pub const fn with_compression(mut self, compression: u8) -> Self {
        self.compression = Some(if compression > 9 { 9 } else { compression });
        self
    }

    /// Enables or disables clipboard sharing
    #[must_use]
    pub const fn with_clipboard(mut self, enabled: bool) -> Self {
        self.clipboard_enabled = enabled;
        self
    }

    /// Enables or disables view-only mode
    #[must_use]
    pub const fn with_view_only(mut self, view_only: bool) -> Self {
        self.view_only = view_only;
        self
    }

    /// Adds extra VNC viewer arguments
    #[must_use]
    pub fn with_extra_args(mut self, args: Vec<String>) -> Self {
        self.extra_args = args;
        self
    }

    /// Returns the VNC display number (port - 5900)
    #[must_use]
    pub fn display_number(&self) -> i32 {
        if self.port >= 5900 && self.port < 6000 {
            i32::from(self.port) - 5900
        } else {
            -1 // Use raw port
        }
    }
}

/// Callback type for state change notifications
pub type StateCallback = Box<dyn Fn(VncConnectionState) + 'static>;

/// Callback type for error notifications
pub type ErrorCallback = Box<dyn Fn(&str) + 'static>;

/// Callback type for frame update notifications
pub type FrameCallback = Box<dyn Fn(u32, u32, u32, u32) + 'static>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_input_allowed_gate() {
        // Not connected, or not embedded: nothing is sent regardless of view-only.
        assert!(!input_allowed(
            true,
            VncConnectionState::Disconnected,
            false
        ));
        assert!(!input_allowed(true, VncConnectionState::Connecting, false));
        assert!(!input_allowed(false, VncConnectionState::Connected, false));
        // Connected + embedded + not view-only: input flows.
        assert!(input_allowed(true, VncConnectionState::Connected, false));
        // View Only suppresses the operator's own input.
        assert!(!input_allowed(true, VncConnectionState::Connected, true));
    }
}
