from __future__ import annotations

from typing import Any

import pytest
from fastapi.testclient import TestClient

from contractlens_ai.app import create_app, validate_draft
from contractlens_ai.redact import Redactor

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


def test_off_by_default(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("CONTRACTLENS_AI_PROVIDER", raising=False)
    c = TestClient(create_app())
    assert c.get("/health").json()["provider"] == "off"
    r = c.post("/v1/suggest", json={"source": {"ref": "a#A", "type": SRC}, "target": {"ref": "b#B", "type": TGT}})
    assert r.status_code == 503


def test_redaction_drops_pii_defaults_and_secrets() -> None:
    red = Redactor()
    out = red.ty(SRC)
    text = str(out)
    assert "alice@example.com" not in text and "hunter2" not in text and "sk-abcdef" not in text
    email = next(f for f in out["fields"] if f["name"] == "email")
    assert email == {"name": "email", "required": False, "nullable": False, "type": {"kind": "string"}, "pii": True}
    assert red.count >= 2
    assert next(f for f in out["fields"] if f["name"] == "amount")["annotations"] == {"unit": "EUR"}


def test_heuristic_draft_is_reviewable(monkeypatch: pytest.MonkeyPatch, tmp_path: Any) -> None:
    tok = tmp_path / "tok"
    tok.write_text("t0k")
    monkeypatch.setenv("CONTRACTLENS_AI_PROVIDER", "heuristic")
    monkeypatch.setenv("CONTRACTLENS_AI_TOKEN_FILE", str(tok))
    c = TestClient(create_app())
    body = {"source": {"ref": "a#A", "type": SRC}, "target": {"ref": "b#B", "type": TGT}}
    assert c.post("/v1/suggest", json=body).status_code == 401
    r = c.post("/v1/suggest", json=body, headers={"authorization": "Bearer t0k"})
    assert r.status_code == 200, r.text
    d = r.json()
    assert d["reviewRequired"] is True and d["redactions"] >= 2
    assert "exact_minor_units" in d["draft"] and "map_enum" in d["draft"]
    assert any("review every case" in n for n in d["notes"])
    assert c.post("/v1/suggest", json=body | {"samples": [1]}, headers={"authorization": "Bearer t0k"}).status_code == 422


def test_draft_screening_rejects_foreign_ops() -> None:
    validate_draft("mapping:\n  a: {op: field, path: x}\n")
    for bad in ["mapping:\n  a: {op: shell, cmd: rm}\n", "- 1\n", "mapping: 3\n"]:
        with pytest.raises(ValueError):
            validate_draft(bad)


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
