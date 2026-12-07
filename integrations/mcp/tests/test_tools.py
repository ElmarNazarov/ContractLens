"""MCP tools end to end against a real API: lifecycle, policy refusal, resources, cancellation."""

from __future__ import annotations

import asyncio
from typing import Any

import httpx
import pytest
from mcp import Client

from contractlens_mcp.server import Api, build

ORDER = '{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}'
INVOICE = '{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}'
LOSSY = """apiVersion: contractlens.io/v1
name: order-invoice
source: erp#Order
target: acc#Invoice
mode: preserve_selected
preserve: [id, status]
mapping:
  ref: {op: field, path: id}
  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}
"""


# An unbounded source list proved only within the proof profile's item bound (docs/proof-scope.md).
LIST_SRC = '{"title":"S","type":"object","required":["items"],"properties":{"items":{"type":"array","items":{"type":"integer"}}}}'
LIST_TGT = '{"title":"T","type":"object","required":["v"],"properties":{"v":{"type":"array","maxItems":8,"items":{"type":"integer"}}}}'
NARROWED = """apiVersion: contractlens.io/v1
name: list-copy
source: erp#S
target: acc#T
mode: explicit_loss
lossPolicy: {allow: [items]}
mapping:
  v: {op: field, path: items}
"""


def seed(url: str, mapping: str = LOSSY, src: str = ORDER, tgt: str = INVOICE) -> dict[str, str]:
    c = httpx.Client(base_url=url)
    pid = c.post("/v1/projects", json={"name": "mcp"}).json()["id"]
    c.post(f"/v1/projects/{pid}/schemas", json={"name": "erp", "format": "jsonschema", "text": src}).raise_for_status()
    c.post(f"/v1/projects/{pid}/schemas", json={"name": "acc", "format": "jsonschema", "text": tgt}).raise_for_status()
    m = c.post(f"/v1/projects/{pid}/mappings", json={"text": mapping}).json()
    v = c.post(f"/v1/mappings/{m['mapping']['id']}/approve", json={"revisionId": m["revision"]["id"]}).json()
    return {"project": pid, "mapping": m["mapping"]["id"], "version": v["id"]}


async def call(client: Client, name: str, args: dict[str, Any]) -> Any:
    r = await client.call_tool(name, args)
    if r.is_error:
        return {"error": r.content[0].text}
    return r.structured_content


async def wait(client: Client, job: str) -> dict[str, Any]:
    for _ in range(300):
        j = await call(client, "get_job", {"job_id": job})
        if j["state"] in ("succeeded", "failed", "cancelled"):
            return dict(j)
        await asyncio.sleep(0.1)
    raise AssertionError("job did not finish")


def test_tools_lifecycle(api_url: str) -> None:
    ids = seed(api_url)

    async def run() -> None:
        async with Client(build(Api(api_url))) as client:
            tools = {t.name: t for t in (await client.list_tools()).tools}
            for required in [
                "inspect_schema",
                "suggest_mapping",
                "validate_mapping",
                "generate_obligations",
                "verify_mapping",
                "get_counterexamples",
                "get_proof_scope",
                "compile_adapter",
                "check_drift",
                "compose_contracts",
                "export_contract_bundle",
                "cancel_job",
            ]:
                assert required in tools, required
                assert tools[required].output_schema is not None, required
            assert tools["inspect_schema"].annotations.read_only_hint is True
            assert tools["verify_mapping"].annotations.read_only_hint is False
            # use_model=True reaches an external model provider and writes an audit event.
            assert tools["suggest_mapping"].annotations.read_only_hint is False
            assert tools["suggest_mapping"].annotations.open_world_hint is True

            plan = await call(client, "generate_obligations", {"mapping_version_id": ids["version"]})
            assert "collision:status" in plan["obligations"]
            bad = await call(client, "validate_mapping", {"mapping_id": ids["mapping"], "text": LOSSY.replace("void: done", "")})
            assert bad["ok"] is False
            job = await call(client, "verify_mapping", {"mapping_version_id": ids["version"], "samples": 100})
            j = await wait(client, job["jobId"])
            assert j["verdict"] == "rejected"
            cx = await call(client, "get_counterexamples", {"job_id": job["jobId"]})
            assert any(w["obligation"] == "collision:status" for w in cx["items"])
            scope = await call(client, "get_proof_scope", {"job_id": job["jobId"]})
            assert {o["id"]: o["status"] for o in scope["obligations"]}["collision:status"] == "COUNTEREXAMPLE"

            # Policy: a rejected mapping cannot be compiled or bundled, whatever the agent asks.
            refused = await call(client, "compile_adapter", {"mapping_version_id": ids["version"]})
            assert "APPROVAL_REQUIRED" in refused["error"]
            refused = await call(client, "export_contract_bundle", {"mapping_version_id": ids["version"]})
            assert "APPROVAL_REQUIRED" in refused["error"]
            # Opaque ids only: no paths or URLs.
            bad = await call(client, "get_job", {"job_id": "../../etc/passwd"})
            assert "INVALID_INPUT" in bad["error"]
            sug = await call(
                client, "suggest_mapping", {"mapping_id": ids["mapping"], "source": "erp#Order", "target": "acc#Invoice", "use_model": True}
            )
            assert "POLICY_DENIED" in sug["error"]

            res = await client.read_resource(f"contractlens://project/{ids['project']}/mapping/{ids['version']}/evidence")
            text = res.contents[0].text
            assert "rejected" in text and "COUNTEREXAMPLE" in text
            res = await client.read_resource(f"contractlens://project/{ids['project']}/mapping/{ids['version']}/summary")
            assert "order-invoice" in res.contents[0].text

            job2 = await call(client, "verify_mapping", {"mapping_version_id": ids["version"]})
            c = await call(client, "cancel_job", {"job_id": job2["jobId"]})
            assert c["jobId"] == job2["jobId"]
            assert (await wait(client, job2["jobId"]))["state"] in ("cancelled", "succeeded")

    asyncio.run(run())


