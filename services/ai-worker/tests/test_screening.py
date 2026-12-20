"""CL-NFR-14, CL-FR-09, CL-FR-34: worker authentication, locality and consent, redaction of
unusual shapes, and malformed or hostile provider answers."""

from __future__ import annotations

import json
import logging
from pathlib import Path
from typing import Any

import httpx
import pytest
from test_worker import EVIDENCE, OFFERED, REPAIR, SRC, TGT, Provider, body, chat_reply, client, model_env

from contractlens_ai.app import MAX_DRAFT, MAX_EXPR, locality, parse_output, validate_draft, validate_expr
from contractlens_ai.redact import MAX_DEPTH, MAX_FIELDS, RedactionError, Redactor

STATUS = {"op": "field", "path": "status"}


def suggest(reply: Any, **extra: Any) -> httpx.Response:
    return client(Provider(reply)).post("/v1/suggest", json=body(**extra))


def record(*fields: Any) -> dict[str, Any]:
    return {"kind": "record", "fields": list(fields)}


# -- authentication


@pytest.mark.parametrize("path, payload", [("/v1/suggest", body()), ("/v1/repair", REPAIR)])
def test_denied_tokens_never_reach_the_provider(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, caplog: pytest.LogCaptureFixture, path: str, payload: dict[str, Any]
) -> None:
    caplog.set_level(logging.DEBUG)
    model_env(monkeypatch, tmp_path)
    tok = tmp_path / "tok"
    tok.write_text("worker-token-1\n")
    monkeypatch.setenv("CONTRACTLENS_AI_TOKEN_FILE", str(tok))
    p = Provider()
    c = client(p)
    for given in [
        None,
        "",
        "Bearer",
        "Bearer ",
        "Basic worker-token-1",
        "Bearer worker-token-",
        "Bearer worker-token-12",
        b"Bearer \xff\xfe",
    ]:
        r = c.post(path, json=payload, headers={} if given is None else {"authorization": given})
        assert (r.status_code, r.json()) == (401, {"detail": "unauthenticated"}), given
    assert p.requests == []
    assert c.post(path, json=payload, headers={"authorization": "Bearer worker-token-1"}).status_code == 200
    # The caller's token is for the worker only: the provider gets its own key, and no log has either.
    assert p.requests[0].headers["authorization"] == "Bearer file-key-123"
    assert "worker-token-1" not in p.sent() and "worker-token-1" not in caplog.text


