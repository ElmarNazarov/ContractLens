//! WASM artifact differential tests and signed bundle checks (CL-T-23, CL-T-24, CL-T-26).
use contractlens_compile::{ProofStatus, abi, bundle, corpus, host, runtime, zipfile};
use contractlens_core::dsl::parse_mapping;
use contractlens_core::interp::{backward_json, forward_json};
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile, compile_with};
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
    let a = host::Artifact::load(&wasm, &host::Limits::default()).unwrap();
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

/// Tagged unions, `lookup`, `join`, nullable items and fixed-offset dates behave the same in the
/// artifact as in the interpreter, values and typed errors alike.
fn language_ir() -> TransformIr {
    let ty = |j: serde_json::Value| -> Ty { serde_json::from_value(j).unwrap() };
    let item = json!({"kind": "record", "closed": true, "fields": [
        {"name": "id", "type": {"kind": "int", "min": 0, "max": 6}, "required": true, "nullable": false},
        {"name": "big", "type": {"kind": "int"}, "required": true, "nullable": false}]});
    let pay = json!({"kind": "tagged_union", "discriminator": "kind", "cases": [
        {"tag": "card", "type": {"kind": "record", "closed": true, "fields": [
            {"name": "fee", "type": {"kind": "decimal", "precision": 6, "scale": 2}, "required": true, "nullable": false}]}},
        {"tag": "cash", "type": {"kind": "record", "closed": true, "fields": [
            {"name": "fee", "type": {"kind": "int"}, "required": true, "nullable": false}]}}]});
    let list = |item: serde_json::Value| json!({"kind": "vector", "item": item, "maxLen": 4});
    let a = schema(
        "lsrc",
        vec![
            Field::new("pay", ty(pay.clone()), true, false),
            Field::new("items", ty(list(item)), true, false),
            Field::new(
                "want",
                ty(json!({"kind": "int", "min": 0, "max": 6})),
                true,
                false,
            ),
            Field::new("at", ty(json!({"kind": "timestamp"})), true, false),
            Field::new(
                "ns",
                ty(list(json!({"kind": "nullable", "of": {"kind": "int"}}))),
                true,
                false,
            ),
            Field::new(
                "code",
                ty(json!({"kind": "string", "maxLen": 4, "charset": "[0-9A-F]"})),
                true,
                false,
            ),
        ],
    );
    let b = schema(
        "ltgt",
        vec![
            Field::new("pay", ty(pay), true, false),
            Field::new(
                "fee",
                ty(json!({"kind": "decimal", "precision": 18, "scale": 2})),
                true,
                false,
            ),
            Field::new("found", ty(json!({"kind": "int"})), false, false),
            Field::new("pairs", ty(json!({"kind": "int"})), true, false),
            Field::new("day", ty(json!({"kind": "date"})), true, false),
            Field::new(
                "ns",
                ty(list(json!({"kind": "nullable", "of": {"kind": "int"}}))),
                true,
                false,
            ),
            Field::new(
                "code",
                ty(json!({"kind": "string", "pattern": "[\\dA-F]{0,4}"})),
                true,
                false,
            ),
        ],
    );
    let y = r#"apiVersion: contractlens.io/v1
source: lsrc#Order
target: ltgt#Order
mode: preserve_selected
mapping:
  pay: {op: field, path: pay}
  fee:
    op: match_tag
    value: {op: field, path: pay}
    cases:
      card: {op: get, value: {op: item}, path: fee}
      cash: {op: get, value: {op: item}, path: fee}
  found: {op: get, value: {op: lookup, value: {op: field, path: items}, key: id, find: {op: field, path: want}}, path: big}
  pairs:
    op: len
    value: {op: join, left: {op: field, path: items}, right: {op: field, path: items}, on: {left: id, right: id}, max_matches: 1, loss: only the count is kept}
  day: {op: ts_date, value: {op: field, path: at}, tz: '-05:30'}
  ns: {op: field, path: ns}
  code: {op: cast_exact, value: {op: field, path: code}, to: {kind: string, pattern: '[\dA-F]{0,4}'}}
"#;
    let (spec, _) = parse_mapping(y, &Limits::for_mappings()).unwrap_or_else(|d| panic!("{d:?}"));
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &a,
        target: &b,
    });
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

#[test]
fn wasm_matches_the_interpreter_on_unions_joins_and_offsets() {
    let ir = language_ir();
    let mut a = host::Artifact::load(&artifact(&ir), &host::Limits::default()).unwrap();
    let mut g = Gen {
        rng: Rng::new(23),
        literals: &[],
    };
    let mut seen = std::collections::BTreeSet::new();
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
        seen.insert(match want["error"]["code"].as_str() {
            Some(c) => c.to_string(),
            None => format!("ok {}", xj["pay"]["kind"].as_str().unwrap()),
        });
    }
    for s in ["ok card", "ok cash", "E_JOIN_BOUND", "E_OVERFLOW"] {
        assert!(seen.contains(s), "{s} not exercised: {seen:?}");
    }
    let wire = json!({"pay": {"kind": "wire"}, "items": [], "want": 1, "at": "2024-01-01T00:00:00Z", "ns": [], "code": ""});
    assert_eq!(a.forward(&wire).unwrap()["error"]["code"], "E_DOMAIN");
}

#[test]
fn ts_wrapper_encodes_the_active_union_case_exactly() {
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping: node not installed");
        return;
    }
    let dir = write_artifacts(&language_ir(), "union");
    let script = r#"
