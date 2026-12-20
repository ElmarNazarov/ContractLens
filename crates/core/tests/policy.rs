//! Mode, loss-contract and annotation policy (CL-FR-07, CL-FR-08, CL-FR-16, CL-FR-17,
//! CL-FR-18, CL-NFR-03): constructs that would weaken a contract without an explicit, reviewed
//! declaration are refused or reported, never silently accepted.
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::{Mode, parse_mapping};
use contractlens_core::interp::{
    backward_json, backward_value, forward_json, lens_get_json, lens_put_json,
};
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{AnnotationSet, Annotations, Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile, compile_with};
use contractlens_core::value::Value;
use serde_json::json;

fn schema_with(name: &str, fields: Vec<Field>, closed: bool) -> SchemaIr {
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities.insert("E".into(), Ty::Record { fields, closed });
    s
}

fn schema(name: &str, fields: Vec<Field>) -> SchemaIr {
    schema_with(name, fields, true)
}

fn build(yaml: &str, s: &SchemaIr, t: &SchemaIr) -> (Option<TransformIr>, Vec<Diagnostic>) {
    let (spec, _) = parse_mapping(yaml, &Limits::for_mappings()).expect("parse");
    compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    })
}

fn head(mode: &str) -> String {
    format!("apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: {mode}\n")
}

fn codes(d: &[Diagnostic], sev: Severity) -> Vec<String> {
    d.iter()
        .filter(|x| x.severity == sev)
        .map(|x| x.code.clone())
        .collect()
}

fn errors(d: &[Diagnostic]) -> Vec<String> {
    codes(d, Severity::Error)
}

fn warnings(d: &[Diagnostic]) -> Vec<String> {
    codes(d, Severity::Warning)
}

fn ok(ir: Option<TransformIr>, d: &[Diagnostic]) -> TransformIr {
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

fn has(v: &[String], c: &str) -> bool {
    v.iter().any(|x| x == c)
}

fn en(vs: &[&str]) -> Ty {
    Ty::Enum {
        values: vs.iter().map(|s| s.to_string()).collect(),
    }
}

fn dec(precision: u32, scale: u32) -> Ty {
    Ty::Decimal {
        precision,
        scale,
        min: None,
        max: None,
        max_fraction_digits: None,
    }
}

fn int(min: i64, max: i64) -> Ty {
    Ty::Int {
        min: Some(min),
        max: Some(max),
    }
}

fn f(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, true, false)
}

fn pii(name: &str, ty: Ty) -> Field {
    let mut x = f(name, ty);
    x.annotations.pii = true;
    x
}

fn rec(fields: Vec<Field>) -> Ty {
    Ty::Record {
        fields,
        closed: true,
    }
}

fn copy_all(names: &[&str]) -> String {
    let mut m = "mapping:\n".to_string();
    for n in names {
        m.push_str(&format!("  {n}: {{op: field, path: {n}}}\n"));
    }
    m
}

// --- core#1: inverses and complements only where the mode verifies them -------------------

#[test]
fn an_inverse_outside_bijective_or_lens_mode_is_rejected() {
    let s = schema("s", vec![f("a", int(0, 9))]);
    let t = schema("t", vec![f("a", int(0, 9))]);
    for mode in ["preserve_selected", "explicit_loss"] {
        let y = format!(
            "{}{}inverse:\n  a: {{op: field, path: a}}\n",
            head(mode),
            copy_all(&["a"])
        );
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{mode}: {d:?}");
        let e = d
            .iter()
            .find(|x| x.code == "DSL_INVERSE_MODE")
            .expect("code");
        assert_eq!(e.path, "/inverse");
    }
    let y = format!(
        "{}{}inverse:\n  a: {{op: field, path: a}}\n",
        head("bijective"),
        copy_all(&["a"])
    );
    let (ir, d) = build(&y, &s, &t);
    assert_eq!(ok(ir, &d).inverse_origin.as_deref(), Some("provided"));
}

#[test]
fn a_complement_outside_lens_mode_is_rejected() {
    let s = schema("s", vec![f("a", int(0, 9)), f("b", int(0, 9))]);
    let t = schema("t", vec![f("a", int(0, 9))]);
    for mode in ["preserve_selected", "explicit_loss", "bijective"] {
        let y = format!(
            "{}complement: {{fields: [b], key: a}}\nlossPolicy: {{complement: enabled, allow: [b]}}\n{}",
            head(mode),
            copy_all(&["a"])
        );
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{mode}");
        let e = d
            .iter()
            .find(|x| x.code == "DSL_COMPLEMENT_MODE")
            .unwrap_or_else(|| panic!("{mode}: {d:?}"));
        assert_eq!(e.path, "/complement");
    }
}

