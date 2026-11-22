//! Type checker + interpreter semantics (CL-T-07, CL-T-11, CL-T-12, CL-T-13, CL-T-15, CL-T-16, CL-T-17).
use contractlens_core::diag::Severity;
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::{backward_json, forward_json, lens_get, lens_put};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use serde_json::json;

fn schema(name: &str, fields: Vec<Field>) -> SchemaIr {
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities.insert(
        "Order".into(),
        Ty::Record {
            fields,
            closed: true,
        },
    );
    s
}

fn en(vs: &[&str]) -> Ty {
    Ty::Enum {
        values: vs.iter().map(|s| s.to_string()).collect(),
    }
}

fn dec(p: u32, s: u32) -> Ty {
    Ty::Decimal {
        precision: p,
        scale: s,
        min: None,
        max: None,
        max_fraction_digits: None,
    }
}

fn erp() -> SchemaIr {
    schema(
        "erp",
        vec![
            Field::new("order_id", Ty::string(), true, false),
            Field::new("currency", en(&["EUR", "USD"]), true, false),
            Field::new("amount", dec(15, 3), true, false),
            Field::new(
                "status",
                en(&["pending", "reserved", "shipped", "cancelled"]),
                true,
                false,
            ),
            Field::new("note", Ty::string(), false, true),
        ],
    )
}

fn acc() -> SchemaIr {
    schema(
        "acc",
        vec![
            Field::new("order_id", Ty::string(), true, false),
            Field::new("currency", en(&["EUR", "USD"]), true, false),
            Field::new(
                "total_cents",
                Ty::Int {
                    min: Some(0),
                    max: None,
                },
                true,
                false,
            ),
            Field::new(
                "status",
                en(&["active", "completed", "cancelled"]),
                true,
                false,
            ),
            Field::new("note", Ty::string(), false, false),
        ],
    )
}

fn build(
    yaml: &str,
    s: &SchemaIr,
    t: &SchemaIr,
) -> (
    Option<contractlens_core::ir::TransformIr>,
    Vec<contractlens_core::diag::Diagnostic>,
) {
    let (spec, _) = parse_mapping(yaml, &Limits::for_mappings()).expect("parse");
    compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    })
}

const HEAD: &str = "apiVersion: contractlens.io/v1\nsource: {schema: erp, entity: Order}\ntarget: {schema: acc, entity: Order}\n";

#[test]
fn status_collision_mapping_compiles_and_runs() {
    let y = format!(
        "{HEAD}mode: preserve_selected\npreserve: [order_id, status]\nmapping:\n  order_id: {{op: field, path: order_id}}\n  currency: {{op: field, path: currency}}\n  total_cents: {{op: exact_minor_units, value: {{op: field, path: amount}}, scale: 2}}\n  status: {{op: map_enum, value: {{op: field, path: status}}, cases: {{pending: active, reserved: active, shipped: completed, cancelled: cancelled}}}}\n"
    );
    let (ir, d) = build(&y, &erp(), &acc());
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    let a = forward_json(
        &ir,
        &json!({"order_id": "007", "currency": "EUR", "amount": 12.34, "status": "pending"}),
    )
    .unwrap();
    let b = forward_json(
        &ir,
        &json!({"order_id": "007", "currency": "EUR", "amount": "12.340", "status": "reserved"}),
    )
    .unwrap();
    assert_eq!(a, b, "pending and reserved collide");
    assert_eq!(a["total_cents"].to_string(), "1234");
    assert_eq!(a["order_id"], "007");
    // Inexact minor units are a typed error, never silent rounding.
    let e = forward_json(
        &ir,
        &json!({"order_id": "1", "currency": "EUR", "amount": 1.005, "status": "pending"}),
    )
    .unwrap_err();
    assert_eq!(e.code, "E_INEXACT");
    assert_eq!(e.at, "/mapping/total_cents");
    // Domain guard: unknown enum value and closed-record extra field are rejected.
    assert_eq!(
        forward_json(
            &ir,
            &json!({"order_id": "1", "currency": "GBP", "amount": 1, "status": "pending"})
        )
        .unwrap_err()
        .code,
        "E_DOMAIN"
    );
    assert_eq!(
        forward_json(
            &ir,
            &json!({"order_id": "1", "currency": "EUR", "amount": 1, "status": "pending", "x": 1})
        )
        .unwrap_err()
        .code,
        "E_DOMAIN"
    );
    // Determinism: same spec -> same IR digest.
    let (ir2, _) = build(&y, &erp(), &acc());
    assert_eq!(ir.digest(), ir2.unwrap().digest());
}