import { forward, ContractLensError } from "./ts/index.mjs";
import assert from "node:assert/strict";
const base = { items: [], want: 1, at: "2024-01-01T02:00:00Z", ns: [null, 9007199254740993n], code: "AB" };
let y = forward({ ...base, pay: { kind: "cash", fee: 9007199254740993n } });
assert.deepEqual(y.pay, { kind: "cash", fee: "9007199254740993" });
assert.equal(y.fee, "9007199254740993.00");
assert.deepEqual(y.ns, [null, "9007199254740993"]);
assert.equal(y.day, "2023-12-31");
y = forward({ ...base, pay: { kind: "card", fee: "1.5" } });
assert.deepEqual(y.pay, { kind: "card", fee: "1.50" });
assert.throws(() => forward({ ...base, pay: { kind: "wire" } }), (e) => e instanceof ContractLensError && e.code === "E_DOMAIN");
console.log("union ok");
"#;
    std::fs::write(dir.join("check.mjs"), script).unwrap();
    let dts = std::fs::read_to_string(dir.join("ts/index.d.ts")).unwrap();
    let out = std::process::Command::new("node")
        .arg(dir.join("check.mjs"))
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).ok();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success() && text.contains("union ok"), "{text}");
    assert!(dts.contains("\"kind\": \"card\";"), "{dts}");
}

#[test]
fn sandbox_limits_and_blob_checks() {
    let ir = ir();
    let wasm = artifact(&ir);
    let a = host::Artifact::load(&wasm, &host::Limits::default()).unwrap();
    let starved = host::Limits {
        fuel: 10_000,
        ..host::Limits::default()
    };
    let module = host::compile(&wasm).unwrap();
    let r = host::run_export(&module, &starved, "cl_info", None);
    assert!(
        matches!(
            &r,
            Err(host::HostError::Limit {
                kind: host::LimitKind::Fuel,
                ..
            })
        ),
        "fuel exhaustion is a typed limit: {r:?}"
    );
    drop(a);
    // Unpatched runtime reports a typed error instead of guessing.
    let raw = runtime::load().unwrap();
    let u = host::Artifact::load(&raw, &host::Limits::default()).unwrap();
    assert_eq!(u.info().unwrap()["error"]["code"], "E_RUNTIME");
    // Patching is deterministic and rejects non-wasm input.
    assert_eq!(artifact(&ir), wasm);
    assert!(runtime::patch(b"not wasm", &ir).is_err());
}

/// Hand-assembled import-free module with the artifact ABI whose results claim lengths far
/// beyond its memory: `cl_forward`/`cl_backward` return `u64::MAX`, `cl_info` `0:4GiB-1`.
fn lying_module() -> Vec<u8> {
    fn sec(out: &mut Vec<u8>, id: u8, body: &[u8]) {
        out.push(id);
        out.push(body.len() as u8);
        out.extend_from_slice(body);
    }
    fn export(out: &mut Vec<u8>, name: &str, kind: u8, idx: u8) {
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&[kind, idx]);
    }
    let mut m = b"\0asm\x01\0\0\0".to_vec();
    #[rustfmt::skip]
    sec(&mut m, 1, &[4,
        0x60, 1, 0x7f, 1, 0x7f,
        0x60, 2, 0x7f, 0x7f, 0,
        0x60, 2, 0x7f, 0x7f, 1, 0x7e,
        0x60, 0, 1, 0x7e]);
    sec(&mut m, 3, &[5, 0, 1, 2, 2, 3]);
    sec(&mut m, 5, &[1, 0, 1]);
    let mut ex = vec![6];
    export(&mut ex, "memory", 2, 0);
    for (i, n) in [
        "cl_alloc",
        "cl_free",
        "cl_forward",
        "cl_backward",
        "cl_info",
    ]
    .iter()
    .enumerate()
    {
        export(&mut ex, n, 0, i as u8);
    }
    sec(&mut m, 7, &ex);
    #[rustfmt::skip]
    sec(&mut m, 10, &[5,
        4, 0, 0x41, 0, 0x0b,
        2, 0, 0x0b,
        4, 0, 0x42, 0x7f, 0x0b,
        4, 0, 0x42, 0x7f, 0x0b,
        8, 0, 0x42, 0xff, 0xff, 0xff, 0xff, 0x0f, 0x0b]);
    m
}

#[test]
fn oversized_results_are_rejected_before_allocation() {
    // The ABI check in load already calls cl_info, whose result lies outside the memory.
    let e = host::Artifact::load(&lying_module(), &host::Limits::default())
        .err()
        .expect("lying module refused");
    assert!(
        matches!(e, host::HostError::Abi(_)) && e.to_string().contains("result"),
        "{e}"
    );
    let m = host::compile(&lying_module()).unwrap();
    for f in ["cl_forward", "cl_backward"] {
        let e = host::run_export(&m, &host::Limits::default(), f, Some(b"{}")).unwrap_err();
        assert!(e.to_string().contains("result"), "{e}");
    }
}

/// Bijective `key = id` over integers up to 9e18, beyond the 2^53 range of JS numbers.
fn big_int_ir() -> TransformIr {
    let big = Ty::Int {
        min: Some(0),
        max: Some(9_000_000_000_000_000_000),
    };
    let a = schema("bigsrc", vec![Field::new("id", big.clone(), true, false)]);
    let b = schema("bigtgt", vec![Field::new("key", big, true, false)]);
    let y = "apiVersion: contractlens.io/v1\nsource: bigsrc#Order\ntarget: bigtgt#Order\nmode: bijective\nmapping:\n  key: {op: field, path: id}\n";
    let (spec, _) = parse_mapping(y, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &a,
        target: &b,
    });
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

fn write_artifacts(ir: &TransformIr, tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cl-wrap-{tag}-{}", std::process::id()));
    let files = contractlens_compile::artifacts(
        ir,
        &runtime::load().unwrap(),
        "big",
        &contractlens_compile::ProofStatus::unverified(),
    )
    .unwrap();
    for (p, b) in files {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, b).unwrap();
    }
    dir
}

/// Generated TS/JS wrapper: 64-bit integers are exact and round-trip through backward(),
/// unsafe JS numbers are refused, and the time and memory limits are enforced (CL-NFR-09).
#[test]
fn ts_wrapper_is_exact_for_64_bit_integers_and_bounded() {
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping: node not installed");
        return;
    }
    let ir = big_int_ir();
    // Interpreter reference.
    let x = json!({"id": 9007199254740993u64});
    let y = forward_json(&ir, &x).unwrap();
    assert_eq!(y, json!({"key": 9007199254740993u64}));
    let dir = write_artifacts(&ir, "ts");
    let script = r#"
