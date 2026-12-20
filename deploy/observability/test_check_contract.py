"""Tests for deploy/observability/check_contract.py: the shipped rules and dashboards pass, and each kind
of contract violation is reported."""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

import pytest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import check_contract  # noqa: E402


@pytest.fixture()
def tree(tmp_path: Path) -> Path:
    for name in ("metrics.json", "alerts.yml"):
        shutil.copy(HERE / name, tmp_path / name)
    shutil.copytree(HERE / "dashboards", tmp_path / "dashboards")
    return tmp_path


def edit_alerts(root: Path, old: str, new: str) -> None:
    p = root / "alerts.yml"
    text = p.read_text(encoding="utf-8")
    assert old in text
    p.write_text(text.replace(old, new, 1), encoding="utf-8")


def test_shipped_files_pass() -> None:
    assert check_contract.check(HERE) == []


def test_undeclared_metric_is_reported(tree: Path) -> None:
    edit_alerts(tree, "max(contractlens_queue_depth) > 20", "max(contractlens_queue_length) > 20")
    assert any("contractlens_queue_length is not in metrics.json" in e for e in check_contract.check(tree))


def test_undeclared_or_identifier_label_is_reported(tree: Path) -> None:
    edit_alerts(tree, 'contractlens_witnesses_total{validated="false"}', 'contractlens_witnesses_total{project="acme"}')
    assert any("label 'project' is not declared" in e for e in check_contract.check(tree))


def test_grouping_by_undeclared_label_is_reported(tree: Path) -> None:
    edit_alerts(tree, "sum by (le) (rate(contractlens_solver_duration_seconds_bucket[15m]))",
                "sum by (le, mapping) (rate(contractlens_solver_duration_seconds_bucket[15m]))")
    assert any("grouping label 'mapping'" in e for e in check_contract.check(tree))


def test_forbidden_label_in_contract_is_reported(tree: Path) -> None:
    p = tree / "metrics.json"
    doc = json.loads(p.read_text(encoding="utf-8"))
    doc["metrics"]["contractlens_jobs"]["labels"].append("job_id")
    p.write_text(json.dumps(doc), encoding="utf-8")
    assert any("forbidden label 'job_id'" in e for e in check_contract.check(tree))


def test_alert_topic_and_severity_are_required(tree: Path) -> None:
    edit_alerts(tree, "labels: {severity: warning, topic: backlog}", "labels: {severity: page, topic: queue}")
    errors = check_contract.check(tree)
    assert any("severity 'page'" in e for e in errors)
    assert any("topic 'queue'" in e for e in errors)
    assert any("no alert covers the topic 'backlog'" in e for e in errors)


def test_dashboard_expressions_are_checked(tree: Path) -> None:
    p = tree / "dashboards" / "contractlens-overview.json"
    doc = json.loads(p.read_text(encoding="utf-8"))
    doc["panels"][1]["targets"][0]["expr"] = 'sum by (schema) (rate(contractlens_http_requests_total{field="x"}[5m]))'
    p.write_text(json.dumps(doc), encoding="utf-8")
    errors = check_contract.check(tree)
    assert any("label 'field'" in e for e in errors)
    assert any("grouping label 'schema'" in e for e in errors)
