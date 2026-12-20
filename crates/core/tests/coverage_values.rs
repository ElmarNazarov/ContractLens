//! Exact values at the edges of the grammar, the schema types and decimal arithmetic
//! (CL-FR-07, CL-FR-11, CL-NFR-02, CL-NFR-18).
use contractlens_core::decimal::{
    Rounding, div_round, fmt_decimal, parse_decimal, pow10, rescale_exact, rescale_round,
};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty, parse_date, parse_timestamp};
use contractlens_core::srcmap::parse;
use contractlens_core::value::{
    Value, canonical_json, check_value, from_json_typed, path_of, to_json_typed,
};
use serde_json::json;
use std::collections::BTreeMap;

// --- source map --------------------------------------------------------------------------

/// Plain scalars are numbers only in JSON number syntax; everything else stays text.
#[test]
fn plain_scalars_are_numbers_only_in_json_syntax() {
    for (text, units, scale) in [
        ("0", 0, 0),
        ("-12", -12, 0),
        ("-0.5", -5, 1),
        ("1E3", 1000, 0),
        ("1e+3", 1000, 0),
        ("15e-1", 15, 1),
        ("1.50", 150, 2),
    ] {
        let p = parse(&format!("a: {text}\n"), &Limits::default()).unwrap();
        let v = &p.value["a"];
        assert!(v.is_number(), "{text} -> {v}");
        assert_eq!(
            parse_decimal(&v.to_string()).unwrap(),
            (units, scale),
            "{text}"
        );
    }
    for text in [
        "1.", "1.x", "1e", "1e+", "1ex", "1e5x", "-x", "007", "0x10", "1_000", ".5", "+1", "1.2.3",
    ] {
        let p = parse(&format!("a: {text}\n"), &Limits::default()).unwrap();
        assert_eq!(p.value["a"], json!(text), "{text}");
    }
    for (text, want) in [
        ("~", json!(null)),
        ("NULL", json!(null)),
        ("", json!(null)),
        ("True", json!(true)),
        ("FALSE", json!(false)),
        ("'1'", json!("1")),
        ("\"true\"", json!("true")),
        ("yes", json!("yes")),
    ] {
        let p = parse(&format!("a: {text}\n"), &Limits::default()).unwrap();
        assert_eq!(p.value["a"], want, "{text}");
    }
}

#[test]
fn keys_must_be_scalars_and_keep_their_text() {
    let l = Limits::default();
    for text in ["? [a, b]\n: 1\n", "? {a: 1}\n: 1\n", "{[a]: 1}"] {
        let e = parse(text, &l).unwrap_err();
        assert_eq!(e.code, "YAML_KEY", "{text}");
        assert_eq!(e.span.unwrap().line, 1, "{text}");
    }
    let p = parse("1: a\ntrue: b\na/b~c: {x: 1}\n", &l).unwrap();
    assert_eq!(p.value, json!({"1": "a", "true": "b", "a/b~c": {"x": 1}}));
    assert_eq!(p.spans["/a~1b~0c/x"].line, 3);
    for (text, code) in [
        ("a: &x [1]\n", "YAML_TAG"),
        ("a: !t {b: 1}\n", "YAML_TAG"),
        ("- *x\n", "SYNTAX"),
        ("a: [1\n", "SYNTAX"),
    ] {
        assert_eq!(parse(text, &l).unwrap_err().code, code, "{text}");
    }
    assert_eq!(parse("", &l).unwrap().value, json!(null));
}

#[test]
fn limits_apply_exactly_at_the_bound() {
    let l = Limits {
        max_bytes: 12,
        max_nodes: 4,
        max_depth: 2,
        ..Limits::default()
    };
    assert!(parse("[1, 2, 3]", &l).is_ok());
    assert_eq!(parse("[1, 2, 3, 4]", &l).unwrap_err().code, "LIMIT_NODES");
    assert!(parse("[[1]]", &l).is_ok());
    assert_eq!(parse("[[[1]]]", &l).unwrap_err().code, "LIMIT_DEPTH");
    assert_eq!(parse("[{a: {}}]", &l).unwrap_err().code, "LIMIT_DEPTH");
    let e = parse("[1, 2, 3]    ", &l).unwrap_err();
    assert_eq!(e.code, "LIMIT_BYTES");
    assert!(e.message.contains("13 bytes; limit is 12"), "{}", e.message);
}

