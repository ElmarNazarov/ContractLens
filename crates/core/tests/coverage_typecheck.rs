//! Typing rules stated case by case (CL-FR-12, CL-FR-14, CL-FR-18, CL-NFR-18): the exact
//! diagnostic for every refused construct and the exact result type for the accepted ones.
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::{DomainRule, Expr, attach_spans, parse_mapping};
use contractlens_core::ir::{Node, TransformIr};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, OpaqueConstraint, SchemaIr, TsOffset, Ty};
use contractlens_core::typecheck::{
    Checker, CompileInput, apply_domain, assignable, compile, dec_ty, unify,
};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;

fn en(v: &[&str]) -> Ty {
    Ty::Enum {
        values: v.iter().map(|s| s.to_string()).collect(),
    }
}

fn ident(ns: &str) -> Ty {
    Ty::Identifier {
        namespace: ns.into(),
        max_len: Some(8),
        pattern: None,
    }
}

fn vec_of(item: Ty, min_len: u32, max_len: Option<u32>) -> Ty {
    Ty::Vector {
        item: Box::new(item),
        min_len,
        max_len,
        unique: false,
    }
}

fn rec(fields: Vec<Field>) -> Ty {
    Ty::Record {
        fields,
        closed: true,
    }
}

fn f(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, true, false)
}

fn opt(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, false, false)
}

fn nullable(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, true, true)
}

fn source() -> Ty {
    let date_time = Ty::String {
        min_len: 0,
        max_len: None,
        pattern: None,
        format: Some("date-time".into()),
        charset: None,
    };
    let item = rec(vec![opt("m", Ty::int()), nullable("n", Ty::int())]);
    rec(vec![
        f("b", Ty::Bool),
        opt("bm", Ty::Bool),
        nullable("bn", Ty::Bool),
        f("i", Ty::int()),
        opt("im", Ty::int()),
        nullable("in", Ty::int()),
        f("d10", dec_ty(10)),
        f("s", Ty::string()),
        nullable("sn", Ty::string()),
        f("e", en(&["a", "b"])),
        f("ts", Ty::timestamp()),
        f("tss", date_time),
        f("dt", Ty::Date),
        f("v", vec_of(Ty::int(), 0, Some(5))),
        f("rs", vec_of(item, 0, None)),
        f("r", rec(vec![f("x", Ty::int())])),
        f(
            "op",
            Ty::Opaque {
                reason: "map".into(),
            },
        ),
    ])
}

fn fld(p: &str) -> J {
    json!({"op": "field", "path": p})
}

fn lit(v: J) -> J {
    json!({"op": "lit", "value": v})
}

fn check(e: J) -> (Option<Node>, Vec<Diagnostic>) {
    let src = source();
    let comp = rec(vec![f("note", Ty::string())]);
    let e: Expr = serde_json::from_value(e).unwrap();
    let mut c = Checker::new(&src, Some(&comp));
    let n = c.check(&e, "/mapping/out");
    (n, c.diags)
}

