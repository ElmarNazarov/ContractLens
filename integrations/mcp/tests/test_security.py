"""CL-FR-33, CL-NFR-18: bearer tokens, sessions, host and origin checks of the HTTP transport, and how
tools and resources behave for denied input, API failures and incomplete records."""

from __future__ import annotations

import asyncio
import json
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from typing import Any

import httpx
import pytest
from mcp import Client
from test_surface import mock_api, same_text
from test_tools import call

from contractlens_mcp import server
from contractlens_mcp.server import MAX_BYTES, MAX_TEXT, Api, ApiTokenVerifier, build, http_auth, job_status, verdict_line

PRJ, SCH, SRV = "prj_00000000000000000001", "sch_00000000000000000001", "srv_00000000000000000001"
MAP, VER, JOB = "map_00000000000000000001", "ver_00000000000000000001", "job_00000000000000000001"
TOKENS = {"alice-secret": "alice", "bob-secret": "bob"}
H = {"accept": "application/json, text/event-stream", "content-type": "application/json"}


def rpc(method: str, params: dict[str, Any] | None = None, rid: int | None = 1) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "method": method, "params": params or {}} | ({} if rid is None else {"id": rid})


INIT = rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}})
LIST = rpc("tools/call", {"name": "list_projects", "arguments": {}}, 2)


class FakeApi:
    """A team-mode API: each token sees its own project; every request is recorded."""

    def __init__(self, error: Exception | None = None, status: int | None = None) -> None:
        self.error, self.status = error, status
        self.requests: list[httpx.Request] = []

    def __call__(self, req: httpx.Request) -> httpx.Response:
        self.requests.append(req)
        if self.error is not None:
            raise self.error
        if self.status is not None:
            return httpx.Response(self.status, json={})
        who = TOKENS.get(req.headers.get("authorization", "").removeprefix("Bearer "))
        if who is None:
            return httpx.Response(401, json={"code": "UNAUTHENTICATED", "detail": "no"})
        return httpx.Response(200, json={"items": [{"id": PRJ, "name": f"{who}-project"}]})


@asynccontextmanager
async def http_server(api: FakeApi, own_token: str | None = None) -> AsyncIterator[httpx.AsyncClient]:
    """The streamable HTTP app as ``main`` builds it, bound to loopback, without a socket."""
    a = Api("http://api.test", own_token, httpx.MockTransport(api))
    app = build(a, http_auth(a.base_url), ApiTokenVerifier(a)).streamable_http_app(host="127.0.0.1", json_response=True)
    async with app.router.lifespan_context(app):
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app), base_url="http://127.0.0.1:8765", headers=H) as c:
            yield c


def bearer(token: str) -> dict[str, str]:
    return {"authorization": f"Bearer {token}"}


async def open_session(c: httpx.AsyncClient, token: str) -> dict[str, str]:
    r = await c.post("/mcp", json=INIT, headers=bearer(token))
    assert r.status_code == 200, r.text
    h = bearer(token) | {"mcp-session-id": r.headers["mcp-session-id"], "mcp-protocol-version": "2025-06-18"}
    assert (await c.post("/mcp", json=rpc("notifications/initialized", rid=None), headers=h)).status_code == 202
    return h


# -- HTTP transport: tokens, sessions, host and origin


def test_denied_and_malformed_tokens_get_401(caplog: pytest.LogCaptureFixture) -> None:
    caplog.set_level("DEBUG")

    async def run() -> None:
        api = FakeApi()
        # The server's own token, if it had one, must not stand in for a missing caller token.
        async with http_server(api, own_token="alice-secret") as c:
            for value in [
                None,
                "",
                "Bearer",
                "Bearer ",
                "alice-secret",
                "Basic alice-secret",
                "Bearer alice-secre",
                "Bearer alice-secret x",
                "Bearer stolen-token-77",
                "Bearer t\xf6ken".encode("latin-1"),
                b"Bearer a\x01b",
            ]:
                r = await c.post("/mcp", json=INIT, headers={} if value is None else {"authorization": value})
                assert r.status_code == 401, (value, r.text)
                assert "mcp-session-id" not in r.headers
                assert "stolen-token-77" not in r.text + str(r.headers) and "alice-secret" not in r.text + str(r.headers)
                assert "resource_metadata" not in r.headers["www-authenticate"], "no OAuth discovery is offered"
            assert all(q.url.path == "/v1/capabilities" for q in api.requests), "a refused caller only causes the token check"

    asyncio.run(run())
    assert "stolen-token-77" not in caplog.text and "alice-secret" not in caplog.text


