"""Tests for the release tools check_versions.py and archive.py (CL-FR-39)."""

from __future__ import annotations

import sys
import tarfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import archive  # noqa: E402
import check_versions  # noqa: E402


def test_repository_versions_agree() -> None:
    found = check_versions.versions(check_versions.ROOT)
    assert len(found) == 13
    assert check_versions.problems(found, None) == []


def test_tag_and_component_mismatch_are_reported() -> None:
    found = check_versions.versions(check_versions.ROOT)
    assert len(check_versions.problems(found, "v99.0.0")) == len(found)
    found["web/package.json"] = "99.0.0"
    assert [p.split(":")[0] for p in check_versions.problems(found, None)] == ["web/package.json"]
    del found["Chart.yaml version"]
    assert "Chart.yaml version: not found" in check_versions.problems(found, None)


def test_a_release_candidate_carries_the_version_it_is_a_candidate_for() -> None:
    found = check_versions.versions(check_versions.ROOT)
    version = found["Cargo.toml"]
    assert check_versions.problems(found, f"v{version}-rc.1") == []
    for tag in (f"v{version}-rc.0", f"v{version}-rc", f"v{version}-beta.1", "v99.0.0-rc.1"):
        assert len(check_versions.problems(found, tag)) == len(found), tag


def test_archive_is_reproducible(tmp_path: Path) -> None:
    for run in ("a", "b"):
        stage = tmp_path / run / "contractlens-v0"
        (stage / "docs").mkdir(parents=True)
        for name in ("contractlens", "docs/x", "LICENSE") if run == "a" else ("LICENSE", "docs/x", "contractlens"):
            (stage / name).write_bytes(name.encode())
        archive.pack(stage, tmp_path / f"{run}.tar.gz", 1_700_000_000)
    assert (tmp_path / "a.tar.gz").read_bytes() == (tmp_path / "b.tar.gz").read_bytes()
    with tarfile.open(tmp_path / "a.tar.gz") as tar:
        modes = {m.name: m.mode for m in tar.getmembers()}
        assert modes["contractlens-v0/contractlens"] == 0o755
        assert modes["contractlens-v0/LICENSE"] == 0o644
        assert {m.mtime for m in tar.getmembers()} == {1_700_000_000}
