//! Client detection utilities for protocol handlers
//!
//! This module provides functionality to detect installed protocol clients
//! (SSH, RDP, VNC) and retrieve their version information.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::component_spec::{self as spec, ComponentSpec, ComponentStatus, InstallPlatform, Probe};

/// Information about a detected protocol client
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// Display name of the client (e.g., "OpenSSH", "`FreeRDP`")
    pub name: String,
    /// Path to the client binary, if found
    pub path: Option<PathBuf>,
    /// Version string extracted from the client
    pub version: Option<String>,
    /// Whether the client is installed and accessible
    pub installed: bool,
    /// Installation hint for missing clients
    pub install_hint: Option<String>,
    /// Minimum required version for compatibility (if known)
    pub min_version: Option<&'static str>,
    /// Whether the detected version meets the minimum requirement
    pub version_compatible: bool,
}

impl ClientInfo {
    /// Creates a new `ClientInfo` for an installed client
    #[must_use]
    pub fn installed(name: impl Into<String>, path: PathBuf, version: Option<String>) -> Self {
        Self {
            name: name.into(),
            path: Some(path),
            version,
            installed: true,
            install_hint: None,
            min_version: None,
            version_compatible: true,
        }
    }

    /// Creates a new `ClientInfo` for a missing client
    #[must_use]
    pub fn not_installed(name: impl Into<String>, install_hint: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            path: None,
            version: None,
            installed: false,
            install_hint: Some(install_hint.into()),
            min_version: None,
            version_compatible: false,
        }
    }

    /// Checks if the detected version meets the minimum requirement.
    ///
    /// Returns `true` if no minimum version is set, or if the detected
    /// version is greater than or equal to the minimum.
    #[must_use]
    pub fn check_version_compatible(&self) -> bool {
        version_meets_minimum(self.version.as_deref(), self.min_version)
    }

    /// Sets the minimum version requirement and updates compatibility.
    #[must_use]
    pub fn with_min_version(mut self, min: &'static str) -> Self {
        self.min_version = Some(min);
        self.version_compatible = self.check_version_compatible();
        self
    }
}

/// Whether `version` meets `min`: true without a minimum or with an unparsable
/// minimum, false when the detected version is missing or unparsable.
pub(super) fn version_meets_minimum(version: Option<&str>, min: Option<&str>) -> bool {
    let Some(min_str) = min else {
        return true;
    };
    let Some(detected) = version else {
        return false;
    };
    let Some(min_ver) = parse_semver(min_str) else {
        return true;
    };
    let Some(det_ver) = parse_semver(detected) else {
        return false;
    };
    det_ver >= min_ver
}

/// Result of detecting all protocol clients
#[derive(Debug, Clone)]
pub struct ClientDetectionResult {
    /// SSH client information
    pub ssh: ClientInfo,
    /// RDP client information
    pub rdp: ClientInfo,
    /// VNC client information
    pub vnc: ClientInfo,
    /// SPICE client information
    pub spice: ClientInfo,
    /// Telnet client information
    pub telnet: ClientInfo,
    /// Waypipe (Wayland application forwarding) information
    pub waypipe: ClientInfo,
}

impl ClientDetectionResult {
    /// Detects all protocol clients
    #[must_use]
    pub fn detect_all() -> Self {
        Self {
            ssh: detect_ssh_client(),
            rdp: detect_rdp_client(),
            vnc: detect_vnc_client(),
            spice: detect_spice_client(),
            telnet: detect_telnet_client(),
            waypipe: detect_waypipe(),
        }
    }

    /// Returns a cached result if available and fresh (< 5 minutes),
    /// otherwise runs full detection and caches the result.
    #[must_use]
    pub fn detect_cached() -> Self {
        Self::detect_with_cache(false)
    }

    /// Runs full detection now, ignoring the cache, and stores the result so
    /// later [`detect_cached`](Self::detect_cached) calls see it.
    #[must_use]
    pub fn refresh_cached() -> Self {
        Self::detect_with_cache(true)
    }

    fn detect_with_cache(force: bool) -> Self {
        static CACHE: OnceLock<Mutex<Option<(ClientDetectionResult, Instant)>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(None));

        let mut guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !force
            && let Some((ref result, ref ts)) = *guard
            && ts.elapsed() < Duration::from_mins(5)
        {
            return result.clone();
        }
        let result = Self::detect_all();
        *guard = Some((result.clone(), Instant::now()));
        result
    }
}

/// Result of detecting all Zero Trust CLI clients
#[derive(Debug, Clone)]
pub struct ZeroTrustDetectionResult {
    /// AWS CLI (SSM)
    pub aws: ClientInfo,
    /// Google Cloud CLI
    pub gcloud: ClientInfo,
    /// Azure CLI
    pub azure: ClientInfo,
    /// OCI CLI
    pub oci: ClientInfo,
    /// Cloudflare CLI
    pub cloudflared: ClientInfo,
    /// Teleport CLI
    pub teleport: ClientInfo,
    /// Tailscale CLI
    pub tailscale: ClientInfo,
    /// Boundary CLI
    pub boundary: ClientInfo,
    /// Hoop.dev CLI
    pub hoop: ClientInfo,
}

impl ZeroTrustDetectionResult {
    /// Detects all Zero Trust CLI clients
    #[must_use]
    pub fn detect_all() -> Self {
        Self {
            aws: detect_aws_cli(),
            gcloud: detect_gcloud_cli(),
            azure: detect_azure_cli(),
            oci: detect_oci_cli(),
            cloudflared: detect_cloudflared(),
            teleport: detect_teleport(),
            tailscale: detect_tailscale(),
            boundary: detect_boundary(),
            hoop: detect_hoop(),
        }
    }

    /// Returns all clients as a vector for iteration
    #[must_use]
    pub fn as_vec(&self) -> Vec<&ClientInfo> {
        vec![
            &self.aws,
            &self.gcloud,
            &self.azure,
            &self.oci,
            &self.cloudflared,
            &self.teleport,
            &self.tailscale,
            &self.boundary,
            &self.hoop,
        ]
    }
}

/// Detects the SSH client on the system
///
/// Checks for the `ssh` binary and extracts version information using `ssh -V`.
#[must_use]
pub fn detect_ssh_client() -> ClientInfo {
    detect_spec(&spec::SSH)
}

