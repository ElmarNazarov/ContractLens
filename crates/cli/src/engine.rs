//! The check → verify → compile → bundle pipeline, gate, drift and replay.
use crate::project::{Project, parse_config, read_text};
use crate::store::{self, ResultMeta, Stored};
use crate::{Failure, Res, exit};
use contractlens_compile::{bundle, host, runtime};
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::{MappingSpec, parse_mapping};
use contractlens_core::interp::{backward_json, forward_json};
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::SchemaIr;
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::canonical_json;
use contractlens_import::drift::{self, Impact, SchemaDiff};
use contractlens_verify::sample::{Gen, Rng};
use contractlens_verify::{Profile, Report, Solver, SolverInfo, Status, Verifier};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub struct Checked {
    pub path: PathBuf,
    pub spec_text: String,
    pub spec: MappingSpec,
    pub source: SchemaIr,
    pub target: SchemaIr,
    pub ir: Option<TransformIr>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Checked {
    pub fn ir(&self) -> Res<&TransformIr> {
        self.ir.as_ref().ok_or_else(|| {
            Failure::invalid(format!("{} does not type-check", self.path.display()))
                .with_diags(self.diagnostics.clone())
        })
    }
    pub fn name(&self) -> String {
        self.spec.name.clone().unwrap_or_else(|| {
            self.path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "mapping".into())
        })
    }
}

/// Parse and type-check a mapping file against its resolved schemas.
pub fn check(project: &Project, path: &Path) -> Res<Checked> {
    let text = read_text(path)?;
    let (spec, _) = parse_mapping(&text, &Limits::for_mappings()).map_err(|d| {
        Failure::invalid(format!("{} is not a valid mapping", path.display())).with_diags(d)
    })?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let source = project.resolve_schema(spec.source.schema(), spec.source.format(), &dir)?;
    let target = project.resolve_schema(spec.target.schema(), spec.target.format(), &dir)?;
    let (ir, mut diagnostics) = compile(&CompileInput {
        spec: &spec,
        source: &source,
        target: &target,
    });
    diagnostics.extend(
        source
            .diagnostics
            .iter()
            .filter(|d| d.severity != Severity::Info)
            .cloned(),
    );
    diagnostics.extend(
        target
            .diagnostics
            .iter()
            .filter(|d| d.severity != Severity::Info)
            .cloned(),
    );
    Ok(Checked {
        path: path.to_path_buf(),
        spec_text: text,
        spec,
        source,
        target,
        ir,
        diagnostics,
    })
}

/// The solver configured by `CONTRACTLENS_SOLVER`, or None (obligations become UNKNOWN).
pub fn solver() -> Option<Solver> {
    Solver::from_env().ok()
}

#[derive(Clone, Debug)]
pub struct VerifyOptions {
    pub profile: Profile,
    pub samples: usize,
    pub keep_smt: bool,
}

pub fn verify_irs(solver: Option<&Solver>, irs: &[TransformIr], o: &VerifyOptions) -> Report {
    verify_irs_cancellable(solver, irs, o, None)
}

/// [`verify_irs`] with cooperative cancellation, checked before each obligation (cancelled
/// obligations are UNKNOWN, never PROVED).
pub fn verify_irs_cancellable(
    solver: Option<&Solver>,
    irs: &[TransformIr],
    o: &VerifyOptions,
    cancel: Option<Arc<AtomicBool>>,
) -> Report {
    let mut v = Verifier::new(solver);
    v.profile = o.profile.clone();
    v.samples = o.samples;
    v.keep_smt = o.keep_smt;
    v.cancel = cancel;
    v.verify_chain(irs)
}

