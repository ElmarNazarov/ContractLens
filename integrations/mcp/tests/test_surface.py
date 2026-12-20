"""CL-FR-33 / CL-T-30: typed outputs, text fallback, caps, the whole tool set, stdio, team scopes
and staleness through MCP."""

from __future__ import annotations

import asyncio
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections.abc import Iterator
from pathlib import Path
from typing import Any

import httpx
import pytest
from mcp import Client, StdioServerParameters
from test_tools import INVOICE, LOSSY, ORDER, call, wait

from contractlens_mcp.server import Api, build, page, parser

ROOT = Path(__file__).resolve().parents[3]
SPEC = json.loads((ROOT / "schemas/openapi.json").read_text(encoding="utf-8"))
COMPONENTS = SPEC["components"]["schemas"]
# Only `id` is preserved, so the many-to-one enum mapping is verifiable.
VERIFIABLE = LOSSY.replace("preserve: [id, status]", "preserve: [id]")
ENTRY = '{"title":"Entry","type":"object","required":["key","st"],"properties":{"key":{"type":"string","maxLength":20},"st":{"type":"string","enum":["open","done"]}}}'
HOP2 = """apiVersion: contractlens.io/v1
name: invoice-entry
source: acc#Invoice
target: led#Entry
mode: preserve_selected
preserve: [ref, state]
mapping:
  key: {op: field, path: ref}
  st: {op: field, path: state}
"""
WIDER = ORDER.replace('"void"]', '"void","refunded"]')


def _free_port() -> int:
    import socket

    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


async def same_text(client: Client, name: str, args: dict[str, Any]) -> Any:
    """Call a tool and check that the JSON text fallback is the structured result."""
    r = await client.call_tool(name, args)
    assert not r.is_error, r.content
    assert json.loads(r.content[0].text) == r.structured_content, name
    return r.structured_content


def enum_of(schema: dict[str, Any], *path: str) -> list[str]:
    node: Any = schema
    defs = schema.get("$defs", {})
    for key in path:
        if "$ref" in node:
            node = defs[node["$ref"].rsplit("/", 1)[1]]
        node = node["properties"][key] if key != "[]" else node["items"]
    if "$ref" in node:
        node = defs[node["$ref"].rsplit("/", 1)[1]]
    for alt in node.get("anyOf", [node]):
        if "enum" in alt:
            return list(alt["enum"])
    raise AssertionError(f"no enum at {path}")


def test_output_schemas_declare_the_documented_enums(api_url: str) -> None:
    async def run() -> None:
        async with Client(build(Api(api_url))) as client:
            tools = {t.name: t for t in (await client.list_tools()).tools}
            assert all(t.output_schema for t in tools.values()), [n for n, t in tools.items() if not t.output_schema]
            job = COMPONENTS["Job"]["properties"]
            gj = tools["get_job"].output_schema
            assert gj is not None
            assert {"stale", "staleReason", "gate", "verdict", "narrowedScope"} <= set(gj["required"])
            assert sorted(enum_of(gj, "kind")) == sorted(job["kind"]["enum"])
            assert sorted(enum_of(gj, "state")) == sorted(job["state"]["enum"])
            ob = COMPONENTS["JobObligations"]["properties"]
            assert sorted(enum_of(gj, "verdict")) == sorted(v for v in ob["verdict"]["enum"] if v is not None)
            ps = tools["get_proof_scope"].output_schema
            assert ps is not None
            status = ob["obligations"]["items"]["properties"]["status"]["enum"]
            assert sorted(enum_of(ps, "obligations", "[]", "status")) == sorted(status)
            assert {"semantics", "compiler", "irDigests", "versionIds", "stale", "truncated", "total", "ref"} <= set(ps["required"])
            cx = tools["get_counterexamples"].output_schema
            assert cx is not None and sorted(enum_of(cx, "items", "[]", "source")) == ["empirical", "solver"]
            vm = tools["verify_mapping"].output_schema
            assert vm is not None and sorted(enum_of(vm, "state")) == sorted(job["state"]["enum"])

    asyncio.run(run())


