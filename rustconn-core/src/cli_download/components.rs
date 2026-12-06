use super::{ChecksumPolicy, ComponentCategory, DownloadableComponent, InstallMethod};

/// Operating system a native managed build targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOs {
    /// Linux, x86_64 or aarch64.
    Linux,
}

impl NativeOs {
    /// The operating system this process runs on, when it has native builds.
    #[must_use]
    pub fn current() -> Option<Self> {
        cfg!(target_os = "linux").then_some(Self::Linux)
    }
}

/// CPU architecture a native managed build targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeArch {
    /// 64-bit x86.
    X86_64,
    /// 64-bit ARM.
    Aarch64,
}

impl NativeArch {
    /// The architecture this process runs on, when it is a supported one.
    #[must_use]
    pub fn current() -> Option<Self> {
        if cfg!(target_arch = "x86_64") {
            Some(Self::X86_64)
        } else if cfg!(target_arch = "aarch64") {
            Some(Self::Aarch64)
        } else {
            None
        }
    }
}

/// One native build of a component.
///
/// `url` is the artifact for a `Download` component, or the vendor lookup /
/// manifest URL for a `CustomScript` installer that resolves the release
/// itself. It exists so native availability is explicit instead of reusing
/// `aarch64_url`, which for several custom installers is a manifest URL, not
/// an ARM binary.
#[derive(Debug, Clone, Copy)]
pub struct NativeBuild {
    /// Operating system.
    pub os: NativeOs,
    /// CPU architecture.
    pub arch: NativeArch,
    /// Artifact or release-lookup URL.
    pub url: &'static str,
}

/// Builds a Linux [`NativeBuild`] entry.
const fn nb(arch: NativeArch, url: &'static str) -> NativeBuild {
    NativeBuild {
        os: NativeOs::Linux,
        arch,
        url,
    }
}