#[test]
fn the_interpreter_never_runs_an_inverse_or_lens_outside_its_mode() {
    let s = schema("s", vec![f("a", int(0, 9))]);
    let t = schema("t", vec![f("a", int(0, 9))]);
    let y = format!("{}{}", head("bijective"), copy_all(&["a"]));
    let (ir, d) = build(&y, &s, &t);
    let mut ir = ok(ir, &d);
    assert!(ir.inverse.is_some());
    let target = Value::Rec([("a".to_string(), Value::Int(3))].into_iter().collect());
    assert!(backward_value(&ir, &target, None).is_ok());
    for mode in [Mode::PreserveSelected, Mode::ExplicitLoss] {
        ir.mode = mode;
        assert_eq!(
            backward_value(&ir, &target, None).unwrap_err().code,
            "E_NO_INVERSE"
        );
        assert_eq!(
            backward_json(&ir, &json!({"a": 3}), None).unwrap_err().code,
            "E_NO_INVERSE"
        );
    }
    // A lens IR relabelled as bijective has no lens operations.
    let mut lens = lens_ir();
    lens.mode = Mode::Bijective;
    let src = json!({"id": "A1", "status": "reserved", "warehouse": "W9"});
    assert_eq!(
        lens_get_json(&lens, &json!({"source": src, "version": 1, "createdAt": 0}))
            .unwrap_err()
            .code,
        "E_NO_COMPLEMENT"
    );
    assert_eq!(
        lens_put_json(
            &lens,
            &json!({"view": {"id": "A1", "active": true}, "snapshot": null})
        )
        .unwrap_err()
        .code,
        "E_NO_COMPLEMENT"
    );
}

fn lens_schemas() -> (SchemaIr, SchemaIr) {
    let s = schema(
        "s",
        vec![
            f("id", Ty::string()),
            f("status", en(&["pending", "reserved", "shipped"])),
            f("warehouse", Ty::string()),
        ],
    );
    let t = schema("t", vec![f("id", Ty::string()), f("active", Ty::Bool)]);
    (s, t)
}

const LENS_MAPPING: &str = "mapping:\n  id: {op: field, path: id}\n  active: {op: ne, a: {op: field, path: status}, b: {op: lit, value: shipped}}\ninverse:\n  id: {op: field, path: id}\n  warehouse: {op: complement, path: warehouse}\n  status:\n    op: if\n    cond: {op: field, path: active}\n    then:\n      op: if\n      cond: {op: eq, a: {op: complement, path: status}, b: {op: lit, value: shipped}}\n      then: {op: lit, value: pending}\n      else: {op: complement, path: status}\n    else: {op: lit, value: shipped}\n";

fn lens_ir() -> TransformIr {
    let (s, t) = lens_schemas();
    let y = format!(
        "{}complement: {{fields: [status, warehouse], key: id, ttlSeconds: 60}}\nlossPolicy: {{complement: enabled, reviewer: r}}\n{LENS_MAPPING}",
        head("lens")
    );
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d)
}

// --- core#17: lens complements are keyed and their retention is stated ---------------------