def test_whole_tool_set_and_staleness(api_url: str) -> None:
    c = httpx.Client(base_url=api_url)
    pid = c.post("/v1/projects", json={"name": "mcp-all"}).json()["id"]
    erp = c.post(f"/v1/projects/{pid}/schemas", json={"name": "erp", "format": "jsonschema", "text": ORDER}).json()
    c.post(f"/v1/projects/{pid}/schemas", json={"name": "acc", "format": "jsonschema", "text": INVOICE}).raise_for_status()
    c.post(f"/v1/projects/{pid}/schemas", json={"name": "led", "format": "jsonschema", "text": ENTRY}).raise_for_status()

    def version(text: str) -> tuple[str, str]:
        m = c.post(f"/v1/projects/{pid}/mappings", json={"text": text}).json()
        v = c.post(f"/v1/mappings/{m['mapping']['id']}/approve", json={"revisionId": m["revision"]["id"]}).json()
        return m["mapping"]["id"], v["id"]

    mid, vid = version(VERIFIABLE)
    _, hop = version(HOP2)
    sid = erp["schema"]["id"]

    async def run() -> None:
        async with Client(build(Api(api_url))) as client:
            # inspect: stored revision and dry run
            s = await same_text(client, "inspect_schema", {"schema_id": sid})
            assert s["dryRun"] is False and s["digest"].startswith("sha256:") and "Order" in s["entities"]
            d = await same_text(client, "inspect_schema", {"schema_id": sid, "text": WIDER, "format": "jsonschema"})
            assert d["dryRun"] is True and d["valid"] is True and d["revisionId"] is None
            assert len(c.get(f"/v1/schemas/{sid}/revisions").json()["items"]) == 1, "a dry run stores nothing"
            # deterministic suggestion is a reviewed draft
            sug = await same_text(client, "suggest_mapping", {"mapping_id": mid, "source": "erp#Order", "target": "acc#Invoice"})
            assert sug["reviewRequired"] is True and sug["origin"] == "deterministic" and "mapping:" in sug["draft"]
            # idempotent verification
            a = await same_text(client, "verify_mapping", {"mapping_version_id": vid, "samples": 50, "idempotency_key": "k-1"})
            b = await same_text(client, "verify_mapping", {"mapping_version_id": vid, "samples": 50, "idempotency_key": "k-1"})
            assert a["jobId"] == b["jobId"]
            j = await wait(client, a["jobId"])
            assert j["verdict"] == "verified" and j["stale"] is False and j["gate"]["eligible"] is True, j
            await same_text(client, "get_job", {"job_id": a["jobId"]})
            scope = await same_text(client, "get_proof_scope", {"job_id": a["jobId"]})
            assert scope["versionIds"] == [vid] and scope["irDigests"] and scope["semantics"] and scope["compiler"]
            assert scope["solver"] and scope["truncated"] is False and scope["total"] == len(scope["obligations"])
            await same_text(client, "get_counterexamples", {"job_id": a["jobId"]})
            # compile and artifacts
            comp = await same_text(client, "compile_adapter", {"mapping_version_id": vid, "targets": ["wasm"]})
            assert (await wait(client, comp["jobId"]))["state"] == "succeeded"
            arts = await same_text(client, "get_artifacts", {"job_id": comp["jobId"]})
            assert arts["artifacts"] and all(re.fullmatch(r"sha256:[0-9a-f]{64}", x["sha256"]) and x["size"] > 0 for x in arts["artifacts"])
            # bundle export of a verified version
            bundle = await same_text(client, "export_contract_bundle", {"mapping_version_id": vid})
            assert bundle["sha256"] and bundle["size"] > 0
            # compose two verified hops
            hj = await call(client, "verify_mapping", {"mapping_version_id": hop, "samples": 50})
            assert (await wait(client, hj["jobId"]))["verdict"] == "verified"
            cmp = await same_text(client, "compose_contracts", {"project_id": pid, "name": "order-entry", "stages": [vid, hop]})
            cj = await wait(client, cmp["jobId"])
            assert cj["state"] == "succeeded" and cj["verdict"] in ("verified", "rejected", "inconclusive"), cj
            # drift: the widened enum breaks the mapping; the verified result becomes stale
            nr = c.post(f"/v1/schemas/{sid}/revisions", json={"format": "jsonschema", "text": WIDER}).json()
            drift = await same_text(
                client, "check_drift", {"project_id": pid, "from_revision_id": erp["revision"]["id"], "to_revision_id": nr["id"]}
            )
            assert any(x["mappingVersionId"] == vid for x in drift["affectedMappingVersions"]), drift
            assert drift["total"] == len(drift["changes"]) and drift["truncated"] is False
            again = await same_text(client, "get_drift_check", {"drift_check_id": drift["id"]})
            assert again["id"] == drift["id"] and again["total"] == drift["total"]
            st = await same_text(client, "get_job", {"job_id": a["jobId"]})
            assert st["verdict"] == "verified", "the verdict is never rewritten"
            assert st["stale"] is True and "drift" in st["staleReason"] and st["gate"]["eligible"] is False
            ps = await same_text(client, "get_proof_scope", {"job_id": a["jobId"]})
            assert ps["stale"] is True and ps["gate"]["eligible"] is False
            text = (await client.read_resource(f"contractlens://project/{pid}/mapping/{vid}/evidence")).contents[0].text
            assert "STALE: " in text, text
            assert re.search(r"verdict: \*\*verified\*\*\s*$", text, re.M) is None, "a bare verified for a stale job"
            refused = await call(client, "compile_adapter", {"mapping_version_id": vid})
            assert "APPROVAL_REQUIRED" in refused["error"]

    asyncio.run(run())


