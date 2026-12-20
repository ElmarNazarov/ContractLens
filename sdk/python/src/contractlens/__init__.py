"""ContractLens Python SDK.

Logical versions, typed errors and proof states over the REST API (§9, §17.2). Job-creating
calls send an ``Idempotency-Key`` (generated if not given) so retries never duplicate work.
The enums, error codes and paths are checked against ``schemas/openapi.json`` by
``tests/test_openapi_conformance.py``.

    from contractlens import Client
    cl = Client("http://127.0.0.1:8080")
    job = cl.verify(version_id)
    result = cl.wait(job["id"])
    assert result.verdict in ("verified", "rejected", "inconclusive")
    if result.proved:  # verified, succeeded and not stale
        ...
"""

from __future__ import annotations

import time
import uuid
from collections.abc import Iterator
from dataclasses import dataclass, field
from typing import Any, Literal, cast
from urllib.parse import quote

import httpx

__version__ = "0.1.0"

Status = Literal["PROVED", "COUNTEREXAMPLE", "UNKNOWN", "NOT_APPLICABLE", "INVALID_DOMAIN"]
EmpiricalStatus = Literal["TESTED_PASS", "TESTED_FAIL"]
Verdict = Literal["verified", "rejected", "inconclusive"]
JobState = Literal["queued", "running", "succeeded", "failed", "cancelled"]
JobKind = Literal["verification", "compile", "drift", "bundle_replay"]

STATUSES: tuple[Status, ...] = ("PROVED", "COUNTEREXAMPLE", "UNKNOWN", "NOT_APPLICABLE", "INVALID_DOMAIN")
VERDICTS: tuple[Verdict, ...] = ("verified", "rejected", "inconclusive")
JOB_STATES: tuple[JobState, ...] = ("queued", "running", "succeeded", "failed", "cancelled")
JOB_KINDS: tuple[JobKind, ...] = ("verification", "compile", "drift", "bundle_replay")
TERMINAL: tuple[JobState, ...] = ("succeeded", "failed", "cancelled")


class ContractLensError(Exception):
    """An RFC 9457 problem returned by the API."""

    code: str = "INTERNAL_ERROR"

    def __init__(self, status: int, code: str, detail: str, request_id: str | None = None, errors: list[Any] | None = None) -> None:
        super().__init__(f"{code}: {detail}")
        self.status, self.code, self.detail, self.request_id, self.errors = status, code, detail, request_id, errors or []


class InvalidInput(ContractLensError): ...


class Unauthenticated(ContractLensError): ...


class NotFound(ContractLensError): ...


class PolicyDenied(ContractLensError): ...


class Conflict(ContractLensError): ...


class ApprovalRequired(ContractLensError): ...


class ResourceLimit(ContractLensError): ...


class Unsupported(ContractLensError): ...


class Inconclusive(ContractLensError): ...


class InternalError(ContractLensError): ...


# One class per Problem.code of the OpenAPI document; unknown codes raise the base class.
ERRORS: dict[str, type[ContractLensError]] = {
    "INVALID_INPUT": InvalidInput,
    "UNAUTHENTICATED": Unauthenticated,
    "NOT_FOUND": NotFound,
    "POLICY_DENIED": PolicyDenied,
    "CONFLICT": Conflict,
    "APPROVAL_REQUIRED": ApprovalRequired,
    "RESOURCE_LIMIT": ResourceLimit,
    "UNSUPPORTED": Unsupported,
    "INCONCLUSIVE": Inconclusive,
    "INTERNAL_ERROR": InternalError,
}


@dataclass(frozen=True)
class Empirical:
    """An empirical run for an UNKNOWN obligation: evidence, never a proof."""

    status: EmpiricalStatus
    samples: int
    seed: int
    witness: dict[str, Any] | None = None