@pytest.mark.parametrize(
    "api",
    [FakeApi(error=httpx.ConnectError("refused")), FakeApi(error=httpx.ReadTimeout("slow")), FakeApi(status=500), FakeApi(status=302)],
)
def test_an_api_that_cannot_vouch_for_a_token_denies_it(api: FakeApi) -> None:
    async def run() -> None:
        async with http_server(api) as c:
            assert (await c.post("/mcp", json=INIT, headers=bearer("alice-secret"))).status_code == 401

    asyncio.run(run())


def test_each_caller_acts_with_their_own_token_and_session() -> None:
    async def run() -> None:
        api = FakeApi()
        async with http_server(api) as c:
            alice, bob = await open_session(c, "alice-secret"), await open_session(c, "bob-secret")
            for who, h in (("alice", alice), ("bob", bob)):
                r = await c.post("/mcp", json=LIST, headers=h)
                assert r.json()["result"]["structuredContent"]["items"] == [{"id": PRJ, "name": f"{who}-project"}]
                assert api.requests[-1].headers["authorization"] == h["authorization"]
            # A valid token does not open someone else's session, and the session survives the attempt.
            hijack = alice | bearer("bob-secret")
            r = await c.post("/mcp", json=LIST, headers=hijack)
            assert r.status_code == 404 and "alice" not in r.text
            assert (await c.delete("/mcp", headers=hijack)).status_code == 404
            assert (await c.post("/mcp", json=LIST, headers=alice)).status_code == 200

    asyncio.run(run())


def test_loopback_checks_host_and_origin() -> None:
    async def run() -> None:
        api = FakeApi()
        async with http_server(api) as c:
            for extra, status in [
                ({"host": "evil.example.com"}, 421),
                ({"host": "127.0.0.1.evil.example.com:8765"}, 421),
                ({"origin": "https://evil.example.com"}, 403),
                ({"origin": "http://localhost.evil.example.com"}, 403),
                ({"origin": "null"}, 403),
                ({"host": "localhost:8765", "origin": "http://localhost:3000"}, 200),
            ]:
                r = await c.post("/mcp", json=INIT, headers=bearer("alice-secret") | extra)
                assert r.status_code == status, (extra, r.text)

    asyncio.run(run())


def test_main_wires_each_transport(monkeypatch: pytest.MonkeyPatch) -> None:
    built: list[tuple[Any, ...]] = []
    ran: list[tuple[Any, dict[str, Any]]] = []

    class Fake:
        def run(self, transport: str, **kw: Any) -> None:
            ran.append((transport, kw))

    def fake_build(*a: Any) -> Fake:
        built.append(a)
        return Fake()

    monkeypatch.setattr(server, "build", fake_build)
    monkeypatch.setenv("CONTRACTLENS_API_TOKEN", "process-token")
    server.main(["--api", "http://api.test/"])
    (api,) = built[0]
    assert (api.base_url, api.token, ran[0]) == ("http://api.test", "process-token", ("stdio", {}))

    server.main(["--transport", "streamable-http", "--api", "http://api.test", "--port", "9"])
    api, auth, verifier = built[1]
    # The process token is never used for HTTP callers, and every request has to pass the verifier.
    assert api.token is None and verifier.api is api
    assert auth.required_scopes == ["contractlens"] and auth.resource_server_url is None
    assert ran[1] == ("streamable-http", {"host": "127.0.0.1", "port": 9})


# -- tools


def tools(handler: Callable[[httpx.Request], httpx.Response], use: Callable[[Client], Any], token: str | None = None) -> None:
    async def run() -> None:
        async with Client(build(Api("http://mcp.test", token, httpx.MockTransport(handler)))) as client:
            await use(client)

    asyncio.run(run())


def test_bad_input_is_refused_before_the_api_is_called() -> None:
    def handler(req: httpx.Request) -> httpx.Response:
        raise AssertionError(f"unexpected request {req.url}")

    async def use(client: Client) -> None:
        for bad in ["", "job", JOB + "\n", JOB + "/cancel", JOB.upper(), "../" + JOB, "http://evil.example.com/" + JOB]:
            r = await call(client, "get_job", {"job_id": bad})
            assert "INVALID_INPUT: job_id must be an opaque ContractLens id" in r["error"], bad
        ids = {"project_id": PRJ, "from_revision_id": SRV, "to_revision_id": "x"}
        assert "to_revision_id must be" in (await call(client, "check_drift", ids))["error"]
        r = await call(client, "compose_contracts", {"project_id": PRJ, "name": "n", "stages": [VER, "x"]})
        assert "stage must be" in r["error"]
        r = await call(client, "validate_mapping", {"mapping_id": MAP, "text": "x" * (MAX_TEXT + 1)})
        assert "RESOURCE_LIMIT" in r["error"]

    tools(handler, use)


