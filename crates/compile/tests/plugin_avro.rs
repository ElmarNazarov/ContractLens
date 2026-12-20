//! The reference Avro plugin through the host: namespaced records stay addressable by approved
//! annotation sets (`Entity.path`), which split on '.' (skipped until the plugin is built).
use contractlens_compile::host::Limits;
use contractlens_compile::plugin::Plugin;
use contractlens_core::schema::{AnnotationSet, Annotations, Ty};
use std::path::PathBuf;

fn plugin_dir() -> Option<PathBuf> {
    let target = std::env::var("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")));
    let wasm = std::env::var("CONTRACTLENS_AVRO_PLUGIN")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            target.join("wasm32-unknown-unknown/wasm/contractlens_plugin_avro.wasm")
        });
    if !wasm.exists() {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("cl-avro-ann-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&wasm, dir.join("contractlens_plugin_avro.wasm")).unwrap();
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/avro/plugin.json"
        ),
        dir.join("plugin.json"),
    )
    .unwrap();
    Some(dir)
}

#[test]
fn annotations_apply_to_namespaced_avro_entities() {
    let Some(dir) = plugin_dir() else {
        assert!(
            std::env::var("CONTRACTLENS_REQUIRE_PLUGIN").is_err(),
            "plugins/avro is not built"
        );
        eprintln!("skipping: build plugins/avro for wasm32 first");
        return;
    };
    let wasm = std::fs::read(dir.join("contractlens_plugin_avro.wasm")).unwrap();
    let p = Plugin::load(&dir, &contractlens_core::digest::sha256(&wasm)).unwrap();
    let text = r#"{"type":"record","name":"Order","namespace":"com.x","fields":[
        {"name":"len","type":"long"},
        {"name":"ship","type":{"type":"record","name":"Address","namespace":"a","fields":[{"name":"zip","type":"string"}]}},
        {"name":"bill","type":{"type":"record","name":"Address","namespace":"b","fields":[{"name":"zip","type":"string"}]}}]}"#;
    let mut s = p.import("orders", text, &Limits::default()).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(s.root.as_deref(), Some("Order"));
    let names: Vec<_> = s.entities.keys().cloned().collect();
    assert_eq!(names, ["Order", "a_Address", "b_Address"]);
    let cm = Annotations {
        unit: Some("cm".into()),
        ..Default::default()
    };
    let pii = Annotations {
        pii: true,
        ..Default::default()
    };
    let set = AnnotationSet {
        schema: s.name.clone(),
        schema_digest: s.source_digest.clone(),
        revision: 1,
        reviewer: Some("r".into()),
        approved: true,
        fields: [
            ("Order.len".to_string(), cm.clone()),
            ("a_Address.zip".to_string(), pii.clone()),
        ]
        .into_iter()
        .collect(),
    };
    let d = set.apply(&mut s);
    assert!(d.is_empty(), "{d:?}");
    let field = |e: &str, f: &str| match &s.entities[e] {
        Ty::Record { fields, .. } => fields.iter().find(|x| x.name == f).unwrap().clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(field("Order", "len").annotations, cm);
    assert_eq!(field("a_Address", "zip").annotations, pii);
    assert!(field("b_Address", "zip").annotations.is_empty());
}
