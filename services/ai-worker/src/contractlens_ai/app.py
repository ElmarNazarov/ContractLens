"""FastAPI suggestion and repair worker (CL-FR-09, CL-FR-27, CL-FR-34, CL-NFR-14).

The provider is **off** unless ``CONTRACTLENS_AI_PROVIDER`` is set:
  * ``heuristic`` - offline, no model: passes the API's deterministic candidates through in
    their order (useful for air-gapped setups and smoke tests); proposes no repairs;
  * ``openai-compatible`` - a chat-completions endpoint (``CONTRACTLENS_AI_BASE_URL``,
    ``CONTRACTLENS_AI_MODEL``; the key is read only from the file ``CONTRACTLENS_AI_KEY_FILE``).

Locality: a provider is *local* when its base URL names a loopback, private or link-local
address, ``localhost``, a single-label or cluster-internal host (``.svc``, ``.cluster.local``,
``.internal``, ``.local``, ``.localhost``) or a host listed in ``CONTRACTLENS_AI_LOCAL_HOSTS``
(comma-separated). Any other endpoint is *external*: the worker refuses it unless the operator
sets ``CONTRACTLENS_AI_ALLOW_EXTERNAL=1`` **and** the request's policy (the project's consent)
allows an external provider. ``/health`` reports the provider and its locality.

The worker has no tools and no solver authority. It receives redacted structure (the API
redacts first and the worker redacts again), the API's deterministic candidates and the
evidence a candidate may cite; it returns a re-ranking, extra candidates as DSL AST, questions
and repair candidates as structured patches. Model output is screened here (allowed DSL
operations, field paths of the redacted source, target fields, offered evidence only) and
type-checked again by the API, which renders the draft. A human reviews and approves.
Requests are authenticated with a shared token (``CONTRACTLENS_AI_TOKEN_FILE``) when configured;
a configured but empty token file refuses every request instead of turning authentication off.
Nothing of a request or a prompt is logged: only counts and outcomes.
"""

from __future__ import annotations

import argparse
import hmac
import ipaddress
import json
import logging
import math
import os
import re
from typing import Any, Literal
from urllib.parse import urlsplit

import httpx
import yaml
from fastapi import Depends, FastAPI, Header, HTTPException, Request
from pydantic import BaseModel, ConfigDict, Field, ValidationError

from .redact import Redactor, RedactionError

log = logging.getLogger("contractlens_ai")

MAX_DRAFT = 64 * 1024
MAX_EXPR = 16 * 1024
MAX_EXPR_DEPTH = 32
# The DSL operations (crates/core/src/dsl.rs Expr). Operations that declare loss (`filter`,
# `fold`) are part of the DSL but a model may not propose them: declaring loss weakens the
# contract and needs an explicit, reviewed change.
ALLOWED_OPS = {
    "field",
    "complement",
    "item",
    "acc",
    "get",
    "lit",
    "record",
    "vector",
    "map_enum",
    "if",
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "and",
    "or",
    "not",
    "is_missing",
    "is_null",
    "is_present",
    "coalesce",
    "add",
    "sub",
    "mul",
    "neg",
    "exact_minor_units",
    "from_minor_units",
    "rescale",
    "scale_ratio",
    "cast_exact",
    "concat",
    "parse_int",
    "to_string",
    "ts_date",
    "len",
    "index",
    "vmap",
    "split",
    "filter",
    "fold",
}
LOSS_OPS = {"filter", "fold"}
# Top-level keys of a mapping document (crates/core/src/dsl.rs MappingSpec).
SPEC_KEYS = {
    "apiVersion",
    "name",
    "description",
    "source",
    "target",
    "mode",
    "domain",
    "targetDomain",
    "preserve",
    "invariants",
    "mapping",
    "inverse",
    "complement",
    "lossPolicy",
}
# Keys whose presence in a model document or patch can weaken the contract (the API decides).
WEAKENING_KEYS = {"domain", "targetDomain", "complement", "lossPolicy", "mode", "preserve"}
PATCH_KEYS = {"mapping", "inverse", "preserve", "domain", "targetDomain", "lossPolicy", "complement", "mode"}
CLUSTER_SUFFIXES = (".svc", ".cluster.local", ".internal", ".local", ".localhost")
NUMERIC_HOST = re.compile(r"\d+|0x[0-9a-f]*")


