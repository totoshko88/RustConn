//! CLI download manager for Flatpak environment
//!
//! This module provides functionality to download and install external CLI tools
//! in Flatpak sandbox. CLIs are installed to `~/.var/app/<app-id>/cli/` directory.
//!
//! This feature is only available when running inside Flatpak sandbox.
//!
//! ## Security
//!
//! Downloads are checked against a per-component [`ChecksumPolicy`]:
//! components with a stable release URL pin a `Static` SHA256 and fail to
//! install on mismatch; components whose installer resolves the latest release
//! and whose vendor publishes a per-release SHA256 (kubectl, tsh, tailscale,
//! boundary, hoop, bw) use `Published` and also fail on a missing or wrong hash;
//! the rest, fetched from a "latest" URL with no published hash, use
//! `SkipLatest`: the download proceeds over HTTPS but is **not**
//! integrity-verified, and the skip is logged with a warning. The pip
//! components (Azure CLI, OCI CLI, pywinrm) are not hash-checked either.
//! `crate::protocol::is_unverified` names exactly these components, and the
//! Components dialog marks their rows "Unverified". A component marked `None`
//! outside pip is not downloadable at all. The generic and cloud installers funnel their bytes
//! through `enforce_checksum_policy`; the `Published` installers through
//! `verify_published_sha256`.

mod components;
mod detection;
mod download;
mod extract;
mod install;
mod install_cloud;
mod install_custom;
mod install_pip;
mod uninstall;
mod update;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use thiserror::Error;

/// HTTP timeout for CLI download index/redirect lookups.
///
/// 15 seconds covers the worst-case latency for upstream metadata
/// endpoints (GitHub releases, AWS S3, Tailscale package index) under
/// modest network conditions while still failing fast in CI sandboxes.
pub(crate) const HTTP_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15);

pub use self::components::{
    DOWNLOADABLE_COMPONENTS, NativeArch, NativeBuild, NativeOs, PYWINRM_COMPONENT,
    get_available_components, get_component, get_components_by_category, get_installation_status,
    get_pinned_versions,
};
pub use self::detection::{PackageManager, detect_package_manager, get_system_install_command};
use self::download::SchemePolicy;
pub use self::extract::find_binary_recursive;
use self::install_pip::install_pip_component;
pub use self::update::recover_interrupted_updates;

/// Cancellation token for download operations
#[derive(Debug, Clone, Default)]
pub struct DownloadCancellation {
    cancelled: Arc<AtomicBool>,
}

impl DownloadCancellation {
    /// Create a new cancellation token
    #[must_use]
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Cancel the operation
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Check if cancelled
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Progress information for download operations
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    /// Bytes downloaded so far
    pub downloaded: u64,
    /// Total bytes (if known)
    pub total: Option<u64>,
    /// Current status message
    pub status: String,
}

impl DownloadProgress {
    /// Calculate progress percentage (0.0 - 1.0)
    #[must_use]
    pub fn percentage(&self) -> f64 {
        match self.total {
            Some(total) if total > 0 => self.downloaded as f64 / total as f64,
            _ => 0.0,
        }
    }
}

/// Type alias for progress callback
pub type ProgressCallback = Option<Box<dyn Fn(DownloadProgress) + Send + Sync>>;

/// Error type for CLI download operations
#[derive(Debug, Error)]
pub enum CliDownloadError {
    /// Network error during download
    #[error("Download failed: {0}")]
    DownloadFailed(String),

    /// Checksum verification failed
    #[error("Checksum verification failed: expected {expected}, got {actual}")]
    ChecksumMismatch {
        /// Expected checksum value
        expected: String,
        /// Actual computed checksum
        actual: String,
    },

    /// No checksum provided for component
    #[error("No checksum provided for component (security requirement)")]
    NoChecksum,

    /// Failed to extract archive
    #[error("Extraction failed: {0}")]
    ExtractionFailed(String),

    /// pip install failed
    #[error("pip install failed: {0}")]
    PipInstallFailed(String),

