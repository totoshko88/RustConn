# RustConn OBS Packaging

Build files for the [Open Build Service](https://build.opensuse.org/package/show/home:totoshko88:rustconn/rustconn).

## Supported Distributions

| Distribution | Version | Rust Source |
|-------------|---------|-------------|
| openSUSE Tumbleweed | Rolling | System (devel:languages:rust) |
| openSUSE Slowroll | Rolling | Bundled toolchain |
| openSUSE Leap | 16.0 | devel:languages:rust |
| Fedora | 44 | Bundled toolchain |
| Fedora | 43 | Bundled toolchain |
| Debian | 13 (Trixie) | Bundled toolchain |
| Ubuntu | 26.04 LTS | Bundled toolchain |
| Ubuntu | 24.04 LTS | Bundled toolchain |

Every repository builds for x86_64 only (`_meta`).

This table used to carry GTK4 and libadwaita version columns per distro. They are
gone on purpose. Nothing read them, they needed an edit every time any of these
eight distros moved, and they were wrong: they claimed GTK 4.18 for Fedora 43/44,
Tumbleweed and Ubuntu 26.04, all of which carried 4.20 or 4.22 then — Ubuntu 26.04 was
measured at GTK 4.22.4 with libadwaita 1.9.1 on 2026-09-03. A version number
written down here is a number nobody re-checks, so the build no longer depends on
one: `rustconn.spec` and `debian.rules` ask `pkg-config` at build time.

**MSRV:** 1.95 (Minimum Supported Rust Version)

### Rust Toolchain Strategy

- **openSUSE Tumbleweed and Leap 16.0:** System Rust from `devel:languages:rust` repository (1.95+)
- **openSUSE Slowroll:** Bundled standalone toolchain. The `devel:languages:rust`
  repository it shares with Tumbleweed builds Rust against Factory's glibc, which
  Slowroll, a delayed Factory snapshot, lags behind, so that Rust cannot be installed
  there whenever Factory bumps a glibc symbol version (see the comment above
  `bundled_rust` in `rustconn.spec`)
- **Fedora:** Bundled standalone toolchain (`rust-toolchain.tar.zst`) — system Rust may lag behind MSRV
- **Debian/Ubuntu:** Bundled standalone toolchain — system Rust is too old

`scripts/obs-publish.sh` packs the bundled toolchain from the sysroot of the Rust
that the publishing job runs, which for a release tag is the version pinned in
`rust-toolchain.toml`.

### Feature Flags

`rustconn.spec` and `debian.rules` both pick the version features at build time
with `pkg-config --atleast-version`, highest match first. There is no distro table
to keep in step, and a distro that moves up gets the newer features on its next
rebuild without a commit here.

| Flag | Enabled when |
|------|--------------|
| `adw-1-10` / `adw-1-8` / `adw-1-7` / `adw-1-6` | `libadwaita-1` ≥ 1.10 / 1.8 / 1.7 / 1.6 |
| `gtk-4-24` / `gtk-4-22` / `gtk-4-20` / `gtk-4-18` | `gtk4` ≥ 4.24 / 4.22 / 4.20 / 4.18 |
| `vte-0-84` / `vte-0-78` | `vte-2.91-gtk4` ≥ 0.84 / 0.78 |
| `web-embedded` | `webkitgtk-6.0` present |
| (none of the above) | the workspace floor: GTK 4.14, libadwaita 1.5, VTE 0.76 |

Two traps this arrangement exists to avoid; the second one had already shipped:

- **`--atleast-version`, never a glob over `--modversion`.** A `case` pattern of
  `1.8*|1.9*` does not match libadwaita `1.10`, so the first distro to ship 1.10
  would have dropped silently to the 1.5 baseline.
- **In `debian.rules`, nothing but backslash-continued lines may follow the
  comment block in `override_dh_auto_build`.** A comment inside the continuation
  chain ends it, and make gives each chain its own shell, so variables assigned
  before the comment are empty by the time `cargo` runs. That is what happened
  before 0.21.5: every OBS Debian and Ubuntu package was built with no `adw-1-*`
  feature and no `web-embedded`, because one comment sat in the middle of the
  recipe. Only VTE survived, having been detected after the last comment.

To see what a build actually chose, look for the `=== gtk4 … | libadwaita … ===`
line in the OBS build log. `debian.rules` prints each detected version next to the
flag it selected, `rustconn.spec` the three versions followed by the whole
`--features` list. That line is the check that would have caught both traps.

## File Structure

| File | Purpose |
|------|---------|
| `_meta` | OBS project metadata (repositories, architectures) |
| `_service` | Source download service (git tag checkout) |
| `_multibuild` | Multi-build flavors `standard` and `appimage`. Never uploaded (see [CI Automation](#ci-automation)), so OBS builds one package with no flavors |
| `rustconn.spec` | RPM spec for openSUSE / Fedora |
| `rustconn.changes` | RPM changelog (OBS format) |
| `rustconn.dsc` | Debian source control, `3.0 (quilt)` form — **not the file OBS builds from**, see below |
| `debian.dsc` | Debian source control, `1.0` form — **this is the live one** |
| `debian.changelog` | Debian changelog |
| `debian.control` | Debian build/runtime dependencies |
| `debian.copyright` | Debian copyright file |
| `debian.rules` | Debian build rules |
| `AppImageBuilder.yml` | appimage-builder recipe. Uploaded, but no repository in `_meta` builds an AppImage; the release AppImage is built by `release.yml` with linuxdeploy |
| `rustconn.rpmlint.toml` | rpmlint filters for `rustconn.spec`, read by the `rpm-spec` CI job. Never uploaded |

### Which `.dsc` is live

`scripts/obs-publish.sh` uploads **`debian.dsc`** and rewrites its `Version:`,
`DEBTRANSFORM-TAR:` and `Files:` lines; it never uploads `rustconn.dsc`, and the
OBS package has no such file. Nothing reads `rustconn.dsc` but
`scripts/bump-version.sh`, which writes its version, and `scripts/release.sh`,
which checks it. Treat `debian.dsc` as the authority. Their `Build-Depends` lines
are held identical deliberately: when they drifted, `rustconn.dsc` was missing
`libadwaita-1-dev` altogether, which is exactly the kind of difference nobody
notices in a file that is never built. `.dsc` is a strict deb822 file with no
comment syntax, hence this note lives here.

## Build Dependencies

The lists below repeat `BuildRequires` in `rustconn.spec` and `Build-Depends` in
`debian.control`; those two files are the authority.

### RPM (openSUSE)

```
cargo >= 1.95, rust >= 1.95, cargo-packaging    # not on Slowroll (bundled toolchain)
pkgconfig(gtk4) >= 4.14, pkgconfig(vte-2.91-gtk4) >= 0.76, pkgconfig(libadwaita-1) >= 1.5
pkgconfig(webkitgtk-6.0), pkgconfig(javascriptcoregtk-6.0)    # not on Leap 16.0, which has no WebKitGTK 6.0
pkgconfig(dbus-1), pkgconfig(openssl), alsa-devel
desktop-file-utils, zstd, gcc, make, gettext-tools
```

### RPM (Fedora)

```
pkgconfig(gtk4) >= 4.14, pkgconfig(vte-2.91-gtk4) >= 0.76, pkgconfig(libadwaita-1) >= 1.5
pkgconfig(webkitgtk-6.0), pkgconfig(javascriptcoregtk-6.0)
pkgconfig(dbus-1), pkgconfig(openssl), alsa-lib-devel
desktop-file-utils, zstd, gcc, make, gettext-devel
# Rust provided via bundled toolchain (rust-toolchain.tar.zst)
```

### DEB (Debian / Ubuntu)

```
debhelper-compat (= 13)
libgtk-4-dev (>= 4.14), libvte-2.91-gtk4-dev (>= 0.76), libadwaita-1-dev (>= 1.5)
libwebkitgtk-6.0-dev, libdbus-1-dev, libssl-dev, libasound2-dev
pkg-config, zstd, gettext
# Rust provided via bundled toolchain (rust-toolchain.tar.zst)
```

A change to this list goes into `debian.control`, `debian.dsc` and `rustconn.dsc`
alike. OBS installs the build chroot from the `Build-Depends` of `debian.dsc`, and
`dpkg-checkbuilddeps` then checks the chroot against `debian.control`; the comment
above `Build-Depends` in `debian.control` records what each kind of drift did.

## CI Automation

A pushed release tag runs the `update-obs` job of the Release workflow
(`.github/workflows/release.yml`) once the GitHub release exists. **OBS Update
(Manual)** (`.github/workflows/obs-update.yml`) does the same for a version you
name. Both run `scripts/obs-publish.sh`, which:

1. Builds `vendor.tar.zst` (`cargo vendor --locked`) and `rust-toolchain.tar.zst`,
   deletes the old copies on OBS and checks the package out with `osc`
2. Prepends this version's `CHANGELOG.md` section to the OBS copies of
   `rustconn.changes` and `debian.changelog`, once per version
3. Copies `rustconn.spec`, `debian.control`, `debian.rules`, `debian.copyright`,
   `debian.dsc`, `AppImageBuilder.yml`, `_service` and the repository root's
   `cargo_config` over the OBS copies, and uploads both archives
4. Commits with `osc` when anything changed, then triggers a rebuild of every
   repository

The OBS package is a copy, not a checkout, and the script uploads nothing else. It
never uploads `_meta` (applied by hand, see
[Update Project Metadata](#update-project-metadata)), `_multibuild`,
`rustconn.dsc`, `rustconn.rpmlint.toml`, or the repository's `rustconn.changes`
and `debian.changelog`: OBS keeps its own history of those two. On 2026-12-03
(revision 739) the package held exactly the uploaded files and the two archives.
The step-by-step flow is in
[docs/CI_BUILD_FLOW.md](../../docs/CI_BUILD_FLOW.md#obs-update-flow).

### Required GitHub Secrets

| Secret | Description |
|--------|-------------|
| `OBS_USERNAME` | Login for build.opensuse.org |
| `OBS_PASSWORD` | Password for build.opensuse.org |

## Manual Operations

### Project Setup

```bash
# Install osc
# openSUSE: sudo zypper install osc
# Fedora:   sudo dnf install osc

# Checkout project
osc checkout home:totoshko88:rustconn/rustconn
cd home:totoshko88:rustconn/rustconn
```

### Update Project Metadata

```bash
# Apply _meta (add/remove repositories)
osc meta prj home:totoshko88:rustconn -F packaging/obs/_meta
```

### Useful Commands

```bash
# Build status for all repos
osc results home:totoshko88:rustconn rustconn

# Build log for a specific repo
osc buildlog home:totoshko88:rustconn rustconn Fedora_43 x86_64

# Local test build
osc build openSUSE_Tumbleweed x86_64

# Trigger rebuild (all repos)
osc rebuild home:totoshko88:rustconn rustconn

# Trigger rebuild (single repo)
osc rebuild home:totoshko88:rustconn rustconn Fedora_43 x86_64
```

## Installation

See [docs/INSTALL.md](../../docs/INSTALL.md) for per-distro installation commands.

All packages: https://build.opensuse.org/package/show/home:totoshko88:rustconn/rustconn

## Troubleshooting

### Rust version too old

On Tumbleweed and Leap 16.0 the spec build-requires `cargo >= 1.95` and
`rust >= 1.95`; when `devel:languages:rust` has nothing that new, OBS marks the
repository *unresolvable* instead of starting the build.

Slowroll, Fedora and Debian/Ubuntu builds use the bundled Rust toolchain
(`rust-toolchain.tar.zst`), unpacked in `%prep` of `rustconn.spec` or in
`override_dh_auto_configure` of `debian.rules`. If the archive is missing or
corrupt, the build stops at the `tar --zstd -xf` that unpacks it. To upload it
again, run **OBS Update (Manual)** for the released version:
`scripts/obs-publish.sh` builds both archives anew and replaces the OBS copies.

### ALSA not found

The `rdp-audio` feature links ALSA through `cpal`. The build dependency is already
listed: `alsa-devel` (openSUSE) and `alsa-lib-devel` (Fedora) in `rustconn.spec`,
`libasound2-dev` in `debian.control` and both `.dsc` files. A new target adds its
distribution's ALSA development package in the same place.

### GTK4 version mismatch

Requires GTK4 ≥ 4.14, with libadwaita 1.5 and VTE 0.76 (the floors in the spec's
`BuildRequires` and the Debian `Build-Depends`). Available in:
- openSUSE Tumbleweed / Slowroll / Leap 16.0
- Fedora 43+
- Ubuntu 24.04+
- Debian 13+

### VTE package name differs

- openSUSE: `libvte-2_91-0` / `vte-devel`. The one library package holds the GTK 3
  and GTK 4 builds and provides `vte`, the name the spec's `Requires` uses;
  `vte-devel` provides `pkgconfig(vte-2.91-gtk4)` (checked on Tumbleweed)
- Fedora: `vte291-gtk4` / `vte291-gtk4-devel`
- Debian/Ubuntu: `libvte-2.91-gtk4-0` / `libvte-2.91-gtk4-dev`
