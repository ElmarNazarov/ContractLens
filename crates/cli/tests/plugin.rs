//! Plugin host: pinned Avro reference plugin imports, an unpinned or tampered one is refused,
//! and an unsupported construct stays opaque so its obligations cannot be PROVED.
use contractlens_engine::project::Project;
use std::path::PathBuf;

fn plugin_wasm() -> Option<PathBuf> {
    let target = std::env::var("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")));
    let p = std::env::var("CONTRACTLENS_AVRO_PLUGIN")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            target.join("wasm32-unknown-unknown/wasm/contractlens_plugin_avro.wasm")
        });
    p.exists().then_some(p)
}

#[test]
fn avro_plugin_is_sandboxed_and_pinned() {
    let Some(wasm) = plugin_wasm() else {
        assert!(
            std::env::var("CONTRACTLENS_REQUIRE_PLUGIN").is_err(),
            "plugins/avro is not built"
        );
        eprintln!("skipping: build plugins/avro for wasm32 first");
        return;
    };
    let dir = std::env::temp_dir().join(format!("cl-plugin-{}", std::process::id()));
    let pdir = dir.join("plugins/avro");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::copy(&wasm, pdir.join("contractlens_plugin_avro.wasm")).unwrap();
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/avro/plugin.json"
        ),
        pdir.join("plugin.json"),
    )
    .unwrap();
    let digest = contractlens_core::digest::sha256(&std::fs::read(&wasm).unwrap());
    std::fs::write(
        dir.join("order.avsc"),
        r#"{"type":"record","name":"Order","fields":[{"name":"id","type":{"type":"string","logicalType":"uuid"}},
        {"name":"status","type":{"type":"enum","name":"St","symbols":["NEW","PAID"]}},
        {"name":"amount","type":{"type":"bytes","logicalType":"decimal","precision":12,"scale":2}},
        {"name":"note","type":["null","string"]},{"name":"tags","type":{"type":"map","values":"string"}}]}"#,
    )
    .unwrap();
    let write = |pin: &str| {
        std::fs::write(
            dir.join("contractlens.yaml"),
            format!("apiVersion: contractlens.io/v1\nkind: Project\nname: p\nplugins:\n  avro: {{dir: plugins/avro, digest: '{pin}'}}\n"),
        )
        .unwrap();
        Project::open(&dir.join("contractlens.yaml")).unwrap()
    };
    let p = write(&digest);
    let s = p
        .import_file(&dir.join("order.avsc"), Some("plugin:avro"), false)
        .unwrap();
    assert_eq!(s.format, "plugin:avro");
    assert!(s.format_version.contains(&digest));
    let v = serde_json::to_value(&s.entities["Order"]).unwrap();
    let kinds: Vec<_> = v["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["type"]["kind"].as_str().unwrap().to_string())
        .collect();
    // An Avro decimal is a two's-complement byte string: opaque (CL-FR-06).
    assert_eq!(kinds, ["identifier", "enum", "opaque", "string", "opaque"]);
    assert!(
        s.diagnostics
            .iter()
            .any(|d| d.code == "UNSUPPORTED_CONSTRUCT" && d.path == "/Order/tags")
    );
    // Wrong pin and an undeclared plugin are refused.
    let p = write(&"0".repeat(64));
    let e = p
        .import_file(&dir.join("order.avsc"), Some("plugin:avro"), false)
        .unwrap_err();
    assert_eq!(e.code, "POLICY_DENIED");
    assert!(e.message.contains("does not match"));
    let e = p
        .import_file(&dir.join("order.avsc"), Some("plugin:other"), false)
        .unwrap_err();
    assert_eq!(e.code, "POLICY_DENIED");
    // Plugin errors are reported, not trusted.
    let p = write(&digest);
    std::fs::write(
        dir.join("bad.avsc"),
        r#"{"type":"enum","name":"X","symbols":["a"]}"#,
    )
    .unwrap();
    let e = p
        .import_file(&dir.join("bad.avsc"), Some("plugin:avro"), false)
        .unwrap_err();
    assert!(e.diagnostics.iter().any(|d| d.code == "PLUGIN_FAILED"));
    std::fs::remove_dir_all(&dir).ok();
}
