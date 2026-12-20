//! Declared semantic invariants and preserved relations R(x, f(x)) (CL-FR-10, CL-FR-21, spec
//! §8.1): proved, refuted by a replayed witness, or UNKNOWN; never silently dropped.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::from_json_typed;
use contractlens_verify::repair::{ReviewerRole, suggest_with};
use contractlens_verify::{
    EmpiricalStatus, ObligationResult, Report, Solver, Status, Verifier, conformance, plan,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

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

fn req(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, true, false)
}

fn opt(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, false, true)
}

fn int(lo: i64, hi: i64) -> Ty {
    Ty::Int {
        min: Some(lo),
        max: Some(hi),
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

fn en(vs: &[&str]) -> Ty {
    Ty::Enum {
        values: vs.iter().map(|s| s.to_string()).collect(),
    }
}

fn vec_of(item: Ty, max: Option<u32>) -> Ty {
    Ty::Vector {
        item: Box::new(item),
        min_len: 0,
        max_len: max,
        unique: false,
    }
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

fn doc(src: &str, tgt: &str, rest: &str) -> String {
    format!(
        "apiVersion: contractlens.io/v1\nsource: {src}#Order\ntarget: {tgt}#Order\nmode: preserve_selected\n{rest}"
    )
}

fn get<'a>(r: &'a Report, id: &str) -> &'a ObligationResult {
    r.result(id)
        .unwrap_or_else(|| panic!("no obligation {id}: {r:#?}"))
}

fn src() -> SchemaIr {
    schema(
        "s",
        vec![
            req("billing", Ty::string()),
            req("shipping", Ty::string()),
            req("amount", dec(10, 2)),
            req("status", en(&["new", "held", "done"])),
            opt("note", Ty::string()),
            req("lines", vec_of(Ty::int(), Some(4))),
        ],
    )
}

fn tgt() -> SchemaIr {
    schema(
        "t",
        vec![
            req("bill_to", Ty::string()),
            req("ship_to", Ty::string()),
            req("cents", Ty::int()),
            req("state", en(&["open", "closed"])),
            opt("remark", Ty::string()),
            req("items", vec_of(Ty::int(), Some(4))),
        ],
    )
}

const CONTRACT: &str = "preserve:
  - {path: billing, to: bill_to}
  - {path: shipping, to: ship_to, relation: exact}
  - {path: amount, to: cents, relation: {minorUnits: 2}}
  - {path: status, to: state, relation: {enumMap: {new: open, held: open, done: closed}}, equiv: [[new, held]]}
  - {path: note, to: remark}
invariants:
  - name: same_line_count
    expr: {op: eq, a: {op: len, value: {op: field, path: out.items}}, b: {op: len, value: {op: field, path: src.lines}}}
    rationale: no line is dropped
";

fn mapping(bill: &str, ship: &str, cents: &str, remark: &str) -> String {
    doc(
        "s",
        "t",
        &format!(
            "{CONTRACT}mapping:
  bill_to: {{op: field, path: {bill}}}
  ship_to: {{op: field, path: {ship}}}
  cents: {cents}
  state: {{op: map_enum, value: {{op: field, path: status}}, cases: {{new: open, held: open, done: closed}}}}
  remark: {remark}
  items: {{op: field, path: lines}}
"
        ),
    )
}

const CENTS: &str = "{op: exact_minor_units, value: {op: field, path: amount}, scale: 2}";
const DOUBLED: &str = "{op: mul, a: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}, b: {op: lit, value: 2}}";
const NOTE: &str = "{op: field, path: note}";

const IDS: [&str; 6] = [
    "invariant:same_line_count",
    "relation:billing",
    "relation:shipping",
    "relation:amount",
    "relation:status",
    "relation:note",
];

#[test]
fn faithful_mapping_proves_every_declared_relation() {
    let s = solver();
    let ir = build(&mapping("billing", "shipping", CENTS, NOTE), &src(), &tgt());
    let planned = plan(std::slice::from_ref(&ir));
    let r = Verifier::new(Some(&s)).verify(&ir);
    for id in IDS {
        assert!(planned.iter().any(|p| p == id), "{id} not in {planned:?}");
        assert_eq!(get(&r, id).status, Status::Proved, "{:#?}", get(&r, id));
    }
    assert_eq!(r.verdict, "verified", "{r:#?}");
}

/// Injectivity alone accepts two swapped fields of the same type; the relation does not.
#[test]
fn swapped_fields_of_the_same_type_are_refuted() {
    let s = solver();
    let ir = build(&mapping("shipping", "billing", CENTS, NOTE), &src(), &tgt());
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(get(&r, "collision:billing").status, Status::Proved);
    assert_eq!(get(&r, "collision:shipping").status, Status::Proved);
    for id in ["relation:billing", "relation:shipping"] {
        let o = get(&r, id);
        assert_eq!(o.status, Status::Counterexample, "{o:#?}");
        let w = o.witness.as_ref().unwrap();
        assert!(w.validated);
        assert_ne!(w.inputs[0]["billing"], w.inputs[0]["shipping"], "{w:#?}");
        assert_eq!(w.observed["bill_to"], w.inputs[0]["shipping"], "{w:#?}");
    }
    assert_eq!(get(&r, "relation:amount").status, Status::Proved);
    assert_eq!(r.verdict, "rejected");
    // The fix is suggested first; relaxing the declaration needs the domain reviewer.
    let reps = suggest_with(&r, std::slice::from_ref(&ir));
    let of = |kind: &str| {
        reps.iter()
            .find(|x| x.obligation == "relation:billing" && x.kind == kind)
            .unwrap_or_else(|| panic!("{kind}: {reps:#?}"))
    };
    assert!(!of("fix_mapping").weakens_contract);
    assert!(of("review_invariant").weakens_contract);
    assert_eq!(
        of("review_invariant").reviewer_role,
        ReviewerRole::DomainReviewer
    );
}

/// `amount * 2` is injective and valid, but not the amount. The witness is minimized.
#[test]
fn doubled_amount_is_refuted_with_a_minimal_witness() {
    let s = solver();
    let ir = build(
        &mapping("billing", "shipping", DOUBLED, NOTE),
        &src(),
        &tgt(),
    );
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(get(&r, "collision:amount").status, Status::Proved);
    let o = get(&r, "relation:amount");
    assert_eq!(o.status, Status::Counterexample, "{o:#?}");
    let w = o.witness.as_ref().unwrap();
    assert!(w.validated);
    let cents = w.observed["cents"].as_i64().unwrap();
    assert_eq!(cents.abs(), 2, "smallest non-zero amount: {w:#?}");
    assert_eq!(w.inputs[0]["lines"], json!([]), "shortest list: {w:#?}");
}

/// Missing is not null: an output that turns a missing note into null breaks `exact`.
#[test]
fn exact_relation_distinguishes_missing_from_null() {
    let s = solver();
    let nulled =
        "{op: coalesce, value: {op: field, path: note}, on_missing: {op: lit, value: null}}";
    let ir = build(
        &mapping("billing", "shipping", CENTS, nulled),
        &src(),
        &tgt(),
    );
    let r = Verifier::new(Some(&s)).verify(&ir);
    let o = get(&r, "relation:note");
    assert_eq!(o.status, Status::Counterexample, "{o:#?}");
    let w = o.witness.as_ref().unwrap();
    assert!(w.validated);
    assert_eq!(w.observed["remark"], json!(null), "{w:#?}");
}

/// An invariant that fails to evaluate is violated, not vacuously true.
#[test]
fn evaluation_errors_and_absent_operands_are_violations() {
    let s = solver();
    let a = schema("a", vec![opt("x", Ty::int())]);
    let b = schema("b", vec![opt("y", Ty::int())]);
    let y = doc(
        "a",
        "b",
        "preserve: [x]
invariants:
  - {name: ordered, expr: {op: le, a: {op: field, path: src.x}, b: {op: field, path: out.y}}}
  - name: ordered_if_present
    expr: {op: if, cond: {op: is_present, value: {op: field, path: src.x}}, then: {op: le, a: {op: field, path: src.x}, b: {op: field, path: out.y}}, else: {op: lit, value: true}}
mapping:
  y: {op: field, path: x}
",
    );
    let r = Verifier::new(Some(&s)).verify(&build(&y, &a, &b));
    let o = get(&r, "invariant:ordered");
    assert_eq!(o.status, Status::Counterexample, "{o:#?}");
    assert!(o.witness.as_ref().unwrap().validated, "{o:#?}");
    let o = get(&r, "invariant:ordered_if_present");
    assert_eq!(o.status, Status::Proved, "{o:#?}");
}

/// An invariant outside the certified fragment is UNKNOWN; the samples are guided by the
/// mapping's constants, so a rare violation is still found (tested, not proved).
#[test]
fn unsupported_invariants_are_unknown_with_guided_samples() {
    let s = solver();
    let a = schema("a", vec![req("x", Ty::int()), req("k", Ty::string())]);
    let b = schema("b", vec![req("y", Ty::int()), req("k2", Ty::string())]);
    let run = |y_expr: &str| {
        let y = doc(
            "a",
            "b",
            &format!(
                "preserve: [k]
invariants:
  - name: text
    expr: {{op: eq, a: {{op: to_string, value: {{op: field, path: src.x}}}}, b: {{op: to_string, value: {{op: field, path: out.y}}}}}}
mapping:
  y: {y_expr}
  k2: {{op: field, path: k}}
"
            ),
        );
        Verifier::new(Some(&s)).verify(&build(&y, &a, &b))
    };
    let r = run("{op: field, path: x}");
    let o = get(&r, "invariant:text");
    assert_eq!(o.status, Status::Unknown, "{o:#?}");
    assert!(o.reason.as_ref().unwrap().contains("to_string"), "{o:#?}");
    assert_eq!(
        o.empirical.as_ref().unwrap().status,
        EmpiricalStatus::TestedPass
    );
    assert_eq!(r.verdict, "inconclusive");
    let r = run(
        "{op: if, cond: {op: eq, a: {op: field, path: x}, b: {op: lit, value: 7340033}}, then: {op: lit, value: 0}, else: {op: field, path: x}}",
    );
    let o = get(&r, "invariant:text");
    assert_eq!(o.status, Status::Unknown, "{o:#?}");
    let e = o.empirical.as_ref().unwrap();
    assert_eq!(e.status, EmpiricalStatus::TestedFail, "{e:#?}");
    assert_eq!(e.witness.as_ref().unwrap().inputs[0]["x"], json!(7340033));
    assert_eq!(r.verdict, "rejected");
}

/// An invariant over an opaque part (an IR from another producer) is UNKNOWN, and a list bound
/// of the proof profile keeps a proved invariant from `verified`.
#[test]
fn opaque_and_narrowed_invariants_are_not_verified() {
    let s = solver();
    let a = schema("a", vec![req("v", vec_of(Ty::int(), None))]);
    let b = schema("b", vec![req("w", vec_of(Ty::int(), None))]);
    let y = doc(
        "a",
        "b",
        "preserve: [v]
invariants:
  - {name: count, expr: {op: eq, a: {op: len, value: {op: field, path: src.v}}, b: {op: len, value: {op: field, path: out.w}}}}
mapping:
  w: {op: field, path: v}
",
    );
    let mut ir = build(&y, &a, &b);
    let r = Verifier::new(Some(&s)).verify(&ir);
    let o = get(&r, "invariant:count");
    assert_eq!(o.status, Status::Proved, "{o:#?}");
    assert!(!o.narrowed.is_empty(), "{o:#?}");
    assert_eq!(r.verdict, "inconclusive");

    let Ty::Record { fields, .. } = &mut ir.source else {
        panic!()
    };
    fields[0].ty = Ty::Opaque {
        reason: "oneOf".into(),
    };
    let r = Verifier::new(Some(&s)).verify(&ir);
    let o = get(&r, "invariant:count");
    assert_eq!(o.status, Status::Unknown, "{o:#?}");
    assert!(o.reason.as_ref().unwrap().contains("opaque"), "{o:#?}");
}

/// Every hop's invariants are checked over the inputs that reach the hop, and a hop whose
/// invariant cannot be encoded stays listed as UNKNOWN.
#[test]
fn composition_checks_the_invariants_of_every_hop() {
    let s = solver();
    let a = schema("a", vec![req("x", int(0, 9))]);
    let b = schema("b", vec![req("y", int(0, 100))]);
    let c = schema("c", vec![req("z", int(0, 1000))]);
    let first = build(
        &doc(
            "a",
            "b",
            "preserve: [{path: x, to: y}]\nmapping:\n  y: {op: field, path: x}\n",
        ),
        &a,
        &b,
    );
    // `small` holds only for the values the first hop can produce (0..9).
    let second = |factor: u32| {
        build(
            &doc(
                "b",
                "c",
                &format!(
                    "preserve: [{{path: y, to: z}}]
invariants:
  - {{name: small, expr: {{op: lt, a: {{op: field, path: src.y}}, b: {{op: lit, value: 10}}}}}}
  - {{name: text, expr: {{op: eq, a: {{op: to_string, value: {{op: field, path: src.y}}}}, b: {{op: to_string, value: {{op: field, path: out.z}}}}}}}}
mapping:
  z: {{op: mul, a: {{op: field, path: y}}, b: {{op: lit, value: {factor}}}}}
"
                ),
            ),
            &b,
            &c,
        )
    };
    let r = Verifier::new(Some(&s)).verify_chain(&[first.clone(), second(1)]);
    assert_eq!(get(&r, "relation:x").status, Status::Proved);
    assert_eq!(get(&r, "relation@stage1:y").status, Status::Proved);
    assert_eq!(get(&r, "invariant@stage1:small").status, Status::Proved);
    let t = get(&r, "invariant@stage1:text");
    assert_eq!(t.status, Status::Unknown, "{t:#?}");
    assert_eq!(r.verdict, "inconclusive");
    // Alone, the second hop accepts 10..100 too.
    let alone = Verifier::new(Some(&s)).verify(&second(1));
    assert_eq!(
        get(&alone, "invariant:small").status,
        Status::Counterexample
    );

    let r = Verifier::new(Some(&s)).verify_chain(&[first, second(2)]);
    let o = get(&r, "relation@stage1:y");
    assert_eq!(o.status, Status::Counterexample, "{o:#?}");
    let w = o.witness.as_ref().unwrap();
    assert!(w.explanation.contains("stage 1"), "{w:#?}");
    assert_eq!(w.inputs[0], json!({"x": 1}), "minimal input of the chain");
    assert_eq!(get(&r, "relation:x").status, Status::Proved);
}

/// Opaque parts of a target are skipped by the runtime guard: nothing claims their validity,
/// while the other obligations stay decidable.
#[test]
fn opaque_target_parts_keep_target_validity_unknown() {
    let s = solver();
    let a = schema("a", vec![req("x", Ty::int())]);
    let b = schema(
        "b",
        vec![
            req("y", Ty::int()),
            Field::new(
                "meta",
                Ty::Opaque {
                    reason: "oneOf".into(),
                },
                false,
                false,
            ),
        ],
    );
    let y = doc(
        "a",
        "b",
        "preserve: [{path: x, to: y}]\nmapping:\n  y: {op: field, path: x}\n",
    );
    let r = Verifier::new(Some(&s)).verify(&build(&y, &a, &b));
    let o = get(&r, "target_validity");
    assert_eq!(o.status, Status::Unknown, "{o:#?}");
    assert!(o.reason.as_ref().unwrap().contains("opaque"), "{o:#?}");
    assert_eq!(get(&r, "relation:x").status, Status::Proved);
    assert_eq!(r.verdict, "inconclusive");
}

/// CL-T-19 for invariants: the encoding judges each one exactly as the interpreter does, for
/// holding, violated and failing evaluations over missing, null and boundary values.
#[test]
fn invariant_encoding_agrees_with_the_interpreter() {
    let s = solver();
    let a = schema(
        "a",
        vec![
            opt("x", Ty::int()),
            req("d", dec(5, 2)),
            req("s", en(&["p", "q"])),
            req("v", vec_of(Ty::int(), Some(3))),
        ],
    );
    let b = schema(
        "b",
        vec![
            opt("x2", Ty::int()),
            req("d2", dec(6, 3)),
            req("c", Ty::int()),
            req("s2", en(&["P", "Q"])),
            req("n", Ty::int()),
        ],
    );
    let ir = build(
        &doc(
            "a",
            "b",
            "preserve:
  - {path: x, to: x2}
  - {path: d, to: c, relation: {minorUnits: 2}}
  - {path: s, to: s2, relation: {enumMap: {p: P, q: P}}}
invariants:
  - {name: scaled, expr: {op: eq, a: {op: field, path: src.d}, b: {op: field, path: out.d2}}}
  - {name: coarse, expr: {op: eq, a: {op: exact_minor_units, value: {op: field, path: src.d}, scale: 1}, b: {op: field, path: out.c}}}
  - {name: ordered, expr: {op: ge, a: {op: field, path: src.x}, b: {op: field, path: out.n}}}
  - {name: flag, expr: {op: if, cond: {op: eq, a: {op: field, path: out.s2}, b: {op: lit, value: P}}, then: {op: is_missing, value: {op: field, path: src.x}}, else: {op: is_null, value: {op: field, path: out.x2}}}}
  - {name: first, expr: {op: eq, a: {op: index, value: {op: field, path: src.v}, index: 0}, b: {op: field, path: out.n}}}
mapping:
  x2: {op: field, path: x}
  d2: {op: field, path: d}
  c: {op: exact_minor_units, value: {op: field, path: d}, scale: 2}
  s2: {op: map_enum, value: {op: field, path: s}, cases: {p: P, q: Q}}
  n: {op: len, value: {op: field, path: v}}
",
        ),
        &a,
        &b,
    );
    let mut seen: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for x in [
        json!({}),
        json!({"x": null}),
        json!({"x": 0}),
        json!({"x": 2}),
        json!({"x": i64::MIN}),
        json!({"x": i64::MAX}),
    ] {
        for (d, st, v) in [
            ("0", "p", json!([])),
            ("-1.25", "q", json!([1])),
            ("999.90", "p", json!([2, 2])),
            ("0.10", "q", json!([0, 5, 9])),
        ] {
            let mut x = x.clone();
            x["d"] = json!(d);
            x["s"] = json!(st);
            x["v"] = v;
            let xv = from_json_typed(&x, &ir.source, "").unwrap_or_else(|e| panic!("{x}: {e:?}"));
            assert_eq!(
                conformance::invariant_disagreements(&ir, &xv, &s),
                Ok(vec![]),
                "input {x}"
            );
            let y = contractlens_verify::run_chain(std::slice::from_ref(&ir), &xv).unwrap();
            for i in &ir.invariants {
                seen.entry(i.id.clone())
                    .or_default()
                    .insert(match i.holds(&xv, &y) {
                        Ok(true) => "holds",
                        Ok(false) => "violated",
                        Err(_) => "error",
                    });
            }
        }
    }
    // Every outcome is exercised where it can occur.
    for id in ["invariant:ordered", "invariant:flag", "relation:s"] {
        assert!(
            seen[id].contains("holds") && seen[id].len() > 1,
            "{seen:#?}"
        );
    }
    assert!(seen["invariant:flag"].contains("violated"), "{seen:#?}");
    assert!(seen["invariant:coarse"].contains("error"), "{seen:#?}");
    assert!(seen["invariant:first"].contains("error"), "{seen:#?}");
}