#[test]
fn a_lens_complement_needs_a_key_and_states_its_retention() {
    let (s, t) = lens_schemas();
    let y = format!(
        "{}complement: {{fields: [status, warehouse], ttlSeconds: 60}}\nlossPolicy: {{complement: enabled}}\n{LENS_MAPPING}",
        head("lens")
    );
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    assert!(has(&errors(&d), "DSL_COMPLEMENT_KEY_REQUIRED"), "{d:?}");

    let y = format!(
        "{}complement: {{fields: [status, warehouse], key: id}}\nlossPolicy: {{complement: enabled, reviewer: r}}\n{LENS_MAPPING}",
        head("lens")
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    assert!(has(&warnings(&d), "COMPLEMENT_NO_TTL"), "{d:?}");
    assert!(
        ir.assumptions.iter().any(|a| a
            == "complement retains [status, warehouse] keyed by id, no TTL; an expired or deleted snapshot makes put unavailable"),
        "{:?}",
        ir.assumptions
    );
    let ir = lens_ir();
    assert!(
        ir.assumptions
            .iter()
            .any(|a| a.starts_with("complement retains [status, warehouse] keyed by id, TTL 60s")),
        "{:?}",
        ir.assumptions
    );
}

#[test]
fn an_optional_complement_key_is_flagged() {
    let mut s = lens_schemas().0;
    let Some(Ty::Record { fields, .. }) = s.entities.get_mut("E") else {
        unreachable!()
    };
    fields[0].required = false;
    let t = lens_schemas().1;
    let y = format!(
        "{}complement: {{fields: [status, warehouse], key: id, ttlSeconds: 5}}\nlossPolicy: {{complement: enabled, reviewer: r}}\n{LENS_MAPPING}",
        head("lens")
    );
    let (_, d) = build(&y, &s, &t);
    assert!(has(&warnings(&d), "COMPLEMENT_KEY_OPTIONAL"), "{d:?}");
}

// --- core#3: PII anywhere inside a retained value -----------------------------------------

#[test]
fn pii_nested_in_a_retained_complement_field_needs_approval() {
    let contact = rec(vec![f("name", Ty::string()), pii("email", Ty::string())]);
    let contacts = Ty::Vector {
        item: Box::new(rec(vec![pii("phone", Ty::string())])),
        min_len: 0,
        max_len: Some(3),
        unique: false,
    };
    let s = schema(
        "s",
        vec![
            f("id", Ty::string()),
            f("contact", contact),
            f("contacts", contacts),
        ],
    );
    let t = schema("t", vec![f("id", Ty::string())]);
    let inv = "inverse:\n  id: {op: field, path: id}\n  contact: {op: complement, path: contact}\n  contacts: {op: complement, path: contacts}\n";
    let y = format!(
        "{}complement: {{fields: [contact, contacts], key: id, ttlSeconds: 60}}\nlossPolicy: {{complement: enabled, reviewer: r}}\n{}{inv}",
        head("lens"),
        copy_all(&["id"])
    );
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    let msgs: Vec<&str> = d
        .iter()
        .filter(|x| x.code == "POLICY_COMPLEMENT_PII")
        .map(|x| x.message.as_str())
        .collect();
    assert!(
        msgs.iter().any(|m| m.contains("'contact.email'")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("'contacts[].phone'")),
        "{msgs:?}"
    );

    let y = format!(
        "{}complement: {{fields: [contact, contacts], key: id, ttlSeconds: 60, allowSensitive: true}}\nlossPolicy: {{complement: enabled, reviewer: r}}\n{}{inv}",
        head("lens"),
        copy_all(&["id"])
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    let c = ir.complement.as_ref().expect("complement");
    assert_eq!(c.sensitive, ["contact.email", "contacts[].phone"]);
    assert!(
        ir.assumptions.iter().any(|a| a
            == "complement retains PII at [contact.email, contacts[].phone] (allowSensitive approved)"),
        "{:?}",
        ir.assumptions
    );
}

// --- core#2: open records ----------------------------------------------------------------

#[test]
fn reversible_modes_refuse_open_records_unless_closed_by_an_approved_rule() {
    let s = schema_with("s", vec![f("a", int(0, 9))], false);
    let t = schema("t", vec![f("a", int(0, 9))]);
    let y = format!("{}{}", head("bijective"), copy_all(&["a"]));
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    let e = d
        .iter()
        .find(|x| x.code == "POLICY_OPEN_RECORD")
        .expect("open record");
    assert_eq!((e.severity, e.path.as_str()), (Severity::Error, "/source"));
    assert!(e.message.contains("domain: {$: {closed: true}}"), "{e}");

    // The approved rule closes the record: the runtime guard now rejects undeclared keys.
    let y = format!(
        "{}domain:\n  $: {{closed: true}}\nlossPolicy: {{reviewer: r}}\n{}",
        head("bijective"),
        copy_all(&["a"])
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    assert!(matches!(ir.source, Ty::Record { closed: true, .. }));
    assert!(
        ir.assumptions
            .iter()
            .any(|a| a == r#"domain $: {"closed":true,"notNull":false,"required":false}"#),
        "{:?}",
        ir.assumptions
    );
    assert_eq!(
        forward_json(&ir, &json!({"a": 1})).unwrap(),
        json!({"a": 1})
    );
    let e = forward_json(&ir, &json!({"a": 1, "extra": "x"})).unwrap_err();
    assert_eq!(e.code, "E_DOMAIN");

    // An open target is refused the same way, and closed through targetDomain.
    let s2 = schema("s", vec![f("a", int(0, 9))]);
    let t2 = schema_with("t", vec![f("a", int(0, 9))], false);
    let y = format!("{}{}", head("lens"), copy_all(&["a"]));
    let (_, d) = build(&y, &s2, &t2);
    assert!(
        d.iter()
            .any(|x| x.code == "POLICY_OPEN_RECORD" && x.path == "/target"),
        "{d:?}"
    );
    let y = format!(
        "{}targetDomain:\n  $: {{closed: true}}\nlossPolicy: {{reviewer: r}}\n{}",
        head("bijective"),
        copy_all(&["a"])
    );
    let (ir, d) = build(&y, &s2, &t2);
    ok(ir, &d);
}

#[test]
fn nested_open_records_are_named_and_closable_by_path() {
    let open = Ty::Record {
        fields: vec![f("zip", Ty::string())],
        closed: false,
    };
    let items = Ty::Vector {
        item: Box::new(Ty::Record {
            fields: vec![f("sku", Ty::string())],
            closed: false,
        }),
        min_len: 0,
        max_len: Some(5),
        unique: false,
    };
    let s = schema("s", vec![f("addr", open.clone())]);
    let t = schema("t", vec![f("addr", rec(vec![f("zip", Ty::string())]))]);
    let y = format!("{}{}", head("bijective"), copy_all(&["addr"]));
    let (_, d) = build(&y, &s, &t);
    let e = d
        .iter()
        .find(|x| x.code == "POLICY_OPEN_RECORD")
        .expect("open");
    assert!(e.message.contains("'addr'"), "{e}");
    let y = format!(
        "{}domain:\n  addr: {{closed: true}}\nlossPolicy: {{reviewer: r}}\n{}",
        head("bijective"),
        copy_all(&["addr"])
    );
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d);

    // Records inside vector items cannot be addressed by a domain path: the schema must close
    // them.
    let s = schema("s", vec![f("items", items.clone())]);
    let t = schema("t", vec![f("items", items)]);
    let y = format!("{}{}", head("bijective"), copy_all(&["items"]));
    let (_, d) = build(&y, &s, &t);
    let e = d
        .iter()
        .find(|x| x.code == "POLICY_OPEN_RECORD" && x.message.contains("'items[]'"))
        .expect("vector item record");
    assert!(e.message.contains("additionalProperties: false"), "{e}");
}

#[test]
fn explicit_loss_reports_the_undeclared_properties_it_drops() {
    let s = schema_with("s", vec![f("a", int(0, 9)), f("b", int(0, 9))], false);
    let t = schema("t", vec![f("a", int(0, 9))]);
    let y = format!(
        "{}lossPolicy: {{allow: [b], reviewer: r}}\n{}",
        head("explicit_loss"),
        copy_all(&["a"])
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    let w = d
        .iter()
        .find(|x| x.code == "POLICY_OPEN_RECORD")
        .expect("warning");
    assert_eq!(w.severity, Severity::Warning);
    assert!(
        ir.assumptions.iter().any(|a| a
            == "undeclared properties of open source records ($) are dropped: only declared fields are preserved"),
        "{:?}",
        ir.assumptions
    );
    // Closing the record removes the loss.
    let y = format!(
        "{}domain:\n  $: {{closed: true}}\nlossPolicy: {{allow: [b], reviewer: r}}\n{}",
        head("explicit_loss"),
        copy_all(&["a"])
    );
    let (ir, d) = build(&y, &s, &t);
    ok(ir, &d);
    assert!(!d.iter().any(|x| x.code == "POLICY_OPEN_RECORD"), "{d:?}");
}

#[test]
fn root_domain_rules_accept_only_closed() {
    let s = schema_with("s", vec![f("a", int(0, 9))], false);
    let t = schema("t", vec![f("a", int(0, 9))]);
    for rule in [
        "{required: true}",
        "{notNull: true}",
        "{min: '1'}",
        "{maxItems: 2}",
    ] {
        let y = format!(
            "{}domain:\n  $: {rule}\n{}",
            head("preserve_selected"),
            copy_all(&["a"])
        );
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{rule}");
        assert!(has(&errors(&d), "DOMAIN_INVALID"), "{rule}: {d:?}");
    }
    // `closed` applies to records only.
    let y = format!(
        "{}domain:\n  a: {{closed: true}}\n{}",
        head("preserve_selected"),
        copy_all(&["a"])
    );
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    assert!(has(&errors(&d), "DOMAIN_INVALID"), "{d:?}");
}

// --- core#10: approved weakenings are assumptions with provenance -------------------------

#[test]
fn approved_equivalences_tolerances_and_losses_are_listed_with_provenance() {
    let s = schema(
        "s",
        vec![
            f("st", en(&["a", "b", "c"])),
            f("amt", dec(18, 2)),
            f("note", Ty::string()),
            f("id", Ty::string()),
        ],
    );
    let t = schema(
        "t",
        vec![
            f("st", en(&["a", "b", "c"])),
            f("amt", dec(18, 2)),
            f("id", Ty::string()),
        ],
    );
    let y = format!(
        "{}preserve:\n  - {{path: st, equiv: [[a, b]], rationale: same business state}}\n  - {{path: amt, tolerance: '0.01'}}\nlossPolicy:\n  allow: [note]\n  prohibited: [id]\n  severity: {{note: low, id: critical}}\n  reviewer: jane\n  rationale: ticket 42\n{}",
        head("explicit_loss"),
        copy_all(&["st", "amt", "id"])
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    let a = &ir.assumptions;
    for want in [
        r#"approved equivalence on st: [["a","b"]]; reviewer jane; rationale: same business state"#,
        "approved tolerance on amt: absolute difference up to 0.01; reviewer jane; rationale: ticket 42",
        "approved loss of note (severity low); reviewer jane; rationale: ticket 42",
    ] {
        assert!(a.iter().any(|x| x == want), "missing {want:?} in {a:?}");
    }
    assert!(!has(&warnings(&d), "POLICY_REVIEWER_MISSING"), "{d:?}");

    // Without a reviewer the weakening is flagged.
    let y = format!(
        "{}preserve:\n  - {{path: st, equiv: [[a, b]]}}\n{}",
        head("preserve_selected"),
        copy_all(&["st", "amt", "id"])
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    assert!(has(&warnings(&d), "POLICY_REVIEWER_MISSING"), "{d:?}");
    assert!(
        ir.assumptions
            .iter()
            .any(|x| x == r#"approved equivalence on st: [["a","b"]]; no reviewer named"#),
        "{:?}",
        ir.assumptions
    );

    // Severity can only be given for declared losses.
    let y = format!(
        "{}lossPolicy: {{allow: [note], severity: {{st: high}}, reviewer: r}}\n{}",
        head("explicit_loss"),
        copy_all(&["st", "amt", "id"])
    );
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    assert!(has(&errors(&d), "DSL_SEVERITY"), "{d:?}");
}

// --- core#11: loss-contract conflicts and malformed weakenings ----------------------------

#[test]
fn loss_contract_conflicts_and_malformed_weakenings_are_rejected() {
    let s = schema(
        "s",
        vec![
            f("st", en(&["a", "b", "c"])),
            f("amt", dec(18, 2)),
            f("name", Ty::string()),
        ],
    );
    let t = schema(
        "t",
        vec![
            f("st", en(&["a", "b", "c"])),
            f("amt", dec(18, 2)),
            f("name", Ty::string()),
        ],
    );
    let m = copy_all(&["st", "amt", "name"]);
    let cases = [
        (
            "explicit_loss",
            "lossPolicy: {allow: [name], prohibited: [name]}\n",
            "POLICY_CONFLICT",
        ),
        (
            "preserve_selected",
            "preserve: [{path: st, equiv: [[a, b]]}]\nlossPolicy: {prohibited: [st]}\n",
            "POLICY_CONFLICT",
        ),
        (
            "preserve_selected",
            "preserve: [{path: amt, tolerance: '0.01'}]\nlossPolicy: {prohibited: [amt]}\n",
            "POLICY_CONFLICT",
        ),
        (
            "preserve_selected",
            "preserve: [{path: st, equiv: [[a, b], [b, c]]}]\n",
            "DSL_EQUIV",
        ),
        (
            "preserve_selected",
            "preserve: [{path: name, equiv: [[x, y]]}]\n",
            "DSL_EQUIV",
        ),
        (
            "preserve_selected",
            "preserve: [{path: st, equiv: [[a, z]]}]\n",
            "DSL_EQUIV",
        ),
        (
            "preserve_selected",
            "preserve: [{path: amt, tolerance: '-0.01'}]\n",
            "DSL_TOLERANCE",
        ),
        (
            "preserve_selected",
            "preserve: [{path: name, tolerance: '1'}]\n",
            "DSL_TOLERANCE",
        ),
        (
            "preserve_selected",
            "preserve: [{path: amt, tolerance: 'abc'}]\n",
            "DSL_TOLERANCE",
        ),
    ];
    for (mode, decl, code) in cases {
        let y = format!("{}{decl}{m}", head(mode));
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{decl} accepted");
        assert!(has(&errors(&d), code), "{decl}: {d:?}");
    }
}

#[test]
fn an_explicit_loss_prohibited_field_stays_in_the_preserved_projection() {
    let s = schema(
        "s",
        vec![f("a", int(0, 9)), f("b", int(0, 9)), f("c", int(0, 9))],
    );
    let t = schema("t", vec![f("a", int(0, 9))]);
    // `b` is dropped although prohibited: the collision obligation over the preserved
    // projection (which contains `b`) must exist so the verifier reports the loss.
    let y = format!(
        "{}lossPolicy: {{allow: [c], prohibited: [b], reviewer: r}}\n{}",
        head("explicit_loss"),
        copy_all(&["a"])
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    let paths: Vec<String> = ir.preserve.iter().map(|p| p.path.join(".")).collect();
    assert_eq!(paths, ["a", "b"]);
    assert!(
        ir.preserve
            .iter()
            .all(|p| p.equiv.is_none() && p.tolerance.is_none())
    );
}

// --- core#15: widening copies in bijective mappings ---------------------------------------

#[test]
fn widening_copies_get_an_exact_synthesized_inverse() {
    let num = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();
    let cases: Vec<(Ty, Ty, serde_json::Value, serde_json::Value)> = vec![
        (int(0, 1000), dec(18, 2), json!(7), num("7.00")),
        (dec(18, 2), dec(18, 4), num("1.25"), num("1.2500")),
        (en(&["a", "b"]), Ty::string(), json!("a"), json!("a")),
        (
            Ty::Identifier {
                namespace: "crm".into(),
                max_len: None,
                pattern: None,
            },
            Ty::string(),
            json!("C-1"),
            json!("C-1"),
        ),
        (
            Ty::Date,
            Ty::string(),
            json!("2024-02-29"),
            json!("2024-02-29"),
        ),
        (
            en(&["a", "b"]),
            en(&["a", "b", "c"]),
            json!("b"),
            json!("b"),
        ),
    ];
    for (st, tt, x, y) in cases {
        let s = schema("s", vec![f("v", st.clone())]);
        let t = schema("t", vec![f("v", tt.clone())]);
        let m = format!("{}{}", head("bijective"), copy_all(&["v"]));
        let (ir, d) = build(&m, &s, &t);
        let ir = ok(ir, &d);
        assert_eq!(ir.inverse_origin.as_deref(), Some("synthesized"), "{st:?}");
        assert!(!has(&warnings(&d), "INVERSE_UNAVAILABLE"), "{d:?}");
        let fwd = forward_json(&ir, &json!({ "v": x })).unwrap();
        assert_eq!(fwd, json!({ "v": y }));
        assert_eq!(backward_json(&ir, &fwd, None).unwrap(), json!({ "v": x }));
    }
    // A target value outside the source domain fails exactly instead of being guessed.
    let s = schema("s", vec![f("v", int(0, 1000))]);
    let t = schema("t", vec![f("v", dec(18, 2))]);
    let (ir, d) = build(
        &format!("{}{}", head("bijective"), copy_all(&["v"])),
        &s,
        &t,
    );
    let ir = ok(ir, &d);
    assert_eq!(
        backward_json(&ir, &json!({"v": "7.50"}), None)
            .unwrap_err()
            .code,
        "E_INEXACT"
    );
}

#[test]
fn a_synthesized_inverse_that_does_not_type_check_is_unavailable_not_an_error() {
    // The reversed map_enum does not cover the target value `c`: no total inverse exists.
    let s = schema("s", vec![f("st", en(&["A", "B"]))]);
    let t = schema("t", vec![f("st", en(&["a", "b", "c"]))]);
    let y = format!(
        "{}mapping:\n  st: {{op: map_enum, value: {{op: field, path: st}}, cases: {{A: a, B: b}}}}\n",
        head("bijective")
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    assert!(ir.inverse.is_none());
    let w = d
        .iter()
        .find(|x| x.code == "INVERSE_UNAVAILABLE")
        .unwrap_or_else(|| panic!("{d:?}"));
    assert_eq!(w.severity, Severity::Warning);
    assert!(!d.iter().any(|x| x.path.starts_with("/inverse")), "{d:?}");
    assert_eq!(ir.inverse_unavailable, ["st"]);

    // A source field read by no reversible constructor has no inverse at all.
    let s = schema("s", vec![f("a", int(0, 9)), f("b", Ty::Bool)]);
    let t = schema("t", vec![f("a", int(0, 9)), f("x", Ty::Bool)]);
    let y = format!(
        "{}mapping:\n  a: {{op: field, path: a}}\n  x: {{op: not, value: {{op: field, path: b}}}}\n",
        head("bijective")
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    assert!(ir.inverse.is_none());
    assert!(has(&warnings(&d), "INVERSE_UNAVAILABLE"), "{d:?}");
    assert_eq!(ir.inverse_unavailable, ["b"]);
    // A provided inverse keeps its errors.
    let y = format!(
        "{}mapping:\n  a: {{op: field, path: a}}\n  x: {{op: field, path: b}}\ninverse:\n  a: {{op: field, path: x}}\n  b: {{op: field, path: a}}\n",
        head("bijective")
    );
    let (ir, d) = build(&y, &s, &t);
    assert!(ir.is_none());
    assert!(
        d.iter()
            .any(|x| x.severity == Severity::Error && x.path.starts_with("/inverse")),
        "{d:?}"
    );
}

// --- core#16: vectors are brought to their unified item type ------------------------------

#[test]
fn a_mixed_scale_vector_into_a_unique_target_is_rejected() {
    let s = schema("s", vec![f("id", int(0, 9))]);
    let unique = Ty::Vector {
        item: Box::new(dec(18, 2)),
        min_len: 0,
        max_len: Some(5),
        unique: true,
    };
    let t = schema("t", vec![f("v", unique)]);
    let y = format!(
        "{}mapping:\n  v: {{op: vector, items: [{{op: lit, value: 1.5}}, {{op: lit, value: 1.50}}]}}\n",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    let e = forward_json(&ir, &json!({"id": 1})).unwrap_err();
    assert_eq!(e.code, "E_TARGET_INVALID", "{e}");
}

// --- core#21: numeric fields narrowed to 64 bits ------------------------------------------

#[test]
fn wide_numbers_are_narrowed_with_an_assumption() {
    let s = schema(
        "s",
        vec![f("amt", dec(38, 2)), f("n", Ty::int()), f("k", int(0, 9))],
    );
    let t = schema("t", vec![f("amt", dec(38, 2)), f("n", Ty::int())]);
    let y = format!("{}{}", head("preserve_selected"), copy_all(&["amt", "n"]));
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    let a = &ir.assumptions;
    for want in [
        "source decimal amt (precision 38) is limited to 18 significant digits",
        "target decimal amt (precision 38) is limited to 18 significant digits",
        "source integers without declared bounds (n) are limited to the signed 64-bit range [-9223372036854775808, 9223372036854775807]",
    ] {
        assert!(a.iter().any(|x| x == want), "missing {want:?} in {a:?}");
    }
    assert!(!a.iter().any(|x| x.contains("(k)")), "{a:?}");
    // 10^17 has 20 significant digits at scale 2: outside the narrowed domain.
    let e = forward_json(&ir, &json!({"amt": "100000000000000000", "n": 1, "k": 1})).unwrap_err();
    assert_eq!(e.code, "E_DOMAIN");
    assert!(forward_json(&ir, &json!({"amt": "1000000000000000.00", "n": 1, "k": 1})).is_ok());
}

// --- core#23: the mode is part of the IR identity ------------------------------------------

#[test]
fn changing_only_the_mode_changes_the_ir_digest() {
    let s = schema("s", vec![f("a", int(0, 9))]);
    let t = schema("t", vec![f("a", int(0, 9))]);
    let m = copy_all(&["a"]);
    let digest = |mode: &str| {
        let (ir, d) = build(&format!("{}{m}", head(mode)), &s, &t);
        ok(ir, &d).digest()
    };
    let p = digest("preserve_selected");
    let e = digest("explicit_loss");
    let b = digest("bijective");
    assert_ne!(p, e);
    assert_ne!(p, b);
    assert_ne!(e, b);
    assert_eq!(p, digest("preserve_selected"));
}

// --- core#24: the spec 7.1 example ----------------------------------------------------------

#[test]
fn the_spec_7_1_example_parses_and_type_checks() {
    let money = Annotations {
        currency_field: Some("currency".into()),
        ..Default::default()
    };
    let mut amount = f("amount", dec(18, 2));
    amount.annotations = money.clone();
    let mut erp = SchemaIr::new("erp-order-v1", "test", "1", "sha256:erp".into());
    erp.entities.insert(
        "Order".into(),
        rec(vec![
            f("order_id", Ty::string()),
            f("currency", Ty::string()),
            amount,
            f("status", en(&["NEW", "PAID", "CANCELLED"])),
        ]),
    );
    let mut cents = f("total_cents", Ty::int());
    cents.annotations = money;
    let mut acc = SchemaIr::new("accounting-order-v2", "test", "1", "sha256:acc".into());
    acc.entities.insert(
        "Order".into(),
        rec(vec![
            f("order_id", Ty::string()),
            f("currency", Ty::string()),
            cents,
            f("status", en(&["new", "paid", "cancelled"])),
        ]),
    );
    // Verbatim from docs/specifications/technical-specification.md section 7.1.
    let text = r#"apiVersion: contractlens.io/v1
name: order-to-accounting
source: erp-order-v1#Order
target: accounting-order-v2#Order
mode: preserve_selected
domain:
  amount:
    decimalScale: 2
    minMinor: 0
    maxMinor: 100000000
preserve:
  - order_id
  - currency
  - amount
  - status
mapping:
  order_id:
    op: field
    path: order_id
  currency:
    op: field
    path: currency
  total_cents:
    op: exact_minor_units
    scale: 2
    value:
      op: field
      path: amount
  status:
    op: map_enum
    value:
      op: field
      path: status
    cases:
      NEW: new
      PAID: paid
      CANCELLED: cancelled
lossPolicy:
  allow: []
  complement: disabled
"#;
    let (spec, _) = parse_mapping(text, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &erp,
        target: &acc,
    });
    let ir = ok(ir, &d);
    let Some(Field {
        ty:
            Ty::Decimal {
                min,
                max,
                max_fraction_digits,
                ..
            },
        ..
    }) = ir.source.field_at(&["amount".to_string()])
    else {
        panic!("amount")
    };
    assert_eq!(min.as_deref(), Some("0.00"));
    assert_eq!(max.as_deref(), Some("1000000.00"));
    assert_eq!(*max_fraction_digits, Some(2));
    let out = forward_json(
        &ir,
        &json!({"order_id": "O1", "currency": "EUR", "amount": "12.34", "status": "PAID"}),
    )
    .unwrap();
    assert_eq!(out["total_cents"], json!(1234));
    let too_big =
        json!({"order_id": "O1", "currency": "EUR", "amount": "1000000.01", "status": "NEW"});
    assert_eq!(forward_json(&ir, &too_big).unwrap_err().code, "E_DOMAIN");
}

#[test]
fn minor_unit_bounds_are_exact_and_need_a_scale() {
    let s = schema("s", vec![f("amt", dec(18, 2))]);
    let t = schema("t", vec![f("amt", dec(18, 2))]);
    let m = copy_all(&["amt"]);
    for (rule, code) in [
        ("{minMinor: 0}", "DOMAIN_INVALID"),
        ("{decimalScale: 3, minMinor: 1}", "DOMAIN_INVALID"),
        ("{decimalScale: 2, maxFractionDigits: 1}", "DOMAIN_INVALID"),
        ("{decimalScale: 19}", "DOMAIN_INVALID"),
    ] {
        let y = format!("{}domain:\n  amt: {rule}\n{m}", head("preserve_selected"));
        let (ir, d) = build(&y, &s, &t);
        assert!(ir.is_none(), "{rule}");
        assert!(has(&errors(&d), code), "{rule}: {d:?}");
    }
    // A coarser minor unit is exact at the field's scale: 5 tenths = 0.50.
    let y = format!(
        "{}domain:\n  amt: {{decimalScale: 1, minMinor: -5, maxMinor: 5}}\n{m}",
        head("preserve_selected")
    );
    let (ir, d) = build(&y, &s, &t);
    let ir = ok(ir, &d);
    let Some(Field {
        ty: Ty::Decimal { min, max, .. },
        ..
    }) = ir.source.field_at(&["amt".to_string()])
    else {
        panic!()
    };
    assert_eq!(
        (min.as_deref(), max.as_deref()),
        (Some("-0.50"), Some("0.50"))
    );
}

// --- core#19: typed-node budget -------------------------------------------------------------

#[test]
fn typed_node_budget_defaults_to_1000_and_can_be_raised_by_approval() {
    // A record with n fields has n + 1 type nodes.
    let wide = |n: usize| schema("s", (0..n).map(|i| f(&format!("f{i}"), Ty::Bool)).collect());
    let t = schema("t", vec![f("f0", Ty::Bool)]);
    let y = format!("{}{}", head("preserve_selected"), copy_all(&["f0"]));
    let (spec, _) = parse_mapping(&y, &Limits::for_mappings()).unwrap();
    let at = |n: usize, l: &Limits| {
        let s = wide(n);
        compile_with(
            &CompileInput {
                spec: &spec,
                source: &s,
                target: &t,
            },
            l,
        )
    };
    let (ir, d) = at(999, &Limits::for_mappings());
    ok(ir, &d);
    let (ir, d) = at(1000, &Limits::for_mappings());
    assert!(ir.is_none());
    assert!(has(&errors(&d), "LIMIT_TYPE_NODES"), "{d:?}");
    let approved = Limits::for_mappings_approved(1000, 5000);
    let (ir, d) = at(1000, &approved);
    let ir = ok(ir, &d);
    assert!(
        ir.assumptions
            .iter()
            .any(|a| a == "approved limits override: maxTypeNodes 5000 (default 1000)"),
        "{:?}",
        ir.assumptions
    );
    // An "override" can never lower the default budgets.
    assert_eq!(Limits::for_mappings_approved(1, 1), Limits::for_mappings());
}

#[test]
fn mapping_expression_budget_defaults_to_1000_nodes() {
    let items = |n: usize| {
        (0..n)
            .map(|_| "{op: lit, value: true}")
            .collect::<Vec<_>>()
            .join(", ")
    };
    // The vector node plus n literals.
    let y = |n: usize| {
        format!(
            "{}mapping:\n  v: {{op: vector, items: [{}]}}\n",
            head("preserve_selected"),
            items(n)
        )
    };
    assert!(parse_mapping(&y(999), &Limits::for_mappings()).is_ok());
    let e = parse_mapping(&y(1000), &Limits::for_mappings()).unwrap_err();
    assert!(e.iter().any(|d| d.code == "LIMIT_EXPR_NODES"), "{e:?}");
    assert!(parse_mapping(&y(1000), &Limits::for_mappings_approved(2000, 0)).is_ok());
}

// --- core#12: annotation sets ---------------------------------------------------------------

fn annotated_schema() -> SchemaIr {
    schema(
        "orders",
        vec![f("email", Ty::string()), f("amt", dec(18, 2))],
    )
}

fn set(fields: serde_json::Value) -> AnnotationSet {
    serde_json::from_value(json!({
        "schema": "orders",
        "schemaDigest": "sha256:orders",
        "revision": 2,
        "reviewer": "kim",
        "approved": true,
        "fields": fields,
    }))
    .unwrap()
}

#[test]
fn annotation_sets_apply_only_when_approved_reviewed_current_and_supported() {
    let good = set(json!({"E.email": {"pii": true}}));
    assert!(good.names("orders") && !good.names("other"));
    let mut s = annotated_schema();
    assert!(good.apply(&mut s).is_empty());
    assert!(
        s.entities["E"]
            .field_at(&["email".into()])
            .unwrap()
            .annotations
            .pii
    );

    let check = |a: AnnotationSet, code: &str| {
        let mut s = annotated_schema();
        let before = s.clone();
        let d = a.apply(&mut s);
        assert!(d.iter().any(|x| x.code == code), "{code}: {d:?}");
        assert_eq!(s, before, "{code}: nothing may be applied");
    };
    let mut unapproved = set(json!({"E.email": {"pii": true}}));
    unapproved.approved = false;
    check(unapproved, "ANNOTATIONS_UNAPPROVED");
    let mut unreviewed = set(json!({"E.email": {"pii": true}}));
    unreviewed.reviewer = Some(" ".into());
    check(unreviewed, "ANNOTATIONS_REVIEWER_REQUIRED");
    let mut stale = set(json!({"E.email": {"pii": true}}));
    stale.schema_digest = "sha256:old".into();
    check(stale, "ANNOTATIONS_STALE");
    check(
        set(json!({"E.email": {"pii": true}, "E.amt": {"equality": "case-insensitive"}})),
        "ANNOTATION_EQUALITY_UNSUPPORTED",
    );
    check(
        set(json!({"E.email": {"pii": true}, "E.nope": {"pii": true}})),
        "ANNOTATION_UNKNOWN_FIELD",
    );
    check(set(json!({"E": {"pii": true}})), "ANNOTATION_UNKNOWN_FIELD");
    // The schema name is required.
    assert!(
        serde_json::from_value::<AnnotationSet>(json!({
            "schemaDigest": "sha256:orders", "approved": true, "reviewer": "kim", "fields": {}
        }))
        .is_err()
    );
}

#[test]
fn mappings_over_a_schema_with_invalid_annotations_do_not_compile() {
    let mut s = annotated_schema();
    let mut stale = set(json!({"E.email": {"pii": true}}));
    stale.schema_digest = "sha256:old".into();
    let d = stale.apply(&mut s);
    s.diagnostics.extend(d);
    let t = schema("t", vec![f("email", Ty::string())]);
    let y = "apiVersion: contractlens.io/v1\nsource: orders#E\ntarget: t#E\nmode: preserve_selected\nmapping:\n  email: {op: field, path: email}\n";
    let (ir, d) = build(y, &s, &t);
    assert!(ir.is_none());
    let e = d
        .iter()
        .find(|x| x.code == "SCHEMA_ANNOTATIONS_INVALID")
        .expect("blocking error");
    assert!(e.message.contains("ANNOTATIONS_STALE"), "{e}");

    // A declared, uncertified equality relation is visible.
    let mut s = annotated_schema();
    if let Some(Ty::Record { fields, .. }) = s.entities.get_mut("E") {
        fields[0].annotations.equality = Some("case-insensitive".into());
    }
    let (ir, d) = build(y, &s, &t);
    ok(ir, &d);
    assert!(has(&warnings(&d), "SCHEMA_EQUALITY_IGNORED"), "{d:?}");
}
