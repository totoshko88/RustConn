#!/usr/bin/env bash
# Headless GUI smoke test: `rustconn --version`, then a 10 s launch that must
# neither panic nor exit early, ended by SIGTERM. Run it under a display:
#   xvfb-run -a scripts/gui-smoke.sh [path/to/rustconn]
#
# `timeout` sends SIGTERM at the deadline, the signal logout and `kill` send.
# The app must turn it into an ordinary quit through its shutdown path: exit
# status 0 and the "termination signal" line in the log. `--preserve-status`
# reports the app's own status instead of timeout's 124; `--kill-after` stops a
# quit that hangs (status 137). Any exit before the deadline means the app died
# on startup.

set -uo pipefail
cd "$(dirname "$0")/.." || exit 1

bin="${1:-${CARGO_TARGET_DIR:-target}/debug/rustconn}"
[ -x "$bin" ] || { printf 'FAIL: %s not found or not executable\n' "$bin" >&2; exit 1; }

export GDK_BACKEND=x11 GTK_A11Y=none
# Never touch the real profile of whoever runs this.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data" XDG_CACHE_HOME="$tmp/cache"

"$bin" --version || { printf 'FAIL: --version\n' >&2; exit 1; }

log="$tmp/launch.log"
start=$SECONDS
# info: the signal line is logged at that level.
RUST_LOG=info timeout --preserve-status --kill-after=20 10 "$bin" >"$log" 2>&1
code=$?
elapsed=$((SECONDS - start))
cat "$log"

if grep -qE "panicked at" "$log"; then
    printf 'FAIL: panic during launch\n' >&2
    exit 1
fi
if [ "$elapsed" -lt 10 ]; then
    printf 'FAIL: exited with %d before the 10 s deadline\n' "$code" >&2
    exit 1
fi
if ! grep -qE "termination signal.*SIGTERM" "$log"; then
    printf 'FAIL: SIGTERM did not reach the shutdown path (exit status %d)\n' "$code" >&2
    exit 1
fi
if [ "$code" -ne 0 ]; then
    printf 'FAIL: the quit after SIGTERM ended with status %d, not 0\n' "$code" >&2
    exit 1
fi
printf 'ok: launched for 10 s, no panic; SIGTERM quit through the shutdown path\n'