    /// I/O error
    #[error("I/O error: {0}")]
    IoError(#[from] std::io::Error),

    /// Not running in a confined sandbox (snap or Flatpak)
    #[error("CLI download is only available inside a snap or Flatpak sandbox")]
    NotSandboxed,

    /// CLI already installed
    #[error("CLI is already installed")]
    AlreadyInstalled,

    /// Installation cancelled
    #[error("Installation cancelled by user")]
    Cancelled,

    /// Component not available for download
    #[error("Component not available for download: {0}")]
    NotAvailable(String),

    /// Download larger than the size ceiling
    #[error("Download exceeds the {limit} byte size limit")]
    TooLarge {
        /// Maximum accepted size in bytes
        limit: u64,
    },
}

/// Result type for CLI download operations
pub type CliDownloadResult<T> = Result<T, CliDownloadError>;

/// Installation method for a CLI
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMethod {
    /// Download standalone binary/archive
    Download,
    /// Install via pip (Python package)
    Pip,
    /// Custom installation script
    CustomScript,
    /// Install via system package manager (apt, dnf, pacman, zypper).
    /// Contains package names for each supported package manager.
    SystemPackage {
        /// Package name for apt (Debian/Ubuntu)
        apt: Option<&'static str>,
        /// Package name for dnf (Fedora/RHEL)
        dnf: Option<&'static str>,
        /// Package name for pacman (Arch Linux)
        pacman: Option<&'static str>,
        /// Package name for zypper (openSUSE)
        zypper: Option<&'static str>,
    },
}

/// Category of downloadable component
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentCategory {
    /// Protocol client (RDP, VNC, SPICE)
    ProtocolClient,
    /// Zero Trust CLI
    ZeroTrust,
    /// Password manager CLI
    PasswordManager,
    /// Container orchestration CLI (kubectl)
    ContainerOrchestration,
    /// Libraries for Run Local Script
    ScriptRunner,
}

/// Policy for verifying download integrity.
///
/// Components with stable release URLs should use `Static` checksums.
/// Components using "latest" URLs where the binary changes frequently
/// should use `SkipLatest`; the Components dialog marks those rows Unverified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksumPolicy {
    /// Verified against a known SHA256 hash.
    Static(&'static str),
    /// The installer resolves the latest version and verifies the download
    /// against the SHA256 that upstream publishes for that exact release
    /// (`.sha256` sibling or a `SHA256SUMS` file). A missing or mismatching
    /// hash fails the install.
    Published,
    /// No stable checksum available (e.g. "latest" URL that changes).
    /// Installation proceeds with a warning to the user.
    SkipLatest,
    /// Not available for download at all.
    None,
}

/// Downloadable CLI component
#[derive(Debug, Clone)]
pub struct DownloadableComponent {
    /// Unique identifier
    pub id: &'static str,
    /// Display name
    pub name: &'static str,
    /// Description
    pub description: &'static str,
    /// Category
    pub category: ComponentCategory,
    /// Installation method
    pub install_method: InstallMethod,
    /// Download URL (for Download method)
    pub download_url: Option<&'static str>,
    /// Download URL for aarch64/arm64 architecture (if available).
    ///
    /// Sandbox availability only. For several custom installers this is a
    /// release-manifest URL, not an ARM binary; native resolution uses
    /// [`Self::native_builds`] instead.
    pub aarch64_url: Option<&'static str>,
    /// Explicit per-OS/arch native builds for managed installs.
    ///
    /// Empty for components that are not natively installable (sandbox-only
    /// tools, `SkipLatest`/`None` policies, daemons, pip packages).
    pub native_builds: &'static [components::NativeBuild],
    /// Checksum verification policy for downloads
    pub checksum: ChecksumPolicy,
    /// pip package name (for Pip method)
    pub pip_package: Option<&'static str>,
    /// Approximate size for display
    pub size_hint: &'static str,
    /// Binary name after installation
    pub binary_name: &'static str,
    /// Subdirectory in cli folder
    pub install_subdir: &'static str,
    /// Pinned version string for tracking. `None` for "latest" or
    /// unversioned URLs.
    pub pinned_version: Option<&'static str>,
    /// Whether this component works inside a Flatpak sandbox.
    ///
    /// Network-only tools (cloud CLIs, password managers, kubectl) work
    /// fine in the sandbox. Tools that need host display access
    /// (xfreerdp, vncviewer) do not.
    pub works_in_sandbox: bool,
}

impl DownloadableComponent {
    /// Check if this component is installed
    #[must_use]
    pub fn is_installed(&self) -> bool {
        self.find_installed_binary().is_some()
    }

    /// Find the installed binary path (searches common locations)
    #[must_use]
    pub fn find_installed_binary(&self) -> Option<PathBuf> {
        let cli_dir = get_cli_install_dir()?;
        let install_dir = cli_dir.join(self.install_subdir);

        // Check direct path first
        let direct = install_dir.join(self.binary_name);
        if direct.exists() {
            return Some(direct);
        }

        // Check common subdirectories
        let common_subdirs = [
            "bin",
            "usr/bin",
            "usr/local/bin",
            "usr/local/sessionmanagerplugin/bin",
            "v2/current/bin",
        ];
        for subdir in common_subdirs {
            let path = install_dir.join(subdir).join(self.binary_name);
            if path.exists() {
                return Some(path);
            }
        }

        // For pip components, also check the python directory directly
        if self.install_method == InstallMethod::Pip {
            let python_bin = cli_dir.join("python").join("bin").join(self.binary_name);
            if python_bin.exists() {
                return Some(python_bin);
            }
        }

        // Check known custom install paths for specific components
        match self.id {
            "aws" => {
                let aws_bin = cli_dir.join("aws-cli").join("bin").join(self.binary_name);
                if aws_bin.exists() {
                    return Some(aws_bin);
                }
            }
            "gcloud" => {
                let gcloud_bin = cli_dir
                    .join("google-cloud-sdk")
                    .join("bin")
                    .join(self.binary_name);
                if gcloud_bin.exists() {
                    return Some(gcloud_bin);
                }
            }
            _ => {}
        }

        // Search recursively in install_dir only (limited depth)
        extract::find_binary_recursive(&install_dir, self.binary_name, 5)
    }

