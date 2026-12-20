//! Runtime-adapter plugins through the sandbox (CL-FR-35, CL-T-31): grants, pins, limits, strict
//! results, and the contract suite on good and bad plugins. The GTIN and Avro reference plugins
//! are skipped until they are built, unless CONTRACTLENS_REQUIRE_PLUGIN is set (CI).
use contractlens_compile::adapter::{
    Adapter, AdapterError, AdapterLimits, AdapterSet, Grant, RUNTIME_ADAPTER,
};
use contractlens_compile::{host, plugin_suite};
use contractlens_core::digest::sha256;
use contractlens_core::plugin_op::{PluginCall, PluginHost};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn reference(name: &str, tag: &str) -> Option<PathBuf> {
    let target = std::env::var("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")));
    let file = format!("contractlens_plugin_{name}.wasm");
    let wasm = target.join("wasm32-unknown-unknown/wasm").join(&file);
    if !wasm.exists() {
        assert!(
            std::env::var("CONTRACTLENS_REQUIRE_PLUGIN").is_err(),
            "{} is not built",
            wasm.display()
        );
        eprintln!("skipping: build plugins/{name} for wasm32 first");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("cl-adapter-{name}-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&wasm, dir.join(&file)).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins")
        .join(name);
    for f in ["plugin.json", "conformance.json"] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    Some(dir)
}

fn failed(r: &plugin_suite::SuiteReport) -> Vec<&str> {
    let bad = r.checks.iter().filter(|c| !c.passed);
    bad.map(|c| c.id.as_str()).collect()
}

const CHECKS: &[&str] = &[
    "load",
    "cases",
    "capability_denied",
    "digest_mismatch",
    "version_mismatch",
    "normal",
    "refused_input",
    "malformed_request",
    "timeout",
    "cancel",
    "retry_idempotent",
    "malformed_result",
    "oversized_result",
    "cleanup",
];

#[test]
fn reference_plugins_pass_the_contract_suite() {
    for name in ["gtin", "avro"] {
        let Some(dir) = reference(name, "suite") else {
            return;
        };
        let r = plugin_suite::run(&dir, None).unwrap();
        assert!(r.passed, "{name}: {r:#?}");
        let ids: Vec<&str> = r.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, CHECKS);
        // Under a pin the module does not have, the plugin is not even loaded.
        let r = plugin_suite::run(&dir, Some(&sha256(b"other"))).unwrap();
        assert!(!r.passed);
        assert_eq!(failed(&r), ["load"]);
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn the_reference_adapter_runs_under_its_grant_only() {
    let Some(dir) = reference("gtin", "grant") else {
        return;
    };
    let digest = sha256(&std::fs::read(dir.join("contractlens_plugin_gtin.wasm")).unwrap());
    let a = Arc::new(Adapter::load(&dir, &Grant::new(&digest, &[RUNTIME_ADAPTER])).unwrap());
    let e = Adapter::load(&dir, &Grant::new(&digest, &["schema-import"])).unwrap_err();
    assert!(matches!(e, AdapterError::CapabilityDenied(_)), "{e:?}");
    let set = AdapterSet::new(vec![a.clone()], AdapterLimits::default(), None);
    let call = |operation: &str, digest: &str, x: Value| {
        set.call(
            PluginCall {
                plugin: "gtin",
                operation,
                digest,
            },
            &x,
        )
        .map_err(|e| e.code)
    };
    assert_eq!(
        call("normalize", &digest, json!("73513537")),
        Ok(json!("00000073513537"))
    );
    for (op, d, x, code) in [
        (
            "normalize",
            digest.as_str(),
            json!("73513538"),
            "E_PLUGIN_FAILED",
        ),
        (
            "normalize",
            &digest,
            json!("123456789012345"),
            "E_PLUGIN_INPUT",
        ),
        ("normalize", &digest, json!(5), "E_PLUGIN_INPUT"),
        ("other", &digest, json!("1"), "E_PLUGIN_DENIED"),
        ("normalize", &sha256(b"x"), json!("1"), "E_PLUGIN_MISMATCH"),
    ] {
        assert_eq!(call(op, d, x.clone()), Err(code.to_string()), "{op} {x}");
    }
    // The contract in the module wins over an edited manifest.
    let text = std::fs::read_to_string(dir.join("plugin.json")).unwrap();
    let edited = text.replace("\"maxLen\": 64", "\"maxLen\": 99");
    assert_ne!(text, edited);
    std::fs::write(dir.join("plugin.json"), edited).unwrap();
    let e = Adapter::load(&dir, &Grant::new(&digest, &[RUNTIME_ADAPTER])).unwrap_err();
    assert!(matches!(e, AdapterError::VersionMismatch(_)), "{e:?}");
    std::fs::remove_dir_all(&dir).ok();
}

fn manifest(extra: Value) -> Value {
    let mut m = json!({
        "apiVersion": "contractlens.io/v1", "kind": "AdapterPlugin", "abiVersion": 1,
        "name": "t", "version": "1.0.0", "license": "MIT",
        "capabilities": ["runtime-adapter"], "wasm": "t.wasm",
        "operations": {"f": {"input": {"kind": "int"}, "output": {"kind": "int"}}}});
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m
}

/// A module that describes itself as `info` and runs `body` for every call.
fn module(info: &Value, answer: &str, body: &str, import: &str) -> Vec<u8> {
    let info = info.to_string();
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    wat::parse_str(format!(
        r#"(module {import}
  (memory (export "memory") 4)
  (data (i32.const 1024) "{}")
  (data (i32.const 65536) "{}")
  (func (export "cl_alloc") (param i32) (result i32) (i32.const 131072))
  (func (export "cl_adapter_info") (result i64)
    (i64.or (i64.shl (i64.const 1024) (i64.const 32)) (i64.const {})))
  (func (export "cl_adapter_call") (param i32 i32) (result i64)
    {body}
    (i64.or (i64.shl (i64.const 65536) (i64.const 32)) (i64.const {}))))"#,
        esc(&info),
        esc(answer),
        info.len(),
        answer.len()
    ))
    .unwrap()
}

