#!/usr/bin/env bash
# `env bash` rather than `/bin/bash`, matching every other script here.
# Fail when a crate that was not duplicated yesterday is duplicated today.
#
# WHY THIS EXISTS
# ---------------
# deny.toml sets `[bans] multiple-versions = "warn"`, so a second version of a
# crate never fails cargo-deny. Warn is the right severity (hundreds of
# duplicates come from upstream stacks we do not control), but it means a new
# duplicate -- usually a dependency bump that pulls a second major of something
# already in the tree -- lands without anyone seeing it. This script keeps the
# warn severity and ratchets instead: the set of crate NAMES that appear in the
# lockfile with more than one version is recorded in
# scripts/dup-deps-baseline.txt, and only a name outside that set fails.
#
# Names, not name+version pairs: a routine bump moves versions around inside an
# already-duplicated crate and would otherwise force a baseline edit every time.
# A crate that left the set is reported but does not fail.
#
# REFRESHING THE BASELINE
# -----------------------
#     scripts/check-dup-deps.sh --update
#
# Review the diff of scripts/dup-deps-baseline.txt and commit it together with
# the change that caused it. Shrinking the baseline is always welcome.
#
# Usage: scripts/check-dup-deps.sh [--update]
# Needs: awk, comm. Reads Cargo.lock only.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
baseline=scripts/dup-deps-baseline.txt

current=$(mktemp)
trap 'rm -f "$current"' EXIT

# Read Cargo.lock directly: every [[package]] is one resolved version, for every
# platform in the graph, and it needs no network, no cargo and no build. (`cargo
# tree -d --target all` would have to download the wasm-only crates first.)
awk '/^name = /{gsub(/"/,"",$3); n[$3]++} END{for(k in n) if(n[k]>1) print k}' Cargo.lock \
  | LC_ALL=C sort -u > "$current"

if [[ ! -s "$current" ]]; then
  echo "check-dup-deps: found no duplicates in Cargo.lock; refusing to continue" >&2
  exit 2
fi

if [[ "${1:-}" == "--update" ]]; then
  cp "$current" "$baseline"
  echo "check-dup-deps: wrote $(wc -l < "$baseline" | tr -d ' ') crate names to $baseline"
  exit 0
fi

new=$(LC_ALL=C comm -13 "$baseline" "$current")
gone=$(LC_ALL=C comm -23 "$baseline" "$current")

if [[ -n "$gone" ]]; then
  echo "check-dup-deps: no longer duplicated (run with --update to shrink the baseline):"
  # shellcheck disable=SC2001
  echo "$gone" | sed 's/^/  - /'
fi

if [[ -n "$new" ]]; then
  echo "check-dup-deps: NEW duplicate crates beyond $baseline:" >&2
  # shellcheck disable=SC2001
  echo "$new" | sed 's/^/  + /' >&2
  echo "Find the cause with: cargo tree -i <crate>@<version>" >&2
  echo "If it is unavoidable, record it with: scripts/check-dup-deps.sh --update" >&2
  exit 1
fi

echo "check-dup-deps: ok ($(wc -l < "$current" | tr -d ' ') duplicated crates, none new)"
