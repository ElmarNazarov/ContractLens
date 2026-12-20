//! Obligation results at the limits of what is proved (CL-FR-18, CL-FR-21, CL-NFR-06,
//! CL-NFR-18, CL-T-19..22): whatever is not established is UNKNOWN with its reason, and a
//! counterexample is reported only when the interpreter reproduces it.
#![cfg(unix)]
use contractlens_core::digest::sha256;
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::{PreserveIr, TransformIr};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::{Value, from_json_typed, path_of};
use contractlens_verify::solver::Backend;
use contractlens_verify::{
    EmpiricalStatus, ObligationResult, Report, Solver, Status, Verifier, plan, proj_eq, run_chain,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Mutex;

fn solver() -> Solver {
    Solver::from_env().expect("a z3 solver is required for verifier tests")
}

fn f(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, true, false)
}

fn rec(fields: Vec<Field>) -> Ty {
    Ty::Record {
        fields,
        closed: true,
    }
}

fn int(min: i64, max: i64) -> Ty {
    Ty::Int {
        min: Some(min),
        max: Some(max),
    }
}

fn en(v: &[&str]) -> Ty {
    Ty::Enum {
        values: v.iter().map(|s| s.to_string()).collect(),
    }
}

fn text(max_len: Option<u32>, pattern: Option<&str>) -> Ty {
    Ty::String {
        min_len: 0,
        max_len,
        pattern: pattern.map(String::from),
        format: None,
        charset: None,
    }
}

fn vec_of(item: Ty, min_len: u32, max_len: Option<u32>, unique: bool) -> Ty {
    Ty::Vector {
        item: Box::new(item),
        min_len,
        max_len,
        unique,
    }
}

fn opaque() -> Ty {
    Ty::Opaque { reason: "m".into() }
}

fn build(body: &str, s: Vec<Field>, t: Vec<Field>) -> TransformIr {
    let schema = |fields| {
        let mut s = SchemaIr::new("s", "test", "1", "sha256:s".into());
        s.entities.insert("E".into(), rec(fields));
        s
    };
    let yaml = format!("apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\n{body}");
    let (spec, _) = parse_mapping(&yaml, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &schema(s),
        target: &schema(t),
    });
    ir.unwrap_or_else(|| panic!("{d:#?}"))
}

/// `y = x` over 0..=10, reversible.
fn bijection() -> TransformIr {
    build(
        "mode: bijective\nmapping: {y: {op: field, path: x}}\n",
        vec![f("x", int(0, 10))],
        vec![f("y", int(0, 10))],
    )
}

/// The view keeps `id`; `note` is retained.
fn lens() -> TransformIr {
    build(
        "mode: lens\ncomplement: {fields: [note], key: id}\nlossPolicy: {complement: enabled}\nmapping: {id: {op: field, path: id}}\n",
        vec![f("id", int(0, 10)), f("note", int(0, 10))],
        vec![f("id", int(0, 10))],
    )
}

fn get<'a>(r: &'a Report, id: &str) -> &'a ObligationResult {
    r.result(id)
        .unwrap_or_else(|| panic!("{id} is not in {:?}", r.results))
}

fn unknown(r: &Report, id: &str, why: &str) {
    let o = get(r, id);
    assert_eq!(o.status, Status::Unknown, "{o:#?}");
    let reason = o.reason.as_deref().unwrap_or("");
    assert!(reason.contains(why), "{id}: {reason}");
    assert_ne!(r.verdict, "verified");
}

// --- solvers whose models prove nothing --------------------------------------------------

struct Scripted(PathBuf, Solver);