pub fn verdict_exit(verdict: &str) -> u8 {
    match verdict {
        "verified" => exit::OK,
        "rejected" => exit::VIOLATION,
        _ => exit::INCONCLUSIVE,
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn rel(project: &Project, p: &Path) -> String {
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    abs.strip_prefix(&project.root)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| abs.to_string_lossy().to_string())
}

/// Verify one mapping or a chain and persist the result.
pub fn verify_and_store(
    project: &Project,
    checked: &[Checked],
    name: &str,
    o: &VerifyOptions,
    solver: Option<&Solver>,
) -> Res<Stored> {
    verify_and_store_cancellable(project, checked, name, o, solver, None, None)
        .map(|s| s.expect("not cancelled"))
}

/// [`verify_and_store`] that a signal can cancel: `cancel` is checked between obligations and
/// again, under `store_lock`, before anything is written. A cancelled run stores nothing and
/// returns `Ok(None)`; holding `store_lock` while writing lets a forced exit wait for a write
/// in progress, so the store never holds a partial result.
pub fn verify_and_store_cancellable(
    project: &Project,
    checked: &[Checked],
    name: &str,
    o: &VerifyOptions,
    solver: Option<&Solver>,
    cancel: Option<Arc<AtomicBool>>,
    store_lock: Option<&Mutex<()>>,
) -> Res<Option<Stored>> {
    let irs: Vec<TransformIr> = checked
        .iter()
        .map(|c| c.ir().cloned())
        .collect::<Res<_>>()?;
    let report = verify_irs_cancellable(solver, &irs, o, cancel.clone());
    let cancelled = || cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst));
    if cancelled() {
        return Ok(None);
    }
    let mut s = Stored {
        meta: ResultMeta {
            id: String::new(),
            kind: if irs.len() > 1 {
                "composition".into()
            } else {
                "verification".into()
            },
            name: name.into(),
            created_at: now(),
            mapping_paths: checked.iter().map(|c| rel(project, &c.path)).collect(),
            mapping_digests: checked
                .iter()
                .map(|c| contractlens_core::digest::sha256(c.spec_text.as_bytes()))
                .collect(),
            ir_digests: irs.iter().map(|i| i.digest()).collect(),
            source_schema_digests: checked.iter().map(|c| c.source.digest()).collect(),
            target_schema_digests: checked.iter().map(|c| c.target.digest()).collect(),
            verdict: report.verdict.clone(),
        },
        report,
        irs,
        specs: checked.iter().map(|c| c.spec_text.clone()).collect(),
        schemas: checked
            .iter()
            .map(|c| (c.source.clone(), c.target.clone()))
            .collect(),
    };
    let _guard = store_lock.map(|l| l.lock().unwrap_or_else(|e| e.into_inner()));
    if cancelled() {
        return Ok(None);
    }
    store::save(&project.store_dir(), &mut s)?;
    Ok(Some(s))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Composition {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub stages: Vec<String>,
}

pub fn load_composition(path: &Path) -> Res<Composition> {
    let c: Composition = parse_config(&read_text(path)?, &path.display().to_string())?;
    if c.kind != "Composition" || c.stages.len() < 2 {
        return Err(Failure::invalid(
            "a composition needs kind: Composition and at least two stages",
        ));
    }
    Ok(c)
}

/// Warnings for hand-offs whose schemas differ (the chain obligations still decide).
pub fn handoff_warnings(stages: &[Checked]) -> Vec<String> {
    let mut w = vec![];
    for i in 1..stages.len() {
        if stages[i - 1].target.digest() != stages[i].source.digest() {
            w.push(format!(
                "stage {i}: target schema of {} differs from the source schema of {}; hand-off validity is checked as an obligation",
                stages[i - 1].path.display(),
                stages[i].path.display()
            ));
        }
    }
    w
}

// ---------------------------------------------------------------- artifacts

pub struct Compiled {
    pub files: Vec<(String, Vec<u8>)>,
    pub runtime_digest: String,
}

pub fn compile_artifacts(ir: &TransformIr, name: &str) -> Res<Compiled> {
    let rt = runtime::load().map_err(Failure::infra)?;
    let files = contractlens_compile::artifacts(ir, &rt, name).map_err(Failure::infra)?;
    Ok(Compiled {
        files,
        runtime_digest: contractlens_core::digest::sha256(&rt),
    })
}

