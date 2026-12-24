//! The check → verify → compile → bundle pipeline, gate, drift and replay.
use crate::project::{Project, parse_config, read_text};
use crate::store::{self, ResultMeta, Stored};
use crate::{Failure, Res, exit};
use contractlens_compile::{bundle, host, runtime};
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_core::dsl::{MappingSpec, parse_mapping};
use contractlens_core::interp::{backward_json, forward_json};
use contractlens_core::ir::{InvariantIr, TransformIr};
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
    let (spec, parsed) = parse_mapping(&text, &Limits::for_mappings()).map_err(|d| {
        Failure::invalid(format!("{} is not a valid mapping", path.display())).with_diags(d)
    })?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let source = project.resolve_schema(spec.source.schema(), spec.source.format(), &dir)?;
    let target = project.resolve_schema(spec.target.schema(), spec.target.format(), &dir)?;
    let (mut ir, mut diagnostics) = compile(&CompileInput {
        spec: &spec,
        source: &source,
        target: &target,
    });
    // A plugin operation needs the exact plugin the mapping pins, declared and granted here.
    if let Some(i) = &ir {
        let problems = crate::adapters::preflight(i, &project.adapters_for([i])?);
        if !problems.is_empty() {
            diagnostics.extend(problems);
            ir = None;
        }
    }
    contractlens_core::dsl::attach_spans(&parsed, &mut diagnostics);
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
    let _plugins = crate::adapters::serve(project.adapters_for(&irs)?, cancel.clone());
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

/// A patch failure as a CLI/API failure: an IR beyond the artifact capacity is a resource
/// limit of this backend (exit 4), anything else an infrastructure fault.
pub fn patch_failure(e: runtime::PatchError) -> Failure {
    match e {
        runtime::PatchError::TooLarge { .. } => Failure::new(
            exit::INCONCLUSIVE,
            "RESOURCE_LIMIT",
            format!(
                "{e}; the WASM backend cannot embed this mapping (UNSUPPORTED for this target)"
            ),
        ),
        runtime::PatchError::PluginOperation(_) => {
            Failure::new(exit::INCONCLUSIVE, "UNSUPPORTED", e.to_string())
        }
        other => Failure::infra(other.to_string()),
    }
}

/// A sandbox failure of the WASM host: limits are RESOURCE_LIMIT, a module that breaks the
/// ABI or traps is UNSUPPORTED (both exit 4).
pub fn host_failure(e: host::HostError) -> Failure {
    if e.is_limit() {
        Failure::new(exit::INCONCLUSIVE, "RESOURCE_LIMIT", e.to_string())
    } else {
        Failure::new(exit::INCONCLUSIVE, "UNSUPPORTED", e.to_string())
    }
}

pub fn compile_artifacts(
    ir: &TransformIr,
    name: &str,
    opts: &contractlens_compile::ArtifactOptions,
) -> Res<Compiled> {
    let rt = runtime::load().map_err(Failure::infra)?;
    let files = contractlens_compile::artifacts_with(ir, &rt, name, opts).map_err(patch_failure)?;
    Ok(Compiled {
        files,
        runtime_digest: contractlens_core::digest::sha256(&rt),
    })
}

/// Legal synthetic inputs of `ir`'s source type (deterministic for a seed).
pub fn legal_samples(ir: &TransformIr, seed: u64, n: usize) -> Vec<serde_json::Value> {
    let lits: Vec<String> = vec![];
    let mut g = Gen {
        rng: Rng::new(seed),
        literals: &lits,
    };
    (0..n)
        .filter_map(|_| g.sample(&ir.source).map(|x| x.to_json()))
        .collect()
}

/// Witness inputs (source values, missing markers removed) of the stored results for `ir`, to
/// seed differential tests with the cases verification found interesting.
pub fn witness_inputs(project: &Project, ir: &TransformIr) -> Vec<serde_json::Value> {
    let digest = ir.digest();
    let mut out = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for m in store::list(&project.store_dir()) {
        if !m.ir_digests.contains(&digest) {
            continue;
        }
        let Ok(s) = store::load(&project.store_dir(), &m.id) else {
            continue;
        };
        for o in &s.report.results {
            let ws = [
                o.witness.as_ref(),
                o.empirical.as_ref().and_then(|e| e.witness.as_ref()),
            ];
            for w in ws.into_iter().flatten().filter(|w| w.validated) {
                let Some(idx) = witness_source_inputs(&o.kind, w.inputs.len()) else {
                    continue;
                };
                for i in idx {
                    if let Some(x) = strip_missing(&w.inputs[i])
                        && seen.insert(canonical_json(&x))
                    {
                        out.push(x);
                    }
                }
            }
        }
    }
    out
}

