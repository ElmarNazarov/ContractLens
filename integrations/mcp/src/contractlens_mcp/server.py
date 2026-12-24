"""ContractLens MCP server.

A thin, typed bridge from MCP tools to the ContractLens REST API. All policy (project
scopes, roles, approval-before-compile, model opt-in) is enforced by the API, never by
tool hints. Tools never call external applications and never write to user repositories:
artifacts and bundles are returned as references and digests.

Every tool declares a typed result (an MCP ``outputSchema``) and returns exactly the declared
keys, so ``structuredContent`` and the JSON text fallback carry the same object. Lists are
capped by item count and serialized size; a capped list says so (``truncated``, ``total``,
``nextOffset``) and names the REST path that has the rest. Nothing is dropped silently.

Transports:
  * stdio (default): uses ``CONTRACTLENS_API_TOKEN`` (or none in personal mode).
  * streamable-http: every request needs a bearer token, verified against the API; the
    caller's own token is forwarded so server-side project scopes apply per caller. OAuth
    discovery and dynamic client registration are not offered: the token is a static,
    per-user ContractLens API token.
"""

from __future__ import annotations

import argparse
import contextvars
import hashlib
import inspect
import json
import os
import re
from collections.abc import Callable
from typing import Any, Literal, TypedDict
from urllib.parse import quote

import httpx
from mcp.server.auth.middleware.auth_context import get_access_token
from mcp.server.auth.provider import AccessToken
from mcp.server.auth.settings import AuthSettings
from mcp.server.mcpserver import MCPServer
from mcp.server.mcpserver.exceptions import ResourceNotFoundError, ToolError
from mcp_types import ToolAnnotations

MAX_ITEMS = 200
# Serialized size cap of the items of one list result (bytes of compact JSON).
MAX_BYTES = 512_000
MAX_TEXT = 1_000_000
ID = re.compile(r"^[a-z]{2,5}_[0-9a-f]{20}$")

READ = ToolAnnotations(read_only_hint=True, destructive_hint=False, idempotent_hint=True, open_world_hint=False)
JOB = ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=False, open_world_hint=False)
# May reach an external model provider (when use_model is set) and records an audit event.
SUGGEST = ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=False, open_world_hint=True)

_api_token: contextvars.ContextVar[str | None] = contextvars.ContextVar("api_token", default=None)

JobState = Literal["queued", "running", "succeeded", "failed", "cancelled"]
JobKind = Literal["verification", "compile", "drift", "bundle_replay"]
Verdict = Literal["verified", "rejected", "inconclusive"]
Status = Literal["PROVED", "COUNTEREXAMPLE", "UNKNOWN", "NOT_APPLICABLE", "INVALID_DOMAIN"]
EmpiricalStatus = Literal["TESTED_PASS", "TESTED_FAIL"]


# -- result types (the tools' outputSchema)


class ProjectRef(TypedDict):
    id: str
    name: str


class ProjectList(TypedDict):
    items: list[ProjectRef]
    nextCursor: str | None


class ObjectRef(TypedDict):
    id: str
    name: str
    latestRevisionId: str | None


class ProjectContents(TypedDict):
    schemas: list[ObjectRef]
    schemasNextCursor: str | None
    mappings: list[ObjectRef]
    mappingsNextCursor: str | None


class SchemaInspection(TypedDict):
    """A stored revision (dryRun false) or a dry-run import of candidate text (nothing stored)."""

    dryRun: bool
    valid: bool
    schema: str
    revisionId: str | None
    digest: str | None
    format: str | None
    entityNames: list[str]
    # Canonical IR per entity (stored revisions only; None when over the size cap: see ref).
    entities: dict[str, Any] | None
    diagnostics: list[Any]
    unsupported: list[Any]
    message: str | None
    truncated: bool
    ref: str | None


class Suggestion(TypedDict):
    """An untrusted draft: reviewRequired is always true; nothing is approved."""

    origin: Literal["deterministic", "model"]
    reviewRequired: bool
    draft: str
    suggestionId: str | None
    candidates: list[dict[str, Any]]
    questions: list[Any]
    typeCheck: dict[str, Any] | None


class MappingCheck(TypedDict):
    ok: bool
    irDigest: str | None
    diagnostics: list[Any]


class Plan(TypedDict):
    mappingVersionId: str
    mode: str
    irDigest: str
    obligations: list[str]
    assumptions: list[str]


