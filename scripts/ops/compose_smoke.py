"""One verification job through a running Compose team stack (spec §17.4 "Compose smoke").

Usage: python scripts/ops/compose_smoke.py --url http://127.0.0.1:8080 --token TOKEN

Waits for /health, creates a project with two JSON Schemas and a lossy mapping, approves it, runs a
verification job and expects the validated `collision:status` counterexample (verdict rejected). The
synthetic project allows self-approval because the smoke has a single token. Uses only the standard library; the token comes from deploy/compose/init.sh and is never printed.
"""

from __future__ import annotations

import argparse
import json
import sys
import time
import urllib.error
import urllib.request
import uuid
from typing import Any

ORDER = {"title": "Order", "type": "object", "required": ["id", "status"],
         "properties": {"id": {"type": "string", "maxLength": 20}, "status": {"type": "string", "enum": ["new", "paid", "void"]}}}
INVOICE = {"title": "Invoice", "type": "object", "required": ["ref", "state"],
           "properties": {"ref": {"type": "string", "maxLength": 20}, "state": {"type": "string", "enum": ["open", "done"]}}}
MAPPING = """apiVersion: contractlens.io/v1
name: order-invoice
source: erp#Order
target: acc#Invoice
mode: preserve_selected
preserve: [id, status]
mapping:
  ref: {op: field, path: id}
  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}
"""


class Api:
    def __init__(self, url: str, token: str) -> None:
        self.url, self.token = url.rstrip("/"), token

    def call(self, method: str, path: str, body: Any = None, idem: bool = False) -> Any:
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(self.url + path, data=data, method=method)
        req.add_header("Authorization", f"Bearer {self.token}")
        req.add_header("Accept", "application/json")
        if data is not None:
            req.add_header("Content-Type", "application/json")
        if idem:
            req.add_header("Idempotency-Key", str(uuid.uuid4()))
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:  # noqa: S310 - local stack URL from the caller
                return json.loads(resp.read() or b"null")
        except urllib.error.HTTPError as e:
            raise SystemExit(f"{method} {path}: HTTP {e.code} {e.read()[:500]!r}") from None


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", default="http://127.0.0.1:8080")
    ap.add_argument("--token", required=True)
    ap.add_argument("--timeout", type=float, default=300)
    a = ap.parse_args(argv)
    api = Api(a.url, a.token)
    deadline = time.monotonic() + a.timeout
    while True:
        try:
            with urllib.request.urlopen(a.url.rstrip("/") + "/health", timeout=5) as r:  # noqa: S310
                if json.loads(r.read()).get("status") == "ok":
                    break
        except (urllib.error.URLError, OSError, ValueError):
            pass
        if time.monotonic() > deadline:
            print("FAIL api never became healthy")
            return 1
        time.sleep(2)
    print("ok   health")
    p = api.call("POST", "/v1/projects", {"name": "compose-smoke", "allowSelfApproval": True}, idem=True)
    api.call("POST", f"/v1/projects/{p['id']}/schemas", {"name": "erp", "text": json.dumps(ORDER), "format": "jsonschema"})
    api.call("POST", f"/v1/projects/{p['id']}/schemas", {"name": "acc", "text": json.dumps(INVOICE), "format": "jsonschema"})
    m = api.call("POST", f"/v1/projects/{p['id']}/mappings", {"text": MAPPING})
    v = api.call("POST", f"/v1/mappings/{m['mapping']['id']}/approve", {"revisionId": m["revision"]["id"]})
    job = api.call("POST", f"/v1/mapping-versions/{v['id']}/verification-jobs", {"samples": 50}, idem=True)
    print(f"ok   verification job submitted ({job['state']})")
    while job["state"] not in {"succeeded", "failed", "cancelled"}:
        if time.monotonic() > deadline:
            print(f"FAIL job still {job['state']} after {a.timeout}s (is the worker running?)")
            return 1
        time.sleep(1)
        job = api.call("GET", f"/v1/verification-jobs/{job['id']}")
    result = job.get("result") or {}
    obligations = (result.get("report") or {}).get("results") or []
    cex = [o for o in obligations if o.get("status") == "COUNTEREXAMPLE"]
    ok = (job["state"] == "succeeded" and result.get("verdict") == "rejected"
          and [o.get("id") for o in cex] == ["collision:status"] and all((o.get("witness") or {}).get("validated") for o in cex))
    print(("ok   " if ok else "FAIL ") + f"job {job['state']}, verdict {result.get('verdict')}, counterexamples {[o.get('id') for o in cex]}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
