//! Proofs over tagged unions, `lookup` and nullable items (CL-FR-19, CL-FR-20, CL-FR-21,
//! CL-T-19): the encoding agrees with the interpreter, wrong mappings get validated
//! counterexamples, and what the encoding does not model is UNKNOWN, never PROVED.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::{check_value, from_json_typed};
use contractlens_verify::sample::{Gen, Rng};
use contractlens_verify::{EmpiricalStatus, Report, Solver, Status, Verifier, conformance};
use serde_json::{Value as J, json};

fn solver() -> Solver {
    Solver::from_env()
        .expect("a z3 solver is required for verifier tests (set CONTRACTLENS_SOLVER)")
}

fn ty(j: J) -> Ty {
    serde_json::from_value(j).expect("type")
}

fn req(name: &str, t: J) -> Field {
    Field::new(name, ty(t), true, false)
}

fn opt(name: &str, t: J) -> Field {
    Field::new(name, ty(t), false, true)
}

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

fn build(mode: &str, body: &str, s: &SchemaIr, t: &SchemaIr) -> TransformIr {
    let y = format!(
        "apiVersion: contractlens.io/v1\nsource: {}#E\ntarget: {}#E\nmode: {mode}\n{body}",
        s.name, t.name
    );
    let (spec, _) = parse_mapping(&y, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    });
    ir.unwrap_or_else(|| panic!("{y}\n{d:#?}"))
}

fn verify(ir: &TransformIr) -> Report {
    Verifier::new(Some(&solver())).verify(ir)
}

fn status(r: &Report, id: &str) -> Status {
    r.result(id)
        .unwrap_or_else(|| panic!("no obligation {id}: {:#?}", r.results))
        .status
}

/// A counterexample of `id` that the interpreter reproduced, with its inputs.
fn counterexample(r: &Report, id: &str) -> Vec<J> {
    let o = r.result(id).expect(id);
    assert_eq!(o.status, Status::Counterexample, "{o:#?}");
    let w = o.witness.as_ref().expect("witness");
    assert!(w.validated, "{o:#?}");
    w.inputs.clone()
}

fn f(name: &str, t: J) -> J {
    json!({"name": name, "type": t, "required": true, "nullable": false})
}

fn rec(fields: Vec<J>) -> J {
    json!({"kind": "record", "closed": true, "fields": fields})
}

fn union(disc: &str, cases: Vec<(&str, J)>) -> J {
    let cases: Vec<J> = cases
        .into_iter()
        .map(|(t, r)| json!({"tag": t, "type": r}))
        .collect();
    json!({"kind": "tagged_union", "discriminator": disc, "cases": cases})
}

fn vec_of(item: J, max: u32) -> J {
    json!({"kind": "vector", "item": item, "maxLen": max})
}

fn dec(scale: u32) -> J {
    json!({"kind": "decimal", "precision": 18, "scale": scale})
}

fn int(min: i64, max: i64) -> J {
    json!({"kind": "int", "min": min, "max": max})
}

/// The same field name has a different type in each case.
fn payment() -> J {
    union(
        "kind",
        vec![
            (
                "card",
                rec(vec![
                    f("last4", json!({"kind": "string", "maxLen": 4})),
                    f(
                        "fee",
                        json!({"kind": "decimal", "precision": 3, "scale": 1}),
                    ),
                ]),
            ),
            (
                "cash",
                rec(vec![
                    f("fee", json!({"kind": "int"})),
                    json!({"name": "note", "type": int(0, 3), "required": false, "nullable": true}),
                ]),
            ),
            ("gift", rec(vec![])),
        ],
    )
}

fn conformance_source() -> SchemaIr {
    let item = rec(vec![
        json!({"name": "id", "type": int(0, 2), "required": false, "nullable": true}),
        f("name", json!({"kind": "string", "maxLen": 3})),
    ]);
    schema(
        "cs",
        vec![
            req("p", payment()),
            opt("q", payment()),
            req("ps", vec_of(payment(), 3)),
            req("items", vec_of(item, 3)),
            req("want", dec(1)),
            req(
                "ns",
                vec_of(json!({"kind": "nullable", "of": int(-1, 1)}), 3),
            ),
            req("big", json!({"kind": "int"})),
            req("d", dec(2)),
            req("b", json!({"kind": "bool"})),
        ],
    )
}

