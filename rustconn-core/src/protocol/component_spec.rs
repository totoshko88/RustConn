//! Registry of the external programs RustConn talks to.
//!
//! One [`ComponentSpec`] per program: which binaries to look for, how to ask
//! them for a version, the oldest version that works, which protocols use it
//! and how to get it on each platform. It describes programs that are never
//! downloaded (`ssh`, FreeRDP, `telnet`) as well as the ones
//! [`crate::cli_download`] installs; a spec shares its `id` with the matching
//! [`DownloadableComponent`], which
//! stays the owner of the download data.
//!
//! The registry is data plus pure functions. [`component_status`] and
//! [`install_advice`] take probe results as arguments and never touch the
//! disk, so they run the same on every platform; the probing itself lives in
//! `protocol::detection`.

use std::path::PathBuf;

use crate::cli_download::{ChecksumPolicy, DownloadableComponent, InstallMethod};

use super::detection::version_meets_minimum;

/// One executable that can provide a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binary {
    /// File name looked up on the search path.
    pub name: &'static str,
    /// Display name reported when this binary is the one found.
    pub label: &'static str,
    /// Arguments that make the program print its version.
    pub version_args: &'static [&'static str],
    /// Oldest version that works with RustConn, when one is known.
    pub min_version: Option<&'static str>,
}

impl Binary {
    const fn new(
        name: &'static str,
        label: &'static str,
        version_args: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            label,
            version_args,
            min_version: None,
        }
    }

    const fn min(mut self, min_version: &'static str) -> Self {
        self.min_version = Some(min_version);
        self
    }
}

/// Platform an install option applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallPlatform {
    /// Every platform. A fallback: list platform-specific options first.
    Any,
    /// Linux, native packages and the Flatpak/Snap builds.
    Linux,
    /// macOS.
    MacOs,
}

impl InstallPlatform {
    /// The platform this build runs on. Anything that is not macOS reports as
    /// Linux, the only other platform RustConn is packaged for.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    fn covers(self, platform: Self) -> bool {
        self == Self::Any || self == platform
    }
}

/// A package manager whose command RustConn can show the user to copy. The
/// application never runs one itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackageManager {
    /// Debian, Ubuntu and derivatives.
    Apt,
    /// Fedora, RHEL and derivatives.
    Dnf,
    /// Arch Linux and derivatives.
    Pacman,
    /// openSUSE and SUSE Linux Enterprise.
    Zypper,
    /// Homebrew, on macOS (and Linux).
    Brew,
    /// RubyGems.
    Gem,
}

impl PackageManager {
    /// The program the command starts with, after an optional `sudo`.
    #[must_use]
    pub const fn program(self) -> &'static str {
        match self {
            Self::Apt => "apt",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Zypper => "zypper",
            Self::Brew => "brew",
            Self::Gem => "gem",
        }
    }
}

/// One command to copy and run in a terminal.
///
/// A static string written by hand next to a package name that was checked
/// against the distribution's package list. Nothing is interpolated into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageCommand {
    /// The package manager the command belongs to.
    pub manager: PackageManager,
    /// The complete command line.
    pub command: &'static str,
}

macro_rules! apt {
    ($package:literal) => {
        PackageCommand {
            manager: PackageManager::Apt,
            command: concat!("sudo apt install ", $package),
        }
    };
}
macro_rules! dnf {
    ($package:literal) => {
        PackageCommand {
            manager: PackageManager::Dnf,
            command: concat!("sudo dnf install ", $package),
        }
    };
}
macro_rules! pacman {
    ($package:literal) => {
        PackageCommand {
            manager: PackageManager::Pacman,
            command: concat!("sudo pacman -S --needed ", $package),
        }
    };
}
macro_rules! zypper {
    ($package:literal) => {
        PackageCommand {
            manager: PackageManager::Zypper,
            command: concat!("sudo zypper install ", $package),
        }
    };
}
macro_rules! brew {
    ($package:literal) => {
        PackageCommand {
            manager: PackageManager::Brew,
            command: concat!("brew install ", $package),
        }
    };
}
macro_rules! gem_user {
    ($package:literal) => {
        PackageCommand {
            manager: PackageManager::Gem,
            command: concat!("gem install --user-install ", $package),
        }
    };
}
macro_rules! brew_cask {
    ($package:literal) => {
        PackageCommand {
            manager: PackageManager::Brew,
            command: concat!("brew install --cask ", $package),
        }
    };
}

/// How to get a component on one platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallOption {
    /// Platform the hint is for.
    pub platform: InstallPlatform,
    /// Text shown to the user. Not translated here: callers pass it through
    /// `i18n`, as they do for the hints of the detection functions.
    pub hint: &'static str,
    /// Verified package-manager commands for this option. Empty when the
    /// package name is not known for a distribution: the option then stays
    /// prose, and a documentation link or note is all the user gets.
    pub commands: &'static [PackageCommand],
}

impl InstallOption {
    const fn new(platform: InstallPlatform, hint: &'static str) -> Self {
        Self {
            platform,
            hint,
            commands: &[],
        }
    }

    const fn with(mut self, commands: &'static [PackageCommand]) -> Self {
        self.commands = commands;
        self
    }
}

