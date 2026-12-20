"""Pack a staging directory into a reproducible .tar.gz (same input and --mtime give the same bytes on
Linux, macOS and Windows): sorted entries, no owner, fixed times, 0755 for the program files.

Usage: python scripts/release/archive.py STAGE_DIR OUT.tar.gz --mtime EPOCH
"""

from __future__ import annotations

import argparse
import gzip
import sys
import tarfile
from pathlib import Path

PROGRAMS = {"contractlens", "contractlens.exe", "contractlens-server"}


def pack(stage: Path, out: Path, mtime: int) -> None:
    with out.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=mtime) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
            for p in [stage, *sorted(stage.rglob("*"), key=lambda p: p.relative_to(stage).as_posix())]:
                info = tarfile.TarInfo(p.relative_to(stage.parent).as_posix())
                info.mtime = mtime
                if p.is_dir():
                    info.type, info.mode = tarfile.DIRTYPE, 0o755
                    tar.addfile(info)
                else:
                    info.size, info.mode = p.stat().st_size, 0o755 if p.name in PROGRAMS else 0o644
                    with p.open("rb") as f:
                        tar.addfile(info, f)


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("stage", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--mtime", type=int, required=True)
    a = ap.parse_args(argv)
    pack(a.stage.resolve(), a.out, a.mtime)
    print(a.out)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