class JobHandle(TypedDict):
    jobId: str
    state: JobState


class Gate(TypedDict):
    """Whether the job may gate compilation and bundle export, and why not."""

    eligible: bool
    reason: str | None


class JobError(TypedDict):
    code: str
    message: str


class JobStatus(TypedDict):
    jobId: str
    kind: JobKind
    state: JobState
    verdict: Verdict | None
    summary: dict[str, int] | None
    narrowedScope: list[str]
    # Read-only: the result no longer stands (drift, or another semantics, compiler or solver).
    # The verdict is never rewritten; a stale verified result is not gate-eligible.
    stale: bool
    staleReason: str | None
    gate: Gate
    error: JobError | None


class Page(TypedDict):
    """Paging fields of a capped list result."""

    total: int
    offset: int
    truncated: bool
    nextOffset: int | None
    ref: str


class WitnessItem(TypedDict):
    obligation: str
    source: Literal["solver", "empirical"]
    witness: dict[str, Any] | None


class Witnesses(Page):
    jobId: str
    items: list[WitnessItem]


class EmpiricalResult(TypedDict):
    status: EmpiricalStatus
    samples: int
    seed: int


class ObligationResult(TypedDict):
    id: str
    kind: str
    status: Status
    reason: str | None
    empirical: EmpiricalResult | None
    narrowed: list[str]
    overApproximated: list[str]


class SolverInfo(TypedDict):
    name: str
    version: str
    mode: str


class ProofScope(Page):
    """Exactly what a result is bound to: per-obligation statuses, versions, toolchain, profile."""

    jobId: str
    kind: JobKind
    state: JobState
    verdict: Verdict | None
    summary: dict[str, int] | None
    obligations: list[ObligationResult]
    assumptions: list[str]
    profile: dict[str, Any] | None
    solver: SolverInfo | None
    semantics: str | None
    compiler: str | None
    irDigests: list[str]
    versionIds: list[str]
    narrowedScope: list[str]
    stale: bool
    staleReason: str | None
    gate: Gate


class ArtifactRef(TypedDict):
    path: str
    target: str
    sha256: str
    size: int


class Artifacts(Page):
    jobId: str
    state: JobState
    artifacts: list[ArtifactRef]


class AffectedVersion(TypedDict):
    mappingVersionId: str
    mapping: str | None
    status: str
    staleProof: bool
    staleJobs: list[str]


class DriftResult(Page):
    id: str
    changes: list[dict[str, Any]]
    affectedMappingVersions: list[AffectedVersion]


class CompositionHandle(TypedDict):
    compositionId: str
    jobId: str
    warnings: list[str]


class BundleRef(TypedDict):
    bundleId: str
    sha256: str
    size: int
    signed: bool


class CancelResult(TypedDict):
    jobId: str
    state: JobState
    cancelRequested: bool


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
                p = None
            if not isinstance(p, dict):  # not a problem document, e.g. a proxy's own error page
                p = {"code": "INTERNAL_ERROR", "detail": r.text[:500]}
            raise ToolError(f"{p.get('code', r.status_code)}: {p.get('detail', '')}" + (f" {p['errors'][:5]}" if p.get("errors") else ""))
        return r.json()


def _id(v: str, what: str) -> str:
    if not ID.fullmatch(v):
        raise ToolError(f"INVALID_INPUT: {what} must be an opaque ContractLens id")
    return v


def _cursor(v: str | None) -> str:
    """The cursor query parameter. It comes from the caller, so it is escaped: it cannot add parameters."""
    return f"&cursor={quote(v, safe='')}" if v else ""


def _text(v: str) -> str:
    if len(v) > MAX_TEXT:
        raise ToolError("RESOURCE_LIMIT: text is too large")
    return v


def _size(v: Any) -> int:
    return len(json.dumps(v, separators=(",", ":"), default=str).encode())


def page[T](items: list[T], offset: int, ref: str, max_items: int = MAX_ITEMS, max_bytes: int = MAX_BYTES) -> tuple[list[T], Page]:
    """A slice of ``items`` from ``offset`` within the item and byte caps. At least one item is
    returned when any remain, so paging always progresses; the rest is reported, never dropped."""
    total = len(items)
    offset = max(0, min(offset, total))
    out: list[T] = []
    used = 0
    for it in items[offset : offset + max_items]:
        n = _size(it)
        if out and used + n > max_bytes:
            break
        out.append(it)
        used += n
    end = offset + len(out)
    more = end < total
    return out, Page(total=total, offset=offset, truncated=more or offset > 0, nextOffset=end if more else None, ref=ref)


