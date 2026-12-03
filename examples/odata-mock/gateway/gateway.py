"""Local fixture HTTP gateway for the OData -> portal adaptation example.

Serves, on 127.0.0.1 only and from local files (no live endpoint is contacted):

* ``GET  /odata/$metadata``             the mock CSDL document (schemas/metadata.xml)
* ``GET  /odata/Document_SalesInvoice`` the fixture entity set (fixtures/*.json)
* ``POST /portal/invoices``             a sandbox of the target API: the body must satisfy
                                        schemas/portal.schema.json, else 422 with the errors
* ``GET  /portal/invoices``             what the sandbox accepted, for inspection

Run standalone with ``python gateway.py [--port N]``.
"""

from __future__ import annotations

import argparse
import datetime
import json
import re
import threading
from decimal import Decimal
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
EXAMPLE = HERE.parent
ENTITY_SETS = {"Document_SalesInvoice": HERE / "fixtures" / "Document_SalesInvoice.json"}

# Keywords that only annotate a schema; any other keyword the sandbox does not know is an error,
# so it never accepts a payload against a constraint it did not check.
_ANNOTATIONS = {"$schema", "title", "description", "x-identifier"}
_CHECKED = {"type", "enum", "maxLength", "minimum", "maximum", "required", "additionalProperties", "properties", "format"}
_DATE = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def _type_ok(value: Any, t: str) -> bool:
    if t == "null":
        return value is None
    if t == "string":
        return isinstance(value, str)
    if t == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if t == "object":
        return isinstance(value, dict)
    raise ValueError(f"sandbox does not support type {t!r}")


def validate(value: Any, schema: dict[str, Any], at: str = "") -> list[str]:
    """Check `value` against the JSON Schema subset used by the portal schema."""
    unknown = set(schema) - _ANNOTATIONS - _CHECKED
    if unknown:
        raise ValueError(f"sandbox does not support keywords {sorted(unknown)} at {at or '/'}")
    errs: list[str] = []
    where = at or "/"
    if "type" in schema:
        types = schema["type"] if isinstance(schema["type"], list) else [schema["type"]]
        if not any(_type_ok(value, t) for t in types):
            return [f"{where}: expected {'|'.join(types)}"]
    if value is None:
        return errs
    if "enum" in schema and value not in schema["enum"]:
        errs.append(f"{where}: {value!r} is not one of {schema['enum']}")
    if isinstance(value, str):
        if "maxLength" in schema and len(value) > schema["maxLength"]:
            errs.append(f"{where}: longer than {schema['maxLength']}")
        if schema.get("format") == "date":
            try:
                ok = bool(_DATE.match(value)) and datetime.date.fromisoformat(value) is not None
            except ValueError:
                ok = False
            if not ok:
                errs.append(f"{where}: not a date")
        elif "format" in schema:
            raise ValueError(f"sandbox does not support format {schema['format']!r}")
    if isinstance(value, int) and not isinstance(value, bool):
        if "minimum" in schema and value < schema["minimum"]:
            errs.append(f"{where}: below {schema['minimum']}")
        if "maximum" in schema and value > schema["maximum"]:
            errs.append(f"{where}: above {schema['maximum']}")
    if isinstance(value, dict):
        props = schema.get("properties", {})
        errs += [f"{at}/{k}: required" for k in schema.get("required", []) if k not in value]
        if schema.get("additionalProperties") is False:
            errs += [f"{at}/{k}: not allowed" for k in value if k not in props]
        for k, sub in props.items():
            if k in value:
                errs += validate(value[k], sub, f"{at}/{k}")
    return errs


class Gateway(ThreadingHTTPServer):
    def __init__(self, port: int = 0) -> None:
        super().__init__(("127.0.0.1", port), _Handler)
        self.target_schema = json.loads((EXAMPLE / "schemas" / "portal.schema.json").read_text(encoding="utf-8"))
        self.accepted: dict[str, Any] = {}
        self.lock = threading.Lock()

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.server_address[1]}"


class _Handler(BaseHTTPRequestHandler):
    server: Gateway

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002 - stdlib signature
        pass

    def _send(self, status: int, body: bytes, ctype: str = "application/json") -> None:
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def _json(self, status: int, payload: Any) -> None:
        self._send(status, json.dumps(payload, sort_keys=True).encode())

    def do_GET(self) -> None:
        if self.path == "/odata/$metadata":
            self._send(200, (EXAMPLE / "schemas" / "metadata.xml").read_bytes(), "application/xml")
        elif self.path.startswith("/odata/") and self.path[len("/odata/") :] in ENTITY_SETS:
            self._send(200, ENTITY_SETS[self.path[len("/odata/") :]].read_bytes())
        elif self.path == "/portal/invoices":
            with self.server.lock:
                self._json(200, sorted(self.server.accepted.values(), key=lambda r: r["key"]))
        else:
            self._json(404, {"error": "not found"})

    def do_POST(self) -> None:
        if self.path != "/portal/invoices":
            self._json(404, {"error": "not found"})
            return
        if self.headers.get("Content-Type") != "application/json":
            self._json(415, {"error": "expected application/json"})
            return
        key = self.headers.get("Idempotency-Key")
        if not key:
            self._json(400, {"error": "Idempotency-Key header required"})
            return
        raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        try:
            body = json.loads(raw, parse_float=Decimal)
        except ValueError:
            self._json(400, {"error": "invalid JSON"})
            return
        errors = validate(body, self.server.target_schema)
        if errors:
            self._json(422, {"errors": errors})
            return
        with self.server.lock:
            replay = key in self.server.accepted
            self.server.accepted[key] = body
        self._json(200 if replay else 201, {"accepted": True, "idempotencyKey": key})


def start(port: int = 0) -> Gateway:
    gw = Gateway(port)
    threading.Thread(target=gw.serve_forever, daemon=True).start()
    return gw


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--port", type=int, default=8099)
    gw = Gateway(ap.parse_args().port)
    print(f"fixture gateway on {gw.base_url} (local files only)")
    gw.serve_forever()


if __name__ == "__main__":
    main()
