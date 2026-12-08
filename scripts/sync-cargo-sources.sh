#!/usr/bin/env bash
# Bring the Flathub copy in step with the Flatpak one: regenerate the Flatpak
# cargo-sources.json from Cargo.lock and copy it to Flathub, and copy the
# bundled modules' tarballs (url, sha256, mirror-urls) from the Flatpak
# manifest into the Flathub manifest.
#
# MAINTAINER-RUN in its writing form: both steps write packaging/flathub/,
# which Flathub's generative AI policy keeps agents out of (packaging/AGENTS.md,
# "Flathub is maintainer-only"). An agent runs only --check.
#
# Why this exists: the regenerate-then-copy pair was a two-line snippet
# duplicated in `scripts/release.sh`'s failure message, `release-version.md`
# step 8, and `packaging/AGENTS.md`. Every copy is a chance to bump one manifest
# and forget the other — the exact drift `packaging/AGENTS.md` warns about, and
# the exact gate `release.sh` section 11b fails a release on. `cargo update`
# during release preparation invalidates both files, and nothing bridged that
# step to this one, so the first `release.sh --dry-run` after a dependency bump
# reliably failed on a stale cargo-sources.json. Run this straight after
# `cargo update` / `cargo generate-lockfile` and the gate stays green.
# The module tarballs drifted the same way, with no gate at all: FreeRDP, VTE
# and fast_float bumps reached packaging/flatpak/ and stayed behind on Flathub
# for releases. scripts/lib/flathub_sources.py copies only those three fields,
# pairing each module's archive sources by name and order, and refuses rather
# than guesses when the shape differs (scripts/test-flathub-sources.sh).
#
# It does NOT do git. No add, no commit — same contract as bump-version.sh. The
# merge/tag/push is scripts/release.sh, run by the maintainer.
#
# The cargo-sources step needs network (the generator fetches per-crate
# checksums); the module step does not. Both need the generator's Python
# packages, which the scripts declare inline (PEP 723: aiohttp, PyYAML,
# tomlkit). With `uv` on the PATH they run as `uv run --script`, which installs
# them into uv's cache; otherwise plain python3 must already have them
# (`python3 -m pip install --user aiohttp PyYAML tomlkit`). Without network,
# `release.sh`'s check degrades to a warning rather than a hard failure.
#
# Usage:
#   scripts/sync-cargo-sources.sh            sync the module tarballs, then
#                                            regenerate + copy cargo-sources.json
#   scripts/sync-cargo-sources.sh --check    verify both without writing
#                                            (exit 1 if anything is behind)

set -uo pipefail

cd "$(dirname "$0")/.." || exit 1

CHECK=0
for arg in "$@"; do
    case "$arg" in
    --check) CHECK=1 ;;
    -h | --help)
        awk 'NR > 1 { if ($0 !~ /^#/) exit; sub(/^# ?/, ""); print }' "$0"
        exit 0
        ;;
    *)
        printf 'unknown option: %s (see --help)\n' "$arg" >&2
        exit 2
        ;;
    esac
done

FCG="packaging/flatpak/flatpak-cargo-generator.py"
FLATPAK_SOURCES="packaging/flatpak/cargo-sources.json"
FLATHUB_SOURCES="packaging/flathub/cargo-sources.json"
MODULE_SYNC="scripts/lib/flathub_sources.py"
FLATHUB_MANIFEST="packaging/flathub/io.github.totoshko88.RustConn.yml"

# The paths are the single source of truth here; release.sh section 11b greps
# the same two files, so keep the names in step if they ever move.
for f in "$FCG" "$MODULE_SYNC" "$FLATHUB_MANIFEST"; do
    [ -f "$f" ] || {
        printf 'FAIL: %s not found\n' "$f" >&2
        exit 1
    }
