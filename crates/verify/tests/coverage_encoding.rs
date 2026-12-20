//! The SMT encoding and the witness decoder at their edges (CL-FR-19, CL-FR-20, CL-NFR-06,
//! CL-NFR-18, CL-T-18): what is outside the fragment is refused, the rest agrees with the
//! interpreter, and a model is decoded exactly or not at all.
use contractlens_core::decimal::Rounding;
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::{Node, Op, TransformIr};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty, parse_date, parse_timestamp};
use contractlens_core::typecheck::{CompileInput, compile, dec_ty};
use contractlens_core::value::{Value, from_json_typed};
use contractlens_verify::smt::{Env, Profile, Slot, Smt, StrTable, Sv, and, eq, imp, int, ite};
use contractlens_verify::smt::{not, or};
use contractlens_verify::solver::{Answer, Backend, Sexp, parse_sexps};
use contractlens_verify::witness::{Model, date_for, terms_of, ts_for};
use contractlens_verify::{Solver, conformance};
use serde_json::json;
use std::collections::BTreeMap;

fn solver() -> Solver {
    Solver::from_env().expect("a z3 solver is required for verifier tests")
}

fn en(v: &[&str]) -> Ty {
    Ty::Enum {
        values: v.iter().map(|s| s.to_string()).collect(),
    }
}

