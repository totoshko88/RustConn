//! Static i18n markers for strings that are passed dynamically at runtime.
//!
//! These strings come from `rustconn-core` (predefined templates, category names)
//! and are wrapped in `i18n()` at the call site in the GUI, but xgettext cannot
//! extract them because the argument is a variable, not a string literal.
//!
//! This file is never executed — it exists solely so that `xgettext --keyword=i18n`
//! picks up these strings during POT generation.
//!
//! Keep in sync with:
//! - `rustconn-core/src/template/predefined.rs` (descriptions + category names)
//! - `rustconn-core/src/models/protocol.rs` (`display_name()` of the RDP/VNC
//!   client-mode and performance-mode enums, and of `BackspaceSends` /
//!   `DeleteSends`)
//! - `rustconn-core/src/config/settings.rs` (`display_name()` of
//!   `RendererPreference`)
//! - `rustconn-core/src/models/snippet.rs` (`display_name()` of `SnippetSort`)

#![allow(
    dead_code,
    unreachable_code,
    reason = "module-wide override for legacy code; refactored case by case"
)]

fn _never_called() {
    return;

    // === Template category display names ===
    crate::i18n::i18n("Remote Desktop");
    crate::i18n::i18n("Cloud CLI");
    crate::i18n::i18n("Containers & VMs");
    crate::i18n::i18n("Remote Access");
    crate::i18n::i18n("Serial & Utilities");
    crate::i18n::i18n("Databases");
    crate::i18n::i18n("Automation");

    // === Predefined template descriptions ===
    crate::i18n::i18n("Remote desktop via RustDesk");
    crate::i18n::i18n("Remote desktop via AnyDesk");
    crate::i18n::i18n("Open Remmina connection file");
    crate::i18n::i18n("Shell into Docker container");
    crate::i18n::i18n("Shell into Podman container");
    crate::i18n::i18n("Shell into LXC instance");
    crate::i18n::i18n("Shell into Incus instance");
    crate::i18n::i18n("Enter Distrobox container");
    crate::i18n::i18n("Serial console to libvirt VM");
    crate::i18n::i18n("Terminal to Proxmox QEMU VM");
    crate::i18n::i18n("Enter Proxmox LXC container");
    crate::i18n::i18n("Serial-over-LAN via IPMI");
    crate::i18n::i18n("Serial port (ESP32, Arduino, etc.)");
    crate::i18n::i18n("BMC management via Redfish");
    crate::i18n::i18n("Bring up VPN then SSH");
    crate::i18n::i18n("Access internal app via Teleport");
    crate::i18n::i18n("Web console for Linux servers");
    crate::i18n::i18n("Ad-hoc command on remote host");
    crate::i18n::i18n("Wake server then connect");
    crate::i18n::i18n("Remote Nix build via SSH");
    crate::i18n::i18n("Sign in to AWS with an SSO profile");
    crate::i18n::i18n("List S3 buckets with an AWS profile");
    crate::i18n::i18n("Sign in to Google Cloud");
    crate::i18n::i18n("Sign in to Azure");
    crate::i18n::i18n("Shell into a Compose service");
    crate::i18n::i18n("Enter a Toolbx container");
    crate::i18n::i18n("Shell into a Multipass VM");
    crate::i18n::i18n("SSH into a Vagrant machine");
    crate::i18n::i18n("Roaming shell over Mosh");
    crate::i18n::i18n("Serial console with Minicom");
    crate::i18n::i18n("Attach to a tmux session");
    crate::i18n::i18n("Reattach a Screen session");
    crate::i18n::i18n("Process viewer");
    crate::i18n::i18n("Resource monitor");
    crate::i18n::i18n("Open psql on a database");
    crate::i18n::i18n("Open the mysql client on a database");
    crate::i18n::i18n("Open redis-cli on a server");
    crate::i18n::i18n("Open mongosh on a database");

    // === RDP/VNC dropdown labels from `display_name()` ===
    // The call sites already wrap these in `i18n()`, but the literals live in
    // rustconn-core, which `po/update-pot.sh` does not scan — without a marker
    // here the labels stayed English in every locale.
    crate::i18n::i18n("External RDP client");
    crate::i18n::i18n("External VNC client");
    crate::i18n::i18n("Quality (RemoteFX)");
    crate::i18n::i18n("Balanced (Adaptive)");
    crate::i18n::i18n("Speed (Legacy)");
    crate::i18n::i18n("Balanced");
    crate::i18n::i18n("Speed");

    // === External window sizing labels from `display_name()` ===
    // The "External Window" combo on the RDP page builds its rows with
    // `i18n(mode.display_name())`.
    //
    // Pinned by `display_mode_labels_are_stable` in
    // `rustconn-core/src/models/protocol.rs` — change them there first.
    crate::i18n::i18n("Fit to screen");
    crate::i18n::i18n("Fullscreen");
    crate::i18n::i18n("Custom resolution");
    crate::i18n::i18n("All monitors");

    // === VNC desktop size labels from `display_name()` ===
    // The Desktop Size row on the VNC page builds its rows with
    // `i18n(mode.display_name())`.
    //
    // Pinned by `vnc_desktop_size_labels_are_stable` in
    // `rustconn-core/src/models/protocol.rs` — change them there first.
    crate::i18n::i18n("Fit to window");
    crate::i18n::i18n("Fixed size");
    crate::i18n::i18n("Server size");

    // === Erase-mode dropdown labels from `display_name()` ===
    // `BackspaceSends`/`DeleteSends` build their dropdowns with
    // `i18n(mode.display_name())`, which xgettext cannot follow, so the labels
    // are extracted here. The two Automatic labels differ because they name
    // different bytes/sequences.
    //
    // The exact spellings are pinned by `erase_mode_display_names_are_stable`
    // in `rustconn-core/src/models/protocol.rs` — change them there first.
    crate::i18n::i18n("Automatic (^?)");
    crate::i18n::i18n("Automatic (\\e[3~)");
    crate::i18n::i18n("Backspace (^H)");
    crate::i18n::i18n("Delete (^?)");

    // === Snippet sort labels from `display_name()` ===
    // The Manage Snippets order dropdown builds its rows with
    // `i18n(sort.display_name())` (issue #466).
    //
    // Pinned by `snippet_sort_labels_are_stable` in
    // `rustconn-core/src/models/snippet.rs` — change them there first.
    crate::i18n::i18n("Name");
    crate::i18n::i18n("Date created");
    crate::i18n::i18n("Date modified");
    // === Renderer preference labels from `display_name()` ===
    // The Rendering combo in Settings ▸ Interface builds its rows with
    // `i18n(preference.display_name())`.
    //
    // Pinned by `every_preference_has_a_distinct_label` in
    // `rustconn-core/src/config/settings.rs` — change them there first.
    crate::i18n::i18n("Automatic");
    crate::i18n::i18n("Hardware (GPU)");
    crate::i18n::i18n("Software (Cairo)");

    // === Activity monitor mode labels from `display_name()` ===
    // Three widgets build their rows from `MonitorMode::all()` via
    // `crate::monitor_mode::labels()`, and the per-tab Monitor menu names the current
    // mode the same way — all of them `i18n(mode.display_name())`.
    //
    // The first three were literals in `advanced_tab.rs` and `monitoring_tab.rs`
    // until those files stopped writing their own index maps; without markers here
    // the translations already shipped for them would have been dropped from the POT
    // and every locale would have gone back to English.
    //
    // Pinned by `every_mode_has_a_distinct_icon_and_name` in
    // `rustconn-core/src/activity_monitor.rs` — change them there first.
    crate::i18n::i18n("Off");
    crate::i18n::i18n("Activity");
    crate::i18n::i18n("Silence");
    crate::i18n::i18n("Command finished");
}
