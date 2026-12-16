//! Front-end and runtime robustness (CL-FR-11, CL-FR-13, CL-T-10): hostile or malformed input
//! produces diagnostics with locations, never a panic; a malformed IR is rejected, never
//! mis-evaluated.
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::{attach_spans, from_json_value, parse_mapping};
use contractlens_core::interp::{forward_json, lit_value};
use contractlens_core::ir::{Node, Op, TransformIr};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::Value;
use serde_json::json;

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

fn f(name: &str, ty: Ty) -> Field {
    Field::new(name, ty, true, false)
}

fn int(min: i64, max: i64) -> Ty {
    Ty::Int {
        min: Some(min),
        max: Some(max),
    }
}

const HEAD: &str = "apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\n";

fn parse_err(text: &str) -> Vec<Diagnostic> {
    parse_mapping(text, &Limits::for_mappings()).expect_err("must be rejected")
}

// --- core#4: decoding errors under hostile keys, empty paths ------------------------------

#[test]
fn decoding_errors_under_bracket_and_multibyte_keys_do_not_panic() {
    for key in ["x[", "x[\u{e9}", "a]b", "[0]", "x~y", "x/y", "\u{e9}["] {
        let text = format!(
            "{HEAD}mode: preserve_selected\nmapping:\n  {}: {{op: bogus}}\n",
            serde_json::to_string(key).unwrap()
        );
        let d = parse_err(&text);
        let e = d
            .iter()
            .find(|x| x.code == "DSL_UNKNOWN_OP")
            .unwrap_or_else(|| panic!("{key}: {d:?}"));
        let esc = key.replace('~', "~0").replace('/', "~1");
        assert_eq!(e.path, format!("/mapping/{esc}/op"), "{key}");
        assert_eq!(e.span.as_ref().map(|s| s.line), Some(6), "{key}: {e:?}");
    }
}

#[test]
fn empty_paths_and_empty_segments_are_rejected_with_a_location() {
    let cases = [
        ("mapping:\n  a: {op: field, path: ''}\n", "/mapping/a/path"),
        (
            "mapping:\n  a: {op: field, path: 'x..y'}\n",
            "/mapping/a/path",
        ),
        (
            "mapping:\n  a: {op: field, path: '.x'}\n",
            "/mapping/a/path",
        ),
        (
            "mapping:\n  a: {op: get, value: {op: field, path: x}, path: 'y.'}\n",
            "/mapping/a/path",
        ),
        (
            "preserve: ['']\nmapping:\n  a: {op: field, path: a}\n",
            "/preserve/0",
        ),
        (
            "preserve: [{path: 'a..b'}]\nmapping:\n  a: {op: field, path: a}\n",
            "/preserve/0/path",
        ),
        (
            "domain:\n  '': {min: '1'}\nmapping:\n  a: {op: field, path: a}\n",
            "/domain/",
        ),
        (
            "lossPolicy: {allow: ['x.']}\nmapping:\n  a: {op: field, path: a}\n",
            "/lossPolicy/allow/0",
        ),
        (
            "complement: {fields: [a], key: ''}\nmapping:\n  a: {op: field, path: a}\n",
            "/complement/key",
        ),
        (
            "mapping:\n  a: {op: field, path: a}\ninverse:\n  a: {op: complement, path: ''}\n",
            "/inverse/a/path",
        ),
    ];
    for (body, at) in cases {
        let text = format!("{HEAD}mode: preserve_selected\n{body}");
        let d = parse_err(&text);
        let e = d
            .iter()
            .find(|x| x.code == "DSL_PATH")
            .unwrap_or_else(|| panic!("{body}: {d:?}"));
        assert_eq!(e.path, at, "{body}");
        assert!(e.span.is_some(), "{body}: no span");
    }
    // The root key is only meaningful in domain rules.
    let ok = format!(
        "{HEAD}mode: preserve_selected\ndomain:\n  $: {{closed: true}}\nmapping:\n  a: {{op: field, path: a}}\n"
    );
    assert!(parse_mapping(&ok, &Limits::for_mappings()).is_ok());
}

#[test]
fn field_lookup_with_an_empty_path_finds_nothing() {
    let mut t = Ty::Record {
        fields: vec![f("a", Ty::Bool)],
        closed: true,
    };
    assert!(t.field_at(&[]).is_none());
    assert!(t.field_at_mut(&[]).is_none());
    assert!(t.field_at(&["a".into()]).is_some());
}