pub fn write_files(out: &Path, files: &[(String, Vec<u8>)]) -> Res<()> {
    for (p, b) in files {
        bundle::safe_path(p).map_err(Failure::invalid)?;
        let dst = out.join(p);
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d)
                .map_err(|e| Failure::infra(format!("{}: {e}", d.display())))?;
        }
        std::fs::write(&dst, b).map_err(|e| Failure::infra(format!("{}: {e}", dst.display())))?;
    }
    Ok(())
}

// ---------------------------------------------------------------- testing

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fixture {
    pub name: String,
    pub input: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FixtureFile {
    pub fixtures: Vec<Fixture>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TestReport {
    pub fixtures_passed: usize,
    pub fixtures_failed: Vec<String>,
    pub differential_cases: usize,
    pub differential_mismatches: Vec<serde_json::Value>,
    pub backend: String,
}

fn envelope(r: Result<serde_json::Value, contractlens_core::interp::RtError>) -> serde_json::Value {
    match r {
        Ok(y) => serde_json::json!({"ok": y}),
        Err(e) => serde_json::json!({"error": {"code": e.code, "at": e.at, "message": e.message}}),
    }
}

/// Fixture tests plus a differential test of the WASM artifact against the reference
/// interpreter on generated legal inputs (and witness inputs, if given).
pub fn run_tests(
    ir: &TransformIr,
    fixtures: &[Fixture],
    samples: usize,
    extra_inputs: &[serde_json::Value],
) -> Res<TestReport> {
    let mut rep = TestReport::default();
    let rt = runtime::load();
    let mut art = match &rt {
        Ok(rt) => {
            let wasm = runtime::patch(rt, ir).map_err(Failure::infra)?;
            rep.backend = "wasm+interpreter".into();
            Some(host::Artifact::load(&wasm, &host::Limits::default()).map_err(Failure::infra)?)
        }
        Err(_) => {
            rep.backend = "interpreter".into();
            None
        }
    };
    for f in fixtures {
        let got = envelope(forward_json(ir, &f.input));
        let ok = match (&f.expect, &f.expect_error) {
            (Some(e), _) => got.get("ok").map(canonical_json) == Some(canonical_json(e)),
            (None, Some(code)) => got["error"]["code"] == serde_json::json!(code),
            (None, None) => got.get("ok").is_some(),
        };
        if ok {
            rep.fixtures_passed += 1;
        } else {
            rep.fixtures_failed
                .push(format!("{}: got {}", f.name, canonical_json(&got)));
        }
    }
    if let Some(a) = art.as_mut() {
        let lits: Vec<String> = vec![];
        let mut g = Gen {
            rng: Rng::new(0xC0FFEE),
            literals: &lits,
        };
        let mut inputs: Vec<serde_json::Value> = extra_inputs.to_vec();
        inputs.extend(fixtures.iter().map(|f| f.input.clone()));
        for _ in 0..samples {
            if let Some(x) = g.sample(&ir.source) {
                inputs.push(x.to_json());
            }
        }
        for x in inputs {
            let want = envelope(forward_json(ir, &x));
            let got = a.forward(&x).map_err(Failure::infra)?;
            rep.differential_cases += 1;
            if canonical_json(&got) != canonical_json(&want) {
                rep.differential_mismatches
                    .push(serde_json::json!({"input": x, "interpreter": want, "wasm": got}));
                continue;
            }
            if let (Some(y), Some(_)) = (want.get("ok"), &ir.inverse)
                && ir.complement.is_none()
            {
                let w = envelope(backward_json(ir, y, None));
                let g2 = a.backward(y, None).map_err(Failure::infra)?;
                rep.differential_cases += 1;
                if canonical_json(&w) != canonical_json(&g2) {
                    rep.differential_mismatches
                        .push(serde_json::json!({"target": y, "interpreter": w, "wasm": g2}));
                }
            }
        }
    }
    Ok(rep)
}

// ---------------------------------------------------------------- staleness

/// Why a verification report no longer stands for the toolchain that reads it (§8.5: a proof
/// may be reused only while every relevant version is unchanged): it was produced under a
/// different verifier semantics, by a different compiler, or with a different solver name or
/// version than `solver` (the solver configured now). With no configured solver the solver
/// comparison is skipped, as on the server; the caller reports that separately. A compiler
/// version change counts as stale even when the semantics are unchanged: the conservative
/// choice, shared by the CLI and the server (specs/005-cli/decisions.md). The semantics check
/// is defence in depth: the IR digest already covers the semantics version.
pub fn staleness(report: &Report, solver: Option<&SolverInfo>) -> Option<String> {
    staleness_of(
        &report.semantics,
        &report.compiler,
        report
            .solver
            .as_ref()
            .map(|s| (s.name.as_str(), s.version.as_str())),
        solver,
    )
}

/// [`staleness`] over the recorded fields (for callers holding the report as JSON).
pub fn staleness_of(
    semantics: &str,
    compiler: &str,
    recorded_solver: Option<(&str, &str)>,
    solver: Option<&SolverInfo>,
) -> Option<String> {
    if semantics != contractlens_core::SEMANTICS_VERSION {
        return Some(format!(
            "proved under semantics {semantics} but this toolchain implements {}",
            contractlens_core::SEMANTICS_VERSION
        ));
    }
    if compiler != contractlens_core::COMPILER_VERSION {
        return Some(format!(
            "proved by compiler {compiler} but this toolchain runs {}",
            contractlens_core::COMPILER_VERSION
        ));
    }
    if let (Some((name, version)), Some(s)) = (recorded_solver, solver)
        && (name != s.name || version != s.version)
    {
        return Some(format!(
            "proved with solver {name} {version} but this toolchain uses {} {}",
            s.name, s.version
        ));
    }
    None
}

// ---------------------------------------------------------------- witnesses

/// A witness that may be shown to a user: replayed by the reference interpreter.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShownWitness<'a> {
    pub obligation: &'a str,
    pub kind: &'a str,
    pub status: Status,
    /// `solver` (a COUNTEREXAMPLE's model) or `empirical` (a TESTED_FAIL sample).
    pub source: &'static str,
    pub witness: &'a contractlens_verify::Witness,
}

/// The validated witnesses of a report, one per obligation: the solver witness of a
/// COUNTEREXAMPLE, else the witness of a TESTED_FAIL empirical run. A witness with
/// `validated: false` (an unconfirmed solver candidate) is never returned (AGENTS.md: every
/// counterexample shown was replayed by the interpreter).
pub fn validated_witnesses(report: &Report) -> Vec<ShownWitness<'_>> {
    let mut out = vec![];
    for o in &report.results {
        let pick = match (&o.witness, &o.empirical) {
            (Some(w), _) if o.status == Status::Counterexample && w.validated => {
                Some(("solver", w))
            }
            (_, Some(e)) if e.status == contractlens_verify::EmpiricalStatus::TestedFail => e
                .witness
                .as_ref()
                .filter(|w| w.validated)
                .map(|w| ("empirical", w)),
            _ => None,
        };
        if let Some((source, witness)) = pick {
            out.push(ShownWitness {
                obligation: &o.id,
                kind: &o.kind,
                status: o.status,
                source,
                witness,
            });
        }
    }
    out
}

