<p align="center">
  <img src="rustconn/assets/icons/hicolor/128x128/apps/io.github.totoshko88.RustConn.png" width="96" alt="RustConn">
</p>
<h1 align="center">RustConn</h1>
<p align="center">
  Modern connection manager — SSH, RDP, VNC, SPICE, and more
</p>
<p align="center">
  <a href="https://flathub.org/apps/io.github.totoshko88.RustConn"><img src="https://img.shields.io/flathub/v/io.github.totoshko88.RustConn" alt="Flathub"></a>
  <a href="https://snapcraft.io/rustconn"><img src="https://img.shields.io/snapcraft/v/rustconn/latest/stable" alt="Snap"></a>
  <a href="https://aur.archlinux.org/packages/rustconn"><img src="https://img.shields.io/aur/version/rustconn" alt="AUR"></a>
  <a href="https://build.opensuse.org/package/show/home:totoshko88:rustconn/rustconn"><img src="https://img.shields.io/badge/dynamic/xml?url=https%3a%2f%2fapi.opensuse.org%2fpublic%2fbuild%2fhome%3atotoshko88%3arustconn%2fopenSUSE_Tumbleweed%2fx86_64%2frustconn%3fview%3dbinaryversions&query=substring-before%28substring-after%28%2f%2fbinary%5bcontains%28%40name%2c%27x86_64.rpm%27%29%5d%2f%40name%2c%27rustconn-%27%29%2c%27-%27%29&label=OBS&color=green" alt="OBS"></a>
  <a href="https://www.freshports.org/net/rustconn/"><img src="https://img.shields.io/badge/FreeBSD-ports-red" alt="FreeBSD"></a>
  <a href="https://github.com/totoshko88/RustConn/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/totoshko88/RustConn/ci.yml?label=CI" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="License"></a>
</p>

---

RustConn is a cross-platform connection orchestrator with a GTK4/libadwaita interface.
It brings SSH, RDP, VNC, SPICE, MOSH, Telnet, WinRM, Serial, Kubernetes, Zero Trust and Web connections under one roof — with embedded Rust clients where possible and seamless integration with external tools where needed.
Runs on Linux (GTK4/libadwaita), macOS, FreeBSD, and Windows via WSLg.

<p align="center">
  <a href="https://youtu.be/2Py0wdKPTrQ"><img src="https://img.youtube.com/vi/2Py0wdKPTrQ/hqdefault.jpg" alt="RustConn demo video on YouTube (recorded with 0.29)" width="640"></a>
</p>

## Screenshots

| | |
|---|---|
| ![RDP, WinRM and a local shell in split view](rustconn/assets/screenshots/split_view_light.png) | ![Welcome page](rustconn/assets/screenshots/welcome_light.png) |
| ![Tab Overview](rustconn/assets/screenshots/tab_overview_light.png) | ![Connection wizard](rustconn/assets/screenshots/connection_wizard_light.png) |
| ![Connection editor](rustconn/assets/screenshots/connection_editor_light.png) | ![Search filtered by protocol](rustconn/assets/screenshots/filters_light.png) |
| ![Split view, dark style](rustconn/assets/screenshots/split_view_dark.png) | ![Interface preferences, dark style](rustconn/assets/screenshots/settings_dark.png) |

The screenshots show a live demo lab: Windows Server over RDP and WinRM, Linux over SSH and AWS SSM, and a k3s cluster on KVM.

## Features

### Capabilities

