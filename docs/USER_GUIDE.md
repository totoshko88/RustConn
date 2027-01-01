# RustConn User Guide

**Version 0.31.1** | GTK4/libadwaita Connection Manager for Linux and macOS

RustConn is a modern connection manager designed for Linux with Wayland-first approach, and it also runs on macOS. It supports SSH, RDP, VNC, SPICE, MOSH, SFTP, Telnet, WinRM, Serial, Kubernetes, Web protocols and Zero Trust integrations through a native GTK4/libadwaita interface.

## Table of Contents

1. [Getting Started](#getting-started)
2. [Main Interface](#main-interface)
3. [Connections](#connections)
   - [Quick Connect](#quick-connect-ctrlshiftq)
   - [Undo/Trash](#undotrash-functionality)
   - [Command Macros](#command-macros)
4. [Protocols](#protocols)
   - [SSH](#ssh)
   - [RDP](#rdp)
   - [VNC](#vnc)
   - [SPICE](#spice)
   - [MOSH](#mosh-protocol)
   - [Telnet](#telnet)
   - [Serial Console](#serial-console)
   - [Kubernetes](#kubernetes-shell)
   - [SFTP](#sftp-file-browser)
   - [Zero Trust Providers](#zero-trust-providers)
   - [Web Bookmarks](#web-bookmarks)
5. [Sessions & Terminal](#sessions--terminal)
   - [Session Types & Display Modes](#session-types)
   - [Tab Management](#tab-management)
   - [Split View](#split-view)
   - [Detached Session Windows](#detached-session-windows)
   - [Terminal Search](#terminal-search)
   - [Status Indicators](#status-indicators)
   - [Session Restore & Reconnect](#session-restore)
   - [Session Logging](#session-logging)
   - [Session Recording](#session-recording)
   - [Terminal Activity Monitor](#terminal-activity-monitor)
   - [Text Highlighting Rules](#text-highlighting-rules)
   - [Per-connection Terminal Theming](#per-connection-terminal-theming)
6. [Organization](#organization)
   - [Groups](#groups)
   - [Group Automation](#group-automation-expect-rules--post-login-scripts)
   - [Favorites](#favorites)
   - [Smart Folders](#smart-folders)
   - [Dynamic Folders](#dynamic-folders)
   - [Custom Icons](#custom-icons)
   - [Tab Grouping](#tab-grouping)
7. [Productivity Tools](#productivity-tools)
   - [Templates](#templates)
   - [Snippets](#snippets)
   - [Clusters](#clusters)
   - [Workspace Profiles](#workspace-profiles)
   - [Port Knocking](#port-knocking)
   - [Broadcast Input](#broadcast-input)
   - [Tab Broadcast](#tab-broadcast)
   - [Send Command](#send-command)
   - [Command Palette](#command-palette)
   - [Run Local Script](#run-local-script)
   - [Read-only Network Tools](#read-only-network-tools)
   - [Global Variables](#global-variables)
   - [Password Generator](#password-generator)
   - [Wake-on-LAN](#wake-on-lan)
   - [Network Scan](#network-scan)
   - [Connection History & Statistics](#connection-history)
   - [Remote Monitoring](#remote-monitoring)
   - [Missing Client Programs](#missing-client-programs)
   - [Flatpak Components](#flatpak-components)
   - [Native Linux managed installs](#native-linux-managed-installs)
   - [SSH Tunnel Manager](#ssh-tunnel-manager)
8. [Settings](#settings)
   - [Custom Keybindings](#custom-keybindings)
   - [Adaptive UI](#adaptive-ui)
   - [Startup Action](#startup-action)
   - [Backup & Restore](#backup--restore)
   - [Keyboard Passthrough Mode](#keyboard-passthrough-mode)
   - [Accessibility](#accessibility)
9. [Import, Export & Migration](#import-export--migration)
   - [Import](#import-ctrli)
   - [Export](#export-ctrlshifte)
   - [CSV Import/Export](#csv-importexport)
   - [RDP File Association](#rdp-file-association)
   - [Opening Links](#opening-links)
   - [Migration Guide](#migration-guide)
   - [Configuration Sync Between Machines](#configuration-sync-between-machines)
10. [Cloud Sync](#cloud-sync)
    - [Group Sync](#group-sync)
    - [Simple Sync](#simple-sync)
    - [SSH Key Inheritance](#ssh-key-inheritance)
    - [Credential Resolution](#credential-resolution)
11. [Security](#security)
    - [App Lock](#app-lock)
    - [Secret Backends](#choosing-a-secret-backend)
    - [Credential Hygiene](#credential-hygiene)
    - [Network Security](#network-security)
12. [Troubleshooting & FAQ](#troubleshooting--faq)
13. [Keyboard Shortcuts](#keyboard-shortcuts)
14. [CLI Reference](CLI_REFERENCE.md)

---

## Getting Started

### Quick Start

1. Install RustConn (see [INSTALL.md](INSTALL.md))
2. Launch from application menu or run `rustconn`
3. Create your first connection with **Ctrl+N**
4. Double-click to connect

### First Connection

1. Press **Ctrl+N**, or choose **New Connection** in the sidebar's list menu (⋯) or the primary menu (☰) — the **Connection Wizard** opens
2. Select a protocol (SSH, RDP, VNC, SPICE, MOSH, SFTP, Telnet, WinRM, Serial, Custom Command, Kubernetes, Zero Trust, Web)
3. Enter host and connection details
4. Configure authentication (password, SSH key, or SSH Agent) and terminal theme
5. Click **Save & Connect**
6. For advanced options, click **Advanced…** at any step to open the full connection editor

---

## Main Interface

### Layout

RustConn uses a two-panel layout in the GNOME style (like Files or Settings): the
sidebar and the session area each have their own header bar. The window controls
follow your system's button layout and always sit at the window's edges, whether
the sidebar is shown or hidden. Add, New, Refresh and the primary button of single-button dialogs sit on the side opposite the close button, so with `button-layout` set to `close:` they move to the end. Dialogs with their own Cancel button keep the GNOME order (Cancel first, affirmative last).

```
┌────────────────────────┬────────────────────────────────────┐
│ 🔍  Connections     ⋯  │  Connection Name                  — □ ✕│
│                        │  Group / Subgroup (optional path)      │
├────────────────────────┼────────────────────────────────────┤
│  ▼ Production          │  ┌─────┬─────┬─────┐                  │
│    ├─ Web-01           │  │ Tab1│ Tab2│ Tab3│                  │
│    ├─ Web-02           │  └─────┴─────┴─────┘                  │
│    └─ DB-01            │                                        │
│  ▼ Development         │    Terminal / Embedded RDP / VNC       │
│    └─ Dev-VM           │                                        │
│                        │                                        │
├────────────────────────┤                                        │
│ 🕐  ↑  ↓  🔑  📁        │                                        │
└────────────────────────┴────────────────────────────────────┘
```

- **Sidebar header** — a search toggle (🔍) on the left, the "Connections" title
  in the centre, and a small menu (⋯) on the right for the connection list itself
  (see **Components**).
- **Content header** — the active connection's name, with its group path shown
  underneath as a subtitle when **Show hierarchy path in header** is on (Settings
  → Interface).
- **Sidebar bottom toolbar** — six one-click icons: History, Select Connections
  (a toggle), Sort A–Z, Sort by recent, Password Vault, Smart Folders.

### Components

- **Sidebar header** — search toggle + "Connections" title + a list menu (⋯)
  with **New Connection**, **New Connection (Advanced)…**, **New Group**, the
  **Manage Clusters**, **Manage Workspaces** and **Manage Snippets** managers,
  **Quick Connect**, **Import…**, **Export…**, **Sort Alphabetically** and
  **Sort by Recent Use**.
- **Content header** — the sidebar toggle on the left; connection name (and
  optional group-path subtitle); the Local Shell, split-view, Settings and
  primary-menu (☰) buttons on the right, plus the broadcast toggles and the
  keyboard-passthrough indicator when they apply. The primary menu holds
  everything else: New Connection, New Group, Quick Connect, the Tools and
  Sessions managers, Import/Export, Settings, and Components where managed
  installs are available (see [Flatpak Components](#flatpak-components)).
- **Sidebar** — Connection tree with groups (alphabetically sorted, collapsible
  via F9 or on narrow windows)
- **Sidebar bottom toolbar** — History, Select Connections (toggle), Sort A–Z,
  Sort by recent usage, Password Vault, Smart Folders (six standalone icons)
- **Session Area** — Active sessions in tabs
- **Toast Overlay** — Non-blocking notifications

### Search & Quick Filter

The search row is hidden behind the search toggle (🔍) in the sidebar header, the
way GNOME apps surface search. Reveal it by clicking the toggle, pressing
**Ctrl+F**, or simply starting to type while the connection list has focus; it
collapses again when you clear it.

An empty connection tree shows **No Connections Yet**; a search that matches nothing shows **No results**.

Press **Enter** in the search field to open the first matching connection (or the
one you had selected, if it still matches) and save the query to the search
history; with no match, or an empty field, Enter opens nothing (0.25.1+).

Filter connections by protocol from the **Filter** menu button in the search row:
- Open the menu and tick one or more protocols (SSH, RDP, VNC, SPICE, Telnet,
  WinRM, Serial, ZeroTrust, Kubernetes, Web)
- Several protocols can be ticked at once (OR logic); ZeroTrust matches every
  provider
- The Filter button turns accent-coloured while any protocol is ticked
- Clearing the search field, or closing the search row, resets the filters and
  unticks every box

#### Saved searches

The **Filter** menu also keeps your saved searches. A saved search is a name plus
the exact text of the search field, so it includes the protocols you ticked, any
`#tag`, `group:` or free text.

- **Save** — type or tick what you want, open the **Filter** menu and choose
  **Save Current Search…**, then enter a name. The button is greyed out while the
  search field is empty. Names are unique (case is ignored), up to 64 characters;
  you can keep up to 50.
- **Apply** — click its name. The text goes back into the search field, so the
  list is exactly what typing it would give.
- **Rename / Delete** — the pencil and bin buttons on the row. Deleting asks first
  and never touches your connections.
- Everything is keyboard reachable (Tab / Enter); each button has a screen-reader
  label. A saved search is not refreshed when you later change the tags or groups
  it names — it simply runs the text again.
- Saved searches are stored in the settings file (`ui.saved_searches`), not in
  `connections.toml`, so Simple Sync does not carry them to another device and
  older versions of RustConn still open your connections and settings.

### Password Vault Button

The key button in the sidebar's bottom toolbar shows the state of the secret backend you selected. The state is carried by the icon, the tooltip and the accessible label as well as by the colour, so it reads the same with a screen reader or without colour vision.

| State | Icon | Colour | Click |
|---|---|---|---|
| Unlocked | open padlock | green | opens the backend's password manager |
| Ready (a backend with no lock, such as the system keyring) | key | none | opens the backend's password manager |
| Locked | closed padlock | orange | opens the unlock dialog |
| Needs setup (not signed in, no database file) | warning triangle | orange | opens Settings, Secrets |
| Unavailable (not installed, not answering) | error | red | opens Settings, Secrets |
| Unlocking | loading | dimmed | nothing |
| Checking | circular arrows | dimmed | nothing |
| Turned off | circle with a line through it | dimmed | opens Settings, Secrets |

The password manager that opens is KeePassXC or GNOME Secrets for the KeePass backend (in Flatpak, KeePassXC on the host through `flatpak-spawn`), Seahorse or GNOME Settings for the system keyring, the Bitwarden web vault for Bitwarden, and the 1Password app for 1Password.

A backend that is locked because you chose not to store its password (Bitwarden, a KeePass database, the portable file) is a normal state, not a fault, so RustConn does not show a banner for it. The password is asked for when a connection needs it, or when you click the button. A password you stored in the system keyring or the encrypted file is used without asking, and the button then shows the backend as unlocked.

When you have more than one backend (see Several credential backends), the button shows the most urgent state among the default backend and the backends your connections and groups use, and names that backend in its tooltip. Clicking it opens a list of those backends with their state, an **Unlock** button on each locked one, **Open Password Manager** and **Backend Settings…**. With one backend there is no list.

#### Unlocking in context

When you connect to a host whose password is in a locked Bitwarden vault and the master password is not stored, RustConn asks for it in a dialog with three answers: **Cancel** (the connection is not started), **Enter Password Instead** (RustConn asks for this connection's own password, and does not ask for the vault again this session) and **Unlock & Connect**. A wrong master password shows an error and keeps the dialog open. The master password is passed to the Bitwarden CLI and never stored. What stays is the session key, in memory, until you close RustConn; there is no idle timeout and locking the screen does not lock the vault. Clicking the button asks again after you declined.

Two connections started together share one dialog.

#### Unlock the vault (setting)

In Settings, Secrets, a row **Unlock the vault** appears for Bitwarden, a KeePass database and the portable file when their password is set to **Don't save**:

- **When RustConn needs it** (default): the dialog above, at the first connection that needs the vault.
- **At startup**: once, after the main window is shown. It never delays the window. A backend profile has no such entry.
- **Only manually**: RustConn never asks on its own. The startup banner stays while the backend is locked, with an **Unlock…** button, and you can use the key button or Settings.

### Auto-hide the Sidebar on Connect

By default the sidebar stays put when you open a connection. If you would rather reclaim that space for the session, turn on **Auto-hide the sidebar on connect** in Settings → Interface → Sidebar. The subtitle sums it up: the connection list is hidden when a session opens, and it returns when you show it again or when the last session closes.

With the setting on:

- Opening (connecting) a connection hides the sidebar automatically, freeing the width for the session area.
- The sidebar comes back when you reveal it yourself (the F9 toggle) **or** when the last open session closes.
- Opening another connection hides it again, even if you had just revealed it by hand.

The setting is **off by default**, so leaving it alone keeps the existing behaviour — the sidebar never hides on its own.

---

## Connections

### Connection Wizard (Ctrl+N)

The Connection Wizard provides a streamlined 3-step flow for creating connections:

**Step 1 — Protocol Selection:**
Protocols are displayed in a grouped FlowBox layout that wraps adaptively on narrow windows:
- **Secure Shell:** SSH, SFTP, MOSH
- **Remote Desktop:** RDP, VNC, SPICE, WinRM
- **Terminal:** Telnet, Serial, Custom Command
- **Cloud:** AWS SSM, Google Cloud IAP, Azure, Zero Trust
- **Infrastructure:** Kubernetes, Proxmox VE, Web

The **AWS SSM**, **Google Cloud IAP** and **Azure** cards open the Zero Trust form with that provider already chosen (**Azure** opens on Azure Bastion; the **Provider** row also offers Azure SSH). The **Zero Trust** card, subtitled **Other providers**, opens on Cloudflare Access and lists the rest (Teleport, Tailscale SSH, Boundary, Hoop.dev). The connection is the same Zero Trust connection as before, whichever card you use. The five groups sit side by side in the normal dialog, three per line below 640sp and two per line in the narrowest window; no group has more than four cards.

The **AWS SSM**, **Google Cloud IAP**, **Azure**, **Kubernetes** and **Proxmox VE** cards show the provider's mark (Amazon Web Services, Google, Microsoft, Kubernetes and Proxmox) instead of a generic icon. The marks are monochrome and take the theme's text colour, so they follow dark mode and high contrast; they are decoration, and the card's name is its accessible name. The Zero Trust card and the Zero Trust providers without a mark in the bundled sets (OCI Bastion, Teleport, Tailscale SSH, Boundary, Hoop.dev) keep the generic lock icon. The marks come from the bundled Font Awesome Free brands set and the Proxmox mark in `rustconn/assets/icons/symbolic`; the marks belong to their owners and are shown only to name the service.

The search field at the top has the focus when the dialog opens. Type to filter the cards by name or description (`shell`, `powershell`, `file`); provider names work too (`aws`, `ssm`, `gcp`, `google`, `iap`, `azure`, `bastion`, `tailscale`), in every interface language; every word you type must match, and a group with no match disappears. **Enter** opens the first card left in reading order, **Down** or **Tab** moves to the cards, **Escape** clears the search and a second **Escape** closes the dialog. When nothing matches, the dialog says **No Results**.

The footer has **Advanced…** (the full connection editor), **Import Connections** (the same dialog as **Import…** in the main menu, Ctrl+I) and **New Dynamic Folder** (the Proxmox VE page, the same as the **Proxmox VE** card).

**Step 2 — Connection Details:**
Adaptive form based on the selected protocol:
- Host, Port, Username (for network protocols)
- Jump Host dropdown for SSH tunneling (SSH, MOSH, SFTP, RDP, VNC, SPICE)
- Group: the group the connection is saved in, **(Root)** for none. It starts on the group selected in the sidebar, or the group of the selected connection; type to search the list
- Device and Baud Rate (Serial)
- Context, Namespace, Pod, Container (Kubernetes)
- Provider-specific fields (Zero Trust)
- URL (Web)

**Step 3 — Authentication & Finish:**
- Authentication method: Password, Key File, or SSH Agent (SSH family)
- Password only (RDP, VNC, SPICE)
- Terminal theme selector for VTE-based protocols
- Custom icon (emoji or icon name)
- **Save** or **Save & Connect** buttons

Click **Advanced…** at any step to open the full connection editor with all entered data pre-filled.

### Full Connection Editor (Ctrl+Shift+N)

The full editor provides access to all connection options. **Cancel** closes it, **Create** (**Save** when editing) stores the connection, and Enter in the Name, Host, Username, Domain or Tags field does the same. Closing with Escape, **Cancel** or the close gesture after an edit asks **Discard Changes?**. The connection wizard (once something is typed on its form pages; picking a protocol card alone is not an edit), the Variables, Smart Folder, snippet, template, cluster and tunnel dialogs, **Edit Group** and **Batch Edit** ask the same.

**Search:** the magnifier button in the header (or Ctrl+F) opens a search bar. Enter jumps to the first matching row, shows its page, opens the group around it and focuses it; Enter again goes to the next match. Rows of other protocols and hidden rows are not searched.

**Basic Tab:**
- Name, Host, Port
- Protocol selection
- **Network Mode** — inherit a jump host from the group or the global settings, or go *Direct* (see [Network Mode and Where a Jump Host Comes From](#network-mode-and-where-a-jump-host-comes-from))
- Parent group
- Tags

**Authentication (group on the Basic tab):**
- Username
- Password source selection:
  - **Prompt** — Ask for password on each connection
  - **Vault** — Store/retrieve from the configured secret backend (see [Choosing a Secret Backend](#choosing-a-secret-backend)). See *User name and domain from the vault* below. The **Password Source** row says *Saved in …* or *None saved in …* with the backend's name. With the system keyring (Secret Service, macOS Keychain) it is known as soon as the editor opens on a saved connection, without reading the password, so a locked keyring asks for nothing. With any other backend the row shows the answer after **Load** or **Test credential resolution** has read the vault, and it clears when the name, host, protocol, group or source changes.
  - **Variable** — Read credentials from a named secret global variable
  - **Inherit** — Use credentials from parent group
  - **Script** — Resolve password from an external command (see [Script Credentials](#script-credentials))
  - **None** — No password (key-based auth)
- SSH key selection
- Key passphrase

**User name and domain from the vault:**
A vault entry's user name and domain are used together with its password, the same way for every backend and protocol:

- a non-empty user name or domain in the vault **replaces** the one on the connection;
- an empty one never clears the connection's value;
- a vault user name written `DOMAIN\user` is split into the domain and the user. An explicit domain field still wins over the prefix. An e-mail-style login (`user@corp.example`) is kept whole and does not change the domain, since some services use an address as the login;
- a domain that is not a valid domain name is ignored and logged.

At connect time this applies to that session only; the saved connection is not changed. **Load credentials from vault** (the folder button next to the password) fills the password, user name and domain into the editor, so **Save** stores them.

Where the domain comes from: libsecret, pass, macOS Keychain and the encrypted file store it in its own field. In **Bitwarden**, add a custom field named `domain` (any case) to the item; the notes are read as the domain only on RustConn's own `RustConn: …` items, never on an item found by *Search from vault root*. **Proton Pass** keeps it in a text field named `domain` on the item. KeePassXC (the user name and domain are not read yet), 1Password and Passbolt supply none.

**SSH Agent Authentication:**
Set the auth method (or the key source) to **SSH Agent** and pick one of the keys the agent currently holds from the dropdown. That choice is honoured at connect time: RustConn restricts the connection to the selected key with `-i <public key> -o IdentitiesOnly=yes`, so the other keys in the agent are not offered. The identity passed to `ssh` is the key's *public* half, written to `$XDG_RUNTIME_DIR/rustconn/agent-keys/`; the private key never leaves the agent and you are asked to confirm at most once. This matters on an agent holding many keys, where a server with a low `MaxAuthTries` can refuse the connection before the right key is reached.

If the agent is not running when the session starts, or no longer holds the selected key, the connection still goes ahead with every agent key offered, and the reason is written to the log. A tunnel that an RDP, VNC or SPICE connection opens through an SSH jump host uses the jump host's key in the same way, including a key picked from the agent.

**Keys RustConn adds to the agent itself:**
Some steps need a key in the agent that you have not loaded: a multi-hop jump-host chain (`ProxyJump`, `-J`), where OpenSSH does not hand `-i` to the per-hop processes, and SFTP or Midnight Commander, which cannot take a key file. If the agent does not hold the key yet, RustConn adds it with a 12-hour lifetime (`ssh-add -t 43200`) and, once the agent shows it, remembers the key by the public key stored in the key file itself. An OpenSSH key file carries its public key even when encrypted; a legacy PEM or PKCS#8 key does not, so RustConn adds such a key only into an agent that holds no keys at all, does not remember it, and only its 12-hour lifetime removes it. If a certificate (`<key>-cert.pub`) sits beside the key, `ssh-add` loads it too, and RustConn remembers and removes it together with the key. For SFTP and mc this is the agent those tools use: the one RustConn started, if it had to start one, otherwise your session's agent. The automatic add asks for no passphrase and keeps none. It gives up after 30 seconds, and an encrypted key that needs a passphrase is not loaded this way: add it in **Settings → Connection → SSH Agent** or with `ssh-add`. RustConn removes exactly the keys it remembered when you quit and, on Linux and macOS, when the screen locks or the system suspends or sleeps (the Flatpak and the Snap differ, see below); the next connection that needs a key adds it again.

Keys you loaded before RustConn's add are left alone. A key the agent already holds is not added again, and neither is a key whose certificate (`<key>-cert.pub`) the agent holds without the key itself: `ssh-add` would load the certificate again and give it RustConn's 12-hour lifetime in place of the one you chose. When RustConn cannot tell whether the agent holds it (the agent does not answer, or the key is a legacy PEM or PKCS#8 file and the agent already holds any key; a `.pub` beside it may be stale, so RustConn does not trust it), it does not add the key and shows or logs why; add such a key yourself. Midnight Commander then shows a warning and opens anyway, since the agent may hold the key. A key you add in **Settings → Connection → SSH Agent** comes off RustConn's list even if RustConn had added it earlier, so RustConn does not remove it later (for a key file without its own public key, RustConn stops removing any key it added to that agent), and RustConn never removes all keys from the agent. A removal RustConn had already sent to the agent just before your add (on exit, lock or suspend) can still take the key out; add it again then. The agent does not report who added a key, so a key RustConn added stays RustConn's until you add it through **Settings → Connection → SSH Agent**; a key you load with `ssh-add` in a terminal after RustConn added it is still removed on lock, suspend or exit. The 12-hour lifetime is the limit when RustConn cannot clean up: after a crash, and for a key `rustconn-cli sftp` added for the file manager it starts (it exits right after). After `rustconn-cli sftp --cli` or `--mc`, the CLI removes the key it added when `sftp` or mc exits normally. Ctrl+C in the terminal also stops `rustconn-cli`, so after it the key stays in the agent until its 12-hour lifetime ends.

Lock and suspend are detected over D-Bus: the screensaver's `ActiveChanged` signal (under the freedesktop or the GNOME `ScreenSaver` name) and login1 `PrepareForSleep`. RustConn holds a login1 delay lock so the keys are removed before the machine sleeps. A desktop that provides neither signal still gets the removal on exit. The Flatpak does not have access to these services by default, so there the keys are removed on exit and expire after 12 hours, but are not removed on screen lock or suspend; you can opt in with a `flatpak override`, see [Flatpak: removing RustConn's SSH keys on screen lock and suspend](INSTALL.md#optional-remove-rustconns-ssh-keys-on-screen-lock-and-suspend). In the Snap the screen lock is detected through the `desktop` interface, which is connected automatically, so the keys are removed on lock and exit; suspend is not detected there, and the Snap offers no interface you could connect for it. macOS has neither service; there RustConn watches the system's own notifications instead: the screen-lock notification (`com.apple.screenIsLocked`, also delivered while RustConn is in the background) and the will-sleep notification (`NSWorkspaceWillSleepNotification`). RustConn does not hold the sleep back for the removal, so it runs as the system goes to sleep; if it has not finished by then, it finishes when the system wakes. Turning the display off without locking the screen does not remove the keys.

**Security Key / FIDO2 Authentication (SSH):**
SSH connections support hardware security keys (YubiKey, SoloKey, etc.) via the `security-key` auth method. Requirements:
- OpenSSH 8.2+ on both client and server
- `libfido2` installed on the client (`sudo apt install libfido2-1`)
- An `ed25519-sk` or `ecdsa-sk` key generated with `ssh-keygen -t ed25519-sk`
- The key file path configured in the connection's SSH key field

**PKCS#11 / Smart-Card Authentication (SSH):**
For hardware tokens that expose keys through a PKCS#11 library (YubiKey PIV, OpenSC smart cards, etc.), set the **PKCS#11 Provider** field in the connection editor (**SSH options → Session** group) to the path of the provider library, for example `/usr/lib64/libykcs11.so.2`. RustConn maps this to `ssh -o PKCS11Provider=<path>`, so the token's keys are offered automatically without loading them into the SSH agent first.

- Works alongside any auth method — the provider simply offers the token's keys.
- The PIN/touch prompt appears directly in the session terminal.
- `IdentitiesOnly` is **not** forced, so the token keys are always offered. Leave the field empty (or set `none`) to disable it, including an inherited provider.
- The directive is imported automatically from `~/.ssh/config` (`PKCS11Provider …`).

> **Through a jump host:** OpenSSH does **not** pass `-o PKCS11Provider` to `ProxyJump` child connections. To authenticate the bastion itself with the token, enable the **PKCS#11 Provider** field on the *jump-host connection* — RustConn injects it into the first hop's `ProxyCommand` for terminal SSH and for RDP/VNC/SPICE tunnels. With a jump host the token may prompt once per hop, because each hop is a separate SSH process.

#### How an SSH password reaches the server

**Changed in 0.21.2.** A stored SSH password is now handed to OpenSSH itself rather than typed into the terminal. Nothing about configuring a connection changes — this is here because it changes what you *see* and what happens when a stored password is wrong.

RustConn writes the password to a file only your account can read, in your session's runtime directory, and tells `ssh` where to find it. OpenSSH asks for it at the moment it needs it, so a slow connection can no longer miss its own prompt — that was the defect behind a jump-host session sitting at `password:` doing nothing. The helper answers only the account-password question OpenSSH asks; a key passphrase, a host-key confirmation, a one-time code and a "your password has expired" prompt are all left to you, so a stored password cannot end up answering the wrong question. The file is removed as soon as it is read, and again when the session ends.

What you will notice:

- **No password appears to be typed.** The prompt simply does not show up. That is expected.
- **A wrong stored password fails the connection instead of asking again.** RustConn allows one attempt, which is what stops a stale saved password from walking an account into a lockout. Fix the password in the connection, or set the Password Source to **Prompt**, and reconnect.
- **A host you are connecting to for the first time is accepted automatically** unless the connection sets its own `StrictHostKeyChecking`. A host key that has *changed* is still refused — that check is untouched.

Some connections still have their password typed into the terminal, exactly as before 0.21.2, and for those the **Password Prompt** field under [Automatic Login](#automatic-login-telnet--serial) still applies:

| Connection | Why |
|------------|-----|
| Auth method **Security Key** or **Keyboard Interactive** | The touch or the challenge is the point of the method; RustConn must not answer ahead of it |
| A **PKCS#11 Provider** is set | Same reason — the token's PIN prompt comes first |
| A custom SSH option redirects authentication or routing (`IdentityFile`, `PreferredAuthentications`, `ProxyJump`, `ProxyCommand`, `BatchMode` and similar) | You have taken authentication over by hand, and RustConn will not override what you wrote |
| A **ProxyJump** or **ProxyCommand** set in your own `~/.ssh/config` | The bastion it starts would be asked for a password in the same form as the target, and RustConn will not risk sending one host's password to another |

The last row is detected by asking `ssh -G` what your configuration resolves to, which costs a few milliseconds and touches the network not at all. A bastion configured **in RustConn** is handled and does not fall back — each hop gets its own password out of band.

The last row also holds for the jump host of an RDP, VNC, SPICE, WinRM or Web tunnel: when your `~/.ssh/config` routes that jump host through a `ProxyJump` or `ProxyCommand`, the tunnel opens without sending the jump host's password.

#### Unlocking an encrypted SSH key

When a connection uses a key file protected by a passphrase, RustConn asks for the passphrase once, in its own **Unlock SSH Key** dialog, before `ssh` starts. The dialog appears when all of these hold:

- the key is in the OpenSSH format (`-----BEGIN OPENSSH PRIVATE KEY-----`, what `ssh-keygen` writes by default) and is encrypted;
- an SSH agent is running, and it holds neither the key nor the key's certificate (`<key>-cert.pub`);
- that agent has not refused a key earlier in this session;
- you have not cancelled the dialog for this key and agent earlier in this session.

It covers a connect, a reconnect, the key of the first jump host, and an SFTP or Midnight Commander launch. With the right passphrase the key goes into the SSH agent with a 12-hour lifetime (`ssh-add -t 43200`), and later connects in the session find it there and do not ask. RustConn removes the key from the agent again when you quit, and on screen lock and suspend where those can be detected (in the Flatpak only after the opt-in described in [INSTALL.md](INSTALL.md)); the next connect then asks again.

The passphrase is used for that one `ssh-add` and then forgotten. It is not saved, not put in any password vault and never read from one, so logging in with a key never depends on a vault. It reaches `ssh-add` through a file only your account can read, which is wiped and removed as soon as the add is done.

- **Wrong passphrase:** the dialog stays open and says so. After three wrong attempts it closes, and the connect goes on without the key in the agent: `ssh` asks for the passphrase in the terminal, as it did before.
- **Cancel:** the connect goes on exactly as before, with `ssh` asking in the terminal. RustConn remembers the Cancel for that key and agent until you quit, so later connects with the key do not open the dialog again and `ssh` asks in the terminal each time. To put the key in the agent after all, add it in **Settings → Connection → SSH Agent**.
- **An agent that does not accept added keys** (the 1Password agent, for one): RustConn shows a short notice, `ssh` asks in the terminal, and RustConn does not open the dialog for that agent again in this session.
- **Legacy key formats** (`BEGIN RSA PRIVATE KEY`, PKCS#8): no dialog; nothing changes for them. The same holds when the agent does not answer.

> **Agent Forwarding:** a connection with **Agent Forwarding** on lets the remote host use every key in your agent while you are connected, a key RustConn unlocked included. The connection editor shows a note when the option is on. Turn it on only for hosts you trust.

### Network Mode and Where a Jump Host Comes From

A connection can reach its target through a bastion without naming one itself. Three tiers are consulted, nearest first, and the nearest one that has a value wins — separately for each of the two ways a bastion can be named, *Jump Host* and *ProxyJump*:

| Tier | Where it is set | Applies to |
|------|-----------------|------------|
| Connection | Edit connection → protocol page → **Connection** → *Jump Host* / *ProxyJump* (SSH, SFTP and MOSH share the SSH page; RDP, VNC and SPICE each have a *Jump Host* of their own) | this connection only |
| Group | Edit group → **SSH Settings** → *Jump Host* / *SSH Proxy Jump* | every connection in the group, and in its subgroups |
| Global | Settings → **Connection** → *Network* → *Global Jump Host* / *Global ProxyJump* | every connection that inherits, including ungrouped ones |

**Network Mode** decides whether the inherited tiers are consulted at all. It is on the connection editor's **Basic** page, beside Host and Port — not on a protocol page, because the choice belongs to the connection and applies whatever its protocol:

- **Inherit from group or global** (default) — walk the group chain, then the global settings.
- **Direct** — connect straight to the host and ignore any inherited bastion. A jump host set on the connection *itself* still applies; *Direct* refuses inherited ones, not explicit ones.

The *ProxyJump* field's subtitle names the bastion a connection has inherited — a group's or the global one, whether it was typed as `user@host` or picked from the dropdown — so a connection routed through one is not silently doing so. It follows *Network Mode* as you change it, and says so when *Direct* is ignoring an inherited bastion.

#### Fallback Jump Hosts

A connection or a group can list **Fallback Jump Hosts** behind its *Jump Host* (connection: Edit connection → **Basic** → *Connection*; group: Edit group → **SSH Settings**). This works for SSH, SFTP, RDP, VNC, SPICE and WinRM. The list appears once a *Jump Host* is picked on that connection or group, and only for those protocols; removing the *Jump Host* hides it, and saving then drops it. A SPICE connection with *Unix Socket* on and a socket path set uses no *Jump Host*, so it shows no list either.

Before each new connection or reconnect, RustConn checks the gateways in order and uses the first one that accepts a TCP connection and identifies itself as an SSH server within the *port check timeout*. A toast names the fallback when one is used, and the next connection tries the primary again.

- If no gateway answers, RustConn tries the first one and shows the normal SSH error. It never falls back to connecting directly.
- Only reachability is checked. A gateway that answers but rejects your login, or that cannot reach the target, does not trigger a fallback.
- Fallbacks belong to the *Jump Host* at the same level: a connection with its own *Jump Host* does not pick up its group's fallbacks. The global tier has no fallback list.
- A gateway behind a free-text *ProxyJump* cannot be checked and is treated as available. Free-text *ProxyJump* values and custom *ProxyCommand* routes have no failover.
- `rustconn-cli connect` does not use saved jump hosts, so it has no failover; `rustconn-cli sftp --mc` and `--cli` do.

Three notes on scope:

- The **global** tier exists because a group cannot stand in for "everything". There is no single implicit root group — a top-level group is just a group with no parent, and there can be many — and an ungrouped connection has no chain to walk, so nothing set on a group can reach it.
- *Jump Host* and *ProxyJump* are two ways of naming a bastion, not two candidates for one slot. A *Jump Host* is a saved connection, so it also carries its port, its identity file and its own bastion chain — none of which fit in the text field. Each of the two resolves its own tier chain independently, so setting both is legitimate: they become two hops of one chain, the *Jump Host* contacted first and the *ProxyJump* value reached through it.
- An empty *ProxyJump* means "no bastion" at every tier, and falls through to the next one. This matters if you edit `config.toml` or `connections.toml` by hand: a stored empty string is not a value, it is nothing.

> **Tip:** The *Jump Host* dropdown (and the Web "Tunnel Through SSH" picker) is
> type-to-search. With a long connection list, open it and start typing part of a
> name or host to filter down to the one you want instead of scrolling.

#### The "Routing changed" question

RustConn remembers, on this computer only, where each connection went the last time you connected: its host, port, user name, password source and the jump host in front of it. Before the next connect it compares. If a connection now goes somewhere else, a dialog titled **Routing changed for “name”** shows the old and the new route and asks before the saved password is sent there. This guards a shared catalog (a synced group, a team file): someone who may edit a connection but cannot read its password could otherwise point it at their own machine and wait for you to connect.

- **No question** when you make the change yourself in RustConn: Settings → Connection (Global Jump Host, Global ProxyJump), the group editor, the connection editor, or Batch Edit (including a group change). The new route is recorded as the known one when you save, for every connection it affects, so changing the global jump host does not ask once per connection.
- **The question appears** when the change arrives any other way: group sync, an import, or `connections.toml` / `config.toml` edited by hand. Only a connection that already connected from this computer is checked; the first connect is recorded silently.
- Moving a connection to another group in the sidebar, or a rename, is not an edit of this kind: if the move changes the jump host the connection inherits, the question appears once at the next connect.

There is no switch to turn the question off, globally or per group. A group's jump host is part of what sync carries, so a per-group switch would let the same change that re-points a connection also turn the check off.

#### Choosing a jump host from a long list
Every Jump Host picker (the connection editor, the group editor, Settings → Network, the new-connection wizard and the tunnel builder) lists the same entries: SSH connections only, each written as `Group › Subgroup › name (host)`, ordered by group and then name, with connections that sit in no group first. The group is part of the text the dropdown searches, so typing a group name narrows the list to its connections. A very long entry leaves out the middle of its group path (`Prod › … › Rack-14 › name (host)`) before anything else, so the name and the host stay readable and searchable.
To keep the list short, open the connection you do not want offered, go to **Basic** and turn off **Offer as Jump Host** (shown for SSH connections only). It stays in the sidebar and everywhere else; it only disappears from the pickers. Connections that already use it as a jump host keep working, and still show it in their own picker, so opening and saving them does not clear the setting. Turn the switch back on to list it again.
To decide for a whole group, open the group, go to **SSH** and set **Offer as Jump Host** to **Don't offer** (or **Offer**); **Inherit**, the default, takes the choice of the parent group, and a group no ancestor decides for offers its connections. The nearest group that sets a choice wins, so a *Bastions* subgroup set to **Offer** stays listed inside a *Prod* group set to **Don't offer**. A connection whose own switch is off stays out of the pickers whatever its groups say, and a gateway something already uses stays listed in its picker, as above. The row sits outside the **SSH Settings** switch, so turning SSH Settings off does not reset it. From the CLI: `rustconn-cli group edit Prod --offer-as-jump-host false` (`true`, `false` or `inherit`).
#### QUIC (quicssh) ProxyCommand preset

The SSH page's **ProxyCommand** row carries a small QUIC button in its suffix. Clicking it fills the field with the quicssh preset — nothing more. It is a convenience preset, not a new protocol: the connection stays a plain SSH connection with a user-visible ProxyCommand, so jump hosts, exports, vault keys, connection testing and reconnect all behave exactly as they would for any other proxy command.

The preset routes the SSH transport through [moul/quicssh](https://github.com/moul/quicssh), which carries SSH over QUIC. Two things make that worth doing:

- **Connection migration** — QUIC survives a change of network path, so the SSH session can roam between networks (for example Wi-Fi to Ethernet) without dropping.
- **UDP NAT traversal** — QUIC runs over UDP, which reaches hosts behind an ISP-side NAT that would block a direct inbound TCP connection.

quicssh is **not bundled**. You install it yourself and put it on your PATH; the button's tooltip reports whether RustConn found the `quicssh` binary and, if not, how to install it. In the Flatpak and Snap builds the binary has to be reachable *inside the sandbox* — a copy installed only on the host is not visible to the sandboxed app, so the preset cannot work out of the box there even when quicssh is installed on the host.

> **Security note.** moul/quicssh uses `InsecureSkipVerify` on its QUIC transport, so the QUIC layer itself is not authenticated. The host's identity and your credential are still protected by the inner SSH layer, which performs its normal host-key check and authentication on top of the QUIC tunnel.

For RDP, VNC and SPICE a bastion means an SSH tunnel to it, set up automatically before the viewer starts. Those protocols have no SOCKS option of their own, and they inherit — and refuse, via *Direct* — exactly like SSH does.

**Advanced Tabs:**
- **Advanced** — Terminal theme override, remote monitoring override, session recording, activity monitor, retry, port knocking and fwknop SPA (the SPA keys are stored in the secret store, not in the connection file; an empty key row marked "in vault" keeps the stored key, and typing a new key replaces it. On the first start after upgrading to 0.26.0, plaintext keys are copied to the vault, read back and then removed from `connections.toml`; before that the file is copied to `connections.toml.pre-spa-vault.bak` (owner-only, it still holds the keys, so it is deleted after the first successful SPA connection). A locked or read-only backend leaves the keys in the file and the next start retries. Exports, Group Sync files and copies made on another machine carry no key, so enter it there. A RustConn older than 0.26.0 does not know the vault and skips the SPA packet silently after a downgrade. Moving to another backend needs **Credential Transfer**, which moves the SPA entries too), highlight rules, Wake-on-LAN configuration (MAC address, broadcast, port, wait time), monitoring override (enable/disable per connection, overrides global setting)
- **Automation** — Automatic login (expected text of the device's username/password prompts), expect rules for auto-responding to terminal patterns, pattern tester with built-in templates (Sudo, SSH Host Key, Login, etc.), pre-connect task, post-disconnect task (with conditions: first/last connection only)
- **Data** — Local variables (connection-scoped, override global variables), custom properties (Text/URL/Protected metadata)
- **Logging** — Session logging (enable/disable, log path template with variables, timestamp format, max file size, retention days, granular content options: log activity, log input, log output, add timestamps)

### WinRM (Windows PowerShell)

A WinRM connection opens a PowerShell session on a Windows machine in a terminal tab. It runs the [evil-winrm](https://github.com/Hackplayers/evil-winrm) client, which you install yourself (`gem install evil-winrm`, or your distribution's package). The Flatpak does not bundle it: install it on the host and RustConn runs it there, in your login shell, so it has to be on that shell's `PATH` (for rbenv, rvm or a gem directory, set up in `~/.profile`, not only in `~/.bashrc`). The Snap cannot run it at all. Without root, `gem install --user-install evil-winrm` puts the launcher in your Ruby user gem directory (`ruby -e 'puts Gem.user_dir'`, then `bin`); add that folder to `PATH`. Check with `command -v evil-winrm` in a login shell (`sh -lc 'command -v evil-winrm'`). On macOS use Homebrew's Ruby, not the system one, and link the launcher onto `PATH` as described in [macOS build notes](MACOS_BUILD.md); an application started from Finder does not read `~/.zshrc`, so a gem directory that is only on your interactive `PATH` is not found. See [WinRM or SSH for Windows](#winrm-or-ssh-for-windows).

- Windows has to have WinRM enabled (`Enable-PSRemoting` on the machine). The default port is 5985. Turn on **Use HTTPS** for an encrypted connection, usually port 5986, and set the port to match.
- Set **Username**, and **Domain** for a domain account. An account already written as `DOMAIN\user` or `user@domain` is left as it is.
- A local administrator other than the built-in `Administrator` is refused with `WinRM::WinRMAuthorizationError`: UAC remote restrictions strip its admin token over the network. Allow it on the Windows machine with `New-ItemProperty -Path HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System -Name LocalAccountTokenFilterPolicy -Value 1 -PropertyType DWord -Force`, or use a domain account. RustConn treats that refusal as a failed sign-in and does not reconnect automatically.
- A saved password is typed at the client's own prompt, so it never appears on a command line, and **Custom Arguments** refuses `-p`, `-H`, `--password` and `--hash` in every form the client accepts: abbreviated (`--pass`), with the value attached (`-pSECRET`, `--hash=…`) or inside a group of short options (`-np`). A short option with its value attached that happens to contain one of these letters is refused too: `-uHank` reads as `-u` plus `-H`, so write it as `-u Hank`. With no saved password, type it in the terminal.
- A **Jump Host** (or [fallback jump hosts](#fallback-jump-hosts)) reaches the machine through an SSH tunnel.
- To run PowerShell scripts on the machine, see [Run Local Script](#run-local-script).
- RustConn 0.24.10 and older cannot read a configuration, a Simple Sync file or a Group Sync `.rcn` file that holds a WinRM connection: the whole file fails to load. Update every device that shares the configuration or syncs it before adding one.

#### WinRM or SSH for Windows

Windows 10 (build 1809) and later, and Windows Server 2019 and later, ship OpenSSH Server as an optional feature ([install it](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh_install_firstuse); Windows Server 2025 has it installed). An ordinary RustConn **SSH** connection to such a machine, with PowerShell set as the server's default shell (the `DefaultShell` value under `HKLM:\SOFTWARE\OpenSSH`, see [OpenSSH Server configuration](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh-server-configuration)), is the preferred route: it needs no extra client and works in every package.

Use WinRM for older Windows versions, or where SSH is not enabled. [Run Local Script](#run-local-script) runs a `.ps1` file only over WinRM: over SSH it runs the script with `bash`.

Where each WinRM client comes from:

| Package | Interactive session (`evil-winrm`) | Run Local Script `.ps1` (`pywinrm`) |
|---------|-------------------------------------|-------------------------------------|
| Native Linux (.deb, .rpm, AppImage, source) | Menu → **Components** → *Protocol Clients* → evil-winrm (needs Ruby, see below), `gem install --user-install evil-winrm`, or your distribution's package | `python3-winrm` from your distribution, or `pip install pywinrm` |
| macOS | Homebrew's Ruby, then `gem install --no-document evil-winrm` and a link onto `PATH` ([steps](MACOS_BUILD.md)); the system Ruby is not enough | `pip install pywinrm` |
| Flatpak | Installed on the host (`gem install evil-winrm` or the distribution's package) and on the `PATH` of your login shell there; RustConn runs it through `flatpak-spawn --host` in that shell | Menu → **Components** → *Remote Scripts* → pywinrm |
| Snap | Not available; use SSH, or the Flatpak or a native package | Menu → **Components** → *Remote Scripts* → pywinrm |

### Automatic Login (Telnet & Serial)

Telnet and a serial console have no authentication protocol: the device prints a prompt and expects the account name and the password to be typed into the terminal. RustConn does that for you — the account name comes from the connection's **Username**, the password from its **Password Source**. Nothing is typed if neither is set.

Prompt wording differs wildly between vendors, so the expected text is configurable per connection or per group (Edit connection → **Automation** tab → **Automatic Login**):

| Field | Meaning |
|-------|---------|
| **Username Prompt** | Expected text before the account name is typed. Empty = built-in detection. |
| **Password Prompt** | Expected text before the password is typed. Empty = built-in detection. |

Both fields are matched as a **case-insensitive substring** of the line under the cursor — paste the literal wording the device prints, not a regex (regex belongs in Expect Rules).

The built-in detection already covers the common forms, so most devices need no configuration at all:

| Device | Prompt | Detected by default |
|--------|--------|---------------------|
| Huawei OLT MA5800 | `>>User name:` | yes |
| Huawei S6700 | `Username:` | yes |
| Datacom switches | `login:` | yes |
| Cisco / PuTTY-style | `login as:` | yes |
| Any of the above | `Password:` (and its translations) | yes |

Set the fields only when a device words its prompt differently, for example `Enter operator ID >`.

**Behaviour and limits:**

- Each step fires **once**. If the device rejects the credentials and prompts again, RustConn stops and hands the session over to you — automatic retries are how an account gets locked out.
- Watching stops after the terminal has been **idle** for 10 seconds — the clock restarts on every piece of output, so a device that spends a long time on its banner keeps the watcher alive instead of outliving it (changed in 0.21.2; the window used to run from the moment the session started, which meant a slow banner could outlast it). A hard ceiling of 2 minutes applies regardless, so a device printing a periodic heartbeat cannot keep the watcher running forever. The 10 seconds can be changed per connection (Edit connection → **Automation** → **Automatic Login** → *Login Timeout*) or per group (Edit group → **Automation** → *Login Timeout*); `0` there means "use the inherited value or the built-in default". The same value is stored as `login_timeout_secs` in the automation section of `connections.toml`.
- `Last login:` and `Last failed login:` in an MOTD are explicitly not treated as username prompts.
- The **Password Prompt** field also applies to SSH, but only to connections where RustConn types the password into the terminal. Since 0.21.2 most SSH connections instead hand the password to OpenSSH itself, which asks for it directly and never shows a prompt to match — see [How an SSH password reaches the server](#how-an-ssh-password-reaches-the-server). The field still applies to the SSH connections that fall back to the terminal watcher, listed there. The **Username Prompt** field is unused for SSH either way — the account name travels in the command line.
- Telnet transmits everything, including the password, **in clear text**. Automatic login does not change that; use SSH where you can.

> **Tip:** Set both fields on a *group* (Edit Group → **Automation** tab) to cover every device in a vendor folder at once. See [Group Automation](#group-automation-expect-rules--post-login-scripts).

### Automation (Expect Rules)

Expect rules automate interactive prompts during connection. Each rule matches a pattern in terminal output and sends a response.

**Configure Expect Rules:**
1. Edit connection → **Automation** tab → **Expect Rules**
2. Click **Add Rule**, or **From Template** for a ready-made rule set
3. Enter pattern (a regular expression) and response
4. Set priority (a higher number is checked first; the ↑ ↓ buttons move a rule)
5. Use the **Pattern Tester** below the rules to check what a line of output matches

> **Tip:** You can also configure Expect Rules at the group level (Edit Group → **Automation** tab). Connections with empty automation config automatically inherit rules from their parent group chain. See [Group Automation](#group-automation-expect-rules--post-login-scripts) for details.

**Examples:**
| Pattern | Response | Use Case |
|---------|----------|----------|
| `password:` | `${password}\n` | Auto-login with vault password |
| `\[sudo\] password` | `${password}\n` | Sudo password prompt |
| `Are you sure.*continue` | `yes\n` | SSH host key confirmation (first connection) |
| `Select option:` | `2\n` | Menu navigation |
| `Enter token:` | `${MFA_TOKEN}\n` | Use a global variable for MFA |

Rules execute in priority order, highest number first. The response is typed as written, except for four escapes: `\n` (a newline, which presses Enter; end a response with it, as the built-in templates do), `\r` (carriage return), `\t` (tab) and `\\` (one backslash). The escapes are read before variables are filled in, so a `${VAR}` value is sent unchanged, backslashes included.

**Built-in templates:** the **From Template** button next to **Add Rule** offers
ready-made rule sets you can drop in — Sudo Password, SSH Host Key Confirmation,
Login Prompt, Press Enter to Continue, and MOTD Pager (`--More--`). The SSH Host Key Confirmation
template answers both prompt forms OpenSSH uses on a *first* connection: the
single-line `Are you sure you want to continue connecting (yes/no/[fingerprint])?`
and the separate follow-up line newer versions print,
`Please type 'yes', 'no' or the fingerprint:`. The Press Enter to Continue template
also matches the bare `any key to continue` banner that pagers and appliance
prompts emit without a leading "Press".

> **Note on changed host keys:** none of the built-in rules answer the
> `REMOTE HOST IDENTIFICATION HAS CHANGED` warning. A changed key is exactly what a
> man-in-the-middle attack looks like, so RustConn never auto-accepts it — resolve a
> legitimate key rotation by hand (`ssh-keygen -R <host>`) so the decision stays
> explicit. A Proxmox VE folder refresh asks in a dialog whether to remove the old
> key (see *Dynamic Folders*); it still never accepts the new one.

**Variable Substitution in Responses:**

Expect rule responses support `${VARIABLE_NAME}` placeholders that are resolved at connection time. This lets you use dynamic values (passwords, tokens, environment-specific strings) without hardcoding them into rules.

Four placeholders are built in and come from the connection you are opening:

- `${password}` — the connection's password, read from the configured **Password Source** at connection time. Nothing is written into the rule, so the response stays safe to export or sync.
- `${username}` — the connection's Username, when it is set
- `${host}` — the connection's Host
- `${port}` — the connection's Port

Everything else resolves by name against your global variables (Menu → Tools → Variables), so `${MY_VARIABLE}` picks up the value of `MY_VARIABLE`. For the connection being opened a built-in wins over a global of the same name.

A set of **dynamic built-ins** is also available without defining anything, useful for tokens, banners or per-connection log lines:

| Variable | Expands to |
|----------|-----------|
| `${DATE_Y}` | Local year (`2026`) |
| `${DATE_M}` `${DATE_D}` | Local month / day, zero-padded |
| `${TIME_H}` `${TIME_M}` `${TIME_S}` | Local hour (24h) / minute / second, zero-padded |
| `${TIMESTAMP}` | Seconds since the Unix epoch |
| `${ENV_NAME}` | Value of the `NAME` environment variable (empty if unset) |

The environment form uses an underscore — `${ENV_HOME}`, not `${ENV:HOME}` — because a `${...}` reference cannot contain a colon. A variable *you* define with one of these names shadows the built-in, so defining `TIMESTAMP` yourself keeps your value. These resolve wherever `${...}` substitution runs (Expect responses, custom commands, and variable values) and in `.rsc` scripts (`print`, `ask`, `set`, `run`, `log` paths), except `${ENV_*}` in a script: it is left literal so a script cannot pull a secret out of the environment that `run` deliberately scrubs. They do not resolve in the [session-log Log Path](#session-logging) template, which has its own `${date}` / `${time}` set.

**Ask at connect time (`@ask:`).** Give a variable a value that starts with `@ask:` and RustConn asks you for it in a dialog every time a connection that references it opens, then substitutes what you type. This lets one connection serve several targets without duplicating it — the classic case is a host that changes:

| Variable value | What happens at connect |
|----------------|-------------------------|
| `@ask:Enter the ticket number` | A text field asks for the value |
| `@ask?:One-time code` | A hidden field (input not shown), for a token or PIN |
| `@ask:Select host\|prod.example\|staging.example` | A dropdown to pick one of the listed options |

Set a connection's Host to `${target}` and define a local variable `target` = `@ask:Select host|prod.example.com|staging.example.com`; on connect you choose the host from a dropdown. The prompt is collected from every field substituted at launch — Host, Username, an SSH startup command, a Custom Command, and enabled Expect responses — and all a connection's questions appear in one dialog. Answers apply to that connect only (the stored variable keeps its `@ask:` directive, so the next connect asks again) and are reused if the session reconnects. A hidden (`@ask?:`) answer is never written to disk. Cancelling the dialog cancels the connection.

Behaviour worth knowing:

- A rule whose response names a variable that cannot be resolved (e.g. `${UNKNOWN}`) is skipped: nothing is typed, the prompt is left to you, and a warning naming the variable goes to the log. A `${password}` that cannot be resolved means the connection has no Password Source configured.
- A secret variable other than `${password}` (for example `${AD_PASSWORD}`) written into a Custom Command, a Zero Trust Generic command or a pre-connect / post-disconnect task is substituted into the shell command line, so other users on the same machine can read it in the process list while the command runs. `${password}` in a Zero Trust Generic command is passed through the environment instead. For anything else, have the command read the value from a file or prompt for it.
- Unlike a Custom Command, the response is typed straight into the session rather than passed to a shell, so a password containing `$`, `!`, `;` or any other shell metacharacter is sent unchanged.
- A value containing a line break is rejected and the rule is skipped, because the newline would submit the answer before the rest of it was typed.
- Escape sequences in the rule (`\n`, `\t`, `\\`) are expanded before substitution, so a backslash inside a resolved password is left alone.
- A rule with **One-shot** enabled is discarded once it fires. A prompt that repeats — which is what a rejected password looks like — is handed back to you rather than answered again, since automatic retries are how an account gets locked out.

**Example — multi-step login with variables:**

| Pattern | Response | Description |
|---------|----------|-------------|
| `Username:` | `${PROD_USER}\n` | Global variable with username |
| `Password:` | `${password}\n` | Password from vault |
| `Verification code:` | `${OTP_CODE}\n` | Global variable (set before connecting) |
| `Select environment` | `production\n` | Static text, no variable needed |

### Command Macros

A command macro is a named, single-line command that you type into a terminal with one shortcut. Macros belong to one connection.

**Add a macro:** edit the connection → **Automation** tab → **Command Macros** → **Add Macro**. Fill in:

- **Name** — a label for the list.
- **Command** — one line; line breaks and control characters are refused.
- **Shortcut** — a GTK accelerator such as `<Control><Alt>r`. It needs Ctrl, Alt or Super (F1–F24 may be used alone), and it may not reuse an application shortcut or another macro's. The editor checks this as you type.
- **Run (append Enter)** — on by default. Switch it off to type the command without pressing Enter.

**Use a macro:** press the shortcut while that connection's terminal has keyboard focus. In a split tab, the focused pane's connection is used. `${username}`, `${host}`, `${port}` and your [variables](#global-variables) are filled in; a variable whose value is `@ask:` is asked for first, and `${password}` uses the password the connection was opened with. If no password is available or a reference is undefined, nothing is sent and a toast says why.

Macro shortcuts do nothing in RDP, VNC, SPICE and web sessions, while [keyboard passthrough](#keyboard-passthrough-mode) is on, and in detached session windows.

### Pre/Post Connection Tasks

Run commands automatically before connecting or after disconnecting.

**Configure Tasks:**
1. Edit connection → **Automation** tab
2. Expand **Pre-Connect Task** (runs before the connection is established) or **Post-Disconnect Task** (runs after the session ends) and switch on **Enable Task**
3. Enter the **Command** (a shell command; `${variable}` references are filled in)
4. Optionally set **Timeout (ms)** (`0` = no timeout), **Abort on Failure** (pre-connect only: a failed task cancels the connection) and **First Connection Only** / **Last Connection Only** (run only for the first connection opened, or the last one closed, in a folder)

**Examples:**
- Pre-connect: `nmcli con up VPN-Work` (connect VPN before SSH)
- Pre-connect: `ssh-add ~/.ssh/special_key` (load a specific key)
- Post-disconnect: `nmcli con down VPN-Work` (disconnect VPN after session)
- Post-disconnect: `notify-send "Session ended"` (desktop notification)

### Output Filter (Filter Command)

Pipe terminal output through an external command before displaying it. This is useful for syntax highlighting, bandwidth metering, or log colorization.

**Use cases:**

- **ChromaTerm** — highlight keywords in SSH output (errors, warnings, IP addresses) with colors
- **ccze** — colorize log output (syslog, Apache, etc.)
- **pv** — meter bandwidth of data flowing through the session
- Custom filters for grep-like highlighting or redaction

**Setup:**

1. Edit a connection (SSH, Telnet, Serial, Kubernetes, MOSH, Zero Trust) → **Automation** tab
2. Scroll to **Output Filter**
3. Enable the filter with the toggle
4. Enter the filter **Command** (e.g., `chromaterm`)
5. Optionally enter **Arguments** (space-separated; e.g., `--config ~/.chromaterm.yml`)
6. Click **Save**

**How it works:**

The session is started as a shell pipeline — `<session command> | <filter>` — so the
filter reads the session's output on its own stdin and writes to the terminal. Only
the output is redirected: in a POSIX pipeline the filter's stdin is the pipe, so the
session keeps the terminal for input and typing, `Ctrl+C` and full-screen programs
behave as usual.

Both the command and its arguments are passed as single, quoted words. Nothing in
them is interpreted by the shell, so a value that came in with an imported
connection cannot smuggle a second command. A leading `~/` is the one exception: it
is expanded to your home directory before quoting, because a filter's config file
is normally given that way.

If the filter is not installed — not on `PATH`, or an absolute path that does not
exist — the session starts **unfiltered** and a warning is logged. That check runs
before the session is spawned, on purpose: a pipeline into a missing command would
start and then lose every byte the session wrote.

**Example — ChromaTerm setup:**

1. Install ChromaTerm: `pip install chromaterm` or `pipx install chromaterm`
2. Create a config (optional): `~/.chromaterm.yml`
3. Set Command to `chromaterm` (no arguments needed for default config)
4. Connect — errors appear red, warnings yellow, IPs highlighted

**Example ChromaTerm config (~/.chromaterm.yml):**

```yaml
rules:
  - regex: '(?i)\berror\b'
    color: red bold
  - regex: '(?i)\bwarning\b'
    color: yellow
  - regex: '\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}\b'
    color: cyan
```

**CLI:**

```bash
# Set the output filter (enables it at the same time)
rustconn-cli update "server" --postpend-command chromaterm

# With arguments — repeat the flag, one argument each
rustconn-cli update "server" --postpend-command chromaterm \
    --postpend-arg --config --postpend-arg ~/.chromaterm.yml

# Turn the configured filter off without forgetting it, and back on
rustconn-cli update "server" --postpend-enabled false
rustconn-cli update "server" --postpend-enabled

# Remove the filter entirely
rustconn-cli update "server" --postpend-command ""
```

**Notes:**

- The filter applies to terminal-based protocols only (SSH, Telnet, Serial, Kubernetes, MOSH, Zero Trust). RDP, VNC, SPICE, and Web connections do not have terminal output.
- The filter command must be installed and on PATH, or specified as an absolute path.
- Arguments are space-separated in the UI field, and one per `--postpend-arg` on the command line. An argument containing a space needs the command line, since the UI field splits on whitespace.
- **Flatpak / Snap: run the filter on the host, not inside the sandbox.** A sandboxed RustConn has no `chromaterm` on its `PATH`, and pointing its `PYTHONPATH` at a host install fails because the sandbox's Python cannot see ChromaTerm's own dependencies (`yaml`/`pyyaml`) either (issue #343). Install ChromaTerm **on the host** (`pipx install chromaterm`), then set the filter **Command** to `flatpak-spawn` and its **Arguments** to `--host chromaterm` (Snap: `Command` = `chromaterm` only if the snap bundles it; otherwise prefer the Flatpak for this workflow). `flatpak-spawn --host` runs the host's `chromaterm` with the host's Python environment, so `yaml` resolves. The host binary still reads the session's piped output exactly as a local filter would.
- **stderr is not filtered.** The session's error output and the filter's own error output both go straight to the terminal, so a filter that complains is visible rather than silent. It also means errors are not colorized.
- The pipeline's exit status is the *filter's*, not the session's, because POSIX `sh` offers no portable way to recover it. A filtered session that fails therefore looks like a clean exit to auto-reconnect, which will not retry it. Turn the filter off while diagnosing a connection that drops.

### Custom Properties

Add arbitrary key-value metadata to connections for organization and scripting.

1. Edit connection → **Data** tab → **Custom Properties** section
2. Click **Add Property**
3. Enter key and value (e.g., `environment` = `production`, `team` = `backend`)
4. Properties are searchable and visible in connection details

### Script Credentials

Resolve passwords dynamically by running an external script or command. The script's stdout is used as the password. This is useful for integrating with custom secret management tools, HashiCorp Vault, or any command-line credential source.

**Configure:**
1. Edit connection → **Basic** tab → **Authentication** group
2. Set **Password Source** to **Script**
3. Enter the command in the script field (e.g., `vault kv get -field=password secret/myserver`)
4. Click **Test** to verify the script returns a password
5. Save

**Behavior:**
- The command is parsed via `shell-words` (supports quoting and escaping)
- Executed without a shell (direct process spawn) for security
- 30-second timeout — if the script doesn't complete, the connection fails with an error
- stdout is trimmed and stored as `SecretString` (zeroed on drop)
- Non-zero exit code → error with stderr message

**Examples:**
```bash
# HashiCorp Vault
vault kv get -field=password secret/servers/web-01

# AWS Secrets Manager
aws secretsmanager get-secret-value --secret-id myserver --query SecretString --output text

# Custom script
/usr/local/bin/get-password.sh web-01

# Pass (passwordstore.org)
pass show servers/web-01
```

### Quick Connect (Ctrl+Shift+Q)

Temporary connection without saving. Open it with Ctrl+Shift+Q, from the main menu, from the sidebar menu, or with the optional header button (**Settings ▸ Interface ▸ Window ▸ Show Quick Connect button in header**):
- Supports SSH, RDP, VNC, Telnet
- Optional template selection for pre-filling
- Password field for RDP/VNC
- **Recent history** — the last 15 Quick Connect sessions are remembered and persist across restarts (stored in settings; host, port, protocol and username only — never a password); shown as a "Recent" section with type-ahead filtering by host/username; clicking an entry fills protocol, host, port, and username fields instantly
- **Keyboard** — the Host field is focused the moment the dialog opens, and pressing Enter in any field connects (with a host filled in), so a quick connection can be made without touching the mouse
- **Links** — a `telnet://`, `vnc://` or `rdp://` link opens this dialog filled in, for you to confirm (see [Opening Links](#opening-links))

### Connection Actions

The right-click menu shows each item's shortcut at the right. The sidebar keys below work while the sidebar has focus, so Delete or Ctrl+E typed in a terminal goes to the remote program.

| Action | Method |
|--------|--------|
| Connect | Double-click, Enter, or right-click → Connect (a double-click focuses an already-running session; Shift/Ctrl+double-click, or Settings → Interface → Connections → "Open a new session on every double-click", starts another one) |
| Edit | Ctrl+E or right-click → Edit |
| Rename | F2 or right-click → Rename |
| Duplicate | Ctrl+D or right-click → Duplicate |
| Duplicate via Wizard | Right-click → Duplicate via Wizard… — opens the wizard filled in with the connection's name, group, host, port, user, domain, icon, jump host, SSH authentication method and key file, and the Serial, Kubernetes, Zero Trust and Web fields. Other settings (port forwards, automation, tags) are not copied: use **Duplicate** for a full copy |
| Duplicate as a numbered range | Right-click → Duplicate as Range… — `host[02-10]` creates `host02` … `host10`, and `host[2-10]` creates `host2` … `host10`. *Host Pattern* fills in by itself when the host contains the connection's name; otherwise enter one such as `10.0.0.[2-10]`. Up to 256 at a time; names that already exist are skipped |
| Copy/Paste | Ctrl+C / Ctrl+V (sidebar focus) or Menu → Copy/Paste Connection |
| Delete | Delete key or right-click → Delete (moves to Trash) |
| Move to Group | Drag-drop, Ctrl+M or right-click → Move to Group |
| Open New Session | Right-click → Open New Session (a second session of a connection that already runs) |
| Disconnect | Right-click a connected row → Disconnect |
| Set Up Key Authentication | Right-click an SSH row → Set Up Key Authentication… |
| Execute Snippet | Right-click → Execute Snippet... (sends snippet to active session) |
| Start/Stop Recording | Right-click connected session → Start/Stop Recording |

**Opening the context menu:** Besides right-click, the context menu for the selected row can be opened with the **Menu** key or **Shift+F10** (standard GNOME keyboard access, anchored to the selected row), or via a **touch long-press** on touchscreens. The menu supports Up/Down (with wrap-around) plus Home/End navigation and is announced to screen readers.

### Undo/Trash Functionality

Deleted items are moved to Trash and can be restored:
- A single connection or group is deleted after a confirmation dialog; then an "Undo" notification appears
- Click "Undo" to restore the deleted item
- Deleting several selected items at once also moves them to Trash; the notification "Moved N item(s) to Trash" has an "Undo" that restores all of them. If it has gone, restore from the Trash row
- Items stay in Trash, with their saved vault credentials, until you choose **Empty Trash**
- Trash is persisted across sessions for recovery

**The Trash row:** while the trash holds anything, a 🗑 **Trash** row appears at the bottom of the sidebar tree, like the Favorites group at the top. Expand it to see the deleted connections and groups.
- Right-click an item → **Restore** puts it back (the same action as the "Undo" notification)
- Right-click an item → **Delete Permanently…** asks for confirmation, then removes that one item for good, with its saved vault credentials. This cannot be undone
- Right-click the **Trash** row → **Empty Trash** asks for confirmation, then removes everything in the trash for good, including saved vault credentials. This cannot be undone
- The row disappears when the last item is restored or the trash is emptied
- Items in the Trash row cannot be connected, edited or dragged; restore them first

### Test Connection

In connection dialog, click **Test** to verify connectivity before saving.

### Pre-connect Port Check

For SSH, SFTP, Telnet, MOSH, RDP, VNC and SPICE connections, RustConn performs a fast TCP port check before connecting. The check is skipped when the connection does not reach the host directly: a jump host, a ProxyJump or ProxyCommand, an RDP Gateway or a SPICE proxy. An SSH session also skips it when its group supplies a ProxyJump, or when a ControlMaster connection to the host is already open.
- Provides faster feedback (2-3s vs 30-60s timeout) when hosts are unreachable
- On by default. The Settings dialog has no switch for it: set `pre_connect_port_check = false` in the `[connection]` table of `config.toml` to turn it off everywhere, and `port_check_timeout_secs` (default 3) to change the timeout
- Per-connection **Skip port check before connecting** (Edit connection → **Advanced** → **Connection Behavior**) for special cases (firewalls, port knocking, VPN)

### Copy Menu

Right-click a connection in the sidebar or in a smart folder → **Copy ▸**, or right-click a session tab in the main window (or a tab of a tabbed detached window) → **Copy ▸**. The menu lists only what this connection actually has (0.22.15+):

| Entry | Copies | Shown when |
|-------|--------|------------|
| **Host** | The host name or address as stored (not resolved to an IP) | The connection has a host |
| **Port (2222)** | The port number; the label shows it, so routers on different ports can be told apart | The protocol has a port (not Serial, Kubernetes, Zero Trust or Web) |
| **Address** | `host:port`, with an IPv6 address in brackets (`[2001:db8::1]:22`) | Host and port are both present |
| **Username** | The username resolved at connect time, otherwise the one stored on the connection, otherwise the one the password source supplies | A username is stored, or the password source can supply one (vault, variable, script, group) |
| **Password** | The password, from the credential cached at connect time or from the secret backend | The password source is not *None* or *Prompt* |
| **SSH Command** | `ssh [-p PORT] [-J BASTION] [user@]host`, quoted for the shell, with the bastion resolved from the connection, its group and the global network settings | SSH and SFTP connections |
| *Custom properties* | The property's value, one entry per property that has a value, under a separator | The connection has custom properties |

- The SSH command contains only what is needed to reach the host. Identity files, `-o` options and the startup command are left out, so pasting it never runs anything on the remote host. A bracketed IPv6 host is written without its brackets, which `ssh` does not accept, and a host or username starting with `-` gets `--` in front, so `ssh` cannot read it as an option.
- The password and **Protected** custom properties are cleared from the clipboard after 30 seconds, only if the clipboard still holds the copied value. Their values never appear in a menu label.
- In the sidebar the submenu works from the keyboard as well: **Right** opens it, **Left** or **Backspace** goes back.
- **Connection Details** (ⓘ at the right end of the tab bar, 0.27.5+) shows the same fields for the connection on screen, each with its value and a copy button; in a split it describes the focused pane. A session group window has the button at the end of its tab bar, a detached session window in its header bar. The password and **Protected** properties show no value, and neither does a username that only the password source knows: opening the popover never asks the secret backend, the copy button does. On a tab with no saved connection the popover says so. Escape closes it.
- **Ctrl+Alt+C** copies the **Address** of the active tab without opening a menu, and in a split it copies the focused pane's connection. In a detached window it copies that window's session. It does nothing on a tab with no saved connection (the Welcome tab, a local shell, a quick connection) or a connection without an address, such as Web.
- Toast notifications confirm the action or explain why it failed.

### Check if Online

Right-click a connection → **Check if Online** to probe whether the host is reachable.

- Starts an async TCP port probe (polls every 5s for up to 2 minutes)
- If the host comes online within the timeout, RustConn auto-connects
- Toast notifications show progress and result

### Connect All in Folder

Right-click a group in the sidebar → **Connect All** to open all connections in that group (including nested subgroups) simultaneously. A connection that fails to start gets its own failure tab (see [Connection Failure Tabs](#connection-failure-tabs)), so every reason stays readable once the batch is done.

### Connection Failure Tabs

When a connection fails before it has a session tab, RustConn opens a tab for the failure. This covers a failed port check, a jump host or SSH tunnel that does not come up, a missing client (no VNC or SPICE viewer, FreeRDP not installed), a first embedded RDP attempt that is refused, and a Web page that never loads. The tab shows the connection's name, where it was going (`user@host:port`, the URL or the device), and the reason the start gave. You can select the reason and copy it. **Retry** starts the connection again and closes the failure tab.

- A connection has at most one failure tab. A failure on the next attempt replaces it, and the tab closes by itself when the connection opens a tab of its own.
- A failure tab is not a session. It is not counted as an open session, it is not saved with a workspace, and it closes without the **Close Connected Tab?** question.
- Sessions that already have a tab keep it when they fail, as before: an SSH or Telnet tab shows what the client printed and the Reconnect banner, and a VNC tab shows **Connection error**.
- An RDP server that refuses the password gets no failure tab: RustConn asks for the password again instead.
- The sidebar still marks a failed connection, and History still records the attempt.

### Refresh Credentials and Reconnect

RustConn keeps the credentials it resolved for a connection for a few minutes, so a reconnect does not ask the vault again. When the password changed on the server and in your vault, choose **Refresh Credentials and Reconnect** to make the next attempt read the vault again: in the connection's context menu under **Troubleshoot** (for a connection with no live session), or in the right-click menu of a disconnected tab. RustConn drops its cached copy of that connection's credentials and connects through the normal credential resolution, so a locked vault asks to be unlocked as usual. Other connections keep their cache, apart from one extra vault lookup. The saved connection is not changed, and the log records only that a refresh happened, never a user name or a secret.

### Diagnose Connection

When a connection will not open, **Diagnose Connection…** looks for the reason. Open it from **Troubleshoot ▸ Diagnose Connection…** in a connection's right-click menu, from the right-click menu of a tab, or from the **Diagnose** button of Connection Details. The same checks run from a terminal as [`rustconn-cli diagnose`](CLI_REFERENCE.md#diagnose--find-out-why-a-connection-does-not-work).

The run starts when the dialog opens and does not block the main window. It goes through five steps, each an expander that opens by itself when it holds a warning or a failure, and the verdict sits above them in one sentence with the next thing to do:

1. **Configuration**: the host and port, the jump hosts and where they are set, and settings that a probe cannot see through (ProxyCommand, RD Gateway, SOCKS).
2. **Required components**: the client program the protocol needs and how to install it for the way RustConn was installed.
3. **Credentials**: where the credentials come from. A vault is only asked whether it is reachable and has an entry; no password is read, and a credential script is never run.
4. **Local checks**: DNS, `known_hosts`, and for SSH the key file and the agent.
5. **Route checks**: a dial to the target and the first bytes it sends, or the first jump host and then the target through it, in batch mode, which never sends a password.

A failed check does not stop the run, so everything that is wrong is listed; a check that needs what a failed one did not give is skipped and says so. Every row names its outcome in words as well as an icon. Diagnosing changes nothing: no connection, `known_hosts`, vault entry or setting. If a vault is locked or the connection has a problem you can fix in place, the dialog offers **Unlock** and **Edit Connection**.

- **Cancel**, or closing the dialog, stops the run; the button reads "Cancelling…" until it has stopped. A client program that hangs on `--version` is given 3 seconds.
- **Run Again** repeats the checks, for example after you start the VPN.
- **Copy Report** copies the report as English text. By default it is safe to paste into an issue: hosts are called `target` and `jump-1`, and it holds no user name, path or identifier. The switch **Include host names and details** adds host names and key file names to the report; it still holds no user name, path or secret.

### Auto-reconnect on Session Failure

When a terminal session such as SSH disconnects unexpectedly (server reboot, network failure), RustConn automatically probes the host with exponential backoff and reconnects when the server comes back online. The connection's **Automatic Reconnection** settings (Edit connection → **Advanced**) set the number of attempts and the first and largest delay; without them RustConn makes 3 attempts, waiting 1 s and doubling up to 30 s. The reconnect banner is still shown for manual reconnect if auto-reconnect gives up. When reconnecting would be wrong (a refused SSH login, a session that crashed right after starting, expired cloud credentials) it is skipped, see [Session Reconnect](#session-reconnect).

### After the Computer Wakes from Sleep

Suspending the machine leaves every open connection half-open: the link is dead but neither side has said so. RustConn handles that on two levels.

**Kernel-level detection.** Embedded RDP and VNC sessions enable TCP keepalive on their socket — the first probe after 15 s of silence, then up to three probes 5 s apart — so a connection that did not survive the sleep is reported within about 30 s instead of hanging indefinitely. A 30 s `TCP_USER_TIMEOUT` covers the other half: without it, input you send to a dead session would be retransmitted by the kernel for 13 to 30 minutes before failing.

**Immediate feedback.** Waiting even 30 s in front of a picture that may be minutes old is misleading, so RustConn notices the resume itself. Every embedded RDP session that still reports itself as connected is **dimmed** and shown its reconnect banner, with a note that the connection may have been lost while the computer slept. The dimming is the honest signal: RustConn does not yet know whether the session is alive.

Nothing is disconnected on suspicion. A session that outlived a short sleep un-dims by itself as soon as its next frame arrives. Five seconds after the resume, sessions that have meanwhile been confirmed dead are reconnected — but only those, and only where auto-reconnect is enabled for the connection.

> **Note:** Reconnecting an RDP session starts a new logon; it does not resume the same Windows session, because the embedded client cannot present the server's auto-reconnect cookie. Whether your open windows come back is up to the server's own session policy.

### Network Change Monitor

RustConn monitors network interface changes via `gio::NetworkMonitor` and reacts immediately when a network switch occurs (e.g. WiFi → Ethernet, VPN reconnect, dock/undock):

1. **Stale socket cleanup** — all SSH `ControlMaster` sockets are closed (`ssh -O exit`) so new connections do not attempt to multiplex through dead master connections
2. **Toast notification** — "Network changed — cleaning stale connections" informs the user
3. **Auto-reconnect** — disconnected sessions with auto-reconnect enabled are reconnected without waiting for the backoff timer (3 s delay after socket cleanup to let background `ssh -O exit` complete)
4. **Embedded RDP/VNC** — embedded (non-VTE) sessions in disconnected/error state are reconnected via their native `reconnect()` method, not only through the VTE reconnect overlay

**Smart throttling:**

| Condition | Behavior |
|-----------|----------|
| Connectivity below `Full` (captive portal, limited) | Reconnect skipped; toast: "Network limited — full connectivity not yet available" |
| >3 network-change events within 60 seconds (VPN flapping) | Quiet mode: socket cleanup only, no toast spam or wasted reconnection attempts |

**SSH keepalive defaults (0.18.8+):**

All SSH sessions now apply `ServerAliveInterval=15` + `ServerAliveCountMax=3` by default (unless the user configures a custom value via Custom Options). Dead connections are detected within ~45 seconds instead of relying on TCP timeout (15+ minutes). This makes network-change detection faster: the SSH client notices the dead link promptly and exits, triggering the reconnect flow.

---

## Protocols

Protocol-specific options are configured in the connection dialog's protocol tab. This section covers each protocol's unique features and settings.

**Protocol Options Summary:**

| Protocol | Options |
|----------|---------|
| SSH | Auth method (password, publickey, keyboard-interactive, agent, security-key/FIDO2), key source (default/file/agent), PKCS#11 provider (hardware token/smart card), proxy jump (Jump Host), ProxyJump, IdentitiesOnly, ControlMaster, agent forwarding, Waypipe (Wayland forwarding), X11 forwarding, compression, startup command, verbose mode, backspace/delete key behavior, custom SSH options, port forwarding (local/remote/dynamic) |
| RDP | Client mode (embedded/external), FreeRDP client selection (auto/specific binary), external window sizing (fit to screen/fullscreen/custom resolution/all monitors), dynamic resolution and smart sizing for legacy servers, performance mode (quality/balanced/speed), resolution, color depth, display scale override, audio redirection, RDP gateway (host, port, username), keyboard layout, disable NLA, clipboard sharing with direction control (off / remote-to-local / local-to-remote / both), shared folders, mouse jiggler (prevent idle disconnect, configurable interval 10–600s), autotype (send text as keystrokes, configurable inter-character and initial delay), custom FreeRDP arguments |
| VNC | Client mode (embedded/external), performance mode (quality/balanced/speed), encoding (Auto/Tight/ZRLE/Hextile/Raw/CopyRect), compression level, quality level, display scale override, view-only mode, scaling, clipboard sharing, custom arguments |
| SPICE | TLS encryption, CA certificate (with inline validation), skip certificate verification, USB redirection, clipboard sharing, image compression (Auto/Off/GLZ/LZ/QUIC), proxy URL, shared folders |
| MOSH | Predict mode (Adaptive/Always/Never), SSH port, UDP port range, server binary path, backspace/delete key behavior, custom arguments |
| Telnet | Custom arguments, backspace key behavior, delete key behavior |
| WinRM | Use HTTPS, custom arguments |
| Serial | Device path, baud rate, data bits, stop bits, parity, flow control, custom picocom arguments, backspace/delete key behavior |
| Kubernetes | Kubeconfig path, context, namespace, pod, container, shell, busybox mode, busybox image, custom kubectl arguments |
| ZeroTrust | Provider-specific (AWS SSM, GCP IAP, Azure Bastion, Azure SSH, OCI Bastion, Cloudflare Access, Teleport, Tailscale SSH, HashiCorp Boundary, Hoop.dev, Generic Command), custom CLI arguments |
| Web | URL, browser mode (Embedded/System/Custom), credential autofill, JavaScript toggle, accept invalid TLS certs, zoom level, tunnel through an SSH connection (embedded, SOCKS) |

### SSH

#### Port Forwarding

Forward TCP ports through SSH tunnels. Three modes are supported:

| Mode | SSH Flag | Description |
|------|----------|-------------|
| Local (`-L`) | `-L local_port:remote_host:remote_port` | Forward a local port to a remote destination through the tunnel |
| Remote (`-R`) | `-R remote_port:local_host:local_port` | Forward a remote port back to a local destination |
| Dynamic (`-D`) | `-D local_port` | SOCKS proxy on a local port |

**Configure Port Forwarding:**
1. Edit an SSH connection → **Protocol** tab
2. Scroll to **Port Forwarding** section
3. Select direction (Local, Remote, Dynamic)
4. Enter local port, remote host, and remote port (remote host/port hidden for Dynamic)
5. Click **Add Forward**
6. Add multiple rules as needed
7. Click **Save**

**Examples:**
- Local: forward local port 8080 to remote `db-server:5432` → access the database at `localhost:8080`
- Remote: expose local port 3000 on the remote server's port 9000
- Dynamic: create a SOCKS proxy on local port 1080

**Automatic SOCKS port.** Leave a Dynamic forward's local port at `0` and RustConn
picks a free local port each time you connect, shown in the summary as
`D auto (SOCKS)`. This avoids port clashes when the same connection is opened
twice, or when several tunnels run at once. The chosen port is written to the log
at connect time (`Assigned a random local SOCKS proxy port …`); point your browser
or a local command at `socks5://127.0.0.1:<that port>`. A fixed port still works —
set any non-zero value to keep the same SOCKS port every time.

**Import Support:**
Port forwarding rules are automatically imported from:
- SSH config (`LocalForward`, `RemoteForward`, `DynamicForward` directives)
- Remmina SSH profiles
- Asbru-CM configurations
- MobaXterm sessions

#### Session Options

The SSH tab in the connection dialog contains session-level toggles that control how the SSH connection behaves. These are in the **Session** options group.

| Option | SSH Flag | Description |
|--------|----------|-------------|
| Agent Forwarding | `-A` | Forward your local SSH agent to the remote host, allowing key-based authentication to further servers without copying keys. While connected, the remote host can use every key in the agent, including keys RustConn unlocked (see [Unlocking an encrypted SSH key](#unlocking-an-encrypted-ssh-key)) |
| X11 Forwarding | `-X` | Forward X11 display to your local machine — run graphical X11 apps on the remote host and see them locally |
| Compression | `-C` | Compress the SSH data stream — useful on slow or high-latency connections |
| Connection Multiplexing | `ControlMaster=auto` | Reuse a single TCP connection for multiple SSH sessions to the same host. Subsequent connections open instantly without re-authenticating. RustConn adds `ControlPersist=60` so the master connection stays alive for 60 seconds after the last session closes. The shorter persist time (reduced from 10 minutes in 0.18.7) combined with proactive socket cleanup on network change prevents new connections from trying to multiplex through dead master sockets. When RustConn exits, all ControlMaster sockets are automatically closed to prevent stale sockets from lingering in the filesystem |
| Waypipe | `waypipe ssh ...` | Forward Wayland GUI applications (see [Waypipe](#waypipe-wayland-forwarding) below) |
| Verbose | `-v` | Show detailed SSH debug output in the terminal for diagnosing connection issues (auth failures, key negotiation, resets) |
| Multipath TCP | `mptcpize run` | Use multiple network paths simultaneously for seamless mobility (switch between Wi-Fi and Ethernet without dropping the connection) and bandwidth aggregation. See [Multipath TCP (MPTCP)](#multipath-tcp-mptcp) below |

**Configure:**
1. Edit an SSH connection → **Protocol** tab
2. Scroll to the **Session** group
3. Toggle the desired options
4. Click **Save**

All toggles are off by default. They can be combined freely — for example, enabling both Agent Forwarding and Compression at the same time adds `-A -C` to the SSH command.

#### Backspace and Delete Behavior

Network appliances and older Unix systems often disagree with the code RustConn sends when you press Backspace: instead of erasing, they echo `^?` or beep, and the remote side offers no way to fix it. The **Keyboard** group sets what each key sends for that connection.

| Setting | Sends | Use when |
|---------|-------|----------|
| Automatic | Backspace: `^?` (`0x7F`), Delete: `\e[3~` | Default — correct for Linux, BSD and macOS hosts |
| Backspace (^H) | `0x08` | The host expects `Ctrl+H` as its erase character (switches, routers, embedded systems) |
| Delete (^?) | `0x7F` | The host expects `Ctrl+?` — useful when assigned to the Delete key |

**Configure:**
1. Edit an SSH connection → **Protocol** tab
2. Scroll to the **Keyboard** group
3. Pick what **Backspace sends** and what **Delete sends**
4. Click **Save**

The setting belongs to the terminal, not to the `ssh` command, so it takes effect from the next connect onwards without changing the arguments RustConn passes to SSH. It then stays in force for the life of the session: reconnecting in place keeps it, and so does saving Settings → Terminal, which reinstalls the global key bindings over open terminals and used to drop the per-connection choice back to Automatic. Existing connections keep the previous behavior — Automatic.

Telnet, MOSH and Serial have the same **Keyboard** group in their own protocol tabs, since all of them draw into the same terminal widget. SFTP does not: an SFTP connection opens a file manager or `mc` rather than a terminal, so there is nothing for the setting to apply to. An SFTP connection created from a converted SSH connection keeps whatever value it had stored, it is simply not shown or used.

#### Custom Options

Pass arbitrary `-o` options to the SSH command. This is for advanced SSH configuration that doesn't have a dedicated UI toggle.

**Configure:**
1. Edit an SSH connection → **Protocol** tab → **Session** group
2. In the **Custom Options** field, enter comma-separated `Key=Value` pairs

**Format:** `Key1=Value1, Key2=Value2`

You can also paste options in the `-o Key=Value` format directly from the command line — the `-o` prefix is stripped automatically.

**Examples:**

| Custom Options field | Resulting SSH flags |
|---------------------|---------------------|
| `ServerAliveInterval=60, Compression=yes` | `-o ServerAliveInterval=60 -o Compression=yes` |
| `-o StrictHostKeyChecking=no, -o ServerAliveInterval=60` | Same result (prefix stripped) |
| `ServerAliveCountMax=3` | `-o ServerAliveCountMax=3` |
| `ProxyCommand=nc -X 5 -x proxy:1080 %h %p` | `-o ProxyCommand=nc -X 5 -x proxy:1080 %h %p` |

**Note:** For port forwarding (`-L`, `-R`, `-D`), use the dedicated **Port Forwarding** section instead of Custom Options. The subtitle in the dialog reminds you of this.

**Note:** Since 0.18.8, `ServerAliveInterval=15` and `ServerAliveCountMax=3` are applied by default to all SSH sessions. You only need to set them in Custom Options if you want a *different* value (e.g. `ServerAliveInterval=60` for a slow satellite link). Setting either option explicitly in Custom Options overrides the default.

**Dangerous directives** (`ProxyCommand`, `LocalCommand`, `PermitLocalCommand`, `RemoteCommand`, `Match`) are **dropped** from Custom Options for security: if you put one here it is logged as a warning and *not* passed to `ssh`. To route through a proxy command, use the dedicated **ProxyJump / ProxyCommand** field on the Connection page instead — that is honoured, because it is an explicit, single-purpose setting rather than a free-form option list.

#### Startup Command

Run a command automatically after the SSH connection is established.

**Configure:**
1. Edit an SSH connection → **Protocol** tab → **Session** group
2. Enter the command in the **Startup Command** field

The command is appended to the SSH invocation and executes in the remote shell immediately after login.

**Examples:**
- `htop` — open system monitor on connect
- `cd /var/log && tail -f syslog` — jump to logs
- `tmux attach || tmux new` — attach to or create a tmux session

#### Verbose Mode (Connection Debugging)

Enable SSH debug output to diagnose connection issues such as resets by remote devices, authentication failures, or key negotiation problems.

**Configure:**
1. Edit an SSH connection → **Protocol** tab → **Session** group
2. Enable the **Verbose** checkbox
3. Save and connect

When enabled, RustConn adds the `-v` flag to the SSH command. Detailed debug output appears directly in the terminal, showing each handshake phase, key exchange, authentication method tried, and any errors.

**When to use:**
- Connection is reset by the remote device without explanation
- Authentication fails but the reason is unclear
- Need to verify which SSH key or auth method is being used
- Diagnosing proxy jump or port forwarding issues

**Tip:** Disable verbose mode after debugging — the output is noisy and clutters normal terminal sessions.

#### Waypipe (Wayland Forwarding)

Waypipe forwards Wayland GUI applications from a remote host to your local
Wayland session — the Wayland equivalent of X11 forwarding (`ssh -X`).
When enabled, RustConn wraps the SSH command as `waypipe ssh user@host`,
creating a transparent Wayland proxy between the machines.

**Requirements:**

- `waypipe` installed on **both** local and remote hosts
  (`sudo apt install waypipe` / `sudo dnf install waypipe`)
- A running **Wayland** session locally (not X11)
- The remote host does not need a running display server

**Setup:**

1. Open the connection dialog for an SSH connection
2. In the **Session** options group, enable the **Waypipe** checkbox
3. Save and connect

RustConn will execute `waypipe ssh user@host` (with automatic password injection
for vault-authenticated connections). If `waypipe` is not found on PATH, the
connection falls back to a standard SSH session with a log warning.

You can verify waypipe availability in **Settings → Clients**.

**Example — running a remote GUI application:**

After connecting with Waypipe enabled, launch any Wayland-native application
in the SSH terminal:

```bash
# Run Firefox from the remote host — the window appears on your local desktop
firefox &

# Run a file manager
nautilus &

# Run any GTK4/Qt6 Wayland app
gnome-text-editor &
```

The remote application window opens on your local Wayland desktop as if it
were a local window. Clipboard, keyboard input, and window resizing work
transparently.

**Tips:**

- The remote application must support Wayland natively. X11-only apps will
  not work through waypipe (use X11 Forwarding for those).
- For best performance over slow links, waypipe compresses the Wayland
  protocol traffic automatically. You can pass extra flags via SSH custom
  options if needed (e.g., `--compress=lz4`).
- If the remote host uses GNOME, most bundled apps (Files, Text Editor,
  Terminal, Eye of GNOME) work out of the box.
- Qt6 apps work if `QT_QPA_PLATFORM=wayland` is set on the remote host.
- To check which display protocol your local session uses:
  `echo $XDG_SESSION_TYPE` (should print `wayland`).

#### Elevated Credentials (sudo/su Injection)

Answers privilege-escalation prompts (sudo, su, doas, Cisco-style `enable`) during an
SSH session with **this connection's password**. RustConn's expect engine recognizes
the prompt and types the credential for you.

**Use cases:**

- Running commands as root without typing the password each time
- Automating multi-step administrative workflows
- Network equipment that prompts for an "enable" password
- Systems with custom privilege-escalation tools

**Setup:**

1. Edit an SSH connection → **Protocol** tab
2. Scroll to **Elevated Credentials**
3. Enable **Inject Password at Escalation Prompts**
4. Set an optional **Delay Before Sending** (0–5000 ms to wait after the prompt appears before answering — raise it for network equipment that prints its prompt before it is ready to read)
5. Optionally add **Custom Prompt Patterns**, one regex per line, to replace the built-in set
6. Click **Save**

**Default prompt patterns:**

```
^\[sudo(?:: [\p{L} ]+)?\] (?i:password|mot de passe|passwort|contraseña|senha|wachtwoord|пароль|hasło|heslo|parola|парола|პაროლი|密码)\b[^:]*[:\x{FF1A}]\s*$
^(?i:password|mot de passe|passwort|contraseña|senha|wachtwoord|пароль|hasło|heslo)\s*:\s*$
^\[su: [\p{L} ]+\] (?i:password|mot de passe|passwort|contraseña|senha|wachtwoord|пароль|hasło|heslo|parola|парола|პაროლი|密码)\b[^:]*[:\x{FF1A}]\s*$
^doas \([^)]+\) password:\s*$
^[Ee]nable [Pp]assword:\s*$
```

These cover sudo, su, doas and Cisco-style enable prompts, including sudo-rs's `[sudo: authenticate] Password: ` and its `su`'s `[su: authenticate] Password: `, whose context is translated (`[sudo: 验证] 密码： `). The sudo, su and sudo-rs patterns match the word "password" in French, German, Spanish, Portuguese, Dutch, Ukrainian/Russian, Polish and Czech/Slovak; after a `[sudo…]` or `[su: …]` tag also in Romanian, Bulgarian, Georgian and Chinese, with the Chinese full-width colon `：`. A bare prompt without a tag does not say which program asks, so it keeps the shorter list: for Chinese util-linux `su` (`密码： `) add a custom pattern. Add your own if the remote
system uses a non-standard one, and **anchor it** — see the security note below.

The patterns field is one regex per line rather than a comma-separated list because a
regex may legitimately contain a comma (`\w{1,3}`), and splitting on it would cut such
a pattern in half.

**Security notes:**

- The password is never stored a second time. The generated rules answer with the
  `${password}` placeholder, so the credential is read from the same vault/keyring
  path as the login password, resolved only because a rule asks for it, and scrubbed
  from memory when the session ends.
- **The built-in patterns are anchored to the whole line, and that is load-bearing.**
  An unanchored `Password:` also matches OpenSSH's own `user@host's password:` — and
  behind a jump host that prompt can belong to the *bastion*, so an unanchored pattern
  is a route for handing one host's credential to another. A custom pattern gives up
  that protection: anchor it with `^` and `$`.
- Only the **active prompt line** is answered — the last line with anything on it.
  A sudo prompt that is still visible further up the screen cannot re-trigger
  injection, which is what makes it safe for these rules to fire more than once per
  session.
- What remains: a program on the remote host can print something that looks like a
  sudo prompt and be answered. Prefer `sudoers` `NOPASSWD` for trusted commands, and
  enable this only on hosts you trust.

**A sudo password that differs from the login password** is not a field here. Store it
as a connection-local secret variable and reference it from a hand-written Expect rule
in the **Automation** tab (`${my_sudo_password}`) — that route already stores, resolves
and scrubs a second secret.

**CLI:**

```bash
# Enable, with the built-in patterns
rustconn-cli update "server" --elevated-enabled

# Custom patterns (repeat the flag) and a longer delay for network gear
rustconn-cli update "switch" --elevated-enabled \
    --elevated-prompt '^Enable [Pp]assword:\s*$' --elevated-delay 500

# Turn it off, keeping the patterns and delay
rustconn-cli update "server" --elevated-enabled false
```

#### Multipath TCP (MPTCP)

Multipath TCP allows a single TCP connection to use multiple network paths simultaneously. This enables:

- **Seamless mobility** — switch between Wi-Fi and Ethernet (or dock/undock a laptop) without dropping the SSH session
- **Bandwidth aggregation** — combine multiple network interfaces for higher throughput

**System requirements:**

| Component | Minimum version |
|-----------|----------------|
| Linux kernel | 5.6+ with `CONFIG_MPTCP=y` (most modern distros ship with MPTCP enabled) |
| mptcpize (for SSH) | Part of `mptcpd` package (Fedora: `mptcpd`, Debian/Ubuntu: `mptcpize`, Arch: `mptcpd`) |
| Server | Must also support MPTCP (Linux 5.6+) |

**How to check availability:**

```bash
# Check if your kernel supports MPTCP
cat /proc/sys/net/mptcp/enabled
# "1" = available, "0" = disabled, file missing = not supported

# Enable MPTCP if disabled (requires root)
sudo sysctl net.mptcp.enabled=1
```

The connection dialog shows whether MPTCP is available in the toggle subtitle. If it reads "Not available: kernel MPTCP is disabled", enable it via the sysctl above or check that your kernel is compiled with `CONFIG_MPTCP=y`.

**Setup:**

1. Edit a connection (SSH, RDP, or VNC) → **Protocol** tab
2. In the **Session** (SSH) or **Features** (RDP/VNC) group, enable **Multipath TCP**
3. Save and connect

**Behavior:**

- **SSH**: Wraps the SSH command with `mptcpize run`, which forces all TCP sockets created by the process to use MPTCP. If the server does not support MPTCP, the connection falls back to regular TCP transparently — no error, no user action needed. If `mptcpize` is not installed, the SSH command runs without MPTCP wrapping (a warning is shown in the connection dialog).
- **RDP/VNC (embedded mode)**: Creates an MPTCP socket directly via `socket2`. Falls back to a regular TCP socket if the kernel does not support the MPTCP protocol number. External viewers (FreeRDP, TigerVNC) handle their own sockets and ignore this setting.

**CLI:**

```bash
# Create an SSH connection with MPTCP enabled
rustconn-cli add --name "server" --host example.com --protocol ssh --mptcp

# Enable MPTCP on an existing connection
rustconn-cli update "server" --mptcp

# Disable MPTCP on an existing connection
rustconn-cli update "server" --mptcp false
```

**Status indicator:**

When MPTCP is enabled on an embedded RDP or VNC session, the toolbar status label shows "MPTCP" alongside other connection info (e.g., "RTT: 12 ms | GFX + H.264 | MPTCP" for RDP). This confirms the feature is active for the current session.

**SSH config import/export:**

- The MPTCP setting is stored only in RustConn's own connection file (`connections.toml`). There is no standard `ssh_config` directive for MPTCP, so it is neither imported from nor exported to `~/.ssh/config`.

**Known limitations:**

- MPTCP is negotiated during the TCP handshake — both client **and** server must support it. If either side does not, the connection uses regular TCP (no error).
- `mptcpize` must be installed for SSH MPTCP to work. Install via your distribution's package manager (package name is typically `mptcpd` or `mptcpize`).
- MPTCP does not help if both interfaces route through the same path (e.g., two Wi-Fi adapters on the same access point).
- The connection dialog cannot verify whether the remote server supports MPTCP — only local kernel availability is checked.

### RDP

#### Performance Mode

The **Performance Mode** dropdown in the RDP protocol tab trades image quality
for responsiveness, and it applies to both the embedded and the external client:

- **Quality** — every visual effect on (desktop wallpaper, themes, full-window
  drag, menu animations), lossless image compression. Best on a fast LAN.
- **Balanced** (default) — wallpaper and themes kept, full-window drag and menu
  animations off, adaptive compression. A sensible middle ground.
- **Speed** — all visual effects off (no wallpaper, themes, full-window drag or
  menu animations), maximum compression. Best over a slow or high-latency link.

On the external FreeRDP client these map to its experience flags
(`-wallpaper`, `-themes`, `+window-drag`, `+menu-anims`); on the embedded client
they map to the equivalent RDP performance flags. The remote server still has the
final say — a group policy such as *Enforce Removal of Remote Desktop Wallpaper*
can override what the client asks for.

#### Session Toolbar

Embedded RDP and VNC sessions share one floating toolbar of icon buttons. It sits on the same side of the edge as its arrow indicator: at the top centre by default, clear of the minimise, maximise and close buttons in the remote window's top corners. **Settings ▸ Interface ▸ Session toolbar position** moves the indicator and the toolbar together (see [Settings](#settings)). From left to right:

- **Copy** (remote clipboard to local) — insensitive until the remote side has sent clipboard data; its tooltip says so while it waits
- **Paste** (local clipboard to remote)
- **Save Files** — RDP only, shown while files from the remote clipboard are waiting (see below)
- **Fit Resolution to Window** — RDP only
- **View Only** (eye icon) — a toggle; the button looks pressed while View Only is on
- **More actions** (⋮) — **Send Ctrl+Alt+Del**; for RDP also **Type Clipboard** and **Type Text…** under an **Autotype** heading, **Scripts ▸** and **Windows Admin Tools ▸**

Every button has a tooltip and a screen-reader label. The toolbar auto-hides to keep the full remote desktop visible:

- **Reveal** — hover or click the small arrow indicator (▼) at the top center of the remote desktop view
- **Hide** — the toolbar hides automatically after 2 seconds of inactivity (pointer and keyboard focus have left)
- **Keyboard access** — Tab into the arrow indicator, then press Enter to show the toolbar; focus moves into the toolbar actions
- **Touch** — tap the arrow indicator to toggle the toolbar

The toolbar is fully transparent and pass-through when hidden — it does not block interaction with the remote desktop or window controls. While shown, it is only as wide as its buttons, so a click beside them reaches the remote desktop. It is never wider than the session: in narrow panels (split view or small windows) the buttons move into the top of the **More actions** menu, Fit Resolution first, then Save Files, Paste and Copy, as the toolbar runs out of room. View Only, Actual Size and More actions always stay on the toolbar.

**Connecting card** — until the first frame arrives (for an embedded Web page, until it is committed), an embedded RDP, VNC or Web session shows a spinner and "Connecting to …" with the target, after a 150 ms delay so a fast connection never flashes it. It disappears with the first frame, on a failure (the Reconnect banner and error dialogs follow as before) or when the session moves to an external window, and it never takes keyboard or mouse input. Terminal sessions (SSH, Telnet, Kubernetes, Zero Trust, Mosh, WinRM, Quick Connect, Midnight Commander) show it from the moment the tab opens, right before the client starts, until the client prints its first text, so a password or host-key prompt is never hidden; the first key you type into a session that stays silent also ends it. A wait that comes before the connection starts, such as a vault lookup or a password dialog, happens before the tab exists and is not covered. Reconnect shows it again. A local shell and a serial console have none.

**Actual Size** — a toggle on the RDP and VNC toolbar (and the Web toolbar) that shows the remote screen at 1:1, one remote pixel per logical pixel (per device pixel with Display Scale set to Native), instead of scaling it to fit the window. A frame larger than the viewer is reached with the scrollbars beside it, with a finger drag on a touch screen (a tap clicks), and in VNC with the mouse wheel; the wheel still goes to the RDP session. While it is pressed the window does not set the remote desktop's size, and **Fit Resolution to Window** is off. Releasing it returns to Fit and asks the server for the window's size again. The choice belongs to the open session and is never saved in the connection.

**View Only** — a **View Only** toggle on the toolbar (and the equivalent embedded VNC toolbar) switches your own input off for the running session so you can observe without touching it. While on, it blocks the keyboard, mouse and wheel, Paste and Ctrl+Alt+Del, RDP Autotype / Quick Actions / Scripts, the outbound clipboard and file drag-and-drop, and pauses the mouse jiggler; Paste and those menu items turn insensitive to show the state (the Paste tooltip says it is unavailable while View Only is on), and held keys and mouse buttons are released as it turns on. Inbound clipboard sync still flows in, so the session keeps mirroring the remote. The toggle is per session — a VNC connection's **View-Only Mode** switch sets the starting mode — and is never written back to the connection. For RDP, the connection's **View Only** switch (Features) sets the starting mode, and a reconnect of the open tab keeps the mode you last chose; it applies to the embedded RDP client only, not to an external `xfreerdp` session.

**Turning the toolbar off completely:** switch off **Session Toolbar** in the connection dialog's Features section. The toolbar and its arrow indicator are then absent for that connection — there is nothing left to reveal and nothing to hit by accident, which matters when the window behind the session has controls of its own near the top edge. In a split pane the panel's own corner buttons are suppressed for that session too (see [Split View](#split-view)).

Know what goes with it. **Ctrl+Alt+Del has no keyboard route of its own**, and neither do Fit Resolution, Autotype, Scripts, Quick Actions or Save Files — all of those live only on the toolbar and its **More actions** menu. Copy and Paste survive, because Ctrl+C / Ctrl+V reach the remote session directly, as does clipboard sync. Leave the toolbar on if you ever need to unlock a Windows login screen from inside the session.

The setting is per connection and defaults to on, so existing connections are unaffected. Quick Connect, which has no saved profile, always keeps the toolbar. It can also be set from the CLI for VNC and Web connections (`--vnc-toolbar false`, `--web-toolbar false`); the RDP toolbar has no CLI flag, so use the connection editor for it.

#### Mouse Jiggler

Keeps the remote RDP session awake and prevents the remote desktop from locking by sending periodic input.

- Configure in Connection Dialog → RDP → Features: enable **Mouse Jiggler** and set the interval (10–600 seconds, default 60)
- Auto-starts when the RDP session connects, auto-stops on disconnect
- Each tick sends a small mouse movement (keeps the session from idle-disconnecting) **and** a no-op Scroll Lock keystroke. The keystroke is required because Windows does not reset its workstation lock / screensaver timer on RDP-injected mouse motion alone
- **Embedded (IronRDP) mode only.** The External FreeRDP client runs as a separate process with no input channel from RustConn, so the jiggler cannot drive it — switch to Embedded mode if you need this feature

#### File Transfer

RustConn provides two methods for transferring files to and from RDP sessions:

**Shared Folders (Drive Redirection):**

Map local directories into the remote session. Files appear as network drives (`\\tsclient\<share_name>`) inside the remote desktop.

1. Open Connection Dialog → RDP → Shared Folders
2. Add a local directory and give it a share name
3. Connect — the folder is accessible in Windows Explorer under "This PC → Network Locations"

Works with both IronRDP embedded and FreeRDP external modes. In the embedded client,
Windows Explorer refreshes a shared folder by itself when a file in it changes on this
computer: the change is reported to the server within about a second.

> **Known issue — share names in the embedded client.** Windows currently shows an
> embedded-client share under the first letter of its name only (`Downloads` becomes
> `\\tsclient\D`), and refuses a share whose name contains non-ASCII characters
> (Cyrillic, for example); RustConn then shows a "The server refused the shared folder"
> notice and the session continues without it. The cause is in the IronRDP version
> RustConn uses; the fix is being made upstream and arrives with a later IronRDP
> release. Until then, use Client Mode
> **External** (FreeRDP) for a connection whose share name matters; it shows the full
> name, Cyrillic included.

**Clipboard File Transfer (IronRDP embedded mode only):**

When the remote Windows user copies files to the clipboard (Ctrl+C in Explorer), RustConn detects the file list and shows a **"Save N Files"** button in the RDP toolbar.

1. On the remote desktop, select files and press Ctrl+C
2. The "Save N Files" button appears in the RustConn toolbar
3. Click it and choose a local folder — files are downloaded from the remote clipboard

This uses the RDP clipboard channel (`CF_HDROP` / `FILEDESCRIPTORW` format) and works without shared folders. Progress is tracked per-file. Only available in embedded mode (IronRDP), not with FreeRDP external. Files copied in the session stay available to save even if you switch to another window and come back before clicking Save: RustConn locks the remote file clipboard for the duration, so the server keeps the data instead of dropping it when its clipboard next changes.

#### External Window Sizing

*New in 0.20.9.* When an RDP session opens in a separate FreeRDP window, its size comes from **External Window** in the connection dialog's Display group:

| External Window | Behaviour |
|-----------------|-----------|
| **Fit to screen** *(default)* | A decorated window covering the monitor (`/size:100%`). |
| **Fullscreen** | Takes over the monitor completely (`/f`). |
| **Custom resolution** | Uses the **Resolution** row below it (`/w:` + `/h:`). That row is only shown for this mode. |
| **All monitors** | Spans every connected monitor (`/multimon`). |

The setting is shown for both client modes, not only External, because an embedded session hands over to the external client whenever the built-in IronRDP client cannot serve the server — a legacy security layer, RemoteApp, remote audio playback, or a failed connection. In that case this is the only setting that decides how large the window opens.

GNOME Remote Desktop's **Remote Login** mode (GNOME 46+) works in the embedded client. The server accepts the connection on port 3389 and then redirects it twice, first to the login screen and, once you have logged in, to your own session, each time with one-time credentials presented through RDSTLS. The embedded client follows both redirections in the same tab; each shows as a brief reconnect. The one-time password is only sent to a server that presents the certificate the redirecting server reported, even when certificate checking is off.

Before 0.20.9 there was no such setting. A separate window was sized from a fixed resolution that the editor collected in a hidden row and defaulted to 1920×1080, so on a 4K display the client opened at roughly a quarter of the screen. **A connection that genuinely needs a fixed resolution has to select *Custom resolution* once** — a stored 1920×1080 cannot be told apart from that old default, so it is not assumed.

From the CLI: `--rdp-display-mode fit|fullscreen|custom|multimon` and `--rdp-resolution WIDTHxHEIGHT`.

#### Choosing Which Monitors an External RDP Window Uses

*New in 0.25.0.* The **Monitors** row under **External Window** takes FreeRDP monitor numbers, comma-separated. Its subtitle lists the screens GTK reports on this machine, numbered from 0, for example `0: DP-1 (DELL U2723QE), 1: HDMI-A-1 (LG)`.

| Monitors | Window mode | Command line |
|----------|-------------|--------------|
| empty *(default)* | any | nothing added: FreeRDP uses the current monitor |
| empty | **All monitors** | `/multimon` |
| `1` | **Fullscreen** | `/f /monitors:1` |
| `1` | **Fit to screen** / **Custom** | `/monitors:1 /multimon` |
| `0,2` | any but **All monitors** | `/monitors:0,2 /multimon` |
| `0,2` | **All monitors** | `/monitors:0,2 /multimon` (once) |

A list wins over **All monitors**. FreeRDP honours `/monitors:` only in fullscreen or multi-monitor mode, so with **Fit to screen** or **Custom resolution** RustConn adds `/multimon`. The numbers are FreeRDP's, as printed by `xfreerdp /list:monitor`; on most desktops they follow the GTK order shown in the row, but if the wrong screen opens, check that list and correct the numbers. Connections saved before 0.25.0 have no list and behave as before.

The setting is read only by the external FreeRDP client. The embedded viewer is a single widget, and GTK 4 on Wayland cannot place a window across several screens by coordinates, so it cannot span monitors. To put an embedded session fullscreen on one screen, right-click its tab and use **Move to New Window on…**.

#### Resizing on Legacy Servers — Dynamic Resolution and Smart Sizing

*New in 0.22.5.* Two Display-group switches control how an **external** FreeRDP
session reacts to the window being resized. They do nothing for the embedded
IronRDP viewer, which renegotiates its size over the Display Control Channel on
every resize.

- **Dynamic resolution** *(on by default)* asks the server to change the desktop
  resolution to match the window (`/dynamic-resolution`). This needs MS-RDPEDISP,
  which modern Windows supports but a legacy server (e.g. Windows 2008 R2) does
  not. On such a server the session stays at its fixed resolution and, on a HiDPI
  display, ends up small and hard to read.
- **Smart sizing** *(off by default)* scales the remote framebuffer to fit the
  window (`/smart-sizing`) instead of changing the server's resolution, so a
  fixed-resolution session from a legacy server can be resized. The two are
  mutually exclusive in FreeRDP; when both are on, smart sizing wins, dynamic
  resolution is not sent, and the Dynamic resolution switch is greyed out.

For a legacy server that opens too small on a HiDPI display, turn Smart sizing
on. From the CLI: `--rdp-no-dynamic-resolution` and `--rdp-smart-sizing` on
`add`; `--rdp-dynamic-resolution BOOL` and `--rdp-smart-sizing BOOL` on `update`.

A `/smart-sizing` (or `/smart-sizing:WIDTHxHEIGHT`) typed into **Custom
arguments** counts as well: RustConn then leaves `/dynamic-resolution` out
instead of sending the pair FreeRDP refuses, and drops a custom
`/dynamic-resolution` while smart sizing is on. *Changed in 0.22.7* — until then
a custom `/smart-sizing` made the client exit with `Command line parsing failed`.

"Reconnect on Resize" in the same group belongs to the embedded client (see
[Dynamic Resolution on Resize](#dynamic-resolution-on-resize)); an external
FreeRDP session ignores it.

#### Choosing the FreeRDP Client

*New in 0.22.5.* By default RustConn auto-detects the external FreeRDP client,
preferring the actively maintained SDL3 client (`sdl-freerdp3`) over the
deprecated `wlfreerdp` variant that FreeRDP upstream no longer develops. The
**FreeRDP client** row in the Display group lets a connection pin a specific
client instead: **Automatic** keeps auto-detection, and the list below it shows
every FreeRDP client installed on the system (`sdl-freerdp3`, `xfreerdp3`,
`wlfreerdp3`, and so on).

A pinned client that is later uninstalled falls back to auto-detection with a
warning in the log rather than failing the connection. A RemoteApp (RAIL) session
always uses an X11 client regardless of this setting, because the `wl*`/`sdl*`
clients cannot host individual application windows. From the CLI:
`--rdp-freerdp-client NAME` (pass an empty string on `update` to clear it).

*Changed in 0.22.13.* Only FreeRDP 3 clients are used. RustConn passes FreeRDP
its command line through an `/args-from:` file, which FreeRDP 2 rejects, and on
Debian and Ubuntu FreeRDP 2 installs under the same names (`xfreerdp`,
`wlfreerdp`) that FreeRDP 3 uses elsewhere — so each client's version is checked
before it is launched. A FreeRDP 2 client is left out of the list, a connection
pinned to one falls back to auto-detection, and the embedded `wlfreerdp` mode
needs `wlfreerdp3` or a `wlfreerdp` that is FreeRDP 3. When only FreeRDP 2 is
installed, RustConn says which version it found and asks for FreeRDP 3
(issue #351).

#### Server Certificate Changes

RDP servers almost always present a self-signed certificate. Like SSH's
`known_hosts`, RustConn trusts it on first use and remembers its fingerprint; on
later connections a certificate that no longer matches the stored one is treated
as something to confirm, not to accept silently. This happens legitimately when a
server is rebuilt or its RDP certificate is regenerated — and it is also what a
man-in-the-middle would look like, which is why it asks.

When the certificate has changed, RustConn shows a **Certificate changed** dialog
naming the new fingerprint and the previously trusted one. Accepting it forgets the
old certificate and reconnects, so the new one becomes the trusted certificate for
future connections; cancelling leaves the session unstarted and the stored
certificate untouched. The dialog appears for both RDP clients: the external
FreeRDP client — whether a connection opens directly in an external FreeRDP window
or an embedded session hands over to FreeRDP (a legacy security layer, RemoteApp,
or a failed IronRDP attempt), with both the console (`xfreerdp3`) and SDL
(`sdl-freerdp3`) variants — and the built-in embedded IronRDP client. Each client
keeps its own fingerprint store (FreeRDP its `known_hosts2`, IronRDP a
`known_hosts`-style file in RustConn's config directory), and accepting a changed
certificate clears both, so whichever client the reconnect uses records the new
one.

To skip the check entirely for a connection — accepting any certificate without
asking — enable **Ignore Certificate** in the connection dialog. That is
appropriate for a lab or a host you re-image often, but it removes the only signal
that the server you reached is the one you reached last time, so prefer accepting
the change through the dialog on hosts that matter.

#### HiDPI Support

On HiDPI/4K displays the embedded RDP/VNC session's remote resolution is governed by the **Display Scale** setting in the connection dialog:

| Display Scale | Behaviour |
|---------------|-----------|
| **Auto (system)** *(default)* | Requests the widget's *logical* resolution and upscales the framebuffer locally. Uses the least bandwidth; the remote UI is comfortably sized. Best over slow links. |
| **Native (full HiDPI)** | Follows the display's live scale factor, so a 2× screen requests a full-resolution ("retina") remote desktop for a crisp image. Adapts automatically if the window moves to a monitor with a different scale. Uses more bandwidth. |
| **125% – 400%** | Requests a fixed multiple of the logical resolution — a sharper image at a scale you pick by hand, regardless of the monitor. |

For embedded RDP, the chosen scale is also sent to the Windows server as its desktop DPI (MS-RDPEDISP), so remote UI elements render at the correct logical size, and it is re-applied on every dynamic resize.

*Changed in 0.20.9:* the external FreeRDP client receives the same scale, as `/scale-desktop:` with a matching `/scale-device:`. It used to be embedded-only, and the row was hidden whenever the client mode was External — so a session in a separate window on a 4K display had no way to ask for legible text. The row is now shown for both client modes.

When the available area is smaller than the minimum remote desktop resolution (640×480) — for example a very small split panel or a narrow window — the embedded viewer requests an aspect-matched resolution scaled up to that minimum, raises the remote scale so content stays legible, and locally downscales the frame to fully fill the area. The result is that a small or oddly-shaped area is filled without letterboxing rather than clipping the remote view.

#### FIDO2 Passkey Redirection

Enables FIDO2/WebAuthn passkey redirection from local hardware security keys (YubiKey, SoloKey, Titan) to the remote Windows session. When a Windows application or browser requests a passkey authentication, the prompt is forwarded to your local FIDO2 device.

**Requirements:**

- Windows 11 22H2 or later (the remote side)
- FreeRDP 3.0+ (external client mode)
- A FIDO2-compatible security key connected locally

**To enable:** Connection Dialog → RDP → Features → **FIDO2 Passkey Redirection**

This adds the FreeRDP `/fido` flag to the session launch. The embedded IronRDP client does not currently support FIDO2 redirection — use External client mode for this feature.

**CLI:** not exposed. `.rdp` import and export carry it as `redirectwebauthn`.

#### Microphone and Smart Cards

The counterparts of Remote Desktop Connection's *Recording* and *Smart cards* settings
(Connection Dialog → RDP → Features):

- **Microphone** sends the local default input device to the remote session
  (`.rdp` `audiocapturemode`). The embedded client carries it over the MS-RDPEAI
  audio-input channel, capturing 16-bit PCM in the format the server asks for —
  PipeWire or PulseAudio convert from what the device delivers. A session in the
  external client gets FreeRDP's `/microphone`.
- **Smart Cards** makes local smart card readers available in the remote session
  (FreeRDP `/smartcard`, `.rdp` `redirectsmartcards`). Like FIDO2 it applies only when
  the session runs in FreeRDP and does not force it: Remote Desktop Connection writes
  `redirectsmartcards:i:1` into every `.rdp` file it saves, and forcing FreeRDP would
  move every imported Windows profile out of the embedded viewer. It needs a FreeRDP
  built with PC/SC and a running `pcscd`; the FreeRDP bundled in the Flatpak is built
  without PC/SC.

#### Graphics Pipeline and Image Quality

In **Automatic** graphics mode the embedded client announces the RDP graphics
pipeline (MS-RDPEGFX) to the server and decodes whatever it sends: H.264 in AVC444
or AVC420 when OpenH264 is available, and ClearCodec, Planar and RFX Progressive
always. AVC444 keeps full colour detail around text, which is what makes the picture
as sharp as Remote Desktop Connection's; the status label then reads
**GFX + AVC444**. Without OpenH264 the server picks one of the other codecs, so the
pipeline still works.

A Windows host only opens the pipeline when the client announces it in its first
capabilities. Before RustConn moved to IronRDP's October 2026 releases it could not,
and such a host kept the session on plain bitmap updates — either soft (RemoteFX) or
heavy (lossless, the **Quality** performance mode). **Legacy** and **RemoteFX**
graphics modes still skip the pipeline on purpose, for servers that misbehave with it.

#### Automatic Reconnection

Like Remote Desktop Connection, an embedded session whose network connection drops —
Wi-Fi roaming, a VPN reconnecting, a laptop waking from sleep — reconnects by itself.
The banner at the bottom of the session shows the attempt, up to 20 of them, waiting
1, 2, 4 and 8 seconds and then 10 seconds between attempts. Windows hands the
reconnected client the same session, so open programs are where you left them.
Clicking **Reconnect** in the banner tries at once and stops the automatic attempts.

A session the server ends — you sign out, an administrator disconnects you, or another
client takes the session over — is not reconnected, and neither is one whose sign-in is
refused on the way back. Turn **Reconnect Automatically** off (Connection Dialog →
RDP → Features) to get the banner straight away instead. The setting applies to the
embedded client; `.rdp` import and export carry it as `autoreconnection enabled`.

#### Windows Key Combinations

Remote Desktop Connection's *Apply Windows key combinations*, per connection
(Connection Dialog → RDP → Features). It decides where shortcuts such as Alt+Tab and
Super go while the embedded session has keyboard focus:

| Value | Shortcuts go to |
|-------|-----------------|
| **Follow the app setting** *(default)* | the remote session when **Auto-capture shortcuts in remote desktop** is on in Settings → Interface, this computer otherwise |
| **On this computer** | this computer, always |
| **On the remote computer** | the remote session |
| **Only in full screen** | the remote session while the window is full screen, this computer otherwise — Remote Desktop Connection's default |

Keyboard passthrough (Ctrl+Shift+Backspace) still sends every shortcut to the session
whatever is chosen here. `.rdp` import and export carry the choice as `keyboardhook`;
a file from Remote Desktop Connection usually says *Only in full screen*.

#### Connection Broker (Load Balance Info)

An `.rdp` file published by RD Web Access for a session collection carries a
`loadbalanceinfo` line, such as `tsv://MS Terminal Services Plugin.1.Sessions`, which
tells the RD Connection Broker where to place the session. Paste it into
**Load Balance Info** (Connection Dialog → RDP → Connection), or import the file. The
embedded client sends it as the routing token of the first connection and follows the
broker's redirection to the session host — through the same RD Gateway, if one is set
— with the session ID and token the broker hands back; FreeRDP gets it as
`/load-balance-info:`. A broker that moves a running session reconnects it the same
way. The session host is a new server to RustConn, so its certificate is trusted on
first use like any other.

#### Kerberos Authentication (Protected Users)

Accounts in the Active Directory **Protected Users** group may not sign in with NTLM, so
the embedded client's default NLA is refused for them with an account-restriction error.
Turn on **Kerberos Authentication** (Connection Dialog → RDP → Features) to sign in with
Kerberos instead. It applies to the embedded IronRDP client only.

What it needs:

- **The password saved for the connection.** The client requests its own Kerberos
  tickets with it; a ticket obtained with `kinit` is not used, and none is needed.
- **Host set to the server's DNS name** as the domain knows it, such as
  `rdp1.example.com`. The service principal is `TERMSRV/<host>`, so an IP address,
  `localhost` or the local end of an SSH jump-host tunnel cannot work; RustConn warns
  about these before connecting.
- **Domain set to the DNS domain**, such as `EXAMPLE.COM`, not the short NetBIOS name.
  A user name of the form `user@example.com` works as well.
- A clock within five minutes of the domain's.

**Where the KDC comes from.** The optional **KDC Address** row under the switch takes a
domain controller name or IP address (`dc1.example.com`, `dc1.example.com:88`,
`[2001:db8::1]:88`), a `tcp://` or `udp://` address, or an `https://` KDC proxy URL
(MS-KKDCP, such as `https://gateway.example.com/KdcProxy`) for networks where port 88 is
not reachable. When the row is empty, the KDC is taken from, in this order:

1. the `SSPI_KDC_URL_<REALM>` environment variable, then `SSPI_KDC_URL` — for example
   `SSPI_KDC_URL=tcp://dc1.example.com:88`;
2. the realm's `kdc` entry under `[realms]` in `/etc/krb5.conf`;
3. the realm's own DNS name, `tcp://example.com:88`, which in Active Directory resolves
   to the domain controllers.

DNS SRV records are not looked up on Linux. A domain ending in `.local` often does not
resolve through the system resolver, because `.local` is reserved for mDNS; enter a
domain controller's address as the KDC Address for such a domain.

There is no fallback to NTLM once Kerberos is on. A KDC that cannot be found or reached
ends the sign-in with a message naming the problem — a Protected Users account would be
refused over NTLM anyway.

If the embedded client fails the CredSSP step with `invalid MIC token sequence number`,
RustConn hands the session once to external FreeRDP 3 with the security layer pinned to
NLA (`/sec:nla`), and shows the usual "Using external RDP client" notice. The KDC is then
taken from the system krb5 configuration, so `kinit user@REALM` must work in the same
shell. The plain-TLS retry (`/sec:tls`) is not used for this error, because a server that
requires NLA refuses it with `HYBRID_REQUIRED_BY_SERVER`.

#### Dynamic Resolution on Resize

When you resize the RustConn window, the embedded RDP session automatically adjusts its resolution to match the new window size. This works in two ways depending on server capabilities:

1. **Display Control Channel (MS-RDPEDISP)** — modern Windows 10/11 desktops and properly configured Windows Server with Remote Desktop Session Host support seamless in-place resolution changes without disconnecting. The session continues uninterrupted.

2. **Automatic reconnect fallback** — if the server does not support the Display Control Channel (common on Windows Server 2008/2012/2016 without the RDSH role, or older RDP configurations), RustConn automatically performs a brief reconnect with the new resolution. This avoids distorted scaling where the remote desktop is stretched or squished to fit the new window size.

**"Reconnect on Resize" option** (Connection Dialog → Protocol → Features; embedded client only — for an external FreeRDP session use Dynamic resolution and Smart sizing, see [Resizing on Legacy Servers](#resizing-on-legacy-servers--dynamic-resolution-and-smart-sizing)):

| Setting | Behavior |
|---------|----------|
| Unchecked (default) | Tries dynamic resize first; if server doesn't support it, falls back to reconnect automatically |
| Checked | Always reconnects immediately on resize without attempting dynamic resize; useful when you know the server doesn't support Display Control and want to skip the 500ms detection delay |

**Tip:** For Windows Server connections where you notice a brief reconnect on every resize, enable "Reconnect on Resize" to make the transition slightly faster by skipping the Display Control probe.

**Server OS and resizing** (Connection Dialog → Protocol → Features → Server OS):

| Server OS | Resize behavior |
|-----------|-----------------|
| Auto (default) | Sends the new layout over the Display Control Channel and waits up to 3 seconds for the server to apply it. If the desktop size has not changed by then (xrdp accepts the layout but keeps the old size), RustConn reconnects at the new size, and every later resize of that session reconnects straight away. |
| Windows | Always uses the Display Control Channel and never falls back to a reconnect on a slow answer. |
| Linux | Always reconnects to resize. |

A slow Windows server on **Auto** that takes longer than 3 seconds to apply a layout is switched to reconnect-on-resize too, and stays switched until you close the tab: once the switch is made no layout is sent, so RustConn cannot see that the server applies them after all. Set **Server OS** to **Windows** for such a server to keep the seamless resize.

#### Clipboard

The embedded IronRDP client provides clipboard sync via the CLIPRDR channel. Text copied on the remote desktop is made available locally (Ctrl+V), and local clipboard changes are announced to the server. The Copy/Paste toolbar buttons remain available as manual fallback.

**Clipboard direction.** The RDP connection editor's **Clipboard Sharing** option is a direction selector (Features group), not a plain on/off switch. It replaces the earlier single switch so you can limit which way the clipboard flows without hand-writing a FreeRDP argument. The choices are:

| Option | Meaning |
|--------|---------|
| **Off** | No clipboard channel at all — nothing is shared either way |
| **Remote to local only** | Paste from the remote session into your local clipboard, but the local clipboard is never pushed to the remote |
| **Local to remote only** | Push your local clipboard to the remote, but the remote clipboard is never pulled back |
| **Both directions** | Clipboard syncs both ways (the default, and the historical behaviour) |

The direction is honoured by both clients: for the external FreeRDP client it becomes the `/clipboard:direction-to:…` argument, and for the embedded IronRDP client it is enforced in-app. **Off** emits no clipboard argument and inserts no channel.

This replaces the old workaround of typing `/clipboard:direction-to:all` (or `…:local` / `…:remote`) into the Custom Arguments field to get one-way sync — that is no longer needed for direction, so remove it if you had added it.

Existing connections are unaffected: a connection saved with clipboard sharing *on* opens as **Both directions**, and one saved *off* opens as **Off**.

#### Autotype (Type as Keystrokes)

When server-side paste is blocked (GPO, Citrix policy, UAC dialogs, password fields that reject Ctrl+V), the Autotype feature sends text character-by-character as individual keystrokes using the RDP Unicode Keyboard Event PDU. This bypasses all clipboard restrictions and is keyboard-layout independent.

**Two input modes:**

- **Type Clipboard** — reads the local clipboard and types its contents into the remote session
- **Type Text…** — opens a dialog where you enter text (with optional password mode that hides input) and sends it as keystrokes; the text never touches the system clipboard, making it ideal for passwords

**Per-connection timing settings** (Connection Dialog → RDP → Features):

| Setting | Range | Default | Purpose |
|---------|-------|---------|---------|
| Autotype Delay | 5–200 ms | 20 ms | Pause between each character. Increase for Citrix gateways or slow connections that drop characters |
| Autotype Initial Delay | 0–5000 ms | 0 ms | Pause before typing starts. Gives time to focus the target input field |

**Technical details:**
- Uses `TS_UNICODE_KEYBOARD_EVENT` PDU — layout-independent (DE/US/FR mismatches don't matter)
- Iterates by Unicode grapheme clusters (composed characters like é, ñ are sent as single units)
- Only available in embedded IronRDP mode (external FreeRDP runs in a separate process)

#### Quick Actions

The embedded RDP toolbar's **More actions** menu includes a **Windows Admin Tools** submenu (Quick Actions) for launching common Windows administration tools on the remote desktop. Actions send scancode key sequences directly through the RDP session with a 30ms inter-key delay for reliability.

The menu is split into two sections separated by a divider:

**Quick Shortcuts:**

| Action | Shortcut Sent | Description |
|--------|---------------|-------------|
| Settings | Win+I | Opens Windows Settings |
| Task Manager | Ctrl+Shift+Esc | Opens Windows Task Manager |

**Admin Consoles (alphabetical):**

| Action | Shortcut Sent | Description |
|--------|---------------|-------------|
| Computer Management | Win+R → `compmgmt.msc` | Opens Computer Management (disks, services, users, event log) |
| Device Manager | Win+R → `devmgmt.msc` | Opens Device Manager |
| Disk Management | Win+R → `diskmgmt.msc` | Opens Disk Management console |
| Event Viewer | Win+R → `eventvwr.msc` | Opens Event Viewer |
| Registry Editor | Win+R → `regedit` | Opens Registry Editor |
| Resource Monitor | Win+R → `resmon` | Opens Resource Monitor (CPU, memory, disk, network) |
| Server Manager | Win+R → `servermanager` | Opens Windows Server Manager |
| Services | Win+R → `services.msc` | Opens Services console |

The Quick Actions are under **More actions ▸ Windows Admin Tools** on the RDP toolbar. All labels are translatable.

These tools are Windows-only: each one opens the Run dialog and types a Windows command, so against a Linux RDP server (GNOME Remote Desktop, KDE's KRdp, xrdp) they do nothing. Set **Server OS** to **Linux** in the connection's RDP settings (Features) to hide both the **Windows Admin Tools** and the **Scripts** (PowerShell/CMD) submenus for that connection; Copy, Paste, Ctrl+Alt+Del and Autotype stay, since they work on any server. **Auto** (the default) and **Windows** keep the tools shown, so existing Windows profiles are unchanged.

#### RDP Scripts

The **More actions ▸ Scripts** submenu of the RDP toolbar provides two sections:

**Shell Launchers:**

Open a shell on the remote Windows machine via Win+R. The user sees when the shell is ready (prompt appears) before running scripts.

| Launcher | Action |
|----------|--------|
| PowerShell | Win+R → `powershell` → Enter |
| PowerShell (Admin) | Win+R → elevated PowerShell via UAC |
| CMD | Win+R → `cmd` → Enter |
| CMD (Admin) | Win+R → elevated CMD via UAC |

**Scripts (User Snippets):**

Snippets with target "Windows" or "Any" (configured in the Snippet dialog → Target field) appear in the Scripts section. When clicked, the snippet command is sent via autotype (Unicode keyboard events) into the already-open shell, followed by Enter.

**How It Works:**
1. Click a Shell Launcher to open a shell on the remote machine
2. Wait for the shell prompt to appear (user controls timing)
3. Click a script from the Scripts section — it types the command and presses Enter

This approach eliminates timing issues: no clipboard delays, no shell startup guessing.

#### Snippet Target Platform

Snippets can be marked with a target execution platform:

| Target | Where visible | Use case |
|--------|---------------|----------|
| Terminal (SSH/Local) | Terminal context menu | Linux/Unix commands |
| Windows (RDP) | RDP Scripts dropdown | PowerShell/CMD commands |
| Any | Both contexts | Universal commands (e.g., `ping`) |

Configure the target in the Snippet dialog → **Target** field.

#### RemoteApp (RAIL)

Launch individual remote applications instead of a full desktop session. The remote application window appears on your local desktop as if it were a native window — no full desktop is rendered.

**Configure RemoteApp:**
1. Open Connection Dialog → RDP → **RemoteApp** section
2. Enter the **Program** path — either an alias (`||notepad`) or a full path (`C:\Program Files\app.exe`)
3. Optionally set **Arguments** (command-line arguments passed to the application)
4. Optionally set **Display Name** (shown in taskbar and window title)

**How It Works:**
- RemoteApp uses the RAIL (Remote Applications Integrated Locally) protocol extension
- RustConn automatically uses FreeRDP for RemoteApp sessions — IronRDP does not support RAIL
- Sign-in is restricted to NTLM by default (`/auth-pkg-list:ntlm`): it works for standalone servers and needs no Kerberos setup on this machine. With **Kerberos Authentication** on, the restriction is left out and FreeRDP negotiates Kerberos through the system krb5 configuration (a ticket from `kinit`) — required for an AD "Protected Users" account, which has NTLM disabled. *Changed in 0.22.13* (issue #351)
- FreeRDP 3's X11 client (`xfreerdp3`, or an `xfreerdp` that is FreeRDP 3) must be installed on the system; the Flatpak looks for it on the host, because its bundled FreeRDP has no X11 client
- The Arguments and Display Name fields appear only after entering a Program path

**Program Path Format:**

| Format | Example | Description |
|--------|---------|-------------|
| Alias | `\|\|notepad` | Published RemoteApp alias (configured on the RD server) |
| Full path | `C:\Program Files\app.exe` | Direct path to the executable on the remote server |

**Import from .rdp files:**

RemoteApp settings are automatically imported from `.rdp` files containing `remoteapplicationprogram`, `remoteapplicationcmdline`, and `remoteapplicationname` fields.

**Limitations:**
- Requires FreeRDP (not available with IronRDP embedded mode)
- The RDP server must have RemoteApp programs published or allow arbitrary program execution
- Not all RDP servers support RAIL (Windows Server with Remote Desktop Session Host role required)

#### Hide Local Cursor

The embedded RDP and VNC viewers support hiding the local OS cursor to eliminate the "double cursor" effect (local + remote cursor visible simultaneously). Toggle "Show Local Cursor" in the connection dialog's Features section. Enabled by default for backward compatibility. The SPICE page shows the same switch, but SPICE opens in the external `remote-viewer`, which ignores it.

#### External FreeRDP Keyboard Shortcuts (Right Shift hotkeys)

When you use **External** RDP mode, RustConn launches the FreeRDP SDL client (`sdl-freerdp3` / `sdl-freerdp`). That client has its own built-in shortcuts that use **Right Shift** as the modifier by default. These are handled entirely inside FreeRDP — RustConn does not intercept them:

| Shortcut | Action |
|----------|--------|
| Right Shift + Enter | Toggle fullscreen |
| Right Shift + R | Toggle window resizable |
| Right Shift + G | Toggle keyboard/mouse grab (release input back to the local system) |
| Right Shift + D | **Disconnect the session** |
| Right Shift + M | Minimize the window |

If you press **Right Shift + D** by accident the session closes immediately. The grab toggle is **Right Shift + G** (not "Win+Esc").

**Configuring or disabling the hotkeys**

FreeRDP reads its shortcut configuration from `$XDG_CONFIG_HOME/freerdp/sdl-freerdp.json`. Because the bundled FreeRDP runs **inside the RustConn sandbox**, the path is *not* the one used by the standalone `com.freerdp.FreeRDP` Flatpak. Use the location for your install type:

| Install | Config file path |
|---------|------------------|
| Flatpak | `~/.var/app/io.github.totoshko88.RustConn/config/freerdp/sdl-freerdp.json` |
| System / native | `~/.config/freerdp/sdl-freerdp.json` |

Note: `/etc/FreeRDP/sdl-freerdp.json` is read from *inside* the sandbox filesystem for the Flatpak build, so a file placed in the host's `/etc/FreeRDP/` is **not** visible to it — use the per-user path above.

Disable **all** hotkeys (the safest option if you only need a single release/grab key):

```json
{
  "SDL_KeyModMask": ["KMOD_NONE"]
}
```

Or keep the modifier but move just the disconnect action onto a key you will never press by accident, while leaving grab on Right Shift + G:

```json
{
  "SDL_KeyModMask": ["KMOD_RSHIFT"],
  "SDL_Disconnect": "SDL_SCANCODE_F24"
}
```

Recognised keys (with their defaults): `SDL_KeyModMask` (`KMOD_RSHIFT`), `SDL_Fullscreen` (`SDL_SCANCODE_RETURN`), `SDL_Resizeable` (`SDL_SCANCODE_R`), `SDL_Grab` (`SDL_SCANCODE_G`), `SDL_Disconnect` (`SDL_SCANCODE_D`), `SDL_Minimize` (`SDL_SCANCODE_M`). Modifier names come from [SDL_Keymod](https://wiki.libsdl.org/SDL3/SDL_Keymod) and key names from [SDL_Scancode](https://wiki.libsdl.org/SDL3/SDL_Scancode).

**Quick setup (Flatpak):**

```bash
mkdir -p ~/.var/app/io.github.totoshko88.RustConn/config/freerdp
cat > ~/.var/app/io.github.totoshko88.RustConn/config/freerdp/sdl-freerdp.json <<'EOF'
{
  "SDL_KeyModMask": ["KMOD_NONE"]
}
EOF
```

Create the `freerdp` directory first if it does not exist, make sure the JSON is valid (an invalid file is silently ignored), and reconnect — the file is read each time a FreeRDP process starts, so no RustConn restart is needed.

**Verify it is being read:** start RustConn with `RUST_LOG=debug` (Flatpak: `flatpak run io.github.totoshko88.RustConn` from a terminal with `RUST_LOG=debug` set) and connect. The captured FreeRDP `stderr` is forwarded to the log; pressing the modifier + a hotkey logs a line such as `<KMOD_RSHIFT>+<...> pressed`. If hotkeys are disabled, no such line appears.

### VNC

VNC connections support embedded (vnc-rs) or external (TigerVNC) client modes. Configure the external VNC viewer, encoding (Auto/Tight/ZRLE/Hextile/Raw/CopyRect), compression level, quality level, display scale override, view-only mode, scaling, and clipboard sharing in the VNC protocol tab.

An embedded VNC session carries the same floating toolbar as RDP — Copy, Paste, View Only and **More actions ▸ Send Ctrl+Alt+Del** behind an arrow indicator at the top centre — with the same **Session Toolbar** switch in the Features section to remove it entirely. See [Session Toolbar](#session-toolbar) under RDP for how the reveal works and what becomes unreachable when it is off.

#### Desktop Size

*New in 0.27.2.* The **Desktop Size** row in the Display group (embedded client only) sets what the embedded client asks the server's desktop to be:

- **Fit to window** (default, also for connections saved before 0.27.2): the desktop follows the viewer's size on connect and after every resize.
- **Fixed size**: the **Resolution** row (Width × Height, 320×240 up to 8192 per side and 3840×2160 in pixels; a portrait size is a width smaller than the height) is asked once on connect.
- **Server size**: the size is never asked, so the desktop keeps what the server gives it.

Resizing needs a server with the ExtendedDesktopSize extension (TigerVNC, Xvnc). Other servers are never asked and their desktop is scaled into the window. RustConn connects in shared mode, so on a shared session the other viewers see the new size too: choose **Server size** to leave a shared session or a console alone. From the CLI: `--vnc-desktop-size fit-window|fixed|server` and `--vnc-resolution WIDTHxHEIGHT`.

#### Choosing the VNC Viewer

*New in 0.22.5.* When a VNC session opens in an external viewer, RustConn
auto-detects one in order of preference: `vncviewer` (TigerVNC/TightVNC),
`tigervnc`, `gvncviewer`, `xvnc4viewer`, `vinagre`, `remmina`, `krdc`. The
**VNC viewer** row in the Display group lets a connection pin a specific viewer
instead: **Automatic** keeps auto-detection, and the list below it shows every
VNC viewer installed on the system. This matters because the viewers differ in
capability — TigerVNC's `vncviewer` accepts the encoding, quality, compression
and VeNCrypt options RustConn passes, while a lighter viewer ignores them.

A pinned viewer that is later uninstalled falls back to auto-detection with a
warning in the log rather than failing the connection. From the CLI:
`--vnc-viewer NAME` (pass an empty string on `update` to clear it).

### SPICE

SPICE connections support TLS encryption, CA certificate validation, USB redirection, clipboard sharing, image compression (Auto/Off/GLZ/LZ/QUIC), proxy URL, and shared folders. SPICE opens in an external viewer (remote-viewer / virt-viewer).

**Requirements:** `remote-viewer`, from the `virt-viewer` package (`sudo apt install virt-viewer`, `sudo dnf install virt-viewer`, `sudo pacman -S --needed virt-viewer`, `sudo zypper install virt-viewer`). Without it, connecting shows the [install dialog](#missing-client-programs). The Flatpak runs the viewer installed on the host, so install it there. The Snap cannot start a SPICE viewer (see [SNAP.md](SNAP.md)). On macOS there is no Homebrew package; [MACOS_BUILD.md](MACOS_BUILD.md) describes how to build `remote-viewer`.

> **Note — clipboard sharing, image compression and Show Local Cursor.** These
> settings are stored on the connection, but `remote-viewer` (Spice-GTK) exposes
> no command-line option for any of them: image compression is negotiated with
> the SPICE server, and clipboard copy-paste is controlled host-side (in the
> libvirt domain XML, `<clipboard copypaste='no'/>`) or by the guest agent. So
> with the external viewer these fields have no client-side effect — set
> clipboard policy on the host. The values stay in the connection, so they
> survive a save and an export.

**Password (fixed in 0.21.2):**

The connection's **Password Source** now reaches the viewer, so a SPICE session with a stored password connects without asking for it. Before 0.21.2 the password was resolved and then discarded at launch, and `remote-viewer` prompted every time whatever the Password Source was set to — changing it made no difference, which is what made the behaviour confusing rather than merely missing.

The secret is passed in a virt-viewer `.vv` connection file that only your account can read, never on the command line where other processes could see it. The file carries the flag that tells the viewer to delete it after reading.

Two cases still prompt in the viewer, by design: a connection with no stored password, and **Unix Socket Mode** below — the `.vv` format has no field for a socket path, and a local socket needs no password in practice.

**Unix Socket Mode:**

For local VMs managed by libvirt/QEMU, you can connect directly via a unix socket instead of host:port. Enable the "Unix Socket" toggle in the SPICE tab and provide the socket path (e.g. `/run/libvirt/qemu/vm-spice.sock`). The viewer uses `spice+unix://` URI. Jump host is not available in socket mode.

### MOSH Protocol

MOSH (Mobile Shell) provides a roaming, always-on terminal session that survives network changes, high latency, and intermittent connectivity. Unlike SSH, MOSH uses UDP for the session transport after an initial SSH handshake.

**Create a MOSH Connection:**
1. Press **Ctrl+N** → select **MOSH** protocol
2. Enter host and username
3. Configure MOSH-specific options in the **MOSH** tab:

| Parameter | Description | Default |
|-----------|-------------|---------|
| SSH Port | Port for the initial SSH handshake | 22 |
| Port Range | UDP port range for MOSH session (e.g., `60000:60010`) | System default |
| Predict Mode | Local echo prediction: Adaptive, Always, Never | Adaptive |
| Server Binary | Path to `mosh-server` on the remote host (optional) | Auto-detect |
| Backspace sends / Delete sends | What each key sends to the remote — see [Backspace and Delete Behavior](#backspace-and-delete-behavior) | Automatic |
| Custom Arguments | Additional arguments passed to `mosh` | — |

**Requirements:**
- `mosh` installed on the local machine (`sudo apt install mosh` / `sudo dnf install mosh` / `sudo pacman -S --needed mosh` / `sudo zypper install mosh`, or `brew install mosh` on macOS). Without it, connecting shows the [install dialog](#missing-client-programs)
- `mosh-server` installed on the remote host
- UDP ports open between client and server (default: 60000–61000)

The Flatpak and the Snap do not include `mosh`, and RustConn cannot use a `mosh` installed on the host from inside the sandbox, so MOSH connections need a native package.

**Predict Modes:**
- **Adaptive** (default) — enables local echo prediction when latency is detected
- **Always** — always show predicted text (useful on very slow links)
- **Never** — disable prediction entirely

### Telnet

Telnet connections run in an embedded VTE terminal tab using the external `telnet` client. Configure custom arguments, backspace key behavior, and delete key behavior in the Telnet protocol tab. For devices that log in at their own prompts, see [Automatic Login](#automatic-login-telnet--serial).

**Requirements:** the `telnet` client on this computer: `sudo apt install telnet`, `sudo dnf install telnet`, `sudo pacman -S --needed inetutils`, `sudo zypper install telnet`, or `brew install telnet` on macOS. Without it, connecting shows the [install dialog](#missing-client-programs) instead of opening a tab. The Flatpak and the Snap include a `telnet` client.

### Serial Console

Connect to serial devices (routers, switches, embedded boards) via `picocom`.

**Requirements:** `picocom` on this computer (`sudo apt install picocom`, `sudo dnf install picocom`, `sudo pacman -S --needed picocom`, `sudo zypper install picocom`, or `brew install picocom` on macOS); the Flatpak and the Snap include it. Without it, connecting shows the [install dialog](#missing-client-programs).

**Create a Serial Connection:**
1. Press **Ctrl+N** → select **Serial** protocol
2. Enter device path (e.g., `/dev/ttyUSB0`) or click **Detect Devices** to auto-scan `/dev/ttyUSB*`, `/dev/ttyACM*`, `/dev/ttyS*`
3. Configure baud rate (default: 115200), data bits, stop bits, parity, flow control
4. Click **Create**
5. Double-click to connect

**Serial Parameters:**

| Parameter | Options | Default |
|-----------|---------|---------|
| Baud Rate | 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600 | 115200 |
| Data Bits | 5, 6, 7, 8 | 8 |
| Stop Bits | 1, 2 | 1 |
| Parity | None, Odd, Even | None |
| Flow Control | None, Hardware (RTS/CTS), Software (XON/XOFF) | None |
| Backspace sends / Delete sends | Automatic, Backspace (^H), Delete (^?) — see [Backspace and Delete Behavior](#backspace-and-delete-behavior) | Automatic |

**Device Access (Linux):**
Serial devices require `dialout` group membership:
```bash
sudo usermod -aG dialout $USER
# Log out and back in for the change to take effect
```

**Flatpak:** Serial access works automatically (`--device=all` permission). `picocom` is bundled in the Flatpak package.

**Snap:** Connect the serial-port interface after installation:
```bash
sudo snap connect rustconn:serial-port
```
`picocom` is bundled in the Snap package.

### Kubernetes Shell

Connect to Kubernetes pods via `kubectl exec -it`. Two modes: exec into an existing pod, or launch a temporary busybox pod.

**Create a Kubernetes Connection:**
1. Press **Ctrl+N** → select **Kubernetes** protocol
2. Configure kubeconfig path (optional, defaults to `~/.kube/config`)
3. Set context, namespace, pod name, container (optional), and shell (default: `/bin/sh`). The Context field has a button beside it that lists the contexts in the kubeconfig above (or the default one) so you can pick instead of type; the current-context is marked. You can still type a context by hand, which is what to do for a kubeconfig RustConn cannot read.
4. Optionally enable **Busybox mode** to launch a temporary pod instead
5. Click **Create**
6. Double-click to connect

**Kubernetes Parameters:**

| Parameter | Description | Default |
|-----------|-------------|---------|
| Kubeconfig | Path to kubeconfig file | `~/.kube/config` |
| Context | Kubernetes context | Current context |
| Namespace | Target namespace | `default` |
| Pod | Pod name to exec into | Required (exec mode) |
| Container | Container name (multi-container pods) | Optional |
| Shell | Shell to use | `/bin/sh` |
| Busybox | Launch temporary busybox pod | Off |

**Requirements:** `kubectl` must be installed and configured. Without it, connecting shows the [install dialog](#missing-client-programs).

**Flatpak, Snap and native Linux:** kubectl is available as a downloadable component in the [Components](#flatpak-components) dialog (Menu → **Components**); on native Linux a `kubectl` from your system is used first.

### SFTP File Browser

Browse remote files on SSH connections via your system file manager or Midnight Commander.

SFTP is always available for SSH connections — no checkbox or flag needed. The "Open SFTP" option only appears in the sidebar context menu for SSH connections (not RDP, VNC, SPICE, or Serial).

**SSH Key Handling:**
Before opening SFTP, RustConn automatically runs `ssh-add` with your configured SSH key, unless the agent already holds it. This is required because neither file managers nor mc can pass identity files directly — the key must be in the SSH agent. A key added this way has a 12-hour lifetime and is removed again on exit and, where RustConn can see them (the Flatpak needs an opt-in, the Snap sees no suspend), on screen lock and suspend (see *Keys RustConn adds to the agent itself* under [Full Connection Editor](#full-connection-editor-ctrlshiftn)), so a file manager left open after you quit RustConn loses access to it.

**Open SFTP (File Manager):**
- Right-click an SSH connection in sidebar → "Open SFTP"
- Or use the `win.open-sftp` action while a connection is selected

On Linux, RustConn starts the application your desktop registered as the handler of `sftp://` links (the one `gio mime x-scheme-handler/sftp` reports) directly, not through `xdg-open`, and injects `SSH_AUTH_SOCK` into the spawned process so the client can reach the SSH agent. If no handler is registered, or the registered one is a media player such as VLC, it falls back to the first of FileZilla, Dolphin, Nautilus, Caja, Nemo and Thunar found on `PATH`; with none of them it says that no app is available. In a Flatpak the sandbox cannot see the host's handlers, so `xdg-open` is used and the host decides. **Settings → Connection → Core Clients → SFTP Client** shows what Open SFTP will start: `Default: <app>` for the system handler, or the app's name for a fallback.

On macOS there is no `xdg-open`, `dolphin` or `nautilus`; RustConn opens locations through `open(1)`, which hands the `sftp://` URI to the default handler registered with Launch Services. The "SFTP via Midnight Commander" mode below is the recommended way to browse SFTP on a Mac, since it does not depend on a `sftp://` handler being installed.

**SFTP via Midnight Commander:**

Settings → Connection page → File Transfer → enable "SFTP via mc". When enabled, "Open SFTP" opens a local shell tab with Midnight Commander connected to the remote server via `sh://user@host:port` FISH VFS panel.

Requirements for mc mode:
- Midnight Commander must be installed (`mc` in PATH). RustConn checks availability before launch. On macOS it is also found in `/opt/homebrew/bin` and `/usr/local/bin` when RustConn is started from the Dock or Finder, whose `PATH` has neither.
- A password-authenticated connection signs in with its saved password: RustConn reads it as Connect does (the session cache first, then the vault; a connection whose Password Source is **Prompt** is asked once, in a small dialog). A key file on the connection or its group does not stop this, as for an SSH session: when the key signs in, the password is never used. The password is written to a file only your account can read and is handed only to the `ssh` that mc starts for this connection's own host, user and port; another `sh://` link opened in the same mc gets nothing, and the password never enters mc's environment. Saved jump hosts are reached through RustConn's own `ProxyCommand`, so none of them is sent the target's password; they log in with a key or the agent, or ask in the mc tab. The cases in the table under [How an SSH password reaches the server](#how-an-ssh-password-reaches-the-server) do not get the password either (Keyboard Interactive, a PKCS#11 token, a custom routing option, a proxy in `~/.ssh/config`), nor does a chain whose farther jump hosts have keys of their own; then a warning says to type the password in the mc tab when mc waits for it. A similar warning appears when mc's first `ssh` does not have the form RustConn hands the password to (an mc build that adds a flag, for instance); the log names it. When the saved password is refused, RustConn drops it from the session cache once that mc exits, also when you close its tab, so a Connect reads the vault again, and the next mc open of that connection says so (also while the first mc is still open, or after a restart in the same login session) and opens without it, so you can type the right one in the tab; the open after that reads the vault again. With Password Source **Prompt** you are asked again instead. `rustconn-cli sftp --mc` does not send the password.
- In Flatpak builds, mc 4.8.32 is bundled automatically.

mc-based SFTP sessions run in a VTE terminal, so they support split view (Ctrl+Shift+H / Ctrl+Shift+S) just like SSH tabs.

#### SFTP as Connection Type

SFTP can also be created as a standalone connection type. This is useful when you primarily need file transfer access to a server (e.g., transferring files between Windows and Linux systems).

**Create an SFTP Connection:**
1. Press **Ctrl+N** → select **SFTP** protocol
2. Configure SSH settings (host, port, username, key) — SFTP reuses the SSH options tab
3. Click **Create**
4. Double-click to connect — opens file manager (or mc) directly instead of a terminal

SFTP connections use the `folder-remote-symbolic` icon in the sidebar and behave identically to the "Open SFTP" action on SSH connections, but the file manager opens automatically on Connect.

#### Open Browser via Tunnel

Right-click an SSH connection — or a Zero Trust connection of the Tailscale SSH
type — and choose **Open Browser via Tunnel** to reach web
services that only that SSH host can see — an internal dashboard, a router admin
page, a service in a DMZ — without configuring a separate Web connection. RustConn
raises a dynamic SOCKS proxy (`ssh -N -D`) to the host on a free local port and
opens a browser on a start page routed through it; every request exits from the
SSH host. This is RustConn's equivalent of Ásbrú's incognito browser.

For a Tailscale SSH connection RustConn runs `tailscale ssh <user@host> -N -D <port>`,
the same command the session uses, so tailnet authentication, ACLs and the host-key
check are the session's own. The connection's port, Custom Args and stored password
are not used. If your Tailscale SSH policy asks for a check in the browser, open a
normal session first and pass the check, because the tunnel does not show the check
URL. Other Zero Trust providers are not supported yet.

Where it opens is a global setting — Settings → Connection → Tunnelled Browser → **Open
tunnelled browser in the embedded browser**:

- **On** (default) — the in-app WebKit browser opens in a tab, and the tunnel
  stays up only as long as that tab. Available in builds that ship the embedded
  browser. In the snap the embedded browser runs without a WebKit sandbox; see
  the Web connection's known limitations.
- **Off**, or a build without the embedded browser — an external Chromium-based
  browser (Chromium, Chrome, Brave, Vivaldi, Edge) launches with `--proxy-server`
  in an isolated throwaway profile, so a browser you already have open cannot
  hijack the launch and drop the proxy. Which browser, and the fallbacks, are
  described under **External browser command** below. The tunnel is kept alive
  behind the browser and released when RustConn exits.

The **Tunnelled browser start page** entry just below that switch sets where the
browser opens (embedded and external alike). It defaults to
`https://www.google.com` so it is immediately visible the tunnel works — a blank
page would look dead, and the embedded browser rejects a non-web URL anyway. The
presets button beside the entry fills it with one of the common choices — Google,
DuckDuckGo, or `ifconfig.me` (which shows the exit IP, a quick way to confirm the
page really left through the SSH host) — or **Custom** to type your own. Any URL
works; a value without a scheme is treated as `https://`.

For the external (non-embedded) path, **External browser command (tunnelled)**
lets you name the browser to use, the same way a Web connection's **Custom
Browser** command does. Set a command or path — for example `chromium`,
`brave-browser`, or `/opt/foo/chrome`, optionally with extra arguments before the
proxy flags. It must be a Chromium-family browser, since only those take a
command-line `--proxy-server`; a non-Chromium or missing command is reported as a
toast rather than opening un-tunnelled.

Leave the command empty to auto-detect, in this order: your system default
browser (via `xdg-settings`) when it is Chromium-family, then `$BROWSER`, then the
first Chromium binary found on `PATH`. So if your default browser is Chrome or
Brave, that is what opens. When the default is Firefox or another browser that
cannot take a command-line proxy, RustConn uses an installed Chromium binary
instead; if none exists, it opens the embedded browser (which can always tunnel)
and shows a toast suggesting you install a Chromium-based browser. In the snap
the embedded browser is not used for this fallback unless you allowed it; without
a Chromium browser RustConn shows a toast and opens nothing, since the system
browser cannot be pointed at the tunnel.

If the tunnel cannot be raised, RustConn shows a toast and opens nothing — it
never falls back to browsing directly, so traffic meant for the tunnel does not
leak. Firefox is not usable for the external mode because it takes its proxy from
a profile rather than the command line; when it is your default, RustConn uses an
installed Chromium browser or the embedded browser instead, as described above.

#### SFTP Troubleshooting

**Choosing the Default SFTP Client (Linux — KDE / GNOME / other):**

This section is Linux-only. On macOS see the `open(1)` / Midnight Commander note above.

RustConn opens `sftp://` links with your desktop's default handler for them. On KDE, if FileZilla is installed, it may register itself as the default `sftp://` handler instead of Dolphin.

To set Dolphin (recommended for SSH key support):

```bash
# Option 1: edit mimeapps.list directly
# Add this line under [Default Applications] in ~/.config/mimeapps.list:
x-scheme-handler/sftp=org.kde.dolphin.desktop

# Option 2: xdg-mime (requires qt6-tools / qttools installed)
xdg-mime default org.kde.dolphin.desktop x-scheme-handler/sftp
```

If `xdg-mime` fails with "qtpaths: command not found", use Option 1 or install `qt6-qttools` (`sudo dnf install qt6-qttools` / `sudo apt install qt6-tools-dev`).

On GNOME, Nautilus handles `sftp://` by default — no changes needed.

**FileZilla Does Not Support SSH Agent:**

FileZilla uses its own SSH library and ignores the system SSH agent (`SSH_AUTH_SOCK`). Even though RustConn adds your key to the agent before opening SFTP, FileZilla will still prompt for a password.

Solutions:
- Switch the `sftp://` handler to Dolphin or Nautilus (see above) — both use OpenSSH and respect the SSH agent
- Configure the key directly in FileZilla: Site Manager → SFTP tab → Key file
- Use mc mode in RustConn (Settings → Terminal → SFTP via mc) — mc runs in the same process and inherits the agent

**Flatpak: File Manager Cannot Access SSH Key:**

In Flatpak builds, RustConn runs inside a sandbox with its own SSH agent. When `xdg-open` launches a file manager (Dolphin, Nautilus), it runs outside the sandbox and uses the host's SSH agent — which does not have the key that RustConn added.

**Flatpak: SSH Key Paths and Document Portal:**

When you select an SSH key via the file chooser in Flatpak, the system creates a temporary document portal path (e.g., `/run/user/1000/doc/XXXXXXXX/key.pem`). These paths become stale after Flatpak rebuilds or reboots. RustConn automatically copies selected keys to a stable location (`~/.var/app/io.github.totoshko88.RustConn/.ssh/`) with correct permissions (0600). At connect time, stale portal paths are resolved via fallback lookup in this directory.

Solutions for file manager SFTP (pick one):
1. **Use mc mode** (recommended) — Settings → Terminal → SFTP via mc. Midnight Commander runs inside the Flatpak sandbox and inherits RustConn's SSH agent. Works without any extra setup. This is enabled by default in Flatpak builds.
2. **Add the key on the host** — run `ssh-add ~/.ssh/your_key` in a regular terminal before opening SFTP. The file manager will then find the key in the host agent.
3. **Store keys in `~/.ssh/`** — keys in `~/.ssh/` are accessible to both the Flatpak sandbox and the host.

This limitation does not affect native packages (deb, rpm, Snap) where RustConn and the file manager share the same SSH agent.

### Zero Trust Providers

RustConn supports connecting through identity-aware proxy services (Zero Trust). For detailed provider setup and configuration, see the dedicated [Zero Trust Providers](ZERO_TRUST.md) guide.

Supported providers: AWS Session Manager, GCP IAP Tunnel, Azure Bastion, Azure SSH (AAD), OCI Bastion, Cloudflare Access, Teleport, Tailscale SSH, HashiCorp Boundary, Hoop.dev, Generic Command.

#### Signing In Again When Cloud Credentials Expire

Zero Trust providers rely on a sign-in cached by their own CLI, and that sign-in
runs out — an AWS SSO session after its configured duration, an Azure refresh
token after a period of inactivity, a Teleport certificate after its TTL. The
session then fails at once with a message such as:

```
aws: [ERROR]: Your session has expired. Please reauthenticate using 'aws login'.
```

Clicking **Reconnect** would only fail the same way, so when RustConn recognises
such a message in the last lines of the terminal, the bar under the session reads
**Sign-in expired** and offers a **Log In to …** button before **Reconnect**.
Only a session that fails within its first minute is checked: after that the
screen shows the remote host's output, not the CLI's, and a line there that
happens to mention an expired token must not stop automatic reconnection. If the
credentials run out during a long session, the next connection attempt fails at
start-up and is recognised then.

| Provider | Button | Command it runs |
|----------|--------|-----------------|
| AWS Session Manager | Log In to AWS | `aws sso login` when the error mentions SSO, otherwise `aws login`; `--profile <name>` is added when the connection uses a profile other than `default` (from the **AWS Profile** field or `--profile` in Additional CLI arguments) |
| GCP IAP Tunnel | Log In to Google Cloud | `gcloud auth login` |
| Azure Bastion, Azure SSH (AAD) | Log In to Azure | `az login` |
| OCI Bastion | Log In to OCI | `oci session authenticate` |
| Cloudflare Access | Log In to Cloudflare | `cloudflared access login https://<hostname>` |
| Teleport | Log In to Teleport | `tsh login`, followed by the connection's cluster when one is set |
| HashiCorp Boundary | Log In to Boundary | `boundary authenticate`, with `-addr <address>` when the connection sets one |
| Hoop.dev | Log In to Hoop.dev | `hoop login` |

Hover over the button to see the exact command before running it.

**What happens when you click it:**

1. The login runs in the same tab, below the error. It opens the sign-in page in
   your browser; if no browser opens, or the CLI asks for something (a region, a
   device code to confirm), answer it in the tab — the terminal has focus.
2. When the login finishes successfully, the session reconnects by itself.
3. If the login fails or you cancel it, the **Sign-in expired** bar comes back, so
   you can try again or reconnect anyway.

The login uses the same environment as the session. Under Flatpak and Snap this
means the token is written to the sandbox's own CLI configuration directories
(the ones listed for each provider in the [Zero Trust guide](ZERO_TRUST.md)), which
is where the reconnected session reads it from. Signing in from a terminal outside
RustConn updates the host's configuration instead, which a sandboxed RustConn may
not see.

> **Snap and `aws login`:** the `aws-credentials` plug lets RustConn write only
> `~/.aws/sso/cache`, so `aws sso login` works but `aws login` cannot save the
> credentials it caches in `~/.aws/login/cache`. Under Snap, run `aws login` in a
> terminal outside RustConn, then click **Reconnect**.

A session that ended on expired credentials is not reconnected automatically (see
[Session Reconnect](#session-reconnect)): the host is reachable, so every attempt
would fail until you sign in.

**Not covered:** Tailscale SSH runs its own browser check when the node requires
one, so it has no separate login step. A **Generic Command** can wrap any CLI and,
under Flatpak, runs on the host, so RustConn does not guess a login for it — sign in
from a terminal and click **Reconnect**. An expiry message RustConn does not
recognise simply shows the usual **Session disconnected** bar.

### Web Bookmarks

Web connections store website URLs and can open them in three browser modes depending on platform and configuration.

**Use cases:**
- Quick access to web-based admin panels (AWS Console, Grafana, Proxmox, etc.)
- Storing credentials for web services alongside SSH/RDP connections
- Organizing all infrastructure access points in one place

**Browser Modes:**

| Mode | Description | Default |
|------|-------------|---------|
| **Embedded** | Built-in WebKitGTK 6.0 browser in a notebook tab (Linux only) | Yes (Linux) |
| **System** | Opens URL in the default system browser via GTK4 `UriLauncher` (portal-aware, works in Flatpak) | Fallback / other platforms |
| **Custom** | Opens URL with a user-defined browser command | Manual |

Configure the browser mode in the connection dialog's protocol tab.

**Snap:** the embedded browser is the default there too, as in the Flatpak and the native packages, but it runs without a WebKit sandbox (see [Snap — Embedded web browser](SNAP.md#embedded-web-browser-webkitgtk)). For a connection where that matters, pick **System** or **Custom** in Mode instead.

**Creating a Web connection:**
1. Click "New Connection" → select **Web** protocol
2. Enter the full URL in the **URL** field (must start with `http://`, `https://`, or `file://`)
3. Select browser mode (Embedded, System, or Custom)
4. Optionally set username/password — these are stored in the configured secret backend for credential autofill (embedded mode) or copy-to-clipboard (system/custom mode)
5. Click Save

**Connecting:**
- Double-click the connection in the sidebar → opens in the configured browser mode
- In embedded mode, a browser tab appears in the session area with a navigation toolbar
- In system/custom mode, the URL opens externally and the sidebar status briefly shows "connecting" (yellow) then clears

#### Embedded Browser (WebKitGTK 6.0)

The embedded browser provides a full browsing experience inside a RustConn tab on Linux.

**Navigation Toolbar:**
- **Back / Forward / Reload / Home** buttons for standard navigation
- **URL address bar** — shows the current page URL; click to edit, type a new URL and press Enter to navigate (auto-prepends `https://` for bare hostnames); page title shown as tooltip on hover
- **Ctrl+L** — copies the current URL to the clipboard
- **Autofill** button — injects stored credentials into login forms; shows a toast if no form fields are detected
- **Zoom In / Zoom Out** buttons with dynamic tooltip showing current zoom percentage (e.g. "Zoom in (120%)")
- **Actual Size** toggle, before the zoom buttons: pressed shows the page at exactly 100% (scrolled where it is wider than the panel); released returns to Fit
- **Menu (⋯)** button with: Copy URL, Open in System Browser, Clear Session Data

**Floating Toolbar:**
The toolbar floats over the page rather than taking a strip of its own, so the page gets the full height of the tab. It appears briefly when the page connects and then hides after 2 seconds of inactivity; hover or click the arrow indicator at the top centre to bring it back — the same place RDP and VNC put theirs. The trailing corner would sit better over a web page, whose logo and navigation run across the top centre, but that corner already belongs to the split view's own panel arrow, which covered the toolbar indicator completely in a split pane. If the indicator is in your way on a particular site, switch the toolbar off for that connection (below).

To remove it entirely, switch off **Navigation Toolbar** in the connection dialog's Embedded Browser Settings. The address bar goes with it, but the keyboard routes do not: Alt+← / Alt+→ still navigate, Ctrl+R reloads, Ctrl+L copies the current URL, and Ctrl+Plus / Ctrl+Minus / Ctrl+0 still zoom. The setting applies to embedded mode only — System and Custom browser modes hand the URL to another program, which has its own chrome.

**Responsive Toolbar:**
When the panel is too narrow for the assembled toolbar, secondary actions (Home, Autofill, Actual Size, Zoom In, Zoom Out) move into the "⋯" menu button instead of being clipped, so every action stays reachable at any width. Back, Forward, Reload, the URL bar and the menu itself stay in place. The threshold is measured from the toolbar's own requested width rather than being a fixed pixel count, so it follows your theme's button metrics.

**Loading Progress Bar:**
A thin progress bar appears under the toolbar during page loads, showing real-time load progress. It disappears automatically when the page finishes loading.

**Zoom Controls:**
- **Ctrl+Plus** — zoom in
- **Ctrl+Minus** — zoom out
- **Ctrl+0** — 100% (Actual Size; presses the toggle)
- Zoom range: 30% to 300%
- **Fit** (the default mode) — when the WebView is narrower than 1024px (split view, small window), zoom is reduced proportionally to prevent horizontal overflow, and follows the panel width as it changes. Choosing a zoom (buttons, Ctrl+Plus/Minus, Ctrl+0, Actual Size) leaves Fit and the level you chose is kept; releasing Actual Size returns to Fit
- **Zoom persistence** — only a zoom level you chose is saved to the connection config (debounced 2 seconds) and restored when the connection is reopened; the level Fit works out for a narrow panel is never saved. A connection saved at 100% opens in Fit. A connection that an earlier version saved at a reduced level (for example 60% after a narrow panel) keeps it until you press Actual Size or Ctrl+0

**Credential Autofill:**
When a connection has stored credentials (username/password), the embedded browser can fill login forms:
- **Autofill button** — click to inject credentials via JavaScript into username/email and password fields; dispatches `input` and `change` events for framework compatibility
- **HTTP Basic Auth** — responds to HTTP 401/Digest challenges automatically using stored credentials
- Shows an informational toast "No login form fields found on this page" if no fields are detected after 3 seconds

**Reconnect Banner:**
When a page fails to load *after* it has already shown content — a broken link you followed, or a later navigation error — a banner appears below the toolbar with the error description and a "Reload" button. Clicking Reload navigates back to the configured URL.

If the **very first** load never paints (a bad host, an unreachable address, a DNS failure, or a SOCKS-tunnel `Name or service not known`), RustConn does not leave a blank tab: it closes the tab and shows the reason as a toast (`Could not open the page: …`). Only the initial load is treated this way, so a working session is never closed by a later failed navigation.

**Persistent Sessions:**
Cookies and session data persist across RustConn restarts, so you stay logged in to web services between sessions. Each connection has isolated storage — no cross-connection data leakage.

**Per-connection JavaScript Toggle:**
Disable JavaScript execution for specific connections in the connection dialog's protocol tab. Useful for lightweight pages or security-sensitive bookmarks.

**Accept Invalid TLS Certificates:**
Enable "Accept Invalid Certs" in the connection dialog's protocol tab to allow self-signed, expired, or hostname-mismatched certificates. Useful for local services like Cockpit, Proxmox, or development environments that use self-signed certificates. This setting applies only to the embedded browser mode.

**SOCKS5 Proxy:**
If a SOCKS5 proxy is already running (a VPN client's, or your own `ssh -D`), enter its address as `host:port` in **SOCKS5 Proxy → Address**. Every request from the browser then goes through it, and this setting cannot be combined with **Tunnel Through SSH**.

If the proxy needs a login, fill in **Username** and, in **Password Variable**, name a secret global variable that holds the password. Browsers can't log in to a SOCKS proxy, so RustConn runs a small relay on this computer that does it for them. Like `ssh -D`, the relay accepts connections from anything on this computer while it runs.

The embedded browser, Chromium-based browsers and Firefox all work; external ones open with a separate, temporary profile. With the System browser mode, RustConn opens an installed browser that can use the proxy instead of your default if it can't. If none is found the page is **not opened** rather than loaded directly.

RustConn 0.24.10 and older do not know these fields. They open the page directly, without the proxy, and saving the configuration there drops the fields, which sync then carries to your other devices. Update every device that shares the configuration or syncs it before setting a SOCKS5 proxy.

**Tunnel Through SSH (SOCKS proxy):**
To reach a web service that only a particular SSH host can see — an internal
dashboard, a router admin page, a service in a DMZ — set **Tunnel Through SSH**
to one of your SSH connections. When the Web connection opens, RustConn raises a
dynamic SOCKS proxy over that SSH host on an automatically-chosen free local port
and routes the browser through it, so the page loads as if you were browsing from
the SSH host. The chosen connection's key, jump-host chain and (session-cached)
password are reused, so no extra credentials are needed. If the tunnel cannot be
opened the connection does not fall back to a direct request — it fails with a
message — so traffic you meant to tunnel never leaks.

Which browser modes honour it:

- **Embedded** — fully supported. The tunnel is applied to the browser's network
  session and stays up only while the browser tab is open, coming down with it.
- **Custom**, when the command is a Chromium-based browser (Chromium, Chrome,
  Brave, Vivaldi, Edge, Opera) — supported via `--proxy-server`. The tunnel is
  kept alive behind the launched browser and released when RustConn exits.
- **Custom** with Firefox, or **System** (portal) — *not* tunnelled: Firefox
  takes its proxy from a profile rather than the command line, and the system
  browser is chosen by the desktop portal, which RustConn cannot hand a proxy to.
  In both cases a toast tells you the page opened without the tunnel; use the
  embedded or a Chromium-based Custom browser to tunnel.

**Downloads:**
Files are automatically saved to `~/Downloads/`. A toast notification "Downloaded: {filename}" appears when a download completes.

**Open in System Browser:**
Available via the "⋯" menu → "Open in System Browser" — opens the current page URL in your default system browser using `UriLauncher` (portal-aware, works in Flatpak).

**Keyboard Shortcuts (Embedded Mode):**

| Shortcut | Action |
|----------|--------|
| Ctrl+L | Copy current URL to clipboard |
| Ctrl+Plus | Zoom in |
| Ctrl+Minus | Zoom out |
| Ctrl+0 | Reset zoom |
| Enter (in URL bar) | Navigate to entered URL |

**Known Limitations:**
- WebKitGTK does not support WebCodecs (needed for Selkies/WebRTC streaming)
- No DRM/EME content (Widevine not available in WebKitGTK)
- Embedded mode is Linux-only (requires WebKitGTK 6.0)
- In the snap package the embedded browser is available since 0.24.0 (issue [#244](https://github.com/totoshko88/RustConn/issues/244)), using the WebKitGTK 6.0 of the gnome-core26 platform. WebKit turns its own bubblewrap sandbox off inside a snap, so the web content is confined only by the snap's strict confinement and has the same access as RustConn itself. See [Snap — Embedded web browser](SNAP.md#embedded-web-browser-webkitgtk); use System or Custom mode for a connection where that matters.

**Context menu actions:**
- **Copy ▸ Host / Username / Password** — copies the URL or stored credentials to the clipboard; the password auto-clears after 30 seconds (see [Copy Menu](#copy-menu))

**CLI:**
```bash
rustconn-cli add --name "AWS Console" --protocol web --host "https://console.aws.amazon.com"
rustconn-cli add --name "Proxmox" --protocol web --host "https://pve.local:8006" --accept-invalid-certs
rustconn-cli add --name "Docs" --protocol web --host "file:///usr/share/doc/index.html" --javascript false
rustconn-cli add --name "Grafana" --protocol web --host "https://grafana.internal" --browser-mode system
```

---

## Sessions & Terminal

### Session Types

| Protocol | Session Type |
|----------|--------------|
| SSH | Embedded VTE terminal tab |
| RDP | Embedded IronRDP or external FreeRDP (bundled in Flatpak) |
| VNC | Embedded vnc-rs or external TigerVNC |
| SPICE | External viewer (remote-viewer / virt-viewer) |
| MOSH | MOSH via VTE terminal (external `mosh` client) |
| Telnet | Embedded VTE terminal tab (external `telnet` client) |
| Serial | Embedded VTE terminal tab (external `picocom` client) |
| Kubernetes | Embedded VTE terminal tab (external `kubectl exec`) |
| ZeroTrust | Provider CLI in terminal |
| Web | Embedded WebKitGTK tab (Linux) or system/custom browser (external) |
| Local Shell | Local VTE terminal tab (user's default shell) |

**Local Shell:** Open a local terminal tab without connecting to any remote host. Useful as a quick terminal emulator or for running local commands alongside remote sessions. Start via the ☰ menu → Local Shell, the startup action (Settings → Interface → Startup → Local Shell), or `rustconn --shell`.

**Custom Shell Command:** Configure a custom command for Local Shell in Settings → Terminal → Local Shell → Command. When set, Local Shell runs this command instead of the default login shell. Examples:
- `fish` — use Fish shell instead of bash
- `bash --norc` — bash without loading .bashrc
- `neofetch && bash` — show system info on startup, then drop into bash
- `tmux new-session` — start a tmux session
- `/usr/bin/zsh -l` — explicit path to zsh as login shell

Leave the field empty to use the system default shell (`$SHELL`).

### Display Mode (Window Mode)

A connection's **window mode** controls how its RDP and VNC session is displayed. The setting applies per connection. The connection dialog has no field for it: set it with `rustconn-cli add` or `rustconn-cli update` and `--window-mode embedded|external|fullscreen`. Editing the connection in the dialog keeps the stored mode.

| Mode | RDP Behavior | VNC Behavior |
|------|-------------|-------------|
| **Embedded** (default) | IronRDP widget in a notebook tab | vnc-rs widget in a notebook tab |
| **Fullscreen** | Maximizes the main window | Maximizes the main window |
| **External Window** | Launches FreeRDP in a separate window | Launches external VNC viewer (TigerVNC/vncviewer) in a separate window |

**Configure:**
```bash
rustconn-cli update "My RDP" --window-mode external
```
`remember_window_position` (save the external window's geometry between sessions, RDP only) is read from `connections.toml` and has no field in the dialog or the CLI.

**Notes:**
- Fullscreen mode maximizes the RustConn window, not the remote desktop. Use F11 to toggle true fullscreen of the entire application. In fullscreen the application header bar and the tab bar are hidden, for every kind of session, so the session gets the space they took; they reappear when you leave fullscreen, however you entered it — the F11 shortcut, the menu toggle, or a window-manager fullscreen. To reach them without leaving fullscreen, move the pointer to the very top edge of the screen: the header and the tabs slide in together over the session, without resizing it, and slide away a moment after the pointer moves back down. On a window wider than 600 sp they come as one row, the tabs between the sidebar button and the session buttons, as in compact mode (see **Compact interface** under Settings ▸ Interface); on a narrower one the tabs are a second row under the header. On macOS the row starts below the title bar macOS slides down at the same moment, so the tabs stay in view, and leaving the window through the top of the screen, or into the macOS menu bar, brings the row down too. The **Keep Header Bar Visible** toggle (a pin) next to **Leave Fullscreen** keeps the header and tabs shown until you turn it off; while it is on, the session starts below them instead of under them. RustConn remembers it until you quit. They stay while a header menu or a tab's context menu is open, or while you drag a tab. Switching tabs (for example with Ctrl+Page Up/Down) shows them for about a second and a half, and F10 opens the main menu. The sidebar is hidden in fullscreen too. The sidebar button in the header, or F9, opens it over the session, which keeps its size; it closes when you click beside it, press Escape, or pick a tab or a connection (a connection that asks for a password closes it once the session starts, so a cancelled prompt leaves it open), but not when a session reconnects or opens by itself, and it returns to its place when you leave fullscreen. Banners that need your attention, such as an active group broadcast or a request to touch your hardware key, remain visible in fullscreen. While fullscreen the header also carries **Minimize** and **Leave Fullscreen** buttons at its right end - the counterparts of those on Remote Desktop Connection's connection bar (macOS does not minimize a fullscreen window, so only Leave Fullscreen is there). A session in its own window works the same way: its header slides in at the top edge with the same buttons. On a touch screen without a keyboard there is no hover, so leaving fullscreen needs F11.
- External Window mode for VNC requires an external VNC viewer installed (TigerVNC, vncviewer, gvncviewer, or similar). If no viewer is found, a toast notification shows the install hint.
- External Window mode for RDP uses FreeRDP. The Flatpak bundles the SDL3 client and the snap the X11 client (`xfreerdp3`) — no separate installation needed. On native installs, RustConn auto-detects the installed FreeRDP clients in priority order: on a Wayland session `sdl-freerdp3` > `sdl-freerdp` > `xfreerdp3` > `xfreerdp` > `wlfreerdp3` > `wlfreerdp` (the deprecated `wlfreerdp` last), on an X11 session the `xfreerdp*` clients first. `rustconn-cli connect` uses the same order and the connection's pinned client.
- The VNC protocol tab also has its own **Client Mode** (Embedded/External) setting. When the window mode is External, it takes precedence over the protocol-level Client Mode.

**External-session tracking:** an external-viewer session gets no notebook tab. Instead it is surfaced in the sidebar with a window emblem next to the connected status, and its right-click menu adds **Disconnect** (closes a RustConn-owned viewer such as TigerVNC/FreeRDP/remote-viewer) and **Stop Tracking** (deregisters without closing the viewer). Owned viewers are closed automatically when you quit RustConn. Detaching viewers that RustConn cannot control (Remmina, KRDC, Vinagre) keep running independently: if you close such a viewer window yourself, the sidebar keeps showing the session as connected until you select **Stop Tracking**. A double-click on a connection that already runs in an external window shows an "Already running in an external window" hint instead of opening a duplicate — use **Open New Session** to force a second one.

### Tab Management

- **Switch** — Click tab or Ctrl+Tab / Ctrl+Shift+Tab
- **Close** — Click X or press Ctrl+Shift+W (Ctrl+W also works when no terminal has focus; in a terminal it goes to the shell)

- **Closing a connected tab asks first** — closing a tab whose session is connected (X, middle-click, the Tab Overview's close button, **Close Tab…** in the tab menu, Ctrl+Shift+W, or Ctrl+W when no terminal has focus) shows **Close Connected Tab?** with the session's name. **Cancel** is the default and the Escape answer, so an Enter typed into a password prompt keeps the session; **Close Tab** ends it. Nothing changes until you answer. The dialog shows no terminal text. A terminal session counts as connected from the first text its client prints, so a host-key question or a `Password:` prompt already counts, and so does an error line such as "Could not resolve hostname" until the client exits a moment later. An RDP or VNC session counts from its first frame, a Web page once the browser starts to show it. A tab that is still connecting, a disconnected one (the Reconnect banner), a local shell sitting at its prompt and a close RustConn makes itself (**Disconnect** in the sidebar, scripts, clusters, a session that ends by itself) close without asking, and a tab hosting a split keeps its own three-answer dialog. **Close Others**, **Close to the Left**, **Close to the Right**, **Close All Tabs** and **Close All Ungrouped** ask once for the whole batch when it holds a connected tab, in the same dialog as the split-view warning. A local shell that is running a command (a build, `sleep`, an editor, a nested shell) asks too, with **Close Terminal With a Running Task?** naming the program (not its arguments); an idle shell closes silently, and a job left in the background with `&` does not count. The running-task check reads the terminal's foreground process group, so it needs no extra permission in Flatpak or Snap; on macOS the program name is not shown. Turn the question off with **Confirm before closing a connected tab** in **Settings → Interface → Window** (on by default, also for an existing configuration; it covers local shells too). The same question, rule and setting apply to a detached session window (its X button and Ctrl+W) and to a session group window (a tab's X, middle-click and Ctrl+W, and closing a window that holds a single connected session); a group window with two or more sessions keeps its **Close this window?** question, and moving a session back to the main window, closing the application and a session that ended never ask
- **Reorder** — Drag tabs
- **Tab Overview** — Click the grid icon (▦) at the right end of the tab bar, or press **Ctrl+Shift+O**, to open a full-screen grid view of all open tabs. Useful when you have many tabs open and need to visually locate a session. Click any thumbnail to switch to it.
- **Tab Switcher** — Press **Ctrl+%** (or open Command Palette with **Ctrl+P** and type `%`) to fuzzy-search across all open tabs by name. Results show protocol type and tab group. Select and press Enter to switch instantly.
- **Edit Connection** — Right-click a tab → **Edit Connection…** opens the editor for that tab's saved connection, whatever is selected in the sidebar (0.22.15+). Tabs with no saved connection behind them — the Welcome tab, a local shell, a quick connection — do not show it.
- **Duplicate Tab** — Right-click a tab → **Duplicate Tab** opens another session of the tab's saved connection in a new tab, the same as **Open New Session** in the sidebar, whatever is selected there ([#437](https://github.com/totoshko88/RustConn/issues/437)). It is shown on the same tabs as **Edit Connection…**. A password you typed by hand for the first session is not reused; the new session asks again unless the password is saved.
- **Copy** — Right-click a tab → **Copy ▸** lists that tab's connection fields (Host, Port, Address, Username, Password, SSH Command and custom properties), the same submenu the sidebar offers. It appears when that saved connection has at least one field to copy; a tab with no saved connection, or one with nothing to copy, still offers **Edit Connection…** and **Duplicate Tab** but no empty submenu. **Ctrl+Alt+C** copies just the **Address** of the active tab; in a split, use the focused pane.
- **Connection Details** — Click the information button (ⓘ) at the right end of the tab bar, next to Tab Overview, to see the active tab's connection with a copy button on every field (issue [#521](https://github.com/totoshko88/RustConn/issues/521)). See [Copy Menu](#copy-menu) for what each field copies.
- **Pin Tab** — Right-click a tab → **Pin Tab**. Pinned tabs stay at the left edge of the tab bar and are never scrolled out of view. Useful for long-running sessions you need constant access to. Right-click again → **Unpin Tab** to restore normal behavior.
- **Save Output** — Right-click a terminal tab → **Save Output…** to write the session's full scrollback to a plain-text file (issue [#371](https://github.com/totoshko88/RustConn/issues/371)). A file chooser opens with a name derived from the session. The whole buffer is saved — its length is bounded by **Settings → Terminal → Scrollback lines** — so raise that limit beforehand if you need more history in the file. The item appears only for terminal sessions (SSH, local shell, Telnet, Serial); embedded RDP/VNC/Web tabs have no text buffer and do not show it. In a split tab the **focused pane** is saved — click the pane you want first, then open the menu.

### Split View

Split view works with **any in-process (embedded) session**, not just VTE terminals. That means every terminal-based session (SSH, Telnet, Serial, Kubernetes, Local Shell, and SFTP in mc mode) as well as embedded RDP and VNC remote desktops. The only sessions that cannot be split are those handed off to an external viewer process (see below) — which includes every SPICE session, since SPICE has no embedded client. You can mix terminals and embedded remote desktops in the same split, and an embedded session keeps its live connection when it moves between panels.

Sessions shown through an external viewer (xfreerdp, vncviewer, or an external SPICE viewer) cannot be placed in a split — attempting to split one shows "Split view is not available for external-viewer sessions. Switch this connection to embedded mode to use split." and leaves the layout unchanged.

- **Split Down** — Ctrl+Shift+H splits the current tab into a top and a bottom pane
- **Split Right** — Ctrl+Shift+S splits the current tab into a left and a right pane
- **Close Pane** — Ctrl+Shift+X closes the focused pane; if only one pane remains, the split is dissolved and the session returns to normal tab mode
- **Remove Split** — Ctrl+Shift+J, **Remove Split** in the split tab's context menu or in a pane header's menu, or **Remove Split** in the command palette, returns every session of the split to its own tab without closing any of them. On a tab that is not split it does nothing
- **Closing a split tab** — a split lives in the tab of its first (owner) session; the other sessions have no tab of their own while they are in the split. The tab's title names the focused pane, which is not always the owner. Closing a tab whose split shows two or more sessions (X, middle-click, **Close Tab…** in the tab menu, or Ctrl+Shift+W) asks first. The dialog says which session the tab belongs to and lists the other sessions it shows (the first three, then how many more), and offers three answers: **Remove Split** (the default, Enter) returns every session to its own tab and closes none of them, the same as Ctrl+Shift+J; **Close All Sessions** disconnects the owner and every other session of the split; **Cancel** (Escape) keeps the tab as it was. Ctrl+Shift+W always acts on the tab, so it asks about the whole split even when another pane has focus (while a terminal has focus Ctrl+W goes to the shell and does not close the tab). **Close Others**, **Close to the Left**, **Close to the Right**, **Close All Tabs** and **Close All Ungrouped** ask once for the whole batch when it includes a split tab, and confirming closes the other sessions of those splits too; **Close All in Group** says so in its own confirmation. Closing one pane's session never asks: use **Close Pane** in the pane header's menu or Ctrl+Shift+X, or **Disconnect** in the sidebar. Scripts, clusters and a session that ends by itself do not show this dialog either, and closing the window asks in its own dialog. To take one session out of the split, use **Move to Own Tab**
- **Focus Next Pane** — Ctrl+` cycles focus between panes
- **Split with Other Tabs** — right-click a tab and choose **Split with Other Tabs…** or press **Ctrl+Shift+K** while that tab is active (rebind it in **Settings ▸ Interface ▸ Keyboard Shortcuts**). A dialog lists every other tab that can join; tick the ones you want — with the keyboard use Tab to move and Space to tick — and press **Split**. That tab becomes the split's tab and the ticked tabs fill a balanced grid around it (2 tabs side by side or stacked to suit the window's shape, 4 tabs as 2×2, and so on), the same grid a restored workspace uses. The sessions are moved, not reconnected, and each one's own tab disappears while it is in the split. Tabs that cannot be split (external-viewer sessions, tabs in another window) are not listed. The item is hidden on a tab that already hosts a split; use **Remove Split** first, or **Select Tab…** in an empty pane to add one more session. To change the arrangement afterwards, drag the pane headers.
- **Select Tab** — click the "Select Tab..." button in an empty pane to pick which session to display; sessions already in other split views show a colored indicator
- **Move between splits** — a session can be moved from one split to another via "Select Tab"; the original split keeps a placeholder in the vacated panel, and the session's own tab shows a "Displayed in Split View" page with a "Go to Split View" button. You can also **drag a pane by its connection-name header** onto another panel or tab to move it there (the pointer turns into a grab hand over the header, and its tooltip shows the full connection name and a "Drag to move…" hint). Because the drag handle is the header, this needs the connection-name labels to be visible. They are on by default for new installations; a configuration saved by an earlier version keeps the setting it had, which was off, so if your panes show no header, turn on **Settings ▸ Interface ▸ Window ▸ Show connection name in split panes**.
- **Tab Overview** — split-view tabs render correctly in Tab Overview (Ctrl+Shift+O) with live thumbnails showing the split layout
- **Divider ratio is remembered** — when a split layout is saved in a [workspace profile](#workspace-profiles), the position of the divider (for example a 30/70 split) is saved with it and restored, not reset to an even 50/50. Multi-panel grids restore their shape; the balanced sub-panels open evenly.

Embedded viewers adapt to narrow panels: the RDP and VNC toolbar moves its buttons into its **More actions** (⋮) menu as it runs out of room (View Only, Actual Size and the menu itself stay visible), and the remote desktop rescales to fully fill a small or oddly-shaped panel (unless Actual Size is on). The same adaptation applies to a single embedded tab in a small or narrow application window. Keystroke broadcast (Ctrl+Shift+B) applies only to terminals — its toggle appears when a split holds at least two terminal sessions and a terminal panel is focused, and mirroring never targets an embedded remote desktop.

Each occupied pane can be acted on in two ways. First, when the connection-name **headers** are shown (the default), right-click the pane's **header** for a context menu — **Reconnect** (only once the session has ended), **Move to Own Tab** (returns the session to its own tab without closing it; not on the pane of the split's owner, where it would do what **Remove Split** does), **Move to New Window**, **Remove Split**, and **Close Pane** — and on a touchscreen, long-press the header for the same menu. Closing this way takes two deliberate steps (open the menu, pick Close), so it is not second-guessed with a confirmation. The menu lives on the header rather than the pane body on purpose: a terminal or remote-desktop pane handles its own right-click (a terminal's Copy/Paste menu, for example), so putting the pane menu on the body would either fight that menu or suppress it. Second — independently of the headers — each occupied pane shows a small arrow indicator (◂) at the top-right corner; hovering or clicking it reveals **Move to Own Tab** and **Close**, and the buttons hide after a short delay. Because this hover reveal is a single easy-to-mis-click gesture, **Close** here first asks for confirmation before disconnecting a live session. The header labels and the hover corner buttons each have their own switch and do not hide one another — the small arrow stays available whether or not the names are shown. If you find the hover arrow distracting, turn it off entirely with **Settings ▸ Interface ▸ Window ▸ Hide hover controls in split panes** (off by default); with it hidden, the header context menu and the sidebar connection menu still provide close and detach.

A session whose **Session Toolbar** / **Navigation Toolbar** is switched off is still reachable: through the header's right-click menu when headers are shown, and through the hover corner buttons, which are always present. Either way the split-view actions (Move to Own Tab / Close) are part of the split infrastructure, not the session toolbar, so turning the toolbar off never leaves a pane with no way out. You can also act on a pane **from the sidebar**: right-click the connection and use **Move to Own Tab** (shown as **Remove Split** on the split's owner, which it collapses), **Move to New Window** (pops the pane out of the split and into its own window in one step), or **Disconnect**, which is at the top level of the menu and at the end of its **Session** page.

**Connection name labels** — each split pane shows a compact colored header at the top with the connection name and protocol, making it easy to identify which pane belongs to which connection at a glance — especially useful with 3 or more panes side by side. This is **on by default** for new installations and is switched with **Settings ▸ Interface ▸ Window ▸ Show connection name in split panes**; an existing configuration keeps the value it already stores. The header color matches the panel's indicator color, and in compact mode it shrinks automatically. The header also doubles as the drag handle for moving a pane (see **Move between splits** above).

### Detached Session Windows

A session can be moved out of the main window into a window of its own — useful for keeping one session on a second monitor while you keep working in the main window. Moving a session never reconnects it: the same live widget is handed over, so scrollback, monitoring, recording, highlight rules, and SSH tunnels continue uninterrupted.

- **Detach** — Right-click a tab → **Move to New Window**, or press **Ctrl+Shift+M**. The tab leaves the main window and the session appears in its own window, focused and ready for input. You can also detach straight from the **sidebar**: right-click the connection → **Move to New Window**. From the sidebar this works even on a session that is currently in a split pane or sitting in a background tab — a split pane is popped out of the split first and then moved to its own window, in one step.
- **Attach** — Click the restore button in the detached window's header bar (**Move to Main Window**), or press **Ctrl+Shift+M** again while that window has focus. The session returns to a tab with the same title, icon, tab group, and color it had before, and the now-empty window closes.
- **Drag a tab** — Drag a tab out of the tab bar and drop it where no RustConn window is: a new window opens with that session in a tab. Drop it anywhere on another RustConn window — its tab bar, its title or its content — to move it there: at the place you drop it on the tab bar, last otherwise. This works from the main window to a tabbed window (one opened this way, or a [cluster opened in its own window](#clusters)), back to the main window, and between two tabbed windows, also with the only tab of a window, whose window then closes. The session is handed over as with **Move to New Window**, so nothing reconnects. A tab dropped into a window with **Tab Broadcast** on turns that broadcast off. A tab that cannot leave the main window (a split tab, an external viewer) stays where it was and the reason is shown. If you let go of a tab by mistake outside every window, drag it back from the new window.
- **Tab menu in a tabbed window** — Right-click a tab in a tabbed window (one opened by dragging a tab out, or a [cluster opened in its own window](#clusters)) for a short form of the main window's tab menu: **Rename Tab…**, **Activity Monitor ▸**, **Duplicate Tab**, **Copy ▸**, and for a terminal tab also **Save Output…**, **Terminal Theme…**, **Record Script…** (or **Stop Script Recording**) and **Share Session (read-only)** (or **Stop Sharing**), as in [#460](https://github.com/totoshko88/RustConn/issues/460). Every item acts on the tab you right-clicked, not on the selected one. **Duplicate Tab** opens the new session in a tab next to it, in the same window; the main window comes to the front while the session starts, because that is where a password is asked. An SFTP connection's new session stays in the main window. **Copy ▸** lists the right-clicked tab's connection fields. Pinning, tab groups, tab broadcast, splits and the close variants belong to the main window's tab list and are not offered here.
- **Choose a monitor** — With two or more monitors connected, the tab menu also offers one **Move to New Window on Monitor N** item per monitor (for example "Monitor 2 (DP-1)"), listed flat below **Move to New Window**, not in a submenu. The window opens fullscreen on the chosen monitor, because Wayland does not let an application place a window at specific coordinates, and a toast tells you to press **F11** to leave fullscreen. With a single monitor these items are not shown.

**Supported sessions:** everything RustConn renders itself — terminal sessions (SSH, Local Shell, Telnet, Serial, Kubernetes, MOSH, Zero Trust, and SFTP in mc mode) plus embedded RDP, embedded VNC, and embedded Web.

**Not offered for:** sessions handed to an external viewer (SPICE, or RDP/VNC in External Window mode), which already run in their own operating-system window. On a **split tab** the tab menu's **Move to New Window** is hidden (a session in a split cannot be detached while the split stands); remove the split first, or use the sidebar's **Move to New Window**, which pops the pane out and detaches it in one step.

A detached window behaves like the main window in the ways listed here, and lacks the rest: it has no tab context menu (so no Pin, Set Group, Monitor or Save Output), no Tab Overview or Tab Switcher, no Tab Broadcast or split view, and the snippet entries of the terminal menu are not available in it. Copy, **Ctrl+Alt+C** (Copy Address of that window's connection), paste, terminal search, close, and fullscreen (F11) act on the session in that window and never on a session in the main window, the keyboard passthrough toggle works from there as well, and toasts raised by that session appear in it. Its header bar has a menu (F10, suspended in passthrough mode like the main window's) with **Duplicate Tab**, which opens another session of the same saved connection in a window of its own (greyed out for a local shell), Settings, Keyboard Shortcuts, Help and About; **Ctrl+,** opens Settings in the main window and raises it, and Keyboard Shortcuts (Ctrl+?) and About open in the detached window itself. Compact-interface and layout-independent accelerator handling apply the same way as in the main window.

**Lifecycle:**
- **Closing a detached window ends its session** — the same teardown as closing its tab: the child process is stopped, SSH tunnels are dropped, and the sidebar status and history entry are updated. Ctrl+Shift+W inside a detached window closes only that session (Ctrl+W does the same when no terminal has focus; in a terminal it goes to the shell).
- Closing or quitting the main window closes detached windows with it, and the "Close RustConn?" confirmation counts detached sessions along with open tabs.
- Minimize-to-tray leaves detached windows and their sessions running.
- Activating a detached session in the sidebar presents its window instead of starting a second session.
- If a detached session ends on its own (remote disconnect, process exit), its window closes and the sidebar and history update exactly as they would for a tab.

Detached sessions are not listed in Tab Overview, the Tab Switcher, or the split-view session picker, since they have no tab; the sidebar keeps showing them as connected.

### Status Indicators

The sidebar marks a connection's state with a small icon between the protocol icon and the name, so the state reads by shape and not only by colour:
- ✓ check mark — connected
- ⇄ two opposite arrows — connecting
- ⛔ filled circle with a bar across it — the last attempt failed
- no icon — not connected

Other marks on a row: a star for a favorite, a note icon when the connection has a description (the tooltip shows it), a red record dot while a session is recorded, a window emblem when the session runs in an external viewer, and a small filled square, in the pane's colour, when it is part of a split view. Each has a screen-reader label.

**Tab marks (issue #512):** a tab shows its state beside the title, never by colouring the title (libadwaita has no supported per-tab text colour). A tab whose attempt is still running shows a spinner in place of its icon, until the session's first sign of life (the first text a terminal client prints, the first RDP or VNC frame, a committed Web page) or until the attempt fails. A tab whose session has ended shows a red disc with a white cross and the tooltip "Session disconnected", the same on light and dark themes. A tab with new output, silence or a finished command keeps the existing needs-attention line and its notification icon. One mark shows at a time, in this order: split colour, disconnected, command notification, View Only. The marks are fixed pixels, so they do not follow a high-contrast theme. Not verified with a screen reader: the tooltip may not be announced.

### Session Restore

Enable in Settings → Interface page → Session Restore:
- Sessions saved on app close
- Restored on next startup
- Optional prompt before restore
- Configurable maximum age

### Session Reconnect

When a terminal session disconnects (SSH, Telnet, Serial, Kubernetes, Zero Trust), a "Reconnect" banner appears at the bottom of the terminal tab. Click it to re-establish the connection in one click without opening the connection dialog.

- The banner appears automatically when the VTE child process exits
- Reconnect uses the same connection settings (host, credentials, protocol options)
- If the connection fails again, the banner reappears
- Close the tab normally with Ctrl+Shift+W to dismiss
- While the banner is shown, with focus in the session's terminal, these keys work. An ended terminal takes no input, so the keys are free; they work the same in a tab, a split pane, a detached window and a cluster window, and under a non-Latin keyboard layout. With Ctrl, Alt or Super held they keep their usual meaning, except Ctrl+D:

  | Key | Action |
  |-----|--------|
  | **R** | Reconnect, as the **Reconnect** button does |
  | **Q** | Close the session, without asking. In a split it closes the pane whose terminal has focus |
  | **Ctrl+D** | Close the session, as **Q** does, so pressing Ctrl+D again closes the next ended tab. Only Ctrl+D on its own: Ctrl+Shift+D, Ctrl+Alt+D and Super+Ctrl+D are left alone. A Ctrl+D held down while the shell exits does not close the tab: its key repeat is ignored, and the tab closes when you let go of D and press it again, however soon, even with Ctrl kept down. When the tab has seen no D since it got the focus, so RustConn cannot tell whether D is still held, the first Ctrl+D closes once the tab has had the focus for 700 ms and 700 ms have passed since the last Ctrl+D: a held D would have repeated into the tab by then. After typing `exit`, which has no D, a quick Ctrl+D closes the tab at once. On a live session Ctrl+D still goes to the shell as end of input |
  | **Enter**, then **Enter** again | The first Enter highlights the banner's suggested button and the hint reads *Press Enter again to reconnect*; the second Enter clicks it. When the banner offers **Log In to …** for expired cloud credentials, that is the suggested button and Enter twice signs in. Any other key cancels the first Enter, and holding Enter down does not count as a second press |

- **Ctrl+D works the same in every tab whose session is not running**, not only behind this banner: an ended or failed embedded RDP or VNC session (one whose first connection attempt failed too) and a connection failure tab, such as a Web connection's whose SOCKS tunnel did not open, close on Ctrl+D with the focus in the tab or on its tab in the tab bar. A running session always gets the key: a shell, `mc`, a remote desktop and a web page see Ctrl+D as before. In the sidebar Ctrl+D still duplicates the connection
- **An ended tab you are not looking at is highlighted.** Every ended or failed session's tab carries the red disconnected mark; when it is not the selected tab it also gets a line under it, a highlighted tab-bar edge while it is scrolled out of view, and a dot in Tab Overview. Selecting the tab clears the highlight

- A **Local Shell** whose shell exits gets the same banner: **R** (or **Reconnect**) starts a new shell in the same tab. With **Close tab on clean exit** on (Settings → Terminal), a shell that exits cleanly (`exit`, Ctrl+D) closes its tab instead
- Right-click in the terminal of an ended session: **Reconnect** heads the menu. It is offered only while the session has ended, never on a live one or while a cloud login runs in the terminal, and works in a tab, a split pane, a detached window and a cluster window. With **Right-click pastes** on, right-click pastes and there is no menu
- The banner stays in the session's own pane in a split, for the pane that hosts the split too, and comes back when panes are added or closed or when the session moves between a tab, a split and a window, with its **Log In to …** button if it had one

**Automatic reconnect.** Beyond the manual banner, RustConn reconnects on its own
after a transient drop — the common cases being the machine waking from sleep and
a network change (Wi-Fi ↔ Ethernet). The banner then shows the attempt count while
a background probe waits for the host to come back, using exponential backoff, and
reconnects in place once it does. Automatic reconnect is deliberately *skipped*
when reconnecting would be wrong: an SSH authentication failure (a stored password
is stale — retrying only risks a lockout), a session that crashed within a few
seconds of starting (a reconnect loop), a Zero Trust session whose cloud sign-in
expired (see [Signing In Again When Cloud Credentials Expire](#signing-in-again-when-cloud-credentials-expire)),
or a tab you closed yourself. In those cases the manual banner is shown instead, so
the decision stays yours. OpenSSH exits with status 255 both for refused credentials
and for a lost connection, so such an exit counts as an authentication failure only
when ssh's last message says so (`Permission denied`, `Authentication failed`), or
when it came within 60 seconds of the start with no message; a keepalive timeout, a
connection reset or a broken pipe is reconnected.

### Session Logging

Logging is armed by either of two switches, and the per-connection one wins when
both are set:

- **Globally** — Settings → Terminal page → Session Logging → "Persist logs". Applies to
  every session and writes into the log directory configured next to it.
- **Per connection** — Connection dialog → Logging tab → "Enable Logging". Applies
  to that connection only, with its own path, timestamp format, size limit and
  retention.

Three logging modes:
- **Connection events** — Track session activity changes
- **User Input** — Capture typed commands
- **Terminal Output** — Full transcript

Optional timestamps:
- Enable "Timestamps" to prepend a bracketed timestamp to each line in log files. The default format is `[YYYY-MM-DD HH:MM:SS]`; the per-connection **Timestamp Format** dropdown offers other presets (time-only, milliseconds, `DD/MM/YYYY`, and a plain form without brackets).

Per-connection logging options (Connection dialog → Logging tab → Content Options):
- **Log Connection Events** — Record connection and disconnection events
- **Log Input** — Record keyboard input sent to remote
- **Log Output** — Record terminal output from remote
- **Add Timestamps** — Prepend timestamp to each log line

#### Where the log files go

The **Directory** row of Session Logging in Settings is the default destination. A relative value is
resolved against the configuration directory, so the out-of-the-box location is
`~/.config/rustconn/logs/`. In Flatpak that is
`~/.var/app/io.github.totoshko88.RustConn/config/rustconn/logs/`.

The per-connection **Log Path** is a template. A relative template lands in the
same log directory; an absolute one is used as written. These variables are
expanded:

| Variable | Expands to |
|----------|-----------|
| `${connection_name}` | Connection name, sanitized for use in a file name |
| `${protocol}` | Protocol id (`ssh`, `rdp`, ...) |
| `${date}` | `YYYY-MM-DD` |
| `${time}` | `HH-MM-SS` |
| `${datetime}` | `YYYY-MM-DD_HH-MM-SS` |
| `${HOME}` or a leading `~` | Home directory |

An unknown `${variable}` is an error: the session starts, but no log is written
and a toast reports why.

In Flatpak, `${HOME}` and `~` resolve to the sandbox home
(`~/.var/app/io.github.totoshko88.RustConn`), not your real home directory. The
sandbox can only write outside it where a filesystem permission exists — of the
usual locations that means `~/Downloads` (granted for SFTP transfers), which has
to be given as an absolute path such as `/home/<user>/Downloads/rustconn/`.

To read the files, use **Session Logs...** in the primary menu (Sessions
submenu), or **Session Log...** in a connection's context menu to open the
directory that connection writes to. Both show the directory path in the dialog
header.

#### Rotation, retention and redaction

- **Max Size (MB)** rotates the current file once it grows past the limit; `0`
  disables rotation. The global logging settings have no size field, so a
  connection without its own configuration never rotates by size.
- **Retention (days)** deletes `*.log` files older than the limit, and only
  inside the log directory RustConn manages. A log written to a path of your own
  is never deleted automatically.
- **Max Files** keeps the newest N log files of the connection and deletes the
  older ones when a session starts logging. It counts only files named
  `<connection name>_<YYYY-MM-DD>...log` in the log directory RustConn manages,
  so another connection's logs and logs at a path of your own are never
  touched. `0` keeps every file, which is the default.
- Lines that look like a credential prompt or a secret (passwords, API keys,
  tokens, private keys, AWS keys, JWTs) are replaced with `[REDACTED]` before
  anything reaches the file.

### Terminal Search

Open with **Ctrl+Shift+F** in any terminal session.

- **Text search** — Plain text matching (default)
- **Regex** — Toggle "Regex" checkbox for regular expression patterns; invalid patterns show an error message
- **Case sensitive** — Toggle case sensitivity
- **Highlight All** — Tints every visible match in the terminal (enabled by default). The search bar is a bottom sheet; the terminal gives up its height while it is open, so a match on the last row stays visible
- **Navigation** — Up/Down buttons or Enter to jump between matches; search wraps around
- Highlights are cleared automatically when closing the dialog (Close button or Escape)

Note: Terminal search is a GUI-only feature (VTE widget). Not available in CLI mode.

### Session Recording

Record terminal sessions in scriptreplay-compatible format for later playback. Recordings capture terminal output with timing information and automatically sanitize sensitive data (passwords, API keys, tokens).

**Enable Recording (per-connection):**
1. Edit connection → **Advanced** tab → **Session Recording**
2. Enable **Record Session**
3. Save

When recording is active, the tab title shows a **●REC** indicator. A red `media-record-symbolic` dot also appears next to the connection in the sidebar (with tooltip and screen-reader label) while any of its sessions is being recorded, so an active recording is visible at a glance.

**Recording Files:**
Recordings are saved to `$XDG_DATA_HOME/rustconn/recordings/` (typically `~/.local/share/rustconn/recordings/`) with two files per session:

| File | Contents |
|------|----------|
| `{name}_{timestamp}.data` | Raw terminal output bytes |
| `{name}_{timestamp}.timing` | Timing data (delay + byte count per chunk) |

**Playback:**
```bash
scriptreplay --timing=session.timing session.data
```

**Sanitization:** Recordings automatically redact password prompts and responses, API keys and tokens, AWS credentials, and private key content.

### Terminal Activity Monitor

Per-session activity and silence detection for terminal tabs, inspired by KDE Konsole. Each SSH terminal session can independently track output events and notify you when activity resumes after a quiet period or when a terminal goes silent.

**Monitoring Modes:**

| Mode | Behavior | Default Timeout |
|------|----------|-----------------|
| **Off** | No monitoring (default) | — |
| **Activity** | Notify when new output appears after a configurable quiet period | 10 seconds |
| **Silence** | Notify when no output occurs for a configurable duration | 30 seconds |
| **Command finished** | Notify when the remote shell reports a command completed (with its exit code) | — (event-driven) |

**Activity mode** is useful when you've started a long-running command in a background tab and want to know when it produces output again.

**Silence mode** is useful when you're watching a stream of output (logs, compilation) and want to know when it stops — indicating the process has finished or stalled.

**Command finished mode** is the only event-driven mode: instead of guessing from output timing, it reacts to the shell announcing that a command ended, so the notification carries the exit code. It needs two things the timing modes do not: RustConn built with VTE 0.78 or newer, and a shell on the *server* that reports each finished command. That report is VTE's own `vte.shell.postexec` sequence, not the OSC 133 marks other terminals use. VTE's `vte.sh` sends it, but only when `VTE_VERSION` is set, which SSH does not pass on, so on an SSH server it does not run by itself. To set a server up, choose **Command finished** in the connection editor or in Preferences ▸ Monitoring and press **Copy** on the **Server Setup** row (choosing it from a tab's menu offers **Copy Lines** in a toast), then paste the lines at the end of `~/.bashrc` (bash) or `~/.zshrc` (zsh) on the server and open a new session. They report a command only after one has run, so an empty Enter is silent. Where either requirement is missing the mode simply never fires. The per-tab quick toggle cycles Off → Activity → Silence → Command finished → Off. The same report also drives prompt navigation and the failed-command marker — see [Shell Integration (Prompt Navigation)](#shell-integration-prompt-navigation).

**Notification Channels:**
1. **Tab indicator icon** — an icon appears on the tab (ℹ for activity, ⚠ for silence)
2. **In-app toast** — a toast message like "Activity detected: Web-01" or "Silence detected: Build-Server"
3. **Desktop notification** — a system notification when the RustConn window is not focused

The tab indicator and notification are cleared automatically when you switch to that tab.

**Configure Global Defaults:**
1. Open **Settings** (Ctrl+,) → **Monitoring** page → **Activity Monitor** group
2. Set **Default Mode** (Off / Activity / Silence / Command finished)
3. Set **Default Quiet Period** (1–300 seconds, default: 10)
4. Set **Default Silence Timeout** (1–600 seconds, default: 30)

**Per-Connection Override:**
Edit connection → **Advanced** tab → **Activity Monitor** section.

**Quick Mode Change:** Right-click any terminal tab → **Activity Monitor ▸** and pick **Off**, **Activity**, **Silence** or **Command finished**.

### Text Highlighting Rules

Define regex-based patterns to mark matching text in terminal output with a coloured underline, a tinted background, or both. Rules can be global or per-connection. Global rules apply to every terminal connection — SSH, Telnet, Serial, Kubernetes, Mosh, Zero Trust and Quick Connect; the local shell and the mc file browser are not highlighted.

**Built-in Defaults:**

| Rule | Pattern | Colors |
|------|---------|--------|
| ERROR | `(?i)\bERROR\b` | Red underline |
| WARNING | `(?i)\bWARNING\b` | Yellow underline |
| CRITICAL | `(?i)\bCRITICAL\b` | Red background |
| FATAL | `(?i)\bFATAL\b` | Red background |

Turn the built-ins off with **Highlight ERROR, WARNING, CRITICAL and FATAL** in the same Settings group; only your own rules are then applied.

**Configure Global Rules:**
1. **Settings → Terminal** → **Highlight Rules** group
2. Click **Add Rule**
3. Enter a rule name, a regex pattern, and an underline and/or background colour
4. Toggle the rule's switch to enable or disable it

Changes in Settings apply to open sessions as soon as they are saved (*changed in 0.22.7*; before that only sessions started afterwards picked them up).

**Configure Per-connection Rules:**
1. Edit connection → **Advanced** tab → **Highlight Rules**
2. Add rules that apply only to this connection
3. Per-connection rules take priority over global rules

**Rule Properties:**

| Property | Description |
|----------|-------------|
| Name | Display name for the rule |
| Pattern | Regular expression (Rust regex syntax), e.g. `(?i)\bINFO\b` — not a `'INFO'[r,g,b]` literal from another tool |
| Underline colour | Colour of the underline drawn under the match, `#RRGGBB` (optional) |
| Background colour | Colour that tints the cells behind the match, `#RRGGBB` (optional) |
| Enabled | Toggle rule on/off |

A pattern that is not a valid regular expression, or a colour that is not `#RRGGBB`, is outlined in red while you type; hover over a red pattern to see what is wrong with it. Such a rule is kept as typed but draws nothing for the invalid part.

**Why an underline and not coloured text:** the highlight layer is drawn on top of the terminal and cannot change the colour of the terminal's own text. To recolour the text itself, give the connection an **Output Filter** (connection editor → Automation) such as ChromaTerm, which rewrites the output before the terminal shows it.

**Note:** Lines containing only whitespace are not processed by the highlight overlay. This prevents stale highlights from appearing after the `clear` command erases the terminal screen. Highlight rules that intentionally match whitespace-only patterns will not render.

### Per-connection Terminal Theming

Override terminal colors (background, foreground, cursor) on a per-connection basis. Useful for visually distinguishing production vs. development environments.

**Configure:**
1. Edit connection → **Advanced** tab → **Terminal Theme** section
2. Click the color buttons to set Background, Foreground (text), and Cursor colors
3. Colors are in `#RRGGBB` or `#RRGGBBAA` format
4. Click **Reset** to clear overrides and use the global theme
5. Save

**Tips:**
- Use a red-tinted background for production servers
- Use a green-tinted background for development/staging
- Combine with tab coloring for maximum visual distinction

---

## Organization

### Environment Labels

Mark a connection or a group as **Production**, **Staging**, **Development** or **Other** with a label of your own (up to 24 characters). Case and hidden characters do not matter, but only the whole label counts as a known environment: `prod`, `prd` and `live` mean **Production**, `stage` means **Staging** and `dev` means **Development**, so those turn the guardrails on (or give the same badge) just as the fixed choices do. A label such as `prod-eu` or `Prod EU` is only a custom label with no guardrails; the editor hints at this, so pick **Production** for such hosts. Set it in the **Environment** row of the connection editor's Basic tab, in **Group Details** of the group dialog, or with `rustconn-cli ... --environment`. **Inherit** (the default) takes the label of the nearest group that has one, so a group marked Production marks everything beneath it.

The label is always text, never colour alone: the sidebar tooltip and the screen reader description say `Environment: Production`, and the tab title and the split pane header start with a short word such as `PROD · name`. In the sidebar search, `env:prod` finds connections by their effective environment, inherited or own.

Production adds guardrails: Tab Broadcast asks first when any of its sessions is production (or when more than five sessions would receive the input), and adding a tab to a broadcast that is already on asks again only if that tab brings the first production session or takes the set past five; running a script on hosts that include a production one asks first; and a multi-line paste into a production terminal always asks, whatever **Confirm multi-line paste** says in Settings. `rustconn-cli run-script` and `run-command` name the production hosts in their prompt, and `--yes` skips it as before. Tab Broadcast and split Broadcast do not scan the commands you type; [Send Command](#send-command) does, as described there. A Production row in the sidebar also shows a `PROD` pill after its name. In a split, Broadcast does not ask: while it is on, adding the first Production session to the split is refused with a toast, and you turn Broadcast off first (turning it on again asks as usual).

The label is saved in the connections file only when it is set, and Group Sync and native exports carry it. A build older than 0.30.0 ignores the label and drops it the next time it saves.

### Groups

#### Create Group

- **Ctrl+Shift+G**, or the primary menu (☰) → **New Group**
- Right-click in sidebar → **New Group**
- Right-click on group → **New Subgroup**

To create several groups in a row, switch on **Create Another** in the New Group dialog: after **Create** the dialog stays open with its parent, credentials and description, and only the name is cleared.

Group names must be unique among siblings sharing the same parent folder. You can have identically named groups under different parents (e.g. `Site A/RDP` and `Site B/RDP`). Moving or renaming a group into a parent that already contains a child with the same name is rejected.

#### Group Operations

- **Rename** — F2 or right-click → Rename
- **Move** — Drag-drop or right-click → Move to Group
- **Delete** — Delete key (shows choice dialog: Keep Connections, Delete All, or Cancel)

#### Drag and Drop in the Sidebar

The drop zone inside a row decides what happens, for both connections and folders. Favorites, Trash, the items under them, and the copies of connections shown in Favorites take no drop: no highlight appears and nothing moves.

| Drop target | Result |
|-------------|--------|
| Middle of a folder | The dragged item goes **into** that folder — this is how folders are nested |
| Top / bottom edge of a folder | The dragged item becomes a **sibling** of that folder, placed before or after it |
| A connection | The dragged item joins the folder that holds that connection |

A folder cannot be dropped into itself or into one of its own subfolders — such a drop is refused with an error toast. Import folders mirror a synced source, so dropping anything into them is blocked. Moving a folder carries its whole subtree, including the KeePass entry paths of the connections inside it.

#### Group Operations Mode (Bulk Actions)

Group Operations Mode enables bulk actions on multiple connections at once. It is
toggled with the **Select Connections** button in the sidebar's bottom toolbar. The
mode switches the list to multi-selection and shows the bulk-actions bar. Each row
shows a tick at its right edge while it is selected, and the line above the bar
counts the selected items (**Selected: 3**).

**Available actions in the bulk-actions bar:**

| Button | Action |
|--------|--------|
| New Group | Create a new group |
| Move to Group | Move all selected connections to a chosen group |
| Batch Edit | Change the group, tags, icon, username, port or SSH options of all selected connections at once (see below) |
| Select All | Select all visible connections |
| Clear Selection | Deselect all (stays in the mode) |
| Delete Selected | Move all selected connections and groups to Trash (with confirmation) |

**Workflow:**

1. Click **Select Connections** in the sidebar's bottom toolbar to enter Group Operations Mode
2. Select rows with **Ctrl+click** (add or remove one) or **Shift+click** (a range), or use **Select All**
3. Choose an action in the bar. Right-clicking a selected row keeps the selection and opens a menu with the same bulk actions plus **Run Local Script…**. The **Menu** key and **Shift+F10** open the same menu, **Delete** deletes the whole selection (after the confirmation), and **F2**, **Ctrl+E** and **Ctrl+D** do nothing while several rows are selected
4. Confirm the action in the dialog
5. Press **Escape** or click **Select Connections** again to leave the mode and drop the selection (use **Clear Selection** to stay in the mode)

**Batch Edit:** the pencil button opens **Fields to change**. Tick the check box in front of a field to change it, fill the field in, and press **Apply**; unticked fields are left alone. **Group** moves the connections (a password stored in the Vault moves with them), **Tags** *replaces* the existing tags, and **Icon** sets an emoji or GTK icon name (empty clears it). **Username** sets the user name (empty clears it) and **Port** the port, for every selected connection whatever its protocol. The **SSH options** group (X11 Forwarding, Agent Forwarding, Compression) sets each ticked switch on SSH and SFTP connections only; when other connections are selected, the toast says how many were skipped (`Updated N, skipped M non-SSH`), and a connection for which only SSH options were ticked is left unsaved. A toast offers **Undo** for ten seconds.

When the selection holds a group, a **Selected groups** section offers **Include connections in selected groups**, off by default (selected groups are then ignored), and a **Depth** of **1 level** or **All sub-levels** ([discussion #627](https://github.com/totoshko88/RustConn/discussions/627)). The dialog title and the line under the section say how many connections **Apply** will change, and one **Undo** reverts all of them. Connections inside a Group Sync Import folder are left out, and the line says how many: the next sync would overwrite them, which is also why their synced fields are read-only in the editor. For the same reason the **Group** list does not offer Import folders. Closing the dialog with ticked or filled fields asks **Discard Changes?** first.

This is useful for reorganizing large numbers of connections, cleaning up after an import, or bulk-deleting obsolete entries.

#### Group Credentials

Groups can store default credentials (Username, Password, Domain) that are inherited by their children.

**Configure Group Credentials:**
1. Right-click a group → **Edit Group** → **Identity** tab
2. Expand the **Default Credentials** section (toggle the switch to enable)
3. Select **Password Source**:
   - **Prompt** — Ask for password on each connection
   - **Vault** — Store in the configured secret backend (see [Choosing a Secret Backend](#choosing-a-secret-backend)); click the **folder icon** to load an existing password from the vault
   - **Variable** — Use a named secret global variable (dropdown shows only variables marked as secret in Tools → Variables)
   - **Inherit** — Inherit from parent group
   - **None** — No password
4. Password source determines which UI is shown: Vault shows a password field with load button, Variable shows a dropdown of secret variables

**Inherit Credentials:**
1. Create a connection inside the group
2. On the **Basic** tab's **Authentication** group, set **Password Source** to **Inherit**
3. Connection will use group's stored credentials
4. Use the **Load from selected group** buttons next to Username and Domain to fill them in from the parent group

#### A KeePass Database per Connection or Group (0.24.8+)

With the KeePass backend, you can keep different connections in different `.kdbx` files — for example a personal database and a corporate one — instead of one global database (issue [#411](https://github.com/totoshko88/RustConn/issues/411)).

- **For a group:** right-click a group → **Edit Group** → **Identity**, turn on **Use a different backend**, keep the default backend selected under **Backend** and press the folder button (**Choose Another Database…**). Connections using the default KeePass backend inherit this file, unless they or a nearer group select another one. A named backend uses its own database.
- **For one connection:** in the connection dialog's **Basic** tab, set **Password Source** to **Vault**, turn on **Use a different backend**, keep the default backend selected and press the folder button. It wins over the group's setting.
- **Resolution order for the default backend:** the connection's own database, then the nearest group above it that names one, then the global database from Settings → Secrets. The button next to the folder (**Use the Default Database**) goes back to inheriting. The switch's subtitle shows the database in use, for example *Using: Default (KeePassXC) · /home/me/…/work.kdbx*; a long path is shortened in the middle and read in full by a screen reader.

Things to know:
- A database override on the default backend changes only the **file**. Its password, key file and YubiKey slot still come from Settings → Secrets. For a database with different unlock settings, add a separate KeePass backend and select it instead.
- The path is **local to this computer** and is never written to a Cloud Sync, Group Sync or Simple Sync file, so each device sets its own. A value synced from another device never overwrites yours.
- Switching the Password Source away from **Vault** clears the connection's database path.
- The setting applies when the KeePass backend is active; with any other backend the folder buttons are hidden and have no effect. A backend you add has its own database, set in its **New Backend** steps.
- Passwords you save, load, test, copy or delete for a connection go to the database it resolves to, and a group's own password to the group's database.
- Moving a connection (or a group) so that it resolves to a **different** database does not carry the stored password across files: the entry stays in the old database and you enter the password again. A rename or move within the same database still moves the entry.
- **From the command line:** `rustconn-cli add … --kdbx-path FILE`, `rustconn-cli update NAME --kdbx-path FILE` and `rustconn-cli group edit NAME --kdbx-path FILE` set the same field (an empty value clears it), and `rustconn-cli secret get/set/delete` use the database the connection resolves to. See [CLI Reference](CLI_REFERENCE.md).
- A backend-to-backend credential transfer (Settings → Secrets) uses the global database only.

**KeePass Hierarchy:**
Group credentials are stored in KeePass with hierarchical paths:
```
RustConn/
└── Groups/
    ├── Production/           # Group password
    │   └── Web Servers/      # Nested group password
    └── Development/
        └── Local/
```

#### Terminal Theme per Group

A group can set terminal colors that every connection inside it (and its subgroups) inherits, so a whole folder looks the same without theming each connection. Right-click a group → **Edit Group** → **Identity** → **Terminal Theme**, turn the switch on and pick a preset (DEV, QA, STAGE, PROD, DEMO or one of your custom themes) or choose the **Background**, **Foreground** and **Cursor Color** yourself. Turning the switch off removes the group's colors.

The three colors are resolved one by one: the connection's own theme (Edit connection → **Advanced** → **Terminal Theme**) wins, otherwise the nearest group above it that sets that color, otherwise the global theme from Settings → Terminal. A color left at the editor default (black background, white foreground and cursor) is stored as "not set" and so is inherited, as in the connection editor. The connection editor's **Terminal Theme** subtitle names the group the connection takes its colors from.

Saving the group repaints the open tabs at once. A tab you gave a theme of its own with **Terminal Theme…** in its tab menu keeps that theme until it is reconnected. The group theme is kept in the group's entry in `groups.toml`, travels with Simple Sync and native export, and is not part of Group Sync Master files.

#### Group Automation (Expect Rules & Post-login Scripts)

Groups can define Expect Rules and Post-login Scripts that are automatically inherited by all connections in the group (and subgroups). This lets you configure automation once for hundreds of connections.

**Configure Group Automation (GUI):**
1. Right-click a group → **Edit Group** → **Automation** tab
2. Toggle the **Automation** switch to enable
3. **Expect Rules** — add rules that auto-respond to terminal patterns:
   - Click **Add Rule** to create a blank rule
   - Or click **From Template** to pick a preset — SSH-specific templates are marked with "(SSH)":
     - Sudo Password (SSH) — auto-respond to `[sudo] password for ...:`
     - SSH Host Key Confirmation (SSH) — auto-accept host key fingerprint
     - Login Prompt — auto-fill username and password at login prompts
     - Press Enter to Continue — auto-dismiss "Press Enter" prompts
     - MOTD Pager — auto-dismiss `--More--` pager prompts
   - Each rule has: Pattern (regex), Response, Priority, Timeout, Enabled/One-shot toggles
   - Each rule has ↑ ↓ 🗑️ buttons at the top-right to reorder or delete individual rules
   - Use the **➕** button next to Response to insert variable placeholders (`${password}`, `${username}`, `${host}`, `${port}`, `\n`) without typing them manually
   - Invalid regex patterns are highlighted in red with an error message
   - Click **Clear All** to remove all rules at once
4. **Pattern Tester** (collapsible) — type text to test against your rules in real time; shows which rule matches and what response would be sent
5. **Post-login Scripts** — add individual commands to run after login:
   - Click **Add Script** to add a new command entry
   - Each script has its own row with a delete button
   - Example commands: `cd /app`, `source .env`, `export TERM=xterm-256color`
6. Click **Save**

> **Note:** Disabling the Automation switch shows a confirmation dialog — all rules and scripts will be cleared.

> **Tip:** Responses support two kinds of placeholder, both resolved at connection time. Four come from the connection itself — `${password}` (read from the configured **Password Source**, never stored in the response), `${username}`, `${host}` and `${port}` — and the rest are your own **global variables** by name. For this connection a built-in wins over a global of the same name. Use the ➕ button next to the Response field to insert a placeholder without typing.
>
> `${password}` resolves only when the connection actually has a Password Source configured; when it does not, the rule is left untouched and a warning naming the variable goes to the log. A value containing a line break is rejected, because a newline would submit the answer early. At a *login* prompt on Telnet or Serial prefer [Automatic Login](#automatic-login-telnet--serial), which types the credentials without a rule at all; expect rules are the right tool for a later prompt such as `sudo`.

**Configure Group Automation (CLI):**

```bash
# Add a sudo password expect rule
rustconn-cli group edit "Production" \
  --add-expect-rule '{"pattern":"\\[sudo\\] password for \\w+:","response":"${password}\\n","priority":10,"timeout_ms":30000,"one_shot":true}'

# Add multiple rules at once
rustconn-cli group edit "Production" \
  --add-expect-rule '{"pattern":"password:\\s*$","response":"${password}\\n"}' \
  --add-expect-rule '{"pattern":"yes/no","response":"yes\\n"}'

# Clear all rules and start fresh
rustconn-cli group edit "Production" --clear-expect-rules \
  --add-expect-rule '{"pattern":"login:","response":"${username}\\n"}'

# Add post-login scripts
rustconn-cli group edit "Production" \
  --add-post-login-script "cd /app" \
  --add-post-login-script "source .env"

# Clear and replace post-login scripts
rustconn-cli group edit "Production" --clear-post-login-scripts \
  --add-post-login-script "export TERM=xterm-256color"

# View group automation config
rustconn-cli group show "Production"
```

**Inheritance Rules:**
- Connections with **empty** automation config automatically inherit from their parent group
- The two **Automatic Login** prompt fields are inherited field by field: a connection's own value wins, otherwise the first non-empty value found walking up the chain is used
- If a connection has its own Expect Rules, group rules are **not** merged — the connection's rules take precedence
- Expect rules and post-login scripts are inherited independently — rules may come from one group and scripts from another
- Inheritance walks up the group hierarchy: child group → parent group → grandparent group
- To override group automation for a specific connection, add at least one rule in the connection's Automation tab

**Example — Sudo password for all servers in a group:**
1. Edit the "Production Servers" group
2. Enable Automation → click **From Template** → select **Sudo Password (SSH)**
3. The template adds a rule: the anchored sudo pattern shown under [Elevated Credentials](#elevated-credentials-sudosu-injection) (`^\[sudo\] (?i:password|…)\b[^:]*:\s*$`) → response `${password}\n`
4. Save the group
5. All SSH connections in "Production Servers" now auto-respond to sudo prompts, each with its own password — `${password}` resolves per connection from that connection's Password Source, so one group rule covers the whole folder

### Scripting (`.rsc`)

Scripts are small instruction files that drive a live session the same way Ásbrú-CM's `%TERMINAL`/`%PAC` hashes or SecureCRT's `crt.Screen`/`crt.Session` do. A script can send keys, wait for output, capture text, ask the user, run local commands and manage sessions.

**The script library**

- Scripts live in the script library folder (`<config_dir>/scripts/`), one file per script, named by **script id** (alphanumeric, `-`, `_`).
- Open Menu → **Tools → Scripts** (**Ctrl+Alt+S**) to create, edit, validate, delete and run scripts. The editor validates on save — a script with a syntax error never reaches disk.
- A script runs against the **active session**. Start one from the Scripts dialog, or attach it to a connection/group to run automatically after the session starts.

**Recording a script**

Right-click inside a terminal tab → **Record Script…**, type the commands you want in the script, then right-click → **Stop Script Recording**. The toast reports the step count and the file path: `~/.config/rustconn/scripts/<connection>-<YYYYMMDD-HHMMSS>.rsc` on Linux (a `-1`, `-2` suffix is added rather than overwriting an existing file). The file is an ordinary `.rsc` script and opens in **Tools → Scripts**.

- Enter is recorded as its own `send {ENTER}` step, and text that merely looks like key syntax (`awk '{print $1}'`) stays literal — the recorder does not reinterpret what you typed.
- Input typed while the terminal does not echo (a password prompt from `sudo`, `ssh` or `passwd`) is not stored: the script gets `send ${password}` and `{ENTER}`, and the replay asks for a `password` variable. A password typed at a prompt that does echo is still saved as typed.
- Tab is recorded as its own `send {TAB}` step. Backspace removes the last character typed on the current line (after Enter or Tab it cannot reach back). Arrow keys, function keys and other escape sequences are dropped, so a command recalled with Up is not recorded: type it out instead.
- Automated sends (auto-login, expect rules, snippets, macros) are not recorded. Anything **you** type is, including a password or a secret answer, so do not record while typing one. The file is saved readable by you only (mode 0600).

**Auto-run scripts**

- Connection editor → **Automation** → **Auto-run Scripts**: script ids run after this connection's session starts.
- Group editor → **Automation** → **Auto-run Scripts**: ids are inherited by connections that have none of their own, walking up the group chain (same rules as post-login scripts).
- A script that needs a prompt should start with `expect` — the script runs after the session starts, so waiting for `password:`/prompt text is the normal first step.

**Instruction reference**

| Command | Meaning |
|---------|---------|
| `send <sequence>` | Send text (same syntax as key sequences: `{ENTER}`, `{TAB}`, `{WAIT:500}` …); output buffered before the send is discarded |
| `wait <ms>` | Pause for milliseconds |
| `expect <regex> [<sec>]` | Wait until new output matches a regex (or times out) |
| `capture <regex> <var> [<sec>]` | Like `expect`, but store capture group 1 in a variable |
| `readline <var> [<sec>]` | Store the next line of output in a variable |
| `pager <regex>` | Answer the device's pager prompt (for example `--More--`) while an `expect`, `capture` or `readline` waits: matching output is removed from the buffer and a space is sent. Stays in effect for the rest of the script |
| `getprompt <var>` | Guess the current prompt (send Enter, diff last line) and store it |
| `caption <var>` | Rename the running session's tab from a script variable (open tab only) |
| `oui <mac-var> <vendor-var>` | Look up a MAC vendor in the built-in offline OUI table (full IEEE MA-L listing; source: IEEE Registration Authority) |
| `log [<path>]` | Start/stop writing session output to a file; the path may use `${...}` and `${CWD}`; the file is created owner-only on Unix |
| `print <text>` | Print an ANSI-coloured message on the terminal |
| `ask "<prompt>" [hide] [default "<value>"] <var>` | Ask the user for input; `hide` masks it, `default` pre-fills it |
| `msg <text> [ok]` | Show a message window (optionally with an OK button) |
| `start <name-or-uuid> [manual] [cluster=<name-or-uuid>] [-> uuid,tmp]` | Start a session; optionally record its ids. With `cluster=`, the session's tab joins that cluster's tab group, as a tab opened from the Clusters dialog does. The connection need not be a member of the cluster; an unknown cluster ends the script with an error |
| `select <name-or-uuid> [-> uuid,tmp]` | Select an open session |
| `stop <session-var>` | Close a session |
| `split <a> <b> [vertical]` | Split two sessions into a shared layout |
| `unsplit <session-var>` | Remove a session's split layout |
| `totab <session-var>` / `towindow <session-var>` | Move a session back to a tab / to its own window |
| `run "<command>" [<sec>] [out=<var>] [code=<var>]` | Run a local command (secrets scrubbed from its environment); capture stdout/exit code |
| `set <var> <value>` | Set a script variable (supports `${var}` references) |
| `goto <label>` | Jump to a label |
| `if_goto <var> <regex> <label> [else <label>]` | Jump conditionally. A braced `${name}` in the regex is replaced by that variable's value, regex-escaped, so `/^${device}$/` tests equality |

**Variables**

`${name}` and `$name` references are substituted from script variables (`set`, `capture`, `readline`, `ask`). The date/time built-ins (`${DATE_Y}`, `${DATE_M}`, `${DATE_D}`, `${TIME_H}`, `${TIME_M}`, `${TIME_S}`, `${TIMESTAMP}`) resolve in script text too, so a log file can be named by the clock. `${CWD}` resolves to RustConn's working directory, so a log path can be absolute without a literal OS path in the script. `${ENV_*}` deliberately does **not** resolve in a script: `run` executes with secrets scrubbed from its environment, and expanding them here would hand them straight back. Inside `send` use `${name}` only — a bare `$name` there is literal text, because the key-sequence syntax reserves `$` for `${...}`. A label is defined with `:name`; `#` and `;` start comments. An iteration cap kills runaway `goto` loops.

**Local commands (`run`) and safety**

- `run` executes its command with `sh -c` **on this computer**, not on the remote host. To run something on the remote host, use `send`.
- A variable substituted into a `run` command must not contain a shell metacharacter (`; | & $ ( ) < > !` and backtick), a newline or a control character. A script that tries stops with *Refusing to run command* instead. This is deliberate: `capture` and `readline` store text the remote host printed, and without the check a host could run commands on your machine. Validate a value with `if_goto` before using it, as the first-run example below does.
- The command gets no standard input, runs with session tokens and cloud credentials (`BW_SESSION`, `OP_SESSION`, `AWS_*`, `GITHUB_TOKEN`, `GH_TOKEN`) removed from its environment, and is killed when its timeout expires. A `run` without `<sec>` is limited to 60 seconds.
- **Flatpak:** the command runs inside the RustConn sandbox and sees only the tools the sandbox has. Prefix it with `flatpak-spawn --host` to run it on the host.
- `ask … hide` masks what is typed; `run` refuses to put such an answer on a command line, which other local users could read in the process list, and `log` refuses to use one in a file path. The script stops instead. Pass a password to the remote side with `send "${answer}{ENTER}"`. `print $answer` still prints it, so do not.

**Branching on user input (a first-run wizard)**

`ask` supplies a value and `if_goto` turns it into a decision. The bundled
`example-router-first-run` asks in clear text (no `hide`, so the answer is
visible), validates it and branches:

```
expect "#" 15

:ask
ask "Configure this router now? Type yes or no:" answer
if_goto $answer /(?i)^\s*yes\s*$/ configure
if_goto $answer /(?i)^\s*no\s*$/ skip
print "Please answer yes or no."
goto ask

:skip
msg "Leaving the router unchanged." ok
goto done

:configure
send "uci show system.@system[0].hostname{ENTER}"
capture /hostname='([^']+)'/ old_name 10
print "Current hostname: $old_name"
ask "New hostname (letters, digits and dashes only):" new_name
if_goto $new_name /^[A-Za-z0-9][A-Za-z0-9-]*$/ apply
print "Invalid hostname. Nothing was changed."
goto done

:apply
send "uci set system.@system[0].hostname=${new_name} && uci commit system{ENTER}"
expect "#" 15
print "Hostname set to $new_name. It takes effect on the next boot."

:done
print "First-run helper finished."
```

Why it is written that way:

- a question with only two valid answers needs the third `goto ask`; without it an unexpected answer silently falls through;
- `if_goto` compares as a regular expression, so `(?i)` makes it case-insensitive and `\s*` tolerates stray spaces;
- `capture` matches the quoted value (`hostname='...'`) rather than `hostname=`, because the echoed command line contains the latter and would satisfy the capture before the device answers;
- the hostname is validated before it is substituted into a command, so a name containing a space or `;` never reaches the device.

**Example — save a Cisco configuration to a local file (portable)**

`example-cisco-save-config` is the `.rsc` form of SecureCRT's
"Cisco Save Running/Startup Config to Local File" example. It reads
`show running-config` and writes a transcript to a file named after the device
and the clock, but only after an explicit **yes**. Nothing is written to the
device and nothing is saved locally on an empty answer. The same script runs on
Linux, macOS and Windows: it sends only device-side commands and has no local
shell or absolute path in it.

```
getprompt prompt
if_goto $prompt /\(config/ config_mode
send "{ENTER}"
capture /([A-Za-z0-9][A-Za-z0-9._-]*)[#>]\s*$/ device 10
send "{ENTER}"
capture /([#>])\s*$/ mode 10
if_goto $mode /^#$/ privileged
msg "This script needs privileged EXEC mode (the prompt ends in the hash sign). Run enable, then start it again." ok
goto done

:config_mode
msg "This script must run in EXEC mode. Leave configuration mode with end, then start it again." ok
goto done

:privileged
set file ${CWD}/cisco-${device}-${DATE_Y}${DATE_M}${DATE_D}-${TIME_H}${TIME_M}${TIME_S}.log
ask "Save the running configuration to '${file}'? Type yes, no, another path, or nothing to cancel:" answer
if_goto $answer /(?i)^\s*yes\s*$/ save
if_goto $answer /^\s*$/ cancel
if_goto $answer /(?i)^\s*(n|no)\s*$/ cancel
set file $answer

:save
send "terminal length 0{ENTER}"
expect "/[#>]\s*$/" 15
log $file
print "Capturing the running configuration..."
send "show running-config{ENTER}"
expect "/[#>]\s*$/" 120
log
print "Running configuration saved to $file"
goto done

:cancel
print "Nothing was saved."

:done
print "Cisco save-config script finished."
```

Why it is written that way:

- the two leading `send "{ENTER}"` steps make a fresh prompt arrive even when the session already shows the old one; the first capture takes the host name for the file name, the second checks the `#` / `>` mode character;
- `getprompt` catches configuration mode early, because a `(config)#` prompt has no plain `hostname#` for the capture and would otherwise end in a timeout;
- the file is named with `DATE_*` / `TIME_*` built-ins, which are local to the computer and contain no colon, so the name is legal on all three platforms;
- `log` writes what the session prints, so the file is a transcript with the echoed command and prompts, not a byte-for-byte copy of the configuration. A failed `log` open stops the script instead of printing a false "saved" line;
- `terminal length 0` is the one Cisco-specific paging command. If your devices need a different prompt or pager, edit those two lines — they are the whole device profile.

`example-cisco-inventory` is the read-only sibling: it writes `show version`
and `show interfaces status` to `cisco-inventory-<device>-<timestamp>.log`
with the same prompt, mode and confirmation checks. Bundled scripts are added
on first run and refreshed automatically when a new version ships; an edit to
an `example-*` script is copied to `<id>.rsc.bak` (then `.bak.1`, `.bak.2`; an
existing backup is never overwritten) before it is replaced, so
save your adaptation under a new id to keep it in the library.

Twenty-eight more bundled profiles keep the same confirmation, timestamped-log
and read-only behaviour with each vendor's prompt and commands. Between them
they cover the brands most often seen in CIS and Chinese networks:

| Example | Mode accepted | Paging | Configuration read |
|---------|---------------|--------|--------------------|
| `example-huawei-save-config` | user view `<host>`; system view `[host]` is refused | `screen-length 0 temporary` | `display current-configuration` |
| `example-h3c-save-config` | user view `<host>`; system view `[host]` is refused | `screen-length disable` | `display current-configuration` |
| `example-openwrt-save-uci` | root shell `root@host:~#`; a non-root shell is refused | none — BusyBox prints in one go | `uci export` |
| `example-hsgq-save-config` | enable mode `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show current-config` |
| `example-dlink-xstack-save-config` | administrator prompt `<host>#`; `(config)#` is refused | `disable clipaging` | `show configuration running` (not verified on hardware) |
| `example-dlink-dgs1210-save-config` | administrator prompt `<model>:<account>#` | `pager` directive | `show config` (not verified on hardware) |
| `example-tplink-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config` (not verified on hardware) |
| `example-ruijie-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `terminal length 0` | `show running-config` |
| `example-zte-save-config` | administrator `<host>#`; `(config)#` is refused | `pager` directive | `show running-config` (not verified on hardware) |
| `example-mikrotik-save-config` | any RouterOS prompt `[admin@host] >` | none — RouterOS does not paginate | `/export verbose`; RouterOS 7 adds `show-sensitive` after reading the major version |
| `example-eltex-save-config` | privileged `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config detailed` (includes keys, so the log holds secrets) |
| `example-bdcom-save-config` | administrator `<host>#`; the `_config#` prompt is refused | `terminal length 0` | `show running-config` |
| `example-ubiquiti-save-config` | operational `user@host:~$`; configuration mode `#` is refused | `\| no-more` on the read command | `show configuration commands` |
| `example-juniper-save-config` | operational mode `user@host>`; configuration mode `user@host#` is refused | `\| no-more` on the read command | `show configuration` |
| `example-huawei-olt-save-config` | enable mode `MA5680T#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive — SmartAX cannot disable paging | `display current-configuration` (an extra ENTER accepts the filter prompt) |
| `example-raisecom-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-qtech-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-zyxel-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-cdata-save-config` | enable mode `<host>#`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-vsol-save-config` | enable mode `<host>#`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-maipu-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-hikvision-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-dahua-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `pager` directive | `show running-config` |
| `example-netgear-save-config` | `(model)#` administrator prompt | `pager` directive | `show running-config` |
| `example-aruba-save-config` | privileged EXEC `<host>#`; user mode `>` runs `enable`; `(config)#` is refused | `no page` | `show running-config` |
| `example-arista-save-config` | privileged EXEC `<host>#` | `terminal length 0` | `show running-config` |
| `example-extreme-save-config` | administrator prompt `<host> #` (a space before `#`, an optional leading `*` is stripped) | `disable clipaging` | `show configuration` |
| `example-allied-save-config` | privileged EXEC `awplus#` | `terminal length 0` | `show running-config` |

`example-huawei-olt-provision-ont` is the write counterpart for SmartAX GPON
OLTs. It follows the vendor guides and is not verified on hardware. It asks for the service VLAN, uplink frame/slot and port, PON slot and
port, ONT ID and serial number, service and line profile IDs, existing DBA and
traffic table IDs, Ethernet port count and description, pre-filling every
answer with an example value (only the serial number has no default). Every
answer is validated before anything is sent, the whole plan is printed for
review, and the commands run only after an explicit **yes**. The transcript
goes to `huawei-olt-provision-<device>-<timestamp>.log`, and the script
deliberately does not save the OLT configuration — save it once the ONT works.
The profile prompts differ between releases (`config-gpon-srvprofile-N` on the
R011 line and `config-srvprofile-gpon-N` on others), and both are accepted.

For another CLI, copy the closest example and change the prompt regex, the
paging command and the read command. Those three lines are the whole device
profile; the safety flow around them does not change. The HSGQ, DGS-1210,
TP-Link, ZTE, Eltex, Raisecom, QTECH, MikroTik, Ubiquiti, Zyxel, C-Data, VSOL,
Maipu, Hikvision, Dahua and Netgear scripts do not send a vendor paging
command. Instead they begin `:save` with
`pager "(--More--|---- More .*----|Press any key)"`, which answers a pager
prompt with a space while the `expect` waits, so a device that cannot disable
paging still produces a complete transcript. If a model uses different pager
text, add it to that expression; otherwise the `expect` times out rather than
saving a truncated file.

The pager text is removed both from what the script reads and from the
transcript file, so the log holds the configuration without `--More--` lines.

Only two of these CLIs offer a documented way to include secrets:
`/export verbose show-sensitive` on RouterOS 7 (RouterOS 6 includes them by
default) and `show running-config detailed` on the Eltex MES (binary data such
as SSH and SSL keys). The rest print hashes
or ciphertext by design — `enable secret` on Cisco, `cipher` on Huawei and H3C,
`encrypted-password` on EdgeOS, `## SECRET-DATA` on Junos — and have no reveal
switch. Those transcripts are restore-useful but not credential-complete; for
MikroTik and Eltex, treat the log as a credential file.

When a profile lands in user mode (a prompt ending in `>`), it sends `enable`
and continues in privileged mode instead of refusing. If the device asks for an
enable password, the script asks for it with a masked dialog; the answer is sent
to the device and never enters the transcript. A rejected password stops the
script before anything is read. Profiles for CLIs without an enable level —
D-Link, H3C, Huawei VRP, Juniper, MikroTik, Ubiquiti and Extreme — never send
it. Configuration mode is still refused in every profile.

The DGS-1210 prompt carries the model and the account (`DGS-1210-24:admin#`), so
that profile names the file after the model before the colon, not the account.
MikroTik reads the RouterOS major version and sends the absolute
`/export verbose` form: RouterOS 7 adds `show-sensitive`, RouterOS 6 includes
secrets by default. A session left inside `/interface` still exports the whole
configuration and default values are included. The log holds passwords and keys:
treat it exactly like the device's configuration backup and keep it out of
shared folders and version control.

Hikvision and Dahua profiles target their managed switches, the models that
expose this CLI; unmanaged models do not have it. The default transcript paths
are `${CWD}/<vendor>-<device>-<timestamp>.log`, so the confirmation question
shows the absolute location, and the file is created owner-only (`0600`) on
Unix. Answering `n` or `no` cancels like an empty answer.

**Example — run a command and capture its output:**

```
expect "\$" 10
send "uptime{ENTER}"
readline line 5
print "Uptime: $line"
```

**Example — ask for a host, then connect to it:**

```
ask "Host to inspect:" host
start "ssh-$host" -> sid,tmp
select $sid
expect "\$" 30
send "df -h{ENTER}"
```

**Example — uptime on an OpenWrt router (root login)**

OpenWrt's root prompt ends in `#` (`root@OpenWrt:~#`). The bundled
`example-openwrt-uptime` script is exactly this:

```
expect "#" 15
send "uptime{ENTER}"
capture /up\s+([^,]+)/ up 10
print "Uptime: $up"
```

`capture` is used rather than `readline` because `readline` returns the next
line of output, which after `send` is the echoed `uptime` command itself.
The capture group picks the text after `up`, so a session showing
`14:30:00 up 2 days, 3:21, load average: ...` prints `Uptime: 2 days`.

For an ordinary shell whose prompt ends in `$`, use `example-shell-uptime`,
which is the same script with `expect "\$"`.

**Example — save the OpenWrt UCI configuration**

`example-openwrt-save-uci` dumps the whole configuration with `uci export`,
which prints every package as `config` blocks and writes nothing to the router.
It takes the device name from the prompt (`root@OpenWrtMx4300:~#` becomes
`OpenWrtMx4300`), asks for confirmation, and writes
`openwrt-<host>-<YYYYMMDD-HHMMSS>.log`. A non-root shell (`user@host:~$`) is
refused, because `uci` and the configuration files it reads are root-only.
There is no pager to disable: the BusyBox shell prints the dump in one go.
Validated against OpenWrt 25.12.5 (aarch64) on the router named
`OpenWrtMx4300`: 956 lines across 39 packages, then the prompt returned.

**Full language reference**

The same reference is available in the application: **Tools → Scripts → ⓘ** opens it. It covers the terminal primitives (`send`, `wait`, `expect`, `capture`, `readline`, `getprompt`, `log`, `print`), user interaction (`ask`, `msg`), session management (`start`, `select`, `stop`, `split`, `unsplit`, `totab`, `towindow`), local commands (`run`), control flow (`set`, `goto`, `if_goto`), variable substitution, and the error rules.

**SecureCRT-inspired network examples**

Ten more bundled scripts cover workflows from the SecureCRT collections,
rewritten in this DSL rather than copied: `example-cisco-tdr-cable-test`
(runs and captures a TDR diagnostic for one interface),
`example-cisco-command-capture` (saves one command's transcript),
`example-cisco-rename-tab` (renames the open tab from the CLI prompt),
`example-cisco-bgp-summary`, `example-huawei-bgp-peers` and
`example-juniper-bgp-summary` (read-only BGP peer transcripts),
`example-oui-lookup` (offline MAC vendor lookup), and three guarded write
scripts — `example-cisco-global-config`, `example-cisco-dhcp-relay-update`
and `example-cisco-interface-description`. The write scripts stay in check
mode until you type the literal `APPLY`, write an audit transcript, and never
save the device configuration without a second confirmation. They are **not**
for production gear: verify them on a lab switch first.
`example-cisco-erase-device` is destructive: it requires the exact hostname
and a literal `ERASE` before erasing the startup configuration and reloading.
None of these scripts is attached to auto-run by default.

For structured, multi-device reports use the CLI instead:
`rustconn-cli report <kind>` runs one read-only `show` command on the selected
SSH connections and prints the parsed rows as a table, JSON or CSV. Kinds
include `inventory`, `cdp`, `arp`, `mac`, `vlan`, `interface-stats`,
`next-hop`, `eigrp-topology`, `eigrp-summary`, `switchport`, `merged-arp`,
`macs-by-vlan`, `document-device`, six `aireos-*` WLC collectors, and the
BGP collectors `cisco-bgp`, `huawei-bgp` and `juniper-bgp`. Use
`--tag`/`--group` or name connections directly; see `docs/CLI_REFERENCE.md`.
Reports need key-based SSH (stdin is closed, so a password prompt fails) and
Cisco-style command output; parsers ignore lines they do not recognise rather
than guessing.

**Deleting scripts**

- In the Scripts manager, the red **Delete** button in the editor deletes the selected script (list rows have no trash button).
- In Edit Connection → Automation → Auto-run Scripts (and in the group editor), each row has two buttons: the **trash** deletes the script from the library entirely, the **unlink** only detaches it from that connection or group.
- A connection or group that names a script this computer's library does not have (imported, team-synced, or deleted here) shows it as *id (not in this library)* and keeps it on save; it is not replaced by another script.
- Deleting always asks first, because it removes the file for every connection and group that runs it. The bundled `example-*` scripts are written back the next time the Scripts manager opens.

#### Sorting

- Alphabetical by default (case-insensitive, by full path)
- Drag-drop for manual reordering
- Click Sort button in toolbar to reset

### Favorites

Pin frequently used connections to a dedicated "Favorites" section at the top of the sidebar.

**Pin a Connection:**
- Right-click a connection → **Add to Favorites**
- The connection appears in the ★ Favorites group at the top of the sidebar

**Unpin a Connection:**
- Right-click the connection, either in the Favorites group or in its own group → **Remove from Favorites**
- The connection leaves the Favorites group and stays in its own group

Favorites persist across sessions. Pinned connections remain in their original group as well — the Favorites section shows a reference, not a move.

### Smart Folders

Smart Folders are dynamic, filter-based views that automatically group connections matching specific criteria. Unlike regular groups, Smart Folders don't move connections — they show a live, read-only list of matching connections.

**Create a Smart Folder:**

1. Click **+** in the **Smart Folders** sidebar section header, or right-click empty space in the connection list → **New Smart Folder**
2. Enter a name
3. Configure filter criteria (all filters use AND logic):

| Filter | Description | Example |
|--------|-------------|---------|
| Protocol | Match connections of a specific protocol | SSH |
| Tags | Connection must have ALL listed tags | `production`, `web` |
| Host Pattern | Glob pattern matched (case-insensitive) against the host **or** the connection name; a pattern without glob metacharacters also matches as a substring | `*.prod.example.com`, `prod` |
| Parent Group | Connections in a specific group | Production |

4. Click **Create**

**Custom Icons:**

Smart Folders support custom emoji icons displayed in the sidebar instead of the default 📁. Set the icon in the "Icon" field when creating or editing a Smart Folder, or via CLI:

```bash
rustconn-cli smart-folder create --name "Production" --icon "🏢" --protocol ssh
rustconn-cli smart-folder edit "Production" --icon "🚀"   # Change icon
rustconn-cli smart-folder edit "Production" --icon "none"  # Reset to default 📁
```

**Behavior:**
- Smart Folders appear in a dedicated sidebar section with a 🔍 icon
- Connections in Smart Folders are read-only (no drag-drop)
- Double-click a connection to connect (same as regular connections)
- Right-click a Smart Folder → **Edit** or **Delete**. **Delete** asks for confirmation and cannot be undone
- Empty filter criteria → empty result (not "match all")

### Dynamic Folders

Dynamic Folders generate connections automatically by executing a user-defined script. Unlike Smart Folders (which filter existing connections), Dynamic Folders create new connections from external data sources — cloud APIs, infrastructure tools, or custom scripts.

**Use Cases:**
- Import EC2 instances from AWS: `aws ec2 describe-instances --query ...`
- List Kubernetes nodes: `kubectl get nodes -o json | jq ...`
- Query Ansible inventory: `ansible-inventory --list | jq ...`
- Scan Proxmox VMs: custom API script
- Read from a CMDB or asset database

**Configure a Dynamic Folder:**
1. Create or edit a group
2. On the group dialog's **Dynamic** tab, switch on and expand **Dynamic Folder**
3. Leave **Source** on **Script** and enter the script command (executed via `sh -c`); **Proxmox VE** is described below
4. Optionally set:
   - **Working Directory** — where the script runs
   - **Timeout** — maximum execution time (default: 30 seconds)
   - **Refresh Interval** — auto-refresh period (leave empty for manual only)
5. Save

**Proxmox VE folders:** instead of a script, a dynamic folder can list the virtual machines and containers of a Proxmox VE host. A refresh logs in to the host over SSH and runs `pvesh get /cluster/resources --type vm`, which lists the guests of every node of the cluster; each guest becomes a connection named after it, such as `web (101)`, and the host itself one named after the node. In a cluster, every other node gets a connection too, reached through the host at its cluster address, and each node's connection sits in its sub-folder with its guests. A node's connection is an ordinary SSH connection: a refresh creates it when the node appears and deletes it when the node leaves the cluster, and in between leaves it as you edit it, so its startup command, credentials and automation stay. A connection deleted by hand comes back at the next refresh while its node is in the cluster. A node's connection is deleted only when the host read the cluster's node list (`/etc/pve/.members`) in full; when it could not, the refresh removes no node connection and shows a warning. Templates are skipped, and on a cluster each node gets a sub-folder.

- **Containers** open `pct enter <id>` on the host: a root shell, with no credentials of their own. A container on another node is reached through that node, which cluster nodes allow as root. Like Proxmox itself, the hop goes to the node's address in `/etc/pve/.members` (`ssh -t -o HostKeyAlias=<node> <address> ...`), since the host need not resolve the other nodes' names. When the cluster keeps the node's key in `/etc/pve/nodes/<node>/ssh_known_hosts` (Proxmox VE 8 and later), the hop checks it there, only reading that file, so it asks nothing. When the node's address is not known, the hop goes to the node's name, which must resolve on the host, and it still checks the key against that list: a key it lacks fails the hop with ssh's message instead of asking "yes/no" in the console.
- **Virtual machines** log in with their own user and password: set the user in the connection's `vm_user` variable (**Edit → Data → Local Variables**), or type it over `${vm_user}` in **Username** for a VM reached over SSH, and the password on the connection (**Password Source**). A refresh keeps both. How the VM is reached depends on what the host and this computer can see:
  - **over SSH through the host**, when the VM runs the QEMU guest agent and the host can open port 22 on one of the addresses it reports: the connection goes to that address with the host as its jump host, so it also gets SFTP and monitoring. Enable **QEMU Guest Agent** in the VM's **Options**, install `qemu-guest-agent` in the guest, then stop and start the VM (a reboot from inside does not add the agent's channel); `qm agent <id> ping` on the host tells whether it answers;
  - **over SSH directly**, when the host cannot open that port (the VM is on another VLAN, or a firewall is in between) but this computer can: the refresh tries the addresses from here, and the connection goes straight to the VM;
  - **on its serial console** otherwise: `qm terminal <id>` on the host (through the VM's node on a cluster), and RustConn wakes the console and types the user and password at its prompts. The VM needs a serial port with a login on it (`qm set <id> --serial0 socket`, then stop and start the VM, and a console on `ttyS0` in the guest); without a login the console stays blank. Press **Ctrl+O** to leave it;
  - a VM with none of these, no address to reach and no serial port, gets a connection that only says so and what to change; refresh the folder after changing it.
- **Limits of the SSH route:**
  - RustConn learns a VM's address only from its QEMU guest agent, and only IPv4 addresses. Without the agent, the VM gets its serial console.
  - The route is chosen at refresh time, from the host and from the computer that refreshes. If the VM gets a new address, or the network changes, refresh the folder. The first connection after a route change asks you to confirm it.
  - "Directly" means from this computer. Another computer that shares the folder keeps that route until it refreshes on its own.
- **Choose the routes** on the folder's **Dynamic** tab (Source **Proxmox VE**). Both are on by default; a refresh applies a change.
  - **SSH Through the Host** off: a VM is never opened with the host as jump host, only directly from this computer when it can reach the VM.
  - **Serial Console Fallback** off: a VM with no SSH route gets the connection that says what to change, instead of its serial console.
- **Credentials of the host** are set once on the folder: its SSH key (or agent), its stored password and its jump host reach the refresh, the node's connection and the containers, which inherit them; the serial consoles use the folder's key. `pvesh`, `pct` and `qm` need `root`.
- **A user other than root** works when it may use `sudo`. The refresh runs its commands through `sudo`: without a password when `sudo` asks for none, otherwise with the password stored on the folder, which it hands to `sudo` on its standard input (never on the command line). The consoles of containers and serial VMs then start with `sudo` too, and a rule answers its prompt once with the folder's password; the rule is gone after that prompt, or after 20 seconds, so no prompt inside the guest ever gets the host user's password. A serial VM's own password is then typed at its console, since the connection's password is the one `sudo` asks for. A container on another node is reached with root's cluster key, as for a root login. With a key and no stored password, `sudo` must ask for none. VMs reached over SSH need none of this.
  - **One password for both:** the password stored on the folder logs in over SSH (when no key does) and answers `sudo`, so the user's SSH and `sudo` passwords must be the same.
  - **Edits to the guests are not kept:** the `sudo` start of a console and its prompt rule are made by each refresh. Changes to a generated guest's startup command or automation are replaced; only its credentials and key stay (see *Editing a generated connection* below).
- **Login shell:** the refresh command is sent encoded and run with `sh`, so the login's own shell (bash, fish, csh) does not matter.
- **Host key:** the refresh only trusts a host key already in `known_hosts`, so the first refresh fails until the key is there. Connect to the host once over SSH (from a terminal, or a plain SSH connection in RustConn) and accept its key, then refresh.
  - **A changed key:** when the key of the host, or of a jump host on the way, differs from the one in `known_hosts`, the refresh shows **Host Key Changed**. Someone may be intercepting the connection, or the server was reinstalled: check the new fingerprint with the server's administrator before you continue. RustConn first asks the host for its key with `ssh-keyscan`, which trusts nothing, and checks that it is the key ssh received. The dialog shows the host, that key's algorithm and fingerprint, the fingerprint on record and the `known_hosts` file. **Replace Key and Retry** removes that host's old entry from that file (`ssh-keygen -R`, which keeps the previous contents as `known_hosts.old`), adds exactly the key shown (with the host name hashed if the old entry was hashed; the file keeps its permissions) and refreshes again; **Cancel** changes nothing. The retry is as strict as before: if the host now presents yet another key, the refresh fails again and the dialog shows that key. RustConn never accepts a key you have not confirmed.
    - **When the new key cannot be shown**, the dialog says why and offers **Remove Old Key and Retry** instead, which only removes the old entry; the retry then reports the key as not known yet, so connect to the host once over SSH, check the key it shows and accept it, then refresh. This happens for a host this computer does not connect to itself (the Proxmox host behind a jump host, or a jump host reached through another one), when `ssh-keyscan` is not installed, when the host does not answer it within a few seconds, and when the key it returns is not the one ssh received (ssh may reach the host another way, for example through a `ProxyJump` in your ssh configuration).
    - **When the key did not change:** if the key the host returns is the one already on record, RustConn says so and removes nothing.
    - **Still without a dialog:** other background SSH work (remote monitoring, the SFTP home lookup, the copy of a recording, the connection test, the tunnels of RDP, VNC, SPICE, WinRM and Web connections through a jump host, `run-script` and the CLI) still fails with ssh's message and needs `ssh-keygen -R <host>` by hand. A host key not seen before shows no dialog either.
- **Set it up** from **New Connection** (Ctrl+N): the **Proxmox VE** card asks for a folder name, the host, its SSH port and user, and an SSH key or a password (leave both empty for the SSH agent and your default keys). **Create Folder** creates the folder with those credentials and lists the guests at once. An existing group becomes a Proxmox folder on its **Dynamic** tab: switch on **Dynamic Folder**, set **Source** to **Proxmox VE** and fill in the host. From the CLI: `rustconn-cli dynamic-folder set "<group>" --proxmox-host <host> [--proxmox-port 22] [--proxmox-user root] [--proxmox-no-jump] [--proxmox-no-serial]`.
- **Refresh** on the folder in the sidebar, or `rustconn-cli dynamic-folder refresh "<group>"`, lists the guests again.

**Editing a generated connection:** a refresh deletes the folder's connections and creates them again from its output, so most changes made in **Edit** last only until the next refresh; the editor says so in a banner. The credentials stay: for each connection a refresh recreates (same id), it keeps the username (also one typed over a variable such as `${vm_user}`), password source, domain, SSH key and authentication and the connection's own variables wherever the output leaves them unset. Set the password, the key or the user there once. They are kept only while the connection keeps its host, port and protocol: if the output points it somewhere else, the refresh starts it with no credentials, so they never follow it to another machine.

**Script Output Format:**

The script must output a JSON array to stdout:

```json
[
  {
    "name": "web-01",
    "host": "10.0.1.10",
    "port": 22,
    "protocol": "ssh",
    "username": "admin",
    "group": "web-servers",
    "tags": ["production", "nginx"],
    "description": "Primary web server"
  },
  {
    "name": "db-master",
    "host": "10.0.2.5",
    "protocol": "ssh"
  }
]
```

**Required fields:** `name`, `host`

**Optional fields:**

| Field | Default | Description |
|-------|---------|-------------|
| `port` | Protocol default (22, 3389, 5900...) | Connection port |
| `protocol` | `ssh` | One of: `ssh`, `rdp`, `vnc`, `spice`, `telnet`, `mosh` |
| `username` | None | Login username |
| `group` | None | Sub-group path within the dynamic folder — a `/`-separated path (e.g. `web-servers/production`) that nests the connection under auto-created sub-folders of the dynamic folder. Sub-folders are reused across refreshes rather than duplicated, and blank path segments are ignored |
| `tags` | `[]` | Tags for filtering |
| `description` | None | Connection description |
| `protocol_config` | None | Full protocol configuration in the native RustConn shape (0.24.8+, issue [#410](https://github.com/totoshko88/RustConn/issues/410)). When present it is the base the connection is built from, so a script can set anything the connection editor can — an SSH `startup_command`, an `auth_method`, RDP display options, and so on — not just host/port/username. Its `type` tag (`Ssh`, `Rdp`, `Vnc`, `Spice`, `Telnet`, `Mosh`) decides the protocol and the default port; the `protocol` string is then only used to warn on a mismatch |
| `inherit_credentials` | `false` | When `true`, the connection takes its password from the dynamic folder (password source **Inherit**) and, for SSH, its key too when `protocol_config` does not set one, so credentials set once on the folder reach every generated connection |
| `icon` | none | Icon of the generated connection, as in the editor's **Icon** field: an icon name (`computer-symbolic`) or an emoji |
| `group_icon` | none | Icon of the sub-folder the entry lands in (the last segment of `group`). The first entry that names one sets it; a sub-folder that already has an icon keeps it |
| `offer_as_jump_host` | `true` | When `false`, the connection is not listed in the **Jump Host** pickers, like turning off **Offer as Jump Host** in the editor |
| `standalone` | `false` | Make an ordinary connection instead of a generated one: the first refresh that lists the entry creates it, later ones leave it as you edit it, and one removes it once the entry is no longer listed. Give the entry a `stable_id`, so a new name or address does not make it a different connection |
| `stable_id` | none | A stable identity such as a VM id. When set, the connection's id comes from it instead of from `name`, `host` and `protocol`, so a connection whose name, address or sub-folder changes is still the same connection |
| `jump_host` | none | The `name` of another entry in the same output to use as this SSH connection's jump host |
| `automation` | none | The connection's automation (expect rules and the rest of the **Automation** tab) in the native shape, e.g. `{"expect_rules": [{"pattern": "login: *$", "response": "admin\\n", ...}]}` |

**Full `protocol_config` example** (0.24.8+) — an SSH connection that always drops into a tmux session and authenticates via the agent:

```json
[
  {
    "name": "Demo US West 1 Worker 01",
    "description": "Worker node",
    "protocol": "ssh",
    "host": "demo-us-west-1-worker-01",
    "port": 22,
    "username": "adm_user",
    "group": "demo",
    "tags": ["tag:prod", "tag:us-west-1"],
    "protocol_config": {
      "type": "Ssh",
      "startup_command": "tmux new-session -A -s my-session",
      "auth_method": "agent"
    }
  }
]
```

The `protocol_config` object is the same tagged shape RustConn writes to its own config file, so the field names match the connection editor's options exactly. Fields you omit take their protocol default. The connection stays **read-only** like any dynamic entry, so the configuration is re-applied on every refresh rather than lost when the folder regenerates.

**Behavior:**
- Generated connections are **read-only** — they cannot be edited or moved manually
- Connections have stable IDs across refreshes (based on name + host + protocol hash)
- Invalid entries (empty name or host) are skipped with a warning
- The script's stderr is logged for debugging
- Non-zero exit code → error shown in sidebar tooltip

**Refresh:**
- **Manual:** Right-click the dynamic group → **Refresh Dynamic Folder**
- **Automatic:** If refresh interval is configured, the folder refreshes periodically

**CLI Commands:**

```bash
# List all groups with dynamic folders
rustconn-cli dynamic-folder list

# Show configuration and generated connections
rustconn-cli dynamic-folder show "AWS Servers"

# Create/update dynamic folder on a group
rustconn-cli dynamic-folder set "AWS Servers" --script 'aws ec2 describe-instances ...' --timeout 60

# Refresh (execute script and update connections)
rustconn-cli dynamic-folder refresh "AWS Servers"

# Remove dynamic folder and generated connections
rustconn-cli dynamic-folder remove "AWS Servers"

# JSON output for scripting
rustconn-cli dynamic-folder list --format json
```

**Example Scripts:**

```bash
# AWS EC2 instances (requires aws-cli)
aws ec2 describe-instances --query 'Reservations[].Instances[].{name:Tags[?Key==`Name`].Value|[0],host:PrivateIpAddress}' --output json

# Kubernetes nodes
kubectl get nodes -o json | jq '[.items[] | {name: .metadata.name, host: (.status.addresses[] | select(.type=="InternalIP") | .address), protocol: "ssh"}]'

# Simple static list from a file
cat ~/infrastructure/servers.json

# Proxmox VMs via API
curl -s -k "https://proxmox:8006/api2/json/nodes/pve/qemu" -H "Authorization: PVEAPIToken=..." | jq '[.data[] | {name: .name, host: .name, protocol: "spice"}]'
```

### Custom Icons

Set custom emoji or GTK icon names on connections and groups to visually distinguish them in the sidebar. The same mark also appears on the connection's session tabs in the tab bar — the glyph is drawn as text, the icon name is resolved through the active theme in full colour, and a connection without an icon (or with one the theme lacks) keeps its protocol icon. Editing the connection's icon updates its open tabs as well.

**Supported Icon Types:**

| Type | Example | How It Renders |
|------|---------|----------------|
| Emoji / Unicode | `🇺🇦`, `🏢`, `🔒`, `🐳`, `👨‍💻`, `1️⃣` | Displayed as text next to the name |
| GTK icon name | `starred-symbolic`, `network-server-symbolic` | Rendered as a symbolic icon |
| Font Awesome | `fa-brands-ubuntu-symbolic`, `fa-brands-aws-symbolic` | Rendered as a symbolic icon, bundled with RustConn |

Multi-codepoint emoji work as well — ZWJ sequences (`👨‍💻`, `❤️‍🔥`), regional-indicator flags, subdivision tag flags, and keycaps (`1️⃣`).

**Set a Custom Icon:**
1. Edit a connection or group
2. Press the button at the end of the **Icon** field and pick an entry, or type an emoji or GTK icon name into the field yourself
3. Save

The picker has three pages. **Icons** lists icon names for servers, devices, networks, storage and security, showing only the ones the active theme can draw; **Emoji** lists emoji suited to labelling machines and groups, from operating-system mascots to coloured dots; **Font Awesome** lists the brands set of Font Awesome Free, the logos of operating systems, clouds and vendors (`ubuntu`, `debian`, `windows`, `aws`, `docker`) that no icon theme has. These icons ship inside RustConn, so they draw the same under any theme and in Flatpak; their names are `fa-brands-<name>-symbolic`, and like other symbolic icons they take the theme's text colour. Type in the search field to filter the visible page by name or keyword (`wifi`, `linux`, `database`), and press Enter to take the first match. **More…** opens GTK's full emoji chooser, and **Clear** empties the field. The same button sits beside the **Icon** field of templates, Smart Folders, the connection wizard and Batch Edit, and previews the current value.

Leave the field empty to use the default icon (folder for groups, protocol-based for connections). While the field is empty the button shows a muted placeholder, and on the Finish step of the connection wizard that placeholder is the icon of the connection type you are creating.

Font Awesome Free is by Fonticons, Inc.; its icons are licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) (see `rustconn/assets/fontawesome/LICENSE.txt`).

> **Note:** If the active icon theme does not carry the GTK icon name you entered, RustConn falls back to the default icon (folder or protocol) instead of drawing empty space. Under Flatpak this is the usual case for exotic names: the GNOME runtime ships only the Adwaita theme, so a name you found in a host icon browser may not exist inside the sandbox. See the [Adwaita named icons list](https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/named-icons.html) for names that always resolve.

### Tab Title Format

Connections with the same name in different folders, such as `PVE` under every customer, open tabs that look alike. **Settings → Interface → Window → Tab Title** chooses what a connection's tab shows ([#597](https://github.com/totoshko88/RustConn/issues/597)):

| Option | Tab title |
|--------|-----------|
| **Connection name** (default) | `PVE` |
| **Parent folder / Connection name** | `Linux / PVE` |
| **Full folder path / Connection name** | `Customer1 / Linux / PVE` |
| **Connection name / Host name** | `PVE / 10.0.0.5` |

- The folders are the connection's place in the sidebar tree, outermost first. In a nested tree (`Customer1 / Linux / PVE`), **Parent folder** shows the innermost folder. Use **Full folder path** to see the customer.
- The host is the one the session connected to, with its `${…}` variables resolved. It is taken when the tab opens and again when the session reconnects in the same tab, so editing the connection's host does not retitle a tab still connected to the old one. A secret variable is never shown.
- A connection in no folder, or one without a host (Serial, Kubernetes), shows its name only. A Local Shell and a Quick Connect tab are not affected.
- The setting applies to every protocol and placement: a tab, the tab of a split view (named after the focused pane), a detached window and a cluster window's tabs.
- A tab group's `[GroupName]` label and the title markers (⇄, ◉, ⏺, ●REC) stay in front: `[ci] Customer1 / Linux / PVE`.
- A label typed in **Rename Tab…** is shown as typed, and renaming the connection keeps it. An empty field, or the connection's own name, goes back to the chosen option.
- The tab tooltip always starts with the full folder path, whichever option is chosen.
- Changing the setting, or renaming or moving a folder, retitles the open tabs at once. The sidebar keeps the plain names, and credential lookups are not affected.
- With **Show connection in window title** on, the window title follows the tab title, so it includes the folder or host as well.

### Tab Grouping

Organize open tabs into named groups with a visible `[GroupName]` prefix in the tab title.

**Assign a Tab to a Group:**
1. Right-click a tab in the tab bar
2. Select **Set Group…**
3. Pick an existing group from the pill buttons, or type a new group name
4. Click **Apply** or press **Enter** (Apply stays off while the name is empty)

The tab title changes to `[GroupName] ConnectionName` and the tooltip shows the group name.

**Remove from Group:** Right-click a grouped tab → **Remove from Group**

**Close All in Group:** Right-click a grouped tab → **Close All in Group** (with confirmation dialog)

**Close All Ungrouped:** Right-click any tab → **Close All Ungrouped** — closes everything that is *not* in a group, which is the quick way to clear scratch tabs while keeping your labelled sets.

**Monitor Mode:** Right-click any tab → **Activity Monitor ▸** and pick a mode — **Off**, **Activity**, **Silence** or **Command finished** — with the current one shown selected.

Groups are visual only, but a grouped tab does come back grouped after a restart through Session Restore: the snapshot records each tab's group alongside its title and reapplies it when the tab reopens. A saved workspace reapplies the group too, for Local Shell tabs.

Opening a [cluster](#clusters) assigns its member tabs to a group named after the cluster automatically, so the operations above work on a cluster without any setup.

### Renaming a Local Shell Tab

Every Local Shell tab is titled **Local Shell**, so two of them are told apart by nothing but the shell they run. Right-click a Local Shell tab → **Rename Tab…** to give it a name of your own — *build logs*, *tails*, *irssi*. The name becomes the tab title and is carried by the session from then on; a split pane header or a detached window picks it up the next time the session is placed there.

1. Right-click the Local Shell tab
2. Select **Rename Tab…**
3. Type a name, then click **Apply**

Leaving the field empty restores the default **Local Shell** name.

The label names the tab only — no connection is created, and nothing about the shell or its working directory changes.

The label is remembered across restarts with [Restore sessions on startup](#session-restore) (Settings → Interface): the snapshot stores the title each tab had, and the Local Shell reopens under it. It travels with a saved [workspace](#workspace-profiles) as well, since a workspace records the same title. Without either of those, the tab is gone at the next start along with every other session, and there is nothing left to name.

A tab with a saved connection can be relabelled the same way. The label names that tab only, and the [Tab Title](#tab-title-format) setting does not change it. Leaving the field empty gives the tab its connection's name back, in the chosen tab title format. To rename the connection itself, edit it, which keeps the sidebar, the history and every open tab in step.

---

## Productivity Tools

### Templates

Templates are connection presets that store protocol settings, authentication defaults, tags, custom properties, and automation tasks. When you create a connection from a template, all configured fields are copied into the new connection — including the template's icon.

**Manage Templates:** Menu → Tools → **Templates** (or `rustconn-cli template list`)

**Create Template:**
- **From scratch:** Open Manage Templates → click the **New Template** button (the plus in the header) → configure name, icon (pick a monochrome icon with the button beside the field, or type an emoji or icon name; an emoji that is neither is refused when you save), protocol, default settings
- **From existing connection:** not available in the GUI. Create the template from scratch, or use `rustconn-cli template`

**Use Template:**
- **From Connection Wizard (Ctrl+N):** Choose "Custom Command" → template grid shows your templates and predefined ones; click to fill command and name
- **From Quick Connect (Ctrl+Shift+Q):** Select a template from the dropdown — fields pre-fill the form
- **From Manage Templates:** Select a template → click **Use Template**
- **From CLI:** `rustconn-cli template apply "SSH Template" --name "New Server" --host "10.0.0.5"`

**Template Fields:** Protocol, Host/Port, Username/Domain, Password Source, Tags, Icon, Protocol Config, Custom Properties, Pre/Post Tasks, WoL Config.

**Predefined Templates:** RustConn ships with 39 built-in templates for common CLI tools that don't have dedicated protocol support. Kubernetes and Zero Trust (AWS SSM, Google Cloud IAP, Azure, Tailscale, Cloudflare Access, Teleport, Boundary, Hoop) are connection types of their own, so there is no template that reaches a host with `kubectl`, `aws ssm start-session`, `gcloud compute ssh`, `az ssh` or `tsh ssh`. Each template has a monochrome icon that follows the theme colour (a Font Awesome brand mark where Font Awesome has one, a symbolic theme icon otherwise), and a connection made from it keeps that icon. Placeholders such as `${container}` are filled from your variables when you connect, as in any Custom Command.

| Category | Templates |
|----------|-----------|
| Cloud CLI | AWS SSO Login, AWS S3, gcloud Login, Azure Login |
| Containers & VMs | Docker, Docker Compose, Podman, LXC/LXD, Incus, Distrobox, Toolbox, Multipass, Vagrant, Virsh Console, Proxmox VM, Proxmox CT |
| Remote Access | WireGuard+SSH, Teleport App, Cockpit, Mosh |
| Serial & Utilities | IPMI SOL, Picocom, Minicom, Redfish BMC, tmux, GNU Screen, htop, btop |
| Databases | PostgreSQL, MySQL, Redis, MongoDB |
| Remote Desktop | RustDesk, AnyDesk, Remmina, WinBox |
| Automation | Ansible, WoL+SSH, Nix Remote Build |

Click "More…" in the wizard grid to browse all predefined templates grouped by category. A search field at the top filters them by name, category and description, hides the categories with no match and shows **No Results** when nothing fits. Enter takes the first match, Down moves to it, and Escape clears the text before it closes the popover. Your own ZeroTrust templates (created via Manage Templates) appear first in the grid automatically. A template whose icon is a symbolic or Font Awesome name shows that icon in the grid, in the popover and in the Manage Templates list; templates saved with an emoji keep it, and nothing is converted when you open or save them.

**Keep Shell Open:** the Custom Command step, the connection editor and the template editor have a **Keep Shell Open** switch. When it is on, `sh` runs the command, then RustConn opens your `$SHELL` (or `/bin/sh` if unset or empty), so you can keep working in the tab; closing that shell closes the tab. When it is off (the default), the tab closes as soon as the command exits cleanly. The AWS SSO Login, AWS S3, gcloud Login and Azure Login templates turn it on, because they run once and return; psql, htop, tmux and the other tools that run until you quit them leave it off. Choosing a template in the wizard sets the switch from the template, and your own templates carry their own choice. The command is passed to the shell as a separate argument, so the usual `${...}` checks apply unchanged.

**Host, Port and Username for a template:** when the command of a Custom Command contains `${host}` (PostgreSQL, MySQL, Redis, MongoDB, WinBox, Cockpit and your own templates), the step shows a **Host** row and the value becomes the connection's host. `${port}` adds a **Port** row (the database templates open on their usual port) and `${username}` adds a **Username** row. The rows appear and disappear as the command changes. The values are pasted into the command as typed, so they must be plain: a host name or IP address of letters, digits, dots, hyphens, underscores and colons, and a user name of letters, digits, dots, hyphens and underscores, neither starting with a hyphen. Anything else, such as spaces, `;`, `$(...)` or `-o...`, is marked in red and **Next** stays off.

### Snippets

Reusable command templates with variable substitution. Snippets let you define frequently used commands once and execute them in any active terminal session with one action.

**Syntax:** Snippets use `${variable}` placeholders that are resolved at execution time.

```bash
# Service management
sudo systemctl restart ${service}

# Database backup
pg_dump -h ${host} -U ${user} -d ${database} > /tmp/${database}_backup.sql
```

**Variable Features:** Each variable can have a Name, Description (shown as hint), and Default Value (pre-filled when executing).

**Manage Snippets:** Menu → Tools → **Snippets** (or `rustconn-cli snippet list`). The list is ordered by name, A to Z, ignoring case. The drop-down next to the search field changes the order to **Date created** or **Date modified**, newest first; snippets with the same date fall back to name order. The search text and the chosen order are kept when you add, edit or delete a snippet. The choice lasts while the window is open and starts on **Name** next time. The terminal's right-click menu, the picker and `rustconn-cli snippet list` use the name order.
**Execute Snippet:** running a snippet is always started from the thing you want it to run *on*, never from the app menu. The menu belongs to the main window, so an entry there would fire against whatever session happened to be current — not necessarily the one you are looking at, and not a detached session window at all. Pick whichever of these matches what you have in front of you:

1. **Right-click inside the terminal** — up to five snippets appear inline for one-click use, and **Execute Snippet…** (with its key, **Ctrl+Shift+Z** by default) always follows them and opens the picker; with more than five snippets only **Execute Snippet…** is listed. **Ctrl+Shift+Z** works from the keyboard too and sends to the terminal that has focus Before 0.28.2 the default was Ctrl+Alt+E, which Emacs and other terminal programs use. A key you changed in Settings is kept as you set it, and one you never changed follows the new default; **Reset** in Settings, Interface, Keyboard Shortcuts brings back the default.
2. **Right-click a connection in the sidebar** → **Execute Snippet...** — connects first if needed, then opens the picker
3. **Menu → Tools → Snippets** → the ▶ button on a snippet's row
4. **Command Palette** (**Ctrl+P**) with the `!` prefix — type `!` to list snippets and run the one you pick. Because the palette belongs to the main window, it cannot be sure which terminal has your focus (a detached window or a split pane may), so a palette-launched snippet **always asks for confirmation first**, naming the snippet and that it goes to the focused terminal.

Any of them fills in variable values first if the snippet needs them and they cannot be resolved from [Global Variables](#global-variables).

**Save a selection as a snippet:** select text in a terminal, right-click and choose **Save Selection as Snippet…**. The snippet editor opens with the command pre-filled; you name and trim it before saving, so nothing is stored until you do — a selection that happens to contain a password never lands in the snippet store on its own.

**Global Variables Auto-Resolution:**

Snippet variables are automatically resolved from Global Variables (Menu → Tools → Variables) before execution. This means you can define common values once and reuse them across all snippets without manual input.

**Resolution order:**
1. **Global Variables** — if a `${VAR}` matches a defined global variable (including vault-backed secrets), its value is used automatically
2. **Snippet defaults** — if no global variable matches, the snippet's own default value is used
3. **Manual input** — if neither is available, the variable input dialog appears

If all variables are resolved automatically, the snippet executes immediately without showing any dialog.

**Example — zero-prompt snippet execution:**
```bash
# Snippet: sudo systemctl restart ${SERVICE_NAME}
# Global Variable: SERVICE_NAME = nginx
# Result: executes immediately → "sudo systemctl restart nginx\n"
```

**Example — partial resolution:**
```bash
# Snippet: pg_dump -h ${DB_HOST} -U ${DB_USER} -d ${database}
# Global Variables: DB_HOST = db.prod.internal, DB_USER = admin
# Result: dialog appears with DB_HOST and DB_USER pre-filled, only "database" needs input
```

**Organization:** Snippets support categories and tags for filtering.

#### Confirm Before Running

Some commands are not the kind you want to fire by accident — `rm -rf`, `mkfs`, a production deploy. Turn on **Confirm before running** in the snippet editor and RustConn asks once more, showing the exact command it is about to send, every time that snippet runs.

The setting is per snippet and off by default, so existing snippets keep running on a single action.

It covers every way a snippet can be started: the picker, the Execute button in the snippet manager, the variable-input dialog, the snippet entries in the terminal's right-click menu, and the Scripts menu of an embedded RDP session. Cancelling in the variable dialog's case keeps the values you typed, so you can correct a variable rather than start over.

**From the CLI:**

```bash
# Mark a snippet as needing confirmation
rustconn-cli snippet add --name "Wipe scratch disk" \
    --command "mkfs.ext4 /dev/sdb" --confirm

# Turn it on or off for an existing snippet
rustconn-cli snippet edit "Wipe scratch disk" --confirm false

# Running it prompts on a terminal; --force is required in a script
rustconn-cli snippet run "Wipe scratch disk" --execute --force
```

Without a terminal on stdin and without `--force`, `snippet run --execute` refuses rather than prompting into the void.

### Clusters

A cluster is a named set of connections you open together — a rack, a Kubernetes node pool, the three web servers behind one load balancer.

**Create a cluster:**
1. Menu → Tools → **Clusters**
2. Click **New Cluster** → enter a name → tick the member connections → **Create** (**Save** when editing an existing cluster)

You can also select several connections in the sidebar and use **Create Cluster** in the bulk-action bar.

**Auto-membership pattern:** instead of (or as well as) ticking members, enter a regular expression. Every connection whose name *or* host matches joins the cluster when it opens — `^prod-web\d+` collects `prod-web1`, `prod-web2`, … as you add them. The match is anywhere in the text unless you anchor it with `^`/`$`, and it is case-sensitive; start the pattern with `(?i)` to ignore case. The editor shows how many connections the pattern matches as you type, and the cluster list counts ticked and matched members together.

**Open a cluster:** Menu → Tools → **Clusters** → the ▶ button on the cluster's row. RustConn opens a tab for every member, whatever their protocol. A cluster of more than ten members asks before opening them all, so an over-broad pattern (`.` matches everything) cannot open every connection by accident. If any member's jump host no longer exists, RustConn asks once for the whole cluster before connecting those members without it.

**Every tab of an open cluster joins a tab group named after the cluster.** The tab reads `[ClusterName] ConnectionName`, so you can see at a glance which tabs belong together, and every [tab group](#tab-grouping) operation applies to the cluster:

- **Close All in Group** on any member closes the whole cluster
- **Close All Ungrouped** closes everything *except* your open clusters
- The tab switcher (**Ctrl+%**) shows the cluster name beside each member

**Open a cluster in its own window:** the button next to ▶ on the cluster's row (**Connect to cluster in a new window**) connects the same members, but gathers their tabs in a separate window titled after the cluster instead of the main window's tab bar, so a cluster can sit on another monitor or workspace. In that window, closing a tab ends its session and closing the window ends them all, after a confirmation when two or more sessions are still open; the button at the left of its header bar (**Move Tab to Main Window**, also Ctrl+Shift+M) hands the selected tab back to the main window without disconnecting it. Members shown by an external viewer cannot be moved and stay in the main window. Tabs in a cluster window carry no `[ClusterName]` prefix, since the window itself is the grouping. **Broadcast in a cluster window:** once the window holds two or more terminal tabs, a **Broadcast** toggle appears at the right of its header bar ([#436](https://github.com/totoshko88/RustConn/issues/436)). Turn it on with the toggle or **Ctrl+Shift+A** and what you type in any tab of the window goes to all of its terminal tabs; a banner names how many tabs receive it, and its **Stop** button, the toggle or Ctrl+Shift+A turns it off. Each cluster window has its own broadcast, separate from the main window's [Tab Broadcast](#tab-broadcast), so two clusters in two windows can take different commands. More than five tabs ask for confirmation first, and embedded RDP, VNC and SPICE tabs are left out. **Tile Tabs in a cluster window:** with two or more tabs, a **Tile Tabs** toggle appears in the header bar next to **Broadcast** ([#436](https://github.com/totoshko88/RustConn/issues/436)). It hides the tab bar and shows every tab at once in a balanced grid, with a narrow title over each tile that carries the tab's name and a mark when the session has ended. The tile you click or type in is the active one, and **Ctrl+Shift+W** closes it (the session ends and the other tiles are rebuilt): **Move Tab to Main Window**, Ctrl+Shift+M, closing a tab and **Broadcast** act on it, or on all tiles for the broadcast, exactly as they do on the selected tab. While the broadcast is on and three or more terminal tabs are tiled, each tile shows a **Broadcast** check: untick it to keep that tab out (it neither sends nor receives); the check stays until you tick it again, and the broadcast stops if fewer than two tabs are left. With two tabs there is no check, since the header-bar toggle already covers that case, and dropping to two puts every tab back in. Drag the dividers to resize tiles. When a tab joins, leaves or closes, the grid is built again with equal tiles, and when only one tab is left the window goes back to tabs. The toggle now reads **Show Tabs**; click it to return to the tab bar with every tab as it was. The mode is not remembered, so a window opens with tabs each time. This is a view, not a split: a cluster window still has no split view. A cluster window has no tab context menu, no split view, and no keyboard passthrough or F10 menu; to use those, move the tab back to the main window first (dragging a tab to another window's tab bar does not move it, and the tab returns to its window).

**Close a cluster:** either **Close All in Group** from any member tab, or the ■ button on the cluster's row in Clusters (**Disconnect all cluster sessions**).

Notes on the automatic group:
- The group name is the cluster's name exactly as written. Renaming a cluster affects the *next* time you open it, not tabs that are already open.
- A cluster whose name matches a group you created by hand merges into it — same name means same group, which is the rule two hand-labelled tabs already follow.
- You can override it per tab: **Remove from Group**, or **Set Group…** to move one member elsewhere. The tab stays part of the cluster for the Disconnect button either way.
- Groups are visual and session-scoped; they are not written to disk.

**Broadcast:** a cluster that opens in its own window has a **Tab Broadcast** toggle in that window's header bar (Ctrl+Shift+A), described above. In the main window, typing into several hosts at once is a split-view feature (see [Broadcast Input](#broadcast-input)) or a [Tab Broadcast](#tab-broadcast) of tabs you add by hand.

**Use cases:**
- Rolling out configuration changes across multiple servers
- Running the same diagnostic command on all nodes
- Opening and closing a whole environment as one unit

### Workspace Profiles

Workspace profiles save your current set of open connections (with tab order) as a named snapshot that you can restore later with one click. Unlike session restore (which works automatically on restart), workspaces are named and can be switched manually at any time.

**Save a workspace:**
1. Open the connections you want in the workspace
2. Menu → Tools → **Workspaces**
3. Click **Save Current** → enter a name → Save

**Open a workspace:**
1. Menu → Tools → **Workspaces**
2. Select the workspace → click **Open**
3. All connections from the workspace are connected simultaneously

A workspace also remembers the [split view](#split-view) layout of the active tab — the number of panels, their orientation, and the divider ratio (for example 30/70). Opening the workspace restores that layout instead of an even split.

**Use cases:**
- "Production" workspace with monitoring + DB + web servers
- "Development" workspace with staging servers + bastion
- Quick context switching between projects

Workspaces persist in `~/.config/rustconn/workspace_profiles.toml`. If a connection referenced by a workspace is deleted, the entry is automatically removed from the workspace.

### Port Knocking

Port knocking allows you to open firewall ports by sending a specific sequence of TCP/UDP packets before connecting. This works without any external tools — RustConn has a built-in implementation.

**Configure per-connection:**
1. Edit Connection → **Advanced** tab → **Connection Behavior** section
2. Enter the knock sequence in the **Port Knock Sequence** field
3. Format: `7000 8000/tcp 9000/udp` (space or comma separated, /tcp is default)

**How it works:**
- Before each connection, RustConn sends the knock sequence to the target host
- Each knock is a TCP connect attempt or UDP datagram (the SYN itself is the knock)
- After all knocks, a 200ms settle time allows the firewall to install its rule
- Then the normal connection proceeds (port check → connect)

**Timing defaults:**
- Inter-knock delay: 100ms
- Post-knock settle: 200ms

#### fwknop Single Packet Authorization (SPA)

Where a knock *sequence* can be replayed or observed by anyone watching the wire, SPA opens the firewall with a **single encrypted, authenticated UDP packet**. This is the same scheme `fwknopd` expects on the server side, implemented natively in RustConn — no `fwknop` client binary is needed, and it works inside the Flatpak sandbox.

**Configure per-connection:**
1. Edit Connection → **Advanced** tab → expand **Single Packet Authorization (fwknop)**, the row below the **Connection Behavior** section
2. Turn on **Enable SPA** and fill in the fields below

| Field | Meaning | Default |
|-------|---------|---------|
| **Rijndael Key** | AES-256-CBC passphrase (or base64) — must match the server's `KEY`/`KEY_BASE64`. Stored in your secret backend. | — |
| **HMAC Key** | HMAC-SHA256 key — must match the server's `HMAC_KEY`/`HMAC_KEY_BASE64`. Stored in your secret backend. Strongly recommended. | — |
| **Access** | The access request the server should honor, e.g. `tcp/22` or `tcp/22,tcp/443`. | `tcp/22` |
| **Destination Port** | UDP port the SPA packet is sent to. | `62201` |
| **Allow IP** | Which address the server opens for: **Source IP** (packet's own source, `0.0.0.0` in the request), **Resolve Public** (look up this machine's public IP first, like `fwknop -R`), or **Explicit**. | Source IP |

**How it works:**
- Before connecting, RustConn builds the SPA payload, encrypts it with AES-256-CBC (OpenSSL-compatible `Salted__` / EVP_BytesToKey key derivation), appends an HMAC-SHA256 digest, and sends it as one UDP datagram. A fresh random salt and timestamp make every packet unique.
- SPA runs only when both keys are set; otherwise it is skipped. It can be combined with a knock sequence, but on its own it is the more secure of the two.
- The keys never appear in the config file — only vault references are stored.
- Duplicating or pasting a connection copies both vault entries to the copy. If that fails, a toast says so and the copy has no keys until you enter them. Credential Transfer moves the entries to another backend, and switching SPA off in the editor removes them.

### Run Local Script

Runs a script from this computer on several hosts: a `.ps1` file in PowerShell on WinRM hosts, a `.rsc` session script in an interactive SSH session, any other file with bash on SSH hosts, and shows a result for each one. Right-click a connection, a group or a multi-selection (keep Ctrl/Shift+click selected rows; right-clicking one of them keeps the selection) → **Run Local Script…**, choose the file, and confirm. The **Hosts** row opens a checklist (**Select All**, **Deselect All**, then **Select**) to change the hosts without closing the window. The confirmation names how many hosts the script runs on and lists them under the question. The action has no default shortcut; bind one in **Settings → Interface → Keyboard Shortcuts**. A group includes its subgroups; connections that do not use SSH are left out. The same feature is available as [`rustconn-cli run-script`](CLI_REFERENCE.md).

**Available Scripts** opens a searchable list of everything the window can run: the read-only `multi-host-inventory.sh` example, any `.sh` or `.ps1` kept beside it, and every `.rsc` in the [script library](#scripting-rsc), the bundled examples included. Choosing one fills **Script File**; the field stays editable, and **Choose File** opens a file outside those folders. A `.rsc` file is parsed before the run, and a parse error appears under the field.

A `.rsc` script runs exactly as in [Tools → Scripts](#scripting-rsc), in one interactive SSH session per host, with the same login, jump hosts and password handling as a session. WinRM hosts are left out. A save question that names a local file (`Save … to …? Type yes, no, another path…`) is answered **yes** automatically: the run writes its own per-host log and the script's file is not used, so that question only gates the read. Every other visible `ask` question with the same text is answered once and that answer goes to every host that asks it, so one dialog can cover a fleet (the dialog names the host that asked first). A hidden question such as an enable password is asked for **each host**, so hosts with different privileged passwords work and one host's answer is never sent to another. The script's own `log` files are not written: each host's whole output goes to the run's output file and result list. A script that starts, selects, splits or moves sessions is refused, because a run has no window to drive. `.sh` and `.ps1` files behave as described below.

- The script reaches each host over stdin and runs under `bash`, as the login user. Nothing is saved on the host, and `bash` must be installed there. A `.rsc` script instead talks to the host's own CLI and needs whatever shell that device gives an SSH login.
- It is syntax-checked on the host first, so a script with a syntax error runs nothing. Commands inside it read an empty stdin, so a `read` prompt gets no answer. There is no terminal, so `sudo` needs passwordless rules.
- Each host connects like a session does: its options, jump hosts (including [fallback jump hosts](#fallback-jump-hosts)) and saved passwords. Hosts set to ask for a password at connect get a field each, and a host whose field is empty gets no password. With several such hosts, **Use One Password for All Hosts** replaces the fields with one that every one of them uses.
- WinRM hosts need the `pywinrm` Python library on this computer (`python3-winrm`, or `pip install pywinrm`; in Flatpak and Snap install `pywinrm` from [Components](#flatpak-components)) and a password, which is sent over NTLM. Through a jump host, or with a self-signed HTTPS certificate, turn on **Accept Invalid Certificates**. Stopping a run closes the remote shell, which can take up to 25 seconds. A table printed just before an explicit `exit N` can be lost; pipe it through `Out-String` first.
- A host whose key is not yet known is refused. Connect to it once normally and accept the key. A run never accepts a jump host's new key either: every jump host of a run must already be known, including the one closest to a WinRM host, and the ones past it when the WinRM tunnel sends that jump host's password. A jump host with no key of its own still offers `~/.ssh/id_*` and the agent's keys, unless a password is sent along the route. Three cases go through `ProxyJump` instead and follow your ssh configuration: a chain of several jump hosts whose first one has an SSH key of its own and that sends no password and uses no PKCS#11 provider, because only `ProxyJump` carries that key past the first jump host; a jump host address with anything but letters, digits and `.-_:@[]`, such as a comma-separated chain in the ProxyJump or SSH Proxy Jump field, which `ProxyJump` parses itself; and the jump hosts past the first of a WinRM tunnel that sends no password. In the GUI such an address takes `ProxyJump` only while the route needs no `ProxyCommand` of RustConn's own for another reason. With a password, a PKCS#11 provider or the first jump host's own key on the route, and always in the Flatpak, where every jump host is given RustConn's writable `known_hosts`, the address goes into that `ProxyCommand`, which a shell runs. The CLI keeps `ProxyJump` for it and sends no password along that route.
- **Connection failed** means SSH could not connect or log in, or the connection dropped. A script that exits with status 255 is reported as a failed script, like any other status.
- **Stop**, the time limit and a lost connection all stop the script on the host: it gets SIGTERM, then SIGKILL two seconds later, along with the processes it started. A command running as another user, such as under `sudo`, can outlive it, and so can anything that moved to its own session with `setsid`.
- Each finished host's output is written to `<config>/script-runs/<script>-<timestamp>/<host>-<short connection id>.log`, mode 0600; the folder and `script-runs/` are mode 0700, and the logs stay there until you remove them. The folder path is shown under the output.
- Output is kept up to 4 MiB per host, and scripts can be up to 1 MiB.
- When a run ends with hosts that did not succeed, the header offers **Re-run Failed**: it runs the same script with the same options on those hosts alone — including ones that never started — after the usual confirmation. The result list is replaced by the re-run's own. The offer lives in the open dialog only; close it and the run's record is gone.

### Read-only Network Tools

Four tools for working with a live session or a remote host without giving anyone a way to write back: read-only sharing, a read-only TFTP server, a remote file editor and script recording. They are in the terminal's right-click menu, the tab's right-click menu (addressed to that tab's session), the connection's context menu, and the command palette (**Ctrl+Shift+P**). In the connection menu, **Edit Remote File…** is available for any SSH connection (no live session needed), while **Share Session** and **Record Script…** appear when exactly one session of that connection is running. None is in the application menu, because each acts on a terminal and the app menu cannot promise which one. **Record Script…** is only in the terminal, tab and connection menus, not in the command palette: a palette command that targets "the focused session" could record the wrong host's commands into a file.

**Share Session (read-only).** Select a terminal tab, open the terminal or tab menu, and choose **Share Session (read-only)**. Before starting, the **Access** list offers **This computer only** (the default), one of the machine's IPv4 or IPv6 addresses, or **Internet — WebTransport in a browser**. A LAN link uses that interface's address and the relay binds only to it. The link is not one-time: it works for any number of viewers, as often as they like, until you stop sharing. A LAN link is plain HTTP, so other computers on the network can read what is shown, and the random token is its only protection. The token sits in the part of the link after `#`, which a browser does not send to the server, keep in a log or pass on in a `Referer` header; the page removes it from the address bar and sends it in a header. While a tab is shared its title starts with **◉** and its right-click menu offers **Stop Sharing**; closing the tab also stops the relay. Limits: 64 open connections, 8 live viewers (more get 503), 10 seconds to send a request. A viewer that falls behind gets a cleared screen and a short notice instead of a half-drawn one. **Copy Link** puts it on the clipboard; **Stop Sharing** ends the relay. The page is a real terminal (the vendored xterm.js), so colours, cursor addressing and full-screen programs such as `atop` render correctly instead of showing escape sequences. There is no input path and no upload; the token is compared in constant time, never logged and never written into the page. Asking for the stream without the token, or with a wrong one, returns 403; a token in the query string is not accepted. A share stops by itself after one hour (a toast says so; share again to continue), and a toast reports how many viewers are watching whenever that number changes. One relay runs at a time; starting another replaces the first.

*Internet mode.* **Internet — WebTransport in a browser** first asks whether it may contact public STUN servers (Google, `stun.l.google.com`, and Cloudflare, `stun.cloudflare.com`) for the address and port the internet sees. Those companies see this computer's IP address; no terminal data goes to them. Nothing is sent before you choose: **Look Up Public Address** contacts them, **Local Network Only** shares without any lookup (the link then reaches only the local network), and Cancel starts nothing. RustConn then serves a small HTTPS page over TCP-TLS and carries the terminal over WebTransport (HTTP/3 on QUIC/UDP). The dialog lists the discovered endpoints and builds an `https://…` link for the selected one; the token and the certificate pin live in the URL fragment. Open the link in a current browser (Chrome or Edge 100+, Firefox 125+, Safari 26.4+). *Trust model for a browser:* the page itself loads over TCP-TLS with the share's self-signed certificate, so the browser shows a certificate warning, and nothing can be checked until you accept it (trust on first use). After that, the WebTransport connection is pinned to the certificate by the SHA-256 in the link. Someone who sits between you and the sharer on that first load can serve a forged page. Its script can read the token and the pin from the link, join the real share as a viewer, and show you fake output. Before you accept, compare the certificate fingerprint the browser shows with the `fp=` value of the link, and send the link only over a channel you trust. The warning goes away only with a certificate from a public authority, which this share does not obtain. *Trust model for another RustConn:* **Join Shared Session…** never loads the page; it checks the pin from the link and sends the token only to a peer that holds that certificate. The link is then the one secret to protect. Another RustConn can open the same link instead: command palette → **Join Shared Session…**, paste it, and a read-only terminal window opens. That native viewer talks WebTransport directly and needs only the UDP port, not the page or its TCP port. Only output produced while connected is shown; there is no scrollback beyond the viewer window, input or upload. Closing the tab or window ends the view. Internet mode uses IPv4 and the public IPv4 STUN servers. Reachability depends on the router: an endpoint-independent (full-cone) UDP mapping or a forwarded UDP port works, and the browser page's TCP port must be reachable too. A restricted or symmetric NAT, CGNAT, and a local firewall that drops inbound traffic need a relay or firewall rules, which this mode does not configure. If the viewer times out, forward the TCP and UDP ports shown in the dialog on the router and allow them locally. The share has the same limits as the relay: 64 open connections, 8 live viewers, 10 seconds for the TLS handshake and request, 15 seconds per write, and a viewer that falls behind gets a terminal reset and a short notice. While the tab is shared its title starts with **◉**, its right-click menu offers **Stop Sharing**, and closing the tab stops the share.

**TFTP Server.** Command palette → **Start TFTP Server** → choose a folder, then the **Port** (6969, unprivileged, or 69, the standard) and the **Access** interface (loopback or one local IPv4/IPv6 address). The dialog reports the resulting address and offers **Copy Address** and **Stop Server**. Port 69 is privileged on Linux, macOS and FreeBSD. On Linux and macOS, when the bind is refused for lack of rights, the error is replaced by a **Start with Administrator Rights** offer: RustConn asks the system to authenticate the administrator once (`pkexec` on Linux, the standard prompt on macOS), and a small helper — the hidden `rustconn-cli tftp-bind` subcommand — opens **only the UDP port** and hands it back, so the TFTP server keeps running with your own permissions and root never reads the shared folder. Cancel, a dismissed prompt, a Snap or Flatpak build and platforms without a prompt keep the old message: run RustConn with the needed rights, grant `CAP_NET_BIND_SERVICE` on Linux, or keep 6969. It answers TFTP RRQ only, in octet mode, with `blksize`/`tsize` OACK and retransmission. Names resolve inside the chosen folder: a leading `/` means the folder itself (RouterOS requests `/file`), while `..`, NUL bytes and symlinks escaping the folder are refused. The chosen interface is the one a device must reach; with **This computer only** the server binds loopback. One server runs at a time and serves up to eight transfers at once; files over 32 MiB are refused. Choosing your home folder or a folder with `.ssh` in it shows a warning first, because the server gives any device that can reach it read access to everything inside. From a local terminal: `curl -sS tftp://127.0.0.1:<port>/<file> -o copy` (curl must be built with TFTP).

**Edit Remote File.** Select an SSH terminal tab → command palette → **Edit Remote File** → enter an absolute remote path → **Edit**. RustConn downloads the file into a temporary copy over `sftp` and opens it in your default text editor. Save it there, then press **Upload** in the RustConn dialog; **Cancel** discards the copy. Download and upload run in the background, so the window stays usable, and each transfer stops after 120 seconds.

If the upload fails, the edited copy is **not** deleted. The error dialog offers **Retry**, **Save a Copy…** and **Discard**; closing it with Escape keeps the copy in the temporary folder shown in the message.

The transfer uses the connection's own SSH settings: key file, jump host chain (including a group or global jump host), ProxyCommand, custom options and SSH agent socket. Agent and X11 forwarding and port forwards are not used for the transfer. Limits:

- Key or agent authentication only (`BatchMode=yes`). A password is never put on a command line or in a batch file, and the tool never asks for one.
- Host, user name and jump host entries that start with `-` or contain spaces or control characters are refused, so an imported connection cannot pass options to `sftp`.
- Files larger than 16 MiB are refused on download and on upload. Set `RUSTCONN_REMOTE_EDIT_MAX_BYTES` (bytes, between 1 MiB and 256 MiB) before starting RustConn to change the limit; the whole file is held in memory, and one transfer still ends after 120 seconds.
- Hosts without an SFTP subsystem (OpenWrt/Dropbear) fall back to legacy `scp -O`, but only when the server says it has no SFTP subsystem. A missing file or a refused login shows its own error. On the `scp` path the remote path may contain only letters, digits and `. _ / @ : + = , % -`; other paths are refused with an explanation.
- Cisco IOS and other devices with neither `sftp` nor `scp` are not supported.
- The temporary copy is private to you (mode 0600) and has a plain file name; the remote file name is not used as typed.

### Broadcast Input

Type once and have the keystrokes reach several terminals at the same time.

Broadcast is a property of a **split layout**, not of a cluster: whichever terminals share the active tab's split receive the input. That keeps the target set visible on screen — you are typing into exactly the panels you can see.

**Usage:**
1. Put the terminals side by side in a split layout (see [Split View](#split-view))
2. Focus one of the terminal panels
3. Press **Ctrl+Shift+B**, or click the broadcast toggle in the header bar
4. Type — the keystrokes are mirrored into the other terminal panels of that split
5. Press **Ctrl+Shift+B** again to stop

**Leaving a panel out.** While broadcast is on and three or more panels hold a terminal, each terminal panel shows a **Broadcast** check box at the right of its header. With two there is none: turning broadcast off does the same, and dropping to two panels puts every panel back in. Untick it to take that panel out of the broadcast: it stays on screen, receives nothing typed in the other panels, and what you type in it stays in it. Tick it again to bring the panel back. From the keyboard, the panel menu (**Shift+F10** or the **Menu** key in the panel) has the same **Broadcast** item. The choice belongs to the session, so it survives adding or closing other panels and switching broadcast off and on; a session that leaves the split (closed, removed from the split, moved to a window or into another split) is forgotten, and comes back included if it is placed in the split again. If the connection-name headers are switched off in Settings, the headers of terminal panels are shown for as long as broadcast is on so that the check boxes are reachable. Embedded RDP, VNC and SPICE panels get no check box.

The toggle only becomes available when the active tab's split holds at least two terminal sessions and a terminal panel has focus. Mirroring never targets an embedded RDP, VNC or SPICE panel — those are not terminals and receive their own input only.

Opening a [cluster](#clusters) is the quick way to get the members on screen; from there, split them and toggle broadcast. `Cluster` still carries a `broadcast_enabled` flag on disk for CLI compatibility; it does not affect the GUI.

**What is mirrored.** Only what you type or paste is sent to the other panels. Text that RustConn sends by itself (auto-login, expect rules, macros and snippets) goes to the one session it was meant for. The same holds for [Tab Broadcast](#tab-broadcast).

**Production sessions.** While broadcast is on, adding the first Production session to the split is refused with the toast "Turn off Broadcast before adding a Production session to this split." Turn broadcast off, add the session, and turn it on again to get the confirmation.

If the sessions live on separate tabs rather than in one split, use **Tab Broadcast** below instead.

### Tab Broadcast

Broadcast keystrokes to several sessions that each live on **their own tab**, rather than to the panels of one split. This is the equivalent of MobaXterm's MultiExec or iTerm2's "broadcast to a set of sessions".

Membership is explicit: you choose which tabs are in the broadcast set, one at a time. Nothing is broadcast to a tab you did not add.

**Usage:**
1. Right-click a terminal tab → **Add to Tab Broadcast**. Repeat for each tab you want in the set. A member tab shows a `⇄ ` marker in its title.
2. Once at least two tabs are members, the **Tab Broadcast** toggle appears in the header bar while a member tab is active. Turn it on with the toggle or **Ctrl+Shift+A**.
3. Type into any member tab — the keystrokes are mirrored to the other members. A tab that is **not** a member types only into itself, even while the broadcast is on.
4. Turn it off with the toggle, **Ctrl+Shift+A**, or the **Stop** button on the banner. While the broadcast is on, all three work from any tab, also one that is not in the set.

To remove a tab from the set, right-click it → **Remove from Tab Broadcast**. Dropping below two members turns the broadcast off automatically.

**Safety.** A group broadcast reaches tabs you cannot see all at once, so a mistyped command runs on every member. Two guardrails make the active state impossible to miss and hard to trigger by accident:

- While broadcast is on, a persistent banner across the top of the window names how many sessions receive input. It stays until you turn broadcast off.
- Enabling the broadcast on more than five sessions asks for confirmation first.

**Limits.** Only terminal sessions (SSH, Telnet, Serial, Kubernetes, MOSH, Zero Trust) participate; an embedded RDP, VNC or SPICE tab cannot be a broadcast target and is skipped even if added. Membership is session-only and is not saved across restarts. Closing a tab removes it from the set.

Tab Broadcast and the split [Broadcast Input](#broadcast-input) are independent: one mirrors across tabs, the other across the panels of a single split. Either can be on without affecting the other.

### Send Command

Send one command once to an explicit checklist of open terminal sessions and close. Choose **Tools → Send Command** in the main menu or in a connection's right-click **Tools** submenu, or press **Ctrl+Alt+E** (rebindable in Settings → Interface → Keyboard Shortcuts). The dialog lists every live terminal session (tabbed, split and detached), with embedded RDP, VNC and SPICE viewers and disconnected transcripts left out. Tick the targets, type the command and press **Send**. The command goes out once to the ticked sessions; the toast reports **Sent to N sessions** — that is delivery to the sessions, not proof that the remote command succeeded. Nothing is saved, and the dialog never turns on or changes Tab Broadcast.

**Confirmation.** Sending to more than one session, to any Production session, or a command flagged as dangerous always asks first. The confirmation shows the exact command and every target by name, with Cancel as the default and **Send** as the destructive action.

**Dangerous-command warning.** While you type, a warning row appears for a short list of high-confidence destructive shapes: recursive `rm`, `mkfs`/`wipefs`, `dd` writing to a `/dev` device, and shutdown or reboot commands (including `shutdown`, `systemctl`, `init` and common wrappers such as `sudo`, `env` and `sh -c`). The confirmation names the reason. The check is advisory, not a security boundary: it does not parse aliases, command substitutions, scripts or unknown tools, so you are still responsible for what you send. After a confirmed dangerous send, the app shows a warning toast and sends a desktop notification with the delivery count; the command text is not included.

### Command Palette

Open with **Ctrl+P** (connections) or **Ctrl+Shift+P** (commands).

A VS Code-style quick launcher with fuzzy search. Type to filter, then select with arrow keys and Enter.

| Prefix | Mode | Description |
|--------|------|-------------|
| *(none)* | Connections | Fuzzy search saved connections; Enter to connect |
| `>` | Commands | Application commands (New Connection, Import, Settings, etc.) |
| `@` | Tags | Filter connections by tag |
| `#` | Groups | Filter connections by group |
| `%` | Open Tabs | Fuzzy search open tabs by name; Enter to switch |
| `!` | Snippets | List saved snippets; Enter runs one after a confirmation |

With only `@` or `#` typed, the palette lists every tag or group (groups of any depth); pick one to narrow the list to its connections. Choosing a connection that already runs shows its session, as **Show Session** does in the sidebar; use the sidebar's **Open New Session** for a second one.

The palette shows up to 20 results with match highlighting. Results are ranked by fuzzy match score. In `%` mode, results include protocol type and tab group name for quick identification.

### Global Variables

Global variables allow you to use placeholders in connection fields that are resolved at connection time.

**Syntax:** `${VARIABLE_NAME}`

**Supported Fields:** Host, Username, Domain (RDP)

**Define Variables:**
1. Menu → Tools → **Variables**
2. Click **+** (Add Variable) in the header bar → a new expanded row appears with focus on the name field
3. Enter name and value
4. Optionally mark as **Secret** (value hidden, stored in vault)
5. Add a description for documentation purposes
6. Click **Save**

**Collapsible Rows:**

When you have many variables, each one is displayed as a collapsed row showing only its name. Click the expander arrow to reveal the full editing form. When you add a new variable, all existing rows collapse automatically so you can focus on the new entry.

**Duplicate Name Protection:**

Variable names must be unique (case-insensitive). If you try to save with duplicate names, the dialog highlights the conflicting entries in red and expands them — saving is blocked until you rename or delete the duplicates.

**Secret Variables:** Toggle visibility with the eye icon. Secret values are auto-saved to the configured vault backend on dialog save and cleared from the settings file.

**KeePass Custom Entry Path:**

When using KeePass/KeePassXC as the secret backend, secret variables can reference an existing entry in your KeePass database instead of the default `RustConn/rustconn/var/{name}` path:

1. Mark the variable as **Secret**
2. A **KeePass entry** field appears (only when KeePass backend is active)
3. Enter the full path to an existing entry, e.g., `Internet/MyRouter` or `Network/Switches/RADIUS`
4. The password is read from that entry's Password attribute at connection time

This avoids duplicating secrets — you can reuse entries already in your KeePass database. When a custom path is set, RustConn reads from the entry but never creates or overwrites it.

If the field is left empty, the default path `RustConn/rustconn/var/{name}` is used (created automatically on save).

**Vault Entry Name (Bitwarden, 1Password, Passbolt, Pass):**

When using Bitwarden, 1Password, Passbolt, or Pass as the secret backend, secret variables can reference an existing vault entry by its exact name:

1. Mark the variable as **Secret**
2. A **Vault entry** field appears (only when a non-KeePass backend is active)
3. Enter the exact name of an existing vault entry, e.g., `AD Credentials` or `Production DB`
4. Leave the password field empty — it will be fetched from the vault at connection time

**How it works:**
- At connection time, RustConn searches your vault for an entry matching the exact name (case-sensitive) and reads the password from it.
- Nothing is written back to the vault — the entry is treated as read-only.
- No credentials are stored locally on disk; only the reference (entry name) is persisted in settings.
- You do not need to enter the password in the variable dialog — the password field can be left blank.

This is the non-KeePass equivalent of "KeePass entry" — it allows reusing credentials already stored in your vault without duplicating them under the `rustconn/var/` namespace.

If the **Vault entry** field is left empty, RustConn uses the default key `rustconn/var/{name}` (Bitwarden item named `RustConn: rustconn/var/{name}`). In that case, you must enter the password value, which will be saved to the vault once on creation.

**Example:**
```
Variable: PROD_USER = admin
Variable: PROD_DOMAIN = corp.example.com
Variable: RADIUS (secret, KeePass entry: Network/RADIUS_Secret)

Connection Username: ${PROD_USER}  →  admin
Connection Domain: ${PROD_DOMAIN}  →  corp.example.com
Connection Password Source: Variable → RADIUS  →  reads from KeePass entry "Network/RADIUS_Secret"
```

**Tips:**
- Variable names are case-sensitive
- Undefined variables remain as literal text
- Combine with Group Credentials for hierarchical credential management

**Built-in variables (no definition needed):**

Some `${...}` names resolve without being defined in the Variables dialog. They
are handy for tokens, banners and per-connection log lines:

| Variable | Expands to |
|----------|-----------|
| `${DATE_Y}` | Local year (e.g. `2026`) |
| `${DATE_M}` / `${DATE_D}` | Local month / day, zero-padded |
| `${TIME_H}` / `${TIME_M}` / `${TIME_S}` | Local hour (24h) / minute / second, zero-padded |
| `${TIMESTAMP}` | Seconds since the Unix epoch |
| `${CWD}` | RustConn's working directory — makes a script log path absolute without a literal OS path |
| `${ENV_NAME}` | Value of the `NAME` environment variable (empty if unset) — note the underscore, `${ENV_HOME}`, since a `${...}` reference cannot contain a colon |

A variable you define yourself with one of these names shadows the built-in. These
resolve everywhere `${...}` substitution runs — connection fields, Expect
responses, custom commands and variable values — but not in the session-log Log
Path template, which has its own `${date}` / `${time}` set (see
[Session Logging](#session-logging)).

**Using Variables as Password Source (shared credentials):**

To reuse the same credentials across multiple connections (e.g., one Active Directory account for many RDP sessions):

1. Create a secret variable in **Tools → Variables** (e.g., `AD_PASSWORD`, mark as Secret)
2. In the **Vault entry** field, type the exact name of your existing Bitwarden/1Password/Passbolt/Pass entry (e.g., `AD Credentials`)
3. Leave the password field empty — RustConn will fetch it from the vault at connect time
4. In each connection dialog → **Password** dropdown → select **Variable**
5. Choose your secret variable from the dropdown that appears

All connections that reference the same variable share the credential — change it once in your vault, all connections pick up the updated value. Nothing is duplicated or written back to the vault.

The "+" button next to the dropdown opens the Variables manager directly if you have not created any secret variables yet.

> **Note:** If you do not have an existing vault entry (and want RustConn to manage the secret for you), leave the "Vault entry" field blank and enter the password directly. It will be stored under `rustconn/var/{name}` in your vault.

### Password Generator

Menu → Tools → **Password Generator**

Features: Length (4-128 characters), character sets (lowercase, uppercase, digits, special, extended), exclude ambiguous (0, O, l, 1, I), strength indicator with entropy, crack time estimation, copy to clipboard.

### Wake-on-LAN

Wake sleeping machines before connecting by sending WoL magic packets.

**Configure WoL for a connection:**
1. Edit connection → **Advanced** tab → **Wake-on-LAN** → switch on **Enable WOL**
2. Enter the **MAC Address** (e.g., `AA:BB:CC:DD:EE:FF`), or fill it from the local ARP cache with the button beside it
3. Optionally set the broadcast address, UDP port (default 9) and **Wait Time** before connecting
4. Save

**Send WoL from sidebar:** Right-click connection → **Wake-on-LAN**. After sending, RustConn polls the host (every 5s for up to 5 minutes) and auto-connects when online.

**Auto-WoL on connect:** If a connection has WoL configured, a magic packet is sent automatically when you connect (fire-and-forget).

**Standalone WoL dialog:** Menu → Tools → **Wake-on-LAN...**

All GUI sends use 3 retries at 500 ms intervals for reliability.

### Network Scan

Menu → Tools → **Network Scan** (also in the command palette) finds the hosts of an IPv4 range that answer on the ports RustConn connects to: SSH (22), RDP (3389), VNC (5900), Telnet (23), plus HTTP (80) and HTTPS (443).

Enter the range in any of these forms and press **Scan** (or Enter):

| Form | Example |
|------|---------|
| Network with a prefix length | `192.168.1.0/24` |
| Network with a netmask | `192.168.1.0/255.255.255.0` |
| First and last address | `192.168.1.10-192.168.1.50` |
| First address and last octet | `192.168.1.10-50` |
| Single address | `192.168.1.10` |

The field is pre-filled with a `/24` around this machine's own address. For a network, the network and broadcast addresses are skipped. A scan covers at most 65,536 addresses (a `/16`).

Hosts appear as they answer, sorted by address, with their open ports. Each host has one button per protocol found — **SSH**, **RDP**, **VNC**, **Telnet** — that adds a connection named after the address at the top level of the connection list; rename it and fill in the user name from there. **Stop** ends a running scan and keeps what was found.

The scan is a plain TCP connection attempt, so it needs no special permission. A host counts as present when a scanned port accepts or actively refuses the connection; a host whose firewall silently drops all six ports is not listed. Scan only networks you own or are authorised to scan: many networks treat an unrequested scan as an attack.

### Connection History

Menu → Sessions → **Connection History** (or **Ctrl+H**, or the clock button in the sidebar's bottom toolbar)

- Search and filter past connections by name, host, protocol, or username
- Connect directly from history
- Delete individual entries or clear all history

### Connection Statistics

Menu → Sessions → **Statistics** (or **Ctrl+Shift+I**)

Tracks: total connections, success rate, connection duration (average/total), most used connections, protocol breakdown, last connected timestamps. Use **Reset** to clear all statistics.

### Remote Monitoring

MobaXterm-style monitoring bar below SSH terminals showing real-time system metrics from remote Linux hosts, including OpenWrt and other BusyBox-based systems, and from MikroTik RouterOS devices. Completely agentless — no software needs to be installed on the remote host. On Linux, RustConn parses `/proc/*` and `df` output over a separate SSH connection; on RouterOS, whose SSH runs its own console instead of a POSIX shell, it reads `/system resource` and `/interface` and the bar switches to that command set automatically on first contact. Monitoring runs for SSH connections only; Telnet, Kubernetes and other session types have no monitoring bar. It displays metrics only, with no thresholds, alerts or actions.

**Monitoring Bar:**
```
[CPU: ████░░ 45%] [RAM: ██░░ 62%] [Disk: ██░░ 78%] [1.23 0.98 0.76] [↓ 1.2 MB/s ↑ 0.3 MB/s] [Ubuntu 24.04 (6.8.0) · x86_64 · 15.6 GiB · 8C/16T · 10.0.1.5]
```

**Displayed Metrics:**

| Metric | Source | Details |
|--------|--------|---------|
| CPU usage | `/proc/stat` (Linux), `/system resource cpu-load` (RouterOS) | Percentage with level bar; delta-based on Linux, reported directly on RouterOS |
| Memory usage | `/proc/meminfo` (Linux), `/system resource` (RouterOS) | Percentage with level bar; swap in tooltip (Linux only) |
| Disk usage | `df -Pk` (Linux), `/system resource` HDD space (RouterOS) | Root filesystem; on OpenWrt this is the writable overlay at `/` (read-only `/rom` is ignored); all mount points in tooltip |
| Load average | `/proc/loadavg` | 1, 5, 15 minute values; not available on RouterOS (shown as N/A) |
| Network throughput | `/proc/net/dev` (Linux), summed `/interface` byte counters (RouterOS) | Download/upload rates (auto-scaled) |
| System info | One-time collection | Distro/version, kernel, arch, RAM, CPU cores, IP (RouterOS reports version, board and architecture) |

**Enable Monitoring:**
1. Open **Settings** (Ctrl+,) → **Monitoring** page → **General** group
2. Toggle **Enable monitoring**
3. Configure polling interval (1–60 seconds, default: 3)
4. Select which metrics to display in the **Visible Metrics** group

**Per-Connection Override:** Edit connection → **Advanced** tab → **Remote Monitoring** section → **Enable Monitoring**:

- **Use global setting** (the default) — the connection follows the global switch above.
- **Enabled** — monitoring runs for this connection even when the global switch is off.
- **Disabled** — monitoring never runs for this connection, and no monitoring SSH session is opened.

Before 0.22.13 this was an on/off switch, and saving a connection in the editor stored **Enabled** whenever it was on, so such connections keep monitoring after the global switch is turned off. To make them follow the global switch again, use **Settings → Monitoring → Reset Per-Connection Overrides**, which shows how many connections set their own value before anything changes, or run `rustconn-cli monitor reset --all`. A polling interval set for one connection with `rustconn-cli monitor enable --interval` is kept by both the editor and the reset.

**Requirements:** A Linux host with `/proc` and a POSIX `df` (BusyBox `df`, as on OpenWrt and EdgeOS, is supported), or a MikroTik RouterOS device (detected automatically from its SSH console). No agent installation needed. Works with SSH connections. Other network appliances (Cisco IOS, Junos) are neither Linux nor RouterOS and are not supported — use a snippet or an SNMP monitor for those.

**Host keys:** the monitoring connection trusts only a host key that is already in `known_hosts` (`StrictHostKeyChecking=yes`, on every jump host too), and it starts only once the session's terminal is connected, never while `ssh` is still asking whether to trust a new host. It therefore never records a key you have not accepted. When it finds no known key (for example, the session's own custom options point `ssh` at another `known_hosts` file), monitoring fails without asking and the failure goes to the log.

### Missing Client Programs

Several protocols run an external program: `telnet` for Telnet, `picocom` for Serial, `mosh` for MOSH, `kubectl` for Kubernetes, `remote-viewer` for SPICE, `evil-winrm` for WinRM, Midnight Commander (`mc`) for SFTP in mc mode, and the `pywinrm` Python library for `.ps1` scripts in [Run Local Script](#run-local-script). When the program is not installed, RustConn shows an **Install** dialog instead of opening a tab that fails at once.

- **Native Linux:** the dialog names the missing program and the command that installs it with your distribution's package manager (`apt`, `dnf`, `pacman` or `zypper`, read from `/etc/os-release`; `gem install --user-install` for `evil-winrm`). **Copy** puts the command on the clipboard: RustConn never runs it. On RHEL and its rebuilds (Rocky, AlmaLinux, CentOS) the package may be in EPEL or a vendor repository rather than the base repositories, so the dialog names the package in a note instead of giving a command. A program on the [native managed allow-list](#native-linux-managed-installs) gets an **Install in RustConn** button, which opens Components.
- **macOS:** with Homebrew installed, the `brew install` command where Homebrew has the program (for example `telnet`, `picocom`, `mosh` and `mc`), otherwise a note.
- **Flatpak and Snap:** the package manager of the host cannot be reached from the sandbox, so the dialog shows a note, for example to install the program on the host. A program that Components can download gets a **Components** button. Both packages already include `telnet`, `picocom` and `mc`; `evil-winrm` is installed on the host for the Flatpak (see [WinRM](#winrm-windows-powershell)), and the Snap cannot run it at all. Neither package includes `mosh`, see [MOSH](#mosh-protocol).
- **Open** opens the section of this guide about the program in your browser. A release build, which every package is, opens the guide at the tag of its version (for example `v0.27.0`), so the section describes the release you run; a debug build opens the guide on the `main` branch, which can already describe a newer release. **F1** (Menu → **Help**) and the **User Guide** link of the About dialog always open the guide on `main`.

Cancel, then connect again once the program is installed. When a group connect starts several connections that need the same program, one dialog is shown. In **Settings → Connection → Clients** a missing program has an **Install…** button that opens the same dialog, or Components where it can download the program.

### Flatpak Components

**Available in the Flatpak and the Snap, and on native Linux (x86_64 and aarch64)**

Menu → **Components**. The entry is not shown where managed installs are not available (macOS).

Download and install additional CLI tools from inside RustConn (in the Flatpak and the Snap this is the only way to get them; on native Linux see [Native Linux managed installs](#native-linux-managed-installs) for the shorter list):

**Zero Trust CLIs:** AWS CLI, AWS SSM Plugin, Google Cloud CLI, Azure CLI, OCI CLI, Teleport, Tailscale, Cloudflare Tunnel, HashiCorp Boundary, Hoop.dev

**Password Manager CLIs:** Bitwarden CLI, 1Password CLI, Proton Pass CLI

**Container Orchestration:** kubectl

**Remote Scripts:** pywinrm, for `.ps1` scripts on WinRM hosts with [Run Local Script](#run-local-script)

**Features:** One-click Install/Remove/Update, progress indicators with cancel support, automatic PATH configuration.

**Integrity checks:** every download is HTTPS-only, but not every component is verified against a hash.

- Verified (pinned or vendor-published SHA256, the install fails on a mismatch): Teleport, Tailscale, HashiCorp Boundary, Hoop.dev, Bitwarden CLI, Proton Pass CLI, kubectl.
- Not verified (no hash is published for the "latest" download): AWS CLI, AWS SSM Plugin, Google Cloud CLI, Cloudflare Tunnel, 1Password CLI. RustConn logs a warning and the dialog marks these rows **Unverified**.
- Installed with `pip`, without hash pinning (also marked **Unverified**): Azure CLI, OCI CLI, pywinrm.

Programs outside this list are not installed by RustConn: FreeRDP is not offered as a download, and KeePassXC and `remote-viewer` come from your system. TigerVNC (x86_64 only) and `evil-winrm` are the protocol clients in the native Linux allow-list (see [WinRM](#winrm-windows-powershell)).

**Installation Location:** `~/.var/app/io.github.totoshko88.RustConn/cli/` in the Flatpak, `$SNAP_USER_DATA/cli/` in the Snap, `~/.local/share/rustconn/cli/` (or `$XDG_DATA_HOME/rustconn/cli/`) on native Linux

#### Native Linux managed installs

On a native Linux package the Components dialog offers a smaller allow-list: Teleport, HashiCorp Boundary, Hoop.dev, Bitwarden CLI, Proton Pass CLI, kubectl, `evil-winrm`, and TigerVNC on x86_64. These are the components whose download has a pinned or vendor-published SHA256. Everything else stays out: the `SkipLatest`/`None` components (AWS CLI, AWS SSM Plugin, Google Cloud CLI, Cloudflare Tunnel, 1Password CLI, Azure CLI, OCI CLI, pywinrm), Tailscale (it needs its system daemon) and the SSM plugin `.deb`.

**evil-winrm (a Ruby gem).** RustConn never installs Ruby. **Install** checks first that the system has Ruby 2.7 or newer, the `gem` command, a C compiler, `make` and Ruby's development files (`ruby.h`), because some of the gem's dependencies are compiled; if something is missing, the dialog says what and gives the command for your distribution (for example `sudo apt install ruby-full build-essential libreadline-dev`). Then the pinned gem file (4.1) is downloaded from rubygems.org and checked against its SHA256 before RubyGems runs, and RubyGems installs it and its dependencies into a private gem home under `<install location>/evil-winrm/`, so your own gems are not touched. Those dependencies are not pinned, so the row carries the **Unverified** badge. A small launcher in `evil-winrm/bin` is on the `PATH` RustConn gives its sessions, and **Uninstall** removes the whole folder. The Flatpak keeps using the copy on the host, and the Snap cannot run it.

- **System first.** A managed copy is used only when the system has no such tool. Settings → **Clients** labels each row **System** or **RustConn**, so you can see which copy a session will run.
- **Consent before download.** Install and Update show the URL, version, size and checksum status. A version or size that is not known before the download is shown as **unknown**. A vendor-published checksum is fetched from the vendor at install time: it catches a corrupted or truncated download, not a compromised vendor.
- **Safe updates and removal.** Update downloads and verifies the new version before replacing the old one, so a failed download or a bad checksum leaves the installed version untouched. **Remove** works for every managed install.
- **No package manager.** RustConn never runs `sudo`, `pkexec`, `apt`, `dnf` or any other package manager; it only writes inside its own user data directory.

### SSH Tunnel Manager

Standalone window for managing SSH port-forwarding tunnels that run independently of terminal sessions. Unlike per-connection port forwarding (which requires an active SSH terminal tab), standalone tunnels run in the background as headless `ssh -N` processes.

**Open:** Menu → Tools → **SSH Tunnels** or **Ctrl+T**

**Create a Tunnel:**
1. Open SSH Tunnel Manager (Ctrl+T)
2. Click **Add Tunnel** (+ button or the button on the empty state page)
3. Enter a name (e.g., "MySQL prod", "SOCKS proxy")
4. Select an existing SSH connection — the tunnel inherits host, port, username, SSH key, jump host, and credentials from this connection
5. Add one or more port forwarding rules:

| Direction | SSH Flag | Example | Description |
|-----------|----------|---------|-------------|
| Local (`-L`) | `-L 3306:db.internal:3306` | Forward local port 3306 to `db.internal:3306` through the tunnel |
| Remote (`-R`) | `-R 9000:localhost:3000` | Expose local port 3000 on the remote server's port 9000 |
| Dynamic (`-D`) | `-D 1080` | SOCKS proxy on local port 1080 |

6. Optionally enable **Auto-start** (tunnel starts when RustConn launches) and **Auto-reconnect** (tunnel restarts if the SSH process exits unexpectedly)
7. Click **Save**

> **Bind address:** the rules you write here are passed to `ssh` exactly as typed, so they follow OpenSSH's `GatewayPorts` setting (default `no`, loopback only), like a hand-typed `ssh -L` or `-D`. With `GatewayPorts yes` in `~/.ssh/config` they listen on all interfaces. The tunnels RustConn creates for itself (jump hosts for RDP/VNC/SPICE, the browser SOCKS proxy) are always bound to `127.0.0.1`.

**Manage Tunnels:**

The tunnel manager window shows two groups:
- **Active** — currently running tunnels with a stop button
- **Stopped** — idle tunnels with a start button

Each tunnel row displays the connection name, forwarding summary (e.g., "L 3306→db:3306, D 1080"), and status. Click the toggle to start or stop a tunnel. Use the edit (pencil) and delete (trash) buttons to modify or remove tunnels.

**Tunnel Options:**

| Option | Description | Default |
|--------|-------------|---------|
| Auto-start | Start this tunnel automatically when RustConn launches | Off |
| Auto-reconnect | Restart the tunnel if the SSH process exits unexpectedly | Off |
| Enabled | Disabled tunnels are skipped by auto-start | On |

**Use Cases:**
- Access a database behind a firewall: `L 3306:db.internal:3306` → connect your DB client to `localhost:3306`
- SOCKS proxy for browsing through a remote network: `D 1080` → configure browser to use `localhost:1080`
- Expose a local dev server to a remote machine: `R 8080:localhost:3000`
- Persistent tunnels that survive terminal tab closes — the tunnel keeps running until you stop it or quit RustConn

#### Visual Tunnel Builder (Wizard)

The Visual Tunnel Builder is a 3-step wizard dialog that guides you through creating or editing SSH tunnels. It replaces the previous flat dialog with a structured workflow and a visual path diagram showing the tunnel chain.

**Open:** From the SSH Tunnel Manager window (Ctrl+T), click **Add Tunnel** to create a new tunnel, or click the **Edit** (pencil) button on an existing tunnel.

**Step 1 — Connection & Name:**
- Enter a tunnel name (1–128 characters)
- Select an SSH connection from the dropdown (filter by typing in the search field)
- If the selected connection has a jump host configured, the bastion is shown automatically on the path diagram
- Optionally override the jump host by selecting a different SSH connection as the bastion
- If no SSH connections exist, a prompt offers to create one
- The visual path diagram updates in real time: **localhost → bastion → target**

**Step 2 — Port Forwards & Options:**
- Add port forwarding rules using the **Add Forward** button (up to 20 rules per tunnel):

| Direction | Fields | Example |
|-----------|--------|---------|
| Local (`-L`) | Local port, remote host, remote port | `L 3306 → db.internal:3306` |
| Remote (`-R`) | Local port, remote host, remote port | `R 9000 → localhost:3000` |
| Dynamic (`-D`) | Local port only | `D 1080 (SOCKS)` |

- Each rule is shown as a collapsible row with a dynamic summary title
- Port validation: 1–65535 required; ports below 1024 show a privilege warning
- Remote host is required for Local and Remote directions
- Toggle **Auto-start** (tunnel starts with RustConn) and **Auto-reconnect** (restart on unexpected exit)
- The path diagram reflects the current configuration

**Step 3 — Review & Confirm:**
- Full visual path diagram with status indicators (in edit mode: Running, Starting, Failed, Stopped)
- Summary of all configured parameters
- Monospace SSH command preview showing the exact `ssh` command that will be executed (e.g., `ssh -N -L 3306:db:3306 -J bastion user@target -p 22`)
- **Copy** button copies the SSH command to clipboard (toast confirms "Copied")
- If no port forwarding rules are configured, an info message is displayed
- Click **Create** (new tunnel) or **Save** (editing) to finish

**Status Indicators (Edit Mode):**

When editing an existing tunnel, the path diagram shows the current tunnel status:

| Status | Visual |
|--------|--------|
| Running | Green nodes with animated connection line |
| Starting | Yellow/warning nodes with pulsing animation |
| Failed | Red/error nodes with error tooltip |
| Stopped | Dimmed/inactive nodes |

**Difference from Per-connection Port Forwarding:**

| Feature | Per-connection (SSH tab) | Standalone Tunnel Manager |
|---------|--------------------------|---------------------------|
| Lifecycle | Tied to terminal session | Independent background process |
| Terminal | Opens a terminal tab | No terminal (headless `ssh -N`) |
| Management | Configured per-connection | Centralized in Tunnel Manager |
| Auto-start | No | Yes |
| Auto-reconnect | No | Yes |

---

## Settings

Access via **Ctrl+,** or Menu → **Settings**

The settings dialog uses `adw::PreferencesDialog` with built-in search, which matches a row's title and subtitle (the subtitles of a few rows also name common synonyms, such as bastion or proxy for the global jump host). Settings are organized into 6 pages:

| Page | Icon | Contents |
|------|------|----------|
| Terminal | `utilities-terminal-symbolic` | Terminal, Local Shell, Session Logging, Highlight Rules |
| Interface | `applications-graphics-symbolic` | Appearance, Sidebar, Remote Viewer Toolbar, Window, Connections, Startup, System Tray, Session Restore, Maintenance (Backup, Restore, Debug Logging), Keyboard Shortcuts |
| Secrets | `channel-secure-symbolic` | Secret backends + App Lock |
| Connection | `network-server-symbolic` | Network (global jump host) + File Transfer (SFTP via mc) + Tunnelled Browser + SSH Agent + Clients |
| Monitoring | `power-profile-performance-symbolic` | Remote host metrics (General + Visible Metrics) + Terminal Activity Monitor defaults |
| Cloud Sync | `emblem-synchronizing-symbolic` | Sync directory, synced groups, simple sync |

### Terminal page

**Terminal groups:** Font (family and size), Colors (theme: Dark, Light, Solarized, Monokai, Dracula, plus user-created custom themes), Cursor (shape and blink mode), Scrolling (history buffer lines, keep on reconnect, scroll on output, scroll on keystroke, show scrollbar), Behavior (hyperlinks (see **Opening links** below), hide pointer while typing, bell, close tab on clean exit), Mouse & Clipboard (copy on select, remote clipboard (OSC 52), right-click pastes, right-click always shows the menu, apps cannot capture the mouse, wheel sends PageUp/PageDown, confirm multi-line paste), Keyboard (Option as Meta key (macOS only), compose dead keys (Linux only)). "SFTP via mc" is on the Connection page, in the File Transfer group.

**Right-click always shows the menu:** Off by default. A program that captures the mouse (tmux with `mouse on`, mc, clickable TUIs) normally receives the right button itself; with this on, a right-click opens RustConn's terminal menu instead, and the program never sees that button. The switch is greyed out while **Right-click pastes** is on, which replaces the menu.

**Opening links:** With **Allow hyperlinks** on, a printed `http` or `https` URL underlines on hover, and **Ctrl+click** (⌘+click on macOS, where Ctrl+click works too) opens it in your default browser. This works in tabs, split panes and detached windows; the read-only playback of a recording does not open links. Only `http` and `https` links with a host open. Other schemes (`ftp:`, `ssh:`, `file:`, `javascript:`, …), links with a user name or password before the host, and links with a backslash are refused, and a notification says so. Sentence punctuation right after a URL (`https://example.com/page).`) is left out. Filesystem paths do not open: a path printed by an SSH, Telnet, serial or Kubernetes session names a file on the remote machine, not on yours. Turning **Allow hyperlinks** off removes the underline and the click handling from open sessions too.

OSC 8 hyperlinks (clickable text that a program prints with a separate target, such as `ls --hyperlink` or `gcc` diagnostics) show their target as a tooltip on hover. When the target is not the URL printed under the pointer, for example a link labelled "Docs", Ctrl+click first shows an **Open link?** dialog with the full target, and the link opens only after you choose **Open**. The remote side chooses both the label and the target, so read the target before you open it.

In a program that uses the mouse itself (mc, vim with `mouse=a`, tmux with `mouse on`, htop), a Ctrl+click on link text opens the link and is not passed to the program. Clicks anywhere else still reach the program, and Shift+drag still selects text as in any VTE terminal.

**Confirm multi-line paste:** When enabled (the default), pasting clipboard text that spans more than one line first shows a preview and asks you to confirm before it reaches the shell — a guard against pastejacking, where a page or program sneaks a command onto your clipboard so the next paste runs it. Turn it off to paste multi-line text immediately without the prompt. The text that is pasted is the text shown in the preview, even if the clipboard changes while the dialog is open.

**Close tab on clean exit:** When enabled, tabs are automatically closed when the remote session exits cleanly (exit code 0, e.g. user typed `exit` or `logout`) instead of showing the reconnect overlay. Disabled by default.

**Remote clipboard (OSC 52):** Lets a program on the remote host put text on your local clipboard — the `OSC 52 ; c ; <base64>` sequence that tmux and Neovim use for a clipboard provider over SSH. Disabled by default, and worth reading why before you turn it on: a host that can write your clipboard can also plant a command there, and the next terminal you paste into will run it. Enable it only for hosts you already trust with a shell. Reads never work: a remote asking for your clipboard contents (`OSC 52 ; c ; ?`) is ignored. With tmux, the remote side must be configured to forward the sequence to the outer terminal rather than swallow it:

```tmux
set -g set-clipboard external   # forward OSC 52 from the pane to the client
set -g allow-passthrough on     # let wrapped sequences through untouched
```

**Keep on reconnect:** When enabled (the default), reconnecting a terminal session keeps the previous session's output instead of clearing the terminal, so output from before an idle-timeout disconnect stays readable. A dim `── Reconnected at … ──` rule marks where the new session begins, and the view returns to the bottom. Expect rules re-armed by the reconnect match only below that rule, so they never answer a prompt the previous session left on screen. Applies to sessions that reconnect in place — SSH, Telnet, Serial, Kubernetes, Mosh and custom commands — and is bounded by the Scrollback line limit like any other history. Disable it to get a cleared terminal on every reconnect.

**Local Shell group:** Command — custom command to run in Local Shell tabs instead of the default login shell (e.g. `fish`, `bash --norc`, `neofetch && bash`). Leave empty for system default.

**Custom Themes:** Click the **+** button next to the theme dropdown to create a new custom theme. The theme editor lets you set background, foreground, cursor, and all 16 ANSI palette colors. Custom themes are saved to `~/.config/rustconn/custom_themes.json` and appear alongside built-in themes. Edit or delete custom themes with the pencil and trash buttons.

**Session Logging group:** Persist logs (global toggle), Directory, Retention (days), and what to record: Activity, User Input, Terminal Output, Timestamps. User Input records keystrokes, so a password typed at a prompt can end up in the log.

**Maintenance group (Settings → Interface):** Debug Logging opens a dialog with the command that starts RustConn with a debug log, and copies it. It is a shortcut, not a setting: logging is fixed at startup, so quit and start RustConn with that command.

### Interface page

**Appearance group:** Color scheme (System, Light, Dark), Language (UI language selector, restart required) and Rendering (see below, restart required).

**Sidebar group:** Sidebar width (180–500 pixels, default 320; the **Fit to Content** button at the end of the row puts in the width the longest visible connection or group name needs, counting every row that is not inside a collapsed group, and it is saved with Settings like a typed width), Resize sidebar by dragging (off by default; when on, drag the sidebar's inner edge to change the same Sidebar width within the same range, saved when you let go; hidden on narrow windows; a double click on the edge fits the width to the names and keeps it, and a second double click restores the width from before), Compact interface, Sidebar row spacing and Sidebar text size. Auto-hide the sidebar on connect is described below.

**Remote Viewer Toolbar group:** Open session toolbar on hover and Session toolbar position (described below). The keyboard passthrough switches described below are in the Keyboard Passthrough group of the same page.

**Session toolbar position** chooses where the handle of the floating RDP, VNC and embedded-browser toolbar sits while the toolbar is hidden: Top centre (the default), Top left, Top right, Bottom centre, Bottom left or Bottom right. Move it off the top centre when the remote window's own title bar or the page's tab row lives there. It applies to sessions opened afterwards.

**Send terminal control shortcuts to the session** lets single-Ctrl chords (Ctrl+F, P, N, W, H, M, I, G, T) reach a focused terminal instead of triggering the application shortcut. **Remember keyboard passthrough** restores the passthrough mode of the last session at startup. **Open session toolbar on hover** reveals the floating RDP/VNC toolbar when the pointer touches the top edge. **Auto-capture shortcuts in remote desktop** hands desktop shortcuts (Alt+Tab, Super) to a focused embedded remote desktop while passthrough is on.

**Sidebar row spacing** and **Sidebar text size** tune the density of the connection list independently of Compact interface — the lever to reach for when you keep a large number of hosts in the sidebar and want more of them on screen at once. **Sidebar row spacing** is a slider from 0 to 12 pixels (default 7, the historical spacing) that sets the vertical gap above and below every connection row; lower it toward 0 for a tight, scan-many list and raise it for a roomier one. **Sidebar text size** scales only the connection-name labels — Small, Medium (the theme default) or Large — leaving the row icons, group arrows and status indicators at their usual size, so a smaller text size packs in more rows while a larger one aids readability. Both apply instantly as you change them (no restart) and are remembered across restarts. They are separate from **Compact interface**, which only tightens the window chrome (header bar, tab bar and toolbars) and no longer touches the connection list.

**Compact interface** also merges the header bar and the tab bar into one row, so a session gets the height the second row took: the tabs fill the width between the window buttons and sidebar button on one side and the session buttons on the other, and the empty part of the row still moves the window. It merges when you turn Compact interface on; RustConn no longer turns compact on by itself on a small window (the **Compact automatically on small windows** switch was removed in 0.29.3). To leave the tabs room, the merged row shows Shell, Split Broadcast, Tab Broadcast and Passthrough as icons only, leaves out the split buttons below 820 sp and the Connection Details button (the tab menu's **Copy** has the same fields). On a window 600 sp wide or less — a portrait or phone screen — the tabs always keep their own full-width row, where a tab is large enough to tap; the header keeps Settings at every width and the split buttons down to 480 sp. Compact interface also brings the slimmer 24-pixel tabs.

**Rendering** chooses which GTK renderer draws the interface. Leave it on **Automatic** unless the interface is sluggish: RustConn then uses the GPU renderer, except where it is known to behave worse than software rasterisation — X11 sessions whose compositor paints menus blank until you hover them, and macOS running inside a virtual machine, where the virtual GPU offers no accelerated OpenGL and the GPU path becomes both slow and CPU-hungry. **Software (Cairo)** forces software rasterisation everywhere; pick it if the interface lags, scrolls in steps, or responds late to typing in an environment the automatic choice does not recognise. **Hardware (GPU)** forces the GPU renderer, which is the setting for an X11 session with a driver that works fine. A `GSK_RENDERER` environment variable, if you set one, overrides all three. The choice applies on the next start, because GTK reads it while it opens the first window.

**Window group:** Remember size (restore window geometry on startup), Tab Title (what a connection's tab shows: the connection name, the parent folder or the full folder path before it, or the host after it; see [Tab Title Format](#tab-title-format)), Show connection in window title (appends the active tab's title, `RustConn - <tab title>`, so time-tracking tools can attribute usage; it follows the Tab Title format; off by default for privacy), Show hierarchy path in header (shows the active connection's group path — e.g. `AWS Test Lab / Prod` — as a subtitle under the connection name in the content header, GNOME-breadcrumb style; off by default, updates when the active tab changes, and is blank for a connection that sits in the root with no parent group; independent of the window title, so time-tracking tools are unaffected), Show Quick Connect button in header (off by default; adds a Quick Connect button, an arrow, right after the sidebar button, [issue #606](https://github.com/totoshko88/RustConn/issues/606)), Show Search Connections button in header (off by default; adds a server button that opens the [Command Palette](#command-palette), Ctrl+P: recent connections on an empty query and a search of saved connections as you type, without showing the sidebar, so an embedded RDP session keeps its size), Show connection name in split panes (compact per-pane header; on by default for new installations, while an existing configuration keeps its stored value — also serves as the pane drag handle), Hide hover controls in split panes, Show directional tab-close items (close tabs to the left/right/others in the tab menu), Confirm before closing a connected tab (on by default; closing a tab with a live session asks first, tabs that are connecting or disconnected and idle local shells close at once, while a local shell running a command asks too; detached and group windows follow it too).

**Connections group:** Open a new session on every double-click — off by default, so a double-click on a connection that is already running focuses that session instead of duplicating it (hold Shift or Ctrl, or use right-click → Open New Session, to force a second one). Turn it on if you routinely keep several concurrent sessions on the same host: every double-click then starts another session, and the modifier is no longer needed. On a running connection the first item of the sidebar context menu reads **Show Session** instead of **Connect**: it brings up the newest live session (or shows the "Already running in an external window" hint), whatever this setting says, and **Open New Session** in the same menu starts another one.

**Auto-hide the sidebar on connect** is in the Sidebar group. **Open tunnelled browser in the embedded browser**, its start page and, when the embedded browser is off, the external browser command are in Settings → Connection → Tunnelled Browser.

**Startup group:** On startup — Do Nothing, Local Shell, or connect to a specific saved connection (the list is type-to-search). **Show Welcome tab** (on by default) shows the Welcome tab when no session opens at startup.

**System Tray group:** the switch on the **System Tray** row turns the tray icon on or off (restart required); inside it, **Minimize to tray** hides the window instead of closing it. The window is only hidden when a tray icon actually exists; on a desktop without tray support, closing the window closes it as usual.

**Session Restore group:** Enabled, Ask first, Max age (1–168 hours).

**Keyboard Passthrough group:** Send terminal control shortcuts to the session, Remember keyboard passthrough, Auto-capture shortcuts in remote desktop (described above; they sat in the Appearance group before 0.30.2), and Keep Quit and Fullscreen shortcuts in passthrough.

**Keyboard Shortcuts group:** Customizable keyboard shortcuts for 52 actions across 6 categories (Application, Connections, Navigation, Terminal, Split View, View). Record button to capture key combinations. Per-shortcut Reset and Reset All to Defaults.

### Secrets page

**Secret backend group:**
- **Backend** — libsecret (or macOS Keychain), KeePassXC, Bitwarden, 1Password, Passbolt, Pass (passwordstore.org), Encrypted file, Portable encrypted file, Proton Pass
- **Version** — whether the backend's client program is installed, and which version
- **Status** — whether that backend can actually store and read a password *right now*. This is the line to read: a backend can be installed and still be unusable because it is locked, not logged in, has no database file chosen, or has no keyring service answering. Shown for every backend. If you select one that is not ready, a banner appears under the header bar after you close Settings, naming the backend and what is missing.
- **Also read from the encrypted file** — look in this computer's encrypted credential file as well as in the selected backend when resolving a password, so entries saved before you switched backend keep working. Reading only: saving always targets the selected backend, and a write it refuses is reported so you can choose where the password goes instead of having it moved for you.
- **Read-only mode** — RustConn reads from this backend but never writes to it. Saving, deleting or renaming a password is refused and reported, so you choose where it goes instead of a silent failure. Use it when another tool owns the vault and RustConn should not modify it. Available per backend (Bitwarden, 1Password, Passbolt, Pass, Proton Pass, KeePassXC).
- **Search from vault root** — when a password is not found at RustConn's own scoped path, look through the whole vault before giving up. Reading only: saving always writes back to RustConn's scoped path, so entries you create stay organised and this cannot overwrite another tool's data. Use it to reach credentials another tool stored outside RustConn's area. Available per backend (Bitwarden, 1Password, Passbolt, Pass, KeePassXC); on Proton Pass it is called **Search all vaults** and looks through every vault the account can see.
- **Copy Passwords…** — move passwords you already have from one store into another. This is the supported way to migrate after changing backend.
- **Credential Encryption** — Backend master passwords encrypted with AES-256-GCM + Argon2id (machine-specific key)
- **Bitwarden Settings:** Vault status, unlock button, master password persistence, save to system keyring, auto-unlock, API key authentication for 2FA, and **Unlock the vault** (see [Password Vault Button](#password-vault-button)) while the master password is not stored
- **1Password Settings:** Account status, sign-in button, biometric auth support, service account token
- **Passbolt Settings:** CLI detection, server URL, GPG passphrase, server configuration status
- **Pass Settings:** CLI detection, custom `PASSWORD_STORE_DIR`, GPG-encrypted files
- **Proton Pass Settings:** account status and a sign-in button that runs `pass-cli login` in a terminal. Items live in a vault named **RustConn**, created on the first save. In the Flatpak and the Snap the button opens a terminal inside RustConn instead, see [Proton Pass Not Working](#proton-pass-not-working)
- **KeePassXC KDBX Settings:** Database path, key file, password/key file authentication. The KeePass group also carries its own **Read-only mode** and **Search from vault root** switches: *Search from vault root* widens a lookup to the whole database when a credential is not found at RustConn's scoped `RustConn/` path (reading only — saves stay scoped, so this can never reintroduce a doubled-prefix write), which is how it reaches entries you created by hand or imported from another tool. *Read-only mode* is recorded and honoured where KeePass is written through the backend chain; note the main credential-resolution path that runs on connect only ever reads a KeePass entry, so there is nothing for read-only to block there — it is a safeguard for the write paths, not the connect path. **YubiKey / Challenge-Response:** when the database is secured with a hardware key, RustConn shows a "touch your key" banner while `keepassxc-cli` waits for the touch — on connect and password load as well as on save (0.23.0).
- **System Keyring Requirements:** a running Secret Service (GNOME Keyring, KDE Wallet), which RustConn reaches itself over D-Bus, so the `secret-tool` program is not needed; on macOS, the Keychain. A **System keyring** choice in a backend's save setting is refused while no keyring answers
- **Installed Password Managers** — Auto-detected managers with versions

**App Lock:** a password for the RustConn windows and `rustconn-cli`, see [App Lock](#app-lock).

### Connection page

**Network group:** *Global Jump Host* (a saved SSH connection) and *Global ProxyJump* (free text, OpenSSH syntax). The outermost of the three bastion tiers — it applies to every connection that inherits, including ungrouped ones, which no group can reach. Set both and they chain: the Jump Host is contacted first and the ProxyJump value is reached through it. A connection set to *Direct* ignores both. See [Network Mode and Where a Jump Host Comes From](#network-mode-and-where-a-jump-host-comes-from).

**SSH Agent group:** Status (running/stopped with socket path), Loaded Keys (with remove option), Available Keys (keys in `~/.ssh/` with add option). A key added here has no lifetime and stays off RustConn's list of keys to remove, so RustConn does not remove it on exit, lock or suspend.

**Custom Socket:** set a path to use that ssh-agent socket for every SSH launch (terminal, SFTP, Midnight Commander, tunnels, monitoring, remote file edit, `ssh-add`, and `rustconn-cli`). The order is: the connection's own agent socket, then its group's, then this setting, then the agent RustConn started, then `SSH_AUTH_SOCK`. Leave it empty to use `SSH_AUTH_SOCK`. A leading `~/` is expanded; a relative path is refused. The row turns red and says why when the path does not exist, is not a socket, or belongs to another user. A launch that still uses such a path prints a warning in the terminal tab. In the Flatpak, only a path the app can see works, for example under `$XDG_RUNTIME_DIR` (see Flatpak Sandbox Overrides).

**Clients group:** List of the detected external programs, with path and version. The groups are Core Clients (SSH, RDP, VNC, SPICE, Waypipe, WinRM), Zero Trust Clients (AWS CLI, AWS SSM Plugin, Google Cloud CLI, Azure CLI, OCI CLI, Cloudflare, Teleport, Tailscale, Boundary, Hoop.dev), Container Orchestration (kubectl) and, where the codec can be downloaded, Media Codecs (OpenH264). Searches the bundled and managed directories, PATH, and `~/bin`, `~/.local/bin` and `~/.cargo/bin`; **Refresh** runs the detection again. On native Linux each installed row says whether the copy in use is the **System** one or a **RustConn** managed install. A missing client with no embedded fallback has an **Install…** button: it opens Components where RustConn can download the program, and otherwise the install dialog described in [Missing Client Programs](#missing-client-programs). The password manager CLIs (Bitwarden, 1Password, KeePassXC and the others) are listed in **Settings → Secrets**, not here.

**Media Codecs group:** **Use OpenH264** switches the downloaded codec on or off without deleting it; the choice is saved at once and stays off after a restart. **H.264 codec (Cisco OpenH264)** — a **Download** button enables hardware-style H.264 for the embedded RDP GFX pipeline on packaged installs. The embedded RDP client's H.264 decoder (OpenH264) only accepts Cisco's own published binary; the copy built into distribution packages is refused, so H.264 GFX otherwise falls back to the slower RemoteFX path. Clicking **Download** opens a confirm dialog naming exactly what will be downloaded, from where (`ciscobinary.openh264.org`), and under whose licence — because Cisco, not RustConn, provides the binary and holds the MPEG-LA patent licence for it, so the download is **user-initiated and opt-in** (nothing is fetched automatically, ever). On consent, RustConn downloads the official v2.6.0 blob, verifies its checksum, and stores it in `~/.local/share/rustconn/openh264/` (`~/Library/Application Support/rustconn/openh264/` on macOS), where a cache cleaner does not remove it; the RDP GFX decoder picks it up on the **next RDP connection** — no application restart needed (already-open sessions keep their current path until reconnected). Once installed, the row shows **Installed ✓**. The same action is available headless as `rustconn-cli codec download-h264 --accept-cisco-license` (without the flag it only prints the licence and downloads nothing). Supported on x86_64, aarch64 and armv7 Linux and on x86_64 and aarch64 macOS. You can also point `RUSTCONN_OPENH264` at a Cisco blob you downloaded yourself; that override still wins over the cached copy.

### Monitoring page

**General group:** Enable monitoring (global toggle), Polling interval (1–60 seconds, default: 3), Reset Per-Connection Overrides (makes every connection follow the global toggle; per-connection polling intervals are kept). **Visible Metrics group:** CPU, Memory, Disk, Network, Load Average, System Info. **Activity Monitor group:** default mode, quiet period and silence timeout.

### Custom Keybindings

Customize all keyboard shortcuts via Settings → Interface page → Keyboard Shortcuts.

1. Open **Settings** (Ctrl+,) → **Interface** page → **Keyboard Shortcuts** group
2. Find the action you want to change
3. Click **Record** next to it
4. Press the desired key combination
5. The new shortcut works at once and is written to the settings file when you close Settings

Press **Backspace** or **Escape** on their own to reset or cancel; with a modifier held (for example Ctrl+Backspace) they are recorded like any other key.

Click the ↩ button next to any shortcut to reset it to default, or **Reset All to Defaults** at the bottom.

### Keyboard Passthrough Mode

When working in remote sessions with TUI applications (nvim, tmux, htop, mc), RustConn's keyboard shortcuts can conflict with the remote application's bindings. Keyboard passthrough mode disables RustConn's own shortcuts so those key combinations reach the remote session instead.

**Toggle passthrough:**
- Press **Ctrl+Shift+Backspace** (works in both normal and passthrough mode)
- Or use the menu: ☰ → Keyboard Passthrough
- Or use the command palette: Ctrl+Shift+P → "Toggle Keyboard Passthrough"

**When passthrough is active:**
- All application shortcuts are disabled (Ctrl+N, Ctrl+F, Ctrl+P, Ctrl+Q, F11, etc. go to the session)
- The F10 primary-menu key is also suspended, so F10 reaches the remote session (e.g. Midnight Commander)
- The tab bar's built-in shortcuts are suspended too (0.22.15+): Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+Page Up/Down, Ctrl+Home/End, Ctrl+Shift+Page Up/Down/Home/End, Alt+1…9 and Alt+0 reach the session instead of switching or moving tabs
- Only the passthrough toggle itself (Ctrl+Shift+Backspace) remains active. To leave fullscreen without turning passthrough off, move the pointer to the top edge and use the header's **Leave Fullscreen** button, or press the key set for Toggle Keyboard Passthrough (a message in fullscreen names both)
- In a terminal, Ctrl+Shift+C and Ctrl+Shift+V still copy and paste: a terminal cannot tell them from Ctrl+C and Ctrl+V, so passing them on would interrupt the running program
- A toast notification confirms the mode change
- The menu item shows a checkmark when active

**Desktop shortcuts (0.22.15+):** shortcuts owned by the desktop itself — Alt+Tab, the Super key, Super+number, workspace switching — are handled by the compositor (GNOME Shell, KWin) before any application sees the key. While passthrough is on and a session has keyboard focus, RustConn asks the desktop to hand these keys to the session, the same request an external FreeRDP window makes:
- GNOME asks once whether to allow RustConn to inhibit shortcuts, now also the first time a terminal or web page has focus in passthrough. If you deny it, the desktop keeps them.
- **Super+Esc** always gives the shortcuts back to the desktop, in case you are stuck.
- Clicking outside the session (sidebar, tab bar, another window) or turning passthrough off returns them too.
- Terminal tabs (SSH and others) and embedded web pages ask for them only while passthrough is on, whatever the auto-capture setting for remote desktops says, so Alt+Tab otherwise keeps switching windows there.

A session in an external viewer window is not affected by RustConn's passthrough at all; external FreeRDP clients ask the desktop for these keys on their own.

**macOS keyboard in the embedded RDP client (0.24.8+):** the embedded (IronRDP) client translates macOS keys by their physical position (the Apple virtual keycode), so a non-US Mac layout such as German QWERTZ reaches the Windows host correctly. Earlier builds mis-mapped these keys on macOS (typing `qwertz` produced `345687`); if you hit that on an older build, switch the connection's **Display → Client mode** to the external client as a workaround, or update to 0.24.8 or later. Command maps to the Windows/Super key.

**Customization:** The list of shortcuts that remain active in passthrough mode can be configured in `config.toml` under `[keybindings] passthrough_exceptions`. The default is the toggle alone. To keep Quit and Fullscreen as before 0.30.1, turn on **Keep Quit and Fullscreen shortcuts in passthrough** in Settings ▸ Interface ▸ Keyboard Shortcuts, which adds both to the list. Any other key that must keep working in passthrough has to be listed there as well, for example `app.lock` if you bound one to **Lock RustConn**.

**Persistence (0.20.3+):** The passthrough state is saved when the window closes and restored on the next start. If passthrough was active when you quit, it will be active again when you reopen RustConn — no need to toggle it every session. The setting is stored in `config.toml` under `[ui] keyboard_passthrough = true/false`.

**Automatic focus-based shortcut management (0.18.8+):**

Independently from manual passthrough mode, RustConn automatically suspends single-modifier shortcuts (e.g. `Ctrl+W`, including `Ctrl+G` and `Ctrl+T`) that conflict with terminal input when a terminal has focus, while keeping multi-modifier variants active (e.g. `Ctrl+Shift+W`). This means:
- `Ctrl+W` in a focused terminal → sent to the remote session (shell word-delete)
- `Ctrl+Shift+W` → still closes the tab (application shortcut)
- If you remap "Close Tab" to a non-conflicting combo (e.g. `Ctrl+F4`), it works regardless of terminal focus

### Adaptive UI

RustConn adapts to different window sizes using `adw::Breakpoint` and responsive dialog sizing.

**Main window breakpoints:**
- 820sp wide or narrower: the sidebar is hidden (F9 or the edge swipe brings it back as an overlay) and the header's centre title (the active connection's name, and its group path when that is shown) is hidden too
- 600sp wide or narrower: the window is marked narrow. The tabs keep their own full-width row, the Local Shell button shrinks to its icon, and the Broadcast, Tab Broadcast and Passthrough buttons show only their icons. The Settings button stays in the header bar at every width
- 480sp wide or narrower: the two split view buttons leave the header bar as well (still accessible via keyboard shortcuts or menu)

**Dialogs:** All dialogs have minimum size constraints and scroll their content. They can be resized down to ~350px width without clipping.

### Startup Action

Configure which session opens automatically when RustConn starts.

**Settings (GUI):**
1. Open **Settings** (Ctrl+,) → **Interface** page → **Startup** group
2. Select: **Do Nothing**, **Local Shell**, or **\<Connection Name\> (Protocol)**
3. **Show Welcome tab** decides whether the Welcome tab appears when nothing opens at startup

**CLI Override:** `rustconn --shell` or `rustconn --connect "Production Server"` (overrides persisted setting for a single launch). `rustconn --quick-connect` opens the Quick Connect dialog, and `rustconn --minimized` starts with the window minimised, for an autostart entry. `rustconn --config-dir <DIR>` runs a separate instance on its own configuration directory; credential stores, the machine key, recordings and the system keyring are not part of it and stay shared with the default instance.

**Use RustConn as Default Terminal:** Create a `.desktop` file with `Exec=rustconn --shell` and set it as the default terminal in your desktop environment settings.

### Backup & Restore

Back up your entire RustConn configuration as a single ZIP archive.

**Create a Backup:** Settings → Interface → Maintenance → **Backup Settings…** → choose save location.

**Restore from Backup:** Settings → Interface → Maintenance → **Restore Settings…** → select ZIP → confirm → restart RustConn.

> **Note:** After restoring, any changes made in the Settings dialog before closing it will be discarded. Close the dialog and restart RustConn to apply the restored configuration. Until you restart, RustConn does not save its settings (window state, expanded groups, history), so the restored file is not overwritten by the old in-memory values.

With [App Lock encryption](#app-lock) on, the files in the archive are encrypted. Without it they are plain text, so keep the archive where you would keep the configuration itself.

**What's Included:**

| Included | Not Included |
|----------|-------------|
| Connections and groups | Passwords (stored in secret backend) |
| Templates and snippets | SSH keys |
| Clusters | Session logs |
| Global variables (names only; secret values are in vault) | Flatpak-installed CLI tools |
| Keybindings | |
| Application settings | |
| Connection history and statistics | |

> **Important:** The `.machine-key` file (`~/.local/share/rustconn/.machine-key`) is **not** included in backups. This key is used to encrypt credentials stored locally (AES-256-GCM). To migrate encrypted credentials to a different machine, copy `.machine-key` from the old machine **before** restoring the backup, or re-enter passwords after restore.

### Accessibility

**Keyboard only.** Every dialog and the main window can be driven without a mouse: Tab and the arrow keys move focus, **F10** opens the main menu, **Menu** or **Shift+F10** opens the context menu of the selected row, **Ctrl+P** opens the command palette. The full list is in [Keyboard Shortcuts](#keyboard-shortcuts); all of them can be changed in Settings → Interface → Keyboard Shortcuts.

**Screen readers (Orca).** Icon-only buttons carry an accessible label as well as a tooltip, and toast messages are announced. Terminal tabs rely on VTE's own accessibility support. An embedded RDP or VNC session is a bitmap, so a screen reader only hears its label ("session view"), not the remote desktop; use the remote machine's own screen reader, or open the connection in an external viewer. The **Import** button and its tooltip are always named like its visible label, and the description of a snippet variable in the **Enter Variable Values** dialog is set as the row's accessible description.

**Leaving an embedded session with the keyboard.** While focus is inside a terminal or an embedded RDP/VNC session, the keys go to the remote side. To get out:

| Keys | Result |
|------|--------|
| **Ctrl+1** or **Alt+1** | Focus the sidebar (the connection list) |
| **Ctrl+2** or **Alt+2** | Focus the active session again |
| **Ctrl+Shift+Backspace** | Turn [keyboard passthrough](#keyboard-passthrough-mode) off first, if it is on: in passthrough only this key still works |
| **Super+Esc** | Give desktop shortcuts (Alt+Tab, Super) back to the desktop after passthrough took them |

**Reduced motion.** RustConn follows the desktop's animation switch (`gtk-enable-animations`). When it is off, the pulsing indicators (a starting SSH tunnel, an active broadcast toggle) stay still. Turn it off in GNOME with Settings → Accessibility → Seeing → Reduce Animation, or for any desktop by adding this to `~/.config/gtk-4.0/settings.ini`:

```ini
[Settings]
gtk-enable-animations=false
```

**Contrast and colors.** The light/dark choice and high-contrast mode come from the system (Settings → Interface → Appearance can override light/dark).

---

---

## Import, Export & Migration

### Import (Ctrl+I)

**Supported formats:**
- SSH Config (`~/.ssh/config`)
- Remmina profiles
- Asbru-CM configuration
- Ansible inventory (INI/YAML)
- Royal TS / Royal TSX (`.rtsz`, `.rtsx` — passwords stay in Royal TS, see below)
- MobaXterm sessions (.mxtsessions)
- SecureCRT sessions (`.ini` files through **Multiple Files (batch)**; a whole `Sessions` directory with `rustconn-cli`, see [From SecureCRT](#from-securecrt))
- PuTTY / KiTTY sessions (`.reg` registry export)
- mRemoteNG connections (`confCons.xml`)
- Remote Desktop Manager (JSON)
- RDP files (.rdp — Microsoft Remote Desktop)
- Virt-Viewer (.vv files — SPICE/VNC from libvirt, Proxmox VE)
- Libvirt / GNOME Boxes (domain XML — VNC, SPICE, RDP from QEMU/KVM VMs)
- RustConn Native (.rcn)
- CSV (see [CSV Import/Export](#csv-importexport))
- **Multiple Files (batch)**: several files at once, each read by the importer its extension names: `.csv`/`.tsv`, `.rdp`, `.vv`, `.rcn`, `.json` (Remote Desktop Manager), `.rtsz`/`.rtsx`, `.mxtsessions`, `.reg` (PuTTY or KiTTY export), `.xml` (libvirt), `.yaml`/`.yml` (Asbru-CM, otherwise Ansible) and `.ini` (SecureCRT). It also reads a file with any other extension as an SSH config, but its file picker lists only the extensions above, so choose an SSH config file through **SSH Config File**

**Warnings.** An entry that fails validation (a connection with no name or host, port 0, or a jump host that is not part of the import; a group with no name; a snippet with no name or command) is still imported unchanged and listed in the result's **Warnings**. The warnings carry no host, user or password.

Double-click source to start import immediately.

**Review before saving:** after the source is read, the **Review Import** page lists what was found in three sections: **Add** (nothing saved looks like it, ticked), **Potential duplicate** (a saved connection has the same name, or the same host and port; not ticked, tick an entry to add it as a separate connection) and **Skip exact duplicate** (same name, host, port, protocol and user; not ticked). Untick single entries or use **Select All** / **Select None**, then click **Import**; only the ticked entries are added, and a saved connection is changed only in update mode (below). Clusters, variables and templates in the source are skipped, and the page says so. Esc, ✕ and **Cancel** drop the result without importing anything, so importing the same file twice adds nothing unless you tick entries.

**Updating saved connections:** when the source holds an exact duplicate of a saved connection, the page offers an **Update saved connections** switch, off by default. Turned on, a tick in the exact-duplicate section means "update the saved connection", never "add a copy", and each row lists what would change (`field: before -> after`; a password or token in client arguments only says that it changed) or why the saved connection stays as it is. The protocol settings, jump host included, the description and the tags are updated; logins and passwords stay, the host and port are not touched (they are what makes the entry a duplicate), and connections in dynamic folders or Group Sync folders are not updated. Before the first update RustConn copies `connections.toml` to `connections.toml.pre-import-update.bak` in the configuration directory; later updates keep that oldest copy, as `rustconn-cli import --update` does, and the result toast says which of the two happened. An update is skipped when the saved connection was edited after the review, and the toast counts it. This is the dialog side of [`rustconn-cli import --update`](CLI_REFERENCE.md).

**Import Source Details:**

| Source | Auto-scan | File picker | Protocols | Notes |
|--------|:---------:|:-----------:|-----------|-------|
| SSH Config | `~/.ssh/config` and `~/.ssh/config.d/` | Any file (**SSH Config File**) | SSH | Host blocks → connections |
| Remmina | `~/.local/share/remmina/` | — | SSH, RDP, VNC, SFTP | One `.remmina` per connection |
| Asbru-CM | `~/.config/asbru/`, `~/.config/pac/` | YAML file (**Asbru-CM YAML File**) | SSH, VNC, RDP | Variables converted to `${VAR}`; saved passwords decrypted and stored in your secret backend |
| Ansible | `/etc/ansible/hosts`; `inventory`, `inventory.yml`, `inventory.yaml`, `inventory.ini`, `hosts`, `hosts.yml`, `hosts.yaml` in the working directory; `~/.ansible/hosts`, `~/.ansible/inventory`, `~/.ansible/inventory.yml` | INI/YAML file (**Ansible Inventory File**) | SSH | Groups preserved |
| Royal TS / Royal TSX | — | `.rtsz` (compressed) or `.rtsx` file | SSH, Telnet, RDP, VNC | Folder hierarchy → groups; usernames inherited from folder credentials; passwords cannot be imported (encrypted in the document) |
| MobaXterm | — | `.mxtsessions` | SSH, SFTP, RDP, VNC, Telnet, Serial, MOSH, Browser (→ Web), Rsh/Rlogin (→ Telnet), FTP (→ SFTP) | INI-based sessions; session types with no RustConn equivalent (XDMCP, file browser, local shell, AWS S3, WSL) are listed as skipped |
| SecureCRT | — | `.ini` files through **Multiple Files (batch)** | SSH, Telnet, RDP, VNC | The import dialog has no SecureCRT source of its own and reads each file alone, without groups; `rustconn-cli import -f secure-crt <Sessions directory>` keeps the folder hierarchy as groups |
| PuTTY / KiTTY | — | `.reg` registry export | SSH, Telnet (Raw, Rlogin → Telnet) | Key file, agent/X11 forwarding, compression imported; passwords are not stored in the export |
| mRemoteNG | — | `confCons.xml` | SSH, RDP, VNC, Telnet, Web (Raw, Rlogin → Telnet; HTTP/HTTPS → Web) | Container nodes → nested groups; unencrypted documents only; passwords are not imported |
| Remote Desktop Manager | — | JSON file | SSH, RDP, VNC, Telnet | Devolutions JSON export; `Group` paths → groups |
| RDP File | — | `.rdp` file | RDP | Microsoft Remote Desktop format |
| Virt-Viewer | — | `.vv` file | SPICE, VNC | From libvirt, Proxmox VE, oVirt |
| Libvirt / GNOME Boxes | `/etc/libvirt/qemu/`, `~/.config/libvirt/qemu/` | XML file | VNC, SPICE, RDP | Domain XML `<graphics>` elements |
| Libvirt Daemon (virsh) | `qemu:///session` | — | VNC, SPICE, RDP | Queries running libvirtd via `virsh` |
| RustConn Native | — | `.rcn` file | All | Full-fidelity backup |

### Export (Ctrl+Shift+E)

**Supported formats:** SSH Config, Remmina profiles, Asbru-CM, Ansible inventory, Royal TS (.rtsz), MobaXterm (.mxtsessions), SecureCRT (.ini), RDP files (.rdp), CSV (see [CSV Import/Export](#csv-importexport)), RustConn Native (.rcn).

Options: filter by group.

> **Passwords are never exported.** No export format writes a password, in any
> form. A connection stores only a *password source* (Vault, Prompt, Variable,
> Script, …), not the secret itself — the secret lives in your configured backend
> — and the exporters serialise the source, never a value. This includes the
> RustConn Native (`.rcn`) format: it is a full-fidelity backup of the
> *connections*, but the credentials stay in the vault and must be present (or
> re-entered) on the machine you import into. To move secrets between machines,
> use a syncable secret backend (see [Portable Encrypted File](#portable-encrypted-file-cloud-syncable)),
> not export.

**Format Limitations:**

| Format | Protocols | Passwords | Groups | Notes |
|--------|-----------|-----------|--------|-------|
| SSH Config | SSH only | Never (key paths only) | No | Standard `~/.ssh/config` format |
| Remmina | SSH, RDP, VNC, SFTP | Never | No | One `.remmina` file per connection |
| Asbru-CM | SSH, VNC, RDP | Never | Yes | YAML-based, supports variables |
| Ansible | SSH only | Never | Yes (groups) | INI or YAML inventory format |
| Royal TS | SSH, RDP, VNC | Never | Yes | XML `.rtsz` document; other protocols are skipped |
| MobaXterm | SSH, SFTP, RDP, VNC, Telnet, Serial, MOSH, Web (→ Browser) | Never | Yes | INI-based `.mxtsessions`; SPICE, Zero Trust and Kubernetes are reported as skipped |
| SecureCRT | SSH, Telnet, RDP, VNC | Never | Yes | Directory of `.ini` files |
| RDP File | RDP only | Never | No | Directory of standard Microsoft `.rdp` files, one per connection |
| RustConn Native | All | Never (source only) | Yes | Full-fidelity backup of connections |

### CSV Import/Export

Import connections from CSV files or export to CSV format. Follows RFC 4180.

**CSV Import:**
1. Menu → **Import Connections…** (Ctrl+I) → **CSV**
2. Choose the `.csv` or `.tsv` file
3. RustConn maps the columns from the header row (`name`, `host`, `port`, `protocol`, `username`, `group`, `tags`, `description`) and picks the delimiter itself: tab for a `.tsv` file, otherwise whichever of comma, semicolon or tab the header line uses most
4. Check the **Review Import** page and click **Import**

From the command line, `rustconn-cli import -f csv` imports a CSV file, and `rustconn-cli export -f csv` takes `--csv-delimiter` and `--csv-fields` to choose the delimiter and the columns (see the [CLI Reference](CLI_REFERENCE.md#export--export-connections)).

**Tags:** Semicolon-separated in the `tags` column: `web;production;eu`

**Groups:** Slash-separated path in the `group` column: `Production/Web Servers`

### RDP File Association

RustConn registers as a handler for `.rdp` files. Double-clicking an `.rdp` file opens RustConn and connects automatically.

**How It Works:**
1. Double-click an `.rdp` file (or run `rustconn file.rdp`). If RustConn is already running, the file opens in its window
2. RustConn reads the file. If the file asks to share a microphone, smart cards or a security key with the remote computer, RustConn asks before it connects, on every open. **Cancel** connects nothing and saves nothing
3. The first open saves a connection named after the file and tagged `imported:rdp-file`. A later open of a file for the same host, port and user name uses that connection instead of saving another, whatever the file is called: a second download that a browser saved as `node1 (1).rdp` or `node1(1).rdp` uses it too. When several saved connections match, the one named after the file is used, otherwise the oldest
4. Each later open gives that connection the settings the file names, those of the fields listed under **Supported .rdp Fields** except the domain, gateway, NLA and RemoteApp ones; a field the file leaves out keeps the value the connection has. So an edit to the file applies the next time you open it, and a change you made in RustConn to a setting the file names is overwritten. Clipboard and printer sharing are the exception: a later open can switch them off (`redirectclipboard:i:0`, `redirectprinters:i:0`) but never on, so a clipboard or printer you turned off in RustConn stays off. The microphone, smart cards and security key follow the file, behind the question in step 2. A file's domain, gateway, NLA and RemoteApp settings (`domain`, `gatewayhostname`, `gatewayusagemethod`, `gatewayusername`, `enablecredsspsupport`, `remoteapplicationmode`, `remoteapplicationprogram`, `remoteapplicationcmdline` and `remoteapplicationname`) apply to its first open only, and later changes to them belong in the connection editor, so that a file cannot redirect where a saved password signs in. The name, group, password and the settings an `.rdp` file cannot hold, such as the RDP client, shared folders or the jump host, stay as you set them
5. The connection starts

**Supported .rdp Fields:** `full address`, `username`, `domain`, `gatewayhostname`, `gatewayusagemethod`, `gatewayusername`, `desktopwidth`/`desktopheight`, `screen mode id`, `use multimon`, `session bpp`, `audiomode`, `audiocapturemode`, `redirectclipboard`, `redirectprinters`, `redirectsmartcards`, `redirectwebauthn`, `smart sizing`, `dynamic resolution`, `enablecredsspsupport`, `autoreconnection enabled`, `keyboardhook`, `loadbalanceinfo`, `remoteapplicationmode`, `remoteapplicationprogram`, `remoteapplicationcmdline`, `remoteapplicationname`.

Files saved by Remote Desktop Connection (UTF-16 with a byte-order mark) and UTF-8 files are both read. `authentication level` is deliberately ignored, so a file cannot switch certificate checking off.

**Desktop Integration:**
```bash
xdg-mime default io.github.totoshko88.RustConn.desktop application/x-rdp
```

**macOS:** the app bundle lists `.rdp` and `.vv` files, so **Open With → RustConn** in Finder opens them, also when RustConn is already running. RustConn asks to be only an alternative handler: a double-click keeps using the program that owns the type now. To make it the default, choose a file in Finder, press Cmd+I, pick RustConn under **Open with** and press **Change All…**.

### Virt-Viewer (.vv) File Association

RustConn registers as a handler for `.vv` files (SPICE/VNC connections from libvirt, Proxmox VE, oVirt). Double-clicking a `.vv` file opens RustConn and connects automatically.

**How It Works:**
1. Double-click a `.vv` file (or run `rustconn file.vv`)
2. RustConn parses the file and creates a connection with all settings (host, port, TLS, proxy, password)
3. The connection starts immediately

**Proxmox VE SPICE Tickets:**

Proxmox VE generates short-lived `.vv` files ("SPICE tickets") valid for 30–40 seconds. RustConn handles these correctly:
- Inline PEM CA certificates are automatically saved to `~/.local/share/rustconn/certs/` and configured in connection settings
- The proxy URL (`pvespiceproxy`) is preserved in the SPICE configuration
- The connection starts immediately after import, meeting the ticket TTL requirement

**Supported Fields:** `type` (spice/vnc), `host`, `port`, `tls-port`, `password`, `title`, `proxy`, `ca` (file path or inline PEM), `host-subject`, `delete-this-file`.

**Desktop Integration:**
```bash
xdg-mime default io.github.totoshko88.RustConn.desktop application/x-virt-viewer
```

### Opening Links

RustConn opens `telnet://`, `vnc://` and `rdp://` links: clicked in a web page or another program, or given on the command line (`rustconn telnet://192.0.2.10:32769`).

| Link | Default port | Notes |
|------|--------------|-------|
| `telnet://[user@]host[:port]` | 23 | RFC 4248 |
| `vnc://[user@]host[:port]` | 5900 | RFC 7869. The port is a TCP port, not a display number: display `:1` is `vnc://host:5901` |
| `rdp://[user@]host[:port]` | 3389 | |
| `rdp://full%20address=s:host:port&username=s:user` | 3389 | The form of Microsoft's Remote Desktop clients; only the address, port and user name are read |

An IPv6 address goes in brackets: `telnet://[2001:db8::1]:2323`.

**What happens:** the link opens [Quick Connect](#quick-connect-ctrlshiftq) with the protocol, host, port and user name filled in. Nothing connects until you press **Connect**, because any web page can hand out a link. A password in the link (`telnet://user:secret@host`) is ignored; type it into the dialog. The connection is not saved, and Quick Connect's Recent list keeps its host, port, protocol and user name, as for any quick connection. If a session on the same protocol, host and port is still connected, the link switches to its tab instead; a tab whose connection has ended does not count. If a saved connection on that protocol, host and port runs in an external viewer, the link opens nothing and RustConn says the connection is already running in an external window, as a double-click on it does. If RustConn is already running, the link opens in its window.

A link RustConn does not open, such as `ssh://`, or one whose host is empty, starts with `-` or holds spaces, or whose port is not 1-65535, shows a message saying so.

**Make RustConn the handler:**
```bash
xdg-mime default io.github.totoshko88.RustConn.desktop x-scheme-handler/telnet
xdg-mime default io.github.totoshko88.RustConn.desktop x-scheme-handler/vnc
xdg-mime default io.github.totoshko88.RustConn.desktop x-scheme-handler/rdp
xdg-mime query default x-scheme-handler/telnet   # check
```

A browser may ask once before it hands a link to RustConn. On macOS the app bundle does not register for links yet, so they reach RustConn only from the command line.

**EVE-NG:** the nodes of an [EVE-NG](https://www.eve-ng.net/) lab hand out `telnet://host:port` links for their consoles and `vnc://host:port` links for VNC nodes. With RustConn as the handler, clicking a node opens Quick Connect for it, and clicking it again while its session is connected switches to that tab. RDP nodes hand out `.rdp` files instead: open them with RustConn (see [RDP File Association](#rdp-file-association)). Opening a node's file again, also the `node1 (1).rdp` a browser saves for a second download, reuses the connection its first open saved and gives it the settings of the file except the domain, gateway, NLA and RemoteApp ones, which overwrites changes made to those settings in RustConn.

### Migration Guide

#### From Remmina

1. Menu → **Import Connections…** (Ctrl+I) → **Remmina**. The source reads every `.remmina` file in `~/.local/share/remmina/` and asks for no file: double-click it, or select it and press **Import** (the open-document button in the header)
2. Check the **Review Import** page, leave the entries you want ticked and click **Import** (entries that already exist are listed as duplicates and start unticked)
3. Check passwords and SSH key paths after import. A password Remmina keeps in the keyring is read through the Secret Service (RustConn reaches it itself, also in Flatpak and Snap; `secret-tool` is only a fallback) and stored in your secret backend; any other password has to be entered again

**SSH tunnel:** an RDP, VNC or SPICE profile with *Enable SSH tunnel* turned on is imported with a **Jump Host**. RustConn creates one SSH connection named `user@host (SSH tunnel)` from the tunnel server, user name and private key file (an empty tunnel server means the profile's own host, port 22) and links the profile to it. Profiles that use the same server, user and port share one SSH connection. The tunnel password is never imported: the SSH connection asks for it on connect. If a tunnel cannot be mapped, for example because the tunnel server has no valid port, the profile is imported without it and the import summary lists a warning.

> **Flatpak ↔ Flatpak:** If both RustConn and Remmina are installed as Flatpaks, the Remmina import button may show "Not Found" because Remmina stores its `.remmina` files inside its own sandbox (`~/.var/app/org.remmina.Remmina/data/remmina/`), which RustConn cannot access by default. See [Flatpak Sandbox Overrides → Remmina Import](#flatpak-sandbox-overrides) below for the fix.

#### From MobaXterm

1. Export sessions from MobaXterm → copy `.mxtsessions` file to Linux
2. Menu → **Import Connections…** (Ctrl+I) → **MobaXterm** → select file → Import

SSH, SFTP, RDP, VNC, Telnet, Serial, MOSH and Browser sessions are imported (a Browser session becomes a Web connection, and a MOSH session keeps its SSH host, port and username). A Serial session carries its baud rate, data bits, parity, stop bits and flow control, but its Windows COM port name (for example `COM3`) has no Linux equivalent, so it is kept verbatim in the device field for you to change to a `/dev/tty*` path before connecting. Rsh/Rlogin sessions are imported as Telnet, the same line-protocol mapping the mRemoteNG and PuTTY importers use. FTP sessions are imported as SFTP — RustConn has no FTP client — with a warning in the import summary, because SFTP uses a different transport, port (22) and authentication; check the port and credentials and confirm the server speaks SFTP before connecting. Session types RustConn has no equivalent for — XDMCP, the file browser, the local shell, AWS S3 and WSL — are reported in the import summary as skipped rather than dropped silently.

#### From SecureCRT

1. Locate SecureCRT sessions directory (`~/.vandyke/Config/Sessions/` on Linux, or `%APPDATA%\VanDyke\Config\Sessions\` on Windows — copy to Linux)
2. Import the whole directory from a terminal: `rustconn-cli import -f secure-crt ~/.vandyke/Config/Sessions/`. Each folder becomes a connection group, and each session `.ini` a connection with its SSH key, username, port and X11/agent forwarding settings
3. The import dialog has no SecureCRT source of its own. **Multiple Files (batch)** reads selected `.ini` session files one by one, without the folder groups

A RustConn window that is already open shows the imported connections a moment later, without a restart.

> **Flatpak and Snap:** the sandboxed `rustconn-cli` cannot read the hidden `~/.vandyke/` folder. In the Flatpak, grant it for one run: `flatpak run --filesystem=home/.vandyke:ro --command=rustconn-cli io.github.totoshko88.RustConn import -f secure-crt ~/.vandyke/Config/Sessions/`. Put a `Sessions` folder copied from Windows into your Downloads folder, which the Flatpak can read, or grant its folder the same way. The Snap's `home` access leaves out hidden folders, so copy the sessions first, for example `cp -r ~/.vandyke/Config/Sessions ~/securecrt-sessions`, then run `rustconn.rustconn-cli import -f secure-crt ~/securecrt-sessions`.

#### From PuTTY / KiTTY

PuTTY (and the compatible KiTTY fork) store sessions in the Windows Registry, not in files, so the import works from a registry export:

1. On Windows, export the sessions key to a file:
   `reg export "HKCU\Software\SimonTatham\PuTTY\Sessions" putty.reg`
   Copy `putty.reg` to Linux.
2. Menu → **Import Connections…** (Ctrl+I) → **PuTTY** → select the `.reg` file → Import.

Each saved session becomes a connection. SSH sessions carry over their private key file, agent forwarding, X11 forwarding and compression; the host, port and username are imported for every protocol. Telnet, Raw and Rlogin sessions are imported as RustConn Telnet connections (Rlogin keeps its own default port 513). The "Default Settings" template and any session without a host name are skipped, as are Serial and other protocols RustConn does not serve. Passwords are never present in a PuTTY export, so none are imported — enter them on first connect and let RustConn store them in your vault.

#### From mRemoteNG

mRemoteNG stores its connection tree in a `confCons.xml` file (on Windows, `%APPDATA%\mRemoteNG\confCons.xml`):

1. Copy `confCons.xml` to Linux — or use **Tools > Export** in mRemoteNG to write one.
2. Menu → **Import Connections…** (Ctrl+I) → **mRemoteNG** → select the file → Import.

Container nodes become nested connection groups, and each connection node becomes a connection with its host, port, username and (for RDP) domain. SSH1/SSH2 import as SSH; RDP, VNC and Telnet keep their protocol; Raw and Rlogin become Telnet connections (Rlogin on port 513); HTTP and HTTPS become Web bookmarks (the host is turned into a URL, keeping an explicit scheme or a non-default port). Protocols with no RustConn equivalent (Citrix ICA, PowerShell, Winbox, external apps) and host-less nodes are reported as skipped. Only unencrypted documents are read: a file saved with **full-file encryption** is reported with a message asking you to export it without encryption first, and per-connection encrypted passwords are never decoded — so, as with every other importer, no password is carried across.

#### From Royal TS / Royal TSX

1. In Royal TS: **File > Export > Royal TS Document (.rtsz)** — `.rtsx` works as well
2. Menu → **Import Connections…** (Ctrl+I) → **Royal TS** → select file → Import (folder structure preserved as groups)

SSH, Telnet, RDP (`RoyalRDSConnection`) and VNC connections are imported; every other object
type (web page, file transfer, TeamViewer, ...) is listed as skipped. A Royal TS Terminal
object is imported as SSH or Telnet according to its own connection type, on port 22 or 23
unless the document sets one. Usernames and domains come from the connection, from an
assigned credential, or are inherited from the parent folder. An encrypted or lockdown
document cannot be read at all.

**Passwords cannot be imported.** This is a property of the format, not a missing feature:
Royal TS never writes a password in clear text. A document you protected with an encryption
password has its passwords encrypted under that password, and a document without one has
them encrypted under a key built into Royal TS. Neither is readable from outside the
application, so every affected connection is set to prompt for its password and the import
result says so. Enter each password once on the first connect and let RustConn store it in
your vault, or copy the passwords across through your password manager.

#### From Ásbrú-CM

Menu → **Import Connections…** (Ctrl+I) → **Asbru-CM** reads `~/.config/asbru/asbru.yml` (or `~/.config/pac/`), on macOS too; **Asbru-CM YAML File** reads another one. Folders become groups.

Ásbrú keeps each connection's password in that file, encrypted with a key that is part of Ásbrú's own source code, so anyone with the file can read them. RustConn decrypts them and stores them in the secret backend the import uses (Settings → Secrets), the same way as Remote Desktop Manager passwords: the connections are set to **Vault** and read the password from there. After the import, consider deleting or protecting the Ásbrú file. An empty password is not stored, and neither is a marker such as `<<ASK_PASS>>` (the connection asks for its password) or `<<KEYCHAIN>>` (the password is kept outside the file; listed in **Warnings**). A password that does not decrypt is left out and listed in the result's **Warnings**; that connection asks for its password. SSH key passphrases are not imported: RustConn asks for them when needed and never keeps them in a backend.

#### From Remote Desktop Manager

1. In RDM: **File > Export** → JSON. Include credentials if you want the passwords to come
   across; otherwise they stay encrypted and unusable.
2. Menu → **Import Connections…** (Ctrl+I) → **Remote Desktop Manager** → select the file → Import

Folders are taken from the `Group` path of each entry, credentials from the entry itself or
from a linked `Credential` entry, and any entry type RustConn does not support is listed as
skipped together with its RDM type.

RDM lets add-ons contribute their own entry fields and serializes them inconsistently between
data-source types, so the importer accepts any scalar shape a field may arrive in: a
connection type or a port written as a bare integer (`"ConnectionType": 25`, `"Port": 3389`)
as readily as a quoted one, and a flag as `0`/`1` or `"true"`. A single entry the importer
still cannot read is reported in the skipped list instead of aborting the import — under its
name when it has one, and under its position (`Connection #3`) when it does not. A `Port`
value that is not a usable port (zero, negative, fractional, or above 65535) is reported as
a warning and the protocol default is used. A blank `ConnectionType` is reported as skipped
rather than guessed at; an absent one still means RDP, which is RDM's own default.

Besides the usual `{"Connections": [...]}` export, a bare array of entries and a single entry
copied with **Clipboard > Copy** are also accepted. A JSON file with neither a `Connections`
nor a `Folders` array — and no `ConnectionType` marking it as a copied entry — is rejected
with a parse error telling you which RDM export to produce. That includes files that look
plausible, such as an inventory of `{"Name": ..., "Host": ...}` objects: importing one of
those as a single connection would be a worse answer than saying it is not an RDM export.
An export whose list is empty (`{"Connections": []}`) is still valid and imports zero
connections.

#### From SSH Config

1. Menu → **Import Connections…** (Ctrl+I) → **SSH Config** reads `~/.ssh/config` and the files in `~/.ssh/config.d/` without asking. To import another file, choose **SSH Config File** and select it
2. Each `Host` block becomes an SSH connection

#### From Ansible Inventory

1. Menu → **Import Connections…** (Ctrl+I) → **Ansible Inventory** reads, without asking, `/etc/ansible/hosts`, the inventories in `~/.ansible/` and any `inventory`, `inventory.yml`, `inventory.yaml`, `inventory.ini`, `hosts`, `hosts.yml` or `hosts.yaml` file in the directory RustConn was started from (usually your home directory when you start it from the desktop). To import another inventory, choose **Ansible Inventory File** and select it
2. Host groups become RustConn groups; hosts become SSH connections

#### From Libvirt / GNOME Boxes

1. Menu → **Import Connections…** (Ctrl+I) → **Libvirt / GNOME Boxes** (auto-scan) or select individual XML files
2. Each `<graphics>` element becomes a VNC, SPICE, or RDP connection

#### Post-Migration Checklist

- [ ] Re-enter passwords. Only a few sources carry them: Remmina (from the GNOME keyring), Remote Desktop Manager (a JSON export with credentials), Virt-Viewer and libvirt files. The import dialog stores those in your secret backend; `rustconn-cli import` does not store any password
- [ ] Verify SSH key paths (may differ between Windows and Linux)
- [ ] Test a connection from each protocol type
- [ ] Organize imported connections into groups
- [ ] Set up your preferred secret backend
- [ ] Delete the import source file if it contains sensitive data

### Configuration Sync Between Machines

RustConn stores all configuration in `~/.config/rustconn/`:

```
~/.config/rustconn/
├── config.toml           # Application settings
├── connections.toml      # Connections (hosts, ports, usernames)
├── groups.toml           # Group hierarchy and credentials
├── snippets.toml         # Command snippets
├── clusters.toml         # Broadcast clusters
├── templates.toml        # Connection templates
├── workspace_profiles.toml # Saved workspaces
├── custom_themes.json    # Custom terminal themes
├── scripts/              # Script library (.rsc files)
├── history.toml          # Connection history (local)
├── tombstones.toml       # Simple Sync deletion records (written once Simple Sync is used)
└── trash.toml            # Trash (local)
```

> **Note:** Smart Folders, global variables, keybindings, and all other application settings are stored inside `config.toml` — there is no separate `smart_folders.toml` file.

**Git (Recommended):**
```bash
cd ~/.config/rustconn
git init
echo "history.toml" >> .gitignore
echo "trash.toml" >> .gitignore
git add -A && git commit -m "Initial config"
git remote add origin <your-repo-url>
git push -u origin main
```

**Syncthing / rsync:**
```bash
rsync -avz ~/.config/rustconn/ user@remote:~/.config/rustconn/
```

**Tips:**
- `history.toml` and `trash.toml` are machine-local — exclude them from sync
- Passwords stored in KeePass/libsecret/Bitwarden are not in the config files — sync your vault separately
- After syncing, restart RustConn to pick up changes

---

## Cloud Sync

Synchronize connection configurations between devices and team members through any shared cloud directory (Google Drive, Syncthing, Nextcloud, Dropbox, USB drive — anything that syncs files).

### Group Sync

Group Sync is designed for teams. Each root group exports to a dedicated `.rcn` file using a Master/Import access model.

- **Master** — full control, exports changes to the sync file
- **Import** — read-only, imports changes from the sync file

**Enable Group Sync:**
1. Go to Settings → Cloud Sync → set a Sync Directory
2. Right-click a root group → Edit Group → **Cloud Sync** tab → set sync mode to "Master"
3. The group is exported to `<sync-dir>/<group-slug>.rcn`

**Import a shared group:**
1. Go to Settings → Cloud Sync → "Available in Cloud" section
2. Click "Import" next to the `.rcn` file
3. The group appears in the sidebar with a sync indicator (⟳)

Import groups are read-only for synced fields (name, host, port, protocol). Local-only fields (SSH key path, sort order, pinned status) remain editable. Changes from the Master are auto-imported when the file watcher detects updates (3s debounce).

**How Import matches the Master's file:** every connection and subgroup an Import creates remembers the ID it has on the Master, and later syncs match on that first. Renaming a connection or subgroup on the Master, or moving it to another group there, therefore renames or moves the Import copy in place: it keeps its history, pins and stored password. Anything without such a link — files written before 0.22.13, and Import groups built by versions before 0.23 — is matched by name and group path *inside* the synced group instead, and linked on that sync. The name of the synced group itself takes no part, so you can rename the local Import group (the "Import" button names it after the file, not after the Master's group) or move it under another group without changing what matches. A newer copy on the Master updates the matched connection and keeps your local-only fields; a connection the Master no longer has goes to Trash. Subgroups are rebuilt at their real depth, so a connection or subgroup the Master adds inside an existing subgroup lands there.

> **Current limitations:** a subgroup's description, icon and inherited settings are taken from the Master when the subgroup is created, but a later change to them on the Master is not synced. The Import copy is linked to the Master by ID only once a sync has seen it, so a rename on the Master made before the first sync with RustConn 0.23 still looks like one connection removed and another added.

Credentials are never synced — only variable names are included. Each team member configures their own secret backend values locally.

### Simple Sync

Simple Sync is for personal multi-device use. A single `full-sync.rcn` file contains all connections, groups, templates, snippets, and clusters with UUID-based bidirectional merge.

**Enable:** Settings → Cloud Sync → toggle "Sync everything between your devices"

Deletions are tracked via tombstones (auto-cleaned after 30 days). The `device_id` prevents circular self-sync.

**Global Variables** are synced too, matched by name:

- **Secret variables** never leave the device, and a sync never changes or deletes one. Marking a variable as secret removes its plain copy from the other devices.
- **Deleting or renaming** a variable in **Menu → Tools → Variables** deletes the old one on the other devices, unless it was edited there later. RustConn tells you at the start when another device deleted variables. `rustconn-cli var delete` and `rustconn-cli var set --secret` do it too, when Simple Sync is on: they leave the same tombstone. With Simple Sync off they leave none.
- **Deleting a connection or a group from the CLI** (`rustconn-cli delete`, `group delete`, `group delete --cascade`) records Simple Sync tombstones too, so the connection or group disappears on the other devices as it does after a delete in the window. A plain `group delete` records the group only, `--cascade` also its sub-groups and the connections it removed.
- **Edits:** the newer value wins, but only between two copies that each have an edit date. Variables from before RustConn 0.31 get one the first time you change them, so change such a variable once on each device, and from then on its edits are synced. Until then each device keeps its own value.
- **Update every device to 0.31 or later.** An older version does not know these deletions: it keeps a deleted variable and puts it back in the shared file. The updated devices ignore it as long as the tombstone is kept.

### SSH Key Inheritance

Groups can define SSH settings (auth method, key path, jump host, proxy jump, agent socket) that child connections inherit. This avoids duplicating key paths across dozens of connections and keeps `ssh_key_path` local-only per device. See [Network Mode and Where a Jump Host Comes From](#network-mode-and-where-a-jump-host-comes-from) for the bastion fields, which have their own three-tier resolution and are not gated on the key source.

### Flatpak: Granting Filesystem Access for Cloud Sync

Flatpak sandboxes restrict filesystem access by default. Cloud Sync requires read/write access to your sync directory (e.g. Google Drive, Syncthing, Nextcloud folder).

> **Automatic detection:** When selecting a sync directory in Flatpak, RustConn detects XDG Document Portal paths (temporary FUSE mounts that don't support inotify) and shows a warning dialog with the exact `flatpak override` command needed. You can copy the command directly from the dialog.

**Grant access to a specific directory:**

```bash
flatpak override --user --filesystem=/path/to/your/sync/folder io.github.totoshko88.RustConn
```

**Common examples:**

```bash
# Google Drive (via GNOME Online Accounts)
flatpak override --user --filesystem=xdg-run/gvfs io.github.totoshko88.RustConn

# Syncthing default folder
flatpak override --user --filesystem=~/Sync io.github.totoshko88.RustConn

# Nextcloud
flatpak override --user --filesystem=~/Nextcloud io.github.totoshko88.RustConn

# Dropbox
flatpak override --user --filesystem=~/Dropbox io.github.totoshko88.RustConn

# Custom path
flatpak override --user --filesystem=/mnt/shared/rustconn-sync io.github.totoshko88.RustConn
```

**Verify access:**

```bash
flatpak info --show-permissions io.github.totoshko88.RustConn | grep filesystem
```

**Revoke access:**

```bash
flatpak override --user --nofilesystem=/path/to/folder io.github.totoshko88.RustConn
```

After granting access, restart RustConn and set the sync directory in Settings → Cloud Sync.

> **Note:** You can also use [Flatseal](https://flathub.org/apps/com.github.tchx84.Flatseal) for a graphical interface to manage Flatpak permissions.

**Configure:**
1. Edit a group → SSH Settings section
2. Set SSH Key Path, Auth Method, Jump Host, SSH Proxy Jump, or Agent Socket
3. What decides whether a child connection picks each one up differs by field:

| Group setting | Inherited when |
|---------------|----------------|
| SSH Key Path | the connection's **Key Source** is *Inherit* |
| Auth Method | the connection's **Key Source** is *Inherit* |
| Jump Host / SSH Proxy Jump | the connection's **Network Mode** is *Inherit from group or global*, and it has no jump host of its own — whatever its protocol, and regardless of where it gets its SSH key |
| Agent Socket | the connection has none of its own |

The inheritance chain walks from the connection's immediate group up to the root, returning the first value found.

> **Changed in 0.20.9:** the bastion fields used to be gated on **Key Source** as well, which made a group jump host and a connection-level key file mutually exclusive, and RDP, VNC and SPICE inherited unconditionally with no way to refuse. **Network Mode** is now the single answer for all protocols. If you worked around the old behaviour by setting Key Source to *Inherit* on a connection that has its own key, you can set the key back.

### Credential Resolution

When connecting to a synced connection that references an unconfigured variable or secret backend, RustConn shows an interactive dialog instead of silently failing:

- **Variable Not Configured** — an `AdwAlertDialog` prompts you to enter the variable value and select a storage backend (see [Choosing a Secret Backend](#choosing-a-secret-backend)). Click "Save & Connect" to store the value and proceed, or "Cancel" to abort.
- **Secret Backend Not Configured** — shown when the connection's password source references a vault that isn't set up on this device. Choose "Enter Password Manually" to proceed with a one-time password prompt, or "Open Settings" to configure the backend first.
- **Vault Entry Missing** — if the vault is configured but the specific credential entry doesn't exist, a warning toast is shown ("Vault entry not found for '…'") and the connection proceeds without stored credentials; the protocol handler prompts for a password (RDP/VNC password dialog, SSH terminal prompt).

**Sidebar sync indicators** show the current sync state for each synced group:
- ⟳ (`emblem-synchronizing-symbolic`) — synced successfully, tooltip shows "Master — synced to cloud" or "Import — synced from cloud"
- ⚠ (`dialog-warning-symbolic`) — last sync operation failed, tooltip shows the specific error (e.g. "Sync error: Parse error: invalid JSON")

**Sync failure banner:** When a sync operation fails (manual *Sync Now* or background auto-export), a persistent `adw::Banner` appears below the header bar and stays until you dismiss it or the next successful sync clears it. Success messages still use transient toasts.

### Auto-Login with Stored Passwords

RustConn can automatically fill SSH password prompts using credentials stored in your vault. For this to work:

1. **Set Password Source to "Vault"** — in the connection dialog (Basic tab → Authentication → Password Source), select "Vault". Other sources (Prompt, None) will not trigger auto-login.

2. **Store the password in your vault** — use the "Load from vault" button (📂) to verify the password is retrievable. The lookup key format depends on your backend:
   - **KeePass/KDBX**: `RustConn/GroupName/ConnectionName (protocol)` — hierarchical path matching your group structure
   - **Keyring (libsecret)**: `RustConn/GroupName/ConnectionName (protocol)` — e.g. "RustConn/Production/MyServer (ssh)", or "RustConn/MyServer (ssh)" for a connection in no group
   - **Bitwarden/1Password/Passbolt/Pass/Proton Pass**: `rustconn/ConnectionName`

3. **Test before connecting** — click the ✓ button next to the password field to run a credential resolution test. It shows the exact lookup key used and whether the vault returned a password.

4. **How it works at connect time**:
   - RustConn resolves credentials from the vault asynchronously
   - The resolved password is cached in memory for the session
   - Most SSH connections hand the password to OpenSSH itself, so no prompt appears in the terminal (see [How an SSH password reaches the server](#how-an-ssh-password-reaches-the-server))
   - For the SSH connections listed there, and for Telnet and Serial, the password is typed when the terminal shows a password prompt. The prompt is detected in 15+ languages (English, German, French, Spanish, Ukrainian, Chinese, Japanese, Korean, etc.)
   - Passphrase prompts ("Enter passphrase for key…") are excluded to avoid sending the wrong secret

#### Using Variables for Auto-Login

Instead of storing passwords directly per-connection, you can use **Global Variables** (Menu → Tools → Variables) as a shared credential source:

1. **Set Password Source to "Variable"** — select "Variable" and choose the variable name from the dropdown (e.g. `RADIUS`, `DEPLOY_KEY`).

2. **Store the variable value** — go to Menu → Tools → Variables and create a secret variable with the password value. The value is stored in your configured vault backend.

3. **First-time connection on a new device** — if the variable has not been configured on this device yet, RustConn shows a **"Variable Not Configured"** dialog:
   - Enter the password value
   - Select a storage backend (see [Choosing a Secret Backend](#choosing-a-secret-backend))
   - Click "Save & Connect" to store the value and proceed immediately

   This dialog only appears once per device. After saving, subsequent connections use the stored value automatically.

4. **Sharing across connections** — multiple connections can reference the same variable. Update the variable value once and all connections pick up the new password at next connect.

#### Password Source Summary

| Source | Behavior | Auto-Login |
|--------|----------|------------|
| **Vault** | Resolves password from configured secret backend using connection name as lookup key | ✅ Yes |
| **Variable** | Resolves password from a named Global Variable stored in vault | ✅ Yes |
| **Script** | Executes an external command and uses stdout as password | ✅ Yes |
| **Inherit** | Looks for the group’s saved password. After a miss, continues only within the same backend profile and KeePass database | ✅ Yes |
| **Prompt** | Always asks for password at connect time | ❌ No |
| **None** | No password — relies on SSH keys or other auth methods | ❌ No |

**Common issues:**

| Symptom | Cause | Fix |
|---------|-------|-----|
| Password prompt appears despite vault configured | Password Source set to "Prompt" or "None" | Change to "Vault" or "Variable" in connection dialog |
| "Vault entry not found" toast | Entry name in vault doesn't match lookup key | Use ✓ test button to see expected key, rename vault entry |
| "Variable Not Configured" dialog appears | Variable value not stored on this device | Enter the value and click "Save & Connect" |
| Password sent but rejected | Wrong password stored in vault | Update the vault entry with correct password |
| Non-English prompt not detected | Unsupported language | Open an issue — we support 15+ languages |
| KeePass lookup fails | Database locked or wrong path | Check Settings → Secrets → KDBX path and password |

---

## Security

### App Lock

App Lock asks for a password before RustConn can be used. Turn it on in **Settings → Secrets → App Lock → Set Up…**. It is off by default, and the password needs at least 8 characters.

**When it locks**
- **At start:** the lock window is the only thing shown. No connection is loaded, and no startup action, tunnel or restored session runs, until the password is right.
- **After inactivity:** set the minutes in the App Lock dialog; 0 (the default) never locks. Only input in RustConn's own windows counts, so typing in an external viewer does not keep it unlocked. The minutes do not run while the computer is suspended, so a long sleep does not lock on waking; **With the screen** below covers that.
- **With the screen:** when the screen locks or the computer suspends (on by default). The Flatpak notices neither without the override described in [INSTALL.md](INSTALL.md), and the Snap does not notice a suspend.
- **By hand:** **Lock RustConn** in the main menu. It has no default shortcut; bind one in **Settings → Interface → Keyboard Shortcuts**.

**While it is locked**, every RustConn window is hidden, detached and group windows included, and each comes back after the unlock. Sessions, tunnels and recordings keep running. Every lock, by hand or after inactivity as well as with the screen, takes the SSH keys RustConn added out of the agent and stops the persistent Bitwarden CLI. An unlocked KeePass database or Bitwarden session is a separate lock, though: App Lock does not close it, and the key button in the sidebar still shows its own state. The tray menu lists no connections and only opens the lock window, notifications that name a connection are not sent while it is locked (those already in the shell stay there), and what a second launch asks for (`rustconn --connect …`, an opened file) waits for the unlock. RustConn can be quit without the password only while no session is open. Closing the lock window while sessions are open is refused the same way. A logout, a shutdown or a termination signal (`kill`) still ends RustConn: it closes the sessions and saves its state as Quit does, without asking for the password.

**The portable file passphrase is not forgotten.** A passphrase of the portable encrypted file that is already unlocked stays in memory while RustConn is locked, until you lock the store from **Settings → Secrets** or quit.

**On the command line**, `rustconn-cli` asks for the same password before every command, whether or not the window is unlocked, and remembers nothing between runs. The question goes to the terminal, so pipes and `--password-stdin` keep working. **A script, cron job or service with no terminal is refused while App Lock is on.** See the [CLI reference](CLI_REFERENCE.md#app-lock).

**Encrypting the files.** Without it, App Lock only guards the two programs: `connections.toml` and the other files stay readable to anyone who can use your account, who can also remove the lock by deleting `app_lock.toml` next to `config.toml`. Turn on **Encrypt connections and settings** in the App Lock dialog to encrypt them under the same password (AES-256-GCM, with the key protected by Argon2id). It is off by default.

> **If you forget the password with encryption on, your connections and settings are lost.** Nobody can recover them. Keep the password in a password manager.
>
> **The same goes for `app_lock.toml`**, which holds the key to the files, itself encrypted under the password. Without that file RustConn stays locked, whatever you type. Every settings backup made with encryption on contains it, so make one after turning encryption on; to recover, take `app_lock.toml` out of that archive and put it next to `config.toml`.

| Encrypted | Not encrypted |
|-----------|---------------|
| Connections, groups, templates, snippets, clusters, workspaces | Session logs and recordings |
| Settings, global variables, credential backend settings | Scripts, custom terminal themes, RDP known hosts |
| History, trash, sync state, the sessions to restore, the last route of each connection | Cloud Sync files, `.rcn` files and other exports |
| The copies RustConn puts aside (`.bak`, `.unreadable-…`) | `credentials.enc` and `credentials-portable.enc`, which have their own encryption |

- Language, renderer and colour scheme are repeated in a readable `early_ui.toml`, because RustConn needs them before it can ask.
- A settings backup made with encryption on is encrypted too, and opens with the password in force when it was made. To restore it on another computer, restore it there before setting up App Lock; RustConn asks for the backup's password at the next start. A backup made under the App Lock in use now restores as usual, also after a password change.
- Changing the password does not change the key that encrypts the files. Someone who has an old backup and knows the old password can therefore still open them. If the old password has leaked, turn encryption off and on again, which makes a new key.
- Turning the encryption or App Lock off writes plain files again. If that is interrupted (a crash, a full disk), the next unlock encrypts the files again; turn it off once more. Do it before going back to a RustConn older than this feature. Such a version cannot read the encrypted files and stops at start with an error; it leaves them as they are, with two exceptions: its `rustconn-cli history clear --force` replaces the encrypted history with an empty one, and a file that does not exist yet (for example `snippets.toml` before the first snippet) is created in plain text by its `rustconn-cli`.
- If the files are encrypted while another RustConn window is already running, for example by restoring a backup, that window cannot save any more and says so. Restart it. A `rustconn-cli` command that runs meanwhile fails the same way and writes nothing; run it again.
- A file found in plain text among the encrypted ones (left by an interrupted switch-over, or created by an older RustConn) is still read, and RustConn warns about it; the next save encrypts it. A damaged copy (`.bak`, `.unreadable-…`) does not keep you from turning the encryption off, but it then stays encrypted under a key that no longer exists, and RustConn names it.
- Each unlock derives the key with Argon2id, which needs 64 MiB of memory and takes about half a second on a current computer, a few seconds on a slow one. The Flatpak and the Snap work the same way, with the files in their own configuration directory (see below).
- Files written before you turned encryption on may survive in disk snapshots, old backups and unused disk space. RustConn cannot erase those.
- While RustConn runs, also while it is locked, the key is in its memory, because sessions and saves go on.

**What it does not do.** External viewers (FreeRDP, TigerVNC and others) are windows of other programs and stay on screen. Lock your desktop session as well when you leave the computer.

**A forgotten password cannot be recovered.** With encryption off, quit RustConn, delete `app_lock.toml` from its configuration directory (`~/.config/rustconn`; `~/.var/app/io.github.totoshko88.RustConn/config/rustconn` in the Flatpak, `~/snap/rustconn/current/.config/rustconn` in the Snap) and set App Lock up again; connections and saved passwords are not affected. With encryption on, there is no way back in: move the configuration directory away and restore an unencrypted backup, if you have one. The lock file never holds the password.

**A damaged `app_lock.toml`** keeps RustConn locked: the lock window and `rustconn-cli` name the file and accept no password. With encryption off, delete it as above. With encryption on, take `app_lock.toml` out of the latest settings backup made with encryption on and put it in its place; it opens with the password that was in force when that backup was made.

**A forgotten password with sessions open.** Quit and closing the lock window are refused while a session is open, so end RustConn from outside: `kill` its process (or log out). The open sessions end with it and are not restored unless you use Restore sessions on startup; then follow the steps above. If the lock window says that the App Lock settings cannot be read, `app_lock.toml` is damaged: with encryption off, delete it as above; with encryption on, restore it from a settings backup (the archive holds a copy).

### Several Credential Backends

You can use more than one password store at the same time, for example the system keyring for most connections and Bitwarden for a few, or two Bitwarden accounts (home and work) side by side. With one store nothing changes: every connection uses the **default** backend set in **Settings → Secrets**.

- **For one connection:** with **Password Source** set to **Vault**, turn on **Use a different backend** and pick one under **Backend**. The default backend is selected first, so nothing changes until you pick another. **New Backend…**, the last entry, opens a three-step dialog: the type (the default backend's type is preselected) and the name, then that type's settings, then the sign-in command, the status check and **Create**. A Bitwarden account that has not signed in yet shows **Not signed in**, which is not an error: run the command shown on the last step once in a terminal. For KeePass the last step shows whether the database file chosen in the step before exists, and **Create** needs that file to be chosen. Off, the connection uses its group's backend, else the default; the switch's subtitle says which (for example *Using: Work vault, from group Servers*). Turning the switch off keeps the choice for when you turn it on again.
- **For a group:** the same switch in **Edit Group → Identity** applies to every connection beneath it that does not choose its own, and to the group's own password.
- **Managing them:** once a second backend exists, **Settings → Secrets → Backends…** lists them. There you can name the default and edit, add or remove the others. Removing one names the connections and groups that use it.

Things to know:
- **Bitwarden backends** each keep their own `bw` data directory (readable only by you), session and sync, so two accounts stay signed in at once. Sign one in once with the command its dialog shows (`BITWARDENCLI_APPDATA_DIR="…" bw login`), or enable the API key in it and press **Unlock**. Set **Bitwarden Server** for a self-hosted or EU account. They always run the `bw` command; the `bw serve` speed-up applies to the default backend only.
- Secrets a backend keeps in the system keyring (master password, token, passphrase) are stored under their own entries. Removing the backend removes them, signs its Bitwarden account out on this computer and deletes its data directory. Passwords stored in the backend itself are never deleted.
- Saving, loading, testing, renaming and deleting a password follow the connection's backend. When changing a connection’s backend or pasting a copy, RustConn checks the destination before saving the connection. An occupied destination leaves the original binding and both passwords unchanged; no clipboard copy is created. After a move, a password still used by another connection or group stays in the source. **Changing a group's backend moves no password.** To bring the saved passwords along, use **Move Saved Passwords…** in the group's dialog: pick the backend they are in, check the count and confirm. The count includes saved passwords owned by subgroups that follow this backend. A password not found there is skipped. RustConn checks the destinations before copying: if a destination already holds another record, or different entries would overwrite each other, no passwords are moved. RustConn copies all entries before removing any source password and keeps sources still used by another connection. RustConn lists the conflicting entries with their group paths. If both profiles lead to the same KeePass entry, RustConn leaves it in place. If the copy succeeds but RustConn cannot confirm removal from the source, it names the entry and both stores. This can happen when two accounts can access the same remote entry: RustConn does not delete it unless it can tell the records apart.
- Backends are kept in `secret_backends.toml` next to `config.toml`. The choice of backend stays on this computer: it is not written to Cloud Sync files nor to native exports, and a `.rcn` import keeps the choice the file has. A connection that names a backend missing here (for example after a sync, or after removing it) shows a warning in its editor, uses the default backend for reading, saving and deleting its password, as if it had not chosen one, and says so in its editor; choose another backend there, or switch **Use a different backend** off, to end the warning.
- The backend transfer in Settings → Secrets uses the default backend. `rustconn-cli` reads and writes a connection's password in its backend when it can open that type (KeePass, the system keyring, the encrypted file, `pass`), and refuses for the others rather than touch the default store.

**Using an entry you already have (Bitwarden, 1Password, Passbolt, Proton Pass, `pass`, KeePass).** Normally RustConn keeps a connection's password in an entry of its own. To use one you already keep in the vault instead, open the connection, set **Password Source** to **Vault**, turn on **Use an existing vault entry** and press **Entry → Choose…**: the login entries of the backend the connection uses (its own choice, else its group's, else the default) are listed with a search field (name, user or host). If a Bitwarden vault is locked, the list asks for its master password first; the other stores unlock outside RustConn (`op signin`, the GPG agent, the database password in Settings → Secrets), and the list says what failed when they are locked. The chosen entry's username fills an empty **Username** field. RustConn only reads that entry, it never changes, moves, renames or deletes it, also when the connection is renamed or changes backend. Turning the switch off shows the **Password** field again and keeps the entry for when you turn it back on. Choosing another backend clears the entry, since its entries belong to another account. Like the backend, the choice stays on this computer: Cloud Sync files and native exports leave it out. `rustconn-cli` does not read such entries: `secret get` and `secret set` refuse the connection with a message naming the entry.

**Creating a connection from a vault entry.** When your password store lists its entries (Bitwarden, 1Password, Passbolt, Proton Pass, `pass` or a KeePass database), choose **New Connection from Vault Entry…** in the main menu or the sidebar's menu, next to **New Connection**. The connection editor opens with the vault's entries over it; with a group selected in the sidebar, the new connection goes in that group and the entries are those of the backend it uses. Pick an entry and the editor fills in the **Name** (the entry's title), the **Host**, **Port** and **Protocol** from its URL, and the **Username**, and sets the password to read from that entry. The URL's scheme picks the protocol: `ssh://`, `sftp://`, `rdp://`, `vnc://`, `spice://`, `telnet://`, `mosh://`, `winrm://`, and `http(s)://` for a Web connection; `ssh://admin@db01:2222` gives SSH to `db01` on port 2222 as `admin`. An entry without a scheme (`db01:22`, `user@host`) fills in host, port and user and leaves the protocol as it is. Everything stays editable before you press **Create**. In `pass`, the username and URL come from `user:`/`login:` and `url:` lines after the password. A store that lists no entries (the system keyring, the encrypted files) is named in a message instead.

**Bitwarden organizations.** The list includes the entries of every organization and collection your account can reach. When there are any, each entry shows where it comes from (**Personal** or the organization's name), and a filter at the top shows all entries, the personal ones or one organization's. For an account in at least one organization, Bitwarden in **Settings → Secrets** (or in the dialog of a Bitwarden backend under **Backends…**) shows **Save In**, whose **Choose…** decides where RustConn creates the entries it saves: **Personal vault** (the default; only you see them) or an organization's collection, which everyone with access to that collection sees. The row appears once the vault is unlocked, since only then can RustConn see the organizations; a personal account never sees it. Changing it affects new entries only: an entry RustConn already saved stays where it is. Like the backend, the choice stays on this computer.

**How Bitwarden reads passwords.** A connect reads the password from `bw`'s local copy of the vault and does not wait for `bw sync`, which downloads the whole vault and takes seconds on a large one. When the last sync is more than ten minutes old, one runs in the background after the read, one per account; only that account's next read waits for it, and it never runs while the vault is being unlocked. So: a password changed in another Bitwarden app is used once a sync has run. When a server refuses the old password, RustConn syncs before it asks again, so the retry uses the new one. An item created elsewhere shows up in the entry lists after the next sync. Once RustConn has found a connection's item, it remembers the item's id and reads that item alone next time instead of searching the vault.

### Choosing a Secret Backend

| Backend | Best For | Security Level |
|---------|----------|---------------|
| System Keyring (libsecret) | Desktop Linux with GNOME Keyring or KDE Wallet | High — OS-managed, session-locked |
| macOS Keychain | macOS (default there) | High — OS-managed via Security.framework |
| KeePassXC | Users who already use KeePassXC | High — AES-256 encrypted database |
| Bitwarden | Teams using Bitwarden | High — cloud-synced, E2E encrypted |
| 1Password | Teams using 1Password | High — cloud-synced, E2E encrypted |
| Passbolt | Self-hosted team password management | High — GPG-based |
| Pass (passwordstore.org) | CLI-oriented users, git-synced passwords | High — GPG-encrypted files |
| Proton Pass | Users of Proton Pass | High — cloud-synced, E2E encrypted |
| KDBX File | Offline/air-gapped environments | High — AES-256, local file only |
| Encrypted-file fallback | Systems with no usable keyring (headless, minimal desktops) | Medium — AES-256-GCM, but key sits on the same disk (obfuscation at rest, not a boundary) |
| Portable encrypted file | Sharing one password set across your own machines, including Linux ↔ macOS | High — AES-256-GCM under an Argon2id passphrase; the key is never written to disk |

Configure your preferred backend in Settings → Secrets. A connection password is saved only to the selected backend: when it refuses a write, RustConn reports it instead of moving the password elsewhere. Reading can also look in this computer's encrypted file (**Also read from the encrypted file**). Secret variables have their own fallback to the system keyring, described under **Fallback Behavior** below.

Most backends (Bitwarden, 1Password, Passbolt, Pass, Proton Pass and KeePassXC) also carry two per-backend options on their Secrets-page group: **Read-only mode**, so RustConn reads but never writes to a vault another tool owns, and **Search from vault root**, so a lookup that misses RustConn's own scoped path falls back to searching the whole vault. Both widen or restrict *reading* only — saves always target RustConn's scoped path. See [Settings → Secrets](#secrets-page).

### Portable Encrypted File (cloud-syncable)

Every other backend ties credentials to one machine or one vendor's vault. This
one puts them in a single file that you control the key to, so it can live in
Dropbox, Google Drive, Nextcloud or Syncthing and open on any machine — Linux and
macOS included.

**Setting it up on the first machine**

1. Settings → Secrets → **Backend** → *Portable encrypted file*. The row's
   subtitle then describes the choice, so you can confirm it took effect.
2. **File path** — Browse to a folder your cloud client syncs, and name the file
   (the default name is `credentials-portable.enc`). Leave the field empty to use
   the default location, which the placeholder shows. A leading `~/` is expanded.
3. **Passphrase** — choose one, then repeat it in **Confirm passphrase**
4. **Save passphrase** — optional; see below
5. **Set up the file → Create File** — writes the file now and tells you where.
   Do this before relying on it: it is how a mistyped folder gets caught here
   rather than later, as a failure to save a password.
6. **Existing passwords → Copy Credentials** — re-encrypts the passwords already
   stored on this machine with your passphrase and writes them into the portable
   file. The originals are kept, so nothing is lost either way.

The **File** row above the passphrase reports the file's state throughout —
whether it exists, how many passwords are in it, or that it cannot be read.

**Setting it up on the second machine**

Wait for the file to sync, then point Settings → Secrets at it and enter the same
passphrase. **Create File** checks that the passphrase opens the delivered file
without changing it, so you find out here rather than on the first connection.
There is nothing to import: the file already contains everything.

**Coming from KeePassXC, the system keyring or a vault**

*Copy Credentials* only reads the machine-bound encrypted file. To bring
passwords in from any other store, use Settings → Secrets → **Move between
stores → Copy Passwords…**, pick the store they are in now under *From* and the
portable file under *To*, and the dialog reports how many entries the pair
covers before you confirm.

The transfer copies; it never removes anything from the source. It moves the
passwords of every connection and group set to **Vault**, plus secret variables
that RustConn stores itself — a variable pointing at an entry you maintain
elsewhere (a custom KeePass path or vault entry name) is left alone. Entries that
exist in a vault but were not created by RustConn are not touched either: nothing
in the connection list names them.

The dialog counts entries as it goes and offers **Stop**. Stopping takes effect
after the entry in progress, never in the middle of one, and the report then says
how many entries were never looked at — so a run you stopped is not mistaken for
one that failed. Everything already copied stays where it is, and running the
copy again finishes the rest.

**Choosing the passphrase**

The passphrase field says when what you have typed would not take long to guess.
It is advice, not a rule: the same field is how an existing file is opened, so
nothing is ever refused for being weak, and the warning only appears for a file
being created. Length does most of the work — several unrelated words beat a
short string of symbols and are easier to remember. RustConn has no wordlist, so
it cannot tell you that a common password is common; it can only tell you when a
passphrase is short or repetitive.

**Changing the passphrase**

Settings → Secrets → **Passphrase → Change Passphrase…** asks for the current
passphrase and the new one together, then re-encrypts every password in the file
under the new one and reports how many.

It is all-or-nothing: if one entry cannot be read the change is abandoned and the
file stays as it was, rather than leaving you with a file that opens but is
missing credentials. If a copy of the passphrase is kept on this computer, save
your settings afterwards — until you do, this computer still remembers the old
one and will ask for the new one on the next start.

What changing the passphrase does **not** do is protect what has already left.
Anyone holding the old passphrase and an old copy of the file still reads every
password that was in it at the time. If the old passphrase was exposed, change
the passwords themselves too.

**Saving the passphrase**

The **Save passphrase** selector decides whether you retype it every session:

| Choice | Effect |
|--------|--------|
| Don't save | Asked once per session, on the first connection that needs a credential |
| Encrypted file | Stored on *this* machine, encrypted with this machine's key. The portable file stays portable; only the convenience copy is local |
| System keyring | Stored in GNOME Keyring / KDE Wallet / macOS Keychain |

Choosing "Don't save" removes any copy that was previously stored.

**If the passphrase is not available**, the first connection that needs a stored
password shows an unlock dialog. Enter the passphrase and the connection
continues; it is kept in memory for the rest of the session.

**What to know before relying on it**

- **There is no recovery.** The passphrase is the only key. RustConn cannot reset
  it, and no copy of it exists in the file. This is why the setup asks you to
  type it twice.
- **Use one machine at a time.** Each save rewrites the whole file. If two
  machines both save while offline, the sync client keeps one version and the
  other machine's additions are lost. Adding passwords on one machine at a time
  avoids this entirely.
- **The file is safe to sync, but it is still a file.** Anyone who obtains it can
  attempt to guess the passphrase offline. Argon2id makes that slow and expensive
  — a long passphrase makes it impractical.
- **Keep the machine-bound copy.** "Copy Credentials" does not delete the
  originals on purpose: they are your fallback on this machine if the passphrase
  is ever lost.

`rustconn-cli secret get`, `set` and `delete` work with this backend too. If the
passphrase is not saved locally, the CLI prompts for it; in a script or a shell
with no terminal it reports that it cannot ask, rather than hanging.

**Fallback Behavior:**

This describes **variable** secrets only. Connection and group passwords behave differently — see **Also read from the encrypted file** in the Secrets settings above, where reads may fall back and writes never do.

When the preferred backend (e.g., KeePassXC) cannot be reached — database password not configured, database file locked, or CLI tool not installed — RustConn falls back to the system keyring (libsecret) for both reading and writing a variable's secret. This requires **Also read from the encrypted file** in Settings → Secrets (enabled by default; it was labelled "Enable fallback" up to 0.21.2).

- **Reading:** If KeePass returns no result, RustConn checks libsecret before showing the "Variable Not Configured" dialog
- **Writing:** If KeePass save fails, the secret is stored in libsecret instead
- **Variable Not Configured dialog:** When a connection requires a variable that has no value on this device, a dialog appears letting you enter the value and choose which backend to store it in — this choice is respected regardless of the global preferred backend setting

> **Tip:** If you see the "Variable Not Configured" dialog repeatedly, check that your KeePass database password is configured in Settings → Secrets. Without it, RustConn cannot read or write entries in the database.

### Credential Hygiene

- Use **SSH keys** instead of passwords whenever possible (Ed25519 or ECDSA recommended)
- Use **FIDO2/Security Keys** for the strongest SSH authentication (requires OpenSSH 8.2+)
- Set **Password Source** to a vault backend rather than storing passwords in the RustConn config
- Use **Group Credentials** to avoid duplicating the same password across multiple connections
- Enable **Inherit from Group** on child connections to centralize credential management
- Rotate credentials regularly; RustConn resolves passwords from the vault at connection time

### Network Security

- RustConn performs a **pre-connect port check** before establishing connections
- SSH connections verify host keys via the system `known_hosts` file
- **SSH keepalive** — `ServerAliveInterval=15` + `ServerAliveCountMax=3` applied by default to all SSH sessions, detecting dead connections within ~45 seconds instead of relying on TCP timeout. Override via Custom Options if your server requires different values
- **Network change detection** — `gio::NetworkMonitor` reacts to interface changes immediately (stale socket cleanup + auto-reconnect), preventing hanging sessions after VPN/WiFi switches
- **ControlPersist=60s** — short master socket lifetime reduces the window for stale multiplexed connections after network changes
- Use **SSH Proxy Jump** for connections behind bastion hosts
- Use **Zero Trust providers** to eliminate direct SSH exposure
- Enable **session logging** for audit trails

---

## Troubleshooting & FAQ

### Frequently Asked Questions

**Where are my passwords stored?**
Depending on your configured secret backend: libsecret (desktop keyring), macOS Keychain (on macOS), KeePassXC (database), KDBX file (local encrypted file), Bitwarden/1Password/Passbolt (cloud vault), Pass (GPG-encrypted files), or the app-managed encrypted-file fallback (AES-256-GCM, used when no keyring is available). Connection files themselves never contain actual passwords.

**How do I migrate RustConn to another machine?**
Use [Backup & Restore](#backup--restore): Backup on old machine → copy ZIP → Restore on new machine → restart. Re-enter passwords or configure the same secret backend.

**Can I use RustConn without a secret backend?**
Yes. libsecret (desktop keyring) is used by default. If unavailable, use a local KDBX file as a fully offline backend.

**How do I share connections with my team?**
Export (Menu → **Export Connections…**, Ctrl+Shift+E) in Native `.rcn`, SSH Config, or CSV format → send to colleagues → they import via Menu → **Import Connections…** (Ctrl+I). For a group the whole team keeps in step, see [Group Sync](#group-sync). Passwords are never included.

**Why does RustConn ask for my keyring password on startup?**
Your desktop keyring may be locked. Configure it to unlock automatically on login, or switch to a different secret backend.

**RustConn says it crashed last time — where is the log?**
When RustConn hits a Rust panic it writes a report to `$XDG_STATE_HOME/rustconn/crash-<timestamp>.log` (usually `~/.local/state/rustconn/`; on a system without a state directory it uses the OS data directory). The next launch shows a banner with an **Open Log** button, which opens the file and clears the saved logs so the banner does not keep returning. The log stays on your machine and is never sent anywhere automatically — open it and review it before attaching it to a bug report, since a panic message can contain data from your session. This covers Rust panics only: a crash inside a C library such as GTK or VTE (a `SIGSEGV`) does not go through this and leaves no crash log, so run RustConn from a terminal to capture its output if you need to report one of those.

**How do I connect to a host behind a jump server?**
Pick a **Jump Host** or set the **ProxyJump** field on the SSH connection dialog's Protocol tab, in the Connection group (e.g., `user@bastion.example.com`). Chain multiple jump hosts with commas.

**How do I reset RustConn to default settings?**
```bash
mv ~/.config/rustconn ~/.config/rustconn.backup
```

**My External RDP session disconnects (or goes fullscreen) when I press a key combo.**
That is a built-in shortcut of the FreeRDP SDL client, which uses **Right Shift** as the modifier (e.g. Right Shift + D disconnects, Right Shift + G releases the keyboard/mouse). You can remap or disable these in `sdl-freerdp.json` — see [External FreeRDP Keyboard Shortcuts](#external-freerdp-keyboard-shortcuts-right-shift-hotkeys) for the exact Flatpak path and ready-to-use JSON.

### Connection Issues

1. Verify host/port: `ping hostname`
2. Check credentials
3. SSH key permissions: `chmod 600 ~/.ssh/id_rsa`
4. Firewall settings

### Libvirt VM Hostname Resolution (NSS Module)

If connecting to libvirt VMs by hostname fails, install the libvirt NSS module:
```bash
# Fedora
sudo dnf install libvirt-nss
# Debian/Ubuntu
sudo apt install libnss-libvirt
```
Add `libvirt libvirt_guest` to the `hosts` line in `/etc/nsswitch.conf`.

**Flatpak users:** Use the VM's IP address instead of hostname, or configure a local DNS entry.

### 1Password Not Working

1. Install 1Password CLI from 1password.com/downloads/command-line
2. Sign in: `op signin`
3. Or use service account: set `OP_SERVICE_ACCOUNT_TOKEN`
4. Select 1Password backend in Settings → Secrets

### Bitwarden Not Working

See [BITWARDEN_SETUP.md](BITWARDEN_SETUP.md) for a detailed guide.

Quick checklist:
1. Install Bitwarden CLI (Flatpak, Snap and native Linux: Menu → **Components**; or natively `npm install -g @bitwarden/cli`)
2. **Flatpak only, and the usual cause of "Not logged in":** run `bw` so that it uses the same state directory as the application. A Local Shell tab is a *host* shell, so `bw login` there writes somewhere RustConn does not read. See [BITWARDEN_SETUP.md](BITWARDEN_SETUP.md#where-the-cli-keeps-its-login-state).
3. For self-hosted: `bw config server https://your-server` before logging in — same directory caveat applies
4. Login: `bw login` → Unlock from Settings → Secrets
5. Select Bitwarden in Settings → Secrets and read the **Status** line; it says what is still missing
6. For 2FA (FIDO2, Duo): use API key authentication
7. Enable "Save to system keyring" for auto-unlock

### System Keyring Not Working

1. Ensure a Secret Service provider is running and unlocked (GNOME Keyring, KDE Wallet). RustConn talks to it over D-Bus itself and does not need the `secret-tool` program
2. Flatpak: the provider has to run in your desktop session on the host
3. Snap: `sudo snap connect rustconn:password-manager-service`
4. Settings → Secrets reports "No keyring service responding" while no provider answers. To look at the stored items yourself, `secret-tool search application rustconn` lists them (`libsecret-tools` on Debian and Ubuntu)

### Passbolt Not Working

1. Install `go-passbolt-cli` from github.com/passbolt/go-passbolt-cli
2. Configure: `passbolt configure --serverAddress https://your-server.com --userPrivateKeyFile key.asc` (if you enter the passphrase in RustConn's Passbolt settings, you can leave `--userPassword` out of the CLI config; RustConn passes it through the environment, never the command line)
3. Verify: `passbolt list resource`

### KeePass Not Working

RustConn opens the KeePass database directly by file (`.kdbx`); it does not use KeePassXC's browser-integration protocol.

1. Install KeePassXC (for the `keepassxc-cli` helper and the app itself)
2. Select the KeePassXC/KDBX backend and set the KDBX path in Settings → Secrets, then unlock with the database password (optionally cached in the system keyring)
3. Flatpak: `keepassxc-cli` on the host is detected automatically via `flatpak-spawn --host`
4. **YubiKey / Challenge-Response databases:** supported. Set the slot in the KeePass settings; when a touch is required RustConn shows a "touch your key" banner while `keepassxc-cli` blocks — on connect and password load as well as on save. If the key blinks and nothing happens, press it: the banner confirms RustConn is waiting on the hardware, not stalled.

### Pass (passwordstore.org) Not Working

1. Install `pass`: `sudo apt install pass` or `sudo dnf install pass`
2. Initialize store: `pass init <gpg-id>`
3. Select Pass backend in Settings → Secrets

### Proton Pass Not Working

1. Install the Proton Pass CLI (`pass-cli`) as described at protonpass.github.io/pass-cli and check that `pass-cli --version` runs. Flatpak: install it from Menu → **Components** instead (a `pass-cli` on the host is not visible in the sandbox; a native Linux package can install it there too); RustConn downloads the build listed in Proton's release manifest and refuses it unless its SHA-256 matches
2. Sign in: `pass-cli login` (web login, including SSO and security keys) or `pass-cli login --personal-access-token …`. `pass-cli info` shows the account. A personal access token session ends after 2 hours
3. Select Proton Pass in Settings → Secrets. "Not signed in" there or "Not logged in to Proton Pass" on connect means the CLI has no session: sign in again
4. A session locked with `pass-cli session lock` refuses every lookup until `pass-cli session unlock`
5. **Flatpak: sign in inside the sandbox.** `pass-cli` keeps its session in its data directory, which is `~/.var/app/io.github.totoshko88.RustConn/data/proton-pass-cli` in the sandbox and `~/.local/share/proton-pass-cli` on the host, so a `pass-cli login` in a host terminal or a Local Shell tab (a host shell) signs in a session RustConn does not read. Use the **Sign In** button in Settings → Secrets → Proton Pass: in the Flatpak (and the Snap) it runs `pass-cli login` in a terminal inside RustConn. Click the link it prints to finish in your browser; the window closes and the status updates once you are signed in. If the login fails, the window stays open with the error. For a personal access token, or to run another `pass-cli` command in the sandbox, use your own terminal application:

   ```bash
   flatpak run --env=PROTON_PASS_LINUX_KEYRING=dbus \
     --command="$HOME/.var/app/io.github.totoshko88.RustConn/cli/proton-pass/pass-cli" \
     io.github.totoshko88.RustConn login --personal-access-token …
   ```

   Replace `login …` with `info`, `logout` or `session unlock` as needed. `PROTON_PASS_LINUX_KEYRING=dbus` is required: by default `pass-cli` keeps the key that encrypts its session in the kernel keyring, which the Flatpak sandbox blocks, so it would fail before reaching Proton. RustConn sets the same variable on every `pass-cli` it runs in the Flatpak, the **Sign In** terminal included, so the key goes to your Secret Service keyring (GNOME Keyring, KWallet) and the session survives a reboot

### Embedded RDP/VNC Issues

1. Check IronRDP/vnc-rs features enabled
2. For external: verify FreeRDP/TigerVNC installed
3. Flatpak: FreeRDP (SDL3) is bundled; Snap: FreeRDP's X11 client (`xfreerdp3`) is bundled (since 0.22.7). In both, VNC uses the embedded vnc-rs client (an external TigerVNC needs host display access and is not downloadable in the sandbox)
4. HiDPI: use Scale Override in connection dialog
5. Clipboard not syncing: ensure "Clipboard" is enabled in RDP settings
6. RD Gateway: the embedded IronRDP client tunnels through the gateway itself; only a target on a port other than 3389 falls back to external FreeRDP
7. **RDP feels slow / low frame rate (H.264 GFX):** on a packaged install the embedded RDP client's H.264 decoder is refused unless Cisco's own OpenH264 binary is present, so it falls back to the slower RemoteFX path. Enable H.264 with **Settings → Connection → Media Codecs**, then the **Download** button (opt-in, downloads Cisco's binary on your consent), or point `RUSTCONN_OPENH264` at a blob you downloaded from `ciscobinary.openh264.org` yourself. It takes effect on the next RDP connection — reconnect any open session. Headless: `rustconn-cli codec download-h264 --accept-cisco-license`.

### Session Restore Issues

1. Enable in Settings → Interface → Session Restore
2. Check maximum age setting
3. RustConn saves the open sessions whenever it quits (closing the window, Ctrl+Q, **Quit** in the tray menu, a logout, `kill` or Ctrl+C) and when it hides to the tray. After `kill -9`, a crash or a power cut, the next start reopens the sessions saved at the last of these

### Tray Icon Missing

1. Requires the `tray` build feature (`tray-macos` on macOS); the packaged builds have it
2. Check DE tray support
3. Some DEs need extensions
4. Turning on the **System Tray** switch (Settings → Interface) takes effect after a restart
5. Without a tray icon, **Minimize to tray** does nothing: closing the window closes it

### KDE Plasma and Wayland

**Tray icon does not raise the window.** Plasma hands every tray click an activation token, and RustConn passes it to the window (0.25.0+). Without a token KWin only flashes the taskbar entry. If it still does, check that the click really reaches the app: run `RUST_LOG=rustconn=debug rustconn` and look for `handling tray message` when you click. On GNOME the tray needs the AppIndicator extension; a tray host that sends no token can still get a refused raise.

**File dialogs do not open, or theme and notifications are wrong.** GTK 4 uses `xdg-desktop-portal` and the portal backend of your desktop. RustConn checks this at startup and shows "Desktop portal not found…" (and a `portal_check` line in the log) when the service or its file-chooser backend is missing. Install `xdg-desktop-portal` plus `xdg-desktop-portal-kde` (KDE), `xdg-desktop-portal-gnome` (GNOME) or `xdg-desktop-portal-gtk`, then log out and in. To check by hand:

```bash
busctl --user get-property org.freedesktop.portal.Desktop \
  /org/freedesktop/portal/desktop org.freedesktop.portal.FileChooser version
systemctl --user status xdg-desktop-portal xdg-desktop-portal-kde
```

**External terminal for 1Password sign-in.** The button tries `xdg-terminal-exec`, `ptyxis`, `kitty`, `foot`, `alacritty`, `gnome-terminal`, `konsole`, `xfce4-terminal` and `xterm` in that order and uses the first one found in `PATH`. Install one of them, or sign in with `op signin` yourself.

**Flatpak on a KDE host.** The Flatpak build uses the GNOME runtime, which runs on Plasma. The tray, file dialogs and notifications go through the host's `xdg-desktop-portal-kde` and `StatusNotifierWatcher`, so the portal checks above apply to the host, not to the sandbox.

### Debug Logging

```bash
RUST_LOG=debug rustconn 2> rustconn.log

# Module-specific
RUST_LOG=rustconn_core::connection=debug rustconn
RUST_LOG=rustconn_core::secret=debug rustconn
```

**Before attaching a log to a bug report, skim it.** RustConn does not log passwords, and the one dependency that did — `sspi`, which printed the encoded CredSSP request containing the RDP password in clear — is filtered out and cannot be re-enabled through `RUST_LOG`. A debug log still describes your setup in detail, though: hostnames and ports, usernames, key file paths, vault entry names, and share paths. Prefer the narrowest filter that shows the problem, which is what the module-specific forms above are for.

**Settings shortcut.** **Settings → Interface → Maintenance → Debug Logging** shows the command below for your install (native or Flatpak) and copies it to the clipboard. Logging is configured once at startup, so quit RustConn first and start it from a terminal with that command.

#### RDP troubleshooting log

```bash
# Native / deb / rpm / AppImage
RUST_LOG=info,rustconn_core::rdp_client=debug rustconn 2>&1 | tee rustconn.log

# Flatpak
flatpak run --env=RUST_LOG=info,rustconn_core::rdp_client=debug \
  io.github.totoshko88.RustConn 2>&1 | tee rustconn.log
```

Reproduce the failed connection, close RustConn, and attach `rustconn.log`. The log is written to the current directory of the terminal.

- **What the log discloses.** Host names and ports, user names and domains, key and certificate paths, and the negotiated security protocol and codecs. Passwords are not logged; `sspi` and `ironrdp` stay at `warn` even if `RUST_LOG` asks for more. Read the file and replace anything private before sharing it.
- **FreeRDP 3 requirement.** Only FreeRDP 3 clients (`xfreerdp3`, `sdl-freerdp3`, or an `xfreerdp` that is FreeRDP 3) are used for external-client mode. With only FreeRDP 2 installed RustConn reports the version it found; check with `xfreerdp3 /version`. In the Flatpak the X11 client is looked up on the host.
- **Kerberos and Protected Users.** Accounts in the *Protected Users* group cannot use NTLM, so the connection needs Kerberos. The client must reach a KDC for the realm (DNS SRV `_kerberos._tcp.<REALM>` or a `[realms]` entry in `krb5.conf`), connect by host name rather than IP address, and have a clock within five minutes of the domain's. A log that ends in an authentication failure right after the CredSSP step, with no KDC lookup, usually means NTLM was attempted. Run `kinit user@REALM` first to confirm the KDC is reachable. A log line `invalid MIC token sequence number` is a different case: the embedded client got a Kerberos ticket but the CredSSP integrity check failed. RustConn retries once in external FreeRDP with `/sec:nla`; if that also fails, run `xfreerdp3 /v:<host> /u:<user@REALM> /sec:nla` yourself and attach its output.

### Serial Device Access

1. Add user to `dialout` group: `sudo usermod -aG dialout $USER`
2. Log out and back in
3. Flatpak: `--device=all` permission (automatic)
4. Snap: `sudo snap connect rustconn:serial-port`

### Kubernetes Connection Issues

1. Verify `kubectl` is installed and in PATH
2. Check cluster access: `kubectl cluster-info`
3. Verify pod exists: `kubectl get pods -n <namespace>`
4. Flatpak, Snap and native Linux: install `kubectl` from Menu → **Components** if it is missing

### Terminal Clear Not Working (Ctrl+L / `clear` command)

VTE handles screen clearing by scrolling content into scrollback rather than erasing. For Flatpak builds missing `clear`:
```bash
printf '\033[H\033[2J\033[3J'
# Or add alias to ~/.bashrc:
alias clear='printf "\033[H\033[2J\033[3J"'
```

### Dead Keys Do Nothing in Terminals on KDE Plasma

On KDE Plasma with **Plasma Keyboard** as the Virtual Keyboard (the default on Fedora KDE), a dead key followed by a letter (`¨` then `o`) types only the letter in a terminal, and a Compose sequence types nothing useful. This happens in every VTE terminal (RustConn, Ptyxis, GNOME Console) but not in Konsole, in xterm or in RustConn's other text fields, and not in an embedded RDP session, where Windows does the composing. The cause is on the desktop side: Plasma Keyboard skips composing for a field that says it is a terminal, which VTE always does, and GTK 4.20 and later leaves composing to the desktop's input method under Wayland, so nothing composes the sequence. RustConn cannot change what VTE announces.

Any of these works:

- **Settings → Terminal → Keyboard → Compose dead keys in RustConn** (Linux only). GTK then composes the keys itself, in RustConn only. It applies when you save Settings, and turning it off puts the previous input method back.
- System Settings → Keyboard → Virtual Keyboard → **IBus Wayland**.
- Flatpak: `flatpak override --user --env=GTK_IM_MODULE=simple io.github.totoshko88.RustConn`. Undo it with `flatpak override --user --reset io.github.totoshko88.RustConn`.
- Native package: start RustConn with `GTK_IM_MODULE=simple`, for example `Exec=env GTK_IM_MODULE=simple rustconn` in a copy of the desktop file under `~/.local/share/applications/`.

> **Note:** The switch and `GTK_IM_MODULE=simple` both turn off IBus and Fcitx in RustConn, so Chinese, Japanese and Korean input (and any other IBus or Fcitx input method) stops working there. If you need those, use the IBus Wayland route instead. A `GTK_IM_MODULE` already set in the environment takes precedence over the switch.

### Flatpak Permissions

1. **File access:** `flatpak override --user --filesystem=home io.github.totoshko88.RustConn`
2. **SSH agent:** Forwarded via `--socket=ssh-auth`; alternative agent sockets need manual override
3. **Serial devices:** `--device=all` permission
4. **CLI tools:** Host binaries not visible — use Menu → **Components**. The exceptions run on the host through `flatpak-spawn --host`: `evil-winrm`, the SPICE viewer, `keepassxc-cli`, the X11 FreeRDP client (`xfreerdp3` or `xfreerdp`) that a [RemoteApp](#remoteapp-rail) session needs, and a Zero Trust Custom Command or Local Shell command
5. **Secret Service:** Works via D-Bus portal
6. **KeePassXC:** Detected via `flatpak-spawn --host`
7. **Zero Trust / Kubernetes:** the cloud CLIs and `kubectl` come from Components; their configuration directories are mounted: `~/.aws` read-write, `~/.config/gcloud`, `~/.azure` and `~/.kube` read-only
8. **FreeRDP:** Bundled (SDL3 client)

### Monitoring Issues

1. Verify SSH connection works normally
2. Check the remote host exposes `/proc/stat`, `/proc/meminfo`, `/proc/loadavg`, `/proc/net/dev`, and that `df -Pk` works (BusyBox `df` is supported)
3. Ensure `MaxSessions` in `sshd_config` allows multiple sessions
4. Increase polling interval if metrics show "N/A"

### Flatpak Sandbox Overrides

The Flatpak build ships with minimal sandbox permissions. Some features require manual overrides:

**SSH Agent Sockets:**
```bash
# KeePassXC
flatpak override --user --filesystem=xdg-run/ssh-agent:ro io.github.totoshko88.RustConn
# Bitwarden
flatpak override --user --filesystem=home/.var/app/com.bitwarden.desktop/data:ro io.github.totoshko88.RustConn
# GPG agent
flatpak override --user --filesystem=xdg-run/gnupg:ro io.github.totoshko88.RustConn
# 1Password
flatpak override --user --filesystem=home/.1password:ro io.github.totoshko88.RustConn
```

**Hoop.dev:**
```bash
flatpak override --user --filesystem=home/.hoop:ro io.github.totoshko88.RustConn
```

**Remmina Import (Flatpak ↔ Flatpak):**

When Remmina is also installed as a Flatpak, its connection files live inside its own sandbox at `~/.var/app/org.remmina.Remmina/data/remmina/` instead of the standard `~/.local/share/remmina/`. RustConn cannot see this directory by default, so the import button shows "Not Found."

*Option A — Grant read access (recommended):*
```bash
flatpak override --user --filesystem=home/.var/app/org.remmina.Remmina/data/remmina:ro io.github.totoshko88.RustConn
```

*Option B — Flatseal (GUI):*
1. Open [Flatseal](https://flathub.org/apps/com.github.tchx84.Flatseal) → select **RustConn**
2. Scroll to **Filesystem → Other files** → add `~/.var/app/org.remmina.Remmina/data/remmina:ro`

*Option C — Symlink (no permission changes):*
```bash
ln -s ~/.var/app/org.remmina.Remmina/data/remmina ~/.local/share/remmina
```

Restart RustConn after any of the above. The Remmina import should now detect connection files.

**RDP Shared Folders:**
```bash
flatpak override --user --filesystem=home io.github.totoshko88.RustConn
```

**View/Reset Overrides:**
```bash
flatpak override --user --show io.github.totoshko88.RustConn
flatpak override --user --reset io.github.totoshko88.RustConn
```

---

## Keyboard Shortcuts

Press **Ctrl+?** for the searchable shortcuts dialog, and **F1** (or Menu → **Help**) to open this guide.

Note: Sidebar-scoped shortcuts (F2, Delete, Ctrl+E, Ctrl+D, Ctrl+C, Ctrl+V, Left, Right) only work when the sidebar has focus. In right-to-left layouts Left and Right swap.

### Connections

| Shortcut | Action |
|----------|--------|
| Ctrl+N | New Connection (Wizard) |
| Ctrl+Shift+N | New Connection (Advanced) |
| Ctrl+Shift+G | New Group |
| Ctrl+Shift+Q | Quick Connect |
| Ctrl+I | Import |
| Ctrl+Shift+E | Export |
| Ctrl+E | Edit Connection (sidebar) |
| F2 | Rename |
| Delete | Delete |
| Ctrl+D | Duplicate |
| Ctrl+C / Ctrl+V | Copy / Paste |
| Ctrl+M | Move to Group |
| Ctrl+Alt+S | Scripts (the `.rsc` script library) |
| Ctrl+Alt+E | Send Command |
| *(unbound)* | Run Local Script — bind it in Settings → Interface → Keyboard Shortcuts |
| Enter | Connect to selected |
| Right | Expand selected group (sidebar) |
| Left | Collapse group, or move to parent group (sidebar) |
| Menu / Shift+F10 | Open context menu for selected row |

### Terminal

| Shortcut | Action |
|----------|--------|
| Ctrl+Shift+C / Ctrl+Insert | Copy |
| Ctrl+Alt+C | Copy Address (the active tab's connection) |
| Ctrl+Shift+V / Shift+Insert | Paste |
| Ctrl+Shift+Z | Execute Snippet (opens the snippet picker for the focused terminal) |
| Ctrl+Shift+F | Terminal Search |
| Ctrl+W / Ctrl+Shift+W | Close Tab. While a terminal has focus, Ctrl+W goes to the shell and only Ctrl+Shift+W closes the tab. With no tab open, Ctrl+W closes the window; with a dialog open, it closes the dialog |
| Ctrl+Tab / Ctrl+PageDown | Next Tab |
| Ctrl+Shift+Tab / Ctrl+PageUp | Previous Tab |
| Ctrl+Shift+T | Local Shell |
| Ctrl+Shift+O | Tab Overview |
| Ctrl+% | Switch to Open Tab |
| Ctrl+Shift+M | Move Session to New Window (and back) |
| Ctrl+Shift+[ | Previous Prompt (shell integration) |
| Ctrl+Shift+] | Next Prompt (shell integration) |
| Ctrl+Scroll | Zoom in/out (font size) |
| Ctrl+Plus / Ctrl+Minus | Zoom in/out (font size) |
| Ctrl+0 / Ctrl+* | Reset zoom |

On macOS ⌘ works in place of Ctrl for the zoom keys and Ctrl+Scroll: ⌘+, ⌘−, ⌘0 and ⌘*.

Ctrl+Insert and Shift+Insert belong to the terminal itself: they are not listed in Settings and cannot be rebound, and in an RDP, VNC or Web session they go to the remote side unchanged. Shift+Insert pastes the clipboard (what Ctrl+Insert and Ctrl+Shift+C copy) with the same multi-line confirmation as Ctrl+Shift+V; the primary selection is pasted with the middle mouse button.

The terminal's right-click menu also has **Copy as HTML**: it copies the selection with its colours and styles (bold, foreground and background) so it keeps its look when pasted into a word processor, a mail or chat editor, or a web page, and offers the plain text too, so a paste into a plain-text editor gives the text as **Copy** does. It is not bound to a key.

### Terminal Keybinding Modes

RustConn uses VTE, which passes all keystrokes to the shell. Configure vim/emacs mode in your shell:

| Shell | Vim Mode | Emacs Mode (default) |
|-------|----------|---------------------|
| Bash | `set -o vi` in `~/.bashrc` | `set -o emacs` in `~/.bashrc` |
| Zsh | `bindkey -v` in `~/.zshrc` | `bindkey -e` in `~/.zshrc` |
| Fish | `fish_vi_key_bindings` | `fish_default_key_bindings` |

### Shell Integration (Prompt Navigation)

When the remote shell reports each finished command, RustConn tracks
where each prompt is and lets you move between them:

- **Previous / Next Prompt** (Ctrl+Shift+[ and Ctrl+Shift+]) scroll the terminal to
  the prompt above or below the current view, so you can jump between commands
  without hand-scrolling. Both are remappable in Settings → Interface → Keyboard Shortcuts.
- **Failed-command marker** — a short red bar in the left margin marks the prompt
  of any command that exited non-zero, so failures stand out as you scroll.

Like the Command-finished monitoring mode (see
[Terminal Activity Monitor](#terminal-activity-monitor)), this needs two
things: RustConn built with VTE 0.78 or newer, and a shell on the *server* that
reports each finished command — `vte.sh`, which does not run over SSH, or the
lines that **Copy** on the **Server Setup** row puts on the clipboard. Where either is missing the navigation keys are simply no-ops and no
markers appear; nothing else changes.

### Split View

| Shortcut | Action |
|----------|--------|
| Ctrl+Shift+H | Split Down |
| Ctrl+Shift+S | Split Right |
| Ctrl+Shift+X | Close Pane |
| Ctrl+Shift+R | Move to Own Tab (keeps the session, returns it to its own tab) |
| Ctrl+Shift+J | Remove Split (return every session to its own tab) |
| Ctrl+Shift+K | Split with Other Tabs… (pick tabs to bring into a split with the active tab) |
| Ctrl+` | Focus Next Pane |
| Ctrl+Shift+Y | Reconnect Session (focused pane, or the active tab when not split) |

### Application

| Shortcut | Action |
|----------|--------|
| Ctrl+F | Reveal/focus search (toggles the search row) |
| Ctrl+P | Command Palette (Connections) |
| Ctrl+Shift+P | Command Palette (Commands) |
| Ctrl+1 / Alt+1 | Focus Sidebar |
| Ctrl+2 / Alt+2 | Focus Terminal |
| Ctrl+, | Settings |
| F11 | Toggle Fullscreen |
| F9 | Toggle Sidebar |
| Ctrl+Shift+D | Toggle Compact Interface |
| Ctrl+H | Connection History |
| Ctrl+Shift+I | Statistics |
| Ctrl+G | Password Generator |
| Ctrl+Shift+L | Wake-on-LAN |
| Ctrl+T | SSH Tunnel Manager |
| F10 | Open Menu (suspended in passthrough mode) |
| Ctrl+? | Keyboard Shortcuts |
| F1 | Help (opens this guide in the browser) |
| Ctrl+Shift+Backspace | Toggle Keyboard Passthrough |
| Ctrl+Shift+B | Toggle Split Broadcast |
| Ctrl+Shift+A | Toggle Tab Broadcast (also the cluster window's Broadcast) |
| Ctrl+Q | Quit |

> **Note:** Quitting with **Ctrl+Q** (or closing the window) while session tabs are open shows a "Close RustConn?" confirmation dialog with the number of open sessions (tabs plus [detached windows](#detached-session-windows)), instead of silently disconnecting everything. This is skipped when minimize-to-tray is enabled (the app keeps running in the tray).

---

## Support

- **GitHub:** https://github.com/totoshko88/RustConn
- **Issues:** https://github.com/totoshko88/RustConn/issues
- **Releases:** https://github.com/totoshko88/RustConn/releases

**Made with ❤️ in Ukraine 🇺🇦**
