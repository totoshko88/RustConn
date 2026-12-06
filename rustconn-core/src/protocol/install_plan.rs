//! What to tell a user who needs a component that is not installed.
//!
//! [`install_plan`] is a pure function of a registry id and a [`HostInfo`], so
//! every host kind is tested without a machine of that kind. Reading the host
//! ([`HostInfo::detect`]) is a separate thin function over the pure
//! [`package_manager_from_os_release`].
//!
//! The application never runs a package manager: a plan holds text to copy,
//! nothing to execute. Inside a Flatpak or a Snap the host's package manager
//! is out of reach, so those plans never carry a command.

use std::path::Path;

use crate::cli_download::DOWNLOADABLE_COMPONENTS;

use super::component_spec::{
    ComponentSpec, InstallPlatform, PackageCommand, PackageManager, component_spec,
};

/// Operating system family the application runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    /// Linux, any distribution.
    Linux,
    /// macOS.
    MacOs,
}

/// CPU architecture of the host, for native managed-install availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostArch {
    /// 64-bit x86.
    X86_64,
    /// 64-bit ARM.
    Aarch64,
    /// An architecture EC-3a does not target.
    Other,
}

/// Confinement the application runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxKind {
    /// Not confined: a native package, an AppImage or a build from source.
    None,
    /// Flatpak.
    Flatpak,
    /// Snap.
    Snap,
}

/// The facts about the machine that decide which advice applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostInfo {
    /// Operating system family.
    pub os: HostOs,
    /// The package manager of the host, when it is known and reachable.
    /// Always `None` in a sandbox.
    pub package_manager: Option<PackageManager>,
    /// Confinement of the running application.
    pub sandbox: SandboxKind,
    /// Whether the host is RHEL or a rebuild of it (CentOS, Rocky, Alma).
    /// Those distributions lack Fedora's packages, so a plan gives notes
    /// rather than Fedora commands.
    pub rhel_family: bool,
    /// CPU architecture, used for native managed-install availability.
    pub arch: HostArch,
}

impl HostInfo {
    /// Reads the machine this process runs on.
    #[must_use]
    pub fn detect() -> Self {
        let sandbox = if crate::flatpak::is_flatpak() {
            SandboxKind::Flatpak
        } else if crate::snap::is_snap() {
            SandboxKind::Snap
        } else {
            SandboxKind::None
        };
        let os = if cfg!(target_os = "macos") {
            HostOs::MacOs
        } else {
            HostOs::Linux
        };
        let os_release = (sandbox == SandboxKind::None && os == HostOs::Linux)
            .then(|| {
                ["/etc/os-release", "/usr/lib/os-release"]
                    .iter()
                    .find_map(|path| std::fs::read_to_string(path).ok())
            })
            .flatten();
        let package_manager = match (sandbox, os) {
            (SandboxKind::None, HostOs::MacOs) => ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
                .iter()
                .any(|path| Path::new(path).is_file())
                .then_some(PackageManager::Brew),
            // The sandbox's own os-release describes the runtime, not the host.
            (SandboxKind::None, HostOs::Linux) => os_release
                .as_deref()
                .and_then(package_manager_from_os_release),
            _ => None,
        };
        let rhel_family = os_release
            .as_deref()
            .is_some_and(rhel_family_from_os_release);
        let arch = if cfg!(target_arch = "x86_64") {
            HostArch::X86_64
        } else if cfg!(target_arch = "aarch64") {
            HostArch::Aarch64
        } else {
            HostArch::Other
        };
        Self {
            os,
            package_manager,
            sandbox,
            rhel_family,
            arch,
        }
    }
}

/// `ID` and every `ID_LIKE` word of an `os-release` file, lower-cased.
fn os_release_ids(text: &str) -> Vec<String> {
    let value = |key: &str| {
        text.lines()
            .filter_map(|line| line.trim().split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.trim().trim_matches(['"', '\'']).to_ascii_lowercase())
            .unwrap_or_default()
    };
    let like = value("ID_LIKE");
    std::iter::once(value("ID"))
        .chain(like.split_whitespace().map(str::to_string))
        .filter(|word| !word.is_empty())
        .collect()
}

