"""SD-04 / §17.2: the SDK is validated against schemas/openapi.json. Every request the client
can send is a documented operation, the error classes cover exactly the Problem codes, and the
status, verdict, job state and job kind enums equal the document's. A change to the API
contract without the matching SDK change fails here."""

from __future__ import annotations

import inspect
import json
import re
from pathlib import Path
from typing import Any

import httpx

import contractlens as cl

ROOT = Path(__file__).resolve().parents[3]
SPEC = json.loads((ROOT / "schemas/openapi.json").read_text(encoding="utf-8"))
SCHEMAS = SPEC["components"]["schemas"]


def documented(method: str, path: str) -> bool:
    for template, ops in SPEC["paths"].items():
        rx = "^" + re.sub(r"\{[^/]+\}", "[^/]+", template) + "$"
        if re.match(rx, path) and method.lower() in ops:
            return True
    return False


def _arg(name: str, annotation: Any) -> Any:
    a = str(annotation)
    if "list" in a:
        return ["job_00000000000000000001", "job_00000000000000000002"]
    if "dict" in a:
        return {}
    if a.startswith("int"):
        return 1
    if a.startswith("bool"):
        return False
    return f"{name}_00000000000000000000"


def test_every_client_call_is_a_documented_operation() -> None:
    calls: list[tuple[str, str]] = []

    def handler(req: httpx.Request) -> httpx.Response:
        calls.append((req.method, req.url.path))
        doc = {
            "id": "job_00000000000000000000",
            "kind": "verification",
            "state": "succeeded",
            "items": [],
            "nextCursor": None,
            "artifacts": [],
            "latestRevisionId": "srv_00000000000000000000",
        }
        return httpx.Response(200, json=doc)

    c = cl.Client("http://sdk.test", transport=httpx.MockTransport(handler))
    skipped = {"request", "paginate", "close"}
    methods = [(n, f) for n, f in inspect.getmembers(cl.Client, inspect.isfunction) if not n.startswith("_") and n not in skipped]
    assert len(methods) > 30
    silent = []
    for name, fn in methods:
        before = len(calls)
        params = [p for p in inspect.signature(fn).parameters.values() if p.name != "self" and p.default is inspect.Parameter.empty]
        r = getattr(c, name)(*[_arg(p.name, p.annotation) for p in params])
        if inspect.isgenerator(r):
            list(r)
        if len(calls) == before:
            silent.append(name)
    assert not silent, f"methods that send no request: {silent}"
    undocumented = sorted({(m, p) for m, p in calls if not documented(m, p)})
    assert not undocumented, f"SDK calls not in schemas/openapi.json: {undocumented}"


def test_error_classes_cover_the_problem_codes() -> None:
    assert set(cl.ERRORS) == set(SCHEMAS["Problem"]["properties"]["code"]["enum"])
    for code, cls in cl.ERRORS.items():
        assert issubclass(cls, cl.ContractLensError), code


def test_enums_match_the_document() -> None:
    job = SCHEMAS["Job"]["properties"]
    assert set(cl.JOB_KINDS) == set(job["kind"]["enum"])
    assert set(cl.JOB_STATES) == set(job["state"]["enum"])
    ob = SCHEMAS["JobObligations"]["properties"]
    assert set(cl.VERDICTS) == {v for v in ob["verdict"]["enum"] if v is not None}
    item = ob["obligations"]["items"]["properties"]
    assert set(cl.STATUSES) == set(item["status"]["enum"])
    assert {"TESTED_PASS", "TESTED_FAIL"} == set(item["empirical"]["properties"]["status"]["enum"])
    view = SCHEMAS["JobView"]["allOf"][1]
    assert {"stale", "staleReason", "gate"} <= set(view["required"])


def test_unknown_problem_codes_fall_back_to_the_base_error() -> None:
    def handler(req: httpx.Request) -> httpx.Response:
        return httpx.Response(409, json={"code": "SOMETHING_NEW", "detail": "x"})

    c = cl.Client("http://sdk.test", transport=httpx.MockTransport(handler))
    try:
        c.capabilities()
    except cl.ContractLensError as e:
        assert type(e) is cl.ContractLensError and e.code == "SOMETHING_NEW"
    else:
        raise AssertionError("no error raised")


def test_new_error_classes_are_raised() -> None:
    for code, cls in [("UNSUPPORTED", cl.Unsupported), ("INCONCLUSIVE", cl.Inconclusive)]:

        def handler(req: httpx.Request, code: str = code) -> httpx.Response:
            return httpx.Response(422, json={"code": code, "detail": "d", "requestId": "r1"})

        c = cl.Client("http://sdk.test", transport=httpx.MockTransport(handler))
        try:
            c.capabilities()
        except cls as e:
            assert e.request_id == "r1"
        else:
            raise AssertionError(code)