#[test]
fn refused_expressions_name_the_rule_they_break() {
    let un = |op: &str, v: J| json!({"op": op, "value": v});
    let bin = |op: &str, a: J, b: J| json!({"op": op, "a": a, "b": b});
    let fold = |v: J, init: J, body: J| json!({"op": "fold", "value": v, "init": init, "body": body, "loss": "sum"});
    let map = |v: J, cases: J, d: J| {
        let mut m = json!({"op": "map_enum", "value": v, "cases": cases});
        if !d.is_null() {
            m["default"] = d;
        }
        m
    };
    let split =
        |sep: &str, n: u32| json!({"op": "split", "value": fld("s"), "sep": sep, "max_parts": n});
    let typed = |v: J, t: &str| json!({"op": "lit", "value": v, "type": t});
    let num = |t: &str| -> J { serde_json::from_str(t).unwrap() };
    let cond = |c: J, a: J, b: J| json!({"op": "if", "cond": c, "then": a, "else": b});
    for (e, code, want) in [
        (fld(""), "TYPE_EMPTY_PATH", "empty path"),
        (fld("nope"), "TYPE_UNKNOWN_FIELD", "'nope'"),
        (fld("i.x"), "TYPE_NOT_RECORD", "cannot select 'x' from int"),
        (fld("op"), "TYPE_OPAQUE", "unsupported type"),
        (
            json!({"op": "complement", "path": "zz"}),
            "TYPE_UNKNOWN_FIELD",
            "'zz'",
        ),
        (
            json!({"op": "item"}),
            "DSL_ITEM_CONTEXT",
            "vmap/filter/fold",
        ),
        (json!({"op": "acc"}), "DSL_ACC_CONTEXT", "fold body"),
        (
            json!({"op": "vector", "items": [fld("i"), fld("s")]}),
            "TYPE_MISMATCH",
            "vector items",
        ),
        (
            map(fld("e"), json!({"z": "q"}), J::Null),
            "DSL_ENUM_CASE_UNKNOWN",
            "case 'z'",
        ),
        (
            map(fld("e"), json!({"a": "q"}), J::Null),
            "TYPE_NON_EXHAUSTIVE",
            "[\"b\"]",
        ),
        (
            map(fld("s"), json!({"a": "q"}), J::Null),
            "TYPE_NON_EXHAUSTIVE",
            "free string",
        ),
        (
            map(fld("i"), json!({"a": "q"}), J::Null),
            "TYPE_MISMATCH",
            "got int",
        ),
        (
            cond(fld("i"), fld("i"), fld("i")),
            "TYPE_MISMATCH",
            "must be boolean",
        ),
        (
            cond(fld("b"), fld("i"), fld("r")),
            "TYPE_MISMATCH",
            "int and record",
        ),
        (
            bin("eq", fld("s"), fld("i")),
            "TYPE_MISMATCH",
            "string with int",
        ),
        (
            bin("ne", fld("b"), fld("i")),
            "TYPE_MISMATCH",
            "bool with int",
        ),
        (
            bin("eq", fld("r"), fld("r")),
            "TYPE_MISMATCH",
            "record with record",
        ),
        (
            bin("lt", fld("s"), fld("i")),
            "TYPE_MISMATCH",
            "requires numbers",
        ),
        (
            bin("ge", fld("i"), fld("s")),
            "TYPE_MISMATCH",
            "requires numbers",
        ),
        (
            json!({"op": "and", "args": [fld("i")]}),
            "TYPE_MISMATCH",
            "boolean operands",
        ),
        (json!({"op": "or", "args": []}), "DSL_ARITY", "at least one"),
        (un("not", fld("i")), "TYPE_MISMATCH", "not expects boolean"),
        (
            json!({"op": "coalesce", "value": fld("im"), "on_missing": fld("s")}),
            "TYPE_MISMATCH",
            "coalesce alternatives",
        ),
        (
            bin("add", fld("i"), fld("s")),
            "TYPE_MISMATCH",
            "arithmetic requires numbers",
        ),
        (
            bin("mul", fld("d10"), fld("d10")),
            "TYPE_SCALE",
            "exceeds 18",
        ),
        (un("neg", fld("s")), "TYPE_MISMATCH", "neg requires"),
        (
            json!({"op": "rescale", "value": fld("i"), "scale": 19, "rounding": "down"}),
            "TYPE_SCALE",
            "scale exceeds 18",
        ),
        (
            json!({"op": "rescale", "value": fld("s"), "scale": 2, "rounding": "down"}),
            "TYPE_MISMATCH",
            "rescale requires a number, got string",
        ),
        (
            json!({"op": "from_minor_units", "value": fld("d10"), "scale": 2}),
            "TYPE_MISMATCH",
            "requires an integer",
        ),
        (
            json!({"op": "scale_ratio", "value": fld("i"), "numer": 1, "denom": 0, "scale": 2, "rounding": "exact"}),
            "DSL_RATIO",
            "positive integer",
        ),
        (
            json!({"op": "cast_exact", "value": fld("i"), "to": {"kind": "decimal", "precision": 18, "scale": 19}}),
            "TYPE_SCALE",
            "exceeds 18",
        ),
        (
            json!({"op": "cast_exact", "value": fld("s"), "to": {"kind": "int"}}),
            "TYPE_MISMATCH",
            "cannot cast string to int",
        ),
        (
            json!({"op": "cast_exact", "value": fld("r"), "to": {"kind": "record", "fields": []}}),
            "TYPE_MISMATCH",
            "cannot cast record to record",
        ),
        (
            json!({"op": "concat", "parts": [fld("i")]}),
            "TYPE_MISMATCH",
            "concat requires",
        ),
        (
            un("parse_int", fld("i")),
            "TYPE_MISMATCH",
            "parse_int requires",
        ),
        (
            un("to_string", fld("v")),
            "TYPE_MISMATCH",
            "to_string requires",
        ),
        (un("ts_date", fld("s")), "TYPE_MISMATCH", "ts_date requires"),
        (
            un("ts_date", fld("dt")),
            "TYPE_MISMATCH",
            "ts_date requires",
        ),
        (un("len", fld("s")), "TYPE_MISMATCH", "len requires"),
        (
            json!({"op": "index", "value": fld("s"), "index": 0}),
            "TYPE_MISMATCH",
            "index requires",
        ),
        (
            json!({"op": "vmap", "value": fld("i"), "body": {"op": "item"}}),
            "TYPE_MISMATCH",
            "vmap requires",
        ),
        (
            json!({"op": "split", "value": fld("i"), "sep": ",", "max_parts": 2}),
            "TYPE_MISMATCH",
            "split requires",
        ),
        (split("", 2), "DSL_SPLIT", "non-empty"),
        (split(",", 0), "DSL_SPLIT", "between 1 and 1024"),
        (split(",", 1025), "DSL_SPLIT", "between 1 and 1024"),
        (
            json!({"op": "filter", "value": fld("i"), "pred": lit(json!(true)), "loss": "x"}),
            "TYPE_MISMATCH",
            "filter requires",
        ),
        (
            json!({"op": "filter", "value": fld("v"), "pred": {"op": "item"}, "loss": "x"}),
            "TYPE_MISMATCH",
            "predicate must be boolean",
        ),
        (
            json!({"op": "filter", "value": fld("v"), "pred": lit(json!(true)), "loss": " "}),
            "DSL_LOSS_UNDECLARED",
            "filter drops information",
        ),
        (
            fold(fld("i"), lit(json!(0)), json!({"op": "acc"})),
            "TYPE_MISMATCH",
            "fold requires",
        ),
        (
            fold(fld("v"), lit(J::Null), json!({"op": "acc"})),
            "TYPE_MISMATCH",
            "must not be null",
        ),
        (
            fold(fld("v"), lit(json!(0)), fld("s")),
            "TYPE_MISMATCH",
            "does not fit",
        ),
        (
            lit(num("9223372036854775808")),
            "TYPE_LITERAL",
            "64-bit range",
        ),
        (lit(num("1e-19")), "TYPE_LITERAL", "scale exceeds 18"),
        (lit(num("1e99")), "TYPE_LITERAL", "exponent too large"),
        (
            typed(json!(1), "string"),
            "TYPE_LITERAL",
            "must be int or decimal",
        ),
        (
            typed(json!("2024-02-30"), "date"),
            "TYPE_LITERAL",
            "invalid date",
        ),
        (
            typed(json!("2024-02-01"), "timestamp"),
            "TYPE_LITERAL",
            "invalid timestamp",
        ),
        (
            typed(json!("x"), "decimal"),
            "TYPE_LITERAL",
            "invalid decimal",
        ),
        (
            typed(json!("9223372036854775808"), "decimal"),
            "TYPE_LITERAL",
            "64-bit range",
        ),
        (
            typed(json!("1e-19"), "decimal"),
            "TYPE_LITERAL",
            "scale exceeds 18",
        ),
        (
            typed(json!(true), "int"),
            "TYPE_LITERAL",
            "unsupported literal",
        ),
        (lit(json!({"a": 1})), "TYPE_LITERAL", "unsupported literal"),
        (lit(json!([1])), "TYPE_LITERAL", "unsupported literal"),
    ] {
        let shown = e.to_string();
        let (node, d) = check(e);
        assert!(node.is_none(), "{shown} was accepted");
        let last = d.last().unwrap_or_else(|| panic!("{shown}: no diagnostic"));
        assert_eq!(last.code, code, "{shown}: {}", last.message);
        assert_eq!(last.severity, Severity::Error);
        assert!(last.message.contains(want), "{shown}: {}", last.message);
        assert!(
            last.path.starts_with("/mapping/out"),
            "{shown}: {}",
            last.path
        );
    }
}

