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
# Second hop for compositions: Invoice -> Entry, a renaming that preserves everything.
ENTRY = '{"title":"Entry","type":"object","required":["key","st"],"properties":{"key":{"type":"string","maxLength":20},"st":{"type":"string","enum":["open","done"]}}}'
HOP2 = """apiVersion: contractlens.io/v1
name: invoice-entry
source: acc#Invoice
target: led#Entry
mode: preserve_selected
preserve: [ref, state]
mapping:
  key: {op: field, path: ref}
  st: {op: field, path: state}
"""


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


def test_sdk_operation_set(api_url: str) -> None:
    """CL-FR-31: inspect, plan, verify (witnesses, proof scope), test, compile, compose, drift
    (stale results are never `proved`), cancel and the logical versions of a result."""
    with cl.Client(api_url) as c:
        p = c.create_project("ops")
        erp = c.add_schema(p["id"], "erp", ORDER, "jsonschema")
        c.add_schema(p["id"], "acc", INVOICE, "jsonschema")
        c.add_schema(p["id"], "led", ENTRY, "jsonschema")
        # inspect
        rev = c.inspect_schema(erp["schema"]["id"])
        assert rev["digest"].startswith("sha256:") and "Order" in rev["ir"]["entities"]
        assert c.schema_diagnostics(rev["id"]) is not None
        dry = c.validate_schema(erp["schema"]["id"], ORDER.replace('"void"]', '"void","refunded"]'), "jsonschema")
        assert dry["valid"] is True
        assert len(list(c.schema_revisions(erp["schema"]["id"]))) == 1, "a dry run stores nothing"
        m = c.add_mapping(p["id"], LOSSY)
        sug = c.suggest(m["mapping"]["id"], "erp#Order", "acc#Invoice")
        assert sug["reviewRequired"] is True
        v = c.approve(m["mapping"]["id"], m["revision"]["id"])
        # plan
        assert "collision:status" in c.obligations(v["id"])["obligations"]
        # verify: solver witnesses are interpreter-validated
        r = c.wait(c.verify(v["id"], samples=100)["id"])
        ws = c.witnesses(r.id)
        assert ws and all(w["witness"]["validated"] for w in ws if w["source"] == "solver")
        # test
        t = c.test(
            v["id"], [{"name": "paid", "input": {"id": "A1", "status": "paid"}, "expect": {"ref": "A1", "state": "done"}}], samples=50
        )
        assert t["fixturesPassed"] == 1, t
        # repaired version: logical versions and proof scope
        v2 = c.approve(m["mapping"]["id"], c.add_mapping_revision(m["mapping"]["id"], FIXED)["id"])
        r2 = c.wait(c.verify(v2["id"])["id"])
        assert r2.proved and not r2.stale and r2.gate is not None and r2.gate.eligible, r2
        caps = c.capabilities()
        assert r2.semantics == caps["semantics"] and r2.compiler
        assert r2.solver and r2.solver["version"]
        assert r2.version_ids == [v2["id"]] and r2.ir_digests == [v2["irDigest"]]
        scope = c.proof_scope(r2.id)
        assert scope["irDigests"] == [v2["irDigest"]] and scope["stale"] is False
        assert {x["id"] for x in c.versions(m["mapping"]["id"])} == {v["id"], v2["id"]}
        assert c.version(v2["id"])["irDigest"] == v2["irDigest"]
        assert any(j["id"] == r2.id and j["stale"] is False for j in c.version_jobs(v2["id"]))
        # compose two verified hops
        h2 = c.add_mapping(p["id"], HOP2)
        hv = c.approve(h2["mapping"]["id"], h2["revision"]["id"])
        assert c.wait(c.verify(hv["id"])["id"]).proved
        comp = c.compose(p["id"], "order-entry", [v2["id"], hv["id"]])
        cj = c.wait(comp["job"]["id"])
        assert cj.state == "succeeded" and cj.verdict in cl.VERDICTS, cj
        assert c.composition(comp["composition"]["id"])["stages"] == [v2["id"], hv["id"]]
        # cancel (idempotent; the job may already have finished)
        j = c.verify(v2["id"])
        assert c.cancel(j["id"])["id"] == j["id"]
        assert c.wait(j["id"]).state in ("cancelled", "succeeded")
        # drift: a widened source enum breaks the repaired mapping; its proof becomes stale
        nr = c.add_schema_revision(erp["schema"]["id"], ORDER.replace('"void"]', '"void","refunded"]'), "jsonschema")
        d = c.drift(p["id"], erp["revision"]["id"], nr["id"])
        assert any(a["mappingVersionId"] == v2["id"] for a in d["affectedMappingVersions"]), d
        assert c.drift_results(d["id"])["id"] == d["id"]
        stale = c.job(r2.id)
        assert stale.verdict == "verified", "the verdict is never rewritten"
        assert stale.stale and not stale.proved and "drift" in (stale.stale_reason or "")
        assert stale.gate is not None and not stale.gate.eligible
        with pytest.raises(cl.ApprovalRequired):
            c.compile(v2["id"])