fn conformance_inputs() -> Vec<J> {
    let card = json!({"kind": "card", "last4": "ab", "fee": "0.5"});
    let cash = json!({"kind": "cash", "fee": 3});
    let rich = json!({"kind": "cash", "fee": i64::MAX, "note": null});
    let note = json!({"kind": "cash", "fee": -1, "note": 2});
    let gift = json!({"kind": "gift"});
    let p = [&card, &cash, &rich, &note, &gift];
    let q = [Some(&card), None, Some(&J::Null), Some(&note), Some(&gift)];
    let ps = [
        json!([]),
        json!([card, cash]),
        json!([gift, rich, card]),
        json!([note]),
    ];
    let it = |id: J, n: &str| json!({"id": id, "name": n});
    let items = [
        json!([]),
        json!([it(json!(1), "x"), it(json!(2), "y")]),
        json!([it(json!(1), "x"), it(json!(1), "y")]),
        json!([it(json!(0), "x"), it(J::Null, "y")]),
        json!([it(json!(0), "x"), {"name": "y"}]),
        json!([it(json!(0), "a"), it(json!(1), "b"), it(json!(2), "c")]),
    ];
    let want = ["1.0", "0.5", "2"];
    let ns = [
        json!([]),
        json!([null, 1]),
        json!([1, 0, -1]),
        json!([0, null]),
    ];
    let big = [0, i64::MAX, -5];
    (0..60usize)
        .map(|i| {
            let mut x = json!({
                "p": p[i % p.len()],
                "ps": ps[i % ps.len()],
                "items": items[i % items.len()],
                "want": want[(i / 6) % want.len()],
                "ns": ns[(i / 2) % ns.len()],
                "big": big[i % big.len()],
                "d": "0.25",
                "b": i % 2 == 0,
            });
            if let Some(q) = q[(i / 3) % q.len()] {
                x["q"] = q.clone();
            }
            x
        })
        .collect()
}

/// (name, target type, expression, whether some input must fail at runtime)
fn conformance_cases() -> Vec<(&'static str, J, String, bool)> {
    let fee = "{op: get, value: {op: item}, path: fee}";
    let renamed = union(
        "t",
        vec![
            ("C", rec(vec![f("n", json!({"kind": "string"}))])),
            ("X", rec(vec![f("n", json!({"kind": "int"}))])),
        ],
    );
    let on = |v: &str, cases: &str| format!("{{op: match_tag, value: {{op: {v}}}, {cases}}}");
    let lookup = |find: &str| {
        format!("{{op: lookup, value: {{op: field, path: items}}, key: id, find: {{op: {find}}}}}")
    };
    let item = rec(vec![
        json!({"name": "id", "type": {"kind": "int"}, "required": false, "nullable": true}),
        f("name", json!({"kind": "string"})),
    ]);
    let mixed = format!("cases: {{card: {fee}, cash: {fee}, gift: {{op: lit, value: 0}}}}");
    vec![
        (
            "copy",
            payment(),
            "{op: field, path: q}".into(),
            false,
        ),
        (
            "discriminator",
            json!({"kind": "string"}),
            "{op: field, path: q.kind}".into(),
            false,
        ),
        // The cases have different scales: the chosen one is rescaled with a checked overflow.
        (
            "match_mixed_scale",
            dec(1),
            on("field, path: p", &mixed),
            true,
        ),
        (
            "match_lifted",
            dec(1),
            on("field, path: q", &mixed),
            false,
        ),
        // Missing and null results of a case body.
        (
            "match_absent_body",
            json!({"kind": "int"}),
            on(
                "field, path: p",
                "cases: {cash: {op: get, value: {op: item}, path: note}}, default: {op: lit, value: 9}",
            ),
            false,
        ),
        // Only the active body may fail.
        (
            "match_partial_body",
            json!({"kind": "int"}),
            on(
                "field, path: p",
                "cases: {cash: {op: neg, value: {op: add, a: {op: get, value: {op: item}, path: fee}, b: {op: lit, value: 1}}}}, default: {op: lit, value: 1}",
            ),
            true,
        ),
        (
            "match_to_tagged",
            renamed,
            on(
                "field, path: q",
                "cases: {card: {op: tagged, discriminator: t, tag: C, fields: {n: {op: get, value: {op: item}, path: last4}}}}, default: {op: tagged, discriminator: t, tag: X, fields: {n: {op: lit, value: 1}}}",
            ),
            false,
        ),
        (
            "match_default_item",
            payment(),
            on(
                "field, path: p",
                "cases: {cash: {op: tagged, discriminator: kind, tag: gift, fields: {}}}, default: {op: item}",
            ),
            false,
        ),
        (
            "match_in_vmap",
            vec_of(dec(1), 3),
            format!(
                "{{op: vmap, value: {{op: field, path: ps}}, body: {}}}",
                on("item", &mixed)
            ),
            true,
        ),
        (
            "match_compare",
            json!({"kind": "bool"}),
            format!(
                "{{op: eq, a: {}, b: {{op: lit, value: 3}}}}",
                on("field, path: p", &mixed)
            ),
            true,
        ),
        ("lookup", item, lookup("field, path: want"), true),
        (
            "lookup_get",
            json!({"kind": "string"}),
            format!(
                "{{op: get, value: {}, path: name}}",
                lookup("field, path: want")
            ),
            true,
        ),
        (
            "lookup_absent_key",
            json!({"kind": "bool"}),
            format!(
                "{{op: is_missing, value: {}}}",
                lookup("get, value: {op: index, value: {op: field, path: items}, index: 0}, path: id")
            ),
            true,
        ),
        (
            "nullable_copy",
            vec_of(json!({"kind": "nullable", "of": {"kind": "int"}}), 3),
            "{op: field, path: ns}".into(),
            false,
        ),
        (
            "nullable_index",
            json!({"kind": "int"}),
            "{op: index, value: {op: field, path: ns}, index: 1}".into(),
            true,
        ),
        (
            "nullable_item",
            vec_of(json!({"kind": "int"}), 3),
            "{op: vmap, value: {op: field, path: ns}, body: {op: coalesce, value: {op: item}, on_null: {op: lit, value: 5}}}".into(),
            false,
        ),
        (
            "nullable_item_unguarded",
            vec_of(json!({"kind": "int"}), 3),
            "{op: vmap, value: {op: field, path: ns}, body: {op: neg, value: {op: item}}}".into(),
            true,
        ),
        // Decimals inside a vector or a merged record are rescaled with a checked overflow.
        (
            "vector_mixed_scale",
            vec_of(dec(2), 2),
            "{op: vector, items: [{op: field, path: big}, {op: field, path: d}]}".into(),
            true,
        ),
        (
            "if_record_mixed_scale",
            rec(vec![f("v", dec(2))]),
            "{op: if, cond: {op: field, path: b}, then: {op: record, fields: {v: {op: field, path: big}}}, else: {op: record, fields: {v: {op: field, path: d}}}}".into(),
            true,
        ),
    ]
}

