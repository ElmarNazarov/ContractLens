//! The WebAssembly sandbox and the plugin loader refuse hostile guests with typed errors
//! (CL-FR-28, CL-FR-35, CL-NFR-13, CL-NFR-18).
use contractlens_compile::host::{Artifact, HostError, LimitKind, Limits, compile, run_export};
use contractlens_compile::plugin::Plugin;
use contractlens_core::diag::Diagnostic;
use contractlens_core::digest::sha256;
use contractlens_core::schema::SchemaIr;
use serde_json::json;
use std::path::PathBuf;

fn limits() -> Limits {
    Limits {
        fuel: 50_000_000,
        memory_bytes: 1 << 20,
        timeout_ms: 10_000,
    }
}

fn guest(body: &str) -> Vec<u8> {
    wat::parse_str(format!("(module {body})")).unwrap()
}

/// A guest whose `export` returns `json`; `cl_alloc` hands out a buffer above it.
fn answering(export: &str, params: &str, json: &str) -> Vec<u8> {
    guest(&format!(
        "(memory (export \"memory\") 2)
         (data (i32.const 16) \"{}\")
         (func (export \"cl_alloc\") (param i32) (result i32) (i32.const 65536))
         (func (export \"{export}\") {params} (result i64)
           (i64.or (i64.shl (i64.const 16) (i64.const 32)) (i64.const {})))",
        json.replace('\\', "\\\\").replace('"', "\\\""),
        json.len()
    ))
}

fn run(wasm: &[u8], l: &Limits, input: Option<&[u8]>) -> Result<Vec<u8>, HostError> {
    run_export(&compile(wasm)?, l, "f", input)
}

#[test]
fn guests_that_break_the_abi_are_refused() {
    const MEM: &str = "(memory (export \"memory\") 1)";
    const F: &str = "(func (export \"f\") (param i32 i32) (result i64) (i64.const 0))";
    let alloc = |ptr: i64| {
        format!("(func (export \"cl_alloc\") (param i32) (result i32) (i32.const {ptr}))")
    };
    let abi = |r: Result<Vec<u8>, HostError>, want: &str| {
        let e = r.expect_err(want);
        assert!(matches!(e, HostError::Abi(_)), "{want}: {e:?}");
        assert_eq!(e.code(), "E_ABI");
        assert!(!e.is_limit());
        assert!(String::from(e.clone()).contains(want), "{e}");
    };
    let l = limits();
    let some = Some(&b"{}"[..]);
    abi(run(b"not wasm", &l, None), "not a valid WebAssembly module");
    abi(
        run(
            &guest("(import \"env\" \"log\" (func)) (import \"env\" \"net\" (func))"),
            &l,
            None,
        ),
        "imports host functions (env.log, env.net)",
    );
    abi(run(&guest(""), &l, None), "exports no memory");
    abi(run(&guest(MEM), &l, None), "export f");
    abi(
        run(&guest(&format!("{MEM}{F}")), &l, some),
        "export cl_alloc",
    );
    abi(
        run(&guest(&format!("{MEM}{}", alloc(0))), &l, some),
        "export f",
    );
    abi(
        run(&guest(&format!("{MEM}{F}{}", alloc(65_535))), &l, some),
        "cannot hold 2 input bytes",
    );
    let returning = |packed: &str| {
        guest(&format!(
            "{MEM}(func (export \"f\") (result i64) (i64.const {packed}))"
        ))
    };
    for packed in [
        "0x0000ffff00000002",
        "0x0000000000200000",
        "0xffffffffffffffff",
    ] {
        abi(
            run(&returning(packed), &l, None),
            "outside the guest memory",
        );
    }
    // The last byte of the memory is still inside it.
    let last = run(&returning("0x0000ffff00000001"), &l, None);
    assert_eq!(last.unwrap(), vec![0]);
}

#[test]
fn exhausted_resources_are_typed_limits() {
    let spin = guest(
        "(memory (export \"memory\") 1)
         (func (export \"f\") (result i64) (loop (br 0)) (i64.const 0))",
    );
    let kind = |r: Result<Vec<u8>, HostError>| {
        let e = r.expect_err("a limit");
        let HostError::Limit { kind, .. } = &e else {
            panic!("expected a limit, got {e:?}");
        };
        assert_eq!(e.code(), "E_LIMIT");
        assert!(e.is_limit());
        let shown = format!("({} limit)", kind.as_str());
        assert!(e.to_string().contains(&shown), "{e}");
        *kind
    };
    let fuel = Limits {
        fuel: 10_000,
        ..limits()
    };
    assert_eq!(kind(run(&spin, &fuel, None)), LimitKind::Fuel);
    let time = Limits {
        fuel: u64::MAX,
        timeout_ms: 30,
        ..limits()
    };
    assert_eq!(kind(run(&spin, &time, None)), LimitKind::Time);
    let big =
        guest("(memory (export \"memory\") 32) (func (export \"f\") (result i64) (i64.const 0))");
    assert_eq!(kind(run(&big, &limits(), None)), LimitKind::Memory);
    let over = vec![b' '; limits().memory_bytes + 1];
    assert_eq!(kind(run(&big, &limits(), Some(&over))), LimitKind::Input);
    // A trap that is not a resource limit keeps its own code.
    let trap =
        guest("(memory (export \"memory\") 1) (func (export \"f\") (result i64) unreachable)");
    let e = run(&trap, &limits(), None).unwrap_err();
    assert_eq!((e.code(), e.is_limit()), ("E_TRAP", false));
    assert!(e.to_string().contains("guest trapped"), "{e}");
    assert_eq!(HostError::Cancelled.code(), "E_CANCELLED");
    assert!(HostError::Cancelled.to_string().contains("cancelled"));
}

/// Table growth past the cap is refused to the guest (`table.grow` returns -1), within it not.
#[test]
fn table_growth_is_capped() {
    // The guest returns zero bytes when the growth succeeded and one byte when it was refused.
    let grow = |n: u32| {
        guest(&format!(
            "(memory (export \"memory\") 1) (table $t 1 funcref)
             (func (export \"f\") (result i64)
               (if (result i64)
                 (i32.eq (table.grow $t (ref.null func) (i32.const {n})) (i32.const -1))
                 (then (i64.const 1)) (else (i64.const 0))))"
        ))
    };
    assert_eq!(run(&grow(10), &limits(), None).unwrap().len(), 0);
    assert_eq!(run(&grow(200_000), &limits(), None).unwrap().len(), 1);
}

#[test]
fn modules_keep_their_identity_across_cache_eviction() {
    let m = |i: u32| {
        guest(&format!(
            "(memory (export \"memory\") 1) (data (i32.const 0) \"{i:04}\")
             (func (export \"f\") (result i64) (i64.const 4))"
        ))
    };
    for i in (0..12).chain(0..12) {
        let out = run(&m(i), &limits(), None).unwrap();
        assert_eq!(out, format!("{i:04}").into_bytes());
    }
}

#[test]
fn artifacts_must_report_this_abi_version() {
    for (info, want) in [
        (r#"{"abiVersion":1}"#, None),
        (r#"{"error":{"code":"E_RUNTIME"}}"#, None),
        (
            r#"{"abiVersion":2}"#,
            Some("artifact ABI version 2 is not supported"),
        ),
        (
            r#"{"irDigest":"x"}"#,
            Some("artifact ABI version none is not supported"),
        ),
        ("nonsense", Some("cl_info result is not JSON")),
    ] {
        let r = Artifact::load(&answering("cl_info", "", info), &limits());
        match (r, want) {
            (Ok(a), None) => {
                assert_eq!(a.limits().fuel, limits().fuel);
                let e = a.run_case("sideways", &json!({})).unwrap_err();
                assert!(e.to_string().contains("unknown artifact function sideways"));
                let e = a.lens_call("cl_forward", &json!({})).unwrap_err();
                assert!(e.to_string().contains("not a lens export"));
            }
            (Err(e), Some(w)) => assert!(e.to_string().contains(w), "{info}: {e}"),
            (r, _) => panic!("{info}: {:?}", r.err()),
        }
    }
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn plugin_dir(tag: &str, manifest: &str, wasm: &[u8]) -> Dir {
    let d = std::env::temp_dir().join(format!("cl-plugin-cov-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("plugin.json"), manifest).unwrap();
    std::fs::write(d.join("p.wasm"), wasm).unwrap();
    Dir(d)
}

fn manifest(key: &str, value: serde_json::Value) -> String {
    let mut m = json!({"apiVersion": "contractlens.io/v1", "kind": "Plugin", "name": "p",
        "version": "1.0.0", "capabilities": ["schema-import"], "wasm": "p.wasm"});
    m[key] = value;
    m.to_string()
}

#[test]
fn plugin_manifests_are_checked_before_the_module_is_used() {
    let pin = sha256(b"w");
    let cases: Vec<(&str, String, &str)> = vec![
        ("json", "{".into(), "plugin.json"),
        (
            "api",
            manifest("apiVersion", json!("v2")),
            "not a contractlens.io/v1 Plugin",
        ),
        (
            "kind",
            manifest("kind", json!("Policy")),
            "not a contractlens.io/v1 Plugin",
        ),
        (
            "cap",
            manifest("capabilities", json!(["prove"])),
            "no schema-import capability",
        ),
        ("up", manifest("wasm", json!("..")), "next to plugin.json"),
        (
            "sub",
            manifest("wasm", json!("x/p.wasm")),
            "next to plugin.json",
        ),
        (
            "back",
            manifest("wasm", json!("x\\p.wasm")),
            "next to plugin.json",
        ),
        ("gone", manifest("wasm", json!("q.wasm")), "q.wasm"),
    ];
    for (tag, m, want) in cases {
        let d = plugin_dir(tag, &m, b"w");
        let e = Plugin::load(&d.0, &pin).err().expect(tag);
        assert!(e.contains(want), "{tag}: {e}");
    }
    let none = std::env::temp_dir().join("cl-plugin-cov-no-such-dir");
    let e = Plugin::load(&none, &pin).err().unwrap();
    assert!(e.contains("plugin.json"), "{e}");
}

/// What the host makes of a plugin that answers `envelope`.
fn import(tag: &str, envelope: &str) -> Result<SchemaIr, Vec<Diagnostic>> {
    let wasm = answering("cl_import", "(param i32 i32)", envelope);
    let d = plugin_dir(tag, &manifest("formats", json!(["x"])), &wasm);
    Plugin::load(&d.0, &sha256(&wasm))
        .unwrap()
        .import("orders", "text", &limits())
}

#[test]
fn plugin_answers_are_validated_by_the_host() {
    for (tag, env, code, want) in [
        (
            "e1",
            r#"{"error":{"message":"line 3: bad"}}"#,
            "PLUGIN_FAILED",
            "line 3: bad",
        ),
        ("e2", r#"{"error":{}}"#, "PLUGIN_FAILED", "import failed"),
        ("e3", r#"{}"#, "PLUGIN_FAILED", "no result envelope"),
        ("e4", "oops", "PLUGIN_FAILED", "result is not JSON"),
        (
            "e5",
            r#"{"ok":{"entities":{"A":{"kind":"int","proved":true}}}}"#,
            "PLUGIN_FAILED",
            "non-canonical type",
        ),
        (
            "e6",
            r#"{"ok":{"entities":{"A":{"kind":"bool"}},"root":"B"}}"#,
            "PLUGIN_FAILED",
            "root entity 'B' was not returned",
        ),
        (
            "e7",
            r#"{"ok":{"entities":{"A":{"kind":"ref","name":"B"}}}}"#,
            "PLUGIN_BAD_REF",
            "unknown entity 'B'",
        ),
        (
            "e8",
            r#"{"ok":{"entities":{"A":{"kind":"record","fields":[{"name":"","type":{"kind":"bool"}}]}}}}"#,
            "PLUGIN_BAD_TYPE",
            "empty or duplicated",
        ),
    ] {
        let d = import(tag, env).expect_err(tag);
        assert_eq!(d[0].code, code, "{tag}: {}", d[0].message);
        assert!(d[0].message.contains(want), "{tag}: {}", d[0].message);
    }
    let s = import(
        "ok",
        r#"{"ok":{"entities":{"A":{"kind":"record","fields":[{"name":"x","type":{"kind":"opaque","reason":"map"}},{"name":"b","type":{"kind":"ref","name":"B"}},{"name":"i","type":{"kind":"int"}}]},"B":{"kind":"date"}},"root":"A"}}"#,
    )
    .unwrap();
    assert_eq!((s.root.as_deref(), s.entities.len()), (Some("A"), 2));
    assert_eq!(
        (s.format.as_str(), s.source_digest),
        ("plugin:p", sha256(b"text"))
    );
    for code in ["UNSUPPORTED_CONSTRUCT", "PLUGIN_IMPORT"] {
        assert!(s.diagnostics.iter().any(|d| d.code == code), "{code}");
    }
}