/// External FreeRDP clients in the order they are tried in a Wayland session.
///
/// The SDL3 client first: FreeRDP upstream has deprecated the wlfreerdp client
/// in favour of it (issue #340). The X11 clients (through XWayland) come next,
/// and the deprecated `wlfreerdp` comes **last**: upstream no longer maintains
/// it and it SIGSEGVs in `freerdp_disconnect` against KDE KRdp (issue #366),
/// so a working XWayland client is preferred over it when SDL is not installed.
/// `sdl-freerdp` and the unsuffixed names are what the Flatpak, upstream builds
/// and FreeRDP 2 install.
pub const FREERDP_WAYLAND_FIRST: &[&str] = &[
    "sdl-freerdp3",
    "sdl-freerdp",
    "xfreerdp3",
    "xfreerdp",
    "wlfreerdp3",
    "wlfreerdp",
];

/// External FreeRDP clients in the order they are tried in an X11 session.
pub const FREERDP_X11_FIRST: &[&str] = &[
    "xfreerdp3",
    "xfreerdp",
    "sdl-freerdp3",
    "sdl-freerdp",
    "wlfreerdp3",
    "wlfreerdp",
];

/// Whether the desktop session is Wayland: `XDG_SESSION_TYPE=wayland`, or a
/// `WAYLAND_DISPLAY` to connect to.
#[must_use]
pub fn is_wayland_session() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|session| session == "wayland")
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// The external FreeRDP clients in the order they are tried in this session.
///
/// The one list both the launcher and [`detect_rdp_client`] walk, so the client
/// reported as installed is the client that gets launched. They used to keep
/// separate lists, which disagreed on where `wlfreerdp` and `xfreerdp3` go and
/// ignored X11 sessions altogether.
#[must_use]
pub fn freerdp_launch_order() -> &'static [&'static str] {
    // macOS has no X11 display by default, so an X11 `xfreerdp` opens no window
    // (`xf_setup_x11: failed to open display`, exit 136) and must never be the
    // first choice there; the SDL client renders in its own native window. The
    // SDL-first order is the one `FREERDP_WAYLAND_FIRST` already encodes, so it
    // is reused here rather than duplicated. `is_wayland_session` is false on
    // macOS, which would otherwise select the X11-first order.
    if cfg!(target_os = "macos") {
        return FREERDP_WAYLAND_FIRST;
    }
    if is_wayland_session() {
        FREERDP_WAYLAND_FIRST
    } else {
        FREERDP_X11_FIRST
    }
}

/// Picks the FreeRDP client for a launch outside the GUI: the connection's
/// pinned client when it is installed, otherwise the first installed one in
/// [`freerdp_launch_order`].
///
/// The GUI launcher resolves the same way and also probes a Flatpak host. A
/// pinned client that is not installed is skipped with a warning, as it is
/// there. `None` when no FreeRDP client is installed at all.
#[must_use]
pub fn resolve_freerdp_client(pinned: Option<&str>) -> Option<String> {
    if let Some(name) = pinned.map(str::trim).filter(|name| !name.is_empty()) {
        if crate::which::is_available(name) {
            return Some(name.to_string());
        }
        tracing::warn!(
            protocol = "rdp",
            client = %name,
            "Configured FreeRDP client is not available — falling back to auto-detection"
        );
    }
    freerdp_launch_order()
        .iter()
        .copied()
        .find(|binary| crate::which::is_available(binary))
        .map(str::to_string)
}

/// Detects the RDP client on the system
///
/// Checks the FreeRDP clients in [`freerdp_launch_order`], then rdesktop, and
/// extracts version information. In a Wayland session that is sdl-freerdp3 >
/// sdl-freerdp > xfreerdp3 > xfreerdp > wlfreerdp3 > wlfreerdp; in an X11
/// session the X11 clients come first.
#[must_use]
pub fn detect_rdp_client() -> ClientInfo {
    for binary in freerdp_launch_order() {
        if let Some(candidate) = spec::FREERDP.binary(binary)
            && let Some(info) = detect_binary(&spec::FREERDP, candidate)
        {
            return info;
        }
    }

    // Try rdesktop as legacy fallback
    if let Some(info) = detect_binaries(&spec::RDESKTOP) {
        return info;
    }

    // macOS: a FreeRDP CLI installed via Homebrew resolves through the extended
    // PATH above; a GUI FreeRDP shipped as an `.app` does not. Probe the bundle.
    if let Some(info) = try_detect_macos_app("FreeRDP 3", RDP_CLIENT_BUNDLES, &["--version"]) {
        return info.with_min_version("3.0.0");
    }

    not_installed(&spec::FREERDP)
}

/// RDP clients installed as macOS `.app` bundles.
///
/// FreeRDP's SDL client ships as `SDL-freerdp.app` on some macOS builds; the
/// executable name varies, so the common forms are listed.
const RDP_CLIENT_BUNDLES: &[(&str, &str)] = &[
    ("FreeRDP.app", "freerdp"),
    ("SDL-freerdp.app", "sdl-freerdp"),
    ("wlfreerdp.app", "wlfreerdp"),
];

/// Detects the VNC client on the system
///
/// Checks for various VNC viewer binaries and extracts version information.
/// Supported viewers: vncviewer (TigerVNC/TightVNC), gvncviewer, xvnc4viewer, vinagre, remmina, krdc
#[must_use]
pub fn detect_vnc_client() -> ClientInfo {
    if let Some(info) = detect_binaries(&spec::VNC_VIEWER) {
        return info;
    }

    // macOS: RealVNC/TigerVNC ship as `.app` bundles, not PATH binaries.
    if let Some(info) = try_detect_macos_app("VNC Viewer", VNC_VIEWER_BUNDLES, &["-h"]) {
        return info;
    }

    not_installed(&spec::VNC_VIEWER)
}

/// VNC viewers installed as macOS `.app` bundles.
///
/// RealVNC's "VNC Viewer.app" and TigerVNC's "TigerVNC Viewer.app" are the
/// common macOS forms; the executable name inside each differs from the bundle
/// stem, so both are given.
const VNC_VIEWER_BUNDLES: &[(&str, &str)] = &[
    ("VNC Viewer.app", "vncviewer"),
    ("TigerVNC Viewer.app", "TigerVNC Viewer"),
    ("Screen Sharing.app", "Screen Sharing"),
];

/// Detects the SPICE client on the system
///
/// Checks for `remote-viewer` binary (from virt-viewer package).
#[must_use]
pub fn detect_spice_client() -> ClientInfo {
    if let Some(info) = detect_binaries(&spec::SPICE) {
        return info;
    }
    // macOS: virt-viewer ships as `RemoteViewer.app`, not a PATH binary.
    if let Some(info) = try_detect_macos_app("remote-viewer", SPICE_CLIENT_BUNDLES, &["--version"])
    {
        return info;
    }
    not_installed(&spec::SPICE)
}

