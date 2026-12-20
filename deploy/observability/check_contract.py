"""Check that the alert rules and Grafana dashboards in deploy/observability use only the metric contract
in metrics.json (spec §11 "no schema text, sample values or unbounded labels in metrics", §13, §17.3).

* every contractlens_* series named in a PromQL expression is a declared metric (histograms may add
  _bucket, _count and _sum);
* every label matcher or grouping label is declared for a metric of that expression, or is one of the
  Prometheus-owned labels (le, job, instance);
* no declared label is in forbiddenLabels (identifiers, schema text, samples, tokens);
* every alert has a severity from `severities`, a topic from `alertTopics`, a summary and a description,
  and every topic is covered by at least one alert.

Usage: python deploy/observability/check_contract.py [DIR]   (exit 1 on any finding)
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path
from typing import Any

import yaml

PROM_LABELS = {"le", "job", "instance"}
HIST_SUFFIXES = ("_bucket", "_count", "_sum")
METRIC = re.compile(r"\b(contractlens_[a-z0-9_]+|up)\b(\s*\{([^}]*)\})?")
MATCHER = re.compile(r"([a-zA-Z_][a-zA-Z0-9_]*)\s*(=~|!~|!=|=)")
GROUPING = re.compile(r"\b(?:by|without|on|ignoring|group_left|group_right)\s*\(([^)]*)\)")


def base_metric(name: str, metrics: dict[str, Any]) -> str | None:
    if name in metrics:
        return name
    for suf in HIST_SUFFIXES:
        if name.endswith(suf) and metrics.get(name[: -len(suf)], {}).get("type") == "histogram":
            return name[: -len(suf)]
    return None


def check_expr(where: str, expr: str, metrics: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    allowed: set[str] = set(PROM_LABELS)
    for m in METRIC.finditer(expr):
        name, body = m.group(1), m.group(3) or ""
        if name == "up":
            labels: set[str] = set(PROM_LABELS)
        else:
            base = base_metric(name, metrics)
            if base is None:
                errors.append(f"{where}: {name} is not in metrics.json")
                continue
            labels = set(metrics[base]["labels"]) | PROM_LABELS
        allowed |= labels
        for lm in MATCHER.finditer(body):
            if lm.group(1) not in labels:
                errors.append(f"{where}: label {lm.group(1)!r} is not declared for {name}")
    for g in GROUPING.finditer(expr):
        for label in (x.strip() for x in g.group(1).split(",")):
            if label and label not in allowed:
                errors.append(f"{where}: grouping label {label!r} is not declared for the metrics of this expression")
    return errors


def dashboard_exprs(panel: dict[str, Any]) -> list[tuple[str, str]]:
    out = [(str(panel.get("title", "?")), str(t["expr"])) for t in panel.get("targets") or [] if "expr" in t]
    for sub in panel.get("panels") or []:
        out += dashboard_exprs(sub)
    return out


def check(root: Path) -> list[str]:
    contract = json.loads((root / "metrics.json").read_text(encoding="utf-8"))
    metrics: dict[str, Any] = contract["metrics"]
    forbidden = set(contract["forbiddenLabels"])
    topics = set(contract["alertTopics"])
    severities = set(contract["severities"])
    errors: list[str] = []
    for name, spec in metrics.items():
        if not name.startswith("contractlens_"):
            errors.append(f"metrics.json: {name} lacks the contractlens_ prefix")
        if spec["type"] == "counter" and not name.endswith("_total"):
            errors.append(f"metrics.json: counter {name} must end in _total")
        for label in spec["labels"]:
            if label in forbidden:
                errors.append(f"metrics.json: {name} declares the forbidden label {label!r}")

    rules = yaml.safe_load((root / "alerts.yml").read_text(encoding="utf-8"))
    seen_topics: set[str] = set()
    for group in rules["groups"]:
        for rule in group["rules"]:
            name = rule.get("alert") or rule.get("record") or "?"
            errors += check_expr(f"alerts.yml {name}", str(rule["expr"]), metrics)
            if "alert" not in rule:
                continue
            labels = rule.get("labels") or {}
            if labels.get("severity") not in severities:
                errors.append(f"alerts.yml {name}: severity {labels.get('severity')!r} not in {sorted(severities)}")
            if labels.get("topic") not in topics:
                errors.append(f"alerts.yml {name}: topic {labels.get('topic')!r} not in metrics.json alertTopics")
            seen_topics.add(str(labels.get("topic")))
            ann = rule.get("annotations") or {}
            if not ann.get("summary") or not ann.get("description"):
                errors.append(f"alerts.yml {name}: summary and description annotations are required")
    for t in sorted(topics - seen_topics):
        errors.append(f"alerts.yml: no alert covers the topic {t!r}")

    for dash in sorted((root / "dashboards").glob("*.json")):
        doc = json.loads(dash.read_text(encoding="utf-8"))
        exprs = [e for p in doc.get("panels") or [] for e in dashboard_exprs(p)]
        if not exprs:
            errors.append(f"{dash.name}: no PromQL panels")
        for title, expr in exprs:
            errors += check_expr(f"{dash.name} panel {title!r}", expr, metrics)
        for var in (doc.get("templating") or {}).get("list") or []:
            if var.get("type") == "query":
                errors += check_expr(f"{dash.name} variable {var.get('name')!r}", str(var.get("query", "")), metrics)
    return errors


def main(argv: list[str]) -> int:
    root = Path(argv[0]) if argv else Path(__file__).resolve().parent
    errors = check(root)
    for e in errors:
        print("ERROR", e)
    if not errors:
        print(f"observability contract ok ({root})")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
