//! CL-T-19 / spec §8.2: the SMT encoding of every supported operation and guard agrees with the
//! reference interpreter (error vs. value, and the value itself) on a finite set of inputs that
//! exercises missing, null, boundary, overflow, inexact and out-of-range cases.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::complement_value;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::{Value, from_json_typed};
use contractlens_verify::{Solver, conformance};
use serde_json::{Value as J, json};

fn solver() -> Solver {
    Solver::from_env()
        .expect("a z3 solver is required for verifier tests (set CONTRACTLENS_SOLVER)")
}

fn schema_with(name: &str, fields: Vec<Field>, closed: bool) -> SchemaIr {
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities
        .insert("Order".into(), Ty::Record { fields, closed });
    s
}

fn int(min: i64, max: i64) -> Ty {
    Ty::Int {
        min: Some(min),
        max: Some(max),
    }
}

fn dec(p: u32, s: u32, min: Option<&str>, max: Option<&str>) -> Ty {
    Ty::Decimal {
        precision: p,
        scale: s,
        min: min.map(String::from),
        max: max.map(String::from),
        max_fraction_digits: None,
    }
}

fn en(vs: &[&str]) -> Ty {
    Ty::Enum {
        values: vs.iter().map(|s| s.to_string()).collect(),
    }
}

fn str_max(n: u32) -> Ty {
    Ty::String {
        min_len: 0,
        max_len: Some(n),
        pattern: None,
        format: None,
        charset: None,
    }
}

fn vec_of(item: Ty, max: u32) -> Ty {
    Ty::Vector {
        item: Box::new(item),
        min_len: 0,
        max_len: Some(max),
        unique: false,
    }
}

fn opt(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, false, true)
}

fn build(yaml: &str, s: &SchemaIr, t: &SchemaIr) -> TransformIr {
    let (spec, _) = parse_mapping(yaml, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    });
    ir.unwrap_or_else(|| panic!("{yaml}\n{d:#?}"))
}

const I64_MIN: &str = "-9223372036854775808";
const I64_MAX: &str = "9223372036854775807";

fn source() -> SchemaIr {
    schema_with(
        "cs",
        vec![
            Field::new("a", int(-2, 2), true, false),
            Field::new("b", int(-1, 1), false, true),
            Field::new("d", dec(3, 1, Some("-0.2"), Some("0.2")), true, false),
            Field::new("big", Ty::int(), true, false),
            Field::new("s", en(&["p", "q", "r"]), true, false),
            Field::new("f", Ty::Bool, true, false),
            Field::new("t", str_max(3), true, false),
            Field::new("v", vec_of(int(-1, 1), 3), true, false),
            Field::new(
                "r",
                Ty::Record {
                    fields: vec![
                        Field::new("u", int(0, 1), false, false),
                        Field::new("k", int(0, 1), false, true),
                    ],
                    closed: true,
                },
                false,
                true,
            ),
            Field::new("ts", Ty::timestamp(), true, false),
        ],
        true,
    )
}