/// The package manager of the distribution an `os-release` file describes.
///
/// Looks at `ID`, then at each word of `ID_LIKE`. `None` for a distribution
/// without a known package manager.
#[must_use]
pub fn package_manager_from_os_release(text: &str) -> Option<PackageManager> {
    os_release_ids(text)
        .iter()
        .find_map(|word| match word.as_str() {
            "debian" | "ubuntu" => Some(PackageManager::Apt),
            "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => Some(PackageManager::Dnf),
            "arch" | "manjaro" | "endeavouros" => Some(PackageManager::Pacman),
            "suse" | "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" | "sles" | "sled" => {
                Some(PackageManager::Zypper)
            }
            _ => None,
        })
}

/// Whether an `os-release` file describes RHEL or one of its rebuilds.
///
/// Fedora is not one of them: it carries the packages the registry's dnf
/// commands name. RHEL-family hosts get notes instead.
fn rhel_family_from_os_release(text: &str) -> bool {
    os_release_ids(text)
        .iter()
        .any(|word| matches!(word.as_str(), "rhel" | "centos" | "rocky" | "almalinux"))
}

/// What to show for one missing component on one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    /// Commands to copy, verified for this host's package manager. Empty in a
    /// sandbox and for components without a verified package.
    pub commands: Vec<PackageCommand>,
    /// The documentation section, as `docs/FILE.md#slug`. Turning it into a
    /// URL is the caller's job.
    pub docs: Option<&'static str>,
    /// Untranslated explanation, present whenever `commands` is empty.
    pub note: Option<String>,
    /// Whether RustConn can install a managed copy of it on this native host.
    /// False in a sandbox and on hosts without native managed installs.
    pub managed: bool,
    /// Whether the Components dialog can download it here: inside a sandbox
    /// for components that work there, or natively for the allow-list.
    pub in_app_download: bool,
}

/// Whether component `id` is on the native managed allow-list for `host`.
fn native_managed(id: &str, host: HostInfo) -> bool {
    if host.sandbox != SandboxKind::None {
        return false;
    }
    let os = match host.os {
        HostOs::Linux => crate::cli_download::NativeOs::Linux,
        HostOs::MacOs => return false,
    };
    let arch = match host.arch {
        HostArch::X86_64 => crate::cli_download::NativeArch::X86_64,
        HostArch::Aarch64 => crate::cli_download::NativeArch::Aarch64,
        HostArch::Other => return false,
    };
    DOWNLOADABLE_COMPONENTS
        .iter()
        .any(|component| component.id == id && component.is_natively_installable_for(os, arch))
}

/// Whether component `id` can be downloaded by the Components dialog on
/// `host`: in a sandbox for components that work there, or natively for the
/// allow-list.
fn in_app_download(id: &str, host: HostInfo) -> bool {
    if host.sandbox == SandboxKind::None {
        return native_managed(id, host);
    }
    DOWNLOADABLE_COMPONENTS
        .iter()
        .any(|component| component.id == id && component.works_in_sandbox)
}

/// The install plan of component `id` on `host`. `None` for an unknown id.
///
/// The plan always has a command, a documentation link or a note.
#[must_use]
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "callers hold one HostInfo and pass it to many plans"
)]
pub fn install_plan(id: &str, host: &HostInfo) -> Option<InstallPlan> {
    let spec = component_spec(id)?;
    let commands = if host.sandbox == SandboxKind::None && !host.rhel_family {
        commands_for(spec, *host)
    } else {
        Vec::new()
    };
    let note = if commands.is_empty() {
        Some(note_for(spec, *host))
    } else {
        None
    };
    Some(InstallPlan {
        commands,
        docs: spec.doc_anchor,
        note,
        managed: native_managed(id, *host),
        in_app_download: in_app_download(id, *host),
    })
}

fn commands_for(spec: &ComponentSpec, host: HostInfo) -> Vec<PackageCommand> {
    let platform = platform_of(host);
    spec.install
        .iter()
        .filter(|option| option.platform == InstallPlatform::Any || option.platform == platform)
        .flat_map(|option| option.commands.iter().copied())
        .filter(|command| {
            // RubyGems needs a Ruby the distribution provides; macOS's own Ruby
            // is not one to install gems into (see the WinRM documentation).
            if command.manager == PackageManager::Gem {
                host.os == HostOs::Linux
            } else {
                Some(command.manager) == host.package_manager
            }
        })
        .collect()
}

const fn platform_of(host: HostInfo) -> InstallPlatform {
    match host.os {
        HostOs::Linux => InstallPlatform::Linux,
        HostOs::MacOs => InstallPlatform::MacOs,
    }
}

