//! Verification obligations end to end against a real Z3 (CL-T-08..10, CL-T-14, CL-T-18..22).
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::{Value, from_json_typed};
use contractlens_verify::{EmpiricalStatus, Solver, Status, Verifier, conformance};
use serde_json::json;

fn solver() -> Solver {
    Solver::from_env()
        .expect("a z3 solver is required for verifier tests (set CONTRACTLENS_SOLVER)")
}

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

fn build(yaml: &str, s: &SchemaIr, t: &SchemaIr) -> TransformIr {
    let (spec, _) = parse_mapping(yaml, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    });
    ir.unwrap_or_else(|| panic!("{d:#?}"))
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
                en(&["active", "reserved", "completed", "cancelled"]),
                true,
                false,
            ),
            Field::new("note", Ty::string(), false, false),
        ],
    )
}

const HEAD: &str = "apiVersion: contractlens.io/v1\nsource: {schema: erp, entity: Order}\ntarget: {schema: acc, entity: Order}\nmode: preserve_selected\n";
const STATUS_COLLIDES: &str = "{op: map_enum, value: {op: field, path: status}, cases: {pending: active, reserved: active, shipped: completed, cancelled: cancelled}}";
const STATUS_OK: &str = "{op: map_enum, value: {op: field, path: status}, cases: {pending: active, reserved: reserved, shipped: completed, cancelled: cancelled}}";

fn order_mapping(status: &str, extra_domain: &str) -> String {
    format!(
        "{HEAD}{extra_domain}preserve: [order_id, status]\nmapping:\n  order_id: {{op: field, path: order_id}}\n  currency: {{op: field, path: currency}}\n  total_cents: {{op: exact_minor_units, value: {{op: field, path: amount}}, scale: 2}}\n  status: {status}\n"
    )
}

#[test]
fn status_collision_is_a_validated_counterexample() {
    let s = solver();
    let ir = build(&order_mapping(STATUS_COLLIDES, ""), &erp(), &acc());
    let r = Verifier::new(Some(&s)).verify(&ir);
    let c = r.result("collision:status").unwrap();
    assert_eq!(c.status, Status::Counterexample, "{c:#?}");
    let w = c.witness.as_ref().unwrap();
    assert!(w.validated);
    let st: Vec<&str> = w
        .inputs
        .iter()
        .map(|i| i["status"].as_str().unwrap())
        .collect();
    let mut st = st.clone();
    st.sort();
    assert_eq!(st, vec!["pending", "reserved"], "{w:#?}");
    // Identifier preservation is proved.
    assert_eq!(
        r.result("collision:order_id").unwrap().status,
        Status::Proved
    );
    assert_eq!(r.verdict, "rejected");
}

#[test]
fn decimal_minor_units_need_a_domain_rule() {
    let s = solver();
    // Without a domain rule 1.005 cannot be expressed in cents: totality fails at runtime.
    let ir = build(&order_mapping(STATUS_OK, ""), &erp(), &acc());
    let r = Verifier::new(Some(&s)).verify(&ir);
    let t = r.result("totality").unwrap();
    assert_eq!(t.status, Status::Counterexample, "{t:#?}");
    assert_eq!(
        t.witness.as_ref().unwrap().observed["error"]["code"],
        "E_INEXACT"
    );
    // Negative amounts violate the target minimum 0.
    let v = r.result("target_validity").unwrap();
    assert_eq!(v.status, Status::Counterexample, "{v:#?}");
    assert_eq!(r.result("collision:status").unwrap().status, Status::Proved);

    // With an approved domain rule (max 2 fraction digits, non-negative) everything is proved.
    let ir = build(
        &order_mapping(
            STATUS_OK,
            "domain:\n  amount: {maxFractionDigits: 2, min: '0'}\n",
        ),
        &erp(),
        &acc(),
    );
    let r = Verifier::new(Some(&s)).verify(&ir);
    for x in &r.results {
        assert_eq!(x.status, Status::Proved, "{x:#?}");
    }
    assert_eq!(r.verdict, "verified");
    assert!(!r.assumptions.is_empty());
}

