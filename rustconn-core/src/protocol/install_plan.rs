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
        let package_manager = match (sandbox, os) {
            (SandboxKind::None, HostOs::MacOs) => ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
                .iter()
                .any(|path| Path::new(path).is_file())
                .then_some(PackageManager::Brew),
            (SandboxKind::None, HostOs::Linux) => ["/etc/os-release", "/usr/lib/os-release"]
                .iter()
                .find_map(|path| std::fs::read_to_string(path).ok())
                .and_then(|text| package_manager_from_os_release(&text)),
            // The sandbox's own os-release describes the runtime, not the host.
            _ => None,
        };
        Self {
            os,
            package_manager,
            sandbox,
        }
    }
}

/// The package manager of the distribution an `os-release` file describes.
///
/// Looks at `ID`, then at each word of `ID_LIKE`. `None` for a distribution
/// without a known package manager.
#[must_use]
pub fn package_manager_from_os_release(text: &str) -> Option<PackageManager> {
    let value = |key: &str| {
        text.lines()
            .filter_map(|line| line.trim().split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.trim().trim_matches(['"', '\'']).to_ascii_lowercase())
            .unwrap_or_default()
    };
    let id = value("ID");
    let like = value("ID_LIKE");
    std::iter::once(id.as_str())
        .chain(like.split_whitespace())
        .find_map(|word| match word {
            "debian" | "ubuntu" => Some(PackageManager::Apt),
            "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => Some(PackageManager::Dnf),
            "arch" | "manjaro" | "endeavouros" => Some(PackageManager::Pacman),
            "suse" | "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" | "sles" | "sled" => {
                Some(PackageManager::Zypper)
            }
            _ => None,
        })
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
    /// Whether RustConn can install it itself. Always `false` until managed
    /// installs exist outside the Flatpak and Snap Components dialog.
    pub managed: bool,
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
    let commands = if host.sandbox == SandboxKind::None {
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
        managed: false,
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
            let in_sandbox = DOWNLOADABLE_COMPONENTS
                .iter()
                .any(|component| component.id == spec.id && component.works_in_sandbox);
            if in_sandbox {
                return format!("{name} can be downloaded from inside the app (Components).");
            }
            if host.sandbox == SandboxKind::Snap {
                return if spec.id == "evil-winrm" {
                    "evil-winrm cannot run inside the Snap. Connect to Windows over SSH instead."
                        .to_string()
                } else {
                    format!(
                        "{name} cannot be installed from inside the Snap. See the documentation \
                         for what the Snap supports."
                    )
                };
            }
            format!(
                "Install {name} on the host system with its package manager. The Flatpak \
                 sandbox cannot do it; see the documentation for how the Flatpak uses it."
            )
        }
        SandboxKind::None => spec.install_hint(platform_of(host)).map_or_else(
            || {
                format!(
                    "No package-manager command is known for {name}. See the documentation \
                         or the vendor's website."
                )
            },
            str::to_string,
        ),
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
        }
    }

    const DEBIAN: HostInfo = host(HostOs::Linux, Some(PackageManager::Apt), SandboxKind::None);
    const FEDORA: HostInfo = host(HostOs::Linux, Some(PackageManager::Dnf), SandboxKind::None);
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
            assert!(!plan.managed);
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
        assert_eq!(
            commands("spice", &MACOS),
            ["brew install --cask virt-viewer"]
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
        assert!(
            install_plan("mosh", &FLATPAK)
                .unwrap()
                .note
                .unwrap()
                .contains("host")
        );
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
        assert!(commands("evil-winrm", &FLATPAK).is_empty());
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
