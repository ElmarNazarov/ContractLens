"""Generates ContractLensBench: labelled mapping cases with ground truth fixed by construction.

The first 100 cases use JSON Schema on both sides; 120 more repeat the groups for OpenAPI,
GraphQL SDL, PostgreSQL and MySQL DDL, OData CSDL and typed CSV. The last 6 are about schemas
whose keywords or references decide together whether null is accepted.

Labels are derived from the structure of each case (for example "two enum values map to one
target value while the source enum is preserved"), never from running ContractLens.
Re-running the generator is deterministic. Usage: python bench/generate.py
"""

from __future__ import annotations

import json
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parent / "cases"
HEAD = "apiVersion: contractlens.io/v1\n"
CASES: list[dict] = []


def schema(title: str, props: dict, required: list[str] | None = None) -> str:
    return json.dumps(
        {
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": title,
            "type": "object",
            "additionalProperties": False,
            "required": required if required is not None else list(props),
            "properties": props,
        },
        indent=1,
    )


STR = lambda n=20: {"type": "string", "maxLength": n}  # noqa: E731
INT = lambda lo=0, hi=1000: {"type": "integer", "minimum": lo, "maximum": hi}  # noqa: E731
BOOL = {"type": "boolean"}
ENUM = lambda vs: {"type": "string", "enum": vs}  # noqa: E731


def f(path: str) -> str:
    return f"{{op: field, path: {path}}}"


def case(
    cid: str,
    category: str,
    files: dict[str, str],
    expect: dict,
    *,
    kind: str = "verify",
    mappings: list[str] | None = None,
    drift: dict | None = None,
    note: str = "",
) -> None:
    CASES.append(
        {
            "id": cid,
            "category": category,
            "kind": kind,
            "files": files,
            "expect": expect,
            "mappings": mappings or ["mapping.yaml"],
            "drift": drift,
            "note": note,
        }
    )


def mapping(name: str, src: str, tgt: str, mode: str, body: str, extra: str = "") -> str:
    return f"{HEAD}name: {name}\nsource: {src}\ntarget: {tgt}\nmode: {mode}\n{extra}mapping:\n{body}"


# ---------------------------------------------------------------- A. valid (30)
TYPES = [STR(), INT(), BOOL, ENUM(["a", "b", "c"])]
for k in range(1, 9):
    sp = {f"f{i}": TYPES[i % 4] for i in range(k)}
    tp = {f"g{i}": TYPES[i % 4] for i in range(k)}
    body = "".join(f"  g{i}: {f(f'f{i}')}\n" for i in range(k))
    case(
        f"A1-rename-{k}",
        "valid",
        {"src.json": schema("S", sp), "tgt.json": schema("T", tp), "mapping.yaml": mapping("rename", "src#S", "tgt#T", "bijective", body)},
        {"verdict": "verified", "obligations": {"roundtrip_left": "PROVED", "roundtrip_right": "PROVED"}},
        note="bijective field rename",
    )

for n in range(2, 8):
    vs, ws = [f"v{i}" for i in range(n)], [f"w{(i + 1) % n}" for i in range(n)]
    cases = ", ".join(f"{v}: {w}" for v, w in zip(vs, ws, strict=True))
    case(
        f"A2-enum-perm-{n}",
        "valid",
        {
            "src.json": schema("S", {"id": STR(), "st": ENUM(vs)}),
            "tgt.json": schema("T", {"id": STR(), "st": ENUM(sorted(set(ws)))}),
            "mapping.yaml": mapping(
                "perm", "src#S", "tgt#T", "bijective", f"  id: {f('id')}\n  st: {{op: map_enum, value: {f('st')}, cases: {{{cases}}}}}\n"
            ),
        },
        {"verdict": "verified", "obligations": {"roundtrip_left": "PROVED"}},
        note="enum permutation is invertible",
    )

for k in range(1, 7):
    case(
        f"A3-int-widen-{k}",
        "valid",
        {
            "src.json": schema("S", {"n": INT(0, 10**k)}),
            "tgt.json": schema("T", {"m": INT(-1, 10 ** (k + 1))}),
            "mapping.yaml": mapping("widen", "src#S", "tgt#T", "preserve_selected", f"  m: {f('n')}\n", "preserve: [n]\n"),
        },
        {"verdict": "verified", "obligations": {"target_validity": "PROVED", "collision:n": "PROVED"}},
        note="target range contains source range",
    )

for k in range(1, 6):
    hi = 10 ** (k + 2)
    case(
        f"A4-cents-{k}",
        "valid",
        {
            "src.json": schema("S", {"amount": {"type": "number", "multipleOf": 0.01, "minimum": 0, "maximum": hi}}),
            "tgt.json": schema("T", {"cents": INT(0, hi * 100)}),
            "mapping.yaml": mapping(
                "cents",
                "src#S",
                "tgt#T",
                "preserve_selected",
                f"  cents: {{op: exact_minor_units, value: {f('amount')}, scale: 2}}\n",
                "preserve: [amount]\n",
            ),
        },
        {"verdict": "verified", "obligations": {"totality": "PROVED", "collision:amount": "PROVED"}},
        note="scale-2 decimal to cents is exact",
    )

for k in range(1, 6):
    m = 4 * k
    case(
        f"A5-str-widen-{k}",
        "valid",
        {
            "src.json": schema("S", {"s": STR(m)}),
            "tgt.json": schema("T", {"t": STR(m + 5)}),
            "mapping.yaml": mapping("strw", "src#S", "tgt#T", "preserve_selected", f"  t: {f('s')}\n", "preserve: [s]\n"),
        },
        {"verdict": "verified", "obligations": {"target_validity": "PROVED"}},
        note="target length bound is larger",
    )

# ---------------------------------------------------------------- B. counterexamples (35)
for n in range(3, 11):
    vs = [f"v{i}" for i in range(n)]
    cases = ", ".join(f"{v}: {'w0' if i < 2 else 'w' + str(i)}" for i, v in enumerate(vs))
    tv = ["w0"] + [f"w{i}" for i in range(2, n)]
    case(
        f"B1-enum-merge-{n}",
        "counterexample",
        {
            "src.json": schema("S", {"id": STR(), "st": ENUM(vs)}),
            "tgt.json": schema("T", {"id": STR(), "st": ENUM(tv)}),
            "mapping.yaml": mapping(
                "merge",
                "src#S",
                "tgt#T",
                "preserve_selected",
                f"  id: {f('id')}\n  st: {{op: map_enum, value: {f('st')}, cases: {{{cases}}}}}\n",
                "preserve: [id, st]\n",
            ),
        },
        {"verdict": "rejected", "obligations": {"collision:st": "COUNTEREXAMPLE"}},
        note="v0 and v1 both become w0",
    )

