"""Redaction of schema context before anything reaches a model provider.

Only structure leaves the service: field names, kinds, bounds, enum labels and reviewed
annotations (unit, dimension, meaning). PII-annotated fields are reduced to their kind,
defaults/examples/descriptions/source locations are dropped, and string constants that
look like secrets or personal data are masked. Sample values are never accepted.
"""

from __future__ import annotations

import re
from typing import Any

SECRETISH = [
    re.compile(r"(?i)\b(?:api[_-]?key|secret|token|password|passwd)\b\s*[:=]\s*\S+"),
    re.compile(r"\b[A-Za-z0-9+/]{32,}={0,2}\b"),
    re.compile(r"\b[\w.+-]+@[\w-]+\.[\w.]+\b"),
    re.compile(r"\b(?:\d[ -]?){13,19}\b"),
    re.compile(r"\bAKIA[0-9A-Z]{16}\b"),
]
KEEP_ANNOTATIONS = {"unit", "dimension", "meaning", "identity"}
MAX_DEPTH = 16
MAX_FIELDS = 2000


class RedactionError(ValueError):
    pass


def mask(s: str) -> tuple[str, int]:
    n = 0
    for rx in SECRETISH:
        s, k = rx.subn("[REDACTED]", s)
        n += k
    return s, n


class Redactor:
    def __init__(self) -> None:
        self.count = 0
        self.fields = 0

    def text(self, s: str) -> str:
        out, n = mask(s)
        self.count += n
        return out[:200]

    def ty(self, t: Any, depth: int = 0) -> dict[str, Any]:
        if depth > MAX_DEPTH:
            raise RedactionError("schema too deep")
        if not isinstance(t, dict) or not isinstance(t.get("kind"), str):
            raise RedactionError("invalid schema type")
        k = t["kind"]
        out: dict[str, Any] = {"kind": k}
        for key in ("min", "max", "precision", "scale", "minLen", "maxLen", "maxItems", "minItems", "namespace", "format"):
            if key in t:
                out[key] = t[key]
        if k == "enum":
            out["values"] = [self.text(str(v)) for v in t.get("values", [])][:500]
        if k == "record":
            out["fields"] = []
            for f in t.get("fields", []):
                self.fields += 1
                if self.fields > MAX_FIELDS:
                    raise RedactionError("schema too large")
                ann = f.get("annotations") or {}
                field: dict[str, Any] = {
                    "name": self.text(str(f.get("name", ""))),
                    "required": bool(f.get("required")),
                    "nullable": bool(f.get("nullable")),
                }
                if ann.get("pii"):
                    field["type"] = {"kind": f.get("type", {}).get("kind", "opaque")}
                    field["pii"] = True
                    self.count += 1
                else:
                    field["type"] = self.ty(f.get("type"), depth + 1)
                kept = (
                    {}
                    if ann.get("pii")
                    else {a: (self.text(v) if isinstance(v, str) else v) for a, v in ann.items() if a in KEEP_ANNOTATIONS}
                )
                if kept:
                    field["annotations"] = kept
                out["fields"].append(field)
        for key in ("items", "values_type", "value"):
            if isinstance(t.get(key), dict):
                out[key] = self.ty(t[key], depth + 1)
        return out
