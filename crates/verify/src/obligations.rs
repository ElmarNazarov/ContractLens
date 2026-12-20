//! Proof obligations (CL-FR-18..22): generation, SMT checking, witness validation by the
//! reference interpreter, minimization and empirical fallback.
use crate::sample::{Rng, SeededGen};
use crate::smt::{
    Env, MAX_SMT_BYTES, Profile, R, Slot, Smt, StrTable, Sv, Unsupported, and, eq, imp, int, not,
    or,
};
use crate::solver::{Answer, Solver, SolverInfo};
use crate::witness::{Model, terms_of};
use contractlens_core::decimal::{parse_decimal, pow10};
use contractlens_core::dsl::Mode;
use contractlens_core::interp::{RtError, backward_value, complement_value, run_outputs, val_eq};
use contractlens_core::ir::{InvariantIr, Node, Op, PreserveIr, TransformIr};
use contractlens_core::schema::Ty;
use contractlens_core::value::{Value, canonical_json, check_value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Proved,
    Counterexample,
    Unknown,
    NotApplicable,
    InvalidDomain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EmpiricalStatus {
    TestedPass,
    TestedFail,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Witness {
    /// Concrete inputs (`{"$missing": true}` marks an absent field).
    pub inputs: Vec<serde_json::Value>,
    /// What the reference interpreter produced for them.
    pub observed: serde_json::Value,
    pub explanation: String,
    /// True when the reference interpreter reproduced the violation.
    pub validated: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Empirical {
    pub status: EmpiricalStatus,
    pub samples: usize,
    pub seed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<Witness>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ObligationResult {
    pub id: String,
    pub kind: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<Witness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empirical: Option<Empirical>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smt_digest: Option<String>,
    /// The exact SMT-LIB input (kept when `Verifier::keep_smt` is set, e.g. for bundles).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smt: Option<String>,
    pub elapsed_ms: u64,
    /// Proof scope: narrowings made by the proof profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub narrowed: Vec<String>,
    /// Over-approximated constraints (sound for PROVED; witnesses are re-validated).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub over_approximated: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub proved: usize,
    pub counterexample: usize,
    pub unknown: usize,
    pub not_applicable: usize,
    pub invalid_domain: usize,
    pub tested_pass: usize,
    pub tested_fail: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub kind: String,
    pub semantics: String,
    pub compiler: String,
    pub ir_digests: Vec<String>,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver: Option<SolverInfo>,
    pub profile: Profile,
    pub assumptions: Vec<String>,
    pub results: Vec<ObligationResult>,
    pub summary: Summary,
    /// Narrowings of the legal domain made by the proof profile that PROVED results depend
    /// on (spec §8.2). The runtime does not enforce them, so a non-empty list keeps the
    /// verdict from `verified`: the proof holds only for that subset of the contract.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub narrowed_scope: Vec<String>,
    /// `verified` (all applicable obligations PROVED over the whole legal domain),
    /// `rejected` (a validated counterexample, an empty domain or a failing test) or
    /// `inconclusive` (an UNKNOWN obligation, or proofs that hold only within `narrowedScope`).
    pub verdict: String,
}

impl Report {
    pub fn result(&self, id: &str) -> Option<&ObligationResult> {
        self.results.iter().find(|r| r.id == id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ob {
    DomainSat,
    Totality,
    TargetValidity,
    /// Preserved path `i` of stage `k` (paths of stage `k` are over its own source).
    Collision(usize, usize),
    /// Declared invariant or preserved relation `i` of stage `k`: R(input of stage k, output of
    /// stage k) holds for every legal input of the whole chain. The last field is the kind
    /// (`invariant` or `relation`).
    Invariant(usize, usize, &'static str),
    RoundtripLeft,
    RoundtripRight,
    /// The inverse (bijective) or put (lens) is defined on the whole declared target
    /// domain: roundtrip_right / lens_put_get only speak about values it accepts.
    InverseTotality,
    LensGetPut,
    LensPutGet,
    /// A law (`roundtrip_*`, `lens_*` or `inverse_totality`) that hop `k` of a mixed
    /// composition declares; it is not checked end to end and is always UNKNOWN.
    HopLaw(usize, &'static str),
}

impl Ob {
    fn kind(&self) -> &'static str {
        match self {
            Ob::DomainSat => "domain_sat",
            Ob::Totality => "totality",
            Ob::TargetValidity => "target_validity",
            Ob::Collision(..) => "collision",
            Ob::Invariant(_, _, kind) => kind,
            Ob::RoundtripLeft => "roundtrip_left",
            Ob::RoundtripRight => "roundtrip_right",
            Ob::InverseTotality => "inverse_totality",
            Ob::LensGetPut => "lens_get_put",
            Ob::LensPutGet => "lens_put_get",
            Ob::HopLaw(_, kind) => kind,
        }
    }
}

fn obligations_for(stages: &[TransformIr]) -> Vec<Ob> {
    let first = &stages[0];
    let mut obs = vec![Ob::DomainSat, Ob::Totality, Ob::TargetValidity];
    // Preserved paths of every hop are checked end to end (CL-FR-25).
    for (k, st) in stages.iter().enumerate() {
        for i in 0..st.preserve.len() {
            obs.push(Ob::Collision(k, i));
        }
    }
    // So are the declared invariants and preserved relations of every hop (CL-FR-10).
    for (k, st) in stages.iter().enumerate() {
        for (i, inv) in st.invariants.iter().enumerate() {
            let kind = if inv.id.starts_with("relation:") {
                "relation"
            } else {
                "invariant"
            };
            obs.push(Ob::Invariant(k, i, kind));
        }
    }
    if stages.len() == 1 {
        match first.mode {
            Mode::Bijective => {
                obs.extend([Ob::RoundtripLeft, Ob::RoundtripRight, Ob::InverseTotality])
            }
            Mode::Lens => obs.extend([Ob::LensGetPut, Ob::LensPutGet, Ob::InverseTotality]),
            _ => {}
        }
    } else if stages.iter().all(|s| s.mode == Mode::Bijective) {
        // A composition of bijections claims to be one: its laws are listed (and reported
        // UNKNOWN, see `precondition`) instead of being silently left out.
        obs.extend([Ob::RoundtripLeft, Ob::RoundtripRight]);
    } else if stages
        .iter()
        .all(|s| matches!(s.mode, Mode::Bijective | Mode::Lens))
    {
        obs.extend([Ob::LensGetPut, Ob::LensPutGet]);
    } else {
        // A mixed chain makes no end-to-end claim, but the laws its invertible hops declare
        // are listed (UNKNOWN, see `precondition`) instead of being silently left out.
        for (k, st) in stages.iter().enumerate() {
            let laws: &[&'static str] = match st.mode {
                Mode::Bijective => &["roundtrip_left", "roundtrip_right", "inverse_totality"],
                Mode::Lens => &["lens_get_put", "lens_put_get", "inverse_totality"],
                _ => &[],
            };
            obs.extend(laws.iter().map(|l| Ob::HopLaw(k, l)));
        }
    }
    obs
}

fn ob_id(stages: &[TransformIr], ob: &Ob) -> String {
    match ob {
        Ob::Collision(0, i) => format!("collision:{}", path_str(&stages[0].preserve[*i].path)),
        Ob::Collision(k, i) => format!(
            "collision@stage{k}:{}",
            path_str(&stages[*k].preserve[*i].path)
        ),
        Ob::Invariant(0, i, _) => stages[0].invariants[*i].id.clone(),
        Ob::Invariant(k, i, kind) => {
            let id = &stages[*k].invariants[*i].id;
            let name = id.split_once(':').map_or(id.as_str(), |(_, n)| n);
            format!("{kind}@stage{k}:{name}")
        }
        Ob::HopLaw(k, kind) => format!("{kind}@stage{k}"),
        o => o.kind().to_string(),
    }
}

/// The obligation ids a verification of `stages` checks, in order (no solving).
pub fn plan(stages: &[TransformIr]) -> Vec<String> {
    obligations_for(stages)
        .iter()
        .map(|ob| ob_id(stages, ob))
        .collect()
}

/// True when `ty` contains a construct that is not materialized in the symbolic input.
fn has_opaque(ty: &Ty) -> bool {
    match ty {
        Ty::Opaque { .. } | Ty::Ref { .. } => true,
        Ty::Record { fields, .. } => fields.iter().any(|f| has_opaque(&f.ty)),
        Ty::Vector { item, .. } => has_opaque(item),
        Ty::Nullable { of } => has_opaque(of),
        Ty::TaggedUnion { cases, .. } => cases
            .iter()
            .any(|c| !matches!(c.ty, Ty::Record { .. }) || has_opaque(&c.ty)),
        _ => false,
    }
}

/// True when a preserved path reaches (or contains) an opaque part of `ty`.
fn path_has_opaque(ty: &Ty, path: &[String]) -> bool {
    let mut cur = ty;
    for seg in path {
        let Ty::Record { fields, .. } = cur else {
            return has_opaque(cur);
        };
        match fields.iter().find(|f| &f.name == seg) {
            Some(f) => cur = &f.ty,
            None => return false,
        }
    }
    has_opaque(cur)
}

/// True when an invariant reads an opaque part of the source or target: neither the runtime
/// nor the encoding materializes it, so the invariant would be judged on a value nobody sees.
fn reads_opaque(inv: &InvariantIr, st: &TransformIr) -> bool {
    let operands = contractlens_core::invariant::operand_type(&st.source, &st.target);
    let mut found = false;
    inv.node.walk(&mut |n| {
        found |= has_opaque(&n.ty);
        if let Op::Field { path } = &n.op {
            found |= path_has_opaque(&operands, path);
        }
    });
    found
}

pub struct Verifier<'a> {
    pub solver: Option<&'a Solver>,
    pub profile: Profile,
    pub samples: usize,
    pub seed: u64,
    pub minimize: bool,
    pub keep_smt: bool,
    /// Cooperative cancellation, checked before each obligation; it also kills a running
    /// solver process.
    pub cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Progress callback: (obligation index, total, result).
    pub on_result: Option<Box<dyn Fn(usize, usize, &ObligationResult) + Send + Sync + 'a>>,
}

impl<'a> Verifier<'a> {
    pub fn new(solver: Option<&'a Solver>) -> Self {
        Verifier {
            solver,
            profile: Profile::default(),
            samples: 2000,
            seed: 20_240_601,
            minimize: true,
            keep_smt: false,
            cancel: None,
            on_result: None,
        }
    }

    pub fn verify(&self, ir: &TransformIr) -> Report {
        self.verify_chain(std::slice::from_ref(ir))
    }

    /// Verify a single mapping or a multi-hop composition `stages[0] ; stages[1] ; ...`.
    pub fn verify_chain(&self, stages: &[TransformIr]) -> Report {
        let ctx = Ctx::new(stages);
        let first = &stages[0];
        let obs = obligations_for(stages);
        let started = Instant::now();
        let mut results = vec![];
        let mut empty_domain = false;
        for (n, ob) in obs.iter().enumerate() {
            let id = ob_id(stages, ob);
            let t0 = Instant::now();
            let is_cancelled = || {
                self.cancel
                    .as_ref()
                    .is_some_and(|c| c.load(std::sync::atomic::Ordering::SeqCst))
            };
            let cancelled = is_cancelled();
            let pre = ctx.precondition(ob, &id);
            let mut r = if cancelled {
                unknown(&id, ob, "verification was cancelled")
            } else if empty_domain {
                na(&id, ob, "the legal source domain is empty")
            } else if n >= self.profile.max_obligations {
                unknown(&id, ob, "obligation limit of the proof profile reached")
            } else if started.elapsed().as_millis() as u64 > self.profile.total_budget_ms {
                unknown(&id, ob, "total verification budget exhausted")
            } else if let Some(p) = pre.clone() {
                p
            } else {
                self.check(&ctx, ob, &id)
            };
            // Target constraints the importer could not model are not part of the encoded
            // target validity: a proof of it says nothing about them (CL-FR-03).
            // Backward and put produce source values: for them the source plays that role.
            let side = match ob {
                Ob::TargetValidity => Some("target"),
                Ob::InverseTotality | Ob::LensPutGet => Some("source"),
                _ => None,
            };
            if let (Some(side), Status::Proved) = (side, r.status) {
                let unmodeled = unmodeled_on(stages, side);
                if !unmodeled.is_empty() {
                    r.status = Status::Unknown;
                    r.reason = Some(format!(
                        "outside the certified fragment: the {side} has constraints the proof does not model: {}",
                        unmodeled.join("; ")
                    ));
                }
            }
            // Obligations outside the model (see `precondition`) get no empirical run: the
            // interpreter sees the same gap (or the property is not encoded at all).
            if r.status == Status::Unknown
                && *ob != Ob::DomainSat
                && !is_cancelled()
                && pre.is_none()
            {
                let (e, stopped) = crate::plugin_ops::observed(|| self.empirical(&ctx, ob));
                r.empirical = e;
                if let (Some(why), Some(reason)) = (stopped, r.reason.as_mut()) {
                    reason.push_str(&why);
                }
            }
            if *ob == Ob::DomainSat && r.status == Status::InvalidDomain {
                empty_domain = true;
            }
            r.elapsed_ms = t0.elapsed().as_millis() as u64;
            if let Some(f) = &self.on_result {
                f(n, obs.len(), &r);
            }
            results.push(r);
        }
        let mut s = Summary::default();
        for r in &results {
            match r.status {
                Status::Proved => s.proved += 1,
                Status::Counterexample => s.counterexample += 1,
                Status::Unknown => s.unknown += 1,
                Status::NotApplicable => s.not_applicable += 1,
                Status::InvalidDomain => s.invalid_domain += 1,
            }
            match r.empirical.as_ref().map(|e| e.status) {
                Some(EmpiricalStatus::TestedPass) => s.tested_pass += 1,
                Some(EmpiricalStatus::TestedFail) => s.tested_fail += 1,
                None => {}
            }
        }
        // A narrowing of the domain is not enforced at runtime (spec §8.2): PROVED results
        // that rely on one do not cover the general contract. (An example found in the
        // subset still shows that the domain is not empty.)
        let narrowed_scope = dedup(
            results
                .iter()
                .filter(|r| r.status == Status::Proved && r.kind != Ob::DomainSat.kind())
                .flat_map(|r| r.narrowed.clone())
                .collect(),
        );
        let verdict = if s.counterexample + s.invalid_domain + s.tested_fail > 0 {
            "rejected"
        } else if s.unknown > 0 || !narrowed_scope.is_empty() {
            "inconclusive"
        } else {
            "verified"
        };
        let mut assumptions: Vec<String> =
            stages.iter().flat_map(|s| s.assumptions.clone()).collect();
        assumptions.dedup();
        Report {
            kind: "contractlens.verification-report/v1".into(),
            semantics: contractlens_core::SEMANTICS_VERSION.into(),
            compiler: contractlens_core::COMPILER_VERSION.into(),
            ir_digests: stages.iter().map(|s| s.digest()).collect(),
            mode: first.mode,
            solver: self.solver.map(|s| s.info.clone()),
            profile: self.profile.clone(),
            assumptions,
            results,
            summary: s,
            narrowed_scope,
            verdict: verdict.into(),
        }
    }

    fn check(&self, ctx: &Ctx, ob: &Ob, id: &str) -> ObligationResult {
        // Decided before encoding, so no simplification can prove around a plugin operation.
        if let Some(why) = crate::plugin_ops::unproved(ctx.stages, ob) {
            return unknown(id, ob, &why);
        }
        let q = match ctx.encode(ob, &self.profile) {
            Ok(q) => q,
            Err(u) => {
                let mut r = unknown(
                    id,
                    ob,
                    &format!(
                        "outside the certified fragment at {}: {}",
                        if u.at.is_empty() { "/" } else { &u.at },
                        u.reason
                    ),
                );
                r.narrowed = vec![];
                return r;
            }
        };
        let text = q.smt.text();
        let digest = contractlens_core::digest::sha256(text.as_bytes());
        let mut base = ObligationResult {
            id: id.into(),
            kind: ob.kind().into(),
            status: Status::Unknown,
            reason: None,
            witness: None,
            empirical: None,
            smt_digest: Some(digest),
            smt: if self.keep_smt {
                Some(text.clone())
            } else {
                None
            },
            elapsed_ms: 0,
            narrowed: dedup(q.smt.narrowed.clone()),
            over_approximated: dedup(q.smt.over_approx.clone()),
        };
        if text.len() > MAX_SMT_BYTES {
            base.smt = None;
            base.reason = Some(format!(
                "the encoding exceeds the size cap of the proof profile ({} bytes, at most {MAX_SMT_BYTES})",
                text.len()
            ));
            return base;
        }
        let Some(solver) = self.solver else {
            base.reason = Some("no SMT solver available".into());
            return base;
        };
        let mut terms = vec![];
        for (s, t) in &q.inputs {
            terms_of(s, t, &mut terms);
        }
        let cancel = self.cancel.as_deref();
        match solver.check_with(
            &text,
            &terms,
            self.profile.timeout_ms,
            self.profile.memory_mb,
            None,
            cancel,
        ) {
            // The violation query is unsatisfiable, but parts of the declared type were skipped
            // (as the runtime guard skips them): validity is not claimed over them.
            Answer::Unsat if claims_validity(ob) && !q.smt.unchecked.is_empty() => {
                base.reason = Some(format!(
                    "outside the certified fragment: {}",
                    dedup(q.smt.unchecked.clone()).join("; ")
                ));
            }
            Answer::Unsat => {
                base.status = if *ob == Ob::DomainSat {
                    Status::InvalidDomain
                } else {
                    Status::Proved
                };
                if *ob == Ob::DomainSat {
                    base.reason = Some(
                        "no value satisfies the schema constraints and approved domain rules"
                            .into(),
                    );
                }
            }
            Answer::Unknown(why) => base.reason = Some(why),
            Answer::Sat(vals) => {
                // Best model first; the original one is kept in case the minimized one does not
                // decode or is not confirmed.
                let mut models = vec![vals];
                if self.minimize && *ob != Ob::DomainSat && !q.numeric.is_empty() {
                    let obj = format!(
                        "(+ 0 {})",
                        q.numeric
                            .iter()
                            .map(|v| format!("(abs {v})"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                    if let Answer::Sat(v2) = solver.check_with(
                        &text,
                        &terms,
                        self.profile.timeout_ms.min(10_000),
                        self.profile.memory_mb,
                        Some(&obj),
                        cancel,
                    ) {
                        models.insert(0, v2);
                    }
                }
                for vals in models {
                    let model = Model::new(&terms, vals, &ctx.strings);
                    let decoded: Result<Vec<Value>, String> =
                        q.inputs.iter().map(|(s, t)| model.decode(s, t)).collect();
                    let inputs = match decoded {
                        Ok(i) => i,
                        Err(e) => {
                            // Never a counterexample built from substituted defaults.
                            if base.reason.is_none() {
                                base.reason =
                                    Some(format!("the solver model could not be decoded: {e}"));
                            }
                            continue;
                        }
                    };
                    let witness = |observed, explanation: String, validated| {
                        Some(Witness {
                            inputs: inputs.iter().map(Value::to_witness_json).collect(),
                            observed,
                            explanation,
                            validated,
                        })
                    };
                    if *ob == Ob::DomainSat {
                        let ok = check_value(&inputs[0], &ctx.stages[0].source, "").is_ok();
                        base.status = if ok { Status::Proved } else { Status::Unknown };
                        base.witness = witness(
                            serde_json::Value::Null,
                            "example of a legal source value".into(),
                            ok,
                        );
                        if !ok {
                            base.reason = Some(
                                "example rejected by the domain guard (over-approximated constraint)"
                                    .into(),
                            );
                        }
                        return base;
                    }
                    if let Some((observed, explanation)) = ctx.violates(ob, &inputs) {
                        base.status = Status::Counterexample;
                        base.reason = None;
                        base.witness = witness(observed, explanation, true);
                        return base;
                    }
                    base.reason = Some("solver model was not confirmed by the reference interpreter (spurious witness)".into());
                    base.witness = witness(
                        serde_json::Value::Null,
                        "unconfirmed candidate".into(),
                        false,
                    );
                }
            }
        }
        base
    }

    /// Bounded randomized testing with the reference interpreter (reported separately).
    fn empirical(&self, ctx: &Ctx, ob: &Ob) -> Option<Empirical> {
        if self.samples == 0 {
            return None;
        }
        // Branch-guided: the mapping's own constants are preferred, and lists longer than the
        // proof profile bound are drawn where the schema allows them (spec §8.2).
        let mut g = SeededGen {
            rng: Rng::new(self.seed),
            literals: &ctx.strings.lits,
            numbers: &ctx.numbers,
            beyond: Some(self.profile.max_vector_items),
        };
        let src = &ctx.stages[0].source;
        let mut n = 0;
        let fail =
            |n: usize, inputs: Vec<Value>, (observed, explanation): (serde_json::Value, String)| {
                Empirical {
                    status: EmpiricalStatus::TestedFail,
                    samples: n,
                    seed: self.seed,
                    witness: Some(Witness {
                        inputs: inputs.iter().map(Value::to_witness_json).collect(),
                        observed,
                        explanation,
                        validated: true,
                    }),
                }
            };
        match ob {
            Ob::Collision(k, i) => {
                let p = &ctx.stages[*k].preserve[*i];
                let mut buckets: BTreeMap<String, Vec<Value>> = BTreeMap::new();
                for _ in 0..self.samples {
                    let Some(x) = g.sample(src) else { continue };
                    n += 1;
                    let Ok(y) = run_chain(ctx.stages, &x) else {
                        continue;
                    };
                    let key = canonical_json(&y.to_json());
                    let b = buckets.entry(key).or_default();
                    let Ok(mx) = run_chain(&ctx.stages[..*k], &x) else {
                        continue;
                    };
                    for other in b.iter() {
                        let Ok(mo) = run_chain(&ctx.stages[..*k], other) else {
                            continue;
                        };
                        if !proj_eq(p, &mo, &mx) {
                            let inputs = vec![other.clone(), x.clone()];
                            if let Some(v) = ctx.violates(ob, &inputs) {
                                return Some(fail(n, inputs, v));
                            }
                        }
                    }
                    if b.len() < 8 {
                        b.push(x);
                    }
                }
            }
            Ob::RoundtripRight | Ob::InverseTotality if ctx.stages[0].mode != Mode::Lens => {
                let tgt = &ctx.stages[0].target;
                for _ in 0..self.samples {
                    let Some(y) = g.sample(tgt) else { continue };
                    n += 1;
                    if let Some(v) = ctx.violates(ob, std::slice::from_ref(&y)) {
                        return Some(fail(n, vec![y], v));
                    }
                }
            }
            Ob::LensPutGet | Ob::InverseTotality => {
                let tgt = &ctx.stages[0].target;
                for _ in 0..self.samples {
                    let (Some(x), Some(v)) = (g.sample(src), g.sample(tgt)) else {
                        continue;
                    };
                    n += 1;
                    let inputs = vec![x, v];
                    if let Some(r) = ctx.violates(ob, &inputs) {
                        return Some(fail(n, inputs, r));
                    }
                }
            }
            _ => {
                for _ in 0..self.samples {
                    let Some(x) = g.sample(src) else { continue };
                    n += 1;
                    if let Some(v) = ctx.violates(ob, std::slice::from_ref(&x)) {
                        return Some(fail(n, vec![x], v));
                    }
                }
            }
        }
        if n == 0 {
            return None;
        }
        Some(Empirical {
            status: EmpiricalStatus::TestedPass,
            samples: n,
            seed: self.seed,
            witness: None,
        })
    }
}

/// Unmodeled schema constraints (recorded by the compiler as assumptions) that may concern a
/// target. On a source they only widen the domain, which is sound; on a target they make the
/// encoded validity weaker than the real one. The assumption text does not always say which
/// side a constraint is on, so only those explicitly marked `source` are left out.
/// Unmodeled constraints of one side (`"source"` or `"target"`). Untagged entries (IR from an
/// older compiler) count for both sides, which is conservative.
fn unmodeled_on(stages: &[TransformIr], side: &str) -> Vec<String> {
    const MARK: &str = "unmodeled constraint ";
    const SUFFIX: &str = " is over-approximated in proofs";
    let other = if side == "target" {
        "source "
    } else {
        "target "
    };
    dedup(
        stages
            .iter()
            .flat_map(|s| &s.assumptions)
            .filter(|a| !a.starts_with(other))
            .filter_map(|a| {
                let a = a
                    .strip_prefix(side)
                    .and_then(|a| a.strip_prefix(' '))
                    .unwrap_or(a)
                    .strip_prefix(MARK)?;
                Some(a.strip_suffix(SUFFIX).unwrap_or(a).to_string())
            })
            .collect(),
    )
}

/// Obligations whose PROVED status says that a produced value is valid for a declared type.
fn claims_validity(ob: &Ob) -> bool {
    matches!(
        ob,
        Ob::TargetValidity | Ob::InverseTotality | Ob::LensPutGet
    )
}

/// Exact numeric constants of an expression as (units, scale).
fn collect_numbers(n: &Node, out: &mut Vec<(i128, u32)>) {
    n.walk(&mut |x| {
        let Op::Lit { value } = &x.op else { return };
        let text = match value {
            serde_json::Value::Number(v) => v.to_string(),
            serde_json::Value::String(v) if matches!(x.ty, Ty::Decimal { .. }) => v.clone(),
            _ => return,
        };
        if let Ok(c) = parse_decimal(&text)
            && !out.contains(&c)
        {
            out.push(c);
        }
    });
}

fn dedup(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v.dedup();
    v
}

fn path_str(p: &[String]) -> String {
    p.join(".")
}

fn na(id: &str, ob: &Ob, why: &str) -> ObligationResult {
    let mut r = unknown(id, ob, why);
    r.status = Status::NotApplicable;
    r
}

fn unknown(id: &str, ob: &Ob, why: &str) -> ObligationResult {
    ObligationResult {
        id: id.into(),
        kind: ob.kind().into(),
        status: Status::Unknown,
        reason: Some(why.into()),
        witness: None,
        empirical: None,
        smt_digest: None,
        smt: None,
        elapsed_ms: 0,
        narrowed: vec![],
        over_approximated: vec![],
    }
}

/// Runtime path of a chain: domain guard of every later stage, transform, target check.
pub fn run_chain(stages: &[TransformIr], x: &Value) -> Result<Value, RtError> {
    let mut cur = x.clone();
    for (i, st) in stages.iter().enumerate() {
        if i > 0 {
            check_value(&cur, &st.source, "")
                .map_err(|e| RtError::new("E_DOMAIN", &format!("stage{i}:{}", e.at), e.message))?;
        }
        let out = run_outputs(&st.outputs, &cur, None)?;
        if i + 1 < stages.len() {
            check_value(&out, &st.target, "").map_err(|e| {
                RtError::new("E_TARGET_INVALID", &format!("stage{i}:{}", e.at), e.message)
            })?;
        }
        cur = out;
    }
    Ok(cur)
}

/// Equality of two source values on a preserved path, honoring equivalence classes and tolerance.
pub fn proj_eq(p: &PreserveIr, a: &Value, b: &Value) -> bool {
    let x = a.at_path(&p.path);
    let y = b.at_path(&p.path);
    if let (Some(classes), Value::Str(s), Value::Str(t)) = (&p.equiv, &x, &y) {
        let cls = |v: &String| classes.iter().position(|c| c.contains(v));
        return match (cls(s), cls(t)) {
            (Some(i), Some(k)) => i == k,
            _ => s == t,
        };
    }
    if let (Some((tol, ts)), Some((u, su)), Some((v, sv))) = (p.tolerance, x.num(), y.num()) {
        let s = su.max(sv).max(ts);
        let f = |n: i128, k: u32| n.checked_mul(pow10(s - k).unwrap_or(1));
        if let (Some(u), Some(v), Some(t)) = (f(u, su), f(v, sv), f(tol, ts)) {
            return (u - v).abs() <= t;
        }
    }
    val_eq(&x, &y)
}

/// Timestamp and date values are not re-validated by the encoding (`valid_v` trusts that they
/// come from values of the same type). A chain hand-off into such a field from another type
/// would make that trust unsound, so it is outside the fragment.
fn handoff_types_ok(prev: &Ty, next: &Ty) -> bool {
    match (prev, next) {
        (Ty::Timestamp { .. }, Ty::Timestamp { .. }) => prev.timestamp_within(next),
        (Ty::Date, Ty::Date) => true,
        (_, Ty::Timestamp { .. } | Ty::Date) => false,
        (Ty::Nullable { of }, next) => handoff_types_ok(of, next),
        (prev, Ty::Nullable { of }) => handoff_types_ok(prev, of),
        // A case the next hop does not have is rejected by the encoded guard; one the previous
        // hop does not have never arrives.
        (
            Ty::TaggedUnion {
                discriminator: dp,
                cases: pc,
            },
            Ty::TaggedUnion {
                discriminator: dn,
                cases: nc,
            },
        ) if dp == dn => nc.iter().all(|n| {
            pc.iter()
                .find(|p| p.tag == n.tag)
                .is_none_or(|p| handoff_types_ok(&p.ty, &n.ty))
        }),
        // A field the previous hop's record does not declare is absent if that record is
        // closed, but an open record may carry it with any value: then a temporal field of
        // the next source is not known to hold a parsed timestamp/date.
        (Ty::Record { fields: pf, closed }, Ty::Record { fields: nf, .. }) => {
            nf.iter()
                .all(|f| match pf.iter().find(|p| p.name == f.name) {
                    Some(p) => handoff_types_ok(&p.ty, &f.ty),
                    None => *closed || !has_temporal(&f.ty),
                })
        }
        (Ty::Vector { item: pi, .. }, Ty::Vector { item: ni, .. }) => handoff_types_ok(pi, ni),
        (_, Ty::Record { .. } | Ty::Vector { .. } | Ty::TaggedUnion { .. }) => !has_temporal(next),
        _ => true,
    }
}

fn has_temporal(ty: &Ty) -> bool {
    match ty {
        Ty::Timestamp { .. } | Ty::Date => true,
        Ty::Record { fields, .. } => fields.iter().any(|f| has_temporal(&f.ty)),
        Ty::Vector { item, .. } => has_temporal(item),
        Ty::Nullable { of } => has_temporal(of),
        Ty::TaggedUnion { cases, .. } => cases.iter().any(|c| has_temporal(&c.ty)),
        _ => false,
    }
}

fn err_json(e: &RtError) -> serde_json::Value {
    serde_json::json!({"error": {"code": e.code, "at": e.at, "message": e.message}})
}

struct Query {
    smt: Smt,
    inputs: Vec<(Slot, Ty)>,
    numeric: Vec<String>,
}

struct Ctx<'s> {
    stages: &'s [TransformIr],
    strings: StrTable,
    /// Numeric constants of the mappings and their invariants (empirical test seeds).
    numbers: Vec<(i128, u32)>,
}

fn numeric_vars(v: &Sv, out: &mut Vec<String>) {
    match v {
        Sv::N { t, .. } if t.starts_with('v') => out.push(t.clone()),
        Sv::Rec(m) => m.values().for_each(|s| numeric_vars(&s.v, out)),
        Sv::Vec { len, items } => {
            if len.starts_with('v') {
                out.push(len.clone());
            }
            items.iter().for_each(|s| numeric_vars(&s.v, out));
        }
        Sv::Union { cases, .. } => cases
            .iter()
            .flat_map(|c| c.fields.values())
            .for_each(|s| numeric_vars(&s.v, out)),
        _ => {}
    }
}

fn present(v: Sv) -> Slot {
    Slot {
        pres: "true".into(),
        null: "false".into(),
        v,
    }
}

/// Mirror of `InvariantIr::holds`: the invariant evaluates, without error, to `true`. Missing,
/// null, false and evaluation errors are violations.
pub(crate) fn encode_invariant(smt: &mut Smt, inv: &InvariantIr, operands: &Slot) -> R<String> {
    let mut env = Env {
        input: operands,
        complement: None,
        items: vec![],
    };
    let r = smt.encode(&inv.node, &mut env)?;
    let Sv::B(value) = &r.slot.v else {
        return Err(Unsupported {
            at: inv.at.clone(),
            reason: "the invariant does not evaluate to a boolean".into(),
        });
    };
    Ok(and(&[
        not(&r.err),
        r.slot.pres.clone(),
        not(&r.slot.null),
        value.clone(),
    ]))
}

impl<'s> Ctx<'s> {
    fn new(stages: &'s [TransformIr]) -> Self {
        let mut strings = StrTable::new();
        let mut numbers = vec![];
        for st in stages {
            strings.collect_ty(&st.source);
            strings.collect_ty(&st.target);
            for o in st.outputs.iter().chain(st.inverse.iter().flatten()) {
                strings.collect_node(&o.node);
                collect_numbers(&o.node, &mut numbers);
            }
            for inv in &st.invariants {
                strings.collect_node(&inv.node);
                collect_numbers(&inv.node, &mut numbers);
            }
            if let Some(c) = &st.complement {
                strings.collect_ty(&c.ty);
            }
            for p in &st.preserve {
                for c in p.equiv.iter().flatten() {
                    for v in c {
                        if strings.id(v).is_none() {
                            strings.lits.push(v.clone());
                        }
                    }
                }
            }
        }
        Ctx {
            stages,
            strings,
            numbers,
        }
    }

    /// Obligations that cannot be modelled faithfully are UNKNOWN before any solving: they
    /// are never PROVED vacuously and never NOT_APPLICABLE (which the verdict ignores).
    fn precondition(&self, ob: &Ob, id: &str) -> Option<ObligationResult> {
        let ir = &self.stages[0];
        let inverse_law = matches!(
            ob,
            Ob::RoundtripLeft
                | Ob::RoundtripRight
                | Ob::LensGetPut
                | Ob::LensPutGet
                | Ob::InverseTotality
        );
        match ob {
            Ob::HopLaw(k, _) => Some(unknown(
                id,
                ob,
                &format!(
                    "hop {k} declares {} mode, but its laws are not checked inside a composition with hops that are not invertible (verify the hop on its own)",
                    if self.stages[*k].mode == Mode::Lens {
                        "lens"
                    } else {
                        "bijective"
                    }
                ),
            )),
            Ob::Collision(k, i) => {
                let st = &self.stages[*k];
                let p = &st.preserve[*i].path;
                path_has_opaque(&st.source, p).then(|| {
                    unknown(
                        id,
                        ob,
                        &format!(
                            "outside the certified fragment: preserved path '{}' has an opaque or unsupported schema part that the proof does not model",
                            path_str(p)
                        ),
                    )
                })
            }
            Ob::Invariant(k, i, _) => {
                let st = &self.stages[*k];
                reads_opaque(&st.invariants[*i], st).then(|| {
                    unknown(
                        id,
                        ob,
                        "outside the certified fragment: the invariant reads an opaque or unsupported schema part that the proof does not model",
                    )
                })
            }
            _ if inverse_law && self.stages.len() > 1 => Some(unknown(
                id,
                ob,
                "the inverse laws of a composition are not encoded (each hop must be verified on its own)",
            )),
            _ if inverse_law && ir.inverse.is_none() => {
                // The mode declares these laws: a missing inverse leaves them unchecked.
                let mut why = "the mapping has no inverse, so the laws of its mode are not checked"
                    .to_string();
                if !ir.inverse_unavailable.is_empty() {
                    why = format!(
                        "no inverse could be synthesized for: {}; the laws of the mode are not checked",
                        ir.inverse_unavailable.join(", ")
                    );
                }
                Some(unknown(id, ob, &why))
            }
            _ if inverse_law && (has_opaque(&ir.source) || has_opaque(&ir.target)) => {
                Some(unknown(
                    id,
                    ob,
                    "outside the certified fragment: the source or target schema has an opaque or unsupported part that the proof does not model",
                ))
            }
            _ => None,
        }
    }

    fn declare_input(smt: &mut Smt, ty: &Ty, at: &str) -> R<Slot> {
        let (s, d) = smt.declare(ty, true, false, at)?;
        smt.assert(d);
        Ok(s)
    }

    /// Forward through every stage: (result, error condition, final target validity).
    fn forward(&self, smt: &mut Smt, x: &Slot) -> R<(Slot, String, String)> {
        let (y, err, valid, _) = self.forward_hops(smt, x)?;
        Ok((y, err, valid))
    }

    /// As `forward`, also returning the input of every stage (`hops[0]` is `x`).
    fn forward_hops(&self, smt: &mut Smt, x: &Slot) -> R<(Slot, String, String, Vec<Slot>)> {
        let mut cur = x.clone();
        let mut err = "false".to_string();
        let n = self.stages.len();
        let mut valid = "true".to_string();
        let mut hops = vec![];
        for (i, st) in self.stages.iter().enumerate() {
            hops.push(cur.clone());
            if i > 0 {
                let prev = &self.stages[i - 1].target;
                if !handoff_types_ok(prev, &st.source) {
                    return Err(Unsupported {
                        at: format!("stage{i}"),
                        reason:
                            "hand-off into a timestamp or date field from a value of another type"
                                .into(),
                    });
                }
                let d = smt.valid(&cur, true, false, &st.source, &format!("stage{i}"))?;
                err = or(&[err, not(&d)]);
            }
            let mut env = Env {
                input: &cur,
                complement: None,
                items: vec![],
            };
            let r = smt.outputs(&st.outputs, &mut env)?;
            err = or(&[err, r.err]);
            let v = smt.valid(
                &r.slot,
                true,
                false,
                &st.target,
                &format!("stage{i}/target"),
            )?;
            if i + 1 < n {
                err = or(&[err, not(&v)]);
            } else {
                valid = v;
            }
            cur = r.slot;
        }
        Ok((cur, err, valid, hops))
    }

    fn backward(&self, smt: &mut Smt, y: &Slot, comp: Option<&Slot>) -> R<(Slot, String, String)> {
        let ir = &self.stages[0];
        let inv = ir.inverse.as_ref().ok_or(Unsupported {
            at: "/inverse".into(),
            reason: "no inverse".into(),
        })?;
        let mut env = Env {
            input: y,
            complement: comp,
            items: vec![],
        };
        let r = smt.outputs(inv, &mut env)?;
        let v = smt.valid(&r.slot, true, false, &ir.source, "/inverse")?;
        Ok((r.slot, r.err, v))
    }

    /// Complement projection of a source slot (mirror of `interp::complement_value`).
    fn project(&self, smt: &mut Smt, x: &Slot) -> R<Slot> {
        let ir = &self.stages[0];
        let c = ir.complement.as_ref().ok_or(Unsupported {
            at: "/complement".into(),
            reason: "no complement".into(),
        })?;
        let mut root = present(Sv::Rec(BTreeMap::new()));
        for p in &c.fields {
            let v = smt.nav(x.clone(), p, "/complement")?;
            let mut cur = &mut root;
            for (k, seg) in p.iter().enumerate() {
                let Sv::Rec(m) = &mut cur.v else {
                    return Err(Unsupported {
                        at: "/complement".into(),
                        reason: "overlapping complement paths".into(),
                    });
                };
                if k + 1 == p.len() {
                    m.insert(seg.clone(), v.clone());
                    break;
                }
                cur = m
                    .entry(seg.clone())
                    .or_insert_with(|| present(Sv::Rec(BTreeMap::new())));
            }
        }
        Ok(root)
    }

    fn proj_neq(&self, smt: &mut Smt, p: &PreserveIr, a: &Slot, b: &Slot) -> R<String> {
        let x = smt.nav(a.clone(), &p.path, "/preserve")?;
        let y = smt.nav(b.clone(), &p.path, "/preserve")?;
        let same_shape = and(&[eq(&x.pres, &y.pres), eq(&x.null, &y.null)]);
        let both = and(&[x.pres.clone(), not(&x.null), y.pres.clone(), not(&y.null)]);
        let ve = match (&p.equiv, &p.tolerance, &x.v, &y.v) {
            (Some(classes), _, Sv::S { id: i1, .. }, Sv::S { id: i2, .. }) => {
                let cls = |id: &str| {
                    let mut t = format!("(+ {id} 1000000)");
                    for (ci, c) in classes.iter().enumerate().rev() {
                        let conds: Vec<String> = c
                            .iter()
                            .filter_map(|v| self.strings.id(v))
                            .map(|k| eq(id, &k.to_string()))
                            .collect();
                        t = format!("(ite {} {ci} {t})", or(&conds));
                    }
                    t
                };
                eq(&cls(i1), &cls(i2))
            }
            (_, Some((tol, ts)), Sv::N { t: u, scale: su }, Sv::N { t: v, scale: sv }) => {
                let s = (*su).max(*sv).max(*ts);
                let m = |k: u32| pow10(s - k).unwrap_or(1);
                format!(
                    "(<= (abs (- (* {u} {}) (* {v} {}))) {})",
                    int(m(*su)),
                    int(m(*sv)),
                    int(tol * m(*ts))
                )
            }
            _ => smt.eq_v(&x.v, &y.v),
        };
        Ok(not(&and(&[same_shape, imp(&both, &ve)])))
    }

    fn encode(&self, ob: &Ob, profile: &Profile) -> R<Query> {
        let ir = &self.stages[0];
        let mut smt = Smt::new(self.strings.clone(), profile.clone());
        let mut inputs = vec![];
        match ob {
            Ob::HopLaw(k, _) => {
                return Err(Unsupported {
                    at: format!("stage{k}"),
                    reason: "the laws of a hop are not encoded inside a composition".into(),
                });
            }
            Ob::DomainSat => {
                let x = Self::declare_input(&mut smt, &ir.source, "")?;
                inputs.push((x, ir.source.clone()));
            }
            Ob::Totality | Ob::TargetValidity => {
                let x = Self::declare_input(&mut smt, &ir.source, "")?;
                let (_, err, valid) = self.forward(&mut smt, &x)?;
                if *ob == Ob::Totality {
                    smt.assert(err);
                } else {
                    smt.assert(not(&err));
                    smt.assert(not(&valid));
                }
                inputs.push((x, ir.source.clone()));
            }
            Ob::Collision(k, i) => {
                let x1 = Self::declare_input(&mut smt, &ir.source, "")?;
                let x2 = Self::declare_input(&mut smt, &ir.source, "")?;
                let (y1, e1, _, h1) = self.forward_hops(&mut smt, &x1)?;
                let (y2, e2, _, h2) = self.forward_hops(&mut smt, &x2)?;
                smt.assert(not(&e1));
                smt.assert(not(&e2));
                let same = smt.eq_slot(&y1, &y2);
                smt.assert(same);
                let p = &self.stages[*k].preserve[*i];
                let neq = self.proj_neq(&mut smt, p, &h1[*k], &h2[*k])?;
                smt.assert(neq);
                inputs.push((x1, ir.source.clone()));
                inputs.push((x2, ir.source.clone()));
            }
            Ob::Invariant(k, i, _) => {
                let x = Self::declare_input(&mut smt, &ir.source, "")?;
                let (y, err, _, hops) = self.forward_hops(&mut smt, &x)?;
                smt.assert(not(&err));
                // R(input of hop k, output of hop k); the output of a hop is the next input.
                let operands = present(Sv::Rec(BTreeMap::from([
                    (InvariantIr::SRC.to_string(), hops[*k].clone()),
                    (
                        InvariantIr::OUT.to_string(),
                        hops.get(k + 1).unwrap_or(&y).clone(),
                    ),
                ])));
                let holds = encode_invariant(&mut smt, &self.stages[*k].invariants[*i], &operands)?;
                smt.assert(not(&holds));
                inputs.push((x, ir.source.clone()));
            }
            Ob::RoundtripLeft => {
                let x = Self::declare_input(&mut smt, &ir.source, "")?;
                let (y, e, _) = self.forward(&mut smt, &x)?;
                smt.assert(not(&e));
                let (b, eb, vb) = self.backward(&mut smt, &y, None)?;
                let same = smt.eq_slot(&b, &x);
                smt.assert(or(&[eb, not(&vb), not(&same)]));
                inputs.push((x, ir.source.clone()));
            }
            Ob::RoundtripRight => {
                let y = Self::declare_input(&mut smt, &ir.target, "")?;
                let (b, eb, vb) = self.backward(&mut smt, &y, None)?;
                smt.assert(not(&eb));
                smt.assert(vb);
                let (z, ez, _) = self.forward(&mut smt, &b)?;
                let same = smt.eq_slot(&z, &y);
                smt.assert(or(&[ez, not(&same)]));
                inputs.push((y, ir.target.clone()));
            }
            Ob::InverseTotality if ir.mode == Mode::Lens => {
                // put(v, c(x)) is defined and legal for every legal source x and view v.
                let x = Self::declare_input(&mut smt, &ir.source, "")?;
                let v = Self::declare_input(&mut smt, &ir.target, "")?;
                let c = self.project(&mut smt, &x)?;
                let (_, ep, vp) = self.backward(&mut smt, &v, Some(&c))?;
                smt.assert(or(&[ep, not(&vp)]));
                inputs.push((x, ir.source.clone()));
                inputs.push((v, ir.target.clone()));
            }
            Ob::InverseTotality => {
                // g(y) is defined and legal for every legal target y (surjectivity on E).
                let y = Self::declare_input(&mut smt, &ir.target, "")?;
                let (_, eb, vb) = self.backward(&mut smt, &y, None)?;
                smt.assert(or(&[eb, not(&vb)]));
                inputs.push((y, ir.target.clone()));
            }
            Ob::LensGetPut => {
                let x = Self::declare_input(&mut smt, &ir.source, "")?;
                let (y, e, _) = self.forward(&mut smt, &x)?;
                smt.assert(not(&e));
                let c = self.project(&mut smt, &x)?;
                let (p, ep, vp) = self.backward(&mut smt, &y, Some(&c))?;
                let same = smt.eq_slot(&p, &x);
                smt.assert(or(&[ep, not(&vp), not(&same)]));
                inputs.push((x, ir.source.clone()));
            }
            Ob::LensPutGet => {
                let x = Self::declare_input(&mut smt, &ir.source, "")?;
                let (_, e, _) = self.forward(&mut smt, &x)?;
                smt.assert(not(&e));
                let v = Self::declare_input(&mut smt, &ir.target, "")?;
                let c = self.project(&mut smt, &x)?;
                let (p, ep, vp) = self.backward(&mut smt, &v, Some(&c))?;
                smt.assert(not(&ep));
                smt.assert(vp);
                let (z, ez, _) = self.forward(&mut smt, &p)?;
                let same = smt.eq_slot(&z, &v);
                smt.assert(or(&[ez, not(&same)]));
                inputs.push((x, ir.source.clone()));
                inputs.push((v, ir.target.clone()));
            }
        }
        let mut numeric = vec![];
        for (s, _) in &inputs {
            numeric_vars(&s.v, &mut numeric);
        }
        Ok(Query {
            smt,
            inputs,
            numeric,
        })
    }

    /// For a chain, the first hop after which two inputs can no longer be told apart (the
    /// loss path of CL-FR-25); empty for a single mapping.
    fn loss_hop(&self, from: usize, a: &Value, b: &Value) -> String {
        let n = self.stages.len();
        if n < 2 {
            return String::new();
        }
        for j in from..n {
            let (Ok(ya), Ok(yb)) = (
                run_chain(&self.stages[..=j], a),
                run_chain(&self.stages[..=j], b),
            ) else {
                return String::new();
            };
            if val_eq(&ya, &yb) {
                return format!("; first lost at hop {} of {n}", j + 1);
            }
        }
        String::new()
    }

    /// Re-run a candidate through the reference interpreter. Returns the observed outcome
    /// and an explanation when the violation is reproduced.
    fn violates(&self, ob: &Ob, inputs: &[Value]) -> Option<(serde_json::Value, String)> {
        let ir = &self.stages[0];
        let in_d = |x: &Value| check_value(x, &ir.source, "").is_ok();
        let in_e = |y: &Value| check_value(y, &ir.target, "").is_ok();
        match ob {
            Ob::DomainSat | Ob::HopLaw(..) => None,
            Ob::Totality => {
                let x = &inputs[0];
                if !in_d(x) {
                    return None;
                }
                match run_chain(self.stages, x) {
                    Err(e) => Some((
                        err_json(&e),
                        format!("a legal input fails at runtime with {} at {}", e.code, e.at),
                    )),
                    Ok(_) => None,
                }
            }
            Ob::TargetValidity => {
                let x = &inputs[0];
                if !in_d(x) {
                    return None;
                }
                let y = run_chain(self.stages, x).ok()?;
                let last = self.stages.last().expect("stage");
                match check_value(&y, &last.target, "") {
                    Err(e) => Some((
                        y.to_witness_json(),
                        format!(
                            "output violates the target schema at {}: {}",
                            e.at, e.message
                        ),
                    )),
                    Ok(()) => None,
                }
            }
            Ob::Collision(k, i) => {
                let (a, b) = (&inputs[0], &inputs[1]);
                if !in_d(a) || !in_d(b) {
                    return None;
                }
                let ya = run_chain(self.stages, a).ok()?;
                let yb = run_chain(self.stages, b).ok()?;
                // Inputs of stage k (the preserved path is over that stage's source).
                let ma = run_chain(&self.stages[..*k], a).ok()?;
                let mb = run_chain(&self.stages[..*k], b).ok()?;
                let p = &self.stages[*k].preserve[*i];
                if val_eq(&ya, &yb) && !proj_eq(p, &ma, &mb) {
                    let show = |v: &Value| canonical_json(&v.at_path(&p.path).to_witness_json());
                    let at = if *k == 0 {
                        String::new()
                    } else {
                        format!(" of stage {k}")
                    };
                    Some((
                        ya.to_witness_json(),
                        format!(
                            "two legal inputs differ in preserved field '{}'{at} ({} vs {}) but produce the same target{}",
                            path_str(&p.path),
                            show(&ma),
                            show(&mb),
                            self.loss_hop(*k, a, b)
                        ),
                    ))
                } else {
                    None
                }
            }
            Ob::Invariant(k, i, kind) => {
                let x = &inputs[0];
                if !in_d(x) {
                    return None;
                }
                run_chain(self.stages, x).ok()?;
                let src = run_chain(&self.stages[..*k], x).ok()?;
                let out = run_chain(&self.stages[..=*k], x).ok()?;
                let inv = &self.stages[*k].invariants[*i];
                let name = inv.id.split_once(':').map_or(inv.id.as_str(), |(_, n)| n);
                let what = if *kind == "relation" {
                    format!("the declared relation of preserved field '{name}'")
                } else {
                    format!("the declared invariant '{name}'")
                };
                let at = if self.stages.len() > 1 {
                    format!(" of stage {k}")
                } else {
                    String::new()
                };
                match inv.holds(&src, &out) {
                    Ok(true) => None,
                    Ok(false) => Some((
                        out.to_witness_json(),
                        format!("{what}{at} does not hold between this input and its output"),
                    )),
                    Err(e) => Some((
                        out.to_witness_json(),
                        format!(
                            "{what}{at} cannot be evaluated for this input and its output ({} at {})",
                            e.code, e.at
                        ),
                    )),
                }
            }
            Ob::InverseTotality if ir.mode == Mode::Lens => {
                let (x, v) = (&inputs[0], &inputs[1]);
                if !in_d(x) || !in_e(v) {
                    return None;
                }
                let c = complement_value(ir, x);
                match backward_value(ir, v, c.as_ref()) {
                    Err(e) => Some((
                        err_json(&e),
                        format!("put(v, c(x)) fails on a legal view with {}", e.code),
                    )),
                    Ok(p) if !in_d(&p) => Some((
                        p.to_witness_json(),
                        "put(v, c(x)) is outside the legal source domain".into(),
                    )),
                    Ok(_) => None,
                }
            }
            Ob::InverseTotality => {
                let y = &inputs[0];
                if !in_e(y) {
                    return None;
                }
                match backward_value(ir, y, None) {
                    Err(e) => Some((
                        err_json(&e),
                        format!(
                            "a legal target value has no preimage: the inverse fails with {} (the mapping is not onto the target domain)",
                            e.code
                        ),
                    )),
                    Ok(b) if !in_d(&b) => Some((
                        b.to_witness_json(),
                        "the inverse image of a legal target value is outside the legal source domain".into(),
                    )),
                    Ok(_) => None,
                }
            }
            Ob::RoundtripLeft => {
                let x = &inputs[0];
                if !in_d(x) {
                    return None;
                }
                let y = run_chain(self.stages, x).ok()?;
                match backward_value(ir, &y, None) {
                    Err(e) => Some((
                        err_json(&e),
                        format!("inverse fails on a forward image with {}", e.code),
                    )),
                    Ok(b) if !val_eq(&b, x) => Some((
                        b.to_witness_json(),
                        "inverse(forward(x)) differs from x".into(),
                    )),
                    Ok(_) => None,
                }
            }
            Ob::RoundtripRight => {
                let y = &inputs[0];
                if !in_e(y) {
                    return None;
                }
                let b = backward_value(ir, y, None).ok()?;
                match run_chain(self.stages, &b) {
                    Err(e) => Some((
                        err_json(&e),
                        format!("forward fails on an inverse image with {}", e.code),
                    )),
                    Ok(z) if !val_eq(&z, y) => Some((
                        z.to_witness_json(),
                        "forward(inverse(y)) differs from y".into(),
                    )),
                    Ok(_) => None,
                }
            }
            Ob::LensGetPut => {
                let x = &inputs[0];
                if !in_d(x) {
                    return None;
                }
                let y = run_chain(self.stages, x).ok()?;
                let c = complement_value(ir, x);
                match backward_value(ir, &y, c.as_ref()) {
                    Err(e) => Some((err_json(&e), format!("put(get(x)) fails with {}", e.code))),
                    Ok(p) if !val_eq(&p, x) => Some((
                        p.to_witness_json(),
                        "GetPut violated: put(get(x), c(x)) differs from x".into(),
                    )),
                    Ok(_) => None,
                }
            }
            Ob::LensPutGet => {
                let (x, v) = (&inputs[0], &inputs[1]);
                if !in_d(x) || !in_e(v) {
                    return None;
                }
                run_chain(self.stages, x).ok()?;
                let c = complement_value(ir, x);
                let p = backward_value(ir, v, c.as_ref()).ok()?;
                match run_chain(self.stages, &p) {
                    Err(e) => Some((err_json(&e), format!("get(put(v)) fails with {}", e.code))),
                    Ok(z) if !val_eq(&z, v) => Some((
                        z.to_witness_json(),
                        "PutGet violated: get(put(v, c)) differs from v".into(),
                    )),
                    Ok(_) => None,
                }
            }
        }
    }
}