for k in range(1, 7):
    case(
        f"B2-int-overflow-{k}",
        "counterexample",
        {
            "src.json": schema("S", {"n": INT(0, 10 ** (k + 1))}),
            "tgt.json": schema("T", {"m": INT(0, 10**k)}),
            "mapping.yaml": mapping("ovf", "src#S", "tgt#T", "preserve_selected", f"  m: {f('n')}\n", "preserve: [n]\n"),
        },
        {"verdict": "rejected", "obligations": {"target_validity": "COUNTEREXAMPLE"}},
        note="source values above the target maximum",
    )

for k in range(1, 7):
    m = 3 * k
    case(
        f"B3-str-narrow-{k}",
        "counterexample",
        {
            "src.json": schema("S", {"s": STR(m + 4)}),
            "tgt.json": schema("T", {"t": STR(m)}),
            "mapping.yaml": mapping("strn", "src#S", "tgt#T", "preserve_selected", f"  t: {f('s')}\n", "preserve: [s]\n"),
        },
        {"verdict": "rejected", "obligations": {"target_validity": "COUNTEREXAMPLE"}},
        note="strings longer than the target bound",
    )

for k in range(1, 6):
    case(
        f"B4-inexact-{k}",
        "counterexample",
        {
            "src.json": schema("S", {"amount": {"type": "number", "multipleOf": 0.001, "minimum": 0, "maximum": 10 ** (k + 2)}}),
            "tgt.json": schema("T", {"cents": INT(0, 10 ** (k + 6))}),
            "mapping.yaml": mapping(
                "inexact",
                "src#S",
                "tgt#T",
                "preserve_selected",
                f"  cents: {{op: exact_minor_units, value: {f('amount')}, scale: 2}}\n",
                "preserve: [amount]\n",
            ),
        },
        {"verdict": "rejected", "obligations": {"totality": "COUNTEREXAMPLE"}},
        note="a third fraction digit cannot become cents",
    )

for k in range(5):
    min_items = 0 if k < 3 else 1
    arr = {"type": "array", "items": STR(), "minItems": min_items, "maxItems": 3 + k}
    exp = {"totality": "COUNTEREXAMPLE"} if min_items == 0 else {"collision:serials": "COUNTEREXAMPLE"}
    case(
        f"B5-first-item-{k}",
        "counterexample",
        {
            "src.json": schema("S", {"id": STR(), "serials": arr}),
            "tgt.json": schema("T", {"id": STR(), "serial": STR()}),
            "mapping.yaml": mapping(
                "first",
                "src#S",
                "tgt#T",
                "preserve_selected",
                f"  id: {f('id')}\n  serial: {{op: index, value: {f('serials')}, index: 0}}\n",
                "preserve: [id, serials]\n",
            ),
        },
        {"verdict": "rejected", "obligations": exp},
        note="empty list has no first item" if min_items == 0 else "two-item lists lose the second serial",
    )

for op, out in [("add", INT(0, 2000)), ("sub", INT(-1000, 1000)), ("eq", BOOL), ("ne", BOOL), ("lt", BOOL)]:
    case(
        f"B6-combine-{op}",
        "counterexample",
        {
            "src.json": schema("S", {"a": INT(), "b": INT()}),
            "tgt.json": schema("T", {"x": out}),
            "mapping.yaml": mapping(
                "combine", "src#S", "tgt#T", "preserve_selected", f"  x: {{op: {op}, a: {f('a')}, b: {f('b')}}}\n", "preserve: [a]\n"
            ),
        },
        {"verdict": "rejected", "obligations": {"collision:a": "COUNTEREXAMPLE"}},
        note="combining two inputs loses a",
    )

# ---------------------------------------------------------------- C. lens & approved loss (15)
for n in range(3, 8):
    vs = [f"v{i}" for i in range(n)]
    cases = ", ".join(f"{v}: {'w0' if i < 2 else 'w' + str(i)}" for i, v in enumerate(vs))
    tv = ["w0"] + [f"w{i}" for i in range(2, n)]
    files = {"src.json": schema("S", {"id": STR(), "st": ENUM(vs)}), "tgt.json": schema("T", {"id": STR(), "st": ENUM(tv)})}
    files["mapping.yaml"] = mapping(
        "approved",
        "src#S",
        "tgt#T",
        "preserve_selected",
        f"  id: {f('id')}\n  st: {{op: map_enum, value: {f('st')}, cases: {{{cases}}}}}\n",
        "preserve:\n  - id\n  - {path: st, equiv: [[v0, v1]]}\nlossPolicy: {reviewer: domain-owner}\n",
    )
    case(
        f"C1-approved-equiv-{n}",
        "lens_or_approved_loss",
        files,
        {"verdict": "verified", "obligations": {"collision:st": "PROVED"}},
        note="merge is the approved equivalence",
    )
for n in range(3, 6):
    vs = [f"v{i}" for i in range(n)]
    cases = ", ".join(f"{v}: {'w0' if i < 2 else 'w' + str(i)}" for i, v in enumerate(vs))
    tv = ["w0"] + [f"w{i}" for i in range(2, n)]
    files = {"src.json": schema("S", {"id": STR(), "st": ENUM(vs)}), "tgt.json": schema("T", {"id": STR(), "st": ENUM(tv)})}
    files["mapping.yaml"] = mapping(
        "wrong-equiv",
        "src#S",
        "tgt#T",
        "preserve_selected",
        f"  id: {f('id')}\n  st: {{op: map_enum, value: {f('st')}, cases: {{{cases}}}}}\n",
        "preserve:\n  - id\n  - {path: st, equiv: [[v0, v2]]}\nlossPolicy: {reviewer: domain-owner}\n",
    )
    case(
        f"C2-wrong-equiv-{n}",
        "lens_or_approved_loss",
        files,
        {"verdict": "rejected", "obligations": {"collision:st": "COUNTEREXAMPLE"}},
        note="approval covers v0/v2, the mapping merges v0/v1",
    )
for n in range(3, 8):
    vs = [f"s{i}" for i in range(n)]
    last = vs[-1]
    inv = (
        "inverse:\n  id: {op: field, path: id}\n  wh: {op: complement, path: wh}\n  st:\n    op: if\n    cond: {op: field, path: active}\n    then:\n      op: if\n"
        f"      cond: {{op: eq, a: {{op: complement, path: st}}, b: {{op: lit, value: {last}}}}}\n      then: {{op: lit, value: {vs[0]}}}\n"
        f"      else: {{op: complement, path: st}}\n    else: {{op: lit, value: {last}}}\n"
    )
    files = {"src.json": schema("S", {"id": STR(), "st": ENUM(vs), "wh": STR(8)}), "tgt.json": schema("T", {"id": STR(), "active": BOOL})}
    files["mapping.yaml"] = (
        mapping(
            "lens",
            "src#S",
            "tgt#T",
            "lens",
            f"  id: {f('id')}\n  active: {{op: ne, a: {f('st')}, b: {{op: lit, value: {last}}}}}\n",
            "complement: {fields: [st, wh], key: id}\nlossPolicy: {complement: enabled}\n",
        )
        + inv
    )
    case(
        f"C3-lens-{n}",
        "lens_or_approved_loss",
        files,
        {"verdict": "verified", "obligations": {"lens_get_put": "PROVED", "lens_put_get": "PROVED"}},
        note="retained complement restores the hidden fields",
    )
