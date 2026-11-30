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
#   1. The advisory database lists a patched rsa release AND that release can be
#      adopted. It cannot while a crate that Cargo.lock locks and that depends on
#      rsa (picky, sspi, winscard today) requires rsa with an exact `=` pin: an
#      exact pin to a prerelease (`=0.10.0-rc.18`) never matches the stable fix and
#      no `cargo update` lifts it. The requirement is read from crates.io for the
#      locked version of each such crate. A listed fix with a pin in place is
#      reported as "blocked" and is quiet; it becomes REVIEW DUE once no locked
#      dependent pins rsa with `=` (after Cargo.lock moves to releases that do not).
#      ponytail: any `=` requirement counts as a pin and the patched range itself
#      is not evaluated; refine if a dependent pins to a patched exact version.
#   2. sspi, picky or ironrdp-connector (the rsa path) has a newer major series
#      on crates.io than Cargo.lock pins. "Series" is the major version, or the
#      minor one while the major is 0, which is how Cargo treats compatibility.
#   3. The `Last reviewed:` dates under the RUSTSEC-2023-0071 note in deny.toml
#      and in .cargo/audit.toml differ (they are bumped together), or the older
#      of the two is more than MAX_AGE_DAYS (default 120) old. After a review,
#      bump both dates even when the answer is "still accepted". A date that
#      cannot be found in either file is exit 2.
#
# Usage: scripts/check-rsa-advisory.sh [--offline]   (--offline skips 1 and 2)
# DENY_TOML, AUDIT_TOML and LOCKFILE override the file paths, and RSA_FIXTURES
# names a directory read instead of the network: advisory.md, crate-<name>.json
# (crates.io crate document) and deps-<name>-<version>.json (crates.io
# dependencies of one version). scripts/test-check-rsa-advisory.sh uses them.
set -uo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
ID=RUSTSEC-2023-0071
MAX_AGE_DAYS="${MAX_AGE_DAYS:-120}"
LOCKFILE="${LOCKFILE:-Cargo.lock}"
offline=0
[[ "${1:-}" == "--offline" ]] && offline=1

due=0
broken=0
say_due() { echo "REVIEW DUE: $*"; due=1; }
say_broken() { echo "could not check: $*" >&2; broken=1; }

# fetch <url> <fixture-name>: the body of a URL, or of the fixture file.
fetch() {
  if [[ -n "${RSA_FIXTURES:-}" ]]; then cat "$RSA_FIXTURES/$2"; return; fi
  curl -fsS -m 30 -A "rustconn-ci (github.com/totoshko88/RustConn)" "$1"
}

# --- 3. the recorded review dates (no network) ------------------------------
# The same note sits in deny.toml and .cargo/audit.toml and both dates are
# bumped together. They must agree; staleness is judged from the older one.
DENY_TOML="${DENY_TOML:-deny.toml}"
AUDIT_TOML="${AUDIT_TOML:-.cargo/audit.toml}"

# First `Last reviewed:` date after the first mention of $ID in file $1.
review_date() {
  awk -v id="$ID" '
    index($0, id) { seen = 1 }
    seen && /Last reviewed:/ { print $NF; exit }' "$1"
}
to_epoch() { # YYYY-MM-DD -> seconds; GNU date, then BSD date
  date -d "$1" +%s 2>/dev/null || date -j -f %Y-%m-%d "$1" +%s 2>/dev/null
}

dates=()
for f in "$DENY_TOML" "$AUDIT_TOML"; do
  d=$(review_date "$f")
  if [[ ! "$d" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]]; then
    say_broken "no 'Last reviewed: YYYY-MM-DD' line after $ID in $f"
  else
    dates+=("$d")
  fi
done

if (( ${#dates[@]} == 2 )); then
  if [[ "${dates[0]}" != "${dates[1]}" ]]; then
    say_due "the 'Last reviewed' dates differ: $DENY_TOML ${dates[0]}, $AUDIT_TOML ${dates[1]} (bump both together)"
  fi
  oldest=$(printf '%s\n' "${dates[@]}" | sort | head -1)
  then_s=$(to_epoch "$oldest")
  if [[ -z "${then_s:-}" ]]; then
    say_broken "cannot parse review date '$oldest'"
  else
    age=$(( ($(date +%s) - then_s) / 86400 ))
    echo "$ID last reviewed $oldest (older of ${dates[*]}; $age days ago, limit $MAX_AGE_DAYS)"
    (( age > MAX_AGE_DAYS )) && say_due "$ID was last reviewed $age days ago (limit $MAX_AGE_DAYS)"
  fi
fi

if (( offline )); then
  echo "offline: skipped advisory-db and crates.io checks"
else
  # --- 1. does the advisory database know a fix? -----------------------------
  url="https://raw.githubusercontent.com/rustsec/advisory-db/main/crates/rsa/$ID.md"
  if adv=$(fetch "$url" advisory.md); then
    patched=$(printf '%s\n' "$adv" | sed -n 's/^patched = \[\(.*\)\].*/\1/p' | head -1)
    if [[ -z "$patched" && "$adv" == *"patched = ["* ]]; then
      echo "advisory-db: $ID still has patched = []"
    elif [[ -n "$patched" ]]; then
      # A fix exists. It is only actionable when nothing locked pins rsa.
      pinned=()
      # "name version" of every locked package whose dependencies include rsa.
      while read -r dep ver; do
        [[ -z "$dep" ]] && continue
        if ! deps=$(fetch "https://crates.io/api/v1/crates/$dep/$ver/dependencies" "deps-$dep-$ver.json"); then
          say_broken "cannot read the dependencies of $dep $ver"
          continue
        fi
        req=$(printf '%s' "$deps" | grep -o '"crate_id":"rsa","req":"[^"]*"' | head -1 | sed 's/.*"req":"\(.*\)"/\1/')
        [[ "$req" == =* ]] && pinned+=("$dep $ver (rsa $req)")
      done < <(awk '
        $1 == "name" { gsub(/"/, "", $3); name = $3 }
        $1 == "version" { gsub(/"/, "", $3); ver = $3 }
        $0 ~ /^ "rsa( [^"]*)?",?$/ { print name, ver }' "$LOCKFILE" | sort -u)
      if (( ${#pinned[@]} )); then
        echo "advisory-db lists patched rsa versions for $ID ($patched), blocked: ${pinned[*]}"
      elif (( ! broken )); then
        say_due "advisory-db lists patched rsa versions for $ID ($patched) and no locked crate pins rsa with '='"
      fi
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
    latest=$(fetch "https://crates.io/api/v1/crates/$crate" "crate-$crate.json" \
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
