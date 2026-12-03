"""Adaptation demo (offline): OData source -> verified adapter -> sandbox target API.

1. start the local fixture gateway (127.0.0.1, local files only);
2. read the source entity set over HTTP and drop OData annotations;
3. run each record through the generated, verified adapter (``contractlens compile
   mappings/invoice.yaml --target python --out out``); records outside the proved domain are
   rejected by the adapter's domain guard and never sent;
4. build each target request with the pure request builder and POST it to the sandbox, which
   checks the payload against the target schema.

Exit 0 when every record the adapter accepted was also accepted by the sandbox; exit 1 if the
sandbox rejected a mapped payload (the adapter produced something the target refuses).

    python gateway/demo.py --adapter out/python
"""

from __future__ import annotations

import argparse
import importlib
import json
import sys
import urllib.error
import urllib.request
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import gateway  # noqa: E402
from request_builder import build_request, source_records  # noqa: E402


def _adapter(adapter_dir: Path):
    pkgs = [p for p in adapter_dir.iterdir() if p.is_dir() and p.name.startswith("contractlens_")]
    if len(pkgs) != 1:
        raise SystemExit(f"expected one generated adapter package in {adapter_dir}, found {[p.name for p in pkgs]}")
    sys.path.insert(0, str(adapter_dir))
    return importlib.import_module(pkgs[0].name)


def main() -> int:
    ap = argparse.ArgumentParser(description="OData -> portal adaptation demo")
    ap.add_argument("--adapter", type=Path, default=Path("out/python"), help="generated python adapter directory")
    args = ap.parse_args()
    adapter = _adapter(args.adapter)
    gw = gateway.start()
    try:
        with urllib.request.urlopen(f"{gw.base_url}/odata/Document_SalesInvoice") as r:
            records = source_records(json.loads(r.read(), parse_float=Decimal))
        accepted = rejected_by_adapter = rejected_by_target = 0
        for rec in records:
            try:
                target = adapter.forward(rec)
            except adapter.ContractLensError as e:
                rejected_by_adapter += 1
                print(f"adapter rejected {rec.get('Ref_Key')}: {e.code} at {e.at or '/'} (not sent)")
                continue
            req = build_request(target)
            http = urllib.request.Request(gw.base_url + req.path, data=req.body, method=req.method, headers=dict(req.headers))
            try:
                with urllib.request.urlopen(http) as r:
                    accepted += 1
                    print(f"sent {target['key']} -> {r.status}")
            except urllib.error.HTTPError as e:
                rejected_by_target += 1
                print(f"TARGET REJECTED {target['key']}: {e.code} {e.read().decode()}")
        print(f"{accepted} accepted, {rejected_by_adapter} rejected by the adapter, {rejected_by_target} rejected by the target")
        return 1 if rejected_by_target else 0
    finally:
        gw.shutdown()
        gw.server_close()


if __name__ == "__main__":
    raise SystemExit(main())
