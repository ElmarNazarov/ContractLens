#!/usr/bin/env python3
"""CL-T-30: cross-surface conformance. CLI, REST, the Python SDK, the TypeScript SDK and MCP must
give the same results for the same contract, and the same policy and auth answers.

On examples/status-collision (the lossy mapping, then its explicit-loss repair) every surface
verifies the mapping; the script compares the verdict, the obligation -> status map and the IR
digest (never timings or empirical samples), checks that every solver witness shown is
interpreter-validated, and that compiling the rejected mapping is refused everywhere (CLI exit 2,
HTTP 409 APPROVAL_REQUIRED, cl.ApprovalRequired, TS code APPROVAL_REQUIRED, MCP tool error). A
team-mode pass with two tokens checks that Bob gets NOT_FOUND on Alice's objects through REST,
both SDKs and MCP (the CLI is offline and has no accounts).

    python scripts/conformance.py --cli target/release/contractlens --server target/release/contractlens-server

Needs: httpx, PyYAML, the Python SDK and MCP package importable (pip install -e sdk/python -e integrations/mcp),
node >= 20 with sdk/typescript built (npm ci && npm run build; skipped with --no-node), a solver.
Exit 0 when every surface agrees, 1 on a mismatch, 2 when the setup is incomplete.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "examples/status-collision"
MAPPINGS = ["mappings/order-to-invoice.yaml", "mappings/order-to-invoice.explicit-loss.yaml"]
SAMPLES = 200
FAILURES: list[str] = []


def check(ok: bool, what: str) -> None:
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        FAILURES.append(what)


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


@contextmanager
def server(exe: str, tokens: dict[str, str] | None = None) -> Any:
    import httpx

    data = tempfile.mkdtemp(prefix="cl-conf-")
    port = free_port()
    if tokens:
        lines = [f"mode: team\nbind: 127.0.0.1:{port}\ndataDir: {data}/data\nauth:\n  tokens:"]
        for who, tok in tokens.items():
            hashed = subprocess.check_output([exe, "hash-token", tok], text=True).strip()
            lines.append(f"    - {{sha256: {hashed}, principal: {who}}}")
        cfg = Path(data) / "server.yaml"
        cfg.write_text("\n".join(lines) + "\n", encoding="utf-8")
        cmd = [exe, "--config", str(cfg)]
    else:
        cmd = [exe, "--bind", f"127.0.0.1:{port}", "--data", data]
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    url = f"http://127.0.0.1:{port}"
    try:
        for _ in range(200):
            try:
                if httpx.get(url + "/health").status_code == 200:
                    break
            except httpx.HTTPError:
                time.sleep(0.1)
        else:
            raise SystemExit("server did not start")
        yield url
    finally:
        proc.terminate()
        proc.wait(10)
        shutil.rmtree(data, ignore_errors=True)


def project_files() -> tuple[list[dict[str, str]], dict[str, str]]:
    import yaml

    proj = yaml.safe_load((EXAMPLE / "contractlens.yaml").read_text(encoding="utf-8"))
    schemas = [
        {"name": name, "fileName": Path(s["file"]).name, "text": (EXAMPLE / s["file"]).read_text(encoding="utf-8")}
        for name, s in proj["schemas"].items()
    ]
    return schemas, {m: (EXAMPLE / m).read_text(encoding="utf-8") for m in MAPPINGS}


def outcome(verdict: Any, obligations: list[dict[str, Any]], witnesses: list[dict[str, Any]], digest: Any) -> dict[str, Any]:
    return {
        "verdict": verdict,
        "statuses": {o["id"]: o["status"] for o in obligations},
        "solverWitnessesValidated": all(w["witness"]["validated"] is True for w in witnesses if w["source"] == "solver"),
        "solverWitnesses": sorted(w["obligation"] for w in witnesses if w["source"] == "solver"),
        "irDigest": digest,
    }


# -- surfaces


def cli_surface(cli: str) -> tuple[dict[str, dict[str, Any]], int]:
    work = Path(tempfile.mkdtemp(prefix="cl-conf-cli-"))
    shutil.copytree(EXAMPLE, work, dirs_exist_ok=True)
    shutil.rmtree(work / ".contractlens", ignore_errors=True)
    out: dict[str, dict[str, Any]] = {}
    for m in MAPPINGS:
        r = subprocess.run([cli, "--json", "verify", m, "--samples", str(SAMPLES)], cwd=work, capture_output=True, text=True)
        doc = json.loads(r.stdout)
        rep = doc["report"]
        ws = json.loads(subprocess.run([cli, "--json", "counterexample", doc["resultId"]], cwd=work, capture_output=True, text=True).stdout)
        witnesses = [{"obligation": w["obligation"], "source": w["source"], "witness": w["witness"]} for w in ws["items"]]
        out[m] = outcome(rep["verdict"], rep["results"], witnesses, rep["irDigests"][0])
        out[m]["exit"] = r.returncode
    code = subprocess.run([cli, "compile", MAPPINGS[0], "--out", str(work / "out")], cwd=work, capture_output=True, text=True).returncode
    shutil.rmtree(work, ignore_errors=True)
    return out, code


def seed(url: str, token: str | None = None, reviewer: tuple[str, str] | None = None) -> dict[str, Any]:
    """A project with the example's schemas and both mappings approved (REST). In team mode the
    author cannot approve (separation of duties): ``reviewer`` (principal, token) is made a
    Reviewer and approves."""
    import httpx

    def client(tok: str | None) -> httpx.Client:
        return httpx.Client(base_url=url, headers={"authorization": f"Bearer {tok}"} if tok else {}, timeout=60)

    schemas, mappings = project_files()
    c = client(token)
    pid = c.post("/v1/projects", json={"name": "conformance"}).json()["id"]
    approver = c
    if reviewer:
        c.post(f"/v1/projects/{pid}/members", json={"principal": reviewer[0], "role": "Reviewer"}).raise_for_status()
        approver = client(reviewer[1])
    for s in schemas:
        c.post(f"/v1/projects/{pid}/schemas", json=s).raise_for_status()
    versions = {}
    for m, text in mappings.items():
        r = c.post(f"/v1/projects/{pid}/mappings", json={"text": text}).json()
        v = approver.post(f"/v1/mappings/{r['mapping']['id']}/approve", json={"revisionId": r["revision"]["id"]})
        v.raise_for_status()
        versions[m] = v.json()
    return {"project": pid, "versions": versions}


def rest_surface(url: str) -> tuple[dict[str, dict[str, Any]], tuple[int, str]]:
    import httpx

    s = seed(url)
    c = httpx.Client(base_url=url, timeout=60)
    out = {}
    for m, v in s["versions"].items():
        j = c.post(f"/v1/mapping-versions/{v['id']}/verification-jobs", json={"samples": SAMPLES}).json()
        for _ in range(1200):
            j = c.get(f"/v1/verification-jobs/{j['id']}").json()
            if j["state"] in ("succeeded", "failed", "cancelled"):
                break
            time.sleep(0.1)
        ob = c.get(f"/v1/verification-jobs/{j['id']}/obligations").json()
        ws = c.get(f"/v1/verification-jobs/{j['id']}/witnesses").json()["items"]
        out[m] = outcome(ob["verdict"], ob["obligations"] or [], ws, v["irDigest"])
    r = c.post(f"/v1/mapping-versions/{s['versions'][MAPPINGS[0]]['id']}/compile", json={"targets": ["wasm"]})
    return out, (r.status_code, r.json().get("code", ""))


def python_surface(url: str) -> tuple[dict[str, dict[str, Any]], str]:
    import contractlens as cl

    s = seed(url)
    out = {}
    with cl.Client(url) as c:
        for m, v in s["versions"].items():
            r = c.wait(c.verify(v["id"], samples=SAMPLES)["id"])
            obs = [{"id": o.id, "status": o.status} for o in r.obligations]
            out[m] = outcome(r.verdict, obs, c.witnesses(r.id), r.ir_digests[0] if r.ir_digests else None)
        try:
            c.compile(s["versions"][MAPPINGS[0]]["id"])
            refusal = "accepted"
        except cl.ApprovalRequired as e:
            refusal = e.code
        except cl.ContractLensError as e:
            refusal = f"other:{e.code}"
    return out, refusal


TS = r"""
import { Client, ContractLensError } from "%(dist)s";
const c = new Client({ baseUrl: process.env.CL_URL, token: process.env.CL_TOKEN || undefined });
const mode = process.env.CL_MODE;
const out = {};
if (mode === "verify") {
  const versions = JSON.parse(process.env.CL_VERSIONS);
  for (const [m, v] of Object.entries(versions)) {
    const j = await c.wait((await c.verify(v, { samples: Number(process.env.CL_SAMPLES) })).id);
    const ws = (await c.witnesses(j.id)).items;
    out[m] = { verdict: j.result?.verdict ?? null, obligations: (j.result?.report?.results ?? []).map((o) => ({ id: o.id, status: o.status })),
               witnesses: ws, irDigest: j.result?.report?.irDigests?.[0] ?? null };
  }
  try { await c.compile(process.env.CL_REJECTED); out.refusal = "accepted"; }
  catch (e) { out.refusal = e instanceof ContractLensError ? e.code : String(e); }
} else {
  try { await c.project(process.env.CL_PROJECT); out.code = "visible"; }
  catch (e) { out.code = e instanceof ContractLensError ? e.code : String(e); }
}
console.log(JSON.stringify(out));
"""


def node(env: dict[str, str]) -> dict[str, Any]:
    dist = (ROOT / "sdk/typescript/dist/index.js").as_uri()
    script = Path(tempfile.mkdtemp(prefix="cl-conf-ts-")) / "run.mjs"
    script.write_text(TS % {"dist": dist}, encoding="utf-8")
    r = subprocess.run(["node", str(script)], env=os.environ | env, capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        raise RuntimeError(r.stderr[-2000:])
    return dict(json.loads(r.stdout.strip().splitlines()[-1]))


def ts_surface(url: str) -> tuple[dict[str, dict[str, Any]], str]:
    s = seed(url)
    versions = {m: v["id"] for m, v in s["versions"].items()}
    r = node(
        {
            "CL_URL": url,
            "CL_MODE": "verify",
            "CL_VERSIONS": json.dumps(versions),
            "CL_SAMPLES": str(SAMPLES),
            "CL_REJECTED": versions[MAPPINGS[0]],
        }
    )
    out = {m: outcome(r[m]["verdict"], r[m]["obligations"], r[m]["witnesses"], r[m]["irDigest"]) for m in MAPPINGS}
    return out, str(r["refusal"])


def mcp_surface(url: str) -> tuple[dict[str, dict[str, Any]], str]:
    from mcp import Client

    from contractlens_mcp.server import Api, build

    s = seed(url)

    async def run() -> tuple[dict[str, dict[str, Any]], str]:
        out = {}
        async with Client(build(Api(url))) as client:

            async def call(name: str, args: dict[str, Any]) -> Any:
                r = await client.call_tool(name, args)
                return {"error": r.content[0].text} if r.is_error else r.structured_content

            for m, v in s["versions"].items():
                h = await call("verify_mapping", {"mapping_version_id": v["id"], "samples": SAMPLES})
                for _ in range(1200):
                    j = await call("get_job", {"job_id": h["jobId"]})
                    if j["state"] in ("succeeded", "failed", "cancelled"):
                        break
                    await asyncio.sleep(0.1)
                scope = await call("get_proof_scope", {"job_id": h["jobId"]})
                cx = await call("get_counterexamples", {"job_id": h["jobId"]})
                out[m] = outcome(j["verdict"], scope["obligations"], cx["items"], (scope["irDigests"] or [None])[0])
            refused = await call("compile_adapter", {"mapping_version_id": s["versions"][MAPPINGS[0]]["id"]})
        return out, str(refused.get("error", "accepted"))

    return asyncio.run(run())


def team(exe: str, use_node: bool) -> None:
    import httpx

    import contractlens as cl

    tokens = {"alice": "conf-alice-0001", "bob": "conf-bob-0002", "carol": "conf-carol-0003"}
    with server(exe, tokens) as url:
        s = seed(url, tokens["alice"], ("carol", tokens["carol"]))
        pid, vid = s["project"], s["versions"][MAPPINGS[1]]["id"]
        bob = httpx.Client(base_url=url, headers={"authorization": f"Bearer {tokens['bob']}"})
        r = bob.get(f"/v1/projects/{pid}")
        check(
            r.status_code == 404 and r.json().get("code") == "NOT_FOUND",
            f"team REST: bob gets NOT_FOUND on alice's project ({r.status_code})",
        )
        with cl.Client(url, tokens["bob"]) as c:
            try:
                c.project(pid)
                check(False, "team Python SDK: bob can read alice's project")
            except cl.NotFound:
                check(True, "team Python SDK: bob gets NotFound")
        if use_node:
            r2 = node({"CL_URL": url, "CL_TOKEN": tokens["bob"], "CL_MODE": "scope", "CL_PROJECT": pid})
            check(r2["code"] == "NOT_FOUND", f"team TS SDK: bob gets NOT_FOUND ({r2['code']})")
        from mcp import Client

        from contractlens_mcp.server import Api, build

        async def run() -> list[str]:
            async with Client(build(Api(url, tokens["bob"]))) as client:
                errs = []
                for name, args in [("generate_obligations", {"mapping_version_id": vid}), ("list_project_contents", {"project_id": pid})]:
                    res = await client.call_tool(name, args)
                    errs.append(res.content[0].text if res.is_error else "visible")
                return errs

        errs = asyncio.run(run())
        check(all("NOT_FOUND" in e for e in errs), f"team MCP: bob gets NOT_FOUND ({errs})")


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--cli", default=shutil.which("contractlens"))
    p.add_argument("--server", default=os.environ.get("CONTRACTLENS_SERVER_BIN") or shutil.which("contractlens-server"))
    p.add_argument("--no-node", action="store_true", help="skip the TypeScript SDK (reported as skipped)")
    p.add_argument("--report", help="write the per-surface results as JSON")
    a = p.parse_args()
    if not a.cli or not a.server:
        print("need --cli and --server (or contractlens and contractlens-server on PATH)", file=sys.stderr)
        return 2
    use_node = not a.no_node
    if use_node and not (shutil.which("node") and (ROOT / "sdk/typescript/dist/index.js").exists()):
        print("node or sdk/typescript/dist missing (npm ci && npm run build in sdk/typescript, or --no-node)", file=sys.stderr)
        return 2
    os.environ.setdefault("CONTRACTLENS_SOLVER", "z3")

    results: dict[str, dict[str, dict[str, Any]]] = {}
    refusals: dict[str, Any] = {}
    results["cli"], refusals["cli"] = cli_surface(a.cli)
    with server(a.server) as url:
        results["rest"], refusals["rest"] = rest_surface(url)
        results["python"], refusals["python"] = python_surface(url)
        if use_node:
            results["typescript"], refusals["typescript"] = ts_surface(url)
        results["mcp"], refusals["mcp"] = mcp_surface(url)

    ref = results["cli"]
    for m in MAPPINGS:
        print(f"\n{m}: verdict {ref[m]['verdict']}, {len(ref[m]['statuses'])} obligations")
        for surface, r in results.items():
            got = r[m]
            check(got["verdict"] == ref[m]["verdict"], f"{surface}: verdict {got['verdict']}")
            diff = {k: (ref[m]["statuses"].get(k), got["statuses"].get(k)) for k in set(ref[m]["statuses"]) | set(got["statuses"])}
            diff = {k: v for k, v in diff.items() if v[0] != v[1]}
            check(not diff, f"{surface}: obligation statuses" + (f" differ {diff}" if diff else ""))
            check(got["irDigest"] == ref[m]["irDigest"], f"{surface}: IR digest {got['irDigest']}")
            check(got["solverWitnessesValidated"], f"{surface}: every solver witness is interpreter-validated")
            check(got["solverWitnesses"] == ref[m]["solverWitnesses"], f"{surface}: solver witnesses for {got['solverWitnesses']}")
    lossy = MAPPINGS[0]
    check(ref[lossy]["verdict"] == "rejected" and ref[lossy]["exit"] == 3, "cli: the lossy mapping is rejected with exit 3")
    check(ref[MAPPINGS[1]]["verdict"] == "verified" and ref[MAPPINGS[1]]["exit"] == 0, "cli: the repair verifies with exit 0")
    print("\ncompile refusal of the rejected mapping")
    check(refusals["cli"] == 2, f"cli: exit {refusals['cli']}")
    check(refusals["rest"] == (409, "APPROVAL_REQUIRED"), f"rest: {refusals['rest']}")
    check(refusals["python"] == "APPROVAL_REQUIRED", f"python: {refusals['python']}")
    if use_node:
        check(refusals["typescript"] == "APPROVAL_REQUIRED", f"typescript: {refusals['typescript']}")
    else:
        print("skip typescript (--no-node)")
    check("APPROVAL_REQUIRED" in refusals["mcp"], f"mcp: {refusals['mcp'][:120]}")
    print("\nteam mode")
    team(a.server, use_node)
    if a.report:
        Path(a.report).write_text(
            json.dumps({"results": results, "refusals": {k: str(v) for k, v in refusals.items()}}, indent=2), encoding="utf-8"
        )
    print("\nCONFORMANCE " + ("PASSED" if not FAILURES else f"FAILED ({len(FAILURES)})"))
    return 0 if not FAILURES else 1


if __name__ == "__main__":
    sys.exit(main())