for k in range(2):
    files = {"src.json": schema("S", {"id": STR(), "email": STR(), "note": STR()}), "tgt.json": schema("T", {"id": STR()})}
    pol = "" if k == 0 else "lossPolicy: {complement: enabled}\n"
    files["mapping.yaml"] = mapping(
        "bad-complement",
        "src#S",
        "tgt#T",
        "lens",
        f"  id: {f('id')}\n",
        f"complement: {{fields: [{'email' if k == 0 else 'missing_field'}]}}\n{pol}",
    )
    case(
        f"C4-invalid-complement-{k}",
        "lens_or_approved_loss",
        files,
        {"check": "error"},
        note="complement disabled or names an unknown field",
    )

# ---------------------------------------------------------------- D. drift & multi-hop (10)
for k in range(3):
    files = {
        "a.json": schema("A", {"id": STR(), "st": ENUM(["x", "y", "z"])}),
        "b.json": schema("B", {"key": STR(), "state": ENUM(["X", "Y", "Z"])}),
        "c.json": schema("C", {"ref": STR(), "status": ENUM(["p", "q", "r"])}),
    }
    files["hop1.yaml"] = mapping(
        "hop1",
        "a#A",
        "b#B",
        "preserve_selected",
        f"  key: {f('id')}\n  state: {{op: map_enum, value: {f('st')}, cases: {{x: X, y: Y, z: Z}}}}\n",
        "preserve: [id, st]\n",
    )
    files["hop2.yaml"] = mapping(
        "hop2",
        "b#B",
        "c#C",
        "preserve_selected",
        f"  ref: {f('key')}\n  status: {{op: map_enum, value: {f('state')}, cases: {{X: p, Y: q, Z: r}}}}\n",
        "preserve: [key, state]\n",
    )
    case(
        f"D1-chain-ok-{k}",
        "drift_multihop",
        files,
        {"verdict": "verified", "obligations": {"collision:st": "PROVED"}},
        kind="compose",
        mappings=["hop1.yaml", "hop2.yaml"],
    )
for k in range(3):
    files = {
        "a.json": schema("A", {"id": STR(), "st": ENUM(["x", "y", "z"])}),
        "b.json": schema("B", {"key": STR(), "state": ENUM(["X", "Y", "Z"])}),
        "c.json": schema("C", {"ref": STR(), "status": ENUM(["p", "r"])}),
    }
    files["hop1.yaml"] = mapping(
        "hop1",
        "a#A",
        "b#B",
        "preserve_selected",
        f"  key: {f('id')}\n  state: {{op: map_enum, value: {f('st')}, cases: {{x: X, y: Y, z: Z}}}}\n",
        "preserve: [id, st]\n",
    )
    files["hop2.yaml"] = mapping(
        "hop2",
        "b#B",
        "c#C",
        "preserve_selected",
        f"  ref: {f('key')}\n  status: {{op: map_enum, value: {f('state')}, cases: {{X: p, Y: p, Z: r}}}}\n",
        "preserve: [key]\n",
    )
    case(
        f"D2-chain-loss-{k}",
        "drift_multihop",
        files,
        {"verdict": "rejected", "obligations": {"collision:st": "COUNTEREXAMPLE"}},
        kind="compose",
        mappings=["hop1.yaml", "hop2.yaml"],
        note="second hop merges X and Y; each hop alone verifies",
    )
drift_base = {"id": STR(), "st": ENUM(["a", "b"]), "n": INT(0, 100)}
dm = mapping(
    "drift",
    "old#S",
    "tgt#T",
    "preserve_selected",
    f"  id: {f('id')}\n  st: {{op: map_enum, value: {f('st')}, cases: {{a: A, b: B}}}}\n  n: {f('n')}\n",
    "preserve: [id, st, n]\n",
)
tgt = schema("T", {"id": STR(), "st": ENUM(["A", "B"]), "n": INT(0, 100)})
for name, new_props, exit_code, note in [
    ("source-enum-widened", {**drift_base, "st": ENUM(["a", "b", "c"])}, 3, "new source value has no case"),
    ("source-range-widened", {**drift_base, "n": INT(0, 1000)}, 3, "values above 100 no longer fit"),
    ("source-range-narrowed", {**drift_base, "n": INT(0, 50)}, 4, "proof is stale but not broken"),
    ("unrelated-description", {**drift_base, "id": {**STR(), "description": "order id"}}, 0, "no semantic change"),
]:
    case(
        f"D3-drift-{name}",
        "drift_multihop",
        {"old.json": schema("S", drift_base), "new.json": schema("S", new_props), "tgt.json": tgt, "mapping.yaml": dm},
        {"exit": exit_code},
        kind="drift",
        drift={"old": "old.json", "new": "new.json"},
        note=note,
    )

# ---------------------------------------------------------------- E. unsupported / empty / ambiguous (10)
for k in range(3):
    case(
        f"E1-concat-{k}",
        "unsupported_empty",
        {
            "src.json": schema("S", {"id": STR(8)}),
            "tgt.json": schema("T", {"ref": STR(40)}),
            "mapping.yaml": mapping(
                "concat",
                "src#S",
                "tgt#T",
                "preserve_selected",
                f"  ref: {{op: concat, parts: [{{op: lit, value: 'P{k}-'}}, {f('id')}]}}\n",
                "preserve: [id]\n",
            ),
        },
        {"verdict": "inconclusive", "obligations": {"collision:id": "UNKNOWN"}},
        note="concat is outside the proof fragment",
    )
for k in range(3):
    case(
        f"E2-empty-domain-{k}",
        "unsupported_empty",
        {
            "src.json": schema("S", {"n": INT(0, 1000)}),
            "tgt.json": schema("T", {"m": INT(0, 1000)}),
            "mapping.yaml": mapping(
                "empty",
                "src#S",
                "tgt#T",
                "preserve_selected",
                f"  m: {f('n')}\n",
                f"domain:\n  n: {{min: '{500 + k}', max: '{10 + k}'}}\npreserve: [n]\n",
            ),
        },
        {"verdict": "rejected", "obligations": {"domain_sat": "INVALID_DOMAIN", "totality": "NOT_APPLICABLE"}},
        note="contradictory domain is never vacuously proved",
    )
