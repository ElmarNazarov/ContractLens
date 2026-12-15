"""Sanity checks for generated SBOMs (CL-NFR-20): every file is CycloneDX or SPDX JSON with at least one
component, and with --cargo-lock the Rust SBOMs together list every registry crate of Cargo.lock.

Usage: python .github/scripts/check_sbom.py [--cargo-lock Cargo.lock] FILE...
"""

from __future__ import annotations

import json
import re
import sys
import tomllib
from pathlib import Path
from typing import Any


def components(doc: dict[str, Any]) -> list[tuple[str, str]]:
    """(name, version) pairs of a CycloneDX or SPDX document; raises ValueError for anything else."""
    if doc.get("bomFormat") == "CycloneDX":
        if not str(doc.get("specVersion", "")).startswith("1."):
            raise ValueError(f"unsupported CycloneDX specVersion {doc.get('specVersion')!r}")
        out: list[tuple[str, str]] = []
        stack = list(doc.get("components") or [])
        if isinstance((doc.get("metadata") or {}).get("component"), dict):
            stack.append(doc["metadata"]["component"])
        while stack:
            c = stack.pop()
            out.append((str(c.get("name", "")), str(c.get("version", ""))))
            stack.extend(c.get("components") or [])
        return out
    if str(doc.get("spdxVersion", "")).startswith("SPDX-"):
        return [(str(p.get("name", "")), str(p.get("versionInfo", ""))) for p in doc.get("packages") or []]
    raise ValueError("neither CycloneDX (bomFormat) nor SPDX (spdxVersion)")


def lock_packages(lock: Path) -> set[tuple[str, str]]:
    data = tomllib.loads(lock.read_text(encoding="utf-8"))
    return {
        (p["name"], p["version"])
        for p in data.get("package", [])
        if str(p.get("source", "")).startswith("registry+")
    }


def main(argv: list[str]) -> int:
    lock: Path | None = None
    files: list[Path] = []
    it = iter(argv)
    for a in it:
        if a == "--cargo-lock":
            lock = Path(next(it))
        else:
            files.append(Path(a))
    if not files:
        print(__doc__, file=sys.stderr)
        return 2
    errors: list[str] = []
    rust: set[tuple[str, str]] = set()
    for f in files:
        try:
            comps = components(json.loads(f.read_text(encoding="utf-8")))
        except (ValueError, json.JSONDecodeError) as exc:
            errors.append(f"{f}: {exc}")
            continue
        if not comps:
            errors.append(f"{f}: no components")
        if re.match(r"rust-.*\.cdx\.json$", f.name):
            rust |= set(comps)
        print(f"{f}: {len(comps)} components")
    if lock is not None:
        missing = sorted(lock_packages(lock) - rust)
        if not any(re.match(r"rust-.*\.cdx\.json$", f.name) for f in files):
            errors.append("--cargo-lock given but no rust-*.cdx.json SBOM")
        elif missing:
            shown = ", ".join(f"{n}@{v}" for n, v in missing[:20])
            errors.append(f"{len(missing)} Cargo.lock crates missing from the Rust SBOMs: {shown}")
    for e in errors:
        print("ERROR", e)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
