#!/usr/bin/env bash
# Regression suite for scripts/check-rsa-advisory.sh. Offline: every case runs
# against fixture files in a temporary directory (lock file, the two review
# notes, and RSA_FIXTURES standing in for the advisory database and crates.io).
#
# Usage: scripts/test-check-rsa-advisory.sh [-v]     -v also prints passing cases
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit 1
verbose=0
[[ "${1:-}" == "-v" ]] && verbose=1
work=$(mktemp -d "${TMPDIR:-/tmp}/rustconn-test-rsa.XXXXXX") || exit 1
trap 'rm -rf "$work"' EXIT
today=$(date +%F)
pass=0
fail=0

# Cargo.lock with picky 7.0.0-rc.26 depending on rsa and sspi 0.23.0 not.
cat >"$work/Cargo.lock" <<'L'
[[package]]
name = "ironrdp-connector"
version = "0.12.0"

[[package]]
name = "picky"
version = "7.0.0-rc.26"
dependencies = [
 "rand_core 0.10.1",
 "rsa",
]

[[package]]
name = "rsa"
version = "0.10.0-rc.18"
dependencies = [
 "crypto-bigint",
]

[[package]]
name = "sspi"
version = "0.23.0"
dependencies = [
 "picky",
 "rsa",
]
L

note() { # file date
  printf '# %s\n# Last reviewed: %s\n' "$ID_LINE" "$2" >"$1"
}
ID_LINE=RUSTSEC-2023-0071

# setup <deny-date> <audit-date> <advisory patched> <rsa req of picky/sspi> <latest sspi>
setup() {
  note "$work/deny.toml" "$1"
  note "$work/audit.toml" "$2"
  rm -rf "$work/fx"; mkdir "$work/fx"
  printf 'id = "RUSTSEC-2023-0071"\npatched = [%s]\n' "$3" >"$work/fx/advisory.md"
  local req=$4 latest=$5
  printf '{"dependencies":[{"id":1,"crate_id":"rsa","req":"%s","kind":"normal"}]}' "$req" >"$work/fx/deps-picky-7.0.0-rc.26.json"
  printf '{"dependencies":[{"id":2,"crate_id":"rsa","req":"%s","kind":"normal"}]}' "$req" >"$work/fx/deps-sspi-0.23.0.json"
  printf '{"crate":{"max_version":"0.23.1"}}' >"$work/fx/crate-sspi.json"
  printf '{"crate":{"max_version":"7.0.0-rc.29"}}' >"$work/fx/crate-picky.json"
  printf '{"crate":{"max_version":"0.12.0"}}' >"$work/fx/crate-ironrdp-connector.json"
  [[ -n "$latest" ]] && printf '{"crate":{"max_version":"%s"}}' "$latest" >"$work/fx/crate-sspi.json"
}

# check <name> <expected exit> <expected output substring> [script args...]
check() {
  local name=$1 want=$2 text=$3 out rc
  shift 3
  out=$(DENY_TOML="$work/deny.toml" AUDIT_TOML="$work/audit.toml" LOCKFILE="$work/Cargo.lock" \
    RSA_FIXTURES="$work/fx" scripts/check-rsa-advisory.sh "$@" 2>&1)
  rc=$?
  if [[ $rc -eq $want && "$out" == *"$text"* ]]; then
    pass=$((pass + 1)); (( verbose )) && echo "ok   $name"
  else
    fail=$((fail + 1)); echo "FAIL $name: exit $rc (want $want), want '$text' in:"; echo "$out"
  fi
}

setup "$today" "$today" '' '=0.10.0-rc.18' ''
check "no fix listed: ok" 0 "still has patched = []"
setup "$today" "$today" '">= 0.10.0"' '=0.10.0-rc.18' ''
check "fix listed, picky and sspi pin rsa: quiet" 0 "blocked: picky 7.0.0-rc.26 (rsa =0.10.0-rc.18)"
setup "$today" "$today" '">= 0.10.0"' '^0.10' ''
check "fix listed, nothing pins rsa: due" 1 "REVIEW DUE: advisory-db lists patched rsa"
setup "$today" "2020-01-01" '">= 0.10.0"' '=0.10.0-rc.18' ''
check "review dates differ: due" 1 "dates differ"
setup "2020-01-01" "2020-01-01" '' '=0.10.0-rc.18' ''
check "review dates stale: due" 1 "last reviewed"
setup "$today" "$today" '">= 0.10.0"' '=0.10.0-rc.18' '0.24.0'
check "new sspi series: due" 1 "sspi moved to a new major series"
setup "$today" "$today" '">= 0.10.0"' '=0.10.0-rc.18' ''
rm "$work/fx/deps-sspi-0.23.0.json"
check "dependencies unreadable: exit 2" 2 "cannot read the dependencies of sspi"
check "--offline ignores the advisory" 0 "offline: skipped" --offline

echo "check-rsa-advisory tests: $pass passed, $fail failed"
(( fail == 0 ))
