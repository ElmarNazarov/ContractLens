//! Regression tests for soundness defects: rules that were reported but not enforced,
//! silently dropped outputs, runtime panics behind PROVED obligations, unmodelled fields in
//! preserved projections, unit/namespace confusion and unbound lens complements.
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::{backward_json, forward_json, lens_get_json, lens_put_json};
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Annotations, Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use serde_json::json;

fn schema(name: &str, fields: Vec<Field>) -> SchemaIr {
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities.insert(
        "E".into(),
        Ty::Record {
            fields,
            closed: true,
        },
    );
    s
}

fn build(yaml: &str, s: &SchemaIr, t: &SchemaIr) -> (Option<TransformIr>, Vec<Diagnostic>) {
    let (spec, _) = parse_mapping(yaml, &Limits::for_mappings()).expect("parse");
    compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    })
}

fn head(mode: &str) -> String {
    format!("apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: {mode}\n")
}

fn errors(d: &[Diagnostic]) -> Vec<String> {
    d.iter()
        .filter(|x| x.severity == Severity::Error)
        .map(|x| x.code.clone())
        .collect()
}

fn ok(ir: Option<TransformIr>, d: &[Diagnostic]) -> TransformIr {
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

fn en(vs: &[&str]) -> Ty {
    Ty::Enum {
        values: vs.iter().map(|s| s.to_string()).collect(),
    }
}

fn dec(scale: u32) -> Ty {
    Ty::Decimal {
        precision: 18,
        scale,
        min: None,
        max: None,
        max_fraction_digits: None,
    }
}

fn ident(ns: &str) -> Ty {
    Ty::Identifier {
        namespace: ns.into(),
        max_len: None,
        pattern: None,
    }
}

fn annotated(name: &str, ty: Ty, a: Annotations) -> Field {
    let mut f = Field::new(name, ty, true, false);
    f.annotations = a;
    f
}

fn unit(u: Option<&str>, d: Option<&str>) -> Annotations {
    Annotations {
        unit: u.map(String::from),
        dimension: d.map(String::from),
        ..Default::default()
    }
}

// --- domain rules -------------------------------------------------------------------------

#[test]
fn domain_rules_that_do_not_apply_to_the_field_type_are_rejected() {
    let s = schema(
        "s",
        vec![
            Field::new("qty", Ty::int(), true, false),
            Field::new("name", Ty::string(), true, false),
            Field::new("st", en(&["a", "b"]), true, false),
            Field::new("ok", Ty::Bool, true, false),
            Field::new("amt", dec(2), true, false),
        ],
    );
    let t = schema("t", vec![Field::new("qty", Ty::int(), true, false)]);
    let m = "mapping:\n  qty: {op: field, path: qty}\n";
    for rule in [
        "qty: {values: ['1', '2']}",
        "qty: {maxLen: 3}",
        "qty: {minItems: 1}",
        "name: {min: '1'}",
        "name: {maxItems: 2}",
        "st: {max: '3'}",
        "st: {maxLen: 1}",
        "ok: {min: '0'}",
        "amt: {values: ['1.00']}",
    ] {
        let y = format!("{}domain:\n  {rule}\n{m}", head("preserve_selected"));
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{rule} was accepted");
        assert!(
            errors(&d).contains(&"DOMAIN_INVALID".to_string()),
            "{rule}: {d:?}"
        );
    }
    // Applicable rules and presence flags on any type are still accepted.
    let y = format!(
        "{}domain:\n  qty: {{min: '1', max: '5'}}\n  name: {{maxLen: 4, values: [ab]}}\n  st: {{values: [a]}}\n  ok: {{notNull: true}}\n  amt: {{maxFractionDigits: 1}}\n{m}",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d);
}

// --- identifier namespaces ---------------------------------------------------------------

#[test]
fn identifiers_do_not_cross_namespaces_implicitly() {
    let s = schema(
        "s",
        vec![Field::new("customer_id", ident("crm"), true, false)],
    );
    let t = schema(
        "t",
        vec![Field::new("account_id", ident("billing"), true, false)],
    );
    let y = format!(
        "{}mapping:\n  account_id: {{op: field, path: customer_id}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_INCOMPATIBLE".to_string()),
        "{d:?}"
    );
    // An explicit, reviewed cast is allowed.
    let y = format!(
        "{}mapping:\n  account_id: {{op: cast_exact, value: {{op: field, path: customer_id}}, to: {{kind: identifier, namespace: billing}}}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d);
    // Same namespace, or an unnamespaced side, stays assignable.
    let t2 = schema(
        "t",
        vec![Field::new("account_id", ident("crm"), true, false)],
    );
    let y = format!(
        "{}mapping:\n  account_id: {{op: field, path: customer_id}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t2);
    ok(ir, &d);
    let t3 = schema("t", vec![Field::new("account_id", ident(""), true, false)]);
    let (ir, d) = build(&y, &s, &t3);
    ok(ir, &d);
}

// --- literals -----------------------------------------------------------------------------

#[test]
fn decimal_string_literals_are_never_dropped() {
    let s = schema("s", vec![Field::new("x", Ty::int(), true, false)]);
    let t = schema(
        "t",
        vec![
            Field::new("x", Ty::int(), true, false),
            Field::new("fee", dec(2), false, false),
        ],
    );
    for (lit, want) in [
        ("'1.'", "1.00"),
        ("'+1.5'", "1.50"),
        ("'.5'", "0.50"),
        ("' 2.5'", "2.50"),
    ] {
        let y = format!(
            "{}mapping:\n  x: {{op: field, path: x}}\n  fee: {{op: lit, value: {lit}, type: decimal}}\n",
            head("preserve_selected")
        );
        let (ir, d) = build(&y, &s, &t);
        let ir = ok(ir, &d);
        assert_eq!(ir.outputs.len(), 2, "{lit}: output dropped");
        let out = forward_json(&ir, &json!({"x": 5})).unwrap();
        assert_eq!(out["fee"].to_string(), want, "{lit}");
    }
}

#[test]
fn literals_beyond_the_supported_scale_or_range_are_rejected() {
    let s = schema("s", vec![Field::new("a", Ty::int(), true, false)]);
    let t = schema("t", vec![Field::new("f", Ty::Bool, true, false)]);
    for lit in [
        "{op: lit, value: '0.000000000000000000000000000001', type: decimal}",
        "{op: lit, value: 0.000000000000000000000000000001}",
        "{op: lit, value: '99999999999999999999', type: decimal}",
    ] {
        let y = format!(
            "{}mapping:\n  f: {{op: eq, a: {{op: field, path: a}}, b: {lit}}}\n",
            head("preserve_selected")
        );
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{lit} accepted");
        assert!(errors(&d).contains(&"TYPE_LITERAL".to_string()), "{d:?}");
    }
}

#[test]
fn comparisons_with_mixed_scales_do_not_panic() {
    // Scale-18 literal against a large integer: rescaling to a common scale overflows i128
    // for some inputs; comparison must still be exact and total.
    let s = schema(
        "s",
        vec![Field::new(
            "a",
            Ty::Int {
                min: None,
                max: None,
            },
            true,
            false,
        )],
    );
    let t = schema(
        "t",
        vec![
            Field::new("eq", Ty::Bool, true, false),
            Field::new("lt", Ty::Bool, true, false),
        ],
    );
    let y = format!(
        "{}mapping:\n  eq: {{op: eq, a: {{op: field, path: a}}, b: {{op: lit, value: '0.000000000000000001', type: decimal}}}}\n  lt: {{op: lt, a: {{op: lit, value: '0.000000000000000001', type: decimal}}, b: {{op: field, path: a}}}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    for (a, eq, lt) in [
        (json!(i64::MAX), false, true),
        (json!(i64::MIN), false, false),
        (json!(0), false, false),
        (json!(1), false, true),
    ] {
        let out = forward_json(&ir, &json!({ "a": a })).unwrap();
        assert_eq!(out, json!({"eq": eq, "lt": lt}), "a = {a}");
    }
}

// --- opaque fields ------------------------------------------------------------------------

fn opaque_src() -> SchemaIr {
    schema(
        "s",
        vec![
            Field::new("w", Ty::int(), true, false),
            Field::new(
                "q",
                Ty::Opaque {
                    reason: "oneOf".into(),
                },
                true,
                false,
            ),
        ],
    )
}

#[test]
fn opaque_fields_cannot_be_preserved_or_prohibited() {
    let s = opaque_src();
    let t = schema("t", vec![Field::new("w", Ty::int(), true, false)]);
    let m = "mapping:\n  w: {op: field, path: w}\n";
    for extra in [
        "preserve: [w, q]\n",
        "preserve: [w]\nlossPolicy: {prohibited: [q]}\n",
    ] {
        let y = format!("{}{extra}{m}", head("preserve_selected"));
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{extra}");
        assert!(
            errors(&d).contains(&"POLICY_OPAQUE_FIELD".to_string()),
            "{d:?}"
        );
    }
    // Bijective / explicit-loss modes preserve every source field, including q.
    for mode in ["bijective", "explicit_loss"] {
        let y = format!("{}{m}", head(mode));
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{mode}");
        assert!(
            errors(&d).contains(&"POLICY_OPAQUE_FIELD".to_string()),
            "{mode}: {d:?}"
        );
    }
    // Declaring the loss of q is honest and accepted.
    let y = format!("{}lossPolicy: {{allow: [q]}}\n{m}", head("explicit_loss"));
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d);
    // Not preserving q in preserve_selected is fine too.
    let y = format!("{}preserve: [w]\n{m}", head("preserve_selected"));
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d);
}

