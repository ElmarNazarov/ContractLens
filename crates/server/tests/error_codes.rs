//! Stable error codes (§17.1, SD-04): whatever fails, the server answers with a code of
//! `problem::CODES`, and the OpenAPI document and both SDKs list exactly that set.
mod support;

use axum::response::IntoResponse;
use contractlens_server::problem::{CODES, Problem};
use http_body_util::BodyExt;
use proptest::prelude::*;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use support::contract::contract;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(repo().join(path)).unwrap()
}

fn codes() -> BTreeSet<String> {
    CODES.iter().map(|c| c.to_string()).collect()
}

/// The quoted upper-case names between `start` and `end` in a source file.
fn listed(path: &str, start: &str, end: &str) -> BTreeSet<String> {
    let src = read(path);
    let from = src.find(start).expect("start marker") + start.len();
    let len = src[from..].find(end).expect("end marker");
    Regex::new(r#""([A-Z][A-Z_]+)""#)
        .unwrap()
        .captures_iter(&src[from..from + len])
        .map(|c| c[1].to_string())
        .collect()
}

#[test]
fn the_document_and_both_sdks_list_every_code() {
    let doc = &contract().doc["components"]["schemas"];
    for schema in [
        &doc["Problem"]["properties"]["code"]["enum"],
        &doc["ErrorCode"]["enum"],
    ] {
        let have: BTreeSet<String> = schema
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap().to_string())
            .collect();
        assert_eq!(have, codes());
    }
    let ts = listed("sdk/typescript/src/index.ts", "ERROR_CODES = [", "]");
    assert_eq!(ts, codes(), "sdk/typescript ERROR_CODES");
    let py = listed(
        "sdk/python/src/contractlens/__init__.py",
        "ERRORS: dict[str, type[ContractLensError]] = {",
        "}",
    );
    assert_eq!(py, codes(), "sdk/python ERRORS");
}

/// Every place in the server that makes a problem or a job error names a listed code, or
/// passes on the code of a problem.
#[test]
fn every_code_in_the_sources_is_listed() {
    let problem = Regex::new(r#"Problem::new\(\s*[^,()]+,\s*([^,]+?)\s*,"#).unwrap();
    let call = Regex::new(r"Problem::new\(").unwrap();
    let job = Regex::new(r#"(?:\bfailure\(|"code":)\s*([^,)}]+?)\s*[,)}]"#).unwrap();
    let mut found = 0;
    for e in std::fs::read_dir(repo().join("crates/server/src")).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(&path).unwrap();
        let mut sites: Vec<String> = problem
            .captures_iter(&src)
            .map(|c| c[1].to_string())
            .collect();
        assert_eq!(
            sites.len(),
            call.find_iter(&src).count(),
            "{name}: a Problem::new call this test cannot read"
        );
        // Job errors are made by the worker only; `code` members elsewhere are diagnostics.
        if name == "worker.rs" {
            sites.extend(job.captures_iter(&src).map(|c| c[1].to_string()));
        }
        for s in sites {
            found += 1;
            if matches!(s.as_str(), "p.code" | "code" | "code: &str") {
                continue;
            }
            assert!(codes().contains(s.trim_matches('"')), "{name}: {s}");
        }
    }
    assert!(found > 20, "only {found} error sites found");
}

proptest! {
    /// Any engine failure, with a known or an unknown code, becomes a problem that the
    /// document allows, with the code's status and without losing the message.
    #[test]
    fn engine_failures_become_documented_problems(
        code in prop_oneof![
            prop::sample::select(vec![
                "APPROVAL_REQUIRED", "BUNDLE_INVALID", "CANCELLED", "CONFLICT", "INCONCLUSIVE",
                "INTERNAL_ERROR", "INVALID_INPUT", "POLICY_DENIED", "RESOURCE_LIMIT", "UNSUPPORTED",
            ]).prop_map(String::from),
            "[A-Z_]{0,24}",
            any::<String>(),
        ],
        message in any::<String>(),
        path in any::<String>(),
        exit in any::<u8>(),
    ) {
        let d = contractlens_core::diag::Diagnostic::error("X_CODE", path, message.clone());
        let f = contractlens_engine::Failure::new(exit, &code, message.clone()).with_diags(vec![d]);
        let p = Problem::from(f);
        prop_assert!(CODES.contains(&p.code), "{}", p.code);
        if CODES.contains(&code.as_str()) && code != "NOT_FOUND" && code != "UNAUTHENTICATED" {
            prop_assert_eq!(p.code, code.as_str());
        }
        prop_assert!(p.status.is_client_error() || p.status.is_server_error());
        prop_assert_eq!(p.status.is_server_error(), p.code == "INTERNAL_ERROR");
        let status = p.status.as_u16();
        let r = p.into_response();
        prop_assert_eq!(r.headers()["content-type"].to_str().unwrap(), "application/problem+json");
        let body = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(r.into_body().collect())
            .unwrap()
            .to_bytes();
        let v: Value = serde_json::from_slice(&body).unwrap();
        prop_assert_eq!(&v["status"], &json!(status));
        prop_assert_eq!(v["detail"].as_str(), Some(message.as_str()));
        let schema = json!({"$ref": "#/components/schemas/Problem"});
        prop_assert!(contract().validate(&schema, &v).is_ok());
    }
}
