//! Optional embedded VNC client integration boundary
//!
//! A headless build keeps this module as an availability boundary and the
//! [`VncTransport`] a launch reports, nothing more. The
//! `vnc-rs` runtime, VNC config, events, and client types are compiled only with
//! the `vnc-embedded` feature.
//!
//! # Architecture
//!
//! The VNC client runs in a background tokio task and communicates with the
//! GUI through channels:
//! - `VncEvent` channel: framebuffer updates, resolution changes, etc.
//! - `VncCommand` channel: keyboard/mouse input, disconnect requests

#[cfg(feature = "vnc-embedded")]
mod client;
#[cfg(feature = "vnc-embedded")]
mod config;
#[cfg(feature = "vnc-embedded")]
mod error;
#[cfg(feature = "vnc-embedded")]
mod event;

#[cfg(feature = "vnc-embedded")]
pub use client::{VncClient, VncCommandSender, VncEventReceiver, VncVisibility};
#[cfg(feature = "vnc-embedded")]
pub use config::{VncClientConfig, VncEncoding};
#[cfg(feature = "vnc-embedded")]
pub use error::VncClientError;
#[cfg(feature = "vnc-embedded")]
pub use event::{VncClientCommand, VncClientEvent, VncRect};

/// How a VNC connection reaches its server.
///
/// Outside the `vnc-embedded` gate: the GUI passes it for the external viewer
/// path too, which a build without the embedded client still has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum VncTransport {
    /// Straight to `host:port`, in the clear unless the server negotiates
    /// encryption.
    #[default]
    Direct,
    /// Through RustConn's SSH tunnel (jump host): `host:port` is the tunnel's
    /// local end and the traffic is encrypted to the jump host.
    SshTunnel,
}

/// Check if embedded VNC support is available
#[must_use]
pub const fn is_embedded_vnc_available() -> bool {
    cfg!(feature = "vnc-embedded")
}
