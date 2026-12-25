"""Tests of check_branch_protection.py."""

from __future__ import annotations

import sys
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_branch_protection as cbp  # noqa: E402


def branch(contexts: list[str], level: str = "everyone") -> dict[str, Any]:
    return {"protected": True, "protection": {"required_status_checks": {"enforcement_level": level, "contexts": contexts}}}


def test_names_follow_github(tmp_path: Path) -> None:
    (tmp_path / "c.yml").write_text("jobs: {inner: {}}", encoding="utf-8")
    jobs = {"a": {}, "m": {"strategy": {"matrix": {"v": ["3.12", "3.13"]}}}, "r": {"uses": "./c.yml"}}
    assert cbp.check_names({"jobs": jobs}, tmp_path) == {"a", "m (3.12)", "m (3.13)", "r / inner"}


def test_a_matching_protection_passes() -> None:
    assert cbp.problems(branch(["a"]), {"a"}) == []


def test_gaps_are_reported() -> None:
    assert cbp.problems({"protected": False}, {"a"}) == ["main is not protected"]
    assert cbp.problems(branch(["old"], "non_admins"), {"a"}) == [
        "job is not a required check: a",
        "required check has no job in ci.yml: old",
        "required checks do not bind administrators",
    ]