#[test]
fn a_span_is_that_of_the_nearest_node_in_the_document() {
    let p = parse("a:\n  b: 1\nc: [x, y]\n", &Limits::default()).unwrap();
    let line = |s: Option<contractlens_core::diag::Span>| s.map(|s| s.line);
    assert_eq!(line(p.span_of("/a/b/deeper")), Some(2));
    assert_eq!(line(p.span_of("/nowhere/x")), Some(1));
    assert_eq!(line(p.span_of("")), Some(1));
    assert_eq!(line(p.span_within("/c/1/z")), Some(3));
    assert_eq!(line(p.span_within("")), Some(1));
    for absent in ["/nowhere/x", "/nowhere", "nowhere"] {
        assert_eq!(p.span_within(absent), None, "{absent}");
    }
}

// --- decimals ----------------------------------------------------------------------------

#[test]
fn decimal_text_is_exact_or_refused() {
    let nines = "9".repeat(36);
    let digits37 = "1".repeat(37);
    let long = "0".repeat(81);
    let (max, overflow) = (format!("{nines}e0"), format!("{nines}e5"));
    for (text, want) in [
        ("+5", (5, 0)),
        (" 5. ", (5, 0)),
        (".5", (5, 1)),
        ("000000000000000000000000000000000000000000001", (1, 0)),
        ("1e36", (pow10(36).unwrap(), 0)),
        ("1e-36", (1, 36)),
        (max.as_str(), (pow10(36).unwrap() - 1, 0)),
        ("-0.0", (0, 1)),
    ] {
        assert_eq!(parse_decimal(text), Ok(want), "{text}");
    }
    for (text, want) in [
        ("", "invalid decimal"),
        ("  ", "invalid decimal"),
        ("-", "invalid decimal"),
        (".", "invalid decimal"),
        ("1x", "invalid decimal literal"),
        ("1.x", "invalid decimal literal"),
        ("1e", "invalid exponent"),
        ("1e1.5", "invalid exponent"),
        ("1e37", "exponent too large"),
        ("1e-37", "scale too large"),
        (long.as_str(), "invalid decimal"),
        (digits37.as_str(), "too many digits"),
        (overflow.as_str(), "overflow"),
    ] {
        let e = parse_decimal(text).expect_err(text);
        assert!(e.contains(want), "{text}: {e}");
    }
    assert_eq!(pow10(37), None);
    assert_eq!(rescale_exact(1, 0, 37), None);
    assert_eq!(rescale_exact(0, 37, 0), None);
    assert_eq!(rescale_exact(i128::MAX, 0, 1), None);
    assert_eq!(rescale_round(125, 2, 1, Rounding::HalfEven), Some(12));
    assert_eq!(rescale_round(125, 2, 4, Rounding::Exact), Some(12_500));
    assert_eq!(rescale_round(i128::MAX, 0, 1, Rounding::Down), None);
}

/// Every mode against an independent definition over the truncated quotient.
#[test]
fn rounding_matches_its_definition_exhaustively() {
    use Rounding::*;
    for n in -60i128..=60 {
        for d in 1i128..=12 {
            let (t, rem) = (n / d, n % d);
            let away = if rem == 0 { t } else { t + n.signum() };
            let twice = 2 * rem.abs();
            for (mode, want) in [
                (Exact, (rem == 0).then_some(t)),
                (Down, Some(t)),
                (Up, Some(away)),
                (Floor, Some(if rem < 0 { away } else { t })),
                (Ceiling, Some(if rem > 0 { away } else { t })),
                (HalfUp, Some(if twice >= d { away } else { t })),
                (HalfDown, Some(if twice > d { away } else { t })),
                (
                    HalfEven,
                    Some(if twice > d || (twice == d && t % 2 != 0) {
                        away
                    } else {
                        t
                    }),
                ),
            ] {
                assert_eq!(div_round(n, d, mode), want, "{n}/{d} {mode:?}");
            }
        }
    }
}

