//! Tagged unions, keyed matching, time zone offsets, nullable items and string constraints of
//! the core language (CL-FR-07, CL-FR-11, CL-FR-12, CL-FR-13, CL-FR-15, CL-FR-18): what type
//! checks, what is refused, and the typed error of every runtime failure.
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::{MappingSpec, parse_mapping};
use contractlens_core::interp::{backward_json, forward_json, lens_get_json, lens_put_json};
use contractlens_core::ir::{Op, TransformIr};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::weakening::{self, WeakeningKind};
use serde_json::{Value as J, json};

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

fn spec(mode: &str, body: &str) -> MappingSpec {
    let y =
        format!("apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: {mode}\n{body}");
    parse_mapping(&y, &Limits::for_mappings())
        .unwrap_or_else(|d| panic!("{y}\n{d:?}"))
        .0
}

fn build(
    mode: &str,
    body: &str,
    s: &SchemaIr,
    t: &SchemaIr,
) -> (Option<TransformIr>, Vec<Diagnostic>) {
    compile(&CompileInput {
        spec: &spec(mode, body),
        source: s,
        target: t,
    })
}

fn ok(r: (Option<TransformIr>, Vec<Diagnostic>)) -> TransformIr {
    let ir = r.0.unwrap_or_else(|| panic!("{:#?}", r.1));
    ir.validate().expect("a compiled IR is valid");
    let text = serde_json::to_string(&ir).unwrap();
    assert_eq!(TransformIr::from_json_validated(&text).unwrap(), ir);
    ir
}

fn errors(r: &(Option<TransformIr>, Vec<Diagnostic>)) -> Vec<String> {
    r.1.iter()
        .filter(|x| x.severity == Severity::Error)
        .map(|x| x.code.clone())
        .collect()
}

/// `card {last4, fee: decimal(2)}`, `cash {fee: int}`.
fn payment() -> J {
    json!({"kind": "tagged_union", "discriminator": "kind", "cases": [
        {"tag": "card", "type": {"kind": "record", "closed": true, "fields": [
            {"name": "last4", "type": {"kind": "string", "maxLen": 4}, "required": true, "nullable": false},
            {"name": "fee", "type": {"kind": "decimal", "precision": 18, "scale": 2}, "required": true, "nullable": false}]}},
        {"tag": "cash", "type": {"kind": "record", "closed": true, "fields": [
            {"name": "fee", "type": {"kind": "int"}, "required": true, "nullable": false}]}}
    ]})
}

fn src() -> SchemaIr {
    schema("s", vec![req("pay", payment())])
}

fn code(ir: &TransformIr, x: J) -> String {
    match forward_json(ir, &x) {
        Ok(y) => panic!("{x} -> {y}"),
        Err(e) => e.code,
    }
}

// ---------------------------------------------------------------- tagged unions

#[test]
fn a_tagged_union_is_decoded_by_its_discriminator() {
    let t = schema("t", vec![req("pay", payment())]);
    let ir = ok(build(
        "preserve_selected",
        "preserve: [pay]\nmapping: {pay: {op: field, path: pay}}\n",
        &src(),
        &t,
    ));
    for x in [
        json!({"pay": {"kind": "card", "last4": "1234", "fee": 1.5}}),
        json!({"pay": {"kind": "cash", "fee": 3}}),
    ] {
        let y = forward_json(&ir, &x).unwrap();
        assert_eq!(y["pay"]["kind"], x["pay"]["kind"]);
        assert_eq!(forward_json(&ir, &y).unwrap(), y, "output is a legal value");
    }
    // Another tag, no tag, a tag of another type, a field of the other case: typed refusals.
    for bad in [
        json!({"pay": {"kind": "wire", "fee": 3}}),
        json!({"pay": {"fee": 3}}),
        json!({"pay": {"kind": 1, "fee": 3}}),
        json!({"pay": {"kind": null, "fee": 3}}),
        json!({"pay": {"kind": "cash", "fee": 3, "last4": "1234"}}),
        json!({"pay": {"kind": "card", "fee": 3}}),
        json!({"pay": "cash"}),
        json!({"pay": null}),
    ] {
        assert_eq!(code(&ir, bad.clone()), "E_DOMAIN", "{bad}");
    }
}

