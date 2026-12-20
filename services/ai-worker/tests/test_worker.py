from __future__ import annotations

import json
import logging
from pathlib import Path
from typing import Any

import httpx
import pytest
from fastapi.testclient import TestClient

from contractlens_ai.app import create_app, locality, validate_draft, validate_expr
from contractlens_ai.redact import Redactor

FIXTURE = json.loads((Path(__file__).parent / "fixtures" / "privacy-canaries.json").read_text(encoding="utf-8"))
CANARIES: list[str] = FIXTURE["canaries"]

SRC: dict[str, Any] = {
    "kind": "record",
    "fields": [
        {"name": "order_id", "type": {"kind": "string", "maxLen": 20}, "required": True, "annotations": {"identity": True}},
        {"name": "amount", "type": {"kind": "decimal", "precision": 12, "scale": 2}, "required": True, "annotations": {"unit": "EUR"}},
        {"name": "status", "type": {"kind": "enum", "values": ["pending", "shipped"]}, "required": True},
        {"name": "email", "type": {"kind": "string"}, "annotations": {"pii": True, "meaning": "customer email alice@example.com"}},
        {"name": "note", "type": {"kind": "string"}, "default": "password=hunter2", "annotations": {"meaning": "api_key: sk-abcdef"}},
    ],
}
TGT: dict[str, Any] = {
    "kind": "record",
    "fields": [
        {"name": "orderId", "type": {"kind": "string"}, "required": True},
        {"name": "amount_cents", "type": {"kind": "int"}, "required": True},
        {"name": "state", "type": {"kind": "enum", "values": ["open", "shipped"]}, "required": True},
    ],
}
EVIDENCE = [
    {"kind": "source_field", "ref": "order_id"},
    {"kind": "source_field", "ref": "amount"},
    {"kind": "source_field", "ref": "status"},
    {"kind": "target_field", "ref": "orderId"},
    {"kind": "target_field", "ref": "amount_cents"},
    {"kind": "target_field", "ref": "state"},
    {"kind": "rule", "ref": "name:tokens"},
    {"kind": "rule", "ref": "type:minor_units"},
]
OFFERED = [
    {
        "id": "d1",
        "target": "orderId",
        "source": "order_id",
        "expr": {"op": "field", "path": "order_id"},
        "rank": 1,
        "exact": False,
        "rationale": "same tokens",
        "evidence": [{"kind": "source_field", "ref": "order_id"}, {"kind": "rule", "ref": "name:tokens"}],
    },
    {
        "id": "d2",
        "target": "amount_cents",
        "source": "amount",
        "expr": {"op": "exact_minor_units", "value": {"op": "field", "path": "amount"}, "scale": 2},
        "rank": 1,
        "exact": False,
        "rationale": "decimal to minor units",
        "evidence": [{"kind": "rule", "ref": "type:minor_units"}],
    },
]


def body(**extra: Any) -> dict[str, Any]:
    return {
        "source": {"ref": "a#A", "type": SRC},
        "target": {"ref": "b#B", "type": TGT},
        "candidates": OFFERED,
        "evidence": EVIDENCE,
        "questions": [{"about": "state", "text": "Which state does 'pending' correspond to?"}],
    } | extra


def chat_reply(content: Any) -> httpx.Response:
    text = content if isinstance(content, str) else json.dumps(content)
    return httpx.Response(200, json={"choices": [{"message": {"role": "assistant", "content": text}}]})


class Provider:
    """A fake OpenAI-compatible provider that records what reaches it."""

    def __init__(self, reply: Any = None, *, status: int = 200, error: Exception | None = None) -> None:
        self.reply = reply if reply is not None else {"ranking": [], "candidates": [], "questions": []}
        self.status, self.error = status, error
        self.requests: list[httpx.Request] = []

    def __call__(self, request: httpx.Request) -> httpx.Response:
        self.requests.append(request)
        if self.error is not None:
            raise self.error
        if self.status != 200:
            return httpx.Response(self.status, text="upstream says: internal detail sk-upstream-secret")
        if isinstance(self.reply, httpx.Response):
            return self.reply
        return chat_reply(self.reply)

    def sent(self) -> str:
        return "\n".join(r.content.decode() for r in self.requests)


