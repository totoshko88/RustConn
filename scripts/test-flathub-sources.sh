#!/usr/bin/env bash
# Regression suite for scripts/lib/flathub_sources.py, the module-tarball step
# of scripts/sync-cargo-sources.sh.
#
# Every case runs against TEMPORARY files: small fixtures, and copies of the two
# real manifests. The real packaging/flathub/ tree is never written
# (packaging/AGENTS.md, "Flathub is maintainer-only"); the last case checks that
# it is byte-for-byte unchanged.
#
# Covers: --check reporting drift and writing nothing, url/sha256/mirror-urls
# copied with comments and the app's git tag left alone, idempotency, the notes
# for a module that differs elsewhere or exists on one side only, refusals that
# leave the file unchanged (a different number of sources, an old value on two
# lines), and a sync of copies of the real manifests that touches only url and
# sha256 lines.
#
# Usage: scripts/test-flathub-sources.sh [-v]     -v also prints the passing cases
# Needs bash, cksum, and uv or python3 with PyYAML. No network.
set -uo pipefail
repo=$(git rev-parse --show-toplevel 2>/dev/null) || {
    echo 'test-flathub-sources: not inside a git checkout' >&2
    exit 1
}
cd "$repo" || exit 1
verbose=0
[ "${1:-}" = "-v" ] && verbose=1

helper=scripts/lib/flathub_sources.py
real_local=packaging/flatpak/io.github.totoshko88.RustConn.yml
real_flathub=packaging/flathub/io.github.totoshko88.RustConn.yml
if command -v uv >/dev/null 2>&1; then
    sync() { uv run --quiet --script "$helper" "$@"; }
elif python3 -c 'import yaml' >/dev/null 2>&1; then
    sync() { python3 "$helper" "$@"; }
else
    echo 'test-flathub-sources: needs uv, or python3 with PyYAML' >&2
    exit 1
fi
work=$(mktemp -d "${TMPDIR:-/tmp}/rustconn-test-flathub-sources.XXXXXX") || exit 1
trap 'rm -rf "$work"' EXIT
real_sum_before=$(cksum <"$real_flathub")

pass=0
fail=0
report() { # report ok|FAIL <label> [detail]
    if [ "$1" = ok ]; then
        pass=$((pass + 1))
        [ "$verbose" -eq 1 ] && printf '  ok    %s\n' "$2"
    else
        fail=$((fail + 1))
        printf '  FAIL  %s  (%s)\n' "$2" "${3:-}"
    fi
    return 0
}
run() { # run <args...>  -> $rc and $out (stdout+stderr)
    out=$(sync "$@" 2>&1)
    rc=$?
}
expect_rc() { # expect_rc <code> <label> <args...>
    local want=$1 label=$2
    shift 2
    run "$@"
    if [ "$rc" = "$want" ]; then
        report ok "$label"
    else
        report FAIL "$label" "expected exit $want, got $rc: $out"
    fi
}
check() { # check <label> <detail-on-failure> <command...>
    local label=$1 detail=$2
    shift 2
    if "$@"; then
        report ok "$label"
    else
        report FAIL "$label" "$detail"
    fi
}
says() { # says <label> <text expected in $out>
    case "$out" in
    *"$2"*) report ok "$1" ;;
    *) report FAIL "$1" "no '$2' in: $out" ;;
    esac
}

old_sha=1111111111111111111111111111111111111111111111111111111111111111
new_sha=2222222222222222222222222222222222222222222222222222222222222222
write_local() { # the Flatpak side: module a moved to 2.0
    cat >"$work/local.yml" <<EOF
app-id: io.example.App
modules:
  - name: a
    config-opts:
      - -Dnew=true
    sources:
      - type: archive
        url: https://example.org/a-2.0.tar.xz
        mirror-urls:
          - https://mirror.example.org/a-2.0.tar.xz
        sha256: $new_sha
  - name: only-local
    sources:
      - type: archive
        url: https://example.org/only-1.0.tar.xz
        sha256: $new_sha
  - name: app
    sources:
      - type: git
        url: https://example.org/app.git
        tag: v1.0.0
EOF
}
write_flathub() { # the Flathub side: still at 1.0, with a comment to keep
    cat >"$work/flathub.yml" <<EOF
app-id: io.example.App
modules:
  - name: a
    config-opts:
      - -Dnew=false
    sources:
      # Kept on purpose: the sync must not drop comments.
      - type: archive
        url: https://example.org/a-1.0.tar.xz
        mirror-urls:
          - https://mirror.example.org/a-1.0.tar.xz
        sha256: $old_sha
  - name: app
    sources:
      - type: git
        url: https://example.org/app.git
        tag: v0.9.0
EOF
}
args=(--local "$work/local.yml" --flathub "$work/flathub.yml")

# ── --check ──────────────────────────────────────────────────────────────────
write_local
write_flathub
cp "$work/flathub.yml" "$work/before.yml"
expect_rc 1 '--check exits 1 on drift' --check "${args[@]}"
says '--check names the module and both tarballs' 'drift: a: a-1.0.tar.xz -> a-2.0.tar.xz'
check '--check writes nothing' 'file changed' cmp -s "$work/before.yml" "$work/flathub.yml"

