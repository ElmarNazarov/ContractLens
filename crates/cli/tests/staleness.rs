//! CL-FR-31 / CL-T-30 (§8.5, §9 "CLI and CI same semantics"): a stored `verified` result
//! proved by another compiler or solver version is stale for the CLI gate and for the
//! compile policy, exactly as on the server.
mod common;
use common::*;
use contractlens_verify::SolverInfo;

const REPAIRED: &str = "mappings/order-to-invoice.explicit-loss.yaml";

/// Verify the repaired example, then rewrite one field of the stored report.
fn verified_then_edit(tag: &str, edit: impl Fn(&mut serde_json::Value)) -> std::path::PathBuf {
    let dir = example("status-collision", tag);
    let (code, text) = cl(&dir, &["verify", REPAIRED]);
    assert_eq!(code, 0, "{text}");
    let id = std::fs::read_to_string(dir.join(".contractlens/latest")).unwrap();
    let f = dir
        .join(".contractlens/results")
        .join(id.trim())
        .join("report.json");
    let mut report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
    edit(&mut report);
    std::fs::write(&f, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    dir
}

#[test]
fn staleness_compares_semantics_compiler_and_solver() {
    let sem = contractlens_core::SEMANTICS_VERSION;
    let comp = contractlens_core::COMPILER_VERSION;
    let z = SolverInfo {
        name: "z3".into(),
        version: "4.13.3".into(),
        mode: "binary".into(),
    };
    let st = contractlens_engine::staleness_of;
    assert_eq!(st(sem, comp, Some(("z3", "4.13.3")), Some(&z)), None);
    assert!(
        st("cl-sem-0", comp, None, None)
            .unwrap()
            .contains("semantics")
    );
    assert!(
        st(sem, "0.0.1-old", None, None)
            .unwrap()
            .contains("compiler")
    );
    let why = st(sem, comp, Some(("z3", "4.12.0")), Some(&z)).unwrap();
    assert!(why.contains("4.12.0") && why.contains("4.13.3"), "{why}");
    // No configured solver: the solver comparison is skipped (the gate reports it apart).
    assert_eq!(st(sem, comp, Some(("z3", "4.12.0")), None), None);
}

#[test]
fn gate_and_compile_refuse_a_result_proved_by_another_compiler() {
    if !have_solver() {
        return;
    }
    let dir = verified_then_edit("stale-compiler", |r| r["compiler"] = "0.0.1-old".into());
    let (code, g) = cl_json(&dir, &["gate", "latest", "--strict"], &[]);
    assert_eq!(code, 4, "{g}");
    assert_eq!(g["stale"], true, "{g}");
    let reasons = g["reasons"].to_string();
    assert!(
        reasons.contains("stale proof") && reasons.contains("compiler"),
        "{g}"
    );
    // The default (non-strict) gate behaviour for stale results is unchanged: it passes but
    // reports the result as stale.
    let mut cfg = std::fs::read_to_string(dir.join("contractlens.yaml")).unwrap();
    cfg = cfg.replace("strictGate: true", "strictGate: false");
    std::fs::write(dir.join("contractlens.yaml"), cfg).unwrap();
    let (code, g) = cl_json(&dir, &["gate", "latest"], &[]);
    assert_eq!((code, &g["stale"]), (0, &serde_json::json!(true)), "{g}");

    let (code, text) = cl(&dir, &["compile", REPAIRED, "--out", "out"]);
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("APPROVAL_REQUIRED") && text.contains("stale"),
        "{text}"
    );
    assert!(!dir.join("out").exists());
}

#[test]
fn gate_refuses_a_result_proved_with_another_solver_version() {
    if !have_solver() {
        return;
    }
    let dir = verified_then_edit("stale-solver", |r| {
        r["solver"]["version"] = "4.12.0".into();
    });
    let (code, g) = cl_json(&dir, &["gate", "latest", "--strict"], &[]);
    assert_eq!(code, 4, "{g}");
    assert!(g["reasons"].to_string().contains("4.12.0"), "{g}");
    let (code, text) = cl(&dir, &["compile", REPAIRED, "--out", "out"]);
    assert_eq!(code, 2, "{text}");
    // Re-verifying with the current toolchain makes the mapping compilable again.
    let (code, text) = cl(&dir, &["verify", REPAIRED]);
    assert_eq!(code, 0, "{text}");
    if have_runtime() {
        let (code, text) = cl(&dir, &["compile", REPAIRED, "--out", "out"]);
        assert_eq!(code, 0, "{text}");
    }
}

#[test]
fn gate_reports_an_unconfigured_solver_without_calling_it_stale() {
    if !have_solver() {
        return;
    }
    let dir = verified_then_edit("stale-nosolver", |_| {});
    let (code, g) = cl_json(
        &dir,
        &["gate", "latest", "--strict"],
        &[("CONTRACTLENS_SOLVER", "/nonexistent/z3")],
    );
    assert_eq!((code, &g["stale"]), (0, &serde_json::json!(false)), "{g}");
    assert!(g["reasons"].to_string().contains("not compared"), "{g}");
}
