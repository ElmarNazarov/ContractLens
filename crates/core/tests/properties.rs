//! Property tests (CL-T-12, CL-NFR-04, CL-FR-13): canonical JSON is a fixed point, typed
//! decode/encode round-trips, spec digests ignore formatting and key order, and the parser,
//! type checker and interpreter never panic on generated input.
use contractlens_core::dsl::{from_json_value, parse_mapping};
use contractlens_core::interp::forward_json;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::{canonical_json, from_json_typed, to_json_typed};
use proptest::prelude::*;
use serde_json::{Map, Value as J, json};

fn cfg() -> ProptestConfig {
    ProptestConfig {
        cases: 256,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

// --- generators ------------------------------------------------------------------------------

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z][a-z0-9_]{0,6}",
        Just("x[".to_string()),
        Just("\u{e9}t\u{e9}".to_string()),
        Just("a~b/c".to_string()),
    ]
}

fn leaf_ty() -> impl Strategy<Value = Ty> {
    prop_oneof![
        Just(Ty::Bool),
        (-1000i64..1000, 0i64..1000).prop_map(|(lo, w)| Ty::Int {
            min: Some(lo),
            max: Some(lo + w),
        }),
        Just(Ty::int()),
        (1u32..=18, 0u32..=6).prop_map(|(p, s)| Ty::Decimal {
            precision: p.max(s + 1),
            scale: s,
            min: None,
            max: None,
            max_fraction_digits: None,
        }),
        prop::collection::btree_set("[a-z]{1,4}", 1..4).prop_map(|v| Ty::Enum {
            values: v.into_iter().collect(),
        }),
        (0u32..3, prop::option::of(3u32..12)).prop_map(|(min_len, max_len)| Ty::String {
            min_len,
            max_len,
            pattern: None,
            format: None,
            charset: None,
        }),
        Just(Ty::Date),
    ]
}

fn arb_ty() -> impl Strategy<Value = Ty> {
    leaf_ty().prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::btree_map(
                name(),
                (inner.clone(), any::<bool>(), any::<bool>()),
                0..4
            )
            .prop_map(|m| Ty::Record {
                fields: m
                    .into_iter()
                    .map(|(n, (t, req, nul))| Field::new(&n, t, req, nul))
                    .collect(),
                closed: true,
            }),
            (inner, 0u32..2, prop::option::of(2u32..5), any::<bool>()).prop_map(
                |(item, min_len, max_len, unique)| Ty::Vector {
                    item: Box::new(item),
                    min_len,
                    max_len,
                    unique,
                }
            ),
        ]
    })
}

/// A JSON value of `ty` (not necessarily valid: uniqueness or lengths may be violated, which
/// the properties handle by checking only accepted values).
fn json_for(ty: &Ty) -> BoxedStrategy<J> {
    match ty.clone() {
        Ty::Bool => any::<bool>().prop_map(J::Bool).boxed(),
        Ty::Int { min, max } => (min.unwrap_or(-1_000_000)..=max.unwrap_or(1_000_000))
            .prop_map(|i| json!(i))
            .boxed(),
        Ty::Decimal {
            precision, scale, ..
        } => {
            let digits = precision.min(12);
            let hi = 10i64.pow(digits) - 1;
            (-hi..=hi, 0..=scale, any::<bool>())
                .prop_map(move |(u, s, as_text)| {
                    let units = u / 10i64.pow(scale - s);
                    let t = contractlens_core::decimal::fmt_decimal(units as i128, s);
                    if as_text {
                        J::String(t)
                    } else {
                        serde_json::from_str(&t).unwrap()
                    }
                })
                .boxed()
        }
        Ty::Enum { values } => prop::sample::select(values).prop_map(J::String).boxed(),
        Ty::String {
            min_len, max_len, ..
        } => {
            let hi = max_len.unwrap_or(8) as usize;
            prop::collection::vec(prop::char::range('a', '\u{f0}'), min_len as usize..=hi)
                .prop_map(|c| J::String(c.into_iter().collect()))
                .boxed()
        }
        Ty::Date => (1u32..=9999, 1u32..=12, 1u32..=28)
            .prop_map(|(y, m, d)| J::String(format!("{y:04}-{m:02}-{d:02}")))
            .boxed(),
        Ty::Record { fields, .. } => {
            let parts: Vec<BoxedStrategy<Option<(String, J)>>> = fields
                .into_iter()
                .map(|f| {
                    let n = f.name.clone();
                    let v = json_for(&f.ty);
                    let present = if f.required {
                        Just(true).boxed()
                    } else {
                        any::<bool>().boxed()
                    };
                    let null = if f.nullable {
                        any::<bool>().boxed()
                    } else {
                        Just(false).boxed()
                    };
                    (present, null, v)
                        .prop_map(move |(p, z, v)| {
                            p.then(|| (n.clone(), if z { J::Null } else { v }))
                        })
                        .boxed()
                })
                .collect();
            parts
                .prop_map(|kv| J::Object(kv.into_iter().flatten().collect::<Map<_, _>>()))
                .boxed()
        }
        Ty::Vector {
            item,
            min_len,
            max_len,
            ..
        } => prop::collection::vec(
            json_for(&item),
            min_len as usize..=max_len.unwrap_or(4) as usize,
        )
        .prop_map(J::Array)
        .boxed(),
        _ => Just(J::Null).boxed(),
    }
}

