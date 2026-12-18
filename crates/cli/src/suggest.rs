//! Deterministic mapping candidates and drafts (no model, CL-FR-09, spec §8.3). Field names
//! and types propose candidate expressions as DSL AST: exact and type-compatible candidates
//! come first, every compatible source field is listed per target field (ranked by name
//! score), and decisions the drafter cannot make (an enum value without a counterpart, a
//! required field without a source, a unit) become explicit questions instead of guesses.
//! Every candidate is a draft that the type checker and the verifier judge and that a reviewer
//! must approve. Model-backed suggestions are opt-in via the AI worker and may only re-rank
//! these candidates or add their own (see `crates/server/src/ai.rs`).
use contractlens_core::decimal::Rounding;
use contractlens_core::dsl::Expr;
use contractlens_core::schema::{Field, Ty};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// At most this many candidates are proposed per target field.
pub const MAX_CANDIDATES_PER_TARGET: usize = 5;
/// Minimum name score of a candidate (one shared token, or one listed synonym).
const MIN_SCORE: u32 = 20;

/// Names of the deterministic rules a candidate can cite as evidence (`kind: rule`).
pub const RULES: &[&str] = &[
    "name:exact",
    "name:tokens",
    "name:synonym",
    "type:same",
    "type:same_kind",
    "type:decimal_widen",
    "type:decimal_rescale",
    "type:minor_units",
    "type:from_minor_units",
    "type:int_to_decimal",
    "type:enum_by_name",
    "type:string_copy",
    "type:number_to_text",
];

/// A reference that a candidate cites: a field of the request's source or target entity, a
/// reviewed annotation on one, or a deterministic rule. Evidence is never free text.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Evidence {
    /// `source_field`, `target_field`, `annotation` or `rule`.
    pub kind: String,
    /// Field path (`a.b`), `<side>:<path>#<annotation>` or a rule name from [`RULES`].
    #[serde(rename = "ref")]
    pub reference: String,
}

