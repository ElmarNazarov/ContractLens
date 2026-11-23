//! Deterministic repair suggestions (CL-FR-27). Each suggestion is an explicit, reviewable
//! change to the mapping or its contract, derived from a failed obligation and its validated
//! witness. Suggestions are never applied automatically; any suggestion that weakens the
//! contract (an approved equivalence, explicit loss, a narrower domain) needs the domain
//! reviewer named in `lossPolicy`, and every suggestion needs a fresh verification run.
use crate::obligations::{Report, Status};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

fn r(ob: &str, kind: &str, summary: String, patch: String, weakens: bool) -> Repair {
    Repair {
        obligation: ob.into(),
        kind: kind.into(),
        summary,
        patch,
        weakens_contract: weakens,
        requires_review: true,
        requires_rerun: true,
    }
}

pub fn suggest(report: &Report) -> Vec<Repair> {
    let mut out = vec![];
    for o in &report.results {
        let w = o.witness.as_ref().filter(|w| w.validated);
        match (o.status, o.id.as_str()) {
            (Status::Counterexample, id) if id.starts_with("collision:") => {
                let path = &id["collision:".len()..];
                let vals: Vec<String> = w
                    .map(|w| w.inputs.iter().filter_map(|i| get(i, path)).map(lit).collect())
                    .unwrap_or_default();
                let pair = if vals.len() == 2 && vals[0] != vals[1] {
                    format!("[{}, {}]", vals[0], vals[1])
                } else {
                    "[<a>, <b>]".into()
                };
                out.push(r(
                    id,
                    "carry_distinction",
                    format!("Keep `{path}` distinguishable: map {pair} to different target values (extend the target contract or add an approved companion field)."),
                    format!("# extend the target contract, then give {pair} distinct cases in the map_enum that reads `{path}`"),
                    false,
                ));
                out.push(r(
                    id,
                    "approve_equivalence",
                    format!("If the business treats {pair} as the same `{path}`, declare that equivalence; a domain reviewer must approve it."),
                    format!("preserve:\n  - {{path: {path}, equiv: [{pair}]}}\nlossPolicy: {{reviewer: <domain-owner>}}"),
                    true,
                ));
            }
            (Status::Counterexample, "target_validity") => {
                let why = w.map(|w| w.explanation.clone()).unwrap_or_default();
                out.push(r(
                    &o.id,
                    "widen_target",
                    format!("The output can violate the target schema ({why}). Widen the target constraint or transform the value explicitly."),
                    "# target schema change (bound, length, enum) or an explicit conversion with a declared rounding".into(),
                    false,
                ));
                out.push(r(
                    &o.id,
                    "restrict_domain",
                    "Or restrict the legal source domain with an approved domain rule that excludes the witness.".into(),
                    "domain:\n  <source_field>: {max: '<bound>'}  # or maxLength / maxFractionDigits".into(),
                    true,
                ));
            }
            (Status::Counterexample, "totality") => {
                let why = w.map(|w| w.explanation.clone()).unwrap_or_default();
                out.push(r(
                    &o.id,
                    "handle_error_case",
                    format!("Some legal inputs make the mapping fail ({why}). Handle that case explicitly."),
                    "# for example guard with if/coalesce, or rescale with an explicit rounding:\n{op: rescale, value: ..., scale: 2, rounding: half_even}".into(),
                    false,
                ));
                out.push(r(
                    &o.id,
                    "restrict_domain",
                    "Or declare an approved domain rule that excludes these inputs (for example minItems or maxFractionDigits).".into(),
                    "domain:\n  <source_field>: {maxFractionDigits: 2}".into(),
                    true,
                ));
            }
            (Status::Counterexample, id) if id.starts_with("roundtrip") || id.starts_with("lens_") => out.push(r(
                id,
                "retain_complement",
                "The mapping is not invertible as declared. Retain the lost fields in an approved complement (lens mode) or declare the loss explicitly.".into(),
                "mode: lens\ncomplement: {fields: [<lost_field>], key: <id>}\nlossPolicy: {complement: enabled, reviewer: <domain-owner>}".into(),
                true,
            )),
            (Status::InvalidDomain, _) => out.push(r(
                &o.id,
                "fix_domain",
                "The declared legal domain is empty, so nothing can be proved. Fix the contradictory domain rules.".into(),
                "domain:\n  <field>: {min: '<low>', max: '<high>'}  # min must not exceed max".into(),
                false,
            )),
            (Status::Unknown, id) => out.push(r(
                id,
                "use_certified_fragment",
                format!(
                    "`{id}` is outside the certified proof fragment{}. Rewrite it with supported operations, or accept tested evidence that is never reported as PROVED.",
                    o.reason.as_ref().map(|x| format!(" ({x})")).unwrap_or_default()
                ),
                "# supported: field, lit, map_enum, if, eq/ne/lt/le/gt/ge, and/or/not, add/sub, exact_minor_units, rescale, scale_ratio, coalesce, index".into(),
                false,
            )),
            _ => {}
        }
    }
    out
}