class Side(BaseModel):
    model_config = ConfigDict(extra="forbid")
    ref: str = Field(max_length=200)
    type: dict[str, Any]


class Evidence(BaseModel):
    model_config = ConfigDict(extra="forbid")
    kind: Literal["source_field", "target_field", "annotation", "rule"]
    ref: str = Field(max_length=300)


class Question(BaseModel):
    model_config = ConfigDict(extra="forbid")
    about: str = Field(default="", max_length=200)
    text: str = Field(max_length=2000)


class Policy(BaseModel):
    model_config = ConfigDict(extra="forbid")
    allowExternal: bool = False


class Offered(BaseModel):
    """A deterministic candidate the API computed (the model may only re-rank it)."""

    model_config = ConfigDict(extra="forbid")
    id: str = Field(max_length=20)
    target: str = Field(max_length=200)
    source: str = Field(default="", max_length=400)
    expr: dict[str, Any]
    rank: int = Field(ge=0)
    exact: bool = False
    rationale: str = Field(default="", max_length=2000)
    evidence: list[Evidence] = Field(default_factory=list, max_length=50)


class SuggestRequest(BaseModel):
    model_config = ConfigDict(extra="forbid")
    source: Side
    target: Side
    candidates: list[Offered] = Field(default_factory=list, max_length=5000)
    evidence: list[Evidence] = Field(default_factory=list, max_length=20000)
    questions: list[Question] = Field(default_factory=list, max_length=2000)
    policy: Policy = Field(default_factory=Policy)


class Ranked(BaseModel):
    id: str
    rank: int
    confidence: float | None = None


class ModelCandidate(BaseModel):
    target: str
    expr: dict[str, Any]
    origin: Literal["model"] = "model"
    evidence: list[Evidence] = Field(default_factory=list)
    confidence: float | None = None
    rationale: str = ""
    rank: int | None = None


class Rejected(BaseModel):
    target: str | None = None
    reason: str


class SuggestResponse(BaseModel):
    provider: str
    locality: Literal["local", "external"]
    model: str | None = None
    redactions: int
    reviewRequired: Literal[True] = True
    ranking: list[Ranked] = Field(default_factory=list)
    candidates: list[ModelCandidate] = Field(default_factory=list)
    questions: list[Question] = Field(default_factory=list)
    rejected: list[Rejected] = Field(default_factory=list)
    notes: list[str] = Field(default_factory=list)
    # Only when a model answered with a whole mapping document instead of candidates: the API
    # compares its scope with the request and flags contract-weakening declarations.
    draft: str | None = None


class Obligation(BaseModel):
    model_config = ConfigDict(extra="forbid")
    id: str = Field(max_length=300)
    kind: str = Field(max_length=100)
    status: str = Field(max_length=40)
    reason: str | None = Field(default=None, max_length=1000)


class WitnessError(BaseModel):
    model_config = ConfigDict(extra="forbid")
    code: str | None = Field(default=None, max_length=40)
    at: str | None = Field(default=None, max_length=300)


class WitnessShape(BaseModel):
    """The shape of a validated witness. There is deliberately no field for values."""

    model_config = ConfigDict(extra="forbid")
    inputs: int = Field(ge=0, le=2)
    paths: list[str] = Field(default_factory=list, max_length=2000)
    kinds: dict[str, str] = Field(default_factory=dict)
    absent: list[str] = Field(default_factory=list, max_length=2000)
    differs: list[str] = Field(default_factory=list, max_length=2000)
    error: WitnessError | None = None


class OfferedRepair(BaseModel):
    model_config = ConfigDict(extra="forbid")
    kind: str = Field(max_length=100)
    summary: str = Field(max_length=2000)
    weakensContract: bool
    reviewerRole: Literal["none", "domain_reviewer", "target_schema_owner"]


class RepairRequest(BaseModel):
    model_config = ConfigDict(extra="forbid")
    obligation: Obligation
    source: Side
    target: Side
    mode: str = Field(max_length=40)
    mapping: dict[str, Any]
    witnessShape: WitnessShape | None = None
    repairs: list[OfferedRepair] = Field(default_factory=list, max_length=50)
    evidence: list[Evidence] = Field(default_factory=list, max_length=20000)
    policy: Policy = Field(default_factory=Policy)


