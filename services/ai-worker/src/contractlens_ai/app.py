"""FastAPI suggestion worker.

The provider is **off** unless ``CONTRACTLENS_AI_PROVIDER`` is set:
  * ``heuristic`` - offline name/type matching (no model, useful for air-gapped setups);
  * ``openai-compatible`` - a local or consented endpoint (``CONTRACTLENS_AI_BASE_URL``,
    ``CONTRACTLENS_AI_MODEL``, optional key from ``CONTRACTLENS_AI_KEY_FILE``).

The worker has no tools and no solver authority: it returns DSL text that the API then
parses and type-checks, and that a human must review and approve. Requests are
authenticated with a shared token (``CONTRACTLENS_AI_TOKEN_FILE``) when configured.
"""

from __future__ import annotations

import argparse
import difflib
import hmac
import os
import re
from typing import Any, Literal

import httpx
import yaml
from fastapi import Depends, FastAPI, Header, HTTPException
from pydantic import BaseModel, ConfigDict, Field

from .redact import Redactor, RedactionError

MAX_DRAFT = 64 * 1024
ALLOWED_OPS = {
    "field",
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
    "len",
    "index",
    "vmap",
    "get",
    "item",
    "concat",
    "to_string",
    "parse_int",
    "ts_date",
}


class Side(BaseModel):
    model_config = ConfigDict(extra="forbid")
    ref: str = Field(max_length=200)
    type: dict[str, Any]


class SuggestRequest(BaseModel):
    model_config = ConfigDict(extra="forbid")
    source: Side
    target: Side


class SuggestResponse(BaseModel):
    draft: str
    provider: str
    redactions: int
    reviewRequired: Literal[True] = True
    notes: list[str] = []


def _settings() -> dict[str, str | None]:
    key = None
    if f := os.environ.get("CONTRACTLENS_AI_KEY_FILE"):
        key = open(f, encoding="utf-8").read().strip()
    tok = None
    if f := os.environ.get("CONTRACTLENS_AI_TOKEN_FILE"):
        tok = open(f, encoding="utf-8").read().strip()
    return {
        "provider": os.environ.get("CONTRACTLENS_AI_PROVIDER"),
        "base_url": os.environ.get("CONTRACTLENS_AI_BASE_URL"),
        "model": os.environ.get("CONTRACTLENS_AI_MODEL"),
        "key": key,
        "token": tok,
    }


def _norm(name: str) -> str:
    return re.sub(r"[^a-z0-9]", "", name.lower())


def heuristic(src: dict[str, Any], tgt: dict[str, Any]) -> tuple[dict[str, Any], list[str]]:
    """Name-similarity matching with type-aware expressions."""
    notes: list[str] = []
    sf = {f["name"]: f for f in src.get("fields", [])}
    out: dict[str, Any] = {}
    for tf in tgt.get("fields", []):
        names = list(sf)
        best = difflib.get_close_matches(_norm(tf["name"]), [_norm(n) for n in names], n=1, cutoff=0.6)
        if not best:
            notes.append(f"no source candidate for '{tf['name']}'")
            continue
        s = next(n for n in names if _norm(n) == best[0])
        st, tt = sf[s]["type"], tf["type"]
        e: dict[str, Any] = {"op": "field", "path": s}
        if st["kind"] == "decimal" and tt["kind"] == "int":
            e = {"op": "exact_minor_units", "value": e, "scale": st.get("scale", 0)}
            notes.append(f"'{tf['name']}': decimal to integer minor units, confirm the unit")
        elif st["kind"] == "enum" and tt["kind"] == "enum":
            tv = tt.get("values", [])
            cases = {v: (v if v in tv else (difflib.get_close_matches(v, tv, n=1, cutoff=0.0) or [""])[0]) for v in st.get("values", [])}
            e = {"op": "map_enum", "value": e, "cases": cases}
            notes.append(f"'{tf['name']}': enum cases guessed by similarity, review every case")
        elif st["kind"] != tt["kind"]:
            e = {"op": "cast_exact", "value": e, "to": tt["kind"]}
            notes.append(f"'{tf['name']}': {st['kind']} to {tt['kind']} needs an exact cast")
        out[tf["name"]] = e
    return out, notes


