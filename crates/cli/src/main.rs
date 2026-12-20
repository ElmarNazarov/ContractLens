//! `contractlens` command line interface. Exit codes: 0 completed as expected, 2 invalid or
//! policy-blocked, 3 validated violation, 4 inconclusive/unsupported, 5 infrastructure error,
//! 128 + n cancelled by signal n (130 SIGINT/Ctrl-C, 143 SIGTERM/Ctrl-Break; nothing stored).
//! See docs/cli.md.
mod cancel;

use clap::{Parser, Subcommand};
use contractlens_compile::bundle;
use contractlens_core::diag::{Diagnostic, Severity};
use contractlens_engine::project::{PROJECT_FILE, Project, read_text};
use contractlens_engine::{Failure, Res, exit, store, suggest};
use contractlens_verify::{Profile, Report, Solver, SolverInfo, Status};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "contractlens", version, about = "Verified semantic integration compiler", long_about = None)]
struct Cli {
    /// Machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,
    /// Project directory or contractlens.yaml (default: discovered from the current directory).
    #[arg(long, global = true)]
    project: Option<PathBuf>,
    /// Also write the machine-readable JSON document (the `--json` output, or the error) to
    /// this file, e.g. as a CI artifact; the terminal output is unchanged.
    #[arg(long, global = true, value_name = "FILE")]
    report: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a project skeleton.
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    /// Check versions and platform, the pinned solver (with a smoke query), the WASM runtime
    /// and sandbox, memory, disk, the proof profile, capabilities and store permissions.
    /// Exits 5 when a required check fails.
    Doctor,
    /// Schema operations.
    Schema {
        #[command(subcommand)]
        cmd: SchemaCmd,
    },
    /// Mapping drafting.
    Mapping {
        #[command(subcommand)]
        cmd: MappingCmd,
    },
    /// Parse and type-check a mapping.
    Check { mapping: PathBuf },
    /// List the obligations a verification will check, with the assumptions, legal domain and
    /// proof profile. Read-only: no solver is called and nothing is stored.
    Plan {
        mapping: PathBuf,
        /// Proof profile file, as for `verify --domain`.
        #[arg(long)]
        domain: Option<PathBuf>,
    },
    /// Verify a mapping's obligations with the SMT solver and store the result.
    Verify {
        mapping: PathBuf,
        /// Proof profile (YAML/JSON with any of maxVectorItems, timeoutMs, memoryMb,
        /// maxObligations, totalBudgetMs; missing keys keep the project profile, unknown keys
        /// are refused).
        #[arg(long)]
        domain: Option<PathBuf>,
        /// Empirical fallback samples for UNKNOWN obligations (0 disables).
        #[arg(long, default_value_t = 2000)]
        samples: usize,
        /// Without a solver, store the UNKNOWN/empirical result and exit 4 instead of 5.
        #[arg(long)]
        allow_no_solver: bool,
    },
    /// Show the validated counterexamples of a stored result.
    Counterexample { result: String },
    /// List stored results.
    Results,
    /// Compile an adapter (wasm, python, typescript or all).
    Compile {
        mapping: PathBuf,
        #[arg(long, default_value = "wasm")]
        target: String,
        #[arg(long, default_value = "out")]
        out: PathBuf,
        /// Compile even without a `verified` result (recorded in the output).
        #[arg(long)]
        allow_unverified: bool,
    },
    /// Generate host wrappers (alias of compile for python/typescript).
    Generate {
        #[arg(long)]
        target: String,
        mapping: PathBuf,
        #[arg(long, default_value = "out")]
        out: PathBuf,
        #[arg(long)]
        allow_unverified: bool,
    },
    /// Run fixtures and the WASM-vs-interpreter differential test.
    Test {
        mapping: PathBuf,
        #[arg(long)]
        fixtures: Option<PathBuf>,
        #[arg(long, default_value_t = 500)]
        samples: usize,
    },
    /// Verify a multi-hop composition.
    Compose {
        chain: PathBuf,
        #[arg(long, default_value_t = 2000)]
        samples: usize,
        /// Without a solver, store the UNKNOWN/empirical result and exit 4 instead of 5.
        #[arg(long)]
        allow_no_solver: bool,
    },
    /// Semantic diff of two schema revisions (optionally restricted to a mapping's paths).
    Drift {
        old: PathBuf,
        new: PathBuf,
        #[arg(long)]
        mapping: Option<PathBuf>,
        #[arg(long)]
        entity: Option<String>,
    },
    /// Signed contract bundles.
    Bundle {
        #[command(subcommand)]
        cmd: BundleCmd,
    },
    /// Regression fixtures derived from validated witnesses.
    Fixtures {
        #[command(subcommand)]
        cmd: FixturesCmd,
    },
    /// CI gate on a stored result. Stale: the mapping, schemas, semantics, compiler or solver
    /// changed since the result was produced.
    Gate {
        result: String,
        /// Fail on UNKNOWN and stale results too (default from project policy).
        #[arg(long)]
        strict: bool,
    },
}

#[derive(Subcommand)]
enum SchemaCmd {
    /// Import a schema and show its canonical IR, unsupported constructs and diagnostics.
    Inspect {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        format: Option<String>,
        /// CSV: infer types from rows (a hypothesis, flagged in diagnostics).
        #[arg(long)]
        infer: bool,
    },
}

#[derive(Subcommand)]
enum MappingCmd {
    /// Draft a mapping from names and types (deterministic). The offline CLI never calls a
    /// model: model-backed suggestions go through the API or MCP `suggest_mapping` with
    /// project consent.
    Suggest {
        #[arg(long)]
        source: String,
        #[arg(long)]
        target: String,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Refused here (POLICY_DENIED, exit 2): the local CLI is offline. Use the API or MCP
        /// `suggest_mapping` with project consent; suggestions never approve anything.
        #[arg(long)]
        model: bool,
    },
}

