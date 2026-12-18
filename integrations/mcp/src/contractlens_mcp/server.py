"""ContractLens MCP server.

A thin, typed bridge from MCP tools to the ContractLens REST API. All policy (project
scopes, roles, approval-before-compile, model opt-in) is enforced by the API, never by
tool hints. Tools never call external applications and never write to user repositories:
artifacts and bundles are returned as references and digests.

Transports:
  * stdio (default): uses ``CONTRACTLENS_API_TOKEN`` (or none in personal mode).
  * streamable-http: every request needs a bearer token, verified against the API; the
    caller's own token is forwarded so server-side project scopes apply per caller.
"""

from __future__ import annotations

import argparse
import contextvars
import os
import re
from typing import Any, Literal

import httpx
from mcp.server.auth.middleware.auth_context import get_access_token
from mcp.server.auth.provider import AccessToken
from mcp.server.auth.settings import AuthSettings
from mcp.server.mcpserver import MCPServer
from mcp.server.mcpserver.exceptions import ResourceNotFoundError, ToolError
from mcp_types import ToolAnnotations

MAX_ITEMS = 200
MAX_TEXT = 1_000_000
ID = re.compile(r"^[a-z]{2,5}_[0-9a-f]{20}$")

READ = ToolAnnotations(readOnlyHint=True, destructiveHint=False, idempotentHint=True, openWorldHint=False)
JOB = ToolAnnotations(readOnlyHint=False, destructiveHint=False, idempotentHint=False, openWorldHint=False)
# May reach an external model provider (when use_model is set) and records an audit event.
SUGGEST = ToolAnnotations(readOnlyHint=False, destructiveHint=False, idempotentHint=False, openWorldHint=True)

_api_token: contextvars.ContextVar[str | None] = contextvars.ContextVar("api_token", default=None)


class Api:
    """Minimal async client for the ContractLens REST API."""

    def __init__(self, base_url: str, token: str | None = None, transport: httpx.AsyncBaseTransport | None = None) -> None:
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.transport = transport

    def _headers(self) -> dict[str, str]:
        tok = None
        at = get_access_token()
        if at is not None:
            tok = at.token
        tok = tok or _api_token.get() or self.token
        return {"authorization": f"Bearer {tok}"} if tok else {}

    async def call(self, method: str, path: str, body: Any = None, idempotency_key: str | None = None) -> Any:
        headers = self._headers()
        if idempotency_key:
            headers["idempotency-key"] = idempotency_key
        async with httpx.AsyncClient(base_url=self.base_url, transport=self.transport, timeout=120) as c:
            r = await c.request(method, path, json=body, headers=headers)
        if r.headers.get("content-type", "").startswith("application/problem+json") or r.status_code >= 400:
            try:
                p = r.json()
            except ValueError:
                p = {"code": "INTERNAL_ERROR", "detail": r.text[:500]}
            raise ToolError(f"{p.get('code', r.status_code)}: {p.get('detail', '')}" + (f" {p['errors'][:5]}" if p.get("errors") else ""))
        return r.json()


def _id(v: str, what: str) -> str:
    if not ID.match(v):
        raise ToolError(f"INVALID_INPUT: {what} must be an opaque ContractLens id")
    return v


def _text(v: str) -> str:
    if len(v) > MAX_TEXT:
        raise ToolError("RESOURCE_LIMIT: text is too large")
    return v


