//! CL-FR-31 CLI surface (§9, §13, §17.1, §17.4): `verify --domain`, `generate --target
//! python`, the infrastructure exit code 5 (missing solver, unwritable output), `plan`,
//! `doctor` checks and failure paths, `--report`, and a docs smoke test of every command
//! named in README.md and docs/cli.md.
mod common;
use common::*;

const NO_SOLVER: [(&str, &str); 1] = [("CONTRACTLENS_SOLVER", "/nonexistent/z3")];

#[test]
fn verify_domain_profile_narrows_the_proof_scope() {
    if !have_solver() {
        return;
    }
    let dir = example("serial-cardinality", "domain");
    std::fs::write(dir.join("narrow.yaml"), "maxVectorItems: 2\n").unwrap();
    let (code, text) = cl(
        &dir,
        &[
            "verify",
            "mappings/all-serials.yaml",
            "--domain",
            "narrow.yaml",
        ],
    );
    assert_eq!(code, 4, "{text}");
    assert!(text.contains("scope:"), "{text}");
    let (code, v) = cl_json(
        &dir,
        &[
            "verify",
            "mappings/all-serials.yaml",
            "--domain",
            "narrow.yaml",
        ],
        &[],
    );
    assert_eq!(code, 4, "{v}");
    // Missing keys keep the project profile.
    assert_eq!(v["report"]["profile"]["maxVectorItems"], 2);
    assert_eq!(v["report"]["profile"]["timeoutMs"], 60000);
    assert_eq!(v["report"]["verdict"], "inconclusive");
    // Without the narrowing the same mapping verifies.
    let (code, text) = cl(&dir, &["verify", "mappings/all-serials.yaml"]);
    assert_eq!(code, 0, "{text}");
}

#[test]
fn verify_domain_profile_rejects_unknown_keys() {
    let dir = example("serial-cardinality", "domain-typo");
    std::fs::write(dir.join("typo.yaml"), "maxVectorItem: 2\n").unwrap();
    let before = stored_results(&dir);
    let (code, text) = cl(
        &dir,
        &[
            "verify",
            "mappings/all-serials.yaml",
            "--domain",
            "typo.yaml",
        ],
    );
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("INVALID_INPUT") && text.contains("maxVectorItem"),
        "{text}"
    );
    assert_eq!(stored_results(&dir), before);
    std::fs::write(dir.join("list.yaml"), "[1, 2]\n").unwrap();
    let (code, text) = cl(
        &dir,
        &["plan", "mappings/all-serials.yaml", "--domain", "list.yaml"],
    );
    assert_eq!(code, 2, "{text}");
}

