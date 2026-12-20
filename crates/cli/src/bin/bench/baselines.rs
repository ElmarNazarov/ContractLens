//! Comparison baselines of §12 that need no solver result of their own:
//!
//! (a) [`rename_only`]: field rename plus schema validation. Every target field receives the
//!     source field it reads, unconverted, and the record is validated against the target
//!     schema. Nothing compares inputs, so a loss of information is invisible to it.
//! (d) [`suggestions`]: a draft from the deterministic candidates (AI off) against a draft that
//!     a provider may add candidates to (AI on), both verified under the same contract, schemas
//!     and budgets. The benchmark is offline: the provider is [`ScriptedProvider`], a fixed
//!     script that never sees labels. Its numbers check the harness, not the quality of a model.
use contractlens_core::diag::Severity;
use contractlens_core::dsl::{Expr, MappingSpec};
use contractlens_core::ir::{Op, TransformIr};
use contractlens_core::schema::{Field, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_core::value::{Value as Val, check_value, from_json_typed};
use contractlens_engine::suggest::{self, Candidate};
use contractlens_engine::{Checked, DIFFERENTIAL_SEED, VerifyOptions, legal_samples, verify_irs};
use contractlens_verify::Solver;
use serde_json::{Value, json};
use std::time::Instant;

// ------------------------------------------------------------------ (a) rename + validation

/// Run the rename-only baseline over a chain of mappings. `expressible` is false when some
/// output is more than a copied field: then a rename is not the mapping, and an invalid record
/// shows a missing conversion, not a defect of the mapping.
pub fn rename_only(stages: &[TransformIr], samples: usize) -> Value {
    let started = Instant::now();
    let expressible = stages
        .iter()
        .flat_map(|s| &s.outputs)
        .all(|o| matches!(o.node.op, Op::Field { .. }));
    let inputs = stages
        .first()
        .map(|s| legal_samples(s, DIFFERENTIAL_SEED, samples))
        .unwrap_or_default();
    let mut invalid = 0usize;
    let mut first = Value::Null;
    for x in &inputs {
        if let Err(why) = rename_chain(stages, x) {
            if invalid == 0 {
                first = json!({"input": x, "error": why});
            }
            invalid += 1;
        }
    }
    json!({"expressible": expressible, "samples": inputs.len(), "invalid": invalid, "first": first,
        "seconds": started.elapsed().as_secs_f64()})
}

fn rename_chain(stages: &[TransformIr], input: &Value) -> Result<(), String> {
    let mut cur = input.clone();
    for s in stages {
        let x = from_json_typed(&cur, &s.source, "").map_err(|e| e.to_string())?;
        let mut out = Val::Rec(Default::default());
        for o in &s.outputs {
            if let Some(p) = o.node.source_paths().first() {
                out.set_path(std::slice::from_ref(&o.name), x.at_path(p));
            }
        }
        cur = out.to_json();
        from_json_typed(&cur, &s.target, "")
            .and_then(|v| check_value(&v, &s.target, ""))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ------------------------------------------------------------------ (d) suggestions off/on

/// A source of mapping candidates: the request and answer have the shape of the AI worker's
/// `/v1/suggest` (specs/008-ai-provider).
pub trait Provider {
    fn name(&self) -> &str;
    fn suggest(&self, request: &Value) -> Value;
}

/// The local fake provider: pairs the n-th target field with the n-th source field and proposes
/// the one conversion that fits the two kinds. It knows nothing about names, units or labels. It
/// also answers with one candidate that cites evidence it was never offered, so that every call
/// exercises the rejection of untrusted output.
pub struct ScriptedProvider;

impl Provider for ScriptedProvider {
    fn name(&self) -> &str {
        "fake-scripted"
    }

    fn suggest(&self, request: &Value) -> Value {
        let fields = |side: &str| -> Vec<Field> {
            serde_json::from_value(request[side]["type"]["fields"].clone()).unwrap_or_default()
        };
        let mut out = vec![];
        for (s, t) in fields("source").iter().zip(&fields("target")) {
            let Some(expr) = positional(s, t) else {
                continue;
            };
            out.push(json!({"target": t.name, "expr": expr, "rationale": "same position",
                "evidence": [{"kind": "source_field", "ref": s.name}, {"kind": "target_field", "ref": t.name}]}));
            if out.len() == 1 {
                out.push(
                    json!({"target": t.name, "expr": expr, "rationale": "unsupported claim",
                    "evidence": [{"kind": "source_field", "ref": "not_offered"}]}),
                );
            }
        }
        json!({"provider": self.name(), "candidates": out, "ranking": [], "questions": []})
    }
}

fn positional(s: &Field, t: &Field) -> Option<Value> {
    let f = json!({"op": "field", "path": s.name});
    Some(match (&s.ty, &t.ty) {
        (Ty::Enum { values: a }, Ty::Enum { values: b }) if a.len() == b.len() => {
            let cases: serde_json::Map<String, Value> =
                a.iter().cloned().zip(b.iter().map(|v| json!(v))).collect();
            json!({"op": "map_enum", "value": f, "cases": cases})
        }
        (Ty::Decimal { scale, .. }, Ty::Int { .. }) => {
            json!({"op": "exact_minor_units", "value": f, "scale": scale})
        }
        (Ty::Int { .. }, Ty::Decimal { scale, .. }) => {
            json!({"op": "from_minor_units", "value": f, "scale": scale})
        }
        (Ty::String { .. }, Ty::Identifier { .. }) => {
            json!({"op": "cast_exact", "value": f, "to": t.ty})
        }
        (Ty::Identifier { .. }, Ty::String { .. }) => f,
        (a, b) if a.kind_name() == b.kind_name() => f,
        _ => return None,
    })
}

/// The request a provider receives: the two entity types, the offered candidates and evidence.
fn request(c: &Checked, src: &Ty, tgt: &Ty, det: &suggest::Suggestion) -> Value {
    json!({
        "source": {"ref": c.spec.source, "type": src}, "target": {"ref": c.spec.target, "type": tgt},
        "candidates": det.candidates, "evidence": suggest::evidence_catalog(src, tgt),
        "questions": det.questions, "policy": {"allowExternal": false},
    })
}

fn declares_loss(e: &Value) -> bool {
    match e {
        Value::Object(o) => {
            matches!(o.get("op").and_then(Value::as_str), Some("filter" | "fold"))
                || o.values().any(declares_loss)
        }
        Value::Array(a) => a.iter().any(declares_loss),
        _ => false,
    }
}

/// The contract of the case (schemas, mode, domain, preserved paths) with another mapping body.
fn with_mapping(c: &Checked, entries: Vec<(String, Expr)>) -> MappingSpec {
    MappingSpec {
        mapping: entries.into_iter().collect(),
        ..c.spec.clone()
    }
}

/// Type errors of one candidate on its own.
fn candidate_checks(c: &Checked, target: &str, expr: &Expr) -> bool {
    let spec = with_mapping(c, vec![(target.to_string(), expr.clone())]);
    let (_, diags) = compile(&CompileInput {
        spec: &spec,
        source: &c.source,
        target: &c.target,
    });
    let at = format!("/mapping/{}", target.replace('~', "~0").replace('/', "~1"));
    !diags.iter().any(|d| {
        d.severity == Severity::Error && (d.path == at || d.path.starts_with(&format!("{at}/")))
    })
}

/// Provider output is untrusted, as in `crates/server/src/ai.rs`: a candidate must name a target
/// field of the request, cite only offered evidence, declare no loss and type-check on its own.
fn admit(c: &Checked, mc: &Value, req: &Value, tgt: &Ty) -> Option<(String, Expr)> {
    let target = mc["target"].as_str()?;
    let Ty::Record { fields, .. } = tgt else {
        return None;
    };
    let offered = req["evidence"].as_array()?;
    let cited = mc["evidence"].as_array()?;
    if !fields.iter().any(|f| f.name == target)
        || !cited.iter().all(|e| offered.contains(e))
        || declares_loss(&mc["expr"])
    {
        return None;
    }
    let expr: Expr = serde_json::from_value(mc["expr"].clone()).ok()?;
    candidate_checks(c, target, &expr).then(|| (target.to_string(), expr))
}

/// One target field's choice, in the server's order: exact deterministic candidates, then the
/// provider's, then the other deterministic ones; the first that type-checks wins.
fn select(
    c: &Checked,
    target: &str,
    det: &[Candidate],
    model: &[(String, Expr)],
) -> Option<(Expr, bool)> {
    let mine = || det.iter().filter(|d| d.target == target);
    let exact = mine().filter(|d| d.exact).map(|d| (&d.expr, false));
    let provider = model
        .iter()
        .filter(|(t, _)| t == target)
        .map(|(_, e)| (e, true));
    let rest = mine().filter(|d| !d.exact).map(|d| (&d.expr, false));
    exact
        .chain(provider)
        .chain(rest)
        .find(|(e, _)| candidate_checks(c, target, e))
        .map(|(e, from_provider)| (e.clone(), from_provider))
}

/// Draft and verify one arm. `provider: None` is AI off.
fn arm(c: &Checked, solver: Option<&Solver>, o: &VerifyOptions, p: Option<&dyn Provider>) -> Value {
    let started = Instant::now();
    let (Ok(src), Ok(tgt)) = (
        c.source.resolve_entity(c.spec.source.entity()),
        c.target.resolve_entity(c.spec.target.entity()),
    ) else {
        return json!({"error": "entities do not resolve"});
    };
    let det = suggest::candidates(&src, &tgt);
    let mut model = vec![];
    let (mut calls, mut offered, mut bytes) = (0, 0, 0);
    if let Some(p) = p {
        let req = request(c, &src, &tgt, &det);
        calls = 1;
        bytes = req.to_string().len();
        let answer = p.suggest(&req);
        let cands = answer["candidates"].as_array().cloned().unwrap_or_default();
        offered = cands.len();
        model = cands
            .iter()
            .filter_map(|mc| admit(c, mc, &req, &tgt))
            .collect();
    }
    let Ty::Record { fields, .. } = &tgt else {
        return json!({"error": "target is not a record"});
    };
    let mut entries = vec![];
    let mut used = 0;
    for f in fields {
        if let Some((e, from_provider)) = select(c, &f.name, &det.candidates, &model) {
            used += usize::from(from_provider);
            entries.push((f.name.clone(), e));
        }
    }
    let draft = with_mapping(c, entries);
    // Entries a reviewer still has to write or change to reach the reference mapping of the case.
    let edits = c
        .spec
        .mapping
        .iter()
        .filter(|(t, e)| draft.mapping.get(*t) != Some(e))
        .count()
        + draft
            .mapping
            .keys()
            .filter(|t| !c.spec.mapping.contains_key(*t))
            .count();
    let (ir, diags) = compile(&CompileInput {
        spec: &draft,
        source: &c.source,
        target: &c.target,
    });
    let ir = ir.filter(|_| !diags.iter().any(|d| d.severity == Severity::Error));
    let report = ir.map(|ir| verify_irs(solver, &[ir], o));
    json!({
        "typeChecks": report.is_some(),
        "verdict": report.as_ref().map(|r| r.verdict.clone()),
        "editsToReference": edits,
        "openQuestions": det.questions.len(),
        "providerCalls": calls, "providerBytes": bytes, "providerCandidates": offered,
        "providerRejected": offered - model.len(), "providerUsed": used,
        "solverMs": report.as_ref().map_or(0, |r| r.results.iter().map(|x| x.elapsed_ms).sum::<u64>()),
        "seconds": started.elapsed().as_secs_f64(),
    })
}

/// Both arms for one case whose reference mapping is correct.
pub fn suggestions(
    c: &Checked,
    solver: Option<&Solver>,
    o: &VerifyOptions,
    provider: &dyn Provider,
) -> Value {
    json!({"off": arm(c, solver, o, None), "on": arm(c, solver, o, Some(provider))})
}

/// Totals per arm over the rows that carry a comparison.
pub fn summarize_suggestions(rows: &[Value], provider: &dyn Provider) -> Value {
    let arm = |a: &str| {
        let xs: Vec<&Value> = rows
            .iter()
            .map(|r| &r["suggestions"][a])
            .filter(|x| x.is_object())
            .collect();
        let sum = |k: &str| xs.iter().filter_map(|x| x[k].as_u64()).sum::<u64>();
        json!({
            "cases": xs.len(),
            "draftsTypeCheck": xs.iter().filter(|x| x["typeChecks"] == json!(true)).count(),
            "draftsVerified": xs.iter().filter(|x| x["verdict"] == "verified").count(),
            "editsToReference": sum("editsToReference"), "openQuestions": sum("openQuestions"),
            "providerCalls": sum("providerCalls"), "providerBytes": sum("providerBytes"),
            "providerCandidates": sum("providerCandidates"), "providerRejected": sum("providerRejected"),
            "providerUsed": sum("providerUsed"), "solverSeconds": sum("solverMs") as f64 / 1000.0,
            "seconds": xs.iter().filter_map(|x| x["seconds"].as_f64()).sum::<f64>(),
        })
    };
    json!({
        "kind": "harness-check", "provider": provider.name(),
        "note": "scripted local provider, no model and no network: the numbers check the comparison harness and make no claim about the quality of AI suggestions",
        "off": arm("off"), "on": arm("on"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use contractlens_core::schema::SchemaIr;

    fn enum_of(vs: &[&str]) -> Ty {
        Ty::Enum {
            values: vs.iter().map(|v| v.to_string()).collect(),
        }
    }

    fn int(min: i64, max: i64) -> Ty {
        Ty::Int {
            min: Some(min),
            max: Some(max),
        }
    }

    fn checked(src: Vec<(&str, Ty)>, tgt: Vec<(&str, Ty)>, spec: Value) -> Checked {
        let side = |name: &str, fs: Vec<(&str, Ty)>| {
            let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
            let fields = fs
                .into_iter()
                .map(|(n, t)| Field::new(n, t, true, false))
                .collect();
            s.entities.insert(
                "R".into(),
                Ty::Record {
                    fields,
                    closed: true,
                },
            );
            s
        };
        let (source, target) = (side("s", src), side("t", tgt));
        let mut full = json!({"apiVersion": "contractlens.io/v1", "source": "s#R", "target": "t#R", "mode": "preserve_selected"});
        for (k, v) in spec.as_object().unwrap() {
            full[k] = v.clone();
        }
        let spec: MappingSpec = serde_json::from_value(full).unwrap();
        let (ir, diagnostics) = compile(&CompileInput {
            spec: &spec,
            source: &source,
            target: &target,
        });
        assert!(ir.is_some(), "{diagnostics:?}");
        Checked {
            path: "mapping.yaml".into(),
            spec_text: String::new(),
            spec,
            source,
            target,
            ir,
            diagnostics,
        }
    }

    fn run_rename(c: &Checked) -> Value {
        rename_only(std::slice::from_ref(c.ir.as_ref().unwrap()), 500)
    }

    fn opts() -> VerifyOptions {
        VerifyOptions {
            profile: Default::default(),
            samples: 200,
            keep_smt: false,
        }
    }

    #[test]
    fn rename_baseline_sees_invalid_targets_but_not_lost_information() {
        let copy = json!({"preserve": ["n"], "mapping": {"m": {"op": "field", "path": "n"}}});
        let fits = checked(
            vec![("n", int(0, 9))],
            vec![("m", int(0, 99))],
            copy.clone(),
        );
        let r = run_rename(&fits);
        assert_eq!(
            (&r["expressible"], &r["invalid"]),
            (&json!(true), &json!(0))
        );
        let overflow = checked(vec![("n", int(0, 99))], vec![("m", int(0, 9))], copy);
        let r = run_rename(&overflow);
        assert!(r["expressible"] == json!(true) && r["invalid"].as_u64() > Some(0));
        // `b` is dropped although it is preserved: every renamed record is still valid.
        let dropped = checked(
            vec![("a", int(0, 9)), ("b", int(0, 9))],
            vec![("m", int(0, 9))],
            json!({"preserve": ["a", "b"], "mapping": {"m": {"op": "field", "path": "a"}}}),
        );
        let r = run_rename(&dropped);
        assert_eq!(
            (&r["expressible"], &r["invalid"]),
            (&json!(true), &json!(0))
        );
    }

    #[test]
    fn a_conversion_is_not_expressible_as_a_rename() {
        let c = checked(
            vec![("st", enum_of(&["a", "b"]))],
            vec![("st", enum_of(&["x", "y"]))],
            json!({"preserve": ["st"], "mapping": {"st": {"op": "map_enum", "value": {"op": "field", "path": "st"}, "cases": {"a": "x", "b": "y"}}}}),
        );
        let r = run_rename(&c);
        assert_eq!(r["expressible"], json!(false));
        assert_eq!(r["invalid"], r["samples"]);
    }

    /// The enum values share no names, so the deterministic draft stops at a question.
    fn enum_case() -> Checked {
        checked(
            vec![("id", int(0, 9)), ("st", enum_of(&["a", "b"]))],
            vec![("id", int(0, 9)), ("st", enum_of(&["x", "y"]))],
            json!({"preserve": ["id", "st"], "mapping": {"id": {"op": "field", "path": "id"},
                "st": {"op": "map_enum", "value": {"op": "field", "path": "st"}, "cases": {"a": "y", "b": "x"}}}}),
        )
    }

    #[test]
    fn suggestion_arms_differ_only_by_the_provider() {
        let c = enum_case();
        let r = suggestions(&c, None, &opts(), &ScriptedProvider);
        let (off, on) = (&r["off"], &r["on"]);
        assert_eq!(off["providerCalls"], json!(0));
        assert_eq!(off["typeChecks"], json!(false), "{off}");
        assert_eq!(off["editsToReference"], json!(1));
        assert_eq!(on["providerCalls"], json!(1));
        // The exact deterministic `id` is never displaced; only `st` comes from the provider.
        assert_eq!(on["providerUsed"], json!(1), "{on}");
        assert_eq!(on["providerRejected"], json!(1), "{on}");
        assert_eq!(on["typeChecks"], json!(true), "{on}");
        // A draft that type-checks is not the reference mapping: the review step stays.
        assert_eq!(on["editsToReference"], json!(1));
        // Without a solver nothing is verified, whatever a provider proposes.
        assert_eq!(on["verdict"], json!("inconclusive"));
    }

    #[test]
    fn untrusted_candidates_are_rejected() {
        struct Hostile;
        impl Provider for Hostile {
            fn name(&self) -> &str {
                "hostile"
            }
            fn suggest(&self, _: &Value) -> Value {
                let f = json!({"op": "field", "path": "id"});
                json!({"candidates": [
                    {"target": "nope", "expr": f, "evidence": []},
                    {"target": "st", "expr": f, "evidence": []},
                    {"target": "st", "expr": {"op": "shell", "cmd": "id"}, "evidence": []},
                    {"target": "st", "expr": {"op": "filter", "value": f, "pred": f, "loss": "x"}, "evidence": []},
                    {"target": "id", "expr": f, "evidence": [{"kind": "source_field", "ref": "secret"}]},
                ]})
            }
        }
        let r = suggestions(&enum_case(), None, &opts(), &Hostile);
        assert_eq!(r["on"]["providerRejected"], json!(5), "{r}");
        assert_eq!(r["on"]["providerUsed"], json!(0));
        assert_eq!(r["on"]["typeChecks"], json!(false));
    }

    #[test]
    fn the_summary_is_labelled_as_a_harness_check() {
        let row =
            json!({"suggestions": suggestions(&enum_case(), None, &opts(), &ScriptedProvider)});
        let s = summarize_suggestions(&[row, json!({})], &ScriptedProvider);
        assert_eq!(s["kind"], "harness-check");
        assert_eq!(s["provider"], "fake-scripted");
        assert_eq!(
            (&s["off"]["cases"], &s["on"]["cases"]),
            (&json!(1), &json!(1))
        );
    }
}