impl Drop for Scripted {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

/// A solver that answers every query with a model: the first `head` terms get `a`, the rest
/// `b`. A minimizing query is answered `unknown`.
fn scripted(name: &str, head: usize, a: i64, b: i64) -> Scripted {
    let p = std::env::temp_dir().join(format!("cl-model-{name}-{}.sh", std::process::id()));
    let code = r#"if [ "$1" = "--version" ]; then echo 4.13.3; exit 0; fi
awk '/^\(minimize/ { m = 1 }
/^\(get-value/ {
  sub(/^\(get-value \(/, ""); sub(/\)\)$/, ""); n = split($0, t, " ")
  if (m) { print "unknown"; exit }
  printf "sat\n("; for (i = 1; i <= n; i++) printf "(%s %s)", t[i], (i <= HEAD ? A : B); print ")"
}'
"#;
    let code = code
        .replace("HEAD", &head.to_string())
        .replace("? A : B", &format!("? {a} : {b}"));
    std::fs::write(&p, code).unwrap();
    let s = Solver::new(Backend::Python {
        python: "sh".into(),
        runner: p.to_string_lossy().into_owned(),
    });
    Scripted(p, s.unwrap())
}

/// Models outside the legal domain, or legal ones that violate nothing, are never reported as
/// counterexamples, for any kind of obligation.
#[test]
fn models_the_interpreter_does_not_confirm_are_unknown() {
    for (name, head, a, b, legal) in [
        ("outside", 9, 999, 999, false),
        ("second-outside", 1, 5, 999, false),
        ("view-outside", 2, 5, 999, false),
        ("harmless", 9, 5, 5, true),
    ] {
        let s = scripted(name, head, a, b);
        for ir in [bijection(), lens()] {
            let mut v = Verifier::new(Some(&s.1));
            v.samples = 0;
            let r = v.verify(&ir);
            assert_eq!(r.summary.counterexample, 0, "{name}: {r:#?}");
            assert_ne!(r.verdict, "verified", "{name}");
            for o in r.results.iter().filter(|o| o.id != "domain_sat") {
                assert_eq!(o.status, Status::Unknown, "{name}: {o:#?}");
                let why = o.reason.as_deref().unwrap_or("");
                assert!(why.contains("not confirmed"), "{name} {}: {why}", o.id);
                assert!(o.witness.as_ref().is_some_and(|w| !w.validated), "{o:#?}");
                assert!(o.empirical.is_none());
            }
            let d = get(&r, "domain_sat");
            if legal {
                assert_eq!(d.status, Status::Proved, "{name}: {d:#?}");
            } else if a == b {
                assert_eq!(d.status, Status::Unknown, "{name}: {d:#?}");
                assert!(
                    d.reason
                        .as_ref()
                        .unwrap()
                        .contains("rejected by the domain guard")
                );
            }
        }
    }
}

/// The first model is enough when the minimizing query gives no answer, or is not asked.
#[test]
fn a_confirmed_model_survives_a_failed_minimization() {
    let s = scripted("violation", 9, 7, 7);
    let ir = build(
        "mode: preserve_selected\npreserve: [x]\nmapping: {y: {op: field, path: x}}\n",
        vec![f("x", int(0, 10))],
        vec![f("y", int(0, 3))],
    );
    for minimize in [true, false] {
        let mut v = Verifier::new(Some(&s.1));
        v.minimize = minimize;
        v.samples = 0;
        let r = v.verify(&ir);
        let o = get(&r, "target_validity");
        assert_eq!(o.status, Status::Counterexample, "{o:#?}");
        let w = o.witness.as_ref().unwrap();
        assert!(w.validated);
        assert_eq!(w.inputs, [json!({"x": 7})]);
        assert_eq!(w.observed, json!({"y": 7}));
        assert_eq!(r.verdict, "rejected");
    }
}

// --- resource limits and reporting -------------------------------------------------------

#[test]
fn exhausted_budgets_are_unknown_never_proved() {
    let s = solver();
    let ir = bijection();
    let mut v = Verifier::new(Some(&s));
    v.samples = 20;
    v.profile.max_obligations = 2;
    let r = v.verify(&ir);
    assert_eq!(get(&r, "totality").status, Status::Proved);
    for id in ["target_validity", "collision:x", "roundtrip_left"] {
        unknown(&r, id, "obligation limit of the proof profile");
        assert_eq!(
            get(&r, id).empirical.as_ref().map(|e| e.status),
            Some(EmpiricalStatus::TestedPass)
        );
    }
    let mut v = Verifier::new(Some(&s));
    v.samples = 0;
    v.profile.total_budget_ms = 0;
    let r = v.verify(&ir);
    unknown(
        &r,
        "inverse_totality",
        "total verification budget exhausted",
    );
    assert_eq!(r.verdict, "inconclusive");
    let r = Verifier {
        samples: 20,
        ..Verifier::new(None)
    }
    .verify(&ir);
    unknown(&r, "totality", "no SMT solver available");
    assert_eq!((r.summary.proved, r.solver), (0, None));
}

#[test]
fn every_result_is_reported_in_order_with_its_exact_query() {
    let s = solver();
    let ir = bijection();
    let seen = Mutex::new(vec![]);
    let mut v = Verifier::new(Some(&s));
    v.keep_smt = true;
    v.on_result = Some(Box::new(|i, n, r: &ObligationResult| {
        seen.lock().unwrap().push((i, n, r.id.clone()));
    }));
    let r = v.verify(&ir);
    drop(v);
    assert_eq!(r.verdict, "verified", "{r:#?}");
    let ids = plan(std::slice::from_ref(&ir));
    let want: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (i, ids.len(), id.clone()))
        .collect();
    assert_eq!(*seen.lock().unwrap(), want);
    for o in &r.results {
        let smt = o.smt.as_ref().expect("the query is kept");
        assert_eq!(o.smt_digest.as_ref(), Some(&sha256(smt.as_bytes())));
    }
}

// --- schema constraints ------------------------------------------------------------------

#[test]
fn constrained_targets_are_proved_refuted_or_unknown() {
    let s = solver();
    let dec = |digits| Ty::Decimal {
        precision: 6,
        scale: 2,
        min: None,
        max: None,
        max_fraction_digits: digits,
    };
    let id = |max_len, pattern: Option<&str>| Ty::Identifier {
        namespace: "n".into(),
        max_len,
        pattern: pattern.map(String::from),
    };
    let ints = |unique| vec_of(int(0, 3), 0, Some(3), unique);
    let ok = Status::Proved;
    let bad = Status::Counterexample;
    for (name, src, tgt, want) in [
        ("same digits", dec(Some(1)), dec(Some(1)), ok),
        ("more digits", dec(None), dec(Some(1)), bad),
        ("unique items", ints(true), ints(true), ok),
        ("repeated items", ints(false), ints(true), bad),
        ("bounded identifier", id(Some(4), None), id(None, None), ok),
        (
            "unbounded identifier",
            id(None, None),
            id(Some(4), None),
            bad,
        ),
        (
            "pattern on the source",
            text(Some(4), Some("[a-z]+")),
            text(Some(4), None),
            ok,
        ),
        (
            "identifier pattern",
            id(Some(4), Some("[a-z]+")),
            id(Some(4), None),
            ok,
        ),
        (
            "target pattern",
            text(Some(4), None),
            text(None, Some("[a-z]+")),
            Status::Unknown,
        ),
        (
            "target identifier pattern",
            id(None, None),
            id(None, Some("[0-9]+")),
            Status::Unknown,
        ),
    ] {
        let ir = build(
            "mode: preserve_selected\npreserve: [x]\nmapping: {y: {op: field, path: x}}\n",
            vec![f("x", src)],
            vec![f("y", tgt)],
        );
        let r = Verifier::new(Some(&s)).verify(&ir);
        let o = get(&r, "target_validity");
        assert_eq!(o.status, want, "{name}: {o:#?}");
        match want {
            Status::Counterexample => assert!(o.witness.as_ref().unwrap().validated, "{name}"),
            Status::Unknown => unknown(&r, "target_validity", "outside the certified fragment"),
            _ => {}
        }
    }
}

#[test]
fn domains_that_cannot_be_modelled_or_sampled_are_unknown() {
    let s = solver();
    let map = "mode: preserve_selected\npreserve: [x]\nmapping: {y: {op: field, path: x}}\n";
    // More items than the proof profile unrolls.
    let nine = vec_of(Ty::Bool, 9, None, false);
    let ir = build(map, vec![f("x", nine.clone())], vec![f("y", nine)]);
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(r.summary.proved, 0);
    unknown(
        &r,
        "domain_sat",
        "minimum length exceeds the proof profile bound",
    );
    unknown(
        &r,
        "totality",
        "minimum length exceeds the proof profile bound",
    );
    // A pattern no generated example satisfies: no witness and no empirical claim.
    let code = text(None, Some("[A-Z]{3}#[0-9]{9}"));
    let ir = build(
        "mode: preserve_selected\npreserve: [x]\nmapping: {y: {op: concat, parts: [{op: field, path: x}]}}\n",
        vec![f("x", code)],
        vec![f("y", text(None, None))],
    );
    let mut v = Verifier::new(Some(&s));
    v.samples = 5;
    let r = v.verify(&ir);
    unknown(&r, "domain_sat", "rejected by the domain guard");
    unknown(&r, "totality", "'concat' is runtime-only");
    assert_eq!(get(&r, "totality").empirical, None);
    // A root type that is no value type names the document root.
    let mut ir = bijection();
    ir.source = Ty::Null;
    let r = Verifier::new(Some(&s)).verify(&ir);
    unknown(
        &r,
        "domain_sat",
        "outside the certified fragment at /: null-typed value",
    );
}

// --- empirical results -------------------------------------------------------------------

#[test]
fn runtime_only_collisions_are_found_by_testing() {
    let s = solver();
    let run = |cases: &str, preserve: &str| {
        let ir = build(
            &format!(
                "mode: preserve_selected\npreserve: [{preserve}]\nmapping:\n  y: {{op: to_string, value: {{op: map_enum, value: {{op: field, path: x}}, cases: {cases}}}}}\n"
            ),
            vec![f("x", en(&["a", "b", "c"]))],
            vec![f("y", text(None, None))],
        );
        Verifier::new(Some(&s)).verify(&ir)
    };
    let r = run("{a: p, b: p, c: q}", "x");
    unknown(&r, "collision:x", "'to_string' is runtime-only");
    let e = get(&r, "collision:x").empirical.as_ref().unwrap();
    assert_eq!(e.status, EmpiricalStatus::TestedFail);
    let w = e.witness.as_ref().unwrap();
    assert!(w.validated && w.inputs.len() == 2 && w.inputs[0] != w.inputs[1]);
    assert_eq!(w.observed, json!({"y": "p"}));
    assert_eq!(r.verdict, "rejected");
    // Distinct images, or an approved class for the merged values: nothing to report.
    for (cases, preserve) in [
        ("{a: p, b: q, c: r}", "x"),
        ("{a: p, b: p, c: q}", "{path: x, equiv: [[a, b]]}"),
    ] {
        let r = run(cases, preserve);
        let e = get(&r, "collision:x").empirical.as_ref().unwrap();
        assert_eq!(e.status, EmpiricalStatus::TestedPass, "{cases}");
        assert_eq!(r.verdict, "inconclusive");
    }
}

#[test]
fn runtime_only_inverses_are_tested_on_legal_views() {
    let s = solver();
    let inverse = "inverse:\n  id: {op: field, path: id}\n  n: {op: parse_int, value: {op: field, path: t}}\n";
    let forward = "mapping:\n  id: {op: field, path: id}\n  t: {op: to_string, value: {op: field, path: n}}\n";
    let view = || vec![f("id", int(0, 9)), f("t", text(Some(4), None))];
    let ir = build(
        &format!(
            "mode: lens\ncomplement: {{fields: [note], key: id}}\nlossPolicy: {{complement: enabled}}\n{forward}{inverse}  note: {{op: complement, path: note}}\n"
        ),
        vec![f("id", int(0, 9)), f("n", int(0, 999)), f("note", Ty::Bool)],
        view(),
    );
    let failed = |r: &Report, id: &str, inputs: usize| {
        unknown(r, id, "is runtime-only");
        let e = get(r, id).empirical.as_ref().unwrap();
        assert_eq!(e.status, EmpiricalStatus::TestedFail, "{id}");
        let w = e.witness.as_ref().unwrap();
        assert!(w.validated && w.inputs.len() == inputs, "{id}: {w:#?}");
    };
    let r = Verifier::new(Some(&s)).verify(&ir);
    // "007" is put as 7 and read back as "7"; most texts are no numbers at all.
    failed(&r, "lens_put_get", 2);
    failed(&r, "inverse_totality", 2);
    let e = get(&r, "lens_get_put").empirical.as_ref().unwrap();
    assert_eq!(e.status, EmpiricalStatus::TestedPass);

    let ir = build(
        &format!("mode: bijective\n{forward}{inverse}"),
        vec![f("id", int(0, 9)), f("n", int(0, 999))],
        view(),
    );
    let r = Verifier::new(Some(&s)).verify(&ir);
    failed(&r, "roundtrip_right", 1);
    failed(&r, "inverse_totality", 1);
}

// --- transforms from outside the compiler ------------------------------------------------

#[test]
fn laws_over_unmodelled_parts_are_unknown() {
    let s = solver();
    for side in ["source", "target"] {
        let mut ir = bijection();
        let ty = if side == "source" {
            &mut ir.source
        } else {
            &mut ir.target
        };
        let Ty::Record { fields, .. } = ty else {
            unreachable!()
        };
        fields.push(Field::new("extra", opaque(), false, false));
        let r = Verifier::new(Some(&s)).verify(&ir);
        for id in ["roundtrip_left", "roundtrip_right", "inverse_totality"] {
            unknown(&r, id, "opaque or unsupported part");
            assert!(get(&r, id).empirical.is_none());
        }
    }
    let mut ir = bijection();
    ir.inverse = None;
    let r = Verifier::new(Some(&s)).verify(&ir);
    unknown(&r, "roundtrip_left", "the mapping has no inverse");
    ir.inverse_unavailable = vec!["x".into()];
    let r = Verifier::new(Some(&s)).verify(&ir);
    unknown(
        &r,
        "roundtrip_left",
        "no inverse could be synthesized for: x",
    );
}

#[test]
fn complements_of_nested_paths_are_projected_exactly() {
    let s = solver();
    let pair = || rec(vec![f("a", int(0, 5)), f("b", int(0, 5))]);
    let mut ir = build(
        "mode: lens\ncomplement: {fields: [r], key: id}\nlossPolicy: {complement: enabled}\nmapping: {id: {op: field, path: id}}\n",
        vec![f("id", int(0, 5)), f("r", pair())],
        vec![f("id", int(0, 5))],
    );
    let laws = ["lens_get_put", "lens_put_get", "inverse_totality"];
    let statuses = |ir: &TransformIr| {
        let r = Verifier::new(Some(&s)).verify(ir);
        laws.map(|l| get(&r, l).status)
    };
    let c = |ir: &mut TransformIr, paths: &[&str]| {
        ir.complement.as_mut().unwrap().fields = paths.iter().map(|p| path_of(p)).collect();
    };
    assert_eq!(statuses(&ir), [Status::Proved; 3]);
    c(&mut ir, &["r.a", "r.b"]);
    assert_eq!(statuses(&ir), [Status::Proved; 3]);
    // Half of the record is not retained: put cannot restore the source.
    c(&mut ir, &["r.a"]);
    let got = statuses(&ir);
    assert_eq!(got[0], Status::Counterexample, "{got:?}");
    assert_eq!(got[2], Status::Counterexample, "{got:?}");
}

// --- compositions ------------------------------------------------------------------------

#[test]
fn chains_report_the_stage_that_refuses_a_value() {
    let step = |src: Ty, tgt: Ty| {
        build(
            "mode: preserve_selected\npreserve: [x]\nmapping: {x: {op: field, path: x}}\n",
            vec![f("x", src)],
            vec![f("x", tgt)],
        )
    };
    let chain = |mid: Ty, next: Ty| [step(int(0, 9), mid), step(next.clone(), next)];
    let x = |i| from_json_typed(&json!({"x": i}), &rec(vec![f("x", int(0, 9))]), "").unwrap();
    let stages = chain(int(0, 5), int(0, 9));
    assert_eq!(run_chain(&stages, &x(5)), Ok(x(5)));
    let e = run_chain(&stages, &x(6)).unwrap_err();
    assert_eq!(
        (e.code.as_str(), e.at.as_str()),
        ("E_TARGET_INVALID", "stage0:x")
    );
    let e = run_chain(&chain(int(0, 9), int(0, 5)), &x(6)).unwrap_err();
    assert_eq!((e.code.as_str(), e.at.as_str()), ("E_DOMAIN", "stage1:x"));
    assert_eq!(run_chain(&[], &x(6)), Ok(x(6)));

    let s = solver();
    let r = Verifier::new(Some(&s)).verify_chain(&stages);
    let o = get(&r, "totality");
    assert_eq!(o.status, Status::Counterexample, "{o:#?}");
    assert!(
        o.witness
            .as_ref()
            .unwrap()
            .explanation
            .contains("E_TARGET_INVALID")
    );
}

#[test]
fn the_laws_of_a_lens_hop_are_listed_as_unchecked() {
    let s = solver();
    let next = build(
        "mode: preserve_selected\npreserve: [id]\nmapping: {id: {op: field, path: id}}\n",
        vec![f("id", int(0, 10))],
        vec![f("id", int(0, 10))],
    );
    let r = Verifier::new(Some(&s)).verify_chain(&[lens(), next]);
    for law in ["lens_get_put", "lens_put_get", "inverse_totality"] {
        unknown(&r, &format!("{law}@stage0"), "hop 0 declares lens mode");
    }
}

/// Dates and timestamps are trusted by the encoding only when the previous hop typed them.
#[test]
fn temporal_fields_need_a_typed_handoff() {
    let s = solver();
    let step = |src: Ty, tgt: Ty| {
        build(
            "mode: preserve_selected\npreserve: [x]\nmapping: {x: {op: field, path: x}}\n",
            vec![f("x", src)],
            vec![f("x", tgt)],
        )
    };
    let dates = || vec_of(Ty::Date, 0, Some(2), false);
    let wrapped = |t: Ty| rec(vec![f("t", t)]);
    for (mid, next, typed) in [
        (Ty::Date, Ty::Date, true),
        (dates(), dates(), true),
        (wrapped(Ty::timestamp()), wrapped(Ty::timestamp()), true),
        (text(Some(10), None), Ty::Date, false),
        (wrapped(text(None, None)), wrapped(Ty::timestamp()), false),
        (Ty::Bool, dates(), false),
        (Ty::Bool, wrapped(dates()), false),
        (Ty::Bool, wrapped(Ty::Bool), true),
    ] {
        let stages = [step(mid.clone(), mid.clone()), step(next.clone(), next)];
        let mut v = Verifier::new(Some(&s));
        v.samples = 0;
        let r = v.verify_chain(&stages);
        let o = get(&r, "totality");
        let refused = o.reason.as_ref().is_some_and(|r| r.contains("hand-off"));
        assert_eq!(refused, !typed, "{mid:?}: {o:#?}");
        if refused {
            assert_eq!(o.status, Status::Unknown);
        }
    }
}

// --- the preserved projection ------------------------------------------------------------

#[test]
fn approved_equivalences_and_tolerances_are_applied_exactly() {
    let p = |equiv: Option<&[&[&str]]>, tolerance| PreserveIr {
        path: path_of("x"),
        equiv: equiv.map(|c| {
            c.iter()
                .map(|v| v.iter().map(|s| s.to_string()).collect())
                .collect()
        }),
        tolerance,
    };
    let wrap = |v: Value| Value::Rec([("x".to_string(), v)].into_iter().collect());
    let s = |t: &str| Value::Str(t.into());
    let d = |units, scale| Value::Dec { units, scale };
    let classes: Option<&[&[&str]]> = Some(&[&["a", "b"], &["c"]]);
    for (spec, a, b, same) in [
        (p(classes, None), s("a"), s("b"), true),
        (p(classes, None), s("a"), s("c"), false),
        (p(classes, None), s("a"), s("z"), false),
        (p(classes, None), s("z"), s("z"), true),
        (p(classes, None), s("a"), Value::Null, false),
        (p(None, Some((5, 2))), d(100, 2), d(105, 2), true),
        (p(None, Some((5, 2))), d(100, 2), d(1051, 3), false),
        (p(None, Some((5, 2))), Value::Int(1), d(95, 2), true),
        (p(None, Some((5, 2))), Value::Null, d(95, 2), false),
        (p(None, Some((5, 2))), Value::Null, Value::Null, true),
        (p(None, None), d(10, 1), Value::Int(1), true),
        (p(None, None), Value::Missing, Value::Null, false),
        // Beyond exact arithmetic the tolerance is not applied: only equal values are equal.
        (
            p(None, Some((1, 36))),
            Value::Int(i128::MAX),
            Value::Int(5),
            false,
        ),
        (
            p(None, Some((1, 36))),
            Value::Int(i128::MAX),
            Value::Int(i128::MAX),
            true,
        ),
    ] {
        assert_eq!(
            proj_eq(&spec, &wrap(a.clone()), &wrap(b.clone())),
            same,
            "{a:?} {b:?}"
        );
        assert_eq!(
            proj_eq(&spec, &wrap(b.clone()), &wrap(a.clone())),
            same,
            "{b:?} {a:?}"
        );
    }
}
