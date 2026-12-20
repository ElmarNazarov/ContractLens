//! Contract test of the S3 content-addressed store against an S3-compatible server
//! (CL-FR-38). Skipped unless `CONTRACTLENS_TEST_S3_ENDPOINT`, `CONTRACTLENS_TEST_S3_BUCKET`
//! and `CONTRACTLENS_TEST_S3_CREDENTIALS_FILE` are set; `scripts/test-s3.sh` starts a pinned
//! SeaweedFS (Apache-2.0) on a private Docker network and runs it.
#![cfg(feature = "s3")]
mod common;

use common::*;
use contractlens_server::cas::{Cas, CasConfig, CasError};
use contractlens_server::db::now_ms;
use contractlens_server::retention;
use serde_json::json;

fn s3_config(prefix: &str) -> Option<CasConfig> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let (Some(endpoint), Some(bucket), Some(creds)) = (
        var("CONTRACTLENS_TEST_S3_ENDPOINT"),
        var("CONTRACTLENS_TEST_S3_BUCKET"),
        var("CONTRACTLENS_TEST_S3_CREDENTIALS_FILE"),
    ) else {
        eprintln!("skipped: CONTRACTLENS_TEST_S3_* not set");
        return None;
    };
    Some(CasConfig {
        kind: "s3".into(),
        dir: None,
        bucket: Some(bucket),
        allow_http: endpoint.starts_with("http://"),
        endpoint: Some(endpoint),
        region: "us-east-1".into(),
        prefix: prefix.into(),
        credentials_file: Some(creds),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_s3_store_verifies_digests_and_is_idempotent() {
    let prefix = format!("t-{}", uuid::Uuid::new_v4().simple());
    let Some(cfg) = s3_config(&prefix) else {
        return;
    };
    let cas = Cas::open(&cfg, &tmp("s3")).await.unwrap();
    assert_eq!(cas.kind(), "s3");
    let bytes = b"schema text".to_vec();
    let d = contractlens_core::digest::sha256(&bytes);
    assert_eq!(cas.get(&d).await.unwrap_err(), CasError::NotFound);
    cas.put(&d, &bytes).await.unwrap();
    cas.put(&d, &bytes).await.unwrap();
    assert_eq!(cas.get(&d).await.unwrap(), bytes);
    let listed = cas.list().await.unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(
        (listed[0].digest.as_str(), listed[0].size),
        (d.as_str(), bytes.len() as u64)
    );

    // Bytes stored under a digest they do not match are an error on read and are replaced
    // by the next write of the real content (same size: the HEAD check alone would miss it).
    let other = b"schema texT".to_vec();
    cas_raw_put(&cfg, &d, &other).await;
    assert_eq!(cas.get(&d).await.unwrap_err(), CasError::Corrupt);
    cas.put(&d, &bytes).await.unwrap();
    assert_eq!(cas.get(&d).await.unwrap(), bytes);

    // Concurrent writers of one digest.
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
    let bd = contractlens_core::digest::sha256(&big);
    let cas = std::sync::Arc::new(cas);
    let mut tasks = vec![];
    for _ in 0..16 {
        let (c, b, d) = (cas.clone(), big.clone(), bd.clone());
        tasks.push(tokio::spawn(async move { c.put(&d, &b).await }));
    }
    for t in tasks {
        t.await.unwrap().unwrap();
    }
    assert_eq!(cas.get(&bd).await.unwrap(), big);
    cas.delete(&d).await.unwrap();
    cas.delete(&d).await.unwrap();
    cas.delete(&bd).await.unwrap();
    assert!(cas.list().await.unwrap().is_empty());
}

/// Overwrite an object with arbitrary bytes, bypassing `Cas::put` (a direct client).
async fn cas_raw_put(cfg: &CasConfig, digest: &str, bytes: &[u8]) {
    use object_store::ObjectStoreExt;
    let text = std::fs::read_to_string(cfg.credentials_file.as_ref().unwrap()).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&text).unwrap();
    let store = object_store::aws::AmazonS3Builder::new()
        .with_bucket_name(cfg.bucket.as_ref().unwrap())
        .with_region(&cfg.region)
        .with_endpoint(cfg.endpoint.as_ref().unwrap())
        .with_allow_http(cfg.allow_http)
        .with_virtual_hosted_style_request(false)
        .with_access_key_id(creds["accessKeyId"].as_str().unwrap())
        .with_secret_access_key(creds["secretAccessKey"].as_str().unwrap())
        .build()
        .unwrap();
    let path = object_store::path::Path::from(format!("{}/{}", cfg.prefix, &digest[7..]));
    store
        .put(&path, object_store::PutPayload::from(bytes.to_vec()))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_on_s3_keeps_and_collects_objects() {
    let prefix = format!("t-{}", uuid::Uuid::new_v4().simple());
    let Some(cfg) = s3_config(&prefix) else {
        return;
    };
    let t = app_idle("s3app", json!({"cas": serde_json::to_value(&cfg).unwrap()})).await;
    let (pid, _) = setup(&t).await;
    let schemas = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let rid = schemas["items"][0]["latestRevisionId"].as_str().unwrap();
    let text = t
        .ok("GET", &format!("/v1/schema-revisions/{rid}"), None)
        .await["textRef"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(t.st.cas_get(&text).await.unwrap(), ORDER.as_bytes());
    let orphan = t.st.cas_put(b"orphan").await.unwrap();
    let r = retention::reap(&t.st, now_ms() + 2 * 3600 * 1000, false)
        .await
        .unwrap();
    assert_eq!(r.cas_objects, 1, "{r:?}");
    assert_eq!(t.st.cas_get(&orphan).await.unwrap_err().code, "NOT_FOUND");
    assert!(t.st.cas_get(&text).await.is_ok());
}
