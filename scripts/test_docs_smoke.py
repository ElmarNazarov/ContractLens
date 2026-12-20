"""Tests for scripts/docs_smoke.py (link and anchor check, smoke block extraction)."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docs_smoke  # noqa: E402


def test_links_and_anchors(tmp_path: Path) -> None:
    (tmp_path / "docs").mkdir()
    (tmp_path / "docs" / "guide.md").write_text("# Install\n\n## Verify a release\n\n## Verify a release\n", encoding="utf-8")
    (tmp_path / "README.md").write_text(
        "[ok](docs/guide.md) [anchor](docs/guide.md#verify-a-release) [dup](docs/guide.md#verify-a-release-1)\n"
        "[web](https://example.invalid/x) [self](#top)\n# Top\n"
        "```\n[not a link](missing.md)\n```\n`[code](missing.md)`\n",
        encoding="utf-8",
    )
    assert docs_smoke.link_errors(tmp_path) == []
    (tmp_path / "README.md").write_text("[gone](docs/nope.md) [bad](docs/guide.md#nowhere)\n", encoding="utf-8")
    errors = docs_smoke.link_errors(tmp_path)
    assert any("broken link docs/nope.md" in e for e in errors)
    assert any("missing anchor #nowhere" in e for e in errors)


def test_slug_matches_github() -> None:
    assert docs_smoke.slug("Upgrade from 0.1 to 0.2 (`contractlens`)") == "upgrade-from-01-to-02-contractlens"


def test_smoke_blocks_are_extracted(tmp_path: Path) -> None:
    md = tmp_path / "x.md"
    md.write_text("text\n<!-- smoke -->\n\n```sh\necho one\necho two\n```\n```sh\nnot smoke\n```\n", encoding="utf-8")
    assert docs_smoke.smoke_blocks(md) == [(4, "echo one\necho two")]
    md.write_text("<!-- smoke -->\nplain text\n", encoding="utf-8")
    with pytest.raises(SystemExit):
        docs_smoke.smoke_blocks(md)