    /// Get the path to the installed binary (may not exist)
    #[must_use]
    pub fn binary_path(&self) -> Option<PathBuf> {
        // First try to find existing binary
        if let Some(found) = self.find_installed_binary() {
            return Some(found);
        }
        // Fall back to expected path
        let cli_dir = get_cli_install_dir()?;
        Some(cli_dir.join(self.install_subdir).join(self.binary_name))
    }

    /// Returns the download URL for the current system architecture.
    ///
    /// On aarch64, returns the ARM64-specific URL. If no ARM64 URL is
    /// available, returns `None` — the component cannot be downloaded on
    /// this architecture. On x86_64, returns the default download URL.
    #[must_use]
    pub fn download_url_for_arch(&self) -> Option<&'static str> {
        if cfg!(target_arch = "aarch64") {
            self.aarch64_url
        } else {
            self.download_url
        }
    }

    /// Returns `true` if this component has a download available for the
    /// current CPU architecture.
    ///
    /// Pip and system-package components are always architecture-compatible.
    /// Download-based components require an explicit URL for the target arch.
    #[must_use]
    pub fn is_available_for_current_arch(&self) -> bool {
        match self.install_method {
            InstallMethod::Download | InstallMethod::CustomScript => {
                self.download_url_for_arch().is_some()
            }
            // pip and system packages are arch-independent
            InstallMethod::Pip | InstallMethod::SystemPackage { .. } => true,
        }
    }

    /// Check if this component can be downloaded
    #[must_use]
    pub fn is_downloadable(&self) -> bool {
        match self.install_method {
            InstallMethod::Download | InstallMethod::CustomScript => {
                self.download_url_for_arch().is_some()
                    && !matches!(self.checksum, ChecksumPolicy::None)
            }
            InstallMethod::Pip => self.pip_package.is_some(),
            InstallMethod::SystemPackage { .. } => true,
        }
    }
}

/// Returns the architecture identifier used in download URLs.
///
/// Maps Rust target architecture to the naming convention used by
/// most CLI tool download pages.
#[must_use]
pub fn get_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "amd64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "unknown"
    }
}

/// Get the CLI installation directory
///
/// Returns a writable per-application directory where external CLI tools are
/// installed at runtime. Strict sandboxes do not expose host binaries, so the
/// app downloads them here on demand.
///
/// - Flatpak: `~/.var/app/io.github.totoshko88.RustConn/cli/`
/// - snap: `$SNAP_USER_DATA/cli/`
/// - native Linux: `$XDG_DATA_HOME/rustconn/cli/` (usually
///   `~/.local/share/rustconn/cli/`)
///
/// Returns `None` on native systems without managed installs (macOS is
/// EC-3b).
#[must_use]
pub fn get_cli_install_dir() -> Option<PathBuf> {
    if crate::flatpak::is_flatpak() {
        // In Flatpak, XDG_DATA_HOME points to ~/.var/app/<app-id>/data
        // We want ~/.var/app/<app-id>/cli
        return std::env::var("XDG_DATA_HOME").ok().map(|data_home| {
            PathBuf::from(data_home)
                .parent()
                .map(|p| p.join("cli"))
                .unwrap_or_else(|| PathBuf::from("cli"))
        });
    }

    // In a snap, use the writable per-user data directory.
    if let Some(dir) = crate::snap::get_cli_install_dir() {
        return Some(dir);
    }

    native_cli_install_dir()
}

/// Native Linux managed CLI directory.
fn native_cli_install_dir() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    native_cli_dir_from(
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        dirs::home_dir(),
    )
}

/// Pure form of [`native_cli_install_dir`] for tests.
fn native_cli_dir_from(xdg_data_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let base = xdg_data_home
        .filter(|path| path.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))?;
    Some(base.join("rustconn").join("cli"))
}

/// Whether `path` is a managed copy inside the CLI install directory.
#[must_use]
pub fn is_managed_path(path: &Path) -> bool {
    get_cli_install_dir().is_some_and(|dir| path.starts_with(dir))
}

/// Get all CLI directories that should be added to PATH
///
/// Returns a list of directories containing installed CLI binaries.
/// This is used to extend PATH for Local Shell sessions.
#[must_use]
pub fn get_cli_path_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    let Some(cli_dir) = get_cli_install_dir() else {
        return dirs;
    };

    let path_subdirs = [
        "python/bin",
        "aws-cli/bin",
        "aws-cli/v2/current/bin",
        "ssm-plugin/usr/local/sessionmanagerplugin/bin",
        "google-cloud-sdk/bin",
        "teleport",
        "tailscale",
        "cloudflared",
        "boundary",
        "bitwarden",
        "1password",
        "proton-pass",
        "tigervnc",
        "tigervnc/usr/bin",
        "kubectl",
        "hoop",
    ];

    for subdir in &path_subdirs {
        let path = cli_dir.join(subdir);
        if path.exists() && path.is_dir() {
            dirs.push(path);
        }
    }

    // Also check for versioned tailscale directory
    let tailscale_dir = cli_dir.join("tailscale");
    if tailscale_dir.exists()
        && let Ok(entries) = std::fs::read_dir(&tailscale_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && name.starts_with("tailscale_")
            {
                dirs.push(path);
            }
        }
    }

    dirs
}