class RepairCandidate(BaseModel):
    patch: dict[str, Any]
    summary: str
    weakensContract: bool = False
    reviewerRole: Literal["none", "domain_reviewer", "target_schema_owner"] = "none"
    questions: list[Question] = Field(default_factory=list)
    origin: Literal["model"] = "model"
    evidence: list[Evidence] = Field(default_factory=list)


class RepairResponse(BaseModel):
    provider: str
    locality: Literal["local", "external"]
    model: str | None = None
    redactions: int
    reviewRequired: Literal[True] = True
    candidates: list[RepairCandidate] = Field(default_factory=list)
    questions: list[Question] = Field(default_factory=list)
    rejected: list[Rejected] = Field(default_factory=list)
    notes: list[str] = Field(default_factory=list)


def _read(path: str | None) -> str | None:
    if not path:
        return None
    with open(path, encoding="utf-8") as f:
        return f.read().strip() or None


def _settings() -> dict[str, Any]:
    return {
        "provider": os.environ.get("CONTRACTLENS_AI_PROVIDER") or None,
        "base_url": os.environ.get("CONTRACTLENS_AI_BASE_URL"),
        "model": os.environ.get("CONTRACTLENS_AI_MODEL"),
        # Credentials come from files only, never from environment values.
        "key": _read(os.environ.get("CONTRACTLENS_AI_KEY_FILE")),
        "token": _read(os.environ.get("CONTRACTLENS_AI_TOKEN_FILE")),
        "auth_required": bool(os.environ.get("CONTRACTLENS_AI_TOKEN_FILE")),
        "allow_external": os.environ.get("CONTRACTLENS_AI_ALLOW_EXTERNAL") == "1",
        "local_hosts": {h.strip().lower() for h in os.environ.get("CONTRACTLENS_AI_LOCAL_HOSTS", "").split(",") if h.strip()},
        "json_mode": os.environ.get("CONTRACTLENS_AI_JSON_MODE", "1") != "0",
    }


def locality(cfg: dict[str, Any]) -> Literal["local", "external"]:
    """Where the configured provider runs; anything not provably inside the deployment is external."""
    if cfg["provider"] == "heuristic":
        return "local"
    host = (urlsplit(cfg["base_url"] or "").hostname or "").lower().rstrip(".")
    if not host:
        return "external"
    if host in cfg["local_hosts"]:
        return "local"
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        if NUMERIC_HOST.fullmatch(host):
            return "external"  # resolvers read it as an IPv4 address, so it is not a host name
        if host == "localhost" or "." not in host or host.endswith(CLUSTER_SUFFIXES):
            return "local"
        return "external"
    return "local" if (ip.is_loopback or ip.is_private or ip.is_link_local) else "external"


def _paths(ty: dict[str, Any], prefix: str = "") -> set[str]:
    """Dotted field paths of a (redacted) record type, nested records included."""
    out: set[str] = set()
    for f in ty.get("fields", []) if ty.get("kind") == "record" else []:
        p = f"{prefix}{f['name']}"
        out.add(p)
        out |= _paths(f.get("type") or {}, p + ".")
    return out


def validate_expr(e: Any, fields: set[str] | None, depth: int = 0) -> None:
    """Screen a DSL expression: allowed operations, no loss declarations, field paths that
    exist in the (redacted) source, typed casts. The API type-checks again: this is defence
    in depth only."""
    if depth > MAX_EXPR_DEPTH:
        raise ValueError("expression too deep")
    if isinstance(e, dict):
        op = e.get("op")
        if op is not None:
            if not isinstance(op, str) or op not in ALLOWED_OPS:
                raise ValueError(f"operation '{op}' is not part of the DSL")
            if op in LOSS_OPS:
                raise ValueError(f"operation '{op}' declares loss, which a model may not propose")
            if op == "field":
                path = e.get("path")
                if not isinstance(path, str):
                    raise ValueError("field needs a path")
                if fields is not None and path not in fields:
                    raise ValueError(f"field path '{path}' does not exist in the source")
            if op == "cast_exact" and not (isinstance(e.get("to"), dict) and isinstance(e["to"].get("kind"), str)):
                raise ValueError("cast_exact needs a target type object {kind: ...}")
        for k, v in e.items():
            # Literal values and enum case tables are data, not expressions.
            if (op == "lit" and k == "value") or (op == "map_enum" and k == "cases") or (op == "cast_exact" and k == "to"):
                continue
            validate_expr(v, fields, depth + 1)
    elif isinstance(e, list):
        for v in e:
            validate_expr(v, fields, depth + 1)


