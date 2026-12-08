# CI & Build Flow

This document describes the complete CI/CD pipeline for RustConn, including
GitHub Actions workflows, OBS (Open Build Service) packaging, and Flathub releases.

## Overview

```mermaid
graph LR
    Push[git push main] --> CI[CI Checks]
    Push --> CodeQL[CodeQL]
    Push --> LP[snapcraft.io Builds]
    LP --> SnapEdge[Snap Store edge]
    Tag[git push v*] --> Release[Release Workflow]
    Tag --> Flathub[Flathub Update]
    Release --> GHRelease[GitHub Release]
    Release --> SnapCand[Snap Store candidate]
    Release --> OBS[OBS Update]
    Release --> Brew[Homebrew tap]
    SnapCand -->|manual promote| SnapStable[Snap Store stable]
    OBS --> RPM[openSUSE/Fedora RPMs]
    OBS --> DEB[Debian/Ubuntu DEBs]
```

## CI Checks (`ci.yml`)

Runs on every push to `main` and `develop`, on pull requests to `main`, and on
demand (`workflow_dispatch`). Pushing a tag does not start it, because its `push`
trigger lists branches only. A newer run on the same ref cancels the one still in
progress.

```mermaid
graph TD
    Push[Push / PR] --> Build[check, clippy + rustdoc, msrv, feature-powerset]
    Push --> Tests[test, test-core, property-tests, gui-tests, gui-smoke]
    Push --> Gates[fmt, hygiene, i18n, cargo-deny]
    Push --> Pack[rpm-spec, packaging-metadata, macos-sys, macos-formula, nix]
    Push --> Semver[semver-core, advisory]
    Build --> Gate[ci-success]
    Tests --> Gate
    Gates --> Gate
    Pack --> Gate
```

| Job | What it does |
|-----|-------------|
| `check` | `cargo check --all-targets` |
| `fmt` | `cargo fmt --all -- --check` |
| `hygiene` | The toolchain in `rust-toolchain.toml` equals `RUST_TOOLCHAIN` in `ci.yml` and `release.yml`; `scripts/check-ai-docs.sh`; `scripts/check-dup-deps.sh`; `typos`; `cargo-machete`; on a pull request, Conventional Commit subjects for the commits it adds |
| `i18n` | `scripts/check-i18n-escapes.sh`, `check-potfiles.sh`, `check-jump-host-wiring.sh`, `check-feature-ladders.sh`, `check-css.sh`, `check-pot-current.sh` and `check-po-complete.sh` |
| `clippy` | Cleans the workspace crates, runs `cargo clippy --all-targets -- -D warnings`, fails if the log shows nothing was compiled, then runs `cargo doc --no-deps --document-private-items` with `RUSTDOCFLAGS=-D warnings` |
| `test` | `cargo nextest run --workspace`, `cargo test --workspace --doc`, `cargo nextest run -p rustconn-cli --features full` |
| `test-core` | `cargo nextest run -p rustconn-core --all-features` and its doctests, without the GUI dependencies |
| `property-tests` | `cargo nextest run -p rustconn-core --all-features --test property_tests` (25-minute timeout) |
| `gui-tests` | The ignored GUI tests under Xvfb (`scripts/run-ignored-gui-tests.sh`) |
| `gui-smoke` | Builds `rustconn` and starts it under Xvfb (`scripts/gui-smoke.sh`) |
| `rpm-spec` | `rpmspec -P` and `rpmlint` on `packaging/obs/rustconn.spec` |
| `msrv` | `cargo check --all-targets` on Rust 1.95; `RUSTUP_TOOLCHAIN=1.95.0` overrides `rust-toolchain.toml`, and the job fails if another compiler runs |
| `cargo-deny` | Advisories, bans, licences and sources per `deny.toml`, which holds the advisory ignore list. It replaced the separate cargo-audit job |
| `macos-sys` | Clippy and tests of the five `rustconn-*-sys` crates on macOS |
| `macos-formula` | `ruby -c` and `brew style` on `packaging/macos/rustconn.rb` and a check of the committed icon; the build from source is informational (`continue-on-error`) |
| `semver-core` | `cargo semver-checks` of `rustconn-core` against the latest tag. Advisory: `continue-on-error`, and not part of `ci-success` |
| `feature-powerset` | `cargo hack --feature-powerset --depth 2 check` for `rustconn-core` and `rustconn-cli` |
| `packaging-metadata` | `desktop-file-validate` on the desktop entry, also after merging its translations, and `appstreamcli validate --strict` on the metainfo |
| `nix` | `nix flake check --no-build` and `nix build`. On a pull request it runs only when the flake, a `Cargo.toml`, `Cargo.lock` or `packaging/nixpkgs/` changed |
| `ci-success` | Fails when any job except `semver-core` failed or was cancelled |