/// SPICE viewers installed as macOS `.app` bundles (virt-viewer's macOS build).
const SPICE_CLIENT_BUNDLES: &[(&str, &str)] = &[
    ("RemoteViewer.app", "RemoteViewer"),
    ("virt-viewer.app", "remote-viewer"),
];

/// Detects the installed Telnet client
pub fn detect_telnet_client() -> ClientInfo {
    detect_spec(&spec::TELNET)
}

/// Returns the path to the first available VNC viewer
///
/// This function checks for VNC viewers in order of preference and returns
/// the path to the first one found. Returns `None` if no viewer is installed.
///
/// # Returns
/// `Some(PathBuf)` with the path to the VNC viewer binary, or `None` if not found
#[must_use]
pub fn detect_vnc_viewer_path() -> Option<PathBuf> {
    spec::VNC_VIEWER
        .binaries
        .iter()
        .find_map(|viewer| which_binary(viewer.name))
        // macOS: RealVNC/TigerVNC are `.app` bundles, not PATH binaries.
        .or_else(|| crate::which::find_macos_app(VNC_VIEWER_BUNDLES))
}

/// Returns the name of the first available VNC viewer
///
/// This function checks for VNC viewers in order of preference and returns
/// the binary name of the first one found. Returns `None` if no viewer is installed.
///
/// # Returns
/// `Some(String)` with the VNC viewer binary name, or `None` if not found
#[must_use]
pub fn detect_vnc_viewer_name() -> Option<String> {
    spec::VNC_VIEWER
        .binaries
        .iter()
        .find(|viewer| which_binary(viewer.name).is_some())
        .map(|viewer| viewer.name.to_string())
        // macOS: fall back to the `.app` bundle's full executable path, which
        // the launcher runs directly (a bare name would not resolve there).
        .or_else(|| {
            crate::which::find_macos_app(VNC_VIEWER_BUNDLES)
                .and_then(|p| p.into_os_string().into_string().ok())
        })
}

/// Returns the VNC viewers that are actually installed, in preference order.
///
/// Seeds the connection editor's "VNC viewer" dropdown, so an unavailable
/// choice is never offered. Only local `PATH` binaries are listed — the macOS
/// `.app` bundles are resolved by name at launch, not enumerated here.
#[must_use]
pub fn available_vnc_viewers() -> Vec<String> {
    spec::VNC_VIEWER
        .binaries
        .iter()
        .filter(|viewer| which_binary(viewer.name).is_some())
        .map(|viewer| viewer.name.to_string())
        .collect()
}

/// Resolves which VNC viewer to launch, honouring an explicit override.
///
/// When `override_name` is set and the named viewer is on the local `PATH`, it
/// wins. An override that is not installed is dropped with a warning and the
/// usual auto-detection ([`detect_vnc_viewer_name`]) takes over — mirroring the
/// FreeRDP client override (issue #340).
#[must_use]
pub fn resolve_vnc_viewer(override_name: Option<&str>) -> Option<String> {
    if let Some(name) = override_name.map(str::trim).filter(|name| !name.is_empty()) {
        if which_binary(name).is_some() {
            return Some(name.to_string());
        }
        tracing::warn!(
            protocol = "vnc",
            viewer = %name,
            "Configured VNC viewer is not available — falling back to auto-detection"
        );
    }
    detect_vnc_viewer_name()
}

// ============================================================================
// Zero Trust CLI Detection
// ============================================================================

/// Detects AWS CLI v2 for SSM Session Manager
#[must_use]
pub fn detect_aws_cli() -> ClientInfo {
    detect_spec(&spec::AWS)
}

/// Detects Google Cloud CLI for IAP tunneling
#[must_use]
pub fn detect_gcloud_cli() -> ClientInfo {
    detect_spec(&spec::GCLOUD)
}

/// Detects Azure CLI for Bastion and SSH
#[must_use]
pub fn detect_azure_cli() -> ClientInfo {
    detect_spec(&spec::AZ)
}

/// Detects OCI CLI for Oracle Cloud Bastion
#[must_use]
pub fn detect_oci_cli() -> ClientInfo {
    detect_spec(&spec::OCI)
}

/// Detects Cloudflare Access tunnel client
#[must_use]
pub fn detect_cloudflared() -> ClientInfo {
    detect_spec(&spec::CLOUDFLARED)
}

/// Detects Teleport SSH client
#[must_use]
pub fn detect_teleport() -> ClientInfo {
    detect_spec(&spec::TSH)
}

/// Detects Tailscale CLI
#[must_use]
pub fn detect_tailscale() -> ClientInfo {
    detect_spec(&spec::TAILSCALE)
}

/// Detects `HashiCorp` Boundary client
#[must_use]
pub fn detect_boundary() -> ClientInfo {
    detect_spec(&spec::BOUNDARY)
}

/// Detects Hoop.dev CLI
#[must_use]
pub fn detect_hoop() -> ClientInfo {
    detect_spec(&spec::HOOP)
}

/// Detects kubectl (Kubernetes CLI)
#[must_use]
pub fn detect_kubectl() -> ClientInfo {
    detect_spec(&spec::KUBECTL)
}

/// Detects picocom (serial terminal client)
///
/// picocom 3.x returns a non-zero exit code for `--help`; the probe reads the
/// output whatever the exit code, so the binary is still reported.
#[must_use]
pub fn detect_picocom() -> ClientInfo {
    detect_spec(&spec::PICOCOM)
}

/// Detects the MOSH client on the system
#[must_use]
pub fn detect_mosh() -> ClientInfo {
    detect_spec(&spec::MOSH)
}

/// Detects the quicssh client ([moul/quicssh](https://github.com/moul/quicssh),
/// SSH over QUIC)
///
/// quicssh is not bundled: it must be installed by the user and, in the
/// Flatpak and Snap builds, reachable from inside the sandbox.
#[must_use]
pub fn detect_quicssh() -> ClientInfo {
    detect_spec(&spec::QUICSSH)
}

/// Detects waypipe (Wayland application forwarding proxy)
///
/// Waypipe forwards Wayland clients over SSH, similar to `ssh -X` for X11.
/// It wraps the SSH command: `waypipe ssh user@host`. The C-only build installs
/// as `waypipe-c` and is reported under that name.
pub fn detect_waypipe() -> ClientInfo {
    detect_spec(&spec::WAYPIPE)
}