#[test]
fn formatted_decimals_parse_back_to_the_same_units() {
    for units in [0, 1, -1, 9, -10, 99, 100, -12_345, i64::MAX as i128] {
        for scale in [0u32, 1, 2, 5, 18] {
            let text = fmt_decimal(units, scale);
            assert_eq!(parse_decimal(&text), Ok((units, scale)), "{text}");
        }
    }
}

// --- dates and timestamps ----------------------------------------------------------------

#[test]
fn calendar_dates_are_validated() {
    for (text, want) in [
        ("2000-02-29", (2000, 2, 29)),
        ("2023-12-31", (2023, 12, 31)),
        ("2024-04-30", (2024, 4, 30)),
        ("0000-01-01", (0, 1, 1)),
    ] {
        assert_eq!(parse_date(text), Some(want), "{text}");
    }
    for text in [
        "2023-02-29",
        "1900-02-29",
        "2024-04-31",
        "2024-01-32",
        "2024-13-01",
        "2024-00-01",
        "2024-01-00",
        "2024-1-001",
        "2024/01-01",
        "2024-01/01",
        "20x4-01-01",
        "2024-0x-01",
        "2024-01-0x",
        "2024-01-011",
        "",
    ] {
        assert_eq!(parse_date(text), None, "{text}");
    }
}

#[test]
fn timestamps_need_a_full_time_and_an_offset() {
    for (text, secs, offset) in [
        ("2024-01-01T00:00:00Z", 0, 0),
        ("2024-01-01t23:59:60z", 86_400, 0),
        ("2024-01-01T01:02:03.123456789+01:30", 3723, 5400),
        ("2024-01-01T01:02:03-23:59", 3723, -86_340),
    ] {
        assert_eq!(
            parse_timestamp(text),
            Some(((2024, 1, 1), secs, offset)),
            "{text}"
        );
    }
    for text in [
        "2024-01-01T00:00:00",
        "2024-01-01T00:00:0Z",
        "2024-01-01 00:00:00Z",
        "2024-13-01T00:00:00Z",
        "2024-01-01T00-00:00Z",
        "2024-01-01T00:00-00Z",
        "2024-01-01T24:00:00Z",
        "2024-01-01T00:60:00Z",
        "2024-01-01T00:00:61Z",
        "2024-01-01Tx0:00:00Z",
        "2024-01-01T00:x0:00Z",
        "2024-01-01T00:00:x0Z",
        "2024-01-01T00:00:00.Z",
        "2024-01-01T00:00:00.1234567890Z",
        "2024-01-01T00:00:00+0100",
        "2024-01-01T00:00:00+01-00",
        "2024-01-01T00:00:00*01:00",
        "2024-01-01T00:00:00+24:00",
        "2024-01-01T00:00:00+01:60",
        "2024-01-01T00:00:00+x1:00",
        "2024-01-01T00:00:00+01:x0",
    ] {
        assert_eq!(parse_timestamp(text), None, "{text}");
    }
}

// --- schema types ------------------------------------------------------------------------

fn text(min_len: u32, max_len: Option<u32>, pattern: Option<&str>, format: Option<&str>) -> Ty {
    Ty::String {
        min_len,
        max_len,
        pattern: pattern.map(String::from),
        format: format.map(String::from),
        charset: None,
    }
}

fn ident(max_len: Option<u32>, pattern: Option<&str>) -> Ty {
    Ty::Identifier {
        namespace: "n".into(),
        max_len,
        pattern: pattern.map(String::from),
    }
}

fn dec(scale: u32, min: Option<&str>, max: Option<&str>, digits: Option<u32>) -> Ty {
    Ty::Decimal {
        precision: 6,
        scale,
        min: min.map(String::from),
        max: max.map(String::from),
        max_fraction_digits: digits,
    }
}

