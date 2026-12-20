//! CL-T-13: decimal rescaling and ratio conversion through the reference interpreter, against
//! expected values worked out by hand (not computed by the code under test), for all eight
//! rounding modes, negative values, ties, `E_INEXACT` and overflow.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::forward_json;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use serde_json::json;

const MODES: [&str; 8] = [
    "exact",
    "half_even",
    "half_up",
    "half_down",
    "down",
    "up",
    "floor",
    "ceiling",
];

fn dec(scale: u32) -> Ty {
    Ty::Decimal {
        precision: 18,
        scale,
        min: None,
        max: None,
        max_fraction_digits: None,
    }
}

fn ir(src_scale: u32, out_scale: u32, expr: &str) -> TransformIr {
    let mut s = SchemaIr::new("s", "test", "1", "sha256:s".into());
    s.entities.insert(
        "E".into(),
        Ty::Record {
            fields: vec![Field::new("d", dec(src_scale), true, false)],
            closed: true,
        },
    );
    let mut t = SchemaIr::new("t", "test", "1", "sha256:t".into());
    t.entities.insert(
        "E".into(),
        Ty::Record {
            fields: vec![Field::new("x", dec(out_scale), true, false)],
            closed: true,
        },
    );
    let text = format!(
        "apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: preserve_selected\npreserve: [d]\nmapping:\n  x: {expr}\n"
    );
    let (spec, _) = parse_mapping(&text, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &t,
    });
    ir.unwrap_or_else(|| panic!("{expr}: {d:?}"))
}

/// Run `x = expr(d)` for each mode and compare with the expected row (`None` = `E_INEXACT`).
fn check_row(
    src_scale: u32,
    out_scale: u32,
    make: &dyn Fn(&str) -> String,
    input: &str,
    want: [Option<&str>; 8],
) {
    for (mode, want) in MODES.iter().zip(want) {
        let ir = ir(src_scale, out_scale, &make(mode));
        let got = forward_json(&ir, &json!({ "d": input }));
        match (want, got) {
            (Some(w), Ok(v)) => assert_eq!(v["x"].to_string(), w, "{input} {mode}"),
            (None, Err(e)) => assert_eq!(e.code, "E_INEXACT", "{input} {mode}"),
            (w, g) => panic!("{input} {mode}: want {w:?}, got {g:?}"),
        }
    }
}

#[test]
fn rescale_to_fewer_digits_in_every_mode() {
    let rescale = |m: &str| {
        format!("{{op: rescale, value: {{op: field, path: d}}, scale: 1, rounding: {m}}}")
    };
    //                 exact          half_even     half_up       half_down     down          up            floor         ceiling
    #[rustfmt::skip]
    let rows: [(&str, [Option<&str>; 8]); 10] = [
        ("1.25", [None, Some("1.2"), Some("1.3"), Some("1.2"), Some("1.2"), Some("1.3"), Some("1.2"), Some("1.3")]),
        ("1.35", [None, Some("1.4"), Some("1.4"), Some("1.3"), Some("1.3"), Some("1.4"), Some("1.3"), Some("1.4")]),
        ("-1.25", [None, Some("-1.2"), Some("-1.3"), Some("-1.2"), Some("-1.2"), Some("-1.3"), Some("-1.3"), Some("-1.2")]),
        ("-1.35", [None, Some("-1.4"), Some("-1.4"), Some("-1.3"), Some("-1.3"), Some("-1.4"), Some("-1.4"), Some("-1.3")]),
        ("1.26", [None, Some("1.3"), Some("1.3"), Some("1.3"), Some("1.2"), Some("1.3"), Some("1.2"), Some("1.3")]),
        ("-1.26", [None, Some("-1.3"), Some("-1.3"), Some("-1.3"), Some("-1.2"), Some("-1.3"), Some("-1.3"), Some("-1.2")]),
        ("1.24", [None, Some("1.2"), Some("1.2"), Some("1.2"), Some("1.2"), Some("1.3"), Some("1.2"), Some("1.3")]),
        ("-1.24", [None, Some("-1.2"), Some("-1.2"), Some("-1.2"), Some("-1.2"), Some("-1.3"), Some("-1.3"), Some("-1.2")]),
        ("1.20", [Some("1.2"), Some("1.2"), Some("1.2"), Some("1.2"), Some("1.2"), Some("1.2"), Some("1.2"), Some("1.2")]),
        ("-0.05", [None, Some("0.0"), Some("-0.1"), Some("0.0"), Some("0.0"), Some("-0.1"), Some("-0.1"), Some("0.0")]),
    ];
    for (input, want) in rows {
        check_row(2, 1, &rescale, input, want);
    }
    // The witness pair of the 0.01-tolerance example: 0.995 and 1.005 both round half-even to
    // 1.00.
    let rescale3 = |m: &str| {
        format!("{{op: rescale, value: {{op: field, path: d}}, scale: 2, rounding: {m}}}")
    };
    #[rustfmt::skip]
    let rows3: [(&str, [Option<&str>; 8]); 2] = [
        ("0.995", [None, Some("1.00"), Some("1.00"), Some("0.99"), Some("0.99"), Some("1.00"), Some("0.99"), Some("1.00")]),
        ("1.005", [None, Some("1.00"), Some("1.01"), Some("1.00"), Some("1.00"), Some("1.01"), Some("1.00"), Some("1.01")]),
    ];
    for (input, want) in rows3 {
        check_row(3, 2, &rescale3, input, want);
    }
}