for k in range(2):
    case(
        f"E3-nonlinear-{k}",
        "unsupported_empty",
        {
            "src.json": schema("S", {"a": INT(0, 9), "b": INT(0, 9)}),
            "tgt.json": schema("T", {"p": INT(0, 100)}),
            "mapping.yaml": mapping(
                "mul", "src#S", "tgt#T", "preserve_selected", f"  p: {{op: mul, a: {f('a')}, b: {f('b')}}}\n", "preserve: []\n"
            ),
        },
        {"verdict": "inconclusive", "obligations": {"target_validity": "UNKNOWN"}},
        note="non-linear arithmetic is outside the fragment",
    )
case(
    "E4-target-pattern-same",
    "unsupported_empty",
    {
        "src.json": schema("S", {"code": {"type": "string", "maxLength": 6, "pattern": "^[A-Z]+$"}}),
        "tgt.json": schema("T", {"code": {"type": "string", "maxLength": 6, "pattern": "^[A-Z]+$"}}),
        "mapping.yaml": mapping("pattern", "src#S", "tgt#T", "preserve_selected", f"  code: {f('code')}\n", "preserve: [code]\n"),
    },
    {"verdict": "inconclusive", "obligations": {"target_validity": "UNKNOWN"}},
    note="valid, but target regex is not encoded: UNKNOWN, never PROVED",
)
case(
    "E4-target-pattern-violated",
    "unsupported_empty",
    {
        "src.json": schema("S", {"code": STR(6)}),
        "tgt.json": schema("T", {"code": {"type": "string", "maxLength": 6, "pattern": "^[A-Z]+$"}}),
        "mapping.yaml": mapping("pattern", "src#S", "tgt#T", "preserve_selected", f"  code: {f('code')}\n", "preserve: [code]\n"),
    },
    {"verdict": "rejected", "obligations": {"target_validity": "UNKNOWN"}},
    note="no proof either way, but sampled inputs violate the target pattern",
)

assert len(CASES) == 100, len(CASES)

# ================================================================ schema formats (120)
# The same five groups for every other supported importer (spec §12: "each required importer ...
# positive/negative cases"): 20 cases per format, 6 valid, 7 counterexample, 3 lens or approved
# loss, 2 drift or multi-hop, 2 unsupported or empty. In every case the named format describes
# the source, the target, the middle of the chain or the drifting schema; JSON Schema is the
# other side.
FORMATS = ["openapi", "graphql", "postgresql", "mysql", "odata", "csv"]
EXT = {"openapi": "openapi.json", "graphql": "graphql", "postgresql": "sql", "mysql": "sql", "odata": "xml", "csv": "csv"}
# Entity that the importers give the single record type of a document ("Row" for CSV).
ENTITY = {fmt: "Row" if fmt == "csv" else "Item" for fmt in FORMATS}
SMALL = {  # the native integer type used per format: (declaration, minimum, maximum)
    "openapi": ({"type": "integer", "format": "int32"}, -(2**31), 2**31 - 1),
    "graphql": ("Int", -(2**31), 2**31 - 1),
    "postgresql": ("smallint", -(2**15), 2**15 - 1),
    "mysql": ("SMALLINT UNSIGNED", 0, 2**16 - 1),
    "odata": ('Type="Edm.Int16"', -(2**15), 2**15 - 1),
    "csv": ("int", -(2**63), 2**63 - 1),
}


def col(fmt: str, name: str, kind: str, *a, null: bool = False) -> dict:
    """One column of a record: kind is id, str, enum, int, dec, list or raw (a literal declaration)."""
    return {"fmt": fmt, "name": name, "kind": kind, "a": a, "null": null}


def decl(c: dict):
    """The column type in the syntax of its format (length limits exist only where the format has them)."""
    fmt, kind, a = c["fmt"], c["kind"], c["a"]
    if kind == "raw":
        return a[0]
    if kind == "int":
        return SMALL[fmt][0]
    if fmt == "openapi":
        if kind == "dec":
            top = 10 ** (a[0] - a[1])
            return {"type": "number", "multipleOf": float(f"1e-{a[1]}"), "minimum": -top + 1, "maximum": top - 1}
        return {
            "id": lambda: {**STR(20), "x-identity": True},
            "str": lambda: STR(*a),
            "enum": lambda: ENUM(a[0]),
            "list": lambda: {"type": "array", "items": STR(20)},
        }[kind]()
    if fmt == "graphql":
        return {"id": "ID", "str": "String", "enum": f"{c['name'].capitalize()}Kind", "list": "[String!]"}[kind]
    if fmt == "postgresql":
        return {
            "id": lambda: "varchar(20)",
            "str": lambda: f"varchar({a[0]})",
            "enum": lambda: f"{c['name']}_kind",
            "dec": lambda: f"numeric({a[0]},{a[1]})",
        }[kind]()
    if fmt == "mysql":
        return {
            "id": lambda: "VARCHAR(20)",
            "str": lambda: f"VARCHAR({a[0]})",
            "dec": lambda: f"DECIMAL({a[0]},{a[1]})",
            "enum": lambda: "ENUM(" + ", ".join(f"'{v}'" for v in a[0]) + ")",
        }[kind]()
    if fmt == "odata":
        return {
            "id": lambda: 'Type="Edm.String" MaxLength="20"',
            "str": lambda: f'Type="Edm.String" MaxLength="{a[0]}"',
            "enum": lambda: f'Type="Bench.{c["name"].capitalize()}Kind"',
            "dec": lambda: f'Type="Edm.Decimal" Precision="{a[0]}" Scale="{a[1]}"',
        }[kind]()
    return {
        "id": lambda: "id",
        "str": lambda: "string",
        "enum": lambda: f"enum({'|'.join(a[0])})",
        "dec": lambda: f"decimal({a[0]},{a[1]})",
    }[kind]()