#[test]
fn match_tag_and_tagged_evaluate_the_active_case() {
    let out = json!({"kind": "tagged_union", "discriminator": "type", "cases": [
        {"tag": "CARD", "type": {"kind": "record", "closed": true, "fields": [
            {"name": "digits", "type": {"kind": "string"}, "required": true, "nullable": false}]}},
        {"tag": "CASH", "type": {"kind": "record", "closed": true, "fields": []}}
    ]});
    let t = schema(
        "t",
        vec![
            req(
                "fee",
                json!({"kind": "decimal", "precision": 18, "scale": 2}),
            ),
            req("how", out),
            req("kind", json!({"kind": "enum", "values": ["card", "cash"]})),
        ],
    );
    let ir = ok(build(
        "preserve_selected",
        r#"preserve: [pay]
mapping:
  fee:
    op: match_tag
    value: {op: field, path: pay}
    cases:
      card: {op: get, value: {op: item}, path: fee}
      cash: {op: get, value: {op: item}, path: fee}
  how:
    op: match_tag
    value: {op: field, path: pay}
    cases:
      card: {op: tagged, discriminator: type, tag: CARD, fields: {digits: {op: get, value: {op: item}, path: last4}}}
    default: {op: tagged, discriminator: type, tag: CASH, fields: {}}
  kind: {op: field, path: pay.kind}
"#,
        &src(),
        &t,
    ));
    let y = forward_json(
        &ir,
        &json!({"pay": {"kind": "card", "last4": "1234", "fee": "1.5"}}),
    )
    .unwrap();
    assert_eq!(
        y.to_string(),
        r#"{"fee":1.50,"how":{"digits":"1234","type":"CARD"},"kind":"card"}"#
    );
    let y = forward_json(&ir, &json!({"pay": {"kind": "cash", "fee": 3}})).unwrap();
    assert_eq!(
        y.to_string(),
        r#"{"fee":3.00,"how":{"type":"CASH"},"kind":"cash"}"#
    );
    // The integer fee of `cash` is brought to the unified decimal type with a checked rescale.
    assert_eq!(
        code(&ir, json!({"pay": {"kind": "cash", "fee": i64::MAX}})),
        "E_OVERFLOW"
    );
}

