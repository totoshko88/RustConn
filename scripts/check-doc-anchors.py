#!/usr/bin/env python3
"""Check that every documentation anchor named in the component registry exists.

The registry (`rustconn-core/src/protocol/component_spec.rs`) may give a
component a `doc_anchor: Some("docs/FILE.md#slug")`. This script reads those
values and fails when the file is missing or has no heading whose GitHub slug
is `slug`.

Slug rules (GitHub's, for ATX headings `#` .. `######`):

1. Take the heading text; drop the closing `#` run and surrounding spaces.
2. Reduce inline markup to its text: `[text](url)` -> `text`, images likewise,
   and the characters `` ` ``, `*` and `~` are dropped. (An underscore is kept:
   it is a word character.)
3. Lowercase.
4. Keep letters, digits and combining marks of any script, `_` and `-`, and
   spaces. Drop every other character (punctuation, symbols, arrows, dashes
   other than `-`, emoji).
5. Turn each space into `-`. Runs are not collapsed: `A → B` becomes `a--b`.
6. A slug seen before in the same file gets `-1`, `-2`, ... in document order.

Headings inside fenced code blocks (``` or ~~~) are not headings. Setext
headings (underlined with `===` or `---`) are not recognised; the docs use ATX
only. Run with `--self-test` to run the slug tests.
"""

import re
import sys
import unicodedata
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REGISTRY = ROOT / "rustconn-core/src/protocol/component_spec.rs"

HEADING = re.compile(r"^ {0,3}(#{1,6})[ \t]+(.*?)[ \t]*$")
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})")


def slugify(text: str) -> str:
    text = re.sub(r"\s#+\s*$", "", text).strip()
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"[`*~]", "", text).lower()
    kept = []
    for ch in text:
        if ch == " ":
            kept.append("-")
        elif ch in "_-" or ch.isalnum() or unicodedata.category(ch).startswith("M"):
            kept.append(ch)
    return "".join(kept)


def slugs(markdown: str) -> set:
    seen: dict = {}
    result = set()
    fence = None
    for line in markdown.splitlines():
        m = FENCE.match(line)
        if m:
            marker = m.group(1)[0]
            if fence is None:
                fence = marker
            elif fence == marker:
                fence = None
            continue
        if fence:
            continue
        h = HEADING.match(line)
        if not h:
            continue
        base = slugify(h.group(2))
        n = seen.get(base, 0)
        seen[base] = n + 1
        result.add(base if n == 0 else f"{base}-{n}")
    return result


def registry_anchors() -> list:
    source = REGISTRY.read_text(encoding="utf8")
    return re.findall(r'doc_anchor:\s*Some\("([^"]+)"\)', source)


def check() -> int:
    failures = []
    anchors = registry_anchors()
    for anchor in anchors:
        path, _, slug = anchor.partition("#")
        file = ROOT / path
        if not slug or not file.is_file():
            failures.append(f"{anchor}: file missing or no #slug")
        elif slug not in slugs(file.read_text(encoding="utf8")):
            failures.append(f"{anchor}: no heading with this slug in {path}")
    for failure in failures:
        print(f"FAIL: {failure}", file=sys.stderr)
    if not failures:
        print(f"OK: {len(anchors)} documentation anchor(s) resolve")
    return 1 if failures else 0


def self_test() -> int:
    cases = [
        ("Hello World", "hello-world"),
        ("`rustconn-cli` Commands", "rustconn-cli-commands"),
        ("Settings → Clients", "settings--clients"),
        ("WinRM (Windows PowerShell)", "winrm-windows-powershell"),
        ("Automatic Login (Telnet & Serial)", "automatic-login-telnet--serial"),
        ("QUIC (quicssh) ProxyCommand preset", "quic-quicssh-proxycommand-preset"),
        ("1Password Not Working", "1password-not-working"),
        ("What's new in 0.26?", "whats-new-in-026"),
        ("Right Shift – hotkeys", "right-shift--hotkeys"),
        ("snake_case and **bold** and [a link](http://x.y/z)", "snake_case-and-bold-and-a-link"),
        ("Налаштування клієнтів", "налаштування-клієнтів"),
        ("Café ☕ menu", "café--menu"),
        ("Closing hashes ##", "closing-hashes"),
        ("C# and F#", "c-and-f"),
    ]
    failed = 0
    for heading, expected in cases:
        got = slugify(heading)
        if got != expected:
            print(f"FAIL slugify({heading!r}) = {got!r}, want {expected!r}", file=sys.stderr)
            failed += 1
    doc = "\n".join(
        [
            "# Top",
            "```",
            "# Not a heading",
            "```",
            "## Same",
            "## Same",
            "### Same",
            "~~~sh",
            "## Fenced",
            "~~~",
            "####### seven hashes is text",
            "#NoSpace",
        ]
    )
    want = {"top", "same", "same-1", "same-2"}
    if slugs(doc) != want:
        print(f"FAIL slugs() = {sorted(slugs(doc))}, want {sorted(want)}", file=sys.stderr)
        failed += 1
    if failed == 0:
        print(f"OK: {len(cases) + 1} slug test(s) passed")
    return 1 if failed else 0


if __name__ == "__main__":
    if "--self-test" in sys.argv:
        sys.exit(self_test())
    if "--list" in sys.argv:
        for f in sys.argv[sys.argv.index("--list") + 1 :]:
            for s in sorted(slugs(Path(f).read_text(encoding="utf8"))):
                print(s)
        sys.exit(0)
    sys.exit(check())