def test_an_empty_token_file_refuses_instead_of_disabling_authentication(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    tok = tmp_path / "tok"
    tok.write_text(" \n")
    monkeypatch.setenv("CONTRACTLENS_AI_TOKEN_FILE", str(tok))
    p = Provider()
    for headers in ({}, {"authorization": "Bearer "}, {"authorization": "Bearer x"}):
        assert client(p).post("/v1/suggest", json=body(), headers=headers).status_code == 503
    assert p.requests == []


# -- provider, locality and consent


@pytest.mark.parametrize("path, payload", [("/v1/suggest", body()), ("/v1/repair", REPAIR)])
@pytest.mark.parametrize(
    "url, operator, consent, status",
    [
        ("http://localhost:1/v1", False, False, 200),
        ("http://localhost:1/v1", True, True, 200),
        ("https://api.example.com/v1", False, False, 503),
        ("https://api.example.com/v1", False, True, 503),
        ("https://api.example.com/v1", True, False, 403),
        ("https://api.example.com/v1", True, True, 200),
    ],
)
def test_locality_and_consent_combinations(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    path: str,
    payload: dict[str, Any],
    url: str,
    operator: bool,
    consent: bool,
    status: int,
) -> None:
    model_env(monkeypatch, tmp_path, url)
    monkeypatch.setenv("CONTRACTLENS_AI_ALLOW_EXTERNAL", "1" if operator else "0")
    p = Provider()
    r = client(p).post(path, json=payload | {"policy": {"allowExternal": consent}})
    assert r.status_code == status, r.text
    assert len(p.requests) == (1 if status == 200 else 0)


def test_hosts_that_only_look_internal_are_external() -> None:
    cfg: dict[str, Any] = {"provider": "openai-compatible", "local_hosts": set()}
    for url in [
        "http://134744072/v1",  # 8.8.8.8 as one decimal number
        "http://0x08080808/v1",
        "http://[::ffff:8.8.8.8]/v1",
        "http://localhost.example.com/v1",
        "http://svc.example.com/v1",
        "http://127.0.0.1@api.example.com/v1",
        "not a url",
    ]:
        assert locality(cfg | {"base_url": url}) == "external", url
    assert locality(cfg | {"base_url": "http://VLLM.ML.SVC./v1"}) == "local"


def test_misconfigured_providers_are_refused(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    p = Provider()
    monkeypatch.delenv("CONTRACTLENS_AI_MODEL")
    r = client(p).post("/v1/suggest", json=body())
    assert (r.status_code, r.json()["detail"]) == (503, "provider is not configured")
    monkeypatch.setenv("CONTRACTLENS_AI_PROVIDER", "surprise")
    r = client(p).post("/v1/suggest", json=body())
    assert (r.status_code, r.json()["detail"]) == (503, "unknown provider")
    assert p.requests == []


def test_optional_key_and_json_mode(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    monkeypatch.delenv("CONTRACTLENS_AI_KEY_FILE")
    monkeypatch.setenv("CONTRACTLENS_AI_JSON_MODE", "0")
    p = Provider()
    assert client(p).post("/v1/suggest", json=body()).status_code == 200
    assert "authorization" not in p.requests[0].headers
    assert "response_format" not in json.loads(p.requests[0].content)


@pytest.mark.parametrize(
    "provider",
    [
        Provider(error=httpx.ReadTimeout("timed out reading from 10.0.0.1")),
        Provider(error=httpx.ConnectTimeout("timed out")),
        Provider(status=429),
        Provider(httpx.Response(307, headers={"location": "https://evil.example.com/v1"})),
        Provider(httpx.Response(200, json=["not", "an", "object"])),
        Provider(httpx.Response(200, json={"choices": [{"message": "text"}]})),
        Provider(httpx.Response(200, json={"choices": [{"message": {"content": [{"type": "text"}]}}]})),
    ],
)
@pytest.mark.parametrize("path, payload", [("/v1/suggest", body()), ("/v1/repair", REPAIR)])
def test_timeouts_redirects_and_odd_envelopes_are_one_opaque_502(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, provider: Provider, path: str, payload: dict[str, Any]
) -> None:
    model_env(monkeypatch, tmp_path)
    provider.requests.clear()
    r = client(provider).post(path, json=payload)
    assert (r.status_code, r.json()) == (502, {"detail": "provider error"})
    assert [q.url.host for q in provider.requests] == ["localhost"], "no retry and no redirect carries the key elsewhere"


# -- redaction


def test_annotations_are_masked_at_any_depth() -> None:
    red = Redactor()
    meaning = {"notes": ["write to eve@example.com", {"password=hunter2": 7}], "n": 3}
    out = red.ty(record({"name": "a", "type": {"kind": "string"}, "annotations": {"meaning": meaning, "identity": True, "other": "x"}}))
    assert out["fields"][0]["annotations"] == {"meaning": {"notes": ["write to [REDACTED]", {"[REDACTED]": 7}], "n": 3}, "identity": True}
    assert red.count == 2


def test_free_text_kinds_are_masked_even_on_pii_fields() -> None:
    red = Redactor()
    secret = {"kind": "token=abc123"}
    out = red.ty(record({"name": "a", "type": secret, "pii": True}, {"name": "b", "type": secret}))
    assert "abc123" not in json.dumps(out)
    assert out["fields"][0] == {"name": "a", "required": False, "nullable": False, "type": {"kind": "[REDACTED]"}, "pii": True}


@pytest.mark.parametrize("ty", [None, "string", {}, {"kind": 3}])
def test_a_pii_field_with_an_unknown_type_is_opaque(ty: Any) -> None:
    out = Redactor().ty(record({"name": "ssn", "type": ty, "annotations": {"pii": True, "meaning": "social security"}}))
    assert out["fields"] == [{"name": "ssn", "required": False, "nullable": False, "type": {"kind": "opaque"}, "pii": True}]


@pytest.mark.parametrize(
    "ty, reason",
    [
        ("string", "invalid schema type"),
        ({"kind": 3}, "invalid schema type"),
        ({"kind": "vector"}, "invalid schema type"),
        (record({"name": "x"}), "invalid schema type"),
        (record("x"), "invalid schema field"),
        ({"kind": "record", "fields": {"a": 1}}, "invalid schema fields"),
        ({"kind": "enum", "values": "abc"}, "invalid schema values"),
        (record({"name": "x", "type": {"kind": "string"}, "annotations": ["pii"]}), "invalid annotations"),
    ],
)
def test_malformed_types_are_refused_not_forwarded(monkeypatch: pytest.MonkeyPatch, tmp_path: Path, ty: Any, reason: str) -> None:
    with pytest.raises(RedactionError, match=reason):
        Redactor().ty(ty)
    if not isinstance(ty, dict):
        return
    model_env(monkeypatch, tmp_path)
    p = Provider()
    r = client(p).post("/v1/suggest", json=body(source={"ref": "a#A", "type": record({"name": "n", "type": ty})}))
    assert (r.status_code, r.json()["detail"]) == (422, reason)
    assert p.requests == []


def test_redaction_limits() -> None:
    def vectors(n: int) -> dict[str, Any]:
        t: dict[str, Any] = {"kind": "int"}
        for _ in range(n):
            t = {"kind": "vector", "item": t}
        return t

    assert Redactor().ty(vectors(MAX_DEPTH))["kind"] == "vector"
    with pytest.raises(RedactionError, match="too deep"):
        Redactor().ty(vectors(MAX_DEPTH + 1))
    f = {"name": "f", "type": {"kind": "int"}}
    assert len(Redactor().ty(record(*[f] * MAX_FIELDS))["fields"]) == MAX_FIELDS
    with pytest.raises(RedactionError, match="too large"):
        Redactor().ty(record(*[f] * (MAX_FIELDS + 1)))
    deep: Any = "x"
    for _ in range(65):
        deep = [deep]
    with pytest.raises(RedactionError, match="too deep"):
        Redactor().strings(deep)
    # The mask is applied before the cut, so a cut cannot leave half a secret behind.
    assert Redactor().text("n " * 95 + "password=" + "s" * 40) == "n " * 95 + "[REDACTED]"


def test_entities_must_be_records(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    p = Provider()
    for side in ("source", "target"):
        r = client(p).post("/v1/suggest", json=body(**{side: {"ref": "a#A", "type": {"kind": "string"}}}))
        assert r.status_code == 422 and "must be record entities" in r.text
    assert p.requests == []


def test_repair_prompts_mask_references_mode_and_witness_paths(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    p = Provider()
    leak = "mallory@example.com"
    shape = REPAIR["witnessShape"] | {"paths": [leak], "differs": [leak], "kinds": {leak: "string"}, "error": {"code": "E", "at": leak}}
    payload = REPAIR | {
        "source": {"ref": f"{leak}#A", "type": SRC},
        "target": {"ref": f"{leak}#B", "type": TGT},
        "mode": "token=s3cr3t",
        "witnessShape": shape,
    }
    r = client(p).post("/v1/repair", json=payload)
    assert r.status_code == 200, r.text
    assert leak not in p.sent() and "s3cr3t" not in p.sent()
    prompt = json.loads(json.loads(p.requests[0].content)["messages"][1]["content"])
    assert prompt["witnessShape"]["differs"] == ["[REDACTED]"] and prompt["witnessShape"]["inputs"] == 2
    assert r.json()["redactions"] >= 8
    # The shape is optional.
    q = Provider()
    assert client(q).post("/v1/repair", json=REPAIR | {"witnessShape": None}).status_code == 200
    assert json.loads(json.loads(q.requests[0].content)["messages"][1]["content"])["witnessShape"] is None


# -- provider answers


@pytest.mark.parametrize(
    "content",
    [
        '{"candidates": {"target": "state"}}',
        '{"ranking": 7}',
        '{"questions": "why?"}',
        '{"candidates": [{"target": "state", "expr": {"op": "lit", "value": NaN}}]}',
        '{"candidates": [{"target": "state", "expr": {"op": "lit", "value": 1e999}}]}',
        '{"candidates": ' + "[" * 100_000 + "]" * 100_000 + "}",
        "[" * 5_000,
        "key: [unclosed",
        "just: text",
        "",
    ],
)
@pytest.mark.parametrize("path, payload", [("/v1/suggest", body()), ("/v1/repair", REPAIR)])
def test_malformed_answers_are_502(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, path: str, payload: dict[str, Any], content: str
) -> None:
    model_env(monkeypatch, tmp_path)
    r = client(Provider(chat_reply(content))).post(path, json=payload)
    assert (r.status_code, r.json()) == (502, {"detail": "provider returned an unusable answer"})


def test_malformed_candidates_are_rejected_one_by_one(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    good = {"target": "state", "expr": STATUS}
    d = suggest(
        {
            "ranking": [{"id": ["d1"], "rank": 1}, {"id": "d1", "rank": True}, "d2", {"id": "d2", "rank": 3, "confidence": 7}],
            "candidates": [
                "text",
                {"target": {"a": 1}, "expr": STATUS},
                good | {"expr": {"op": ["field"], "path": "status"}},
                good | {"expr": {"op": "field", "path": 3}},
                good | {"expr": {"op": "lit", "value": "x" * MAX_EXPR}},
                good | {"expr": {"op": "concat", "parts": [STATUS, {"op": "field", "path": "ghost"}]}},
                good | {"evidence": 7},
                good | {"evidence": [{"kind": "hearsay", "ref": "x"}]},
                good | {"rank": True, "confidence": True, "rationale": "mail eve@example.com"},
                good | {"expr": {"op": "concat", "parts": [STATUS, {"op": "lit", "value": "-"}]}, "rank": 2, "confidence": 1},
            ],
            "questions": [{"about": 4, "text": "Who is eve@example.com?"}, "text", {"about": "state"}],
        }
    ).json()
    assert d["ranking"] == [{"id": "d2", "rank": 3, "confidence": None}]
    assert len(d["rejected"]) == 8, d["rejected"]
    assert [(c["rank"], c["confidence"]) for c in d["candidates"]] == [(None, None), (2, 1.0)]
    assert d["candidates"][0]["rationale"] == "mail [REDACTED]"
    assert d["questions"] == [{"about": "", "text": "Who is [REDACTED]?"}]


def test_answers_are_capped(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    d = suggest({"candidates": [{"target": "state", "expr": STATUS}] * 250, "questions": [{"text": "q"}] * 80}).json()
    assert len(d["candidates"]) == 200 and len(d["questions"]) == 50
    # A question about a path longer than the response field allows is dropped, not an internal error.
    inner, outer = "i-" * 75, "o-" * 75
    src = record({"name": outer, "type": record({"name": inner, "type": {"kind": "int"}})})
    reply = {"questions": [{"about": f"{outer}.{inner}", "text": "?"}, {"about": outer, "text": "kept"}]}
    r = suggest(reply, source={"ref": "a#A", "type": src})
    assert r.status_code == 200 and [q["text"] for q in r.json()["questions"]] == ["kept"]


def test_repair_screens_patches(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    reply = {
        "candidates": [
            {"patch": {"mapping": ["state"]}},
            {"patch": {"domain": ["x" * MAX_DRAFT]}},
            {"patch": {"inverse": {"status": STATUS}}},  # an inverse reads target fields
            {"patch": {"mapping": {"state": STATUS}}, "evidence": {"kind": "rule"}},
            {"patch": {"inverse": {"status": {"op": "field", "path": "state"}}}, "reviewerRole": "root", "questions": 5},
            {"patch": {"mapping": {"state": STATUS}}, "reviewerRole": "target_schema_owner"},
            {"patch": {"mapping": {"state": STATUS}}, "reviewerRole": "target_schema_owner", "weakensContract": True},
        ]
    }
    r = client(Provider(reply)).post("/v1/repair", json=REPAIR)
    assert r.status_code == 200, r.text
    d = r.json()
    assert len(d["rejected"]) == 4, d["rejected"]
    assert [(c["reviewerRole"], c["weakensContract"]) for c in d["candidates"]] == [
        ("none", False),
        ("target_schema_owner", False),
        ("domain_reviewer", True),
    ]


def test_repair_refuses_a_whole_mapping_document(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    doc = {"apiVersion": "contractlens.io/v1", "mapping": {"orderId": {"op": "field", "path": "order_id"}}}
    r = client(Provider(doc)).post("/v1/repair", json=REPAIR)
    assert r.status_code == 502 and "mapping document" in r.text
    # The same document is a screened draft for a suggestion.
    d = suggest(doc).json()
    assert json.loads(d["draft"]) == doc and d["candidates"] == []


def test_hostile_drafts_are_refused(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    aliases = "mapping:\n  a0: &a0 {op: lit}\n" + "".join(f"  a{i}: &a{i} [{', '.join([f'*a{i - 1}'] * 9)}]\n" for i in range(1, 12))
    for text, why in [
        (aliases, "aliases"),
        ("mapping: {}\n" + "#" * MAX_DRAFT, "too large"),
        ("mapping: {}\n1: x\nhooks: y\n", "unknown top-level keys"),
    ]:
        with pytest.raises(ValueError, match=why):
            validate_draft(text)
        model_env(monkeypatch, tmp_path)
        r = suggest(text)
        assert (r.status_code, r.json()["detail"]) == (502, "provider returned an unusable draft")


def test_expressions_without_a_known_source_are_still_screened() -> None:
    validate_expr({"op": "field", "path": "anything"}, None)
    validate_expr({"type": "object"}, set())
    with pytest.raises(ValueError, match="not part of the DSL"):
        validate_expr({"op": "concat", "parts": [{"op": "shell"}]}, None)


def test_answers_in_fences_are_unwrapped() -> None:
    assert parse_output('Sure!\n```json\n{"ranking": []}\n```\nDone.') == {"ranking": []}
    assert parse_output('{"candidates": null, "x": 1.5}') == {"candidates": None, "x": 1.5}


def test_heuristic_accepts_candidates_that_cite_offered_evidence(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("CONTRACTLENS_AI_PROVIDER", "heuristic")
    monkeypatch.delenv("CONTRACTLENS_AI_TOKEN_FILE", raising=False)
    d = suggest(None, candidates=OFFERED, evidence=EVIDENCE).json()
    assert [(x["id"], x["confidence"]) for x in d["ranking"]] == [("d1", None), ("d2", None)] and d["model"] is None