#[test]
fn no_inverse_is_synthesized_for_a_mapping_that_failed_to_type_check() {
    let s = schema("s", vec![f("a", int(0, 9))]);
    let t = schema("t", vec![f("a", int(0, 9))]);
    let text = format!("{HEAD}mode: bijective\nmapping:\n  a: {{op: field, path: nope}}\n");
    let (spec, _) = parse_mapping(&text, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &t,
    });
    assert!(ir.is_none());
    assert!(d.iter().any(|x| x.severity == Severity::Error));
    assert!(
        !d.iter()
            .any(|x| x.path.starts_with("/inverse") || x.code == "INVERSE_UNAVAILABLE"),
        "{d:?}"
    );
}

// --- core#14: type-check diagnostics carry source locations -------------------------------

#[test]
fn type_check_diagnostics_get_line_and_column() {
    let s = schema("s", vec![f("a", int(0, 9)), f("b", Ty::string())]);
    let t = schema("t", vec![f("a", int(0, 9)), f("c", Ty::Bool)]);
    let text = format!(
        "{HEAD}mode: preserve_selected\npreserve: [a]\nmapping:\n  a: {{op: field, path: a}}\n  c:\n    op: field\n    path: b\n"
    );
    let (spec, parsed) = parse_mapping(&text, &Limits::for_mappings()).unwrap();
    let (ir, mut d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &t,
    });
    assert!(ir.is_none());
    assert!(
        d.iter().all(|x| x.span.is_none()),
        "compile itself has no text"
    );
    attach_spans(&parsed, &mut d);
    let e = d
        .iter()
        .find(|x| x.code.starts_with("TYPE_"))
        .unwrap_or_else(|| panic!("{d:?}"));
    assert!(e.path.starts_with("/mapping/c"), "{e:?}");
    let sp = e.span.as_ref().expect("span");
    assert!(sp.line >= 8 && sp.line <= 10, "{e:?}");
    assert!(sp.col >= 1, "{e:?}");
    // A location that is not in the document gets no span (not line 1).
    let mut synthetic = vec![Diagnostic::warning("X", "/inverse/a", "synthesized")];
    attach_spans(&parsed, &mut synthetic);
    assert!(synthetic[0].span.is_none());
    let mut root = vec![Diagnostic::warning("X", "", "whole document")];
    attach_spans(&parsed, &mut root);
    assert!(root[0].span.is_some());
}

// --- CL-T-10: syntax, limits and version ----------------------------------------------------

#[test]
fn syntax_errors_limits_and_api_version_are_diagnosed() {
    let d = parse_err("apiVersion: contractlens.io/v1\nmapping: [\n");
    assert_eq!(d[0].code, "SYNTAX");
    assert!(d[0].span.is_some(), "{d:?}");

    let small = Limits {
        max_bytes: 64,
        ..Limits::for_mappings()
    };
    let big = format!("{HEAD}mode: preserve_selected\nmapping:\n  a: {{op: field, path: a}}\n");
    let d = parse_mapping(&big, &small).unwrap_err();
    assert_eq!(d[0].code, "LIMIT_BYTES");

    // Deep expressions in mapping text hit the document depth limit first...
    let mut deep = "{op: field, path: a}".to_string();
    for _ in 0..100 {
        deep = format!("{{op: not, value: {deep}}}");
    }
    let text = format!("{HEAD}mode: preserve_selected\nmapping:\n  a: {deep}\n");
    let d = parse_err(&text);
    assert!(d.iter().any(|x| x.code == "LIMIT_DEPTH"), "{d:?}");
    // ...and in a canonical JSON AST (API input) the expression depth limit applies.
    let mut e = json!({"op": "field", "path": "a"});
    for _ in 0..20 {
        e = json!({"op": "not", "value": e});
    }
    let ast = json!({"apiVersion": "contractlens.io/v1", "source": "s#E", "target": "t#E",
        "mode": "preserve_selected", "mapping": {"a": e}});
    let shallow = Limits {
        max_depth: 8,
        ..Limits::for_mappings()
    };
    let d = from_json_value(&ast, &shallow).unwrap_err();
    let x = d
        .iter()
        .find(|x| x.code == "LIMIT_EXPR_DEPTH")
        .unwrap_or_else(|| panic!("{d:?}"));
    assert_eq!(x.path, "/mapping/a");

    let d = parse_err(
        "apiVersion: contractlens.io/v9\nsource: s#E\ntarget: t#E\nmode: preserve_selected\nmapping: {}\n",
    );
    assert!(d.iter().any(|x| x.code == "DSL_API_VERSION"), "{d:?}");
}

// --- core#25: IR validation and a panic-free interpreter ----------------------------------