### Caching

Each cargo job caches through `Swatinem/rust-cache` under a prefix of its own
(`<os>-cargo`, `<os>-cargo-clippy`, `<os>-cargo-test`, …). The cache is keyed on
the toolchain, `Cargo.lock` and the job, and rust-cache prunes stale entries
itself. A restored `target/` cannot hide a clippy warning, because the `clippy`
job cleans the workspace crates before it runs and fails when nothing was
compiled.

## Release Workflow (`release.yml`)

Triggered by pushing a version tag (`v*`). This is the **single unified release workflow**
that builds all package formats, publishes to Snap Store, creates the GitHub Release,
and updates OBS and the Homebrew tap. It can also be started by hand
(`workflow_dispatch`); on a branch that run only builds the four packages, because
the release, Snap, OBS and Homebrew jobs run for a tag ref only.

```mermaid
graph TD
    Tag[git push tag vX.Y.Z] --> BuildDeb[Build .deb]
    Tag --> BuildRPM[Build .rpm]
    Tag --> BuildAppImage[Build AppImage]
    Tag --> BuildFlatpak[Build .flatpak]

    BuildDeb --> |ubuntu-24.04| DebArtifact[rustconn_X.Y.Z_amd64.deb]
    BuildRPM --> |fedora:44 container| RPMArtifact[rustconn-X.Y.Z-1.fc44.x86_64.rpm]
    BuildAppImage --> |ubuntu-24.04| AppImageArtifact[RustConn-X.Y.Z-x86_64.AppImage]
    BuildFlatpak --> |gnome-50 container| FlatpakArtifact[RustConn-X.Y.Z.flatpak]

    DebArtifact --> Release[Create GitHub Release]
    RPMArtifact --> Release
    AppImageArtifact --> Release
    FlatpakArtifact --> Release

    Release --> UpdateOBS[Update OBS Package]
    Release --> Brew[Update Homebrew Tap]
    Release --> SnapAmd64[Build Snap amd64]
    Release --> SnapArm64[Build Snap arm64]
    SnapAmd64 --> |LXD + snapcraft| SnapStore[Snap Store candidate]
    SnapArm64 --> |LXD + snapcraft, native arm runner| SnapStore
    SnapAmd64 --> |best-effort attach| SnapAsset[.snap files on GitHub Release]
    SnapArm64 --> |best-effort attach| SnapAsset
```

> **Snap runs *after* the release** (like `update-obs` / `update-homebrew`).
> snapcraft + LXD are slow and occasionally flaky, so the GitHub Release must
> not be gated on it. The release is created from `.deb`/`.rpm`/`.AppImage`/`.flatpak`
> first; the `.snap` files are then built, published to the store, and attached
> to the existing release on a best-effort basis.
>
> **Dual-architecture:** `build-snap` is a `fail-fast: false` matrix of
> `ubuntu-24.04` (amd64) and `ubuntu-24.04-arm` (arm64). Both arches build in
> parallel on native runners (no QEMU emulation) and publish to `candidate`.
> Because the publish/attach steps are `continue-on-error`, a failure of
> *either* architecture does not gate the release or block the other arch.
> arm64 is best-effort.

### Build Jobs

| Job | Runner | Output |
|-----|--------|--------|
| `build-deb` | ubuntu-24.04 | `rustconn_X.Y.Z_amd64.deb` |
| `build-rpm` | fedora:44 container | `rustconn-X.Y.Z-1.fc44.x86_64.rpm` |
| `build-appimage` | ubuntu-24.04 + linuxdeploy | `RustConn-X.Y.Z-x86_64.AppImage` |
| `build-snap` | the reusable `snap-build.yml`: matrix ubuntu-24.04 (amd64) + ubuntu-24.04-arm (arm64), each with LXD + snapcraft | `rustconn_X.Y.Z_amd64.snap` + `rustconn_X.Y.Z_arm64.snap` |
| `build-flatpak` | ubuntu-26.04, container `ghcr.io/flathub-infra/flatpak-github-actions:gnome-50`; the manifest names the GNOME 51 runtime | `RustConn-X.Y.Z.flatpak` |

The deb, RPM and AppImage binaries are built with `cargo auditable`, which embeds
the dependency list in the binary. The RPM is built on Rust 1.95, the MSRV, and
picks its `adw-1-*`, `gtk-4-*` and `vte-0-*` features with
`pkg-config --atleast-version` inside the container.