fn load(m: &Value, wasm: &[u8]) -> Result<Adapter, AdapterError> {
    let g = Grant::new(&sha256(wasm), &[RUNTIME_ADAPTER]);
    Adapter::from_parts(m.to_string().as_bytes(), wasm, &g)
}

#[test]
fn results_are_validated_strictly() {
    let m = manifest(json!({}));
    let ask = |answer: &str| {
        let a = load(&m, &module(&m, answer, "", "")).unwrap();
        a.call("f", &json!(1), &AdapterLimits::default(), None)
    };
    assert_eq!(ask(r#"{"ok": 5}"#), Ok(json!(5)));
    for bad in [
        "",
        "5",
        "{",
        "{}",
        r#"{"ok": 5, "more": 1}"#,
        r#"{"ok": 5, "error": {"code": "X", "message": ""}}"#,
        r#"{"ok": null}"#,
        r#"{"ok": "5"}"#,
        r#"{"ok": 5.5}"#,
        r#"{"ok": 99999999999999999999}"#,
        r#"{"error": "no"}"#,
        r#"{"error": {"code": "not a code", "message": "m"}}"#,
        r#"{"proved": true}"#,
        r#"{"ok": 5, "status": "PROVED"}"#,
    ] {
        let r = ask(bad);
        assert!(matches!(r, Err(AdapterError::Result(_))), "{bad}: {r:?}");
    }
    let e = ask(r#"{"error": {"code": "NOPE", "message": "a\nb"}}"#).unwrap_err();
    assert_eq!(e.to_string(), "NOPE: a b");
    assert_eq!(e.code(), "E_PLUGIN_FAILED");
}

#[test]
fn limits_cancel_and_budget_are_typed() {
    let m = manifest(json!({}));
    let spin = load(&m, &module(&m, "{}", "(loop $l (br $l))", "")).unwrap();
    let mut l = AdapterLimits::default();
    l.call.fuel = u64::MAX;
    l.call.timeout_ms = 50;
    let run = |a: &Adapter, l: &AdapterLimits| a.call("f", &json!(1), l, None);
    assert!(matches!(run(&spin, &l), Err(AdapterError::Limit(_))));
    l.call.fuel = 10_000;
    assert!(matches!(run(&spin, &l), Err(AdapterError::Limit(_))));
    let grow = "(drop (memory.grow (i32.const 10000))) (if (i32.lt_s (memory.size) (i32.const 10000)) (then unreachable))";
    let grow = load(&m, &module(&m, "{}", grow, "")).unwrap();
    let l = AdapterLimits::default();
    assert!(matches!(run(&grow, &l), Err(AdapterError::Limit(_))));
    let trap = load(&m, &module(&m, "{}", "unreachable", "")).unwrap();
    assert!(matches!(run(&trap, &l), Err(AdapterError::Trap(_))));
    let set = Arc::new(AtomicBool::new(true));
    let r = spin.call("f", &json!(1), &l, Some(&set));
    assert_eq!(r, Err(AdapterError::Cancelled));
    let tiny = AdapterLimits {
        max_input_bytes: 8,
        ..l.clone()
    };
    assert!(matches!(run(&trap, &tiny), Err(AdapterError::Limit(_))));
    let tiny = AdapterLimits {
        max_result_bytes: 4,
        ..l.clone()
    };
    let ok = load(&m, &module(&m, r#"{"ok":5}"#, "", "")).unwrap();
    assert!(matches!(run(&ok, &tiny), Err(AdapterError::Result(_))));
    assert_eq!(host::live_instances(), 0);
    // All calls of one evaluation share a wall-clock budget.
    let mut l = AdapterLimits {
        total_ms: 60,
        ..AdapterLimits::default()
    };
    l.call.fuel = u64::MAX;
    let digest = spin.digest.clone();
    let budget = AdapterSet::new(vec![Arc::new(spin)], l, None);
    let call = PluginCall {
        plugin: "t",
        operation: "f",
        digest: &digest,
    };
    let t0 = std::time::Instant::now();
    for _ in 0..50 {
        let e = budget.call(call, &json!(1)).unwrap_err();
        assert_eq!(e.code, "E_PLUGIN_LIMIT");
    }
    assert!(t0.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn unusable_plugins_are_refused_at_load() {
    let m = manifest(json!({}));
    let ok = r#"{"ok": 1}"#;
    let good = module(&m, ok, "", "");
    assert!(load(&m, &good).is_ok());
    for (what, bad) in [
        ("kind", json!({"kind": "Plugin"})),
        ("no capability", json!({"capabilities": []})),
        ("no licence", json!({"license": ""})),
        ("no operations", json!({"operations": {}})),
        ("unknown member", json!({"provesObligations": true})),
        ("name", json!({"name": "../t"})),
        (
            "opaque type",
            json!({"operations": {"f": {"input": {"kind": "opaque", "reason": "x"}, "output": {"kind": "int"}}}}),
        ),
        (
            "broken type",
            json!({"operations": {"f": {"input": {"kind": "int"}, "output": {"kind": "int", "min": 2, "max": 1}}}}),
        ),
    ] {
        let m = manifest(bad);
        let e = load(&m, &module(&m, ok, "", "")).unwrap_err();
        assert!(matches!(e, AdapterError::Invalid(_)), "{what}: {e:?}");
    }
    for c in ["network", "filesystem", "clock", "proof-rules"] {
        let m = manifest(json!({"capabilities": ["runtime-adapter", c]}));
        let wasm = module(&m, ok, "", "");
        let g = Grant::new(&sha256(&wasm), &["runtime-adapter", c]);
        let e = Adapter::from_parts(m.to_string().as_bytes(), &wasm, &g).unwrap_err();
        assert!(matches!(e, AdapterError::CapabilityDenied(_)), "{c}: {e:?}");
    }
    let import = r#"(import "env" "now" (func (result i64)))"#;
    let e = load(&m, &module(&m, ok, "", import)).unwrap_err();
    assert!(e.to_string().contains("imports host functions"), "{e}");
    // The module must be the plugin its manifest describes.
    let other = manifest(json!({"abiVersion": 2}));
    let e = load(&m, &module(&other, ok, "", "")).unwrap_err();
    assert!(matches!(e, AdapterError::VersionMismatch(_)), "{e:?}");
    assert_eq!(e.code(), "E_PLUGIN_MISMATCH");
    let e = load(&other, &good).unwrap_err();
    assert!(matches!(e, AdapterError::VersionMismatch(_)), "{e:?}");
}

#[test]
fn the_suite_fails_bad_plugins() {
    let dir = std::env::temp_dir().join(format!("cl-adapter-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let m = manifest(json!({"conformance": "cases.json"}));
    let write = |wasm: &[u8], m: &Value, cases: Value| {
        std::fs::write(dir.join("t.wasm"), wasm).unwrap();
        std::fs::write(dir.join("plugin.json"), m.to_string()).unwrap();
        std::fs::write(dir.join("cases.json"), json!({"cases": cases}).to_string()).unwrap();
        plugin_suite::run(&dir, None).unwrap()
    };
    let normal = json!({"name": "n", "operation": "f", "input": 1, "expect": 1});
    let refused = json!({"name": "r", "operation": "f", "input": 2, "expectError": "NOPE"});
    let both = json!([normal, refused]);
    // Accepts everything, so also what it should refuse.
    let r = write(&module(&m, r#"{"ok": 1}"#, "", ""), &m, both.clone());
    assert_eq!(failed(&r), ["refused_input", "malformed_request"]);
    // Crashes instead of answering.
    let r = write(&module(&m, "{}", "unreachable", ""), &m, both.clone());
    assert!(!r.passed);
    for id in ["normal", "refused_input", "malformed_request", "timeout"] {
        assert!(failed(&r).contains(&id), "{id}: {r:#?}");
    }
    // Wants more than the sandbox has.
    let import = r#"(import "env" "now" (func (result i64)))"#;
    let r = write(&module(&m, "{}", "", import), &m, both);
    assert_eq!(failed(&r), ["load"]);
    // Cases must cover every operation and at least one refusal.
    let wasm = module(&m, r#"{"ok": 1}"#, "", "");
    for cases in [json!([]), json!([normal]), json!([refused])] {
        assert!(failed(&write(&wasm, &m, cases)).contains(&"cases"));
    }
    let none = manifest(json!({}));
    assert!(failed(&write(&wasm, &none, json!([]))).contains(&"cases"));
    std::fs::remove_dir_all(&dir).ok();
}