#[test]
fn null_and_missing_collapse_is_detected() {
    let s = solver();
    let y = format!(
        "{HEAD}preserve: [note]\nmapping:\n  order_id: {{op: field, path: order_id}}\n  currency: {{op: field, path: currency}}\n  total_cents: {{op: lit, value: 0}}\n  status: {{op: lit, value: active}}\n  note: {{op: coalesce, value: {{op: field, path: note}}, on_null: {{op: lit, value: ''}}, on_missing: {{op: lit, value: ''}}}}\n"
    );
    let ir = build(&y, &erp(), &acc());
    let r = Verifier::new(Some(&s)).verify(&ir);
    let c = r.result("collision:note").unwrap();
    assert_eq!(c.status, Status::Counterexample, "{c:#?}");
    let notes: Vec<String> = c
        .witness
        .as_ref()
        .unwrap()
        .inputs
        .iter()
        .map(|i| format!("{:?}", i.get("note")))
        .collect();
    assert_ne!(notes[0], notes[1]);
}

fn bij() -> (SchemaIr, SchemaIr) {
    (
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
                Field::new("price", dec(12, 2), true, false),
            ],
        ),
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
                        min: Some(0),
                        max: Some(1_000_000_000),
                    },
                    true,
                    false,
                ),
                Field::new(
                    "price_minor",
                    Ty::Int {
                        min: Some(-999_999_999_999),
                        max: Some(999_999_999_999),
                    },
                    true,
                    false,
                ),
            ],
        ),
    )
}

const BIJ: &str = "apiVersion: contractlens.io/v1\nsource: bsrc#Order\ntarget: btgt#Order\nmode: bijective\nmapping:\n  key: {op: field, path: id}\n  status: {op: map_enum, value: {op: field, path: state}, cases: {new: NEW, done: DONE}}\n  weight_mg: {op: exact_minor_units, value: {op: field, path: weight_g}, scale: 3}\n  price_minor: {op: exact_minor_units, value: {op: field, path: price}, scale: 2}\n";

#[test]
fn bijective_round_trips_are_proved() {
    let s = solver();
    let (a, b) = bij();
    let ir = build(BIJ, &a, &b);
    let r = Verifier::new(Some(&s)).verify(&ir);
    for id in [
        "roundtrip_left",
        "roundtrip_right",
        "totality",
        "target_validity",
        "collision:id",
        "collision:state",
        "collision:weight_g",
        "collision:price",
    ] {
        assert_eq!(
            r.result(id).unwrap().status,
            Status::Proved,
            "{id}: {:#?}",
            r.result(id)
        );
    }
    // Weight targets that are not multiples of 1000 have no preimage: right round trip
    // restricts to y with a legal inverse image, so it still holds.
    // A wrong user-supplied inverse is caught.
    let bad = format!(
        "{BIJ}inverse:\n  id: {{op: field, path: key}}\n  state: {{op: map_enum, value: {{op: field, path: status}}, cases: {{NEW: new, DONE: new}}}}\n  weight_g: {{op: cast_exact, value: {{op: from_minor_units, value: {{op: field, path: weight_mg}}, scale: 3}}, to: {{kind: int}}}}\n  price: {{op: from_minor_units, value: {{op: field, path: price_minor}}, scale: 2}}\n"
    );
    let ir = build(&bad, &a, &b);
    let r = Verifier::new(Some(&s)).verify(&ir);
    let l = r.result("roundtrip_left").unwrap();
    assert_eq!(l.status, Status::Counterexample, "{l:#?}");
    assert_eq!(l.witness.as_ref().unwrap().inputs[0]["state"], "done");
}

#[test]
fn lens_laws() {
    let s = solver();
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
    let ir = build(y, &src, &tgt);
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(
        r.result("lens_get_put").unwrap().status,
        Status::Proved,
        "{:#?}",
        r.result("lens_get_put")
    );
    assert_eq!(
        r.result("lens_put_get").unwrap().status,
        Status::Proved,
        "{:#?}",
        r.result("lens_put_get")
    );
    // Breaking PutGet: put ignores the view's `active` flag.
    let broken = y.replace(
        "    cond: {op: field, path: active}\n",
        "    cond: {op: lit, value: true}\n",
    );
    let ir = build(&broken, &src, &tgt);
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(
        r.result("lens_put_get").unwrap().status,
        Status::Counterexample,
        "{:#?}",
        r.result("lens_put_get")
    );
}