### Snap Store Channels

Two publishers feed the Snap Store, each owning its own channel:

| Channel | Source | Contents |
|---------|--------|----------|
| `edge` | snapcraft.io Builds (Launchpad), triggered by every push to `main` | Rolling builds of `main` HEAD |
| `candidate` | `release.yml` `build-snap` job, triggered by version tags | Exact released code, CI provenance — both `amd64` and `arm64` revisions are uploaded |
| `stable` | Manual promote of a tested `candidate` revision | What `snap install rustconn` delivers |

Promote with `snapcraft release rustconn <revision> latest/stable` (or
drag-and-drop on snapcraft.io/rustconn/releases) after testing the
candidate revision.

The store setting **"Update metadata on release"** is enabled: when a
revision lands in `stable`, the store listing (title, summary, description,
links) is regenerated from that revision's `snapcraft.yaml`. Do not edit the
Listing page by hand — it would be overwritten (and disables the sync).
Screenshots and banner are managed separately on the Listing page and are
not affected.

The CI publish step uses `continue-on-error: true` — if the upload fails
(e.g., awaiting manual review/approval on Snap Store), the job still
succeeds. The `.snap` is then attached to the already-created GitHub Release
on a best-effort basis (a failure there does not affect the store publish or
the release itself).

### GitHub Release Artifacts

The `release` job collects artifacts from the four blocking build jobs
(`.deb`, `.rpm`, `.AppImage`, `.flatpak`) and creates the GitHub Release. The
`.snap` is attached afterwards by the post-release `build-snap` job, so it may
appear on the release a few minutes later (or be absent if snapcraft failed —
without blocking the release).

The same job signs SLSA build provenance for the four files
(`actions/attest-build-provenance`; check a download with
`gh attestation verify <file> --repo totoshko88/RustConn`) and attaches a
`SHA256SUMS` file for them. Neither covers the `.snap`, which the Snap Store
signs.

### Homebrew Tap (macOS)

After the GitHub Release is created, the `update-homebrew` job downloads the
source tarball of the tag (with retry + `tar -tzf` integrity check), computes
its SHA-256, and pushes an updated formula to `totoshko88/homebrew-rustconn`.
The formula is `packaging/macos/rustconn.rb` from the tagged tree with only its
`url` and `sha256` replaced, and a re-run for the same version commits nothing.

### Supply-Chain Hygiene for Downloaded Tools

Build-time tools fetched from the network are pinned and verified:

| Tool | Where | Protection |
|------|-------|-----------|
| `flatpak-cargo-generator.py` | release.yml, flatpak.yml, flathub-update.yml | Pinned commit URL + SHA-256 check |
| `linuxdeploy-plugin-gtk.sh` | release.yml (AppImage) | Pinned commit URL + SHA-256 check |
| `linuxdeploy-x86_64.AppImage` | release.yml (AppImage) | `continuous` tag has unstable checksums → retry ×5 + ELF magic check |
| Homebrew source tarball | release.yml | retry ×5 + `tar -tzf` integrity check |

When bumping the pinned commits, recompute the SHA-256 of the fetched file
and update both values together.

## OBS Update Flow

The `update-obs` job runs after the GitHub Release is created. OBS VMs have no internet
access, so all dependencies must be bundled as tarballs. The job runs
`scripts/obs-publish.sh X.Y.Z`; `obs-update.yml` runs the same script by hand for
a tag you name. A re-run for the same version prepends no second changelog entry.

```mermaid
sequenceDiagram
    participant CI as GitHub Actions
    participant OBS as build.opensuse.org

    CI->>CI: cargo vendor --locked → vendor.tar.zst
    CI->>CI: Rust sysroot → rust-toolchain.tar.zst
    CI->>OBS: Delete the old tarballs, osc checkout package
    CI->>CI: Extract this version's entries from CHANGELOG.md
    CI->>OBS: Prepend the rustconn.changes entry
    CI->>OBS: Copy rustconn.spec, debian.control, debian.rules, debian.copyright, debian.dsc, AppImageBuilder.yml, _service, cargo_config from the repo
    CI->>OBS: Re-apply the version fields (safety net for a manual run)
    CI->>OBS: Prepend the debian.changelog entry
    CI->>OBS: Upload vendor.tar.zst and rust-toolchain.tar.zst
    CI->>OBS: osc addremove, osc commit when something changed
    CI->>OBS: osc rebuild (all targets)

    OBS->>OBS: Source service: git clone of the tag → rustconn-X.Y.Z.tar.xz
    OBS->>OBS: Build 8 targets in parallel
```