#[derive(Subcommand)]
enum FixturesCmd {
    /// Turn the validated, minimized witnesses of a stored result into a versioned fixture
    /// file for `contractlens test`. Expectations are recorded from a mapping with a
    /// `verified` result (by default the result's own mapping), never from a rejected one.
    Export {
        result: String,
        /// Mapping whose behaviour on the witness inputs is pinned (usually the repair).
        #[arg(long)]
        mapping: Option<PathBuf>,
        #[arg(long, default_value = "witness-fixtures.yaml")]
        out: PathBuf,
        /// Pin the behaviour of a mapping without a `verified` result (recorded in the file).
        #[arg(long)]
        allow_unverified: bool,
    },
}

#[derive(Subcommand)]
enum BundleCmd {
    /// Export a stored result as a bundle.
    Export {
        result: String,
        #[arg(long)]
        key: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        allow_unverified: bool,
    },
    /// Verify a bundle's format, digests, paths and signature.
    Verify {
        bundle: PathBuf,
        #[arg(long)]
        trusted: Vec<PathBuf>,
        #[arg(long)]
        allow_unsigned: bool,
    },
    /// Verify and re-run the bundle's obligations with the local solver.
    Replay {
        bundle: PathBuf,
        #[arg(long)]
        trusted: Vec<PathBuf>,
        #[arg(long)]
        allow_unsigned: bool,
    },
    /// Generate an Ed25519 signing key pair (`<out>.key`, `<out>.pub`).
    Keygen { out: PathBuf },
}

struct Out {
    json: bool,
    report: Option<PathBuf>,
}

impl Out {
    /// Write the JSON document to `--report` (best effort; a write failure is reported).
    fn save(&self, v: &serde_json::Value) {
        if let Some(f) = &self.report {
            let mut b = serde_json::to_vec_pretty(v).expect("json");
            b.push(b'\n');
            if let Err(e) = f
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|_| std::fs::write(f, b))
            {
                eprintln!("warning: could not write report {}: {e}", f.display());
            }
        }
    }

    fn emit(&self, v: serde_json::Value, human: impl FnOnce() -> String) {
        self.save(&v);
        if self.json {
            println!("{}", serde_json::to_string_pretty(&v).expect("json"));
        } else {
            let s = human();
            if !s.is_empty() {
                println!("{s}");
            }
        }
    }
}

fn diag_line(d: &Diagnostic) -> String {
    let sev = match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
    };
    let at = match &d.span {
        Some(s) => format!(" (line {}, col {})", s.line, s.col),
        None => String::new(),
    };
    format!(
        "{sev}[{}] {}{at}: {}",
        d.code,
        if d.path.is_empty() { "/" } else { &d.path },
        d.message
    )
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Proved => "PROVED",
        Status::Counterexample => "COUNTEREXAMPLE",
        Status::Unknown => "UNKNOWN",
        Status::NotApplicable => "NOT_APPLICABLE",
        Status::InvalidDomain => "INVALID_DOMAIN",
    }
}

fn report_text(id: &str, r: &Report) -> String {
    let mut s = format!("result {id}: {}\n", r.verdict.to_uppercase());
    if let Some(sv) = &r.solver {
        s.push_str(&format!(
            "solver: {} {} ({})\n",
            sv.name, sv.version, sv.mode
        ));
    } else {
        s.push_str("solver: none (proof obligations are UNKNOWN)\n");
    }
    for o in &r.results {
        s.push_str(&format!(
            "  {:<16} {:<30} {}ms",
            status_word(o.status),
            o.id,
            o.elapsed_ms
        ));
        if let Some(e) = &o.empirical {
            s.push_str(&format!(
                "  [empirical {:?}, {} samples]",
                e.status, e.samples
            ));
        }
        s.push('\n');
        if let Some(why) = &o.reason {
            s.push_str(&format!("      reason: {why}\n"));
        }
        if let Some(w) = o
            .witness
            .as_ref()
            .filter(|w| w.validated && o.status == Status::Counterexample)
        {
            s.push_str(&format!("      witness: {}\n", w.explanation));
            for (i, x) in w.inputs.iter().enumerate() {
                s.push_str(&format!(
                    "        input{}: {}\n",
                    i + 1,
                    contractlens_core::value::canonical_json(x)
                ));
            }
        }
        for n in o.narrowed.iter().chain(o.over_approximated.iter()) {
            s.push_str(&format!("      scope: {n}\n"));
        }
    }
    let repairs = contractlens_verify::repair::suggest(r);
    if !repairs.is_empty() {
        s.push_str("suggested repairs (review required, then verify again):\n");
        for x in &repairs {
            let tag = if x.weakens_contract {
                " [weakens contract: domain reviewer]"
            } else {
                ""
            };
            s.push_str(&format!("  - {}: {}{tag}\n", x.obligation, x.summary));
        }
    }
    if !r.assumptions.is_empty() {
        s.push_str("assumptions (approved domain rules):\n");
        for a in &r.assumptions {
            s.push_str(&format!("  - {a}\n"));
        }
    }
    let m = &r.summary;
    s.push_str(&format!(
        "summary: {} proved, {} counterexample, {} unknown, {} not applicable, {} invalid domain; empirical {} pass / {} fail",
        m.proved, m.counterexample, m.unknown, m.not_applicable, m.invalid_domain, m.tested_pass, m.tested_fail
    ));
    s
}

fn project(cli: &Cli) -> Res<Project> {
    match &cli.project {
        Some(p) if p.is_file() => Project::open(p),
        Some(p) => Project::discover(p),
        None => Project::discover(Path::new(".")),
    }
}

/// The solver configured now, for staleness checks (None: not configured or not found).
fn current_solver() -> Option<SolverInfo> {
    Solver::from_env().ok().map(|s| s.info)
}