fn note_for(spec: &ComponentSpec, host: HostInfo) -> String {
    let name = spec.name;
    match host.sandbox {
        SandboxKind::Flatpak | SandboxKind::Snap => {
            if in_app_download(spec.id, host) {
                return format!("{name} can be downloaded from inside the app (Components).");
            }
            if host.sandbox == SandboxKind::Snap {
                return if spec.id == "evil-winrm" {
                    "evil-winrm cannot run inside the Snap. Connect to Windows over SSH instead."
                        .to_string()
                } else {
                    let docs = if spec.doc_anchor.is_some() {
                        " See the documentation for what the Snap supports."
                    } else {
                        ""
                    };
                    format!("{name} cannot be installed from inside the Snap.{docs}")
                };
            }
            if spec.id == "evil-winrm" {
                // It is a Ruby gem, not a distro package. The host advice that
                // works is a user gem in a host terminal, so it stays text.
                return "Install Ruby and RubyGems on the host, then run in a host terminal: \
                        gem install --user-install evil-winrm. Put the launcher on the login \
                        shell's PATH."
                    .to_string();
            }
            if spec.id == "telnet" {
                // Both Flatpak manifests build GNU inetutils with its telnet
                // client, so this note shows only when `/app/bin/telnet` is
                // missing from the installation. A host binary cannot run
                // inside the sandbox, so host-install advice would be a dead
                // end.
                return "The RustConn Flatpak includes a telnet client, but this installation \
                        has none, and one installed on the host cannot run inside the sandbox. \
                        Reinstall the Flatpak, or use a native package of RustConn for Telnet \
                        connections."
                    .to_string();
            }
            if spec.id == "mosh" {
                // Neither Flatpak manifest builds mosh, and RustConn looks it
                // up and starts it inside the sandbox only, so a mosh
                // installed on the host is never used.
                return "This Flatpak does not include mosh, and one installed on the host \
                        cannot run inside the sandbox. Use a native package of RustConn for \
                        MOSH connections."
                    .to_string();
            }
            let docs = if spec.doc_anchor.is_some() {
                " See the documentation for how the Flatpak uses it."
            } else {
                ""
            };
            format!(
                "Install {name} on the host system with its package manager. The Flatpak \
                 sandbox cannot do it.{docs}"
            )
        }
        SandboxKind::None => {
            let base = spec.install_hint(platform_of(host)).map_or_else(
                || {
                    if spec.doc_anchor.is_some() {
                        format!(
                            "No package-manager command is known for {name}. See the \
                             documentation or the vendor's website."
                        )
                    } else {
                        format!(
                            "No package-manager command is known for {name}. Install it from \
                             your distribution or the vendor's website."
                        )
                    }
                },
                str::to_string,
            );
            if host.rhel_family {
                format!(
                    "{base} On RHEL-family systems this package may be in EPEL or a vendor \
                     repository, not the base repositories."
                )
            } else {
                base
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "test helpers mirror the public signature"
)]
mod tests {
    use super::*;
    use crate::protocol::COMPONENT_SPECS;

    const fn host(
        os: HostOs,
        package_manager: Option<PackageManager>,
        sandbox: SandboxKind,
    ) -> HostInfo {
        HostInfo {
            os,
            package_manager,
            sandbox,
            rhel_family: false,
            arch: HostArch::X86_64,
        }
    }

    /// The same host on a RHEL rebuild (Rocky, Alma, CentOS).
    const fn rhel(host: HostInfo) -> HostInfo {
        HostInfo {
            rhel_family: true,
            ..host
        }
    }

    const DEBIAN: HostInfo = host(HostOs::Linux, Some(PackageManager::Apt), SandboxKind::None);
    const FEDORA: HostInfo = host(HostOs::Linux, Some(PackageManager::Dnf), SandboxKind::None);
    const RHEL: HostInfo = rhel(FEDORA);
    const ARCH: HostInfo = host(
        HostOs::Linux,
        Some(PackageManager::Pacman),
        SandboxKind::None,
    );
    const SUSE: HostInfo = host(
        HostOs::Linux,
        Some(PackageManager::Zypper),
        SandboxKind::None,
    );
    const UNKNOWN_LINUX: HostInfo = host(HostOs::Linux, None, SandboxKind::None);
    const MACOS: HostInfo = host(HostOs::MacOs, Some(PackageManager::Brew), SandboxKind::None);
    const MACOS_NO_BREW: HostInfo = host(HostOs::MacOs, None, SandboxKind::None);
    const FLATPAK: HostInfo = host(HostOs::Linux, None, SandboxKind::Flatpak);
    const SNAP: HostInfo = host(HostOs::Linux, None, SandboxKind::Snap);

    fn commands(id: &str, host: &HostInfo) -> Vec<&'static str> {
        install_plan(id, host)
            .expect("known id")
            .commands
            .iter()
            .map(|c| c.command)
            .collect()
    }

    fn every_spec_has_a_plan(host: &HostInfo) {
        for spec in COMPONENT_SPECS {
            let plan =
                install_plan(spec.id, host).unwrap_or_else(|| panic!("no plan for `{}`", spec.id));
            let note = plan.note.as_deref().unwrap_or("");
            assert!(
                !plan.commands.is_empty() || plan.docs.is_some() || !note.trim().is_empty(),
                "`{}` has an empty plan on {host:?}",
                spec.id
            );
            assert!(
                plan.commands.is_empty() || plan.note.is_none(),
                "`{}`: a plan with commands needs no note",
                spec.id
            );
            assert_eq!(plan.managed, native_managed(spec.id, *host));
        }
    }

    #[test]
    fn install_plan_debian_covers_every_spec() {
        every_spec_has_a_plan(&DEBIAN);
        assert_eq!(commands("telnet", &DEBIAN), ["sudo apt install telnet"]);
        assert_eq!(
            commands("ssh", &DEBIAN),
            ["sudo apt install openssh-client"]
        );
    }

    #[test]
    fn install_plan_fedora_covers_every_spec() {
        every_spec_has_a_plan(&FEDORA);
        assert_eq!(
            commands("ssh", &FEDORA),
            ["sudo dnf install openssh-clients"]
        );
    }

    /// RHEL and its rebuilds get notes, never Fedora's commands.
    #[test]
    fn install_plan_rhel_family_gets_notes_not_fedora_commands() {
        every_spec_has_a_plan(&RHEL);
        for spec in COMPONENT_SPECS {
            let plan = install_plan(spec.id, &RHEL).unwrap();
            assert!(plan.commands.is_empty(), "{} on RHEL", spec.id);
            assert!(
                plan.note
                    .as_deref()
                    .is_some_and(|note| note.contains("EPEL")),
                "{} on RHEL",
                spec.id
            );
        }
        // Fedora keeps its commands.
        assert_eq!(commands("mosh", &FEDORA), ["sudo dnf install mosh"]);
    }

    #[test]
    fn install_plan_arch_and_suse_cover_every_spec() {
        every_spec_has_a_plan(&ARCH);
        every_spec_has_a_plan(&SUSE);
        assert_eq!(
            commands("telnet", &ARCH),
            ["sudo pacman -S --needed inetutils"]
        );
        assert_eq!(commands("mosh", &SUSE), ["sudo zypper install mosh"]);
    }

    #[test]
    fn install_plan_macos_covers_every_spec() {
        every_spec_has_a_plan(&MACOS);
        every_spec_has_a_plan(&MACOS_NO_BREW);
        assert_eq!(commands("freerdp", &MACOS), ["brew install freerdp"]);
        // No Homebrew cask or formula exists for these, so macOS gets a note.
        for id in ["spice", "rdesktop"] {
            let plan = install_plan(id, &MACOS).unwrap();
            assert!(plan.commands.is_empty(), "{id}");
            assert!(plan.note.is_some(), "{id}");
        }
        assert!(
            install_plan("spice", &MACOS)
                .unwrap()
                .note
                .unwrap()
                .contains("no Homebrew package")
        );
        assert!(
            install_plan("rdesktop", &MACOS)
                .unwrap()
                .note
                .unwrap()
                .contains("use FreeRDP")
        );
        assert!(commands("freerdp", &MACOS_NO_BREW).is_empty());
        // A Linux package manager never shows up on macOS and vice versa.
        assert!(
            commands("mosh", &MACOS)
                .iter()
                .all(|c| c.starts_with("brew "))
        );
        assert!(commands("waypipe", &MACOS).is_empty());
    }

    #[test]
    fn install_plan_unknown_linux_falls_back_to_a_note() {
        every_spec_has_a_plan(&UNKNOWN_LINUX);
        let plan = install_plan("mosh", &UNKNOWN_LINUX).unwrap();
        assert!(plan.commands.is_empty());
        assert_eq!(plan.note.as_deref(), Some("Install mosh package"));
    }

    #[test]
    fn install_plan_flatpak_and_snap_never_carry_a_command() {
        for sandbox in [&FLATPAK, &SNAP] {
            every_spec_has_a_plan(sandbox);
            for spec in COMPONENT_SPECS {
                let plan = install_plan(spec.id, sandbox).unwrap();
                assert!(plan.commands.is_empty(), "{} on {sandbox:?}", spec.id);
                assert!(plan.note.is_some(), "{} on {sandbox:?}", spec.id);
            }
        }
        // Even a sandbox that claims a package manager gets no command.
        let odd = host(
            HostOs::Linux,
            Some(PackageManager::Apt),
            SandboxKind::Flatpak,
        );
        assert!(commands("mosh", &odd).is_empty());
        assert!(
            install_plan("kubectl", &FLATPAK)
                .unwrap()
                .note
                .unwrap()
                .contains("Components")
        );
        // The Flatpak runs `remote-viewer` on the host, so its note sends the
        // user to the host's package manager.
        assert!(
            install_plan("spice", &FLATPAK)
                .unwrap()
                .note
                .unwrap()
                .contains("on the host system with its package manager")
        );
    }

    /// Both Flatpak manifests bundle a telnet client (GNU inetutils), so the
    /// note, which shows only when it is missing, must not deny it, and must
    /// not send the user to a host package manager whose telnet the sandbox
    /// cannot run.
    #[test]
    fn install_plan_flatpak_telnet_names_the_bundled_client() {
        let plan = install_plan("telnet", &FLATPAK).unwrap();
        assert!(plan.commands.is_empty());
        let note = plan.note.unwrap();
        assert!(note.contains("includes a telnet client"), "{note}");
        assert!(!note.contains("does not include"), "{note}");
        assert!(!note.contains("with its package manager"), "{note}");
    }

    /// Neither Flatpak manifest bundles mosh, and a mosh on the host is never
    /// used, so the note points at a native package instead of the host.
    #[test]
    fn install_plan_flatpak_mosh_points_at_a_native_package() {
        let plan = install_plan("mosh", &FLATPAK).unwrap();
        assert!(plan.commands.is_empty());
        assert!(!plan.in_app_download);
        let note = plan.note.unwrap();
        assert!(note.contains("does not include mosh"), "{note}");
        assert!(note.contains("native package of RustConn"), "{note}");
        assert!(!note.contains("with its package manager"), "{note}");
    }

    /// The two Flatpak notes above describe the manifests: each of them (the
    /// Flathub one, and the release and local-build ones in
    /// `packaging/flatpak/`) builds GNU inetutils with its telnet client, and
    /// none builds mosh. A manifest change that breaks either has to change
    /// `note_for` as well.
    #[test]
    fn flatpak_telnet_and_mosh_notes_match_the_manifests() {
        /// Every module of a manifest, nested modules included.
        fn collect_modules<'a>(value: &'a serde_yaml::Value, out: &mut Vec<&'a serde_yaml::Value>) {
            let Some(modules) = value
                .get("modules")
                .and_then(serde_yaml::Value::as_sequence)
            else {
                return;
            };
            for module in modules {
                if module.get("name").is_some() {
                    out.push(module);
                }
                collect_modules(module, out);
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for manifest in [
            "packaging/flatpak/io.github.totoshko88.RustConn.yml",
            "packaging/flatpak/io.github.totoshko88.RustConn.local.yml",
            "packaging/flathub/io.github.totoshko88.RustConn.yml",
        ] {
            let text = std::fs::read_to_string(root.join(manifest)).expect("readable manifest");
            let yaml: serde_yaml::Value = serde_yaml::from_str(&text).expect("valid YAML");
            let mut modules = Vec::new();
            collect_modules(&yaml, &mut modules);
            let named = |name: &str| {
                modules
                    .iter()
                    .copied()
                    .find(|m| m.get("name").and_then(serde_yaml::Value::as_str) == Some(name))
            };
            let inetutils =
                named("inetutils").unwrap_or_else(|| panic!("{manifest} builds no inetutils"));
            let opts: Vec<&str> = inetutils
                .get("config-opts")
                .and_then(serde_yaml::Value::as_sequence)
                .map(|opts| opts.iter().filter_map(serde_yaml::Value::as_str).collect())
                .unwrap_or_default();
            for off in ["--disable-telnet", "--disable-clients"] {
                assert!(
                    !opts.contains(&off),
                    "{manifest}: inetutils is built with {off}"
                );
            }
            assert!(named("mosh").is_none(), "{manifest} builds mosh");
        }
    }

    #[test]
    fn install_plan_secret_clients_and_winrm() {
        assert_eq!(
            commands("pass", &SUSE),
            ["sudo zypper install password-store"]
        );
        assert_eq!(commands("pass", &DEBIAN), ["sudo apt install pass"]);
        assert_eq!(
            commands("keepassxc", &ARCH),
            ["sudo pacman -S --needed keepassxc"]
        );
        assert_eq!(
            commands("keepassxc", &MACOS),
            ["brew install --cask keepassxc"]
        );
        assert_eq!(
            commands("passbolt", &MACOS),
            ["brew install go-passbolt-cli"]
        );
        assert!(commands("passbolt", &DEBIAN).is_empty());
        // evil-winrm: a user gem on Linux, a note about Homebrew's Ruby on macOS.
        assert_eq!(
            commands("evil-winrm", &DEBIAN),
            ["gem install --user-install evil-winrm"]
        );
        assert_eq!(
            commands("evil-winrm", &UNKNOWN_LINUX),
            ["gem install --user-install evil-winrm"]
        );
        assert!(commands("evil-winrm", &MACOS).is_empty());
        assert!(
            install_plan("evil-winrm", &MACOS)
                .unwrap()
                .note
                .unwrap()
                .contains("Homebrew's Ruby")
        );
        assert!(
            install_plan("evil-winrm", &SNAP)
                .unwrap()
                .note
                .unwrap()
                .contains("cannot run inside the Snap")
        );
        let flatpak = install_plan("evil-winrm", &FLATPAK).unwrap();
        assert!(flatpak.commands.is_empty());
        let note = flatpak.note.unwrap();
        assert!(
            note.contains("gem install --user-install evil-winrm"),
            "{note}"
        );
        assert!(note.contains("Ruby"), "{note}");
        // The same sentence stays out of the command list.
        assert!(
            flatpak
                .commands
                .iter()
                .all(|c| !c.command.contains("evil-winrm"))
        );
    }

    #[test]
    fn install_plan_unknown_id_is_none() {
        assert_eq!(install_plan("no-such-component", &DEBIAN), None);
    }

    #[test]
    fn install_plan_docs_only_components_have_no_command_anywhere() {
        for id in [
            "quicssh",
            "hoop",
            "tsh",
            "boundary",
            "gcloud",
            "session-manager-plugin",
        ] {
            for h in [&DEBIAN, &FEDORA, &ARCH, &SUSE, &MACOS] {
                assert!(commands(id, h).is_empty(), "{id} on {h:?}");
            }
        }
    }

    /// Notes that say "see the documentation" have a doc link, and the
    /// Debian FreeRDP note names the release-dependent packages.
    #[test]
    fn install_plan_notes_are_not_dead_ends() {
        for id in ["op", "pass-cli"] {
            for h in [&DEBIAN, &FEDORA, &UNKNOWN_LINUX] {
                let plan = install_plan(id, h).unwrap();
                assert!(plan.commands.is_empty(), "{id} on {h:?}");
                assert!(plan.docs.is_some(), "{id} on {h:?}");
                assert!(plan.note.is_some(), "{id} on {h:?}");
            }
        }
        assert_eq!(
            install_plan("op", &DEBIAN).unwrap().docs,
            Some("docs/USER_GUIDE.md#1password-not-working")
        );
        assert_eq!(
            install_plan("pass-cli", &DEBIAN).unwrap().docs,
            Some("docs/USER_GUIDE.md#proton-pass-not-working")
        );
        let freerdp = install_plan("freerdp", &DEBIAN).unwrap();
        assert!(freerdp.commands.is_empty());
        let note = freerdp.note.unwrap();
        assert!(note.contains("freerdp2-x11"), "{note}");
        assert!(note.contains("freerdp3-wayland"), "{note}");
    }

    /// The Components dialog flag follows the downloadable registry and the
    /// sandbox, not the text of the note.
    #[test]
    fn install_plan_in_app_download_in_a_sandbox_and_on_the_native_allow_list() {
        assert!(install_plan("kubectl", &FLATPAK).unwrap().in_app_download);
        assert!(install_plan("kubectl", &SNAP).unwrap().in_app_download);
        // Native Linux: the allow-list is downloadable in the app too.
        assert!(install_plan("kubectl", &DEBIAN).unwrap().in_app_download);
        // macOS managed installs are EC-3b.
        assert!(!install_plan("kubectl", &MACOS).unwrap().in_app_download);
        // evil-winrm is not a downloaded component and vncviewer is host-only.
        assert!(
            !install_plan("evil-winrm", &FLATPAK)
                .unwrap()
                .in_app_download
        );
        assert!(!install_plan("vncviewer", &FLATPAK).unwrap().in_app_download);
        assert!(!install_plan("mosh", &FLATPAK).unwrap().in_app_download);
    }

    /// `managed` is the native allow-list only; the sandbox uses
    /// `in_app_download` and keeps `managed` false.
    #[test]
    fn install_plan_managed_is_the_native_allow_list() {
        for id in [
            "vncviewer",
            "tsh",
            "boundary",
            "hoop",
            "bw",
            "pass-cli",
            "kubectl",
        ] {
            let plan = install_plan(id, &DEBIAN).unwrap();
            assert!(plan.managed, "{id}");
            assert!(plan.in_app_download, "{id}");
        }
        for id in [
            "aws",
            "session-manager-plugin",
            "gcloud",
            "cloudflared",
            "op",
            "az",
            "oci",
            "pywinrm",
            "tailscale",
            "evil-winrm",
            "mosh",
            "ssh",
        ] {
            let plan = install_plan(id, &DEBIAN).unwrap();
            assert!(!plan.managed, "{id}");
            assert!(!plan.in_app_download, "{id}");
        }
        assert!(!install_plan("kubectl", &FLATPAK).unwrap().managed);
        assert!(!install_plan("kubectl", &MACOS).unwrap().managed);
        // aarch64 has no bw or vncviewer build.
        let arm = HostInfo {
            arch: HostArch::Aarch64,
            ..DEBIAN
        };
        assert!(!install_plan("bw", &arm).unwrap().managed);
        assert!(!install_plan("vncviewer", &arm).unwrap().managed);
        assert!(install_plan("kubectl", &arm).unwrap().managed);
    }

    #[test]
    fn os_release_table() {
        let table = [
            ("ID=debian\n", Some(PackageManager::Apt)),
            (
                "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n",
                Some(PackageManager::Apt),
            ),
            (
                "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n",
                Some(PackageManager::Apt),
            ),
            ("ID=fedora\nVERSION_ID=41\n", Some(PackageManager::Dnf)),
            (
                "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n",
                Some(PackageManager::Dnf),
            ),
            ("ID=arch\n", Some(PackageManager::Pacman)),
            ("ID=cachyos\nID_LIKE=arch\n", Some(PackageManager::Pacman)),
            (
                "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n",
                Some(PackageManager::Zypper),
            ),
            ("ID=nixos\n", None),
            ("", None),
            ("garbage without equals", None),
        ];
        for (text, expected) in table {
            assert_eq!(package_manager_from_os_release(text), expected, "{text:?}");
        }
    }

    #[test]
    fn os_release_rhel_family() {
        for text in [
            "ID=rhel\n",
            "ID=centos\nID_LIKE=rhel fedora\n",
            "ID=rocky\nID_LIKE=\"rhel centos fedora\"\n",
            "ID=almalinux\nID_LIKE=\"rhel centos fedora\"\n",
        ] {
            assert!(rhel_family_from_os_release(text), "{text:?}");
        }
        for text in [
            "ID=fedora\n",
            "ID=ubuntu\nID_LIKE=debian\n",
            "ID=arch\n",
            "",
        ] {
            assert!(!rhel_family_from_os_release(text), "{text:?}");
        }
    }

    /// The application shows commands and never runs a package manager.
    #[test]
    fn no_source_starts_a_package_manager() {
        fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("source dir").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    rust_files(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for dir in ["rustconn/src", "rustconn-core/src"] {
            rust_files(&root.join(dir), &mut files);
        }
        assert!(files.len() > 100, "found the sources ({})", files.len());
        for file in files {
            let text = std::fs::read_to_string(&file).expect("readable source");
            for program in ["sudo", "apt", "dnf", "brew", "pacman", "zypper"] {
                let call = format!("Command::new(\"{program}\")");
                assert!(!text.contains(&call), "{} starts {program}", file.display());
            }
        }
    }
}