The OBS package is a copy, not a checkout: a file the script does not copy keeps
whatever was last uploaded. The repository is the source of truth for the copied
files, and OBS keeps the accumulated history of `rustconn.changes` and
`debian.changelog`.

### OBS Build Targets

```mermaid
graph TD
    OBS[OBS Package] --> TW[openSUSE Tumbleweed]
    OBS --> SR[openSUSE Slowroll]
    OBS --> Leap[openSUSE Leap 16.0]
    OBS --> Fed44[Fedora 44]
    OBS --> Fed43[Fedora 43]
    OBS --> Deb[Debian 13 Trixie]
    OBS --> U24[Ubuntu 24.04 LTS]
    OBS --> U26[Ubuntu 26.04 LTS]

    TW --> |rustconn.spec| RPM1[.rpm]
    SR --> |rustconn.spec + rust-toolchain| RPM2[.rpm]
    Leap --> |rustconn.spec| RPM3[.rpm]
    Fed44 --> |rustconn.spec + rust-toolchain| RPM4[.rpm]
    Fed43 --> |rustconn.spec + rust-toolchain| RPM5[.rpm]
    Deb --> |debian.dsc + rust-toolchain| DEB1[.deb]
    U24 --> |debian.dsc + rust-toolchain| DEB2[.deb]
    U26 --> |debian.dsc + rust-toolchain| DEB3[.deb]
```

### How Rust is Provided per Target

| Target | Rust source | Why |
|--------|------------|-----|
| openSUSE Tumbleweed | `devel:languages:rust` repo | System Rust may lag behind MSRV |
| openSUSE Slowroll | `rust-toolchain.tar.zst` | `devel:languages:rust` builds Rust against Factory's newer glibc, which Slowroll cannot satisfy |
| openSUSE Leap 16.0 | `devel:languages:rust` repo | System Rust too old |
| Fedora 44 | `rust-toolchain.tar.zst` | System Rust has been below the MSRV |
| Fedora 43 | `rust-toolchain.tar.zst` | System Rust has been below the MSRV |
| Debian 13 | `rust-toolchain.tar.zst` | No Rust in repos >= 1.95, no internet |
| Ubuntu 24.04 | `rust-toolchain.tar.zst` | System Rust is only 1.75 (MSRV requires 1.95), no internet for rustup |
| Ubuntu 26.04 | `rust-toolchain.tar.zst` | May have Rust 1.95+, but bundled for consistency |

### Version Feature Flags