@pytest.mark.parametrize(
    "reply, want",
    [
        (httpx.Response(409, json={"code": "CONFLICT", "detail": "busy", "errors": [1, 2, 3, 4, 5, 6]}), "CONFLICT: busy [1, 2, 3, 4, 5]"),
        (httpx.Response(200, json={"code": "X", "detail": "d"}, headers={"content-type": "application/problem+json"}), "X: d"),
        (httpx.Response(418, json={}), "418: "),
        (httpx.Response(502, text="<html>bad gateway</html>" + "x" * 5000), "INTERNAL_ERROR: <html>bad gateway</html>"),
        (httpx.Response(502, json=["not", "a", "problem"]), 'INTERNAL_ERROR: ["not","a","problem"]'),
        (httpx.Response(500, json="oops"), 'INTERNAL_ERROR: "oops"'),
    ],
)
def test_api_errors_are_readable_tool_errors(reply: httpx.Response, want: str) -> None:
    async def use(client: Client) -> None:
        err = (await call(client, "list_projects", {}))["error"]
        assert want in err and len(err) < 700, err

    tools(lambda _: reply, use)


@pytest.mark.parametrize("error", [httpx.ConnectError("refused"), httpx.ReadTimeout("slow")])
def test_an_unreachable_api_is_a_tool_error_without_the_token(error: httpx.HTTPError) -> None:
    seen: list[str] = []

    def handler(req: httpx.Request) -> httpx.Response:
        seen.append(req.headers["authorization"])
        raise error

    async def use(client: Client) -> None:
        assert "process-token" not in (await call(client, "list_projects", {}))["error"]

    tools(handler, use, "process-token")
    assert seen == ["Bearer process-token"], "one attempt, with the configured token"


def test_cursors_cannot_add_query_parameters() -> None:
    seen: list[dict[str, str]] = []

    def handler(req: httpx.Request) -> httpx.Response:
        seen.append(dict(req.url.params))
        return httpx.Response(200, json={"items": []})

    evil = "a&limit=100000#x"

    async def use(client: Client) -> None:
        await same_text(client, "list_projects", {"cursor": evil})
        await same_text(client, "list_project_contents", {"project_id": PRJ, "schema_cursor": evil, "mapping_cursor": evil})

    tools(handler, use)
    assert seen == [{"limit": "200", "cursor": evil}] * 3


def test_an_oversized_schema_is_referenced_not_returned() -> None:
    entities = {"B": {"doc": "x" * MAX_BYTES}, "A": {}}

    def handler(req: httpx.Request) -> httpx.Response:
        if req.url.path.startswith("/v1/schemas/"):
            return httpx.Response(200, json={"name": "erp", "latestRevisionId": SRV})
        return httpx.Response(200, json={"id": SRV, "digest": "sha256:1", "format": "csv", "ir": {"entities": entities}})

    async def use(client: Client) -> None:
        s = await same_text(client, "inspect_schema", {"schema_id": SCH})
        assert s["entities"] is None and s["truncated"] is True and s["entityNames"] == ["A", "B"]
        assert s["ref"] == f"/v1/schema-revisions/{SRV}" and "read it from ref" in s["message"]

    tools(handler, use)


def test_samples_are_clamped_and_the_key_is_sent() -> None:
    sent: list[tuple[int, str | None]] = []

    def handler(req: httpx.Request) -> httpx.Response:
        sent.append((json.loads(req.content)["samples"], req.headers.get("idempotency-key")))
        return httpx.Response(202, json={"id": JOB, "state": "queued"})

    async def use(client: Client) -> None:
        await same_text(client, "verify_mapping", {"mapping_version_id": VER, "samples": 10**9, "idempotency_key": "k"})
        await same_text(client, "verify_mapping", {"mapping_version_id": VER, "samples": -5})

    tools(handler, use)
    assert sent == [(20000, "k"), (0, None)]


