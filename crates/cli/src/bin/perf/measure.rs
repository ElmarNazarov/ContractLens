//! In-process measurements: parse/check (CL-NFR-07), compile (CL-NFR-10) and the native and WASM
//! record transforms (CL-NFR-11). Raw samples go to `engine.json`; the report judges them.
use crate::fixtures::{self, Fixtures, SEED};
use contractlens_compile::host::{Artifact, Limits};
use contractlens_compile::{ArtifactOptions, runtime};
use contractlens_core::interp::forward_json;
use contractlens_core::ir::TransformIr;
use contractlens_engine::project::Project;
use contractlens_engine::{
    DIFFERENTIAL_SEED, VerifyOptions, check, compile_artifacts, legal_samples, run_tests, solver,
    verify_irs, write_files,
};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

/// Threads of the batch transform: the reference machine's 8 vCPU, or fewer if there are fewer.
const MAX_THREADS: usize = 8;
/// Differential self-test inputs per compile (as in `contractlens-bench --compile`).
const SELF_TEST_SAMPLES: usize = 200;

/// How much to measure.
struct Effort {
    warmup: usize,
    checks: usize,
    verifies: usize,
    compiles: usize,
    /// Distinct records the transforms cycle through.
    pool: usize,
    native_batch: usize,
    wasm_batch: usize,
    batches: usize,
}

const FULL: Effort = Effort {
    warmup: 10,
    checks: 200,
    verifies: 20,
    compiles: 20,
    pool: 2000,
    native_batch: 50_000,
    wasm_batch: 4000,
    batches: 50,
};
/// Only proves that every part runs.
const SMOKE: Effort = Effort {
    warmup: 1,
    checks: 3,
    verifies: 1,
    compiles: 1,
    pool: 50,
    native_batch: 200,
    wasm_batch: 20,
    batches: 3,
};

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Run `f` `warmup` times unrecorded, then `n` times, and return the milliseconds of each call.
fn timed(
    warmup: usize,
    n: usize,
    mut f: impl FnMut() -> Result<(), String>,
) -> Result<Vec<f64>, String> {
    for _ in 0..warmup {
        f()?;
    }
    (0..n)
        .map(|_| {
            let t = Instant::now();
            f()?;
            Ok(ms(t))
        })
        .collect()
}

fn load_ir(project: &Project, mapping: &Path) -> Result<TransformIr, String> {
    let c = check(project, mapping).map_err(|e| format!("{}: {:?}", e.message, e.diagnostics))?;
    c.ir.ok_or_else(|| format!("{}: {:?}", mapping.display(), c.diagnostics))
}

/// CL-NFR-07: everything `contractlens check` does in process: read and parse the mapping, import
/// both schemas, type-check and build the IR (with a synthesized inverse in bijective mode).
fn check_times(f: &Fixtures, e: &Effort) -> Result<Value, String> {
    let project = Project::open(&f.project).map_err(|e| e.message)?;
    let run = |mapping: &Path| {
        timed(e.warmup, e.checks, || {
            std::hint::black_box(load_ir(&project, mapping)?);
            Ok(())
        })
    };
    Ok(
        json!({"mappingNodes": 1000, "schemaNodes": 1000, "warmup": e.warmup,
        "modesMs": {"preserve_selected": run(&f.wide)?, "bijective": run(&f.wide_bijective)?}}),
    )
}

/// The solver is measured separately from parse/check (CL-NFR-07): full verification of the
/// 20-field mapping.
fn verify_times(ir: &TransformIr, e: &Effort) -> Result<Value, String> {
    let Some(s) = solver() else {
        return Ok(json!({"notRun": "no solver configured (CONTRACTLENS_SOLVER)"}));
    };
    let o = VerifyOptions {
        profile: Default::default(),
        samples: 2000,
        keep_smt: false,
    };
    let mut verdict = String::new();
    let t = timed(1, e.verifies, || {
        verdict = verify_irs(Some(&s), std::slice::from_ref(ir), &o).verdict;
        Ok(())
    })?;
    Ok(json!({"ms": t, "verdict": verdict, "solver": s.info}))
}

/// One compile of all targets plus the differential self-test, which loads the module.
fn compile_once(ir: &TransformIr) -> Result<f64, String> {
    let t = Instant::now();
    let opts = ArtifactOptions {
        corpus_inputs: legal_samples(ir, DIFFERENTIAL_SEED, 40),
        ..Default::default()
    };
    compile_artifacts(ir, "perf", &opts).map_err(|e| e.message)?;
    let r = run_tests(ir, &[], SELF_TEST_SAMPLES, &[]).map_err(|e| e.message)?;
    if r.differential_cases == 0 || !r.differential_mismatches.is_empty() {
        return Err(format!(
            "self-test: {} cases, {} mismatches",
            r.differential_cases,
            r.differential_mismatches.len()
        ));
    }
    Ok(ms(t))
}

/// The child process of [`compile_times`]: check and compile with nothing cached in the process,
/// then compile again with the compiled module cached.
pub fn compile_child(project: &Path, mapping: &Path) -> Result<Value, String> {
    let t = Instant::now();
    let p = Project::open(project).map_err(|e| e.message)?;
    let ir = load_ir(&p, mapping)?;
    let checked = ms(t);
    let cold = checked + compile_once(&ir)?;
    Ok(json!({"coldMs": cold, "cachedMs": compile_once(&ir)?}))
}