/// Probes one registry candidate: found on the search path, its version read
/// with the candidate's own arguments, then judged by `component_status`.
fn detect_binary(spec: &ComponentSpec, binary: &spec::Binary) -> Option<ClientInfo> {
    let path = which_binary(binary.name)?;
    // The full resolved path, so the probe runs the binary that was found.
    let version = get_version(path.to_str().unwrap_or(binary.name), binary.version_args);
    let probe = Probe {
        binary: binary.name.to_string(),
        path,
        version,
    };
    match spec::component_status(spec.id, &[probe])? {
        ComponentStatus::Installed {
            label,
            path,
            version,
            min_version,
            compatible,
        } => Some(ClientInfo {
            name: label.to_string(),
            path: Some(path),
            version,
            installed: true,
            install_hint: None,
            min_version,
            version_compatible: compatible,
        }),
        ComponentStatus::Missing => None,
    }
}

/// The first of the spec's candidates that is installed. Candidates are probed
/// one at a time, in spec order, so a found one spares the version probes of
/// the rest.
fn detect_binaries(spec: &ComponentSpec) -> Option<ClientInfo> {
    spec.binaries
        .iter()
        .find_map(|binary| detect_binary(spec, binary))
}

/// The "not installed" result for a spec. The hint is the one for this
/// platform, and `None` when the spec has no advice for it.
fn not_installed(spec: &ComponentSpec) -> ClientInfo {
    let mut info = ClientInfo::not_installed(spec.name, "");
    info.install_hint = spec
        .install_hint(InstallPlatform::current())
        .map(str::to_string);
    info
}

/// Detects a component from its registry entry.
fn detect_spec(spec: &ComponentSpec) -> ClientInfo {
    detect_binaries(spec).unwrap_or_else(|| not_installed(spec))
}

/// Detects the component with registry id `id`.
///
/// Returns the first of its binaries that is installed, or a "not installed"
/// result with this platform's install advice (`None` when there is none).
/// `None` for an id the registry does not know. Each call probes afresh: the
/// 5-minute cache belongs to [`ClientDetectionResult::detect_cached`].
#[must_use]
pub fn detect_component(id: &str) -> Option<ClientInfo> {
    spec::component_spec(id).map(detect_spec)
}

/// Attempts to detect a client installed as a macOS `.app` bundle.
///
/// The PATH-based probe ([`detect_binary`]) never finds a macOS GUI viewer (RealVNC,
/// virt-viewer, …) because those are `.app` bundles, not binaries on `PATH`.
/// This probes the bundle locations via [`crate::which::find_macos_app`] and, on
/// success, reports the client as installed with the in-bundle executable path.
/// Always `None` off macOS.
fn try_detect_macos_app(
    name: &str,
    bundles: &[(&str, &str)],
    version_args: &[&str],
) -> Option<ClientInfo> {
    let path = crate::which::find_macos_app(bundles)?;
    let version = get_version(path.to_str().unwrap_or(name), version_args);
    Some(ClientInfo::installed(name, path, version))
}

/// Finds a binary in PATH.
///
/// Thin alias for [`crate::which::find_in_path`], which owns the sandbox and
/// bundle search order for the whole application. This used to carry its own copy
/// of that order and finish by spawning `which`, a binary distributions no longer
/// guarantee — see the module docs on `crate::which` and issue #303.
fn which_binary(binary: &str) -> Option<PathBuf> {
    crate::which::find_in_path(binary)
}

/// CLI version check timeout (6 seconds)
///
/// Some CLIs (gcloud, az, oci) load Python runtimes and can take 3-5 seconds.
/// This timeout prevents a single slow CLI from blocking the entire detection.
const VERSION_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

/// Gets version information from a binary with a timeout
fn get_version(binary: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(binary);
    // stdin closed: an inherited terminal made `telnet` (no version flag, so it
    // opens its own prompt) and GTK/X11 clients such as `remote-viewer` and
    // `xfreerdp` block reading it — a background process reading its tty is
    // stopped — and every probe ran into the full timeout instead of the
    // fraction of a second it takes.
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    // In a sandbox, extend PATH so the binary can find sibling tools
    if crate::is_sandboxed() {
        cmd.env("PATH", crate::cli_download::get_extended_path());
    }

    let child = cmd.spawn().ok()?;

    let output = match crate::proc::wait_bounded(child, VERSION_CHECK_TIMEOUT, "version probe") {
        Ok(crate::proc::Waited::Exited(output)) => output,
        // The binary is present — it answered the spawn — it just would not say
        // which version it is, which is worth reporting differently from absence.
        Ok(crate::proc::Waited::TimedOut) => return Some("installed (timeout)".to_string()),
        Err(_) => return None,
    };

    // Version info might be in stdout or stderr depending on the tool
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // Combine and parse version
    let combined = format!("{stdout}{stderr}");
    parse_version(&combined)
}

/// Parses version string from command output
pub(super) fn parse_version(output: &str) -> Option<String> {
    // Get the first non-empty line that contains version-like information
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Check special formats first (before generic patterns)

        // JSON format: {"version":"1.59.3",...} (e.g. hoop)
        if line.starts_with('{') && line.contains("\"version\"") {
            return parse_json_version(line);
        }

        // Azure CLI format: "azure-cli                         2.82.0 *"
        if line.starts_with("azure-cli") {
            return parse_azure_cli_version(line);
        }

        // Teleport format: "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12"
        if line.starts_with("Teleport v") {
            return parse_teleport_version(line);
        }

        // Look for common version patterns
        // SSH: "OpenSSH_8.9p1 Ubuntu-3ubuntu0.1, OpenSSL 3.0.2 15 Mar 2022"
        // FreeRDP: "This is FreeRDP version 2.10.0"
        // rdesktop: "rdesktop 1.9.0"
        // vncviewer: "TigerVNC Viewer 64-bit v1.12.0"
        // remote-viewer: "remote-viewer version 11.0"
        // waypipe: "waypipe 0.11.0"

        // SSH: extract "OpenSSH_X.Yp1" before the comma
        if line.contains("OpenSSH") {
            // "OpenSSH_10.3p1, OpenSSL 3.5.6 7 Apr 2026" → "OpenSSH_10.3p1"
            if let Some(ssh_part) = line.split(',').next() {
                let trimmed = ssh_part
                    .split_whitespace()
                    .next()
                    .unwrap_or_else(|| ssh_part.trim());
                return Some(trimmed.to_string());
            }
        }

        // FreeRDP: extract version number
        if line.contains("FreeRDP") {
            // "This is FreeRDP version 3.26.0 (3.26.0)" → "3.26.0"
            if let Some(after) = line.split("version").nth(1)
                && let Some(ver) = after.split_whitespace().next()
            {
                return Some(ver.to_string());
            }
        }

        // waypipe: "waypipe 0.11.0" → "0.11.0"
        if line.starts_with("waypipe")
            && let Some(ver) = line.strip_prefix("waypipe")
        {
            let ver = ver.trim();
            if !ver.is_empty() {
                return Some(ver.to_string());
            }
        }

        // Return the first meaningful line as version info
        if line.contains("version")
            || line.contains("rdesktop")
            || line.contains("VNC")
            || line.contains("TigerVNC")
            || line.contains("TightVNC")
            || line.contains("remote-viewer")
        {
            // Clean up the version string
            return Some(extract_version_string(line));
        }
    }

    // If no specific pattern found, return first non-empty line
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(extract_version_string)
}

