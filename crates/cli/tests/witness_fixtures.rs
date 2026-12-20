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
    assert!(
        fx.contains("format: \"contractlens.io/v1 Fixtures\""),
        "{fx}"
    );
    assert!(fx.contains("pinnedIrDigest: \"sha256:"), "{fx}");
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
    // The edit changes the IR the fixtures are pinned to: the file is reported stale (exit 4).
    let (code, text) = cl(&dir, &["test", repaired, "--fixtures", "wf.yaml"]);
    assert_eq!(code, 4, "{text}");
    assert!(text.contains("stale"), "{text}");
    // Without the pin, the changed behaviour on the witness input fails the suite.
    let unpinned: String = fx
        .lines()
        .filter(|l| !l.starts_with("pinnedIrDigest:"))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(dir.join("wf-unpinned.yaml"), unpinned).unwrap();
    let (code, text) = cl(&dir, &["test", repaired, "--fixtures", "wf-unpinned.yaml"]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("FAIL witness"), "{text}");

    let _ = std::fs::remove_dir_all(&dir);
}

fn copy_example(name: &str, tag: &str) -> PathBuf {
    let src = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples")).join(name);
    let dir = std::env::temp_dir().join(format!("cl-fx-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&src, &dir);
    dir
}

/// `fixtures generate` derives edge inputs from the schema rules (enum cases, bounds ±1 unit,
/// maximum lengths in characters, null/missing) with the interpreter's expectations, refuses an
/// unverified mapping by default, and the file runs green under `contractlens test`.
#[test]
fn generated_edge_fixtures_cover_bounds_and_enums() {
    let dir = copy_example("status-collision", "edges");
    let m = "mappings/order-to-invoice.explicit-loss.yaml";
    let (code, text) = cl(&dir, &["fixtures", "generate", m, "--out", "edge.yaml"]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("APPROVAL_REQUIRED"), "{text}");
    let (code, text) = cl(
        &dir,
        &[
            "--json",
            "fixtures",
            "generate",
            m,
            "--out",
            "edge.yaml",
            "--allow-unverified",
        ],
    );
    assert_eq!(code, 0, "{text}");
    let body = std::fs::read_to_string(dir.join("edge.yaml")).unwrap();
    assert!(
        body.contains("format: \"contractlens.io/v1 Fixtures\""),
        "{body}"
    );
    assert!(body.contains("pinnedIrDigest: \"sha256:"), "{body}");
    for want in [
        "currency: enum",
        "status: enum",
        "enum unknown",
        "min-1unit",
        "max+1unit",
        "21 chars",
        "3 fraction digits",
        "currency: missing",
        "status: null",
    ] {
        assert!(body.contains(want), "no `{want}` edge in:\n{body}");
    }
    // Every enum value occurs in some fixture input (the sample's own value included).
    for v in [
        "\"currency\":\"EUR\"",
        "\"currency\":\"USD\"",
        "\"status\":\"pending\"",
        "\"status\":\"reserved\"",
        "\"status\":\"shipped\"",
        "\"status\":\"cancelled\"",
    ] {
        assert!(body.contains(v), "no fixture with {v}");
    }
    // The below-minimum amount is pinned as a typed domain error, not as an output.
    let below = body
        .split("  - name: ")
        .find(|f| f.contains("amount") && f.contains("min-1unit"))
        .expect("amount min-1unit edge");
    assert!(below.contains("expectError: \"E_DOMAIN\""), "{below}");
    let (code, text) = cl(
        &dir,
        &["test", m, "--fixtures", "edge.yaml", "--interpreter-only"],
    );
    assert_eq!(code, 0, "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A roundtrip fixture catches an inverse that loses a field, on the interpreter and WASM.
#[test]
fn roundtrip_fixture_detects_broken_inverse() {
    let dir = copy_example("null-missing", "roundtrip");
    let (code, text) = cl(
        &dir,
        &[
            "fixtures",
            "generate",
            "mappings/keep.yaml",
            "--out",
            "edge.yaml",
            "--allow-unverified",
        ],
    );
    assert_eq!(code, 0, "{text}");
    assert!(
        std::fs::read_to_string(dir.join("edge.yaml"))
            .unwrap()
            .contains("kind: \"roundtrip\""),
        "bijective mappings get roundtrip fixtures"
    );
    let (code, text) = cl(
        &dir,
        &[
            "test",
            "mappings/keep.yaml",
            "--fixtures",
            "edge.yaml",
            "--interpreter-only",
        ],
    );
    assert_eq!(code, 0, "{text}");
    let keep = std::fs::read_to_string(dir.join("mappings/keep.yaml")).unwrap();
    std::fs::write(
        dir.join("mappings/broken.yaml"),
        keep.replace("name: keep-null-missing", "name: broken-inverse")
            + "inverse:\n  id: {op: field, path: id}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("rt.yaml"),
        "fixtures:\n  - name: middle name survives the round trip\n    kind: roundtrip\n    input: {id: C1, middle_name: Ann}\n",
    )
    .unwrap();
    let (code, text) = cl(
        &dir,
        &[
            "test",
            "mappings/keep.yaml",
            "--fixtures",
            "rt.yaml",
            "--interpreter-only",
        ],
    );
    assert_eq!(code, 0, "{text}");
    let (code, text) = cl(
        &dir,
        &[
            "test",
            "mappings/broken.yaml",
            "--fixtures",
            "rt.yaml",
            "--interpreter-only",
        ],
    );
    assert_eq!(code, 3, "{text}");
    assert!(
        text.contains("FAIL middle name survives the round trip"),
        "{text}"
    );
    assert!(text.contains("roundtrip"), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Fixtures pinned to another IR than the mapping now compiles to are stale (exit 4); old
/// comment-only files are still read, with a warning, and their comment pin is honoured.
#[test]
fn stale_fixture_file_is_reported() {
    let dir = copy_example("null-missing", "stale");
    let (code, text) = cl(
        &dir,
        &[
            "fixtures",
            "generate",
            "mappings/keep.yaml",
            "--out",
            "edge.yaml",
            "--allow-unverified",
        ],
    );
    assert_eq!(code, 0, "{text}");
    let (code, text) = cl(
        &dir,
        &[
            "test",
            "mappings/collapse.yaml",
            "--fixtures",
            "edge.yaml",
            "--interpreter-only",
        ],
    );
    assert_eq!(code, 4, "{text}");
    assert!(text.contains("stale"), "{text}");
    // Old format: the pin lives only in the header comment.
    let body = std::fs::read_to_string(dir.join("edge.yaml")).unwrap();
    let pin = body
        .lines()
        .find_map(|l| l.strip_prefix("pinnedIrDigest: "))
        .unwrap()
        .trim_matches('"')
        .to_string();
    let old = format!(
        "# contractlens.io/v1 WitnessFixtures\n# pinned-mapping: mappings/keep.yaml (IR {pin}, verified result NONE)\nfixtures:\n  - name: null stays null\n    input: {{id: C1, middle_name: null}}\n    expect: {{id: C1, middle_name: null}}\n"
    );
    std::fs::write(dir.join("old.yaml"), old).unwrap();
    let (code, text) = cl(
        &dir,
        &[
            "test",
            "mappings/keep.yaml",
            "--fixtures",
            "old.yaml",
            "--interpreter-only",
        ],
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("old fixture format"), "{text}");
    let (code, text) = cl(
        &dir,
        &[
            "test",
            "mappings/collapse.yaml",
            "--fixtures",
            "old.yaml",
            "--interpreter-only",
        ],
    );
    assert_eq!(code, 4, "{text}");
    std::fs::remove_dir_all(&dir).ok();
}