/// All downloadable components
///
/// Note: Components without SHA256 checksums are marked as not downloadable.
/// SPICE viewer (remote-viewer) is not available as standalone download.
/// FreeRDP does not provide pre-built Linux binaries - users should install via system package.
pub static DOWNLOADABLE_COMPONENTS: &[DownloadableComponent] = &[
    // Protocol clients (optional for external fallback)
    //
    // TigerVNC installs only as a native managed copy on x86_64 (its
    // `native_builds` entry): `works_in_sandbox: false` keeps it out of the
    // Components dialog and `get_available_components` in a snap or Flatpak.
    // It is the one pinned, `Static`-checksum entry that
    // `scripts/check-cli-versions.sh` compares. SourceForge serves the tarball
    // at `<file>/download`, and the installer reads the archive type from the
    // name before that segment.
    DownloadableComponent {
        id: "vncviewer",
        name: "TigerVNC Viewer",
        description: "Optional for external VNC connections",
        category: ComponentCategory::ProtocolClient,
        install_method: InstallMethod::Download,
        download_url: Some(
            "https://sourceforge.net/projects/tigervnc/files/stable/1.16.2/\
             tigervnc-1.16.2.x86_64.tar.gz/download",
        ),
        aarch64_url: None,
        native_builds: &[nb(
            NativeArch::X86_64,
            "https://sourceforge.net/projects/tigervnc/files/stable/1.16.2/\
             tigervnc-1.16.2.x86_64.tar.gz/download",
        )],
        checksum: ChecksumPolicy::Static(
            "5b70c84baefc09a030cfc78315c34ccb55b2a0dde4092b7da67a1962c5f0dea6",
        ),
        pip_package: None,
        // 15,042,988 bytes (Content-Length of the pinned 1.16.2 tarball).
        size_hint: "~15 MB",
        binary_name: "vncviewer",
        install_subdir: "tigervnc",
        pinned_version: Some("1.16.2"),
        works_in_sandbox: false,
    },
    // Zero Trust CLIs
    DownloadableComponent {
        id: "aws",
        name: "AWS CLI",
        description: "For AWS SSM sessions",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://awscli.amazonaws.com/awscli-exe-linux-x86_64.zip"),
        aarch64_url: Some("https://awscli.amazonaws.com/awscli-exe-linux-aarch64.zip"),
        // SkipLatest: not on the native allow-list.
        native_builds: &[],
        checksum: ChecksumPolicy::SkipLatest,
        pip_package: None,
        size_hint: "~50 MB",
        binary_name: "aws",
        install_subdir: "aws-cli",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "session-manager-plugin",
        name: "AWS SSM Plugin",
        description: "Required for AWS SSM sessions",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::Download,
        download_url: Some(
            "https://s3.amazonaws.com/session-manager-downloads/plugin/latest/\
             ubuntu_64bit/session-manager-plugin.deb",
        ),
        aarch64_url: Some(
            "https://s3.amazonaws.com/session-manager-downloads/plugin/latest/\
             ubuntu_arm64/session-manager-plugin.deb",
        ),
        // A .deb, not a user-dir artifact: never a native managed install.
        native_builds: &[],
        checksum: ChecksumPolicy::SkipLatest,
        pip_package: None,
        size_hint: "~5 MB",
        binary_name: "session-manager-plugin",
        install_subdir: "ssm-plugin",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "gcloud",
        name: "Google Cloud CLI",
        description: "For GCP IAP tunnels",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::CustomScript,
        download_url: Some(
            "https://dl.google.com/dl/cloudsdk/channels/rapid/downloads/\
             google-cloud-cli-linux-x86_64.tar.gz",
        ),
        aarch64_url: Some(
            "https://dl.google.com/dl/cloudsdk/channels/rapid/downloads/\
             google-cloud-cli-linux-arm.tar.gz",
        ),
        // SkipLatest: not on the native allow-list.
        native_builds: &[],
        checksum: ChecksumPolicy::SkipLatest,
        pip_package: None,
        size_hint: "~500 MB",
        binary_name: "gcloud",
        install_subdir: "google-cloud-sdk/bin",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "az",
        name: "Azure CLI",
        description: "For Azure Bastion",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::Pip,
        download_url: None,
        aarch64_url: None,
        native_builds: &[],
        checksum: ChecksumPolicy::None,
        pip_package: Some("azure-cli"),
        size_hint: "~200 MB",
        binary_name: "az",
        install_subdir: "python/bin",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "oci",
        name: "OCI CLI",
        description: "For OCI Bastion",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::Pip,
        download_url: None,
        aarch64_url: None,
        native_builds: &[],
        checksum: ChecksumPolicy::None,
        pip_package: Some("oci-cli"),
        size_hint: "~50 MB",
        binary_name: "oci",
        install_subdir: "python/bin",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "tsh",
        name: "Teleport",
        description: "For Teleport access",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://api.github.com/repos/gravitational/teleport/releases/latest"),
        aarch64_url: Some("https://api.github.com/repos/gravitational/teleport/releases/latest"),
        native_builds: &[
            nb(
                NativeArch::X86_64,
                "https://api.github.com/repos/gravitational/teleport/releases/latest",
            ),
            nb(
                NativeArch::Aarch64,
                "https://api.github.com/repos/gravitational/teleport/releases/latest",
            ),
        ],
        checksum: ChecksumPolicy::Published,
        pip_package: None,
        size_hint: "~100 MB",
        binary_name: "tsh",
        install_subdir: "teleport",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "tailscale",
        name: "Tailscale",
        description: "For Tailscale SSH",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://pkgs.tailscale.com/stable/"),
        aarch64_url: Some("https://pkgs.tailscale.com/stable/"),
        // Needs tailscaled and a privileged socket: a user-dir binary is not
        // a usable install, so it is not on the native allow-list.
        native_builds: &[],
        checksum: ChecksumPolicy::Published,
        pip_package: None,
        size_hint: "~25 MB",
        binary_name: "tailscale",
        install_subdir: "tailscale",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "cloudflared",
        name: "Cloudflare Tunnel",
        description: "For Cloudflare Access",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::Download,
        download_url: Some(
            "https://github.com/cloudflare/cloudflared/releases/latest/download/\
             cloudflared-linux-amd64",
        ),
        aarch64_url: Some(
            "https://github.com/cloudflare/cloudflared/releases/latest/download/\
             cloudflared-linux-arm64",
        ),
        // SkipLatest: not on the native allow-list.
        native_builds: &[],
        checksum: ChecksumPolicy::SkipLatest,
        pip_package: None,
        size_hint: "~30 MB",
        binary_name: "cloudflared",
        install_subdir: "cloudflared",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "boundary",
        name: "HashiCorp Boundary",
        description: "For Boundary access",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://checkpoint-api.hashicorp.com/v1/check/boundary"),
        aarch64_url: Some("https://checkpoint-api.hashicorp.com/v1/check/boundary"),
        native_builds: &[
            nb(
                NativeArch::X86_64,
                "https://checkpoint-api.hashicorp.com/v1/check/boundary",
            ),
            nb(
                NativeArch::Aarch64,
                "https://checkpoint-api.hashicorp.com/v1/check/boundary",
            ),
        ],
        checksum: ChecksumPolicy::Published,
        pip_package: None,
        size_hint: "~50 MB",
        binary_name: "boundary",
        install_subdir: "boundary",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "hoop",
        name: "Hoop.dev",
        description: "For Hoop.dev access",
        category: ComponentCategory::ZeroTrust,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://releases.hoop.dev/release/latest.txt"),
        aarch64_url: Some("https://releases.hoop.dev/release/latest.txt"),
        native_builds: &[
            nb(
                NativeArch::X86_64,
                "https://releases.hoop.dev/release/latest.txt",
            ),
            nb(
                NativeArch::Aarch64,
                "https://releases.hoop.dev/release/latest.txt",
            ),
        ],
        checksum: ChecksumPolicy::Published,
        pip_package: None,
        size_hint: "~30 MB",
        binary_name: "hoop",
        install_subdir: "hoop",
        pinned_version: None,
        works_in_sandbox: true,
    },
    // Password manager CLIs
    DownloadableComponent {
        id: "bw",
        name: "Bitwarden CLI",
        description: "For Bitwarden integration",
        category: ComponentCategory::PasswordManager,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://api.github.com/repos/bitwarden/clients/releases"),
        aarch64_url: None,
        native_builds: &[nb(
            NativeArch::X86_64,
            "https://api.github.com/repos/bitwarden/clients/releases",
        )],
        checksum: ChecksumPolicy::Published,
        pip_package: None,
        size_hint: "~50 MB",
        binary_name: "bw",
        install_subdir: "bitwarden",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "op",
        name: "1Password CLI",
        description: "For 1Password integration",
        category: ComponentCategory::PasswordManager,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://app-updates.agilebits.com/check/1/0/CLI2/en/2.0.0/N"),
        aarch64_url: Some("https://app-updates.agilebits.com/check/1/0/CLI2/en/2.0.0/N"),
        // SkipLatest: not on the native allow-list.
        native_builds: &[],
        checksum: ChecksumPolicy::SkipLatest,
        pip_package: None,
        size_hint: "~15 MB",
        binary_name: "op",
        install_subdir: "1password",
        pinned_version: None,
        works_in_sandbox: true,
    },
    DownloadableComponent {
        id: "pass-cli",
        name: "Proton Pass CLI",
        description: "For Proton Pass integration",
        category: ComponentCategory::PasswordManager,
        install_method: InstallMethod::CustomScript,
        download_url: Some(super::install_custom::PROTON_PASS_MANIFEST_URL),
        aarch64_url: Some(super::install_custom::PROTON_PASS_MANIFEST_URL),
        native_builds: &[
            nb(
                NativeArch::X86_64,
                super::install_custom::PROTON_PASS_MANIFEST_URL,
            ),
            nb(
                NativeArch::Aarch64,
                super::install_custom::PROTON_PASS_MANIFEST_URL,
            ),
        ],
        checksum: ChecksumPolicy::Published,
        pip_package: None,
        size_hint: "~55 MB",
        binary_name: "pass-cli",
        install_subdir: "proton-pass",
        pinned_version: None,
        works_in_sandbox: true,
    },
    // Container orchestration CLIs
    DownloadableComponent {
        id: "kubectl",
        name: "kubectl",
        description: "Kubernetes CLI for pod shell connections",
        category: ComponentCategory::ContainerOrchestration,
        install_method: InstallMethod::CustomScript,
        download_url: Some("https://dl.k8s.io/release/stable.txt"),
        aarch64_url: Some("https://dl.k8s.io/release/stable.txt"),
        native_builds: &[
            nb(NativeArch::X86_64, "https://dl.k8s.io/release/stable.txt"),
            nb(NativeArch::Aarch64, "https://dl.k8s.io/release/stable.txt"),
        ],
        checksum: ChecksumPolicy::Published,
        pip_package: None,
        size_hint: "~50 MB",
        binary_name: "kubectl",
        install_subdir: "kubectl",
        pinned_version: None,
        works_in_sandbox: true,
    },
    // Libraries for Run Local Script
    DownloadableComponent {
        id: PYWINRM_COMPONENT,
        name: "pywinrm",
        description: "For PowerShell scripts on WinRM hosts",
        category: ComponentCategory::ScriptRunner,
        install_method: InstallMethod::Pip,
        download_url: None,
        aarch64_url: None,
        native_builds: &[],
        checksum: ChecksumPolicy::None,
        pip_package: Some("pywinrm"),
        size_hint: "~10 MB",
        // A python3 that can import winrm; the wrapper lands in `python/bin`.
        binary_name: "rustconn-winrm-python",
        // Not `python/bin`: uninstalling removes the whole subdir, which would
        // take the `az` and `oci` wrappers with it.
        install_subdir: "pywinrm",
        pinned_version: None,
        works_in_sandbox: true,
    },
];