/// The `PATH` for child processes: `PATH` plus the managed CLI directories
/// and, on macOS, the Homebrew directories a Finder launch lacks.
///
/// Natively the order is `PATH`, the Homebrew directories, the per-user
/// directories that exist (`~/bin`, `~/.local/bin`, `~/.cargo/bin`), then the
/// managed directories: the order [`crate::which::find_in_path`] searches. In
/// a sandbox the managed directories come first and no user directory is
/// added.
#[must_use]
pub fn get_extended_path() -> String {
    let cli_dirs = get_cli_path_dirs();
    let current_path = std::env::var("PATH").unwrap_or_default();

    // On macOS, GUI apps have minimal PATH. Add Homebrew and common tool dirs.
    #[cfg(target_os = "macos")]
    let extra_paths: Vec<&str> = {
        let macos_dirs: &[&str] = &[
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            // AWS Session Manager Plugin (official installer puts it here)
            "/usr/local/sessionmanagerplugin/bin",
            "/Applications/KeePassXC.app/Contents/MacOS",
        ];
        macos_dirs
            .iter()
            .filter(|dir| std::path::Path::new(*dir).exists() && !current_path.contains(*dir))
            .copied()
            .collect()
    };

    // A Vec like the macOS arm, so `&extra_paths` below is a needed borrow on
    // every target.
    #[cfg(not(target_os = "macos"))]
    let extra_paths: Vec<&str> = Vec::new();

    let managed: Vec<&str> = cli_dirs.iter().filter_map(|p| p.to_str()).collect();

    // Only the ones that exist, like the managed and Homebrew dirs above.
    let user_dirs: Vec<PathBuf> = dirs::home_dir()
        .map(|home| crate::which::user_bin_dirs(&home))
        .into_iter()
        .flatten()
        .filter(|dir| dir.is_dir())
        .collect();

    join_extended_path(
        &current_path,
        &extra_paths,
        &user_dirs,
        &managed,
        crate::is_sandboxed(),
    )
}

/// Joins `PATH`, the Homebrew extras, the per-user dirs and the managed CLI
/// dirs for child processes.
///
/// Natively: `PATH`, the extras, each user dir not listed yet, then the managed
/// dirs, so the system tool wins and the order is the one
/// [`crate::which::find_in_path`] searches. A client found in a user dir then
/// finds the programs next to it (`mosh` starts `mosh-client`). A sandbox gets
/// the managed dirs and extras first and no user dirs, as before.
fn join_extended_path(
    current_path: &str,
    extras: &[&str],
    user_dirs: &[PathBuf],
    managed: &[&str],
    sandboxed: bool,
) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if sandboxed {
        parts.extend(managed);
        parts.extend(extras);
        parts.push(current_path);
    } else {
        let listed = |dir: &Path| {
            current_path
                .split(':')
                .chain(extras.iter().copied())
                .chain(managed.iter().copied())
                .any(|entry| Path::new(entry) == dir)
        };
        parts.push(current_path);
        parts.extend(extras);
        parts.extend(
            user_dirs
                .iter()
                .filter(|dir| !listed(dir))
                .filter_map(|dir| dir.to_str()),
        );
        parts.extend(managed);
    }
    parts.retain(|part| !part.is_empty());
    parts.join(":")
}

/// Whether this process may install a managed component.
///
/// This is the install-capability question, separate from
/// [`crate::is_sandboxed`], which answers "am I confined". True inside a
/// confined sandbox (Flatpak/Snap), where downloads are the only way to get a
/// CLI, and on native Linux (EC-3a), where managed installs go to
/// `~/.local/share/rustconn/cli`. Native macOS managed installs are EC-3b and
/// stay false until that item ships.
#[must_use]
pub fn can_install_here() -> bool {
    crate::is_sandboxed() || cfg!(target_os = "linux")
}

/// Download and install a component
///
/// # Errors
///
/// Returns error if download, verification, or installation fails.
pub async fn install_component(
    component: &DownloadableComponent,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    if !can_install_here() {
        return Err(CliDownloadError::NotSandboxed);
    }

    // Native installs are allow-listed by checksum policy and target; a
    // SkipLatest/None component must not become reachable just because the
    // host is native.
    if !crate::is_sandboxed() && !component.is_natively_installable() {
        return Err(CliDownloadError::NotAvailable(format!(
            "{} is not available as a managed install on this system",
            component.name
        )));
    }

    if component.is_installed() {
        return Err(CliDownloadError::AlreadyInstalled);
    }

    if !component.is_downloadable() {
        return Err(CliDownloadError::NotAvailable(component.name.to_string()));
    }

    let cli_dir = get_cli_install_dir().ok_or(CliDownloadError::NotSandboxed)?;
    install_into(
        component,
        &cli_dir,
        SchemePolicy::HttpsOnly,
        progress_callback,
        cancel_token,
    )
    .await
}