#[test]
fn scale_ratio_in_every_mode() {
    let ratio = |n: i64, d: i64| {
        move |m: &str| {
            format!(
                "{{op: scale_ratio, value: {{op: field, path: d}}, numer: {n}, denom: {d}, scale: 2, rounding: {m}}}"
            )
        }
    };
    let thirds = ratio(1, 3);
    //                 exact          half_even      half_up        half_down      down           up             floor          ceiling
    #[rustfmt::skip]
    let rows: [(&str, [Option<&str>; 8]); 5] = [
        ("1.00", [None, Some("0.33"), Some("0.33"), Some("0.33"), Some("0.33"), Some("0.34"), Some("0.33"), Some("0.34")]),
        ("2.00", [None, Some("0.67"), Some("0.67"), Some("0.67"), Some("0.66"), Some("0.67"), Some("0.66"), Some("0.67")]),
        ("-1.00", [None, Some("-0.33"), Some("-0.33"), Some("-0.33"), Some("-0.33"), Some("-0.34"), Some("-0.34"), Some("-0.33")]),
        ("-2.00", [None, Some("-0.67"), Some("-0.67"), Some("-0.67"), Some("-0.66"), Some("-0.67"), Some("-0.67"), Some("-0.66")]),
        ("3.00", [Some("1.00"), Some("1.00"), Some("1.00"), Some("1.00"), Some("1.00"), Some("1.00"), Some("1.00"), Some("1.00")]),
    ];
    for (input, want) in rows {
        check_row(2, 2, &thirds, input, want);
    }
    let halves = ratio(1, 2);
    #[rustfmt::skip]
    let ties: [(&str, [Option<&str>; 8]); 3] = [
        ("0.01", [None, Some("0.00"), Some("0.01"), Some("0.00"), Some("0.00"), Some("0.01"), Some("0.00"), Some("0.01")]),
        ("-0.01", [None, Some("0.00"), Some("-0.01"), Some("0.00"), Some("0.00"), Some("-0.01"), Some("-0.01"), Some("0.00")]),
        ("0.03", [None, Some("0.02"), Some("0.02"), Some("0.01"), Some("0.01"), Some("0.02"), Some("0.01"), Some("0.02")]),
    ];
    for (input, want) in ties {
        check_row(2, 2, &halves, input, want);
    }
    // Unit conversion with a ratio above one: 1.25 inches in centimetres (x 254 / 100).
    let cm = ratio(254, 100);
    #[rustfmt::skip]
    let want = [None, Some("3.18"), Some("3.18"), Some("3.17"), Some("3.17"), Some("3.18"), Some("3.17"), Some("3.18")];
    check_row(2, 2, &cm, "1.25", want);
}

#[test]
fn rescale_and_ratio_overflow_is_reported() {
    let up = ir(
        0,
        2,
        "{op: rescale, value: {op: field, path: d}, scale: 2, rounding: exact}",
    );
    let e = forward_json(&up, &json!({"d": "999999999999999999"})).unwrap_err();
    assert_eq!(e.code, "E_OVERFLOW", "{e}");
    assert!(forward_json(&up, &json!({"d": "9999999999999999"})).is_ok());

    let big = ir(
        0,
        2,
        &format!(
            "{{op: scale_ratio, value: {{op: field, path: d}}, numer: {}, denom: 1, scale: 2, rounding: exact}}",
            i64::MAX
        ),
    );
    let e = forward_json(&big, &json!({"d": "999999999999999999"})).unwrap_err();
    assert_eq!(e.code, "E_OVERFLOW", "{e}");
}
