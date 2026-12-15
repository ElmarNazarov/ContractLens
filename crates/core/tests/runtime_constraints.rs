//! CL-T-07: every constraint kind the schema IR models is enforced at runtime, both when JSON
//! enters (`from_json_typed`, the adapter guard) and when a computed value leaves
//! (`check_value`, the target guard). Missing and null stay distinct through a plain copy.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::forward_json;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::{Value, check_value, from_json_typed};
use serde_json::{Value as J, json};

fn num(t: &str) -> J {
    serde_json::from_str(t).unwrap()
}

fn s(min_len: u32, max_len: Option<u32>, pattern: Option<&str>, format: Option<&str>) -> Ty {
    Ty::String {
        min_len,
        max_len,
        pattern: pattern.map(String::from),
        format: format.map(String::from),
    }
}

fn dec(precision: u32, scale: u32, min: Option<&str>, max: Option<&str>, mfd: Option<u32>) -> Ty {
    Ty::Decimal {
        precision,
        scale,
        min: min.map(String::from),
        max: max.map(String::from),
        max_fraction_digits: mfd,
    }
}

fn vector(item: Ty, min_len: u32, max_len: Option<u32>, unique: bool) -> Ty {
    Ty::Vector {
        item: Box::new(item),
        min_len,
        max_len,
        unique,
    }
}

fn record(closed: bool) -> Ty {
    Ty::Record {
        fields: vec![
            Field::new("a", Ty::int(), true, false),
            Field::new("b", Ty::string(), false, true),
        ],
        closed,
    }
}