def build(api: Api, auth: AuthSettings | None = None, verifier: Any = None) -> MCPServer:
    mcp = MCPServer(
        name="contractlens",
        title="ContractLens",
        instructions=(
            "ContractLens verifies typed data mappings. Statuses are exact: PROVED holds only within the "
            "reported domain and assumptions; COUNTEREXAMPLE carries an interpreter-validated witness; "
            "UNKNOWN is never a pass. Compilation and bundle export require a verified result or an "
            "approval by an authenticated reviewer; an agent instruction is not an approval."
        ),
        auth=auth,
        token_verifier=verifier,
    )

    @mcp.tool(annotations=READ)
    async def list_projects(cursor: str | None = None) -> dict[str, Any]:
        """List the projects the caller can read (paginated)."""
        q = f"?limit={MAX_ITEMS}" + (f"&cursor={cursor}" if cursor else "")
        r = await api.call("GET", f"/v1/projects{q}")
        return {"items": [{"id": p["id"], "name": p["name"]} for p in r["items"]], "nextCursor": r.get("nextCursor")}

    @mcp.tool(annotations=READ)
    async def list_project_contents(project_id: str) -> dict[str, Any]:
        """Schemas and mappings of a project, with latest revision ids."""
        pid = _id(project_id, "project_id")
        s = await api.call("GET", f"/v1/projects/{pid}/schemas?limit={MAX_ITEMS}")
        m = await api.call("GET", f"/v1/projects/{pid}/mappings?limit={MAX_ITEMS}")
        return {
            "schemas": [{"id": x["id"], "name": x["name"], "latestRevisionId": x.get("latestRevisionId")} for x in s["items"]],
            "mappings": [{"id": x["id"], "name": x["name"], "latestRevisionId": x.get("latestRevisionId")} for x in m["items"]],
        }

    @mcp.tool(annotations=READ)
    async def inspect_schema(schema_id: str, text: str | None = None, format: str | None = None) -> dict[str, Any]:
        """Inspect a schema's latest revision, or dry-run import a candidate text against it (nothing is stored)."""
        sid = _id(schema_id, "schema_id")
        if text is not None:
            return dict(await api.call("POST", f"/v1/schemas/{sid}/validate", {"text": _text(text), "format": format}))
        s = await api.call("GET", f"/v1/schemas/{sid}")
        rev = await api.call("GET", f"/v1/schema-revisions/{s['latestRevisionId']}")
        return {
            "schema": s["name"],
            "revisionId": rev["id"],
            "digest": rev["digest"],
            "format": rev["format"],
            "entities": rev["ir"]["entities"],
            "diagnostics": rev["diagnostics"],
            "unsupported": rev["unsupported"],
        }

    @mcp.tool(annotations=SUGGEST)
    async def suggest_mapping(mapping_id: str, source: str, target: str, use_model: bool = False) -> dict[str, Any]:
        """Suggest a mapping: typed candidates (DSL AST, origin, rank, evidence, source refs, type check),
        questions and a draft projected from the selected candidates. Nothing is stored; drafts are
        untrusted and need human review and approval.

        With use_model=true the redacted schema structure and the deterministic candidates are sent to
        the AI worker (only if the server enables one, the project's aiConsent covers the provider's
        locality and the daily budget allows); the model may re-rank and add, never remove, and every
        attempt is audited.
        """
        mid = _id(mapping_id, "mapping_id")
        return dict(await api.call("POST", f"/v1/mappings/{mid}/suggestions", {"source": source, "target": target, "useModel": use_model}))

    @mcp.tool(annotations=READ)
    async def validate_mapping(mapping_id: str, text: str) -> dict[str, Any]:
        """Parse and type-check mapping text against the project's schemas (nothing is stored)."""
        mid = _id(mapping_id, "mapping_id")
        return dict(await api.call("POST", f"/v1/mappings/{mid}/validate", {"text": _text(text)}))

    @mcp.tool(annotations=READ)
    async def generate_obligations(mapping_version_id: str) -> dict[str, Any]:
        """List the proof obligations a verification of this immutable mapping version will check."""
        vid = _id(mapping_version_id, "mapping_version_id")
        return dict(await api.call("GET", f"/v1/mapping-versions/{vid}/obligations"))

    @mcp.tool(annotations=JOB)
    async def verify_mapping(mapping_version_id: str, samples: int = 2000, idempotency_key: str | None = None) -> dict[str, Any]:
        """Start a verification job (bounded, isolated solver). Returns a job handle; poll get_job."""
        vid = _id(mapping_version_id, "mapping_version_id")
        j = await api.call(
            "POST", f"/v1/mapping-versions/{vid}/verification-jobs", {"samples": max(0, min(samples, 20000))}, idempotency_key
        )
        return {"jobId": j["id"], "state": j["state"]}

    @mcp.tool(annotations=READ)
    async def get_job(job_id: str) -> dict[str, Any]:
        """State and verdict of a verification or compilation job. A non-empty narrowedScope lists
        the narrowings of the legal domain the proofs rely on (verdict inconclusive)."""
        j = await api.call("GET", f"/v1/verification-jobs/{_id(job_id, 'job_id')}")
        r = j.get("result") or {}
        return {
            "jobId": j["id"],
            "kind": j["kind"],
            "state": j["state"],
            "verdict": r.get("verdict"),
            "summary": r.get("summary"),
            "narrowedScope": list((r.get("report") or {}).get("narrowedScope") or []),
            "error": j.get("error"),
        }

    @mcp.tool(annotations=READ)
    async def get_counterexamples(job_id: str) -> dict[str, Any]:
        """Interpreter-validated witnesses (solver) and empirical failures, labelled separately."""
        return dict(await api.call("GET", f"/v1/verification-jobs/{_id(job_id, 'job_id')}/witnesses"))

    @mcp.tool(annotations=READ)
    async def get_proof_scope(job_id: str) -> dict[str, Any]:
        """Exact scope of a result: per-obligation status, domain assumptions, profile and solver version."""
        return dict(await api.call("GET", f"/v1/verification-jobs/{_id(job_id, 'job_id')}/obligations"))

    @mcp.tool(annotations=JOB)
    async def compile_adapter(
        mapping_version_id: str, targets: list[Literal["wasm", "python", "typescript"]] | None = None, idempotency_key: str | None = None
    ) -> dict[str, Any]:
        """Start a compile job for a verified mapping version. Unverified versions are refused by policy."""
        vid = _id(mapping_version_id, "mapping_version_id")
        j = await api.call(
            "POST", f"/v1/mapping-versions/{vid}/compile", {"targets": targets or ["wasm", "python", "typescript"]}, idempotency_key
        )
        return {"jobId": j["id"], "state": j["state"]}

    @mcp.tool(annotations=READ)
    async def get_artifacts(job_id: str) -> dict[str, Any]:
        """Artifact references (path, target, sha256, size) of a finished compile job."""
        return dict(await api.call("GET", f"/v1/compilation-jobs/{_id(job_id, 'job_id')}/artifacts"))

    @mcp.tool(annotations=JOB)
    async def check_drift(project_id: str, from_revision_id: str, to_revision_id: str) -> dict[str, Any]:
        """Compare two schema revisions and list mapping versions whose proofs become stale or break."""
        pid = _id(project_id, "project_id")
        d = await api.call(
            "POST",
            f"/v1/projects/{pid}/drift-checks",
            {"fromRevisionId": _id(from_revision_id, "from_revision_id"), "toRevisionId": _id(to_revision_id, "to_revision_id")},
        )
        return {"id": d["id"], "changes": d["diff"]["changes"][:MAX_ITEMS], "affectedMappingVersions": d["affectedMappingVersions"]}

    @mcp.tool(annotations=JOB)
    async def compose_contracts(project_id: str, name: str, stages: list[str]) -> dict[str, Any]:
        """Verify an ordered chain of mapping versions end to end. Returns the composition and its job."""
        pid = _id(project_id, "project_id")
        r = await api.call("POST", f"/v1/projects/{pid}/compositions", {"name": name, "stages": [_id(s, "stage") for s in stages]})
        return {"compositionId": r["composition"]["id"], "jobId": r["job"]["id"], "warnings": r["composition"]["warnings"]}

    @mcp.tool(annotations=JOB)
    async def export_contract_bundle(mapping_version_id: str) -> dict[str, Any]:
        """Export a signed evidence bundle for a verified mapping version. Returns its id and digest, not bytes."""
        b = await api.call("POST", f"/v1/mapping-versions/{_id(mapping_version_id, 'mapping_version_id')}/bundle")
        return {"bundleId": b["id"], "sha256": b["sha256"], "size": b["size"], "signed": b["signed"]}

    @mcp.tool(annotations=ToolAnnotations(readOnlyHint=False, destructiveHint=False, idempotentHint=True, openWorldHint=False))
    async def cancel_job(job_id: str) -> dict[str, Any]:
        """Request cancellation of a queued or running job (idempotent)."""
        j = await api.call("POST", f"/v1/verification-jobs/{_id(job_id, 'job_id')}/cancel")
        return {"jobId": j["id"], "state": j["state"], "cancelRequested": j.get("cancelRequested", False)}

    async def _version(project_id: str, rev: str) -> dict[str, Any]:
        """Resolve a mapping version inside a project; anything else is indistinguishable from absent."""
        try:
            v = await api.call("GET", f"/v1/mapping-versions/{_id(rev, 'mapping version')}")
            ok = v["projectId"] == _id(project_id, "project")
        except ToolError as e:
            raise ResourceNotFoundError(f"not found: {e}") from None
        if not ok:
            raise ResourceNotFoundError("not found: object not found")
        return dict(v)

    def _revoked(v: dict[str, Any]) -> list[str]:
        if not v.get("revokedAt"):
            return []
        return [f"- status: **REVOKED** by {v.get('revokedBy')}: {v.get('revokeReason')} (compile and bundle export are refused)"]

    @mcp.resource("contractlens://project/{project_id}/mapping/{rev}/summary", mime_type="text/markdown")
    async def mapping_summary(project_id: str, rev: str) -> str:
        """Human-readable summary of an immutable mapping version."""
        v = await _version(project_id, rev)
        return (
            f"# {v['mappingName']} (revision {v['revision']})\n\n- mapping version: `{v['id']}`\n- IR digest: `{v['irDigest']}`\n"
            f"- approved by: {v['approvedBy']}\n" + "".join(f"{x}\n" for x in _revoked(v)) + f"\n```yaml\n{v['text']}\n```\n"
        )

    @mcp.resource("contractlens://project/{project_id}/mapping/{rev}/evidence", mime_type="text/markdown")
    async def mapping_evidence(project_id: str, rev: str) -> str:
        """Latest verification evidence for a mapping version, including UNKNOWN results verbatim."""
        v = await _version(project_id, rev)
        jobs: list[dict[str, Any]] = []
        cursor = None
        while True:
            q = await api.call("GET", f"/v1/mapping-versions/{v['id']}/jobs" + (f"?cursor={cursor}" if cursor else ""))
            jobs.extend(q["items"])
            cursor = q.get("nextCursor")
            if not cursor:
                break
        # The list also holds compile jobs (and is ordered oldest first): only verification jobs are evidence.
        jobs = [j for j in jobs if j.get("kind") == "verification"]
        head = [f"# Evidence for `{v['id']}`", "", *_revoked(v)]
        if not jobs:
            return "\n".join(head + ([""] if len(head) > 2 else []) + ["No verification has run. Status: **not verified**."]) + "\n"
        j = jobs[-1]
        o = await api.call("GET", f"/v1/verification-jobs/{j['id']}/obligations")
        full = await api.call("GET", f"/v1/verification-jobs/{j['id']}")
        narrowed = ((full.get("result") or {}).get("report") or {}).get("narrowedScope") or []
        done = [x for x in jobs if x.get("state") == "succeeded"]
        lines = [
            *head,
            f"- job: `{j['id']}` ({o['state']})",
            f"- verdict: **{o.get('verdict')}**",
            f"- solver: {o.get('solver')}",
            *(
                [f"- latest completed verification: `{done[-1]['id']}` (verdict {done[-1].get('verdict')})"]
                if done and done[-1]["id"] != j["id"]
                else []
            ),
            "",
            "| obligation | status | empirical | detail |",
            "|---|---|---|---|",
        ]
        for ob in o.get("obligations") or []:
            emp = (ob.get("empirical") or {}).get("status", "")
            lines.append(f"| {ob['id']} | {ob['status']} | {emp} | {(ob.get('reason') or '').replace('|', '/')[:200]} |")
        if narrowed:
            lines += ["", "Proved only within a narrowed scope that the runtime does not enforce:"] + [f"- {n}" for n in narrowed]
        if o.get("assumptions"):
            lines += ["", "Assumptions:"] + [f"- {a}" for a in o["assumptions"]]
        return "\n".join(lines) + "\n"

    return mcp