def document(fmt: str, cols: list[dict], comment: str = "Synthetic benchmark schema") -> str:
    """A schema document with one record type; `comment` goes where the format documents things."""
    enums = [c for c in cols if c["kind"] == "enum"]
    if fmt == "openapi":
        props = {c["name"]: {**decl(c), **({"nullable": True} if c["null"] else {})} for c in cols}
        item = {"type": "object", "additionalProperties": False, "required": list(props), "properties": props}
        info = {"title": "Bench", "version": "1", "description": comment}
        return json.dumps({"openapi": "3.0.3", "info": info, "paths": {}, "components": {"schemas": {"Item": item}}}, indent=1)
    if fmt == "graphql":
        out = [f"enum {decl(c)} {{ {' '.join(c['a'][0])} }}" for c in enums]
        body = [
            f"  {c['name']}: {decl(c) if c['kind'] != 'raw' else c['a'][0]}{'' if c['null'] or c['kind'] == 'raw' else '!'}" for c in cols
        ]
        if any("@constraint" in c["a"][0] for c in cols if c["kind"] == "raw"):
            out.append("directive @constraint(pattern: String) on FIELD_DEFINITION")
        return "\n".join([f'"{comment}"', "type Item {", *body, "}", *out])
    if fmt == "postgresql":
        out = [f"CREATE TYPE {decl(c)} AS ENUM ({', '.join(repr(v) for v in c['a'][0])});" for c in enums]
        body = [f"  {c['name']} {decl(c)}" + (" PRIMARY KEY" if c["kind"] == "id" else "" if c["null"] else " NOT NULL") for c in cols]
        return "\n".join([f"-- {comment}", *out, 'CREATE TABLE "Item" (', ",\n".join(body), ");"])
    if fmt == "mysql":
        body = [f"  `{c['name']}` {decl(c)}" + ("" if c["null"] else " NOT NULL") for c in cols]
        body += [f"  PRIMARY KEY (`{c['name']}`)" for c in cols if c["kind"] == "id"]
        return "\n".join([f"# {comment}", "CREATE TABLE `Item` (", ",\n".join(body), ") ENGINE=InnoDB;"])
    if fmt == "odata":
        out = [
            '<?xml version="1.0" encoding="utf-8"?>',
            f"<!-- {comment} -->",
            '<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx">',
            " <edmx:DataServices>",
            '  <Schema Namespace="Bench" xmlns="http://docs.oasis-open.org/odata/ns/edm">',
        ]
        for c in enums:
            out.append(
                f'   <EnumType Name="{c["name"].capitalize()}Kind">' + "".join(f'<Member Name="{v}"/>' for v in c["a"][0]) + "</EnumType>"
            )
        out.append('   <EntityType Name="Item">')
        out += [f'    <Key><PropertyRef Name="{c["name"]}"/></Key>' for c in cols if c["kind"] == "id"]
        out += [f'    <Property Name="{c["name"]}" {decl(c)}' + ("" if c["null"] else ' Nullable="false"') + "/>" for c in cols]
        return "\n".join([*out, "   </EntityType>", "  </Schema>", " </edmx:DataServices>", "</edmx:Edmx>"])
    return ",".join(f"{c['name']}:{decl(c)}{'?' if c['null'] else ''}" for c in cols)


def text_like(fmt: str, n: int) -> dict:
    """JSON Schema string with the values a `str`(n) or id column of the format can hold."""
    return {"type": "string"} if fmt in ("graphql", "csv") else STR(n)


def id_json(fmt: str) -> dict:
    """JSON Schema string with the legal values of an `id` column. GraphQL and CSV identifiers are
    the canonical identifier type, which has no empty value; the others are plain text columns."""
    return {"type": "string", "minLength": 1} if fmt in ("graphql", "csv") else STR(20)


def to_id(fmt: str, path: str) -> str:
    """Text into an `id` column; text into an identifier type needs an explicit conversion (CL-T-11)."""
    if fmt not in ("graphql", "csv"):
        return f(path)
    return f"{{op: cast_exact, value: {f(path)}, to: {{kind: identifier, namespace: {fmt}}}}}"


def enum_op(path: str, cases: dict) -> str:
    return f"{{op: map_enum, value: {f(path)}, cases: {{{', '.join(f'{k}: {v}' for k, v in cases.items())}}}}}"


# OData entity types are open. An approved rule closes the record where a law speaks about whole
# records (bijective and lens modes refuse open records, docs/proof-scope.md).
def closed(fmt: str) -> str:
    return "domain:\n  $: {closed: true}\n" if fmt == "odata" else ""


NEW: dict[str, dict[str, list[dict]]] = {}


def fcase(fmt: str, group: str, name: str, expect: dict, note: str, src, tgt, mode: str, body: str, extra: str = "") -> None:
    """A single-mapping case. Each side is a list of columns (native) or a dict (JSON Schema)."""
    files, schemas, refs = {}, {}, []
    for side, s, title in (("src", src, "S"), ("tgt", tgt, "T")):
        native = isinstance(s, list)
        file = f"{side}.{EXT[fmt] if native else 'json'}"
        files[file] = document(fmt, s) if native else schema(title, s.get("props", s), s.get("required"))
        schemas[side] = {"file": file}
        refs.append(f"{side}#{ENTITY[fmt] if native else title}")
    files["mapping.yaml"] = mapping(name, refs[0], refs[1], mode, body, extra)
    add(fmt, group, name, files, schemas, expect, note)


def add(fmt, group, name, files, schemas, expect, note, **kw) -> None:
    case(f"{FGROUPS[group]}-{fmt}-{name}", f"formats_{group}", files, expect, note=note, **kw)
    c = CASES.pop()
    c["formats"], c["schemas"] = [fmt], schemas
    NEW.setdefault(group, {}).setdefault(fmt, []).append(c)


FGROUPS = {"valid": "F1", "counterexample": "F2", "lens_or_approved_loss": "F3", "drift_multihop": "F4", "unsupported_empty": "F5"}
ST3 = ["new", "paid", "void"]
MERGE = {"new": "open", "paid": "open", "void": "closed"}
PERM = {"new": "N", "paid": "P", "void": "V"}

