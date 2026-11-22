//! Proof obligations (CL-FR-18..22): generation, SMT checking, witness validation by the
//! reference interpreter, minimization and empirical fallback.
use crate::sample::{Gen, Rng};
use crate::smt::{
    Env, Profile, R, Slot, Smt, StrTable, Sv, Unsupported, and, eq, imp, int, not, or,
};
use crate::solver::{Answer, Solver, SolverInfo};
use crate::witness::{Model, terms_of};
use contractlens_core::decimal::pow10;
use contractlens_core::dsl::Mode;
use contractlens_core::interp::{RtError, backward_value, complement_value, run_outputs, val_eq};
use contractlens_core::ir::{PreserveIr, TransformIr};
use contractlens_core::schema::Ty;
use contractlens_core::value::{Value, canonical_json, check_value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Proved,
    Counterexample,
    Unknown,
    NotApplicable,
    InvalidDomain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EmpiricalStatus {
    TestedPass,
    TestedFail,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
#[serde(rename_all = "camelCase")]
pub struct Empirical {
    pub status: EmpiricalStatus,
    pub samples: usize,
    pub seed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<Witness>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    /// `verified` (all applicable obligations PROVED), `rejected` (a validated
    /// counterexample, an empty domain or a failing test) or `inconclusive`.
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
    Collision(usize),
    RoundtripLeft,
    RoundtripRight,
    LensGetPut,
    LensPutGet,
}

impl Ob {
    fn kind(&self) -> &'static str {
        match self {
            Ob::DomainSat => "domain_sat",
            Ob::Totality => "totality",
            Ob::TargetValidity => "target_validity",
            Ob::Collision(_) => "collision",
            Ob::RoundtripLeft => "roundtrip_left",
            Ob::RoundtripRight => "roundtrip_right",
            Ob::LensGetPut => "lens_get_put",
            Ob::LensPutGet => "lens_put_get",
        }
    }
}

fn obligations_for(stages: &[TransformIr]) -> Vec<Ob> {
    let first = &stages[0];
    let mut obs = vec![Ob::DomainSat, Ob::Totality, Ob::TargetValidity];
    for i in 0..first.preserve.len() {
        obs.push(Ob::Collision(i));
    }
    if stages.len() == 1 {
        match first.mode {
            Mode::Bijective => obs.extend([Ob::RoundtripLeft, Ob::RoundtripRight]),
            Mode::Lens => obs.extend([Ob::LensGetPut, Ob::LensPutGet]),
            _ => {}
        }
    }
    obs
}

/// The obligation ids a verification of `stages` checks, in order (no solving).
pub fn plan(stages: &[TransformIr]) -> Vec<String> {
    obligations_for(stages)
        .iter()
        .map(|ob| match ob {
            Ob::Collision(i) => format!("collision:{}", path_str(&stages[0].preserve[*i].path)),
            o => o.kind().to_string(),
        })
        .collect()
}

pub struct Verifier<'a> {
    pub solver: Option<&'a Solver>,
    pub profile: Profile,
    pub samples: usize,
    pub seed: u64,
    pub minimize: bool,
    pub keep_smt: bool,
    /// Cooperative cancellation, checked before each obligation.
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
            let id = match ob {
                Ob::Collision(i) => format!("collision:{}", path_str(&first.preserve[*i].path)),
                o => o.kind().to_string(),
            };
            let t0 = Instant::now();
            let cancelled = self
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(std::sync::atomic::Ordering::SeqCst));
            let mut r = if cancelled {
                unknown(&id, ob, "verification was cancelled")
            } else if empty_domain {
                na(&id, ob, "the legal source domain is empty")
            } else if n >= self.profile.max_obligations {
                unknown(&id, ob, "obligation limit of the proof profile reached")
            } else if started.elapsed().as_millis() as u64 > self.profile.total_budget_ms {
                unknown(&id, ob, "total verification budget exhausted")
            } else {
                self.check(&ctx, ob, &id)
            };
            if r.status == Status::Unknown && *ob != Ob::DomainSat && !cancelled {
                r.empirical = self.empirical(&ctx, ob);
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
        let verdict = if s.counterexample + s.invalid_domain + s.tested_fail > 0 {
            "rejected"
        } else if s.unknown > 0 {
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
            verdict: verdict.into(),
        }
    }

    fn check(&self, ctx: &Ctx, ob: &Ob, id: &str) -> ObligationResult {
        if let Some(r) = ctx.precondition(ob, id) {
            return r;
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
        let Some(solver) = self.solver else {
            base.reason = Some("no SMT solver available".into());
            return base;
        };
        let mut terms = vec![];
        for (s, t) in &q.inputs {
            terms_of(s, t, &mut terms);
        }
        match solver.check(
            &text,
            &terms,
            self.profile.timeout_ms,
            self.profile.memory_mb,
            None,
        ) {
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
                let mut vals = vals;
                if self.minimize && *ob != Ob::DomainSat && !q.numeric.is_empty() {
                    let obj = format!(
                        "(+ 0 {})",
                        q.numeric
                            .iter()
                            .map(|v| format!("(abs {v})"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                    if let Answer::Sat(v2) = solver.check(
                        &text,
                        &terms,
                        self.profile.timeout_ms.min(10_000),
                        self.profile.memory_mb,
                        Some(&obj),
                    ) {
                        vals = v2;
                    }
                }
                let model = Model::new(&terms, vals, &ctx.strings);
                let inputs: Vec<Value> = q.inputs.iter().map(|(s, t)| model.decode(s, t)).collect();
                if *ob == Ob::DomainSat {
                    let ok = check_value(&inputs[0], &ctx.stages[0].source, "").is_ok();
                    base.status = if ok { Status::Proved } else { Status::Unknown };
                    base.witness = Some(Witness {
                        inputs: inputs.iter().map(Value::to_witness_json).collect(),
                        observed: serde_json::Value::Null,
                        explanation: "example of a legal source value".into(),
                        validated: ok,
                    });
                    if !ok {
                        base.reason = Some(
                            "example rejected by the domain guard (over-approximated constraint)"
                                .into(),
                        );
                    }
                    return base;
                }
                match ctx.violates(ob, &inputs) {
                    Some((observed, explanation)) => {
                        base.status = Status::Counterexample;
                        base.witness = Some(Witness {
                            inputs: inputs.iter().map(Value::to_witness_json).collect(),
                            observed,
                            explanation,
                            validated: true,
                        });
                    }
                    None => {
                        base.reason = Some("solver model was not confirmed by the reference interpreter (spurious witness)".into());
                        base.witness = Some(Witness {
                            inputs: inputs.iter().map(Value::to_witness_json).collect(),
                            observed: serde_json::Value::Null,
                            explanation: "unconfirmed candidate".into(),
                            validated: false,
                        });
                    }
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
        let lits = ctx.strings.lits.clone();
        let mut g = Gen {
            rng: Rng::new(self.seed),
            literals: &lits,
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
            Ob::Collision(i) => {
                let mut buckets: BTreeMap<String, Vec<Value>> = BTreeMap::new();
                for _ in 0..self.samples {
                    let Some(x) = g.sample(src) else { continue };
                    n += 1;
                    let Ok(y) = run_chain(ctx.stages, &x) else {
                        continue;
                    };
                    let key = canonical_json(&y.to_json());
                    let b = buckets.entry(key).or_default();
                    for other in b.iter() {
                        if !proj_eq(&ctx.stages[0].preserve[*i], other, &x) {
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
            Ob::RoundtripRight => {
                let tgt = &ctx.stages[0].target;
                for _ in 0..self.samples {
                    let Some(y) = g.sample(tgt) else { continue };
                    n += 1;
                    if let Some(v) = ctx.violates(ob, std::slice::from_ref(&y)) {
                        return Some(fail(n, vec![y], v));
                    }
                }
            }
            Ob::LensPutGet => {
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
}

fn numeric_vars(v: &Sv, out: &mut Vec<String>) {
    match v {
        Sv::N { t, .. } if t.starts_with('v') => out.push(t.clone()),
        Sv::Rec(m) => m.values().for_each(|s| numeric_vars(&s.v, out)),
        Sv::Vec { items, .. } => items.iter().for_each(|s| numeric_vars(&s.v, out)),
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

impl<'s> Ctx<'s> {
    fn new(stages: &'s [TransformIr]) -> Self {
        let mut strings = StrTable::new();
        for st in stages {
            strings.collect_ty(&st.source);
            strings.collect_ty(&st.target);
            for o in st.outputs.iter().chain(st.inverse.iter().flatten()) {
                strings.collect_node(&o.node);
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
        Ctx { stages, strings }
    }

    fn precondition(&self, ob: &Ob, id: &str) -> Option<ObligationResult> {
        let ir = &self.stages[0];
        match ob {
            Ob::RoundtripLeft | Ob::RoundtripRight | Ob::LensGetPut | Ob::LensPutGet
                if ir.inverse.is_none() =>
            {
                let mut why = "the mapping has no inverse".to_string();
                if !ir.inverse_unavailable.is_empty() {
                    why = format!(
                        "no inverse could be synthesized for: {}",
                        ir.inverse_unavailable.join(", ")
                    );
                }
                Some(na(id, ob, &why))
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
        let mut cur = x.clone();
        let mut err = "false".to_string();
        let n = self.stages.len();
        let mut valid = "true".to_string();
        for (i, st) in self.stages.iter().enumerate() {
            if i > 0 {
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
        Ok((cur, err, valid))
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
            Ob::Collision(i) => {
                let x1 = Self::declare_input(&mut smt, &ir.source, "")?;
                let x2 = Self::declare_input(&mut smt, &ir.source, "")?;
                let (y1, e1, _) = self.forward(&mut smt, &x1)?;
                let (y2, e2, _) = self.forward(&mut smt, &x2)?;
                smt.assert(not(&e1));
                smt.assert(not(&e2));
                let same = smt.eq_slot(&y1, &y2);
                smt.assert(same);
                let neq = self.proj_neq(&mut smt, &ir.preserve[*i], &x1, &x2)?;
                smt.assert(neq);
                inputs.push((x1, ir.source.clone()));
                inputs.push((x2, ir.source.clone()));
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

    /// Re-run a candidate through the reference interpreter. Returns the observed outcome
    /// and an explanation when the violation is reproduced.
    fn violates(&self, ob: &Ob, inputs: &[Value]) -> Option<(serde_json::Value, String)> {
        let ir = &self.stages[0];
        let in_d = |x: &Value| check_value(x, &ir.source, "").is_ok();
        let in_e = |y: &Value| check_value(y, &ir.target, "").is_ok();
        match ob {
            Ob::DomainSat => None,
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
            Ob::Collision(i) => {
                let (a, b) = (&inputs[0], &inputs[1]);
                if !in_d(a) || !in_d(b) {
                    return None;
                }
                let ya = run_chain(self.stages, a).ok()?;
                let yb = run_chain(self.stages, b).ok()?;
                let p = &ir.preserve[*i];
                if val_eq(&ya, &yb) && !proj_eq(p, a, b) {
                    let show = |v: &Value| canonical_json(&v.at_path(&p.path).to_witness_json());
                    Some((
                        ya.to_witness_json(),
                        format!(
                            "two legal inputs differ in preserved field '{}' ({} vs {}) but produce the same target",
                            path_str(&p.path),
                            show(a),
                            show(b)
                        ),
                    ))
                } else {
                    None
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