#[test]
fn nested_opaque_parts_count_as_opaque() {
    let s = schema(
        "s",
        vec![Field::new(
            "addr",
            Ty::Record {
                fields: vec![
                    Field::new("city", Ty::string(), true, false),
                    Field::new(
                        "geo",
                        Ty::Opaque {
                            reason: "float".into(),
                        },
                        false,
                        false,
                    ),
                ],
                closed: true,
            },
            true,
            false,
        )],
    );
    let t = schema("t", vec![Field::new("city", Ty::string(), true, false)]);
    let y = format!(
        "{}preserve: [addr]\nmapping:\n  city: {{op: field, path: addr.city}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"POLICY_OPAQUE_FIELD".to_string()),
        "{d:?}"
    );
}

// --- units, dimensions, currency ----------------------------------------------------------

#[test]
fn unit_and_dimension_mismatches_are_rejected() {
    let s = schema(
        "s",
        vec![annotated("w", dec(3), unit(Some("kg"), Some("mass")))],
    );
    let y = format!(
        "{}preserve: [w]\nmapping:\n  w: {{op: field, path: w}}\n",
        head("preserve_selected")
    );
    let t_g = schema(
        "t",
        vec![annotated("w", dec(3), unit(Some("g"), Some("mass")))],
    );
    let (ir, d) = build(&y, &s, &t_g);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_UNIT_MISMATCH".to_string()),
        "{d:?}"
    );

    let t_m = schema(
        "t",
        vec![annotated("w", dec(3), unit(Some("m"), Some("length")))],
    );
    let (ir, d) = build(&y, &s, &t_m);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_DIMENSION_MISMATCH".to_string()),
        "{d:?}"
    );

    // Units hidden behind arithmetic, branches and coalesce are tracked as well.
    let y2 = format!(
        "{}mapping:\n  w: {{op: neg, value: {{op: rescale, value: {{op: field, path: w}}, scale: 3, rounding: exact}}}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y2, &s, &t_g);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_UNIT_MISMATCH".to_string()),
        "{d:?}"
    );

    // An explicit conversion (scale_ratio) changes the unit, never the dimension.
    let conv = format!(
        "{}mapping:\n  w: {{op: scale_ratio, value: {{op: field, path: w}}, numer: 1000, denom: 1, scale: 3, rounding: exact}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&conv, &s, &t_g);
    ok(ir, &d);
    let (ir, d) = build(&conv, &s, &t_m);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_DIMENSION_MISMATCH".to_string()),
        "{d:?}"
    );

    // Same unit, or an unannotated target, type-checks.
    let t_kg = schema(
        "t",
        vec![annotated("w", dec(3), unit(Some("kg"), Some("mass")))],
    );
    let (ir, d) = build(&y, &s, &t_kg);
    ok(ir, &d);
    let t_plain = schema("t", vec![Field::new("w", dec(3), true, false)]);
    let (ir, d) = build(&y, &s, &t_plain);
    ok(ir, &d);
}