fn en(v: &[&str]) -> Ty {
    Ty::Enum {
        values: v.iter().map(|s| s.to_string()).collect(),
    }
}

fn rec(fields: Vec<Field>, closed: bool) -> Ty {
    Ty::Record { fields, closed }
}

#[test]
fn string_constraints_count_characters_and_match_whole_values() {
    for (ty, good, bad) in [
        (
            text(2, Some(3), None, None),
            vec!["ab", "\u{e9}\u{e9}\u{e9}"],
            vec![("a", "shorter than 2"), ("abcd", "longer than 3")],
        ),
        (
            text(0, None, Some("[a-z]+"), None),
            vec!["abc"],
            vec![("abc1", "does not match pattern"), ("", "does not match")],
        ),
        (
            text(0, None, Some("("), None),
            vec![],
            vec![("a", "unsupported pattern")],
        ),
        (
            text(0, None, None, Some("date")),
            vec!["2024-01-31"],
            vec![("2024-01-32", "not an ISO date")],
        ),
        (
            text(0, None, None, Some("date-time")),
            vec!["2024-01-31T00:00:00Z"],
            vec![("2024-01-31", "not an RFC 3339")],
        ),
        (
            ident(Some(3), Some("[0-9]+")),
            vec!["007"],
            vec![
                ("", "must not be empty"),
                ("0007", "longer than 3"),
                ("a", "does not match pattern"),
            ],
        ),
        (
            ident(None, None),
            vec!["x"],
            vec![("", "must not be empty")],
        ),
        (en(&["a", "b"]), vec!["b"], vec![("c", "not in enum")]),
        (
            Ty::timestamp(),
            vec!["2024-01-31T00:00:00Z"],
            vec![("x", "not an RFC 3339 timestamp")],
        ),
        (Ty::Bool, vec!["anything"], vec![]),
    ] {
        for s in good {
            assert_eq!(ty.check_string(s), Ok(()), "{ty:?} {s}");
        }
        for (s, want) in bad {
            let e = ty.check_string(s).expect_err(s);
            assert!(e.contains(want), "{ty:?} {s}: {e}");
        }
    }
}

#[test]
fn decimal_bounds_round_inwards() {
    // 1.005 <= x <= 2.009 at scale 2 is 1.01 ..= 2.00.
    let t = dec(2, Some("1.005"), Some("2.009"), None);
    assert_eq!(t.decimal_unit_bounds(), Some((101, 200)));
    let t = dec(2, Some("-1.005"), Some("-0.5"), None);
    assert_eq!(t.decimal_unit_bounds(), Some((-100, -50)));
    assert_eq!(
        dec(2, None, None, None).decimal_unit_bounds(),
        Some((-999_999, 999_999))
    );
    assert_eq!(Ty::int().decimal_unit_bounds(), None);
    assert_eq!(Ty::int().check_decimal_units(i128::MAX), Ok(()));
    let t = dec(3, Some("0"), None, Some(1));
    assert_eq!(t.check_decimal_units(1_200), Ok(()));
    let e = t.check_decimal_units(1_250).unwrap_err();
    assert!(e.contains("1.250 has more than 1 significant"), "{e}");
    let e = t.check_decimal_units(-1).unwrap_err();
    assert!(e.contains("-0.001 outside allowed range"), "{e}");
    assert_eq!(dec(1, None, None, Some(1)).check_decimal_units(15), Ok(()));
}

/// A bound beyond exact arithmetic excludes every value or none, depending on its side.
#[test]
fn bounds_beyond_the_decimal_range_are_not_ignored() {
    let t = |min: Option<&str>, max: Option<&str>| Ty::Decimal {
        precision: 18,
        scale: 18,
        min: min.map(String::from),
        max: max.map(String::from),
        max_fraction_digits: None,
    };
    for excluded in [t(Some("1e35"), None), t(None, Some("-1e35"))] {
        for units in [-999_999_999_999_999_999, 0, 999_999_999_999_999_999] {
            let e = excluded.check_decimal_units(units).unwrap_err();
            assert!(e.contains("outside allowed range"), "{e}");
        }
    }
    let wide = t(Some("-1e35"), Some("1e35"));
    assert_eq!(
        wide.decimal_unit_bounds(),
        t(None, None).decimal_unit_bounds()
    );
}