class _DraftLoader(yaml.SafeLoader):
    """Refuses aliases: a small document with nested aliases expands exponentially when it is walked."""

    def compose_node(self, parent: yaml.Node | None, index: int) -> yaml.Node | None:
        if self.check_event(yaml.AliasEvent):
            raise ValueError("YAML aliases are not allowed in a draft")
        return super().compose_node(parent, index)


def validate_draft(text: str, source_fields: set[str] | None = None, target_fields: set[str] | None = None) -> list[str]:
    """Screen a whole mapping document a model returned. Returns notes (weakening keys)."""
    if len(text) > MAX_DRAFT:
        raise ValueError("draft too large")
    doc = yaml.load(text, _DraftLoader)
    if not isinstance(doc, dict) or not isinstance(doc.get("mapping"), dict):
        raise ValueError("draft is not a mapping document")
    unknown = sorted(str(k) for k in set(doc) - SPEC_KEYS)
    if unknown:
        raise ValueError(f"unknown top-level keys {unknown}")
    for k, e in doc["mapping"].items():
        if target_fields is not None and k not in target_fields:
            raise ValueError(f"mapping key '{k}' is not a target field")
        validate_expr(e, source_fields)
    # Invariants read `src.*` and `out.*` paths; the API resolves them.
    validate_expr(doc.get("invariants") or [], None)
    return [f"the document declares '{k}' (contract change; the API flags it for review)" for k in sorted(WEAKENING_KEYS & set(doc))]


def _client(transport: httpx.AsyncBaseTransport | None) -> httpx.AsyncClient:
    return httpx.AsyncClient(timeout=60, transport=transport)


async def chat(cfg: dict[str, Any], system: str, user: str, transport: httpx.AsyncBaseTransport | None = None) -> str:
    """One chat-completions call. Every failure is the same opaque 502: provider content,
    status lines and transport errors are never echoed."""
    if not cfg["base_url"] or not cfg["model"]:
        raise HTTPException(503, "provider is not configured")
    headers = {"authorization": f"Bearer {cfg['key']}"} if cfg["key"] else {}
    payload: dict[str, Any] = {
        "model": cfg["model"],
        "temperature": 0,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
    }
    if cfg["json_mode"]:
        payload["response_format"] = {"type": "json_object"}
    try:
        async with _client(transport) as c:
            r = await c.post(f"{cfg['base_url'].rstrip('/')}/chat/completions", headers=headers, json=payload)
        if r.status_code != 200:
            raise ValueError("status")
        text = r.json()["choices"][0]["message"]["content"]
        if not isinstance(text, str):
            raise ValueError("content")
    except (httpx.HTTPError, ValueError, KeyError, IndexError, TypeError) as e:
        raise HTTPException(502, "provider error") from e
    return text


def _finite(s: str) -> float:
    v = float(s)
    if not math.isfinite(v):
        raise ValueError("model output has a number that is not finite")
    return v


def parse_output(text: str) -> dict[str, Any] | str:
    """A JSON object, or (legacy) a whole YAML mapping document returned as text. Raises ValueError
    for anything else, for numbers JSON cannot carry and for answer keys that are not lists."""
    try:
        return _parse_output(text)
    except RecursionError as e:
        raise ValueError("model output is nested too deeply") from e


def _parse_output(text: str) -> dict[str, Any] | str:
    m = re.search(r"```(?:json|yaml)?[ \t]*\n(.*?)```", text, re.S)
    body = m.group(1) if m else text
    try:
        v = json.loads(body, parse_float=_finite, parse_constant=_finite)
    except json.JSONDecodeError:
        v = None
    if isinstance(v, dict):
        if isinstance(v.get("mapping"), dict) and "apiVersion" in v:
            return json.dumps(v)
        for key in ("ranking", "candidates", "questions"):
            if not isinstance(v.get(key) or [], list):
                raise ValueError(f"'{key}' is not a list")
        return v
    try:
        doc = yaml.safe_load(body)
    except yaml.YAMLError as e:
        raise ValueError("model output is not JSON") from e
    if isinstance(doc, dict) and isinstance(doc.get("mapping"), dict):
        return body
    raise ValueError("model output is neither a JSON object nor a mapping document")


def _catalog(evidence: list[Evidence]) -> set[tuple[str, str]]:
    return {(e.kind, e.ref) for e in evidence}