#[test]
fn unsupported_operations_are_unknown_with_empirical_results() {
    let s = solver();
    let y = format!(
        "{HEAD}domain:\n  amount: {{maxFractionDigits: 2, min: '0'}}\npreserve: [order_id]\nmapping:\n  order_id: {{op: concat, parts: [{{op: lit, value: 'X-'}}, {{op: field, path: order_id}}]}}\n  currency: {{op: field, path: currency}}\n  total_cents: {{op: exact_minor_units, value: {{op: field, path: amount}}, scale: 2}}\n  status: {STATUS_OK}\n"
    );
    let ir = build(&y, &erp(), &acc());
    let r = Verifier::new(Some(&s)).verify(&ir);
    let c = r.result("collision:order_id").unwrap();
    assert_eq!(c.status, Status::Unknown, "{c:#?}");
    assert!(c.reason.as_ref().unwrap().contains("concat"));
    assert_eq!(
        c.empirical.as_ref().unwrap().status,
        EmpiricalStatus::TestedPass
    );
    assert_eq!(r.verdict, "inconclusive");
}

#[test]
fn empty_domain_is_reported() {
    let s = solver();
    let ir = build(
        &order_mapping(STATUS_OK, "domain:\n  amount: {min: '10', max: '5'}\n"),
        &erp(),
        &acc(),
    );
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(
        r.result("domain_sat").unwrap().status,
        Status::InvalidDomain
    );
    assert_eq!(r.result("totality").unwrap().status, Status::NotApplicable);
    assert_eq!(r.verdict, "rejected");
}

#[test]
fn multi_hop_composition() {
    let s = solver();
    let a = schema(
        "a",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("amount", dec(15, 3), true, false),
            Field::new("st", en(&["x", "y", "z"]), true, false),
        ],
    );
    let b = schema(
        "b",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("cents", Ty::int(), true, false),
            Field::new("st", en(&["X", "Y", "Z"]), true, false),
        ],
    );
    let c = schema(
        "c",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("amount", dec(15, 2), true, false),
            Field::new("st", en(&["P", "Q"]), true, false),
        ],
    );
    let ab = build(
        "apiVersion: contractlens.io/v1\nsource: a#Order\ntarget: b#Order\nmode: preserve_selected\ndomain:\n  amount: {maxFractionDigits: 2}\npreserve: [id, amount, st]\nmapping:\n  id: {op: field, path: id}\n  cents: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}\n  st: {op: map_enum, value: {op: field, path: st}, cases: {x: X, y: Y, z: Z}}\n",
        &a,
        &b,
    );
    let bc = build(
        "apiVersion: contractlens.io/v1\nsource: b#Order\ntarget: c#Order\nmode: explicit_loss\nlossPolicy: {allow: [st]}\nmapping:\n  id: {op: field, path: id}\n  amount: {op: from_minor_units, value: {op: field, path: cents}, scale: 2}\n  st: {op: map_enum, value: {op: field, path: st}, cases: {X: P, Y: Q, Z: Q}}\n",
        &b,
        &c,
    );
    let r = Verifier::new(Some(&s)).verify_chain(&[ab.clone(), bc.clone()]);
    assert_eq!(r.ir_digests.len(), 2);
    assert_eq!(
        r.result("totality").unwrap().status,
        Status::Proved,
        "{:#?}",
        r.result("totality")
    );
    assert_eq!(r.result("collision:id").unwrap().status, Status::Proved);
    assert_eq!(r.result("collision:amount").unwrap().status, Status::Proved);
    // Each hop preserves `st` locally, but the composition loses y vs z.
    assert_eq!(
        Verifier::new(Some(&s))
            .verify(&ab)
            .result("collision:st")
            .unwrap()
            .status,
        Status::Proved
    );
    assert_eq!(
        r.result("collision:st").unwrap().status,
        Status::Counterexample,
        "{:#?}",
        r.result("collision:st")
    );
}