// ---------------------------------------------------------------- gate

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GateResult {
    pub result_id: String,
    pub verdict: String,
    pub stale: bool,
    pub strict: bool,
    pub passed: bool,
    pub exit: u8,
    pub reasons: Vec<String>,
}

/// CI gate: fails on validated violations; under a strict policy also on UNKNOWN/unsupported
/// obligations and on results that no longer match the current mapping, schemas, semantics,
/// compiler or solver (`solver`: the solver configured now, see [`staleness`]).
pub fn gate(
    project: &Project,
    stored: &Stored,
    strict: bool,
    solver: Option<&SolverInfo>,
) -> GateResult {
    let mut reasons = vec![];
    let mut stale = false;
    if let Some(why) = staleness(&stored.report, solver) {
        stale = true;
        reasons.push(format!("stale proof: {why}"));
    }
    if solver.is_none()
        && let Some(s) = &stored.report.solver
    {
        reasons.push(format!(
            "no solver is configured, so the result's solver ({} {}) was not compared (informational)",
            s.name, s.version
        ));
    }
    for (i, p) in stored.meta.mapping_paths.iter().enumerate() {
        match check(project, &project.root.join(p)) {
            Ok(c) => match &c.ir {
                Some(ir) if ir.digest() == stored.meta.ir_digests[i] => {}
                Some(_) => {
                    stale = true;
                    reasons.push(format!("{p}: mapping or schemas changed since the result was produced (stale proof)"));
                }
                None => {
                    stale = true;
                    reasons.push(format!("{p}: no longer type-checks"));
                }
            },
            Err(e) => {
                stale = true;
                reasons.push(format!("{p}: {e}"));
            }
        }
    }
    let r = &stored.report;
    for o in &r.results {
        match o.status {
            Status::Counterexample | Status::InvalidDomain => {
                reasons.push(format!("{}: {:?}", o.id, o.status))
            }
            Status::Unknown => {
                let emp = o
                    .empirical
                    .as_ref()
                    .map(|e| format!(" (empirical {:?})", e.status))
                    .unwrap_or_default();
                reasons.push(format!(
                    "{}: UNKNOWN{emp}: {}",
                    o.id,
                    o.reason.clone().unwrap_or_default()
                ));
            }
            _ => {}
        }
        if let Some(e) = &o.empirical
            && e.status == contractlens_verify::EmpiricalStatus::TestedFail
        {
            reasons.push(format!("{}: TESTED_FAIL", o.id));
        }
    }
    let violation = r.verdict == "rejected";
    let exit = if violation {
        exit::VIOLATION
    } else if strict && (stale || r.verdict != "verified") {
        exit::INCONCLUSIVE
    } else {
        exit::OK
    };
    GateResult {
        result_id: stored.meta.id.clone(),
        verdict: r.verdict.clone(),
        stale,
        strict,
        passed: exit == exit::OK,
        exit,
        reasons,
    }
}