#[test]
fn entities_resolve_to_bounded_expansions() {
    let r = |n: &str| Ty::Ref { name: n.into() };
    let mut s = SchemaIr::new("s", "test", "1", "sha256:s".into());
    s.entities.insert("A".into(), Ty::Bool);
    assert_eq!(s.resolve_entity(None), Ok(Ty::Bool));
    let self_ref = rec(vec![Field::new("me", r("Loop"), true, false)], true);
    s.entities.insert("Loop".into(), self_ref);
    s.entities.insert("Dangling".into(), r("Gone"));
    let mut deep = Ty::Bool;
    for _ in 0..40 {
        deep = Ty::Vector {
            item: Box::new(deep),
            min_len: 0,
            max_len: None,
            unique: false,
        };
    }
    s.entities.insert("Deep".into(), deep);
    let e = s.resolve_entity(None).unwrap_err();
    assert!(e.contains("specify one of: A, Dangling, Deep, Loop"), "{e}");
    assert!(s.resolve_entity(Some("Z")).unwrap_err().contains("'Z' not"));
    for (name, at, want) in [
        ("Loop", "me", "recursive reference to 'Loop'"),
        ("Dangling", "", "unresolved reference 'Gone'"),
    ] {
        let parts = s.resolve_entity(Some(name)).unwrap().opaque_parts();
        assert_eq!(parts.len(), 1, "{name}");
        assert_eq!(parts[0].0, at);
        assert!(parts[0].1.contains(want), "{}", parts[0].1);
    }
    let parts = s.resolve_entity(Some("Deep")).unwrap().opaque_parts();
    assert_eq!(parts.len(), 1);
    assert!(parts[0].1.contains("depth limit (32)"), "{}", parts[0].1);
    // A budget shared by several resolutions is spent and then refuses further expansion.
    let mut total = 3;
    s.resolve_entity_budgeted(Some("Loop"), &mut total).unwrap();
    assert!(total < 3);
    total = 0;
    let t = s.resolve_entity_budgeted(Some("A"), &mut total).unwrap();
    assert!(t.opaque_parts()[0].1.contains("budget"), "{t:?}");
    s.root = Some("A".into());
    assert_eq!(s.resolve_entity(None), Ok(Ty::Bool));
}

#[test]
fn nested_fields_are_found_by_path_only() {
    let mut t = rec(
        vec![Field::new(
            "r",
            rec(vec![Field::new("x", Ty::Bool, true, false)], true),
            true,
            false,
        )],
        true,
    );
    assert_eq!(t.field_at(&path_of("r.x")).unwrap().ty, Ty::Bool);
    t.field_at_mut(&path_of("r.x")).unwrap().nullable = true;
    assert!(t.field_at(&path_of("r.x")).unwrap().nullable);
    for p in ["", "x", "r.y", "r.x.deeper"] {
        assert!(t.field_at(&path_of(p)).is_none(), "{p}");
        assert!(t.field_at_mut(&path_of(p)).is_none(), "{p}");
    }
    assert_eq!(t.leaf_paths(), vec![path_of("r.x")]);
}

// --- runtime values ----------------------------------------------------------------------

#[test]
fn paths_set_and_read_nested_values() {
    let mut v = Value::Int(1);
    v.set_path(&path_of("a.b"), Value::Int(2));
    v.set_path(&path_of("a.c"), Value::Null);
    assert_eq!(v.to_json(), json!({"a": {"b": 2, "c": null}}));
    assert_eq!(v.at_path(&path_of("a.b")), Value::Int(2));
    assert_eq!(v.at_path(&path_of("a.c.d")), Value::Null);
    assert_eq!(v.at_path(&path_of("a.b.d")), Value::Missing);
    assert_eq!(v.at_path(&path_of("z")), Value::Missing);
    v.set_path(&path_of("a.b"), Value::Missing);
    v.set_path(&path_of("a.c"), Value::Missing);
    assert_eq!(v.to_json(), json!({"a": {}}));
    v.set_path(&[], Value::Bool(true));
    assert_eq!(v, Value::Bool(true));
    let kinds = [
        (Value::Missing, "missing", true),
        (Value::Null, "null", true),
        (Value::Str("x".into()), "string", false),
        (Value::List(vec![]), "list", false),
    ];
    for (v, kind, absent) in kinds {
        assert_eq!((v.kind(), v.is_absent(), v.num()), (kind, absent, None));
    }
}