@dataclass(frozen=True)
class Obligation:
    id: str
    status: Status
    reason: str | None
    empirical: Empirical | None
    witness: dict[str, Any] | None
    kind: str = ""
    # Proof scope: narrowings made by the proof profile and over-approximated constraints.
    narrowed: list[str] = field(default_factory=list)
    over_approximated: list[str] = field(default_factory=list)
    elapsed_ms: int = 0


@dataclass(frozen=True)
class Gate:
    """Whether a job may gate compilation and bundle export, and why not."""

    eligible: bool
    reason: str | None


@dataclass(frozen=True)
class JobResult:
    id: str
    kind: str
    state: str
    verdict: Verdict | None
    summary: dict[str, Any] | None
    obligations: list[Obligation] = field(default_factory=list)
    raw: dict[str, Any] = field(default_factory=dict)
    # Narrowings of the legal domain by the proof profile that PROVED results rely on; when
    # non-empty the verdict is "inconclusive": the proofs hold only within that subset.
    narrowed_scope: list[str] = field(default_factory=list)
    # The result no longer stands (drift, or another semantics, compiler or solver).
    stale: bool = False
    stale_reason: str | None = None
    gate: Gate | None = None
    # What the result is bound to (logical versions; §10: not transferable).
    version_ids: list[str] = field(default_factory=list)
    ir_digests: list[str] = field(default_factory=list)
    semantics: str | None = None
    compiler: str | None = None
    solver: dict[str, Any] | None = None
    profile: dict[str, Any] | None = None
    assumptions: list[str] = field(default_factory=list)
    error: dict[str, Any] | None = None

    @property
    def proved(self) -> bool:
        """True only for a succeeded, non-stale job whose every applicable obligation is PROVED
        (never for UNKNOWN, never for a result that drift or a toolchain change invalidated)."""
        return self.state == "succeeded" and self.verdict == "verified" and not self.stale

    def counterexamples(self) -> list[Obligation]:
        return [o for o in self.obligations if o.status == "COUNTEREXAMPLE"]


def _empirical(e: dict[str, Any] | None) -> Empirical | None:
    if not e:
        return None
    return Empirical(e["status"], int(e.get("samples", 0)), int(e.get("seed", 0)), e.get("witness"))


def _obligation(o: dict[str, Any]) -> Obligation:
    return Obligation(
        o["id"],
        o["status"],
        o.get("reason"),
        _empirical(o.get("empirical")),
        o.get("witness"),
        o.get("kind", ""),
        list(o.get("narrowed") or []),
        list(o.get("overApproximated") or []),
        int(o.get("elapsedMs") or 0),
    )


def _job(j: dict[str, Any]) -> JobResult:
    r = j.get("result") or {}
    report = r.get("report") or {}
    obs = [_obligation(o) for o in report.get("results", [])]
    # Servers before the computed view only stamped staleAt/staleReason on drift.
    stale = bool(j["stale"]) if "stale" in j else j.get("staleAt") is not None
    g = j.get("gate")
    inp = j.get("input") or {}
    versions = inp.get("versionIds") or ([inp["versionId"]] if inp.get("versionId") else [])
    return JobResult(
        j["id"],
        j["kind"],
        j["state"],
        r.get("verdict"),
        r.get("summary"),
        obs,
        j,
        list(report.get("narrowedScope") or []),
        stale,
        j.get("staleReason") if stale else None,
        Gate(bool(g["eligible"]), g.get("reason")) if isinstance(g, dict) else None,
        list(versions),
        list(report.get("irDigests") or []),
        report.get("semantics"),
        report.get("compiler"),
        report.get("solver"),
        report.get("profile"),
        list(report.get("assumptions") or []),
        j.get("error"),
    )


