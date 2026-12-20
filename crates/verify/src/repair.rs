//! Deterministic repair suggestions (CL-FR-27, spec §8.3). Each suggestion is an explicit,
//! reviewable change to the mapping or its contract, derived from a failed obligation and its
//! validated witness: an approved rename or exact scale, an explicit missing/null policy, a
//! target enum widening (target-schema owner), a loss declaration or an access-controlled
//! complement, a restricted domain with a runtime guard, or a rewrite into the certified
//! fragment. Suggestions are never applied automatically. A suggestion that weakens the
//! contract (an approved equivalence, an explicit loss, a narrower domain) names the domain
//! reviewer of `lossPolicy`; a change to the target schema names its owner; every suggestion
//! needs a fresh type check and verification run.
//!
//! Concrete field names, values and bounds are filled in only from validated witnesses and the
//! transform IR the report was computed from; otherwise the patch keeps a `<placeholder>`.
use crate::obligations::{ObligationResult, Report, Status, Witness};
/// The encoder's own lists, also the `proofFragment` of `GET /v1/capabilities`.
pub use crate::smt::{CERTIFIED_OPS, RUNTIME_ONLY_OPS};
use contractlens_core::ir::{Node, Op, TransformIr};
use contractlens_core::schema::Ty;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Who must review a suggestion in addition to the approver of the mapping revision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewerRole {
    /// No reviewer beyond the mapping approver.
    #[default]
    None,
    /// The domain reviewer named in `lossPolicy.reviewer`: every contract-weakening change
    /// (equivalence, declared loss, complement, narrower domain) and semantic unit decisions.
    DomainReviewer,
    /// The owner of the target schema: the change widens or extends the target contract.
    TargetSchemaOwner,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repair {
    pub obligation: String,
    pub kind: String,
    pub summary: String,
    /// YAML fragment to merge into the MappingSpec by a human (not a patch that is applied).
    pub patch: String,
    /// The change narrows what is preserved or what inputs are accepted.
    pub weakens_contract: bool,
    /// Who must review the change (a contract-weakening change always names the domain
    /// reviewer; a target-schema change its owner).
    #[serde(default)]
    pub reviewer_role: ReviewerRole,
    pub requires_review: bool,
    pub requires_rerun: bool,
}

fn get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split(['.', '/'])
        .filter(|s| !s.is_empty())
        .try_fold(v, |v, k| v.get(k))
}

fn lit(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// YAML flow scalar for a witness value (strings quoted, so `yes`/`1` stay strings).
fn yaml(v: &Value) -> String {
    match v {
        Value::String(s) => serde_json::to_string(s).expect("string"),
        other => other.to_string(),
    }
}

fn is_missing(v: Option<&Value>) -> bool {
    match v {
        None => true,
        Some(Value::Object(o)) => o.get("$missing") == Some(&Value::Bool(true)),
        _ => false,
    }
}

fn r(
    ob: &str,
    kind: &str,
    summary: String,
    patch: String,
    weakens: bool,
    role: ReviewerRole,
) -> Repair {
    // A contract-weakening change is never left without a reviewer.
    let role = if weakens && role == ReviewerRole::None {
        ReviewerRole::DomainReviewer
    } else {
        role
    };
    Repair {
        obligation: ob.into(),
        kind: kind.into(),
        summary,
        patch,
        weakens_contract: weakens,
        reviewer_role: role,
        requires_review: true,
        requires_rerun: true,
    }
}

/// The transform IR a report was computed from (empty: no IR, generic placeholders).
struct Ir<'a>(&'a [TransformIr]);

fn path_vec(p: &str) -> Vec<String> {
    p.split('.')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn ty_at<'t>(ty: &'t Ty, path: &[String]) -> Option<&'t Ty> {
    let mut cur = ty;
    for seg in path {
        let Ty::Record { fields, .. } = cur else {
            return None;
        };
        cur = &fields.iter().find(|f| &f.name == seg)?.ty;
    }
    Some(cur)
}

fn find_node<'n>(n: &'n Node, at: &str) -> Option<&'n Node> {
    if n.at == at {
        return Some(n);
    }
    n.args.iter().find_map(|a| find_node(a, at))
}

/// Unescaped segments of a JSON pointer.
fn pointer(at: &str) -> Vec<String> {
    at.split('/')
        .skip(1)
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect()
}