#[test]
fn accepted_expressions_have_their_exact_type_and_absence() {
    let int_lit = |i| Ty::Int {
        min: Some(i),
        max: Some(i),
    };
    let typed = |v: J, t: &str| json!({"op": "lit", "value": v, "type": t});
    let item = |p: &str| json!({"op": "get", "value": {"op": "item"}, "path": p});
    let warn = "TYPE_OPERAND_MAY_BE_ABSENT";
    // (expression, type, may be missing, may be null, warning codes)
    for (e, ty, mm, mn, warnings) in [
        (
            json!({"op": "complement", "path": "note"}),
            Ty::string(),
            false,
            false,
            vec![],
        ),
        (fld("im"), Ty::int(), true, false, vec![]),
        (lit(J::Null), Ty::Null, false, true, vec![]),
        (
            json!({"op": "eq", "a": lit(J::Null), "b": fld("r")}),
            Ty::Bool,
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "ne", "a": fld("b"), "b": fld("bn")}),
            Ty::Bool,
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "eq", "a": fld("s"), "b": fld("e")}),
            Ty::Bool,
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "not", "value": fld("bn")}),
            Ty::Bool,
            false,
            false,
            vec![warn],
        ),
        (
            json!({"op": "vector", "items": [fld("in"), fld("d10")]}),
            vec_of(dec_ty(10), 2, Some(2)),
            false,
            false,
            vec![warn],
        ),
        (
            json!({"op": "vector", "items": []}),
            vec_of(Ty::Null, 0, Some(0)),
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "map_enum", "value": fld("e"), "cases": {"a": "x", "b": "y"}, "default": "z"}),
            en(&["x", "y", "z"]),
            false,
            false,
            vec!["DSL_UNREACHABLE_DEFAULT"],
        ),
        (
            json!({"op": "map_enum", "value": fld("sn"), "cases": {"a": "x"}, "default": "z"}),
            en(&["x", "z"]),
            false,
            true,
            vec![],
        ),
        (
            json!({"op": "coalesce", "value": fld("i"), "on_null": lit(json!(1))}),
            Ty::int(),
            false,
            false,
            vec!["DSL_REDUNDANT"],
        ),
        (
            json!({"op": "coalesce", "value": fld("in"), "on_null": fld("im")}),
            Ty::int(),
            true,
            false,
            vec![],
        ),
        (
            json!({"op": "coalesce", "value": fld("in"), "on_missing": lit(json!(1))}),
            Ty::int(),
            false,
            true,
            vec![],
        ),
        (
            json!({"op": "neg", "value": fld("d10")}),
            dec_ty(10),
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "ts_date", "value": fld("ts")}),
            Ty::Date,
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "ts_date", "value": fld("tss")}),
            Ty::Date,
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "split", "value": fld("s"), "sep": ",", "max_parts": 1024}),
            vec_of(Ty::string(), 1, Some(1024)),
            false,
            false,
            vec![],
        ),
        (
            json!({"op": "vmap", "value": fld("rs"), "body": item("m")}),
            vec_of(Ty::int(), 0, None),
            false,
            false,
            vec![warn],
        ),
        (
            json!({"op": "vmap", "value": fld("rs"), "body": item("n")}),
            vec_of(Ty::int(), 0, None),
            false,
            false,
            vec![warn],
        ),
        (
            json!({"op": "fold", "value": fld("v"), "init": fld("im"), "body": fld("in"), "loss": "l"}),
            Ty::int(),
            false,
            false,
            vec![warn, warn],
        ),
        (
            json!({"op": "fold", "value": fld("v"), "init": fld("in"), "body": fld("im"), "loss": "l"}),
            Ty::int(),
            false,
            false,
            vec![warn, warn],
        ),
        (
            json!({"op": "fold", "value": fld("v"), "init": fld("e"), "body": fld("s"), "loss": "l"}),
            Ty::string(),
            false,
            false,
            vec![],
        ),
        (typed(json!(7), "int"), int_lit(7), false, false, vec![]),
        (typed(json!(7), "decimal"), dec_ty(0), false, false, vec![]),
        (
            typed(json!(" +1.50 "), "decimal"),
            dec_ty(2),
            false,
            false,
            vec![],
        ),
        (
            typed(json!("2024-02-29"), "date"),
            Ty::Date,
            false,
            false,
            vec![],
        ),
        (
            typed(json!("2024-02-29T00:00:00Z"), "timestamp"),
            // A literal has the exact profile it is written with.
            Ty::Timestamp {
                precision: Some(0),
                offset: TsOffset::Utc,
            },
            false,
            false,
            vec![],
        ),
        (typed(json!("q"), "enum"), en(&["q"]), false, false, vec![]),
    ] {
        let shown = e.to_string();
        let (node, d) = check(e);
        let node = node.unwrap_or_else(|| panic!("{shown}: {d:?}"));
        assert_eq!(node.ty, ty, "{shown}");
        assert_eq!((node.may_missing, node.may_null), (mm, mn), "{shown}");
        let codes: Vec<&str> = d.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, warnings, "{shown}");
        assert!(d.iter().all(|d| d.severity == Severity::Warning), "{shown}");
    }
}

