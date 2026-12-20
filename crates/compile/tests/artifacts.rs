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
    let mut a = host::Artifact::load(&lying_module(), &host::Limits::default()).unwrap();
    for e in [
        a.forward(&json!({})).unwrap_err(),
        a.backward(&json!({}), None).unwrap_err(),
        a.info().unwrap_err(),
    ] {
        assert!(e.contains("result"), "{e}");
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
    let files = contractlens_compile::artifacts(ir, &runtime::load().unwrap(), "big").unwrap();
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
