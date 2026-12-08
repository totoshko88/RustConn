#!/usr/bin/env python3
# /// script
# requires-python = ">=3.9"
# dependencies = [
#    "PyYAML<7.0.0,>=6.0.2",
# ]
# ///
"""Copy the bundled modules' archive sources from the Flatpak manifest to Flathub.

MAINTAINER-RUN when it writes: Flathub's generative AI policy keeps agents out
of packaging/flathub/ (packaging/AGENTS.md, "Flathub is maintainer-only").
Called by scripts/sync-cargo-sources.sh; an agent runs only --check, or the
write form against a copy (scripts/test-flathub-sources.sh does).

The two manifests drift independently: a FreeRDP, VTE or fast_float bump lands
in packaging/flatpak/ and the Flathub copy keeps the old tarball until someone
edits it by hand. This copies, for every module present in both manifests, the
`url`, `sha256` and `mirror-urls` of its archive and file sources, paired in
order. Nothing else: the app's own git source (the tag is
scripts/flathub-tag.sh's job), build options, config-opts and comments stay as
they are, and a module whose definition also differs elsewhere is named so its
other changes get a look by hand.

The edit is line-based, so the file keeps its formatting and comments. Each old
value must appear on exactly one line, and the result is parsed again and must
equal the old document with only those fields replaced. Anything that does not
fit that shape is refused rather than guessed.

Usage:
  flathub_sources.py [--check] [--local PATH] [--flathub PATH]

Exit codes:
  0  in sync, or synced
  1  --check found drift, a module could not be synced, or a file is unreadable
  2  bad arguments
"""

import argparse
import copy
import difflib
import re
import sys

import yaml

LOCAL = "packaging/flatpak/io.github.totoshko88.RustConn.yml"
FLATHUB = "packaging/flathub/io.github.totoshko88.RustConn.yml"
SYNCED_TYPES = ("archive", "file")
FIELDS = ("url", "sha256")


def load(stream):
    """Parse YAML with every scalar kept as the string it is written as.

    The default loader turns a sha256 made only of digits into an int (and drops
    its leading zeros) and one like `12e45…` into a float; flatpak-builder reads
    them as strings, and so must this.
    """
    return yaml.load(stream, Loader=yaml.BaseLoader)


class Refused(Exception):
    """A module whose sources cannot be synced without guessing."""


def modules(doc):
    """Every module dict of a manifest, nested ones included, by name."""
    found = {}

    def walk(node):
        for module in node.get("modules", []) or []:
            if not isinstance(module, dict):
                continue  # a path to another manifest file
            name = module.get("name")
            if name in found:
                raise Refused(f"module {name!r} appears twice")
            found[name] = module
            walk(module)

    walk(doc)
    return found


def archive_sources(module):
    return [
        source
        for source in module.get("sources", []) or []
        if isinstance(source, dict)
        and source.get("type") in SYNCED_TYPES
        and source.get("url")
        and source.get("sha256")
    ]


def planned_changes(local_doc, flathub_doc):
    """[(module name, flathub source, local source)] for sources that differ."""
    local_modules = modules(local_doc)
    flathub_modules = modules(flathub_doc)
    changes, refused, notes = [], [], []
    for name, flathub_module in flathub_modules.items():
        local_module = local_modules.get(name)
        if local_module is None:
            notes.append(f"{name}: only in the Flathub manifest, left as it is")
            continue
        theirs = archive_sources(flathub_module)
        ours = archive_sources(local_module)
        if len(theirs) != len(ours):
            refused.append(
                f"{name}: {len(ours)} archive source(s) in the Flatpak manifest, "
                f"{len(theirs)} in Flathub; edit it by hand"
            )
            continue
        differing = [
            (name, old, new)
            for old, new in zip(theirs, ours)
            if any(old.get(f) != new.get(f) for f in FIELDS)
            or (old.get("mirror-urls") or []) != (new.get("mirror-urls") or [])
        ]
        if not differing:
            continue
        changes.extend(differing)
        rest_local = {k: v for k, v in local_module.items() if k not in ("sources", "modules")}
        rest_flathub = {k: v for k, v in flathub_module.items() if k not in ("sources", "modules")}
        other = sorted(k for k in rest_local.keys() | rest_flathub.keys() if rest_local.get(k) != rest_flathub.get(k))
        if other:
            notes.append(f"{name}: also differs in {', '.join(other)}; not synced, check it by hand")
    for name in local_modules.keys() - flathub_modules.keys():
        notes.append(f"{name}: only in the Flatpak manifest, not added to Flathub")
    return changes, refused, notes