#[test]
fn unions_lookup_and_nullable_items_conform_to_the_interpreter() {
    let solver = solver();
    let src = conformance_source();
    for (name, t, expr, fails) in conformance_cases() {
        let tgt = schema("ct", vec![opt("o", t)]);
        let body = format!(
            "lossPolicy: {{allow: [p, q, ps, items, want, ns, big, d, b]}}\nmapping:\n  o: {expr}\n"
        );
        let ir = build("explicit_loss", &body, &src, &tgt);
        let (mut good, mut bad) = (0, 0);
        for x in conformance_inputs() {
            let v = from_json_typed(&x, &src.entities["E"], "").unwrap_or_else(|e| panic!("{e:?}"));
            assert_eq!(
                conformance::agrees(std::slice::from_ref(&ir), &v, &solver),
                Ok(true),
                "case {name}, input {x}"
            );
            match contractlens_verify::run_chain(std::slice::from_ref(&ir), &v) {
                Ok(_) => good += 1,
                Err(_) => bad += 1,
            }
        }
        assert!(good > 0, "{name}: never succeeds");
        assert_eq!(bad > 0, fails, "{name}: {bad} failures");
    }
}

/// A union handed from one hop to the next conforms as well: the second guard rejects the case
/// its source does not have.
#[test]
fn union_handoff_conforms() {
    let solver = solver();
    let src = schema("cs", vec![req("p", payment())]);
    let mid = schema("cm", vec![req("p", payment())]);
    let fewer = union(
        "kind",
        vec![
            ("gift", rec(vec![])),
            ("cash", payment()["cases"][1]["type"].clone()),
        ],
    );
    let second = schema("cf", vec![req("p", fewer)]);
    let tgt = schema("ct", vec![req("k", json!({"kind": "string"}))]);
    let m1 = "mapping: {p: {op: field, path: p}}\n";
    let m2 = "mapping: {k: {op: field, path: p.kind}}\n";
    let stages = [
        build("preserve_selected", m1, &src, &mid),
        build("preserve_selected", m2, &second, &tgt),
    ];
    for x in [
        json!({"p": {"kind": "card", "last4": "ab", "fee": "0.5"}}),
        json!({"p": {"kind": "cash", "fee": 3, "note": null}}),
        json!({"p": {"kind": "gift"}}),
    ] {
        let v = from_json_typed(&x, &src.entities["E"], "").unwrap();
        assert_eq!(conformance::agrees(&stages, &v, &solver), Ok(true), "{x}");
    }
    let r = Verifier::new(Some(&solver)).verify_chain(&stages);
    let w = counterexample(&r, "totality");
    assert_eq!(w[0]["p"]["kind"], "card");
}

