"""Generates ContractLensBench: 100 labelled mapping cases with ground truth fixed by construction.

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
if ROOT.exists():
    shutil.rmtree(ROOT)
manifest = []
for i, c in enumerate(CASES):
    c["holdout"] = i % 3 == 2  # stratified: every third case of every family
    d = ROOT / c["id"]
    d.mkdir(parents=True)
    names = [n for n in c["files"] if n.endswith(".json")]
    schemas = {Path(n).stem: {"file": n} for n in names if n not in ("old.json", "new.json") or n == "old.json"}
    proj = {"apiVersion": "contractlens.io/v1", "kind": "Project", "name": c["id"], "schemas": schemas}
    (d / "contractlens.yaml").write_text(json.dumps(proj, indent=1) + "\n", newline="\n")
    for n, text in c.pop("files").items():
        (d / n).write_text(text + ("" if text.endswith("\n") else "\n"), newline="\n")
    meta = {k: v for k, v in c.items() if v is not None}
    (d / "case.json").write_text(json.dumps(meta, indent=1) + "\n", newline="\n")
    manifest.append({"id": c["id"], "category": c["category"], "holdout": c["holdout"]})
(ROOT / "index.json").write_text(json.dumps(manifest, indent=1) + "\n", newline="\n")
from collections import Counter  # noqa: E402

print(Counter(c["category"] for c in manifest), sum(c["holdout"] for c in manifest), "holdout")
