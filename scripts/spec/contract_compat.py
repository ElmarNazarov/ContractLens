"""Contract compatibility check (SD-04): the published contracts in schemas/ have no breaking change against
an earlier revision, unless the change is listed with a reason in specs/contract-breaks.json.

Usage:
  python scripts/spec/contract_compat.py             compare the working tree with the latest release tag
                                                     (vX.Y.Z) in the history of HEAD or, before the first
                                                     release, with the merge base of HEAD and origin/main
  --main REV                                         another main branch or commit for that merge base
  --base REV                                         compare with exactly this revision
  --root DIR                                         check another repository (used by the tests)

Exit code: 0 compatible, 1 findings, 2 the check could not run (no base, unreadable contract or list).

A change is breaking when a client of the old contract can fail with the new one. For an input (request,
tool arguments, a document that users write) every value that was valid must stay valid. For an output
(response, tool result, a document that the product writes) every value that is valid now must have been
valid before. Documents that are written and read again are checked as both. A removed property, parameter,
operation, tool or file is always breaking, also where the schema alone would allow it.

BREAKING findings are such changes. REVIEW findings are changes this check cannot judge: unknown keywords,
unresolved references, combinations it cannot merge. Both fail. The rules err on the side of a finding.
Titles, descriptions and examples are not compared.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from collections.abc import Callable, Iterable, Iterator
from dataclasses import dataclass, replace
from fractions import Fraction
from pathlib import Path
from typing import Any
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[2]
SCHEMAS = "schemas"
ACCEPTED = "specs/contract-breaks.json"
MAIN = "origin/main"
RELEASE_TAG = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")

INPUT, OUTPUT = "input", "output"
OPENAPI, MCP = "openapi", "mcp"
# Every published contract and how its data flows. A file that is not listed here fails the check. Users
# write mappings, loss policies and fixtures. The other documents are written by the product and read again:
# stored results and reports by later commands, the IRs from bundles, stores and imports, the manifest by
# "bundle verify".
CONTRACTS: dict[str, tuple[str, ...]] = {
    "schemas/openapi.json": (OPENAPI,),
    "schemas/mcp/tools.v1.json": (MCP,),
    "schemas/mapping/mapping.v1.json": (INPUT,),
    "schemas/loss/loss-policy.v1.json": (INPUT,),
    "schemas/fixtures/fixtures.v1.json": (INPUT,),
    "schemas/bundle/manifest.v1.json": (INPUT, OUTPUT),
    "schemas/obligation/obligation.v1.json": (INPUT, OUTPUT),
    "schemas/result/report.v1.json": (INPUT, OUTPUT),
    "schemas/result/result.v1.json": (INPUT, OUTPUT),
    "schemas/schema-ir/schema-ir.v1.json": (INPUT, OUTPUT),
    "schemas/transform-ir/transform-ir.v1.json": (INPUT, OUTPUT),
}

Schema = dict[str, Any]

TYPES = {"null", "boolean", "integer", "number", "string", "array", "object"}
ANY_TYPE = TYPES - {"integer"}  # number includes integer
NUMERIC = {"integer", "number"}
ANNOTATIONS = {"title", "description", "examples", "example", "deprecated", "$comment", "$defs", "definitions"}
UNIONS = ("anyOf", "oneOf")
COUNTS = {"minLength": "string", "maxLength": "string", "minItems": "array", "maxItems": "array", "minProperties": "object", "maxProperties": "object"}
LOWER, UPPER = ("minimum", "exclusiveMinimum"), ("maximum", "exclusiveMaximum")
COMPARED = {
    "type", "enum", "default", "pattern", "format", "multipleOf", "uniqueItems", "items", "prefixItems",
    "properties", "required", "additionalProperties", *UNIONS, *COUNTS, *LOWER, *UPPER,
}  # fmt: skip
MAX_DEPTH = 60

METHODS = ("get", "put", "post", "delete", "options", "head", "patch", "trace")


class CheckError(Exception):
    """The check could not run: no base revision, an unreadable contract or list."""


class Unclear(Exception):
    """A construct that this check does not understand; reported as a change that needs review."""


@dataclass(frozen=True, order=True)
class Finding:
    file: str
    pointer: str  # JSON pointer; tools, parameters and templates are named instead of numbered
    message: str
    breaking: bool = True

    def __str__(self) -> str:
        return f"{self.file}#{self.pointer}: {self.message}"


# ---------------------------------------------------------------------------------------------
# JSON helpers


def canon(value: Any) -> str:
    return json.dumps(value, sort_keys=True)


def show(value: Any) -> str:
    text = canon(value)
    return text if len(text) <= 200 else text[:200] + "..."


def esc(name: str) -> str:
    return name.replace("~", "~0").replace("/", "~1")


def without(schema: Schema, *keys: str) -> Schema:
    return {k: v for k, v in schema.items() if k not in keys}


def mapping(value: Any, what: str) -> dict[str, Any]:
    if value is None:
        return {}
    if not isinstance(value, dict):
        raise Unclear(f"{what} is not an object")
    return value


def named(values: Any, what: str, name: Callable[[dict[str, Any]], str]) -> dict[str, dict[str, Any]]:
    """A list of objects by their name; a name that occurs twice cannot be compared."""
    out: dict[str, dict[str, Any]] = {}
    if not isinstance(values, list | None):
        raise Unclear(f"{what} is not a list")
    for item in values or []:
        try:
            key = name(mapping(item, what))
        except KeyError as exc:
            raise Unclear(f"an entry of {what} has no {exc}") from exc
        if key in out:
            raise Unclear(f"{what} lists {key} twice")
        out[key] = item
    return out


# ---------------------------------------------------------------------------------------------
# Reading a schema


def is_number(value: Any) -> bool:
    return isinstance(value, int | float) and not isinstance(value, bool)


def is_count(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def is_schema(value: Any) -> bool:
    return isinstance(value, dict | bool)


def is_schemas(value: Any) -> bool:
    return isinstance(value, list) and all(is_schema(x) for x in value)


def is_reference(value: Any) -> bool:
    return isinstance(value, dict) and value.keys() - ANNOTATIONS == {"$ref"} and isinstance(value["$ref"], str)


def is_types(value: Any) -> bool:
    names = value if isinstance(value, list) else [value]
    return bool(names) and all(isinstance(x, str) and x in TYPES for x in names)


SHAPES: dict[str, Callable[[Any], bool]] = {
    "type": is_types,
    "enum": lambda v: isinstance(v, list),
    "$ref": lambda v: isinstance(v, str),
    "pattern": lambda v: isinstance(v, str),
    "format": lambda v: isinstance(v, str),
    "uniqueItems": lambda v: isinstance(v, bool),
    "multipleOf": lambda v: is_number(v) and v > 0,
    "required": lambda v: isinstance(v, list) and all(isinstance(x, str) for x in v),
    "properties": lambda v: isinstance(v, dict) and all(is_schema(x) for x in v.values()),
    "additionalProperties": is_schema,
    "items": is_schema,
    "prefixItems": is_schemas,
    "allOf": is_schemas,
    "anyOf": lambda v: is_schemas(v) and bool(v),
    "oneOf": lambda v: is_schemas(v) and bool(v),
    **dict.fromkeys(COUNTS, is_count),
    **dict.fromkeys((*LOWER, *UPPER), is_number),
}


class Document:
    """One JSON document whose schemas may refer to other parts of it."""

    def __init__(self, root: Any) -> None:
        self.root = root
        self._plain: dict[str, Schema | None] = {}

    def lookup(self, ref: str) -> Any:
        if ref != "#" and not ref.startswith("#/"):
            raise Unclear(f"the reference {ref} is not a path in the same document")
        at = self.root
        for part in unquote(ref).split("/")[1:]:
            key = part.replace("~1", "/").replace("~0", "~")
            if isinstance(at, dict) and key in at:
                at = at[key]
            elif isinstance(at, list) and key.isdigit() and int(key) < len(at):
                at = at[int(key)]
            else:
                raise Unclear(f"the reference {ref} does not resolve")
        return at

    def follow(self, value: Any, what: str) -> dict[str, Any]:
        """An OpenAPI object (parameter, response, ...) with its reference resolved."""
        seen: set[str] = set()
        node = mapping(value, what)
        while "$ref" in node:
            ref = str(node["$ref"])
            if ref in seen:
                raise Unclear(f"the reference {ref} is circular")
            seen.add(ref)
            node = mapping(self.lookup(ref), what)
        return node

    def plain(self, schema: Any) -> Schema | None:
        """The schema as one object without annotations, $ref, allOf and const; None when no value is valid."""
        key = canon(schema)
        if key not in self._plain:
            parts = list(self._parts(schema, ()))
            self._plain[key] = None if None in parts else merge([p for p in parts if p])
        return self._plain[key]

    def _parts(self, schema: Any, seen: tuple[str, ...]) -> Iterator[Schema | None]:
        if isinstance(schema, bool):
            yield {} if schema else None
            return
        if not isinstance(schema, dict):
            raise Unclear("a schema is neither an object nor a boolean")
        for key, valid in SHAPES.items():
            if key in schema and not valid(schema[key]):
                raise Unclear(f"the value of {key} is malformed")
        own = {k: v for k, v in schema.items() if k not in ANNOTATIONS and k not in ("$ref", "allOf", "const")}
        yield own
        if "const" in schema:
            yield {"enum": [schema["const"]]}
        if "$ref" in schema:
            ref = schema["$ref"]
            if ref in seen:
                raise Unclear(f"the reference {ref} is circular")
            yield from self._parts(self.lookup(ref), (*seen, ref))
        for part in schema.get("allOf", []):
            yield from self._parts(part, seen)


def merge(parts: list[Schema]) -> Schema:
    """One schema that is valid exactly where all parts are."""
    if len(parts) < 2:
        return parts[0] if parts else {}
    for part in parts:
        if canon(part.get("additionalProperties", True)) not in ("true", "{}"):
            others = {name for p in parts for name in p.get("properties", {})}
            if not others <= part.get("properties", {}).keys():
                raise Unclear("allOf combines additionalProperties with properties of another part")
    if any("prefixItems" in p for p in parts) and sum("items" in p or "prefixItems" in p for p in parts) > 1:
        raise Unclear("allOf combines several rules for array items")
    out: Schema = {}
    for part in parts:
        for key, value in part.items():
            out[key] = merge_keyword(key, out[key], value) if key in out else value
    return out


def merge_keyword(key: str, a: Any, b: Any) -> Any:
    if canon(a) == canon(b):
        return a
    if key == "required":
        return sorted({*a, *b})
    if key == "properties":
        return {name: both(a.get(name, True), b.get(name, True)) for name in [*a, *(n for n in b if n not in a)]}
    if key == "items":
        return both(a, b)
    if key == "additionalProperties" and (a in (True, {}) or b in (True, {})):
        return b if a in (True, {}) else a
    if key == "enum":
        return [v for v in a if canon(v) in map(canon, b)]
    if key == "type":
        x, y = ({v} if isinstance(v, str) else set(v) for v in (a, b))
        return sorted(t for t in x | y if covers(t, x) and covers(t, y))
    if key == "uniqueItems":
        return True
    if key in LOWER or key.startswith("min"):
        return max(a, b)
    if key in UPPER or key.startswith("max"):
        return min(a, b)
    raise Unclear(f"allOf combines different values of {key}")


def both(a: Any, b: Any) -> Any:
    if a is True or a == {}:
        return b
    if b is True or b == {} or canon(a) == canon(b):
        return a
    return {"allOf": [a, b]}


def type_of(value: Any) -> str:
    if value is None:
        return "null"
    for cls, name in ((bool, "boolean"), (int, "integer"), (float, "number"), (str, "string"), (list, "array")):
        if isinstance(value, cls):
            return name
    return "object"


def covers(kind: str, kinds: set[str]) -> bool:
    return kind in kinds or (kind == "integer" and "number" in kinds)


def types(schema: Schema) -> set[str]:
    if "type" in schema:
        names = {schema["type"]} if isinstance(schema["type"], str) else set(schema["type"])
        return names - {"integer"} if "number" in names else names
    return {type_of(v) for v in schema["enum"]} if "enum" in schema else set(ANY_TYPE)


def finite(schema: Schema) -> list[Any] | None:
    """The only values the schema can accept, when it names them."""
    kinds = types(schema)
    if "enum" in schema:
        return [v for v in schema["enum"] if covers(type_of(v), kinds)]
    if kinds <= {"null", "boolean"}:
        return [v for v in (None, False, True) if type_of(v) in kinds]
    return None


def bound(schema: Schema, keys: tuple[str, str], sign: int) -> tuple[Fraction, bool] | None:
    """The tightest bound, larger is tighter: (value, exclusive)."""
    found = [(sign * Fraction(str(schema[k])), k == keys[1]) for k in keys if k in schema]
    return max(found, default=None)


def describe(schema: Schema) -> str:
    values = finite(schema)
    if values is not None:
        return "the value " + ", ".join(show(v) for v in values)
    if types(schema) == {"object"}:
        required = schema.get("required", [])
        props = schema.get("properties", {})
        tags = {n: props[n]["const"] for n in required if isinstance(props.get(n), dict) and "const" in props[n]}
        if tags:
            return f"the variant {show(tags)}"
        if required:
            return "the variant with " + ", ".join(show(n) for n in required)
    return "type " + ", ".join(sorted(types(schema)))


def apart(a: Any, doc_a: Document, b: Any, doc_b: Document, depth: int = 0) -> bool:
    """True when it is certain that no value is valid under both schemas."""
    if depth > 8:
        return False
    try:
        x, y = doc_a.plain(a), doc_b.plain(b)
    except Unclear:
        return False
    if x is None or y is None:
        return True
    for key in UNIONS:
        if key in x:
            return all(apart(both(without(x, key), v), doc_a, y, doc_b, depth + 1) for v in x[key])
        if key in y:
            return all(apart(x, doc_a, both(without(y, key), v), doc_b, depth + 1) for v in y[key])
    kinds_x, kinds_y = types(x), types(y)
    if not any(covers(t, kinds_y) for t in kinds_x) and not any(covers(t, kinds_x) for t in kinds_y):
        return True
    values_x, values_y = finite(x), finite(y)
    if values_x is not None and values_y is not None:
        return not {canon(v) for v in values_x} & {canon(v) for v in values_y}
    if kinds_x != {"object"} or kinds_y != {"object"}:
        return False
    props_x, props_y = x.get("properties", {}), y.get("properties", {})
    required_x, required_y = set(x.get("required", [])), set(y.get("required", []))
    if x.get("additionalProperties") is False and not required_y <= props_x.keys():
        return True
    if y.get("additionalProperties") is False and not required_x <= props_y.keys():
        return True
    shared = (required_x | required_y) & props_x.keys() & props_y.keys()
    return any(apart(props_x[n], doc_a, props_y[n], doc_b, depth + 1) for n in sorted(shared))


# ---------------------------------------------------------------------------------------------
# Comparing two schemas


class Comparison:
    """The schemas of one contract, old against new. The prefix is the place of the document in the file."""

    def __init__(self, file: str, old: Any, new: Any, prefix: str = "") -> None:
        self.file, self.prefix = file, prefix
        self.old, self.new = Document(old), Document(new)
        self._equal: set[str] = set()  # references that lead to equal schemas
        self._exclusive: dict[tuple[str, str], bool] = {}  # oneOf schemas whose variants exclude each other
        # Recursive schemas: a pair that is being compared is assumed to be compatible when it occurs again.
        # A result that used such an assumption is kept only until the outermost pair it relies on is decided.
        # That is sound only when a property or an item lies between: a schema that refers to itself for the
        # same value defines nothing.
        self._active: dict[tuple[str, str, str], tuple[int, int]] = {}  # pair -> (depth, value nesting)
        self._nesting = 0
        self._assumed = MAX_DEPTH  # depth of the outermost assumption used so far
        self._done: dict[tuple[str, str, str], tuple[int, str, list[Finding]]] = {}
        self._relying: dict[int, list[tuple[str, str, str]]] = {}  # depth -> results that rely on it

    def breaking(self, at: str, message: str) -> Finding:
        return Finding(self.file, at, message)

    def review(self, at: str, message: str) -> Finding:
        return Finding(self.file, at, message, breaking=False)

    # Equality, references included -----------------------------------------------------------

    def same(self, old: Any, new: Any) -> bool:
        seen: set[str] = set()
        if not self._same(old, new, seen):
            return False
        self._equal |= seen
        return True

    def _same(self, a: Any, b: Any, seen: set[str]) -> bool:
        if isinstance(a, list) and isinstance(b, list):
            return len(a) == len(b) and all(self._same(x, y, seen) for x, y in zip(a, b, strict=True))
        if not isinstance(a, dict) or not isinstance(b, dict):
            return canon(a) == canon(b)
        if a.keys() != b.keys() or not all(self._same(a[k], b[k], seen) for k in a):
            return False
        ref = a.get("$ref")
        if not isinstance(ref, str) or ref in seen or ref in self._equal:
            return True
        seen.add(ref)
        try:
            return self._same(self.old.lookup(ref), self.new.lookup(ref), seen)
        except Unclear:
            return False

    def rest(self, old: dict[str, Any], new: dict[str, Any], known: Iterable[str], at: str) -> list[Finding]:
        """Keys without a rule of their own: any change needs review."""
        out = []
        for key in sorted((old.keys() | new.keys()) - set(known)):
            if (key in old) != (key in new) or not self.same(old.get(key), new.get(key)):
                out.append(self.review(at, f"{key} changed: {show(old.get(key))} -> {show(new.get(key))}"))
        return out

    # Containment -----------------------------------------------------------------------------

    def check(self, flow: str, old: Any, new: Any, at: str) -> list[Finding]:
        if is_reference(old) and is_reference(new) and old["$ref"] == new["$ref"]:
            at = self.prefix + old["$ref"][1:]
        pair = (flow, canon(old), canon(new))
        if pair in self._active:
            depth, nesting = self._active[pair]
            if nesting == self._nesting:
                return [self.review(at, f"{flow}: cannot be compared: the schema refers to itself for the same value")]
            self._assumed = min(self._assumed, depth)
            return []
        if self.same(old, new):
            return []
        if pair in self._done:
            assumed, place, found = self._done[pair]
            self._assumed = min(self._assumed, assumed)
            return found if place == at else [moved(f, place, at) for f in found]
        depth = len(self._active)
        if depth >= MAX_DEPTH:
            return [self.review(at, f"{flow}: the schemas are nested too deeply to be compared")]
        outer, self._assumed = self._assumed, MAX_DEPTH
        self._active[pair] = (depth, self._nesting)
        found = list(dict.fromkeys(self._compare(flow, old, new, at)))
        del self._active[pair]
        level = self._assumed if self._assumed < depth else MAX_DEPTH
        relying = self._relying.pop(depth, [])
        for key in relying:
            if found:
                del self._done[key]  # the assumption was wrong
            else:
                self._done[key] = (level, *self._done[key][1:])
        self._done[pair] = (level, at, found)
        if level < MAX_DEPTH:
            self._relying.setdefault(level, []).extend([pair, *([] if found else relying)])
        self._assumed = min(outer, level)
        return found

    def _pair(self, flow: str, sub: Any, sup: Any, at: str) -> list[Finding]:
        """Every value of sub must be valid under sup."""
        return self.check(flow, sub, sup, at) if flow == INPUT else self.check(flow, sup, sub, at)

    def _compare(self, flow: str, old: Any, new: Any, at: str) -> list[Finding]:
        try:
            a, b = self.old.plain(old), self.new.plain(new)
        except Unclear as exc:
            return [self.review(at, f"{flow}: cannot be compared: {exc}")]
        sub, sup = (a, b) if flow == INPUT else (b, a)
        if sub is None:
            return []
        if sup is None:
            return [self.breaking(at, f"{flow}: " + ("no value is accepted any more" if flow == INPUT else "a value is possible where none was"))]
        found = []
        unknown = sorted((sub.keys() | sup.keys()) - COMPARED)
        if unknown:
            found.append(self.review(at, f"{flow}: the schema changed and uses {', '.join(unknown)}, which this check does not compare"))
        if flow == INPUT and "default" in sub and canon(sub["default"]) != canon(sup.get("default")):
            found.append(self.review(at, f"{flow}: the default changed: {show(sub['default'])} -> {show(sup.get('default'))}"))
        sub, sup = without(sub, "default"), without(sup, "default")
        raw = old if flow == INPUT else new
        if isinstance(raw, dict) and "$ref" in raw and sup.keys() == {"anyOf"}:
            for variant in sup["anyOf"]:  # a nullable reference: compare the two references
                if isinstance(variant, dict) and variant.get("$ref") == raw["$ref"]:
                    return found + self._pair(flow, raw, variant, at)
        for key in UNIONS:
            if key in sub and key in sup and self.same(*((sub[key], sup[key]) if flow == INPUT else (sup[key], sub[key]))):
                sub, sup = without(sub, key), without(sup, key)
        for key in UNIONS:
            if key in sup and any(k in sub for k in UNIONS) and len(self._possible(flow, sub, sup, key)) == 1:
                return found + self._variants(flow, sub, sup, key, at)
        for key in UNIONS:
            if key in sub:
                base = without(sub, key)
                for i, variant in enumerate(sub[key]):
                    found += self._pair(flow, both(base, variant), sup, f"{at}/{key}/{i}")
                return found
        for key in UNIONS:
            if key in sup:
                return found + self._variants(flow, sub, sup, key, at)
        self._nesting += 1
        found += self._keywords(flow, sub, sup, at)
        self._nesting -= 1
        return found

    def _possible(self, flow: str, sub: Schema, sup: Schema, key: str) -> list[Any]:
        """The variants of the union sup that share a value with sub, as far as this check can tell."""
        doc_sub, doc_sup = (self.old, self.new) if flow == INPUT else (self.new, self.old)
        variants = [both(without(sup, key), v) for v in sup[key]]
        return [v for v in variants if not apart(sub, doc_sub, v, doc_sup)]

    def _variants(self, flow: str, sub: Schema, sup: Schema, key: str, at: str) -> list[Finding]:
        """sup is a union: every kind of value of sub must fit one of its variants."""
        found = []
        if key == "oneOf":
            union = (flow, canon(sup))
            if union not in self._exclusive:
                doc = self.new if flow == INPUT else self.old
                variants = [both(without(sup, key), v) for v in sup[key]]
                self._exclusive[union] = all(apart(x, doc, y, doc) for i, x in enumerate(variants) for y in variants[i + 1 :])
            if not self._exclusive[union]:
                found.append(self.review(at, f"{flow}: the schema changed and the variants of oneOf may not exclude each other"))
        pieces = [sub]
        if any(k in sub for k in UNIONS):
            pass
        elif "enum" in sub:
            pieces = [sub | {"enum": [v]} for v in sub["enum"]]
        elif isinstance(sub.get("type"), list):
            pieces = [sub | {"type": t} for t in sorted(types(sub))]
        for piece in pieces:
            trials = [self._pair(flow, piece, v, at) for v in self._possible(flow, piece, sup, key)]
            if trials:
                found += min(trials, key=lambda trial: len(trial))
            else:
                found.append(self.breaking(at, f"{flow}: {describe(piece)} " + ("is no longer accepted" if flow == INPUT else "is new")))
        return found

    def _keywords(self, flow: str, sub: Schema, sup: Schema, at: str) -> list[Finding]:
        lost = "no longer accepted" if flow == INPUT else "new"
        found: list[Finding] = []

        def changed(key: str, x: Any, y: Any) -> None:
            old, new = (x, y) if flow == INPUT else (y, x)
            word = "narrower" if flow == INPUT else "wider"
            found.append(self.breaking(at, f"{flow}: {key} is {word}: {show(old)} -> {show(new)}"))

        extra = sorted(t for t in types(sub) if not covers(t, types(sup)))
        kinds = types(sub) - set(extra)
        if extra:
            found.append(self.breaking(at, f"{flow}: " + (f"type {extra[0]} is {lost}" if len(extra) == 1 else f"types {', '.join(extra)} are {lost}")))
        if not kinds:
            return found
        if "enum" in sup:
            allowed = {canon(v) for v in finite(sup) or []}
            values = finite(sub)
            if values is None:
                changed("the set of values", "any", sup["enum"])
            else:
                found += [
                    self.breaking(at, f"{flow}: value {show(v)} is {lost}")
                    for v in values
                    if canon(v) not in allowed and covers(type_of(v), kinds)
                ]
        if kinds & NUMERIC:
            for keys, sign in ((LOWER, 1), (UPPER, -1)):
                x, y = bound(sub, keys, sign), bound(sup, keys, sign)
                if y is not None and (x is None or x < y):
                    changed(keys[0], {k: sub[k] for k in keys if k in sub}, {k: sup[k] for k in keys if k in sup})
            step = sup.get("multipleOf")
            if step is not None and ("multipleOf" not in sub or (Fraction(str(sub["multipleOf"])) / Fraction(str(step))).denominator != 1):
                changed("multipleOf", sub.get("multipleOf"), step)
        for key, kind in COUNTS.items():
            if kind in kinds and key in sup:
                x, y = sub.get(key, 0 if key.startswith("min") else None), sup[key]
                if x is None or (x < y if key.startswith("min") else x > y):
                    changed(key, sub.get(key), y)
        for key, applies in (("pattern", {"string"}), ("format", {"string", *NUMERIC})):
            if kinds & applies and key in sup and sub.get(key) != sup[key]:
                changed(key, sub.get(key), sup[key])
        if "array" in kinds:
            if sup.get("uniqueItems") and not sub.get("uniqueItems"):
                changed("uniqueItems", False, True)
            first_sub, first_sup = sub.get("prefixItems", []), sup.get("prefixItems", [])
            rest_sub, rest_sup = sub.get("items", True), sup.get("items", True)
            for i in range(max(len(first_sub), len(first_sup))):
                x = first_sub[i] if i < len(first_sub) else rest_sub
                y = first_sup[i] if i < len(first_sup) else rest_sup
                found += self._pair(flow, x, y, f"{at}/prefixItems/{i}")
            found += self._pair(flow, rest_sub, rest_sup, f"{at}/items")
        if "object" in kinds:
            found += self._properties(flow, sub, sup, at)
        return found

    def _properties(self, flow: str, sub: Schema, sup: Schema, at: str) -> list[Finding]:
        found: list[Finding] = []
        old, new = (sub, sup) if flow == INPUT else (sup, sub)
        props_old, props_new = old.get("properties", {}), new.get("properties", {})
        other_old = old.get("additionalProperties", True)
        for name in [*props_old, *(n for n in props_new if n not in props_old)]:
            place = f"{at}/properties/{esc(name)}"
            if name not in props_new:
                found.append(self.breaking(at, f"{flow}: property {show(name)} was removed"))
            elif name in props_old:
                found += self.check(flow, props_old[name], props_new[name], place)
            elif flow == OUTPUT and other_old is False:
                found.append(self.breaking(at, f"{flow}: property {show(name)} is new in an object that allowed no others"))
            elif isinstance(other_old, dict):
                found += self.check(flow, other_old, props_new[name], place)
        for name in sorted(set(sup.get("required", [])) - set(sub.get("required", []))):
            if flow == INPUT:
                found.append(self.breaking(at, f"{flow}: property {show(name)} is now required"))
            elif name in props_new or name not in props_old:
                found.append(self.breaking(at, f"{flow}: property {show(name)} is no longer always present"))
        other_sub, other_sup = sub.get("additionalProperties", True), sup.get("additionalProperties", True)
        if other_sup is False and other_sub is not False:
            found.append(self.breaking(at, f"{flow}: additional properties are {'no longer accepted' if flow == INPUT else 'new'}"))
        else:
            found += self._pair(flow, other_sub, other_sup, f"{at}/additionalProperties")
        return found


def moved(finding: Finding, old: str, new: str) -> Finding:
    """The finding of an equal pair of schemas at another place."""
    if finding.pointer != old and not finding.pointer.startswith(f"{old}/"):
        return finding
    return replace(finding, pointer=new + finding.pointer[len(old) :])


def unique(findings: Iterable[Finding]) -> list[Finding]:
    return sorted(set(findings))


def compare_schema(file: str, old: Any, new: Any, flows: Iterable[str], prefix: str = "") -> list[Finding]:
    """A JSON Schema document. $schema and $id belong to the document, not to the values it describes."""
    head = ("$schema", "$id")
    a, b = (without(x, *head) if isinstance(x, dict) else x for x in (old, new))
    c = Comparison(file, a, b, prefix)
    found: list[Finding] = []
    if isinstance(old, dict) and isinstance(new, dict):
        found += c.rest({k: old[k] for k in head if k in old}, {k: new[k] for k in head if k in new}, (), prefix)
    for flow in flows:
        found += c.check(flow, a, b, prefix)
    return unique(found)


# ---------------------------------------------------------------------------------------------
# OpenAPI


def bare(schema: Any) -> Any:
    """A schema without its texts."""
    if isinstance(schema, list):
        return [bare(x) for x in schema]
    if not isinstance(schema, dict):
        return schema
    literal = ("const", "enum", "default")
    texts = ("title", "description", "$comment")
    return {k: v if k in literal else bare(v) for k, v in schema.items() if not (k in texts and isinstance(v, str))}


def references(doc: Document, node: Any, seen: set[str]) -> set[str]:
    """Every reference reachable from a node."""
    if isinstance(node, list):
        for item in node:
            references(doc, item, seen)
    elif isinstance(node, dict):
        ref = node.get("$ref")
        if isinstance(ref, str) and ref not in seen:
            seen.add(ref)
            try:
                references(doc, doc.lookup(ref), seen)
            except Unclear:
                pass  # reported where the schemas are compared
        for item in node.values():
            references(doc, item, seen)
    return seen


def compare_openapi(file: str, old: Any, new: Any) -> list[Finding]:
    try:
        return unique(OpenApi(file, old, new).run())
    except Unclear as exc:
        return [Finding(file, "", f"cannot be compared: {exc}", breaking=False)]


class OpenApi(Comparison):
    def run(self) -> list[Finding]:
        old, new = mapping(self.old.root, "the document"), mapping(self.new.root, "the document")
        found = self.rest(old, new, ("info", "tags", "externalDocs", "paths", "components", "security"), "")
        found += self._components(mapping(old.get("components"), "components"), mapping(new.get("components"), "components"), old.get("paths"))
        paths_old, paths_new = mapping(old.get("paths"), "paths"), mapping(new.get("paths"), "paths")
        for path, item in paths_old.items():
            at = f"/paths/{esc(path)}"
            if path not in paths_new:
                found.append(self.breaking(at, "the path was removed"))
                continue
            a, b = mapping(item, path), mapping(paths_new[path], path)
            found += self.rest(a, b, (*METHODS, "parameters", "summary", "description"), at)
            for method in METHODS:
                if method not in a:
                    continue
                if method not in b:
                    found.append(self.breaking(f"{at}/{method}", "the operation was removed"))
                    continue
                try:
                    found += self._operation(a, b, method, f"{at}/{method}")
                except Unclear as exc:
                    found.append(self.review(f"{at}/{method}", f"cannot be compared: {exc}"))
        return found

    def _components(self, old: dict[str, Any], new: dict[str, Any], paths: Any) -> list[Finding]:
        found = self.rest(old, new, ("schemas", "securitySchemes"), "/components")
        schemes_old, schemes_new = (mapping(c.get("securitySchemes"), "securitySchemes") for c in (old, new))
        for name, scheme in schemes_old.items():
            at = f"/components/securitySchemes/{esc(name)}"
            if name not in schemes_new:
                found.append(self.breaking(at, "the security scheme was removed"))
            else:
                found += self.rest(mapping(scheme, name), mapping(schemes_new[name], name), ("description",), at)
        # Schemas that no operation uses have no known direction, so any change of their own needs review.
        used = references(self.old, paths, set())
        schemas_old, schemas_new = (mapping(c.get("schemas"), "schemas") for c in (old, new))
        for name, schema in schemas_old.items():
            at = f"/components/schemas/{esc(name)}"
            if f"#{at}" in used:
                continue
            if name not in schemas_new:
                found.append(self.breaking(at, "the schema was removed"))
            elif canon(bare(schema)) != canon(bare(schemas_new[name])):
                found.append(self.review(at, "the schema changed, but no operation uses it, so its direction is not known"))
        return found

    def _operation(self, item_old: dict[str, Any], item_new: dict[str, Any], method: str, at: str) -> list[Finding]:
        old, new = mapping(item_old[method], method), mapping(item_new[method], method)
        known = ("parameters", "requestBody", "responses", "security", "summary", "description", "tags", "deprecated", "externalDocs")
        found = self.rest(old, new, known, at)
        found += self._security(old, new, at)
        found += self._parameters(parameters(self.old, item_old, old), parameters(self.new, item_new, new), at)
        body_old = self.old.follow(old.get("requestBody"), "requestBody")
        body_new = self.new.follow(new.get("requestBody"), "requestBody")
        place = f"{at}/requestBody"
        if body_old and not body_new:
            found.append(self.breaking(place, "the request body was removed"))
        elif body_new and not body_old:
            if body_new.get("required"):
                found.append(self.breaking(place, "the request body is new and required"))
        elif body_old:
            if body_new.get("required") and not body_old.get("required"):
                found.append(self.breaking(place, "the request body is now required"))
            found += self.rest(body_old, body_new, ("required", "content", "description"), place)
            found += self._content(INPUT, body_old, body_new, place)
        found += self._responses(mapping(old.get("responses"), "responses"), mapping(new.get("responses"), "responses"), f"{at}/responses")
        return found

    def _security(self, old: dict[str, Any], new: dict[str, Any], at: str) -> list[Finding]:
        a, b = (op.get("security", doc.root.get("security", [])) for op, doc in ((old, self.old), (new, self.new)))
        # An empty list means that no credentials are needed, like a list with one empty alternative.
        for had in a or [{}]:
            if not any(all(s in had and set(scopes) <= set(had[s]) for s, scopes in need.items()) for need in b or [{}]):
                return [self.breaking(f"{at}/security", f"credentials that were enough no longer are: {show(a)} -> {show(b)}")]
        return []

    def _parameters(self, old: dict[str, dict[str, Any]], new: dict[str, dict[str, Any]], at: str) -> list[Finding]:
        found: list[Finding] = []
        for name, b in new.items():
            place = f"{at}/parameters/{esc(name)}"
            if name not in old:
                if b.get("required"):
                    found.append(self.breaking(place, "the parameter is new and required"))
                continue
            a = old[name]
            if b.get("required") and not a.get("required"):
                found.append(self.breaking(place, "the parameter is now required"))
            found += self.rest(a, b, ("name", "in", "required", "schema", "description", "example", "examples", "deprecated"), place)
            found += self.check(INPUT, a.get("schema", {}), b.get("schema", {}), f"{place}/schema")
        found += [self.breaking(f"{at}/parameters/{esc(n)}", "the parameter was removed") for n in old if n not in new]
        return found

    def _content(self, flow: str, old: dict[str, Any], new: dict[str, Any], at: str) -> list[Finding]:
        found: list[Finding] = []
        a, b = mapping(old.get("content"), "content"), mapping(new.get("content"), "content")
        for kind in [*a, *(k for k in b if k not in a)]:
            place = f"{at}/content/{esc(kind)}"
            if kind not in b:
                found.append(self.breaking(place, "the content type was removed"))
            elif kind in a:
                x, y = mapping(a[kind], kind), mapping(b[kind], kind)
                found += self.rest(x, y, ("schema", "example", "examples"), place)
                found += self.check(flow, x.get("schema", {}), y.get("schema", {}), f"{place}/schema")
            elif flow == OUTPUT:
                found.append(self.review(place, "the content type is new: old clients must not receive it unasked"))
        return found

    def _responses(self, old: dict[str, Any], new: dict[str, Any], at: str) -> list[Finding]:
        found = [self.breaking(f"{at}/{esc(s)}", "the response was removed") for s in old if s not in new]
        for status, response in new.items():
            place = f"{at}/{esc(status)}"
            # A new status is compatible when the old contract described it through a range or the default.
            known = next((s for s in (status, f"{status[:1]}XX", "default") if s in old), None)
            if known is None:
                found.append(self.breaking(place, "the response is new and the contract had no default"))
                continue
            a, b = self.old.follow(old[known], known), self.new.follow(response, status)
            found += self.rest(a, b, ("description", "content", "headers"), place)
            found += self._content(OUTPUT, a, b, place)
            headers_old, headers_new = headers(self.old, a), headers(self.new, b)
            for name, x in headers_old.items():
                spot = f"{place}/headers/{esc(name)}"
                if name not in headers_new:
                    found.append(self.breaking(spot, "the header was removed"))
                    continue
                y = headers_new[name]
                if x.get("required") and not y.get("required"):
                    found.append(self.breaking(spot, "the header is no longer always present"))
                found += self.rest(x, y, ("required", "schema", "description", "example", "examples", "deprecated"), spot)
                found += self.check(OUTPUT, x.get("schema", {}), y.get("schema", {}), f"{spot}/schema")
        return found


def parameters(doc: Document, item: dict[str, Any], operation: dict[str, Any]) -> dict[str, dict[str, Any]]:
    """The parameters of an operation, those of its path included, as "in:name"."""

    def key(p: dict[str, Any]) -> str:
        return f"{p['in']}:{p['name'].lower() if p['in'] == 'header' else p['name']}"

    out: dict[str, dict[str, Any]] = {}
    for owner in (item, operation):
        out |= named([doc.follow(p, "parameters") for p in owner.get("parameters") or []], "parameters", key)
    return out


def headers(doc: Document, response: dict[str, Any]) -> dict[str, dict[str, Any]]:
    return {name.lower(): doc.follow(h, "headers") for name, h in mapping(response.get("headers"), "headers").items()}


# ---------------------------------------------------------------------------------------------
# MCP


def compare_mcp(file: str, old: Any, new: Any) -> list[Finding]:
    c = Comparison(file, old, new)
    found: list[Finding] = []
    try:
        a, b = mapping(old, "the document"), mapping(new, "the document")
        found += c.rest(a, b, ("description", "tools", "resourceTemplates"), "")
        tools_old, tools_new = (named(d.get("tools"), "tools", lambda t: str(t["name"])) for d in (a, b))
        templates_old, templates_new = (named(d.get("resourceTemplates"), "resourceTemplates", lambda t: str(t["uriTemplate"])) for d in (a, b))
    except Unclear as exc:
        return [*found, c.review("", f"cannot be compared: {exc}")]
    for name, x in tools_old.items():
        at = f"/tools/{esc(name)}"
        if name not in tools_new:
            found.append(c.breaking(at, "the tool was removed"))
            continue
        y = tools_new[name]
        found += c.rest(x, y, ("name", "title", "description", "inputSchema", "outputSchema"), at)
        found += compare_schema(file, x.get("inputSchema", {}), y.get("inputSchema", {}), (INPUT,), f"{at}/inputSchema")
        if "outputSchema" in x and "outputSchema" not in y:
            found.append(c.breaking(at, "the output schema was removed"))
        elif "outputSchema" in x:
            found += compare_schema(file, x["outputSchema"], y["outputSchema"], (OUTPUT,), f"{at}/outputSchema")
    for uri, x in templates_old.items():
        at = f"/resourceTemplates/{esc(uri)}"
        if uri not in templates_new:
            found.append(c.breaking(at, "the resource template was removed"))
        else:
            found += c.rest(x, templates_new[uri], ("uriTemplate", "title", "description"), at)
    return unique(found)


# ---------------------------------------------------------------------------------------------
# Files and revisions


def parse(name: str, text: bytes) -> Any:
    def pairs(items: list[tuple[str, Any]]) -> dict[str, Any]:
        out = dict(items)
        if len(out) != len(items):
            raise ValueError("an object has a duplicate key")
        return out

    try:
        return json.loads(text, object_pairs_hook=pairs)
    except ValueError as exc:
        raise CheckError(f"{name}: not valid JSON: {exc}") from exc


def compare(old: dict[str, bytes], new: dict[str, bytes]) -> list[Finding]:
    """Every contract file of two trees (path -> content)."""
    found: list[Finding] = []
    for file in sorted(old.keys() | new.keys()):
        if file not in new:
            found.append(Finding(file, "", "the contract file was removed"))
            continue
        flows = CONTRACTS.get(file)
        if flows is None:
            found.append(Finding(file, "", "no direction is known for this contract; add it to CONTRACTS in scripts/spec/contract_compat.py", breaking=False))
            continue
        b = parse(file, new[file])
        if file not in old:
            continue
        a = parse(f"{file} (base)", old[file])
        if flows == (OPENAPI,):
            found += compare_openapi(file, a, b)
        elif flows == (MCP,):
            found += compare_mcp(file, a, b)
        else:
            found += compare_schema(file, a, b, flows)
    return found


def working_tree(root: Path) -> dict[str, bytes]:
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in sorted((root / SCHEMAS).rglob("*")) if p.is_file()}


def git(root: Path, *args: str, stdin: bytes = b"") -> bytes:
    try:
        run = subprocess.run(["git", "-C", str(root), *args], input=stdin, capture_output=True, check=False)
    except OSError as exc:
        raise CheckError(f"git cannot run: {exc}") from exc
    if run.returncode:
        raise CheckError(f"git {' '.join(args)} failed: {run.stderr.decode(errors='replace').strip() or 'no output'}")
    return run.stdout


def commit_of(root: Path, rev: str) -> str:
    if not rev or rev.startswith("-"):
        raise CheckError(f"the base revision {rev!r} is not a revision")
    return git(root, "rev-parse", "--verify", f"{rev}^{{commit}}").decode().strip()


def tree_at(root: Path, commit: str) -> dict[str, bytes]:
    entries = [e.split("\t", 1) for e in git(root, "ls-tree", "-r", "-z", commit, "--", SCHEMAS).decode().split("\0") if e]
    if not entries:
        raise CheckError(f"{commit[:12]} has no contracts in {SCHEMAS}/")
    # "<object> blob <size>", a newline, the content and a newline for each object.
    data = git(root, "cat-file", "--batch", stdin="".join(f"{head.split()[2]}\n" for head, _ in entries).encode())
    out, at = {}, 0
    for _, name in entries:
        start = data.index(b"\n", at) + 1
        _, kind, size = data[at : start - 1].split()
        if kind != b"blob":
            raise CheckError(f"{commit[:12]}:{name} is not a file")
        out[name] = data[start : start + int(size)]
        at = start + int(size) + 1
    return out


def default_base(root: Path, main: str) -> tuple[str, str]:
    """(commit, description) of the latest release in the history of HEAD, else of the merge base with main."""
    if git(root, "rev-parse", "--is-shallow-repository").strip() != b"false":
        raise CheckError("this is a shallow clone, so the base cannot be found; fetch the full history with tags or use --base")
    tags = git(root, "tag", "--list", "v*", "--merged", "HEAD").decode().split()
    releases = [(tuple(map(int, m.groups())), t) for t in tags if (m := RELEASE_TAG.match(t))]
    if releases:
        tag = max(releases)[1]
        return commit_of(root, f"refs/tags/{tag}"), f"release {tag}"
    commit = git(root, "merge-base", commit_of(root, main), "HEAD").decode().strip()
    return commit_of(root, commit), f"merge base with {main}"


def accepted_breaks(root: Path) -> dict[str, str]:
    """specs/contract-breaks.json: finding -> reason."""
    path = root / ACCEPTED
    try:
        doc = parse(ACCEPTED, path.read_bytes())
    except OSError as exc:
        raise CheckError(f"{ACCEPTED}: cannot be read: {exc}") from exc
    entries = doc.get("accepted") if isinstance(doc, dict) else None
    if not isinstance(entries, list):
        raise CheckError(f"{ACCEPTED}: needs a list accepted")
    out: dict[str, str] = {}
    for entry in entries:
        if not isinstance(entry, dict) or entry.keys() != {"finding", "reason"} or not all(isinstance(v, str) and v.strip() for v in entry.values()):
            raise CheckError(f"{ACCEPTED}: every entry needs exactly a finding and a reason: {show(entry)}")
        if entry["finding"] in out:
            raise CheckError(f"{ACCEPTED}: listed twice: {entry['finding']}")
        out[entry["finding"]] = entry["reason"]
    return out


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Find breaking changes of the published contracts (SD-04).")
    parser.add_argument("--base", help="compare with exactly this revision")
    parser.add_argument("--main", default=MAIN, help=f"main branch for the merge base (default {MAIN})")
    parser.add_argument("--root", type=Path, default=ROOT, help="repository to check")
    args = parser.parse_args(argv)
    root = args.root.resolve()
    try:
        commit, name = (commit_of(root, args.base), args.base) if args.base is not None else default_base(root, args.main)
        old = tree_at(root, commit)
        accepted = accepted_breaks(root)
        findings = compare(old, working_tree(root))
    except CheckError as exc:
        print(f"ERROR {exc}", file=sys.stderr)
        return 2
    open_findings = [f for f in findings if str(f) not in accepted]
    unused = sorted(accepted.keys() - {str(f) for f in findings})
    for f in findings:
        if str(f) in accepted:
            print(f"ACCEPTED {f} ({accepted[str(f)]})")
    for f in open_findings:
        print("BREAKING" if f.breaking else "REVIEW", f)
    for text in unused:
        print(f"UNUSED {ACCEPTED} accepts a change that is not there; remove the entry: {text}")
    print(f"{len(old)} contracts compared with {name} ({commit[:12]}): {len(open_findings)} open findings, {len(accepted) - len(unused)} accepted, {len(unused)} unused entries")
    if open_findings:
        print(f"Keep the contract compatible or add a new version. An intended break needs its text and a reason in {ACCEPTED}.")
    return 1 if open_findings or unused else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