#[test]
fn correct_union_mappings_are_proved() {
    let src = schema("s", vec![req("p", payment())]);
    let r = verify(&build(
        "bijective",
        "mapping: {p: {op: field, path: p}}\n",
        &src,
        &schema("t", vec![req("p", payment())]),
    ));
    assert_eq!(r.verdict, "verified", "{r:#?}");

    // Renamed discriminator, tags and fields with a written inverse.
    let a = union(
        "k",
        vec![
            ("a", rec(vec![f("n", int(0, 9))])),
            ("b", rec(vec![f("s", json!({"kind": "string"}))])),
        ],
    );
    let b = union(
        "t",
        vec![
            ("A", rec(vec![f("m", int(0, 9))])),
            ("B", rec(vec![f("s", json!({"kind": "string"}))])),
        ],
    );
    let body = "mapping: {u: {op: match_tag, value: {op: field, path: u}, cases: {a: {op: tagged, discriminator: t, tag: A, fields: {m: {op: get, value: {op: item}, path: n}}}, b: {op: tagged, discriminator: t, tag: B, fields: {s: {op: get, value: {op: item}, path: s}}}}}}\ninverse: {u: {op: match_tag, value: {op: field, path: u}, cases: {A: {op: tagged, discriminator: k, tag: a, fields: {n: {op: get, value: {op: item}, path: m}}}, B: {op: tagged, discriminator: k, tag: b, fields: {s: {op: get, value: {op: item}, path: s}}}}}}\n";
    let (s, t) = (
        schema("s", vec![req("u", a)]),
        schema("t", vec![req("u", b)]),
    );
    let r = verify(&build("bijective", body, &s, &t));
    assert_eq!(r.verdict, "verified", "{r:#?}");
    assert_eq!(status(&r, "inverse_totality"), Status::Proved);

    // The same mapping with one case written back under the wrong tag is refuted.
    let wrong = body.replace(
        "tag: b, fields: {s: {op: get, value: {op: item}, path: s}}",
        "tag: a, fields: {n: {op: lit, value: 0}}",
    );
    assert_ne!(wrong, body);
    let r = verify(&build("bijective", &wrong, &s, &t));
    let w = counterexample(&r, "roundtrip_left");
    assert_eq!(w[0]["u"]["k"], "b");
}

#[test]
fn information_lost_in_one_case_is_a_validated_counterexample() {
    let src = schema("s", vec![req("p", payment())]);
    // Two tags collapse into one.
    let merged = union("t", vec![("C", rec(vec![])), ("O", rec(vec![]))]);
    let body = "preserve: [p]\nmapping: {p: {op: match_tag, value: {op: field, path: p}, cases: {card: {op: tagged, discriminator: t, tag: C, fields: {}}}, default: {op: tagged, discriminator: t, tag: O, fields: {}}}}\n";
    let r = verify(&build(
        "preserve_selected",
        body,
        &src,
        &schema("t", vec![req("p", merged)]),
    ));
    let w = counterexample(&r, "collision:p");
    assert_ne!(w[0]["p"], w[1]["p"]);
    assert_eq!(status(&r, "totality"), Status::Proved);
    assert_eq!(status(&r, "target_validity"), Status::Proved);

    // A target case that is stricter than the source case is violated by that case only.
    let mut strict = payment();
    strict["cases"][1]["type"]["fields"][0]["type"] = int(0, 100);
    let r = verify(&build(
        "preserve_selected",
        "preserve: [p]\nmapping: {p: {op: field, path: p}}\n",
        &src,
        &schema("t", vec![req("p", strict)]),
    ));
    let w = counterexample(&r, "target_validity");
    assert_eq!(w[0]["p"]["kind"], "cash");
    assert_eq!(status(&r, "collision:p"), Status::Proved);

    // The integer fee overflows the unified decimal type.
    let r = verify(&build(
        "preserve_selected",
        "preserve: [p]\nmapping: {o: {op: match_tag, value: {op: field, path: p}, cases: {card: {op: get, value: {op: item}, path: fee}, cash: {op: get, value: {op: item}, path: fee}, gift: {op: lit, value: 0}}}}\n",
        &src,
        &schema("t", vec![req("o", dec(1))]),
    ));
    let w = counterexample(&r, "totality");
    assert_eq!(w[0]["p"]["kind"], "cash");
}