fn rec(fields: Vec<Field>, closed: bool) -> Ty {
    Ty::Record { fields, closed }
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

// --- terms -------------------------------------------------------------------------------

#[test]
fn boolean_terms_are_simplified_without_changing_their_value() {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    for (args, conj, disj) in [
        (vec![], "true", "false"),
        (vec!["p"], "p", "p"),
        (vec!["true", "p"], "p", "true"),
        (vec!["false", "p"], "false", "p"),
        (vec!["p", "q"], "(and p q)", "(or p q)"),
        (vec!["true", "false"], "false", "true"),
    ] {
        assert_eq!(and(&v(&args)), conj, "{args:?}");
        assert_eq!(or(&v(&args)), disj, "{args:?}");
    }
    assert_eq!(
        [not("true"), not("false"), not("p")],
        ["false", "true", "(not p)"]
    );
    for (c, want) in [("true", "a"), ("false", "b"), ("c", "(ite c a b)")] {
        assert_eq!(ite(c, "a", "b"), want);
    }
    assert_eq!(ite("c", "a", "a"), "a");
    assert_eq!(
        (eq("x", "x"), eq("x", "y")),
        ("true".into(), "(= x y)".into())
    );
    for (a, b, want) in [
        ("false", "q", "true"),
        ("p", "true", "true"),
        ("true", "q", "q"),
        ("p", "q", "(=> p q)"),
    ] {
        assert_eq!(imp(a, b), want);
    }
    assert_eq!((int(-7), int(0)), ("(- 7)".into(), "0".into()));
    assert_eq!(int(i128::MIN), format!("(- {})", i128::MIN.unsigned_abs()));
}

#[test]
fn solver_expressions_are_parsed_or_refused() {
    let a = |s: &str| Sexp::Atom(s.into());
    for (text, want) in [
        ("", Some(vec![])),
        (
            " a(b)\"c d\" ",
            Some(vec![a("a"), Sexp::List(vec![a("b")]), a("\"c d\"")]),
        ),
        ("\"open", Some(vec![a("\"open")])),
        ("(a", None),
        ("a)", None),
        (")(", None),
    ] {
        assert_eq!(parse_sexps(text), want, "{text}");
    }
    for (text, i, b) in [
        ("12", Some(12), None),
        ("(- 12)", Some(-12), None),
        ("(- (- 3))", Some(3), None),
        ("(+ 12)", None, None),
        ("(- 1 2)", None, None),
        ("(/ 1 2)", None, None),
        ("1.5", None, None),
        ("true", None, Some(true)),
        ("false", None, Some(false)),
        ("(true)", None, None),
    ] {
        let s = &parse_sexps(text).unwrap()[0];
        assert_eq!((s.as_int(), s.as_bool()), (i, b), "{text}");
    }
}

#[test]
fn a_solver_must_identify_itself() {
    let sh = |code: &str, name: &str| {
        let p = std::env::temp_dir().join(format!("cl-ident-{name}-{}.sh", std::process::id()));
        std::fs::write(&p, code).unwrap();
        let s = Solver::new(Backend::Python {
            python: "sh".into(),
            runner: p.to_string_lossy().into_owned(),
        });
        std::fs::remove_file(&p).ok();
        s
    };
    for (name, code, want) in [
        (
            "fails",
            "echo 4.13.0; echo no libz3 >&2; exit 3",
            "no libz3",
        ),
        ("silent", "exit 0", "solver not available"),
    ] {
        let e = sh(code, name).expect_err(name);
        assert!(e.contains(want), "{name}: {e}");
    }
    let missing = Solver::new(Backend::Binary("/nonexistent/z3".into()));
    assert!(missing.unwrap_err().contains("solver not available"));
    for (name, code, version) in [
        ("plain", "echo 4.13.3", "4.13.3"),
        ("long", "echo 'Z3 version 4.13.3 - 64 bit'", "4.13.3"),
        ("other", "echo 'custom build'", "custom build"),
    ] {
        let s = sh(code, name).expect(name);
        assert_eq!(
            (s.info.version.as_str(), s.info.mode.as_str()),
            (version, "python-runner")
        );
        // The script is gone: a solver that cannot run any more gives no answer.
        assert!(matches!(
            s.check("", &[], 100, 64, None),
            Answer::Unknown(_)
        ));
    }
}

// --- shapes outside the fragment ---------------------------------------------------------

fn node(op: Op, ty: Ty, args: Vec<Node>) -> Node {
    Node {
        op,
        ty,
        may_missing: false,
        may_null: false,
        at: "/mapping/x".into(),
        args,
    }
}

/// Intermediate representations the type checker never produces (they can only come from
/// outside the compiler) are refused by the encoder instead of being given some meaning.
#[test]
fn ill_shaped_nodes_are_outside_the_fragment() {
    let one = || node(Op::Lit { value: json!(1) }, Ty::int(), vec![]);
    let yes = || node(Op::Lit { value: json!(true) }, Ty::Bool, vec![]);
    let ratio = |numer, denom, scale| Op::ScaleRatio {
        numer,
        denom,
        scale,
        rounding: Rounding::Down,
    };
    let map = Op::MapEnum {
        cases: vec![],
        default: None,
    };
    let cast = |to: Ty| Op::CastExact { to };
    for (op, args, want) in [
        (map, vec![one()], "map_enum on non-string"),
        (Op::If, vec![one(), one(), one()], "non-boolean condition"),
        (Op::If, vec![yes(), one(), yes()], "incompatible shapes"),
        (Op::And, vec![yes(), one()], "non-boolean operand"),
        (Op::Not, vec![one()], "non-boolean operand"),
        (Op::Lt, vec![one(), yes()], "expected a number"),
        (Op::Add, vec![yes(), one()], "expected a number"),
        (Op::Neg, vec![yes()], "expected a number"),
        (Op::Len, vec![one()], "len on non-vector"),
        (Op::Index { index: 0 }, vec![one()], "index on non-vector"),
        (Op::Vmap, vec![one(), one()], "vmap on non-vector"),
        (Op::Item { depth: 0 }, vec![], "item scope"),
        (
            Op::Complement { path: vec![] },
            vec![],
            "complement not available",
        ),
        (
            Op::Get {
                path: vec!["a".into()],
            },
            vec![one()],
            "path through non-record",
        ),
        (
            Op::Lit {
                value: json!({"a": 1}),
            },
            vec![],
            "composite literal",
        ),
        (ratio(i64::MAX, 1, 36), vec![one()], "overflow i128"),
        (ratio(1, 0, 2), vec![one()], "non-positive ratio"),
        (ratio(1, -5, 2), vec![one()], "non-positive ratio"),
        (cast(Ty::Date), vec![one()], "cast outside"),
        (Op::Concat, vec![], "'concat' is runtime-only"),
    ] {
        let mut smt = Smt::new(StrTable::new(), Profile::default());
        let input = Slot {
            pres: "true".into(),
            null: "false".into(),
            v: Sv::Rec(BTreeMap::new()),
        };
        let mut env = Env {
            input: &input,
            complement: None,
            items: vec![],
        };
        let shown = format!("{op:?}");
        let e = smt
            .encode(&node(op, Ty::int(), args), &mut env)
            .err()
            .unwrap_or_else(|| panic!("{shown} was encoded"));
        assert!(e.reason.contains(want), "{shown}: {}", e.reason);
        assert_eq!(e.at, "/mapping/x", "{shown}");
    }
}

#[test]
fn values_are_never_valid_for_a_type_of_another_shape() {
    let mut smt = Smt::new(StrTable::new(), Profile::default());
    for (ty, want) in [
        (Ty::Null, "null-typed value"),
        (Ty::Ref { name: "R".into() }, "unsupported type ref"),
        (opaque(), "unsupported type opaque"),
        (vec_of(Ty::Bool, 9, None, false), "minimum length exceeds"),
        (
            vec_of(Ty::Bool, 9, Some(20), false),
            "minimum length exceeds",
        ),
        (
            rec(vec![Field::new("x", Ty::Null, true, false)], true),
            "null-typed",
        ),
    ] {
        let e = smt.declare(&ty, true, false, "a").expect_err(want);
        assert!(e.reason.contains(want), "{}", e.reason);
        assert!(e.at.starts_with('a'), "{}", e.at);
    }
    let present = |v| Slot {
        pres: "true".into(),
        null: "false".into(),
        v,
    };
    let num = |scale| Sv::N {
        t: "5".into(),
        scale,
    };
    let text = |pattern: Option<&str>, format: Option<&str>| Ty::String {
        min_len: 0,
        max_len: None,
        pattern: pattern.map(String::from),
        format: format.map(String::from),
        charset: None,
    };
    let s = || Sv::S {
        id: "0".into(),
        len: "0".into(),
    };
    let id = Ty::Identifier {
        namespace: "n".into(),
        max_len: None,
        pattern: Some("a".into()),
    };
    for (v, ty, want) in [
        (num(3), dec_ty(2), "exceeds target scale"),
        (num(1), Ty::int(), "does not match type int"),
        (num(0), Ty::Bool, "does not match type bool"),
        (s(), text(Some("a"), None), "outside the certified fragment"),
        (
            s(),
            text(None, Some("date")),
            "outside the certified fragment",
        ),
        (s(), id, "outside the certified fragment"),
    ] {
        let e = smt
            .valid(&present(v), true, false, &ty, "t")
            .expect_err(want);
        assert!(e.reason.contains(want), "{}", e.reason);
    }
    // A required field the value lacks makes it invalid; an undeclared one does so exactly
    // when the record is closed; an opaque part is recorded as unchecked.
    let v = present(Sv::Rec(BTreeMap::from([(
        "y".to_string(),
        present(num(0)),
    )])));
    let x = |required| vec![Field::new("x", Ty::int(), required, false)];
    let mut valid = |t: &Ty| smt.valid(&v, true, false, t, "t").unwrap();
    assert_eq!(valid(&rec(x(true), false)), "false");
    assert_eq!(valid(&rec(x(false), false)), "true");
    assert_eq!(valid(&rec(x(false), true)), "false");
    assert_eq!(valid(&opaque()), "true");
    assert_eq!(
        valid(&rec(vec![Field::new("y", opaque(), true, false)], true)),
        "true"
    );
    assert_eq!(smt.unchecked.len(), 2, "{:?}", smt.unchecked);
}

// --- agreement with the interpreter ------------------------------------------------------

fn schema(ty: Ty) -> SchemaIr {
    let mut s = SchemaIr::new("s", "test", "1", "sha256:s".into());
    s.entities.insert("E".into(), ty);
    s
}

fn build(body: &str, s: &Ty, t: &Ty) -> TransformIr {
    let yaml = format!("apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\n{body}");
    let (spec, _) = parse_mapping(&yaml, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &schema(s.clone()),
        target: &schema(t.clone()),
    });
    ir.unwrap_or_else(|| panic!("{d:#?}"))
}