def test_a_failed_job_is_never_gate_eligible_by_omission() -> None:
    j = {"id": JOB, "kind": "verification", "state": "failed", "error": {"code": "RESOURCE_LIMIT", "message": "memory"}}
    s = job_status(j)
    assert s["error"] == {"code": "RESOURCE_LIMIT", "message": "memory"} and s["verdict"] is None and s["summary"] is None
    assert s["gate"] == {"eligible": False, "reason": "the server did not report gate eligibility"}
    assert job_status(j | {"error": {}})["error"] == {"code": "INTERNAL_ERROR", "message": ""}
    # Servers that only stamp staleAt still make the result stale.
    old = job_status(j | {"staleAt": 5, "staleReason": "drift"})
    assert old["stale"] is True and old["staleReason"] == "drift"
    assert job_status(j | {"stale": False, "staleReason": "leftover"})["staleReason"] is None
    assert verdict_line("verified", True, None) == (
        "- verdict: **verified** (STALE: the result no longer stands; re-verify before relying on it)"
    )


def test_proof_scope_of_an_unfinished_job_claims_nothing() -> None:
    def handler(req: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"jobId": JOB, "kind": "verification", "state": "running"})

    async def use(client: Client) -> None:
        r = await same_text(client, "get_proof_scope", {"job_id": JOB, "offset": -3})
        assert (r["verdict"], r["solver"], r["obligations"], r["total"], r["offset"]) == (None, None, [], 0, 0)
        assert r["gate"]["eligible"] is False

    tools(handler, use)


# -- resources


def evidence(jobs: list[list[dict[str, Any]]], obligations: dict[str, Any], job: dict[str, Any], **version: Any) -> str:
    """The evidence resource against an API that serves ``jobs`` page by page."""
    out: list[str] = []

    def handler(req: httpx.Request) -> httpx.Response:
        p = req.url.path
        if p.endswith("/jobs"):
            n = int(req.url.params.get("cursor", "0"))
            return httpx.Response(200, json={"items": jobs[n], "nextCursor": str(n + 1) if n + 1 < len(jobs) else None})
        if p.endswith("/obligations"):
            return httpx.Response(200, json=obligations)
        if "/verification-jobs/" in p:
            return httpx.Response(200, json=job)
        return httpx.Response(200, json={"id": VER, "projectId": PRJ} | version)

    async def use(client: Client) -> None:
        out.append((await client.read_resource(f"contractlens://project/{PRJ}/mapping/{VER}/evidence")).contents[0].text)

    tools(handler, use)
    return out[0]


def test_evidence_reads_every_page_and_reports_the_latest_job() -> None:
    def job(n: int, **extra: Any) -> dict[str, Any]:
        return {"id": f"job_{n}", "kind": "verification", "state": "succeeded", "verdict": "verified"} | extra

    jobs = [[job(1), job(2, stale=True)], [job(3, kind="compile")], [job(4, state="failed", verdict=None)]]
    obs = [{"id": f"o{i}", "status": "UNKNOWN", "reason": "a|b" + "c" * 400} for i in range(203)]
    obs[0]["empirical"] = {"status": "TESTED_PASS"}
    text = evidence(jobs, {"state": "failed", "obligations": obs, "assumptions": ["ids are unique"]}, {"state": "failed"})
    assert "- job: `job_4` (failed)" in text
    assert "- latest completed verification: `job_2` (verdict verified, STALE)" in text
    assert "| o0 | UNKNOWN | TESTED_PASS | a/b" in text and "| o199 |" in text and "| o200 |" not in text
    assert "3 more obligations: GET /v1/verification-jobs/job_4/obligations" in text
    assert "Assumptions:\n- ids are unique" in text
    fresh = evidence([[job(1), job(4, state="running", verdict=None)]], {"state": "running"}, {"state": "running"})
    assert "`job_1` (verdict verified)\n" in fresh


def test_evidence_without_a_verification_is_not_verified() -> None:
    only_compile = [[{"id": "job_1", "kind": "compile", "state": "succeeded"}]]
    assert "Status: **not verified**" in evidence(only_compile, {}, {})
    text = evidence([[]], {}, {}, revokedAt=1, revokedBy="carol", revokeReason="wrong scale")
    assert "**REVOKED** by carol: wrong scale" in text and "Status: **not verified**" in text


def test_resources_do_not_reveal_why_an_object_is_missing() -> None:
    def handler(req: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"id": VER, "projectId": "prj_00000000000000000002", "mappingName": "payroll"})

    async def run() -> None:
        async with Client(build(mock_api(handler))) as client:
            for project, version in [(PRJ, VER), ("prj_x", VER), (PRJ, "ver_x")]:
                with pytest.raises(Exception, match="(?i)not.?found") as e:
                    await client.read_resource(f"contractlens://project/{project}/mapping/{version}/summary")
                assert "payroll" not in str(e.value) and "00000002" not in str(e.value)

    asyncio.run(run())