/// Inputs mixing every field's interesting values (index i picks value i mod len per field).
fn inputs() -> Vec<J> {
    let a = [json!(-2), json!(0), json!(2)];
    let b = [J::Null, json!(-1), json!("$missing"), json!(1)];
    let d = [
        json!("-0.2"),
        json!("0.1"),
        json!("0"),
        json!("0.2"),
        json!("-0.1"),
    ];
    let big: Vec<J> = [
        I64_MIN,
        "-3",
        "0",
        "4611686018427387904",
        I64_MAX,
        "922337203685477581",
    ]
    .iter()
    .map(|x| serde_json::from_str(x).unwrap())
    .collect();
    let s = [json!("p"), json!("q"), json!("r")];
    let f = [json!(true), json!(false)];
    let t = [json!(""), json!("ab"), json!("xyz"), json!("x")];
    let v = [json!([]), json!([1]), json!([-1, 0, 1]), json!([0, 0])];
    let r = [
        json!("$missing"),
        J::Null,
        json!({}),
        json!({"u": 1}),
        json!({"u": 0, "k": null}),
        json!({"k": 1}),
    ];
    let ts = [
        json!("2024-01-01T00:00:00Z"),
        json!("2024-02-29T23:59:59.123456789+14:00"),
    ];
    let mut out = vec![];
    for i in 0..60usize {
        let mut x = json!({});
        let mut put = |k: &str, v: &J| {
            if v != &json!("$missing") {
                x[k] = v.clone();
            }
        };
        put("a", &a[(i / 5) % a.len()]);
        put("b", &b[i % b.len()]);
        put("d", &d[i % d.len()]);
        put("big", &big[i % big.len()]);
        put("s", &s[i % s.len()]);
        put("f", &f[(i / 2) % f.len()]);
        put("t", &t[(i / 3) % t.len()]);
        put("v", &v[(i / 13) % v.len()]);
        put("r", &r[(i / 7) % r.len()]);
        put("ts", &ts[(i / 11) % ts.len()]);
        out.push(x);
    }
    out
}