import { forward, backward, ContractLensError, LIMITS } from "./ts/index.mjs";
import assert from "node:assert/strict";
const big = "9007199254740993";
assert.deepEqual(forward({ id: 9007199254740993n }), { key: big });
assert.deepEqual(forward({ id: big }), { key: big });
assert.deepEqual(backward(forward({ id: big })), { id: big });
assert.deepEqual(backward({ key: 8999999999999999999n }), { id: "8999999999999999999" });
assert.deepEqual(forward({ id: 42 }), { key: 42 });
const code = (f) => { try { f(); return "none"; } catch (e) { assert.ok(e instanceof ContractLensError, String(e)); return e.code; } };
assert.equal(code(() => forward({ id: 9007199254740993 })), "E_DOMAIN");
assert.equal(code(() => forward({ id: "9000000000000000001" })), "E_DOMAIN");
assert.equal(code(() => forward({ id: "12a" })), "E_DOMAIN");
// Memory: the artifact declares its maximum, so growing past 64 MiB fails in the engine.
const mod = new WebAssembly.Module((await import("node:fs")).readFileSync(new URL("./ts/runtime.wasm", import.meta.url)));
const mem = new WebAssembly.Instance(mod, {}).exports.memory;
assert.throws(() => mem.grow(LIMITS.memoryBytes / 65536));
// Time: a call outliving its budget (parsing a 20 MB payload takes far longer than 1 ms)
// terminates the worker with a typed error; later calls recover.
LIMITS.timeoutMs = 1;
assert.equal(code(() => forward({ id: 1, pad: "x".repeat(20 << 20) })), "E_LIMIT");
LIMITS.timeoutMs = 10000;
assert.deepEqual(forward({ id: 1 }), { key: 1 });
console.log("ts ok");
"#;
    std::fs::write(dir.join("check.mjs"), script).unwrap();
    // Directly, and from `--input-type=module -e` (whose flags worker threads inherit).
    let runs: [&[&str]; 2] = [
        &[],
        &[
            "--input-type=module",
            "-e",
            "await import((await import('node:url')).pathToFileURL(process.argv[1]))",
        ],
    ];
    let mut fails = vec![];
    for args in runs {
        let out = std::process::Command::new("node")
            .args(args)
            .arg(dir.join("check.mjs"))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if !(out.status.success() && text.contains("ts ok")) {
            fails.push(format!("{args:?}: {text}"));
        }
    }
    std::fs::remove_dir_all(&dir).ok();
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// The Python wrapper carries the same values exactly (skipped without wasmtime).
#[test]
fn python_wrapper_is_exact_for_64_bit_integers() {
    let py = std::env::var("CONTRACTLENS_TEST_PYTHON").unwrap_or_else(|_| "python3".into());
    let ok = std::process::Command::new(&py)
        .args(["-c", "import wasmtime"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipping: python3 with wasmtime not available");
        return;
    }
    let dir = write_artifacts(&big_int_ir(), "py");
    let out = std::process::Command::new(&py)
        .current_dir(dir.join("python"))
        .args([
            "-c",
            "import contractlens_big as m\nx={'id': 9007199254740993}\ny=m.forward(x)\nassert y=={'key': 9007199254740993}, y\nassert m.backward(y)==x\nprint('py ok')",
        ])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
    assert!(out.status.success() && text.contains("py ok"), "{text}");
}

/// Lens with a 60 s complement TTL: `id` is kept, `warehouse` is retained in the complement.
fn ttl_lens_ir() -> TransformIr {
    let a = schema(
        "lsrc",
        vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("warehouse", Ty::string(), true, false),
        ],
    );
    let b = schema("ltgt", vec![Field::new("id", Ty::string(), true, false)]);
    let y = "apiVersion: contractlens.io/v1\nsource: lsrc#Order\ntarget: ltgt#Order\nmode: lens\ncomplement: {fields: [warehouse], key: id, ttlSeconds: 60}\nlossPolicy: {complement: enabled}\nmapping:\n  id: {op: field, path: id}\ninverse:\n  id: {op: field, path: id}\n  warehouse: {op: complement, path: warehouse}\n";
    let (spec, _) = parse_mapping(y, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &a,
        target: &b,
    });
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