/// Conversions at and beyond their exact range: same value or same refusal on both sides.
#[test]
fn conversions_agree_with_the_interpreter_at_their_edges() {
    let solver = solver();
    let digits = |scale, max_fraction_digits| Ty::Decimal {
        precision: 18,
        scale,
        min: None,
        max: None,
        max_fraction_digits,
    };
    let src = rec(
        vec![
            Field::new("d", digits(3, Some(3)), true, false),
            Field::new("i", Ty::int(), true, false),
            Field::new("b", Ty::Bool, true, false),
            Field::new("v", vec_of(Ty::int(), 0, Some(3), true), true, false),
        ],
        true,
    );
    let d = "{op: field, path: d}";
    let i = "{op: field, path: i}";
    let exprs = [
        (
            format!("{{op: rescale, value: {d}, scale: 2, rounding: exact}}"),
            digits(2, None),
        ),
        (
            format!("{{op: rescale, value: {d}, scale: 4, rounding: exact}}"),
            digits(4, None),
        ),
        (
            format!(
                "{{op: cast_exact, value: {d}, to: {{kind: decimal, precision: 9, scale: 2}}}}"
            ),
            digits(2, None),
        ),
        (
            format!(
                "{{op: cast_exact, value: {d}, to: {{kind: decimal, precision: 9, scale: 5, maxFractionDigits: 2}}}}"
            ),
            digits(5, None),
        ),
        (
            format!("{{op: cast_exact, value: {d}, to: {{kind: int, min: 0, max: 9}}}}"),
            Ty::int(),
        ),
        (
            format!("{{op: exact_minor_units, value: {d}, scale: 2}}"),
            Ty::int(),
        ),
        (
            format!("{{op: exact_minor_units, value: {i}, scale: 2}}"),
            Ty::int(),
        ),
        (
            format!("{{op: mul, a: {i}, b: {{op: lit, value: 3}}}}"),
            Ty::int(),
        ),
        (
            format!("{{op: mul, a: {{op: lit, value: 3}}, b: {i}}}"),
            Ty::int(),
        ),
        (
            format!(
                "{{op: if, cond: {{op: field, path: b}}, then: {{op: lit, value: null}}, else: {i}}}"
            ),
            Ty::int(),
        ),
        (
            format!(
                "{{op: if, cond: {{op: field, path: b}}, then: {i}, else: {{op: lit, value: null}}}}"
            ),
            Ty::int(),
        ),
        (
            "{op: index, value: {op: field, path: v}, index: 1}".to_string(),
            Ty::int(),
        ),
        (
            "{op: index, value: {op: field, path: v}, index: 9}".to_string(),
            Ty::int(),
        ),
    ];
    let big = i64::MAX;
    let inputs = [
        json!({"d": 1.005, "i": 5, "b": true, "v": []}),
        json!({"d": 1.250, "i": -5, "b": false, "v": [1, 2]}),
        json!({"d": -3.000, "i": big, "b": false, "v": [1, 2, 3]}),
        json!({"d": 0.000, "i": big / 3 + 1, "b": true, "v": [7]}),
    ];
    for (e, ty) in exprs {
        let tgt = rec(vec![Field::new("out", ty, true, true)], true);
        let ir = build(
            &format!("mode: preserve_selected\nmapping:\n  out: {e}\n"),
            &src,
            &tgt,
        );
        for x in &inputs {
            let v = from_json_typed(x, &src, "").unwrap();
            let r = conformance::agrees(std::slice::from_ref(&ir), &v, &solver);
            assert_eq!(r, Ok(true), "{e} on {x}");
        }
    }
}

