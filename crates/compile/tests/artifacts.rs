//! WASM artifact differential tests and signed bundle checks (CL-T-23, CL-T-24, CL-T-26).
use contractlens_compile::{bundle, host, runtime, zipfile};
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::{backward_json, forward_json};
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::canonical_json;
use contractlens_verify::sample::{Gen, Rng};
use serde_json::json;

fn schema(name: &str, fields: Vec<Field>) -> SchemaIr {
    let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
    s.entities.insert(
        "Order".into(),
        Ty::Record {
            fields,
            closed: true,
        },
    );
    s
}

fn ir() -> TransformIr {
    let en = |v: &[&str]| Ty::Enum {
        values: v.iter().map(|s| s.to_string()).collect(),
    };
    let a = schema(
        "bsrc",
        vec![
            Field::new(
                "id",
                Ty::Identifier {
                    namespace: "erp".into(),
                    max_len: Some(10),
                    pattern: None,
                },
                true,
                false,
            ),
            Field::new("state", en(&["new", "done"]), true, false),
            Field::new(
                "weight_g",
                Ty::Int {
                    min: Some(0),
                    max: Some(1_000_000),
                },
                true,
                false,
            ),
            Field::new(
                "price",
                Ty::Decimal {
                    precision: 12,
                    scale: 2,
                    min: None,
                    max: None,
                    max_fraction_digits: None,
                },
                true,
                false,
            ),
            Field::new("note", Ty::string(), false, true),
        ],
    );
    let b = schema(
        "btgt",
        vec![
            Field::new(
                "key",
                Ty::Identifier {
                    namespace: "erp".into(),
                    max_len: Some(10),
                    pattern: None,
                },
                true,
                false,
            ),
            Field::new("status", en(&["NEW", "DONE"]), true, false),
            Field::new(
                "weight_mg",
                Ty::Int {
                    min: Some(0),
                    max: Some(1_000_000_000),
                },
                true,
                false,
            ),
            Field::new("price_minor", Ty::int(), true, false),
            Field::new("note", Ty::string(), false, true),
        ],
    );
    let y = "apiVersion: contractlens.io/v1\nsource: bsrc#Order\ntarget: btgt#Order\nmode: bijective\nmapping:\n  key: {op: field, path: id}\n  status: {op: map_enum, value: {op: field, path: state}, cases: {new: NEW, done: DONE}}\n  weight_mg: {op: exact_minor_units, value: {op: field, path: weight_g}, scale: 3}\n  price_minor: {op: exact_minor_units, value: {op: field, path: price}, scale: 2}\n  note: {op: field, path: note}\n";
    let (spec, _) = parse_mapping(y, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &a,
        target: &b,
    });
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

fn artifact(ir: &TransformIr) -> Vec<u8> {
    runtime::patch(&runtime::load().expect("build the wasm runtime first"), ir).unwrap()
}

#[test]
fn wasm_matches_interpreter() {
    let ir = ir();
    let wasm = artifact(&ir);
    let mut a = host::Artifact::load(&wasm, &host::Limits::default()).unwrap();
    assert_eq!(a.info().unwrap()["irDigest"], json!(ir.digest()));
    let lits: Vec<String> = vec![];
    let mut g = Gen {
        rng: Rng::new(7),
        literals: &lits,
    };
    let mut n = 0;
    for _ in 0..300 {
        let Some(x) = g.sample(&ir.source) else {
            continue;
        };
        let xj = x.to_json();
        let want = match forward_json(&ir, &xj) {
            Ok(y) => json!({"ok": y}),
            Err(e) => json!({"error": {"code": e.code, "at": e.at, "message": e.message}}),
        };
        let got = a.forward(&xj).unwrap();
        assert_eq!(canonical_json(&got), canonical_json(&want), "input {xj}");
        if let Some(y) = want.get("ok") {
            let back = backward_json(&ir, y, None).unwrap();
            assert_eq!(
                canonical_json(&a.backward(y, None).unwrap()["ok"]),
                canonical_json(&back)
            );
        }
        n += 1;
    }
    assert!(n > 250);
    // Domain guard and typed errors are identical in the artifact.
    let bad = a
        .forward(&json!({"id": "1", "state": "lost", "weight_g": 1, "price": 1}))
        .unwrap();
    assert_eq!(bad["error"]["code"], "E_DOMAIN");
    let inexact = a
        .forward(&json!({"id": "1", "state": "new", "weight_g": 1, "price": "1.001"}))
        .unwrap();
    assert_eq!(inexact["error"]["code"], "E_DOMAIN");
}