#[test]
fn opaque_fields_are_checked_for_presence_only() {
    let opaque = Ty::Opaque {
        reason: "map".into(),
    };
    let t = rec(
        vec![
            Field::new("o", opaque.clone(), true, false),
            Field::new("p", opaque.clone(), false, false),
            Field::new("x", Ty::int(), false, true),
        ],
        true,
    );
    let e = from_json_typed(&json!({"x": 1}), &t, "").unwrap_err();
    assert_eq!((e.code.as_str(), e.at.as_str()), ("E_DOMAIN", "o"));
    // The payload is accepted but never materialized.
    let v = from_json_typed(&json!({"o": {"any": 1}, "x": null}), &t, "").unwrap();
    assert_eq!(v, Value::Rec(BTreeMap::from([("x".into(), Value::Null)])));
    assert!(check_value(&v, &t, "").is_ok());
    for ty in [opaque, Ty::Ref { name: "R".into() }] {
        let e = from_json_typed(&json!(1), &ty, "f").unwrap_err();
        assert_eq!((e.code.as_str(), e.at.as_str()), ("E_UNSUPPORTED", "f"));
    }
}

#[test]
fn computed_values_are_checked_against_the_declared_type() {
    let int = |min, max| Ty::Int { min, max };
    let big = i64::MAX as i128 + 1;
    let d = |units, scale| Value::Dec { units, scale };
    for (v, t, want) in [
        (Value::Int(big), int(None, None), "outside 64-bit range"),
        (Value::Int(-1), int(Some(0), None), "-1 < minimum 0"),
        (Value::Int(9), int(None, Some(8)), "9 > maximum 8"),
        (Value::Int(i128::MAX), dec(2, None, None, None), "overflow"),
        (d(1005, 3), dec(2, None, None, None), "exceeds target scale"),
        (Value::Str("c".into()), en(&["a"]), "not in target enum"),
        (Value::Null, Ty::Bool, "kind null does not match type bool"),
        (Value::Bool(true), Ty::Null, "does not match type null"),
    ] {
        let e = check_value(&v, &t, "p").expect_err(want);
        assert_eq!((e.code.as_str(), e.at.as_str()), ("E_TARGET_INVALID", "p"));
        assert!(e.message.contains(want), "{want}: {}", e.message);
    }
    // Widening to the target scale is exact, for checks and for rendering.
    let t = dec(2, None, None, None);
    for (v, shown) in [
        (d(15, 1), "1.50"),
        (d(1500, 3), "1.50"),
        (Value::Int(3), "3.00"),
    ] {
        assert!(check_value(&v, &t, "").is_ok(), "{v:?}");
        assert_eq!(to_json_typed(&v, &t).to_string(), shown);
    }
    // A value that cannot be shown at the target scale keeps its own digits.
    assert_eq!(to_json_typed(&d(1005, 3), &t).to_string(), "1.005");
    let huge = Value::Int(i128::MAX);
    assert_eq!(to_json_typed(&huge, &t).to_string(), i128::MAX.to_string());
}

#[test]
fn canonical_json_sorts_keys_and_keeps_numbers() {
    let v: serde_json::Value =
        serde_json::from_str(r#"{"b":[1.50,true,null],"a":{"z":"\n","B":-0.0}}"#).unwrap();
    assert_eq!(
        canonical_json(&v),
        r#"{"a":{"B":-0.0,"z":"\n"},"b":[1.50,true,null]}"#
    );
}