class Client:
    def __init__(
        self,
        base_url: str = "http://127.0.0.1:8080",
        token: str | None = None,
        *,
        timeout: float = 60,
        transport: httpx.BaseTransport | None = None,
    ) -> None:
        headers = {"user-agent": f"contractlens-python/{__version__}"}
        if token:
            headers["authorization"] = f"Bearer {token}"
        self._http = httpx.Client(base_url=base_url.rstrip("/"), headers=headers, timeout=timeout, transport=transport)

    def close(self) -> None:
        self._http.close()

    def __enter__(self) -> Client:
        return self

    def __exit__(self, *a: object) -> None:
        self.close()

    # -- transport
    def request(self, method: str, path: str, body: Any = None, *, idempotency_key: str | None = None, raw: bool = False) -> Any:
        h = {"idempotency-key": idempotency_key} if idempotency_key else {}
        r = self._http.request(method, path, json=body, headers=h)
        if r.status_code >= 400:
            try:
                p = r.json()
            except ValueError:
                p = None
            if not isinstance(p, dict):  # not a problem document, e.g. a proxy's own error page
                p = {"code": "INTERNAL_ERROR", "detail": r.text[:500]}
            code = p.get("code", "INTERNAL_ERROR")
            raise ERRORS.get(code, ContractLensError)(r.status_code, code, p.get("detail", ""), p.get("requestId"), p.get("errors"))
        return r.content if raw else r.json()

    def _get(self, path: str) -> dict[str, Any]:
        return cast(dict[str, Any], self.request("GET", path))

    def _post(self, path: str, body: Any = None, *, idempotency_key: str | None = None) -> dict[str, Any]:
        return cast(dict[str, Any], self.request("POST", path, body, idempotency_key=idempotency_key))

    def paginate(self, path: str, limit: int = 100) -> Iterator[dict[str, Any]]:
        cursor = None
        while True:
            sep = "&" if "?" in path else "?"
            page = self.request("GET", f"{path}{sep}limit={limit}" + (f"&cursor={quote(cursor, safe='')}" if cursor else ""))
            yield from page["items"]
            cursor = page.get("nextCursor")
            if not cursor:
                return

    # -- meta
    def capabilities(self) -> dict[str, Any]:
        return self._get("/v1/capabilities")

    def toolchains(self) -> dict[str, Any]:
        """Compiler, semantics and solver versions and the WASM runtime digest of the server."""
        return self._get("/v1/toolchains")

    # -- projects
    def create_project(self, name: str, *, idempotency_key: str | None = None) -> dict[str, Any]:
        return self._post("/v1/projects", {"name": name}, idempotency_key=idempotency_key)

    def projects(self) -> Iterator[dict[str, Any]]:
        return self.paginate("/v1/projects")

    def project(self, project_id: str) -> dict[str, Any]:
        return self._get(f"/v1/projects/{project_id}")

    # -- schemas (inspect)
    def add_schema(self, project_id: str, name: str, text: str, format: str | None = None) -> dict[str, Any]:
        return self._post(f"/v1/projects/{project_id}/schemas", {"name": name, "text": text, "format": format})

    def add_schema_revision(self, schema_id: str, text: str, format: str | None = None) -> dict[str, Any]:
        return self._post(f"/v1/schemas/{schema_id}/revisions", {"text": text, "format": format})

    def schemas(self, project_id: str) -> Iterator[dict[str, Any]]:
        return self.paginate(f"/v1/projects/{project_id}/schemas")

    def schema(self, schema_id: str) -> dict[str, Any]:
        return self._get(f"/v1/schemas/{schema_id}")

    def schema_revisions(self, schema_id: str) -> Iterator[dict[str, Any]]:
        return self.paginate(f"/v1/schemas/{schema_id}/revisions")

    def schema_revision(self, revision_id: str) -> dict[str, Any]:
        """A stored revision: canonical IR, digest, diagnostics and unsupported constructs."""
        return self._get(f"/v1/schema-revisions/{revision_id}")

    def schema_diagnostics(self, revision_id: str) -> dict[str, Any]:
        return self._get(f"/v1/schema-revisions/{revision_id}/diagnostics")

    def inspect_schema(self, schema_id: str) -> dict[str, Any]:
        """The schema's latest revision (canonical IR, digest, diagnostics, unsupported)."""
        s = self.schema(schema_id)
        return self.schema_revision(s["latestRevisionId"])

    def validate_schema(self, schema_id: str, text: str, format: str | None = None) -> dict[str, Any]:
        """Dry-run import of candidate text as a revision of this schema (nothing is stored)."""
        return self._post(f"/v1/schemas/{schema_id}/validate", {"text": text, "format": format})

    # -- mappings
    def add_mapping(self, project_id: str, text: str, name: str | None = None) -> dict[str, Any]:
        return self._post(f"/v1/projects/{project_id}/mappings", {"text": text, "name": name})

    def add_mapping_revision(self, mapping_id: str, text: str) -> dict[str, Any]:
        return self._post(f"/v1/mappings/{mapping_id}/revisions", {"text": text})

    def validate_mapping(self, mapping_id: str, text: str) -> dict[str, Any]:
        return self._post(f"/v1/mappings/{mapping_id}/validate", {"text": text})

    def suggest(self, mapping_id: str, source: str, target: str, *, use_model: bool = False) -> dict[str, Any]:
        """Draft a mapping (deterministic unless ``use_model`` and the project consented). The
        draft is untrusted, ``reviewRequired`` is always true and nothing is approved."""
        return self._post(f"/v1/mappings/{mapping_id}/suggestions", {"source": source, "target": target, "useModel": use_model})

    def approve(self, mapping_id: str, revision_id: str, note: str | None = None) -> dict[str, Any]:
        """Freeze a revision as an immutable mapping version (needs an approver role)."""
        return self._post(f"/v1/mappings/{mapping_id}/approve", {"revisionId": revision_id, "note": note})

    def versions(self, mapping_id: str) -> Iterator[dict[str, Any]]:
        """Immutable mapping versions (logical versions) of a mapping."""
        return self.paginate(f"/v1/mappings/{mapping_id}/versions")

    def version(self, version_id: str) -> dict[str, Any]:
        return self._get(f"/v1/mapping-versions/{version_id}")

    def version_jobs(self, version_id: str) -> Iterator[dict[str, Any]]:
        """Job summaries of a mapping version (with stale, staleReason and gate)."""
        return self.paginate(f"/v1/mapping-versions/{version_id}/jobs")

    def revoke(self, version_id: str, reason: str) -> dict[str, Any]:
        """Revoke an approval: no new verification, compilation or bundle from this version."""
        return self._post(f"/v1/mapping-versions/{version_id}/revoke", {"reason": reason})

    def audit_export(self, project_id: str) -> list[dict[str, Any]]:
        """The project's full audit trail, oldest first."""
        import json as _json

        text = bytes(self.request("GET", f"/v1/projects/{project_id}/audit/export", raw=True)).decode()
        return [_json.loads(line) for line in text.splitlines() if line]

    # -- plan, verify, compile, test
    def obligations(self, version_id: str) -> dict[str, Any]:
        """Plan: the obligations a verification of this version will check (no solving)."""
        return self._get(f"/v1/mapping-versions/{version_id}/obligations")

    def verify(
        self, version_id: str, *, samples: int | None = None, profile: dict[str, Any] | None = None, idempotency_key: str | None = None
    ) -> dict[str, Any]:
        body: dict[str, Any] = {}
        if samples is not None:
            body["samples"] = samples
        if profile is not None:
            body["profile"] = profile
        return self._post(
            f"/v1/mapping-versions/{version_id}/verification-jobs", body, idempotency_key=idempotency_key or str(uuid.uuid4())
        )

    def compile(self, version_id: str, targets: list[str] | None = None, *, idempotency_key: str | None = None) -> dict[str, Any]:
        body = {"targets": targets or ["wasm", "python", "typescript"]}
        return self._post(f"/v1/mapping-versions/{version_id}/compile", body, idempotency_key=idempotency_key or str(uuid.uuid4()))

    def test(self, version_id: str, fixtures: list[dict[str, Any]], samples: int = 300) -> dict[str, Any]:
        return self._post(f"/v1/mapping-versions/{version_id}/test", {"fixtures": fixtures, "samples": samples})

    # -- jobs
    def job(self, job_id: str) -> JobResult:
        return _job(self._get(f"/v1/verification-jobs/{job_id}"))

    def proof_scope(self, job_id: str) -> dict[str, Any]:
        """Per-obligation statuses with the semantics, compiler, solver, IR digests, versions,
        profile, assumptions and staleness the result is bound to."""
        return self._get(f"/v1/verification-jobs/{job_id}/obligations")

    def wait(self, job_id: str, *, timeout: float = 600, interval: float = 0.2) -> JobResult:
        """Poll a job until it reaches a terminal state."""
        deadline = time.monotonic() + timeout
        while True:
            j = self.job(job_id)
            if j.state in TERMINAL:
                return j
            if time.monotonic() > deadline:
                raise TimeoutError(f"job {job_id} is still {j.state}")
            time.sleep(interval)
            interval = min(interval * 1.5, 5)

    def cancel(self, job_id: str) -> dict[str, Any]:
        return self._post(f"/v1/verification-jobs/{job_id}/cancel")

    def witnesses(self, job_id: str) -> list[dict[str, Any]]:
        return list(self.request("GET", f"/v1/verification-jobs/{job_id}/witnesses")["items"])

    def artifacts(self, job_id: str) -> list[dict[str, Any]]:
        return list(self.request("GET", f"/v1/compilation-jobs/{job_id}/artifacts")["artifacts"])

    def download_artifact(self, job_id: str, index: int) -> bytes:
        return bytes(self.request("GET", f"/v1/compilation-jobs/{job_id}/artifacts/{index}", raw=True))

    # -- compose, drift, bundles
    def compose(self, project_id: str, name: str, stages: list[str], *, idempotency_key: str | None = None) -> dict[str, Any]:
        """Verify an ordered chain of mapping versions; returns the composition and its job."""
        return self._post(
            f"/v1/projects/{project_id}/compositions",
            {"name": name, "stages": stages},
            idempotency_key=idempotency_key or str(uuid.uuid4()),
        )

    def composition(self, composition_id: str) -> dict[str, Any]:
        return self._get(f"/v1/compositions/{composition_id}")

    def drift(self, project_id: str, from_revision_id: str, to_revision_id: str) -> dict[str, Any]:
        """Semantic diff of two schema revisions; affected mapping versions' proofs become stale."""
        return self._post(f"/v1/projects/{project_id}/drift-checks", {"fromRevisionId": from_revision_id, "toRevisionId": to_revision_id})

    def drift_results(self, drift_check_id: str) -> dict[str, Any]:
        return self._get(f"/v1/drift-checks/{drift_check_id}/results")

    def bundle(self, version_id: str) -> dict[str, Any]:
        return self._post(f"/v1/mapping-versions/{version_id}/bundle")

    def download_bundle(self, bundle_id: str) -> bytes:
        return bytes(self.request("GET", f"/v1/bundles/{bundle_id}/download", raw=True))

    def verify_bundle(self, bundle_id: str, *, replay: bool = False, trusted_keys: list[str] | None = None) -> dict[str, Any]:
        return self._post(f"/v1/bundles/{bundle_id}/verify", {"replay": replay, "trustedKeys": trusted_keys or []})


__all__ = [
    "Client",
    "JobResult",
    "Obligation",
    "Empirical",
    "Gate",
    "ContractLensError",
    "Status",
    "Verdict",
    "JobState",
    "JobKind",
    *[c.__name__ for c in ERRORS.values()],
]
