//! Declared invariants and preserved relations R(x, f(x)) (CL-FR-10): parsing, type checking
//! against `src.*` and `out.*`, the canonical IR and its digest.
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::Value;

fn schema(name: &str, fields: &[(&str, Ty)]) -> SchemaIr {
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities.insert(
        "E".into(),
        Ty::Record {
            fields: fields
                .iter()
                .map(|(n, t)| Field::new(n, t.clone(), true, false))
                .collect(),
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

fn run(contract: &str) -> (Option<TransformIr>, Vec<Diagnostic>) {
    let src = schema(
        "a",
        &[
            ("x", Ty::int()),
            ("s", en(&["p", "q", "r"])),
            ("f", Ty::Bool),
        ],
    );
    let tgt = schema("b", &[("y", Ty::int()), ("t", en(&["p", "q"]))]);
    let text = format!(
        "apiVersion: contractlens.io/v1\nsource: a#E\ntarget: b#E\nmode: explicit_loss\nlossPolicy: {{allow: [x, s, f]}}\n{contract}\nmapping:\n  y: {{op: field, path: x}}\n  t: {{op: map_enum, value: {{op: field, path: s}}, cases: {{p: p, q: q, r: q}}}}\n"
    );
    match parse_mapping(&text, &Limits::for_mappings()) {
        Ok((spec, _)) => compile(&CompileInput {
            spec: &spec,
            source: &src,
            target: &tgt,
        }),
        Err(d) => (None, d),
    }
}

fn ok(contract: &str) -> TransformIr {
    let (ir, d) = run(contract);
    ir.unwrap_or_else(|| panic!("{contract}\n{d:#?}"))
}

#[test]
fn declarations_compile_to_boolean_expressions_over_both_sides() {
    let ir = ok("preserve:
  - {path: x, to: y}
  - {path: s, to: t, relation: equiv, equiv: [[q, r]]}
invariants:
  - {name: same, expr: {op: eq, a: {op: field, path: src.x}, b: {op: field, path: out.y}}, rationale: identity}");
    let ids: Vec<&str> = ir.invariants.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["invariant:same", "relation:x", "relation:s"]);
    assert!(ir.invariants.iter().all(|i| i.node.ty == Ty::Bool));
    assert_eq!(ir.invariants[0].rationale.as_deref(), Some("identity"));
    let rec = |v: &[(&str, Value)]| {
        Value::Rec(v.iter().map(|(k, x)| (k.to_string(), x.clone())).collect())
    };
    let s = |v: &str| Value::Str(v.into());
    let src = rec(&[
        ("x", Value::Int(1)),
        ("s", s("r")),
        ("f", Value::Bool(true)),
    ]);
    let good = rec(&[("y", Value::Int(1)), ("t", s("q"))]);
    let bad = rec(&[("y", Value::Int(2)), ("t", s("p"))]);
    for i in &ir.invariants {
        assert_eq!(i.holds(&src, &good), Ok(true), "{}", i.id);
        assert_eq!(i.holds(&src, &bad), Ok(false), "{}", i.id);
    }
    // The canonical form round-trips.
    let back: TransformIr =
        serde_json::from_value(serde_json::to_value(&ir).unwrap()).expect("decode");
    assert_eq!(back, ir);
    assert_eq!(back.digest(), ir.digest());
}

/// Declaring, changing or removing one changes the IR digest, so earlier results go stale; a
/// mapping without any serializes exactly as before they existed (see also `golden.rs`).
#[test]
fn digest_depends_on_the_declarations() {
    let plain = ok("preserve: [x]");
    let j = serde_json::to_value(&plain).unwrap();
    assert!(j.get("invariants").is_none(), "{j}");
    assert_eq!(plain.digest(), ok("preserve: [x]\ninvariants: []").digest());
    let with = |op: &str| {
        ok(&format!(
            "preserve: [x]\ninvariants:\n  - {{name: n, expr: {{op: {op}, a: {{op: field, path: src.x}}, b: {{op: field, path: out.y}}}}}}"
        ))
        .digest()
    };
    let related = ok("preserve: [{path: x, to: y}]").digest();
    let all = [plain.digest(), with("le"), with("eq"), related];
    let unique: std::collections::BTreeSet<&String> = all.iter().collect();
    assert_eq!(unique.len(), all.len(), "{all:?}");
}

#[test]
fn ill_formed_declarations_are_rejected_at_their_location() {
    for (contract, code, at) in [
        // Not boolean, unknown side or field, incomparable types.
        (
            "invariants: [{name: n, expr: {op: field, path: src.x}}]",
            "DSL_INVARIANT",
            "/invariants/0",
        ),
        (
            "invariants: [{name: n, expr: {op: is_missing, value: {op: field, path: x}}}]",
            "TYPE_UNKNOWN_FIELD",
            "/invariants/0",
        ),
        (
            "invariants: [{name: n, expr: {op: is_missing, value: {op: field, path: out.x}}}]",
            "TYPE_UNKNOWN_FIELD",
            "/invariants/0",
        ),
        (
            "preserve: [{path: s, to: y}]",
            "TYPE_MISMATCH",
            "/preserve/0",
        ),
        // Names and duplicates.
        (
            "invariants: [{name: 'a b', expr: {op: field, path: src.f}}]",
            "DSL_INVARIANT",
            "/invariants/0",
        ),
        (
            "invariants: [{name: n, expr: {op: field, path: src.f}}, {name: n, expr: {op: field, path: src.f}}]",
            "DSL_INVARIANT",
            "/invariants/1",
        ),
        // Relations.
        (
            "preserve: [{path: x, relation: exact}]",
            "DSL_RELATION",
            "/preserve/0",
        ),
        (
            "preserve: [{path: s, to: t, relation: equiv}]",
            "DSL_RELATION",
            "/preserve/0",
        ),
        (
            "preserve: [{path: s, to: t, relation: {enumMap: {p: p}}}]",
            "TYPE_NON_EXHAUSTIVE",
            "/preserve/0",
        ),
    ] {
        let (ir, d) = run(contract);
        assert!(ir.is_none(), "{contract}");
        assert!(
            d.iter()
                .any(|x| x.severity == Severity::Error && x.code == code && x.path.starts_with(at)),
            "{contract}: {d:#?}"
        );
    }
    // Unknown keys and relations never parse.
    for contract in [
        "invariants: [{name: n, when: always, expr: {op: field, path: src.f}}]",
        "preserve: [{path: x, to: y, relation: roughly}]",
    ] {
        assert!(run(contract).0.is_none(), "{contract}");
    }
}
