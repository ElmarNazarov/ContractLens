"""Documentation smoke checks (spec §17.4 "docs command smoke", §18 "README walkthrough runs"; CL-NFR-22).

  python scripts/docs_smoke.py links            relative links and #anchors in every tracked *.md resolve
  python scripts/docs_smoke.py blocks [--bin-dir DIR]
                                                run every fenced block preceded by `<!-- smoke -->` in the
                                                README, CONTRIBUTING and docs/guides, in a scratch copy of
                                                the repository, with DIR first on PATH; each must exit 0

Offline: no URL is fetched (http/https links are not checked). Used by scripts/docs-smoke.sh.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SKIP_DIRS = {"internal", ".git", "target", "node_modules", ".next", ".venv", "dist", ".claude"}
LINK = re.compile(r"(?<!!)\[[^\]]*\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
FENCE = re.compile(r"^(```|~~~)")
SMOKE_FILES = ["README.md", "CONTRIBUTING.md", "docs/guides/*.md"]


def markdown_files(root: Path) -> list[Path]:
    out = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        out += [Path(dirpath) / f for f in filenames if f.endswith(".md")]
    return sorted(out)


def slug(heading: str) -> str:
    """GitHub-style anchor for a heading."""
    s = re.sub(r"[`*_~]|<[^>]+>", "", heading.strip().lower())
    s = re.sub(r"[^\w\- ]", "", s)
    return s.replace(" ", "-")


def anchors(path: Path) -> set[str]:
    out: set[str] = set()
    seen: dict[str, int] = {}
    in_fence = False
    for line in path.read_text(encoding="utf-8").splitlines():
        if FENCE.match(line.strip()):
            in_fence = not in_fence
        if in_fence:
            continue
        m = re.match(r"^#{1,6}\s+(.*?)\s*#*\s*$", line)
        if m:
            base = slug(m.group(1))
            n = seen.get(base, 0)
            seen[base] = n + 1
            out.add(base if n == 0 else f"{base}-{n}")
        out |= set(re.findall(r'<a\s+(?:name|id)="([^"]+)"', line))
    return out


def link_errors(root: Path) -> list[str]:
    errors: list[str] = []
    cache: dict[Path, set[str]] = {}
    for md in markdown_files(root):
        in_fence = False
        for no, line in enumerate(md.read_text(encoding="utf-8").splitlines(), 1):
            if FENCE.match(line.strip()):
                in_fence = not in_fence
            if in_fence:
                continue
            for target in LINK.findall(re.sub(r"`[^`]*`", "", line)):
                if re.match(r"^[a-z][a-z0-9+.-]*:", target, re.I):
                    continue  # http(s), mailto: offline check skips them
                path_part, _, frag = target.partition("#")
                dest = md if not path_part else (md.parent / path_part).resolve()
                where = f"{md.relative_to(root).as_posix()}:{no}"
                if not dest.exists():
                    errors.append(f"{where}: broken link {target}")
                    continue
                if frag and dest.is_file() and dest.suffix == ".md":
                    if dest not in cache:
                        cache[dest] = anchors(dest)
                    if frag.lower() not in cache[dest]:
                        errors.append(f"{where}: missing anchor #{frag} in {dest.relative_to(root).as_posix()}")
    return errors


def smoke_blocks(path: Path) -> list[tuple[int, str]]:
    lines = path.read_text(encoding="utf-8").splitlines()
    out = []
    i = 0
    while i < len(lines):
        if lines[i].strip() == "<!-- smoke -->":
            j = i + 1
            while j < len(lines) and not lines[j].strip():
                j += 1
            if j >= len(lines) or not FENCE.match(lines[j].strip()):
                raise SystemExit(f"{path}:{i + 1}: <!-- smoke --> must be followed by a fenced code block")
            fence = lines[j].strip()[:3]
            k = j + 1
            body = []
            while k < len(lines) and not lines[k].strip().startswith(fence):
                body.append(lines[k])
                k += 1
            out.append((j + 1, "\n".join(body)))
            i = k
        i += 1
    return out


def run_blocks(root: Path, bin_dir: str | None) -> int:
    files: list[Path] = []
    for pat in SMOKE_FILES:
        files += sorted(root.glob(pat))
    blocks = [(f, no, body) for f in files for no, body in smoke_blocks(f)]
    if not blocks:
        print("no <!-- smoke --> blocks found")
        return 1
    failed = 0
    env = dict(os.environ)
    if bin_dir:
        env["PATH"] = str(Path(bin_dir).resolve()) + os.pathsep + env.get("PATH", "")
    bash = shutil.which("bash") or "bash"
    for f, no, body in blocks:
        where = f"{f.relative_to(root).as_posix()}:{no}"
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp) / "repo"
            shutil.copytree(root, work, ignore=shutil.ignore_patterns(*SKIP_DIRS))
            proc = subprocess.run([bash, "-euo", "pipefail", "-c", body], cwd=work, env=env, capture_output=True, text=True, check=False)
        if proc.returncode == 0:
            print(f"ok   {where}")
        else:
            failed += 1
            print(f"FAIL {where} (exit {proc.returncode})")
            for line in (proc.stdout + proc.stderr).splitlines()[-30:]:
                print(f"     {line}")
    print(f"{len(blocks) - failed}/{len(blocks)} documentation blocks passed")
    return 1 if failed else 0


def main(argv: list[str]) -> int:
    if not argv or argv[0] not in {"links", "blocks"}:
        print(__doc__, file=sys.stderr)
        return 2
    if argv[0] == "links":
        errors = link_errors(ROOT)
        for e in errors:
            print("ERROR", e)
        print(f"{len(markdown_files(ROOT))} markdown files, {len(errors)} broken links")
        return 1 if errors else 0
    bin_dir = argv[argv.index("--bin-dir") + 1] if "--bin-dir" in argv else None
    return run_blocks(ROOT, bin_dir)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