// --- models ------------------------------------------------------------------------------

#[test]
fn only_declared_variables_are_requested_and_only_once() {
    let slot = |pres: &str, v| Slot {
        pres: pres.into(),
        null: "false".into(),
        v,
    };
    let n = |t: &str| Sv::N {
        t: t.into(),
        scale: 0,
    };
    let s = || Sv::S {
        id: "v3".into(),
        len: "(slen v3)".into(),
    };
    let v = || Sv::Vec {
        len: "v4".into(),
        items: vec![slot("true", n("v5"))],
    };
    let field = |name: &str, ty| Field::new(name, ty, true, false);
    let ty = rec(
        vec![
            field("a", Ty::int()),
            field("const", Ty::int()),
            field("s", Ty::string()),
            field("s2", Ty::string()),
            field("v", vec_of(Ty::int(), 0, None, false)),
            field("v2", vec_of(Ty::int(), 0, None, false)),
            field("again", Ty::int()),
            field("absent", Ty::int()),
        ],
        true,
    );
    let x = slot(
        "v0",
        Sv::Rec(BTreeMap::from([
            ("a".into(), slot("v1", n("v2"))),
            ("const".into(), slot("true", n("7"))),
            ("s".into(), slot("true", s())),
            ("s2".into(), slot("true", s())),
            ("v".into(), slot("true", v())),
            ("v2".into(), slot("true", v())),
            ("again".into(), slot("v1", n("v2"))),
        ])),
    );
    let mut out = vec![];
    terms_of(&x, &ty, &mut out);
    assert_eq!(out, ["v0", "v1", "v2", "v3", "(slen v3)", "v4", "v5"]);
}