/// CL-T-18: exhaustive conformance of the encoder with the interpreter on a finite domain.
#[test]
fn encoder_conforms_to_interpreter_exhaustively() {
    let s = solver();
    let src = schema(
        "e",
        vec![
            Field::new(
                "a",
                Ty::Decimal {
                    precision: 3,
                    scale: 1,
                    min: Some("-0.3".into()),
                    max: Some("0.3".into()),
                    max_fraction_digits: None,
                },
                true,
                false,
            ),
            Field::new(
                "b",
                Ty::Int {
                    min: Some(-2),
                    max: Some(2),
                },
                false,
                true,
            ),
            Field::new("s", en(&["p", "q"]), true, false),
        ],
    );
    let tgt = schema(
        "f",
        vec![
            Field::new(
                "r",
                Ty::Int {
                    min: Some(-1),
                    max: Some(1),
                },
                true,
                false,
            ),
            Field::new("h", dec(5, 1), true, false),
            Field::new(
                "e",
                Ty::Int {
                    min: None,
                    max: None,
                },
                true,
                false,
            ),
            Field::new("c", Ty::Bool, true, false),
            Field::new("m", en(&["P", "Q", "Z"]), true, false),
            Field::new(
                "k",
                Ty::Int {
                    min: None,
                    max: None,
                },
                false,
                true,
            ),
        ],
    );
    let modes = [
        "half_even",
        "half_up",
        "half_down",
        "up",
        "down",
        "floor",
        "ceiling",
    ];
    for m in modes {
        let y = format!(
            "apiVersion: contractlens.io/v1\nsource: e#Order\ntarget: f#Order\nmode: explicit_loss\nlossPolicy: {{allow: [a, b, s]}}\nmapping:\n  r: {{op: cast_exact, value: {{op: rescale, value: {{op: field, path: a}}, scale: 0, rounding: {m}}}, to: {{kind: int}}}}\n  h: {{op: scale_ratio, value: {{op: field, path: a}}, numer: 1, denom: 3, scale: 1, rounding: {m}}}\n  e: {{op: exact_minor_units, value: {{op: field, path: a}}, scale: 0}}\n  c: {{op: and, args: [{{op: is_present, value: {{op: field, path: b}}}}, {{op: lt, a: {{op: field, path: b}}, b: {{op: field, path: a}}}}]}}\n  m: {{op: if, cond: {{op: is_null, value: {{op: field, path: b}}}}, then: {{op: lit, value: Z}}, else: {{op: map_enum, value: {{op: field, path: s}}, cases: {{p: P, q: Q}}}}}}\n  k: {{op: coalesce, value: {{op: neg, value: {{op: field, path: b}}}}, on_missing: {{op: lit, value: 7}}}}\n"
        );
        let ir = build(&y, &src, &tgt);
        let mut n = 0;
        for a in -3..=3 {
            for b in [
                json!({"$missing": true}),
                json!(null),
                json!(-2),
                json!(0),
                json!(2),
            ] {
                for st in ["p", "q"] {
                    let mut x = json!({"a": format!("{}", a as f64 / 10.0), "s": st});
                    if b != json!({"$missing": true}) {
                        x["b"] = b.clone();
                    }
                    let v: Value = from_json_typed(&x, &ir.source, "").unwrap();
                    assert_eq!(
                        conformance::agrees(std::slice::from_ref(&ir), &v, &s),
                        Ok(true),
                        "mode {m}, input {x}"
                    );
                    n += 1;
                }
            }
        }
        assert_eq!(n, 70);
    }
}

#[test]
fn repairs_are_explicit_and_never_applied() {
    let s = solver();
    let ir = build(&order_mapping(STATUS_COLLIDES, ""), &erp(), &acc());
    let r = Verifier::new(Some(&s)).verify(&ir);
    let reps = contractlens_verify::repair::suggest(&r);
    let eq = reps
        .iter()
        .find(|x| x.obligation == "collision:status" && x.kind == "approve_equivalence")
        .expect("equivalence suggestion");
    assert!(eq.weakens_contract && eq.requires_review && eq.requires_rerun);
    assert!(eq.patch.contains("equiv: [["), "{}", eq.patch);
    assert!(
        reps.iter()
            .any(|x| x.kind == "carry_distinction" && !x.weakens_contract)
    );
    // The report itself is untouched: suggestions never change a verdict.
    assert_eq!(r.verdict, "rejected");
    let ok = Verifier::new(Some(&s)).verify(&build(
        &order_mapping(
            STATUS_OK,
            "domain:\n  amount: {maxFractionDigits: 2, min: '0'}\n",
        ),
        &erp(),
        &acc(),
    ));
    assert!(contractlens_verify::repair::suggest(&ok).is_empty());
}
