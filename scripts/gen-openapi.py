"""Regenerate schemas/openapi.json from the axum router in crates/server/src/api.rs."""

import json
import pathlib
import re

root = pathlib.Path(__file__).resolve().parent.parent
src = (root / "crates/server/src/api.rs").read_text(encoding="utf-8")
paths = {}
for m in re.finditer(r'\.route\(\s*"([^"]+)",\s*([^)]+\)(?:\s*\.\w+\([^)]+\))*),?\s*\)', src):
    p, h = m.group(1), m.group(2)
    if p == "/openapi.json":
        continue
    ops = {}
    for meth, fn in re.findall(r"(get|post)\((\w+)\)", h):
        params = [{"name": n, "in": "path", "required": True, "schema": {"type": "string"}} for n in re.findall(r"\{(\w+)\}", p)]
        op = {
            "operationId": fn,
            "parameters": params,
            "responses": {
                "200": {"description": "OK"},
                "default": {
                    "description": "Problem",
                    "content": {"application/problem+json": {"schema": {"$ref": "#/components/schemas/Problem"}}},
                },
            },
        }
        if meth == "post":
            op["parameters"].append(
                {"name": "Idempotency-Key", "in": "header", "required": False, "schema": {"type": "string", "maxLength": 200}}
            )
            op["requestBody"] = {"required": False, "content": {"application/json": {"schema": {"type": "object"}}}}
        if fn == "job_events":
            op["responses"]["200"] = {"description": "Server-sent events; resume with Last-Event-ID", "content": {"text/event-stream": {}}}
        ops[meth] = op
    paths["/v1" + p] = ops
doc = {
    "openapi": "3.1.0",
    "info": {"title": "ContractLens API", "version": "1.0.0"},
    "security": [{"bearer": []}],
    "components": {
        "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}},
        "schemas": {
            "Problem": {
                "type": "object",
                "required": ["type", "title", "status", "code"],
                "properties": {
                    "type": {"type": "string"},
                    "title": {"type": "string"},
                    "status": {"type": "integer"},
                    "code": {
                        "type": "string",
                        "enum": [
                            "INVALID_INPUT",
                            "UNAUTHENTICATED",
                            "NOT_FOUND",
                            "POLICY_DENIED",
                            "CONFLICT",
                            "APPROVAL_REQUIRED",
                            "RESOURCE_LIMIT",
                            "INTERNAL_ERROR",
                        ],
                    },
                    "detail": {"type": "string"},
                    "requestId": {"type": "string"},
                    "errors": {"type": "array", "items": {"type": "object"}},
                },
            }
        },
    },
    "paths": paths,
}
(root / "schemas/openapi.json").write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
print(f"{len(paths)} paths")
