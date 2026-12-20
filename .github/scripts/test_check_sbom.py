"""Tests for .github/scripts/check_sbom.py."""

from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_sbom  # noqa: E402

LOCK = """version = 4
[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "contractlens-core"
version = "0.1.0"
"""


def cdx(*comps: tuple[str, str]) -> str:
    return json.dumps({"bomFormat": "CycloneDX", "specVersion": "1.5", "components": [{"name": n, "version": v} for n, v in comps]})


def test_cyclonedx_and_spdx_parse(tmp_path: Path) -> None:
    (tmp_path / "a.cdx.json").write_text(cdx(("x", "1")), encoding="utf-8")
    (tmp_path / "b.spdx.json").write_text(json.dumps({"spdxVersion": "SPDX-2.3", "packages": [{"name": "y", "versionInfo": "2"}]}), encoding="utf-8")
    assert check_sbom.main([str(tmp_path / "a.cdx.json"), str(tmp_path / "b.spdx.json")]) == 0


def test_empty_or_foreign_documents_fail(tmp_path: Path) -> None:
    (tmp_path / "e.cdx.json").write_text(cdx(), encoding="utf-8")
    (tmp_path / "f.json").write_text("{}", encoding="utf-8")
    (tmp_path / "g.json").write_text("not json", encoding="utf-8")
    for name in ("e.cdx.json", "f.json", "g.json"):
        assert check_sbom.main([str(tmp_path / name)]) == 1


def test_rust_sbom_must_cover_cargo_lock(tmp_path: Path) -> None:
    (tmp_path / "Cargo.lock").write_text(LOCK, encoding="utf-8")
    (tmp_path / "rust-core.cdx.json").write_text(cdx(("serde", "1.0.0")), encoding="utf-8")
    assert check_sbom.main(["--cargo-lock", str(tmp_path / "Cargo.lock"), str(tmp_path / "rust-core.cdx.json")]) == 0
    (tmp_path / "rust-core.cdx.json").write_text(cdx(("serde", "0.9.0")), encoding="utf-8")
    assert check_sbom.main(["--cargo-lock", str(tmp_path / "Cargo.lock"), str(tmp_path / "rust-core.cdx.json")]) == 1


def test_crates_only_tests_use_are_not_required(tmp_path: Path) -> None:
    lock = tmp_path / "Cargo.lock"
    lock.write_text(LOCK, encoding="utf-8")
    sbom = tmp_path / "rust-core.cdx.json"
    sbom.write_text(cdx(("other", "1.0.0")), encoding="utf-8")
    shipped = tmp_path / "shipped.txt"
    shipped.write_text("other v1.0.0\ncontractlens-core v0.1.0 (/src/crates/core)\n", encoding="utf-8")
    args = ["--cargo-lock", str(lock), "--shipped", str(shipped), str(sbom)]
    assert check_sbom.main(args) == 0
    shipped.write_text("other v1.0.0\nserde v1.0.0\n", encoding="utf-8")
    assert check_sbom.main(args) == 1
    shipped.write_text("", encoding="utf-8")
    assert check_sbom.main(args) == 1


def test_nested_cyclonedx_components_count() -> None:
    doc = {"bomFormat": "CycloneDX", "specVersion": "1.6", "metadata": {"component": {"name": "app", "version": "0.1.0"}},
           "components": [{"name": "a", "version": "1", "components": [{"name": "b", "version": "2"}]}]}
    assert sorted(check_sbom.components(doc)) == [("a", "1"), ("app", "0.1.0"), ("b", "2")]
