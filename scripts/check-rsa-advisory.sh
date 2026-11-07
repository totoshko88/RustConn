#!/usr/bin/env bash
# `env bash` rather than `/bin/bash`, matching every other script here.
# Remind the maintainer to re-review the accepted RUSTSEC-2023-0071 (rsa Marvin
# Attack, reached only through ironrdp -> sspi/picky).
#
# WHY THIS EXISTS
# ---------------
# deny.toml and .cargo/audit.toml accept the advisory and state a review
# trigger: "when ironrdp, sspi, or picky releases a new major version", with the
# upgrade path "rsa ships a stable release with the fix". A trigger written in a
# comment fires for nobody. This script turns the three conditions into checks;
# the weekly workflow .github/workflows/check-rsa-advisory.yml runs it and opens
# an issue on failure. It changes no file.
#
# Exit status: 0 = nothing to review, 1 = a review is due, 2 = could not check.
#
#   1. The advisory database lists a patched rsa release (`patched = []` today).
#   2. sspi, picky or ironrdp-connector (the rsa path) has a newer major series
#      on crates.io than Cargo.lock pins. "Series" is the major version, or the
#      minor one while the major is 0, which is how Cargo treats compatibility.
#   3. The `Last reviewed:` date under the RUSTSEC-2023-0071 note in deny.toml is
#      older than MAX_AGE_DAYS (default 120). After a review, bump that date (and
#      the one in .cargo/audit.toml) even when the answer is "still accepted".
#
# Usage: scripts/check-rsa-advisory.sh [--offline]   (--offline skips 1 and 2)
set -uo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
ID=RUSTSEC-2023-0071
MAX_AGE_DAYS="${MAX_AGE_DAYS:-120}"
offline=0
[[ "${1:-}" == "--offline" ]] && offline=1

due=0
broken=0
say_due() { echo "REVIEW DUE: $*"; due=1; }
say_broken() { echo "could not check: $*" >&2; broken=1; }

# --- 3. staleness of the recorded review date (no network) -------------------
reviewed=$(awk -v id="$ID" '
  index($0, id) { seen = 1 }
  seen && /Last reviewed:/ { print $NF; exit }' deny.toml)
if [[ ! "$reviewed" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]]; then
  say_broken "no 'Last reviewed: YYYY-MM-DD' line after $ID in deny.toml"
else
  if then_s=$(date -d "$reviewed" +%s 2>/dev/null); then :; # GNU date
  else then_s=$(date -j -f %Y-%m-%d "$reviewed" +%s 2>/dev/null); fi # BSD date
  if [[ -z "${then_s:-}" ]]; then
    say_broken "cannot parse review date '$reviewed'"
  else
    age=$(( ($(date +%s) - then_s) / 86400 ))
    echo "deny.toml: $ID last reviewed $reviewed ($age days ago, limit $MAX_AGE_DAYS)"
    (( age > MAX_AGE_DAYS )) && say_due "$ID was last reviewed $age days ago (limit $MAX_AGE_DAYS)"
  fi
fi

if (( offline )); then
  echo "offline: skipped advisory-db and crates.io checks"
else
  # --- 1. does the advisory database know a fix? -----------------------------
  url="https://raw.githubusercontent.com/rustsec/advisory-db/main/crates/rsa/$ID.md"
  if adv=$(curl -fsS -m 30 "$url"); then
    patched=$(printf '%s\n' "$adv" | sed -n 's/^patched = \[\(.*\)\].*/\1/p' | head -1)
    if [[ -z "$patched" && "$adv" == *"patched = ["* ]]; then
      echo "advisory-db: $ID still has patched = []"
    elif [[ -n "$patched" ]]; then
      say_due "advisory-db lists patched rsa versions for $ID: $patched"
    else
      say_broken "no 'patched = [...]' line in $url"
    fi
  else
    say_broken "cannot fetch $url"
  fi

  # --- 2. new major series on the path that pulls rsa in ---------------------
  series() { # 7.0.0-rc.26 -> 7 ; 0.23.1 -> 0.23
    local v=${1%%[-+]*} major minor
    major=${v%%.*}; minor=${v#*.}; minor=${minor%%.*}
    if [[ "$major" == 0 ]]; then echo "0.$minor"; else echo "$major"; fi
  }
  for crate in sspi picky ironrdp-connector; do
    locked=$(awk -v c="$crate" '$0 == "name = \"" c "\"" { getline; gsub(/"/, "", $3); print $3; exit }' Cargo.lock)
    latest=$(curl -fsS -m 30 -A "rustconn-ci (github.com/totoshko88/RustConn)" \
      "https://crates.io/api/v1/crates/$crate" \
      | sed -n 's/.*"max_version":"\([^"]*\)".*/\1/p' | head -1)
    if [[ -z "$locked" || -z "$latest" ]]; then
      say_broken "$crate: locked='${locked:-?}' latest='${latest:-?}'"
      continue
    fi
    echo "$crate: locked $locked, crates.io $latest"
    if [[ "$(series "$locked")" != "$(series "$latest")" ]]; then
      say_due "$crate moved to a new major series ($locked -> $latest)"
    fi
  done
fi

if (( due )); then
  echo "Re-review $ID: see deny.toml [advisories] and .cargo/audit.toml, then update both 'Last reviewed' dates."
  exit 1
fi
(( broken )) && exit 2
echo "ok: nothing to re-review for $ID"
