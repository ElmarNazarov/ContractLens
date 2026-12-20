"""Throughput of the generated Python package on the 1 KiB records (CL-NFR-11).

Usage: python3 wrapper_bench.py PACKAGE_DIR RECORDS.jsonl OUT.json [--smoke]

One thread, one `forward` call per record. Writes the milliseconds of every call and the records
per second of every batch; `contractlens-perf report` does the statistics.
"""

from __future__ import annotations

import importlib
import json
import sys
import time
from decimal import Decimal
from pathlib import Path


def main(argv: list[str]) -> int:
    package_dir, records_file, out_file = (Path(a) for a in argv[:3])
    warmup, batches, size = (5, 3, 10) if "--smoke" in argv[3:] else (500, 50, 200)
    records = [json.loads(line, parse_float=Decimal) for line in records_file.read_text(encoding="utf-8").splitlines()]
    sys.path.insert(0, str(package_dir))
    (module,) = [p.parent.name for p in package_dir.glob("*/runtime.wasm")]
    forward = importlib.import_module(module).forward
    for i in range(warmup):
        forward(records[i % len(records)])
    calls: list[float] = []
    rates: list[float] = []
    for b in range(batches):
        start = last = time.perf_counter()
        for i in range(size):
            forward(records[(b * size + i) % len(records)])
            now = time.perf_counter()
            calls.append((now - last) * 1000)
            last = now
        rates.append(size / (last - start))
    out_file.write_text(json.dumps({"threads": 1, "batchRecords": size, "recordsPerSecond": rates, "callMs": calls}), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