/// The id of the `pywinrm` component, which Run Local Script needs for `.ps1`
/// scripts on WinRM hosts inside a sandbox.
pub const PYWINRM_COMPONENT: &str = "pywinrm";

impl DownloadableComponent {
    /// The native build for `os`/`arch`, when this component has one.
    #[must_use]
    pub fn native_build_for(&self, os: NativeOs, arch: NativeArch) -> Option<&'static NativeBuild> {
        self.native_builds
            .iter()
            .find(|build| build.os == os && build.arch == arch)
    }

    /// Whether a managed native install of this component is allowed for
    /// `os`/`arch`.
    ///
    /// The allow-list is the checksum policy: only `Static` or `Published`
    /// components are offered natively, and only when they have an explicit
    /// build for the target. `SkipLatest` and `None` stay unreachable.
    #[must_use]
    pub fn is_natively_installable_for(&self, os: NativeOs, arch: NativeArch) -> bool {
        matches!(
            self.checksum,
            ChecksumPolicy::Static(_) | ChecksumPolicy::Published
        ) && matches!(
            self.install_method,
            InstallMethod::Download | InstallMethod::CustomScript
        ) && self.native_build_for(os, arch).is_some()
    }

    /// Whether this component can be installed as a managed native copy on
    /// this machine. False inside a sandbox, which uses the sandbox list.
    #[must_use]
    pub fn is_natively_installable(&self) -> bool {
        if crate::is_sandboxed() {
            return false;
        }
        let (Some(os), Some(arch)) = (NativeOs::current(), NativeArch::current()) else {
            return false;
        };
        self.is_natively_installable_for(os, arch)
    }
}