for fmt in FORMATS:

    def c(name, kind, *a, null=False, fmt=fmt):
        return col(fmt, name, kind, *a, null=null)

    _, lo, hi = SMALL[fmt]
    ident, key_in = id_json(fmt), {**STR(10), "minLength": 1}

    # ---- valid (6)
    fcase(
        fmt,
        "valid",
        "rename-enum",
        {"verdict": "verified", "obligations": {"roundtrip_left": "PROVED", "roundtrip_right": "PROVED"}},
        "rename and enum permutation between value sets of the same size",
        [c("id", "id"), c("status", "enum", ST3), c("memo", "str", 30)],
        {"key": ident, "state": ENUM(["N", "P", "V"]), "text": text_like(fmt, 30)},
        "bijective",
        f"  key: {f('id')}\n  state: {enum_op('status', PERM)}\n  text: {f('memo')}\n",
        closed(fmt),
    )
    fcase(
        fmt,
        "valid",
        "native-int",
        {"verdict": "verified", "obligations": {"target_validity": "PROVED", "collision:n": "PROVED"}},
        "the target range is exactly the range of the native integer type",
        [c("n", "int")],
        {"m": INT(lo, hi)},
        "preserve_selected",
        f"  m: {f('n')}\n",
        "preserve: [n]\n",
    )
    if fmt == "graphql":  # no exact decimal in SDL: the amount is an Int of cents
        fcase(
            fmt,
            "valid",
            "minor-units",
            {"verdict": "verified", "obligations": {"totality": "PROVED", "collision:cents": "PROVED"}},
            "integer cents become a scale-2 decimal exactly; the target holds the whole Int range",
            [c("cents", "int")],
            {"amount": {"type": "number", "multipleOf": 0.01, "minimum": -21474837, "maximum": 21474837}},
            "preserve_selected",
            f"  amount: {{op: from_minor_units, value: {f('cents')}, scale: 2}}\n",
            "preserve: [cents]\n",
        )
    else:
        fcase(
            fmt,
            "valid",
            "minor-units",
            {"verdict": "verified", "obligations": {"totality": "PROVED", "collision:amount": "PROVED"}},
            "a scale-2 decimal becomes integer cents exactly; the target holds every 12-digit value",
            [c("amount", "dec", 12, 2)],
            {"cents": INT(-(10**12), 10**12)},
            "preserve_selected",
            f"  cents: {{op: exact_minor_units, value: {f('amount')}, scale: 2}}\n",
            "preserve: [amount]\n",
        )
    fcase(
        fmt,
        "valid",
        "into-enum",
        {"verdict": "verified", "obligations": {"target_validity": "PROVED", "collision:state": "PROVED"}},
        "JSON values fit the native text and enum columns",
        {"key": key_in, "state": ENUM(["N", "P", "V"])},
        [c("id", "id"), c("status", "enum", ST3)],
        "preserve_selected",
        f"  id: {to_id(fmt, 'key')}\n  status: {enum_op('state', {v: k for k, v in PERM.items()})}\n",
        "preserve: [key, state]\n",
    )
    price = {"type": "number", "multipleOf": 0.01, "minimum": 0, "maximum": 1000}
    amount = ("amount", "int") if fmt == "graphql" else ("amount", "dec", 8, 2)
    op = f"{{op: exact_minor_units, value: {f('price')}, scale: 2}}" if fmt == "graphql" else f("price")
    fcase(
        fmt,
        "valid",
        "into-numbers",
        {"verdict": "verified", "obligations": {"target_validity": "PROVED", "collision:price": "PROVED", "collision:qty": "PROVED"}},
        "prices up to 1000.00 and quantities up to 100 fit the native number types",
        {"price": price, "qty": INT(0, 100)},
        [c(*amount), c("n", "int")],
        "preserve_selected",
        f"  amount: {op}\n  n: {f('qty')}\n",
        "preserve: [price, qty]\n",
    )
    nullable = {**text_like(fmt, 30), "type": ["string", "null"]}
    fcase(
        fmt,
        "valid",
        "nullable-kept",
        {"verdict": "verified", "obligations": {"target_validity": "PROVED", "collision:memo": "PROVED"}},
        "null and absent values stay distinct in a nullable, optional target field",
        [c("id", "id"), c("memo", "str", 30, null=True)],
        {"props": {"id": ident, "text": nullable}, "required": ["id"]},
        "preserve_selected",
        f"  id: {f('id')}\n  text: {f('memo')}\n",
        "preserve: [id, memo]\n",
    )

    # ---- counterexample (7)
    fcase(
        fmt,
        "counterexample",
        "enum-merge",
        {"verdict": "rejected", "obligations": {"collision:status": "COUNTEREXAMPLE"}},
        "new and paid both become open",
        [c("id", "id"), c("status", "enum", ST3)],
        {"id": ident, "state": ENUM(["closed", "open"])},
        "preserve_selected",
        f"  id: {f('id')}\n  state: {enum_op('status', MERGE)}\n",
        "preserve: [id, status]\n",
    )
    fcase(
        fmt,
        "counterexample",
        "int-overflow",
        {"verdict": "rejected", "obligations": {"target_validity": "COUNTEREXAMPLE"}},
        "the native integer type has values above the target maximum",
        [c("n", "int")],
        {"m": INT(lo, 1000)},
        "preserve_selected",
        f"  m: {f('n')}\n",
        "preserve: [n]\n",
    )
    fcase(
        fmt,
        "counterexample",
        "text-narrow",
        {"verdict": "rejected", "obligations": {"target_validity": "COUNTEREXAMPLE"}},
        "the native text type allows values longer than 8 characters",
        [c("memo", "str", 30)],
        {"text": STR(8)},
        "preserve_selected",
        f"  text: {f('memo')}\n",
        "preserve: [memo]\n",
    )
    if fmt == "csv":  # the CSV integer is 64-bit, so the narrow native type is a decimal
        fcase(
            fmt,
            "counterexample",
            "native-overflow",
            {"verdict": "rejected", "obligations": {"target_validity": "COUNTEREXAMPLE"}},
            "decimal(5,2) ends at 999.99, prices reach 1000.00",
            {"price": price},
            [c("amount", "dec", 5, 2)],
            "preserve_selected",
            f"  amount: {f('price')}\n",
            "preserve: [price]\n",
        )
    else:
        fcase(
            fmt,
            "counterexample",
            "native-overflow",
            {"verdict": "rejected", "obligations": {"target_validity": "COUNTEREXAMPLE"}},
            "the source range ends one above the maximum of the native integer type",
            {"m": INT(0, hi + 1)},
            [c("n", "int")],
            "preserve_selected",
            f"  n: {f('m')}\n",
            "preserve: [m]\n",
        )
    fcase(
        fmt,
        "counterexample",
        "null-default",
        {"verdict": "rejected", "obligations": {"collision:memo": "COUNTEREXAMPLE"}},
        "null becomes the literal 'none', which is also a legal text value",
        [c("id", "id"), c("memo", "str", 30, null=True)],
        {"id": ident, "text": text_like(fmt, 30)},
        "preserve_selected",
        f"  id: {f('id')}\n  text: {{op: coalesce, value: {f('memo')}, on_missing: {{op: lit, value: none}}, on_null: {{op: lit, value: none}}}}\n",
        "preserve: [id, memo]\n",
    )
    if fmt == "graphql":
        fcase(
            fmt,
            "counterexample",
            "first-item",
            {"verdict": "rejected", "obligations": {"totality": "COUNTEREXAMPLE"}},
            "[String!]! allows an empty list, which has no first item",
            [c("id", "id"), c("serials", "list")],
            {"id": ident, "serial": {"type": "string"}},
            "preserve_selected",
            f"  id: {f('id')}\n  serial: {{op: index, value: {f('serials')}, index: 0}}\n",
            "preserve: [id, serials]\n",
        )
    else:
        fcase(
            fmt,
            "counterexample",
            "inexact-minor-units",
            {"verdict": "rejected", "obligations": {"totality": "COUNTEREXAMPLE"}},
            "a third fraction digit cannot become cents",
            [c("amount", "dec", 9, 3)],
            {"cents": INT(-(10**9), 10**9)},
            "preserve_selected",
            f"  cents: {{op: exact_minor_units, value: {f('amount')}, scale: 2}}\n",
            "preserve: [amount]\n",
        )
    fcase(
        fmt,
        "counterexample",
        "sum-into-column",
        {"verdict": "rejected", "obligations": {"collision:a": "COUNTEREXAMPLE"}},
        "different pairs have the same sum",
        {"a": INT(), "b": INT()},
        [c("n", "int")],
        "preserve_selected",
        f"  n: {{op: add, a: {f('a')}, b: {f('b')}}}\n",
        "preserve: [a]\n",
    )

    # ---- lens or approved loss (3)
    fcase(
        fmt,
        "lens_or_approved_loss",
        "approved-merge",
        {"verdict": "verified", "obligations": {"collision:status": "PROVED"}},
        "the merge is exactly the approved equivalence",
        [c("id", "id"), c("status", "enum", ST3)],
        {"id": ident, "state": ENUM(["closed", "open"])},
        "preserve_selected",
        f"  id: {f('id')}\n  state: {enum_op('status', MERGE)}\n",
        "preserve:\n  - id\n  - {path: status, equiv: [[new, paid]]}\nlossPolicy: {reviewer: domain-owner}\n",
    )
    if FORMATS.index(fmt) % 2 == 0:
        fcase(
            fmt,
            "lens_or_approved_loss",
            "wrong-approval",
            {"verdict": "rejected", "obligations": {"collision:state": "COUNTEREXAMPLE"}},
            "the approval covers A/C, the mapping merges A/B",
            {"id": key_in, "state": ENUM(["A", "B", "C"])},
            [c("id", "id"), c("status", "enum", ["closed", "open"])],
            "preserve_selected",
            f"  id: {to_id(fmt, 'id')}\n  status: {enum_op('state', {'A': 'open', 'B': 'open', 'C': 'closed'})}\n",
            "preserve:\n  - id\n  - {path: state, equiv: [[A, C]]}\nlossPolicy: {reviewer: domain-owner}\n",
        )
    else:
        fcase(
            fmt,
            "lens_or_approved_loss",
            "invalid-complement",
            {"check": "error"},
            "the complement names a column that does not exist",
            [c("id", "id"), c("memo", "str", 30)],
            {"id": ident},
            "lens",
            f"  id: {f('id')}\n",
            "complement: {fields: [no_such_column], key: id}\nlossPolicy: {complement: enabled}\n" + closed(fmt),
        )
    fcase(
        fmt,
        "lens_or_approved_loss",
        "lens",
        {"verdict": "verified", "obligations": {"lens_get_put": "PROVED", "lens_put_get": "PROVED"}},
        "the hidden columns are kept in the complement and restored",
        [c("id", "id"), c("status", "enum", ST3), c("memo", "str", 30, null=True), c("n", "int")],
        {"id": ident, "state": ENUM(["N", "P", "V"])},
        "lens",
        f"  id: {f('id')}\n  state: {enum_op('status', PERM)}\n"
        f"inverse:\n  id: {to_id(fmt, 'id')}\n  status: {enum_op('state', {v: k for k, v in PERM.items()})}\n"
        "  memo: {op: complement, path: memo}\n  n: {op: complement, path: n}\n",
        "complement: {fields: [memo, n], key: id}\nlossPolicy: {complement: enabled}\n" + closed(fmt),
    )

    # ---- multi-hop with the format in the middle, and drift of a source in the format (2)
    ok = FORMATS.index(fmt) % 2 == 0
    back = {"new": "p", "paid": "q" if ok else "p", "void": "r"}
    file = f"b.{EXT[fmt]}"
    add(
        fmt,
        "drift_multihop",
        "chain-ok" if ok else "chain-loss",
        {
            "a.json": schema("A", {"id": key_in, "st": ENUM(["x", "y", "z"])}),
            file: document(fmt, [c("id", "id"), c("status", "enum", ST3)]),
            "c.json": schema("C", {"ref": ident, "code": ENUM(sorted(set(back.values())))}),
            "hop1.yaml": mapping(
                "hop1",
                "a#A",
                f"b#{ENTITY[fmt]}",
                "preserve_selected",
                f"  id: {to_id(fmt, 'id')}\n  status: {enum_op('st', {'x': 'new', 'y': 'paid', 'z': 'void'})}\n",
                "preserve: [id, st]\n",
            ),
            "hop2.yaml": mapping(
                "hop2",
                f"b#{ENTITY[fmt]}",
                "c#C",
                "preserve_selected",
                f"  ref: {f('id')}\n  code: {enum_op('status', back)}\n",
                "preserve: [id]\n",
            ),
        },
        {"a": {"file": "a.json"}, "b": {"file": file}, "c": {"file": "c.json"}},
        {"verdict": "verified" if ok else "rejected", "obligations": {"collision:st": "PROVED" if ok else "COUNTEREXAMPLE"}},
        "both hops are injective" if ok else "the second hop merges new and paid, which the first hop must preserve",
        kind="compose",
        mappings=["hop1.yaml", "hop2.yaml"],
    )

    base = [c("id", "id"), c("status", "enum", ST3), c("memo", "str", 30)] + ([] if fmt == "graphql" else [c("amount", "dec", 8, 2)])
    new, comment = list(base), "Synthetic benchmark schema"
    if fmt == "openapi":
        name, code, note = "enum-widened", 3, "the new source value has no case"
        new[1] = c("status", "enum", [*ST3, "lost"])
    elif fmt == "graphql":
        name, code, note = "comment-only", 0, "only a description changed"
        comment = "Synthetic benchmark schema, reworded"
    elif fmt == "postgresql":
        name, code, note = "precision-widened", 3, "numeric(10,2) values no longer fit the target"
        new[3] = c("amount", "dec", 10, 2)
    elif fmt == "mysql":
        name, code, note = "text-narrowed", 4, "the proof is stale but not broken"
        new[2] = c("memo", "str", 20)
    elif fmt == "odata":
        name, code, note = "text-widened", 3, "40-character values no longer fit the target"
        new[2] = c("memo", "str", 40)
    else:
        name, code, note = "precision-narrowed", 4, "the proof is stale but not broken"
        new[3] = c("amount", "dec", 6, 2)
    old_file, new_file = f"old.{EXT[fmt]}", f"new.{EXT[fmt]}"
    target = {"id": ident, "state": ENUM(["N", "P", "V"]), "text": text_like(fmt, 30)}
    copy = f"  id: {f('id')}\n  state: {enum_op('status', PERM)}\n  text: {f('memo')}\n"
    if fmt != "graphql":
        target["cents"] = INT(-(10**8), 10**8)
        copy += f"  cents: {{op: exact_minor_units, value: {f('amount')}, scale: 2}}\n"
    add(
        fmt,
        "drift_multihop",
        f"drift-{name}",
        {
            old_file: document(fmt, base),
            new_file: document(fmt, new, comment),
            "tgt.json": schema("T", target),
            "mapping.yaml": mapping("drift", f"old#{ENTITY[fmt]}", "tgt#T", "preserve_selected", copy, "preserve: [id, status, memo]\n"),
        },
        {"old": {"file": old_file}, "tgt": {"file": "tgt.json"}},
        {"exit": code},
        note,
        kind="drift",
        drift={"old": old_file, "new": new_file},
    )

    # ---- unsupported construct of the format, and a contradictory domain (2)
    # The first five targets carry a constraint that the format can state and ContractLens does not
    # model; the source values satisfy it, so nothing violates it and the result stays UNKNOWN.
    native = {
        "openapi": {"type": "string", "maxLength": 6, "not": {"enum": ["XX"]}},
        "graphql": 'String! @constraint(pattern: "^[A-Z]+$")',
        "postgresql": "varchar(6) CHECK (code ~ '^[A-Z]+$')",
        "mysql": "VARCHAR(6) CHECK (CHAR_LENGTH(code) >= 1)",
        "odata": 'Type="Edm.String" MaxLength="6" Unicode="false"',
    }
    if fmt in native:
        fcase(
            fmt,
            "unsupported_empty",
            "unmodeled-constraint",
            {"verdict": "inconclusive", "obligations": {"target_validity": "UNKNOWN", "collision:code": "PROVED"}},
            "valid, but the target constraint is not modeled: UNKNOWN, never PROVED",
            {"code": ENUM(["AB", "CD"])},
            [c("code", "raw", native[fmt])],
            "preserve_selected",
            f"  code: {enum_op('code', {'AB': 'AB', 'CD': 'CD'})}\n",
            "preserve: [code]\n",
        )
    else:
        fcase(
            fmt,
            "unsupported_empty",
            "number-to-text",
            {"verdict": "inconclusive", "obligations": {"collision:n": "UNKNOWN"}},
            "injective, but rendering numbers as text is outside the proof fragment",
            [c("n", "int")],
            {"text": {"type": "string"}},
            "preserve_selected",
            f"  text: {{op: to_string, value: {f('n')}}}\n",
            "preserve: [n]\n",
        )
    fcase(
        fmt,
        "unsupported_empty",
        "empty-domain",
        {"verdict": "rejected", "obligations": {"domain_sat": "INVALID_DOMAIN", "totality": "NOT_APPLICABLE"}},
        "the domain rule contradicts itself, so nothing is proved vacuously",
        [c("n", "int")],
        {"m": INT(lo, hi)},
        "preserve_selected",
        f"  m: {f('n')}\n",
        "domain:\n  n: {min: '500', max: '10'}\npreserve: [n]\n",
    )