/// The newest stored `verified` result for exactly this IR digest that is not stale under the
/// current toolchain (§8.5), or the reason the newest verified one is stale.
fn current_verified(p: &Project, digest: &str) -> (Option<String>, Option<String>) {
    let solver = current_solver();
    let mut stale = None;
    for m in store::list(&p.store_dir())
        .into_iter()
        .filter(|m| m.ir_digests == [digest] && m.verdict == "verified")
    {
        let why = match store::load(&p.store_dir(), &m.id) {
            Ok(s) => contractlens_engine::staleness(&s.report, solver.as_ref()),
            Err(e) => Some(e.to_string()),
        };
        match why {
            None => return (Some(m.id), None),
            Some(w) if stale.is_none() => stale = Some(format!("result {}: {w}", m.id)),
            Some(_) => {}
        }
    }
    (None, stale)
}

fn require_verified(
    p: &Project,
    c: &contractlens_engine::Checked,
    allow: bool,
) -> Res<Option<String>> {
    if allow || !p.policy().require_verified {
        return Ok(None);
    }
    let ir = c.ir()?;
    match current_verified(p, &ir.digest()) {
        (Some(id), _) => Ok(Some(id)),
        (None, stale) => Err(Failure::new(
            exit::INVALID,
            "APPROVAL_REQUIRED",
            match stale {
                Some(why) => format!(
                    "policy requires a current `verified` result for this exact mapping IR, but the verified result is stale ({why}); run `contractlens verify` again or pass --allow-unverified"
                ),
                None => "policy requires a `verified` result for this exact mapping IR; run `contractlens verify` or pass --allow-unverified".into(),
            },
        )),
    }
}

/// Proof profile keys a `--domain` file may set.
const PROFILE_KEYS: [&str; 5] = [
    "maxVectorItems",
    "timeoutMs",
    "memoryMb",
    "maxObligations",
    "totalBudgetMs",
];

/// A `--domain` proof profile over `base`: missing keys keep `base`, unknown keys are refused
/// (a typo must not silently fall back to a default bound).
fn load_profile(base: &Profile, f: &Path) -> Res<Profile> {
    let what = f.display().to_string();
    let v: serde_json::Value = contractlens_engine::project::parse_config(&read_text(f)?, &what)?;
    let obj = v.as_object().ok_or_else(|| {
        Failure::invalid(format!(
            "{what}: a proof profile is a mapping of {}",
            PROFILE_KEYS.join(", ")
        ))
    })?;
    let unknown: Vec<&str> = obj
        .keys()
        .map(String::as_str)
        .filter(|k| !PROFILE_KEYS.contains(k))
        .collect();
    if !unknown.is_empty() {
        return Err(Failure::invalid(format!(
            "{what}: unknown proof profile key(s) {}; allowed: {}",
            unknown.join(", "),
            PROFILE_KEYS.join(", ")
        )));
    }
    let mut merged = serde_json::to_value(base).expect("profile");
    for (k, x) in obj {
        merged[k] = x.clone();
    }
    serde_json::from_value(merged).map_err(|e| Failure::invalid(format!("{what}: {e}")))
}

/// Exit code of a verification run: without a solver an undecided verdict is an
/// infrastructure error (5) unless the run was explicitly empirical-only.
fn verify_exit(verdict: &str, solver_error: Option<&String>, allow_no_solver: bool) -> u8 {
    let code = contractlens_engine::verdict_exit(verdict);
    match solver_error {
        Some(_) if code == exit::INCONCLUSIVE && !allow_no_solver => exit::INFRA,
        _ => code,
    }
}

/// Verify `stages`, store the result unless a signal cancelled the run, and emit it.
fn run_verification(
    p: &Project,
    out: &Out,
    stages: &[contractlens_engine::Checked],
    name: &str,
    o: &contractlens_engine::VerifyOptions,
    allow_no_solver: bool,
    extra: serde_json::Value,
    warnings: &[String],
) -> Res<u8> {
    let (solver, solver_error) = match Solver::from_env() {
        Ok(s) => (Some(s), None),
        Err(e) => (None, Some(e)),
    };
    let busy = cancel::Busy::start();
    let stored = contractlens_engine::verify_and_store_cancellable(
        p,
        stages,
        name,
        o,
        solver.as_ref(),
        Some(cancel::flag()),
        Some(&cancel::STORE_LOCK),
    )?;
    drop(busy);
    let Some(s) = stored else {
        return Err(Failure::new(
            cancel::requested().unwrap_or(exit::CANCELLED_INT),
            "CANCELLED",
            "verification cancelled by signal; no result was stored",
        ));
    };
    let code = verify_exit(&s.report.verdict, solver_error.as_ref(), allow_no_solver);
    let error = (code == exit::INFRA).then(|| {
        Failure::infra(format!(
            "solver unavailable: {}; the result was stored with proof obligations UNKNOWN (pass --allow-no-solver for an empirical-only run)",
            solver_error.as_deref().unwrap_or("not configured")
        ))
    });
    let mut doc = serde_json::json!({"resultId": s.meta.id, "report": s.report, "repairs": contractlens_verify::repair::suggest(&s.report)});
    if !warnings.is_empty() {
        doc["warnings"] = serde_json::json!(warnings);
    }
    if let Some(m) = extra.as_object() {
        for (k, v) in m {
            doc[k] = v.clone();
        }
    }
    if let Some(e) = &error {
        doc["error"] = serde_json::to_value(e).expect("json");
    }
    out.emit(doc, || {
        let mut t: Vec<String> = warnings.iter().map(|w| format!("warning: {w}")).collect();
        t.push(report_text(&s.meta.id, &s.report));
        t.join("\n")
    });
    if let (Some(e), false) = (&error, out.json) {
        eprintln!("error: {e}");
    }
    Ok(code)
}

