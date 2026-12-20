//! Repair templates against real verification reports (CL-FR-27, spec §8.3, CL-T-26): one
//! assertion per template kind, built from validated witnesses and the transform IR.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_verify::repair::{Repair, ReviewerRole, suggest, suggest_with};
use contractlens_verify::{Report, Solver, Status, Verifier};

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
            Field::new("amount", dec(15, 3), true, false),
            Field::new(
                "status",
                en(&["pending", "reserved", "shipped", "cancelled"]),
                true,
                false,
            ),
            Field::new("note", Ty::string(), false, true),
            Field::new("discount", dec(9, 2), false, false),
        ],
    )
}

fn acc() -> SchemaIr {
    schema(
        "acc",
        vec![
            Field::new("order_id", Ty::string(), true, false),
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

const HEAD: &str = "apiVersion: contractlens.io/v1\nsource: erp#Order\ntarget: acc#Order\nmode: preserve_selected\n";
const STATUS_COLLIDES: &str = "{op: map_enum, value: {op: field, path: status}, cases: {pending: active, reserved: active, shipped: completed, cancelled: cancelled}}";
const STATUS_OK: &str = "{op: map_enum, value: {op: field, path: status}, cases: {pending: active, reserved: reserved, shipped: completed, cancelled: cancelled}}";

fn mapping(domain: &str, preserve: &str, total: &str, status: &str, note: &str) -> String {
    format!(
        "{HEAD}{domain}preserve: [{preserve}]\nmapping:\n  order_id: {{op: field, path: order_id}}\n  total_cents: {total}\n  status: {status}\n{note}"
    )
}

const TOTAL: &str = "{op: exact_minor_units, value: {op: field, path: amount}, scale: 2}";
const SAFE: &str = "domain:\n  amount: {maxFractionDigits: 2, min: '0'}\n";

fn run(ir: &TransformIr) -> Report {
    Verifier::new(Some(&solver())).verify(ir)
}

fn of<'a>(rs: &'a [Repair], ob: &str, kind: &str) -> &'a Repair {
    rs.iter()
        .find(|x| x.obligation == ob && x.kind == kind)
        .unwrap_or_else(|| panic!("no {kind} for {ob}: {rs:#?}"))
}

/// Invariants every suggestion keeps: reviewed, re-verified, never applied, and a
/// contract-weakening change always names the domain reviewer.
fn invariants(rs: &[Repair], before: &Report, after: &Report) {
    for x in rs {
        assert!(x.requires_review && x.requires_rerun, "{x:?}");
        if x.weakens_contract {
            assert_eq!(x.reviewer_role, ReviewerRole::DomainReviewer, "{x:?}");
        }
    }
    assert_eq!(before, after, "suggestions never change the report");
}

#[test]
fn enum_collision_widens_the_target_enum_with_its_owner() {
    let ir = build(
        &mapping(SAFE, "order_id, status", TOTAL, STATUS_COLLIDES, ""),
        &erp(),
        &acc(),
    );
    let r = run(&ir);
    let snapshot = r.clone();
    let rs = suggest_with(&r, std::slice::from_ref(&ir));
    invariants(&rs, &snapshot, &r);
    let w = of(&rs, "collision:status", "widen_target_enum");
    assert_eq!(w.reviewer_role, ReviewerRole::TargetSchemaOwner);
    assert!(!w.weakens_contract);
    assert!(w.patch.contains("status: {op: map_enum"), "{}", w.patch);
    let eq = of(&rs, "collision:status", "approve_equivalence");
    assert!(eq.weakens_contract && eq.patch.contains("equiv: [["));
    let loss = of(&rs, "collision:status", "declare_loss");
    assert!(loss.weakens_contract && loss.patch.contains("allow: [status]"));
    assert_eq!(r.verdict, "rejected");
}

#[test]
fn null_and_missing_collapse_needs_an_explicit_missing_policy() {
    let note = "  note: {op: coalesce, value: {op: field, path: note}, on_null: {op: lit, value: ''}, on_missing: {op: lit, value: ''}}\n";
    let ir = build(
        &mapping(SAFE, "note", TOTAL, STATUS_OK, note),
        &erp(),
        &acc(),
    );
    let r = run(&ir);
    assert_eq!(
        r.result("collision:note").unwrap().status,
        Status::Counterexample
    );
    let rs = suggest_with(&r, std::slice::from_ref(&ir));
    let m = of(&rs, "collision:note", "explicit_missing_policy");
    assert!(!m.weakens_contract && m.reviewer_role == ReviewerRole::None);
    assert!(m.summary.contains("missing is not null"), "{}", m.summary);
    assert!(m.patch.contains("is_missing") && m.patch.contains("note"));
    assert!(of(&rs, "collision:note", "declare_loss").weakens_contract);
}

#[test]
fn totality_on_a_missing_input_suggests_an_explicit_missing_policy() {
    // Arithmetic fails on an absent operand; `discount` is optional.
    let total = "{op: add, a: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}, b: {op: exact_minor_units, value: {op: field, path: discount}, scale: 2}}";
    let ir = build(
        &mapping(
            "domain:\n  amount: {maxFractionDigits: 2, min: '0'}\n  discount: {min: '0'}\n",
            "order_id",
            total,
            STATUS_OK,
            "",
        ),
        &erp(),
        &acc(),
    );
    let r = run(&ir);
    assert_eq!(
        r.result("totality").unwrap().status,
        Status::Counterexample,
        "{:#?}",
        r.result("totality")
    );
    let rs = suggest_with(&r, std::slice::from_ref(&ir));
    let m = of(&rs, "totality", "explicit_missing_policy");
    assert!(!m.weakens_contract);
    assert!(
        m.patch.contains("total_cents: {op: coalesce") && m.patch.contains("on_missing"),
        "{}",
        m.patch
    );
    assert!(m.summary.contains("`discount`"), "{}", m.summary);
    let d = of(&rs, "totality", "restrict_domain");
    assert!(d.weakens_contract && d.patch.contains("discount: {required: true}"));
}

#[test]
fn target_validity_fills_the_source_bound_from_the_ir() {
    let ir = build(
        &mapping(
            "domain:\n  amount: {maxFractionDigits: 2}\n",
            "order_id",
            TOTAL,
            STATUS_OK,
            "",
        ),
        &erp(),
        &acc(),
    );
    let r = run(&ir);
    assert_eq!(
        r.result("target_validity").unwrap().status,
        Status::Counterexample
    );
    let rs = suggest_with(&r, std::slice::from_ref(&ir));
    let d = of(&rs, "target_validity", "restrict_domain");
    assert_eq!(d.patch, "domain:\n  amount: {min: '0'}", "{d:?}");
    assert!(d.weakens_contract);
    let t = of(&rs, "target_validity", "widen_target");
    assert_eq!(t.reviewer_role, ReviewerRole::TargetSchemaOwner);
    // Without the IR the bound stays a placeholder (nothing is guessed).
    let generic = suggest(&r);
    assert!(
        of(&generic, "target_validity", "restrict_domain")
            .patch
            .contains("<bound>")
    );
}

#[test]
fn lossy_numeric_collision_suggests_an_exact_rescale() {
    let total = "{op: cast_exact, value: {op: rescale, value: {op: field, path: amount}, scale: 0, rounding: half_even}, to: {kind: int}}";
    let ir = build(
        &mapping(SAFE, "amount", total, STATUS_OK, ""),
        &erp(),
        &acc(),
    );
    let r = run(&ir);
    assert_eq!(
        r.result("collision:amount").unwrap().status,
        Status::Counterexample,
        "{:#?}",
        r.result("collision:amount")
    );
    let rs = suggest_with(&r, std::slice::from_ref(&ir));
    let s = of(&rs, "collision:amount", "rename_or_rescale");
    assert!(!s.weakens_contract && s.reviewer_role == ReviewerRole::DomainReviewer);
    assert!(
        s.patch.contains("total_cents: {op: scale_ratio"),
        "{}",
        s.patch
    );
    let eq = of(&rs, "collision:amount", "approve_equivalence");
    assert!(eq.patch.contains("tolerance"), "{}", eq.patch);
}

fn bij() -> (SchemaIr, SchemaIr) {
    (
        schema(
            "bsrc",
            vec![
                Field::new("id", Ty::string(), true, false),
                Field::new(
                    "weight_g",
                    Ty::Int {
                        min: Some(0),
                        max: Some(1_000_000),
                    },
                    true,
                    false,
                ),
            ],
        ),
        schema(
            "btgt",
            vec![
                Field::new("key", Ty::string(), true, false),
                Field::new(
                    "weight_mg",
                    Ty::Int {
                        min: Some(0),
                        max: Some(1_000_000_000),
                    },
                    true,
                    false,
                ),
            ],
        ),
    )
}

const BIJ: &str = "apiVersion: contractlens.io/v1\nsource: bsrc#Order\ntarget: btgt#Order\nmode: bijective\nmapping:\n  key: {op: field, path: id}\n  weight_mg: {op: exact_minor_units, value: {op: field, path: weight_g}, scale: 3}\n";

#[test]
fn inverse_totality_restricts_the_target_domain_or_adds_an_inverse_case() {
    let (a, b) = bij();
    let ir = build(BIJ, &a, &b);
    let r = run(&ir);
    assert_eq!(
        r.result("inverse_totality").unwrap().status,
        Status::Counterexample,
        "{:#?}",
        r.result("inverse_totality")
    );
    let rs = suggest_with(&r, std::slice::from_ref(&ir));
    let t = of(&rs, "inverse_totality", "restrict_target_domain");
    assert!(t.weakens_contract && t.reviewer_role == ReviewerRole::DomainReviewer);
    assert!(t.summary.contains("`weight_mg`"), "{}", t.summary);
    assert!(
        t.patch.starts_with("targetDomain:\n  weight_mg:"),
        "{}",
        t.patch
    );
    let c = of(&rs, "inverse_totality", "add_inverse_case");
    assert!(
        !c.weakens_contract && c.patch.contains("weight_g"),
        "{}",
        c.patch
    );
}

#[test]
fn composition_repairs_cover_staged_collisions_and_hop_laws() {
    let a = schema(
        "a",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("st", en(&["x", "y", "z"]), true, false),
        ],
    );
    let b = schema(
        "b",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("st", en(&["X", "Y", "Z"]), true, false),
        ],
    );
    let c = schema(
        "c",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("st", en(&["P", "Q"]), true, false),
        ],
    );
    let ab = build(
        "apiVersion: contractlens.io/v1\nsource: a#Order\ntarget: b#Order\nmode: bijective\nmapping:\n  id: {op: field, path: id}\n  st: {op: map_enum, value: {op: field, path: st}, cases: {x: X, y: Y, z: Z}}\n",
        &a,
        &b,
    );
    let bc = build(
        "apiVersion: contractlens.io/v1\nsource: b#Order\ntarget: c#Order\nmode: preserve_selected\npreserve: [st]\nmapping:\n  id: {op: field, path: id}\n  st: {op: map_enum, value: {op: field, path: st}, cases: {X: P, Y: Q, Z: Q}}\n",
        &b,
        &c,
    );
    let stages = [ab, bc];
    let r = Verifier::new(Some(&solver())).verify_chain(&stages);
    let staged = r.result("collision@stage1:st").unwrap();
    assert_eq!(staged.status, Status::Counterexample, "{staged:#?}");
    let rs = suggest_with(&r, &stages);
    let w = of(&rs, "collision@stage1:st", "widen_target_enum");
    assert_eq!(w.reviewer_role, ReviewerRole::TargetSchemaOwner);
    assert!(w.summary.contains("hop 1"), "{}", w.summary);
    let eq = of(&rs, "collision@stage1:st", "approve_equivalence");
    assert!(eq.patch.contains("[Y, Z]"), "{}", eq.patch);
    // The bijective first hop declares laws the composition does not check.
    let law = r.result("roundtrip_left@stage0").unwrap();
    assert_eq!(law.status, Status::Unknown);
    let v = of(&rs, "roundtrip_left@stage0", "verify_hop_alone");
    assert!(v.summary.contains("hop 0") && !v.summary.contains("certified proof fragment"));
    // The same report without the IR still names every kind (values from the witness).
    let generic = suggest(&r);
    of(&generic, "collision@stage1:st", "approve_equivalence");
    of(&generic, "roundtrip_left@stage0", "verify_hop_alone");
}

#[test]
fn a_verified_mapping_gets_no_suggestions() {
    let ir = build(
        &mapping(SAFE, "order_id, status", TOTAL, STATUS_OK, ""),
        &erp(),
        &acc(),
    );
    let r = run(&ir);
    assert_eq!(r.verdict, "verified", "{r:#?}");
    assert!(suggest_with(&r, std::slice::from_ref(&ir)).is_empty());
}