def _gate(v: Any) -> Gate:
    if isinstance(v, dict):
        return Gate(eligible=bool(v.get("eligible")), reason=v.get("reason"))
    return Gate(eligible=False, reason="the server did not report gate eligibility")


def _stale(j: dict[str, Any]) -> tuple[bool, str | None]:
    # Servers before the computed view only stamped staleAt/staleReason on drift.
    stale = bool(j["stale"]) if "stale" in j else j.get("staleAt") is not None
    return stale, (j.get("staleReason") if stale else None)


def _summary(v: Any) -> dict[str, int] | None:
    return {str(k): int(n) for k, n in v.items()} if isinstance(v, dict) else None


def _error(v: Any) -> JobError | None:
    if not isinstance(v, dict):
        return None
    return JobError(code=str(v.get("code", "INTERNAL_ERROR")), message=str(v.get("message", "")))


def _obligation(o: dict[str, Any]) -> ObligationResult:
    e = o.get("empirical")
    emp = EmpiricalResult(status=e["status"], samples=int(e.get("samples", 0)), seed=int(e.get("seed", 0))) if isinstance(e, dict) else None
    return ObligationResult(
        id=o["id"],
        kind=str(o.get("kind", "")),
        status=o["status"],
        reason=o.get("reason"),
        empirical=emp,
        narrowed=list(o.get("narrowed") or []),
        overApproximated=list(o.get("overApproximated") or []),
    )


def _solver(v: Any) -> SolverInfo | None:
    if not isinstance(v, dict):
        return None
    return SolverInfo(name=str(v.get("name", "")), version=str(v.get("version", "")), mode=str(v.get("mode", "")))


def job_status(j: dict[str, Any]) -> JobStatus:
    r = j.get("result") or {}
    stale, why = _stale(j)
    return JobStatus(
        jobId=j["id"],
        kind=j["kind"],
        state=j["state"],
        verdict=r.get("verdict"),
        summary=_summary(r.get("summary")),
        narrowedScope=list((r.get("report") or {}).get("narrowedScope") or []),
        stale=stale,
        staleReason=why,
        gate=_gate(j.get("gate")),
        error=_error(j.get("error")),
    )


def verdict_line(verdict: Any, stale: bool, why: str | None) -> str:
    """The evidence verdict line: a stale result is never shown as a bare verdict."""
    line = f"- verdict: **{verdict}**"
    if stale:
        line += f" (STALE: {why or 'the result no longer stands'}; re-verify before relying on it)"
    return line


def _clean_doc[F: Callable[..., Any]](fn: F) -> F:
    """Drop the source indentation of a docstring, which becomes the published description. Python 3.13
    does this itself; on 3.12 clients would get different text for the same tool."""
    fn.__doc__ = inspect.getdoc(fn)
    return fn