| Category | Details |
|----------|---------|
| **File Transfer** | SFTP in the system file manager (sftp:// URI, D-Bus portal) or in Midnight Commander inside a tab; drag and drop files onto sessions |
| **Organization** | Nested groups (duplicate or move a whole folder), dynamic folders (from a script, or the VMs and containers of a Proxmox VE cluster), tags, templates (including built-in Custom Command templates), custom icons (emoji/GTK), saved searches, environment labels (Production, Staging, Development or custom) that ask before risky actions on Production hosts, a Trash that keeps deleted items until you empty it, connection history & statistics |
| **Monitoring** | Remote host metrics bar (CPU, RAM, disk, network, load, system info) — agentless, per-connection toggle |
| **Import** | Asbru-CM, Remmina, SSH config, Ansible inventory, Royal TS, MobaXterm, SecureCRT (directory import with `rustconn-cli`), PuTTY/KiTTY (.reg), mRemoteNG (confCons.xml), Remote Desktop Manager, RDP files (.rdp), virt-viewer (.vv), libvirt (XML + daemon), CSV, native (.rcn); a review step lists new entries and duplicates before anything is saved, and can update the saved connections the source duplicates |
| **Export** | Asbru-CM, Remmina, SSH config, Ansible inventory, Royal TS, MobaXterm, SecureCRT, CSV, RDP files (.rdp), native (.rcn) — passwords are never exported |
| **Security** | KeePassXC (KDBX), libsecret, macOS Keychain, Bitwarden CLI, 1Password CLI, Passbolt CLI, Pass (passwordstore.org), Proton Pass CLI, script credentials; several backends at once (per connection or group) and existing vault entries as password source; encrypted-file fallback with no keyring required (machine-bound or a portable file for use across machines); hardware-token SSH auth (FIDO2 security keys, PKCS#11 / YubiKey / smart cards); FIDO2 passkey redirection for RDP sessions (external FreeRDP 3 only); optional App Lock, a password for the windows and `rustconn-cli` that can also encrypt the connections and settings on disk |
| **Terminal** | Split view that mixes terminals with embedded RDP sessions (split a whole set of tabs in one step), command snippets, text highlighting rules, session recording, custom terminal themes (per connection or inherited from a group), tab overview, tab pinning, OSC 133 shell integration (prompt navigation + failed-command marker) |
| **Sharing & Tools** | Read-only session sharing (local link, LAN, or WebTransport in a browser / another RustConn), read-only TFTP server for network gear, remote file editor over SFTP, and script recording from the terminal menu |
| **Session Windows** | Move any session (SSH, Telnet, Serial, Kubernetes, MOSH, Zero Trust, embedded RDP/VNC/Web) to its own window and back with `Ctrl+Shift+M` — per-monitor fullscreen, never reconnects |
| **Automation** | Run Local Script on many hosts at once (bash over SSH, PowerShell over WinRM), expect rules, key sequences, pre/post-connect tasks, elevated credentials (sudo/su injection), output filters (ChromaTerm), cluster & ad-hoc broadcast, session reconnect, Wake-on-LAN; Diagnose Connection checks a connection step by step and ends in a verdict (also `rustconn-cli diagnose`) |
| **Networking** | Jump hosts (bastions) picked per connection, per group, or as a global default — honoured by SSH, SFTP, RDP, VNC, SPICE and WinRM, with multi-hop chains, fallback jump hosts tried in order, and a per-connection Direct override; **Open Browser via Tunnel** — one right-click on an SSH host raises a SOCKS proxy and opens a browser (embedded or external Chromium) routed through it, to reach host-only web UIs; Multipath TCP for mobility & bandwidth aggregation (SSH/RDP/VNC), network-change auto-reconnect, port knocking, fwknop SPA; one-click QUIC (quicssh) ProxyCommand preset for SSH over QUIC (connection migration and UDP NAT traversal; quicssh installed separately) |
| **Workflow** | Smart folders, SSH port forwarding, visual SSH tunnel builder, workspace profiles (save/restore open sessions, including split layout and divider ratio), settings backup/restore, .rdp file association |
| **Cloud Sync** | Synchronize connections via shared cloud directory (Google Drive, Syncthing, Nextcloud, Dropbox); group sync with Master/Import access model; simple sync with UUID-based merge |
| **CLI** | `rustconn-cli` — headless management: list/add/update/delete connections (also in bulk from YAML/JSON), duplicate into numbered ranges, import from every file format above (the libvirt daemon is GUI-only) and export, run local scripts on SSH/WinRM hosts, snippets, groups, templates, clusters, WoL, shell completions, man page, OpenH264 codec download; optional secret and client-launch commands behind features. Changes made with the CLI appear in a running window and are never overwritten by it |
| **Languages** | English, plus translations into Azerbaijani, Belarusian, Czech, Danish, German, Spanish, French, Italian, Georgian, Kazakh, Dutch, Polish, Portuguese, Brazilian Portuguese, Slovak, Swedish, Ukrainian, Uzbek, Vietnamese and Simplified Chinese |

### Protocol support

| Protocol | Client | Type |
|----------|--------|------|
| SSH | OpenSSH `ssh` via VTE (port forwarding: -L/-R/-D) | External |
| SFTP | System file manager (sftp:// URI) or Midnight Commander in a tab | External (`mc` bundled in Flatpak and Snap) |
| RDP | IronRDP / FreeRDP fallback (bundled in Flatpak and Snap) | Embedded + external |
| VNC | vnc-rs / vncviewer fallback | Embedded + external |
| SPICE | remote-viewer / virt-viewer | External |
| Telnet | telnet via VTE | External (bundled in Flatpak and Snap) |
| WinRM | [evil-winrm](docs/USER_GUIDE.md#winrm-windows-powershell) via VTE | External |
| Serial | picocom via VTE | External (bundled in Flatpak and Snap) |
| Kubernetes | kubectl exec via VTE | External |
| MOSH | mosh via VTE | External |
| Zero Trust | AWS SSM, GCP IAP, Azure Bastion, Azure SSH (AAD), OCI, Cloudflare, Teleport, Tailscale, Boundary, Hoop.dev, or a custom command | External |
| Web | Embedded WebKitGTK 6.0 browser (Linux) / System browser / Custom browser command | Embedded + external |

## Installation

<p>
  <a href="https://flathub.org/apps/io.github.totoshko88.RustConn">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://flathub.org/assets/badges/flathub-badge-i-en.svg">
      <img height="56" alt="Download on Flathub" src="https://flathub.org/assets/badges/flathub-badge-en.svg">
    </picture>
  </a>
  &nbsp;
  <a href="https://snapcraft.io/rustconn">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://snapcraft.io/en/light/install.svg">
      <img height="56" alt="Get it from the Snap Store" src="https://snapcraft.io/en/dark/install.svg">
    </picture>
  </a>
</p>

| Method | Command / Link |
|--------|---------------|
| **Flatpak** (recommended) | `flatpak install flathub io.github.totoshko88.RustConn` |
| **Snap** | `sudo snap install rustconn` ([permissions](docs/SNAP.md)) |
| **macOS (Homebrew)** | `brew tap totoshko88/rustconn && brew install rustconn` |
| **Debian 13 / Ubuntu 24.04 / Ubuntu 26.04** | OBS apt repository ([setup](docs/INSTALL.md#debian--ubuntu-obs-repository)) |
| **openSUSE** (Tumbleweed, Slowroll, Leap 16.0) | OBS zypper repository ([setup](docs/INSTALL.md#opensuse-obs)) |
| **Fedora 43 / 44** | OBS dnf repository ([setup](docs/INSTALL.md#fedora-obs)) |
| **Arch Linux** | `yay -S rustconn` ([AUR](https://aur.archlinux.org/packages/rustconn), community) |
| **FreeBSD** | `pkg install rustconn` ([ports](https://www.freshports.org/net/rustconn/), community) |
| **AppImage** | [GitHub Releases](https://github.com/totoshko88/RustConn/releases) |
| **Windows (WSL2)** | Runs under WSLg ([guide](docs/WSL.md)) |
| **From source** | Rust 1.95+, GTK4 4.14+ ([build guide](docs/BUILD.md)) |
| **Nix (flake)** | `nix profile install github:totoshko88/RustConn` or add to your flake inputs |

Files attached to a GitHub release carry a signed build-provenance attestation —
verify a download with
`gh attestation verify <file> --repo totoshko88/RustConn`
([details](docs/INSTALL.md#verifying-a-file-downloaded-from-a-github-release)).

Keyboard shortcuts are customizable in Settings → Interface → Keyboard Shortcuts; press `Ctrl+?`
in the app for the complete, always-current list.

### Official sources

RustConn is published through these channels only:

| Channel | Where |
|---------|-------|
| GitHub Releases | [totoshko88/RustConn releases](https://github.com/totoshko88/RustConn/releases); the deb, rpm, AppImage and Flatpak files carry a build-provenance attestation |
| Flathub | [`io.github.totoshko88.RustConn`](https://flathub.org/apps/io.github.totoshko88.RustConn) |
| Snap Store | [`rustconn`](https://snapcraft.io/rustconn) |
| openSUSE Build Service | [`home:totoshko88:rustconn`](https://build.opensuse.org/package/show/home:totoshko88:rustconn/rustconn): Debian, Ubuntu, openSUSE and Fedora repositories |
| Homebrew tap | `totoshko88/rustconn` |
| AUR | [`rustconn`](https://aur.archlinux.org/packages/rustconn) (community-maintained) |
| FreeBSD ports | [`net/rustconn`](https://www.freshports.org/net/rustconn/) (community-maintained) |
| Nix flake | `github:totoshko88/RustConn` |

Forks of RustConn are not affiliated with this project. If your build came from
a fork, report its bugs in that project's own tracker. The issue tracker here
covers the builds above, builds from this repository's source, and packages
from other distributions (for example nixpkgs, Debian or Fedora), which are not
forks.

## Documentation

| Document | Description |
|----------|-------------|
| [User Guide](docs/USER_GUIDE.md) | Complete usage documentation |
| [Installation](docs/INSTALL.md) | All installation methods and repository setup |
| [Build Guide](docs/BUILD.md) | Building from source, feature flags, per-distro prerequisites |
| [macOS Build](docs/MACOS_BUILD.md) | Building and running on macOS, Homebrew, DMG packaging |
| [Windows / WSL2](docs/WSL.md) | Running RustConn on Windows via WSLg |
| [Snap](docs/SNAP.md) | Snap interfaces to connect, bundled components and known limits |
| [Bitwarden Setup](docs/BITWARDEN_SETUP.md) | Using the Bitwarden CLI as the secret backend |
| [CLI Reference](docs/CLI_REFERENCE.md) | `rustconn-cli` commands and examples |
| [Architecture](docs/ARCHITECTURE.md) | Crate structure and design decisions |
| [CI & Build Flow](docs/CI_BUILD_FLOW.md) | CI pipelines, OBS packaging, Flathub release process |
| [Zero Trust](docs/ZERO_TRUST.md) | Setup guides for each supported Zero Trust provider |
| [Changelog](CHANGELOG.md) | Release history and notable changes |

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) covers development setup, the quality gate,
and the conventions a pull request is checked against. Participation is under the
[Code of Conduct](#code-of-conduct).

- **Bugs and features** — [issue tracker](https://github.com/totoshko88/RustConn/issues);
  the forms ask for the version, install method, and desktop, which is usually
  what a diagnosis turns on.
- **Questions** — [Discussions](https://github.com/totoshko88/RustConn/discussions).
- **Code** — see the [Build Guide](docs/BUILD.md) and
  [Architecture](docs/ARCHITECTURE.md) to get started.
- **Translations** — RustConn ships every catalogue listed in
  [`po/LINGUAS`](po/LINGUAS); the `.po` files live in [`po/`](po/). New
  languages and corrections are appreciated; which languages the project
  ships is in [CONTRIBUTING.md](CONTRIBUTING.md#translations).
- **Vulnerabilities** — privately, via
  [Security Advisories](https://github.com/totoshko88/RustConn/security/advisories/new)
  rather than an issue ([SECURITY.md](SECURITY.md)).

## Code of Conduct

RustConn follows the [GNOME Code of Conduct](https://conduct.gnome.org/).
It applies to everyone taking part in the project's issues, pull requests,
discussions and code review. To report a problem, write to the maintainer at
totoshko88@gmail.com or contact the
[GNOME Code of Conduct Committee](https://conduct.gnome.org/reporter-guide/).
See [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for details.

## Support

<p>
  <a href="https://donatello.to/totoshko88"><img src="https://img.shields.io/badge/Donatello-Support-ff5e5b" alt="Donatello"></a>
  <a href="https://send.monobank.ua/jar/2UgaGcQ3JC"><img src="https://img.shields.io/badge/Monobank-UAH-black" alt="Monobank"></a>
</p>

## License

GPL-3.0-or-later — Made with ❤️ in Ukraine 🇺🇦

From release 0.24.11, the author's own material carries additional terms under
GPL-3.0 section 7 (author attribution, the origin of modified versions, and the
use of the name), set out in [NOTICE](NOTICE).

The brand icons on the Font Awesome page of the icon picker are from [Font Awesome Free](https://fontawesome.com) 7.3.1, copyright Fonticons, Inc., licensed CC BY 4.0 (see `rustconn/assets/fontawesome/LICENSE.txt`).