#[test]
fn mixing_units_inside_an_expression_is_rejected() {
    let s = schema(
        "s",
        vec![
            annotated("a", dec(3), unit(Some("kg"), Some("mass"))),
            annotated("b", dec(3), unit(Some("g"), Some("mass"))),
            Field::new("c", Ty::Bool, true, false),
        ],
    );
    let t = schema("t", vec![Field::new("w", dec(3), true, false)]);
    for e in [
        "{op: add, a: {op: field, path: a}, b: {op: field, path: b}}",
        "{op: if, cond: {op: field, path: c}, then: {op: field, path: a}, else: {op: field, path: b}}",
    ] {
        let y = format!("{}mapping:\n  w: {e}\n", head("preserve_selected"));
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{e}");
        assert!(
            errors(&d).contains(&"TYPE_UNIT_MISMATCH".to_string()),
            "{d:?}"
        );
    }
    let t2 = schema("t", vec![Field::new("w", Ty::Bool, true, false)]);
    let y = format!(
        "{}mapping:\n  w: {{op: lt, a: {{op: field, path: a}}, b: {{op: field, path: b}}}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t2);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_UNIT_MISMATCH".to_string()),
        "{d:?}"
    );
    // Adding a unitless literal keeps the unit and is fine.
    let y = format!(
        "{}mapping:\n  w: {{op: add, a: {{op: field, path: a}}, b: {{op: lit, value: '1.5', type: decimal}}}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d);
}