/// Building a vector, or choosing between records, with parts of different decimal scales
/// rescales them at runtime: the overflow is part of totality.
#[test]
fn nested_mixed_scales_keep_their_overflow_check() {
    let src = schema(
        "s",
        vec![
            req("x", json!({"kind": "int"})),
            req("d", dec(2)),
            req("b", json!({"kind": "bool"})),
        ],
    );
    for (t, e) in [
        (
            vec_of(dec(2), 2),
            "{op: vector, items: [{op: field, path: x}, {op: field, path: d}]}",
        ),
        (
            rec(vec![f("v", dec(2))]),
            "{op: if, cond: {op: field, path: b}, then: {op: record, fields: {v: {op: field, path: x}}}, else: {op: record, fields: {v: {op: field, path: d}}}}",
        ),
    ] {
        let r = verify(&build(
            "preserve_selected",
            &format!("mapping: {{o: {e}}}\n"),
            &src,
            &schema("t", vec![req("o", t)]),
        ));
        counterexample(&r, "totality");
    }
}

#[test]
fn lookup_totality_depends_on_unique_keys() {
    let item = |unique: bool| {
        // `uniqueItems` over records of only the key makes the key unique.
        let mut fields = vec![f("id", int(0, 5))];
        if !unique {
            fields.push(f("n", int(0, 5)));
        }
        json!({"kind": "vector", "item": rec(fields), "maxLen": 4, "unique": true})
    };
    let body = "mapping: {found: {op: is_present, value: {op: lookup, value: {op: field, path: v}, key: id, find: {op: field, path: k}}}}\n";
    let tgt = schema("t", vec![req("found", json!({"kind": "bool"}))]);
    let src = |u: bool| schema("s", vec![req("v", item(u)), req("k", int(0, 5))]);
    let r = verify(&build("preserve_selected", body, &src(true), &tgt));
    assert_eq!(status(&r, "totality"), Status::Proved, "{r:#?}");
    let r = verify(&build("preserve_selected", body, &src(false), &tgt));
    let w = r.result("totality").unwrap().witness.clone().unwrap();
    counterexample(&r, "totality");
    assert_eq!(w.observed["error"]["code"], "E_JOIN_BOUND");
}

