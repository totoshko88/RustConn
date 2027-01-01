#
# spec file for package rustconn
#
# Copyright (c) 2024-2026 Anton Isaiev, Ukraine
# SPDX-License-Identifier: GPL-3.0-or-later
#

Name:           rustconn
Version:        0.31.2
Release:        0
# rpmlint caps Summary at 79 characters (summary-too-long, badness 200); the
# protocol list belongs in %%description, which has room for all of it. Kept in
# step with debian.control's short description.
Summary:        Modern connection manager for SSH, RDP, VNC, SPICE and more
License:        GPL-3.0-or-later AND CC-BY-4.0
URL:            https://github.com/totoshko88/RustConn
Source0:        %{name}-%{version}.tar.xz
Source1:        vendor.tar.zst
Source2:        rust-toolchain.tar.zst

# Which targets build with the bundled toolchain (Source2) rather than the
# distribution's Rust. One flag instead of repeating a distro test at four sites,
# because the sites have to agree and a mismatch between them is silent.
#
# Fedora and RHEL: their system Rust has been below the MSRV.
#
# openSUSE Slowroll: this one is not about the Rust version but about which glibc
# it was linked against. Slowroll and Tumbleweed take Rust from the same place,
# `devel:languages:rust/openSUSE_Tumbleweed`, but their bases differ — Tumbleweed
# sits on openSUSE:Factory (glibc 2.44) while Slowroll is a delayed Factory
# snapshot (glibc 2.43). So the resolver picks `rust1.98`, built against Factory,
# and Slowroll cannot satisfy `libm.so.6(GLIBC_2.44)`: unresolvable, every time
# Factory bumps a glibc symbol version. Slowroll's own repository has rust1.97.1,
# which is above the 1.95 MSRV and needs only GLIBC_2.4 — but `cargo-packaging`,
# which provides %%{cargo_build}, exists only in devel:languages:rust, so the
# repository path cannot simply be dropped. Using the bundled toolchain removes
# the need for all three of `rust`, `cargo` and `cargo-packaging` there, which
# takes Slowroll out of that coupling for good rather than until the next bump.
#
# `%%_repository` is an OBS macro naming the repository being built for, and it is
# exported into the build root, so the spec can test it.
%if 0%{?fedora} || 0%{?rhel}
%global bundled_rust 1
%endif
%if "%{?_repository}" == "openSUSE_Slowroll"
%global bundled_rust 1
%endif

# Rust 1.95+ required (MSRV)
# openSUSE: use devel:languages:rust repo for Rust 1.95+
# Fedora: system Rust may lag behind MSRV, so a bundled toolchain
#         (rust-toolchain.tar.zst) is used — see the %if 0%%{?fedora} block below
%if 0%{?suse_version}
%if !0%{?bundled_rust}
BuildRequires:  cargo >= 1.95
BuildRequires:  rust >= 1.95
BuildRequires:  cargo-packaging
%endif
BuildRequires:  alsa-devel
%endif

%if 0%{?fedora}
# Rust provided via bundled toolchain (rust-toolchain.tar.zst)
BuildRequires:  alsa-lib-devel
%endif

%if 0%{?rhel}
# Rust provided via bundled toolchain (rust-toolchain.tar.zst)
BuildRequires:  alsa-lib-devel
%endif

# Common build dependencies
# The floors are the crate feature baselines in Cargo.toml — gtk4 v4_14,
# vte4 v0_76, libadwaita v1_5. system-deps fails the build script rather than
# the dependency solver when they are not met, which is a much less obvious
# error, so state them here.
BuildRequires:  pkgconfig(gtk4) >= 4.14
# glib-compile-resources, for the bundled Font Awesome brand icons; rustconn/build.rs
# fails the build without it because RUSTCONN_REQUIRE_FONTAWESOME is exported below.
BuildRequires:  glib2-devel
BuildRequires:  pkgconfig(vte-2.91-gtk4) >= 0.76
BuildRequires:  pkgconfig(libadwaita-1) >= 1.5
BuildRequires:  pkgconfig(dbus-1)
# WebKitGTK 6.0 — only on distros that ship it (Tumbleweed, Fedora 43+)
%if 0%{?suse_version} > 1600 || 0%{?fedora} >= 43
BuildRequires:  pkgconfig(webkitgtk-6.0)
BuildRequires:  pkgconfig(javascriptcoregtk-6.0)
%endif
BuildRequires:  desktop-file-utils
BuildRequires:  pkgconfig(openssl)
BuildRequires:  zstd
BuildRequires:  gcc
BuildRequires:  make
%if 0%{?suse_version}
BuildRequires:  gettext-tools
%endif
%if 0%{?fedora} || 0%{?rhel}
BuildRequires:  gettext-devel
%endif

# Runtime dependencies
#
# libadwaita and the ALSA library are deliberately absent: rpm derives
# `libadwaita-1.so.0()(64bit)` and `libasound.so.2()(64bit)` from the linked ELF
# by itself, so naming them by hand only adds a second, weaker claim — rpmlint
# flags it as explicit-lib-dependency, and on openSUSE `libadwaita` is not even a
# package name (the shared library lives in `libadwaita-1-0`).
%if 0%{?suse_version}
Requires:       gtk4 >= 4.14
# The build floor above, pkgconfig(vte-2.91-gtk4) >= 0.76: a binary built
# against VTE 0.76 needs at least that at run time.
Requires:       vte >= 0.76
Requires:       openssh-clients
%endif

%if 0%{?fedora} || 0%{?rhel}
Requires:       gtk4 >= 4.14
Requires:       vte291-gtk4
Requires:       openssh-clients
%endif

# Optional runtime dependencies
# RustConn needs FreeRDP 3, which is what `freerdp` is on every RPM target here
# (Tumbleweed, Slowroll, Leap 16.0, Fedora 43/44); a FreeRDP 2 client is never
# launched, because it rejects the /args-from: command line (issue #351).
Recommends:     freerdp
Recommends:     tigervnc
Recommends:     virt-viewer
Recommends:     picocom
Recommends:     kubectl
Recommends:     polkit
# Used by the external FreeRDP fallback client for /gfx:AVC420, which accepts a
# distribution build. The *embedded* client cannot: it loads through
# openh264-sys2, which validates the library's SHA-256 against Cisco's own
# published binaries and refuses everything else, so H.264 in embedded mode needs
# a blob from ciscobinary.openh264.org and RUSTCONN_OPENH264 pointing at it.
# See docs/INSTALL.md.
Recommends:     libopenh264

# This text is the metainfo <description>, also used in debian.control. It has
# to hold for every build of this spec: Leap 16.0 has no WebKitGTK 6.0, so its
# package is built without web-embedded (the detection in %%build) and opens
# web pages in the user's web browser.
%description
RustConn is a modern connection manager for Linux. Manage SSH, SFTP, RDP,
VNC, SPICE, MOSH, Telnet, Serial, WinRM, Web, Kubernetes, and Zero Trust
connections from a single application. Terminals, RDP and VNC sessions open
inside the window. Web pages open there too in packages built with the
embedded browser, and in your web browser otherwise. SPICE sessions open in
an external viewer (remote-viewer). Some features use other command-line
tools, such as a cloud provider's CLI for Zero Trust connections or a
password manager's client.

Organize connections into groups and tags, split terminals side by side,
automate tasks with expect rules, session scripts and command snippets, and
synchronize configurations across devices via Cloud Sync. Import from
Remmina, Asbru-CM, MobaXterm, PuTTY, mRemoteNG, Remote Desktop Manager,
Royal TS, SSH config, Ansible inventory, CSV, RDP and Virt-Viewer files, or
libvirt.

- SSH, MOSH, Telnet, Serial, and Kubernetes terminals with scrollbar and
  font zoom
- Embedded RDP and VNC sessions with external client fallback, and SPICE
  through remote-viewer
- Zero Trust tunnels: AWS SSM, GCP IAP, Azure Bastion, Cloudflare, Teleport,
  Tailscale, and more
- Cloud Sync via shared directories (Google Drive, Syncthing, Nextcloud,
  Dropbox)
- Tab Overview, Tab Pinning, Split View, and cluster commands for managing
  many sessions
- Credential storage via KeePassXC, the system keyring (GNOME Keyring, KDE
  Wallet), Bitwarden, 1Password, Proton Pass, Passbolt, Pass, or an
  encrypted file
- SFTP in your file manager or in Midnight Commander, and remote host
  monitoring
- Web connections, with an optional SOCKS5 proxy or SSH tunnel
- WinRM sessions, and Run Local Script to run a script from your computer on
  several SSH and WinRM hosts
- Session recording, text highlighting, Wake-on-LAN, and custom terminal
  themes

%prep
%autosetup -a1 -n %{name}-%{version}

# Unpack the standalone Rust toolchain where it is used (OBS has no internet for
# rustup). See the bundled_rust definition near the top for which targets and why.
%if 0%{?bundled_rust}
tar --zstd -xf %{SOURCE2}
export PATH="$PWD/rust-toolchain/bin:$PATH"
rustc --version
cargo --version
%endif

mkdir -p .cargo
cat > .cargo/config.toml <<EOF
[source.crates-io]
replace-with = "vendored-sources"

[source."git+https://github.com/Devolutions/IronRDP"]
git = "https://github.com/Devolutions/IronRDP"
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
EOF

# openSUSE's Rust toolchain defaults the gnu-target linker to clang, but the
# bare `/usr/bin/clang` symlink is not reliably present in the OBS build root
# (only the versioned clang-NN binary is installed), so cargo fails with
# "linker `clang` not found". Pin the linker to gcc, which is always present
# via the `gcc` BuildRequires. The `-Wl,-z,relro,-z,now` hardening link-args in
# RUSTFLAGS are forwarded by gcc exactly as by clang, so no hardening is lost.
%if 0%{?suse_version}
cat >> .cargo/config.toml <<EOF

[target.x86_64-unknown-linux-gnu]
linker = "gcc"

[target.aarch64-unknown-linux-gnu]
linker = "gcc"
EOF
%endif

%build
export RUSTCONN_REQUIRE_FONTAWESOME=1
# The bundled toolchain again: %%prep and %%build are separate shell invocations, so
# the PATH set there does not survive to here.
%if 0%{?bundled_rust}
export PATH="$PWD/rust-toolchain/bin:$PATH"
%endif

# Pick the version features the build host can actually back by asking
# pkg-config, the way debian.rules already does, instead of mapping a distro
# release number to a library version by hand.
#
# The hand-written table this replaces needed an edit for every new distro
# release, and it was wrong about the ones it already listed: Fedora 43/44,
# Tumbleweed and Ubuntu 26.04 carry GTK 4.20 or 4.22, and the table said 4.18
# everywhere. Nothing fails loudly when that goes stale — the build quietly
# compiles a lower baseline and no one finds out.
#
# Every test is --atleast-version rather than a glob over --modversion, which is
# what debian.rules used to do and which had a trap in it: a case pattern of
# 1.8 or 1.9 does not match libadwaita 1.10, so the first distro to ship 1.10
# would have dropped silently to the 1.5 baseline. --atleast-version also gets
# GTK 4.24 and VTE 0.100 right for free.
#
# Highest match wins, so each ladder is ordered newest-first. Everything lands
# in one comma-separated list and one --features argument; cargo unions repeated
# flags anyway, but a single list is easier to read in a build log.
GTK_VERSION=$(pkg-config --modversion gtk4 2>/dev/null)
ADW_VERSION=$(pkg-config --modversion libadwaita-1 2>/dev/null)
VTE_VERSION=$(pkg-config --modversion vte-2.91-gtk4 2>/dev/null)

# Everything from `default` in rustconn/Cargo.toml except web-embedded, which is
# detected below. Written out by hand, as is BASE_FEATURES in debian.rules, so a
# feature added to `default` has to be added to both: bitwarden-serve joined
# `default` in 0.24.5 and was missing here until 0.27.0, so the Settings >
# Secrets switch "Keep the CLI running" did nothing in any OBS package.
FEATURES="tray,system-keyring,vnc-embedded,rdp-embedded,gfx-h264,rdp-audio,rd-gateway,wayland-native,bitwarden-serve"

if pkg-config --atleast-version=1.10 libadwaita-1 2>/dev/null; then
    FEATURES="$FEATURES,adw-1-10"
elif pkg-config --atleast-version=1.8 libadwaita-1 2>/dev/null; then
    FEATURES="$FEATURES,adw-1-8"
elif pkg-config --atleast-version=1.7 libadwaita-1 2>/dev/null; then
    FEATURES="$FEATURES,adw-1-7"
elif pkg-config --atleast-version=1.6 libadwaita-1 2>/dev/null; then
    FEATURES="$FEATURES,adw-1-6"
fi

# GTK: a newer library's runtime behaviour arrives with the link and needs no
# feature at all. What the feature buys is access to API added in that version,
# and deprecation warnings for what it retired.
if pkg-config --atleast-version=4.24 gtk4 2>/dev/null; then
    FEATURES="$FEATURES,gtk-4-24"
elif pkg-config --atleast-version=4.22 gtk4 2>/dev/null; then
    FEATURES="$FEATURES,gtk-4-22"
elif pkg-config --atleast-version=4.20 gtk4 2>/dev/null; then
    FEATURES="$FEATURES,gtk-4-20"
elif pkg-config --atleast-version=4.18 gtk4 2>/dev/null; then
    FEATURES="$FEATURES,gtk-4-18"
fi

# VTE termprops, and with them the Command monitoring mode. Below 0.78
# system-deps fails inside the build script rather than in the dependency
# solver, which is a much less obvious error than a resolver conflict.
if pkg-config --atleast-version=0.84 vte-2.91-gtk4 2>/dev/null; then
    FEATURES="$FEATURES,vte-0-84"
elif pkg-config --atleast-version=0.78 vte-2.91-gtk4 2>/dev/null; then
    FEATURES="$FEATURES,vte-0-78"
fi

# WebKitGTK 6.0 is absent on Leap 16.0, which carries only the GTK3-flavoured
# webkit2gtk 4.1 (Leap 16.0 has no official webkitgtk package at all). The
# pkg-config guard below keeps this a build-time detection rather than a
# distro list, so any target that gains webkitgtk-6.0 picks it up on rebuild.
if pkg-config --exists webkitgtk-6.0 2>/dev/null; then
    FEATURES="$FEATURES,web-embedded"
fi

echo "=== gtk4 $GTK_VERSION | libadwaita $ADW_VERSION | vte $VTE_VERSION => --features $FEATURES ==="

# The cargo_build macro comes from cargo-packaging, which is only build-required
# when the distribution's Rust is used. A bundled-toolchain target has neither the
# macro nor a reason to want it, so it takes the plain invocation even on openSUSE.
#
# Do not write that macro's name with a single percent sign anywhere in this
# section, comment or not. RPM expands macros in %%build before the shell ever sees
# the text, and cargo_build expands to several lines: the '#' hides only the first,
# and the rest become live commands. Doing exactly that here broke Tumbleweed and
# Leap for one cycle with `error: unexpected argument 'comes' found`, the tail of
# this very sentence having been appended to a real cargo invocation.
%if 0%{?suse_version} && !0%{?bundled_rust}
%{cargo_build} -p rustconn --no-default-features --features "$FEATURES"
%{cargo_build} -p rustconn-cli --features full
%else
# --offline: belt-and-suspenders against accidental network access —
# all crates come from the vendored sources configured in .cargo/config.toml
cargo build --release --offline -p rustconn --no-default-features --features "$FEATURES"
cargo build --release --offline -p rustconn-cli --features full
%endif

%install
install -Dm755 target/release/rustconn %{buildroot}%{_bindir}/rustconn
install -Dm755 target/release/rustconn-cli %{buildroot}%{_bindir}/rustconn-cli
install -d %{buildroot}%{_datadir}/applications
msgfmt --desktop --template rustconn/assets/io.github.totoshko88.RustConn.desktop -d po \
    -o %{buildroot}%{_datadir}/applications/io.github.totoshko88.RustConn.desktop
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.totoshko88.RustConn.desktop
install -Dm644 rustconn/assets/io.github.totoshko88.RustConn-rdp.xml \
    %{buildroot}%{_datadir}/mime/packages/io.github.totoshko88.RustConn-rdp.xml
install -Dm644 rustconn/assets/io.github.totoshko88.RustConn-vv.xml \
    %{buildroot}%{_datadir}/mime/packages/io.github.totoshko88.RustConn-vv.xml
install -Dm644 rustconn/assets/io.github.totoshko88.RustConn.metainfo.xml \
    %{buildroot}%{_datadir}/metainfo/io.github.totoshko88.RustConn.metainfo.xml

# Install icons
for size in 128 256; do
    if [ -f "rustconn/assets/icons/hicolor/${size}x${size}/apps/io.github.totoshko88.RustConn.png" ]; then
        install -Dm644 "rustconn/assets/icons/hicolor/${size}x${size}/apps/io.github.totoshko88.RustConn.png" \
            "%{buildroot}%{_datadir}/icons/hicolor/${size}x${size}/apps/io.github.totoshko88.RustConn.png"
    fi
done

if [ -f "rustconn/assets/icons/hicolor/scalable/apps/io.github.totoshko88.RustConn.svg" ]; then
    install -Dm644 "rustconn/assets/icons/hicolor/scalable/apps/io.github.totoshko88.RustConn.svg" \
        "%{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.totoshko88.RustConn.svg"
fi

# Locale files (compile .po to .mo). The .po basename *is* the locale directory
# name, which is why the catalogue is `zh_CN.po` and not `zh-cn.po`: gettext looks
# up `zh_CN`, so the hyphenated directory this used to create was never found and
# the Chinese translation never loaded.
for po_file in po/*.po; do
    [ -f "$po_file" ] || continue
    lang=$(basename "$po_file" .po)
    mkdir -p "%{buildroot}%{_datadir}/locale/$lang/LC_MESSAGES"
    msgfmt -o "%{buildroot}%{_datadir}/locale/$lang/LC_MESSAGES/rustconn.mo" "$po_file"
done

# Generates rustconn.lang with a %%lang() marker per catalogue, so locale
# filtering works and rpm owns the directories. Replaces the hand-maintained
# %%dir entries that were needed for locales the base system does not create.
%find_lang %{name}

# No %%check section, on purpose.
#
# It existed from 0.20.9 (added with the rpmlint cleanup) until 0.20.10, but it
# never actually ran: the spec was not synced to OBS until then, so the first
# build that executed it was also the first to fail on it. GitHub CI runs the
# very same suites on the very same commit before a tag exists — 3900-odd tests
# across the workspace, plus property tests — so OBS would be re-running work
# that is already green, five times over, once per RPM repository.
#
# What it did catch was its own environment. `cargo test -p rustconn-core` fails
# in an OBS worker on
#
#     mc_ssh::tests::wrapper_hands_ssh_the_jump_host_end_to_end
#     wrapper failed: .../ssh: line 4: /usr/bin/ssh: No such file or directory
#
# because that test executes the generated wrapper, which `exec`s the real ssh.
# openssh-clients is a runtime Requires here, not a BuildRequires, so a build VM
# has no ssh at all and `find_real_ssh` falls back to a path that does not exist.
# Adding openssh-clients to BuildRequires would buy a passing test at the cost of
# a build dependency that exists only to satisfy a test, on every repository.
#
# If a package-time check is ever wanted, scope it to suites that touch no
# external binary — and expect to keep that list honest by hand.

%files -f %{name}.lang
%license LICENSE NOTICE
%doc README.md CHANGELOG.md TRADEMARKS.md docs/
%{_bindir}/rustconn
%{_bindir}/rustconn-cli
%{_datadir}/applications/io.github.totoshko88.RustConn.desktop
%{_datadir}/mime/packages/io.github.totoshko88.RustConn-rdp.xml
%{_datadir}/mime/packages/io.github.totoshko88.RustConn-vv.xml
%{_datadir}/metainfo/io.github.totoshko88.RustConn.metainfo.xml
%{_datadir}/icons/hicolor/*/apps/io.github.totoshko88.RustConn.*

%changelog
* Fri Jan 01 2027 Anton Isaiev <totoshko88@gmail.com> - 0.31.2-0
- Version bump to 0.31.2
- Fixed: an expired AWS sign-in (CreateOAuth2Token ValidationException, authorization grant invalid, expired, revoked or malformed) offers Log In to AWS and turns off automatic reconnection
- Fixed: cloud sign-in detection uses one classifier for all providers
- Dependencies: zbus 6.12.0, thiserror 2.0.31, ksni 0.4.1 and other compatible lockfile updates; no security advisory fix was needed

* Thu Dec 31 2026 Anton Isaiev <totoshko88@gmail.com> - 0.31.1-0
- Version bump to 0.31.1
- Changed: rustconn-cli delete, group delete and group delete --cascade leave Simple Sync tombstones
- Fixed: an RDP connection that drops during a resize reconnects automatically, and reactivation errors name the cause
- Fixed: the VNC client no longer spins after each full refresh
- Fixed: a closed or reconnected VNC tab releases its screen buffer
- Fixed: showing an already visible VNC tab no longer requests a full refresh
- Fixed: a group terminal theme colour can no longer come back transparent
- Fixed: an RDP server can no longer make RustConn allocate an oversized frame buffer (limit 64 megapixels)
- Fixed: an RDP session ends visibly when a resize or reactivation fails midway
- Fixed: opening VNC tabs no longer gets the client blacklisted by TigerVNC; VNC is not probed before connecting, so auto-reconnect no longer waits for a host that is still down
- Fixed: Wake-on-LAN no longer prefills a sample MAC address
- Fixed: five placeholders of the template dialog are translated
- Fixed: a group terminal theme can use black and white
- Fixed: repeated Settings saves no longer stack terminal handlers
- Improved: a hidden VNC tab stops receiving screen updates
- Improved: an idle VNC tab no longer polls 60 times a second
- Improved: sidebar search no longer writes the settings file on every Enter and focus change
- Improved: closing a terminal tab no longer freezes the window
- Improved: a failed embedded RDP connection logs its full cause
- Dependencies: zbus 6.9.0 to 6.11.1, fixing RUSTSEC-2026-0740
- Dependencies: reqwest 0.13.6, tower-http 0.7.1, hyper-util 0.1.23 and other compatible lockfile updates
- Dependencies: CI: taiki-e/install-action 2.91.14

