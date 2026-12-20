"""Unit tests for scripts/ops/coverage_report.py on a hand-written lcov sample."""

from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import coverage_report as cr  # noqa: E402

SAMPLE = """\
TN:
SF:/src/crates/core/src/dsl.rs
DA:1,5
DA:2,0
BRDA:10,0,0,3
BRDA:10,0,1,0
BRDA:11,0,0,-
BRDA:11,0,1,1
end_of_record
SF:/src/crates/server/src/auth.rs
DA:3,1
BRDA:5,0,0,1
BRDA:5,0,1,1
BRDA:6,0,0,0
BRF:2
BRH:2
end_of_record
SF:/opt/venv/lib/python3.13/site-packages/contractlens_ai/redact.py
DA:1,1
BRDA:2,0,jump to line 3,1
BRDA:2,0,jump to line 5,0
end_of_record
"""

POLICY = {"target": 85.0, "groups": {"grammar": ["crates/core/src/dsl.rs"], "authority": ["crates/server/src/auth.rs"]}, "enforced": []}


def files() -> dict[str, cr.FileCov]:
    return {cr.relative(p, "/src"): fc for p, fc in cr.parse_lcov(SAMPLE).items()}


def test_branches_count_unreached_records_as_misses() -> None:
    dsl = files()["crates/core/src/dsl.rs"]
    assert (dsl.branches, dsl.branches_hit) == (4, 2)  # '-' (never reached) and '0' are misses
    assert (dsl.lines, dsl.lines_hit) == (2, 1)


def test_brf_and_brh_win_over_brda_records() -> None:
    auth = files()["crates/server/src/auth.rs"]
    assert (auth.branches, auth.branches_hit) == (2, 2)


def test_llvm_json_summary_is_read_per_file() -> None:
    js = json.dumps({"data": [{"files": [{"filename": "/src/crates/core/src/dsl.rs", "summary": {
        "branches": {"count": 30, "covered": 19}, "lines": {"count": 100, "covered": 80}}}]}]})
    fc = cr.parse_llvm_json(js)["/src/crates/core/src/dsl.rs"]
    assert (fc.branches, fc.branches_hit, fc.lines, fc.lines_hit) == (30, 19, 100, 80)


def test_site_packages_paths_map_back_to_the_repository() -> None:
    assert "services/ai-worker/src/contractlens_ai/redact.py" in files()


def test_groups_report_measured_values_without_failing_below_target() -> None:
    rows, errors = cr.report(POLICY, files())
    by = {r["group"]: r for r in rows}
    assert by["grammar"]["branchPct"] == 50.0 and by["grammar"]["status"].startswith("below target")
    assert by["authority"]["branchPct"] == 100.0 and by["authority"]["status"] == "meets target"
    assert errors == []


def test_an_enforced_group_below_target_fails() -> None:
    rows, errors = cr.report({**POLICY, "enforced": ["grammar"]}, files())
    assert any("grammar" in e and "below" in e for e in errors)


def test_a_policy_path_without_data_fails() -> None:
    _, errors = cr.report({**POLICY, "groups": {"grammar": ["crates/core/src/gone.rs"]}}, files())
    assert errors and "no coverage data" in errors[0]


def test_cli_writes_markdown_and_json(tmp_path: Path) -> None:
    lcov = tmp_path / "x.lcov"
    lcov.write_text(SAMPLE, encoding="utf-8")
    pol = tmp_path / "p.json"
    pol.write_text(json.dumps(POLICY), encoding="utf-8")
    md, js = tmp_path / "c.md", tmp_path / "c.json"
    assert cr.main(["--policy", str(pol), "--root", "/src", "--markdown", str(md), "--json", str(js), str(lcov)]) == 0
    assert "| grammar | 2 / 4 | 50.0 |" in md.read_text(encoding="utf-8")
    assert json.loads(js.read_text(encoding="utf-8"))[1]["branchPct"] == 100.0