#[test]
fn what_the_encoding_does_not_model_is_unknown() {
    let unknown = |r: &Report, id: &str, why: &str| {
        let o = r.result(id).expect(id);
        assert_eq!(o.status, Status::Unknown, "{o:#?}");
        assert!(o.reason.as_deref().unwrap_or("").contains(why), "{o:#?}");
        assert_ne!(r.verdict, "verified");
    };
    let v = |n: &str| vec_of(rec(vec![f("id", int(0, 3)), f(n, int(0, 3))]), 3);
    // A join is runtime-only, with an empirical result next to it.
    let src = schema("s", vec![req("a", v("x")), req("b", v("y"))]);
    let body = "preserve: [a]\nmapping: {o: {op: len, value: {op: join, left: {op: field, path: a}, right: {op: field, path: b}, on: {left: id, right: id}, max_matches: 3, loss: only the count is kept}}}\n";
    let tgt = schema("t", vec![req("o", json!({"kind": "int"}))]);
    let r = verify(&build("preserve_selected", body, &src, &tgt));
    for id in ["totality", "target_validity", "collision:a"] {
        unknown(&r, id, "operation 'join' is runtime-only");
    }
    assert_eq!(
        r.result("collision:a")
            .unwrap()
            .empirical
            .as_ref()
            .unwrap()
            .status,
        EmpiricalStatus::TestedFail
    );

    // So is a join that only one case of a union uses.
    let u = union("k", vec![("a", rec(vec![])), ("b", rec(vec![]))]);
    let src = schema("s", vec![req("u", u), req("a", v("x")), req("b", v("y"))]);
    let one = "{op: len, value: {op: join, left: {op: field, path: a}, right: {op: field, path: b}, on: {left: id, right: id}, max_matches: 3, loss: x}}";
    let body = format!(
        "mapping: {{o: {{op: match_tag, value: {{op: field, path: u}}, cases: {{a: {{op: lit, value: 1}}, b: {one}}}}}}}\n"
    );
    let r = verify(&build("preserve_selected", &body, &src, &tgt));
    unknown(&r, "totality", "runtime-only");

    // A date in another time zone.
    let src = schema("s", vec![req("t", json!({"kind": "timestamp"}))]);
    let r = verify(&build(
        "preserve_selected",
        "mapping: {d: {op: ts_date, value: {op: field, path: t}, tz: '+02:00'}}\n",
        &src,
        &schema("t", vec![req("d", json!({"kind": "date"}))]),
    ));
    unknown(&r, "target_validity", "operation 'ts_date' is runtime-only");

    // Charsets and patterns of the target; the source side is only over-approximated.
    for kw in [json!({"charset": "[A-Z]"}), json!({"pattern": "[A-Z]*"})] {
        let mut t = json!({"kind": "string", "maxLen": 3});
        t.as_object_mut()
            .unwrap()
            .extend(kw.as_object().unwrap().clone());
        let src = schema("s", vec![req("c", t.clone())]);
        let m = "preserve: [c]\nmapping: {c: {op: field, path: c}}\n";
        let r = verify(&build(
            "preserve_selected",
            m,
            &src,
            &schema("t", vec![req("c", t)]),
        ));
        unknown(&r, "target_validity", "outside the certified fragment");
        let o = r.result("target_validity").unwrap();
        assert_eq!(
            o.empirical.as_ref().unwrap().status,
            EmpiricalStatus::TestedPass,
            "{o:#?}"
        );
        assert_eq!(status(&r, "collision:c"), Status::Unknown, "{r:#?}");
    }

    // A union with an unsupported part of one case.
    let mut p = payment();
    p["cases"][2]["type"]["fields"] = json!([f(
        "blob",
        json!({"kind": "opaque", "reason": "custom scalar"})
    )]);
    let y = "apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: preserve_selected\npreserve: [p]\nmapping: {p: {op: field, path: p}}\n";
    let (spec, _) = parse_mapping(y, &Limits::for_mappings()).unwrap();
    let s = schema("s", vec![req("p", p.clone())]);
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &schema("t", vec![req("p", p)]),
    });
    assert!(
        ir.is_none() && d.iter().any(|x| x.code == "POLICY_OPAQUE_FIELD"),
        "{d:#?}"
    );
}

#[test]
fn every_new_type_is_sampled_and_decoded_as_a_legal_value() {
    let ts = json!({"kind": "timestamp", "precision": 2, "offset": "utc"});
    let t = schema(
        "s",
        vec![
            req("p", payment()),
            req(
                "ns",
                vec_of(json!({"kind": "nullable", "of": int(0, 3)}), 4),
            ),
            req(
                "c",
                json!({"kind": "string", "minLen": 2, "maxLen": 5, "charset": "[A-F0-9]"}),
            ),
            req("t", ts.clone()),
        ],
    );
    let e = t.entities["E"].clone();
    let mut g = Gen {
        rng: Rng::new(11),
        literals: &[],
    };
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..300 {
        let v = g.sample(&e).expect("a legal sample");
        check_value(&v, &e, "").unwrap();
        let j = v.to_json();
        seen.insert(j["p"]["kind"].as_str().unwrap().to_string());
        if j["ns"].as_array().unwrap().contains(&J::Null) {
            seen.insert("null item".into());
        }
    }
    assert_eq!(seen.len(), 4, "{seen:?}");
    // Solver models of the domain decode to legal values too.
    let r = verify(&build(
        "preserve_selected",
        "mapping: {t: {op: field, path: t}}\n",
        &schema("s", vec![req("t", ts), req("p", payment())]),
        &schema(
            "t",
            vec![req("t", json!({"kind": "timestamp", "precision": 3}))],
        ),
    ));
    let d = r.result("domain_sat").unwrap();
    assert_eq!(d.status, Status::Proved, "{d:#?}");
    assert!(d.witness.as_ref().unwrap().validated);
    assert_eq!(status(&r, "target_validity"), Status::Proved);
}