fn ty_and_json() -> impl Strategy<Value = (Ty, J)> {
    arb_ty().prop_flat_map(|t| {
        let j = json_for(&t);
        (Just(t), j)
    })
}

/// Arbitrary JSON (keys with unusual characters, exact decimals).
fn arb_json() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        Just(J::Null),
        any::<bool>().prop_map(J::Bool),
        any::<i64>().prop_map(|i| json!(i)),
        (any::<i64>(), 0u32..8).prop_map(|(u, s)| serde_json::from_str(
            &contractlens_core::decimal::fmt_decimal(u as i128, s)
        )
        .unwrap()),
        "\\PC{0,8}".prop_map(J::String),
    ];
    leaf.prop_recursive(4, 32, 5, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(J::Array),
            prop::collection::btree_map(name(), inner, 0..5)
                .prop_map(|m| J::Object(m.into_iter().collect())),
        ]
    })
}

// --- expressions over a fixed schema ----------------------------------------------------------

const FIELDS: [&str; 7] = ["i", "d", "s", "e", "b", "v", "r"];

fn fixed_schema(name: &str) -> SchemaIr {
    let dec = |scale| Ty::Decimal {
        precision: 12,
        scale,
        min: None,
        max: None,
        max_fraction_digits: None,
    };
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities.insert(
        "E".into(),
        Ty::Record {
            fields: vec![
                Field::new(
                    "i",
                    Ty::Int {
                        min: Some(-100),
                        max: Some(100),
                    },
                    true,
                    false,
                ),
                Field::new("d", dec(2), false, true),
                Field::new("s", Ty::string(), true, false),
                Field::new(
                    "e",
                    Ty::Enum {
                        values: vec!["a".into(), "b".into()],
                    },
                    true,
                    false,
                ),
                Field::new("b", Ty::Bool, true, false),
                Field::new(
                    "v",
                    Ty::Vector {
                        item: Box::new(dec(1)),
                        min_len: 0,
                        max_len: Some(4),
                        unique: false,
                    },
                    true,
                    false,
                ),
                Field::new(
                    "r",
                    Ty::Record {
                        fields: vec![Field::new("x", Ty::int(), false, false)],
                        closed: true,
                    },
                    true,
                    false,
                ),
            ],
            closed: true,
        },
    );
    s
}

