//! Soundness regressions: constructs the proof cannot model faithfully are never PROVED, and
//! laws a mode declares are never silently skipped (CL-FR-19..21, CL-FR-25, CL-T-22).
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_verify::{Profile, Report, Solver, Status, Verifier};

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

fn schema(name: &str, fields: Vec<Field>) -> SchemaIr {
    schema_with(name, fields, true)
}

fn int(min: i64, max: i64) -> Ty {
    Ty::Int {
        min: Some(min),
        max: Some(max),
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

fn req(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, true, false)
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

fn head(src: &str, tgt: &str, mode: &str) -> String {
    format!(
        "apiVersion: contractlens.io/v1\nsource: {src}#Order\ntarget: {tgt}#Order\nmode: {mode}\n"
    )
}

fn status(r: &Report, id: &str) -> Status {
    r.result(id)
        .unwrap_or_else(|| panic!("no obligation {id}: {:#?}", r.results))
        .status
}

fn assert_never_proved_unscoped(r: &Report) {
    assert_ne!(r.verdict, "verified", "{r:#?}");
}

/// `if`/`coalesce` over branches of different scales rescale the chosen branch at runtime,
/// which overflows for large integers: totality must not be PROVED.
#[test]
fn mixed_scale_branches_keep_their_overflow_check() {
    let s = solver();
    let src = schema(
        "ms",
        vec![
            req("x", Ty::int()),
            req("d", dec(15, 2)),
            req("flag", Ty::Bool),
            Field::new("n", Ty::int(), true, true),
        ],
    );
    let tgt = schema("mt", vec![req("y", Ty::Bool)]);
    for expr in [
        "{op: if, cond: {op: field, path: flag}, then: {op: field, path: x}, else: {op: field, path: d}}",
        "{op: coalesce, value: {op: field, path: n}, on_null: {op: field, path: d}}",
    ] {
        let y = format!(
            "{}lossPolicy: {{allow: [x, d, flag, n]}}\nmapping:\n  y: {{op: ge, a: {expr}, b: {{op: lit, value: 0}}}}\n",
            head("ms", "mt", "explicit_loss")
        );
        let ir = build(&y, &src, &tgt);
        let r = Verifier::new(Some(&s)).verify(&ir);
        let t = r.result("totality").unwrap();
        assert_eq!(t.status, Status::Counterexample, "{expr}: {t:#?}");
        let w = t.witness.as_ref().unwrap();
        assert!(w.validated);
        assert_eq!(w.observed["error"]["code"], "E_OVERFLOW", "{w:#?}");
        assert_eq!(r.verdict, "rejected");
    }
}

/// A preserved field the proof does not model (opaque schema construct) is UNKNOWN, never a
/// vacuous PROVED, even when the mapping drops it.
#[test]
fn opaque_preserved_fields_are_unknown() {
    let s = solver();
    let src = schema(
        "os",
        vec![
            req("x", int(0, 10)),
            req(
                "meta",
                Ty::Opaque {
                    reason: "oneOf".into(),
                },
            ),
        ],
    );
    let tgt = schema("ot", vec![req("y", Ty::int())]);
    // The type checker rejects preserving an opaque field (POLICY_OPAQUE_FIELD) ...
    let y = format!(
        "{}preserve: [x, meta]\nmapping:\n  y: {{op: field, path: x}}\n",
        head("os", "ot", "preserve_selected")
    );
    let (spec, _) = parse_mapping(&y, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &src,
        target: &tgt,
    });
    assert!(
        ir.is_none() && d.iter().any(|x| x.code == "POLICY_OPAQUE_FIELD"),
        "{d:#?}"
    );
    // ... and the verifier still answers UNKNOWN for an IR that carries one anyway
    // (defence in depth: IR loaded from an older store or another producer).
    let y = format!(
        "{}preserve: [x]\nmapping:\n  y: {{op: field, path: x}}\n",
        head("os", "ot", "preserve_selected")
    );
    let mut ir = build(&y, &src, &tgt);
    let mut extra = ir.preserve[0].clone();
    extra.path = vec!["meta".into()];
    ir.preserve.push(extra);
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(status(&r, "collision:x"), Status::Proved);
    let m = r.result("collision:meta").unwrap();
    assert_eq!(m.status, Status::Unknown, "{m:#?}");
    assert!(m.reason.as_ref().unwrap().contains("opaque"), "{m:#?}");
    assert_eq!(r.verdict, "inconclusive");
}

/// A bijective mapping without an inverse has unchecked laws: never `verified`.
#[test]
fn bijective_without_inverse_is_not_verified() {
    let s = solver();
    let src = schema("ns", vec![req("x", int(0, 10))]);
    let tgt = schema("nt", vec![req("y", Ty::int())]);
    let y = format!(
        "{}mapping:\n  y: {{op: if, cond: {{op: lt, a: {{op: field, path: x}}, b: {{op: lit, value: 5}}}}, then: {{op: field, path: x}}, else: {{op: add, a: {{op: field, path: x}}, b: {{op: lit, value: 100}}}}}}\n",
        head("ns", "nt", "bijective")
    );
    let ir = build(&y, &src, &tgt);
    assert!(ir.inverse.is_none());
    let r = Verifier::new(Some(&s)).verify(&ir);
    for id in ["roundtrip_left", "roundtrip_right", "inverse_totality"] {
        let o = r.result(id).unwrap();
        assert_eq!(o.status, Status::Unknown, "{id}: {o:#?}");
        assert!(o.reason.as_ref().unwrap().contains("inverse"), "{o:#?}");
    }
    assert_eq!(r.verdict, "inconclusive");
}

/// f(g(y)) = y only speaks about the y that g accepts: a mapping that is not onto the target
/// domain is not a bijection and is rejected with a validated witness.
#[test]
fn bijection_must_be_onto_the_target_domain() {
    let s = solver();
    let src = schema("ss", vec![req("x", int(0, 10))]);
    let tgt = schema("st", vec![req("y", Ty::int())]);
    let y = format!(
        "{}mapping:\n  y: {{op: field, path: x}}\ninverse:\n  x: {{op: field, path: y}}\n",
        head("ss", "st", "bijective")
    );
    let ir = build(&y, &src, &tgt);
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(status(&r, "roundtrip_left"), Status::Proved);
    assert_eq!(status(&r, "roundtrip_right"), Status::Proved);
    let t = r.result("inverse_totality").unwrap();
    assert_eq!(t.status, Status::Counterexample, "{t:#?}");
    let w = t.witness.as_ref().unwrap();
    assert!(w.validated);
    let yv = w.inputs[0]["y"].as_i64().unwrap();
    assert!(!(0..=10).contains(&yv), "{w:#?}");
    assert_eq!(r.verdict, "rejected");

    // Same domains on both sides: onto, so every law holds.
    let tgt = schema("st2", vec![req("y", int(0, 10))]);
    let ir = build(&y.replace("st#Order", "st2#Order"), &src, &tgt);
    let r = Verifier::new(Some(&s)).verify(&ir);
    for x in &r.results {
        assert_eq!(x.status, Status::Proved, "{x:#?}");
    }
    assert_eq!(r.verdict, "verified");
}

/// Hand-off into a closed record of the next stage rejects unknown keys at runtime.
#[test]
fn chain_handoff_respects_closed_records() {
    let s = solver();
    let v = schema("v", vec![req("x", int(0, 10))]);
    let a = schema_with(
        "a",
        vec![req("y", Ty::int()), req("extra", Ty::int())],
        false,
    );
    let b = schema("b", vec![req("y", Ty::int())]);
    let c = schema("c", vec![req("z", Ty::int())]);
    let s1 = build(
        &format!(
            "{}preserve: [x]\nmapping:\n  y: {{op: field, path: x}}\n  extra: {{op: field, path: x}}\n",
            head("v", "a", "preserve_selected")
        ),
        &v,
        &a,
    );
    let s2 = build(
        &format!(
            "{}preserve: [y]\nmapping:\n  z: {{op: field, path: y}}\n",
            head("b", "c", "preserve_selected")
        ),
        &b,
        &c,
    );
    let r = Verifier::new(Some(&s)).verify_chain(&[s1.clone(), s2.clone()]);
    let t = r.result("totality").unwrap();
    assert_eq!(t.status, Status::Counterexample, "{t:#?}");
    assert!(t.witness.as_ref().unwrap().validated);
    assert_eq!(r.verdict, "rejected");
    // An open next stage accepts the extra key.
    let b_open = schema_with("b", vec![req("y", Ty::int())], false);
    let s2 = build(
        &format!(
            "{}preserve: [y]\nmapping:\n  z: {{op: field, path: y}}\n",
            head("b", "c", "preserve_selected")
        ),
        &b_open,
        &c,
    );
    let r = Verifier::new(Some(&s)).verify_chain(&[s1, s2]);
    assert_eq!(status(&r, "totality"), Status::Proved);
}

/// Later hops' preserved paths are checked end to end, the loss path is reported, and the
/// inverse laws of a composition are listed (UNKNOWN) instead of silently left out.
#[test]
fn composition_checks_every_hop() {
    let s = solver();
    let p = schema("p", vec![req("a", int(0, 5)), req("k", en(&["x", "y"]))]);
    let q = schema("q", vec![req("b", int(0, 5)), req("k", en(&["X", "Y"]))]);
    let r_ = schema("r", vec![req("c", int(0, 5)), req("k", en(&["Z"]))]);
    let pq = build(
        &format!(
            "{}mapping:\n  b: {{op: field, path: a}}\n  k: {{op: map_enum, value: {{op: field, path: k}}, cases: {{x: X, y: Y}}}}\n",
            head("p", "q", "bijective")
        ),
        &p,
        &q,
    );
    // Hop 2 declares `k` preserved but collapses it.
    let qr = build(
        &format!(
            "{}preserve: [b, k]\nmapping:\n  c: {{op: field, path: b}}\n  k: {{op: map_enum, value: {{op: field, path: k}}, cases: {{X: Z, Y: Z}}}}\n",
            head("q", "r", "preserve_selected")
        ),
        &q,
        &r_,
    );
    let rep = Verifier::new(Some(&s)).verify_chain(&[pq.clone(), qr]);
    assert_eq!(status(&rep, "collision:a"), Status::Proved);
    assert_eq!(status(&rep, "collision@stage1:b"), Status::Proved);
    let k = rep.result("collision@stage1:k").unwrap();
    assert_eq!(k.status, Status::Counterexample, "{k:#?}");
    assert!(k.witness.as_ref().unwrap().validated);
    let c0 = rep.result("collision:k").unwrap();
    assert_eq!(c0.status, Status::Counterexample, "{c0:#?}");
    let why = &c0.witness.as_ref().unwrap().explanation;
    assert!(why.contains("first lost at hop 2 of 2"), "{why}");
    assert_eq!(rep.verdict, "rejected");

    // Two bijections: the composition's laws are not encoded, so the verdict is not verified.
    let qp = build(
        &format!(
            "{}mapping:\n  a: {{op: field, path: b}}\n  k: {{op: map_enum, value: {{op: field, path: k}}, cases: {{X: x, Y: y}}}}\n",
            head("q", "p", "bijective")
        ),
        &q,
        &p,
    );
    let rep = Verifier::new(Some(&s)).verify_chain(&[pq, qp]);
    for id in ["roundtrip_left", "roundtrip_right"] {
        let o = rep.result(id).unwrap();
        assert_eq!(o.status, Status::Unknown, "{o:#?}");
        assert!(o.empirical.is_none());
    }
    assert_eq!(status(&rep, "collision:a"), Status::Proved);
    assert_eq!(status(&rep, "collision@stage1:b"), Status::Proved);
    assert_eq!(rep.verdict, "inconclusive");
}

fn en(vs: &[&str]) -> Ty {
    Ty::Enum {
        values: vs.iter().map(|s| s.to_string()).collect(),
    }
}

/// Proofs that rely on a narrowing of the domain by the proof profile do not cover the general
/// contract: the verdict says so instead of `verified` (spec §8.2).
#[test]
fn narrowed_profile_scope_is_not_verified() {
    let s = solver();
    let vec_of = |max: Option<u32>| Ty::Vector {
        item: Box::new(Ty::int()),
        min_len: 0,
        max_len: max,
        unique: false,
    };
    let tgt = schema("nt", vec![req("v", vec_of(Some(8)))]);
    let y = format!(
        "{}lossPolicy: {{allow: [items]}}\nmapping:\n  v: {{op: field, path: items}}\n",
        head("ns", "nt", "explicit_loss")
    );
    // Unbounded source list: within the default profile (8 items) everything holds.
    let src = schema("ns", vec![req("items", vec_of(None))]);
    let ir = build(&y, &src, &tgt);
    let r = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(status(&r, "target_validity"), Status::Proved);
    assert!(!r.narrowed_scope.is_empty(), "{r:#?}");
    assert_eq!(r.verdict, "inconclusive");
    // A wider profile finds the nine-item list.
    let mut v = Verifier::new(Some(&s));
    v.profile = Profile {
        max_vector_items: 12,
        ..Profile::default()
    };
    let r = v.verify(&ir);
    let t = r.result("target_validity").unwrap();
    assert_eq!(t.status, Status::Counterexample, "{t:#?}");
    // A source bound within the profile is no narrowing.
    let src = schema("ns", vec![req("items", vec_of(Some(8)))]);
    let r = Verifier::new(Some(&s)).verify(&build(&y, &src, &tgt));
    assert!(r.narrowed_scope.is_empty(), "{r:#?}");
    assert_eq!(r.verdict, "verified");
}

/// Timestamps are not narrowed to the canonical 20-character form: non-canonical legal forms
/// are part of the domain and produce validated counterexamples.
#[test]
fn timestamps_are_not_narrowed_to_canonical_form() {
    let s = solver();
    let src = schema("ts", vec![req("t", Ty::timestamp())]);
    let tgt = schema(
        "tt",
        vec![req(
            "s",
            Ty::String {
                min_len: 0,
                max_len: Some(20),
                pattern: None,
                format: None,
                charset: None,
            },
        )],
    );
    let y = format!(
        "{}lossPolicy: {{allow: [t]}}\nmapping:\n  s: {{op: field, path: t}}\n",
        head("ts", "tt", "explicit_loss")
    );
    let ir = build(&y, &src, &tgt);
    let r = Verifier::new(Some(&s)).verify(&ir);
    let t = r.result("target_validity").unwrap();
    assert_eq!(t.status, Status::Counterexample, "{t:#?}");
    let w = t.witness.as_ref().unwrap();
    assert!(w.validated);
    assert!(w.inputs[0]["t"].as_str().unwrap().len() > 20, "{w:#?}");
    assert!(r.narrowed_scope.is_empty());
    assert_eq!(r.verdict, "rejected");
}

/// CL-T-22: a solver that times out, answers `unknown`, errors, crashes or prints garbage
/// never yields PROVED, and the verdict is inconclusive.
#[cfg(unix)]
#[test]
fn solver_timeout_or_unknown_is_never_proved() {
    use contractlens_verify::solver::Backend;
    use std::os::unix::fs::PermissionsExt;
    let src = schema("us", vec![req("x", int(0, 10))]);
    let tgt = schema("ut", vec![req("y", int(0, 10))]);
    let y = format!(
        "{}mapping:\n  y: {{op: field, path: x}}\ninverse:\n  x: {{op: field, path: y}}\n",
        head("us", "ut", "bijective")
    );
    let ir = build(&y, &src, &tgt);
    // Sanity: the real solver proves everything.
    assert_eq!(
        Verifier::new(Some(&solver())).verify(&ir).verdict,
        "verified"
    );
    let dir = std::env::temp_dir().join(format!("cl-fake-solver-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, answer) in [
        ("unknown", "echo unknown"),
        ("timeout", "echo timeout"),
        ("error", "echo '(error \"out of memory\")'"),
        ("crash", "kill -9 $$"),
        ("garbage", "echo proved"),
        ("bad-model", "echo sat; echo '((v0'"),
    ] {
        let path = dir.join(format!("z3-{name}"));
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'Z3 version 4.13.3 - 64 bit'; exit 0; fi\ncat >/dev/null\n{answer}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fake = Solver::new(Backend::Binary(path.to_string_lossy().into_owned())).unwrap();
        let mut v = Verifier::new(Some(&fake));
        v.samples = 0;
        let r = v.verify(&ir);
        for o in &r.results {
            assert_ne!(o.status, Status::Proved, "{name}: {o:#?}");
            assert_ne!(o.status, Status::Counterexample, "{name}: {o:#?}");
        }
        assert_eq!(r.summary.proved, 0, "{name}");
        assert_eq!(r.verdict, "inconclusive", "{name}");
        assert_never_proved_unscoped(&r);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A target constraint the importer could not model (here a UNIQUE-like keyword) is not part of
/// the encoded target validity: `target_validity` must not be PROVED while it may be violated.
#[test]
fn unmodeled_target_constraints_keep_target_validity_unknown() {
    let s = solver();
    let p = schema("p", vec![req("a", int(0, 5))]);
    let mut q = schema("q", vec![req("b", int(0, 5))]);
    let y = format!(
        "{}mapping:\n  b: {{op: field, path: a}}\n",
        head("p", "q", "preserve_selected")
    );
    let rep = Verifier::new(Some(&s)).verify(&build(&y, &p, &q));
    assert_eq!(status(&rep, "target_validity"), Status::Proved);
    assert_eq!(rep.verdict, "verified");

    q.unsupported
        .push(contractlens_core::schema::OpaqueConstraint {
            path: "/properties/b".into(),
            keyword: "x-unique".into(),
            value: serde_json::json!(true),
            reason: "keyword not modeled; retained".into(),
        });
    let ir = build(&y, &p, &q);
    let rep = Verifier::new(Some(&s)).verify(&ir);
    let t = rep.result("target_validity").unwrap();
    assert_eq!(t.status, Status::Unknown, "{t:#?}");
    let why = t.reason.as_deref().unwrap();
    assert!(
        why.contains("x-unique") && why.contains("/properties/b"),
        "{why}"
    );
    assert_eq!(status(&rep, "totality"), Status::Proved);
    assert_never_proved_unscoped(&rep);

    // A constraint known to be on the source side stays a sound over-approximation.
    let mut src_side = ir.clone();
    for a in &mut src_side.assumptions {
        if let Some(rest) = a.strip_prefix("target unmodeled constraint") {
            *a = format!("source unmodeled constraint{rest}");
        }
    }
    let rep = Verifier::new(Some(&s)).verify(&src_side);
    assert_eq!(status(&rep, "target_validity"), Status::Proved);
    assert_eq!(rep.verdict, "verified");
}

/// A mixed chain lists the laws every invertible hop declares (UNKNOWN, not checked end to
/// end) instead of silently leaving them out.
#[test]
fn mixed_composition_lists_every_hop_law() {
    let s = solver();
    let p = schema("p", vec![req("a", int(0, 5))]);
    let q = schema("q", vec![req("b", int(0, 5))]);
    let r_ = schema("r", vec![req("c", int(0, 5))]);
    let pq = build(
        &format!(
            "{}mapping:\n  b: {{op: field, path: a}}\n",
            head("p", "q", "bijective")
        ),
        &p,
        &q,
    );
    let qr = build(
        &format!(
            "{}preserve: [b]\nmapping:\n  c: {{op: field, path: b}}\n",
            head("q", "r", "preserve_selected")
        ),
        &q,
        &r_,
    );
    let rp = build(
        &format!(
            "{}mapping:\n  a: {{op: field, path: c}}\n",
            head("r", "p", "bijective")
        ),
        &r_,
        &p,
    );
    for (chain, k) in [(vec![pq.clone(), qr.clone()], 0), (vec![qr, rp], 1)] {
        let plan = contractlens_verify::plan(&chain);
        let rep = Verifier::new(Some(&s)).verify_chain(&chain);
        for law in ["roundtrip_left", "roundtrip_right", "inverse_totality"] {
            let id = format!("{law}@stage{k}");
            assert!(plan.contains(&id), "{plan:?}");
            let o = rep.result(&id).unwrap_or_else(|| panic!("{id}: {rep:#?}"));
            assert_eq!(o.status, Status::Unknown, "{o:#?}");
            assert_eq!(o.kind, law);
            assert!(o.empirical.is_none());
            assert!(
                o.reason.as_deref().unwrap().contains("composition"),
                "{o:#?}"
            );
            assert!(rep.result(law).is_none());
        }
        assert_eq!(rep.verdict, "inconclusive");
    }
}

/// Backward and put produce source values: an unmodeled *source* constraint keeps
/// `inverse_totality` from being PROVED, while forward target validity is unaffected.
#[test]
fn unmodeled_source_constraints_keep_inverse_totality_unknown() {
    let s = solver();
    let mut p = schema("p", vec![req("a", int(0, 5))]);
    let q = schema("q", vec![req("b", int(0, 5))]);
    let y = format!(
        "{}mapping:\n  b: {{op: field, path: a}}\n",
        head("p", "q", "bijective")
    );
    let ir = build(&y, &p, &q);
    assert!(ir.inverse.is_some());
    let rep = Verifier::new(Some(&s)).verify(&ir);
    assert_eq!(status(&rep, "inverse_totality"), Status::Proved);

    p.unsupported
        .push(contractlens_core::schema::OpaqueConstraint {
            path: "/properties/a".into(),
            keyword: "x-unique".into(),
            value: serde_json::json!(true),
            reason: "keyword not modeled; retained".into(),
        });
    let rep = Verifier::new(Some(&s)).verify(&build(&y, &p, &q));
    let inv = rep.result("inverse_totality").unwrap();
    assert_eq!(inv.status, Status::Unknown, "{inv:#?}");
    assert!(
        inv.reason
            .as_deref()
            .unwrap()
            .contains("source has constraints")
    );
    assert_eq!(status(&rep, "target_validity"), Status::Proved);
    assert_never_proved_unscoped(&rep);
}

/// An open intermediate record may carry a key it does not declare; a temporal field of the
/// next source fed from it is not known to hold a timestamp, so totality is never PROVED.
#[test]
fn chain_handoff_through_open_record_into_timestamp_is_not_proved() {
    let s = solver();
    let open = |fields| Ty::Record {
        fields,
        closed: false,
    };
    let v = schema("v", vec![req("x", Ty::string())]);
    let a = schema("a", vec![req("r", open(vec![]))]);
    let b = schema(
        "b",
        vec![req(
            "r",
            open(vec![Field::new("t", Ty::timestamp(), false, false)]),
        )],
    );
    let c = schema("c", vec![req("z", Ty::Bool)]);
    let s1 = build(
        &format!(
            "{}preserve: [x]\nmapping:\n  r: {{op: record, fields: {{t: {{op: field, path: x}}}}}}\n",
            head("v", "a", "preserve_selected")
        ),
        &v,
        &a,
    );
    let s2 = build(
        &format!(
            "{}lossPolicy: {{allow: [r]}}\nmapping:\n  z: {{op: lit, value: true}}\n",
            head("b", "c", "explicit_loss")
        ),
        &b,
        &c,
    );
    let r = Verifier::new(Some(&s)).verify_chain(&[s1, s2]);
    assert_ne!(status(&r, "totality"), Status::Proved, "{r:#?}");
    assert_never_proved_unscoped(&r);
}