/// Remove the `{"$missing": true}` markers of witness JSON: absent fields are left out.
pub fn strip_missing(v: &serde_json::Value) -> Option<serde_json::Value> {
    match v {
        serde_json::Value::Object(m) if m.len() == 1 && m.get("$missing") == Some(&true.into()) => {
            None
        }
        serde_json::Value::Object(m) => Some(serde_json::Value::Object(
            m.iter()
                .filter_map(|(k, x)| strip_missing(x).map(|x| (k.clone(), x)))
                .collect(),
        )),
        serde_json::Value::Array(a) => Some(serde_json::Value::Array(
            a.iter()
                .map(|x| strip_missing(x).unwrap_or(serde_json::Value::Null))
                .collect(),
        )),
        other => Some(other.clone()),
    }
}

/// Indices of a witness's inputs that are source values (the others are target values).
pub fn witness_source_inputs(kind: &str, n: usize) -> Option<Vec<usize>> {
    match kind {
        "totality" | "target_validity" | "collision" | "invariant" | "relation"
        | "roundtrip_left" | "lens_get_put" => Some((0..n).collect()),
        "lens_put_get" => Some(vec![0]),
        // roundtrip_right witnesses are target values; unknown kinds are not guessed.
        _ => None,
    }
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

/// What a fixture checks (CL-FR-24). `forward` (default): the mapping's envelope on `input`;
/// `backward`: the inverse on a target `input` (bijective only); `roundtrip`:
/// backward(forward(input)) == input (bijective only); `lens_put_get`: put(get(input)) ==
/// input and get of that result gives the same view (lens only); `invariant`: forward
/// succeeds (target validation included) on `input`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FixtureKind {
    #[default]
    Forward,
    Backward,
    Roundtrip,
    LensPutGet,
    Invariant,
}