fn run(cli: &Cli, out: &Out) -> Res<u8> {
    match &cli.cmd {
        Cmd::Init { dir, name } => {
            std::fs::create_dir_all(dir.join("schemas"))
                .map_err(|e| Failure::infra(e.to_string()))?;
            std::fs::create_dir_all(dir.join("mappings"))
                .map_err(|e| Failure::infra(e.to_string()))?;
            let f = dir.join(PROJECT_FILE);
            if f.exists() {
                return Err(Failure::new(
                    exit::INVALID,
                    "CONFLICT",
                    format!("{} already exists", f.display()),
                ));
            }
            let name = name.clone().unwrap_or_else(|| {
                std::fs::canonicalize(dir)
                    .ok()
                    .and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string()))
                    .unwrap_or_else(|| "project".into())
            });
            let text = format!(
                "apiVersion: contractlens.io/v1\nkind: Project\nname: {}\n# Schemas referenced by mappings as `<name>#<Entity>`.\nschemas: {{}}\n# Approved annotation sets (applied only when their schema digest matches).\nannotations: []\npolicy:\n  requireVerified: true\n  strictGate: false\n  requireSignature: true\n# Hex Ed25519 public keys trusted for bundles.\ntrustedKeys: []\n",
                serde_json::to_string(&name).expect("name")
            );
            std::fs::write(&f, text).map_err(|e| Failure::infra(e.to_string()))?;
            let gi = dir.join(".gitignore");
            if !gi.exists() {
                std::fs::write(&gi, ".contractlens/\nout/\n*.key\n")
                    .map_err(|e| Failure::infra(e.to_string()))?;
            }
            out.emit(
                serde_json::json!({"created": f.display().to_string()}),
                || format!("created {}", f.display()),
            );
            Ok(exit::OK)
        }
        Cmd::Doctor => {
            let p = project(cli)?;
            let checks = contractlens_engine::doctor(&p);
            out.emit(serde_json::to_value(&checks).expect("json"), || {
                checks
                    .iter()
                    .map(|c| {
                        format!(
                            "{} {:<15} {}",
                            match (c.ok, c.required) {
                                (true, _) => "ok  ",
                                (false, true) => "FAIL",
                                (false, false) => "WARN",
                            },
                            c.name,
                            c.detail
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            Ok(if contractlens_engine::doctor::healthy(&checks) {
                exit::OK
            } else {
                exit::INFRA
            })
        }
        Cmd::Schema {
            cmd:
                SchemaCmd::Inspect {
                    file,
                    format,
                    infer,
                },
        } => {
            let p = project(cli)?;
            let s = p.import_file(file, format.as_deref(), *infer)?;
            out.emit(serde_json::to_value(&s).expect("json"), || {
                let mut t = format!(
                    "schema {} ({} {}), digest {}\n",
                    s.name,
                    s.format,
                    s.format_version,
                    s.digest()
                );
                for (n, ty) in &s.entities {
                    t.push_str(&format!("entity {n}: {}\n", ty.kind_name()));
                    if let contractlens_core::schema::Ty::Record { fields, closed } = ty {
                        for f in fields {
                            t.push_str(&format!(
                                "  {}{}{}: {}\n",
                                f.name,
                                if f.required { "" } else { "?" },
                                if f.nullable { " (nullable)" } else { "" },
                                serde_json::to_string(&f.ty).expect("ty")
                            ));
                        }
                        if !closed {
                            t.push_str("  (open record: extra properties allowed)\n");
                        }
                    }
                }
                for u in &s.unsupported {
                    t.push_str(&format!(
                        "unsupported: {} at {} (retained, not assumed)\n",
                        u.keyword, u.path
                    ));
                }
                for d in &s.diagnostics {
                    t.push_str(&diag_line(d));
                    t.push('\n');
                }
                t.trim_end().to_string()
            });
            Ok(
                if s.diagnostics.iter().any(|d| d.severity == Severity::Error) {
                    exit::INVALID
                } else {
                    exit::OK
                },
            )
        }
        Cmd::Mapping {
            cmd:
                MappingCmd::Suggest {
                    source,
                    target,
                    out: dst,
                    model,
                },
        } => {
            if *model {
                return Err(Failure::new(
                    exit::INVALID,
                    "POLICY_DENIED",
                    "the offline CLI never calls a model; model-backed suggestions go through the API or MCP `suggest_mapping` with project consent (suggestions are never approvals)",
                ));
            }
            let p = project(cli)?;
            let split = |r: &str| -> (String, Option<String>) {
                match r.split_once('#') {
                    Some((a, b)) => (a.to_string(), Some(b.to_string())),
                    None => (r.to_string(), None),
                }
            };
            let (sn, se) = split(source);
            let (tn, te) = split(target);
            let here = std::env::current_dir().unwrap_or_default();
            let ss = p.resolve_schema(&sn, None, &here)?;
            let ts = p.resolve_schema(&tn, None, &here)?;
            let st = ss.resolve_entity(se.as_deref()).map_err(Failure::invalid)?;
            let tt = ts.resolve_entity(te.as_deref()).map_err(Failure::invalid)?;
            let y = suggest::draft(source, target, &st, &tt);
            match dst {
                Some(d) => {
                    std::fs::write(d, &y).map_err(|e| Failure::infra(e.to_string()))?;
                    out.emit(serde_json::json!({"draft": d.display().to_string(), "reviewRequired": true}), || format!("draft written to {} (review required)", d.display()));
                }
                None => out.emit(
                    serde_json::json!({"draft": y, "reviewRequired": true}),
                    || y.trim_end().to_string(),
                ),
            }
            Ok(exit::OK)
        }
        Cmd::Check { mapping } => {
            let p = project(cli)?;
            let c = contractlens_engine::check(&p, mapping)?;
            let ok = c.ir.is_some();
            out.emit(
                serde_json::json!({"ok": ok, "irDigest": c.ir.as_ref().map(|i| i.digest()), "diagnostics": c.diagnostics}),
                || {
                    let mut t: Vec<String> = c.diagnostics.iter().map(diag_line).collect();
                    match &c.ir {
                        Some(ir) => t.push(format!("ok: {} type-checks (IR {})", mapping.display(), ir.digest())),
                        None => t.push(format!("{} does not type-check", mapping.display())),
                    }
                    t.join("\n")
                },
            );
            Ok(if ok { exit::OK } else { exit::INVALID })
        }
        Cmd::Plan { mapping, domain } => {
            let p = project(cli)?;
            let c = contractlens_engine::check(&p, mapping)?;
            let ir = c.ir()?;
            let profile = match domain {
                Some(f) => load_profile(&p.profile(), f)?,
                None => p.profile(),
            };
            let obligations = contractlens_verify::plan(std::slice::from_ref(ir));
            out.emit(
                serde_json::json!({"mapping": mapping.display().to_string(), "mode": ir.mode, "irDigest": ir.digest(),
                    "semantics": ir.semantics, "obligations": obligations, "assumptions": ir.assumptions,
                    "sourceSchemaDigest": ir.source_schema_digest, "targetSchemaDigest": ir.target_schema_digest,
                    "domain": ir.source, "profile": profile, "diagnostics": c.diagnostics}),
                || {
                    let mut t = vec![format!(
                        "plan for {} (mode {}, IR {})",
                        mapping.display(),
                        serde_json::to_value(ir.mode).expect("mode").as_str().unwrap_or(""),
                        ir.digest()
                    )];
                    t.push(format!("obligations ({}):", obligations.len()));
                    t.extend(obligations.iter().map(|o| format!("  {o}")));
                    if !ir.assumptions.is_empty() {
                        t.push("assumptions (approved domain rules):".into());
                        t.extend(ir.assumptions.iter().map(|a| format!("  - {a}")));
                    }
                    t.push(format!(
                        "profile: maxVectorItems {}, timeoutMs {}, memoryMb {}, maxObligations {}, totalBudgetMs {}",
                        profile.max_vector_items, profile.timeout_ms, profile.memory_mb, profile.max_obligations, profile.total_budget_ms
                    ));
                    t.push("no solver was called; `contractlens verify` discharges these obligations".into());
                    t.join("\n")
                },
            );
            Ok(exit::OK)
        }
        Cmd::Verify {
            mapping,
            domain,
            samples,
            allow_no_solver,
        } => {
            let p = project(cli)?;
            let c = contractlens_engine::check(&p, mapping)?;
            c.ir()?;
            let profile = match domain {
                Some(f) => load_profile(&p.profile(), f)?,
                None => p.profile(),
            };
            let o = contractlens_engine::VerifyOptions {
                profile,
                samples: *samples,
                keep_smt: true,
            };
            let name = c.name();
            run_verification(
                &p,
                out,
                std::slice::from_ref(&c),
                &name,
                &o,
                *allow_no_solver,
                serde_json::json!({}),
                &[],
            )
        }
        Cmd::Counterexample { result } => {
            let p = project(cli)?;
            let s = store::load(&p.store_dir(), result)?;
            // Only interpreter-validated witnesses are shown, never an unconfirmed candidate.
            let ws = contractlens_engine::validated_witnesses(&s.report);
            out.emit(
                serde_json::json!({"resultId": s.meta.id, "items": ws}),
                || {
                    if ws.is_empty() {
                        return format!("result {} has no counterexamples", s.meta.id);
                    }
                    let mut t = String::new();
                    for x in &ws {
                        let w = x.witness;
                        t.push_str(&format!(
                            "{} ({}): {}\n",
                            x.obligation,
                            if x.source == "solver" {
                                "solver, validated"
                            } else {
                                "empirical, validated"
                            },
                            w.explanation
                        ));
                        for (i, x) in w.inputs.iter().enumerate() {
                            t.push_str(&format!(
                                "  input{}: {}\n",
                                i + 1,
                                serde_json::to_string_pretty(x)
                                    .expect("json")
                                    .replace('\n', "\n  ")
                            ));
                        }
                        t.push_str(&format!(
                            "  observed: {}\n",
                            contractlens_core::value::canonical_json(&w.observed)
                        ));
                    }
                    t.trim_end().to_string()
                },
            );
            Ok(if ws.is_empty() {
                exit::OK
            } else {
                exit::VIOLATION
            })
        }
        Cmd::Results => {
            let p = project(cli)?;
            let l = store::list(&p.store_dir());
            out.emit(serde_json::to_value(&l).expect("json"), || {
                l.iter()
                    .map(|m| format!("{}  {:<10} {:<13} {}", m.id, m.verdict, m.kind, m.name))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            Ok(exit::OK)
        }
        Cmd::Compile {
            mapping,
            target,
            out: dst,
            allow_unverified,
        }
        | Cmd::Generate {
            target,
            mapping,
            out: dst,
            allow_unverified,
        } => {
            let p = project(cli)?;
            let c = contractlens_engine::check(&p, mapping)?;
            let ir = c.ir()?;
            let rid = require_verified(&p, &c, *allow_unverified)?;
            let compiled = contractlens_engine::compile_artifacts(ir, &c.name())?;
            let prefix = match target.as_str() {
                "wasm" => "wasm/",
                "python" => "python/",
                "typescript" | "ts" => "ts/",
                "all" => "",
                t => {
                    return Err(Failure::invalid(format!(
                        "unknown target '{t}' (wasm, python, typescript, all)"
                    )));
                }
            };
            let files: Vec<(String, Vec<u8>)> = compiled
                .files
                .into_iter()
                .filter(|(n, _)| n.starts_with(prefix))
                .collect();
            contractlens_engine::write_files(dst, &files)?;
            let prov = serde_json::json!({
                "irDigest": ir.digest(), "runtimeDigest": compiled.runtime_digest, "verifiedResult": rid,
                "verified": rid.is_some(), "files": files.iter().map(|(n, b)| serde_json::json!({"path": n, "sha256": contractlens_core::digest::sha256(b)})).collect::<Vec<_>>()
            });
            std::fs::write(
                dst.join("contractlens-artifact.json"),
                serde_json::to_vec_pretty(&prov).expect("json"),
            )
            .map_err(|e| Failure::infra(e.to_string()))?;
            out.emit(prov.clone(), || {
                let mut t: Vec<String> = files
                    .iter()
                    .map(|(n, b)| format!("wrote {}/{n} ({} bytes)", dst.display(), b.len()))
                    .collect();
                if rid.is_none() {
                    t.push("note: compiled without a verified result (--allow-unverified)".into());
                }
                t.join("\n")
            });
            Ok(exit::OK)
        }
        Cmd::Test {
            mapping,
            fixtures,
            samples,
        } => {
            let p = project(cli)?;
            let c = contractlens_engine::check(&p, mapping)?;
            let ir = c.ir()?;
            let fx = match fixtures {
                Some(f) => {
                    contractlens_engine::project::parse_config::<contractlens_engine::FixtureFile>(
                        &read_text(f)?,
                        &f.display().to_string(),
                    )?
                    .fixtures
                }
                None => vec![],
            };
            let r = contractlens_engine::run_tests(ir, &fx, *samples, &[])?;
            let failed = !r.fixtures_failed.is_empty() || !r.differential_mismatches.is_empty();
            out.emit(serde_json::to_value(&r).expect("json"), || {
                let mut t = vec![format!(
                    "fixtures: {} passed, {} failed; differential ({}) cases: {}, mismatches: {}",
                    r.fixtures_passed,
                    r.fixtures_failed.len(),
                    r.backend,
                    r.differential_cases,
                    r.differential_mismatches.len()
                )];
                t.extend(r.fixtures_failed.iter().map(|f| format!("  FAIL {f}")));
                t.extend(r.differential_mismatches.iter().map(|m| {
                    format!("  MISMATCH {}", contractlens_core::value::canonical_json(m))
                }));
                t.join("\n")
            });
            Ok(if failed { exit::VIOLATION } else { exit::OK })
        }
        Cmd::Compose {
            chain,
            samples,
            allow_no_solver,
        } => {
            let p = project(cli)?;
            let comp = contractlens_engine::load_composition(chain)?;
            let base = chain.parent().map(Path::to_path_buf).unwrap_or_default();
            let mut stages = vec![];
            for s in &comp.stages {
                stages.push(contractlens_engine::check(&p, &base.join(s))?);
            }
            let warns = contractlens_engine::handoff_warnings(&stages);
            let o = contractlens_engine::VerifyOptions {
                profile: p.profile(),
                samples: *samples,
                keep_smt: true,
            };
            run_verification(
                &p,
                out,
                &stages,
                &comp.name,
                &o,
                *allow_no_solver,
                serde_json::json!({"warnings": warns}),
                &warns,
            )
        }
        Cmd::Drift {
            old,
            new,
            mapping,
            entity,
        } => {
            let p = project(cli)?;
            let a = p.import_file(old, None, false)?;
            let b = p.import_file(new, None, false)?;
            let checked = match mapping {
                Some(m) => Some(contractlens_engine::check(&p, m)?),
                None => None,
            };
            let ir = match &checked {
                Some(c) => Some(c.ir()?),
                None => None,
            };
            let mut r = contractlens_engine::drift_check(&a, &b, ir);
            if let Some(e) = entity {
                r.diff.changes.retain(|c| &c.entity == e);
                r.impacted.retain(|i| &i.entity == e);
            }
            out.emit(serde_json::to_value(&r).expect("json"), || {
                let mut t = vec![];
                for c in &r.diff.changes {
                    t.push(format!(
                        "{:<10} {}:{} {}",
                        format!("{:?}", c.impact).to_lowercase(),
                        c.entity,
                        if c.path.is_empty() { "/" } else { &c.path },
                        c.kind
                    ));
                }
                if t.is_empty() {
                    t.push("no semantic changes".into());
                }
                if mapping.is_some() {
                    t.push(if r.affected.is_empty() {
                        "mapping not affected".into()
                    } else {
                        format!(
                            "mapping affected by {} change(s): re-verify",
                            r.affected.len()
                        )
                    });
                    for i in &r.impacted {
                        t.push(format!(
                            "  {}:{} as {}: {}",
                            i.entity,
                            if i.path.is_empty() { "/" } else { &i.path },
                            i.role,
                            i.obligations.join(", ")
                        ));
                    }
                }
                t.join("\n")
            });
            Ok(r.exit)
        }
        Cmd::Bundle { cmd } => bundle_cmd(cli, out, cmd),
        Cmd::Fixtures {
            cmd:
                FixturesCmd::Export {
                    result,
                    mapping,
                    out: dst,
                    allow_unverified,
                },
        } => export_witness_fixtures(cli, out, result, mapping.as_deref(), dst, *allow_unverified),
        Cmd::Gate { result, strict } => {
            let p = project(cli)?;
            let s = store::load(&p.store_dir(), result)?;
            let solver = current_solver();
            let g = contractlens_engine::gate(
                &p,
                &s,
                *strict || p.policy().strict_gate,
                solver.as_ref(),
            );
            out.emit(serde_json::to_value(&g).expect("json"), || {
                let mut t = vec![format!(
                    "gate {} for result {} (verdict {}, {}{})",
                    if g.passed { "PASSED" } else { "FAILED" },
                    g.result_id,
                    g.verdict,
                    if g.strict { "strict" } else { "default" },
                    if g.stale { ", STALE" } else { "" }
                )];
                t.extend(g.reasons.iter().map(|r| format!("  - {r}")));
                t.join("\n")
            });
            Ok(g.exit)
        }
    }
}

/// Format tag of the files written by `fixtures export` (bumped on incompatible changes).
const WITNESS_FIXTURES_FORMAT: &str = "contractlens.io/v1 WitnessFixtures";

/// Remove the `{"$missing": true}` markers of witness JSON: absent fields are left out.
fn strip_missing(v: &serde_json::Value) -> Option<serde_json::Value> {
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

/// Indices of a witness's inputs that are source values (the others are target values,
/// which a forward fixture cannot run).
fn source_inputs(kind: &str, n: usize) -> Option<Vec<usize>> {
    match kind {
        "totality" | "target_validity" | "collision" | "roundtrip_left" | "lens_get_put" => {
            Some((0..n).collect())
        }
        "lens_put_get" => Some(vec![0]),
        // roundtrip_right witnesses are target values; unknown kinds are not guessed.
        _ => None,
    }
}

fn export_witness_fixtures(
    cli: &Cli,
    out: &Out,
    result: &str,
    mapping: Option<&Path>,
    dst: &Path,
    allow_unverified: bool,
) -> Res<u8> {
    use contractlens_engine::Fixture;
    let p = project(cli)?;
    let s = store::load(&p.store_dir(), result)?;
    let mpath = match mapping {
        Some(m) => m.to_path_buf(),
        None => match s.meta.mapping_paths.as_slice() {
            [one] => p.root.join(one),
            _ => {
                return Err(Failure::invalid(format!(
                    "result {} covers {} mappings; pass --mapping to choose the one whose behaviour is pinned",
                    s.meta.id,
                    s.meta.mapping_paths.len()
                )));
            }
        },
    };
    let c = contractlens_engine::check(&p, &mpath)?;
    let ir = c.ir()?;
    let digest = ir.digest();
    // Pinning the outputs of a rejected mapping would freeze the violation as "expected", so
    // a verified result for this exact IR is required regardless of the project policy.
    let (verified, _) = current_verified(&p, &digest);
    if verified.is_none() && !allow_unverified {
        return Err(Failure::new(
            exit::INVALID,
            "APPROVAL_REQUIRED",
            format!(
                "{} has no `verified` result; repair and verify it first (or pass --allow-unverified to pin unverified behaviour)",
                mpath.display()
            ),
        ));
    }
    let mut fixtures: Vec<Fixture> = vec![];
    let mut skipped: Vec<String> = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for o in &s.report.results {
        let w = match (&o.witness, &o.empirical) {
            (Some(w), _) if o.status == Status::Counterexample && w.validated => w,
            (_, Some(e))
                if e.status == contractlens_verify::EmpiricalStatus::TestedFail
                    && e.witness.as_ref().is_some_and(|w| w.validated) =>
            {
                e.witness.as_ref().expect("witness")
            }
            _ => continue,
        };
        let Some(idx) = source_inputs(&o.kind, w.inputs.len()) else {
            skipped.push(format!(
                "{} ({}): witness inputs are not source values",
                o.id, o.kind
            ));
            continue;
        };
        for i in idx {
            let Some(input) = strip_missing(&w.inputs[i]) else {
                continue;
            };
            if !seen.insert(contractlens_core::value::canonical_json(&input)) {
                continue;
            }
            let (expect, expect_error) = match contractlens_core::interp::forward_json(ir, &input) {
                Ok(y) => (Some(y), None),
                Err(e) => (None, Some(e.code.to_string())),
            };
            fixtures.push(Fixture {
                name: format!("witness {} input{} (result {})", o.id, i + 1, s.meta.id),
                input,
                expect,
                expect_error,
            });
        }
    }
    if fixtures.is_empty() {
        return Err(Failure::invalid(format!(
            "result {} has no validated witness with source inputs",
            s.meta.id
        )));
    }
    let rel = |q: &Path| {
        std::fs::canonicalize(q)
            .ok()
            .and_then(|a| {
                std::fs::canonicalize(&p.root)
                    .ok()
                    .and_then(|r| a.strip_prefix(r).ok().map(Path::to_path_buf))
            })
            .unwrap_or_else(|| q.to_path_buf())
            .display()
            .to_string()
            .replace('\\', "/")
    };
    let mut text = format!(
        "# {WITNESS_FIXTURES_FORMAT}\n# generated-by: contractlens {}\n# from-result: {} (verdict {}, IR {})\n# pinned-mapping: {} (IR {}, verified result {})\n# Inputs are the validated, minimized witnesses of the result above; expectations are the\n# outputs of the pinned mapping on them. Run with `contractlens test <mapping> --fixtures <file>`.\n",
        env!("CARGO_PKG_VERSION"),
        s.meta.id,
        s.report.verdict,
        s.meta.ir_digests.join(","),
        rel(&mpath),
        digest,
        verified.as_deref().unwrap_or("NONE (--allow-unverified)")
    );
    // JSON is valid YAML flow syntax; keep each value canonical and on one line.
    text.push_str("fixtures:\n");
    for f in &fixtures {
        let j = |v: &serde_json::Value| contractlens_core::value::canonical_json(v);
        text.push_str(&format!(
            "  - name: {}\n    input: {}\n",
            serde_json::Value::String(f.name.clone()),
            j(&f.input)
        ));
        match (&f.expect, &f.expect_error) {
            (Some(y), _) => text.push_str(&format!("    expect: {}\n", j(y))),
            (None, Some(code)) => text.push_str(&format!(
                "    expectError: {}\n",
                serde_json::Value::String(code.clone())
            )),
            (None, None) => {}
        }
    }
    // Round-trip through the fixture parser so a written file is always runnable.
    contractlens_engine::project::parse_config::<contractlens_engine::FixtureFile>(
        &text,
        &dst.display().to_string(),
    )?;
    if let Some(d) = dst.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).map_err(|e| Failure::infra(format!("{}: {e}", d.display())))?;
    }
    std::fs::write(dst, &text).map_err(|e| Failure::infra(format!("{}: {e}", dst.display())))?;
    out.emit(
        serde_json::json!({"fixtures": dst.display().to_string(), "format": WITNESS_FIXTURES_FORMAT,
            "fromResult": s.meta.id, "pinnedIrDigest": digest, "verifiedResult": verified,
            "count": fixtures.len(), "skipped": skipped}),
        || {
            let mut t = vec![format!(
                "wrote {} ({} fixture(s) from result {}, pinned to IR {})",
                dst.display(),
                fixtures.len(),
                s.meta.id,
                digest
            )];
            if verified.is_none() {
                t.push("note: pinned mapping has no verified result (--allow-unverified)".into());
            }
            t.extend(skipped.iter().map(|x| format!("skipped: {x}")));
            t.join("\n")
        },
    );
    Ok(exit::OK)
}

fn keys(p: &Project, files: &[PathBuf]) -> Res<Vec<bundle::VerifyingKey>> {
    let mut k = p.trusted_keys()?;
    for f in files {
        k.push(
            bundle::verifying_key_from_hex(&read_text(f)?)
                .map_err(|e| Failure::invalid(format!("{}: {e}", f.display())))?,
        );
    }
    Ok(k)
}

fn bundle_cmd(cli: &Cli, out: &Out, cmd: &BundleCmd) -> Res<u8> {
    let p = project(cli)?;
    match cmd {
        BundleCmd::Keygen { out: o } => {
            let k = bundle::generate_key().map_err(Failure::infra)?;
            let sk = o.with_extension("key");
            let pk = o.with_extension("pub");
            if sk.exists() {
                return Err(Failure::new(
                    exit::INVALID,
                    "CONFLICT",
                    format!("{} exists", sk.display()),
                ));
            }
            if let Some(d) = sk.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(d)
                    .map_err(|e| Failure::infra(format!("{}: {e}", d.display())))?;
            }
            std::fs::write(&sk, hex::encode(k.to_bytes()))
                .map_err(|e| Failure::infra(e.to_string()))?;
            std::fs::write(&pk, hex::encode(k.verifying_key().to_bytes()))
                .map_err(|e| Failure::infra(e.to_string()))?;
            let id = bundle::key_id(&k.verifying_key());
            out.emit(serde_json::json!({"secretKey": sk.display().to_string(), "publicKey": pk.display().to_string(), "keyId": id}), || {
                format!("wrote {} (keep secret) and {} (key id {id})", sk.display(), pk.display())
            });
            Ok(exit::OK)
        }
        BundleCmd::Export {
            result,
            key,
            out: dst,
            allow_unverified,
        } => {
            let s = store::load(&p.store_dir(), result)?;
            if s.report.verdict != "verified" && p.policy().require_verified && !allow_unverified {
                return Err(Failure::new(
                    exit::INVALID,
                    "APPROVAL_REQUIRED",
                    format!(
                        "result {} is {}; pass --allow-unverified to export its evidence",
                        s.meta.id, s.report.verdict
                    ),
                ));
            }
            let k = match key {
                Some(f) => {
                    Some(bundle::signing_key_from_hex(&read_text(f)?).map_err(Failure::invalid)?)
                }
                None => None,
            };
            let z = contractlens_engine::export_bundle(
                &s,
                k.as_ref(),
                contractlens_engine::solver().as_ref(),
            )?;
            let dst = dst.clone().unwrap_or_else(|| {
                PathBuf::from(format!("{}-{}.clbundle.zip", s.meta.name, s.meta.id))
            });
            std::fs::write(&dst, &z).map_err(|e| Failure::infra(e.to_string()))?;
            out.emit(serde_json::json!({"bundle": dst.display().to_string(), "sha256": contractlens_core::digest::sha256(&z), "signed": k.is_some()}), || {
                format!("wrote {} ({} bytes, {})", dst.display(), z.len(), if k.is_some() { "signed" } else { "UNSIGNED" })
            });
            Ok(exit::OK)
        }
        BundleCmd::Verify {
            bundle: b,
            trusted,
            allow_unsigned,
        } => {
            let z =
                std::fs::read(b).map_err(|e| Failure::invalid(format!("{}: {e}", b.display())))?;
            let ks = keys(&p, trusted)?;
            let require = !allow_unsigned && p.policy().require_signature;
            match bundle::verify(&z, &ks, require) {
                Ok(v) => {
                    out.emit(serde_json::json!({"valid": true, "manifest": v.manifest, "signedBy": v.signed_by}), || {
                        format!(
                            "bundle OK: {} (verdict {}, {} files, {})",
                            v.manifest.name,
                            v.manifest.verdict.clone().unwrap_or_default(),
                            v.manifest.files.len(),
                            v.signed_by.as_ref().map(|k| format!("signed by {k}")).unwrap_or_else(|| "unsigned".into())
                        )
                    });
                    Ok(exit::OK)
                }
                Err(e) => Err(Failure::new(exit::VIOLATION, "BUNDLE_INVALID", e)),
            }
        }
        BundleCmd::Replay {
            bundle: b,
            trusted,
            allow_unsigned,
        } => {
            let z =
                std::fs::read(b).map_err(|e| Failure::invalid(format!("{}: {e}", b.display())))?;
            let ks = keys(&p, trusted)?;
            let require = !allow_unsigned && p.policy().require_signature;
            // Replaying without the solver would turn every PROVED into an UNKNOWN "mismatch".
            let solver = Solver::from_env().map_err(|e| {
                Failure::infra(format!("solver unavailable: {e}; bundle replay re-runs the proofs and needs the pinned solver"))
            })?;
            let r = contractlens_engine::replay_bundle(&z, &ks, require, Some(&solver))?;
            out.emit(serde_json::to_value(&r).expect("json"), || {
                let mut t = vec![format!(
                    "replay of {}: recorded {}, replayed {}",
                    r.name, r.recorded_verdict, r.replayed_verdict
                )];
                t.extend(r.mismatches.iter().map(|m| format!("  MISMATCH {m}")));
                t.join("\n")
            });
            Ok(r.exit)
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    cancel::install();
    let out = Out {
        json: cli.json,
        report: cli.report.clone(),
    };
    match run(&cli, &out) {
        Ok(code) => ExitCode::from(code),
        Err(f) => {
            out.save(&serde_json::json!({"error": f}));
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({"error": f})).expect("json")
                );
            } else {
                eprintln!("error: {f}");
                for d in &f.diagnostics {
                    eprintln!("  {}", diag_line(d));
                }
            }
            ExitCode::from(f.exit)
        }
    }
}