/// [`install_component`] past its checks: installs `component` into
/// `cli_dir`, a `Download` component's download held to `scheme`.
async fn install_into(
    component: &DownloadableComponent,
    cli_dir: &Path,
    scheme: SchemePolicy,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    match component.install_method {
        // The path an update takes, so a failed install leaves the CLI dir as
        // it found it.
        InstallMethod::Download | InstallMethod::CustomScript => {
            update::update_managed_component(
                component,
                cli_dir,
                scheme,
                progress_callback,
                cancel_token,
            )
            .await
        }
        InstallMethod::Pip => {
            tokio::fs::create_dir_all(cli_dir.join(component.install_subdir)).await?;
            install_pip_component(component, cli_dir, progress_callback, cancel_token).await
        }
        InstallMethod::SystemPackage { .. } => Err(CliDownloadError::NotAvailable(
            "System packages must be installed via the system \
                 package manager"
                .to_string(),
        )),
    }
}

/// Uninstall a component
///
/// # Errors
///
/// Returns error if removal fails.
pub async fn uninstall_component(component: &DownloadableComponent) -> CliDownloadResult<()> {
    uninstall::uninstall_component_impl(component).await
}

/// Update a component (uninstall and reinstall)
///
/// # Errors
///
/// Returns error if update fails.
pub async fn update_component(
    component: &DownloadableComponent,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    update::update_component_impl(component, progress_callback, cancel_token).await
}