/// Description of one external program.
#[derive(Debug, Clone, Copy)]
pub struct ComponentSpec {
    /// Stable identifier. Equal to the `DownloadableComponent` id when the
    /// program can be downloaded.
    pub id: &'static str,
    /// Display name used while no binary is found.
    pub name: &'static str,
    /// Candidate executables in preference order. Empty for a component that
    /// is a library rather than a program (`pywinrm`).
    pub binaries: &'static [Binary],
    /// Protocols and features that use it (`ssh`, `rdp`, `zerotrust`, ...).
    pub protocols: &'static [&'static str],
    /// Install options, most specific platform first.
    pub install: &'static [InstallOption],
    /// The documentation section that covers it, as `docs/FILE.md#heading-slug`
    /// (GitHub's slug of the heading), when a suitable heading exists.
    /// `scripts/check-doc-anchors.sh` checks that it resolves.
    pub doc_anchor: Option<&'static str>,
}

impl ComponentSpec {
    /// The candidate binary called `name`.
    #[must_use]
    pub fn binary(&self, name: &str) -> Option<&'static Binary> {
        self.binaries.iter().find(|binary| binary.name == name)
    }

    /// The install hint for `platform`, if the spec has one.
    #[must_use]
    pub fn install_hint(&self, platform: InstallPlatform) -> Option<&'static str> {
        self.install
            .iter()
            .find(|option| option.platform.covers(platform))
            .map(|option| option.hint)
    }
}

/// Result of probing one candidate binary, as the caller found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The candidate's [`Binary::name`].
    pub binary: String,
    /// Where it was found.
    pub path: PathBuf,
    /// Parsed version, when the program reported one.
    pub version: Option<String>,
}

/// The identity a missing-client prompt needs, looked up from the registry.
///
/// Pure data: the launcher has already found the client missing, so this does
/// not probe the machine. It carries no translated text; the GUI passes
/// [`MissingClient::name`] through `i18n` and builds the prompt around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingClient {
    /// Registry id.
    pub id: &'static str,
    /// Display name, for the prompt and as a binary fallback.
    pub name: &'static str,
    /// The program to look for, when the component has one.
    pub binary: Option<&'static str>,
    /// Features that use it, so a launcher can check it is asking for the
    /// component it means.
    pub protocols: &'static [&'static str],
    /// The documentation section, as `docs/FILE.md#slug`.
    pub doc_anchor: Option<&'static str>,
}

/// The missing-client identity of `id`. `None` for an unknown id.
#[must_use]
pub fn missing_client(id: &str) -> Option<MissingClient> {
    let spec = component_spec(id)?;
    Some(MissingClient {
        id: spec.id,
        name: spec.name,
        binary: spec.binaries.first().map(|binary| binary.name),
        protocols: spec.protocols,
        doc_anchor: spec.doc_anchor,
    })
}

/// What [`component_status`] concluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentStatus {
    /// None of the spec's binaries was found.
    Missing,
    /// The first candidate in spec order that was found.
    Installed {
        /// Display name of the binary that was found.
        label: &'static str,
        /// Where it was found.
        path: PathBuf,
        /// Parsed version, when known.
        version: Option<String>,
        /// The binary's minimum version, when it has one.
        min_version: Option<&'static str>,
        /// Whether the version meets the binary's minimum.
        compatible: bool,
    },
}

/// Decides the status of component `id` from the probes of its binaries.
///
/// The spec's order wins over the order of `probes`. `None` for an unknown id.
#[must_use]
pub fn component_status(id: &str, probes: &[Probe]) -> Option<ComponentStatus> {
    let spec = component_spec(id)?;
    let found = spec.binaries.iter().find_map(|binary| {
        probes
            .iter()
            .find(|probe| probe.binary == binary.name)
            .map(|probe| (binary, probe))
    });
    Some(match found {
        None => ComponentStatus::Missing,
        Some((binary, probe)) => ComponentStatus::Installed {
            label: binary.label,
            path: probe.path.clone(),
            version: probe.version.clone(),
            min_version: binary.min_version,
            compatible: version_meets_minimum(probe.version.as_deref(), binary.min_version),
        },
    })
}

/// The install options of component `id` that apply to `platform`, in spec
/// order. Empty for an unknown id or when nothing applies.
#[must_use]
pub fn install_advice(id: &str, platform: InstallPlatform) -> Vec<&'static InstallOption> {
    component_spec(id).map_or_else(Vec::new, |spec| {
        spec.install
            .iter()
            .filter(|option| option.platform.covers(platform))
            .collect()
    })
}

/// Whether installing `component` skips an integrity check.
///
/// True for `SkipLatest` downloads and for pip installs, which run no hash
/// check at all. `Published` and `Static` fail the install on a missing or
/// wrong hash, so they are verified.
#[must_use]
pub fn is_unverified(component: &DownloadableComponent) -> bool {
    match component.checksum {
        ChecksumPolicy::SkipLatest => true,
        ChecksumPolicy::None => component.install_method == InstallMethod::Pip,
        ChecksumPolicy::Static(_) | ChecksumPolicy::Published => false,
    }
}

/// The spec with this id.
#[must_use]
pub fn component_spec(id: &str) -> Option<&'static ComponentSpec> {
    COMPONENT_SPECS.iter().copied().find(|spec| spec.id == id)
}

pub(super) static SSH: ComponentSpec = ComponentSpec {
    id: "ssh",
    name: "OpenSSH",
    binaries: &[Binary::new("ssh", "OpenSSH", &["-V"])],
    protocols: &["ssh"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install openssh-client (openssh-clients) package",
    )
    .with(&[
        apt!("openssh-client"),
        dnf!("openssh-clients"),
        pacman!("openssh"),
        zypper!("openssh"),
    ])],
    doc_anchor: Some("docs/USER_GUIDE.md#ssh"),
};

