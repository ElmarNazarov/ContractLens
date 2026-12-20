//! Judges the measured samples against the targets of spec §5 and renders `results.json` and
//! `results.md`. A target is only labelled certified on the spec's reference machine, quiet
//! before and after, with full sample counts; no option skips that check. Binaries built with
//! anything but the repository's own profiles give no results at all, except in a smoke run.
use crate::machine::QUIET_BUSY;
use crate::stats::{MIN_SAMPLES, Summary, summarize};
use serde_json::{Map, Value, json};

const CHECK_P95_MS: f64 = 1000.0;
const COMPILE_P95_MS: f64 = 10_000.0;
const NATIVE_RECORDS_PER_S: f64 = 10_000.0;
const API_P95_MS: f64 = 500.0;
const API_CLIENTS: u64 = 50;
const API_JOBS: u64 = 20;
const RPO_S: f64 = 15.0 * 60.0;
const RTO_S: f64 = 2.0 * 3600.0;

/// The measured parts; a part that did not run is null.
#[derive(Default)]
pub struct Parts {
    pub smoke: bool,
    pub machine: Value,
    pub before: Value,
    pub after: Value,
    pub engine: Value,
    pub python: Value,
    pub typescript: Value,
    pub api: Value,
    pub restore: Value,
    pub backup_interval_s: Option<f64>,
}

fn samples(v: &Value) -> Option<Vec<f64>> {
    v.as_array()?.iter().map(Value::as_f64).collect()
}

fn summary(v: &Value) -> Option<Summary> {
    summarize(&samples(v)?)
}

fn to_json(s: &Option<Summary>) -> Value {
    s.as_ref().map_or(Value::Null, Summary::to_json)
}

fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// Why the build of a machine description was not the repository's: the settings cargo used
/// differ from Cargo.toml, or are unknown.
pub fn profile_overrides(machine: &Value) -> Vec<String> {
    ["release", "wasm"]
        .iter()
        .filter(|k| machine["buildProfile"][**k]["overridden"] != json!(false))
        .map(|k| {
            let p = &machine["buildProfile"][*k];
            format!(
                "the {k} profile was overridden or is unknown: built with {}, the repository has {}",
                p["effective"], p["repository"]
            )
        })
        .collect()
}

/// Outcome for one requirement. `pass` is None when there is no valid measurement to judge.
struct Judged {
    measured: Value,
    shown: String,
    pass: Option<bool>,
}

fn not_measured(why: &str) -> Judged {
    Judged {
        measured: Value::Null,
        shown: why.into(),
        pass: None,
    }
}

/// A percentile verdict needs enough samples; with fewer there is no verdict.
fn judge(s: &Summary, ok: bool) -> Option<bool> {
    (s.n >= MIN_SAMPLES).then_some(ok)
}

fn check(p: &Parts) -> Judged {
    let modes = &p.engine["check"]["modesMs"];
    let (a, b) = (
        summary(&modes["preserve_selected"]),
        summary(&modes["bijective"]),
    );
    let (Some(x), Some(y)) = (&a, &b) else {
        return not_measured("not measured");
    };
    Judged {
        shown: format!(
            "p95 {:.1} ms (preserve_selected), {:.1} ms (bijective, with inverse)",
            x.p95, y.p95
        ),
        pass: judge(x, x.p95 <= CHECK_P95_MS)
            .zip(judge(y, y.p95 <= CHECK_P95_MS))
            .map(|(a, b)| a && b),
        measured: json!({"preserveSelectedMs": to_json(&a), "bijectiveMs": to_json(&b)}),
    }
}

fn compile(p: &Parts) -> Judged {
    let c = &p.engine["compile"];
    let (cold, cached) = (summary(&c["coldMs"]), summary(&c["cachedMs"]));
    let (Some(x), Some(y)) = (&cold, &cached) else {
        return not_measured("not measured");
    };
    Judged {
        shown: format!("cold p95 {:.0} ms, cached p95 {:.0} ms", x.p95, y.p95),
        pass: judge(x, x.p95 <= COMPILE_P95_MS),
        measured: json!({"coldMs": to_json(&cold), "cachedMs": to_json(&cached)}),
    }
}