// ---------------------------------------------------------------- drift

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DriftResult {
    pub diff: SchemaDiff,
    /// Changed paths the given mapping reads or writes.
    pub affected: Vec<String>,
    /// Per affected change: the verification obligations it can invalidate and the mapping
    /// nodes that read or write the changed path (empty without a mapping). Nothing is
    /// re-verified or accepted automatically.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub impacted: Vec<ImpactedObligations>,
    pub exit: u8,
}

/// The obligations of a mapping's verification that one schema change can invalidate.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImpactedObligations {
    pub entity: String,
    pub path: String,
    pub kind: String,
    pub impact: Impact,
    /// `source`, `target` or `source/target`.
    pub role: String,
    pub breaking: bool,
    /// Obligation ids as the verification report names them (`totality`, `target_validity`,
    /// `collision:<path>`, `roundtrip_left`, ...).
    pub obligations: Vec<String>,
    /// Mapping outputs and the IR nodes (`at` pointers into the mapping spec) that read or
    /// write the changed path.
    pub nodes: Vec<ImpactedNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ImpactedNode {
    pub output: String,
    pub at: String,
}

/// The effect of a computed schema diff on one mapping (or on every consumer without one).
#[derive(Clone, Debug, PartialEq)]
pub struct DriftImpact {
    pub affected: Vec<String>,
    pub impacted: Vec<ImpactedObligations>,
    pub exit: u8,
}

/// Severity order of exit codes: OK < INCONCLUSIVE < VIOLATION.
fn worse(a: u8, b: u8) -> u8 {
    let rank = |x: u8| match x {
        exit::OK => 0,
        exit::INCONCLUSIVE => 1,
        _ => 2,
    };
    if rank(b) > rank(a) { b } else { a }
}

/// Effective impact of a schema change for a mapping: narrowing a *target* or widening a
/// *source* can make proved obligations false, so both are breaking for that mapping.
pub fn drift_check(old: &SchemaIr, new: &SchemaIr, ir: Option<&TransformIr>) -> DriftResult {
    let diff = drift::diff(old, new);
    let i = drift_impact(old, &diff, ir);
    DriftResult {
        diff,
        affected: i.affected,
        impacted: i.impacted,
        exit: i.exit,
    }
}