impl Evidence {
    pub fn new(kind: &str, reference: impl Into<String>) -> Self {
        Evidence {
            kind: kind.into(),
            reference: reference.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// Target field the expression produces.
    pub target: String,
    /// Source field the expression reads.
    pub source: String,
    /// The proposed expression (DSL AST).
    pub expr: Expr,
    /// `deterministic` here; `model` for candidates the AI worker adds.
    pub origin: String,
    /// 1 = preferred candidate for its target field.
    pub rank: u32,
    /// Name similarity (0..=100).
    pub score: u32,
    /// Same normalized name and identical type.
    pub exact: bool,
    pub rationale: String,
    pub evidence: Vec<Evidence>,
}

/// A decision the reviewer must make; `about` names the target (or source) field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub about: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub candidates: Vec<Candidate>,
    pub questions: Vec<Question>,
    /// Source identity fields proposed for `preserve`.
    pub preserve: Vec<String>,
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn tokens(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if (!c.is_ascii_alphanumeric() || (c.is_ascii_uppercase() && prev_lower)) && !cur.is_empty()
        {
            out.push(std::mem::take(&mut cur).to_ascii_lowercase());
        }
        if c.is_ascii_alphanumeric() {
            cur.push(c);
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
    }
    if !cur.is_empty() {
        out.push(cur.to_ascii_lowercase());
    }
    out
}

const SYNONYMS: &[(&str, &str)] = &[
    ("id", "key"),
    ("id", "ref"),
    ("amount", "total"),
    ("state", "status"),
    ("qty", "quantity"),
    ("price", "cost"),
];

/// Name score and the name rule that produced it.
fn similarity(a: &str, b: &str) -> (u32, &'static str) {
    if norm(a) == norm(b) {
        return (100, "name:exact");
    }
    let ta = tokens(a);
    let tb = tokens(b);
    let mut score = 0;
    let mut synonym = false;
    for x in &ta {
        for y in &tb {
            if x == y {
                score += 30;
            } else if SYNONYMS
                .iter()
                .any(|(p, q)| (p == x && q == y) || (p == y && q == x))
            {
                score += 20;
                synonym = true;
            }
        }
    }
    let rule = if synonym && score < 30 {
        "name:synonym"
    } else {
        "name:tokens"
    };
    (score.min(90), rule)
}

fn field(path: &str) -> Box<Expr> {
    Box::new(Expr::Field { path: path.into() })
}

/// A typed proposal for one (source, target) pair: expression, rule, rationale, questions.
struct Proposal {
    expr: Expr,
    rule: &'static str,
    why: String,
    questions: Vec<Question>,
}

fn expr_for(src: &Field, tgt: &Field) -> Option<Proposal> {
    let f = field(&src.name);
    let p = |expr: Expr, rule: &'static str, why: String| Proposal {
        expr,
        rule,
        why,
        questions: vec![],
    };
    let prop = match (&src.ty, &tgt.ty) {
        (a, b) if a == b => p(*f, "type:same", "same type".into()),
        (Ty::Int { .. }, Ty::Int { .. }) | (Ty::Bool, Ty::Bool) => p(
            *f,
            "type:same_kind",
            "same kind; ranges are checked by target validity".into(),
        ),
        (Ty::Decimal { scale: s, .. }, Ty::Decimal { scale: t, .. }) if t >= s => p(
            *f,
            "type:decimal_widen",
            "decimal widened to target scale".into(),
        ),
        (Ty::Decimal { scale: s, .. }, Ty::Decimal { scale: t, .. }) => p(
            Expr::Rescale {
                value: f,
                scale: *t,
                rounding: Rounding::Exact,
            },
            "type:decimal_rescale",
            format!(
                "scale {s} -> {t}: 'exact' fails on inexact values; choose a rounding only with an approved loss policy"
            ),
        ),
        (Ty::Decimal { scale, .. }, Ty::Int { .. }) => {
            let minor = ["cents", "minor", "mg", "units"]
                .iter()
                .any(|k| tgt.name.to_ascii_lowercase().contains(k));
            let k = if minor { 2.max(*scale.min(&2)) } else { 0 };
            Proposal {
                expr: Expr::ExactMinorUnits { value: f, scale: k },
                rule: "type:minor_units",
                why: format!("decimal to integer minor units (scale {k}); confirm the unit"),
                questions: vec![Question {
                    about: tgt.name.clone(),
                    text: format!(
                        "'{}' (decimal, scale {scale}) becomes integer minor units at scale {k} in '{}': confirm the unit and scale.",
                        src.name, tgt.name
                    ),
                }],
            }
        }
        (Ty::Int { .. }, Ty::Decimal { scale, .. }) => {
            let minor = ["cents", "minor"]
                .iter()
                .any(|k| src.name.to_ascii_lowercase().contains(k));
            if minor {
                p(
                    Expr::FromMinorUnits {
                        value: f,
                        scale: *scale,
                    },
                    "type:from_minor_units",
                    "integer minor units to decimal; confirm the unit".into(),
                )
            } else {
                p(
                    *f,
                    "type:int_to_decimal",
                    "integer widened to decimal".into(),
                )
            }
        }
        (Ty::Enum { values: a }, Ty::Enum { values: b }) => {
            // Only name matches become cases. An unmatched value is a question, never a
            // guess: the map_enum stays non-exhaustive, so the type checker forces a decision.
            let mut cases = BTreeMap::new();
            let mut questions = vec![];
            for v in a {
                match b.iter().find(|w| norm(w) == norm(v)) {
                    Some(w) => {
                        cases.insert(v.clone(), w.clone());
                    }
                    None => questions.push(Question {
                        about: tgt.name.clone(),
                        text: format!(
                            "Source value '{v}' of '{}' has no matching value in '{}' {b:?}: choose a target value (merging values is checked as a collision), or widen the target enum (needs the target-schema owner).",
                            src.name, tgt.name
                        ),
                    }),
                }
            }
            let why = if questions.is_empty() {
                "enum mapping by name; every source value has a counterpart".to_string()
            } else {
                format!(
                    "enum mapping by name; {} unmatched value(s) need a decision (the draft does not type-check until they are mapped)",
                    questions.len()
                )
            };
            Proposal {
                expr: Expr::MapEnum {
                    value: f,
                    cases,
                    default: None,
                },
                rule: "type:enum_by_name",
                why,
                questions,
            }
        }
        (s, t) if s.is_stringy() && t.is_stringy() => p(
            *f,
            "type:string_copy",
            "string-like copy; target constraints are checked".into(),
        ),
        (s, t) if t.is_stringy() && s.is_numeric() => p(
            Expr::ToString { value: f },
            "type:number_to_text",
            "number rendered as text (runtime-only, proofs become UNKNOWN)".into(),
        ),
        _ => return None,
    };
    Some(prop)
}

fn annotation_evidence(side: &str, f: &Field) -> Vec<Evidence> {
    let a = &f.annotations;
    let mut out = vec![];
    if a.unit.is_some() {
        out.push(Evidence::new(
            "annotation",
            format!("{side}:{}#unit", f.name),
        ));
    }
    if a.identity {
        out.push(Evidence::new(
            "annotation",
            format!("{side}:{}#identity", f.name),
        ));
    }
    out
}

/// Every evidence reference a request about `src` -> `tgt` can cite (fields, reviewed
/// annotations, rules). Model candidates citing anything else are rejected.
pub fn evidence_catalog(src: &Ty, tgt: &Ty) -> Vec<Evidence> {
    let mut out = vec![];
    if let Ty::Record { fields, .. } = src {
        for f in fields {
            out.push(Evidence::new("source_field", f.name.clone()));
            if !f.annotations.pii {
                out.extend(annotation_evidence("source", f));
            }
        }
    }
    if let Ty::Record { fields, .. } = tgt {
        for f in fields {
            out.push(Evidence::new("target_field", f.name.clone()));
            if !f.annotations.pii {
                out.extend(annotation_evidence("target", f));
            }
        }
    }
    out.extend(RULES.iter().map(|r| Evidence::new("rule", *r)));
    out.sort();
    out.dedup();
    out
}

/// Deterministic candidates for mapping `src` (entity type) to `tgt`.
pub fn candidates(src: &Ty, tgt: &Ty) -> Suggestion {
    let (Ty::Record { fields: sf, .. }, Ty::Record { fields: tf, .. }) = (src, tgt) else {
        return Suggestion {
            candidates: vec![],
            questions: vec![Question {
                about: String::new(),
                text: "source and target entities must be records".into(),
            }],
            preserve: vec![],
        };
    };
    let preserve = sf
        .iter()
        .filter(|f| f.annotations.identity || matches!(f.ty, Ty::Identifier { .. }))
        .map(|f| f.name.clone())
        .collect();
    let mut cands = vec![];
    let mut questions = vec![];
    for t in tf {
        let mut scored: Vec<(u32, &'static str, &Field)> = sf
            .iter()
            .map(|s| {
                let (sc, rule) = similarity(&s.name, &t.name);
                (sc, rule, s)
            })
            .filter(|(sc, _, _)| *sc >= MIN_SCORE)
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.name.cmp(&b.2.name)));
        // Every type-compatible field in score order: a better-named field of an
        // incompatible type does not hide the next compatible one.
        let mut mine: Vec<Candidate> = vec![];
        let mut qs = vec![];
        for (sc, name_rule, s) in scored {
            let Some(p) = expr_for(s, t) else { continue };
            if mine.len() >= MAX_CANDIDATES_PER_TARGET {
                break;
            }
            let mut evidence = vec![
                Evidence::new("source_field", s.name.clone()),
                Evidence::new("target_field", t.name.clone()),
                Evidence::new("rule", name_rule),
                Evidence::new("rule", p.rule),
            ];
            if !s.annotations.pii && !t.annotations.pii {
                evidence.extend(annotation_evidence("source", s));
                evidence.extend(annotation_evidence("target", t));
            }
            if let (Some(a), Some(b)) = (&s.annotations.unit, &t.annotations.unit)
                && a != b
                && !s.annotations.pii
                && !t.annotations.pii
            {
                qs.push(Question {
                    about: t.name.clone(),
                    text: format!(
                        "'{}' and '{}' carry different reviewed units: an explicit, approved conversion is required.",
                        s.name, t.name
                    ),
                });
            }
            if mine.is_empty() {
                qs.extend(p.questions.iter().cloned());
            }
            mine.push(Candidate {
                target: t.name.clone(),
                source: s.name.clone(),
                // Same name and type, and no conflicting reviewed units.
                exact: sc == 100
                    && s.ty == t.ty
                    && (s.annotations.unit.is_none()
                        || t.annotations.unit.is_none()
                        || s.annotations.unit == t.annotations.unit),
                expr: p.expr,
                origin: "deterministic".into(),
                rank: mine.len() as u32 + 1,
                score: sc,
                rationale: p.why,
                evidence,
            });
        }
        if mine.is_empty() && t.required {
            qs.push(Question {
                about: t.name.clone(),
                text: format!(
                    "No type-compatible source field for required target '{}' ({}): which source field, or which approved default, provides it?",
                    t.name,
                    t.ty.kind_name()
                ),
            });
        }
        cands.extend(mine);
        questions.extend(qs);
    }
    Suggestion {
        candidates: cands,
        questions,
        preserve,
    }
}

