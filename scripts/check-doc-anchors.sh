#!/usr/bin/env bash
# Documentation anchors named in the component registry must exist.
# Runs the slug self-test, then the check; see check-doc-anchors.py for the rules.
set -euo pipefail
cd "$(dirname "$0")/.."
if ! command -v python3 >/dev/null 2>&1; then
    printf 'FAIL: python3 not found\n' >&2
    exit 1
fi
python3 scripts/check-doc-anchors.py --self-test
python3 scripts/check-doc-anchors.py