impl Ir<'_> {
    fn stage(&self, k: usize) -> Option<&TransformIr> {
        self.0.get(k)
    }
    fn last(&self) -> Option<&TransformIr> {
        self.0.last()
    }
    /// Names of the outputs of stage `k` that read source path `path`.
    fn readers(&self, k: usize, path: &[String]) -> Vec<String> {
        self.stage(k)
            .map(|s| {
                s.outputs
                    .iter()
                    .filter(|o| o.node.source_paths().iter().any(|p| p == path))
                    .map(|o| o.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
    fn source_ty(&self, k: usize, path: &[String]) -> Option<&Ty> {
        ty_at(&self.stage(k)?.source, path)
    }
    /// Source paths read by the output `name` of a single-stage mapping (over the original
    /// source; empty for compositions, whose last hop reads an intermediate value).
    fn sources_of_output(&self, name: &str) -> Vec<String> {
        if self.0.len() != 1 {
            return vec![];
        }
        self.0[0]
            .outputs
            .iter()
            .find(|o| o.name == name)
            .map(|o| o.node.source_paths().iter().map(|p| p.join(".")).collect())
            .unwrap_or_default()
    }
    /// The node at DSL pointer `at` in a single-stage mapping (forward outputs or inverse).
    fn node_at(&self, at: &str) -> Option<&Node> {
        let ir = self.0.first().filter(|_| self.0.len() == 1)?;
        ir.outputs
            .iter()
            .chain(ir.inverse.iter().flatten())
            .find_map(|o| find_node(&o.node, at))
    }
    fn inverse_output(&self, name: &str) -> Option<&Node> {
        let ir = self.0.first().filter(|_| self.0.len() == 1)?;
        ir.inverse
            .iter()
            .flatten()
            .find(|o| o.name == name)
            .map(|o| &o.node)
    }
}

/// `(code, at)` of the runtime error a witness observed.
fn observed_error(w: &Witness) -> Option<(String, String)> {
    let e = w.observed.get("error")?;
    Some((
        e.get("code")?.as_str()?.to_string(),
        e.get("at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ))
}

/// The two differing values that a collision explanation shows: `(<a> vs <b>)`.
fn collision_pair(explanation: &str) -> Option<(Value, Value)> {
    let end = explanation.rfind(") but produce the same target")?;
    let start = explanation[..end].find("' (").map(|i| i + 3).or_else(|| {
        explanation[..end]
            .find("of stage ")
            .and_then(|i| explanation[i..end].find(" (").map(|j| i + j + 2))
    })?;
    let inner = &explanation[start..end];
    inner.match_indices(" vs ").find_map(|(i, _)| {
        let a: Value = serde_json::from_str(&inner[..i]).ok()?;
        let b: Value = serde_json::from_str(&inner[i + 4..]).ok()?;
        Some((a, b))
    })
}

/// `(path, message)` of a target-validity witness: "output violates the target schema at P: M".
fn target_violation(explanation: &str) -> Option<(String, String)> {
    let rest = explanation.strip_prefix("output violates the target schema at ")?;
    let (p, m) = rest.split_once(": ")?;
    Some((p.to_string(), m.to_string()))
}

/// The first of `paths` that is absent (missing, or null when `null`) in the witness input.
fn absent_source(paths: &[String], input: Option<&Value>, null: bool) -> Option<String> {
    let input = input?;
    paths
        .iter()
        .find(|p| {
            let v = get(input, p);
            if null {
                v == Some(&Value::Null)
            } else {
                is_missing(v)
            }
        })
        .cloned()
}

/// Top-level fields whose values differ between two witness records.
fn differing_fields(a: &Value, b: &Value) -> Vec<String> {
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else {
        return vec![];
    };
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| {
            let (x, y) = (a.get(*k), b.get(*k));
            !(is_missing(x) && is_missing(y)) && x != y
        })
        .cloned()
        .collect()
}

fn decimal_div_pow10(b: i64, k: u32) -> String {
    if k == 0 {
        return b.to_string();
    }
    let neg = b < 0;
    let digits = b.unsigned_abs().to_string();
    let k = k as usize;
    let padded = if digits.len() <= k {
        format!("{}{digits}", "0".repeat(k + 1 - digits.len()))
    } else {
        digits
    };
    let (i, f) = padded.split_at(padded.len() - k);
    let f = f.trim_end_matches('0');
    let s = if f.is_empty() {
        i.to_string()
    } else {
        format!("{i}.{f}")
    };
    if neg && s != "0" { format!("-{s}") } else { s }
}

/// The source bound equivalent to a target integer bound, when the output is a plain copy or
/// an exact minor-unit scaling of one source field (otherwise `None`: no guessed bound).
fn source_bound(node: &Node, bound: i64) -> Option<(String, String)> {
    match (&node.op, node.args.first().map(|a| &a.op)) {
        (Op::Field { path }, _) => Some((path.join("."), bound.to_string())),
        (Op::ExactMinorUnits { scale }, Some(Op::Field { path })) => {
            Some((path.join("."), decimal_div_pow10(bound, *scale)))
        }
        _ => None,
    }
}

/// `(min?, max?)` integer bounds of a target type.
fn int_bounds(t: &Ty) -> (Option<i64>, Option<i64>) {
    match t {
        Ty::Int { min, max } => (*min, *max),
        _ => (None, None),
    }
}

fn enum_values(t: Option<&Ty>) -> Option<&Vec<String>> {
    match t {
        Some(Ty::Enum { values }) => Some(values),
        _ => None,
    }
}

fn op_hint() -> String {
    format!(
        "# certified (provable) operations: {}\n# runtime-only (tested, never PROVED): {}",
        CERTIFIED_OPS.join(", "),
        RUNTIME_ONLY_OPS.join(", ")
    )
}

/// Suggestions from the report alone (no IR): concrete values come from validated witnesses.
pub fn suggest(report: &Report) -> Vec<Repair> {
    suggest_with(report, &[])
}

/// Suggestions from a report and the transform IR of its stages (`stages[0]` first), which
/// lets the templates name the source field, the target field and the bound concretely.
pub fn suggest_with(report: &Report, stages: &[TransformIr]) -> Vec<Repair> {
    let ir = Ir(stages);
    let mut out = vec![];
    for o in &report.results {
        let w = o.witness.as_ref().filter(|w| w.validated);
        match o.status {
            Status::Counterexample => {
                // A counterexample is reported only with a witness the interpreter replayed.
                let Some(w) = w else { continue };
                counterexample(&ir, o, w, &mut out);
            }
            Status::InvalidDomain => out.push(r(
                &o.id,
                "fix_domain",
                "The declared legal domain is empty, so nothing can be proved. Fix the contradictory schema constraints or domain rules.".into(),
                "domain:\n  <field>: {min: '<low>', max: '<high>'}  # min must not exceed max".into(),
                false,
                ReviewerRole::DomainReviewer,
            )),
            Status::Unknown => unknown(o, &mut out),
            _ => {}
        }
    }
    out
}

/// A violated invariant or relation: the mapping is corrected, or the declaration is reviewed
/// (which relaxes the contract and so needs the domain reviewer).
fn invariant(o: &ObligationResult, out: &mut Vec<Repair>) {
    let id = o.id.as_str();
    out.push(r(
        id,
        "fix_mapping",
        format!("The mapping output breaks the declared `{id}` for the witness input. Correct the mapping entries of the target fields the declaration reads (for example a field swapped with another of the same type, or a wrong factor)."),
        "mapping:\n  <target_field>: <expression that satisfies the declared relation>".into(),
        false,
        ReviewerRole::None,
    ));
    let patch = if o.kind == "relation" {
        "preserve:\n  - {path: <source_field>, to: <target_field>, relation: <exact | {minorUnits: n} | {enumMap: {..}} | equiv>, rationale: <why>}"
    } else {
        "invariants:\n  - {name: <name>, expr: <corrected expression over src.* and out.*>, rationale: <why>}"
    };
    out.push(r(
        id,
        "review_invariant",
        format!("If the mapping is right and `{id}` states the wrong intent, correct the declaration; a domain reviewer must approve the change."),
        patch.into(),
        true,
        ReviewerRole::DomainReviewer,
    ));
}

fn counterexample(ir: &Ir, o: &ObligationResult, w: &Witness, out: &mut Vec<Repair>) {
    let id = o.id.as_str();
    if let Some(rest) = id.strip_prefix("collision") {
        // `collision:<path>` (stage 0) or `collision@stage<k>:<path>` (hop k of a composition).
        let (stage, path) = match rest.strip_prefix(':') {
            Some(p) => (0usize, p),
            None => match rest
                .strip_prefix("@stage")
                .and_then(|r| r.split_once(':'))
                .and_then(|(k, p)| k.parse::<usize>().ok().map(|k| (k, p)))
            {
                Some(x) => x,
                None => return,
            },
        };
        collision(ir, id, stage, path, w, out);
        return;
    }
    if matches!(o.kind.as_str(), "invariant" | "relation") {
        invariant(o, out);
        return;
    }
    match id {
        "target_validity" => target_validity(ir, id, w, out),
        "totality" => totality(ir, id, w, out),
        "inverse_totality" => inverse_totality(ir, id, w, out),
        "roundtrip_left" | "lens_get_put" => {
            let lost = w
                .inputs
                .first()
                .map(|x| differing_fields(x, &w.observed))
                .unwrap_or_default();
            let fields = if lost.is_empty() {
                "<lost_field>".to_string()
            } else {
                lost.join(", ")
            };
            out.push(r(
                id,
                "retain_complement",
                format!("The mapping is not invertible as declared: `{fields}` does not survive the round trip. Retain it in an access-controlled complement (lens mode)."),
                format!("mode: lens\ncomplement: {{fields: [{fields}], key: <id>}}\nlossPolicy: {{complement: enabled, reviewer: <domain-owner>}}"),
                true,
                ReviewerRole::DomainReviewer,
            ));
            out.push(r(
                id,
                "declare_loss",
                format!("Or declare the loss of `{fields}` explicitly; the mapping then makes no inverse claim."),
                format!("mode: explicit_loss\nlossPolicy: {{allow: [{fields}], reviewer: <domain-owner>}}"),
                true,
                ReviewerRole::DomainReviewer,
            ));
        }
        "roundtrip_right" | "lens_put_get" => {
            let wrong = w
                .inputs
                .last()
                .map(|y| differing_fields(y, &w.observed))
                .unwrap_or_default();
            let fields = if wrong.is_empty() {
                "<target_field>".to_string()
            } else {
                wrong.join(", ")
            };
            out.push(r(
                id,
                "fix_inverse",
                format!("Mapping a legal target value back and forward again changes `{fields}`. Correct the inverse (or put) expression that produces the source values for it."),
                format!("inverse:\n  <source_field>: <expression that recovers the source from `{fields}`>"),
                false,
                ReviewerRole::None,
            ));
            out.push(r(
                id,
                "restrict_target_domain",
                "Or restrict the target values the inverse must accept with an approved target-domain rule (enforced by the runtime guard).".into(),
                format!("targetDomain:\n  {}: {{values: [<accepted values>]}}", wrong.first().map_or("<target_field>", String::as_str)),
                true,
                ReviewerRole::DomainReviewer,
            ));
        }
        _ => {}
    }
}

fn collision(ir: &Ir, id: &str, stage: usize, path: &str, w: &Witness, out: &mut Vec<Repair>) {
    let pv = path_vec(path);
    // Values of the preserved path at the input of hop `stage`.
    let (va, vb): (Option<Value>, Option<Value>) = if stage == 0 && w.inputs.len() == 2 {
        let at = |i: usize| -> Option<Value> {
            match get(&w.inputs[i], path) {
                None => Some(serde_json::json!({"$missing": true})),
                Some(v) => Some(v.clone()),
            }
        };
        (at(0), at(1))
    } else {
        match collision_pair(&w.explanation) {
            Some((a, b)) => (Some(a), Some(b)),
            None => (None, None),
        }
    };
    let hop = if stage == 0 {
        String::new()
    } else {
        format!(" in hop {stage} of the composition")
    };
    let readers = ir.readers(stage, &pv);
    let reader = readers.first().cloned();
    let target = reader.clone().unwrap_or_else(|| "<target_field>".into());
    let src_ty = ir.source_ty(stage, &pv);

    // Missing and null collapse: missing is not null, so the mapping must tell them apart.
    let known = va.is_some() && vb.is_some();
    let (ma, mb) = (is_missing(va.as_ref()), is_missing(vb.as_ref()));
    let (na, nb) = (
        va.as_ref() == Some(&Value::Null),
        vb.as_ref() == Some(&Value::Null),
    );
    if known && ((ma && nb) || (na && mb) || ((ma || na) != (mb || nb))) {
        let present = [&va, &vb]
            .into_iter()
            .flatten()
            .find(|v| !is_missing(Some(v)) && **v != Value::Null)
            .map(yaml);
        let which = if (ma && nb) || (na && mb) {
            "missing and null".to_string()
        } else {
            format!(
                "an absent value and {}",
                present.clone().unwrap_or_else(|| "a present value".into())
            )
        };
        out.push(r(
            id,
            "explicit_missing_policy",
            format!("`{path}`{hop}: {which} produce the same target (missing is not null). Give each case its own explicit result, or carry presence in a separate target field."),
            format!("mapping:\n  {target}:\n    op: if\n    cond: {{op: is_missing, value: {{op: field, path: {path}}}}}\n    then: <result for missing>\n    else: {{op: coalesce, value: {{op: field, path: {path}}}, on_null: <result for null, distinct from every present value>}}"),
            false,
            ReviewerRole::None,
        ));
        declare_loss(id, path, stage, out);
        return;
    }

    let pair = match (&va, &vb) {
        (Some(a), Some(b)) if a != b => Some(format!("[{}, {}]", lit(a), lit(b))),
        _ => None,
    };
    let pair_txt = pair.clone().unwrap_or_else(|| "[<a>, <b>]".into());
    let strings = matches!((&va, &vb), (Some(Value::String(_)), Some(Value::String(_))));
    let numbers = matches!((&va, &vb), (Some(Value::Number(_)), Some(Value::Number(_))))
        || matches!(src_ty, Some(Ty::Decimal { .. } | Ty::Int { .. }));

    if matches!(src_ty, Some(Ty::Enum { .. })) || (src_ty.is_none() && strings) {
        // The target cannot tell two source enum values apart: widen the target enum
        // (target-schema owner) and map them to distinct cases.
        let b = vb.as_ref().map(lit).unwrap_or_else(|| "<b>".into());
        out.push(r(
            id,
            "widen_target_enum",
            format!("Keep `{path}`{hop} distinguishable: widen the target enum of `{target}` with a value for `{b}` and map {pair_txt} to different cases. The target-schema owner must approve the new value."),
            format!("# target schema: add a value for '{b}' to the enum of '{target}', then:\nmapping:\n  {target}: {{op: map_enum, value: {{op: field, path: {path}}}, cases: {{{b}: <new target value>}}}}  # keep the other cases"),
            false,
            ReviewerRole::TargetSchemaOwner,
        ));
        out.push(r(
            id,
            "carry_distinction",
            format!("Or carry the distinction of `{path}`{hop} in an approved companion target field, so {pair_txt} stay distinguishable without changing the enum."),
            format!("# target schema: add a companion field (e.g. '{target}_detail'), then:\nmapping:\n  {target}_detail: {{op: field, path: {path}}}"),
            false,
            ReviewerRole::TargetSchemaOwner,
        ));
    } else if numbers {
        out.push(r(
            id,
            "rename_or_rescale",
            format!("`{path}`{hop}: distinct values {pair_txt} reach the same target. Convert it exactly (an exact minor-unit scale or a scale_ratio with rounding: exact) or map it to a target field with enough range and precision (an approved rename)."),
            format!("mapping:\n  {target}: {{op: scale_ratio, value: {{op: field, path: {path}}}, numer: <n>, denom: <d>, scale: <target scale>, rounding: exact}}  # or {{op: exact_minor_units, value: {{op: field, path: {path}}}, scale: <k>}}"),
            false,
            ReviewerRole::DomainReviewer,
        ));
    } else {
        out.push(r(
            id,
            "carry_distinction",
            format!("Keep `{path}`{hop} distinguishable: map {pair_txt} to different target values (extend the target contract or add an approved companion field)."),
            format!("# extend the target contract, then give {pair_txt} distinct results in the expression of '{target}' that reads `{path}`"),
            false,
            ReviewerRole::TargetSchemaOwner,
        ));
    }
    if numbers && !strings {
        out.push(r(
            id,
            "approve_equivalence",
            format!("If the business treats values of `{path}` that close as the same, declare an approved tolerance; a domain reviewer must approve it."),
            format!("preserve:\n  - {{path: {path}, tolerance: '<max difference>'}}\nlossPolicy: {{reviewer: <domain-owner>}}"),
            true,
            ReviewerRole::DomainReviewer,
        ));
    } else {
        out.push(r(
            id,
            "approve_equivalence",
            format!("If the business treats {pair_txt} as the same `{path}`, declare that equivalence; a domain reviewer must approve it."),
            format!("preserve:\n  - {{path: {path}, equiv: [{pair_txt}]}}\nlossPolicy: {{reviewer: <domain-owner>}}"),
            true,
            ReviewerRole::DomainReviewer,
        ));
    }
    declare_loss(id, path, stage, out);
}

fn declare_loss(id: &str, path: &str, stage: usize, out: &mut Vec<Repair>) {
    let hop = if stage == 0 {
        String::new()
    } else {
        format!(" (in the mapping of hop {stage})")
    };
    out.push(r(
        id,
        "declare_loss",
        format!("Or stop preserving `{path}` and declare its loss explicitly{hop}; the domain reviewer must approve it."),
        format!("mode: explicit_loss\npreserve: [...]  # without {path}\nlossPolicy: {{allow: [{path}], reviewer: <domain-owner>}}"),
        true,
        ReviewerRole::DomainReviewer,
    ));
}

fn target_validity(ir: &Ir, id: &str, w: &Witness, out: &mut Vec<Repair>) {
    let (tpath, msg) = target_violation(&w.explanation).unwrap_or_default();
    let tfield = tpath.split('.').next().unwrap_or("").to_string();
    let tname = if tfield.is_empty() {
        "<target_field>".to_string()
    } else {
        tfield.clone()
    };
    let why = if w.explanation.is_empty() {
        String::new()
    } else {
        format!(" ({})", w.explanation)
    };
    let last = ir.last();
    let tty = last.and_then(|l| ty_at(&l.target, &path_vec(&tpath)));
    let node = last
        .filter(|_| ir.0.len() == 1)
        .and_then(|l| l.outputs.iter().find(|o| o.name == tfield))
        .map(|o| &o.node);

    if msg.contains("null not allowed") || msg.contains("required field missing") {
        let case = if msg.contains("null") {
            "on_null"
        } else {
            "on_missing"
        };
        let src = absent_source(
            &ir.sources_of_output(&tfield),
            w.inputs.first(),
            case == "on_null",
        )
        .unwrap_or_else(|| "<source_field>".into());
        out.push(r(
            id,
            "explicit_missing_policy",
            format!("`{tname}` can be produced {} although the target does not allow it{why}. Decide explicitly what an absent source value becomes.", if case == "on_null" { "as null" } else { "missing" }),
            format!("mapping:\n  {tname}: {{op: coalesce, value: {{op: field, path: {src}}}, {case}: <explicit default>}}"),
            false,
            ReviewerRole::None,
        ));
        out.push(r(
            id,
            "widen_target",
            format!("Or make `{tname}` {} in the target schema; the target-schema owner must approve it.", if case == "on_null" { "nullable" } else { "optional" }),
            format!("# target schema: mark '{tname}' as {}", if case == "on_null" { "nullable" } else { "not required" }),
            false,
            ReviewerRole::TargetSchemaOwner,
        ));
        out.push(r(
            id,
            "restrict_domain",
            "Or require the source value with an approved domain rule (the runtime guard rejects inputs without it).".to_string(),
            format!("domain:\n  {src}: {{{}: true}}", if case == "on_null" { "notNull" } else { "required" }),
            true,
            ReviewerRole::DomainReviewer,
        ));
        return;
    }
    if msg.contains("not in target enum") {
        out.push(r(
            id,
            "widen_target_enum",
            format!("The output of `{tname}` can be a value the target enum does not list{why}. Widen the target enum (target-schema owner) or map the value to an existing target value."),
            format!("# target schema: add the value to the enum of '{tname}', or:\nmapping:\n  {tname}: {{op: map_enum, value: ..., cases: {{<source value>: <existing target value>}}}}"),
            false,
            ReviewerRole::TargetSchemaOwner,
        ));
    } else {
        out.push(r(
            id,
            "widen_target",
            format!("The output can violate the target schema{why}. Widen the target constraint (target-schema owner) or transform the value explicitly."),
            format!("# target schema change for '{tname}' (bound, length, scale), or an explicit conversion with a declared rounding"),
            false,
            ReviewerRole::TargetSchemaOwner,
        ));
    }
    // A bound the witness crossed, translated back to the source when the output is a copy
    // or an exact minor-unit scaling of one source field.
    let (lo, hi) = tty.map(int_bounds).unwrap_or((None, None));
    let bound = if msg.contains("< minimum") {
        lo.and_then(|b| node.and_then(|n| source_bound(n, b)))
            .map(|(f, b)| (f, "min", b))
    } else if msg.contains("> maximum") {
        hi.and_then(|b| node.and_then(|n| source_bound(n, b)))
            .map(|(f, b)| (f, "max", b))
    } else {
        None
    };
    let patch = match bound {
        Some((f, k, b)) => format!("domain:\n  {f}: {{{k}: '{b}'}}"),
        None => {
            "domain:\n  <source_field>: {max: '<bound>'}  # or maxLength / maxFractionDigits".into()
        }
    };
    out.push(r(
        id,
        "restrict_domain",
        "Or restrict the legal source domain with an approved domain rule that excludes the witness (the runtime guard enforces it).".into(),
        patch,
        true,
        ReviewerRole::DomainReviewer,
    ));
}

fn totality(ir: &Ir, id: &str, w: &Witness, out: &mut Vec<Repair>) {
    let why = if w.explanation.is_empty() {
        String::new()
    } else {
        format!(" ({})", w.explanation)
    };
    let (code, at) = observed_error(w).unwrap_or_default();
    let seg = pointer(&at);
    let tname = match seg.as_slice() {
        [m, name, ..] if m == "mapping" => name.clone(),
        _ => "<target_field>".into(),
    };
    let failing = ir.node_at(&at);
    let paths: Vec<String> = failing
        .map(|n| n.source_paths().iter().map(|p| p.join(".")).collect())
        .unwrap_or_default();
    let src = match code.as_str() {
        "E_MISSING" | "E_NULL" => absent_source(&paths, w.inputs.first(), code == "E_NULL"),
        _ => paths.first().cloned(),
    }
    .unwrap_or_else(|| "<source_field>".into());
    match code.as_str() {
        "E_MISSING" | "E_NULL" => {
            let (case, rule) = if code == "E_NULL" {
                ("on_null", "notNull")
            } else {
                ("on_missing", "required")
            };
            out.push(r(
                id,
                "explicit_missing_policy",
                format!("A legal input without `{src}` makes `{tname}` fail{why}. Decide explicitly what an absent value becomes (missing is not null)."),
                format!("mapping:\n  {tname}: {{op: coalesce, value: <current expression of {tname}>, {case}: <explicit default>}}  # or guard with is_missing/is_null"),
                false,
                ReviewerRole::None,
            ));
            out.push(r(
                id,
                "restrict_domain",
                format!("Or require `{src}` with an approved domain rule (the runtime guard rejects inputs without it)."),
                format!("domain:\n  {src}: {{{rule}: true}}"),
                true,
                ReviewerRole::DomainReviewer,
            ));
        }
        "E_INEXACT" => {
            let scale = match failing.map(|n| &n.op) {
                Some(Op::ExactMinorUnits { scale } | Op::Rescale { scale, .. }) => Some(*scale),
                Some(Op::ScaleRatio { scale, .. }) => Some(*scale),
                _ => None,
            };
            let s = scale.map_or("<scale>".to_string(), |s| s.to_string());
            out.push(r(
                id,
                "handle_error_case",
                format!("Some legal values of `{src}` cannot be converted exactly{why}. Choose an explicit rounding; if `{src}` is preserved, the rounding loss must also be declared."),
                format!("mapping:\n  {tname}: {{op: rescale, value: {{op: field, path: {src}}}, scale: {s}, rounding: half_even}}"),
                false,
                ReviewerRole::None,
            ));
            out.push(r(
                id,
                "restrict_domain",
                format!("Or declare an approved domain rule that limits `{src}` to values that convert exactly."),
                format!("domain:\n  {src}: {{maxFractionDigits: {s}}}"),
                true,
                ReviewerRole::DomainReviewer,
            ));
        }
        _ => {
            out.push(r(
                id,
                "handle_error_case",
                format!("Some legal inputs make the mapping fail{why}. Handle that case explicitly."),
                format!("# for example guard `{tname}` with if/coalesce, or rescale with an explicit rounding:\n{{op: rescale, value: ..., scale: 2, rounding: half_even}}"),
                false,
                ReviewerRole::None,
            ));
            out.push(r(
                id,
                "restrict_domain",
                "Or declare an approved domain rule that excludes these inputs (for example a bound, minItems or maxFractionDigits).".into(),
                format!("domain:\n  {src}: {{max: '<bound>'}}"),
                true,
                ReviewerRole::DomainReviewer,
            ));
        }
    }
}

fn inverse_totality(ir: &Ir, id: &str, w: &Witness, out: &mut Vec<Repair>) {
    let why = if w.explanation.is_empty() {
        String::new()
    } else {
        format!(" ({})", w.explanation)
    };
    // Bijective: the witness is a target value y; lens: (x, v) with the view v last.
    let y = w.inputs.last();
    let (_, at) = observed_error(w).unwrap_or_default();
    let seg = pointer(&at);
    let src_field = match seg.as_slice() {
        [m, name, ..] if m == "inverse" => Some(name.clone()),
        _ => None,
    };
    // The target field the failing inverse output reads, and its value in the witness.
    let tfield = src_field
        .as_ref()
        .and_then(|f| ir.inverse_output(f))
        .or_else(|| ir.node_at(&at))
        .and_then(|n| n.source_paths().into_iter().next())
        .map(|p| p.join("."));
    let tval = tfield.as_ref().and_then(|t| y.and_then(|y| get(y, t)));
    let tname = tfield.clone().unwrap_or_else(|| "<target_field>".into());
    let tvals = ir
        .last()
        .and_then(|l| enum_values(ty_at(&l.target, &path_vec(&tname))));
    let patch = match (tvals, tval) {
        (Some(vs), Some(v)) => {
            let keep: Vec<String> = vs
                .iter()
                .filter(|x| Some(x.as_str()) != v.as_str())
                .map(|x| yaml(&Value::String(x.clone())))
                .collect();
            format!(
                "targetDomain:\n  {tname}: {{values: [{}]}}",
                keep.join(", ")
            )
        }
        _ => format!(
            "targetDomain:\n  {tname}: {{values: [<accepted values>]}}  # or min/max; a restriction no rule can express means the target side should not claim an inverse (mode: preserve_selected)"
        ),
    };
    let shown = tval.map(yaml).unwrap_or_else(|| "<target value>".into());
    out.push(r(
        id,
        "restrict_target_domain",
        format!("The legal target value {shown} of `{tname}` has no preimage{why}. Restrict the target domain the inverse must accept with an approved rule (enforced by the runtime guard)."),
        patch,
        true,
        ReviewerRole::DomainReviewer,
    ));
    let sname = src_field.unwrap_or_else(|| "<source_field>".into());
    out.push(r(
        id,
        "add_inverse_case",
        format!("Or make the inverse total: give {shown} of `{tname}` a source value for `{sname}` (an extra inverse case), or change the forward mapping so every legal target value is reached."),
        format!("inverse:\n  {sname}: {{op: map_enum, value: {{op: field, path: {tname}}}, cases: {{{}: <source value>}}}}  # keep the other cases", tval.map(lit).unwrap_or_else(|| "<target value>".into())),
        false,
        ReviewerRole::None,
    ));
}

fn unknown(o: &ObligationResult, out: &mut Vec<Repair>) {
    let id = o.id.as_str();
    let reason = o.reason.clone().unwrap_or_default();
    let why = if reason.is_empty() {
        String::new()
    } else {
        format!(" ({reason})")
    };
    // The text of a plugin failure (a timeout, a memory limit) is not about the solver.
    let lower = if reason.contains(crate::plugin_ops::MARK) {
        String::new()
    } else {
        reason.to_ascii_lowercase()
    };
    let hop = id
        .split_once("@stage")
        .and_then(|(_, k)| k.split(':').next())
        .and_then(|k| k.parse::<usize>().ok());
    if lower.contains("cancelled") {
        return;
    }
    if lower.contains("verify the hop on its own")
        || lower.contains("each hop must be verified on its own")
        || lower.contains("laws of a hop are not encoded")
    {
        let which = hop.map_or("each hop".to_string(), |k| format!("hop {k}"));
        out.push(r(
            id,
            "verify_hop_alone",
            format!("`{id}` is not checked inside the composition{why}. Verify {which} as a mapping version of its own: its mode laws are proved per mapping, and the composition is proved for what it preserves end to end."),
            format!("# POST /v1/mapping-versions/<version of {which}>/verification-jobs  (or `contractlens verify` on that mapping)"),
            false,
            ReviewerRole::None,
        ));
    } else if lower.contains("timeout")
        || lower.contains("resource limit")
        || lower.contains("budget")
        || lower.contains("obligation limit")
        || lower.contains("memory")
    {
        out.push(r(
            id,
            "raise_budget_or_split",
            format!("`{id}` ran out of solver resources{why}; this says nothing about the mapping being wrong. Re-run with a larger budget within the server's profile ceiling, or split the mapping (fewer preserved paths or smaller hops)."),
            "profile: {timeoutMs: <larger>, totalBudgetMs: <larger>}  # within the server's profileCeiling".into(),
            false,
            ReviewerRole::None,
        ));
    } else if lower.contains("no smt solver") {
        out.push(r(
            id,
            "configure_solver",
            format!("`{id}` was not checked: no SMT solver is configured{why}."),
            "# set CONTRACTLENS_SOLVER to the pinned solver (see `contractlens doctor`), then verify again".into(),
            false,
            ReviewerRole::None,
        ));
    } else if lower.contains("spurious witness") {
        out.push(r(
            id,
            "report_encoder_mismatch",
            format!("The solver proposed a violation of `{id}` that the reference interpreter did not reproduce{why}. Nothing is claimed; report it as an encoder/interpreter disagreement."),
            "# keep the SMT input (smtRef) and the report; file it as a verifier defect".into(),
            false,
            ReviewerRole::None,
        ));
    } else if lower.contains("no inverse") {
        out.push(r(
            id,
            "provide_inverse",
            format!("The laws of `{id}` are not checked{why}. Write an explicit inverse for the listed fields, or use a mode that makes no inverse claim."),
            "inverse:\n  <source_field>: <expression over the target>\n# or: mode: preserve_selected".into(),
            false,
            ReviewerRole::None,
        ));
    } else if lower.contains("does not model") && lower.contains("constraints") {
        out.push(r(
            id,
            "use_certified_fragment",
            format!("`{id}` is UNKNOWN because a schema constraint is outside the proof model{why}. Replace it with an approved domain rule the runtime enforces, or accept tested evidence that is never reported as PROVED."),
            "targetDomain:\n  <field>: {maxLen: <n>}  # an enforceable rule instead of the unmodeled constraint".into(),
            false,
            ReviewerRole::None,
        ));
    } else {
        out.push(r(
            id,
            "use_certified_fragment",
            format!("`{id}` is outside the certified proof fragment{why}. Rewrite it with supported operations, or accept tested evidence that is never reported as PROVED."),
            op_hint(),
            false,
            ReviewerRole::None,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obligations::{Summary, Witness};
    use crate::smt::Profile;

    fn report(results: Vec<ObligationResult>) -> Report {
        Report {
            kind: "verification_report".into(),
            semantics: "test".into(),
            compiler: "test".into(),
            ir_digests: vec![],
            mode: contractlens_core::dsl::Mode::PreserveSelected,
            solver: None,
            profile: Profile::default(),
            assumptions: vec![],
            results,
            summary: Summary::default(),
            narrowed_scope: vec![],
            verdict: "inconclusive".into(),
        }
    }

    fn ob(id: &str, status: Status, reason: Option<&str>, w: Option<Witness>) -> ObligationResult {
        ObligationResult {
            id: id.into(),
            kind: id.split(['@', ':']).next().unwrap().into(),
            status,
            reason: reason.map(String::from),
            witness: w,
            empirical: None,
            smt_digest: None,
            smt: None,
            elapsed_ms: 0,
            narrowed: vec![],
            over_approximated: vec![],
        }
    }

    fn kinds(rs: &[Repair]) -> Vec<&str> {
        rs.iter().map(|x| x.kind.as_str()).collect()
    }

    #[test]
    fn unknown_branches_on_the_reason() {
        let cases = [
            ("totality", "solver timeout", "raise_budget_or_split"),
            (
                "collision:a",
                "solver returned unknown (timeout, resource limit or incompleteness)",
                "raise_budget_or_split",
            ),
            (
                "totality",
                "total verification budget exhausted",
                "raise_budget_or_split",
            ),
            (
                "roundtrip_left@stage1",
                "hop 1 declares bijective mode, but its laws are not checked inside a composition with hops that are not invertible (verify the hop on its own)",
                "verify_hop_alone",
            ),
            (
                "roundtrip_left",
                "the inverse laws of a composition are not encoded (each hop must be verified on its own)",
                "verify_hop_alone",
            ),
            ("totality", "no SMT solver available", "configure_solver"),
            (
                "collision:a",
                "outside the certified fragment at /mapping/a: operation 'concat' is runtime-only (outside the proof fragment)",
                "use_certified_fragment",
            ),
            (
                "totality",
                "solver model was not confirmed by the reference interpreter (spurious witness)",
                "report_encoder_mismatch",
            ),
            (
                "roundtrip_left",
                "the mapping has no inverse, so the laws of its mode are not checked",
                "provide_inverse",
            ),
        ];
        for (id, reason, kind) in cases {
            let rs = suggest(&report(vec![ob(id, Status::Unknown, Some(reason), None)]));
            assert_eq!(kinds(&rs), vec![kind], "{reason}");
            let x = &rs[0];
            assert!(x.requires_review && x.requires_rerun && !x.weakens_contract);
            if kind != "use_certified_fragment" {
                assert!(
                    !x.summary.contains("outside the certified proof fragment"),
                    "{reason}: {}",
                    x.summary
                );
            }
        }
        let rs = suggest(&report(vec![ob(
            "totality",
            Status::Unknown,
            Some("verification was cancelled"),
            None,
        )]));
        assert!(rs.is_empty());
    }

    #[test]
    fn op_hint_lists_the_certified_fragment() {
        let rs = suggest(&report(vec![ob(
            "collision:a",
            Status::Unknown,
            Some(
                "outside the certified fragment at /mapping/a: operation 'concat' is runtime-only",
            ),
            None,
        )]));
        for op in [
            "mul (by a literal)",
            "cast_exact",
            "from_minor_units",
            "vmap",
            "is_missing",
        ] {
            assert!(rs[0].patch.contains(op), "{op}: {}", rs[0].patch);
        }
        for op in RUNTIME_ONLY_OPS {
            assert!(!CERTIFIED_OPS.contains(op));
        }
    }

    #[test]
    fn staged_collisions_read_the_pair_from_the_explanation() {
        let w = Witness {
            inputs: vec![serde_json::json!({"st": "y"}), serde_json::json!({"st": "z"})],
            observed: serde_json::json!({}),
            explanation: "two legal inputs differ in preserved field 'st' of stage 1 (\"Y\" vs \"Z\") but produce the same target".into(),
            validated: true,
        };
        let rs = suggest(&report(vec![ob(
            "collision@stage1:st",
            Status::Counterexample,
            None,
            Some(w),
        )]));
        let k = kinds(&rs);
        assert!(
            k.contains(&"widen_target_enum") && k.contains(&"declare_loss"),
            "{k:?}"
        );
        let eq = rs.iter().find(|x| x.kind == "approve_equivalence").unwrap();
        assert!(eq.patch.contains("equiv: [[Y, Z]]"), "{}", eq.patch);
        assert!(eq.summary.contains("[Y, Z]"));
        let loss = rs.iter().find(|x| x.kind == "declare_loss").unwrap();
        assert!(loss.summary.contains("hop 1") && loss.weakens_contract);
        assert_eq!(loss.reviewer_role, ReviewerRole::DomainReviewer);
    }

    #[test]
    fn unvalidated_witnesses_fill_nothing() {
        let w = Witness {
            inputs: vec![serde_json::json!({"s": "a"}), serde_json::json!({"s": "b"})],
            observed: serde_json::json!({}),
            explanation: String::new(),
            validated: false,
        };
        let rs = suggest(&report(vec![ob(
            "collision:s",
            Status::Counterexample,
            None,
            Some(w),
        )]));
        assert!(rs.is_empty(), "{rs:?}");
    }

    #[test]
    fn weakening_suggestions_always_name_a_reviewer() {
        let x = r("o", "k", "s".into(), "p".into(), true, ReviewerRole::None);
        assert_eq!(x.reviewer_role, ReviewerRole::DomainReviewer);
        assert_eq!(decimal_div_pow10(0, 2), "0");
        assert_eq!(decimal_div_pow10(150, 2), "1.5");
        assert_eq!(decimal_div_pow10(-5, 3), "-0.005");
        assert_eq!(decimal_div_pow10(7, 0), "7");
    }
}