#[test]
fn typechecker_rejects_unsafe_mappings() {
    let base = format!(
        "{HEAD}mode: preserve_selected\nmapping:\n  order_id: {{op: field, path: order_id}}\n  currency: {{op: field, path: currency}}\n"
    );
    let ok_status = "  status: {op: lit, value: active}\n";
    let ok_total =
        "  total_cents: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}\n";
    let cases = [
        // non-exhaustive enum
        (
            format!(
                "{base}{ok_total}  status: {{op: map_enum, value: {{op: field, path: status}}, cases: {{pending: active}}}}\n"
            ),
            "TYPE_NON_EXHAUSTIVE",
        ),
        // required output missing
        (format!("{base}{ok_status}"), "TYPE_REQUIRED_UNASSIGNED"),
        // implicit decimal -> int narrowing
        (
            format!("{base}{ok_status}  total_cents: {{op: field, path: amount}}\n"),
            "TYPE_INCOMPATIBLE",
        ),
        // invented target field
        (
            format!("{base}{ok_status}{ok_total}  extra: {{op: field, path: status}}\n"),
            "TYPE_UNKNOWN_TARGET_FIELD",
        ),
        // hallucinated source path
        (
            format!(
                "{base}{ok_total}  status: {{op: map_enum, value: {{op: field, path: state}}, default: active, cases: {{}}}}\n"
            ),
            "TYPE_UNKNOWN_FIELD",
        ),
        // enum value the target does not accept
        (
            format!("{base}{ok_total}  status: {{op: lit, value: archived}}\n"),
            "TYPE_INCOMPATIBLE",
        ),
    ];
    for (y, code) in cases {
        let (ir, d) = build(&y, &erp(), &acc());
        assert!(ir.is_none(), "expected failure {code}");
        assert!(
            d.iter()
                .any(|x| x.code == code && x.severity == Severity::Error),
            "expected {code}, got {d:?}"
        );
    }
}

#[test]
fn null_missing_and_empty_are_distinct() {
    let y = format!(
        "{HEAD}mode: preserve_selected\npreserve: [note]\nmapping:\n  order_id: {{op: field, path: order_id}}\n  currency: {{op: field, path: currency}}\n  total_cents: {{op: lit, value: 0}}\n  status: {{op: lit, value: active}}\n  note: {{op: coalesce, value: {{op: field, path: note}}, on_missing: {{op: lit, value: ''}}, on_null: {{op: lit, value: ''}}}}\n"
    );
    let (ir, d) = build(&y, &erp(), &acc());
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    let base = json!({"order_id": "1", "currency": "EUR", "amount": 0, "status": "pending"});
    let mut with_null = base.clone();
    with_null["note"] = json!(null);
    let mut with_empty = base.clone();
    with_empty["note"] = json!("");
    let a = forward_json(&ir, &base).unwrap();
    let b = forward_json(&ir, &with_null).unwrap();
    let c = forward_json(&ir, &with_empty).unwrap();
    assert_eq!(a, b);
    assert_eq!(b, c);
    assert_eq!(a["note"], "");
}

fn bij_src() -> SchemaIr {
    schema(
        "bsrc",
        vec![
            Field::new(
                "id",
                Ty::Identifier {
                    namespace: "erp".into(),
                    max_len: Some(10),
                    pattern: None,
                },
                true,
                false,
            ),
            Field::new("state", en(&["new", "done"]), true, false),
            Field::new(
                "weight_g",
                Ty::Int {
                    min: Some(0),
                    max: Some(1_000_000),
                },
                true,
                false,
            ),
            Field::new("price", dec(10, 2), true, false),
        ],
    )
}

fn bij_tgt() -> SchemaIr {
    schema(
        "btgt",
        vec![
            Field::new(
                "key",
                Ty::Identifier {
                    namespace: "erp".into(),
                    max_len: Some(10),
                    pattern: None,
                },
                true,
                false,
            ),
            Field::new("status", en(&["NEW", "DONE"]), true, false),
            Field::new(
                "weight_mg",
                Ty::Int {
                    min: None,
                    max: None,
                },
                true,
                false,
            ),
            Field::new("price_minor", Ty::int(), true, false),
        ],
    )
}

const BIJ: &str = "apiVersion: contractlens.io/v1\nsource: bsrc#Order\ntarget: btgt#Order\nmode: bijective\nmapping:\n  key: {op: field, path: id}\n  status: {op: map_enum, value: {op: field, path: state}, cases: {new: NEW, done: DONE}}\n  weight_mg: {op: exact_minor_units, value: {op: field, path: weight_g}, scale: 3}\n  price_minor: {op: exact_minor_units, value: {op: field, path: price}, scale: 2}\n";

#[test]
fn inverse_synthesis_round_trips() {
    let (ir, d) = build(BIJ, &bij_src(), &bij_tgt());
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    assert_eq!(ir.inverse_origin.as_deref(), Some("synthesized"));
    let x = json!({"id": "0042", "state": "done", "weight_g": 1500, "price": "19.99"});
    let y = forward_json(&ir, &x).unwrap();
    assert_eq!(y["weight_mg"].to_string(), "1500000");
    let back = backward_json(&ir, &y, None).unwrap();
    assert_eq!(
        contractlens_core::value::canonical_json(&back),
        contractlens_core::value::canonical_json(
            &json!({"id": "0042", "state": "done", "weight_g": 1500, "price": 19.99})
        )
    );
}