fn compiled(mapping: &str) -> TransformIr {
    let s = schema(
        "s",
        vec![
            f("a", int(0, 9)),
            f(
                "d",
                Ty::Decimal {
                    precision: 18,
                    scale: 2,
                    min: None,
                    max: None,
                    max_fraction_digits: None,
                },
            ),
        ],
    );
    let t = schema(
        "t",
        vec![f(
            "x",
            Ty::Decimal {
                precision: 18,
                scale: 2,
                min: None,
                max: None,
                max_fraction_digits: None,
            },
        )],
    );
    let text = format!("{HEAD}mode: preserve_selected\npreserve: [a]\nmapping:\n  x: {mapping}\n");
    let (spec, _) = parse_mapping(&text, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &s,
        target: &t,
    });
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

fn root(ir: &mut TransformIr) -> &mut Node {
    &mut ir.outputs[0].node
}

fn input() -> serde_json::Value {
    json!({"a": 1, "d": "2.50"})
}

#[test]
fn compiler_output_validates() {
    for m in [
        "{op: add, a: {op: field, path: d}, b: {op: lit, value: 1.25}}",
        "{op: scale_ratio, value: {op: field, path: d}, numer: 1, denom: 3, scale: 2, rounding: half_even}",
        "{op: if, cond: {op: gt, a: {op: field, path: a}, b: {op: lit, value: 3}}, then: {op: field, path: d}, else: {op: lit, value: 0.5}}",
    ] {
        let ir = compiled(m);
        ir.validate().unwrap_or_else(|e| panic!("{m}: {e}"));
        let text = ir.to_canonical_json();
        assert_eq!(TransformIr::from_json_validated(&text).unwrap(), ir);
    }
}

#[test]
fn a_node_with_missing_operands_is_rejected_not_a_panic() {
    let mut ir = compiled("{op: add, a: {op: field, path: d}, b: {op: lit, value: 1.25}}");
    root(&mut ir).args.pop();
    assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");
    assert_eq!(forward_json(&ir, &input()).unwrap_err().code, "E_INTERNAL");
    root(&mut ir).args.clear();
    assert_eq!(forward_json(&ir, &input()).unwrap_err().code, "E_INTERNAL");
}

#[test]
fn a_non_positive_ratio_denominator_is_rejected_not_a_panic() {
    let mut ir = compiled(
        "{op: scale_ratio, value: {op: field, path: d}, numer: 1, denom: 3, scale: 2, rounding: half_even}",
    );
    for bad in [0, -3] {
        if let Op::ScaleRatio { denom, .. } = &mut root(&mut ir).op {
            *denom = bad;
        }
        assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");
        assert_eq!(forward_json(&ir, &input()).unwrap_err().code, "E_INTERNAL");
    }
}

#[test]
fn an_inexact_literal_is_an_error_not_an_approximation() {
    let mut ir = compiled("{op: add, a: {op: field, path: d}, b: {op: lit, value: 1.25}}");
    let lit = &mut root(&mut ir).args[1];
    let Op::Lit { value } = &mut lit.op else {
        panic!("literal")
    };
    *value = serde_json::from_str("1.234").unwrap();
    let ty = lit.ty.clone();
    assert_eq!(
        lit_value(&serde_json::from_str("1.234").unwrap(), &ty),
        Value::Missing
    );
    assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");
    assert_eq!(forward_json(&ir, &input()).unwrap_err().code, "E_INTERNAL");
}

#[test]
fn scopes_kinds_and_shapes_are_validated() {
    let base = compiled("{op: field, path: d}");
    let mut ir = base.clone();
    root(&mut ir).op = Op::Item { depth: 0 };
    assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");
    assert_eq!(forward_json(&ir, &input()).unwrap_err().code, "E_INTERNAL");

    let mut ir = base.clone();
    ir.kind = "contractlens.transform-ir/v0".into();
    assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");

    let mut ir = base.clone();
    let dup = ir.outputs[0].clone();
    ir.outputs.push(dup);
    assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");

    let mut ir = base.clone();
    root(&mut ir).op = Op::Field { path: vec![] };
    assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");

    let mut ir = base.clone();
    let mut n = root(&mut ir).clone();
    for _ in 0..300 {
        n = Node {
            op: Op::Neg,
            args: vec![n],
            ..root(&mut ir).clone()
        };
    }
    *root(&mut ir) = n;
    assert_eq!(ir.validate().unwrap_err().code, "E_IR_INVALID");

    assert_eq!(
        TransformIr::from_json_validated("{\"kind\": 1}")
            .unwrap_err()
            .code,
        "E_IR_INVALID"
    );
}
