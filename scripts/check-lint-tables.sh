#!/usr/bin/env bash
# rustconn/Cargo.toml's lint table must match [workspace.lints] in the root
# Cargo.toml, except for the differences listed in ALLOWED below.
#
# Why: Cargo cannot inherit the workspace table and add to it. `[lints]
# workspace = true` must stand alone, so the GUI crate, which needs a few
# GTK-specific allows, spells out the whole set by hand, and a lint added to the
# workspace table never reaches it unless someone copies it over. That drift has
# happened twice: until 0.27.0 the GUI crate lacked unwrap_used, dbg_macro, todo,
# print_stdout and print_stderr, and until this check it lacked every rustc lint
# of the workspace but unsafe_code, allow_attributes_without_reason, empty_drop,
# the unsafe-hardening clippy set and the whole rustdoc table.
#
# Every other crate writes `[lints] workspace = true` and needs no check.
#
# Text only: python3's tomllib reads the two files, no cargo, so this runs in
# CI's toolchain-free hygiene job and in the verify.sh fast gates.
#
# ALLOWED lists each intended difference as `<table>.<lint> <level> <reason>`,
# where <level> is the GUI crate's level, or `absent` when the GUI crate leaves
# the lint out. An entry that no longer differs from the workspace fails too, so
# the list cannot keep exceptions nobody needs.
#
# Exit codes: 0 tables agree, 1 drift or a stale entry, 2 cannot run.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

if ! command -v python3 >/dev/null 2>&1; then
    printf 'FAIL: python3 not found\n' >&2
    exit 2
fi

ALLOWED=$(
    cat <<'EOF'
# The GUI crate has no sanctioned unsafe, so it uses forbid, which nothing can
# re-open. The workspace says deny only so the -sys crates can re-open it.
rust.unsafe_code                          forbid  no unsafe in the GUI crate; forbid cannot be re-opened
# GTK code moves Rc<RefCell<…>> state into signal closures everywhere, so this
# fired 2,421 times in the GUI crate when measured on 2026-12-19 (clippy 1.99.0,
# --all-targets). Rewriting every `x.clone()` as `Rc::clone(&x)` changes no
# behaviour and touches most files; not worth it as a side effect of a lint sync.
clippy.clone_on_ref_ptr                   absent  2,421 sites of Rc clones into GTK closures
# adw::Toast / adw::Banner constructors listed in .clippy.toml render caller text
# as Pango markup; the GUI crate builds them through toast::plain_toast/plain_banner.
clippy.disallowed_methods                 deny    adw markup constructors, GUI only
# GTK-specific suppressions. GTK objects are reference-counted handles that
# closures must own, so clone-into-closure and by-value widget arguments are the
# idiom there, not waste.
clippy.redundant_clone                    allow   GTK handles cloned into signal closures
clippy.needless_borrow                    allow   GTK idiom
clippy.needless_pass_by_value             allow   GTK widgets passed by value
clippy.unused_self                        allow   GTK method signatures
clippy.wildcard_imports                   allow   gtk4::prelude::* is the documented import
clippy.needless_borrows_for_generic_args  allow   GTK idiom
clippy.redundant_closure_for_method_calls allow   GTK idiom
clippy.redundant_closure                  allow   GTK idiom
EOF
)

ALLOWED="$ALLOWED" python3 - <<'PY'
import os
import sys

try:
    import tomllib
except ModuleNotFoundError:
    print("FAIL: python3 >= 3.11 is needed for tomllib", file=sys.stderr)
    sys.exit(2)

ROOT = "Cargo.toml"
GUI = "rustconn/Cargo.toml"


def load(path):
    try:
        with open(path, "rb") as f:
            return tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        print(f"FAIL: cannot read {path}: {e}", file=sys.stderr)
        sys.exit(2)


def flatten(lints):
    """{"clippy": {"all": {...}}} -> {"clippy.all": "warn priority=-1"}"""
    out = {}
    for table, entries in lints.items():
        if not isinstance(entries, dict):
            # `workspace = true` would land here; the GUI crate must not use it.
            out[table] = str(entries)
            continue
        for name, value in entries.items():
            if isinstance(value, dict):
                level = value.get("level", "?")
                prio = value.get("priority")
                value = level if prio is None else f"{level} priority={prio}"
            out[f"{table}.{name}"] = value
    return out


ws = flatten(load(ROOT).get("workspace", {}).get("lints", {}))
gui = flatten(load(GUI).get("lints", {}))
if not ws:
    print(f"FAIL: no [workspace.lints] in {ROOT}", file=sys.stderr)
    sys.exit(2)
if not gui:
    print(f"FAIL: no [lints] in {GUI}", file=sys.stderr)
    sys.exit(2)

allowed = {}
for line in os.environ["ALLOWED"].splitlines():
    line = line.strip()
    if not line or line.startswith("#"):
        continue
    key, level, _reason = line.split(None, 2)
    allowed[key] = level

errors = []
for key in sorted(set(ws) | set(gui)):
    expected = allowed.get(key, ws.get(key, "absent"))
    actual = gui.get(key, "absent")
    if actual != expected:
        where = "the allowlist" if key in allowed else ROOT
        errors.append(f"  {key}: {GUI} has {actual}, {where} says {expected}")
for key, level in sorted(allowed.items()):
    if ws.get(key, "absent") == level:
        errors.append(
            f"  {key}: allowlist entry `{level}` equals the workspace; drop it"
        )

if errors:
    print(f"FAIL: {GUI} [lints] drifted from [workspace.lints]:", file=sys.stderr)
    for e in errors:
        print(e, file=sys.stderr)
    print(
        "\nCopy the workspace entry into rustconn/Cargo.toml, or, if the GUI crate\n"
        "needs a different level, add it to ALLOWED in scripts/check-lint-tables.sh\n"
        "with the reason.",
        file=sys.stderr,
    )
    sys.exit(1)
print(
    f"OK: {GUI} matches [workspace.lints] ({len(ws)} entries, "
    f"{len(allowed)} allowed differences)"
)
PY