#[test]
fn non_injective_enum_has_no_synthesized_inverse() {
    let y = BIJ.replace(
        "cases: {new: NEW, done: DONE}",
        "cases: {new: DONE, done: DONE}",
    );
    let (ir, d) = build(&y, &bij_src(), &bij_tgt());
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    assert!(ir.inverse.is_none());
    assert_eq!(ir.inverse_unavailable, vec!["state".to_string()]);
}

#[test]
fn lens_complement_put_get_and_stale_snapshot() {
    let src = schema(
        "lsrc",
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
    let tgt = schema(
        "ltgt",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("active", Ty::Bool, true, false),
        ],
    );
    let y = "apiVersion: contractlens.io/v1\nsource: lsrc#Order\ntarget: ltgt#Order\nmode: lens\ncomplement: {fields: [status, warehouse], key: id}\nlossPolicy: {complement: enabled}\nmapping:\n  id: {op: field, path: id}\n  active: {op: ne, a: {op: field, path: status}, b: {op: lit, value: shipped}}\ninverse:\n  id: {op: field, path: id}\n  warehouse: {op: complement, path: warehouse}\n  status:\n    op: if\n    cond: {op: field, path: active}\n    then:\n      op: if\n      cond: {op: eq, a: {op: complement, path: status}, b: {op: lit, value: shipped}}\n      then: {op: lit, value: pending}\n      else: {op: complement, path: status}\n    else: {op: lit, value: shipped}\n";
    let (ir, d) = build(y, &src, &tgt);
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    let s = json!({"id": "A1", "status": "reserved", "warehouse": "W9"});
    let (view, snap) = lens_get(&ir, &s, 1, 1000).unwrap();
    assert_eq!(view, json!({"id": "A1", "active": true}));
    // GetPut
    assert_eq!(
        lens_put(&ir, Some(&snap), &view, Some(1), Some(1001)).unwrap(),
        s
    );
    // Missing / tampered / stale / wrong key snapshots fail closed.
    assert_eq!(
        lens_put(&ir, None, &view, None, None).unwrap_err().code,
        "E_COMPLEMENT_MISSING"
    );
    let mut bad = snap.clone();
    bad.values["warehouse"] = json!("W1");
    assert_eq!(
        lens_put(&ir, Some(&bad), &view, None, None)
            .unwrap_err()
            .code,
        "E_COMPLEMENT_TAMPERED"
    );
    assert_eq!(
        lens_put(&ir, Some(&snap), &view, Some(2), None)
            .unwrap_err()
            .code,
        "E_COMPLEMENT_STALE"
    );
    assert_eq!(
        lens_put(
            &ir,
            Some(&snap),
            &json!({"id": "B2", "active": true}),
            None,
            None
        )
        .unwrap_err()
        .code,
        "E_COMPLEMENT_STALE"
    );
}

#[test]
fn complement_is_denied_by_default_and_pii_needs_approval() {
    let mut src = schema(
        "p",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("email", Ty::string(), true, false),
        ],
    );
    if let Some(Ty::Record { fields, .. }) = src.entities.get_mut("Order") {
        fields[1].annotations.pii = true;
    }
    let tgt = schema("q", vec![Field::new("id", Ty::string(), true, false)]);
    let y = "apiVersion: contractlens.io/v1\nsource: p#Order\ntarget: q#Order\nmode: lens\ncomplement: {fields: [email]}\nmapping:\n  id: {op: field, path: id}\n";
    let (ir, d) = build(y, &src, &tgt);
    assert!(ir.is_none());
    assert!(d.iter().any(|x| x.code == "POLICY_COMPLEMENT_DISABLED"));
    assert!(d.iter().any(|x| x.code == "POLICY_COMPLEMENT_PII"));
}

#[test]
fn rounding_and_overflow_are_exact() {
    let src = schema(
        "r",
        vec![
            Field::new("amount", dec(18, 3), true, false),
            Field::new("n", Ty::int(), true, false),
        ],
    );
    let tgt = schema(
        "s",
        vec![
            Field::new("amount", dec(18, 2), true, false),
            Field::new("n", Ty::int(), true, false),
        ],
    );
    let y = "apiVersion: contractlens.io/v1\nsource: r#Order\ntarget: s#Order\nmode: explicit_loss\nlossPolicy: {allow: [amount]}\nmapping:\n  amount: {op: rescale, value: {op: field, path: amount}, scale: 2, rounding: half_even}\n  n: {op: add, a: {op: field, path: n}, b: {op: lit, value: 1}}\n";
    let (ir, d) = build(y, &src, &tgt);
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    let r = |a: serde_json::Value, n: i64| forward_json(&ir, &json!({"amount": a, "n": n}));
    assert_eq!(r(json!(1.005), 0).unwrap()["amount"].to_string(), "1.00");
    assert_eq!(r(json!(1.015), 0).unwrap()["amount"].to_string(), "1.02");
    assert_eq!(r(json!(-1.005), 0).unwrap()["amount"].to_string(), "-1.00");
    assert_eq!(r(json!(1), i64::MAX).unwrap_err().code, "E_OVERFLOW");
}
