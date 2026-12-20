//! Plugin operations in verification (CL-FR-35, CL-T-31): whatever a plugin does, an obligation
//! that depends on it is UNKNOWN and the verdict is never `verified`; randomized tests run it and
//! are reported separately; a plugin that could not run is no evidence at all. The plugins here
//! are plain functions behind the host trait, so no WASM module is needed.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::{RtError, forward_json};
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::plugin_op::{self, PluginCall, PluginHost};
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_verify::{EmpiricalStatus, Report, Solver, Status, Verifier};
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

struct Fake<F> {
    f: F,
    calls: Cell<usize>,
}

impl<F: Fn(&str, &Value) -> Result<Value, RtError>> PluginHost for Fake<F> {
    fn call(&self, c: PluginCall<'_>, input: &Value) -> Result<Value, RtError> {
        self.calls.set(self.calls.get() + 1);
        (self.f)(c.operation, input)
    }
}

fn digest() -> String {
    format!("sha256:{}", "a".repeat(64))
}

fn schema(name: &str, fields: Vec<Field>) -> SchemaIr {
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities.insert(
        "R".into(),
        Ty::Record {
            fields,
            closed: true,
        },
    );
    s
}

fn small() -> Ty {
    Ty::Int {
        min: Some(0),
        max: Some(100),
    }
}

/// `a` goes through the plugin, `b` is copied.
fn schemas() -> (SchemaIr, SchemaIr) {
    let fields = || {
        vec![
            Field::new("a", small(), true, false),
            Field::new("b", small(), true, false),
        ]
    };
    (schema("src", fields()), schema("dst", fields()))
}

fn op(value: &str) -> String {
    format!(
        "{{op: plugin, plugin: fake, operation: same, digest: '{}', value: {value}, returns: {{kind: int, min: 0, max: 100}}}}",
        digest()
    )
}

fn mapping(mode: &str, a: &str, rest: &str) -> String {
    format!(
        "apiVersion: contractlens.io/v1\nsource: src#R\ntarget: dst#R\nmode: {mode}\npreserve: [a, b]\nmapping:\n  a: {a}\n  b: {{op: field, path: b}}\n{rest}"
    )
}

fn try_build(yaml: &str) -> Result<TransformIr, Vec<String>> {
    let (s, t) = schemas();
    let (spec, _) = parse_mapping(yaml, &Limits::for_mappings())
        .map_err(|d| d.into_iter().map(|x| x.code).collect::<Vec<_>>())?;
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &t,
    });
    ir.ok_or_else(|| d.into_iter().map(|x| x.code).collect())
}

fn build(yaml: &str) -> TransformIr {
    try_build(yaml).unwrap_or_else(|e| panic!("{e:?}"))
}

fn verify(
    stages: &[TransformIr],
    f: impl Fn(&str, &Value) -> Result<Value, RtError> + 'static,
) -> (Report, usize) {
    let solver = Solver::from_env().expect("a z3 solver is required (set CONTRACTLENS_SOLVER)");
    let mut v = Verifier::new(Some(&solver));
    v.samples = 200;
    let host = Rc::new(Fake {
        f,
        calls: Cell::new(0),
    });
    let r = plugin_op::with_host(host.clone(), || v.verify_chain(stages));
    (r, host.calls.get())
}

fn same(_: &str, x: &Value) -> Result<Value, RtError> {
    Ok(x.clone())
}

/// Every obligation except the (plugin-free) domain example is UNKNOWN because of the plugin.
fn assert_unproved(r: &Report) {
    for o in &r.results {
        if o.id == "domain_sat" {
            assert_eq!(o.status, Status::Proved, "{o:?}");
            continue;
        }
        assert_eq!(o.status, Status::Unknown, "{o:?}");
        let why = o.reason.as_deref().unwrap_or("");
        assert!(
            why.contains("'fake.same' is implemented by a plugin, which is never proved"),
            "{why}"
        );
        assert!(o.smt_digest.is_none(), "nothing is sent to the solver");
    }
    assert_ne!(r.verdict, "verified");
}

#[test]
fn a_correct_plugin_is_tested_but_never_proved() {
    let ir = build(&mapping(
        "preserve_selected",
        &op("{op: field, path: a}"),
        "",
    ));
    let (r, calls) = verify(std::slice::from_ref(&ir), same);
    assert_unproved(&r);
    assert!(calls > 0);
    assert_eq!(r.verdict, "inconclusive");
    for id in ["totality", "target_validity", "collision:a", "collision:b"] {
        let e = r.result(id).unwrap().empirical.as_ref().unwrap();
        assert_eq!(e.status, EmpiricalStatus::TestedPass, "{id}");
        assert!(e.samples > 0);
    }
    // The same mapping without the plugin is verified: only the plugin makes the difference.
    let plain = build(&mapping("preserve_selected", "{op: field, path: a}", ""));
    let (r, calls) = verify(&[plain], same);
    assert_eq!((r.verdict.as_str(), calls), ("verified", 0), "{r:#?}");
    // The report names the unproved operation among the assumptions.
    assert!(
        ir.assumptions
            .iter()
            .any(|a| a.contains("fake.same") && a.contains(&digest()) && a.contains("not proved"))
    );
}

