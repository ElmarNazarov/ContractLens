//! Runtime-adapter plugins in a project (CL-FR-35, CL-T-31): an operation must be declared, pinned
//! and granted; its obligations are UNKNOWN with separate empirical results; `verified` gates
//! stay closed; `plugin inspect` and `plugin test` serve plugin authors.
use contractlens_core::digest::sha256;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(dir: &Path, args: &[&str]) -> (i32, Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_contractlens"))
        .arg("--json")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run contractlens");
    let v = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    });
    (o.status.code().unwrap_or(-1), v)
}

struct P {
    dir: PathBuf,
    digest: String,
}

impl P {
    /// A project with the GTIN plugin, or None when it is not built.
    fn new(tag: &str) -> Option<P> {
        let target = std::env::var("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target"))
            });
        let wasm = target.join("wasm32-unknown-unknown/wasm/contractlens_plugin_gtin.wasm");
        if !wasm.exists() {
            assert!(
                std::env::var("CONTRACTLENS_REQUIRE_PLUGIN").is_err(),
                "{} is not built",
                wasm.display()
            );
            eprintln!("skipping: build plugins/gtin for wasm32 first");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("cl-gtin-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let plugin = dir.join("plugins/gtin");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::copy(&wasm, plugin.join("contractlens_plugin_gtin.wasm")).unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/gtin");
        for f in ["plugin.json", "conformance.json"] {
            std::fs::copy(src.join(f), plugin.join(f)).unwrap();
        }
        let item = |f: &str, rest: &str| {
            format!(
                r#"{{"title":"Item","type":"object","additionalProperties":false,"required":["{f}","sku"],"properties":{{"{f}":{rest},"sku":{{"type":"string","maxLength":20}}}}}}"#
            )
        };
        let code = item("code", r#"{"type":"string","maxLength":14}"#);
        let valid = item("valid", r#"{"type":"boolean"}"#);
        std::fs::write(dir.join("shop.json"), code).unwrap();
        std::fs::write(dir.join("feed.json"), valid).unwrap();
        let digest = sha256(&std::fs::read(&wasm).unwrap());
        let p = P { dir, digest };
        p.project(&p.digest, ", capabilities: [runtime-adapter]");
        p.mapping("is_valid", &p.digest, "{kind: bool}");
        Some(p)
    }

    fn project(&self, digest: &str, grant: &str) {
        std::fs::write(
            self.dir.join("contractlens.yaml"),
            format!(
                "apiVersion: contractlens.io/v1\nkind: Project\nname: p\nschemas:\n  shop: {{file: shop.json, format: jsonschema}}\n  feed: {{file: feed.json, format: jsonschema}}\nplugins:\n  gtin: {{dir: plugins/gtin, digest: '{digest}'{grant}}}\n"
            ),
        )
        .unwrap();
    }

    fn mapping(&self, operation: &str, digest: &str, returns: &str) {
        std::fs::write(
            self.dir.join("m.yaml"),
            format!(
                "apiVersion: contractlens.io/v1\nname: feed\nsource: shop#Item\ntarget: feed#Item\nmode: preserve_selected\npreserve: [sku]\nmapping:\n  valid: {{op: plugin, plugin: gtin, operation: {operation}, digest: '{digest}', value: {{op: field, path: code}}, returns: {returns}}}\n  sku: {{op: field, path: sku}}\n"
            ),
        )
        .unwrap();
    }
}

impl Drop for P {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

#[test]
fn a_plugin_operation_is_unknown_and_blocks_verified_gates() {
    let Some(p) = P::new("gate") else { return };
    let (code, v) = run(&p.dir, &["check", "m.yaml"]);
    assert_eq!(code, 0, "{v}");
    let (code, v) = run(&p.dir, &["verify", "m.yaml", "--samples", "200"]);
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["report"]["verdict"], "inconclusive");
    for o in v["report"]["results"].as_array().unwrap() {
        if o["id"] == "domain_sat" {
            continue;
        }
        assert_eq!(o["status"], "UNKNOWN", "{o}");
        assert!(
            o["reason"]
                .as_str()
                .unwrap()
                .contains("'gtin.is_valid' is implemented by a plugin"),
            "{o}"
        );
        assert_eq!(o["empirical"]["status"], "TESTED_PASS", "{o}");
    }
    let id = v["resultId"].as_str().unwrap().to_string();
    let (code, v) = run(&p.dir, &["gate", &id, "--strict"]);
    assert_eq!((code, v["passed"].as_bool()), (4, Some(false)), "{v}");
    let (code, v) = run(&p.dir, &["compile", "m.yaml"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (2, Some("APPROVAL_REQUIRED")),
        "{v}"
    );
    // An artifact cannot contain the plugin, with or without a proof.
    let (code, v) = run(&p.dir, &["compile", "m.yaml", "--allow-unverified"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (4, Some("UNSUPPORTED")),
        "{v}"
    );
    assert!(!p.dir.join("out").exists());
    // Fixtures run on the interpreter with the plugin.
    std::fs::write(
        p.dir.join("fx.yaml"),
        "fixtures:\n  - {name: good, input: {code: '4006381333931', sku: a}, expect: {valid: true, sku: a}}\n  - {name: bad, input: {code: '1', sku: a}, expect: {valid: false, sku: a}}\n",
    )
    .unwrap();
    let args = ["test", "m.yaml", "--fixtures", "fx.yaml"];
    let (code, v) = run(&p.dir, &args);
    assert_eq!(code, 4, "no WASM differential: {v}");
    assert_eq!(v["fixturesPassed"], 2, "{v}");
    let (code, _) = run(&p.dir, &[&args[..], &["--interpreter-only"]].concat());
    assert_eq!(code, 0);
}

#[test]
fn undeclared_ungranted_and_changed_plugins_are_denied() {
    let Some(p) = P::new("deny") else { return };
    let denied = |why: &str| {
        for cmd in ["check", "verify"] {
            let (code, v) = run(&p.dir, &[cmd, "m.yaml"]);
            assert_eq!(code, 2, "{v}");
            assert!(v.to_string().contains(why), "{why}: {v}");
        }
        assert!(!p.dir.join(".contractlens").exists(), "nothing is stored");
    };
    p.project(&p.digest, "");
    denied("was not granted");
    p.project(&"0".repeat(64), ", capabilities: [runtime-adapter]");
    denied("does not match the pinned digest");
    p.project("", ", capabilities: [runtime-adapter]");
    denied("not pinned");
    p.project(
        &p.digest,
        ", capabilities: [runtime-adapter], version: 9.9.9",
    );
    denied("version 9.9.9 is pinned");
    p.project(&p.digest, ", capabilities: [runtime-adapter]");
    p.mapping("is_valid", &sha256(b"other"), "{kind: bool}");
    denied("PLUGIN_DIGEST_MISMATCH");
    p.mapping("erase", &p.digest, "{kind: bool}");
    denied("declares no operation 'erase'");
    p.mapping("normalize", &p.digest, "{kind: bool}");
    denied("PLUGIN_CONTRACT_MISMATCH");
    p.mapping("is_valid", &p.digest, "{kind: bool}");
    let text = std::fs::read_to_string(p.dir.join("contractlens.yaml")).unwrap();
    let without = text.split("plugins:").next().unwrap();
    std::fs::write(p.dir.join("contractlens.yaml"), without).unwrap();
    denied("not declared in the project file");
}

#[test]
fn authors_can_inspect_and_test_a_plugin() {
    let Some(p) = P::new("author") else { return };
    let (code, v) = run(&p.dir, &["plugin", "inspect", "plugins/gtin"]);
    assert_eq!((code, v["digest"].as_str()), (0, Some(p.digest.as_str())));
    let (code, v) = run(&p.dir, &["plugin", "test", "plugins/gtin"]);
    assert_eq!((code, v["passed"].as_bool()), (0, Some(true)), "{v}");
    let wrong = sha256(b"other");
    let (code, _) = run(
        &p.dir,
        &["plugin", "test", "plugins/gtin", "--digest", &wrong],
    );
    assert_eq!(code, 3);
    let (code, _) = run(&p.dir, &["plugin", "test", "plugins/none"]);
    assert_eq!(code, 2);
}
