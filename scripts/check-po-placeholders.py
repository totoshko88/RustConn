#!/usr/bin/env python3
"""Check that every translation keeps its `{}` placeholders and is not glued.

`i18n_f` and `ni18n_f` fill `{}` placeholders left to right. A msgstr with fewer
`{}` than its msgid drops an argument; one with more shows a raw `{}` to the
user. `msgfmt --check-format` cannot see either: `{}` is not a format gettext
knows, so the catalogue is valid as far as msgfmt is concerned.

An active entry fails when

1. its msgstr has a different number of `{}` than its msgid. For a plural entry
   each msgstr[N] is compared with msgid_plural;
2. its msgstr is glued from several translations while the msgid is not: one
   text written two or more times in a row, or a msgstr that starts over, its
   first 12 characters appearing again right after a non-space character
   ("…biometrisk upplåsningLogga in med 'op signin'…"). Users saw these
   sentences two to four times over; 0.27.0 removed 111 of them from 14
   catalogues.

Rule 2 cannot see two different translations glued together when they begin
differently and carry no `{}`; rule 1 catches those that do.

The header, untranslated entries and fuzzy entries are skipped (gettext never
shows a fuzzy msgstr; check-po-complete.sh fails on those separately), and so
are obsolete `#~` entries.

Usage: scripts/check-po-placeholders.py [po/xx.po ...]   (default: po/*.po)
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

LINE = re.compile(r'^(msgctxt|msgid|msgid_plural|msgstr(?:\[\d+\])?)\s+"(.*)"\s*$')
CONTINUATION = re.compile(r'^"(.*)"\s*$')
ESCAPE = re.compile(r"\\(.)")
UNESCAPED = {"n": "\n", "t": "\t", "r": "\r"}


def unescape(text: str) -> str:
    return ESCAPE.sub(lambda m: UNESCAPED.get(m.group(1), m.group(1)), text)


def entries(text: str):
    """Yield (line, fuzzy, fields) per entry; fields maps keyword -> string."""
    fields: dict = {}
    fuzzy = False
    line_no = 0
    key = None

    def done():
        return any(k.startswith("msgstr") for k in fields)

    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        starts_entry = line.startswith(("msgctxt ", "msgid "))
        if (not line or line.startswith("#") or starts_entry) and done():
            yield line_no, fuzzy, fields
            fields, fuzzy, key = {}, False, None
        if not line:
            key = None
            continue
        if line.startswith("#"):
            key = None
            if line.startswith("#,") and "fuzzy" in line:
                fuzzy = True
            continue
        m = LINE.match(line)
        if m:
            key = m.group(1)
            if key == "msgid":
                line_no = n
            fields[key] = unescape(m.group(2))
            continue
        m = CONTINUATION.match(line)
        if m and key:
            fields[key] += unescape(m.group(1))
    if done():
        yield line_no, fuzzy, fields


# Rule 2's thresholds. A repeated unit shorter than 4 characters is left alone so
# a word like "谢谢" is not mistaken for glue. An opening of 10 characters already
# recurs by chance ("Verbindung über eine andere SSH-Verbindung"); 12 did not in
# any catalogue.
MIN_UNIT = 4
RESTART = 12


def glued(text: str) -> bool:
    period = (text + text).find(text, 1)
    if MIN_UNIT <= period < len(text):
        return True
    head = text[:RESTART]
    if len(head) < RESTART:
        return False
    at = text.find(head, 1)
    while at != -1:
        if not text[at - 1].isspace():
            return True
        at = text.find(head, at + 1)
    return False


def entry_key(fields):
    return fields.get("msgctxt"), fields["msgid"], fields.get("msgid_plural")


def problems(po: Path, expected):
    seen = set()
    for line, fuzzy, fields in entries(po.read_text(encoding="utf-8")):
        msgid = fields.get("msgid", "")
        if not msgid:
            continue
        identity = entry_key(fields)
        seen.add(identity)
        if identity not in expected:
            yield line, "unexpected POT key", repr(identity)
        if fuzzy:
            continue
        source = fields.get("msgid_plural", msgid)
        for key, msgstr in fields.items():
            if not key.startswith("msgstr") or not msgstr:
                continue
            want, got = source.count("{}"), msgstr.count("{}")
            if got != want:
                yield line, f"{key} has {got} {{}} where the msgid has {want}", msgid
            elif glued(msgstr) and not glued(source):
                yield line, f"{key} holds the translation more than once", msgid


    for missing in expected - seen:
        yield 0, "missing POT key", repr(missing)


def main(argv: list) -> int:
    paths = [Path(a) for a in argv] or sorted((ROOT / "po").glob("*.po"))
    pot = (ROOT / "po/rustconn.pot").read_text(encoding="utf-8")
    expected = {entry_key(f) for _, _, f in entries(pot) if f.get("msgid")}
    failures = 0
    for po in paths:
        if not po.is_file():
            print(f"FAIL: {po} not found", file=sys.stderr)
            failures += 1
            continue
        shown = po.relative_to(ROOT) if po.is_relative_to(ROOT) else po
        for line, what, msgid in problems(po, expected):
            print(f"FAIL: {shown}:{line}: {what}: {msgid[:70]!r}", file=sys.stderr)
            failures += 1
    if failures:
        print(
            "\nA {} count that differs from the msgid drops an argument or shows a raw {};"
            "\na glued msgstr shows the sentence more than once. Keep one translation.",
            file=sys.stderr,
        )
        return 1
    print(f"OK: {len(paths)} catalogue(s) keep their {{}} placeholders, none glued")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