#[test]
fn unsafe_union_mappings_are_rejected() {
    let t = |f: J| schema("t", vec![req("o", f)]);
    let int = json!({"kind": "int"});
    let m = |e: &str| format!("mapping: {{o: {e}}}\n");
    let fee = "{op: get, value: {op: item}, path: fee}";
    for (body, target, want) in [
        // A missing case, an unknown case, a non-union operand, a case field read directly.
        (
            m(&format!(
                "{{op: match_tag, value: {{op: field, path: pay}}, cases: {{cash: {fee}}}}}"
            )),
            int.clone(),
            "TYPE_NON_EXHAUSTIVE",
        ),
        (
            m(&format!(
                "{{op: match_tag, value: {{op: field, path: pay}}, cases: {{wire: {fee}}}, default: {{op: lit, value: 1}}}}"
            )),
            int.clone(),
            "DSL_ENUM_CASE_UNKNOWN",
        ),
        (
            m("{op: match_tag, value: {op: lit, value: 1}, cases: {a: {op: lit, value: 1}}}"),
            int.clone(),
            "TYPE_MISMATCH",
        ),
        (
            m("{op: field, path: pay.fee}"),
            int.clone(),
            "TYPE_UNION_FIELD",
        ),
        // `item` of a case body does not have the other case's fields.
        (
            m(&format!(
                "{{op: match_tag, value: {{op: field, path: pay}}, cases: {{cash: {{op: get, value: {{op: item}}, path: last4}}, card: {fee}}}}}"
            )),
            int.clone(),
            "TYPE_UNKNOWN_FIELD",
        ),
        // Incompatible case results.
        (
            m(&format!(
                "{{op: match_tag, value: {{op: field, path: pay}}, cases: {{cash: {fee}, card: {{op: get, value: {{op: item}}, path: last4}}}}}}"
            )),
            int.clone(),
            "TYPE_MISMATCH",
        ),
        // A record is not a union, and a case the target does not have is refused.
        (
            m("{op: record, fields: {kind: {op: lit, value: cash}, fee: {op: lit, value: 1}}}"),
            payment(),
            "TYPE_INCOMPATIBLE",
        ),
        (
            m("{op: tagged, discriminator: kind, tag: wire, fields: {}}"),
            payment(),
            "TYPE_INCOMPATIBLE",
        ),
        (
            m("{op: tagged, discriminator: type, tag: cash, fields: {fee: {op: lit, value: 1}}}"),
            payment(),
            "TYPE_INCOMPATIBLE",
        ),
        (
            m("{op: tagged, discriminator: kind, tag: cash, fields: {}}"),
            payment(),
            "TYPE_INCOMPATIBLE",
        ),
        (
            m("{op: tagged, discriminator: kind, tag: cash, fields: {kind: {op: lit, value: 1}}}"),
            payment(),
            "DSL_TAGGED",
        ),
        (
            m("{op: to_string, value: {op: field, path: pay}}"),
            json!({"kind": "string"}),
            "TYPE_MISMATCH",
        ),
    ] {
        let r = build("preserve_selected", &body, &src(), &t(target));
        assert!(r.0.is_none(), "{body}");
        assert!(errors(&r).contains(&want.to_string()), "{body}: {:?}", r.1);
    }
}

#[test]
fn malformed_types_are_refused_not_approximated() {
    let union = |cases: J| json!({"kind": "tagged_union", "discriminator": "k", "cases": cases});
    let rec = |f: J| json!({"kind": "record", "closed": true, "fields": f});
    let t = schema("t", vec![req("o", json!({"kind": "int"}))]);
    for bad in [
        union(json!([])),
        union(json!([{"tag": "a", "type": rec(json!([]))}, {"tag": "a", "type": rec(json!([]))}])),
        union(json!([{"tag": "a", "type": {"kind": "int"}}])),
        union(
            json!([{"tag": "a", "type": rec(json!([{"name": "k", "type": {"kind": "int"}, "required": true, "nullable": false}]))}]),
        ),
        json!({"kind": "string", "pattern": "(?=x)y"}),
        json!({"kind": "string", "pattern": "\\p{L}+"}),
        json!({"kind": "string", "charset": "[a-z]+"}),
        json!({"kind": "timestamp", "precision": 10}),
        json!({"kind": "nullable", "of": {"kind": "int"}}),
    ] {
        let s = schema("s", vec![req("x", bad.clone())]);
        let r = build(
            "preserve_selected",
            "mapping: {o: {op: lit, value: 1}}\n",
            &s,
            &t,
        );
        assert!(
            r.0.is_none() && errors(&r).contains(&"SCHEMA_TYPE_INVALID".to_string()),
            "{bad}: {:?}",
            r.1
        );
    }
}