/// One single-output mapping per operation/guard, with the output's target type.
fn cases() -> Vec<(&'static str, Ty, &'static str)> {
    let i = Ty::int;
    let d1 = || dec(18, 1, None, None);
    let d2 = || dec(18, 2, None, None);
    let s = Ty::string;
    let b = || Ty::Bool;
    vec![
        // arithmetic and checked overflow
        (
            "add",
            d1(),
            "{op: add, a: {op: field, path: a}, b: {op: field, path: d}}",
        ),
        (
            "add_ovf",
            i(),
            "{op: add, a: {op: field, path: big}, b: {op: field, path: a}}",
        ),
        (
            "sub_ovf",
            i(),
            "{op: sub, a: {op: field, path: big}, b: {op: field, path: a}}",
        ),
        (
            "sub_missing",
            i(),
            "{op: sub, a: {op: field, path: a}, b: {op: field, path: b}}",
        ),
        (
            "mul_lit",
            d1(),
            "{op: mul, a: {op: field, path: d}, b: {op: lit, value: 3}}",
        ),
        (
            "mul_ovf",
            i(),
            "{op: mul, a: {op: field, path: big}, b: {op: lit, value: 2}}",
        ),
        ("neg", i(), "{op: neg, value: {op: field, path: big}}"),
        (
            "neg_nullable",
            i(),
            "{op: neg, value: {op: field, path: b}}",
        ),
        // decimal conversions
        (
            "from_minor",
            d2(),
            "{op: from_minor_units, value: {op: field, path: a}, scale: 2}",
        ),
        (
            "exact_minor_inexact",
            i(),
            "{op: exact_minor_units, value: {op: field, path: d}, scale: 0}",
        ),
        (
            "exact_minor_ovf",
            i(),
            "{op: exact_minor_units, value: {op: field, path: big}, scale: 1}",
        ),
        (
            "rescale_down",
            dec(18, 0, None, None),
            "{op: rescale, value: {op: field, path: d}, scale: 0, rounding: half_even}",
        ),
        (
            "rescale_up_ovf",
            d1(),
            "{op: rescale, value: {op: field, path: big}, scale: 1, rounding: exact}",
        ),
        (
            "scale_ratio",
            d2(),
            "{op: scale_ratio, value: {op: field, path: a}, numer: 7, denom: 3, scale: 2, rounding: half_up}",
        ),
        (
            "scale_ratio_ovf",
            dec(18, 0, None, None),
            "{op: scale_ratio, value: {op: field, path: big}, numer: 3, denom: 2, scale: 0, rounding: floor}",
        ),
        (
            "cast_int",
            i(),
            "{op: cast_exact, value: {op: field, path: d}, to: {kind: int}}",
        ),
        (
            "cast_int_range",
            i(),
            "{op: cast_exact, value: {op: field, path: a}, to: {kind: int, min: 0, max: 1}}",
        ),
        (
            "cast_dec",
            dec(18, 2, None, None),
            "{op: cast_exact, value: {op: field, path: d}, to: {kind: decimal, precision: 3, scale: 2, max: '0.1'}}",
        ),
        (
            "cast_enum",
            en(&["ab", "x"]),
            "{op: cast_exact, value: {op: field, path: t}, to: {kind: enum, values: [ab, x]}}",
        ),
        (
            "cast_string",
            s(),
            "{op: cast_exact, value: {op: field, path: t}, to: {kind: string, maxLen: 1}}",
        ),
        // comparisons and equality (scale-normalized, missing/null aware)
        (
            "eq_enum",
            b(),
            "{op: eq, a: {op: field, path: s}, b: {op: lit, value: p}}",
        ),
        (
            "eq_nullable",
            b(),
            "{op: eq, a: {op: field, path: b}, b: {op: lit, value: 1}}",
        ),
        (
            "ne_scaled",
            b(),
            "{op: ne, a: {op: field, path: a}, b: {op: field, path: d}}",
        ),
        (
            "eq_null",
            b(),
            "{op: eq, a: {op: field, path: b}, b: {op: lit, value: null}}",
        ),
        (
            "ne_bool",
            b(),
            "{op: ne, a: {op: field, path: f}, b: {op: lit, value: true}}",
        ),
        (
            "eq_string",
            b(),
            "{op: eq, a: {op: field, path: t}, b: {op: lit, value: ab}}",
        ),
        (
            "eq_ts",
            b(),
            "{op: eq, a: {op: field, path: ts}, b: {op: lit, value: '2024-01-01T00:00:00Z'}}",
        ),
        (
            "lt",
            b(),
            "{op: lt, a: {op: field, path: a}, b: {op: field, path: d}}",
        ),
        (
            "le_missing",
            b(),
            "{op: le, a: {op: field, path: a}, b: {op: field, path: b}}",
        ),
        (
            "gt",
            b(),
            "{op: gt, a: {op: field, path: big}, b: {op: field, path: a}}",
        ),
        (
            "ge",
            b(),
            "{op: ge, a: {op: field, path: d}, b: {op: lit, value: 0}}",
        ),
        // boolean guards (short-circuit)
        (
            "and_guard",
            b(),
            "{op: and, args: [{op: is_present, value: {op: field, path: b}}, {op: lt, a: {op: field, path: b}, b: {op: lit, value: 0}}]}",
        ),
        (
            "and_unguarded",
            b(),
            "{op: and, args: [{op: field, path: f}, {op: lt, a: {op: field, path: b}, b: {op: lit, value: 0}}]}",
        ),
        (
            "or_guard",
            b(),
            "{op: or, args: [{op: is_missing, value: {op: field, path: b}}, {op: is_null, value: {op: field, path: b}}, {op: gt, a: {op: field, path: b}, b: {op: lit, value: 0}}]}",
        ),
        ("not", b(), "{op: not, value: {op: field, path: f}}"),
        (
            "is_missing",
            b(),
            "{op: is_missing, value: {op: field, path: b}}",
        ),
        ("is_null", b(), "{op: is_null, value: {op: field, path: b}}"),
        (
            "is_present_nested",
            b(),
            "{op: is_present, value: {op: field, path: r.u}}",
        ),
        // branching and absence handling
        (
            "if_mixed_scale",
            d1(),
            "{op: if, cond: {op: field, path: f}, then: {op: field, path: a}, else: {op: field, path: d}}",
        ),
        (
            "if_mixed_scale_ovf",
            d1(),
            "{op: if, cond: {op: field, path: f}, then: {op: field, path: big}, else: {op: field, path: d}}",
        ),
        (
            "if_null_branch",
            i(),
            "{op: if, cond: {op: lt, a: {op: field, path: a}, b: {op: lit, value: 0}}, then: {op: lit, value: null}, else: {op: field, path: a}}",
        ),
        (
            "if_guard",
            i(),
            "{op: if, cond: {op: is_present, value: {op: field, path: b}}, then: {op: neg, value: {op: field, path: b}}, else: {op: neg, value: {op: field, path: big}}}",
        ),
        (
            "coalesce_mixed_ovf",
            d1(),
            "{op: coalesce, value: {op: field, path: b}, on_missing: {op: field, path: big}, on_null: {op: field, path: d}}",
        ),
        (
            "coalesce_nested",
            i(),
            "{op: coalesce, value: {op: field, path: r.k}, on_null: {op: lit, value: 7}, on_missing: {op: lit, value: 8}}",
        ),
        (
            "map_enum_total",
            en(&["P", "Q"]),
            "{op: map_enum, value: {op: field, path: s}, cases: {p: P, q: Q, r: P}}",
        ),
        (
            "map_enum_default",
            en(&["P", "Z"]),
            "{op: map_enum, value: {op: field, path: s}, cases: {p: P}, default: Z}",
        ),
        (
            "map_enum_string",
            en(&["X", "Y"]),
            "{op: map_enum, value: {op: field, path: t}, cases: {ab: X}, default: Y}",
        ),
        // strings and timestamps
        ("lit_string", s(), "{op: lit, value: hello}"),
        ("field_string", s(), "{op: field, path: t}"),
        ("field_ts", Ty::timestamp(), "{op: field, path: ts}"),
        // vectors
        ("len", i(), "{op: len, value: {op: field, path: v}}"),
        (
            "index0",
            i(),
            "{op: index, value: {op: field, path: v}, index: 0}",
        ),
        (
            "index2",
            i(),
            "{op: index, value: {op: field, path: v}, index: 2}",
        ),
        (
            "index_beyond_bound",
            i(),
            "{op: index, value: {op: field, path: v}, index: 9}",
        ),
        (
            "vmap",
            vec_of(i(), 3),
            "{op: vmap, value: {op: field, path: v}, body: {op: add, a: {op: item}, b: {op: lit, value: 1}}}",
        ),
        (
            "vmap_partial",
            vec_of(i(), 3),
            "{op: vmap, value: {op: field, path: v}, body: {op: cast_exact, value: {op: item}, to: {kind: int, min: 0}}}",
        ),
        (
            "vector",
            vec_of(i(), 2),
            "{op: vector, items: [{op: field, path: a}, {op: field, path: b}]}",
        ),
        // records and nested access
        (
            "record",
            Ty::Record {
                fields: vec![
                    Field::new("x", i(), true, false),
                    Field::new("y", i(), false, true),
                ],
                closed: true,
            },
            "{op: record, fields: {x: {op: field, path: a}, y: {op: field, path: b}}}",
        ),
        (
            "get",
            i(),
            "{op: get, value: {op: record, fields: {x: {op: field, path: a}, y: {op: field, path: b}}}, path: y}",
        ),
        (
            "get_field",
            i(),
            "{op: get, value: {op: field, path: r}, path: u}",
        ),
        ("field_nested", i(), "{op: field, path: r.k}"),
    ]
}