#[test]
fn decoded_strings_have_the_modelled_identity_and_length() {
    let mut strings = StrTable::new();
    strings.lits.extend(["a".to_string(), "x7".to_string()]);
    let k = strings.k() as i128;
    let m = Model::new(&[], vec![], &strings);
    let text = |pattern: Option<&str>| Ty::String {
        min_len: 0,
        max_len: None,
        pattern: pattern.map(String::from),
        format: None,
        charset: None,
    };
    assert_eq!(m.string_for(2, 99, &text(None)), "x7");
    // A free string is never one of the literals, distinct ids give distinct strings.
    let free: Vec<String> = (0..5)
        .map(|i| m.string_for(k + i, 1, &text(None)))
        .collect();
    for (i, s) in free.iter().enumerate() {
        assert_eq!(s.len(), 1, "{s}");
        assert!(!strings.lits.contains(s), "{s} is a literal");
        assert!(!free[..i].contains(s), "{free:?}");
    }
    let s = m.string_for(k + 3, 4, &text(Some("[0-9]{4}")));
    assert!(s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()), "{s}");
    let id = Ty::Identifier {
        namespace: "n".into(),
        max_len: None,
        pattern: Some("[A-Z]+".into()),
    };
    let s = m.string_for(k, 3, &id);
    assert!(
        s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()),
        "{s}"
    );
    // No candidate matches: the length is kept and the interpreter rejects the value.
    let ty = text(Some("#+"));
    let s = m.string_for(k, 3, &ty);
    assert_eq!(s.len(), 3);
    assert!(ty.check_string(&s).is_err());

    let slot = |id: &str| Slot {
        pres: "true".into(),
        null: "false".into(),
        v: Sv::S {
            id: id.into(),
            len: "1".into(),
        },
    };
    assert_eq!(
        m.decode(&slot("1"), &text(None)),
        Ok(Value::Str("a".into()))
    );
    let e = m.decode(&slot("(- 1)"), &text(None)).unwrap_err();
    assert!(e.contains("negative"), "{e}");
    let null = Slot {
        null: "true".into(),
        ..slot("1")
    };
    assert_eq!(m.decode(&null, &Ty::string()), Ok(Value::Null));
    let absent = Slot {
        pres: "false".into(),
        ..slot("1")
    };
    assert_eq!(m.decode(&absent, &en(&["a"])), Ok(Value::Missing));
}

/// Generated dates are legal, consecutive and strictly increasing over several leap cycles.
#[test]
fn generated_dates_follow_the_calendar() {
    for (n, want) in [
        (0u128, "2000-01-01"),
        (59, "2000-02-29"),
        (60, "2000-03-01"),
        (365, "2000-12-31"),
        (366, "2001-01-01"),
        (36_524, "2099-12-31"),
        (36_584, "2100-03-01"),
    ] {
        assert_eq!(date_for(n), want);
    }
    let mut last = date_for(0);
    for n in 1..4_000u128 {
        let d = date_for(n);
        assert!(parse_date(&d).is_some() && d > last, "{last} then {d}");
        last = d;
    }
    assert_eq!(ts_for(86_399), "2000-01-01T23:59:59Z");
    assert_eq!(ts_for(86_400 * 366), "2001-01-01T00:00:00Z");
    assert!(parse_timestamp(&ts_for(u128::from(u32::MAX))).is_some());
}