#[test]
fn policies_see_inside_union_cases() {
    let mut p = payment();
    p["cases"][0]["type"]["fields"][0]["annotations"] = json!({"pii": true});
    let s = schema(
        "s",
        vec![req("id", json!({"kind": "string"})), req("pay", p.clone())],
    );
    let t = schema("t", vec![req("id", json!({"kind": "string"}))]);
    let lens = |sensitive: bool| {
        format!(
            "complement: {{fields: [pay], key: id, ttlSeconds: 60, allowSensitive: {sensitive}}}\nlossPolicy: {{complement: enabled}}\nmapping: {{id: {{op: field, path: id}}}}\n"
        )
    };
    // PII inside a case of a retained union needs the explicit approval.
    let r = build("lens", &lens(false), &s, &t);
    assert!(errors(&r).contains(&"POLICY_COMPLEMENT_PII".to_string()));
    let ir = ok(build("lens", &lens(true), &s, &t));
    let x = json!({"id": "a", "pay": {"kind": "cash", "fee": 3}});
    let got = lens_get_json(&ir, &json!({"source": x, "version": 1, "createdAt": 0})).unwrap();
    let back = lens_put_json(
        &ir,
        &json!({"view": {"id": "a"}, "snapshot": got["snapshot"], "now": 1}),
    )
    .unwrap();
    assert_eq!(back, x, "the retained union is restored");

    // An open case record drops undeclared properties: reversible modes refuse it.
    p["cases"][1]["type"]["closed"] = json!(false);
    let s = schema("s", vec![req("pay", p)]);
    let r = build(
        "bijective",
        "mapping: {pay: {op: field, path: pay}}\n",
        &s,
        &schema("t", vec![req("pay", payment())]),
    );
    assert!(errors(&r).contains(&"POLICY_OPEN_RECORD".to_string()));
}

#[test]
fn units_are_checked_inside_union_cases() {
    let with_unit = |u: &str| {
        let mut p = payment();
        p["cases"][1]["type"]["fields"][0]["annotations"] = json!({"unit": u});
        p
    };
    let s = schema("s", vec![req("pay", with_unit("kg"))]);
    let t = schema("t", vec![req("pay", with_unit("g"))]);
    let rebuilt = "{op: match_tag, value: {op: field, path: pay}, cases: {cash: {op: tagged, discriminator: kind, tag: cash, fields: {fee: {op: get, value: {op: item}, path: fee}}}}, default: {op: item}}";
    for e in ["{op: field, path: pay}", rebuilt] {
        let r = build(
            "preserve_selected",
            &format!("mapping: {{pay: {e}}}\n"),
            &s,
            &t,
        );
        assert!(
            errors(&r).contains(&"TYPE_UNIT_MISMATCH".to_string()),
            "{e}: {:?}",
            r.1
        );
    }
}

#[test]
fn a_union_renaming_is_reversible_with_a_written_inverse() {
    let other = json!({"kind": "tagged_union", "discriminator": "t", "cases": [
        {"tag": "A", "type": {"kind": "record", "closed": true, "fields": [
            {"name": "n", "type": {"kind": "int"}, "required": true, "nullable": false}]}},
        {"tag": "B", "type": {"kind": "record", "closed": true, "fields": []}}
    ]});
    let mut small = other.clone();
    small["discriminator"] = json!("k");
    small["cases"][0]["tag"] = json!("a");
    small["cases"][1]["tag"] = json!("b");
    let conv = |d: &str, x: &str, a: &str, y: &str, b: &str| {
        format!(
            "{{op: match_tag, value: {{op: field, path: u}}, cases: {{{x}: {{op: tagged, discriminator: {d}, tag: {a}, fields: {{n: {{op: get, value: {{op: item}}, path: n}}}}}}, {y}: {{op: tagged, discriminator: {d}, tag: {b}, fields: {{}}}}}}}}"
        )
    };
    let body = format!(
        "mapping: {{u: {}}}\ninverse: {{u: {}}}\n",
        conv("t", "a", "A", "b", "B"),
        conv("k", "A", "a", "B", "b")
    );
    let ir = ok(build(
        "bijective",
        &body,
        &schema("s", vec![req("u", small)]),
        &schema("t", vec![req("u", other)]),
    ));
    for x in [json!({"u": {"k": "a", "n": 7}}), json!({"u": {"k": "b"}})] {
        let y = forward_json(&ir, &x).unwrap();
        assert_eq!(backward_json(&ir, &y, None).unwrap(), x);
    }
}

// ---------------------------------------------------------------- join and lookup