/// Cases whose runtime failure (overflow, inexact, absent operand, uncovered value, range,
/// index) must be exercised by the inputs.
const MUST_FAIL: &[&str] = &[
    "add_ovf",
    "sub_ovf",
    "sub_missing",
    "mul_ovf",
    "neg",
    "exact_minor_inexact",
    "exact_minor_ovf",
    "rescale_up_ovf",
    "scale_ratio_ovf",
    "cast_int",
    "cast_int_range",
    "cast_dec",
    "cast_enum",
    "cast_string",
    "le_missing",
    "and_unguarded",
    "if_mixed_scale_ovf",
    "if_guard",
    "coalesce_mixed_ovf",
    "index0",
    "index2",
    "index_beyond_bound",
    "vmap_partial",
    "vector",
];

#[test]
fn every_supported_operation_conforms_to_the_interpreter() {
    let solver = solver();
    let src = source();
    let xs: Vec<(J, Value)> = inputs()
        .into_iter()
        .map(|x| {
            let v = from_json_typed(&x, &src.entities["Order"], "")
                .unwrap_or_else(|e| panic!("{x}: {e:?}"));
            (x, v)
        })
        .collect();
    let mut covered = std::collections::BTreeSet::new();
    for (name, ty, expr) in cases() {
        let tgt = schema_with("ct", vec![opt("o", ty)], true);
        let y = format!(
            "apiVersion: contractlens.io/v1\nsource: cs#Order\ntarget: ct#Order\nmode: explicit_loss\nlossPolicy: {{allow: [a, b, d, big, s, f, t, v, r, ts]}}\nmapping:\n  o: {expr}\n"
        );
        let ir = build(&y, &src, &tgt);
        ir.outputs[0].node.walk(&mut |n| {
            covered.insert(
                serde_json::to_value(&n.op).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            );
        });
        let (mut ok, mut err) = (0, 0);
        for (x, v) in &xs {
            assert_eq!(
                conformance::agrees(std::slice::from_ref(&ir), v, &solver),
                Ok(true),
                "case {name}, input {x}"
            );
            match contractlens_verify::run_chain(std::slice::from_ref(&ir), v) {
                Ok(_) => ok += 1,
                Err(_) => err += 1,
            }
        }
        // Every case sees at least one value; cases built around a failure see it fail.
        assert!(
            ok > 0 || name.ends_with("beyond_bound"),
            "{name}: never succeeds"
        );
        if MUST_FAIL.contains(&name) {
            assert!(err > 0, "{name}: the failure case is never exercised");
        }
    }
    // Every op the encoder certifies, except the lens-only `complement` (below), is covered.
    for op in [
        "field",
        "get",
        "item",
        "lit",
        "record",
        "vector",
        "map_enum",
        "if",
        "eq",
        "ne",
        "lt",
        "le",
        "gt",
        "ge",
        "and",
        "or",
        "not",
        "is_missing",
        "is_null",
        "is_present",
        "coalesce",
        "add",
        "sub",
        "mul",
        "neg",
        "exact_minor_units",
        "from_minor_units",
        "rescale",
        "scale_ratio",
        "cast_exact",
        "len",
        "index",
        "vmap",
    ] {
        assert!(covered.contains(op), "op {op} not covered: {covered:?}");
    }
}