/// Get user-friendly error message for display
#[must_use]
pub fn get_user_friendly_error(error: &CliDownloadError) -> String {
    match error {
        CliDownloadError::DownloadFailed(_) => {
            "Download failed. Check your internet connection.".to_string()
        }
        CliDownloadError::ChecksumMismatch { .. } => {
            "Security verification failed. The download may be corrupted.".to_string()
        }
        CliDownloadError::NoChecksum => {
            "Cannot install: security checksum not available.".to_string()
        }
        CliDownloadError::ExtractionFailed(_) => {
            "Failed to extract the downloaded archive.".to_string()
        }
        CliDownloadError::PipInstallFailed(_) => "Python package installation failed.".to_string(),
        CliDownloadError::IoError(_) => "File system error occurred.".to_string(),
        CliDownloadError::NotSandboxed => {
            "This feature is only available in a snap or Flatpak.".to_string()
        }
        CliDownloadError::AlreadyInstalled => "Component is already installed.".to_string(),
        CliDownloadError::Cancelled => "Installation was cancelled.".to_string(),
        CliDownloadError::NotAvailable(name) => {
            format!("{name} is not available for download.")
        }
        CliDownloadError::TooLarge { .. } => {
            "The download is larger than the allowed size limit.".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_components_have_required_fields() {
        for component in DOWNLOADABLE_COMPONENTS {
            assert!(!component.id.is_empty());
            assert!(!component.name.is_empty());
            assert!(!component.description.is_empty());
            assert!(!component.binary_name.is_empty());
            assert!(!component.install_subdir.is_empty());

            match component.install_method {
                InstallMethod::Download | InstallMethod::CustomScript => {}
                InstallMethod::Pip => {
                    assert!(
                        component.pip_package.is_some(),
                        "Pip component {} must have pip_package",
                        component.id
                    );
                }
                InstallMethod::SystemPackage {
                    apt,
                    dnf,
                    pacman,
                    zypper,
                } => {
                    assert!(
                        apt.is_some() || dnf.is_some() || pacman.is_some() || zypper.is_some(),
                        "SystemPackage component {} needs at least one \
                         package name",
                        component.id
                    );
                }
            }
        }
    }

    #[test]
    fn test_get_component() {
        assert!(get_component("aws").is_some());
        assert!(get_component("nonexistent").is_none());
    }

    #[test]
    fn test_get_components_by_category() {
        let zero_trust = get_components_by_category(ComponentCategory::ZeroTrust);
        assert!(!zero_trust.is_empty());
        assert!(
            zero_trust
                .iter()
                .all(|c| c.category == ComponentCategory::ZeroTrust)
        );
    }

    #[test]
    fn test_sandbox_compatibility_flags() {
        let protocol = get_components_by_category(ComponentCategory::ProtocolClient);
        for c in &protocol {
            assert!(
                !c.works_in_sandbox,
                "Protocol client {} should not work in sandbox",
                c.id,
            );
        }

        let zero_trust = get_components_by_category(ComponentCategory::ZeroTrust);
        for c in &zero_trust {
            assert!(
                c.works_in_sandbox,
                "Zero Trust CLI {} should work in sandbox",
                c.id,
            );
        }

        let pw_managers = get_components_by_category(ComponentCategory::PasswordManager);
        for c in &pw_managers {
            assert!(
                c.works_in_sandbox,
                "Password manager {} should work in sandbox",
                c.id,
            );
        }

        let k8s = get_components_by_category(ComponentCategory::ContainerOrchestration);
        for c in &k8s {
            assert!(
                c.works_in_sandbox,
                "Container CLI {} should work in sandbox",
                c.id,
            );
        }

        let script_runners = get_components_by_category(ComponentCategory::ScriptRunner);
        assert!(!script_runners.is_empty());
        for c in &script_runners {
            assert!(
                c.works_in_sandbox,
                "Script runner library {} should work in sandbox",
                c.id,
            );
        }
    }

    #[test]
    fn the_pywinrm_component_is_a_sandbox_pip_package() {
        let component = get_component(PYWINRM_COMPONENT).expect("pywinrm is listed");
        assert_eq!(component.install_method, InstallMethod::Pip);
        assert_eq!(component.pip_package, Some("pywinrm"));
        assert!(component.is_downloadable());
        assert_ne!(
            component.install_subdir, "python/bin",
            "removing pywinrm must not delete the az and oci wrappers"
        );
    }

    #[test]
    fn the_pywinrm_wrapper_runs_python_with_the_component_path() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let component = get_component(PYWINRM_COMPONENT).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let path = runtime
            .block_on(install_pip::create_pip_wrapper_script(
                dir.path(),
                component,
            ))
            .unwrap();
        assert_eq!(path, dir.path().join("bin").join(component.binary_name));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("export PYTHONPATH="), "{text}");
        assert!(text.contains("exec python3 \"$@\""), "{text}");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn test_get_available_components_matches_environment() {
        let ids = |components: Vec<&DownloadableComponent>| {
            components.into_iter().map(|c| c.id).collect::<Vec<_>>()
        };
        let expected = if crate::is_sandboxed() {
            components::sandbox_components()
        } else if !can_install_here() {
            Vec::new()
        } else {
            DOWNLOADABLE_COMPONENTS
                .iter()
                .filter(|c| c.is_natively_installable())
                .collect()
        };
        assert_eq!(ids(get_available_components()), ids(expected));
    }

    /// The sandbox list is the pre-EC-3a filter, unchanged: the install gate
    /// split must not move a component into or out of a sandbox.
    #[test]
    fn sandbox_component_list_is_unchanged_by_the_gate_split() {
        let ids: Vec<_> = components::sandbox_components()
            .into_iter()
            .map(|c| c.id)
            .collect();
        let expected: Vec<_> = DOWNLOADABLE_COMPONENTS
            .iter()
            .filter(|c| c.works_in_sandbox && c.is_available_for_current_arch())
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, expected);
        assert!(!ids.contains(&"vncviewer"));
    }

    #[test]
    fn install_capability_is_separate_from_confinement() {
        // A sandbox can always install; native Linux can too since EC-3a, and
        // native macOS cannot until EC-3b.
        assert_eq!(
            can_install_here(),
            crate::is_sandboxed() || cfg!(target_os = "linux")
        );
        assert_eq!(
            crate::is_sandboxed(),
            crate::snap::is_snap() || crate::flatpak::is_flatpak()
        );
    }

    /// TigerVNC (`vncviewer`) is the only component that does not work in a
    /// sandbox, so the sandbox Components list never shows it. It has a
    /// `Static` checksum, so native Linux x86_64 offers it as a managed
    /// install; where managed installs are not available at all, the
    /// installer still refuses.
    #[test]
    fn tigervnc_has_no_sandbox_install_path() {
        let hidden: Vec<&str> = DOWNLOADABLE_COMPONENTS
            .iter()
            .filter(|c| !c.works_in_sandbox)
            .map(|c| c.id)
            .collect();
        assert_eq!(hidden, ["vncviewer"]);

        if !can_install_here() {
            let component = get_component("vncviewer").expect("vncviewer entry");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("runtime");
            let result = runtime.block_on(install_component(
                component,
                None,
                DownloadCancellation::new(),
            ));
            assert!(matches!(result, Err(CliDownloadError::NotSandboxed)));
        }
    }

    /// The native allow-list is exactly `Static`/`Published` with a build for
    /// the target. `SkipLatest` and `None` must stay unreachable natively.
    #[test]
    fn native_allow_list_is_checksum_policy_and_target() {
        for component in DOWNLOADABLE_COMPONENTS {
            for (os, arch) in [
                (NativeOs::Linux, NativeArch::X86_64),
                (NativeOs::Linux, NativeArch::Aarch64),
            ] {
                if component.is_natively_installable_for(os, arch) {
                    assert!(
                        matches!(
                            component.checksum,
                            ChecksumPolicy::Static(_) | ChecksumPolicy::Published
                        ),
                        "{} is natively installable with {:?}",
                        component.id,
                        component.checksum
                    );
                    assert!(
                        matches!(
                            component.install_method,
                            InstallMethod::Download | InstallMethod::CustomScript
                        ),
                        "{} is natively installable with {:?}",
                        component.id,
                        component.install_method
                    );
                }
            }
            if matches!(
                component.checksum,
                ChecksumPolicy::SkipLatest | ChecksumPolicy::None
            ) {
                assert!(
                    !component.is_natively_installable_for(NativeOs::Linux, NativeArch::X86_64),
                    "{} must not be natively installable",
                    component.id
                );
                assert!(
                    !component.is_natively_installable_for(NativeOs::Linux, NativeArch::Aarch64),
                    "{} must not be natively installable",
                    component.id
                );
            }
        }
    }

    #[test]
    fn native_allow_list_has_the_expected_components() {
        let ids = |arch| {
            DOWNLOADABLE_COMPONENTS
                .iter()
                .filter(|c| c.is_natively_installable_for(NativeOs::Linux, arch))
                .map(|c| c.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(NativeArch::X86_64),
            [
                "vncviewer",
                "tsh",
                "boundary",
                "hoop",
                "bw",
                "pass-cli",
                "kubectl"
            ]
        );
        // bw has no aarch64 build and vncviewer is x86_64-only.
        assert_eq!(
            ids(NativeArch::Aarch64),
            ["tsh", "boundary", "hoop", "pass-cli", "kubectl"]
        );
    }

    #[test]
    fn test_cli_install_dir_outside_a_sandbox() {
        if !crate::is_sandboxed() {
            if cfg!(target_os = "linux") {
                assert!(get_cli_install_dir().is_some());
            } else {
                assert!(get_cli_install_dir().is_none());
            }
        }
    }

    #[test]
    fn native_cli_dir_uses_xdg_then_home() {
        assert_eq!(
            native_cli_dir_from(Some(PathBuf::from("/xdg")), Some(PathBuf::from("/home/u"))),
            Some(PathBuf::from("/xdg/rustconn/cli"))
        );
        // A relative XDG_DATA_HOME is invalid per the XDG spec.
        assert_eq!(
            native_cli_dir_from(
                Some(PathBuf::from("relative/xdg")),
                Some(PathBuf::from("/home/u"))
            ),
            Some(PathBuf::from("/home/u/.local/share/rustconn/cli"))
        );
        assert_eq!(native_cli_dir_from(None, None), None);
    }

    #[test]
    fn extended_path_is_system_first_natively() {
        let managed = ["/managed"];
        assert_eq!(
            join_extended_path("/usr/bin", &[], &[], &managed, false),
            "/usr/bin:/managed"
        );
        assert_eq!(
            join_extended_path("/usr/bin", &[], &[], &managed, true),
            "/managed:/usr/bin"
        );
        assert_eq!(
            join_extended_path("/usr/bin", &[], &[], &[], false),
            "/usr/bin"
        );
        assert_eq!(
            join_extended_path("", &[], &[], &managed, false),
            "/managed"
        );
        assert_eq!(join_extended_path("", &[], &[], &[], false), "");
    }

    /// `find_in_path` searches `PATH` (with the Homebrew extras), then the user
    /// dirs, then the managed dirs. A native child gets them in that order, so
    /// a client found in a user dir finds the programs next to it (`mosh` and
    /// `mosh-client`).
    #[test]
    fn native_child_path_lists_user_dirs_between_system_and_managed() {
        let user = crate::which::user_bin_dirs(Path::new("/home/u"));
        let managed = ["/cli/kubectl", "/cli/teleport"];
        assert_eq!(
            join_extended_path("/usr/bin", &[], &user, &managed, false),
            "/usr/bin:/home/u/bin:/home/u/.local/bin:/home/u/.cargo/bin:/cli/kubectl:/cli/teleport"
        );
        // macOS: the Homebrew extras are searched with PATH, before the user dirs.
        assert_eq!(
            join_extended_path("/usr/bin", &["/opt/homebrew/bin"], &user[..1], &[], false),
            "/usr/bin:/opt/homebrew/bin:/home/u/bin"
        );
        // A user dir PATH already lists, with or without a trailing slash, is
        // not added again, and PATH itself is passed through as it was.
        assert_eq!(
            join_extended_path("/home/u/.local/bin/:/usr/bin", &[], &user, &managed, false),
            "/home/u/.local/bin/:/usr/bin:/home/u/bin:/home/u/.cargo/bin:/cli/kubectl:/cli/teleport"
        );
        assert_eq!(
            join_extended_path("", &[], &user[..1], &[], false),
            "/home/u/bin"
        );
        // The sandbox order is unchanged: managed dirs first, then the extras
        // and PATH, and no user dirs.
        assert_eq!(
            join_extended_path("/usr/bin", &["/extra"], &user, &managed, true),
            "/cli/kubectl:/cli/teleport:/extra:/usr/bin"
        );
    }

    #[test]
    fn test_cancellation_token() {
        let token = DownloadCancellation::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn test_download_progress_percentage() {
        let progress = DownloadProgress {
            downloaded: 50,
            total: Some(100),
            status: "test".to_string(),
        };
        assert!((progress.percentage() - 0.5).abs() < f64::EPSILON);

        let progress_no_total = DownloadProgress {
            downloaded: 50,
            total: None,
            status: "test".to_string(),
        };
        assert!((progress_no_total.percentage() - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_is_downloadable() {
        for component in DOWNLOADABLE_COMPONENTS {
            match component.install_method {
                InstallMethod::Download | InstallMethod::CustomScript => {
                    let expected = component.download_url_for_arch().is_some()
                        && !matches!(component.checksum, ChecksumPolicy::None);
                    assert_eq!(
                        component.is_downloadable(),
                        expected,
                        "Component {} downloadable mismatch",
                        component.id
                    );
                }
                InstallMethod::Pip => {
                    assert_eq!(
                        component.is_downloadable(),
                        component.pip_package.is_some(),
                        "Pip component {} downloadable mismatch",
                        component.id
                    );
                }
                InstallMethod::SystemPackage { .. } => {
                    assert!(
                        component.is_downloadable(),
                        "SystemPackage component {} should always be \
                         downloadable",
                        component.id
                    );
                }
            }
        }
    }

    #[test]
    fn test_user_friendly_errors() {
        let errors = vec![
            CliDownloadError::DownloadFailed("test".to_string()),
            CliDownloadError::ChecksumMismatch {
                expected: "a".to_string(),
                actual: "b".to_string(),
            },
            CliDownloadError::NoChecksum,
            CliDownloadError::Cancelled,
            CliDownloadError::NotAvailable("test".to_string()),
        ];

        for error in errors {
            let msg = get_user_friendly_error(&error);
            assert!(!msg.is_empty());
            assert!(!msg.contains("test") || matches!(error, CliDownloadError::NotAvailable(_)));
        }
    }

    #[test]
    fn test_pinned_versions_match_urls() {
        for component in DOWNLOADABLE_COMPONENTS {
            if let (Some(version), Some(url)) = (component.pinned_version, component.download_url) {
                assert!(
                    url.contains(version),
                    "Component '{}': pinned version '{}' not found in URL '{}'",
                    component.id,
                    version,
                    url,
                );
            }
        }
    }

    #[test]
    fn test_get_pinned_versions() {
        let pinned = get_pinned_versions();
        assert!(
            !pinned.is_empty(),
            "Should have at least one pinned version"
        );
        for (id, version) in &pinned {
            assert!(!id.is_empty());
            assert!(!version.is_empty());
            assert!(
                get_component(id).is_some(),
                "Pinned component '{id}' not found"
            );
        }
    }

    #[test]
    fn test_get_arch_returns_known_value() {
        let arch = get_arch();
        assert!(
            arch == "amd64" || arch == "arm64" || arch == "unknown",
            "Unexpected arch: {arch}"
        );
    }

    #[test]
    fn test_download_url_for_arch_returns_some() {
        for component in get_available_components() {
            if component.download_url.is_some() {
                assert!(
                    component.download_url_for_arch().is_some(),
                    "Component {} should have a download URL for current arch",
                    component.id
                );
            }
        }
    }

    #[test]
    fn test_detect_package_manager_returns_option() {
        let _ = detect_package_manager();
    }

    #[test]
    fn test_system_install_command() {
        let method = InstallMethod::SystemPackage {
            apt: Some("freerdp3-wayland"),
            dnf: Some("freerdp"),
            pacman: Some("freerdp"),
            zypper: None,
        };
        assert_eq!(
            get_system_install_command(&method, PackageManager::Apt),
            Some("sudo apt install freerdp3-wayland".to_string())
        );
        assert_eq!(
            get_system_install_command(&method, PackageManager::Dnf),
            Some("sudo dnf install freerdp".to_string())
        );
        assert_eq!(
            get_system_install_command(&method, PackageManager::Pacman),
            Some("sudo pacman -S freerdp".to_string())
        );
        assert_eq!(
            get_system_install_command(&method, PackageManager::Zypper),
            None
        );
    }

    #[test]
    fn test_system_install_command_wrong_method() {
        let method = InstallMethod::Download;
        assert_eq!(
            get_system_install_command(&method, PackageManager::Apt),
            None
        );
    }

    #[test]
    fn test_package_manager_display() {
        assert_eq!(PackageManager::Apt.to_string(), "apt");
        assert_eq!(PackageManager::Dnf.to_string(), "dnf");
        assert_eq!(PackageManager::Pacman.to_string(), "pacman");
        assert_eq!(PackageManager::Zypper.to_string(), "zypper");
    }

    #[test]
    fn test_system_package_is_downloadable() {
        let component = DownloadableComponent {
            id: "test-pkg",
            name: "Test Package",
            description: "A test system package",
            category: ComponentCategory::ProtocolClient,
            install_method: InstallMethod::SystemPackage {
                apt: Some("test-pkg"),
                dnf: None,
                pacman: None,
                zypper: None,
            },
            download_url: None,
            aarch64_url: None,
            native_builds: &[],
            checksum: ChecksumPolicy::None,
            pip_package: None,
            size_hint: "1 MB",
            binary_name: "test-pkg",
            install_subdir: "test-pkg",
            pinned_version: None,
            works_in_sandbox: false,
        };
        assert!(component.is_downloadable());
    }
}
