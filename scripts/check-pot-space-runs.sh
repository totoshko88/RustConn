#!/usr/bin/env bash
# Reject a msgid with a run of 3+ spaces in po/rustconn.pot.
#
# WHY THIS EXISTS
# ---------------
# A Rust literal continued with a trailing backslash:
#
#     i18n("first half \
#           second half")
#
# is compiled to "first half second half": rustc drops the newline and the
# indent. xgettext --language=C does not. It copies the raw text, indent
# included, so the msgid reads "first half            second half". The runtime
# lookup asks gettext for the one-space form, finds nothing, and the string
# stays English in every locale while every .po still looks complete.
#
# FIX WHEN THIS FIRES
# -------------------
# Put the literal on one source line (rustfmt leaves long literals alone), then
# regenerate the template with po/update-pot.sh and merge the catalogues.
#
# Reads the committed template as text, so it needs no gettext tools. A wrapped
# msgid is joined first: xgettext may break a line inside a run of spaces.
set -euo pipefail

cd "$(dirname "$0")/.."
POT="${1:-po/rustconn.pot}"

findings=$(awk '
  function flush() {
    if (inid && cur ~ /   /) printf "%s:%d: %s\n", FILENAME, start, substr(cur, 1, 100)
    inid = 0; cur = ""
  }
  /^msgid(_plural)? / {
    flush(); inid = 1; start = FNR
    s = $0; sub(/^msgid(_plural)? "/, "", s); sub(/"$/, "", s); cur = s
    next
  }
  /^"/ && inid {
    s = $0; sub(/^"/, "", s); sub(/"$/, "", s); cur = cur s
    next
  }
  { flush() }
  END { flush() }
' "$POT")

if [ -n "$findings" ]; then
    echo "FAIL: msgid with a run of 3+ spaces in ${POT}." >&2
    echo "A backslash line continuation in a Rust literal leaves its indent in the" >&2
    echo "extracted msgid, so the runtime lookup never matches and the string is" >&2
    echo "never translated. Keep the literal on one source line." >&2
    echo >&2
    printf '%s\n' "$findings" >&2
    exit 1
fi

echo "OK: no msgid in ${POT} contains a run of 3+ spaces"