/// Get component by ID
#[must_use]
pub fn get_component(id: &str) -> Option<&'static DownloadableComponent> {
    DOWNLOADABLE_COMPONENTS.iter().find(|c| c.id == id)
}

/// Get all components in a category
#[must_use]
pub fn get_components_by_category(
    category: ComponentCategory,
) -> Vec<&'static DownloadableComponent> {
    DOWNLOADABLE_COMPONENTS
        .iter()
        .filter(|c| c.category == category)
        .collect()
}

/// Returns components filtered for the current environment.
///
/// In a sandbox (snap or Flatpak), excludes components that require host
/// display access (e.g. xfreerdp, vncviewer). On ARM64, excludes components
/// without an ARM64 download URL. Outside a sandbox, managed installs are
/// available only where [`super::can_install_here`] says so; the native
/// allow-list narrows this further.
#[must_use]
pub fn get_available_components() -> Vec<&'static DownloadableComponent> {
    if crate::is_sandboxed() {
        return sandbox_components();
    }
    if !super::can_install_here() {
        return Vec::new();
    }
    DOWNLOADABLE_COMPONENTS
        .iter()
        .filter(|c| c.is_natively_installable())
        .collect()
}

/// The components a confined sandbox can install: those that work there and
/// have a build for this architecture. Kept as one function so the sandbox
/// list can be regression-tested against the pre-EC-3a behaviour.
#[must_use]
pub(super) fn sandbox_components() -> Vec<&'static DownloadableComponent> {
    DOWNLOADABLE_COMPONENTS
        .iter()
        .filter(|c| c.works_in_sandbox && c.is_available_for_current_arch())
        .collect()
}

/// Check installation status of all components
#[must_use]
pub fn get_installation_status() -> Vec<(&'static DownloadableComponent, bool)> {
    DOWNLOADABLE_COMPONENTS
        .iter()
        .map(|c| (c, c.is_installed()))
        .collect()
}

/// Returns `(component_id, version)` pairs for all components with
/// pinned versions. Useful for CI version-checking scripts.
#[must_use]
pub fn get_pinned_versions() -> Vec<(&'static str, &'static str)> {
    DOWNLOADABLE_COMPONENTS
        .iter()
        .filter_map(|c| c.pinned_version.map(|v| (c.id, v)))
        .collect()
}
