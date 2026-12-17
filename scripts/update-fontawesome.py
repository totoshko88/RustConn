#!/usr/bin/env python3
"""Refresh the Font Awesome Free icons RustConn bundles.

Usage: scripts/update-fontawesome.py <unpacked @fortawesome/fontawesome-free package>

Download and unpack the npm package first, for example:

    curl -LO https://registry.npmjs.org/@fortawesome/fontawesome-free/-/fontawesome-free-X.Y.Z.tgz
    tar -xzf fontawesome-free-X.Y.Z.tgz        # gives ./package
    scripts/update-fontawesome.py package

The script replaces rustconn/assets/fontawesome/ with:

- brands/: one SVG per icon, as the package ships it minus
  the licence comment (LICENSE.txt in the same folder carries it once);
- index.tsv: style, name, label and search terms of every icon, one per line,
  which the icon picker searches;
- LICENSE.txt and VERSION.

build.rs compiles the SVGs into a GResource, so the icons ship inside the
binary on every platform.
"""

import json
import re
import shutil
import sys
from pathlib import Path

# Only the brands set ships: logos of systems, clouds and vendors, which no
# icon theme has. Solid and regular would add ~1,600 KB of icons the theme's
# own names already cover.
STYLES = ("brands",)
COMMENT = re.compile(r"<!--.*?-->", re.S)
NAME = re.compile(r"^[a-z0-9]+(-[a-z0-9]+)*$")


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    package = Path(sys.argv[1])
    target = Path(__file__).resolve().parent.parent / "rustconn" / "assets" / "fontawesome"

    version = json.loads((package / "package.json").read_text())["version"]
    families = json.loads((package / "metadata" / "icon-families.json").read_text())

    if target.exists():
        shutil.rmtree(target)
    rows = []
    for style in STYLES:
        (target / style).mkdir(parents=True)
        for svg in sorted((package / "svgs" / style).glob("*.svg")):
            name = svg.stem
            if not NAME.match(name):
                print(f"skipping {style}/{svg.name}: not a plain icon name", file=sys.stderr)
                continue
            text = COMMENT.sub("", svg.read_text()).strip() + "\n"
            (target / style / svg.name).write_text(text)
            meta = families.get(name, {})
            label = " ".join(str(meta.get("label", name)).split())
            terms = " ".join(
                sorted({" ".join(str(t).split()).lower() for t in meta.get("search", {}).get("terms", [])})
            )
            rows.append(f"{style}\t{name}\t{label}\t{terms}")

    (target / "index.tsv").write_text("\n".join(rows) + "\n")
    shutil.copy(package / "LICENSE.txt", target / "LICENSE.txt")
    (target / "VERSION").write_text(version + "\n")
    print(f"Font Awesome Free {version}: {len(rows)} icons in {target}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
