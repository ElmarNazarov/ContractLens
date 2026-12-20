"""Per-group branch coverage from lcov files (CL-NFR-18).

Usage: python scripts/ops/coverage_report.py --policy scripts/ops/coverage-policy.json [--root DIR]
                                             [--markdown OUT.md] [--json OUT.json] FILE [FILE ...]

FILE is an lcov file (pytest-cov, cargo llvm-cov --lcov) or a `cargo llvm-cov --json --summary-only`
export. For Rust, pass the JSON summary: its per-file branch counts are the tool's own numbers (the lcov
export attributes some macro-expanded branches differently). In lcov, BRF/BRH win when present;
otherwise BRDA records are counted, and a '-' taken count (never reached) is a miss.
Exit 1 only when a group listed under "enforced" is below the target, or when a policy path matched no
instrumented file (a renamed module must not silently drop out of the report).
"""

from __future__ import annotations

import argparse
import json
import sys
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any


@dataclass
class FileCov:
    branches: int = 0
    branches_hit: int = 0
    lines: int = 0
    lines_hit: int = 0


def parse_lcov(text: str) -> dict[str, FileCov]:
    out: dict[str, FileCov] = {}
    cur: FileCov | None = None
    brf: int | None = None
    brh: int | None = None
    for raw in text.splitlines():
        line = raw.strip()
        if line.startswith("SF:"):
            path = line[3:].replace("\\", "/")
            cur = out.setdefault(path, FileCov())
            brf = brh = None
        elif cur is None:
            continue
        elif line.startswith("BRDA:"):
            taken = line[5:].split(",", 3)[3]
            cur.branches += 1
            if taken not in ("-", "0"):
                cur.branches_hit += 1
        elif line.startswith("BRF:"):
            brf = int(line[4:])
        elif line.startswith("BRH:"):
            brh = int(line[4:])
        elif line.startswith("DA:"):
            _, hits = line[3:].split(",", 1)[:2]
            cur.lines += 1
            if hits.split(",")[0] not in ("0",):
                cur.lines_hit += 1
        elif line == "end_of_record":
            if brf is not None and brh is not None:
                cur.branches, cur.branches_hit = brf, brh
            cur = None
    return out


def parse_llvm_json(text: str) -> dict[str, FileCov]:
    out: dict[str, FileCov] = {}
    for f in json.loads(text)["data"][0]["files"]:
        s = f["summary"]
        out[f["filename"].replace("\\", "/")] = FileCov(
            s["branches"]["count"], s["branches"]["covered"], s["lines"]["count"], s["lines"]["covered"]
        )
    return out


def relative(path: str, root: str) -> str:
    p = PurePosixPath(path)
    r = PurePosixPath(root.replace("\\", "/"))
    try:
        return str(p.relative_to(r))
    except ValueError:
        pass
    # Container paths (/src/...) or site-packages copies: match on the repository-relative suffix.
    parts = p.parts
    for anchor in ("crates", "plugins", "integrations", "services", "sdk"):
        if anchor in parts:
            return str(PurePosixPath(*parts[parts.index(anchor) :]))
    for anchor in ("contractlens_mcp", "contractlens_ai"):
        if anchor in parts:
            pkg = {"contractlens_mcp": "integrations/mcp/src", "contractlens_ai": "services/ai-worker/src"}[anchor]
            return f"{pkg}/" + str(PurePosixPath(*parts[parts.index(anchor) :]))
    return str(p)


def pct(hit: int, total: int) -> float | None:
    return None if total == 0 else round(100.0 * hit / total, 1)


def report(policy: dict[str, Any], files: dict[str, FileCov]) -> tuple[list[dict[str, Any]], list[str]]:
    target = float(policy["target"])
    enforced = set(policy.get("enforced", []))
    rows, errors = [], []
    for group, paths in policy["groups"].items():
        b = bh = ln = lh = 0
        for path in paths:
            fc = files.get(path)
            if fc is None:
                errors.append(f"{group}: {path} has no coverage data (renamed, not compiled, or not run)")
                continue
            b, bh, ln, lh = b + fc.branches, bh + fc.branches_hit, ln + fc.lines, lh + fc.lines_hit
        bp = pct(bh, b)
        status = "n/a" if bp is None else ("meets target" if bp >= target else f"below target by {target - bp:.1f}")
        if group in enforced and (bp is None or bp < target):
            errors.append(f"{group}: enforced group at {bp}% branch coverage, below the {target}% target")
        rows.append(
            {"group": group, "branches": b, "branchesHit": bh, "branchPct": bp, "lines": ln, "linesHit": lh,
             "linePct": pct(lh, ln), "enforced": group in enforced, "status": status}
        )
    return rows, errors


def markdown(rows: list[dict[str, Any]], target: float) -> str:
    out = [f"| Group | Branches hit / total | Branch % | Line % | Target {target:.0f}% |", "|---|---|---|---|---|"]
    for r in rows:
        out.append(
            f"| {r['group']} | {r['branchesHit']} / {r['branches']} | {r['branchPct'] if r['branchPct'] is not None else 'n/a'} | "
            f"{r['linePct'] if r['linePct'] is not None else 'n/a'} | {r['status']}{' (enforced)' if r['enforced'] else ''} |"
        )
    return "\n".join(out) + "\n"


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--policy", required=True)
    ap.add_argument("--root", default=".")
    ap.add_argument("--markdown")
    ap.add_argument("--json")
    ap.add_argument("lcov", nargs="+")
    a = ap.parse_args(argv)
    policy = json.loads(Path(a.policy).read_text(encoding="utf-8"))
    root = str(Path(a.root).resolve()).replace("\\", "/")
    files: dict[str, FileCov] = {}
    for f in a.lcov:
        text = Path(f).read_text(encoding="utf-8")
        parsed = parse_llvm_json(text) if f.endswith(".json") else parse_lcov(text)
        for path, fc in parsed.items():
            rel = relative(path, root)
            acc = files.setdefault(rel, FileCov())
            acc.branches += fc.branches
            acc.branches_hit += fc.branches_hit
            acc.lines += fc.lines
            acc.lines_hit += fc.lines_hit
    rows, errors = report(policy, files)
    md = markdown(rows, float(policy["target"]))
    sys.stdout.write(md)
    if a.markdown:
        Path(a.markdown).write_text(md, encoding="utf-8")
    if a.json:
        Path(a.json).write_text(json.dumps(rows, indent=2) + "\n", encoding="utf-8")
    for e in errors:
        print("ERROR", e, file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
