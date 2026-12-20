"""CL-FR-31: typed errors, idempotent retries, paging and polling of the SDK client, without a server."""

from __future__ import annotations

import json
import uuid
from collections.abc import Callable
from typing import Any

import httpx
import pytest

import contractlens as cl


def client(handler: Callable[[httpx.Request], httpx.Response], **kw: Any) -> cl.Client:
    return cl.Client("http://api.test/", transport=httpx.MockTransport(handler), **kw)


class Clock:
    """A fake clock: sleeping advances it, so polling is tested without waiting."""

    def __init__(self, monkeypatch: pytest.MonkeyPatch) -> None:
        self.now, self.slept = 0.0, list[float]()
        monkeypatch.setattr(cl.time, "monotonic", lambda: self.now)
        monkeypatch.setattr(cl.time, "sleep", self.sleep)

    def sleep(self, s: float) -> None:
        self.slept.append(s)
        self.now += s


@pytest.mark.parametrize("code", [*cl.ERRORS, "BRAND_NEW"])
def test_problems_raise_their_typed_error(code: str) -> None:
    p = {"code": code, "detail": "why", "requestId": "req_1", "errors": [{"path": "/a"}]}
    with client(lambda _: httpx.Response(422, json=p)) as c, pytest.raises(cl.ContractLensError) as e:
        c.create_project("x")
    assert type(e.value) is cl.ERRORS.get(code, cl.ContractLensError)
    assert (e.value.status, e.value.code, e.value.detail, e.value.request_id) == (422, code, "why", "req_1")
    assert e.value.errors == [{"path": "/a"}] and str(e.value) == f"{code}: why"


@pytest.mark.parametrize(
    "reply, detail",
    [
        (httpx.Response(502, text="<html>bad gateway</html>"), "<html>bad gateway</html>"),
        (httpx.Response(502, text="x" * 2000), "x" * 500),
        (httpx.Response(503, json=["down"]), '["down"]'),
        (httpx.Response(500, json=None), ""),
        (httpx.Response(500, json={}), ""),
    ],
)
def test_errors_that_are_not_problem_documents(reply: httpx.Response, detail: str) -> None:
    with client(lambda _: reply) as c, pytest.raises(cl.InternalError) as e:
        c.capabilities()
    assert (e.value.status, e.value.detail, e.value.errors) == (reply.status_code, detail, [])


def test_a_raw_download_error_is_typed_too() -> None:
    p = {"code": "NOT_FOUND", "detail": "no bundle"}
    with client(lambda _: httpx.Response(404, json=p)) as c, pytest.raises(cl.NotFound):
        c.download_bundle("bnd_1")


def test_a_lost_answer_is_retried_with_the_same_key() -> None:
    """The caller's key makes a retry after a lost answer return the first job, not a second one."""
    jobs: dict[str, str] = {}
    lost = [True]

    def handler(req: httpx.Request) -> httpx.Response:
        job = jobs.setdefault(req.headers["idempotency-key"], f"job_{len(jobs) + 1}")
        if lost and lost.pop():
            raise httpx.ReadTimeout("answer lost", request=req)
        return httpx.Response(202, json={"id": job})

    with client(handler) as c:
        with pytest.raises(httpx.ReadTimeout):
            c.verify("ver_1", idempotency_key="k1")
        assert len(jobs) == 1, "the client itself sends one request: retrying is the caller's decision"
        assert c.verify("ver_1", idempotency_key="k1")["id"] == "job_1"
    assert list(jobs) == ["k1"]


def test_job_creating_calls_generate_distinct_keys_and_reads_send_none() -> None:
    keys: list[str | None] = []

    def handler(req: httpx.Request) -> httpx.Response:
        keys.append(req.headers.get("idempotency-key"))
        return httpx.Response(200, json={})

    with client(handler) as c:
        for _ in range(2):
            c.verify("ver_1")
            c.compile("ver_1")
            c.compose("prj_1", "n", ["ver_1"])
        assert len({str(uuid.UUID(k)) for k in keys}) == 6
        keys.clear()
        c.capabilities()
        c.create_project("x")
        c.create_project("x", idempotency_key="mine")
    assert keys == [None, None, "mine"]


def test_verify_sends_only_what_was_asked() -> None:
    bodies: list[Any] = []

    def handler(req: httpx.Request) -> httpx.Response:
        bodies.append(json.loads(req.content))
        return httpx.Response(202, json={"id": "job_1"})

    with client(handler) as c:
        c.verify("ver_1")
        c.verify("ver_1", samples=0, profile={"maxVectorItems": 4})
    assert bodies == [{}, {"samples": 0, "profile": {"maxVectorItems": 4}}]


def test_pages_are_followed_and_cursors_escaped() -> None:
    seen: list[dict[str, str]] = []

    def handler(req: httpx.Request) -> httpx.Response:
        seen.append(dict(req.url.params))
        last = "cursor" in req.url.params
        return httpx.Response(200, json={"items": [{"id": len(seen)}], "nextCursor": None if last else "a+b&limit=1"})

    with client(handler) as c:
        assert [x["id"] for x in c.paginate("/v1/things?kind=x", limit=7)] == [1, 2]
    assert seen == [{"kind": "x", "limit": "7"}, {"kind": "x", "limit": "7", "cursor": "a+b&limit=1"}]


@pytest.mark.parametrize("state", cl.TERMINAL)
def test_wait_polls_with_backoff_until_a_terminal_state(monkeypatch: pytest.MonkeyPatch, state: str) -> None:
    clock = Clock(monkeypatch)
    states = ["queued"] + ["running"] * 10 + [state]

    def handler(req: httpx.Request) -> httpx.Response:
        j = {"id": "job_1", "kind": "verification", "state": states.pop(0), "error": {"code": "RESOURCE_LIMIT"}}
        return httpx.Response(200, json=j)

    with client(handler) as c:
        r = c.wait("job_1", interval=1)
    assert r.state == state and not r.proved and r.error == {"code": "RESOURCE_LIMIT"} and states == []
    assert clock.slept[:3] == [1, 1.5, 2.25] and max(clock.slept) == 5 and clock.slept == sorted(clock.slept)


def test_wait_times_out_and_passes_errors_on(monkeypatch: pytest.MonkeyPatch) -> None:
    clock = Clock(monkeypatch)
    with client(lambda _: httpx.Response(200, json={"id": "job_1", "kind": "compile", "state": "running"})) as c:
        with pytest.raises(TimeoutError, match="job job_1 is still running"):
            c.wait("job_1", timeout=10, interval=2)
    assert 10 < clock.now < 20
    with client(lambda _: httpx.Response(401, json={"code": "UNAUTHENTICATED", "detail": "expired"})) as c:
        with pytest.raises(cl.Unauthenticated):
            c.wait("job_1")


def test_the_token_is_sent_only_when_given_and_not_to_redirects() -> None:
    seen: list[httpx.Request] = []

    def handler(req: httpx.Request) -> httpx.Response:
        seen.append(req)
        return httpx.Response(200, json={})

    with client(handler, token="secret-1") as c:
        c.capabilities()
    with client(handler) as c:
        c.capabilities()
    assert [r.headers.get("authorization") for r in seen] == ["Bearer secret-1", None]
    assert str(seen[0].url) == "http://api.test/v1/capabilities"

    def redirect(req: httpx.Request) -> httpx.Response:
        seen.append(req)
        return httpx.Response(302, headers={"location": "https://evil.example.com/"}, json={})

    seen.clear()
    with client(redirect, token="secret-1") as c:
        c.capabilities()
    assert [r.url.host for r in seen] == ["api.test"]
