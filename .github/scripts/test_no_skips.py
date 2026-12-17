"""Tests for .github/scripts/no_skips.py: a skip in any runner's output fails the CI step."""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import no_skips  # noqa: E402

JUNIT_SKIP = """<?xml version="1.0" encoding="utf-8"?><testsuites><testsuite name="pytest" tests="2" skipped="1">
<testcase classname="tests.test_sdk" name="test_ok" time="0.1"/>
<testcase classname="tests.conftest" name="test_lifecycle" time="0.0"><skipped type="pytest.skip" message="contractlens-server binary not available"/></testcase>
</testsuite></testsuites>"""
JUNIT_OK = JUNIT_SKIP.replace('<skipped type="pytest.skip" message="contractlens-server binary not available"/>', "")


def test_junit_skip_fails(tmp_path: Path) -> None:
    (tmp_path / "s.xml").write_text(JUNIT_SKIP, encoding="utf-8")
    (tmp_path / "ok.xml").write_text(JUNIT_OK, encoding="utf-8")
    assert no_skips.main(["--junit", str(tmp_path / "s.xml")]) == 1
    assert no_skips.main(["--junit", str(tmp_path / "ok.xml")]) == 0


def test_tap_skip_directive_and_summary() -> None:
    assert no_skips.tap_skips("ok 1 - lifecycle # SKIP CONTRACTLENS_SERVER_BIN not set\n# skip 1\n")
    assert no_skips.tap_skips("# skip 2\n")
    assert not no_skips.tap_skips("ok 1 - lifecycle\n# skip 0\n# pass 1\n")


def test_cargo_and_e2e_skip_lines() -> None:
    log = "test a ... ok\nskipped: CONTRACTLENS_TEST_DATABASE_URL not set\nskipping TS: node not installed\nskip python wrapper (pip install wasmtime)\n"
    assert len(no_skips.log_skips(log)) == 3
    assert not no_skips.log_skips("test skip_list_is_bounded ... ok\nrunning 3 tests\n#[rustfmt::skip]\n")


def test_no_reports_is_a_usage_error() -> None:
    assert no_skips.main([]) == 2
