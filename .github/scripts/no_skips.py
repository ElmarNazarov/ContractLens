"""Fail CI when a mandatory test was skipped instead of run (SD-08 "no skipped failing tests for
mandatory scope"; CONTRACTLENS_REQUIRE_INTEGRATION=1).

Usage: python .github/scripts/no_skips.py [--junit pytest.xml] [--tap node.tap] [--log output.log] ...

--junit  pytest JUnit XML: any <skipped> test case fails.
--tap    node --test TAP output: any '# SKIP' directive or a non-zero '# skipped'/'# skip' summary fails.
--log    plain output of `cargo test -- --nocapture` or scripts/e2e.sh: a line that starts with
         'skip', 'skipped' or 'skipping' (how those runners report a missing tool) fails.
"""

from __future__ import annotations

import re
import sys
import xml.etree.ElementTree as ET  # noqa: S405 - parses CI output produced by our own test run
from pathlib import Path

LOG_SKIP = re.compile(r"^\s*(?:skip|skipped|skipping)\b", re.IGNORECASE)
TAP_DIRECTIVE = re.compile(r"^\s*(?:not )?ok\b.*#\s*SKIP\b", re.IGNORECASE)
TAP_SUMMARY = re.compile(r"^#\s*(?:skip|skipped)\s+(\d+)\s*$", re.IGNORECASE)


def junit_skips(path: Path) -> list[str]:
    root = ET.parse(path).getroot()  # noqa: S314
    out = []
    for case in root.iter("testcase"):
        sk = case.find("skipped")
        if sk is not None:
            out.append(f"{case.get('classname')}::{case.get('name')}: {sk.get('message', '')}")
    return out


def tap_skips(text: str) -> list[str]:
    out = [ln.strip() for ln in text.splitlines() if TAP_DIRECTIVE.match(ln)]
    for ln in text.splitlines():
        m = TAP_SUMMARY.match(ln.strip())
        if m and int(m.group(1)) > 0 and not out:
            out.append(ln.strip())
    return out


def log_skips(text: str) -> list[str]:
    return [ln.strip() for ln in text.splitlines() if LOG_SKIP.match(ln)]


def main(argv: list[str]) -> int:
    found: list[str] = []
    it = iter(argv)
    checked = 0
    for flag in it:
        path = Path(next(it))
        checked += 1
        if flag == "--junit":
            found += [f"{path}: {s}" for s in junit_skips(path)]
        elif flag == "--tap":
            found += [f"{path}: {s}" for s in tap_skips(path.read_text(encoding="utf-8", errors="replace"))]
        elif flag == "--log":
            found += [f"{path}: {s}" for s in log_skips(path.read_text(encoding="utf-8", errors="replace"))]
        else:
            print(f"unknown option {flag}", file=sys.stderr)
            return 2
    if not checked:
        print(__doc__, file=sys.stderr)
        return 2
    for s in found:
        print("SKIPPED", s)
    if found:
        print(f"{len(found)} mandatory test(s) skipped: install the missing tool or artifact instead of skipping (SD-08)")
        return 1
    print(f"no skipped tests in {checked} report(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
