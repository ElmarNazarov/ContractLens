//! Golden IR digests (CL-NFR-04, CL-T-12): the same versioned spec and schemas compile to the
//! same IR on every platform and in every format. A digest may change only together with
//! `SEMANTICS_VERSION`; after a deliberate bump, regenerate with
//! `CL_UPDATE_GOLDEN=1 cargo test -p contractlens-core --test golden` and review the diff.
use contractlens_core::dsl::parse_mapping;
use contractlens_core::limits::Limits;
use contractlens_core::schema::SchemaIr;
use contractlens_core::typecheck::{CompileInput, compile};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// (mapping file stem, source schema, target schema)
const CASES: &[(&str, &str, &str)] = &[
    ("order-to-accounting", "erp-order-v1", "accounting-order-v2"),
    ("customer-widen", "customer-v1", "customer-v2"),
    ("stock-lens", "stock-v1", "stock-view"),
    ("stock-summary", "stock-v1", "stock-view"),
];

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

fn schema(name: &str) -> SchemaIr {
    let text = std::fs::read_to_string(dir().join(format!("{name}.json"))).expect(name);
    serde_json::from_str(&text).expect(name)
}

/// (spec digest, IR digest) of a mapping text.
fn digests(text: &str, src: &SchemaIr, tgt: &SchemaIr) -> (String, String) {
    let (spec, _) = parse_mapping(text, &Limits::for_mappings()).expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: src,
        target: tgt,
    });
    let ir = ir.unwrap_or_else(|| panic!("{d:?}"));
    (spec.digest(), ir.digest())
}

#[test]
fn golden_ir_digests_change_only_with_the_semantics_version() {
    let mut got = BTreeMap::new();
    for (case, s, t) in CASES {
        let text = std::fs::read_to_string(dir().join(format!("{case}.yaml"))).expect(case);
        let (src, tgt) = (schema(s), schema(t));
        let (spec_digest, ir_digest) = digests(&text, &src, &tgt);
        // The same spec written as JSON, with CRLF line endings, compiles to the same IR.
        let (_, parsed) = parse_mapping(&text, &Limits::for_mappings()).unwrap();
        let as_json = serde_json::to_string_pretty(&parsed.value).unwrap();
        assert_eq!(
            digests(&as_json, &src, &tgt),
            (spec_digest.clone(), ir_digest.clone()),
            "{case}: JSON form"
        );
        let crlf = text.replace('\n', "\r\n");
        assert_eq!(
            digests(&crlf, &src, &tgt),
            (spec_digest.clone(), ir_digest.clone()),
            "{case}: CRLF"
        );
        got.insert(
            case.to_string(),
            json!({"specDigest": spec_digest, "irDigest": ir_digest}),
        );
    }
    let file = dir().join("digests.json");
    let current = json!({"semantics": contractlens_core::SEMANTICS_VERSION, "cases": got});
    if std::env::var_os("CL_UPDATE_GOLDEN").is_some() {
        let mut text = serde_json::to_string_pretty(&current).unwrap();
        text.push('\n');
        std::fs::write(&file, text).unwrap();
        return;
    }
    let pinned: J = serde_json::from_str(&std::fs::read_to_string(&file).expect("digests.json"))
        .expect("digests.json");
    assert_eq!(
        pinned["semantics"], current["semantics"],
        "SEMANTICS_VERSION changed: regenerate tests/golden/digests.json (CL_UPDATE_GOLDEN=1) and review the IR changes"
    );
    for (case, d) in &got {
        assert_eq!(
            &pinned["cases"][case], d,
            "the IR of golden case '{case}' changed without a SEMANTICS_VERSION bump"
        );
    }
}