#[test]
fn branch_types_unify_symmetrically() {
    let any = |ns: &str| Ty::Identifier {
        namespace: ns.into(),
        max_len: None,
        pattern: None,
    };
    let x = |t: Ty| rec(vec![f("x", t)]);
    for (a, b, want) in [
        (Ty::Null, Ty::Date, Some(Ty::Date)),
        (Ty::int(), dec_ty(3), Some(dec_ty(3))),
        (dec_ty(2), dec_ty(5), Some(dec_ty(5))),
        (en(&["a"]), en(&["b", "a"]), Some(en(&["a", "b"]))),
        (Ty::timestamp(), Ty::timestamp(), Some(Ty::timestamp())),
        (Ty::Date, Ty::Date, Some(Ty::Date)),
        (Ty::Date, Ty::timestamp(), Some(Ty::string())),
        (ident("p"), ident("p"), Some(any("p"))),
        (ident("p"), ident("q"), Some(Ty::string())),
        (
            x(Ty::int()),
            rec(vec![Field::new("x", dec_ty(1), false, true)]),
            Some(rec(vec![Field::new("x", dec_ty(1), false, true)])),
        ),
        (x(Ty::int()), x(Ty::Bool), None),
        (x(Ty::int()), rec(vec![f("y", Ty::int())]), None),
        (x(Ty::int()), rec(vec![]), None),
        (
            vec_of(Ty::int(), 1, Some(2)),
            vec_of(dec_ty(1), 3, Some(4)),
            Some(vec_of(dec_ty(1), 1, Some(4))),
        ),
        (
            vec_of(Ty::int(), 1, Some(2)),
            vec_of(Ty::int(), 0, None),
            Some(vec_of(Ty::int(), 0, None)),
        ),
        (vec_of(Ty::int(), 0, None), vec_of(Ty::Bool, 0, None), None),
        (Ty::Bool, Ty::int(), None),
    ] {
        assert_eq!(unify(&a, &b), want, "{a:?} / {b:?}");
        assert_eq!(unify(&b, &a), want, "{b:?} / {a:?}");
    }
}