def validate_draft(text: str) -> None:
    """Structural screening of model output: a single YAML mapping with allowed ops only."""
    if len(text) > MAX_DRAFT:
        raise ValueError("draft too large")
    doc = yaml.safe_load(text)
    if not isinstance(doc, dict) or not isinstance(doc.get("mapping"), dict):
        raise ValueError("draft is not a mapping document")

    def walk(e: Any, depth: int) -> None:
        if depth > 64:
            raise ValueError("draft too deep")
        if isinstance(e, dict):
            if "op" in e and e["op"] not in ALLOWED_OPS:
                raise ValueError(f"operation '{e['op']}' is not part of the DSL")
            for v in e.values():
                walk(v, depth + 1)
        elif isinstance(e, list):
            for v in e:
                walk(v, depth + 1)

    walk(doc["mapping"], 0)


async def openai_compatible(cfg: dict[str, str | None], src: dict[str, Any], tgt: dict[str, Any], sref: str, tref: str) -> str:
    if not cfg["base_url"] or not cfg["model"]:
        raise HTTPException(503, "provider is not configured")
    prompt = (
        "You draft ContractLens mapping DSL (YAML, apiVersion contractlens.io/v1). Output only YAML with keys "
        "apiVersion, name, source, target, mode (preserve_selected), preserve, mapping. Expressions are objects with an 'op' "
        f"from: {sorted(ALLOWED_OPS)}. Never invent fields. Source {sref}: {src}. Target {tref}: {tgt}."
    )
    headers = {"authorization": f"Bearer {cfg['key']}"} if cfg["key"] else {}
    async with httpx.AsyncClient(timeout=60) as c:
        r = await c.post(
            f"{cfg['base_url'].rstrip('/')}/chat/completions",
            headers=headers,
            json={"model": cfg["model"], "temperature": 0, "messages": [{"role": "user", "content": prompt}]},
        )
    if r.status_code != 200:
        raise HTTPException(502, "provider error")
    text = r.json()["choices"][0]["message"]["content"]
    m = re.search(r"```(?:yaml)?\n(.*?)```", text, re.S)
    return m.group(1) if m else text


def create_app() -> FastAPI:
    app = FastAPI(title="ContractLens AI worker", version="0.1.0", docs_url=None, redoc_url=None)

    def auth(authorization: str | None = Header(default=None)) -> None:
        tok = _settings()["token"]
        if tok is None:
            return
        given = (authorization or "").removeprefix("Bearer ").strip()
        if not hmac.compare_digest(given.encode(), tok.encode()):
            raise HTTPException(401, "unauthenticated")

    @app.get("/health")
    def health() -> dict[str, Any]:
        return {"status": "ok", "provider": _settings()["provider"] or "off"}

    @app.post("/v1/suggest", response_model=SuggestResponse, dependencies=[Depends(auth)])
    async def suggest(req: SuggestRequest) -> SuggestResponse:
        cfg = _settings()
        if not cfg["provider"]:
            raise HTTPException(503, "the model provider is off")
        red = Redactor()
        try:
            src, tgt = red.ty(req.source.type), red.ty(req.target.type)
        except RedactionError as e:
            raise HTTPException(422, str(e)) from e
        if src["kind"] != "record" or tgt["kind"] != "record":
            raise HTTPException(422, "source and target must be record entities")
        if cfg["provider"] == "heuristic":
            mapping, notes = heuristic(src, tgt)
            doc = {
                "apiVersion": "contractlens.io/v1",
                "name": "suggested-mapping",
                "description": "Heuristic draft. Review before approval.",
                "source": req.source.ref,
                "target": req.target.ref,
                "mode": "preserve_selected",
                "preserve": [f["name"] for f in src["fields"] if (f.get("annotations") or {}).get("identity")],
                "mapping": mapping,
            }
            draft = yaml.safe_dump(doc, sort_keys=False)
        elif cfg["provider"] == "openai-compatible":
            draft, notes = (
                await openai_compatible(cfg, src, tgt, req.source.ref, req.target.ref),
                ["model draft: untrusted until type-checked and reviewed"],
            )
        else:
            raise HTTPException(503, f"unknown provider '{cfg['provider']}'")
        try:
            validate_draft(draft)
        except (ValueError, yaml.YAMLError) as e:
            raise HTTPException(502, f"provider returned an unusable draft: {e}") from e
        return SuggestResponse(draft=draft, provider=cfg["provider"] or "off", redactions=red.count, notes=notes)

    return app


app = create_app()


def main() -> None:
    import uvicorn

    p = argparse.ArgumentParser(prog="contractlens-ai-worker")
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8090)
    a = p.parse_args()
    uvicorn.run(app, host=a.host, port=a.port)
