//! Reviewed semantics and provenance over REST: annotation sets (CL-FR-08, CL-FR-31),
//! approved external references and revision metadata (CL-FR-02), staleness of artifacts
//! and bundles after drift (CL-NFR-17, CL-FR-26) and the audit trail (CL-FR-37).
mod support;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::*;

const ORDER_NO_STATUS: &str = r#"{"title":"Order","type":"object","required":["id"],"properties":{"id":{"type":"string","maxLength":20}}}"#;
const ANNOTATIONS: &str = r#"{"Order.id": {"identity": true, "meaning": "order number"}}"#;

fn annotations() -> Value {
    serde_json::from_str(ANNOTATIONS).unwrap()
}

async fn new_revision(t: &T, mid: &str, text: &str) -> Value {
    t.ok(
        "POST",
        &format!("/v1/mappings/{mid}/revisions"),
        Some(json!({"text": text})),
    )
    .await
}

fn obligations(results: &Value) -> Vec<(String, String)> {
    results
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            (
                o["id"].as_str().unwrap().to_string(),
                o["status"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn annotation_sets_apply_only_when_approved_and_match_the_cli() {
    let t = app("annparity", json!({})).await;
    let (pid, mid, _) = setup_as(&t, None, json!({"name": "ann"}), LOSSY).await;
    let erp = schema_revision(&t, None, &pid, "erp").await;
    let srev = t
        .ok("GET", &format!("/v1/schema-revisions/{erp}"), None)
        .await;
    let digest = srev["sourceDigest"].as_str().unwrap().to_string();
    let plain = new_revision(&t, &mid, LOSSY).await;

    // Submitted sets are validated against the revision and never approved on submission.
    let sets = format!("/v1/schema-revisions/{erp}/annotation-sets");
    for bad in [
        json!({"fields": {"Order.nope": {"identity": true}}}),
        json!({"fields": annotations(), "approved": true}),
        json!({"fields": annotations(), "schemaDigest": "sha256:00"}),
        json!({"fields": {"Order.id": {"identity": true, "guessed": true}}}),
        json!({"fields": {}}),
    ] {
        let (s, e) = t.as_(None, "POST", &sets, Some(bad.clone())).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {e}");
    }
    let set = t
        .ok(
            "POST",
            &sets,
            Some(json!({"fields": annotations(), "schemaDigest": digest})),
        )
        .await;
    assert_eq!(
        (set["state"].as_str(), set["sourceDigest"].as_str()),
        (Some("pending"), Some(digest.as_str()))
    );
    let sid = set["id"].as_str().unwrap().to_string();
    // A pending set is not applied.
    let pending = new_revision(&t, &mid, LOSSY).await;
    assert_eq!(pending["irDigest"], plain["irDigest"], "{pending}");
    assert_eq!(pending["annotationSets"]["source"], json!([]));
    let ok = t
        .ok("POST", &format!("/v1/annotation-sets/{sid}/approve"), None)
        .await;
    assert_eq!(ok["state"], "approved");
    let annotated = new_revision(&t, &mid, LOSSY).await;
    assert_ne!(
        annotated["irDigest"], plain["irDigest"],
        "the approved set must change the IR"
    );
    assert_eq!(annotated["annotationSets"]["source"], json!([sid]));
    let listed = t.ok("GET", &sets, None).await;
    assert_eq!(listed["items"][0]["id"], json!(sid));

    // REST pipeline: approve, verify.
    let v = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": annotated["id"]})),
        )
        .await;
    let vid = v["id"].as_str().unwrap().to_string();
    let job = verify_as(&t, None, &vid).await;
    assert_eq!(job["state"], "succeeded", "{job}");

    // CLI pipeline over the same files with the same set as an approved annotation file.
    let dir = tmp("annparity-cli");
    std::fs::write(dir.join("erp.json"), ORDER).unwrap();
    std::fs::write(dir.join("acc.json"), INVOICE).unwrap();
    std::fs::write(dir.join("map.yaml"), LOSSY).unwrap();
    std::fs::write(
        dir.join("erp.annotations.json"),
        json!({"schema": "erp", "schemaDigest": digest, "revision": 1, "reviewer": "local", "approved": true, "fields": annotations()})
            .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("contractlens.yaml"),
        json!({"apiVersion": "contractlens.io/v1", "kind": "Project", "name": "ann",
               "schemas": {"erp": {"file": "erp.json", "format": "jsonschema"},
                           "acc": {"file": "acc.json", "format": "jsonschema"}},
               "annotations": ["erp.annotations.json"]})
        .to_string(),
    )
    .unwrap();
    let project = contractlens_engine::project::Project::discover(&dir).unwrap();
    let checked = contractlens_engine::check(&project, &dir.join("map.yaml")).unwrap();
    let ir = checked.ir().unwrap().clone();
    assert_eq!(
        json!(ir.digest()),
        annotated["irDigest"],
        "irDigest differs between CLI and REST"
    );
    let solver = contractlens_engine::solver();
    let report = contractlens_engine::verify_irs(
        solver.as_ref(),
        &[ir],
        &contractlens_engine::VerifyOptions {
            profile: contractlens_verify::Profile::default(),
            samples: 50,
            keep_smt: false,
        },
    );
    let cli = serde_json::to_value(&report).unwrap();
    let rest = &job["result"]["report"];
    assert_eq!(cli["verdict"], job["result"]["verdict"]);
    assert_eq!(cli["irDigests"], rest["irDigests"]);
    assert_eq!(obligations(&cli["results"]), obligations(&rest["results"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn annotation_review_marks_dependent_proofs_stale() {
    let t = app("annstale", json!({})).await;
    let (pid, mid, rid) = setup_as(&t, None, json!({"name": "s"}), ID_ONLY).await;
    let v = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
        )
        .await;
    let vid = v["id"].as_str().unwrap().to_string();
    let job = verify_as(&t, None, &vid).await;
    assert_eq!(job["result"]["verdict"], "verified", "{job}");
    let c = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"]})),
        )
        .await;
    let cid = c["id"].as_str().unwrap().to_string();
    t.wait(&cid).await;
    let arts = t
        .ok(
            "GET",
            &format!("/v1/compilation-jobs/{cid}/artifacts"),
            None,
        )
        .await;
    assert_eq!(
        (arts["stale"].as_bool(), arts["unverified"].as_bool()),
        (Some(false), Some(false)),
        "{arts}"
    );

    let erp = schema_revision(&t, None, &pid, "erp").await;
    let set = t
        .ok(
            "POST",
            &format!("/v1/schema-revisions/{erp}/annotation-sets"),
            Some(json!({"fields": annotations()})),
        )
        .await;
    let sid = set["id"].as_str().unwrap().to_string();
    let ok = t
        .ok("POST", &format!("/v1/annotation-sets/{sid}/approve"), None)
        .await;
    assert_eq!(
        ok["staleMappingVersions"][0]["mappingVersionId"],
        json!(vid),
        "{ok}"
    );
    let j = t
        .ok(
            "GET",
            &format!("/v1/verification-jobs/{}", job["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert!(j["staleAt"].is_number(), "{j}");
    assert_eq!(j["staleAnnotationSetId"], json!(sid));
    let arts = t
        .ok(
            "GET",
            &format!("/v1/compilation-jobs/{cid}/artifacts"),
            None,
        )
        .await;
    assert_eq!(arts["stale"], true, "{arts}");
    assert!(
        arts["staleReason"].as_str().unwrap().contains(&sid),
        "{arts}"
    );
    // The stale proof no longer opens the gate.
    let (s, e) = t
        .as_(
            None,
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"]})),
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    // Revoked sets stay revoked; approving again is refused.
    let r = t
        .ok("POST", &format!("/v1/annotation-sets/{sid}/revoke"), None)
        .await;
    assert_eq!(r["state"], "revoked");
    let (s, _) = t
        .as_(
            None,
            "POST",
            &format!("/v1/annotation-sets/{sid}/approve"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let audit = audit_export(&t, None, &pid).await;
    for a in [
        "annotation.submit",
        "annotation.approve",
        "annotation.revoke",
    ] {
        assert!(audit.iter().any(|x| x["action"] == a), "{a}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn annotation_sets_are_not_approved_by_their_author() {
    let t = team("annsod", &["alice", "bob"], json!({})).await;
    let (pid, _, _) = setup_as(&t, Some("alice"), json!({"name": "a"}), LOSSY).await;
    add_member(&t, "alice", &pid, "bob", Some("Admin")).await;
    let erp = schema_revision(&t, Some("alice"), &pid, "erp").await;
    let set = t
        .ok_as(
            Some("bob"),
            "POST",
            &format!("/v1/schema-revisions/{erp}/annotation-sets"),
            Some(json!({"fields": annotations()})),
        )
        .await;
    let ap = format!(
        "/v1/annotation-sets/{}/approve",
        set["id"].as_str().unwrap()
    );
    let (s, _) = t.as_(Some("bob"), "POST", &ap, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let ok = t.ok_as(Some("alice"), "POST", &ap, None).await;
    assert_eq!(
        (ok["state"].as_str(), ok["approvedBy"].as_str()),
        (Some("approved"), Some("alice"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_formats_without_a_pinned_plugin_are_unsupported() {
    let t = app_idle("plugfmt", json!({})).await;
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "p"})))
        .await;
    let (s, e) = t
        .as_(
            None,
            "POST",
            &format!("/v1/projects/{}/schemas", p["id"].as_str().unwrap()),
            Some(json!({"name": "avro", "format": "plugin:avro", "text": "{}"})),
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("UNSUPPORTED")),
        "{e}"
    );
}

const REMOTE: &str = r#"{"title":"Order","type":"object","required":["id"],"properties":{"id":{"type":"string"},"addr":{"$ref":"https://schemas.example/common.json#/$defs/Address"}}}"#;
const COMMON: &str = r#"{"$defs":{"Address":{"type":"object","required":["city"],"properties":{"city":{"type":"string","maxLength":40}}}}}"#;
const COMMON_URI: &str = "https://schemas.example/common.json";

fn codes(rev: &Value) -> Vec<String> {
    rev["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn approved_refs_resolve_remote_refs_and_are_recorded_with_provenance() {
    let t = app_idle("arefs", json!({})).await;
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "refs"})))
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    let created = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": "erp", "format": "jsonschema", "text": REMOTE, "namespace": "acme.erp"})),
        )
        .await;
    let sid = created["schema"]["id"].as_str().unwrap().to_string();
    let r1 = &created["revision"];
    assert!(codes(r1).contains(&"REF_REMOTE_DENIED".to_string()), "{r1}");
    assert_eq!(r1["approvedRefs"], json!([]));
    assert_eq!(r1["namespace"], "acme.erp");

    // A digest that does not match the text is refused.
    let refs = format!("/v1/projects/{pid}/approved-refs");
    let good = contractlens_core::digest::sha256(COMMON.as_bytes());
    let (s, e) = t
        .as_(
            None,
            "POST",
            &refs,
            Some(json!({"uri": COMMON_URI, "sha256": good, "text": format!("{COMMON} ")})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert_eq!(e["errors"][0]["code"], "REF_DIGEST_MISMATCH", "{e}");
    let aref = t
        .ok(
            "POST",
            &refs,
            Some(json!({"uri": COMMON_URI, "sha256": good, "text": COMMON})),
        )
        .await;
    assert_eq!(
        (aref["uri"].as_str(), aref["approvedBy"].as_str()),
        (Some(COMMON_URI), Some("local"))
    );
    let (s, _) = t
        .as_(
            None,
            "POST",
            &refs,
            Some(json!({"uri": COMMON_URI, "sha256": good, "text": COMMON})),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);

    // A new revision resolves it, lists it and records its provenance.
    let revs = format!("/v1/schemas/{sid}/revisions");
    let r2 = t
        .ok(
            "POST",
            &revs,
            Some(json!({"format": "jsonschema", "text": REMOTE, "sourceUri": "https://git.example/erp/order.json"})),
        )
        .await;
    assert!(!codes(&r2).iter().any(|c| c.starts_with("REF_")), "{r2}");
    assert_eq!(
        r2["approvedRefs"],
        json!([{"id": aref["id"], "uri": COMMON_URI, "sha256": good}])
    );
    assert!(
        r2["ir"]["entities"]
            .get(format!("{COMMON_URI}#/$defs/Address"))
            .is_some(),
        "{r2}"
    );
    assert_eq!(r2["sourceUri"], "https://git.example/erp/order.json");
    assert_eq!(r2["namespace"], "acme.erp");
    assert!(r2["limits"]["maxBytes"].is_number(), "{r2}");
    assert_eq!(
        r2["importerVersion"],
        json!(contractlens_core::COMPILER_VERSION)
    );
    assert_eq!(r2["csvInfer"], false);
    let schema = t.ok("GET", &format!("/v1/schemas/{sid}"), None).await;
    assert_eq!(
        (schema["namespace"].as_str(), schema["sourceUri"].as_str()),
        (Some("acme.erp"), Some("https://git.example/erp/order.json")),
        "{schema}"
    );
    assert_eq!(schema["importerVersion"], r2["importerVersion"]);
    // The namespace belongs to the schema.
    let (s, _) = t
        .as_(
            None,
            "POST",
            &revs,
            Some(json!({"format": "jsonschema", "text": REMOTE, "namespace": "other"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    // Tampered stored text no longer matches its pinned digest.
    let cas =
        t.st.cas
            .dir()
            .expect("filesystem CAS")
            .join(&aref["textRef"].as_str().unwrap()[7..]);
    std::fs::write(&cas, COMMON.replace("40", "4000")).unwrap();
    let r3 = t
        .ok(
            "POST",
            &revs,
            Some(json!({"format": "jsonschema", "text": REMOTE})),
        )
        .await;
    assert!(
        codes(&r3).contains(&"REF_DIGEST_MISMATCH".to_string()),
        "{r3}"
    );
    assert_eq!(r3["approvedRefs"], json!([]));
    std::fs::write(&cas, COMMON).unwrap();

    // Revoked: denied again.
    t.ok(
        "POST",
        &format!("/v1/approved-refs/{}/revoke", aref["id"].as_str().unwrap()),
        None,
    )
    .await;
    let r4 = t
        .ok(
            "POST",
            &revs,
            Some(json!({"format": "jsonschema", "text": REMOTE})),
        )
        .await;
    assert!(
        codes(&r4).contains(&"REF_REMOTE_DENIED".to_string()),
        "{r4}"
    );

    // CSV type inference is an explicit, recorded choice.
    let csv = "id,amount\n1,2.50\n2,3.75\n";
    let (s, e) = t
        .as_(
            None,
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": "rows", "format": "csv", "text": csv})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    let rows = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": "rows", "format": "csv", "text": csv, "csvInfer": true})),
        )
        .await;
    assert_eq!(rows["revision"]["csvInfer"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn breaking_drift_marks_existing_artifacts_and_bundles_stale() {
    let t = app("driftstale", json!({})).await;
    let (pid, mid, rid) = setup_as(&t, None, json!({"name": "d"}), ID_ONLY).await;
    let v = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
        )
        .await;
    let vid = v["id"].as_str().unwrap().to_string();
    let job = verify_as(&t, None, &vid).await;
    assert_eq!(job["result"]["verdict"], "verified", "{job}");
    let c = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"]})),
        )
        .await;
    let cid = c["id"].as_str().unwrap().to_string();
    t.wait(&cid).await;
    let b = t
        .ok("POST", &format!("/v1/mapping-versions/{vid}/bundle"), None)
        .await;
    let bid = b["id"].as_str().unwrap().to_string();
    assert_eq!(
        (b["stale"].as_bool(), b["unverified"].as_bool()),
        (Some(false), Some(false)),
        "{b}"
    );
    let header = async |uri: &str| {
        let (s, _, h) = t.raw("GET", uri, None, &[]).await;
        assert_eq!(s, StatusCode::OK, "{uri}");
        (
            h["x-contractlens-stale"].to_str().unwrap().to_string(),
            h["x-contractlens-unverified"].to_str().unwrap().to_string(),
        )
    };
    let art = format!("/v1/compilation-jobs/{cid}/artifacts/0");
    assert_eq!(header(&art).await, ("false".into(), "false".into()));

    // A breaking change of the source schema.
    let erp = schema_revision(&t, None, &pid, "erp").await;
    let sch = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let sid = sch["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "erp")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r2 = t
        .ok(
            "POST",
            &format!("/v1/schemas/{sid}/revisions"),
            Some(json!({"format": "jsonschema", "text": ORDER_NO_STATUS})),
        )
        .await;
    let d = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/drift-checks"),
            Some(json!({"fromRevisionId": erp, "toRevisionId": r2["id"]})),
        )
        .await;
    let did = d["id"].as_str().unwrap().to_string();
    let hit = &d["affectedMappingVersions"][0];
    assert_eq!(
        (hit["mappingVersionId"].as_str(), hit["status"].as_str()),
        (Some(vid.as_str()), Some("breaking")),
        "{d}"
    );
    assert_eq!(hit["staleBundles"], json!([bid]));

    let arts = t
        .ok(
            "GET",
            &format!("/v1/compilation-jobs/{cid}/artifacts"),
            None,
        )
        .await;
    assert_eq!(arts["stale"], true, "{arts}");
    assert!(
        arts["staleReason"].as_str().unwrap().contains(&did),
        "{arts}"
    );
    assert_eq!(arts["unverified"], false);
    let bundle = t.ok("GET", &format!("/v1/bundles/{bid}"), None).await;
    assert_eq!(bundle["stale"], true, "{bundle}");
    assert!(
        bundle["staleReason"].as_str().unwrap().contains(&did),
        "{bundle}"
    );
    assert_eq!(bundle["staleDriftCheckId"], json!(did));
    for uri in [
        art.clone(),
        format!("/v1/bundles/{bid}/download"),
        format!("/v1/bundles/{bid}/manifest"),
    ] {
        assert_eq!(header(&uri).await, ("true".into(), "false".into()), "{uri}");
    }
    // An unverified compile reports itself as such.
    let u = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"], "allowUnverified": true})),
        )
        .await;
    assert!(u["input"]["verificationJobId"].is_null(), "{u}");
    let uid = u["id"].as_str().unwrap();
    t.wait(uid).await;
    let ua = t
        .ok(
            "GET",
            &format!("/v1/compilation-jobs/{uid}/artifacts"),
            None,
        )
        .await;
    assert_eq!(ua["unverified"], true, "{ua}");
}

#[tokio::test(flavor = "multi_thread")]
async fn audit_export_streams_every_event_and_records_downloads_revisions_jobs_and_drift() {
    let t = app("auditx", json!({})).await;
    let (pid, mid, rid) = setup_as(&t, None, json!({"name": "a"}), ID_ONLY).await;
    new_revision(&t, &mid, ID_ONLY).await;
    let v = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
        )
        .await;
    let vid = v["id"].as_str().unwrap().to_string();
    verify_as(&t, None, &vid).await;
    let c = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"]})),
        )
        .await;
    let cid = c["id"].as_str().unwrap().to_string();
    t.wait(&cid).await;
    let (s, _, _) = t
        .raw(
            "GET",
            &format!("/v1/compilation-jobs/{cid}/artifacts/0"),
            None,
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let b = t
        .ok("POST", &format!("/v1/mapping-versions/{vid}/bundle"), None)
        .await;
    t.raw(
        "GET",
        &format!("/v1/bundles/{}/download", b["id"].as_str().unwrap()),
        None,
        &[],
    )
    .await;
    let sch = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let erp = sch["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "erp")
        .unwrap()
        .clone();
    let r2 = t
        .ok(
            "POST",
            &format!("/v1/schemas/{}/revisions", erp["id"].as_str().unwrap()),
            Some(json!({"format": "jsonschema", "text": ORDER_NO_VOID})),
        )
        .await;
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/drift-checks"),
        Some(json!({"fromRevisionId": erp["latestRevisionId"], "toRevisionId": r2["id"]})),
    )
    .await;
    // More events than one export page, so the export crosses page boundaries.
    let local = contractlens_server::auth::Principal {
        id: "local".into(),
        local: true,
        operator: false,
    };
    for i in 0..1203 {
        t.st.audit(&pid, &local, "test.filler", &format!("f{i}"), json!({}))
            .await
            .unwrap();
    }
    let first = audit_export(&t, None, &pid).await;
    let fillers = first
        .iter()
        .filter(|a| a["action"] == "test.filler")
        .count();
    assert_eq!(fillers, 1203, "the export must not truncate");
    assert!(
        first
            .windows(2)
            .all(|w| (w[0]["at"].as_i64(), w[0]["id"].as_str())
                <= (w[1]["at"].as_i64(), w[1]["id"].as_str())),
        "the export is ordered by time"
    );
    let mut ids: Vec<&str> = first.iter().map(|a| a["id"].as_str().unwrap()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), first.len(), "no event is exported twice");
    for a in [
        "schema.create",
        "schema.revision",
        "mapping.revision",
        "mapping.approve",
        "job.create",
        "artifact.download",
        "bundle.export",
        "bundle.download",
        "drift.check",
        "audit.export",
    ] {
        assert!(
            first.iter().any(|x| x["action"] == a),
            "{a} missing from the audit export"
        );
    }
    let dl = first
        .iter()
        .find(|x| x["action"] == "artifact.download")
        .unwrap();
    assert_eq!(dl["target"], json!(cid));
    assert!(
        dl["details"]["sha256"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"),
        "{dl}"
    );
    let jobs: Vec<&Value> = first
        .iter()
        .filter(|x| x["action"] == "job.create")
        .collect();
    assert_eq!(jobs.len(), 2, "verification and compile jobs: {jobs:?}");
    // Ids and digests only: no schema or mapping text in the trail.
    let text = first.iter().map(Value::to_string).collect::<String>();
    for leak in ["map_enum", "\"properties\"", "maxLength"] {
        assert!(!text.contains(leak), "audit trail contains {leak}");
    }
    // The completed export is recorded with the number of events it sent.
    let second = audit_export(&t, None, &pid).await;
    let done = second
        .iter()
        .find(|x| x["action"] == "audit.export.complete")
        .expect("audit.export.complete");
    assert_eq!(done["details"]["events"], json!(first.len()), "{done}");
}