def _cited(raw: Any, catalog: set[tuple[str, str]]) -> list[Evidence]:
    if not isinstance(raw or [], list):
        raise ValueError("evidence is not a list")
    out = []
    for e in raw or []:
        ev = Evidence.model_validate(e)
        if (ev.kind, ev.ref) not in catalog:
            raise ValueError(f"cites evidence {ev.kind}:{ev.ref} that the request did not offer")
        out.append(ev)
    return out


def _is_int(v: Any) -> bool:
    return isinstance(v, int) and not isinstance(v, bool)


def _confidence(v: Any) -> float | None:
    return float(v) if isinstance(v, (int, float)) and not isinstance(v, bool) and 0 <= v <= 1 else None


def _questions(raw: Any, fields: set[str], red: Redactor) -> list[Question]:
    out: list[Question] = []
    for q in raw if isinstance(raw, list) else []:
        if not isinstance(q, dict) or not isinstance(q.get("text"), str) or not q["text"].strip():
            continue
        about = q.get("about") if isinstance(q.get("about"), str) else ""
        if about and (about not in fields or len(about) > 200):
            continue
        out.append(Question(about=about, text=red.text(q["text"].strip()[:500])))
        if len(out) >= 50:
            break
    return out


SUGGEST_SYSTEM = (
    "You assist a reviewer who maps a source schema entity to a target entity in the ContractLens mapping DSL. "
    "You never execute anything and your output is untrusted: it is type-checked, verified and reviewed by humans. "
    "Answer with one JSON object with keys: "
    '"ranking": [{"id": <id of an offered candidate>, "rank": <1 = best for its target>, "confidence": <0..1>}], '
    '"candidates": [{"target": <target field>, "expr": <DSL expression object with an "op">, "evidence": [{"kind", "ref"} from the offered evidence only], '
    '"confidence": <0..1>, "rationale": <one sentence>}], '
    '"questions": [{"about": <target or source field>, "text": <a question a reviewer must answer, e.g. units or meaning>}]. '
    "Only re-rank offered candidates or add candidates for target fields; never invent fields, operations or evidence. "
    "Ask a question instead of guessing units, scales, enum correspondences or the meaning of a field."
)

REPAIR_SYSTEM = (
    "You propose explicit, reviewable repairs for a failed ContractLens proof obligation. You never execute anything; "
    "a human reviews every candidate and the API type-checks and re-verifies it. You see only the witness shape, never values. "
    "Answer with one JSON object with keys: "
    '"candidates": [{"patch": <object with keys among mapping, inverse, preserve, domain, targetDomain, lossPolicy, complement, mode; '
    'mapping/inverse values are DSL expression objects>, "summary": <one sentence>, "weakensContract": <true if it allows loss, '
    'narrows the domain, adds an equivalence or tolerance, or changes the mode>, "reviewerRole": "none"|"domain_reviewer"|"target_schema_owner", '
    '"questions": [{"about", "text"}], "evidence": [{"kind", "ref"} from the offered evidence only]}], '
    '"questions": [{"about", "text"}]. Prefer repairs that do not weaken the contract; say so when a repair needs the target schema owner.'
)