#[test]
fn assignment_never_narrows_implicitly() {
    let open = |fields| Ty::Record {
        fields,
        closed: false,
    };
    let opaque = Ty::Opaque { reason: "m".into() };
    for (s, t) in [
        (Ty::Bool, opaque),
        (Ty::Null, Ty::int()),
        (Ty::int(), dec_ty(2)),
        (en(&["a"]), en(&["a", "b"])),
        (Ty::timestamp(), Ty::string()),
        (ident("p"), ident("p")),
        (ident(""), ident("q")),
        (ident("p"), ident("")),
        (en(&["a"]), ident("p")),
        (rec(vec![]), rec(vec![opt("x", Ty::int())])),
        (rec(vec![f("extra", Ty::int())]), open(vec![])),
        (vec_of(Ty::int(), 0, None), vec_of(dec_ty(1), 0, Some(1))),
    ] {
        assert_eq!(assignable(&s, &t), Ok(()), "{s:?} -> {t:?}");
    }
    for (s, t, want) in [
        (dec_ty(3), dec_ty(2), "does not fit target scale 2"),
        (dec_ty(0), Ty::int(), "explicit conversion"),
        (en(&["a", "c"]), en(&["a"]), "[\"c\"]"),
        (ident("p"), ident("q"), "namespace 'p' is not namespace 'q'"),
        (Ty::string(), ident("p"), "implicit string narrowing"),
        (Ty::string(), Ty::Date, "implicit string narrowing"),
        (
            rec(vec![]),
            rec(vec![f("x", Ty::int())]),
            "required field 'x' not produced",
        ),
        (
            rec(vec![f("x", Ty::string())]),
            rec(vec![f("x", Ty::int())]),
            "x: string cannot be assigned to int",
        ),
        (
            rec(vec![f("extra", Ty::int())]),
            rec(vec![]),
            "'extra' not accepted by closed",
        ),
        (Ty::Date, Ty::timestamp(), "date cannot be assigned"),
    ] {
        let e = assignable(&s, &t).expect_err(want);
        assert!(e.contains(want), "{s:?} -> {t:?}: {e}");
    }
}

// --- domain rules ------------------------------------------------------------------------