def test_evidence_ignores_compile_jobs_and_shows_revocation(api_url: str) -> None:
    # Only `id` is preserved, so the many-to-one enum mapping is not a collision: verifiable.
    ids = seed(api_url, LOSSY.replace("preserve: [id, status]", "preserve: [id]"))
    base = f"contractlens://project/{ids['project']}/mapping/{ids['version']}"

    async def run() -> None:
        async with Client(build(Api(api_url))) as client:
            job = await call(client, "verify_mapping", {"mapping_version_id": ids["version"], "samples": 100})
            done = await wait(client, job["jobId"])
            assert done["verdict"] == "verified" and done["narrowedScope"] == []
            comp = await call(client, "compile_adapter", {"mapping_version_id": ids["version"], "targets": ["python"]})
            assert "jobId" in comp, comp
            await wait(client, comp["jobId"])
            text = (await client.read_resource(f"{base}/evidence")).contents[0].text
            assert job["jobId"] in text and comp["jobId"] not in text
            assert "verdict: **verified**" in text and "None" not in text

            httpx.post(f"{api_url}/v1/mapping-versions/{ids['version']}/revoke", json={"reason": "wrong rounding"}).raise_for_status()
            summary = (await client.read_resource(f"{base}/summary")).contents[0].text
            assert "REVOKED" in summary and "wrong rounding" in summary
            evidence = (await client.read_resource(f"{base}/evidence")).contents[0].text
            assert "REVOKED" in evidence and "wrong rounding" in evidence

    asyncio.run(run())


def test_job_summary_reports_narrowed_scope(api_url: str) -> None:
    ids = seed(api_url, NARROWED, LIST_SRC, LIST_TGT)

    async def run() -> None:
        async with Client(build(Api(api_url))) as client:
            job = await call(client, "verify_mapping", {"mapping_version_id": ids["version"], "samples": 0})
            j = await wait(client, job["jobId"])
            assert j["verdict"] == "inconclusive", j
            assert j["narrowedScope"], j
            text = (
                (await client.read_resource(f"contractlens://project/{ids['project']}/mapping/{ids['version']}/evidence")).contents[0].text
            )
            assert "Proved only within a narrowed scope" in text and j["narrowedScope"][0] in text

    asyncio.run(run())


def test_resource_rejects_cross_project(api_url: str) -> None:
    ids = seed(api_url)
    other = seed(api_url)

    async def run() -> None:
        async with Client(build(Api(api_url))) as client:
            with pytest.raises(Exception, match="(?i)not.?found"):
                await client.read_resource(f"contractlens://project/{other['project']}/mapping/{ids['version']}/summary")

    asyncio.run(run())


def test_streamable_http_requires_api_token(tmp_path: Any) -> None:
    """HTTP transport: no token is refused; a token the API accepts is forwarded per caller."""
    import os
    import shutil
    import socket
    import subprocess
    import sys
    import time

    exe = os.environ.get("CONTRACTLENS_SERVER_BIN") or shutil.which("contractlens-server")
    if not exe:
        pytest.skip("contractlens-server binary not available")

    def port() -> int:
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            return int(s.getsockname()[1])

    hashed = subprocess.check_output([exe, "hash-token", "team-secret"], text=True).strip()
    cfg = tmp_path / "server.yaml"
    api_port, mcp_port = port(), port()
    cfg.write_text(
        f"mode: team\nbind: 127.0.0.1:{api_port}\ndataDir: {tmp_path / 'data'}\nauth:\n  tokens:\n    - {{sha256: {hashed}, principal: alice}}\n"
    )
    api = subprocess.Popen([exe, "--config", str(cfg)], stderr=subprocess.DEVNULL)
    mcp_proc = subprocess.Popen(
        [
            sys.executable,
            "-m",
            "contractlens_mcp.server",
            "--transport",
            "streamable-http",
            "--api",
            f"http://127.0.0.1:{api_port}",
            "--port",
            str(mcp_port),
        ],
        stderr=subprocess.DEVNULL,
    )
    try:
        base = f"http://127.0.0.1:{mcp_port}/mcp"
        for _ in range(100):
            try:
                httpx.get(f"http://127.0.0.1:{api_port}/health")
                httpx.post(base, json={})
                break
            except httpx.HTTPError:
                time.sleep(0.1)
        init = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}},
        }
        h = {"accept": "application/json, text/event-stream", "content-type": "application/json"}
        assert httpx.post(base, json=init, headers=h).status_code == 401
        assert httpx.post(base, json=init, headers=h | {"authorization": "Bearer wrong"}).status_code == 401

        async def run() -> None:
            client_http = httpx.AsyncClient(headers={"authorization": "Bearer team-secret"})
            from mcp.client.streamable_http import streamable_http_client

            async with Client(streamable_http_client(base, http_client=client_http)) as client:
                r = await call(client, "list_projects", {})
                assert r["items"] == []

        asyncio.run(run())
    finally:
        mcp_proc.terminate()
        api.terminate()