fn orders() -> SchemaIr {
    let line = json!({"kind": "record", "closed": true, "fields": [
        {"name": "sku", "type": {"kind": "string"}, "required": true, "nullable": false},
        {"name": "n", "type": {"kind": "int"}, "required": true, "nullable": false}]});
    let product = json!({"kind": "record", "closed": true, "fields": [
        {"name": "id", "type": {"kind": "string"}, "required": false, "nullable": true},
        {"name": "name", "type": {"kind": "string"}, "required": true, "nullable": false}]});
    schema(
        "s",
        vec![
            req("lines", json!({"kind": "vector", "item": line})),
            req("products", json!({"kind": "vector", "item": product})),
            opt("want", json!({"kind": "string"})),
        ],
    )
}

fn join(extra: &str) -> String {
    format!(
        "{{op: join, left: {{op: field, path: lines}}, right: {{op: field, path: products}}, on: {{left: sku, right: id}}, {extra}}}"
    )
}

#[test]
fn a_join_matches_in_order_within_its_declared_bound() {
    let t = schema(
        "t",
        vec![req(
            "rows",
            json!({"kind": "vector", "item": {"kind": "record", "closed": true, "fields": [
                {"name": "n", "type": {"kind": "int"}, "required": true, "nullable": false},
                {"name": "name", "type": {"kind": "string"}, "required": false, "nullable": false}]}}),
        )],
    );
    let body = |j: String| {
        format!(
            "mapping: {{rows: {{op: vmap, value: {j}, body: {{op: record, fields: {{n: {{op: get, value: {{op: item}}, path: left.n}}, name: {{op: get, value: {{op: item}}, path: right.name}}}}}}}}}}\n"
        )
    };
    let inner = ok(build(
        "preserve_selected",
        &body(join("max_matches: 2, loss: unmatched lines are dropped")),
        &orders(),
        &t,
    ));
    assert!(
        inner
            .assumptions
            .iter()
            .any(|a| a.starts_with("declared information loss") && a.contains("unmatched lines")),
        "{:?}",
        inner.assumptions
    );
    let keep = ok(build(
        "preserve_selected",
        &body(join(
            "max_matches: 2, keep_unmatched: true, loss: unused products are dropped",
        )),
        &orders(),
        &t,
    ));
    let p = |ids: &[&str]| -> J {
        ids.iter()
            .enumerate()
            .map(|(i, id)| json!({"id": id, "name": format!("p{i}")}))
            .collect()
    };
    let x = json!({
        "lines": [{"sku": "b", "n": 1}, {"sku": "x", "n": 2}, {"sku": "a", "n": 3}],
        "products": p(&["a", "b", "a"]),
    });
    assert_eq!(
        forward_json(&inner, &x).unwrap(),
        json!({"rows": [{"n": 1, "name": "p1"}, {"n": 3, "name": "p0"}, {"n": 3, "name": "p2"}]})
    );
    assert_eq!(
        forward_json(&keep, &x).unwrap()["rows"][1],
        json!({"n": 2}),
        "an unmatched line is kept alone"
    );
    // One match more than declared, and absent keys on either side.
    let x = json!({"lines": [{"sku": "a", "n": 1}], "products": p(&["a", "a", "a"])});
    assert_eq!(code(&inner, x), "E_JOIN_BOUND");
    let x = json!({"lines": [], "products": [{"name": "p"}]});
    assert_eq!(code(&inner, x), "E_MISSING");
    let x = json!({"lines": [], "products": [{"id": null, "name": "p"}]});
    assert_eq!(code(&inner, x), "E_NULL");
    // Work is bounded however small the declared bound is.
    let many: J = (0..3200)
        .map(|i| json!({"sku": i.to_string(), "n": 0}))
        .collect();
    let prods: J = (0..3200)
        .map(|i| json!({"id": format!("p{i}"), "name": ""}))
        .collect();
    assert_eq!(
        code(&inner, json!({"lines": many, "products": prods})),
        "E_LIMIT"
    );
}