impl FixtureKind {
    pub fn is_forward(&self) -> bool {
        *self == FixtureKind::Forward
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fixture {
    pub name: String,
    #[serde(default, skip_serializing_if = "FixtureKind::is_forward")]
    pub kind: FixtureKind,
    pub input: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_error: Option<String>,
}

/// Fixture file format written by `fixtures export` / `fixtures generate`.
pub const FIXTURES_FORMAT: &str = "contractlens.io/v1 Fixtures";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FixtureFile {
    /// Format tag ([`FIXTURES_FORMAT`]); absent in files written before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// IR digest of the mapping whose behaviour the expectations pin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_ir_digest: Option<String>,
    /// `verified` result of that IR when the file was written (None: --allow-unverified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_result: Option<String>,
    pub fixtures: Vec<Fixture>,
}

/// Parsed fixture file plus warnings (old comment-only files carry the pinned digest only in
/// a `# pinned-mapping: ... (IR sha256:...` comment).
pub fn load_fixture_file(text: &str, origin: &str) -> Res<(FixtureFile, Vec<String>)> {
    let mut f: FixtureFile = parse_config(text, origin)?;
    let mut warnings = vec![];
    if f.format.is_none() {
        warnings.push(format!(
            "{origin}: old fixture format without `format`/`pinnedIrDigest` fields; regenerate it with `contractlens fixtures export` or `fixtures generate`"
        ));
        if f.pinned_ir_digest.is_none() {
            f.pinned_ir_digest = text
                .lines()
                .filter(|l| l.starts_with("# pinned-mapping:"))
                .find_map(|l| {
                    let i = l.find("(IR ")? + 4;
                    let rest = &l[i..];
                    let end = rest.find([',', ')'])?;
                    Some(rest[..end].trim().to_string())
                });
        }
    }
    Ok((f, warnings))
}

/// Fails with exit 4 when the fixtures pin another IR than the mapping now compiles to.
pub fn check_fixture_pin(file: &FixtureFile, ir: &TransformIr, origin: &str) -> Res<()> {
    match &file.pinned_ir_digest {
        Some(d) if *d != ir.digest() => Err(Failure::new(
            exit::INCONCLUSIVE,
            "INCONCLUSIVE",
            format!(
                "{origin} is stale: its expectations pin IR {d}, the mapping now compiles to {}; regenerate the fixtures from a verified result",
                ir.digest()
            ),
        )),
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TestReport {
    pub fixtures_passed: usize,
    pub fixtures_failed: Vec<String>,
    pub differential_cases: usize,
    pub differential_mismatches: Vec<serde_json::Value>,
    /// `wasm+interpreter`, or `interpreter` when no runtime module was available.
    pub backend: String,
    /// Seed of the generated inputs (the run is deterministic for a seed).
    pub seed: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl TestReport {
    /// `{backend, cases, mismatches, seed}` as recorded in artifacts and bundles.
    pub fn differential(&self) -> serde_json::Value {
        serde_json::json!({"backend": self.backend, "cases": self.differential_cases,
            "mismatches": self.differential_mismatches.len(), "seed": self.seed})
    }
}

/// Seed of the differential test's generated inputs.
pub const DIFFERENTIAL_SEED: u64 = 0xC0FFEE;

fn envelope(r: Result<serde_json::Value, contractlens_core::interp::RtError>) -> serde_json::Value {
    contractlens_compile::corpus::envelope(r)
}

/// Lens fixture timestamps (Unix seconds); `now` stays inside any TTL.
const FX_T0: i64 = 1_700_000_000;

/// The value a fixture checks, on one backend: an envelope for forward/backward, `{"ok":
/// input}` when a roundtrip/lens law holds, or an error envelope naming the failed step.
fn fixture_value(
    ir: &TransformIr,
    f: &Fixture,
    wasm: Option<&host::Artifact>,
) -> Res<serde_json::Value> {
    use serde_json::json;
    let bij = ir.inverse.is_some() && ir.complement.is_none();
    let lens = ir.complement.is_some();
    let fwd = |x: &serde_json::Value| -> Res<serde_json::Value> {
        match wasm {
            Some(a) => a.forward(x).map_err(host_failure),
            None => Ok(envelope(forward_json(ir, x))),
        }
    };
    let bwd = |y: &serde_json::Value| -> Res<serde_json::Value> {
        match wasm {
            Some(a) => a.backward(y, None).map_err(host_failure),
            None => Ok(envelope(backward_json(ir, y, None))),
        }
    };
    let law = |name: &str, msg: String| json!({"error": {"code": "E_FIXTURE", "at": "", "message": format!("{name}: {msg}")}});
    Ok(match f.kind {
        FixtureKind::Forward | FixtureKind::Invariant => fwd(&f.input)?,
        FixtureKind::Backward if bij => bwd(&f.input)?,
        FixtureKind::Roundtrip if bij => {
            let y = fwd(&f.input)?;
            match y.get("ok") {
                None => y,
                Some(t) => {
                    let back = bwd(t)?;
                    match back.get("ok") {
                        Some(b) if canonical_json(b) == canonical_json(&f.input) => back,
                        Some(b) => law(
                            "roundtrip",
                            format!("backward(forward(input)) = {}", canonical_json(b)),
                        ),
                        None => back,
                    }
                }
            }
        }
        FixtureKind::LensPutGet if lens => {
            let get = |x: &serde_json::Value| -> Res<serde_json::Value> {
                let p = json!({"source": x, "version": 1, "createdAt": FX_T0});
                match wasm {
                    Some(a) => a.run_case("lens_get", &p).map_err(host_failure),
                    None => Ok(envelope(contractlens_core::interp::lens_get_json(ir, &p))),
                }
            };
            let g = get(&f.input)?;
            let Some(v) = g.get("ok") else {
                return Ok(g);
            };
            let p = json!({"view": v["view"], "snapshot": v["snapshot"], "expectedVersion": 1, "now": FX_T0 + 1});
            let put = match wasm {
                Some(a) => a.run_case("lens_put", &p).map_err(host_failure)?,
                None => envelope(contractlens_core::interp::lens_put_json(ir, &p)),
            };
            match put.get("ok") {
                None => put,
                Some(src) if canonical_json(src) != canonical_json(&f.input) => law(
                    "lens_put_get",
                    format!("put(get(input)) = {}", canonical_json(src)),
                ),
                Some(src) => {
                    let g2 = get(src)?;
                    if g2.get("ok").map(|o| canonical_json(&o["view"]))
                        == Some(canonical_json(&v["view"]))
                    {
                        put
                    } else {
                        law(
                            "lens_put_get",
                            "get(put(get(input))) changed the view".into(),
                        )
                    }
                }
            }
        }
        k => law(
            "fixture",
            format!(
                "{} fixtures need a {} mapping",
                serde_json::to_value(k)
                    .expect("json")
                    .as_str()
                    .unwrap_or("?"),
                if k == FixtureKind::LensPutGet {
                    "lens"
                } else {
                    "bijective"
                }
            ),
        ),
    })
}

fn fixture_passes(f: &Fixture, got: &serde_json::Value) -> bool {
    match (&f.expect, &f.expect_error) {
        (Some(e), _) => got.get("ok").map(canonical_json) == Some(canonical_json(e)),
        (None, Some(code)) => got["error"]["code"] == serde_json::json!(code),
        (None, None) => got.get("ok").is_some(),
    }
}

/// Fixture tests plus a differential test of the WASM artifact against the reference
/// interpreter (CL-FR-29): forward on generated legal inputs, fixture and witness inputs
/// (`extra_inputs`) and their mutations; the inverse or lens get/put cases including
/// tampered, stale, expired and malformed snapshots; raw byte inputs (invalid UTF-8, non-JSON).
/// A guest that traps on a case counts as a mismatch; a guest exhausting its limits fails with
/// RESOURCE_LIMIT. Without a runtime module only the interpreter runs (`backend:
/// interpreter`, zero differential cases).
pub fn run_tests(
    ir: &TransformIr,
    fixtures: &[Fixture],
    samples: usize,
    extra_inputs: &[serde_json::Value],
) -> Res<TestReport> {
    let mut rep = TestReport {
        seed: DIFFERENTIAL_SEED,
        ..TestReport::default()
    };
    let plugin = contractlens_core::plugin_op::uses(ir).into_iter().next();
    let art = match runtime::load() {
        _ if plugin.is_some() => {
            rep.backend = "interpreter".into();
            let op = plugin.map(|u| format!("{}.{}", u.call.plugin, u.call.operation));
            rep.warnings.push(format!(
                "differential test not run: the plugin operation '{}' cannot be part of a WASM artifact",
                op.unwrap_or_default()
            ));
            None
        }
        Ok(rt) => {
            let wasm = runtime::patch(&rt, ir).map_err(patch_failure)?;
            rep.backend = "wasm+interpreter".into();
            Some(host::Artifact::load(&wasm, &host::Limits::default()).map_err(host_failure)?)
        }
        Err(e) => {
            rep.backend = "interpreter".into();
            rep.warnings.push(format!("differential test not run: {e}"));
            None
        }
    };
    for f in fixtures {
        let got = fixture_value(ir, f, None)?;
        if fixture_passes(f, &got) {
            rep.fixtures_passed += 1;
        } else {
            rep.fixtures_failed
                .push(format!("{}: got {}", f.name, canonical_json(&got)));
        }
        if let Some(a) = &art {
            let w = fixture_value(ir, f, Some(a))?;
            rep.differential_cases += 1;
            if canonical_json(&w) != canonical_json(&got) {
                rep.differential_mismatches.push(serde_json::json!({
                    "fixture": f.name, "input": f.input, "interpreter": got, "wasm": w}));
            }
        }
    }
    let Some(a) = &art else {
        return Ok(rep);
    };
    let mut inputs: Vec<serde_json::Value> = extra_inputs.to_vec();
    inputs.extend(
        fixtures
            .iter()
            .filter(|f| f.kind != FixtureKind::Backward)
            .map(|f| f.input.clone()),
    );
    inputs.extend(legal_samples(ir, DIFFERENTIAL_SEED, samples));
    let max = samples.saturating_mul(4).max(200) + inputs.len();
    let trap = |rep: &mut TestReport, what: serde_json::Value, e: host::HostError| -> Res<()> {
        if e.is_limit() {
            return Err(host_failure(e));
        }
        rep.differential_mismatches
            .push(serde_json::json!({"case": what, "wasm": {"hostError": {"code": e.code(), "message": e.to_string()}}}));
        Ok(())
    };
    for c in contractlens_compile::corpus::backend_cases(ir, &inputs, max) {
        rep.differential_cases += 1;
        match a.run_case(c.func, &c.input) {
            Ok(got) if canonical_json(&got) == canonical_json(&c.expect) => {}
            Ok(got) => rep.differential_mismatches.push(serde_json::json!({
                "function": c.func, "case": c.label, "input": c.input,
                "interpreter": c.expect, "wasm": got})),
            Err(e) => trap(
                &mut rep,
                serde_json::json!({"function": c.func, "case": c.label, "input": c.input}),
                e,
            )?,
        }
    }
    let base = inputs
        .first()
        .cloned()
        .unwrap_or_else(|| contractlens_compile::corpus::plausible(&ir.source));
    for (label, bytes) in contractlens_compile::corpus::raw_inputs(&base) {
        rep.differential_cases += 1;
        let want = contractlens_compile::corpus::interp_bytes(ir, &bytes);
        match a.forward_bytes(&bytes) {
            Ok(got) if canonical_json(&got) == canonical_json(&want) => {}
            Ok(got) => rep.differential_mismatches.push(serde_json::json!({
                "function": "forward", "case": label, "inputBytes": hex::encode(&bytes),
                "interpreter": want, "wasm": got})),
            Err(e) => trap(
                &mut rep,
                serde_json::json!({"function": "forward", "case": label}),
                e,
            )?,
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
/// `validated: false` (an unconfirmed solver candidate) is never returned (CONTRIBUTING.md: every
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
            let mut writes: Vec<String> = ir.outputs.iter().map(|o| o.name.clone()).collect();
            // Declared invariants read both sides: `src.<path>` and `out.<path>`.
            for p in ir.invariants.iter().flat_map(|i| i.node.source_paths()) {
                match p.split_first() {
                    Some((side, rest)) if side == InvariantIr::SRC => reads.push(rest.join(".")),
                    Some((_, rest)) => writes.push(rest.join(".")),
                    None => {}
                }
            }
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
    export_bundle_with(stored, key, solver, &BundleOptions::default())
}

/// Context for the manifest v1 sections of an exported bundle.
#[derive(Default)]
pub struct BundleOptions<'a> {
    /// Project: schema licences (`schemas.<name>.license`), policy digest and staleness.
    pub project: Option<&'a Project>,
    /// User fixture file text: only its digest and fixture count are recorded.
    pub user_fixtures: Option<(String, usize)>,
    /// Exported without a verified result (`--allow-unverified`).
    pub unverified: bool,
}

/// Fixtures pinning the behaviour of `ir` on the validated witness inputs of `report`
/// (synthetic, solver-generated values; never user samples).
pub fn witness_fixtures(ir: &TransformIr, report: &Report, result_id: &str) -> Vec<Fixture> {
    let mut out = vec![];
    let mut seen = std::collections::BTreeSet::new();
    let bij = ir.inverse.is_some() && ir.complement.is_none();
    for o in &report.results {
        let ws = [
            o.witness.as_ref(),
            o.empirical.as_ref().and_then(|e| e.witness.as_ref()),
        ];
        for w in ws.into_iter().flatten().filter(|w| w.validated) {
            // roundtrip_right witnesses are target values: backward fixtures (bijective only).
            if o.kind == "roundtrip_right" && bij {
                if let Some(y) = w.inputs.first().and_then(strip_missing)
                    && seen.insert(format!("b:{}", canonical_json(&y)))
                {
                    let (expect, expect_error) = match backward_json(ir, &y, None) {
                        Ok(x) => (Some(x), None),
                        Err(e) => (None, Some(e.code.to_string())),
                    };
                    out.push(Fixture {
                        name: format!("witness {} target (result {result_id})", o.id),
                        kind: FixtureKind::Backward,
                        input: y,
                        expect,
                        expect_error,
                    });
                }
                continue;
            }
            let Some(idx) = witness_source_inputs(&o.kind, w.inputs.len()) else {
                continue;
            };
            for i in idx {
                let Some(x) = strip_missing(&w.inputs[i]) else {
                    continue;
                };
                if !seen.insert(format!("f:{}", canonical_json(&x))) {
                    continue;
                }
                let (expect, expect_error) = match forward_json(ir, &x) {
                    Ok(y) => (Some(y), None),
                    Err(e) => (None, Some(e.code.to_string())),
                };
                out.push(Fixture {
                    name: format!("witness {} input{} (result {result_id})", o.id, i + 1),
                    kind: FixtureKind::Forward,
                    input: x,
                    expect,
                    expect_error,
                });
            }
        }
    }
    out
}

/// Export a stored result as a signed bundle with a manifest v1 (CL-FR-25): versions, schema
/// digests and licences, policy digests, approvals, witness-derived fixtures and the WASM
/// differential self-test (`run_tests`), backend checks. A self-test mismatch refuses the
/// export (UNSUPPORTED). Deterministic for the same inputs and toolchain.
pub fn export_bundle_with(
    stored: &Stored,
    key: Option<&bundle::SigningKey>,
    solver: Option<&Solver>,
    opts: &BundleOptions,
) -> Res<Vec<u8>> {
    use serde_json::json;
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
    let mut schemas = vec![];
    let license = |s: &SchemaIr| -> serde_json::Value {
        opts.project
            .and_then(|p| p.file.as_ref())
            .and_then(|f| f.schemas.get(&s.name))
            .and_then(|e| e.license.clone())
            .map(serde_json::Value::String)
            .unwrap_or(serde_json::Value::Null)
    };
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
        for (role, s) in [
            ("source", &stored.schemas[i].0),
            ("target", &stored.schemas[i].1),
        ] {
            schemas.push(
                json!({"role": format!("{p}{role}"), "digest": s.digest(), "license": license(s)}),
            );
        }
    }
    let mut runtime_digest = serde_json::Value::Null;
    let mut differential = serde_json::Value::Null;
    let mut backend_checks = vec![];
    let mut witness_count = 0;
    if stored.irs.len() == 1 {
        let ir = &stored.irs[0];
        let fx = witness_fixtures(ir, &report, &stored.meta.id);
        witness_count = fx.len();
        let proof = if report.verdict == "verified" && !opts.unverified {
            contractlens_compile::ProofStatus::verified(stored.meta.id.clone())
        } else {
            contractlens_compile::ProofStatus::unverified()
        };
        let mut inputs: Vec<serde_json::Value> = fx
            .iter()
            .filter(|f| f.kind != FixtureKind::Backward)
            .map(|f| f.input.clone())
            .collect();
        inputs.extend(legal_samples(ir, DIFFERENTIAL_SEED, 40));
        let c = compile_artifacts(
            ir,
            &stored.meta.name,
            &contractlens_compile::ArtifactOptions {
                proof,
                endpoint: None,
                corpus_inputs: inputs.clone(),
            },
        )?;
        let t = run_tests(ir, &fx, 200, &inputs)?;
        if !t.differential_mismatches.is_empty() || !t.fixtures_failed.is_empty() {
            return Err(Failure::new(
                exit::INCONCLUSIVE,
                "UNSUPPORTED",
                format!(
                    "self-test failed: {} WASM/interpreter mismatch(es), {} witness fixture failure(s); no bundle written",
                    t.differential_mismatches.len(),
                    t.fixtures_failed.len()
                ),
            ));
        }
        differential = t.differential();
        backend_checks.push(json!({"target": "wasm", "status": if t.differential_cases > 0 { "passed" } else { "skipped" },
            "detail": format!("{} differential cases against the interpreter, 0 mismatches (seed {})", t.differential_cases, t.seed)}));
        for (target, prefix) in [("python", "python/"), ("typescript", "ts/")] {
            let n = c
                .files
                .iter()
                .filter(|(p, _)| p.starts_with(prefix))
                .count();
            backend_checks.push(json!({"target": target, "status": "skipped",
                "detail": format!("{n} generated files; package tests (corpus replay) run with `python -m unittest` / `node --test` in the package")}));
        }
        runtime_digest = json!(c.runtime_digest.clone());
        prov.insert("runtimeDigest".into(), c.runtime_digest);
        for (p, b) in c.files {
            files.push((format!("artifacts/{p}"), b));
        }
        let ff = FixtureFile {
            format: Some(FIXTURES_FORMAT.into()),
            pinned_ir_digest: Some(ir.digest()),
            verified_result: (report.verdict == "verified").then(|| stored.meta.id.clone()),
            fixtures: fx,
        };
        files.push((
            "tests/witness-fixtures.json".into(),
            j(&serde_json::to_value(&ff).expect("fixtures")),
        ));
    } else {
        backend_checks.push(json!({"target": "wasm", "status": "unsupported",
            "detail": "compositions are bundled without artifacts; compile each stage"}));
    }
    let solver_s = report
        .solver
        .as_ref()
        .or(solver.map(|s| &s.info))
        .map(|s| format!("{} {} ({})", s.name, s.version, s.mode));
    if let Some(s) = &solver_s {
        prov.insert("solver".into(), s.clone());
    }
    prov.insert("resultId".into(), stored.meta.id.clone());
    let mut policy_refs = vec![];
    let (mut stale, mut stale_reason) = (false, None);
    if let Some(p) = opts.project {
        let pol = serde_json::to_value(p.policy()).expect("policy");
        policy_refs.push(json!({"name": "project-policy", "digest": contractlens_core::digest::sha256(canonical_json(&pol).as_bytes())}));
        let g = gate(p, stored, false, solver.map(|s| &s.info));
        if g.stale {
            stale = true;
            stale_reason = Some(g.reasons.join("; "));
        }
    }
    let readme = format!(
        "# ContractLens bundle: {name}\n\nVerdict: **{v}** (semantics {sem}).\n\nReplay offline with a pinned compiler and solver:\n\n    contractlens bundle verify bundle.zip --trusted team.pub\n    contractlens bundle replay bundle.zip --trusted team.pub\n\nThe verification result applies only to the exact schemas, mapping IR, semantics and\nsolver encoding recorded in `manifest.json`. Witness values are synthetic (solver-generated),\nnever customer samples; user fixture files are recorded by digest and count only. Schema\nIR files keep declared `default` values. No file in this bundle is executed by verification.\n",
        name = stored.meta.name,
        v = report.verdict,
        sem = report.semantics
    );
    files.push(("README.md".into(), readme.into_bytes()));
    let ir_digest = stored.meta.ir_digests.join("+");
    let sections = bundle::Sections {
        versions: json!({"product": env!("CARGO_PKG_VERSION"), "compiler": contractlens_core::COMPILER_VERSION,
            "semantics": contractlens_core::SEMANTICS_VERSION, "ir": contractlens_core::IR_VERSION,
            "abi": contractlens_compile::abi::ABI_VERSION, "runtime": runtime_digest, "solver": solver_s}),
        schemas: serde_json::Value::Array(schemas),
        policy_refs: serde_json::Value::Array(policy_refs),
        approvals: json!([]),
        tests: json!({"witnessFixtures": witness_count,
            "userFixtures": opts.user_fixtures.as_ref().map(|(d, n)| json!({"digest": d, "count": n})),
            "differential": differential}),
        backend_checks: serde_json::Value::Array(backend_checks),
        stale,
        stale_reason,
        unverified: opts.unverified || report.verdict != "verified",
    };
    bundle::export(
        bundle::BundleInput {
            name: &stored.meta.name,
            ir_digest: &ir_digest,
            verdict: Some(&report.verdict),
            provenance: prov,
            sections,
            files,
        },
        key,
    )
    .map_err(Failure::infra)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainMismatch {
    pub field: String,
    pub recorded: String,
    pub local: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplayResult {
    pub name: String,
    /// Key id of the signer when it is trusted; otherwise null.
    pub signed_by: Option<String>,
    /// Key id of a valid signature by an untrusted key ("signature valid, signer NOT trusted").
    pub untrusted_signer: Option<String>,
    pub recorded_verdict: String,
    pub replayed_verdict: String,
    pub mismatches: Vec<String>,
    /// Compiler, semantics, solver or per-obligation SMT encoding that differs from the
    /// recorded toolchain: exit 4 even when the statuses agree.
    pub toolchain_mismatch: Vec<ToolchainMismatch>,
    /// `re-derived` (identical artifact), `differs`, `not re-derivable: ...` or `none`.
    pub artifact: String,
    /// WASM-vs-interpreter run of the bundled artifact on the bundled witness inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub differential: Option<serde_json::Value>,
    pub exit: u8,
}

/// Re-verify a bundle's IR with the local toolchain and compare obligation statuses, the
/// toolchain versions and SMT encodings, and re-derive and self-test the bundled artifact.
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
    let mut toolchain = vec![];
    let mut tm = |field: &str, recorded: &str, local: &str| {
        if recorded != local {
            toolchain.push(ToolchainMismatch {
                field: field.into(),
                recorded: recorded.into(),
                local: local.into(),
            });
        }
    };
    tm(
        "compiler",
        &v.manifest.compiler,
        contractlens_core::COMPILER_VERSION,
    );
    tm(
        "semantics",
        &v.manifest.semantics,
        contractlens_core::SEMANTICS_VERSION,
    );
    let fmt_solver =
        |s: &contractlens_verify::SolverInfo| format!("{} {} ({})", s.name, s.version, s.mode);
    let recorded_solver = report.solver.as_ref().map(fmt_solver);
    let local_solver = again.solver.as_ref().map(fmt_solver);
    if let (Some(r), Some(l)) = (&recorded_solver, &local_solver) {
        tm("solver", r, l);
    } else if recorded_solver.is_some() != local_solver.is_some() {
        tm(
            "solver",
            recorded_solver.as_deref().unwrap_or("none"),
            local_solver.as_deref().unwrap_or("none"),
        );
    }
    for r in &report.results {
        match again.result(&r.id) {
            Some(x) => {
                if x.status != r.status {
                    mismatches.push(format!(
                        "{}: recorded {:?}, replayed {:?}",
                        r.id, r.status, x.status
                    ));
                }
                if let (Some(a), Some(b)) = (&r.smt_digest, &x.smt_digest) {
                    tm(&format!("smt_digest:{}", r.id), a, b);
                }
            }
            None => mismatches.push(format!("{}: not replayed", r.id)),
        }
    }
    // Re-derive the artifact: same runtime digest -> patching must give identical bytes.
    let mut artifact = "none".to_string();
    let mut differential = None;
    if let (Some(bundled), [ir]) = (v.file("artifacts/wasm/mapping.wasm"), irs.as_slice()) {
        let recorded_rt = v.manifest.provenance.get("runtimeDigest").cloned();
        match runtime::load() {
            Ok(rt) if Some(contractlens_core::digest::sha256(&rt)) == recorded_rt => {
                let local = runtime::patch(&rt, ir).map_err(patch_failure)?;
                artifact = if local == bundled {
                    "re-derived".into()
                } else {
                    "differs".into()
                };
            }
            Ok(rt) => {
                artifact = format!(
                    "not re-derivable: local runtime {} differs from recorded {}",
                    contractlens_core::digest::sha256(&rt),
                    recorded_rt.as_deref().unwrap_or("none")
                );
            }
            Err(e) => artifact = format!("not re-derivable: {e}"),
        }
        // Run the bundled module itself against the interpreter on the witness inputs.
        let fx: Vec<Fixture> = v
            .file("tests/witness-fixtures.json")
            .and_then(|b| serde_json::from_slice::<FixtureFile>(b).ok())
            .map(|f| f.fixtures)
            .unwrap_or_default();
        let a = host::Artifact::load(bundled, &host::Limits::default()).map_err(host_failure)?;
        let (mut cases, mut bad) = (0usize, 0usize);
        for f in fx.iter().filter(|f| f.kind != FixtureKind::Backward) {
            cases += 1;
            let want = envelope(forward_json(ir, &f.input));
            if a.forward(&f.input).map_err(host_failure)? != want {
                bad += 1;
            }
        }
        if bad > 0 {
            mismatches.push(format!(
                "bundled WASM differs from the interpreter on {bad} of {cases} witness input(s)"
            ));
        }
        differential = Some(
            serde_json::json!({"backend": "wasm+interpreter", "cases": cases, "mismatches": bad}),
        );
    }
    if artifact == "differs" {
        mismatches.push("bundled artifact differs from the one re-derived locally".into());
    }
    let exit = if !mismatches.is_empty() {
        exit::VIOLATION
    } else if !toolchain.is_empty() {
        exit::INCONCLUSIVE
    } else {
        verdict_exit(&again.verdict)
    };
    Ok(ReplayResult {
        name: v.manifest.name.clone(),
        signed_by: v.signed_by.clone(),
        untrusted_signer: v.untrusted_signer.clone(),
        recorded_verdict: report.verdict,
        replayed_verdict: again.verdict,
        mismatches,
        toolchain_mismatch: toolchain,
        artifact,
        differential,
        exit,
    })
}
