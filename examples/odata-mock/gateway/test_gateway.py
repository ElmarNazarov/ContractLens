"""Offline tests of the request builder and the sandbox gateway (no adapter needed)."""

from __future__ import annotations

import json
import sys
import urllib.error
import urllib.request
from decimal import Decimal
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import gateway  # noqa: E402
from request_builder import build_request, canonical, source_records  # noqa: E402

VALID = {
    "key": "3f2504e0-4f89-11d3-9a0c-0305e82c3301",
    "number": "00000000042",
    "date": "2024-03-01",
    "status": "POSTED",
    "total_minor": 150000,
}


@pytest.fixture()
def gw():
    g = gateway.start()
    yield g
    g.shutdown()
    g.server_close()


def _post(gw, req):
    http = urllib.request.Request(gw.base_url + req.path, data=req.body, method=req.method, headers=dict(req.headers))
    try:
        with urllib.request.urlopen(http) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read())


def test_request_builder_is_pure_and_canonical():
    a = build_request(VALID)
    b = build_request(dict(reversed(list(VALID.items()))))
    assert a == b
    assert a.method == "POST" and a.path == "/portal/invoices"
    assert a.body == canonical(VALID)
    assert dict(a.headers)["Idempotency-Key"] == build_request(VALID).headers[1][1]
    assert build_request({**VALID, "number": "1"}).headers != a.headers


def test_source_records_drop_odata_annotations():
    doc = json.loads((Path(gateway.ENTITY_SETS["Document_SalesInvoice"])).read_text(), parse_float=Decimal)
    recs = source_records(doc)
    assert len(recs) == 3
    assert all("@" not in k for r in recs for k in r)
    assert recs[0]["Total"] == Decimal("1500.00")
    with pytest.raises(ValueError):
        source_records({"error": "x"})


def test_gateway_serves_fixtures_locally(gw):
    assert gw.base_url.startswith("http://127.0.0.1:")
    with urllib.request.urlopen(gw.base_url + "/odata/$metadata") as r:
        assert b"Document_SalesInvoice" in r.read()
    with urllib.request.urlopen(gw.base_url + "/odata/Document_SalesInvoice") as r:
        assert len(json.loads(r.read())["value"]) == 3


def test_sandbox_accepts_valid_and_is_idempotent(gw):
    req = build_request(VALID)
    assert _post(gw, req)[0] == 201
    assert _post(gw, req)[0] == 200
    with urllib.request.urlopen(gw.base_url + "/portal/invoices") as r:
        assert json.loads(r.read()) == [VALID]


@pytest.mark.parametrize(
    "payload, needle",
    [
        ({**VALID, "status": "ARCHIVED"}, "/status"),
        ({**VALID, "extra": 1}, "/extra: not allowed"),
        ({k: v for k, v in VALID.items() if k != "date"}, "/date: required"),
        ({**VALID, "number": "000000000042"}, "/number: longer"),
        ({**VALID, "date": "2024-02-30"}, "/date: not a date"),
        ({**VALID, "total_minor": "150000"}, "/total_minor: expected integer"),
    ],
)
def test_sandbox_rejects_payloads_outside_the_target_schema(gw, payload, needle):
    status, body = _post(gw, build_request(payload))
    assert status == 422
    assert any(needle in e for e in body["errors"]), body


def test_sandbox_refuses_unchecked_keywords():
    with pytest.raises(ValueError):
        gateway.validate("x", {"type": "string", "pattern": "^x$"})