fn plain_key(k: &str) -> bool {
    let mut cs = k.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_lowercase() || c == '_')
        && cs.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !matches!(
            k,
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n"
        )
}

/// YAML flow rendering of a JSON value: strings always quoted, `op` first in expressions.
pub fn flow(v: &Value) -> String {
    match v {
        Value::String(s) => serde_json::to_string(s).expect("string"),
        Value::Array(a) => format!("[{}]", a.iter().map(flow).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort_by_key(|k| (k.as_str() != "op", k.as_str() == "value"));
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    let key = if plain_key(k) {
                        k.clone()
                    } else {
                        serde_json::to_string(k).expect("key")
                    };
                    let val = match &o[k] {
                        // Operation names are bare words, as in hand-written mappings.
                        Value::String(s) if k == "op" && plain_key(s) => s.clone(),
                        other => flow(other),
                    };
                    format!("{key}: {val}")
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        other => other.to_string(),
    }
}

/// One `mapping` entry of a rendered draft.
pub struct Entry<'a> {
    pub target: &'a str,
    pub expr: &'a Expr,
    /// Comment line placed above the entry.
    pub note: String,
}

/// Render a draft from selected entries. The draft never declares loss, complement, domain
/// rules or equivalences: those are contract decisions for a reviewer.
pub fn render(
    header: &[&str],
    source_ref: &str,
    target_ref: &str,
    preserve: &[String],
    entries: &[Entry],
    todos: &[String],
    questions: &[Question],
) -> String {
    let q = |s: &str| serde_json::to_string(s).expect("string");
    let mut lines: Vec<String> = header.iter().map(|h| format!("# {h}")).collect();
    lines.push("apiVersion: contractlens.io/v1".into());
    lines.push(format!("source: {}", q(source_ref)));
    lines.push(format!("target: {}", q(target_ref)));
    lines.push("mode: preserve_selected".into());
    lines.push(format!(
        "preserve: [{}]",
        preserve.iter().map(|p| q(p)).collect::<Vec<_>>().join(", ")
    ));
    lines.push("mapping:".into());
    if entries.is_empty() && todos.is_empty() {
        lines.pop();
        lines.push("mapping: {}".into());
    }
    for e in entries {
        if !e.note.is_empty() {
            lines.push(format!("  # {}", e.note.replace('\n', " ")));
        }
        let v = serde_json::to_value(e.expr).expect("expr");
        lines.push(format!("  {}: {}", q(e.target), flow(&v)));
    }
    for t in todos {
        lines.push(format!("  # TODO {}", t.replace('\n', " ")));
    }
    if !questions.is_empty() {
        lines.push("# Questions for the reviewer:".into());
        for x in questions {
            let about = if x.about.is_empty() {
                String::new()
            } else {
                format!("{}: ", x.about)
            };
            lines.push(format!("#   - {about}{}", x.text.replace('\n', " ")));
        }
    }
    lines.join("\n") + "\n"
}