#[test]
fn a_lookup_finds_the_single_matching_item() {
    let t = schema("t", vec![opt("name", json!({"kind": "string"}))]);
    let ir = ok(build(
        "preserve_selected",
        "mapping: {name: {op: get, value: {op: lookup, value: {op: field, path: products}, key: id, find: {op: field, path: want}}, path: name}}\n",
        &orders(),
        &t,
    ));
    let x = |want: J, ids: &[&str]| {
        let ps: J = ids.iter().map(|i| json!({"id": i, "name": i})).collect();
        json!({"lines": [], "products": ps, "want": want})
    };
    assert_eq!(
        forward_json(&ir, &x(json!("b"), &["a", "b"])).unwrap(),
        json!({"name": "b"})
    );
    assert_eq!(
        forward_json(&ir, &x(json!("z"), &["a", "b"])).unwrap(),
        json!({})
    );
    assert_eq!(code(&ir, x(json!("a"), &["a", "a"])), "E_JOIN_BOUND");
    assert_eq!(code(&ir, x(J::Null, &["a"])), "E_NULL");
    assert_eq!(code(&ir, json!({"lines": [], "products": []})), "E_MISSING");
}

#[test]
fn joins_need_a_bound_a_declared_loss_and_comparable_keys() {
    let t = schema("t", vec![req("n", json!({"kind": "int"}))]);
    let m = |e: &str| format!("mapping: {{n: {{op: len, value: {e}}}}}\n");
    for (e, want) in [
        (join("max_matches: 0, loss: x"), "DSL_JOIN"),
        (join("max_matches: 2000, loss: x"), "DSL_JOIN"),
        (join("max_matches: 1, loss: ' '"), "DSL_LOSS_UNDECLARED"),
        (
            join("max_matches: 1, loss: x").replace("left: sku", "left: n"),
            "TYPE_MISMATCH",
        ),
        (
            join("max_matches: 1, loss: x").replace("left: sku", "left: nope"),
            "TYPE_UNKNOWN_FIELD",
        ),
        (
            join("max_matches: 1, loss: x").replace("path: lines", "path: want"),
            "TYPE_MISMATCH",
        ),
    ] {
        let r = build("preserve_selected", &m(&e), &orders(), &t);
        assert!(
            r.0.is_none() && errors(&r).contains(&want.to_string()),
            "{e}: {:?}",
            r.1
        );
    }
    // Identifiers of different namespaces never match implicitly.
    let v = |ns: &str| {
        json!({"kind": "vector", "item": {"kind": "record", "closed": true, "fields": [
            {"name": "id", "type": {"kind": "identifier", "namespace": ns}, "required": true, "nullable": false}]}})
    };
    let s = schema("s", vec![req("a", v("crm")), req("b", v("erp"))]);
    let e = "{op: join, left: {op: field, path: a}, right: {op: field, path: b}, on: {left: id, right: id}, max_matches: 1, loss: x}";
    let r = build("preserve_selected", &m(e), &s, &t);
    assert!(
        errors(&r).contains(&"TYPE_MISMATCH".to_string()),
        "{:?}",
        r.1
    );
}

#[test]
fn new_or_looser_joins_are_contract_weakenings() {
    let one = |extra: &str| {
        spec(
            "preserve_selected",
            &format!("mapping: {{n: {{op: len, value: {}}}}}\n", join(extra)),
        )
    };
    let kinds = |a: Option<&MappingSpec>, b: &MappingSpec| -> Vec<WeakeningKind> {
        weakening::diff(a, b).into_iter().map(|w| w.kind).collect()
    };
    let base = one("max_matches: 2, keep_unmatched: true, loss: unused products");
    let j = vec![WeakeningKind::JoinLossDeclared];
    assert_eq!(kinds(None, &base), j);
    assert!(kinds(Some(&base), &base).is_empty());
    let none = spec("preserve_selected", "mapping: {n: {op: lit, value: 1}}\n");
    assert_eq!(kinds(Some(&none), &base), j);
    for looser in [
        "max_matches: 2, loss: unused products",
        "max_matches: 2, keep_unmatched: true, loss: everything",
        "max_matches: 1, keep_unmatched: true, loss: unused products",
    ] {
        assert_eq!(kinds(Some(&base), &one(looser)), j, "{looser}");
    }
    let wider = one("max_matches: 3, keep_unmatched: true, loss: unused products");
    assert!(kinds(Some(&base), &wider).is_empty());
}

