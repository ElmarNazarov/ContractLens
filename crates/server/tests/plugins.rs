//! Plugins on the server (CL-FR-35, CL-T-31): installed only through pinned configuration, used
//! under the limits of the built-in importers, recorded in the revision and the audit trail, and
//! never a way to a proof.
mod support;

use axum::http::StatusCode;
use contractlens_core::digest::sha256;
use contractlens_server::state;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use support::*;

const ORDER_AVSC: &str = r#"{"type":"record","name":"Order","fields":[{"name":"id","type":"string"},{"name":"status","type":{"type":"enum","name":"St","symbols":["NEW","PAID"]}}]}"#;

/// A directory holding a reference plugin, and the digest of its module.
fn plugin(name: &str) -> Option<(PathBuf, String)> {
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
    let dir = tmp(&format!("plugin-{name}"));
    std::fs::copy(&wasm, dir.join(&file)).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    std::fs::copy(src.join(name).join("plugin.json"), dir.join("plugin.json")).unwrap();
    Some((dir, sha256(&std::fs::read(&wasm).unwrap())))
}

fn pin(dir: &Path, digest: &str) -> Value {
    json!({"dir": dir.to_string_lossy(), "digest": digest})
}

async fn project(t: &T) -> String {
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "p"})))
        .await;
    p["id"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_installed_plugin_imports_with_provenance_limits_and_audit() {
    let Some((dir, digest)) = plugin("avro") else {
        return;
    };
    let t = app_idle("plugins", json!({"plugins": {"avro": pin(&dir, &digest)}})).await;
    let c = t.ok("GET", "/v1/capabilities", None).await;
    assert_eq!(c["plugins"][0]["digest"], json!(digest), "{c}");
    let pid = project(&t).await;
    let schemas = format!("/v1/projects/{pid}/schemas");
    let body = |text: &str| json!({"name": "orders", "format": "plugin:avro", "text": text});
    let r = t.ok("POST", &schemas, Some(body(ORDER_AVSC))).await;
    let rev = &r["revision"];
    assert_eq!(rev["format"], "plugin:avro");
    assert_eq!(rev["plugin"]["digest"], json!(digest), "{rev}");
    assert_eq!(rev["formatVersion"], json!(format!("0.1.0@{digest}")));
    let a = t
        .ok("GET", &format!("/v1/projects/{pid}/audit"), None)
        .await;
    let created = a["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "schema.create")
        .unwrap();
    assert_eq!(created["details"]["plugin"]["digest"], json!(digest));
    // Built-in importers are not attributed to a plugin.
    let b = json!({"name": "erp", "format": "jsonschema", "text": ORDER});
    let r = t.ok("POST", &schemas, Some(b)).await;
    assert_eq!(r["revision"]["plugin"], Value::Null);
    // A document the plugin refuses, and one above the typed node budget.
    let mut bad = body("{");
    bad["name"] = json!("bad");
    let (s, e) = t.as_(None, "POST", &schemas, Some(bad.clone())).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert!(e.to_string().contains("PLUGIN_FAILED"), "{e}");
    let fields: Vec<Value> = (0..1100)
        .map(|i| json!({"name": format!("f{i}"), "type": "string"}))
        .collect();
    bad["text"] = json!(json!({"type": "record", "name": "Big", "fields": fields}).to_string());
    let (s, e) = t.as_(None, "POST", &schemas, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert!(e.to_string().contains("LIMIT_NODES"), "{e}");
    // Other plugins stay refused, and the API takes no path, digest or module.
    let (s, e) = t
        .as_(
            None,
            "POST",
            &schemas,
            Some(json!({"name": "x", "format": "plugin:other", "text": "{}"})),
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("UNSUPPORTED"))
    );
    for k in ["plugin", "pluginDir", "wasm", "digest"] {
        let mut b = body(ORDER_AVSC);
        b["name"] = json!("y");
        b[k] = json!("x");
        let (s, _) = t.as_(None, "POST", &schemas, Some(b)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{k}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_does_not_start_with_a_plugin_that_does_not_match_its_pin() {
    let Some((dir, digest)) = plugin("gtin") else {
        return;
    };
    let start = |p: Value| async move {
        let cfg = json!({"dataDir": tmp("plugstart").to_string_lossy(), "plugins": {"gtin": p}});
        let cfg: state::Config = serde_json::from_value(cfg).map_err(|e| e.to_string())?;
        state::AppState::new(cfg).await.map(|_| ())
    };
    let granted = |digest: &str| {
        let mut p = pin(&dir, digest);
        p["capabilities"] = json!(["runtime-adapter"]);
        p
    };
    start(granted(&digest)).await.unwrap();
    for (p, why) in [
        (granted(""), "not pinned"),
        (granted(&sha256(b"other")), "does not match"),
        (pin(&dir, &digest), "was not granted"),
        (json!({"dir": dir.to_string_lossy()}), "digest"),
        (json!({"dir": "/nowhere", "digest": digest}), "plugin.json"),
    ] {
        let e = start(p).await.unwrap_err();
        assert!(e.contains(why), "{why}: {e}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mapping_with_a_plugin_operation_never_passes_a_verified_gate() {
    let Some((dir, digest)) = plugin("gtin") else {
        return;
    };
    let mapping = |digest: &str| {
        format!(
            "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id]\nmapping:\n  ref: {{op: field, path: id}}\n  state: {{op: if, cond: {{op: plugin, plugin: gtin, operation: is_valid, digest: '{digest}', value: {{op: field, path: id}}, returns: {{kind: bool}}}}, then: {{op: lit, value: open}}, else: {{op: lit, value: done}}}}\n"
        )
    };
    let mut p = pin(&dir, &digest);
    p["capabilities"] = json!(["runtime-adapter"]);
    let t = app("pluggate", json!({"plugins": {"gtin": p}})).await;
    let (_, mid, rev) = setup_as(&t, None, json!({"name": "p"}), &mapping(&digest)).await;
    let v = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rev})),
        )
        .await;
    let vid = v["id"].as_str().unwrap();
    let j = verify_as(&t, None, vid).await;
    assert_eq!(j["state"], "succeeded", "{j}");
    let report = &j["result"]["report"];
    assert_eq!(report["verdict"], "inconclusive", "{report}");
    for o in report["results"].as_array().unwrap() {
        if o["id"] != "domain_sat" {
            assert_eq!(o["status"], "UNKNOWN", "{o}");
            assert_eq!(o["empirical"]["status"], "TESTED_PASS", "{o}");
        }
    }
    let (s, e) = t
        .as_(
            None,
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["wasm"]})),
        )
        .await;
    assert_eq!(
        (s.is_success(), e["code"].as_str()),
        (false, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    // Another build than the installed one does not type-check here.
    let r = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": mapping(&sha256(b"other"))})),
        )
        .await;
    assert_eq!(r["ok"], json!(false), "{r}");
    assert!(r.to_string().contains("PLUGIN_DIGEST_MISMATCH"), "{r}");
}
