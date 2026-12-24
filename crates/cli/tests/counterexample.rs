//! CL-FR-31 (CONTRIBUTING.md: every counterexample shown was replayed by the interpreter):
//! `contractlens counterexample` never shows an unconfirmed solver candidate. For an UNKNOWN
//! obligation whose solver model was not reproduced, it shows the validated empirical
//! witness instead, labelled as empirical.
mod common;
use common::*;
use contractlens_engine::project::Project;
use contractlens_engine::store::{self, ResultMeta, Stored};
use contractlens_verify::{Empirical, EmpiricalStatus, Status, Witness};

fn witness(tag: &str, explanation: &str, validated: bool) -> Witness {
    Witness {
        inputs: vec![serde_json::json!({"marker": tag})],
        observed: serde_json::json!({"marker": tag}),
        explanation: explanation.into(),
        validated,
    }
}

/// A stored result whose first obligation is UNKNOWN with a spurious solver candidate and a
/// validated empirical TESTED_FAIL witness.
fn spurious_candidate_result(tag: &str) -> std::path::PathBuf {
    let dir = example("status-collision", tag);
    let p = Project::open(&dir.join("contractlens.yaml")).unwrap();
    let c = contractlens_engine::check(&p, &dir.join("mappings/order-to-invoice.yaml")).unwrap();
    let ir = c.ir().unwrap().clone();
    let o = contractlens_engine::VerifyOptions {
        profile: p.profile(),
        samples: 0,
        keep_smt: false,
    };
    let mut report = contractlens_engine::verify_irs(None, std::slice::from_ref(&ir), &o);
    let r = &mut report.results[0];
    r.status = Status::Unknown;
    r.reason = Some("solver model not reproduced by the interpreter".into());
    r.witness = Some(witness("CANDIDATE", "unconfirmed candidate", false));
    r.empirical = Some(Empirical {
        status: EmpiricalStatus::TestedFail,
        samples: 10,
        seed: 1,
        witness: Some(witness("EMPIRICAL", "empirical failure reproduced", true)),
    });
    // A second obligation with only an unvalidated candidate: nothing may be shown for it.
    let r2 = &mut report.results[1];
    r2.status = Status::Unknown;
    r2.witness = Some(witness("ONLY-CANDIDATE", "unconfirmed candidate", false));
    r2.empirical = None;
    report.verdict = "rejected".into();
    let mut s = Stored {
        meta: ResultMeta {
            id: String::new(),
            kind: "verification".into(),
            name: "spurious".into(),
            created_at: 1,
            mapping_paths: vec!["mappings/order-to-invoice.yaml".into()],
            mapping_digests: vec![],
            ir_digests: vec![ir.digest()],
            source_schema_digests: vec![],
            target_schema_digests: vec![],
            verdict: report.verdict.clone(),
        },
        report,
        irs: vec![ir],
        specs: vec![c.spec_text.clone()],
        schemas: vec![(c.source.clone(), c.target.clone())],
    };
    store::save(&p.store_dir(), &mut s).unwrap();
    dir
}

#[test]
fn only_validated_witnesses_are_selected() {
    let dir = spurious_candidate_result("cx-select");
    let p = Project::open(&dir.join("contractlens.yaml")).unwrap();
    let s = store::load(&p.store_dir(), "latest").unwrap();
    let ws = contractlens_engine::validated_witnesses(&s.report);
    assert_eq!(ws.len(), 1, "{ws:?}");
    assert_eq!(ws[0].source, "empirical");
    assert!(ws[0].witness.validated);
    assert_eq!(ws[0].witness.inputs[0]["marker"], "EMPIRICAL");
}

#[test]
fn counterexample_command_never_prints_an_unconfirmed_candidate() {
    let dir = spurious_candidate_result("cx-cli");
    let (code, text) = cl(&dir, &["counterexample", "latest"]);
    assert_eq!(code, 3, "{text}");
    assert!(
        text.contains("EMPIRICAL") && text.contains("empirical failure reproduced"),
        "{text}"
    );
    assert!(text.contains("empirical, validated"), "{text}");
    assert!(
        !text.contains("CANDIDATE\"") && !text.contains("unconfirmed candidate"),
        "{text}"
    );

    let (code, v) = cl_json(&dir, &["counterexample", "latest"], &[]);
    assert_eq!(code, 3, "{v}");
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{v}");
    assert_eq!(items[0]["source"], "empirical");
    assert_eq!(items[0]["witness"]["validated"], true);
    let all = v.to_string();
    assert!(
        !all.contains("unconfirmed candidate") && !all.contains("ONLY-CANDIDATE"),
        "{v}"
    );
}