# Rotate the templates from format to format, so that "every third case" reaches every format and
# different templates.
for per_format in NEW.values():
    size = len(per_format[FORMATS[0]])
    for k, fmt in enumerate(FORMATS):
        assert len(per_format[fmt]) == size
        CASES.extend(per_format[fmt][(k + j) % size] for j in range(size))

assert len(CASES) == 220, len(CASES)

# ================================================================ null keywords (6)
# Whether a field accepts null is the conjunction of its keywords and of what they refer to. Each
# template is written once in JSON Schema and once in OpenAPI 3.0 (`nullable`).
NULLABLE = {"jsonschema": lambda s: {**s, "type": ["string", "null"]}, "openapi": lambda s: {**s, "nullable": True}}
for fmt, nullable in NULLABLE.items():

    def null_schema(title: str, v: dict, fmt=fmt) -> str:
        """Record `title` with the field `v`, next to a definition `Maybe` that accepts null."""
        maybe = NULLABLE[fmt](STR(5))
        if fmt == "jsonschema":
            return json.dumps({**json.loads(schema(title, {"v": v})), "$defs": {"Maybe": maybe}}, indent=1)
        record = {"type": "object", "additionalProperties": False, "required": ["v"], "properties": {"v": v}}
        info = {"title": "Bench", "version": "1"}
        schemas = {title: record, "Maybe": maybe}
        return json.dumps({"openapi": "3.0.3", "info": info, "paths": {}, "components": {"schemas": schemas}}, indent=1)

    REF = {"$ref": "#/$defs/Maybe" if fmt == "jsonschema" else "#/components/schemas/Maybe"}
    AB = ENUM(["a", "b"])
    OK = {"verdict": "verified", "obligations": {"target_validity": "PROVED", "collision:v": "PROVED"}}
    BAD = {"verdict": "rejected", "obligations": {"target_validity": "COUNTEREXAMPLE"}}
    for name, src, tgt, expect, note in (
        ("N1-null-by-reference", REF, STR(5), BAD, "the referenced definition accepts null and the target refuses it"),
        (
            "N2-enum-refuses-null",
            nullable(ENUM(["a", "b", None])),
            nullable(AB),
            BAD,
            "the type of the target accepts null, its enum does not",
        ),
        ("N3-enum-without-null", nullable(AB), AB, OK, "the type of the source accepts null, its enum does not, so null never occurs"),
    ):
        ext = "json" if fmt == "jsonschema" else "openapi.json"
        files = {
            f"src.{ext}": null_schema("S", src),
            f"tgt.{ext}": null_schema("T", tgt),
            "mapping.yaml": mapping("copy", "src#S", "tgt#T", "preserve_selected", f"  v: {f('v')}\n", "preserve: [v]\n"),
        }
        case(f"{name}-{fmt}", "null_keywords", files, expect, note=note)
        CASES[-1] |= {"formats": [fmt], "schemas": {side: {"file": f"{side}.{ext}"} for side in ("src", "tgt")}}

