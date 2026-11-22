//! ContractLensBench runner: verifies every labelled case and checks the release criteria
//! of §12 (no false PROVED, every counterexample interpreter-validated, holdout resolution).
//!
//! `contractlens-bench <cases-dir> [--out results-dir] [--baseline]`
use contractlens_engine::project::Project;
use contractlens_engine::{VerifyOptions, check, drift_check, solver, verify_irs};
use contractlens_verify::Profile;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.first().map(PathBuf::from) else {
        eprintln!("usage: contractlens-bench <cases-dir> [--out DIR] [--baseline]");
        std::process::exit(2)
    };
    let out = args
        .iter()
        .position(|a| a == "--out")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join("../results"));
    let baseline = args.iter().any(|a| a == "--baseline");
    let solver = solver();
    if solver.is_none() {
        eprintln!("no solver configured (CONTRACTLENS_SOLVER); refusing to report a benchmark");
        std::process::exit(5)
    }
    let index: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("index.json")).expect("index.json"))
            .expect("index");
    let mut rows = vec![];
    let started = Instant::now();
    for entry in &index {
        let id = entry["id"].as_str().expect("id");
        let row = run_case(&dir.join(id), solver.as_ref(), baseline);
        println!(
            "{:<34} {:<22} {:<5} {}",
            id,
            entry["category"].as_str().unwrap_or(""),
            if row["pass"] == json!(true) {
                "ok"
            } else {
                "FAIL"
            },
            row["observed"]
        );
        rows.push(row);
    }
    let total = rows.len();
    let pass = rows.iter().filter(|r| r["pass"] == json!(true)).count();
    let false_proved: Vec<&Value> = rows
        .iter()
        .filter(|r| r["falseProved"] == json!(true))
        .collect();
    let cx: usize = rows
        .iter()
        .map(|r| r["counterexamples"].as_u64().unwrap_or(0) as usize)
        .sum();
    let cx_valid: usize = rows
        .iter()
        .map(|r| r["validatedCounterexamples"].as_u64().unwrap_or(0) as usize)
        .sum();
    let holdout: Vec<&Value> = rows
        .iter()
        .filter(|r| r["holdout"] == json!(true) && r["category"] != "unsupported_empty")
        .collect();
    let resolved = holdout
        .iter()
        .filter(|r| r["resolved"] == json!(true))
        .count();
    let unknown_cases = rows
        .iter()
        .filter(|r| r["observed"]["verdict"] == "inconclusive")
        .count();
    let base_cx = rows
        .iter()
        .filter(|r| r["category"] == "counterexample")
        .filter(|r| r["baseline"]["found"] == json!(true))
        .count();
    let summary = json!({
        "cases": total, "labelAgreement": pass, "falseProved": false_proved.len(),
        "counterexamples": cx, "validatedCounterexamples": cx_valid,
        "holdoutEligible": holdout.len(), "holdoutResolved": resolved,
        "holdoutResolvedRate": if holdout.is_empty() { 0.0 } else { resolved as f64 / holdout.len() as f64 },
        "inconclusiveCases": unknown_cases, "wallSeconds": started.elapsed().as_secs_f64(),
        "solver": solver.as_ref().map(|s| &s.info), "profile": Profile::default(),
        "baselinePropertyTestsOnly": if baseline { json!({"counterexampleCasesFound": base_cx, "of": 35}) } else { Value::Null },
        "aiSuggestions": "not run: the model provider is off by default and the benchmark is offline",
    });
    std::fs::create_dir_all(&out).expect("out dir");
    std::fs::write(
        out.join("results.json"),
        serde_json::to_string_pretty(&json!({"summary": summary, "cases": rows})).expect("json"),
    )
    .expect("write");
    let mut md = String::from("# ContractLensBench results\n\n");
    md.push_str(&format!(
        "| metric | value |\n|---|---|\n| cases | {total} |\n| label agreement | {pass}/{total} |\n| false PROVED | {} |\n| validated counterexamples | {cx_valid}/{cx} |\n| holdout resolved (eligible) | {resolved}/{} |\n| inconclusive cases | {unknown_cases} |\n| wall time | {:.1} s |\n",
        false_proved.len(),
        holdout.len(),
        started.elapsed().as_secs_f64()
    ));
    if baseline {
        md.push_str(&format!(
            "| property tests only: counterexample cases found | {base_cx}/35 |\n"
        ));
    }
    std::fs::write(out.join("results.md"), md).expect("write");
    println!(
        "\n{}",
        serde_json::to_string_pretty(&summary).expect("json")
    );
    let ok = false_proved.is_empty()
        && cx == cx_valid
        && (holdout.is_empty() || resolved * 10 >= holdout.len() * 9)
        && pass == total;
    std::process::exit(if ok { 0 } else { 3 })
}