def create_app(transport: httpx.AsyncBaseTransport | None = None) -> FastAPI:
    """The worker app; ``transport`` replaces the provider HTTP transport (tests)."""
    app = FastAPI(title="ContractLens AI worker", version="0.2.0", docs_url=None, redoc_url=None)

    def auth(authorization: str | None = Header(default=None)) -> None:
        cfg = _settings()
        tok = cfg["token"]
        if tok is None:
            if cfg["auth_required"]:
                raise HTTPException(503, "the worker's token file is empty")
            return
        given = (authorization or "").removeprefix("Bearer ").strip()
        if not hmac.compare_digest(given.encode(), tok.encode()):
            raise HTTPException(401, "unauthenticated")

    def gate(policy: Policy) -> tuple[dict[str, Any], Literal["local", "external"]]:
        cfg = _settings()
        if not cfg["provider"]:
            raise HTTPException(503, "the model provider is off")
        if cfg["provider"] not in ("heuristic", "openai-compatible"):
            raise HTTPException(503, "unknown provider")
        loc = locality(cfg)
        if loc == "external" and not cfg["allow_external"]:
            raise HTTPException(503, "an external provider is not enabled on this worker (CONTRACTLENS_AI_ALLOW_EXTERNAL)")
        if loc == "external" and not policy.allowExternal:
            raise HTTPException(403, "the project's consent does not cover an external provider")
        return cfg, loc

    def redact_sides(red: Redactor, source: Side, target: Side) -> tuple[dict[str, Any], dict[str, Any]]:
        try:
            src, tgt = red.ty(source.type), red.ty(target.type)
        except RedactionError as e:
            raise HTTPException(422, str(e)) from e
        if src["kind"] != "record" or tgt["kind"] != "record":
            raise HTTPException(422, "source and target must be record entities")
        return src, tgt

    @app.get("/health")
    def health() -> dict[str, Any]:
        cfg = _settings()
        out: dict[str, Any] = {"status": "ok", "provider": cfg["provider"] or "off"}
        if cfg["provider"]:
            out["locality"] = locality(cfg)
            out["externalAllowed"] = cfg["allow_external"]
        return out

    @app.post("/v1/suggest", response_model=SuggestResponse, dependencies=[Depends(auth)])
    async def suggest(req: SuggestRequest, request: Request) -> SuggestResponse:
        cfg, loc = gate(req.policy)
        red = Redactor()
        src, tgt = redact_sides(red, req.source, req.target)
        catalog = _catalog(req.evidence)
        source_fields, target_fields = _paths(src), {f["name"] for f in tgt["fields"]}
        ids = {c.id for c in req.candidates}
        for c in req.candidates:
            if any((e.kind, e.ref) not in catalog for e in c.evidence):
                raise HTTPException(422, f"candidate {c.id} cites evidence that the request does not offer")
        resp = SuggestResponse(provider=cfg["provider"], locality=loc, redactions=red.count)
        if cfg["provider"] == "heuristic":
            resp.ranking = [Ranked(id=c.id, rank=c.rank) for c in req.candidates]
            resp.notes = ["heuristic provider: the deterministic candidates are passed through unchanged (no model)"]
        else:
            offered = red.strings([c.model_dump() for c in req.candidates])
            context = {
                "source": {"ref": red.text(req.source.ref), "type": src},
                "target": {"ref": red.text(req.target.ref), "type": tgt},
                "offeredCandidates": offered,
                "offeredEvidence": red.strings([e.model_dump() for e in req.evidence]),
                "openQuestions": red.strings([q.model_dump() for q in req.questions]),
                "allowedOps": sorted(ALLOWED_OPS),
            }
            resp.model = cfg["model"]
            text = await chat(cfg, SUGGEST_SYSTEM, json.dumps(context), request.app.state.transport)
            try:
                out = parse_output(text)
            except ValueError as e:
                raise HTTPException(502, "provider returned an unusable answer") from e
            if isinstance(out, str):
                try:
                    resp.notes = validate_draft(out, source_fields, target_fields)
                except (ValueError, yaml.YAMLError, RecursionError) as e:
                    raise HTTPException(502, "provider returned an unusable draft") from e
                resp.draft = out
            else:
                for r in out.get("ranking") or []:
                    if isinstance(r, dict) and isinstance(r.get("id"), str) and r["id"] in ids and _is_int(r.get("rank")):
                        resp.ranking.append(Ranked(id=r["id"], rank=r["rank"], confidence=_confidence(r.get("confidence"))))
                for c in (out.get("candidates") or [])[:200]:
                    target = c.get("target") if isinstance(c, dict) else None
                    try:
                        if not isinstance(target, str) or target not in target_fields:
                            raise ValueError("the target is not a field of the requested target entity")
                        ev = _cited(c.get("evidence"), catalog)
                        expr = c.get("expr")
                        if not isinstance(expr, dict) or len(json.dumps(expr)) > MAX_EXPR:
                            raise ValueError("the expression is missing or too large")
                        validate_expr(expr, source_fields)
                    except (ValueError, ValidationError) as e:
                        resp.rejected.append(Rejected(target=target if isinstance(target, str) else None, reason=str(e)[:300]))
                        continue
                    resp.candidates.append(
                        ModelCandidate(
                            target=target,
                            expr=expr,
                            evidence=ev,
                            confidence=_confidence(c.get("confidence")),
                            rationale=red.text(str(c.get("rationale") or ""))[:300],
                            rank=c.get("rank") if _is_int(c.get("rank")) else None,
                        )
                    )
                resp.questions = _questions(out.get("questions"), source_fields | target_fields, red)
            resp.notes.append("model output: untrusted until the API type-checks it and a reviewer approves it")
        resp.redactions = red.count
        log.info(
            "suggest provider=%s locality=%s ranked=%d candidates=%d rejected=%d",
            resp.provider,
            loc,
            len(resp.ranking),
            len(resp.candidates),
            len(resp.rejected),
        )
        return resp

    @app.post("/v1/repair", response_model=RepairResponse, dependencies=[Depends(auth)])
    async def repair(req: RepairRequest, request: Request) -> RepairResponse:
        cfg, loc = gate(req.policy)
        red = Redactor()
        src, tgt = redact_sides(red, req.source, req.target)
        catalog = _catalog(req.evidence)
        source_fields, target_fields = _paths(src), _paths(tgt)
        resp = RepairResponse(provider=cfg["provider"], locality=loc, redactions=red.count)
        if cfg["provider"] == "heuristic":
            resp.notes = ["heuristic provider: no repair candidates (the API's deterministic templates apply)"]
            return resp
        context = {
            "obligation": red.strings(req.obligation.model_dump()),
            "source": {"ref": red.text(req.source.ref), "type": src},
            "target": {"ref": red.text(req.target.ref), "type": tgt},
            "mode": red.text(req.mode),
            "mapping": red.strings(req.mapping),
            "witnessShape": red.strings(req.witnessShape.model_dump()) if req.witnessShape else None,
            "deterministicRepairs": red.strings([r.model_dump() for r in req.repairs]),
            "offeredEvidence": red.strings([e.model_dump() for e in req.evidence]),
            "allowedOps": sorted(ALLOWED_OPS),
        }
        resp.model = cfg["model"]
        text = await chat(cfg, REPAIR_SYSTEM, json.dumps(context), request.app.state.transport)
        try:
            out = parse_output(text)
        except ValueError as e:
            raise HTTPException(502, "provider returned an unusable answer") from e
        if isinstance(out, str):
            raise HTTPException(502, "provider returned a mapping document instead of repair candidates")
        for c in (out.get("candidates") or [])[:20]:
            try:
                if not isinstance(c, dict) or not isinstance(c.get("patch"), dict) or not c["patch"]:
                    raise ValueError("a candidate needs a non-empty patch object")
                patch = c["patch"]
                if set(patch) - PATCH_KEYS:
                    raise ValueError(f"the patch changes {sorted(set(patch) - PATCH_KEYS)}, which a repair cannot")
                if len(json.dumps(patch)) > MAX_DRAFT:
                    raise ValueError("the patch is too large")
                for k, fields in (("mapping", source_fields), ("inverse", target_fields)):
                    if k in patch:
                        if not isinstance(patch[k], dict):
                            raise ValueError(f"'{k}' must map field names to expressions")
                        for expr in patch[k].values():
                            validate_expr(expr, fields)
                ev = _cited(c.get("evidence"), catalog)
                role = c.get("reviewerRole") if c.get("reviewerRole") in ("none", "domain_reviewer", "target_schema_owner") else "none"
                weakens = bool(c.get("weakensContract")) or bool(WEAKENING_KEYS & set(patch))
                resp.candidates.append(
                    RepairCandidate(
                        patch=patch,
                        summary=red.text(str(c.get("summary") or "model repair candidate"))[:500],
                        weakensContract=weakens,
                        reviewerRole="domain_reviewer" if weakens else role,
                        questions=_questions(c.get("questions"), source_fields | target_fields, red),
                        evidence=ev,
                    )
                )
            except (ValueError, ValidationError) as e:
                resp.rejected.append(Rejected(reason=str(e)[:300]))
        resp.questions = _questions(out.get("questions"), source_fields | target_fields, red)
        resp.notes.append("model output: untrusted until the API type-checks and re-verifies it and a reviewer approves it")
        resp.redactions = red.count
        log.info("repair provider=%s locality=%s candidates=%d rejected=%d", resp.provider, loc, len(resp.candidates), len(resp.rejected))
        return resp

    app.state.transport = transport
    return app


app = create_app()


def main() -> None:
    import uvicorn

    p = argparse.ArgumentParser(prog="contractlens-ai-worker")
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8090)
    a = p.parse_args()
    uvicorn.run(app, host=a.host, port=a.port)