def test_stdio_session(api_url: str) -> None:
    """The console entry point over stdio, as a host would launch it."""
    env = {k: v for k, v in os.environ.items() if k in ("PATH", "HOME", "SYSTEMROOT", "PYTHONPATH", "VIRTUAL_ENV")}
    params = StdioServerParameters(command=sys.executable, args=["-m", "contractlens_mcp.server", "--api", api_url], env=env)

    async def run() -> None:
        async with Client(params) as client:
            names = {t.name for t in (await client.list_tools()).tools}
            assert {"verify_mapping", "get_job", "get_proof_scope"} <= names
            r = await same_text(client, "list_projects", {})
            assert isinstance(r["items"], list)

    asyncio.run(run())


@pytest.fixture(scope="module")
def team_api() -> Iterator[dict[str, str]]:
    exe = os.environ.get("CONTRACTLENS_SERVER_BIN") or shutil.which("contractlens-server")
    if not exe:
        pytest.skip("contractlens-server binary not available (set CONTRACTLENS_SERVER_BIN)")
    data = tempfile.mkdtemp(prefix="cl-mcp-team-")
    port = _free_port()
    tokens = {"alice": "alice-token-0001", "bob": "bob-token-0002", "carol": "carol-token-0003"}
    lines = [f"mode: team\nbind: 127.0.0.1:{port}\ndataDir: {data}/data\nauth:\n  tokens:"]
    for who, tok in tokens.items():
        hashed = subprocess.check_output([exe, "hash-token", tok], text=True).strip()
        lines.append(f"    - {{sha256: {hashed}, principal: {who}}}")
    cfg = Path(data) / "server.yaml"
    cfg.write_text("\n".join(lines) + "\n", encoding="utf-8")
    proc = subprocess.Popen([exe, "--config", str(cfg)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    url = f"http://127.0.0.1:{port}"
    for _ in range(100):
        try:
            if httpx.get(url + "/health").status_code == 200:
                break
        except httpx.HTTPError:
            time.sleep(0.1)
    else:
        proc.kill()
        raise RuntimeError("team server did not start")
    yield {"url": url, **tokens}
    proc.terminate()
    proc.wait(10)
    shutil.rmtree(data, ignore_errors=True)


def test_team_tokens_scope_tools_and_resources(team_api: dict[str, str]) -> None:
    url = team_api["url"]
    c = httpx.Client(base_url=url, headers={"authorization": f"Bearer {team_api['alice']}"})
    pid = c.post("/v1/projects", json={"name": "alice"}).json()["id"]
    c.post(f"/v1/projects/{pid}/schemas", json={"name": "erp", "format": "jsonschema", "text": ORDER}).raise_for_status()
    c.post(f"/v1/projects/{pid}/schemas", json={"name": "acc", "format": "jsonschema", "text": INVOICE}).raise_for_status()
    m = c.post(f"/v1/projects/{pid}/mappings", json={"text": VERIFIABLE}).json()
    # Separation of duties: the author cannot approve; carol reviews.
    c.post(f"/v1/projects/{pid}/members", json={"principal": "carol", "role": "Reviewer"}).raise_for_status()
    carol = httpx.Client(base_url=url, headers={"authorization": f"Bearer {team_api['carol']}"})
    vid = carol.post(f"/v1/mappings/{m['mapping']['id']}/approve", json={"revisionId": m["revision"]["id"]}).json()["id"]
    jid = c.post(f"/v1/mapping-versions/{vid}/verification-jobs", json={"samples": 10}).json()["id"]

    async def run() -> None:
        async with Client(build(Api(url, team_api["alice"]))) as alice:
            assert (await call(alice, "generate_obligations", {"mapping_version_id": vid}))["mappingVersionId"] == vid
            assert (await call(alice, "get_job", {"job_id": jid}))["jobId"] == jid
        async with Client(build(Api(url, team_api["bob"]))) as bob:
            assert (await call(bob, "list_projects", {}))["items"] == []
            for name, args in [
                ("get_job", {"job_id": jid}),
                ("generate_obligations", {"mapping_version_id": vid}),
                ("get_proof_scope", {"job_id": jid}),
                ("list_project_contents", {"project_id": pid}),
                ("verify_mapping", {"mapping_version_id": vid}),
            ]:
                r = await call(bob, name, args)
                assert "NOT_FOUND" in r.get("error", ""), (name, r)
            for kind in ("summary", "evidence"):
                with pytest.raises(Exception, match="(?i)not.?found"):
                    await bob.read_resource(f"contractlens://project/{pid}/mapping/{vid}/{kind}")

    asyncio.run(run())


# -- caps, without a server


def mock_api(handler: Any) -> Api:
    return Api("http://mcp.test", None, httpx.MockTransport(handler))


def test_drift_with_many_changes_is_paged_not_cut() -> None:
    changes = [{"path": f"f{i}", "kind": "added"} for i in range(250)]
    doc = {"id": "drf_00000000000000000001", "diff": {"changes": changes}, "affectedMappingVersions": []}

    def handler(req: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json=doc)

    ids = {
        "project_id": "prj_00000000000000000001",
        "from_revision_id": "srv_00000000000000000001",
        "to_revision_id": "srv_00000000000000000002",
    }

    async def run() -> None:
        async with Client(build(mock_api(handler))) as client:
            first = await same_text(client, "check_drift", ids)
            assert (first["total"], len(first["changes"]), first["truncated"], first["nextOffset"]) == (250, 200, True, 200)
            assert first["ref"] == "/v1/drift-checks/drf_00000000000000000001/results"
            rest = await same_text(client, "get_drift_check", {"drift_check_id": doc["id"], "offset": first["nextOffset"]})
            assert len(rest["changes"]) == 50 and rest["nextOffset"] is None and rest["changes"][0]["path"] == "f200"

    asyncio.run(run())


def test_project_contents_forward_cursors() -> None:
    seen: list[str] = []

    def handler(req: httpx.Request) -> httpx.Response:
        seen.append(str(req.url))
        kind = "schemas" if "/schemas" in req.url.path else "mappings"
        items = [{"id": f"{kind[:3]}_{i:020x}", "name": f"{kind}{i}", "latestRevisionId": None} for i in range(200)]
        return httpx.Response(200, json={"items": items, "nextCursor": f"next-{kind}"})

    async def run() -> None:
        async with Client(build(mock_api(handler))) as client:
            r = await same_text(client, "list_project_contents", {"project_id": "prj_00000000000000000001"})
            assert (len(r["mappings"]), r["mappingsNextCursor"], r["schemasNextCursor"]) == (200, "next-mappings", "next-schemas")
            await same_text(client, "list_project_contents", {"project_id": "prj_00000000000000000001", "mapping_cursor": "next-mappings"})
            assert any("mappings?limit=200&cursor=next-mappings" in u for u in seen), seen

    asyncio.run(run())


def test_byte_cap_reports_the_rest() -> None:
    items = [{"witness": "x" * 100_000} for _ in range(12)]
    out, pg = page(items, 0, "/v1/x")
    assert 0 < len(out) < 12 and pg["truncated"] and pg["total"] == 12 and pg["nextOffset"] == len(out)
    # A single oversized item still comes through, so paging always progresses.
    big, pg2 = page([{"w": "y" * 2_000_000}], 0, "/v1/x")
    assert len(big) == 1 and pg2["truncated"] is False and pg2["nextOffset"] is None


def test_readme_config_snippets_are_valid() -> None:
    text = (Path(__file__).resolve().parents[1] / "README.md").read_text(encoding="utf-8")
    blocks = re.findall(r"```json\n(.*?)\n```", text, re.S)
    assert len(blocks) >= 2
    kinds = set()
    for b in blocks:
        cfg = json.loads(b)["mcpServers"]["contractlens"]
        if "command" in cfg:
            kinds.add("stdio")
            assert cfg["command"] == "contractlens-mcp"
            parser().parse_args(cfg["args"])
        else:
            kinds.add("http")
            assert cfg["url"].endswith("/mcp") and cfg["headers"]["Authorization"].startswith("Bearer ")
    assert kinds == {"stdio", "http"}
    for line in re.findall(r"^contractlens-mcp (.+)$", text, re.M):
        parser().parse_args(line.split())