#[test]
fn amounts_in_different_currency_fields_are_not_combined() {
    let cur = |c: &str| Annotations {
        currency_field: Some(c.into()),
        ..Default::default()
    };
    let s = schema(
        "s",
        vec![
            annotated("a", dec(2), cur("ca")),
            annotated("b", dec(2), cur("cb")),
            annotated("c", dec(2), cur("ca")),
            Field::new("ca", en(&["EUR", "USD"]), true, false),
            Field::new("cb", en(&["EUR", "USD"]), true, false),
        ],
    );
    let t = schema(
        "t",
        vec![
            Field::new("x", dec(2), false, false),
            Field::new("y", Ty::Bool, false, false),
        ],
    );
    let check = |out: &str| {
        let y = format!("{}mapping:\n  {out}\n", head("explicit_loss"));
        errors(&build(&y, &s, &t).1)
    };
    let f = |p: &str| format!("{{op: field, path: {p}}}");
    let code = "TYPE_CURRENCY_MISMATCH".to_string();
    for op in ["add", "sub"] {
        let e = check(&format!("x: {{op: {op}, a: {}, b: {}}}", f("a"), f("b")));
        assert!(e.contains(&code), "{op}: {e:?}");
        let e = check(&format!("x: {{op: {op}, a: {}, b: {}}}", f("a"), f("c")));
        assert!(!e.contains(&code), "same currency field, {op}: {e:?}");
    }
    let e = check(&format!("y: {{op: lt, a: {}, b: {}}}", f("a"), f("b")));
    assert!(e.contains(&code), "{e:?}");
    // A branch chooses one amount; the mapping can choose its currency by the same condition.
    let e = check(&format!(
        "x: {{op: if, cond: {{op: eq, a: {}, b: {{op: lit, value: EUR}}}}, then: {}, else: {}}}",
        f("ca"),
        f("a"),
        f("b")
    ));
    assert!(!e.contains(&code), "{e:?}");
}

#[test]
fn an_unreadable_decimal_bound_is_refused_not_ignored() {
    let bounded = |min: Option<&str>, max: Option<&str>| {
        let mut d = dec(2);
        if let Ty::Decimal {
            min: lo, max: hi, ..
        } = &mut d
        {
            *lo = min.map(String::from);
            *hi = max.map(String::from);
        }
        d
    };
    for bad in [bounded(Some("1e40"), None), bounded(None, Some("ten"))] {
        let e = bad.structure_errors();
        assert!(
            e.len() == 1 && e[0].1.contains("not an exact bound"),
            "{e:?}"
        );
    }
    assert!(
        bounded(Some("-1.50"), Some("99.99"))
            .structure_errors()
            .is_empty()
    );
}