#[test]
fn generate_python_writes_the_wrapper() {
    if !have_solver() || !have_runtime() {
        return;
    }
    let dir = example("decimal-units", "generate");
    let (code, text) = cl(&dir, &["verify", "mappings/charge.domain.yaml"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = cl(
        &dir,
        &[
            "generate",
            "--target",
            "python",
            "mappings/charge.domain.yaml",
            "--out",
            "out2",
        ],
    );
    assert_eq!(code, 0, "{text}");
    let files: Vec<String> = std::fs::read_dir(dir.join("out2/python"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(files.iter().any(|f| f == "pyproject.toml"), "{files:?}");
    assert!(!dir.join("out2/wasm").exists() && !dir.join("out2/ts").exists());
    let prov: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("out2/contractlens-artifact.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(prov["verified"], true, "{prov}");
}

#[test]
fn verify_without_a_solver_is_an_infrastructure_error() {
    let dir = example("null-missing", "nosolver");
    let (code, text) = cl_env(&dir, &["verify", "mappings/keep.yaml"], &NO_SOLVER);
    assert_eq!(code, 5, "{text}");
    assert!(text.contains("solver: none"), "{text}");
    assert!(text.contains("solver unavailable"), "{text}");
    // The honest UNKNOWN evidence is still stored.
    assert_eq!(stored_results(&dir), 1);
    // One JSON document carries the report and the error.
    let (code, v) = cl_json(&dir, &["verify", "mappings/keep.yaml"], &NO_SOLVER);
    assert_eq!(code, 5, "{v}");
    assert_eq!(v["report"]["verdict"], "inconclusive");
    assert_eq!(v["error"]["code"], "INTERNAL_ERROR");
    // An explicit empirical-only run keeps the inconclusive exit code.
    let (code, text) = cl_env(
        &dir,
        &["verify", "mappings/keep.yaml", "--allow-no-solver"],
        &NO_SOLVER,
    );
    assert_eq!(code, 4, "{text}");
}

#[test]
fn compose_and_replay_without_a_solver_exit_5() {
    let dir = example("multi-hop", "nosolver-compose");
    let (code, text) = cl_env(
        &dir,
        &["compose", "chain.yaml", "--samples", "50"],
        &NO_SOLVER,
    );
    // A validated empirical violation still decides the verdict without a solver.
    assert!(code == 5 || code == 3, "{text}");
    if code == 3 {
        assert!(
            text.contains("TESTED_FAIL") || text.contains("rejected"),
            "{text}"
        );
    }
    let dir = example("status-collision", "nosolver-replay");
    std::fs::write(dir.join("fake.zip"), b"PK").unwrap();
    let (code, text) = cl_env(
        &dir,
        &["bundle", "replay", "fake.zip", "--allow-unsigned"],
        &NO_SOLVER,
    );
    assert!(code == 5 || code == 3, "{text}");
}

#[test]
fn compile_into_an_unwritable_output_is_an_infrastructure_error() {
    if !have_runtime() {
        return;
    }
    let dir = example("decimal-units", "unwritable");
    std::fs::write(dir.join("blocker"), b"a file, not a directory").unwrap();
    let (code, text) = cl(
        &dir,
        &[
            "compile",
            "mappings/charge.domain.yaml",
            "--allow-unverified",
            "--out",
            "blocker/out",
        ],
    );
    assert_eq!(code, 5, "{text}");
    assert!(text.contains("INTERNAL_ERROR"), "{text}");
}

#[test]
fn plan_lists_obligations_without_solving_or_storing() {
    let dir = example("status-collision", "plan");
    let (code, v) = cl_json(
        &dir,
        &["plan", "mappings/order-to-invoice.yaml"],
        &NO_SOLVER,
    );
    assert_eq!(code, 0, "{v}");
    let obs: Vec<&str> = v["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_str().unwrap())
        .collect();
    assert!(obs.contains(&"collision:status"), "{v}");
    assert!(
        v["irDigest"].as_str().unwrap().starts_with("sha256:"),
        "{v}"
    );
    assert!(v["profile"]["maxVectorItems"].is_number(), "{v}");
    assert_eq!(stored_results(&dir), 0);
    let (code, text) = cl(&dir, &["plan", "mappings/order-to-invoice.yaml"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("collision:status") && text.contains("no solver"),
        "{text}"
    );
}

#[test]
fn doctor_reports_platform_memory_disk_and_capabilities() {
    let dir = example("status-collision", "doctor");
    let (code, v) = cl_json(&dir, &["doctor"], &[]);
    let names: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for n in [
        "compiler",
        "platform",
        "solver",
        "wasm-runtime",
        "python",
        "project",
        "profile",
        "memory",
        "store",
        "disk",
        "capabilities",
        "network",
        "model-provider",
    ] {
        assert!(names.contains(&n), "{n} missing: {v}");
    }
    let platform = v
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "platform")
        .unwrap();
    assert!(
        platform["detail"]
            .as_str()
            .unwrap()
            .contains(std::env::consts::ARCH),
        "{platform}"
    );
    let healthy = v
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["ok"] == true || c["required"] != true);
    assert_eq!(code, if healthy { 0 } else { 5 }, "{v}");
    if have_solver() {
        assert!(
            names.contains(&"solver-version") && names.contains(&"solver-smoke"),
            "{v}"
        );
    }
    if have_runtime() {
        assert!(names.contains(&"sandbox"), "{v}");
    }
}

#[test]
fn doctor_fails_without_a_solver_or_a_writable_store() {
    let dir = example("status-collision", "doctor-fail");
    let (code, text) = cl_env(&dir, &["doctor"], &NO_SOLVER);
    assert_eq!(code, 5, "{text}");
    assert!(text.contains("FAIL solver"), "{text}");
    // A store path that is a file cannot be created.
    let cfg = std::fs::read_to_string(dir.join("contractlens.yaml")).unwrap();
    std::fs::write(dir.join("not-a-dir"), b"x").unwrap();
    std::fs::write(
        dir.join("contractlens.yaml"),
        format!("{cfg}store: not-a-dir/store\n"),
    )
    .unwrap();
    let (code, v) = cl_json(&dir, &["doctor"], &[]);
    assert_eq!(code, 5, "{v}");
    let store = v
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "store")
        .unwrap();
    assert_eq!(
        (&store["ok"], &store["required"]),
        (&serde_json::json!(false), &serde_json::json!(true))
    );
}

#[cfg(unix)]
#[test]
fn doctor_flags_a_solver_version_other_than_the_pinned_one() {
    use std::os::unix::fs::PermissionsExt;
    if !have_solver() {
        return;
    }
    let real = contractlens_verify::Solver::from_env().unwrap();
    let contractlens_verify::solver::Backend::Binary(z3) = real.backend else {
        eprintln!("skipping: solver is not a binary");
        return;
    };
    let z3 = which(&z3);
    let dir = example("status-collision", "doctor-pin");
    let fake = dir.join("fake-z3");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'Z3 version 4.12.0 - 64 bit'; exit 0; fi\nexec {z3} \"$@\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let fake = fake.display().to_string();
    let (_, v) = cl_json(&dir, &["doctor"], &[("CONTRACTLENS_SOLVER", fake.as_str())]);
    let pin = v
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "solver-version")
        .unwrap();
    assert_eq!(pin["ok"], false, "{pin}");
    assert!(
        pin["detail"]
            .as_str()
            .unwrap()
            .contains("solver version mismatch"),
        "{pin}"
    );
    let smoke = v
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "solver-smoke")
        .unwrap();
    assert_eq!(smoke["ok"], true, "{smoke}");
}

#[cfg(unix)]
fn which(cmd: &str) -> String {
    if cmd.contains('/') {
        return cmd.to_string();
    }
    let o = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {cmd}"))
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn report_option_writes_the_json_document() {
    let dir = example("status-collision", "report");
    let (code, text) = cl(
        &dir,
        &[
            "--report",
            "reports/plan.json",
            "plan",
            "mappings/order-to-invoice.yaml",
        ],
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("plan for"), "human output unchanged: {text}");
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("reports/plan.json")).unwrap())
            .unwrap();
    assert!(v["obligations"].is_array(), "{v}");
    let (code, _) = cl(
        &dir,
        &[
            "--report",
            "reports/err.json",
            "check",
            "mappings/missing.yaml",
        ],
    );
    assert_eq!(code, 2);
    let e: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("reports/err.json")).unwrap())
            .unwrap();
    assert_eq!(e["error"]["code"], "INVALID_INPUT", "{e}");
}

