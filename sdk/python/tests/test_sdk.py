from __future__ import annotations

import pytest

import contractlens as cl

ORDER = '{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}'
INVOICE = '{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}'
BASE = """apiVersion: contractlens.io/v1
name: order-invoice
source: erp#Order
target: acc#Invoice
mode: preserve_selected
preserve: [id, {PRESERVE}]
mapping:
  ref: {op: field, path: id}
  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}
"""
LOSSY = BASE.replace("{PRESERVE}", "status")
FIXED = BASE.replace("{PRESERVE}", "{path: status, equiv: [[paid, void]]}") + "lossPolicy: {reviewer: finance}\n"


def test_sdk_lifecycle(api_url: str) -> None:
    with cl.Client(api_url) as c:
        p = c.create_project("sdk", idempotency_key="k1")
        assert c.create_project("sdk", idempotency_key="k1")["id"] == p["id"]
        with pytest.raises(cl.Conflict):
            c.create_project("other", idempotency_key="k1")
        c.add_schema(p["id"], "erp", ORDER, "jsonschema")
        c.add_schema(p["id"], "acc", INVOICE, "jsonschema")
        m = c.add_mapping(p["id"], LOSSY)
        v = c.approve(m["mapping"]["id"], m["revision"]["id"])
        r = c.wait(c.verify(v["id"], samples=100)["id"])
        assert r.verdict == "rejected" and not r.proved
        assert [o.id for o in r.counterexamples()] == ["collision:status"]
        assert r.counterexamples()[0].witness["validated"] is True
        with pytest.raises(cl.ApprovalRequired) as e:
            c.compile(v["id"])
        assert e.value.status == 409 and e.value.request_id

        rev = c.add_mapping_revision(m["mapping"]["id"], FIXED)
        v2 = c.approve(m["mapping"]["id"], rev["id"])
        r2 = c.wait(c.verify(v2["id"])["id"])
        assert r2.proved, r2.summary
        cj = c.wait(c.compile(v2["id"], ["wasm"])["id"])
        assert cj.state == "succeeded"
        arts = c.artifacts(cj.id)
        wasm = c.download_artifact(cj.id, next(i for i, a in enumerate(arts) if a["path"] == "wasm/mapping.wasm"))
        assert wasm[:4] == b"\0asm"
        b = c.bundle(v2["id"])
        assert c.download_bundle(b["id"])[:2] == b"PK"
        assert c.verify_bundle(b["id"], replay=True)["valid"] is True
        assert len(list(c.paginate(f"/v1/projects/{p['id']}/audit", limit=2))) >= 3
        assert c.revoke(v2["id"], "contract changed")["revokedAt"]
        with pytest.raises(cl.ApprovalRequired):
            c.bundle(v2["id"])
        assert any(e["action"] == "mapping.revoke" for e in c.audit_export(p["id"]))
        with pytest.raises(cl.NotFound):
            c.job("job_00000000000000000000")
        with pytest.raises(cl.InvalidInput):
            c.add_mapping(p["id"], "not: [valid")


def test_job_result_exposes_narrowed_scope() -> None:
    raw = {
        "id": "job_1",
        "kind": "verification",
        "state": "succeeded",
        "result": {"verdict": "inconclusive", "summary": {}, "report": {"results": [], "narrowedScope": ["items: at most 8 items"]}},
    }
    r = cl._job(raw)
    assert r.narrowed_scope == ["items: at most 8 items"] and not r.proved
    raw["result"]["report"].pop("narrowedScope")
    assert cl._job(raw).narrowed_scope == []