/// Places an optimizer could remove: a dead branch, a short-circuited operand, a constant.
#[test]
fn no_simplification_proves_around_a_plugin() {
    let p = op("{op: field, path: a}");
    for a in [
        format!(
            "{{op: if, cond: {{op: lit, value: false}}, then: {p}, else: {{op: field, path: a}}}}"
        ),
        format!(
            "{{op: if, cond: {{op: or, args: [{{op: lit, value: true}}, {{op: eq, a: {p}, b: {{op: lit, value: 1}}}}]}}, then: {{op: field, path: a}}, else: {{op: field, path: a}}}}"
        ),
        format!("{{op: coalesce, value: {{op: field, path: a}}, on_missing: {p}}}"),
        format!(
            "{{op: get, path: x, value: {{op: record, fields: {{x: {{op: field, path: a}}, y: {p}}}}}}}"
        ),
    ] {
        let (r, _) = verify(&[build(&mapping("preserve_selected", &a, ""))], same);
        assert_unproved(&r);
    }
}

#[test]
fn a_wrong_plugin_is_refuted_empirically_not_by_proof() {
    let ir = build(&mapping(
        "preserve_selected",
        &op("{op: field, path: a}"),
        "",
    ));
    // Collides: every value becomes 7.
    let (r, _) = verify(std::slice::from_ref(&ir), |_, _| Ok(json!(7)));
    let c = r.result("collision:a").unwrap();
    assert_eq!(c.status, Status::Unknown);
    let e = c.empirical.as_ref().unwrap();
    assert_eq!(e.status, EmpiricalStatus::TestedFail);
    assert!(e.witness.as_ref().unwrap().validated);
    assert_eq!(r.verdict, "rejected");
    // Refuses some values, or answers outside its declared type: the mapping is not total.
    for f in [
        (|_: &str, _: &Value| Err(RtError::new("E_PLUGIN_FAILED", "", "refused")))
            as fn(&str, &Value) -> Result<Value, RtError>,
        |_, _| Ok(json!(101)),
        |_, _| Ok(json!("text")),
        |_, _| Ok(Value::Null),
    ] {
        let (r, _) = verify(std::slice::from_ref(&ir), f);
        let t = r.result("totality").unwrap();
        assert_eq!(
            t.empirical.as_ref().map(|e| e.status),
            Some(EmpiricalStatus::TestedFail),
            "{t:?}"
        );
        assert_eq!(r.verdict, "rejected");
    }
}

#[test]
fn an_interrupted_plugin_is_no_evidence() {
    let ir = build(&mapping(
        "preserve_selected",
        &op("{op: field, path: a}"),
        "",
    ));
    for code in plugin_op::INTERRUPTIONS {
        // Works for some inputs first, then stops.
        let (r, calls) = verify(std::slice::from_ref(&ir), move |_, x| match x.as_i64() {
            Some(n) if n % 2 == 0 => Ok(x.clone()),
            _ => Err(RtError::new(code, "", "stopped")),
        });
        assert_unproved(&r);
        assert_eq!(r.verdict, "inconclusive", "{code}");
        for o in r.results.iter().filter(|o| o.id != "domain_sat") {
            assert!(o.empirical.is_none(), "{o:?}");
            assert!(o.reason.as_ref().unwrap().contains(code), "{o:?}");
        }
        assert!(calls < 200, "a stopped plugin is not retried per sample");
    }
    // No host at all: denied by default.
    let solver = Solver::from_env().unwrap();
    let r = Verifier::new(Some(&solver)).verify(&ir);
    assert_unproved(&r);
    assert_eq!(r.summary.tested_pass + r.summary.tested_fail, 0);
    let e = forward_json(&ir, &json!({"a": 1, "b": 2})).unwrap_err();
    assert_eq!(
        (e.code.as_str(), e.at.as_str()),
        ("E_PLUGIN_DENIED", "/mapping/a")
    );
}