/// CL-NFR-10: every cold sample is a new process.
fn compile_times(f: &Fixtures, e: &Effort) -> Result<Value, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (mut cold, mut cached) = (vec![], vec![]);
    for _ in 0..e.compiles {
        let o = Command::new(&exe)
            .arg("compile-child")
            .args([&f.project, &f.record])
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(String::from_utf8_lossy(&o.stderr).into_owned());
        }
        let v: Value = serde_json::from_slice(&o.stdout).map_err(|e| e.to_string())?;
        cold.push(v["coldMs"].clone());
        cached.push(v["cachedMs"].clone());
    }
    Ok(json!({"coldMs": cold, "cachedMs": cached, "selfTestSamples": SELF_TEST_SAMPLES}))
}

/// Records per second of batches of about `batch` records split over `threads`, one value per
/// batch.
fn batches(
    records: &[String],
    threads: usize,
    batch: usize,
    e: &Effort,
    f: &(impl Fn(&[u8]) -> Result<Vec<u8>, String> + Sync),
) -> Result<Value, String> {
    let per = batch.div_ceil(threads);
    let worker = |w: usize| -> Result<(), String> {
        for i in 0..per {
            let r = &records[(w * per + i) % records.len()];
            std::hint::black_box(f(r.as_bytes())?);
        }
        Ok(())
    };
    let one = || -> Result<f64, String> {
        let t = Instant::now();
        std::thread::scope(|s| {
            let worker = &worker;
            let handles: Vec<_> = (0..threads).map(|w| s.spawn(move || worker(w))).collect();
            handles.into_iter().try_for_each(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("a worker thread panicked".into()))
            })
        })?;
        Ok((per * threads) as f64 / t.elapsed().as_secs_f64())
    };
    for _ in 0..e.warmup.div_ceil(2) {
        one()?;
    }
    let rates: Vec<f64> = (0..e.batches).map(|_| one()).collect::<Result<_, _>>()?;
    Ok(json!({"threads": threads, "batchRecords": per * threads, "recordsPerSecond": rates}))
}

/// CL-NFR-11, native and WASM: JSON bytes in, domain guard, transform, target validation, JSON
/// bytes out.
fn transform_rates(ir: &TransformIr, records: &[String], e: &Effort) -> Result<Value, String> {
    let wasm = runtime::patch(&runtime::load()?, ir).map_err(|e| e.to_string())?;
    let art = Artifact::load(&wasm, &Limits::default()).map_err(|e| e.to_string())?;
    let native = |b: &[u8]| -> Result<Vec<u8>, String> {
        let v: Value = serde_json::from_slice(b).map_err(|e| e.to_string())?;
        let out = forward_json(ir, &v).map_err(|e| format!("{e:?}"))?;
        serde_json::to_vec(&out).map_err(|e| e.to_string())
    };
    let guest = |b: &[u8]| -> Result<Vec<u8>, String> {
        let out = art.forward_bytes(b).map_err(|e| e.to_string())?;
        let ok = out.get("ok").ok_or_else(|| out.to_string())?;
        serde_json::to_vec(ok).map_err(|e| e.to_string())
    };
    // A fast wrong answer is not a result: both backends agree before either is timed.
    for r in records.iter().take(50) {
        if native(r.as_bytes())? != guest(r.as_bytes())? {
            return Err("native and WASM results differ".into());
        }
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_THREADS);
    Ok(json!({
        "native": batches(records, threads, e.native_batch, e, &native)?,
        "nativeSingleThread": batches(records, 1, e.native_batch / threads, e, &native)?,
        "wasm": batches(records, threads, e.wasm_batch, e, &guest)?,
        "wasmSingleThread": batches(records, 1, e.wasm_batch / threads, e, &guest)?,
    }))
}

/// Run every in-process part, and leave the generated packages and records for the wrapper
/// drivers under `work`.
pub fn run(work: &Path, smoke: bool) -> Result<Value, String> {
    let e = if smoke { &SMOKE } else { &FULL };
    let f = fixtures::write_project(&work.join("project"), SEED).map_err(|e| e.to_string())?;
    let project = Project::open(&f.project).map_err(|e| e.message)?;
    let ir = load_ir(&project, &f.record)?;
    let records = fixtures::records(SEED, e.pool, false);
    let compiled = compile_artifacts(&ir, "perf", &Default::default()).map_err(|e| e.message)?;
    write_files(&work.join("artifacts"), &compiled.files).map_err(|e| e.message)?;
    for (name, r) in [
        ("records.jsonl", &records),
        ("records-js.jsonl", &fixtures::records(SEED, e.pool, true)),
    ] {
        std::fs::write(work.join(name), r.join("\n")).map_err(|e| e.to_string())?;
    }
    eprintln!("perf: parse/check");
    let check = check_times(&f, e)?;
    eprintln!("perf: verification");
    let verify = verify_times(&ir, e)?;
    eprintln!("perf: compile");
    let compile = compile_times(&f, e)?;
    eprintln!("perf: transforms");
    let transform = transform_rates(&ir, &records, e)?;
    Ok(
        json!({"seed": SEED, "recordBytes": fixtures::RECORD_BYTES, "recordFields": fixtures::RECORD_FIELDS,
        "check": check, "verify": verify, "compile": compile, "transform": transform}),
    )
}
