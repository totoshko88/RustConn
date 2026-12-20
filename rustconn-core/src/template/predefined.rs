//! Predefined connection templates for common CLI tools.
//!
//! These templates provide quick-start configurations for tools that don't have
//! dedicated protocol support (RustDesk, Docker, IPMI, etc.). Each template
//! includes an emoji icon, a command template with `${variable}` placeholders,
//! and a description.

use crate::models::{
    ConnectionTemplate, GenericZeroTrustConfig, ProtocolConfig, ZeroTrustConfig, ZeroTrustProvider,
    ZeroTrustProviderConfig,
};

/// The Cockpit template command, platform-aware.
///
/// It opens a URL in the system browser; `xdg-open` exists only on Linux, so on
/// macOS the command must be `open`. A `const` array cannot select per target
/// inside a struct literal, so the whole command string is chosen here.
#[cfg(target_os = "macos")]
const COCKPIT_COMMAND: &str = "open https://${host}:9090";
#[cfg(not(target_os = "macos"))]
const COCKPIT_COMMAND: &str = "xdg-open https://${host}:9090";

/// A predefined template definition (static data, no heap allocation at rest).
#[derive(Debug, Clone)]
pub struct PredefinedTemplate {
    /// Unique identifier for lookup
    pub id: &'static str,
    /// Display name
    pub name: &'static str,
    /// Short description
    pub description: &'static str,
    /// Emoji icon
    pub icon: &'static str,
    /// Command template with ${variable} placeholders
    pub command: &'static str,
    /// Category for grouping in the UI
    pub category: TemplateCategory,
    /// Keep a local shell open after the command ends. True for one-shot
    /// commands (logins, listings); false for tools that run until the user
    /// quits them (psql, htop, tmux, ...).
    pub keep_shell: bool,
}

/// Categories for predefined templates
///
/// Zero Trust providers and Kubernetes are first-class connection types with
/// their own cards, so no template here reaches a host through AWS SSM, IAP,
/// Azure Bastion, Tailscale, Cloudflare Access, Teleport SSH, Boundary, Hoop
/// or `kubectl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TemplateCategory {
    /// Cloud CLI helpers that are not a shell session into a host (logins)
    CloudCli,
    /// Containers and virtual machines (Docker, Podman, LXC, libvirt, Proxmox)
    ContainersVms,
    /// Remote access tools that are neither a protocol card nor Zero Trust
    RemoteAccess,
    /// Serial consoles, BMCs and terminal utilities (picocom, tmux, htop)
    SerialUtilities,
    /// Database clients (psql, mysql, redis-cli, mongosh)
    Databases,
    /// Remote desktop tools (RustDesk, AnyDesk, Remmina)
    RemoteDesktop,
    /// Automation & DevOps (Ansible, Nix, WoL+SSH)
    Automation,
}

impl TemplateCategory {
    /// Returns the display name for this category
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::CloudCli => "Cloud CLI",
            Self::ContainersVms => "Containers & VMs",
            Self::RemoteAccess => "Remote Access",
            Self::SerialUtilities => "Serial & Utilities",
            Self::Databases => "Databases",
            Self::RemoteDesktop => "Remote Desktop",
            Self::Automation => "Automation",
        }
    }

    /// Returns all categories in display order
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::CloudCli,
            Self::ContainersVms,
            Self::RemoteAccess,
            Self::SerialUtilities,
            Self::Databases,
            Self::RemoteDesktop,
            Self::Automation,
        ]
    }
}

