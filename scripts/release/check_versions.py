"""Check that every released component carries the same version (CL-FR-39; spec §15 stage 21).

Usage: python scripts/release/check_versions.py [--tag vX.Y.Z[-rc.N]]

Reads the Cargo workspace, the Python and npm packages, and the Helm chart (version, appVersion and the
default image tags). With --tag they must also equal the tag; a release candidate vX.Y.Z-rc.N is built from
components at version X.Y.Z. Exit 1 and a list of differences otherwise.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PYPROJECTS = ["sdk/python", "integrations/mcp", "services/ai-worker", "verifier/solver-supervisor"]


def versions(root: Path) -> dict[str, str]:
    """Component -> declared version."""
    out = {"Cargo.toml": str(tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8-sig"))["workspace"]["package"]["version"])}
    for d in PYPROJECTS:
        out[f"{d}/pyproject.toml"] = str(tomllib.loads((root / d / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"])
    for d in ["sdk/typescript", "web"]:
        out[f"{d}/package.json"] = str(json.loads((root / d / "package.json").read_text(encoding="utf-8"))["version"])
    chart = root / "deploy/helm/contractlens"
    for key, value in re.findall(r'^(version|appVersion):\s*"?([^"\s]+)"?\s*$', (chart / "Chart.yaml").read_text(encoding="utf-8"), re.M):
        out[f"Chart.yaml {key}"] = value
    values = (chart / "values.yaml").read_text(encoding="utf-8")
    for name, value in re.findall(r"^  (server|web|mcp|aiWorker): contractlens/[a-z-]+:(\S+)\s*$", values, re.M):
        out[f"values.yaml image.{name}"] = value
    return out


def problems(found: dict[str, str], tag: str | None) -> list[str]:
    missing = [k for k in ("Chart.yaml version", "Chart.yaml appVersion", "values.yaml image.server") if k not in found]
    want = re.sub(r"-rc\.[1-9]\d*$", "", tag.removeprefix("v")) if tag else found["Cargo.toml"]
    return [f"{k}: not found" for k in missing] + [f"{k}: {v}, expected {want}" for k, v in found.items() if v != want]


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tag")
    tag = ap.parse_args(argv).tag
    found = versions(ROOT)
    bad = problems(found, tag)
    for p in bad:
        print("ERROR", p)
    if not bad:
        print(f"{len(found)} components at version {found['Cargo.toml']}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