#[test]
fn domain_rules_narrow_exactly_or_are_refused() {
    let bounds = |min: &str, max: &str, digits| Ty::Decimal {
        precision: 6,
        scale: 2,
        min: Some(min.into()),
        max: Some(max.into()),
        max_fraction_digits: digits,
    };
    let dec6 = Ty::Decimal {
        precision: 6,
        scale: 2,
        min: None,
        max: None,
        max_fraction_digits: None,
    };
    let int = |min, max| Ty::Int { min, max };
    let words = Ty::String {
        min_len: 0,
        max_len: Some(5),
        pattern: None,
        format: None,
        charset: None,
    };
    for (ty, rule, want) in [
        (
            int(Some(0), None),
            json!({"min": "-5", "max": "9"}),
            int(Some(0), Some(9)),
        ),
        (
            int(None, Some(5)),
            json!({"min": "1.0", "max": "9"}),
            int(Some(1), Some(5)),
        ),
        (
            dec6.clone(),
            json!({"max": "10"}),
            bounds("-9999.99", "10.00", None),
        ),
        (
            dec6.clone(),
            json!({"min": "1.5"}),
            bounds("1.50", "9999.99", None),
        ),
        (
            dec6.clone(),
            json!({"decimalScale": 1, "maxMinor": 25}),
            bounds("-9999.99", "2.50", Some(1)),
        ),
        (
            dec6.clone(),
            json!({"decimalScale": 2, "maxFractionDigits": 2, "minMinor": 25}),
            bounds("0.25", "9999.99", Some(2)),
        ),
        (
            en(&["a", "b", "c"]),
            json!({"values": ["c", "a"]}),
            en(&["a", "c"]),
        ),
        (
            words.clone(),
            json!({"values": ["y", "x", "y"]}),
            en(&["x", "y"]),
        ),
        (
            ident("p"),
            json!({"maxLen": 3}),
            Ty::Identifier {
                namespace: "p".into(),
                max_len: Some(3),
                pattern: None,
            },
        ),
        (
            vec_of(Ty::Bool, 1, Some(9)),
            json!({"minItems": 2, "maxItems": 4}),
            vec_of(Ty::Bool, 2, Some(4)),
        ),
        (
            vec_of(Ty::Bool, 3, None),
            json!({"minItems": 2, "maxItems": 4}),
            vec_of(Ty::Bool, 3, Some(4)),
        ),
    ] {
        let mut t = rec(vec![Field::new("x", ty, false, true)]);
        let mut rule = rule;
        rule["required"] = json!(true);
        rule["notNull"] = json!(true);
        let r: DomainRule = serde_json::from_value(rule.clone()).unwrap();
        let mut d = vec![];
        let a = apply_domain(
            &mut t,
            &BTreeMap::from([("x".into(), r)]),
            "/domain",
            &mut d,
        );
        assert!(d.is_empty(), "{rule}: {d:?}");
        assert_eq!(t, rec(vec![f("x", want)]), "{rule}");
        assert!(a.len() == 1 && a[0].starts_with("domain x: {"), "{a:?}");
    }
    for (path, ty, rule, want) in [
        (
            "x",
            int(None, None),
            json!({"min": "1.5"}),
            "'1.5' is not an integer",
        ),
        (
            "x",
            int(None, None),
            json!({"max": "9223372036854775808"}),
            "is not an integer",
        ),
        (
            "x",
            int(None, None),
            json!({"min": "abc"}),
            "is not an integer",
        ),
        (
            "x",
            dec6.clone(),
            json!({"min": "0.001"}),
            "min '0.001' not representable",
        ),
        (
            "x",
            dec6.clone(),
            json!({"max": "x"}),
            "max 'x' not representable",
        ),
        (
            "x",
            dec6.clone(),
            json!({"maxMinor": 5}),
            "needs 'decimalScale'",
        ),
        (
            "x",
            dec6.clone(),
            json!({"decimalScale": 3, "minMinor": 5}),
            "(0.005) is not representable at scale 2",
        ),
        (
            "x",
            dec6.clone(),
            json!({"decimalScale": 19, "minMinor": 5}),
            "'decimalScale' 19 exceeds",
        ),
        (
            "x",
            dec6,
            json!({"decimalScale": 1, "maxFractionDigits": 2}),
            "disagree",
        ),
        (
            "x",
            en(&["a"]),
            json!({"values": ["z"]}),
            "'z' is not a value of the enum",
        ),
        (
            "x",
            words,
            json!({"values": ["toolong"]}),
            "'toolong': string longer than 5",
        ),
        (
            "x",
            Ty::Bool,
            json!({"min": "1"}),
            "'min' does not apply to a bool field",
        ),
        (
            "$",
            Ty::Bool,
            json!({"required": true}),
            "do not apply to the root",
        ),
        (
            "$",
            Ty::Bool,
            json!({"notNull": true}),
            "do not apply to the root",
        ),
        (
            "$",
            Ty::Bool,
            json!({"maxItems": 1}),
            "'maxItems' does not apply to the root",
        ),
    ] {
        let mut t = rec(vec![f("x", ty)]);
        let r: DomainRule = serde_json::from_value(rule.clone()).unwrap();
        let mut d = vec![];
        apply_domain(
            &mut t,
            &BTreeMap::from([(path.into(), r)]),
            "/domain",
            &mut d,
        );
        assert_eq!(d.len(), 1, "{rule}: {d:?}");
        assert_eq!(
            (d[0].code.as_str(), &d[0].path),
            ("DOMAIN_INVALID", &format!("/domain/{path}"))
        );
        assert!(d[0].message.contains(want), "{rule}: {}", d[0].message);
    }
}

// --- outputs, units and whole mappings ---------------------------------------------------

fn schema(ty: Ty) -> SchemaIr {
    let mut s = SchemaIr::new("s", "test", "1", "sha256:s".into());
    s.entities.insert("E".into(), ty);
    s
}

fn build(body: &str, s: &SchemaIr, t: &SchemaIr) -> (Option<TransformIr>, Vec<Diagnostic>) {
    let yaml = format!("apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\n{body}");
    let (spec, parsed) = parse_mapping(&yaml, &Limits::for_mappings()).expect("parse");
    let (ir, mut d) = compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    });
    attach_spans(&parsed, &mut d);
    (ir, d)
}

fn codes(d: &[Diagnostic], sev: Severity) -> Vec<(&str, &str)> {
    d.iter()
        .filter(|d| d.severity == sev)
        .map(|d| (d.code.as_str(), d.path.as_str()))
        .collect()
}

fn has(d: &[Diagnostic], code: &str, path: &str, text: &str) {
    assert!(
        d.iter()
            .any(|d| d.code == code && d.path == path && d.message.contains(text)),
        "{code} {path} {text}: {d:#?}"
    );
}