/// Parses Azure CLI version from its specific output format
/// Input: "azure-cli                         2.82.0 *"
/// Output: "2.82.0"
fn parse_azure_cli_version(line: &str) -> Option<String> {
    // Split by whitespace and find the version number
    for part in line.split_whitespace() {
        // Skip "azure-cli" and "*" markers
        if part == "azure-cli" || part == "*" {
            continue;
        }
        // Check if it looks like a version number (starts with digit)
        if part.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some(part.to_string());
        }
    }
    None
}

/// Parses Teleport version from its specific output format
/// Input: "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12"
/// Output: "v18.6.5"
fn parse_teleport_version(line: &str) -> Option<String> {
    // Split by whitespace and find the version (second word starting with 'v')
    for part in line.split_whitespace() {
        // Look for version like "v18.6.5"
        if part.starts_with('v') && part.chars().nth(1).is_some_and(|c| c.is_ascii_digit()) {
            return Some(part.to_string());
        }
    }
    None
}

/// Parses version from JSON output format
/// Input: `{"version":"1.59.3","git_commit":"...","build_date":"..."}`
/// Output: "1.59.3"
fn parse_json_version(line: &str) -> Option<String> {
    // Simple extraction without serde — find "version":"<value>"
    line.split("\"version\"").nth(1).and_then(|rest| {
        let after_colon = rest.trim_start().strip_prefix(':')?;
        let after_ws = after_colon.trim_start().strip_prefix('"')?;
        let end = after_ws.find('"')?;
        Some(after_ws[..end].to_string())
    })
}

/// Parses a version string into (major, minor, patch) tuple.
///
/// Handles common version formats: "3.0.0", "v3.0.0", "3.0",
/// "`FreeRDP` version 3.0.0", etc.
fn parse_semver(version_str: &str) -> Option<(u32, u32, u32)> {
    // Extract version-like pattern from the string
    let re_like = version_str
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|s| s.contains('.') && s.chars().next().is_some_and(|c| c.is_ascii_digit()))?;

    let parts: Vec<&str> = re_like.split('.').collect();
    let major = parts.first()?.parse().ok()?;
    let minor = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