assert len(CASES) == 226, len(CASES)
assert len({c["id"] for c in CASES}) == len(CASES)
if ROOT.exists():
    shutil.rmtree(ROOT)
manifest = []
for i, c in enumerate(CASES):
    c["holdout"] = i % 3 == 2  # stratified: every third case of every family
    d = ROOT / c["id"]
    d.mkdir(parents=True)
    names = [n for n in c["files"] if n.endswith(".json")]
    schemas = {Path(n).stem: {"file": n} for n in names if n not in ("old.json", "new.json") or n == "old.json"}
    schemas = c.pop("schemas", schemas)
    proj = {"apiVersion": "contractlens.io/v1", "kind": "Project", "name": c["id"], "schemas": schemas}
    (d / "contractlens.yaml").write_text(json.dumps(proj, indent=1) + "\n", newline="\n")
    for n, text in c.pop("files").items():
        (d / n).write_text(text + ("" if text.endswith("\n") else "\n"), newline="\n")
    meta = {k: v for k, v in c.items() if v is not None}
    (d / "case.json").write_text(json.dumps(meta, indent=1) + "\n", newline="\n")
    entry = {"id": c["id"], "category": c["category"], "holdout": c["holdout"]}
    manifest.append({**entry, "formats": c["formats"]} if "formats" in c else entry)
(ROOT / "index.json").write_text(json.dumps(manifest, indent=1) + "\n", newline="\n")
from collections import Counter  # noqa: E402

print(Counter(c["category"] for c in manifest), sum(c["holdout"] for c in manifest), "holdout")