#[test]
fn currency_of_an_amount_must_come_from_its_currency_field() {
    let cur = |c: &str| Annotations {
        currency_field: Some(c.into()),
        ..Default::default()
    };
    let s = schema(
        "s",
        vec![
            annotated("amount", dec(2), cur("currency")),
            Field::new("currency", en(&["EUR", "USD"]), true, false),
            Field::new("other", en(&["EUR", "USD"]), true, false),
        ],
    );
    let t = schema(
        "t",
        vec![
            annotated("total", dec(2), cur("cur")),
            Field::new("cur", en(&["EUR", "USD"]), true, false),
        ],
    );
    let good = format!(
        "{}mapping:\n  total: {{op: field, path: amount}}\n  cur: {{op: field, path: currency}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&good, &s, &t);
    ok(ir, &d);
    for cur_expr in ["{op: field, path: other}", "{op: lit, value: EUR}"] {
        let y = format!(
            "{}mapping:\n  total: {{op: field, path: amount}}\n  cur: {cur_expr}\n",
            head("preserve_selected")
        );
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{cur_expr}");
        assert!(
            errors(&d).contains(&"TYPE_CURRENCY_MISMATCH".to_string()),
            "{d:?}"
        );
    }
}

fn vec_of(item: Ty) -> Ty {
    Ty::Vector {
        item: Box::new(item),
        min_len: 0,
        max_len: Some(10),
        unique: false,
    }
}

fn rec(fields: Vec<Field>) -> Ty {
    Ty::Record {
        fields,
        closed: true,
    }
}

fn warnings(d: &[Diagnostic]) -> Vec<String> {
    d.iter()
        .filter(|x| x.severity == Severity::Warning)
        .map(|x| x.code.clone())
        .collect()
}

/// Units inside nested records and vectors: whole-record and whole-vector copies, `vmap`
/// bodies and vectors of scalars are compared field by field; nested data whose units cannot
/// be traced to a source field is reported as UNIT_UNCHECKED instead of passing silently.
#[test]
fn nested_units_are_checked_through_records_and_vectors() {
    let len = |u: &str| annotated("len", dec(3), unit(Some(u), Some("length")));
    let src = schema(
        "s",
        vec![
            Field::new("r", rec(vec![len("cm")]), true, false),
            Field::new("xs", vec_of(rec(vec![len("cm")])), true, false),
            annotated("ns", vec_of(dec(3)), unit(Some("cm"), Some("length"))),
        ],
    );
    let tgt = |name: &str, u: &str| {
        let f = match name {
            "r" => Field::new("r", rec(vec![len(u)]), true, false),
            "xs" => Field::new("xs", vec_of(rec(vec![len(u)])), true, false),
            _ => annotated("ns", vec_of(dec(3)), unit(Some(u), Some("length"))),
        };
        schema("t", vec![f])
    };
    let vmap_xs = "{op: vmap, value: {op: field, path: xs}, body: {op: record, fields: {len: {op: get, value: {op: item}, path: len}}}}";
    let cases = [
        ("r", "{op: field, path: r}".to_string()),
        ("xs", "{op: field, path: xs}".to_string()),
        ("xs", vmap_xs.to_string()),
        (
            "ns",
            "{op: vmap, value: {op: field, path: ns}, body: {op: item}}".to_string(),
        ),
        (
            "r",
            "{op: record, fields: {len: {op: get, value: {op: field, path: r}, path: len}}}"
                .to_string(),
        ),
        (
            "xs",
            "{op: vmap, value: {op: field, path: xs}, body: {op: item}}".to_string(),
        ),
    ];
    for (out, e) in &cases {
        let y = format!("{}mapping:\n  {out}: {e}\n", head("preserve_selected"));
        let (ir, d) = build(&y, &src, &tgt(out, "m"));
        assert!(ir.is_none(), "{e}");
        assert!(
            errors(&d).contains(&"TYPE_UNIT_MISMATCH".to_string()),
            "{e}: {d:?}"
        );
        let (ir, d) = build(&y, &src, &tgt(out, "cm"));
        ok(ir, &d);
        assert!(
            !warnings(&d).contains(&"UNIT_UNCHECKED".to_string()),
            "{e}: {d:?}"
        );
    }
    // A dimension mismatch inside a copied record is reported as well.
    let y = format!(
        "{}mapping:\n  r: {{op: field, path: r}}\n",
        head("preserve_selected")
    );
    let t = schema(
        "t",
        vec![Field::new(
            "r",
            rec(vec![annotated(
                "len",
                dec(3),
                unit(Some("cm"), Some("mass")),
            )]),
            true,
            false,
        )],
    );
    let (ir, d) = build(&y, &src, &t);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_DIMENSION_MISMATCH".to_string()),
        "{d:?}"
    );
    // Not determinable (the filtered vector is computed, not a source field): a warning.
    let y = format!(
        "{}mapping:\n  xs: {{op: filter, value: {vmap_xs}, pred: {{op: lit, value: true}}, loss: drops none}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &src, &tgt("xs", "m"));
    ok(ir, &d);
    assert!(
        warnings(&d).contains(&"UNIT_UNCHECKED".to_string()),
        "{d:?}"
    );
}

#[test]
fn nested_amounts_take_their_currency_from_their_own_currency_field() {
    let cur = |c: &str| Annotations {
        currency_field: Some(c.into()),
        ..Default::default()
    };
    let line = rec(vec![
        annotated("amount", dec(2), cur("currency")),
        Field::new("currency", en(&["EUR", "USD"]), true, false),
        Field::new("other", en(&["EUR", "USD"]), true, false),
    ]);
    let s = schema("s", vec![Field::new("lines", vec_of(line), true, false)]);
    let t = schema(
        "t",
        vec![Field::new(
            "lines",
            vec_of(rec(vec![
                annotated("total", dec(2), cur("cur")),
                Field::new("cur", en(&["EUR", "USD"]), true, false),
            ])),
            true,
            false,
        )],
    );
    let y = |c: &str| {
        format!(
            "{}mapping:\n  lines: {{op: vmap, value: {{op: field, path: lines}}, body: {{op: record, fields: {{total: {{op: get, value: {{op: item}}, path: amount}}, cur: {{op: get, value: {{op: item}}, path: {c}}}}}}}}}\n",
            head("preserve_selected")
        )
    };
    let (ir, d) = build(&y("currency"), &s, &t);
    ok(ir, &d);
    let (ir, d) = build(&y("other"), &s, &t);
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_CURRENCY_MISMATCH".to_string()),
        "{d:?}"
    );
    // Copying whole lines keeps each field's value, so the target amount must name the same
    // currency field as the source amount.
    let copy = |c: &str| {
        schema(
            "t",
            vec![Field::new(
                "lines",
                vec_of(rec(vec![
                    annotated("amount", dec(2), cur(c)),
                    Field::new("currency", en(&["EUR", "USD"]), true, false),
                    Field::new("other", en(&["EUR", "USD"]), true, false),
                ])),
                true,
                false,
            )],
        )
    };
    let y = format!(
        "{}mapping:\n  lines: {{op: field, path: lines}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &copy("currency"));
    ok(ir, &d);
    let (ir, d) = build(&y, &s, &copy("other"));
    assert!(ir.is_none());
    assert!(
        errors(&d).contains(&"TYPE_CURRENCY_MISMATCH".to_string()),
        "{d:?}"
    );
}

// --- lens complement binding --------------------------------------------------------------

fn lens_ir() -> TransformIr {
    let s = schema(
        "s",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new(
                "status",
                en(&["pending", "reserved", "shipped"]),
                true,
                false,
            ),
            Field::new("warehouse", Ty::string(), true, false),
        ],
    );
    let t = schema(
        "t",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("active", Ty::Bool, true, false),
        ],
    );
    let y = format!(
        "{}complement: {{fields: [status, warehouse], key: id, ttlSeconds: 60}}\nlossPolicy: {{complement: enabled}}\nmapping:\n  id: {{op: field, path: id}}\n  active: {{op: ne, a: {{op: field, path: status}}, b: {{op: lit, value: shipped}}}}\ninverse:\n  id: {{op: field, path: id}}\n  warehouse: {{op: complement, path: warehouse}}\n  status:\n    op: if\n    cond: {{op: field, path: active}}\n    then:\n      op: if\n      cond: {{op: eq, a: {{op: complement, path: status}}, b: {{op: lit, value: shipped}}}}\n      then: {{op: lit, value: pending}}\n      else: {{op: complement, path: status}}\n    else: {{op: lit, value: shipped}}\n",
        head("lens")
    );
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d)
}