#[test]
fn null_and_absent_values_respect_the_target_field() {
    let s = schema(rec(vec![opt("m", Ty::int()), nullable("n", Ty::int())]));
    let t = schema(rec(vec![
        f("strict", Ty::int()),
        nullable("nul", Ty::int()),
        opt("free", Ty::int()),
    ]));
    let run = |strict: &str| {
        build(
            &format!(
                "mode: preserve_selected\nmapping:\n  strict: {strict}\n  nul: {{op: lit, value: null}}\n  free: {{op: field, path: m}}\n"
            ),
            &s,
            &t,
        )
    };
    let (ir, d) = run("{op: lit, value: null}");
    assert!(ir.is_none());
    assert_eq!(
        codes(&d, Severity::Error),
        [("TYPE_INCOMPATIBLE", "/mapping/strict")]
    );
    for (p, code) in [("m", "TYPE_MAY_BE_MISSING"), ("n", "TYPE_MAY_BE_NULL")] {
        let (ir, d) = run(&format!("{{op: field, path: {p}}}"));
        assert!(ir.is_some(), "{d:?}");
        has(&d, code, "/mapping/strict", "target validity obligation");
    }
    let t = schema(Ty::int());
    let (ir, d) = build("mode: preserve_selected\nmapping: {}\n", &s, &t);
    assert!(ir.is_none());
    has(&d, "TYPE_TARGET", "/mapping", "must be a record");
    let (ir, d) = build("mode: explicit_loss\nmapping: {}\n", &t, &s);
    assert!(ir.is_none());
    has(&d, "TYPE_SOURCE", "/source", "must be a record");
}

#[test]
fn spans_already_known_are_kept() {
    let yaml =
        "apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: lens\nmapping: {}\n";
    let (_, parsed) = parse_mapping(yaml, &Limits::for_mappings()).unwrap();
    let at = contractlens_core::diag::Span { line: 99, col: 1 };
    let mut d = vec![
        Diagnostic::error("A", "/mode", ""),
        Diagnostic::error("B", "/mode", ""),
        Diagnostic::error("C", "/inverse/x", ""),
    ];
    d[1].span = Some(at);
    attach_spans(&parsed, &mut d);
    let lines: Vec<_> = d.iter().map(|d| d.span.as_ref().map(|s| s.line)).collect();
    assert_eq!(lines, [Some(4), Some(99), None]);
}

/// `name` annotated with a unit, a dimension and a currency field (empty: none).
fn amount(name: &str, unit: &str, dimension: &str, currency: &str) -> Field {
    let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let mut x = f(name, Ty::int());
    x.annotations.unit = some(unit);
    x.annotations.dimension = some(dimension);
    x.annotations.currency_field = some(currency);
    x
}

#[test]
fn units_are_followed_through_structured_branches() {
    let part = |u: &str, dim: &str| rec(vec![amount("w", u, dim, "")]);
    let s = schema(rec(vec![
        f("b", Ty::Bool),
        f("kg", part("kg", "mass")),
        f("lb", part("lb", "mass")),
        opt("maybe", part("kg", "mass")),
        f("plain", part("", "")),
    ]));
    let run = |target: Ty, e: &str| {
        let t = schema(rec(vec![f("out", target)]));
        build(
            &format!("mode: preserve_selected\nmapping:\n  out: {e}\n"),
            &s,
            &t,
        )
    };
    let kg = || part("kg", "mass");
    let pick = |a: &str, b: &str| {
        format!("{{op: if, cond: {{op: field, path: b}}, then: {a}, else: {b}}}")
    };
    let fld = |p: &str| format!("{{op: field, path: {p}}}");
    let copied = "{op: record, fields: {w: {op: field, path: kg.w}}}";
    for e in [
        pick(&fld("kg"), &fld("kg")),
        pick(&fld("kg"), copied),
        format!(
            "{{op: coalesce, value: {}, on_missing: {}}}",
            fld("maybe"),
            fld("kg")
        ),
        fld("plain"),
    ] {
        let (ir, d) = run(kg(), &e);
        assert!(ir.is_some(), "{e}: {d:?}");
        assert!(!d.iter().any(|d| d.code.starts_with("UNIT")), "{e}: {d:?}");
    }
    for e in [
        pick(&fld("kg"), &fld("lb")),
        format!(
            "{{op: coalesce, value: {}, on_missing: {}}}",
            fld("maybe"),
            fld("lb")
        ),
        fld("lb"),
    ] {
        let (ir, d) = run(kg(), &e);
        assert!(ir.is_none(), "{e}");
        has(&d, "TYPE_UNIT_MISMATCH", "/mapping/out/w", "unit 'lb'");
    }
    let (ir, d) = run(part("kg", "force"), &fld("kg"));
    assert!(ir.is_none());
    has(
        &d,
        "TYPE_DIMENSION_MISMATCH",
        "/mapping/out/w",
        "dimension 'mass'",
    );
    // A part of a computed record has no source annotations: flagged, not silently accepted.
    let computed = pick("{op: record, fields: {w: {op: field, path: kg.w}}}", copied);
    let e = format!("{{op: get, value: {computed}, path: w}}");
    for (unit, dim) in [("kg", ""), ("", "mass")] {
        let mut t = rec(vec![amount("out", unit, dim, "")]);
        let Ty::Record { fields, .. } = &mut t else {
            unreachable!()
        };
        assert_eq!(fields.len(), 1);
        let (ir, d) = build(
            &format!("mode: preserve_selected\nmapping:\n  out: {e}\n"),
            &s,
            &schema(t),
        );
        assert!(ir.is_some(), "{d:?}");
        has(&d, "UNIT_UNCHECKED", "/mapping/out", "cannot be traced");
    }
}