fn arb_expr() -> impl Strategy<Value = J> {
    let rounding = prop::sample::select(vec![
        "exact",
        "half_even",
        "half_up",
        "half_down",
        "down",
        "up",
        "floor",
        "ceiling",
    ]);
    let leaf = prop_oneof![
        prop::sample::select(FIELDS.to_vec()).prop_map(|f| json!({"op": "field", "path": f})),
        Just(json!({"op": "field", "path": "r.x"})),
        Just(json!({"op": "field", "path": "nope"})),
        Just(json!({"op": "item"})),
        Just(json!({"op": "acc"})),
        (-50i64..50).prop_map(|i| json!({"op": "lit", "value": i})),
        (-5000i64..5000, 0u32..4).prop_map(|(u, s)| json!({"op": "lit", "value":
            serde_json::from_str::<J>(&contractlens_core::decimal::fmt_decimal(u as i128, s)).unwrap()})),
        prop::sample::select(vec!["a", "b", "zz", ""]).prop_map(|s| json!({"op": "lit", "value": s})),
        any::<bool>().prop_map(|b| json!({"op": "lit", "value": b})),
    ];
    leaf.prop_recursive(5, 48, 3, move |inner| {
        let r = rounding.clone();
        let bin = prop::sample::select(vec![
            "add", "sub", "mul", "eq", "ne", "lt", "le", "gt", "ge",
        ]);
        let un = prop::sample::select(vec![
            "not", "neg", "is_missing", "is_null", "is_present", "len", "to_string", "parse_int",
            "ts_date",
        ]);
        prop_oneof![
            (bin, inner.clone(), inner.clone()).prop_map(|(op, a, b)| json!({"op": op, "a": a, "b": b})),
            (un, inner.clone()).prop_map(|(op, v)| json!({"op": op, "value": v})),
            (inner.clone(), inner.clone(), inner.clone())
                .prop_map(|(c, t, e)| json!({"op": "if", "cond": c, "then": t, "else": e})),
            prop::collection::vec(inner.clone(), 0..3).prop_map(|a| json!({"op": "and", "args": a})),
            prop::collection::vec(inner.clone(), 0..3).prop_map(|a| json!({"op": "vector", "items": a})),
            prop::collection::vec(inner.clone(), 1..3).prop_map(|a| json!({"op": "concat", "parts": a})),
            (inner.clone(), 0u32..5, r.clone())
                .prop_map(|(v, s, m)| json!({"op": "rescale", "value": v, "scale": s, "rounding": m})),
            (inner.clone(), -3i64..4, -1i64..4, 0u32..4, r)
                .prop_map(|(v, n, d, s, m)| json!({"op": "scale_ratio", "value": v, "numer": n, "denom": d, "scale": s, "rounding": m})),
            (inner.clone(), 0u32..4).prop_map(|(v, s)| json!({"op": "exact_minor_units", "value": v, "scale": s})),
            (inner.clone(), 0u32..4).prop_map(|(v, s)| json!({"op": "from_minor_units", "value": v, "scale": s})),
            (inner.clone(), inner.clone(), inner.clone())
                .prop_map(|(v, m, n)| json!({"op": "coalesce", "value": v, "on_missing": m, "on_null": n})),
            (inner.clone(), inner.clone()).prop_map(|(v, b)| json!({"op": "vmap", "value": v, "body": b})),
            (inner.clone(), inner.clone(), inner.clone())
                .prop_map(|(v, i, b)| json!({"op": "fold", "value": v, "init": i, "body": b, "loss": "sum"})),
            (inner.clone(), 0u32..3).prop_map(|(v, i)| json!({"op": "index", "value": v, "index": i})),
            inner.clone().prop_map(|v| json!({"op": "map_enum", "value": v, "cases": {"a": "x", "b": "y"}})),
            inner.clone().prop_map(|v| json!({"op": "get", "value": v, "path": "x"})),
            inner.clone().prop_map(|v| json!({"op": "split", "value": v, "sep": ",", "max_parts": 3})),
            inner.prop_map(|v| json!({"op": "cast_exact", "value": v, "to": {"kind": "int"}})),
        ]
    })
}

fn mapping_ast(mode: &str, outputs: Vec<(String, J)>) -> J {
    json!({
        "apiVersion": "contractlens.io/v1",
        "source": "s#E",
        "target": "t#E",
        "mode": mode,
        "mapping": J::Object(outputs.into_iter().collect()),
    })
}