/// Draft YAML for mapping `src` (entity type) to `tgt`: the preferred deterministic
/// candidate of every target field, with alternatives, gaps and questions as comments.
pub fn draft(source_ref: &str, target_ref: &str, src: &Ty, tgt: &Ty) -> String {
    let s = candidates(src, tgt);
    let header = [
        "Draft generated deterministically (no model). Every line is a suggestion: run",
        "`contractlens check` and `contractlens verify`, then review before approval.",
    ];
    if !matches!((src, tgt), (Ty::Record { .. }, Ty::Record { .. })) {
        return render(
            &["source and target entities must be records"],
            source_ref,
            target_ref,
            &[],
            &[],
            &[],
            &[],
        );
    }
    let Ty::Record { fields: tf, .. } = tgt else {
        unreachable!()
    };
    let mut entries = vec![];
    let mut todos = vec![];
    for t in tf {
        let mine: Vec<&Candidate> = s.candidates.iter().filter(|c| c.target == t.name).collect();
        match mine.first() {
            Some(best) => {
                let alt: Vec<&str> = mine[1..].iter().map(|c| c.source.as_str()).collect();
                let alt = if alt.is_empty() {
                    String::new()
                } else {
                    format!("; alternatives: {}", alt.join(", "))
                };
                entries.push(Entry {
                    target: &best.target,
                    expr: &best.expr,
                    note: format!(
                        "{} <- {} (name score {}): {}{alt}",
                        best.target, best.source, best.score, best.rationale
                    ),
                });
            }
            None => {
                let req = if t.required { "required" } else { "optional" };
                todos.push(format!(
                    "{} ({req}, {}): no compatible source field found",
                    t.name,
                    t.ty.kind_name()
                ));
            }
        }
    }
    render(
        &header,
        source_ref,
        target_ref,
        &s.preserve,
        &entries,
        &todos,
        &s.questions,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use contractlens_core::dsl::parse_mapping;
    use contractlens_core::limits::Limits;
    use contractlens_core::schema::SchemaIr;
    use contractlens_core::typecheck::{CompileInput, compile};

    fn rec(fields: Vec<Field>) -> Ty {
        Ty::Record {
            fields,
            closed: true,
        }
    }

    fn en(vs: &[&str]) -> Ty {
        Ty::Enum {
            values: vs.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn check(y: &str, s: &Ty, t: &Ty) -> Vec<String> {
        let (spec, _) = parse_mapping(y, &Limits::for_mappings()).expect("draft parses");
        let mut a = SchemaIr::new("a", "test", "1", "sha256:a".into());
        a.entities.insert("A".into(), s.clone());
        let mut b = SchemaIr::new("b", "test", "1", "sha256:b".into());
        b.entities.insert("B".into(), t.clone());
        let (_, d) = compile(&CompileInput {
            spec: &spec,
            source: &a,
            target: &b,
        });
        d.iter()
            .filter(|x| x.severity == contractlens_core::diag::Severity::Error)
            .map(|x| x.code.clone())
            .collect()
    }

    #[test]
    fn an_incompatible_best_name_falls_back_to_the_next_compatible_field() {
        let s = rec(vec![
            Field::new("total", Ty::Bool, true, false),
            Field::new("total_amount", Ty::int(), true, false),
        ]);
        let t = rec(vec![Field::new("total", Ty::int(), true, false)]);
        let got = candidates(&s, &t);
        assert_eq!(got.candidates.len(), 1, "{got:#?}");
        let c = &got.candidates[0];
        assert_eq!((c.source.as_str(), c.rank), ("total_amount", 1));
        assert!(!c.exact && c.origin == "deterministic");
        assert!(
            c.evidence
                .contains(&Evidence::new("source_field", "total_amount"))
        );
        assert!(got.questions.is_empty());
    }

    #[test]
    fn every_compatible_field_is_ranked_and_exact_matches_lead() {
        let s = rec(vec![
            Field::new("order_ref", Ty::string(), true, false),
            Field::new("order_id", Ty::string(), true, false),
        ]);
        let t = rec(vec![Field::new("order_id", Ty::string(), true, false)]);
        let got = candidates(&s, &t);
        let names: Vec<(&str, u32, bool)> = got
            .candidates
            .iter()
            .map(|c| (c.source.as_str(), c.rank, c.exact))
            .collect();
        assert_eq!(names, vec![("order_id", 1, true), ("order_ref", 2, false)]);
    }

    #[test]
    fn unmatched_enum_values_are_questions_not_guesses() {
        let s = rec(vec![Field::new(
            "status",
            en(&["new", "paid", "void"]),
            true,
            false,
        )]);
        let t = rec(vec![Field::new("state", en(&["new", "paid"]), true, false)]);
        let got = candidates(&s, &t);
        let Expr::MapEnum { cases, default, .. } = &got.candidates[0].expr else {
            panic!("{got:#?}")
        };
        assert_eq!(cases.len(), 2);
        assert!(!cases.contains_key("void") && default.is_none());
        assert_eq!(got.questions.len(), 1);
        assert!(got.questions[0].text.contains("'void'"));
        // The draft therefore does not type-check until a reviewer decides.
        let y = draft("a#A", "b#B", &s, &t);
        assert!(y.contains("# Questions for the reviewer:"), "{y}");
        assert_eq!(check(&y, &s, &t), vec!["TYPE_NON_EXHAUSTIVE".to_string()]);
    }

    #[test]
    fn drafts_with_kind_changes_parse_and_type_check() {
        let s = rec(vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("qty", Ty::int(), true, false),
            Field::new(
                "price",
                contractlens_core::typecheck::dec_ty(3),
                true,
                false,
            ),
            Field::new("state", en(&["a", "b"]), true, false),
        ]);
        let t = rec(vec![
            Field::new("id", Ty::string(), true, false),
            Field::new("qty_text", Ty::string(), true, false),
            Field::new("price_cents", Ty::int(), true, false),
            Field::new("status", en(&["A", "B"]), true, false),
            Field::new("missing_one", Ty::Bool, true, false),
        ]);
        let y = draft("a#A", "b#B", &s, &t);
        assert!(y.contains("review before approval"), "{y}");
        assert!(
            y.contains("\"qty_text\": {op: to_string, value: {op: field, path: \"qty\"}}"),
            "{y}"
        );
        assert!(y.contains("op: exact_minor_units"), "{y}");
        assert!(y.contains("# TODO missing_one (required, bool)"), "{y}");
        // Only the uncovered required field is an error: no parse error, no bad cast.
        assert_eq!(
            check(&y, &s, &t),
            vec!["TYPE_REQUIRED_UNASSIGNED".to_string()]
        );
    }

    #[test]
    fn the_catalog_covers_every_cited_reference() {
        let s = rec(vec![Field::new("amount", Ty::int(), true, false)]);
        let t = rec(vec![Field::new("amount_total", Ty::int(), true, false)]);
        let cat = evidence_catalog(&s, &t);
        for c in candidates(&s, &t).candidates {
            for e in &c.evidence {
                assert!(cat.contains(e), "{e:?}");
            }
        }
    }

    #[test]
    fn flow_quotes_strings_and_odd_keys() {
        let v = serde_json::json!({"value": {"op": "field", "path": "yes"}, "op": "map_enum", "cases": {"on": "1", "a b": "x"}});
        assert_eq!(
            flow(&v),
            "{op: map_enum, cases: {\"a b\": \"x\", \"on\": \"1\"}, value: {op: field, path: \"yes\"}}"
        );
    }
}