#[test]
fn inverse_and_composition_stay_unproved() {
    let inverse = format!(
        "inverse:\n  a: {}\n  b: {{op: field, path: b}}\n",
        op("{op: field, path: a}")
    );
    // The plugin only in the inverse: the forward obligations are still provable.
    let ir = build(&mapping("bijective", "{op: field, path: a}", &inverse));
    let (r, _) = verify(&[ir], same);
    assert_eq!(r.result("totality").unwrap().status, Status::Proved);
    for id in ["roundtrip_left", "roundtrip_right", "inverse_totality"] {
        let o = r.result(id).unwrap();
        assert_eq!(o.status, Status::Unknown, "{o:?}");
        assert!(
            o.reason
                .as_ref()
                .unwrap()
                .contains("implemented by a plugin")
        );
    }
    assert_eq!(r.verdict, "inconclusive");
    // No inverse is guessed for a plugin operation.
    let ir = try_build(&mapping("bijective", &op("{op: field, path: a}"), ""));
    if let Ok(ir) = ir {
        assert!(ir.inverse.is_none() || !ir.inverse_unavailable.is_empty());
        let (r, _) = verify(&[ir], same);
        assert_ne!(r.verdict, "verified");
    }
    // One plugin hop is enough to leave a chain unproved.
    let (s, d) = schemas();
    let hop = |a: &str| {
        let yaml = mapping("preserve_selected", a, "").replace("source: src#R", "source: dst#R");
        let (spec, _) = parse_mapping(&yaml, &Limits::for_mappings()).unwrap();
        let (ir, diags) = compile(&CompileInput {
            spec: &spec,
            source: &d,
            target: &d,
        });
        ir.unwrap_or_else(|| panic!("{diags:?}"))
    };
    let _ = s;
    let plain = || hop("{op: field, path: a}");
    let plugin = || hop(&op("{op: field, path: a}"));
    for chain in [vec![plain(), plugin()], vec![plugin(), plain()]] {
        let (r, _) = verify(&chain, same);
        assert_unproved(&r);
    }
}

#[test]
fn an_invariant_that_calls_a_plugin_is_not_proved() {
    let call = op("{op: field, path: src.a}");
    let rest = format!(
        "invariants:\n  - {{name: same, expr: {{op: eq, a: {call}, b: {{op: field, path: out.a}}}}}}\n  - {{name: plain, expr: {{op: eq, a: {{op: field, path: src.a}}, b: {{op: field, path: out.a}}}}}}\n"
    );
    let ir = build(&mapping("preserve_selected", "{op: field, path: a}", &rest));
    assert_eq!(plugin_op::uses(&ir).len(), 1);
    assert!(ir.assumptions.iter().any(|a| a.contains("fake.same")));
    let (r, _) = verify(&[ir], same);
    let o = r.result("invariant:same").unwrap();
    assert_eq!(o.status, Status::Unknown, "{o:?}");
    assert_eq!(
        o.empirical.as_ref().map(|e| e.status),
        Some(EmpiricalStatus::TestedPass)
    );
    assert_eq!(r.result("invariant:plain").unwrap().status, Status::Proved);
    assert_ne!(r.verdict, "verified");
}

#[test]
fn plugin_nodes_are_checked_and_pinned() {
    let a = op("{op: field, path: a}");
    let codes = |a: &str| {
        try_build(&mapping("preserve_selected", a, ""))
            .err()
            .unwrap_or_default()
    };
    assert!(codes(&a.replace(&digest(), "sha256:abc")).contains(&"PLUGIN_UNPINNED".to_string()));
    assert!(codes(&a.replace(&digest(), "")).contains(&"PLUGIN_UNPINNED".to_string()));
    assert!(
        codes(&a.replace("plugin: fake", "plugin: ../fake")).contains(&"PLUGIN_OP_NAME".into())
    );
    let opaque = a.replace("{kind: int, min: 0, max: 100}", "{kind: opaque, reason: x}");
    assert!(codes(&opaque).contains(&"TYPE_MISMATCH".to_string()));
    // Another build of the plugin is another mapping: earlier results become stale.
    let other = a.replace(&digest(), &format!("sha256:{}", "b".repeat(64)));
    let ir = |a: &str| build(&mapping("preserve_selected", a, ""));
    assert_ne!(ir(&a).digest(), ir(&other).digest());
    // An IR from outside is validated too.
    let mut v = serde_json::to_value(ir(&a)).unwrap();
    v["outputs"][0]["node"]["digest"] = json!("sha256:abc");
    let e = TransformIr::from_json_validated(&v.to_string()).unwrap_err();
    assert_eq!(e.code, "E_IR_INVALID");
}

#[test]
fn absent_operands_do_not_reach_the_plugin() {
    let mut s = SchemaIr::new("src", "test", "1", "sha256:src".into());
    let fields = vec![Field::new("a", small(), false, true)];
    s.entities.insert(
        "R".into(),
        Ty::Record {
            fields,
            closed: true,
        },
    );
    let mut t = s.clone();
    t.name = "dst".into();
    let yaml = format!(
        "apiVersion: contractlens.io/v1\nsource: src#R\ntarget: dst#R\nmode: preserve_selected\npreserve: [a]\nmapping:\n  a: {}\n",
        op("{op: field, path: a}")
    );
    let (spec, _) = parse_mapping(&yaml, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &t,
    });
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    let host = Rc::new(Fake {
        f: same,
        calls: Cell::new(0),
    });
    plugin_op::with_host(host.clone(), || {
        assert_eq!(forward_json(&ir, &json!({})).unwrap(), json!({}));
        assert_eq!(
            forward_json(&ir, &json!({"a": null})).unwrap(),
            json!({"a": null})
        );
        assert_eq!(host.calls.get(), 0);
        assert_eq!(
            forward_json(&ir, &json!({"a": 5})).unwrap(),
            json!({"a": 5})
        );
        assert_eq!(host.calls.get(), 1);
    });
}