pub(super) static FREERDP: ComponentSpec = ComponentSpec {
    id: "freerdp",
    name: "RDP Client",
    // The `3`-suffixed binaries and the SDL client only ship with FreeRDP 3;
    // the unsuffixed names are what FreeRDP 2 installs (and some FreeRDP 3
    // packages too, which the version probe then reports). The order the
    // launcher tries them in is `freerdp_launch_order`, not this one.
    binaries: &[
        Binary::new("sdl-freerdp3", "FreeRDP 3", &["--version"]).min("3.0.0"),
        Binary::new("sdl-freerdp", "FreeRDP 3", &["--version"]).min("3.0.0"),
        Binary::new("xfreerdp3", "FreeRDP 3", &["--version"]).min("3.0.0"),
        Binary::new("xfreerdp", "FreeRDP 2", &["--version"]).min("2.0.0"),
        Binary::new("wlfreerdp3", "FreeRDP 3", &["--version"]).min("3.0.0"),
        Binary::new("wlfreerdp", "FreeRDP 2", &["--version"]).min("2.0.0"),
    ],
    protocols: &["rdp"],
    install: &[
        InstallOption::new(
            InstallPlatform::MacOs,
            "Install FreeRDP: brew install freerdp",
        )
        .with(&[brew!("freerdp")]),
        InstallOption::new(
            InstallPlatform::Any,
            "Install your release's FreeRDP package (freerdp3-wayland, freerdp2-x11 or \
             freerdp)",
        )
        .with(&[dnf!("freerdp"), pacman!("freerdp"), zypper!("freerdp")]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#choosing-the-freerdp-client"),
};

pub(super) static RDESKTOP: ComponentSpec = ComponentSpec {
    id: "rdesktop",
    name: "rdesktop",
    binaries: &[Binary::new("rdesktop", "rdesktop", &["--version"])],
    protocols: &["rdp"],
    install: &[
        InstallOption::new(
            InstallPlatform::MacOs,
            "rdesktop has no Homebrew package; use FreeRDP instead",
        ),
        InstallOption::new(InstallPlatform::Any, "Install rdesktop package").with(&[
            apt!("rdesktop"),
            dnf!("rdesktop"),
            pacman!("rdesktop"),
            zypper!("rdesktop"),
        ]),
    ],
    doc_anchor: None,
};

/// The VNC viewers RustConn can launch, in preference order.
pub(super) static VNC_VIEWER: ComponentSpec = ComponentSpec {
    id: "vnc-viewer",
    name: "VNC Client",
    binaries: &[
        Binary::new("vncviewer", "VNC Viewer", &["-h"]),
        Binary::new("tigervnc", "TigerVNC", &["-h"]),
        Binary::new("gvncviewer", "GTK-VNC Viewer", &["--help"]),
        Binary::new("xvnc4viewer", "RealVNC Viewer", &["-h"]),
        Binary::new("vinagre", "Vinagre", &["--version"]),
        Binary::new("remmina", "Remmina", &["--version"]),
        Binary::new("krdc", "KRDC", &["--version"]),
    ],
    protocols: &["vnc"],
    install: &[
        InstallOption::new(
            InstallPlatform::MacOs,
            "Install a VNC viewer (RealVNC or TigerVNC), or use macOS Screen Sharing",
        ),
        InstallOption::new(
            InstallPlatform::Any,
            "Install tigervnc-viewer (tigervnc) package. Alternatives: gvncviewer, remmina, krdc",
        )
        .with(&[
            apt!("tigervnc-viewer"),
            dnf!("tigervnc"),
            pacman!("tigervnc"),
            zypper!("tigervnc"),
        ]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#choosing-the-vnc-viewer"),
};

pub(super) static SPICE: ComponentSpec = ComponentSpec {
    id: "spice",
    name: "SPICE Client",
    binaries: &[Binary::new(
        "remote-viewer",
        "remote-viewer",
        &["--version"],
    )],
    protocols: &["spice"],
    install: &[
        // There is no Homebrew cask: virt-viewer is only in a third-party tap,
        // which is the user's choice to add, not ours to hand out.
        InstallOption::new(
            InstallPlatform::MacOs,
            "Install virt-viewer from the virt-manager project (no Homebrew package)",
        ),
        InstallOption::new(InstallPlatform::Any, "Install virt-viewer package").with(&[
            apt!("virt-viewer"),
            dnf!("virt-viewer"),
            pacman!("virt-viewer"),
            zypper!("virt-viewer"),
        ]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#spice"),
};

pub(super) static TELNET: ComponentSpec = ComponentSpec {
    id: "telnet",
    name: "Telnet",
    // No version flag: `telnet` has none, so it is started bare with stdin
    // closed and its first line of output is reported.
    binaries: &[Binary::new("telnet", "Telnet", &[])],
    protocols: &["telnet"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install telnet (inetutils-telnet) package",
    )
    .with(&[
        apt!("telnet"),
        dnf!("telnet"),
        pacman!("inetutils"),
        zypper!("telnet"),
        brew!("telnet"),
    ])],
    doc_anchor: Some("docs/USER_GUIDE.md#telnet"),
};

pub(super) static WAYPIPE: ComponentSpec = ComponentSpec {
    id: "waypipe",
    name: "waypipe",
    // The C-only build installs as `waypipe-c`.
    binaries: &[
        Binary::new("waypipe", "waypipe", &["--version"]),
        Binary::new("waypipe-c", "waypipe-c", &["--version"]),
    ],
    protocols: &["ssh"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install waypipe package").with(&[
            apt!("waypipe"),
            dnf!("waypipe"),
            pacman!("waypipe"),
            zypper!("waypipe"),
        ]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#waypipe-wayland-forwarding"),
};

pub(super) static PICOCOM: ComponentSpec = ComponentSpec {
    id: "picocom",
    name: "picocom",
    binaries: &[Binary::new("picocom", "picocom", &["--help"])],
    protocols: &["serial"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install picocom package").with(&[
            apt!("picocom"),
            dnf!("picocom"),
            pacman!("picocom"),
            zypper!("picocom"),
            brew!("picocom"),
        ]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#serial-console"),
};

pub(super) static MOSH: ComponentSpec = ComponentSpec {
    id: "mosh",
    name: "mosh",
    binaries: &[Binary::new("mosh", "mosh", &["--version"])],
    protocols: &["mosh"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install mosh package").with(&[
            apt!("mosh"),
            dnf!("mosh"),
            pacman!("mosh"),
            zypper!("mosh"),
            brew!("mosh"),
        ]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#mosh-protocol"),
};

pub(super) static MC: ComponentSpec = ComponentSpec {
    id: "mc",
    name: "Midnight Commander",
    binaries: &[Binary::new("mc", "Midnight Commander", &["--version"])],
    protocols: &["sftp"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install Midnight Commander (mc) package",
    )
    .with(&[
        apt!("mc"),
        dnf!("mc"),
        pacman!("mc"),
        zypper!("mc"),
        brew!("mc"),
    ])],
    doc_anchor: Some("docs/USER_GUIDE.md#sftp-file-browser"),
};

pub(super) static QUICSSH: ComponentSpec = ComponentSpec {
    id: "quicssh",
    name: "quicssh",
    binaries: &[Binary::new("quicssh", "quicssh", &["--version"])],
    protocols: &["ssh"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install quicssh (github.com/moul/quicssh) and make sure it is on PATH",
    )],
    doc_anchor: Some("docs/USER_GUIDE.md#quic-quicssh-proxycommand-preset"),
};

/// TigerVNC's own viewer, the one `DownloadableComponent` `vncviewer` installs.
static VNCVIEWER: ComponentSpec = ComponentSpec {
    id: "vncviewer",
    name: "TigerVNC Viewer",
    binaries: &[Binary::new("vncviewer", "TigerVNC Viewer", &["-h"])],
    protocols: &["vnc"],
    install: &[],
    doc_anchor: Some("docs/USER_GUIDE.md#choosing-the-vnc-viewer"),
};

pub(super) static AWS: ComponentSpec = ComponentSpec {
    id: "aws",
    name: "AWS CLI (SSM)",
    binaries: &[Binary::new("aws", "AWS CLI (SSM)", &["--version"])],
    protocols: &["zerotrust"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install awscli package").with(&[brew!("awscli")]),
    ],
    doc_anchor: Some("docs/ZERO_TRUST.md#aws-session-manager"),
};

/// Needs the Session Manager plugin next to the AWS CLI. Not probed by core
/// detection; the version flag is the vendor's and has not been run here.
static SESSION_MANAGER_PLUGIN: ComponentSpec = ComponentSpec {
    id: "session-manager-plugin",
    name: "AWS Session Manager plugin",
    binaries: &[Binary::new(
        "session-manager-plugin",
        "AWS Session Manager plugin",
        &["--version"],
    )],
    protocols: &["zerotrust"],
    install: &[],
    doc_anchor: Some("docs/ZERO_TRUST.md#aws-session-manager"),
};

pub(super) static GCLOUD: ComponentSpec = ComponentSpec {
    id: "gcloud",
    name: "Google Cloud CLI",
    binaries: &[Binary::new("gcloud", "Google Cloud CLI", &["--version"])],
    protocols: &["zerotrust"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install google-cloud-cli package",
    )],
    doc_anchor: Some("docs/ZERO_TRUST.md#gcp-iap-tunnel"),
};

pub(super) static AZ: ComponentSpec = ComponentSpec {
    id: "az",
    name: "Azure CLI",
    binaries: &[Binary::new("az", "Azure CLI", &["--version"])],
    protocols: &["zerotrust"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install azure-cli package")
            .with(&[brew!("azure-cli")]),
    ],
    doc_anchor: Some("docs/ZERO_TRUST.md#azure-bastion"),
};

pub(super) static OCI: ComponentSpec = ComponentSpec {
    id: "oci",
    name: "OCI CLI",
    binaries: &[Binary::new("oci", "OCI CLI", &["--version"])],
    protocols: &["zerotrust"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install oci-cli package")
            .with(&[brew!("oci-cli")]),
    ],
    doc_anchor: Some("docs/ZERO_TRUST.md#oci-bastion"),
};

pub(super) static CLOUDFLARED: ComponentSpec = ComponentSpec {
    id: "cloudflared",
    name: "Cloudflare CLI",
    binaries: &[Binary::new("cloudflared", "Cloudflare CLI", &["--version"])],
    protocols: &["zerotrust"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install cloudflared package")
            .with(&[pacman!("cloudflared"), brew!("cloudflared")]),
    ],
    doc_anchor: Some("docs/ZERO_TRUST.md#cloudflare-access"),
};

pub(super) static TSH: ComponentSpec = ComponentSpec {
    id: "tsh",
    name: "Teleport CLI",
    binaries: &[Binary::new("tsh", "Teleport CLI", &["version"])],
    protocols: &["zerotrust"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install teleport package",
    )],
    doc_anchor: Some("docs/ZERO_TRUST.md#teleport"),
};

pub(super) static TAILSCALE: ComponentSpec = ComponentSpec {
    id: "tailscale",
    name: "Tailscale CLI",
    binaries: &[Binary::new("tailscale", "Tailscale CLI", &["--version"])],
    protocols: &["zerotrust"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install tailscale package")
            .with(&[pacman!("tailscale"), brew!("tailscale")]),
    ],
    doc_anchor: Some("docs/ZERO_TRUST.md#tailscale-ssh"),
};

pub(super) static BOUNDARY: ComponentSpec = ComponentSpec {
    id: "boundary",
    name: "Boundary CLI",
    binaries: &[Binary::new("boundary", "Boundary CLI", &["version"])],
    protocols: &["zerotrust"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install boundary package",
    )],
    doc_anchor: Some("docs/ZERO_TRUST.md#hashicorp-boundary"),
};

