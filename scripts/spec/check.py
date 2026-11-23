"""SDD gate (SD-02, SD-07): every requirement ID in the spec is traced to a feature folder and
to evidence that exists. Test references `file::name` must name a real test.

Usage: python scripts/spec/check.py [--report]
"""

from __future__ import annotations

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
STATUSES = {"covered", "partial", "unmeasured"}


def main() -> int:
    errors: list[str] = []
    if subprocess.run([sys.executable, str(ROOT / "scripts/spec/requirements.py"), "--check"], capture_output=True).returncode:
        errors.append("docs/specifications/requirements.yaml is stale")
    reqs = yaml.safe_load((ROOT / "docs/specifications/requirements.yaml").read_text(encoding="utf-8"))["requirements"]
    trace = yaml.safe_load((ROOT / "docs/specifications/traceability.yaml").read_text(encoding="utf-8"))
    for rid in reqs:
        if rid not in trace:
            errors.append(f"{rid}: no traceability entry")
    for rid, e in trace.items():
        if rid not in reqs:
            errors.append(f"{rid}: orphan traceability entry (not in the spec)")
            continue
        if e.get("status") not in STATUSES:
            errors.append(f"{rid}: status must be one of {sorted(STATUSES)}")
        if e.get("status") != "covered" and not e.get("gap"):
            errors.append(f"{rid}: a {e.get('status')} entry must state its gap")
        feat = ROOT / e.get("feature", "")
        if not (feat / "spec.md").exists():
            errors.append(f"{rid}: feature folder {e.get('feature')} has no spec.md")
        elif rid not in (feat / "spec.md").read_text(encoding="utf-8"):
            errors.append(f"{rid}: not listed in {e.get('feature')}/spec.md")
        for ev in e.get("evidence") or []:
            path, _, name = ev.partition("::")
            p = ROOT / path
            if not p.exists():
                errors.append(f"{rid}: evidence {path} does not exist")
            elif name and not re.search(rf"(fn|def) {re.escape(name)}\b", p.read_text(encoding="utf-8")):
                errors.append(f"{rid}: {path} has no test {name}")
        if not e.get("evidence"):
            errors.append(f"{rid}: no evidence")
    for line in errors:
        print("ERROR", line)
    c = Counter(e.get("status") for e in trace.values())
    print(f"{len(reqs)} requirements; " + ", ".join(f"{k} {v}" for k, v in sorted(c.items())))
    if "--report" in sys.argv:
        for rid, e in trace.items():
            if e.get("gap"):
                print(f"  {rid} [{e['status']}] {e['gap']}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