type Row = (&'static str, Ty, Vec<J>, Vec<J>);

/// (constraint, type, accepted inputs, rejected inputs)
fn table() -> Vec<Row> {
    vec![
        (
            "uniqueItems",
            vector(Ty::int(), 0, None, true),
            vec![json!([1, 2, 3]), json!([])],
            vec![json!([1, 2, 1])],
        ),
        (
            "uniqueItems (numeric equality)",
            vector(dec(18, 2, None, None, None), 0, None, true),
            vec![num("[1.5, 1.25]")],
            vec![num("[1.5, 1.50]"), json!(["1.5", "1.50"])],
        ),
        (
            "minItems",
            vector(Ty::int(), 2, None, false),
            vec![json!([1, 1])],
            vec![json!([1]), json!([])],
        ),
        (
            "maxItems",
            vector(Ty::int(), 0, Some(2), false),
            vec![json!([1, 2])],
            vec![json!([1, 2, 3])],
        ),
        (
            "string minLength",
            s(2, None, None, None),
            vec![json!("ab"), json!("\u{e9}\u{e9}")],
            vec![json!("a"), json!("")],
        ),
        (
            "string maxLength (characters, not bytes)",
            s(0, Some(2), None, None),
            vec![json!("\u{e9}\u{e9}")],
            vec![json!("abc")],
        ),
        (
            "string pattern",
            s(0, None, Some("^[A-Z]{2}[0-9]+$"), None),
            vec![json!("AB12")],
            vec![json!("ab12"), json!("AB")],
        ),
        (
            "string format date",
            s(0, None, None, Some("date")),
            vec![json!("2024-02-29")],
            vec![json!("2023-02-29"), json!("29.02.2024")],
        ),
        (
            "string format date-time",
            s(0, None, None, Some("date-time")),
            vec![json!("2024-01-01T10:00:00+01:00")],
            vec![json!("2024-01-01 10:00")],
        ),
        (
            "decimal precision",
            dec(4, 2, None, None, None),
            vec![num("99.99"), json!("-99.99")],
            vec![num("100.00"), json!("123.4")],
        ),
        (
            "decimal scale",
            dec(18, 2, None, None, None),
            vec![num("1.2"), num("1.20")],
            vec![num("1.234")],
        ),
        (
            "decimal minimum",
            dec(18, 2, Some("0.00"), None, None),
            vec![num("0"), num("0.01")],
            vec![num("-0.01")],
        ),
        (
            "decimal maximum",
            dec(18, 2, None, Some("10.00"), None),
            vec![num("10")],
            vec![num("10.01")],
        ),
        (
            "decimal maxFractionDigits",
            dec(18, 4, None, None, Some(2)),
            vec![num("1.25"), num("1.2500")],
            vec![num("1.255")],
        ),
        (
            "closed record",
            record(true),
            vec![json!({"a": 1}), json!({"a": 1, "b": null})],
            vec![json!({"a": 1, "c": 2}), json!({"b": "x"})],
        ),
        (
            "open record (undeclared properties are accepted and dropped)",
            record(false),
            vec![json!({"a": 1, "c": 2})],
            vec![json!({"c": 2})],
        ),
    ]
}

#[test]
fn constraints_are_enforced_on_input() {
    for (name, ty, good, bad) in table() {
        for g in good {
            from_json_typed(&g, &ty, "").unwrap_or_else(|e| panic!("{name}: {g} rejected: {e}"));
        }
        for b in bad {
            let e = from_json_typed(&b, &ty, "")
                .err()
                .unwrap_or_else(|| panic!("{name}: {b} accepted"));
            assert_eq!(e.code, "E_DOMAIN", "{name}: {b}");
        }
    }
    // An open record drops what it does not declare (core#2: reversible modes refuse such
    // records unless they are closed).
    let v = from_json_typed(&json!({"a": 1, "c": 2}), &record(false), "").unwrap();
    assert_eq!(v.to_json(), json!({"a": 1}));
}

/// The same type without the constraint under test, so the rejected inputs can be built as
/// computed values.
fn relax(t: &Ty) -> Ty {
    match t {
        Ty::Vector { item, .. } => vector((**item).clone(), 0, None, false),
        Ty::String { .. } => Ty::string(),
        Ty::Decimal { scale, .. } => dec(18, (*scale).max(3), None, None, None),
        t => t.clone(),
    }
}

#[test]
fn constraints_are_enforced_on_computed_values() {
    for (name, ty, good, bad) in table() {
        for g in good {
            let v = from_json_typed(&g, &ty, "").unwrap();
            check_value(&v, &ty, "").unwrap_or_else(|e| panic!("{name}: {g}: {e}"));
        }
        if matches!(ty, Ty::Record { .. }) {
            continue; // records: below
        }
        for b in bad {
            let v = from_json_typed(&b, &relax(&ty), "")
                .unwrap_or_else(|e| panic!("{name}: {b} not representable: {e}"));
            assert!(
                check_value(&v, &ty, "").is_err(),
                "{name}: computed {b} passed the target guard"
            );
        }
    }
    let rec = |kv: &[(&str, Value)]| {
        Value::Rec(
            kv.iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    };
    // Undeclared field: rejected by a closed target, tolerated by an open one.
    let extra = rec(&[("a", Value::Int(1)), ("z", Value::Int(2))]);
    assert!(check_value(&extra, &record(true), "").is_err());
    assert!(check_value(&extra, &record(false), "").is_ok());
    // Required field missing, and null in a non-nullable field.
    assert!(check_value(&rec(&[("b", Value::Null)]), &record(true), "").is_err());
    assert!(check_value(&rec(&[("a", Value::Null)]), &record(true), "").is_err());
}

#[test]
fn missing_and_null_survive_a_plain_copy() {
    let field = |name: &str| Field::new(name, Ty::string(), false, true);
    let entity = || Ty::Record {
        fields: vec![field("a")],
        closed: true,
    };
    let mut src = SchemaIr::new("s", "test", "1", "sha256:s".into());
    src.entities.insert("E".into(), entity());
    let mut tgt = SchemaIr::new("t", "test", "1", "sha256:t".into());
    tgt.entities.insert("E".into(), entity());
    let text = "apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: bijective\nmapping:\n  a: {op: field, path: a}\n";
    let (spec, _) = parse_mapping(text, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &src,
        target: &tgt,
    });
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    assert_eq!(forward_json(&ir, &json!({})).unwrap(), json!({}));
    assert_eq!(
        forward_json(&ir, &json!({"a": null})).unwrap(),
        json!({"a": null})
    );
    assert_eq!(
        forward_json(&ir, &json!({"a": "x"})).unwrap(),
        json!({"a": "x"})
    );
}
