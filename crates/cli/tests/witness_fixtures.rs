//! CL-FR-24 / CL-T-23: a validated, minimized witness becomes a versioned, executable
//! regression fixture that `contractlens test` runs, and that catches a later edit which
//! changes the repaired mapping's behaviour on the witness inputs.
use std::path::{Path, PathBuf};
use std::process::Command;

fn cl(dir: &Path, args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_contractlens"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run contractlens");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o.status.code().unwrap_or(-1), text)
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

#[test]
fn witness_becomes_versioned_regression_fixture() {
    let src = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/status-collision"
    ));
    let dir = std::env::temp_dir().join(format!("cl-witness-fx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&src, &dir);

    let (code, text) = cl(
        &dir,
        &["--json", "verify", "mappings/order-to-invoice.yaml"],
    );
    if code == 4 || code == 5 {
        eprintln!("skipping: no SMT solver (set CONTRACTLENS_SOLVER=z3)");
        return;
    }
    assert_eq!(code, 3, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).expect("json");
    let rejected = v["resultId"].as_str().unwrap().to_string();

    // Without a verified repair the witness behaviour is not pinned as "expected".
    let (code, text) = cl(&dir, &["fixtures", "export", &rejected, "--out", "wf.yaml"]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("APPROVAL_REQUIRED"), "{text}");
    assert!(!dir.join("wf.yaml").exists());

    let repaired = "mappings/order-to-invoice.explicit-loss.yaml";
    let (code, text) = cl(&dir, &["verify", repaired]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = cl(
        &dir,
        &[
            "fixtures",
            "export",
            &rejected,
            "--mapping",
            repaired,
            "--out",
            "wf.yaml",
        ],
    );
    assert_eq!(code, 0, "{text}");

    let fx = std::fs::read_to_string(dir.join("wf.yaml")).unwrap();
    assert!(fx.contains("contractlens.io/v1 WitnessFixtures"), "{fx}");
    assert!(fx.contains(&format!("from-result: {rejected}")), "{fx}");
    assert!(fx.contains("collision:status"), "{fx}");
    assert!(fx.contains("pending") && fx.contains("reserved"), "{fx}");
    assert!(!fx.contains("$missing"), "{fx}");

    // The exported file is an executable fixture suite for `contractlens test`.
    let (code, text) = cl(&dir, &["test", repaired, "--fixtures", "wf.yaml"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("0 failed"), "{text}");

    // A later edit that changes the behaviour on a witness input fails the suite.
    let m = std::fs::read_to_string(dir.join(repaired)).unwrap();
    std::fs::write(
        dir.join(repaired),
        m.replace("reserved: open", "reserved: void"),
    )
    .unwrap();
    let (code, text) = cl(&dir, &["test", repaired, "--fixtures", "wf.yaml"]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("FAIL witness"), "{text}");

    let _ = std::fs::remove_dir_all(&dir);
}