/// Minimal YAML (flow style) rendering of a JSON value, with keys in the given order.
fn yaml(v: &J, reverse: bool) -> String {
    match v {
        J::Object(m) => {
            let mut kv: Vec<(&String, &J)> = m.iter().collect();
            if reverse {
                kv.reverse();
            }
            let inner: Vec<String> = kv
                .into_iter()
                .map(|(k, v)| {
                    format!(
                        "{}: {}",
                        serde_json::to_string(k).unwrap(),
                        yaml(v, reverse)
                    )
                })
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
        J::Array(a) => format!(
            "[{}]",
            a.iter()
                .map(|x| yaml(x, reverse))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        J::String(s) => serde_json::to_string(s).unwrap(),
        other => other.to_string(),
    }
}

// --- properties ---------------------------------------------------------------------------------

proptest! {
    #![proptest_config(cfg())]

    #[test]
    fn canonical_json_is_a_fixed_point(j in arb_json()) {
        let c = canonical_json(&j);
        let back: J = serde_json::from_str(&c).unwrap();
        prop_assert_eq!(canonical_json(&back), c);
    }

    #[test]
    fn typed_decode_encode_round_trips((ty, j) in ty_and_json()) {
        if let Ok(v) = from_json_typed(&j, &ty, "") {
            let out = to_json_typed(&v, &ty);
            let again = from_json_typed(&out, &ty, "").expect("encoded value decodes");
            prop_assert_eq!(&again, &v);
            prop_assert_eq!(canonical_json(&to_json_typed(&again, &ty)), canonical_json(&out));
        }
    }

    #[test]
    fn spec_digest_ignores_format_and_key_order(
        outs in prop::collection::btree_map(prop::sample::select(FIELDS.to_vec()), arb_expr(), 1..4),
        mode in prop::sample::select(vec!["preserve_selected", "bijective", "explicit_loss"]),
    ) {
        let ast = mapping_ast(mode, outs.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        let l = Limits::for_mappings();
        let from_ast = from_json_value(&ast, &l);
        let json_text = serde_json::to_string_pretty(&ast).unwrap();
        let a = parse_mapping(&json_text, &l);
        let b = parse_mapping(&yaml(&ast, false), &l);
        let c = parse_mapping(&yaml(&ast, true), &l);
        match (from_ast, a, b, c) {
            (Ok(s0), Ok((s1, _)), Ok((s2, _)), Ok((s3, _))) => {
                prop_assert_eq!(s0.digest(), s1.digest());
                prop_assert_eq!(s1.digest(), s2.digest());
                prop_assert_eq!(s2.digest(), s3.digest());
            }
            (Err(_), Err(_), Err(_), Err(_)) => {}
            (x, y, z, w) => prop_assert!(false, "formats disagree: {:?} {:?} {:?} {:?}",
                x.is_ok(), y.is_ok(), z.is_ok(), w.is_ok()),
        }
    }

    #[test]
    fn compile_and_run_never_panic(
        outs in prop::collection::btree_map(prop::sample::select(FIELDS.to_vec()), arb_expr(), 1..4),
        mode in prop::sample::select(vec!["preserve_selected", "bijective", "explicit_loss", "lens"]),
        input in json_for(&fixed_schema("s").entities["E"].clone()),
    ) {
        let ast = mapping_ast(mode, outs.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        if let Ok(spec) = from_json_value(&ast, &Limits::for_mappings()) {
            let (s, t) = (fixed_schema("s"), fixed_schema("t"));
            let (ir, _) = compile(&CompileInput { spec: &spec, source: &s, target: &t });
            if let Some(ir) = ir {
                prop_assert!(ir.validate().is_ok(), "compiler output must validate");
                let _ = forward_json(&ir, &input);
                let _ = forward_json(&ir, &json!({}));
            }
        }
    }

    #[test]
    fn parsing_arbitrary_text_never_panics(text in "\\PC{0,200}") {
        let _ = parse_mapping(&text, &Limits::for_mappings());
    }

    #[test]
    fn parsing_mutated_mappings_never_panics(
        cut in 0usize..400,
        insert in prop::sample::select(vec!["", "[", "]", "{", "}", ":", "- ", "\n  ", "'", "\"", "&a", "*a", "!!str ", "\u{e9}", "~", "#", "?", "|"]),
    ) {
        let base = "apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: bijective\ndomain:\n  $: {closed: true}\npreserve: [i, {path: d, tolerance: '0.01'}]\nmapping:\n  i: {op: field, path: i}\n  d:\n    op: rescale\n    value: {op: field, path: d}\n    scale: 2\n    rounding: half_even\n";
        let mut cut = cut.min(base.len());
        while !base.is_char_boundary(cut) {
            cut -= 1;
        }
        let text = format!("{}{}{}", &base[..cut], insert, &base[cut..]);
        if let Ok((spec, parsed)) = parse_mapping(&text, &Limits::for_mappings()) {
            let (s, t) = (fixed_schema("s"), fixed_schema("t"));
            let (_, mut d) = compile(&CompileInput { spec: &spec, source: &s, target: &t });
            contractlens_core::dsl::attach_spans(&parsed, &mut d);
        }
    }
}
