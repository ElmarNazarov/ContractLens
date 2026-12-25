"""Kill the worker container of a running Compose team stack in the middle of a job (CL-NFR-16, CL-T-33).

Usage: python scripts/ops/worker_crash.py --url http://127.0.0.1:8080 --token TOKEN -- docker compose -p NAME -f FILE

Submits a verification job that runs long enough to be interrupted, sends SIGKILL to the worker container
while the job is running, starts the worker again and expects the job to be claimed a second time once its
lease has lapsed, and to finish with its normal verdict. The words after `--` are the Compose command of the
stack. DESTRUCTIVE for running jobs: use a throwaway stack.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from typing import Any

from compose_smoke import Api

# Long enough to be interrupted, and below the limit of 100 obligations per proof: all of them are decided.
FIELDS = 90
SAMPLES = 20000
DONE = {"succeeded", "failed", "cancelled"}


def wide(n: int) -> tuple[str, str, str]:
    """Two records of n integers and the mapping that copies them: n independent obligations."""

    def schema(title: str, p: str) -> str:
        props = {f"{p}{i}": {"type": "integer", "minimum": 0, "maximum": 1000000} for i in range(n)}
        return json.dumps({"title": title, "type": "object", "required": list(props), "properties": props})

    lines = ["apiVersion: contractlens.io/v1", "name: wide", "source: src#Wide", "target: tgt#Out", "mode: preserve_selected",
             "preserve: [" + ", ".join(f"f{i}" for i in range(n)) + "]", "mapping:"]
    lines += [f"  g{i}: {{op: field, path: f{i}}}" for i in range(n)]
    return schema("Wide", "f"), schema("Out", "g"), "\n".join(lines) + "\n"


def submit(api: Api) -> str:
    source, target, mapping = wide(FIELDS)
    pid = api.call("POST", "/v1/projects", {"name": "worker-crash", "allowSelfApproval": True}, idem=True)["id"]
    for name, text in (("src", source), ("tgt", target)):
        api.call("POST", f"/v1/projects/{pid}/schemas", {"name": name, "text": text, "format": "jsonschema"})
    m = api.call("POST", f"/v1/projects/{pid}/mappings", {"text": mapping})
    v = api.call("POST", f"/v1/mappings/{m['mapping']['id']}/approve", {"revisionId": m["revision"]["id"]})
    return str(api.call("POST", f"/v1/mapping-versions/{v['id']}/verification-jobs", {"samples": SAMPLES}, idem=True)["id"])


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", default="http://127.0.0.1:8080")
    ap.add_argument("--token", required=True)
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("compose", nargs="+")
    a = ap.parse_args(argv)
    api = Api(a.url, a.token)
    deadline = time.monotonic() + a.timeout

    def compose(*args: str) -> None:
        subprocess.run([*a.compose, *args], check=True)

    def job() -> Any:
        return api.call("GET", f"/v1/verification-jobs/{jid}")

    jid = submit(api)
    while (j := job())["state"] == "queued" and time.monotonic() < deadline:
        time.sleep(0.1)
    compose("kill", "-s", "SIGKILL", "worker")
    j = job()
    if j["state"] != "running":
        print(f"FAIL the job was {j['state']}, not running, when the worker was killed: nothing was interrupted")
        return 1
    print(f"ok   worker killed while the job was running (attempt {j['attempts']})")
    compose("up", "-d", "--no-build", "--wait", "worker")
    while (j := job())["state"] not in DONE:
        if time.monotonic() > deadline:
            print(f"FAIL job still {j['state']} after {a.timeout}s: the killed worker's job was not recovered")
            return 1
        time.sleep(1)
    verdict = (j.get("result") or {}).get("verdict")
    ok = j["state"] == "succeeded" and j["attempts"] == 2 and verdict == "verified"
    print(("ok   " if ok else "FAIL ") + f"job {j['state']} on attempt {j['attempts']}, verdict {verdict}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