/// Lens put with `complement` reads, and bijective inverses, agree with the interpreter.
#[test]
fn inverse_and_complement_reads_conform() {
    let solver = solver();
    let src = schema_with(
        "ls",
        vec![
            Field::new("id", str_max(4), true, false),
            Field::new(
                "status",
                en(&["pending", "reserved", "shipped"]),
                true,
                false,
            ),
            Field::new("warehouse", str_max(4), true, false),
            Field::new("n", int(0, 3), false, true),
        ],
        true,
    );
    let tgt = schema_with(
        "lt",
        vec![
            Field::new("id", str_max(4), true, false),
            Field::new("active", Ty::Bool, true, false),
        ],
        true,
    );
    let y = "apiVersion: contractlens.io/v1\nsource: ls#Order\ntarget: lt#Order\nmode: lens\ncomplement: {fields: [status, warehouse, n], key: id}\nlossPolicy: {complement: enabled}\nmapping:\n  id: {op: field, path: id}\n  active: {op: ne, a: {op: field, path: status}, b: {op: lit, value: shipped}}\ninverse:\n  id: {op: field, path: id}\n  warehouse: {op: complement, path: warehouse}\n  n: {op: coalesce, value: {op: complement, path: n}, on_null: {op: lit, value: 0}}\n  status:\n    op: if\n    cond: {op: field, path: active}\n    then:\n      op: if\n      cond: {op: eq, a: {op: complement, path: status}, b: {op: lit, value: shipped}}\n      then: {op: lit, value: pending}\n      else: {op: complement, path: status}\n    else: {op: lit, value: shipped}\n";
    let ir = build(y, &src, &tgt);
    let mut n = 0;
    for st in ["pending", "reserved", "shipped"] {
        for nv in [json!("$missing"), J::Null, json!(2)] {
            for (vid, active) in [("k1", true), ("k2", false)] {
                let mut x = json!({"id": "k0", "status": st, "warehouse": "w"});
                if nv != json!("$missing") {
                    x["n"] = nv.clone();
                }
                let xv = from_json_typed(&x, &src.entities["Order"], "").unwrap();
                let c = complement_value(&ir, &xv);
                let v = from_json_typed(
                    &json!({"id": vid, "active": active}),
                    &tgt.entities["Order"],
                    "",
                )
                .unwrap();
                assert_eq!(
                    conformance::agrees_inverse(&ir, &v, c.as_ref(), &solver),
                    Ok(true),
                    "source {x}, view {vid}/{active}"
                );
                n += 1;
            }
        }
    }
    assert_eq!(n, 18);

    let bs = schema_with(
        "bs",
        vec![
            Field::new("st", en(&["new", "done"]), true, false),
            Field::new("w", int(-5, 5), true, false),
        ],
        true,
    );
    let bt = schema_with(
        "bt",
        vec![
            Field::new("st", en(&["NEW", "DONE"]), true, false),
            Field::new("w", Ty::int(), true, false),
        ],
        true,
    );
    let ir = build(
        "apiVersion: contractlens.io/v1\nsource: bs#Order\ntarget: bt#Order\nmode: bijective\nmapping:\n  st: {op: map_enum, value: {op: field, path: st}, cases: {new: NEW, done: DONE}}\n  w: {op: exact_minor_units, value: {op: field, path: w}, scale: 1}\n",
        &bs,
        &bt,
    );
    assert!(ir.inverse.is_some());
    for st in ["NEW", "DONE"] {
        for w in [-50i64, -7, 0, 30, 51, i64::MAX] {
            let v = from_json_typed(&json!({"st": st, "w": w}), &bt.entities["Order"], "").unwrap();
            assert_eq!(
                conformance::agrees_inverse(&ir, &v, None, &solver),
                Ok(true),
                "{st} {w}"
            );
        }
    }
}