class ApiTokenVerifier:
    """Accepts a bearer token iff the ContractLens API accepts it; the token is then forwarded."""

    def __init__(self, api: Api) -> None:
        self.api = api

    async def verify_token(self, token: str) -> AccessToken | None:
        async with httpx.AsyncClient(base_url=self.api.base_url, transport=self.api.transport, timeout=10) as c:
            r = await c.get("/v1/capabilities", headers={"authorization": f"Bearer {token}"})
        if r.status_code != 200:
            return None
        return AccessToken(token=token, client_id="contractlens", scopes=["contractlens"])


def main(argv: list[str] | None = None) -> None:
    p = argparse.ArgumentParser(prog="contractlens-mcp")
    p.add_argument("--api", default=os.environ.get("CONTRACTLENS_API_URL", "http://127.0.0.1:8080"))
    p.add_argument("--transport", choices=["stdio", "streamable-http"], default="stdio")
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8765)
    p.add_argument("--public-url", default=None, help="externally visible URL of this MCP server (HTTP transport)")
    a = p.parse_args(argv)
    if a.transport == "stdio":
        api = Api(a.api, os.environ.get("CONTRACTLENS_API_TOKEN"))
        build(api).run("stdio")
        return
    api = Api(a.api, None)
    url = a.public_url or f"http://{a.host}:{a.port}/mcp"
    auth = AuthSettings(issuer_url=a.api, resource_server_url=url, required_scopes=["contractlens"])
    build(api, auth, ApiTokenVerifier(api)).run("streamable-http", host=a.host, port=a.port)


if __name__ == "__main__":
    main()