fn run_case(dir: &Path, solver: Option<&contractlens_verify::Solver>, baseline: bool) -> Value {
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("case.json")).expect("case.json"))
            .expect("case");
    let expect = &meta["expect"];
    let mut row = json!({"id": meta["id"], "category": meta["category"], "holdout": meta["holdout"], "expect": expect, "pass": false});
    let project = match Project::open(&dir.join("contractlens.yaml")) {
        Ok(p) => p,
        Err(e) => {
            row["observed"] = json!({"error": e.message});
            return row;
        }
    };
    let mappings: Vec<PathBuf> = meta["mappings"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| dir.join(m.as_str().unwrap_or("")))
                .collect()
        })
        .unwrap_or_default();
    let checked: Vec<_> = mappings.iter().map(|m| check(&project, m)).collect();
    if expect.get("check").is_some() {
        let failed = checked
            .iter()
            .any(|c| c.as_ref().map(|c| c.ir.is_none()).unwrap_or(true));
        row["observed"] = json!({"check": if failed { "error" } else { "ok" }});
        row["pass"] = json!(failed);
        row["resolved"] = json!(failed);
        return row;
    }
    let mut irs = vec![];
    for c in &checked {
        match c.as_ref().map_err(|e| e.message.clone()).and_then(|c| {
            c.ir()
                .cloned()
                .map_err(|e| format!("{}: {:?}", e.message, c.diagnostics))
        }) {
            Ok(ir) => irs.push(ir),
            Err(e) => {
                row["observed"] = json!({"error": e});
                return row;
            }
        }
    }
    if meta["kind"] == "drift" {
        let old = project.import_file(
            &dir.join(meta["drift"]["old"].as_str().unwrap_or("")),
            None,
            false,
        );
        let new = project.import_file(
            &dir.join(meta["drift"]["new"].as_str().unwrap_or("")),
            None,
            false,
        );
        let (Ok(old), Ok(new)) = (old, new) else {
            row["observed"] = json!({"error": "schema import failed"});
            return row;
        };
        let r = drift_check(&old, &new, irs.first());
        row["observed"] = json!({"exit": r.exit, "affected": r.affected});
        row["pass"] = json!(json!(r.exit) == expect["exit"]);
        row["resolved"] = row["pass"].clone();
        return row;
    }
    let opts = VerifyOptions {
        profile: project.profile(),
        samples: 2000,
        keep_smt: false,
    };
    let rep = verify_irs(solver, &irs, &opts);
    let rv = serde_json::to_value(&rep).expect("report");
    let statuses: serde_json::Map<String, Value> = rv["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| {
            (
                o["id"].as_str().unwrap_or("").to_string(),
                o["status"].clone(),
            )
        })
        .collect();
    let mut pass = json!(rep.verdict) == expect["verdict"];
    let mut false_proved = expect["verdict"] != "verified" && rep.verdict == "verified";
    for (k, want) in expect["obligations"].as_object().into_iter().flatten() {
        let got = statuses.get(k).cloned().unwrap_or(Value::Null);
        if &got != want {
            pass = false;
        }
        if got == "PROVED" && want != "PROVED" {
            false_proved = true;
        }
    }
    let cx = rv["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["status"] == "COUNTEREXAMPLE")
        .count();
    let cx_valid = rv["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["status"] == "COUNTEREXAMPLE" && o["witness"]["validated"] == json!(true))
        .count();
    row["observed"] = json!({"verdict": rep.verdict, "obligations": statuses});
    row["pass"] = json!(pass);
    row["falseProved"] = json!(false_proved);
    row["counterexamples"] = json!(cx);
    row["validatedCounterexamples"] = json!(cx_valid);
    row["resolved"] = json!(rep.verdict == "verified" || cx_valid > 0);
    if baseline {
        let base = verify_irs(None, &irs, &opts);
        let found = base.results.iter().any(|o| {
            o.empirical
                .as_ref()
                .is_some_and(|e| format!("{:?}", e.status) == "TestedFail")
        });
        row["baseline"] = json!({"found": found});
    }
    row
}
