//! ContractLensBench runner: verifies every labelled case and checks the release criteria
//! of §12 (no false PROVED, every counterexample interpreter-validated, holdout resolution).
//!
//! `contractlens-bench <cases-dir> [--out results-dir] [--baseline]`
//!
//! `--baseline` adds the comparisons of §12 over the same cases: (a) field rename plus schema
//! validation, (b) property tests without a solver and (d) suggestions off and on, the latter
//! with a scripted local provider (a harness check, not a model-quality result).
//!
//! Artifact modes (CL-FR-29, CL-NFR-10):
//! `contractlens-bench --runtime-parity <examples-dir|cases-dir>... [--out DIR] [--max N]`
//! replays a generated corpus through the WASM host, the generated Python package and the
//! generated JS package for every mapping and reports `runtimeParity` per backend (exit 3 below
//! 100%, which fails the release gate);
//! `contractlens-bench --compile <examples-dir> [--out DIR]` times cold/warm compiles and the
//! self-test per mapping into `compile.json` with hardware, versions and the 10 s threshold.
use contractlens_engine::project::Project;
use contractlens_engine::{VerifyOptions, check, drift_check, solver, verify_irs};
use contractlens_verify::Profile;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[path = "bench/baselines.rs"]
mod baselines;

/// Group of a case without the prefix of the schema-format cases (`formats_valid` -> `valid`).
fn group(row: &Value) -> &str {
    let c = row["category"].as_str().unwrap_or("");
    c.strip_prefix("formats_").unwrap_or(c)
}