/// [`drift_check`] for a diff computed once (e.g. for every mapping version of a project).
pub fn drift_impact(old: &SchemaIr, diff: &SchemaDiff, ir: Option<&TransformIr>) -> DriftImpact {
    let relevant: Vec<&drift::Change> = diff
        .changes
        .iter()
        .filter(|c| c.impact != Impact::Neutral)
        .collect();
    let mut affected = vec![];
    let mut impacted = vec![];
    let mut worst = exit::OK;
    let touches = |used: &[String], path: &str| {
        let cp = path.replace("[]", "");
        cp.is_empty()
            || used.iter().any(|u| {
                *u == cp || u.starts_with(&format!("{cp}.")) || cp.starts_with(&format!("{u}."))
            })
    };
    match ir {
        None => {
            for c in &relevant {
                affected.push(format!(
                    "{}:{} ({}, {:?})",
                    c.entity, c.path, c.kind, c.impact
                ));
                worst = worse(
                    worst,
                    if c.impact == Impact::Breaking {
                        exit::VIOLATION
                    } else {
                        exit::INCONCLUSIVE
                    },
                );
            }
        }
        Some(ir) => {
            let mut reads: Vec<String> = vec![];
            for o in &ir.outputs {
                reads.extend(o.node.source_paths().into_iter().map(|p| p.join(".")));
            }
            reads.extend(ir.preserve.iter().map(|p| p.path.join(".")));
            let writes: Vec<String> = ir.outputs.iter().map(|o| o.name.clone()).collect();
            let plan = contractlens_verify::obligations::plan(std::slice::from_ref(ir));
            // Entities of the diffed schema that are the mapping's target type; when none matches
            // exactly (e.g. narrowed by target domain rules), or the expansion budget does not
            // allow checking them all, every entity is considered.
            let mut budget = contractlens_import::MAX_TOTAL_EXPANSION;
            let mut all_checked = true;
            let target_entities: Vec<&String> = old
                .entities
                .keys()
                .filter(|n| {
                    if budget == 0 {
                        all_checked = false;
                        return false;
                    }
                    old.resolve_entity_budgeted(Some(n), &mut budget)
                        .ok()
                        .as_ref()
                        == Some(&ir.target)
                })
                .collect();
            let is_target_entity = |e: &str| {
                !all_checked
                    || target_entities.is_empty()
                    || e == drift::SCHEMA_WIDE
                    || target_entities.iter().any(|n| *n == e)
            };
            // The diffed schema's role in this mapping, by digest; unknown provenance means both roles.
            let old_digest = old.digest();
            let (is_src, is_tgt) = match (
                old_digest == ir.source_schema_digest,
                old_digest == ir.target_schema_digest,
            ) {
                (false, false) => (true, true),
                roles => roles,
            };
            for c in &relevant {
                // Record-level target validity: a field every output must now carry (added as
                // required, or made required) or a record that now rejects extra fields
                // invalidates outputs whether or not the mapping writes that path, as long as
                // the enclosing record is produced.
                let record_level = matches!(
                    c.kind.as_str(),
                    "field_added" | "required_changed" | "closedness_changed"
                ) && matches!(c.impact, Impact::Breaking | Impact::Narrowing)
                    && is_target_entity(&c.entity)
                    && {
                        let enclosing = if c.kind == "closedness_changed" {
                            c.path.as_str()
                        } else {
                            c.path.rsplit_once('.').map_or("", |(p, _)| p)
                        };
                        enclosing.replace("[]", "").is_empty() || touches(&writes, enclosing)
                    };
                let as_target = is_tgt && (record_level || touches(&writes, &c.path));
                // A PII change matters to every mapping that stores source values in a
                // complement, whether or not it reads the path.
                let pii_complement = drift::is_pii_change(c) && ir.complement.is_some();
                let as_source = is_src && (touches(&reads, &c.path) || pii_complement);
                if !as_target && !as_source {
                    continue;
                }
                let breaking = c.impact == Impact::Breaking
                    || (as_target && c.impact == Impact::Narrowing)
                    || (as_source && c.impact == Impact::Widening);
                let role = match (as_source, as_target) {
                    (true, true) => "source/target",
                    (true, false) => "source",
                    _ => "target",
                };
                affected.push(format!(
                    "{}:{} ({}, {:?} as {role}{})",
                    c.entity,
                    c.path,
                    c.kind,
                    c.impact,
                    if breaking { ", breaking" } else { "" }
                ));
                let obligations: Vec<String> = plan
                    .iter()
                    .filter(|id| match id.as_str() {
                        "domain_sat" | "totality" => as_source,
                        "target_validity" => as_target,
                        other => match other.strip_prefix("collision:") {
                            Some(p) => as_source && touches(&[p.to_string()], &c.path),
                            // Inverse and lens laws range over both domains.
                            None => true,
                        },
                    })
                    .cloned()
                    .collect();
                let mut nodes = vec![];
                for o in &ir.outputs {
                    if as_target
                        && (record_level || touches(std::slice::from_ref(&o.name), &c.path))
                    {
                        nodes.push(ImpactedNode {
                            output: o.name.clone(),
                            at: o.node.at.clone(),
                        });
                    }
                    if as_source {
                        o.node.walk(&mut |n| {
                            if let contractlens_core::ir::Op::Field { path } = &n.op
                                && touches(&[path.join(".")], &c.path)
                            {
                                let node = ImpactedNode {
                                    output: o.name.clone(),
                                    at: n.at.clone(),
                                };
                                if !nodes.contains(&node) {
                                    nodes.push(node);
                                }
                            }
                        });
                    }
                }
                impacted.push(ImpactedObligations {
                    entity: c.entity.clone(),
                    path: c.path.clone(),
                    kind: c.kind.clone(),
                    impact: c.impact,
                    role: role.into(),
                    breaking,
                    obligations,
                    nodes,
                });
                worst = worse(
                    worst,
                    if breaking {
                        exit::VIOLATION
                    } else {
                        exit::INCONCLUSIVE
                    },
                );
            }
        }
    }
    DriftImpact {
        affected,
        impacted,
        exit: worst,
    }
}

