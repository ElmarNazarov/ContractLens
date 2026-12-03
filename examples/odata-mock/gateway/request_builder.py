"""Pure request builder for the OData -> portal adaptation example (no I/O).

`source_records` turns an OData v4 JSON entity-set response into source payloads for the
generated adapter; `build_request` turns a mapped target payload into the HTTP request for
the target API. Both are deterministic functions of their inputs, so they can be tested and
replayed without a network.
"""

from __future__ import annotations

import hashlib
import json
from dataclasses import dataclass
from decimal import Decimal
from typing import Any


@dataclass(frozen=True)
class Request:
    method: str
    path: str
    headers: tuple[tuple[str, str], ...]
    body: bytes


def _default(o: Any) -> Any:
    if isinstance(o, Decimal):
        return str(o)
    raise TypeError(f"{type(o).__name__} is not JSON serializable")


def canonical(payload: Any) -> bytes:
    """Canonical JSON bytes: sorted keys, no insignificant whitespace, exact decimals."""
    return json.dumps(payload, default=_default, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def source_records(odata: dict[str, Any]) -> list[dict[str, Any]]:
    """Entity-set records without OData control/annotation members (`@odata.*`, `X@odata.*`).

    Navigation links are annotations, not payload: the schema retains navigation properties as
    unsupported constructs, so they are never passed to the adapter.
    """
    value = odata.get("value")
    if not isinstance(value, list):
        raise ValueError("OData response has no `value` array")
    return [{k: v for k, v in rec.items() if "@" not in k} for rec in value]


def build_request(target: dict[str, Any], path: str = "/portal/invoices") -> Request:
    """POST request for one mapped target payload.

    The idempotency key is derived from the canonical body, so a retried delivery of the same
    payload is recognisable by the target and the request is a pure function of its input.
    """
    body = canonical(target)
    key = hashlib.sha256(body).hexdigest()
    headers = (
        ("Content-Type", "application/json"),
        ("Idempotency-Key", key),
    )
    return Request("POST", path, headers, body)