pub(super) static HOOP: ComponentSpec = ComponentSpec {
    id: "hoop",
    name: "Hoop.dev",
    binaries: &[Binary::new("hoop", "Hoop.dev", &["version"])],
    protocols: &["zerotrust"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install: https://hoop.dev/docs/installing",
    )],
    doc_anchor: Some("docs/ZERO_TRUST.md#hoopdev"),
};

pub(super) static KUBECTL: ComponentSpec = ComponentSpec {
    id: "kubectl",
    name: "kubectl",
    binaries: &[Binary::new("kubectl", "kubectl", &["version", "--client"])],
    protocols: &["kubernetes"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install kubectl package")
            .with(&[pacman!("kubectl"), brew!("kubectl")]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#kubernetes-shell"),
};

/// The Bitwarden CLI. A `const` of its own because the Secrets detection
/// (core and GUI) looks this program up itself and reads its name and version
/// arguments from here.
pub const BW_CLI: Binary = Binary::new("bw", "Bitwarden CLI", &["--version"]);
/// The 1Password CLI, shared with the Secrets detection like [`BW_CLI`].
pub const OP_CLI: Binary = Binary::new("op", "1Password CLI", &["--version"]);
/// The Proton Pass CLI, shared with the Secrets detection like [`BW_CLI`].
pub const PASS_CLI_CLI: Binary = Binary::new("pass-cli", "Proton Pass CLI", &["--version"]);

// The three password-manager CLIs are probed by `secret::detection`, which this
// registry does not replace yet; they are listed so every downloadable
// component has a spec. Version flags are the vendors' and were not run here.
static BW: ComponentSpec = ComponentSpec {
    id: "bw",
    name: "Bitwarden CLI",
    binaries: &[BW_CLI],
    protocols: &["secrets"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install the Bitwarden CLI (bw)")
            .with(&[pacman!("bitwarden-cli"), brew!("bitwarden-cli")]),
    ],
    doc_anchor: Some("docs/BITWARDEN_SETUP.md#bitwarden-secret-backend-setup-guide"),
};

static OP: ComponentSpec = ComponentSpec {
    id: "op",
    name: "1Password CLI",
    binaries: &[OP_CLI],
    protocols: &["secrets"],
    install: &[InstallOption::new(
        InstallPlatform::MacOs,
        "Install the 1Password CLI: brew install --cask 1password-cli",
    )
    .with(&[brew_cask!("1password-cli")])],
    doc_anchor: Some("docs/USER_GUIDE.md#1password-not-working"),
};

static PASS_CLI: ComponentSpec = ComponentSpec {
    id: "pass-cli",
    name: "Proton Pass CLI",
    binaries: &[PASS_CLI_CLI],
    protocols: &["secrets"],
    install: &[],
    doc_anchor: Some("docs/USER_GUIDE.md#proton-pass-not-working"),
};

/// The WinRM client. Runs on the host in a Flatpak and not at all in a Snap,
/// so a probe here finds only a native install.
static EVIL_WINRM: ComponentSpec = ComponentSpec {
    id: "evil-winrm",
    name: "evil-winrm",
    // shortcut: `-h` is the flag the client is known to accept; whether it has
    // a version flag was not checked, so the version shows only if the help
    // text carries one. Replace with the real flag when someone runs it.
    binaries: &[Binary::new(
        super::winrm::WINRM_CLIENT,
        "evil-winrm",
        &["-h"],
    )],
    protocols: &["winrm"],
    install: &[
        InstallOption::new(
            InstallPlatform::MacOs,
            "Install Homebrew's Ruby (brew install ruby), then gem install --user-install \
             evil-winrm, and put the launcher on PATH",
        ),
        InstallOption::new(
            InstallPlatform::Any,
            "Install evil-winrm: gem install --user-install evil-winrm (needs Ruby), or your \
             distribution's package",
        )
        .with(&[gem_user!("evil-winrm")]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#winrm-windows-powershell"),
};

/// The KeePassXC command-line helper the KeePass backend runs.
// shortcut: on macOS the helper sits inside KeePassXC.app, not on PATH, so a
// plain probe misses it; the Secrets detection knows the bundle path.
static KEEPASSXC: ComponentSpec = ComponentSpec {
    id: "keepassxc",
    name: "KeePassXC",
    binaries: &[Binary::new("keepassxc-cli", "KeePassXC", &["--version"])],
    protocols: &["secrets"],
    install: &[
        InstallOption::new(
            InstallPlatform::MacOs,
            "Install KeePassXC: brew install --cask keepassxc",
        )
        .with(&[brew_cask!("keepassxc")]),
        InstallOption::new(InstallPlatform::Any, "Install keepassxc package").with(&[
            apt!("keepassxc"),
            dnf!("keepassxc"),
            pacman!("keepassxc"),
            zypper!("keepassxc"),
        ]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#keepass-not-working"),
};

/// passwordstore.org. The openSUSE package is called `password-store`.
static PASS: ComponentSpec = ComponentSpec {
    id: "pass",
    name: "pass",
    binaries: &[Binary::new("pass", "pass", &["--version"])],
    protocols: &["secrets"],
    install: &[
        InstallOption::new(InstallPlatform::Any, "Install pass package").with(&[
            apt!("pass"),
            dnf!("pass"),
            pacman!("pass"),
            zypper!("password-store"),
            brew!("pass"),
        ]),
    ],
    doc_anchor: Some("docs/USER_GUIDE.md#pass-passwordstoreorg-not-working"),
};

/// The Passbolt command line (`go-passbolt-cli`). Only Homebrew packages it;
/// other systems download a release from GitHub.
static PASSBOLT: ComponentSpec = ComponentSpec {
    id: "passbolt",
    name: "Passbolt CLI",
    // shortcut: `--version` was not run against a real build; if it is not
    // accepted the row shows installed with no version.
    binaries: &[Binary::new("passbolt", "Passbolt CLI", &["--version"])],
    protocols: &["secrets"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install go-passbolt-cli: github.com/passbolt/go-passbolt-cli",
    )
    .with(&[brew!("go-passbolt-cli")])],
    doc_anchor: Some("docs/USER_GUIDE.md#passbolt-not-working"),
};

/// A Python library, not a program: nothing to look up on the search path.
static PYWINRM: ComponentSpec = ComponentSpec {
    id: "pywinrm",
    name: "pywinrm",
    binaries: &[],
    protocols: &["winrm"],
    install: &[InstallOption::new(
        InstallPlatform::Any,
        "Install the Python package pywinrm (pip install pywinrm)",
    )],
    doc_anchor: Some("docs/USER_GUIDE.md#winrm-windows-powershell"),
};

/// Every component RustConn knows about.
pub static COMPONENT_SPECS: &[&ComponentSpec] = &[
    &SSH,
    &FREERDP,
    &RDESKTOP,
    &VNC_VIEWER,
    &SPICE,
    &TELNET,
    &WAYPIPE,
    &PICOCOM,
    &MOSH,
    &MC,
    &QUICSSH,
    &VNCVIEWER,
    &AWS,
    &SESSION_MANAGER_PLUGIN,
    &GCLOUD,
    &AZ,
    &OCI,
    &CLOUDFLARED,
    &TSH,
    &TAILSCALE,
    &BOUNDARY,
    &HOOP,
    &KUBECTL,
    &BW,
    &OP,
    &PASS_CLI,
    &PYWINRM,
    &EVIL_WINRM,
    &KEEPASSXC,
    &PASS,
    &PASSBOLT,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_download::DOWNLOADABLE_COMPONENTS;
    use std::collections::HashSet;

    /// The Secrets detection reads these three; pin what it relies on.
    #[test]
    fn secret_cli_binaries_keep_their_names_and_version_flag() {
        for (binary, name) in [(BW_CLI, "bw"), (OP_CLI, "op"), (PASS_CLI_CLI, "pass-cli")] {
            assert_eq!(binary.name, name);
            assert_eq!(binary.version_args, ["--version"]);
            assert_eq!(
                component_spec(name).and_then(|s| s.binary(name)),
                Some(&binary)
            );
        }
    }

    /// Commands are static strings the user copies. Shape rules: plain ASCII
    /// words, no shell metacharacters or newlines, the first word is `sudo`
    /// (only in front of the command's own package manager), `brew` or `gem`.
    #[test]
    fn install_commands_have_a_safe_shape() {
        let mut count = 0;
        for spec in COMPONENT_SPECS {
            for option in spec.install {
                for command in option.commands {
                    count += 1;
                    let text = command.command;
                    let context = format!("{}: {text}", spec.id);
                    assert!(
                        text.chars().all(
                            |c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '.' | '_')
                        ),
                        "{context}: only words, spaces, `-`, `.` and `_`"
                    );
                    let words: Vec<&str> = text.split(' ').collect();
                    assert!(words.iter().all(|word| !word.is_empty()), "{context}");
                    let program = if words[0] == "sudo" {
                        assert!(
                            matches!(
                                command.manager,
                                PackageManager::Apt
                                    | PackageManager::Dnf
                                    | PackageManager::Pacman
                                    | PackageManager::Zypper
                            ),
                            "{context}: sudo only with a system package manager"
                        );
                        words[1]
                    } else {
                        assert!(
                            matches!(command.manager, PackageManager::Brew | PackageManager::Gem),
                            "{context}: a system package manager needs sudo"
                        );
                        words[0]
                    };
                    assert_eq!(program, command.manager.program(), "{context}");
                    assert!(words.len() >= 3, "{context}: names a package");
                }
            }
        }
        assert!(count > 40, "the table has commands ({count})");
    }

    #[test]
    fn missing_client_is_the_registry_identity() {
        let winrm = missing_client("evil-winrm").expect("evil-winrm");
        assert_eq!(winrm.id, "evil-winrm");
        assert_eq!(winrm.name, "evil-winrm");
        assert_eq!(winrm.binary, Some("evil-winrm"));
        assert_eq!(winrm.protocols, ["winrm"]);
        assert_eq!(
            winrm.doc_anchor,
            Some("docs/USER_GUIDE.md#winrm-windows-powershell")
        );

        // A library has no binary to look for.
        let pywinrm = missing_client("pywinrm").expect("pywinrm");
        assert_eq!(pywinrm.binary, None);
        assert!(missing_client("no-such-component").is_none());

        // Every prompt can carry a doc link or start a plan from the id.
        for spec in COMPONENT_SPECS {
            let client = missing_client(spec.id).expect("listed spec");
            assert_eq!(client.id, spec.id);
            assert_eq!(client.name, spec.name);
            assert!(!client.name.is_empty());
            assert_eq!(client.doc_anchor, spec.doc_anchor);
            assert_eq!(client.protocols, spec.protocols);
        }
    }

    #[test]
    fn secret_and_winrm_clients_are_in_the_registry() {
        for (id, binary, protocol) in [
            ("evil-winrm", "evil-winrm", "winrm"),
            ("keepassxc", "keepassxc-cli", "secrets"),
            ("pass", "pass", "secrets"),
            ("passbolt", "passbolt", "secrets"),
        ] {
            let spec = component_spec(id).unwrap_or_else(|| panic!("no spec `{id}`"));
            assert_eq!(spec.binaries.first().map(|b| b.name), Some(binary));
            assert_eq!(spec.protocols, [protocol]);
            assert!(spec.doc_anchor.is_some(), "{id}");
            assert!(!spec.install.is_empty(), "{id}");
        }
        assert_eq!(
            super::super::winrm::WINRM_CLIENT,
            "evil-winrm",
            "the spec reads the launcher's name"
        );
    }

    #[test]
    fn spec_ids_are_unique() {
        let mut seen = HashSet::new();
        for spec in COMPONENT_SPECS {
            assert!(seen.insert(spec.id), "duplicate spec id {}", spec.id);
        }
    }

    #[test]
    fn every_downloadable_component_has_a_spec() {
        for component in DOWNLOADABLE_COMPONENTS {
            let spec = component_spec(component.id)
                .unwrap_or_else(|| panic!("no spec for downloadable `{}`", component.id));
            if !spec.binaries.is_empty() {
                assert_eq!(
                    spec.binaries.first().map(|binary| binary.name),
                    Some(component.binary_name),
                    "`{}`: the spec's first binary is the one the installer puts down",
                    component.id
                );
            }
        }
    }

    #[test]
    fn candidate_names_are_unique_within_a_spec() {
        for spec in COMPONENT_SPECS {
            let mut seen = HashSet::new();
            for binary in spec.binaries {
                assert!(seen.insert(binary.name), "{}: {}", spec.id, binary.name);
            }
        }
    }

    #[test]
    fn install_advice_is_filtered_by_platform() {
        let mac = install_advice("freerdp", InstallPlatform::MacOs);
        let linux = install_advice("freerdp", InstallPlatform::Linux);
        assert_eq!(mac.len(), 2);
        assert_eq!(mac[0].hint, "Install FreeRDP: brew install freerdp");
        assert_eq!(linux.len(), 1);
        assert_eq!(
            linux[0].hint,
            "Install your release's FreeRDP package (freerdp3-wayland, freerdp2-x11 or freerdp)"
        );
        assert!(install_advice("no-such-component", InstallPlatform::Linux).is_empty());
        assert!(install_advice("vncviewer", InstallPlatform::Linux).is_empty());

        assert_eq!(
            component_spec("spice").and_then(|s| s.install_hint(InstallPlatform::MacOs)),
            Some("Install virt-viewer from the virt-manager project (no Homebrew package)")
        );
        assert_eq!(
            component_spec("spice").and_then(|s| s.install_hint(InstallPlatform::Linux)),
            Some("Install virt-viewer package")
        );
    }

    fn probe(binary: &str, version: Option<&str>) -> Probe {
        Probe {
            binary: binary.to_string(),
            path: PathBuf::from("/bin").join(binary),
            version: version.map(str::to_string),
        }
    }

    #[test]
    fn status_follows_spec_order_and_minimum() {
        assert_eq!(component_status("nope", &[]), None);
        assert_eq!(
            component_status("freerdp", &[probe("ssh", None)]),
            Some(ComponentStatus::Missing)
        );

        // xfreerdp3 is listed after sdl-freerdp3, so the SDL client wins even
        // when its probe comes second.
        let both = [
            probe("xfreerdp3", Some("3.1.0")),
            probe("sdl-freerdp3", Some("3.2.0")),
        ];
        match component_status("freerdp", &both) {
            Some(ComponentStatus::Installed {
                label,
                version,
                compatible,
                ..
            }) => {
                assert_eq!(label, "FreeRDP 3");
                assert_eq!(version.as_deref(), Some("3.2.0"));
                assert!(compatible);
            }
            other => panic!("unexpected status {other:?}"),
        }

        // An old build behind a `3` name is flagged, an unknown version too.
        for (version, expected) in [
            (Some("2.11.7"), false),
            (None, false),
            (Some("3.0.0"), true),
        ] {
            match component_status("freerdp", &[probe("xfreerdp3", version)]) {
                Some(ComponentStatus::Installed { compatible, .. }) => {
                    assert_eq!(compatible, expected, "{version:?}");
                }
                other => panic!("unexpected status {other:?}"),
            }
        }

        // No minimum: always compatible.
        assert!(matches!(
            component_status("ssh", &[probe("ssh", None)]),
            Some(ComponentStatus::Installed {
                compatible: true,
                ..
            })
        ));
    }

    #[test]
    fn unverified_components_are_the_pinned_list() {
        let mut unverified: Vec<&str> = DOWNLOADABLE_COMPONENTS
            .iter()
            .filter(|component| is_unverified(component))
            .map(|component| component.id)
            .collect();
        unverified.sort_unstable();
        let mut expected = [
            "aws",
            "session-manager-plugin",
            "gcloud",
            "cloudflared",
            "op",
            "az",
            "oci",
            "pywinrm",
        ];
        expected.sort_unstable();
        assert_eq!(unverified, expected);
    }

    #[test]
    fn is_unverified_rule_per_policy() {
        let base = DOWNLOADABLE_COMPONENTS
            .iter()
            .find(|component| component.id == "kubectl")
            .cloned()
            .expect("kubectl is downloadable");
        let with = |checksum, install_method| DownloadableComponent {
            install_method,
            checksum,
            ..base.clone()
        };
        assert!(is_unverified(&with(
            ChecksumPolicy::SkipLatest,
            InstallMethod::Download
        )));
        assert!(is_unverified(&with(
            ChecksumPolicy::None,
            InstallMethod::Pip
        )));
        assert!(!is_unverified(&with(
            ChecksumPolicy::None,
            InstallMethod::Download
        )));
        assert!(!is_unverified(&with(
            ChecksumPolicy::Published,
            InstallMethod::Pip
        )));
        assert!(!is_unverified(&with(
            ChecksumPolicy::Static("x"),
            InstallMethod::Download
        )));
    }

    /// Sample `version_args` output of each program with a probe, and what
    /// the shared parser makes of it. The expectations are the parser's
    /// behaviour as shipped, quirks included.
    #[test]
    fn version_parser_table() {
        use super::super::detection::parse_version;
        let table: &[(&str, &str, Option<&str>)] = &[
            (
                "ssh",
                "OpenSSH_9.6p1 Ubuntu-3ubuntu13, OpenSSL 3.0.13 30 Jan 2024",
                Some("OpenSSH_9.6p1"),
            ),
            (
                "freerdp",
                "This is FreeRDP version 3.26.0 (3.26.0)",
                Some("3.26.0"),
            ),
            (
                "freerdp",
                "This is FreeRDP version 2.10.0 (2.10.0)",
                Some("2.10.0"),
            ),
            ("rdesktop", "rdesktop 1.9.0", Some("rdesktop 1.9.0")),
            (
                "vnc-viewer",
                "TigerVNC Viewer 64-bit v1.12.0\nBuilt on: 2023-01-15",
                Some("TigerVNC Viewer 64-bit v1.12.0"),
            ),
            (
                "spice",
                "remote-viewer version 11.0",
                Some("remote-viewer version 11.0"),
            ),
            ("waypipe", "waypipe 0.11.0", Some("0.11.0")),
            (
                "aws",
                "aws-cli/2.15.17 Python/3.11.6 Linux/6.5.0 exe/x86_64.ubuntu.22 prompt/off",
                Some("aws-cli/2.15.17 Python/3.11.6 Linux/6.5.0 exe/x86_64.ubuntu.22 prompt/off"),
            ),
            (
                "gcloud",
                "Google Cloud SDK 480.0.0\nbq 2.0.101\ncore 2024.04.19",
                Some("Google Cloud SDK 480.0.0"),
            ),
            (
                "az",
                "azure-cli                         2.82.0 *\ncore                              2.82.0 *",
                Some("2.82.0"),
            ),
            (
                "tsh",
                "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12",
                Some("v18.6.5"),
            ),
            (
                "hoop",
                "{\"version\":\"1.59.3\",\"git_commit\":\"abc\"}",
                Some("1.59.3"),
            ),
            (
                "kubectl",
                "Client Version: v1.30.0\nKustomize Version: v5.0.4",
                Some("Client Version: v1.30.0"),
            ),
            ("telnet", "", None),
        ];
        for (id, output, expected) in table {
            assert!(component_spec(id).is_some(), "spec `{id}`");
            assert_eq!(
                parse_version(output).as_deref(),
                *expected,
                "{id}: {output}"
            );
        }
    }

    /// `scripts/check-cli-versions.sh` lists every registry component, either as
    /// a checked one or in UNCHECKED_COMPONENTS with a reason, so a new
    /// component cannot be added without someone deciding how it is checked.
    #[test]
    fn every_registry_id_is_in_check_cli_versions() {
        let script = include_str!("../../../scripts/check-cli-versions.sh");
        let rows = |array: &str| -> Vec<(String, String)> {
            let start = script
                .find(&format!("\n{array}=("))
                .unwrap_or_else(|| panic!("{array} array missing"));
            script[start..]
                .lines()
                .skip(1)
                .take_while(|line| line.trim() != ")")
                .filter_map(|line| line.trim().trim_matches('"').split_once('|'))
                .map(|(id, rest)| (id.to_string(), rest.to_string()))
                .collect()
        };
        let checked = rows("COMPONENTS");
        let unchecked = rows("UNCHECKED_COMPONENTS");

        let mut listed: Vec<&str> = checked
            .iter()
            .chain(&unchecked)
            .map(|(id, _)| id.as_str())
            .collect();
        listed.sort_unstable();
        let mut expected: Vec<&str> = COMPONENT_SPECS.iter().map(|spec| spec.id).collect();
        expected.sort_unstable();
        assert_eq!(
            listed, expected,
            "script and registry must list the same ids once each"
        );

        for (id, reason) in &unchecked {
            assert!(!reason.trim().is_empty(), "{id} needs a reason");
        }
    }

    /// Anchors are `docs/FILE.md#slug`; the components without one are the ones
    /// with no suitable heading yet. `scripts/check-doc-anchors.sh` checks that
    /// each anchor resolves.
    #[test]
    fn doc_anchors_have_a_file_and_a_slug() {
        for spec in COMPONENT_SPECS {
            if let Some(anchor) = spec.doc_anchor {
                let (path, slug) = anchor.split_once('#').expect("anchor has a #slug");
                assert!(
                    path.starts_with("docs/") && path.to_ascii_lowercase().ends_with(".md"),
                    "{anchor}"
                );
                assert!(!slug.is_empty() && !slug.contains(['#', ' ']), "{anchor}");
            }
        }
        let mut without: Vec<&str> = COMPONENT_SPECS
            .iter()
            .filter(|spec| spec.doc_anchor.is_none())
            .map(|spec| spec.id)
            .collect();
        without.sort_unstable();
        assert_eq!(without, ["rdesktop"]);
    }
}