/// Chain hand-off: the domain guard of the next stage (closed records, ranges) is encoded.
#[test]
fn chain_handoff_conforms() {
    let solver = solver();
    // `m` is never supplied: it makes `extra` absent for x >= 5.
    let v = schema_with(
        "v",
        vec![
            Field::new("x", int(0, 10), true, false),
            Field::new("m", Ty::int(), false, false),
        ],
        true,
    );
    let a = schema_with(
        "a",
        vec![
            Field::new("y", Ty::int(), true, false),
            Field::new("extra", Ty::int(), false, false),
        ],
        false,
    );
    let c = schema_with("c", vec![Field::new("z", Ty::int(), true, false)], true);
    let s1 = build(
        "apiVersion: contractlens.io/v1\nsource: v#Order\ntarget: a#Order\nmode: explicit_loss\nlossPolicy: {allow: [x, m]}\nmapping:\n  y: {op: field, path: x}\n  extra: {op: if, cond: {op: lt, a: {op: field, path: x}, b: {op: lit, value: 5}}, then: {op: field, path: x}, else: {op: field, path: m}}\n",
        &v,
        &a,
    );
    for closed in [true, false] {
        for max in [3, 10] {
            let b = schema_with("b", vec![Field::new("y", int(0, max), true, false)], closed);
            let s2 = build(
                "apiVersion: contractlens.io/v1\nsource: b#Order\ntarget: c#Order\nmode: explicit_loss\nlossPolicy: {allow: [y]}\nmapping:\n  z: {op: field, path: y}\n",
                &b,
                &c,
            );
            let chain = [s1.clone(), s2];
            for x in [0, 2, 4, 5, 7, 10] {
                let xv = from_json_typed(&json!({"x": x}), &v.entities["Order"], "").unwrap();
                assert_eq!(
                    conformance::agrees(&chain, &xv, &solver),
                    Ok(true),
                    "closed {closed}, max {max}, x {x}"
                );
            }
        }
    }
}