`rustconn.spec` and `debian.rules` pick the `adw-1-*`, `gtk-4-*` and `vte-0-*`
features at build time with `pkg-config --atleast-version`, newest rung first, and
add `web-embedded` when `webkitgtk-6.0` is present. There is no distro table to
keep in step: a distro that moves to a newer libadwaita, GTK or VTE gets the newer
feature on its next rebuild. The rungs are listed in
[packaging/obs/README.md](../packaging/obs/README.md#feature-flags).
`scripts/check-feature-ladders.sh` (CI `i18n` job) compares the ladders of the
packaging channels and fails when they disagree; the files it reads are listed
at its top.

## Flathub Release (Semi-automated)

Flathub updates are semi-automated. The `flathub-update.yml` workflow generates the
necessary files, but the PR to Flathub must be created manually, by the
maintainer: Flathub's generative AI policy keeps AI tools away from its manifests
and pull requests ([packaging/AGENTS.md](../packaging/AGENTS.md#flathub-is-maintainer-only)).

```mermaid
sequenceDiagram
    participant Dev as Developer
    participant GH as GitHub Actions
    participant FH as flathub/io.github.totoshko88.RustConn

    Dev->>GH: Push tag vX.Y.Z
    GH->>GH: Generate cargo-sources.json
    GH->>GH: Set the manifest's tag and pin the tag's commit
    GH->>GH: Upload artifact: flathub-update-vX.Y.Z

    Dev->>Dev: Download artifact
    Dev->>FH: Create branch
    Dev->>FH: Upload manifest + cargo-sources.json
    Dev->>FH: Create PR "Update to vX.Y.Z"
    FH->>FH: Flathub CI builds and tests
    FH->>FH: Merge → published to Flathub
```

### Flathub Update Steps

1. Wait for `flathub-update.yml` to complete after tagging
2. Download the `flathub-update-vX.Y.Z` artifact from GitHub Actions
3. Go to https://github.com/flathub/io.github.totoshko88.RustConn
4. Create a new branch, upload `io.github.totoshko88.RustConn.yml` and `cargo-sources.json`
5. Create a PR — Flathub CI will build and test automatically
6. After CI passes, merge the PR — the update is published to Flathub

Note: Flathub Bot opens PRs for the modules whose sources carry `x-checker-data` in
the manifest, and the `rustconn` module is one of them: a new `v*` tag in this
repository gets a bot PR that moves the module to it. Those PRs change only the
manifest and do not regenerate `cargo-sources.json`, so a bot PR that moves the
`rustconn` module fails to build once the new tag's `Cargo.lock` needs a crate the
previous release's `cargo-sources.json` does not carry. Open the update PR from the
`flathub-update-vX.Y.Z` artifact instead (the steps above), or regenerate
`cargo-sources.json` on the bot's branch before merging. Bot PRs are not merged
automatically: `packaging/flathub/flathub.json` sets
`automerge-flathubbot-prs: true`, but Flathub reads `flathub.json` only from the
app's Flathub repository, which holds just the manifest and `cargo-sources.json`, so
the setting has no effect.

## Standalone Workflows (Manual Testing)

These workflows are triggered only via `workflow_dispatch` for manual testing:

| Workflow | Purpose |
|----------|---------|
| `flatpak.yml` | Test Flatpak build without creating a release |
| `snap.yml` | Test Snap build without publishing (dual-arch matrix: amd64 + arm64) |
| `obs-update.yml` | Publish a given tag to OBS again with `scripts/obs-publish.sh`, for example after a failed `update-obs` |

The snap build/verify steps live once in the reusable `snap-build.yml`
(`workflow_call`). `snap.yml` calls it build-only; `release.yml`'s `build-snap`
job calls it with `publish: true` to add the Snap Store upload and the
release-attach. Edit the shared steps there, not in either caller.

## CLI Version Check (`check-cli-versions.yml`)

Runs weekly (Monday 06:00 UTC) and on demand. `scripts/check-cli-versions.sh`
checks that the endpoints from which kubectl, Tailscale, Teleport, Boundary,
Hoop.dev, the Bitwarden CLI and the 1Password CLI resolve their latest version at
install time still answer, and whether TigerVNC, the one pinned component, has a
newer release. The other components, cloudflared among them, are listed in the
script with the reason they are not checked. When something needs attention, the
workflow opens or updates a "CLI version updates available" issue.

## Other Scheduled Workflows

| Workflow | When | What it does |
|----------|------|--------------|
| `check-rsa-advisory.yml` | Mondays 06:00 UTC, on demand | `scripts/check-rsa-advisory.sh` re-checks the accepted RUSTSEC-2023-0071 (`rsa`, via IronRDP) and opens or updates an issue when its review is due |
| `codeql.yml` | Pushes to `main`/`develop`, pull requests to `main`, Mondays 03:17 UTC | CodeQL analysis of the Rust code and the workflows |

## Files That Need Manual Updates at Release Time

`PKG_FILES` in `scripts/release.sh` is the list of files that must carry the
release version, and the release gate checks every one of them. No hook writes
them.

| File | What to update | How |
|------|---------------|-----|
| `CHANGELOG.md` | Release notes | By hand |
| `Cargo.toml` | workspace version | `scripts/bump-version.sh X.Y.Z --write` |
| Every file in `PKG_FILES` except the three changelogs below | the version string (for example the spec's `Version:`, `_service`'s revision, the Snap and Flatpak manifests, the version line of five docs) | `scripts/bump-version.sh X.Y.Z --write`. It writes the Flathub manifest too, so it is the maintainer's command; an agent runs it without `--write` |
| `debian/changelog`, `packaging/obs/debian.changelog`, `packaging/obs/rustconn.changes` | a new entry | By hand, from `CHANGELOG.md` |
| `packaging/obs/rustconn.spec` | a `%changelog` entry | By hand |
| `rustconn/assets/io.github.totoshko88.RustConn.metainfo.xml` | a `<release>` entry | By hand |
| `packaging/flathub/io.github.totoshko88.RustConn.yml` | `tag: vX.Y.Z`; the bundled modules' `url`/`sha256` after a bump in `packaging/flatpak/` | The maintainer: `scripts/flathub-tag.sh X.Y.Z` (or the `--write` run above) for the tag, `scripts/sync-cargo-sources.sh` for the modules |
| `packaging/flatpak/cargo-sources.json`, `packaging/flathub/cargo-sources.json` | regenerated after any `cargo update` | The maintainer: `scripts/sync-cargo-sources.sh` (`--check` only verifies) |

The OBS copies are updated by `scripts/obs-publish.sh` after the tag, from these
files (see [OBS Update Flow](#obs-update-flow)).