done
[ -f Cargo.lock ] || {
    printf 'FAIL: Cargo.lock not found — run from a checked-out workspace\n' >&2
    exit 1
}
# The generator's inline metadata is the dependency list; uv reads it, so the
# packages are not repeated here. Plain python3 is the fallback, checked up
# front so a missing package is not reported as a network failure.
if command -v uv >/dev/null 2>&1; then
    run_generator() { uv run --quiet --script "$FCG" "$@"; }
    run_module_sync() { uv run --quiet --script "$MODULE_SYNC" "$@"; }
elif command -v python3 >/dev/null 2>&1; then
    if ! python3 -c 'import aiohttp, yaml, tomlkit' >/dev/null 2>&1; then
        printf 'FAIL: the generator needs aiohttp, PyYAML and tomlkit. Install uv, or run:\n' >&2
        printf '  python3 -m pip install --user aiohttp PyYAML tomlkit\n' >&2
        exit 1
    fi
    run_generator() { python3 "$FCG" "$@"; }
    run_module_sync() { python3 "$MODULE_SYNC" "$@"; }
else
    printf 'FAIL: neither uv nor python3 is installed — cannot run the generator\n' >&2
    exit 1
fi

if [ "$CHECK" -eq 1 ]; then
    status=0
    run_module_sync --check || status=1
    tmp=$(mktemp) || exit 1
    trap 'rm -f "$tmp"' EXIT
    if ! run_generator Cargo.lock -o "$tmp" >/dev/null 2>&1; then
        printf 'WARN: generator failed (most likely no network) — cannot verify cargo-sources.json\n' >&2
        exit "$status"
    fi
    stale=0
    if ! diff -q "$tmp" "$FLATPAK_SOURCES" >/dev/null 2>&1; then
        printf 'stale: %s does not match Cargo.lock\n' "$FLATPAK_SOURCES" >&2
        stale=1
    fi
    if ! diff -q "$tmp" "$FLATHUB_SOURCES" >/dev/null 2>&1; then
        printf 'stale: %s does not match Cargo.lock\n' "$FLATHUB_SOURCES" >&2
        stale=1
    fi
    if [ "$stale" -eq 0 ]; then
        printf 'OK: both cargo-sources.json match Cargo.lock\n'
    else
        printf 'Regenerate with: %s\n' "$0" >&2
        status=1
    fi
    exit "$status"
fi

# Record what this run rewrote in the agent edit journal, so a journal-scoped
# `git add` stages it with the version bump instead of leaving it behind.
journal() {
    if [ -f scripts/lib/journal.sh ]; then
        . scripts/lib/journal.sh
        journal_add "$@"
    fi
}

# Module tarballs first: no network needed, so they are synced even when the
# generator below cannot reach crates.io.
printf 'Syncing bundled module sources into %s...\n' "$FLATHUB_MANIFEST"
manifest_before=$(cksum <"$FLATHUB_MANIFEST")
module_status=0
run_module_sync || module_status=1
if [ "$(cksum <"$FLATHUB_MANIFEST")" != "$manifest_before" ]; then
    journal "$FLATHUB_MANIFEST"
fi
[ "$module_status" -eq 0 ] ||
    printf 'FAIL: some module sources were not synced (see above); continuing with cargo-sources.json\n' >&2

printf 'Regenerating %s from Cargo.lock...\n' "$FLATPAK_SOURCES"
if ! run_generator Cargo.lock -o "$FLATPAK_SOURCES"; then
    printf 'FAIL: generator failed (network? python deps?)\n' >&2
    exit 1
fi
cp "$FLATPAK_SOURCES" "$FLATHUB_SOURCES"
printf 'Wrote %s and copied it to %s\n' "$FLATPAK_SOURCES" "$FLATHUB_SOURCES"
journal "$FLATPAK_SOURCES" "$FLATHUB_SOURCES"
if [ "$module_status" -eq 0 ]; then
    printf 'Flathub now matches the Flatpak manifest and Cargo.lock. Commit them with the version bump.\n'
fi
exit "$module_status"