# ── Write ────────────────────────────────────────────────────────────────────
expect_rc 0 'sync succeeds' "${args[@]}"
says 'sync prints a diff' "+        url: https://example.org/a-2.0.tar.xz"
says 'notes a module that differs beyond its sources' 'a: also differs in config-opts'
says 'notes a module missing from Flathub' 'only-local: only in the Flatpak manifest'
check 'url copied' "$(grep -n 'url:' "$work/flathub.yml")" \
    grep -qxF '        url: https://example.org/a-2.0.tar.xz' "$work/flathub.yml"
check 'sha256 copied' "$(grep -n 'sha256:' "$work/flathub.yml")" \
    grep -qxF "        sha256: $new_sha" "$work/flathub.yml"
check 'mirror-urls copied' "$(grep -n 'mirror' "$work/flathub.yml")" \
    grep -qxF '          - https://mirror.example.org/a-2.0.tar.xz' "$work/flathub.yml"
check 'comment kept' 'comment lost' grep -qF '# Kept on purpose' "$work/flathub.yml"
check 'config-opts left alone' 'config-opts changed' grep -qxF '      - -Dnew=false' "$work/flathub.yml"
check 'app tag left alone' 'tag changed' grep -qxF '        tag: v0.9.0' "$work/flathub.yml"
check 'no module added' 'only-local was added' bash -c "! grep -q only-local '$work/flathub.yml'"
changed=$(diff "$work/before.yml" "$work/flathub.yml" | grep -cE '^>')
check 'exactly three lines changed' "changed $changed" test "$changed" -eq 3

cp "$work/flathub.yml" "$work/after-first.yml"
expect_rc 0 'second sync succeeds' "${args[@]}"
says 'second sync reports in sync' 'OK: the bundled module sources'
check 'second sync changes nothing (idempotent)' 'file changed' \
    cmp -s "$work/after-first.yml" "$work/flathub.yml"
expect_rc 0 '--check passes once in sync' --check "${args[@]}"

# ── Refusals leave the file unchanged ────────────────────────────────────────
write_local
write_flathub
b_sha=3333333333333333333333333333333333333333333333333333333333333333
cat >>"$work/flathub.yml" <<EOF
  - name: b
    sources:
      - type: archive
        url: https://example.org/b-1.0.tar.xz
        sha256: $b_sha
      - type: file
        url: https://example.org/b.patch
        sha256: $b_sha
EOF
cat >>"$work/local.yml" <<EOF
  - name: b
    sources:
      - type: archive
        url: https://example.org/b-2.0.tar.xz
        sha256: $new_sha
EOF
expect_rc 1 'a different number of sources is refused' "${args[@]}"
says 'the refusal names the module' 'b: 1 archive source(s) in the Flatpak manifest, 2 in Flathub'
check 'the other module is still synced' 'a not synced' \
    grep -qxF '        url: https://example.org/a-2.0.tar.xz' "$work/flathub.yml"
check 'the refused module is left alone' 'b changed' \
    grep -qxF '        url: https://example.org/b-1.0.tar.xz' "$work/flathub.yml"

write_local
write_flathub
# Two Flathub modules on the same old tarball: which line belongs to which
# module is a guess, so the sync refuses.
cat >>"$work/flathub.yml" <<EOF
  - name: twin
    sources:
      - type: archive
        url: https://example.org/a-1.0.tar.xz
        sha256: $old_sha
EOF
cat >>"$work/local.yml" <<EOF
  - name: twin
    sources:
      - type: archive
        url: https://example.org/twin-2.0.tar.xz
        sha256: $new_sha
EOF
cp "$work/flathub.yml" "$work/before.yml"
expect_rc 1 'an old value on two lines is refused' "${args[@]}"
says 'the refusal says why' 'expected exactly one'
check 'a refused sync writes nothing' 'file changed' cmp -s "$work/before.yml" "$work/flathub.yml"

# ── Copies of the real manifests ─────────────────────────────────────────────
cp "$real_local" "$work/real-local.yml"
cp "$real_flathub" "$work/real-flathub.yml"
real_args=(--local "$work/real-local.yml" --flathub "$work/real-flathub.yml")
expect_rc 0 'the real manifests sync' "${real_args[@]}"
unexpected=$(diff "$real_flathub" "$work/real-flathub.yml" | grep -E '^[<>]' |
    grep -vE '^[<>][[:space:]]+(url|sha256):[[:space:]]|^[<>][[:space:]]+-[[:space:]]+https?://')
check 'only url, sha256 and mirror lines change' "$unexpected" test -z "$unexpected"
expect_rc 0 'the synced copy then passes --check' --check "${real_args[@]}"

# ── The real manifest was never touched ──────────────────────────────────────
check "$real_flathub unchanged" 'the real Flathub manifest was modified' \
    test "$(cksum <"$real_flathub")" = "$real_sum_before"

printf 'test-flathub-sources: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