// ---------------------------------------------------------------- timestamps, items, strings

#[test]
fn ts_date_converts_the_instant_at_a_fixed_offset() {
    let s = schema("s", vec![req("t", json!({"kind": "timestamp"}))]);
    let t = schema("t", vec![req("d", json!({"kind": "date"}))]);
    let at = |tz: &str| {
        build(
            "preserve_selected",
            &format!("mapping: {{d: {{op: ts_date, value: {{op: field, path: t}}{tz}}}}}\n"),
            &s,
            &t,
        )
    };
    for (tz, x, want) in [
        ("", "2024-01-01T23:30:00Z", "2024-01-01"),
        (", tz: UTC", "2024-01-01T23:30:00-02:00", "2024-01-02"),
        (", tz: '+02:00'", "2024-01-01T23:30:00Z", "2024-01-02"),
        (", tz: '-05:30'", "2024-03-01T04:00:00Z", "2024-02-29"),
        // The offset written in the timestamp does not matter, only the instant.
        (", tz: '+02:00'", "2024-01-01T23:30:00+02:00", "2024-01-01"),
    ] {
        let ir = ok(at(tz));
        assert_eq!(
            forward_json(&ir, &json!({ "t": x })).unwrap(),
            json!({ "d": want }),
            "{tz} {x}"
        );
    }
    // `UTC` has one canonical form; named zones would need a time zone database.
    assert_eq!(ok(at("")).outputs, ok(at(", tz: UTC")).outputs);
    for tz in ["Europe/Berlin", "+2:00", "+24:00", "02:00", "Z"] {
        let r = at(&format!(", tz: '{tz}'"));
        assert!(
            errors(&r).contains(&"DSL_TIME_ZONE".to_string()),
            "{tz}: {:?}",
            r.1
        );
    }
}

#[test]
fn timestamp_profiles_narrow_only_explicitly() {
    let narrow = json!({"kind": "timestamp", "precision": 3, "offset": "utc"});
    let wide = json!({"kind": "timestamp"});
    let m = "mapping: {t: {op: field, path: t}}\n";
    let s = |t: &J| schema("s", vec![req("t", t.clone())]);
    let t = |t: &J| schema("t", vec![req("t", t.clone())]);
    let ir = ok(build("preserve_selected", m, &s(&narrow), &t(&wide)));
    let x = |v: &str| json!({ "t": v });
    assert!(forward_json(&ir, &x("2024-01-01T00:00:00.123Z")).is_ok());
    assert!(forward_json(&ir, &x("2024-01-01T00:00:00+00:00")).is_ok());
    assert_eq!(code(&ir, x("2024-01-01T00:00:00.1234Z")), "E_DOMAIN");
    assert_eq!(code(&ir, x("2024-01-01T00:00:00+01:00")), "E_DOMAIN");
    let r = build("preserve_selected", m, &s(&wide), &t(&narrow));
    assert!(errors(&r).contains(&"TYPE_INCOMPATIBLE".to_string()));
    // A literal has its own profile.
    let lit = |v: &str| format!("mapping: {{t: {{op: lit, value: '{v}', type: timestamp}}}}\n");
    ok(build(
        "preserve_selected",
        &lit("2024-01-01T00:00:00.5Z"),
        &s(&wide),
        &t(&narrow),
    ));
    let r = build(
        "preserve_selected",
        &lit("2024-01-01T00:00:00+01:00"),
        &s(&wide),
        &t(&narrow),
    );
    assert!(errors(&r).contains(&"TYPE_INCOMPATIBLE".to_string()));
}

