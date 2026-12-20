"""Redaction of schema context before anything reaches a model provider.

Only structure leaves the service: field names, kinds, bounds, enum labels and reviewed
annotations (unit, dimension, meaning). PII-annotated fields are reduced to their kind,
defaults/examples/descriptions/source locations are dropped, and string constants that
look like secrets or personal data are masked. Sample values are never accepted.

The input follows the serde serialization of ``Ty`` in ``crates/core/src/schema.rs``
(tag ``kind``, snake_case variants, camelCase keys). Free-text strings inside a type
(identifier namespace, string format, ref name, opaque reason) are masked; regex patterns
are dropped because masking cannot reliably find personal data inside a regex.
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
# Structural keys of Rust `Ty` variants (decimal bounds are serialized as strings).
STRUCTURAL_KEYS = ("min", "max", "precision", "scale", "maxFractionDigits", "minLen", "maxLen", "unique", "closed")
# Free-text keys of Rust `Ty` variants; masked before they leave the service.
TEXT_KEYS = ("namespace", "format", "name", "reason")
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


def _list(t: dict[str, Any], key: str) -> list[Any]:
    v = t.get(key) or []
    if not isinstance(v, list):
        raise RedactionError(f"invalid schema {key}")
    return v


class Redactor:
    def __init__(self) -> None:
        self.count = 0
        self.fields = 0

    def text(self, s: str) -> str:
        out, n = mask(s)
        self.count += n
        return out[:200]

    def strings(self, v: Any, depth: int = 0) -> Any:
        """Mask every string (and key) of a JSON document, without truncation."""
        if depth > 64:
            raise RedactionError("document too deep")
        if isinstance(v, str):
            out, n = mask(v)
            self.count += n
            return out
        if isinstance(v, list):
            return [self.strings(x, depth + 1) for x in v]
        if isinstance(v, dict):
            return {self.strings(str(k), depth + 1): self.strings(x, depth + 1) for k, x in v.items()}
        return v

    def ty(self, t: Any, depth: int = 0) -> dict[str, Any]:
        if depth > MAX_DEPTH:
            raise RedactionError("schema too deep")
        if not isinstance(t, dict) or not isinstance(t.get("kind"), str):
            raise RedactionError("invalid schema type")
        k = t["kind"]
        out: dict[str, Any] = {"kind": self.text(k)}
        for key in STRUCTURAL_KEYS:
            if isinstance(t.get(key), (bool, int, float)):
                out[key] = t[key]
            elif isinstance(t.get(key), str):
                out[key] = self.text(t[key])
        for key in TEXT_KEYS:
            if isinstance(t.get(key), str):
                out[key] = self.text(t[key])
        if "pattern" in t:
            self.count += 1
        if k == "enum":
            out["values"] = [self.text(str(v)) for v in _list(t, "values")][:500]
        if k == "record":
            out["fields"] = []
            for f in _list(t, "fields"):
                if not isinstance(f, dict):
                    raise RedactionError("invalid schema field")
                self.fields += 1
                if self.fields > MAX_FIELDS:
                    raise RedactionError("schema too large")
                ann = f.get("annotations") or {}
                if not isinstance(ann, dict):
                    raise RedactionError("invalid annotations")
                field: dict[str, Any] = {
                    "name": self.text(str(f.get("name", ""))),
                    "required": bool(f.get("required")),
                    "nullable": bool(f.get("nullable")),
                }
                # `pii` on the field itself marks an already-redacted type (the API redacts
                # before the worker does): redaction is idempotent.
                pii = bool(ann.get("pii")) or f.get("pii") is True
                if pii:
                    kind = f["type"].get("kind") if isinstance(f.get("type"), dict) else None
                    field["type"] = {"kind": self.text(kind) if isinstance(kind, str) else "opaque"}
                    field["pii"] = True
                    self.count += 1
                else:
                    field["type"] = self.ty(f.get("type"), depth + 1)
                kept = (
                    {}
                    if pii
                    else {a: (self.text(v) if isinstance(v, str) else self.strings(v)) for a, v in ann.items() if a in KEEP_ANNOTATIONS}
                )
                if kept:
                    field["annotations"] = kept
                out["fields"].append(field)
        if k == "vector":
            out["item"] = self.ty(t.get("item"), depth + 1)
        return out