#[test]
fn lens_put_never_accepts_an_unbound_complement() {
    let ir = lens_ir();
    // Raw complements from another entity or a fabricated value are refused.
    let e = backward_json(
        &ir,
        &json!({"id": "A1", "active": true}),
        Some(&json!({"status": "reserved", "warehouse": "OTHER"})),
    )
    .unwrap_err();
    assert_eq!(e.code, "E_COMPLEMENT_UNBOUND");

    // JSON envelope API used by the WASM runtime: get returns view + bound snapshot.
    let src = json!({"id": "A1", "status": "reserved", "warehouse": "W9"});
    let got = lens_get_json(
        &ir,
        &json!({"source": src, "version": 3, "createdAt": 1000}),
    )
    .unwrap();
    assert_eq!(got["view"], json!({"id": "A1", "active": true}));
    let snap = got["snapshot"].clone();
    let put =
        |view: serde_json::Value, snap: serde_json::Value, ev: serde_json::Value, now: i64| {
            lens_put_json(
                &ir,
                &json!({"view": view, "snapshot": snap, "expectedVersion": ev, "now": now}),
            )
        };
    assert_eq!(
        put(got["view"].clone(), snap.clone(), json!(3), 1010).unwrap(),
        src
    );
    let code =
        |r: Result<serde_json::Value, contractlens_core::interp::RtError>| r.unwrap_err().code;
    assert_eq!(
        code(put(got["view"].clone(), json!(null), json!(null), 1010)),
        "E_COMPLEMENT_MISSING"
    );
    assert!(snap.is_string(), "snapshot is an opaque token");
    let mut tampered: serde_json::Value = serde_json::from_str(snap.as_str().unwrap()).unwrap();
    tampered["values"]["warehouse"] = json!("OTHER");
    assert_eq!(
        code(put(got["view"].clone(), tampered, json!(null), 1010)),
        "E_COMPLEMENT_TAMPERED"
    );
    assert_eq!(
        code(put(got["view"].clone(), snap.clone(), json!(4), 1010)),
        "E_COMPLEMENT_STALE"
    );
    assert_eq!(
        code(put(
            json!({"id": "B2", "active": true}),
            snap.clone(),
            json!(null),
            1010
        )),
        "E_COMPLEMENT_STALE"
    );
    assert_eq!(
        code(put(got["view"].clone(), snap.clone(), json!(null), 2000)),
        "E_COMPLEMENT_EXPIRED"
    );
    // A declared TTL cannot be skipped by leaving out `now`.
    let no_now = lens_put_json(&ir, &json!({"view": got["view"], "snapshot": snap}));
    let e = no_now.unwrap_err();
    assert_eq!((e.code.as_str(), e.at.as_str()), ("E_INPUT", "/now"));
    // TTL arithmetic must not overflow on hostile timestamps.
    let ancient = lens_get_json(
        &ir,
        &json!({"source": src, "version": 3, "createdAt": i64::MIN}),
    )
    .unwrap();
    assert_eq!(
        code(put(
            got["view"].clone(),
            ancient["snapshot"].clone(),
            json!(null),
            i64::MAX
        )),
        "E_COMPLEMENT_EXPIRED"
    );
    assert_eq!(
        code(lens_put_json(
            &ir,
            &json!({"view": got["view"], "snapshot": {"bogus": 1}})
        )),
        "E_COMPLEMENT_INVALID"
    );
}