def test_team_tokens_scope_projects(team_api: dict[str, str]) -> None:
    """CL-T-30: the SDK sends the caller's token; another member's project is NOT_FOUND."""
    url = team_api["url"]
    with cl.Client(url, team_api["alice"]) as alice, cl.Client(url, team_api["bob"]) as bob:
        p = alice.create_project("alice-only")
        assert [x["id"] for x in alice.projects()] == [p["id"]]
        assert list(bob.projects()) == []
        with pytest.raises(cl.NotFound):
            bob.project(p["id"])
        with pytest.raises(cl.NotFound):
            bob.add_schema(p["id"], "erp", ORDER, "jsonschema")
    with cl.Client(url) as anon, pytest.raises(cl.Unauthenticated):
        anon.capabilities()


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


def _raw_job(**extra: object) -> dict[str, object]:
    report = {
        "kind": "verification",
        "semantics": "cl-sem-1",
        "compiler": "0.1.0",
        "irDigests": ["sha256:ab"],
        "solver": {"name": "z3", "version": "4.13.3", "mode": "binary"},
        "profile": {"maxVectorItems": 8},
        "assumptions": ["rule"],
        "results": [
            {
                "id": "collision:status",
                "kind": "collision",
                "status": "UNKNOWN",
                "elapsedMs": 3,
                "narrowed": ["items: at most 8 items"],
                "overApproximated": ["pattern"],
                "empirical": {"status": "TESTED_PASS", "samples": 10, "seed": 7},
            }
        ],
    }
    j: dict[str, object] = {
        "id": "job_1",
        "kind": "verification",
        "state": "succeeded",
        "input": {"versionIds": ["ver_1"]},
        "result": {"verdict": "verified", "summary": {}, "report": report},
    }
    j.update(extra)
    return j


def test_stale_results_are_never_proved() -> None:
    fresh = cl._job(_raw_job(stale=False, staleReason=None, gate={"eligible": True, "reason": None}))
    assert fresh.proved and fresh.gate == cl.Gate(True, None)
    stale = cl._job(_raw_job(stale=True, staleReason="drift check drf_1", gate={"eligible": False, "reason": "stale"}))
    assert stale.verdict == "verified" and stale.stale and not stale.proved
    assert stale.stale_reason == "drift check drf_1" and stale.gate == cl.Gate(False, "stale")
    # Older servers only stamp staleAt.
    legacy = cl._job(_raw_job(staleAt=1, staleReason="drift"))
    assert legacy.stale and not legacy.proved and legacy.gate is None
    assert not cl._job(_raw_job(state="running")).proved


def test_job_result_exposes_logical_versions_and_scope() -> None:
    r = cl._job(_raw_job())
    assert r.version_ids == ["ver_1"] and r.ir_digests == ["sha256:ab"]
    assert (r.semantics, r.compiler, r.solver["version"]) == ("cl-sem-1", "0.1.0", "4.13.3")  # type: ignore[index]
    assert r.profile == {"maxVectorItems": 8} and r.assumptions == ["rule"]
    o = r.obligations[0]
    assert o.kind == "collision" and o.narrowed == ["items: at most 8 items"] and o.over_approximated == ["pattern"]
    assert o.empirical == cl.Empirical("TESTED_PASS", 10, 7, None) and o.elapsed_ms == 3