def model_env(monkeypatch: pytest.MonkeyPatch, tmp_path: Path, base_url: str = "http://localhost:11434/v1") -> None:
    key = tmp_path / "key"
    key.write_text("file-key-123\n")
    monkeypatch.setenv("CONTRACTLENS_AI_PROVIDER", "openai-compatible")
    monkeypatch.setenv("CONTRACTLENS_AI_BASE_URL", base_url)
    monkeypatch.setenv("CONTRACTLENS_AI_MODEL", "m1")
    monkeypatch.setenv("CONTRACTLENS_AI_KEY_FILE", str(key))
    for v in ("CONTRACTLENS_AI_TOKEN_FILE", "CONTRACTLENS_AI_ALLOW_EXTERNAL", "CONTRACTLENS_AI_LOCAL_HOSTS"):
        monkeypatch.delenv(v, raising=False)


def client(provider: Provider | None = None) -> TestClient:
    return TestClient(create_app(httpx.MockTransport(provider) if provider else None))


def test_off_by_default(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("CONTRACTLENS_AI_PROVIDER", raising=False)
    c = client()
    assert c.get("/health").json() == {"status": "ok", "provider": "off"}
    assert c.post("/v1/suggest", json=body()).status_code == 503


def test_locality_is_external_unless_provably_inside_the_deployment() -> None:
    base = {"provider": "openai-compatible", "local_hosts": set()}
    for url, want in [
        ("http://localhost:11434/v1", "local"),
        ("http://127.0.0.1:8000", "local"),
        ("http://10.1.2.3/v1", "local"),
        ("http://[::1]:8080", "local"),
        ("http://vllm:8000/v1", "local"),
        ("http://vllm.ml.svc.cluster.local/v1", "local"),
        ("https://api.example.com/v1", "external"),
        ("https://8.8.8.8/v1", "external"),
        ("", "external"),
    ]:
        assert locality(base | {"base_url": url}) == want, url
    assert locality(base | {"base_url": "https://llm.corp.example", "local_hosts": {"llm.corp.example"}}) == "local"
    assert locality({"provider": "heuristic", "base_url": None, "local_hosts": set()}) == "local"


def test_redaction_drops_pii_defaults_and_secrets() -> None:
    red = Redactor()
    out = red.ty(SRC)
    text = str(out)
    assert "alice@example.com" not in text and "hunter2" not in text and "sk-abcdef" not in text
    email = next(f for f in out["fields"] if f["name"] == "email")
    assert email == {"name": "email", "required": False, "nullable": False, "type": {"kind": "string"}, "pii": True}
    assert red.count >= 2
    assert next(f for f in out["fields"] if f["name"] == "amount")["annotations"] == {"unit": "EUR"}


def test_redaction_matches_the_shared_canary_fixture() -> None:
    # The API's Rust port (crates/server/src/ai.rs) is held to the same fixture.
    red = Redactor()
    out = red.ty(FIXTURE["type"])
    assert out == FIXTURE["redacted"]
    assert red.count == FIXTURE["count"]
    text = json.dumps(out)
    assert not [c for c in CANARIES if c in text]
    assert Redactor().ty(out) == out, "redaction is idempotent"


def test_heuristic_draft_is_reviewable(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    """The heuristic provider passes the API's deterministic candidates through for review (no model, no name matching)."""
    tok = tmp_path / "tok"
    tok.write_text("t0k")
    monkeypatch.setenv("CONTRACTLENS_AI_PROVIDER", "heuristic")
    monkeypatch.setenv("CONTRACTLENS_AI_TOKEN_FILE", str(tok))
    c = client()
    assert c.get("/health").json() == {"status": "ok", "provider": "heuristic", "locality": "local", "externalAllowed": False}
    auth = {"authorization": "Bearer t0k"}
    assert c.post("/v1/suggest", json=body()).status_code == 401
    assert c.post("/v1/suggest", json=body(), headers={"authorization": "Bearer nope"}).status_code == 401
    r = c.post("/v1/suggest", json=body(), headers=auth)
    assert r.status_code == 200, r.text
    d = r.json()
    assert d["reviewRequired"] is True and d["locality"] == "local" and d["redactions"] >= 2
    assert [x["id"] for x in d["ranking"]] == ["d1", "d2"]
    assert d["candidates"] == [] and d["draft"] is None
    # No heuristic name matching any more: nothing beyond what the API offered.
    assert "cast_exact" not in r.text
    # Sample values (or any other unexpected field) are refused.
    assert c.post("/v1/suggest", json=body(samples=[1]), headers=auth).status_code == 422
    # An offered candidate may only cite evidence the request offers.
    bad = [OFFERED[0] | {"evidence": [{"kind": "source_field", "ref": "ghost"}]}]
    r = c.post("/v1/suggest", json=body(candidates=bad), headers=auth)
    assert r.status_code == 422 and "evidence" in r.text


def test_an_external_provider_needs_the_operator_opt_in_and_project_consent(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path, "https://api.example.com/v1")
    p = Provider()
    c = client(p)
    assert c.get("/health").json()["locality"] == "external"
    r = c.post("/v1/suggest", json=body())
    assert r.status_code == 503 and "ALLOW_EXTERNAL" in r.text
    monkeypatch.setenv("CONTRACTLENS_AI_ALLOW_EXTERNAL", "1")
    assert c.get("/health").json()["externalAllowed"] is True
    assert c.post("/v1/suggest", json=body()).status_code == 403
    assert p.requests == [], "nothing reaches the provider before both gates pass"
    r = c.post("/v1/suggest", json=body(policy={"allowExternal": True}))
    assert r.status_code == 200, r.text
    assert r.json()["locality"] == "external" and len(p.requests) == 1


def test_the_prompt_carries_no_canaries_and_the_key_comes_from_the_file(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, caplog: pytest.LogCaptureFixture
) -> None:
    model_env(monkeypatch, tmp_path)
    monkeypatch.setenv("OPENAI_API_KEY", "env-key-must-not-be-used")
    monkeypatch.setenv("CONTRACTLENS_AI_KEY", "env-key-must-not-be-used")
    caplog.set_level(logging.DEBUG)
    p = Provider()
    c = client(p)
    canary_src = {"ref": "a#A", "type": FIXTURE["type"]}
    leaky = [
        OFFERED[0] | {"rationale": "matches bob.canary@example.com token=enumcanary99"},
    ]
    r = c.post(
        "/v1/suggest",
        json=body(source=canary_src, candidates=leaky, questions=[{"about": "", "text": "right? password=hunter2canary"}])
        | {"evidence": EVIDENCE},
    )
    assert r.status_code == 200, r.text
    assert len(p.requests) == 1
    req = p.requests[0]
    assert req.url.path == "/v1/chat/completions"
    assert req.headers["authorization"] == "Bearer file-key-123"
    sent = p.sent()
    assert "env-key-must-not-be-used" not in sent
    assert not [x for x in CANARIES if x in sent], sent
    payload = json.loads(req.content)
    assert payload["model"] == "m1" and payload["temperature"] == 0
    assert payload["response_format"] == {"type": "json_object"}
    logs = caplog.text
    assert not [x for x in CANARIES if x in logs]
    assert "file-key-123" not in logs and "order_id" not in logs


def test_model_output_is_screened(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    reply = {
        "ranking": [{"id": "d2", "rank": 1, "confidence": 0.9}, {"id": "d9", "rank": 2}, {"id": "d1", "rank": "x"}],
        "candidates": [
            {
                "target": "state",
                "expr": {"op": "map_enum", "value": {"op": "field", "path": "status"}, "cases": {"pending": "open", "shipped": "shipped"}},
                "evidence": [{"kind": "source_field", "ref": "status"}],
                "confidence": 0.7,
                "rationale": "labels",
            },
            {
                "target": "state",
                "expr": {"op": "field", "path": "status"},
                "evidence": [{"kind": "annotation", "ref": "source:status#meaning"}],
            },
            {"target": "ghostTarget", "expr": {"op": "field", "path": "status"}},
            {"target": "orderId", "expr": {"op": "shell", "cmd": "rm -rf /"}},
            {"target": "orderId", "expr": {"op": "field", "path": "ghost"}},
            {
                "target": "orderId",
                "expr": {"op": "filter", "value": {"op": "field", "path": "order_id"}, "pred": {"op": "lit", "value": True}, "loss": "x"},
            },
            {"target": "orderId", "expr": {"op": "cast_exact", "value": {"op": "field", "path": "order_id"}, "to": "string"}},
            {"target": "orderId", "expr": "not an object"},
        ],
        "questions": [{"about": "state", "text": "Does 'pending' mean 'open'?"}, {"about": "ghost", "text": "?"}, {"text": ""}],
    }
    c = client(Provider(reply))
    r = c.post("/v1/suggest", json=body())
    assert r.status_code == 200, r.text
    d = r.json()
    assert d["ranking"] == [{"id": "d2", "rank": 1, "confidence": 0.9}]
    assert [(x["target"], x["origin"]) for x in d["candidates"]] == [("state", "model")]
    assert d["candidates"][0]["evidence"] == [{"kind": "source_field", "ref": "status"}]
    reasons = [x["reason"] for x in d["rejected"]]
    assert len(reasons) == 7, reasons
    assert any("did not offer" in x for x in reasons)
    assert any("not a field of the requested target" in x for x in reasons)
    assert any("'shell' is not part of the DSL" in x for x in reasons)
    assert any("'ghost' does not exist" in x for x in reasons)
    assert any("declares loss" in x for x in reasons)
    assert any("cast_exact needs a target type object" in x for x in reasons)
    assert [q["about"] for q in d["questions"]] == ["state"]


@pytest.mark.parametrize(
    "provider",
    [
        Provider(error=httpx.ConnectError("connect failed to 10.0.0.1 with token=abc")),
        Provider(status=500),
        Provider(status=401),
        Provider(httpx.Response(200, text="<html>not json sk-upstream-secret</html>")),
        Provider(httpx.Response(200, json={"choices": []})),
        Provider(httpx.Response(200, json={"choices": [{"message": {"content": None}}]})),
    ],
)
def test_provider_failures_are_one_opaque_502(monkeypatch: pytest.MonkeyPatch, tmp_path: Path, provider: Provider) -> None:
    model_env(monkeypatch, tmp_path)
    r = client(provider).post("/v1/suggest", json=body())
    assert r.status_code == 502
    assert r.json() == {"detail": "provider error"}


def test_unusable_model_answers_are_502_without_echo(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    for content in ["I think you should map sk-upstream-secret", "[1, 2]", "mapping:\n  orderId: {op: shell, cmd: x}\n"]:
        r = client(Provider(content)).post("/v1/suggest", json=body())
        assert r.status_code == 502, content
        assert "sk-upstream-secret" not in r.text and "shell" not in r.text


def test_a_whole_mapping_document_is_screened_and_passed_to_the_api(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    doc = (
        "apiVersion: contractlens.io/v1\nsource: a#A\ntarget: b#B\nmode: explicit_loss\n"
        "lossPolicy: {allow: [status]}\nmapping:\n  orderId: {op: field, path: order_id}\n"
    )
    r = client(Provider(f"```yaml\n{doc}```")).post("/v1/suggest", json=body())
    assert r.status_code == 200, r.text
    d = r.json()
    assert d["draft"] == doc
    assert any("'lossPolicy'" in n for n in d["notes"]) and any("'mode'" in n for n in d["notes"])


def test_draft_screening_rejects_foreign_ops() -> None:
    assert validate_draft("mapping:\n  a: {op: field, path: x}\n") == []
    inv = "invariants:\n  - {name: n, expr: {op: %s, value: {op: field, path: src.x}}}\nmapping:\n  a: {op: field, path: x}\n"
    assert validate_draft(inv % "is_present", {"x"}, {"a"}) == []
    with pytest.raises(ValueError):
        validate_draft(inv % "shell", {"x"}, {"a"})
    for bad in ["mapping:\n  a: {op: shell, cmd: rm}\n", "- 1\n", "mapping: 3\n", "mapping: {}\nhooks: [x]\n"]:
        with pytest.raises(ValueError):
            validate_draft(bad)
    with pytest.raises(ValueError):
        validate_draft("mapping:\n  ghost: {op: field, path: x}\n", {"x"}, {"a"})
    # Literal values and enum case tables are data, not expressions.
    validate_expr({"op": "lit", "value": {"op": "shell"}}, set())
    validate_expr({"op": "map_enum", "value": {"op": "field", "path": "s"}, "cases": {"op": "x"}}, {"s"})
    validate_expr({"op": "cast_exact", "value": {"op": "field", "path": "s"}, "to": {"kind": "string"}}, {"s"})
    nested: dict[str, Any] = {"op": "field", "path": "s"}
    for _ in range(40):
        nested = {"op": "not", "value": nested}
    with pytest.raises(ValueError):
        validate_expr(nested, {"s"})


REPAIR: dict[str, Any] = {
    "obligation": {"id": "collision:state", "kind": "collision", "status": "VIOLATED", "reason": None},
    "source": {"ref": "a", "type": SRC},
    "target": {"ref": "b", "type": TGT},
    "mode": "preserve_selected",
    "mapping": {"state": {"op": "map_enum", "value": {"op": "field", "path": "status"}, "cases": {"pending": "open", "shipped": "open"}}},
    "witnessShape": {"inputs": 2, "paths": ["status"], "kinds": {"status": "enum"}, "absent": [], "differs": ["status"], "error": None},
    "repairs": [{"kind": "declare_loss", "summary": "declare the loss", "weakensContract": True, "reviewerRole": "domain_reviewer"}],
    "evidence": EVIDENCE,
}


def test_repair_candidates_are_typed_and_weakening_is_flagged(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    model_env(monkeypatch, tmp_path)
    reply = {
        "candidates": [
            {
                "patch": {
                    "mapping": {
                        "state": {
                            "op": "map_enum",
                            "value": {"op": "field", "path": "status"},
                            "cases": {"pending": "open", "shipped": "shipped"},
                        }
                    }
                },
                "summary": "map shipped to shipped",
                "reviewerRole": "none",
                "evidence": [{"kind": "source_field", "ref": "status"}],
            },
            {"patch": {"lossPolicy": {"allow": ["status"]}}, "summary": "allow the loss", "weakensContract": False, "reviewerRole": "none"},
            {"patch": {"apiVersion": "v2"}, "summary": "x"},
            {"patch": {"mapping": {"state": {"op": "field", "path": "ghost"}}}, "summary": "x"},
            {"patch": {}, "summary": "nothing"},
            {
                "patch": {"mapping": {"state": {"op": "field", "path": "status"}}},
                "summary": "x",
                "evidence": [{"kind": "rule", "ref": "made:up"}],
            },
        ],
        "questions": [{"about": "status", "text": "Is 'shipped' distinct from 'open' downstream?"}],
    }
    p = Provider(reply)
    c = client(p)
    r = c.post("/v1/repair", json=REPAIR)
    assert r.status_code == 200, r.text
    d = r.json()
    assert [x["summary"] for x in d["candidates"]] == ["map shipped to shipped", "allow the loss"]
    assert all(x["origin"] == "model" for x in d["candidates"])
    assert d["candidates"][0]["weakensContract"] is False and d["candidates"][0]["reviewerRole"] == "none"
    # A loss declaration weakens the contract whatever the model says, and needs a reviewer.
    assert d["candidates"][1]["weakensContract"] is True and d["candidates"][1]["reviewerRole"] == "domain_reviewer"
    assert len(d["rejected"]) == 4
    assert d["questions"][0]["about"] == "status"
    prompt = json.loads(json.loads(p.requests[0].content)["messages"][1]["content"])
    assert prompt["witnessShape"]["differs"] == ["status"]
    assert "inputs" in prompt["witnessShape"] and "values" not in json.dumps(prompt["witnessShape"])


def test_repair_requests_never_carry_witness_values(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("CONTRACTLENS_AI_PROVIDER", "heuristic")
    monkeypatch.delenv("CONTRACTLENS_AI_TOKEN_FILE", raising=False)
    c = client()
    bad = REPAIR | {"witnessShape": REPAIR["witnessShape"] | {"values": [{"status": "pending"}]}}
    assert c.post("/v1/repair", json=bad).status_code == 422
    assert c.post("/v1/repair", json=REPAIR | {"witness": {"inputs": [{"status": "x"}]}}).status_code == 422
    r = c.post("/v1/repair", json=REPAIR)
    assert r.status_code == 200 and r.json()["candidates"] == []


def test_redaction_follows_rust_ty_serialization() -> None:
    # Shapes as serialized by crates/core/src/schema.rs (serde tag "kind", snake_case).
    ty: dict[str, Any] = {
        "kind": "record",
        "closed": True,
        "fields": [
            {
                "name": "lines",
                "required": True,
                "type": {
                    "kind": "vector",
                    "minLen": 1,
                    "maxLen": 50,
                    "unique": True,
                    "item": {"kind": "record", "fields": [{"name": "sku", "type": {"kind": "string", "maxLen": 12}, "required": True}]},
                },
            },
            {"name": "crm_id", "type": {"kind": "identifier", "namespace": "john.doe@example.com-crm", "maxLen": 10}},
            {"name": "contact", "type": {"kind": "string", "format": "mail to alice@example.com", "pattern": "^bob@example\\.com$"}},
            {"name": "price", "type": {"kind": "decimal", "precision": 9, "scale": 2, "maxFractionDigits": 2, "min": "0"}},
            {"name": "addr", "type": {"kind": "ref", "name": "Address"}},
            {"name": "blob", "type": {"kind": "opaque", "reason": "token=abc123 not modelled"}},
        ],
    }
    red = Redactor()
    out = red.ty(ty)
    text = str(out)
    assert "example.com" not in text and "abc123" not in text
    assert out["closed"] is True
    f = {x["name"]: x["type"] for x in out["fields"]}
    assert f["lines"] == {
        "kind": "vector",
        "minLen": 1,
        "maxLen": 50,
        "unique": True,
        "item": {
            "kind": "record",
            "fields": [{"name": "sku", "required": True, "nullable": False, "type": {"kind": "string", "maxLen": 12}}],
        },
    }
    assert f["crm_id"] == {"kind": "identifier", "maxLen": 10, "namespace": "[REDACTED]-crm"}
    assert f["contact"] == {"kind": "string", "format": "mail to [REDACTED]"}
    assert f["price"] == {"kind": "decimal", "precision": 9, "scale": 2, "maxFractionDigits": 2, "min": "0"}
    assert f["addr"] == {"kind": "ref", "name": "Address"}
    assert f["blob"]["kind"] == "opaque" and "abc123" not in f["blob"]["reason"]
    assert red.count >= 4