fn throughput(p: &Parts) -> Judged {
    let t = &p.engine["transform"];
    let Some(x) = summary(&t["native"]["recordsPerSecond"]) else {
        return not_measured("not measured");
    };
    // The spec requires the WASM and wrapper metrics to be published along with the native one.
    let mut shown = format!("native p5 {:.0}/s, p50 {:.0}/s", x.p5, x.p50);
    let mut complete = true;
    for (name, v) in [
        ("WASM", &t["wasm"]),
        ("Python", &p.python),
        ("TypeScript", &p.typescript),
    ] {
        match summary(&v["recordsPerSecond"]) {
            Some(s) => shown.push_str(&format!("; {name} p50 {:.0}/s", s.p50)),
            None => {
                complete = false;
                shown.push_str(&format!("; {name} not measured"));
            }
        }
    }
    let row = |v: &Value| {
        json!({"threads": v["threads"], "recordsPerSecond": to_json(&summary(&v["recordsPerSecond"])),
            "callMs": to_json(&summary(&v["callMs"]))})
    };
    Judged {
        shown,
        pass: judge(&x, x.p5 >= NATIVE_RECORDS_PER_S).filter(|_| complete),
        measured: json!({"native": row(&t["native"]), "nativeSingleThread": row(&t["nativeSingleThread"]),
            "wasm": row(&t["wasm"]), "wasmSingleThread": row(&t["wasmSingleThread"]),
            "python": row(&p.python), "typescript": row(&p.typescript)}),
    }
}

fn api(p: &Parts) -> Judged {
    let a = &p.api;
    let mut all = vec![];
    let mut by_endpoint = Map::new();
    for (name, v) in a["latenciesMs"].as_object().into_iter().flatten() {
        let Some(v) = samples(v) else {
            return not_measured("latency samples are not numbers");
        };
        by_endpoint.insert(name.clone(), to_json(&summarize(&v)));
        all.extend(v);
    }
    let s = summarize(&all);
    let Some(x) = &s else {
        return not_measured("not measured");
    };
    let rounds = &a["rounds"];
    let every = |f: &dyn Fn(&Value) -> bool| items(rounds).next().is_some() && items(rounds).all(f);
    let count = |k: &str| every(&|r| r[k].as_u64() == Some(API_JOBS));
    let fair = every(&|r| r["fair"] == json!(true));
    let finished = count("admitted") && count("succeeded");
    let errors = a["errors"].as_u64();
    let ok = x.p95 <= API_P95_MS && errors == Some(0) && finished && fair;
    Judged {
        shown: format!(
            "p95 {:.1} ms over {} requests, {} errors; {}, {}",
            x.p95,
            x.n,
            errors.map_or("unknown".into(), |e| e.to_string()),
            if finished {
                "all jobs admitted and finished"
            } else {
                "jobs refused or not finished"
            },
            if fair { "queue fair" } else { "queue not fair" }
        ),
        // Without the load the spec names there is nothing to judge.
        pass: judge(x, ok)
            .filter(|_| a["clients"].as_u64() == Some(API_CLIENTS) && count("submitted")),
        measured: json!({"latencyMs": to_json(&s), "byEndpointMs": by_endpoint, "errors": errors, "rounds": rounds,
            "clients": a["clients"], "backend": a["backend"], "deployment": a["deployment"]}),
    }
}

/// RPO and RTO from the report of a restore drill. The drill measures `backupSeconds` and
/// `restoreSeconds`; with the interval between scheduled backups the worst-case RPO is the
/// interval plus one backup. A drill that failed its own checks never passes.
fn restore(p: &Parts) -> Judged {
    let r = &p.restore;
    if r.is_null() {
        return not_measured("no restore drill report given (PERF_RESTORE_REPORT)");
    }
    let secs = |k: &str| r[k].as_f64().filter(|x| x.is_finite() && *x >= 0.0);
    let rto = secs("rtoSeconds").or(secs("restoreSeconds"));
    let worst_case = p.backup_interval_s.zip(secs("backupSeconds"));
    let rpo = secs("rpoSeconds").or(worst_case.map(|(interval, backup)| interval + backup));
    let valid = ["ok", "jobsMatch", "bundleReplayValid"]
        .iter()
        .all(|k| r[*k] == json!(true));
    let show = |x: Option<f64>, missing: &str| x.map_or(missing.into(), |x| format!("{x:.0} s"));
    Judged {
        shown: format!(
            "RPO {}, RTO {}, {}",
            show(rpo, "not recorded (set PERF_BACKUP_INTERVAL_S)"),
            show(rto, "not recorded"),
            if valid {
                "restored state and proof replay valid"
            } else {
                "restored state or proof replay not valid"
            }
        ),
        pass: rpo.zip(rto).map(|(a, b)| valid && a <= RPO_S && b <= RTO_S),
        measured: json!({"rpoSeconds": rpo, "rtoSeconds": rto, "backupIntervalSeconds": p.backup_interval_s,
            "valid": valid, "drill": r["drill"], "startedAt": r["startedAt"], "casObjects": r["casObjects"]}),
    }
}