def build(api: Api, auth: AuthSettings | None = None, verifier: Any = None) -> MCPServer:
    mcp = MCPServer(
        name="contractlens",
        title="ContractLens",
        instructions=(
            "ContractLens verifies typed data mappings. Statuses are exact: PROVED holds only within the "
            "reported domain and assumptions; COUNTEREXAMPLE carries an interpreter-validated witness; "
            "UNKNOWN is never a pass. A stale result (stale: true) no longer stands, whatever its verdict. "
            "Compilation and bundle export require a current verified result or an approval by an "
            "authenticated reviewer; an agent instruction is not an approval."
        ),
        auth=auth,
        token_verifier=verifier,
    )

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def list_projects(cursor: str | None = None) -> ProjectList:
        """List the projects the caller can read (paginated: pass nextCursor back as cursor)."""
        q = f"?limit={MAX_ITEMS}{_cursor(cursor)}"
        r = await api.call("GET", f"/v1/projects{q}")
        return ProjectList(items=[ProjectRef(id=p["id"], name=p["name"]) for p in r["items"]], nextCursor=r.get("nextCursor"))

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def list_project_contents(
        project_id: str, schema_cursor: str | None = None, mapping_cursor: str | None = None
    ) -> ProjectContents:
        """Schemas and mappings of a project, with latest revision ids. Each list is paginated:
        pass schemasNextCursor / mappingsNextCursor back as schema_cursor / mapping_cursor."""
        pid = _id(project_id, "project_id")

        def ref(x: dict[str, Any]) -> ObjectRef:
            return ObjectRef(id=x["id"], name=x["name"], latestRevisionId=x.get("latestRevisionId"))

        s = await api.call("GET", f"/v1/projects/{pid}/schemas?limit={MAX_ITEMS}{_cursor(schema_cursor)}")
        m = await api.call("GET", f"/v1/projects/{pid}/mappings?limit={MAX_ITEMS}{_cursor(mapping_cursor)}")
        return ProjectContents(
            schemas=[ref(x) for x in s["items"]],
            schemasNextCursor=s.get("nextCursor"),
            mappings=[ref(x) for x in m["items"]],
            mappingsNextCursor=m.get("nextCursor"),
        )

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def inspect_schema(schema_id: str, text: str | None = None, format: str | None = None) -> SchemaInspection:
        """Inspect a schema's latest revision, or dry-run import a candidate text against it (nothing is stored)."""
        sid = _id(schema_id, "schema_id")
        s = await api.call("GET", f"/v1/schemas/{sid}")
        if text is not None:
            d = await api.call("POST", f"/v1/schemas/{sid}/validate", {"text": _text(text), "format": format})
            return SchemaInspection(
                dryRun=True,
                valid=bool(d.get("valid")),
                schema=s["name"],
                revisionId=None,
                digest=d.get("digest"),
                format=format,
                entityNames=[str(e) for e in d.get("entities") or []],
                entities=None,
                diagnostics=list(d.get("diagnostics") or []),
                unsupported=list(d.get("unsupported") or []),
                message=d.get("message"),
                truncated=False,
                ref=None,
            )
        rev = await api.call("GET", f"/v1/schema-revisions/{s['latestRevisionId']}")
        entities = rev["ir"]["entities"]
        big = _size(entities) > MAX_BYTES
        return SchemaInspection(
            dryRun=False,
            valid=True,
            schema=s["name"],
            revisionId=rev["id"],
            digest=rev["digest"],
            format=rev["format"],
            entityNames=sorted(entities),
            entities=None if big else entities,
            diagnostics=list(rev.get("diagnostics") or []),
            unsupported=list(rev.get("unsupported") or []),
            message="the canonical IR exceeds the result size cap; read it from ref" if big else None,
            truncated=big,
            ref=f"/v1/schema-revisions/{rev['id']}",
        )

    @mcp.tool(annotations=SUGGEST)
    @_clean_doc
    async def suggest_mapping(mapping_id: str, source: str, target: str, use_model: bool = False) -> Suggestion:
        """Suggest a mapping: typed candidates (DSL AST, origin, rank, evidence, source refs, type check),
        questions and a draft projected from the selected candidates. Nothing is stored; drafts are
        untrusted and need human review and approval.

        With use_model=true the redacted schema structure and the deterministic candidates are sent to
        the AI worker (only if the server enables one, the project's aiConsent covers the provider's
        locality and the daily budget allows); the model may re-rank and add, never remove, and every
        attempt is audited.
        """
        mid = _id(mapping_id, "mapping_id")
        r = await api.call("POST", f"/v1/mappings/{mid}/suggestions", {"source": source, "target": target, "useModel": use_model})
        return Suggestion(
            origin="model" if r.get("origin") == "model" else "deterministic",
            reviewRequired=True,
            draft=str(r.get("draft", "")),
            suggestionId=r.get("suggestionId"),
            candidates=list(r.get("candidates") or []),
            questions=list(r.get("questions") or []),
            typeCheck=r.get("typeCheck"),
        )

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def validate_mapping(mapping_id: str, text: str) -> MappingCheck:
        """Parse and type-check mapping text against the project's schemas (nothing is stored)."""
        mid = _id(mapping_id, "mapping_id")
        r = await api.call("POST", f"/v1/mappings/{mid}/validate", {"text": _text(text)})
        return MappingCheck(ok=bool(r["ok"]), irDigest=r.get("irDigest"), diagnostics=list(r.get("diagnostics") or []))

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def generate_obligations(mapping_version_id: str) -> Plan:
        """List the proof obligations a verification of this immutable mapping version will check."""
        vid = _id(mapping_version_id, "mapping_version_id")
        r = await api.call("GET", f"/v1/mapping-versions/{vid}/obligations")
        return Plan(
            mappingVersionId=r["mappingVersionId"],
            mode=str(r["mode"]),
            irDigest=r["irDigest"],
            obligations=list(r["obligations"]),
            assumptions=list(r.get("assumptions") or []),
        )

    @mcp.tool(annotations=JOB)
    @_clean_doc
    async def verify_mapping(mapping_version_id: str, samples: int = 2000, idempotency_key: str | None = None) -> JobHandle:
        """Start a verification job (bounded, isolated solver). Returns a job handle; poll get_job.
        The same idempotency_key returns the same job."""
        vid = _id(mapping_version_id, "mapping_version_id")
        j = await api.call(
            "POST", f"/v1/mapping-versions/{vid}/verification-jobs", {"samples": max(0, min(samples, 20000))}, idempotency_key
        )
        return JobHandle(jobId=j["id"], state=j["state"])

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def get_job(job_id: str) -> JobStatus:
        """State and verdict of a verification or compilation job. stale=true means the result no
        longer stands (schema drift, or another semantics, compiler or solver): its verdict is kept
        as recorded but it cannot gate compilation (gate.eligible false). A non-empty narrowedScope
        lists the narrowings of the legal domain the proofs rely on (verdict inconclusive)."""
        return job_status(await api.call("GET", f"/v1/verification-jobs/{_id(job_id, 'job_id')}"))

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def get_counterexamples(job_id: str, offset: int = 0) -> Witnesses:
        """Interpreter-validated witnesses (solver) and empirical failures, labelled separately.
        Capped: when truncated, call again with offset=nextOffset (or read ref)."""
        jid = _id(job_id, "job_id")
        r = await api.call("GET", f"/v1/verification-jobs/{jid}/witnesses")
        items = [WitnessItem(obligation=w["obligation"], source=w["source"], witness=w.get("witness")) for w in r["items"]]
        out, pg = page(items, offset, f"/v1/verification-jobs/{jid}/witnesses")
        return Witnesses(jobId=jid, items=out, **pg)

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def get_proof_scope(job_id: str, offset: int = 0) -> ProofScope:
        """Exact scope of a result: per-obligation status, domain assumptions, profile, solver,
        semantics, compiler, IR digests and mapping versions it is bound to, and whether it is
        stale. Obligations are capped: when truncated, call again with offset=nextOffset."""
        jid = _id(job_id, "job_id")
        r = await api.call("GET", f"/v1/verification-jobs/{jid}/obligations")
        obs, pg = page([_obligation(o) for o in r.get("obligations") or []], offset, f"/v1/verification-jobs/{jid}/obligations")
        stale, why = _stale(r)
        return ProofScope(
            jobId=r["jobId"],
            kind=r["kind"],
            state=r["state"],
            verdict=r.get("verdict"),
            summary=_summary(r.get("summary")),
            obligations=obs,
            assumptions=list(r.get("assumptions") or []),
            profile=r.get("profile"),
            solver=_solver(r.get("solver")),
            semantics=r.get("semantics"),
            compiler=r.get("compiler"),
            irDigests=list(r.get("irDigests") or []),
            versionIds=list(r.get("versionIds") or []),
            narrowedScope=list(r.get("narrowedScope") or []),
            stale=stale,
            staleReason=why,
            gate=_gate(r.get("gate")),
            **pg,
        )

    @mcp.tool(annotations=JOB)
    @_clean_doc
    async def compile_adapter(
        mapping_version_id: str, targets: list[Literal["wasm", "python", "typescript"]] | None = None, idempotency_key: str | None = None
    ) -> JobHandle:
        """Start a compile job for a verified mapping version. Unverified or stale versions are refused by policy."""
        vid = _id(mapping_version_id, "mapping_version_id")
        j = await api.call(
            "POST", f"/v1/mapping-versions/{vid}/compile", {"targets": targets or ["wasm", "python", "typescript"]}, idempotency_key
        )
        return JobHandle(jobId=j["id"], state=j["state"])

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def get_artifacts(job_id: str, offset: int = 0) -> Artifacts:
        """Artifact references (path, target, sha256, size) of a finished compile job; bytes are
        downloaded from the REST API, never through MCP."""
        jid = _id(job_id, "job_id")
        r = await api.call("GET", f"/v1/compilation-jobs/{jid}/artifacts")
        arts = [
            ArtifactRef(path=a["path"], target=str(a.get("target", "other")), sha256=a["sha256"], size=int(a.get("size", 0)))
            for a in r.get("artifacts") or []
        ]
        out, pg = page(arts, offset, f"/v1/compilation-jobs/{jid}/artifacts")
        return Artifacts(jobId=jid, state=r["state"], artifacts=out, **pg)

    def drift_result(d: dict[str, Any], offset: int) -> DriftResult:
        changes, pg = page(list(d["diff"]["changes"]), offset, f"/v1/drift-checks/{d['id']}/results")
        affected = [
            AffectedVersion(
                mappingVersionId=a["mappingVersionId"],
                mapping=a.get("mapping"),
                status=str(a.get("status", "")),
                staleProof=bool(a.get("staleProof")),
                staleJobs=list(a.get("staleJobs") or []),
            )
            for a in d["affectedMappingVersions"]
        ]
        return DriftResult(id=d["id"], changes=changes, affectedMappingVersions=affected, **pg)

    @mcp.tool(annotations=JOB)
    @_clean_doc
    async def check_drift(project_id: str, from_revision_id: str, to_revision_id: str) -> DriftResult:
        """Compare two schema revisions and list mapping versions whose proofs become stale or break.
        Changes are capped: when truncated, page with get_drift_check(id, offset=nextOffset)."""
        pid = _id(project_id, "project_id")
        d = await api.call(
            "POST",
            f"/v1/projects/{pid}/drift-checks",
            {"fromRevisionId": _id(from_revision_id, "from_revision_id"), "toRevisionId": _id(to_revision_id, "to_revision_id")},
        )
        return drift_result(d, 0)

    @mcp.tool(annotations=READ)
    @_clean_doc
    async def get_drift_check(drift_check_id: str, offset: int = 0) -> DriftResult:
        """A stored drift check, with its changes from offset (read-only; nothing is re-run)."""
        d = await api.call("GET", f"/v1/drift-checks/{_id(drift_check_id, 'drift_check_id')}/results")
        return drift_result(d, offset)

    @mcp.tool(annotations=JOB)
    @_clean_doc
    async def compose_contracts(project_id: str, name: str, stages: list[str], idempotency_key: str | None = None) -> CompositionHandle:
        """Verify an ordered chain of mapping versions end to end. Returns the composition and its job."""
        pid = _id(project_id, "project_id")
        r = await api.call(
            "POST", f"/v1/projects/{pid}/compositions", {"name": name, "stages": [_id(s, "stage") for s in stages]}, idempotency_key
        )
        return CompositionHandle(
            compositionId=r["composition"]["id"], jobId=r["job"]["id"], warnings=list(r["composition"].get("warnings") or [])
        )

    @mcp.tool(annotations=JOB)
    @_clean_doc
    async def export_contract_bundle(mapping_version_id: str) -> BundleRef:
        """Export a signed evidence bundle for a verified mapping version. Returns its id and digest, not bytes."""
        b = await api.call("POST", f"/v1/mapping-versions/{_id(mapping_version_id, 'mapping_version_id')}/bundle")
        return BundleRef(bundleId=b["id"], sha256=b["sha256"], size=int(b["size"]), signed=bool(b["signed"]))

    @mcp.tool(annotations=ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=True, open_world_hint=False))
    @_clean_doc
    async def cancel_job(job_id: str) -> CancelResult:
        """Request cancellation of a queued or running job (idempotent)."""
        j = await api.call("POST", f"/v1/verification-jobs/{_id(job_id, 'job_id')}/cancel")
        return CancelResult(jobId=j["id"], state=j["state"], cancelRequested=bool(j.get("cancelRequested", False)))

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
    @_clean_doc
    async def mapping_summary(project_id: str, rev: str) -> str:
        """Human-readable summary of an immutable mapping version."""
        v = await _version(project_id, rev)
        return (
            f"# {v['mappingName']} (revision {v['revision']})\n\n- mapping version: `{v['id']}`\n- IR digest: `{v['irDigest']}`\n"
            f"- approved by: {v['approvedBy']}\n" + "".join(f"{x}\n" for x in _revoked(v)) + f"\n```yaml\n{v['text']}\n```\n"
        )

    @mcp.resource("contractlens://project/{project_id}/mapping/{rev}/evidence", mime_type="text/markdown")
    @_clean_doc
    async def mapping_evidence(project_id: str, rev: str) -> str:
        """Latest verification evidence for a mapping version, including UNKNOWN results verbatim
        and STALE next to the verdict of a result that no longer stands."""
        v = await _version(project_id, rev)
        jobs: list[dict[str, Any]] = []
        cursor = None
        while True:
            q = await api.call("GET", f"/v1/mapping-versions/{v['id']}/jobs?limit={MAX_ITEMS}{_cursor(cursor)}")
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
        stale, why = _stale(full)
        done = [x for x in jobs if x.get("state") == "succeeded"]
        lines = [
            *head,
            f"- job: `{j['id']}` ({o['state']})",
            verdict_line(o.get("verdict"), stale, why),
            f"- solver: {o.get('solver')}",
            *(
                [
                    f"- latest completed verification: `{done[-1]['id']}` (verdict {done[-1].get('verdict')}"
                    + (", STALE)" if done[-1].get("stale") else ")")
                ]
                if done and done[-1]["id"] != j["id"]
                else []
            ),
            "",
            "| obligation | status | empirical | detail |",
            "|---|---|---|---|",
        ]
        obligations = o.get("obligations") or []
        for ob in obligations[:MAX_ITEMS]:
            emp = (ob.get("empirical") or {}).get("status", "")
            lines.append(f"| {ob['id']} | {ob['status']} | {emp} | {(ob.get('reason') or '').replace('|', '/')[:200]} |")
        if len(obligations) > MAX_ITEMS:
            lines += ["", f"{len(obligations) - MAX_ITEMS} more obligations: GET /v1/verification-jobs/{j['id']}/obligations"]
        if narrowed:
            lines += ["", "Proved only within a narrowed scope that the runtime does not enforce:"] + [f"- {n}" for n in narrowed]
        if o.get("assumptions"):
            lines += ["", "Assumptions:"] + [f"- {a}" for a in o["assumptions"]]
        return "\n".join(lines) + "\n"

    return mcp