/// Generated lens wrappers enforce the complement TTL by default: `now` defaults to the
/// current time (Unix seconds) and an explicit `now` still overrides it.
#[test]
fn lens_wrappers_enforce_ttl_by_default() {
    let ir = ttl_lens_ir();
    let have_node = std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if have_node {
        let dir = write_artifacts(&ir, "ttl-ts");
        let script = r#"
import { lensGet, lensPut, ContractLensError } from "./ts/index.mjs";
import assert from "node:assert/strict";
const code = (f) => { try { f(); return "none"; } catch (e) { assert.ok(e instanceof ContractLensError, String(e)); return e.code; } };
const src = { id: "A1", warehouse: "W9" };
const now = Math.floor(Date.now() / 1000);
const old = lensGet(src, 1, now - 3600);
assert.equal(code(() => lensPut(old.view, old.snapshot)), "E_COMPLEMENT_EXPIRED");
assert.deepEqual(lensPut(old.view, old.snapshot, 1, now - 3599), src);
const fresh = lensGet(src, 1, now);
assert.deepEqual(lensPut(fresh.view, fresh.snapshot), src);
console.log("ts ok");
"#;
        std::fs::write(dir.join("check.mjs"), script).unwrap();
        let out = std::process::Command::new("node")
            .arg(dir.join("check.mjs"))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::remove_dir_all(&dir).ok();
        assert!(out.status.success() && text.contains("ts ok"), "{text}");
    } else {
        eprintln!("skipping TS: node not installed");
    }
    let py = std::env::var("CONTRACTLENS_TEST_PYTHON").unwrap_or_else(|_| "python3".into());
    let have_py = std::process::Command::new(&py)
        .args(["-c", "import wasmtime"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !have_py {
        eprintln!("skipping Python: python3 with wasmtime not available");
        return;
    }
    let dir = write_artifacts(&ir, "ttl-py");
    let out = std::process::Command::new(&py)
        .current_dir(dir.join("python"))
        .args([
            "-c",
            "import time\nimport contractlens_big as m\nsrc={'id': 'A1', 'warehouse': 'W9'}\nnow=int(time.time())\nview, snap = m.lens_get(src, 1, now - 3600)\ntry:\n    m.lens_put(view, snap)\n    raise SystemExit('expired snapshot accepted')\nexcept m.ContractLensError as e:\n    assert e.code == 'E_COMPLEMENT_EXPIRED', e\nassert m.lens_put(view, snap, 1, now - 3599) == src\nview, snap = m.lens_get(src, 1, now)\nassert m.lens_put(view, snap) == src\nprint('py ok')",
        ])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
    assert!(out.status.success() && text.contains("py ok"), "{text}");
}

fn files() -> Vec<(String, Vec<u8>)> {
    vec![
        ("ir.json".into(), b"{}".to_vec()),
        ("wasm/mapping.wasm".into(), vec![0, 97, 115, 109]),
        ("report.json".into(), b"{\"verdict\":\"verified\"}".to_vec()),
    ]
}

fn sections() -> bundle::Sections {
    bundle::Sections {
        versions: json!({"product": "0", "compiler": "0", "semantics": "s", "ir": "1", "abi": 1, "runtime": null, "solver": null}),
        schemas: json!([{"role": "source", "digest": "sha256:a", "license": null}]),
        policy_refs: json!([{"name": "project-policy", "digest": "sha256:p"}]),
        approvals: json!([]),
        tests: json!({"witnessFixtures": 0, "userFixtures": null, "differential": null}),
        backend_checks: json!([]),
        stale: false,
        stale_reason: None,
        unverified: false,
    }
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
            sections: sections(),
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
                sections: sections(),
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
    // Without a required signature, a valid signature by an untrusted key is reported as such,
    // never as `signed_by` (CL-FR-25).
    for keys in [vec![other], vec![]] {
        let v = bundle::verify(&z, &keys, false).unwrap();
        assert_eq!(v.signed_by, None);
        assert_eq!(v.untrusted_signer, Some(bundle::key_id(&pk)));
    }
    // A manifest that lacks a v1 section fails the schema check before anything else.
    let mut m = zipfile::read(&z).unwrap();
    let mut doc: serde_json::Value = serde_json::from_slice(&m[0].1).unwrap();
    doc.as_object_mut().unwrap().remove("backendChecks");
    m[0].1 = canonical_json(&doc).into_bytes();
    let e = bundle::verify(&zipfile::write(&m).unwrap(), &[pk], true).unwrap_err();
    assert!(e.contains("backendChecks"), "{e}");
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
        .replace("\"verdict\":\"verified\"", "\"verdict\":\"rejected\"");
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
            sections: sections(),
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

/// Legal samples of `ty` from the verifier's generator (deterministic).
fn samples(ty: &Ty, seed: u64, n: usize) -> Vec<serde_json::Value> {
    let lits: Vec<String> = vec![];
    let mut g = Gen {
        rng: Rng::new(seed),
        literals: &lits,
    };
    (0..n * 3)
        .filter_map(|_| g.sample(ty).map(|v| v.to_json()))
        .take(n)
        .collect()
}

/// Every backend case of `ir` gives the interpreter's envelope through the Rust host.
fn assert_backend_parity(ir: &TransformIr, inputs: &[serde_json::Value]) -> usize {
    let a = host::Artifact::load(&artifact(ir), &host::Limits::default()).unwrap();
    let cases = corpus::backend_cases(ir, inputs, 2000);
    let mut bad = vec![];
    for c in &cases {
        let got = a.run_case(c.func, &c.input).unwrap();
        if canonical_json(&got) != canonical_json(&c.expect) {
            bad.push(format!(
                "{} {}: input {} got {} want {}",
                c.func, c.label, c.input, got, c.expect
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{} mismatches:\n{}",
        bad.len(),
        bad.join("\n")
    );
    cases.len()
}

/// Curated, versioned regression corpus: inputs that once differed between hosts or exercise
/// encodings (multibyte lengths, exponents, big integers, surrogates). Expectations are computed
/// by the interpreter at test time.
const CURATED: &str = include_str!("corpus/curated-v1.jsonl");

/// Full envelope comparison, interpreter vs WASM, on legal samples, rule-derived edges,
/// mutated inputs (wrong types, null/missing/extra keys, i64 ±1, decimal range and scale,
/// multibyte over-long strings, permuted lists) and raw byte inputs (CL-FR-29, CL-T-23).
#[test]
fn wasm_matches_interpreter_on_invalid_and_utf8_inputs() {
    let multibyte = Ty::Record {
        fields: vec![
            Field::new(
                "name",
                Ty::String {
                    min_len: 1,
                    max_len: Some(4),
                    pattern: None,
                    format: None,
                    charset: None,
                },
                true,
                false,
            ),
            Field::new(
                "amount",
                Ty::Decimal {
                    precision: 6,
                    scale: 2,
                    min: Some("-100.00".into()),
                    max: Some("100.00".into()),
                    max_fraction_digits: Some(2),
                },
                true,
                false,
            ),
            Field::new(
                "tags",
                Ty::Vector {
                    item: Box::new(Ty::string()),
                    min_len: 0,
                    max_len: Some(3),
                    unique: false,
                },
                false,
                false,
            ),
        ],
        closed: true,
    };
    let mb_ir = {
        let mut a = SchemaIr::new("mbsrc", "test", "1", "sha256:mbsrc".to_string());
        a.entities.insert("Order".into(), multibyte.clone());
        let mut b = SchemaIr::new("mbtgt", "test", "1", "sha256:mbtgt".to_string());
        b.entities.insert("Order".into(), multibyte);
        let y = "apiVersion: contractlens.io/v1\nsource: mbsrc#Order\ntarget: mbtgt#Order\nmode: bijective\nmapping:\n  name: {op: field, path: name}\n  amount: {op: field, path: amount}\n  tags: {op: field, path: tags}\n";
        let (spec, _) = parse_mapping(y, &Limits::for_mappings()).unwrap();
        let (ir, d) = compile(&CompileInput {
            spec: &spec,
            source: &a,
            target: &b,
        });
        ir.unwrap_or_else(|| panic!("{d:?}"))
    };
    let mut total = 0;
    for (name, ir) in [
        ("orders", ir()),
        ("bigint", big_int_ir()),
        ("lens", ttl_lens_ir()),
        ("multibyte", mb_ir),
    ] {
        let mut inputs = samples(&ir.source, 11, 40);
        // Curated regression inputs for this mapping.
        for line in CURATED.lines().filter(|l| !l.trim().is_empty()) {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            if v.get("corpusVersion").is_some() {
                assert_eq!(v["corpusVersion"], 1);
                continue;
            }
            if v["mapping"] == name {
                inputs.push(v["input"].clone());
            }
        }
        total += assert_backend_parity(&ir, &inputs);
        // Byte level: what the guest parses itself must agree with the interpreter's serde_json
        // parse, including invalid UTF-8 and non-JSON (E_INPUT).
        let a = host::Artifact::load(&artifact(&ir), &host::Limits::default()).unwrap();
        for (label, bytes) in corpus::raw_inputs(&inputs[0]) {
            let got = a.forward_bytes(&bytes).unwrap();
            let want = corpus::interp_bytes(&ir, &bytes);
            assert_eq!(
                canonical_json(&got),
                canonical_json(&want),
                "{name} {label}: {:?}",
                String::from_utf8_lossy(&bytes)
            );
            total += 1;
        }
    }
    eprintln!("wasm+interpreter: {total} cases, 0 mismatches");
    assert!(total > 400, "{total}");
}

/// Lens ABI parity: get/put envelopes of the artifact equal the interpreter's, including
/// tampered, stale-revision, wrong-version, expired, missing-now, missing, malformed and
/// other-entity snapshots (CL-FR-31).
#[test]
fn lens_abi_matches_interpreter() {
    let ir = ttl_lens_ir();
    let inputs = samples(&ir.source, 5, 20);
    let cases = corpus::backend_cases(&ir, &inputs, 2000);
    for want in [
        "tampered snapshot",
        "snapshot of another mapping revision",
        "wrong expectedVersion",
        "expired snapshot",
        "missing now",
        "missing snapshot",
        "malformed snapshot",
        "snapshot of another entity",
        "no expectedVersion",
    ] {
        assert!(
            cases.iter().any(|c| c.label == want),
            "corpus lacks lens case {want}"
        );
    }
    let codes = |label: &str| {
        cases.iter().find(|c| c.label == label).unwrap().expect["error"]["code"]
            .as_str()
            .unwrap_or("ok")
            .to_string()
    };
    assert_eq!(codes("tampered snapshot"), "E_COMPLEMENT_TAMPERED");
    assert_eq!(
        codes("snapshot of another mapping revision"),
        "E_COMPLEMENT_STALE"
    );
    assert_eq!(codes("wrong expectedVersion"), "E_COMPLEMENT_STALE");
    assert_eq!(codes("expired snapshot"), "E_COMPLEMENT_EXPIRED");
    assert_eq!(codes("missing snapshot"), "E_COMPLEMENT_MISSING");
    let n = assert_backend_parity(&ir, &inputs);
    assert!(n > 40, "{n}");
}

/// Hand-written guest exercising the sandbox: `cl_info` reports `info`; `cl_forward` with a
/// 1-byte input traps (unreachable), with a 2-byte input grows memory past the cap (and
/// records it in `cl_oom`), otherwise loops forever.
fn hostile_module(info: &str, with_import: bool, max_pages: Option<u32>) -> Vec<u8> {
    let import = if with_import {
        r#"(import "env" "now" (func $now (result i64)))"#
    } else {
        ""
    };
    let mem = match max_pages {
        Some(m) => format!("(memory (export \"memory\") 1 {m})"),
        None => "(memory (export \"memory\") 1)".into(),
    };
    let data = info.replace('\\', "\\\\").replace('"', "\\\"");
    let wat = format!(
        r#"(module
  {import}
  {mem}
  (global $oom (mut i32) (i32.const 0))
  (data (i32.const 1024) "{data}")
  (func (export "cl_alloc") (param i32) (result i32) (i32.const 4096))
  (func (export "cl_free") (param i32 i32))
  (func (export "cl_info") (result i64)
    (i64.or (i64.shl (i64.const 1024) (i64.const 32)) (i64.const {len})))
  (func (export "cl_oom") (result i32) (global.get $oom))
  (func $f (param $p i32) (param $l i32) (result i64)
    (if (i32.eq (local.get $l) (i32.const 1)) (then unreachable))
    (if (i32.eq (local.get $l) (i32.const 2))
      (then
        (if (i32.eq (memory.grow (i32.const 2000)) (i32.const -1))
          (then (global.set $oom (i32.const 1)) unreachable))))
    (loop $spin (br $spin))
    (i64.const 0))
  (export "cl_forward" (func $f))
  (export "cl_backward" (func $f)))"#,
        len = info.len()
    );
    wat::parse_str(&wat).unwrap()
}

fn info_json(abi_version: u32, ir: &TransformIr) -> String {
    canonical_json(
        &json!({"abiVersion": abi_version, "irDigest": ir.digest(), "semantics": ir.semantics, "mode": "bijective", "hasInverse": true}),
    )
}

fn python() -> Option<String> {
    let py = std::env::var("CONTRACTLENS_TEST_PYTHON").unwrap_or_else(|_| "python3".into());
    std::process::Command::new(&py)
        .args(["-c", "import wasmtime"])
        .output()
        .is_ok_and(|o| o.status.success())
        .then_some(py)
}

fn node() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Generated packages for `ir` with `runtime.wasm` replaced by `wasm`.
fn packages_with_module(ir: &TransformIr, tag: &str, wasm: &[u8]) -> std::path::PathBuf {
    let dir = write_artifacts(ir, tag);
    std::fs::write(dir.join("python/contractlens_big/runtime.wasm"), wasm).unwrap();
    std::fs::write(dir.join("ts/runtime.wasm"), wasm).unwrap();
    dir
}

fn run_py(dir: &std::path::Path, py: &str, code: &str) -> String {
    let out = std::process::Command::new(py)
        .current_dir(dir.join("python"))
        .args(["-c", code])
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn run_node(dir: &std::path::Path, script: &str) -> String {
    std::fs::write(dir.join("check.mjs"), script).unwrap();
    let out = std::process::Command::new("node")
        .arg(dir.join("check.mjs"))
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const PY_CODE: &str = "import contractlens_big as m\ndef code(f):\n    try:\n        f()\n        return 'none'\n    except m.ContractLensError as e:\n        return e.code\n";
const JS_CODE: &str = "import * as m from './ts/index.mjs';\nconst code = (f) => { try { f(); return 'none'; } catch (e) { if (!(e instanceof m.ContractLensError)) return 'untyped:' + e; return e.code; } };\n";

/// A module importing host functions is refused before it runs, by the Rust host and by both
/// generated wrappers (E_ABI).
#[test]
fn import_bearing_artifact_is_refused() {
    let ir = big_int_ir();
    let wasm = hostile_module(&info_json(abi::ABI_VERSION, &ir), true, Some(1024));
    let e = host::Artifact::load(&wasm, &host::Limits::default())
        .err()
        .expect("refused");
    assert!(
        matches!(e, host::HostError::Abi(_)) && e.to_string().contains("env.now"),
        "{e}"
    );
    assert_eq!(e.code(), "E_ABI");
    let dir = packages_with_module(&ir, "imports", &wasm);
    if let Some(py) = python() {
        let t = run_py(
            &dir,
            &py,
            &format!("{PY_CODE}print('py', code(lambda: m.forward({{'id': 1}})))"),
        );
        assert!(t.contains("py E_ABI"), "{t}");
    }
    if node() {
        let t = run_node(
            &dir,
            "try { await import('./ts/index.mjs'); console.log('ts loaded'); } catch (e) { console.log('ts', e.code); }",
        );
        assert!(t.contains("ts E_ABI"), "{t}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// Memory growth past the cap fails with a typed limit (no panic, no abort of the host): the
/// real runtime on an input that needs more than 64 MiB, a guest growing its memory directly,
/// and the same guest through both wrappers.
#[test]
fn guest_memory_growth_beyond_limit_fails() {
    let a = host::Artifact::load(&artifact(&ir()), &host::Limits::default()).unwrap();
    let big = format!("{{\"id\":\"{}\"}}", "x".repeat(40 << 20));
    let e = a.forward_bytes(big.as_bytes()).unwrap_err();
    assert!(
        matches!(
            e,
            host::HostError::Limit {
                kind: host::LimitKind::Memory,
                ..
            }
        ),
        "{e}"
    );
    // The host recovers: the next call runs normally in a fresh instance.
    assert!(
        a.forward(&json!({"id": "1", "state": "new", "weight_g": 1, "price": 1}))
            .unwrap()
            .get("ok")
            .is_some()
    );
    let ir = big_int_ir();
    for max in [Some(1024), None] {
        let wasm = hostile_module(&info_json(abi::ABI_VERSION, &ir), false, max);
        let h = host::Artifact::load(&wasm, &host::Limits::default()).unwrap();
        let e = h.forward(&json!({})).unwrap_err();
        assert!(
            matches!(
                e,
                host::HostError::Limit {
                    kind: host::LimitKind::Memory,
                    ..
                }
            ),
            "max {max:?}: {e}"
        );
    }
    let wasm = hostile_module(&info_json(abi::ABI_VERSION, &ir), false, Some(1024));
    let dir = packages_with_module(&ir, "memory", &wasm);
    if let Some(py) = python() {
        let t = run_py(
            &dir,
            &py,
            &format!("{PY_CODE}print('py', code(lambda: m.forward({{}})))"),
        );
        assert!(t.contains("py E_LIMIT"), "{t}");
    }
    if node() {
        let t = run_node(
            &dir,
            &format!("{JS_CODE}console.log('ts', code(() => m.forward({{}})));"),
        );
        assert!(t.contains("ts E_LIMIT"), "{t}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// Fuel, wall-clock time and memory exhaustion are E_LIMIT and other traps E_TRAP in the Rust
/// host and both generated wrappers; the CLI and server map E_LIMIT to RESOURCE_LIMIT.
#[test]
fn limits_fail_with_same_typed_code_in_all_hosts() {
    let ir = big_int_ir();
    let wasm = hostile_module(&info_json(abi::ABI_VERSION, &ir), false, Some(1024));
    let quick = host::Limits {
        fuel: 50_000_000,
        ..host::Limits::default()
    };
    let h = host::Artifact::load(&wasm, &quick).unwrap();
    let kind = |r: Result<serde_json::Value, host::HostError>| match r {
        Err(host::HostError::Limit { kind, .. }) => format!("E_LIMIT/{}", kind.as_str()),
        Err(e) => e.code().to_string(),
        Ok(v) => format!("ok {v}"),
    };
    assert_eq!(kind(h.forward(&json!("x"))), "E_LIMIT/fuel");
    assert_eq!(kind(h.forward(&json!({}))), "E_LIMIT/memory");
    assert_eq!(kind(h.forward(&json!(1))), "E_TRAP");
    let slow = host::Limits {
        fuel: u64::MAX,
        timeout_ms: 200,
        ..host::Limits::default()
    };
    let h = host::Artifact::load(&wasm, &slow).unwrap();
    let t = std::time::Instant::now();
    assert_eq!(kind(h.forward(&json!("x"))), "E_LIMIT/time");
    assert!(
        t.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t.elapsed()
    );
    let dir = packages_with_module(&ir, "limits", &wasm);
    if let Some(py) = python() {
        let t = run_py(
            &dir,
            &py,
            &format!(
                "{PY_CODE}m.FUEL = 50_000_000\nprint('fuel', code(lambda: m.forward('x')))\nprint('mem', code(lambda: m.forward({{}})))\nprint('trap', code(lambda: m.forward(1)))\nm.FUEL = 10**18\nm.TIMEOUT_S = 0.2\nprint('time', code(lambda: m.forward('x')))\n"
            ),
        );
        for want in ["fuel E_LIMIT", "mem E_LIMIT", "trap E_TRAP", "time E_LIMIT"] {
            assert!(t.contains(want), "python: {want}: {t}");
        }
    }
    if node() {
        let t = run_node(
            &dir,
            &format!(
                "{JS_CODE}m.LIMITS.timeoutMs = 300;\nconsole.log('time', code(() => m.forward('x')));\nconsole.log('mem', code(() => m.forward({{}})));\nconsole.log('trap', code(() => m.forward(1)));\n"
            ),
        );
        for want in ["time E_LIMIT", "mem E_LIMIT", "trap E_TRAP"] {
            assert!(t.contains(want), "ts: {want}: {t}");
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_running_call_can_be_cancelled() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let wasm = hostile_module(&info_json(abi::ABI_VERSION, &big_int_ir()), false, None);
    let module = host::compile(&wasm).unwrap();
    // Only the flag can end this call early: no fuel limit and a minute of wall clock.
    let limits = host::Limits {
        fuel: u64::MAX,
        timeout_ms: 60_000,
        ..host::Limits::default()
    };
    let flag = Arc::new(AtomicBool::new(false));
    let setter = {
        let flag = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            flag.store(true, Ordering::Relaxed);
        })
    };
    let t = std::time::Instant::now();
    // A 3-byte input loops forever.
    let r =
        host::run_export_cancellable(&module, &limits, "cl_forward", Some(b"\"x\""), Some(&flag));
    setter.join().unwrap();
    assert!(matches!(r, Err(host::HostError::Cancelled)), "{r:?}");
    assert!(
        t.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        t.elapsed()
    );
    // A flag that is already set refuses the call.
    let r = host::run_export_cancellable(&module, &limits, "cl_info", None, Some(&flag));
    assert_eq!(r.unwrap_err().code(), "E_CANCELLED");
}

/// The artifact reports the ABI version in `cl_info`; the Rust host and both wrappers refuse
/// another ABI version, and the wrappers another IR digest (E_ABI). The error catalog covers
/// every code the runtime and interpreter emit.
#[test]
fn abi_version_checked() {
    let ir = big_int_ir();
    let real = host::Artifact::load(&artifact(&ir), &host::Limits::default()).unwrap();
    assert_eq!(real.info().unwrap()["abiVersion"], json!(abi::ABI_VERSION));
    let other = hostile_module(&info_json(abi::ABI_VERSION + 98, &ir), false, Some(1024));
    let e = host::Artifact::load(&other, &host::Limits::default())
        .err()
        .expect("refused");
    assert!(e.to_string().contains("ABI version 99"), "{e}");
    let mut wrong_ir = ir.clone();
    wrong_ir.semantics = format!("{}-other", wrong_ir.semantics);
    for (tag, wasm) in [
        ("abi", other),
        (
            "irdigest",
            hostile_module(&info_json(abi::ABI_VERSION, &wrong_ir), false, Some(1024)),
        ),
    ] {
        let dir = packages_with_module(&ir, tag, &wasm);
        if let Some(py) = python() {
            let t = run_py(
                &dir,
                &py,
                &format!("{PY_CODE}print('py', code(lambda: m.forward(1)))"),
            );
            assert!(t.contains("py E_ABI"), "{tag}: {t}");
        }
        if node() {
            let t = run_node(
                &dir,
                &format!("{JS_CODE}console.log('ts', code(() => m.forward(1)));"),
            );
            assert!(t.contains("ts E_ABI"), "{tag}: {t}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
    // Error catalog completeness: every `"E_..."` literal in the interpreter, runtime and host.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut missing = std::collections::BTreeSet::new();
    for dir in ["core/src", "wasm-runtime/src", "compile/src"] {
        for f in std::fs::read_dir(root.join(dir)).unwrap() {
            let p = f.unwrap().path();
            if p.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            for (i, _) in text.match_indices("\"E_") {
                let code: String = text[i + 1..]
                    .chars()
                    .take_while(|c| c.is_ascii_uppercase() || *c == '_')
                    .collect();
                if code.len() > 2 && !abi::is_known_code(&code) {
                    missing.insert(format!("{code} ({})", p.display()));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "codes missing from abi::ERROR_CODES: {missing:?}"
    );
}

/// A schema too wide for the artifact's IR capacity is a typed `TooLarge` patch error (which
/// the CLI and server report as RESOURCE_LIMIT / UNSUPPORTED), not an internal error.
#[test]
fn oversized_ir_is_typed_unsupported() {
    let fields: Vec<Field> = (0..2500)
        .map(|i| {
            Field::new(
                &format!("a_rather_long_field_name_number_{i:05}"),
                Ty::string(),
                true,
                false,
            )
        })
        .collect();
    let a = schema("widesrc", fields.clone());
    let b = schema("widetgt", fields.clone());
    let mut y = "apiVersion: contractlens.io/v1\nsource: widesrc#Order\ntarget: widetgt#Order\nmode: bijective\nmapping:\n".to_string();
    for f in &fields {
        y.push_str(&format!("  {}: {{op: field, path: {}}}\n", f.name, f.name));
    }
    // The default node budget refuses such a mapping earlier; an approved override lets it through
    // to the artifact capacity check under test.
    assert_eq!(
        parse_mapping(&y, &Limits::for_mappings()).unwrap_err()[0].code,
        "LIMIT_EXPR_NODES"
    );
    let approved = Limits {
        max_expr_nodes: 10_000,
        max_type_nodes: 20_000,
        ..Limits::for_mappings()
    };
    let (spec, d) = parse_mapping(&y, &approved).unwrap_or_else(|e| panic!("{e:?}"));
    let (ir, d2) = compile_with(
        &CompileInput {
            spec: &spec,
            source: &a,
            target: &b,
        },
        &approved,
    );
    let ir = ir.unwrap_or_else(|| panic!("{d:?} {d2:?}"));
    match runtime::patch(&runtime::load().unwrap(), &ir) {
        Err(runtime::PatchError::TooLarge { bytes, capacity }) => {
            assert!(bytes > capacity && capacity == runtime::CAPACITY)
        }
        other => panic!("expected TooLarge, got {:?}", other.map(|w| w.len())),
    }
    assert!(matches!(
        runtime::patch(b"not wasm", &ir),
        Err(runtime::PatchError::TooLarge { .. }) | Err(runtime::PatchError::NotWasm)
    ));
    assert!(matches!(
        runtime::patch(b"not wasm", &big_int_ir()),
        Err(runtime::PatchError::NotWasm)
    ));
}

/// Without a verified result the packages say so (constants, docstrings, package description)
/// while the WASM bytes are identical to the verified build.
#[test]
fn unverified_build_is_labelled() {
    let ir = big_int_ir();
    let rt = runtime::load().unwrap();
    let v =
        contractlens_compile::artifacts(&ir, &rt, "big", &ProofStatus::verified("vr-1")).unwrap();
    let u = contractlens_compile::artifacts(&ir, &rt, "big", &ProofStatus::unverified()).unwrap();
    let get = |files: &[(String, Vec<u8>)], p: &str| {
        String::from_utf8_lossy(&files.iter().find(|(n, _)| n == p).unwrap().1).to_string()
    };
    let wasm = |files: &[(String, Vec<u8>)]| {
        files
            .iter()
            .find(|(n, _)| n == "wasm/mapping.wasm")
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(
        wasm(&v),
        wasm(&u),
        "wasm bytes do not depend on the proof status"
    );
    let (pv, pu) = (
        get(&v, "python/contractlens_big/__init__.py"),
        get(&u, "python/contractlens_big/__init__.py"),
    );
    assert!(
        pv.contains("PROOF_STATUS = \"verified\"")
            && pv.contains("VERIFIED_RESULT: Optional[str] = \"vr-1\"")
    );
    assert!(
        pu.contains("PROOF_STATUS = \"unverified\"")
            && pu.contains("VERIFIED_RESULT: Optional[str] = None")
    );
    assert!(pu.contains("UNVERIFIED build") && !pv.contains("UNVERIFIED build"));
    assert!(pv.contains(&format!("IR_DIGEST = \"{}\"", ir.digest())));
    let (jv, ju) = (get(&v, "ts/index.mjs"), get(&u, "ts/index.mjs"));
    assert!(
        jv.contains("PROOF_STATUS = \"verified\"") && ju.contains("PROOF_STATUS = \"unverified\"")
    );
    assert!(get(&u, "ts/index.d.ts").contains("UNVERIFIED build"));
    assert!(get(&u, "ts/package.json").contains("unverified"));
    // Deterministic package version derived from the IR digest.
    let ver = contractlens_compile::package_version(&ir);
    assert!(get(&v, "python/pyproject.toml").contains(&format!("version = \"{ver}\"")));
    assert!(get(&v, "python/pyproject.toml").contains("[build-system]"));
    assert!(get(&v, "ts/package.json").contains(&ver));
}

/// The generated code imports only an allowlisted set of modules, and the WASM module itself
/// imports nothing (CL-NFR-12).
#[test]
fn generated_imports_are_allowlisted() {
    const PY: &[&str] = &[
        "__future__",
        "dataclasses",
        "decimal",
        "hashlib",
        "importlib",
        "json",
        "threading",
        "time",
        "typing",
        "wasmtime",
    ];
    const JS: &[&str] = &["node:crypto", "node:fs", "node:worker_threads"];
    for ir in [ir(), big_int_ir(), ttl_lens_ir()] {
        let files = contractlens_compile::artifacts(
            &ir,
            &runtime::load().unwrap(),
            "allow",
            &ProofStatus::unverified(),
        )
        .unwrap();
        let get = |p: &str| {
            String::from_utf8(files.iter().find(|(n, _)| n == p).unwrap().1.clone()).unwrap()
        };
        let py = get("python/contractlens_allow/__init__.py");
        for line in py.lines() {
            let root = if let Some(r) = line.strip_prefix("import ") {
                r.split([' ', '.', ',']).next().unwrap()
            } else if let Some(r) = line.strip_prefix("from ") {
                r.split([' ', '.']).next().unwrap()
            } else {
                continue;
            };
            assert!(PY.contains(&root), "python imports {root}");
        }
        let js = get("ts/index.mjs");
        for line in js.lines().filter(|l| l.starts_with("import ")) {
            let spec = line.rsplit('"').nth(1).unwrap();
            assert!(JS.contains(&spec), "js imports {spec}");
        }
        assert!(!js.contains("require(\"node:") || js.contains("require(\"node:worker_threads\")"));
        let wasm = files
            .iter()
            .find(|(n, _)| n == "wasm/mapping.wasm")
            .unwrap();
        // host::compile refuses import-bearing modules.
        host::compile(&wasm.1).unwrap();
    }
}