def value_pattern(key, value):
    """A line holding `key: value`, optionally as a list item, quoted or not."""
    prefix = r"-\s+" if key is None else rf"(?:-\s+)?{re.escape(key)}:\s+"
    return re.compile(
        rf"^(?P<head>\s*{prefix})(?P<q>['\"]?){re.escape(value)}(?P=q)(?P<tail>\s*(?:#.*)?)$"
    )


def replace_once(lines, key, old, new, where):
    pattern = value_pattern(key, old)
    hits = [i for i, line in enumerate(lines) if pattern.match(line)]
    if len(hits) != 1:
        raise Refused(f"{where}: {old!r} is on {len(hits)} lines, expected exactly one")
    i = hits[0]
    m = pattern.match(lines[i])
    lines[i] = f"{m['head']}{m['q']}{new}{m['q']}{m['tail']}"


def apply(text, changes):
    lines = text.split("\n")
    for name, old, new in changes:
        for field in FIELDS:
            if old[field] != new[field]:
                replace_once(lines, field, old[field], new[field], f"{name} {field}")
        old_mirrors = old.get("mirror-urls") or []
        new_mirrors = new.get("mirror-urls") or []
        if old_mirrors != new_mirrors:
            if len(old_mirrors) != len(new_mirrors):
                raise Refused(f"{name}: a different number of mirror-urls; edit it by hand")
            for before, after in zip(old_mirrors, new_mirrors):
                if before != after:
                    replace_once(lines, None, before, after, f"{name} mirror-urls")
    return "\n".join(lines)


def expected_after(flathub_doc, changes):
    """The Flathub document with only the synced fields replaced."""
    want = copy.deepcopy(flathub_doc)
    by_module = {}
    for name, old, new in changes:
        by_module.setdefault(name, []).append((old, new))
    for name, module in modules(want).items():
        for old, new in by_module.get(name, []):
            for source in archive_sources(module):
                if source == old:
                    for field in FIELDS:
                        source[field] = new[field]
                    if "mirror-urls" in old or "mirror-urls" in new:
                        source["mirror-urls"] = list(new.get("mirror-urls") or [])
                    break
    return want


def short(url):
    return url.rsplit("/", 1)[-1]


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--check", action="store_true", help="report drift, write nothing")
    parser.add_argument("--local", default=LOCAL)
    parser.add_argument("--flathub", default=FLATHUB)
    args = parser.parse_args(argv)

    try:
        with open(args.local, encoding="utf-8") as f:
            local_doc = load(f)
        with open(args.flathub, encoding="utf-8") as f:
            flathub_text = f.read()
        flathub_doc = load(flathub_text)
        changes, refused, notes = planned_changes(local_doc, flathub_doc)
    except (OSError, yaml.YAMLError, Refused) as e:
        print(f"FAIL: {e}", file=sys.stderr)
        return 1

    for name, old, new in changes:
        print(f"{'drift' if args.check else 'sync'}: {name}: {short(old['url'])} -> {short(new['url'])}")
    for line in refused:
        print(f"FAIL: {line}", file=sys.stderr)
    for line in notes:
        print(f"note: {line}")

    if not changes:
        if not refused:
            print(f"OK: the bundled module sources in {args.flathub} match {args.local}")
        return 1 if refused else 0
    if args.check:
        print(f"Sync with: scripts/sync-cargo-sources.sh (maintainer only; it writes {args.flathub})")
        return 1

    try:
        new_text = apply(flathub_text, changes)
        if load(new_text) != expected_after(flathub_doc, changes):
            raise Refused("the edited file parses to something other than the planned change")
    except (Refused, yaml.YAMLError) as e:
        print(f"FAIL: {e}; {args.flathub} left unchanged", file=sys.stderr)
        return 1

    sys.stdout.writelines(
        difflib.unified_diff(
            flathub_text.splitlines(keepends=True),
            new_text.splitlines(keepends=True),
            fromfile=f"a/{args.flathub}",
            tofile=f"b/{args.flathub}",
        )
    )
    with open(args.flathub, "w", encoding="utf-8") as f:
        f.write(new_text)
    print(f"Wrote {len(changes)} module source(s) to {args.flathub}")
    return 1 if refused else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