/// All predefined templates
pub const PREDEFINED_TEMPLATES: &[PredefinedTemplate] = &[
    // === Remote Desktop ===
    PredefinedTemplate {
        id: "rustdesk",
        name: "RustDesk",
        description: "Remote desktop via RustDesk",
        icon: "🖥️",
        command: "rustdesk --connect ${id}",
        keep_shell: false,
        category: TemplateCategory::RemoteDesktop,
    },
    PredefinedTemplate {
        id: "anydesk",
        name: "AnyDesk",
        description: "Remote desktop via AnyDesk",
        icon: "🔴",
        command: "anydesk ${address}",
        keep_shell: false,
        category: TemplateCategory::RemoteDesktop,
    },
    PredefinedTemplate {
        id: "remmina",
        name: "Remmina",
        description: "Open Remmina connection file",
        icon: "🌐",
        command: "remmina -c ${file}",
        keep_shell: false,
        category: TemplateCategory::RemoteDesktop,
    },
    PredefinedTemplate {
        id: "winbox",
        name: "WinBox",
        description: "MikroTik RouterOS management GUI",
        icon: "📡",
        command: "WinBox ${host} ${user} ${password}",
        keep_shell: false,
        category: TemplateCategory::RemoteDesktop,
    },
    // === Containers ===
    PredefinedTemplate {
        id: "docker-exec",
        name: "Docker",
        description: "Shell into Docker container",
        icon: "🐳",
        command: "docker exec -it ${container} /bin/bash",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "podman-exec",
        name: "Podman",
        description: "Shell into Podman container",
        icon: "🦭",
        command: "podman exec -it ${container} /bin/sh",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "lxc-exec",
        name: "LXC / LXD",
        description: "Shell into LXC instance",
        icon: "📦",
        command: "lxc exec ${instance} -- /bin/bash",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "incus-exec",
        name: "Incus",
        description: "Shell into Incus instance",
        icon: "🧊",
        command: "incus exec ${instance} -- /bin/bash",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "distrobox",
        name: "Distrobox",
        description: "Enter Distrobox container",
        icon: "🗃️",
        command: "distrobox enter ${name}",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    // === Virtualization ===
    PredefinedTemplate {
        id: "virsh-console",
        name: "Virsh Console",
        description: "Serial console to libvirt VM",
        icon: "🖧",
        command: "virsh console ${domain}",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "proxmox-qm",
        name: "Proxmox VM",
        description: "Terminal to Proxmox QEMU VM",
        icon: "🟠",
        command: "ssh ${node} -- qm terminal ${vmid}",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "proxmox-pct",
        name: "Proxmox CT",
        description: "Enter Proxmox LXC container",
        icon: "🟡",
        command: "ssh ${node} -- pct enter ${ctid}",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    // === Hardware ===
    PredefinedTemplate {
        id: "ipmi-sol",
        name: "IPMI SOL",
        description: "Serial-over-LAN via IPMI",
        icon: "🔌",
        command: "ipmitool -I lanplus -H ${bmc_ip} -U ${user} sol activate",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    PredefinedTemplate {
        id: "picocom",
        name: "Picocom",
        description: "Serial port (ESP32, Arduino, etc.)",
        icon: "🔧",
        command: "picocom -b ${baud} /dev/ttyUSB${n}",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    PredefinedTemplate {
        id: "redfish",
        name: "Redfish BMC",
        description: "BMC management via Redfish",
        icon: "🐟",
        command: "curl -sk -u ${user}:${pass} https://${bmc_ip}/redfish/v1/Systems/1",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    // === Cloud Access ===
    PredefinedTemplate {
        id: "wireguard-ssh",
        name: "WireGuard + SSH",
        description: "Bring up VPN then SSH",
        icon: "🛡️",
        command: "wg-quick up ${interface} && ssh ${user}@${host}",
        keep_shell: false,
        category: TemplateCategory::RemoteAccess,
    },
    PredefinedTemplate {
        id: "teleport-app",
        name: "Teleport App",
        description: "Access internal app via Teleport",
        icon: "🚀",
        command: "tsh app login ${app} && tsh proxy app ${app}",
        keep_shell: false,
        category: TemplateCategory::RemoteAccess,
    },
    PredefinedTemplate {
        id: "cockpit",
        name: "Cockpit",
        description: "Web console for Linux servers",
        icon: "🎛️",
        command: COCKPIT_COMMAND,
        keep_shell: false,
        category: TemplateCategory::RemoteAccess,
    },
    // === Automation ===
    PredefinedTemplate {
        id: "ansible-adhoc",
        name: "Ansible",
        description: "Ad-hoc command on remote host",
        icon: "⚙️",
        command: "ansible ${host} -m shell -a '${command}'",
        keep_shell: false,
        category: TemplateCategory::Automation,
    },
    PredefinedTemplate {
        id: "wol-ssh",
        name: "WoL + SSH",
        description: "Wake server then connect",
        icon: "⏰",
        command: "wakeonlan ${mac} && sleep ${delay} && ssh ${user}@${host}",
        keep_shell: false,
        category: TemplateCategory::Automation,
    },
    PredefinedTemplate {
        id: "nix-remote",
        name: "Nix Remote Build",
        description: "Remote Nix build via SSH",
        icon: "❄️",
        command: "ssh ${builder} -- nix-store --serve",
        keep_shell: false,
        category: TemplateCategory::Automation,
    },
    // === Added with the categories ===
    PredefinedTemplate {
        id: "aws-sso-login",
        name: "AWS SSO Login",
        description: "Sign in to AWS with an SSO profile",
        icon: "☁️",
        command: "aws sso login --profile ${profile}",
        keep_shell: true,
        category: TemplateCategory::CloudCli,
    },
    PredefinedTemplate {
        id: "aws-s3-ls",
        name: "AWS S3",
        description: "List S3 buckets with an AWS profile",
        icon: "🪣",
        command: "aws s3 ls --profile ${profile}",
        keep_shell: true,
        category: TemplateCategory::CloudCli,
    },
    PredefinedTemplate {
        id: "gcloud-login",
        name: "gcloud Login",
        description: "Sign in to Google Cloud",
        icon: "🔑",
        command: "gcloud auth login",
        keep_shell: true,
        category: TemplateCategory::CloudCli,
    },
    PredefinedTemplate {
        id: "az-login",
        name: "Azure Login",
        description: "Sign in to Azure",
        icon: "🔐",
        command: "az login",
        keep_shell: true,
        category: TemplateCategory::CloudCli,
    },
    PredefinedTemplate {
        id: "compose-exec",
        name: "Docker Compose",
        description: "Shell into a Compose service",
        icon: "🐋",
        command: "docker compose exec ${service} /bin/sh",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "toolbox",
        name: "Toolbox",
        description: "Enter a Toolbx container",
        icon: "🧰",
        command: "toolbox enter ${name}",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "multipass",
        name: "Multipass",
        description: "Shell into a Multipass VM",
        icon: "🛸",
        command: "multipass shell ${instance}",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "vagrant-ssh",
        name: "Vagrant",
        description: "SSH into a Vagrant machine",
        icon: "💻",
        command: "cd ${project_dir} && vagrant ssh ${machine}",
        keep_shell: false,
        category: TemplateCategory::ContainersVms,
    },
    PredefinedTemplate {
        id: "mosh",
        name: "Mosh",
        description: "Roaming shell over Mosh",
        icon: "📶",
        command: "mosh ${username}@${host}",
        keep_shell: false,
        category: TemplateCategory::RemoteAccess,
    },
    PredefinedTemplate {
        id: "minicom",
        name: "Minicom",
        description: "Serial console with Minicom",
        icon: "⌨️",
        command: "minicom -D ${device}",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    PredefinedTemplate {
        id: "tmux-attach",
        name: "tmux",
        description: "Attach to a tmux session",
        icon: "🪟",
        command: "tmux attach -t ${session}",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    PredefinedTemplate {
        id: "screen-attach",
        name: "GNU Screen",
        description: "Reattach a Screen session",
        icon: "📺",
        command: "screen -r ${session}",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    PredefinedTemplate {
        id: "htop",
        name: "htop",
        description: "Process viewer",
        icon: "📊",
        command: "htop",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    PredefinedTemplate {
        id: "btop",
        name: "btop",
        description: "Resource monitor",
        icon: "📈",
        command: "btop",
        keep_shell: false,
        category: TemplateCategory::SerialUtilities,
    },
    PredefinedTemplate {
        id: "psql",
        name: "PostgreSQL",
        description: "Open psql on a database",
        icon: "🐘",
        command: "psql -h ${host} -p ${port} -U ${username} ${database}",
        keep_shell: false,
        category: TemplateCategory::Databases,
    },
    PredefinedTemplate {
        id: "mysql",
        name: "MySQL",
        description: "Open the mysql client on a database",
        icon: "🐬",
        command: "mysql -h ${host} -P ${port} -u ${username} -p ${database}",
        keep_shell: false,
        category: TemplateCategory::Databases,
    },
    PredefinedTemplate {
        id: "redis-cli",
        name: "Redis",
        description: "Open redis-cli on a server",
        icon: "🧮",
        command: "redis-cli -h ${host} -p ${port}",
        keep_shell: false,
        category: TemplateCategory::Databases,
    },
    PredefinedTemplate {
        id: "mongosh",
        name: "MongoDB",
        description: "Open mongosh on a database",
        icon: "🍃",
        command: "mongosh --host ${host} --port ${port} ${database}",
        keep_shell: false,
        category: TemplateCategory::Databases,
    },
];

/// Returns all predefined templates
#[must_use]
pub fn all_predefined_templates() -> &'static [PredefinedTemplate] {
    PREDEFINED_TEMPLATES
}

/// Returns predefined templates filtered by category
#[must_use]
pub fn templates_by_category(category: TemplateCategory) -> Vec<&'static PredefinedTemplate> {
    PREDEFINED_TEMPLATES
        .iter()
        .filter(|t| t.category == category)
        .collect()
}

/// Finds a predefined template by its ID
#[must_use]
pub fn find_predefined_template(id: &str) -> Option<&'static PredefinedTemplate> {
    PREDEFINED_TEMPLATES.iter().find(|t| t.id == id)
}

impl PredefinedTemplate {
    /// The monochrome icon name that stands for this template in the UI.
    ///
    /// `icon` keeps the emoji, which is what saved templates and connections
    /// already hold. The names are Font Awesome brands icons where Font Awesome
    /// has the brand (`fa-brands-*`, bundled by the GUI crate) and Adwaita
    /// symbolic names otherwise, so every one takes the theme colour. A theme
    /// that lacks a name falls back at the call site.
    #[must_use]
    pub fn icon_name(&self) -> &'static str {
        match self.id {
            "rustdesk" => "video-display-symbolic",
            "anydesk" => "preferences-desktop-remote-desktop-symbolic",
            "remmina" => "network-workgroup-symbolic",
            "winbox" => "network-wired-symbolic",
            "docker-exec" => "fa-brands-docker-symbolic",
            "podman-exec" | "distrobox" => "package-x-generic-symbolic",
            "lxc-exec" => "drive-multidisk-symbolic",
            "incus-exec" => "network-server-symbolic",
            "virsh-console" => "computer-symbolic",
            "proxmox-qm" | "proxmox-pct" => "rustconn-proxmox-symbolic",
            "ipmi-sol" => "system-shutdown-symbolic",
            "picocom" => "utilities-terminal-symbolic",
            "redfish" => "drive-harddisk-system-symbolic",
            "wireguard-ssh" => "network-vpn-symbolic",
            "teleport-app" => "security-high-symbolic",
            "cockpit" => "network-server-symbolic",
            "ansible-adhoc" => "emblem-system-symbolic",
            "wol-ssh" => "alarm-symbolic",
            "nix-remote" => "weather-snow-symbolic",
            "aws-sso-login" | "aws-s3-ls" => "fa-brands-aws-symbolic",
            "gcloud-login" => "fa-brands-google-symbolic",
            "az-login" => "fa-brands-microsoft-symbolic",
            "compose-exec" => "fa-brands-docker-symbolic",
            "toolbox" => "fa-brands-fedora-symbolic",
            "multipass" => "fa-brands-ubuntu-symbolic",
            "vagrant-ssh" => "computer-symbolic",
            "mosh" => "network-transmit-receive-symbolic",
            "minicom" => "utilities-terminal-symbolic",
            "tmux-attach" | "screen-attach" => "view-grid-symbolic",
            "htop" | "btop" => "applications-utilities-symbolic",
            "psql" => "fa-brands-postgresql-symbolic",
            "mysql" | "redis-cli" | "mongosh" => "drive-harddisk-symbolic",
            _ => GENERIC_TEMPLATE_ICON,
        }
    }
}

/// The icon for a template with no mapping of its own.
pub const GENERIC_TEMPLATE_ICON: &str = "emblem-system-symbolic";

/// An emoji without the variation selector, which one picker adds and another
/// does not.
fn bare_glyph(glyph: &str) -> &str {
    glyph.trim().trim_end_matches('\u{fe0f}')
}

/// The monochrome icon name for an emoji a built-in template used to carry.
///
/// Saved user templates and connections made from a built-in template keep the
/// emoji they were stored with. This maps those known emoji to the symbolic
/// icon at render time, so nothing is migrated on disk. An emoji of the user's
/// own choice returns `None` and is drawn as it was stored.
#[must_use]
pub fn symbolic_icon_for_glyph(glyph: &str) -> Option<&'static str> {
    let glyph = bare_glyph(glyph);
    PREDEFINED_TEMPLATES
        .iter()
        .find(|t| bare_glyph(t.icon) == glyph)
        .map(PredefinedTemplate::icon_name)
}

impl PredefinedTemplate {
    /// Converts this predefined template into a `ConnectionTemplate`
    /// ready to be saved or used directly.
    #[must_use]
    pub fn to_connection_template(&self) -> ConnectionTemplate {
        let generic_config = GenericZeroTrustConfig {
            command_template: self.command.to_string(),
            keep_shell_open: self.keep_shell,
        };
        let zt_config = ZeroTrustConfig {
            provider: ZeroTrustProvider::Generic,
            provider_config: ZeroTrustProviderConfig::Generic(generic_config),
            custom_args: Vec::new(),
        };
        let protocol_config = ProtocolConfig::ZeroTrust(zt_config);

        ConnectionTemplate::new(self.name.to_string(), protocol_config)
            .with_icon(self.icon)
            .with_description(self.description)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_shot_cloud_commands_keep_the_shell_open() {
        let keeping: Vec<&str> = PREDEFINED_TEMPLATES
            .iter()
            .filter(|t| t.keep_shell)
            .map(|t| t.id)
            .collect();
        assert_eq!(
            keeping,
            ["aws-sso-login", "aws-s3-ls", "gcloud-login", "az-login"]
        );
        let tpl = find_predefined_template("az-login")
            .expect("az-login")
            .to_connection_template();
        let ProtocolConfig::ZeroTrust(zt) = tpl.protocol_config else {
            panic!("not a Custom Command");
        };
        let ZeroTrustProviderConfig::Generic(cfg) = zt.provider_config else {
            panic!("not generic");
        };
        assert!(cfg.keep_shell_open);
        let htop = find_predefined_template("htop").expect("htop");
        assert!(!htop.keep_shell);
    }

    #[test]
    fn every_template_maps_to_a_symbolic_icon_name() {
        for t in PREDEFINED_TEMPLATES {
            let name = t.icon_name();
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{name}"
            );
            assert!(name.ends_with("-symbolic"), "{}: {name}", t.id);
            assert!(!t.icon.is_ascii(), "{}", t.id);
        }
    }

    #[test]
    fn every_template_has_its_own_mapping() {
        for t in PREDEFINED_TEMPLATES {
            // The Ansible gear is the generic gear.
            let is_ansible_gear = t.id == "ansible-adhoc";
            assert!(
                t.icon_name() != GENERIC_TEMPLATE_ICON || is_ansible_gear,
                "{} falls to the generic icon",
                t.id
            );
        }
    }

    #[test]
    fn emoji_are_unique_so_a_stored_one_finds_its_template() {
        let mut glyphs: Vec<&str> = PREDEFINED_TEMPLATES
            .iter()
            .map(|t| bare_glyph(t.icon))
            .collect();
        let total = glyphs.len();
        glyphs.sort_unstable();
        glyphs.dedup();
        assert_eq!(glyphs.len(), total);
    }

    #[test]
    fn every_category_has_templates_and_none_overlaps_a_first_class_type() {
        for c in TemplateCategory::all() {
            assert!(!templates_by_category(*c).is_empty(), "{c:?}");
        }
        assert_eq!(
            TemplateCategory::all().len(),
            7,
            "a new category needs a header string in i18n_markers.rs"
        );
        // Kubernetes and Zero Trust have their own connection types.
        for t in PREDEFINED_TEMPLATES {
            for banned in [
                "kubectl",
                "k9s",
                "ssm start-session",
                "compute ssh",
                "az ssh",
                "az network bastion",
                "tailscale ssh",
                "cloudflared",
                "tsh ssh",
                "boundary connect",
                "hoop connect",
            ] {
                assert!(!t.command.contains(banned), "{}: {banned}", t.id);
            }
        }
    }

    #[test]
    fn placeholders_are_plain_names_the_variable_resolver_knows() {
        for t in PREDEFINED_TEMPLATES {
            let mut rest = t.command;
            while let Some(start) = rest.find("${") {
                let end = rest[start..].find('}').expect("closed placeholder") + start;
                let name = &rest[start + 2..end];
                assert!(
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                    "{}: {name}",
                    t.id
                );
                rest = &rest[end..];
            }
        }
    }

    #[test]
    fn stored_emoji_map_to_the_symbolic_icon() {
        assert_eq!(
            symbolic_icon_for_glyph("\u{1f433}"),
            Some("fa-brands-docker-symbolic")
        );
        assert_eq!(
            symbolic_icon_for_glyph(" \u{1f433} "),
            Some("fa-brands-docker-symbolic")
        );
        // The gear a user template carries is the generic gear.
        assert_eq!(
            symbolic_icon_for_glyph("\u{2699}"),
            Some(GENERIC_TEMPLATE_ICON)
        );
        // An emoji of the user's own choice, an icon name and nothing stay as is.
        assert_eq!(symbolic_icon_for_glyph("\u{1f98a}"), None);
        assert_eq!(symbolic_icon_for_glyph("computer-symbolic"), None);
        assert_eq!(symbolic_icon_for_glyph(""), None);
    }

    #[test]
    fn test_all_predefined_templates_have_unique_ids() {
        let ids: Vec<&str> = PREDEFINED_TEMPLATES.iter().map(|t| t.id).collect();
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "Duplicate template IDs found");
    }

    #[test]
    fn test_all_predefined_templates_have_emoji_icons() {
        for template in PREDEFINED_TEMPLATES {
            assert!(
                !template.icon.is_empty(),
                "Template '{}' has no icon",
                template.id
            );
            // Emoji should be non-ASCII
            assert!(
                template.icon.chars().next().is_some_and(|c| !c.is_ascii()),
                "Template '{}' icon '{}' is not an emoji",
                template.id,
                template.icon
            );
        }
    }

    #[test]
    fn test_all_categories_have_templates() {
        for category in TemplateCategory::all() {
            let templates = templates_by_category(*category);
            assert!(
                !templates.is_empty(),
                "Category '{:?}' has no templates",
                category
            );
        }
    }

    #[test]
    fn test_to_connection_template() {
        let predefined = find_predefined_template("docker-exec").unwrap();
        let template = predefined.to_connection_template();

        assert_eq!(template.name, "Docker");
        assert_eq!(template.icon, Some("\u{1f433}".to_string()));
        assert_eq!(
            template.description,
            Some("Shell into Docker container".to_string())
        );
        assert_eq!(template.protocol, crate::models::ProtocolType::ZeroTrust);
    }

    #[test]
    fn test_find_predefined_template() {
        assert!(find_predefined_template("rustdesk").is_some());
        assert!(find_predefined_template("nonexistent").is_none());
    }
}