#[test]
fn mapping_suggest_model_is_refused_offline() {
    let dir = example("status-collision", "suggest");
    let (code, text) = cl(&dir, &["mapping", "suggest", "--help"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("offline"), "{text}");
    let (code, text) = cl(
        &dir,
        &[
            "mapping", "suggest", "--source", "a", "--target", "b", "--model",
        ],
    );
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("POLICY_DENIED"), "{text}");
}

/// Commands named in a backticked list: `bundle export/verify/replay` names three.
fn commands_in(text: &str) -> Vec<Vec<String>> {
    let mut out = vec![];
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 0 {
            continue;
        }
        let words: Vec<&str> = part.split_whitespace().collect();
        let Some(first) = words.first() else { continue };
        if !first.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
            continue;
        }
        match words.get(1) {
            Some(sub) if sub.chars().all(|c| c.is_ascii_lowercase() || c == '/') => {
                for s in sub.split('/') {
                    out.push(vec![first.to_string(), s.to_string()]);
                }
            }
            _ => out.push(vec![first.to_string()]),
        }
    }
    out
}

#[test]
fn every_documented_command_exists() {
    let readme = std::fs::read_to_string(repo().join("README.md")).unwrap();
    let row = readme
        .lines()
        .find(|l| l.starts_with("| CLI |"))
        .expect("README CLI row");
    let mut cmds = commands_in(row.split('|').nth(3).expect("notes column"));
    let doc = std::fs::read_to_string(repo().join("docs/cli.md")).unwrap();
    for l in doc.lines().filter(|l| l.starts_with("| `")) {
        cmds.extend(commands_in(l.split('|').nth(1).unwrap_or("")));
    }
    assert!(cmds.len() > 15, "{cmds:?}");
    let dir = std::env::temp_dir();
    for c in &cmds {
        let mut args: Vec<&str> = c.iter().map(String::as_str).collect();
        args.push("--help");
        let (code, text) = cl(&dir, &args);
        assert_eq!(
            code,
            0,
            "documented command `{}` does not exist: {text}",
            c.join(" ")
        );
    }
}