#[test]
fn nullable_items_are_handled_explicitly() {
    let v = |item: J| json!({"kind": "vector", "item": item});
    let nullable = json!({"kind": "nullable", "of": {"kind": "int"}});
    let s = schema("s", vec![req("v", v(nullable.clone()))]);
    let t = schema("t", vec![req("v", v(json!({"kind": "int"})))]);
    let copy = "mapping: {v: {op: field, path: v}}\n";
    let r = build("preserve_selected", copy, &s, &t);
    assert!(errors(&r).contains(&"TYPE_INCOMPATIBLE".to_string()));
    let ir = ok(build(
        "preserve_selected",
        "mapping: {v: {op: vmap, value: {op: field, path: v}, body: {op: coalesce, value: {op: item}, on_null: {op: lit, value: 0}}}}\n",
        &s,
        &t,
    ));
    assert_eq!(
        forward_json(&ir, &json!({"v": [1, null, 3]})).unwrap(),
        json!({"v": [1, 0, 3]})
    );
    let same = schema("t", vec![req("v", v(nullable))]);
    let ir = ok(build("preserve_selected", copy, &s, &same));
    let x = json!({"v": [null, 2]});
    assert_eq!(forward_json(&ir, &x).unwrap(), x);
}

#[test]
fn charsets_and_patterns_have_one_documented_meaning() {
    let s = schema(
        "s",
        vec![
            req("c", json!({"kind": "string", "charset": "[A-Z0-9]"})),
            req("p", json!({"kind": "string", "pattern": "\\d{2}"})),
        ],
    );
    let t = schema("t", vec![req("c", json!({"kind": "string"}))]);
    let ir = ok(build(
        "preserve_selected",
        "mapping: {c: {op: field, path: c}}\n",
        &s,
        &t,
    ));
    let x = |c: &str, p: &str| json!({"c": c, "p": p});
    assert!(forward_json(&ir, &x("AB1", "12")).is_ok());
    assert!(forward_json(&ir, &x("", "12")).is_ok());
    assert_eq!(code(&ir, x("AB-", "12")), "E_DOMAIN");
    assert_eq!(code(&ir, x("A", "123")), "E_DOMAIN");
    // `\d` is ASCII, as in ECMA-262: Arabic-Indic digits do not match.
    assert_eq!(code(&ir, x("A", "\u{661}\u{662}")), "E_DOMAIN");
}

#[test]
fn malformed_new_operators_are_invalid_ir() {
    let fee = "{op: get, value: {op: item}, path: fee}";
    let dec = json!({"kind": "decimal", "precision": 18, "scale": 2});
    let base = ok(build(
        "preserve_selected",
        &format!(
            "mapping: {{fee: {{op: match_tag, value: {{op: field, path: pay}}, cases: {{cash: {fee}, card: {fee}}}}}}}\n"
        ),
        &src(),
        &schema("t", vec![req("fee", dec)]),
    ));
    let edit = |f: &dyn Fn(&mut TransformIr)| {
        let mut ir = base.clone();
        f(&mut ir);
        ir.validate().unwrap_err().code
    };
    // A body is missing, the tags repeat, or `item` is used outside any body.
    assert_eq!(
        edit(&|ir| {
            ir.outputs[0].node.args.pop();
        }),
        "E_IR_INVALID"
    );
    assert_eq!(
        edit(&|ir| {
            if let Op::MatchTag { tags, .. } = &mut ir.outputs[0].node.op {
                tags[1] = tags[0].clone();
            }
        }),
        "E_IR_INVALID"
    );
    assert_eq!(
        edit(&|ir| {
            let body = ir.outputs[0].node.args[1].clone();
            ir.outputs[0].node.args[0] = body;
        }),
        "E_IR_INVALID"
    );
    assert_eq!(
        edit(&|ir| {
            ir.outputs[0].node.op = Op::Join {
                left_key: vec!["a".into()],
                right_key: vec!["b".into()],
                max_matches: 0,
                keep_unmatched: false,
                loss: "x".into(),
            };
        }),
        "E_IR_INVALID"
    );
}