class ApiTokenVerifier:
    """Accepts a bearer token iff the ContractLens API accepts it; the token is then forwarded.

    An API that cannot be asked accepts nothing. The token's digest is the session principal, so an
    MCP session can only be continued with the token that opened it.
    """

    def __init__(self, api: Api) -> None:
        self.api = api

    async def verify_token(self, token: str) -> AccessToken | None:
        if not token.isascii() or not token.isprintable():
            return None  # cannot be a header value, so the API never issued it
        try:
            async with httpx.AsyncClient(base_url=self.api.base_url, transport=self.api.transport, timeout=10) as c:
                r = await c.get("/v1/capabilities", headers={"authorization": f"Bearer {token}"})
        except httpx.HTTPError:
            return None
        if r.status_code != 200:
            return None
        subject = hashlib.sha256(token.encode()).hexdigest()
        return AccessToken(token=token, client_id="contractlens", scopes=["contractlens"], subject=subject)


def http_auth(api_url: str) -> AuthSettings:
    """Bearer-token auth for the HTTP transport without OAuth discovery.

    ``issuer_url`` is a required field of the SDK's settings but is not advertised: with no
    ``resource_server_url`` no protected-resource metadata is served and 401 answers carry no
    discovery hint, because the ContractLens API is not an OAuth authorization server.
    """
    return AuthSettings.model_validate({"issuer_url": api_url, "resource_server_url": None, "required_scopes": ["contractlens"]})


def parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="contractlens-mcp")
    p.add_argument("--api", default=os.environ.get("CONTRACTLENS_API_URL", "http://127.0.0.1:8080"))
    p.add_argument("--transport", choices=["stdio", "streamable-http"], default="stdio")
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8765)
    p.add_argument("--public-url", default=None, help="accepted for compatibility and ignored: no OAuth metadata is served")
    return p


def main(argv: list[str] | None = None) -> None:
    a = parser().parse_args(argv)
    if a.transport == "stdio":
        api = Api(a.api, os.environ.get("CONTRACTLENS_API_TOKEN"))
        build(api).run("stdio")
        return
    api = Api(a.api, None)
    build(api, http_auth(a.api), ApiTokenVerifier(api)).run("streamable-http", host=a.host, port=a.port)


if __name__ == "__main__":
    main()