/// Cases and label agreement per schema format; cases without `formats` are JSON Schema only.
fn by_format(rows: &[Value]) -> Value {
    let mut out: std::collections::BTreeMap<String, (u64, u64)> = Default::default();
    for r in rows {
        let fs: Vec<String> = r["formats"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| f.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_else(|| vec!["jsonschema".into()]);
        for f in fs {
            let e = out.entry(f).or_default();
            e.0 += 1;
            e.1 += u64::from(r["pass"] == json!(true));
        }
    }
    json!(
        out.into_iter()
            .map(|(f, (n, ok))| (f, json!({"cases": n, "labelAgreement": ok})))
            .collect::<serde_json::Map<_, _>>()
    )
}

/// What the baselines find in the counterexample groups, and what only the verifier finds there.
fn compare_baselines(rows: &[Value]) -> Value {
    let cx: Vec<&Value> = rows
        .iter()
        .filter(|r| group(r) == "counterexample")
        .collect();
    let valid: Vec<&Value> = rows.iter().filter(|r| group(r) == "valid").collect();
    let verifier = |r: &Value| r["validatedCounterexamples"].as_u64() > Some(0);
    let tests = |r: &Value| r["baseline"]["found"] == json!(true);
    // A rename finds a defect only where the mapping is a rename; elsewhere an invalid record
    // shows that a conversion is missing.
    let expressible = |r: &Value| r["renameOnly"]["expressible"] == json!(true);
    let invalid = |r: &Value| r["renameOnly"]["invalid"].as_u64() > Some(0);
    let rename = |r: &Value| expressible(r) && invalid(r);
    let count = |xs: &[&Value], f: &dyn Fn(&Value) -> bool| xs.iter().filter(|r| f(r)).count();
    let seconds = |k: &str| {
        rows.iter()
            .filter_map(|r| r[k]["seconds"].as_f64())
            .sum::<f64>()
    };
    json!({
        "counterexampleCases": cx.len(), "validCases": valid.len(),
        "renameAndSchemaValidation": {
            "counterexampleCasesFound": count(&cx, &rename),
            "counterexampleCasesAccepted": count(&cx, &|r| !invalid(r)),
            "counterexampleCasesNotExpressible": count(&cx, &|r| !expressible(r)),
            "validCasesAccepted": count(&valid, &|r| expressible(r) && !invalid(r)),
            "validCasesNotExpressible": count(&valid, &|r| !expressible(r)),
            "seconds": seconds("renameOnly"),
        },
        "propertyTestsOnly": {"counterexampleCasesFound": count(&cx, &tests), "seconds": seconds("baseline")},
        "verifier": {
            "counterexampleCasesFound": count(&cx, &verifier),
            "notFoundByRename": count(&cx, &|r| verifier(r) && !rename(r)),
            "notFoundByPropertyTests": count(&cx, &|r| verifier(r) && !tests(r)),
            "validCasesProved": count(&valid, &|r| r["observed"]["verdict"] == "verified"),
            "solverSeconds": rows.iter().filter_map(|r| r["solverMs"].as_u64()).sum::<u64>() as f64 / 1000.0,
        },
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--runtime-parity") {
        std::process::exit(artifact_bench::runtime_parity(&args));
    }
    if args.iter().any(|a| a == "--compile") {
        std::process::exit(artifact_bench::compile_timing(&args));
    }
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
        .filter(|r| r["holdout"] == json!(true) && group(r) != "unsupported_empty")
        .collect();
    let resolved = holdout
        .iter()
        .filter(|r| r["resolved"] == json!(true))
        .count();
    let unknown_cases = rows
        .iter()
        .filter(|r| r["observed"]["verdict"] == "inconclusive")
        .count();
    let provider = baselines::ScriptedProvider;
    let (comparison, suggestions) = if baseline {
        (
            compare_baselines(&rows),
            baselines::summarize_suggestions(&rows, &provider),
        )
    } else {
        (Value::Null, Value::Null)
    };
    let summary = json!({
        "cases": total, "labelAgreement": pass, "falseProved": false_proved.len(),
        "counterexamples": cx, "validatedCounterexamples": cx_valid,
        "holdoutEligible": holdout.len(), "holdoutResolved": resolved,
        "holdoutResolvedRate": if holdout.is_empty() { 0.0 } else { resolved as f64 / holdout.len() as f64 },
        "inconclusiveCases": unknown_cases, "wallSeconds": started.elapsed().as_secs_f64(),
        "solver": solver.as_ref().map(|s| &s.info), "profile": Profile::default(),
        "formats": by_format(&rows), "samples": SAMPLES,
        "baselines": comparison, "suggestionHarness": suggestions,
        "aiSuggestions": "model quality is not measured: the model provider is off by default and the benchmark is offline",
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
        let (c, a, v) = (
            &comparison,
            &comparison["renameAndSchemaValidation"],
            &comparison["verifier"],
        );
        let of = &c["counterexampleCases"];
        md.push_str(&format!(
            "\n## Baselines\n\nSame cases, schemas and {SAMPLES} samples; only the verifier uses the solver.\n\n| approach | counterexample cases found | valid cases accepted |\n|---|---|---|\n| field rename + schema validation | {}/{of} | {}/{} |\n| property tests only | {}/{of} | not proved |\n| typed SMT verifier | {}/{of} | {}/{} proved |\n\n",
            a["counterexampleCasesFound"], a["validCasesAccepted"], c["validCases"],
            c["propertyTestsOnly"]["counterexampleCasesFound"],
            v["counterexampleCasesFound"], v["validCasesProved"], c["validCases"],
        ));
        md.push_str(&format!(
            "A rename cannot express {} of the counterexample and {} of the valid mappings.\n\n## Suggestion harness check\n\nScripted local provider (`{}`), no model: this checks the off/on comparison and says nothing about the quality of AI suggestions.\n\n| | off | on |\n|---|---|---|\n",
            a["counterexampleCasesNotExpressible"], a["validCasesNotExpressible"],
            suggestions["provider"].as_str().unwrap_or(""),
        ));
        for (label, key) in [
            ("cases", "cases"),
            ("drafts that type-check", "draftsTypeCheck"),
            ("drafts verified", "draftsVerified"),
            (
                "entries to edit to reach the reference mapping",
                "editsToReference",
            ),
            ("provider candidates rejected", "providerRejected"),
            ("provider calls", "providerCalls"),
        ] {
            md.push_str(&format!(
                "| {label} | {} | {} |\n",
                suggestions["off"][key], suggestions["on"][key]
            ));
        }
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

/// Random inputs per case for the property tests and the rename baseline.
const SAMPLES: usize = 2000;

fn run_case(dir: &Path, solver: Option<&contractlens_verify::Solver>, baseline: bool) -> Value {
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("case.json")).expect("case.json"))
            .expect("case");
    let expect = &meta["expect"];
    let mut row = json!({"id": meta["id"], "category": meta["category"], "holdout": meta["holdout"], "expect": expect, "pass": false});
    if meta["formats"].is_array() {
        row["formats"] = meta["formats"].clone();
    }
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
        samples: SAMPLES,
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
    row["solverMs"] = json!(rep.results.iter().map(|o| o.elapsed_ms).sum::<u64>());
    if baseline {
        let started = Instant::now();
        let base = verify_irs(None, &irs, &opts);
        let found = base.results.iter().any(|o| {
            o.empirical
                .as_ref()
                .is_some_and(|e| format!("{:?}", e.status) == "TestedFail")
        });
        row["baseline"] = json!({"found": found, "seconds": started.elapsed().as_secs_f64()});
        row["renameOnly"] = baselines::rename_only(&irs, SAMPLES);
        if group(&row) == "valid"
            && let Some(Ok(c)) = checked.first()
        {
            row["suggestions"] =
                baselines::suggestions(c, solver, &opts, &baselines::ScriptedProvider);
        }
    }
    row
}

mod artifact_bench {
    use contractlens_core::ir::TransformIr;
    use contractlens_engine::project::Project;
    use contractlens_engine::{
        DIFFERENTIAL_SEED, check, compile_artifacts, legal_samples, run_tests,
    };

    fn with_corpus(inputs: Vec<Value>) -> contractlens_compile::ArtifactOptions {
        contractlens_compile::ArtifactOptions {
            corpus_inputs: inputs,
            ..Default::default()
        }
    }
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    fn positional(args: &[String]) -> Vec<PathBuf> {
        let mut out = vec![];
        let mut skip = false;
        for a in args {
            if skip {
                skip = false;
                continue;
            }
            if a == "--out" || a == "--max" {
                skip = true;
                continue;
            }
            if !a.starts_with("--") {
                out.push(PathBuf::from(a));
            }
        }
        out
    }

    fn opt(args: &[String], name: &str) -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    }

    /// (label, project, mapping path) for every mapping of an examples dir or a bench cases dir.
    fn mappings(dirs: &[PathBuf]) -> Vec<(String, PathBuf, PathBuf)> {
        let mut out = vec![];
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(d) else {
                continue;
            };
            let mut subs: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
            subs.sort();
            for sub in subs
                .into_iter()
                .filter(|p| p.join("contractlens.yaml").is_file())
            {
                let name = sub
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let mut maps = vec![];
                if let Ok(meta) = std::fs::read_to_string(sub.join("case.json"))
                    && let Ok(v) = serde_json::from_str::<Value>(&meta)
                {
                    for m in v["mappings"].as_array().into_iter().flatten() {
                        maps.push(sub.join(m.as_str().unwrap_or("")));
                    }
                } else if let Ok(rd) = std::fs::read_dir(sub.join("mappings")) {
                    let mut ms: Vec<PathBuf> = rd
                        .filter_map(|e| e.ok().map(|e| e.path()))
                        .filter(|p| p.extension().is_some_and(|e| e == "yaml"))
                        .collect();
                    ms.sort();
                    maps.extend(ms);
                }
                for m in maps {
                    let label = format!(
                        "{name}/{}",
                        m.file_name().unwrap_or_default().to_string_lossy()
                    );
                    out.push((label, sub.join("contractlens.yaml"), m));
                }
            }
        }
        out
    }

    fn load(project: &Path, mapping: &Path) -> Option<(String, TransformIr)> {
        let p = Project::open(project).ok()?;
        let c = check(&p, mapping).ok()?;
        let ir = c.ir().ok()?.clone();
        Some((c.name(), ir))
    }

    /// Run one generated package's own corpus test and parse "<lang> parity: N cases, M mismatches".
    fn package_test(dir: &Path, lang: &str) -> Value {
        let (cmd, args): (&str, Vec<&str>) = match lang {
            "python" => ("python3", vec!["-m", "unittest", "discover", "-s", "tests"]),
            _ => ("node", vec!["--test", "test/"]),
        };
        let out = match std::process::Command::new(cmd)
            .args(&args)
            .current_dir(dir)
            .output()
        {
            Ok(o) => o,
            Err(e) => return json!({"ran": false, "reason": format!("{cmd}: {e}")}),
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let tag = if lang == "python" {
            "python parity: "
        } else {
            "ts parity: "
        };
        let Some(line) = text.lines().find_map(|l| l.split(tag).nth(1)) else {
            return json!({"ran": false, "reason": text.lines().rev().take(5).collect::<Vec<_>>().join(" | ")});
        };
        let nums: Vec<u64> = line
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|x| x.parse().ok())
            .collect();
        json!({"ran": true, "cases": nums.first().copied().unwrap_or(0), "mismatches": nums.get(1).copied().unwrap_or(0), "passed": out.status.success()})
    }

    pub fn runtime_parity(args: &[String]) -> i32 {
        let dirs = positional(args);
        let out = opt(args, "--out")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("bench/results"));
        let max: usize = opt(args, "--max")
            .and_then(|m| m.parse().ok())
            .unwrap_or(usize::MAX);
        let rt = match contractlens_compile::runtime::load() {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("runtime parity needs the WASM runtime: {e}");
                return 5;
            }
        };
        let work = std::env::temp_dir().join(format!("cl-parity-{}", std::process::id()));
        let mut rows = vec![];
        let mut totals = json!({"wasm": [0u64, 0u64], "python": [0u64, 0u64], "ts": [0u64, 0u64]});
        let mut not_run: Vec<String> = vec![];
        for (label, project, mapping) in mappings(&dirs).into_iter().take(max) {
            let Some((name, ir)) = load(&project, &mapping) else {
                rows.push(json!({"mapping": label, "skipped": "does not check"}));
                continue;
            };
            let t = match run_tests(&ir, &[], 100, &[]) {
                Ok(t) => t,
                Err(e) => {
                    rows.push(json!({"mapping": label, "skipped": e.message}));
                    continue;
                }
            };
            let mut row = json!({"mapping": label, "wasm": {"cases": t.differential_cases, "mismatches": t.differential_mismatches.len()}});
            totals["wasm"][0] =
                json!(totals["wasm"][0].as_u64().unwrap() + t.differential_cases as u64);
            totals["wasm"][1] =
                json!(totals["wasm"][1].as_u64().unwrap() + t.differential_mismatches.len() as u64);
            let opts = with_corpus(legal_samples(&ir, DIFFERENTIAL_SEED, 40));
            let files = match contractlens_compile::artifacts_with(&ir, &rt, &name, &opts) {
                Ok(f) => f,
                Err(e) => {
                    row["skipped"] = json!(e.to_string());
                    rows.push(row);
                    continue;
                }
            };
            let dir = work.join(label.replace('/', "_"));
            for (p, b) in &files {
                let f = dir.join(p);
                let _ = std::fs::create_dir_all(f.parent().unwrap());
                let _ = std::fs::write(f, b);
            }
            for (lang, sub) in [("python", "python"), ("ts", "ts")] {
                let r = package_test(&dir.join(sub), lang);
                if r["ran"] == json!(true) {
                    totals[lang][0] =
                        json!(totals[lang][0].as_u64().unwrap() + r["cases"].as_u64().unwrap_or(0));
                    totals[lang][1] = json!(
                        totals[lang][1].as_u64().unwrap()
                            + r["mismatches"].as_u64().unwrap_or(0)
                            + u64::from(r["passed"] != json!(true) && r["mismatches"] == json!(0))
                    );
                } else {
                    not_run.push(format!(
                        "{label} ({lang}): {}",
                        r["reason"].as_str().unwrap_or("")
                    ));
                }
                row[lang] = r;
            }
            println!("{label:<52} {}", row);
            rows.push(row);
        }
        let _ = std::fs::remove_dir_all(&work);
        let rate = |b: &str| {
            let (c, m) = (
                totals[b][0].as_u64().unwrap(),
                totals[b][1].as_u64().unwrap(),
            );
            if c == 0 {
                Value::Null
            } else {
                json!((c - m.min(c)) as f64 / c as f64)
            }
        };
        let parity = json!({"wasm": rate("wasm"), "python": rate("python"), "ts": rate("ts")});
        let summary = json!({"runtimeParity": parity, "totals": totals, "notRun": not_run,
            "compiler": contractlens_core::COMPILER_VERSION, "semantics": contractlens_core::SEMANTICS_VERSION,
            "runtimeDigest": contractlens_core::digest::sha256(&rt), "seed": DIFFERENTIAL_SEED});
        let _ = std::fs::create_dir_all(&out);
        let _ = std::fs::write(
            out.join("runtime-parity.json"),
            serde_json::to_string_pretty(&json!({"summary": summary, "mappings": rows}))
                .expect("json"),
        );
        println!(
            "\n{}",
            serde_json::to_string_pretty(&summary).expect("json")
        );
        let full = ["wasm", "python", "ts"]
            .iter()
            .all(|b| parity[b] == json!(1.0));
        if full && not_run.is_empty() { 0 } else { 3 }
    }

    fn hardware() -> Value {
        let cpu = std::fs::read_to_string("/proc/cpuinfo").ok().and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|s| s.trim().to_string())
        });
        let mem = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("MemTotal"))
                .map(|l| l.split_whitespace().nth(1).unwrap_or("").to_string() + " kB")
        });
        json!({"os": std::env::consts::OS, "arch": std::env::consts::ARCH, "cpu": cpu, "memory": mem,
            "parallelism": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)})
    }

    pub fn compile_timing(args: &[String]) -> i32 {
        let dirs = positional(args);
        let dirs = if dirs.is_empty() {
            vec![PathBuf::from("examples")]
        } else {
            dirs
        };
        let out = opt(args, "--out")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("bench/results"));
        let reference = std::env::var("CONTRACTLENS_REFERENCE_PLATFORM").is_ok_and(|v| v == "1");
        const THRESHOLD_S: f64 = 10.0;
        let mut rows = vec![];
        let mut worst: f64 = 0.0;
        for (label, project, mapping) in mappings(&dirs) {
            let Some((name, ir)) = load(&project, &mapping) else {
                rows.push(json!({"mapping": label, "skipped": "does not check"}));
                continue;
            };
            let opts = with_corpus(legal_samples(&ir, DIFFERENTIAL_SEED, 40));
            let timed = || -> Result<(f64, f64), String> {
                let t0 = Instant::now();
                compile_artifacts(&ir, &name, &opts).map_err(|e| e.message)?;
                let t1 = Instant::now();
                let t = run_tests(&ir, &[], 200, &[]).map_err(|e| e.message)?;
                if !t.differential_mismatches.is_empty() {
                    return Err(format!(
                        "{} self-test mismatches",
                        t.differential_mismatches.len()
                    ));
                }
                Ok(((t1 - t0).as_secs_f64(), t1.elapsed().as_secs_f64()))
            };
            let row = match (timed(), timed()) {
                (Ok((c_cold, s_cold)), Ok((c_warm, s_warm))) => {
                    worst = worst.max(c_cold + s_cold);
                    json!({"mapping": label, "coldSeconds": c_cold + s_cold, "warmSeconds": c_warm + s_warm,
                        "selfTestColdSeconds": s_cold, "selfTestWarmSeconds": s_warm,
                        "withinThreshold": c_cold + s_cold <= THRESHOLD_S})
                }
                (Err(e), _) | (_, Err(e)) => json!({"mapping": label, "error": e}),
            };
            println!("{label:<52} {row}");
            rows.push(row);
        }
        let failed = rows
            .iter()
            .any(|r| r["withinThreshold"] == json!(false) || r.get("error").is_some());
        let summary = json!({"thresholdSeconds": THRESHOLD_S, "worstColdSeconds": worst,
            "referencePlatform": reference,
            "nfr10": if reference { "assessed on the reference platform" } else { "not assessed: not a reference-platform run (set CONTRACTLENS_REFERENCE_PLATFORM=1 only on the reference hardware)" },
            "hardware": hardware(), "compiler": contractlens_core::COMPILER_VERSION,
            "semantics": contractlens_core::SEMANTICS_VERSION, "abi": contractlens_compile::abi::ABI_VERSION,
            "profile": if cfg!(debug_assertions) { "debug" } else { "release" }});
        let _ = std::fs::create_dir_all(&out);
        let _ = std::fs::write(
            out.join("compile.json"),
            serde_json::to_string_pretty(&json!({"summary": summary, "mappings": rows}))
                .expect("json"),
        );
        println!(
            "\n{}",
            serde_json::to_string_pretty(&summary).expect("json")
        );
        if failed { 3 } else { 0 }
    }
}