// ---------------------------------------------------------------- bundles

pub fn export_bundle(
    stored: &Stored,
    key: Option<&bundle::SigningKey>,
    solver: Option<&Solver>,
) -> Res<Vec<u8>> {
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let j = |v: &serde_json::Value| {
        let mut b = serde_json::to_vec_pretty(v).expect("json");
        b.push(b'\n');
        b
    };
    let mut report = stored.report.clone();
    for r in report.results.iter_mut() {
        if let Some(smt) = r.smt.take() {
            files.push((
                format!("evidence/smt/{}.smt2", r.id.replace(':', "_")),
                smt.into_bytes(),
            ));
        }
    }
    files.push((
        "evidence/report.json".into(),
        j(&serde_json::to_value(&report).expect("report")),
    ));
    let mut prov = BTreeMap::new();
    for (i, ir) in stored.irs.iter().enumerate() {
        let p = if stored.irs.len() == 1 {
            String::new()
        } else {
            format!("stage{i}/")
        };
        files.push((
            format!("{p}mapping.yaml"),
            stored.specs[i].clone().into_bytes(),
        ));
        files.push((
            format!("{p}ir.json"),
            j(&serde_json::to_value(ir).expect("ir")),
        ));
        files.push((
            format!("{p}schemas/source.json"),
            j(&serde_json::to_value(&stored.schemas[i].0).expect("schema")),
        ));
        files.push((
            format!("{p}schemas/target.json"),
            j(&serde_json::to_value(&stored.schemas[i].1).expect("schema")),
        ));
        prov.insert(
            format!("{p}sourceSchemaDigest"),
            stored.schemas[i].0.digest(),
        );
        prov.insert(
            format!("{p}targetSchemaDigest"),
            stored.schemas[i].1.digest(),
        );
        prov.insert(format!("{p}irDigest"), ir.digest());
    }
    if stored.irs.len() == 1 {
        let c = compile_artifacts(&stored.irs[0], &stored.meta.name)?;
        prov.insert("runtimeDigest".into(), c.runtime_digest);
        for (p, b) in c.files {
            files.push((format!("artifacts/{p}"), b));
        }
    }
    if let Some(s) = report.solver.as_ref().or(solver.map(|s| &s.info)) {
        prov.insert(
            "solver".into(),
            format!("{} {} ({})", s.name, s.version, s.mode),
        );
    }
    prov.insert("resultId".into(), stored.meta.id.clone());
    let readme = format!(
        "# ContractLens bundle: {name}\n\nVerdict: **{v}** (semantics {sem}).\n\nReplay offline with a pinned compiler and solver:\n\n    contractlens bundle verify bundle.zip --trusted team.pub\n    contractlens bundle replay bundle.zip --trusted team.pub\n\nThe verification result applies only to the exact schemas, mapping IR, semantics and\nsolver encoding recorded in `manifest.json`. Witness values are synthetic (solver-generated),\nnever customer samples. No file in this bundle is executed by verification.\n",
        name = stored.meta.name,
        v = report.verdict,
        sem = report.semantics
    );
    files.push(("README.md".into(), readme.into_bytes()));
    let ir_digest = stored.meta.ir_digests.join("+");
    bundle::export(
        bundle::BundleInput {
            name: &stored.meta.name,
            ir_digest: &ir_digest,
            verdict: Some(&report.verdict),
            provenance: prov,
            files,
        },
        key,
    )
    .map_err(Failure::infra)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplayResult {
    pub name: String,
    pub signed_by: Option<String>,
    pub recorded_verdict: String,
    pub replayed_verdict: String,
    pub mismatches: Vec<String>,
    pub exit: u8,
}

/// Re-verify a bundle's IR with the local pinned toolchain and compare obligation statuses.
pub fn replay_bundle(
    zip: &[u8],
    trusted: &[bundle::VerifyingKey],
    require_signature: bool,
    solver: Option<&Solver>,
) -> Res<ReplayResult> {
    let v = bundle::verify(zip, trusted, require_signature)
        .map_err(|e| Failure::new(exit::VIOLATION, "BUNDLE_INVALID", e))?;
    let report: Report = serde_json::from_slice(
        v.file("evidence/report.json")
            .ok_or_else(|| Failure::invalid("bundle has no evidence/report.json"))?,
    )
    .map_err(|e| Failure::invalid(format!("report: {e}")))?;
    let mut irs = vec![];
    let single = v.file("ir.json").is_some();
    for i in 0.. {
        let p = if single {
            "ir.json".to_string()
        } else {
            format!("stage{i}/ir.json")
        };
        match v.file(&p) {
            Some(b) => irs.push(
                serde_json::from_slice::<TransformIr>(b)
                    .map_err(|e| Failure::invalid(format!("{p}: {e}")))?,
            ),
            None => break,
        }
        if single {
            break;
        }
    }
    let digests: Vec<String> = irs.iter().map(|i| i.digest()).collect();
    if digests.join("+") != v.manifest.ir_digest {
        return Err(Failure::new(
            exit::VIOLATION,
            "BUNDLE_INVALID",
            "IR digest does not match the manifest",
        ));
    }
    let o = VerifyOptions {
        profile: report.profile.clone(),
        samples: 500,
        keep_smt: false,
    };
    let again = verify_irs(solver, &irs, &o);
    let mut mismatches = vec![];
    for r in &report.results {
        match again.result(&r.id) {
            Some(x) if x.status == r.status => {}
            Some(x) => mismatches.push(format!(
                "{}: recorded {:?}, replayed {:?}",
                r.id, r.status, x.status
            )),
            None => mismatches.push(format!("{}: not replayed", r.id)),
        }
    }
    let exit = if !mismatches.is_empty() {
        exit::VIOLATION
    } else {
        verdict_exit(&again.verdict)
    };
    Ok(ReplayResult {
        name: v.manifest.name.clone(),
        signed_by: v.signed_by.clone(),
        recorded_verdict: report.verdict,
        replayed_verdict: again.verdict,
        mismatches,
        exit,
    })
}