/// Requirement, target, judge, and why a result cannot be certified even on the reference machine.
type Target = (
    &'static str,
    &'static str,
    fn(&Parts) -> Judged,
    Option<&'static str>,
);

const TARGETS: [Target; 5] = [
    (
        "CL-NFR-07",
        "parse/check p95 <= 1 s on a 1000-node mapping",
        check,
        None,
    ),
    (
        "CL-NFR-10",
        "compile of a small mapping <= 10 s, cold and cached reported (judged on the cold p95)",
        compile,
        None,
    ),
    (
        "CL-NFR-11",
        "native batch >= 10,000 records/s (1 KiB, 20 fields, exact decimals; judged on the p5 batch), WASM and wrappers published separately",
        throughput,
        None,
    ),
    (
        "CL-NFR-15",
        "API metadata p95 <= 500 ms with 50 concurrent clients while 20 admitted small verification jobs run, fair queue",
        api,
        Some(
            "the spec asks for the cluster reference deployment, which this harness cannot verify",
        ),
    ),
    (
        "CL-NFR-21",
        "backup RPO <= 15 min and restore RTO <= 2 h, with proof metadata replayed",
        restore,
        Some("the restore drill ran separately; this harness cannot verify the machine it ran on"),
    ),
];

/// Reasons this run cannot be certified; empty only on a quiet reference machine.
fn blockers(p: &Parts) -> Vec<String> {
    let mut why = vec![];
    if p.smoke {
        why.push("smoke run: the few samples only prove that the harness works".to_string());
    }
    let reference = &p.machine["reference"];
    if reference["matches"] != json!(true) {
        let d: Vec<&str> = items(&reference["differences"])
            .filter_map(Value::as_str)
            .collect();
        why.push(format!(
            "not the reference machine (8 vCPU, 32 GiB): {}",
            if d.is_empty() {
                "machine unknown".into()
            } else {
                d.join(", ")
            }
        ));
    }
    why.extend(profile_overrides(&p.machine));
    for (when, l) in [("before", &p.before), ("after", &p.after)] {
        match l["busyCpuShare"].as_f64() {
            Some(b) if b <= QUIET_BUSY => {}
            Some(b) => why.push(format!(
                "{:.0}% of the CPU was in use {when} the measurements",
                b * 100.0
            )),
            None => why.push(format!("CPU use {when} the measurements is unknown")),
        }
    }
    why
}

/// The results document, or why there must be none.
pub fn evaluate(p: &Parts) -> Result<Value, String> {
    let overrides = profile_overrides(&p.machine);
    if !p.smoke && !overrides.is_empty() {
        return Err(format!("no results written: {}", overrides.join("; ")));
    }
    let why = blockers(p);
    let targets: Vec<Value> = TARGETS
        .iter()
        .map(|(id, target, judge, limit)| {
            let j = judge(p);
            let verdict = match j.pass {
                _ if p.smoke => "not judged (smoke)",
                Some(true) => "pass",
                Some(false) => "fail",
                None => "not measured",
            };
            let mut reasons = why.clone();
            reasons.extend(limit.map(String::from));
            json!({"id": id, "target": target, "verdict": verdict, "measured": j.measured, "summary": j.shown,
                "certified": verdict == "pass" && reasons.is_empty(), "notCertifiableBecause": reasons})
        })
        .collect();
    let e = &p.engine;
    Ok(json!({
        "format": "contractlens.perf/v1", "mode": if p.smoke { "smoke" } else { "full" },
        "notCertifiableBecause": why,
        "machine": p.machine, "load": {"before": p.before, "after": p.after},
        "inputs": {"seed": e["seed"], "recordBytes": e["recordBytes"], "recordFields": e["recordFields"]},
        "targets": targets,
        "verification": {"note": "solver time, measured separately from parse/check (no target)",
            "ms": to_json(&summary(&e["verify"]["ms"])), "verdict": e["verify"]["verdict"], "notRun": e["verify"]["notRun"]},
    }))
}

