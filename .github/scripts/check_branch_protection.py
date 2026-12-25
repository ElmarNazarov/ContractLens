"""Compare the protection of main with the CI jobs (SD-06).

Usage: python .github/scripts/check_branch_protection.py BRANCH_JSON CI_YML

BRANCH_JSON is the answer of GET /repos/{owner}/{repo}/branches/main. Every job of CI_YML must be a required
status check that also binds administrators, under the name GitHub gives it: the job ID, with the matrix
values in parentheses, or "job / called job" for a reusable workflow.
"""

from __future__ import annotations

import itertools
import json
import sys
from pathlib import Path
from typing import Any

import yaml


def check_names(workflow: dict[str, Any], root: Path) -> set[str]:
    names: set[str] = set()
    for job_id, job in workflow["jobs"].items():
        name = str(job.get("name", job_id))
        if "uses" in job:
            called = yaml.safe_load((root / job["uses"]).read_text(encoding="utf-8"))
            names |= {f"{name} / {inner}" for inner in check_names(called, root)}
            continue
        matrix = (job.get("strategy") or {}).get("matrix") or {}
        if {"include", "exclude"} & matrix.keys():
            raise SystemExit(f"job {job_id}: matrix include/exclude is not supported by this check")
        combos = itertools.product(*matrix.values()) if matrix else [()]
        names |= {f"{name} ({', '.join(map(str, c))})" if c else name for c in combos}
    return names


def problems(branch: dict[str, Any], expected: set[str]) -> list[str]:
    if not branch.get("protected"):
        return ["main is not protected"]
    checks = (branch.get("protection") or {}).get("required_status_checks") or {}
    required = set(checks.get("contexts") or [])
    out = [f"job is not a required check: {n}" for n in sorted(expected - required)]
    out += [f"required check has no job in ci.yml: {n}" for n in sorted(required - expected)]
    if checks.get("enforcement_level") != "everyone":
        out.append("required checks do not bind administrators")
    return out


def main(argv: list[str]) -> int:
    branch, ci = (Path(a) for a in argv)
    expected = check_names(yaml.safe_load(ci.read_text(encoding="utf-8")), Path.cwd())
    found = problems(json.loads(branch.read_text(encoding="utf-8")), expected)
    for p in found:
        print(f"FAIL {p}")
    if not found:
        print(f"ok   main is protected; {len(expected)} required checks match ci.yml")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