* Tue Dec 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.31.0-0
- Version bump to 0.31.0
- Added: update mode in the import review, the dialog side of rustconn-cli import --update; the result toast names the copy taken before the first update (PR #625, @roms2000)
- Added: Batch Edit can include the connections of selected groups and leaves connections in Group Sync Import folders out (discussion #627, requested by mac-linux-free)
- Added: Settings search finds the terminal font, cursor and Persist logs rows
- Added: a terminal theme can be set on a group and is inherited by its connections; saving the group repaints open tabs (issue #649, requested by sh-inevitech)
- Added: Simple Sync carries deletions and edits of global variables, including deletions recorded by rustconn-cli (PR #650, @roms2000, issue #645)
- Added: the rustconn-cli commands var delete and var set --secret leave a Simple Sync tombstone
- Added: Brazilian Portuguese translation (PR #646, @jhenrique09)
- Fixed: the snippet, template, cluster, tunnel, group, Variables, Smart Folder and Batch Edit dialogs and the connection wizard ask before discarding unsaved edits
- Fixed: a KeePass password follows the connection to its new database
- Fixed: a group switched to Not synced forgets its sync file
- Fixed: the command palette scrolls to the row picked with Up and Down
- Fixed: Settings pages fit narrow windows
- Fixed: a long error or warning toast wraps its title
- Fixed: a lost VNC resize request is sent again
- Fixed: Simple Sync publishes a variable saved in the Variables dialog (issue #645, reported by roms2000)
- Fixed: nine long hints and messages that stayed English are translated
- Changed: Settings pages are regrouped (Appearance, Sidebar, Remote Viewer Toolbar, Maintenance, Mouse & Clipboard, Keyboard, File Transfer, Tunnelled Browser)
- Changed: the theme row is Color scheme and the logging switch Activity is Connection events
- Changed: the log_timestamps key moved from [terminal] to [logging] with a migration on load
- Changed: Simple Sync and Master group exports and the startup import no longer block the window
- Changed: importing or syncing many connections saves one snapshot per batch
- Changed: vault reads for reconnect, jump hosts, remote scripts, clusters, --connect and snippets run off the main thread
- Changed: idle VNC sessions wake the client about four times less often
- Changed: Batch Edit saves once for Apply and once for Undo
- Changed: the terminal highlight pass is skipped when no rule is active
- Changed: the tunnel health check and the SSH monitor are lighter
- Changed: CI actions updated: taiki-e/install-action 2.91.8 (PR #647), softprops/action-gh-release 3.1.1 (PR #648)
- Changed: internal clean-up with no change in behaviour
- Documentation: the User Guide, Snap guide, CLI reference and README describe the new features and the regrouped Settings
- Dependencies: thiserror 2.0.27, tokio 1.55.1, flate2 1.2.0, syn 3.0.12, proc-macro2 1.0.113, bitflags 2.13.3, data-encoding 2.12.0, num_enum 0.7.7, field-offset 0.3.8, zocket 0.2.3
- Dependencies: Flatpak: FreeRDP 3.35.0 to 3.35.1, with the fix for GHSA-j42h-58pj-5pfj
* Sun Dec 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.30.2-0
- Version bump to 0.30.2
- Added: Batch Edit changes the SSH flags (X11 and agent forwarding, compression), the username and the port (Discussion #627, requested by mac-linux-free)
- Fixed: closing an RDP tab while it connects no longer freezes the window
- Fixed: the sidebar search no longer shows the results of an earlier query
- Fixed: a failed keyring store no longer loses the saved password
- Fixed: copy on select follows the setting in open terminal tabs
- Fixed: names with & or < display correctly in lists
- Fixed: security confirmations mark the risky answer destructive
- Fixed: rustconn-cli import keeps a snippet renamed since the export (PR #644, @roms2000)
- Fixed: the KeePass and portable-file unlock dialogs clear the typed password when they close
- Fixed: Simple Sync publishes a global variable again when another device dropped it from the shared file (issue #645, reported by roms2000)
- Changed: the keyboard passthrough switches sit together in Settings, and the connection logging switch says what applies when it is off
- Changed: rustconn-dock-sys is a macOS-only dependency, so Linux builds with Rust 1.101 do not fail on an unused dependency
* Sun Dec 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.30.1-0
- Version bump to 0.30.1
- Added: rustconn-cli import --update updates saved connections from an import, keeping a copy of connections.toml first (PR #625, @roms2000)
- Added: the sidebar opens over the session in fullscreen and a cancelled credential prompt leaves it open (PR #629, @roms2000)
- Fixed: Ctrl+D closes the Welcome tab (issue #635, requested by KFERMercer)
- Fixed: scripts keep quoted # signs and empty arguments, and expect and readline read the session output as it is (PR #624, @roms2000)
- Fixed: Cloud Sync stops re-exporting a Master group and exports every change, and Simple Sync keeps the time of the original change, what another device published, the trash state and this device's port check and web zoom (PR #617, #641, @roms2000)
- Fixed: a remembered keyboard passthrough takes the shortcuts at start, and fullscreen no longer hides the first line of a session (PR #628, #630, @roms2000)
- Fixed: sync inventory --remove-stale keeps the connection of a skipped entry, and the search finds protocol:winrm (PR #642, #643, @omarmohelal)
- Changed: keyboard passthrough captures everything but its own toggle, with a switch in Settings to keep Quit and Fullscreen (PR #628, @roms2000)
- Fixed: embedded RDP and VNC sessions change the picture once, without a gray frame, when the window goes fullscreen or back
- Fixed: the Ukrainian translation follows the translator's style again (terms by Mykola Zubkov)
- Changed: the tray menu always offers Show Window, which brings the window to the front, and a click on the icon hides only the window in use
- Changed: the toolchain is Rust 1.101.0 (MSRV 1.95), and the CI actions taiki-e/install-action 2.91.7 and softprops/action-gh-release 3.1.0
- Dependencies: async-trait 0.1.95, curve25519-dalek 5.1.1, proc-macro2 1.0.112, zocket 0.2.2
* Sat Dec 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.30.0-0
- Version bump to 0.30.0
- Added: App Lock, an optional password for the RustConn windows and rustconn-cli, with an option to encrypt the connections and settings on disk (PR #609, #610, @alsoGAMER)
- Added: Diagnose Connection dialog and rustconn-cli diagnose check a connection in five steps and end in a verdict
- Added: Environment labels (Production, Staging, Development or custom) for connections and groups, with a text badge and guardrails for Production hosts
- Added: Import shows a review step: untick entries and see exact and potential duplicates before anything is saved
- Added: Refresh Credentials and Reconnect in the Troubleshoot menu of a connection and in the menu of a disconnected tab
- Added: Search in the connection editor; Settings search also finds rows by synonyms
- Added: Connection Details shows the description, group path, tags, password source, jump hosts, environment and last connection time
- Added: Duplicate Tab in a detached or tabbed window (PR #613, @roms2000)
- Added: Minimize in the fullscreen header, which a session in its own window now has too (PR #615, @roms2000)
- Added: Closing a local shell with a running command asks first (issue #616, requested by fp1us)
- Fixed: Snippets, templates, clusters and global variables saved by the GUI and rustconn-cli at the same time are merged, not overwritten
- Fixed: Importing a RustConn export no longer replaces saved connections or snippets, and imports keep group settings, jump hosts and, in batch imports, passwords and snippets (PR #618, #625, @roms2000)
- Fixed: The ssh_config, Ansible, Asbru-CM, Remmina, SecureCRT and libvirt import and export keep every host and option (PR #621, @roms2000)
- Fixed: Jump host chains reach every hop in order, and IPv6 addresses work for jump hosts, tunnels, port forwards, external viewers and SFTP (PR #619, #622, @roms2000)
- Fixed: Remmina import reads passwords through the Secret Service, so it works in Flatpak and Snap
- Fixed: Simple Sync reports changes it could not apply and rolls back variables when the settings cannot be saved
- Fixed: Remove from agent no longer guesses a key file
- Fixed: A crash after the only tab of a window is dragged out, and banners covering the tab bar or a fullscreen session (PR #611, #612, #615, @roms2000)
- Fixed: The command palette Connect resolves credentials and opens RDP, and Enter runs the selected result (issue #606, reported by runguyenhuu)
- Fixed: Keyboard passthrough lets no application shortcut back in, Ctrl+W stays with the shell after it is turned off, and the header bar keeps its height (PR #614, #623, #628, #632, @roms2000)
- Fixed: Broadcast no longer mirrors text RustConn sends itself, a split with Broadcast on refuses its first Production session, and safe paste inserts the text shown in its dialog
- Fixed: rustconn-cli tables no longer crash on non-Latin names, and Test Script always masks the password (PR #620, @roms2000)
- Fixed: Escape closes a dialog from its search field, Focus Sidebar shows a hidden sidebar, and buttons keep their width in the compact interface (PR #626, #633, #634, @roms2000)
- Fixed: The connection editor, the New Connection wizard, Network Scan, Components, the detached window and a monitored session fit a 360 px window (PR #631, @roms2000)
- Fixed: Screen readers get the right descriptions for sidebar rows, snippet variables and the Import button, and Tab skips layout-only wrappers
- Dependencies: ksni 0.4.0 (the tray on zbus 6, so the zbus 5 stack is gone), rpassword 8.0.0, zbus 6.9.0, cc 1.16.0, proc-macro2 1.0.109, pastey 0.2.4, rtoolbox 0.0.8, wasm-bindgen 0.2.131; lzma-rust2 stays at 0.26 because zip needs it
* Thu Dec 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.29.3-0
- Version bump to 0.29.3
- Added: an optional Quick Connect button in the header bar, after the sidebar button (issue #606)
- Added: an optional Search Connections button in the header bar opens the command palette with recent and saved connections (issue #606)
- Added: a Fit to Content button on the Sidebar width row; with dragging on, a double click on the sidebar edge fits and keeps the width, a second one restores it
- Added: Disconnect in the Session page of the connection menu
- Fixed: embedded RDP keeps the shape of a narrow split pane, without black bars
- Fixed: embedded VNC and RDP release held mouse buttons when GTK cancels a press, at the current pointer position
- Fixed: a failed Settings save shows a dialog with Retry and Copy Details; a failed Use OpenH264 save reverts the switch
- Fixed: Settings, Import, Clusters, Templates, Recordings, Scripts and other dialogs fit a 360 px window
- Fixed: the busy spinner is visible in the merged tab row; dialogs keep a normal header bar height in compact mode
- Fixed: the restore prompt defaults to Not Now; the connection context menu has no blank space in compact mode
- Fixed: the Select Tab list of an empty split pane has no blank strip under a single tab
- Changed: the connection context menu is short, with Duplicate, Tools and Session pages; the main menu has no Quit and is called Main Menu
- Changed: delete buttons on list rows are neutral; Highlight Rules and the SSH Agent key lists are settings groups
- Removed: Compact automatically on small windows; compact is the Compact interface setting only
- Improved: the RDP and VNC status screens follow High Contrast
- Dependencies: thiserror 2.0.24, uuid 1.30.0, zune-core 0.5.6, zune-jpeg 0.5.19, the IronRDP family (connector 0.14, session 0.15, rdpdr 0.10, egfx 0.6 and the rest), tray-icon 0.29; lzma-rust2 stays at 0.26 because zip needs it
* Wed Dec 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.29.2-0
- Version bump to 0.29.2
- Added: compact mode puts the tabs in the header bar, one row instead of two (issue #606)
- Added: a Keep Header Bar Visible pin keeps the header and tabs shown in fullscreen
- Fixed: embedded RDP mouse clicks no longer stop after the Back mouse button; buttons GTK cancels or releases unpaired are released on the server (issue #607)
- Fixed: on macOS the New Connection dialog keeps its columns level, and the tabs stay visible under the menu bar in fullscreen
- Fixed: no AdwDialog minimum size warnings; an empty split pane fits a small pane
- Changed: a narrow window keeps Settings and the split buttons in the header bar (issue #606); the Shell button is flat
- Improved: the New Connection dialog draws only when its layout changes; borders and hover tints follow the libadwaita colours; automatic compact keeps full-height tabs
- Dependencies: rtoolbox 0.0.7, rustix 1.1.7, zip 9.10.1, zstd 0.14.6, zstd-safe 8.5.0, zstd-sys 2.2.1
* Tue Dec 22 2026 Anton Isaiev <totoshko88@gmail.com> - 0.29.1-0
- Version bump to 0.29.1
- Added: the New Connection wizard has a Group row, starting on the group selected in the sidebar (issue #603)
- Added: a changed SSH host key on a Proxmox VE folder refresh shows a Host Key Changed dialog with the new key's fingerprint; Replace Key and Retry replaces the old known_hosts entry only after confirmation (issue #605)
- Fixed: a Proxmox VE folder says when a host key changed instead of reporting it as not known yet (issue #605)
- Fixed: rustconn-cli import no longer replaces a stored password of a same-named connection and stores passwords in the connection's backend profile
- Fixed: run-command and run-script --on accept only an exact connection; run-script --format json lists the hosts it left out
- Fixed: renames, moves, Simple Sync renames and emptying the Trash keep passwords that another connection still uses
- Fixed: a Proxmox VE VM keeps vm_user across a stop and start; saving a dynamic folder keeps its standalone connections; a timeout names the folder's limit
- Fixed: KeePass on a macOS set to another language finds missing entries
- Fixed: unlock dialogs, the vault entry chooser, the key button icons, Custom Command validation and labels follow the GNOME HIG
- Improved: macOS Keychain and screen-lock tests; macOS CI time limits
- Dependencies: cipher 0.5.2 -> 0.5.3, fearless_simd 1.3.0 -> 1.4.0, quick-xml 0.42.0 -> 0.43.0
* Mon Dec 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.29.0-0
- Version bump to 0.29.0
- Added: Proxmox VE dynamic folders list cluster nodes, VMs and containers over SSH; a refresh keeps the connections current
- Added: connections and groups can keep passwords in a second Bitwarden account, KeePass database or any other named backend
- Added: a connection can read its password from an existing vault entry instead of a RustConn-managed copy; New Connection from Vault Entry fills name, host and protocol from the chosen entry
- Added: the sidebar key button shows the vault state with an icon and colour; a locked vault can be unlocked from a connection dialog
- Added: Keep Shell Open runs a Custom Command in a local shell that stays open after the command finishes
- Added: New Connection has a search field, Cloud and Infrastructure columns, and 18 new built-in Custom Command templates
- Fixed: password moves across backends refuse an occupied destination before writing and preserve a shared source; group renames and Trash use each entry's own store
- Fixed: Custom Command with Keep Shell Open no longer passes RUSTCONN_PASSWORD to the interactive shell
- Changed: Welcome shows one row for vertical and horizontal splits again
- Changed: Tunnel Through SSH selector in the Web connection editor uses a native adw::ComboRow (no more character-by-character wrapping)
- Dependencies: tokio 1.55.0, ordered-stream 0.2.1
* Sun Dec 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.28.3-0
- Version bump to 0.28.3
- Added: the terminal menu has Copy as HTML, which copies the selection with its colours and styles as HTML together with the plain text (issue #598, @yodatak)
- Added: the connection editor says under Password Source whether a password is saved in the system keyring, without reading it (PR #596, @giuliolibrando)
- Added: rustconn-cli run-script --format json prints each host's exit code, stdout, stderr and timed_out as one JSON document; the text output is unchanged
- Added: rustconn-cli run-command runs one command on one SSH connection with run-script's host key, --yes and saved password rules
- Added: rustconn-cli --detailed-exit-codes exits 3 for a connection not found, 4 for a refusal and 5 for a command that ran and failed; the default exit codes are unchanged
- Fixed: a monitoring host or user name that starts with a dash is no longer read as an ssh option (PR #595, @giuliolibrando)
- Changed: the monitoring SSH runner is shared (PR #595, @giuliolibrando); the JSON schema of rustconn-cli list and show is documented and tested; the JSON of list, show, test and monitor is built apart from printing it (from PR #599, @giuliolibrando)
- Dependencies: libc 0.2.191 -> 0.2.192, zbus and zbus_macros 6.7.0 -> 6.8.0; zoter 0.3.0 is new in the tree; no advisories reported by the audit

* Sun Dec 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.28.2-0
- Version bump to 0.28.2
- Added: Settings, Interface, Window, Tab Title shows the parent folder, the full folder path or the host name with the connection name in tab titles, for every protocol, split views, detached and cluster windows; a Rename Tab label is kept when the connection is renamed (issue #597, @mahescho)
- Fixed: Inject Password at Escalation Prompts answers sudo-rs, the default sudo from Ubuntu 25.10 ([sudo: authenticate] Password:), and the sudo-rs su ([su: authenticate] Password:), translated prompts and the full-width colon of Chinese included
- Fixed: New Connection keeps its protocol groups in a 4x1 or 2x2 grid, and a long word in a group no longer cuts off the right-hand group (PR #580, @giuliolibrando)
- Fixed: a connection's own Local Variables apply in its host, username and other fields for SSH, Telnet, WinRM, RDP, VNC, SPICE and the Web SOCKS proxy, and @ask: answers reach those fields, Expect responses and a Custom Command (PR #585, @giuliolibrando)
- Fixed: a host or user name that starts with a dash is refused before ssh, Telnet, WinRM, MOSH, a VNC viewer, mc, rustconn-cli connect or rustconn-cli sftp starts, so it cannot be read as an option; ssh -G gets the host after --
- Fixed: Command finished in the Activity Monitor can be set up: a Server Setup row and a toast offer lines for ~/.bashrc or ~/.zshrc on the server that send VTE's OSC 666 sequence, which the documentation now names instead of OSC 133
- Fixed: SSH tunnels through a slow jump host no longer fail after 10 seconds with not ready after 40 attempts; a tunnel whose ssh is still running is waited for up to 30 seconds, and a dead jump host is still reported after about 8 seconds
- Changed: Execute Snippet defaults to Ctrl+Shift+Z (was Ctrl+Alt+E, a key of Emacs and other terminal programs); a key changed in Settings is kept
- Improved: a VNC tab that is not visible checks its connection about every quarter second instead of every 16 ms
- Dependencies: patch updates: ironrdp-mstsgu 0.1.1 → 0.1.2, ironrdp-tls 0.3.1 → 0.3.2, notify 9.0.0 → 9.0.1, openssl 0.10.82 → 0.10.83, openssl-sys 0.9.118 → 0.9.119, smallvec 1.16.6 → 1.16.7; the Flatpak copy of cargo-sources.json is regenerated
* Fri Dec 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.28.1-0
- Version bump to 0.28.1
- Added: Ásbrú-CM import brings the saved passwords along, decrypted, into the secret backend; on macOS the Ásbrú config is also looked up in ~/.config/asbru and ~/.config/pac (PR #560, @giuliolibrando)
- Added: an SFTP Client row in Settings, Connection, Core Clients shows which app Open SFTP starts, or says to install FileZilla (PR #574, @giuliolibrando)
- Added: rustconn-cli list --group and test --group take --recursive (-r) to cover the connections of every sub-group too
- Added: rustconn-cli import stores the passwords an imported file carries in the secret backend, as the GUI import does, and the summary and --dry-run count them
- Added: Ctrl+D closes the tab of an ended or failed session, the way Q on the Session disconnected banner does, in tabs, split panes, detached and cluster windows; a running session still gets the key, and a Ctrl+D held while the shell exits does not close the tab (issue #584, @KFERMercer)
- Changed: the Flatpak ships picocom 2024-07 (was 3.1); the Flatpak manifests in packaging/flatpak now match the Flathub manifest
- Changed: the Flatpak bundles FreeRDP 3.35.0 (was 3.34.2)
- Changed: the sidebar reloads faster when there are no Smart Folders
- Changed: terminal zoom works with Cmd on macOS as well as Ctrl, and Ctrl+* resets the zoom like Ctrl+0 (PR #569, @giuliolibrando)
- Changed: the sidebar notes badge is a document icon instead of a pencil (issue #572, @giuliolibrando)
- Changed: Shift+Insert pastes the clipboard in the terminal through the safe-paste confirmation, and Ctrl+Shift+C and Ctrl+Shift+V act on a focused text field instead of the terminal behind it (PR #567, @giuliolibrando)
- Changed: rustconn-cli --icon is checked like the GUI's Icon field, and a Font Awesome name the GUI does not bundle gets a warning
- Changed: the strings new in this release are translated in every catalogue, machine-written outside Ukrainian
- Changed: the terminal font is picked with the GTK font button from the installed monospaced fonts instead of typed (PR #581, @giuliolibrando)
- Fixed: no RDP auto-reconnect or FreeRDP fallback, and no disconnected-tab handling for RDP and VNC sessions, while RustConn quits
- Fixed: a VNC or RDP tab whose connection failed gets the red offline mark, and a session that ends in a tab out of sight sets the tab's attention state
- Fixed: Escape closes the Execute Snippet picker (issue #537)
- Fixed: connections imported from Ásbrú-CM no longer all show the notes badge; Ásbrú's generated first description line is dropped (PR #571, @giuliolibrando)
- Fixed: the Welcome page buttons no longer stack on top of the lists below with GTK 4.14 on Ubuntu 24.04 (PR #575, @giuliolibrando)
- Fixed: the Welcome page Keyboard Shortcuts list shows the keys (PR #577, @giuliolibrando)
- Fixed: the connection editor has no duplicate close button, and the Network Mode choice reads Inherit instead of a cut-off label (PR #578, @giuliolibrando)
- Fixed: VNC requests the whole screen again after a resize or a Fit-window request the server ignores, at most every half second, so UltraVNC no longer stays blank (PR #566, @asgitcode-tech)
- Fixed: Open SFTP on Linux starts the system's default SFTP app, falls back to FileZilla, Dolphin, Nautilus, Caja, Nemo or Thunar, and says so when none is available (PR #573, @giuliolibrando)
- Fixed: testing a connection through a jump host no longer fails for RDP, HTTP and WinRM targets
- Fixed: a jump host whose host key is not accepted yet is reported as such instead of as needing an interactive login
- Fixed: rustconn-cli tables end with a newline
- Fixed: Settings, Connection, Global Jump Host is a combo row like the other choices (PR #583, @giuliolibrando)
- Fixed: the Welcome page columns no longer light up under the pointer (PR #579, @giuliolibrando)
- Fixed: the New Connection cards line up in rows, and the page fits narrow windows (PR #580, @giuliolibrando)
- Fixed: the embedded RDP and VNC clients show a green check in Core Clients instead of an accent dot that read as an error (PR #582, @giuliolibrando)
- Fixed: a Web connection tunnelled through a password SSH host no longer fails on its first open; the saved password is looked up for the SOCKS tunnel
- Fixed: VNC through an SSH tunnel no longer trips TigerVNC's Too many security failures, because the tunnel is checked without connecting through it
- Fixed: no VNC connection is unencrypted warning for a VNC session that runs through an SSH tunnel
- Dependencies: blowfish 0.10, new, for the Ásbrú-CM password import
- Dependencies: patch and minor updates: block-buffer 0.12.3, cc 1.15.0, field-offset 0.3.7, kurbo 0.13.2, muda 0.22.3, toml_edit 0.25.22, zbus and zbus_macros 6.7.0, zip 9.10.0 and lzma-rust2 0.25.0 → 0.26.1, one copy shared with zip; zocket 0.2.1 is new in the tree; the Flatpak copy of cargo-sources.json is regenerated
* Thu Dec 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.28.0-0
- Version bump to 0.28.0
- Added: an icon picker for the Icon fields of connections, groups, templates, Smart Folders, the wizard and Batch Edit (PR #538, @giuliolibrando)
- Added: the icon picker has a Font Awesome page with 609 brand logos of systems, clouds and vendors (PR #556, @giuliolibrando)
- Added: rustconn --quick-connect opens an empty Quick Connect dialog and rustconn --minimized starts with the window minimised
- Added: rustconn --config-dir DIR and RUSTCONN_CONFIG_DIR run the GUI on its own configuration directory as a separate instance; RUSTCONN_CONFIG_DIR exported for the session now also moves the GUI. The credential stores and the keyring stay shared with the default directory
- Added: a Max Files field in the connection editor keeps only the newest N log files of a connection (use 2 or more with parallel sessions of one connection)
- Added: a search field in the Select Tab list of an empty split pane when more than six tabs are open
- Added: a shortcut for Execute Snippet (Ctrl+Alt+E) and key labels in the terminal menu, which always lists Execute Snippet (issue #537)
- Added: the connection editor reopens on the tab you left it on (issue #537)
- Changed: the connection editor opens faster, the dialog now measures only the page on screen (PR #534, @giuliolibrando)
- Changed: the SPICE settings that remote-viewer ignores are greyed out
- Changed: smoother scrolling with the Cairo renderer, whose CSS no longer draws single borders through per-side gradients (findings from PR #535, @giuliolibrando)
- Changed: the strings new in this release are translated in all 19 catalogues, machine-written outside Ukrainian
- Fixed: the connection editor finds imported passwords (PR #563, @giuliolibrando)
- Fixed: unlocking the portable file at connect time is remembered, and a portable passphrase entered in Settings with Don't save lasts the session (PR #564, @giuliolibrando)
- Fixed: SSH config import keeps the jump host in the editor, and hosts without an IdentityFile can be saved (PR #562, @giuliolibrando)
- Fixed: unlocking Bitwarden in Settings updates the Status row too
- Fixed: TFTP on port 69 no longer fails on macOS right after the administrator prompt
- Documentation: the CLI reference explains BW_SESSION for rustconn-cli with Bitwarden
- Fixed: the scroll wheel no longer changes number fields such as a port (PR #548, @giuliolibrando)
- Fixed: a Bitwarden read no longer waits 30 seconds for a bw that has finished (PR #554, @giuliolibrando)
- Fixed: closing a session no longer logs SSH monitoring failures
- Fixed: a connection with no host and port, such as Kubernetes, no longer starts an auto-reconnect probe that cannot succeed
- Fixed: a closing VNC session no longer logs an error
- Fixed: a group rename or move no longer overwrites a different stored password in the keyring or Keychain, keeps a key another connection still uses, and no longer logs errors for entries that do not exist
- Fixed: the TFTP administrator helper is checked along its whole path before pkexec runs it
- Dependencies: patch updates, among them hyper-rustls 0.27.11, picky-asn1-x509 0.16.2 and zune-jpeg 0.5.17; the Flatpak's bundled fast_float 9.0.1
- Internal: a release build fails without glib-compile-resources (RUSTCONN_REQUIRE_FONTAWESOME) instead of shipping without the Font Awesome icons
- Internal: one copy of the vault key planners in rustconn-core, unused code removed, store benchmarks, and release scripts that pin the metainfo screenshots to the release tag

* Tue Dec 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.11-0
- Version bump to 0.27.11
- Added: sidebar context menus show each item's keyboard shortcut at the right (issue #537)
- Fixed: GNOME Remote Login (issue #392) no longer makes the embedded RDP client reconnect endlessly; the client follows the server's two redirections (login screen, then the user's session) in the same tab, checking the certificate the redirecting server reported before it sends a password (PR #546, @iliqiliev)
- Fixed: embedded RDP signs in to Protected Users accounts with Kerberos (issue #351) through sspi 0.24
- Fixed: a VNC connection that fails before it connects no longer stays on connecting in the sidebar
- Fixed: the connection editor no longer shows the Windows Domain row for SSH connections (PR #539, @giuliolibrando)
- Fixed: macOS: Cmd+C, Cmd+V and Cmd+A work in terminal sessions (PR #545, @giuliolibrando)
- Fixed: macOS: the interface language works when started from the Dock or Finder, and a language picked in Settings applies (PR #540, @giuliolibrando)
- Fixed: macOS: Open SFTP no longer opens VLC; a registered file-transfer client or FileZilla is used, otherwise a message says what to install (PR #543, @giuliolibrando)
- Fixed: monitoring bar tooltips no longer close as soon as they open, and the Disk tooltip lists disks instead of container mounts (PR #544, @giuliolibrando)
- Fixed: empty lists in dialogs show a padded placeholder row (PR #541, @giuliolibrando)
- Fixed: rustconn-cli dynamic-folder no longer panics, and set, remove and refresh save their changes
- Fixed: Italian uses one term for jump host (PR #542, @giuliolibrando)
- Dependencies: IronRDP December 2026 releases (ironrdp-connector 0.13, ironrdp-session 0.14, ironrdp-tokio 0.13, ironrdp-displaycontrol 0.11, ironrdp-rdpeai 0.3); RUSTSEC-2023-0071 (rsa) is fixed instead of ignored; jni 0.22.5
* Tue Dec 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.10-0
- Version bump to 0.27.10
- Added: TFTP port 69 without running RustConn as root: choosing the standard port offers Start with Administrator Rights, which opens only the UDP socket through pkexec (macOS: the administrator prompt) and keeps serving files as your own user (PR #530, @shafiev). The helper runs as root only when it and its directory are root-owned and not group- or world-writable on Linux; the received socket is close-on-exec; a running TFTP server is stopped first and the helper's error is shown; the packages recommend pkexec/polkit
- Added: Local Shell action in the launcher's right-click menu (rustconn --shell), plus the GTK category and StartupNotify in the desktop entry
- Fixed: elevated credentials type the sudo, su and doas password again (issue #531); since 0.27.7 the cursor line was read empty, so no repeatable expect rule ever answered, in any language
- Fixed: the embedded VNC viewer no longer requests the whole screen about 60 times a second; since 0.27.9 every desktop-size report asked for a full frame, and the server answers each full request with its size again. A full refresh now follows only a real size change
- Changed: the AppStream metainfo no longer lists a remote icon URL
- Documentation: the pager instruction in the script reference, SPICE notes (Show Local Cursor has no effect with remote-viewer), README and CLI reference corrections, and the heapless and zbus advisories recorded in deny.toml
- Internal: removed the unused OnlineAction enum, the ImportOperationResult alias and the dead .drop-into-group CSS; po/target build output is no longer tracked; shell-words is declared once in the workspace; a smoke test now covers the template, cluster, var, smart-folder, history, stats, codec and wol subcommands
- Dependencies: ironrdp-graphics 0.11.2, tar 0.4.47, tracing 0.1.45, tracing-subscriber 0.3.24; Flatpak sources follow Cargo.lock
* Mon Dec 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.9-0
- Version bump to 0.27.9
- Added: Settings -> Terminal -> "Wheel sends PageUp/PageDown" (off by default): on a full-screen program the wheel sends PageUp/PageDown instead of arrow keys, for interfaces such as agent TUIs that scroll on those keys; it yields to a program whose mouse tracking reaches the terminal (PR #526, @asgitcode-tech; design by @HAD-s, #525)
- Fixed: opening a connection's files no longer breaks on a user name or folder with special characters such as @, #, ? or %
- Fixed: a VNC session shows its desktop immediately after a desktop-size change (PR #527, @asgitcode-tech)
- Dependencies: Flatpak fast_float 9.0.0 (VTE build dependency), autocfg 1.5.2, openssl-macros 0.1.2, wide 1.8.0, yuv 0.8.23; Flatpak sources and CLI downloads current; no advisories reported by cargo deny
* Sat Dec 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.8-0
- Version bump to 0.27.8
- Added: .rdp and .vv files handed over by Finder open in RustConn on macOS
- Added: Components -> evil-winrm installs the Ruby gem into a private gem home on native Linux (needs Ruby, a C compiler, make and the Ruby and Readline development files)
- Added: scripts can start a session inside a named cluster with start: <connection> cluster=<name>
- Dependencies: tokio 1.54.2, rustls 0.23.49, aws-lc-rs 1.20.0, IronRDP crates to their next patch release, ksni 0.3.9 and other patch updates; Flatpak sources and CLI downloads current; no advisories reported by cargo deny
* Thu Dec 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.7-0
- Version bump to 0.27.7
- Added: Settings -> Terminal -> "Apps cannot capture the mouse" (off by default): RustConn strips the mouse-capture requests from a program's output, so drag selects, right-click opens the menu and the wheel scrolls even while tmux or an SSH agent harness asks for the mouse; a plain click then opens a link (PR #524, @asgitcode-tech)
- Fixed: Expect rules no longer re-fire while an agent interface redraws; a repeating rule answers on the line the cursor sits on (PR #524, @asgitcode-tech)
- Fixed: a tunnel through an SSH jump host now uses the jump host's key for RDP, VNC and SPICE connections (#523)
- Dependencies: chrono 0.4.45 -> 0.4.46, keccak 0.2.2 -> 0.2.3; Flatpak sources and CLI downloads current; no advisories reported by cargo deny
* Thu Dec 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.6-0
- Version bump to 0.27.6
- Fixed: closing Settings after turning "Compose dead keys in RustConn" on or off no longer crashes RustConn: the switch is applied once the save has released the application state, and a sidebar rebuild that finds the state held runs on idle instead of aborting (#486, reported by @pnand-prevas)
- Dependencies: p521 0.14.0 -> 0.14.1 (RUSTSEC-2026-0662), cpufeatures 0.3.1 -> 0.3.2, siphasher 1.0.4 -> 1.0.5; Flatpak sources and CLI downloads current; no advisories reported by cargo deny
* Wed Dec 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.5-0
- Version bump to 0.27.5
- Added: a Connection Details button on the tab bar opens a popover with the connection's host, port, address, username, password, SSH command and custom properties, each with a copy button (#521, requested by @thiagoojack); rustconn-cli add and update take --rdp-view-only
- Fixed: Connect All on a group no longer opens a "Could not read the password" dialog per connection: vault reads run one after another and an unreadable backend asks once; the window no longer freezes while a jump host tunnel for RDP, VNC or SPICE comes up, and a tunnel that fails opens the failure tab; a Settings save that was refused (after restoring a backup) is reported instead of looking saved
- Removed: the unused multi-monitor layout of the embedded RDP client
- Dependencies: ecdsa 0.17.0 -> 0.17.1 (0.17.0 was yanked), hyper-util 0.1.21 -> 0.1.22 with system-configuration 0.7 -> 0.8, hybrid-array 0.4.15 -> 0.4.16, picky-asn1-der 0.5.8 -> 0.5.9, rand 0.10.4 -> 0.10.5; Flatpak sources and CLI downloads current; no advisories reported by cargo deny
* Wed Dec 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.4-0
- Version bump to 0.27.4
- Added: a connection that fails to start opens a tab that names it, shows where it was going and why it failed, and offers Retry, so the reasons of Connect All stay readable after the toasts would have gone (#520)
- Fixed: Expect rules fire again after a reconnect that kept the scrollback, and read the current screen after clear, past the scrollback limit and in a background tab (PR #518, by @asgitcode-tech); a re-armed Expect rule no longer answers the prompt the previous session left on screen; the SSH sign-in failure check and the script runner read the current screen too
- Dependencies: serde 1.0.229 -> 1.0.230, unicode-segmentation 1.13.3 -> 1.14.0, combine 4.6.9 -> 4.6.10, schannel 0.1.30 -> 0.1.31; CI actions typos 1.53.0, action-gh-release 3.0.5, install-action 2.90.13; Flatpak sources current; no advisories reported by cargo deny
* Tue Dec 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.3-0
- Version bump to 0.27.3
- Added: Settings > Terminal > Compose dead keys in RustConn makes GTK compose dead keys and Compose sequences itself, for KDE Plasma, where Plasma Keyboard composes nothing in a terminal; off by default, Linux only (#486)
- Fixed: a connect reads only the secret global variables it references, on a worker thread before the session starts, so the window no longer freezes while KeePass or another vault answers, and a vault that was just unlocked is asked again at once (#516); a jump host or ProxyJump changed in Settings, a group, a connection or Batch Edit is recorded as the known route instead of asking "Routing changed" for every connection (#515); a View Only pane of a split tab is marked with the split pane names off; building from source links again on a system with AWS-LC installed, such as the Arch aws-lc package (#517)
- Dependencies: resvg 0.50 -> 0.51 with usvg, harfrust, read-fonts and skrifa; no other Cargo update available; Flatpak sources current; no advisories reported by cargo deny
* Mon Dec 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.2-0
- Version bump to 0.27.2
- Added: closing a connected tab asks first, in the main window, detached windows and session group windows, with a setting to turn it off (#505); a "Connecting to ..." card covers RDP, VNC, Web and terminal sessions until they have something to show; an Actual Size button on the RDP and VNC toolbar; VNC connections choose how the remote desktop is sized (fit to window, fixed size or server size), also from rustconn-cli; a session tab's menu copies its connection's fields again, and Ctrl+Alt+C copies the active tab's address (PR #514, @shafiev)
- Fixed: the Connecting card no longer stays over a silent terminal session; Reload in the embedded Web viewer restarts its load timeout; a manual Web zoom is kept in a narrow panel and a fitted zoom is no longer saved; an embedded VNC session resizes the server's desktop to the viewer; Expect rules are armed again after an in-place reconnect (PR #513, @asgitcode-tech)
- Changed: a tab shows a spinner while connecting and a red mark when disconnected (#512, partly); an embedded VNC session resizes a TigerVNC/Xvnc desktop to the viewer by default
- Dependencies: vnc-rs 0.6 -> 0.6.1 minimum; block-buffer, borsh, crypto-bigint, getrandom, hyper, rcgen and simd_cesu8 patch/minor updates; Flatpak FreeRDP 3.34.1 -> 3.34.2; no advisories reported by cargo deny
* Sun Dec 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.1-0
- Version bump to 0.27.1
- Fixed: an xrdp session opened in the external RDP client no longer drops right after sign-in; a stored password is typed at a Mosh connection's password prompt; a telnet session the server closes is no longer reconnected every minute, and every exit check now sees a terminal session's last line; an SFTP tab in Midnight Commander shows connected once mc's panels are up, not before sign-in and not 30 s later; remote monitoring stops at once on a host without /proc; Send Ctrl+Alt+Del stays off until the embedded RDP or VNC session is connected; the embedded session toolbar relays out as soon as the window turns compact; leaving View Only restores each RDP/VNC input action to the state it had; a screen reader announces the session bar's status text; the Web toolbar's menu button matches the RDP and VNC one and its revealed toolbar no longer blocks clicks beside its buttons (PR #489, @asgitcode-tech); automation rules match on colored prompts (@asgitcode-tech)
- Changed: CI actions cargo-deny-action 2.1.1 -> 2.1.5 and install-nix-action 31 -> 32; the GUI smoke job runs without a session bus
- Dependencies: serde_json 1.0.154 -> 1.0.157, ctutils 0.4.8 -> 0.4.9; no advisories reported by cargo deny
* Sun Dec 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.27.0-0
- Version bump to 0.27.0
- Added: telnet://, vnc:// and rdp:// links open Quick Connect with the protocol, host, port and user name filled in (#487); Settings > Components marks the downloads that are not checked against a SHA256 hash; managed CLI installs on native Linux (Teleport, Boundary, Hoop.dev, Bitwarden CLI, Proton Pass CLI, kubectl, and TigerVNC on x86_64); rustconn-core gains a component registry and shell_escape::try_escape_path; rustconn-cli add --print-id, group delete --cascade [--force] and test --group
- Fixed: the embedded RDP client keeps a slow Windows sign-in instead of dropping it at 15 s; a failed external FreeRDP no longer shows as connected and macOS prefers SDL FreeRDP; a Kubernetes temporary pod gets a unique name; an SSH connection that still asks for a password no longer shows as connected after OpenSSH's post-quantum notice; rustconn --shell, --connect and opening an .rdp or .vv file work, also while RustConn is running (#64), and opening an .rdp file again reuses the connection it saved; Quit, Ctrl+Q, the tray's Quit, a logout and kill save the sessions for the next start and run the shutdown steps; rustconn-cli import keeps a group whose name is already taken, and rustconn-cli no longer undoes what was saved elsewhere while a command ran; Backspace at a password prompt erases a whole non-ASCII character; dead keys and IBus or Fcitx input work in the Proton Pass sign-in terminal; managed CLI downloads are size-capped, cannot write outside their directory and keep the installed version when an update fails; the Bitwarden CLI is stopped on quit and when it is no longer used; the TFTP server, Open Browser via Tunnel and component installs no longer freeze the window; translations no longer repeat a sentence; the View Only eye and clicks beside the session toolbars work in every embedded RDP and VNC session (PR #485, PR #488, @asgitcode-tech); clients in ~/bin, ~/.local/bin and ~/.cargo/bin are found; a missing Telnet or VNC client is reported with install advice
- Changed: the RDP and VNC session toolbars are one HIG-style bar that no longer covers the remote window's controls or clips at the edge; Debug Logging moved to Settings > Terminal > Diagnostics; Batch Edit and Move to Group are in-window dialogs; searching a large list is about five times faster; quitting no longer waits for a hung SSH ControlMaster socket and a silent agent one after the other; the idle application wakes up about a third as often
- Documentation: the user, CLI, architecture, packaging and integration guides match the 0.27.0 code and packages
- Dependencies: semver-compatible Cargo.lock updates; tray-icon 0.27 -> 0.28; rustls 0.23.46 -> 0.23.48, anstyle-query and anstyle-wincon updated; Flatpak VTE 0.84.1 -> 0.84.3, fast_float 8.3.3 -> 8.4.0, waypipe 0.11.2 -> 0.11.3
* Tue Dec 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.9-0
- Version bump to 0.26.9
- Added: Run Local Script runs .rsc session scripts on many hosts, picks hosts and scripts in the window, keeps one output file per host and re-runs the hosts that did not succeed (PR #476, @shafiev); an RDP connection can be saved as View Only (PR #481, @asgitcode-tech); Settings > Clients lists evil-winrm; Ctrl+Alt+S opens Tools > Scripts
- Fixed: restoring a settings backup no longer loses the Secrets settings and global variables (#470); the View Only eye reaches a tab in a separate window (PR #480) and the VNC connecting screen shows one status (PR #479), both by @asgitcode-tech; answering a script question can no longer abort RustConn; the Clients tab is translated; kubectl 1.28 and later is detected; a missing Bitwarden CLI is reported as missing
- Changed: one missing-evil-winrm message for the session banner and rustconn-cli, with the user gem route and a macOS note; the script question dialog and the restore dialog follow the GNOME HIG
- Removed: the unused rustconn-core async credential resolver and nine span names
- Security: Passbolt error text no longer shows a short or re-encoded password; a hidden script answer that nobody takes is wiped
- Dependencies: byteorder 1.5.0 -> 1.5.1, gettext-rs 0.8.0 -> 0.9.0, http 1.5.0 -> 1.6.0, image-webp 0.2.4 -> 0.2.5, muda 0.21 -> 0.22, notify 8.2 -> 9.0, picky-asn1-der 0.5.7 -> 0.5.8, tray-icon 0.26 -> 0.27, zbus 6.5.0 -> 6.6.0; Flatpak FreeRDP 3.33.1 -> 3.34.1
* Mon Nov 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.8-0
- Version bump to 0.26.8
- Added: Session toolbar position setting for the compacted toolbar handle (PR #468); Right-click always shows the menu setting for terminals whose program captures the mouse (PR #475); both contributed by @asgitcode-tech
- Fixed: password files left by a killed or crashed run are removed at the next start; rustconn-cli moves a stored password, and a group's own KeePass password, on a rename or group change, and copies a KeePass entry to the new .kdbx when the database changes; the session toolbar's Paste button no longer pastes again on the next Enter (PR #467, @asgitcode-tech)
- Changed: error toasts stay 10 seconds; saving a large connection list is about 19 times faster, and a save no longer re-reads every connection file; Save, Create and Export are text buttons in the group, smart-folder and export dialogs; the Edit Group dialog can be narrower; RUSTCONN_REMOTE_EDIT_MAX_BYTES raises the remote file editor limit; rustconn-cli test reports a skip_kind for jump host skips; a drop into a collapsed group shows a toast; the unused rustconn-core LazyGroupLoader and SelectionState are removed
- Internal: one place decides whether an ended session reconnects; start-up file sweeps run on a background thread; a weekly RUSTSEC-2023-0071 review check; CI and verify.sh fail on a new duplicate dependency; fix_all_po.py reads po/
- Dependencies: sha2 0.11.2 -> 0.11.3
* Sun Nov 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.7-0
- Version bump to 0.26.7
- Added: a group decides whether its connections are offered as jump hosts (Inherit, Offer or Don't offer), with rustconn-cli group create and edit --offer-as-jump-host (#465)
- Fixed: Group Sync carries the Offer as Jump Host switch and the group's choice, so imported connections keep their opt-out (#465)
- Dependencies: curve25519-dalek 5.0.0 -> 5.1.0, gettext-sys 0.27.0 -> 0.27.1, ipnet 2.12.2 -> 2.12.3, zune-core 0.5.3 -> 0.5.4
* Sat Nov 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.6-0
- Version bump to 0.26.6
- Added: right-click menu on the tabs of a tabbed window (#460); Backspace and Delete key choice for Serial connections (#464); sort order for the snippets list, stable by default (#466); group names in Jump Host lists and an Offer as Jump Host switch on SSH connections (#465)
- Fixed: automatic sudo and su passwords are answered on non-English systems, but never for an unrelated [sudo] line; Belarusian password-change prompts are left alone; sidebar drag-and-drop zones are larger and steadier, and a drop leaves no highlight or selection behind
- Dependencies: arrayvec 0.7.8 -> 0.7.9, cc 1.11.3 -> 1.12.0, find-msvc-tools 0.1.15 -> 0.1.16, zip 9.8.2 -> 9.9.0
* Fri Nov 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.5-0
- Version bump to 0.26.5
- Added: View Only toggle in the embedded VNC and RDP toolbars (#450, #454) with a tab marker, and one Rename Tab for local-shell and connection tabs (#455); Ctrl+click opens links in terminals (#458), asking before an OSC 8 link whose target differs; rustconn-cli Kubernetes flags for add and update, run-script --accept-new-host-keys, export --group and --tag, duplicate --name and a positional connection for tag add/remove
- Fixed: session tabs show the connection's custom icon (#453); run-script finds KeePass passwords; Telnet auto-fill sends the password when the server echoes the username; a wrong RDP password asks again instead of opening FreeRDP, and legacy-only RDP security is explained; external TigerVNC viewers get the stored password; SFTP via mc adds unencrypted legacy PEM and PKCS#8 keys; no Gtk-CRITICAL lines when an editor opens; rustconn-cli show prints every protocol setting, update can turn switches off, add --from-file accepts hand-written entries, test follows jump hosts and reports skips, and Web and Zero Trust ports are correct
- Dependencies: ksni 0.3.7 -> 0.3.8, sha2 0.11.1 -> 0.11.2, zerocopy 0.8.65 -> 0.8.66; des 0.9.0 now a direct dependency
* Wed Nov 25 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.4-0
- Version bump to 0.26.4
- Added: Remmina SSH tunnels import as a linked Jump Host (#449, #450); eleven SecureCRT-inspired script examples (TDR, guarded erase, command capture, BGP peers, OUI lookup, guarded write scripts) with the caption and oui verbs; rustconn-cli report with 17 further report kinds
- Fixed: VNC honours the connection's Jump Host, embedded and external (#450), and no longer connects directly when the jump host cannot be read; editing a cluster no longer leaves the list empty (#451); scripts that use log no longer abort the app; Skip Duplicates keeps imported profiles linked to the existing bastion
- Changed: rustconn-cli report runs ssh non-interactively and names failed hosts
- Dependencies: clap 4.6.9 -> 4.6.10, constant_time_eq 0.6.1 -> 0.6.2, crc32fast 1.5.5 -> 1.5.6, h2 0.4.20 -> 0.4.21, toml 1.2.2 -> 1.2.3, zerocopy 0.8.64 -> 0.8.65, zlib-rs 0.6.8 -> 0.6.9, zstd 0.14.4 -> 0.14.5, zstd-safe 8.3.0 -> 8.4.0, zstd-sys 2.1.3 -> 2.2.0
* Tue Nov 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.3-0
- Version bump to 0.26.3
- Fixed: sidebar status no longer stuck on "connecting" for a missing client, a refused VNC login, or Mosh, Serial and Kubernetes sessions; embedded RDP asks for the password when a Windows host requires NLA; auto-reconnect stops on a session that keeps closing and on a refused WinRM sign-in; "Open Settings" from the password-store dialog opens Secrets; client version probes no longer hang for their full timeout
- Fixed (macOS): Keychain passwords for connections without a domain read back; a missing KeePassXC entry with translated keepassxc-cli messages no longer reported as an unreadable database; rustconn-cli secret status reports the Keychain
- Documentation: macOS protocol client tools; WinRM local administrator refusal (LocalAccountTokenFilterPolicy)
- Dependencies: hyper 1.12.0 -> 1.13.0
* Mon Nov 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.2-0
- Version bump to 0.26.2
- Added: Proton Pass secret backend (#444) with the Proton Pass CLI in Flatpak Components and an in-app sign-in dialog; rustconn-cli secret --backend proton-pass
- Fixed: Proton Pass hardening and review fixes (flag-like names refused, sign-in links limited to proton.me, pass-cli errors reported, 90 s operation cap); SPICE socket connections no longer ask for a host; wizard Next follows the typed host; flaky terminal search test
- Dependencies: yuv 0.8.20 -> 0.8.21, zip 9.8.1 -> 9.8.2
* Mon Nov 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.1-0
- Version bump to 0.26.1
- Added: drag tabs between windows or out into a new one (PR #443); drag a whole split out into its own window; drop a tab onto an empty split pane; quick terminal theme picker; template editor printer redirection and session toolbar; SPICE socket path in the wizard
- Fixed: non-modal terminal search bar (#442); an edited user name wins over the vault and the credential cache; Save & Connect keeps the typed password; jump-host connects wait for the startup keyring; Esc while dragging a tab no longer opens a window
- Changed: the window no longer waits for the keyring, ssh-agent or example scripts at start; system tray switch on its row; monitoring hints name SSH; unused rustconn-core API removed
- Dependencies: ashpd 0.14.2 -> 0.14.3, hashbrown 0.17.1 -> 0.17.2

* Sat Nov 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.26.0-0
- Version bump to 0.26.0
- Added: Duplicate via Wizard in the tab menu (#437); built-in script recording (#373); read-only session sharing over HTTP and WebTransport, with a shared-tab marker and Stop Sharing; read-only TFTP server; remote file editor
- Added: fwknop SPA keys move from connections.toml to the secret store (F-08)
- Fixed: the custom SSH agent socket in Settings now reaches every ssh launch (F-01); terminal search Highlight All draws the matches (#441, #442); the remote editor keeps edits when an upload fails; script recorder, TFTP and share relay hardening; keys act on the whole multi-selection
- Fixed: the pre-connect task, port knock and SPA no longer freeze the window; QUIC sharing without STUN listens on one address; TFTP reads are re-checked after open
- Changed: Header-bar actions follow the GNOME layout; menu wording, broadcast names, command palette labels and tooltips are unified and translated in all locales
- Improved: import lists entries that fail validation; selection mode counts and ticks; deleting several items offers Undo
- Dependencies: ashpd 0.14.2, clap 4.6.9, oo7 0.7.3, toml 1.2.2, url 2.5.9, zbus 6.5.0, zcheapstr 1.4.0, zip 9.8.1 and others
- Fixed: a viewer who joins a shared session while a full-screen program (htop, vim) runs no longer keeps its leftovers after the program exits
- Improved: Stop Sharing and Stop Script Recording in the command palette; a tab being recorded shows a marker; a share warns five minutes before it ends; the SPA key backup is deleted after the first SPA connection
* Fri Nov 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.25.6-0
- Version bump to 0.25.6
- Added: Open SFTP in the tab menu of an SSH or SFTP tab (#240)
- Changed: Wake-on-LAN is offered only for a connection with a Wake-on-LAN configuration, in the sidebar and in smart folders
- Fixed: embedded RDP overflowed the window at Display Scale above 100% (#439); Kerberos NLA MIC mismatch hands off once to external FreeRDP with /sec:nla (#351); rustconn-cli test skips Zero Trust and serial connections; rustconn-cli delete removes the stored vault credential
- Improved: rustconn-cli show lists the AWS SSM profile and region and the RDP ignore_certificate flag; AWS SSM shows no placeholder port
- Dependencies: ashpd 0.14.1, libbz2-rs-sys 0.2.7, oo7 0.7.2, pin-project-lite 0.2.18, zcheapstr 1.3.0, zip 9.8.0
* Thu Nov 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.25.5-0
- Version bump to 0.25.5
- Added: Debug Logging dialog, sidebar empty states, per-tile Broadcast check in Tile Tabs (#351, #436)
- Fixed: pager text in script logs, existing log permissions kept, hidden ask default stops the script, Tab Broadcast notice name
- Changed: per-pane Broadcast checks need three terminals; consistent names for Tab Broadcast, Execute Snippet and Filter Command
- Dependencies: regex 1.13.2, regex-automata 0.4.19, regex-syntax 0.8.12, smallvec 1.16.6

* Wed Nov 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.25.4-0
- Version bump to 0.25.4
- Added: Tile Tabs in a cluster window (#436); vendor save-config scripts, pager instruction, Huawei OLT provisioning, ask ... default, ${CWD} and private log paths
- Fixed: cluster dialog size, hidden protocol fields kept on edit, smart folder delete asks first, Scripts dialog Run state, hidden answers stay hidden
- Changed: Scripts dialog redesigned as a two-pane layout; bundled examples refreshed with a backup; script API break for ScriptHost implementors
- Dependencies: bytes 1.12.2, zip 9.7.0

* Tue Nov 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.25.3-0
- Version bump to 0.25.3
- Added: Broadcast toggle in a cluster window (#436), Duplicate Tab in the tab menu (#437)
- Added: closing a cluster window with two or more sessions asks first
- Fixed: closing the import dialog from the result page imports what it lists
- Fixed: Favorites and search-result context menus, command palette tags and groups
- Fixed: shortcut recorder, keyboard passthrough, terminal Ctrl+G / Ctrl+T
- Changed: connection dialog has Cancel and confirms unsaved edits
- Dependencies: clap 4.6.8, uuid 1.29.3, zeroize 1.9.2 and clap helpers; RUSTSEC-2026-0543 (chrono) accepted until 0.26
* Tue Nov 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.25.2-0
- Version bump to 0.25.2
- Fixed: quitting while an SSH tunnel is starting no longer leaves ssh -N running
- Changed: the existing-key list of the key setup dialog loads off the GTK thread
- Dependencies: zip 9.6.1, nix 0.32, rand 0.10.4, filetime 0.2.30, notify-types 2.3.1

* Sun Nov 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.25.1-0
- Version bump to 0.25.1
- Added: closing a split tab asks to remove the split or close its sessions
- Added: per-panel Broadcast check box in a split (PR #432, roms2000)
- Added: R/Q/Enter twice on an ended session (PR #431, roms2000)
- Added: Reconnect in the context menu of an ended terminal
- Added: Network Scan (PR #427), cluster in its own window (PR #428, roms2000)
- Added: Remove Split in the palette (PR #426), Enter opens a search result (PR #425)
- Fixed: the Session disconnected banner stays in a split pane
- Fixed: SSH sessions dropped by a keepalive timeout reconnect on their own
- Fixed: command palette entries that name a window action run again
- Fixed: a dragged sidebar item drops where the line shows (PR #424, roms2000)
- Fixed: closing a disconnected session stops its auto-reconnect probe
- Fixed: closing a split guest session closes it; sidebar split actions act again
- Changed: Close Tab… on a split tab; Move to Own Tab, Show Session, Disconnect
- Documentation: closing a split tab in the User Guide
- Dependencies: glib, gio, cairo-rs, pango-sys, gdk-pixbuf 0.22.11, bumpalo 3.20.4

* Sat Nov 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.25.0-0
- Version bump to 0.25.0
- Added: Split with Other Tabs (#423), Monitors for an external RDP window
- Added: rustconn-cli import reads PuTTY and mRemoteNG files
- Added: saved searches and a Trash row in the sidebar
- Added: New Subgroup, Duplicate and Move to Group for folders; Create Another
- Added: Delete Permanently in the Trash; search in every group picker
- Fixed: a jump host or key path with a shell metacharacter could run a command
- Fixed: Passbolt passphrase no longer visible in the process list
- Fixed: CLI downloads checked against the vendor SHA256, HTTPS only
- Fixed: sync exports owner-only and crash-safe; PTY descriptors no longer leak
- Fixed: -f putty reads a regedit UTF-16 export
- Fixed: the tray click raises the window on Wayland (KDE)
- Fixed: rustconn-cli changes are no longer overwritten by an open window
- Fixed: WinRM/Telnet status in the sidebar; Clear Session Data asks first
- Fixed: rustconn-cli run-script reads a per-connection .kdbx (#411)
- Changed: a deleted item stays in the Trash until Empty Trash
- Changed: oo7 0.7, zbus 6; rustconn-cli --config has no -c short form
- Removed: unused credential-resolver methods, interner, cache, drag_drop
- Dependencies: resvg 0.50, oo7 0.7.1, ashpd 0.14, zbus 6.3.0, rustls-webpki 0.103.17

* Thu Nov 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.11-0
- Version bump to 0.24.11
- Added: fallback jump hosts (PR #420, Konstantinos Patronas)
- Added: Duplicate as Range (PR #420, Konstantinos Patronas)
- Added: Run Local Script on many SSH/WinRM hosts (PR #420,
  Konstantinos Patronas)
- Added: WinRM connections via evil-winrm (PR #420, Konstantinos Patronas)
- Added: Web connections through a SOCKS5 proxy (PR #420,
  Konstantinos Patronas)
- Fixed: Routing changed warning sees a re-pointed saved Jump Host
  (PR #420, Konstantinos Patronas)
- Fixed: tunnelled and proxied browsers no longer leave profiles behind
- Fixed: a split tab is named after the focused pane (#421)
- Fixed: a tunnel's jump host password no longer reaches farther hops
- Fixed: SFTP via mc signs in with the saved password; owner-only wrapper
- Fixed: macOS: Homebrew mc found when started from the Dock (#422)
- Fixed: Flatpak: home path with a space; host evil-winrm via rbenv/rvm
- Fixed: slow Match exec in ~/.ssh/config no longer stalls a connect
- Fixed: Ctrl+W, Ctrl+, and F10 in dialogs and detached windows
- Fixed: screen-reader names, menu focus ring, split-pane contrast
- Fixed: Ukrainian uses one form for "script"
- Changed: update every syncing device before using WinRM or SOCKS5
- Changed: F1 opens the user guide; user bindings win over defaults
- Changed: shorter AppStream summary and descriptions
- Changed: GPL-3.0 section 7 terms in NOTICE; copyright names Ukraine
- Changed: Flatpak FreeRDP 3.33.0→3.33.1
- Documentation: Code of Conduct, TRADEMARKS.md, AI and translation policy
- Dependencies: libz-sys, openh264, rpassword, rustls-pki-types, zip
* Mon Nov 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.10-0
- Version bump to 0.24.10
- Fixed: macOS menu-bar icon follows the menu bar style; grey Dock tile
- Fixed: Settings no longer widens and clips after client detection
- Fixed: a dead CLI wrapper is reported as not found
- Changed: Compact interface off by default on macOS
- Dependencies: arc-swap, itoa, notify-types, syn
- Flatpak: picocom source moved to GitLab
* Mon Nov 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.9-0
- Version bump to 0.24.9
- Added: Azerbaijani translation (PR #414, Naim Shafiev)
- Fixed: CodeQL scan runs again (Rust build mode none)
- Changed: Bitwarden's kept-running CLI stops on screen lock and suspend
- Dependencies: resvg 0.49, crypto-bigint, notify, uuid, zip
* Sun Nov 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.8-0
- Version bump to 0.24.8
- Added: Dynamic Folder protocol_config for the full connection (#410)
- Added: KeePass database per connection or group (#411)
- Fixed: embedded RDP on macOS maps Apple keycodes to scancodes (#412)
- Fixed: tray shows the real open-session count
- Changed: code scanning moved to an in-repo CodeQL configuration
- Dependencies: 13 semver-compatible crate updates (zip 9.4.2, uuid 1.29.1)
* Fri Nov 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.7-0
- Version bump to 0.24.7
- Added: kubeconfig context picker in the Kubernetes editor
- Added: local crash log for Rust panics with an Open Log banner
- Added: snippets in the Command Palette (! prefix, #315) and Save
  Selection as Snippet
- Fixed: Save N Files RDP download no longer hangs without CLIPRDR (#390)
- Fixed: embedded RDP locks the remote file clipboard during a copy (#390)
- Fixed: KRDP rejecting the external client points at the embedded one (#409)
- Changed: imported credentials are stored in the background
- Changed: Passbolt vault and export folder open through the portal
- Known issue: embedded RDP share names (first letter only, non-ASCII
  refused; IronRDP, #407)
- Dependencies: zip 9.3.0→9.4.0; dropped open, is-docker, is-wsl
* Thu Nov 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.6-0
- Version bump to 0.24.6
- Added: SSH keys RustConn adds to the agent expire after 12 hours and are
  removed on exit, screen lock and suspend
- Added: Unlock SSH Key dialog for encrypted keys, once per session
- Added: Vietnamese translation (PR #408, contributed by dinhkarate)
- Fixed: embedded RDP survives a refused shared folder (#407)
- Fixed: embedded RDP resize on Linux servers (xrdp)
- Fixed: terminal connection status after connects and reconnects
- Fixed: a wedged ssh-agent no longer freezes RustConn or rustconn-cli
- Fixed: toasts and banners show &, < and > as typed
- Fixed: Georgian and Uzbek in the language selector
- Security: background ssh no longer accepts unknown host keys on its own
- Changed: SSH key passphrases are no longer stored in a secret backend
- Dependencies: lzma-rust2 0.23.0→0.24.0, svgtypes 0.16.1→0.16.2,
  toml 1.1.8→1.2.0, toml_edit 0.25.17→0.25.18, toml_writer 1.1.3→1.2.0,
  winnow 1.0.4→1.0.5, zip 9.2.2→9.3.0; Flatpak FreeRDP 3.32.2→3.33.0

* Mon Nov 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.5-0
- Version bump to 0.24.5
- Added: optional persistent Bitwarden CLI (bw serve) behind a "Keep the CLI
  running (faster)" switch, with automatic per-call fallback
- Added: remote monitoring supports MikroTik RouterOS
- Added: per-connection RDP Server OS choice; Linux hides the Windows-only
  toolbar menus (#366)
- Fixed: Bitwarden locked banner clears after unlocking through a connection
- Fixed: imported passwords go to the selected password backend
- Fixed: remote monitoring on OpenWrt/BusyBox hosts (#405, #406)
- Dependencies: aes 0.9.3→0.9.4, cc 1.10.0→1.11.0, crc32fast 1.5.3→1.5.4,
  ctutils 0.4.7→0.4.8, openssl 0.10.81→0.10.82, openssl-sys 0.9.117→0.9.118,
  unicode-script 0.5.8→0.5.9, zip 9.2.0→9.2.2

* Sun Nov 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.4-0
- Version bump to 0.24.4
- Fixed: embedded RDP to GNOME Remote Desktop (and over an SSH bridge) no
  longer stalls on connect; the fallback is pinned to TLS-only (#392, #381)
- Fixed: AppImage release build failed on a missing .DirIcon; the icon is now
  copied into the AppDir root explicitly
- Fixed: embedded RDP showed evenly spaced horizontal stripes; damage regions
  are now sized inclusively (#389)
- Security: CodeQL cleartext-logging alerts triaged as false positives — no
  secret is logged; a canary test and note pin the invariant

* Sun Nov 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.3-0
- Version bump to 0.24.3
- Added: embedded Remote Desktop Connection features (PR #402 by @pony-svg) —
  graphics pipeline with AVC444, microphone, auto-reconnection, broker
  redirection, keyboard hook, wider .rdp import/export
- Added: RDP microphone, smart card and connection broker settings
- Added: six rustconn-cli usability improvements (group feedback, explicit
  --format, --password-stdin, --from-file, aws_ssm validation)
- Added: OSC 133 shell integration (prompt navigation, failed-command marker)
- Fixed: RDP/VNC IPv6 timeout (RFC 8305 Happy Eyeballs); untrusted .rdp
  device-redirection confirmation; RDP sound without a shared folder; text on
  fractional scaling; scroll panic; OSC 133 prompt-mark offset
- Changed: Quality mode no longer offers a lossy codec
- Dependencies: IronRDP October 2026 per-crate releases; js-sys, log,
  wasm-bindgen, yuv, zip refreshed

* Fri Oct 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.2-0
- Version bump to 0.24.2
- Added: RDP clipboard direction control; the "Clipboard Sharing" switch is
  now a four-way selector (Off, Remote to local, Local to remote, Both),
  replacing the hand-written /clipboard:direction-to: custom argument
- Added: QUIC (quicssh) preset on the SSH ProxyCommand row; SSH over QUIC
  with connection migration and UDP NAT traversal
- Added: opt-in auto-hide the sidebar on connect (issue #401); a new switch
  in Settings → Interface collapses the sidebar when a session opens
- Added: MobaXterm import/export round-trips more session types (Serial,
  MOSH, Web), maps Rsh/Rlogin and FTP, and warns on unsupported types
- Fixed: an imported MobaXterm SFTP session no longer round-trips back out as
  SSH; type 7 now imports as SFTP while type 0 stays SSH
- Documentation: user guide, README and CLI reference cover the new features;
  all 17 translation catalogues completed
- Dependencies: ctutils 0.4.6→0.4.7, libbz2-rs-sys 0.2.5→0.2.6,
  utf8_iter 1.0.4→1.1.0, zcheapstr 1.1.0→1.2.0, utf_types added 1.0.0
  (transitive; advisories clean)

* Wed Oct 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.1-0
- Version bump to 0.24.1
- Added: an on/off switch for multi-line paste confirmation on the Terminal
  tab of Settings (issue #399); the confirm_multiline_paste pastejacking guard
  was configurable only by hand-editing the config file
- Fixed: the AppImage now uses its bundled translations, so Settings →
  Interface → Language takes effect (issue #400); locale lookup resolves the
  AppImage's own $APPDIR locale directory, and the OBS AppImage recipe now
  bundles the catalogues
- Dependencies: aws-lc-rs 1.18.2→1.19.0, aws-lc-sys 0.46.0→0.47.0,
  libz-sys 1.1.30→1.1.31 (transitive; advisories clean)

* Wed Oct 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.24.0-0
- Version bump to 0.24.0 (performance release)
- Added: "Set Up Key Authentication…" - generate or use an existing SSH
  key, install and verify it on the server, and switch a connection to
  key auth, from the sidebar menu and the connection editor
- Added: embedded WebKitGTK browser in the snap, the default like the
  Flatpak (issue #244); unsandboxed under strict confinement, see SNAP.md
- Added: "Open Browser via Tunnel" for Tailscale SSH connections (issue #397)
- Fixed: the current prompt line is no longer held back on prompts using
  glyphs such as the arrow prompt and box-drawing/Nerd Font characters
- Fixed: the CPU/RAM monitoring bar no longer stays washed out after
  Reconnect (issue #398)
- Fixed: embedded RDP hands a session that stalls after TLS to the external
  client, so GNOME Remote Desktop connects (issue #392)
- Fixed: F11 in a popped-out session window gives a true, chrome-free full
  screen (issue #388)
- Fixed: a mouse selection is no longer dropped while being dragged when the
  remote redraws on a timer (contributed by Christian Petri, @Cyb0rk)
- Fixed: browser SOCKS and jump-host tunnels bind to loopback only, whatever
  GatewayPorts says (security)
- Changed: performance work (W0/W1) - vault and SSH-connect no longer block
  the GTK main thread; ssh-agent listing, ssh -G and secret global variables
  no longer spawn or block on the main thread
- Dependencies: Snap base core24 -> core26, GNOME platform gnome-46-2404 ->
  gnome-core26 (issue #174); crypto-bigint 0.7.6 (yanked) -> 0.7.10 and a
  batch of semver-compatible cargo updates

* Fri Oct 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.21-0
- Version bump to 0.23.21
- Fixed: embedded RDP "Save N Files" no longer times out without saving
  when the folder dialog is a portal window (Flatpak, Snap) (issue #390)
- Fixed: Bitwarden item contents are passed to bw via stdin instead of
  command-line arguments, closing a local /proc/<pid>/cmdline leak
- Fixed: no more UI freeze after the startup Bitwarden unlock and after
  every Settings save (issue #353)
- Fixed: Bitwarden "Search from vault root" makes one bw call fewer per
  lookup, and Settings no longer unlocks an already-unlocked vault again
  (issue #353)
- Fixed: repeated credential fetches (Copy Username/Password, Load
  password from vault) are now served from a session cache (issue #353)
- Fixed: Serial Auto-Detect finds macOS ports and ranks USB adapters first
- Fixed: Remmina import keeps leading and trailing spaces in passwords
- Fixed: Group Sync no longer exports a local SSH key file path
- Fixed: the SSH key passphrase is no longer passed to ssh-add in the
  environment, and a wrong passphrase no longer freezes RustConn
- Changed: bw sync runs at most every 10 minutes while a Bitwarden
  session is held (issue #353)
- Dependencies: ctutils 0.4.3 -> 0.4.5 (RUSTSEC-2026-0385); cc,
  crypto-bigint, smallvec, uuid (semver-compatible); Flatpak OpenH264
  2.6.0 -> 2.7.0

* Fri Oct 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.20-0
- Version bump to 0.23.20
- Added session scripting with .rsc scripts (PR #387, contributed by Naim Shafiev): send keys, wait for and capture output, ask the user, run local commands and manage sessions; Tools > Scripts manager; auto-run scripts on connections and groups with group inheritance
- Added script safety: values substituted into "run" are checked for shell metacharacters, hidden answers never reach a command line, and "run" is killed at its timeout (60 s by default) and runs without session tokens
- Added use of the vault's user name and domain with its password for every backend and protocol; "Load credentials from vault" fills all three
- Fixed Bitwarden "Search from vault root" missing entries titled differently from the connection; it now matches by URL host and full host name and refuses ambiguous matches (issue #353)
- Fixed Bitwarden item notes becoming the RDP domain, and saving to Bitwarden leaving the password in unwiped buffers
- Updated tokio 1.54.0 to 1.54.1 (RUSTSEC-2026-0384) and semver-compatible icu, memmap2, open, system-deps, tinystr, yoke and zerovec releases; cargo-sources.json regenerated

* Wed Oct 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.19-0
- Version bump to 0.23.19
- Added About > Credits listing code contributors and every translator; the translator list is a fixed, language-independent set so no one is shown twice and the running locale's translator is not the only one visible
- Fixed sidebar sort modes not re-applying when switched: "Sort alphabetically" after "Sort by recent", a drag-drop reorder, or a move-to-folder silently did nothing because the is_sorted guard was not cleared; closed across every reorder/reparent path via a shared mark_unsorted() helper
- Fixed Homebrew formula printing post-install command lines during "brew info --json=v2", which produced invalid JSON and broke consumers such as Brew Browser (issue #386)
- Updated ppmd-rust 1.5.1 to 1.5.2 (transitive); cargo-sources.json regenerated; no security advisories affected

* Wed Oct 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.18-0
- Version bump to 0.23.18
- Added RDP Color Depth "Negotiate (server default)" option, which stops RustConn from always sending /bpp: to FreeRDP; some servers only accept a connection when the colour depth is left unset (issue #381)
- Fixed SSH jump-host passwords travelling in the process environment: they are now passed to the SSH_ASKPASS helper through an owner-only file, never /proc/<pid>/environ
- Fixed custom RDP, VNC, Telnet, Serial and Zero Trust arguments being split on every space; quoted arguments and values with spaces now survive
- Fixed Asbru-CM import keeping passwords as a plain String, and Asbru export writing a dead entry for a protocol it cannot read back
- Improved performance: tag filtering no longer allocates a String per tag, CSV export deduplicates its field mapper and indexes group lookups, and the command-line secret commands share one async runtime
- Added guard tests that the Debug output of five password-bearing types does not leak the plaintext
- Documentation: corrected the command-line reference for connection delete in non-interactive mode, and documented five accepted unmaintained transitive advisories in deny.toml

* Tue Oct 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.17-0
- Version bump to 0.23.17
- Fixed "Search from vault root" for Bitwarden, 1Password, Passbolt and pass: connect and the connection editor's load and test buttons now pass the connection's name and host, so an entry titled by either is found (issue #353)
- Fixed root search letting a vault write (save or delete) touch an entry RustConn did not create; root search now widens reads only (issue #353)
- Fixed the KeePass connection editor's Load password from vault and Test credential resolution buttons skipping root search (issue #353)
- Fixed group password loads and inherited credentials ignoring root search; they now match an entry titled by the group's name (issue #353)
- Fixed rustconn-cli secret get/set/delete using different vault keys from the GUI; the keys older releases wrote are still read and deleted
- Fixed Bitwarden unlocking twice when a connect starts during the startup unlock; the startup unlock is bounded to 30 s (issue #353)
- Updated tokio 1.54.0, rustls-webpki, crc32fast, typed-path (compatible bumps)
* Mon Oct 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.16-0
- Version bump to 0.23.16
- Fixed embedded RDP to a Linux server that offers only Standard RDP Security dying silently: the STANDARD_RDP_SECURITY downselect from ironrdp-connector 0.10 is now classified as SecurityUnsupported and handed to the external FreeRDP client (issue #366)
- Fixed a wrong password to an NLA-only RDP server reporting a raw "exit status: 161": it now reports that the server requires NLA and the credentials are likely wrong (issue #366)
- Removed 59 stale numbered editor-backup files (*.bakNN) still tracked after the 0.23.15 cleanup; the .gitignore pattern is widened to *.bak*
- Updated cc, find-msvc-tools, inout, ppmd-rust, zip (compatible bumps); Flatpak/Flathub FreeRDP 3.32.1 to 3.32.2 (upstream security and bugfix release)
* Sat Oct 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.15-0
- Version bump to 0.23.15
- Fixed the mouse pointer vanishing on the "Session disconnected" screen after a remote RDP box reboots: the embedded RDP viewer now forces the default arrow on disconnect regardless of the cursor state the session ended in (issue #383)
- Fixed the same invisible-pointer symptom on the embedded VNC reconnect banner, restored centrally in the state-change handler
- Changed by removing stale editor backup files (*.bak) from the source tree
- Updated inout 0.2.3 to 0.2.4 (clears a yanked-version warning), zip, openh264, lzma-rust2, zstd and several compatible dependencies

* Thu Oct 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.14-0
- Version bump to 0.23.14
- Fixed password login on servers that offer both keyboard-interactive and password: the SSH_ASKPASS helper no longer deletes the secret file after its first read, so the per-method second prompt still finds the password (issue #382)
- Changed development toolchain pinned to Rust 1.99.0 (was 1.97.1); MSRV unchanged at 1.95; fixed two newly-stabilised clippy lints surfaced by the bump
- Updated inout 0.2.2 to 0.2.3

* Wed Oct 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.13-0
- Version bump to 0.23.13
- Added expand and collapse sidebar groups with the arrow keys, RTL-aware (issue #380)
- Added optional drag-to-resize for the sidebar: one Sidebar width value (180-500, default 320) that both Settings and the opt-in drag rewrite, the handle hidden when the option is off (issue #3)
- Fixed Bitwarden root-search to find an entry titled by the leaf of a slash-separated connection name (issue #353)
- Updated rustls, sha2, tokio, zip and several compatible dependencies

* Tue Oct 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.12-0
- Version bump to 0.23.12
- Added adjustable Sidebar row spacing and text size, independent of Compact interface (issue #379)
- Changed Quick Connect to use idiomatic Adwaita rows
- Fixed Quick Connect keyboard flow: the Host field is focused on open and Enter connects from any field
- Fixed split-pane colour 1 (green) and 5 (pink) to match across the panel border, tab stripe and sidebar marker
- Fixed the sidebar connecting-status icon to a single, correct colour
- Fixed the Monitoring activity-timer spins to grey out when the mode does not use them
- Fixed three user actions that failed silently (saving a tunnel, deleting a snippet, toggling hardware video acceleration) to report the failure
- Updated zip 8.6.0->9.0.2 plus semver-compatible aws-lc-rs, aws-lc-sys, libz-sys and syn bumps

* Mon Oct 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.11-0
- Version bump to 0.23.11
- Fixed opening a Local Shell as the second pane of a fresh RDP split crashing, by deferring the host-tab restore and focus grab to the next idle so GTK finishes reparenting the new VTE before focus is touched
- Documented running ChromaTerm and other output filters from a sandboxed build via flatpak-spawn --host (issue #343)
- Clarified the snap's external FreeRDP client and added a core26 migration checklist (issue #342)
- Updated cc 1.7.0->1.8.0, serde_json 1.0.152->1.0.154, syn 3.0.7->3.0.8, unicode-ident 1.0.26->1.0.27, zopfli 0.8.3->0.8.4
* Sun Oct 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.10-0
- Version bump to 0.23.10
- Added "Move to New Window" for a split-view pane, as a corner button and a context-menu item (Shift+F10)
- Fixed the split-pane controls sitting on top of the RDP/VNC session toolbar by moving them to the vertical centre of the pane's right edge
- Fixed snippet variable prompts to list fields in template order via one canonical extractor
- Fixed the split-pane reveal arrow to meet the HIG 44x44 touch-target minimum
- Fixed a session recording that fails to start to show an error toast instead of only logging
- Fixed embedded RDP/VNC status to carry a shape (glyph), not colour alone, for accessibility
- Changed the reveal handles to rest a little more transparently and clarified the two floating-control settings
* Sun Oct 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.9-0
- Version bump to 0.23.9
- Fixed RDP connecting to KRdp / NLA-less Linux hosts by handing the session once to external FreeRDP pinned to TLS (/sec:tls), matching Remmina (issue #366)
- Fixed an RDP tab hanging on "Starting RDP..." / "running in external window" after the external client closes (issue #366)
- Fixed the embedded Wayland FreeRDP fallback not honouring the security layer and NLA switches
- Fixed the deprecated wlfreerdp client being tried before XWayland despite SIGSEGVing against KDE KRdp (issue #366)
- Updated serde_json 1.0.151->1.0.152, proptest 1.11.0->1.12.0, bit-set 0.8.0->0.11.1, bit-vec 0.8.0->0.10.1, rand_xorshift 0.4.0->0.5.0
* Sat Oct 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.8-0
- Version bump to 0.23.8
- Fixed recording, tunnel and SSH-key failures being swallowed; now surfaced in a dialog or status page
- Fixed the "Enable Cloud Sync?" confirmation lacking a default response, and the new-theme prompt silent no-op
- Fixed the cramped Theme Editor width and added type-to-search to the on-startup connection picker
- Changed Terminal/Interface settings rows to native AdwSpinRow/AdwComboRow and password fields to revealable native rows
- Changed embedded RDP/VNC status screens to follow the light/dark theme
- Changed split-view pane actions to add a keyboard and hidden-header route (Shift+F10 / Menu) per the GNOME HIG
- Changed window minimum height to the HIG 360x294 phone-portrait floor
- Updated cc 1.6.0->1.7.0, smallvec 1.16.2->1.16.3, syn 3.0.6->3.0.7, uuid 1.27.0->1.28.0

* Sat Oct 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.7-0
- Version bump to 0.23.7
- Added a setting to hide the split-pane hover controls (#374)
- Fixed sidebar per-session controls being hidden when a connection has several live sessions (#374)
- Fixed sidebar Close now offered for any connected session; only Delete stays red (#374)
- Fixed a re-split after closing a split's owner tab leaving a dead, actionless pane
- Changed sidebar action toolbars to match GNOME Files; multi-select moved to the bottom toolbar (#374)
- Changed split-pane close/detach controls to follow the GNOME HIG instead of a hover-only reveal (#374)
- Updated tokio-util 0.7.19->0.7.20, toml 1.1.7->1.1.8, toml_edit 0.25.16->0.25.17, toml_parser 1.1.4->1.1.5, zstd-sys 2.1.0->2.1.1

* Fri Oct 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.6-0
- Version bump to 0.23.6
- Added OSC 52 remote-clipboard support, opt-in (PR #372)
- Added Save Output for terminal tabs; split tabs save the focused pane (#371)
- Fixed RDP Performance Mode now reaching the external FreeRDP client (#370)
- Fixed API docs linking to renamed or removed items; cargo doc gated in CI
- Updated dirs 6.0->7.0, tray-icon 0.25.1->0.26.1, muda 0.20.0->0.21.2

* Thu Oct 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.5-0
- Version bump to 0.23.5
- Fixed: default ~/.ssh/config import now actually imports under Flatpak - the importer probes both the sandbox $HOME/.ssh and the real host ~/.ssh (via a new flatpak::host_home_dir helper), so the automatic SSH Config source no longer reports success while importing nothing (#368)
- Fixed: import no longer claims success when it found nothing - an empty import now says "Nothing was imported" instead of "Successfully imported 0 connection(s)" (#368)
- Fixed: header bar height now matches other GNOME apps - the icon-only header button floor drops from 44px to libadwaita's native 34px, so the header is no longer taller than native on a pointer session (#369)
- Fixed: the Shell button stays as an icon on a narrow window instead of disappearing, shrinking to icon-only rather than being dropped (#369)
- Fixed: auto-compact no longer trips on a normal-height window - the height trigger is lowered from 800px to 600px (#369)
- Changed: compact-interface settings polish - the auto-compact toggle is greyed out while manual compact is on, and compact header/sidebar tap targets stay touch-safe under auto-compact
- Dependencies: updated serde_spanned, the toml parser family and the zerocopy pair (semver-compatible patch bumps); picky-krb held at 0.12.4 (0.12.5 breaks the pinned sspi 0.21.3)

* Thu Oct 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.4-0
- Version bump to 0.23.4
- Added: a connection can request an Admin/console RDP session (/admin) - a per-connection switch in the RDP editor that connects to the server's console session (no RDS CAL), avoiding the licence exchange that fails embedded IronRDP; external FreeRDP only for now (#366)
- Added: a pinned tab stays pinned across a restart - the session-restore snapshot now carries the tab's pin and reapplies it when the tab reopens (needs "Restore sessions on startup" enabled) (#367)
- Fixed: vault root-search now matches a connection's name and host, not only its UUID, so KeePass/Bitwarden entries titled by hostname or display name are found (#353)
- Dependencies: updated async-recursion, cc, font-types, mio, objc2, powerfmt, tokio and uuid (semver-compatible); picky-krb held at 0.12.4 (0.12.5 breaks the pinned sspi 0.21.3)

* Wed Oct 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.3-0
- Version bump to 0.23.3
- Fixed: compact mode now actually shrinks the header bar on Linux - the 44 px tap-target floor moved from a Rust set_size_request to a CSS class, and a deliberate compact lowers it to 28 px (auto-compact keeps the 44 px target)
- Fixed: compact-mode density made consistent for the Welcome rows, the sidebar bulk-actions bar and the banner note
- Fixed: external FreeRDP no longer exits 255 after an embedded-client hand-off - the version probe timeout is raised to 5 s and a failed probe is no longer cached as unknown for the whole process
- Fixed: the empty strip below the sidebar's bottom toolbar in compact mode is collapsed
- Changed: the informational macOS Homebrew CI build is fixed and false-positive CI annotations are silenced (all non-gating)

* Tue Oct 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.2-0
- Version bump to 0.23.2
- Fixed: the high-contrast tab-bar divider is neutralised on GTK < 4.22 too - the override now out-specifies libadwaita with a window tabbar .box selector instead of a prefers-contrast media query that old GTK rejected
- Changed: compact mode density overhaul - header bars, toolbar buttons, tabs, sidebar rows, search entry, popovers and the monitoring bar all shrink, and the sidebar title is hidden
- Changed: on macOS, dialog action buttons (Save, Test, Create, Rename, Move, Connect, Export, Import, Apply) move to the right side, away from the left-side window-close button
- Dependencies: feature ladder raised (adw-1-10, gtk-4-24); Flatpak runtime GNOME 50 -> 51, bundled VTE 0.80.5 -> 0.84.1; Snap migrated to core26 (libadwaita 1.8); CI runners pinned to ubuntu-26.04; want 0.3.1 -> 0.3.2 (picky-krb held at 0.12.4: 0.12.5 breaks pinned sspi)

* Tue Oct 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.1-0
- Version bump to 0.23.1
- Added: a Local Shell tab can be named with Rename Tab...; the label is kept across Session Restore and workspace save (issue #365)
- Added: a tab's group now survives Session Restore (connections from a saved workspace and SPICE with a pre-connect port check still restore ungrouped)
- Added: opt-in directional tab-close items (Close to the Left/Right) behind a Settings switch, off by default
- Changed: the tab context menu is lighter - the Copy block moved to the sidebar menu, and Monitor is now a submenu of radio modes
- Changed: the tab bar's divider is painted in the window background tone so the bar reads as part of the window
- Changed: New Connection, New Group, the Tools managers and Import/Export are back in the sidebar menu (beside the list they act on), not only in the main menu
- Dependencies: spki 0.8.0 -> 0.8.1, zerocopy 0.8.59 -> 0.8.60 (picky-krb held at 0.12.4: 0.12.5 breaks pinned sspi)

* Mon Oct 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.23.0-0
- Version bump to 0.23.0
- Added: GNOME HIG sidebar/header redesign - two real panels each with its own headerbar, a hamburger menu grouping every list action, an optional hierarchy-path subtitle, and a Filter menu replacing the protocol pills
- Added: read-only mode and search-from-root for every secret backend - Bitwarden, 1Password, Passbolt, pass and KeePass/kdbx (issue #353)
- Added: on-demand Cisco OpenH264 download for H.264 RDP graphics, opt-in and consent-gated, effective on the next connection with no restart (issue #262)
- Added: per-connection command macros and regex cluster auto-membership
- Changed: CI/release hardening - cargo-nextest, feature-powerset and semver-checks jobs, a SHA256SUMS manifest and an embedded dependency SBOM
- Fixed: the YubiKey touch cue now fires on KeePass reads (connect, password load, root-search), not only writes (issue #350)
- Fixed: the RDP frame-statistics counter is fed from the real paint path, and a toast reports when H.264 falls back to the software path (issue #262)
- Fixed: the Welcome tab closes on the first real tab, not only the second
- Fixed: group sync matches connections and subgroups by stable id, so a rename or move is an update rather than delete+recreate (issue #263)
- Fixed: a deleted jump host is detected and warned about instead of silently going direct
- Fixed: import/export round-trip fixes (native, Ásbrú, .rdp); the RDP Multipath TCP toggle reaches the client; CLI can set Kerberos NLA (issue #351)
- Fixed: the stored password now reaches keyboard-interactive logins such as ESXi, not only OpenSSH's own password prompt, while still never answering a passphrase, OTP, sudo or password-change prompt (issue #364)
- Fixed: the config forward-compat marker now covers every config file, and a startup crash when protocol filters were restored
- Dependencies: updated async-recursion, cc, font-types, mio, objc2, powerfmt, tokio and uuid to their latest compatible versions

* Sat Oct 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.15-0
- Version bump to 0.22.15
- Added: a Copy submenu for connections that lists only what a connection has: host, port, address, username, password (cleared after 30 s), SSH command and custom properties (issue #357)
- Added: Edit Connection and Copy in a session tab's context menu (issue #357)
- Added: a Zero Trust session whose cloud sign-in expired offers Log In to AWS, Google Cloud, Azure, OCI, Cloudflare, Teleport, Boundary or Hoop.dev and reconnects after a successful login
- Added: keyboard passthrough hands Alt+Tab, Super and similar desktop shortcuts to an embedded RDP or VNC session; Super+Esc gives them back (issue #356)
- Changed: fullscreen hides the tab bar together with the header bar; both slide in at the top edge (issue #354)
- Changed: Copy Username and Copy Password moved into the Copy submenu (issue #357)
- Fixed: smart-folder Edit, Wake On LAN, Check if Online and Delete act on the right-clicked connection instead of the previous selection
- Fixed: the Fullscreen checkmark follows the window, and the revealed fullscreen header has an opaque background (issue #354)
- Fixed: keyboard passthrough no longer lets the tab bar take Ctrl+Tab, Ctrl+Page Up/Down and Alt+digit (issue #356)
- Fixed: the terminal scrollbar can be dragged again in a split pane (issue #358)
- Fixed: a duplicate of a favorite is not a favorite, and a duplicate of a dynamic-folder entry survives the folder's refresh
- Dependencies: libc 0.2.189 -> 0.2.190; picky-krb held at 0.12.4 (0.12.5 breaks pinned sspi)

* Fri Oct 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.14-0
- Version bump to 0.22.14
- Added: in fullscreen the header bar comes back over the session when the pointer touches the top edge of the screen, or with F10 (issue #354)
- Fixed: split-view panes can now be dragged to another panel or tab by their connection-name header, which shows a grab cursor and the full connection name (issue #355)
- Changed: fullscreen hides the header bar for every session, not only embedded RDP/VNC; attention banners such as group broadcast and the hardware-key touch request stay visible (issue #354)
- Changed: split-view panes show their connection-name header by default on new installations; an existing configuration keeps its stored value (issue #355)
- Dependencies: Flatpak fast_float 8.2.10 -> 8.3.0; picky-krb held at 0.12.4 (0.12.5 breaks pinned sspi)

* Fri Oct 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.13-0
- Version bump to 0.22.13
- Added: the RDP connection editor gains a KDC Address row for Kerberos sign-in; an empty row falls back to the realm's DNS name (issue #351)
- Fixed: Group Sync no longer loses a connection's per-connection monitoring override on a Master/Import sync (issue #352)
- Fixed: a connection's monitoring setting can follow the global switch again (Use global setting / Enabled / Disabled); Settings and CLI gain a reset for connections pinned on by older versions (issue #352)
- Fixed: RDP sign-in failures now say what went wrong (no KDC, KDC unreachable, clock skew, unknown server, disabled/locked account) instead of "Check username and password" (issue #351)
- Fixed: a corrected vault entry is used on the next attempt after a refused sign-in, instead of only after a restart (issue #351)
- Fixed: FreeRDP 2 is no longer launched, and an embedded FreeRDP session that ends at once is no longer shown as connected (issue #351)
- Fixed: terminal highlight rules stay on their text after scrolling, resizing or moving the window (issue #343)
- Fixed: a config file RustConn cannot read is backed up before defaults are used; a file written by a newer RustConn is backed up before an older one changes it
- Fixed: Group Sync no longer trashes and recreates every connection when the Import group's name differs from the Master's
- Fixed: saving a KeePass credential with a hardware key asks for far fewer touches, serializes concurrent writes, and shows what the key waits for (issue #350)
- Changed: Debian and OBS packages no longer recommend FreeRDP 2 (issue #351)
- Dependencies: refreshed the picky ASN.1 crates and three other transitive deps to their latest patch/minor releases (picky-krb held at 0.12.4; 0.12.5 breaks pinned sspi)

* Thu Oct 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.12-0
- Version bump to 0.22.12
- Added: RDP can now authenticate NLA with Kerberos instead of NTLM, an opt-in per-connection switch for the embedded client; required for AD "Protected Users" hosts that disable NTLM domain-wide (issue #351)
- Fixed: a SPICE connection's saved proxy URL and shared folders now reach remote-viewer; the launch mapping previously dropped both fields
- Security: CLI-tool downloads (kubectl, tsh, tailscale, boundary, hoop) now all pass through the same checksum policy instead of writing unverified binaries; the "all downloads verified" claim is corrected
- Security: saving a credential into a nested KeePass group no longer reports success when a parent group could not be created
- Security: restoring settings from a backup archive now writes each file atomically (temp file + fsync + rename, 0600) like every other config write
- Security: Asbru-CM export no longer writes unusable entries for SPICE, Serial and other unsupported protocols; it skips them with a warning
- Changed: the embedded RDP smartcard_enabled/microphone_enabled config fields are now documented as reserved/not-yet-implemented (no-op)
- Dependencies: yoke-derive 0.8.3 -> 0.8.4 (0.8.3 was yanked from crates.io)

* Wed Sep 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.11-0
- Version bump to 0.22.11
- Fixed: saving, renaming and deleting credentials in a KeePass database protected with a YubiKey Challenge-Response second factor now works; the write path and custom-path reads now pass the configured slot to keepassxc-cli as -y (follow-up to issue #350)
- Dependencies: FreeRDP (Flatpak) 3.32.0 -> 3.32.1, a security and regression release (fixes clipboard copy of larger content)

* Tue Sep 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.10-0
- Version bump to 0.22.10
- Added: KeePass databases protected with a YubiKey Challenge-Response second factor can now be unlocked, via a new optional "YubiKey slot" setting threaded through to keepassxc-cli (issue #350)
- Added: the terminal can now paste on right-click instead of showing the context menu, an opt-in setting that still routes through the safe multi-line paste guard (issue #349)
- Fixed: traced the embedded RDP artifacts in GFX/AVC420 mode to an upstream ironrdp-egfx bug (its AVC420 decoder ignores regionRects and copies partial updates from the frame origin); RustConn inherits it correctly and needs no local change, a fix has been submitted upstream (issue #262)

* Mon Sep 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.9-0
- Version bump to 0.22.9
- Added: a multi-line terminal paste shows a preview and asks for confirmation first, guarding against pastejacking; single-line pastes are unchanged and it can be turned off with the confirm_multiline_paste setting
- Added: the connection editor can detect a host's MAC address for Wake-on-LAN from the local ARP cache with a "Get MAC" button (Linux only, same LAN segment), warning when the address is a randomized private one
- Added: a connection whose route changed since it last connected warns before carrying stored credentials there, catching a silently re-pointed shared connection; the record is kept locally, out of the synced catalog
- Fixed: SSH settings inherited from further than the immediate parent are now shown in the group editor instead of looking empty (issue #345)
- Dependencies: vnc-rs 0.5.3 to 0.6.0, tokio-rustls 0.26.5 to 0.26.6

* Sun Sep 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.8-0
- Version bump to 0.22.8
- Fixed: pinning a connection as a favorite now persists so the Favorites group appears (issue #344)
- Added: favorite connections are reachable from the system tray via a Favorites submenu (issue #344)
- Changed: the favorite toggle is named "Add to Favorites" / "Remove from Favorites", a favorite shows a star at its real place, and the Favorites group has its own star icon (issue #344)

* Sun Sep 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.7-0
- Version bump to 0.22.7
- Added: the Snap bundles FreeRDP's X11 client (xfreerdp3) for external RDP, RemoteApp and legacy servers (issue #342)
- Fixed: terminal highlights are drawn on the text — cell size and origin come from VTE, wide characters and tab stops are counted as VTE counts them, and a text colour is drawn as an underline (issue #343)
- Fixed: a non-ASCII character in a highlight or terminal colour value no longer crashes RustConn (issue #343)
- Fixed: highlights follow a moved session, no longer stack on reconnect, reach open sessions when Settings are saved, and cover Zero Trust and Quick Connect sessions (issue #343)
- Fixed: the highlight rule editors flag an invalid pattern or colour, for screen readers too, and call the foreground colour an underline (issue #343)
- Fixed: a custom /smart-sizing argument no longer makes the external RDP client exit; smart sizing wins over dynamic resolution everywhere, and .rdp import and export keep both settings (issue #341)
- Fixed: the FreeRDP client reported as installed is the one launched, and rustconn-cli connect uses the same choice, the pinned client and the sizing switches (issues #340, #341)
- Fixed: embedded RDP "Save N Files" works against a real server, fetches one file at a time, times out, and no longer puts stale data on the local clipboard (issue #74)
- Security: "Save N Files" no longer creates a hidden file named by the server, and the embedded wlfreerdp launch filters custom /shell:, /proxy: and password arguments like the external launcher (issue #74)
- Documentation: Snap, install and user-guide corrections for the sandboxed builds, RD Gateway and highlighting (issues #341, #342, #343)
- Dependencies: FreeRDP (Flatpak) 3.32.0, a security release

* Fri Sep 25 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.6-0
- Version bump to 0.22.6
- Fixed: terminal highlight rules could not be coloured — both rule editors now have Text and Background colour fields; a foreground colour is drawn as a colour wash plus underline; the built-in ERROR/WARNING/CRITICAL/FATAL rules can be turned off (issue #343)
- Changed: the Snap now declares the network-status interface so the desktop portal network monitor works under strict confinement (issue #342)
- Documentation: corrected the FreeRDP/VNC fallback claims for the Snap and the SDL-first FreeRDP detection order (issues #342, #340)
- Dependencies: cc 1.5.1, hyper-util 0.1.21, wasm-bindgen 0.2.129, web-sys 0.3.106, zerocopy 0.8.59, smallvec 1.16.2 and related; both cargo-sources.json regenerated

* Thu Sep 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.5-0
- Version bump to 0.22.5
- Added: the external VNC viewer can now be chosen per connection (issue #340)
- Added: the external FreeRDP client can now be chosen per connection (issue #340)
- Added: dynamic resolution and smart sizing are now configurable for the external RDP client (issue #341)
- Fixed: a TLS failure on a legacy RDP server no longer suggests a certificate setting that is already on; it points at the RDP security layer instead (issue #339)
- Changed: the external RDP client-detection helper now prefers the SDL3 client over the deprecated wlfreerdp (issue #340)
- Dependencies: thiserror 2.0.21, zerocopy 0.8.58

* Wed Sep 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.4-0
- Version bump to 0.22.4
- Fixed: the Snap Store listing lost its Donations, Source code and Report-a-bug links after a release; the contact field held a bare e-mail, which the metadata spec treats as an invalid link entry, so the store dropped the whole links block on the metadata sync. The link fields are now lists and the contact e-mail carries a mailto: prefix
- Fixed: a saved password could be missed on the first connect right after startup, needlessly prompting, because the secret backend was not yet warm; the resolver now retries a transient backend read a few times with a short backoff before reporting a miss
- Fixed: a Web/SOCKS tunnel through a dead SSH host froze the window and mis-warned about a password; SSH tunnels now default to ConnectTimeout=8 and the proxy is raised on a background thread
- Fixed: a Web bookmark wrongly warned it would prompt for a password; expects_password_prompt now returns false for Web connections
- Fixed: jump-host connections to an unreachable host hung and were shown as connected; a jump-host session is now treated as connected only once its terminal shows an interactive shell prompt
- Fixed: external RDP surfaced a cryptic "Unexpected keyword" with no way to diagnose it (issue #339); the failure is now reported as a client/argument mismatch and the launch path logs its argument vector at debug level
- Improved: external VNC and SPICE viewers now log the exact command they launch, so a rejected option is diagnosable from a log
- Dependencies: updated the macOS tray crates tray-icon 0.24->0.25 and muda 0.19->0.20 (behind the tray-macos feature; not built in the Linux packages)
* Tue Sep 22 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.3-0
- Version bump to 0.22.3
- Fixed: the window could livelock at 100% CPU on a session emitting a very long line with no newline (issue #338); the transcript writer now scans only the new bytes for a newline, looks for a prompt only in the buffer tail, and flushes an un-terminated run as a partial record at a byte cap, so the per-chunk work is bounded and the transcript stays complete
- Fixed: KeePass password inheritance still prompted on hosts set to "inherit" (issue #327); the inherit resolver now uses the same prefix-free entry name as save and direct load, so all three agree on where the group password lives
* Sun Sep 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.2-0
- Version bump to 0.22.2
- Fixed: reconnecting a split-screen guest pane dropped it into a new tab (issue #328); the in-place reconnect now recognises a session living in a split pane and reuses the pane's own widget, so the session stays where it was with its scrollback intact
- Fixed: the Reconnect Session shortcut (default Ctrl+Shift+Y) could reset a live pane (issue #328); it now acts only on a disconnected session and is a silent no-op on a live pane
- Changed: group broadcast no longer shows a toast when enabled; the persistent banner alone announces the active state (GNOME HIG), disabling still toasts, and split-view broadcast is unchanged
- Improved: the "only reconnect a disconnected session" guard now lives in the one function every in-place reconnect passes through, so no path can reset a live terminal (issue #328); no user-visible change today
- Dependencies: gtk4/gdk4/gsk4 0.11.4->0.11.5, gio/glib 0.22.9->0.22.10, rand 0.10.2->0.10.3

* Sat Sep 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.1-0
- Version bump to 0.22.1
- Added: broadcast keystrokes to a group of tabs (issue #329); explicit per-session opt-in, mirrors typing to the other members, a non-member tab types only into itself, toggles with Ctrl+Shift+A; terminal sessions only, independent of the split-view broadcast
- Added: reconnect any pane in a split view, not only the split owner (issue #328); reachable from the tab menu, a pane's menu, a banner inside the disconnected pane, and a configurable shortcut (default Ctrl+Shift+Y)
- Added: rustconn-cli add --tunnel-via <NAME|UUID> for Web connections, so a host-only web UI can be reached through an existing SSH connection's host
- Fixed: multi-hop SSH with an identity key failed on every hop past the first; identity-only chains now use OpenSSH -J with the key loaded into the agent
- Fixed: the monitoring bar could open for a jump-host session that never connected; the contains_ssh_failure guard is now applied to the monitoring start too
- Fixed: reconnect sometimes did not send the vault password past the cache TTL (issue #330); reconnect now falls back to a blocking vault resolve
- Fixed: rapidly opening RDP connections could pop a password prompt for a saved credential; vault backend operations are now serialised and the RDP path caches resolved credentials like the other protocols
- Fixed: the RDP password dialog had no visible close button; the native close button is restored on the start side (GNOME HIG)
- Fixed: rustconn-cli add --protocol web was rejected despite being advertised; the parser now accepts web, http and https
- Fixed: rustconn-cli add --aws-profile help described the wrong field; it now matches the code (sets the AWS profile, not the instance ID)
- Changed: embedded RDP status text no longer names the underlying client; labels now read "Starting RDP..." and "external window"
- Fixed: "Select Tab" in a split pane did not open the tab picker, most stubbornly in the right pane of a vertical split (issue #328); the picker now opens downward from the unclipped panel container with a size-capped list, so it always fits
- Fixed: a duplicate-GtkStack-name warning from the tab menu on multi-monitor setups; the detach-to-monitor submenu is now flat menu items
- Dependencies: cc 1.4.6->1.4.7

* Fri Sep 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.22.0-0
- Version bump to 0.22.0
- Added: import mRemoteNG connections from confCons.xml (nested groups; SSH/RDP/VNC/Telnet, Raw/Rlogin to Telnet, HTTP/HTTPS to Web; unencrypted only, no password imported; verified against mRemoteNG's own serializer)
- Added: import PuTTY and KiTTY sessions from a Windows Registry export (.reg); SSH key file, agent/X11 forwarding and compression carried across; the live registry is never read
- Fixed: KeePass group passwords could be saved but not loaded (issue #327); both group load sites now share a helper symmetric with the save path
- Improved: the welcome screen no longer lists Import twice and its columns are balanced; the Import Formats panel lists every supported source
- Improved: split view divider ratio is restored from a workspace profile instead of always reopening at an even 50/50
- Improved: the snippet dialog builds a Snippet from one grouped context struct instead of ten loose arguments (no behaviour change)
- Dependencies: cfg-if 1.0.4->1.0.5, redox_users 0.5.2->0.5.3, rustix 1.1.4->1.1.5, syn 3.0.5->3.0.6, unicode-ident 1.0.24->1.0.26, yuv 0.8.18->0.8.19

* Wed Sep 16 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.14-0
- Version bump to 0.21.14
- Added: embedded RDP verifies the server certificate on a trust-on-first-use basis (issue #324); records the SHA-256 fingerprint on first connection and raises the same "Certificate changed" dialog as the FreeRDP path when it changes, using a separate known_hosts-style store kept apart from FreeRDP's known_hosts2; the "Ignore Certificate" toggle still skips it
- Fixed: the tabless external RDP path showed no certificate dialog (issue #324 follow-up); it now captures stdout, uses /dev/null for stdin, forces console callbacks on SDL variants, and raises the dialog on the changed-certificate banner
- Dependencies: clap 4.6.6->4.6.7 and family, clap_complete 4.6.9->4.6.11, cryptoki 0.12.0->0.12.1, ppmd-rust 1.4.1->1.5.0, zlib-rs 0.6.7->0.6.8

* Mon Sep 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.13-0
- Version bump to 0.21.13
- Added: export RDP connections to Microsoft .rdp files (mstsc.exe, FreeRDP); one file per connection, no password written, control characters stripped from every value so a newline cannot append a key the client honours
- Added: FIDO2/WebAuthn passkey redirection for RDP sessions (external client, the FreeRDP /fido flag)
- Added: elevated credentials for SSH and SFTP — answer sudo, su, doas and enable prompts with the connection password, answered only on the active prompt line, never twice for the same prompt, and at most three times per rule
- Added: output filter (postpend command) piping a session's stdout through ChromaTerm, ccze or pv; also rustconn-cli update --postpend-command
- Added: expect rules can carry a delay applied between the match and the response
- Fixed: SDL-FreeRDP now shows the certificate dialog (issue #324 follow-up) via +force-console-callbacks
- Fixed: a delayed expect response is dropped if the prompt left the active line during the delay
- Fixed: a repeating expect rule no longer answers the same prompt twice on a redraw; a credential rule stops after three prompts
- Fixed: an output filter that exists but is not executable is refused before the pipeline is built and reported in a toast
- Fixed: output filters are re-applied when a non-SSH session reconnects
- Fixed: elevated credentials are honoured on SFTP connections
- Improved: sidebar search history increased from 10 to 20 entries
- Improved: the export dialog can no longer omit a format
- Dependencies: cc 1.4.5->1.4.6, rustls 0.23.44->0.23.45, tinyvec 1.13.2->1.13.3; advisories clean
* Sat Sep 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.12-0
- Version bump to 0.21.12
- Fixed: external RDP now shows the certificate confirmation dialog when the server certificate changed; FreeRDP prints its certificate report to stdout while the error codes go to stderr, and only stderr was classified
- Fixed: the external FreeRDP client no longer inherits stdin, so it cannot block indefinitely on a certificate prompt nobody can answer
- Fixed: certificate detection uses the banner rather than the prompt, which is printed without a trailing newline and is invisible to a line reader while the client waits
- Fixed: the confirmation dialog quotes the new and previously trusted fingerprints instead of asking for trust blind
- Fixed: the external-RDP watchdog now watches thirty seconds for a certificate report while the early-exit check keeps its three-second window
- Fixed: a changed certificate could leave the session in an error state with no message when no certificate callback was registered
- Fixed: forgetting a stored certificate for the ignore-certificate path used a stale duplicate that matched host entries by substring and never looked in the FreeRDP 3.x store
- Fixed: the macOS icon step compares the source SVG's content hash instead of modification time, which git does not record
- Improved: the embedded-browser autofill path no longer creates an un-zeroized plaintext copy of a cached password
- Dependencies: bytemuck_derive 1.12.1, crc32fast 1.5.2, libredox 0.1.24, yuv 0.8.18

* Fri Sep 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.11-0
- Version bump to 0.21.11
- Security: session recordings now redact passwords, API keys and tokens as documented; previously stored in clear text
- Security: session log files and the session-restore file are created 0600 instead of world-readable
- Security: dangerous VNC viewer arguments from an imported connection are blocked on both launch paths, including the double-dash spelling and a blocked option's value
- Security: a Script password source no longer logs its command line, whose arguments can carry a token
- Fixed: a log rotation could delete *.log files the user owns outside the directory RustConn manages
- Fixed: RDP gateway connections launched through the CLI work on FreeRDP 3.x
- Fixed: external FreeRDP starts on macOS, which has no XDG_RUNTIME_DIR
- Fixed: SSH keep-alive defaults now reach CLI sessions and tunnels, not only GUI terminals
- Fixed: an empty SSH Custom Option no longer breaks the connection and now defers that option to ~/.ssh/config
- Fixed: Dynamic Folder entries honour their documented sub-group path; unused generated sub-groups are cleaned up
- Fixed: macOS packaging - H.264 accelerated RDP has its runtime dependency, and the icon step names the bad file
- Improved: the packaging feature-ladder gate now covers every channel, including the Flatpak manifests
- Dependencies: bitflags 2.13.1->2.13.2, open 5.4.3->5.4.4, smallvec 1.16.0->1.16.1, toml 1.1.5->1.1.6, toml_edit 0.25.13->0.25.15, uuid 1.26.0->1.26.1
* Wed Sep 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.10-0
- Version bump to 0.21.10
- Fixed: connection search no longer matches unrelated entries (fuzzy matcher requires the whole query as a subsequence)
- Fixed: Jump Host pickers in the Tunnel wizard, connection wizard and group SSH settings now filter as you type
- Added: the New/Edit Cluster dialog can filter its connection list
- Improved: macOS support for external viewers and browsers
- Dependencies: reqwest 0.13.4->0.13.5, zerocopy 0.8.56->0.8.57, hybrid-array 0.4.14->0.4.15, font-types 0.12.4->0.12.5

* Tue Sep 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.9-0
- Version bump to 0.21.9
- Added: "Open Browser via Tunnel" on an SSH connection — SOCKS proxy to the host
  with a browser (embedded or external Chromium) routed through it, configurable
  start page and external-browser command, default-browser aware with embedded fallback
- Added: a Web connection can browse through an SSH host (SOCKS tunnel) in the embedded and a Chromium browser
- Added: interactive "ASK" variables — prompt for a value at connect time
- Added: a dynamic SOCKS forward can pick a free local port automatically
- Added: built-in date, time and environment variables in ${...} substitutions
- Added: built-in Expect templates for the newer OpenSSH host-key prompt and bare "any key to continue" banners
- Fixed: an embedded Web connection to an unreachable host no longer leaves a blank browser tab open
- Fixed: the Jump Host and Tunnel dropdowns' search box now filters the list
- Fixed: a ProxyCommand relay no longer leaves the target session hung at the password prompt (#322)
- Fixed: the "Executing:" echo now quotes a ProxyCommand value so it no longer looks ignored (#322)

* Mon Sep 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.8-0
- Version bump to 0.21.8
- Fixed (security): a password typed at an interactive prompt could reach the
  session log in the clear (#321); the input after a sensitive prompt is redacted
- Fixed: an Expect-rule response could not resolve a connection-local variable
  (#317); local variables are now resolved too
- Fixed: embedded RDP clipboard file transfer now works in both directions —
  downloads ("Save N Files") and dragging a file onto the session, offered via
  IronRDP's file-copy API; the file transfers in full
- Improved: a file dropped on an RDP session confirms with a toast — it lands on
  the remote clipboard, press Ctrl+V in the session to paste it
- Fixed (security): a server clipboard filename could escape the chosen folder
  via an absolute path or ".."; names are reduced to one safe component and an
  existing file is never clobbered
- Fixed: a failed-write report panicked, a refused file never let the batch
  finish, and a hostile server could loop or corrupt a download; a 512 MiB cap,
  a re-entry guard, monotonic stream ids and directory filtering fix it
- Fixed (security): an oversized clipboard file request could allocate up to
  4 GiB; capped at 8 MiB per response
- Fixed (security): SecretSettings and Credentials Debug could print stored
  credentials in the clear; both redact by hand now
- Fixed: secret-backend CLI calls could hang the caller forever; bounded by a
  30-second timeout that also kills the child
- Improved: the auto-login timeout can now be set on a group
- Improved: the macOS window header is closer to a native titlebar height
- Dependencies: rustls 0.23.43->0.23.44

* Sun Sep 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.7-0
- Version bump to 0.21.7
- Fixed: the Session Logs dialog could not be made narrow — it is an
  adw::OverlaySplitView now, collapsing the file list into an overlay below 500sp
  with a header toggle, instead of a gtk::Paned that kept both panes on screen
- Fixed: two boxed lists were drawn inside a second border, and the Credentials
  Storage row carried both an "ℹ" character and an information icon; both removed
- Fixed: client detection on Preferences ▸ Clients reported by colour and glyph
  alone; each indicator now carries the state as words as accessible label and
  tooltip
- Fixed: the Keyboard Shortcuts page showed internal action identifiers as row
  subtitles; the subtitle is gone
- Fixed: three switches in Preferences ▸ Secrets were bare GtkSwitch widgets in an
  AdwActionRow suffix rather than AdwSwitchRow; all three are AdwSwitchRow now
- Fixed: a smart folder whose icon was an icon name displayed the name as text;
  the folder row now tells an emoji from a themed icon name
- Fixed: the Smart Folders context menus were invisible to a screen reader and
  unusable from the keyboard; they go through the shared show_popover builder now
- Fixed: the embedded VNC status screen was English-only and its Copy button did
  nothing; both now go through i18n() and the RDP clipboard helper
- Fixed: the connection wizard threw away the icon when Advanced… was pressed, and
  the connection editor kept calling a URL a Host and left empty rows behind
- Changed: every ellipsis in the interface is one "…" character instead of three
  periods; 111 strings across 31 files normalised, merging duplicated msgids
- Removed: around 390 lines of unreachable UI code, including a fullscreen button
  that flipped a private bool and called no window API
- Dependencies: crossbeam-channel 0.5.16→0.5.17, crossbeam-deque 0.8.7→0.8.8,
  crossbeam-epoch 0.9.20→0.9.21, crossbeam-utils 0.8.22→0.8.23, der 0.8.1→0.8.2,
  ipnet 2.12.1→2.12.2

* Sat Sep 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.6-0
- Version bump to 0.21.6
- Added: an optional second confirmation before a snippet runs (#315) — a Confirm
  before running switch in the snippet editor, off by default so existing snippets
  keep running on a single action. It covers every route a snippet can be started
  from, including the inline entries in the terminal's right-click menu and the
  Scripts menu of an embedded RDP session
- Added: rustconn-cli snippet honours the same flag — --confirm on add, --confirm
  [true|false] on edit, and snippet run --execute prompts on stderr. With no
  terminal on stdin it refuses rather than prompting into a pipe; --force is the
  opt-out for scripts that mean it
- Fixed: Bitwarden auto-unlock did nothing in every interface language but English
  (#312). The vault state was compared as a translated display string against the
  literal "Locked", so outside English the guard read "not locked" and skipped the
  unlock. The state is an enum now and the decision is made on the variant. It
  also fires on an inconclusive probe, a second route to the same silence
- Fixed: the startup banner announced that Bitwarden could not store passwords
  while Bitwarden was storing them (#312). The readiness probe ran bw status
  without BW_SESSION, so the CLI could not see the session and answered locked
- Fixed: a Bitwarden password was written to the vault and reported as refused at
  the same time (#312). The ten-second budget expired mid-write while bw carried
  on and completed it; the budget is chosen per backend now, 45s for the four
  CLI-backed ones, and the message states the budget actually applied
- Fixed: every bw unlock ran without a deadline, so an unlock stalled on a network
  sync blocked its caller indefinitely. All four bw invocations now share one 30s
  ceiling. Alongside: the unlock logged the master password's length, and raw bw
  stderr could carry a session key into a log and into a user-visible error
- Fixed: Add SSH Key did nothing and there was no way to find out why. The file
  chooser's callback discarded every failure. Dismissal is now told apart from
  failure, and a second click supersedes the first request instead of leaving the
  button unable to open a chooser at all
- Fixed: the Add Key passphrase dialog had no visible way out — Cancel in the
  header now, and Enter in the passphrase field submits
- Fixed: global variables that could not be written to disk were reported as saved
- Fixed: a standalone SSH tunnel could fail in complete silence while the
  diagnosis was being built and thrown away. It reports Failed rather than
  Stopped, with ssh's own words in a Last Error row, and the remedy names the
  package that is actually missing — mptcpize ships with the Multipath TCP tools,
  not with the OpenSSH client. The tunnel manager is redrawn while it is open
- Fixed: running a snippet from the terminal's right-click menu could do nothing
  at all when a variable could not be resolved; it opens the variable dialog now
- Fixed: the embedded RDP confirmation showed the command untruncated, so a
  generated one-liner made the dialog unreadable on exactly the snippets a
  confirmation is worth having for. Same 400-character cap as the terminal gate
- Fixed: RUST_LOG=debug wrote the RDP account password into the log in clear.
  sspi logs the encoded CredSSP TSRequest at debug level, and field [2] of
  TSPasswordCreds is the password as plain UTF-16LE, so the log carried a
  decodable byte array while the same line printed "password: Secret" in its span
  fields. An sspi=warn directive is added after EnvFilter::from_default_env(), so
  RUST_LOG cannot re-enable it. Anyone who ran 0.21.5 or earlier with
  RUST_LOG=debug against an RDP host should treat that password as disclosed
- Fixed: a clean shutdown reported that every terminal child had ignored SIGTERM.
  The liveness check answers true for a zombie, which on shutdown is the normal
  state, since GLib's child watch is gone by then and cannot reap. It reads state
  Z from /proc/<pid>/stat now; the SIGKILL to the process group stays, because an
  ssh with a ProxyCommand shares its group with helpers the exit does not reach
- Fixed: an unset console keymap made every RDP session US English. localectl
  status prints VC Keymap above X11 Layout, and on a desktop the console keymap is
  normally unconfigured, so the parser read "(unset)" and fell back with the
  layout it wanted on the next line — every scancode then interpreted against the
  wrong table. X11 Layout now wins wherever it appears, systemd's placeholders for
  an unset value are rejected, and both sources report the whole group list
- Fixed: with LibSecret, a password saved on a connection in no group was never
  found again (#316). Four call sites built the group argument themselves and
  disagreed on what "no group" is: saving passed Some(""), resolving passed None,
  so the password was written under RustConn/{name} ({protocol}) and looked for at
  {name} ({protocol}). A grouped connection escaped it because there the legacy
  second lookup differs and hits. One function decides now, and tests pin the
  GUI's key against the resolver's
- Fixed: the shutting-down flag was set after the session exits it exists to
  explain, from a GTK shutdown handler that runs after every session child has
  already been signalled — so the guard suppressing a reconnect banner for a
  session the teardown just killed was unreachable. It is set at the top of the
  teardown every exit funnels through, which a tray-minimize never reaches. The
  post-disconnect command is skipped at shutdown rather than started and abandoned
- Fixed: a second Quit stacked a second confirmation instead of raising the first.
  The close confirmation is reached from the window's close_request and from the
  quit action behind Ctrl+Q, the primary menu and the tray, and neither asked
  whether the question was already up. One helper now raises the window carrying
  the pending dialog instead of building another; nothing is read as consent
- Improved: the four hand-rolled bw unlock invocations on the Secrets page are
  gone; they all call one core function with the extended PATH and the deadline
- Improved: one confirmation prompt in rustconn-cli instead of three, reporting
  three outcomes so "nobody to ask" is never treated as consent
- Improved: OpenH264 was probed again on every RDP connection. The embedded client
  dlopens a decoder rather than linking one, and each connection rewalked the
  candidate list, re-emitting the same loader warnings — nine identical lines for
  three connections in one log. The outcome is cached and a fresh decoder built
  from it per session; installing a Cisco blob now needs a restart to be seen
- Improved: a KeePass lookup paid for one database open that could never match.
  Every keepassxc-cli run reopens the KDBX and pays its Argon2 cost, about 700 ms,
  and one of the three candidate paths for a grouped connection was a form
  build_entry_path has never written. The order is pinned by tests now, and the
  search for the binary is remembered instead of redone for every read and write
- Documentation: three claims that were not true of the code — the CLI reference
  said snippet run resolves ${VARIABLE} from Global Variables, which it cannot,
  since a global may be vault-backed and the CLI has no session to unlock it; the
  rustconn-cli agent rules required i18n() in a crate that has never contained
  one; and a comment listing the routes to the snippet picker omitted the terminal
  context menu's own entry, which is that action's main caller
- Documentation: the debug-logging instructions did not say what a debug log
  discloses. The user guide told users to run with RUST_LOG=debug and attach the
  output, which names every host, username and connection opened, and until the
  leak fixed above carried the RDP account password itself. The warning now comes
  before the command rather than after it
- Dependencies: cc 1.4.4-1.4.5, find-msvc-tools 0.1.11-0.1.12, indexmap
  2.14.1-2.14.2, js-sys 0.3.104-0.3.105, syn 3.0.4-3.0.5, tinyvec 1.12.0-1.13.2,
  tokio-rustls 0.26.4-0.26.5, wasm-bindgen 0.2.127-0.2.128 together with its
  -futures, -macro, -macro-support and -shared crates, web-sys 0.3.104-0.3.105,
  zstd-safe 7.2.4-7.3.0, zstd-sys 2.0.16-2.1.0. Six of the fifteen are the
  wasm-bindgen family, which nothing this project ships compiles — no path to it
  exists on the host target, only behind a wasm32 one, so they are recorded
  because Cargo.lock moved and not because a binary did. indexmap is the one with
  real reach, arriving through h2/hyper/reqwest, through serde_yaml_ng and
  through toml_edit behind the GTK macro crates. Thirteen further crates remain
  behind their latest release on semver grounds, a count this run leaves
  unchanged, and cargo deny check advisories is clean against the new lockfile
- Dependencies: FreeRDP (Flatpak) 3.31.0-3.31.1. A papercut release with no
  advisory behind it, but it fixes flickering in the SDL3 client on displays
  scaled other than 1.0, maps keys that client used to drop, and makes WinPR read
  JSON files in binary mode — the sdl-freerdp.json path the bundled cJSON module
  exists to enable. Only Flatpak/Flathub bundle FreeRDP; this package uses the
  distribution's copy and is unaffected
- Dependencies: openh264 2.6.0 is now bundled in all three Flatpak manifests, not
  just the release one. The embedded RDP client dlopens a decoder rather than
  linking one, so the Flathub build had none at all and every AVC420 or AVC444
  session negotiated down to RemoteFX; a local flatpak-builder run had none
  either. Does not affect this package
- Dependencies: the nine other bundled Flatpak modules were checked against
  upstream and are already current, so only FreeRDP moved

* Thu Sep 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.5-0
- Version bump to 0.21.5
- Added: terminal colours can follow the desktop's light/dark preference — a new
  Follow System entry in Preferences > Terminal > Theme. The System colour scheme
  previously reached only the GTK chrome, so a light desktop could surround a dark
  terminal. Terminals also repaint on a mid-session switch (#99), without undoing
  a per-session Backspace/Delete choice (#271)
- Added: a monitoring mode that fires when the remote shell reports a command
  finished, read from VTE's vte.shell.postexec termprop (OSC 133), so it carries
  the exit code and distinguishes success from failure (#236). Needs shell
  integration on the remote host and VTE 0.78+
- Added: monitoring notifications also set AdwTabPage:needs-attention, so the tab
  keeps a mark until selected; this repairs a latent gap in Activity and Silence,
  whose only signal was the single indicator-icon slot
- Fixed: the window rendered light on a dark desktop when the theme was System — a
  notify handler cleared the property AdwStyleManager uses to say it resolved dark
- Fixed: every OBS Debian and Ubuntu package was built with no libadwaita feature
  and no in-tab browser; debian.rules detected the versions and then lost them to a
  comment inside a make continuation chain, which gives each chain its own shell
- Fixed: this spec chose features from a hand-written distro table that had gone
  stale and had no VTE branch at all. It now asks pkg-config --atleast-version for
  libadwaita, GTK, VTE and WebKitGTK, which also closes a second trap: a glob over
  --modversion does not match libadwaita 1.10
- Fixed: the Flatpak, the release RPM and the Homebrew formula were in the same
  position and now detect too
- Fixed: four stylesheet declarations had never applied — .monitoring-bar used
  margin-start/margin-end, which GTK's CSS does not have. A new gate,
  scripts/check-css.sh, parses the sheet through the installed GTK
- Fixed: the monitoring mode picker no longer needs editing when a mode is added
- Fixed: openSUSE Slowroll had no package at all, because it was being handed a Rust
  built for a newer base than its own — "unresolvable: nothing provides
  libm.so.6(GLIBC_2.44)(64bit) needed by rust1.98". Slowroll and Tumbleweed take Rust
  from the same devel:languages:rust/openSUSE_Tumbleweed repository, but Tumbleweed
  sits on Factory with glibc 2.44 while Slowroll is a delayed Factory snapshot on
  2.43, so the newest visible Rust is one it cannot install, and this recurs whenever
  Factory bumps glibc. Slowroll's own repository has rust1.97.1, above the 1.95 MSRV
  and needing only GLIBC_2.4, but the repository path could not simply be dropped
  because cargo-packaging — which provides the cargo_build macro this spec uses on
  openSUSE — exists only in devel:languages:rust. Slowroll now builds with the bundled
  toolchain, the same way Fedora, Debian and Ubuntu already did, which removes the
  need for rust, cargo and cargo-packaging there. The four sites that must agree —
  build requirements, the toolchain unpack in %%prep, the PATH export in %%build and the
  choice of build invocation — are driven by a single bundled_rust flag rather than a
  distro test repeated four times, because a mismatch between them would be silent.
  Verified by parsing the spec in three colours before uploading: Tumbleweed still
  takes the cargo_build macro and still requires cargo-packaging, Slowroll takes plain cargo
  and drops both, Fedora unchanged
- Fixed: no OBS Debian or Ubuntu package had ever contained the in-tab browser,
  because one build-dependency list was checked against another that did not have it.
  OBS assembles the chroot from the Build-Depends in debian.dsc, and
  dpkg-checkbuilddeps inside that chroot then validates debian.control — two separate
  lists that nothing keeps in sync. libwebkitgtk-6.0-dev was in neither, and
  debian.control asked for libwebkitgtk-6.0-dev | libglib2.0-dev, whose second branch
  is already present through libgtk-4-dev, so the check passed while WebKitGTK was
  never installed. debian.rules then probes with pkg-config, that probe failed, and
  web-embedded was compiled out of a build that reported success. Measured across all
  three deb targets in the 0.21.5 logs: libwebkitgtk-6.0-dev appears zero times and
  the detection line printed an empty web field. It is now listed in both files, so
  Debian 13, Ubuntu 24.04 and Ubuntu 26.04 get the embedded browser for the first
  time. Fixing only debian.control proves the mechanism — the build then fails with
  "dpkg-checkbuilddeps: unmet build dependencies", which is what happened when this
  was first attempted in 0.20.10 and was then papered over by weakening
  debian.control instead of correcting the .dsc. Availability was checked on all
  three repositories first (2.52.6 everywhere, above the 2.40 floor the bindings
  need). This spec was never affected — it has always required
  pkgconfig(webkitgtk-6.0) outright
- Fixed: the .deb and .rpm attached to a GitHub release named three fewer libraries
  than the binary loads, so the .deb failed in the dynamic linker before reaching
  main() with "error while loading shared libraries: libwebkitgtk-6.0.so.4", on a
  package that had installed without complaint (#313, reported by Phil Clifford).
  Both are assembled by hand in the release workflow — the .deb with an inline
  control packed by dpkg-deb, the .rpm by fpm with an explicit --depends list — so
  neither ran the dependency machinery a normal build provides, and both lists fell
  behind the binary when web-embedded entered the crate's default features. Against
  the recursive closure of the old Depends (266 packages) three were unreachable:
  libwebkitgtk-6.0-4, libjavascriptcoregtk-6.0-1 and libasound2t64, the last from
  the RDP audio feature. The lists are now derived instead of remembered —
  dpkg-shlibdeps over the staged binaries for the .deb, --rpm-autoreqprov for the
  .rpm, since fpm writes AutoReqProv: no unless told otherwise — and both steps
  fail the build if WebKitGTK is absent from the result. openssh-client and the
  gtk4 4.14 floor stay declared by hand, being a program and a version no
  referenced symbol proves. The OBS packages were never affected: that Debian build
  goes through dh, so dh_shlibdeps derives the list, and the RPM gets rpmbuild's
  own generator
- Fixed: every tray menu item that opens a session did nothing — Local Shell,
  Quick Connect and all of Recent Connections, on KDE's StatusNotifier and on the
  macOS tray alike, since both feed the same dispatch. They went through the
  widget action muxer, which picks a group by splitting the name on the first dot,
  carrying names spelled for the window's own action group; with no prefix there
  was no group to find and the FALSE return was discarded. Recent Connections was
  broken twice over: it named connect, which takes no parameter and acts on the
  sidebar selection, so the connection picked in the tray had nowhere to arrive.
  All three now activate on the window's own action group, and tray messages are
  logged on arrival — this path had no logging at all
- Fixed: local shell tabs never took part in activity monitoring, in any mode.
  Resolving the configuration gave up when a session had no connection record and
  the caller read that as "do not monitor", returning before the command-finished
  subscription was wired, so the new Command mode could not fire on a local shell
  whatever the shell emitted and there was no "Activity monitoring started" line
  to show it. A connection-less session now takes the global defaults, which is
  what they are for, and notifications use the tab's own name
- Fixed: five icon names had been dropped by adwaita-icon-theme 50 and drew as
  missing-image placeholders, one of them the success mark of the new Command
  mode. The app forces the Adwaita theme at startup, so a name the theme no
  longer carries resolves nowhere and GTK reports nothing — it surfaces only as a
  broken glyph. All nine call sites now use names verified present: the success
  mark, the four sync indicators, the Statistics empty state and two RDP quick
  actions
- Fixed: KeePassXC reported "Could not read the password" for a database that was
  open and healthy, in every non-English interface language. keepassxc-cli exits 1
  for "entry not found", "wrong database key" and "database unreadable" alike, so
  they are told apart by matching its English prose — but it is a Qt program that
  translates that prose, and RustConn exports LANGUAGE to honour its own language
  setting. A merely missing entry was classified as an unreadable database, which
  produced a misleading modal and also skipped "Also read from the encrypted
  file", making a password in credentials.enc unreachable. The child now gets
  LC_MESSAGES=C with LANGUAGE cleared, in the one place all six callers build
  their command, so four other stderr matchers in that file are fixed by the same
  two lines. The character encoding is left as the user had it, so a non-ASCII
  group name or a database named Паролі.kdbx still works
- Fixed: two strings added in 0.21.4 — the Login Timeout row and its subtitle —
  shipped untranslated in all 17 languages, because the template was never
  regenerated and the completeness check compared against that same incomplete
  template. Both are now translated everywhere
- Changed: new gtk-4-18/gtk-4-20/gtk-4-22 features; enabling 4.22 surfaced three
  deprecations, all resolved
- Changed: new installations default to the Follow System terminal theme
- Dependencies: mio 1.2.2→1.2.3, open 5.4.2→5.4.3, toml 1.1.4→1.1.5

* Wed Sep 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.4-0
- Version bump to 0.21.4
- Fixed: a SPICE connection with a stored password failed outright in Flatpak
  with "connection type cannot be detected from URI" (#308), a regression from
  the 0.21.2 fix. The .vv connection file carrying the password was written to
  the sandbox $XDG_RUNTIME_DIR, whose path the host remote-viewer cannot open;
  it is now translated to the host's view and verified, with a URI fallback that
  makes the viewer prompt as before 0.21.2. No new Flatpak permissions
- Fixed: rustconn-cli add/update silently dropped --key and --auth-method for
  non-SSH protocols; both now reject them for anything other than SSH and SFTP,
  and update honours them for SFTP (previously ignored)
- Fixed: --window-mode reported SPICE as supported while ignoring it; SPICE is
  always external, so it is excluded and the code, CLI help and reference agree
- Added: the automatic-login timeout (login_timeout_secs) is now editable in the
  connection editor's Automation tab; previously TOML-only
- Documentation: CLI reference and user guide realigned with the code
- Dependencies: aws-lc-rs 1.18.0→1.18.1, aws-lc-sys 0.44.0→0.45.0

* Tue Sep 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.3-0
- Version bump to 0.21.3
- Fixed: a password the selected backend refused was moved into the encrypted
  file without asking, where the connect path never looks. Saving now targets the
  selected backend only; a refusal opens a dialog and offers the encrypted file
  as a deliberate choice. Reads still walk the chain so pre-switch passwords keep
  resolving
- Fixed: secret backends disagreed on how to report a failure, and three of them
  called an unreadable store a missing entry (KeePassXC, pass, and the KeePass
  resolve path, which could serve a password from another store). All three now
  separate "opened, entry absent" from "did not open"
- Fixed: secret status was reported with the wrong words, the wrong store, or not
  at all — a locked backend shown as unconfigured, a keyring-shaped startup
  banner, Passbolt and Pass stuck on "Detecting…", and the pass probe reading the
  wrong store
- Fixed: the Bitwarden master password was demoted out of its Zeroizing wrapper
  before use; both copies stay wrapped now
- Fixed: an embedded RDP session against a Windows 11 host could be killed by the
  server's own keepalive heartbeat (#262)
- Fixed: an idle window with no connections showed network warnings during a
  Wi-Fi flap
- Changed: "Enable fallback" is now "Also read from the encrypted file" and
  governs reads only
- Changed: the Secrets page reports whether the selected backend can actually
  store a password, re-checked after settings are saved
- Documentation: Bitwarden guide, architecture, user guide and build docs updated
  for the read/write asymmetry and Flatpak CLI login state (#312, #129)
- Dependencies: libredox 0.1.21→0.1.23, ppmd-rust 1.4.0→1.4.1, smallvec
  1.15.2→1.16.0, semver-compatible transitive updates

* Mon Aug 31 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.2-0
- Version bump to 0.21.2
- Fixed: SSH through a jump host could hang at the target password prompt when
  the ProxyCommand step was slow (#301)
- Changed: a stored SSH password is now handed to OpenSSH through SSH_ASKPASS
  instead of typed into the terminal, in a mode-0600 runtime file whose path
  alone reaches the SSH environment; connections askpass does not cover keep the
  terminal watcher, so no authentication setup loses its stored password
- Fixed: a SPICE connection asked for the password every time, whatever the
  password source (#308); the password is now passed via a mode-0600 .vv file
- Fixed: the embedded web browser lost its login on every restart (#309);
  cookies are now persisted to disk
- Fixed: a new Local Shell tab in Flatpak could open at the wrong size when the
  window had changed size since the last tab (#294)

* Fri Aug 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.1-0
- Version bump to 0.21.1
- Fixed: connections that authenticate with a key waited on a password manager
  lookup before every connect, then warned about the password they never wanted
  (#307). A user whose hosts are all key-authenticated, with no stored
  passwords at all, paid a full round trip each time; against the Bitwarden CLI
  that is several seconds, because it decrypts on every read, and the answer was
  the same every time. The empty answer is now remembered for five minutes, and
  the notice is only shown when the connection is actually set up to want a
  password. Which credential a connection uses is untouched: the cache sits
  after that decision, so a stale record can cost a lookup, never hand a
  connection the wrong password
- Fixed: Local Shell failed to open on a host without script (#306). The button
  reported "Failed to start command: script" and nothing opened. The host shell
  is wrapped in script (util-linux) because that is what gives the shell job
  control — Ctrl-Z, fg, bg — and it was called unconditionally. Fedora moved
  the binary into a package of its own, util-linux-script, in F42, so a minimal
  install does not have it. The host is now probed and the shell is run directly
  when script is missing. Job control is lost in that fallback, which is a real
  downgrade and still better than a button that does nothing
- Fixed: quitting from the tray put the confirmation dialog on a window the user
  was not looking at. Quitting with sessions open asks for confirmation, which
  is correct, and the tray route presented the window first only when it was
  hidden — but a window can be visible and still be behind others, on another
  workspace, or simply unfocused, and in each of those cases the dialog was
  drawn on a surface nobody was watching. The window is now presented whenever
  there is something to confirm
- Fixed: the embedded browser was missing from every OBS .deb, so Web
  connections there offered only System and Custom. That did not affect this
  spec, whose WebKit BuildRequires is guarded by the same condition that selects
  the feature, so the RPMs always had the embedded browser

* Fri Aug 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.21.0-0
- Version bump to 0.21.0
- Fixed: a Jump Host set on a group or in Preferences was ignored when the
  connection actually opened (#301). It was stored, shown in the editor as
  inherited and synced between machines, then dropped at connect time — for SSH
  when picked from the dropdown, and for RDP, VNC and SPICE however it was set.
  The 0.20.9 notes said inheritance read the same for every protocol; it did
  not. All seven places that start a connection now resolve it the same way,
  including the check that stops the target's password being offered to the
  bastion's own prompt (#191). A free-text ProxyJump set on a group or globally
  still does not reach RDP, VNC or SPICE, which need a saved connection to open
  a tunnel through
- Fixed: the Secrets page in Settings could stay empty instead of listing the
  password managers it found. Each manager is probed by running its
  command-line tool, the probes run together, and the page waited for the
  slowest — so one tool that never answered held all of them. The three most
  likely to do that are the three that reach out over the network or wait for a
  fingerprint prompt. Every probe now gives up after five seconds and reports
  that manager as unavailable
- Fixed: a KeePass operation could freeze RustConn with no way out. Every call
  to keepassxc-cli waited indefinitely, so a database on a network share that
  had gone away, or one locked by another program, left the window
  unresponsive. Reads now give up after ten seconds and writes after thirty,
  and the message says what to look at — including a database whose
  key-derivation settings are too heavy for the machine, which is the cause
  nothing used to mention
- Fixed: printing from an RDP session could stall the session itself. RustConn
  asks the local print system for the queue list when the connection opens, and
  sends the document through it when the guest prints; none of those waits had
  a limit. They are now bounded at two seconds, and losing the answer costs the
  printer list rather than the session
- Security: nine advisory warnings are gone from the dependency list. The macOS
  tray brought in the entire GTK3 binding stack, unmaintained since 2024,
  because the two crates behind it were taken with their default features. None
  of that code was ever compiled — it is Linux-only inside those crates and the
  tray is built only on macOS — but the advisories were reported on every
  platform, since the tools that report them read the lock file. Thirty-nine
  packages removed
- Fixed: a translatable string could ship untranslated with every check
  reporting the catalogues complete, because nothing verified that the
  translation template still described the strings in the source. That had
  happened in three releases in a row. It is now checked, and the check runs
  before a release as well as in CI
- Fixed: a Flatpak build could be stopped by any one of seven download hosts
  having a bad day, and one did — the 0.20.11 release build failed twice on a
  GNU mirror outage. The bundled sources now carry verified fallback mirrors
- Changed: the interface for saving a password into a KeePass database now
  takes a protected string type rather than a plain one. No caller was leaking,
  but the old signature did not prevent the next one from doing so. This is a
  breaking change for anything building against rustconn-core
- Improved: CI now builds and tests the macOS-specific code. Nothing outside
  the maintainer's own machine had ever compiled it, and a test guarding one of
  the low-level system calls had been failing there unnoticed
- Dependencies: argon2 0.5 to 0.6 — the key derivation behind the encrypted
  credential stores. Existing files still open; that is now proved by a fixed
  test vector rather than assumed. quick-xml 0.41 to 0.42 in the connection
  importers

* Thu Aug 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.11-0
- Version bump to 0.20.11
- Fixed: a telnet session left its process running after RustConn was closed
  (#304). Closing the window, pressing Ctrl+Q or quitting from the tray with
  session tabs open ended the application and left every telnet, ssh, picocom
  and shell child alive, so a device that allows one connection at a time stayed
  occupied. The per-tab kill added for #172 works; quitting never closes the
  pages, so it never ran
- Fixed: quitting from the tray tore nothing down at all (#304, and #209/#236
  with it) — it called app.quit() directly, reaching neither the window's close
  handler nor the quit action, so it skipped the close confirmation, the
  external-viewer shutdown and the detached-window close as well. That is the
  exit path a tray user actually takes
- Fixed: a pre_exec contract test in rustconn-pty-sys had never passed on macOS
  — it accepted ENOTTY and EPERM, and macOS answers ENODEV for /dev/null. CI has
  no macOS runner, so the one test guarding the unsafe block behind SSH password
  prompts failed only on the maintainer's platform
- Fixed: SPICE refused to launch with "Install virt-viewer" on a machine that
  had virt-viewer, and Settings -> Clients called it not installed. Client
  detection spawned /usr/bin/which, so every probe reported "missing" on a
  system without that binary. Lookup is now resolved in process, for every
  client probe in the application, and SPICE additionally gained the Flatpak and
  snap search paths plus a flatpak-spawn --host fallback
- Improved: binary lookup now searches /app/bin under Flatpak,
  $SNAP/{usr/bin,bin,usr/local/bin} under snap, the writable per-application CLI
  directories of either, and the Homebrew prefixes a macOS bundle launched from
  Finder does not inherit. The host probe is bounded at two seconds
- Improved: one session teardown for every way the application can exit. The
  close handler, the quit action and the tray's Quit item each carried their own
  list and none was complete; three divergent copies is what #304 was
- Improved: the CI clippy gate was passing on a cache hit rather than on a check
  — it caches target/ keyed on Cargo.lock, so an unchanged lock restored an
  already-linted tree and reported zero warnings without looking. Nineteen
  warnings had accumulated behind it; all are fixed, because this release
  changes both Cargo.lock and rustconn-core/src/lib.rs and so forces a real
  re-lint
- FreeRDP (Flatpak) updated 3.30.0 -> 3.31.0. Upstream calls it a security
  release, lists 22 advisories and asks distributors to update immediately. Only
  Flatpak/Flathub bundle FreeRDP; the deb only recommends the distribution's own
  package, which its own security updates cover
- waypipe (Flatpak) updated 0.11.0 -> 0.11.2
- Dependency updates: chacha20 0.10.2, libredox 0.1.21, rtoolbox 0.0.6, uuid
  1.26.0, wide 1.7.0. cargo audit and cargo deny report no vulnerabilities
  across 733 dependencies
* Wed Aug 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.10-0
- Version bump to 0.20.10
- Note: no 0.20.9 package was ever built. Every 0.20.9 build job failed on the
  compile error below, so everything listed under 0.20.9 reaches users with this
  release. The 0.20.9 tag was left in place rather than moved, which would be
  destructive for anyone who already fetched it
- Fixed: rustconn-cli did not compile with --features full, the set every
  package enables — 0.20.9 gave build_sftp_browser_uri a fourth argument for the
  new global jump-host tier and one call site, the file-manager branch of the
  sftp command, still passed three. That branch sits behind
  #[cfg(feature = "client-launch")] and the crate defaults to no features, so no
  local gate and no CI clippy run compiled it at all
- Improved: scripts/verify.sh now runs clippy over rustconn-cli with
  --features full, and passes -D warnings on the existing clippy gate, so the
  local gate no longer approves a tree the packaging jobs reject

* Wed Aug 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.9-0
- Version bump to 0.20.9
- Added: a connection can take its jump host from its group or from the
  application — the connection's own Jump Host, then the group chain, then a
  new global tier in Settings → Connection → Network. A Network Mode row on the
  editor's Basic page chooses between inheriting and Direct — on Basic because
  the choice applies to every protocol, and the protocol pages show only one at
  a time; rustconn-cli gained --network-mode (issue #301)
- Added: the external RDP client can be told how to size its window — a new
  External Window row in the editor's Display group offers Fit to screen (the
  default), Fullscreen, Custom resolution and All monitors. It governs the
  External client mode and the window an embedded session hands over to;
  rustconn-cli gained --rdp-display-mode and --rdp-resolution
- Fixed: an external RDP window opened at about a quarter of a 4K screen — the
  size handed to FreeRDP came from the embedded viewer's own widget geometry in
  logical pixels. Every RDP profile also stored a 1920x1080 resolution nobody
  chose, which that path then applied; a connection that deliberately used a
  fixed size needs Custom resolution selected once
- Fixed: External client mode ignored an RD Gateway completely and never
  filtered custom FreeRDP arguments, while Display Scale and Color Depth were
  collected from every connection and emitted by nobody. The three argument
  builders are now the single one in rustconn-core
- Fixed: a group's Jump Host was never used — the picker stored the choice but
  nothing read it at connect time, a group with only a jump host lost it on the
  next save, and the bastion rows were hidden until an authentication method
  was chosen (issue #301)
- Fixed: whether a connection inherited its proxy depended on where it got its
  SSH key, and RDP, VNC and SPICE inherited unconditionally with no way to
  refuse; inheritance now keys off Network Mode
- Fixed: rustconn-cli group set --ssh-proxy-jump "" produced ssh -J "" — a
  blank now counts as unset at all three tiers, the global one included
- Fixed: a pinned connection's real row never updated — no status icon,
  recording dot, external-viewer emblem or split marker, and a context menu
  that offered Connect for an open session (issue #302)
- Fixed: the recording dot, external-viewer emblem and split marker vanished on
  any sidebar reload
- Fixed: the Simplified Chinese translation has never loaded in any package —
  zh-cn.po was installed to share/locale/zh-cn/ while gettext looks up zh_CN;
  the catalogue is now po/zh_CN.po
- Fixed: Settings populated its connection dropdowns before it had the list
- Changed: the sidebar's "Open new session" is offered whenever there is a
  session to duplicate, not only for external viewers (issue #302)
- Changed: a server that runs RDS licensing is named as such instead of
  "incompatible"; the external FreeRDP fallback is unchanged
- Changed: an OpenH264 library that is installed but refused now says why, and
  RUSTCONN_OPENH264 names a library to try first
- Improved: every Secret Service call has a deadline, not just the GUI's whole
  credential resolution
- Packaging: rpmlint errors cleared — Summary within 79 characters, %%find_lang
  for the locale files, no Requires that rpm already derives, and a %%check
  section running the rustconn-core suites
- Localisation: Simplified Chinese now loads; 13 new strings translated in all
  17 locales
- Dependencies: combine 4.6.7→4.6.8
* Mon Aug 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.8-0
- Version bump to 0.20.8
- Fixed: the sidebar context menu did not open when there was no room for it
  below the pointer — its minimum height was the full menu, so GTK had nowhere
  to place the popup; the menu now scrolls within a monitor-derived cap
  (issue #298)
- Fixed: Embedded mode on Web connections reverted to System permanently — a
  build without the web-embedded feature read a stored "embedded" as System and
  the next save rewrote the file; all modes now exist in every build
- Fixed: rustconn-cli --browser-mode embedded stored System instead
- Fixed: editing a Web connection reset its page zoom and certificate exception
- Fixed: embedded RDP and VNC toolbars were barely readable on a light theme —
  all embedded toolbars now follow the local theme
- Fixed: config writes contended with each other inside a single process, with
  an unbounded wait from the GTK thread and a shutdown flush that discarded all
  three pending files on one error
- Fixed: one credential lookup opened 25 encrypted Secret Service sessions;
  each operation now opens one
- Dependencies: h2 0.4.18→0.4.19, open 5.4.1→5.4.2, syn 3.0.3→3.0.4

* Sun Aug 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.7-0
- Version bump to 0.20.7
- Fixed: SSH sessions offered no way to reconnect once the connection ended —
  session logging evicted the disconnect handler from the same signal, so no
  reconnect banner or auto-reconnect ever ran; handlers are now keyed by
  purpose as well as by session (issue #297)
- Fixed: cloned connections could not be edited and their right-click menu did
  not open — a recycled list row cleared the sidebar selection that every
  action resolves through (issue #298)
- Fixed: sidebar context menu opened and vanished within a frame on GNOME
  Wayland — the menu is now parented to the enclosing scrolled window and
  takes the input grab on Wayland (issue #299)
- Changed: moving the sidebar context menu between rows takes a second
  right-click on Wayland; X11 is unchanged
- Dependencies: cc 1.4.3→1.4.4, cfg-expr 0.20.8→0.20.9, crc32fast 1.5.0→1.5.1,
  font-types 0.12.3→0.12.4, icu_provider 2.3.0→2.3.1, keccak 0.2.1→0.2.2,
  log 0.4.33→0.4.34, rustls-webpki 0.103.14→0.103.15, uuid 1.24.1→1.25.0,
  zerovec-derive 0.11.5→0.11.6

* Fri Aug 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.6-0
- Version bump to 0.20.6
- Fixed: RDP used the RemoteFX path even with OpenH264 installed — the probe
  looked only for the unversioned libopenh264.so, which ships in the -dev
  package; versioned sonames are now scanned for
- Fixed: portable file passphrase could be discarded without saying why
- Fixed: warning logged about a portable passphrase that was never entered
- Fixed: spurious "Session not found" warnings when quitting with sessions open
- Fixed: macOS Dock icon changed to a generic tile when pinned and closed
- Improved: sidebar connection status is set once per change instead of twice
- Improved: header bar Shell button restyled flat
- Packaging: libopenh264 added as a recommended package

* Fri Aug 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.5-0
- Version bump to 0.20.5
- Fixed: Flatpak terminal still started at 24x80 on some hosts (issue #294)
- Fixed: shortcut recorder did not warn about conflicts with fixed
  shortcuts like Ctrl+V (issue #295)
- Removed: the stty call that claimed to forward window resizes to a
  Flatpak host shell; it acted on the wrong terminal and never worked
- Documentation: WSL guide updated with Flatpak install option

* Wed Aug 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.4-0
- Version bump to 0.20.4
- Added: portable encrypted file backend, passphrase-protected and syncable
  between machines via cloud storage, including across Linux and macOS
  (issue #293)
- Fixed: terminal starts at the real window size instead of 24x80 (issue #294)
- Fixed: keyboard shortcuts window shows remapped bindings instead of defaults,
  and lists the shortcuts that cannot be rebound (issue #295)
- Improved: rustconn-cli --backend accepts encrypted-file and portable
- Security: credential store temp files are created 0600 rather than chmod'ed
  after the write
- Localisation: new strings translated in all 17 locales; Georgian (ka) added
  (PR #296, Ekaterine Papava)

* Mon Aug 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.3-0
- Version bump to 0.20.3
- Added: keyboard passthrough state is now saved across restarts
- Improved: sidebar tooltips show full tree path for nested items

* Sat Aug 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.2-0
- Version bump to 0.20.2
- Added: toolbar hover/click setting (PR #286)
- Fixed: vault credential not copied on duplicate (PR #280)
- Fixed: child-exited handler stacking on reconnect (PR #283)

* Fri Aug 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.1-0
- Version bump to 0.20.1
- Added: Settings > Interface > Window > Show connection name in split panes — a
  compact colored header at the top of each split pane showing the connection
  name and protocol, off by default (#277)
- Fixed: group names are now unique per parent folder rather than globally, so
  hierarchies like "Site A/RDP" and "Site B/RDP" are possible and CSV imports no
  longer merge unrelated branches (#291)
- Fixed: a split pane could not be closed at all when its connection had the
  floating toolbar switched off — the panel's own detach and close buttons were
  suppressed along with the session toolbar (#260 follow-up)
- Fixed: RDP — xrdp hosts no longer stop at their own greeter after a successful
  NLA exchange; INFO_AUTOLOGON is now set when credentials are available (#290)
- Fixed: opening the connection dialog crashed the application when an SSH agent
  key had a non-ASCII comment — the comment was sliced at byte offsets and is now
  measured and cut in characters (#278)
- Fixed: vault credentials were not found for connections inside a group — saving
  used the hierarchical key and resolving searched only the flat one, so every
  connection in a folder prompted for a password (#289)
- Fixed: minimizing to tray silently destroyed port forwards, recordings and
  external viewers; the tray decision now runs before any teardown (#279)
- Fixed: a post-disconnect automation task froze the entire application for up to
  60 seconds — it now runs on a background thread (#281)
- Fixed: remote session recordings were lost when quitting the application; the
  retrieval now runs inline on shutdown, bounded by ConnectTimeout=5 (#282)
- Fixed: Web embedded — links requesting a new view (target="_blank",
  window.open) did nothing; the URI is now loaded in the same view (#288)
- Fixed: the network monitor reported a false outage on every Flatpak launch, and
  its debounce erased short down-up flaps so the recovery sweep never ran (#284)
- Fixed: a session closed with "exit" was silently reconnected on the next Wi-Fi
  roam — the sweep now requires explicit eligibility, not just a visible
  reconnect banner (#285)
- Fixed: Web embedded — the toolbar's reveal handle was unreachable in a split
  pane, buried under the split view's own panel arrow at the same corner; the
  handle is back at the top centre for every viewer
- Fixed: three strings new in this release reached only Ukrainian, one of them
  never extracted into the POT at all; all 16 catalogues are complete again
- Improved: scripts/release.sh now runs "typos", the last CI gate it did not, so
  a red Hygiene job cannot reach a tag
- Dependencies: cc 1.4.3, inotify 0.11.5, pkg-config 0.3.34, safe_arch 1.2.0 and
  the ICU/zerovec family at 2.3.0, all transitive

* Thu Aug 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.20.0-0
- Version bump to 0.20.0
- Added: opening a cluster now labels every member tab with a tab group named
  after the cluster, so it reads "[cluster] host"; Close All in Group on any
  member closes the whole cluster
- Added: signed build provenance for every .deb, .rpm, AppImage and Flatpak bundle
  attached to a GitHub release — verify with
  "gh attestation verify <file> --repo totoshko88/RustConn"
- Added: Web embedded mode — auto-hide floating toolbar with reveal zone
- Added: Settings > Interface > Rendering — Automatic, Hardware (GPU) or Software (Cairo) (#274)
- Fixed: an RDP, VNC, SPICE or Web member of a cluster was never registered in
  it, so "Disconnect all cluster sessions" could not close it
- Fixed: a tab returning from a split pane lost its "[group]" title label
- Fixed: the floating viewer toolbar was revealed but not clickable for its first
  two seconds in RDP, VNC and Web sessions
- Fixed: choosing a non-system interface language cost macOS users the tray icon —
  applying the language re-executed the process; the re-exec is gone (#158)
- Fixed: Web zoom shortcuts (Ctrl+/-/0) did not work in split view
- Fixed: Web toolbar clipped instead of collapsing in a narrow split panel; the
  collapse point is now measured rather than a fixed pixel breakpoint
- Fixed: the Web reveal handle sat over the page's top centre, and the floating
  toolbar ignored the local theme
- Fixed: a failed Web page load left the toolbar logic unrun, and the load timeout reported nothing
- Fixed: the header bar's busy spinner lost its accessible name
- Fixed: macOS inside a virtual machine had input lag and stuttering scroll — the
  automatic renderer choice now detects a hypervisor and selects Cairo (#274)
- Fixed: seven translatable strings were in the source but in no catalogue; now
  translated in all 16 locales
- Fixed: POTFILES.in did not list the two modules extracted from terminal/mod.rs
- Changed: the 60-second Web load timeout now reports itself in the reconnect banner
- Improved: neither the X11 Cairo fallback nor the language selection re-execs the
  process any more — both environment writes moved into the new rustconn-env-sys
  crate, so startup spawns two processes fewer
- Improved: terminal/mod.rs split into three modules — 4365 lines down to 3052
- Improved: adw::Spinner where the runtime has it (opt-in adw-1-6), gtk4::Spinner where it does not; baseline stays libadwaita 1.5
- Improved: build dependencies state the versions the crate features require (libadwaita >= 1.5, VTE >= 0.76)
- Improved: the three FFI crates now inherit the workspace clippy lint set; they
  had been the only crates in the workspace with no lints at all
- Documentation: how to verify a downloaded release artifact, in docs/INSTALL.md
  and SECURITY.md

* Wed Aug 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.22-0
- Version bump to 0.19.22
- Fixed: KeePassXC "Don't save" mode did not unlock the database on demand (#273)
- Improved: Sidebar search uses a cached search engine with result caching
- Improved: Keyboard group dropdowns show what "Automatic" actually sends (#271)

* Tue Aug 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.21-0
- Version bump to 0.19.21
- Fixed: RustConn did not start at all on Fedora 44 — the setlocale guard
  required exactly one live thread and aborted the process at startup (#271)
- Changed: the thread-count clause of the setlocale contract is documented as
  a judgement rather than a proof (#267)

* Tue Aug 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.20-0
- Added: SSH/MOSH connections can choose what Backspace and Delete send (#271)
- Fixed: Saving Preferences threw away the Backspace/Delete choice on a live session (#271)
- Fixed: RDM JSON import still aborted on an integer field, one bad entry cost the whole file (#234)
- Fixed: Royal TS Telnet sessions were imported as SSH on port 22 (#234)
- Fixed: KeePass database password was never written to the system keyring (#272)
- Fixed: Bitwarden, 1Password and Passbolt had the same keyring hole as KeePass (#272)
- Fixed: Moving a secret from encrypted file to system keyring destroyed it (#272)
- Changed: RUSTSEC-2026-0244 resolved via new rustconn-locale-sys crate (#267)
- Dependencies: gettext-rs 0.7.7→0.8.0

* Sun Aug 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.19-0
- Fixed: Deleting a connection now removes its credential from the password vault (#263)
- Fixed: Renaming a connection in the configuration panel now updates the vault entry (#263)
- Fixed: Credentials of connections outside any group were missed by vault cleanup and migration
- Fixed: System Keyring entries now visible in KDE Wallet, item label uses / instead of : (#264)
- Fixed: Moving a connection between groups no longer orphans its keyring entry (#264)
- Fixed: Deleting a group with a vault password no longer leaves a mangled orphan entry in KeePass
- Fixed: macOS Keychain credentials were stored where the resolver never looked
- Improved: Keyring credential retrieval wipes its intermediate plaintext buffers
- Changed: Saved interface language applied only during startup, before any thread exists (RUSTSEC-2026-0244)

* Sun Aug 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.18-0
- Fixed: Renaming a connection now updates the credential entry in the vault (#263)
- Fixed: System Keyring password collision for same-named connections in different groups (#264)
- Fixed: KeePass database password keyring entry now namespaced with RustConn prefix (#265)
- Changed: System Keyring credentials transparently migrated to new hierarchical key format

* Sat Aug 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.17-1
- Fixed: Settings panel no longer wipes in-memory KeePassXC password (#259)
- Fixed: OCI CLI version detection no longer shows Python tracebacks
- Improved: Settings dirty-tracking, async unlock/check, keyring saves, SSH agent error toast
- Improved: Import dialog async, error messaging, export open non-blocking

* Sat Aug 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.16-0
- Version bump to 0.19.16
- Fixed embedded RDP reading local clipboard on every desktop copy instead of only on paste (#261)
- Fixed Clipboard Off setting not gating toolbar Copy/Paste/Type Clipboard buttons (#261)

* Fri Aug 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.15-0
- Version bump to 0.19.15
- Fixed embedded RDP sessions in Automatic graphics mode showing a frozen desktop (#262)
- Fixed scrolling, window drags and solid fills silently discarded in GFX sessions (#262)
- Fixed sessions with no OpenH264 opening a GFX channel they could not paint through (#262)
- Fixed session status bar reporting a graphics pipeline the session was not using (#262)
- Fixed pressing Backspace in a session killing the whole window (VTE assertion failure)
- Fixed embedded RDP clipboard watcher leak causing coredumps (#261)
- Improved embedded RDP rendering performance
- Improved split view panel buttons auto-hide behind an arrow indicator

* Thu Aug 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.14-0
- Version bump to 0.19.14
- Added a Local Shell button to the empty split panel for starting a scratch shell there
- Fixed closing one pane taking the whole split layout apart
- Fixed session logs losing output and repeating whole screens; the transcript now comes from the session's own PTY (#247)
- Fixed opening Settings panel corrupted KeePassXC config (#259)
- Improved: one PTY path for every session on every platform (#175)

* Thu Aug 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.13-0
- Version bump to 0.19.13
- Added US Dvorak RDP keyboard layout (PR #258)
- Fixed RDM JSON import rejecting real-world Devolutions exports with numeric fields (#234)
- Improved session transcript initial capture timing (#247)
- Improved embedded RDP and VNC toolbar: auto-hide floating overlay

* Tue Aug 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.12-0
- Version bump to 0.19.12
- Added preservation of terminal history across a reconnect, with a dim rule separating the old output from the new session (#253)
- Added automatic login for Telnet and serial sessions, with configurable Username Prompt and Password Prompt fields inherited down the group chain (#254)
- Added Remove from Split (Ctrl+Shift+R) and Remove Split (Ctrl+Shift+J) so a session can leave a split view without being closed (#252)
- Fixed connect detection and prompt detection reading the oldest scrollback instead of the visible screen (#253)
- Fixed an expect-rule response being written to the application log in clear text
- Fixed "Move to New Tab" and "Close Connection" in a split pane's context menu doing nothing (#252)
- Fixed a collapsed split leaving its layout behind, which the next split then reused
- Fixed broadcast mirroring keystrokes out of a session that had left the split
- Fixed SFTP being unable to reach a host behind a jump host: mc's sh:// VFS now receives the connection's SSH options through a generated ssh_config behind a PATH wrapper (#255)
- Fixed a jump host picked from the connection list being invisible to every SFTP path; chain resolution moved into rustconn-core::connection::jump_chain
- Fixed rustconn-cli sftp refusing connections whose protocol is SFTP
- Fixed a pre-connect port check running against hosts reachable only through a hand-typed ProxyJump
- Fixed ${password} in an expect-rule response resolving to an empty string: the four built-in placeholders are now supplied from the connection at connection time, and substitution validates for a terminal instead of for a shell, so a password containing shell metacharacters survives (#257)
- Fixed a backslash inside a resolved expect-rule value being reinterpreted as an escape sequence
- Fixed a failed expect-rule substitution typing the literal placeholder into the session; the rule is now skipped with a warning
- Improved prompt watching by replacing three duplicated implementations with window::prompt_autofill::install_login_autofill
- Improved testability by moving prompt matching into rustconn-core::connection::login_prompt
- Improved the file-manager SFTP path, which now warns that it cannot route through a jump host instead of failing silently
- Updated dependencies: ipnet 2.12.0 to 2.12.1, libredox 0.1.18 to 0.1.19
- Documented Automatic Login for Telnet and Serial in the user guide

* Sun Aug 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.11-0
- Version bump to 0.19.11
- Fixed the Homebrew release automation patching only commented-out examples, which left the tap formula pinned to v0.19.6 since that release (#251)
- Fixed KeePassXC group passwords failing to load when the database is password-protected: both group dialogs now pass the stored master password (#250)
- Fixed the snap keyring error naming the exact snap connect command instead of implying the keyring is broken (#249)
- Improved embedded RDP CPU usage for background tabs: the polling loop now skips 15 of every 16 ticks when the drawing area is not mapped
- Improved connection and group listing with list_connections_owned and list_groups_owned, removing the intermediate Vec<&T> at 39 window call sites and in both persist paths
- Improved the readability of setup_ironrdp_polling by extracting its event handling into polling_handlers.rs behind two borrowed context structs
- Improved allocation behaviour in hot paths with with_capacity hints for trash, the group hierarchy index and sidebar filtering
- Improved responsiveness of emptying the trash by moving webkit session directory removal to a background thread
- Removed PackageManager, detect_package_manager and get_system_install_command from the rustconn-core re-exports
- Documented password-manager-service as a manual snap interface, which it has always been

* Sat Aug 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.10-0
- Version bump to 0.19.10
- Added "Session Logs..." to the primary menu and "Session Log..." to a connection's context menu, opening the directory that connection actually writes to (#247)
- Added expansion of a leading ~ in a log path template; a relative template now resolves inside the log directory from Settings (#247)
- Fixed session logging configured on a connection never writing anything: the Logs tab settings had no reader outside the dialog (#247)
- Fixed session logs recording typed passwords in clear text; every written line is now redacted (#247)
- Fixed "Retention (days)" never deleting a file: age-based pruning now also runs when a session log is opened (#247)
- Fixed the "Timestamps" switch doing nothing; it now controls the session transcript layout (#247)
- Fixed a log file that could not be created failing silently; the failure now raises an error toast naming the reason (#247)
- Fixed the KDBX "Use password" and "Use key file" switches only hiding rows without changing which credentials opened the database
- Fixed eight RDP and VNC dropdown labels being untranslated in every language
- Fixed RDP and VNC sessions freezing instead of reconnecting after the computer woke from sleep: both embedded clients now set TCP keepalive and TCP_USER_TIMEOUT (#248)
- Added resume detection so a session frozen by a suspend is dimmed and offered its reconnect banner immediately (#248)
- Fixed picking a key from the SSH agent not restricting which key was offered: the choice is now passed as -i with IdentitiesOnly=yes
- Changed an empty per-connection Log Path to mean the log directory from Settings
- Removed the Encrypted Documents feature, which was never reachable from the user interface
- Removed ProgressDialog, a second unused retry model, three unreachable menu actions and two configuration fields nothing read
- Updated time 0.3.54 to 0.3.55

* Sat Aug 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.9-0
- Version bump to 0.19.9
- Added a three-state RDP audio setting: play on this computer, on the remote computer, or not at all (#245)
- Fixed the RDP audio setting being ignored at connect time, which left every session with audio disabled (#245)
- Fixed custom FreeRDP arguments being dropped silently in embedded mode (#245)
- Fixed the disabled audio backend still advertising volume control (#245)
- Pinned the PulseAudio and ALSA backends in the bundled FreeRDP so it cannot ship without sound (#245)
- Fixed the snap package failing to start because WebKitGTK libraries were missing from the runtime (#244)
- Added a CI check that resolves every snap binary's shared libraries before publishing (#244)
- Fixed RDP through an RD Gateway resolving the target host locally and failing (#246)
- Fixed the RD Gateway tunnel sending an empty user name and a portless endpoint (#246)
- Fixed a failed gateway tunnel stranding the session instead of falling back to FreeRDP (#246)
- Fixed gateway connections to a target port other than 3389 going to the wrong port (#246)
- Fixed .rdp import reading the gateway port from a non-standard field (#246)
- Updated clap 4.6.4 to 4.6.5

* Fri Jul 31 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.8-0
- Version bump to 0.19.8
- Added a setting to open a new session on every double-click (#242)
- Fixed Remote Desktop Manager JSON import aborting on the first entry: ConnectionType is a numeric enum in real exports (#234)
- Fixed RDM import losing usernames, passwords and the folder hierarchy: Url/UserName/nested Credentials and Group paths are now read (#234)
- Fixed Royal TS import skipping every RDP connection: the object is RoyalRDSConnection with RDPPort (#234)
- Fixed Royal TS connections importing without a username: credentials assigned by name, typed inline, or inherited from the folder are now resolved (#234)
- Added support for compressed .rtsz containers and uncompressed .rtsx Royal TS documents (#234)
- Fixed XML entities corrupting imported Royal TS names (#234)
- Fixed Royal TS export writing RoyalRDPConnection, an element Royal TS cannot read
- Unsupported import entries are now reported as skipped with their source type (#234)
- Updated dependencies: hybrid-array 0.4.13→0.4.14, wide 1.5.0→1.6.0

* Thu Jul 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.7-0
- Version bump to 0.19.7
- Fixed double-click on a connection focusing a disconnected tab instead of connecting (#242)
- Fixed Enter in the connection sidebar doing nothing
- Implemented "Restore sessions on startup", which had no effect at all (#243)
- Fixed an unresolvable hostname aborting the connection instead of skipping the probe (#241)
- Added host-side resolution of mDNS .local names inside Flatpak (#241)
- Added ${password} to Custom Command templates, passed via environment, never via a command line (#151)
- Fixed Host, Port, Username and password not being editable for a Custom Command (#151)
- Fixed a password-only connection never caching its resolved credential

* Wed Jul 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.6-0
- Version bump to 0.19.6
- Fixed auxiliary keyring operations using Linux-only secret-tool on macOS
- Added local-only macOS CI, dependency, signing, and bundle audit workflow
- Improved the canonical macOS app and DMG to bundle and relocate 58 non-system dylibs
- Added explicit ad-hoc and Developer ID hardened-runtime signing plus notarization and stapling
- Expanded cargo-deny checks to aarch64 and x86_64 macOS targets
- Synchronized the canonical macOS feature profile across build and packaging paths
- Updated dependencies: displaydoc 0.2.6→0.2.7, toml 1.1.3→1.1.4

* Tue Jul 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.5-0
- Version bump to 0.19.5
- Fixed SSH session dying with "path too long for Unix domain socket" on long hostnames (issue #239)
- Fixed ${variable} placeholders never substituted in a Custom Command template (issue #151)
- Fixed Custom Command leaving a dead terminal tab behind after a one-shot launcher exits
- Fixed Tags field hidden for Custom Command and other Zero Trust connections
- Fixed in-place reconnect breaking a Custom Command line
- Fixed folders could not be nested by drag and drop in the sidebar (issue #237)
- Fixed multi-codepoint emoji icons (ZWJ sequences, flags, keycaps) saved but never drawn
- Improved fallback to a visible icon when the active theme lacks the stored icon name
- Improved localization: new string translated in all 16 languages
- Updated dependencies: socket2 0.5→0.6, aes, clap_complete, event-listener, toml_parser, tray-icon

* Mon Jul 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.4-0
- Version bump to 0.19.4
- Added detachable session windows (issue #236)
- Fixed RDP connection failing when the server only supports Standard RDP Security (issue #235)
- Fixed FreeRDP fallback broken on FreeRDP 3.24/3.25 due to the args-from file: prefix
- Fixed CredSSP logon failures triggering a pointless FreeRDP fallback
- Removed dead external_window module (ExternalWindowManager)
- Improved RDP failure classification moved into rustconn-core
- Improved single code path for building a session's tab content
- Improved localization: new strings translated in all 16 languages

* Thu Jul 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.3-0
- Version bump to 0.19.3
- Added option to hide Welcome tab at startup (issue #232)
- Fixed FreeRDP fallback fails on FreeRDP 3.26+ due to args-from exclusivity (issue #234)
- Fixed RDP clipboard syncing even when disabled in connection settings (issue #233)
- Fixed SSH MPTCP used non-existent TCPMultipath option (issue #231)

* Thu Jul 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.2-0
- Version bump to 0.19.2
- Added Multipath TCP (MPTCP) support for SSH, RDP, and VNC connections
- Fixed VPN connect/disconnect no longer kills healthy SSH sessions

* Tue Jul 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.19.1-0
- Version bump to 0.19.1
- Fixed RDP certificate mismatch causing silent connection failure (exit 255)
- Fixed SSH password auto-fill intermittently stuck on prompt

* Sat Jul 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.12-0
- Version bump to 0.18.12
- Added Graphics Pipeline selector for embedded RDP connections (issue #218)
- Fixed missing mouse cursor on remote Wayland VNC sessions (issue #220)

* Thu Jul 16 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.11-0
- Fixed: Missing mouse cursor on remote Wayland sessions over VNC (#220)
- Fixed: Embedded RDP retry without GFX before FreeRDP fallback (#218)
- Fixed: Nix flake tests no longer run during nix build
- Fixed: Nix flake duplicate CHANGELOG entry merged

* Thu Jul 16 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.10-0
- Added Nix flake for NixOS / Nix users
- Fixed: Embedded RDP to WinServer 2019 AD auth false fallback (#218)
- Fixed: FreeRDP fallback auth failure on single-session servers
- Dependencies: bitflags, clap, ksni, regex, sspi, uuid updated

* Wed Jul 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.9-0
- Security: vault password retrieval returns Zeroizing<String>
- Security: clipboard password wrapped in Zeroizing<String>
- Fixed: pre/post-connect tasks enforce 60s timeout ceiling
- Fixed: keyring save operations have 5s timeout
- Dependencies: FreeRDP 3.28.0 → 3.29.0

* Tue Jul 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.8-0
- Version bump to 0.18.8
- Fixed: Network interface change breaks connections (#217)
- Fixed: Terminal shortcuts after remapping (#216)
- Improved: Captive portal detection, rate limiting, embedded reconnect

* Mon Jul 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.7-0
- Version bump to 0.18.7
- Headless core-cli cleanup: rustconn-core defaults to empty features
- CLI is minimal by default; client-launch and secret-management are opt-in
- System keyring (oo7/macOS Keychain) gated behind system-keyring feature
- NO_COLOR env var handling follows the no-color.org spec
- Updated lockfile: cc 1.2.67, http-body 1.1.0, mio 1.2.2, open 5.4.0, rand 0.9.5, rustls 0.23.42, uuid 1.23.5

* Thu Jul 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.4-0
- Version bump to 0.18.4
- Added SFTP file browser now opens in the login home directory instead of the server root, with an optional SFTP Remote Directory field to pin a path (#212)
- Fixed external viewers (TigerVNC, FreeRDP, remote-viewer) left as zombies when shutdown() ran without the process exiting; they are now reaped
- Improved sidebar bottom toolbar to match the header bar's icon size and spacing
- Improved SFTP home-directory resolution: failed probes are cached, a per-connection SSH agent socket is honoured, and keepalives stop a stalled probe pinning the worker
- Dependency updates: libadwaita 0.9.1 -> 0.9.2 (pin lifted), plus der, inotify, regex, regex-automata, zerocopy, zerocopy-derive, zlib-rs patch bumps

* Thu Jul 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.3-0
- Version bump to 0.18.3
- Added external-session tracking for VNC/RDP/SPICE external-viewer sessions: process registry + shared poll timer, sidebar external-viewer emblem, Disconnect / Stop tracking context menu, split-membership marker, smart double-click
- Fixed VNC/RDP/SPICE External Window mode leaving a dead notebook tab; the session is surfaced in the sidebar instead (#209)
- Fixed Telnet connections stuck on the Vault password source (#210)
- Improved orthogonal (shape + icon, color-independent) sidebar state indicators
- Dependency updates: bytes 1.12.1, memchr 2.8.3

* Wed Jul 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.2-0
- Version bump to 0.18.2
- SPICE unix socket connections (spice+unix://) with Browse button
- Compact interface: primary-menu toggle + Ctrl+Shift+D shortcut, automatic mode on small windows
- Compact mode extended to monitoring bar, split panels, and playback toolbar
- Fixed SPICE CA-certificate Browse button (was wired to no handler)
- Fixed CLI/GUI SPICE viewer USB-redirection flag divergence
- Fixed compact mode inflating the header/banner area
- FreeRDP (Flatpak) updated 3.27.1 -> 3.28.0
- Dependency updates: zbus 5.17, zvariant 5.13

* Tue Jul 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.1-0
- Version bump to 0.18.1
- Split view generalized to embedded RDP/VNC/SPICE tabs
- Embedded viewers adapt toolbar/resolution to narrow panels
- Fixed split-owner tab close stranding guest sessions
- Fixed embedded RDP small-window scaling, blank-after-unsplit, and resize loop
- Fixed clicking on embedded panel in split not passing mouse events
- Fixed SSH ProxyCommand parallel connections failing with "Permission denied"
- Fixed workspace restore skipping RDP/VNC/SPICE connections
- Fixed workspace split restore for async connections, Local Shell, multi-panel layouts
- Updated dependencies: cc, crossbeam-*, inotify, jobserver, lzma-rust2, num-bigint, zerocopy

* Sun Jul 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.18.0-0
- Added a Native (full HiDPI) Display Scale option for embedded RDP/VNC — a "retina" mode that follows the live display scale, alongside Auto and 125–400% (#207)
- Fixed embedded VNC showing noise on Tight/JPEG rectangles — the client now decodes JPEG to BGRA and re-enables the Tight encoding
- Fixed embedded VNC leaving stale regions after a server-side scroll or window move — CopyRect is mirrored into the Cairo-backed buffer
- Fixed the RDP display scale being lost on dynamic resize, and the HiDPI cursor rendering half-missing and mis-sized (#207)
- Fixed several UI strings never being translated because their \u{…} escapes leaked into the message catalog; typographic strings now localise correctly
- Changed operation-result feedback to non-blocking toasts, and a secret-save failure to a blocking dialog to prevent silent credential loss
- Improved performance — fewer allocations in search results, removed redundant per-frame VNC/RDP buffer copies, no per-keystroke connection cloning
- Removed the abandoned native embedded SPICE experiment, an unused KeePassXC browser-integration backend, a parallel tracing-init subsystem, and dead render buffers / Wayland placeholders
- Updated dependencies — cpal 0.18, muda 0.19, tray-icon 0.24

* Sat Jul 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.10-0
- Fixed embedded RDP/VNC requesting a scale-inflated resolution on HiDPI displays — the remote desktop is now requested at the widget's logical size instead of device pixels, cutting HiDPI bandwidth roughly 4× at 2× scale; explicit Display Scale values still request a higher resolution for sharpness
- Fixed embedded SPICE showing a black, unresponsive screen by default — spice-embedded is no longer a default feature; SPICE uses the external viewer (opt in with --features spice-embedded)
- Fixed embedded VNC rendering garbage against TightVNC/TigerVNC — the Tight encoding is removed from the defaults; ZRLE, CopyRect and Raw remain
- Fixed VNC input momentarily stalling the UI — commands are now sent non-blocking on the GTK main thread
- Improved embedded RDP frame handling — removed a redundant per-frame buffer copy on the IronRDP path (~33 MB per frame at 4K)
- Improved sidebar search — result lookup is now O(1) instead of O(n) per hit
- Removed a dead multi-monitor detection placeholder; wrapped remaining user-facing strings for translation; dropped the unused futures dependency
* Fri Jul 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.9-0
- Fixed SSH multi-hop password chains still crashing when a bastion's host key is unknown — every hop authenticating via forced SSH_ASKPASS now sets StrictHostKeyChecking=accept-new, so a first-seen host-key prompt is no longer routed to the password helper; a changed key is still rejected, preserving MITM protection (#203)
- Fixed the embedded RDP first frame being blurry and never sharpening — the desktop is re-requested at the drawing area's real size over MS-RDPEDISP once layout settles, so the first real frame arrives at a 1:1 pixel map (#206)
- Fixed the embedded RDP initial snap causing a visible connect to reconnect flicker (and occasional connection resets) — the snap now runs only when the DisplayControlReady event confirms the channel is negotiated and resizes smoothly over MS-RDPEDISP; it is never forced on a timer, so a slow server no longer triggers a full reconnect. If the server never negotiates Display Control the frame is simply scaled to fit (#206)
- Fixed a stale seam/line left on the embedded RDP screen after a resolution change — the client now sends a full-desktop Refresh Rect PDU on every resize so the server repaints the whole screen instead of leaving an untouched strip with its old fill (#206)
- Fixed over-conservative embedded RDP resolution rounding — dimensions are rounded to the minimum the protocol requires (both forced even) and clamped to 7680x4320, so a resize on a >4K display is no longer silently rejected

* Fri Jul 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.8-0
- Fixed nested groups losing their parent when importing an Asbru-CM config with three or more group levels — the topological group sort now tracks already-sorted IDs in a dedicated set instead of a map populated later, so arbitrarily deep hierarchies are preserved deterministically on every import (#205)
- Fixed a too-large minimum window width in some locales (notably German) that prevented tiling or resizing the window narrow — the runtime width measurement now collapses the sidebar first, as the narrow layout tier does, so localized sidebar labels no longer inflate the minimum (#204)
- Fixed the welcome-screen hint holding the window wider in verbose locales — the hint now wraps instead of reporting its full translated width (#204)
- Dependencies: updated arrayvec 0.7.7→0.7.8, num-bigint 0.4.6→0.4.7

* Thu Jul 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.7-0
- Fixed narrow-window layout — window controls no longer vanish when narrow, the window shrinks smoothly to a measured minimum, non-essential header buttons are shed and the sidebar auto-hides, and the welcome screen reflows its columns instead of wrapping shortcut labels character-by-character (#204)
- Fixed SSH multi-hop password chain — only one bastion received a password; entry bastions in nested ProxyCommand now get their own per-hop SSH_ASKPASS helper with indexed env vars (#203)
- Fixed Snap build failing on Launchpad with Snapcraft 9.0 — switched from plugin: rust to plugin: nil with an explicit rustup install in the rust-deps part
- Security: updated quick-xml 0.39.4→0.41.0 to close RUSTSEC-2026-0194 and RUSTSEC-2026-0195 — crafted XML could trigger unbounded allocation via namespace/attribute flooding on the RoyalTS/libvirt import paths
- Dependencies: updated inotify-sys 0.1.6→0.1.7, rand 0.10.1→0.10.2

* Wed Jul 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.6-0
- Fixed RDP sessions still aborting on resize — RustConn no longer requests bulk (MPPC/NCRUSH/XCRUSH) compression at all, matching the ironrdp-client default, so the server never sends compressed FastPath updates that desynchronised across a Deactivation-Reactivation Sequence (#200)
- Fixed Saving Preferences wiping persisted window/sidebar state — window size/maximized, expanded sidebar groups, and search history are now preserved instead of reset to defaults (#202)
- Fixed credentials being silently lost when the system keyring is unavailable — RustConn probes real backend availability, raises an actionable dialog pointing to Settings → Secrets, and falls back to the new encrypted-file store (#201)
- Added: window now remembers its maximized state across restarts (#202)
- Added an application-managed encrypted-file secret backend (AES-256-GCM with an Argon2id-derived key) for hosts without a working system keyring
- Added proactive keyring availability surfacing at startup and in Settings → Secrets
- Changed: the system keyring path migrated to the in-process oo7 client on Linux/BSD, removing the bundled libsecret/secret-tool from the Flatpak manifests; macOS keeps using the system Keychain
- Dependencies: updated aws-lc-rs, aws-lc-sys, clap_complete, inotify-sys, libredox, rustls-pki-types, time, and zlib-rs to latest compatible releases

* Tue Jun 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.5-0
- Fixed embedded RDP sessions aborting when resized — the reactivation handler now rebuilds a fresh decompressor for the negotiated compression type (RDP4/5/6/6.1), so compressed FastPath updates keep decoding after a Deactivation-Reactivation Sequence (#200)
- Fixed RDP to GNOME Remote Desktop dead-ending — the protocol-incompatibility detector now matches the actual error wrapper and the IronRDP "invalid state" bug signature, so these servers transparently fall back to the external FreeRDP client (#199)
- Fixed the native arm64 snap link step — the build now prepends the SDK arch-triplet lib dir to the rustc link search path so both halves of pango resolve from the SDK (#198)
- Fixed Variable password auto-login on network equipment — detection now reads the line under the cursor and matches via a pure looks_like_password_prompt helper, with an idle re-check for the prompt-render race (#194)
- Fixed jump host authenticating with its own Variable/Vault password, delivered out-of-band via SSH_ASKPASS so the target password never leaks to the bastion prompt (#191)
- Added a "Send terminal control shortcuts to the session" setting so readline chords (Ctrl+F/P/N/W/H/M/I) reach the focused terminal or embedded RDP/VNC/SPICE viewer instead of the app accelerators (#197)
- Added a native arm64 (aarch64) snap build alongside amd64
- Changed: refreshed the gtk4-rs stack and other Cargo dependencies to their latest compatible patch releases; dropped the unused pathdiff

* Sat Jun 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.4-0
- Fixed RDP vault login sending the correct domain — when credentials came from the secret vault, the domain field was passed as an empty string instead of the configured value, causing NLA/CredSSP to reject DOMAIN\user logins with STATUS_LOGON_FAILURE; the vault path now falls back to the connection's saved domain (#188)
- Fixed Variable password auto-login on network equipment — the password auto-fill relied solely on VTE's contents-changed signal, which does not fire reliably for SSH password prompts in no-echo mode with cursor-positioning escapes; detection now also subscribes to cursor-moved (#194)
- Changed: CUPS printer redirection forwards all local queues — the embedded IronRDP printer channel previously announced a single dummy "RustConn" printer; it now enumerates all local CUPS queues (or a configured subset via with_printers) and registers each as its own redirected printer, routing print jobs back to the correct local queue (#192)

* Fri Jun 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.3-0
- Fixed switching GNOME workspaces with Super+digit breaking RDP keyboard input — the compositor grabbed the Super chord before its key-release reached the widget, so the embedded session treated Super as stuck down until a reconnect; held keys are now released when the widget loses focus (#193)
- Fixed RD Gateway connections with FreeRDP 3.x — the launcher emitted the removed 2.x aliases /g: /gu: /gp:, which 3.x rejects; it now builds the unified /gateway:g:HOST:PORT option and reuses the session credentials (#187)
- Fixed multi-hop (double) jump hosts in Flatpak — each hop now gets its own nested ProxyCommand so it inherits the identity key and Flatpak known_hosts (terminal SSH, RDP/VNC/SPICE tunnels, monitoring probe) (#191 follow-up)
- Fixed multi-hop jump host order outside Flatpak — the -J hop list is now reversed to match OpenSSH's client-first order, so chains of three or more bastions connect; single-bastion connections are unaffected
- Added RDP printer redirection: a "Printer Redirection" toggle maps the local printer into the session (issue #192). The embedded IronRDP client announces a virtual PostScript printer over RDPDR and forwards print jobs to the local CUPS spooler (lp) off the session thread; the external xfreerdp3 client passes /printer. Available in the GUI, the CLI (--printer), and imported from .rdp files (redirectprinters)
- Changed: external RDP now prefers the maintained SDL3 client (sdl-freerdp3) for RD Gateway, RemoteApp, and IronRDP fallback launches; embedded mode still uses wlfreerdp where present

* Thu Jun 25 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.2-0
- Security: the password generator's Copy now auto-clears the clipboard after 30 seconds (only if it still holds that password)
- Security: the auto-login SSH password is wrapped in Zeroizing so plaintext is wiped right after it is handed to VTE
- Security: fixed an SSH tunnel askpass file race by adding a per-tunnel UUID to the helper script filename
- Fixed SSH jump host authenticating with the target's password instead of its own; the bastion now uses its own saved password (#191)
- Fixed RDP dynamic resize requesting sub-640x480 desktops; RD Gateway password now sent (/gp:) for same-account gateways via a single-use 0600 args file; shared-folder names with commas no longer corrupt drive redirection; multilingual SSH password-prompt detection on reconnect
- Added Simple Sync — bidirectional multi-device sync of connections, groups (full create/update/delete), templates, snippets, and non-secret variables via full-sync.rcn with UUID merge and deletion tombstones
- Added SSH config import following Include directives (globs, ~/.ssh relative paths, 16-level recursion cap, each file parsed once)
- Changed: tab groups persist in workspaces; jump-host / SSH-args resolution deduplicated; dynamic-connection IDs now use stable UUID v5
- Updated uuid 1.23.3->1.23.4 and the wasm-bindgen/js-sys/web-sys ecosystem

* Wed Jun 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.1-0
- Added a WinBox connection preset (Remote Desktop category) for MikroTik RouterOS management (#190)
- Added native PKCS#11 / YubiKey SSH authentication via a "PKCS#11 Provider" field, also imported from ~/.ssh/config and injected into ProxyJump hops (#189)
- Fixed Flatpak Generic commands failing with "Failed to start command: script" on hosts without a reachable script binary, and GUI tools (e.g. WinBox) not launching (#190)
- Internal: removed the dead VNC FFI stub, archived-spec traceability comments, and unused performance scaffolding (~1900 LOC)
- Updated chacha20 0.10.0->0.10.1

* Tue Jun 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.17.0-0
- Packaging (openSUSE): pin the cargo linker to gcc in %%prep to fix "linker `clang` not found" — the bare /usr/bin/clang symlink is not reliably present in the OBS build root
- Security: kubectl and Zero Trust Generic sessions now spawn argv directly instead of via sh -c, preventing shell-metacharacter command injection from imported/untrusted configs
- Security: removed the obsolete legacy XOR credential fallback (only AES-256-GCM credentials are read)
- Security: documented the machine-key threat model and the Passbolt passphrase Known Issue in SECURITY.md
- Security: wrap transient Bitwarden/KeePassXC serialized buffers in Zeroizing
- Added workspace split-layout restore on Open
- Improved terminal highlight rendering (pre-parsed colours, allocation-free hot path) and connection sort (cached lowercase keys)
- Converted the embedded-RDP autotype dialog to adw::Dialog; header-bar icon buttons now meet the 44x44 minimum tap target
- Build: narrowed the tokio feature set from "full" to the features used
- Updated rustls 0.23.40->0.23.41

* Mon Jun 22 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.13-0
- Added RDP round-trip time (latency) display — embedded IronRDP sessions show RTT in the toolbar when the server reports network characteristics via the Auto-Detect PDU; the Echo virtual channel is also registered
- Dynamic RDP resolution change now works in embedded mode — the Display Control channel is now registered, so window resizes no longer force a full reconnect on servers that support it
- Updated ironrdp 0.15->0.16 (session, dvc, displaycontrol, echo) plus minor crates (quote, time, zlib-rs)

* Sun Jun 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.12-0
- Added workspace profiles — save and restore named sets of connections
- Added built-in port knocking — TCP/UDP knock sequences before connecting
- Added fwknop SPA configuration model
- Integrated port knock into the pre-connect chain
- Added port knock sequence field in Advanced connection editor

* Sat Jun 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.11-0
- Fixed the connection wizard's "Zero Trust" card showing only a custom-command field instead of the provider list — it now restores the full provider picker (AWS SSM, GCP IAP, Azure, Cloudflare, Teleport, Tailscale, Boundary, Hoop.dev) and defaults to AWS Session Manager, like the Advanced editor
- Fixed the RDP Mouse Jiggler never actually running in Embedded (IronRDP) mode (#185) — the timer was only ever armed from set_state, which embedded connections bypass, so neither the mouse-move nor the Scroll Lock keep-alive was ever sent; it is now armed directly from the embedded connection events
- Fixed External RDP (sdl-freerdp) ignoring its sdl-freerdp.json in the Flatpak build (#183) — the bundled FreeRDP had no JSON backend, so WinPR silently discarded the config and its SDL hotkeys could not be remapped; a static cJSON module is now built ahead of FreeRDP
- Fixed RDP connections created through the New Connection wizard never storing the typed password (#188) — they were created with no usable credential, causing an immediate NLA authentication failure; the wizard now persists the password to the vault, mirroring the full editor
- Fixed RDP through an RD Gateway rendering a broken/black session in embedded mode (#187) — gateway connections now go directly to the external client, which wires up gateway routing, instead of falling through to embedded wlfreerdp which never emits the gateway arguments
- The Advanced connection editor now has a distinct "New Connection (Advanced)" window title through every entry point, including the wizard's Advanced hand-off
- Updated bundled dependencies — cJSON (Flatpak) 1.7.18->1.7.19, arrayvec 0.7.6->0.7.7

* Fri Jun 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.10-0
- Fixed RDP Mouse Jiggler not preventing the remote desktop from locking (#185) — in Embedded (IronRDP) mode the jiggler only moved the mouse, which keeps the session alive but does not reset the Windows workstation lock timer; each tick now also taps Scroll Lock (a no-op, state-preserving keystroke) so unattended desktops stay unlocked
- Documented that the Mouse Jiggler works in Embedded mode only (the External FreeRDP client has no input channel from RustConn)
- Updated cc 1.2.64->1.2.65
- FreeRDP (Flatpak) 3.27.0->3.27.1

* Fri Jun 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.9-0
- Fixed RDP Quick Actions and shell launchers typing wrong characters on non-QWERTY remote keyboard layouts (#184) — Run-dialog commands and the PowerShell/CMD launchers are now sent via layout-independent Unicode keyboard events instead of hard-coded US-QWERTY scancodes
- Internal cleanup — removed the dead ad-hoc broadcast controller, the unused virtual-scroll tuning API and protocol-layout builder setters, and stale dead_code overrides; corrected stale doc comments
- Updated bitvec 1.0.1->1.1.1

* Thu Jun 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.8-0
- Fixed KeePassXC not being detected in Flatpak ("keepassxc-cli not found") (#182) — detection and all KDBX operations now resolve and run the host binary via flatpak-spawn --host, so the host's KeePassXC is found and piped database/entry passwords reach it
- Fixed KDBX status text overflowing the row (#182) — the status label now ellipsizes at a capped width and shows the full text as a tooltip on hover
- Fixed the Settings → Interface theme segmented control not reflecting the saved colour scheme on libadwaita >= 1.7 builds — the toggle group is now held in its wrapper box and the loader sets the active segment from the saved scheme
- Documented the external FreeRDP SDL client keyboard shortcuts (Right Shift hotkeys) and where to place sdl-freerdp.json for the Flatpak build (#183)
- Updated dependencies: ironrdp-graphics 0.8.0->0.8.1, ironrdp-rdpsnd 0.8.0->0.8.1, bytes 1.11.1->1.12.0, crypto-bigint 0.7.3->0.7.4, getrandom 0.4.2->0.4.3, syn 2.0.117->2.0.118

* Tue Jun 16 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.7-0
- Fixed sidebar right-click menu rows rendering invisible under KDE / the Breeze GTK theme (#181) — the custom popover now pins its colours to the libadwaita popover palette so the menu rows stay legible under any GTK theme
- Fixed the smart-folder right-click menus (folder actions and connections inside a smart folder) sharing the same invisible-rows defect — they now reuse the same popover styling; the destructive Delete keeps its red accent
- Updated bundled Flatpak components: FreeRDP 3.26.0->3.27.0, fast_float 8.0.2->8.2.10

* Mon Jun 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.6-0
- Fixed Activity Monitor doing nothing on most connections and the per-tab "Monitor" menu stuck on Off (#180) — monitoring is wired from a single session-creation choke point, covering every terminal protocol and connect path (sidebar, command palette, cluster) and both synchronous and port-checked connections; sessions register even when Off so the tab menu can cycle Off -> Activity -> Silence live, and in-place reconnect re-arms monitoring
- Fixed silence notification reporting the wrong connection name with several monitored tabs open — name is now resolved per session
- Updated h2 0.4.14->0.4.15

* Sun Jun 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.5-0
- Fixed external FreeRDP client closing immediately with no explanation (#177 follow-up) — stderr captured and forwarded to the log; startup watchdog (~3s) detects an immediate exit
- Fixed wrong default secret backend on macOS — fresh install defaults to the system Keychain instead of the unavailable libsecret
- Fixed misleading "not installed" message for any terminal spawn failure on macOS — only a genuine missing executable uses that wording
- Skipped the Linux dark-theme workaround on macOS, where it fought the system NSAppearance
- Suppressed the harmless CSS theme-parser warning flood (libadwaita >= 1.9 vs GTK4 parser)
- macOS Keychain: secret bytes zeroized on a UTF-8 decode failure
- Updated yuv 0.8.15->0.8.16

* Sun Jun 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.4-0
- Fixed MobaXterm import/export losing nested folder structure (#178) — SubRep paths rebuild the full folder tree and round-trip correctly
- Fixed SecureCRT export mangling folders nested 3+ levels deep (#178) — paths built by walking the parent chain; empty intermediate folders preserved
- Fixed Asbru-CM export dropping parent links on deep hierarchies (#178) — group UUID map built up front so nesting survives any group order
- Updated time 0.3.47->0.3.49, time-core 0.1.8->0.1.9, time-macros 0.2.27->0.2.29

* Sat Jun 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.3-0
- Added RDP "Fit resolution to window" toolbar button — re-requests session resolution to match the window
- Added error details in Connection History for failed connections (the toast is transient)
- Fixed failed connections missing from history — port-check timeouts now recorded for all protocols (SSH, RDP, VNC, SPICE, Telnet, MOSH, SFTP)
- Fixed RDP connects but the desktop never appears (#177) — first-frame watchdog falls back to external FreeRDP for GFX/H.264-only servers
- Updated openssl 0.10.80->0.10.81, zeroize 1.8.2->1.9.0, wasm-bindgen 0.2.123->0.2.125

* Sat Jun 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.2-0
- GNOME HIG follow-up audit — critical errors as blocking alert dialogs, destructive button styling removed, DnD indicators use accent color
- Dead code cleanup — removed unused ContainerState, is_split/is_welcome, load_variable_from_vault, stale #[allow(dead_code)]
- Fixed F10 opening application menu in keyboard passthrough mode — primary flag dropped during passthrough
- Fixed Ctrl+T (SSH Tunnel Manager) ignoring passthrough and not customizable — now a regular keybinding
- Updated block-buffer 0.12.0->0.12.1, cc 1.2.63->1.2.64, memchr 2.8.1->2.8.2, smallvec 1.15.1->1.15.2, yuv 0.8.14->0.8.15

* Fri Jun 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.1-0
- Settings dialog GNOME HIG pass — secret fields to PasswordEntryRow, highlight-rules editor rebuilt, rows activatable, Reset All confirmation, restore dialog, backup/restore failures shown
- Fixed Settings dialog taking 5+ seconds to appear with Bitwarden backend (flatpak)
- Fixed UI froze for seconds after startup with Bitwarden (flatpak)
- Fixed sidebar context menu dismissed on deeply nested rows (KDE Plasma, #157)

* Thu Jun 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.16.0-0
- Added batch edit for multi-selected connections — change group, tags, or icon in one pass with undo
- Added notes badge in the sidebar — connections with description show document-edit-symbolic badge
- Added search matches connection notes (weight below name/host/tags)
- Added Windows (WSL2) guide — step-by-step setup in docs/WSL.md (#137)
- Structured validation errors in core — ValidationError enum with thiserror
- RDP catch_unwind wrapper kept for 0.16 (ironrdp 0.15 still may panic on malformed PDUs)
- Fixed sidebar context menu failing to open on KDE Plasma (#157)
- Internal: dialogs/connection/dialog.rs split into 7 submodules
- Security: RDP/SPICE client Debug output leak regression-tested
- New property tests for shell_escape and smart_folder

* Thu Jun 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.14-0
- External RDP/VNC sessions no longer freeze the window for 1.5s on connect — non-blocking spawn with 250ms poll
- Tray messages are now event-driven instead of polled (async-channel)
- Secret backend detection in Settings is parallel and cached (30s)
- Connection history writes are debounced (2s) and off the main thread
- One suggested action per dialog (GNOME HIG)
- Added async-channel 2.5.0
- Updated crypto-primes 0.7.1 -> 0.7.2

* Wed Jun 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.13-0
- Added Menu key / Shift+F10 to open the sidebar context menu for the selected row — keyboard fallback where right-click on nested rows is unreliable (#157)
- Added confirmation before closing with open session tabs (window close button and Ctrl+Q share one dialog; skipped with minimize-to-tray)
- Added a recording indicator (red dot) in the sidebar while any session of a connection is being recorded
- Added import duplicate handling — Cancel / Skip Duplicates / Import All instead of silently creating renamed copies
- Added a persistent cloud-sync failure banner (manual Sync Now and background auto-export); transient toasts kept for success only
- Added touch long-press to open the sidebar context menu
- Improved context-menu keyboard navigation and screen-reader roles, error message wording (GNOME HIG), and 44x44 px sidebar tap targets
- Fixed sidebar context menu not opening for rows nested deeper than the root level on some systems (KDE Plasma) (#157)
- Fixed crash (SIGSEGV) in pango when opening a new SSH tab or on screen unlock — refresh VTE fonts on fontconfig change, defer child-exited work to idle (#171)
- Updated crypto-primes 0.7.0 -> 0.7.1, ksni 0.3.4 -> 0.3.5, regex 1.12.3 -> 1.12.4, zerocopy 0.8.50 -> 0.8.52

* Tue Jun 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.12-0
- Fixed macOS SSH password authentication always failing with "Permission denied" — native PTY child now claims the slave PTY as its controlling terminal (setsid + TIOCSCTTY) (#175)
- Added rustconn-pty-sys crate to isolate the controlling-terminal FFI (pre_exec) so the main crates keep unsafe_code = "forbid"
- Updated uuid 1.23.2 -> 1.23.3 and wasm-bindgen 0.2.122 -> 0.2.123 (with related js-sys, web-sys, wasm-bindgen-futures)

* Sun Jun 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.11-0
- Fixed keybinding recorder still not registering keystrokes on Flatpak — dedicated modal capture dialog (#170, #167)
- Fixed keybinding overrides not displayed in Settings after reopening or restart (#170)
- Fixed Snap package still failing to start on Ubuntu 26.04 — core24 base with gnome extension (#174)
- Changed keybinding recorder to store shortcuts in a layout-independent (Latin) form (#170)
- Changed Snap base core26 -> core24 (GNOME 46 / libadwaita 1.5, without adw-1-8); Snap CI installs Snapcraft from latest/stable

* Fri Jun 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.10-0
- Fixed keybinding overrides not displayed correctly after reopening Settings (#170)
- Fixed keybinding conflict detection ignoring modifier order
- Fixed Snap package failing to start on Ubuntu 26.04 (AppArmor error) (#174)
- Updated bitflags 2.12.1 -> 2.13.0

* Fri Jun 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.9-0
- Lazy init secret backends — only preferred backend initialized at startup
- KeePass keyring failure toast at startup when password not loaded
- Connection wizard: ComboRow model lazy init eliminates auth method flash
- Fixed KeePass vault credentials not resolved on Flatpak after restart (#170)
- Fixed crash (SIGSEGV) when opening new SSH tab or on screen lock/unlock (#171)
- Fixed connection wizard auth method label overflow — ComboRow (#169)
- Fixed Telnet connection not closed when closing the tab (#172)
- Fixed 1Password/Passbolt credentials not passed in vault entry lookups
- Fixed connection wizard redundant Method dropdown for non-SSH protocols

* Thu Jun 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.8-0
- Fixed keybinding reassignment not registering keystrokes — recorder
  moves focus to parent ActionRow and disables PreferencesDialog search
- Fixed sidebar right-click context menu not appearing for hosts in groups
- Fixed secret variable with vault entry name writing duplicate to vault
- Fixed sidebar status icon size inconsistent with custom icons
- Variable dialog: vault entry UX hints — placeholder and tooltip
- Updated: chrono 0.4.44→0.4.45, log 0.4.31→0.4.32, yoke 0.8.2→0.8.3

* Wed Jun 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.7-0
- Variable password source: discoverability — subtitle hint and "+"
  button to open Variables manager directly from connection dialog
- Variable password source: custom vault entry name — reference existing
  vault entries by name instead of default rustconn/var/{name} key
- Fixed Proxmox SPICE inline PEM CA certificate now saved automatically
  on import from .vv file
- Fixed keybinding reassignment not working — accelerators suspended
  during recording, EventControllerKey uses Capture phase

* Tue Jun 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.6-0
- VNC: new "Accept Certificate" toggle for VeNCrypt servers with
  self-signed TLS certificates; CLI --ignore-certificate for VNC
- Fixed Welcome screen "Remote host monitoring" icon missing on macOS
- Fixed sidebar right-click context menu not opening for nested items
- Updated: bitflags 2.11.1→2.12.1, log 0.4.30→0.4.31,
  lzma-rust2 0.16.2→0.16.4; removed sha2 0.10.9
- Flathub: inetutils 2.7→2.8

* Mon Jun 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.5-0
- IronRDP 0.14→0.15: bulk compression, slow-path rendering, RemoteApp
  alternate_shell, multitransport dispatch, pixel format fix
- macOS: fixed passwords not saving to Keychain (wrong backend dispatch)
- macOS: fixed tray icon missing when launched from .app bundle
- macOS: fixed AWS SSM "session-manager-plugin not found"
- Compact mode: denser sidebar, toolbar, search bar, popover menus
- Compact mode enabled by default on macOS for new installations
- Hamburger menu restructured: Tools and Sessions submenus
- Upgraded: ironrdp 0.14→0.15 (+ ironrdp-bulk 0.1)
- Updated: inotify 0.11.2, ironrdp-tls 0.2.1, rustls-native-certs 0.8.4,
  unicode-segmentation 1.13.3

* Sun May 31 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.4-0
- Fixed macOS UI hang when editing connection with broken/throttled ssh-agent (#163)
- SSH agent probe now runs asynchronously with a 5-second timeout

* Sat May 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.3-0
- Snap base bumped to core26 (Ubuntu 26.04 / GNOME 50 / libadwaita 1.8)
- Removed system-files plug; external CLIs download on demand inside sandbox
- Components dialog now works in both snap and Flatpak
- Added is_sandboxed() predicate unifying snap/Flatpak CLI logic
- Fixed broken Ukrainian translation; updated all 16 language catalogs
- Dependencies: hyper 1.10.1, uuid 1.23.2, zbus 5.16.0, zerocopy 0.8.50, zvariant 5.12.0

* Fri May 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.2-0
- Corrected misleading copy-pasted #[allow]/#[expect] reasons in rustconn-core and property tests; lints that fire now use #[expect]
- Removed dead notify_tx field and its #[allow(dead_code)] from DirectoryWatcher
- rustconn-cli update: replaced .position(...).unwrap() with a CliError instead of panicking
- Shortcuts help dialog now lists Ctrl+T, F10, Ctrl+W and font-zoom shortcuts; added a test guarding against keybinding-registry drift
- Docs: fixed Create Group shortcut (Ctrl+Shift+G), removed non-existent Ctrl+K, added Ctrl+Shift+B

* Fri May 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.1-0
- Flatpak language switch fix: relocate translations to /app/share/rustconn/locale/ to bypass GNOME Locale extension subset split (#158)

* Wed May 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.15.0-0
- Version bump to 0.15.0 — quality pass release
- RDP RemoteApp: closed /p: cmdline leak via single-use args file in $XDG_RUNTIME_DIR
- Migrated ~350 #[allow] overrides to #[expect(reason = "...")]; dropped ~50 stale ones
- Manual Debug impls for all secret backends with leak-protection tests
- # Errors documentation on every public CLI command function
- Settings-save failures now surface a toast instead of being dropped silently
- EntryRowBuilder requires pre-translated titles so xgettext catches every UI label
- GUI spacing follows GNOME HIG steps (6/12/18/24 px) consistently

* Wed May 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.10-0
- Version bump to 0.14.10
- Hardened secret handling: SecretString in vault save signatures
- Backend deserializers wrap passwords in SecretString immediately
- Removed password_len from Bitwarden unlock log
- F10 opens primary menu (GNOME HIG)
- Graceful exit on Tokio runtime failure
- PasswordGenerator surfaces RNG errors as RngError
- Named timeout constants for downloads and vault operations

* Tue May 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.9-0
- Version bump to 0.14.9
- Added Server Manager quick action in RDP admin tools menu
- Fixed split view and RemoteApp issues

* Tue May 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.8-0
- Split-view broadcast toggle in header bar (#160)
- Compact interface mode for reduced chrome (#157)
- Fixed broadcast mode — rewired around split view (#160)
- Fixed broadcast toggle visibility after Select Tab placement (#160)
- Fixed broadcast doubling typed characters in split panels (#160)
- Fixed language change in Flatpak (#158)
- Improved tray icon visibility on dark panels (#157)

* Mon May 25 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.7-0
- Version bump to 0.14.7
- Added Visual Tunnel Builder
- Added Keyboard passthrough mode

* Sat May 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.6-0
- Version bump to 0.14.6
- Variables dialog: collapsible rows, duplicate name validation
- RDP toolbar: Registry Editor and Device Manager replace PowerShell/CMD
- RDP scripts: instant clipboard paste
- Snippet delivery mode

* Fri May 22 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.5-0
- Version bump to 0.14.5
- All dialogs migrated to adw::Dialog
- Edit Group dialog redesigned with 5 tabs
- RDP Scripts via clipboard-paste
- Snippet target platform
- Quick Connect theme fix (#156)

* Wed May 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.4-1
- CLI: history, pin/unpin, tag, move, monitor commands — full connection management
- CLI: import --auto / --dry-run — auto-detect sources and preview imports
- CLI: export --csv-delimiter, --csv-fields — customize CSV export format
- CLI: add/update — full GUI parity for SSH, RDP, VNC, SPICE, MOSH, Serial fields
- Config file locking — exclusive advisory lock (fs2) on write; GUI + CLI no longer conflict
- SSH agent: add_key() accepts &SecretString — intermediate strings wrapped in Zeroizing
- Quick Connect: history persisted across sessions (up to 15 entries, no passwords)
- RDP Quick Actions: 3 new Windows admin tools (diskmgmt.msc, resmon, compmgmt.msc)
- Settings: Azure/gcloud/OCI CLI not detected in Flatpak — env vars now passed through
- Command Palette: fixed shortcut display Ctrl+Shift+N → Ctrl+Shift+G

* Wed May 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.3-1
- Settings: removed duplicate group titles above collapsible sections
- CLI: secret set --password wrapped in Zeroizing immediately, added --password-stdin
- External window: migrated to libadwaita (adw::ApplicationWindow + ToolbarView)
- Settings: collapsible sections (GNOME HIG) for Terminal, Interface, and Edit Connection
- Settings: credential storage as a 3-state ComboRow for all secret backends
- Settings UI: 25 toggles converted from CheckButton to AdwSwitchRow (GNOME HIG)
- Settings dialog field types unified to adw::SwitchRow

* Tue May 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.2-1
- CLI: fix `add --protocol web` port=0 error
- CLI: add SecureCRT export/import format
- CSV import: reject invalid port values instead of silent fallback
- Security: eliminate plain String intermediates for keyring passwords
- Fix tooltip showing wrong shortcut for New Group
- i18n: localize validation messages, Ctrl+Alt+Del labels, OK button

* Mon May 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.1-0
- Update to version 0.14.1
- [Added] Predefined connection templates — 20 built-in templates for common
  CLI tools (RustDesk, Docker, Podman, LXC, Incus, Distrobox, Virsh, Proxmox,
  IPMI, Picocom, WireGuard, Teleport, Ansible, and more) with emoji icons
- [Added] Template grid in Connection Wizard — Custom Command mode shows
  template buttons; user templates first, predefined fill remaining;
  "More…" popover with all templates by category
- [Added] Template icon field — templates support custom icon (emoji or GTK
  icon name); inherited by connections
- [Added] Per-connection "Skip port check" toggle
- [Fixed] "Use Template" freezes UI
- [Fixed] RDP Gateway: "Host unreachable" before connection
- [Fixed] Highlight overlay: colored underlines persisted after clear

* Mon May 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.14.0-0
- Update to version 0.14.0
- [Added] Connection Wizard (Ctrl+N) — step-by-step dialog for creating
  connections with 4-column protocol grid, adaptive fields, auth/appearance
- [Added] Quick Connect runtime history — last 15 sessions with filtering
- [Added] Duplicate via Wizard — clone and modify existing connections
- [Fixed] Wizard: Zero Trust provider fields, Mosh port, Serial baud rate
- [Changed] Ctrl+N opens Wizard; Ctrl+Shift+N opens full dialog
- [Changed] Highlight Rules collapsed into ExpanderRow

* Sat May 16 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.17-1
- Update to version 0.13.17
- [Fixed] Cloud Sync in Flatpak — detect XDG Document Portal paths when
  selecting sync directory; show a warning dialog with flatpak override
  command instead of silently saving an unusable portal path (#152)
- [Fixed] Highlight overlay not cleared by clear command — colored underlines
  and background highlights now disappear immediately when the terminal screen
  is erased (#154)

* Fri May 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.16-0
- Update to version 0.13.16
- [Added] macOS port — native PTY, tray icon, Keychain backend, Homebrew formula, DMG packaging
- [Added] macOS tray icon (tray-macos feature) — NSStatusItem with dynamic menu
- [Added] macOS Keychain backend — native credential storage via Security.framework
- [Fixed] macOS tray: main-thread initialization (NSStatusItem requirement)
- [Fixed] macOS tray: dynamic menu rebuild on state change
- [Fixed] X11 renderer fallback skipped on macOS
- [Fixed] Cross-platform statvfs types, secret backend detection, PTY cleanup
- [Dependencies] winnow 1.0.2→1.0.3

* Thu May 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.15-1
- [Added] Local Shell: custom command — new "Command" field in Settings →
  Terminal → Local Shell allows specifying a custom command instead of
  the default login shell
- [Fixed] Split screen snippet execution — snippets now execute in the
  focused pane of a split terminal tab instead of always targeting the
  first pane; uses per-session split bridge to resolve the correct
  focused session before sending text
- [Improved] Dynamic snippet context menu — when ≤5 snippets exist,
  they appear as individual items directly in the terminal right-click
  menu; when more than 5 exist, the previous picker is shown

* Wed May 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.14-1
- [Added] Welcome page: Import button — added "Import" action button
  alongside "New Connection" and "Quick Connect" on the welcome page
- [Added] Template Manager: empty state — added adw::StatusPage placeholder
  with icon and description when no templates exist
- [Added] Reconnect banner: auto-reconnect indicator — disconnected session
  banner now shows "Auto-reconnecting…" status label when active
- [Fixed] Credential memory safety — intermediate password strings from
  expose_secret().to_string() now wrapped in zeroize::Zeroizing across
  VNC, RDP, and document password flows; zeroed on drop
- [Fixed] Potential panic in resize debounce — replaced unwrap() on
  Instant::checked_sub() with unwrap_or_else fallback in terminal resize handler
- [Fixed] CLI show command panic — replaced expect("json object") with
  proper let-else error propagation in rustconn-cli
- [Fixed] Port overflow in SecureCRT/libvirt importers — replaced truncating
  as u16 casts with u16::try_from().ok() fallback to default port
- [Fixed] Sync file path traversal — added validate_sync_filename() that
  rejects absolute paths, .. components, and directory separators

* Tue May 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.13-0
- [Added] SSH ProxyCommand support — custom proxy for .onion hosts and SOCKS proxies
- [Fixed] SSH Startup Command not executing in GUI terminal
- [Fixed] SSH ProxyCommand port format — jump hosts with non-standard ports
- [Fixed] RDP/VNC/SPICE tunnel through nested jump hosts
- [Improved] StringInterner: HashSet instead of HashMap — 50% less memory overhead per entry
- [Improved] ConfigManager: ensure_config_dir() caching — skip filesystem check after first success
- [Improved] ConnectionManager: collect_descendant_groups() O(n) instead of O(n²)
- [Improved] ConnectionManager: sort_all() refactoring — extracted sort_ids_by_name() helper
- [Improved] WolDialog: migrated to adw::Dialog — better focus management, auto Escape

* Mon May 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.12-0
- Auto-reconnect: per-connection RetryConfig with exponential backoff
- Import: multi-file batch import
- SSH: fix identity key -i duplicated in command
- Terminal: fix per-connection white color displayed as grey

* Sun May 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.11-1
- [Improved] RDP: better diagnostics for IronRDP fallback to FreeRDP —
  error detection now includes detailed comments explaining the upstream
  limitation (IronRDP connector 0.8.0 does not handle ServerDeactivateAll
  during CapabilitiesExchange); submitted fix upstream (IronRDP#1253)

* Sat May 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.10-1
- [Added] Import/Export: SecureCRT session support — import connections
  from SecureCRT Config/Sessions/ directory; export connections back to
  SecureCRT INI format as a directory tree; supports SSH2, Telnet, RDP,
  VNC protocols with hostname, port, username, SSH key path, X11/agent
  forwarding, compression; folder hierarchy preserved (#140)
- [Fixed] Backup/Restore: global variables lost after restore — restoring
  settings from ZIP overwrote restored config.toml with stale in-memory
  state; dialog now reloads AppSettings from disk after restore (#142)
- [Fixed] SSH: ControlMaster sockets now actually closed on application
  exit — shutdown handler scanned active_sessions() but all sessions were
  already Terminated by the time GTK fires connect_shutdown; replaced with
  filesystem scan of runtime directory for rc-* socket files; stale sockets
  that don't respond to ssh -O exit are force-removed (#125)
- [Fixed] KeePass: custom entry path for variables ignored RustConn/
  prefix — added get_password_from_kdbx_exact() that queries the entry at
  the exact user-specified path without any prefix or fallback logic (#143)
- [Dependencies] hashbrown 0.17.0 → 0.17.1

* Sat May 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.9-1
- [Fixed] Flatpak: Zero Trust Generic commands now execute on host —
  custom commands were failing with "No command specified" due to double
  sh -c wrapping; now automatically wrapped with flatpak-spawn --host
  with PTY allocation; single quotes in templates properly escaped (#132)
- [Fixed] Split View: focus border not updating on click — clicking a
  terminal pane sent input correctly but the focus border remained on the
  previous pane; fixed by removing duplicate gesture controllers
- [Improved] RDP: real disk space reported to Windows via shared folders —
  RDPDR backend now queries actual filesystem statistics using
  nix::sys::statvfs instead of returning hardcoded values; Windows Explorer
  and applications see correct total/available disk space; values normalized
  to 4096-byte allocation units; graceful fallback if statvfs call fails
- [Dependencies] cc 1.2.61 → 1.2.62, filetime 0.2.27 → 0.2.28,
  quick-xml 0.39.3 → 0.39.4, tokio 1.52.2 → 1.52.3
- [Dependencies] Added nix 0.31.2 (feature: fs) to rustconn-core for safe
  statvfs access

* Fri May 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.8-1
- [Fixed] Per-connection monitoring toggle not saving state — the
  "Enable Monitoring" switch always appeared enabled and did not persist
  the user's choice; now both ON and OFF states are stored as explicit
  overrides (enabled: Some(true) / Some(false)) (#125)
- [Fixed] Flatpak: CLI tools not found by protocol detection —
  which_binary() now searches all get_cli_path_dirs() directories and
  passes the full resolved path to version detection
- [Fixed] Hoop.dev CLI version not displayed — added parse_json_version()
  to extract the version field from JSON output; fixed get_version() to
  set extended PATH in Flatpak

* Fri May 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.7-1
- [Fixed] SSH: monitoring no longer triggers a second agent confirmation —
  monitoring waits up to 5s for ControlMaster socket, connects as slave
  only; falls back to own master if socket never appears (#125)
- [Fixed] SSH: ControlMaster sockets cleaned up on application exit —
  all sockets gracefully closed via ssh -O exit on shutdown (#125)
- [Fixed] SSH: control socket path shortened for macOS compatibility —
  ControlPath changed to rc-{host}-{port}-%r; uses /tmp on macOS to
  stay within 104-byte Unix socket path limit
- [Fixed] Auto-reconnect: no longer loops infinitely on rapid crashes —
  if session crashes within 5s of starting, auto-reconnect is skipped
- [Fixed] Flatpak: local shell PTY resize now propagates to host —
  VTE resize forwarded via flatpak-spawn stty to host-side PTY (#122)

* Thu May 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.6-1
- [Improved] Preferences: Monitoring moved to its own page with dedicated
  tab and utilities-system-monitor-symbolic icon (#125)
- [Improved] CLI: machine-readable output (--format json|csv|table) for
  show, test, stats, group show commands; defaults to JSON when stdout is
  piped (non-TTY) (#132)
- [Improved] i18n: MonitorMode and ExportFormat display_name() values now
  translatable via i18n() at call sites
- [Improved] Security: intermediate password strings (RDP/VNC) now wrapped
  in zeroize::Zeroizing<String> so plaintext is overwritten on drop
- [Improved] Reliability: host check no longer panics on runtime creation
  failure — proper Result propagation via HostCheckError::Io variant
- [Fixed] SSH: single authentication prompt for connection + monitoring —
  VTE terminal uses ControlMaster=auto with shared ControlPath; monitoring
  reuses the same socket instead of opening a separate session (#125)
- [Fixed] Repository hygiene: removed committed vim swap file; added *.swp,
  *.swo, *.po~ patterns to .gitignore

* Wed May 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.5-0
- Version bump to 0.13.5
- Added Drag & Drop file paths into VTE terminals (#74)
- Added Drag & Drop files to RDP clipboard via CLIPRDR (#74)
- Added RDP "Reconnect on Resize" option for legacy servers
- Fixed RDP dynamic resize without reconnect via Display Control Channel (#131)
- Fixed SSH agent key selection not remembered in connection dialog (#125)

* Tue May 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.4-1
- [Added] RDP Autotype: send text as keystrokes bypassing clipboard
  restrictions — Type Clipboard and Type Text toolbar buttons in embedded
  RDP sessions; TS_UNICODE_KEYBOARD_EVENT PDU, keyboard-layout independent;
  configurable timing (inter-character delay 5–200ms, initial delay
  0–5000ms); iterates by Unicode grapheme clusters (#127)
- [Added] KeePass custom entry path for secret variables — reference
  existing KeePass entries instead of default path (#114)
- [Fixed] RDP toolbar Copy/Paste buttons do nothing on Wayland (COSMIC,
  GNOME) — replaced drawing_area.display().clipboard() with
  root().native().display().clipboard() which uses the top-level window
  surface; Paste button now shows status feedback instead of silently
  swallowing errors; CLIPRDR client_capabilities now advertises
  USE_LONG_FORMAT_NAMES flag required by Windows Server 2016+; added
  tracing for all clipboard button operations (#126)
- [Dependencies] unicode-segmentation 1.13.2 (new),
  tower-http 0.6.8 → 0.6.9

* Mon May 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.3-1
- Version bump to 0.13.3
- Added RDP Security Layer / TLS Compatibility options (#124)
- Improved GNOME HIG: application menu restructured, manager dialogs unified
- Improved Tray menu i18n
- Fixed SSH agent multiple authentication prompts for saved connections (#125)
- Fixed false KeePassXc backend unavailable toast (#123)
- Fixed Flatpak Local Shell no job control warnings (#122)

* Mon May 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.3-0
- [Fixed] False "KeePassXc backend unavailable" toast when KeePassXc is
  running — availability now checked via kdbx_enabled && kdbx_path.exists()
  instead of probing the unrelated LibSecretBackend (#123)

* Mon May 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.2-0
- [Fixed] Mouse scroll not working in terminal sessions (#121)
- [Fixed] Flatpak local shell sandboxed shell (#122)
- [Removed] Mouse passthrough setting
- [Added] Per-connection monitoring toggle (#106)

* Sun May 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.1-1
- [Fixed] Crash when typing in sidebar search field —
  SearchEngine byte-position iteration panics on multi-byte UTF-8
  characters; fixed by iterating over valid char_indices() boundaries
  and using str::get() for safe slicing (#116)
- [Fixed] Export/re-import loses folder hierarchy, icons, SSH settings,
  and smart folders — topological sort for groups, copy all fields via
  update_group, smart folders in NativeExport format v3, group ID
  remapping during import; CLI updated (#118)
- [Added] Automation section in group edit dialog — Expect Rules and
  Post-login Scripts in Edit Group dialog; CLI support (#117)
- [Improved] Connection dialog Automation tab unified with group dialog (#117)
- [Documentation] Remmina Flatpak import troubleshooting (#120)

* Sat May 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.13.0-1
- Update to version 0.13.0
- [Fixed] External RDP tab shows only toolbar, content area empty
- [Fixed] Group edit: SSH settings toggle reopens confirmation dialog in a loop
- [Fixed] Incomplete translations for Dynamic Folder strings
- [Fixed] Bulk actions: Move to Group icon missing
- [Fixed] External RDP (FreeRDP) fails on changed server certificate (#112)
- [Added] Smart Folders in sidebar (#111)
- [Added] Group-level Expect rules and post-login scripts inheritance (#110)
- [Improved] Vault entry missing toast notification (#114)
- [Improved] Test credential resolution button in connection dialog (#114)
- [Improved] Multi-language SSH password prompt detection (#114)
- [Improved] GNOME HIG: sidebar toolbar decluttered

* Fri May 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.9-1
- [Fixed] Export group exports entire tree instead of selected subtree —
  when exporting a specific group via the Export dialog's group filter,
  all groups were included in the output file even though connections
  were correctly filtered; now both connections and groups are filtered
  to the selected group and its descendants
- [Added] Snippet variable substitution from Global Variables — snippets
  containing ${VARIABLE} placeholders now automatically resolve values
  from Global Variables before execution; if all variables are resolved,
  the snippet executes immediately without showing the input dialog
- [Added] Dynamic Folders — new DynamicFolderConfig on ConnectionGroup
  allows generating connections from an external script; supports SSH,
  RDP, VNC, SPICE, Telnet, and MOSH protocols; connections are read-only
  with stable deterministic UUIDs across refreshes

* Fri May 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.8-1
- [Added] Generic async cache Cached<T> — new rustconn-core/src/cache.rs
  module providing a thread-safe, TTL-based cache with automatic refresh
  via the LoadCacheObject trait; uses double-checked locking with
  tokio::sync::RwLock for concurrent read access; supports incremental
  updates, explicit invalidation, and configurable TTL (default 60s)
- [Added] Busy-state indicator BusyStack — new rustconn-core/src/busy.rs
  module providing a thread-safe RAII counter for tracking in-flight
  operations; callback fires on 0→1 (busy) and 1→0 (idle) transitions;
  nested operations handled correctly without extra callbacks;
  integrated into GUI — header bar spinner appears during connections
- [Added] Extended ProtocolCapabilities — added 9 new capability flags:
  multi_monitor, usb_redirection, port_forwarding, wayland_forwarding,
  x11_forwarding, session_recording, remote_monitoring, command_snippets,
  wake_on_lan; enables UI to adapt controls per-protocol
- [Added] Connection fallback chain ConnectionFallback<T> — generic
  mechanism for trying multiple connection strategies in priority order
- [Added] Virt-viewer .vv file open support — open SPICE/VNC connections
  from libvirt, Proxmox VE, oVirt directly from the file manager
- [Added] Connection failure toast with connection name
- [Dependencies] Teleport CLI 18.7.5 → 18.7.6 (security patch)

* Thu Apr 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.7-1
- [Fixed] Group credentials: Variable source shows password field
  instead of variable selector — now shows dropdown populated with
  secret global variables (#109)
- [Fixed] Group credentials: saving Variable source stored empty
  string instead of actual variable name
- [Improved] GNOME HIG: accessible labels, menu reorganization,
  Keyboard Shortcuts entry added to app menu

* Wed Apr 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.6-1
- [Fixed] Expect script variables not substituted — ${VAR} references
  in Expect rule responses were sent as literal text instead of being
  resolved; now uses VariableManager to substitute global variables
  before creating automation triggers (#105)
- [Added] SSH verbose mode for connection debugging — new Verbose
  toggle in SSH connection settings adds -v flag to the SSH command,
  showing detailed debug output to help diagnose connection issues (#106)

* Wed Apr 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.5-1
- [Fixed] Settings dialog overflows after Hoop.dev install — hoop
  version outputs JSON; added dedicated parser that extracts only
  the version field
- [Fixed] kubectl version not shown in settings — kubectl version
  --client --short fails on kubectl >= 1.28; switched to kubectl
  version --client and parse Client Version: vX.Y.Z
- [Fixed] Tray icon SIGSEGV on restart — connect_shutdown did not
  drop the TrayManager; now explicitly drops tray manager in shutdown
  handler before flushing persistence
- [Fixed] Teleport CLI download URL 404 — pinned version 18.7.6 did
  not exist on the CDN; corrected to 18.7.5
- [Dependencies] Hoop.dev CLI 1.56.1 → 1.59.3
- [Dependencies] Teleport CLI 18.7.6 → 18.7.5 (URL fix)

* Tue Apr 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.4-0
- [Cleaned] Removed dead mosh.rs dialog module — MOSH settings already
  integrated into SSH tab via ssh::create_ssh_options()
- [Cleaned] Removed legacy connect_password_load_button wrapper — all
  callers use connect_password_load_button_with_groups directly
- [Cleaned] Removed unused add_available_file_row from Cloud Sync settings
- [Dependencies] rpassword 7.4.0 → 7.5.0, rustls 0.23.39 → 0.23.40

* Tue Apr 28 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.3-0
- [Fixed] Sync toast shows raw placeholders instead of values —
  i18n_f() only supports {} placeholders; changed both sync message
  strings and all 16 translations to use {} format
- [Accessibility] Added accessible labels to 24 icon-only buttons
  across 15 files for screen reader support
- [Dependencies] Teleport CLI 18.7.4 → 18.7.6
- [Dependencies] clap_complete 4.6.2 → 4.6.3, gio 0.22.5 → 0.22.6,
  glib 0.22.5 → 0.22.6, gtk4 0.11.2 → 0.11.3, pango 0.22.4 → 0.22.6,
  zbus 5.14.0 → 5.15.0, zvariant 5.10.0 → 5.10.1

* Sun Apr 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.2-0
- [Fixed] Flatpak SFTP ssh-add fails with missing askpass — strips
  SSH_ASKPASS from the environment for bare ssh-add calls (#102)
- [Fixed] Blocking operations on GTK main thread — added 5s timeouts
  to has_secret_backend() and refresh_secret_backend_cache()
- [Fixed] Missing timeouts on blocking async operations — added
  timeouts to flush_persistence (5s), resolve_with_hierarchy (30s),
  auto_unlock (30s), and vault store/retrieve/delete (10s)
- [Translations] All 16 languages aligned to 1697 strings; fixed
  Italian PO syntax error

* Sat Apr 25 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.1-1
- [Fixed] Split view content disappearing on panel focus switch —
  removed switch_to_tab() call; focus handled via set_focused_pane()
  and grab_focus() (#101)
- [Fixed] cargo-deny CI failure — removed deprecated unlicensed and
  copyleft keys from deny.toml [licenses] section
- [Fixed] cargo-audit CI failure — added RUSTSEC-2023-0071 (rsa Marvin
  Attack) to [advisories].ignore in deny.toml; transitive dependency
  via ironrdp/sspi and spice-client with no upstream fix available
- [Dependencies] Bitwarden CLI 2026.3.0 → 2026.4.1 (fixes supply chain
  attack in 2026.4.0), kubectl 1.35.4 → 1.36.0

* Fri Apr 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.12.0-0
- [Added] Cloud Sync — synchronize connections via shared cloud directory
- [Added] Group Sync — per-group .rcn files with Master/Import access model
- [Added] Simple Sync — single-file bidirectional sync with UUID-based merge
- [Added] SSH Key Inheritance — group-level SSH settings inherited by children
- [Added] Credential Resolution UX — interactive dialogs for missing variables
- [Added] CLI sync commands: sync status, list, export, import, now
- [Added] Tab Overview — grid view of all open tabs via Ctrl+Shift+O
- [Added] Tab Switcher in Command Palette — % prefix for fuzzy tab search
- [Added] Tab Pinning — right-click tab, Pin Tab
- [Added] Custom terminal themes — create/edit/delete color themes
- [Added] Group Jump Host dropdown with SSH connection selection
- [Added] Accessible labels for icon-only buttons
- [Added] cargo-deny + cargo-audit in CI
- [Added] Document dirty badge — CSS dot indicator
- [Fixed] System tray SIGSEGV and empty menu — moved D-Bus updates to
  dedicated background thread, deferred TrayManager creation off GTK
  main thread, added Flatpak disable_dbus_name workaround
- [Fixed] Tab Overview SIGSEGV with split-view tabs
- [Fixed] Terminal theme reset when Settings dialog is closed
- [Fixed] Pango assertion failure on zero font size
- [Fixed] Highlight rules show color instead of hover-only underline

* Thu Apr 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.7-1
- [Fixed] Monitoring bar broken after scrollbar addition — wrapped the
  horizontal terminal+scrollbar row in a vertical outer container so the
  monitoring bar is correctly appended underneath

* Thu Apr 23 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.6-0
- [Added] Terminal scrollbar (#95)
- [Added] "Execute Snippet…" in terminal context menu (#95)
- [Fixed] Sidebar status stays gray after reconnect (#96)
- [Fixed] Context menu intermittently fails to open on right-click (#87)

* Wed Apr 22 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.5-0
- [Added] Simplified Chinese (zh-cn) translation (PR #94)
- [Added] User Guide: libvirt NSS hostname resolution (#91)
- [Dependencies] picky-asn1-der 0.5.6, rustls-webpki 0.103.13,
  winnow 1.0.2, kubectl 1.35.4

* Tue Apr 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.4-1
- [Fixed] Sidebar flashes red during SSH connection — introduced
  ConnectionStartResult enum to distinguish async port check in
  progress (Pending) from real failures (Failed); sidebar stays
  yellow ("connecting") until the port check completes
- [Fixed] Context menu stays open when dialog opens — switched
  popover to autohide so GTK4 dismisses it on focus change (#93)
- [Fixed] Sidebar stays "connecting" after cancelling password
  dialog — VNC/RDP password prompt cancel now clears status
- [Fixed] VNC/RDP with "None" password source prompts immediately —
  first attempt uses empty password; dialog shown on retry only
- [Updated] Teleport CLI 18.7.3 → 18.7.4
- [Updated] 1Password CLI 2.33.1 → 2.34.0

* Mon Apr 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.3-1
- [Added] CLI: --jump-host flag for add and update — set a jump host
  (SSH bastion) for SSH, SFTP, and RDP connections via CLI; validates
  existence and prevents self-referencing
- [Fixed] Flatpak: kubectl and Hoop.dev missing from Settings Clients
  tab and PATH — added Container Orchestration section, Hoop.dev to
  Zero Trust Clients, registered both in get_cli_path_dirs()

* Mon Apr 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.2-0
- [Fixed] Reconnect reuses existing tab for all VTE protocols (#89)
- [Fixed] RDP port check skipped with jump host
- [Fixed] Hoop.dev CLI download — versioned URL (HTTP 403)
- [Fixed] Azure/gcloud/OCI CLI wrapper test in Flatpak
- [Fixed] Flatpak SFTP always uses mc
- [Improved] Reconnect banner consistent across all protocols
- [Improved] Sidebar width tuned for HiDPI — 360px→320px
- [Added] SSH Jump Host for RDP via ssh -L tunnel (#90)
- [Added] Tab context menu: Close Others/Left/Right/All/Ungrouped
- [Added] CLI: all 10 protocols and 11 Zero Trust providers
- [Documentation] Complete CLI reference in User Guide
- [Dependencies] open 5.3.4, openssl 0.10.78, typenum 1.20.0

* Sun Apr 19 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.1-0
- [Fixed] Reconnect preserves tab position (#89)
- [Fixed] Context menu handoff between items (#87)
- [Fixed] Stale highlight on right-click — residual highlights removed
- [Fixed] Context menu requires single right-click instead of two
- [Improved] Context menu layout follows GNOME HIG
- [Added] SSH Keep-Alive settings (#88)

* Sat Apr 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.11.0-0
- [Added] General tab migrated to adw:: widgets (TASK-004)
- [Added] Legacy XOR encryption migration warning (TASK-006)
- [Added] State access helpers — with_state/try_with_state (TASK-008)
- [Improved] RDP connection state structured — RdpConnectionContext (TASK-007)
- [Security] Automation task validation hardened (TASK-005)
- [Fixed] Split view tab colors preserved across Settings (TASK-022)
- [Fixed] Group Operations mode — compact pill icon buttons with Revealer
- [Fixed] Split view context menu Copy/Paste/Select All now works
- [Fixed] Eliminated gdk_clipboard_write_async assertion
- [Security] Lazy Bitwarden credential decryption
- [Dependencies] libbz2-rs-sys 0.2.3, rand 0.8.6, rtoolbox 0.0.5

* Fri Apr 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.22-0
- [Fixed] Terminal context menu Copy/Paste now works (#84)
- [Fixed] No more gdk_clipboard_write_async assertion on Copy
- [Fixed] Blank menus on X11 — Cairo renderer fallback (#85)
- [Improved] Context menu labels localized
- [Dependencies] pxfm 0.1.29, tokio 1.52.1, uuid 1.23.1

* Wed Apr 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.21-0
- [Security] Machine key encryption hardened — HKDF-SHA256 for machine-id
- [Fixed] Groups expand/collapse on double-click entire row (#83)
- [Fixed] Ctrl+K no longer hijacks terminal (#83)
- [Fixed] Right-click context menu on all SSH profiles (#83)
- [Fixed] Filter bar opens below search box (#83)
- [Improved] Sidebar accessible labels localized

* Tue Apr 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.20-0
- Tab group chooser dialog with existing group selection
- Close All in Group context menu action
- Group name as tab title prefix
- Updated FreeRDP 3.24.2, VTE 0.80.3

* Mon Apr 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.18-1
- [Added] Terminal font zoom — Ctrl+Scroll wheel, Ctrl+Plus/Minus, and
  Ctrl+0 to reset; uses VTE native font_scale for per-session zoom (#77)
- [Added] Copy on select — optional X11-style auto-copy; selected text is
  automatically copied to clipboard; enable in Settings → Terminal (#78)

* Sun Apr 12 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.17-1
- [Fixed] clear command not working in Flatpak SSH sessions — forces
  TERM=xterm-256color for all remote commands in Flatpak (#25)
- [Fixed] Sidebar scroll position lost after editing/moving connections —
  restore_state() idle callbacks raced; chained callback fix
- [Fixed] Sorting collapsed all expanded groups — preserves expanded state

* Fri Apr 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.16-1
- [Fixed] Sidebar context menu actions still not working — replaced
  PopoverMenu with plain Popover + Button widgets (#75)

* Fri Apr 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.15-1
- [Fixed] clear command not working in Flatpak — added ANSI escape
  sequence wrapper to all three Flatpak manifests (#25)
- [Fixed] Keyboard shortcuts dialog showed wrong bindings — corrected
  19 discrepancies between shortcuts help dialog and actual GTK accelerators
- [Fixed] Shortcuts dialog missing entries — added 13 missing shortcuts
- [Improved] FreeRDP updated to 3.24.2 (CVE fixes for client-side
  vulnerabilities)
- [Documentation] Keyboard shortcuts fully synchronized in User Guide
- [Documentation] Terminal clear troubleshooting section added to User Guide

* Wed Apr 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.13-0
- Fixed SSH auto-reconnect infinite loop on authentication failures
- Fixed duplicate child-exited signal handlers for SSH and Telnet sessions
- FreeRDP 3.24.0 → 3.24.1 (security fix), Boundary CLI 0.21.1 → 0.21.2

* Tue Apr 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.12-0
- Technical audit: VNC SecretString, pixel buffer guard, RDP zero-copy,
  sidebar regex cache, sanitization optimization, dead code cleanup
- Dependencies: gtk4 0.11.2, glib 0.22.4, pango 0.22.4, zip 8.5.1
- CLI downloads: TigerVNC 1.16.2, Teleport 18.7.3, Bitwarden CLI 2026.3.0

* Sat Apr 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.11-0
- RDP Mouse Jiggler — prevents idle disconnect with periodic mouse movements
- Connect All in Folder — open all connections in a group at once
- Copy Username / Copy Password from sidebar context menu
- Host Online Check — TCP probe with auto-connect when host comes online
- WoL + Auto-Connect — WoL now polls and auto-connects when host is ready

* Sat Apr 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.10-0
- Flatpak: removed extra sandbox permissions rejected by Flathub lint
  (home/.hoop, xdg-run/gnupg, bitwarden data, xdg-run/ssh-agent);
  users can add them manually via flatpak override
- User Guide: added Flatpak Sandbox Overrides section

* Thu Apr 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.9-0
- See CHANGELOG.md for full release notes
- Corrected: v0.9.11 incorrectly stated Flatpak uses --device=serial;
  the actual permission is --device=all (required for serial port access)

* Fri Mar 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.8-0
- See CHANGELOG.md for full release notes

* Thu Mar 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.7-0
- See CHANGELOG.md for full release notes

* Tue Mar 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.6-0
- Fixed Passbolt CLI integration broken with CLI 0.4.2 — serde
  deserialization failed on lowercase JSON fields; added rename
  attributes for underscore-prefixed fields; made id/name optional
  in resource detail (#69)
- Fixed blurry/artifact RDP image on HiDPI displays — set device scale
  on Cairo surface for 1:1 pixel rendering; adaptive filter selection
- Fixed 1Password JSON parse errors silently ignored — now logs warning
- CLI downloads: 1Password CLI 2.33.0→2.33.1
- Dependencies: ipconfig 0.3.2→0.3.4, libredox 0.1.14→0.1.15,
  proptest 1.10.0→1.11.0

* Tue Mar 24 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.5-0
- Fixed KeePassXC CLI integration — database password not passed (#68)
- Fixed KeePassXC CLI silent error swallowing — added tracing warnings
- Added -q flag to all keepassxc-cli show commands
- Fixed GTK warnings on startup — suppressed deprecated
  gtk-application-prefer-dark-theme on KDE/XFCE; removed unsupported
  @media (prefers-reduced-motion) CSS media query
- CI: replaced deprecated flatpak-builder@master (Node.js 20) with v6
- Dependencies: deflate64 0.1.12, toml 1.1.0, zip 8.4.0

* Sun Mar 22 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.4-0
- Flatpak manifests: added missing FreeRDP and Waypipe modules
- i18n: wrapped 5 untranslated UI strings, translated for 15 languages
- Snap license corrected: GPL-3.0+ to GPL-3.0-or-later
- ARM64 release builds added (deb, rpm, appimage)
- Removed duplicate changelog entries in packaging files

* Sat Mar 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.3-0
- Security: RDP password no longer exposed in /proc — uses /from-stdin pipe
- Security: SSH agent askpass script zeroized before deletion
- Security: CLI --password flag shows security warning
- Security: Legacy XOR credential decryption now logged
- Fixed highlight rules not applied without per-connection rules (#66)
- Fixed CLI add --protocol zerotrust silently creating SSH connection
- Fixed config file corruption on crash — atomic temp-file + rename
- Fixed blocking DNS in async check_port_async
- Improved sidebar tooltip with full connection name on hover
- Improved log sanitization performance — LazyLock regex compilation
- Improved CLI parse_protocol consolidated into shared utility
- Dead code cleanup — removed unused AppStateError, VncLauncher, FieldValidator
- Dependencies: rustls-webpki 0.103.10, zune-jpeg 0.5.14

* Fri Mar 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.2-0
- Fixed MOSH connections not dispatched — added start_mosh_connection()
- Fixed auto-recording not triggered from session_recording_enabled toggle
- Fixed highlight rules not applied to terminal after connection
- Fixed script command visible on recording start — delayed erase
- Fixed double exit and UI freeze on recording stop — Ctrl+D + async SCP
- Fixed lost commands in recording playback — strip_script_command_echo()
- Fixed .rdp file association — MIME type XML for all packaging formats
- Fixed sidebar stretching with long connection names — ellipsize
- Fixed picocom not detected in Flatpak — which_binary() fallback
- Fixed RDP error message when FreeRDP not installed
- Fixed IronRDP debug log spam — filtered to warn level
- Improved CSV import delimiter auto-detection
- Improved script credentials test button with 30s timeout and feedback
- Added config sync documentation to User Guide
- Dependencies: shell-words 1.x (rustconn crate), aws-lc-rs 1.16.2, tar 0.4.45

* Wed Mar 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.1-0
- MOSH protocol — predict mode, SSH port, UDP port range, server binary
- CSV import/export — RFC 4180, auto column mapping, delimiter options
- Session recording — scriptreplay-compatible format, sanitization, REC indicator
- Text highlighting rules — regex patterns, per-connection + global, VTE integration
- Ad-hoc broadcast — send keystrokes to multiple terminals simultaneously
- Smart Folders — dynamic connection grouping by protocol/tags/host/group
- Script credentials — PasswordSource::Script with shell-words and 30s timeout
- Per-connection terminal theming — background/foreground/cursor color overrides
- 15 language translations for all new v0.10.1 UI strings
- New dependencies: csv 1.x, glob 0.3, shell-words 1.x
- Fixed Flatpak SSH key paths stale after rebuild — stable copy with fallback
- Fixed SFTP ssh-add stale portal key path — resolve before use
- Fixed SFTP mc opens when ssh-add fails — abort with toast error
- Fixed script command format for modern util-linux (--log-out/--log-timing)
- Fixed remote SSH recording using local paths
- Fixed recording playback showing script header
- Fixed script invocation visible in terminal
- Fixed SCP host key verification prompts in stop_recording
- Fixed RDP sidebar status not clearing after disconnect
- Fixed PlaybackToolbar GtkSearchEntry finalization warning
- Fixed cargo/config deprecation warning in Flatpak build
- Flatpak local manifest runtime: GNOME 50beta → 50
- Dependencies: euclid 0.22.14, toml 1.0.7, zerocopy 0.8.47, zip 8.3

* Mon Mar 16 2026 Anton Isaiev <totoshko88@gmail.com> - 0.10.0-0
- Note: Flatpak release will follow after March 18, 2026, when
  GNOME 50 runtime is published on Flathub
- RDP file import in GUI — .rdp files can now be imported via Import dialog
- CLI import: 4 new formats — rdp, rdm, virt-viewer, libvirt
- Split view for Telnet, Serial, Kubernetes — all VTE-based protocols
- Statistics: Most Used connections and Protocol Distribution with progress bars
- 5 new customizable keybindings (31 total): Toggle Sidebar, Connection
  History, Statistics, Password Generator, Wake On LAN
- Secret backend default changed from KeePassXc to LibSecret
- RDP file association — double-click .rdp files to open and connect
- FreeRDP 3.24.0 bundled in Flatpak — external RDP works out of the box
- sdl-freerdp3 and unversioned FreeRDP binary detection
- GTK4/libadwaita/VTE crate upgrade: gtk4 0.11, libadwaita 0.9,
  vte4 0.10, gdk4-wayland 0.11 — unlocks GNOME 48–50 widget APIs
- MSRV bumped to 1.92 across all crates, CI, and packaging
- Flatpak runtime bumped to GNOME 50 with VTE 0.80
- AdwSpinner, AdwShortcutsDialog, AdwSwitchRow, AdwWrapBox migrations (cfg-gated)
- CSS prefers-reduced-motion support for accessibility
- Tiered distro feature flags in OBS packaging: adw-1-8 for
  Tumbleweed/Slowroll/Fedora 43+, adw-1-6 for Leap 16.0/Fedora 42
- Fixed default window size too small on first start
- Fixed RDP gateway ignored in embedded mode — auto-fallback to FreeRDP
- Fixed external RDP sidebar icon stays green after tab close
- Fixed SSH jump host broken in Flatpak
- Fixed mc wrapper not found in Flatpak on openSUSE
- Fixed ZeroTrust and Kubernetes connections broken in Flatpak —
  CLI tools detected and executed via flatpak-spawn --host;
  cloud CLI config dirs mounted into sandbox
- Fixed split view text selection broken by GestureClick handler
- Fixed untranslated protocol display names across all 15 languages
- Codebase cleanup: removed unused CSS classes, consolidated futures-util,
  fixed metainfo.xml, removed dead code

* Wed Mar 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.15-0
- Added "Show Local Cursor" option for embedded RDP, VNC, and SPICE
  viewers — hides local OS cursor to eliminate double cursor (#51)
- Fixed VNC session ignores Display Mode setting — Fullscreen and
  External modes now work correctly (#50)
- Fixed SSH port forwarding via UI broken — protocols.rs skipped
  port_forwards, X11, compression, ControlPersist; now delegates to
  SshConfig::build_command_args() (#49)
- Fixed SSH custom options -o prefix not stripped (#49)
- Fixed SSH custom options placeholder misleading (#49)

* Wed Mar 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.14-0
- Fixed SSH connection fails in Flatpak on KDE — host SSH_ASKPASS
  (e.g. ksshaskpass) stripped from VTE child environment (#48)
- Fixed header bar buttons clipped when sidebar + monitoring enabled —
  ellipsize on variable-length labels, overflow hidden on monitoring bar (#47)
- Dependencies: tokio 1.49→1.50, uuid 1.21→1.22, regex 1.11→1.12,
  proptest 1.9→1.10, tempfile 3.23→3.26, zip 8.1→8.2,
  criterion 0.8.1→0.8.2, rpassword 7.3→7.4

* Mon Mar 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.13-0
- Fixed RDP handshake timeout on heavily loaded servers — Phase 3
  (TLS upgrade + NLA + connect_finalize) wrapped in tokio timeout
- Fixed ARM64 binary download mismatch — no x86_64 fallback on aarch64
- Added RDP Quick Actions menu — 6 Windows admin shortcuts on embedded
  RDP toolbar (Task Manager, Settings, PowerShell, CMD, Event Viewer, Services)

* Sun Mar 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.12-0
- Security: Removed sshpass dependency; uses native VTE injection and SSH_ASKPASS
- Security: Bitwarden master password zeroized on drop (Zeroizing<String>)
- Security: SSH monitoring askpass script cleaned up automatically via RAII
- Changed: SPICE embedded client enabled by default with remote-viewer fallback
- Improved: Extracted vault operations from state.rs (~979 lines)
- Improved: Extracted edit/terminal/split-view actions from window/mod.rs (~1671 lines)
- Removed: sshpass from all packaging manifests

* Sat Mar 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.11-0
- Security: Bitwarden session key uses SecretString with zeroization
- Security: Config files written with 0600 permissions, config dir 0700
- Security: SSH monitoring uses StrictHostKeyChecking=accept-new
- Security: Session log sanitization active by default
- Security: Flatpak device permissions scoped to --device=serial
- Security: Monitoring password uses SecretString with zeroization
- Security: RDP TLS certificate policy documented with tracing::warn
- Fixed encrypted document format ambiguity with V2 magic header RCDB_EN2
- Added monitoring: remote host private IP with IPv4/IPv6 tooltip
- Added monitoring: live uptime counter updates on every polling tick
- Added monitoring: stopped indication with warning icon and dimmed bar
- Added monitoring: all mount points in disk tooltip (snap/tmpfs filtered)
- Removed dead read_import_file_async from import traits

* Fri Mar 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.9-0
- Fixed sshpass not installed in Flatpak (#42)
- Fixed jump host connections fail port check (#41)
- Fixed jump host dropdown — added host address to labels, enabled search
- Fixed jump host monitoring — SSH commands include -J chain (#41)
- Fixed jump host false positive connection status (#41)
- Dependencies: Bitwarden CLI 2026.1.0→2026.2.0, uuid 1.21.0→1.22.0

* Thu Mar 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.8-0
- Security: RDP password no longer exposed on command line (uses /from-stdin)
- Fixed SSH connection status, automation cursor, RDP keyboard duplication
- Protocol dialog improvements for SSH, RDP, VNC, SPICE, Serial, K8s, Telnet, Zero Trust
- SFTP mc split view, context menu "New Connection", granular logging options
- Connection dialog and embedded RDP decomposed into focused submodules

* Wed Mar 04 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.7-0
- Connection group not saved — dialog used separate Rc for groups_data
  in save closure, so selected subgroup was always lost on save
- Secret variable values lost after settings reopen — values cleared
  before disk persist but never restored from vault on dialog open
  or ${VAR} substitution in connections
- Crash on session reconnect — close_tab held immutable borrow on
  sessions while close_page synchronously fired signal handler needing
  mutable borrow; separated borrow from close call (#39)
- Bitwarden credential lookup speed — removed per-retrieve bw sync and
  added 120s verification cache for bw status; vault syncs once on
  unlock, making reconnect and batch operations significantly faster

* Mon Mar 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.6-0
- Bitwarden Flatpak: build_command falls back to global session store (#28)
- Bitwarden Settings auto-unlock uses resolved bw CLI path (#28)
- Connection dialog credential download uses generate_store_key (UUID-based)
- Vault credential resolve for non-KeePass backends via dispatch_vault_op
- Inherit condition no longer blocked by kdbx_enabled for Bitwarden/1Password
- Group password load dispatches to configured default secret backend
- SSH known_hosts persists in Flatpak via writable UserKnownHostsFile path
- Duplicate reconnect banner prevented via per-session tracking
- SSH dialog hides key fields for Keyboard Interactive auth method

* Sun Mar 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.5-0
- SSH/Telnet pre-connect port check — fail fast with retry toast
- Vault credential lifecycle — orphaned cleanup, paste duplication,
  group rename/move migrates KeePass entries
- Consistent credential keys across all secret backends
- SecretManager cache TTL — entries expire after 5 minutes
- Inherit cycle protection via HashSet visited guard
- Group change in connection dialog now correctly persists on save
- Monitoring waits for SSH handshake before opening channel
- SecretString migration for RDP/SPICE events, GUI structs, CLI input
- VaultOp dispatch consolidation, mutex lock safety, error logging
- CSS extraction, i18n consistency, CI --all-features coverage
- Dead code removal: StateAccessError, unused sidebar methods

* Sun Mar 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.4-0
- Session Reconnect — disconnected VTE tabs show a Reconnect banner
- Recursive Group Delete — keep children, cascade, or cancel
- Cluster broadcast mode wired — keyboard input broadcasts to all terminals
- Libvirt / GNOME Boxes import — VNC, SPICE, RDP from domain XML (#38)
- TemplateManager — centralized template CRUD with search, import/export
- Snippet shell safety check before --execute
- Settings Backup/Restore as ZIP archive
- Automation templates — 5 built-in expect rule presets
- Fixed password inheritance for PasswordSource::Variable (#37)
- Fixed VTE spawn failure — banner + toast instead of silent empty terminal
- Fixed cluster session lifecycle and disconnect-all
- Automation engine: one-shot rules, template picker, pre/post-connect tasks
- User Guide major rewrite

* Fri Feb 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.3-0
- Added Waypipe Support — Wayland application forwarding for SSH (#36)
- Added IronRDP Clipboard Integration — Bidirectional clipboard sync
- Fixed missing icons on KDE and non-GNOME desktops (#35)
- Fixed Serial/Kubernetes connection creation validation
- Fixed Serial/Kubernetes missing client toast
- Fixed libsecret password storage panic on non-UUID keys (#34)
- Fixed libsecret password retrieval — is_available() always false
- Fixed VNC/RDP identical icons
- Fixed SFTP via mc opens root instead of home directory
- Fixed SSH agent not inherited by VTE terminals
- Dependencies: deflate64 0.1.10→0.1.11, zerocopy 0.8.39→0.8.40

* Thu Feb 26 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.2-0
- Custom Icons — set emoji/unicode or GTK icon names on connections and groups (#23)
- Remote Monitoring — monitoring bar below SSH/Telnet/K8s terminals (#26)
- Fixed new connections and groups appending to end of list
- Fixed IronRDP fallback to FreeRDP on protocol negotiation failure (#33)
- Fixed monitoring SSH password auth via sshpass
- Fixed monitoring error spam — collector stops after 3 consecutive failures
- Fixed Bitwarden CLI not found in Flatpak — dynamic bw path resolution (#28)
- CLI downloads: Teleport 18.7.0→18.7.1
- Dependencies: vnc-rs 0.5.2→0.5.3, rustls 0.23.36→0.23.37

* Sat Feb 21 2026 Anton Isaiev <totoshko88@gmail.com> - 0.9.0-0
- Ukrainian translation reviewed by Mykola Zubkov — 674 translations
  revised for accuracy and modern Ukrainian orthography

* Fri Feb 20 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.9-0
- SSH port forwarding — Local (-L), remote (-R), and dynamic SOCKS (-D)
  port forwarding rules per connection (#22)
- Deferred secret backend initialization — async startup, eliminates
  1–3 second delay when secret backend is configured
- Security: input validation hardening across all protocols
- Security: SSH config export blocks dangerous directives
- Security: KeePassXC socket responses capped at 10 MB
- Security: VNC and RDP client passwords migrated to SecretString
- Security: FreeRDP external launcher uses /from-stdin
- Fixed Quick Connect RDP "Got empty identity" CredSSP error (#29)
- Fixed Bitwarden duplicate vault writes, false "unlocked" status,
  auto-unlock after restart, CLI v2026.1.0 compatibility (#28)
- Fixed RefCell borrow panic in EmbeddedRdpWidget, VNC polling mutex
  contention, RDP polling timer leak
- Fixed several unwrap() panics (VNC, TaskExecutor, tray, build.rs)
- ~40 eprintln! calls migrated to structured tracing
- Dependencies: serde_yaml replaced with serde_yaml_ng 0.9 (maintained fork)
- Dependencies: cpal 0.17.1→0.17.3, clap 4.5.59→4.5.60
- Internal: architecture audit completed (51 findings, 49 resolved)

* Wed Feb 18 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.8-0
- Version bump to 0.8.8
- Security: AES-256-GCM replaces XOR obfuscation for stored credentials
  (transparent migration from legacy format)
- Security: FreeRDP password passed via stdin instead of command line
- FreeRDP detection unified with Wayland-first priority
- RDP build_args() decoupled from hardcoded binary name
- ZeroTrust: provider-specific validation and CLI tool detection
- Native export/import now includes snippets (format v2)
- Removed dead code: Dashboard module, 5 unused GUI modules,
  tab_split_manager remnants
- Dependencies: native-tls 0.2.14→0.2.18, toml 0.8→1.0, zip 2.2→8.1
- Fixed RDP HiDPI scaling on 4K displays (desktop_scale_factor)
- Fixed RDP mouse coordinate mismatch on HiDPI displays

* Tue Feb 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.7-0
- Version bump to 0.8.7
- Internationalization (i18n) — 14 languages: uk, de, fr, es, it, pl, cs,
  sk, da, sv, nl, pt, be, kk; gettext support via gettext-rs (#17)
- SPICE proxy support for Proxmox VE tunnelled connections (#18)
- RDP HiDPI fix — IronRDP uses device-pixel resolution on HiDPI displays (#16)
- Security: variable injection prevention in command-building paths
- Security: ChecksumPolicy enum replaces placeholder SHA256 strings
- Security: sensitive CLI arguments masked in log output
- Security: configurable document encryption strength (Standard/High/Maximum)
- Security: SSH Agent passphrase handling via SSH_ASKPASS helper
- CLI overhaul: modularized into 18 handler modules with structured logging
- CLI: shell completions, man page, fuzzy suggestions, dry-run, pager, auto-JSON
- CLI: --config flag now threads through all ConfigManager call sites
- Czech translation improved by native speaker p-bo (PR #19)
- Remmina RDP import: gateway_server, gateway_username, domain fields (#20)
- Accessible labels added to 20+ icon-only buttons
- VTE updated to 0.83.90 in Flatpak manifests
- Flatpak components dialog hides unusable protocol clients in sandbox
- SPDX license corrected: GPL-3.0+ → GPL-3.0-or-later in metainfo.xml

* Mon Feb 16 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.6-0
- Version bump to 0.8.6
- Fixed Embedded RDP keyboard layout: incorrect key mapping for non-US
  keyboard layouts (e.g. German QWERTZ) in IronRDP embedded client (#15)

* Sun Feb 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.5-0
- Version bump to 0.8.5
- Added Kubernetes Protocol (#14): kubectl exec shell access to pods
  with exec and busybox modes, GUI Kubernetes tab, K8s sidebar filter,
  CLI kubernetes subcommand, Flatpak kubectl component
- Added Serial Console Protocol (#11): picocom-based serial console
  in GUI, CLI, Flatpak, and Snap with 13 property tests
- Added SFTP File Browser (#10): portal-aware file manager launch,
  Midnight Commander FISH VFS, standalone SFTP connection type,
  CLI sftp subcommand
- Added Responsive / Adaptive UI (#9): reduced dialog sizes,
  adw::Clamp on list dialogs, adw::Window for Dashboard/Sessions,
  600sp breakpoint for split view
- Added Terminal Rich Search (#7): regex, highlight all,
  case-sensitive toggles, Ctrl+Shift+F, session log timestamps
- Changed: Session Logging moved to Logging settings tab

* Sat Feb 14 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.4-0
- Version bump to 0.8.4
- Added FIDO2/SecurityKey SSH authentication with hardware key support
- Added CLI --auth-method flag for add/update commands, --key for SSH key path
- Fixed CLI version check timeout: 3s to 6s for Azure CLI compatibility
- Fixed WoL MAC Entry Disabled on Edit: removed per-widget sensitivity calls
- Refactored ConnectionManager: watch channels replace Arc<Mutex> debounce
- Refactored EmbeddingError, StateAccessError to thiserror derive
- Refactored FreeRDP mutex consolidation into single shared state struct
- Refactored Embedded RDP module directory (7 flat files into module)
- Refactored ConnectionDialog LoggingTab extraction (~310 lines removed)
- Refactored OverlaySplitView sidebar with F9 toggle and gestures
- Refactored responsive sidebar breakpoint (400sp for narrow windows)
- Refactored Window module directory (14 flat files into module)
- Removed ~80 redundant clippy suppression annotations
- Extended Protocol trait with capabilities() and build_command() methods
- Updated dependencies: resvg 0.46->0.47, tiny-skia 0.11->0.12

* Fri Feb 13 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.3-0
- Version bump to 0.8.3
- Added Wake On LAN from GUI (#8): context menu, auto-WoL, standalone dialog
- Fixed Flatpak libsecret build: disabled bash_completion (EROFS in sandbox)
- Fixed Flatpak libsecret 0.21.7 build: renamed gcrypt option to crypto
- Fixed Thread Safety: removed std::env::set_var from FreeRDP spawned thread
- Fixed Flatpak Machine Key: app-specific key in $XDG_DATA_HOME/rustconn/.machine-key
- Fixed Variables Dialog Panic: replaced expect() with if-let pattern
- Fixed Keyring secret-tool Check: store() validates secret-tool availability
- Fixed Flatpak CLI Paths: no hardcoded /snap/bin/ paths inside Flatpak
- Fixed Settings Dialog Performance: CLI detection moved to background threads
- Fixed Settings Clients Tab: 3s timeout, parallel detection (~15s to ~3s)
- Fixed Settings Dialog Instant Display: present() before load_settings()
- Fixed Settings Dialog Render Blocking: std::thread::spawn + mpsc + idle_add_local

* Wed Feb 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.2-0
- Version bump to 0.8.2
- Added Shared Keyring Module with generic store(), lookup(), clear(),
  and is_secret_tool_available() functions for all backends
- Added Keyring Support for All Secret Backends:
  * Bitwarden: refactored to use shared keyring module
  * 1Password: store/get/delete token in keyring
  * Passbolt: store/get/delete passphrase in keyring
  * KeePassXC: store/get/delete KDBX password in keyring
- Added Auto-Load Credentials from Keyring on settings load
- Added secret-tool availability check when toggling keyring option
- Added Passbolt Server URL Setting and UI in Secrets tab
- Added Unified Credential Save Options with mutual exclusion
- Fixed Secret Lookup Key Mismatch across all secret backends
- Fixed Passbolt Server Address Always None
- Fixed Passbolt "Open Password Vault" URL using configured server
- Fixed Variable Secrets Ignoring Preferred Backend
- Fixed Bitwarden Folder Parsing Crash on null folder IDs
- Fixed Bitwarden Vault Auto-Unlock for variable save/load
- Improved workspace dependency consistency (regex to workspace)
- Removed unused picky pin from rustconn-core
- Updated dependencies: clap, clap_builder, clap_lex, deranged

* Wed Feb 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.1-0
- Version bump to 0.8.1
- Added Passbolt secret backend via go-passbolt-cli (#6):
  * PassboltBackend implementing SecretBackend trait
  * Store, retrieve, and delete credentials as Passbolt resources
  * CLI detection and version display in Settings → Secrets
  * Server configuration status check
- Unified Secret Backends:
  * Replaced individual PasswordSource variants with single Vault variant
  * Connection dialog password source: Prompt, Vault, Variable, Inherit, None
  * Serde aliases preserve backward compatibility with existing configs
- Added Variable password source:
  * PasswordSource::Variable(String) reads credentials from named secret variable
  * Connection dialog shows variable dropdown when Variable is selected
- Variables Dialog improvements:
  * Show/Hide toggle for secret variable values
  * Load from Vault button for secret variables
  * Secret variable values auto-saved to vault on dialog save
- Fixed secret variables always using libsecret instead of configured backend
- Fixed Variable dropdown showing empty when editing connections
- Fixed Telnet backspace/delete: uses VTE native EraseBinding API (#5)
- Fixed split view left panel shrinking on nested splits

* Tue Feb 10 2026 Anton Isaiev <totoshko88@gmail.com> - 0.8.0-0
- Version bump to 0.8.0
- Added Telnet backspace/delete key configuration (#5):
  * TelnetBackspaceSends and TelnetDeleteSends enums (Automatic/Backspace/Delete)
  * Connection dialog Keyboard group with two dropdowns
  * stty erase shell wrapper in spawn_telnet() to apply key settings
  * Addresses common backspace/delete inversion issue
- Added Flatpak Telnet support:
  * GNU inetutils 2.7 built as Flatpak module
  * telnet binary available at /app/bin/ in Flatpak sandbox
  * Added to all three Flatpak manifests
- Fixed Flatpak AWS CLI: replaced awscliv2 Docker wrapper with official binary
- Fixed Flatpak Component Detection: SSM Plugin, Azure CLI, OCI CLI detection
- Fixed Flatpak Python Version: dynamic Python version in wrapper scripts
- Updated OBS _service revision from v0.5.3 to current version tag
- Updated dependencies: libc 0.2.180->0.2.181, tempfile 3.24.0->3.25.0,
  unicode-ident 1.0.22->1.0.23

* Mon Feb 09 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.9-0
- Version bump to 0.7.9
- Added Telnet protocol support (#5):
  * Full implementation across all three crates (core, CLI, GUI)
  * TelnetConfig model with host, port (default 23), extra arguments
  * Protocol trait implementation using external telnet client
  * Import/export support: Remmina, Asbru, MobaXterm, RDM
  * CLI: rustconn-cli telnet subcommand
  * GUI: connection dialog, template dialog, sidebar filter, quick connect
  * Terminal: spawn_telnet() for launching sessions
  * All property tests updated with Telnet coverage
- Fixed missing Telnet icon mapping in sidebar get_protocol_icon()
- Fixed Telnet icon: changed from network-wired-symbolic to call-start-symbolic
- Fixed ZeroTrust sidebar icon: unified to folder-remote-symbolic for all providers

* Sun Feb 08 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.8-0
- Version bump to 0.7.8
- Added Remmina password import to configured secret backend
- Fixed import error swallowing: replaced 14 unwrap_or_default() with proper error propagation
- Fixed MobaXterm import double allocation on UTF-8 conversion
- Added 50 MB file size limit in read_import_file() to prevent OOM
- Native export/import uses streaming I/O with BufWriter/BufReader
- Native import version pre-check before full deserialization
- Added centralized write_export_file() helper with BufWriter
- Consolidated export write boilerplate across all exporters
- Removed redundant TOCTOU path.exists() checks in importers
- Removed unused imports in Asbru and MobaXterm exporters
- Updated dependencies: memchr, ryu, zerocopy, zmij

* Sat Feb 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.7-0
- Version bump to 0.7.7
- Fixed keyboard shortcuts intercepting VTE terminal input:
  - Delete, Ctrl+E, Ctrl+D no longer fire when terminal has focus (#4)
  - Shortcuts now scoped to sidebar only
- Improved thread safety:
  - Audio mutex locks use graceful fallback instead of unwrap()
  - Search engine mutex locks use graceful recovery patterns
- Security: VNC client logs warning when connecting without password
- Refactored runtime consolidation:
  - Replaced 23 redundant tokio runtime calls with shared with_runtime()
- Collection optimization: snippet tags use flat_map and sort_unstable
- Dead code removal: removed deprecated credential methods and unused menu builder

* Fri Feb 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.6-0
- Version bump to 0.7.6
- Flatpak Components Manager - On-demand CLI download for Flatpak environment:
  - Menu → Flatpak Components... (visible only in Flatpak)
  - Download and install CLIs to ~/.var/app/io.github.totoshko88.RustConn/cli/
  - Supports: AWS CLI, AWS SSM Plugin, Google Cloud CLI, Azure CLI, OCI CLI,
    Teleport, Tailscale, Cloudflare Tunnel, Boundary, Bitwarden CLI, 1Password CLI, TigerVNC
  - SHA256 checksum verification, progress indicators, cancel support
- Snap Strict Confinement - Migrated from classic to strict confinement:
  - Snap-aware path resolution for data, config, and SSH directories
  - Uses embedded clients (IronRDP, vnc-rs, spice-gtk)
  - External CLIs accessed from host via system-files interface
- UI/UX Enhancements - GNOME HIG compliance improvements:
  - Accessible labels for status icons and protocol filter buttons
  - Sidebar minimum width increased to 200px
  - Connection dialog uses adaptive adw::ViewSwitcherTitle
  - Toast notifications with proper priority levels
- Settings → Clients - Improved client detection display:
  - All protocols show embedded client status with blue indicator
  - Fixed AWS SSM Plugin detection
- Dialog Widget Builders - Reusable UI components (CheckboxRowBuilder, EntryRowBuilder, etc.)
- Protocol Dialogs Refactoring - Applied widget builders to SSH, RDP, VNC, SPICE panels
- Legacy Code Cleanup - Removed unused TabDisplayMode, TabLabelWidgets types

* Fri Feb 06 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.5-0
- Version bump to 0.7.5
- Code Quality Audit - Comprehensive codebase analysis and cleanup
- Removed duplicate SSH/VNC/SPICE/ZeroTrust/RDP options code (~1850 lines)
- Extracted shared folders UI into reusable shared_folders.rs module
- Created protocol_layout.rs with ProtocolLayoutBuilder for consistent protocol UI
- Consolidated with_runtime() into async_utils.rs
- Changed FreeRDP launcher to Wayland-first (force_x11: false by default)
- Removed legacy no-op methods from terminal module
- Updated dependencies: proptest 1.9.0→1.10.0, time 0.3.46→0.3.47

* Thu Feb 05 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.4-0
- Version bump to 0.7.4
- Fixed Zero Trust Entry Field Alignment - converted all Zero Trust provider fields to adw::EntryRow
- Refactored Connection Dialog Modularization - split into dialog.rs, ssh.rs, rdp.rs, vnc.rs, spice.rs
- Refactored Import File I/O - extracted common file reading pattern into read_import_file() helper
- Refactored Protocol Client Errors - consolidated duplicate error types into unified EmbeddedClientError
- Refactored Config Atomic Writes - improved reliability with temp file + atomic rename pattern
- Added GTK Lifecycle Documentation - module-level docs explaining #[allow(dead_code)] pattern
- Code Quality - removed legacy types, standardized error patterns, reduced unnecessary clones

* Tue Feb 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.3-0
- Version bump to 0.7.3
- Fixed Azure CLI Version Parsing - version now correctly extracted from unique output format
- Fixed Flatpak XDG Config - removed unnecessary xdg-config/rustconn:create permission
- Fixed Teleport CLI Detection - changed binary from teleport to tsh
- Improved RDP Client Detection - FreeRDP 3.x with Wayland support (wlfreerdp3/xfreerdp3)
- Unified Client Install Hints - format: deb-package (rpm-package)
- Updated dependencies: bytes, flate2, regex

* Tue Feb 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.2-0
- Version bump to 0.7.2
- Flatpak Host Command Support - New flatpak module for running host commands
- Fixed Flatpak Config Access - connections and settings now persist correctly
- Fixed Split View Equal Proportions - panels now split 50/50 reliably

* Sun Feb 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.1-0
- Version bump to 0.7.1
- Refactored Sidebar - Split monolithic sidebar into modular components (TECH-03)
- Refactored Drag & Drop - Strongly typed DragPayload (TECH-04)
- Added Search Highlighting - Visual feedback for search matches (TECH-05)
- Code Quality - Async persistence fixes and cleanup

* Sun Feb 01 2026 Anton Isaiev <totoshko88@gmail.com> - 0.7.0-0
- Version bump to 0.7.0
- Fixed Asbru Import Nested Groups - two-pass algorithm preserves hierarchy
- Fixed Asbru Export Description Field - exports connection and group descriptions
- Added Group Description Field - New Group and Edit Group dialogs
- Added Asbru Global Variable Conversion - <GV:VAR> to ${VAR} syntax
- Added Variable Substitution at Connection Time
- Dialog Size Unification - Export 750×650, Import 750×800, New Group 450×550

* Sat Jan 31 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.9-0
- Version bump to 0.6.9
- Fixed Local Shell tabs not appearing in Split View "Select Tab" dialog

* Fri Jan 30 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.8-0
- Version bump to 0.6.8
- 1Password CLI Integration - New secret backend for 1Password password manager
- Bitwarden API Key Authentication - Support for automated workflows and 2FA
- Bitwarden Keyring Storage - Store master password in system keyring

* Thu Jan 29 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.7-0
- Version bump to 0.6.7

* Tue Jan 27 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.6-0
- Version bump to 0.6.6

* Sat Jan 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.5-0
- Version bump to 0.6.5

* Sat Jan 17 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.4-0
- Update to version 0.6.4
- Snap Package - New distribution format for easy installation via Snapcraft
- Classic confinement for full system access (SSH keys, network, etc.)
- Automatic updates via Snap Store
- GitHub Actions Snap Workflow - Automated builds and publishing
- RDP/VNC Performance Modes - Quality/Balanced/Speed presets for different networks
- Fixed RDP initial resolution matching actual widget size
- Fixed RDP dynamic resolution with debounced reconnect (500ms)
- Fixed sidebar fixed width (no longer resizes with window)
- Fixed RDP cursor colors (BGRA→ARGB conversion)
- Updated ironrdp 0.13 → 0.14, ironrdp-tokio 0.7 → 0.8

* Thu Jan 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.3-0
- Update to version 0.6.3
- Bitwarden CLI Integration - New secret backend for Bitwarden password manager
- Password Manager Detection - Automatic detection of installed managers
- Enhanced Secrets Settings UI - Improved backend selection with dynamic config
- Detects GNOME Secrets, KeePassXC, KeePass2, Bitwarden CLI, 1Password CLI

* Thu Jan 15 2026 Anton Isaiev <totoshko88@gmail.com> - 0.6.2-0
- Update to version 0.6.2
- MobaXterm Import/Export - Full support for .mxtsessions files
- Connection History Button - Quick access from sidebar toolbar
- Run Snippet from Context Menu - Right-click on connection → "Run Snippet..."
- Persistent Search History - Up to 20 recent searches saved across sessions
- Updated quick-xml 0.38 → 0.39, resvg 0.45 → 0.46

* Sun Jan 11 2026 Anton Isaiev <totoshko88@gmail.com> - 0.5.9-0
- Update to version 0.5.9
- Migrated Settings dialog from deprecated PreferencesWindow to PreferencesDialog
- Updated libadwaita feature from v1_4 to v1_5
- Migrated Template dialog to modern libadwaita patterns
- Fixed Zero Trust (AWS SSM) connection status icon showing as failed
- Fixed remote-viewer version parsing in Settings Clients tab
- Fixed SSH Agent key selection when connecting
- Improved agent key dropdown display in Connection Dialog

* Wed Jan 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.5.8-0
- Update to version 0.5.8
- Fixed SSH Agent "Add Key" button - now opens file chooser to select any SSH key file
- Fixed SSH Agent "+" buttons in Available Key Files list - now load keys with passphrase dialog
- Fixed SSH Agent "Remove Key" (trash) button - now actually removes keys from the agent
- Fixed SSH Agent Refresh button - updates both loaded keys and available keys lists

* Wed Jan 07 2026 Anton Isaiev <totoshko88@gmail.com> - 0.5.7-0
- Update to version 0.5.7
- Fixed Test button in New Connection dialog (async runtime issue with GTK)
- Updated dependencies: h2, proc-macro2, quote, rsa, rustls, serde_json, url, zerocopy
- Note: sspi and picky-krb kept at previous versions due to rand_core compatibility

* Sat Jan 03 2026 Anton Isaiev <totoshko88@gmail.com> - 0.5.5-0
- Update to version 0.5.5
- Added Kiro steering rules for development workflow
- Rename action in sidebar context menu for connections and groups
- Double-click on import source to start import
- Double-click on template to create connection from it
- Group dropdown in Connection dialog for selecting parent group
- Info tab for viewing connection details (replaces popover)
- Default alphabetical sorting with drag-drop reordering support
- Toast notification system for non-blocking user feedback
- User-friendly error display utilities
- GUI utility module with safe display access
- Form validation module with visual feedback
- Accessibility improvements on sidebar and terminal tabs
- Keyboard shortcuts help dialog (Ctrl+? or F1)
- Empty state widgets for no connections/search results/sessions
- Color scheme toggle in Settings dialog (System/Light/Dark)
- CSS animations for connection status
- Enhanced drag-drop visual feedback

* Fri Jan 02 2026 Anton Isaiev <totoshko88@gmail.com> - 0.5.3-0
- Update to version 0.5.3
- UI Unification: All dialogs now use consistent 750×500px dimensions
- Connection history recording for all protocols
- Protocol-specific tabs in Template Dialog
- Connection history and statistics dialogs
- Common embedded widget trait for RDP/VNC/SPICE
- Quick Connect supports RDP and VNC with templates
- Refactored terminal.rs into modular structure
- Updated gtk4 dependency to 0.10.2

* Mon Dec 29 2025 Anton Isaiev <totoshko88@gmail.com> - 0.5.2-0
- Update to version 0.5.2
- Refactored window.rs, embedded_rdp.rs, sidebar.rs, embedded_vnc.rs into modular structure
- Fixed tab icons, Snippet dialog Save button, Template dialog layout
- Added wayland-native feature flag with gdk4-wayland integration
- CI improvements: libadwaita-1-dev, property tests job, OBS changelog generation

* Sun Dec 28 2025 Anton Isaiev <totoshko88@gmail.com> - 0.5.1-0
- Update to version 0.5.1
- CLI: Wake-on-LAN, snippet, group management commands
- CLI: Connection list filters (--group, --tag)
- CLI: Native format (.rcn) support for import/export
- Search debouncing with visual spinner indicator
- Clipboard file transfer UI for embedded RDP sessions
- Dead code cleanup and documentation improvements

* Sat Dec 27 2025 Anton Isaiev <totoshko88@gmail.com> - 0.5.0-0
- Update to version 0.5.0
- RDP clipboard file transfer support (CF_HDROP format)
- RDPDR directory change notifications and file locking
- Native SPICE protocol embedding
- Performance optimizations (lock-free audio, optimized search)
- Fixed SSH Agent key discovery

