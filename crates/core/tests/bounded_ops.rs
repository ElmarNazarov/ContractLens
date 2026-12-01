//! Bounded list/string operations of spec 7.1 (CL-FR-11, CL-FR-15): `split` over a literal
//! separator with a declared part bound, `filter` and `fold` with declared information loss.
//! They are runtime-only (the verifier reports UNKNOWN for obligations that depend on them).
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::forward_json;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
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

fn dec(scale: u32) -> Ty {
    Ty::Decimal {
        precision: 18,
        scale,
        min: None,
        max: None,
        max_fraction_digits: None,
    }
}

fn vec_of(item: Ty, max: u32) -> Ty {
    Ty::Vector {
        item: Box::new(item),
        min_len: 0,
        max_len: Some(max),
        unique: false,
    }
}

fn build(body: &str, s: &SchemaIr, t: &SchemaIr) -> (Option<TransformIr>, Vec<Diagnostic>) {
    let y = format!(
        "apiVersion: contractlens.io/v1\nsource: s#E\ntarget: t#E\nmode: explicit_loss\nlossPolicy: {{allow: [lines, code, ns]}}\n{body}"
    );
    let (spec, _) = parse_mapping(&y, &Limits::for_mappings()).expect("parse");
    compile(&CompileInput {
        spec: &spec,
        source: s,
        target: t,
    })
}

fn src() -> SchemaIr {
    let line = Ty::Record {
        fields: vec![
            Field::new("amount", dec(2), true, false),
            Field::new(
                "status",
                Ty::Enum {
                    values: vec!["open".into(), "void".into()],
                },
                true,
                false,
            ),
        ],
        closed: true,
    };
    schema(
        "s",
        vec![
            Field::new("lines", vec_of(line, 10), true, false),
            Field::new("code", Ty::string(), false, false),
            Field::new("ns", vec_of(Ty::int(), 5), true, false),
        ],
    )
}

fn tgt() -> SchemaIr {
    schema(
        "t",
        vec![
            Field::new("total", dec(2), true, false),
            Field::new("open_amounts", vec_of(dec(2), 10), true, false),
            Field::new("parts", vec_of(Ty::string(), 3), false, false),
            Field::new("n_sum", Ty::int(), true, false),
        ],
    )
}

const MAPPING: &str = r#"mapping:
  total:
    op: fold
    value: {op: field, path: lines}
    init: {op: lit, value: '0.00', type: decimal}
    body: {op: add, a: {op: acc}, b: {op: get, value: {op: item}, path: amount}}
    loss: only the sum of the line amounts is kept
  open_amounts:
    op: vmap
    value:
      op: filter
      value: {op: field, path: lines}
      pred: {op: eq, a: {op: get, value: {op: item}, path: status}, b: {op: lit, value: open}}
      loss: void lines are dropped
    body: {op: get, value: {op: item}, path: amount}
  parts: {op: split, value: {op: field, path: code}, sep: '-', max_parts: 3}
  n_sum:
    op: fold
    value: {op: field, path: ns}
    init: {op: lit, value: 0}
    body: {op: add, a: {op: acc}, b: {op: item}}
    loss: aggregate only
"#;

#[test]
fn fold_filter_and_split_evaluate_with_declared_loss() {
    let (ir, d) = build(MAPPING, &src(), &tgt());
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    let losses: Vec<&String> = ir
        .assumptions
        .iter()
        .filter(|a| a.starts_with("declared information loss"))
        .collect();
    assert_eq!(losses.len(), 3, "{:?}", ir.assumptions);
    assert!(losses.iter().any(|a| a.contains("void lines are dropped")));

    let x = json!({
        "lines": [
            {"amount": "10.50", "status": "open"},
            {"amount": "1.25", "status": "void"},
            {"amount": "0.05", "status": "open"}
        ],
        "code": "A-B-C",
        "ns": [1, 2, 3]
    });
    let y = forward_json(&ir, &x).unwrap();
    assert_eq!(y["total"].to_string(), "11.80");
    assert_eq!(y["open_amounts"].to_string(), "[10.50,0.05]");
    assert_eq!(y["parts"], json!(["A", "B", "C"]));
    assert_eq!(y["n_sum"], json!(6));

    // Empty inputs: fold returns init, filter returns an empty list, split keeps one part.
    let y = forward_json(&ir, &json!({"lines": [], "code": "", "ns": []})).unwrap();
    assert_eq!(y["total"].to_string(), "0.00");
    assert_eq!(y["open_amounts"], json!([]));
    assert_eq!(y["parts"], json!([""]));
    assert_eq!(y["n_sum"], json!(0));

    // Missing input to split is lifted; too many parts is a typed error.
    let y = forward_json(&ir, &json!({"lines": [], "ns": []})).unwrap();
    assert!(y.get("parts").is_none());
    let e = forward_json(&ir, &json!({"lines": [], "code": "A-B-C-D", "ns": []})).unwrap_err();
    assert_eq!(e.code, "E_SPLIT");
    // Overflow inside a fold is checked like any other arithmetic.
    let e = forward_json(&ir, &json!({"lines": [], "ns": [i64::MAX, 1]})).unwrap_err();
    assert_eq!(e.code, "E_OVERFLOW");
}

fn error_codes(d: &[Diagnostic]) -> Vec<String> {
    d.iter()
        .filter(|x| x.severity == Severity::Error)
        .map(|x| x.code.clone())
        .collect()
}

#[test]
fn bounded_ops_are_typed_and_require_declared_loss() {
    let t = schema("t", vec![Field::new("n_sum", Ty::int(), true, false)]);
    let cases = [
        (
            "  n_sum: {op: fold, value: {op: field, path: ns}, init: {op: lit, value: 0}, body: {op: add, a: {op: acc}, b: {op: item}}, loss: ''}\n",
            "DSL_LOSS_UNDECLARED",
        ),
        ("  n_sum: {op: acc}\n", "DSL_ACC_CONTEXT"),
        (
            "  n_sum: {op: fold, value: {op: field, path: ns}, init: {op: lit, value: 0}, body: {op: lit, value: '1.5', type: decimal}, loss: x}\n",
            "TYPE_MISMATCH",
        ),
        (
            "  n_sum: {op: fold, value: {op: field, path: code}, init: {op: lit, value: 0}, body: {op: acc}, loss: x}\n",
            "TYPE_MISMATCH",
        ),
        (
            "  n_sum: {op: len, value: {op: filter, value: {op: field, path: ns}, pred: {op: item}, loss: x}}\n",
            "TYPE_MISMATCH",
        ),
        (
            "  n_sum: {op: len, value: {op: split, value: {op: field, path: code}, sep: '', max_parts: 2}}\n",
            "DSL_SPLIT",
        ),
        (
            "  n_sum: {op: len, value: {op: split, value: {op: field, path: code}, sep: ',', max_parts: 0}}\n",
            "DSL_SPLIT",
        ),
    ];
    for (m, code) in cases {
        let (ir, d) = build(&format!("mapping:\n{m}"), &src(), &t);
        assert!(ir.is_none(), "{m}");
        assert!(error_codes(&d).contains(&code.to_string()), "{m}: {d:?}");
    }
    // The bound of split is visible to the type system.
    let (ir, d) = build(
        "mapping:\n  n_sum: {op: len, value: {op: split, value: {op: field, path: code}, sep: ',', max_parts: 4}}\n",
        &src(),
        &t,
    );
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    assert_eq!(
        ir.outputs[0].node.ty,
        Ty::Int {
            min: Some(1),
            max: Some(4)
        }
    );
}