#[test]
fn policy_names_only_fields_that_exist() {
    let nested = Ty::Record {
        fields: vec![f("x", Ty::int())],
        closed: false,
    };
    let s = schema(rec(vec![
        f("id", Ty::int()),
        nullable("alt", Ty::int()),
        f("note", nested),
    ]));
    let t = schema(rec(vec![f("id", Ty::int())]));
    let map = "mapping: {id: {op: field, path: id}}\n";
    for (body, code, path, text) in [
        (
            "mode: explicit_loss\nlossPolicy: {allow: [note, ghost]}\n",
            "TYPE_UNKNOWN_FIELD",
            "/lossPolicy/allow",
            "'ghost'",
        ),
        (
            "mode: preserve_selected\nlossPolicy: {prohibited: [ghost]}\n",
            "TYPE_UNKNOWN_FIELD",
            "/lossPolicy/prohibited",
            "'ghost'",
        ),
        (
            "mode: preserve_selected\npreserve: [{path: id, tolerance: '1'}]\nlossPolicy: {prohibited: [id]}\n",
            "POLICY_CONFLICT",
            "/preserve/0",
            "cannot be weakened",
        ),
        (
            "mode: preserve_selected\npreserve: [{path: id, tolerance: '-1'}]\n",
            "DSL_TOLERANCE",
            "/preserve/0",
            "non-negative",
        ),
        (
            "mode: preserve_selected\npreserve: [{path: id, equiv: [[a]]}]\n",
            "DSL_EQUIV",
            "/preserve/0",
            "enum fields",
        ),
        (
            "mode: lens\nlossPolicy: {complement: enabled}\ncomplement: {fields: [note.x], key: id}\n",
            "DSL_COMPLEMENT_PATH",
            "/complement/fields",
            "top-level",
        ),
        (
            "mode: lens\nlossPolicy: {complement: enabled}\ncomplement: {fields: [note], key: ghost}\n",
            "TYPE_UNKNOWN_FIELD",
            "/complement/key",
            "unknown complement key",
        ),
        (
            "mode: lens\nlossPolicy: {complement: enabled}\ncomplement: {fields: [note], key: alt}\n",
            "COMPLEMENT_KEY_OPTIONAL",
            "/complement/key",
            "may be missing or null",
        ),
    ] {
        let (_, d) = build(&format!("{body}{map}"), &s, &t);
        has(&d, code, path, text);
    }
    // An allowed loss covers what is nested below it: the open record is not reported.
    let (ir, d) = build(
        &format!("mode: explicit_loss\nlossPolicy: {{allow: [note, alt], reviewer: r}}\n{map}"),
        &s,
        &t,
    );
    assert!(ir.is_some(), "{d:?}");
    assert!(!d.iter().any(|d| d.code == "POLICY_OPEN_RECORD"), "{d:?}");
}

#[test]
fn assumptions_state_what_the_proof_does_not_cover() {
    let many: Vec<Field> = (0..23).map(|i| f(&format!("n{i:02}"), Ty::int())).collect();
    let mut s = schema(rec(many));
    let gap = |keyword: &str| OpaqueConstraint {
        path: "/E".into(),
        keyword: keyword.into(),
        value: json!(1),
        reason: "not modelled".into(),
    };
    s.unsupported = vec![gap("NavigationProperty"), gap("multipleOf")];
    s.diagnostics = vec![
        Diagnostic::warning("ANNOTATIONS_UNAPPROVED", "", "not approved"),
        Diagnostic::error("SOMETHING_ELSE", "", "unrelated"),
    ];
    let t = schema(rec(vec![f("out", Ty::int())]));
    let (ir, d) = build(
        "mode: preserve_selected\npreserve: [n00]\nmapping: {out: {op: field, path: n00}}\n",
        &s,
        &t,
    );
    let a = ir.unwrap_or_else(|| panic!("{d:?}")).assumptions;
    let one = |text: &str| {
        let n = a.iter().filter(|a| a.contains(text)).count();
        assert_eq!(n, 1, "{text}: {a:#?}");
    };
    one("n19 and 3 more) are limited to the signed 64-bit range");
    one("source structure 'NavigationProperty' at /E");
    one("source unmodeled constraint 'multipleOf' at /E");
}