/// Extracts a clean version string from a line
fn extract_version_string(line: &str) -> String {
    // Limit length and clean up
    let cleaned = line.chars().take(100).collect::<String>();

    cleaned.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moved from the GUI launcher when the lists became shared (issue #340):
    /// SDL3 before the deprecated wlfreerdp before X11 on Wayland, X11 first on
    /// X11, and the same six clients in both.
    #[test]
    fn freerdp_candidates_have_expected_precedence() {
        let position = |list: &[&str], name: &str| {
            list.iter()
                .position(|candidate| *candidate == name)
                .unwrap_or_else(|| panic!("{name} must be a candidate"))
        };
        let sdl = position(FREERDP_WAYLAND_FIRST, "sdl-freerdp3");
        let wl = position(FREERDP_WAYLAND_FIRST, "wlfreerdp3");
        let x11 = position(FREERDP_WAYLAND_FIRST, "xfreerdp3");
        // SDL first (deprecation replacement), then XWayland, then the
        // deprecated/crashing wlfreerdp last (issue #366).
        assert!(sdl < x11 && x11 < wl);
        assert_eq!(FREERDP_X11_FIRST.first(), Some(&"xfreerdp3"));

        let mut wayland = FREERDP_WAYLAND_FIRST.to_vec();
        let mut x11_first = FREERDP_X11_FIRST.to_vec();
        wayland.sort_unstable();
        x11_first.sort_unstable();
        assert_eq!(wayland, x11_first);
    }

    /// macOS has no X11 display by default, so the launch order must try the
    /// SDL client before the X11 `xfreerdp` that would exit 136 with
    /// `failed to open display` (the 0.27.0 macOS fallback bug).
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_prefers_sdl_over_x11_xfreerdp() {
        let order = freerdp_launch_order();
        assert_eq!(order.first(), Some(&"sdl-freerdp3"), "{order:?}");
        let sdl = order
            .iter()
            .position(|c| *c == "sdl-freerdp3")
            .expect("sdl candidate");
        let x11 = order
            .iter()
            .position(|c| *c == "xfreerdp3")
            .expect("x11 candidate");
        assert!(sdl < x11, "SDL must come before X11 xfreerdp: {order:?}");
    }

    #[test]
    fn freerdp_generation_follows_the_binary_name() {
        let label = |name: &str| spec::FREERDP.binary(name).map(|b| (b.label, b.min_version));
        assert_eq!(label("sdl-freerdp3"), Some(("FreeRDP 3", Some("3.0.0"))));
        assert_eq!(label("sdl-freerdp"), Some(("FreeRDP 3", Some("3.0.0"))));
        assert_eq!(label("xfreerdp3"), Some(("FreeRDP 3", Some("3.0.0"))));
        assert_eq!(label("wlfreerdp"), Some(("FreeRDP 2", Some("2.0.0"))));
        assert_eq!(label("xfreerdp"), Some(("FreeRDP 2", Some("2.0.0"))));
    }

    /// `detect_rdp_client` skips a launch-order name the registry does not
    /// list, so every name in both orders must be a FreeRDP candidate.
    #[test]
    fn every_freerdp_launch_name_is_a_registry_candidate() {
        for list in [FREERDP_WAYLAND_FIRST, FREERDP_X11_FIRST] {
            for name in list {
                assert!(spec::FREERDP.binary(name).is_some(), "{name} not in spec");
            }
        }
        for binary in spec::FREERDP.binaries {
            assert!(
                FREERDP_WAYLAND_FIRST.contains(&binary.name),
                "{}",
                binary.name
            );
            assert!(FREERDP_X11_FIRST.contains(&binary.name), "{}", binary.name);
        }
    }

    /// A spec with no advice for this platform reports no hint, not an empty one.
    #[test]
    fn a_spec_without_advice_has_no_install_hint() {
        let no_advice = spec::ComponentSpec {
            id: "no-advice",
            name: "No Advice",
            binaries: &[],
            protocols: &[],
            install: &[],
            doc_anchor: None,
        };
        let info = not_installed(&no_advice);
        assert!(!info.installed);
        assert_eq!(info.install_hint, None);
        assert_eq!(
            not_installed(&spec::SSH).install_hint.as_deref(),
            Some("Install openssh-client (openssh-clients) package")
        );
        assert!(detect_component("no-such-component").is_none());
        assert_eq!(
            detect_component("ssh").map(|i| i.installed),
            Some(detect_ssh_client().installed)
        );
    }

    /// The pinned client wins when it is installed; `sh` stands in for one,
    /// since no FreeRDP is guaranteed on a test machine.
    #[test]
    fn a_pinned_installed_client_is_used() {
        assert_eq!(resolve_freerdp_client(Some(" sh ")).as_deref(), Some("sh"));
    }

    /// A pinned client that is not installed falls back to the shared launch
    /// order, never to the pinned name.
    #[test]
    fn a_missing_pinned_client_falls_back_to_the_launch_order() {
        let resolved = resolve_freerdp_client(Some("no-such-freerdp-client"));
        assert!(
            resolved
                .as_deref()
                .is_none_or(|binary| freerdp_launch_order().contains(&binary))
        );
        assert_eq!(
            resolve_freerdp_client(Some("  ")),
            resolve_freerdp_client(None)
        );
    }

    #[test]
    fn test_client_info_installed() {
        let info = ClientInfo::installed(
            "Test",
            PathBuf::from("/usr/bin/test"),
            Some("1.0".to_string()),
        );
        assert!(info.installed);
        assert_eq!(info.name, "Test");
        assert_eq!(info.path, Some(PathBuf::from("/usr/bin/test")));
        assert_eq!(info.version, Some("1.0".to_string()));
        assert!(info.install_hint.is_none());
    }

    #[test]
    fn test_client_info_not_installed() {
        let info = ClientInfo::not_installed("Test", "Install with: apt install test");
        assert!(!info.installed);
        assert_eq!(info.name, "Test");
        assert!(info.path.is_none());
        assert!(info.version.is_none());
        assert_eq!(
            info.install_hint,
            Some("Install with: apt install test".to_string())
        );
    }

    #[test]
    fn test_parse_version_openssh() {
        let output = "OpenSSH_8.9p1 Ubuntu-3ubuntu0.1, OpenSSL 3.0.2 15 Mar 2022";
        let version = parse_version(output);
        assert_eq!(version.as_deref(), Some("OpenSSH_8.9p1"));
    }

    #[test]
    fn test_parse_version_freerdp() {
        let output = "This is FreeRDP version 2.10.0 (2.10.0)";
        let version = parse_version(output);
        assert_eq!(version.as_deref(), Some("2.10.0"));
    }

    #[test]
    fn test_parse_version_freerdp3() {
        let output = "This is FreeRDP version 3.26.0 (3.26.0)";
        let version = parse_version(output);
        assert_eq!(version.as_deref(), Some("3.26.0"));
    }

    #[test]
    fn test_parse_version_waypipe() {
        let output = "waypipe 0.11.0";
        let version = parse_version(output);
        assert_eq!(version.as_deref(), Some("0.11.0"));
    }

    #[test]
    fn test_parse_version_openssh_no_distro() {
        let output = "OpenSSH_10.3p1, OpenSSL 3.5.6 7 Apr 2026";
        let version = parse_version(output);
        assert_eq!(version.as_deref(), Some("OpenSSH_10.3p1"));
    }

    #[test]
    fn test_parse_version_tigervnc() {
        let output = "TigerVNC Viewer 64-bit v1.12.0\nBuilt on: 2023-01-15";
        let version = parse_version(output);
        assert!(version.is_some());
        assert!(version.unwrap().contains("TigerVNC"));
    }

    #[test]
    fn test_parse_version_empty() {
        let output = "";
        let version = parse_version(output);
        assert!(version.is_none());
    }

    #[test]
    fn test_extract_version_string_truncates() {
        let long_line = "a".repeat(200);
        let result = extract_version_string(&long_line);
        assert_eq!(result.len(), 100);
    }

    #[test]
    fn test_parse_azure_cli_version() {
        let line = "azure-cli                         2.82.0 *";
        let version = parse_azure_cli_version(line);
        assert_eq!(version, Some("2.82.0".to_string()));
    }

    #[test]
    fn test_parse_azure_cli_version_no_star() {
        let line = "azure-cli                         2.82.0";
        let version = parse_azure_cli_version(line);
        assert_eq!(version, Some("2.82.0".to_string()));
    }

    #[test]
    fn test_parse_version_azure_cli_output() {
        let output = "azure-cli                         2.82.0 *\ncore                              2.82.0 *\ntelemetry                          1.1.0";
        let version = parse_version(output);
        assert_eq!(version, Some("2.82.0".to_string()));
    }

    #[test]
    fn test_parse_teleport_version() {
        let line = "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12";
        let version = parse_teleport_version(line);
        assert_eq!(version, Some("v18.6.5".to_string()));
    }

    #[test]
    fn test_parse_version_teleport_output() {
        let output = "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12";
        let version = parse_version(output);
        assert_eq!(version, Some("v18.6.5".to_string()));
    }

    #[test]
    fn kubectl_client_output_reports_the_client_version() {
        // `kubectl version --client` (the `--short` flag is gone since 1.28)
        let output =
            "Client Version: v1.30.0\nKustomize Version: v5.0.4-0.20230601165947-6ce0bf390ce3\n";
        assert_eq!(
            parse_version(output),
            Some("Client Version: v1.30.0".to_string())
        );
    }

    #[test]
    fn test_parse_semver() {
        assert_eq!(parse_semver("3.0.0"), Some((3, 0, 0)));
        assert_eq!(parse_semver("v3.0.0"), Some((3, 0, 0)));
        assert_eq!(parse_semver("FreeRDP version 3.0.0"), Some((3, 0, 0)));
        assert_eq!(parse_semver("2.11.7"), Some((2, 11, 7)));
        assert_eq!(parse_semver("1.0"), Some((1, 0, 0)));
        assert_eq!(parse_semver(""), None);
        assert_eq!(parse_semver("no version"), None);
    }

    #[test]
    fn test_version_compatible() {
        let info = ClientInfo::installed(
            "FreeRDP",
            PathBuf::from("/usr/bin/xfreerdp"),
            Some("3.0.0".to_string()),
        )
        .with_min_version("3.0.0");
        assert!(info.version_compatible);

        let info = ClientInfo::installed(
            "FreeRDP",
            PathBuf::from("/usr/bin/xfreerdp"),
            Some("2.11.7".to_string()),
        )
        .with_min_version("3.0.0");
        assert!(!info.version_compatible);

        let info = ClientInfo::installed(
            "FreeRDP",
            PathBuf::from("/usr/bin/xfreerdp"),
            Some("3.1.0".to_string()),
        )
        .with_min_version("3.0.0");
        assert!(info.version_compatible);
    }

    // ------------------------------------------------------------------
    // Golden tables: the behaviour of the public `detect_*` functions as it
    // shipped before they were moved onto the component registry.
    // ------------------------------------------------------------------

    /// (binary, display name, version args, minimum version) for every probe
    /// the detection functions run, in the order they run it.
    pub(super) const GOLDEN_PROBES: &[(&str, &str, &[&str], Option<&str>)] = &[
        ("ssh", "OpenSSH", &["-V"], None),
        ("sdl-freerdp3", "FreeRDP 3", &["--version"], Some("3.0.0")),
        ("sdl-freerdp", "FreeRDP 3", &["--version"], Some("3.0.0")),
        ("xfreerdp3", "FreeRDP 3", &["--version"], Some("3.0.0")),
        ("xfreerdp", "FreeRDP 2", &["--version"], Some("2.0.0")),
        ("wlfreerdp3", "FreeRDP 3", &["--version"], Some("3.0.0")),
        ("wlfreerdp", "FreeRDP 2", &["--version"], Some("2.0.0")),
        ("rdesktop", "rdesktop", &["--version"], None),
        ("vncviewer", "VNC Viewer", &["-h"], None),
        ("tigervnc", "TigerVNC", &["-h"], None),
        ("gvncviewer", "GTK-VNC Viewer", &["--help"], None),
        ("xvnc4viewer", "RealVNC Viewer", &["-h"], None),
        ("vinagre", "Vinagre", &["--version"], None),
        ("remmina", "Remmina", &["--version"], None),
        ("krdc", "KRDC", &["--version"], None),
        ("remote-viewer", "remote-viewer", &["--version"], None),
        ("telnet", "Telnet", &[], None),
        ("aws", "AWS CLI (SSM)", &["--version"], None),
        ("gcloud", "Google Cloud CLI", &["--version"], None),
        ("az", "Azure CLI", &["--version"], None),
        ("oci", "OCI CLI", &["--version"], None),
        ("cloudflared", "Cloudflare CLI", &["--version"], None),
        ("tsh", "Teleport CLI", &["version"], None),
        ("tailscale", "Tailscale CLI", &["--version"], None),
        ("boundary", "Boundary CLI", &["version"], None),
        ("hoop", "Hoop.dev", &["version"], None),
        ("kubectl", "kubectl", &["version", "--client"], None),
        ("picocom", "picocom", &["--help"], None),
        ("mosh", "mosh", &["--version"], None),
        ("quicssh", "quicssh", &["--version"], None),
        ("waypipe", "waypipe", &["--version"], None),
        ("waypipe-c", "waypipe-c", &["--version"], None),
    ];

    /// The VNC viewers in preference order, as the launcher walks them.
    const GOLDEN_VNC_VIEWERS: &[&str] = &[
        "vncviewer",
        "tigervnc",
        "gvncviewer",
        "xvnc4viewer",
        "vinagre",
        "remmina",
        "krdc",
    ];

    const fn mac_or(mac: &'static str, other: &'static str) -> &'static str {
        if cfg!(target_os = "macos") {
            mac
        } else {
            other
        }
    }

    /// Name and install hint of every client that is not installed, and the
    /// names an installed one may report. The environment decides which of
    /// the two a machine gets, so each branch is checked when it applies.
    type GoldenCase = (
        fn() -> ClientInfo,
        &'static [&'static str],
        &'static str,
        &'static str,
    );

    const GOLDEN_CASES: &[GoldenCase] = &[
        (
            detect_ssh_client,
            &["OpenSSH"],
            "OpenSSH",
            "Install openssh-client (openssh-clients) package",
        ),
        (
            detect_rdp_client,
            &["FreeRDP 3", "FreeRDP 2", "rdesktop"],
            "RDP Client",
            mac_or(
                "Install FreeRDP: brew install freerdp",
                "Install your release's FreeRDP package (freerdp3-wayland, freerdp2-x11 or \
                 freerdp)",
            ),
        ),
        (
            detect_vnc_client,
            &[
                "VNC Viewer",
                "TigerVNC",
                "GTK-VNC Viewer",
                "RealVNC Viewer",
                "Vinagre",
                "Remmina",
                "KRDC",
            ],
            "VNC Client",
            mac_or(
                "Install a VNC viewer (RealVNC or TigerVNC), or use macOS Screen Sharing",
                "Install tigervnc-viewer (tigervnc) package. Alternatives: gvncviewer, remmina, krdc",
            ),
        ),
        (
            detect_spice_client,
            &["remote-viewer"],
            "SPICE Client",
            mac_or(
                "Install virt-viewer from the virt-manager project (no Homebrew package)",
                "Install virt-viewer package",
            ),
        ),
        (
            detect_telnet_client,
            &["Telnet"],
            "Telnet",
            "Install telnet (inetutils-telnet) package",
        ),
        (
            detect_aws_cli,
            &["AWS CLI (SSM)"],
            "AWS CLI (SSM)",
            "Install awscli package",
        ),
        (
            detect_gcloud_cli,
            &["Google Cloud CLI"],
            "Google Cloud CLI",
            "Install google-cloud-cli package",
        ),
        (
            detect_azure_cli,
            &["Azure CLI"],
            "Azure CLI",
            "Install azure-cli package",
        ),
        (
            detect_oci_cli,
            &["OCI CLI"],
            "OCI CLI",
            "Install oci-cli package",
        ),
        (
            detect_cloudflared,
            &["Cloudflare CLI"],
            "Cloudflare CLI",
            "Install cloudflared package",
        ),
        (
            detect_teleport,
            &["Teleport CLI"],
            "Teleport CLI",
            "Install teleport package",
        ),
        (
            detect_tailscale,
            &["Tailscale CLI"],
            "Tailscale CLI",
            "Install tailscale package",
        ),
        (
            detect_boundary,
            &["Boundary CLI"],
            "Boundary CLI",
            "Install boundary package",
        ),
        (
            detect_hoop,
            &["Hoop.dev"],
            "Hoop.dev",
            "Install: https://hoop.dev/docs/installing",
        ),
        (
            detect_kubectl,
            &["kubectl"],
            "kubectl",
            "Install kubectl package",
        ),
        (
            detect_picocom,
            &["picocom"],
            "picocom",
            "Install picocom package",
        ),
        (detect_mosh, &["mosh"], "mosh", "Install mosh package"),
        (
            detect_quicssh,
            &["quicssh"],
            "quicssh",
            "Install quicssh (github.com/moul/quicssh) and make sure it is on PATH",
        ),
        (
            detect_waypipe,
            &["waypipe", "waypipe-c"],
            "waypipe",
            "Install waypipe package",
        ),
    ];

    #[test]
    fn detect_functions_report_the_shipped_names_and_hints() {
        for (detect, installed_names, missing_name, missing_hint) in GOLDEN_CASES {
            let info = detect();
            if info.installed {
                // A macOS `.app` bundle reports the bundle's label.
                assert!(
                    installed_names.contains(&info.name.as_str())
                        || info
                            .path
                            .as_ref()
                            .is_some_and(|p| p.to_string_lossy().contains(".app/")),
                    "installed name {:?} for {missing_name}",
                    info.name
                );
                assert!(info.install_hint.is_none());
            } else {
                assert_eq!(info.name, *missing_name);
                assert_eq!(info.install_hint.as_deref(), Some(*missing_hint));
                assert!(info.path.is_none() && info.version.is_none());
            }
        }
    }

    /// The registry holds exactly the probes the detection functions ran
    /// before the migration: same binaries, labels, version arguments and
    /// minimums, and the VNC viewers in the same order.
    #[test]
    fn registry_matches_the_golden_probe_table() {
        let used: [&ComponentSpec; 17] = [
            &spec::SSH,
            &spec::FREERDP,
            &spec::RDESKTOP,
            &spec::VNC_VIEWER,
            &spec::SPICE,
            &spec::TELNET,
            &spec::AWS,
            &spec::GCLOUD,
            &spec::AZ,
            &spec::OCI,
            &spec::CLOUDFLARED,
            &spec::TSH,
            &spec::TAILSCALE,
            &spec::BOUNDARY,
            &spec::HOOP,
            &spec::KUBECTL,
            &spec::WAYPIPE,
        ];
        let mut registry: Vec<_> = used
            .iter()
            .flat_map(|spec| spec.binaries.iter())
            .map(|b| (b.name, b.label, b.version_args, b.min_version))
            .collect();
        // PICOCOM, MOSH and QUICSSH complete the table.
        for spec in [&spec::PICOCOM, &spec::MOSH, &spec::QUICSSH] {
            registry.extend(
                spec.binaries
                    .iter()
                    .map(|b| (b.name, b.label, b.version_args, b.min_version)),
            );
        }
        let mut golden = GOLDEN_PROBES.to_vec();
        registry.sort_unstable();
        golden.sort_unstable();
        assert_eq!(registry, golden);

        let vnc: Vec<&str> = spec::VNC_VIEWER.binaries.iter().map(|b| b.name).collect();
        assert_eq!(vnc, GOLDEN_VNC_VIEWERS);
    }

    /// Parser results for the sample output of the programs the Clients tab
    /// and the launcher probe. Pinned as shipped.
    #[test]
    fn golden_version_outputs() {
        let table: &[(&str, Option<&str>)] = &[
            (
                "OpenSSH_9.6p1 Ubuntu-3ubuntu13, OpenSSL 3.0.13 30 Jan 2024",
                Some("OpenSSH_9.6p1"),
            ),
            ("This is FreeRDP version 3.26.0 (3.26.0)", Some("3.26.0")),
            ("rdesktop 1.9.0", Some("rdesktop 1.9.0")),
            (
                "remote-viewer version 11.0",
                Some("remote-viewer version 11.0"),
            ),
            (
                "aws-cli/2.15.17 Python/3.11.6 Linux/6.5.0",
                Some("aws-cli/2.15.17 Python/3.11.6 Linux/6.5.0"),
            ),
            (
                "Google Cloud SDK 480.0.0\nbq 2.0.101",
                Some("Google Cloud SDK 480.0.0"),
            ),
            ("azure-cli                         2.82.0 *", Some("2.82.0")),
            (
                "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12",
                Some("v18.6.5"),
            ),
            (
                "{\"version\":\"1.59.3\",\"git_commit\":\"x\"}",
                Some("1.59.3"),
            ),
            (
                "Client Version: v1.30.0\nKustomize Version: v5.0.4",
                Some("Client Version: v1.30.0"),
            ),
            // Pinned quirk: the first line has no keyword, so the scan goes on
            // to the `go version` line instead of returning `1.58.2`.
            (
                "1.58.2\n  tailscale commit: abc\n  go version: go1.22.0",
                Some("go version: go1.22.0"),
            ),
            // Boundary's `version` prints a banner whose first line is returned.
            (
                "Version information:\n  Git Revision: abc\n  Version Number: 0.15.0",
                Some("Version information:"),
            ),
        ];
        for (output, expected) in table {
            assert_eq!(parse_version(output).as_deref(), *expected, "{output}");
        }
    }

    /// `version_compatible` for the FreeRDP generations: a `3`-named binary
    /// that reports 2.x is flagged, an unparsable version is flagged.
    #[test]
    fn golden_freerdp_minimums() {
        for (version, min, expected) in [
            (Some("3.26.0"), "3.0.0", true),
            (Some("2.11.7"), "3.0.0", false),
            (Some("2.0.0"), "2.0.0", true),
            (None, "2.0.0", false),
            (Some("installed (timeout)"), "2.0.0", false),
        ] {
            let info =
                ClientInfo::installed("FreeRDP", PathBuf::from("/x"), version.map(str::to_string))
                    .with_min_version(min);
            assert_eq!(info.version_compatible, expected, "{version:?} vs {min}");
        }
    }
}