/// 0 when every target passed, 3 when one failed, 4 when one was not measured. A smoke run that
/// got this far succeeded.
pub fn exit_code(r: &Value) -> i32 {
    let has = |v: &str| items(&r["targets"]).any(|t| t["verdict"] == v);
    if has("fail") {
        3
    } else if has("not measured") {
        4
    } else {
        0
    }
}

/// Table cell for a JSON value.
fn cell(v: &Value) -> String {
    match v {
        Value::Null => "unknown".into(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(cell).collect::<Vec<_>>().join(" "),
        v => v.to_string(),
    }
}

/// Keys of the measured series and their names in the table, in order.
const SERIES: [(&str, &str); 5] = [
    ("preserveSelectedMs", "check, preserve_selected (ms)"),
    ("bijectiveMs", "check, bijective (ms)"),
    ("coldMs", "compile, cold (ms)"),
    ("cachedMs", "compile, cached (ms)"),
    ("latencyMs", "API, all endpoints (ms)"),
];
const BACKENDS: [(&str, &str); 6] = [
    ("native", "native"),
    ("nativeSingleThread", "native, 1 thread"),
    ("wasm", "WASM"),
    ("wasmSingleThread", "WASM, 1 thread"),
    ("python", "Python wrapper"),
    ("typescript", "TypeScript wrapper"),
];

pub fn markdown(r: &Value) -> String {
    let mut o = String::from("# Performance results\n\n");
    if r["mode"] == "smoke" {
        o.push_str(
            "**Smoke run. The numbers only show that the harness works; do not quote them.**\n\n",
        );
    }
    if items(&r["notCertifiableBecause"]).next().is_none() {
        o.push_str("Measured on the reference machine of the specification (8 vCPU, 32 GiB).\n\n");
    } else {
        o.push_str("**Not certified.** Pass and fail below hold for this machine only:\n\n");
        for w in items(&r["notCertifiableBecause"]) {
            o.push_str(&format!("- {}\n", cell(w)));
        }
        o.push('\n');
    }
    o.push_str(
        "| Requirement | Target | Measured | Verdict | Certified |\n|---|---|---|---|---|\n",
    );
    for t in items(&r["targets"]) {
        let certified = t["certified"] == json!(true);
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            cell(&t["id"]),
            cell(&t["target"]),
            cell(&t["summary"]),
            cell(&t["verdict"]),
            if certified { "yes" } else { "no" }
        ));
    }
    o.push_str("\n| Series | n | p5 | p50 | p95 | p99 | max |\n|---|---|---|---|---|---|---|\n");
    let mut row = |name: &str, s: &Value| {
        if s.is_object() {
            let cells = ["n", "p5", "p50", "p95", "p99", "max"].map(|k| s[k].to_string());
            o.push_str(&format!("| {name} | {} |\n", cells.join(" | ")));
        }
    };
    for t in items(&r["targets"]) {
        let x = &t["measured"];
        for (k, name) in SERIES {
            row(name, &x[k]);
        }
        for (k, name) in BACKENDS {
            row(&format!("{name} (records/s)"), &x[k]["recordsPerSecond"]);
            row(&format!("{name} (ms per call)"), &x[k]["callMs"]);
        }
        for (k, s) in x["byEndpointMs"].as_object().into_iter().flatten() {
            row(&format!("API {k} (ms)"), s);
        }
    }
    let solver = "verification of the 20-field mapping (ms)";
    row(solver, &r["verification"]["ms"]);
    let (m, load) = (&r["machine"], &r["load"]);
    let limit = |k: &str| match &m["containerLimits"][k] {
        Value::Null => "none".to_string(),
        v => cell(v),
    };
    let both = |k: &str| format!("{} / {}", cell(&load["before"][k]), cell(&load["after"][k]));
    let profile = |k: &str| {
        let p = &m["buildProfile"][k]["effective"];
        format!(
            "opt-level {}, lto {}, codegen-units {}",
            cell(&p["optLevel"]),
            cell(&p["lto"]),
            cell(&p["codegenUnits"])
        )
    };
    let os = [&m["os"], &m["kernel"], &m["arch"]].map(cell).join(", ");
    o.push_str("\n| Machine | |\n|---|---|\n");
    for (k, v) in [
        ("CPU", cell(&m["cpu"])),
        ("vCPU available", cell(&m["vcpus"])),
        ("Host CPUs", cell(&m["hostCpus"])),
        ("Memory available (GiB)", cell(&m["memoryGib"])),
        ("Host memory (GiB)", cell(&m["hostMemoryGib"])),
        ("Container CPU limit", limit("cpus")),
        ("Container memory limit (GiB)", limit("memoryGib")),
        ("OS, kernel, architecture", os),
        ("Load average before / after", both("loadAverage")),
        ("CPU share in use before / after", both("busyCpuShare")),
        ("Release profile", profile("release")),
        ("WASM runtime profile", profile("wasm")),
        ("Input seed", cell(&r["inputs"]["seed"])),
    ] {
        o.push_str(&format!("| {k} | {v} |\n"));
    }
    for (k, v) in m["tools"].as_object().into_iter().flatten() {
        o.push_str(&format!("| {k} | {} |\n", cell(v)));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change to a reference run that should change one verdict.
    type Edit = fn(&mut Parts);

    fn reference_run() -> Parts {
        let quiet = json!({"loadAverage": [0.1, 0.2, 0.3], "busyCpuShare": 0.01});
        let rate = |x: f64| json!({"threads": 8, "recordsPerSecond": vec![x; 50]});
        let built = json!({"overridden": false, "effective": {"optLevel": "3", "lto": "thin", "codegenUnits": "1"}});
        Parts {
            smoke: false,
            machine: json!({"vcpus": 8, "memoryGib": 31.3, "reference": {"matches": true, "differences": []},
                "buildProfile": {"release": built, "wasm": built}, "tools": {"node": "v20"}}),
            before: quiet.clone(),
            after: quiet,
            engine: json!({"seed": 1,
                "check": {"modesMs": {"preserve_selected": vec![10.0; 200], "bijective": vec![20.0; 200]}},
                "compile": {"coldMs": vec![900.0; 20], "cachedMs": vec![90.0; 20]},
                "transform": {"native": rate(50_000.0), "nativeSingleThread": rate(9_000.0),
                    "wasm": rate(3_000.0), "wasmSingleThread": rate(500.0)}}),
            python: rate(400.0),
            typescript: rate(300.0),
            api: json!({"clients": 50, "errors": 0, "backend": "postgres", "deployment": "external",
                "latenciesMs": {"project": vec![5.0; 500], "schema": vec![9.0; 500]},
                "rounds": [{"submitted": 20, "admitted": 20, "succeeded": 20, "fair": true}]}),
            restore: json!({"ok": true, "bundleReplayValid": true, "jobsMatch": true,
                "backupSeconds": 20.0, "restoreSeconds": 95.5}),
            backup_interval_s: Some(600.0),
        }
    }

    fn edited(edit: Edit) -> Value {
        let mut p = reference_run();
        edit(&mut p);
        evaluate(&p).unwrap()
    }

    fn target<'a>(r: &'a Value, id: &str) -> &'a Value {
        items(&r["targets"]).find(|t| t["id"] == id).unwrap()
    }

    #[test]
    fn a_quiet_reference_run_certifies_only_what_it_can_verify() {
        let r = edited(|_| {});
        assert_eq!(exit_code(&r), 0);
        for (id, certified) in [
            ("CL-NFR-07", true),
            ("CL-NFR-10", true),
            ("CL-NFR-11", true),
            ("CL-NFR-15", false),
            ("CL-NFR-21", false),
        ] {
            assert_eq!(target(&r, id)["verdict"], "pass", "{id}");
            assert_eq!(target(&r, id)["certified"], json!(certified), "{id}");
        }
        let drill = &target(&r, "CL-NFR-21")["measured"];
        assert_eq!(drill["rpoSeconds"], json!(620.0));
        let md = markdown(&r);
        assert!(md.contains("Measured on the reference machine"));
        assert!(md.contains("opt-level 3, lto thin, codegen-units 1"));
    }

    #[test]
    fn nothing_is_certified_off_the_reference_machine_or_under_load() {
        let cases: [(Edit, &str); 4] = [
            (
                |p| {
                    p.machine["reference"] =
                        json!({"matches": false, "differences": ["9 vCPU instead of 8"]})
                },
                "9 vCPU instead of 8",
            ),
            (|p| p.machine["reference"] = Value::Null, "machine unknown"),
            (
                |p| p.before["busyCpuShare"] = json!(0.6),
                "60% of the CPU was in use before",
            ),
            (
                |p| p.after = Value::Null,
                "CPU use after the measurements is unknown",
            ),
        ];
        for (edit, why) in cases {
            let r = edited(edit);
            assert!(items(&r["targets"]).all(|t| t["certified"] == json!(false)));
            let md = markdown(&r);
            assert!(md.contains("**Not certified.**"), "{md}");
            assert!(md.contains(why) && !md.contains("| yes |"), "{why}: {md}");
        }
    }

    #[test]
    fn an_overridden_profile_gives_no_results_outside_smoke() {
        let edits: [Edit; 3] = [
            |p| p.machine["buildProfile"]["release"]["overridden"] = json!(true),
            |p| p.machine["buildProfile"]["wasm"]["overridden"] = json!(true),
            |p| p.machine = Value::Null,
        ];
        for edit in edits {
            let mut p = reference_run();
            edit(&mut p);
            assert!(evaluate(&p).unwrap_err().contains("no results written"));
            p.smoke = true;
            let r = evaluate(&p).unwrap();
            assert!(
                r["notCertifiableBecause"]
                    .to_string()
                    .contains("overridden")
            );
        }
    }

    #[test]
    fn a_smoke_run_has_no_verdicts() {
        let r = edited(|p| p.smoke = true);
        for t in items(&r["targets"]) {
            assert_eq!(t["verdict"], "not judged (smoke)");
            assert_eq!(t["certified"], json!(false));
        }
        assert_eq!(exit_code(&r), 0);
        assert!(markdown(&r).contains("do not quote them"));
    }

    #[test]
    fn missed_targets_fail() {
        let cases: [(&str, Edit); 12] = [
            // 6% of the samples beyond the limit move the p95 (or p5) beyond it.
            ("CL-NFR-07", |p| {
                p.engine["check"]["modesMs"]["bijective"] =
                    json!([vec![5.0; 94], vec![1000.5; 6]].concat())
            }),
            ("CL-NFR-10", |p| {
                p.engine["compile"]["coldMs"] = json!(vec![10_001.0; 20])
            }),
            ("CL-NFR-11", |p| {
                p.engine["transform"]["native"]["recordsPerSecond"] =
                    json!([vec![50_000.0; 94], vec![9_999.0; 6]].concat())
            }),
            ("CL-NFR-15", |p| {
                p.api["latenciesMs"]["schema"] = json!(vec![501.0; 500])
            }),
            ("CL-NFR-15", |p| p.api["errors"] = json!(1)),
            ("CL-NFR-15", |p| p.api["rounds"][0]["admitted"] = json!(19)),
            ("CL-NFR-15", |p| p.api["rounds"][0]["succeeded"] = json!(19)),
            ("CL-NFR-15", |p| p.api["rounds"][0]["fair"] = json!(false)),
            ("CL-NFR-21", |p| p.backup_interval_s = Some(900.0)),
            ("CL-NFR-21", |p| p.restore["restoreSeconds"] = json!(7201)),
            ("CL-NFR-21", |p| {
                p.restore["bundleReplayValid"] = json!(false)
            }),
            ("CL-NFR-21", |p| p.restore["ok"] = json!(false)),
        ];
        for (i, (id, edit)) in cases.into_iter().enumerate() {
            let r = edited(edit);
            assert_eq!(target(&r, id)["verdict"], "fail", "case {i}");
            assert_eq!(exit_code(&r), 3, "case {i}");
        }
    }

    #[test]
    fn missing_or_thin_measurements_are_not_a_pass() {
        let cases: [(&str, Edit); 9] = [
            ("CL-NFR-07", |p| p.engine = Value::Null),
            ("CL-NFR-07", |p| {
                p.engine["check"]["modesMs"]["bijective"] = json!(vec![1.0; 19])
            }),
            ("CL-NFR-10", |p| p.engine["compile"]["cachedMs"] = json!([])),
            ("CL-NFR-11", |p| p.typescript = Value::Null),
            ("CL-NFR-15", |p| p.api = Value::Null),
            ("CL-NFR-15", |p| p.api["clients"] = json!(10)),
            ("CL-NFR-15", |p| p.api["rounds"] = json!([])),
            ("CL-NFR-21", |p| p.restore = Value::Null),
            ("CL-NFR-21", |p| p.backup_interval_s = None),
        ];
        for (i, (id, edit)) in cases.into_iter().enumerate() {
            let r = edited(edit);
            assert_eq!(target(&r, id)["verdict"], "not measured", "case {i}");
            assert_eq!(exit_code(&r), 4, "case {i}");
        }
    }
}