#[test]
fn sandbox_limits_and_blob_checks() {
    let ir = ir();
    let wasm = artifact(&ir);
    let mut a = host::Artifact::load(
        &wasm,
        &host::Limits {
            fuel: 10_000,
            memory_bytes: 64 << 20,
        },
    )
    .unwrap();
    let r = a.forward(&json!({"id": "1", "state": "new", "weight_g": 1, "price": 1}));
    assert!(r.unwrap_err().contains("trap"), "fuel exhaustion traps");
    // Unpatched runtime reports a typed error instead of guessing.
    let raw = runtime::load().unwrap();
    let mut u = host::Artifact::load(&raw, &host::Limits::default()).unwrap();
    assert_eq!(u.info().unwrap()["error"]["code"], "E_RUNTIME");
    // Patching is deterministic and rejects non-wasm input.
    assert_eq!(artifact(&ir), wasm);
    assert!(runtime::patch(b"not wasm", &ir).is_err());
}

fn files() -> Vec<(String, Vec<u8>)> {
    vec![
        ("ir.json".into(), b"{}".to_vec()),
        ("wasm/mapping.wasm".into(), vec![0, 97, 115, 109]),
        ("report.json".into(), b"{\"verdict\":\"verified\"}".to_vec()),
    ]
}

#[test]
fn bundles_are_signed_and_tamper_evident() {
    let k = bundle::generate_key().unwrap();
    let pk = k.verifying_key();
    let z = bundle::export(
        bundle::BundleInput {
            name: "m",
            ir_digest: "sha256:x",
            verdict: Some("verified"),
            provenance: Default::default(),
            files: files(),
        },
        Some(&k),
    )
    .unwrap();
    let v = bundle::verify(&z, &[pk], true).unwrap();
    assert_eq!(v.file("ir.json"), Some(&b"{}"[..]));
    assert!(v.signed_by.is_some());
    // Deterministic bytes.
    assert_eq!(
        z,
        bundle::export(
            bundle::BundleInput {
                name: "m",
                ir_digest: "sha256:x",
                verdict: Some("verified"),
                provenance: Default::default(),
                files: files()
            },
            Some(&k)
        )
        .unwrap()
    );
    // Untrusted key.
    let other = bundle::generate_key().unwrap().verifying_key();
    assert!(
        bundle::verify(&z, &[other], true)
            .unwrap_err()
            .contains("untrusted")
    );
    // Tampered file content (re-zipped so CRCs are valid).
    let mut entries = zipfile::read(&z).unwrap();
    for e in entries.iter_mut() {
        if e.0 == "ir.json" {
            e.1 = b"{\"evil\":1}".to_vec();
        }
    }
    let t = zipfile::write(&entries).unwrap();
    assert!(
        bundle::verify(&t, &[pk], true)
            .unwrap_err()
            .contains("tampered")
    );
    // Extra unlisted file and path traversal.
    let mut extra = zipfile::read(&z).unwrap();
    extra.push(("x.sh".into(), b"rm -rf /".to_vec()));
    assert!(
        bundle::verify(&zipfile::write(&extra).unwrap(), &[pk], true)
            .unwrap_err()
            .contains("not listed")
    );
    let mut trav = zipfile::read(&z).unwrap();
    trav.push(("../../etc/passwd".into(), vec![]));
    assert!(
        bundle::verify(&zipfile::write(&trav).unwrap(), &[pk], true)
            .unwrap_err()
            .contains("unsafe path")
    );
    // Manifest edit invalidates the signature.
    let mut m = zipfile::read(&z).unwrap();
    let s = String::from_utf8(m[0].1.clone())
        .unwrap()
        .replace("verified", "rejected");
    m[0].1 = s.into_bytes();
    assert!(
        bundle::verify(&zipfile::write(&m).unwrap(), &[pk], true)
            .unwrap_err()
            .contains("signature")
    );
    // Unsigned bundles are rejected when a signature is required.
    let u = bundle::export(
        bundle::BundleInput {
            name: "m",
            ir_digest: "sha256:x",
            verdict: None,
            provenance: Default::default(),
            files: files(),
        },
        None,
    )
    .unwrap();
    assert!(bundle::verify(&u, &[pk], true).is_err());
    assert!(bundle::verify(&u, &[], false).is_ok());
    for p in ["/abs", "a/../b", "C:/x", "a\\b", "con.txt", "a/./b"] {
        assert!(bundle::safe_path(p).is_err(), "{p}");
    }
}
